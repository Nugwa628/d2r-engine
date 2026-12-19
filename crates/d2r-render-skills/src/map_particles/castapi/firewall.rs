//! Fire Wall (skills.txt 51) as a castapi skill, ported from classic logic and native behavior studies.
//!
//! Ported work (wiki/Skills/Sorceress/051-Fire Wall, wiki/Technical/Firewall placement and lifecycle,
//! wiki/Missiles/fireball "Source-skill filter selection and predicate"):
//! - Placement (SOURCE, D2MOO SkillSor.cpp:714 `SKILLS_SrvDo024_FireWall`, verified on five caster /
//!   target pairs in native emulation): two `firewallmaker` missiles at the target
//!   cell T with the integer aims T + (-vy, vx) and T + (vy, -vx), v = C - T (C = caster cell), then one centre
//!   `firewall` flame at T. The wall is perpendicular to the caster-to-target line.
//! - Maker (PORT from 30 connected native path cases): direction Q12 = trunc(unit * 4096);
//!   stored velocity (Vel << 8) * 75 / 100 (= 2304 for Vel 12); one update moves the Q16 position by
//!   dirQ12 * velocity / 256; the start is the cell centre (T + 0.5). An update that changes the integer cell sets
//!   the changed-cell bit; the next update creates one child at the current (pre-move) position, then moves.
//!   Updates = the maker Range `7 + (lvl * 2)` (compiled evaluator in emulation).
//! - Children: the native maker picks firesmall / firemedium / firewall by RNG; every pick gets range override 90
//!   (native maker emulation) and every pick's entity selects the same program
//!   `vfx_ground_fire_firewall` for source skill Fire Wall, so the RNG pick changes no visual (the legacy
//!   CltParam1 no-light roll is not applied: UNRESOLVED for HD lights).
//! - Program choice (PORT of the source-filter predicate proof): an entity whose filter names the casting skill is
//!   selected; default-filter entities (sourceSkill "") then do not pass; unfiltered entities pass.
//! - Flame life: Range 90 frames at 25 Hz = 3.6 s with effect.isRunning, then the source soft stop
//!   (hardKillOnDestroy false) to the program's own end (cast after-range rule).
//!
//! Host policies and open differences (first-cast console line and the merge report):
//! - maker update clock: update k at (k + 1) / 25 s after the maker's creation (HYPOTHESIS; the fixture is the
//!   declared deltaTicks 1 / 25 Hz control, live client cadence UNRESOLVED);
//! - makers are created at the cast release time (castapi rule, HOST POLICY);
//! - the maker program `vfx_firewallmaker` has no renderable samples (packaging) and is not played; its Light inputs
//!   are not drawn (UNRESOLVED);
//! - the maker path ignores walls (the classic path stops at collision; not applied, UNRESOLVED);
//! - flame rotation: identity, the UnitRoot rotationOverride (45 degrees about Y) is not applied (UNRESOLVED, as
//!   blizzard and the native component videos);
//! - grid: 2 world units per subtile (x -> world x, y -> world z), the collision grid's cells; flames stand on the
//!   target floor height (terrain per flame UNRESOLVED);
//! - skill level 1 (cast SKILL_LEVEL, AUTHORED); no damage, no burning.
use super::super::cast::{caster_plan, hd_missile, int, json_of, tsv_rows, Creation, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT, SKILL_LEVEL};
use super::super::diablo::CLASSIC_HZ;
use super::{CastInput, CastSkill, EffectMotion, EffectUnit, Fixed, Scaled};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

pub const FIRE_WALL: u32 = 51;
/// Viewer world units per classic subtile (x -> world x, y -> world z), as the collision grid.
pub const WORLD_PER_SUBTILE: f32 = 2.0;
/// Range override of every maker child (native maker evaluates the primary flame's Range before the pick).
pub const CHILD_RANGE: i32 = 90;
pub const OFF_ENV: &str = "D2R_FIREWALL";

