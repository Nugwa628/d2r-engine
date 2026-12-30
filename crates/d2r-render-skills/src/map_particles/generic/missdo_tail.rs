//! pCltDoFunc tail: the classic client missile functions outside the basic, firewall and nova families, as data-driven handlers.
use super::{func_of, lookup, misshits, missdos, Bound, Ctx, FuncKind, GenericPlan, Hit, Launch, Layer, MissDo, Registry, Row};
use crate::map_particles::cast::{int, Creation, MissilePlan};
use crate::map_particles::castapi::blizzard::{children as fall_children, Field, FIXTURE_SEED};
use crate::map_particles::castapi::chargedbolt::{cell_centre_world, world_cell, Seed, PATH_HIGH_SEED};
use crate::map_particles::castapi::druid::{cell_children, cell_free, col, eruption_cracks, Sampled, CELL_TEST};
use crate::map_particles::castapi::firewall::{dir_q12, firewall_velocity};
use crate::map_particles::castapi::{CastInput, EffectMotion, EffectUnit, Fixed};
use crate::map_particles::diablo::CLASSIC_HZ;
use std::sync::Arc;

const N_RANGE: usize = 0;
const N_P1: usize = 1;
const N_P2: usize = 2;
const N_P3: usize = 3;
const N_P4: usize = 4;
const N_INIT: usize = 6;
/// Upper bound on total spider spawns across nested `pCltDoFunc=15` sub-missile chains.
const MAX_SPIDER_SPAWNS: usize = 256;

/// Upper bound on total spawns expanded by a `pCltDoFunc=15` spider missile chain.
fn spider_spawn_count(cx: &Ctx, row: &Row, seen: &mut std::collections::BTreeSet<String>) -> Result<usize, String> {
    let key = name_of(row).to_ascii_lowercase();
    if !seen.insert(key.clone()) {
        return Ok(1);
    }
    let range = range_of(cx, row)?;
    let every = int(row, "CltParam1").unwrap_or(0).max(1);
    let steps = if range > every { ((range - 1) / every) as usize } else { 0 };
    let per_step = match slot(row, "CltSubMissile1") {
        Some(sub) if !sub.eq_ignore_ascii_case(&name_of(row)) => {
            let child = cx.tables.missile(&sub)?;
            if func_of(child, FuncKind::MissDo)? == Some(15) {
                spider_spawn_count(cx, child, seen)?
            } else {
                1
            }
        }
        _ => 1,
    };
    seen.remove(&key);
    Ok(1usize.saturating_add(steps.saturating_mul(per_step)))
}

/// Frames since creation: `GetRemainingFrames` ascends (InitSteps gating and the recorded Blizzard events agree).
const FRAME_NOTE: &str = "frame counter = frames since creation (GetRemainingFrames; the recorded Blizzard events and the InitSteps gating agree, HYPOTHESIS)";
const SEED_NOTE: &str = "unit seed = (anchor cell x, 666) (HOST POLICY; the client unit seed is UNRESOLVED)";
const NO_LIVE: &str = "no live units in the viewer";

pub(crate) struct Tail;
pub(crate) static TAIL: Tail = Tail;

const IDS: &[u32] = &[2, 3, 7, 10, 13, 15, 16, 18, 23, 25, 28, 30, 37, 43, 45, 46, 47, 48, 49, 51, 53, 60, 63, 67, 68, 69];

const HARD_IDS: &str = "spawns hard-coded retail missile ids, which are not columns of the installed table";

