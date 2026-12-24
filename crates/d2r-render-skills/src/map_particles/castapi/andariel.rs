//! Andariel's client-only death control `andycontrol0` (installed missiles.txt row 307, pCltDoFunc 29) in
//! the connected client: the column fire, the ground fire bases, the firewall makers and the falling ceiling debris.
//!
//! Rows from the installed missiles.txt / missiles.json. The control lives Range 350 client frames (40 ms each) at
//! Andariel's death position and, per frame `f`:
//! - f > 10: `min(7n, 8)` `andycolumnfire` (CltSubMissile1 of `andycolumnfirebase`) at the control, each at a random
//!   offset `rand(7n) - 7n/2` per axis in 1/32 subtile (the path offset fields take `value << 11`), then `rand(CltParam2)`
//!   (Z velocity, not used by the HD program); the intensity `n` rises 1 -> 17, holds 12, falls to 1 in the last 50
//!   frames. On even frames one `andycolumnfirebase` (n < 3: at the centre when f % 16 == 0; else at
//!   `rand(s) - s/2` subtiles, s = 2 / 3 / 4 for n < 6 / < 9 / >= 9). At f == 315 instead of the base: the base row's
//!   ProgSound `andariel_fire_end`.
//! - f % CltParam1 (25) == 0: an `andyfirewallmaker` heading to `rand(41) - 20` subtiles per axis (both 0: x =
//!   rand(19) + 1); it drops `andyfirewall` when its path flag 8 is set.
//! - f == 90: the camera shake (`andariel::death_shake`, armed by the client hook).
//! - 116 <= f <= 314: `andyfallingdebris1..3` (row `1 + rand(3)`): 201..224 two per frame within 6 subtiles, else one
//!   every 4th frame within 20; position `rand(2r + 1) - r` per axis inside the disc, at most 4 tries. The debris falls
//!   for its Range 8 frames; its client hit function 19 then starts CltHitSubMissile1/2 `andydebrisexplosion1` (vanish)
//!   and `andydebrisexplosion5` (remain), both with TravelSound `andariel_rock_1`.
//! All randoms come from the control's own seed (D2 LCG `lo * 0x6ac690c5 + hi`).
//!
//! UNRESOLVED (marked, not invented): the seed origin of a client-only missile (here FNV-1a of the unit id), the room /
//! collision test of the debris positions (every in-disc try is accepted), the firewall
//! maker's retarget every CltParam1 = 4 frames (straight flight here) and its path flag 8 (HYPOTHESIS: a new subtile),
//! the column fire's Z motion (the HD program draws at the ground anchor).
//!
//! The game server owns her death; the client hook (d2r-client `play/andariel_death.rs`) pushes the confirmed
//! death. `D2R_ANDARIEL_FX=0` turns these effects off.

use super::{Fixed, Straight, EffectUnit};
use crate::map_particles::cast::{hd_missile, int, json_of, tsv_rows, Creation, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT};
use crate::map_particles::diablo::{classic_subtiles_per_frame, CLASSIC_HZ};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const OFF_ENV: &str = "D2R_ANDARIEL_FX";
pub const PACK_KEY_BASE: u32 = 0x1208_A000;
/// Installed `andycontrol0`: Range, CltParam1 (firewall maker period).
pub const CONTROL_RANGE: u32 = 350;
pub const MAKER_PERIOD: u32 = 25;
/// `andycolumnfire` CltParam2 (Z velocity max): consumed from the seed per column.
const COLUMN_ZVEL: u32 = 6;
pub const FIRE_END_FRAME: u32 = 315;

pub fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

/// The rows whose HD programs are packed at start, in key order.
pub const ROWS: [&str; 9] = [
    "andycolumnfirebase",
    "andycolumnfire",
    "andyfirewallmaker",
    "andyfirewall",
    "andyfallingdebris1",
    "andyfallingdebris2",
    "andyfallingdebris3",
    "andydebrisexplosion1",
    "andydebrisexplosion5",
];

/// D2 client missile seed (`[m+0x28]` low, `[m+0x2c]` carry).
#[derive(Clone, Copy, Debug)]
pub struct Seed {
    lo: u32,
    hi: u32,
}

