//! pCltDoFunc 1, 19, 5, 8, 20, 50, 6, 9, 4, 11, 52: the client missile do functions that fly, scatter or trail child missiles.
use super::{missile_layers, straight_units, Bound, Ctx, GenericPlan, Launch, Layer, MissDo, PlanGuard, Registry, Row};
use crate::map_particles::cast::{aim_q12, hd_missile, int, q16_world, step_q16, stored_vel, MissilePlan, OrbTick, SPIRAL_FIRST_INDEX};
use crate::map_particles::castapi::chargedbolt::{world_cell, Seed, PATH_HIGH_SEED};
use crate::map_particles::castapi::druid::cell_children;
use crate::map_particles::castapi::meteor::MeteorFall;
use crate::map_particles::castapi::{CastInput, EffectMotion, EffectUnit, Fixed, Straight};
use crate::map_particles::diablo::{ring_dir, CLASSIC_HZ, RING_X, RING_Y};
use std::collections::BTreeSet;
use std::sync::Arc;

/// The ids this file owns, in the order of the plan node.
const IDS: &[u32] = &[1, 19, 5, 8, 20, 50, 6, 9, 4, 11, 52];
/// World units per classic subtile (x -> world x, y -> world z).
const SUBTILE: f32 = 2.0;

pub(crate) struct Motion;
static HANDLER: Motion = Motion;
static ENTRIES: Registry<dyn MissDo> = &[&HANDLER];

pub(crate) fn register() -> Registry<dyn MissDo> {
    ENTRIES
}

/// Numbers of one missiles.txt row read at plan time (formulas resolved at the skill level).
#[derive(Debug)]
struct Params {
    /// CltParam1..5.
    clt: [i32; 5],
    init_steps: i32,
    /// CltSubMissile1..3 as named in the row.
    sub: [Option<String>; 3],
    /// pCltDoFunc 50: (spawn interval frames, aura range subtiles) after the skills.txt fallbacks.
    aura: (i32, i32),
}

impl MissDo for Motion {
    fn ids(&self) -> &'static [u32] {
        IDS
    }

    fn plan(&self, cx: &Ctx, func: u32, missile: &Row) -> Result<Layer, String> {
        plan_layer(cx, func, missile)
    }

    fn spawn(&self, layer: &Layer, plan: &GenericPlan, cast: &CastInput, launch: &Launch) -> Result<Vec<EffectUnit>, String> {
        self.spawn_along(layer, plan, cast, launch, Vec::new())
    }

    fn spawn_along(&self, layer: &Layer, plan: &GenericPlan, cast: &CastInput, launch: &Launch, base: Vec<EffectUnit>) -> Result<Vec<EffectUnit>, String> {
        let own = plan
            .plans()
            .into_iter()
            .find(|p| p.missile.eq_ignore_ascii_case(&layer.missile))
            .ok_or_else(|| format!("pCltDoFunc {} missile {} has no plan", layer.func, layer.missile))?;
        run_with_base(layer, own, plan, cast, launch, (!base.is_empty()).then_some(base))
    }
}

/// The row with its `Range` and `Vel` formulas (`90+25*lvl`, `par2`) evaluated at the skill level.
pub(super) fn resolved(cx: &Ctx, row: &Row) -> Result<Row, String> {
    let params: [i32; 8] = std::array::from_fn(|k| int(cx.skill, &format!("Param{}", k + 1)).unwrap_or(0));
    let mut out = row.clone();
    for column in ["Range", "Vel"] {
        let Some(formula) = row.get(column).filter(|v| !v.is_empty() && v.parse::<i32>().is_err()) else { continue };
        let value = super::skill_calc(formula, &params, cx.lvl as i32)
            .map_err(|e| format!("missile {}: {column} {formula:?}: {e}", row.get("Missile").map_or("", String::as_str)))?;
        out.insert(column.to_string(), value.to_string());
    }
    Ok(out)
}

/// The program of a sub-missile row: a flight when it has a velocity, else a standing unit; `None` for dead-end null or unmapped rows.
fn child_plan(cx: &Ctx, name: &str) -> Result<Option<MissilePlan>, String> {
    let row = cx.tables.missile(name)?;
    match super::create::child_row_plan(cx, row, None) {
        Ok(plan) => Ok(plan),
        Err(e) if hd_missile(&cx.tables.map, name).is_none() && e.contains(" has no entry for ") => Ok(None),
        Err(e) => Err(e),
    }
}

/// skills.txt fallbacks of the pCltDoFunc 50 interval (`calc4`) and aura range (`aurarangecalc`), each at least 1.
fn aura_of(cx: &Ctx, clt: &[i32; 5]) -> Result<(i32, i32), String> {
    let params: [i32; 8] = std::array::from_fn(|k| int(cx.skill, &format!("Param{}", k + 1)).unwrap_or(0));
    let calc = |column: &str| {
        let formula = cx.skill.get(column).map_or("", String::as_str);
        super::skill_calc(formula, &params, cx.lvl as i32).map(|v| v.max(1)).map_err(|e| format!("skills.txt {column}: {e}"))
    };
    let every = if clt[0] > 0 { clt[0] } else { calc("calc4")? };
    let range = if clt[1] > 0 { clt[1] } else { calc("aurarangecalc")? };
    Ok((every, range))
}

fn plan_layer(cx: &Ctx, func: u32, missile: &Row) -> Result<Layer, String> {
    let name = missile.get("Missile").cloned().unwrap_or_default();
    let _guard = PlanGuard::enter(&name)?;
    let row = resolved(cx, missile)?;
    let clt: [i32; 5] = std::array::from_fn(|i| int(&row, &format!("CltParam{}", i + 1)).unwrap_or(0));
    let sub: [Option<String>; 3] = std::array::from_fn(|i| row.get(&format!("CltSubMissile{}", i + 1)).filter(|v| !v.is_empty()).cloned());
    let used: &[usize] = match func {
        19 | 8 | 52 | 4 | 50 => &[0],
        6 => &[0, 1, 2],
        9 => &[0, 1],
        _ => &[],
    };
    // CltDoFn06 gives every pick the Range of CltSubMissile1 (nTotalFrames 0x8000).
    let range_override = match (func, &sub[0]) {
        (6, Some(first)) => int(&resolved(cx, cx.tables.missile(first)?)?, "Range").filter(|r| *r != 0),
        _ => None,
    };
    let mut layer = Layer::new(func, &name);
    let mut seen = BTreeSet::new();
    for child in used.iter().filter_map(|i| sub[*i].as_deref()).filter(|n| seen.insert(n.to_ascii_lowercase())) {
        let Some(mut p) = child_plan(cx, child)? else { continue };
        if let Some(r) = range_override {
            p.range_frames = r as f32;
        }
        layer.children.extend(missile_layers(cx, child)?);
        layer.plans.push(p);
    }
    if func == 9 {
        // The meteor children only fall; their own do function is not run, so it must be the basic one.
        for b in &layer.children {
            if let Bound::MissDo(_, l) = b && l.func != 1 {
                return Err(format!("missile {name}: pCltDoFunc 9 child {} runs pCltDoFunc {}, only 1 is placed", l.missile, l.func));
            }
        }
    }
    let aura = if func == 50 { aura_of(cx, &clt)? } else { (1, 1) };
    layer.data = Some(Arc::new(Params { clt, init_steps: int(&row, "InitSteps").unwrap_or(0), sub, aura }));
    Ok(layer)
}

fn params(layer: &Layer) -> Result<&Params, String> {
    layer.data.as_deref().and_then(|d| d.downcast_ref::<Params>()).ok_or_else(|| format!("pCltDoFunc {} layer of {} carries no parameters", layer.func, layer.missile))
}

