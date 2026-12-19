//! DiabWall (skills.txt 197, Diablo's "Firestorm") as a castapi skill (diablo, diabskills).
//!
//! Port of the classic server chain (D2MOO 2eef3a65, MIT):
//! - skills.txt 197 `srvdofunc 102` = `SKILLS_SrvDo102_DiabWall` (SkillMonst.cpp:1568): `calc1` (`lvl`) makers
//!   `srvmissilea` = `diabwallmaker` from Diablo's position toward the target, init `SKILLS_MissileInit_DiabWall`
//!   with init argument i = 0 .. n - 1. Level = monstats.txt `diablo` Sk*lvl of DiabWall (SOURCE: 3 makers).
//! - `SKILLS_MissileInit_DiabWall` (SkillMonst.cpp:1608): frames capped to 77, seed low = i + path first point x
//!   (= the target x, as Charged Bolt), high 666 (`SEED_InitLowSeed`); one roll: (roll % 100) >= 20 gives the
//!   PATHTYPE_CHARGEDBOLT path of distance = frames, built from the same seed; otherwise the missile keeps its
//!   straight path. The charged path and its motion use the Charged Bolt port
//!   ([`super::chargedbolt`]: waypoints, Q16 step clamped to each waypoint centre).
//! - `diabwallmaker` (missiles.txt 179: pSrvDoFunc 12, Vel 20, Range 80): `MISSMODE_SrvDo12_DiabWallMaker`
//!   (MissMode.cpp:1121) creates `SubMissile1` = `diabwall` at the maker position whenever its path cell changed
//!   (`D2Common_10234`), the same child rule as the Fire Wall maker (SrvDo06, ported in [`super::firewall`]).
//! - `diabwall` (missiles.txt 180: pSrvDoFunc 1, Range 36): stationary flame, 36 frames = 1.44 s.
//!
//! Programs: `diabwallmaker` -> data/hd/missiles/diabwallmaker.json -> `vfx_diabwallmaker.particles` (moving with the
//! maker); `diabwall` -> data/hd/missiles/diabwall.json -> `vfx_diabwall.particles` (one per flame).
//!
//! Open differences (first-cast console line and the report):
//! - release: AnimData DIS3HTH event frame 9 at speed 208 = 0.48 s ([`super::diabskills`]; HD clip phase
//!   UNRESOLVED); skills.txt `monanim` S1 differs from monstats `Sk*mode` S3 (the monster binding is used);
//! - maker update clock (k + 1) / 25 s after the release and the child at the pre-move position (as firewall,
//!   HYPOTHESIS for SrvDo12); missiles.txt `InitSteps 2` of the maker not applied (UNRESOLVED);
//! - `ITEMS_RollRandomNumber` read as the classic seed roll (low * 0x6AC690C5 + high, low word; the Charged Bolt
//!   builder's roll, HYPOTHESIS for the init roll);
//! - client chain (`cltdofunc 58`, maker pCltDoFunc 16, flame pCltDoFunc 5) taken equal to the server chain
//!   (HYPOTHESIS); maker collision / walls ignored (UNRESOLVED); flames on Diablo's floor height (HOST POLICY);
//! - viewer subtiles as game subtiles for the seed (HOST POLICY as Charged Bolt);
//! - no damage, no burning; skill3 clip: the two vfx_diablo_skill3_fx hand effects play ([`super::diabclip`]),
//!   the hand object effects are WITHHELD (unit-part mesh effect, UNRESOLVED).
use super::super::cast::{caster_plan, int, json_of, tsv_rows, missile_unit_plan, Creation, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
use super::super::diablo::CLASSIC_HZ;
use super::chargedbolt::{cell_centre_world, inner_positions, charged_bolt_velocity, waypoints, world_cell, Seed, LIFETIME_CAP, PATH_HIGH_SEED};
use super::diabskills::{diablo_release_from_tables, remember_release};
use super::firewall::{dir_q12, source_program};
use super::diabclip::{clip_units, plan_clip};
use super::{unit_sub, CastInput, CastSkill, Fixed, EffectMotion, EffectUnit};
use std::sync::{Arc, Mutex};

pub const DIAB_WALL: u32 = 197;
pub const DIAB_WALL_NAME: &str = "DiabWall";
pub const OFF_ENV: &str = "D2R_DIABWALL";
/// `SKILLS_MissileInit_DiabWall`: (roll % 100) >= this gives the Charged Bolt path.
pub const CHARGED_FROM: u32 = 20;
/// monstats S3 -> state machine clip `skill3`.
pub const CLIP: &str = "skill3";

pub const DIAB_WALL_SOURCES: &[&str] = &[
    "DiabWall (source-indexed, no render acceptance)",
    "demo skill naming (Firestorm = DiabWall 197)",
    "Avatars and casts",
    "D2MOO 2eef3a65 (MIT) SkillMonst.cpp SKILLS_SrvDo102_DiabWall / SKILLS_MissileInit_DiabWall, MissMode.cpp MISSMODE_SrvDo12_DiabWallMaker",
    "Charged Bolt + Technical/Charged Bolt source reconstruction (the PATHTYPE_CHARGEDBOLT port, chargedbolt)",
    "Firewall placement and lifecycle (maker child rule, firewall)",
    "data/global/animdata.d2 DIS3HTH (release), data/global/excel/monstats.txt diablo (level)",
];

/// DiabWall chain from the installed tables.
#[derive(Clone, Debug)]
pub struct DiabWallTables {
    pub level: i32,
    /// calc1 at `level`.
    pub count: usize,
    pub maker: String,
    pub flame: String,
    pub maker_vel: i32,
    pub maker_range: i32,
    /// min(maker Range, 77) (the initializer cap; also the charged path distance).
    pub lifetime: u32,
    pub flame_range: i32,
    /// The maker's own program plan (packed as a unit sub-plan).
    pub maker_plan: MissilePlan,
}

/// calc1 of skill 197 at `level`: `lvl` or an integer (the forms ported).
pub fn count_expr(expr: &str, level: i32) -> std::result::Result<usize, String> {
    let e: String = expr.trim_matches('"').chars().filter(|c| !c.is_whitespace()).collect();
    if e == "lvl" {
        return Ok(level.max(0) as usize);
    }
    e.parse::<i32>().map(|n| n.max(0) as usize).map_err(|_| format!("DiabWall calc1 {expr:?}: only lvl and n are ported"))
}

/// The installed DiabWall chain and the flame plan (top plan, the maker as a unit sub-plan).
pub fn tables(read: Read) -> std::result::Result<(DiabWallTables, MissilePlan), String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(DIAB_WALL as i32)).ok_or("skills.txt has no row 197")?.clone();
    if int(&s, "srvdofunc") != Some(102) {
        return Err(format!("DiabWall srvdofunc {:?} (only 102 ported)", int(&s, "srvdofunc")));
    }
    let (_, level, _) = diablo_release_from_tables(read, DIAB_WALL_NAME)?;
    let count = count_expr(s.get("calc1").map(String::as_str).unwrap_or(""), level)?;
    let maker = s.get("srvmissilea").filter(|v| !v.is_empty()).ok_or("DiabWall srvmissilea")?.clone();
    let missiles = tsv_rows(&read(MISSILES_TXT)?);
    let row = |n: &str| missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some(n)).ok_or(format!("missiles.txt has no row {n}"));
    let m = row(&maker)?;
    if int(m, "pSrvDoFunc") != Some(12) {
        return Err(format!("{maker} pSrvDoFunc {:?} (only 12 ported)", int(m, "pSrvDoFunc")));
    }
    let flame = m.get("SubMissile1").filter(|v| !v.is_empty()).ok_or(format!("{maker} has no SubMissile1"))?.clone();
    let f = row(&flame)?;
    if int(f, "pSrvDoFunc") != Some(1) {
        return Err(format!("{flame} pSrvDoFunc {:?} (only 1 ported)", int(f, "pSrvDoFunc")));
    }
    let maker_range = int(m, "Range").unwrap_or(0);
    let flame_range = int(f, "Range").filter(|r| *r > 0).ok_or(format!("{flame} has no Range"))?;
    let map = json_of(read, MISSILES_JSON)?;
    let (entity, program, offset) = source_program(read, &map, &flame, DIAB_WALL_NAME)?;
    let mut maker_plan = missile_unit_plan(read, &map, m, DIAB_WALL, DIAB_WALL_NAME, Creation::Single, 0)?;
    let lifetime = (maker_range.max(0) as u32).min(LIFETIME_CAP);
    maker_plan.range_frames = lifetime as f32;
    let mut plan = MissilePlan {
        skill: DIAB_WALL,
        skill_name: DIAB_WALL_NAME.into(),
        creation: Creation::Single,
        missile: flame.clone(),
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames: flame_range as f32,
        accel: 0,
        light: int(f, "Light"),
        explosion: None,
        always_explode: false,
        entity,
        program,
        offset,
        programs: Vec::new(),
        track_transition: None,
        subs: vec![unit_sub(maker_plan.clone())],
        caster: None,
        caster_withheld: None,
        model_missile: false,
    };
    match caster_plan(read, &s) {
        Ok(c) => plan.caster = c,
        Err(e) => plan.caster_withheld = Some(e),
    }
    let t = DiabWallTables { level, count, maker_vel: int(m, "Vel").unwrap_or(0), maker, flame, maker_range, lifetime, flame_range, maker_plan };
    Ok((t, plan))
}

