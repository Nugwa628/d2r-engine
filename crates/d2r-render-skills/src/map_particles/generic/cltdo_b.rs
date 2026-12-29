//! cltdofunc family B: the client do slots outside family A, from the client SKILLS function table (slot index = cltdofunc).
use super::{missile_layers, straight_units, Bound, CltDo, Ctx, GenericPlan, Launch, Layer, Registry, Row};
use crate::classfx::charged_bolt_path;
use crate::map_particles::cast::{int, Creation, MissilePlan};
use crate::map_particles::castapi::chargedbolt::{cell_centre_world, charged_bolt_velocity, inner_positions, particle_seed, waypoints, world_cell, ChargedLane, Seed, LIFETIME_CAP, PATH_HIGH_SEED};
use crate::map_particles::castapi::druid;
use crate::map_particles::castapi::{CastInput, EffectUnit};
use crate::map_particles::diablo::{ring_dir, CLASSIC_HZ, RING_X};
use std::sync::Arc;

/// World units per classic subtile (viewer x -> world x, y -> world z).
const SUBTILE: f32 = 2.0;
/// Most missiles one handler creates for a calc result (a larger count is an error, not a clamp).
const MAX_COUNT: i32 = 128;
/// cltmissilea .. cltmissiled columns.
const SLOT_COLUMNS: [&str; 4] = ["cltmissilea", "cltmissileb", "cltmissilec", "cltmissiled"];
/// Ring spray offset tables (SkillsMon RingMissileSpray gaSkillRingMissileSpreadConstY / Z), 16 entries of 22.5 degrees.
const SPRAY_X: [i32; 16] = [0, 1, 2, 2, 2, 2, 2, 1, 0, -1, -2, -2, -2, -2, -2, -1];
const SPRAY_Z: [i32; 16] = [2, 2, 2, 1, 0, -1, -2, -2, -2, -2, -2, -1, 0, 1, 2, 2];

/// What one registered family does with its cltmissile slots; the doc of each static cites the client function per id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// The source body creates no client unit (target validation, sound, animation or collision state only).
    Inert,
    /// The slots are created standing at the cast target (GetCooordinates); `overlay` adds the prgoverlay on the target.
    AtTarget { slots: &'static [usize], overlay: bool },
    /// The slots are created at the caster.
    AtCaster { slots: &'static [usize] },
    /// cltmissilea flies from the caster toward the target; `no_lift` refuses a cltcalc2 Z drop.
    Toward { no_lift: bool },
    /// cltmissilea starts up to 4 subtiles from the caster toward the target (MonJump).
    Jump,
    /// cltmissilea flies at 90 degrees to the caster -> target vector.
    Perpendicular,
    /// Two cltmissilea makers from the target along the perpendicular, both ways, plus the row's SubMissile1 at the target.
    FireWall,
    /// prgcalc1 missiles at random points within aurarangecalc of the target.
    Area,
    /// calc1 missiles on the Charged Bolt waypoint path; `random` keeps 20 % of them straight.
    Lanes { random: bool },
    /// 8 (or 16) missiles around the caster from the spray table, velocity from the missile row.
    Ring,
    /// The 64-entry radial table around the caster.
    Radial,
    /// 75 EMon_ScreenShake: optional radial cltmissilea and/or castoverlay at the caster.
    RadialShake,
    /// calc1 missiles spaced across the caster -> target direction.
    Line,
    /// Two missiles toward the target, each cltmissilea or (seed bit) cltmissileb.
    Dual,
    /// cltmissilea once (radius 2) and cltmissileb five times (radius 4) at random points around the caster.
    Scatter,
    /// cltmissileb chain along the caster -> target line, then cltmissilea at the target after the chain.
    Chain,
    /// Druid elemental spread (Firestorm / Twister / Tornado), planned and spawned by the druid port.
    Spread { lead: bool },
}

impl Kind {
    /// (cltmissile slot, required) per slot this kind resolves.
    const fn slots(self) -> &'static [(usize, bool)] {
        match self {
            Self::Inert | Self::Spread { .. } | Self::Ring => &[],
            Self::RadialShake => &[(0, false)],
            Self::AtTarget { slots: [0], .. } => &[(0, true)],
            Self::AtTarget { .. } => &[(0, true), (1, false)],
            Self::AtCaster { slots: [1] } => &[(1, true)],
            Self::AtCaster { .. } => &[(0, true)],
            Self::Dual | Self::Scatter => &[(0, true), (1, false)],
            Self::Chain => &[(1, true), (0, false)],
            _ => &[(0, true)],
        }
    }
}

/// One handler family: the ids it registers, its kind and the ids it refuses with a reason.
pub(crate) struct Family {
    ids: &'static [u32],
    kind: Kind,
    refused: &'static [(u32, &'static str)],
}

/// Resolved numbers and plan indices of one planned layer.
struct Cfg {
    kind: Kind,
    /// Index into `Layer::plans` per cltmissile slot.
    slot: [Option<usize>; 4],
    /// SubMissile1 of the FireWall maker, or the prgoverlay plan of AtTarget.
    extra: Option<usize>,
    count: i32,
    radius: i32,
    /// Chain spacing (subtiles) and frame step.
    spacing: i32,
    step_frames: i32,
    /// Ring plans (first ring, second ring).
    rings: Vec<usize>,
    size: u8,
}

/// One created unit: plan index, world anchor, heading and delay after the release.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    plan: usize,
    anchor: [f32; 3],
    dir: [f32; 3],
    delay_s: f32,
}

// ---------------------------------------------------------------- planning

/// A skills.txt calc column through the shared formula evaluator; an unsupported formula is an error naming it.
fn eval(cx: &Ctx, column: &str) -> Result<i32, String> {
    let formula = cx.skill.get(column).map(|v| v.trim().trim_matches('"')).unwrap_or("");
    let params: [i32; 8] = std::array::from_fn(|k| int(cx.skill, &format!("Param{}", k + 1)).unwrap_or(0));
    super::skill_calc(formula, &params, cx.lvl as i32).map_err(|e| format!("skills.txt {} {column}: {e}", cx.name))
}

/// The count a calc column gives: at least 1 and at most [`MAX_COUNT`], else an error.
fn count_of(cx: &Ctx, column: &str) -> Result<i32, String> {
    let n = eval(cx, column)?;
    if n < 1 || n > MAX_COUNT {
        return Err(format!("skills.txt {} {column} = {n}: the client function fires nothing or more than {MAX_COUNT}", cx.name));
    }
    Ok(n)
}

fn row_vel(cx: &Ctx, row: &Row) -> i32 {
    int(row, "Vel").unwrap_or(0) + cx.lvl as i32 * int(row, "VelLev").unwrap_or(0) / 8
}

/// Add the plan of `name` and its pCltDoFunc / pCltHitFunc layers; returns the plan index.
fn add_missile(cx: &Ctx, layer: &mut Layer, name: &str) -> Result<usize, String> {
    let row = cx.tables.missile(name)?;
    let plan = super::create::row_plan_for_generic(cx, row, Creation::Single, 0)?;
    layer.children.extend(missile_layers(cx, name)?);
    layer.plans.push(plan);
    Ok(layer.plans.len() - 1)
}

