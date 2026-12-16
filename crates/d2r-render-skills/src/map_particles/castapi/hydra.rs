//! Hydra (skills.txt 62) ports the internal C++ Hydra scene to castapi. Its scheduler, layout,
//! pose order and visibility windows are distinct from the classic D2MOO summon and AI rules below.
//!
//! What is ported (labels as printed with the first cast):
//! - Summon (SOURCE, D2MOO SkillSor.cpp:1116 `SKILLS_SrvDo144_Hydra`): three units hydra1 / hydra2 / hydra3
//!   (`summon` + i) at the subtile offsets (-1,-1), (0,0), (1,-1) of the target point, x -> world x, y -> world
//!   z (diablo rule), 2 world units per subtile (Missile speed60 rule; the reference scene used a preview
//!   grid, listed as an open difference). The town refusal (`DUNGEON_IsRoomInTown`) is not applied: the viewer
//!   casts in the camp (HOST POLICY).
//! - Born = cast start + the cast clip's AnimationReleasePoint (reference scene: 1/3 s = hth_cast release).
//! - Life = skills.txt Param1 + (lvl - 1) * Param2 frames at 25 Hz (AI param = game frame + that, D2MOO); the
//!   reference scene's 10 s.
//! - AI (D2MOO AiThink.cpp:13631 `AITHINK_Fn086_Hydra`, reference scheduler loop PORT): first think at
//!   ceil((born + skill2) * 25); target within 25 subtiles and roll < 60 -> attack1 (ceil(dur * 25 - 1e-4)
//!   ticks), else idle 10 ticks; roll = D2Seed recurrence seeded per head (reference fixture: head index + 1;
//!   here a global head counter + 1, HOST POLICY, so the first cast plays the reference seeds 1, 2, 3).
//! - Shot: release at the attack1 AnimationReleasePoint (0.4 s), pushed only before the end of life; flight
//!   to the target at the hydra missile speed (missiles.txt `hydra` Vel, classic conversion), owner stop at
//!   min(Range, distance / speed) (reference owner-stop rule); TrackReleasePoint blend from the release offset
//!   (0, 6, 0) x root scale 0.8 to the entity offset (reference y = 4 + 0.8 * max(0, 1 - age / 0.5)).
//! - Impact: missiles.txt `ExplosionMissile` -> missiles.json entity program at the target, entity offset.
//! - Head fire: every VfxDefinitionComponent attached to a bone of the species entity (`hydra<n>.json`),
//!   following the bone each tick; the decal at the head position (reference scene). `__a_MonsterState` 1
//!   while alive, 0 from the end of life (reference live-state correction, wiki Technical/Hydra source scene).
//!   Retired at life + the death timeline duration (reference 11.233333 s; hardKillOnDestroy true).
//! - Muzzle: the attack1 SpawnVFX event (vfx_hydra1_muzzleFlash, bone Head_JawSHJnt, 0.45 s).
//! - Pose: skill2, then neutral looping, attack1 during an attack, death from the end of life (reference
//!   HeadPose order); visible from skill2 + 0.3 s to life + 0.63 s (layer 8 events, reference Visible()).
//! - Target (ON by default, [`target`]): every head runs the D2 pet AI on the
//!   live monster units each game frame (tick ticker): nearest live monster within the
//!   `AIUTIL_FindAiTarget` scan (35), Fn086 fires below 25 (SOURCE, D2MOO); no monster in range = no bolt.
//!   The head turns to its target at the attack; the bolt flies its full Range toward the target and
//!   collide's unit path ends it at a contact (hit effect + hit sound there).
//!   `D2R_HYDRA_TARGET=0` = the former behaviour: the reference fixture schedule against a stationary target
//!   fixture beyond the heads along the cast direction (AUTHORED placement, reference distance).
use super::super::cast::{caster_plan, hd_missile, int, json_of, tsv_rows, missile_unit_plan, Creation, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
use super::super::diablo::CLASSIC_HZ;
use super::{unit_sub, CastInput, CastSkill, CastTicker, Fixed, EffectMotion, Straight, TickCtx, TickOut, EffectUnit};
use serde_json::Value;
use std::sync::{Arc, Mutex};

#[cfg(feature = "map-shadow")]
pub mod actors;
/// The game server's hydra units drive the heads in the connected client.
pub mod server;
pub mod target;

/// The species actor (map_actor, feature map-shadow); without it the skill is withheld.
#[cfg(feature = "map-shadow")]
pub use crate::map_actor::ActorSet as HydraActorSet;
#[cfg(not(feature = "map-shadow"))]
pub struct HydraActorSet {
    pub root_rotation: [f32; 4],
}
#[cfg(not(feature = "map-shadow"))]
impl HydraActorSet {
    const OFF: &'static str = "Hydra needs the actor feature map-shadow";
    pub fn load(_: &mut dyn d2r_assets::source::AssetSource, _: &str, _: &str, _: &[&str], _: u32) -> std::result::Result<Self, String> {
        Err(Self::OFF.into())
    }
    pub fn duration(&self, _: &str) -> std::result::Result<f32, String> {
        Err(Self::OFF.into())
    }
    pub fn pose_matrices(&self, _: &str, _: f32) -> std::result::Result<d2r_animation::Pose, String> {
        Err(Self::OFF.into())
    }
    pub fn bone_names(&self) -> Vec<&str> {
        Vec::new()
    }
    pub fn bone_index(&self, _: &str) -> Option<usize> {
        None
    }
}

/// Row-vector world of a head: entity root scale, then the actor world (root rotation, yaw about +Y,
/// translation; map_actor `actor_world`).
fn world(scale: f32, root_rotation: [f32; 4], yaw: f32, at: [f32; 3]) -> std::result::Result<[f32; 16], String> {
    let s = [scale, 0., 0., 0., 0., scale, 0., 0., 0., 0., scale, 0., 0., 0., 0., 1.];
    let r = d2r_animation::compose(&d2r_animation::Transform { flags: 2, translation: [0.; 3], rotation: root_rotation, scale: [1., 0., 0., 0., 1., 0., 0., 0., 1.] }).map_err(|e| format!("{e:?}"))?;
    let (sn, c) = (yaw * 0.5).sin_cos();
    let y = d2r_animation::compose(&d2r_animation::Transform { flags: 3, translation: at, rotation: [0., sn, 0., c], scale: [1., 0., 0., 0., 1., 0., 0., 0., 1.] }).map_err(|e| format!("{e:?}"))?;
    Ok(d2r_animation::multiply(&d2r_animation::multiply(&s, &r), &y))
}

pub const HYDRA_SKILL: u32 = 62;
/// Off switch of the impact (ON by default). The impact program runs under the hitend hit-effect host profile
/// (WeaponState 0, no scene hit = the impact capture inputs); without it only the root layer lives (the former
/// withhold reason: the impact capture has layers 2/4/6/10/12/14 alive).
pub const IMPACT_ENV: &str = "D2R_HYDRA_IMPACT";
pub fn impact_on() -> bool {
    !std::env::var(IMPACT_ENV).is_ok_and(|v| v == "0")
}

/// Bone of an entity attachment: exact name, else case-insensitive (PORT reference scene: case-insensitive spine-name
/// resolution, entity `spine_05SHJnt` -> skeleton `Spine_05SHJnt`, bones 7..10).
pub fn bone_of(set: &HydraActorSet, name: &str) -> Option<usize> {
    set.bone_index(name).or_else(|| set.bone_names().iter().position(|b| b.eq_ignore_ascii_case(name)))
}
/// Off switch of the live monster targeting (ON by default); `=0` = the reference fixture schedule against the
/// stationary target fixture (the behaviour before 2026-11-20).
pub const TARGET_ENV: &str = "D2R_HYDRA_TARGET";
/// World units per subtile (Missile speed60 / Endless map generator rule).
pub const SUBTILE_WORLD: f32 = 2.0;
/// PORT reference scene: group point (-3.3, 0, 0) (middle head) to target (0, 0, 5.6) at 0.75 world per subtile
/// = hypot(3.3, 5.6) / 0.75 = 6.5 / 0.75 subtiles.
pub const TARGET_SUBTILES: f32 = 6.5 / 0.75;
/// D2MOO SrvDo144 offsets (x, y) of hcIdx summon + i.
pub const OFFSETS: [(i32, i32); 3] = [(-1, -1), (0, 0), (1, -1)];
/// D2MOO Fn086: think range (subtiles), attack chance (%), idle ticks.
pub const THINK_RANGE: f32 = 25.0;
pub const ATTACK_CHANCE: u32 = 60;
pub const IDLE_TICKS: i32 = 10;
pub const MONSTER_STATE: &str = "__a_MonsterState";
/// PORT reference live-state correction: Neutral (1) while alive, Death (0) after.
pub const STATE_ALIVE: i32 = 1;
pub const STATE_DEAD: i32 = 0;
/// Mesh layer 8 visibility events (skill2 visible=true, death visible=false), read from the timelines.
const LAYER: i64 = 8;

pub const HYDRA_SOURCES: &[&str] = &[
    "Hydra",
    "Hydra source scene",
    "Hydra cast spiral",
    "SKILLS_SrvDo144_Hydra",
    "Hydra component review",
    "reference Hydra scene package",
    "internal C++ Hydra scene implementation (scheduler, layout, pose order, visibility windows)",
    "actor clip durations and events",
    "scheduler range controls",
    "single-group fixture with 20 shots",
    "Fire Bolt projectile reference",
    "D2MOO 2eef3a65 SkillSor.cpp:1116 SKILLS_SrvDo144_Hydra, AiThink.cpp:13631 AITHINK_Fn086_Hydra",
];

pub struct Hydra;
pub static HYDRA: Hydra = Hydra;

// ------------------------------------------------------------------ tables ----

/// One attached program of a species entity (EntityAttachmentDefinitionComponent + VfxDefinitionComponent).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Attach {
    pub program: String,
    pub bone: String,
    pub hard_kill_on_destroy: bool,
}

/// One summoned species (monstats row + HD entity + timelines).
#[derive(Clone, Debug, serde::Serialize)]
pub struct Species {
    pub monster: String,
    pub entity: String,
    pub root_scale: f32,
    pub attachments: Vec<Attach>,
    /// attack1 AnimationReleasePoint (time, offset).
    pub release: (f32, [f32; 3]),
    /// attack1 SpawnVFX (time, program, bone).
    pub muzzle: (f32, String, String),
    /// Layer 8 shown at this skill2 time; hidden at this death time.
    pub show_s: f32,
    pub hide_s: f32,
    /// Death timeline duration (VFX retire after the life).
    pub death_timeline_s: f32,
    /// attack1 timeline duration (muzzle range).
    pub attack1_timeline_s: f32,
}

