//! Charged Bolt (skills.txt 38) for the map viewer. This ports the reference cast used for testing.
//! Human review covered travel speed. Collision, lifecycle and interpolation remain separate questions.
//!
//! - count N = min(24, ln12), ln12 = par1 + (lvl - 1) * par2 (installed skills.txt calc1 + skillcalc.txt): 3 at level 1;
//!   one common target, lanes 0 .. N-1 (D2MOO SkillSor.cpp, SKILLS_SrvDo017_ChargedBolt_BoltSentry).
//! - path: the mode-10 waypoint builder. Seed low = target x subtile + lane, high = 666; per two-subtile segment
//!   one roll (low * 0x6AC690C5 + high), offset table [low & 31] added to the main bearing (& 7); the main bearing
//!   from the origin -> target delta class. floor(distance / 2) + 1 points with distance = the lifetime cap 77.
//!   Classic code: D2MOO 2eef3a65 PathMisc.cpp `PATH_ComputePathChargedBolt`, `getChargedBoltDirOffset`,
//!   delta classification + Toward direction table, `gatDirectionToOffset` (MIT, NOTICE.md).
//!   SkillSor.cpp caps the lifetime and selects the lane seed, Path.cpp supplies target X, and D2Seed.h/.cpp
//!   supply the recurrence and high word. The CPU regression covers 60 synthetic paths.
//! - movement: the port follows the reference C++ implementation's fixed-step model.
//!   Q16 subtile position from the origin cell centre; per 25 Hz update the step sign x mag x stored velocity >> 8
//!   (mag 4096 on an axis, 2896 on a diagonal, stored velocity (Vel << 8) * 75 / 100 = 2304), clamped exactly to the
//!   waypoint centre (no carry-over, next point). Local-owner startup: updates = min(77, outer + 1) after the first
//!   outer call, outer = floor(age x 25). 25 Hz zero-order display. 2 HD world units per subtile. The CPU checks cover
//!   459 committed positions and 228 actor-local samples from the same three paths.
//!   The classic velocity conversion alone does not establish client startup or stepping.
//! - particles: the HD entity's original program (charged_bolt -> ChragedBolt.particles, entity offset (0,-0.25,0)),
//!   live in the PVM; reference captures used host seeds 1/2/3 for lanes 0/1/2.
//!
//! Host policies (labelled, listed in the cast line):
//! - HOST POLICY coordinates: viewer world / 2 = subtile (x -> world x, y -> world z, the cast convention); the
//!   caster stands on its cell centre. The path seed uses the target's viewer subtile x; the game's absolute map
//!   origin in the viewer is UNRESOLVED. The motion comparisons use a fixed target (148, 96).
//! - HOST POLICY particle seeds: `SeedPolicy::Native { root_word: lane + 1 }` = the reference seeds 1/2/3 on the root
//!   layers; child streams follow the native 887r rule, not the reference capture host's rule (open difference).
//! - heading: the common aim (caster -> target), as in the reference cast (actor aim); per-segment unit heading UNRESOLVED.
//! - skill level 1 (AUTHORED, as cast).
use super::{CastInput, CastSkill, EffectMotion, EffectUnit, Scaled};
use crate::map_particles::cast::{self, int, json_of, tsv_rows, Creation, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
use crate::map_particles::diablo::CLASSIC_HZ;
use serde_json::Value;
use std::sync::{Arc, OnceLock};

pub const SKILL: u32 = 38;
/// Lifetime cap of the Charged Bolt initializer (classic ticks; also the path builder's distance input).
pub const LIFETIME_CAP: u32 = 77;
/// High word of the path seed.
pub const PATH_HIGH_SEED: u32 = 666;
/// The 32-entry offset table (D2MOO `getChargedBoltDirOffset`; the last entry is +1). The CPU test checks the full order.
pub const OFFSETS: [i32; 32] = [-1, 0, 1, -1, 0, 1, -1, 0, 1, -1, 0, 1, -1, 0, 1, -1, 0, 1, -1, 0, 1, -1, 0, 1, -1, 0, 1, -1, 0, 1, -1, 1];
/// Eight direction steps (D2MOO `gatDirectionToOffset`), checked in bearing order.
pub const DIRS: [[i32; 2]; 8] = [[1, 0], [1, 1], [0, 1], [-1, 1], [-1, 0], [-1, -1], [0, -1], [1, -1]];
/// Main bearing of each delta class (D2MOO Toward table, `D2UnkPathStrc` field `unk0x00`).
pub const CLASS_BEARING: [usize; 25] = [5, 4, 4, 4, 3, 6, 5, 4, 3, 2, 6, 6, 6, 2, 2, 6, 7, 0, 1, 2, 7, 0, 0, 0, 1];
/// Q12 direction magnitude of an axis / a diagonal step in the movement model.
pub const AXIS_Q12: i64 = 4096;
pub const DIAGONAL_Q12: i64 = 2896;
/// Q16 cell-centre fraction.
pub const CENTRE_Q16: i64 = 32768;
/// Installed particle program (catalogue key check in the CPU test).
pub const PROGRAM: &str = "data/hd/vfx/particles/missiles/charged_bolt/ChragedBolt.particles";

/// 64-bit seed of the classic `SEED_RollRandomNumber`: low * 0x6AC690C5 + high, returns the new low word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seed {
    pub low: u32,
    pub high: u32,
}
impl Seed {
    pub fn roll(&mut self) -> u32 {
        let s = self.low as u64 * 0x6AC6_90C5 + self.high as u64;
        self.low = s as u32;
        self.high = (s >> 32) as u32;
        self.low
    }
}

