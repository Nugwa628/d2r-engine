//! Client-side ambient map critters across Acts I-V, driven from the installed tables
//! (`levels.txt` `cmon1..4` / `cpct1..4` / `camt1..4`, `monstats.txt`, `monstats2.txt`, `monsounds.txt`,
//! `monsters.json`, the HD `combined.timelines`) and rendered with the HD models through `Cows` +
//! `ExternalUnits`.
//!
//! The server never creates critters. The client rolls each `cmon` slot per 8x8-tile room against its
//! `cpct` percentage and spawns `MinGrp + rand(MaxGrp - MinGrp)` of them (times `camt` when set) at random
//! spots in the room. Every critter then runs a per-class AI on the 25 Hz game frame. An AI timer counts
//! frames down and the critter only thinks at zero. Distances are octagonal sub-tile distances to the
//! hero's footprint (the hero is two sub-tiles wide, critters are points); beyond 30 the critter idles for
//! `min(dist - 15, 200)` frames. Moves go to sub-tile targets, random moves along both diagonals (`±n`, `±n`),
//! flee moves `n` sub-tiles away on each axis. Velocity is `monstats Velocity` scaled by a sticky
//! `velocitypercent` that starts at 75 and is set to 120 or 30 by some moves:
//! - `chicken`, `bug`: within 4 flee in `S1` (moving, 120%); otherwise 30% walk ±2, else wait 5 frames.
//!   `S1` plays `monsounds.txt` `Skill1` (the chicken cluck) and ends once the move is done and the clip
//!   cycle completes.
//! - `bat`: within 5, 66% flee 8 else random ±12 (both 30%); otherwise random ±9.
//! - `bird1`, `bird2`, `parrot`: fly past the hero towards a point 40 sub-tiles beside it, then vanish
//!   once more than 25 away.
//! - `rat`, `scorpion`, `larva`, `minispider`: die when the hero stands on their sub-tile; within 4
//!   walk 6 away; otherwise 75% wait 30 frames, else random ±5.
//! - `snake`: dies on the hero's sub-tile; within 1 walk 4 away; 75% wait 32 frames, else random ±4.
//! - `maggot`: dies on the hero's sub-tile; 40% wait 20 frames, else random ±4.
//! - `bunny`: dies inside the hero's footprint; within 6 flee 6 (120%); otherwise as the chicken.
//!
//! Each mode plays the `PlaySoundById` cues of its HD clip. `Neutral` monsound rows (`bat`) play while
//! idle or walking out of town, at most once per `NeuTime` frames per critter, behind a shared 30..90
//! frame gap, on screen, with a 1-in-15 roll per frame.
//!
//! Off: `D2R_AMBIENT_CRITTERS=0`.

use std::collections::BTreeMap;
use std::path::Path;

use crate::map_cows::{Cows, KindState};
use crate::map_external_units::{ExternalUnit, ExternalUnits};
use crate::map_units::UnitMode;
use crate::world_frame::{server_key, server_unit};

/// Reserved external-unit spawn ID for client-side ambient critters (below `SHAPE_SPAWN` =
/// `(1 << 30) - 1`, never collides with server spawns).
pub const CRITTER_SPAWN: u32 = (1 << 30) - 2;

/// Classic velocity -> HD/s conversion (`map_units::HD_PER_S_PER_VELOCITY`).
const HD_PER_S_PER_VELOCITY: f32 = 2.34375;
/// Classic DRLG room size in tiles (8x8 tiles = 80x80 HD).
const ROOM_TILES: i64 = 8;
const TILE_HD: f32 = 10.0;
const HD_PER_SUBTILE: f32 = 2.0;
/// Game frame length: the AI timers and the neutral sound rule count 25 Hz frames.
const FRAME_S: f32 = 1.0 / 25.0;
const MAX_FRAMES_PER_STEP: u32 = 4;
/// `velocitypercent` of a freshly created client monster.
const SPAWN_VELOCITY_PCT: u32 = 75;
const MIN_VELOCITY_PCT: u32 = 25;
const ACTIVE_RADIUS_HD: f32 = 115.0;
const MAX_ACTIVE_CRITTERS: usize = 48;
const MAX_PLAN_CRITTERS: usize = 2048;
/// Screen-space hearing radius of the neutral sound rule, in classic screen pixels.
const NEUTRAL_SCREEN_RADIUS_PX: i64 = 700;

/// Env gate: `D2R_AMBIENT_CRITTERS=0` disables client-side ambient critters.
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_AMBIENT_CRITTERS").map_or(true, |v| v.trim() != "0"))
}

/// Only a trimmed literal zero makes bugs flee on foot.
fn flight_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| flight_setting(std::env::var("D2R_CRITTER_FLIGHT").ok().as_deref()))
}

fn flight_setting(value: Option<&str>) -> bool {
    value.map(str::trim) != Some("0")
}

/// Env gate: `D2R_CRITTER_SOUNDS=0` disables critter sound cues.
pub fn sounds_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CRITTER_SOUNDS").map_or(true, |v| v.trim() != "0"))
}

/// Env gate: `D2R_CRITTER_SPLATTER_FX=0` disables blood/ichor terrain decals on trample.
pub fn splatter_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CRITTER_SPLATTER_FX").map_or(true, |v| v.trim() != "0"))
}

/// Queued cues: (sounds.txt row, plan-local HD [x, z], HD offset from the frame's focus (the hero)).
static CRITTER_SOUNDS: std::sync::Mutex<Vec<(String, [f32; 2], [f32; 2])>> = std::sync::Mutex::new(Vec::new());
/// The focus of the running [`AmbientCritters::frame`] (plan-local HD), so each cue also carries its
/// hero-relative offset. The plan-local position is not a world sub-tile.
static FOCUS: std::sync::Mutex<[f32; 2]> = std::sync::Mutex::new([0.0, 0.0]);
/// Queued critter squish blood/ichor decal spawns (`(particles_path, world_pos, facing)`),
/// drained by `world_host::decal_blood::Blood` into `Decals` (`Diablo_Decal.pkma` terrain decals).
static CRITTER_DECALS: std::sync::Mutex<Vec<(String, [f32; 3], f32)>> = std::sync::Mutex::new(Vec::new());

fn queue_splatter(program: &str, world_pos: [f32; 3], facing: f32) {
    if !splatter_enabled() || program.is_empty() {
        return;
    }
    if let Ok(mut q) = CRITTER_DECALS.lock() {
        if q.len() < 32 {
            q.push((program.to_owned(), world_pos, facing));
        }
    }
}

/// Drains queued critter squish blood/ichor decal spawns.
pub fn take_splatters() -> Vec<(String, [f32; 3], f32)> {
    CRITTER_DECALS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}
/// Read-only diagnostic snapshot of the closest placed alive trampleable critter to the player (`(monstats, plan-HD [x, z])`),
/// used by live verification scripts to walk directly onto a critter without affecting gameplay.
static NEAREST_TRAMPLEABLE: std::sync::Mutex<Option<(String, [f32; 2])>> = std::sync::Mutex::new(None);

/// ui-critter test hook: `Some(false)` draws every mode's own clip name, as before the
/// state machine binding was drawn (the before/after frames of one launch); None or `Some(true)` draws the binding.
static DRAWN_CLIP: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Sets the [`DRAWN_CLIP`] test hook.
pub fn set_drawn_clip(on: Option<bool>) {
    DRAWN_CLIP.store(match on { None => 0, Some(true) => 1, Some(false) => 2 }, std::sync::atomic::Ordering::Relaxed);
}

fn drawn_clip_on() -> bool {
    DRAWN_CLIP.load(std::sync::atomic::Ordering::Relaxed) != 2
}

/// ui-critter test probe: one row per critter of the last [`AmbientCritters::frame`] (off unless switched on).
#[derive(Clone, Debug, PartialEq)]
pub struct CritterProbe {
    pub id: u32,
    pub monstats: String,
    /// Plan-local HD [x, z].
    pub pos: [f32; 2],
    pub placed: bool,
    /// The mode's own clip name (`neutral`, `walk`, `skill1`, `death`, `dead`).
    pub mode: &'static str,
    /// The clip handed to the renderer this frame (None: the mode's own clip, or not staged).
    pub drawn: Option<&'static str>,
    /// Staged into the external unit store this frame.
    pub staged: bool,
}

static PROBE: std::sync::Mutex<Option<Vec<CritterProbe>>> = std::sync::Mutex::new(None);

/// Switches the [`CritterProbe`] rows on or off.
pub fn critter_probe(on: bool) {
    *PROBE.lock().unwrap_or_else(|e| e.into_inner()) = on.then(Vec::new);
}

