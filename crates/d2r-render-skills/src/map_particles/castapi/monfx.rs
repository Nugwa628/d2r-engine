//! Monster missile effects. A monster-owned missile produces its impact where the flight ends
//! (path Seam B).
//!
//! # Rules and labels
//! - The hit result of the end is d2r-game `missile_collision::hit_result(row, kind)`, the rule the player casts
//!   already use (hitend / collide): a character contact = a unit contact (client hit dispatcher runs,
//!   EMULATED); a missile barrier = dispatch when `ClientCol` is set (HYPOTHESIS); the Range end = dispatch only with
//!   `AlwaysExplode` (EMULATED). The dispatcher places `pCltHitFunc` sub-missiles (client hit 1 / 14 as ported) and the
//!   row's `ExplosionMissile`, and the `HitSound` goes to sound (HYPOTHESIS, as for the player casts).
//! - The impact program is the HD entity of the `ExplosionMissile` row (`data/hd/missiles/missiles.json`), a standing
//!   unit at the contact with the row's Range as its missile clock: `cast::explosion_plan`, the same plan as
//!   the player casts' wall hits (SOURCE tables). Fallen Shaman `shafire1` -> `shamanexp` -> entity
//!   `shaman_fireball_explode_final` (`vfx_shaman_fireball_explode_final.particles`, local Y 4.5).
//! - Place: the flight's own Q16 position at the end tick (`MissileTracer` position, the classic step), floor
//!   height = the launch height (HOST POLICY: the flight has no height; the drawn missile flies at the launch height).
//! - Facing: the launch direction (the explosion entity takes the unit-heading root branch like the casts).
//! - Off: `D2R_MONFX_IMPACT=0` (no impact sub-plans, no impact effects; the flight still stops at its end).
//!
//! Monster effects lack an approval fixture and remain unapproved. The ShamanFire (160) and
//! shafire1 references index source data only.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::super::cast::{explosion_plan, wall_hit_missiles, MissilePlan, Read, SubPlan, SubRole};

pub mod warlock_demon;

/// Off switch of the monster missile impacts.
pub const OFF_ENV_IMPACT: &str = "D2R_MONFX_IMPACT";

/// ON unless `D2R_MONFX_IMPACT=0`.
pub fn impact_on() -> bool {
    std::env::var(OFF_ENV_IMPACT).map_or(true, |v| v.trim() != "0")
}

/// The prepared-entry params part (the impact programs are packed as sub-plans of the monster missile plans).
pub fn params() -> String {
    format!("{}{}{}", if impact_on() { " monfx impact" } else { "" }, clip_params(), warlock_demon::params())
}

/// Policy line printed with the first impact of every monster missile row.
pub const IMPACT_POLICY: &str = "monfx impact: d2r-game hit_result of the end (character = unit contact, dispatcher EMULATED; barrier = ClientCol HYPOTHESIS; Range end = AlwaysExplode EMULATED) -> ExplosionMissile / client hit sub-missiles as the player casts (explosion_plan: missiles.json entity program, row Range as clock; SOURCE tables); place = the flight's Q16 position at the end tick, height = launch height (HOST POLICY); HitSound to sound (HYPOTHESIS); new work, unapproved; D2R_MONFX_IMPACT=0 off";

/// The impact sub-plans of a monster missile row `m` (plan key `key`): its `ExplosionMissile` and the ported client
/// hit sub-missile, each a [`SubRole::WallHit`] plan (packed and bound at start with the flight). A row whose
/// impact entity does not resolve gets no sub-plan; the reason is returned in the notes.
pub fn end_subs(read: Read, map: &Value, missiles: &[BTreeMap<String, String>], m: &BTreeMap<String, String>, key: u32, name: &str) -> (Vec<SubPlan>, Vec<String>) {
    let (mut subs, mut notes) = (Vec::new(), Vec::new());
    if !impact_on() {
        return (subs, notes);
    }
    for x in wall_hit_missiles(m) {
        match explosion_plan(read, map, missiles, &x, key, name) {
            Ok(plan) => subs.push(SubPlan { role: SubRole::WallHit, plan }),
            Err(e) => notes.push(format!("{name} impact {x} WITHHELD ({e})")),
        }
    }
    (subs, notes)
}

/// What the impact needs of a launch: its plan key, launch height and direction (noted when the drawn missile starts).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaunchNote {
    pub plan_key: u32,
    pub height: f32,
    pub dir: [f32; 3],
}

/// Launch notes by flight serial. Bounded: the oldest go first (a flight lives at most its Range).
static LAUNCH_NOTES: Mutex<Vec<(u64, LaunchNote)>> = Mutex::new(Vec::new());
const NOTE_CAP: usize = 256;

/// Notes the launch `serial` (cast hook, when its drawn missile starts).
pub fn note_launch(serial: u64, n: LaunchNote) {
    if let Ok(mut v) = LAUNCH_NOTES.lock() {
        v.push((serial, n));
        let len = v.len();
        if len > NOTE_CAP {
            v.drain(..len - NOTE_CAP);
        }
    }
}

/// Takes the note of flight `serial` (its end).
pub fn take_launch(serial: u64) -> Option<LaunchNote> {
    let mut v = LAUNCH_NOTES.lock().ok()?;
    let i = v.iter().position(|(s, _)| *s == serial)?;
    Some(v.remove(i).1)
}

/// Rows whose first impact was printed.
static PRINTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// True the first time for `missile` (print the policy once per row).
pub fn first_impact(missile: &str) -> bool {
    let Ok(mut v) = PRINTED.lock() else { return false };
    if v.iter().any(|m| m == missile) {
        return false;
    }
    v.push(missile.to_string());
    true
}

/// The impact sub-plan of `plan` named `missile`.
pub fn impact_plan<'a>(plan: &'a MissilePlan, missile: &str) -> Option<&'a MissilePlan> {
    plan.subs.iter().find(|sp| sp.role == SubRole::WallHit && sp.plan.missile == missile).map(|sp| &sp.plan)
}

// ---------------------------------------------------------------------------------------------------------------
// Second part: monster **clip effects** (the `SpawnVFX` events of a monster kind's combined.timelines): the Fallen
// Shaman attack2 cast flash on `L_weapon_attach`, the Fallen skill1 rise (Resurrect) on `spine_03_bind_jnt`, the
// death blood sprays / arc.
//
// Rules and labels:
// - Events, times, programs, bones, attachToEntity: SOURCE (`data/hd/character/enemy/<kind>/animation/combined.timelines`).
// - Trigger: the unit's drawn clip (`map_units::unit_clips`, clip key + seconds at the 1x rate) crosses the
//   event time between two frames; a clip change or a wrap replays from 0 (HOST POLICY: the frame-sampled clock of
//   the port; the original fires per animation tick). A unit first seen mid-clip fires only within its first
//   [`FIRST_SIGHT_S`] s (HOST POLICY: no burst of past events when units enter the view).
// - Place (SOURCE; `spawn_offset`): the spawn transform `TRS(translationOffset,
//   rotationOffset) x R x B`. `attachToEntity` true: B is the event bone socket (pose bone world x unit world,
//   map_monfx_bones, the torch socket product) and the transform, fixed at the spawn, rides the socket every
//   frame; false: B is the unit world of the spawn frame, so the effect starts at the unit origin and stays.
//   R turns to the orientation bone relative to the event bone when it has a pose.
// - Orientation: the rotation of that transform (attach bone socket or unit world, orientation bone, rotation
//   offset). A `SpawnVFXConnected` event heads from its source to its target bone.
// - Life: every event of these kinds has duration 0.0; the effect runs (effect.isRunning) to the end of the clip
//   (HYPOTHESIS, as diabclip's -1 rule), then ticks out. hardKillOnTimeout as the event.
// - Not set: light (original light allocation UNRESOLVED, none added), `__a_MonsterState` (program default; the
//   native producer UNRESOLVED), owner velocity 0.
// - Off: `D2R_MONFX_CLIP=0`.
// Clip effects have no approval fixture and remain unapproved.

/// Off switch of the monster clip effects.
pub const OFF_ENV_CLIP: &str = "D2R_MONFX_CLIP";
/// Monster kinds with clip effects: (monstats id, HD directory).
pub const CLIP_KINDS: &[(&str, &str)] = &[
    ("fallenshaman1", "fallenshaman1"), ("fallen1", "fallen1"), ("bloodraven", "bloodraven"),
    #[cfg(feature = "map-viewer")]
    ("bonewall", "bonewall"),
];
/// Plan keys of the clip programs (outside the skill ids and the path monster missile keys).
pub const CLIP_KEY_BASE: u32 = 0x1160_c000;
/// Kinds whose clip effects only the external units play (d2r-client's server
/// monsters through clientsorc's `external_clips`; the map path keeps [`CLIP_KINDS`] and andariel):
/// (monstats id, HD directory). Andariel's SpawnVFX (INSTALLED `enemy/andariel` timelines: `cast` Andariel_cast on the
/// left elbow, `death` andariel_death on the elbows, ankles, head and root, then Andariel_deathVortex at root).
/// Off: `D2R_MONFX_EXTERNAL=0` (also drops them from the pack).
pub const EXTERNAL_CLIP_KINDS: &[(&str, &str)] = &[
    ("andariel", "andariel"),
    ("duriel", "duriel"),
    ("mephisto", "mephisto"),
    ("diablo", "diablo"),
    ("baalcrab", "baalcrab"),
    ("baalthrone", "baalthrone"),
    ("overseer1", "overseer1"),
    ("ancientbarb1", "ancientbarb1"),
    ("ancientbarb2", "ancientbarb2"),
    ("ancientbarb3", "ancientbarb3"),
    ("izual", "izual"),
    ("summoner", "summoner"),
    ("radament", "radament"),
    ("unraveler1", "unraveler1"),
    ("nihlathakboss", "nihlathakboss"),
    ("maggotbaby1", "maggotbaby1"),
    ("sandmaggot1", "sandmaggot1"),
    ("maggotegg1", "maggotegg1"),
    ("bonefetish1", "bonefetish1"),
    ("willowisp1", "willowisp1"),
    ("scarab1", "scarab1"),
    ("suicideminion1", "suicideminion1"),
    ("catapult1", "catapult1"),
    ("hydra1", "hydra1"),
    ("hydra2", "hydra2"),
    ("hydra3", "hydra3"),
    ("valkyrie", "valkyrie"),
    ("necroskeleton", "necroskeleton"),
    ("necromage", "necromage"),
    ("claygolem", "claygolem"),
    ("bloodgolem", "bloodgolem"),
    ("irongolem", "irongolem"),
    ("firegolem", "firegolem"),
    ("siegebeast1", "siegebeast1"),
    ("chargeboltsentry", "chargeboltsentry"),
    ("wakeofdestruction", "wakeofdestruction"),
    ("bladecreeper", "bladecreeper"),
    ("arach1", "arach1"),
    ("vampire1", "vampire1"),
];

/// Installed Arachnid death slime spurt (mode 1 FastLit billboard + liquid layers, attached to `belly_rip_pivot_inner`).
pub const ARACH_SLIME_SPURT: &str = crate::prepared::packaging::ARACH_SLIME_SPURT;
/// Installed Arachnid death slime pool (decal-only layer 3, detached at unit origin, `__a_MonsterState` = DT).
pub const ARACH_SLIME_POOL: &str = "data/hd/vfx/particles/character/enemy/arach1/vfx_arach1_death_slime_pool.particles";
/// Installed Fallen death blood spray (attached to `neck_bind_jnt`; liquid spray + collision-gated blood decal).
pub const FALLEN_BLOODSPRAY: &str = "data/hd/vfx/particles/character/enemy/fallen1/death/vfx_fallen_bloodspray.particles";
/// Installed Fallen death detached blood arc (decal-only layer 2, detached at unit origin).
pub const FALLEN_BLOODARC: &str = "data/hd/vfx/particles/character/enemy/fallen1/death/vfx_fallen_bloodarc.particles";
/// Installed Vampire cast wrist fire (attached to `L_Wrist`, with admitted point light).
pub const VAMPIRE_CAST: &str = "data/hd/vfx/particles/character/enemy/vampire1/vfx_vampire1_cast.particles";
/// Installed Maggot Baby Attack 2 head spray (FastLit billboard layer 2 + collision-gated slime decal layer 4).
pub const MAGGOTBABY_ATTACK2: &str = "data/hd/vfx/particles/character/enemy/maggotbaby1/vfx_maggotbaby1_attack2.particles";
/// Installed Duriel death root pool/decal program (`__a_MonsterState` = DT).
pub const DURIEL_DEATH: &str = "data/hd/vfx/particles/character/enemy/duriel/duriel_death.particles";
/// Installed Duriel death connected liquid gush program (6 torso/flank sockets).
pub const DURIEL_DEATH_GUSH: &str = "data/hd/vfx/particles/character/enemy/duriel/duriel_death_gush.particles";
/// Installed Act V Overseer / Shenk detached death blood pool decal.
pub const OVERSEER_DEATH_BLOOD: &str = "data/hd/vfx/particles/character/enemy/overseer1/death/vfx_overseer_death_blood.particles";
/// Installed Act V Overseer / Shenk detached death blood decal (`__a_MonsterState` = DT).
pub const OVERSEER_DEATH_BLOOD_2: &str = "data/hd/vfx/particles/character/enemy/overseer1/death/vfx_overseer_death_blood_2.particles";
/// Installed Act V Overseer / Shenk death liquid burst (`scene.intersect` ground contact).
pub const OVERSEER_DEATH_BURST: &str = "data/hd/vfx/particles/character/enemy/overseer1/death/overseer_deathBurst.particles";
/// Installed Baal (`baalcrab`) death fluid spray & terrain decal (`__a_MonsterState` = DT, `scene.intersect`).
pub const BAAL_DEATH_FLUIDS: &str = "data/hd/vfx/particles/character/enemy/baalcrab/Baalcrab_deathFluids.particles";
/// Installed Baal (`baalcrab`) mouth fluid spray (`__a_MonsterState` = DT, `scene.intersect`).
pub const BAAL_MOUTH_FLUIDS: &str = "data/hd/vfx/particles/character/enemy/baalcrab/baal_MouthFluids.particles";
/// Installed Baal (`baalcrab`) death viscera burst (`scene.intersect`).
pub const BAAL_DEATH_GUTS: &str = "data/hd/vfx/particles/character/enemy/baalcrab/death_guts.particles";
/// Installed Diablo death spirit core VFX (`GeometryLight`).
pub const DIABLO_DEATH_FX: &str = "data/hd/vfx/particles/character/enemy/diablo/vfx_Diablo_death_FX.particles";
/// Installed Diablo death horn burst VFX (`GeometryLight`).
pub const DIABLO_DEATH_HORN_FX: &str = "data/hd/vfx/particles/character/enemy/diablo/vfx_diabloDeath_hornfx.particles";
/// Installed Izual death burst VFX (`scene.intersect`, `GeometryLight`).
pub const IZUAL_DEATH_FX: &str = "data/hd/vfx/particles/character/enemy/izual/FX_Izual_Death.particles";
/// Installed Baal Throne wave-summon cast burst (`GeometryLight`).
pub const BAAL_THRONE_SKILL3: &str = "data/hd/vfx/particles/character/enemy/baalthrone/baalthrone_skill3.particles";

/// Monster clip programs whose plain `Diablo_Uber.pkma` `FastLit` billboards require `spec.lit` and
/// `PackOptions::cinematic_fastlit_billboards` so the original lit VS/PS and normal sidecars bind.
pub fn fastlit_clip_program(program: &str) -> bool {
    program.eq_ignore_ascii_case(ARACH_SLIME_SPURT) || program.eq_ignore_ascii_case(MAGGOTBABY_ATTACK2)
}

/// Monster clip programs whose `Diablo_Decal.pkma` renderers route to the world terrain decal receiver (`cast_decals`).
pub fn decal_clip_program(program: &str) -> bool {
    program.eq_ignore_ascii_case(ARACH_SLIME_POOL)
        || program.eq_ignore_ascii_case(FALLEN_BLOODARC)
        || program.eq_ignore_ascii_case(FALLEN_BLOODSPRAY)
        || program.eq_ignore_ascii_case(MAGGOTBABY_ATTACK2)
        || program.eq_ignore_ascii_case(DURIEL_DEATH)
        || program.eq_ignore_ascii_case(OVERSEER_DEATH_BLOOD)
        || program.eq_ignore_ascii_case(OVERSEER_DEATH_BLOOD_2)
        || program.eq_ignore_ascii_case(BAAL_DEATH_FLUIDS)
}

/// Monster clip programs wired to the real horizontal ground-plane `scene.intersect` collider so falling
/// droplets/sprays miss while airborne and emit ground decals at `y = ground_y` instead of mid-air.
pub fn ground_contact_clip_program(program: &str) -> bool {
    program.eq_ignore_ascii_case(FALLEN_BLOODSPRAY)
        || program.eq_ignore_ascii_case(MAGGOTBABY_ATTACK2)
        || program.eq_ignore_ascii_case(DURIEL_DEATH)
        || program.eq_ignore_ascii_case(DURIEL_DEATH_GUSH)
        || program.eq_ignore_ascii_case(OVERSEER_DEATH_BURST)
        || program.eq_ignore_ascii_case(BAAL_DEATH_FLUIDS)
        || program.eq_ignore_ascii_case(BAAL_MOUTH_FLUIDS)
        || program.eq_ignore_ascii_case(BAAL_DEATH_GUTS)
        || program.eq_ignore_ascii_case(IZUAL_DEATH_FX)
}

/// Monster clip programs that remain on `no_scene_hit = true` (detached decal pools without falling droplets).
pub fn no_scene_hit_clip_program(program: &str) -> bool {
    program.eq_ignore_ascii_case(FALLEN_BLOODARC)
        || program.eq_ignore_ascii_case(ARACH_SLIME_POOL)
        || program.eq_ignore_ascii_case(OVERSEER_DEATH_BLOOD)
        || program.eq_ignore_ascii_case(OVERSEER_DEATH_BLOOD_2)
}

/// Monster clip programs whose authored point light layer is admitted to the world light grid.
pub fn clip_light_enabled(program: &str) -> bool {
    program.eq_ignore_ascii_case(VAMPIRE_CAST)
        || program.eq_ignore_ascii_case(DIABLO_DEATH_FX)
        || program.eq_ignore_ascii_case(DIABLO_DEATH_HORN_FX)
        || program.eq_ignore_ascii_case(IZUAL_DEATH_FX)
        || program.eq_ignore_ascii_case(BAAL_THRONE_SKILL3)
}

