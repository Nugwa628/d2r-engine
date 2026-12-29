//! cltdofunc 17 (fan), 19 (spray), 24 (beam), 25 (ring), 28 (target drop) and 30 (curse): the client missiles of one cast.
use super::{missile_layers, straight_units, Bound, CltDo, Ctx, GenericPlan, Launch, Layer, Registry, Row};
use crate::classfx::amazon::{fan, strike_lanes_with_facing};
use crate::classfx::charged_bolt_path;
use crate::map_particles::cast::{int, Creation, MissilePlan};
use crate::map_particles::castapi::chargedbolt::{cell_centre_world, charged_bolt_velocity, world_cell, ChargedPlan, Seed, LIFETIME_CAP, PATH_HIGH_SEED};
use crate::map_particles::castapi::{CastInput, EffectUnit};
use crate::map_particles::diablo::{ring_dir, CLASSIC_HZ, RING_X};
use std::sync::Arc;

const FAN: u32 = 17;
const SPRAY: u32 = 19;
/// The channelled beam: one missile per call, repeated by the host while the button is held.
pub(super) const BEAM: u32 = 24;
const RING: u32 = 25;
const DROP: u32 = 28;
const CURSE: u32 = 30;
/// Most missiles one fan or spray creates; a larger calc1 is refused, not clamped.
const MAX_COUNT: i32 = 64;
/// The missiles.txt row the curse function creates at the target; its pCltDoFunc scatters the drops.
const CURSE_CENTRE: &str = "cursecenter";
/// The curse centre's own client function: it reads the missile and radius that the curse function stored on it.
const CENTRE_FUNC: i32 = 17;
/// Frames between two scatters of the curse centre.
const SCATTER_STEP: i32 = 3;
/// Most drops one curse places.
const SCATTER_CAP: usize = 256;
/// Clip prefix of a crossbow cast: the fan then shoots cltmissileb instead of cltmissilea.
const CROSSBOW_CLIP: &str = "xbw_";

pub(crate) struct CltDoA;
pub(crate) static HANDLER: CltDoA = CltDoA;

/// What a planned layer draws; `Layer::plans` holds the missiles it names.
enum Shape {
    /// No client missile, a zero count, or a ring the creation stage already draws.
    Empty,
    /// 17: `count` missiles; `other` is the index of cltmissileb in `plans` (0 when it is the same row).
    Fan { count: usize, other: usize },
    /// 19: `count` missiles created at the target, `size` the collision footprint of the path stop.
    Spray { count: usize, size: u8 },
    Ring,
    Drop,
    /// 24: `other` is the index of cltmissileb in `plans` (0 when it is the same row).
    Beam { other: usize },
    /// 30: `cast` = a cltmissilec flight from the caster, `area` = the cursecenter at the target.
    Curse { cast: bool, area: bool, scatter: Option<Scatter> },
}

/// What the curse centre scatters: `plans[drop]` within `radius` cells, in each scatter of its first `frames` frames.
#[derive(Clone, Copy)]
struct Scatter {
    drop: usize,
    radius: i32,
    frames: i32,
}

impl CltDo for CltDoA {
    fn ids(&self) -> &'static [u32] {
        &[FAN, SPRAY, BEAM, RING, DROP, CURSE]
    }

    fn plan(&self, cx: &Ctx, func: u32) -> Result<Layer, String> {
        match func {
            FAN => fan_plan(cx),
            SPRAY => spray_plan(cx),
            BEAM => beam_plan(cx),
            RING => ring_plan(cx),
            DROP => drop_plan(cx),
            CURSE => curse_plan(cx),
            other => Err(format!("cltdofunc {other} is not a cltdo_a id")),
        }
    }

    fn spawn(&self, layer: &Layer, plan: &GenericPlan, cast: &CastInput) -> Result<Vec<EffectUnit>, String> {
        let shape = layer.data.as_ref().and_then(|d| d.downcast_ref::<Shape>()).ok_or(format!("cltdofunc {}: layer without its plan data", layer.func))?;
        let mut units = match shape {
            Shape::Empty => Vec::new(),
            Shape::Fan { count, other } => fan_units(layer, plan, cast, *count, *other)?,
            Shape::Spray { count, size } => spray_units(layer, plan, cast, *count, *size)?,
            Shape::Beam { other } => beam_units(layer, plan, cast, *other)?,
            Shape::Ring => ring_units(layer, plan, cast)?,
            Shape::Drop => fly(layer, plan, plan_at(layer, 0)?, cast, &launch(0, target_cell(cast), cast.facing), false)?,
            Shape::Curse { cast: flies, area, scatter } => curse_units(layer, plan, cast, *flies, *area, *scatter)?,
        };
        if let Some(i) = units.iter().position(EffectUnit::is_visible).or_else(|| (!units.is_empty()).then_some(0)) {
            units[i].policies.push(rule(layer.func).to_string());
        }
        Ok(units)
    }
}

static ENTRIES: Registry<dyn CltDo> = &[&HANDLER];

pub(crate) fn register() -> Registry<dyn CltDo> {
    ENTRIES
}

fn rule(func: u32) -> &'static str {
    match func {
        FAN => "cltdofunc 17 Ama_MultiShotArrows (legacy client reconstruction): calc1 missiles fan across the target by the perpendicular rule, cltmissilea or (crossbow clip, HYPOTHESIS) cltmissileb, from the caster root",
        SPRAY => "cltdofunc 19 Ama_LinearMissileSpray (legacy client reconstruction): calc1 cltmissilea created at the target and aimed at 2 * target - caster on the charged-bolt linear path",
        BEAM => "cltdofunc 24 Inferno (legacy client reconstruction): one cltmissilea or cltmissileb from the caster toward the target, calc1 frames long",
        RING => "cltdofunc 25 Nova (legacy client reconstruction): the 64-entry ring of cltmissilea from the caster at Vel + VelLev * lvl / 8 + cltcalc1",
        DROP => "cltdofunc 28 (legacy client reconstruction): cltmissilea created at the target cell at the release, its Range the missile clock",
        _ => "cltdofunc 30 Curse (legacy client reconstruction): cltmissilec from the caster toward the target and the cursecenter (pCltDoFunc 17) at the target when cltmissilea names the drop",
    }
}

