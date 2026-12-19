//! DiabPrison (skills.txt 199, Diablo's bone prison) as a castapi skill (diablo, diabskills).
//!
//! SOURCE: skills.txt 199 `srvdofunc 104` = `SKILLS_SrvDo104_DiabPrison` (D2MOO 2eef3a65 SkillMonst.cpp:1747):
//! the `summon` monster (`boneprison1`) is spawned by `MONSTERSPAWN_SpawnBonePrison` (MonsterSpawn.cpp:1532) as a
//! 4-unit formation around the **target unit**; without a target unit (or a path-target object) nothing spawns, and
//! nothing spawns when the target's room is **in town** (`DUNGEON_IsRoomInTown`). No missile, no overlay;
//! `stsound diablo_boneprison_rise`. monstats.txt `diablo` binds it to mode S3 = clip `skill3`.
//!
//! What is drawn: the `skill3` clip's two SpawnVFX `vfx_diablo_skill3_fx` on the L / R `hand_middle_01` joints
//! ([`super::diabclip`]) and its SpawnObjectEffect on both hands, and (prison) the four
//! bone prison units around the target unit: the formation, classes, spawn mode and town rule of the classic
//! reference, each class's own HD actor (`boneprisonN.json`, skill1 rise then neutral) drawn by [`actors`],
//! and the skill1 debris effects of each unit. Open (UNRESOLVED): the units are not monster registry units
//! yet (no hits, no death clip or death effects, no collision); `D2R_DIABPRISON_UNITS=0` turns them off.
//!
//! Release: AnimData DIS3HTH event frame 9 at speed 208 = 0.48 s ([`super::diabskills`]); it times only the
//! (not drawn) spawn.
use super::super::cast::{int, json_of, tsv_rows, MissilePlan, Read, SKILLS_TXT};
use super::diabclip::{clip_fx, clip_plan, clip_units, plan_clip, TIMELINES};
use super::diabskills::{diablo_release_from_tables, remember_release};
use super::{CastInput, CastSkill, EffectUnit};
use serde_json::Value;
use std::sync::{Arc, Mutex};

/// prison: the drawer of the prison units (scene hook, feature map-shadow).
#[cfg(feature = "map-shadow")]
pub mod actors;
mod debris;
pub use debris::spawn_vfx_transform;

pub const DIAB_PRISON: u32 = 199;
pub const DIAB_PRISON_NAME: &str = "DiabPrison";
pub const OFF_ENV: &str = "D2R_DIABPRISON";
/// monstats S3 -> state machine clip `skill3`.
pub const CLIP: &str = "skill3";

pub const DIAB_PRISON_SOURCES: &[&str] = &[
    "DiabPrison (source-indexed, no render acceptance)",
    "Avatars and casts",
    "D2MOO 2eef3a65 (MIT) SkillMonst.cpp SKILLS_SrvDo104_DiabPrison, MonsterSpawn.cpp MONSTERSPAWN_SpawnBonePrison",
    "data/hd/character/enemy/diablo/animation/combined.timelines skill3 (SpawnVFX / SpawnObjectEffect)",
    "data/hd/character/enemy/boneprison1.json (the summoned unit: skinned model, own state machine)",
    "data/global/animdata.d2 DIS3HTH (release), data/global/excel/monstats.txt diablo / boneprison1",
];

/// The summoned monster of the installed row (skills.txt `summon`).
static SUMMON: Mutex<Option<String>> = Mutex::new(None);

pub struct DiabPrison;
pub static DIAB_PRISON_SKILL: DiabPrison = DiabPrison;

/// The prison part of a cast that the host does not draw, with its source reasons.
pub fn prison_withheld(summon: &str) -> String {
    format!(
        "SrvDo104 / MONSTERSPAWN_SpawnBonePrison: the 4 {summon}.. units are drawn actors, not monster units: hits, the death clip and its effects, collision and kills WITHHELD (UNRESOLVED: registry kinds with the Idle AI and the S1 mode asked from monster); a cast without a target unit or on a target in town spawns nothing (SOURCE)"
    )
}
// ---------------------------------------------------------------------------------------------------------------
// prison: the bone prison units.
//
// SOURCE (D2MOO 2eef3a65, MIT): `SKILLS_SrvDo104_DiabPrison` takes the target unit (else a path-target object;
// none = nothing) and, when the target's room is not in town, calls `MONSTERSPAWN_SpawnBonePrison`, which spawns
// the formation below with `MONSTERSPAWN_SpawnFormation(.., target X, target Y, owner 0, BONEPRISON1, anim mode 8,
// formation, 0)`: one unit per record at the target's sub-tile + (x, y), formation flag 1 = the class id grows per
// record (boneprison1, 2, 3, 4), anim mode 8 = S1, record spawn types 1 (own owner) and 3 (minion of the first).
// No lifetime or timer: the units stay until killed (monstats boneprison1..4: killable, AI Idle).
// HD (installed game, `prison_evidence_dump`): data/hd/character/monsters.json maps each row to its own
// entity data/hd/character/enemy/boneprisonN.json; State_Skill1 modeId 8 plays clip `skill1` (0.667 s), the
// skill1 timeline spawns `boneprison_skill1_debris.particles` on bone `root` with a translation offset per unit.
// ---------------------------------------------------------------------------------------------------------------