/// Host integer attributes supplied to a monster clip effect at spawn time.
/// Death decal/fluid programs select their death branch from `__a_MonsterState == 0` (`DT` in `monmode.txt`).
pub fn clip_host_ints(clip: &str, program: &str) -> Vec<(String, f32, i32)> {
    if clip.eq_ignore_ascii_case("death")
        && (program.eq_ignore_ascii_case(ARACH_SLIME_POOL)
            || program.eq_ignore_ascii_case(DURIEL_DEATH)
            || program.eq_ignore_ascii_case(OVERSEER_DEATH_BLOOD_2)
            || program.eq_ignore_ascii_case(BAAL_DEATH_FLUIDS)
            || program.eq_ignore_ascii_case(BAAL_MOUTH_FLUIDS))
    {
        vec![("__a_MonsterState".into(), 0.0, 0)]
    } else {
        Vec::new()
    }
}
/// Off switch of [`EXTERNAL_CLIP_KINDS`] and of the HD-dir kind match of the external units.
pub const OFF_ENV_EXTERNAL: &str = "D2R_MONFX_EXTERNAL";
/// ancients-fx 1211: server objects whose mode timelines carry `SpawnVFX` (kind key, object definition): the Arreat
/// Summit statues (objects.txt 474..476). INSTALLED `objects/characters/<name>/animation/combined.timelines`:
/// `<name>_special0` (mode 3, the awakening, 1.233 s) spawns `ancientbarb1/fx_ancientbarb_depetrify_anyaver` on the
/// entity root and the statue's glow on `spine_01` (curly `ancientbarb2/vfx_ancientbarb2_glowON_` plus
/// `vfx_ancientbarb1_shieldglow_On` on `shield_attach` and `vfx_ancientbarb1_flamesword_On` on `R_weapon_attach` at
/// 0.033 s; larry `ancientbarb1/vfx_ancientbarb_glowON`; moe `ancientbarb3/vfx_ancientbarb3_glow_ON`);
/// `<name>_operating` (mode 1, the Ancient's defeat) spawns `vfx_ancientbarb_defeat_glows_statue` detached at the
/// root. The events play on the object's mode clock (seconds since the server mode started) with the bone worlds of
/// the drawn mode pose (`map_monfx_bones::post_object`). Off: `D2R_OBJECT_CLIP_FX=0` (no plans, no
/// effects).
pub const OBJECT_CLIP_KINDS: &[(&str, &str)] = &[
    ("object:curly", "data/hd/objects/characters/curly.json"),
    ("object:larry", "data/hd/objects/characters/larry.json"),
    ("object:moe", "data/hd/objects/characters/moe.json"),
    ("object:mephisto_bridge", "data/hd/objects/env_skeletons/mephisto_bridge.json"),
    ("object:anya_yet_again", "data/hd/objects/characters/anya_yet_again.json"),
];
/// Off switch of [`OBJECT_CLIP_KINDS`].
pub const OFF_ENV_OBJECT_CLIP: &str = "D2R_OBJECT_CLIP_FX";

/// ON unless `D2R_OBJECT_CLIP_FX=0` (and the clip effects are on).
pub fn object_clip_on() -> bool {
    clip_on() && std::env::var(OFF_ENV_OBJECT_CLIP).map_or(true, |v| v.trim() != "0")
}

/// The timelines of an object definition (`<dir>/<name>.json` -> `<dir>/<name>/animation/combined.timelines`).
pub fn object_timelines_path(definition: &str) -> String {
    format!("{}/animation/combined.timelines", definition.trim_end_matches(".json"))
}
/// The frame's kind map holds an external-only kind under this prefix, so a map
/// unit of the same monstats never reads it.
const EXT_PREFIX: &str = "external:";

/// ON unless `D2R_MONFX_EXTERNAL=0`.
pub fn external_on() -> bool {
    std::env::var(OFF_ENV_EXTERNAL).map_or(true, |v| v.trim() != "0")
}

/// Whether `key` is a clip program plan key (the footprint mini catalogue keeps
/// them).
pub fn is_clip_key(key: u32) -> bool {
    (CLIP_KEY_BASE..CLIP_KEY_BASE + 0x400).contains(&key)
}
/// monsters.json (lower-case monstats id -> HD dir), read with the plans.
static HD_DIRS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
/// External monstats whose kind bones were added (once each).
static EXT_WANTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The kind-map key of an external unit of `monstats`: its own clip kind, else the
/// listed kind of its HD dir (fallen2..8 draw `enemy/fallen1`, so they play fallen1's events), else the external-only
/// kind of its HD dir (prefixed). The first unit of a monstats that maps to another kind adds that kind's event bones to
/// its own monstats (the Cows stage posts the bone worlds per its own monstats).
fn external_kind(monstats: &str, kinds: &BTreeMap<String, KindClips>) -> Option<String> {
    if kinds.contains_key(monstats) {
        return Some(monstats.to_string());
    }
    if !external_on() {
        return None;
    }
    let hd = match monstats.to_ascii_lowercase().as_str() {
        // Assassin trap classes inherit their skeleton and combined.timelines from the base trap HD folder
        // while monsters.json maps them to their own class directory.
        "lightningsentry" | "deathsentry" => "chargeboltsentry".to_string(),
        "infernosentry" => "wakeofdestruction".to_string(),
        "baalclone" => "baalcrab".to_string(),
        lower => HD_DIRS
            .lock()
            .ok()?
            .get(lower)
            .cloned()
            .unwrap_or_else(|| monstats.to_string()),
    };
    let listed = CLIP_KINDS.iter().find(|(k, h)| *h == hd && kinds.contains_key(*k)).map(|(k, _)| k.to_string());
    let key = listed.or_else(|| EXTERNAL_CLIP_KINDS.iter().find(|(_, h)| *h == hd).map(|(k, _)| format!("{EXT_PREFIX}{k}")).filter(|k| kinds.contains_key(k)))?;
    let mut wanted = EXT_WANTED.lock().ok()?;
    if !wanted.iter().any(|m| m == monstats) {
        let mut bones: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for (evs, _) in kinds.get(&key)?.values() {
            for e in evs {
                bones.insert(e.bone.clone());
                if let Some(tb) = &e.target_bone {
                    bones.insert(tb.clone());
                }
                if !e.orient_bone.is_empty() {
                    bones.insert(e.orient_bone.clone());
                }
            }
        }
        crate::map_monfx_bones::add_wanted_bones(monstats, &bones.into_iter().collect::<Vec<_>>());
        wanted.push(monstats.to_string());
    }
    Some(key)
}
/// A unit first seen in a clip fires the events up to its clip time only when it is at most this far in (s).
pub const FIRST_SIGHT_S: f32 = 0.1;

/// ON unless `D2R_MONFX_CLIP=0`.
pub fn clip_on() -> bool {
    std::env::var(OFF_ENV_CLIP).map_or(true, |v| v.trim() != "0")
}

/// The timelines of a monster HD directory.
pub fn timelines_path(hd_dir: &str) -> String {
    format!("data/hd/character/enemy/{hd_dir}/animation/combined.timelines")
}

/// One played clip event.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipEvent {
    pub program: String,
    pub time: f32,
    pub duration: f32,
    pub bone: String,
    /// optional `targetBoneName` for `SpawnVFXConnected` events (e.g. Duriel `duriel_death_gush`,
    /// Diablo `Diablo_lightning_hands`).
    pub target_bone: Option<String>,
    /// attachToEntity (true = follows the bone).
    pub attach: bool,
    pub hard_kill: bool,
    /// `translationOffset` in the spawn frame ([`super::spawn_offset`]).
    pub offset: [f32; 3],
    /// `orientationBoneName` (empty: none). It turns the offset and the effect.
    pub orient_bone: String,
    /// `rotationOffset` in degrees: turns the effect, not its spawn point.
    pub rotation: [f32; 3],
}

/// clip -> (events, clip duration).
pub type KindClips = BTreeMap<String, (Vec<ClipEvent>, f32)>;
/// One `SpawnObjectEffect` event of a monster timeline clip, bound to a hidden unit-part VFX shell model.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjFxEvent {
    pub program: String,
    pub time: f32,
    pub duration: f32,
    pub part: String,
    pub hard_kill: bool,
    pub model: String,
}
/// clip -> (object-effect events, clip duration).
pub type KindObjFxClips = BTreeMap<String, (Vec<ObjFxEvent>, f32)>;
/// kind-map key -> its clips with effects.
type ClipKinds = BTreeMap<String, KindClips>;
static CLIPS: Mutex<ClipStore> = Mutex::new(ClipStore::new());

/// The clips of every installed kind and the kind map built from them; every change drops the built map.
struct ClipStore {
    /// monstats -> its clips.
    own: ClipKinds,
    /// The clips of [`EXTERNAL_CLIP_KINDS`] (external units only).
    external: ClipKinds,
    /// [`Self::frame_kinds`]'s last result and its `external` argument.
    built: Option<(bool, Arc<ClipKinds>)>,
}

impl ClipStore {
    const fn new() -> Self {
        Self { own: BTreeMap::new(), external: BTreeMap::new(), built: None }
    }
    fn insert(&mut self, monstats: &str, clips: KindClips) {
        self.built = None;
        self.own.insert(monstats.to_string(), clips);
    }
    fn insert_external(&mut self, monstats: &str, clips: KindClips) {
        self.built = None;
        self.external.insert(monstats.to_string(), clips);
    }
    fn remove_external(&mut self, monstats: &str) {
        self.built = None;
        self.external.remove(monstats);
    }
    /// The own kinds and, with `external`, the external-only kinds under [`EXT_PREFIX`].
    fn frame_kinds(&mut self, external: bool) -> Arc<ClipKinds> {
        if let Some((e, kinds)) = &self.built
            && *e == external
        {
            return kinds.clone();
        }
        let mut kinds = self.own.clone();
        if external {
            kinds.extend(self.external.iter().map(|(k, c)| (format!("{EXT_PREFIX}{k}"), c.clone())));
        }
        let kinds = Arc::new(kinds);
        self.built = Some((external, kinds.clone()));
        kinds
    }
}
/// monstats -> its clips with `SpawnObjectEffect` events (e.g. Mephisto `death` on `special2` / `attack2` on `special1`).
static OBJFX_CLIPS: Mutex<BTreeMap<String, KindObjFxClips>> = Mutex::new(BTreeMap::new());
/// Last drawn `(clip, seconds)` per unit for `SpawnObjectEffect` crossing checks.
static OBJFX_SEEN: Mutex<BTreeMap<u64, Seen>> = Mutex::new(BTreeMap::new());
/// Pending `SpawnObjectEffect` units staged during `CowKind::stage`, drained by `clip_fx_frame`.
static PENDING_OBJFX: Mutex<Vec<(String, String, u64, super::EffectUnit)>> = Mutex::new(Vec::new());

/// The played `SpawnVFX` events of every clip of a timelines document (SOURCE order) and the notes of the withheld ones.
pub fn kind_clips(tl: &Value) -> (KindClips, Vec<String>) {
    kind_clips_with(tl, false)
}

/// [`kind_clips`]; `object`: an event without `boneName` (attached or not) takes the entity itself
/// (`map_monfx_bones::ENTITY_BONE`, the object's part world) instead of being withheld (attached) or taking
/// bone `root` (detached).
pub fn kind_clips_with(tl: &Value, object: bool) -> (KindClips, Vec<String>) {
    let (clips, _, notes) = kind_clips_with_objfx(tl, object, None);
    (clips, notes)
}

/// [`kind_clips_with`] with optional entity definition `entity`: when provided and `SpawnObjectEffect` is
/// enabled, `SpawnObjectEffect` events whose `unitPart` resolves to a model in `entity` are collected
/// into `KindObjFxClips` instead of being withheld.
pub fn kind_clips_with_objfx(
    tl: &Value,
    object: bool,
    entity: Option<&Value>,
) -> (KindClips, KindObjFxClips, Vec<String>) {
    let mut out = KindClips::new();
    let mut objfx_out = KindObjFxClips::new();
    let mut notes = Vec::new();
    let Some(clips) = tl["timelines"].as_object() else { return (out, objfx_out, vec!["no timelines".into()]) };
    for clip in clips.keys() {
        let Ok((fx, dur)) = super::diabclip::clip_fx(tl, clip) else { continue };
        let mut evs = Vec::new();
        let mut objfx_evs = Vec::new();
        for f in fx {
            if f.kind == "SpawnObjectEffect"
                && let Some(ent) = entity
                && super::diabclip::objfx_on()
                && !f.bone.is_empty()
                && !f.program.is_empty()
            {
                if let Some(model) = super::diabclip::part_model(ent, &f.bone) {
                    objfx_evs.push(ObjFxEvent {
                        program: f.program,
                        time: f.time,
                        duration: f.duration,
                        part: f.bone,
                        hard_kill: f.hard_kill,
                        model,
                    });
                    continue;
                }
            }
            // diabclip lists attachToEntity false, orientationBoneName and rotationOffset as unported for Diablo;
            // the spawn transform here places all three.
            let blocking: Vec<&str> = f
                .unported
                .iter()
                .map(String::as_str)
                .filter(|u| !matches!(*u, "attachToEntity false" | "orientationBoneName" | "rotationOffset"))
                .collect();
            let is_connected = f.kind == "SpawnVFXConnected";
            let attach = !f.unported.iter().any(|u| u == "attachToEntity false");
            let bone = if object && f.kind == "SpawnVFX" && f.bone.is_empty() {
                crate::map_monfx_bones::ENTITY_BONE.to_owned()
            } else if f.kind == "SpawnVFX" && f.bone.is_empty() && !attach {
                // detached world-space death VFX with omitted bone (e.g. Ancient Barbarians
                // `vfx_ancientbarb_defeat_glows.particles`) anchor cleanly at the unit's `root`.
                "root".to_owned()
            } else {
                f.bone.clone()
            };
            let connected_ok = !is_connected || f.target_bone.as_deref().is_some_and(|t| !t.is_empty());
            if (!matches!(f.kind.as_str(), "SpawnVFX" | "SpawnVFXConnected"))
                || !blocking.is_empty()
                || bone.is_empty()
                || !connected_ok
                || f.program.is_empty()
            {
                let why = if !matches!(f.kind.as_str(), "SpawnVFX" | "SpawnVFXConnected") {
                    "kind not ported".to_string()
                } else if bone.is_empty() || !connected_ok || f.program.is_empty() {
                    "empty bone / program".to_string()
                } else {
                    blocking.join(", ")
                };
                notes.push(format!("{clip} {} {} on {:?} WITHHELD ({why})", f.kind, f.program, f.bone));
                continue;
            }
            evs.push(ClipEvent {
                attach,
                program: f.program,
                time: f.time,
                duration: f.duration,
                bone,
                target_bone: f.target_bone,
                hard_kill: f.hard_kill,
                offset: f.translation_offset,
                orient_bone: f.orientation_bone,
                rotation: f.rotation_offset,
            });
        }
        if !evs.is_empty() {
            out.insert(clip.clone(), (evs, dur));
        }
        if !objfx_evs.is_empty() {
            objfx_out.insert(clip.clone(), (objfx_evs, dur));
        }
    }
    (out, objfx_out, notes)
}

/// The prepared-entry params part of the clip programs.
pub fn clip_params() -> String {
    if clip_on() {
        format!(" monfx clip {CLIP_KINDS:?} v1{}{}{}", if external_on() { format!(" external {EXTERNAL_CLIP_KINDS:?}") } else { String::new() }, if object_clip_on() { format!(" objclip {OBJECT_CLIP_KINDS:?}{}{}", if crate::prepared::packaging::omit_depetrify_glow_on() { " omit-depglow" } else { "" }, if crate::prepared::packaging::default_soft_glow_on() { " depsoft" } else { "" }) } else { String::new() }, clip_liquid_params()) // + the external-only kinds
    } else {
        String::new()
    }
}

/// `D2R_MONFX_LIQUID=0`: the clip programs keep their Diablo_Liquid renderers on the retained Uber binding
/// (the former opaque white blocks at a dying Fallen / Fallen Shaman).
pub const LIQUID_ENV: &str = "D2R_MONFX_LIQUID";

fn clip_liquid_omitted() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(LIQUID_ENV).map_or(true, |v| v.trim() != "0" && v.trim() != "off"))
}

/// A clip plan (key band
/// [`CLIP_KEY_BASE`]..+0xfff, the classpre monster band) packs without its `Diablo_Liquid.pkma` renderers.
/// The death sprays `vfx_fallen_bloodspray` (layer 2) and `vfx_fallenshaman_bloodspray` (layers 4 and 8, billboard
/// mode 3, `Liquid.LiquidBase` / `LiquidMask` = `T_FX_BloodDroplet_02_Mono`) are liquid billboards. The cast pack
/// has no original liquid receiver (vs_popcorn_liquid_v / ps_popcorn_liquid_*), and the retained Uber binding reads
/// none of the Liquid.* slots, so they drew as opaque white blocks (GPU frames 186-196). Same reason
/// and rule as the Corpse Explosion guts (`corpse_explosion::omit_liquid74`) and the Bestiary detonation.
/// With the cast liquid receiver on (`map_particles::liquid`, default) the cast entry omits every liquid renderer
/// and the receiver draws them from the live instance; this band then changes nothing. The blood decal layers have
/// no receiver here (UNRESOLVED).
pub fn omit_clip_liquid(plan_key: u32) -> bool {
    clip_liquid_omitted() && plan_key & !0xfff == CLIP_KEY_BASE
}

/// Cast entry parameter token (part of [`clip_params`]), so an entry packed with the other choice is not reused.
pub fn clip_liquid_params() -> &'static str {
    if clip_liquid_omitted() { " clip-liquid-omitted" } else { "" }
}

fn timelines_has_spawn_object_effect(tl: &Value) -> bool {
    tl["timelines"].as_object().is_some_and(|clips| {
        clips.values().any(|clip| {
            clip["animationEvents"]
                .as_array()
                .is_some_and(|evs| evs.iter().any(|e| e["type"].as_str() == Some("SpawnObjectEffect")))
        })
    })
}

fn load_monster_clips(read: Read, hd: &str, tl: &Value) -> (KindClips, KindObjFxClips, Vec<String>) {
    let entity_doc = if super::diabclip::objfx_on() && timelines_has_spawn_object_effect(tl) {
        super::super::cast::json_of(read, &format!("data/hd/character/enemy/{hd}.json")).ok()
    } else {
        None
    };
    kind_clips_with_objfx(tl, false, entity_doc.as_ref())
}