/// Everything Hydra reads from the installed tables.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Tables {
    pub life_frames: i32,
    pub pet_max: Option<i32>,
    pub species: Vec<Species>,
    pub missile: MissilePlan,
    pub impact: MissilePlan,
    /// missiles.txt `HitSound` of the head missile (the contact event for sound).
    pub hit_sound: Option<String>,
}

/// Reader adapter of the framework reader for asset loaders.
pub struct ReadSource<'a>(pub Read<'a>);
impl d2r_assets::source::AssetSource for ReadSource<'_> {
    fn read(&mut self, path: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
        let b = (self.0)(path).map_err(d2r_assets::Error)?;
        Ok(d2r_assets::source::AssetBytes::new(path, b))
    }
}

fn entity_vfx(def: &Value, path: &str, filter_name: &str) -> std::result::Result<(String, [f32; 3]), String> {
    // Port of the cast `missile_unit_plan` entity rule: entities with a program, a UnitSourceSkillFilter naming another
    // skill skipped, identity rotation/scale required, exactly one pick.
    let mut picks = Vec::new();
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        let of = |t: &str| comps.iter().find(|c| c["type"] == t).copied();
        let Some(file) = of("VfxDefinitionComponent").and_then(|c| c["filename"].as_str()).filter(|f| !f.is_empty()) else { continue };
        let filter = of("UnitSourceSkillFilterComponent").and_then(|c| c["sourceSkill"].as_str()).unwrap_or("");
        if !filter.is_empty() && filter != filter_name {
            continue;
        }
        let t = of("TransformDefinitionComponent");
        let v3 = |k: &str, d: [f32; 3]| t.map_or(d, |t| [t[k]["x"].as_f64().unwrap_or(0.) as f32, t[k]["y"].as_f64().unwrap_or(0.) as f32, t[k]["z"].as_f64().unwrap_or(0.) as f32]);
        let q = t.map_or([0., 0., 0., 1.], |t| ["x", "y", "z", "w"].map(|c| t["orientation"][c].as_f64().unwrap_or(0.) as f32));
        if q != [0., 0., 0., 1.] || v3("scale", [1.; 3]) != [1.; 3] {
            return Err(format!("{path}: entity transform rotation/scale not ported"));
        }
        picks.push((file.to_string(), v3("position", [0.; 3])));
    }
    match picks.len() {
        1 => Ok(picks.remove(0)),
        0 => Err(format!("{path}: no program")),
        n => Err(format!("{path}: {n} programs, selection UNRESOLVED")),
    }
}

fn event_params<'v>(e: &'v Value) -> impl Fn(&str) -> Option<&'v Value> + 'v {
    move |n: &str| e["eventParams"].as_array().into_iter().flatten().find(|p| p["parameterName"] == n).map(|p| &p["value"])
}

fn timeline_events<'v>(t: &'v Value, clip: &str, kind: &str) -> Vec<&'v Value> {
    t["timelines"][clip]["animationEvents"].as_array().into_iter().flatten().filter(|e| e["type"] == kind).collect()
}

fn load_species(read: Read, monster: &str) -> std::result::Result<Species, String> {
    let entity = format!("data/hd/character/enemy/{monster}.json");
    let def = json_of(read, &entity)?;
    let mut root_scale = None;
    let mut attachments = Vec::new();
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        let of = |t: &str| comps.iter().find(|c| c["type"] == t).copied();
        if of("UnitRootComponent").is_some() {
            if let Some(t) = of("TransformDefinitionComponent") {
                let s: Vec<f32> = ["x", "y", "z"].iter().map(|c| t["scale"][c].as_f64().unwrap_or(1.0) as f32).collect();
                if s[0] != s[1] || s[1] != s[2] {
                    return Err(format!("{entity}: non-uniform root scale not ported"));
                }
                root_scale = Some(s[0]);
            }
        }
        let Some(v) = of("VfxDefinitionComponent") else { continue };
        let Some(file) = v["filename"].as_str().filter(|f| !f.is_empty()) else { continue };
        let bone = of("EntityAttachmentDefinitionComponent").and_then(|a| a["targetbone"].as_str()).ok_or(format!("{entity}: {file} without an attachment bone"))?;
        attachments.push(Attach { program: file.to_string(), bone: bone.to_string(), hard_kill_on_destroy: v["hardKillOnDestroy"].as_bool().unwrap_or(false) });
    }
    let timelines_path = format!("data/hd/character/enemy/{monster}/animation/combined.timelines");
    let t = json_of(read, &timelines_path)?;
    let one = |clip: &str, kind: &str| -> std::result::Result<&Value, String> {
        let v = timeline_events(&t, clip, kind);
        match v.len() {
            1 => Ok(v[0]),
            n => Err(format!("{timelines_path}: {clip} has {n} {kind} events (one ported)")),
        }
    };
    let rel = one("attack1", "AnimationReleasePoint")?;
    let o = event_params(rel)("offset").map_or([0.; 3], |v| ["x", "y", "z"].map(|c| v[c].as_f64().unwrap_or(0.) as f32));
    let release = (rel["eventTimestamp"].as_f64().ok_or("release time")? as f32, o);
    let fx = one("attack1", "SpawnVFX")?;
    let p = event_params(fx);
    let muzzle = (
        fx["eventTimestamp"].as_f64().ok_or("muzzle time")? as f32,
        p("filename").and_then(Value::as_str).ok_or("muzzle filename")?.to_string(),
        p("boneName").and_then(Value::as_str).ok_or("muzzle bone")?.to_string(),
    );
    let layer = |clip: &str, visible: bool| -> Option<f32> {
        timeline_events(&t, clip, "SetSingleMeshLayerVisibility")
            .into_iter()
            .filter(|e| {
                let p = event_params(e);
                p("meshRenderLayer").and_then(Value::as_i64) == Some(LAYER) && p("visible").and_then(Value::as_bool) == Some(visible)
            })
            .filter_map(|e| e["eventTimestamp"].as_f64().map(|v| v as f32))
            .reduce(f32::min)
    };
    Ok(Species {
        monster: monster.to_string(),
        entity,
        root_scale: root_scale.ok_or(format!("{monster}: root TransformDefinition scale"))?,
        attachments,
        release,
        muzzle,
        show_s: layer("skill2", true).ok_or(format!("{timelines_path}: skill2 layer 8 show event"))?,
        hide_s: layer("death", false).ok_or(format!("{timelines_path}: death layer 8 hide event"))?,
        death_timeline_s: t["timelines"]["death"]["duration"].as_f64().ok_or(format!("{timelines_path}: death duration"))? as f32,
        attack1_timeline_s: t["timelines"]["attack1"]["duration"].as_f64().ok_or(format!("{timelines_path}: attack1 duration"))? as f32,
    })
}

fn program_plan(name: &str, program: &str, offset: [f32; 3], range_frames: f32, light: Option<i32>) -> MissilePlan {
    MissilePlan {
        skill: HYDRA_SKILL,
        skill_name: "Hydra".into(),
        creation: Creation::Single,
        missile: name.to_string(),
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames,
        accel: 0,
        light,
        explosion: None,
        always_explode: false,
        entity: name.to_string(),
        program: program.to_string(),
        offset,
        programs: Vec::new(),
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
    }
}

/// The Hydra chain from the installed tables; `Err` names the first missing link.
pub fn tables(read: Read) -> std::result::Result<Tables, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(HYDRA_SKILL as i32)).ok_or("skills.txt has no Hydra row")?;
    if int(s, "srvdofunc") != Some(144) {
        return Err(format!("Hydra srvdofunc {:?} (only 144 ported)", int(s, "srvdofunc")));
    }
    let lvl = super::super::cast::SKILL_LEVEL;
    let life_frames = int(s, "Param1").unwrap_or(0) + (lvl - 1) * int(s, "Param2").unwrap_or(0);
    if life_frames <= 0 {
        return Err("Hydra Param1 life".into());
    }
    // petmax `par3` (SKILLS_EvaluateSkillFormula); only the plain parN reference is read.
    let pet_max = s.get("petmax").and_then(|v| v.strip_prefix("par")).and_then(|n| n.parse::<usize>().ok()).and_then(|n| int(s, &format!("Param{n}")));
    let summon = s.get("summon").filter(|v| !v.is_empty()).ok_or("Hydra summon")?;
    let monstats = tsv_rows(&read("data/global/excel/monstats.txt")?);
    let base = monstats.iter().find(|r| r.get("Id").map(String::as_str) == Some(summon.as_str())).ok_or(format!("monstats.txt has no {summon}"))?;
    let idx = int(base, "*hcIdx").ok_or(format!("{summon} *hcIdx"))?;
    let mut species = Vec::new();
    for i in 0..OFFSETS.len() as i32 {
        let row = monstats.iter().find(|r| int(r, "*hcIdx") == Some(idx + i)).ok_or(format!("monstats.txt has no hcIdx {}", idx + i))?;
        let id = row.get("Id").cloned().unwrap_or_default();
        if row.get("AI").map(String::as_str) != Some("Hydra") {
            return Err(format!("{id}: AI {:?} (only Hydra = Fn086 ported)", row.get("AI")));
        }
        species.push(load_species(read, &id)?);
    }
    let sum_skill = s.get("sumskill1").filter(|v| !v.is_empty()).ok_or("Hydra sumskill1")?;
    let ms = skills.iter().find(|r| r.get("skill") == Some(sum_skill)).ok_or(format!("skills.txt has no {sum_skill}"))?;
    let mname = ms.get("srvmissile").filter(|v| !v.is_empty()).ok_or(format!("{sum_skill} srvmissile"))?;
    let missiles = tsv_rows(&read(MISSILES_TXT)?);
    let map = json_of(read, MISSILES_JSON)?;
    let row = |name: &str| missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some(name)).ok_or(format!("missiles.txt has no row {name}"));
    let m = row(mname)?;
    if int(m, "pSrvDoFunc") != Some(1) {
        return Err(format!("missile {mname} pSrvDoFunc {:?} (only 1 ported)", int(m, "pSrvDoFunc")));
    }
    let missile = missile_unit_plan(read, &map, m, HYDRA_SKILL, sum_skill, Creation::Single, 0)?;
    let xname = missile.explosion.clone().ok_or(format!("missile {mname} has no ExplosionMissile"))?;
    let x = row(&xname)?;
    let xentity = hd_missile(&map, &xname).ok_or(format!("{MISSILES_JSON} has no entry for {xname}"))?;
    let xpath = format!("data/hd/missiles/{xentity}.json");
    let (xprog, xoff) = entity_vfx(&json_of(read, &xpath)?, &xpath, sum_skill)?;
    let mut impact = program_plan(&xname, &xprog, xoff, int(x, "Range").filter(|r| *r > 0).ok_or(format!("{xname} Range"))? as f32, int(x, "Light"));
    impact.entity = xentity;
    let hit_sound = m.get("HitSound").filter(|v| !v.is_empty()).cloned();
    Ok(Tables { life_frames, pet_max, species, missile, impact, hit_sound })
}