const REFUSED: &[(u32, &str)] = &[
    (17, "MISSILE_CltDoFn17_CurseCenter reads the stream missile and stream range stored on the unit by the creating curse skill"),
    (21, "MISSILE_CltDoFn21_BrDeathControl runs on the dying owner unit with a unit-seed offset and a speed-tier timer kept in TargetX"),
    (22, "MISSILE_CltDoFn22_BrDeathLightningBolt turns the TargetX/TargetY delta stored by its control missile"),
    (24, "MISSILE_CltDoFn24_CairnStones scans the room's object list for the Cairn Stone objects (object classes 17 to 21)"),
    (26, "MISSILE_CltDoFn26_MephistoDeathControl counts down timers kept in TargetX/TargetY and spawns relative to the dying owner"),
    (27, "MISSILE_CltDoFn27_BossFireWallMaker re-aims by the TargetX/TargetY delta stored by the creating skill"),
    (29, "MISSILE_CltDoFn29_AndyControl is the Andariel death script: owner unit, screen shake and fixed frame schedule"),
    (31, "MISSILE_CltDoFn31_HoradricStaff spawns hard-coded retail missile ids (Radamenthandofgod, Horadriclight, Horadriclightning, Dust) with a screen shake"),
    (32, "MISSILE_CltDoFn32_RadamentDeath spawns hard-coded retail missile ids (Taintedsunflash, Radamenthandofgod) on a frame-threshold table"),
    (33, "MISSILE_CltDoFn33_TaintedSunControl looks up the Horadric object by the stored GUID and spawns hard-coded retail missile ids"),
    (34, "MISSILE_CltDoFn34_TaintedSunBall steers by a server-side control missile found by the stored GUID"),
    (35, "MISSILE_CltDoFn35_QueenDeathCenter spawns the hard-coded retail missile id Queendeathglob"),
    (36, "MISSILE_CltDoFn36_DurielDeathControl spawns hard-coded retail missile ids (Explodingarrowexp, Durieldeathrock) with a screen shake"),
    (38, "MISSILE_CltDoFn38_HfControl finds the Hellforge object by the stored GUID and rings it with a screen shake"),
    (39, "MISSILE_CltDoFn39_HfFragment pins the animation frame to 0 while the owner exists"),
    (40, "MISSILE_CltDoFn40_HfFragment3 aims at the Hellforge object stored in TargetX with a unit-seed countdown"),
    (41, "MISSILE_CltDoFn41_HfSpirit changes the animation speed and the velocity offset at fixed frames"),
    (42, "MISSILE_CltDoFn42_IzualControl reads the hard-coded missiles.txt row 379 and spawns the hard-coded retail missile ids Izualmistloop and Izuallightning"),
    (44, "MISSILE_CltDoFn44_Distraction runs only while the owner's current skill is the missile's skill"),
    (54, "MISSILE_CltDoFn54_AnyaCenter spawns hard-coded retail missile ids (Anyaicemagic, Anyasteam1) with a screen shake"),
    (55, "MISSILE_CltDoFn55_AncientDeathCenter spawns the hard-coded retail missile id AncientDeathCloud"),
    (56, "MISSILE_CltDoFn56_BaalTauntControl picks its sub-missile slot by the unit seed and explodes the sub-missile at once"),
    (57, "MISSILE_CltDoFn57_BladeShield follows the live owner and spawns on the owner's skill coordinates with a stored spawn count"),
    (58, "MISSILE_CltDoFn58_RoyalStrikeChaosIce bends its path by the TargetX/TargetY pair packed by the creating skill"),
    (59, "MISSILE_CltDoFn59_WorldStoneChip removes the chip by Z bounds stored in TargetX/TargetY by the creating skill"),
    (61, "MISSILE_CltDoFn61_OverseerControl spawns hard-coded retail missile ids (CatapultColdBall, CatapultMeteorBall) at the owner's facing"),
    (62, "MISSILE_CltDoFn62_NehlithakControl spawns hard-coded retail missile ids (Nehlithakhole, Nehlithakholelight) and Baal lightning at the owner"),
    (64, "MISSILE_CltDoFn64_BaalFxControl spawns the hard-coded retail missile ids Baalfxspirit1 and BaalfxBaalHeadAppear on a fixed frame schedule"),
    (65, "MISSILE_CltDoFn65_BaalFxSpirit follows the state of its server-side control missile found by the stored GUID"),
    (66, "MISSILE_CltDoFn66_WorldStoneShake is a screen shake (View::SetShake), not a particle effect"),
    (70, "id above the 68-entry classic client dispatch table; the extension function body is not in the reconstructed client source"),
    (71, "id above the 68-entry classic client dispatch table; the extension function body is not in the reconstructed client source"),
    (73, "id above the 68-entry classic client dispatch table; the extension function body is not in the reconstructed client source"),
    (74, "id above the 68-entry classic client dispatch table; the extension function body is not in the reconstructed client source"),
    (75, "id above the 68-entry classic client dispatch table; the extension function body is not in the reconstructed client source"),
    (76, "id above the 68-entry classic client dispatch table; the extension function body is not in the reconstructed client source"),
    (77, "id above the 68-entry classic client dispatch table; the extension function body is not in the reconstructed client source"),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pick {
    First,
    Fire,
    Variant,
}

#[derive(Debug)]
struct Falling {
    radius: i32,
    interval: i32,
    ids: (i32, i32),
}

#[derive(Debug)]
enum Op {
    Body { note: &'static str },
    Follow,
    Trail { pick: Pick, inherit: bool, gate: i32, mirror: bool },
    Burst,
    Vines,
    Mist,
    Chest,
    Fog,
    Falling(Falling),
    Eruption { spread: i32, every: i32 },
    Recycler,
    Timed,
    Cross,
    Orbit { every: i32 },
    Spider { every: i32, own_copies: bool },
}

/// One sub-missile row: a plain unit (flight or standing), or the handler and hit layer it brings, by index into `Layer::children`.
#[derive(Debug)]
struct Kid {
    name: String,
    vel: i32,
    plan: Option<usize>,
    motion: Option<usize>,
    hit: Option<usize>,
}

#[derive(Debug)]
struct Data {
    op: Op,
    own: bool,
    kids: Vec<Option<Kid>>,
}

struct Shape {
    op: Op,
    kids: Vec<Option<String>>,
    own_required: bool,
    falling: bool,
}

#[derive(Clone, Copy)]
struct Site {
    at: [f32; 3],
    dir: [f32; 3],
    heading: [f32; 3],
    delay_s: f32,
    lit: bool,
}

fn name_of(row: &Row) -> String {
    row.get("Missile").cloned().unwrap_or_default()
}

fn secs(frames: i32) -> f32 {
    frames as f32 / CLASSIC_HZ
}

fn need(row: &Row, column: &str) -> Result<String, String> {
    col(row, column).map(str::to_string).ok_or_else(|| format!("missile {}: no {column} (the client removes the missile without it)", name_of(row)))
}

fn slot(row: &Row, column: &str) -> Option<String> {
    col(row, column).map(str::to_string)
}

fn skill_params(cx: &Ctx) -> [i32; 8] {
    std::array::from_fn(|k| int(cx.skill, &format!("Param{}", k + 1)).unwrap_or(0))
}

fn skill_calc(cx: &Ctx, column: &str) -> Result<i32, String> {
    let formula = cx.skill.get(column).map(String::as_str).unwrap_or("");
    super::skill_calc(formula, &skill_params(cx), cx.lvl as i32).map_err(|e| format!("skills.txt {column}: {e}"))
}

/// The missile `Range`: an integer, or a skill formula (`par1+2`, `25+15*lvl`) at the cast level; a `skill('X'.lvl)` term reads that level too.
fn range_of(cx: &Ctx, row: &Row) -> Result<i32, String> {
    let raw = row.get("Range").map(|v| v.trim()).unwrap_or("");
    if raw.is_empty() {
        return Err(format!("missile {}: no Range", name_of(row)));
    }
    match raw.parse::<i32>() {
        Ok(n) => Ok(n.max(1)),
        Err(_) => super::skill_calc(raw, &skill_params(cx), cx.lvl as i32).map(|n| n.max(1)).map_err(|e| format!("missile {} Range: {e}", name_of(row))),
    }
}

/// `true` for the two ways a row has no HD program: no `missiles.json` entry, or an entity without a VFX component.
fn no_vfx(error: &str) -> bool {
    error.contains(" has no entry for ") || error.ends_with(": no program")
}

/// A moving row (`Vel` above 0) as a flight plan, any other row as a standing unit; both at the evaluated `Range`.
fn build(cx: &Ctx, row: &Row, range: i32) -> Result<MissilePlan, String> {
    super::create::row_plan_for_generic_at(cx, row, Creation::Single, 0, Some(range))
}

/// `MISSILE_SetupFallingZPos`: the unit starts at max(CltParam1, step) and drops `step` = max(CltParam2, 1) per frame.
fn landing_frames(row: &Row) -> i32 {
    let step = int(row, "CltParam2").unwrap_or(0).max(1);
    step.max(int(row, "CltParam1").unwrap_or(0)) / step
}

fn kid_of(cx: &Ctx, layer: &mut Layer, own_name: &str, name: &str, falling: bool) -> Result<Kid, String> {
    if name.eq_ignore_ascii_case(own_name) {
        return Err(format!("missile {own_name}: sub-missile {name} is the row itself"));
    }
    let row = cx.tables.missile(name)?;
    let resolved_row = super::missdo::resolved(cx, row);
    let r = resolved_row.as_ref().unwrap_or(row);
    let vel = int(r, "Vel").unwrap_or(0) + cx.lvl as i32 * int(r, "VelLev").unwrap_or(0) / 8;
    let mut kid = Kid { name: name_of(row), vel, plan: None, motion: None, hit: None };
    match func_of(row, FuncKind::MissDo)? {
        None | Some(1) => {
            let range = if falling { landing_frames(row) } else { range_of(cx, row)? };
            if let Some(p) = super::create::child_row_plan(cx, row, Some(range))? {
                kid.plan = Some(layer.plans.len());
                layer.plans.push(p);
            }
        }
        Some(f) => {
            let h = lookup(FuncKind::MissDo, f, missdos(), |h| h.ids(), |h| h.refused()).map_err(|e| format!("missile {name}: {e}"))?;
            let child_layer = h.plan(cx, f, row)?;
            if !child_layer.plans.iter().any(|p| p.missile.eq_ignore_ascii_case(&kid.name))
                && let Some(p) = super::create::child_row_plan(cx, row, None)?
            {
                layer.plans.push(p);
            }
            kid.motion = Some(layer.children.len());
            layer.children.push(Bound::MissDo(h, child_layer));
        }
    }
    if let Some(f) = func_of(row, FuncKind::MissHit)? {
        let h = lookup(FuncKind::MissHit, f, misshits(), |h| h.ids(), |h| h.refused()).map_err(|e| format!("missile {name}: {e}"))?;
        kid.hit = Some(layer.children.len());
        layer.children.push(Bound::MissHit(h, h.plan(cx, f, row)?));
    }
    Ok(kid)
}

fn falling_ids(cx: &Ctx, row: &Row) -> Result<((i32, i32), Vec<Option<String>>), String> {
    let first = need(row, "CltSubMissile1")?;
    let id_of = |n: &str| cx.tables.missile(n).and_then(|r| int(r, "*ID").ok_or(format!("missiles.txt {n}: no *ID")));
    let lo = id_of(&first)?;
    let hi = slot(row, "CltSubMissile2").map(|n| id_of(&n)).transpose()?.map_or(lo, |h| h.max(lo));
    let names = (lo..=hi)
        .map(|id| cx.tables.missiles.iter().find(|r| int(r, "*ID") == Some(id)).map(|r| Some(name_of(r))).ok_or(format!("missiles.txt has no id {id}")))
        .collect::<Result<_, _>>()?;
    Ok(((lo, hi), names))
}

fn shape_of(cx: &Ctx, func: u32, row: &Row, n: &[i64]) -> Result<Shape, String> {
    let kids = |cols: &[&str]| cols.iter().map(|c| slot(row, c)).collect::<Vec<_>>();
    let body = |note| Shape { op: Op::Body { note }, kids: Vec::new(), own_required: true, falling: false };
    let trail = |pick, inherit, gate, mirror, cols: &[&str], required: bool| -> Result<Shape, String> {
        if required {
            need(row, "CltSubMissile1")?;
        }
        Ok(Shape { op: Op::Trail { pick, inherit, gate, mirror }, kids: kids(cols), own_required: true, falling: false })
    };
    let one = |op, own_required| -> Result<Shape, String> { Ok(Shape { op, kids: vec![Some(need(row, "CltSubMissile1")?)], own_required, falling: false }) };
    let centre = |op, cols: &[&str], falling| Shape { op, kids: kids(cols), own_required: false, falling };
    match func {
        2 => Ok(body("MISSILE_CltDoFn02_GroundSplat: the unit dies at its animation cycle end (a program-driven end here) and is the basic missile otherwise")),
        7 => Ok(body("MISSILE_CltDoFn07_Homing recalculates its path toward the confirmed target unit only; without live units it is the basic missile")),
        23 => Ok(body("MISSILE_CltDoFn23_DenOfEvilLight re-arms its clock to frame 500 below frame 100 until the server removes it; the viewer holds the Range")),
        37 => Ok(body("MISSILE_CltDoFn37_DiabloAppears adds a screen shake at frame 150 and a sound at frame 50; the unit itself is the basic missile")),
        15 => {
            let sub = slot(row, "CltSubMissile1");
            // A row naming itself is drawn as copies of its own unit, so planning never recurses.
            let own_copies = sub.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(&name_of(row)));
            let total = spider_spawn_count(cx, row, &mut std::collections::BTreeSet::new())?;
            if total > MAX_SPIDER_SPAWNS {
                return Err(format!("pCltDoFunc 15 {}: spawn expansion ({total}) exceeds cap ({MAX_SPIDER_SPAWNS})", name_of(row)));
            }
            let every = (n[N_P1] as i32).max(1);
            Ok(Shape { op: Op::Spider { every, own_copies }, kids: vec![sub.filter(|_| !own_copies)], own_required: true, falling: false })
        }
        43 => Ok(Shape { op: Op::Follow, kids: Vec::new(), own_required: true, falling: false }),
        3 => trail(Pick::First, false, 0, false, &["CltSubMissile1"], false),
        18 => trail(Pick::First, true, n[N_INIT] as i32, false, &["CltSubMissile1"], true),
        46 => trail(Pick::First, true, n[N_INIT] as i32, true, &["CltSubMissile1"], false),
        53 | 68 => trail(Pick::First, false, 0, false, &["CltSubMissile1"], true),
        16 => trail(Pick::Variant, false, 0, false, &["CltSubMissile1"], true),
        47 => trail(Pick::Fire, false, 0, false, &["CltSubMissile1", "CltSubMissile2", "CltSubMissile3"], true),
        49 => one(Op::Vines, true),
        25 => one(Op::Mist, true),
        30 => one(Op::Chest, false),
        45 => one(Op::Fog, false),
        28 => one(Op::Cross, false),
        48 => {
            need(row, "CltSubMissile1")?;
            let (spread, every) = (skill_calc(cx, "calc1")?.max(2), skill_calc(cx, "calc2")?.max(1));
            Ok(centre(Op::Eruption { spread, every }, &["CltSubMissile1", "CltSubMissile2"], false))
        }
        51 => Ok(centre(Op::Recycler, &["CltSubMissile1", "CltSubMissile2"], false)),
        67 => Ok(centre(Op::Timed, &["CltSubMissile1", "CltSubMissile2", "CltSubMissile3"], false)),
        69 => {
            const CLT: [&str; 3] = ["CltSubMissile1", "CltSubMissile2", "CltSubMissile3"];
            const SRV: [&str; 3] = ["SubMissile1", "SubMissile2", "SubMissile3"];
            let cols = if CLT.iter().any(|c| slot(row, c).is_some()) { &CLT } else { &SRV };
            Ok(centre(Op::Burst, cols, false))
        }
        13 => {
            let (radius, interval) = (skill_calc(cx, "calc1")?, skill_calc(cx, "calc2")?);
            if radius < 2 || interval < 1 {
                return Err(format!("missile {}: radius {radius} / interval {interval} outside the ported selector (the client removes the missile)", name_of(row)));
            }
            let (ids, names) = falling_ids(cx, row)?;
            Ok(Shape { op: Op::Falling(Falling { radius, interval, ids }), kids: names, own_required: false, falling: true })
        }
        10 => {
            let (ids, names) = falling_ids(cx, row)?;
            let steps = (cx.lvl as i32) / (n[N_P3] as i32).max(1);
            let radius = n[N_P1] as i32 + steps.max(2);
            let interval = (n[N_P2] as i32 - steps).max(3);
            Ok(Shape { op: Op::Falling(Falling { radius, interval, ids }), kids: names, own_required: false, falling: true })
        }
        60 => Ok(Shape { op: Op::Orbit { every: 2 }, kids: Vec::new(), own_required: true, falling: false }),
        63 => Ok(Shape { op: Op::Orbit { every: 1 }, kids: Vec::new(), own_required: true, falling: false }),
        _ => Err(format!("pCltDoFunc {func}: not a tail handler id")),
    }
}

impl MissDo for Tail {
    fn ids(&self) -> &'static [u32] {
        IDS
    }

    fn refused(&self) -> &'static [(u32, &'static str)] {
        REFUSED
    }

    fn plan(&self, cx: &Ctx, func: u32, row: &Row) -> Result<Layer, String> {
        let name = name_of(row);
        let _guard = super::PlanGuard::enter(&name)?;
        let range = range_of(cx, row)?;
        let par = |k: usize| int(row, &format!("CltParam{k}")).unwrap_or(0);
        let mut layer = Layer::new(func, &name);
        layer.nums = [range, par(1), par(2), par(3), par(4), par(5), int(row, "InitSteps").unwrap_or(0)].map(i64::from).to_vec();
        let shape = shape_of(cx, func, row, &layer.nums)?;
        let has_kids = shape.kids.iter().any(Option::is_some);
        let own = match build(cx, row, range) {
            Ok(p)
                if !p.is_visible()
                    && !has_kids
                    && matches!(shape.op, Op::Burst)
                    && func_of(row, FuncKind::MissHit)?.is_none()
                    && int(row, "AlwaysExplode") != Some(1) =>
            {
                return Err(format!("data/hd/missiles/{}.json: no program", p.entity));
            }
            Ok(p) => Some(p),
            Err(e) if (!shape.own_required || has_kids) && no_vfx(&e) => {
                if shape.own_required
                    || func_of(row, FuncKind::MissHit)?.is_some()
                    || int(row, "AlwaysExplode") == Some(1)
                {
                    Some(super::create::empty_row_plan(cx, row, Creation::Single, 0, Some(range))?)
                } else if !has_kids && matches!(shape.op, Op::Burst) {
                    return Err(e);
                } else {
                    None
                }
            }
            Err(e) => return Err(e),
        };
        let has_own = own.is_some();
        layer.plans.extend(own);
        let mut kids = Vec::with_capacity(shape.kids.len());
        for kid in &shape.kids {
            kids.push(kid.as_ref().map(|k| kid_of(cx, &mut layer, &name, k, shape.falling)).transpose()?);
        }
        layer.data = Some(Arc::new(Data { op: shape.op, own: has_own, kids }));
        Ok(layer)
    }

    fn spawn(&self, layer: &Layer, plan: &GenericPlan, cast: &CastInput, launch: &Launch) -> Result<Vec<EffectUnit>, String> {
        let data = layer.data.as_ref().and_then(|d| d.downcast_ref::<Data>()).ok_or_else(|| format!("pCltDoFunc {} layer {}: no planned data", layer.func, layer.missile))?;
        let own = data.own.then(|| plan.base.all().into_iter().find(|p| p.missile.eq_ignore_ascii_case(&layer.missile)).unwrap_or(&layer.plans[0]));
        let run = Run { layer, plan, cast, launch, data, own };
        let (mut units, notes) = run.run()?;
        if !units.is_empty() {
            let first = units.iter().position(EffectUnit::is_visible).unwrap_or(0);
            units[first].policies.extend(notes);
        }
        Ok(super::flight::launched(units, &layer.missile))
    }
}