/// One program-only plan per clip program of every [`CLIP_KINDS`] kind
/// (packed and bound with the casts). Records the events and registers the event bones with map_monfx_bones.
/// `print`: console notes (start only).
pub fn clip_plans(read: Read, print: bool) -> Vec<(u32, std::result::Result<MissilePlan, String>)> {
    let mut plans = Vec::new();
    if !clip_on() {
        if print {
            println!("906 monfx clip effects off ({OFF_ENV_CLIP}=0)");
        }
        return plans;
    }
    let mut key = CLIP_KEY_BASE;
    // The external units find their kind by HD dir (monsters.json).
    if let Ok(v) = super::super::cast::json_of(read, "data/hd/character/monsters.json") {
        if let (Some(o), Ok(mut g)) = (v.as_object(), HD_DIRS.lock()) {
            *g = o.iter().filter_map(|(k, d)| Some((k.to_ascii_lowercase(), d.as_str()?.to_string()))).collect();
        }
    }
    // The external-only kinds after the listed ones (their keys follow).
    // deduplicate packed plans across kinds (e.g. `vfx_ancientbarb_defeat_glows` shared by ancientbarb1..3).
    let mut seen: Vec<String> = Vec::new();
    for (ext, (monstats, hd)) in CLIP_KINDS.iter().map(|k| (false, k)).chain(EXTERNAL_CLIP_KINDS.iter().filter(|_| external_on()).map(|k| (true, k))) {
        let path = timelines_path(hd);
        let tl = match super::super::cast::json_of(read, &path) {
            Ok(t) => t,
            Err(e) => {
                plans.push((key, Err(format!("monfx {monstats}: {e}"))));
                key += 1;
                continue;
            }
        };
        let (clips, objfx_clips, notes) = load_monster_clips(read, hd, &tl);
        let mut bones: Vec<String> = Vec::new();
        for (clip, (evs, dur)) in &clips {
            for e in evs {
                if print {
                    println!("906 monfx {monstats} {clip} {} {} t {} on {} attach {} (SOURCE)",
                        if e.target_bone.is_some() { "SpawnVFXConnected" } else { "SpawnVFX" }, e.program, e.time, e.bone, e.attach);
                }
                if !bones.contains(&e.bone) {
                    bones.push(e.bone.clone());
                }
                if let Some(tb) = &e.target_bone {
                    if !bones.contains(tb) {
                        bones.push(tb.clone());
                    }
                }
                if !e.orient_bone.is_empty() && !bones.contains(&e.orient_bone) {
                    bones.push(e.orient_bone.clone());
                }
                if !seen.iter().any(|p| p.eq_ignore_ascii_case(&e.program)) {
                    seen.push(e.program.clone());
                    plans.push((key, Ok(super::diabclip::clip_plan(key, &format!("monfx {monstats}"), &e.program, *dur))));
                    key += 1;
                }
            }
        }
        for (clip, (evs, dur)) in &objfx_clips {
            for e in evs {
                super::diabclip::register_context(&e.program, &e.model);
                if print {
                    println!(
                        "906 monfx {monstats} {clip} SpawnObjectEffect {} t {} dur {} on {}: context model {} (SOURCE)",
                        e.program, e.time, e.duration, e.part, e.model
                    );
                }
                if !seen.iter().any(|p| p.eq_ignore_ascii_case(&e.program)) {
                    seen.push(e.program.clone());
                    plans.push((key, Ok(super::diabclip::clip_plan(key, &format!("monfx {monstats}"), &e.program, *dur))));
                    key += 1;
                }
            }
        }
        if !objfx_clips.is_empty() {
            if let Ok(mut g) = OBJFX_CLIPS.lock() {
                g.insert(monstats.to_string(), objfx_clips);
            }
        }
        if print {
            for n in notes {
                println!("906 monfx {monstats} {n}");
            }
        }
        if ext {
            // External units add the bones to their own monstats at first sight.
            if let Ok(mut g) = CLIPS.lock() {
                g.insert_external(monstats, clips);
            }
            continue;
        }
        crate::map_monfx_bones::set_wanted(monstats, bones);
        if let Ok(mut g) = CLIPS.lock() {
            g.insert(monstats, clips);
        }
    }
    // ancients-fx 1211: the object kinds after the monster kinds (their plan keys follow; shared programs once).
    if object_clip_on() {
        for (kind, definition) in OBJECT_CLIP_KINDS {
            let path = object_timelines_path(definition);
            let tl = match super::super::cast::json_of(read, &path) {
                Ok(t) => t,
                Err(e) => {
                    if print {
                        println!("906 monfx {kind}: {e} (object clip effects WITHHELD)");
                    }
                    continue;
                }
            };
            let (clips, notes) = kind_clips_with(&tl, true);
            let mut bones: Vec<String> = Vec::new();
            for (clip, (evs, dur)) in &clips {
                for e in evs {
                    if print {
                        println!("906 monfx {kind} {clip} SpawnVFX {} t {} on {} attach {} hardKill {} (SOURCE, object mode timeline)", e.program, e.time, e.bone, e.attach, e.hard_kill);
                    }
                    for b in std::iter::once(&e.bone).chain(e.target_bone.as_ref()).chain((!e.orient_bone.is_empty()).then_some(&e.orient_bone)) {
                        if !bones.contains(b) {
                            bones.push(b.clone());
                        }
                    }
                    if !seen.iter().any(|p| p.eq_ignore_ascii_case(&e.program)) {
                        seen.push(e.program.clone());
                        plans.push((key, Ok(super::diabclip::clip_plan(key, &format!("monfx {kind}"), &e.program, *dur))));
                        key += 1;
                    }
                }
            }
            if print {
                for n in notes {
                    println!("906 monfx {kind} {n}");
                }
            }
            crate::map_monfx_bones::set_wanted(kind, bones);
            crate::map_monfx_bones::set_object_kind(definition, kind);
            if let Ok(mut g) = CLIPS.lock() {
                g.insert(kind, clips);
            }
        }
    }
    warlock_demon::append_plans(read, key, &mut plans);
    plans
}

/// The previous drawn clip of a unit: (clip, seconds).
pub type Seen = (String, f32);

/// True when the unit's clip clock passed event time `te` since the last frame (rules in the part comment).
pub fn crossed(prev: Option<&Seen>, clip: &str, t: f32, te: f32) -> bool {
    match prev {
        None => te <= t && t <= FIRST_SIGHT_S,
        Some((pc, _)) if pc != clip => te <= t,
        Some((_, pt)) if t >= *pt => *pt < te && te <= t,
        Some((_, pt)) => te > *pt || te <= t, // wrap or restart of the same clip
    }
}

/// Owner motion of an attached clip effect: the event bone's last drawn world (map_monfx_bones) times the event's
/// spawn transform local to that socket (fixed at the spawn); heading = that product, or `dir` without a local
/// transform (a connected event).
pub struct BoneFollow {
    pub unit: u64,
    pub bone: String,
    pub anchor: [f32; 3],
    pub dir: [f32; 3],
    /// World-space ground elevation beneath the unit at spawn (`unit_world[13]`, or `0.0` if absent).
    ground_y: f32,
    /// The spawn transform local to the socket and the start displacement the unit carries as its `offset`.
    local: Option<([f32; 16], [f32; 3])>,
    last: Mutex<[f32; 16]>,
    ended: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl BoneFollow {
    pub fn new(unit: u64, bone: &str, anchor: [f32; 3], dir: [f32; 3]) -> Self {
        let mut last = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        last[12..15].copy_from_slice(&anchor);
        let ground_y = crate::map_monfx_bones::unit_world(unit).map_or(0.0, |w| w[13]);
        Self {
            unit,
            bone: bone.to_string(),
            anchor,
            dir,
            ground_y,
            local: None,
            last: Mutex::new(last),
            ended: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
    /// Rides `local` (the spawn transform local to the socket, [`event_local`]); `start` is its displacement from
    /// the bone at the spawn (the unit's offset).
    pub fn with_local(mut self, local: [f32; 16], start: [f32; 3]) -> Self {
        self.local = Some((local, start));
        self
    }
    /// Shares an external soft-stop flag so clip exit or cast restart ends emission via [`EffectMotion::range_end`].
    pub fn with_stop(mut self, ended: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.ended = ended;
        self
    }
    /// The effect world now: local x bone world (the bone world alone without a local transform).
    fn world(&self) -> [f32; 16] {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(w) = crate::map_monfx_bones::bone_world(self.unit, &self.bone) {
            *last = match &self.local {
                Some((l, _)) => d2r_animation::multiply(l, &w),
                None => w,
            };
        }
        *last
    }
}

/// The spawn transform of attached event `e` local to its bone socket at unit `unit`'s last drawn pose:
/// `TRS(offset, rotation) x R`, R from the orientation bone when it has a pose.
pub fn event_local(unit: u64, e: &ClipEvent) -> [f32; 16] {
    const ID: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
    event_matrix(unit, e, &ID)
}

/// The world spawn transform of event `e` on unit `unit` at its last drawn pose (`bone_world`: the event bone's world).
/// Attached: the local transform x the bone socket; detached: from the unit world (the bone world when the unit has
/// none), so its point is the unit origin plus the offset.
pub fn event_world(unit: u64, e: &ClipEvent, bone_world: &[f32; 16]) -> [f32; 16] {
    if e.attach {
        return d2r_animation::multiply(&event_local(unit, e), bone_world);
    }
    let base = crate::map_monfx_bones::unit_world(unit).unwrap_or(*bone_world);
    event_matrix(unit, e, &base)
}

fn event_matrix(unit: u64, e: &ClipEvent, base: &[f32; 16]) -> [f32; 16] {
    use super::spawn_offset::{spawn_matrix, Orient};
    use crate::map_monfx_bones::bone_model;
    let orient_model = if e.orient_bone.is_empty() { None } else { bone_model(unit, &e.orient_bone) };
    let attach_model = orient_model.and_then(|_| bone_model(unit, &e.bone));
    let orient = orient_model.as_ref().map(|o| Orient { attach: attach_model.as_ref(), orient: o });
    spawn_matrix(base, orient, e.offset, e.rotation)
}

/// World displacement of `e`'s translation offset from its spawn origin (attached: the event bone; detached: the
/// unit origin) at unit `unit`'s last drawn pose (`bone_world`: the event bone's world).
pub fn event_offset(unit: u64, e: &ClipEvent, bone_world: &[f32; 16]) -> [f32; 3] {
    if e.offset == [0.0; 3] {
        return [0.0; 3];
    }
    let w = event_world(unit, e, bone_world);
    let origin = if e.attach { *bone_world } else { crate::map_monfx_bones::unit_world(unit).unwrap_or(*bone_world) };
    std::array::from_fn(|c| w[12 + c] - origin[12 + c])
}
impl super::EffectMotion for BoneFollow {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let w = self.world();
        let start = self.local.as_ref().map_or([0.0; 3], |(_, s)| *s);
        (std::array::from_fn(|j| w[12 + j] - start[j] - self.anchor[j]), self.dir)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        self.local.as_ref().map(|_| super::spawn_offset::matrix_heading(&self.world()))
    }
    fn range_end(&self) -> Option<f32> {
        self.ended.load(std::sync::atomic::Ordering::Acquire).then_some(0.0)
    }
    fn ground_y(&self) -> Option<f32> {
        Some(crate::map_monfx_bones::unit_world(self.unit).map_or(self.ground_y, |w| w[13]))
    }
}

/// Owner motion of a detached clip effect: at rest, heading the rotation of its spawn transform.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub dir: [f32; 3],
    pub rotation: [f32; 4],
}
impl super::EffectMotion for Placed {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        ([0.0; 3], self.dir)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        Some(self.rotation)
    }
}

/// Policy line printed with the first instance of every clip program.
pub const CLIP_POLICY: &str = "monfx clip effect: SpawnVFX of the monster combined.timelines (SOURCE event, time, program, bone, attachToEntity); fired when the drawn clip clock crosses the event time (clip change / wrap replays, first sight only within 0.1 s: HOST POLICY); spawn transform TRS(translationOffset, rotationOffset) x R(orientationBoneName) x B (SOURCE): attach true B = event bone socket (pose bone world x unit world), the transform rides it; false B = unit world, the effect stays at the unit origin; orientation = that transform's rotation; duration 0 -> isRunning to the clip end (HYPOTHESIS); no light, no __a_MonsterState, owner velocity 0 (UNRESOLVED); new work, unapproved; D2R_MONFX_CLIP=0 off";

static SEEN: Mutex<BTreeMap<u64, Seen>> = Mutex::new(BTreeMap::new());
/// (spawned, skipped without a drawn bone, start failures).
static CLIP_COUNTS: Mutex<(u64, u64, u64)> = Mutex::new((0, 0, 0));
static CLIP_PRINTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Started clip effects by "<kind> <clip>" (play report receipt).
static CLIP_SPAWNS: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());
/// The crossed events still waiting for their bone's first drawn pose.
static POSE_WAITS: Mutex<Vec<PoseWait>> = Mutex::new(Vec::new());
/// Active attached non-death clip soft-stop handles keyed by `(unit, clip, event_index)`.
static ACTIVE_ATTACH: Mutex<BTreeMap<(u64, String, usize), std::sync::Arc<std::sync::atomic::AtomicBool>>> =
    Mutex::new(BTreeMap::new());
/// (queued, started late, lost) of [`POSE_WAITS`].
static POSE_WAIT_COUNTS: Mutex<(u64, u64, u64)> = Mutex::new((0, 0, 0));
/// Off switch of the pose wait: `0` skips an event without a drawn pose, as before.
pub const OFF_ENV_POSE_WAIT: &str = "D2R_MONFX_POSE_WAIT";

/// A clip event crossed before the unit's bone had a drawn pose (the kind's model is still
/// staging on the unit's first frames, so `map_monfx_bones` has no world yet: CPU test
/// `an_event_crossed_before_the_pose_waits_for_it`). HOST POLICY: it waits while the unit stays in that clip
/// and starts at the first drawn pose; it is lost when the unit leaves the clip or the scene.
#[derive(Clone, Debug, PartialEq)]
pub struct PoseWait {
    pub unit: u64,
    pub clip: String,
    /// Index of the event in the kind's clip events.
    pub event: usize,
    pub bone: String,
}

fn pose_wait_on() -> bool {
    std::env::var(OFF_ENV_POSE_WAIT).map(|v| v.trim() != "0").unwrap_or(true)
}

/// Queues `w` unless the same event of the same unit's clip already waits. True when queued.
pub fn queue_pose_wait(waits: &mut Vec<PoseWait>, w: PoseWait) -> bool {
    if waits.contains(&w) {
        return false;
    }
    waits.push(w);
    true
}

/// The waits whose unit is still in the clip (`clips`: renderer id -> drawn clip of this frame) and whose bone has a
/// pose now (`posed`) are taken out as ready; the waits whose unit left the clip or the scene are dropped and counted
/// as lost; the rest keep waiting.
pub fn take_pose_waits(waits: &mut Vec<PoseWait>, clips: &BTreeMap<u64, String>, posed: &dyn Fn(u64, &str) -> bool) -> (Vec<PoseWait>, u64) {
    let mut ready = Vec::new();
    let mut lost = 0;
    waits.retain(|w| match clips.get(&w.unit) {
        Some(c) if *c == w.clip => {
            if posed(w.unit, &w.bone) {
                ready.push(w.clone());
                false
            } else {
                true
            }
        }
        _ => {
            lost += 1;
            false
        }
    });
    (ready, lost)
}

/// Resolves the spawn pose matrix for event `e` on `unit`: the event bone's drawn world, or the drawn unit world
/// when the event is detached and has no orientation bone (e.g. Arachnid's detached empty-bone slime pool).
pub fn event_pose_world(unit: u64, e: &ClipEvent) -> Option<[f32; 16]> {
    crate::map_monfx_bones::bone_world(unit, &e.bone).or_else(|| {
        (!e.attach && e.orient_bone.is_empty())
            .then(|| crate::map_monfx_bones::unit_world(unit))
            .flatten()
    })
}

/// Soft-stops any active attached non-death clip emitter whose unit left that clip or departed the scene.
pub fn retire_inactive_attach(
    active: &mut BTreeMap<(u64, String, usize), std::sync::Arc<std::sync::atomic::AtomicBool>>,
    drawn: &BTreeMap<u64, String>,
) {
    active.retain(|(unit, clip, _), stop| {
        if drawn.get(unit).is_some_and(|c| c == clip) {
            true
        } else {
            stop.store(true, std::sync::atomic::Ordering::Release);
            false
        }
    });
}