// ---------------------------------------------------------------- scheduler ----

/// Inputs of the reference scheduler (C++ constructor loop), all times in seconds.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// World units per subtile (reference fixture 0.75, viewer [`SUBTILE_WORLD`]).
    pub grid: f32,
    pub speed: f32,
    pub range_s: f32,
    pub life_s: f32,
    pub release_s: f32,
}

/// One summoned head of the schedule.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Head {
    pub species: usize,
    pub position: [f32; 3],
    /// Born time (s, schedule clock).
    pub born: f32,
    pub yaw: f32,
    pub seed: u64,
    pub skill2: f32,
    pub attack1: f32,
    /// Attack start times (schedule clock).
    pub attacks: Vec<f32>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Shot {
    pub head: usize,
    pub start: f32,
    pub hit: f32,
    pub from: [f32; 3],
    pub to: [f32; 3],
}

/// PORT of the reference head layout: group point + offset x grid, yaw toward the target.
pub fn layout(group: [f32; 3], born: f32, grid: f32, target: Option<[f32; 3]>, facing: [f32; 3], first_seed: u64, skill2: &[f32], attack1: &[f32]) -> Vec<Head> {
    OFFSETS
        .iter()
        .enumerate()
        .map(|(i, (ox, oy))| {
            let position = [group[0] + *ox as f32 * grid, group[1], group[2] + *oy as f32 * grid];
            let yaw = match target {
                Some(t) => (t[0] - position[0]).atan2(t[2] - position[2]),
                None => facing[0].atan2(facing[2]),
            };
            Head { species: i, position, born, yaw, seed: first_seed + i as u64, skill2: skill2[i % skill2.len()], attack1: attack1[i % attack1.len()], attacks: Vec::new() }
        })
        .collect()
}

/// D2Seed step of the reference scheduler: rng = (rng >> 32) + 0x6AC690C5 * (u32)rng.
pub fn seed_step(rng: u64) -> u64 {
    (rng >> 32).wrapping_add(0x6AC6_90C5u64.wrapping_mul(rng as u32 as u64))
}

/// PORT of the reference scheduler loop (f32 arithmetic as in the C++ scene): fills `attacks` of every
/// head and returns the shots sorted by start.
pub fn schedule(heads: &mut [Head], target: Option<[f32; 3]>, r: &Rules) -> Vec<Shot> {
    let mut shots = Vec::new();
    for (i, h) in heads.iter_mut().enumerate() {
        h.attacks.clear();
        let mut rng = h.seed;
        let mut tick = ((h.born + h.skill2) * 25.0).ceil() as i32;
        let end = ((h.born + r.life_s) * 25.0).floor() as i32;
        while tick < end {
            rng = seed_step(rng);
            let roll = (rng as u32) % 100;
            let near = target.map(|t| ((t[0] - h.position[0]).hypot(t[2] - h.position[2]), t));
            match near {
                Some((distance, t)) if distance / r.grid < THINK_RANGE && roll < ATTACK_CHANCE => {
                    let at = tick as f32 / 25.0;
                    h.attacks.push(at);
                    let release = at + r.release_s;
                    if release < h.born + r.life_s {
                        shots.push(Shot { head: i, start: release, hit: release + r.range_s.min(distance / r.speed), from: h.position, to: t });
                    }
                    tick += (h.attack1 * 25.0 - 1e-4).ceil() as i32;
                }
                _ => tick += IDLE_TICKS,
            }
        }
    }
    shots.sort_by(|a, b| a.start.total_cmp(&b.start));
    shots
}

/// PORT of the reference `HeadPose`: (clip, clip time) at head age `age` (clip durations from the animations).
pub fn head_pose(h: &Head, neutral: f32, death: f32, life_s: f32, age: f32) -> (&'static str, f32) {
    head_pose_with(h, &h.attacks, neutral, death, life_s, age)
}

/// [`head_pose`] with the attack start times `attacks` (schedule clock; the live AI's list).
pub fn head_pose_with(h: &Head, attacks: &[f32], neutral: f32, death: f32, life_s: f32, age: f32) -> (&'static str, f32) {
    let age = age.max(0.0);
    if age < h.skill2 {
        return ("skill2", age);
    }
    if age >= life_s {
        return ("death", (age - life_s).min(death));
    }
    let clock = h.born + age;
    for at in attacks {
        if clock >= *at && clock < at + h.attack1 {
            return ("attack1", clock - at);
        }
    }
    ("neutral", (age - h.skill2) % neutral)
}

// ------------------------------------------------------------ live heads ----

/// The loaded species actors (shared by the bone motions and the actor hook; one load per run).
pub struct Actors {
    pub sets: Vec<Arc<HydraActorSet>>,
}
static ACTORS: Mutex<Option<Arc<Actors>>> = Mutex::new(None);
static TABLES: Mutex<Option<Tables>> = Mutex::new(None);
/// Heads created by casts, taken by the actor hook (`take_heads`).
static NEW_HEADS: Mutex<Vec<Arc<HeadTrack>>> = Mutex::new(Vec::new());
static HEAD_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub const CLIPS: [&str; 4] = ["skill2", "neutral", "attack1", "death"];

fn load_actors(read: Read, t: &Tables) -> std::result::Result<Arc<Actors>, String> {
    if let Some(a) = ACTORS.lock().map_err(|_| "hydra actors poisoned")?.clone() {
        return Ok(a);
    }
    let mut src = ReadSource(read);
    let mut sets = Vec::new();
    for s in &t.species {
        let set = HydraActorSet::load(&mut src, &s.entity, "lit", &CLIPS, 0).map_err(|e| format!("{}: {e:?}", s.entity))?;
        sets.push(Arc::new(set));
    }
    let a = Arc::new(Actors { sets });
    *ACTORS.lock().map_err(|_| "hydra actors poisoned")? = Some(a.clone());
    Ok(a)
}

/// The actors of the planned tables (a plan made under
/// `cast::pack_plans` skips them); `Ok` when no Hydra plan set its tables.
pub fn preload_actors(read: Read) -> std::result::Result<(), String> {
    let Some(t) = TABLES.lock().map_err(|_| "hydra tables poisoned")?.clone() else { return Ok(()) };
    load_actors(read, &t).map(drop)
}

/// The loaded actors (after the viewer start), for the actor hook.
pub fn actors() -> Option<Arc<Actors>> {
    ACTORS.lock().ok().and_then(|g| g.clone())
}

/// Heads created since the last call (actor hook, once per frame).
pub fn take_heads() -> Vec<Arc<HeadTrack>> {
    NEW_HEADS.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default()
}

/// One live head: its schedule, actor and world (shared by its bone motions and the actor hook).
pub struct HeadTrack {
    pub head: Head,
    pub set: Arc<HydraActorSet>,
    pub neutral: f32,
    pub death: f32,
    pub life_s: f32,
    /// Visible window (head age): layer 8 shown at skill2 time, hidden at life + death time.
    pub visible: (f32, f32),
    /// VFX retire (head age): life + the death timeline duration.
    pub retire: f32,
    /// Row-vector world: root scale, yaw about +Y, translation (the birth yaw).
    pub world: [f32; 16],
    pub root_scale: f32,
    pub root_rotation: [f32; 4],
    /// Live AI state ([`target`]): attacks and turns decided while the head lives.
    pub live: Mutex<HeadLive>,
    cache: Mutex<Option<((u32, usize), Arc<Vec<[f32; 16]>>)>>,
    /// Layer 8 hide time and the death timeline duration after the life (`visible` and
    /// `retire` at the local life), for a life the server ends ([`End`]).
    pub hide_s: f32,
    pub timeline_s: f32,
    /// The server's end of this head's life (connected client, [`server`]).
    pub end: Mutex<End>,
}

/// The life end of a head in server mode. The life stays open until the head's server unit
/// dies (DEATH `0x69` or removal `0x0A`). The ticker turns that moment into a head age ([`HeadTrack::settle`]).
/// A head that no server unit bound ends at its local life. A bound head whose unit never dies ends at
/// [`SERVER_LIFE_CAP`] times the local life (AUTHORED fallback).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct End {
    /// Server mode with the server death on: the life waits for the server.
    pub server: bool,
    /// A server unit bound this head.
    pub bound: bool,
    /// The bound unit died or left; the next ticker frame records the age.
    pub signalled: bool,
    /// The head age (s) at which the life ended.
    pub at: Option<f32>,
}

impl End {
    /// The life (head age, s) as known now: the recorded end, an open server life (the cap), or else the local life.
    pub fn life_now(&self, life_s: f32) -> f32 {
        self.at.unwrap_or(if self.server { life_s * SERVER_LIFE_CAP } else { life_s })
    }
    /// The end of the life once it is known; outside server mode, the local life.
    pub fn ended_at(&self, life_s: f32) -> Option<f32> {
        self.at.or((!self.server).then_some(life_s))
    }
    /// Ticker, at head age `age`: a signalled death ends the life now, no earlier than the end of the spawn clip
    /// (`skill2`). An unbound head ends at its local life. Returns the age when this call recorded it.
    pub fn settle(&mut self, age: f32, life_s: f32, skill2: f32) -> Option<f32> {
        if !self.server || self.at.is_some() {
            return None;
        }
        let at = if self.signalled {
            age.max(skill2)
        } else if !self.bound && age >= life_s {
            life_s
        } else {
            return None;
        };
        self.at = Some(at);
        Some(at)
    }
    /// The end (unit age) of a head unit started at head age `age0`: the recorded end plus the death timeline.
    pub fn unit_end(&self, timeline_s: f32, age0: f32) -> Option<f32> {
        self.server.then_some(())?;
        Some(self.at? + timeline_s - age0)
    }
    /// `__a_MonsterState` at head age `age` in server mode: alive until the recorded end.
    pub fn state_at(&self, age: f32) -> Option<(&'static str, i32)> {
        self.server.then_some(())?;
        Some((MONSTER_STATE, if self.at.is_some_and(|at| age >= at) { STATE_DEAD } else { STATE_ALIVE }))
    }
}