/// The [`CritterProbe`] rows of the last frame (empty while the probe is off).
pub fn critter_probe_rows() -> Vec<CritterProbe> {
    PROBE.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// Returns the closest placed alive trampleable critter recorded on the last `AmbientCritters::frame` call.
pub fn nearest_trampleable_critter() -> Option<(String, [f32; 2])> {
    NEAREST_TRAMPLEABLE.lock().ok().and_then(|g| g.clone())
}

fn queue_sound(sound: &str, pos_hd: [f32; 2]) {
    if !sounds_enabled() || sound.is_empty() {
        return;
    }
    static LOGGED_SOUNDS: std::sync::Mutex<std::collections::BTreeSet<String>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    if let Ok(mut seen) = LOGGED_SOUNDS.lock() {
        if seen.insert(sound.to_owned()) {
            println!("world ambient_critters sound {sound} at [{:.1}, {:.1}]", pos_hd[0], pos_hd[1]);
        }
    }
    let focus = FOCUS.lock().map(|f| *f).unwrap_or_default();
    let rel = [pos_hd[0] - focus[0], pos_hd[1] - focus[1]];
    if let Ok(mut q) = CRITTER_SOUNDS.lock() {
        if q.len() < 32 {
            q.push((sound.to_owned(), pos_hd, rel));
        }
    }
}

/// Drains queued critter audio cues (`(sounds.txt row, plan-local HD [x, z])`).
pub fn take_sounds() -> Vec<(String, [f32; 2])> {
    take_sounds_rel().into_iter().map(|(s, pos, _)| (s, pos)).collect()
}

/// Drains queued cues as `(sounds.txt row, plan-local HD [x, z], HD offset from the hero)`. The host places the
/// emitter at the hero's world sub-tile plus half the offset (2 HD units per sub-tile).
pub fn take_sounds_rel() -> Vec<(String, [f32; 2], [f32; 2])> {
    CRITTER_SOUNDS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// Clears queued critter sound/splatter cues and session-scoped focus/snapshot state at a session
/// boundary so no audio or decal from one game leaks into the lobby or the next game. Idempotent.
pub fn reset_session() {
    let _ = take_sounds_rel();
    let _ = take_splatters();
    *FOCUS.lock().unwrap_or_else(|e| e.into_inner()) = [0.0, 0.0];
    *NEAREST_TRAMPLEABLE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// External unit key of ambient critter `id`.
pub fn critter_key(id: u32) -> u64 {
    server_key(CRITTER_SPAWN, id).expect("CRITTER_SPAWN below 2^30")
}

/// Whether `key` belongs to a client-side ambient critter (never hover-pickable or labelled).
pub fn is_critter_key(key: u64) -> bool {
    server_unit(key).is_some_and(|(_, spawn)| spawn == CRITTER_SPAWN)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelCritterSlot {
    pub monstats: String,
    pub pct: u32,
    /// `camt` multiplier of the group size (0 when blank).
    pub amt: u32,
    /// Whether the level is a town (`Act N - Town`).
    pub town: bool,
}

/// Client AI class of a critter, chosen by its monstats row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CritterAi {
    /// `chicken`, `bug`: flee in `S1`.
    Skitter,
    /// `bat`.
    Bat,
    /// `bird1`, `bird2`, `parrot`: one fly-by, then gone.
    FlyBy,
    /// `maggot`.
    Maggot,
    /// `rat`, `scorpion`, `larva`, `minispider`.
    Scurry,
    /// `snake`.
    Snake,
    /// `bunny`.
    Bunny,
    /// Anything else (`fish`): stays neutral.
    Idle,
}

impl CritterAi {
    pub fn for_monstats(id: &str) -> Self {
        match id {
            "chicken" | "bug" => Self::Skitter,
            "bat" => Self::Bat,
            "bird1" | "bird2" | "parrot" => Self::FlyBy,
            "maggot" => Self::Maggot,
            "rat" | "scorpion" | "larva" | "minispider" => Self::Scurry,
            "snake" => Self::Snake,
            "bunny" => Self::Bunny,
            _ => Self::Idle,
        }
    }

    /// Whether the hero can trample the critter.
    pub fn trampleable(self) -> bool {
        matches!(self, Self::Maggot | Self::Scurry | Self::Snake | Self::Bunny)
    }
}

/// `PlaySoundById` cues of one HD clip: its duration and `(timestamp s, sounds.txt row)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipCues {
    pub duration: f32,
    pub sounds: Vec<(f32, String)>,
}

/// `monsounds.txt` columns the critters use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MonSound {
    pub death: Option<String>,
    pub neutral: Option<String>,
    /// `NeuTime` in game frames.
    pub neu_time: u32,
    pub skill1: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CritterSpec {
    pub monstats: String,
    pub entity_path: String,
    pub ai: CritterAi,
    /// `monstats.txt` `Velocity`.
    pub velocity: f32,
    pub min_grp: u32,
    pub max_grp: u32,
    pub flying: bool,
    /// `monstats2.txt` `mDT`: plays a `Death` clip before `Dead`.
    pub has_death: bool,
    pub has_dead: bool,
    /// `monstats2.txt` `mS1`.
    pub has_s1: bool,
    pub death_sound: Option<String>,
    pub skill1_sound: Option<String>,
    pub neutral_sound: Option<String>,
    pub neu_time: u32,
    /// `combined.timelines` `death`/`dead` `SpawnVFX` decal program (e.g. `vfx_critter_death_blood_squish.particles`).
    pub squish_decal_vfx: Option<String>,
    /// `combined.timelines` `PlaySoundById` cues by clip name (`walk`, `run`, `neutral`, `skill1`, ...).
    pub clip_cues: BTreeMap<String, ClipCues>,
    /// State machine bindings: state name in lower case (`skill1`, `walk`, ...) -> its first `hth` clip
    /// (the bug's `Skill1` state plays the `run` clip).
    pub mode_clips: BTreeMap<String, String>,
}

impl CritterSpec {
    pub fn trampleable(&self) -> bool {
        self.ai.trampleable() && (self.has_death || self.has_dead)
    }

    /// The timeline clip a mode plays: the state machine binding, else the mode's own clip name.
    pub fn bound_clip<'a>(&'a self, mode_clip: &'a str) -> &'a str {
        self.mode_clips.get(mode_clip).map_or(mode_clip, String::as_str)
    }

    /// ui-critter: the clip the renderer draws instead of the mode's own clip name,
    /// when the HD state machine binds the mode's state to another clip (installed `bug_state_machine.json` and
    /// `chicken_state_machine.json`: `Skill1` -> `run`). Handed to the cow renderer as the unit's bound clip
    /// (`ExternalUnits::set_clip`, the requested mode keeps its clock law); None draws the mode's clip.
    pub fn drawn_clip_override(&self, mode_clip: &str) -> Option<&'static str> {
        let bound = self.bound_clip(mode_clip);
        (bound != mode_clip).then(|| static_clip(bound))
    }
}

/// The `'static` name of a bound clip for the external unit store (a handful of names per run, kept once each).
fn static_clip(name: &str) -> &'static str {
    static NAMES: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<&'static str>>> = std::sync::OnceLock::new();
    let mut names = NAMES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = names.get(name) {
        return n;
    }
    let n: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.insert(n);
    n
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CritterMode {
    Neutral,
    Walk { dst: [f32; 2] },
    /// `S1` with movement: ends when the move is done and the clip cycle completes.
    Skill1 { dst: [f32; 2], arrived: bool },
    Death { t: f32, duration: f32, staged_end: bool },
    Dead,
}

impl CritterMode {
    fn clip(self) -> &'static str {
        match self {
            Self::Neutral => "neutral",
            Self::Walk { .. } => "walk",
            Self::Skill1 { .. } => "skill1",
            Self::Death { .. } => "death",
            Self::Dead => "dead",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MoveKind {
    Walk,
    Skill1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AiEvent {
    Nothing,
    Skill1,
    Death,
    Removed,
}

#[derive(Clone, Debug)]
struct CritterInstance {
    id: u32,
    monstats: String,
    room_hd: [f32; 4], // [min_x, min_z, max_x, max_z]
    pos: [f32; 2],
    facing: f32,
    placed: bool,
    retired: bool,
    probe_idx: u8,
    rng: u64,
    town: bool,
    ai_timer: i32,
    /// Per-critter AI flag (fly-by started).
    ai_flag: bool,
    velocity_pct: u32,
    mode: CritterMode,
    clip_t: f32,
    /// Frame of the last mode sound (`Skill1`, death).
    sfx_frame: i64,
    /// Frame of the last neutral sound.
    neutral_frame: i64,
}

/// Per-world client-side ambient critter population.
#[derive(Default)]
pub struct AmbientCritters {
    specs: BTreeMap<String, CritterSpec>,
    critters: Vec<CritterInstance>,
    logged_kinds: std::collections::BTreeSet<String>,
    logged_trample: std::collections::BTreeSet<String>,
    /// Game frames since the population was built.
    frame_no: i64,
    frame_acc: f32,
    /// Shared neutral sound gap: last neutral sound frame and the gap rolled after it.
    neutral_last: i64,
    neutral_gap: i64,
    neutral_rng: u64,
}

fn splitmix64(x: &mut u64) -> u64 {
    *x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn rand_f32(rng: &mut u64) -> f32 {
    ((splitmix64(rng) >> 40) as f32) / ((1u32 << 24) as f32)
}

fn roll(rng: &mut u64, n: u32) -> u32 {
    (splitmix64(rng) % u64::from(n.max(1))) as u32
}

fn hash_room(seed: u32, level_name: &str, rx: i64, rz: i64, slot: usize) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325 ^ u64::from(seed);
    for b in level_name.bytes() {
        h ^= u64::from(b.to_ascii_lowercase());
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    for v in [rx as u64, rz as u64, slot as u64] {
        h ^= v;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    splitmix64(&mut h)
}

fn norm_level_key(s: &str) -> String {
    s.trim().to_ascii_lowercase()
}

/// Sub-tile of a plan-local HD position.
fn subtile(p: [f32; 2]) -> [i32; 2] {
    [(p[0] / HD_PER_SUBTILE).floor() as i32, (p[1] / HD_PER_SUBTILE).floor() as i32]
}

/// Octagonal distance from a point-sized critter to the two-sub-tile-wide hero.
fn hero_distance(own: [i32; 2], hero: [i32; 2]) -> i32 {
    let ax = ((own[0] - hero[0]).abs() - 1).max(0);
    let ay = ((own[1] - hero[1]).abs() - 1).max(0);
    if ax > ay { (ay + 2 * ax) / 2 } else { (ax + 2 * ay) / 2 }
}

/// Whether the hero's collision footprint (its sub-tile and the four cardinal neighbours) covers `own`.
fn hero_footprint_covers(own: [i32; 2], hero: [i32; 2]) -> bool {
    (own[0] - hero[0]).abs() + (own[1] - hero[1]).abs() <= 1
}

/// Whether a critter `d` sub-tiles from the hero is within the neutral sound's screen radius.
fn on_screen(d: [i32; 2]) -> bool {
    let px = i64::from(d[0] - d[1]) * 16;
    let py = i64::from(d[0] + d[1]) * 8;
    px * px + (2 * py) * (2 * py) <= NEUTRAL_SCREEN_RADIUS_PX * NEUTRAL_SCREEN_RADIUS_PX
}

/// Parses `levels.txt` `cmon1..4`, `cpct1..4` and `camt1..4` indexed by normalized `Name`, `*StringName`,
/// and `LevelName`.
pub fn parse_level_critters(levels_txt: &str) -> BTreeMap<String, Vec<LevelCritterSlot>> {
    let mut lines = levels_txt.lines();
    let Some(header_line) = lines.next() else { return BTreeMap::new() };
    let header: Vec<&str> = header_line.trim_end_matches('\r').split('\t').collect();
    let col = |name: &str| header.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let name_c = col("Name");
    let name_cols: Vec<usize> = ["Name", "*StringName", "LevelName"].into_iter().filter_map(col).collect();
    let slot_cols: Vec<(usize, usize, Option<usize>)> = (1..=4)
        .filter_map(|i| Some((col(&format!("cmon{i}"))?, col(&format!("cpct{i}"))?, col(&format!("camt{i}")))))
        .collect();
    let mut out = BTreeMap::new();
    if name_cols.is_empty() || slot_cols.is_empty() {
        return out;
    }
    for line in lines {
        let cells: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        let town = name_c
            .and_then(|c| cells.get(c))
            .is_some_and(|n| n.trim().to_ascii_lowercase().ends_with("- town"));
        let mut slots = Vec::new();
        for &(mc, pc, ac) in &slot_cols {
            let mon = cells.get(mc).map(|s| s.trim()).unwrap_or("");
            let pct: u32 = cells.get(pc).and_then(|s| s.trim().parse().ok()).unwrap_or(0);
            let amt: u32 = ac.and_then(|c| cells.get(c)).and_then(|s| s.trim().parse().ok()).unwrap_or(0);
            if !mon.is_empty() && pct > 0 {
                slots.push(LevelCritterSlot { monstats: mon.to_ascii_lowercase(), pct: pct.min(100), amt, town });
            }
        }
        if slots.is_empty() {
            continue;
        }
        for &nc in &name_cols {
            if let Some(n) = cells.get(nc).map(|s| norm_level_key(s)).filter(|s| !s.is_empty()) {
                out.entry(n).or_insert_with(|| slots.clone());
            }
        }
    }
    out
}

/// Parses `monsounds.txt` `DeathSound`, `Neutral`, `NeuTime` and `Skill1` keyed by lowercase `Id`.
pub fn parse_monsounds(monsounds_txt: &str) -> BTreeMap<String, MonSound> {
    let mut out = BTreeMap::new();
    let mut lines = monsounds_txt.lines();
    let Some(hdr) = lines.next() else { return out };
    let cols: Vec<&str> = hdr.trim_end_matches('\r').split('\t').collect();
    let col = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let Some(id_c) = col("Id") else { return out };
    let death_c = col("DeathSound");
    let neutral_c = col("Neutral");
    let neu_time_c = col("NeuTime");
    let skill1_c = col("Skill1");
    for line in lines {
        let cells: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        let Some(id) = cells.get(id_c).map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) else { continue };
        let pick = |c: Option<usize>| {
            c.and_then(|i| cells.get(i))
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let neu_time = pick(neu_time_c).and_then(|s| s.parse().ok()).unwrap_or(0);
        out.insert(
            id,
            MonSound { death: pick(death_c), neutral: pick(neutral_c), neu_time, skill1: pick(skill1_c) },
        );
    }
    out
}

/// Parses critter properties from installed `monstats.txt`, `monstats2.txt`, and `monsters.json`.
pub fn parse_critter_specs(
    monstats_txt: &str,
    monstats2_txt: &str,
    monsters_json: &str,
    exists: &dyn Fn(&str) -> bool,
) -> BTreeMap<String, CritterSpec> {
    parse_critter_specs_with_sounds(monstats_txt, monstats2_txt, monsters_json, "", exists)
}

/// Parses critter properties plus their `monsounds.txt` row (looked up through `monstats.txt` `MonSound`).
pub fn parse_critter_specs_with_sounds(
    monstats_txt: &str,
    monstats2_txt: &str,
    monsters_json: &str,
    monsounds_txt: &str,
    exists: &dyn Fn(&str) -> bool,
) -> BTreeMap<String, CritterSpec> {
    let monsounds = parse_monsounds(monsounds_txt);
    let tokens: BTreeMap<String, String> = serde_json::from_str::<serde_json::Value>(
        monsters_json.trim_start_matches('\u{feff}'),
    )
    .ok()
    .and_then(|v| v.as_object().cloned())
    .map(|m| {
        m.into_iter()
            .filter_map(|(k, v)| Some((k.to_ascii_lowercase(), v.as_str()?.to_ascii_lowercase())))
            .collect()
    })
    .unwrap_or_default();

    // monstats2: Id -> (critter, mDT, mDD, mS1)
    let mut ms2: BTreeMap<String, (bool, bool, bool, bool)> = BTreeMap::new();
    {
        let mut lines = monstats2_txt.lines();
        if let Some(hdr) = lines.next() {
            let cols: Vec<&str> = hdr.trim_end_matches('\r').split('\t').collect();
            let col = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
            if let Some(id_c) = col("Id") {
                let crit_c = col("critter");
                let dt_c = col("mDT");
                let dd_c = col("mDD");
                let s1_c = col("mS1");
                for line in lines {
                    let cells: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
                    let Some(id) = cells.get(id_c).map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) else { continue };
                    let flag = |c: Option<usize>| c.and_then(|i| cells.get(i)).is_some_and(|v| v.trim() == "1");
                    ms2.insert(id, (flag(crit_c), flag(dt_c), flag(dd_c), flag(s1_c)));
                }
            }
        }
    }

    let mut out = BTreeMap::new();
    let mut lines = monstats_txt.lines();
    let Some(hdr) = lines.next() else { return out };
    let cols: Vec<&str> = hdr.trim_end_matches('\r').split('\t').collect();
    let col = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let Some(id_c) = col("Id") else { return out };
    let ex_c = col("MonStatsEx");
    let vel_c = col("Velocity");
    let fly_c = col("flying");
    let sound_c = col("MonSound");
    let min_grp_c = col("MinGrp");
    let max_grp_c = col("MaxGrp");

    for line in lines {
        let cells: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        let Some(id) = cells.get(id_c).map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) else { continue };
        let ex = ex_c
            .and_then(|i| cells.get(i))
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| id.clone());
        let (is_critter, has_dt, has_dd, has_s1) = ms2.get(&ex).copied().unwrap_or((false, false, false, false));
        let is_ambient_bird_or_bat = matches!(id.as_str(), "bat" | "bird1" | "bird2" | "fish");
        if !is_critter && !is_ambient_bird_or_bat {
            continue;
        }
        let Some(token) = tokens.get(&id) else { continue };
        let enemy_path = format!("data/hd/character/enemy/{token}.json");
        let npc_path = format!("data/hd/character/npc/{token}.json");
        let entity_path = if exists(&enemy_path) {
            enemy_path
        } else if exists(&npc_path) {
            npc_path
        } else {
            continue;
        };
        let num = |c: Option<usize>| c.and_then(|i| cells.get(i)).and_then(|s| s.trim().parse::<f32>().ok());
        let velocity = num(vel_c).unwrap_or(2.0).max(0.0);
        let min_grp = num(min_grp_c).map_or(1, |v| v.max(1.0) as u32);
        let max_grp = num(max_grp_c).map_or(min_grp, |v| (v.max(0.0) as u32).max(min_grp));
        let flying_flag = fly_c.and_then(|i| cells.get(i)).is_some_and(|s| s.trim() == "1");
        let flying = flying_flag || matches!(id.as_str(), "bat" | "bird1" | "bird2" | "parrot");
        let sounds = sound_c
            .and_then(|i| cells.get(i))
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .and_then(|k| monsounds.get(&k).cloned())
            .unwrap_or_default();
        out.insert(
            id.clone(),
            CritterSpec {
                ai: CritterAi::for_monstats(&id),
                monstats: id,
                entity_path,
                velocity,
                min_grp,
                max_grp,
                flying,
                has_death: has_dt,
                has_dead: has_dd,
                has_s1,
                death_sound: sounds.death,
                skill1_sound: sounds.skill1,
                neutral_sound: sounds.neutral,
                neu_time: sounds.neu_time,
                squish_decal_vfx: None,
                clip_cues: BTreeMap::new(),
                mode_clips: BTreeMap::new(),
            },
        );
    }
    out
}

fn parse_timelines(timelines_bytes: &[u8]) -> Option<serde_json::Map<String, serde_json::Value>> {
    let v: serde_json::Value =
        serde_json::from_slice(timelines_bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(timelines_bytes)).ok()?;
    v.get("timelines")?.as_object().cloned()
}

fn event_param<'a>(ev: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
    ev.get("eventParams")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .find(|pm| pm.get("parameterName").and_then(serde_json::Value::as_str) == Some(name))
        .and_then(|pm| pm.get("value"))
}

/// Reads the `SpawnVFX` `.particles` filename from a critter's `combined.timelines` `death`/`dead` clip.
pub fn parse_critter_squish_vfx(timelines_bytes: &[u8]) -> Option<String> {
    let tls = parse_timelines(timelines_bytes)?;
    for clip in ["death", "dead"] {
        let Some(tv) = tls.get(clip) else { continue };
        for ev in tv.get("animationEvents").and_then(serde_json::Value::as_array).into_iter().flatten() {
            if ev.get("type").and_then(serde_json::Value::as_str) != Some("SpawnVFX") {
                continue;
            }
            if let Some(p) = event_param(ev, "filename").and_then(serde_json::Value::as_str).filter(|p| !p.is_empty()) {
                return Some(p.to_owned());
            }
        }
    }
    None
}

/// The `state_machine_filename` of an HD entity json (`data/hd/character/enemy/bug.json`).
pub fn parse_state_machine_path(entity_bytes: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(entity_bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(entity_bytes)).ok()?;
    v.get("entities")?
        .as_array()?
        .iter()
        .flat_map(|e| e.get("components").and_then(serde_json::Value::as_array).into_iter().flatten())
        .find_map(|c| c.get("state_machine_filename").and_then(serde_json::Value::as_str).filter(|p| !p.is_empty()))
        .map(str::to_owned)
}

/// Clip bindings of an HD state machine: `_name` in lower case (or `name` without `State_`) -> first `hth` clip.
pub fn parse_state_clips(sm_bytes: &[u8]) -> BTreeMap<String, String> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(sm_bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(sm_bytes)) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for st in v.get("states").and_then(serde_json::Value::as_array).into_iter().flatten() {
        let name = st
            .get("_name")
            .and_then(serde_json::Value::as_str)
            .or_else(|| st.get("name").and_then(serde_json::Value::as_str).map(|n| n.trim_start_matches("State_")));
        let clip = st.get("animationBindings").and_then(|b| b.get("hth")).and_then(serde_json::Value::as_array).and_then(|c| c.first()).and_then(serde_json::Value::as_str);
        if let (Some(name), Some(clip)) = (name, clip.filter(|c| !c.is_empty())) {
            out.entry(name.to_ascii_lowercase()).or_insert_with(|| clip.to_ascii_lowercase());
        }
    }
    out
}

/// Reads every clip's duration and `PlaySoundById` cues from a `combined.timelines`.
pub fn parse_clip_cues(timelines_bytes: &[u8]) -> BTreeMap<String, ClipCues> {
    let Some(tls) = parse_timelines(timelines_bytes) else { return BTreeMap::new() };
    let mut out = BTreeMap::new();
    for (clip, tv) in tls {
        let duration = tv.get("duration").and_then(serde_json::Value::as_f64).unwrap_or(0.0) as f32;
        let mut sounds: Vec<(f32, String)> = tv
            .get("animationEvents")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter(|ev| ev.get("type").and_then(serde_json::Value::as_str) == Some("PlaySoundById"))
            .filter_map(|ev| {
                let t = ev.get("eventTimestamp").and_then(serde_json::Value::as_f64)? as f32;
                let id = event_param(ev, "id")?.as_str()?.trim();
                (!id.is_empty()).then(|| (t, id.to_owned()))
            })
            .collect();
        sounds.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.insert(clip.to_ascii_lowercase(), ClipCues { duration, sounds });
    }
    out
}

/// Cue times of `cues` in the clip-time window `[from, to)` of a clip that loops every `duration`.
fn crossed_cues<'a>(cues: &'a ClipCues, from: f32, to: f32, looped: bool) -> Vec<&'a str> {
    let mut out = Vec::new();
    if to <= from || cues.sounds.is_empty() {
        return out;
    }
    if !looped || cues.duration <= 1e-4 {
        for (t, id) in &cues.sounds {
            if *t >= from && *t < to {
                out.push(id.as_str());
            }
        }
        return out;
    }
    let d = cues.duration;
    let first = (from / d).floor() as i64;
    let last = (to / d).floor() as i64;
    for k in first..=last.min(first + 64) {
        for (t, id) in &cues.sounds {
            let at = k as f32 * d + t;
            if at >= from && at < to {
                out.push(id.as_str());
            }
        }
    }
    out
}