/// Off switch of the prison units only (the skill3 hand effects stay): `D2R_DIABPRISON_UNITS=0`.
pub const UNITS_OFF_ENV: &str = "D2R_DIABPRISON_UNITS";
pub fn units_on() -> bool {
    std::env::var(UNITS_OFF_ENV).map_or(true, |v| v.trim() != "0")
}

/// SOURCE `MONSTERSPAWN_SpawnBonePrison` formation records: (x offset, y offset) in sub-tiles from the target
/// unit's sub-tile and the record spawn type; record i spawns class `summon` + i (formation flag 1).
pub const PRISON_FORMATION: [(i32, i32, u8); 4] = [(1, 1, 1), (1, -1, 3), (-1, -1, 3), (-1, 1, 3)];
/// SOURCE: anim mode 8 (S1) -> State_Skill1 modeId 8 -> clip `skill1` (boneprisonN_state_machine.json).
pub const PRISON_SPAWN_CLIP: &str = "skill1";
/// HYPOTHESIS: a monster mode that ends returns to neutral (NU); the prison AI (Idle) keeps it there.
pub const PRISON_IDLE_CLIP: &str = "neutral";
/// monstats2 boneprison1..4 modes mDT mNU mGH mS1 mDD (SOURCE): the clips the actor set loads.
pub const PRISON_CLIPS: [&str; 5] = ["skill1", "neutral", "gethit", "death", "dead"];
pub const MONSTERS_JSON: &str = "data/hd/character/monsters.json";
pub const MONSTATS_TXT: &str = "data/global/excel/monstats.txt";
/// HD world units per classic sub-tile (classic X = world x, Y = world z; path / missile_collision).
pub const HD_PER_SUBTILE: f32 = 2.0;

/// Sub-tile of an HD world point.
pub fn subtile(p: [f32; 3]) -> [i32; 2] {
    [(p[0] / HD_PER_SUBTILE).floor() as i32, (p[2] / HD_PER_SUBTILE).floor() as i32]
}

/// The four units of one cast: (record index = class offset, HD world feet at the sub-tile centre, SOURCE
/// `PATH_ToFP16Center`). y = the target's floor (HOST POLICY: no per-cell floor lookup).
pub fn prison_cells(target: [f32; 3]) -> [(usize, [f32; 3]); 4] {
    let c = subtile(target);
    std::array::from_fn(|i| {
        let (dx, dy, _) = PRISON_FORMATION[i];
        let (x, y) = (c[0] + dx, c[1] + dy);
        (i, [(x as f32 + 0.5) * HD_PER_SUBTILE, target[1], (y as f32 + 0.5) * HD_PER_SUBTILE])
    })
}

/// HOST POLICY (the host cast has a ground point; a classic cast on a monster sends that unit): the target unit is the
/// live monster unit whose collision disc (`radius_hd`) holds the cast point, the nearest centre first. None =
/// no target unit: nothing spawns (SOURCE: SrvDo104 returns 0). Input: (id, feet, radius HD).
pub fn prison_target(point: [f32; 3], units: &[(u64, [f32; 3], f32)]) -> Option<(u64, [f32; 3])> {
    let d2 = |p: [f32; 3]| (p[0] - point[0]).powi(2) + (p[2] - point[2]).powi(2);
    units.iter().filter(|(_, p, r)| d2(*p) <= r * r).min_by(|a, b| d2(a.1).total_cmp(&d2(b.1))).map(|(id, p, _)| (*id, *p))
}

/// Town level rectangles (HD world [x0, z0, x1, z1]) of the plan, from the monster start (viewer HOOK).
static TOWNS: Mutex<Vec<[f32; 4]>> = Mutex::new(Vec::new());
pub fn set_towns(rects: Vec<[f32; 4]>) {
    if let Ok(mut g) = TOWNS.lock() {
        *g = rects;
    }
}
/// SOURCE `DUNGEON_IsRoomInTown` stand-in: the point lies in a town level rectangle (HOST: level rectangles of the
/// plan, as monster's no-spawn rule).
pub fn in_town(p: [f32; 3]) -> bool {
    TOWNS.lock().map(|g| g.iter().any(|b| p[0] >= b[0] && p[0] < b[2] && p[2] >= b[1] && p[2] < b[3])).unwrap_or(false)
}

/// One SpawnVFX event of a prison clip (combined.timelines SOURCE).
#[derive(Clone, Debug, PartialEq)]
pub struct PrisonFx {
    pub program: String,
    pub time: f32,
    /// -1 = until the clip end (HYPOTHESIS, as diabclip).
    pub duration: f32,
    pub bone: String,
    pub attach: bool,
    /// Original SpawnVFX translation and right-handed rotation offsets in the incoming socket basis.
    pub offset: [f32; 3],
    pub rotation_degrees: [f32; 3],
    pub hard_kill: bool,
    /// Why the event is not played (None = played).
    pub withheld: Option<String>,
}