/// AUTHORED: a bound head whose server unit sends no DEATH ends at this many local lives.
pub const SERVER_LIFE_CAP: f32 = 2.0;
/// `D2R_HYDRA_SERVER_DEATH=0`: the heads keep the local life in server mode (as before).
pub const SERVER_DEATH_ENV: &str = "D2R_HYDRA_SERVER_DEATH";

pub fn server_death_on() -> bool {
    !std::env::var(SERVER_DEATH_ENV).is_ok_and(|v| v == "0")
}

/// Attacks and turns of a live head (schedule clock, s).
#[derive(Clone, Debug, Default)]
pub struct HeadLive {
    pub attacks: Vec<f32>,
    /// (from clock, yaw atan2(dx, dz)).
    pub turns: Vec<(f32, f32)>,
}

impl HeadTrack {
    pub fn end_state(&self) -> End {
        self.end.lock().map(|e| *e).unwrap_or_default()
    }
    /// The life (head age, s) as known now: the recorded end, an open server life (the cap), or
    /// else the local life.
    pub fn life_now(&self) -> f32 {
        self.end_state().life_now(self.life_s)
    }
    /// The end of the life (head age) once it is known; outside server mode, the local life.
    pub fn ended_at(&self) -> Option<f32> {
        self.end_state().ended_at(self.life_s)
    }
    /// The visible window and the retire age for the life as known now.
    pub fn visible_now(&self) -> (f32, f32) {
        (self.visible.0, self.life_now() + self.hide_s)
    }
    pub fn retire_now(&self) -> f32 {
        self.life_now() + self.timeline_s
    }
    /// A server unit bound this head.
    pub fn bind(&self) {
        if let Ok(mut e) = self.end.lock() {
            e.bound = true;
        }
    }
    /// The bound server unit died or left.
    pub fn signal_end(&self) {
        if let Ok(mut e) = self.end.lock() {
            e.signalled = true;
        }
    }
    /// Records the end of the life. A signalled
    /// server death ends it now, no earlier than the end of the spawn clip. An unbound head ends at its local life.
    /// Returns the age when this call recorded it.
    pub fn settle(&self, age: f32) -> Option<f32> {
        self.end.lock().ok()?.settle(age, self.life_s, self.head.skill2)
    }
    /// (clip, clip time) at head age `age`: the fixture schedule's attacks, else the live AI's.
    pub fn pose_at(&self, age: f32) -> (&'static str, f32) {
        let live = self.live.lock().map(|l| l.attacks.clone()).unwrap_or_default();
        let life = self.life_now();
        if live.is_empty() {
            return head_pose(&self.head, self.neutral, self.death, life, age);
        }
        head_pose_with(&self.head, &live, self.neutral, self.death, life, age)
    }
    /// Yaw at head age `age`: the last live turn at or before it, else the birth yaw.
    pub fn yaw_at(&self, age: f32) -> f32 {
        let clock = self.head.born + age;
        self.live.lock().ok().and_then(|l| l.turns.iter().rev().find(|t| t.0 <= clock).map(|t| t.1)).unwrap_or(self.head.yaw)
    }
    /// Row-vector world at head age `age` (the live yaw).
    pub fn world_at(&self, age: f32) -> [f32; 16] {
        if self.live.lock().map(|l| l.turns.is_empty()).unwrap_or(true) {
            return self.world;
        }
        world(self.root_scale, self.root_rotation, self.yaw_at(age), self.head.position).unwrap_or(self.world)
    }
    fn live_len(&self) -> usize {
        self.live.lock().map(|l| l.attacks.len() + l.turns.len()).unwrap_or(0)
    }
    /// Bone world matrices (row-vector, world space) at head age `age`, cached per value of `age`.
    pub fn bone_worlds(&self, age: f32) -> std::result::Result<Arc<Vec<[f32; 16]>>, String> {
        let key = (age.to_bits(), self.live_len());
        if let Ok(g) = self.cache.lock() {
            if let Some((k, v)) = g.as_ref() {
                if *k == key {
                    return Ok(v.clone());
                }
            }
        }
        let (clip, t) = self.pose_at(age);
        let d = self.set.duration(clip).map_err(|e| format!("{e:?}"))?;
        let pose = self.set.pose_matrices(clip, t.clamp(0.0, d)).map_err(|e| format!("{e:?}"))?;
        let world = self.world_at(age);
        let v: Arc<Vec<[f32; 16]>> = Arc::new(pose.world.iter().map(|w| d2r_animation::multiply(w, &world)).collect());
        if let Ok(mut g) = self.cache.lock() {
            *g = Some((key, v.clone()));
        }
        Ok(v)
    }
    pub fn shown(&self, age: f32) -> bool {
        let visible = self.visible_now();
        age >= visible.0 && age < visible.1
    }
}

/// Rotation of a row-vector matrix's upper 3x3 (scale removed) as a quaternion (x, y, z, w).
pub fn quat_of(m: &[f32; 16]) -> [f32; 4] {
    let row = |r: usize| {
        let v = [m[r * 4], m[r * 4 + 1], m[r * 4 + 2]];
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
        v.map(|c| c / l)
    };
    let (a, b, c) = (row(0), row(1), row(2));
    // Row-vector basis rows = rotated axes; column-vector matrix R = transpose.
    let (m00, m01, m02, m10, m11, m12, m20, m21, m22) = (a[0], b[0], c[0], a[1], b[1], c[1], a[2], b[2], c[2]);
    let tr = m00 + m11 + m22;
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    };
    let l = q.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-12);
    q.map(|c| c / l)
}

/// A program attached to a bone of a head: owner = the bone's world position and rotation each tick.
pub struct BoneMotion {
    pub track: Arc<HeadTrack>,
    pub bone: usize,
    /// Head age at the unit start.
    pub age0: f32,
    pub anchor: [f32; 3],
}
impl BoneMotion {
    fn bone_world(&self, t: f32) -> Option<[f32; 16]> {
        self.track.bone_worlds(self.age0 + t).ok().and_then(|v| v.get(self.bone).copied())
    }
}
impl EffectMotion for BoneMotion {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let yaw = self.track.yaw_at(self.age0 + t);
        let dir = [yaw.sin(), 0.0, yaw.cos()];
        match self.bone_world(t) {
            Some(w) => ([w[12] - self.anchor[0], w[13] - self.anchor[1], w[14] - self.anchor[2]], dir),
            None => ([0.0; 3], dir),
        }
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn rotation_at(&self, t: f32) -> Option<[f32; 4]> {
        self.bone_world(t).map(|w| quat_of(&w))
    }
    fn range_end(&self) -> Option<f32> {
        self.track.end_unit(self.age0)
    }
    fn host_int_at(&self, t: f32) -> Option<(&'static str, i32)> {
        self.track.state_at(self.age0 + t)
    }
}

/// A head's decal. It rests at the anchor and ends with the head's server life.
pub struct HeadFixed {
    pub dir: [f32; 3],
    pub track: Arc<HeadTrack>,
}
impl EffectMotion for HeadFixed {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        ([0.0; 3], self.dir)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn range_end(&self) -> Option<f32> {
        self.track.end_unit(0.0)
    }
    fn host_int_at(&self, t: f32) -> Option<(&'static str, i32)> {
        self.track.state_at(t)
    }
}

impl HeadTrack {
    /// A head unit started at head age `age0` ends at the recorded end of the life plus the
    /// death timeline (unit age). None while the server life is open, or outside server mode (the unit keeps its own
    /// life).
    pub fn end_unit(&self, age0: f32) -> Option<f32> {
        self.end_state().unit_end(self.timeline_s, age0)
    }
    /// `__a_MonsterState` at head age `age` in server mode, alive until the recorded end.
    pub fn state_at(&self, age: f32) -> Option<(&'static str, i32)> {
        self.end_state().state_at(age)
    }
}

// -------------------------------------------------------------- the skill ----

/// Live monster targeting ON (default); off = the reference fixture schedule.
pub fn live_on() -> bool {
    !std::env::var(TARGET_ENV).is_ok_and(|v| v == "0")
}

fn live_policies(t: &Tables) -> Vec<String> {
    use target::{AWARE_RANGE, FIRE_RANGE};
    let reach = t.missile.speed_world_per_s * t.missile.range_s();
    vec![
        "summon: SKILLS_SrvDo144_Hydra (D2MOO SkillSor.cpp:1116) three units hcIdx summon + i at subtile offsets (-1,-1),(0,0),(1,-1) of the target point (SOURCE); town refusal not applied (HOST POLICY: the viewer casts in the camp)".into(),
        format!("life: Param1 {} frames / 25 Hz = {} s (SOURCE)", t.life_frames, t.life_frames as f32 / CLASSIC_HZ),
        format!("target: live monster units, nearest within the AIUTIL_FindAiTarget scan {AWARE_RANGE} (non-evil owner, SelectHostileTarget: D2 distance (min + 2 max) / 2 with the target SizeX, strictly nearer replaces; SOURCE D2MOO AiUtil.cpp); scan order = registry order, line of sight and monstats threat not applied (HYPOTHESIS); {TARGET_ENV}=0 = the former fixture schedule"),
        format!("AI: AITHINK_Fn086_Hydra: target distance < {FIRE_RANGE} and roll < {ATTACK_CHANCE} -> attack1 on it, else idle {IDLE_TICKS} frames; the roll only when a target is in range (SOURCE); first think ceil((born + skill2) * 25), attack ceil(attack1 * 25) frames, D2Seed per head (reference scheduler PORT); no monster in range = no bolt"),
        format!("bolt: missiles.txt {} Vel {} -> {} world/s x Range {} frames = {reach} HD = {} subtiles (SOURCE); STATED (reported Amazon Basin estimate) about 14 2/3 yards = 22 subtiles at 2/3 yard per subtile (HYPOTHESIS); fire distance {FIRE_RANGE} subtiles = 16 2/3 yards", t.missile.missile, t.missile.vel, t.missile.speed_world_per_s, t.missile.range_frames, reach / SUBTILE_WORLD),
        "aim: the head turns to the target at the attack start, at once (HYPOTHESIS: HD turn speed UNRESOLVED); the bolt leaves at the attack1 release point toward the target's position at that frame (its last position if it died), straight for its full Range (no wall test: open difference)".into(),
        format!("hit: collide unit path (missiles.txt CollideType of {}): the contact ends the bolt, hitend places ExplosionMissile {} there and queues the hit sound {:?}; 1 damage (AUTHORED); a bolt that hits nothing ends at its Range without an impact (HYPOTHESIS)", t.missile.missile, t.impact.missile, t.hit_sound),
        "head fire: every bone attachment of the species entity (SOURCE), owner = bone world each tick; __a_MonsterState 1 while alive, 0 after the life (reference PORT); retired at life + death timeline".into(),
        "muzzle: attack1 SpawnVFX (SOURCE timeline) on its bone at each live attack; effect.isRunning for the rest of the attack1 clip (HYPOTHESIS)".into(),
        "sound: appear / death clips queued at the cast (sound summon event); attack clips decided live are not in that event (SummonEvent takes the clip list at the cast start: open difference)".into(),
    ]
}