fn add_slot(cx: &Ctx, layer: &mut Layer, slot: usize, required: bool) -> Result<Option<usize>, String> {
    let column = SLOT_COLUMNS[slot];
    match cx.skill.get(column).map(|v| v.trim()).filter(|v| !v.is_empty()) {
        Some(name) => add_missile(cx, layer, name).map(Some),
        None if required => Err(format!("skills.txt {} has no {column}", cx.name)),
        None => Ok(None),
    }
}

/// The stored velocity override of a ring spray row (Param << 6) as a missile Vel (stored = Vel << 8 * 75 / 100).
fn override_vel(param: i32) -> i32 {
    (((param << 6) * 100 / 75) >> 8).max(1)
}

impl Kind {
    fn configure(self, cx: &Ctx, layer: &mut Layer) -> Result<Cfg, String> {
        let mut cfg = Cfg { kind: self, slot: [None; 4], extra: None, count: 0, radius: 0, spacing: 1, step_frames: 1, rings: Vec::new(), size: 1 };
        match self {
            Self::Spread { lead } => {
                layer.plans.push(druid::spread_plan(cx.read, cx.id, lead, layer.func as i32)?);
                return Ok(cfg);
            }
            Self::Toward { no_lift: true } => {
                let lift = eval(cx, "cltcalc2")?;
                if lift != 0 {
                    return Err(format!("skills.txt {} cltcalc2 = {lift}: the Z drop over the missile frames is not ported", cx.name));
                }
            }
            Self::Area => {
                cfg.count = count_of(cx, "prgcalc1")?;
                cfg.radius = eval(cx, "aurarangecalc")?.max(0);
            }
            Self::Lanes { .. } | Self::Line => cfg.count = count_of(cx, "calc1")?,
            Self::Ring => cfg.count = eval(cx, "calc2")?.max(1),
            _ => {}
        }
        for &(slot, required) in self.slots() {
            cfg.slot[slot] = add_slot(cx, layer, slot, required)?;
        }
        match self {
            Self::Lanes { .. } => {
                if let Some(name) = cx.skill.get("cltmissilea").map(|v| v.trim()).filter(|v| !v.is_empty()) {
                    cfg.size = int(cx.tables.missile(name)?, "Size").unwrap_or(1).clamp(0, 255) as u8;
                }
            }
            Self::AtTarget { overlay: true, .. } => {
                if let Some(name) = cx.skill.get("prgoverlay").map(|v| v.trim()).filter(|v| !v.is_empty()) {
                    layer.plans.push(cx.overlay_plan(name)?);
                    cfg.extra = Some(layer.plans.len() - 1);
                }
            }
            Self::FireWall => {
                let maker = cx.tables.missile(cx.skill.get("cltmissilea").map(String::as_str).unwrap_or(""))?;
                let sub = cx.named(maker, "SubMissile1")?.and_then(|r| r.get("Missile")).ok_or(format!("missile {} has no SubMissile1", maker.get("Missile").map(String::as_str).unwrap_or("")))?;
                cfg.extra = Some(add_missile(cx, layer, sub)?);
            }
            Self::Ring => {
                let name = cx.skill.get("cltmissilea").map(|v| v.trim()).filter(|v| !v.is_empty()).ok_or(format!("skills.txt {} has no cltmissilea", cx.name))?;
                let row = cx.tables.missile(name)?;
                let base = row_vel(cx, row);
                let passes = if cfg.count > 1 { 2 } else { 1 };
                for param in ["Param1", "Param2"].into_iter().take(passes) {
                    let vel = int(row, param).filter(|p| *p > 0).map_or(base, override_vel);
                    layer.plans.push(super::create::row_plan_for_generic(cx, row, Creation::Single, vel - base)?);
                    cfg.rings.push(layer.plans.len() - 1);
                }
                layer.children.extend(missile_layers(cx, name)?);
            }
            Self::Chain => {
                let b = cx.tables.missile(cx.skill.get("cltmissileb").map(String::as_str).unwrap_or(""))?;
                cfg.spacing = int(b, "Param1").unwrap_or(0).max(1);
                cfg.step_frames = int(b, "Param2").unwrap_or(0).max(1);
            }
            Self::RadialShake => {
                if let Some(idx) = cfg.slot[0] {
                    cfg.count = i32::from(layer.plans[idx].vel > 0);
                }
                if let Some(name) = cx.skill.get("castoverlay").map(|v| v.trim()).filter(|v| !v.is_empty()) {
                    match cx.overlay_plan(name) {
                        Ok(plan) => {
                            layer.plans.push(plan);
                            cfg.extra = Some(layer.plans.len() - 1);
                        }
                        Err(e) if cfg.slot[0].is_none() => return Err(e),
                        Err(_) => {}
                    }
                }
            }
            _ => {}
        }
        layer.nums = if self == Self::RadialShake {
            (1..=4).map(|k| i64::from(int(cx.skill, &format!("Param{k}")).unwrap_or(0))).collect()
        } else {
            vec![cfg.count as i64, cfg.radius as i64]
        };
        Ok(cfg)
    }
}

// ---------------------------------------------------------------- geometry

fn norm(dx: f32, dz: f32, fallback: [f32; 3]) -> [f32; 3] {
    let l = dx.hypot(dz);
    if l > 1e-4 { [dx / l, 0.0, dz / l] } else { fallback }
}

fn shifted(cast: &CastInput, p: [f32; 3], sx: f32, sz: f32) -> [f32; 3] {
    [p[0] + sx * SUBTILE, cast.origin[1], p[2] + sz * SUBTILE]
}

fn seed_of(cast: &CastInput) -> Seed {
    Seed { low: world_cell(cast.target)[0] as u32, high: PATH_HIGH_SEED }
}

fn below(seed: &mut Seed, n: i32) -> i32 {
    if n <= 0 { 0 } else { (seed.roll() % n as u32) as i32 }
}

/// The step pair (x, y) of SkillsMon LineMissileSpread by the sign octant of the relative target.
fn line_steps(rel: [i32; 2]) -> [i32; 2] {
    match (rel[0].signum(), rel[1].signum()) {
        (-1, -1) => [-2, 2],
        (0, -1) => [0, 2],
        (0, 1) => [0, -2],
        (1, -1) => [2, 2],
        (1, 0) => [2, 0],
        (1, 1) => [2, -2],
        (-1, 1) => [-2, -2],
        _ => [-2, 0],
    }
}

fn scatter_points(cast: &CastInput, seed: &mut Seed, centre: [f32; 3], radius: i32, count: i32) -> Vec<[f32; 3]> {
    (0..count)
        .map(|_| {
            let (x, z) = (below(seed, radius * 2) - radius, below(seed, radius * 2) - radius);
            shifted(cast, centre, x as f32, z as f32)
        })
        .collect()
}

impl Cfg {
    fn slot_plan(&self, slot: usize) -> Result<usize, String> {
        self.slot[slot].ok_or_else(|| format!("{:?}: cltmissile slot {slot} not planned", self.kind))
    }