impl CritterInstance {
    fn set_neutral(&mut self) {
        if matches!(self.mode, CritterMode::Walk { .. } | CritterMode::Skill1 { .. }) {
            self.mode = CritterMode::Neutral;
            self.clip_t = 0.0;
        }
    }

    fn start_move(&mut self, dst: [f32; 2], kind: MoveKind, velocity_pct: u32) {
        if velocity_pct != 0 {
            self.velocity_pct = velocity_pct;
        }
        self.mode = match kind {
            MoveKind::Walk => CritterMode::Walk { dst },
            MoveKind::Skill1 => CritterMode::Skill1 { dst, arrived: false },
        };
        self.clip_t = 0.0;
        let vx = dst[0] - self.pos[0];
        let vz = dst[1] - self.pos[1];
        if vx * vx + vz * vz > 1e-6 {
            self.facing = vz.atan2(vx);
        }
    }

    /// Moves `step` sub-tiles away from the hero on each axis; fails when the first sub-tile is blocked.
    fn try_move_away(
        &mut self,
        spec: &CritterSpec,
        hero: [i32; 2],
        step: i32,
        kind: MoveKind,
        velocity_pct: u32,
        walkable: &dyn Fn(f32, f32) -> bool,
    ) -> bool {
        let own = subtile(self.pos);
        let sx = (own[0] - hero[0]).signum() as f32;
        let sz = (own[1] - hero[1]).signum() as f32;
        let probe = [self.pos[0] + sx * HD_PER_SUBTILE, self.pos[1] + sz * HD_PER_SUBTILE];
        if !spec.flying && !walkable(probe[0], probe[1]) {
            return false;
        }
        let n = step as f32 * HD_PER_SUBTILE;
        self.start_move([self.pos[0] + sx * n, self.pos[1] + sz * n], kind, velocity_pct);
        true
    }

    /// Moves `n` sub-tiles along a random diagonal.
    fn move_random(&mut self, n: i32, kind: MoveKind, velocity_pct: u32) {
        let sx = if splitmix64(&mut self.rng) & 1 == 1 { -1.0 } else { 1.0 };
        let sz = if splitmix64(&mut self.rng) & 1 == 1 { -1.0 } else { 1.0 };
        let d = n as f32 * HD_PER_SUBTILE;
        self.start_move([self.pos[0] + sx * d, self.pos[1] + sz * d], kind, velocity_pct);
    }