impl Seed {
    pub fn new(lo: u32) -> Self {
        Self { lo, hi: 666 }
    }
    fn next(&mut self) -> u32 {
        let v = u64::from(self.lo) * 0x6ac6_90c5 + u64::from(self.hi);
        self.lo = v as u32;
        self.hi = (v >> 32) as u32;
        self.lo
    }
    /// `rand(n)`: mask for a power of two, else the remainder (as the inlined client code).
    pub fn rand(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let v = self.next();
        if n & (n - 1) == 0 { v & (n - 1) } else { v % n }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    ColumnFireBase,
    ColumnFire,
    /// Heading in subtiles.
    FirewallMaker { dx: i32, dy: i32 },
    /// 1..=3
    FallingDebris(u8),
}

/// One sub-missile of the control: client frame, offset from the control in subtiles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spawn {
    pub kind: Kind,
    pub frame: u32,
    pub offset: [f32; 2],
}

/// A sound the schedule starts: client frame, sounds.txt row, offset from the control in subtiles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cue {
    pub frame: u32,
    pub sound: &'static str,
    pub offset: [f32; 2],
}

/// Intensity `n` of frame `f` (do-function 29).
pub fn intensity(f: u32, range: u32) -> u32 {
    let f = f as i32;
    let range = range as i32;
    let n = if f < 30 {
        1
    } else if f < 85 {
        (f - 15) / 4
    } else if f < range - 50 {
        12
    } else if f < range {
        12 - (f - (range - 50)) / 4
    } else {
        1
    };
    n.max(0) as u32
}

/// `rand(s) - s/2` (C division toward zero).
fn spread(seed: &mut Seed, s: u32) -> i32 {
    seed.rand(s) as i32 - (s as i32) / 2
}

/// The whole client schedule of one control (pure; same seed, same result).
pub fn schedule(seed_word: u32) -> (Vec<Spawn>, Vec<Cue>) {
    let mut seed = Seed::new(seed_word);
    let mut spawns = Vec::new();
    let mut cues = Vec::new();
    for f in 0..CONTROL_RANGE {
        if f > 10 {
            let n = intensity(f, CONTROL_RANGE);
            let s = 7 * n;
            for _ in 0..s.min(8) {
                let dx = spread(&mut seed, s);
                let dy = spread(&mut seed, s);
                let _z_velocity = seed.rand(COLUMN_ZVEL);
                spawns.push(Spawn { kind: Kind::ColumnFire, frame: f, offset: [dx as f32 / 32.0, dy as f32 / 32.0] });
            }
            if f == FIRE_END_FRAME {
                cues.push(Cue { frame: f, sound: "andariel_fire_end", offset: [0.0; 2] });
            } else if f % 2 == 0 {
                if n < 3 {
                    if f % 16 == 0 {
                        spawns.push(Spawn { kind: Kind::ColumnFireBase, frame: f, offset: [0.0; 2] });
                    }
                } else {
                    let s = if n < 6 { 2 } else if n < 9 { 3 } else { 4 };
                    let dx = spread(&mut seed, s);
                    let dy = spread(&mut seed, s);
                    spawns.push(Spawn { kind: Kind::ColumnFireBase, frame: f, offset: [dx as f32, dy as f32] });
                }
            }
        }
        if f % MAKER_PERIOD == 0 {
            let mut dx = seed.rand(41) as i32 - 20;
            let dy = seed.rand(41) as i32 - 20;
            if dx == 0 && dy == 0 {
                dx = seed.rand(19) as i32 + 1;
            }
            spawns.push(Spawn { kind: Kind::FirewallMaker { dx, dy }, frame: f, offset: [0.0; 2] });
        }
        if (116..=314).contains(&f) {
            let (count, r) = if (201..=224).contains(&f) {
                (2, 6)
            } else if f % 4 == 0 {
                (1, 20)
            } else {
                (0, 0)
            };
            for _ in 0..count {
                let row = 1 + seed.rand(3) as u8;
                for _try in 0..4 {
                    let dx = seed.rand(2 * r + 1) as i32 - r as i32;
                    let dy = seed.rand(2 * r + 1) as i32 - r as i32;
                    if dx * dx + dy * dy <= (r * r) as i32 {
                        spawns.push(Spawn { kind: Kind::FallingDebris(row), frame: f, offset: [dx as f32, dy as f32] });
                        break;
                    }
                }
            }
        }
    }
    (spawns, cues)
}