fn policies(t: &Tables, target: Option<[f32; 3]>) -> Vec<String> {
    vec![
        "summon: SKILLS_SrvDo144_Hydra (D2MOO SkillSor.cpp:1116) three units hcIdx summon + i at subtile offsets (-1,-1),(0,0),(1,-1) of the target point (SOURCE); town refusal not applied (HOST POLICY: the viewer casts in the camp)".into(),
        format!("units: {SUBTILE_WORLD} world per subtile (Missile speed60 rule; reference scene preview grid 0.75 renderer units = open difference)"),
        format!("life: Param1 {} frames / 25 Hz = {} s (SOURCE); D2MOO death at AI param < game frame (+1 frame) UNRESOLVED", t.life_frames, t.life_frames as f32 / CLASSIC_HZ),
        "AI: AITHINK_Fn086_Hydra (AiThink.cpp:13631): target < 25 subtiles and roll < 60 -> attack1, else idle 10 ticks; reference scheduler loop PORT (first think ceil((born + skill2) * 25), D2Seed recurrence); seed = global head counter + 1 (HOST POLICY; the first cast plays the reference seeds 1, 2, 3)".into(),
        match target {
            Some(p) => format!("target: stationary fixture at {:?}, {TARGET_SUBTILES} subtiles beyond the middle head along the cast direction (distance PORT reference scene, placement AUTHORED; {TARGET_ENV}=0 turns it off)", p),
            None => format!("target: none ({TARGET_ENV}=0); every think idles (Fn086 without a target)"),
        },
        format!("contact: a shot that reaches the target fixture before its Range queues one hit event at the hit time (HitSound {:?} -> sound via take_hit_events; wall false)", t.hit_sound),
        format!("shot: missiles.txt {} Vel {} -> {} world/s, Range {} frames; owner stop at min(Range, distance / speed) (reference owner-stop rule PORT); TrackReleasePoint 0.5 s from the release offset x root scale (reference y = 4 + 0.8 * max(0, 1 - age / 0.5) PORT)", t.missile.missile, t.missile.vel, t.missile.speed_world_per_s, t.missile.range_frames),
        if impact_on() {
            format!("impact: ExplosionMissile {} -> {} at each shot's owner stop, at its hit time (entity offset {:?}, Range {} frames, as the collide wall-hit units; PORT){}; light from the impact row; {IMPACT_ENV}=0 turns it off", t.impact.missile, t.impact.program, t.impact.offset, t.impact.range_frames, super::super::hitend::impact_policy(&t.impact.program))
        } else {
            format!("impact: OFF ({IMPACT_ENV}=0)")
        },
        "head fire: every bone attachment of the species entity (SOURCE; hydra2/3 name six ambientFire attachments, the reference scene drew four = open difference), owner = bone world position + rotation each tick; decal at the head position (reference scene PORT); __a_MonsterState 1 while alive, 0 after the life (reference live-state correction PORT; D2R writer UNRESOLVED); retired at life + death timeline (hardKillOnDestroy, reference 11.233333 s PORT); entity root scale 0.8 not applied to the programs (no owner scale input; reference scene drew under the scaled bone world, UNRESOLVED)".into(),
        "muzzle: attack1 SpawnVFX (SOURCE timeline) on its bone; effect.isRunning for the rest of the attack1 clip (HYPOTHESIS), then its particles finish".into(),
        "pet max: skills.txt petmax par3 read; PLAYERPETS_AddSummonedPet limit behaviour outside the local D2MOO subset: not applied (UNRESOLVED)".into(),
        "sound: none".into(),
    ]
}

impl CastSkill for Hydra {
    fn id(&self) -> u32 {
        HYDRA_SKILL
    }
    fn sources(&self) -> &'static [&'static str] {
        HYDRA_SOURCES
    }
    fn withheld(&self) -> Option<&'static str> {
        (!cfg!(feature = "map-shadow")).then_some("Hydra needs the actor feature map-shadow (summoned heads)")
    }
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        let t = tables(read)?;
        let mut plan = t.missile.clone();
        plan.skill_name = "Hydra".into();
        let mut seen = std::collections::BTreeSet::new();
        seen.insert(plan.program.to_ascii_lowercase());
        if impact_on() && seen.insert(t.impact.program.to_ascii_lowercase()) {
            // Live/server shots resolve `ExplosionMissile = fireexplode` through `CastFx::hit_effects`,
            // which matches `SubRole::WallHit`.
            plan.subs.push(crate::map_particles::cast::SubPlan {
                role: crate::map_particles::cast::SubRole::WallHit,
                plan: t.impact.clone(),
            });
        }
        // Every head-attached program, once each (first wins).
        let mut programs: Vec<MissilePlan> = Vec::new();
        let life = t.life_frames as f32;
        for s in &t.species {
            for a in &s.attachments {
                programs.push(program_plan(&format!("hydra_{}", a.program.rsplit('/').next().unwrap_or(&a.program)), &a.program, [0.0; 3], life, None));
            }
        }
        for s in &t.species {
            // Muzzle runs for the rest of the attack1 timeline (HYPOTHESIS, see the policies).
            let frames = ((s.attack1_timeline_s - s.muzzle.0).max(0.0) * CLASSIC_HZ).max(1.0);
            programs.push(program_plan(&format!("hydra_{}", s.muzzle.1.rsplit('/').next().unwrap_or(&s.muzzle.1)), &s.muzzle.1, [0.0; 3], frames, None));
        }
        for p in programs {
            if seen.insert(p.program.to_ascii_lowercase()) {
                plan.subs.push(unit_sub(p));
            }
        }
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skills.iter().find(|r| int(r, "*Id") == Some(HYDRA_SKILL as i32)).ok_or("skills.txt has no Hydra row")?;
        match caster_plan(read, s) {
            Ok(c) => plan.caster = c,
            Err(e) => plan.caster_withheld = Some(e),
        }
        // The species actors drive the head fire bones and the actor hook (loaded once per run; without them the
        // skill is withheld with the load error). first HOOK (prep C4): not in the conversion's plan (the
        // pack does not use them); the viewer loads them next to the conversion (`preload_actors`).
        if !crate::map_particles::cast::pack_plans() {
            load_actors(read, &t)?;
        }
        if let Ok(mut g) = TABLES.lock() {
            *g = Some(t);
        }
        Ok(plan)
    }
    fn pack_host(&self, plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
        // Standing programs (head fire, decal, muzzle, impact): owner at rest, the alive monster state set.
        (plan.speed_world_per_s == 0.0).then(|| crate::prepared::packaging::SimulationHost(Arc::new(Standing { range_frames: plan.range_frames, program: plan.program.clone() })))
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        Some(spawn(plan, cast))
    }
    fn ticker(&self, plan: &MissilePlan, _cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        // The heads of the spawn just run (live targeting only).
        let (ai, tracks, species) = PENDING_LIVE.lock().ok()?.take()?;
        let mut plan = plan.clone();
        plan.subs.clear();
        Some(Box::new(HydraTicker { ai, tracks, species, plan, attacks: 0, shots: 0 }))
    }
}

/// Heads of the last live-target spawn, taken by `ticker` right after it (frame thread).
type PendingLive = (target::LiveAi, Vec<Arc<HeadTrack>>, Vec<Species>);
static PENDING_LIVE: Mutex<Option<PendingLive>> = Mutex::new(None);

/// One bolt from `from` along `dir` for the full Range (live targeting); `rel` = release offset (TrackReleasePoint).
pub fn shot_unit(plan: &MissilePlan, from: [f32; 3], dir: [f32; 3], rel: [f32; 3], delay_s: f32) -> EffectUnit {
    let range_s = plan.range_s();
    EffectUnit {
        program: plan.program.clone(),
        anchor: from,
        delay_s,
        life_s: range_s,
        offset: plan.offset,
        track: plan.track_transition.map(|tt| (tt, rel)),
        missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
        motion: Arc::new(Straight { dir, speed: plan.speed_world_per_s, range_s }),
        running_for_life: false,
        hide_at_end: false,
        light: true,
        label: "Hydra missile".into(),
        policies: Vec::new(),
        host_ints: Vec::new(),
        seed: None,
    }
}

