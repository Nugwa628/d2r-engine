//! pCltHitFunc handlers: the client hit functions of missiles.txt as spawn rules over the CltHitSubMissile columns.
use super::{Ctx, GenericPlan, Hit, Layer, MissHit, Registry, Row};
use crate::map_particles::cast::{hit_disc, int, MissilePlan};
use crate::map_particles::castapi::meteor::{EXPLODE_XY, FIRE_XY};
use crate::map_particles::castapi::units::{impact_seed, IMPACT_LIFE_S, TARGET_OVERLAY};
use crate::map_particles::castapi::{EffectMotion, EffectUnit, Fixed, Straight};
use crate::map_particles::diablo::{classic_subtiles_per_frame, CLASSIC_HZ, RING_X, RING_Y};
use crate::map_units::D2Seed;
use std::sync::Arc;

pub(crate) struct Hits;
pub(crate) static HITS: Hits = Hits;

const PORTED: &[u32] = &[
    1, 2, 3, 10, 12, 13, 14, 16, 18, 19, 24, 25, 28, 29, 30, 31, 32, 36, 39, 40, 41, 44, 46, 47, 50, 51, 52, 54, 55, 56, 57, 62, 63,
];

const REFUSED: &[(u32, &str)] = &[
    (5, "null slot in the client hit table (no function); the row's intent is not in static data"),
    (9, "decides by the target's relation and undead / demon class (live unit), then spawns a hardcoded Teethexplode"),
    (26, "creates sub-missiles on units found through the stored target id with an uninitialised limit; needs live unit lookup"),
    (33, "rock count is read from the missile's TargetX set at creation, not from the tables"),
    (34, "only flags the owner as not drawn (owner visibility, no spawned unit)"),
    (37, "count comes from TargetX and the spawn is a hardcoded radamentholybolt on linear paths"),
    (38, "chains the orbiting sun ball found by the GUID stored in TargetX (live unit lookup)"),
    (42, "hardcoded hffragment rows with TargetX / TargetY set by the server"),
    (43, "hardcoded hffragment rows with TargetX / TargetY set by the server"),
    (48, "hardcoded rows with seeded per-unit lifetime and velocity plus particle projectile init"),
    (53, "bouncing boulder aimed at the path target SP1 with particle bounce state from cHitPar1..3"),
    (60, "second sub-missile is shifted by SetPosVectorShifted(cHitPar1), a particle-space height with no tabled HD scale"),
    (61, "only resets the screen shake (camera state, no spawn)"),
    (65, "null slot in the client hit table (no function); a mod-added id with no static meaning"),
];

/// Overlay columns of a hit row: TgtOverlay (target) then ProgOverlay (progress).
const OVERLAY_COLUMNS: [&str; 2] = ["TgtOverlay", "ProgOverlay"];
/// Rows 4 and 5 of the fixed 16-direction table of CreateRadialBurst, as (x, z).
const BURST: [[i32; 2]; 16] = [
    [0, 2], [1, 2], [2, 2], [2, 1], [2, 0], [2, -1], [2, -2], [1, -2], [0, -2], [-1, -2], [-2, -2], [-2, -1], [-2, 0], [-2, 1], [-2, 2], [-1, 2],
];
/// Create8DirectionalClient (pantherpotgreen): the 8 compass vectors as (x, z).
const COMPASS: [[i32; 2]; 8] = [[0, 2], [2, 2], [2, 0], [2, -2], [0, -2], [-2, -2], [-2, 0], [-2, 2]];
/// CltHitFuncIceShatter step vectors by direction 0..7 as (x, z).
const SHATTER_STEP: [[i32; 2]; 8] = [[0, 1], [1, 1], [1, 0], [1, -1], [0, -1], [-1, -1], [-1, 0], [-1, 1]];
/// CltHitFuncIceShatter patterns: (count, directions) rolled by the missile seed.
const SHATTER_PATTERNS: [(usize, [i32; 4]); 3] = [(4, [0, 1, 4, 5]), (4, [0, 2, 4, 6]), (3, [0, 3, 5, 0])];
/// Seed high word of the classic InitSeedParam666.
const SEED_HIGH: u32 = 666;
/// CreateMissileSpiralGrid ring tables.
const GRID_A: [i32; 7] = [8, 2, 11, 4, 13, 6, 9];
const GRID_B: [i32; 4] = [-1, -1, 1, 1];
const GRID_C: [i32; 7] = [18, 20, 17, 20, 15, 19, 18];
const GRID_D: [i32; 4] = [-1, 1, 1, -1];
const GRID_AXIS: [[i32; 2]; 8] = [[20, 0], [-20, 0], [0, 20], [0, -20], [14, 14], [-14, 14], [-14, -14], [14, -14]];
/// Reference limit of the grid: (count - 1) / 5 above 7 halts the client.
const GRID_MAX: i32 = 40;
const MELT_SMALL: &str = "icebreaksmallmelt";
const MELT_LARGE: &str = "icebreaklargemelt";
const DURIEL_DEBRIS: &str = "durieldeathdebris";
const DURIEL_SMOKE: &str = "durieldeathsmoke";
const STEAL_OVERLAY: &str = "steallife";
const MAX_PICK: usize = 8;

/// How a placed unit moves after it appears.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pace {
    /// The row's own flight (stands when the row has no velocity).
    Row,
    /// Launched with an override speed (world units per second).
    Fixed(f32),
}

/// One spawn rule of a client hit function; `usize` fields index `Layer::plans`.
#[derive(Clone, Debug)]
enum Op {
    /// One unit at the contact, heading as the hit.
    At(usize),
    /// A disc of cells around the contact (CreatePatternAtUnitPos): one in `chance` cells, snapped to cell centres.
    Disc { child: usize, radius: i64, chance: i32 },
    /// Fixed subtile offsets from the contact cell.
    Cells { child: usize, offsets: Vec<[i32; 2]> },
    /// Flights from the contact along the given heading vectors.
    Burst { child: usize, dirs: Vec<[i32; 2]>, pace: Pace },
    /// SpawnAreaOfEffect: random child per cell of a circle, with a start-life window when `divisor` is set.
    Area { children: Vec<usize>, radius: i32, divisor: i32, threshold: i32 },
    /// SpawnRandomMissilesInArea: `count` units toward random points within `radius` subtiles.
    Scatter { child: usize, count: i32, radius: i32 },
    /// One unit on a seeded cell within `radius` subtiles of the contact.
    Offset { child: usize, radius: i32 },
    /// sCreateFlyingRockDebris rocks: `count` flights toward random points around the contact.
    Rocks { child: usize, count: i32, speed: f32 },
    /// One child toward each live hostile unit within `range` (world units), at most `limit`; `stops`: it ends on that unit (CollideKill).
    Fury { child: usize, range: f32, limit: usize, stops: bool },
    /// An overlay on the target (at the contact) or on the owner (at the caster).
    Overlay { child: usize, owner: bool },
    /// One child picked from `children`; `gate` rolls limited by it must give 0 first.
    Pick { children: Vec<usize>, gate: Option<i32> },
    /// The Glacial Spike / freezing arrow ejecta: pattern rolled by the missile seed.
    Ejecta { child: usize },
}

#[derive(Debug)]
struct Rule {
    ops: Vec<Op>,
    policy: String,
}

/// One unit to emit before it becomes an `EffectUnit`.
struct Placed {
    child: usize,
    at: [f32; 3],
    dir: [f32; 3],
    pace: Pace,
    life_frames: Option<f32>,
    overlay: bool,
    /// Flight distance (world units) after which the unit ends on its target.
    reach: Option<f32>,
}

/// The planned programs of one layer, deduplicated by (kind, name).
struct Build<'a, 'b> {
    cx: &'a Ctx<'b>,
    plans: Vec<MissilePlan>,
    keys: Vec<String>,
}