/// The debris Range: the hit (vanish + remain chunks, `andariel_rock_1`) comes this many frames after the spawn.
pub const DEBRIS_FALL_FRAMES: u32 = 8;

/// Sound cues of the debris hits (two explosion rows, each with TravelSound `andariel_rock_1`).
pub fn debris_cues(spawns: &[Spawn]) -> Vec<Cue> {
    let mut out = Vec::new();
    for s in spawns {
        if let Kind::FallingDebris(_) = s.kind {
            for _ in 0..2 {
                out.push(Cue { frame: s.frame + DEBRIS_FALL_FRAMES, sound: "andariel_rock_1", offset: s.offset });
            }
        }
    }
    out
}

/// The default `.particles` entity of a row's HD missile (no or an empty UnitSourceSkillFilter).
fn row_program(read: Read, map: &Value, missile: &str) -> Result<(String, String, [f32; 3]), String> {
    let entity = hd_missile(map, missile).ok_or_else(|| format!("{MISSILES_JSON} has no entry for {missile}"))?;
    let path = format!("data/hd/missiles/{entity}.json");
    let def = json_of(read, &path)?;
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        let of = |t: &str| comps.iter().find(|c| c["type"] == t).copied();
        let Some(file) = of("VfxDefinitionComponent").and_then(|c| c["filename"].as_str()).filter(|f| !f.is_empty()) else { continue };
        if of("UnitSourceSkillFilterComponent").and_then(|c| c["sourceSkill"].as_str()).is_some_and(|s| !s.is_empty()) {
            continue;
        }
        let t = of("TransformDefinitionComponent");
        let offset = t.map_or([0.0; 3], |t| ["x", "y", "z"].map(|c| t["position"][c].as_f64().unwrap_or(0.) as f32));
        return Ok((entity, file.to_string(), offset));
    }
    Err(format!("{path}: no default particle program for {missile}"))
}

pub(super) fn row_plan(read: Read, map: &Value, m: &BTreeMap<String, String>, key: u32) -> Result<MissilePlan, String> {
    let missile = m.get("Missile").cloned().unwrap_or_default();
    let vel = int(m, "Vel").unwrap_or(0);
    let sub = if vel > 0 { classic_subtiles_per_frame(vel) } else { 0.0 };
    let (entity, program, offset) = row_program(read, map, &missile)?;
    Ok(MissilePlan {
        skill: key,
        skill_name: missile.clone(),
        creation: Creation::Single,
        missile,
        vel,
        subtiles_per_frame: sub,
        speed_world_per_s: sub * 2.0 * CLASSIC_HZ,
        range_frames: int(m, "Range").filter(|r| *r > 0).unwrap_or(25) as f32,
        accel: int(m, "Accel").unwrap_or(0),
        light: int(m, "Light"),
        explosion: None,
        always_explode: false,
        entity,
        program,
        offset,
        programs: Vec::new(),
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    })
}

/// The packed plans (bound into the session catalogue at start, as `trap::pack_plans`).
pub fn plans(read: Read) -> Result<Vec<MissilePlan>, String> {
    let rows = tsv_rows(&read(MISSILES_TXT)?);
    let map = json_of(read, MISSILES_JSON)?;
    ROWS
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let m = rows
                .iter()
                .find(|r| r.get("Missile").is_some_and(|v| v.eq_ignore_ascii_case(name)))
                .ok_or_else(|| format!("{MISSILES_TXT} has no row {name}"))?;
            row_plan(read, &map, m, PACK_KEY_BASE + i as u32)
        })
        .collect()
}

pub fn pack_plans(read: Read) -> Vec<(u32, Result<MissilePlan, String>)> {
    if !on() {
        return Vec::new();
    }
    match plans(read) {
        Ok(plans) => plans.into_iter().map(|p| (p.skill, Ok(p))).collect(),
        Err(e) => vec![(PACK_KEY_BASE, Err(e))],
    }
}