/// The SpawnVFX events of `clip` in a prison timeline file.
pub fn prison_fx(timelines: &Value, clip: &str) -> Vec<PrisonFx> {
    let mut out = Vec::new();
    for e in timelines["timelines"][clip]["animationEvents"].as_array().into_iter().flatten() {
        if e["type"] != "SpawnVFX" {
            continue;
        }
        let p: std::collections::BTreeMap<&str, &Value> = e["eventParams"].as_array().into_iter().flatten().filter_map(|x| Some((x["parameterName"].as_str()?, &x["value"]))).collect();
        let s = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let v3 = |k: &str| p.get(k).map_or([0.0; 3], |v| ["x", "y", "z"].map(|c| v[c].as_f64().unwrap_or(0.0) as f32));
        let rot = v3("rotationOffset");
        let orient = s("orientationBoneName");
        let withheld = if !orient.is_empty() {
            Some(format!("orientationBoneName {orient} not ported"))
        } else {
            None
        };
        out.push(PrisonFx {
            program: s("filename"),
            time: e["eventTimestamp"].as_f64().unwrap_or(0.0) as f32,
            duration: e["duration"].as_f64().unwrap_or(-1.0) as f32,
            bone: s("boneName"),
            attach: p.get("attachToEntity").and_then(|v| v.as_bool()).unwrap_or(false),
            offset: v3("translationOffset"),
            rotation_degrees: rot,
            hard_kill: p.get("hardKillOnTimeout").and_then(|v| v.as_bool()).unwrap_or(false),
            withheld,
        });
    }
    out
}

/// One prison class (monstats row) with its HD entity and clip events.
#[derive(Clone, Debug, PartialEq)]
pub struct PrisonClass {
    pub monstats: String,
    pub entity: String,
    pub skill1_fx: Vec<PrisonFx>,
    pub death_fx: Vec<PrisonFx>,
    /// skill1 timeline duration (s), the debris programs' plan range.
    pub skill1_tl_s: f32,
}

/// SOURCE: the formation's classes = the `summon` row and the next rows of monstats.txt (class id + record index,
/// formation flag 1); each row's HD entity from monsters.json; the clip events from the entity's combined.timelines.
pub fn prison_classes(read: Read, summon: &str) -> std::result::Result<Vec<PrisonClass>, String> {
    let rows = tsv_rows(&read(MONSTATS_TXT)?);
    let first = rows.iter().position(|r| r.get("Id").map(String::as_str) == Some(summon)).ok_or(format!("monstats.txt has no {summon}"))?;
    let base = int(&rows[first], "*hcIdx");
    let monsters = json_of(read, MONSTERS_JSON)?;
    let mut out = Vec::new();
    for i in 0..PRISON_FORMATION.len() {
        let r = rows.get(first + i).ok_or(format!("monstats.txt ends before {summon} + {i}"))?;
        let id = r.get("Id").cloned().unwrap_or_default();
        if let (Some(b), Some(h)) = (base, int(r, "*hcIdx")) {
            if h != b + i as i32 {
                return Err(format!("monstats.txt {id}: hcIdx {h}, not {summon} + {i}"));
            }
        }
        let dir = monsters[id.as_str()].as_str().ok_or(format!("{MONSTERS_JSON}: no {id}"))?;
        let entity = format!("data/hd/character/enemy/{dir}.json");
        let tl = json_of(read, &format!("data/hd/character/enemy/{dir}/animation/combined.timelines"))?;
        let skill1_tl_s = tl["timelines"][PRISON_SPAWN_CLIP]["duration"].as_f64().ok_or(format!("{dir} combined.timelines: no {PRISON_SPAWN_CLIP}"))? as f32;
        out.push(PrisonClass { monstats: id, entity, skill1_fx: prison_fx(&tl, PRISON_SPAWN_CLIP), death_fx: prison_fx(&tl, "death"), skill1_tl_s });
    }
    Ok(out)
}

/// Uniform root scale of the entity's `UnitRootComponent` entity (1 when absent; the monster rule).
pub fn root_scale(entity: &Value) -> std::result::Result<f32, String> {
    for e in entity["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        if !comps.iter().any(|c| c["type"] == "UnitRootComponent") {
            continue;
        }
        let Some(t) = comps.iter().find(|c| c["type"] == "TransformDefinitionComponent") else { return Ok(1.0) };
        let s: Vec<f32> = ["x", "y", "z"].iter().map(|k| t["scale"][k].as_f64().unwrap_or(1.0) as f32).collect();
        if (s[0] - s[1]).abs() > 1e-6 || (s[1] - s[2]).abs() > 1e-6 {
            return Err(format!("non-uniform root scale {s:?} not ported"));
        }
        return Ok(s[0]);
    }
    Ok(1.0)
}

/// A loaded prison class: the shared actor set (one per class, all its units) and its world rule.
pub struct PrisonKind {
    pub class: PrisonClass,
    pub set: Arc<crate::map_actor::ActorSet>,
    pub scale: f32,
    pub skill1_s: f32,
    pub neutral_s: f32,
}

impl PrisonKind {
    /// Row-vector world: root scale, entity root rotation, yaw, feet (the monster cow world rule).
    pub fn world(&self, heading: f32, at: [f32; 3]) -> std::result::Result<[f32; 16], String> {
        use crate::map_actor::{actor_world, facing_yaw, heading_direction, MODEL_FORWARD};
        let yaw = facing_yaw(self.set.root_rotation, MODEL_FORWARD, heading_direction(heading)).map_err(|e| format!("{e:?}"))?;
        let w = actor_world(self.set.root_rotation, yaw, at).map_err(|e| format!("{e:?}"))?;
        let s = self.scale;
        Ok(if (s - 1.0).abs() < 1e-6 { w } else { d2r_animation::multiply(&[s, 0., 0., 0., 0., s, 0., 0., 0., 0., s, 0., 0., 0., 0., 1.], &w) })
    }
    /// The clip and time of a unit at `age` s after its spawn: `skill1` once (S1 spawn mode), then `neutral`.
    pub fn pose_at(&self, age: f32) -> (&'static str, f32) {
        prison_pose_at(age, self.skill1_s, self.neutral_s)
    }
}