/// Delta class 0..24 of origin -> target (D2MOO direction classifier): 5 * cx + cy + 12 with cx, cy in -2..=2.
pub fn direction_class(o: [i32; 2], t: [i32; 2]) -> usize {
    let (mut dx, mut dy) = (t[0] - o[0], t[1] - o[1]);
    let (ax, ay) = (dx.abs(), dy.abs());
    if ax < 2 * ay {
        if ay >= 2 * ax {
            if dx < 0 {
                if dy < -1 {
                    return 5;
                }
                return (dy.min(2) + 7) as usize;
            }
            dx &= 1;
        }
    } else if dy >= 0 {
        dy &= 1;
    } else {
        dy = -1;
    }
    let cx = dx.clamp(-2, 2);
    if dy < -1 {
        return (5 * cx + 10) as usize;
    }
    (dy.min(2) + 5 * cx + 12) as usize
}

/// Waypoints of one bolt (D2MOO `PATH_ComputePathChargedBolt`).
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub class: usize,
    pub bearing: usize,
    /// Rolled table indices (low & 31), one per segment.
    pub indices: Vec<u32>,
    /// floor(distance / 2) + 1 points including the start.
    pub points: Vec<[i32; 2]>,
    pub final_seed: Seed,
}
pub fn waypoints(origin: [i32; 2], target: [i32; 2], seed: Seed, distance: u32) -> Path {
    let class = direction_class(origin, target);
    let bearing = CLASS_BEARING[class];
    let mut seed = seed;
    let n = (distance >> 1) as usize;
    let (mut p, mut points, mut indices) = (origin, Vec::with_capacity(n + 1), Vec::with_capacity(n));
    for _ in 0..n {
        points.push(p);
        let i = seed.roll() & 31;
        indices.push(i);
        let d = DIRS[(bearing as i32 + OFFSETS[i as usize]).rem_euclid(8) as usize];
        p = [p[0] + 2 * d[0], p[1] + 2 * d[1]];
    }
    points.push(p);
    Path { class, bearing, indices, points, final_seed: seed }
}

/// Stored velocity (Vel << 8) * 75 / 100 (D2MOO Missiles.cpp:124-150, 2304 for Vel 12).
pub fn charged_bolt_velocity(vel: i32) -> i64 {
    ((vel as i64) << 8) * 75 / 100
}

/// Committed Q16 positions after 0 ..= `updates` path updates and the point index after each.
pub fn inner_positions(origin_cell: [i32; 2], points: &[[i32; 2]], vel: i64, updates: usize) -> Vec<([i64; 2], usize)> {
    let mut x = [origin_cell[0] as i64 * 65536 + CENTRE_Q16, origin_cell[1] as i64 * 65536 + CENTRE_Q16];
    let mut index = 0usize;
    let mut out = Vec::with_capacity(updates + 1);
    out.push((x, index));
    for _ in 0..updates {
        let pt = points[index.min(points.len() - 1)];
        let d = [pt[0] as i64 * 65536 + CENTRE_Q16 - x[0], pt[1] as i64 * 65536 + CENTRE_Q16 - x[1]];
        let mag = if d[0] != 0 && d[1] != 0 { DIAGONAL_Q12 } else { AXIS_Q12 };
        let mut s = d.map(|c| (c.signum() * mag * vel) >> 8);
        if d[0].abs() <= s[0].abs() && d[1].abs() <= s[1].abs() {
            s = d;
            index += 1;
        }
        x = [x[0] + s[0], x[1] + s[1]];
        out.push((x, index));
    }
    out
}

/// Path updates done at missile age `age` s (local owner): outer = floor(age x 25); none before
/// the first outer call, then min(cap, outer + 1).
pub fn updates_at(age: f32, cap: u32) -> usize {
    let outer = (age * CLASSIC_HZ + 0.00001).floor().max(0.0) as usize;
    if outer == 0 { 0 } else { (outer + 1).min(cap as usize) }
}

/// Charged Bolt chain from the installed tables.
#[derive(Clone, Debug, serde::Serialize)]
pub struct ChargedPlan {
    pub skill_name: String,
    pub level: i32,
    /// min(24, par1 + (lvl - 1) * par2).
    pub count: usize,
    pub missile: String,
    pub vel: i32,
    pub stored_vel: i64,
    /// missiles.txt Range (98) before the initializer's cap.
    pub range_frames: i32,
    pub lifetime_ticks: u32,
    pub light: Option<i32>,
    pub entity: String,
    pub program: String,
    pub offset: [f32; 3],
}
impl ChargedPlan {
    /// Missile clock of the PVM instance: the capped lifetime at 25 Hz.
    pub fn missile_frames(&self) -> (f32, f32) {
        (self.lifetime_ticks as f32, CLASSIC_HZ)
    }
    pub fn bundle_key(&self) -> String {
        format!("1152{}", self.missile.to_ascii_lowercase())
    }
}