/// Records `stop` as the active attached handle for `key`, soft-stopping any prior handle for the same key so
/// restarted casts never overlap two active emitters on the same socket.
pub fn replace_active_attach(
    active: &mut BTreeMap<(u64, String, usize), std::sync::Arc<std::sync::atomic::AtomicBool>>,
    key: (u64, String, usize),
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    if let Some(prev) = active.insert(key, stop) {
        prev.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// The start of clip event `e` on unit `unit` (`bw`: the event bone's drawn world, `dir`: the unit facing or the
/// connected heading): (anchor, offset, owner motion). Attached: anchored at the bone, riding the socket with the spawn
/// transform; detached: anchored at the unit origin, at rest with the spawn transform's heading. A connected event
/// keeps the bone and heads along `dir`.
pub fn clip_placement(unit: u64, e: &ClipEvent, bw: &[f32; 16], dir: [f32; 3]) -> ([f32; 3], [f32; 3], std::sync::Arc<dyn super::EffectMotion>) {
    clip_placement_with_stop(unit, e, bw, dir, None)
}

fn clip_placement_with_stop(
    unit: u64,
    e: &ClipEvent,
    bw: &[f32; 16],
    dir: [f32; 3],
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> ([f32; 3], [f32; 3], std::sync::Arc<dyn super::EffectMotion>) {
    let bone_at = [bw[12], bw[13], bw[14]];
    if e.target_bone.is_some() {
        let motion: std::sync::Arc<dyn super::EffectMotion> = if e.attach {
            let mut follow = BoneFollow::new(unit, &e.bone, bone_at, dir);
            if let Some(stop) = stop {
                follow = follow.with_stop(stop);
            }
            std::sync::Arc::new(follow)
        } else {
            std::sync::Arc::new(super::Fixed { dir })
        };
        return (bone_at, [0.0; 3], motion);
    }
    let world = event_world(unit, e, bw);
    if e.attach {
        let offset = std::array::from_fn(|c| world[12 + c] - bone_at[c]);
        let mut follow = BoneFollow::new(unit, &e.bone, bone_at, dir).with_local(event_local(unit, e), offset);
        if let Some(stop) = stop {
            follow = follow.with_stop(stop);
        }
        return (bone_at, offset, std::sync::Arc::new(follow));
    }
    let base = crate::map_monfx_bones::unit_world(unit).unwrap_or(*bw);
    let at = [base[12], base[13], base[14]];
    let offset = std::array::from_fn(|c| world[12 + c] - at[c]);
    (at, offset, std::sync::Arc::new(Placed { dir, rotation: super::spawn_offset::matrix_heading(&world) }))
}

/// Assassin sentry trap programs carrying `Diablo_Light` layers (`sentryLight_neutral`, `sentryLight`,
/// `ChargedBolt_death_01`, `ChargedBolt_death_02`) emit dynamic point lights into the map light grid.
fn sentry_light_program(program: &str) -> bool {
    let lower = program.to_ascii_lowercase();
    lower.contains("chargeboltsentry/")
        && (lower.contains("sentrylight") || lower.contains("chargedbolt_death"))
}

/// Stage any `SpawnObjectEffect` timeline events for a monster unit (`CowKind::stage` hook).
/// Uses `diabclip::capture_actor` + `ObjFxMotion` to skin the hidden VFX shell part (e.g. Mephisto's
/// `body_vfxshell.model` on `special2` during `death` and `arms_vfxshell.model` on `special1` during `attack2`).
pub fn stage_object_effects(
    unit: u64,
    monstats: &str,
    set: &crate::map_actor::ActorSet,
    clip: &str,
    t: f32,
    world: [f32; 16],
) {
    if !clip_on() || !super::diabclip::objfx_on() {
        return;
    }
    let key = monstats.to_ascii_lowercase();
    let hd_key = HD_DIRS.lock().ok().and_then(|d| d.get(&key).cloned());
    let Some((evs, dur)) = OBJFX_CLIPS.lock().ok().and_then(|g| {
        g.get(&key)
            .or_else(|| hd_key.as_deref().and_then(|hd| g.get(hd)))
            .and_then(|clips| clips.get(clip))
            .cloned()
    }) else {
        if let Ok(mut seen) = OBJFX_SEEN.lock()
            && seen.contains_key(&unit)
        {
            seen.insert(unit, (clip.to_string(), t));
        }
        return;
    };
    let prev = OBJFX_SEEN
        .lock()
        .ok()
        .and_then(|mut seen| seen.insert(unit, (clip.to_string(), t)));
    let due: Vec<&ObjFxEvent> = evs.iter().filter(|e| crossed(prev.as_ref(), clip, t, e.time)).collect();
    if due.is_empty() {
        return;
    }
    let clip_fx: Vec<super::diabclip::ClipFx> = due
        .iter()
        .map(|e| super::diabclip::ClipFx {
            clip: clip.to_string(),
            kind: "SpawnObjectEffect".into(),
            program: e.program.clone(),
            time: e.time,
            duration: e.duration,
            bone: e.part.clone(),
            target_bone: None,
            hard_kill: e.hard_kill,
            translation_offset: [0.0; 3],
            orientation_bone: String::new(),
            rotation_offset: [0.0; 3],
            unported: Vec::new(),
        })
        .collect();
    let steps = vec![super::diabclip::Step { clip: clip.into(), start: 0.0, length: dur, clip_s: dur }];
    let clips_map: BTreeMap<String, (Vec<super::diabclip::ClipFx>, f32)> = [(clip.to_string(), (clip_fx, dur))].into();
    let cap = super::diabclip::capture_actor(CLIP_KEY_BASE, set, clip, steps, world, &clips_map);
    let parts = cap.parts.clone().unwrap_or_default();
    if cap.skins.is_empty() || parts.is_empty() {
        return;
    }
    let f = [world[8], 0.0, world[10]];
    let fl = (f[0] * f[0] + f[2] * f[2]).sqrt();
    let dir = if fl > 1e-6 { [f[0] / fl, 0.0, f[2] / fl] } else { [0.0, 0.0, 1.0] };
    let mut queued = Vec::new();
    for e in due {
        let meshes: Vec<usize> = parts.iter().enumerate().filter(|(_, m)| m.part == e.part).map(|(i, _)| i).collect();
        if meshes.is_empty() {
            continue;
        }
        let end = if e.duration <= 0.0 { dur } else { (e.time + e.duration).min(dur) };
        let start = e.time.max(t);
        if end <= start {
            continue;
        }
        let motion = std::sync::Arc::new(super::diabclip::ObjFxMotion {
            skins: cap.skins.clone(),
            parts: parts.clone(),
            meshes,
            start,
            anchor: cap.at,
            world,
            dir,
        });
        queued.push((
            monstats.to_string(),
            clip.to_string(),
            unit,
            super::EffectUnit {
                missile: None,
                program: e.program.clone(),
                anchor: cap.at,
                delay_s: 0.0,
                life_s: (end - start).max(0.0),
                offset: [0.0; 3],
                track: None,
                missile_frames: None,
                motion,
                running_for_life: true,
                hide_at_end: e.hard_kill,
                light: false,
                label: format!("{monstats} {clip} objfx {} (monfx, unit {unit})", e.part),
                host_ints: Vec::new(),
                seed: None,
                policies: Vec::new(),
                model_missile: false,
            },
        ));
    }
    if !queued.is_empty()
        && let Ok(mut q) = PENDING_OBJFX.lock()
    {
        q.extend(queued);
    }
}

/// Scene HOOK, every frame after the casts of the tick: the clip effects whose event time the units' drawn clips
/// crossed, started as castapi units (`CastFx::equipment_fx`: overlay lifecycle, own motion).
pub fn clip_fx_frame(s: &mut super::super::ParticleStreamer, root: &std::path::Path) {
    if !clip_on() {
        return;
    }
    let pending_objfx = PENDING_OBJFX.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    if !pending_objfx.is_empty() {
        let mut counts = CLIP_COUNTS.lock().unwrap_or_else(|e| e.into_inner());
        for (monstats, clip, unit_id, u) in pending_objfx {
            let program = u.program.clone();
            let at = u.anchor;
            let life = u.life_s;
            let first = CLIP_PRINTED.lock().map(|mut v| if v.contains(&program) { false } else { v.push(program.clone()); true }).unwrap_or(false);
            match super::super::cast::CastFx::equipment_fx(root, &s.catalogue, u) {
                Ok(fx) => {
                    if first {
                        println!("906 monfx {monstats} {clip} SpawnObjectEffect {program} at {at:?} life {life:.3} s (unit {unit_id})");
                    }
                    counts.0 += 1;
                    *CLIP_SPAWNS.lock().unwrap_or_else(|e| e.into_inner()).entry(format!("{monstats} {clip}")).or_default() += 1;
                    s.casts.push(fx);
                }
                Err(err) => {
                    if counts.2 == 0 {
                        println!("906 monfx {monstats} {clip} SpawnObjectEffect {program} not started ({err})");
                    }
                    counts.2 += 1;
                }
            }
        }
    }
    let Ok(kinds) = CLIPS.lock().map(|mut g| g.frame_kinds(external_on())) else { return };
    if kinds.is_empty() {
        return;
    }
    let (units, external_facing) = frame_units(&kinds);
    let present: std::collections::BTreeSet<u64> = units.iter().map(|(clip, _)| clip.id).collect();
    // Companion units (friendly bit) keep their bone worlds (the Druid spirit body follows one).
    #[cfg(feature = "map-viewer")]
    let companions: std::collections::BTreeSet<u64> = crate::map_cows::companions::render_units(|_, _, id| id).into_iter().collect();
    #[cfg(not(feature = "map-viewer"))]
    let companions: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
    // Every unit still in the external store keeps its bone worlds, also
    // a kind without clip effects (the footprint foot bones of a shaped wolf / bear: without this the poses the
    // stage posted were dropped here every frame before units read them; GPU observation: noBonePose 10).
    let staged: std::collections::BTreeSet<u64> = crate::map_external_units::render_units(|_, id, _| id).into_iter().collect();
    crate::map_monfx_bones::retain(&|u| present.contains(&u) || companions.contains(&u) || staged.contains(&u)); // Druid companions + clientgrass staged units
    let Ok(mut seen) = SEEN.lock() else { return };
    seen.retain(|u, _| present.contains(u));
    if let Ok(mut oseen) = OBJFX_SEEN.lock() {
        oseen.retain(|u, _| present.contains(u) || staged.contains(u));
    }
    let mut counts = CLIP_COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    let wait_on = pose_wait_on();
    let mut waits = POSE_WAITS.lock().unwrap_or_else(|e| e.into_inner());
    let mut wait_counts = POSE_WAIT_COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    // The waiting events whose bone (or unit origin for detached unit-origin events) is drawn now start this frame.
    let drawn: BTreeMap<u64, String> = units.iter().map(|(uc, _)| (uc.id, uc.clip.clone())).collect();
    let unit_kinds: BTreeMap<u64, &str> = units.iter().map(|(uc, _)| (uc.id, uc.monstats.as_str())).collect();
    let mut active_attach = ACTIVE_ATTACH.lock().unwrap_or_else(|e| e.into_inner());
    retire_inactive_attach(&mut active_attach, &drawn);
    let (ready, lost) = take_pose_waits(&mut waits, &drawn, &|u, b| {
        if crate::map_monfx_bones::bone_world(u, b).is_some() {
            return true;
        }
        let Some(kind) = unit_kinds.get(&u) else { return false };
        let Some(clip) = drawn.get(&u) else { return false };
        let is_detached_unit = kinds
            .get(*kind)
            .and_then(|c| c.get(clip))
            .is_some_and(|(evs, _)| evs.iter().any(|e| !e.attach && e.orient_bone.is_empty() && e.bone == b));
        is_detached_unit && crate::map_monfx_bones::unit_world(u).is_some()
    });
    if lost > 0 && wait_counts.2 == 0 {
        println!("906 monfx pose wait: {lost} event(s) lost (the unit left the clip before its first drawn pose)");
    }
    wait_counts.2 += lost;
    let late: Vec<(u64, usize)> = ready.iter().map(|w| (w.unit, w.event)).collect();
    for (uc, barrier) in &units {
        let Some(clips) = kinds.get(&uc.monstats) else { continue };
        let prev = seen.insert(uc.id, (uc.clip.clone(), uc.t));
        let Some((evs, dur)) = clips.get(&uc.clip) else { continue };
        let crossed = evs.iter().enumerate().filter(|(_, e)| warlock_demon::crosses(uc, prev.as_ref(), e.time)).map(|(k, _)| (k, false));
        let due: Vec<(usize, bool)> = late.iter().filter(|(u, _)| *u == uc.id).map(|(_, k)| (*k, true)).chain(crossed).collect();
        for (k, is_late) in due {
            let Some(e) = evs.get(k) else { continue };
            let Some(bw) = event_pose_world(uc.id, e) else {
                if counts.1 == 0 {
                    println!("906 monfx {} {} {} on {}: no drawn pose of the bone ({}; counted in the report)", uc.monstats, uc.clip, e.program, e.bone,
                        if wait_on { "waits for the first drawn pose" } else { "skipped" });
                }
                counts.1 += 1;
                if wait_on && queue_pose_wait(&mut waits, PoseWait { unit: uc.id, clip: uc.clip.clone(), event: k, bone: e.bone.clone() }) {
                    wait_counts.0 += 1;
                }
                continue;
            };
            if is_late {
                if wait_counts.1 == 0 {
                    println!("906 monfx {} {} {} on {}: started at the first drawn pose, clip t {:.3} (event t {:.3}; pose wait, HOST POLICY)", uc.monstats, uc.clip, e.program, e.bone, uc.t, e.time);
                }
                wait_counts.1 += 1;
            }
            let facing = barrier.map(|(_, facing)| facing).or_else(|| external_facing.get(&uc.id).copied()).or_else(|| crate::map_units::unit(uc.id).map(|u| u.facing));
            let mut dir = facing.map_or([1.0, 0.0, 0.0], |facing| [facing.cos(), 0.0, facing.sin()]);
            // orient `SpawnVFXConnected` events (e.g. Duriel `duriel_death_gush`, Diablo `Diablo_lightning_hands`)
            // along the vector from `sourceBoneName` -> `targetBoneName` when both bone poses are available.
            if let Some(tb) = &e.target_bone
                && let Some(tw) = crate::map_monfx_bones::bone_world(uc.id, tb)
            {
                let d = [tw[12] - bw[12], tw[13] - bw[13], tw[14] - bw[14]];
                let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                if len > 1e-4 {
                    dir = [d[0] / len, d[1] / len, d[2] / len];
                }
            }
            // A late start keeps the event's end: duration 0 runs to the clip end from the drawn time (HYPOTHESIS as above).
            let life = if e.duration > 0.0 { e.duration } else { (dur - if is_late { uc.t.max(e.time) } else { e.time }).max(0.0) };
            let attach_stop = (e.attach && !uc.clip.eq_ignore_ascii_case("death"))
                .then(|| std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
            let (at, offset, motion) = clip_placement_with_stop(uc.id, e, &bw, dir, attach_stop.clone());
            let first = CLIP_PRINTED.lock().map(|mut v| if v.contains(&e.program) { false } else { v.push(e.program.clone()); true }).unwrap_or(false);
            let u = super::EffectUnit {
                missile: None,
                program: e.program.clone(),
                anchor: at,
                delay_s: 0.0,
                life_s: life,
                offset,
                track: None,
                missile_frames: None,
                motion,
                running_for_life: true,
                hide_at_end: e.hard_kill,
                light: sentry_light_program(&e.program) || clip_light_enabled(&e.program),
                label: format!("{} {} fx {} (monfx, unit {})", uc.monstats, uc.clip, e.bone, uc.id),
                host_ints: clip_host_ints(&uc.clip, &e.program),
                seed: None,
                policies: if first { vec![CLIP_POLICY.into()] } else { Vec::new() },
                model_missile: false,
            };
            match super::super::cast::CastFx::equipment_fx(root, &s.catalogue, u) {
                Ok(mut fx) => {
                    if let Some((skill, _)) = barrier {
                        fx.report.class_skill = Some(*skill);
                    }
                    if let Some(stop) = attach_stop {
                        replace_active_attach(&mut active_attach, (uc.id, uc.clip.clone(), k), stop);
                    }
                    if first {
                        println!("906 monfx {} {} {} at {at:?} t {:.3} life {life:.3} s (unit {}); {CLIP_POLICY}", uc.monstats, uc.clip, e.program, uc.t, uc.id);
                    }
                    counts.0 += 1;
                    *CLIP_SPAWNS.lock().unwrap_or_else(|e| e.into_inner()).entry(format!("{} {}", uc.monstats, uc.clip)).or_default() += 1;
                    s.casts.push(fx);
                }
                Err(err) => {
                    if counts.2 == 0 {
                        println!("906 monfx {} {} {} not started ({err})", uc.monstats, uc.clip, e.program);
                    }
                    counts.2 += 1;
                }
            }
        }
    }
}

/// The frame's clip units (the map units, the barrier actors, the external units),
/// each unit once, and the external facings; moved out of `clip_fx_frame` unchanged so a CPU test can count them.
fn frame_units(kinds: &BTreeMap<String, KindClips>) -> (Vec<(crate::map_units::UnitClip, Option<(u32, f32)>)>, BTreeMap<u64, f32>) {
    let units = crate::map_units::unit_clips().into_iter().map(|clip| (clip, None));
    #[cfg(feature = "map-viewer")]
    let units = units.chain(crate::map_cows::companions::barriers::clip_actors()
        .into_iter().map(|(clip, skill, facing)| (clip, Some((skill, facing)))));
    // The external units (a game server's monsters, the third
    // source of the Cows stage) cross their clip events as well, at the drawn clip time of that stage.
    let (external, external_facing) = external_clips(kinds);
    let units = units.chain(external.into_iter().map(|clip| (clip, None)));
    // ancients-fx 1211: the server objects of the object kinds (posted by the object stage on their mode clock).
    let objects = if object_clip_on() { object_units() } else { Vec::new() };
    let units = units.chain(objects.into_iter().map(|clip| (clip, None)));
    (units.collect(), external_facing)
}

/// ancients-fx 1211: the object clip units of this frame (map_monfx_bones object store, the object host clock).
#[cfg(feature = "map-shadow")]
fn object_units() -> Vec<crate::map_units::UnitClip> {
    crate::map_monfx_bones::object_clips(crate::object_pick::actors::door_anim::now())
}
#[cfg(not(feature = "map-shadow"))]
fn object_units() -> Vec<crate::map_units::UnitClip> {
    Vec::new()
}

/// The clips of the external units (`map_external_units`) whose kind has clip effects, at
/// the drawn time of the Cows stage (`cow_clip_t`: the corpse holds 0, looped clips wrap, others clamp), and
/// their facings by renderer id. A unit without a facing is not drawn, so it has no clip here.
///
/// The clip is the one the stage draws: the skill-bound state clip the store names for the unit (`sq_state`: SQ
/// draws the (used skill, step 0) state, e.g. the Fallen Shaman's Resurrect `attack2`; SC its skill state), else the
/// mode's own clip.
fn external_clips(kinds: &BTreeMap<String, KindClips>) -> (Vec<crate::map_units::UnitClip>, BTreeMap<u64, f32>) {
    warlock_demon::NATIVE.with_activation(|gate, active| {
        crate::map_external_units::with_external_units(|store| external_clips_from_store(kinds, store, gate, active))
    })
}

fn external_clips_from_store(
    kinds: &BTreeMap<String, KindClips>,
    store: &crate::map_external_units::ExternalUnits,
    gate: &mut warlock_demon::Activation,
    active: bool,
) -> (Vec<crate::map_units::UnitClip>, BTreeMap<u64, f32>) {
    use crate::map_units::UnitMode;
    let mut facings = BTreeMap::new();
    gate.retain(store);
    let state_clips = store.clips();
    let clips = store.render_units(|u, id, facing| {
        let clip = state_clips.get(&id).copied().unwrap_or(u.mode.clip());
        let kind = gate.external_kind(active, id, u, clip, kinds)?;
        let dur = kinds.get(&kind)?.get(clip)?.1;
        let t = if u.mode == UnitMode::Dead { 0.0 } else if u.mode.looped() { u.clip_t.rem_euclid(dur.max(1e-4)) } else { u.clip_t.clamp(0.0, (dur - 1e-4).max(0.0)) };
        Some((crate::map_units::UnitClip { id, monstats: kind, hd_dir: String::new(), clip: clip.into(), t, dur, looped: u.mode.looped(), world: u.pos }, facing))
    });
    let clips = clips.into_iter().flatten().map(|(c, f)| {
        facings.insert(c.id, f);
        c
    }).collect();
    (clips, facings)
}

/// The kind-map key and the count of played events (time inside the clip) of `clip` for a unit of kind `monstats`
/// (its own clip kind, else its external-only kind); None when the kind has no effects in that clip.
pub fn played_events(monstats: &str, clip: &str) -> Option<(String, usize)> {
    let count = |c: &KindClips| c.get(clip).map(|(evs, dur)| evs.iter().filter(|e| e.time < dur - 1e-4).count()).filter(|n| *n > 0);
    let store = CLIPS.lock().ok()?;
    if let Some(n) = store.own.get(monstats).and_then(count) {
        return Some((monstats.to_string(), n));
    }
    let n = store.external.get(monstats).and_then(count)?;
    Some((format!("{EXT_PREFIX}{monstats}"), n))
}

/// Play report receipt of the clip effects.
pub fn clip_report() -> serde_json::Value {
    let c = CLIP_COUNTS.lock().map(|c| *c).unwrap_or_default();
    let w = POSE_WAIT_COUNTS.lock().map(|c| *c).unwrap_or_default();
    let by_clip = CLIP_SPAWNS.lock().map(|m| m.clone()).unwrap_or_default();
    serde_json::json!({"on": clip_on(), "offSwitch": OFF_ENV_CLIP, "spawned": c.0, "spawnedByClip": by_clip, "noBonePose": c.1, "startFailures": c.2, "policy": CLIP_POLICY,
        "poseWait": {"on": pose_wait_on(), "offSwitch": OFF_ENV_POSE_WAIT, "queued": w.0, "startedLate": w.1, "lost": w.2}})
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_game::missile_collision::{hit_result, EndKind, MissileRow};

    fn read_game(rel: &str) -> std::result::Result<Vec<u8>, String> {
        let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    /// The frame's kind map is shared until a kind is added, replaced or removed, then holds that change.
    #[test]
    fn the_frame_kind_map_is_rebuilt_only_after_a_change() {
        let kind = |clip: &str| KindClips::from([(clip.to_string(), (Vec::new(), 1.0))]);
        let mut store = ClipStore::new();
        store.insert("fallen1", kind("death"));
        store.insert_external("andariel", kind("death"));
        let first = store.frame_kinds(true);
        assert_eq!(first.keys().collect::<Vec<_>>(), ["external:andariel", "fallen1"]);
        assert!(Arc::ptr_eq(&first, &store.frame_kinds(true)), "no copy without a change");
        store.insert("fallen1", kind("attack1"));
        let replaced = store.frame_kinds(true);
        assert!(replaced["fallen1"].contains_key("attack1") && !replaced["fallen1"].contains_key("death"), "same count, new clips");
        assert!(first["fallen1"].contains_key("death"), "a frame keeps the map it took");
        store.insert_external("andariel", kind("attack1"));
        assert!(store.frame_kinds(true)["external:andariel"].contains_key("attack1"));
        store.remove_external("andariel");
        assert!(!store.frame_kinds(true).contains_key("external:andariel"));
        store.insert_external("andariel", kind("death"));
        assert_eq!(store.frame_kinds(false).keys().collect::<Vec<_>>(), ["fallen1"], "the external switch");
        assert_eq!(store.frame_kinds(true).len(), 2);
    }

    /// The Fallen Shaman's attack2 flash (t 0.033) is crossed
    /// on the unit's first frame (first sight within 0.1 s), before its model is staged, so its bone has no world yet.
    /// The event waits and is ready on the first frame the bone has a pose; a wait of a unit that left the clip is lost.
    #[test]
    fn an_event_crossed_before_the_pose_waits_for_it() {
        use crate::map_monfx_bones::{bone_world, put, set_wanted};
        let unit = 0x1300_7001u64;
        // Frame 1: first sight at the drawn clip time 0.05 crosses the event time 0.033; no pose was put yet.
        assert!(crossed(None, "attack2", 0.05, 0.033));
        assert!(bone_world(unit, "L_weapon_attach").is_none());
        let mut waits = Vec::new();
        let w = PoseWait { unit, clip: "attack2".into(), event: 0, bone: "L_weapon_attach".into() };
        assert!(queue_pose_wait(&mut waits, w.clone()));
        assert!(!queue_pose_wait(&mut waits, w.clone()), "one wait per event");
        // Frame 2: the clip went on (0.083 > 0.033, so the event is not crossed again) and there is still no pose.
        assert!(!crossed(Some(&("attack2".into(), 0.05)), "attack2", 0.083, 0.033));
        let posed = |u: u64, b: &str| bone_world(u, b).is_some();
        let clips: BTreeMap<u64, String> = [(unit, "attack2".to_string())].into();
        let (ready, lost) = take_pose_waits(&mut waits, &clips, &posed);
        assert!(ready.is_empty() && lost == 0 && waits.len() == 1);
        // Frame 3: the model is staged and the bone has its first world: the event is ready now.
        set_wanted("monfx-wait-kind", vec!["L_weapon_attach".into()]);
        let id = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0f32];
        put(unit, "monfx-wait-kind", &|n| (n == "L_weapon_attach").then_some(0), &[id], &id);
        let (ready, lost) = take_pose_waits(&mut waits, &clips, &posed);
        assert_eq!((ready, lost, waits.len()), (vec![w.clone()], 0, 0));
        // A unit that left the clip before its pose loses the wait.
        let other = PoseWait { unit: 0x1300_7002, ..w };
        assert!(queue_pose_wait(&mut waits, other));
        let clips: BTreeMap<u64, String> = [(0x1300_7002u64, "neutral".to_string())].into();
        let (ready, lost) = take_pose_waits(&mut waits, &clips, &posed);
        assert!(ready.is_empty() && lost == 1 && waits.is_empty());
    }

    /// A server Fallen (fallen2, HD dir fallen1) dying over 0.5 s at 60 fps is one clip unit
    /// per frame (no second external path) and starts its death bloodspray exactly once; its own monstats gets the
    /// kind's bones; an external-only kind (andariel) reaches only the external unit under its prefix.
    #[test]
    fn server_fallen_death_spawns_one_bloodspray() {
        use crate::map_external_units::{external_id, with_external_units, ExternalUnit};
        use crate::map_units::UnitMode;
        let ev = |program: &str, time: f32| ClipEvent { program: program.into(), time, duration: 0.0, bone: "neck_bind_jnt".into(), target_bone: None, attach: true, hard_kill: false, offset: [0.0; 3], orient_bone: String::new(), rotation: [0.0; 3] };
        let mut kinds = BTreeMap::new();
        kinds.insert("fallen1".to_string(), KindClips::from([("death".to_string(), (vec![ev("vfx_fallen_bloodspray.particles", 0.105), ev("vfx_fallen_bloodarc.particles", 0.3)], 1.0))]));
        kinds.insert(format!("{EXT_PREFIX}andariel"), KindClips::from([("death".to_string(), (vec![ev("andariel_death.particles", 0.2)], 3.0))]));
        HD_DIRS.lock().unwrap().extend([("fallen2".to_string(), "fallen1".to_string()), ("andariel".to_string(), "andariel".to_string())]);
        let (fallen, andy) = (0x1317_0001u64, 0x1317_0002u64);
        let unit = |m: &str, t: f32| ExternalUnit { monstats: m.into(), pos: [1., 0., 2.], facing: Some(0.5), mode: UnitMode::Death, clip_t: t, life: 0., rh: None, sh: None, ghostly_mode: None, parts: None, color_shift: None };
        let (fid, aid) = (external_id(fallen).unwrap(), external_id(andy).unwrap());
        let mut prev: BTreeMap<u64, Seen> = BTreeMap::new();
        let mut fired: BTreeMap<(u64, String), u32> = BTreeMap::new();
        for f in 0..30 {
            let t = f as f32 / 60.0;
            with_external_units(|u| {
                u.set(fallen, unit("fallen2", t));
                u.set(andy, unit("andariel", t));
            });
            let (units, _) = frame_units(&kinds);
            let mine: Vec<_> = units.iter().filter(|(c, _)| c.id == fid || c.id == aid).collect();
            assert_eq!(mine.len(), 2, "frame {f}: each server unit is one clip unit: {:?}", mine.iter().map(|(c, _)| (c.id, &c.monstats)).collect::<Vec<_>>());
            for (uc, _) in mine {
                let p = prev.insert(uc.id, (uc.clip.clone(), uc.t));
                for e in &kinds[&uc.monstats][&uc.clip].0 {
                    if crossed(p.as_ref(), &uc.clip, uc.t, e.time) {
                        *fired.entry((uc.id, e.program.clone())).or_default() += 1;
                    }
                }
            }
        }
        with_external_units(|u| [fallen, andy].iter().for_each(|k| { u.remove(*k); }));
        assert_eq!(fired.get(&(fid, "vfx_fallen_bloodspray.particles".to_string())), Some(&1), "{fired:?}");
        assert_eq!(fired.get(&(fid, "vfx_fallen_bloodarc.particles".to_string())), Some(&1), "{fired:?}");
        assert_eq!(fired.get(&(aid, "andariel_death.particles".to_string())), Some(&1), "{fired:?}");
        assert_eq!(fired.len(), 3, "{fired:?}");
        assert!(crate::map_monfx_bones::wants("fallen2"), "the server kind's own monstats wants the fallen1 bones");
        // A map unit named andariel does not read the external-only kind.
        assert!(!kinds.contains_key("andariel"));
    }

    /// An external unit (a server's monster) gives its clip at the Cows drawn time; a unit of a
    /// kind without clip effects, or without a facing, gives none.
    #[test]
    fn external_units_give_their_clips() {
        use crate::map_external_units::{external_id, with_external_units, ExternalUnit};
        use crate::map_units::UnitMode;
        let unit = |monstats: &str, mode, clip_t, facing| ExternalUnit { monstats: monstats.into(), pos: [1., 0., 2.], facing, mode, clip_t, life: 1., rh: None, sh: None, ghostly_mode: None, parts: None, color_shift: None };
        let keys = [0x1300_0001u64, 0x1300_0002, 0x1300_0003, 0x1300_0004];
        with_external_units(|u| {
            u.set(keys[0], unit("fallen1", UnitMode::Death, 0.2, Some(1.5)));
            u.set(keys[1], unit("fallenshaman1", UnitMode::Attack2, 9.0, Some(0.5)));
            u.set(keys[2], unit("fallen1", UnitMode::Death, 0.2, None));
            u.set(keys[3], unit("zombie1", UnitMode::Death, 0.2, Some(0.)));
        });
        let mut kinds = BTreeMap::new();
        kinds.insert("fallen1".to_string(), KindClips::from([("death".to_string(), (Vec::new(), 1.0))]));
        kinds.insert("fallenshaman1".to_string(), KindClips::from([("attack2".to_string(), (Vec::new(), 0.7))]));
        let (clips, facings) = external_clips(&kinds);
        with_external_units(|u| keys.iter().for_each(|k| { u.remove(*k); }));
        let mine: Vec<_> = clips.iter().filter(|c| keys.iter().any(|k| external_id(*k) == Some(c.id))).collect();
        assert_eq!(mine.len(), 2, "the facing-less unit and the kind without effects give no clip");
        let death = mine.iter().find(|c| c.monstats == "fallen1").unwrap();
        assert_eq!((death.clip.as_str(), death.t), ("death", 0.2));
        assert_eq!(facings.get(&death.id), Some(&1.5));
        let cast = mine.iter().find(|c| c.monstats == "fallenshaman1").unwrap();
        assert_eq!(cast.clip, "attack2");
        assert!((cast.t - 0.7).abs() < 1e-3, "a one-shot clamps inside its clip as Cows draws it: {}", cast.t);
    }

    /// The crossing rule: within a clip, after a clip change, across a wrap / restart, at first sight.
    #[test]
    fn clip_event_crossing() {
        let p = |c: &str, t: f32| Some((c.to_string(), t));
        assert!(crossed(p("attack2", 0.02).as_ref(), "attack2", 0.05, 0.0333));
        assert!(!crossed(p("attack2", 0.04).as_ref(), "attack2", 0.06, 0.0333), "already fired");
        assert!(crossed(p("neutral", 0.9).as_ref(), "attack2", 0.05, 0.0333), "clip change replays from 0");
        assert!(!crossed(p("neutral", 0.9).as_ref(), "attack2", 0.02, 0.0333));
        assert!(crossed(p("attack2", 0.65).as_ref(), "attack2", 0.04, 0.0333), "restart of the same clip");
        assert!(crossed(p("walk", 0.90).as_ref(), "walk", 0.05, 0.95), "wrap passes the late event");
        assert!(crossed(None, "death", 0.09, 0.08) && !crossed(None, "death", 0.5, 0.08), "first sight");
    }

    /// The SpawnVFX events of a timelines document; attachToEntity false is played (fixed), translationOffset and
    /// rotationOffset are kept on SpawnVFX; another event kind is not a clip effect.
    #[test]
    fn kind_clip_events() {
        let ev = |t: f64, file: &str, attach: bool, bone: &str, off: f64, rot: f64| {
            serde_json::json!({"type": "SpawnVFX", "eventTimestamp": t, "duration": 0.0, "eventParams": [
                {"parameterName": "filename", "value": file}, {"parameterName": "attachToEntity", "value": attach}, {"parameterName": "boneName", "value": bone},
                {"parameterName": "translationOffset", "value": {"x": off, "y": 0.0, "z": 0.0}},
                {"parameterName": "rotationOffset", "value": {"x": rot, "y": 0.0, "z": 0.0}}]})
        };
        let tl = serde_json::json!({"timelines": {
            "death": {"duration": 0.933, "animationEvents": [ev(0.105, "a.particles", true, "neck_bind_jnt", 0.0, 0.0), ev(0.3, "b.particles", false, "neck_bind_jnt", 1.0, 0.0)]},
            "attack1": {"duration": 0.5, "animationEvents": [ev(0.1, "c.particles", true, "hand", 0.0, 1.0), {"type": "AnimationReleasePoint", "eventTimestamp": 0.0, "eventParams": []}]}}});
        let (clips, notes) = kind_clips(&tl);
        let (d, dur) = clips.get("death").expect("death");
        assert_eq!(*dur, 0.933);
        assert_eq!(d.len(), 2);
        assert!(d[0].attach && !d[1].attach);
        assert_eq!((d[1].program.as_str(), d[1].time, d[1].bone.as_str(), d[1].offset), ("b.particles", 0.3, "neck_bind_jnt", [1.0, 0.0, 0.0]));
        let (a, _) = clips.get("attack1").expect("attack1");
        assert_eq!((a.len(), a[0].rotation, d[0].rotation), (1, [1.0, 0.0, 0.0], [0.0; 3]));
        assert!(notes.is_empty(), "{notes:?}");
    }

    /// verify Duriel (time-zero `duriel_death.particles` + 6x `SpawnVFXConnected` `duriel_death_gush.particles`),
    /// Andariel, Mephisto, Diablo, Baal, Shenk/Overseer, Ancients 1..3 (including detached `vfx_ancientbarb_defeat_glows`
    /// anchored at `root`), Izual, Radament, Nihlathak, and Blood Golem (`skill1` spawn + `death` despawn) all parse
    /// cleanly from installed CASC `combined.timelines`.
    #[test]
    fn duriel_boss_deaths_and_connected_clip_fx() {
        let mut game = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let mut read_tl = |hd: &str| -> Value {
            let p = timelines_path(hd);
            let bytes = game.read_raw(&p).unwrap_or_else(|e| panic!("read {p}: {}", e.0));
            serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("json {p}: {e}"))
        };
        // 1. Duriel: time-zero `duriel_death.particles` on `root` + 6x `SpawnVFXConnected` `duriel_death_gush.particles`.
        let (duriel_clips, _) = kind_clips(&read_tl("duriel"));
        let (duriel_death, _) = duriel_clips.get("death").expect("duriel death clip");
        assert!(
            duriel_death.iter().any(|e| e.program.to_ascii_lowercase().ends_with("duriel_death.particles")
                && e.bone == "root" && e.time == 0.0 && e.target_bone.is_none()),
            "duriel time-zero death effect missing: {duriel_death:?}"
        );
        let gushes: Vec<_> = duriel_death
            .iter()
            .filter(|e| e.program.to_ascii_lowercase().ends_with("duriel_death_gush.particles"))
            .collect();
        assert_eq!(gushes.len(), 6, "duriel must have all 6 SpawnVFXConnected gushes: {gushes:?}");
        assert!(gushes.iter().all(|g| g.target_bone.as_deref().is_some_and(|t| !t.is_empty())));

        // 2. All other Act Bosses + Shenk + Ancients + Quest Bosses + Blood Golem.
        for (hd, expected_clip, expected_file) in [
            ("andariel", "death", "andariel_deathvortex.particles"),
            ("mephisto", "death", "vfx_mephisto_death.particles"),
            ("diablo", "death", "vfx_diablo_death_fx.particles"),
            ("baalcrab", "death", "baal_death.particles"),
            ("overseer1", "death", "overseer_deathburst.particles"),
            ("ancientbarb1", "death", "vfx_ancientbarb_defeat_glows.particles"),
            ("ancientbarb2", "death", "vfx_ancientbarb2_glow_off.particles"),
            ("ancientbarb3", "death", "vfx_ancientbarb3_glow_off.particles"),
            ("izual", "death", "fx_izual_death.particles"),
            ("radament", "death", "vfx_unraveler_death_pool.particles"),
            ("nihlathakboss", "death", "vfx_nihlathakboss_death_vortex.particles"),
            ("bloodgolem", "skill1", "vfx_bloodgolem_spawn_bloodspray.particles"),
            ("bloodgolem", "death", "vfx_bloodgolem_despawn_bloodspray.particles"),
        ] {
            let (clips, _) = kind_clips(&read_tl(hd));
            let (evs, _) = clips.get(expected_clip).unwrap_or_else(|| panic!("ord22: {hd} missing clip {expected_clip}"));
            assert!(
                evs.iter().any(|e| e.program.to_ascii_lowercase().ends_with(expected_file)),
                "ord22: {hd} {expected_clip} missing {expected_file}: {evs:?}"
            );
        }
        // Verify EXTERNAL_CLIP_KINDS includes every boss and golem kind.
        for required in ["duriel", "andariel", "mephisto", "diablo", "baalcrab", "overseer1", "ancientbarb1", "ancientbarb2", "ancientbarb3", "izual", "radament", "nihlathakboss", "bloodgolem"] {
            assert!(
                EXTERNAL_CLIP_KINDS.iter().any(|(k, _)| *k == required),
                "ord22: EXTERNAL_CLIP_KINDS missing {required}"
            );
        }
        // 3. Mephisto SpawnObjectEffect: `death` on `special2` (`body_vfxshell.model`) and `attack2` on `special1` (`arms_vfxshell.model`).
        let meph_tl = read_tl("mephisto");
        drop(read_tl);
        let meph_ent: Value = serde_json::from_slice(&game.read_raw("data/hd/character/enemy/mephisto.json").unwrap()).unwrap();
        let (_, meph_objfx, meph_notes) = kind_clips_with_objfx(&meph_tl, false, Some(&meph_ent));
        assert!(meph_notes.is_empty(), "mephisto objfx notes should not withhold: {meph_notes:?}");
        let (death_objfx, _) = meph_objfx.get("death").expect("mephisto death SpawnObjectEffect");
        assert!(
            death_objfx.iter().any(|e| e.program.to_ascii_lowercase().ends_with("vfx_mephisto_death_objfx.particles")
                && e.part == "special2"
                && e.model.to_ascii_lowercase().ends_with("body_vfxshell.model")),
            "mephisto death objfx mismatch: {death_objfx:?}"
        );
        let (atk2_objfx, _) = meph_objfx.get("attack2").expect("mephisto attack2 SpawnObjectEffect");
        assert!(
            atk2_objfx.iter().any(|e| e.program.to_ascii_lowercase().ends_with("vfx_mephisto_attack2_objfx.particles")
                && e.part == "special1"
                && e.model.to_ascii_lowercase().ends_with("arms_vfxshell.model")),
            "mephisto attack2 objfx mismatch: {atk2_objfx:?}"
        );
    }

    /// ancients-fx 1211: an object timeline event without a bone takes the entity (attached or detached); the
    /// monster rule is unchanged (detached -> root, attached -> withheld). The object store lists a posted unit for
    /// its hold time, posts its entity world, and the event clock loops or holds by the loop count.
    #[test]
    fn object_clip_units_and_boneless_events() {
        use crate::map_monfx_bones::{bone_world, object_clip_t, object_clips, object_unit, post_object, set_wanted, unit_world, ENTITY_BONE, OBJECT_BIT, OBJECT_HOLD_S};
        let ev = |file: &str, attach: bool, bone: &str, t: f64| {
            format!(
                r#"{{"type":"SpawnVFX","eventTimestamp":{t},"eventParams":[{{"parameterName":"filename","value":"{file}"}},{{"parameterName":"attachToEntity","value":{attach}}},{{"parameterName":"boneName","value":"{bone}"}},{{"parameterName":"hardKillOnTimeout","value":true}}]}}"#
            )
        };
        let tl: Value = serde_json::from_str(&format!(
            r#"{{"timelines":{{"statue_special0":{{"duration":1.233333,"animationEvents":[{},{},{}]}}}}}}"#,
            ev("data/hd/vfx/particles/character/enemy/ancientbarb1/fx_ancientbarb_depetrify_anyaver.particles", true, "", 0.0),
            ev("data/hd/vfx/particles/character/enemy/ancientbarb1/vfx_ancientbarb_glowON.particles", true, "spine_01", 0.0),
            ev("data/hd/vfx/particles/character/enemy/ancientbarb1/vfx_ancientbarb_defeat_glows_statue.particles", false, "", 0.0),
        ))
        .unwrap();
        let (objects, _) = kind_clips_with(&tl, true);
        let evs = &objects["statue_special0"].0;
        assert_eq!(evs.iter().map(|e| (e.bone.as_str(), e.attach)).collect::<Vec<_>>(), [(ENTITY_BONE, true), ("spine_01", true), (ENTITY_BONE, false)]);
        let (monsters, notes) = kind_clips(&tl);
        assert_eq!(monsters["statue_special0"].0.iter().map(|e| e.bone.as_str()).collect::<Vec<_>>(), ["spine_01", "root"]);
        assert!(notes.iter().any(|n| n.contains("depetrify") && n.contains("WITHHELD")), "{notes:?}");
        // Event clock: loop count 0 loops, 1 plays once and holds at the end.
        assert!((object_clip_t(0.5, 1.2, 0) - 0.5).abs() < 1e-6 && (object_clip_t(1.7, 1.2, 0) - 0.5).abs() < 1e-5);
        assert_eq!(object_clip_t(3.0, 1.2, 1), 1.2);
        assert_eq!(object_clip_t(0.4, 0.0, 0), 0.0);
        // The object store: renderer id with the object bit, entity and bone worlds, listed until the hold time.
        assert_eq!(object_unit(OBJECT_BIT), None);
        let key = 0x0000_0002_0000_0042u64;
        let id = object_unit(key).unwrap();
        set_wanted("object:test", vec![ENTITY_BONE.into(), "spine_01".into()]);
        let mut torso = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        torso[12..15].copy_from_slice(&[100.0, 4.0, 50.0]);
        let mut spine = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        spine[12..15].copy_from_slice(&[0.0, 2.0, 0.0]);
        post_object(key, "object:test", "statue_special0", 0.1, 1.233, true, &[spine], &|b| (b == "spine_01").then_some(0), &torso, 10.0);
        let sw = bone_world(id, "spine_01").expect("spine posted");
        assert_eq!([sw[12], sw[13], sw[14]], [100.0, 6.0, 50.0]);
        assert_eq!(bone_world(id, ENTITY_BONE).map(|w| [w[12], w[13], w[14]]), Some([100.0, 4.0, 50.0]));
        assert_eq!(unit_world(id), Some(torso));
        let listed = object_clips(10.0 + OBJECT_HOLD_S * 0.5);
        assert!(listed.iter().any(|u| u.id == id && u.clip == "statue_special0" && u.monstats == "object:test"));
        assert!(!object_clips(10.0 + OBJECT_HOLD_S * 2.0).iter().any(|u| u.id == id), "dropped after the hold time");
    }

    /// ancients-fx 1211: the installed Arreat Summit statue timelines give the awakening (special0) and defeat
    /// (operating) effects of each statue, packed once per program after the monster kinds. Needs the game files.
    #[test]
    #[ignore = "reads the installed game files (D2R_GAME_FILES)"]
    fn installed_statue_clip_plans() {
        if !object_clip_on() {
            return;
        }
        let plans = clip_plans(&read_game, true);
        let ok: Vec<&MissilePlan> = plans.iter().filter_map(|(_, p)| p.as_ref().ok()).collect();
        let g = &CLIPS.lock().unwrap().own;
        for (kind, stem, glow, glow_bone) in [
            ("object:curly", "curly", "ancientbarb2/vfx_ancientbarb2_glowon_.particles", "spine_01"),
            ("object:larry", "larry", "ancientbarb1/vfx_ancientbarb_glowon.particles", "spine_01"),
            ("object:moe", "moe", "ancientbarb3/vfx_ancientbarb3_glow_on.particles", "spine_01"),
        ] {
            let awake = &g[kind][&format!("{stem}_special0")].0;
            println!("{kind} special0: {awake:?}");
            assert!(awake.iter().any(|e| e.program.to_ascii_lowercase().ends_with("ancientbarb1/fx_ancientbarb_depetrify_anyaver.particles") && e.bone == crate::map_monfx_bones::ENTITY_BONE && e.attach), "{kind}: depetrify on the entity");
            assert!(awake.iter().any(|e| e.program.to_ascii_lowercase().ends_with(glow) && e.bone == glow_bone && e.attach && e.hard_kill), "{kind}: glow on {glow_bone}");
            let defeat = &g[kind][&format!("{stem}_operating")].0;
            assert!(defeat.iter().any(|e| e.program.to_ascii_lowercase().ends_with("vfx_ancientbarb_defeat_glows_statue.particles") && !e.attach), "{kind}: defeat glow");
            assert!(crate::map_monfx_bones::wants(kind));
            assert_eq!(crate::map_monfx_bones::object_kind(&format!("data/hd/objects/characters/{stem}.json")).as_deref(), Some(kind));
            for e in awake.iter().chain(defeat) {
                assert!(ok.iter().any(|p| p.program.eq_ignore_ascii_case(&e.program)), "{kind}: {} packed", e.program);
            }
        }
        let curly = &g["object:curly"]["curly_special0"].0;
        for (file, bone) in [("vfx_ancientbarb1_shieldglow_on.particles", "shield_attach"), ("vfx_ancientbarb1_flamesword_on.particles", "R_weapon_attach")] {
            assert!(curly.iter().any(|e| e.program.to_ascii_lowercase().ends_with(file) && e.bone == bone && (e.time - 0.0333).abs() < 1e-3), "curly {file}");
        }
        let mut programs: Vec<String> = ok.iter().map(|p| p.program.to_ascii_lowercase()).collect();
        programs.sort();
        let n = programs.len();
        programs.dedup();
        assert_eq!(programs.len(), n, "one plan per program");
    }

    /// The installed Fallen Shaman / Fallen timelines: the shaman attack2 cast flash on L_weapon_attach, the Fallen
    /// skill1 rise on spine_03_bind_jnt (fixed), the death sprays; one plan per program. Needs the game files.
    #[test]
    #[ignore]
    fn installed_monster_clip_plans() {
        let plans = clip_plans(&read_game, false);
        let ok: Vec<&MissilePlan> = plans.iter().filter_map(|(_, p)| p.as_ref().ok()).collect();
        assert_eq!(ok.len(), plans.len(), "{:?}", plans.iter().filter_map(|(_, p)| p.as_ref().err()).collect::<Vec<_>>());
        let g = &CLIPS.lock().unwrap().own;
        let cast = &g["fallenshaman1"]["attack2"].0;
        assert!(cast.iter().any(|e| e.program.ends_with("vfx_fallenshaman1_attack1_cast.particles") && e.bone == "L_weapon_attach" && e.attach && (e.time - 0.0333).abs() < 1e-3), "{cast:?}");
        let rise = &g["fallen1"]["skill1"].0;
        assert!(rise.iter().any(|e| e.program.ends_with("vfx_fallen_skill1.particles") && e.bone == "spine_03_bind_jnt" && !e.attach), "{rise:?}");
        assert!(g["fallen1"]["death"].0.len() >= 2);
        assert!(crate::map_monfx_bones::wants("fallenshaman1") && crate::map_monfx_bones::wants("fallen1"));
        // Blood Raven (monsters.json bloodraven -> bloodraven): one death SpawnVFX on spine_04_bind_jnt, attached.
        let br = &g["bloodraven"]["death"].0;
        assert!(br.iter().any(|e| e.program.ends_with("corruptrogue1/vfx_corrupt_rogue_death.particles") && e.bone == "spine_04_bind_jnt" && e.attach && (e.time - 0.1).abs() < 1e-3), "{br:?}");
        assert!(crate::map_monfx_bones::wants("bloodraven"));
        #[cfg(feature = "map-viewer")]
        {
            let wall = &g["bonewall"];
            assert!(!wall.contains_key("neutral"));
            for (clip, file, bone, time) in [
                ("skill1", "vfx_bonewall_skill1.particles", "root", 0.),
                ("gethit", "vfx_bonewall_gethit.particles", "l_wallMidC_AuxSHJnt", 0.03333334),
                ("death", "vfx_bonewall.particles", "root", 0.),
            ] {
                let [event] = wall[clip].0.as_slice() else { panic!("expected one installed {clip} event") };
                assert!(event.program.ends_with(file) && event.bone == bone);
                assert!((event.time - time).abs() <= 1e-6);
                assert!(ok.iter().any(|plan| plan.program == event.program));
            }
            assert!(crate::map_monfx_bones::wants("bonewall"));
        }
        let mut programs: Vec<&str> = ok.iter().map(|p| p.program.as_str()).collect();
        programs.sort();
        programs.dedup();
        assert_eq!(programs.len(), ok.len(), "one plan per program");
        assert!(ok.iter().all(|p| p.missile.starts_with("clip-") && p.skill >= CLIP_KEY_BASE));
    }

    /// liquid: only the clip key band omits the liquid renderers; the other monster bands and the skills keep the
    /// pack's own choice. The entry token follows the switch.
    #[test]
    fn clip_liquid_band() {
        if std::env::var_os(LIQUID_ENV).is_some() {
            return; // an explicit switch decides
        }
        assert!(omit_clip_liquid(CLIP_KEY_BASE) && omit_clip_liquid(CLIP_KEY_BASE + 0xfff));
        assert!(!omit_clip_liquid(CLIP_KEY_BASE - 1) && !omit_clip_liquid(CLIP_KEY_BASE + 0x1000));
        assert!(!omit_clip_liquid(super::super::enchant::ENCHANT_KEY_BASE) && !omit_clip_liquid(74) && !omit_clip_liquid(0x1161_0000));
        assert_eq!(clip_liquid_params(), " clip-liquid-omitted");
        assert!(clip_params().ends_with(" clip-liquid-omitted") || !clip_on());
    }

    /// liquid: every installed clip plan packs with `omit_liquid`; the Fallen and Fallen Shaman death sprays are
    /// the clip programs that carry Diablo_Liquid renderers. A skill plan keeps the pack's choice. Needs the game files.
    #[test]
    #[ignore]
    fn installed_clip_liquid_omitted() {
        if std::env::var_os(LIQUID_ENV).is_some() {
            return;
        }
        use super::super::super::cast::{missile_pack_options, missile_pack_spec};
        const LIQUID: &[u8] = b"Diablo_Liquid.pkma";
        let mut liquid = Vec::new();
        for (key, plan) in clip_plans(&read_game, false) {
            let p = plan.expect("installed clip plan");
            assert_eq!(p.skill, key);
            let spec = missile_pack_spec(&p);
            assert!(missile_pack_options(&spec, &p, Default::default()).omit_liquid, "{key:#x} {}", p.program);
            let bytes = read_game(&p.program).expect("installed clip program");
            if bytes.windows(LIQUID.len()).any(|w| w == LIQUID) {
                liquid.push(p.program.clone());
            }
        }
        println!("liquid clip programs with Diablo_Liquid renderers (omitted): {liquid:?}");
        assert!(liquid.iter().any(|p| p.ends_with("fallenshaman1/death/vfx_fallenshaman_bloodspray.particles")), "{liquid:?}");
        assert!(liquid.iter().any(|p| p.ends_with("fallen1/death/vfx_fallen_bloodspray.particles")), "{liquid:?}");
        let skill = super::super::super::cast::plan(&read_game, 47).expect("Fire Ball plan");
        let spec = missile_pack_spec(&skill);
        assert!(!missile_pack_options(&spec, &skill, Default::default()).omit_liquid, "a skill plan keeps the pack's choice");
    }

    /// The installed shafire1 / shamanexp columns (missiles.txt header subset, values as installed).
    fn shafire_row() -> MissileRow {
        let header = "Missile\t*ID\tpCltDoFunc\tpCltHitFunc\tpSrvDoFunc\tpSrvHitFunc\tVel\tMaxVel\tRange\tCollideType\tCollideKill\tLastCollide\tClientCol\tAlwaysExplode\tExplosion\tHitShift\tTravelSound\tHitSound\tExplosionMissile";
        let line = "shafire1\t22\t1\t\t1\t\t8\t8\t40\t3\t1\t1\t1\t\t\t8\tmonster_fireball\tsorceress_firebolt_impact_1\tshamanexp";
        MissileRow::find(&d2r_game::skills::Tsv::parse(format!("{header}\n{line}\n").as_bytes()), "shafire1").expect("shafire1")
    }

    /// shafire1: a character contact and a barrier (ClientCol 1) place shamanexp with the HitSound; the Range end
    /// (no AlwaysExplode) places nothing.
    #[test]
    fn shafire_impact_by_end_kind() {
        let row = shafire_row();
        let unit = hit_result(&row, EndKind::Unit);
        assert!(unit.removed && unit.client_dispatch);
        assert_eq!(unit.explosion.as_ref().map(|x| x.name.as_str()), Some("shamanexp"));
        assert_eq!(unit.hit_sound.as_deref(), Some("sorceress_firebolt_impact_1"));
        let wall = hit_result(&row, EndKind::Barrier);
        assert_eq!(wall.explosion.as_ref().map(|x| x.name.as_str()), Some("shamanexp"));
        let range = hit_result(&row, EndKind::RangeEnd);
        assert!(range.explosion.is_none() && range.hit_sound.is_none() && !range.client_dispatch);
    }

    /// The launch notes: taken once by serial, bounded.
    #[test]
    fn launch_notes_take_once() {
        let n = LaunchNote { plan_key: 7, height: 1.5, dir: [1.0, 0.0, 0.0] };
        note_launch(0xfeed_0001, n);
        assert_eq!(take_launch(0xfeed_0001), Some(n));
        assert_eq!(take_launch(0xfeed_0001), None);
        assert!(first_impact("monfx-test-row") && !first_impact("monfx-test-row"));
    }

    /// The shafire1 plan of the installed tables gets the shamanexp impact sub-plan (entity
    /// shaman_fireball_explode_final, local Y 4.5, Range 11 frames). Needs the extracted game files.
    #[test]
    #[ignore]
    fn shafire_plan_gets_the_shamanexp_impact() {
        let read = |p: &str| read_game(p);
        let missiles = super::super::super::cast::tsv_rows(&read(super::super::super::cast::MISSILES_TXT).unwrap());
        let map = super::super::super::cast::json_of(&read, super::super::super::cast::MISSILES_JSON).unwrap();
        let m = missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some("shafire1")).unwrap();
        let (subs, notes) = end_subs(&read, &map, &missiles, m, 0x1161_0016, "shafire1");
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(subs.len(), 1);
        let x = &subs[0].plan;
        assert_eq!((x.missile.as_str(), x.entity.as_str(), x.range_frames), ("shamanexp", "shaman_fireball_explode_final", 11.0));
        assert!(x.program.ends_with("vfx_shaman_fireball_explode_final.particles"), "{}", x.program);
        assert_eq!(x.offset[1], 4.5);
    }

    /// verify CASC clip VFX extraction for `BE1.monster-effect-rollout.maggotbaby-attack2` (`maggotbaby1`
    /// `attack2` at `t=0.22 s`), `bonefetish1` (`death` `vfx_bonefetish_death.particles`), `willowisp1` (`cast` /
    /// `skill1` / `death` / `gethit`), and `sandmaggot1` / `maggotegg1` via `EXTERNAL_CLIP_KINDS`.
    #[test]
    fn maggotbaby_bonefetish_willowisp_clip_fx() {
        let mut game = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let mut tl = |folder: &str| {
            let p = timelines_path(folder);
            let bytes = game.read_raw(&p).unwrap_or_else(|e| panic!("{p}: {}", e.0));
            let val: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{p}: {e}"));
            kind_clips(&val)
        };
        let (maggot, notes) = tl("maggotbaby1");
        let a2 = &maggot.get("attack2").expect("maggotbaby1 attack2 clip").0;
        assert!(
            a2.iter().any(|e| e.program.ends_with("vfx_maggotbaby1_attack2.particles") && (e.time - 0.22).abs() < 0.02),
            "expected maggotbaby1 attack2 SpawnVFX at t=0.22 s: {a2:?}; notes={notes:?}"
        );
        let (fetish, _) = tl("bonefetish1");
        let fdeath = &fetish.get("death").expect("bonefetish1 death clip").0;
        assert!(
            fdeath.iter().any(|e| e.program.ends_with("vfx_bonefetish_death.particles")),
            "expected bonefetish1 death SpawnVFX: {fdeath:?}"
        );
        let (wisp, _) = tl("willowisp1");
        for clip in ["cast", "skill1", "death", "gethit"] {
            assert!(
                wisp.get(clip).is_some_and(|(evs, _)| !evs.is_empty()),
                "expected willowisp1 {clip} SpawnVFX events"
            );
        }
        assert!(EXTERNAL_CLIP_KINDS.iter().any(|(k, _)| *k == "maggotbaby1"));
        assert!(EXTERNAL_CLIP_KINDS.iter().any(|(k, _)| *k == "bonefetish1"));
        assert!(EXTERNAL_CLIP_KINDS.iter().any(|(k, _)| *k == "willowisp1"));
    }

    /// The Siege Beast's SpawnVFX events as installed: death (attached, root / root, (0, 0, 8)) twice, attack2
    /// (detached, root / root, (-1.5, 0, 4)).
    fn siege_beast_timelines() -> Value {
        let ev = |t: f32, program: &str, attach: bool, o: [f32; 3]| serde_json::json!({"type": "SpawnVFX", "eventTimestamp": t, "duration": 0.0, "eventParams": [
            {"parameterName": "filename", "value": program}, {"parameterName": "attachToEntity", "value": attach},
            {"parameterName": "boneName", "value": "root"}, {"parameterName": "orientationBoneName", "value": "root"},
            {"parameterName": "translationOffset", "value": {"x": o[0], "y": o[1], "z": o[2]}},
            {"parameterName": "rotationOffset", "value": {"x": 0.0, "y": 0.0, "z": 0.0}}, {"parameterName": "hardKillOnTimeout", "value": false}]});
        let dir = "data/hd/vfx/particles/character/enemy/siegebeast1";
        serde_json::json!({"timelines": {
            "attack2": {"duration": 1.0, "animationEvents": [ev(0.4, &format!("{dir}/vfx_siegebeast_attack2.particles"), false, [-1.5, 0.0, 4.0])]},
            "death": {"duration": 2.0, "animationEvents": [ev(0.7, &format!("{dir}/vfx_siegebeast_dust.particles"), true, [0.0, 0.0, 8.0]),
                ev(0.733_333_5, &format!("{dir}/vfx_siegebeast_death_dirtspray.particles"), true, [0.0, 0.0, 8.0])]}}})
    }

    fn yaw(a: f32, s: f32, t: [f32; 3]) -> [f32; 16] {
        let (sn, cs) = a.sin_cos();
        [cs * s, 0.0, -sn * s, 0.0, 0.0, s, 0.0, 0.0, sn * s, 0.0, cs * s, 0.0, t[0], t[1], t[2], 1.0]
    }
    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|c| (a[c] - b[c]).abs() < 1e-4)
    }

    /// The translation offset is in the spawn frame, not world axes: at two facings the Siege Beast death dust and
    /// the attack2 effect land at the unit's model offset turned (and scaled) by the unit world, so the two facings
    /// differ; the attached death offset keeps turning with the socket after the spawn.
    #[test]
    fn siege_beast_offsets_turn_with_the_unit() {
        use crate::map_monfx_bones::{bone_world, put, set_wanted};
        let (clips, notes) = kind_clips(&siege_beast_timelines());
        assert!(notes.is_empty(), "{notes:?}");
        let death = &clips["death"].0;
        let attack2 = &clips["attack2"].0;
        assert_eq!(death.len(), 2);
        assert!(death.iter().all(|e| e.attach && e.offset == [0.0, 0.0, 8.0] && e.orient_bone == "root"));
        assert!(!attack2[0].attach && attack2[0].offset == [-1.5, 0.0, 4.0]);
        set_wanted("monfx-siege-kind", vec!["root".into()]);
        let unit = 0x1210_5001u64;
        // A root bone a little above the model origin, unrotated (the root / root pair cancels anyway).
        let root = yaw(0.0, 1.0, [0.0, 0.1, 0.0]);
        let mut seen = Vec::new();
        for (facing, scale) in [(0.0f32, 1.0f32), (2.0, 1.3)] {
            let uw = yaw(facing, scale, [40.0, 0.0, 25.0]);
            put(unit, "monfx-siege-kind", &|n| (n == "root").then_some(0), &[root], &uw);
            let bw = bone_world(unit, "root").unwrap();
            let turned = |o: [f32; 3]| -> [f32; 3] { std::array::from_fn(|c| o[0] * uw[c] + o[1] * uw[4 + c] + o[2] * uw[8 + c]) };
            let d = event_offset(unit, &death[0], &bw);
            assert!(close(d, turned([0.0, 0.0, 8.0])), "death facing {facing}: {d:?}");
            assert!(((d[0] * d[0] + d[2] * d[2]).sqrt() - 8.0 * scale).abs() < 1e-3);
            let a = event_offset(unit, &attack2[0], &bw);
            assert!(close(a, turned([-1.5, 0.0, 4.0])), "attack2 facing {facing}: {a:?}");
            seen.push((d, a));
        }
        assert!(!close(seen[0].0, seen[1].0) && !close(seen[0].1, seen[1].1), "world axes would not change with the facing");
        // Facing 0: the unit's model +z.
        assert!(close(seen[0].0, [0.0, 0.0, 8.0]) && close(seen[0].1, [-1.5, 0.0, 4.0]));

        // Attached: the dust spawned at facing 0 rides the socket when the unit turns a half turn.
        put(unit, "monfx-siege-kind", &|n| (n == "root").then_some(0), &[root], &yaw(0.0, 1.0, [40.0, 0.0, 25.0]));
        let bw = bone_world(unit, "root").unwrap();
        let at = [bw[12], bw[13], bw[14]];
        let start = event_offset(unit, &death[0], &bw);
        let follow = BoneFollow::new(unit, "root", at, [0.0, 0.0, 1.0]).with_local(event_local(unit, &death[0]), start);
        let owner = |f: &BoneFollow| -> [f32; 3] {
            let (s, _) = super::super::EffectMotion::path(f, 0.0);
            std::array::from_fn(|c| at[c] + s[c] + start[c])
        };
        assert!(close(owner(&follow), [40.0, 0.1, 33.0]));
        put(unit, "monfx-siege-kind", &|n| (n == "root").then_some(0), &[root], &yaw(std::f32::consts::PI, 1.0, [40.0, 0.0, 25.0]));
        assert!(close(owner(&follow), [40.0, 0.1, 17.0]), "{:?}", owner(&follow));
        crate::map_monfx_bones::retain(&|u| u != unit);
    }

    /// An orientation bone other than the event bone turns the offset by its model rotation relative to the event
    /// bone's (attached: the orientation bone's frame at the event bone's socket).
    #[test]
    fn orientation_bone_turns_the_offset() {
        use crate::map_monfx_bones::{bone_world, put, set_wanted};
        set_wanted("monfx-orient-kind", vec!["chest".into(), "root".into()]);
        let unit = 0x1210_5002u64;
        let chest = yaw(1.0, 1.0, [0.0, 3.0, 0.5]);
        let root = yaw(0.0, 1.0, [0.0; 3]);
        let uw = yaw(0.5, 1.0, [10.0, 0.0, 10.0]);
        put(unit, "monfx-orient-kind", &|n| match n { "chest" => Some(0), "root" => Some(1), _ => None }, &[chest, root], &uw);
        let bw = bone_world(unit, "chest").unwrap();
        let e = ClipEvent { program: "p.particles".into(), time: 0.0, duration: 0.0, bone: "chest".into(), target_bone: None, attach: true, hard_kill: false,
            offset: [0.75, 0.0, 1.0], orient_bone: "root".into(), rotation: [0.0; 3] };
        // root / chest: the offset in the root's (unit's) frame, not the chest's.
        let want: [f32; 3] = std::array::from_fn(|c| 0.75 * uw[c] + uw[8 + c]);
        assert!(close(event_offset(unit, &e, &bw), want));
        let plain = ClipEvent { orient_bone: String::new(), ..e.clone() };
        let chest_frame: [f32; 3] = std::array::from_fn(|c| 0.75 * bw[c] + bw[8 + c]);
        assert!(close(event_offset(unit, &plain, &bw), chest_frame));
        // An orientation bone without a pose leaves the event bone's frame.
        let missing = ClipEvent { orient_bone: "nope".into(), ..e };
        assert!(close(event_offset(unit, &missing, &bw), chest_frame));
        crate::map_monfx_bones::retain(&|u| u != unit);
    }

    use super::super::EffectMotion as _;

    fn ev(bone: &str, attach: bool, orient: &str, offset: [f32; 3], rotation: [f32; 3]) -> ClipEvent {
        ClipEvent { program: "p.particles".into(), time: 0.0, duration: 0.0, bone: bone.into(), target_bone: None, attach, hard_kill: false,
            offset, orient_bone: orient.into(), rotation }
    }
    fn same_rotation(a: [f32; 4], b: [f32; 4]) -> bool {
        (0..4).all(|i| (a[i] - b[i]).abs() < 1e-4) || (0..4).all(|i| (a[i] + b[i]).abs() < 1e-4)
    }
    fn owner(at: [f32; 3], offset: [f32; 3], m: &dyn super::super::EffectMotion) -> [f32; 3] {
        let (s, _) = m.path(0.0);
        std::array::from_fn(|c| at[c] + s[c] + offset[c])
    }

    /// A detached event starts at the unit origin, not at its bone: the Fallen death blood arc (neck bone, no
    /// offset) at the unit's position, the Siege Beast attack2 at the origin plus its turned offset; the effect heads
    /// with the unit world and stays when the unit moves. An attached event still starts at its bone.
    #[test]
    fn detached_events_start_at_the_unit_origin() {
        use crate::map_monfx_bones::{bone_world, put, set_wanted};
        use super::super::spawn_offset::matrix_heading;
        set_wanted("monfx-detached-kind", vec!["neck_bind_jnt".into(), "root".into()]);
        let unit = 0x1210_5003u64;
        let neck = yaw(0.3, 1.0, [0.2, 3.1, 0.4]);
        let root = yaw(0.0, 1.0, [0.0, 0.05, 0.0]);
        let index = |n: &str| match n { "neck_bind_jnt" => Some(0), "root" => Some(1), _ => None };
        let uw = yaw(1.0, 1.0, [40.0, 0.0, 25.0]);
        put(unit, "monfx-detached-kind", &index, &[neck, root], &uw);
        let bw = bone_world(unit, "neck_bind_jnt").unwrap();
        let facing = [1.0f32.sin(), 0.0, 1.0f32.cos()];
        let arc = ev("neck_bind_jnt", false, "", [0.0; 3], [0.0; 3]);
        let (at, offset, motion) = clip_placement(unit, &arc, &bw, facing);
        assert!(close(at, [40.0, 0.0, 25.0]) && offset == [0.0; 3], "{at:?} {offset:?}");
        assert!(!close(at, [bw[12], bw[13], bw[14]]), "not the bone");
        let q = motion.rotation_at(0.0).expect("detached heading");
        assert!(same_rotation(q, crate::map_particles::diablo::heading_quat(facing)), "{q:?}");
        // The unit walks on: the detached effect stays.
        put(unit, "monfx-detached-kind", &index, &[neck, root], &yaw(2.0, 1.0, [48.0, 0.0, 20.0]));
        assert!(close(owner(at, offset, motion.as_ref()), [40.0, 0.0, 25.0]));
        put(unit, "monfx-detached-kind", &index, &[neck, root], &uw);
        let bw_root = bone_world(unit, "root").unwrap();
        let attack2 = ev("root", false, "root", [-1.5, 0.0, 4.0], [0.0; 3]);
        let (at, offset, _) = clip_placement(unit, &attack2, &bw_root, facing);
        let turned: [f32; 3] = std::array::from_fn(|c| -1.5 * uw[c] + 4.0 * uw[8 + c]);
        assert!(close(at, [40.0, 0.0, 25.0]) && close(offset, turned), "{at:?} {offset:?}");
        // Attached: anchored at the bone.
        let spray = ev("neck_bind_jnt", true, "", [0.0; 3], [0.0; 3]);
        let (at, offset, motion) = clip_placement(unit, &spray, &bw, facing);
        assert!(close(at, [bw[12], bw[13], bw[14]]) && close(offset, [0.0; 3]));
        assert!(same_rotation(motion.rotation_at(0.0).unwrap(), matrix_heading(&bw)));
        crate::map_monfx_bones::retain(&|u| u != unit);
    }

    /// The effect heading is the spawn transform's rotation: an attached event heads with its bone socket, or with
    /// the orientation bone's frame when one is named; a rotation offset turns it further (the point stays); a
    /// detached event with a rotation offset turns from the unit world; the attached heading rides the socket.
    #[test]
    fn effect_heading_follows_the_spawn_transform() {
        use crate::map_monfx_bones::{bone_world, put, set_wanted};
        use super::super::spawn_offset::{matrix_heading, spawn_matrix};
        set_wanted("monfx-heading-kind", vec!["chest".into(), "root".into()]);
        let unit = 0x1210_5004u64;
        let id: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        let chest = d2r_animation::multiply(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.6, 0.8, 0.0, 0.0, -0.8, 0.6, 0.0, 0.0, 0.0, 0.0, 1.0], &yaw(0.9, 1.0, [0.0, 3.0, 0.5]));
        let root = yaw(0.0, 1.0, [0.0; 3]);
        let index = |n: &str| match n { "chest" => Some(0), "root" => Some(1), _ => None };
        let uw = yaw(-0.6, 1.0, [12.0, 0.0, -4.0]);
        put(unit, "monfx-heading-kind", &index, &[chest, root], &uw);
        let bw = bone_world(unit, "chest").unwrap();
        let dir = [1.0, 0.0, 0.0];
        let heading = |e: &ClipEvent, bw: &[f32; 16]| clip_placement(unit, e, bw, dir).2.rotation_at(0.0).unwrap();
        // Attached, no orientation bone: the chest socket's rotation, not the unit facing.
        let plain = ev("chest", true, "", [0.0; 3], [0.0; 3]);
        assert!(same_rotation(heading(&plain, &bw), matrix_heading(&bw)));
        assert!(!same_rotation(matrix_heading(&bw), matrix_heading(&uw)));
        // chest / root: the root's frame at the chest, i.e. the unit heading here.
        let oriented = ev("chest", true, "root", [0.0; 3], [0.0; 3]);
        assert!(same_rotation(heading(&oriented, &bw), matrix_heading(&uw)), "{:?}", heading(&oriented, &bw));
        // A rotation offset (180, 0, 0) on chest / chest: the socket turned half about its own x; the point stays.
        let flipped = ev("chest", true, "chest", [-1.0, -0.5, 0.0], [180.0, 0.0, 0.0]);
        let want = d2r_animation::multiply(&spawn_matrix(&id, None, [-1.0, -0.5, 0.0], [180.0, 0.0, 0.0]), &bw);
        assert!(same_rotation(heading(&flipped, &bw), matrix_heading(&want)));
        let (at, offset, _) = clip_placement(unit, &flipped, &bw, dir);
        let no_turn = ev("chest", true, "chest", [-1.0, -0.5, 0.0], [0.0; 3]);
        let (at0, offset0, _) = clip_placement(unit, &no_turn, &bw, dir);
        assert!(close(at, at0) && close(offset, offset0), "the rotation offset leaves the point");
        assert!(!same_rotation(heading(&flipped, &bw), heading(&no_turn, &bw)));
        // Detached with a rotation offset: from the unit world.
        let detached = ev("root", false, "", [0.0, 2.0, 0.0], [0.0, 45.0, 0.0]);
        let want = spawn_matrix(&uw, None, [0.0, 2.0, 0.0], [0.0, 45.0, 0.0]);
        assert!(same_rotation(heading(&detached, &bone_world(unit, "root").unwrap()), matrix_heading(&want)));
        // The attached heading rides the socket: the unit turns, the effect's heading turns with the chest.
        let (_, _, motion) = clip_placement(unit, &oriented, &bw, dir);
        let uw2 = yaw(1.4, 1.0, [12.0, 0.0, -4.0]);
        put(unit, "monfx-heading-kind", &index, &[chest, root], &uw2);
        assert!(same_rotation(motion.rotation_at(0.1).unwrap(), matrix_heading(&uw2)), "{:?}", motion.rotation_at(0.1));
        crate::map_monfx_bones::retain(&|u| u != unit);
    }

    /// Installed game: the detached SpawnVFX events of fallen1 (death, skill1), nihlathakboss, quillrat1, scarab1
    /// (death), barricadetower and siegebeast1 (attack2) are played as detached clip effects and start at the unit
    /// origin (prints SKIP without a game).
    #[test]
    fn installed_detached_events_start_at_the_unit_origin() {
        use crate::map_monfx_bones::{bone_world, put, set_wanted};
        let mut game = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let want: &[(&str, &str, &str)] = &[
            ("fallen1", "death", "vfx_fallen_bloodarc.particles"), ("fallen1", "skill1", "vfx_fallen_skill1.particles"),
            ("nihlathakboss", "death", "vfx_nihlathakboss_death_eruption_crack.particles"),
            ("quillrat1", "death", ""), ("scarab1", "death", ""), ("barricadetower", "death", "barricadetower_death.particles"),
            ("siegebeast1", "attack2", "vfx_siegebeast_attack2.particles"),
        ];
        let unit = 0x1210_5005u64;
        let uw = yaw(0.8, 1.0, [30.0, 0.0, 30.0]);
        let mut seen = Vec::new();
        for (kind, clip, program) in want {
            let path = timelines_path(kind);
            let tl: Value = serde_json::from_slice(&game.read_raw(&path).unwrap_or_else(|e| panic!("{path}: {}", e.0))).unwrap();
            let (clips, _) = kind_clips(&tl);
            let evs = &clips.get(*clip).unwrap_or_else(|| panic!("{kind} {clip}: no played events")).0;
            let detached: Vec<_> = evs.iter().filter(|e| !e.attach && (program.is_empty() || e.program.to_ascii_lowercase().ends_with(program))).collect();
            assert!(!detached.is_empty(), "{kind} {clip}: no detached event {program}: {evs:?}");
            for e in detached {
                let k = format!("monfx-installed-{kind}1210");
                set_wanted(&k, vec![e.bone.clone()]);
                let bone = yaw(0.0, 1.0, [0.3, 2.5, -0.2]);
                put(unit, &k, &|n| (n == e.bone).then_some(0), &[bone], &uw);
                let bw = bone_world(unit, &e.bone).unwrap();
                let (at, offset, _) = clip_placement(unit, e, &bw, [1.0, 0.0, 0.0]);
                assert!(close(at, [30.0, 0.0, 30.0]), "{kind} {clip} {}: {at:?}", e.program);
                let turned: [f32; 3] = std::array::from_fn(|c| e.offset[0] * uw[c] + e.offset[1] * uw[4 + c] + e.offset[2] * uw[8 + c]);
                assert!(close(offset, turned), "{kind} {clip} {}: {offset:?}", e.program);
                seen.push(format!("{kind} {clip} {} bone {} offset {:?}", e.program, e.bone, e.offset));
            }
        }
        crate::map_monfx_bones::retain(&|u| u != unit);
        println!("detached at the unit origin: {seen:#?}");
    }

    /// Installed game: the Siege Beast events carry the fields of the fixture above (prints SKIP without a game).
    #[test]
    fn installed_siege_beast_offsets() {
        let mut game = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let path = timelines_path("siegebeast1");
        let tl: Value = serde_json::from_slice(&game.read_raw(&path).unwrap_or_else(|e| panic!("{path}: {}", e.0))).unwrap();
        let (clips, _) = kind_clips(&tl);
        let (fixture, _) = kind_clips(&siege_beast_timelines());
        for clip in ["death", "attack2"] {
            let strip = |v: &Vec<ClipEvent>| v.iter().map(|e| (e.program.clone(), e.attach, e.bone.clone(), e.orient_bone.clone(), e.offset)).collect::<Vec<_>>();
            assert_eq!(strip(&clips[clip].0), strip(&fixture[clip].0), "{clip}");
        }
    }


    /// External units given per frame: (supplier key, unit, the store's state clip).
    type Frame = Vec<(u64, crate::map_external_units::ExternalUnit, Option<&'static str>)>;

    /// Runs `frames` frames of the external units `at(frame)` through [`frame_units`] and the crossing rule as
    /// `clip_fx_frame` does (a unit without a clip of the kind leaves its last clip behind); the fired events by
    /// (renderer id, clip, program).
    fn run_external(kinds: &BTreeMap<String, KindClips>, frames: usize, at: &dyn Fn(usize) -> Frame) -> BTreeMap<(u64, String, String), u32> {
        use crate::map_external_units::{external_id, with_external_units};
        let mut prev: BTreeMap<u64, Seen> = BTreeMap::new();
        let mut fired = BTreeMap::new();
        let mut keys = std::collections::BTreeSet::new();
        for f in 0..frames {
            let now = at(f);
            with_external_units(|s| {
                for (k, u, c) in &now {
                    s.set(*k, u.clone());
                    s.set_clip(*k, *c);
                    keys.insert(*k);
                }
            });
            let mine: std::collections::BTreeSet<u64> = now.iter().filter_map(|(k, ..)| external_id(*k)).collect();
            let (units, _) = frame_units(kinds);
            let units: Vec<_> = units.into_iter().filter(|(c, _)| mine.contains(&c.id)).collect();
            prev.retain(|u, _| units.iter().any(|(c, _)| c.id == *u));
            for (uc, _) in &units {
                let p = prev.insert(uc.id, (uc.clip.clone(), uc.t));
                for e in &kinds[&uc.monstats][&uc.clip].0 {
                    if crossed(p.as_ref(), &uc.clip, uc.t, e.time) {
                        *fired.entry((uc.id, uc.clip.clone(), e.program.clone())).or_default() += 1;
                    }
                }
            }
        }
        with_external_units(|s| keys.iter().for_each(|k| {
            s.remove(*k);
        }));
        fired
    }

    fn ext_unit(monstats: &str, mode: crate::map_units::UnitMode, clip_t: f32) -> crate::map_external_units::ExternalUnit {
        crate::map_external_units::ExternalUnit { monstats: monstats.into(), pos: [3., 0., 4.], facing: Some(0.25), mode, clip_t, life: 1., rh: None, sh: None, ghostly_mode: None, parts: None, color_shift: None }
    }

    /// A server unit crosses the events of the clip it draws: the sq state clip of its SQ / SC mode (the store's
    /// skill-bound clip), else the mode's own clip. A new cast restarts the state clip and fires its events again.
    #[test]
    fn server_units_fire_the_events_of_their_state_clip() {
        use crate::map_external_units::external_id;
        use crate::map_units::UnitMode as M;
        let ev = |program: &str, time: f32| ClipEvent { program: program.into(), time, duration: 0.0, bone: "root".into(), target_bone: None, attach: true, hard_kill: false, offset: [0.0; 3], orient_bone: String::new(), rotation: [0.0; 3] };
        let mut kinds = BTreeMap::new();
        kinds.insert("sq-shaman".to_string(), KindClips::from([
            ("attack2".to_string(), (vec![ev("a2flash", 0.033), ev("a2ring", 0.4)], 0.7)),
            ("cast".to_string(), (vec![ev("castfx", 0.1)], 0.6)),
        ]));
        kinds.insert("sq-maggot".to_string(), KindClips::from([("skill2".to_string(), (vec![ev("s2dust", 0.2)], 0.9))]));
        let keys = [0x1211_0001u64, 0x1211_0002, 0x1211_0003, 0x1211_0004, 0x1211_0005];
        let fired = run_external(&kinds, 100, &|f| {
            let t = |from: usize| f.saturating_sub(from) as f32 / 60.0;
            let mut v: Frame = Vec::new();
            // SQ Resurrect: NU, then the attack2 state; a second cast at frame 60 restarts it.
            v.push(match f {
                0..10 => (keys[0], ext_unit("sq-shaman", M::Neutral, t(0)), None),
                10..60 => (keys[0], ext_unit("sq-shaman", M::HirelingJab, t(10)), Some("attack2")),
                _ => (keys[0], ext_unit("sq-shaman", M::HirelingJab, t(60)), Some("attack2")),
            });
            // SQ without a state clip (D2R_MONSTER_SQ=0): the mode's own `sequence` clip, which has no events.
            v.push((keys[1], ext_unit("sq-shaman", M::HirelingJab, t(0)), None));
            // SQ MagottDown: the skill2 state.
            v.push((keys[2], ext_unit("sq-maggot", M::HirelingJab, t(0)), Some("skill2")));
            // SC without a skill state: the mode-7 clip.
            v.push((keys[3], ext_unit("sq-shaman", M::Cast, t(0)), None));
            // SC with a skill state: that clip, not `cast`.
            v.push((keys[4], ext_unit("sq-shaman", M::Cast, t(0)), Some("attack2")));
            v
        });
        let id = |i: usize| external_id(keys[i]).unwrap();
        let want: BTreeMap<(u64, String, String), u32> = [
            ((id(0), "attack2", "a2flash"), 2), ((id(0), "attack2", "a2ring"), 2),
            ((id(2), "skill2", "s2dust"), 1),
            ((id(3), "cast", "castfx"), 1),
            ((id(4), "attack2", "a2flash"), 1), ((id(4), "attack2", "a2ring"), 1),
        ].into_iter().map(|((u, c, p), n)| ((u, c.to_string(), p.to_string()), n)).collect();
        assert_eq!(fired, want);
    }

    /// Installed game (prints SKIP without one): every clip kind's SQ states (modeId 14, skill, step 0 of its installed
    /// state machine) against monstats (the skills whose `SkNmode` names a monseq sequence, so the 1.14d server sends
    /// them in SQ) and the kind's timelines. Every state clip with SpawnVFX events of a skill the server sends in SQ fires
    /// each of its events once when a server unit plays it, and the Fallen Shaman's Resurrect is one of them.
    #[test]
    fn installed_sq_state_clips_fire_their_events() {
        use crate::map_units::UnitMode as M;
        let mut game = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let mut read = |rel: &str| game.read_raw(rel).map_err(|e| format!("{rel}: {}", e.0));
        let tsv = |b: Vec<u8>| -> Vec<BTreeMap<String, String>> {
            let text = String::from_utf8_lossy(&b).into_owned();
            let mut lines = text.lines();
            let head: Vec<String> = lines.next().unwrap_or_default().split('\t').map(str::to_string).collect();
            lines.map(|l| head.iter().cloned().zip(l.split('\t').map(str::to_string)).collect()).collect()
        };
        let monstats = tsv(read("data/global/excel/monstats.txt").unwrap());
        let skills = tsv(read("data/global/excel/skills.txt").unwrap());
        let skill_id = |name: &str| skills.iter().find(|r| r.get("skill").is_some_and(|s| s == name)).and_then(|r| r.get("*Id")?.parse::<u16>().ok());
        const MODES: [&str; 16] = ["DT", "NU", "WL", "GH", "A1", "A2", "BL", "SC", "S1", "S2", "S3", "S4", "DD", "KB", "SQ", "RN"];
        fn state_machine_path(v: &Value) -> Option<String> {
            match v {
                Value::Object(o) => o.get("state_machine_filename").and_then(Value::as_str).map(str::to_string).or_else(|| o.values().find_map(state_machine_path)),
                Value::Array(a) => a.iter().find_map(state_machine_path),
                _ => None,
            }
        }
        let mut kinds_all: Vec<(&str, &str)> = CLIP_KINDS.iter().chain(EXTERNAL_CLIP_KINDS).copied().collect();
        kinds_all.dedup();
        // (kind, skill, skill name, monseq sequence, state clip, events)
        let mut rows: Vec<(String, u16, String, String, String, usize)> = Vec::new();
        let mut notes = Vec::new();
        let mut kinds = BTreeMap::new();
        for (kind, hd) in kinds_all {
            let Ok(tl) = read(&timelines_path(hd)).and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string())) else {
                notes.push(format!("{kind}: no timelines"));
                continue;
            };
            let (clips, _) = kind_clips(&tl);
            let Some(sm) = read(&crate::map_cows::entity_path(hd)).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|e| state_machine_path(&e)) else {
                notes.push(format!("{kind}: no state machine"));
                continue;
            };
            let state: Value = serde_json::from_slice(&read(&sm).unwrap()).unwrap();
            let Some(row) = monstats.iter().find(|r| r.get("Id").is_some_and(|i| i == kind)) else {
                notes.push(format!("{kind}: no monstats row"));
                continue;
            };
            let sq_skills: Vec<(u16, String, String)> = (1..=8)
                .filter_map(|n| {
                    let name = row.get(&format!("Skill{n}")).filter(|s| !s.is_empty())?;
                    let seq = row.get(&format!("Sk{n}mode")).filter(|m| !m.is_empty() && !MODES.contains(&m.as_str()))?;
                    Some((skill_id(name)?, name.clone(), seq.clone()))
                })
                .collect();
            for (skill, name, seq) in sq_skills {
                let st = state["states"].as_array().into_iter().flatten().find(|r| r["modeId"] == 14 && r["skillIndex"] == skill && r["stepIndex"] == 0);
                let Some(st) = st else {
                    rows.push((kind.into(), skill, name, seq, "(no SQ state: a miss)".into(), 0));
                    continue;
                };
                let binds = &st["animationBindings"];
                let bind = binds["hth"].as_array().and_then(|a| a.first()).or_else(|| binds.as_object()?.values().find_map(|v| v.as_array()?.first())).and_then(Value::as_str).unwrap_or_default();
                let file = state["animations"].as_array().into_iter().flatten().find(|a| a["name"] == bind).and_then(|a| a["filename"].as_str()).unwrap_or_default();
                let key = file.rsplit('/').next().and_then(|n| n.strip_suffix(".animation")).unwrap_or(bind);
                let evs = clips.get(key).map_or(0, |c| c.0.len());
                rows.push((kind.into(), skill, name, seq, key.into(), evs));
            }
            kinds.insert(kind.to_string(), clips);
        }
        println!("SQ skills of the clip kinds (kind, skill, name, monseq, state clip, SpawnVFX events):");
        for r in &rows {
            println!("  {r:?}");
        }
        println!("notes: {notes:?}");
        assert!(rows.iter().any(|r| r.0 == "fallenshaman1" && r.1 == 181 && r.4 == "attack2" && r.5 > 0), "{rows:?}");
        let cases: Vec<_> = rows.iter().filter(|r| r.5 > 0).collect();
        let mut fixed = 0;
        for (i, (kind, skill, _, _, clip, _)) in cases.iter().enumerate() {
            let key = 0x1211_1000 + i as u64;
            let clip: &'static str = crate::sq_state::intern(clip);
            let dur = kinds[kind][clip].1;
            let frames = (dur * 60.0).ceil() as usize + 6;
            let fired = run_external(&kinds, frames, &|f| vec![(key, ext_unit(kind, M::HirelingJab, f as f32 / 60.0), Some(clip))]);
            let id = crate::map_external_units::external_id(key).unwrap();
            let max_t = frames.saturating_sub(1) as f32 / 60.0;
            let mut expected: BTreeMap<String, u32> = BTreeMap::new();
            for e in kinds[kind][clip].0.iter().filter(|e| e.time <= max_t) {
                *expected.entry(e.program.clone()).or_default() += 1;
            }
            for e in kinds[kind][clip].0.iter().filter(|e| e.time < dur - 1e-4) {
                let want = expected[&e.program];
                assert_eq!(fired.get(&(id, clip.to_string(), e.program.clone())), Some(&want), "{kind} {skill} {clip} {} at {}: {fired:?}", e.program, e.time);
            }
            if clip != M::HirelingJab.clip() {
                fixed += 1;
            }
            println!("  fired {kind} {skill} {clip}: {:?}", fired.iter().map(|((_, _, p), n)| (p.as_str(), *n)).collect::<Vec<_>>());
        }
        println!("{} SQ state clips with events fire them; {fixed} of them are not the mode's own `sequence` clip", cases.len());
    }

    #[test]
    fn monster_death_and_cast_world_routing_rules() {
        use std::sync::{Arc, atomic::AtomicBool};
        // Arachnid and Vampire are registered for external world clip effects alongside Maggot Baby and Fallen.
        assert!(EXTERNAL_CLIP_KINDS.iter().any(|&(k, h)| k == "arach1" && h == "arach1"));
        assert!(EXTERNAL_CLIP_KINDS.iter().any(|&(k, h)| k == "vampire1" && h == "vampire1"));
        assert!(EXTERNAL_CLIP_KINDS.iter().any(|&(k, h)| k == "maggotbaby1" && h == "maggotbaby1"));
        assert!(CLIP_KINDS.iter().any(|&(k, h)| k == "fallen1" && h == "fallen1"));

        // Program-level routing predicates.
        assert!(fastlit_clip_program(ARACH_SLIME_SPURT));
        assert!(fastlit_clip_program(MAGGOTBABY_ATTACK2));
        assert!(!fastlit_clip_program(VAMPIRE_CAST));
        assert!(decal_clip_program(ARACH_SLIME_POOL));
        assert!(decal_clip_program(FALLEN_BLOODARC));
        assert!(decal_clip_program(FALLEN_BLOODSPRAY));
        assert!(decal_clip_program(MAGGOTBABY_ATTACK2));
        assert!(decal_clip_program(DURIEL_DEATH));
        assert!(!decal_clip_program(VAMPIRE_CAST));
        assert!(ground_contact_clip_program(FALLEN_BLOODSPRAY));
        assert!(ground_contact_clip_program(MAGGOTBABY_ATTACK2));
        assert!(ground_contact_clip_program(DURIEL_DEATH));
        assert!(ground_contact_clip_program(DURIEL_DEATH_GUSH));
        assert!(!ground_contact_clip_program(VAMPIRE_CAST));
        assert!(!no_scene_hit_clip_program(FALLEN_BLOODSPRAY));
        assert!(no_scene_hit_clip_program(FALLEN_BLOODARC));
        assert!(no_scene_hit_clip_program(ARACH_SLIME_POOL));
        assert!(!no_scene_hit_clip_program(MAGGOTBABY_ATTACK2));
        assert!(!no_scene_hit_clip_program(VAMPIRE_CAST));
        assert!(clip_light_enabled(VAMPIRE_CAST));
        assert!(!clip_light_enabled(ARACH_SLIME_SPURT));
        assert_eq!(clip_host_ints("death", ARACH_SLIME_POOL), vec![("__a_MonsterState".into(), 0.0, 0)]);
        assert_eq!(clip_host_ints("death", DURIEL_DEATH), vec![("__a_MonsterState".into(), 0.0, 0)]);
        assert!(clip_host_ints("neutral", ARACH_SLIME_POOL).is_empty());
        assert!(clip_host_ints("death", FALLEN_BLOODARC).is_empty());

        // Detached empty-bone events fall back to the drawn unit world even when the skeleton lacks a `root` bone.
        let unit = 0x5050_0001u64;
        let uw = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 14.0, 0.5, -8.0, 1.0];
        crate::map_monfx_bones::set_wanted("monfx-detached-unit-test", vec!["root".into()]);
        crate::map_monfx_bones::put(unit, "monfx-detached-unit-test", &|_| None, &[], &uw);
        // BoneFollow reports the unit's world floor elevation (0.5) even when anchored at an elevated bone.
        let elevated_follow = BoneFollow::new(unit, "head", [14.0, 2.2, -8.0], [1.0, 0.0, 0.0]);
        assert_eq!(crate::map_particles::castapi::EffectMotion::ground_y(&elevated_follow), Some(0.5));
        let pool_ev = ClipEvent {
            program: ARACH_SLIME_POOL.into(),
            time: 0.633_333_45,
            duration: 0.0,
            bone: "root".into(),
            target_bone: None,
            attach: false,
            hard_kill: false,
            offset: [0.0; 3],
            orient_bone: String::new(),
            rotation: [0.0; 3],
        };
        assert_eq!(event_pose_world(unit, &pool_ev), Some(uw));
        let (at, offset, _) = clip_placement(unit, &pool_ev, &uw, [1.0, 0.0, 0.0]);
        assert_eq!((at, offset), ([14.0, 0.5, -8.0], [0.0; 3]));
        crate::map_monfx_bones::retain(&|u| u != unit);

        // Attached non-death cast effects (e.g. Vampire wrist fire) soft-stop on cast restart and clip exit.
        let mut active = BTreeMap::new();
        let stop1 = Arc::new(AtomicBool::new(false));
        let follow1 = BoneFollow::new(unit, "L_Wrist", [0.0; 3], [1.0, 0.0, 0.0]).with_stop(stop1.clone());
        replace_active_attach(&mut active, (unit, "cast".into(), 0), stop1);
        assert_eq!(crate::map_particles::castapi::EffectMotion::range_end(&follow1), None);

        // Restarting the same cast clip soft-stops the first wrist emitter so two do not overlap.
        let stop2 = Arc::new(AtomicBool::new(false));
        let follow2 = BoneFollow::new(unit, "L_Wrist", [0.0; 3], [1.0, 0.0, 0.0]).with_stop(stop2.clone());
        replace_active_attach(&mut active, (unit, "cast".into(), 0), stop2);
        assert_eq!(crate::map_particles::castapi::EffectMotion::range_end(&follow1), Some(0.0));
        assert_eq!(crate::map_particles::castapi::EffectMotion::range_end(&follow2), None);

        // Leaving the cast clip (interrupted by neutral/gethit/walk) soft-stops the active wrist emitter.
        let drawn: BTreeMap<u64, String> = [(unit, "neutral".into())].into();
        retire_inactive_attach(&mut active, &drawn);
        assert_eq!(crate::map_particles::castapi::EffectMotion::range_end(&follow2), Some(0.0));
        assert!(active.is_empty());
    }

    #[test]
    fn act4_and_act5_clip_program_routing_and_host_ints() {
        assert!(decal_clip_program(OVERSEER_DEATH_BLOOD));
        assert!(decal_clip_program(OVERSEER_DEATH_BLOOD_2));
        assert!(decal_clip_program(BAAL_DEATH_FLUIDS));
        assert!(no_scene_hit_clip_program(OVERSEER_DEATH_BLOOD));
        assert!(no_scene_hit_clip_program(OVERSEER_DEATH_BLOOD_2));
        assert!(!no_scene_hit_clip_program(BAAL_DEATH_FLUIDS));
        assert!(ground_contact_clip_program(OVERSEER_DEATH_BURST));
        assert!(ground_contact_clip_program(BAAL_DEATH_FLUIDS));
        assert!(ground_contact_clip_program(BAAL_MOUTH_FLUIDS));
        assert!(ground_contact_clip_program(BAAL_DEATH_GUTS));
        assert!(ground_contact_clip_program(IZUAL_DEATH_FX));
        assert!(clip_light_enabled(DIABLO_DEATH_FX));
        assert!(clip_light_enabled(DIABLO_DEATH_HORN_FX));
        assert!(clip_light_enabled(IZUAL_DEATH_FX));
        assert!(clip_light_enabled(BAAL_THRONE_SKILL3));
        assert_eq!(clip_host_ints("death", OVERSEER_DEATH_BLOOD_2), vec![("__a_MonsterState".into(), 0.0, 0)]);
        assert_eq!(clip_host_ints("death", BAAL_DEATH_FLUIDS), vec![("__a_MonsterState".into(), 0.0, 0)]);
        assert_eq!(clip_host_ints("death", BAAL_MOUTH_FLUIDS), vec![("__a_MonsterState".into(), 0.0, 0)]);
        assert!(clip_host_ints("neutral", BAAL_DEATH_FLUIDS).is_empty());
    }

    #[test]
    #[ignore = "requires installed D2R game files"]
    fn installed_diablo_spawn_object_effects_resolve_spirit_and_hands() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read(rel).map_err(|e| format!("{rel}: {}", e.0));
        let tl = crate::map_particles::cast::json_of(&read, &timelines_path("diablo")).expect("diablo timelines");
        let entity = crate::map_particles::cast::json_of(&read, "data/hd/character/enemy/diablo.json").expect("diablo.json");
        let (_clips, objfx, _notes) = kind_clips_with_objfx(&tl, false, Some(&entity));
        let (death_evs, _) = objfx.get("death").expect("diablo death SpawnObjectEffect");
        assert!(
            death_evs.iter().any(|e| {
                e.part == "special4"
                    && e.model.eq_ignore_ascii_case("data/hd/character/enemy/diablo/spirit.model")
                    && e.program.to_ascii_lowercase().contains("vfx_diablo_death_spirit_objfx.particles")
            }),
            "expected Diablo death spirit SpawnObjectEffect on special4: {death_evs:?}"
        );
        assert!(objfx.contains_key("skill2"), "expected Diablo skill2 SpawnObjectEffect");
        assert!(objfx.contains_key("skill3"), "expected Diablo skill3 SpawnObjectEffect");
    }

    #[test]
    fn generic_monster_spawn_object_effect_loads_entity_doc() {
        let tl = serde_json::json!({
            "timelines": {
                "cast": {
                    "duration": 1.0,
                    "animationEvents": [
                        {
                            "type": "SpawnVFX",
                            "eventTimestamp": 0.1,
                            "duration": 0.0,
                            "eventParams": [
                                {"parameterName": "filename", "value": "data/hd/vfx/particles/character/enemy/skeleton_caster/cast_hand.particles"},
                                {"parameterName": "attachToEntity", "value": true},
                                {"parameterName": "boneName", "value": "L_hand"}
                            ]
                        },
                        {
                            "type": "SpawnObjectEffect",
                            "eventTimestamp": 0.25,
                            "duration": 0.5,
                            "eventParams": [
                                {"parameterName": "filename", "value": "data/hd/vfx/particles/character/enemy/skeleton_caster/cast_shell.particles"},
                                {"parameterName": "unitPart", "value": "special1"},
                                {"parameterName": "hardKillOnTimeout", "value": true}
                            ]
                        }
                    ]
                }
            }
        });
        let entity = serde_json::json!({
            "entities": [
                {
                    "components": [
                        {"type": "UnitPartComponent", "part": "special1", "variant": "lit"},
                        {"type": "ModelDefinitionComponent", "filename": "data/hd/character/enemy/skeleton_caster/shell.model"}
                    ]
                }
            ]
        });
        let entity_bytes = serde_json::to_vec(&entity).unwrap();
        let reads = std::cell::RefCell::new(Vec::<String>::new());
        let read = |rel: &str| {
            reads.borrow_mut().push(rel.to_string());
            if rel == "data/hd/character/enemy/skeleton_caster.json" {
                Ok(entity_bytes.clone())
            } else {
                Err(format!("unexpected path: {rel}"))
            }
        };
        let (clips, objfx_clips, notes) = load_monster_clips(&read, "skeleton_caster", &tl);
        assert_eq!(*reads.borrow(), vec!["data/hd/character/enemy/skeleton_caster.json"]);
        assert!(notes.is_empty(), "{notes:?}");
        let (vfx_evs, vfx_dur) = clips.get("cast").expect("cast SpawnVFX");
        assert_eq!((*vfx_dur, vfx_evs.len()), (1.0, 1));
        assert_eq!(vfx_evs[0].bone, "L_hand");
        let (obj_evs, obj_dur) = objfx_clips.get("cast").expect("cast SpawnObjectEffect");
        assert_eq!((*obj_dur, obj_evs.len()), (1.0, 1));
        assert_eq!(obj_evs[0].program, "data/hd/vfx/particles/character/enemy/skeleton_caster/cast_shell.particles");
        assert_eq!(obj_evs[0].part, "special1");
        assert_eq!(obj_evs[0].model, "data/hd/character/enemy/skeleton_caster/shell.model");
        assert_eq!((obj_evs[0].time, obj_evs[0].duration, obj_evs[0].hard_kill), (0.25, 0.5, true));
    }

    #[test]
    fn spawn_object_effect_missing_entity_degrades_and_skips_unneeded_reads() {
        let tl_with_objfx = serde_json::json!({
            "timelines": {
                "cast": {
                    "duration": 1.0,
                    "animationEvents": [
                        {
                            "type": "SpawnVFX",
                            "eventTimestamp": 0.1,
                            "duration": 0.0,
                            "eventParams": [
                                {"parameterName": "filename", "value": "data/hd/vfx/particles/character/enemy/skeleton_caster/cast_hand.particles"},
                                {"parameterName": "attachToEntity", "value": true},
                                {"parameterName": "boneName", "value": "L_hand"}
                            ]
                        },
                        {
                            "type": "SpawnObjectEffect",
                            "eventTimestamp": 0.25,
                            "duration": 0.5,
                            "eventParams": [
                                {"parameterName": "filename", "value": "data/hd/vfx/particles/character/enemy/skeleton_caster/cast_shell.particles"},
                                {"parameterName": "unitPart", "value": "special1"}
                            ]
                        }
                    ]
                }
            }
        });
        let missing_reads = std::cell::RefCell::new(Vec::<String>::new());
        let read_missing = |rel: &str| {
            missing_reads.borrow_mut().push(rel.to_string());
            Err(format!("missing: {rel}"))
        };
        let (clips, objfx_clips, notes) = load_monster_clips(&read_missing, "skeleton_caster", &tl_with_objfx);
        assert_eq!(*missing_reads.borrow(), vec!["data/hd/character/enemy/skeleton_caster.json"]);
        assert!(objfx_clips.is_empty(), "{objfx_clips:?}");
        assert_eq!(clips["cast"].0.len(), 1);
        assert_eq!(clips["cast"].0[0].bone, "L_hand");
        assert!(notes.iter().any(|n| n.contains("SpawnObjectEffect") && n.contains("WITHHELD")), "{notes:?}");

        let tl_no_objfx = serde_json::json!({
            "timelines": {
                "death": {
                    "duration": 0.8,
                    "animationEvents": [
                        {
                            "type": "SpawnVFX",
                            "eventTimestamp": 0.2,
                            "duration": 0.0,
                            "eventParams": [
                                {"parameterName": "filename", "value": "data/hd/vfx/particles/character/enemy/zombie_walker/death.particles"},
                                {"parameterName": "attachToEntity", "value": false},
                                {"parameterName": "boneName", "value": "root"}
                            ]
                        }
                    ]
                }
            }
        });
        let no_objfx_reads = std::cell::RefCell::new(Vec::<String>::new());
        let read_unused = |rel: &str| {
            no_objfx_reads.borrow_mut().push(rel.to_string());
            Err(format!("should not read: {rel}"))
        };
        let (clips, objfx_clips, notes) = load_monster_clips(&read_unused, "zombie_walker", &tl_no_objfx);
        assert!(no_objfx_reads.borrow().is_empty(), "should skip entity read without SpawnObjectEffect: {:?}", no_objfx_reads.borrow());
        assert!(objfx_clips.is_empty());
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(clips["death"].0.len(), 1);
        assert_eq!(clips["death"].0[0].program, "data/hd/vfx/particles/character/enemy/zombie_walker/death.particles");
    }
}