fn text<'a>(row: &'a Row, column: &str) -> &'a str {
    row.get(column).map(|s| s.trim().trim_matches('"')).unwrap_or("")
}

fn params(row: &Row) -> [i32; 8] {
    std::array::from_fn(|k| int(row, &format!("Param{}", k + 1)).unwrap_or(0))
}

/// A skills.txt formula column at the skill's level and parameters; empty is 0, an unported term is `Err`.
fn calc(cx: &Ctx, column: &str) -> Result<i32, String> {
    super::skill_calc(text(cx.skill, column), &params(cx.skill), cx.lvl as i32).map_err(|e| format!("{} {column}: {e}", cx.name))
}

fn count_of(cx: &Ctx) -> Result<usize, String> {
    let n = calc(cx, "calc1")?;
    if !(0..=MAX_COUNT).contains(&n) {
        return Err(format!("{}: calc1 {n} outside 0..={MAX_COUNT} missiles", cx.name));
    }
    Ok(n as usize)
}

/// The missiles.txt row `name` with a formula Range (`par2`, `5+2*lvl`) evaluated at the skill's parameters.
fn missile_row(cx: &Ctx, name: &str) -> Result<Row, String> {
    let mut row = cx.tables.missile(name)?.clone();
    let range = text(&row, "Range").to_string();
    if !range.is_empty() && range.parse::<i32>().is_err() {
        let frames = super::skill_calc(&range, &params(cx.skill), cx.lvl as i32).map_err(|e| format!("missile {name} Range {range:?}: {e}"))?;
        if frames <= 0 {
            return Err(format!("missile {name} Range {range:?} evaluates to {frames}"));
        }
        row.insert("Range".into(), frames.to_string());
    }
    Ok(row)
}

/// A flying plan when the row has a velocity (`extra_vel` included), else a standing unit whose Range is its clock.
fn missile_plan(cx: &Ctx, name: &str, extra_vel: i32) -> Result<MissilePlan, String> {
    let row = missile_row(cx, name)?;
    super::create::row_plan_for_generic(cx, &row, Creation::Single, extra_vel)
}

/// The layer of `plans` with the client functions of their missile rows resolved as children.
fn layer_of(cx: &Ctx, func: u32, plans: Vec<MissilePlan>, shape: Shape) -> Result<Layer, String> {
    let mut layer = Layer::new(func, "");
    let mut seen = Vec::new();
    for p in &plans {
        if !seen.contains(&p.missile.to_ascii_lowercase()) {
            seen.push(p.missile.to_ascii_lowercase());
            layer.children.extend(missile_layers(cx, &p.missile)?);
        }
    }
    layer.nums = match shape {
        Shape::Fan { count, .. } | Shape::Spray { count, .. } => vec![count as i64],
        _ => Vec::new(),
    };
    layer.plans = plans;
    layer.data = Some(Arc::new(shape));
    Ok(layer)
}

fn empty_layer(func: u32) -> Layer {
    Layer { data: Some(Arc::new(Shape::Empty)), ..Layer::new(func, "") }
}

/// The creation stage (srvdofunc 22 over the same srvmissilea) already draws this ring.
fn creation_draws(skill: &Row, missile: &str) -> bool {
    int(skill, "srvdofunc") == Some(22) && text(skill, "srvmissilea").eq_ignore_ascii_case(missile)
}

/// 17: calc1 missiles; cltmissilea shoots from a bow, cltmissileb from any other weapon class.
fn fan_plan(cx: &Ctx) -> Result<Layer, String> {
    let a = text(cx.skill, "cltmissilea");
    if a.is_empty() {
        return Err(format!("{}: cltdofunc 17 without cltmissilea", cx.name));
    }
    let count = count_of(cx)?;
    if count == 0 {
        return Ok(empty_layer(FAN));
    }
    let mut plans = vec![missile_plan(cx, a, 0)?];
    let b = Some(text(cx.skill, "cltmissileb")).filter(|b| !b.is_empty() && !b.eq_ignore_ascii_case(a));
    let other = match b {
        Some(b) => {
            plans.push(missile_plan(cx, b, 0)?);
            1
        }
        None => 0,
    };
    layer_of(cx, FAN, plans, Shape::Fan { count, other })
}

/// 19: calc1 cltmissilea (else cltmissile) created at the target; moving rows follow the charged-bolt linear path.
fn spray_plan(cx: &Ctx) -> Result<Layer, String> {
    let name = Some(text(cx.skill, "cltmissilea")).filter(|m| !m.is_empty()).or(Some(text(cx.skill, "cltmissile")).filter(|m| !m.is_empty()));
    let name = name.ok_or(format!("{}: cltdofunc 19 without a client missile", cx.name))?;
    let count = count_of(cx)?;
    if count == 0 {
        return Ok(empty_layer(SPRAY));
    }
    let size = int(&missile_row(cx, name)?, "Size").unwrap_or(1).clamp(0, 255) as u8;
    layer_of(cx, SPRAY, vec![missile_plan(cx, name, 0)?], Shape::Spray { count, size })
}