/// Clip and time at `age`: the spawn clip once, then the neutral clip looping (HYPOTHESIS: mode end -> NU).
pub fn prison_pose_at(age: f32, skill1_s: f32, neutral_s: f32) -> (&'static str, f32) {
    if age < skill1_s {
        (PRISON_SPAWN_CLIP, age.max(0.0))
    } else {
        (PRISON_IDLE_CLIP, if neutral_s > 0.0 { (age - skill1_s).rem_euclid(neutral_s) } else { 0.0 })
    }
}

/// HYPOTHESIS: a new monster's path heading is the zeroed allocator default 0 (`PATH_AllocDynamicPath` calloc; the
/// spawn body `D2GAME_SpawnNormalMonster` is not in the reference), so every part of the cage faces heading 0.
pub const PRISON_HEADING: f32 = 0.0;

/// The classes of the planned summon (plan) and their loaded actors (viewer start, `preload_prisons`).
static CLASSES: Mutex<Option<Vec<PrisonClass>>> = Mutex::new(None);
static KINDS: Mutex<Option<std::result::Result<Arc<Vec<PrisonKind>>, String>>> = Mutex::new(None);

pub struct ReadSource<'a>(pub Read<'a>);
impl d2r_assets::source::AssetSource for ReadSource<'_> {
    fn read(&mut self, path: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
        let b = (self.0)(path).map_err(d2r_assets::Error)?;
        Ok(d2r_assets::source::AssetBytes::new(path, b))
    }
}

fn load_kinds(read: Read, classes: &[PrisonClass]) -> std::result::Result<Arc<Vec<PrisonKind>>, String> {
    let mut src = ReadSource(read);
    let mut out = Vec::new();
    for c in classes {
        let scale = root_scale(&json_of(read, &c.entity)?)?;
        let set = crate::map_actor::ActorSet::load(&mut src, &c.entity, "lit", &PRISON_CLIPS, 0).map_err(|e| format!("{}: {e:?}", c.entity))?;
        let skill1_s = set.duration(PRISON_SPAWN_CLIP).map_err(|e| format!("{}: {e:?}", c.entity))?;
        let neutral_s = set.duration(PRISON_IDLE_CLIP).map_err(|e| format!("{}: {e:?}", c.entity))?;
        out.push(PrisonKind { class: c.clone(), set: Arc::new(set), scale, skill1_s, neutral_s });
    }
    Ok(Arc::new(out))
}

/// The prison actors of the planned classes, loaded once (plan or viewer start); the load result is kept.
pub fn prison_kinds(read: Read) -> std::result::Result<Arc<Vec<PrisonKind>>, String> {
    let mut g = KINDS.lock().map_err(|_| "prison kinds poisoned")?;
    if let Some(r) = g.as_ref() {
        return r.clone();
    }
    let classes = CLASSES.lock().map_err(|_| "prison classes poisoned")?.clone().ok_or("prison classes not planned")?;
    let r = load_kinds(read, &classes);
    *g = Some(r.clone());
    r
}

/// Load the prison actors next to the conversion when the plan
/// skipped them; `Ok` when no DiabPrison plan set its classes or the units are off.
pub fn preload_prisons(read: Read) -> std::result::Result<(), String> {
    if !units_on() || CLASSES.lock().map_or(true, |g| g.is_none()) {
        return Ok(());
    }
    prison_kinds(read).map(drop)
}

fn loaded_kinds() -> Option<std::result::Result<Arc<Vec<PrisonKind>>, String>> {
    KINDS.lock().ok().and_then(|g| g.clone())
}

/// One spawned prison unit for the drawer (actors).
pub struct PrisonTrack {
    pub kind: usize,
    pub monstats: String,
    pub set: Arc<crate::map_actor::ActorSet>,
    pub skill1_s: f32,
    pub neutral_s: f32,
    /// Spawn time after the cast start (the release, s).
    pub born: f32,
    pub world: [f32; 16],
    pub at: [f32; 3],
    pub target: u64,
}
impl PrisonTrack {
    pub fn pose_at(&self, age: f32) -> (&'static str, f32) {
        prison_pose_at(age, self.skill1_s, self.neutral_s)
    }
}

static NEW_PRISONS: Mutex<Vec<Arc<PrisonTrack>>> = Mutex::new(Vec::new());
/// Prison units created since the last call (actor hook, once per frame).
pub fn take_prisons() -> Vec<Arc<PrisonTrack>> {
    NEW_PRISONS.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default()
}

/// Position and forward direction of a prison debris socket in the posed unit.
pub fn prison_fx_anchor(kind: &PrisonKind, world: &[f32; 16], fx: &PrisonFx, t: f32) -> std::result::Result<([f32; 3], [f32; 3]), String> {
    let p = debris::socket_pose(kind, world, fx, PRISON_SPAWN_CLIP, t)?;
    Ok((p.position.to_array(), p.forward()))
}