impl<'a, 'b> Build<'a, 'b> {
    fn push(&mut self, key: String, make: impl FnOnce(&Ctx<'b>) -> Result<MissilePlan, String>) -> Result<usize, String> {
        if let Some(i) = self.keys.iter().position(|k| *k == key) {
            return Ok(i);
        }
        let plan = make(self.cx)?;
        self.plans.push(plan);
        self.keys.push(key);
        Ok(self.plans.len() - 1)
    }
    /// A sub-missile row: its flight when it has a velocity, else a standing unit; a `Range` formula is evaluated at the skill level.
    fn child(&mut self, name: &str) -> Result<Option<usize>, String> {
        let key = format!("m:{}", name.to_ascii_lowercase());
        if let Some(i) = self.keys.iter().position(|k| *k == key) {
            return Ok(Some(i));
        }
        let row = self.cx.tables.missile(name)?;
        let range = if int(row, "Range").is_none() { Some(missile_calc(self.cx, row, "Range")?.max(1)) } else { None };
        let Some(plan) = super::create::child_row_plan(self.cx, row, range)? else {
            return Ok(None);
        };
        self.plans.push(plan);
        self.keys.push(key);
        Ok(Some(self.plans.len() - 1))
    }
    fn overlay(&mut self, name: &str) -> Result<usize, String> {
        self.push(format!("o:{}", name.to_ascii_lowercase()), |cx| cx.overlay_plan(name).map_err(|e| format!("hit overlay {name}: {e}")))
    }
    /// The row named by `column` (`CltHitSubMissileN`, `HitSubMissileN`), when set.
    fn column(&mut self, row: &Row, column: &str) -> Result<Option<usize>, String> {
        let Some(r) = self.cx.named(row, column)? else { return Ok(None) };
        self.child(r.get("Missile").map(String::as_str).unwrap_or(""))
    }
}

fn is_missing_overlay(err: &str) -> bool {
    err.contains("not in the game storage")
        || err.contains("overlay.txt has no row ")
        || err.contains(": no Character folder")
        || err.ends_with(": missing")
        || err.contains("No such file")
        || err.contains("not found")
}

fn par(row: &Row, column: &str) -> i32 {
    int(row, column).unwrap_or(0)
}

/// skills.txt calc column of the skill being resolved; an empty column is 0.
fn skill_calc(cx: &Ctx, column: &str) -> Result<i32, String> {
    let params: [i32; 8] = std::array::from_fn(|k| int(cx.skill, &format!("Param{}", k + 1)).unwrap_or(0));
    let formula = cx.skill.get(column).map(String::as_str).unwrap_or("");
    d2r_game::missile_unit_hit::eval_skill_calc(formula, &params, cx.lvl as i32, &|_| Some(cx.lvl as i32)).map_err(|e| format!("skills.txt {column}: {e}"))
}

/// A missile calc column (SHitCalc1, Range) of `row` at the skill level.
fn missile_calc(cx: &Ctx, row: &Row, column: &str) -> Result<i32, String> {
    let params: [i32; 8] = std::array::from_fn(|k| int(cx.skill, &format!("Param{}", k + 1)).unwrap_or(0));
    let formula = row.get(column).map(String::as_str).unwrap_or("");
    d2r_game::missile_unit_hit::eval_skill_calc(formula, &params, cx.lvl as i32, &|_| Some(cx.lvl as i32)).map_err(|e| format!("missiles.txt {column}: {e}"))
}

/// The row of missile id `id` (`*ID`).
fn row_of_id<'t>(cx: &'t Ctx, id: i32) -> Option<&'t Row> {
    cx.tables.missiles.iter().find(|r| int(r, "*ID") == Some(id))
}

/// CreateMissileSpiralGrid: the heading vectors of `count` missiles (the first is fixed, then rings of pairs).
fn spiral_grid(count: i32) -> Vec<[i32; 2]> {
    let mut out = vec![[14, -14]];
    let mut left = count - 1;
    for r in 0..GRID_C.len() {
        if left <= 0 {
            break;
        }
        for g in 0..GRID_D.len() {
            if left <= 0 {
                break;
            }
            out.push([GRID_D[g] * GRID_C[r], GRID_B[g] * GRID_A[r]]);
            out.push([GRID_D[g] * GRID_A[r], GRID_B[g] * GRID_C[r]]);
            left -= 2;
        }
        out.push(GRID_AXIS[r.min(GRID_AXIS.len() - 1)]);
        left -= 1;
    }
    out
}

/// CreateRadialBurst entries: the primary ring (every `step`th of 16) and the secondary ring (from entry 1 every `second`th).
fn burst_rings(second: i32, step: i32) -> (Vec<[i32; 2]>, Vec<[i32; 2]>) {
    let primary = BURST.iter().copied().step_by(step.max(1) as usize).collect();
    let secondary = if second > 0 { BURST.iter().copied().skip(1).step_by(second as usize).collect() } else { Vec::new() };
    (primary, secondary)
}

/// World speed (units per second) of a launch with the classic override `param << 7` (75 / 100 scaled, as flights).
fn override_speed(param: i32) -> f32 {
    16.0 * ((i64::from(param) << 7) * 75 / 100) as f32 / 65536.0 * 2.0 * CLASSIC_HZ
}