/// Wiki pages and fixtures of the Fire Wall port (report header).
pub const FIRE_WALL_SOURCES: &[&str] = &[
    "Fire Wall",
    "Firewall placement and lifecycle",
    "Firewall capsule billboard dependency",
    "fireball (Source-skill filter selection and predicate)",
    "SKILLS_SrvDo024_FireWall (D2MOO SkillSor.cpp:714), MISSMODE_SrvDo06_MoltenBoulder_FireWallMaker, MISSMODE_SrvDo05_FireWall_ImmolationFire_MeteorFire_MoltenBoulderFirePath",
    "internal Fire Wall notes on placement and lifecycle",
    "native placement emulation with five caster and target pairs",
    "connected native maker paths in 30 cases",
    "compiled maker Range evaluator in emulation",
    "native maker emulation with child range override 90",
    "native creator default velocity control",
    "single flame component recording (1080p)",
];

/// One maker child: the update that creates it (0-based) and the Q16 position it is created at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Child {
    pub step: i32,
    pub precise_q16: [i64; 2],
}

/// The two maker aims of `SKILLS_SrvDo024_FireWall` (integer subtiles): T + (-vy, vx), T + (vy, -vx), v = C - T.
pub fn aims(caster: [i32; 2], target: [i32; 2]) -> [[i32; 2]; 2] {
    let v = [caster[0] - target[0], caster[1] - target[1]];
    [[target[0] - v[1], target[1] + v[0]], [target[0] + v[1], target[1] - v[0]]]
}

/// Native normalized direction Q12: trunc(d / |d| * 4096) per axis; zero for a zero vector.
pub fn dir_q12(from: [i32; 2], to: [i32; 2]) -> [i32; 2] {
    let d = [(to[0] - from[0]) as f64, (to[1] - from[1]) as f64];
    let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
    if l == 0.0 {
        return [0, 0];
    }
    d.map(|c| (c / l * 4096.0) as i32)
}

/// Classic stored velocity: (Vel << 8) * 75 / 100.
pub fn firewall_velocity(vel: i32) -> i32 {
    (vel << 8) * 75 / 100
}

/// The maker's path and children over `range` updates from the cell `start` toward `aim`.
pub fn maker(start: [i32; 2], aim: [i32; 2], range: i32, velocity: i32) -> Vec<Child> {
    let dir = dir_q12(start, aim);
    let step = dir.map(|d| d as i64 * velocity as i64 / 256);
    let mut pos = start.map(|c| c as i64 * 65536 + 32768);
    let mut changed = false;
    let mut out = Vec::new();
    for k in 0..range.max(0) {
        if changed {
            out.push(Child { step: k, precise_q16: pos });
        }
        let cell = pos.map(|p| p.div_euclid(65536));
        pos = [pos[0] + step[0], pos[1] + step[1]];
        changed = pos.map(|p| p.div_euclid(65536)) != cell;
    }
    out
}

/// The installed Range expression of the forms `n` and `a + (lvl * b)` at `lvl` (spaces ignored).
pub fn range_expr(expr: &str, lvl: i32) -> std::result::Result<i32, String> {
    let e: String = expr.chars().filter(|c| !c.is_whitespace()).collect();
    if let Ok(n) = e.parse::<i32>() {
        return Ok(n);
    }
    let (a, rest) = e.split_once("+(lvl*").ok_or(format!("Range {expr:?}: only n and a+(lvl*b) are ported"))?;
    let b = rest.strip_suffix(')').ok_or(format!("Range {expr:?}"))?;
    Ok(a.parse::<i32>().map_err(|_| format!("Range {expr:?}"))? + lvl * b.parse::<i32>().map_err(|_| format!("Range {expr:?}"))?)
}