static ENTRIES: Registry<dyn MissDo> = &[&TAIL];

pub(crate) fn register() -> Registry<dyn MissDo> {
    ENTRIES
}

fn own_units(p: &MissilePlan, cast: &CastInput, launch: &Launch) -> Vec<EffectUnit> {
    if p.vel > 0 && p.accel != 0 {
        return p.table_units(launch.anchor, launch.dir, Vec::new(), cast.release.time.max(0.0) + launch.delay_s, p.range_s(), None);
    }
    super::straight_units(p, cast, launch)
}

/// A plain sub-missile unit: a flight along `dir`, or a standing unit with `heading`; every program and uniform scale of its entity.
fn kid_units(p: &MissilePlan, cast: &CastInput, site: Site) -> Vec<EffectUnit> {
    let mut u = if p.vel > 0 {
        EffectUnit::missile(p, cast, site.at, site.dir, site.delay_s)
    } else {
        let mut g = EffectUnit::ground(p, cast, site.at, site.delay_s, p.range_s());
        g.motion = Arc::new(Fixed { dir: site.heading });
        g
    };
    u.light &= site.lit;
    u.label = format!("{} {}", p.skill_name, p.missile);
    p.effect_units(u, None)
}

fn world(q: [i64; 2], y: f32) -> [f32; 3] {
    [q[0] as f32 / 65536.0 * 2.0, y, q[1] as f32 / 65536.0 * 2.0]
}

fn cell_of(q: [i64; 2]) -> [i32; 2] {
    q.map(|c| c.div_euclid(65536) as i32)
}

fn aim_of(dir: [f32; 3]) -> [i32; 2] {
    [(dir[0] * 4096.0).round() as i32, (dir[2] * 4096.0).round() as i32]
}

fn unit_dir(v: [i32; 2]) -> Option<[f32; 3]> {
    let l = ((v[0] as f32).powi(2) + (v[1] as f32).powi(2)).sqrt();
    (l > 0.0).then(|| [v[0] as f32 / l, 0.0, v[1] as f32 / l])
}

fn host_seed(cell_x: i32) -> Seed {
    Seed { low: cell_x as u32, high: PATH_HIGH_SEED }
}

/// `RANDOM_RandomNumberSelector` / `UNIT_GetModuloFromSeed`: one seed step, modulo `n`.
fn sel(seed: &mut Seed, n: i32) -> i32 {
    (seed.roll() % n.max(1) as u32) as i32
}

/// A launch moved to the centre of its cell (the client positions are subtile-centre based, as the Fire Wall maker port).
fn snapped(launch: &Launch) -> (Launch, [i32; 2]) {
    let cell = world_cell(launch.anchor);
    (Launch { anchor: cell_centre_world(cell, launch.anchor[1]), ..*launch }, cell)
}

/// Q16 positions after 0 ..= `updates` updates of a straight flight from `start` toward the relative `aim` at stored velocity `velocity`.
fn flight_cells(start: [i32; 2], aim: [i32; 2], updates: usize, velocity: i32) -> Vec<[i64; 2]> {
    let step = dir_q12([0, 0], aim).map(|d| d as i64 * velocity as i64 / 256);
    let mut pos = start.map(|c| c as i64 * 65536 + 32768);
    let mut out = vec![pos];
    for _ in 0..updates {
        pos = [pos[0] + step[0], pos[1] + step[1]];
        out.push(pos);
    }
    out
}

/// `MISSILE_CltDoFn60_Hurricane` / `63_NehlithakOrbit`: every `every` remaining frames the path turns to the tangent about `pivot`.
fn orbit_path(spawn: [i32; 2], pivot: [i32; 2], aim: [i32; 2], stored: i32, range: i32, every: i32) -> Vec<[i64; 2]> {
    let mut pos = spawn.map(|c| c as i64 * 65536 + 32768);
    let mut dir = dir_q12([0, 0], aim);
    let mut out = vec![pos];
    for k in 0..range.max(0) {
        if (range - k) % every.max(1) == 0 {
            let cur = cell_of(pos);
            dir = dir_q12([0, 0], [cur[1] - pivot[1], pivot[0] - cur[0]]);
        }
        pos = [pos[0] + dir[0] as i64 * stored as i64 / 256, pos[1] + dir[1] as i64 * stored as i64 / 256];
        out.push(pos);
    }
    out
}

/// `MISSILE_SpawnRandomScatter`: a roll `r` in 0 .. 2 * radius lands in [-2 * radius, -radius) or [radius, 2 * radius), never in the centre.
fn scatter_offset(r: i32, radius: i32) -> i32 {
    if r >= radius {
        r
    } else {
        r - 2 * radius
    }
}

struct Run<'a> {
    layer: &'a Layer,
    plan: &'a GenericPlan,
    cast: &'a CastInput,
    launch: &'a Launch,
    data: &'a Data,
    own: Option<&'a MissilePlan>,
}