fn ops_of(cx: &Ctx, func: u32, row: &Row, b: &mut Build) -> Result<(Vec<Op>, &'static str), String> {
    let lvl = cx.lvl as i32;
    let s1 = b.column(row, "CltHitSubMissile1")?;
    let (p1, p2, p3) = (par(row, "cHitPar1"), par(row, "cHitPar2"), par(row, "cHitPar3"));
    let mut ops = Vec::new();
    let policy = match func {
        // CltHitFuncFireExplosion: disc radius cHitPar1 of CltHitSubMissile1, one cell in cHitPar2.
        1 => {
            ops.extend(s1.map(|child| Op::Disc { child, radius: p1.max(0) as i64, chance: p2 }));
            "CltHitFuncFireExplosion: disc of CltHitSubMissile1 within cHitPar1 cells, one in cHitPar2 (RandStart is not a particle phase)"
        }
        // CltHitFuncGasCloud: CreateRadialBurst(sub1, secondary cHitPar1, step cHitPar2) with Param1 / Param2 << 7 launches.
        2 | 63 => {
            if let Some(child) = s1 {
                let sub = cx.tables.missile(row.get("CltHitSubMissile1").map(String::as_str).unwrap_or(""))?;
                let (second, step) = if func == 2 { (p1, p2) } else { (p1.max(1), 2) };
                let (primary, secondary) = burst_rings(second, step);
                ops.push(Op::Burst { child, dirs: primary, pace: Pace::Fixed(override_speed(par(sub, "Param1"))) });
                ops.push(Op::Burst { child, dirs: secondary, pace: Pace::Fixed(override_speed(par(sub, "Param2"))) });
            }
            "CltHitFuncGasCloud / BaalTauntPoison: CreateRadialBurst of CltHitSubMissile1, ring step and secondary ring from cHitPar, launches Param1 / Param2 << 7"
        }
        // CltHitFuncPotionExplode: CltHitSubMissile1 at the contact; sub 2..3 are created then SetDeadFlag (not drawn).
        3 => {
            ops.extend(s1.map(Op::At));
            "CltHitFuncPotionExplode: CltHitSubMissile1 at the contact; the random sub 2..3 pick is flagged dead at once, not drawn"
        }
        // CltHitFuncProgOverlay / ChainLightning: the overlay on the target (chain re-targeting is each new bounce's own contact).
        10 | 16 => {
            for column in OVERLAY_COLUMNS {
                if let Some(name) = row.get(column).filter(|v| !v.is_empty()) {
                    let child = match b.overlay(name) {
                        Ok(c) => c,
                        Err(e) if is_missing_overlay(&e) => continue,
                        Err(e) => return Err(e),
                    };
                    if !ops.iter().any(|o| matches!(o, Op::Overlay { child: c, .. } if *c == child)) {
                        ops.push(Op::Overlay { child, owner: false });
                    }
                }
            }
            "CltHitFuncProgOverlay / ChainLightning: TgtOverlay / ProgOverlay on the target at the contact (chain bounces are separate contacts)"
        }
        // CltHitFuncImmolationArrow: SpawnAreaOfEffect(subs 1..3, radius cHitPar1 or calc1, life window SHitCalc1 or Range, chance cHitPar2).
        12 | 36 => {
            let mut children = Vec::new();
            for n in 1..=3 {
                let col = format!("CltHitSubMissile{n}");
                if row.get(&col).is_none_or(|v| v.is_empty()) {
                    break;
                }
                if let Some(c) = b.column(row, &col)? {
                    children.push(c);
                }
            }
            if !children.is_empty() {
                let (radius, divisor, threshold) = if func == 12 {
                    let radius = if p1 > 0 { p1 } else { skill_calc(cx, "calc1")?.max(1) };
                    let mut life = missile_calc(cx, row, "SHitCalc1")?;
                    if life <= 0 {
                        life = missile_calc(cx, row, "Range")? + par(row, "LevRange") * (lvl - 1);
                    }
                    (radius, life, p2)
                } else {
                    (p1, p2, p3)
                };
                ops.push(Op::Area { children, radius, divisor, threshold });
            }
            "CltHitFuncImmolationArrow / HellMeteorDown: SpawnAreaOfEffect of CltHitSubMissile1..3 over a circle, life window and chance from the row (36: rows carry the reference constants)"
        }
        // CltHitFuncHoming / HealingBolt: only decide the hit result, nothing is created.
        13 | 40 => "CltHitFuncHoming / HealingBolt: retargets or filters the hit only, no unit is created",
        // CltHitFuncIceShatter: sub 1 at the contact, sub 2 ejecta along a seeded 3 or 4 direction pattern.
        14 => {
            ops.extend(s1.map(Op::At));
            if let Some(child) = b.column(row, "CltHitSubMissile2")? {
                ops.push(Op::Ejecta { child });
            }
            "CltHitFuncIceShatter: CltHitSubMissile1 at the contact, CltHitSubMissile2 ejecta on one of three seeded direction patterns"
        }
        // CltHitFuncMeteorCenter: sub1 cHitPar1 on the 5-cell cross, sub2 centre, sub3 cHitPar2 and sub4 cHitPar3 on the 18-cell ring.
        18 => {
            if let Some(child) = s1 {
                ops.push(Op::Cells { child, offsets: (0..p1.max(0) as usize).map(|i| EXPLODE_XY[i % EXPLODE_XY.len()]).collect() });
            }
            ops.extend(b.column(row, "CltHitSubMissile2")?.map(Op::At));
            if let Some(child) = b.column(row, "CltHitSubMissile3")? {
                ops.push(Op::Cells { child, offsets: (0..p2.max(0) as usize).map(|i| FIRE_XY[i % FIRE_XY.len()]).collect() });
            }
            if let Some(child) = b.column(row, "CltHitSubMissile4")? {
                let from = p2.max(0) as usize;
                ops.push(Op::Cells { child, offsets: (from..from + p3.max(0) as usize).map(|i| FIRE_XY[i % FIRE_XY.len()]).collect() });
            }
            "CltHitFuncMeteorCenter: sub1 on the cross, sub2 at the centre, sub3 and sub4 on consecutive ring cells (the centre's own fall time is not applied)"
        }
        // CltHitFuncRandomSubMissile: one row of the id range sub1..sub2 at the contact.
        19 => {
            if let Some(first) = cx.named(row, "CltHitSubMissile1")? {
                let lo = par(first, "*ID");
                let hi = cx.named(row, "CltHitSubMissile2")?.map_or(lo, |r| par(r, "*ID")).max(lo);
                if (hi - lo) as usize >= MAX_PICK {
                    return Err(format!("CltHitSubMissile id range {lo}..{hi} wider than {MAX_PICK} rows"));
                }
                let mut children = Vec::new();
                for id in lo..=hi {
                    let name = row_of_id(cx, id).and_then(|r| r.get("Missile")).ok_or(format!("missiles.txt has no id {id}"))?.clone();
                    if let Some(c) = b.child(&name)? {
                        children.push(c);
                    }
                }
                if !children.is_empty() {
                    ops.push(Op::Pick { children, gate: None });
                }
            }
            "CltHitFuncRandomSubMissile: one row of the CltHitSubMissile1..2 id range at the contact (seeded pick)"
        }
        // CltHitFuncBoneSpear / FallingRock / CltHitFuncVinesTrail / RecyclerVine / InAirLanding: the sub-missiles at the contact.
        24 | 44 | 54 | 55 | 56 => {
            for n in 1..=if func == 55 { 3 } else { 1 } {
                ops.extend(b.column(row, &format!("CltHitSubMissile{n}"))?.map(Op::At));
            }
            "CltHitSubMissile1 (55: 1..3) at the contact with the hit heading (unit contact for 24, ground contact for 44 / 54 / 55 / 56)"
        }
        // CltHitFuncLightningFury: CltHitSubMissile1 on up to cHitPar2 hostile units within cHitPar1 subtiles.
        25 => {
            if let Some(child) = s1 {
                let range = if p1 > 0 { p1 } else { skill_calc(cx, "aurarangecalc")?.max(1) };
                let limit = if p2 > 0 { p2 } else { skill_calc(cx, "calc1")?.max(1) };
                let stops = cx.named(row, "CltHitSubMissile1")?.is_some_and(|r| par(r, "CollideKill") == 1);
                ops.push(Op::Fury { child, range: 2.0 * range as f32, limit: limit as usize, stops });
            }
            "CltHitFuncLightningFury: CltHitSubMissile1 from the contact toward hostile live units within cHitPar1 subtiles, nearest first (the order is HYPOTHESIS)"
        }
        // Create8DirectionalClient: 8 compass launches of sub1 every cHitPar1, velocity Param1 << 7.
        28 => {
            if let Some(child) = s1 {
                let sub = cx.tables.missile(row.get("CltHitSubMissile1").map(String::as_str).unwrap_or(""))?;
                let dirs = COMPASS.iter().copied().step_by(p1.max(1) as usize).collect();
                ops.push(Op::Burst { child, dirs, pace: Pace::Fixed(override_speed(par(sub, "Param1"))) });
            }
            "CltHitFuncPantherPotGreen: CltHitSubMissile1 on the compass every cHitPar1 entries, launch Param1 << 7"
        }
        // CltHitFuncGrimWard: sub 1 at the contact for cHitPar1 frames, else calc1 with a floor of 5.
        29 => {
            if let Some(child) = s1 {
                let frames = if p1 != 0 { p1 } else { skill_calc(cx, "calc1")?.max(5) };
                ops.push(Op::At(child));
                b.plans[child].range_frames = frames as f32;
            }
            "CltHitFuncGrimWard: CltHitSubMissile1 at the contact for cHitPar1 frames (else skill calc1, at least 5), parent heading"
        }
        // CltHitFuncFrozenOrb: CltHitSubMissile1 on every cHitPar1th of the 64 ring headings.
        30 => {
            if let Some(child) = s1 {
                let dirs = (0..RING_X.len()).step_by(p1.max(1) as usize).map(|i| [RING_X[i], RING_Y[i]]).collect();
                ops.push(Op::Burst { child, dirs, pace: Pace::Row });
            }
            "CltHitFuncFrozenOrb: CltHitSubMissile1 on every cHitPar1th of the 64 ring headings (16 shards at 4)"
        }
        // CltHitFuncIceBreak: the melt row of the break size, at the contact.
        31 => {
            let name = if row.get("Missile").is_some_and(|m| m.to_ascii_lowercase().contains("small")) { MELT_SMALL } else { MELT_LARGE };
            ops.extend(b.child(name)?.map(Op::At));
            "CltHitFuncIceBreak: the small melt row for small breaks, else the large melt row, at the contact (ground contact)"
        }
        // CltHitFuncFireHead: sub1 at the contact, sub2 disc, steallife on the target and ProgOverlay on the owner.
        32 => {
            ops.extend(s1.map(Op::At));
            if let Some(child) = b.column(row, "CltHitSubMissile2")? {
                ops.push(Op::Disc { child, radius: p1.max(0) as i64, chance: p2 });
            }
            ops.push(Op::Overlay { child: b.overlay(STEAL_OVERLAY)?, owner: false });
            for column in OVERLAY_COLUMNS {
                if let Some(name) = row.get(column).filter(|v| !v.is_empty()) {
                    ops.push(Op::Overlay { child: b.overlay(name)?, owner: true });
                }
            }
            "CltHitFuncFireHead: sub1 at the contact, sub2 disc, steallife on the target, the row overlay on the caster"
        }
        // CltHitFuncQueenDeathGlob: half the time one of the next two ids, at the contact.
        39 => {
            let id = par(row, "*ID");
            let mut children = Vec::new();
            for next in [id + 1, id + 2] {
                let name = row_of_id(cx, next).and_then(|r| r.get("Missile")).ok_or(format!("missiles.txt has no id {next}"))?.clone();
                if let Some(c) = b.child(&name)? {
                    children.push(c);
                }
            }
            if !children.is_empty() {
                ops.push(Op::Pick { children, gate: Some(2) });
            }
            "CltHitFuncQueenDeathGlob: with a 1 in 2 roll, one of the next two missile ids at the contact"
        }
        // CltHitFuncDurielDeathRock: 3 debris within 6 subtiles and a smoke unit at the contact.
        41 => {
            if let Some(child) = b.child(DURIEL_DEBRIS)? {
                ops.push(Op::Scatter { child, count: 3, radius: 6 });
            }
            ops.extend(b.child(DURIEL_SMOKE)?.map(Op::At));
            "CltHitFuncDurielDeathRock: 3 debris toward random points within 6 subtiles and the smoke at the contact"
        }
        // CltHitFuncCatapultChargedBall / LightTrailJavelin: spiral grid of HitSubMissile1 (count from level) or CltHitSubMissile1 (cHitPar1).
        46 | 51 => {
            let (child, count) = if func == 46 {
                let mut count = (lvl - 1) * p2 + p1;
                if count <= 0 {
                    count = skill_calc(cx, "calc4")?.max(1);
                }
                (b.column(row, "HitSubMissile1")?, count)
            } else {
                (s1, p1)
            };
            if let Some(child) = child.filter(|_| count > 0) {
                if count > GRID_MAX {
                    return Err(format!("spiral grid count {count} above the reference limit {GRID_MAX}"));
                }
                ops.push(Op::Burst { child, dirs: spiral_grid(count), pace: Pace::Row });
            }
            "CreateMissileSpiralGrid: 46 HitSubMissile1 x ((lvl - 1) * cHitPar2 + cHitPar1), 51 CltHitSubMissile1 x cHitPar1, fixed spiral headings"
        }
        // CltHitFuncCatapultSpikeBall: count = (lvl - 1) * cHitPar2 + cHitPar1 (else calc4) scattered over count / 4 subtiles, sub2 at the contact.
        47 => {
            let mut count = (lvl - 1) * p2 + p1;
            if count <= 0 {
                count = skill_calc(cx, "calc4")?.max(1);
            }
            if let Some(child) = s1 {
                ops.push(Op::Scatter { child, count, radius: count / 4 });
            }
            if cx.named(row, "CltHitSubMissile1")?.is_some() {
                ops.extend(b.column(row, "CltHitSubMissile2")?.map(Op::At));
            }
            "CltHitFuncCatapultSpikeBall: count of sub1 toward random points within count / 4 subtiles, sub2 at the contact"
        }
        // CltHitFuncCatapultMeteorBall / MoltenBoulder: (52) sub1 at the contact, then cHitPar1 rocks and the 18-cell debris ring.
        50 | 52 => {
            let (rock_column, ring_column) = if func == 52 { ("CltHitSubMissile2", "CltHitSubMissile3") } else { ("CltHitSubMissile1", "CltHitSubMissile2") };
            if func == 52 {
                ops.extend(s1.map(Op::At));
            }
            if let Some(child) = b.column(row, rock_column)? {
                ops.push(Op::Rocks { child, count: p1, speed: classic_subtiles_per_frame(p2) * 2.0 * CLASSIC_HZ });
            }
            if let Some(child) = b.column(row, ring_column)? {
                ops.push(Op::Cells { child, offsets: FIRE_XY.to_vec() });
            }
            "sCreateFlyingRockDebris: cHitPar1 rocks toward random points (launch cHitPar2 as a Vel value, HYPOTHESIS) and the 18-cell debris ring (52 also sub1 at the contact)"
        }
        // CltHitFuncBaalSpawnMonsters: the disc pattern of sub1 (ground contact).
        57 => {
            ops.extend(s1.map(|child| Op::Disc { child, radius: p1.max(0) as i64, chance: p2 }));
            "CltHitFuncBaalSpawnMonsters: disc of CltHitSubMissile1 within cHitPar1 cells, one in cHitPar2 (ground contact)"
        }
        // CltHitFuncBaalTauntLightning: sub1 at a seeded cell within cHitPar1 (at least 1) of the contact.
        62 => {
            ops.extend(s1.map(|child| Op::Offset { child, radius: p1.max(1) }));
            "CltHitFuncBaalTauntLightning: CltHitSubMissile1 on one seeded cell within cHitPar1 (at least 1) subtiles of the contact"
        }
        other => return Err(format!("pCltHitFunc {other}: registered but has no rule")),
    };
    Ok((ops, policy))
}