pub(crate) fn source_vfx(read: Read, map: &Value, missile: &str, skill_name: &str) -> std::result::Result<(String, super::super::entity_vfx::EntityVfx), String> {
    let entity = hd_missile(map, missile).ok_or(format!("{MISSILES_JSON} has no entry for {missile}"))?;
    let path = format!("data/hd/missiles/{entity}.json");
    let def = json_of(read, &path)?;
    let mut unfiltered = Vec::new();
    let mut defaults = Vec::new();
    let mut matching = Vec::new();
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        let has_vfx = comps.iter().any(|c| c["type"] == "VfxDefinitionComponent" && c["filename"].as_str().is_some_and(|f| !f.is_empty()));
        if !has_vfx {
            continue;
        }
        match comps.iter().find(|c| c["type"] == "UnitSourceSkillFilterComponent").map(|c| c["sourceSkill"].as_str().unwrap_or("")) {
            None => unfiltered.push(e.clone()),
            Some("") => defaults.push(e.clone()),
            Some(s) if s == skill_name => matching.push(e.clone()),
            Some(_) => {}
        }
    }
    // A matching filter selects its (earliest) entity; default-filter entities pass only without a match.
    let mut selected = unfiltered;
    match matching.into_iter().next() {
        Some(m) => selected.push(m),
        None => selected.extend(defaults),
    }
    let filtered = serde_json::json!({ "entities": selected });
    let source_skill = (!skill_name.is_empty()).then_some(skill_name);
    let vfx = super::super::entity_vfx::resolve_one(&filtered, &path, source_skill)
        .map_err(|e| if e == format!("{path}: no program") { format!("{path}: no program for {skill_name}") } else { e })?;
    Ok((entity, vfx))
}

/// HD program of a missile for source skill `skill_name` (source-filter predicate port): (entity, program, offset).
pub fn source_program(read: Read, map: &Value, missile: &str, skill_name: &str) -> std::result::Result<(String, String, [f32; 3]), String> {
    let (entity, vfx) = source_vfx(read, map, missile, skill_name)?;
    Ok((entity, vfx.program, vfx.offset))
}

/// The Fire Wall chain from the installed tables.
#[derive(Clone, Debug)]
pub struct FireWallTables {
    pub maker: String,
    pub flame: String,
    pub maker_vel: i32,
    pub maker_range: i32,
    pub flame_range: i32,
    pub flame_light: Option<i32>,
    pub entity: String,
    pub program: String,
    pub offset: [f32; 3],
    pub scale: f32,
}

pub fn tables(read: Read, skill: u32, name: &str) -> std::result::Result<(FireWallTables, BTreeMap<String, String>), String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(skill as i32)).ok_or(format!("skills.txt has no row {skill}"))?.clone();
    if int(&s, "srvdofunc") != Some(24) {
        return Err(format!("{name} srvdofunc {:?} (only 24 ported)", int(&s, "srvdofunc")));
    }
    let maker = s.get("srvmissilea").filter(|v| !v.is_empty()).ok_or(format!("{name} srvmissilea"))?.clone();
    let flame = s.get("srvmissileb").filter(|v| !v.is_empty()).ok_or(format!("{name} srvmissileb"))?.clone();
    let missiles = tsv_rows(&read(MISSILES_TXT)?);
    let row = |n: &str| missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some(n)).ok_or(format!("missiles.txt has no row {n}"));
    let (m, f) = (row(&maker)?, row(&flame)?);
    if int(m, "pSrvDoFunc") != Some(6) || int(f, "pSrvDoFunc") != Some(5) {
        return Err(format!("{maker} pSrvDoFunc {:?} / {flame} pSrvDoFunc {:?} (6 / 5 ported)", int(m, "pSrvDoFunc"), int(f, "pSrvDoFunc")));
    }
    let maker_range = range_expr(m.get("Range").map(String::as_str).unwrap_or(""), SKILL_LEVEL)?;
    let flame_range = range_expr(f.get("Range").map(String::as_str).unwrap_or(""), SKILL_LEVEL)?;
    let map = json_of(read, MISSILES_JSON)?;
    let (entity, vfx) = source_vfx(read, &map, &flame, name)?;
    let t = FireWallTables { maker_vel: int(m, "Vel").unwrap_or(0), flame_light: int(f, "Light"), maker, flame, maker_range, flame_range, entity, program: vfx.program, offset: vfx.offset, scale: vfx.scale };
    Ok((t, s))
}