impl Run<'_> {
    fn n(&self, i: usize) -> i32 {
        self.layer.nums[i] as i32
    }

    fn kid(&self, i: usize) -> Option<&Kid> {
        self.data.kids.get(i).and_then(Option::as_ref)
    }

    fn at(&self, cell: [i32; 2]) -> [f32; 3] {
        cell_centre_world(cell, self.launch.anchor[1])
    }

    fn site(&self, at: [f32; 3], frame: i32) -> Site {
        Site { at, dir: self.launch.dir, heading: [0.0, 0.0, 1.0], delay_s: self.launch.delay_s + secs(frame), lit: true }
    }

    fn own_plan(&self) -> Result<&MissilePlan, String> {
        self.own.ok_or_else(|| format!("pCltDoFunc {} missile {}: no unit program planned", self.layer.func, self.layer.missile))
    }

    fn body(&self) -> Vec<EffectUnit> {
        match self.own {
            Some(p) if p.vel > 0 => own_units(p, self.cast, self.launch),
            Some(p) => kid_units(p, self.cast, self.site(self.launch.anchor, 0)),
            None => Vec::new(),
        }
    }

    fn emit(&self, kid: &Kid, site: Site) -> Result<Vec<EffectUnit>, String> {
        let (mut out, mut life, mut end) = (Vec::new(), 0.0, site.at);
        let handled_by_caller = if let Some(i) = kid.motion {
            let Bound::MissDo(h, l) = &self.layer.children[i] else { return Err(format!("sub-missile {}: handler slot is not a pCltDoFunc layer", kid.name)) };
            out = h.spawn(l, self.plan, self.cast, &Launch { index: 0, anchor: site.at, dir: site.dir, delay_s: site.delay_s })?;
            life = out.iter().map(|u| u.life_s).fold(0.0, f32::max);
            out.iter().any(|u| {
                u.missile_frames.is_some()
                    && u.missile.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(&kid.name))
                    && (!u.is_visible() || u.motion.speed_at(0.0) > 0.0 || self.plan.always_explodes(&kid.name))
            })
        } else if let Some(i) = kid.plan {
            let p = &self.layer.plans[i];
            out = kid_units(p, self.cast, site);
            life = p.range_s();
            if p.vel > 0 {
                end = [site.at[0] + site.dir[0] * p.speed_world_per_s * life, site.at[1], site.at[2] + site.dir[2] * p.speed_world_per_s * life];
            }
            !p.is_visible() || p.vel > 0 || p.always_explode || self.plan.always_explodes(&kid.name)
        } else {
            false
        };
        if !handled_by_caller && let Some(i) = kid.hit {
            let Bound::MissHit(h, l) = &self.layer.children[i] else { return Err(format!("sub-missile {}: hit slot is not a pCltHitFunc layer", kid.name)) };
            let hit = Hit { cast: self.cast, missile: &kid.name, pos: end, dir: site.dir, delay_s: self.cast.release.time.max(0.0) + site.delay_s + life };
            out.extend(h.spawn(l, self.plan, &hit)?);
        }
        Ok(out)
    }

    fn run(&self) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let func = self.layer.func;
        match &self.data.op {
            Op::Body { note } => Ok((self.body(), vec![format!("pCltDoFunc {func}: {note} (SOURCE)")])),
            Op::Follow => {
                let p = self.own_plan()?;
                let at = self.cast.origin;
                let notes = vec!["pCltDoFunc 43 MISSILE_CltDoFn43_FollowOwner: the unit sits on its owner every frame; the owner is the caster and stands still in the viewer (HYPOTHESIS)".into()];
                Ok((kid_units(p, self.cast, self.site(at, 0)), notes))
            }
            Op::Trail { pick, inherit, gate, mirror } => self.trail(*pick, *inherit, *gate, *mirror),
            Op::Burst => self.burst(),
            Op::Vines => self.vines(),
            Op::Mist => self.mist(),
            Op::Chest => self.chest(),
            Op::Fog => self.fog(),
            Op::Falling(f) => self.falling(f),
            Op::Eruption { spread, every } => self.eruption(*spread, *every),
            Op::Recycler => self.recycler(),
            Op::Timed => self.timed(),
            Op::Cross => self.cross(),
            Op::Orbit { every } => self.orbit(*every),
            Op::Spider { every, own_copies } => self.spider(*every, *own_copies),
        }
    }

    fn spider(&self, every: i32, own_copies: bool) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let own = self.own_plan()?;
        let (l, cell) = snapped(self.launch);
        let mut units = own_units(own, self.cast, &l);
        let range = own.range_frames as i32;
        let path = flight_cells(cell, aim_of(l.dir), range.max(0) as usize, firewall_velocity(own.vel));
        for f in (every..range).step_by(every as usize) {
            if units.len() >= MAX_SPIDER_SPAWNS {
                break;
            }
            let site = Site { at: world(path[f as usize], l.anchor[1]), dir: l.dir, heading: l.dir, delay_s: l.delay_s + secs(f), lit: true };
            if let Some(kid) = self.kid(0) {
                let emitted = self.emit(kid, site)?;
                let rem = MAX_SPIDER_SPAWNS.saturating_sub(units.len());
                units.extend(emitted.into_iter().take(rem));
            } else if own_copies && own.is_visible() {
                let delay_s = self.cast.release.time.max(0.0) + site.delay_s;
                let mut u = EffectUnit::ground(own, self.cast, site.at, delay_s, secs((2 * every).min(range - f)));
                u.motion = Arc::new(Fixed { dir: l.dir });
                let rem = MAX_SPIDER_SPAWNS.saturating_sub(units.len());
                units.extend(own.effect_units(u, None).into_iter().take(rem));
            }
        }
        let notes = vec![format!("pCltDoFunc 15 MISSILE_CltDoFn15_FingerMageSpider: straight flight with CltSubMissile1 every max(CltParam1, 1) = {every} frames, a self-named one as a short standing copy (HYPOTHESIS); CltParam2..5 and the nudge toward a live target are not carried: {NO_LIVE}")];
        Ok((units, notes))
    }

    fn trail(&self, pick: Pick, inherit: bool, gate: i32, mirror: bool) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let own = self.own_plan()?;
        let (l, cell) = snapped(self.launch);
        let mut units = own_units(own, self.cast, &l);
        let range = own.range_frames as usize;
        let path = flight_cells(cell, aim_of(l.dir), range, firewall_velocity(own.vel));
        let mut seed = host_seed(cell[0]);
        let light_param = self.n(N_P1);
        for (k, q) in cell_children(&path, range) {
            if k < gate {
                continue;
            }
            let (index, lit) = match pick {
                Pick::First => (0, true),
                Pick::Variant => (0, sel(&mut seed, 4) == 0),
                Pick::Fire => {
                    let index = match (self.kid(1).is_some(), self.kid(2).is_some()) {
                        (true, true) => [1, 2, 0][sel(&mut seed, 3) as usize],
                        (true, false) => if sel(&mut seed, 2) == 0 { 1 } else { 0 },
                        _ => 0,
                    };
                    (index, light_param != 0 && sel(&mut seed, light_param) == 0)
                }
            };
            let Some(kid) = self.kid(index) else { continue };
            if mirror && kid.vel > 0 {
                for dir in [[-l.dir[2], 0.0, l.dir[0]], [l.dir[2], 0.0, -l.dir[0]]] {
                    let site = Site { at: world(q, l.anchor[1]), dir, heading: dir, delay_s: l.delay_s + secs(k + 1), lit };
                    units.extend(self.emit(kid, site)?);
                }
            } else {
                let site = Site { at: world(q, l.anchor[1]), dir: l.dir, heading: if inherit { l.dir } else { [0.0, 0.0, 1.0] }, delay_s: l.delay_s + secs(k + 1), lit };
                units.extend(self.emit(kid, site)?);
            }
        }
        let mut notes = vec![format!(
            "pCltDoFunc {} trail: one CltSubMissile per cell change of the straight flight (path cell-change flag, SOURCE; maker path port firewall), at the pre-move subtile position, created the update after; {SEED_NOTE}; {NO_LIVE}",
            self.layer.func
        )];
        match pick {
            Pick::Variant => notes.push("variant roll % 4 != 0 sets flag 0x4000 = no light map (SOURCE); the roll order is HOST POLICY".into()),
            Pick::Fire => notes.push("child pick roll % 3 -> CltSubMissile2 / 3 / 1 (% 2 with two sub-missiles), light only when CltParam1 != 0 and roll % CltParam1 == 0 (flag 0x4000, SOURCE); the child total-frames override (CltSubMissile1 Range) is not carried through the child's own handler".into()),
            Pick::First => {}
        }
        if inherit {
            notes.push(format!("children inherit the heading and start at frame >= InitSteps {gate} (SOURCE)"));
        }
        if mirror {
            notes.push("pCltDoFunc 46 MISSILE_CltDoFn46_LightningTrailingJavelin: moving sub-missiles mirror perpendicular to launch dir (TargetX/TargetY delta not carried, HYPOTHESIS)".into());
        }
        Ok((units, notes))
    }

    fn burst(&self) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let cell = world_cell(self.launch.anchor);
        let mut units = self.body();
        for kid in self.data.kids.iter().flatten() {
            units.extend(self.emit(kid, self.site(self.at(cell), 0))?);
        }
        let notes = vec!["pCltDoFunc 69 stationary burst (corpse-explosion style): own unit and any CltSubMissile1..3 (or SubMissile1..3 fallback) at anchor for Range frames (HYPOTHESIS)".into()];
        Ok((units, notes))
    }

    fn vines(&self) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let own = self.own_plan()?;
        let (l, cell) = snapped(self.launch);
        let mut units = own_units(own, self.cast, &l);
        let range = own.range_frames as usize;
        let path = flight_cells(cell, aim_of(l.dir), range, firewall_velocity(own.vel));
        let every = self.n(N_P1).max(1) as usize;
        let kid = self.kid(0).ok_or("pCltDoFunc 49: no sub-missile planned")?;
        for f in (0..range).step_by(every) {
            let site = Site { at: world(path[f], l.anchor[1]), dir: l.dir, heading: l.dir, delay_s: l.delay_s + secs(f as i32), lit: true };
            units.extend(self.emit(kid, site)?);
        }
        let notes = vec![format!("pCltDoFunc 49 MISSILE_CltDoFn49_Vines: CltSubMissile1 every max(CltParam1, 1) = {every} frames at the unit, same direction (MISSILE_CreateDirectionalSub, SOURCE); {FRAME_NOTE}")];
        Ok((units, notes))
    }

    fn mist(&self) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let own = self.own_plan()?;
        let (l, cell) = snapped(self.launch);
        let mut units = own_units(own, self.cast, &l);
        let range = own.range_frames as usize;
        let path = flight_cells(cell, aim_of(l.dir), range, firewall_velocity(own.vel));
        let (spread, base) = (self.n(N_P1).max(0), self.n(N_P2).max(0));
        let every = self.n(N_P3).max(1) as usize;
        let kid = self.kid(0).ok_or("pCltDoFunc 25: no sub-missile planned")?;
        let mut seed = host_seed(cell[0]);
        for f in (0..range).step_by(every) {
            let (rx, ry) = (sel(&mut seed, 2 * spread + 1), sel(&mut seed, 2 * spread + 1));
            let (ox, oy) = (sel(&mut seed, 2 * base + 1) - base, sel(&mut seed, 2 * base + 1) - base);
            let here = cell_of(path[f]);
            let dir = unit_dir([rx - spread, ry - spread]).unwrap_or(l.dir);
            let site = Site { at: self.at([here[0] + ox, here[1] + oy]), dir, heading: dir, delay_s: l.delay_s + secs(f as i32), lit: true };
            units.extend(self.emit(kid, site)?);
        }
        let notes = vec![format!("pCltDoFunc 25 MISSILE_CltDoFn25_Mist: every max(CltParam3, 1) = {every} frames CltSubMissile1 at the unit +-CltParam2 {base}, aimed by a +-CltParam1 {spread} roll (SOURCE); {FRAME_NOTE}; {SEED_NOTE}")];
        Ok((units, notes))
    }

    fn chest(&self) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let (start, every, radius) = (self.n(N_P1), self.n(N_P2).max(1), self.n(N_P3).max(0));
        let cell = world_cell(self.launch.anchor);
        let kid = self.kid(0).ok_or("pCltDoFunc 30: no sub-missile planned")?;
        let mut seed = host_seed(cell[0]);
        let mut units = self.body();
        for f in (start.max(0)..self.n(N_RANGE)).filter(|f| f % every == 0) {
            let (ox, oy) = (sel(&mut seed, 2 * radius + 1) - radius, sel(&mut seed, 2 * radius + 1) - radius);
            let dir = unit_dir([ox, oy]).unwrap_or([0.0, 0.0, 1.0]);
            units.extend(self.emit(kid, Site { dir, heading: dir, ..self.site(self.at(cell), f) })?);
        }
        let notes = vec![format!("pCltDoFunc 30 MISSILE_CltDoFn30_TowerChestSpawner: from frame CltParam1 {start} on, every max(CltParam2, 1) = {every} frames CltSubMissile1 at the unit aimed at a +-CltParam3 {radius} offset (SOURCE); {FRAME_NOTE}; {SEED_NOTE}")];
        Ok((units, notes))
    }

    fn fog(&self) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let (interval, count, radius) = (self.n(N_P1).max(1), self.n(N_P2), self.n(N_P3).max(0));
        let cell = world_cell(self.launch.anchor);
        let kid = self.kid(0).ok_or("pCltDoFunc 45: no sub-missile planned")?;
        let mut seed = host_seed(cell[0]);
        let mut units = self.body();
        for f in 0..self.n(N_RANGE) {
            if sel(&mut seed, interval) != 0 {
                continue;
            }
            for _ in 0..count.max(0) {
                let (rx, ry) = (sel(&mut seed, 2 * radius), sel(&mut seed, 2 * radius));
                let at = self.at([cell[0] + scatter_offset(rx, radius), cell[1] + scatter_offset(ry, radius)]);
                units.extend(self.emit(kid, self.site(at, f))?);
            }
        }
        let notes = vec![format!("pCltDoFunc 45 MISSILE_CltDoFn45_DistractionFog: MISSILE_SpawnRandomScatter: roll % CltParam1 {interval} == 0 spawns CltParam2 {count} copies of CltSubMissile1 within CltParam3 {radius}, never in the centre (SOURCE); {FRAME_NOTE}; {SEED_NOTE}")];
        Ok((units, notes))
    }

    fn falling(&self, f: &Falling) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let cell = world_cell(self.launch.anchor);
        let field = Field { radius: f.radius, interval: f.interval as u32, ticks: self.n(N_RANGE) as u32, ids: f.ids, landing_ticks: 0, centre: cell, seed: FIXTURE_SEED };
        let mut units = self.body();
        let a = self.launch.anchor;
        for child in fall_children(&field) {
            let kid = self.kid((child.id - f.ids.0) as usize).ok_or_else(|| format!("child id {} has no sub-missile", child.id))?;
            let at = [a[0] + child.dx as f32 * 2.0, a[1], a[2] + child.dy as f32 * 2.0];
            units.extend(self.emit(kid, self.site(at, child.tick as i32))?);
        }
        let notes = vec![format!(
            "pCltDoFunc {} falling trail (MISSILE_CreatePeriodicTrail + MISSILE_SetupFallingZPos, SOURCE; selector port blizzard): ids {}..{}, radius {}, interval {}; each child lives its landing frames and fires its pCltHitFunc at the end; initial seed = the Blizzard emulation fixture (HOST POLICY), reseed (anchor cell x + tick, 666)",
            self.layer.func, f.ids.0, f.ids.1, f.radius, f.interval
        )];
        Ok((units, notes))
    }

    fn eruption(&self, spread: i32, every: i32) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let target = world_cell(self.launch.anchor);
        let cracks = eruption_cracks(target, self.n(N_RANGE), spread, every, &|c| cell_free(c, CELL_TEST));
        let mut units = self.body();
        for (k, c) in &cracks {
            for kid in self.data.kids.iter().flatten() {
                units.extend(self.emit(kid, self.site(self.at(*c), *k))?);
            }
        }
        let notes = vec![format!("pCltDoFunc 48 MISSILE_CltDoFn48_EruptionCenter: every frame with remaining % calc2 {every} == 0 a crack and a smoke at a calc1 {spread} seeded cell that passes the 0x45 test; {} cell(s) (SOURCE; roll port druid, remaining counted down there)", cracks.len())];
        Ok((units, notes))
    }

    fn recycler(&self) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let (first, second, count, spread) = (self.n(N_P1), self.n(N_P2), self.n(N_P3), self.n(N_P4).max(0));
        let cell = world_cell(self.launch.anchor);
        let mut seed = host_seed(cell[0]);
        let mut units = self.body();
        if let Some(kid) = self.kid(0).filter(|_| (0..self.n(N_RANGE)).contains(&first)) {
            units.extend(self.emit(kid, self.site(self.at(cell), first))?);
            for _ in 0..count.max(0) {
                let (ox, oy) = (sel(&mut seed, 2 * spread + 1) - spread, sel(&mut seed, 2 * spread + 1) - spread);
                units.extend(self.emit(kid, self.site(self.at([cell[0] + ox, cell[1] + oy]), first))?);
            }
        }
        if let Some(kid) = self.kid(1).filter(|_| (0..self.n(N_RANGE)).contains(&second)) {
            units.extend(self.emit(kid, self.site(self.at(cell), second))?);
        }
        let notes = vec![format!("pCltDoFunc 51 MISSILE_CltDoFn51_RecyclerDelay: CltSubMissile1 at frame CltParam1 {first} with {count} copies within +-CltParam4 {spread}, CltSubMissile2 at CltParam2 {second}; the owner NODRAW flag is not a particle effect (SOURCE); {FRAME_NOTE}; {SEED_NOTE}")];
        Ok((units, notes))
    }

    fn timed(&self) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let cell = world_cell(self.launch.anchor);
        let mut units = self.body();
        for (i, kid) in self.data.kids.iter().enumerate() {
            let frame = self.n(N_P1 + i);
            if let Some(kid) = kid.as_ref().filter(|_| (0..self.n(N_RANGE)).contains(&frame)) {
                units.extend(self.emit(kid, self.site(self.at(cell), frame))?);
            }
        }
        let notes = vec![format!("pCltDoFunc 67 timed casts: CltSubMissile1 / 2 / 3 at the unit when the frame equals CltParam1 / 2 / 3 (CastAttack at the unit position, SOURCE); {FRAME_NOTE}")];
        Ok((units, notes))
    }

    fn cross(&self) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        const X: [i32; 4] = [-1, 0, 1, 0];
        const Y: [i32; 4] = [0, -1, 0, 1];
        let frame = self.n(N_P1);
        let owner = world_cell(self.cast.origin);
        let kid = self.kid(0).ok_or("pCltDoFunc 28: no sub-missile planned")?;
        let mut units = self.body();
        if (0..self.n(N_RANGE)).contains(&frame) {
            for k in 0..4 {
                units.extend(self.emit(kid, self.site(self.at([owner[0] + X[k], owner[1] + Y[k]]), frame))?);
            }
        }
        let notes = vec![format!("pCltDoFunc 28 MISSILE_CltDoFn28_MephistoDoNotDraw: at frame CltParam1 {frame} four CltSubMissile1 around the owner (the caster) (SOURCE); {FRAME_NOTE}")];
        Ok((units, notes))
    }

    fn orbit(&self, every: i32) -> Result<(Vec<EffectUnit>, Vec<String>), String> {
        let own = self.own_plan()?;
        let pivot = world_cell(self.cast.origin);
        let q = orbit_path(world_cell(self.launch.anchor), pivot, aim_of(self.launch.dir), firewall_velocity(own.vel), own.range_frames as i32, every);
        let base = q[0];
        let points = q.iter().map(|c| [(c[0] - base[0]) as f32 / 65536.0 * 2.0, 0.0, (c[1] - base[1]) as f32 / 65536.0 * 2.0]).collect();
        let motion = Sampled { points };
        let mut u = EffectUnit::missile(own, self.cast, self.launch.anchor, motion.path(0.0).1, self.launch.delay_s);
        u.motion = Arc::new(motion);
        let notes = vec![format!(
            "pCltDoFunc {} orbit (MISSILE_CltDoFn{:02}, SOURCE): every {every} remaining frame(s) the path turns to the tangent about the pivot; pivot = the owner cell (the caster, HYPOTHESIS: the creating skill stores the owner position in TargetX/TargetY), a unit created on its pivot stands still (zero delta, SOURCE); sampled at 25 Hz as the Hurricane port",
            self.layer.func, self.layer.func
        )];
        Ok((own.effect_units(u, None), notes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::cast::{Release, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
    use crate::map_particles::castapi::druid::orbit;
    use crate::map_particles::castapi::firewall::maker;
    use crate::map_particles::generic::{audit, coverage, create, missdo, missile_layers, FuncKind, Tables};
    use serde_json::json;
    use std::collections::BTreeMap;

    const SIBLING: [u32; 11] = [1, 19, 5, 8, 20, 50, 6, 9, 4, 11, 52];
    const CENSUS: &[u32] = &[
        2, 3, 7, 10, 13, 15, 16, 17, 18, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 51, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64,
        65, 66, 67, 68, 69, 70, 71, 73, 74, 75, 76, 77,
    ];

    const SKILLS: &str = "skill\t*Id\tsrvmissile\tcalc1\tcalc2\tParam1\tParam2\n\
        testskill\t900\tbasemiss\tpar1\tpar2\t7\t4\n";
    const HEADER: &str = "Missile\t*ID\tpCltDoFunc\tpCltHitFunc\tVel\tRange\tInitSteps\tCltParam1\tCltParam2\tCltParam3\tCltParam4\tCltSubMissile1\tCltSubMissile2\tCltSubMissile3\n";

    fn fixture(rows: &[&str], extra_entities: &[(&str, usize, f64)]) -> BTreeMap<String, Vec<u8>> {
        let missiles = format!("{HEADER}{}\n", rows.join("\n"));
        let mut map = serde_json::Map::new();
        let mut files = BTreeMap::new();
        for line in rows {
            let name = line.split('\t').next().unwrap().to_ascii_lowercase();
            let programs = extra_entities.iter().find(|(n, _, _)| *n == name).map_or(1, |e| e.1);
            let scale = extra_entities.iter().find(|(n, _, _)| *n == name).map_or(1.0, |e| e.2);
            let entities: Vec<_> = (0..programs)
                .map(|i| {
                    let mut comps = vec![json!({"type": "VfxDefinitionComponent", "filename": format!("data/hd/vfx/{name}_{i}.particles")})];
                    if scale != 1.0 && i == 1 {
                        comps.push(json!({"type": "TransformDefinitionComponent", "scale": {"x": scale, "y": scale, "z": scale}}));
                    }
                    json!({"name": format!("e{i}"), "components": comps})
                })
                .collect();
            map.insert(name.clone(), json!(format!("ent_{name}")));
            files.insert(format!("data/hd/missiles/ent_{name}.json"), json!({"entities": entities}).to_string().into_bytes());
        }
        files.insert(SKILLS_TXT.to_string(), SKILLS.as_bytes().to_vec());
        files.insert(MISSILES_TXT.to_string(), missiles.into_bytes());
        files.insert(MISSILES_JSON.to_string(), serde_json::Value::Object(map).to_string().into_bytes());
        files
    }

    fn cast() -> CastInput {
        CastInput {
            origin: [101.0, 0.0, 101.0],
            target: [141.0, 0.0, 101.0],
            facing: [1.0, 0.0, 0.0],
            release: Release { time: 0.2, bone: String::new(), offset: [0.0; 3] },
            release_rel: None,
            clip: String::new(),
            clip_s: 1.0,
            caster: None,
            grid: None,
        }
    }

    /// Plan and spawn the row `name` through its tail handler, with the table flight as the surrounding plan.
    fn run(rows: &[&str], extra: &[(&str, usize, f64)], name: &str) -> Result<(Layer, Vec<EffectUnit>), String> {
        run_at(rows, extra, name, [101.0, 0.0, 101.0])
    }

    fn run_at(rows: &[&str], extra: &[(&str, usize, f64)], name: &str, anchor: [f32; 3]) -> Result<(Layer, Vec<EffectUnit>), String> {
        let files = fixture(rows, extra);
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let tables = Tables::read(&read)?;
        let cx = Ctx { read: &read, tables: &tables, skill: tables.skill(900)?, id: 900, name: "testskill", lvl: 1 };
        let row = tables.missile(name)?;
        let func = int(row, "pCltDoFunc").unwrap() as u32;
        let layer = TAIL.plan(&cx, func, row)?;
        let base = create::table_plan(&read, 900, 1)?;
        let gp = GenericPlan { skill: 900, name: "testskill".into(), lvl: 1, base, create: &create::TABLE_CREATE, layers: Vec::new(), strikes: Default::default() };
        let launch = Launch { index: 0, anchor, dir: [1.0, 0.0, 0.0], delay_s: 0.0 };
        let units = TAIL.spawn(&layer, &gp, &cast(), &launch)?;
        Ok((layer, units))
    }

    const BASE: &str = "basemiss\t1\t\t\t24\t10\t\t\t\t\t\t\t\t";

    #[test]
    fn ids_refused_and_siblings_are_pairwise_disjoint() {
        let refused: Vec<u32> = REFUSED.iter().map(|(id, _)| *id).collect();
        for id in IDS {
            assert!(!refused.contains(id) && !SIBLING.contains(id), "{id}");
        }
        assert!(refused.iter().all(|id| !SIBLING.contains(id)));
        assert!(REFUSED.iter().all(|(_, reason)| reason.len() > 20));
        let mut seen = IDS.to_vec();
        seen.extend(&refused);
        seen.sort_unstable();
        assert_eq!(seen, CENSUS, "every installed pCltDoFunc outside the sibling family is handled or refused once");
    }

    #[test]
    fn the_registry_audit_and_coverage_see_every_id() {
        assert_eq!(audit(), Vec::<String>::new());
        let (ids, refused) = coverage(FuncKind::MissDo);
        for id in IDS {
            assert!(ids.contains(id), "{id}");
        }
        assert!(refused.iter().any(|(id, _)| *id == 17));
        assert!(missdo::register().iter().all(|h| h.ids().iter().all(|id| !IDS.contains(id))));
    }

    #[test]
    fn a_refused_function_reports_its_reason() {
        let rows = [BASE, "curse\t2\t17\t\t6\t10\t\t\t\t\t\t\t\t"];
        let files = fixture(&rows, &[]);
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let tables = Tables::read(&read).unwrap();
        let cx = Ctx { read: &read, tables: &tables, skill: tables.skill(900).unwrap(), id: 900, name: "testskill", lvl: 1 };
        let e = missile_layers(&cx, "curse").unwrap_err();
        assert!(e.starts_with("missile curse: pCltDoFunc 17 refused: MISSILE_CltDoFn17"), "{e}");
        assert!(TAIL.plan(&cx, 17, tables.missile("curse").unwrap()).is_err());
    }

    #[test]
    fn a_straight_flight_has_the_maker_cell_changes() {
        for aim in [[4096, 0], [0, 4096], [3000, 2900], [-2900, 3000], [1, -4096]] {
            let velocity = firewall_velocity(24);
            let path = flight_cells([10, 20], aim, 40, velocity);
            let ours: Vec<(i32, [i64; 2])> = cell_children(&path, 40);
            let theirs: Vec<(i32, [i64; 2])> = maker([10, 20], [10 + aim[0], 20 + aim[1]], 40, velocity).iter().map(|c| (c.step, c.precise_q16)).collect();
            assert_eq!(ours, theirs, "{aim:?}");
        }
    }

    #[test]
    fn the_orbit_turns_as_the_hurricane_port() {
        let (spawn, pivot, aim) = ([130, 128], [128, 128], [0, 7]);
        let stored = firewall_velocity(18);
        assert_eq!(orbit_path(spawn, pivot, aim, stored, 20, 2), orbit(spawn, pivot, aim, stored, 20));
        assert_eq!(orbit_path(spawn, pivot, aim, stored, 20, 1).len(), 21);
    }

    #[test]
    fn the_scatter_offset_leaves_the_centre_empty() {
        let radius = 4;
        let offsets: Vec<i32> = (0..2 * radius).map(|r| scatter_offset(r, radius)).collect();
        assert!(offsets.iter().all(|o| o.abs() >= radius));
        assert_eq!(offsets, [-8, -7, -6, -5, 4, 5, 6, 7]);
    }

    #[test]
    fn rows_without_a_program_are_the_only_optional_ones() {
        assert!(no_vfx("data/hd/missiles/missiles.json has no entry for erruption center"));
        assert!(no_vfx("data/hd/missiles/x.json: no program"));
        assert!(!no_vfx("data/hd/missiles/x.json: 2 programs, selection UNRESOLVED"));
    }

    #[test]
    fn a_trail_missile_drops_one_child_per_cell_change() {
        let jav = "jav\t2\t3\t\t24\t12\t\t\t\t\t\tpuff\t\t";
        let puff = "puff\t3\t\t\t\t6\t\t\t\t\t\t\t\t";
        let (layer, units) = run(&[BASE, jav, puff], &[], "jav").unwrap();
        assert_eq!(layer.plans.len(), 2);
        let kids = units.iter().filter(|u| u.label.ends_with("puff")).count();
        let expected = maker([50, 50], [51, 50], 12, firewall_velocity(24)).len();
        assert_eq!(kids, expected);
        assert!(expected > 5);
        assert!(units[0].policies.iter().any(|p| p.contains("pCltDoFunc 3 trail")));
    }

    #[test]
    fn children_keep_every_program_and_the_uniform_scale() {
        let jav = "jav\t2\t3\t\t24\t12\t\t\t\t\t\tpuff\t\t";
        let puff = "puff\t3\t\t\t\t6\t\t\t\t\t\t\t\t";
        let (_, one) = run(&[BASE, jav, puff], &[], "jav").unwrap();
        let (_, two) = run(&[BASE, jav, puff], &[("puff", 2, 2.5)], "jav").unwrap();
        let puffs = |v: &[EffectUnit]| v.iter().filter(|u| u.label.ends_with("puff")).count();
        assert_eq!(puffs(&two), 2 * puffs(&one));
        assert!(two.iter().filter(|u| u.label.ends_with("puff")).any(|u| (u.motion.scale_at(0.0) - 2.5).abs() < 1e-6));
    }

    #[test]
    fn a_bone_spear_waits_for_its_init_steps() {
        let spear = |init: &str| format!("spear\t2\t18\t\t24\t40\t{init}\t3\t\t\t\ttrail\t\t");
        let trail = "trail\t3\t\t\t\t6\t\t\t\t\t\t\t\t";
        let count = |init: &str| run(&[BASE, &spear(init), trail], &[], "spear").unwrap().1.iter().filter(|u| u.label.ends_with("trail")).count();
        assert!(count("0") > count("10"));
        assert_eq!(count("0") - count("10"), cell_children(&flight_cells([50, 50], [4096, 0], 40, firewall_velocity(24)), 40).iter().filter(|(k, _)| *k < 10).count());
    }

    #[test]
    fn a_blizzard_centre_places_the_selector_children() {
        let centre = "centre\t2\t13\t\t\t100\t\t\t\t\t\tfall1\tfall4\t";
        let falls = ["fall1\t10\t\t\t\t30\t\t120\t5\t\t\t\t\t", "fall2\t11\t\t\t\t30\t\t120\t5\t\t\t\t\t", "fall3\t12\t\t\t\t30\t\t120\t5\t\t\t\t\t", "fall4\t13\t\t\t\t30\t\t120\t5\t\t\t\t\t"];
        let rows: Vec<&str> = [BASE, centre].into_iter().chain(falls).collect();
        let (layer, units) = run(&rows, &[], "centre").unwrap();
        let field = Field { radius: 7, interval: 4, ticks: 100, ids: (10, 13), landing_ticks: 0, centre: [50, 50], seed: FIXTURE_SEED };
        let drops: Vec<&EffectUnit> = units.iter().filter(|u| u.label.contains("fall")).collect();
        assert_eq!(drops.len(), fall_children(&field).len());
        assert_eq!(layer.plans.len(), 5);
        assert!(layer.plans.iter().skip(1).all(|p| p.range_frames == 24.0), "120 / 5 landing frames");
        assert!(drops.iter().all(|u| (u.life_s - 24.0 / 25.0).abs() < 1e-6));
        assert!(units[0].policies.iter().any(|p| p.contains("falling trail")));
    }

    #[test]
    fn an_eruption_centre_places_crack_and_smoke() {
        let centre = "erupt\t2\t48\t\t\t80\t\t\t\t\t\tcrack\tsmoke\t";
        let rows = [BASE, centre, "crack\t10\t\t\t\t30\t\t\t\t\t\t\t\t", "smoke\t11\t\t\t\t30\t\t\t\t\t\t\t\t"];
        let (_, units) = run(&rows, &[], "erupt").unwrap();
        let cracks = eruption_cracks([50, 50], 80, 7, 4, &|c| cell_free(c, CELL_TEST));
        assert_eq!(units.len(), 1 + 2 * cracks.len(), "the centre unit, then a crack and a smoke per cell");
        assert!(!cracks.is_empty());
    }

    #[test]
    fn an_orbiting_missile_samples_its_path() {
        let swoosh = "swoosh\t2\t60\t\t20\t22\t\t\t\t\t\t\t\t";
        let (_, units) = run_at(&[BASE, swoosh], &[], "swoosh", [111.0, 0.0, 101.0]).unwrap();
        assert_eq!(units.len(), 1);
        assert!(units[0].motion.speed_at(0.0) > 0.0);
        assert!(units[0].policies[0].contains("orbit"));
    }

    #[test]
    fn a_function_without_its_sub_missile_is_an_error() {
        let vines = "vines\t2\t49\t\t7\t20\t\t9\t\t\t\t\t\t";
        let e = run(&[BASE, vines], &[], "vines").err().unwrap();
        assert!(e.contains("no CltSubMissile1"), "{e}");
    }

    #[test]
    fn mutually_referencing_trail_rows_are_a_clean_cycle_error() {
        let rows = [BASE, "loopa\t2\t3\t\t\t10\t\t\t\t\t\tloopb\t\t", "loopb\t3\t3\t\t\t10\t\t\t\t\t\tloopa\t\t"];
        let e = run(&rows, &[], "loopa").err().unwrap();
        assert!(e.contains("cycle"), "{e}");
        let files = fixture(&rows, &[]);
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let tables = Tables::read(&read).unwrap();
        let cx = Ctx { read: &read, tables: &tables, skill: tables.skill(900).unwrap(), id: 900, name: "testskill", lvl: 1 };
        assert!(missile_layers(&cx, "loopb").unwrap_err().contains("cycle"));
        assert!(missile_layers(&cx, "loopa").is_err(), "the guard is released, so planning again fails the same way");
    }

    #[test]
    fn the_range_may_be_a_skill_formula() {
        let maker_row = "cloud\t2\t67\t\t\tpar1+2\t\t1\t\t\t\tpuff\t\t";
        let (layer, units) = run(&[BASE, maker_row, "puff\t3\t\t\t\t6\t\t\t\t\t\t\t\t"], &[], "cloud").unwrap();
        assert_eq!(layer.nums[N_RANGE], 9);
        assert_eq!(units.iter().filter(|u| u.label.ends_with("puff")).count(), 1);
    }

    #[test]
    fn unit_helpers_follow_the_client_rules() {
        assert_eq!(landing_frames(&BTreeMap::from([("CltParam1".to_string(), "120".to_string()), ("CltParam2".to_string(), "5".to_string())])), 24);
        assert_eq!(landing_frames(&BTreeMap::new()), 1);
        assert_eq!(unit_dir([0, 0]), None);
        assert_eq!(unit_dir([3, 4]).map(|d| (d[0] * 5.0).round() as i32), Some(3));
    }

    #[test]
    fn trailing_javelin_46_mirrors_moving_sub_missiles_and_supports_carrier() {
        let lead = "lead\t2\t46\t\t24\t12\t\t\t\t\t\tspark\t\t";
        let spark = "spark\t3\t\t\t10\t8\t\t\t\t\t\t\t\t";
        let expected = maker([50, 50], [51, 50], 12, firewall_velocity(24)).len();
        let (_, units) = run(&[BASE, lead, spark], &[], "lead").unwrap();
        let sparks: Vec<&EffectUnit> = units.iter().filter(|u| u.label.ends_with("spark")).collect();
        assert_eq!(sparks.len(), 2 * expected);
        assert!(units[0].policies.iter().any(|p| p.contains("pCltDoFunc 46")));
        for pair in sparks.chunks(2) {
            let (a, b) = (pair[0].motion.path(0.2).1, pair[1].motion.path(0.2).1);
            assert!((a[2] - 1.0).abs() < 1e-5 && (b[2] + 1.0).abs() < 1e-5, "{a:?} {b:?}");
        }
        let puff = "puff\t3\t\t\t\t6\t\t\t\t\t\t\t\t";
        let lead_puff = "lead\t2\t46\t\t24\t12\t\t\t\t\t\tpuff\t\t";
        let (_, puff_units) = run(&[BASE, lead_puff, puff], &[], "lead").unwrap();
        assert_eq!(puff_units.iter().filter(|u| u.label.ends_with("puff")).count(), expected);
        let (_, carrier_units) = run(&[BASE, lead, spark], &[("lead", 0, 1.0)], "lead").unwrap();
        assert_eq!(carrier_units.len(), 1 + 2 * expected);
        assert!(!carrier_units[0].is_visible() && carrier_units[0].missile.as_deref() == Some("lead"));
        assert!(carrier_units[1..].iter().all(|u| u.is_visible() && !u.program.is_empty()));
    }

    #[test]
    fn stationary_burst_69_emits_own_or_children_and_refuses_orphan_empty() {
        let burst = "burst\t2\t69\t\t\t15\t\t\t\t\t\t\t\t";
        let (_, units) = run(&[BASE, burst], &[], "burst").unwrap();
        assert_eq!(units.len(), 1);
        assert!((units[0].life_s - 15.0 / 25.0).abs() < 1e-6);
        assert!(units[0].policies.iter().any(|p| p.contains("pCltDoFunc 69")));
        let carrier = "carrier\t2\t69\t\t\t15\t\t\t\t\t\tguts\t\t";
        let guts = "guts\t3\t\t\t\t10\t\t\t\t\t\t\t\t";
        let (_, carrier_units) = run(&[BASE, carrier, guts], &[("carrier", 0, 1.0)], "carrier").unwrap();
        assert_eq!(carrier_units.len(), 2);
        assert!(!carrier_units[0].is_visible() && carrier_units[0].missile.as_deref() == Some("carrier"));
        assert!(carrier_units[1].is_visible() && carrier_units[1].label.ends_with("guts"));
        let err = run(&[BASE, burst], &[("burst", 0, 1.0)], "burst").err().expect("expected orphan empty burst to fail");
        assert!(err.contains(": no program"), "{err}");
    }

    #[test]
    fn stationary_burst_69_falls_back_to_sub_missiles_only_when_clt_sub_missiles_empty() {
        let skills = "skill\t*Id\tsrvmissile\n\
            srv_burst\t953\tburst_srv\n\
            clt_burst\t954\tburst_clt\n\
            clt2_burst\t955\tburst_clt2\n\
            empty_burst\t956\tburst_empty\n";
        let missiles = "Missile\t*ID\tCelFile\tpCltDoFunc\tVel\tRange\tCltSubMissile1\tCltSubMissile2\tCltSubMissile3\tSubMissile1\tSubMissile2\tSubMissile3\n\
            burst_srv\t1\tnull\t69\t0\t12\t\t\t\tsrv_a\t\tsrv_c\n\
            burst_clt\t2\tnull\t69\t0\t12\tclt_a\t\t\tsrv_a\tsrv_b\tsrv_c\n\
            burst_clt2\t3\tnull\t69\t0\t12\t\tclt_b\t\tsrv_a\tsrv_b\tsrv_c\n\
            burst_empty\t4\tnull\t69\t0\t12\t\t\t\t\t\t\n\
            srv_a\t5\t\t\t0\t8\t\t\t\t\t\t\n\
            srv_b\t6\t\t\t0\t8\t\t\t\t\t\t\n\
            srv_c\t7\t\t\t0\t8\t\t\t\t\t\t\n\
            clt_a\t8\t\t\t0\t8\t\t\t\t\t\t\n\
            clt_b\t9\t\t\t0\t8\t\t\t\t\t\t\n";
        let vfx = |fx: &str| json!({"entities": [{"name": "e0", "components": [{"type": "VfxDefinitionComponent", "filename": fx}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({
                    "burst_srv": "null",
                    "burst_clt": "null",
                    "burst_clt2": "null",
                    "burst_empty": "null",
                    "srv_a": "ent_srv_a",
                    "srv_b": "ent_srv_b",
                    "srv_c": "ent_srv_c",
                    "clt_a": "ent_clt_a",
                    "clt_b": "ent_clt_b"
                })
                .to_string()
                .into_bytes(),
            ),
            ("data/hd/missiles/ent_srv_a.json".to_string(), vfx("data/hd/vfx/srv_a.particles")),
            ("data/hd/missiles/ent_srv_b.json".to_string(), vfx("data/hd/vfx/srv_b.particles")),
            ("data/hd/missiles/ent_srv_c.json".to_string(), vfx("data/hd/vfx/srv_c.particles")),
            ("data/hd/missiles/ent_clt_a.json".to_string(), vfx("data/hd/vfx/clt_a.particles")),
            ("data/hd/missiles/ent_clt_b.json".to_string(), vfx("data/hd/vfx/clt_b.particles")),
            ("data/hd/missiles/null.json".to_string(), empty),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: missing"));

        let srv_units = super::super::plan(&read, 953, 1).unwrap().spawn(&cast()).unwrap();
        let srv_progs: Vec<&str> = srv_units.iter().map(|u| u.program.as_str()).collect();
        assert_eq!(srv_progs, ["data/hd/vfx/srv_a.particles", "data/hd/vfx/srv_c.particles"]);

        let clt_units = super::super::plan(&read, 954, 1).unwrap().spawn(&cast()).unwrap();
        let clt_progs: Vec<&str> = clt_units.iter().map(|u| u.program.as_str()).collect();
        assert_eq!(clt_progs, ["data/hd/vfx/clt_a.particles"]);

        let clt2_units = super::super::plan(&read, 955, 1).unwrap().spawn(&cast()).unwrap();
        let clt2_progs: Vec<&str> = clt2_units.iter().map(|u| u.program.as_str()).collect();
        assert_eq!(clt2_progs, ["data/hd/vfx/clt_b.particles"]);

        let err = super::super::plan(&read, 956, 1).err().expect("empty CltSubMissile and SubMissile carrier must fail");
        assert!(err.contains(": no program"), "{err}");
    }

    #[test]
    fn model_only_owner_and_child_and_dead_null_child_in_tail() {
        let _mm_lock = crate::map_particles::castapi::modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let skills = "skill\t*Id\tsrvmissile\n\
            tail_body\t945\tmdl_body\n\
            tail_trail\t946\tmdl_trail\n\
            tail_burst\t947\tburst_mix\n";
        let missiles = "Missile\t*ID\tCelFile\tpCltDoFunc\tVel\tRange\tCltSubMissile1\tCltSubMissile2\n\
            mdl_body\t1\t\t2\t20\t12\t\t\n\
            mdl_trail\t2\t\t3\t24\t12\tpuff\t\n\
            puff\t3\t\t\t0\t6\t\t\n\
            mdl_kid\t4\t\t1\t16\t10\t\t\n\
            deadnull\t5\tnull\t1\t0\t10\t\t\n\
            burst_mix\t6\tnull\t69\t0\t10\tmdl_kid\tdeadnull\n";
        let arrow = json!({"entities": [{"name": "entity_vfx", "components": [{"type": "ModelDefinitionComponent", "filename": "data/hd/missiles/arrow/arrow.model"}]}]}).to_string().into_bytes();
        let vfx = json!({"entities": [{"name": "e0", "components": [{"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/puff_0.particles"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({
                    "mdl_body": "arrow",
                    "mdl_trail": "arrow",
                    "mdl_kid": "arrow",
                    "puff": "ent_puff",
                    "deadnull": "null",
                    "burst_mix": "null"
                })
                .to_string()
                .into_bytes(),
            ),
            ("data/hd/missiles/arrow.json".to_string(), arrow),
            ("data/hd/missiles/arrow/arrow.model".to_string(), b"mdl".to_vec()),
            ("data/hd/missiles/ent_puff.json".to_string(), vfx),
            ("data/hd/missiles/null.json".to_string(), empty),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: missing"));

        let gp_body = super::super::plan(&read, 945, 1).unwrap();
        let body_units = gp_body.spawn(&cast()).unwrap();
        assert_eq!(body_units.len(), 1);
        assert!(body_units[0].model_missile && body_units[0].is_visible());

        let gp_trail = super::super::plan(&read, 946, 1).unwrap();
        let trail_units = gp_trail.spawn(&cast()).unwrap();
        assert!(trail_units.iter().any(|u| u.model_missile && u.is_visible()));
        assert!(trail_units.iter().any(|u| u.program.ends_with("puff_0.particles")));

        let gp_burst = super::super::plan(&read, 947, 1).unwrap();
        let burst_units = gp_burst.spawn(&cast()).unwrap();
        assert_eq!(burst_units.len(), 1);
        assert!(burst_units[0].model_missile && burst_units[0].is_visible());
    }

    #[test]
    fn non_base_null_tail_carrier_dispatches_hit_and_always_explode_via_emit_visible() {
        let skills = "skill\t*Id\tsrvdofunc\tsrvmissile\tcltdofunc\tcltmissilea\n\
            via_hit\t948\t\tstarter\t\t\n\
            via_cltdo\t949\t8\t\t29\ttrail_carrier\n";
        let missiles = "Missile\t*ID\tCelFile\tpCltDoFunc\tpCltHitFunc\tVel\tRange\tAlwaysExplode\tExplosionMissile\tCltSubMissile1\tCltHitSubMissile1\n\
            starter\t1\tnull\t1\t3\t10\t4\t\t\t\tburst_carrier\n\
            burst_carrier\t2\tnull\t69\t\t0\t6\t1\tspark\t\t\n\
            trail_carrier\t3\tnull\t46\t3\t12\t4\t\t\t\tspark\n\
            spark\t4\t\t\t\t0\t8\t\t\t\t\n";
        let vfx = json!({"entities": [{"name": "e0", "components": [{"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/spark.particles"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({
                    "starter": "null",
                    "burst_carrier": "null",
                    "trail_carrier": "null",
                    "spark": "ent_spark"
                })
                .to_string()
                .into_bytes(),
            ),
            ("data/hd/missiles/ent_spark.json".to_string(), vfx),
            ("data/hd/missiles/null.json".to_string(), empty),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: missing"));

        let gp_hit = super::super::plan(&read, 948, 1).unwrap();
        let units_hit = gp_hit.spawn(&cast()).unwrap();
        assert_eq!(units_hit.len(), 1);
        assert_eq!(units_hit[0].program, "data/hd/vfx/spark.particles");

        let gp_clt = super::super::plan(&read, 949, 1).unwrap();
        let units_clt = gp_clt.spawn(&cast()).unwrap();
        assert_eq!(units_clt.len(), 1);
        assert_eq!(units_clt[0].program, "data/hd/vfx/spark.particles");
    }

    #[test]
    fn visible_moving_and_model_tail_kids_fire_hit_once_without_double_hit() {
        let _mm_lock = crate::map_particles::castapi::modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let skills = "skill\t*Id\tsrvmissile\n\
            vfx_kid_hit\t950\tburst_vfx\n\
            mdl_kid_hit\t951\tburst_mdl\n";
        let missiles = "Missile\t*ID\tCelFile\tpCltDoFunc\tpCltHitFunc\tVel\tRange\tCltSubMissile1\tCltHitSubMissile1\n\
            burst_vfx\t1\tnull\t69\t\t0\t10\tbolt_hit\t\n\
            burst_mdl\t2\tnull\t69\t\t0\t10\tarrow_hit\t\n\
            bolt_hit\t3\t\t1\t3\t16\t10\t\tspark\n\
            arrow_hit\t4\t\t1\t3\t16\t10\t\tspark\n\
            spark\t5\t\t\t\t0\t8\t\t\n";
        let vfx = |fx: &str| json!({"entities": [{"name": "e0", "components": [{"type": "VfxDefinitionComponent", "filename": fx}]}]}).to_string().into_bytes();
        let arrow = json!({"entities": [{"name": "entity_vfx", "components": [{"type": "ModelDefinitionComponent", "filename": "data/hd/missiles/arrow/arrow.model"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({
                    "burst_vfx": "null",
                    "burst_mdl": "null",
                    "bolt_hit": "ent_bolt",
                    "arrow_hit": "arrow",
                    "spark": "ent_spark"
                })
                .to_string()
                .into_bytes(),
            ),
            ("data/hd/missiles/ent_bolt.json".to_string(), vfx("data/hd/vfx/bolt.particles")),
            ("data/hd/missiles/ent_spark.json".to_string(), vfx("data/hd/vfx/spark.particles")),
            ("data/hd/missiles/arrow.json".to_string(), arrow),
            ("data/hd/missiles/arrow/arrow.model".to_string(), b"mdl".to_vec()),
            ("data/hd/missiles/null.json".to_string(), empty),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: missing"));
        let c = cast();

        for (skill_id, expect_model) in [(950, false), (951, true)] {
            let gc = crate::map_particles::castapi::GenericCast::resolve(&read, skill_id).unwrap();
            let spawned = gc.spawn(&c).unwrap();
            assert_eq!(spawned.len(), 1, "skill {skill_id} spawn emits only the moving kid");
            assert_eq!(spawned[0].model_missile, expect_model);
            let hits = gc.ground_hits(&c, &spawned).unwrap();
            assert_eq!(hits.len(), 1, "skill {skill_id} ground_hits fires the kid hit once");
            assert_eq!(hits[0].program, "data/hd/vfx/spark.particles");
        }
    }

    #[test]
    fn invisible_tail_kid_with_always_explode_emits_explosion_via_emit_visible() {
        let skills = "skill\t*Id\tsrvmissile\ntail_kid_exp\t952\tburst_parent\n";
        let missiles = "Missile\t*ID\tCelFile\tpCltDoFunc\tVel\tRange\tAlwaysExplode\tExplosionMissile\tCltSubMissile1\n\
            burst_parent\t1\tnull\t69\t0\t10\t\t\tkid_exp\n\
            kid_exp\t2\tnull\t1\t10\t6\t1\tspark\t\n\
            spark\t3\t\t\t0\t8\t\t\t\n";
        let vfx = json!({"entities": [{"name": "e0", "components": [{"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/spark.particles"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({"burst_parent": "null", "kid_exp": "null", "spark": "ent_spark"}).to_string().into_bytes(),
            ),
            ("data/hd/missiles/ent_spark.json".to_string(), vfx),
            ("data/hd/missiles/null.json".to_string(), empty),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: missing"));
        let gp = super::super::plan(&read, 952, 1).unwrap();
        let units = gp.spawn(&cast()).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].program, "data/hd/vfx/spark.particles");
    }
}