/// 24: cltmissilea or cltmissileb by an even roll; calc1 is its Range.
fn beam_plan(cx: &Ctx) -> Result<Layer, String> {
    let a = text(cx.skill, "cltmissilea");
    if a.is_empty() {
        return Err(format!("{}: cltdofunc 24 without cltmissilea", cx.name));
    }
    let b = Some(text(cx.skill, "cltmissileb")).filter(|b| !b.is_empty() && !b.eq_ignore_ascii_case(a));
    let mut plans = std::iter::once(a).chain(b).map(|name| missile_plan(cx, name, 0)).collect::<Result<Vec<_>, _>>()?;
    let frames = calc(cx, "calc1")?.max(1) as f32;
    plans.iter_mut().for_each(|p| p.range_frames = frames);
    let other = plans.len() - 1;
    let mut layer = layer_of(cx, BEAM, plans, Shape::Beam { other })?;
    layer.nums = vec![int(cx.skill, "repeat").unwrap_or(0).into()];
    Ok(layer)
}

/// 25: the 64-missile ring of cltmissilea; cltcalc1 adds to its velocity.
fn ring_plan(cx: &Ctx) -> Result<Layer, String> {
    let a = text(cx.skill, "cltmissilea");
    if a.is_empty() {
        return Err(format!("{}: cltdofunc 25 without cltmissilea", cx.name));
    }
    if creation_draws(cx.skill, a) {
        return Ok(empty_layer(RING));
    }
    let plan = missile_plan(cx, a, calc(cx, "cltcalc1")?)?;
    if plan.vel <= 0 {
        return Err(format!("{}: cltdofunc 25 ring missile {a} has no velocity", cx.name));
    }
    layer_of(cx, RING, vec![plan], Shape::Ring)
}

/// 28: cltmissilea created at the target cell; a row without one only keeps the caster overlay of the creation stage.
fn drop_plan(cx: &Ctx) -> Result<Layer, String> {
    let a = text(cx.skill, "cltmissilea");
    if a.is_empty() {
        return Ok(empty_layer(DROP));
    }
    layer_of(cx, DROP, vec![missile_plan(cx, a, 0)?], Shape::Drop)
}

/// 30: cltmissilec from the caster; cltmissilea names the drop that the cursecenter's client function scatters.
fn curse_plan(cx: &Ctx) -> Result<Layer, String> {
    let (c, a) = (text(cx.skill, "cltmissilec"), text(cx.skill, "cltmissilea"));
    let mut plans = if c.is_empty() { Vec::new() } else { vec![missile_plan(cx, c, 0)?] };
    let centre = cx.tables.missile(CURSE_CENTRE).ok().filter(|row| !a.is_empty() && int(row, "pCltDoFunc") == Some(CENTRE_FUNC));
    let scatter = match centre {
        Some(row) => {
            plans.push(missile_plan(cx, a, 0)?);
            Some(Scatter { drop: plans.len() - 1, radius: (calc(cx, "aurarangecalc")? - 3).max(2), frames: int(row, "CltParam1").unwrap_or(0) })
        }
        None => None,
    };
    let mut layer = layer_of(cx, CURSE, plans, Shape::Curse { cast: !c.is_empty(), area: !a.is_empty(), scatter })?;
    if scatter.is_some() {
        return Ok(layer);
    }
    if !a.is_empty() {
        let centre = missile_layers(cx, CURSE_CENTRE)?;
        if !centre.iter().any(|b| matches!(b, Bound::MissDo(..))) {
            return Err(format!("{}: missile {CURSE_CENTRE} has no pCltDoFunc, nothing scatters {a}", cx.name));
        }
        layer.children.extend(centre);
    }
    Ok(layer)
}

fn plan_at(layer: &Layer, index: usize) -> Result<&MissilePlan, String> {
    layer.plans.get(index).ok_or(format!("cltdofunc {}: no planned missile {index}", layer.func))
}

fn launch(index: usize, anchor: [f32; 3], dir: [f32; 3]) -> Launch {
    Launch { index, anchor, dir, delay_s: 0.0 }
}

fn target_cell(cast: &CastInput) -> [f32; 3] {
    cell_centre_world(world_cell(cast.target), cast.target[1])
}

fn heading(from: [f32; 3], to: [f32; 3]) -> Option<[f32; 3]> {
    let (dx, dz) = (to[0] - from[0], to[2] - from[2]);
    let n = (dx * dx + dz * dz).sqrt();
    (n > 1e-4).then(|| [dx / n, 0.0, dz / n])
}

fn motion_of<'a>(layer: &'a Layer, missile: &str) -> Option<(&'static dyn super::MissDo, &'a Layer)> {
    layer.children.iter().find_map(|b| match b {
        Bound::MissDo(h, l) if l.missile.eq_ignore_ascii_case(missile) => Some((*h, l)),
        _ => None,
    })
}

/// The units of one launch of `mp`: its registered pCltDoFunc layer, else the plain flight (`table` keeps an Accel ring step).
fn fly(layer: &Layer, gp: &GenericPlan, mp: &MissilePlan, cast: &CastInput, launch: &Launch, table: bool) -> Result<Vec<EffectUnit>, String> {
    if let Some((h, l)) = motion_of(layer, &mp.missile) {
        return h.spawn(l, gp, cast, launch);
    }
    if table && mp.accel != 0 {
        return Ok(mp.table_units(launch.anchor, launch.dir, Vec::new(), cast.release.time.max(0.0) + launch.delay_s, mp.range_s(), None));
    }
    Ok(straight_units(mp, cast, launch))
}