/// The chain of skill 38 at `level`; `Err` names the first missing link.
pub fn plan(read: Read, level: i32) -> Result<ChargedPlan, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(SKILL as i32)).ok_or("skills.txt has no row 38")?;
    if int(s, "srvdofunc") != Some(17) {
        return Err(format!("skills.txt 38 srvdofunc {:?}, the port covers 17", int(s, "srvdofunc")));
    }
    let calc = s.get("calc1").map(|c| c.trim_matches('"').replace(' ', "")).unwrap_or_default();
    if calc != "min(24,ln12)" {
        return Err(format!("skills.txt 38 calc1 {calc:?}, the port covers min(24,ln12)"));
    }
    let calcs = tsv_rows(&read("data/global/excel/skillcalc.txt")?);
    let ln12 = calcs.iter().find(|r| r.get("code").map(String::as_str) == Some("ln12")).and_then(|r| r.get("*Description")).map(|v| v.replace(' ', "")).unwrap_or_default();
    if ln12 != "par1+(lvl-1)*par2" {
        return Err(format!("skillcalc.txt ln12 {ln12:?}, the port covers par1+(lvl-1)*par2"));
    }
    let (p1, p2) = (int(s, "Param1").unwrap_or(0), int(s, "Param2").unwrap_or(0));
    let count = (p1 + (level - 1) * p2).clamp(0, 24) as usize;
    let missile = s.get("srvmissilea").filter(|v| !v.is_empty()).cloned().ok_or("skills.txt 38 has no srvmissilea")?;
    let missiles = tsv_rows(&read(MISSILES_TXT)?);
    let m = missiles.iter().find(|r| r.get("Missile") == Some(&missile)).ok_or(format!("missiles.txt has no row {missile}"))?;
    let vel = int(m, "Vel").unwrap_or(0) + level * int(m, "VelLev").unwrap_or(0) / 8;
    let range_frames = int(m, "Range").unwrap_or(0);
    let map = json_of(read, MISSILES_JSON)?;
    let entity = map.get(missile.to_ascii_lowercase()).and_then(Value::as_str).ok_or(format!("{MISSILES_JSON} has no entry for {missile}"))?.to_string();
    let entity_path = format!("data/hd/missiles/{entity}.json");
    let def = json_of(read, &entity_path)?;
    let skill_name = s.get("skill").cloned().unwrap_or_default();
    let vfx = crate::map_particles::entity_vfx::resolve_one(
        &def,
        &entity_path,
        (!skill_name.is_empty()).then_some(skill_name.as_str()),
    )?;
    Ok(ChargedPlan {
        skill_name,
        level,
        count,
        missile,
        vel,
        stored_vel: charged_bolt_velocity(vel),
        range_frames,
        lifetime_ticks: (range_frames.max(0) as u32).min(LIFETIME_CAP),
        light: int(m, "Light"),
        entity,
        program: vfx.program,
        offset: vfx.offset,
    })
}

/// HOST POLICY: viewer world -> subtile cell (world / 2, x -> x, z -> y).
pub fn world_cell(w: [f32; 3]) -> [i32; 2] {
    [(w[0] / 2.0).floor() as i32, (w[2] / 2.0).floor() as i32]
}
/// World position of a cell centre at height `y`.
pub fn cell_centre_world(c: [i32; 2], y: f32) -> [f32; 3] {
    [(c[0] as f32 + 0.5) * 2.0, y, (c[1] as f32 + 0.5) * 2.0]
}
/// HOST POLICY: root word of lane `lane` (reference seeds 1/2/3).
pub fn particle_seed(lane: usize) -> u32 {
    lane as u32 + 1
}

/// One bolt: its path and its committed positions after 0 ..= lifetime updates.
#[derive(Clone, Debug)]
pub struct ChargedLane {
    pub lane: usize,
    pub origin_cell: [i32; 2],
    pub target_cell: [i32; 2],
    pub path: Path,
    pub positions: Vec<[i64; 2]>,
    pub lifetime_ticks: u32,
}
impl ChargedLane {
    pub fn new(plan: &ChargedPlan, lane: usize, origin_cell: [i32; 2], target_cell: [i32; 2]) -> Self {
        let seed = Seed { low: (target_cell[0] as u32).wrapping_add(lane as u32), high: PATH_HIGH_SEED };
        let path = waypoints(origin_cell, target_cell, seed, plan.lifetime_ticks);
        let positions = inner_positions(origin_cell, &path.points, plan.stored_vel, plan.lifetime_ticks as usize).into_iter().map(|(p, _)| p).collect();
        Self { lane, origin_cell, target_cell, path, positions, lifetime_ticks: plan.lifetime_ticks }
    }
    /// World displacement from the origin cell centre after `k` updates.
    pub fn offset_after(&self, k: usize) -> [f32; 3] {
        let p = self.positions[k.min(self.positions.len() - 1)];
        let o = self.positions[0];
        [((p[0] - o[0]) as f64 / 65536.0 * 2.0) as f32, 0.0, ((p[1] - o[1]) as f64 / 65536.0 * 2.0) as f32]
    }
    /// At missile age `age` s: (displacement, owner velocity world/s of the current update, moving).
    /// Moving while updates remain (the unit is destroyed after its last update).
    pub fn sample(&self, age: f32) -> ([f32; 3], [f32; 3], bool) {
        let k = updates_at(age, self.lifetime_ticks);
        let s = self.offset_after(k);
        let moving = k < self.lifetime_ticks as usize;
        let v = if k == 0 || !moving {
            [0.0; 3]
        } else {
            let a = self.offset_after(k - 1);
            std::array::from_fn(|j| (s[j] - a[j]) * CLASSIC_HZ)
        };
        (s, v, moving)
    }
    /// Seconds until the unit's last update ([`life_s`]).
    pub fn life_s(&self) -> f32 {
        life_s(self.lifetime_ticks)
    }
}