/// tick ticker of one cast's heads against the live monsters ([`target`]).
pub struct HydraTicker {
    pub ai: target::LiveAi,
    pub tracks: Vec<Arc<HeadTrack>>,
    pub species: Vec<Species>,
    pub plan: MissilePlan,
    pub attacks: usize,
    pub shots: usize,
}
impl CastTicker for HydraTicker {
    fn frame(&mut self, frame: u32, _ctx: &TickCtx) -> TickOut {
        use target::{Cand, Event};
        let cands: Vec<Cand> = crate::map_units::live_units().into_iter().map(|u| Cand { id: u.id, pos: u.pos, size_x: u.size[0] as i32, live: true }).collect();
        let pos_of = |id: u64| crate::map_units::unit(id).filter(|u| u.live()).map(|u| u.pos);
        // The server attacks of this cast's bound units, before the step queues their bolts.
        let mut events = Vec::new();
        if self.ai.server {
            for (head, aim) in server::take_attacks(&self.tracks) {
                events.extend(self.ai.server_attack(head, frame, aim));
            }
            // A server death (or the local life of an unbound head) ends the head's life now.
            let clock = frame as f32 / CLASSIC_HZ;
            for (i, t) in self.tracks.iter().enumerate() {
                if let Some(at) = t.settle(clock - t.head.born) {
                    let e = t.end_state();
                    println!(
                        "906 skill Hydra head {i}: life ended at head age {at:.2} s ({}; local life {:.2} s)",
                        if e.signalled { "its server unit died" } else { "no server unit bound: the local life" },
                        t.life_s
                    );
                }
            }
        }
        let (stepped, done) = self.ai.step(frame, &cands, &pos_of);
        // In server mode the cast ends once every head's life has ended and nothing is pending.
        let done = done
            || (self.ai.server
                && self.ai.idle()
                && self.tracks.iter().all(|t| t.ended_at().is_some_and(|at| frame as f32 / CLASSIC_HZ >= t.head.born + at)));
        events.extend(stepped);
        let mut units = Vec::new();
        for e in events {
            match e {
                Event::Attack { head, at_s, yaw, target, distance } => {
                    if let Ok(mut l) = self.tracks[head].live.lock() {
                        l.attacks.push(at_s);
                        l.turns.push((at_s, yaw));
                    }
                    self.attacks += 1;
                    if self.attacks == 1 && self.ai.server {
                        println!("906 skill Hydra server attack: head {head} (cast clock {at_s:.2} s, yaw {yaw:.2})");
                    } else if self.attacks == 1 {
                        println!("906 skill Hydra live target: head {head} attacks unit {target} at AI distance {distance} (cast clock {at_s:.2} s, {} monster(s) live)", cands.len());
                    }
                }
                Event::Muzzle { head, age0 } => {
                    let track = &self.tracks[head];
                    let sp = &self.species[track.head.species];
                    let (mt, mprog, mbone) = &sp.muzzle;
                    if let Some(bone) = bone_of(&track.set, mbone) {
                        let mut u = shot_unit(&self.plan, track.head.position, [0.0, 0.0, 1.0], [0.0; 3], 0.0);
                        u.program = mprog.clone();
                        u.offset = [0.0; 3];
                        u.track = None;
                        u.missile_frames = None;
                        u.life_s = (track.head.attack1 - mt).max(0.0);
                        u.motion = Arc::new(BoneMotion { track: track.clone(), bone, age0, anchor: track.head.position });
                        u.running_for_life = true;
                        u.label = "Hydra muzzle".into();
                        units.push(u);
                    }
                }
                Event::Shot { head, from, dir, .. } => {
                    let sp = &self.species[self.tracks[head].head.species];
                    let rel = sp.release.1.map(|c| c * sp.root_scale);
                    units.push(shot_unit(&self.plan, from, dir, rel, 0.0));
                    self.shots += 1;
                }
            }
        }
        TickOut { units, done }
    }
}

/// Pack simulation of a standing Hydra program: identity owner at the origin, `__a_MonsterState` alive.
pub struct Standing {
    pub range_frames: f32,
    /// Program path: its hitend hit-effect host profile (the impact) is applied as in the live instance.
    pub program: String,
}
/// [`Standing`] under the native seed rule with this root word (the pack's
/// seed-variant sampling covers the Hydra standing programs; was the static floor only).
struct StandingSeeded {
    standing: Standing,
    root_word: u32,
}
impl crate::prepared::packaging::EffectSimulation for StandingSeeded {
    fn instance(&self, program: Arc<d2r_particles::pvm::EffectProgram>) -> std::result::Result<d2r_particles::pvm::EffectInstance, String> {
        self.standing.instance_with(program, d2r_particles::pvm::SeedPolicy::Native { root_word: self.root_word })
    }
    fn before_frame(&self, inst: &mut d2r_particles::pvm::EffectInstance, frame: usize) {
        use crate::prepared::packaging::EffectSimulation as _;
        self.standing.before_frame(inst, frame);
    }
    fn label(&self) -> String {
        use crate::prepared::packaging::EffectSimulation as _;
        format!("{}, native root word {}", self.standing.label(), self.root_word)
    }
}
impl crate::prepared::packaging::EffectSimulation for Standing {
    fn instance(&self, program: Arc<d2r_particles::pvm::EffectProgram>) -> std::result::Result<d2r_particles::pvm::EffectInstance, String> {
        self.instance_with(program, d2r_particles::pvm::SeedPolicy::Reference)
    }
    fn reseeded(&self, root_word: u32) -> Option<crate::prepared::packaging::SimulationHost> {
        let standing = Standing { range_frames: self.range_frames, program: self.program.clone() };
        Some(crate::prepared::packaging::SimulationHost(Arc::new(StandingSeeded { standing, root_word })))
    }
    fn before_frame(&self, inst: &mut d2r_particles::pvm::EffectInstance, _frame: usize) {
        inst.set_owner_pose([0.0; 3], [0.0, 0.0, 0.0, 1.0]);
    }
    fn label(&self) -> String {
        format!("hydra standing owner, __a_MonsterState {STATE_ALIVE}, range {} frames, program {}", self.range_frames, self.program)
    }
    fn complete_label(&self) -> bool {
        true // `range_frames` and `program` are both in `label()`
    }
}
impl Standing {
    fn instance_with(&self, program: Arc<d2r_particles::pvm::EffectProgram>, seed: d2r_particles::pvm::SeedPolicy) -> std::result::Result<d2r_particles::pvm::EffectInstance, String> {
        let mut cfg = d2r_particles::pvm::InstanceConfig {
            seed,
            slot_rule: d2r_particles::pvm::SlotRule::ReferenceAddsSlot,
            allow_reference_stubs: true,
            missile_frames: (self.range_frames > 0.0).then_some((self.range_frames, CLASSIC_HZ)),
            ..Default::default()
        };
        super::super::hitend::impact_host_pack(&self.program, &mut cfg);
        let mut inst = super::super::cast::new_instance(program, cfg).map_err(|e| format!("{e:?}"))?;
        inst.set_host_int(MONSTER_STATE, STATE_ALIVE).map_err(|e| e.0)?;
        Ok(inst)
    }
}