impl MissHit for Hits {
    fn ids(&self) -> &'static [u32] {
        PORTED
    }
    fn refused(&self) -> &'static [(u32, &'static str)] {
        REFUSED
    }
    fn plan(&self, cx: &Ctx, func: u32, missile: &Row) -> Result<Layer, String> {
        let name = missile.get("Missile").map(String::as_str).unwrap_or("");
        let _guard = super::PlanGuard::enter(name)?;
        let mut b = Build { cx, plans: Vec::new(), keys: Vec::new() };
        let (ops, policy) = ops_of(cx, func, missile, &mut b)?;
        let mut layer = Layer::new(func, name);
        let child_names: Vec<String> = b
            .keys
            .iter()
            .zip(&b.plans)
            .filter(|(k, _)| k.starts_with("m:"))
            .map(|(_, p)| p.missile.clone())
            .collect();
        layer.plans = b.plans;
        for child in child_names {
            layer.children.extend(super::missile_layers(cx, &child)?);
        }
        layer.data = Some(Arc::new(Rule { ops, policy: format!("client hit {func} {policy}") }));
        Ok(layer)
    }
    fn spawn(&self, layer: &Layer, plan: &GenericPlan, hit: &Hit) -> Result<Vec<EffectUnit>, String> {
        let rule = layer.data.as_ref().and_then(|d| d.downcast_ref::<Rule>()).ok_or(format!("pCltHitFunc {}: layer carries no rule", layer.func))?;
        let mut seed = seed_at(hit);
        let mut out: Vec<EffectUnit> = Vec::new();
        let launch_delay_s = hit.delay_s - hit.cast.release.time.max(0.0);
        let mut placed_index = 0usize;
        for op in &rule.ops {
            for p in place(op, hit, &layer.plans, &mut seed) {
                let child_plan = &layer.plans[p.child];
                let motion = (!p.overlay).then(|| {
                    layer.children.iter().find_map(|b| match b {
                        super::Bound::MissDo(h, l) if l.func != 1 && l.missile.eq_ignore_ascii_case(&child_plan.missile) => Some((*h, l)),
                        _ => None,
                    })
                }).flatten();
                if let Some((h, l)) = motion {
                    let launch = super::Launch { index: placed_index, anchor: p.at, dir: p.dir, delay_s: launch_delay_s };
                    placed_index += 1;
                    let mut spawned = h.spawn(l, plan, hit.cast, &launch)?;
                    if let Some(reach) = p.reach {
                        spawned = end_at(spawned, reach);
                    }
                    if out.is_empty() && !spawned.is_empty() {
                        let first = spawned.iter().position(|u| u.is_visible()).unwrap_or(0);
                        spawned[first].policies.push(rule.policy.clone());
                    }
                    out.extend(spawned);
                    continue;
                }
                let mut unit = unit_of(child_plan, &p, hit, layer.func, &mut seed);
                if out.is_empty() {
                    unit.policies.push(rule.policy.clone());
                    unit.light = true;
                } else {
                    unit.light = false;
                }
                let units = child_plan.effect_units(unit, hit.cast.release_rel);
                out.extend(match p.reach {
                    Some(reach) => end_at(units, reach),
                    None => units,
                });
            }
        }
        Ok(out)
    }
}

static ENTRIES: Registry<dyn MissHit> = &[&HITS];

pub(crate) fn register() -> Registry<dyn MissHit> {
    ENTRIES
}

/// HOST POLICY: the missile's own seed is not carried by a hit, so each contact seeds from its cell (InitSeedParam666 form).
fn seed_at(hit: &Hit) -> D2Seed {
    D2Seed { lo: cell(hit.pos)[0] as u32, hi: SEED_HIGH }
}

fn cell(pos: [f32; 3]) -> [i64; 2] {
    [(pos[0] / 2.0).floor() as i64, (pos[2] / 2.0).floor() as i64]
}

/// World centre of the cell `d` subtiles from the contact cell.
fn cell_at(hit: &Hit, d: [i64; 2]) -> [f32; 3] {
    let c = cell(hit.pos);
    [(2 * (c[0] + d[0]) + 1) as f32, hit.pos[1], (2 * (c[1] + d[1]) + 1) as f32]
}

fn heading(v: [i32; 2], fallback: [f32; 3]) -> [f32; 3] {
    let l = ((v[0] * v[0] + v[1] * v[1]) as f32).sqrt();
    if l == 0.0 { fallback } else { [v[0] as f32 / l, 0.0, v[1] as f32 / l] }
}

fn stand(child: usize, at: [f32; 3], dir: [f32; 3]) -> Placed {
    Placed { child, at, dir, pace: Pace::Row, life_frames: None, overlay: false, reach: None }
}