/// One maker: its init roll, path kind and Q16 positions after 0 ..= lifetime updates.
#[derive(Clone, Debug, PartialEq)]
pub struct Maker {
    pub index: usize,
    /// roll % 100 of the initializer.
    pub roll: u32,
    /// PATHTYPE_CHARGEDBOLT (roll >= 20) or the straight missile path.
    pub charged: bool,
    pub positions: Vec<[i64; 2]>,
}

/// Maker `index` of a cast from `caster` toward `target` (subtile cells).
pub fn maker(index: usize, caster: [i32; 2], target: [i32; 2], lifetime: u32, vel: i32) -> Maker {
    let mut seed = Seed { low: (index as u32).wrapping_add(target[0] as u32), high: PATH_HIGH_SEED };
    let roll = seed.roll() % 100;
    let charged = roll >= CHARGED_FROM;
    let stored = charged_bolt_velocity(vel);
    let positions = if charged {
        let path = waypoints(caster, target, seed, lifetime);
        inner_positions(caster, &path.points, stored, lifetime as usize).into_iter().map(|(p, _)| p).collect()
    } else {
        // Straight path: Q12 direction x stored velocity / 256 per update (the Fire Wall maker's native step).
        let dir = dir_q12(caster, target);
        let step = dir.map(|d| d as i64 * stored / 256);
        let mut pos = caster.map(|c| c as i64 * 65536 + 32768);
        let mut v = vec![pos];
        for _ in 0..lifetime {
            pos = [pos[0] + step[0], pos[1] + step[1]];
            v.push(pos);
        }
        v
    };
    Maker { index, roll, charged, positions }
}