/// Seconds until a unit's last update (local owner: the updates reach the cap at outer call cap - 1).
pub fn life_s(lifetime_ticks: u32) -> f32 {
    lifetime_ticks.saturating_sub(1) as f32 / CLASSIC_HZ
}

/// All bolts of one cast from `origin` toward `target` (viewer world, HOST POLICY cells).
pub fn lanes(plan: &ChargedPlan, origin: [f32; 3], target: [f32; 3]) -> Vec<ChargedLane> {
    let (o, t) = (world_cell(origin), world_cell(target));
    (0..plan.count).map(|lane| ChargedLane::new(plan, lane, o, t)).collect()
}

/// Installed inputs, classic sources and scope of the cast checks (report header).
pub const CHARGED_SOURCES: &[&str] = &[
    "Charged Bolt",
    "installed skills.txt 38 and skillcalc.txt (bolt count), missiles.txt, missiles.json and charged_bolt HD entity",
    "reference C++ cast suitable for testing, fixed-step motion at 25 Hz, travel speed approved",
    "CPU checks: 60 synthetic paths, offset and direction tables, 459 Q16 positions and 228 actor-local samples",
    "D2MOO 2eef3a65 (MIT) SkillSor.cpp, Path.cpp and D2Seed.h/.cpp (lifetime and seed), Missiles.cpp (velocity)",
    "D2MOO 2eef3a65 (MIT) PathMisc.cpp Charged Bolt path",
];

/// Owner motion of one bolt in the castapi form (`EffectMotion::path` / `speed_at`; the registry impl is a
/// two-line forward once castapi is on main): displacement from the origin cell centre (zero-order 25 Hz),
/// heading = the common aim (reference cast), speed = the current update's step.
#[derive(Clone, Debug)]
pub struct ChargedMotion {
    pub lane: ChargedLane,
    /// Unit floor direction from the origin cell centre toward the target (+Z when they coincide).
    pub aim: [f32; 3],
}
impl ChargedMotion {
    pub fn new(lane: ChargedLane, origin: [f32; 3], target: [f32; 3]) -> Self {
        let (dx, dz) = (target[0] - origin[0], target[2] - origin[2]);
        let n = (dx * dx + dz * dz).sqrt();
        let aim = if n > 1e-6 { [dx / n, 0.0, dz / n] } else { [0.0, 0.0, 1.0] };
        Self { lane, aim }
    }
    pub fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        (self.lane.sample(t.max(0.0)).0, self.aim)
    }
    pub fn speed_at(&self, t: f32) -> f32 {
        let v = self.lane.sample(t.max(0.0)).1;
        (v[0] * v[0] + v[2] * v[2]).sqrt()
    }
}

/// Unit hits of one cast's bolts (SOURCE classic per-update unit test, collide footprint table; 1 hp units).
/// Updates run in time order over all bolts (bolt order inside one update: lane order, HYPOTHESIS). At update `k`
/// a bolt whose cell's footprint (`missile_size`) touches a live unit's footprint hits it. CollideKill removes the
/// bolt. The hit deals 1 damage (AUTHORED), so a 1 hp unit is gone for the later bolts. Result per
/// lane: `(snapshot index, update k)` of its hit, or None (the bolt runs its whole path).
pub fn charged_hits(lanes: &[ChargedLane], units: &[super::units::Target], missile_size: u8) -> Vec<Option<(usize, usize)>> {
    use d2r_game::missile_unit_hit::footprints_touch;
    let mut hp: Vec<i32> = units.iter().map(|u| u.hp).collect();
    let mut out = vec![None; lanes.len()];
    let max = lanes.iter().map(|l| l.lifetime_ticks as usize).max().unwrap_or(0);
    let msize = missile_size.clamp(1, 3);
    for k in 1..=max {
        for (li, lane) in lanes.iter().enumerate() {
            if out[li].is_some() || k > lane.lifetime_ticks as usize || k >= lane.positions.len() {
                continue;
            }
            let cell = lane.positions[k].map(|v| v >> 16);
            if let Some(ui) = (0..units.len()).find(|&i| hp[i] > 0 && footprints_touch(msize, cell, units[i].size, units[i].cell())) {
                hp[ui] -= 1;
                out[li] = Some((ui, k));
            }
        }
    }
    out
}