/// The units one rule emits at a contact, in the reference creation order.
fn place(op: &Op, hit: &Hit, plans: &[MissilePlan], seed: &mut D2Seed) -> Vec<Placed> {
    match op {
        Op::At(child) => vec![stand(*child, hit.pos, hit.dir)],
        Op::Disc { child, radius, chance } => hit_disc(*radius)
            .into_iter()
            .filter(|_| seed.roll_limited(*chance) == 0)
            .map(|d| stand(*child, cell_at(hit, d), hit.dir))
            .collect(),
        Op::Cells { child, offsets } => offsets.iter().map(|d| stand(*child, cell_at(hit, [d[0] as i64, d[1] as i64]), hit.dir)).collect(),
        Op::Burst { child, dirs, pace } => dirs.iter().map(|d| Placed { pace: *pace, ..stand(*child, hit.pos, heading(*d, hit.dir)) }).collect(),
        Op::Area { children, radius, divisor, threshold } => {
            let r = *radius;
            let mut out = Vec::new();
            for i in -r..=r {
                for j in -r..=r {
                    if i * i + j * j > r * r {
                        continue;
                    }
                    let life = (*divisor != 0).then(|| ((seed.roll() as u32 % 25) as i32 + divisor - 12).max(1) as f32);
                    let child = children[seed.roll_limited(children.len() as i32) as usize];
                    if ((seed.roll() as u32 % 100) as i32) < *threshold {
                        out.push(Placed { life_frames: life, ..stand(child, cell_at(hit, [i as i64, j as i64]), hit.dir) });
                    }
                }
            }
            out
        }
        Op::Scatter { child, count, radius } => {
            let mut out = Vec::new();
            for _ in 0..*count {
                let d = [i64::from(seed.roll_limited(2 * radius)) - i64::from(*radius), i64::from(seed.roll_limited(2 * radius)) - i64::from(*radius)];
                if d[0] * d[0] + d[1] * d[1] < 4 {
                    continue;
                }
                out.push(if plans[*child].speed_world_per_s > 0.0 {
                    stand(*child, hit.pos, heading([d[0] as i32, d[1] as i32], hit.dir))
                } else {
                    stand(*child, cell_at(hit, d), hit.dir)
                });
            }
            out
        }
        Op::Offset { child, radius } => {
            let d = [i64::from(seed.roll_limited(2 * radius + 1)) - i64::from(*radius), i64::from(seed.roll_limited(2 * radius + 1)) - i64::from(*radius)];
            vec![stand(*child, cell_at(hit, d), hit.dir)]
        }
        Op::Rocks { child, count, speed } => {
            let spread = i64::from(*count) * 2;
            let mut out = Vec::new();
            for _ in 0..(*count).max(0) {
                let d = [i64::from(seed.roll_limited((spread * 2 + 1) as i32)) - spread, i64::from(seed.roll_limited((spread * 2 + 1) as i32)) - spread];
                if ((d[0] * d[0] + d[1] * d[1]) as f32).sqrt() > 3.0 {
                    out.push(Placed { pace: Pace::Fixed(*speed), ..stand(*child, hit.pos, heading([d[0] as i32, d[1] as i32], hit.dir)) });
                }
            }
            out
        }
        Op::Fury { child, range, limit, stops } => fury_places(hit.pos, &live_targets(), *range, *limit)
            .into_iter()
            .map(|at| {
                if plans[*child].speed_world_per_s <= 0.0 {
                    return stand(*child, at, hit.dir);
                }
                let (dx, dz) = (at[0] - hit.pos[0], at[2] - hit.pos[2]);
                let reach = dx.hypot(dz);
                let dir = if reach > 1e-4 { [dx / reach, 0.0, dz / reach] } else { hit.dir };
                Placed { reach: stops.then_some(reach), ..stand(*child, hit.pos, dir) }
            })
            .collect(),
        Op::Overlay { child, owner } => {
            let at = if *owner { hit.cast.origin } else { hit.pos };
            vec![Placed { overlay: true, ..stand(*child, at, hit.dir) }]
        }
        Op::Pick { children, gate } => {
            if gate.is_some_and(|g| seed.roll_limited(g) > 0) {
                return Vec::new();
            }
            vec![stand(children[seed.roll_limited(children.len() as i32) as usize], hit.pos, hit.dir)]
        }
        Op::Ejecta { child } => {
            let (count, dirs) = SHATTER_PATTERNS[(seed.roll() as u32 % 3) as usize];
            let offset = (seed.roll() & 7) as i32;
            dirs.iter().take(count).map(|d| stand(*child, hit.pos, heading(SHATTER_STEP[((d + offset) & 7) as usize], hit.dir))).collect()
        }
    }
}

/// Positions of the nearest `limit` candidates within `range` (world units) of `at`.
fn fury_places(at: [f32; 3], candidates: &[[f32; 3]], range: f32, limit: usize) -> Vec<[f32; 3]> {
    let mut near: Vec<(f32, [f32; 3])> = candidates.iter().map(|p| ((p[0] - at[0]).hypot(p[2] - at[2]), *p)).filter(|(d, _)| *d <= range).collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.into_iter().take(limit).map(|(_, p)| p).collect()
}

/// `units` of one flight with everything past `reach` world units left out: the flight ends there and starts no later trail.
fn end_at(mut units: Vec<EffectUnit>, reach: f32) -> Vec<EffectUnit> {
    let arrival = |u: &EffectUnit| {
        (0..=(u.life_s * CLASSIC_HZ).ceil() as u32).map(|f| f as f32 / CLASSIC_HZ).find(|t| {
            let (p, _) = u.motion.path(*t);
            p[0].hypot(p[2]) >= reach
        })
    };
    let Some(end_s) = units.iter().filter(|u| u.motion.speed_at(0.0) > 0.0).filter_map(|u| Some(u.delay_s + arrival(u)?)).reduce(f32::min) else {
        return units;
    };
    units.retain(|u| u.delay_s < end_s);
    for u in units.iter_mut().filter(|u| u.motion.speed_at(0.0) > 0.0) {
        u.life_s = u.life_s.min(end_s - u.delay_s);
    }
    units
}