/// The flames of one maker (SrvDo12 child rule as firewall): (update k, Q16 position) for every update whose
/// previous move changed the cell; the child is created at the start of update k at the maker's position.
pub fn children(m: &Maker) -> Vec<(usize, [i64; 2])> {
    let cell = |p: [i64; 2]| p.map(|c| c.div_euclid(65536));
    (1..m.positions.len().saturating_sub(1).max(1)).filter(|&k| cell(m.positions[k]) != cell(m.positions[k - 1])).map(|k| (k, m.positions[k])).collect()
}

/// Q16 -> viewer world (x, z) at `y`.
fn world_of(p: [i64; 2], y: f32) -> [f32; 3] {
    [(p[0] as f64 / 65536.0 * 2.0) as f32, y, (p[1] as f64 / 65536.0 * 2.0) as f32]
}

/// The maker's owner motion: committed position after floor(age x 25) updates (25 Hz zero-order display).
#[derive(Clone, Debug)]
pub struct MakerMotion {
    pub maker: Maker,
    pub aim: [f32; 3],
}
impl MakerMotion {
    fn moves(&self, t: f32) -> usize {
        ((t.max(0.0) * CLASSIC_HZ + 0.00001).floor() as usize).min(self.maker.positions.len() - 1)
    }
    fn offset(&self, k: usize) -> [f32; 3] {
        let (p, o) = (self.maker.positions[k], self.maker.positions[0]);
        [((p[0] - o[0]) as f64 / 65536.0 * 2.0) as f32, 0.0, ((p[1] - o[1]) as f64 / 65536.0 * 2.0) as f32]
    }
}
impl EffectMotion for MakerMotion {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        (self.offset(self.moves(t)), self.aim)
    }
    fn speed_at(&self, t: f32) -> f32 {
        let k = self.moves(t);
        if k == 0 || k + 1 >= self.maker.positions.len() {
            return 0.0;
        }
        let (a, b) = (self.offset(k - 1), self.offset(k));
        ((b[0] - a[0]).powi(2) + (b[2] - a[2]).powi(2)).sqrt() * CLASSIC_HZ
    }
}

static TABLES: Mutex<Option<DiabWallTables>> = Mutex::new(None);

pub struct DiabWall;
pub static DIAB_WALL_SKILL: DiabWall = DiabWall;