fn run_with_base(
    layer: &Layer,
    own: &MissilePlan,
    plan: &GenericPlan,
    cast: &CastInput,
    launch: &Launch,
    base: Option<Vec<EffectUnit>>,
) -> Result<Vec<EffectUnit>, String> {
    let p = params(layer)?;
    let at = Frame { layer, own, plan, cast, launch, p };
    let units = match layer.func {
        1 | 5 | 11 => base.unwrap_or_else(|| place(own, cast, launch)),
        20 => at.nova()?,
        _ => at.with_children(base)?,
    };
    Ok(super::flight::launched(units, &own.missile))
}

/// One missile of this family at one launch: everything its do function needs to spawn.
struct Frame<'a> {
    layer: &'a Layer,
    own: &'a MissilePlan,
    plan: &'a GenericPlan,
    cast: &'a CastInput,
    launch: &'a Launch,
    p: &'a Params,
}

/// The default flight or standing unit of `own` (CltDoFn01): straight (Accel through the table motion) or fixed at the anchor.
fn place_at(own: &MissilePlan, cast: &CastInput, anchor: [f32; 3], dir: [f32; 3], delay_s: f32) -> Vec<EffectUnit> {
    if own.vel > 0 {
        if own.accel != 0 {
            return own.table_units(anchor, dir, Vec::new(), cast.release.time.max(0.0) + delay_s, own.range_s(), None);
        }
        return straight_units(own, cast, &Launch { index: 0, anchor, dir, delay_s });
    }
    let mut unit = EffectUnit::ground(own, cast, anchor, delay_s, own.range_s());
    unit.motion = Arc::new(Fixed { dir });
    own.effect_units(unit, cast.release_rel)
}