thread_local! {
    static CAST_TARGETS: std::cell::RefCell<Option<Vec<[f32; 3]>>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` with `targets` as the hostile units of the cast (a monster's enemies are not the player's).
pub(crate) fn with_targets<R>(targets: &[[f32; 3]], f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Vec<[f32; 3]>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CAST_TARGETS.with(|t| *t.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(CAST_TARGETS.with(|t| t.borrow_mut().replace(targets.to_vec())));
    f()
}

/// The targets of [`with_targets`], else the live hostile units of the viewer registries (the filters of the Lightning Fury split).
fn live_targets() -> Vec<[f32; 3]> {
    if let Some(targets) = CAST_TARGETS.with(|t| t.borrow().clone()) {
        return targets;
    }
    let mut v = Vec::new();
    crate::map_external_units::with_external_units(|store| {
        for (_, u) in store.iter() {
            let dead = matches!(u.mode, crate::map_units::UnitMode::Death | crate::map_units::UnitMode::Dead) || u.life <= 0.0;
            if !dead && !crate::classfx::amazon::is_friendly_or_trap(&u.monstats) {
                v.push(u.pos);
            }
        }
    });
    crate::map_units::with_units(|reg| {
        v.extend(reg.units().iter().filter(|u| u.targetable() && !crate::corpse::in_town(reg, u.pos)).map(|u| u.pos));
    });
    v
}

fn unit_of(plan: &MissilePlan, p: &Placed, hit: &Hit, func: u32, seed: &mut D2Seed) -> EffectUnit {
    let label = format!("{} client hit {func}", plan.skill_name);
    if p.overlay {
        let target = plan.missile.eq_ignore_ascii_case(TARGET_OVERLAY);
        return EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: p.at,
            delay_s: hit.delay_s,
            life_s: if target { IMPACT_LIFE_S } else { plan.range_s() },
            offset: plan.offset,
            track: None,
            missile_frames: None,
            motion: Arc::new(Fixed { dir: if target { [0.0, 0.0, 1.0] } else { p.dir } }) as Arc<dyn EffectMotion>,
            running_for_life: !target,
            hide_at_end: false,
            light: true,
            label,
            host_ints: Vec::new(),
            seed: target.then(|| impact_seed((seed.roll() as u32 % 4) as usize)),
            policies: Vec::new(),
            model_missile: false,
        };
    }
    let frames = p.life_frames.unwrap_or(plan.range_frames);
    let life_s = frames / CLASSIC_HZ;
    let speed = match p.pace {
        Pace::Row => plan.speed_world_per_s,
        Pace::Fixed(v) => v,
    };
    let motion: Arc<dyn EffectMotion> = if speed > 0.0 { Arc::new(Straight { dir: p.dir, speed, range_s: life_s }) } else { Arc::new(Fixed { dir: p.dir }) };
    EffectUnit {
        missile: (!p.overlay).then(|| plan.missile.clone()),
        program: plan.program.clone(),
        anchor: p.at,
        delay_s: hit.delay_s,
        life_s,
        offset: plan.offset,
        track: None,
        missile_frames: Some((frames, CLASSIC_HZ)),
        motion,
        running_for_life: false,
        hide_at_end: false,
        light: true,
        label,
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: if p.overlay { false } else { plan.model_missile },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::cast::{Release, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
    use crate::map_particles::castapi::CastInput;
    use crate::map_particles::diablo::ring_dir;
    use crate::map_particles::generic::create::TABLE_CREATE;
    use crate::map_particles::generic::{audit, coverage, missile_layers, FuncKind, Tables};
    use serde_json::json;
    use std::collections::BTreeMap;

    type Case = (u32, [i32; 3], [&'static str; 4], &'static str, &'static str, [i32; 2]);

    const SKILL_HEAD: &str = "skill\t*Id\tsrvdofunc\tsrvmissile";
    const MISSILE_HEAD: &str = "Missile\t*ID\tpSrvDoFunc\tVel\tRange\tpCltHitFunc\tcHitPar1\tcHitPar2\tcHitPar3\tCltHitSubMissile1\tCltHitSubMissile2\tCltHitSubMissile3\tCltHitSubMissile4\tProgOverlay\tHitSubMissile1\tParam1\tParam2";

    /// Plain sub-missile rows every test hit refers to (standing unless a Vel is given).
    const SUBS: &[(&str, i32, &str, &str)] = &[
        ("subone", 201, "", "20"), ("subtwo", 202, "", "20"), ("subthree", 203, "", "20"), ("subfour", 204, "", "20"), ("flyer", 205, "12", "20"),
        ("cloud", 206, "", "20"), ("blast", 207, "", "20"), ("icebreaksmallmelt", 208, "", "20"), ("icebreaklargemelt", 209, "", "20"),
        ("formula", 210, "", "10+2*lvl"), ("formulaflyer", 211, "12", "20+1*lvl"),
    ];

    fn read_of(files: BTreeMap<String, Vec<u8>>) -> impl Fn(&str) -> Result<Vec<u8>, String> {
        move |rel| files.get(rel).cloned().ok_or(format!("{rel}: missing"))
    }

    fn entity(name: &str) -> Vec<u8> {
        let fx = format!("data/hd/vfx/particles/test/{name}.particles");
        json!({"entities": [{"name": "root", "components": [{"type": "VfxDefinitionComponent", "filename": fx}]}]}).to_string().into_bytes()
    }

    /// One hit row per case: `(func, par1, par2, par3, subs1..4, overlay, hitsub, param1, param2)`; skill 901 + index fires its flight.
    fn fixture(cases: &[Case]) -> BTreeMap<String, Vec<u8>> {
        let mut skills = format!("{SKILL_HEAD}\n");
        let mut missiles = format!("{MISSILE_HEAD}\n");
        for (name, id, vel, range) in SUBS {
            let (p1, p2) = if *name == "cloud" { ("3", "5") } else { ("", "") };
            missiles += &format!("{name}\t{id}\t\t{vel}\t{range}\t\t\t\t\t\t\t\t\t\t\t{p1}\t{p2}\n");
        }
        for (i, (func, par, subs, overlay, hitsub, params)) in cases.iter().enumerate() {
            skills += &format!("gen{i}\t{}\t\tcase{i}\n", 901 + i);
            missiles += &format!(
                "case{i}\t{}\t1\t10\t30\t{func}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{overlay}\t{hitsub}\t{}\t{}\n",
                300 + i, par[0], par[1], par[2], subs[0], subs[1], subs[2], subs[3], params[0], params[1]
            );
        }
        let mut map = serde_json::Map::new();
        let mut files = BTreeMap::new();
        for line in missiles.lines().skip(1) {
            let name = line.split('\t').next().unwrap();
            map.insert(name.to_string(), json!(format!("ent_{name}")));
            files.insert(format!("data/hd/missiles/ent_{name}.json"), entity(name));
        }
        files.insert("data/hd/overlays/common/lightning.json".into(), entity("lightning"));
        files.insert(SKILLS_TXT.into(), skills.into_bytes());
        files.insert(MISSILES_TXT.into(), missiles.into_bytes());
        files.insert(MISSILES_JSON.into(), serde_json::Value::Object(map).to_string().into_bytes());
        files
    }

    fn cast() -> CastInput {
        CastInput {
            origin: [0.0, 0.0, 0.0],
            target: [20.0, 0.0, 0.0],
            facing: [1.0, 0.0, 0.0],
            release: Release { time: 0.0, bone: String::new(), offset: [0.0; 3] },
            release_rel: None,
            clip: String::new(),
            clip_s: 0.0,
            caster: None,
            grid: None,
        }
    }

    /// The units of case `index`'s hit at (21, 21) (cell 10, 10) through the layers the generic planner builds, or the plan error.
    fn run_at(cases: &[Case], index: usize) -> Result<Vec<EffectUnit>, String> {
        let read = read_of(fixture(cases));
        let tables = Tables::read(&read)?;
        let id = 901 + index as u32;
        let cx = Ctx { read: &read, tables: &tables, skill: tables.skill(id)?, id, name: "gen", lvl: 1 };
        let missile = format!("case{index}");
        let gp = GenericPlan { skill: id, name: "gen".into(), lvl: 1, base: cx.unit_plan(&missile)?, create: &TABLE_CREATE, layers: missile_layers(&cx, &missile)? };
        let cast = cast();
        gp.spawn_hit(&Hit { cast: &cast, missile: &missile, pos: [21.0, 0.0, 21.0], dir: [1.0, 0.0, 0.0], delay_s: 0.5 })
    }

    fn run(cases: &[Case]) -> Result<Vec<EffectUnit>, String> {
        run_at(cases, 0)
    }

    fn failure(run: Result<Vec<EffectUnit>, String>) -> String {
        run.err().expect("the plan must fail")
    }

    fn case(func: u32, par: [i32; 3], subs: [&'static str; 4]) -> Case {
        (func, par, subs, "", "", [0, 0])
    }

    fn programs(units: &[EffectUnit]) -> Vec<&str> {
        units.iter().map(|u| u.program.rsplit('/').next().unwrap().trim_end_matches(".particles")).collect()
    }

    #[test]
    fn registry_is_consistent_and_covers_every_installed_id() {
        assert_eq!(audit(), Vec::<String>::new());
        let (ids, refused) = coverage(FuncKind::MissHit);
        let installed = [
            1, 2, 3, 5, 9, 10, 12, 13, 14, 16, 18, 19, 24, 25, 26, 28, 29, 30, 31, 32, 33, 34, 36, 37, 38, 39, 40, 41, 42, 43, 44, 46, 47, 48, 50, 51, 52, 53, 54, 55,
            56, 57, 60, 61, 62, 63, 65,
        ];
        for id in installed {
            assert!(ids.contains(&id) ^ refused.iter().any(|(r, _)| *r == id), "{id} must be ported xor refused");
        }
        assert!(refused.iter().all(|(_, reason)| !reason.is_empty()));
    }

    #[test]
    fn fire_ball_disc_is_29_cells_snapped_to_cell_centres() {
        let units = run(&[case(1, [3, 1, 0], ["subone", "", "", ""])]).unwrap();
        assert_eq!(units.len(), 29);
        assert!(units.iter().all(|u| u.anchor[0] % 2.0 == 1.0 && u.anchor[2] % 2.0 == 1.0 && u.delay_s == 0.5));
        assert!(units.iter().any(|u| u.anchor == [21.0, 0.0, 21.0]));
        assert_eq!(units.iter().filter(|u| u.light).count(), 1);
    }

    #[test]
    fn fire_ball_chance_thins_the_disc_deterministically() {
        let thin = || run(&[case(1, [3, 4, 0], ["subone", "", "", ""])]).unwrap().len();
        assert!(thin() < 29 && thin() > 0);
        assert_eq!(thin(), thin());
    }

    #[test]
    fn charged_bolt_overlay_is_a_target_overlay_unit() {
        let mut c = case(10, [0, 0, 0], ["", "", "", ""]);
        c.3 = "lightning";
        let units = run(&[c]).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(programs(&units), ["lightning"]);
        assert_eq!((units[0].life_s, units[0].anchor, units[0].missile_frames), (IMPACT_LIFE_S, [21.0, 0.0, 21.0], None));
        assert!(units[0].seed.is_some() && !units[0].running_for_life);
    }

    #[test]
    fn overlay_row_without_overlay_creates_nothing() {
        assert!(run(&[case(10, [0, 0, 0], ["", "", "", ""])]).unwrap().is_empty());
    }

    #[test]
    fn glacial_spike_places_centre_and_three_or_four_ejecta() {
        let units = run(&[case(14, [0, 0, 0], ["subone", "subtwo", "", ""])]).unwrap();
        let ejecta = units.iter().filter(|u| u.program.ends_with("subtwo.particles")).count();
        assert!(units[0].program.ends_with("subone.particles") && units[0].anchor == [21.0, 0.0, 21.0]);
        assert!(ejecta == 3 || ejecta == 4, "{ejecta}");
    }

    #[test]
    fn blizzard_impact_picks_one_row_of_the_id_range() {
        let units = run(&[case(19, [0, 0, 0], ["subone", "subtwo", "", ""])]).unwrap();
        assert_eq!(units.len(), 1);
        assert!(["subone", "subtwo"].contains(&programs(&units)[0]));
    }

    #[test]
    fn lightning_fury_picks_the_nearest_targets_inside_the_range() {
        let at = [0.0, 0.0, 0.0];
        let all = [[10.0, 0.0, 0.0], [3.0, 0.0, 0.0], [50.0, 0.0, 0.0], [5.0, 0.0, 0.0]];
        assert_eq!(fury_places(at, &all, 20.0, 2), vec![[3.0, 0.0, 0.0], [5.0, 0.0, 0.0]]);
        assert!(fury_places(at, &all, 20.0, 9).len() == 3);
        let spikes = run(&[case(25, [40, 1, 0], ["subone", "", "", ""])]).unwrap();
        assert!(spikes.len() <= 1, "at most cHitPar2 spikes, none without live units");
    }

    #[test]
    fn lightning_fury_children_fly_from_the_contact_to_the_cast_targets() {
        let targets = [[21.0, 0.0, 31.0], [11.0, 0.0, 21.0], [21.0, 0.0, 400.0]];
        let units = with_targets(&targets, || run(&[case(25, [40, 3, 0], ["flyer", "", "", ""])])).unwrap();
        assert_eq!(units.len(), 2, "the third target is out of range");
        for (u, dir) in units.iter().zip([[0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]]) {
            assert_eq!(u.anchor, [21.0, 0.0, 21.0]);
            assert_eq!(u.motion.path(0.0).1, dir);
        }
        assert!(run(&[case(25, [40, 3, 0], ["flyer", "", "", ""])]).unwrap().is_empty(), "the targets end with their cast");
    }

    #[test]
    fn a_flight_with_a_reach_ends_on_its_target() {
        let units = with_targets(&[[21.0, 0.0, 26.0]], || run(&[case(25, [40, 1, 0], ["flyer", "", "", ""])])).unwrap();
        let full = units[0].life_s;
        let ended = end_at(units, 5.0);
        let (at, _) = ended[0].motion.path(ended[0].life_s);
        assert!(ended[0].life_s < full && at[2] >= 5.0 && at[2] < 6.0, "{at:?}");
    }

    #[test]
    fn frozen_orb_shards_fly_on_every_fourth_ring_heading() {
        let units = run(&[case(30, [4, 0, 0], ["flyer", "", "", ""])]).unwrap();
        assert_eq!(units.len(), 16);
        assert!(units.iter().all(|u| u.motion.speed_at(0.1) > 0.0 && u.anchor == [21.0, 0.0, 21.0]));
        let first = units[0].motion.path(0.0).1;
        assert_eq!(first, ring_dir(0));
        assert_eq!(units[4].motion.path(0.0).1, ring_dir(16));
    }

    #[test]
    fn in_air_landing_spawns_the_ground_row_with_the_hit_heading() {
        let units = run(&[case(44, [0, 0, 0], ["subone", "", "", ""])]).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!((units[0].anchor, units[0].motion.path(0.0).1), ([21.0, 0.0, 21.0], [1.0, 0.0, 0.0]));
    }

    #[test]
    fn light_trail_javelin_launches_a_spiral_grid_of_count_missiles() {
        let units = run(&[case(51, [10, 1, 0], ["flyer", "", "", ""])]).unwrap();
        assert_eq!(units.len(), 10);
        assert_eq!(spiral_grid(1), vec![[14, -14]]);
        assert!(units.iter().all(|u| u.motion.speed_at(0.1) > 0.0));
        assert!(failure(run(&[case(51, [41, 1, 0], ["flyer", "", "", ""])])).contains("reference limit"));
    }

    #[test]
    fn falling_rock_creates_all_three_sub_missiles() {
        let units = run(&[case(55, [0, 0, 0], ["subone", "subtwo", "subthree", ""])]).unwrap();
        assert_eq!(programs(&units), ["subone", "subtwo", "subthree"]);
    }

    #[test]
    fn meteor_centre_counts_follow_the_hit_parameters() {
        let units = run(&[case(18, [5, 3, 15], ["subone", "subtwo", "subthree", "subfour"])]).unwrap();
        let count = |n: &str| units.iter().filter(|u| u.program.ends_with(&format!("{n}.particles"))).count();
        assert_eq!((count("subone"), count("subtwo"), count("subthree"), count("subfour")), (5, 1, 3, 15));
        assert_eq!(units.iter().filter(|u| u.program.ends_with("subtwo.particles")).next().unwrap().anchor, [21.0, 0.0, 21.0]);
    }

    #[test]
    fn gas_cloud_bursts_launch_with_the_cloud_param_speed() {
        let units = run(&[case(2, [1, 1, 0], ["cloud", "", "", ""])]).unwrap();
        assert_eq!(units.len(), 16 + 15);
        assert!(units[0].motion.speed_at(0.1) > 0.0 && units[0].motion.speed_at(0.1) != units[16].motion.speed_at(0.1));
        assert_eq!(run(&[case(2, [0, 4, 0], ["cloud", "", "", ""])]).unwrap().len(), 4);
    }

    #[test]
    fn area_of_effect_fills_the_circle_when_the_chance_is_certain() {
        let units = run(&[case(36, [1, 25, 100], ["subone", "subtwo", "", ""])]).unwrap();
        assert_eq!(units.len(), 5);
        assert!(units.iter().all(|u| (13.0..=37.0).contains(&u.missile_frames.unwrap().0)));
        assert!(run(&[case(36, [1, 25, 0], ["subone", "", "", ""])]).unwrap().is_empty());
    }

    #[test]
    fn range_formulas_resolve_at_the_skill_level_for_standing_and_flying_children() {
        let units = run(&[case(55, [0, 0, 0], ["formula", "formulaflyer", "", ""])]).unwrap();
        assert_eq!(units[0].missile_frames, Some((12.0, CLASSIC_HZ)));
        assert_eq!(units[1].missile_frames, Some((21.0, CLASSIC_HZ)));
        assert!(units[1].motion.speed_at(0.1) > 0.0 && units[0].motion.speed_at(0.1) == 0.0);
    }

    #[test]
    fn baal_taunt_places_one_unit_within_the_scatter_radius() {
        let units = run(&[case(62, [2, 0, 0], ["subone", "", "", ""])]).unwrap();
        assert_eq!(units.len(), 1);
        assert!((units[0].anchor[0] - 21.0).abs() <= 4.0 && (units[0].anchor[2] - 21.0).abs() <= 4.0);
    }

    #[test]
    fn potion_hit_and_ice_break_use_their_rows() {
        assert_eq!(programs(&run(&[case(3, [0, 0, 0], ["subone", "subtwo", "", ""])]).unwrap()), ["subone"]);
        let melt = run(&[case(31, [0, 0, 0], ["", "", "", ""])]).unwrap();
        assert_eq!(programs(&melt), ["icebreaklargemelt"]);
    }

    #[test]
    fn grim_ward_lifetime_is_the_hit_parameter() {
        let units = run(&[case(29, [75, 0, 0], ["subone", "", "", ""])]).unwrap();
        assert_eq!(units[0].missile_frames, Some((75.0, CLASSIC_HZ)));
    }

    #[test]
    fn sub_missile_hit_and_target_overlay_hit_spawn_from_their_own_rows() {
        let mut overlay = case(10, [0, 0, 0], ["", "", "", ""]);
        overlay.3 = "lightning";
        let cases = [overlay, case(44, [0, 0, 0], ["subone", "", "", ""])];
        assert_eq!(programs(&run_at(&cases, 0).unwrap()), ["lightning"]);
        assert_eq!(programs(&run_at(&cases, 1).unwrap()), ["subone"]);
    }

    #[test]
    fn refused_ids_name_function_and_reason() {
        for (id, reason) in REFUSED {
            let err = failure(run(&[case(*id, [0, 0, 0], ["", "", "", ""])]));
            assert_eq!(err, format!("missile case0: pCltHitFunc {id} refused: {reason}"));
        }
        assert!(!PORTED.iter().any(|id| REFUSED.iter().any(|(r, _)| r == id)));
        assert!(failure(run(&[case(99, [0, 0, 0], ["", "", "", ""])])).contains("pCltHitFunc 99 not ported"));
    }

    fn chain_fixture() -> BTreeMap<String, Vec<u8>> {
        let skills = "skill\t*Id\tsrvdofunc\tsrvmissile\n\
            s_2hop\t921\t\thop_a\n\
            s_4hop\t922\t\td1\n\
            s_6hop\t923\t\tc1\n\
            s_hit_do19\t924\t\tcarrier19\n\
            s_hit_do50\t925\t\tcarrier50\n\
            s_dead_sib\t926\t\tsib_head\n\
            s_dead_chain\t927\t\tdead_root\n\
            s_bad_stub\t928\t\tstub_head\n\
            s_ovl10_vis\t929\t\tvis_ovl10\n\
            s_ovl16_vis\t930\t\tvis_ovl16\n\
            s_ovl10_null\t931\t\tnull_ovl10\n\
            s_ovl10_bad\t932\t\tvis_bad_ovl\n\
            s_hit_model\t933\t\tmodel_head\n\
            s_hit_cycle\t934\t\tcyc_a\n";
        let missiles = "Missile\t*ID\tCelFile\tVel\tRange\tpSrvDoFunc\tpCltDoFunc\tCltParam1\tCltParam2\tCltParam3\tCltParam4\tCltSubMissile1\tpCltHitFunc\tCltHitSubMissile1\tCltHitSubMissile2\tProgOverlay\tTgtOverlay\n\
            spark\t1\t\t0\t10\t1\t\t\t\t\t\t\t\t\t\t\t\n\
            hit_arrow\t2\t\t16\t12\t1\t1\t\t\t\t\t\t\t\t\t\t\n\
            deadnull\t3\tnull\t0\t10\t1\t1\t\t\t\t\t\t\t\t\t\t\n\
            deathstub\t4\t\t0\t10\t1\t1\t\t\t\t\t\t\t\t\t\t\n\
            hop_a\t10\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\thop_b\t\t\t\n\
            hop_b\t11\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tspark\t\t\t\n\
            d1\t12\tnull\t10\t4\t1\t19\t4\t1\t\t\th1\t\t\t\t\t\n\
            h1\t13\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\td2\t\t\t\n\
            d2\t14\tnull\t10\t4\t1\t19\t4\t1\t\t\th2\t\t\t\t\t\n\
            h2\t15\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tspark\t\t\t\n\
            c1\t21\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tc2\t\t\t\n\
            c2\t22\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tc3\t\t\t\n\
            c3\t23\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tc4\t\t\t\n\
            c4\t24\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tc5\t\t\t\n\
            c5\t25\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tc6\t\t\t\n\
            c6\t26\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tspark\t\t\t\n\
            carrier19\t30\tnull\t10\t10\t1\t1\t\t\t\t\t\t44\torb_child\t\t\t\n\
            orb_child\t31\tnull\t10\t6\t1\t19\t2\t4\t\t\tspark\t\t\t\t\t\n\
            carrier50\t32\tnull\t10\t10\t1\t1\t\t\t\t\t\t44\tvolc_child\t\t\t\n\
            volc_child\t33\tnull\t0\t10\t1\t50\t2\t3\t1\t7\tspark\t\t\t\t\t\n\
            sib_head\t34\tnull\t10\t5\t1\t1\t\t\t\t\t\t55\tdeadnull\tspark\t\t\n\
            dead_root\t35\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tdead_mid\t\t\t\n\
            dead_mid\t36\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tdeadnull\t\t\t\n\
            stub_head\t37\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tdeathstub\t\t\t\n\
            vis_ovl10\t38\t\t10\t10\t1\t1\t\t\t\t\t\t10\t\t\tmissing_ovl\t\n\
            vis_ovl16\t39\t\t10\t10\t1\t1\t\t\t\t\t\t16\t\t\t\tnojson_ovl\n\
            null_ovl10\t40\tnull\t10\t10\t1\t1\t\t\t\t\t\t10\t\t\tmissing_ovl\t\n\
            vis_bad_ovl\t41\t\t10\t10\t1\t1\t\t\t\t\t\t10\t\t\tbroken_ovl\t\n\
            model_head\t42\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\thit_arrow\t\t\t\n\
            cyc_a\t43\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tcyc_b\t\t\t\n\
            cyc_b\t44\tnull\t10\t5\t1\t1\t\t\t\t\t\t44\tcyc_a\t\t\t\n";
        let overlays = "overlay\tFilename\tAnimRate\tCharacter\n\
            nojson_ovl\tnojson\t256\tcommon\n\
            broken_ovl\tbroken\t256\tcommon\n";
        let arrow = json!({"entities": [{"name": "entity_vfx", "components": [{"type": "ModelDefinitionComponent", "filename": "data/hd/missiles/arrow/arrow.model"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let mut map = serde_json::Map::new();
        for name in [
            "deadnull", "hop_a", "hop_b", "d1", "h1", "d2", "h2", "c1", "c2", "c3", "c4", "c5", "c6",
            "carrier19", "orb_child", "carrier50", "volc_child", "sib_head", "dead_root", "dead_mid",
            "stub_head", "null_ovl10", "model_head", "cyc_a", "cyc_b",
        ] {
            map.insert(name.to_string(), json!("null"));
        }
        for name in ["spark", "vis_ovl10", "vis_ovl16", "vis_bad_ovl"] {
            map.insert(name.to_string(), json!("ent_spark"));
        }
        map.insert("hit_arrow".into(), json!("arrow"));
        map.insert("deathstub".into(), json!("death_sentry"));
        BTreeMap::from([
            (SKILLS_TXT.into(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.into(), missiles.as_bytes().to_vec()),
            (MISSILES_JSON.into(), serde_json::Value::Object(map).to_string().into_bytes()),
            ("data/hd/missiles/ent_spark.json".into(), entity("spark")),
            ("data/hd/missiles/null.json".into(), empty.clone()),
            ("data/hd/missiles/death_sentry.json".into(), empty.clone()),
            ("data/hd/missiles/arrow.json".into(), arrow),
            ("data/hd/missiles/arrow/arrow.model".into(), b"mdl".to_vec()),
            ("data/global/excel/overlay.txt".into(), overlays.as_bytes().to_vec()),
            ("data/hd/overlays/common/broken_ovl.json".into(), empty),
        ])
    }

    fn cast_with_release(release_s: f32) -> CastInput {
        CastInput {
            release: Release { time: release_s, bone: String::new(), offset: [0.0; 3] },
            ..cast()
        }
    }

    #[test]
    fn multi_hop_null_carrier_chains_resolve_and_emit_only_visible_units() {
        let files = chain_fixture();
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: not in the game storage"));
        let c = cast_with_release(0.2);

        let gp2 = super::super::plan(&read, 921, 1).unwrap();
        assert!(gp2.has_visible_presentation());
        let u2 = gp2.spawn(&c).unwrap();
        assert_eq!(u2.len(), 1);
        assert!(u2.iter().all(EffectUnit::is_visible));
        assert!(u2[0].program.ends_with("spark.particles"));
        assert!((u2[0].delay_s - 0.6).abs() < 1e-5, "{}", u2[0].delay_s);

        let gp4 = super::super::plan(&read, 922, 1).unwrap();
        assert!(gp4.has_visible_presentation());
        let u4 = gp4.spawn(&c).unwrap();
        assert_eq!(u4.len(), 1);
        assert!(u4.iter().all(EffectUnit::is_visible));
        assert!(u4[0].program.ends_with("spark.particles"));
        assert!((u4[0].delay_s - 0.6).abs() < 1e-5, "{}", u4[0].delay_s);

        let gp6 = super::super::plan(&read, 923, 1).unwrap();
        assert!(gp6.has_visible_presentation());
        let u6 = gp6.spawn(&c).unwrap();
        assert_eq!(u6.len(), 1);
        assert!(u6.iter().all(EffectUnit::is_visible));
        assert!(u6[0].program.ends_with("spark.particles"));
        assert!((u6[0].delay_s - 1.4).abs() < 1e-5, "{}", u6[0].delay_s);

        let cyc_err = super::super::plan(&read, 934, 1).unwrap_err();
        assert!(cyc_err.contains("cycle"), "{cyc_err}");
    }

    #[test]
    fn hit_spawned_missdo_carriers_dispatch_at_exact_hit_delay_without_leaking_nulls() {
        let files = chain_fixture();
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: not in the game storage"));
        let c = cast_with_release(0.25);

        let gp19 = super::super::plan(&read, 924, 1).unwrap();
        let u19 = gp19.spawn(&c).unwrap();
        assert_eq!(u19.len(), 3);
        assert!(u19.iter().all(|u| u.is_visible() && u.program.ends_with("spark.particles")));
        let delays19: Vec<f32> = u19.iter().map(|u| u.delay_s).collect();
        for (got, want) in delays19.iter().zip([0.65_f32, 0.73, 0.81]) {
            assert!((got - want).abs() < 1e-5, "{delays19:?}");
        }

        let gp50 = super::super::plan(&read, 925, 1).unwrap();
        let u50 = gp50.spawn(&c).unwrap();
        assert_eq!(u50.len(), 3);
        assert!(u50.iter().all(|u| u.is_visible() && u.program.ends_with("spark.particles")));
        let delays50: Vec<f32> = u50.iter().map(|u| u.delay_s).collect();
        for (got, want) in delays50.iter().zip([0.73_f32, 0.81, 0.89]) {
            assert!((got - want).abs() < 1e-5, "{delays50:?}");
        }
    }

    #[test]
    fn dead_null_hit_child_skipped_while_empty_chain_and_broken_stub_rejected() {
        let files = chain_fixture();
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: not in the game storage"));
        let c = cast_with_release(0.2);

        let gp = super::super::plan(&read, 926, 1).unwrap();
        let units = gp.spawn(&c).unwrap();
        assert_eq!(units.len(), 1);
        assert!(units[0].is_visible() && units[0].program.ends_with("spark.particles"));

        assert_eq!(super::super::plan(&read, 927, 1).unwrap_err(), "data/hd/missiles/null.json: no program");
        assert_eq!(super::super::plan(&read, 928, 1).unwrap_err(), "data/hd/missiles/death_sentry.json: no program");
    }

    #[test]
    fn missing_optional_hit_overlay_is_skipped_only_when_chain_has_visible_presentation() {
        let files = chain_fixture();
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: not in the game storage"));
        let c = cast_with_release(0.2);

        let gp10 = super::super::plan(&read, 929, 1).unwrap();
        assert!(gp10.has_visible_presentation());
        assert!(gp10.spawn_hit(&Hit { cast: &c, missile: "vis_ovl10", pos: [0.0; 3], dir: [1.0, 0.0, 0.0], delay_s: 0.5 }).unwrap().is_empty());

        let gp16 = super::super::plan(&read, 930, 1).unwrap();
        assert!(gp16.has_visible_presentation());
        assert!(gp16.spawn_hit(&Hit { cast: &c, missile: "vis_ovl16", pos: [0.0; 3], dir: [1.0, 0.0, 0.0], delay_s: 0.5 }).unwrap().is_empty());

        assert_eq!(super::super::plan(&read, 931, 1).unwrap_err(), "data/hd/missiles/null.json: no program");
        let bad_err = super::super::plan(&read, 932, 1).unwrap_err();
        assert!(bad_err.contains(": no program"), "{bad_err}");
    }

    #[test]
    fn model_only_hit_sub_missile_resolves_and_emits_model_unit() {
        let _mm_lock = crate::map_particles::castapi::modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let files = chain_fixture();
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: not in the game storage"));
        let c = cast_with_release(0.2);

        let gp = super::super::plan(&read, 933, 1).unwrap();
        assert!(gp.has_visible_presentation());
        let units = gp.spawn(&c).unwrap();
        assert_eq!(units.len(), 1);
        assert!(units[0].model_missile && units[0].is_visible());
        assert_eq!(units[0].missile.as_deref(), Some("hit_arrow"));
    }
}