/// A confirmed death pushed by the client hook.
#[derive(Clone, Copy, Debug)]
pub struct Death {
    pub monster: u32,
    pub seed: u32,
}

static QUEUE: Mutex<Vec<Death>> = Mutex::new(Vec::new());

/// The units of one running control, released when their client frame comes.
struct Active {
    start: std::time::Instant,
    units: Vec<(f32, EffectUnit)>,
    next: usize,
    label: String,
}

static ACTIVE: Mutex<Vec<Active>> = Mutex::new(Vec::new());
static PLANS: Mutex<Option<Result<Arc<Vec<MissilePlan>>, String>>> = Mutex::new(None);

pub fn push_death(d: Death) {
    if on() {
        QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push(d);
    }
}

/// The falling ceiling chunks (`andyfallingdebris1..3` -> `ceiling_chunk_fall_01..03`): one `Diablo_Standard_Mesh.pkma`
/// renderer with `General.Mesh` = `lit_mesh/andyfallingdebris/andyfallingdebrisN.model` (installed as `_lod0`). The
/// packer has no Standard adapter and drew them as flat white chunks (andy GPU run 4); they take the
/// standard-body model route (the model's own ALB / NRM / ORM) like the Druid / Assassin Standard bodies.
/// The `_03` program's installed file name is spelled `celing_`. Off switch: `D2R_ANDY_STANDARD=0`.
pub const STANDARD_PROGRAMS: [&str; 3] = [
    "data/hd/vfx/particles/missiles/ceiling_chunk_fall_01/ceiling_chunk_fall_01.particles",
    "data/hd/vfx/particles/missiles/ceiling_chunk_fall_02/ceiling_chunk_fall_02.particles",
    "data/hd/vfx/particles/missiles/ceiling_chunk_fall_03/celing_chunk_fall_03.particles",
];

pub fn standard_routed(source: &str) -> bool {
    on()
        && std::env::var("D2R_ANDY_STANDARD").map_or(true, |v| v.trim() != "0")
        && STANDARD_PROGRAMS.iter().any(|p| p.eq_ignore_ascii_case(source))
}

/// The debris shatter programs a landed chunk starts (`andydebrisexplosion1` -> `ceiling_chunk_vanish_01`,
/// `andydebrisexplosion5` -> `ceiling_chunk_remain_03`): animated `Diablo_Default_Mesh.pkma` rock meshes with `Lit` set and
/// the original `Lit.NormalMap` / `Lit.RoughMetalMap` (`act1_caves_rocks_rocks01_NRM` / `_ORM`). Without the lit
/// permutation they drew as unlit light-grey albedo (andy GPU runs 4 and 5). They take the same original-shader
/// `POPCORN_LIGHTING=1` binding as the lit Necro / Druid meshes (`default_mesh::bind_lit_surface`).
/// Off switch: `D2R_ANDY_LIT=0`.
pub const LIT_PROGRAMS: [&str; 2] = [
    "data/hd/vfx/particles/missiles/ceiling_chunk_vanish_01/ceilingChunk_vanish.particles",
    "data/hd/vfx/particles/missiles/ceiling_chunk_remain_01/ceiling_chunk_remain.particles",
];

pub fn lit_on() -> bool {
    on() && std::env::var("D2R_ANDY_LIT").map_or(true, |v| v.trim() != "0")
}

pub fn lit_debris(source: &str) -> bool {
    lit_on() && LIT_PROGRAMS.iter().any(|p| p.eq_ignore_ascii_case(source))
}

/// Cast-entry key token: the debris model route and the lit shatter meshes change the packed bytes of those programs.
pub fn params() -> &'static str {
    let standard = on() && std::env::var("D2R_ANDY_STANDARD").map_or(true, |v| v.trim() != "0");
    match (standard, lit_on()) {
        (true, true) => " andy-debris",
        (true, false) => " andy-standard",
        (false, true) => " andy-lit",
        (false, false) => "",
    }
}

/// Seed word of a client-only control: FNV-1a32 of the server unit id (HOST POLICY; the original origin is UNRESOLVED).
pub fn seed_of(monster: u32) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in monster.to_le_bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