fn spawn(plan: &MissilePlan, cast: &CastInput) -> std::result::Result<Vec<EffectUnit>, String> {
    let t = TABLES.lock().map_err(|_| "hydra tables poisoned")?.clone().ok_or("hydra tables not loaded")?;
    let read_err = "hydra actors not loaded (viewer start)";
    let actors = match actors() {
        Some(a) => a,
        None => return Err(read_err.into()),
    };
    let life_s = t.life_frames as f32 / CLASSIC_HZ;
    // In the connected client the heads always run live; the server's units decide the attacks.
    let live = live_on() || server::on();
    let target = (!live).then(|| {
        let d = TARGET_SUBTILES * SUBTILE_WORLD;
        [cast.target[0] + cast.facing[0] * d, cast.target[1], cast.target[2] + cast.facing[2] * d]
    });
    let dur = |i: usize, clip: &str| actors.sets[i].duration(clip).map_err(|e| format!("{}: {clip}: {e:?}", t.species[i].monster));
    let skill2: Vec<f32> = (0..3).map(|i| dur(i, "skill2")).collect::<std::result::Result<_, _>>()?;
    let attack1: Vec<f32> = (0..3).map(|i| dur(i, "attack1")).collect::<std::result::Result<_, _>>()?;
    let born = cast.release.time.max(0.0);
    let first_seed = HEAD_COUNTER.fetch_add(3, std::sync::atomic::Ordering::Relaxed) + 1;
    let mut heads = layout(cast.target, born, SUBTILE_WORLD, target, cast.facing, first_seed, &skill2, &attack1);
    let rules = Rules { grid: SUBTILE_WORLD, speed: plan.speed_world_per_s, range_s: plan.range_s(), life_s, release_s: t.species[0].release.0 };
    let shots = if live { Vec::new() } else { schedule(&mut heads, target, &rules) };
    // Each head's clip schedule (the head_pose order) for its monsounds row.
    for h in &heads {
        let sp = &t.species[h.species];
        let death = h.born + life_s;
        let mut clips = vec![("skill2".to_string(), h.born)];
        let mut idle = h.born + h.skill2;
        for at in &h.attacks {
            if *at >= death {
                break;
            }
            if idle < *at {
                clips.push(("neutral".into(), idle));
            }
            clips.push(("attack1".into(), *at));
            idle = at + h.attack1;
        }
        if idle < death {
            clips.push(("neutral".into(), idle));
        }
        clips.push(("death".into(), death));
        super::push_summon(super::SummonEvent { skill: HYDRA_SKILL, monstats: sp.monster.clone(), hd_dir: sp.monster.clone(), world: h.position, clips });
    }
    let mut units = Vec::new();
    let mut policies = if live { live_policies(&t) } else { policies(&t, target) };
    if live {
        policies.push(format!("live AI: {} heads born {born} s after the cast start (cast release point); bolts come from the ticker", heads.len()));
    } else {
        policies.push(format!("schedule: {} shots from {} heads; born {born} s after the cast start (cast release point)", shots.len(), heads.len()));
    }
    let state = |a: f32| vec![(MONSTER_STATE.to_string(), 0.0, STATE_ALIVE), (MONSTER_STATE.to_string(), a, STATE_DEAD)];
    // In server mode the life ends with the head's server unit (its DEATH), else at the local life.
    let server_end = live && server::on() && server_death_on();
    let open_life = if server_end { life_s * SERVER_LIFE_CAP } else { life_s };
    if server_end {
        policies.push(format!("server life: each head lives until its server unit's DEATH (0x69) or removal (0x0A); an unbound head ends at the local life {life_s} s, a bound head without DEATH at {open_life} s (AUTHORED cap); {SERVER_DEATH_ENV}=0: the local life"));
    }
    let mut tracks = Vec::new();
    for (i, h) in heads.iter().enumerate() {
        let sp = &t.species[h.species];
        let set = actors.sets[h.species].clone();
        let track = Arc::new(HeadTrack {
            head: h.clone(),
            neutral: set.duration("neutral").map_err(|e| format!("{e:?}"))?,
            death: set.duration("death").map_err(|e| format!("{e:?}"))?,
            set: set.clone(),
            life_s,
            visible: (h.skill2.min(sp.show_s), life_s + sp.hide_s),
            retire: open_life + sp.death_timeline_s,
            world: world(sp.root_scale, set.root_rotation, h.yaw, h.position)?,
            root_scale: sp.root_scale,
            root_rotation: set.root_rotation,
            live: Mutex::new(HeadLive::default()),
            cache: Mutex::new(None),
            hide_s: sp.hide_s,
            timeline_s: sp.death_timeline_s,
            end: Mutex::new(End { server: server_end, ..Default::default() }),
        });
        tracks.push(track.clone());
        let base = |program: &str, delay: f32, life: f32, motion: Arc<dyn EffectMotion>, label: &str| EffectUnit {
            program: program.to_string(),
            anchor: h.position,
            delay_s: delay,
            life_s: life,
            offset: [0.0; 3],
            track: None,
            missile_frames: None,
            motion,
            running_for_life: false,
            hide_at_end: false,
            light: true,
            label: format!("Hydra {label}"),
            policies: Vec::new(),
            host_ints: Vec::new(),
            seed: None,
        };
        for a in &sp.attachments {
            let Some(bone) = bone_of(&set, &a.bone) else {
                println!("906 skill Hydra {} attachment {} WITHHELD (bone {} not in the skeleton)", sp.monster, a.program, a.bone);
                continue;
            };
            let decal = a.bone.eq_ignore_ascii_case("TrajectorySHJnt");
            let dir = [h.yaw.sin(), 0.0, h.yaw.cos()];
            let motion: Arc<dyn EffectMotion> = match (decal, server_end) {
                (true, false) => Arc::new(Fixed { dir }),
                (true, true) => Arc::new(HeadFixed { dir, track: track.clone() }),
                (false, _) => Arc::new(BoneMotion { track: track.clone(), bone, age0: 0.0, anchor: h.position }),
            };
            let mut u = base(&a.program, born, track.retire, motion, if decal { "decal" } else { "head fire" });
            u.hide_at_end = a.hard_kill_on_destroy;
            // In server mode the unit starts alive, and its motion sets the dead state at the server end.
            u.host_ints = if server_end { state(f32::INFINITY)[..1].to_vec() } else { state(life_s) };
            units.push(u);
        }
        let (mt, mprog, mbone) = &sp.muzzle;
        match bone_of(&set, mbone) {
            Some(bone) => {
                for at in &h.attacks {
                    let age0 = at + mt - born;
                    let mut u = base(mprog, at + mt, (h.attack1 - mt).max(0.0), Arc::new(BoneMotion { track: track.clone(), bone, age0, anchor: h.position }), "muzzle");
                    u.running_for_life = true;
                    units.push(u);
                }
            }
            None => println!("906 skill Hydra {} muzzle WITHHELD (bone {mbone} not in the skeleton)", sp.monster),
        }
        let _ = i;
    }
    for s in &shots {
        let h = &heads[s.head];
        let sp = &t.species[h.species];
        let (dx, dz) = (s.to[0] - s.from[0], s.to[2] - s.from[2]);
        let l = (dx * dx + dz * dz).sqrt().max(1e-6);
        let travel = s.hit - s.start;
        let rel = sp.release.1.map(|c| c * sp.root_scale);
        units.push(EffectUnit {
            program: plan.program.clone(),
            anchor: s.from,
            delay_s: s.start,
            life_s: travel,
            offset: plan.offset,
            track: plan.track_transition.map(|tt| (tt, rel)),
            missile_frames: Some((travel * CLASSIC_HZ, CLASSIC_HZ)),
            motion: Arc::new(Straight { dir: [dx / l, 0.0, dz / l], speed: plan.speed_world_per_s, range_s: travel }),
            running_for_life: false,
            hide_at_end: false,
            light: true,
            label: "Hydra missile".into(),
            policies: Vec::new(),
            host_ints: Vec::new(),
            seed: None,
        });
        let d = plan.speed_world_per_s * travel;
        if travel + 1e-4 < rules.range_s {
            // The shot reached the target fixture before its Range: one contact event (sound plays HitSound).
            super::push_hit(super::HitEvent {
                skill: "Hydra".into(),
                missile: plan.missile.clone(),
                after_cast_s: s.hit,
                world: s.to,
                hit_sound: t.hit_sound.clone(),
                wall: false,
            });
        }
        if impact_on() {
            // ExplosionMissile at the owner stop (the missile end), at the hit time, as collide's wall-hit units.
            let x = &t.impact;
            units.push(EffectUnit {
                program: x.program.clone(),
                anchor: [s.from[0] + dx / l * d, s.from[1], s.from[2] + dz / l * d],
                delay_s: s.hit,
                life_s: x.range_s(),
                offset: x.offset,
                track: None,
                missile_frames: Some((x.range_frames, CLASSIC_HZ)),
                motion: Arc::new(Fixed { dir: [dx / l, 0.0, dz / l] }),
                running_for_life: false,
                hide_at_end: false,
                light: true,
                label: "Hydra impact".into(),
                policies: Vec::new(),
                host_ints: Vec::new(),
                seed: None,
            });
        }
    }
    if let Some(u) = units.first_mut() {
        u.policies = policies;
    }
    if live {
        let release: Vec<f32> = heads.iter().map(|h| t.species[h.species].release.0).collect();
        let muzzle: Vec<f32> = heads.iter().map(|h| t.species[h.species].muzzle.0).collect();
        let mut ai = target::LiveAi::new(heads.clone(), release, muzzle, open_life);
        // Server mode, the heads wait for their server units.
        ai.server = server::on();
        if ai.server {
            server::offer(&tracks);
        }
        if let Ok(mut g) = PENDING_LIVE.lock() {
            *g = Some((ai, tracks.clone(), t.species.clone()));
        }
    }
    if let Ok(mut g) = NEW_HEADS.lock() {
        g.extend(tracks);
    }
    Ok(units)
}