/// Policy lines of the cast (console + report).
pub fn policies(plan: &ChargedPlan) -> Vec<String> {
    vec![
        format!("creation: srvdofunc 17, {} bolts = min(24, par1 + (lvl - 1) * par2) at level {} (AUTHORED level), one common target, lanes 0..{}", plan.count, plan.level, plan.count),
        format!("path: Charged Bolt port (human-approved travel speed): mode-10 waypoints (D2MOO PATH_ComputePathChargedBolt, seed low = target subtile x + lane, high 666; {} points), integer step {} Q16 x Q12 / 256 clamped to each waypoint centre, local-owner startup, 25 Hz zero-order display; lifetime min(Range {}, 77) = {} ticks", plan.lifetime_ticks / 2 + 1, plan.stored_vel, plan.range_frames, plan.lifetime_ticks),
        "coordinates: HOST POLICY viewer world / 2 = subtile (x -> x, z -> y), caster on its cell centre; the seed uses the target's viewer subtile x (game map origin UNRESOLVED)".into(),
        "particle seeds: HOST POLICY native root word = lane + 1 (reference seeds 1/2/3 on root layers; child streams by the native rule, the reference capture host's child rule differs)".into(),
        format!("program {} at entity offset {:?}; heading = common aim (reference cast); after the last update the program ticks on (hardKillOnDestroy false)", plan.program, plan.offset),
        "unit hits: monster registry snapshot at the cast start (positions frozen, HYPOTHESIS); per update in time order a bolt whose cell touches a live unit (footprints_touch, row Size) hits it, CollideKill ends the bolt at that update; 1 damage at the contact time (AUTHORED); no hit effect (pCltHitFunc 10 visual not ported)".into(),
        "open: arc/glow detail (also open in the reference cast), wall collision UNRESOLVED, per-segment heading UNRESOLVED".into(),
    ]
}

/// Axis speed of the path step in world units / s (stored velocity x 4096 >> 8 Q16 per update, x 2 / 65536 x 25).
pub fn axis_speed(plan: &ChargedPlan) -> f32 {
    ((AXIS_Q12 * plan.stored_vel) >> 8) as f32 / 65536.0 * 2.0 * CLASSIC_HZ
}

/// The castapi registry entry.
pub struct ChargedBolt;
pub static CHARGED_BOLT: ChargedBolt = ChargedBolt;

/// The port's plan (count, lifetime, stored velocity), kept from `plan()` for `spawn()`.
static PLAN: OnceLock<ChargedPlan> = OnceLock::new();
/// missiles.txt `Size` of the bolt row (unit footprint test).
static SIZE: OnceLock<u8> = OnceLock::new();

impl EffectMotion for ChargedMotion {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        ChargedMotion::path(self, t)
    }
    fn speed_at(&self, t: f32) -> f32 {
        ChargedMotion::speed_at(self, t)
    }
    /// The classic per-update unit test on the committed updates.
    fn unit_steps(&self) -> Option<crate::map_particles::hitend::UnitSteps> {
        Some(crate::classfx::charged_bolt_path::unit_steps(&self.lane))
    }
}

impl CastSkill for ChargedBolt {
    fn id(&self) -> u32 {
        SKILL
    }
    fn sources(&self) -> &'static [&'static str] {
        CHARGED_SOURCES
    }
    /// plan refuses srvdofunc 17: the count / lifetime checks through [`plan`], the missile row through
    /// `missile_unit_plan` (program, offset, TrackReleasePoint), the caster overlay through `caster_plan`. Range is the native
    /// lifetime min(Range, 77), so the framework's EffectFlight pack and `missile_frames` use the port's lifetime.
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        // The bolt count at the skill-test rank (D2R_CHARGED_BOLT_RANK38=0: authored level).
        let c = plan(read, crate::classfx::charged_bolt::plan_level().unwrap_or(cast::SKILL_LEVEL))?;
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skills.iter().find(|r| int(r, "*Id") == Some(SKILL as i32)).ok_or("skills.txt has no row 38")?;
        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let m = missiles.iter().find(|r| r.get("Missile") == Some(&c.missile)).ok_or(format!("missiles.txt has no row {}", c.missile))?;
        let map = json_of(read, MISSILES_JSON)?;
        let mut p = cast::missile_unit_plan(read, &map, m, SKILL, &c.skill_name, Creation::Single, 0)?;
        if !p.program.eq_ignore_ascii_case(&c.program) {
            return Err(format!("unit program {} differs from the source-skill pick {}", p.program, c.program));
        }
        p.range_frames = c.lifetime_ticks as f32;
        p.caster = cast::caster_plan(read, s)?;
        crate::classfx::charged_bolt_hit::plan_overlay(read, &mut p); // ProgOverlay sub-plan (D2R_CHARGED_BOLT_HIT38=0 off)
        let _ = SIZE.set(int(m, "Size").unwrap_or(0).clamp(0, 255) as u8);
        let _ = PLAN.set(c);
        Ok(p)
    }
    /// The ProgOverlay sub packs on the approved stationary impact host.
    fn pack_host(&self, plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
        crate::classfx::charged_bolt_hit::pack_host(plan)
    }
    /// One unit per bolt from the caster's cell centre, each on its own waypoint path (zero-order 25 Hz motion);
    /// the program ticks on after the last update (no hide, isRunning untouched).
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        let Some(c) = PLAN.get() else { return Some(Err("Charged Bolt plan not loaded".into())) };
        let anchor = cell_centre_world(world_cell(cast.origin), cast.origin[1]);
        let policies = policies(c);
        let mut lanes = lanes(c, cast.origin, cast.target);
        // Classic barrier stop of each bolt on the plan grid (D2R_CHARGED_BOLT_WALL38=0 off).
        crate::classfx::charged_bolt_path::wall_stops(&mut lanes, SIZE.get().copied().unwrap_or(1));
        // Unit hits: the generic hitend per-tick test on the drawn path (live registry) once it owns 38; until
        // then this lane's per-update solve on the cast-start snapshot.
        let targets = if super::units::charged_owned_here() { super::units::live_targets() } else { Vec::new() };
        let hits = charged_hits(&lanes, &targets, SIZE.get().copied().unwrap_or(1));
        let release = cast.release.time.max(0.0);
        for hit in &hits {
            if let Some((ui, k)) = hit {
                super::units::schedule_damage(release + life_s(*k as u32), targets[*ui].id, &plan.skill_name, Some(&plan.missile));
            }
        }
        let scale = plan.programs.first().map_or(1.0, |v| v.scale);
        let units = lanes
            .into_iter()
            .zip(hits)
            .map(|(mut lane, hit)| {
                if let Some((_, k)) = hit {
                    // CollideKill: the bolt's last update is the contact update.
                    lane.lifetime_ticks = k as u32;
                }
                let n = lane.lane;
                let life_s = lane.life_s();
                let motion = crate::classfx::charged_bolt_path::motion(lane, anchor, cast.target, c.stored_vel);
                let motion: Arc<dyn EffectMotion> = if scale == 1.0 { motion } else { Arc::new(Scaled { inner: motion, scale }) };
                EffectUnit {
                    missile: None,
                    program: plan.program.clone(),
                    anchor,
                    delay_s: cast.release.time.max(0.0),
                    life_s,
                    offset: plan.offset,
                    track: None,
                    missile_frames: Some(c.missile_frames()),
                    // Per-segment unit heading (D2R_CHARGED_BOLT_HEADING38=0: common aim).
                    motion,
                    running_for_life: false,
                    hide_at_end: false,
                    light: true,
                    label: format!("{} {n}", plan.skill_name),
                    policies: if n == 0 { policies.clone() } else { Vec::new() },
                    host_ints: Vec::new(),
                    seed: Some(n as u32 + 1),
                    model_missile: false,
                }
            })
            .collect();
        Some(Ok(units))
    }
}