/// The prison part of a cast: the target unit (HOST POLICY), the town rule, the four units (tracks for the drawer)
/// and their skill1 debris effects (cast units). Returns (units, policy lines).
pub fn prison_spawn(plan: &MissilePlan, cast: &CastInput, summon: &str) -> (Vec<EffectUnit>, Vec<String>) {
    if !units_on() {
        return (Vec::new(), vec![format!("prison units off ({UNITS_OFF_ENV}=0)")]);
    }
    let kinds = match loaded_kinds() {
        Some(Ok(k)) => k,
        Some(Err(e)) => return (Vec::new(), vec![format!("prison units WITHHELD (actors: {e})")]),
        None => return (Vec::new(), vec!["prison units WITHHELD (actors not loaded)".into()]),
    };
    let live: Vec<(u64, [f32; 3], f32)> = crate::map_units::live_units().into_iter().map(|u| (u.id, u.pos, u.radius_hd)).collect();
    let Some((target, at)) = prison_target(cast.target, &live) else {
        return (Vec::new(), vec![format!("no target unit under the cast point {:?} ({} live units): no prison (SOURCE SrvDo104; target pick HOST POLICY)", cast.target, live.len())]);
    };
    if in_town(at) {
        return (Vec::new(), vec![format!("target unit {target} in a town level: no prison (SOURCE DUNGEON_IsRoomInTown)")]);
    }
    let (units, tracks, notes) = prison_at_target(plan, cast, &kinds, target, at);
    let n = tracks.len();
    if let Ok(mut g) = NEW_PRISONS.lock() {
        g.extend(tracks);
    }
    let mut p = vec![format!(
        "prison: {n} {summon}.. units around target unit {target} at {at:?} (sub-tile {:?}): MONSTERSPAWN_SpawnBonePrison formation (+1,+1) (+1,-1) (-1,-1) (-1,+1) sub-tiles, class id + record (SOURCE D2MOO), sub-tile centres, spawned at the release {} s in S1 = clip skill1 then neutral (mode end -> NU HYPOTHESIS), heading 0 (zeroed path allocator HYPOTHESIS); target = the live unit whose collision disc holds the cast point (HOST POLICY); y = the target floor (HOST POLICY); skill1 SpawnVFX on the posed root socket with its original translation and rotation offsets, {} effects; NOT a monster unit yet: no hits, no death clip or death effects, no collision (UNRESOLVED, monster registry kinds asked by file); removed past the monster despawn distance from the character (monster HOST POLICY); {UNITS_OFF_ENV}=0 off",
        subtile(at), cast.release.time,
        units.len()
    )];
    p.extend(notes);
    (units, p)
}


/// Construct the original four actors and their debris for an already resolved target.
pub fn prison_at_target(plan: &MissilePlan, cast: &CastInput, kinds: &[PrisonKind], target: u64,
    at: [f32; 3]) -> (Vec<EffectUnit>, Vec<Arc<PrisonTrack>>, Vec<String>) {
    let born = cast.release.time;
    let mut units = Vec::new();
    let mut tracks = Vec::new();
    let mut notes = Vec::new();
    for (i, feet) in prison_cells(at) {
        let Some(k) = kinds.get(i) else { continue };
        let world = match k.world(PRISON_HEADING, feet) {
            Ok(w) => w,
            Err(e) => {
                notes.push(format!("{} WITHHELD (world: {e})", k.class.monstats));
                continue;
            }
        };
        tracks.push(Arc::new(PrisonTrack { kind: i, monstats: k.class.monstats.clone(), set: k.set.clone(), skill1_s: k.skill1_s, neutral_s: k.neutral_s, born, world, at: feet, target }));
        for fx in &k.class.skill1_fx {
            if let Some(w) = &fx.withheld {
                notes.push(format!("{} skill1 {} at {} s: {w}", k.class.monstats, fx.program, fx.time));
                continue;
            }
            let motion = match debris::DebrisMotion::new(k, &world, fx) {
                Ok(a) => a,
                Err(e) => {
                    notes.push(format!("{} skill1 {}: {e} (WITHHELD)", k.class.monstats, fx.program));
                    continue;
                }
            };
            let end = if fx.duration < 0.0 { k.skill1_s } else { (fx.time + fx.duration).min(k.skill1_s) };
            units.push(EffectUnit {
                missile: None,
                program: fx.program.clone(),
                anchor: motion.anchor(),
                delay_s: born + fx.time,
                life_s: (end - fx.time).max(0.0),
                offset: [0.0; 3],
                track: None,
                missile_frames: None,
                motion: Arc::new(motion),
                running_for_life: true,
                hide_at_end: fx.hard_kill,
                light: true,
                label: format!("{} {} skill1 fx {}", plan.skill_name, k.class.monstats, fx.bone),
                host_ints: Vec::new(),
                seed: None,
                policies: Vec::new(),
                model_missile: false,
            });
        }
    }
    (units, tracks, notes)
}