    /// One AI frame.
    fn think(
        &mut self,
        spec: &CritterSpec,
        hero_hd: [f32; 2],
        walkable: &dyn Fn(f32, f32) -> bool,
        bug_flight: bool,
    ) -> AiEvent {
        if matches!(self.mode, CritterMode::Death { .. } | CritterMode::Dead) {
            return AiEvent::Nothing;
        }
        if self.ai_timer > 0 {
            self.ai_timer -= 1;
            return AiEvent::Nothing;
        }
        let own = subtile(self.pos);
        let hero = subtile(hero_hd);
        let dist = hero_distance(own, hero);
        if dist > 30 {
            self.ai_timer = (dist - 15).min(200);
            self.set_neutral();
            return AiEvent::Nothing;
        }
        let neutral = self.mode == CritterMode::Neutral;
        let same_tile = own == hero;
        match spec.ai {
            CritterAi::Skitter => {
                if !neutral {
                    return AiEvent::Nothing;
                }
                if dist < 4 {
                    let kind = if spec.has_s1 && (spec.monstats != "bug" || bug_flight) {
                        MoveKind::Skill1
                    } else {
                        MoveKind::Walk
                    };
                    if !self.try_move_away(spec, hero, 4, kind, 120, walkable) {
                        self.move_random(4, kind, 120);
                    }
                    return if kind == MoveKind::Skill1 { AiEvent::Skill1 } else { AiEvent::Nothing };
                }
                if roll(&mut self.rng, 100) < 30 {
                    self.move_random(2, MoveKind::Walk, 0);
                } else {
                    self.ai_timer = 5;
                }
            }
            CritterAi::Bat => {
                if !neutral {
                    return AiEvent::Nothing;
                }
                if dist < 5 {
                    if roll(&mut self.rng, 100) < 66 {
                        self.try_move_away(spec, hero, 8, MoveKind::Walk, 30, walkable);
                    } else {
                        self.move_random(12, MoveKind::Walk, 30);
                    }
                } else {
                    self.move_random(9, MoveKind::Walk, 0);
                }
            }
            CritterAi::FlyBy => {
                if !neutral {
                    return AiEvent::Nothing;
                }
                if self.ai_flag && dist > 25 {
                    self.retired = true;
                    return AiEvent::Removed;
                }
                self.ai_flag = true;
                let (mut ox, mut oz) = if splitmix64(&mut self.rng) & 1 == 1 {
                    (40, roll(&mut self.rng, 40) as i32)
                } else {
                    (roll(&mut self.rng, 40) as i32, 40)
                };
                if splitmix64(&mut self.rng) & 1 == 1 {
                    ox = -ox;
                }
                if splitmix64(&mut self.rng) & 1 == 1 {
                    oz = -oz;
                }
                let target = [hero[0] + ox, hero[1] + oz];
                let goal = [3 * target[0] - 2 * own[0], 3 * target[1] - 2 * own[1]];
                let v = [(goal[0] - own[0]) as f32, (goal[1] - own[1]) as f32];
                let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
                let scale = if len > 90.0 { 90.0 / len } else { 1.0 };
                let dst = [self.pos[0] + v[0] * scale * HD_PER_SUBTILE, self.pos[1] + v[1] * scale * HD_PER_SUBTILE];
                self.start_move(dst, MoveKind::Walk, 0);
            }
            CritterAi::Maggot => {
                if same_tile {
                    return AiEvent::Death;
                }
                if !neutral {
                    return AiEvent::Nothing;
                }
                if roll(&mut self.rng, 100) < 40 {
                    self.ai_timer = 20;
                    self.set_neutral();
                } else {
                    self.move_random(4, MoveKind::Walk, 0);
                }
            }
            CritterAi::Scurry => {
                if dist < 2 && same_tile {
                    return AiEvent::Death;
                }
                if !neutral {
                    return AiEvent::Nothing;
                }
                if dist < 4 {
                    self.try_move_away(spec, hero, 6, MoveKind::Walk, 0, walkable);
                } else if roll(&mut self.rng, 100) < 75 {
                    self.ai_timer = 30;
                    self.set_neutral();
                } else {
                    self.move_random(5, MoveKind::Walk, 0);
                }
            }
            CritterAi::Snake => {
                if same_tile {
                    return AiEvent::Death;
                }
                if !neutral {
                    return AiEvent::Nothing;
                }
                if dist <= 1 {
                    self.try_move_away(spec, hero, 4, MoveKind::Walk, 0, walkable);
                } else if roll(&mut self.rng, 100) < 75 {
                    self.ai_timer = 32;
                    self.set_neutral();
                } else {
                    self.move_random(4, MoveKind::Walk, 0);
                }
            }
            CritterAi::Bunny => {
                if !neutral {
                    return AiEvent::Nothing;
                }
                if hero_footprint_covers(own, hero) {
                    return AiEvent::Death;
                }
                if dist < 6 {
                    if !self.try_move_away(spec, hero, 6, MoveKind::Walk, 120, walkable) {
                        self.move_random(6, MoveKind::Walk, 120);
                    }
                } else if roll(&mut self.rng, 100) < 30 {
                    self.move_random(2, MoveKind::Walk, 0);
                } else {
                    self.ai_timer = 5;
                }
            }
            CritterAi::Idle => self.set_neutral(),
        }
        AiEvent::Nothing
    }
}

impl AmbientCritters {
    /// Builds deterministic per-room critter placements for `plan_levels` (`(level_name, [x, z, w, h])`
    /// in plan-local tiles) from the installed tables under `root`.
    pub fn open(root: &Path, seed: u32, plan_levels: &[(String, [i64; 4])]) -> Self {
        if !enabled() || plan_levels.is_empty() {
            return Self::default();
        }
        let legacy = root.join(".local/extracted");
        let read = |rel: &str| d2r_assets::gamefiles::read_under(&legacy, rel).ok();
        let (Some(levels_b), Some(ms_b), Some(ms2_b), Some(mj_b)) = (
            read("data/global/excel/levels.txt"),
            read("data/global/excel/monstats.txt"),
            read("data/global/excel/monstats2.txt"),
            read("data/hd/character/monsters.json"),
        ) else {
            return Self::default();
        };
        let exists = |rel: &str| {
            d2r_assets::gamefiles::active().is_some_and(|g| g.contains(rel)) || legacy.join(rel).is_file()
        };
        let monsounds_s = read("data/global/excel/monsounds.txt")
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let level_slots = parse_level_critters(&String::from_utf8_lossy(&levels_b));
        let mut specs = parse_critter_specs_with_sounds(
            &String::from_utf8_lossy(&ms_b),
            &String::from_utf8_lossy(&ms2_b),
            &String::from_utf8_lossy(&mj_b),
            &monsounds_s,
            &exists,
        );
        for sp in specs.values_mut() {
            let tl_path = format!("{}/animation/combined.timelines", sp.entity_path.trim_end_matches(".json"));
            if let Some(tl_bytes) = read(&tl_path) {
                if sp.trampleable() {
                    sp.squish_decal_vfx = parse_critter_squish_vfx(&tl_bytes);
                }
                sp.clip_cues = parse_clip_cues(&tl_bytes);
            }
            if let Some(sm) = read(&sp.entity_path).and_then(|b| parse_state_machine_path(&b)).and_then(|p| read(&p)) {
                sp.mode_clips = parse_state_clips(&sm);
            }
        }
        Self::from_tables(seed, plan_levels, &level_slots, specs)
    }