pub fn flame_plan(skill: u32, name: &str, t: &FireWallTables) -> MissilePlan {
    MissilePlan {
        skill,
        skill_name: name.into(),
        creation: Creation::Single,
        missile: t.flame.clone(),
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames: CHILD_RANGE as f32,
        accel: 0,
        light: t.flame_light,
        explosion: None,
        always_explode: false,
        entity: t.entity.clone(),
        program: t.program.clone(),
        offset: t.offset,
        programs: vec![super::super::entity_vfx::EntityVfx {
            entity: t.entity.clone(),
            program: t.program.clone(),
            offset: t.offset,
            scale: t.scale,
            track: None,
            hard_kill: false,
        }],
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    }
}

/// Subtile cell of a world point (x -> x, z -> y).
pub fn cell_of(world: [f32; 3]) -> [i32; 2] {
    [(world[0] / WORLD_PER_SUBTILE).floor() as i32, (world[2] / WORLD_PER_SUBTILE).floor() as i32]
}

/// The flames of one cast: (world x, world z, delay after the release s), centre first.
pub fn flames(caster: [i32; 2], target: [i32; 2], maker_range: i32, maker_vel: i32) -> Vec<([f32; 2], f32)> {
    let w = WORLD_PER_SUBTILE;
    let mut out = vec![([(target[0] as f32 + 0.5) * w, (target[1] as f32 + 0.5) * w], 0.0)];
    let v = firewall_velocity(maker_vel);
    for aim in aims(caster, target) {
        for c in maker(target, aim, maker_range, v) {
            let p = c.precise_q16.map(|q| q as f32 / 65536.0 * w);
            out.push((p, (c.step + 1) as f32 / CLASSIC_HZ));
        }
    }
    out
}

pub struct FireWall {
    pub id: u32,
    pub name: &'static str,
}
pub static FIRE_WALL_SKILL: FireWall = FireWall { id: FIRE_WALL, name: "Fire Wall" };

impl CastSkill for FireWall {
    fn id(&self) -> u32 {
        self.id
    }
    fn sources(&self) -> &'static [&'static str] {
        FIRE_WALL_SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_FIREWALL=0"))
    }
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        let (t, s) = tables(read, self.id, self.name)?;
        remember_maker(&t);
        let mut plan = flame_plan(self.id, self.name, &t);
        match caster_plan(read, &s) {
            Ok(c) => plan.caster = c,
            Err(e) => plan.caster_withheld = Some(e),
        }
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        Some(spawn_wall(plan, cast, self.name))
    }
}