impl CastSkill for DiabPrison {
    fn id(&self) -> u32 {
        DIAB_PRISON
    }
    fn sources(&self) -> &'static [&'static str] {
        DIAB_PRISON_SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_DIABPRISON=0"))
    }
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skills.iter().find(|r| int(r, "*Id") == Some(DIAB_PRISON as i32)).ok_or("skills.txt has no row 199")?;
        if int(s, "srvdofunc") != Some(104) {
            return Err(format!("DiabPrison srvdofunc {:?} (only 104 ported)", int(s, "srvdofunc")));
        }
        let summon = s.get("summon").filter(|v| !v.is_empty()).ok_or("DiabPrison has no summon")?.clone();
        let (release, _, note) = diablo_release_from_tables(read, DIAB_PRISON_NAME)?;
        let prison = if units_on() { Some(prison_classes(read, &summon)) } else { None };
        remember_release(DIAB_PRISON, release, note);
        let tl = json_of(read, TIMELINES)?;
        let (fx, dur) = clip_fx(&tl, CLIP)?;
        let first = fx.iter().find(|f| f.played()).ok_or(format!("{CLIP}: no playable clip effect"))?;
        // The skill's own program is the clip effect (the summoned units are not drawn): the top plan names it.
        let mut plan = clip_plan(DIAB_PRISON, DIAB_PRISON_NAME, &first.program, dur);
        plan_clip(read, &mut plan, CLIP)?;
        // prison: the debris programs of the units' skill1 clips are bound at start (cast units); the actors load
        // here or, under the first plan pass, next to the conversion (`preload_prisons`).
        match prison {
            Some(Ok(classes)) => {
                let mut seen: Vec<String> = plan.all().into_iter().map(|p| p.program.clone()).collect();
                for c in &classes {
                    for f in c.skill1_fx.iter().filter(|f| f.withheld.is_none()) {
                        if !seen.contains(&f.program) {
                            seen.push(f.program.clone());
                            plan.subs.push(super::unit_sub(clip_plan(plan.skill, &plan.skill_name, &f.program, c.skill1_tl_s)));
                        }
                    }
                }
                if let Ok(mut g) = CLASSES.lock() {
                    *g = Some(classes);
                }
                if !crate::map_particles::cast::pack_plans() {
                    if let Err(e) = prison_kinds(read) {
                        println!("906 skill DiabPrison prison units WITHHELD ({e})");
                    }
                }
            }
            Some(Err(e)) => {
                if let Ok(mut g) = KINDS.lock() {
                    *g = Some(Err(e));
                }
            }
            None => {}
        }
        if let Ok(mut g) = SUMMON.lock() {
            *g = Some(summon);
        }
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        let (mut units, policies) = clip_units(plan, cast);
        if units.is_empty() {
            return Some(Err(format!("DiabPrison: no clip effect to play ({})", policies.join("; "))));
        }
        let summon = SUMMON.lock().ok().and_then(|g| g.clone()).unwrap_or_else(|| "boneprison1".into());
        let mut p = policies;
        let (prisons, notes) = prison_spawn(plan, cast, &summon);
        units.extend(prisons);
        p.extend(notes);
        p.push(prison_withheld(&summon));
        p.push(format!("release {} s = AnimData DIS3HTH (times the spawn only); {OFF_ENV}=0 turns the skill off", cast.release.time));
        units[0].policies = p;
        Some(Ok(units))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The DiabPrison spawn plays its clip's SpawnVFX with the event's translation offset (diabclip clip units).
    #[test]
    fn spawn_applies_the_clip_translation_offset() {
        use super::super::diabclip::{assert_fixture_offsets, offset_fixture, OFFSET_FIXTURE_LOCK};
        let _g = OFFSET_FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (plan, cast) = offset_fixture(0x1210_0199, CLIP);
        let units = DIAB_PRISON_SKILL.spawn(&plan, &cast).unwrap().unwrap();
        assert_fixture_offsets(&units);
    }

    fn root() -> std::path::PathBuf {
        std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    #[test]
    fn withheld_line_names_the_reasons() {
        let l = prison_withheld("boneprison1");
        assert!(l.contains("WITHHELD") && l.contains("target unit") && l.contains("town") && l.contains("UNRESOLVED"));
    }

    /// prison: SOURCE formation (MONSTERSPAWN_SpawnBonePrison) at the target's sub-tile centres.
    #[test]
    fn prison_formation_around_the_target() {
        assert_eq!(subtile([10.7, 3.0, -5.2]), [5, -3]);
        let cells = prison_cells([10.7, 3.0, -5.2]);
        // target sub-tile (5, -3); sub-tile centres (c + 0.5) * 2 HD.
        let want = [(0, [13.0, 3.0, -3.0]), (1, [13.0, 3.0, -7.0]), (2, [9.0, 3.0, -7.0]), (3, [9.0, 3.0, -3.0])];
        assert_eq!(cells, want);
        assert_eq!(PRISON_FORMATION.iter().map(|r| r.2).collect::<Vec<_>>(), vec![1, 3, 3, 3], "owner, then minions");
    }

    /// prison: HOST POLICY target pick: the unit whose disc holds the point, nearest centre first; none outside.
    #[test]
    fn prison_target_is_the_unit_under_the_point() {
        let units = [(7, [0.0, 0.0, 0.0], 3.0), (9, [4.0, 0.0, 0.0], 3.0), (11, [40.0, 0.0, 0.0], 3.0)];
        assert_eq!(prison_target([2.5, 0.0, 0.0], &units), Some((9, [4.0, 0.0, 0.0])));
        assert_eq!(prison_target([1.0, 0.0, 0.5], &units), Some((7, [0.0, 0.0, 0.0])));
        assert_eq!(prison_target([20.0, 0.0, 0.0], &units), None, "no unit under the point: no prison");
    }

    #[test]
    fn prison_pose_rises_then_stands() {
        assert_eq!(prison_pose_at(0.2, 0.6667, 0.0333), ("skill1", 0.2));
        let (c, t) = prison_pose_at(0.7, 0.6667, 0.0333);
        assert_eq!(c, "neutral");
        assert!((0.0..0.0333).contains(&t));
        set_towns(vec![[0.0, 0.0, 10.0, 10.0]]);
        assert!(in_town([5.0, 0.0, 5.0]) && !in_town([15.0, 0.0, 5.0]));
        set_towns(Vec::new());
    }

    #[test]
    fn prison_fx_events_keep_offsets() {
        let tl = serde_json::json!({"timelines": {"skill1": {"duration": 0.6667, "animationEvents": [
            {"type": "SpawnVFX", "eventTimestamp": 0.033, "duration": -1.0, "eventParams": [
                {"parameterName": "filename", "value": "d.particles"}, {"parameterName": "boneName", "value": "root"}, {"parameterName": "attachToEntity", "value": true},
                {"parameterName": "translationOffset", "value": {"x": -2.75, "y": 0.0, "z": -0.4}}, {"parameterName": "rotationOffset", "value": {"x": 0.0, "y": 0.0, "z": 0.0}}]},
            {"type": "SpawnVFX", "eventTimestamp": 0.0, "eventParams": [
                {"parameterName": "filename", "value": "d.particles"}, {"parameterName": "boneName", "value": "root"},
                {"parameterName": "translationOffset", "value": {"x": 3.0, "y": 0.0, "z": 0.0}}, {"parameterName": "rotationOffset", "value": {"x": 0.0, "y": 0.0, "z": 2.0}}]},
            {"type": "PlaySoundById", "eventTimestamp": 0.0, "eventParams": []}]}}});
        let fx = prison_fx(&tl, "skill1");
        assert_eq!(fx.len(), 2);
        assert_eq!((fx[0].offset, fx[0].time, fx[0].attach, fx[0].withheld.clone()), ([-2.75, 0.0, -0.4], 0.033, true, None));
        assert_eq!(fx[1].rotation_degrees, [0.0, 0.0, 2.0]);
        assert!(fx[1].withheld.is_none());
    }

    /// prison (installed game through CascLib): the classes, entities and debris events of the formation, and the
    /// four actors with their clips and debris anchors.
    #[test]
    #[ignore = "reads the installed game through CascLib (D2R_CASCLIB)"]
    fn prison_classes_from_the_installed_tables() {
        use d2r_assets::source::AssetSource;
        let casc = std::sync::Mutex::new(d2r_assets::casc::CascSource::locate().unwrap());
        let read = |p: &str| -> std::result::Result<Vec<u8>, String> { casc.lock().unwrap().read(p).map(|a| a.bytes().to_vec()).map_err(|e| format!("{p}: {e:?}")) };
        let classes = prison_classes(&read, "boneprison1").unwrap();
        let ids: Vec<&str> = classes.iter().map(|c| c.monstats.as_str()).collect();
        assert_eq!(ids, ["boneprison1", "boneprison2", "boneprison3", "boneprison4"]);
        assert_eq!(classes[2].entity, "data/hd/character/enemy/boneprison3.json");
        for c in &classes {
            let played: Vec<&PrisonFx> = c.skill1_fx.iter().filter(|f| f.withheld.is_none()).collect();
            eprintln!("{} skill1 {:?} death {:?}", c.monstats, c.skill1_fx.iter().map(|f| (f.time, f.offset, f.withheld.clone())).collect::<Vec<_>>(), c.death_fx.iter().map(|f| (&f.program, &f.bone)).collect::<Vec<_>>());
            assert!(!played.is_empty() && played.iter().all(|f| f.program.ends_with("boneprison_skill1_debris.particles") && f.bone == "root"));
            assert!((c.skill1_tl_s - 0.6667).abs() < 1e-3);
        }
        assert!(classes.iter().flat_map(|c| &c.skill1_fx).all(|f| f.withheld.is_none()));
        // load_kinds, not the cached prison_kinds: a parallel plan test may have stored its own result.
        let kinds = load_kinds(&read, &classes).unwrap();
        for k in kinds.iter() {
            assert!((k.skill1_s - 0.6667).abs() < 1e-3 && k.neutral_s > 0.0, "{} clips", k.class.monstats);
            let w = k.world(PRISON_HEADING, [100.0, 0.0, 100.0]).unwrap();
            for fx in k.class.skill1_fx.iter().filter(|f| f.withheld.is_none()) {
                let (a, d) = prison_fx_anchor(k, &w, fx, fx.time).unwrap();
                eprintln!("{} scale {} root {:?} fx offset {:?} -> anchor {a:?} dir {d:?}", k.class.monstats, k.scale, k.set.root_rotation, fx.offset);
                let r = ((a[0] - 100.0).powi(2) + (a[2] - 100.0).powi(2)).sqrt();
                assert!(r < 8.0, "debris anchor {r} HD from the unit");
            }
        }
    }


    #[test]
    #[ignore = "reads the installed tables (.local/extracted with data/global/animdata.d2)"]
    fn diab_prison_plan_from_the_tables() {
        let p = DIAB_PRISON_SKILL.plan(&read).unwrap();
        // The top plan names the first played skill3 effect (the hand SpawnObjectEffect since objfx); the other
        // skill3 programs (and the prison debris, when the installed HD files are readable) are subs.
        let all: Vec<String> = p.all().into_iter().map(|x| x.program.clone()).collect();
        assert!(p.program.contains("/diablo/vfx_diablo_skill3_"), "{}", p.program);
        assert!(all.iter().any(|x| x == "data/hd/vfx/particles/character/enemy/diablo/vfx_diablo_skill3_fx.particles"), "{all:?}");
        assert_eq!(SUMMON.lock().unwrap().as_deref(), Some("boneprison1"));
        let r = super::super::diabskills::diablo_release(crate::map_avatar::AvatarId::Diablo, DIAB_PRISON).unwrap();
        assert_eq!(r.0.time, 0.48);
    }

    /// prison evidence dump (installed game through CascLib): the HD entity of each boneprison row
    /// (`data/hd/character/monsters.json`), its state machine (stateId, modeId, clip), clip durations and the
    /// clip timeline events.
    #[test]
    #[ignore = "reads the installed game through CascLib (D2R_CASCLIB)"]
    fn prison_evidence_dump() {
        use d2r_assets::source::AssetSource;
        let mut casc = d2r_assets::casc::CascSource::locate().unwrap();
        fn rd(c: &mut d2r_assets::casc::CascSource, p: &str) -> Option<serde_json::Value> {
            c.read(p).ok().and_then(|a| serde_json::from_slice(a.bytes()).ok())
        }
        let monsters = rd(&mut casc, "data/hd/character/monsters.json").expect("monsters.json");
        let mut entities = std::collections::BTreeSet::new();
        fn walk(v: &serde_json::Value, path: &str, out: &mut Vec<(String, String)>) {
            match v {
                serde_json::Value::Object(o) => o.iter().for_each(|(k, x)| walk(x, &format!("{path}/{k}"), out)),
                serde_json::Value::Array(a) => a.iter().enumerate().for_each(|(i, x)| walk(x, &format!("{path}/{i}"), out)),
                serde_json::Value::String(s) => out.push((path.to_string(), s.clone())),
                _ => {}
            }
        }
        let mut all = Vec::new();
        walk(&monsters, "", &mut all);
        for (k, v) in &all {
            if k.to_ascii_lowercase().contains("boneprison") || v.to_ascii_lowercase().contains("boneprison") {
                eprintln!("monsters.json {k} = {v}");
                if v.ends_with(".json") { entities.insert(v.clone()); } else { entities.insert(format!("data/hd/character/enemy/{v}.json")); }
            }
        }
        for e in &entities {
            let Some(ent) = rd(&mut casc, e) else { eprintln!("{e}: not readable"); continue };
            let mut f = Vec::new();
            walk(&ent, "", &mut f);
            for (k, v) in f.iter().filter(|(_, v)| v.contains('/') || v.contains('.')) {
                eprintln!("{e} {k} = {v}");
            }
            let sm = f.iter().find(|(k, _)| k.ends_with("state_machine_filename")).map(|x| x.1.clone());
            let Some(sm) = sm.and_then(|p| rd(&mut casc, &p).map(|j| (p, j))) else { continue };
            for st in sm.1["states"].as_array().into_iter().flatten() {
                eprintln!("{} state {} {} id {} mode {} skill {} clips {}", sm.0, st["name"], st["_name"], st["stateId"], st["modeId"], st["skillIndex"], st["animationBindings"]);
            }
            for a in sm.1["animations"].as_array().into_iter().flatten() {
                eprintln!("{} animation {} {} loop {} {}", sm.0, a["name"], a["filename"], a["loopCount"], a["type"]);
            }
            for t in sm.1["transitions"].as_array().into_iter().flatten() {
                eprintln!("{} transition {}", sm.0, t);
            }
            let dir = e.trim_end_matches(".json");
            if let Some(tl) = rd(&mut casc, &format!("{dir}/animation/combined.timelines")) {
                for (clip, t) in tl["timelines"].as_object().into_iter().flatten() {
                    for ev in t["animationEvents"].as_array().into_iter().flatten() {
                        let params: Vec<String> = ev["eventParams"].as_array().into_iter().flatten().map(|p| format!("{}={}", p["parameterName"].as_str().unwrap_or("?"), p["value"])).collect();
                        eprintln!("{dir} timeline {clip} t {} {} {}", ev["eventTimestamp"], ev["type"], params.join(" "));
                    }
                }
            }
            // monstats2 boneprison modes: mDT mNU mGH mS1 mDD (death, neutral, gethit, skill1, dead).
            let clips: Vec<String> = ["death", "neutral", "gethit", "skill1", "dead"].map(String::from).to_vec();
            let refs: Vec<&str> = clips.iter().map(|s| s.as_str()).collect();
            let mp = ["_lod0.model", ".model"].iter().map(|x| format!("{dir}/torso{x}")).find(|p| casc.read(p).is_ok());
            eprintln!("{dir} torso model {mp:?}");
            if let Some(m) = mp.and_then(|p| casc.read(&p).ok()) {
                match crate::prepared::mesh::parts(m.bytes()) {
                    Ok(parts) => for g in &parts { eprintln!("{dir}/torso.model part {} vertices {}", g.name, g.positions.len() / 3); },
                    Err(err) => eprintln!("{dir}/torso.model parts: {err:?}"),
                }
            }
            match crate::map_actor::ActorSet::load(&mut casc, e, "lit", &refs, 0) {
                Ok(set) => for c in &clips { eprintln!("{e} clip {c} duration {:?}", set.duration(c).ok()); },
                Err(err) => eprintln!("{e} actor load: {err}"),
            }
        }
    }
}