impl CastSkill for DiabWall {
    fn id(&self) -> u32 {
        DIAB_WALL
    }
    fn sources(&self) -> &'static [&'static str] {
        DIAB_WALL_SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_DIABWALL=0"))
    }
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        let (t, mut plan) = tables(read)?;
        // diabclip: the skill3 clip's hand effects (monstats S3 -> skill3).
        plan_clip(read, &mut plan, CLIP)?;
        let (release, _, note) = diablo_release_from_tables(read, DIAB_WALL_NAME)?;
        remember_release(DIAB_WALL, release, note);
        if let Ok(mut g) = TABLES.lock() {
            *g = Some(t);
        }
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        let t = TABLES.lock().ok().and_then(|g| g.clone());
        Some(t.ok_or_else(|| "DiabWall tables not read".to_string()).map(|t| {
            let mut units = spawn_diab_wall(plan, cast, &t);
            let (clip, notes) = clip_units(plan, cast);
            if let Some(first) = units.first_mut() {
                first.policies.extend(notes);
            }
            units.extend(clip);
            units
        }))
    }
}

/// The units of one DiabWall cast: per maker its moving program, then its flames.
pub fn spawn_diab_wall(plan: &MissilePlan, cast: &CastInput, t: &DiabWallTables) -> Vec<EffectUnit> {
    let caster = world_cell(cast.origin);
    let mut target = world_cell(cast.target);
    if target == caster {
        // A zero aim: one cell along the facing (HOST POLICY, as firewall).
        target = [caster[0] + cast.facing[0].round() as i32, caster[1] + cast.facing[2].round() as i32];
    }
    let y = cast.origin[1];
    let anchor = cell_centre_world(caster, y);
    let (dx, dz) = (cast.target[0] - cast.origin[0], cast.target[2] - cast.origin[2]);
    let n = (dx * dx + dz * dz).sqrt();
    let aim = if n > 1e-6 { [dx / n, 0.0, dz / n] } else { cast.facing };
    let release = cast.release.time.max(0.0);
    let mut units = Vec::new();
    let mut summary = Vec::new();
    let mut total = 0;
    for i in 0..t.count {
        let m = maker(i, caster, target, t.lifetime, t.maker_vel);
        let kids = children(&m);
        total += kids.len();
        summary.push(format!("maker {i}: roll {} -> {} path, {} flames", m.roll, if m.charged { "Charged Bolt" } else { "straight" }, kids.len()));
        let mp = &t.maker_plan;
        units.push(EffectUnit {
            missile: None,
            program: mp.program.clone(),
            anchor,
            delay_s: release,
            life_s: t.lifetime as f32 / CLASSIC_HZ,
            offset: mp.offset,
            track: None,
            missile_frames: Some((t.lifetime as f32, CLASSIC_HZ)),
            motion: Arc::new(MakerMotion { maker: m.clone(), aim }),
            running_for_life: false,
            hide_at_end: false,
            light: true,
            label: format!("DiabWall maker {i}"),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        });
        for (k, p) in kids {
            let mut u = EffectUnit::ground(plan, cast, world_of(p, y), k as f32 / CLASSIC_HZ, plan.range_s());
            u.motion = Arc::new(Fixed { dir: [0.0, 0.0, 1.0] });
            u.label = format!("DiabWall flame {i}");
            units.push(u);
        }
    }
    if let Some(first) = units.first_mut() {
        first.policies = vec![
            format!("creation: skills.txt 197 srvdofunc 102 = SKILLS_SrvDo102_DiabWall (D2MOO SkillMonst.cpp:1568): calc1 lvl = {} makers {} at monstats level {} from caster cell {caster:?} toward {target:?} (SOURCE / PORT)", t.count, t.maker, t.level),
            format!("init: SKILLS_MissileInit_DiabWall: frames min(Range {}, 77) = {}, seed low = i + target x, high 666, (roll % 100) >= 20 -> PATHTYPE_CHARGEDBOLT path (Charged Bolt port), else straight; {} (PORT; init roll = classic seed roll HYPOTHESIS)", t.maker_range, t.lifetime, summary.join("; ")),
            format!("maker: Vel {} -> stored {}, MISSMODE_SrvDo12: one {} per cell change at the pre-move position (child rule as firewall, HYPOTHESIS for SrvDo12); update clock (k + 1) / 25 s after the release (HYPOTHESIS); InitSteps 2 not applied (UNRESOLVED); program {} moves with the maker", t.maker_vel, charged_bolt_velocity(t.maker_vel), t.flame, t.maker_plan.program),
            format!("flames: {total} x {} Range {} = {} s, effect.isRunning, then the source soft stop; program {} (default entity)", t.flame, t.flame_range, plan.range_s(), plan.program),
            format!("release: {} s after the cast start (AnimData DIS3HTH, diabskills; HD clip phase UNRESOLVED; skills.txt monanim S1 vs monstats S3: monstats used)", cast.release.time),
            format!("client chain (cltdofunc 58, pCltDoFunc 16 / 5) taken equal to the server chain (HYPOTHESIS); maker walls / collision ignored (UNRESOLVED); flames on Diablo's floor height (HOST POLICY); viewer subtiles as game subtiles for the seed (HOST POLICY); no damage; skill3 clip effects: diabclip lines below; {OFF_ENV}=0 turns the skill off"),
        ];
    }
    units
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> std::path::PathBuf {
        std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    #[test]
    fn count_forms() {
        assert_eq!(count_expr("lvl", 3), Ok(3));
        assert_eq!(count_expr(" 4 ", 3), Ok(4));
        assert!(count_expr("lvl*2", 3).is_err());
    }

    #[test]
    fn makers_roll_paths_and_drop_flames() {
        let (c, t) = ([100, 100], [120, 100]);
        let ms: Vec<Maker> = (0..3).map(|i| maker(i, c, t, 77, 20)).collect();
        for m in &ms {
            assert_eq!(m.positions.len(), 78);
            assert_eq!(m.positions[0], [100 * 65536 + 32768, 100 * 65536 + 32768]);
            // The seed roll decides the path kind.
            let mut s = Seed { low: (m.index as u32).wrapping_add(120), high: 666 };
            assert_eq!(m.roll, s.roll() % 100);
            assert_eq!(m.charged, m.roll >= 20);
            let kids = children(m);
            assert!(kids.len() > 30, "{} flames", kids.len());
            assert!(kids.windows(2).all(|w| w[0].0 < w[1].0));
            // Vel 20: stored 3840, at most 0.94 subtile per update, so every update changes at most one cell step.
            for w in m.positions.windows(2) {
                assert!((w[1][0] - w[0][0]).abs() <= 61440 && (w[1][1] - w[0][1]).abs() <= 61440);
            }
        }
        // Different init arguments give different makers.
        assert_ne!(ms[0].positions, ms[1].positions);
        // A straight maker keeps the caster -> target line (dy 0 here).
        let s = maker(0, c, t, 77, 20);
        if !s.charged {
            assert!(s.positions.iter().all(|p| p[1] == s.positions[0][1]));
        }
    }

    #[test]
    fn straight_maker_moves_along_the_aim() {
        // Force the straight branch by checking the formula directly: Q12 4096 x 3840 / 256 = 61440 per update.
        let dir = dir_q12([0, 0], [10, 0]);
        assert_eq!(dir, [4096, 0]);
        assert_eq!(dir[0] as i64 * charged_bolt_velocity(20) / 256, 61440);
    }

    #[test]
    #[ignore = "reads the installed tables (.local/extracted with data/global/animdata.d2)"]
    fn diab_wall_plan_from_the_tables() {
        let (t, plan) = tables(&read).unwrap();
        assert_eq!((t.maker.as_str(), t.flame.as_str()), ("diabwallmaker", "diabwall"));
        assert_eq!((t.level, t.count, t.maker_vel, t.maker_range, t.lifetime, t.flame_range), (3, 3, 20, 80, 77, 36));
        assert_eq!(plan.program, "data/hd/vfx/particles/missiles/diabwall/vfx_diabwall.particles");
        assert_eq!(t.maker_plan.program, "data/hd/vfx/particles/missiles/diabwallmaker/vfx_diabwallmaker.particles");
        assert_eq!(plan.range_s(), 1.44);
        assert_eq!(plan.subs.len(), 1);
        let p = DIAB_WALL_SKILL.plan(&read).unwrap();
        assert_eq!(p.missile, "diabwall");
        // maker + skill3 hand fx (the two hand SpawnObjectEffects since objfx, unless turned off).
        let objfx = if super::super::diabclip::objfx_on() { 2 } else { 0 };
        assert_eq!(p.subs.len(), 2 + objfx, "maker + skill3 hand fx + objfx");
        let r = super::super::diabskills::diablo_release(crate::map_avatar::AvatarId::Diablo, DIAB_WALL).unwrap();
        assert_eq!(r.0.time, 0.48);
    }
}