    fn area_targets(&self, cast: &CastInput) -> Vec<[f32; 3]> {
        if self.count <= 0 {
            return Vec::new();
        }
        let o = cast.origin;
        let base = [cast.target[0], o[1], cast.target[2]];
        if self.count == 1 || self.radius < 2 {
            return vec![base];
        }
        let mut seed = seed_of(cast);
        let mut out = Vec::new();
        for p in scatter_points(cast, &mut seed, base, self.radius, self.count) {
            // Classic spawns only more than 2 subtiles from the caster (squared distance >= 4).
            let d = [(p[0] - o[0]) / SUBTILE, (p[2] - o[2]) / SUBTILE];
            if d[0] * d[0] + d[1] * d[1] >= 4.0 {
                out.push(p);
            }
        }
        out
    }

    fn places(&self, cast: &CastInput) -> Result<Vec<Place>, String> {
        let at = |plan: usize, anchor: [f32; 3], dir: [f32; 3], delay_s: f32| Place { plan, anchor, dir, delay_s };
        let (o, t) = (cast.origin, cast.target);
        let a = self.slot_plan(0).ok();
        let face = cast.facing;
        let rel_sub = [((t[0] - o[0]) / SUBTILE).round() as i32, ((t[2] - o[2]) / SUBTILE).round() as i32];
        let mut seed = seed_of(cast);
        Ok(match self.kind {
            Kind::Inert | Kind::Spread { .. } | Kind::Lanes { .. } | Kind::Area => Vec::new(),
            Kind::AtTarget { slots, .. } => {
                let mut out: Vec<Place> = slots.iter().filter_map(|&s| self.slot[s]).map(|p| at(p, t, face, 0.0)).collect();
                out.extend(self.extra.map(|p| at(p, t, face, 0.0)));
                out
            }
            Kind::AtCaster { slots } => slots.iter().filter_map(|&s| self.slot[s]).map(|p| at(p, o, face, 0.0)).collect(),
            Kind::Toward { .. } => vec![at(self.slot_plan(0)?, o, face, 0.0)],
            Kind::Jump => {
                let reach = (rel_sub[0].abs().max(rel_sub[1].abs()) as f32).min(4.0);
                let start = [o[0] + face[0] * reach * SUBTILE, o[1], o[2] + face[2] * reach * SUBTILE];
                vec![at(self.slot_plan(0)?, start, face, 0.0)]
            }
            Kind::Perpendicular => vec![at(self.slot_plan(0)?, o, [-face[2], 0.0, face[0]], 0.0)],
            Kind::FireWall => {
                let (maker, sub) = (self.slot_plan(0)?, self.extra.ok_or("fire wall sub-missile not planned")?);
                vec![at(maker, t, [face[2], 0.0, -face[0]], 0.0), at(maker, t, [-face[2], 0.0, face[0]], 0.0), at(sub, t, face, 0.0)]
            }
            Kind::Ring => {
                let table = |k: usize| norm(SPRAY_X[k] as f32, SPRAY_Z[k] as f32, face);
                let first = self.rings.first().copied().or(a).ok_or("ring plan not planned")?;
                let mut out: Vec<Place> = (0..16).step_by(2).map(|k| at(first, o, table(k), 0.0)).collect();
                if self.count > 1 {
                    let second = self.rings.get(1).copied().unwrap_or(first);
                    out.extend((0..).map(|k| 1 + k * self.count as usize).take_while(|&i| i < 16).map(|i| at(second, o, table(i), 0.0)));
                }
                out
            }
            Kind::Radial => {
                let plan = self.slot_plan(0)?;
                (0..RING_X.len()).map(|i| at(plan, o, ring_dir(i), 0.0)).collect()
            }
            Kind::RadialShake => {
                let mut out = Vec::new();
                if let Some(p) = self.slot[0] {
                    if self.count > 0 {
                        out.extend((0..RING_X.len()).map(|i| at(p, o, ring_dir(i), 0.0)));
                    } else {
                        out.push(at(p, o, face, 0.0));
                    }
                }
                out.extend(self.extra.map(|p| at(p, o, face, 0.0)));
                out
            }
            Kind::Line => {
                if rel_sub == [0, 0] {
                    return Err("line missiles: the target is at the caster".into());
                }
                let plan = self.slot_plan(0)?;
                let [sx, sy] = line_steps(rel_sub);
                let half = self.count / 2;
                (0..self.count)
                    .map(|i| {
                        let r = [rel_sub[0] - half * sy + i * sy, rel_sub[1] - half * sx + i * sx];
                        let anchor = [o[0] + (r[0] / 6) as f32 * SUBTILE, o[1], o[2] + (r[1] / 6) as f32 * SUBTILE];
                        at(plan, anchor, norm(r[0] as f32, r[1] as f32, face), 0.0)
                    })
                    .collect()
            }
            Kind::Dual => {
                let pick = |seed: &mut Seed| self.slot[1].filter(|_| seed.roll() & 1 == 1).or(self.slot[0]);
                (0..2).map(|_| pick(&mut seed).map(|p| at(p, o, face, 0.0))).collect::<Option<Vec<_>>>().ok_or("dual missile: no cltmissilea")?
            }
            Kind::Scatter => {
                let mut out: Vec<Place> = Vec::new();
                for (slot, radius, count) in [(0, 2, 1), (1, 4, 5)] {
                    if let Some(p) = self.slot[slot] {
                        out.extend(scatter_points(cast, &mut seed, o, radius, count).into_iter().map(|anchor| at(p, anchor, face, 0.0)));
                    }
                }
                out
            }
            Kind::Chain => {
                let link = self.slot_plan(1)?;
                let dist = (rel_sub[0] as f32).hypot(rel_sub[1] as f32).max(1.0);
                let dir = norm(rel_sub[0] as f32, rel_sub[1] as f32, face);
                let mut out = Vec::new();
                let mut reach = self.spacing;
                while (reach as f32) < dist {
                    let delay = out.len() as f32 * self.step_frames as f32 / CLASSIC_HZ;
                    out.push(at(link, [o[0] + dir[0] * reach as f32 * SUBTILE, o[1], o[2] + dir[2] * reach as f32 * SUBTILE], dir, delay));
                    reach += self.spacing;
                }
                // CastAttackWithDistanceCheck: the closing missile only within 100 subtiles.
                if let Some(p) = a.filter(|_| dist <= 100.0) {
                    out.push(at(p, t, dir, out.len() as f32 * self.step_frames as f32 / CLASSIC_HZ));
                }
                out
            }
        })
    }
}

// ---------------------------------------------------------------- units

fn motion_of<'a>(layer: &'a Layer, missile: &str) -> Option<(&'static dyn super::MissDo, &'a Layer)> {
    layer.children.iter().find_map(|b| match b {
        Bound::MissDo(h, l) if l.missile.eq_ignore_ascii_case(missile) => Some((*h, l)),
        _ => None,
    })
}