fn fan_units(layer: &Layer, gp: &GenericPlan, cast: &CastInput, count: usize, other: usize) -> Result<Vec<EffectUnit>, String> {
    let mp = plan_at(layer, if cast.clip.starts_with(CROSSBOW_CLIP) { other } else { 0 })?;
    let mut out = Vec::new();
    for (i, aim) in fan(world_cell(cast.origin), world_cell(cast.target), count as i32).into_iter().enumerate() {
        let dir = heading(cast.origin, cell_centre_world(aim, cast.origin[1])).unwrap_or(cast.facing);
        out.extend(fly(layer, gp, mp, cast, &launch(i, cast.origin, dir), false)?);
    }
    Ok(out)
}

fn ring_units(layer: &Layer, gp: &GenericPlan, cast: &CastInput) -> Result<Vec<EffectUnit>, String> {
    let mp = plan_at(layer, 0)?;
    let mut out = Vec::new();
    for i in 0..RING_X.len() {
        out.extend(fly(layer, gp, mp, cast, &launch(i, cast.origin, ring_dir(i)), true)?);
    }
    Ok(out)
}

fn spray_units(layer: &Layer, gp: &GenericPlan, cast: &CastInput, count: usize, size: u8) -> Result<Vec<EffectUnit>, String> {
    let mp = plan_at(layer, 0)?;
    let (origin, target) = (world_cell(cast.origin), world_cell(cast.target));
    let anchor = target_cell(cast);
    let cp = ChargedPlan {
        skill_name: mp.skill_name.clone(),
        level: gp.lvl as i32,
        count,
        missile: mp.missile.clone(),
        vel: mp.vel,
        stored_vel: charged_bolt_velocity(mp.vel),
        range_frames: mp.range_frames as i32,
        lifetime_ticks: (mp.range_frames.max(0.0) as u32).min(LIFETIME_CAP),
        light: mp.light,
        entity: mp.entity.clone(),
        program: mp.program.clone(),
        offset: mp.offset,
    };
    let mut lanes = strike_lanes_with_facing(&cp, origin, target, cast.facing);
    let Some(aim_cell) = lanes.first().map(|l| l.target_cell) else { return Ok(Vec::new()) };
    let aim = cell_centre_world(aim_cell, cast.target[1]);
    let dir = heading(anchor, aim).unwrap_or(cast.facing);
    if mp.vel <= 0 {
        let mut out = Vec::new();
        for i in 0..count {
            out.extend(fly(layer, gp, mp, cast, &launch(i, anchor, dir), false)?);
        }
        return Ok(out);
    }
    charged_bolt_path::wall_stops(&mut lanes, size);
    let motion = motion_of(layer, &mp.missile);
    let mut out = Vec::new();
    for lane in lanes {
        let n = lane.lane;
        let unit = EffectUnit {
            missile: Some(mp.missile.clone()),
            program: mp.program.clone(),
            anchor,
            delay_s: cast.release.time.max(0.0),
            life_s: lane.life_s(),
            offset: mp.offset,
            track: None,
            missile_frames: Some(cp.missile_frames()),
            motion: charged_bolt_path::motion(lane, anchor, aim, cp.stored_vel),
            running_for_life: false,
            hide_at_end: false,
            light: true,
            label: format!("{} {n}", mp.skill_name),
            host_ints: Vec::new(),
            seed: Some(n as u32 + 1),
            policies: Vec::new(),
            model_missile: mp.model_missile,
        };
        let base_units = mp.effect_units(unit, cast.release_rel);
        match motion {
            Some((h, l)) => out.extend(h.spawn_along(l, gp, cast, &launch(n, anchor, dir), base_units)?),
            None => out.extend(base_units),
        }
    }
    Ok(out)
}

/// Which of the two missiles the next shot of a beam takes.
fn beam_roll() -> bool {
    static SEED: std::sync::Mutex<Seed> = std::sync::Mutex::new(Seed { low: 1, high: PATH_HIGH_SEED });
    SEED.lock().unwrap_or_else(|e| e.into_inner()).roll() & 1 == 1
}

fn beam_units(layer: &Layer, gp: &GenericPlan, cast: &CastInput, other: usize) -> Result<Vec<EffectUnit>, String> {
    let mp = plan_at(layer, if beam_roll() { other } else { 0 })?;
    let dir = heading(cast.origin, cast.target).unwrap_or(cast.facing);
    fly(layer, gp, mp, cast, &launch(0, cast.origin, dir), false)
}

/// The drops of a curse centre at `centre`: a cell of the disc takes one by a roll below half the radius, every second cell of a wide disc.
fn scatter_units(layer: &Layer, gp: &GenericPlan, cast: &CastInput, scatter: Scatter, centre: [f32; 3]) -> Result<Vec<EffectUnit>, String> {
    let mp = plan_at(layer, scatter.drop)?;
    let r = scatter.radius;
    let (chance, step) = if r > 4 { (r / 2, 2) } else { (r, 1) };
    let mut seed = Seed { low: world_cell(centre)[0] as u32, high: PATH_HIGH_SEED };
    let mut out = Vec::new();
    for frame in (0..scatter.frames).step_by(SCATTER_STEP as usize) {
        for y in (-r..=r).step_by(step) {
            for x in (-r..=r).step_by(step) {
                if x * x + y * y > r * r || seed.roll() % chance as u32 != 0 || out.len() >= SCATTER_CAP {
                    continue;
                }
                let at = [centre[0] + (2 * x) as f32, centre[1], centre[2] + (2 * y) as f32];
                let launch = Launch { delay_s: frame as f32 / CLASSIC_HZ, ..launch(out.len(), at, cast.facing) };
                out.extend(fly(layer, gp, mp, cast, &launch, false)?);
            }
        }
    }
    Ok(out)
}