/// The flame units of one Fire Wall cast (tables re-read from the plan: maker Range / Vel kept in the policies).
pub fn spawn_wall(plan: &MissilePlan, cast: &CastInput, name: &str) -> std::result::Result<Vec<EffectUnit>, String> {
    let (maker_range, maker_vel) = MAKER.lock().ok().and_then(|g| *g).unwrap_or((range_expr("7 + (lvl * 2)", SKILL_LEVEL)?, 12));
    // Ordinary Play refuses a town target and takes the maker Range at the skill rank.
    let maker_range = match crate::classfx::fire_wall::wall(plan.skill, cast.target) {
        Some(refused) => refused?,
        None => maker_range,
    };
    let caster = cell_of(cast.origin);
    let mut target = cell_of(cast.target);
    if target == caster {
        // A zero caster-to-target vector gives a zero aim: the wall is placed one cell along the facing (HOST
        // POLICY, AUTHORED minimal; the classic handler's clearance/target rules are not applied).
        target = [caster[0] + cast.facing[0].round() as i32, caster[1] + cast.facing[2].round() as i32];
    }
    // The maker walk stops at walls and missile barriers.
    let walled = crate::classfx::fire_wall::flames(plan.skill, caster, target, maker_range, maker_vel);
    let walls_on = walled.is_some();
    let (flames, stops) = walled.unwrap_or_else(|| (flames(caster, target, maker_range, maker_vel), Vec::new()));
    let y = cast.target[1];
    let life = plan.range_s();
    let scale = plan.programs.first().map_or(1.0, |v| v.scale);
    let mut units = Vec::new();
    for (i, (p, delay)) in flames.iter().enumerate() {
        let mut u = EffectUnit::ground(plan, cast, [p[0], y, p[1]], *delay, life);
        let motion: Arc<dyn EffectMotion> = Arc::new(Fixed { dir: [0.0, 0.0, 1.0] });
        u.motion = if scale == 1.0 { motion } else { Arc::new(Scaled { inner: motion, scale }) };
        u.label = if i == 0 { format!("{name} centre flame") } else { format!("{name} flame") };
        if i == 0 {
            u.policies = vec![
                format!("placement: SKILLS_SrvDo024_FireWall (D2MOO SkillSor.cpp:714, verified): makers at the target cell {target:?} aiming T + (-vy, vx) and T + (vy, -vx) from caster cell {caster:?}, centre flame at T (SOURCE)"),
                format!("maker: Range {maker_range} updates, Vel {maker_vel} -> stored {}; one child per update after a cell change at the pre-move position (PORT from connected native maker paths); {} flames in this cast", firewall_velocity(maker_vel), flames.len()),
                format!("flames: {} with range override {CHILD_RANGE} frames = {} s, effect.isRunning, then the source soft stop (hardKillOnDestroy false) (PORT); program {} (source-filter predicate PORT)", plan.missile, life, plan.program),
                "maker update clock: update k at (k + 1) / 25 s after the release (HYPOTHESIS; live client cadence UNRESOLVED)".into(),
                "maker program vfx_firewallmaker not played (no renderable samples); its Light inputs not drawn (UNRESOLVED)".into(),
                format!("{}; flame rotation identity, UnitRoot rotationOverride not applied (UNRESOLVED); flames on the target floor height", if walls_on { "maker path stops at walls and missile barriers (classes / collide HOOK)" } else { "maker path ignores walls (classic collision stop not applied, UNRESOLVED)" }),
                format!("firesmall / firemedium / firewall pick: same program and range override, RNG pick and legacy no-light roll not applied (UNRESOLVED); skill level {SKILL_LEVEL} (AUTHORED); {OFF_ENV}=0 turns the skill off"),
            ];
            u.policies.extend(crate::classfx::fire_wall::policy(plan.skill));
            u.policies.extend(stops.iter().cloned());
        }
        units.push(u);
    }
    Ok(units)
}

/// Maker (Range updates, Vel) of the installed tables, recorded by the viewer plan (one table read per run).
static MAKER: std::sync::Mutex<Option<(i32, i32)>> = std::sync::Mutex::new(None);