fn lane_units(layer: &Layer, plan: &GenericPlan, mp: &MissilePlan, cast: &CastInput, count: usize, random: bool, size: u8) -> Result<Vec<EffectUnit>, String> {
    let (o, t) = (world_cell(cast.origin), world_cell(cast.target));
    let anchor = cell_centre_world(o, cast.origin[1]);
    let lifetime = (mp.range_frames.max(0.0) as u32).min(LIFETIME_CAP);
    let stored = charged_bolt_velocity(mp.vel);
    let motion = motion_of(layer, &mp.missile);
    let mut out = Vec::new();
    let mut curved = Vec::new();
    for n in 0..count {
        let mut seed = Seed { low: (t[0] as u32).wrapping_add(n as u32), high: PATH_HIGH_SEED };
        // SetMissilePathRandom keeps a lane straight when the first roll % 100 <= 19.
        if random && seed.roll() % 100 <= 0x13 {
            let launch = Launch { index: n, anchor: cast.origin, dir: cast.facing, delay_s: 0.0 };
            match motion {
                Some((h, l)) => out.extend(h.spawn(l, plan, cast, &launch)?),
                None => out.extend(straight_units(mp, cast, &launch)),
            }
            continue;
        }
        let path = waypoints(o, t, seed, lifetime);
        let positions = inner_positions(o, &path.points, stored, lifetime as usize).into_iter().map(|(p, _)| p).collect();
        curved.push(ChargedLane { lane: n, origin_cell: o, target_cell: t, path, positions, lifetime_ticks: lifetime });
    }
    charged_bolt_path::wall_stops(&mut curved, size);
    for lane in curved {
        let n = lane.lane;
        let mut unit = EffectUnit::missile(mp, cast, anchor, cast.facing, 0.0);
        unit.life_s = lane.life_s();
        unit.missile_frames = Some((lifetime as f32, CLASSIC_HZ));
        unit.seed = Some(particle_seed(n));
        unit.motion = charged_bolt_path::motion(lane, anchor, cast.target, stored);
        let base = mp.effect_units(unit, cast.release_rel);
        let launch = Launch { index: n, anchor, dir: cast.facing, delay_s: 0.0 };
        match motion {
            Some((h, l)) => out.extend(h.spawn_along(l, plan, cast, &launch, base)?),
            None => out.extend(base),
        }
    }
    Ok(out)
}

fn area_units(layer: &Layer, cfg: &Cfg, plan: &GenericPlan, cast: &CastInput) -> Result<Vec<EffectUnit>, String> {
    let mp = &layer.plans[cfg.slot_plan(0)?];
    let mut out = Vec::new();
    for (index, target) in cfg.area_targets(cast).into_iter().enumerate() {
        let dx = target[0] - cast.origin[0];
        let dz = target[2] - cast.origin[2];
        let dist_world = dx.hypot(dz);
        let dir = norm(dx, dz, cast.facing);
        if mp.vel <= 0 || dist_world <= 1e-4 {
            let mut stationary = mp.clone();
            if dist_world <= 1e-4 && mp.vel > 0 {
                stationary.vel = 0;
                stationary.subtiles_per_frame = 0.0;
                stationary.speed_world_per_s = 0.0;
                stationary.range_frames = 1.0;
            }
            let launch = Launch { index, anchor: target, dir, delay_s: 0.0 };
            out.extend(straight_units(&stationary, cast, &launch));
            continue;
        }
        let stored_vel = ((i64::from(mp.vel) << 8) * 75 / 100).max(1) as f32;
        let dist_subtiles = dist_world / SUBTILE;
        let frames = ((dist_subtiles * 65536.0) / (16.0 * stored_vel)).max(1.0);
        let life_s = frames / CLASSIC_HZ;
        let mut lob = mp.clone();
        lob.accel = 0;
        lob.range_frames = frames;
        // Scale speed by distance/life_s so clamped 1-frame lobs still land at `target`.
        lob.speed_world_per_s = dist_world / life_s;
        let launch = Launch { index, anchor: cast.origin, dir, delay_s: 0.0 };
        match motion_of(layer, &mp.missile) {
            Some((h, l)) if !matches!(l.func, 1 | 5 | 11) => out.extend(h.spawn(l, plan, cast, &launch)?),
            _ => out.extend(straight_units(&lob, cast, &launch)),
        }
    }
    Ok(out)
}