fn place(own: &MissilePlan, cast: &CastInput, launch: &Launch) -> Vec<EffectUnit> {
    place_at(own, cast, launch.anchor, launch.dir, launch.delay_s)
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// A horizontal unit heading of `dir`; `Err` for a zero vector.
fn heading(dir: [f32; 3]) -> Result<[f32; 3], String> {
    let l = (dir[0] * dir[0] + dir[2] * dir[2]).sqrt();
    if l < 1e-6 {
        return Err("zero launch direction".into());
    }
    Ok([dir[0] / l, 0.0, dir[2] / l])
}

/// Q16 subtile position of a world anchor (x -> x, z -> y).
fn start_q16(anchor: [f32; 3]) -> [i64; 2] {
    [(anchor[0] as f64 / SUBTILE as f64 * 65536.0).floor() as i64, (anchor[2] as f64 / SUBTILE as f64 * 65536.0).floor() as i64]
}

/// Q12 direction as the path code truncates it.
fn dir_q12(dir: [f32; 3]) -> [i64; 2] {
    [(dir[0] as f64 * 4096.0).trunc() as i64, (dir[2] as f64 * 4096.0).trunc() as i64]
}

/// The 25 Hz Q16 records of `n` updates along `d`, the stored velocity taking `Accel` on every 5th update (as `tick_distances_at`).
fn straight_ticks(own: &MissilePlan, origin: [i64; 2], d: [i64; 2], n: usize) -> Vec<OrbTick> {
    let (mut v, mut counter, mut pos) = (stored_vel(own.vel), 0, origin);
    (0..n)
        .map(|_| {
            if own.accel != 0 {
                counter += 1;
                if counter >= 5 {
                    v = (v + own.accel as i64).clamp(0, (own.vel as i64) << 8);
                    counter = 0;
                }
            }
            let s = step_q16(d, v);
            let after = [pos[0] + s[0], pos[1] + s[1]];
            let tick = OrbTick { before: pos, after, initial: d, direction: d };
            pos = after;
            tick
        })
        .collect()
}

/// The nova ring entry nearest to `dir`: the table vector when it matches, else 30 subtiles along `dir`.
fn ring_vector(dir: [f32; 3]) -> Result<[i32; 2], String> {
    let u = heading(dir)?;
    let dot = |i: usize| ring_dir(i)[0] * u[0] + ring_dir(i)[2] * u[2];
    let best = (0..RING_X.len()).max_by(|a, b| dot(*a).total_cmp(&dot(*b))).unwrap_or(0);
    Ok(if dot(best) > 0.9999 { [RING_X[best], RING_Y[best]] } else { [(u[0] * 30.0).round() as i32, (u[2] * 30.0).round() as i32] })
}

impl Frame<'_> {
    fn with_children(&self, base: Option<Vec<EffectUnit>>) -> Result<Vec<EffectUnit>, String> {
        // Without CltSubMissile1 these do functions remove the missile client-side (MISSILE_RemoveClientSide): nothing is drawn.
        let Some(sub) = self.p.sub[0].as_deref() else { return Ok(Vec::new()) };
        match self.layer.func {
            19 => self.frozen_orb(sub, base),
            6 => self.fire_wall_maker(sub, base),
            8 => self.lightning_trail(sub, base),
            52 => self.wake_maker(sub, base),
            9 => self.meteor_center(sub, base),
            4 => self.poison_cloud(sub, base),
            50 => self.volcano(sub, base),
            f => Err(format!("pCltDoFunc {f} is not a missdo.rs id")),
        }
    }

    /// The child `name` created through its own do function at `launch`; nothing for a child without an HD effect.
    fn child(&self, name: &str, launch: &Launch) -> Result<Vec<EffectUnit>, String> {
        let Some(plan) = self.layer.plans.iter().find(|p| p.missile.eq_ignore_ascii_case(name)) else { return Ok(Vec::new()) };
        let bound = self.layer.children.iter().find_map(|b| match b {
            Bound::MissDo(h, l) if l.missile.eq_ignore_ascii_case(name) => Some((*h, l)),
            _ => None,
        });
        match bound {
            Some((_, l)) if IDS.contains(&l.func) => run_with_base(l, plan, self.plan, self.cast, launch, None),
            Some((h, l)) => h.spawn(l, self.plan, self.cast, launch),
            None => Ok(place_at(plan, self.cast, launch.anchor, launch.dir, launch.delay_s)),
        }
    }

    /// Children created on frame `frame` at `anchor` heading `dir`.
    fn child_at(&self, name: &str, frame: usize, anchor: [f32; 3], dir: [f32; 3]) -> Result<Vec<EffectUnit>, String> {
        self.child(name, &Launch { index: frame, anchor, dir, delay_s: self.launch.delay_s + frame as f32 / CLASSIC_HZ })
    }

    /// Moving child launched from `anchor` along `dir` with flight duration clamped to `travel_s` so it impacts at its target.
    fn child_to(&self, plan: &MissilePlan, frame: usize, anchor: [f32; 3], dir: [f32; 3], travel_s: f32) -> Result<Vec<EffectUnit>, String> {
        let launch = Launch { index: frame, anchor, dir, delay_s: self.launch.delay_s + frame as f32 / CLASSIC_HZ };
        let bound = self.layer.children.iter().find_map(|b| match b {
            Bound::MissDo(h, l) if l.missile.eq_ignore_ascii_case(&plan.missile) => Some((*h, l)),
            _ => None,
        });
        if plan.accel == 0 {
            let mut unit = EffectUnit::missile(plan, self.cast, anchor, dir, launch.delay_s);
            unit.life_s = travel_s;
            unit.missile_frames = Some(((travel_s * CLASSIC_HZ).max(1.0), CLASSIC_HZ));
            unit.motion = Arc::new(Straight { dir, speed: plan.speed_world_per_s, range_s: travel_s });
            let base = plan.effect_units(unit, self.cast.release_rel);
            return match bound {
                Some((_, l)) if IDS.contains(&l.func) => run_with_base(l, plan, self.plan, self.cast, &launch, Some(base)),
                Some((h, l)) => h.spawn_along(l, self.plan, self.cast, &launch, base),
                None => Ok(base),
            };
        }
        let mut units = match bound {
            Some((_, l)) if IDS.contains(&l.func) => run_with_base(l, plan, self.plan, self.cast, &launch, None)?,
            Some((h, l)) => h.spawn(l, self.plan, self.cast, &launch)?,
            None => place_at(plan, self.cast, anchor, dir, launch.delay_s),
        };
        let end_delay = self.cast.release.time.max(0.0) + launch.delay_s + travel_s;
        units.retain(|u| u.delay_s <= end_delay + 1e-4);
        for u in &mut units {
            if u.missile.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(&plan.missile)) || (u.missile.is_none() && u.missile_frames.is_some()) {
                u.life_s = u.life_s.min(travel_s);
            }
        }
        Ok(units)
    }

    fn frames(&self) -> usize {
        self.own.range_frames.max(0.0) as usize
    }

    /// Cap periodic emissions to `out.first().life_s` when following a pre-built trajectory (e.g. after wall stops).
    fn frames_for(&self, out: &[EffectUnit], has_base: bool) -> usize {
        let base = self.frames();
        if !has_base {
            return base;
        }
        let Some(u) = out.first() else { return base };
        base.min((u.life_s.max(0.0) * CLASSIC_HZ + 1e-4).floor() as usize)
    }

    /// The seed of the unit's RNG: HOST POLICY (target cell x, 666 + launch index), the missile seed is UNRESOLVED.
    fn seed(&self) -> Seed {
        Seed { low: (world_cell(self.cast.target)[0] as u32).wrapping_add(self.launch.index as u32), high: PATH_HIGH_SEED }
    }

    /// Cell-change steps of the own flight: (update, world position of the pre-move cell) as the firewall maker port.
    fn cell_steps(&self) -> Result<Vec<(usize, [f32; 3])>, String> {
        let origin = start_q16(self.launch.anchor);
        let ticks = straight_ticks(self.own, origin, dir_q12(heading(self.launch.dir)?), self.frames());
        let mut positions: Vec<[i64; 2]> = ticks.iter().map(|t| t.before).collect();
        positions.extend(ticks.last().map(|t| t.after));
        Ok(cell_children(&positions, self.frames())
            .into_iter()
            .map(|(k, q)| (k as usize, add(self.launch.anchor, q16_world(q, origin))))
            .collect())
    }

    fn cell_steps_for(&self, out: &[EffectUnit], has_base: bool, frames: usize) -> Result<Vec<(usize, [f32; 3])>, String> {
        if !has_base {
            return self.cell_steps();
        }
        let Some(u) = out.first() else { return Ok(Vec::new()) };
        if frames == 0 {
            return Ok(Vec::new());
        }
        let mut positions = Vec::with_capacity(frames + 1);
        for frame in 0..=frames {
            let moved = u.motion.path(frame as f32 / CLASSIC_HZ).0;
            positions.push(start_q16(add(u.anchor, moved)));
        }
        let origin = positions[0];
        Ok(cell_children(&positions, frames)
            .into_iter()
            .map(|(k, q)| (k as usize, add(u.anchor, q16_world(q, origin))))
            .collect())
    }

    /// pCltDoFunc 19 `MISSILE_CltDoFn19_FrozenOrb`: every CltParam1 frames CltSubMissile1 toward spread-table entry i, i += CltParam2 (64 entries).
    fn frozen_orb(&self, sub: &str, base: Option<Vec<EffectUnit>>) -> Result<Vec<EffectUnit>, String> {
        let has_base = base.is_some();
        let mut out = base.unwrap_or_else(|| place(self.own, self.cast, self.launch));
        let interval = self.p.clt[0].max(1) as usize;
        let mut index = SPIRAL_FIRST_INDEX;
        let frames = self.frames_for(&out, has_base);
        let anchor = out.first().map_or(self.launch.anchor, |u| u.anchor);
        for frame in (0..frames).filter(|f| f % interval == 0) {
            let moved = out.first().map_or([0.0; 3], |u| u.motion.path(frame as f32 / CLASSIC_HZ).0);
            out.extend(self.child_at(sub, frame, add(anchor, moved), ring_dir(index))?);
            index = (index as i32 + self.p.clt[1]).rem_euclid(RING_X.len() as i32) as usize;
        }
        Ok(out)
    }

    /// pCltDoFunc 20 `MISSILE_CltDoFn20_FrozenOrbNova`: while elapsed < CltParam1, every CltParam2 frames the aim vector (x, y) turns to ((x - y) / 2, (x + y) / 2).
    fn nova(&self) -> Result<Vec<EffectUnit>, String> {
        if self.own.vel <= 0 {
            return Err(format!("pCltDoFunc 20 missile {} has Vel {} (flight along the aim vector needs a positive velocity)", self.own.missile, self.own.vel));
        }
        let (limit, every) = (self.p.clt[0], self.p.clt[1].max(1));
        let (mut aim, mut pos) = (ring_vector(self.launch.dir)?, start_q16(self.launch.anchor));
        let (mut d, mut v, mut counter) = (aim_q12(pos, aim), stored_vel(self.own.vel), 0);
        let mut ticks = Vec::with_capacity(self.frames());
        for e in 0..self.frames() as i32 {
            let initial = d;
            if e < limit && e % every == 0 {
                aim = [(aim[0] - aim[1]) / 2, (aim[0] + aim[1]) / 2];
                d = aim_q12(pos, aim);
            }
            if self.own.accel != 0 {
                counter += 1;
                if counter >= 5 {
                    v = (v + self.own.accel as i64).clamp(0, (self.own.vel as i64) << 8);
                    counter = 0;
                }
            }
            let s = step_q16(d, v);
            let after = [pos[0] + s[0], pos[1] + s[1]];
            ticks.push(OrbTick { before: pos, after, initial, direction: d });
            pos = after;
        }
        let delay = self.cast.release.time.max(0.0) + self.launch.delay_s;
        Ok(self.own.table_units(self.launch.anchor, self.launch.dir, ticks, delay, self.own.range_s(), None))
    }

    /// pCltDoFunc 6 `MISSILE_CltDoFn06_FireWallMaker`: after each cell change one child of CltSubMissile1..3 (roll % 3 or % 2), lit only when CltParam1 > 0 and a second roll % CltParam1 == 0.
    fn fire_wall_maker(&self, first: &str, base: Option<Vec<EffectUnit>>) -> Result<Vec<EffectUnit>, String> {
        let has_base = base.is_some();
        let mut out = base.unwrap_or_else(|| place(self.own, self.cast, self.launch));
        let frames = self.frames_for(&out, has_base);
        let (second, third) = (self.p.sub[1].as_deref(), self.p.sub[2].as_deref());
        let mut seed = self.seed();
        for (k, at) in self.cell_steps_for(&out, has_base, frames)? {
            let pick = match (second, third) {
                (Some(s), Some(t)) => match seed.roll() % 3 {
                    0 => s,
                    1 => t,
                    _ => first,
                },
                (Some(s), None) if seed.roll() % 2 == 0 => s,
                _ => first,
            };
            let lit = self.p.clt[0] > 0 && seed.roll() % self.p.clt[0] as u32 == 0;
            let dir = if has_base { out.first().map_or(self.launch.dir, |u| u.motion.path(k as f32 / CLASSIC_HZ).1) } else { self.launch.dir };
            let mut units = self.child_at(pick, k + 1, at, dir)?;
            units.iter_mut().for_each(|u| u.light &= lit);
            out.extend(units);
        }
        Ok(out)
    }

    /// pCltDoFunc 8 `MISSILE_CltDoFn08_LightningTrail`: after each cell change, while elapsed >= InitSteps, CltSubMissile1 at the missile.
    fn lightning_trail(&self, sub: &str, base: Option<Vec<EffectUnit>>) -> Result<Vec<EffectUnit>, String> {
        let has_base = base.is_some();
        let mut out = base.unwrap_or_else(|| place(self.own, self.cast, self.launch));
        let frames = self.frames_for(&out, has_base);
        for (k, at) in self.cell_steps_for(&out, has_base, frames)?.into_iter().filter(|(k, _)| *k as i32 >= self.p.init_steps) {
            let dir = if has_base { out.first().map_or(self.launch.dir, |u| u.motion.path(k as f32 / CLASSIC_HZ).1) } else { self.launch.dir };
            out.extend(self.child_at(sub, k + 1, at, dir)?);
        }
        Ok(out)
    }

    /// pCltDoFunc 52 `MISSILE_CltDoFn52_WakeMaker`: after each cell change two CltSubMissile1, toward the stored target vector and its opposite.
    fn wake_maker(&self, sub: &str, base: Option<Vec<EffectUnit>>) -> Result<Vec<EffectUnit>, String> {
        let has_base = base.is_some();
        let mut out = base.unwrap_or_else(|| place(self.own, self.cast, self.launch));
        let frames = self.frames_for(&out, has_base);
        // HYPOTHESIS: the stored target vector is the launch heading (the server's target delta is not carried).
        let base_forward = heading(self.launch.dir)?;
        for (k, at) in self.cell_steps_for(&out, has_base, frames)? {
            let forward = if has_base {
                out.first().and_then(|u| heading(u.motion.path(k as f32 / CLASSIC_HZ).1).ok()).unwrap_or(base_forward)
            } else {
                base_forward
            };
            let back = forward.map(|c| -c);
            out.extend(self.child_at(sub, k + 1, at, forward)?);
            out.extend(self.child_at(sub, k + 1, at, back)?);
        }
        Ok(out)
    }

    /// pCltDoFunc 9 `MISSILE_CltDoFn09_MeteorCenter`: at elapsed 0 CltSubMissile1 (and 2) start shifted (-z x frames, 0, xy x frames) and move (z, 0, -xy) per frame.
    fn meteor_center(&self, first: &str, base: Option<Vec<EffectUnit>>) -> Result<Vec<EffectUnit>, String> {
        let mut out = base.unwrap_or_else(|| place(self.own, self.cast, self.launch));
        let anchor = out.first().map_or(self.launch.anchor, |u| u.anchor);
        let frames = self.p.clt[0].max(1) as i64;
        let (xy, z) = (self.p.clt[1].max(1) as i64, self.p.clt[2].max(1) as i64);
        let fall = MeteorFall::from_payload([-z * frames * 2048, 0, xy * frames * 2048], [z * 2048, 0, -xy * 2048], frames as u32);
        let start = add(anchor, fall.start);
        for name in std::iter::once(first).chain(self.p.sub[1].as_deref()) {
            let Some(plan) = self.layer.plans.iter().find(|p| p.missile.eq_ignore_ascii_case(name)) else { continue };
            let mut unit = EffectUnit::missile(plan, self.cast, start, fall.path(0.0).1, self.launch.delay_s);
            unit.motion = Arc::new(fall);
            out.extend(plan.effect_units(unit, self.cast.release_rel));
        }
        Ok(out)
    }

    /// pCltDoFunc 4 `MISSILE_CltDoFn04_PoisonCloud` / `MISSILE_SpawnRandomScatter`: at elapsed 0 and then by a 1-in-CltParam1 roll, CltParam2 children at random offsets of CltParam3 subtiles.
    fn poison_cloud(&self, sub: &str, base: Option<Vec<EffectUnit>>) -> Result<Vec<EffectUnit>, String> {
        let has_base = base.is_some();
        let mut out = base.unwrap_or_else(|| place(self.own, self.cast, self.launch));
        let (interval, count, radius) = (self.p.clt[0], self.p.clt[1], self.p.clt[2]);
        let mut seed = self.seed();
        let frames = self.frames_for(&out, has_base);
        let anchor = out.first().map_or(self.launch.anchor, |u| u.anchor);
        for frame in 0..frames {
            if frame != 0 && interval > 1 && seed.roll() % interval as u32 != 0 {
                continue;
            }
            let centre = add(anchor, out.first().map_or([0.0; 3], |u| u.motion.path(frame as f32 / CLASSIC_HZ).0));
            for _ in 0..count.max(0) {
                let offset = |seed: &mut Seed| {
                    let r = if radius > 0 { (seed.roll() % (2 * radius) as u32) as i32 } else { 0 };
                    // The original pushes the offset out of the central square: below the centre by 2 x radius, above it by 0.
                    (r - radius) + if r - radius < 0 { -radius } else { radius }
                };
                let (dx, dy) = (offset(&mut seed), offset(&mut seed));
                let at = add(centre, [dx as f32 * SUBTILE, 0.0, dy as f32 * SUBTILE]);
                out.extend(self.child_at(sub, frame, at, self.launch.dir)?);
            }
        }
        Ok(out)
    }

    /// pCltDoFunc 50 `MISSILE_CltDoFn50_Volcano`: while CltParam3 < elapsed < CltParam4, every interval launch CltSubMissile1 from the volcano to a seeded target within the aura range.
    fn volcano(&self, sub: &str, base: Option<Vec<EffectUnit>>) -> Result<Vec<EffectUnit>, String> {
        let has_base = base.is_some();
        let mut out = base.unwrap_or_else(|| place(self.own, self.cast, self.launch));
        let ((every, range), (after, before)) = (self.p.aura, (self.p.clt[2], self.p.clt[3]));
        let frames = self.frames_for(&out, has_base);
        let base_anchor = out.first().map_or(self.launch.anchor, |u| u.anchor);
        let sub_plan = self.layer.plans.iter().find(|p| p.missile.eq_ignore_ascii_case(sub));
        let mut low = self.seed().low;
        for frame in (0..frames as i32).filter(|e| *e > after && *e < before && e % every == 0) {
            let mut seed = Seed { low, high: PATH_HIGH_SEED };
            let span = (2 * range + 1) as u32;
            let (dx, dy) = ((seed.roll() % span) as i32 - range, (seed.roll() % span) as i32 - range);
            low = seed.low;
            let origin = add(base_anchor, out.first().map_or([0.0; 3], |u| u.motion.path(frame as f32 / CLASSIC_HZ).0));
            let offset = [dx as f32 * SUBTILE, 0.0, dy as f32 * SUBTILE];
            let target = add(origin, offset);
            if let Some(sp) = sub_plan.filter(|p| p.vel > 0 && p.speed_world_per_s > 0.0) {
                let dist = offset[0].hypot(offset[2]);
                let dir = if dist > 1e-4 { [offset[0] / dist, 0.0, offset[2] / dist] } else { self.launch.dir };
                let travel_s = (dist / sp.speed_world_per_s).min(sp.range_s());
                out.extend(self.child_to(sp, frame as usize, origin, dir, travel_s)?);
            } else {
                out.extend(self.child_at(sub, frame as usize, target, self.launch.dir)?);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::cast::{Release, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
    use crate::map_particles::generic::create::TABLE_CREATE;
    use crate::map_particles::generic::{audit, coverage, FuncKind, Tables};
    use serde_json::json;
    use std::collections::BTreeMap;

    type Files = BTreeMap<String, Vec<u8>>;
    type MissileRow<'a> = &'a [(&'a str, &'a str)];

    fn tsv(rows: &[MissileRow]) -> String {
        let mut columns: Vec<&str> = Vec::new();
        for (k, _) in rows.iter().flat_map(|r| r.iter()) {
            if !columns.contains(k) {
                columns.push(k);
            }
        }
        let mut out = columns.join("\t") + "\n";
        for row in rows {
            out += &columns.iter().map(|c| row.iter().find(|(k, _)| k == c).map_or("", |(_, v)| *v)).collect::<Vec<_>>().join("\t");
            out.push('\n');
        }
        out
    }

    fn entity(name: &str, extra: &[serde_json::Value]) -> Vec<u8> {
        let mut entities = vec![json!({"name": name, "components": [{"type": "VfxDefinitionComponent", "filename": format!("fx/{name}")}]})];
        entities.extend_from_slice(extra);
        json!({ "entities": entities }).to_string().into_bytes()
    }

    /// skills.txt row 901 (Param1 3, calc4 2, aurarangecalc 4) and the given missiles, each with its own HD program `fx/<name>` unless undrawn.
    fn files(missiles: &[MissileRow], undrawn: &[&str]) -> Files {
        let mut files = Files::new();
        files.insert(SKILLS_TXT.into(), tsv(&[&[("skill", "gen"), ("*Id", "901"), ("Param1", "3"), ("calc4", "2"), ("aurarangecalc", "4")]]).into_bytes());
        files.insert(MISSILES_TXT.into(), tsv(missiles).into_bytes());
        let mut map = serde_json::Map::new();
        for row in missiles {
            let name = row.iter().find(|(k, _)| *k == "Missile").map(|(_, v)| *v).unwrap();
            if undrawn.contains(&name) {
                continue;
            }
            map.insert(name.to_ascii_lowercase(), json!(format!("e_{name}")));
            files.insert(format!("data/hd/missiles/e_{name}.json"), entity(name, &[]));
        }
        files.insert(MISSILES_JSON.into(), json!(map).to_string().into_bytes());
        files
    }

    fn cast() -> CastInput {
        CastInput {
            origin: [100.0, 0.0, 100.0],
            target: [100.0, 0.0, 160.0],
            facing: [0.0, 0.0, 1.0],
            release: Release { time: 0.0, bone: String::new(), offset: [0.0; 3] },
            release_rel: None,
            clip: String::new(),
            clip_s: 0.0,
            caster: None,
            grid: None,
        }
    }

    fn plan_of(files: &Files, head: &str) -> Result<GenericPlan, String> {
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let tables = Tables::read(&read)?;
        let cx = Ctx { read: &read, tables: &tables, skill: tables.skill(901)?, id: 901, name: "gen", lvl: 1 };
        let base = child_plan(&cx, head)?.ok_or("head missile has no HD effect")?;
        let layers = missile_layers(&cx, head)?;
        Ok(GenericPlan { skill: 901, name: "gen".into(), lvl: 1, base, create: &TABLE_CREATE, layers, strikes: Default::default() })
    }

    fn units_of(files: &Files, head: &str) -> Vec<EffectUnit> {
        plan_of(files, head).unwrap().spawn(&cast()).unwrap()
    }

    fn named<'a>(units: &'a [EffectUnit], missile: &str) -> Vec<&'a EffectUnit> {
        units.iter().filter(|u| u.program == format!("fx/{missile}")).collect()
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    fn near3(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| near(*x, y))
    }

    fn with(row: MissileRow<'static>, column: &str, value: &'static str) -> Vec<(&'static str, &'static str)> {
        row.iter().map(|&(k, v)| if k == column { (k, value) } else { (k, v) }).collect()
    }

    #[test]
    fn registry_owns_exactly_the_plan_node_ids() {
        let (mut ids, refused) = coverage(FuncKind::MissDo);
        ids.retain(|id| IDS.contains(id));
        assert_eq!(ids, [1, 4, 5, 6, 8, 9, 11, 19, 20, 50, 52]);
        assert!(refused.iter().all(|(id, _)| !IDS.contains(id)));
        assert_eq!(audit(), Vec::<String>::new());
        assert_eq!(register().len(), 1);
    }

    #[test]
    fn id1_flies_straight_for_its_range() {
        let files = files(&[&[("Missile", "arrow"), ("Vel", "10"), ("Range", "20"), ("pCltDoFunc", "1")]], &[]);
        let units = units_of(&files, "arrow");
        let [u] = units.as_slice() else { panic!("{} units", units.len()) };
        assert!(near(u.life_s, 20.0 / 25.0));
        let speed = plan_of(&files, "arrow").unwrap().base.speed_world_per_s;
        assert!(near3(u.motion.path(0.4).0, [0.0, 0.0, speed * 0.4]));
        assert!(near3(u.motion.path(5.0).0, u.motion.path(0.8).0));
    }

    #[test]
    fn id1_resolves_the_range_formula_at_the_skill_level() {
        let files = files(&[&[("Missile", "bolt"), ("Vel", "10"), ("Range", "5+2*lvl"), ("pCltDoFunc", "1")]], &[]);
        assert!(near(units_of(&files, "bolt")[0].life_s, 7.0 / 25.0));
    }

    #[test]
    fn id1_accelerating_flight_covers_less_than_the_constant_speed() {
        let files = files(&[&[("Missile", "slow"), ("Vel", "24"), ("Range", "11"), ("Accel", "-1000"), ("pCltDoFunc", "1")]], &[]);
        let units = units_of(&files, "slow");
        let speed = plan_of(&files, "slow").unwrap().base.speed_world_per_s;
        let reached = units[0].motion.path(0.44).0[2];
        assert!(reached > 0.0 && reached < speed * 0.44, "{reached}");
    }

    #[test]
    fn id1_keeps_every_program_of_the_entity_and_its_uniform_scale() {
        let mut files = files(&[&[("Missile", "twin"), ("Vel", "10"), ("Range", "20"), ("pCltDoFunc", "1")]], &[]);
        let second = json!({"name": "big", "components": [
            {"type": "VfxDefinitionComponent", "filename": "fx/twin_big"},
            {"type": "TransformDefinitionComponent", "scale": {"x": 2.0, "y": 2.0, "z": 2.0}}]});
        files.insert("data/hd/missiles/e_twin.json".into(), entity("twin", &[second]));
        let units = units_of(&files, "twin");
        assert_eq!(units.len(), 2);
        let scales: Vec<f32> = units.iter().map(|u| u.motion.scale_at(0.1)).collect();
        assert_eq!(scales, [1.0, 2.0]);
        assert!(units.iter().all(|u| near3(u.anchor, [100.0, 0.0, 100.0])));
    }

    #[test]
    fn id5_stands_at_the_anchor_for_the_formula_range() {
        let files = files(&[&[("Missile", "wall"), ("Range", "90+25*lvl"), ("pCltDoFunc", "5")]], &[]);
        let units = units_of(&files, "wall");
        let [u] = units.as_slice() else { panic!("{} units", units.len()) };
        assert!(near(u.life_s, 115.0 / 25.0));
        assert!(u.running_for_life);
        assert!(near3(u.motion.path(2.0).0, [0.0; 3]));
    }

    #[test]
    fn id11_stands_for_the_animation_range() {
        let files = files(&[&[("Missile", "puff"), ("Range", "13"), ("pCltDoFunc", "11")]], &[]);
        let units = units_of(&files, "puff");
        assert_eq!(units.len(), 1);
        assert!(near(units[0].life_s, 13.0 / 25.0));
        assert!(near3(units[0].motion.path(0.3).0, [0.0; 3]));
    }

    const ORB: MissileRow = &[("Missile", "orb"), ("Vel", "10"), ("Range", "30"), ("pCltDoFunc", "19"), ("CltSubMissile1", "bolt"), ("CltParam1", "1"), ("CltParam2", "19")];
    const BOLT: MissileRow = &[("Missile", "bolt"), ("Vel", "18"), ("Range", "25"), ("pCltDoFunc", "1")];

    #[test]
    fn id19_spawns_a_bolt_every_frame_around_the_spread_table() {
        let units = units_of(&files(&[ORB, BOLT], &[]), "orb");
        let bolts = named(&units, "bolt");
        assert_eq!(bolts.len(), 30);
        assert_eq!(named(&units, "orb").len(), 1);
        for (frame, index) in [(0usize, 0usize), (1, 19), (2, 38), (3, 57), (4, 12)] {
            let b = bolts[frame];
            assert!(near(b.delay_s, frame as f32 / 25.0));
            assert!(near3(b.motion.path(0.2).1, ring_dir(index)), "frame {frame}");
        }
        let orb = named(&units, "orb")[0];
        assert!(near3(bolts[10].anchor, add([100.0, 0.0, 100.0], orb.motion.path(10.0 / 25.0).0)));
    }

    #[test]
    fn id19_honours_the_spawn_interval() {
        let units = units_of(&files(&[&with(ORB, "CltParam1", "3"), BOLT], &[]), "orb");
        assert_eq!(named(&units, "bolt").len(), 10);
    }

    #[test]
    fn id19_without_a_sub_missile_is_removed_client_side() {
        let bare: Vec<_> = ORB.iter().copied().filter(|(k, _)| *k != "CltSubMissile1").collect();
        assert!(units_of(&files(&[&bare], &[]), "orb").is_empty());
    }

    #[test]
    fn id19_runs_a_child_through_its_own_do_function() {
        let standing = [("Missile", "bolt"), ("Range", "25"), ("pCltDoFunc", "5")];
        let units = units_of(&files(&[ORB, &standing], &[]), "orb");
        let bolts = named(&units, "bolt");
        assert_eq!(bolts.len(), 30);
        assert!(bolts.iter().all(|b| b.running_for_life && near3(b.motion.path(1.0).0, [0.0; 3])));
    }

    #[test]
    fn id19_skips_a_child_without_an_hd_effect() {
        let units = units_of(&files(&[ORB, BOLT], &["bolt"]), "orb");
        assert_eq!(units.len(), 1);
    }

    #[test]
    fn id19_refuses_a_sub_missile_cycle() {
        let looped = [("Missile", "orb"), ("Vel", "10"), ("Range", "30"), ("pCltDoFunc", "19"), ("CltSubMissile1", "orb")];
        let err = plan_of(&files(&[&looped], &[]), "orb").unwrap_err();
        assert!(err.contains("cycle"), "{err}");
    }

    #[test]
    fn id19_reports_a_child_do_function_nobody_ported() {
        let err = plan_of(&files(&[ORB, &with(BOLT, "pCltDoFunc", "777")], &[]), "orb").unwrap_err();
        assert!(err.contains("pCltDoFunc 777") && err.contains("bolt"), "{err}");
    }

    #[test]
    fn id20_turns_its_aim_vector_while_elapsed_is_below_cltparam1() {
        let nova = [("Missile", "nova"), ("Vel", "24"), ("Range", "25"), ("pCltDoFunc", "20"), ("CltParam1", "6"), ("CltParam2", "2")];
        let units = units_of(&files(&[&nova], &[]), "nova");
        let [u] = units.as_slice() else { panic!("{} units", units.len()) };
        assert!(u.hide_at_end);
        let birth = u.motion.path(0.0).1;
        assert!(birth[2] > 0.99 && birth[0].abs() < 0.05, "birth aim {birth:?} (toward the cell centre of (cell, cell + 30))");
        let first = u.motion.path(0.02).1;
        assert!(first[0] < -0.6 && first[2] > 0.6, "first turn (0, 30) -> (-15, 15): {first:?}");
        let second = u.motion.path(0.1).1;
        assert!(second[0] < -0.9, "second turn (-15, 15) -> (-15, 0): {second:?}");
        assert!(u.motion.path(0.4).0[0] < 0.0);
    }

    #[test]
    fn id20_refuses_a_zero_velocity_row() {
        let still = [("Missile", "nova"), ("Range", "25"), ("pCltDoFunc", "20"), ("CltParam1", "6"), ("CltParam2", "2")];
        let files = files(&[&still], &[]);
        let err = plan_of(&files, "nova").unwrap().spawn(&cast()).err().expect("zero velocity is refused");
        assert!(err.contains("pCltDoFunc 20"), "{err}");
    }

    const MAKER: MissileRow = &[
        ("Missile", "maker"), ("Vel", "12"), ("Range", "20"), ("pCltDoFunc", "6"),
        ("CltSubMissile1", "wall"), ("CltSubMissile2", "small"), ("CltSubMissile3", "medium"), ("CltParam1", "4"),
    ];
    const WALL: MissileRow = &[("Missile", "wall"), ("Range", "90"), ("pCltDoFunc", "5")];
    const SMALL: MissileRow = &[("Missile", "small"), ("Range", "30"), ("pCltDoFunc", "5")];
    const MEDIUM: MissileRow = &[("Missile", "medium"), ("Range", "40"), ("pCltDoFunc", "5")];

    fn children<'a>(units: &'a [EffectUnit]) -> Vec<&'a EffectUnit> {
        units.iter().filter(|u| u.program != "fx/maker").collect()
    }

    #[test]
    fn id6_creates_one_child_after_each_cell_change_with_the_first_sub_range() {
        let units = units_of(&files(&[MAKER, WALL, SMALL, MEDIUM], &[]), "maker");
        assert_eq!(named(&units, "maker").len(), 1);
        let kids = children(&units);
        assert!(kids.len() >= 8, "{}", kids.len());
        assert!(kids.iter().all(|k| near(k.life_s, 90.0 / 25.0)), "every pick lives the Range of CltSubMissile1");
        assert!(kids.windows(2).all(|w| w[0].delay_s < w[1].delay_s));
        assert!(near(kids[0].delay_s, 3.0 / 25.0), "the cell changes between updates 1 and 2, the child is made on update 2 and drawn the frame after");
        assert_eq!(kids.len(), 10);
        let programs: BTreeSet<_> = kids.iter().map(|k| k.program.as_str()).collect();
        assert_eq!(programs.len(), 3, "{programs:?}");
        let along: Vec<f32> = kids.iter().map(|k| k.anchor[2] - 100.0).collect();
        assert!(along.windows(2).all(|w| w[1] > w[0]), "children follow the maker's heading");
    }

    #[test]
    fn id6_lights_children_only_when_cltparam1_rolls_a_multiple() {
        let units = units_of(&files(&[&with(MAKER, "CltParam1", "0"), WALL, SMALL, MEDIUM], &[]), "maker");
        assert!(children(&units).iter().all(|k| !k.light));
        let units = units_of(&files(&[MAKER, WALL, SMALL, MEDIUM], &[]), "maker");
        let lit = children(&units).iter().filter(|k| k.light).count();
        assert!(lit > 0 && lit < children(&units).len(), "{lit}");
    }

    #[test]
    fn id6_is_deterministic_and_skips_picks_without_a_program() {
        let files = files(&[MAKER, WALL, SMALL, MEDIUM], &["small"]);
        let (a, b) = (units_of(&files, "maker"), units_of(&files, "maker"));
        assert_eq!(a.len(), b.len());
        assert!(a.iter().zip(&b).all(|(x, y)| x.program == y.program && near3(x.anchor, y.anchor) && x.light == y.light));
        assert!(named(&a, "small").is_empty());
    }

    const TRAIL: MissileRow = &[("Missile", "bolt"), ("Vel", "30"), ("Range", "25"), ("pCltDoFunc", "8"), ("CltSubMissile1", "hit"), ("CltParam1", "3"), ("InitSteps", "0")];
    const HIT: MissileRow = &[("Missile", "hit"), ("Range", "12"), ("pCltDoFunc", "1")];

    #[test]
    fn id8_leaves_a_trail_sub_missile_each_step_after_init_steps() {
        let units = units_of(&files(&[TRAIL, HIT], &[]), "bolt");
        assert_eq!(named(&units, "hit").len(), 24);
        let units = units_of(&files(&[&with(TRAIL, "InitSteps", "5"), HIT], &[]), "bolt");
        assert_eq!(named(&units, "hit").len(), 20);
        assert!(named(&units, "hit").iter().all(|h| near(h.life_s, 12.0 / 25.0)));
    }

    #[test]
    fn id52_forks_two_opposite_sub_missiles_per_step() {
        let maker = [("Missile", "wake"), ("Vel", "10"), ("Range", "25"), ("pCltDoFunc", "52"), ("CltSubMissile1", "arm")];
        let arm = [("Missile", "arm"), ("Vel", "8"), ("Range", "20"), ("pCltDoFunc", "1")];
        let units = units_of(&files(&[&maker, &arm], &[]), "wake");
        let arms = named(&units, "arm");
        assert!(arms.len() >= 16 && arms.len() % 2 == 0, "{}", arms.len());
        for pair in arms.chunks(2) {
            let (a, b) = (pair[0].motion.path(0.2).1, pair[1].motion.path(0.2).1);
            assert!(near3(a, b.map(|c| -c)) && near3(pair[0].anchor, pair[1].anchor));
            assert_eq!(pair[0].delay_s, pair[1].delay_s);
        }
    }

    const CENTER: MissileRow = &[
        ("Missile", "center"), ("Range", "60"), ("pCltDoFunc", "9"), ("CltSubMissile1", "rock"), ("CltSubMissile2", "tail"),
        ("CltParam1", "59"), ("CltParam2", "25"), ("CltParam3", "15"),
    ];
    const ROCK: MissileRow = &[("Missile", "rock"), ("Range", "60"), ("pCltDoFunc", "1")];
    const TAIL: MissileRow = &[("Missile", "tail"), ("Range", "60"), ("pCltDoFunc", "1")];

    #[test]
    fn id9_drops_the_meteor_onto_the_centre_in_cltparam1_frames() {
        let units = units_of(&files(&[CENTER, ROCK, TAIL], &[]), "center");
        let rock = named(&units, "rock");
        let [fall] = rock.as_slice() else { panic!("{} meteors", rock.len()) };
        assert_eq!(named(&units, "tail").len(), 1, "CltSubMissile2 falls with it");
        assert_eq!(named(&units, "center").len(), 1);
        assert!(fall.anchor[1] > 0.0 && fall.anchor[0] < 100.0);
        let landing = add(fall.anchor, fall.motion.path(59.0 / 25.0).0);
        assert!(near3(landing, [100.0, 0.0, 100.0]), "{landing:?}");
        assert!(fall.motion.path(0.0).1[1] < 0.0);
    }

    #[test]
    fn id9_refuses_a_child_that_runs_another_do_function() {
        let err = plan_of(&files(&[CENTER, &with(ROCK, "pCltDoFunc", "5"), TAIL], &[]), "center").unwrap_err();
        assert!(err.contains("only 1"), "{err}");
    }

    const CLOUD: MissileRow = &[
        ("Missile", "cloud"), ("Range", "60"), ("pCltDoFunc", "4"), ("CltSubMissile1", "puff"),
        ("CltParam1", "6"), ("CltParam2", "2"), ("CltParam3", "6"),
    ];
    const PUFF: MissileRow = &[("Missile", "puff"), ("Vel", "1"), ("Range", "25"), ("pCltDoFunc", "1")];

    #[test]
    fn id4_scatters_children_outside_the_central_square() {
        let units = units_of(&files(&[CLOUD, PUFF], &[]), "cloud");
        let puffs = named(&units, "puff");
        assert!(puffs.len() >= 2 && puffs.len() % 2 == 0, "{}", puffs.len());
        assert!(puffs[..2].iter().all(|p| p.delay_s == 0.0), "elapsed 0 always spawns");
        for p in &puffs {
            for axis in [0, 2] {
                let d = (p.anchor[axis] - 100.0).abs();
                assert!((12.0..=24.0).contains(&d), "{d}");
            }
        }
    }

    #[test]
    fn id4_spawns_every_frame_for_an_interval_of_one() {
        let units = units_of(&files(&[&with(CLOUD, "CltParam1", "1"), PUFF], &[]), "cloud");
        assert_eq!(named(&units, "puff").len(), 120);
    }

    const VOLCANO: MissileRow = &[
        ("Missile", "volcano"), ("Range", "150"), ("pCltDoFunc", "50"), ("CltSubMissile1", "debris"),
        ("CltParam1", "2"), ("CltParam2", "14"), ("CltParam3", "2"), ("CltParam4", "128"), ("CltParam5", "30"),
    ];
    const DEBRIS: MissileRow = &[("Missile", "debris"), ("Vel", "14"), ("Range", "16"), ("pCltDoFunc", "1")];

    #[test]
    fn id50_erupts_between_cltparam3_and_cltparam4_within_the_aura_range() {
        let files = files(&[VOLCANO, DEBRIS], &[]);
        let units = units_of(&files, "volcano");
        let debris = named(&units, "debris");
        let end = |d: &EffectUnit| add(d.anchor, d.motion.path(d.life_s).0);
        assert_eq!(debris.len(), 62);
        assert!(near(debris[0].delay_s, 4.0 / 25.0) && near(debris[61].delay_s, 126.0 / 25.0));
        assert!(debris.iter().all(|d| near3(d.anchor, [100.0, 0.0, 100.0])));
        assert!(debris.iter().all(|d| [0, 2].iter().all(|a| (end(d)[*a] - 100.0).abs() <= 28.0 + 1e-3)));
        let again = units_of(&files, "volcano");
        assert!(named(&again, "debris").iter().zip(&debris).all(|(a, b)| near3(end(a), end(b))));
        assert!(debris.windows(2).any(|w| !near3(end(w[0]), end(w[1]))), "the targets are seeded, not constant");
    }

    #[test]
    fn id50_takes_a_missing_interval_and_range_from_the_skill_row() {
        let bare: Vec<_> = with(VOLCANO, "CltParam1", "0").into_iter().map(|(k, v)| if k == "CltParam2" { (k, "0") } else { (k, v) }).collect();
        let units = units_of(&files(&[&bare, DEBRIS], &[]), "volcano");
        let debris = named(&units, "debris");
        let end = |d: &EffectUnit| add(d.anchor, d.motion.path(d.life_s).0);
        assert_eq!(debris.len(), 62, "calc4 = 2");
        assert!(debris.iter().all(|d| near3(d.anchor, [100.0, 0.0, 100.0])));
        assert!(debris.iter().all(|d| [0, 2].iter().all(|a| (end(d)[*a] - 100.0).abs() <= 8.0 + 1e-3)), "aurarangecalc = 4");
    }

    #[test]
    fn id50_moving_delivery_child_lands_hitfunc55_impacts_inside_aura_range() {
        let skills = "skill\t*Id\tsrvdofunc\tcltdofunc\tcltmissilea\tcalc4\taurarangecalc\n\
            shower\t945\t8\t28\tvolc_center\t2\t6\n\
            shower_vis\t946\t8\t28\tvolc_vis\t2\t6\n";
        let missiles = "Missile\t*ID\tCelFile\tVel\tRange\tpCltDoFunc\tCltParam1\tCltParam2\tCltParam3\tCltParam4\tCltSubMissile1\tpCltHitFunc\tCltHitSubMissile1\n\
            volc_center\t1\tnull\t0\t50\t50\t2\t6\t2\t46\tinvis_rock\t\t\n\
            invis_rock\t2\tnull\t14\t16\t1\t\t\t\t\t\t55\trock_boom\n\
            volc_vis\t3\tnull\t0\t50\t50\t2\t6\t2\t46\tvis_rock\t\t\n\
            vis_rock\t4\t\t14\t16\t1\t\t\t\t\t\t55\trock_boom\n\
            rock_boom\t5\t\t0\t12\t\t\t\t\t\t\t\t\n";
        let empty = json!({"entities": []}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({"volc_center": "null", "invis_rock": "null", "volc_vis": "null", "vis_rock": "e_vis", "rock_boom": "e_boom"}).to_string().into_bytes(),
            ),
            ("data/hd/missiles/null.json".to_string(), empty),
            ("data/hd/missiles/e_vis.json".to_string(), entity("vis_rock", &[])),
            ("data/hd/missiles/e_boom.json".to_string(), entity("rock_boom", &[])),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: missing"));
        let mut c = cast();
        c.target = [100.0, 0.0, 100.0];
        c.facing = [1.0, 0.0, 0.0];
        let center = [101.0, 0.0, 101.0];

        let gc = crate::map_particles::castapi::GenericCast::resolve_at(&read, 945, 1).unwrap();
        let units = gc.spawn(&c).unwrap();
        let booms = named(&units, "rock_boom");
        assert_eq!(booms.len(), 21);
        for b in &booms {
            assert!((b.anchor[0] - center[0]).abs() <= 12.0 + 1e-3, "x drifted outside [-6,+6] subtiles: {:?}", b.anchor);
            assert!((b.anchor[2] - center[2]).abs() <= 12.0 + 1e-3, "z drifted outside [-6,+6] subtiles: {:?}", b.anchor);
        }
        assert!(booms.iter().any(|b| b.anchor[0] < center[0]), "impacts scatter west of anchor, not shifted east");
        assert!(booms.iter().any(|b| b.anchor[0] > center[0]), "impacts scatter east of anchor");

        let gc_vis = crate::map_particles::castapi::GenericCast::resolve_at(&read, 946, 1).unwrap();
        let vis_units = gc_vis.spawn(&c).unwrap();
        let rocks = named(&vis_units, "vis_rock");
        assert_eq!(rocks.len(), 21);
        assert!(rocks.iter().all(|r| near3(r.anchor, center)));
        let hits = gc_vis.ground_hits(&c, &vis_units).unwrap();
        let vis_booms = named(&hits, "rock_boom");
        assert_eq!(vis_booms.len(), 21);
        for b in &vis_booms {
            assert!((b.anchor[0] - center[0]).abs() <= 12.0 + 1e-3, "visible delivery x outside [-6,+6] subtiles: {:?}", b.anchor);
            assert!((b.anchor[2] - center[2]).abs() <= 12.0 + 1e-3, "visible delivery z outside [-6,+6] subtiles: {:?}", b.anchor);
        }
    }

    #[test]
    fn spawn_along_preserves_custom_path_and_caps_children_to_shortened_life() {
        struct Bend;
        impl EffectMotion for Bend {
            fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
                ([t * 20.0, 0.0, t * 10.0], [0.8944, 0.0, 0.4472])
            }
            fn speed_at(&self, _: f32) -> f32 {
                22.36
            }
        }
        let orb_files = files(&[ORB, BOLT], &[]);
        let gp_orb = plan_of(&orb_files, "orb").unwrap();
        let (h_orb, l_orb) = gp_orb.motion_of("orb").unwrap();
        let c = cast();
        let launch = Launch { index: 0, anchor: c.origin, dir: c.facing, delay_s: 0.0 };
        let mut base = EffectUnit::missile(&gp_orb.base, &c, c.origin, c.facing, 0.0);
        base.life_s = 6.0 / CLASSIC_HZ;
        base.motion = Arc::new(Bend);
        let units = h_orb.spawn_along(l_orb, &gp_orb, &c, &launch, vec![base]).unwrap();
        let bolts = named(&units, "bolt");
        assert_eq!(bolts.len(), 6, "shortened life_s caps periodic emissions");
        assert!(near3(bolts[4].anchor, add(c.origin, Bend.path(4.0 / CLASSIC_HZ).0)), "children sample the custom motion");

        let files_straight = files(&[BOLT], &[]);
        let gp_bolt = plan_of(&files_straight, "bolt").unwrap();
        let (h_bolt, l_bolt) = gp_bolt.motion_of("bolt").unwrap();
        let mut base1 = EffectUnit::missile(&gp_bolt.base, &c, c.origin, c.facing, 0.0);
        base1.motion = Arc::new(Bend);
        let units1 = h_bolt.spawn_along(l_bolt, &gp_bolt, &c, &launch, vec![base1]).unwrap();
        assert_eq!(units1.len(), 1);
        assert!(near3(units1[0].motion.path(0.5).0, Bend.path(0.5).0), "pCltDoFunc 1 preserves pre-built motion");
    }

    #[test]
    fn nested_srvdofunc15_and_cltdofunc19_chains_resolve_vfx_and_model_only() {
        let _mm_lock = crate::map_particles::castapi::modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let skills = "skill\t*Id\tsrvdofunc\tsrvmissile\n\
            nested_vfx\t941\t\torb_outer_vfx\n\
            nested_mdl\t942\t\torb_outer_mdl\n\
            dead_wall\t943\t\twall_dead\n\
            stub_orb\t944\t\torb_stub\n";
        let missiles = "Missile\t*ID\tCelFile\tVel\tRange\tpSrvDoFunc\tSubMissile1\tpCltDoFunc\tCltParam1\tCltParam2\tCltSubMissile1\tCltSubMissile2\n\
            spark\t1\t\t0\t12\t1\t\t\t\t\t\t\n\
            sub_arrow\t2\t\t16\t12\t1\t\t1\t\t\t\t\n\
            deadnull\t3\tnull\t0\t10\t1\t\t1\t\t\t\t\n\
            deathstub\t4\t\t0\t10\t1\t\t1\t\t\t\t\n\
            orb_inner_vfx\t5\tnull\t10\t4\t15\tspark\t19\t2\t4\tspark\t\n\
            orb_outer_vfx\t6\tnull\t10\t4\t15\torb_inner_vfx\t19\t2\t4\torb_inner_vfx\t\n\
            orb_inner_mdl\t7\tnull\t10\t4\t15\tsub_arrow\t19\t2\t4\tsub_arrow\t\n\
            orb_outer_mdl\t8\tnull\t10\t4\t15\torb_inner_mdl\t19\t2\t4\torb_inner_mdl\t\n\
            wall_dead\t9\t\t12\t12\t1\t\t6\t0\t0\tspark\tdeadnull\n\
            orb_stub\t10\tnull\t10\t4\t1\t\t19\t2\t4\tdeathstub\t\n";
        let arrow = json!({"entities": [{"name": "entity_vfx", "components": [{"type": "ModelDefinitionComponent", "filename": "data/hd/missiles/arrow/arrow.model"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({
                    "spark": "e_spark",
                    "wall_dead": "e_wall",
                    "sub_arrow": "arrow",
                    "deadnull": "null",
                    "deathstub": "death_sentry",
                    "orb_inner_vfx": "null",
                    "orb_outer_vfx": "null",
                    "orb_inner_mdl": "null",
                    "orb_outer_mdl": "null",
                    "orb_stub": "null"
                })
                .to_string()
                .into_bytes(),
            ),
            ("data/hd/missiles/e_spark.json".to_string(), entity("spark", &[])),
            ("data/hd/missiles/e_wall.json".to_string(), entity("wall_dead", &[])),
            ("data/hd/missiles/null.json".to_string(), empty.clone()),
            ("data/hd/missiles/death_sentry.json".to_string(), empty),
            ("data/hd/missiles/arrow.json".to_string(), arrow),
            ("data/hd/missiles/arrow/arrow.model".to_string(), b"mdl".to_vec()),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: missing"));

        let gp_vfx = super::super::plan(&read, 941, 1).unwrap();
        let vfx_units = gp_vfx.spawn(&cast()).unwrap();
        assert_eq!(vfx_units.len(), 4);
        assert!(vfx_units.iter().all(|u| u.is_visible() && u.program == "fx/spark"));

        let gp_mdl = super::super::plan(&read, 942, 1).unwrap();
        let mdl_units = gp_mdl.spawn(&cast()).unwrap();
        assert_eq!(mdl_units.len(), 4);
        assert!(mdl_units.iter().all(|u| u.model_missile && u.is_visible()));

        let gp_wall = super::super::plan(&read, 943, 1).unwrap();
        let wall_units = gp_wall.spawn(&cast()).unwrap();
        assert!(wall_units.iter().all(EffectUnit::is_visible));
        assert!(wall_units.iter().any(|u| u.program == "fx/spark"));

        assert_eq!(super::super::plan(&read, 944, 1).unwrap_err(), "data/hd/missiles/null.json: no program", "an empty child is skipped, the empty whole refused");
    }
}