/// Record the maker numbers of a plan read (called by `plan`).
pub fn remember_maker(t: &FireWallTables) {
    if let Ok(mut g) = MAKER.lock() {
        *g = Some((t.maker_range, t.maker_vel));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    #[test]
    fn range_expressions() {
        assert_eq!(range_expr("7 +  (lvl *  2)", 1), Ok(9));
        assert_eq!(range_expr("7 +  (lvl *  2)", 20), Ok(47));
        assert_eq!(range_expr("90", 1), Ok(90));
        assert_eq!(range_expr("90 +  (lvl *  25)", 2), Ok(140));
        assert!(range_expr("min(3, lvl)", 1).is_err());
        assert_eq!(firewall_velocity(12), 2304);
    }

    /// The five verified placement cases.
    #[test]
    #[ignore = "requires D2R_FIREWALL_PLACEMENT_CASES pointing to the recorded comparison JSON"]
    fn placement_matches_the_native_proof() {
        let path = std::env::var_os("D2R_FIREWALL_PLACEMENT_CASES").expect("set D2R_FIREWALL_PLACEMENT_CASES");
        let p: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let cases = p["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 5);
        for c in cases {
            let xy = |v: &Value| [v[0].as_i64().unwrap() as i32, v[1].as_i64().unwrap() as i32];
            let (cst, tgt) = (xy(&c["caster"]), xy(&c["target"]));
            let ev = c["events"].as_array().unwrap();
            let aims = aims(cst, tgt);
            for (i, a) in aims.iter().enumerate() {
                assert_eq!(ev[i]["missile"], 68);
                assert_eq!([ev[i]["x"].as_i64().unwrap() as i32, ev[i]["y"].as_i64().unwrap() as i32], tgt);
                assert_eq!([ev[i]["targetX"].as_i64().unwrap() as i32, ev[i]["targetY"].as_i64().unwrap() as i32], *a, "{cst:?} {tgt:?}");
            }
            assert_eq!(ev[2]["missile"], 69);
            assert_eq!([ev[2]["x"].as_i64().unwrap() as i32, ev[2]["y"].as_i64().unwrap() as i32], tgt);
        }
    }

    /// The 30 connected maker path cases: direction, every update position, child steps and positions.
    #[test]
    #[ignore = "requires D2R_FIREWALL_MAKER_CASES pointing to the recorded comparison JSON"]
    fn maker_matches_the_connected_path_proof() {
        let path = std::env::var_os("D2R_FIREWALL_MAKER_CASES").expect("set D2R_FIREWALL_MAKER_CASES");
        let p: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let cases = p["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 30);
        let mut children = 0;
        for c in cases {
            let e = &c["sourceCreationEvent"];
            let g = |v: &Value| v.as_i64().unwrap() as i32;
            let (start, aim) = ([g(&e["x"]), g(&e["y"])], [g(&e["targetX"]), g(&e["targetY"])]);
            let tail = &c["initialNativeTail"];
            assert_eq!(dir_q12(start, aim), [g(&tail["directionQ12"][0]), g(&tail["directionQ12"][1])], "{start:?} -> {aim:?}");
            assert_eq!(firewall_velocity(12), g(&tail["velocity"]));
            let range = g(&c["rangeFromOriginalCompiledEvaluator"]);
            // Positions after every update.
            let dir = dir_q12(start, aim);
            let step = dir.map(|d| d as i64 * 2304 / 256);
            let mut pos = start.map(|v| v as i64 * 65536 + 32768);
            for pt in c["points"].as_array().unwrap() {
                pos = [pos[0] + step[0], pos[1] + step[1]];
                assert_eq!(pos, [pt["positionQ16"][0].as_i64().unwrap(), pt["positionQ16"][1].as_i64().unwrap()]);
            }
            let want: Vec<Child> = c["childCreationRequests"]
                .as_array()
                .unwrap()
                .iter()
                .map(|k| Child { step: g(&k["inputStep"]), precise_q16: [k["preciseQ16"][0].as_i64().unwrap(), k["preciseQ16"][1].as_i64().unwrap()] })
                .collect();
            for k in c["childCreationRequests"].as_array().unwrap() {
                assert_eq!(k["rangeOverride"], CHILD_RANGE);
            }
            assert_eq!(maker(start, aim, range, 2304), want, "{start:?} -> {aim:?} range {range}");
            children += want.len();
        }
        assert!(children > 0);
    }

    #[test]
    fn wall_layout_is_perpendicular() {
        // Caster west of the target: the wall runs along y through the target cell.
        let f = flames([100, 100], [110, 100], 9, 12);
        assert_eq!(f[0], ([221.0, 201.0], 0.0));
        assert!(f.iter().all(|(p, _)| p[0] == 221.0), "{f:?}");
        assert_eq!(f.len(), 1 + 4 + 5);
        assert!(f.iter().skip(1).all(|(_, d)| *d > 0.0 && *d <= 9.0 / 25.0));
    }

    #[test]
    #[ignore = "reads the installed tables (D2R_GAME_FILES)"]
    fn fire_wall_plan_from_the_tables() {
        let (t, _) = tables(&read, FIRE_WALL, "Fire Wall").unwrap();
        assert_eq!((t.maker.as_str(), t.flame.as_str()), ("firewallmaker", "firewall"));
        assert_eq!((t.maker_vel, t.maker_range, t.flame_range), (12, 9, 90));
        assert_eq!(t.program, "data/hd/vfx/particles/missiles/ground_fire_big/vfx_ground_fire_firewall.particles");
        let plan = FIRE_WALL_SKILL.plan(&read).unwrap();
        assert_eq!(plan.range_s(), 3.6);
        assert!(plan.caster.is_some() || plan.caster_withheld.is_some());
    }

    #[test]
    fn source_vfx_and_spawn_wall_carry_uniform_scale() {
        let map = serde_json::json!({ "firewall": "ground_fire_big" });
        let entity_json = serde_json::json!({
            "entities": [
                {
                    "name": "default_fire",
                    "components": [
                        { "type": "VfxDefinitionComponent", "filename": "data/hd/vfx/default.particles" },
                        { "type": "UnitSourceSkillFilterComponent", "sourceSkill": "" }
                    ]
                },
                {
                    "name": "fw_fire",
                    "components": [
                        { "type": "VfxDefinitionComponent", "filename": "data/hd/vfx/fw.particles" },
                        { "type": "UnitSourceSkillFilterComponent", "sourceSkill": "Fire Wall" },
                        { "type": "TransformDefinitionComponent", "position": { "x": 0.0, "y": 1.5, "z": 0.0 }, "scale": { "x": 1.75, "y": 1.75, "z": 1.75 } }
                    ]
                }
            ]
        });
        let bytes = serde_json::to_vec(&entity_json).unwrap();
        let read = |rel: &str| {
            if rel == "data/hd/missiles/ground_fire_big.json" { Ok(bytes.clone()) } else { Err(format!("missing {rel}")) }
        };
        let (entity, vfx) = source_vfx(&read, &map, "firewall", "Fire Wall").unwrap();
        assert_eq!(entity, "ground_fire_big");
        assert_eq!(vfx.program, "data/hd/vfx/fw.particles");
        assert_eq!(vfx.offset, [0.0, 1.5, 0.0]);
        assert_eq!(vfx.scale, 1.75);
        let (_, default_vfx) = source_vfx(&read, &map, "firewall", "Other Skill").unwrap();
        assert_eq!(default_vfx.program, "data/hd/vfx/default.particles");
        assert_eq!(default_vfx.scale, 1.0);
        let t = FireWallTables {
            maker: "firewallmaker".into(),
            flame: "firewall".into(),
            maker_vel: 12,
            maker_range: 9,
            flame_range: 90,
            flame_light: Some(6),
            entity,
            program: vfx.program,
            offset: vfx.offset,
            scale: vfx.scale,
        };
        let plan = flame_plan(FIRE_WALL, "Fire Wall", &t);
        let cast = CastInput {
            origin: [0.0; 3],
            target: [10.0, 0.0, 0.0],
            facing: [1.0, 0.0, 0.0],
            release: super::super::super::cast::Release { time: 0.0, bone: "x".into(), offset: [0.0; 3] },
            release_rel: None,
            clip: "c".into(),
            clip_s: 1.0,
            caster: None,
            grid: None,
        };
        let units = spawn_wall(&plan, &cast, "Fire Wall").unwrap();
        assert!(!units.is_empty());
        assert!(units.iter().all(|u| u.motion.scale_at(0.5) == 1.75));
    }
}