fn curse_units(layer: &Layer, gp: &GenericPlan, cast: &CastInput, flies: bool, area: bool, scatter: Option<Scatter>) -> Result<Vec<EffectUnit>, String> {
    let mut out = Vec::new();
    if flies {
        out.extend(fly(layer, gp, plan_at(layer, 0)?, cast, &launch(0, cast.origin, cast.facing), false)?);
    }
    if let Some(scatter) = scatter {
        out.extend(scatter_units(layer, gp, cast, scatter, target_cell(cast))?);
    } else if area {
        let centre = layer.children.iter().find_map(|b| match b {
            Bound::MissDo(h, l) if l.missile.eq_ignore_ascii_case(CURSE_CENTRE) => Some((*h, l)),
            _ => None,
        });
        let (h, l) = centre.ok_or(format!("cltdofunc 30: {CURSE_CENTRE} layer missing"))?;
        out.extend(h.spawn(l, gp, cast, &launch(0, target_cell(cast), cast.facing))?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::{audit, coverage, plan, FuncKind};
    use super::*;
    use crate::map_particles::cast::{Release, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
    use serde_json::json;
    use std::collections::BTreeMap;

    const SKILL_HEAD: &str = "skill\t*Id\tsrvdofunc\tsrvmissile\tsrvmissilea\tcltdofunc\tcltmissilea\tcltmissileb\tcltmissilec\tcltcalc1\tcalc1\tParam1\tParam2";
    const MISSILE_HEAD: &str = "Missile\t*ID\tpSrvDoFunc\tpCltDoFunc\tVel\tVelLev\tRange\tAccel\tSize\tLight";
    const MISSILE_ROWS: [&str; 11] = [
        "basebolt\t1\t1\t\t10\t\t30\t\t1\t",
        "fanarrow\t2\t\t\t24\t\t50\t\t1\t",
        "fanbolt\t3\t\t\t20\t\t40\t\t1\t",
        "spraybolt\t4\t\t\t8\t\t50\t\t1\t",
        "spraymark\t5\t\t\t\t\t6\t\t1\t",
        "novaring\t6\t1\t\t24\t\t14\t-1000\t1\t",
        "centrerock\t7\t\t\t\t\tpar2\t\t3\t",
        "cursecast\t8\t\t\t3\t\t20\t\t1\t",
        "cursemark\t9\t\t\t\t\t20\t\t1\t",
        "burst\t10\t\t\t\t\t11\t\t\t",
        "stampbolt\t11\t\t\t24\t\t5+2*lvl\t\t1\t",
    ];

    /// One skills.txt row over `SKILL_HEAD`; srvdofunc 0 creates `basebolt`.
    #[derive(Default)]
    struct S {
        id: u32,
        srvdo: &'static str,
        srva: &'static str,
        func: u32,
        a: &'static str,
        b: &'static str,
        c: &'static str,
        cltcalc: &'static str,
        calc: &'static str,
        p1: &'static str,
        p2: &'static str,
    }

    impl S {
        fn row(&self) -> String {
            let base = if self.srvdo.is_empty() || self.srvdo == "0" { "basebolt" } else { "" };
            format!(
                "t{id}\t{id}\t{srvdo}\t{base}\t{srva}\t{func}\t{a}\t{b}\t{c}\t{cc}\t{calc}\t{p1}\t{p2}",
                id = self.id, srvdo = self.srvdo, srva = self.srva, func = self.func, a = self.a, b = self.b, c = self.c, cc = self.cltcalc, calc = self.calc, p1 = self.p1, p2 = self.p2
            )
        }
    }

    fn entity(programs: &[(&str, Option<f64>)]) -> String {
        let entities: Vec<_> = programs
            .iter()
            .enumerate()
            .map(|(i, (name, scale))| {
                let mut components = vec![json!({"type": "VfxDefinitionComponent", "filename": format!("data/hd/vfx/particles/test/{name}_{i}.particles")})];
                if let Some(s) = scale {
                    components.push(json!({"type": "TransformDefinitionComponent", "scale": {"x": s, "y": s, "z": s}}));
                }
                json!({"name": format!("{name}{i}"), "components": components})
            })
            .collect();
        json!({"entities": entities}).to_string()
    }

    /// The tables of `skills` and the centre row (`None` = no cursecenter row, `Some(f)` = its pCltDoFunc).
    fn files(skills: &[S], centre: Option<&str>, two_programs: bool) -> BTreeMap<String, Vec<u8>> {
        let mut missiles: Vec<String> = MISSILE_ROWS.iter().map(|r| r.to_string()).collect();
        if let Some(f) = centre {
            missiles.push(format!("cursecenter\t191\t\t{f}\t\t\t20\t\t\t"));
        }
        let skills: Vec<String> = skills.iter().map(S::row).collect();
        let names = ["basebolt", "fanarrow", "fanbolt", "spraybolt", "spraymark", "novaring", "centrerock", "cursecast", "cursemark", "burst", "stampbolt"];
        let mut map = serde_json::Map::new();
        let mut out = BTreeMap::new();
        for name in names {
            map.insert(name.to_string(), json!(name));
            let doubled = two_programs && name == "fanarrow";
            let def = if doubled { entity(&[(name, None), (name, Some(2.0))]) } else { entity(&[(name, None)]) };
            out.insert(format!("data/hd/missiles/{name}.json"), def.into_bytes());
        }
        out.insert(SKILLS_TXT.to_string(), format!("{SKILL_HEAD}\n{}\n", skills.join("\n")).into_bytes());
        out.insert(MISSILES_TXT.to_string(), format!("{MISSILE_HEAD}\n{}\n", missiles.join("\n")).into_bytes());
        out.insert(MISSILES_JSON.to_string(), serde_json::Value::Object(map).to_string().into_bytes());
        out
    }

    fn resolve(files: &BTreeMap<String, Vec<u8>>, id: u32, lvl: u32) -> Result<GenericPlan, String> {
        plan(&|rel| files.get(rel).cloned().ok_or(format!("{rel}: missing")), id, lvl)
    }

    fn cast(clip: &str) -> CastInput {
        CastInput {
            origin: [0.0; 3],
            target: [20.0, 0.0, 0.0],
            facing: [1.0, 0.0, 0.0],
            release: Release { time: 0.5, bone: String::new(), offset: [0.0; 3] },
            release_rel: None,
            clip: clip.into(),
            clip_s: 1.0,
            caster: None,
            grid: None,
        }
    }

    fn of_program<'a>(units: &'a [EffectUnit], name: &str) -> Vec<&'a EffectUnit> {
        units.iter().filter(|u| u.program.contains(&format!("/{name}_"))).collect()
    }

    fn layer_of_plan(gp: &GenericPlan) -> &Layer {
        gp.layers.iter().find_map(|b| match b {
            Bound::CltDo(_, l) => Some(l),
            _ => None,
        }).expect("a cltdofunc layer")
    }

    #[test]
    fn registers_exactly_its_ids_without_audit_findings() {
        let (ids, refused) = coverage(FuncKind::CltDo);
        for id in [17, 19, 24, 25, 28, 30] {
            assert!(ids.contains(&id), "{id}");
            assert!(refused.iter().all(|(r, _)| *r != id), "{id}");
        }
        assert_eq!(audit(), Vec::<String>::new());
        assert_eq!(register().len(), 1);
    }

    #[test]
    fn fan_17_counts_by_calc1_and_spreads_across_the_target() {
        let s = S { id: 9001, func: 17, a: "fanarrow", b: "fanbolt", calc: "min(ln12,24)", p1: "3", p2: "1", ..S::default() };
        let files = files(&[s], None, false);
        let gp = resolve(&files, 9001, 2).unwrap();
        let units = gp.spawn(&cast("bow_sc")).unwrap();
        let arrows = of_program(&units, "fanarrow");
        assert_eq!(arrows.len(), 4);
        assert!(of_program(&units, "fanbolt").is_empty());
        let dirs: Vec<[f32; 3]> = arrows.iter().map(|u| u.motion.path(1.0).1).collect();
        assert!(dirs.iter().all(|d| d[0] > 0.9 && d[1] == 0.0));
        assert!(dirs.windows(2).all(|w| w[0][2] > w[1][2]), "{dirs:?}");
        assert!(arrows.iter().all(|u| u.anchor == [0.0; 3] && u.delay_s == 0.5));
        assert_eq!(arrows[0].policies.len(), 1);
        assert!(arrows[0].policies[0].contains("cltdofunc 17"));
    }

    #[test]
    fn fan_17_crossbow_clip_shoots_cltmissileb_and_a_level_raises_the_count() {
        let s = S { id: 9001, func: 17, a: "fanarrow", b: "fanbolt", calc: "min(ln12,24)", p1: "3", p2: "1", ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 4).unwrap().spawn(&cast("xbw_sc")).unwrap();
        assert!(of_program(&units, "fanarrow").is_empty());
        assert_eq!(of_program(&units, "fanbolt").len(), 6);
    }

    #[test]
    fn fan_17_refuses_a_count_out_of_range_or_an_unported_formula_and_skips_zero() {
        let big = S { id: 9001, func: 17, a: "fanarrow", calc: "100", ..S::default() };
        let stat = S { id: 9002, func: 17, a: "fanarrow", calc: "unported('x'.accr)", ..S::default() };
        let zero = S { id: 9003, func: 17, a: "fanarrow", calc: "0", ..S::default() };
        let none = S { id: 9004, func: 17, calc: "1", ..S::default() };
        let files = files(&[big, stat, zero, none], None, false);
        assert!(resolve(&files, 9001, 1).unwrap_err().contains("calc1 100"));
        assert!(resolve(&files, 9002, 1).unwrap_err().contains("calc1"));
        assert!(resolve(&files, 9004, 1).unwrap_err().contains("cltmissilea"));
        let units = resolve(&files, 9003, 1).unwrap().spawn(&cast("bow_sc")).unwrap();
        assert!(of_program(&units, "fanarrow").is_empty());
    }

    #[test]
    fn fan_17_resolves_a_formula_range_and_scales_every_program_of_a_multi_program_entity() {
        let s = S { id: 9001, func: 17, a: "stampbolt", calc: "2", ..S::default() };
        let twin = S { id: 9002, func: 17, a: "fanarrow", calc: "1", ..S::default() };
        let files = files(&[s, twin], None, true);
        let gp = resolve(&files, 9001, 3).unwrap();
        assert_eq!(layer_of_plan(&gp).plans[0].range_frames, 11.0);
        let units = resolve(&files, 9002, 1).unwrap().spawn(&cast("bow_sc")).unwrap();
        let plain = of_program(&units, "fanarrow");
        assert_eq!(plain.len(), 2);
        let scales: Vec<f32> = plain.iter().map(|u| u.motion.scale_at(0.0)).collect();
        assert!(scales.contains(&1.0) && scales.contains(&2.0), "{scales:?}");
    }

    #[test]
    fn spray_19_creates_calc1_bolts_at_the_target_on_the_linear_path() {
        let s = S { id: 9001, func: 19, a: "spraybolt", b: "spraybolt", c: "spraybolt", calc: "par1+lvl/par2", p1: "3", p2: "2", ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 2).unwrap().spawn(&cast("bow_sc")).unwrap();
        let bolts = of_program(&units, "spraybolt");
        assert_eq!(bolts.len(), 4);
        for (n, u) in bolts.iter().enumerate() {
            assert_eq!(u.anchor, [21.0, 0.0, 1.0]);
            assert_eq!(u.delay_s, 0.5);
            assert_eq!(u.seed, Some(n as u32 + 1));
            assert_eq!(u.missile_frames, Some((50.0, 25.0)));
        }
        assert!(bolts[0].policies[0].contains("cltdofunc 19"));
        assert!(bolts.iter().any(|u| u.motion.path(0.4).0 != [0.0; 3]), "the bolts leave the target");
    }

    #[test]
    fn spray_19_stands_a_velocity_less_missile_at_the_target_for_its_range() {
        let s = S { id: 9001, func: 19, a: "spraymark", calc: "2", ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 1).unwrap().spawn(&cast("bow_sc")).unwrap();
        let marks = of_program(&units, "spraymark");
        assert_eq!(marks.len(), 2);
        assert!(marks.iter().all(|u| u.anchor == [21.0, 0.0, 1.0] && u.motion.speed_at(0.1) == 0.0));
        assert!(marks.iter().all(|u| (u.life_s - 6.0 / 25.0).abs() < 1e-6));
    }

    #[test]
    fn ring_25_launches_the_64_entry_ring_with_the_cltcalc1_velocity() {
        let s = S { id: 9001, func: 25, a: "novaring", cltcalc: "2*par1", p1: "3", ..S::default() };
        let files = files(&[s], None, false);
        let gp = resolve(&files, 9001, 1).unwrap();
        assert_eq!(layer_of_plan(&gp).plans[0].vel, 30);
        let units = gp.spawn(&cast("sc")).unwrap();
        let ring = of_program(&units, "novaring");
        assert_eq!(ring.len(), 64);
        for (i, u) in ring.iter().enumerate() {
            let d = ring_dir(i);
            let h = u.motion.path(0.2).1;
            assert!((0..3).all(|k| (h[k] - d[k]).abs() < 1e-5), "{i}");
        }
        assert!(ring[0].motion.speed_at(0.0) > 0.0);
        assert!(ring.iter().all(|u| u.delay_s == 0.5));
    }

    #[test]
    fn ring_25_leaves_the_ring_to_the_creation_stage_when_it_draws_the_same_missile() {
        let s = S { id: 9001, srvdo: "22", srva: "novaring", func: 25, a: "novaring", calc: "0", ..S::default() };
        let files = files(&[s], None, false);
        let gp = resolve(&files, 9001, 1).unwrap();
        let units = gp.spawn(&cast("sc")).unwrap();
        assert_eq!(of_program(&units, "novaring").len(), 64, "one ring, not two");
    }

    #[test]
    fn ring_25_refuses_a_missile_without_velocity() {
        let s = S { id: 9001, func: 25, a: "spraymark", ..S::default() };
        let files = files(&[s], None, false);
        assert!(resolve(&files, 9001, 1).unwrap_err().contains("no velocity"));
    }

    #[test]
    fn beam_24_shoots_one_missile_at_the_target_for_calc1_frames() {
        let s = S { id: 9001, srvdo: "19", srva: "fanarrow", func: 24, a: "fanarrow", b: "fanbolt", calc: "ln12/2", p1: "20", p2: "4", ..S::default() };
        let gp = resolve(&files(&[s], None, false), 9001, 3).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..32 {
            let units = gp.spawn(&cast("sc")).unwrap();
            assert_eq!(units.len(), 1);
            assert_eq!(units[0].missile_frames, Some((14.0, 25.0)));
            assert_eq!(units[0].motion.path(0.1).1, [1.0, 0.0, 0.0]);
            seen.insert(units[0].program.clone());
        }
        assert_eq!(seen.len(), 2, "both missiles take turns");
    }

    #[test]
    fn curse_30_scatters_its_drop_over_the_radius_of_the_centre() {
        let mut files = files(&[S { id: 9001, func: 30, a: "cursemark", c: "cursecast", ..S::default() }], Some("17"), false);
        let skills = String::from_utf8(files[SKILLS_TXT].clone()).unwrap();
        let skills: Vec<String> = skills.lines().zip(["aurarangecalc", "13"]).map(|(l, v)| format!("{l}\t{v}")).collect();
        files.insert(SKILLS_TXT.into(), skills.join("\n").into_bytes());
        let missiles = String::from_utf8(files[MISSILES_TXT].clone()).unwrap();
        let missiles: Vec<String> = missiles.lines().map(|l| format!("{l}\t{}", if l.starts_with("Missile") { "CltParam1" } else if l.starts_with("cursecenter") { "7" } else { "" })).collect();
        files.insert(MISSILES_TXT.into(), missiles.join("\n").into_bytes());
        let units = resolve(&files, 9001, 1).unwrap().spawn(&cast("sc")).unwrap();
        assert_eq!(of_program(&units, "cursecast").len(), 1);
        let drops = of_program(&units, "cursemark");
        assert!(drops.len() > 20 && drops.len() <= SCATTER_CAP, "{}", drops.len());
        for u in &drops {
            let (x, z) = (u.anchor[0] - 21.0, u.anchor[2] - 1.0);
            assert!(x.hypot(z) <= 20.0 && x % 4.0 == 0.0, "{:?}", u.anchor);
        }
        let mut frames: Vec<u32> = drops.iter().map(|u| ((u.delay_s - 0.5) * 25.0).round() as u32).collect();
        frames.dedup();
        assert_eq!(frames, [0, 3, 6]);
    }

    #[test]
    fn drop_28_places_cltmissilea_at_the_target_cell_for_its_formula_range() {
        let s = S { id: 9001, func: 28, a: "centrerock", p2: "7", ..S::default() };
        let files = files(&[s], None, false);
        let gp = resolve(&files, 9001, 1).unwrap();
        let units = gp.spawn(&cast("sc")).unwrap();
        let rock = of_program(&units, "centrerock");
        assert_eq!(rock.len(), 1);
        assert_eq!(rock[0].anchor, [21.0, 0.0, 1.0]);
        assert_eq!(rock[0].delay_s, 0.5);
        assert_eq!(rock[0].missile_frames, Some((7.0, 25.0)));
        assert_eq!(rock[0].motion.speed_at(0.0), 0.0);
        assert!(rock[0].policies[0].contains("cltdofunc 28"));
    }

    #[test]
    fn drop_28_without_a_client_missile_draws_nothing() {
        let s = S { id: 9001, func: 28, ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 1).unwrap().spawn(&cast("sc")).unwrap();
        assert!(of_program(&units, "centrerock").is_empty());
        assert!(units.iter().all(|u| u.program.contains("/basebolt_")));
    }

    #[test]
    fn drop_28_refuses_a_range_formula_that_is_empty_or_unported() {
        let s = S { id: 9001, func: 28, a: "centrerock", p2: "", ..S::default() };
        let files = files(&[s], None, false);
        assert!(resolve(&files, 9001, 1).unwrap_err().contains("evaluates to 0"));
        let mut bad = files.clone();
        let rows = String::from_utf8(bad[MISSILES_TXT].clone()).unwrap().replace("\tpar2\t", "\tstat('x'.accr)\t");
        bad.insert(MISSILES_TXT.to_string(), rows.into_bytes());
        assert!(resolve(&bad, 9001, 1).unwrap_err().contains("Range"));
    }

    #[test]
    fn curse_30_flies_cltmissilec_from_the_caster_toward_the_target() {
        let s = S { id: 9001, func: 30, c: "cursecast", ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 1).unwrap().spawn(&cast("sc")).unwrap();
        let cast_units = of_program(&units, "cursecast");
        assert_eq!(cast_units.len(), 1);
        assert_eq!(cast_units[0].anchor, [0.0; 3]);
        assert!(cast_units[0].motion.speed_at(0.0) > 0.0);
        assert!(cast_units[0].policies[0].contains("cltdofunc 30"));
    }

    #[test]
    fn curse_30_stands_a_velocity_less_cltmissilec_at_the_caster() {
        let s = S { id: 9001, func: 30, c: "burst", ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 1).unwrap().spawn(&cast("sc")).unwrap();
        let burst = of_program(&units, "burst");
        assert_eq!(burst.len(), 1);
        assert_eq!(burst[0].motion.speed_at(0.0), 0.0);
        assert_eq!(burst[0].missile_frames, Some((11.0, 25.0)));
    }

    #[test]
    fn curse_30_without_missiles_is_the_overlay_only_row() {
        let s = S { id: 9001, func: 30, ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 1).unwrap().spawn(&cast("sc")).unwrap();
        assert!(units.iter().all(|u| u.program.contains("/basebolt_")));
    }

    #[test]
    fn curse_30_area_needs_the_cursecenter_row_and_its_client_function() {
        let s = S { id: 9001, func: 30, a: "cursemark", c: "cursecast", ..S::default() };
        let absent = files(std::slice::from_ref(&s), None, false);
        assert!(resolve(&absent, 9001, 1).unwrap_err().contains("cursecenter"));
        let inert = files(&[s], Some(""), false);
        assert!(resolve(&inert, 9001, 1).unwrap_err().contains("no pCltDoFunc"));
    }

    #[test]
    fn spray_19_composes_charged_bolt_lanes_with_pcltdofunc19_submissiles() {
        let skills = "skill\t*Id\tsrvdofunc\tcltdofunc\tcltmissilea\tcalc1\n\
            quake_spray\t9050\t8\t19\tquake_bolt\t48\n";
        let missiles = "Missile\t*ID\tVel\tRange\tSize\tpCltDoFunc\tCltParam1\tCltParam2\tCltSubMissile1\n\
            quake_bolt\t1\t32\t50\t1\t19\t5\t11\tquake_sub\n\
            quake_sub\t2\t12\t10\t1\t1\t\t\t\n";
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (MISSILES_JSON.to_string(), json!({"quake_bolt": "quake_bolt", "quake_sub": "quake_sub"}).to_string().into_bytes()),
            ("data/hd/missiles/quake_bolt.json".to_string(), entity(&[("quake_bolt", None)]).into_bytes()),
            ("data/hd/missiles/quake_sub.json".to_string(), entity(&[("quake_sub", None)]).into_bytes()),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let cast_fx = crate::map_particles::castapi::GenericCast::resolve_at(&read, 9050, 1).unwrap();
        let units = cast_fx.spawn(&cast("sc")).unwrap();
        let bolts = of_program(&units, "quake_bolt");
        let subs = of_program(&units, "quake_sub");
        assert!(bolts.len() >= 20, "distinct zigzag lanes survive drop_repeats: {}", bolts.len());
        let mut distinct_z: Vec<i32> = bolts.iter().map(|u| (u.motion.path(u.life_s).0[2] * 10.0).round() as i32).collect();
        distinct_z.sort_unstable();
        distinct_z.dedup();
        assert!(distinct_z.len() > 5, "bolts fan out non-collinearly: {distinct_z:?}");
        assert!(subs.iter().any(|s| (s.anchor[2] - 1.0).abs() > 1.0), "sub-missiles spawn off the straight axis along zigzag lanes");
        assert!(subs.len() > bolts.len() * 2, "each lane emits periodic sub-missiles: {} subs for {} bolts", subs.len(), bolts.len());
    }
}