#[cfg(test)]
#[path = "chargedbolt_fixtures.rs"]
mod fixtures;

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    #[test]
    fn tables_equal_the_fixture_tables() {
        compare_tables(&reference());
    }

    fn compare_tables(cases: &Cases) {
        assert_eq!(OFFSETS, cases.offsets);
        assert_eq!(DIRS, cases.directions);
        let n = |v: i32| OFFSETS.iter().filter(|o| **o == v).count();
        assert_eq!((n(-1), n(0), n(1)), (11, 10, 11));
    }

    #[test]
    fn sixty_classic_path_cases() {
        compare_paths(&reference());
    }

    fn compare_paths(cases: &Cases) {
        assert_eq!(cases.paths.len(), 60);
        for (i, (o, t, lane, dist, class, bearing, indices, points, fin)) in cases.paths.iter().enumerate() {
            assert_eq!(indices.len(), (*dist / 2) as usize);
            assert_eq!(points.len(), indices.len() + 1);
            let seed = Seed { low: t[0] as u32 + lane, high: PATH_HIGH_SEED };
            let p = waypoints(*o, *t, seed, *dist);
            assert_eq!(p.class, *class, "case {i} class");
            assert_eq!(p.bearing, *bearing, "case {i} bearing");
            assert_eq!(&p.indices, indices, "case {i} indices");
            assert_eq!(&p.points, points, "case {i} points");
            assert_eq!([p.final_seed.low, p.final_seed.high], *fin, "case {i} final seed");
        }
    }

    #[test]
    fn classes_of_all_directions_are_in_range() {
        for dx in -40..=40 {
            for dy in -40..=40 {
                if (dx, dy) != (0, 0) {
                    let c = direction_class([100, 100], [100 + dx, 100 + dy]);
                    assert!(c < 25, "{dx},{dy} -> {c}");
                }
            }
        }
        // Axis and diagonal aims point along their own bearing.
        for (b, d) in DIRS.iter().enumerate() {
            assert_eq!(CLASS_BEARING[direction_class([0, 0], [20 * d[0], 20 * d[1]])], b, "bearing {b}");
        }
    }

    /// Fixed subtile coordinates isolate the path from the unresolved viewer origin.
    fn fixture_lane(lane: usize) -> ChargedLane {
        let plan = ChargedPlan { skill_name: "Charged Bolt".into(), level: 1, count: 3, missile: "chargedbolt".into(), vel: 12, stored_vel: charged_bolt_velocity(12), range_frames: 98, lifetime_ticks: 77, light: Some(3), entity: "charged_bolt".into(), program: PROGRAM.into(), offset: [0.0, -0.25, 0.0] };
        ChargedLane::new(&plan, lane, [128, 96], [148, 96])
    }

    #[test]
    fn four_hundred_fifty_nine_committed_positions() {
        compare_traces(&reference());
    }

    fn compare_traces(cases: &Cases) {
        assert_eq!(charged_bolt_velocity(12), 2304);
        assert_eq!(cases.traces.len(), 6);
        let mut n = 0;
        for (lane, local, rows) in &cases.traces {
            assert_eq!(rows.len(), if *local { 76 } else { 77 });
            let l = fixture_lane(*lane as usize);
            let inner = inner_positions([128, 96], &l.path.points, 2304, 77);
            assert_eq!(inner[0].0, cases.origin);
            for (outer, x, y, index) in rows.iter() {
                // Remote owner: one update per outer call; local owner: the first call makes two (zero-motion point
                // consumption + the first step), later calls one.
                let k = if *local { *outer as usize + 1 } else { *outer as usize };
                assert_eq!(inner[k].0, [*x, *y], "lane {lane} local {local} outer {outer}");
                assert_eq!(inner[k].1, *index, "lane {lane} local {local} outer {outer} index");
                n += 1;
            }
        }
        assert_eq!(n, 459);
    }

    #[test]
    fn two_hundred_twenty_eight_actor_local_positions() {
        compare_motion(&reference());
    }

    fn compare_motion(cases: &Cases) {
        assert_eq!(cases.motion.len(), 228);
        let lanes: Vec<_> = (0..3).map(fixture_lane).collect();
        for (lane, tick, lx, lz) in &cases.motion {
            let (s, _, _) = lanes[*lane as usize].sample(*tick as f32 / 25.0);
            // Rotate the axis-X cast into actor-local forward-Z: (-z, x).
            let (ex, ez) = (-s[2] as f64, s[0] as f64);
            assert!((ex - lx).abs() < 1e-6 && (ez - lz).abs() < 1e-6, "lane {lane} tick {tick}: ({ex}, {ez}) vs ({lx}, {lz})");
        }
    }

    #[test]
    #[ignore = "requires D2R_CHARGED_BOLT_CASES pointing to the complete recorded comparison JSON"]
    fn recorded_path_and_motion_comparison() {
        let path = std::env::var_os("D2R_CHARGED_BOLT_CASES").expect("set D2R_CHARGED_BOLT_CASES");
        let bytes = std::fs::read(path).expect("read Charged Bolt comparison JSON");
        let saved: Cases = serde_json::from_slice(&bytes).expect("decode Charged Bolt comparison JSON");

        // Require the entire ordered input, including both owners and the original decimal centres.
        let expected = reference();
        assert_eq!(saved.offsets, expected.offsets);
        assert_eq!(saved.directions, expected.directions);
        assert_eq!(saved.paths, expected.paths);
        assert_eq!(saved.origin, expected.origin);
        assert_eq!(saved.traces, expected.traces);
        assert_eq!(saved.motion.len(), expected.motion.len());
        for (&(lane, tick, x, z), &(l, t, ex, ez)) in saved.motion.iter().zip(&expected.motion) {
            assert_eq!((lane, tick), (l, t));
            assert_eq!([x.to_bits(), z.to_bits()], [ex.to_bits(), ez.to_bits()], "lane {lane} tick {tick}");
        }
        compare_tables(&saved);
        compare_paths(&saved);
        compare_traces(&saved);
        compare_motion(&saved);
    }

    #[test]
    fn bolts_hit_live_units_once() {
        use super::super::units::Target;
        let plan = ChargedPlan { skill_name: "Charged Bolt".into(), level: 1, count: 3, missile: "chargedbolt".into(), vel: 12, stored_vel: charged_bolt_velocity(12), range_frames: 98, lifetime_ticks: 77, light: Some(3), entity: "charged_bolt".into(), program: PROGRAM.into(), offset: [0.0, -0.25, 0.0] };
        let lanes = lanes(&plan, [1.0, 0.0, 1.0], [1.0, 0.0, 41.0]);
        // One 1 hp unit 6 sub-tiles ahead on the aim line: exactly one bolt hits it, the others pass.
        let u = vec![Target { id: 1, pos: [1.0, 0.0, 13.0], size: 2, hp: 1 }];
        let hits = charged_hits(&lanes, &u, 1);
        assert_eq!(hits.iter().filter(|h| h.is_some()).count(), 1, "{hits:?}");
        let (ui, k) = hits.iter().flatten().next().copied().unwrap();
        assert_eq!(ui, 0);
        assert!(k >= 1 && k <= 77);
        // With 5 hp it takes one hit per bolt that reaches it (at most the bolt count).
        let u5 = vec![Target { hp: 5, ..u[0].clone() }];
        assert!(charged_hits(&lanes, &u5, 1).iter().flatten().count() >= 1);
        // Nothing on the paths: no hit.
        let far = vec![Target { pos: [201.0, 0.0, 1.0], ..u[0].clone() }];
        assert!(charged_hits(&lanes, &far, 1).iter().all(|h| h.is_none()));
    }

    #[test]
    fn startup_and_life() {
        assert_eq!(updates_at(0.0, 77), 0);
        assert_eq!(updates_at(0.039, 77), 0);
        assert_eq!(updates_at(0.04, 77), 2);
        assert_eq!(updates_at(3.04, 77), 77);
        assert_eq!(updates_at(9.0, 77), 77);
        let l = fixture_lane(0);
        assert!(l.sample(3.0).2 && !l.sample(3.04).2);
        assert_eq!(l.life_s(), 76.0 / 25.0);
        // Lane 0 reaches (56, 4) HD at update 75, then takes two (+26064, -26064) Q16 steps.
        let e = l.offset_after(77);
        assert_eq!((e[0], e[2].abs()), (57.5908203125, 2.4091796875));
    }

    #[test]
    fn registry_motion_form() {
        let m = ChargedMotion::new(fixture_lane(0), [257.0, 0.0, 193.0], [297.0, 0.0, 193.0]);
        assert_eq!(m.aim, [1.0, 0.0, 0.0]);
        assert_eq!(m.path(0.0).0, [0.0; 3]);
        assert_eq!(m.speed_at(0.0), 0.0);
        // Zero-order hold: constant inside one 25 Hz step.
        assert_eq!(m.path(0.81).0, m.path(0.83).0);
        let e = m.path(10.0).0;
        assert_eq!((e[0], e[2].abs()), (57.5908203125, 2.4091796875));
        assert_eq!(m.speed_at(10.0), 0.0);
        // An unclamped step: axis 28.125 world/s or diagonal 2 x 26064 / 65536 x 25 x sqrt 2.
        let s = m.speed_at(0.08);
        assert!((s - 28.125).abs() < 1e-4 || (s - 26064.0 / 65536.0 * 50.0 * std::f32::consts::SQRT_2).abs() < 1e-3, "{s}");
        assert_eq!(ChargedMotion::new(fixture_lane(0), [1.0; 3], [1.0; 3]).aim, [0.0, 0.0, 1.0]);
    }

    #[test]
    fn host_cells_and_seed_policy() {
        assert_eq!(world_cell([257.0, 3.0, 193.9]), [128, 96]);
        assert_eq!(world_cell([-0.5, 0.0, 0.0]), [-1, 0]);
        assert_eq!(cell_centre_world([128, 96], 1.0), [257.0, 1.0, 193.0]);
        assert_eq!((0..3).map(particle_seed).collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn plan_from_the_tables() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        let p = plan(&read, 1).unwrap();
        assert_eq!((p.count, p.vel, p.stored_vel, p.range_frames, p.lifetime_ticks), (3, 12, 2304, 98, 77));
        assert!(p.program.eq_ignore_ascii_case(PROGRAM), "{}", p.program);
        assert_eq!(p.offset, [0.0, -0.25, 0.0]);
        assert_eq!(plan(&read, 4).unwrap().count, 6);
        assert_eq!(plan(&read, 22).unwrap().count, 24);
        assert_eq!(plan(&read, 30).unwrap().count, 24);
        assert_eq!(axis_speed(&p), 28.125);
    }

    /// The registry plan (what the framework packs and binds): program, native lifetime as Range, caster overlay.
    #[test]
    fn registry_plan_from_the_tables() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        let p = CHARGED_BOLT.plan(&read).unwrap();
        assert!(p.program.eq_ignore_ascii_case(PROGRAM), "{}", p.program);
        assert_eq!((p.missile.as_str(), p.vel, p.range_frames, p.offset), ("chargedbolt", 12, 77.0, [0.0, -0.25, 0.0]));
        assert_eq!(p.speed_world_per_s, axis_speed(PLAN.get().unwrap()));
        assert!(p.caster.as_ref().is_some_and(|c| c.overlay == "light_cast_1"), "{:?}", p.caster);
        assert!(super::super::lookup_skill(38).is_some_and(|k| k.id() == 38));
    }

    #[test]
    fn plan_resolves_uniform_scale_entity_via_entity_vfx() {
        let skills = b"skill\t*Id\tsrvdofunc\tcalc1\tParam1\tParam2\tsrvmissilea\nCharged Bolt\t38\t17\tmin(24,ln12)\t3\t1\tchargedbolt\n".to_vec();
        let calcs = b"code\t*Description\nln12\tpar1 + (lvl - 1) * par2\n".to_vec();
        let missiles = b"Missile\tVel\tVelLev\tRange\tLight\nchargedbolt\t12\t0\t98\t3\n".to_vec();
        let map = serde_json::to_vec(&serde_json::json!({ "chargedbolt": "charged_bolt" })).unwrap();
        let entity = serde_json::to_vec(&serde_json::json!({
            "entities": [{
                "name": "bolt",
                "components": [
                    { "type": "VfxDefinitionComponent", "filename": PROGRAM },
                    { "type": "TransformDefinitionComponent", "position": { "x": 0.0, "y": -0.25, "z": 0.0 }, "scale": { "x": 1.25, "y": 1.25, "z": 1.25 } }
                ]
            }]
        })).unwrap();
        let read = |rel: &str| match rel {
            SKILLS_TXT => Ok(skills.clone()),
            "data/global/excel/skillcalc.txt" => Ok(calcs.clone()),
            MISSILES_TXT => Ok(missiles.clone()),
            MISSILES_JSON => Ok(map.clone()),
            "data/hd/missiles/charged_bolt.json" => Ok(entity.clone()),
            _ => Err(format!("missing {rel}")),
        };
        let p = plan(&read, 1).unwrap();
        assert_eq!(p.program, PROGRAM);
        assert_eq!(p.offset, [0.0, -0.25, 0.0]);
    }
}