impl CltDo for Family {
    fn ids(&self) -> &'static [u32] {
        self.ids
    }

    fn refused(&self) -> &'static [(u32, &'static str)] {
        self.refused
    }

    fn plan(&self, cx: &Ctx, func: u32) -> Result<Layer, String> {
        if !self.ids.contains(&func) {
            return Err(format!("cltdofunc {func}: not a registered id of this family"));
        }
        let mut layer = Layer::new(func, "");
        let cfg = self.kind.configure(cx, &mut layer)?;
        layer.data = Some(Arc::new(cfg));
        Ok(layer)
    }

    fn spawn(&self, layer: &Layer, plan: &GenericPlan, cast: &CastInput) -> Result<Vec<EffectUnit>, String> {
        let cfg = layer.data.as_ref().and_then(|d| d.downcast_ref::<Cfg>()).ok_or_else(|| format!("cltdofunc {}: layer carries no plan", layer.func))?;
        match cfg.kind {
            Kind::Spread { .. } => return druid::spawn_spread(&layer.plans[0], cast),
            Kind::Lanes { random } => return lane_units(layer, plan, &layer.plans[cfg.slot_plan(0)?], cast, cfg.count as usize, random, cfg.size),
            Kind::Area => return area_units(layer, cfg, plan, cast),
            _ => {}
        }
        let mut out = Vec::new();
        for (index, place) in cfg.places(cast)?.into_iter().enumerate() {
            let mp = &layer.plans[place.plan];
            let launch = Launch { index, anchor: place.anchor, dir: place.dir, delay_s: place.delay_s };
            match motion_of(layer, &mp.missile) {
                Some((h, l)) => out.extend(h.spawn(l, plan, cast, &launch)?),
                None => out.extend(straight_units(mp, cast, &launch)),
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------- registry

const fn family(ids: &'static [u32], kind: Kind) -> Family {
    Family { ids, kind, refused: &[] }
}

/// 3 Ass_Melee_TargetValidate, 16 Ama_PlayDoSound, 21 Ama_Impale, 37 Pal_HolyBolt_Melee, 39 Bar_DoubleSwing_Sound, 45 Bar_Whirlwind_EndCollision, 46 Mon_ResetAnimSpeed, 47 Mon_AdvanceFrameMetrics, 49 Mon_SetSequenceFromCalc, 50 Mon_RemoveCollisionAtParam, 52 Mon_AdvanceFrameMetrics2, 59 Mon_ChargeAnim, 62 Mon_MeleeRepeat, 64 Mon_BaalTaunt_AnimCycle.
static INERT: Family = family(&[3, 16, 21, 37, 39, 45, 46, 47, 49, 50, 52, 59, 62, 64], Kind::Inert);
/// 31 Nec_TargetedMissileAtParam, 33 Nec_PoisonExplosion, 79 EMon_MissileAtParamSP1: cltmissilea at the target coordinates.
static AT_TARGET: Family = family(&[31, 33, 79], Kind::AtTarget { slots: &[0], overlay: false });
/// 78 EMon_MissileAtParam: cltmissilea then cltmissileb at the target coordinates.
static AT_TARGET_AB: Family = family(&[78], Kind::AtTarget { slots: &[0, 1], overlay: false });
/// 36 Pal_FistOfHeavens: cltmissilea at the target and the prgoverlay on it.
static FIST: Family = family(&[36], Kind::AtTarget { slots: &[0], overlay: true });
/// 6 Ass_AuraLevel_SpawnMissileCharge: cltmissilea at the caster (a fresh cast, charge counter 0).
static AT_CASTER: Family = family(&[6], Kind::AtCaster { slots: &[0] });
/// 73 EMon_CastAttackMissileB: cltmissileb at the caster.
static AT_CASTER_B: Family = family(&[73], Kind::AtCaster { slots: &[1] });
/// 18 Ama_GuidedArrow, 27 Sor_MissileWithChargeCount, 29 Sor_SimpleMakeMissile, 57 Mon_DirectionalBeam, 66 Mon_ArrowModifier_MakeMissile, 113 bolt: cltmissilea from the caster toward the target.
static TOWARD: Family = family(&[18, 27, 29, 57, 66, 113], Kind::Toward { no_lift: false });
/// 72 EMon_MissileAtOwnerWithZ: cltmissilea at the owner (lob rows), no Z drop.
static TOWARD_OWNER: Family = family(&[72], Kind::Toward { no_lift: true });
/// 51 Mon_JumpMissileTowardTarget.
static JUMP: Family = family(&[51], Kind::Jump);
/// 70 EMon_PerpendicularMissile, 81 EMon_PerpendicularMissile2.
static PERPENDICULAR: Family = family(&[70, 81], Kind::Perpendicular);
/// 26 Sor_FrostNova (the Fire Wall maker pair body): two makers from the target along the perpendicular and the sub-missile.
static FIRE_WALL: Family = family(&[26], Kind::FireWall);
/// 5 Ass_AuraLevel_SpawnMissileRandom (SKILL_SpawnRandomMissilesInArea).
static AREA: Family = family(&[5], Kind::Area);
/// 23 Sor_LinearMissileCount (SKILLSMON_SetMissilePathLinear).
static LANES: Family = family(&[23], Kind::Lanes { random: false });
/// 58 Mon_RandomScatterMissiles (SKILLSMON_SetMissilePathRandom).
static LANES_RANDOM: Family = family(&[58], Kind::Lanes { random: true });
/// 55 Mon_RingMissileSpray.
static RING: Family = family(&[55], Kind::Ring);
/// 61 Mon_RadialMissileExplosion.
static RADIAL: Family = family(&[61], Kind::Radial);
/// 75 EMon_ScreenShake: radial cltmissilea and/or castoverlay at the caster.
static RADIAL_SHAKE: Family = family(&[75], Kind::RadialShake);
/// 83: returns 0 without a confirmed target unit and falls through to srvmissile[0] when present.
static TARGET_FALLBACK: Family = family(&[83], Kind::Inert);
/// 60 Mon_LineMissileSpread.
static LINE: Family = family(&[60], Kind::Line);
/// 54 Mon_RandomDualMissile.
static DUAL: Family = family(&[54], Kind::Dual);
/// 63 Mon_ScatterDoubleMissile (SKILLS_CreateMissileScatter radius 2 x 1 and radius 4 x 5; the 16-unit quadrant sub-offsets are not applied).
static SCATTER: Family = family(&[63], Kind::Scatter);
/// 76 EMon_DelayedLineMissileChain.
static CHAIN: Family = family(&[76], Kind::Chain);
/// 67 Dru_ShapeShift_FwdArc (Firestorm lead), 68 / 69 Twister and Tornado spreads (SKILLSDRU_CltCreateElementalMissiles).
static SPREAD_LEAD: Family = family(&[67], Kind::Spread { lead: true });
static SPREAD: Family = family(&[68, 69], Kind::Spread { lead: false });

const WEAPON: &str = "reads the equipped weapon and ammo (missile type, arrow modifier skill, drawn state); the cast input carries no item state";
const TARGET_CLASS: &str = "the missile count and size follow the targeted corpse's monster size class (monstats2 isSmall / large) from the client unit table";
const D2R_NATIVE: &str = "client do slot above the reconstructed 1.13c table (it ends at 96): D2R-native or plugin function, no recoverable source semantics";

/// Slots whose source needs runtime unit, scene or item state the presentation seam does not carry, or has no source.
static REFUSALS: Family = Family {
    ids: &[],
    kind: Kind::Inert,
    refused: &[
        (1, WEAPON),
        (2, WEAPON),
        (42, WEAPON),
        (32, TARGET_CLASS),
        (43, "the leap arc particle follows the unit's server path landing and the skill flag state machine (dynamic path state)"),
        (44, "the leap arc particle follows the unit's server path landing and the skill flag state machine (dynamic path state)"),
        (48, "the spawn offset reads the casting monster's animation frame and composite frame tables"),
        (56, "fires on every Nth repeated client call through a per-cast call counter (skill Param1)"),
        (71, "falling missile with a Z arc over the missile's animation frames (cltcalc Z plus particle height)"),
        (74, "offsets the missile to the target unit's sprite position after a distance-checked CastAttack (live target unit)"),
        (94, "the missile row is cltmissilea plus the casting monster's runtime Components[10] index"),
        (95, "the missile row is cltmissilea plus the casting monster's runtime Components[11] index"),
        (97, D2R_NATIVE),
        (98, D2R_NATIVE),
        (99, D2R_NATIVE),
        (100, D2R_NATIVE),
        (101, D2R_NATIVE),
        (102, D2R_NATIVE),
        (103, D2R_NATIVE),
        (104, D2R_NATIVE),
        (105, D2R_NATIVE),
        (106, D2R_NATIVE),
        (108, D2R_NATIVE),
        (109, D2R_NATIVE),
    ],
};

static ENTRIES: Registry<dyn CltDo> = &[
    &INERT,
    &AT_TARGET,
    &AT_TARGET_AB,
    &FIST,
    &AT_CASTER,
    &AT_CASTER_B,
    &TOWARD,
    &TOWARD_OWNER,
    &JUMP,
    &PERPENDICULAR,
    &FIRE_WALL,
    &AREA,
    &LANES,
    &LANES_RANDOM,
    &RING,
    &RADIAL,
    &RADIAL_SHAKE,
    &TARGET_FALLBACK,
    &LINE,
    &DUAL,
    &SCATTER,
    &CHAIN,
    &SPREAD_LEAD,
    &SPREAD,
    &REFUSALS,
];

pub(crate) fn register() -> Registry<dyn CltDo> {
    ENTRIES
}

#[cfg(test)]
mod tests {
    use super::super::{audit, coverage, lookup, FuncKind, Tables};
    use super::*;
    use crate::map_particles::cast::{Release, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
    use serde_json::json;
    use std::collections::{BTreeMap, BTreeSet};

    /// Every distinct non-zero cltdofunc id of the installed skills table outside family A.
    const TABLE_IDS: [u32; 69] = [
        1, 2, 3, 5, 6, 16, 18, 21, 23, 26, 27, 29, 31, 32, 33, 36, 37, 39, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 66, 68, 69, 70, 71, 72, 73, 74, 75, 76, 78, 79, 81, 83, 94, 95, 97, 98, 99, 100, 101,
        102, 103, 104, 105, 106, 108, 109, 113,
    ];
    const FAMILY_A: [u32; 5] = [17, 28, 19, 25, 30];

    const SKILLS: &str = "skill\t*Id\tcltdofunc\tcltmissilea\tcltmissileb\tParam1\tParam2\tcalc1\tcalc2\tcltcalc2\tprgcalc1\taurarangecalc\n\
        inert\t801\t3\t\t\t\t\t\t\t\t\t\n\
        counted\t802\t23\tbolt\t\t4\t2\tpar1+(lvl-1)*par2\t\t\t\t\n\
        bad\t803\t23\tbolt\t\t\t\trand(1,2)\t\t\t\t\n\
        lifted\t804\t72\tbolt\t\t\t\t\t\t7\t\t\n";
    const MISSILES: &str = "Missile\tVel\tRange\nbolt\t10\t30\n";

    fn files() -> BTreeMap<String, Vec<u8>> {
        BTreeMap::from([
            (SKILLS_TXT.to_string(), SKILLS.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), MISSILES.as_bytes().to_vec()),
            (MISSILES_JSON.to_string(), json!({}).to_string().into_bytes()),
        ])
    }

    fn with_ctx<T>(id: u32, f: impl FnOnce(&Ctx) -> T) -> T {
        let files = files();
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let tables = Tables::read(&read).unwrap();
        let skill = tables.skill(id).unwrap();
        let cx = Ctx { read: &read, tables: &tables, skill, id, name: skill.get("skill").map(String::as_str).unwrap_or(""), lvl: 3 };
        f(&cx)
    }

    fn cast() -> CastInput {
        CastInput {
            origin: [100.0, 0.0, 100.0],
            target: [120.0, 0.0, 100.0],
            facing: [1.0, 0.0, 0.0],
            release: Release { time: 0.0, bone: String::new(), offset: [0.0; 3] },
            release_rel: None,
            clip: String::new(),
            clip_s: 1.0,
            caster: None,
            grid: None,
        }
    }

    fn cfg(kind: Kind) -> Cfg {
        Cfg { kind, slot: [Some(0), Some(1), None, None], extra: Some(2), count: 3, radius: 4, spacing: 2, step_frames: 5, rings: Vec::new(), size: 1 }
    }

    #[test]
    fn ids_and_refusals_are_disjoint_and_leave_family_a_alone() {
        assert_eq!(audit(), Vec::<String>::new());
        let (ids, refused) = coverage(FuncKind::CltDo);
        let ours: BTreeSet<u32> = register().iter().flat_map(|h| h.ids()).copied().collect();
        let refusals: BTreeSet<u32> = register().iter().flat_map(|h| h.refused()).map(|(id, _)| *id).collect();
        assert!(ours.is_disjoint(&refusals));
        assert!(FAMILY_A.iter().all(|a| !ours.contains(a) && !refusals.contains(a)));
        assert!(ours.iter().all(|id| ids.contains(id)) && refusals.iter().all(|id| refused.iter().any(|(r, _)| r == id)));
        assert!(register().iter().flat_map(|h| h.refused()).all(|(_, why)| why.len() > 20));
    }

    #[test]
    fn every_table_id_outside_family_a_is_ported_or_refused() {
        let decided: BTreeSet<u32> = register().iter().flat_map(|h| h.ids().iter().copied().chain(h.refused().iter().map(|(id, _)| *id))).collect();
        let missing: Vec<u32> = TABLE_IDS.iter().copied().filter(|id| !decided.contains(id)).collect();
        assert_eq!(missing, Vec::<u32>::new());
        assert_eq!(TABLE_IDS.iter().collect::<BTreeSet<_>>().len(), TABLE_IDS.len());
    }

    #[test]
    fn lookup_names_the_reason_of_a_refused_id() {
        let all = || register().iter().copied();
        let err = |f| lookup(FuncKind::CltDo, f, all(), |h| h.ids(), |h| h.refused()).map(|_| ()).unwrap_err();
        assert!(err(97).contains("D2R-native"));
        assert!(err(32).contains("monster size class"));
        for ported in [26, 33, 75, 83, 113] {
            assert!(lookup(FuncKind::CltDo, ported, all(), |h| h.ids(), |h| h.refused()).is_ok(), "{ported}");
        }
    }

    #[test]
    fn calc_columns_use_the_shared_evaluator() {
        with_ctx(802, |cx| assert_eq!(eval(cx, "calc1"), Ok(8)));
        with_ctx(802, |cx| assert_eq!(count_of(cx, "calc1"), Ok(8)));
        let err = with_ctx(803, |cx| eval(cx, "calc1")).unwrap_err();
        assert!(err.contains("bad") && err.contains("calc1"), "{err}");
    }

    #[test]
    fn inert_family_plans_without_units_and_a_z_lift_is_refused() {
        let layer = with_ctx(801, |cx| INERT.plan(cx, 3)).unwrap();
        assert!(layer.plans.is_empty() && layer.children.is_empty());
        let cfg = layer.data.as_ref().and_then(|d| d.downcast_ref::<Cfg>()).unwrap();
        assert_eq!(cfg.places(&cast()), Ok(Vec::new()));
        let err = with_ctx(804, |cx| TOWARD_OWNER.plan(cx, 72)).unwrap_err();
        assert!(err.contains("cltcalc2 = 7"), "{err}");
        assert!(with_ctx(801, |cx| TOWARD.plan(cx, 3)).unwrap_err().contains("not a registered id"));
    }

    #[test]
    fn fire_wall_makers_leave_the_target_both_ways_with_the_sub_missile() {
        let places = cfg(Kind::FireWall).places(&cast()).unwrap();
        assert_eq!(places.len(), 3);
        assert_eq!((places[0].dir, places[1].dir), ([0.0, 0.0, -1.0], [0.0, 0.0, 1.0]));
        assert!(places.iter().all(|p| p.anchor == cast().target));
        assert_eq!(places[2].plan, 2);
    }

    #[test]
    fn perpendicular_and_toward_start_at_the_caster() {
        let perpendicular = cfg(Kind::Perpendicular).places(&cast()).unwrap();
        assert_eq!((perpendicular[0].anchor, perpendicular[0].dir), (cast().origin, [0.0, 0.0, 1.0]));
        let toward = cfg(Kind::Toward { no_lift: false }).places(&cast()).unwrap();
        assert_eq!(toward[0].dir, [1.0, 0.0, 0.0]);
        let target = cfg(Kind::AtTarget { slots: &[0, 1], overlay: true }).places(&cast()).unwrap();
        assert_eq!(target.iter().map(|p| p.plan).collect::<Vec<_>>(), vec![0, 1, 2]);
        let jump = cfg(Kind::Jump).places(&cast()).unwrap();
        assert_eq!(jump[0].anchor, [108.0, 0.0, 100.0]);
    }

    #[test]
    fn area_points_are_seeded_inside_the_radius_and_clear_of_the_caster() {
        let c = cfg(Kind::Area);
        let (a, b) = (c.area_targets(&cast()), c.area_targets(&cast()));
        assert_eq!(a, b);
        assert!(a.len() <= 3);
        for p in &a {
            assert!((p[0] - 120.0).abs() <= 4.0 * SUBTILE && (p[2] - 100.0).abs() <= 4.0 * SUBTILE);
            let d = [(p[0] - 100.0) / SUBTILE, (p[2] - 100.0) / SUBTILE];
            assert!(d[0] * d[0] + d[1] * d[1] >= 4.0);
        }
    }

    #[test]
    fn area_lob_scatters_from_origin_and_lands_hit44_child_at_target_point() {
        let skills = "skill\t*Id\tsrvdofunc\tcltdofunc\tcltmissilea\tprgcalc1\taurarangecalc\n\
            area_multi\t820\t60\t5\tair_carrier\t3\t20\n\
            area_single\t821\t60\t5\tair_carrier\t1\t20\n\
            area_small_r\t822\t60\t5\tair_carrier\t3\t1\n\
            area_zero_vel\t823\t60\t5\tstatic_carrier\t1\t20\n";
        let missiles = "Missile\t*ID\tCelFile\tVel\tRange\tpCltDoFunc\tpCltHitFunc\tCltHitSubMissile1\n\
            air_carrier\t1\tnull\t24\t40\t1\t44\tground_unit\n\
            static_carrier\t2\tnull\t0\t10\t1\t44\tground_unit\n\
            ground_unit\t3\t\t0\t200\t1\t\t\n";
        let vfx = json!({"entities": [{"name": "entity_root", "components": [{"type": "VfxDefinitionComponent", "filename": "fx/ground_unit.particles"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({"air_carrier": "null", "static_carrier": "null", "ground_unit": "ent_ground"}).to_string().into_bytes(),
            ),
            ("data/hd/missiles/ent_ground.json".to_string(), vfx),
            ("data/hd/missiles/null.json".to_string(), empty),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let c = cast();

        // Multi-point scatter: each hit-44 child spawns at its scattered landing point `p`.
        let gp = super::super::plan(&read, 820, 1).unwrap();
        let expected_cfg = Cfg { kind: Kind::Area, slot: [Some(0), None, None, None], extra: None, count: 3, radius: 20, spacing: 1, step_frames: 1, rings: Vec::new(), size: 1 };
        let expected_pts = expected_cfg.area_targets(&c);
        assert!(!expected_pts.is_empty());
        let units = gp.spawn(&c).unwrap();
        assert_eq!(units.len(), expected_pts.len());
        let stored_vel = ((24i64 << 8) * 75 / 100) as f32;
        for (u, &p) in units.iter().zip(&expected_pts) {
            assert_eq!(u.program, "fx/ground_unit.particles");
            assert!((u.anchor[0] - p[0]).abs() < 1e-3 && (u.anchor[2] - p[2]).abs() < 1e-3, "expected child at {p:?}, got {:?}", u.anchor);
            let dist_sub = (p[0] - c.origin[0]).hypot(p[2] - c.origin[2]) / SUBTILE;
            let expected_delay = ((dist_sub * 65536.0) / (16.0 * stored_vel)).max(1.0) / CLASSIC_HZ;
            assert!((u.delay_s - expected_delay).abs() < 1e-4, "expected lob delay {expected_delay}, got {}", u.delay_s);
        }

        // Single-point branch (count == 1 or radius < 2): lands directly at cast.target.
        for id in [821, 822] {
            let units = super::super::plan(&read, id, 1).unwrap().spawn(&c).unwrap();
            assert_eq!(units.len(), 1);
            assert!((units[0].anchor[0] - c.target[0]).abs() < 1e-3 && (units[0].anchor[2] - c.target[2]).abs() < 1e-3);
            let expected_delay = ((10.0 * 65536.0) / (16.0 * stored_vel)).max(1.0) / CLASSIC_HZ;
            assert!((units[0].delay_s - expected_delay).abs() < 1e-4);
        }

        // Edge cases: zero velocity, coincident origin == target, and count == 0 produce finite results.
        let zvel = super::super::plan(&read, 823, 1).unwrap().spawn(&c).unwrap();
        assert_eq!(zvel.len(), 1);
        assert_eq!(zvel[0].anchor, c.target);
        assert!(zvel[0].delay_s.is_finite());

        let mut at_origin = c.clone();
        at_origin.target = at_origin.origin;
        let same = super::super::plan(&read, 821, 1).unwrap().spawn(&at_origin).unwrap();
        assert_eq!(same.len(), 1);
        assert_eq!(same[0].anchor, at_origin.origin);
        assert!(same[0].anchor.iter().all(|v| v.is_finite()) && same[0].delay_s.is_finite());

        let zero_cfg = Cfg { kind: Kind::Area, slot: [Some(0), None, None, None], extra: None, count: 0, radius: 20, spacing: 1, step_frames: 1, rings: Vec::new(), size: 1 };
        assert!(zero_cfg.area_targets(&c).is_empty());
    }

    #[test]
    fn ring_spray_and_radial_tables() {
        let mut c = cfg(Kind::Ring);
        c.count = 1;
        let one = c.places(&cast()).unwrap();
        assert_eq!(one.len(), 8);
        assert_eq!(one[0].dir, [0.0, 0.0, 1.0]);
        c.count = 2;
        assert_eq!(c.places(&cast()).unwrap().len(), 16);
        let radial = cfg(Kind::Radial).places(&cast()).unwrap();
        assert_eq!(radial.len(), 64);
        assert!(radial.iter().all(|p| (p.dir[0].hypot(p.dir[2]) - 1.0).abs() < 1e-4));
    }

    #[test]
    fn line_spread_steps_follow_the_target_octant() {
        assert_eq!(line_steps([5, 0]), [2, 0]);
        assert_eq!(line_steps([-5, 0]), [-2, 0]);
        assert_eq!(line_steps([0, -3]), [0, 2]);
        assert_eq!(line_steps([-4, -4]), [-2, 2]);
        assert_eq!(line_steps([3, 3]), [2, -2]);
        let line = cfg(Kind::Line).places(&cast()).unwrap();
        assert_eq!(line.len(), 3);
        let mut at_caster = cast();
        at_caster.target = at_caster.origin;
        assert!(cfg(Kind::Line).places(&at_caster).unwrap_err().contains("at the caster"));
    }

    #[test]
    fn chain_links_are_spaced_delayed_and_closed_by_the_target_missile() {
        let places = cfg(Kind::Chain).places(&cast()).unwrap();
        assert_eq!(places.iter().filter(|p| p.plan == 1).count(), 4);
        assert_eq!(places.last().unwrap().plan, 0);
        assert!((places[1].delay_s - 5.0 / CLASSIC_HZ).abs() < 1e-6 && places[1].anchor == [108.0, 0.0, 100.0]);
        assert_eq!(places.last().unwrap().anchor, cast().target);
    }

    #[test]
    fn dual_and_scatter_are_deterministic_per_cast() {
        let (a, b) = (cfg(Kind::Dual).places(&cast()).unwrap(), cfg(Kind::Dual).places(&cast()).unwrap());
        assert_eq!((a.len(), a), (2, b));
        let scatter = cfg(Kind::Scatter).places(&cast()).unwrap();
        assert_eq!((scatter.iter().filter(|p| p.plan == 0).count(), scatter.iter().filter(|p| p.plan == 1).count()), (1, 5));
    }

    #[test]
    fn the_ring_velocity_override_is_a_stored_velocity() {
        assert_eq!((override_vel(12), override_vel(3), override_vel(1)), (4, 1, 1));
    }

    fn ported_files() -> BTreeMap<String, Vec<u8>> {
        let skills = "skill\t*Id\tsrvdofunc\tlob\tsrvmissile\tcltdofunc\tcltmissilea\tcastoverlay\tParam1\tParam2\tParam3\tParam4\n\
            burst33\t811\t63\t\t\t33\tburst\t\t\t\t\t\n\
            shake75_ring\t812\t20\t\t\t75\tbolt\t\t4\t5\t20\t15\n\
            shake75_ovl\t813\t20\t\t\t75\t\tstomp_dust\t4\t5\t25\t15\n\
            fall83\t814\t65\t\tbolt\t83\t\t\t\t\t\t\n\
            fall83_lob\t815\t65\t1\tbolt\t83\t\t\t\t\t\t\n\
            fall83_bare\t816\t65\t\t\t83\t\t\t\t\t\t\n\
            bolt113\t817\t8\t\t\t113\tbolt\t\t\t\t\t\n";
        let missiles = "Missile\tVel\tRange\nbolt\t12\t30\nburst\t0\t15\n";
        let overlays = "overlay\tFilename\tAnimRate\tCharacter\nstomp_dust\tstompdust\t256\tcommon\n";
        let vfx = |fx: &str| json!({"entities": [{"name": "entity_root", "components": [{"type": "VfxDefinitionComponent", "filename": fx}]}]}).to_string().into_bytes();
        BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (MISSILES_JSON.to_string(), json!({"bolt": "ent_bolt", "burst": "ent_burst"}).to_string().into_bytes()),
            ("data/hd/missiles/ent_bolt.json".to_string(), vfx("fx/bolt.particles")),
            ("data/hd/missiles/ent_burst.json".to_string(), vfx("fx/burst.particles")),
            ("data/global/excel/overlay.txt".to_string(), overlays.as_bytes().to_vec()),
            ("data/hd/overlays/common/stomp_dust.json".to_string(), vfx("fx/stomp_dust.particles")),
            ("data/global/overlays/stompdust.dcc".to_string(), vec![0x74, 6, 1, 14, 0, 0, 0]),
        ])
    }

    #[test]
    fn cltdofunc_33_75_83_and_113_resolve_and_spawn() {
        let files = ported_files();
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let c = cast();
        let burst = super::super::plan(&read, 811, 1).unwrap().spawn(&c).unwrap();
        assert_eq!(burst.len(), 1);
        assert_eq!((burst[0].anchor, burst[0].program.as_str()), (c.target, "fx/burst.particles"));

        let ring_gp = super::super::plan(&read, 812, 1).unwrap();
        let ring_nums = ring_gp.layers.iter().find_map(|b| match b {
            Bound::CltDo(_, l) => Some(l.nums.clone()),
            _ => None,
        });
        assert_eq!(ring_nums, Some(vec![4, 5, 20, 15]));
        let ring_units = ring_gp.spawn(&c).unwrap();
        assert_eq!(ring_units.len(), 64);
        assert!(ring_units.iter().all(|u| u.anchor == c.origin && u.program == "fx/bolt.particles"));

        let ovl_units = super::super::plan(&read, 813, 1).unwrap().spawn(&c).unwrap();
        assert_eq!(ovl_units.len(), 1);
        assert_eq!((ovl_units[0].anchor, ovl_units[0].program.as_str()), (c.origin, "fx/stomp_dust.particles"));

        let f83 = super::super::plan(&read, 814, 1).unwrap();
        let f83_units = f83.spawn(&c).unwrap();
        assert_eq!(f83_units.len(), 1);
        assert_eq!((f83_units[0].anchor, f83_units[0].program.as_str()), (c.origin, "fx/bolt.particles"));
        let f83_lob = super::super::plan(&read, 815, 1).unwrap();
        assert!(f83_lob.create.lob());
        assert_eq!(f83_lob.spawn(&c).unwrap().len(), 1);
        assert!(super::super::plan(&read, 816, 1).unwrap_err().contains("srvdofunc 65"));

        let b113 = super::super::plan(&read, 817, 1).unwrap().spawn(&c).unwrap();
        assert_eq!(b113.len(), 1);
        assert_eq!((b113[0].anchor, b113[0].motion.path(0.2).1, b113[0].program.as_str()), (c.origin, c.facing, "fx/bolt.particles"));
    }

    #[test]
    fn cltdo_b_allows_multi_hop_always_explode_carrier_and_rejects_orphan_null() {
        let skills = "skill\t*Id\tsrvdofunc\tcltdofunc\tcltmissilea\n\
            hop_exp\t818\t8\t29\thop_a\n\
            dead_null\t819\t8\t29\tdead_a\n";
        let missiles = "Missile\t*ID\tCelFile\tVel\tRange\tpCltDoFunc\tpCltHitFunc\tCltHitSubMissile1\tAlwaysExplode\tExplosionMissile\n\
            hop_a\t1\tnull\t10\t4\t1\t3\thop_b\t\t\n\
            hop_b\t2\tnull\t10\t4\t1\t\t\t1\tburst\n\
            dead_a\t3\tnull\t10\t4\t1\t3\t\t\t\n\
            burst\t4\t\t0\t12\t\t\t\t\t\n";
        let vfx = json!({"entities": [{"name": "entity_root", "components": [{"type": "VfxDefinitionComponent", "filename": "fx/burst.particles"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({"hop_a": "null", "hop_b": "null", "dead_a": "null", "burst": "ent_burst"}).to_string().into_bytes(),
            ),
            ("data/hd/missiles/ent_burst.json".to_string(), vfx),
            ("data/hd/missiles/null.json".to_string(), empty),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let gp = super::super::plan(&read, 818, 1).unwrap();
        let units = gp.spawn(&cast()).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].program, "fx/burst.particles");
        assert_eq!(super::super::plan(&read, 819, 1).unwrap_err(), "data/hd/missiles/null.json: no program");
    }

    #[test]
    fn lanes_23_composes_with_pcltdofunc19_submissiles() {
        let skills = "skill\t*Id\tsrvdofunc\tcltdofunc\tcltmissilea\tcalc1\n\
            lane_orb\t820\t8\t23\tlane_bolt\t12\n";
        let missiles = "Missile\t*ID\tVel\tRange\tSize\tpCltDoFunc\tCltParam1\tCltParam2\tCltSubMissile1\n\
            lane_bolt\t1\t20\t25\t1\t19\t5\t7\tlane_shard\n\
            lane_shard\t2\t12\t10\t1\t1\t\t\t\n";
        let vfx = |fx: &str| json!({"entities": [{"name": "r", "components": [{"type": "VfxDefinitionComponent", "filename": fx}]}]}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (MISSILES_JSON.to_string(), json!({"lane_bolt": "e_bolt", "lane_shard": "e_shard"}).to_string().into_bytes()),
            ("data/hd/missiles/e_bolt.json".to_string(), vfx("fx/bolt.particles")),
            ("data/hd/missiles/e_shard.json".to_string(), vfx("fx/shard.particles")),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let cast_fx = crate::map_particles::castapi::GenericCast::resolve_at(&read, 820, 1).unwrap();
        let units = cast_fx.spawn(&cast()).unwrap();
        let bolts: Vec<&EffectUnit> = units.iter().filter(|u| u.program == "fx/bolt.particles").collect();
        let shards: Vec<&EffectUnit> = units.iter().filter(|u| u.program == "fx/shard.particles").collect();
        assert!(bolts.len() >= 10, "distinct zigzag lanes: {}", bolts.len());
        assert!(shards.len() > bolts.len(), "periodic sub-missiles emitted along lanes: {} shards for {} bolts", shards.len(), bolts.len());
        assert!(shards.iter().any(|s| (s.anchor[2] - 101.0).abs() > 1.0), "sub-missiles follow off-axis zigzag lanes");
    }
}