    pub fn from_tables(
        seed: u32,
        plan_levels: &[(String, [i64; 4])],
        level_slots: &BTreeMap<String, Vec<LevelCritterSlot>>,
        specs: BTreeMap<String, CritterSpec>,
    ) -> Self {
        let mut critters = Vec::new();
        let mut next_id = 1u32;
        'levels: for (level_name, [lx, lz, lw, lh]) in plan_levels {
            let Some(slots) = level_slots.get(&norm_level_key(level_name)) else { continue };
            if *lw <= 0 || *lh <= 0 {
                continue;
            }
            let mut rz = *lz;
            while rz < lz + lh {
                let rh = (lz + lh - rz).min(ROOM_TILES);
                let mut rx = *lx;
                while rx < lx + lw {
                    let rw = (lx + lw - rx).min(ROOM_TILES);
                    let min_x = rx as f32 * TILE_HD;
                    let max_x = (rx + rw) as f32 * TILE_HD;
                    let min_z = rz as f32 * TILE_HD;
                    let max_z = (rz + rh) as f32 * TILE_HD;
                    for (slot_idx, slot) in slots.iter().enumerate() {
                        let Some(spec) = specs.get(&slot.monstats) else { continue };
                        let mut rng = hash_room(seed, level_name, rx, rz, slot_idx);
                        if (splitmix64(&mut rng) % 100) >= u64::from(slot.pct) {
                            continue;
                        }
                        let span = spec.max_grp.saturating_sub(spec.min_grp);
                        let mut count = spec.min_grp + if span > 0 { roll(&mut rng, span) } else { 0 };
                        if slot.amt > 0 {
                            count *= slot.amt;
                        }
                        for _ in 0..count {
                            if critters.len() >= MAX_PLAN_CRITTERS {
                                break 'levels;
                            }
                            let x = min_x + rand_f32(&mut rng) * (max_x - min_x);
                            let z = min_z + rand_f32(&mut rng) * (max_z - min_z);
                            let facing = rand_f32(&mut rng) * std::f32::consts::TAU;
                            let crng = splitmix64(&mut rng);
                            critters.push(CritterInstance {
                                id: next_id,
                                monstats: slot.monstats.clone(),
                                room_hd: [min_x, min_z, max_x, max_z],
                                pos: [x, z],
                                facing,
                                placed: false,
                                retired: false,
                                probe_idx: 0,
                                rng: crng,
                                town: slot.town,
                                ai_timer: 0,
                                ai_flag: false,
                                velocity_pct: SPAWN_VELOCITY_PCT,
                                mode: CritterMode::Neutral,
                                clip_t: 0.0,
                                sfx_frame: 0,
                                neutral_frame: 0,
                            });
                            next_id = next_id.saturating_add(1);
                        }
                    }
                    rx += ROOM_TILES;
                }
                rz += ROOM_TILES;
            }
        }
        if !critters.is_empty() {
            let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
            for c in &critters {
                *counts.entry(c.monstats.as_str()).or_default() += 1;
            }
            println!(
                "world ambient_critters planned {} critters across {} level(s): {:?} (D2R_AMBIENT_CRITTERS=0 off)",
                critters.len(),
                plan_levels.len(),
                counts
            );
        }
        Self {
            specs,
            critters,
            neutral_rng: u64::from(seed) ^ 0x5EED_C417_7E25,
            ..Default::default()
        }
    }

    pub fn count(&self) -> usize {
        self.critters.len()
    }

    /// Requests critter kinds on demand, steps active critters near `focus`, and stages ready
    /// critters into `store` (after server units + shapeshift).
    pub fn frame(
        &mut self,
        focus: [f32; 2],
        dt: f32,
        floor: &dyn Fn(f32, f32) -> Option<f32>,
        walkable: &dyn Fn(f32, f32) -> bool,
        mut cows: Option<&mut Cows>,
        store: &mut ExternalUnits,
    ) {
        if self.critters.is_empty() {
            return;
        }
        if let Ok(mut f) = FOCUS.lock() {
            *f = focus;
        }
        let dt = dt.clamp(0.0, 0.1);
        self.frame_acc += dt;
        let mut frames = 0u32;
        while self.frame_acc >= FRAME_S && frames < MAX_FRAMES_PER_STEP {
            self.frame_acc -= FRAME_S;
            frames += 1;
        }
        if self.frame_acc >= FRAME_S {
            self.frame_acc = 0.0;
        }
        let bug_flight = flight_enabled();
        let base_frame = self.frame_no;
        self.frame_no += i64::from(frames);

        let r2_max = ACTIVE_RADIUS_HD * ACTIVE_RADIUS_HD;
        let mut active: Vec<(f32, usize)> = self
            .critters
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.retired)
            .filter_map(|(i, c)| {
                let dx = c.pos[0] - focus[0];
                let dz = c.pos[1] - focus[1];
                let d2 = dx * dx + dz * dz;
                (d2 <= r2_max).then_some((d2, i))
            })
            .collect();
        active.sort_by(|a, b| a.0.total_cmp(&b.0));
        active.truncate(MAX_ACTIVE_CRITTERS);

        let mut ready_kinds: BTreeMap<String, bool> = BTreeMap::new();
        if let Some(c_ref) = cows.as_deref_mut() {
            for &(_, idx) in &active {
                let mon = &self.critters[idx].monstats;
                if ready_kinds.contains_key(mon) {
                    continue;
                }
                let Some(spec) = self.specs.get(mon) else { continue };
                let state = c_ref.request_resolved_kind(&spec.monstats, &spec.entity_path);
                let is_ready = state == KindState::Ready;
                if self.logged_kinds.insert(mon.clone()) {
                    match &state {
                        KindState::Ready | KindState::Loading => {
                            println!("world ambient_critters kind {mon} ({}) requested", spec.entity_path);
                        }
                        KindState::Withheld(why) => {
                            println!("world ambient_critters kind {mon} WITHHELD ({why})");
                        }
                    }
                }
                ready_kinds.insert(mon.clone(), is_ready);
            }
        }
        let cows: Option<&Cows> = cows.as_deref();
        // ui-critter: the length of the clip the mode draws (the state machine binding, `drawn_clip_override`),
        // else the mode's own clip when the kind did not load the bound one.
        let clip_len = |spec: &CritterSpec, clip: &str| -> f32 {
            let bound = spec.bound_clip(clip);
            cows.and_then(|c| c.clip_seconds(&spec.monstats, bound).or_else(|| c.clip_seconds(&spec.monstats, clip)))
                .filter(|d| d.is_finite() && *d > 0.005)
                .or_else(|| spec.clip_cues.get(bound).map(|c| c.duration).filter(|d| *d > 0.005))
                .unwrap_or(0.0)
        };

        let Self { specs, critters, logged_trample, neutral_last, neutral_gap, neutral_rng, .. } = self;
        let hero_sub = subtile(focus);
        let mut nearest_trample: Option<(f32, String, [f32; 2])> = None;
        // ui-critter probe (`CritterProbe`): the critters staged this frame and the clip each draws.
        let mut staged: Vec<(u32, Option<&'static str>)> = Vec::new();

        for (_, idx) in active {
            let c = &mut critters[idx];
            let Some(spec) = specs.get(&c.monstats) else { continue };

            // Lazy ground & walkability placement once the room's terrain is resident.
            if !c.placed {
                let mut found = None;
                let mut any_floor = false;
                while c.probe_idx < 10 {
                    let (px, pz) = if c.probe_idx == 0 {
                        (c.pos[0], c.pos[1])
                    } else {
                        (
                            c.room_hd[0] + rand_f32(&mut c.rng) * (c.room_hd[2] - c.room_hd[0]),
                            c.room_hd[1] + rand_f32(&mut c.rng) * (c.room_hd[3] - c.room_hd[1]),
                        )
                    };
                    if floor(px, pz).is_some() {
                        any_floor = true;
                        if spec.flying || walkable(px, pz) {
                            found = Some([px, pz]);
                            break;
                        }
                        c.probe_idx += 1;
                    } else {
                        // Room terrain not resident yet; wait for streaming instead of burning probes.
                        break;
                    }
                }
                if let Some(p) = found {
                    c.pos = p;
                    c.placed = true;
                } else if any_floor && c.probe_idx >= 10 {
                    c.retired = true;
                    continue;
                } else {
                    continue;
                }
            }

            // AI and the neutral sound rule, once per game frame.
            for k in 0..frames {
                let now = base_frame + i64::from(k) + 1;
                match c.think(spec, focus, walkable, bug_flight) {
                    AiEvent::Nothing => {}
                    AiEvent::Skill1 => {
                        if let Some(snd) = spec.skill1_sound.as_deref() {
                            queue_sound(snd, c.pos);
                            c.sfx_frame = now;
                        }
                    }
                    AiEvent::Death => {
                        c.mode = if spec.has_death {
                            CritterMode::Death { t: 0.0, duration: clip_len(spec, "death").max(0.0), staged_end: false }
                        } else {
                            CritterMode::Dead
                        };
                        c.clip_t = 0.0;
                        if let Some(snd) = spec.death_sound.as_deref() {
                            queue_sound(snd, c.pos);
                            c.sfx_frame = now;
                        }
                        if let (Some(vfx), Some(y)) = (spec.squish_decal_vfx.as_deref(), floor(c.pos[0], c.pos[1])) {
                            queue_splatter(vfx, crate::unit_ray::feet(c.pos, y), c.facing);
                        }
                        if logged_trample.insert(c.monstats.clone()) {
                            println!(
                                "world ambient_critters trampled {} at [{:.1}, {:.1}] (has_death={}, sound={:?}, decal={:?})",
                                c.monstats, c.pos[0], c.pos[1], spec.has_death, spec.death_sound, spec.squish_decal_vfx
                            );
                        }
                        break;
                    }
                    AiEvent::Removed => break,
                }
                if let Some(snd) = spec.neutral_sound.as_deref()
                    && matches!(c.mode, CritterMode::Neutral | CritterMode::Walk { .. })
                    && now - *neutral_last >= *neutral_gap
                    && now - c.sfx_frame >= i64::from(spec.neu_time)
                    && now - c.neutral_frame >= i64::from(spec.neu_time)
                    && !c.town
                {
                    let own = subtile(c.pos);
                    if on_screen([own[0] - hero_sub[0], own[1] - hero_sub[1]]) && roll(neutral_rng, 15) == 0 {
                        queue_sound(snd, c.pos);
                        c.neutral_frame = now;
                        *neutral_last = now;
                        *neutral_gap = 30 + i64::from(roll(neutral_rng, 61));
                    }
                }
            }
            if c.retired {
                store.remove(critter_key(c.id));
                continue;
            }

            // Continuous movement, clip time and clip cues.
            let rate = c.velocity_pct.max(MIN_VELOCITY_PCT) as f32 / 100.0;
            let clip_dt = match c.mode {
                CritterMode::Walk { .. } | CritterMode::Skill1 { .. } => dt * rate,
                _ => dt,
            };
            if let CritterMode::Walk { dst } | CritterMode::Skill1 { dst, .. } = c.mode {
                let speed = spec.velocity * HD_PER_S_PER_VELOCITY * rate;
                let vx = dst[0] - c.pos[0];
                let vz = dst[1] - c.pos[1];
                let dist = (vx * vx + vz * vz).sqrt();
                let step = speed * dt;
                let mut arrived = false;
                if dist <= step.max(1e-3) {
                    if floor(dst[0], dst[1]).is_some() && (spec.flying || walkable(dst[0], dst[1])) {
                        c.pos = dst;
                    }
                    arrived = true;
                } else {
                    let nx = c.pos[0] + vx / dist * step;
                    let nz = c.pos[1] + vz / dist * step;
                    if floor(nx, nz).is_some() && (spec.flying || walkable(nx, nz)) {
                        c.pos = [nx, nz];
                    } else {
                        arrived = true;
                    }
                }
                if arrived {
                    if matches!(c.mode, CritterMode::Walk { .. }) {
                        c.mode = CritterMode::Neutral;
                        c.clip_t = 0.0;
                    } else if let CritterMode::Skill1 { arrived: a, .. } = &mut c.mode {
                        *a = true;
                    }
                }
            }
            let prev_t = c.clip_t;
            match &mut c.mode {
                CritterMode::Dead => {}
                CritterMode::Death { t, duration, staged_end } => {
                    *t += dt;
                    if *t >= *duration {
                        if *staged_end {
                            c.mode = CritterMode::Dead;
                        } else {
                            // Stage at least one frame at `t = duration` even on low FPS (`dt > duration`)
                            // so `monfx` always crosses short 0.01..0.033s critter squish VFX timestamps.
                            *t = *duration;
                            *staged_end = true;
                        }
                    }
                }
                _ => c.clip_t += clip_dt,
            }
            if !matches!(c.mode, CritterMode::Death { .. } | CritterMode::Dead) {
                let clip = spec.bound_clip(c.mode.clip());
                if let Some(cues) = spec.clip_cues.get(clip) {
                    for snd in crossed_cues(cues, prev_t, c.clip_t, true) {
                        queue_sound(snd, c.pos);
                    }
                }
            }
            if let CritterMode::Skill1 { arrived: true, .. } = c.mode {
                let len = clip_len(spec, "skill1");
                let cycle_done = len <= 0.0 || (c.clip_t / len).floor() > (prev_t / len).floor() || c.clip_t <= prev_t;
                if cycle_done {
                    c.mode = CritterMode::Neutral;
                    c.clip_t = 0.0;
                }
            }

            let hero_dist = ((c.pos[0] - focus[0]).powi(2) + (c.pos[1] - focus[1]).powi(2)).sqrt();
            if spec.trampleable() && !matches!(c.mode, CritterMode::Death { .. } | CritterMode::Dead) {
                if nearest_trample.as_ref().is_none_or(|(best_d, _, _)| hero_dist < *best_d) {
                    nearest_trample = Some((hero_dist, c.monstats.clone(), c.pos));
                }
            }

            if !ready_kinds.get(&c.monstats).copied().unwrap_or(false) {
                continue;
            }
            let Some(y) = floor(c.pos[0], c.pos[1]) else { continue };
            let pos = crate::unit_ray::feet(c.pos, y);
            let (mode, clip_t, life) = match c.mode {
                CritterMode::Neutral => (UnitMode::Neutral, c.clip_t, 1.0),
                CritterMode::Walk { .. } => (UnitMode::Walk, c.clip_t, 1.0),
                CritterMode::Skill1 { .. } => {
                    let len = clip_len(spec, "skill1");
                    (UnitMode::Skill1, if len > 0.0 { c.clip_t.rem_euclid(len) } else { c.clip_t }, 1.0)
                }
                CritterMode::Death { t, duration, .. } => (UnitMode::Death, t.min(duration), 0.0),
                CritterMode::Dead => {
                    if spec.has_dead {
                        (UnitMode::Dead, 0.0, 0.0)
                    } else {
                        (UnitMode::Death, 10.0, 0.0)
                    }
                }
            };
            let drawn_clip = (drawn_clip_on() && !matches!(c.mode, CritterMode::Death { .. } | CritterMode::Dead)).then(|| spec.drawn_clip_override(c.mode.clip())).flatten();
            store.set_clip(critter_key(c.id), drawn_clip);
            staged.push((c.id, drawn_clip));
            store.set(
                critter_key(c.id),
                ExternalUnit {
                    monstats: c.monstats.clone(),
                    pos,
                    facing: Some(c.facing),
                    mode,
                    clip_t,
                    life,
                    rh: None,
                    sh: None,
                    ghostly_mode: None,
                    parts: None,
                    color_shift: None,
                },
            );
        }
        if let Ok(mut g) = NEAREST_TRAMPLEABLE.lock() {
            *g = nearest_trample.map(|(_, m, p)| (m, p));
        }
        if let Some(rows) = PROBE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            rows.clear();
            rows.extend(critters.iter().filter(|c| !c.retired).map(|c| {
                let staged = staged.iter().find(|s| s.0 == c.id);
                CritterProbe { id: c.id, monstats: c.monstats.clone(), pos: c.pos, placed: c.placed, mode: c.mode.clip(), drawn: staged.and_then(|s| s.1), staged: staged.is_some() }
            }));
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes the tests that drain the shared cue queue.
    static CUE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    const LEVELS: &str = "Name\t*StringName\tLevelName\tcmon1\tcmon2\tcmon3\tcmon4\tcpct1\tcpct2\tcpct3\tcpct4\tcamt1\tcamt2\tcamt3\tcamt4\n\
Act 1 - Town\tRogue Encampment\tRogue Encampment\tchicken\t\t\t\t100\t\t\t\t\t\t\t\n\
Act 1 - Cave 1\tDen of Evil\tDen of Evil\trat\tbat\t\t\t100\t100\t\t\t\t\t\t\n\
Act 2 - Town\tLut Gholein\tLut Gholein\tbug\tbat\t\t\t100\t100\t\t\t\t\t\t\n\
Act 3 - Jungle 1\tSpider Forest\tSpider Forest\tsnake\tparrot\t\t\t100\t100\t\t\t\t2\t\t\n\
Act 5 - Siege 1\tBloody Foothills\tBloody Foothills\tbunny\t\t\t\t100\t\t\t\t\t\t\t\n";
    const MONSTATS: &str = "Id\tMonStatsEx\tVelocity\tflying\tkillable\tMonSound\tMinGrp\tMaxGrp\n\
chicken\tchicken\t2\t\t\tchicken\t3\t3\n\
rat\trat\t5\t\t1\trat\t4\t4\n\
bat\tbat\t7\t\t\tbat\t1\t3\n\
bug\tbug\t2\t\t1\t\t3\t3\n\
snake\tsnake\t2\t\t1\t\t1\t1\n\
parrot\tparrot\t5\t1\t1\t\t1\t1\n\
bunny\tbunny\t2\t\t\tbunny\t3\t3\n";
    const MONSTATS2: &str = "Id\tcritter\tmDT\tmDD\tmS1\n\
chicken\t1\t0\t0\t1\n\
rat\t1\t1\t1\t0\n\
bat\t0\t0\t0\t0\n\
bug\t1\t0\t1\t1\n\
snake\t1\t1\t1\t0\n\
parrot\t1\t0\t0\t0\n\
bunny\t1\t1\t1\t1\n";
    const MONSOUNDS: &str = "Id\tDeathSound\tNeutral\tNeuTime\tSkill1\n\
chicken\t\t\t\tcreature_chicken_1\n\
rat\tcreature_rat_1\t\t\t\n\
bat\t\tcreature_bat_1\t600\t\n\
bunny\tcreature_rat_1\t\t\t\n";
    const MONSTERS: &str =
        r#"{"chicken":"chicken","rat":"rat","bat":"bat","bug":"bug","snake":"snake","parrot":"parrot","bunny":"bunny"}"#;
    const RAT_TIMELINES: &str = r#"{"timelines":{
        "death":{"duration":0.03333334,"animationEvents":[{"type":"SpawnVFX","eventTimestamp":0.01,"eventParams":[{"parameterName":"filename","value":"data/hd/vfx/particles/character/enemy/rat/death/vfx_critter_death_blood_squish.particles"}]}]},
        "neutral":{"duration":0.9666667,"animationEvents":[]},
        "walk":{"duration":0.4,"animationEvents":[
            {"type":"PlaySoundById","eventTimestamp":0.0,"eventParams":[{"parameterName":"id","value":"creature_tiny_scurry_hd2"},{"parameterName":"volume","value":-1}]},
            {"type":"PlaySoundById","eventTimestamp":0.233333349,"eventParams":[{"parameterName":"id","value":"creature_tiny_scurry_hd2"}]}]}}}"#;

    fn specs() -> BTreeMap<String, CritterSpec> {
        let mut specs = parse_critter_specs_with_sounds(MONSTATS, MONSTATS2, MONSTERS, MONSOUNDS, &|_| true);
        let rat = specs.get_mut("rat").unwrap();
        rat.clip_cues = parse_clip_cues(RAT_TIMELINES.as_bytes());
        rat.squish_decal_vfx = parse_critter_squish_vfx(RAT_TIMELINES.as_bytes());
        specs.get_mut("chicken").unwrap().clip_cues.insert(
            "skill1".into(),
            ClipCues { duration: 0.4666667, sounds: Vec::new() },
        );
        specs
    }

    fn population(level: &str) -> AmbientCritters {
        AmbientCritters::from_tables(7, &[(level.into(), [0, 0, 8, 8])], &parse_level_critters(LEVELS), specs())
    }

    /// A population holding a single `mon` at `pos`.
    fn one(level: &str, mon: &str, pos: [f32; 2]) -> AmbientCritters {
        let mut pop = population(level);
        pop.critters.retain(|c| c.monstats == mon);
        pop.critters.truncate(1);
        assert_eq!(pop.critters.len(), 1, "{mon} in {level}");
        pop.critters[0].pos = pos;
        pop
    }

    fn step(pop: &mut AmbientCritters, hero: [f32; 2], frames: usize, store: &mut ExternalUnits) {
        for _ in 0..frames {
            pop.frame(hero, FRAME_S, &|_, _| Some(0.0), &|_, _| true, None, store);
        }
    }

    fn cues() -> Vec<String> {
        take_sounds().into_iter().map(|(s, _)| s).collect()
    }

    #[test]
    fn critter_keys_never_collide_with_server_or_shapeshift_keys() {
        let k = critter_key(42);
        assert!(is_critter_key(k));
        assert!(!is_critter_key(server_key(1, 42).unwrap()));
        assert!(!is_critter_key(crate::shapeshift::shape_key(42)));
    }

    #[test]
    fn parses_levels_monsounds_and_specs() {
        let slots = parse_level_critters(LEVELS);
        let town = &slots["act 1 - town"];
        assert_eq!(town, &slots["rogue encampment"]);
        assert_eq!(town[0], LevelCritterSlot { monstats: "chicken".into(), pct: 100, amt: 0, town: true });
        assert!(!slots["den of evil"][0].town);
        assert_eq!(slots["spider forest"][1].amt, 2);

        let ms = parse_monsounds(MONSOUNDS);
        assert_eq!(ms["bat"], MonSound { death: None, neutral: Some("creature_bat_1".into()), neu_time: 600, skill1: None });
        assert_eq!(ms["chicken"].skill1.as_deref(), Some("creature_chicken_1"));

        let s = specs();
        let chicken = &s["chicken"];
        assert_eq!(chicken.ai, CritterAi::Skitter);
        assert!(chicken.has_s1 && !chicken.trampleable() && !chicken.flying);
        assert_eq!(chicken.skill1_sound.as_deref(), Some("creature_chicken_1"));
        assert_eq!((chicken.velocity, chicken.min_grp, chicken.max_grp), (2.0, 3, 3));
        let bug = &s["bug"];
        assert_eq!(bug.ai, CritterAi::Skitter);
        assert!(bug.has_s1 && bug.skill1_sound.is_none() && bug.death_sound.is_none(), "bug has no MonSound row");
        assert_eq!(s["rat"].ai, CritterAi::Scurry);
        assert!(s["rat"].trampleable());
        assert_eq!(s["rat"].death_sound.as_deref(), Some("creature_rat_1"));
        assert_eq!(s["rat"].squish_decal_vfx.as_deref(), Some("data/hd/vfx/particles/character/enemy/rat/death/vfx_critter_death_blood_squish.particles"));
        assert_eq!((s["bat"].ai, s["bat"].flying, s["bat"].neu_time), (CritterAi::Bat, true, 600));
        assert_eq!(s["bat"].neutral_sound.as_deref(), Some("creature_bat_1"));
        assert_eq!((s["bat"].min_grp, s["bat"].max_grp), (1, 3));
        assert_eq!((s["parrot"].ai, s["parrot"].flying), (CritterAi::FlyBy, true));
        assert_eq!(s["snake"].ai, CritterAi::Snake);
        assert_eq!(s["bunny"].ai, CritterAi::Bunny);
        assert!(s["bunny"].trampleable());
    }

    #[test]
    fn rooms_spawn_monstats_groups_times_camt() {
        let count = |pop: &AmbientCritters, mon: &str| pop.critters.iter().filter(|c| c.monstats == mon).count();
        let town = population("Act 1 - Town");
        assert_eq!(count(&town, "chicken"), 3);
        assert!(town.critters.iter().all(|c| c.town && c.velocity_pct == 75 && c.mode == CritterMode::Neutral));
        let den = population("Act 1 - Cave 1");
        assert_eq!(count(&den, "rat"), 4);
        let bats = count(&den, "bat");
        assert!((1..=2).contains(&bats), "MinGrp + rand(MaxGrp - MinGrp): {bats}");
        let jungle = population("Act 3 - Jungle 1");
        assert_eq!((count(&jungle, "snake"), count(&jungle, "parrot")), (1, 2), "camt 2 doubles the parrot group");
        for c in &jungle.critters {
            assert!(c.pos[0] >= 0.0 && c.pos[0] <= 80.0 && c.pos[1] >= 0.0 && c.pos[1] <= 80.0);
        }
    }

    #[test]
    fn distances_footprint_and_screen_radius() {
        assert_eq!(hero_distance([20, 20], [20, 20]), 0);
        assert_eq!(hero_distance([20, 20], [21, 21]), 0);
        assert_eq!(hero_distance([20, 20], [22, 20]), 1);
        assert_eq!(hero_distance([20, 20], [25, 20]), 4);
        assert_eq!(hero_distance([20, 20], [23, 23]), 3);
        assert_eq!(hero_distance([0, 0], [-11, 5]), 12);
        assert!(hero_footprint_covers([20, 20], [21, 20]));
        assert!(hero_footprint_covers([20, 20], [20, 19]));
        assert!(!hero_footprint_covers([20, 20], [21, 21]));
        assert_eq!(subtile([41.0, -0.5]), [20, -1]);
        assert!(on_screen([20, -20]), "640 px across");
        assert!(!on_screen([22, -22]), "704 px across");
        assert!(on_screen([21, 21]), "336 px down counts double");
        assert!(!on_screen([22, 22]));
    }

    #[test]
    fn clip_cues_parse_and_fire_across_loops() {
        let cues = parse_clip_cues(RAT_TIMELINES.as_bytes());
        let walk = &cues["walk"];
        assert!((walk.duration - 0.4).abs() < 1e-6);
        assert_eq!(walk.sounds.len(), 2);
        assert_eq!(walk.sounds[0], (0.0, "creature_tiny_scurry_hd2".to_owned()));
        assert!(cues["neutral"].sounds.is_empty());
        assert_eq!(crossed_cues(walk, 0.0, 0.01, true), ["creature_tiny_scurry_hd2"]);
        assert!(crossed_cues(walk, 0.01, 0.2, true).is_empty());
        assert_eq!(crossed_cues(walk, 0.2, 0.3, true).len(), 1);
        assert_eq!(crossed_cues(walk, 0.35, 0.45, true).len(), 1, "the 0.0 cue again at the loop");
        assert_eq!(crossed_cues(walk, 0.0, 1.19, true).len(), 6);
        assert!(crossed_cues(walk, 0.5, 0.6, false).is_empty());
    }

    /// ui-critter: the renderer's clip for a mode follows the state machine binding (the bug's `Skill1` state plays
    /// `run`); a state bound to its own clip, a mode without a state and the death clips draw the mode's clip.
    #[test]
    fn drawn_clip_follows_the_state_machine_binding() {
        let mut bug = specs().remove("bug").unwrap();
        assert_eq!(bug.drawn_clip_override("skill1"), None, "no state machine read: the mode's clip");
        bug.mode_clips = parse_state_clips(br#"{"states":[
            {"name":"S8","_name":"Skill1","modeId":8,"animationBindings":{"hth":["run"]}},
            {"name":"S2","_name":"Walk","modeId":2,"animationBindings":{"hth":["walk"]}},
            {"name":"State_Death","modeId":0,"animationBindings":{"hth":["death"]}}]}"#);
        assert_eq!(bug.drawn_clip_override("skill1"), Some("run"));
        assert_eq!(bug.drawn_clip_override("walk"), None);
        assert_eq!(bug.drawn_clip_override("death"), None);
        assert_eq!(bug.drawn_clip_override("neutral"), None);
        let again = bug.drawn_clip_override("skill1").unwrap();
        assert!(std::ptr::eq(again, bug.drawn_clip_override("skill1").unwrap()), "one static name per clip");
    }

    #[test]
    fn critter_flight_only_trimmed_zero_disables() {
        assert!(flight_setting(None));
        for value in ["", " ", "1", "00", "0.0", "false", "off"] {
            assert!(flight_setting(Some(value)), "{value:?}");
        }
        for value in ["0", " \t0\r\n"] {
            assert!(!flight_setting(Some(value)), "{value:?}");
        }
    }

    #[test]
    fn critter_flight_bug_flee_mode_target_and_cues() {
        let _g = CUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let hero = [45.0, 41.0];
        let flap = "creature_beetle_flaps_hd2";
        let scurry = "creature_beetle_scurry_hd2";
        let _ = cues();
        for blocked in [false, true] {
            let mut first_path = None;
            for flight in [true, false] {
                let mut pop = one("Act 2 - Town", "bug", [41.0, 41.0]);
                let spec = pop.specs.get_mut("bug").unwrap();
                spec.mode_clips.insert("skill1".into(), "run".into());
                for (clip, cue) in [("run", flap), ("walk", scurry)] {
                    spec.clip_cues.insert(clip.into(), ClipCues { duration: 0.4, sounds: vec![(0.0, cue.into())] });
                }
                let c = &mut pop.critters[0];
                let event = c.think(spec, hero, &|_, _| !blocked, flight);
                assert_eq!(c.velocity_pct, 120);
                assert_eq!(event, if flight { AiEvent::Skill1 } else { AiEvent::Nothing });
                let dst = match (flight, c.mode) {
                    (true, CritterMode::Skill1 { dst, arrived: false }) | (false, CritterMode::Walk { dst }) => dst,
                    _ => panic!("flight={flight} blocked={blocked} mode={:?}", c.mode),
                };
                if blocked {
                    assert_eq!([(dst[0] - 41.0).abs(), (dst[1] - 41.0).abs()], [8.0, 8.0]);
                } else {
                    assert_eq!(dst, [33.0, 41.0]);
                }
                assert_eq!(*first_path.get_or_insert((dst, c.rng)), (dst, c.rng));
                assert_eq!(spec.bound_clip(c.mode.clip()), if flight { "run" } else { "walk" });
                // The moving bug keeps its chosen mode as the first frame advances the bound clip.
                step(&mut pop, hero, 1, &mut ExternalUnits::default());
                assert_eq!(cues(), [if flight { flap } else { scurry }]);
            }
        }
    }

    #[test]
    fn critter_flight_preserves_chicken_and_missing_s1() {
        let hero = [45.0, 41.0];
        let dst = [33.0, 41.0];
        for flight in [false, true] {
            let mut chicken = one("Act 1 - Town", "chicken", [41.0, 41.0]);
            let spec = &chicken.specs["chicken"];
            let c = &mut chicken.critters[0];
            assert_eq!(c.think(spec, hero, &|_, _| true, flight), AiEvent::Skill1);
            assert_eq!(c.mode, CritterMode::Skill1 { dst, arrived: false });
            assert_eq!(spec.skill1_sound.as_deref(), Some("creature_chicken_1"));
            assert_eq!(c.think(spec, hero, &|_, _| true, flight), AiEvent::Nothing);

            let mut bug = one("Act 2 - Town", "bug", [41.0, 41.0]);
            let spec = bug.specs.get_mut("bug").unwrap();
            spec.has_s1 = false;
            let c = &mut bug.critters[0];
            assert_eq!(c.think(spec, hero, &|_, _| true, flight), AiEvent::Nothing);
            assert_eq!(c.mode, CritterMode::Walk { dst });
        }
    }

    #[test]
    fn chicken_flees_in_s1_with_one_cluck() {
        let _g = CUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = ExternalUnits::default();
        let mut pop = one("Act 1 - Town", "chicken", [41.0, 41.0]);
        let _ = cues();
        // Hero two sub-tiles east: distance 1.
        step(&mut pop, [45.0, 41.0], 1, &mut store);
        let c = &pop.critters[0];
        assert!(matches!(c.mode, CritterMode::Skill1 { dst, arrived: false } if dst == [33.0, 41.0]), "{:?}", c.mode);
        assert_eq!(c.velocity_pct, 120);
        let moved = 41.0 - c.pos[0];
        assert!((moved - 2.0 * HD_PER_S_PER_VELOCITY * 1.2 * FRAME_S).abs() < 1e-4, "{moved}");
        assert_eq!(cues(), ["creature_chicken_1"]);
        // 8 HD at 5.625 HD/s, then the clip cycle completes.
        let mut frames = 1;
        while matches!(pop.critters[0].mode, CritterMode::Skill1 { .. }) && frames < 200 {
            step(&mut pop, [45.0, 41.0], 1, &mut store);
            frames += 1;
        }
        assert!((36..=48).contains(&frames), "S1 lasted {frames} frames");
        assert_eq!(pop.critters[0].pos, [33.0, 41.0]);
        // The hero walks off: no further cluck.
        step(&mut pop, [125.0, 41.0], 100, &mut store);
        assert!(!cues().iter().any(|s| s == "creature_chicken_1"));
        assert!(!matches!(pop.critters[0].mode, CritterMode::Skill1 { .. }));
        // Approach again: once the chicken thinks, a new S1 clucks again.
        for _ in 0..240 {
            let at = pop.critters[0].pos;
            step(&mut pop, [at[0] + 2.0, at[1]], 1, &mut store);
            if matches!(pop.critters[0].mode, CritterMode::Skill1 { .. }) {
                break;
            }
        }
        assert!(matches!(pop.critters[0].mode, CritterMode::Skill1 { .. }), "{:?}", pop.critters[0].mode);
        assert_eq!(cues().iter().filter(|s| *s == "creature_chicken_1").count(), 1);
    }

    #[test]
    fn chicken_idles_far_away_and_pecks_around_nearby() {
        let _g = CUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = ExternalUnits::default();
        let mut pop = one("Act 1 - Town", "chicken", [41.0, 41.0]);
        // 39 sub-tiles away: wait 24 frames, neutral.
        step(&mut pop, [121.0, 41.0], 1, &mut store);
        assert_eq!((pop.critters[0].ai_timer, pop.critters[0].mode), (24, CritterMode::Neutral));
        step(&mut pop, [121.0, 41.0], 24, &mut store);
        assert_eq!(pop.critters[0].ai_timer, 0);
        step(&mut pop, [121.0, 41.0], 1, &mut store);
        assert_eq!(pop.critters[0].ai_timer, 24);
        // 10 away: 30% a ±2 diagonal walk at the spawn velocity, else wait 5 frames.
        let (mut walks, mut waits) = (0, 0);
        for seed in 0..60u64 {
            let mut p = one("Act 1 - Town", "chicken", [41.0, 41.0]);
            p.critters[0].rng = seed.wrapping_mul(0x9E37_79B9);
            step(&mut p, [63.0, 41.0], 1, &mut store);
            let c = &p.critters[0];
            match c.mode {
                CritterMode::Walk { dst } => {
                    assert_eq!(((dst[0] - 41.0).abs(), (dst[1] - 41.0).abs()), (4.0, 4.0));
                    assert_eq!(c.velocity_pct, 75);
                    walks += 1;
                }
                CritterMode::Neutral => {
                    assert_eq!(c.ai_timer, 5);
                    waits += 1;
                }
                m => panic!("{m:?}"),
            }
        }
        assert!(walks > 5 && waits > walks, "walks {walks} waits {waits}");
        let _ = cues();
    }

    #[test]
    fn rats_trample_only_when_thinking_and_flee_walking() {
        let _g = CUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = ExternalUnits::default();
        // Waiting rat: the hero on its sub-tile does not kill it until its timer runs out.
        let mut pop = one("Act 1 - Cave 1", "rat", [41.0, 41.0]);
        pop.critters[0].ai_timer = 10;
        let _ = cues();
        step(&mut pop, [41.5, 41.5], 10, &mut store);
        assert_eq!(pop.critters[0].mode, CritterMode::Neutral);
        step(&mut pop, [41.5, 41.5], 1, &mut store);
        assert!(matches!(pop.critters[0].mode, CritterMode::Death { .. } | CritterMode::Dead), "{:?}", pop.critters[0].mode);
        assert_eq!(cues(), ["creature_rat_1"]);
        let decals = take_splatters();
        assert!(decals.iter().any(|(p, _, _)| p.ends_with("vfx_critter_death_blood_squish.particles")), "{decals:?}");
        step(&mut pop, [41.5, 41.5], 5, &mut store);
        assert_eq!(pop.critters[0].mode, CritterMode::Dead);
        step(&mut pop, [41.5, 41.5], 20, &mut store);
        assert!(cues().is_empty(), "a dead rat stays silent");

        // Hero three sub-tiles east (distance 2): walk 6 away at 75%, scurry cues from the walk clip.
        let mut pop = one("Act 1 - Cave 1", "rat", [41.0, 41.0]);
        step(&mut pop, [47.0, 41.0], 1, &mut store);
        let c = &pop.critters[0];
        assert_eq!(c.mode, CritterMode::Walk { dst: [29.0, 41.0] });
        assert!((41.0 - c.pos[0] - 5.0 * HD_PER_S_PER_VELOCITY * 0.75 * FRAME_S).abs() < 1e-4);
        step(&mut pop, [47.0, 41.0], 9, &mut store);
        let scurries = cues().iter().filter(|s| *s == "creature_tiny_scurry_hd2").count();
        assert_eq!(scurries, 2, "walk cues at 0 and 0.233 s of a 0.4 s clip played at 75%");
    }

    #[test]
    fn snake_bunny_and_bat_rules() {
        let _g = CUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = ExternalUnits::default();
        let mut snake = one("Act 3 - Jungle 1", "snake", [41.0, 41.0]);
        step(&mut snake, [45.0, 41.0], 1, &mut store);
        assert_eq!(snake.critters[0].mode, CritterMode::Walk { dst: [33.0, 41.0] });
        let mut snake = one("Act 3 - Jungle 1", "snake", [41.0, 41.0]);
        step(&mut snake, [41.9, 40.1], 1, &mut store);
        assert!(matches!(snake.critters[0].mode, CritterMode::Death { .. } | CritterMode::Dead));

        let mut bunny = one("Act 5 - Siege 1", "bunny", [41.0, 41.0]);
        step(&mut bunny, [43.0, 41.0], 1, &mut store);
        assert!(matches!(bunny.critters[0].mode, CritterMode::Death { .. } | CritterMode::Dead), "inside the footprint");
        let mut bunny = one("Act 5 - Siege 1", "bunny", [41.0, 41.0]);
        step(&mut bunny, [43.0, 43.0], 1, &mut store);
        let c = &bunny.critters[0];
        assert_eq!((c.mode, c.velocity_pct), (CritterMode::Walk { dst: [29.0, 29.0] }, 120));

        let mut bat = one("Act 1 - Cave 1", "bat", [41.0, 41.0]);
        step(&mut bat, [45.0, 41.0], 1, &mut store);
        let c = &bat.critters[0];
        match c.mode {
            CritterMode::Walk { dst } => {
                assert_eq!(c.velocity_pct, 30);
                assert!(dst == [25.0, 41.0] || ((dst[0] - 41.0).abs(), (dst[1] - 41.0).abs()) == (24.0, 24.0), "{dst:?}");
            }
            m => panic!("{m:?}"),
        }
        let _ = cues();
    }

    #[test]
    fn bat_neutral_cry_follows_neutime_and_skips_town() {
        let _g = CUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = ExternalUnits::default();
        let run = |level: &str, store: &mut ExternalUnits| -> Vec<usize> {
            let mut bat = one(level, "bat", [41.0, 41.0]);
            bat.critters[0].ai_timer = i32::MAX;
            let _ = cues();
            let mut at = Vec::new();
            for f in 1..=2400 {
                step(&mut bat, [41.0, 41.0], 1, store);
                if cues().iter().any(|s| s == "creature_bat_1") {
                    at.push(f);
                }
            }
            at
        };
        let cave = run("Act 1 - Cave 1", &mut store);
        assert!(cave.len() >= 2, "{cave:?}");
        assert!(cave[0] >= 600, "{cave:?}");
        assert!(cave.windows(2).all(|w| w[1] - w[0] >= 600), "{cave:?}");
        assert!(run("Act 2 - Town", &mut store).is_empty(), "no neutral cries in town");
    }

    #[test]
    fn parrot_flies_past_then_vanishes_between_25_and_30() {
        let _g = CUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = ExternalUnits::default();
        let mut pop = one("Act 3 - Jungle 1", "parrot", [41.0, 41.0]);
        let hero = [61.0, 41.0];
        step(&mut pop, hero, 1, &mut store);
        let c = &pop.critters[0];
        assert!(c.ai_flag);
        let CritterMode::Walk { dst } = c.mode else { panic!("{:?}", c.mode) };
        let len = ((dst[0] - 41.0).powi(2) + (dst[1] - 41.0).powi(2)).sqrt();
        assert!((len - 180.0).abs() < 1e-3, "a 3x overshoot capped at 90 sub-tiles: {len}");
        // Beyond 30 the idle branch stops the flight; the bird hovers there.
        let mut frames = 0;
        while pop.critters[0].mode != CritterMode::Neutral && frames < 2000 {
            step(&mut pop, hero, 1, &mut store);
            frames += 1;
        }
        let own = subtile(pop.critters[0].pos);
        let stop = hero_distance(own, subtile(hero));
        assert!((31..=32).contains(&stop), "stopped on the first think beyond 30: {stop}");
        assert!(!pop.critters[0].retired);
        // Back within 25..30: gone on its next think.
        let hero = [(own[0] + 29) as f32 * HD_PER_SUBTILE + 1.0, own[1] as f32 * HD_PER_SUBTILE + 1.0];
        assert_eq!(hero_distance(own, subtile(hero)), 28);
        let mut frames = 0;
        while !pop.critters[0].retired && frames < 400 {
            step(&mut pop, hero, 1, &mut store);
            frames += 1;
        }
        assert!(pop.critters[0].retired, "{:?}", pop.critters[0].mode);
        assert!(store.get(critter_key(pop.critters[0].id)).is_none());
        let _ = cues();
    }

    #[test]
    #[ignore = "reads the installed game tables and timelines"]
    fn installed_critter_rules_and_cues() {
        let g = d2r_assets::gamefiles::require();
        let text = |rel: &str| String::from_utf8_lossy(&g.read(rel).unwrap()).into_owned();
        let levels = parse_level_critters(&text("data/global/excel/levels.txt"));
        let mut specs = parse_critter_specs_with_sounds(
            &text("data/global/excel/monstats.txt"),
            &text("data/global/excel/monstats2.txt"),
            &text("data/hd/character/monsters.json"),
            &text("data/global/excel/monsounds.txt"),
            &|p| g.contains(p),
        );
        for sp in specs.values_mut() {
            let tl = format!("{}/animation/combined.timelines", sp.entity_path.trim_end_matches(".json"));
            if let Ok(b) = g.read(&tl) {
                sp.clip_cues = parse_clip_cues(&b);
            }
            if let Some(sm) = g.read(&sp.entity_path).ok().and_then(|b| parse_state_machine_path(&b)).and_then(|p| g.read(&p).ok()) {
                sp.mode_clips = parse_state_clips(&sm);
            }
        }
        let sounds_txt = text("data/global/excel/sounds.txt");
        let sound_rows: std::collections::BTreeSet<String> =
            sounds_txt.lines().skip(1).filter_map(|l| l.split('\t').next()).map(|s| s.trim().to_owned()).collect();

        assert_eq!(levels["act 1 - town"][0], LevelCritterSlot { monstats: "chicken".into(), pct: 30, amt: 0, town: true });
        let chicken = &specs["chicken"];
        assert_eq!((chicken.ai, chicken.has_s1, chicken.min_grp, chicken.max_grp), (CritterAi::Skitter, true, 3, 3));
        assert_eq!(chicken.skill1_sound.as_deref(), Some("creature_chicken_1"));
        assert!(chicken.clip_cues.get("skill1").is_some_and(|c| c.duration > 0.1));
        assert_eq!((specs["bat"].neutral_sound.as_deref(), specs["bat"].neu_time), (Some("creature_bat_1"), 600));
        assert_eq!(specs["rat"].death_sound.as_deref(), Some("creature_rat_1"));
        assert!(specs["rat"].clip_cues["walk"].sounds.iter().any(|(_, s)| s == "creature_tiny_scurry_hd2"));
        assert!(specs["bug"].clip_cues["walk"].sounds.iter().any(|(_, s)| s == "creature_beetle_scurry_hd2"));
        let bug = &specs["bug"];
        assert_eq!(bug.bound_clip("skill1"), "run", "bug Skill1 state plays the run clip");
        assert!(bug.clip_cues[bug.bound_clip("skill1")].sounds.iter().any(|(_, s)| s == "creature_beetle_flaps_hd2"), "flying bug flaps: {:?}", bug.clip_cues.get("run"));
        assert_eq!(bug.bound_clip("walk"), "walk");
        assert_eq!(chicken.bound_clip("skill1"), "run", "chicken Skill1 state plays the run clip");
        let mut kinds: std::collections::BTreeSet<&str> = levels.values().flatten().map(|s| s.monstats.as_str()).collect();
        kinds.insert("maggot");
        let mut report = Vec::new();
        for k in &kinds {
            let sp = specs.get(*k).unwrap_or_else(|| panic!("no spec for level critter {k}"));
            for s in [&sp.death_sound, &sp.skill1_sound, &sp.neutral_sound].into_iter().flatten() {
                assert!(sound_rows.contains(s), "{k}: monsound {s} missing from sounds.txt");
            }
            for (clip, cues) in &sp.clip_cues {
                for (t, s) in &cues.sounds {
                    assert!(sound_rows.contains(s), "{k} {clip}: cue {s} missing from sounds.txt");
                    report.push(format!("{k} {clip} {t:.3} {s}"));
                }
            }
            println!("{k}: ai {:?} v {} grp {}..{} s1 {} skill1 {:?} death {:?} neutral {:?}/{}", sp.ai, sp.velocity, sp.min_grp, sp.max_grp, sp.has_s1, sp.skill1_sound, sp.death_sound, sp.neutral_sound, sp.neu_time);
        }
        println!("clip cues:\n{}", report.join("\n"));
    }

    #[test]
    #[ignore = "reads installed CASC critter entities and animations"]
    fn installed_critter_kinds_load_without_withheld() {
        let g = d2r_assets::gamefiles::require();
        let read = |rel: &str| g.read(rel).map_err(|e| format!("{rel}: {e}"));
        let levels = String::from_utf8_lossy(&g.read("data/global/excel/levels.txt").unwrap()).into_owned();
        let ms = String::from_utf8_lossy(&g.read("data/global/excel/monstats.txt").unwrap()).into_owned();
        let ms2 = String::from_utf8_lossy(&g.read("data/global/excel/monstats2.txt").unwrap()).into_owned();
        let mj = String::from_utf8_lossy(&g.read("data/hd/character/monsters.json").unwrap()).into_owned();
        let level_slots = parse_level_critters(&levels);
        let specs = parse_critter_specs(&ms, &ms2, &mj, &|p| g.contains(p));
        let mut unique: std::collections::BTreeSet<String> = level_slots
            .values()
            .flatten()
            .map(|s| s.monstats.clone())
            .collect();
        unique.insert("maggot".into());
        println!("Testing {} critter kinds from levels.txt (+maggot): {:?}", unique.len(), unique);
        let rows: Vec<crate::map_units::UnitKind> = unique
            .iter()
            .map(|id| {
                let sp = specs.get(id).unwrap_or_else(|| panic!("missing spec for {id}"));
                let token = sp.entity_path.rsplit('/').next().unwrap().trim_end_matches(".json");
                crate::map_units::UnitKind::blank(id, token)
            })
            .collect();
        let (cows, loaded) = Cows::load_kinds_selectable(&read, rows, 8);
        println!("Loaded ({}): {:?}", loaded.len(), loaded.iter().map(|k| &k.monstats).collect::<Vec<_>>());
        println!("Withheld ({}): {:?}", cows.withheld.len(), cows.withheld);
        assert!(cows.withheld.is_empty(), "withheld critter kinds: {:?}", cows.withheld);
        assert_eq!(loaded.len(), unique.len());
        for id in &unique {
            let s1 = cows.clip_seconds(id, "skill1");
            println!("{id}: skill1 {s1:?} walk {:?} neutral {:?}", cows.clip_seconds(id, "walk"), cows.clip_seconds(id, "neutral"));
        }
    }

    /// ui-critter: every critter kind's installed HD state machine, read for the
    /// modes the critters play. The renderer draws the bound clip (`drawn_clip_override`) where a state binds
    /// another clip than its name: installed data binds `Skill1` to `run` for the bug and the chicken, and `Walk` to
    /// `neutral` for the bat; every other critter mode plays its own clip. Each bound clip is in the kind's state
    /// machine animations and in the clips the cow renderer loads for the level critters, so it is drawn.
    #[test]
    #[ignore = "reads the installed critter tables, state machines and animations"]
    fn installed_critter_state_machines_bind_drawn_clips() {
        let g = d2r_assets::gamefiles::require();
        let text = |rel: &str| String::from_utf8_lossy(&g.read(rel).unwrap()).into_owned();
        let mut specs = parse_critter_specs(
            &text("data/global/excel/monstats.txt"),
            &text("data/global/excel/monstats2.txt"),
            &text("data/hd/character/monsters.json"),
            &|p| g.contains(p),
        );
        assert!(specs.len() >= 14, "critter kinds: {:?}", specs.keys().collect::<Vec<_>>());
        let modes = ["neutral", "walk", "skill1", "death", "dead"];
        let mut overrides = Vec::new();
        for sp in specs.values_mut() {
            let sm_path = g.read(&sp.entity_path).ok().and_then(|b| parse_state_machine_path(&b)).unwrap_or_else(|| panic!("{}: no state_machine_filename", sp.entity_path));
            let sm = g.read(&sm_path).unwrap_or_else(|e| panic!("{sm_path}: {e}"));
            sp.mode_clips = parse_state_clips(&sm);
            let v: serde_json::Value = serde_json::from_slice(sm.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&sm[..])).unwrap();
            let animations: std::collections::BTreeSet<String> = v["animations"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str()).map(str::to_ascii_lowercase).collect();
            for mode in modes {
                assert!(sp.mode_clips.contains_key(mode), "{}: {sm_path} has no {mode} state", sp.monstats);
                let bound = sp.bound_clip(mode);
                assert!(animations.contains(bound), "{}: {mode} binds {bound}, not among the animations {animations:?}", sp.monstats);
                let drawn = sp.drawn_clip_override(mode);
                assert_eq!(drawn.is_some(), bound != mode, "{} {mode}", sp.monstats);
                if let Some(c) = drawn {
                    assert_eq!(c, bound);
                    overrides.push(format!("{} {mode}->{c}", sp.monstats));
                }
            }
            println!("{}: {sm_path} {:?}", sp.monstats, modes.map(|m| sp.bound_clip(m)));
        }
        assert_eq!(overrides, ["bat walk->neutral", "bug skill1->run", "chicken skill1->run"], "installed state machine bindings");
        // The cow renderer loads the bound clips of the level critters (+ maggot), so `drawn_clip` takes them.
        let read = |rel: &str| g.read(rel).map_err(|e| format!("{rel}: {e}"));
        let mut unique: std::collections::BTreeSet<String> =
            parse_level_critters(&text("data/global/excel/levels.txt")).values().flatten().map(|s| s.monstats.clone()).collect();
        unique.insert("maggot".into());
        let rows: Vec<crate::map_units::UnitKind> = unique
            .iter()
            .map(|id| {
                let sp = &specs[id];
                crate::map_units::UnitKind::blank(id, sp.entity_path.rsplit('/').next().unwrap().trim_end_matches(".json"))
            })
            .collect();
        let (cows, _) = Cows::load_kinds_selectable(&read, rows, 8);
        assert!(cows.withheld.is_empty(), "withheld critter kinds: {:?}", cows.withheld);
        for id in &unique {
            for mode in modes {
                if let Some(c) = specs[id].drawn_clip_override(mode) {
                    let d = cows.clip_seconds(id, c);
                    assert!(d.is_some_and(|d| d > 0.005), "{id}: bound clip {c} of {mode} not loaded");
                    println!("{id}: {mode} draws {c} ({d:?} s; own clip {:?} s)", cows.clip_seconds(id, mode));
                }
            }
        }
    }

    #[test]
    fn reset_session_drains_cues_and_focus_idempotently() {
        let _g = CUE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        *FOCUS.lock().unwrap_or_else(|e| e.into_inner()) = [42.0, 99.0];
        *NEAREST_TRAMPLEABLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(("rat".into(), [10.0, 20.0]));
        queue_sound("critter_test_cue", [45.0, 100.0]);
        queue_splatter("data/hd/vfx/test.particles", [1.0, 0.0, 2.0], 0.5);

        reset_session();
        assert!(take_sounds_rel().is_empty());
        assert!(take_splatters().is_empty());
        assert_eq!(*FOCUS.lock().unwrap_or_else(|e| e.into_inner()), [0.0, 0.0]);
        assert!(nearest_trampleable_critter().is_none());

        // Idempotent second call.
        reset_session();
        assert!(take_sounds_rel().is_empty());
        assert!(take_splatters().is_empty());
    }
}