pub(super) fn server_pose(id: u32) -> Option<[f32; 3]> {
    crate::map_external_units::with_external_units(|s| {
        s.iter()
            .filter_map(|(k, u)| crate::world_frame::server_unit(k).filter(|(sid, _)| *sid == id).map(|(_, g)| (g, u.pos)))
            .max_by_key(|(g, _)| *g)
            .map(|(_, p)| p)
    })
}

pub(super) fn fixed_unit(plan: &MissilePlan, anchor: [f32; 3], label: String) -> EffectUnit {
    let range_s = (plan.range_frames / CLASSIC_HZ).max(0.04);
    EffectUnit {
        missile: None,
        program: plan.program.clone(),
        anchor,
        delay_s: 0.0,
        life_s: range_s,
        offset: plan.offset,
        track: None,
        missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
        motion: Arc::new(Fixed { dir: [1.0, 0.0, 0.0] }),
        running_for_life: false,
        hide_at_end: false,
        light: plan.light.is_some(),
        label,
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    }
}

/// Every unit of one control at `origin` (world), each with its release time (s from the death).
fn units(plans: &[MissilePlan], origin: [f32; 3], seed: u32, label: &str) -> Vec<(f32, EffectUnit)> {
    let at = |o: [f32; 2]| [origin[0] + o[0] * 2.0, origin[1], origin[2] + o[1] * 2.0];
    let t = |f: u32| f as f32 / CLASSIC_HZ;
    let (spawns, _) = schedule(seed);
    let mut out = Vec::new();
    for s in &spawns {
        match s.kind {
            Kind::ColumnFire => out.push((t(s.frame), fixed_unit(&plans[1], at(s.offset), format!("{label} andycolumnfire")))),
            Kind::ColumnFireBase => out.push((t(s.frame), fixed_unit(&plans[0], at(s.offset), format!("{label} andycolumnfirebase")))),
            Kind::FallingDebris(row) => {
                let i = 3 + usize::from(row.clamp(1, 3));
                out.push((t(s.frame), fixed_unit(&plans[i], at(s.offset), format!("{label} andyfallingdebris{row}"))));
                let hit = s.frame + DEBRIS_FALL_FRAMES;
                out.push((t(hit), fixed_unit(&plans[7], at(s.offset), format!("{label} andydebrisexplosion1"))));
                out.push((t(hit), fixed_unit(&plans[8], at(s.offset), format!("{label} andydebrisexplosion5"))));
            }
            Kind::FirewallMaker { dx, dy } => {
                let maker = &plans[2];
                let len = ((dx * dx + dy * dy) as f32).sqrt().max(1e-3);
                let dir = [dx as f32 / len, dy as f32 / len];
                let range = maker.range_frames as u32;
                let mut unit = fixed_unit(maker, at(s.offset), format!("{label} andyfirewallmaker"));
                let range_s = maker.range_frames / CLASSIC_HZ;
                unit.motion = Arc::new(Straight { dir: [dir[0], 0.0, dir[1]], speed: maker.speed_world_per_s, range_s });
                out.push((t(s.frame), unit));
                // HYPOTHESIS: path flag 8 = the maker entered a new subtile; it drops one `andyfirewall` there.
                let mut cell = (0i32, 0i32);
                for k in 1..=range {
                    let d = maker.subtiles_per_frame * k as f32;
                    let p = [dir[0] * d, dir[1] * d];
                    let c = (p[0].floor() as i32, p[1].floor() as i32);
                    if c != cell {
                        cell = c;
                        out.push((t(s.frame + k), fixed_unit(&plans[3], at(p), format!("{label} andyfirewall"))));
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

fn death_plans(read: Read) -> Result<Arc<Vec<MissilePlan>>, String> {
    let mut g = PLANS.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(|| plans(read).map(Arc::new)).clone()
}

/// Builds the death plans with the cast plans, not at the first death on the frame thread.
pub(crate) fn prepare(read: Read) {
    if on() {
        let _ = death_plans(read);
    }
}

/// New deaths build their schedule; due units start.
pub fn frame(s: &mut super::super::ParticleStreamer, root_path: &std::path::Path, read: Read) {
    let deaths: Vec<Death> = std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()));
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if deaths.is_empty() && active.is_empty() {
        return;
    }
    if !deaths.is_empty() {
        let plans = death_plans(read);
        match plans {
            Ok(plans) => {
                for d in deaths {
                    let Some(origin) = server_pose(d.monster) else {
                        println!("andy andariel death {}: no server pose, effects not started", d.monster);
                        continue;
                    };
                    let label = format!("andy {}", d.monster);
                    let units = units(&plans, origin, d.seed, &label);
                    println!("andy andariel death {} at ({:.1},{:.1}): andycontrol0 {} units over {:.1} s", d.monster, origin[0], origin[2], units.len(), units.last().map_or(0.0, |u| u.0));
                    active.push(Active { start: std::time::Instant::now(), units, next: 0, label });
                }
            }
            Err(e) => println!("andy andariel death effects not packed: {e}"),
        }
    }
    for a in active.iter_mut() {
        let age = a.start.elapsed().as_secs_f32();
        let mut started = 0;
        let mut failed = 0;
        while a.next < a.units.len() && a.units[a.next].0 <= age {
            let unit = a.units[a.next].1.clone();
            a.next += 1;
            match crate::map_particles::cast::CastFx::equipment_fx(root_path, &s.catalogue, unit) {
                Ok(fx) => {
                    s.casts.push(fx);
                    started += 1;
                }
                Err(e) => {
                    failed += 1;
                    if failed == 1 {
                        println!("andy {} unit not started: {e}", a.label);
                    }
                }
            }
        }
        let _ = started;
    }
    active.retain(|a| a.next < a.units.len());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intensity_follows_do29() {
        assert_eq!(intensity(11, 350), 1);
        assert_eq!(intensity(30, 350), 3);
        assert_eq!(intensity(84, 350), 17);
        assert_eq!(intensity(85, 350), 12);
        assert_eq!(intensity(299, 350), 12);
        assert_eq!(intensity(300, 350), 12);
        assert_eq!(intensity(349, 350), 0);
    }

    #[test]
    fn schedule_matches_the_decoded_rules() {
        let (spawns, cues) = schedule(seed_of(1234));
        let count = |k: fn(&Kind) -> bool| spawns.iter().filter(|s| k(&s.kind)).count();
        // f 11..349: 7 columns while n == 1 (f < 30), 8 after (n >= 2) except the 0-intensity tail.
        let columns = count(|k| matches!(k, Kind::ColumnFire));
        let expect: u32 = (11..350).map(|f| (7 * intensity(f, 350)).min(8)).sum();
        assert_eq!(columns as u32, expect);
        assert_eq!(count(|k| matches!(k, Kind::FirewallMaker { .. })), 14);
        assert!(spawns.iter().all(|s| s.kind != Kind::ColumnFireBase || s.frame > 10 && s.frame % 2 == 0 && s.frame != FIRE_END_FRAME));
        assert!(spawns.iter().filter(|s| matches!(s.kind, Kind::FallingDebris(_))).all(|s| (116..=314).contains(&s.frame)
            && s.offset[0] * s.offset[0] + s.offset[1] * s.offset[1] <= 400.0));
        assert_eq!(cues, vec![Cue { frame: 315, sound: "andariel_fire_end", offset: [0.0; 2] }]);
        assert_eq!(schedule(7), schedule(7), "same seed, same schedule");
    }
    #[test]
    fn debris_routes_cover_the_installed_programs() {
        // Installed missiles.json: andydebrisexplosion_1 -> ceiling_chunk_vanish_01, _5 -> ceiling_chunk_remain_03; their
        // missile JSONs name these program files (CASC check 2026-12-09). The `_03` fall program is spelled `celing_`.
        if !on() {
            return;
        }
        assert!(lit_debris("data/hd/vfx/particles/missiles/ceiling_chunk_vanish_01/ceilingchunk_vanish.particles") == lit_on());
        assert!(lit_debris(LIT_PROGRAMS[1]) == lit_on());
        assert!(!lit_debris(STANDARD_PROGRAMS[0]));
        assert!(STANDARD_PROGRAMS[2].ends_with("/celing_chunk_fall_03.particles"));
        assert!(LIT_PROGRAMS.iter().all(|p| !standard_routed(p)));
    }
}