/// Viewer start (after the catalogue): load the species actors through the framework reader once.
pub fn load(read: Read) -> std::result::Result<Arc<Actors>, String> {
    let t = TABLES.lock().map_err(|_| "hydra tables poisoned")?.clone().ok_or("hydra tables not loaded (plan)")?;
    load_actors(read, &t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(key: &str) -> Value {
        let path = std::env::var_os(key).unwrap_or_else(|| panic!("set {key}"));
        let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{key}: {e}"));
        serde_json::from_str(&text).unwrap()
    }
    /// Reference scene inputs: groups (-3.3,0,0) and (3.3,0,1.4), cast starts 0.5 and 3.5, grid 0.75, the
    /// Reference actor skill2 / attack1 durations, fixture speed 6.4, range 1.2 s.
    fn accepted_heads(groups: &[([f32; 3], f32)], target: [f32; 3]) -> (Vec<Head>, Vec<Shot>) {
        let actors = json("D2R_HYDRA_ACTORS");
        let clip = |s: usize, name: &str| actors[s]["clips"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap()["duration"].as_f64().unwrap() as f32;
        let skill2: Vec<f32> = (0..3).map(|s| clip(s, "skill2")).collect();
        let attack1: Vec<f32> = (0..3).map(|s| clip(s, "attack1")).collect();
        let mut heads = Vec::new();
        for (g, (p, start)) in groups.iter().enumerate() {
            heads.extend(layout(*p, start + 1.0 / 3.0, 0.75, Some(target), [0.0, 0.0, 1.0], 1 + 3 * g as u64, &skill2, &attack1));
        }
        let rules = Rules { grid: 0.75, speed: 6.4, range_s: 1.2, life_s: 10.0, release_s: 0.4 };
        let shots = schedule(&mut heads, Some(target), &rules);
        (heads, shots)
    }

    #[test]
    #[ignore = "requires D2R_HYDRA_ACTORS and D2R_HYDRA_RANGE_CASES pointing to the recorded JSON files"]
    fn hydra_schedule_matches_range_validation() {
        let fixture = json("D2R_HYDRA_RANGE_CASES");
        let cases = fixture["results"]["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 5);
        for c in cases {
            let t: Vec<f32> = c["target"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
            let (heads, shots) = accepted_heads(&[([-3.3, 0.0, 0.0], 0.5), ([3.3, 0.0, 1.4], 3.5)], [t[0], t[1], t[2]]);
            let counts: Vec<u64> = (0..6).map(|i| shots.iter().filter(|s| s.head == i).count() as u64).collect();
            let want: Vec<u64> = c["shotCounts"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
            assert_eq!(counts, want, "{}", c["name"]);
            assert_eq!(shots.len() as u64, c["totalShots"].as_u64().unwrap(), "{}", c["name"]);
            for (h, d) in heads.iter().zip(c["headDistancesSource"].as_array().unwrap()) {
                let dist = (t[0] - h.position[0]).hypot(t[2] - h.position[2]) / 0.75;
                assert!((dist - d.as_f64().unwrap() as f32).abs() < 1e-4, "{} {dist} {d}", c["name"]);
            }
        }
    }

    #[test]
    #[ignore = "requires D2R_HYDRA_ACTORS and D2R_HYDRA_SCENE pointing to the recorded JSON files"]
    fn hydra_schedule_matches_the_verified_fixture() {
        let v = json("D2R_HYDRA_SCENE");
        let plan = &v["plan"];
        let t: Vec<f32> = plan["heads"][0]["target"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect();
        let (heads, shots) = accepted_heads(&[([-3.3, 0.0, 0.0], 0.5)], [t[0], t[1], t[2]]);
        assert_eq!(shots.len() as u64, plan["shots"].as_u64().unwrap());
        // Reference scene speed 37.5 HD/s in renderer units (x geometryScale): travel per head.
        let speed = v["sourceSpeed"].as_f64().unwrap() as f32 * plan["geometryScale"].as_f64().unwrap() as f32;
        for (h, ph) in heads.iter().zip(plan["heads"].as_array().unwrap()) {
            let from: Vec<f32> = ph["from"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect();
            assert!((h.position[0] - from[0]).abs() < 1e-5 && (h.position[2] - from[2]).abs() < 1e-5);
            assert!((h.yaw - ph["yaw"].as_f64().unwrap() as f32).abs() < 1e-5);
            let travel = 1.2f32.min((t[0] - h.position[0]).hypot(t[2] - h.position[2]) / speed);
            assert!((travel - ph["travel"].as_f64().unwrap() as f32).abs() < 1e-5, "{travel} {}", ph["travel"]);
        }
        let first = shots[0].start;
        assert!((first - v["firstShot"].as_f64().unwrap() as f32).abs() <= 1.0 / 60.0 + 1e-4, "{first}");
    }

    #[test]
    fn hydra_pose_order_matches_the_accepted_scene() {
        let h = Head { species: 0, position: [0.0; 3], born: 1.0, yaw: 0.0, seed: 1, skill2: 0.6333334, attack1: 1.2, attacks: vec![3.0] };
        assert_eq!(head_pose(&h, 7.4000006, 0.40000004, 10.0, 0.2), ("skill2", 0.2));
        assert_eq!(head_pose(&h, 7.4000006, 0.40000004, 10.0, 2.5).0, "attack1");
        assert_eq!(head_pose(&h, 7.4000006, 0.40000004, 10.0, 1.0).0, "neutral");
        assert_eq!(head_pose(&h, 7.4000006, 0.40000004, 10.0, 11.0), ("death", 0.40000004));
    }

    #[test]
    fn seed_step_is_the_d2_recurrence() {
        assert_eq!(seed_step(1), 0x6AC6_90C5);
        assert_eq!(seed_step(0x1_0000_0002), 1 + 2 * 0x6AC6_90C5);
    }

    #[test]
    fn quat_of_identity_and_yaw() {
        let w = world(0.8, [0.0, 0.0, 0.0, 1.0], std::f32::consts::FRAC_PI_2, [1.0, 0.0, 2.0]).unwrap();
        let q = quat_of(&w);
        let h = super::super::super::diablo::heading_quat([1.0, 0.0, 0.0]);
        for j in 0..4 {
            assert!((q[j] - h[j]).abs() < 1e-5, "{q:?} {h:?}");
        }
        // +Z model forward maps to +X under yaw pi/2, scaled by 0.8.
        assert!((w[8] - 0.8).abs() < 1e-5 && w[10].abs() < 1e-5);
    }

    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    #[test]
    #[ignore = "installed game files"]
    fn hydra_plan_from_the_tables() {
        let t = tables(&read).unwrap();
        assert_eq!(t.life_frames, 250);
        assert_eq!(t.pet_max, Some(18));
        assert_eq!(t.species.iter().map(|s| s.monster.as_str()).collect::<Vec<_>>(), ["hydra1", "hydra2", "hydra3"]);
        for s in &t.species {
            assert_eq!(s.root_scale, 0.8);
            assert_eq!(s.release, (0.4, [0.0, 6.0, 0.0]));
            assert_eq!(s.muzzle.0, 0.45);
            assert_eq!(s.muzzle.2, "Head_JawSHJnt");
            assert_eq!(s.show_s, 0.3);
            assert_eq!(s.hide_s, 0.63);
            assert!((s.death_timeline_s - 1.233333).abs() < 1e-6);
            assert!(s.attachments.iter().any(|a| a.bone == "TrajectorySHJnt" && a.program.ends_with("vfx_hydra1_decal.particles")));
        }
        assert_eq!(t.species[0].attachments.len(), 5);
        assert_eq!(t.missile.missile, "hydra");
        assert!(t.missile.program.ends_with("vfx_firebolt_trail.particles"));
        assert_eq!(t.missile.speed_world_per_s, 37.5);
        assert_eq!(t.missile.range_frames, 30.0);
        assert_eq!(t.missile.offset, [0.0, 4.0, 0.0]);
        assert_eq!(t.missile.track_transition, Some(0.5));
        assert!(t.impact.program.ends_with("vfx_fire_arrow_explode_2.particles"));
        assert_eq!(t.impact.offset, [0.0, 4.75, 0.0]);
        assert_eq!(t.impact.range_frames, 12.0);
        let plan = HYDRA.plan(&read).unwrap();
        assert_eq!(plan.caster.as_ref().map(|c| c.overlay.as_str()), Some("fire_cast_2"));
        // impact, ambient fire, decal, muzzle (four extra programs, each once).
        assert_eq!(plan.subs.len(), 4, "{:?}", plan.subs.iter().map(|s| &s.plan.program).collect::<Vec<_>>());
    }

    /// Hydra timeout: the life is skills.txt Hydra Param1 + (lvl - 1) *
    /// Param2 game frames (D2MOO SKILLS_SrvDo144_Hydra: AI param = game frame + that; AITHINK_Fn086_Hydra: death
    /// once it passes), the model leaves at the death clip's layer 8 hide event, every attached program is hard
    /// killed at the entity's end (hardKillOnDestroy in the entity json), no bolt leaves after the life.
    #[test]
    #[ignore = "installed game files"]
    fn hydra_lifetime_from_the_tables() {
        let t = tables(&read).unwrap();
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let row = skills.iter().find(|r| int(r, "*Id") == Some(HYDRA_SKILL as i32)).unwrap();
        assert_eq!(t.life_frames, int(row, "Param1").unwrap(), "level 1: Param1");
        let life_s = t.life_frames as f32 / CLASSIC_HZ;
        assert_eq!(life_s, 10.0, "The Amazon Basin: Duration (seconds) 10 (cross-check)");
        for s in &t.species {
            assert!(s.attachments.iter().all(|a| a.hard_kill_on_destroy), "{}: an attachment outlives the entity", s.monster);
            assert!(s.hide_s < s.death_timeline_s, "{}: model hidden within the death timeline", s.monster);
        }
        let rules = Rules { grid: SUBTILE_WORLD, speed: t.missile.speed_world_per_s, range_s: t.missile.range_frames / CLASSIC_HZ, life_s, release_s: t.species[0].release.0 };
        let mut heads = layout([10.0, 0.0, 10.0], 1.0 / 3.0, SUBTILE_WORLD, Some([20.0, 0.0, 10.0]), [1.0, 0.0, 0.0], 1, &[0.63, 0.7, 0.63], &[1.2, 1.2, 1.2]);
        let shots = schedule(&mut heads, Some([20.0, 0.0, 10.0]), &rules);
        assert!(!shots.is_empty());
        for s in &shots {
            assert!(s.start < heads[s.head].born + life_s, "bolt at {}", s.start);
        }
    }

    /// Pack coverage probe: live particles per layer of every standing Hydra program under [`Standing`].
    #[test]
    #[ignore = "installed game files"]
    fn hydra_standing_programs_live() {
        let t = tables(&read).unwrap();
        let mut progs = vec![(t.impact.program.clone(), t.impact.range_frames)];
        for a in &t.species[1].attachments {
            progs.push((a.program.clone(), t.life_frames as f32));
        }
        for (src, frames) in progs {
            let program = Arc::new(d2r_particles::pvm::EffectProgram::bind(&read(&src).unwrap()).unwrap());
            let sim = Standing { range_frames: frames, program: src.clone() };
            let mut inst = crate::prepared::packaging::EffectSimulation::instance(&sim, program).unwrap();
            let mut peak = vec![0usize; inst.layer_count()];
            for k in 0..120 {
                crate::prepared::packaging::EffectSimulation::before_frame(&sim, &mut inst, k);
                inst.tick_frame(1.0 / 60.0).unwrap();
                for (l, p) in peak.iter_mut().enumerate() {
                    *p = (*p).max(inst.alive(l));
                }
            }
            println!("LIVE {src}: peak alive per layer {peak:?}");
            if src == t.impact.program {
                // hitend profile: the burst layers live (capture: layers 2/4/6/10/12/14), not only the root layer.
                let live: Vec<usize> = peak.iter().enumerate().filter(|(_, p)| **p > 0).map(|(l, _)| l).collect();
                assert!(live.iter().any(|&l| l > 0), "impact: only layers {live:?} live");
            }
        }
    }

    #[test]
    #[ignore = "installed game files"]
    fn hydra_impact_configs_live() {
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        let t = tables(&read).unwrap();
        let program = Arc::new(d2r_particles::pvm::EffectProgram::bind(&read(&t.impact.program).unwrap()).unwrap());
        let cfgs: Vec<(&str, InstanceConfig)> = vec![
            ("ref+slot, missile", InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, missile_frames: Some((12.0, 25.0)), ..Default::default() }),
            ("ref+slot, no missile", InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() }),
            ("ref native slot, no missile", InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::Native, allow_reference_stubs: true, ..Default::default() }),
            ("native axes, no missile", InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::Native, allow_reference_stubs: true, native_axes: true, ..Default::default() }),
        ];
        for (name, cfg) in cfgs {
            let mut inst = super::super::super::cast::new_instance(program.clone(), cfg).unwrap();
            let mut peak = vec![0usize; inst.layer_count()];
            for _ in 0..180 {
                inst.tick_frame(1.0 / 60.0).unwrap();
                for (l, p) in peak.iter_mut().enumerate() {
                    *p = (*p).max(inst.alive(l));
                }
            }
            println!("IMPACT {name}: {peak:?}");
        }
    }

    #[test]
    #[ignore = "requires installed game files and D2R_HYDRA_ACTORS pointing to the recorded actor JSON"]
    fn hydra_actor_clips_match_the_fixture() {
        let t = tables(&read).unwrap();
        *TABLES.lock().unwrap() = Some(t.clone());
        let a = load(&read).unwrap();
        let actors = json("D2R_HYDRA_ACTORS");
        for (i, set) in a.sets.iter().enumerate() {
            for clip in CLIPS {
                let want = actors[i]["clips"].as_array().unwrap().iter().find(|c| c["name"] == clip).unwrap()["duration"].as_f64().unwrap() as f32;
                assert!((set.duration(clip).unwrap() - want).abs() < 1e-6, "{i} {clip}");
            }
            assert_eq!(set.bone_names().len(), 14);
            for at in &t.species[i].attachments {
                assert!(bone_of(set, &at.bone).is_some(), "{} {} not in {:?}", t.species[i].monster, at.bone, set.bone_names());
            }
        }
        // Every species draws at least one mesh group (the meshes load; the cause was the shared bank ring).
        for (i, set) in a.sets.iter().enumerate() {
            let pose = set.pose("neutral", 0.0).unwrap();
            assert!(pose.meshes.iter().any(|m| !m.groups.is_empty()), "{}: no drawn mesh group", t.species[i].monster);
        }
        // Reference scene bones 7..10 = spine_05..08, 12 = the jaw (hydra1).
        assert_eq!(bone_of(&a.sets[0], "spine_05SHJnt"), Some(7));
        assert_eq!(bone_of(&a.sets[0], "Head_JawSHJnt"), Some(12));
    }
}
