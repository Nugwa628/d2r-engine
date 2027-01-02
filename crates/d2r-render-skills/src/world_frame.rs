//! world (monster): the domain-neutral world frame contract of the engine.
//!
//! One callable world frame for every host: the d2r-es viewer today, the parity client next. The client
//! depends on d2r-engine only (never on d2r-es or its viewer); it drives a [`WorldFrameHost`] and supplies
//! the units it receives from its server through [`external_units`].
//!
//! Split direction (STATIC): the world renderer's implementation is moving out of the viewer's `scene.rs` into
//! this crate in buildable steps (the seam is listed in the monster world note). Step 1 is the device
//! recipe ([`crate::world_device`]). Until the scene core has moved, the viewer is the only implementor and
//! keeps its own draw entry points (`Scene::frame`); this file adds no renderer and changes no pass.
//!
//! Product-specific actor sets (the viewer's camp objects, avatars, missiles, bestiary previews) attach to the
//! moved core through [`actors::WorldActors`], at the four sites where `Scene::frame` handles the monster
//! renderer today; the engine's own monster renderer (`map_cows::Cows`) is the first implementor.
//!
//! Server authority: a host opens the world without local simulation. The focus is the server player's HD
//! position, the monsters are the server's units; nothing here spawns, moves or damages a unit.

pub use crate::map_external_units as external_units;
pub mod monster_admission;
pub mod presented_bodies;
pub mod unit_overlay;
pub mod warcry_recipients;
use std::path::PathBuf;

/// What a host opens: the installed game root, the render extent and the generated level the server named.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldOpenOptions {
    /// Installed D2R root (read locally; no game data is copied).
    pub root: PathBuf,
    /// Render extent in pixels (fixed for the process; run-time resize is UNRESOLVED).
    pub extent: [u32; 2],
    /// "dx12" (pinned SDK DXC precise owner), "vulkan", or "metal".
    pub backend: String,
    /// Map seed and level as the server reports them (map parity with the server's level: HYPOTHESIS).
    pub seed: u32,
    pub level: String,
    /// "normal" | "nightmare" | "hell" or 0..=2 (d2r-map `difficulty_ref`).
    pub difficulty: String,
}

impl WorldOpenOptions {
    /// Camp and Blood Moor share one original Act I plan and coordinate origin.
    pub fn geometry_level(&self) -> &str {
        match d2r_map::generation::seed_world::level_ref(&self.level) {
            Some(1 | 2) => "1+2",
            _ => &self.level,
        }
    }

    /// The level plan the world opens for `level`. It is the open-border group
    /// (`SeedGenerator::border_group`, ascending ids joined with `+`), so walking into a neighbour level stays
    /// in the open world and only a warp, a waypoint or an act change reopens. Computed once per (root, seed,
    /// difficulty, level) and kept for the process. A group of one, or a failed group computation (logged), gives
    /// [`Self::geometry_level`]. `D2R_BORDER_GROUP=0`: [`Self::geometry_level`] alone, as before.
    pub fn plan_level(&self) -> String {
        use std::collections::HashMap;
        use std::sync::Mutex;
        static GROUPS: Mutex<Option<HashMap<(PathBuf, u32, String, String), String>>> = Mutex::new(None);
        if std::env::var("D2R_BORDER_GROUP").is_ok_and(|v| v.trim() == "0") {
            return self.geometry_level().to_owned();
        }
        let key = (self.root.clone(), self.seed, self.difficulty.clone(), self.level.clone());
        if let Some(g) = GROUPS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).get(&key) {
            return g.clone();
        }
        use d2r_map::generation::seed_world::{SeedGenerator, difficulty_ref, level_ref};
        let t = std::time::Instant::now();
        let group = (|| -> Result<(Vec<i32>, String), String> {
            let level = level_ref(&self.level).ok_or("unknown level")?;
            let difficulty = difficulty_ref(&self.difficulty).ok_or("difficulty")?;
            let mut g = SeedGenerator::open(&self.root).map_err(|e| e.to_string())?;
            g.border_group(d2r_map::generation::seed_pairing::UserSeed::CommandLine(self.seed), difficulty, level).map_err(|e| e.to_string())
        })();
        let plan = match &group {
            Ok((ids, _)) if ids.len() > 1 => ids.iter().map(|l| l.to_string()).collect::<Vec<_>>().join("+"),
            _ => self.geometry_level().to_owned(),
        };
        match group {
            Ok((ids, why)) => println!("world group: level {} -> plan {plan} ({} levels, {why}; {:.0} ms)", self.level, ids.len(), t.elapsed().as_secs_f64() * 1e3),
            Err(e) => println!("world group: level {} -> plan {plan} (group not computed: {e})", self.level),
        }
        GROUPS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(key, plan.clone());
        plan
    }

    /// Refuses inputs no world can open: an empty extent, an unknown backend or difficulty, an empty level.
    pub fn check(&self) -> Result<(), String> {
        if self.extent[0] == 0 || self.extent[1] == 0 {
            return Err(format!("world: empty extent {:?}", self.extent));
        }
        if !matches!(self.backend.as_str(), "dx12" | "vulkan" | "metal") {
            return Err(format!("world: backend {:?} (dx12 | vulkan | metal)", self.backend));
        }
        if d2r_map::generation::seed_world::difficulty_ref(&self.difficulty).is_none() {
            return Err(format!("world: difficulty {:?} (normal | nightmare | hell)", self.difficulty));
        }
        if self.level.trim().is_empty() {
            return Err("world: no level".into());
        }
        Ok(())
    }
}

/// What a host does when the server confirms another level while a world is open ([`level_change`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LevelChange {
    /// The same open inputs: the open world stays.
    Same,
    /// Close the open world ([`WorldFrameHost::close_world`]), then open `next` with [`WorldOpenOptions`] as the
    /// server named it (the original level inputs: seed, level, difficulty).
    Reopen,
    /// No reopen in this process (the reason). The open world stays and the host logs the reason.
    Refused(String),
}

/// world level lifecycle (monster): the decision for the server's next confirmed level.
///
/// One world per process at a time. Root, extent and backend are fixed for the process: the plan root, the terrain
/// compute pool and the output extent stay process-wide after a close (`world_host::generated::close_plan`),
/// so a change of any of them is refused. Seed, geometry plan or difficulty changes reopen. A `next`
/// no world opens (`check`) is refused before the open world is closed. Whether d2r-map generates the next level's
/// geometry is not decided here: the open refuses a level it does not generate (no geometry is inferred).
pub fn level_change(open: &WorldOpenOptions, next: &WorldOpenOptions) -> LevelChange {
    if open.root != next.root || open.extent != next.extent || open.backend != next.backend {
        return LevelChange::Refused(format!(
            "world: root, extent and backend are fixed for the process ({} {:?} {} -> {} {:?} {})",
            open.root.display(),
            open.extent,
            open.backend,
            next.root.display(),
            next.extent,
            next.backend
        ));
    }
    // The open-border group plan, not the level alone.
    if open.seed == next.seed && open.difficulty == next.difficulty && open.plan_level() == next.plan_level() {
        return LevelChange::Same;
    }
    match next.check() {
        Ok(()) => LevelChange::Reopen,
        Err(e) => LevelChange::Refused(e),
    }
}

/// One monster class a host may receive: the monstats.txt Id and the HD entity token
/// (`data/hd/character/enemy/<token>.json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldKind {
    pub monstats: String,
    pub hd_token: String,
}

/// What [`WorldFrameHost::install_monsters`] loaded: kinds drawn, kinds withheld with the reason, kinds
/// loaded without a human approval of their look, notes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonsterInstall {
    pub loaded: Vec<String>,
    pub withheld: Vec<(String, String)>,
    pub unapproved: Vec<String>,
    pub notes: Vec<String>,
}

/// An observed Scene invocation. The settlement ID was allocated in this same render call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HarrogathScene {
    pub sample: u64,
    pub body_owner: Option<(u32, u64)>,
}

/// Per-frame scene timing (microseconds) and draw, light, and streaming counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorldFrameTelemetry {
    pub t_stream_us: u32,
    pub t_stage_us: u32,
    pub t_encode_us: u32,
    pub t_submit_us: u32,
    pub gpu_us: Option<u32>,
    pub model_draws: u32,
    pub foliage_draws: u32,
    pub particle_draws: u32,
    pub point_lights: u32,
    pub onscreen_missing: u32,
    pub uploads_pending: u32,
    /// Finer timings, only while the host's frame detail is on.
    pub detail: Option<WorldFrameDetail>,
}

/// Names of [`WorldFrameDetail::phase_us`], in order.
pub const PHASE_NAMES: [&str; 16] = ["demand", "poll", "facts_gen", "residency", "pump", "bind", "evict", "env", "stage", "enc_terrain_std", "enc_grass_refl", "enc_foliage", "enc_particles", "sub_collect", "submit", "complete"];

/// Where one frame's time went (microseconds unless named otherwise).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorldFrameDetail {
    /// Frame-thread phases ([`PHASE_NAMES`]).
    pub phase_us: [u32; 16],
    pub stage_terrain_us: u32,
    pub stage_models_us: u32,
    pub stage_hero_us: u32,
    pub stage_camp_us: u32,
    pub stage_monsters_us: u32,
    /// Monsters staged, live and corpses.
    pub monsters: u32,
    pub monster_pose_us: u32,
    pub monster_bank_us: u32,
    pub monster_cold_us: u32,
    pub monster_fur_us: u32,
    pub enc_models_us: u32,
    pub enc_shadow_us: u32,
    pub enc_units_us: u32,
    /// Particle selection can run on a worker beside the other phases.
    pub particle_select_us: u32,
    pub particle_update_us: u32,
    pub particle_encode_us: u32,
    pub particle_wait_us: u64,
    /// GPU pass times of the newest finished GPU frame, a few frames old; None without timestamp queries.
    pub gpu_shadow_us: Option<u32>,
    pub gpu_standard_us: Option<u32>,
    pub gpu_particles_us: Option<u32>,
    pub gpu_ao_us: Option<u32>,
    pub spot_lights: u32,
    /// Most point lights in one screen tile; None when lights are not tiled.
    pub max_tile_lights: Option<u32>,
}

/// One world frame: its number, whether the present callback ran, the windows drawn and those still missing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorldFrame {
    pub frame: u64,
    /// Diagnostic sample carried from the actual render to its window present return.
    pub settlement_sample: Option<u64>,
    /// Same-invocation settlement ID with an optional positively identified submitted body.
    pub harrogath_scene: Option<HarrogathScene>,
    pub presented: bool,
    pub visible: usize,
    pub missing: usize,
    pub telemetry: WorldFrameTelemetry,
}

/// The external-unit key of a server unit: `(spawn << 32) | server_id`, below the renderer's external bit
/// (`map_external_units::EXTERNAL_BIT`, bit 62); None when `spawn` does not fit (2^30 and above).
pub fn server_key(spawn: u32, server_id: u32) -> Option<u64> {
    (spawn < 1 << 30).then(|| (u64::from(spawn) << 32) | u64::from(server_id))
}

/// The (server id, generation) of an external-unit key ([`server_key`] inverse); None at or above the renderer's
/// external bit.
pub fn server_unit(key: u64) -> Option<(u32, u32)> {
    (key < external_units::EXTERNAL_BIT && key >> 32 < 1 << 30).then(|| (key as u32, (key >> 32) as u32))
}

// ---------------------------------------------------------------------------------------------------------------
// Unit feed (monster): the server's monsters as host commands, applied to the external unit store.
//
// The client turns its single command inbox (`d2r-client world_feed::CommandInbox`, one `ActorSync` per session)
// into [`WorldUnitCommand`]s and hands them to [`WorldFrameHost::feed_units`] once per frame, before
// `set_focus` / `frame`. [`WorldUnits`] is the host's CPU half: it keeps the supplier's units by
// (server id, generation) and, each frame, writes the drawable ones into the process's external unit store
// (`map_external_units`), which the existing monster renderer draws with the kind's shared actor set.
//
// - Generation: the client's spawn count of a server id (1 for the first `0xAC`, +1 for every reuse). It is part of
//   the key, so a reused id is a new unit: no clip time, facing, mask or skinned state of the old unit carries over
//   (the renderer drops a key's per-unit state at the first stage that no longer sees it).
// - Facing has two original sources. The newest one wins, and it is kept until the other replaces it:
//   - **Supplier facing.** A classic 64-step direction d the client decoded, converted to the centre of d's sector
//     (D2MOO `Step.cpp` `PATH_GetDirectionVector`: sector 0 starts on the subtile +x+y diagonal, 5.625° per step
//     toward +y; subtile x / y map to HD x / z with one scale; d2-proto `d2_gs::monsters::direction_angle`). Two
//     cases (`d2r-client world_feed::host_commands`):
//     - the server's own direction, which it sends only with DEATH and DEAD (`0x69` mode data, D2MOO
//       `MonsterMsg.cpp`), while the unit is in DEATH / DEAD;
//     - in a targeted or at-point mode (`0x68` / `0x6A` / `0x6B` / `0x6C`), D2Common's direction from the unit
//       toward the mode target, when the client knows the target's position. HYPOTHESIS that the client turns on
//       receipt; the turn rate is UNRESOLVED.
//   - **Walk.** A unit whose last walk or run named a destination faces from its current position toward that
//     destination (classic path TOWARD direction, D2MOO `PATH_ComputeDirection`). The client sends no destination
//     for a knockback (the push target is not a heading). HYPOTHESIS for D2R; continuous angle, the 64-step
//     quantisation is UNRESOLVED.
//   - **No source yet.** A unit with neither source has no facing and is not drawn. UNRESOLVED:
//     - `0xAC` has no direction field (SCmd.cpp writer);
//     - `0x6A`'s byte is mode data, 0 for every targeted mode;
//     - D2Common's path allocation zero-fills the direction (`PATH_AllocDynamicPath`, direction 0), but whether the
//       1.14d client's `0xAC` handler keeps or sets it is not public.
// - Clip time: host seconds since the (mode, mode token) pair first arrived. The supplier can use an entry
//   revision to distinguish same-mode restarts within one timestamp. The host clock is used because the window has no
//   play clock: the offset is the inbox hand-over (one window frame; HOST POLICY). The connected Act II Jab
//   carries its own receipt revision ([`WorldUnitCommand::HirelingJab`]) so a new cast restarts independently of
//   the server monmode.
// - Ground: the host terrain's height at the unit; a unit over a window that is not resident is not drawn that frame.
// - Unsupported real cases are refused, never substituted: a monmode without an engine clip mode (S4), a kind
//   the host did not load, a generation of 2^30 or more, an update before any spawn.
// - Kinds on demand: a unit of a kind outside the install list is held as `KindLoading` while the host loads that
//   kind off the frame thread ([`WorldUnits::kinds`] names what to request), and drawn from the first frame after
//   it is ready. A kind that cannot load is held as `KindNotLoaded`. No other kind is drawn in its place.
// ---------------------------------------------------------------------------------------------------------------

/// One server monster as the supplier knows it: nothing derived, nothing guessed.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldUnit {
    pub server_id: u32,
    /// The supplier's spawn count of `server_id` (module notes).
    pub generation: u32,
    /// monstats `Id` (the kind the host loaded with `install_monsters`, or loads on demand).
    pub monstats: String,
    /// Catalog-resolved installed HD entity path, including its folder. Fixed for the spawn.
    pub entity_path: String,
    /// HD ground (x, z) of the last current server position.
    pub ground_xz: [f32; 2],
    /// HD ground (x, z) of the last walk's destination, while the server names one.
    pub destination_xz: Option<[f32; 2]>,
    /// The supplier's travel speed toward `destination_xz` (HD units per second): the unit is
    /// drawn from `ground_xz` toward the destination from the update's arrival on, and stops there. None: drawn at
    /// `ground_xz`.
    pub speed_xz: Option<f32>,
    /// A facing the supplier decoded itself (radians `atan2(dz, dx)`): the server's own direction while the unit is in
    /// DEATH / DEAD, or the direction toward a known mode target (module notes "Unit feed"); None otherwise.
    pub facing: Option<f32>,
    /// monmode row (public monmode.txt: DT=0 … RN=15).
    pub monmode: u8,
    /// The server has confirmed the corpse's hide state. Keep its tracked pose for a later state-off.
    pub corpse_hidden: bool,
    /// Opaque per-spawn identity of the mode entry. A new token restarts even the same mode.
    pub mode_token: u64,
    /// The used skill of the `0x4C` / `0x4D` message that set the current mode (the classic client's current
    /// skill; every other mode message clears it). Selects the SQ / SC state clip (`sq_state`).
    pub skill: Option<u16>,
    /// Life fraction 0..=1 (presentation only).
    pub life: f32,
    /// The last hit class the server sent for this unit (a GET_HIT / KNOCKBACK / DEATH mode packet
    /// or a `0x0C` refresh). A (re)start of one of those modes with it plays the original hit overlay
    /// ([`UnitFeed::hits`]).
    pub hit_class: Option<u8>,
    /// Visibility mode requested by a confirmed Ghostly monster assignment.
    pub ghostly_mode: Option<u8>,
    /// The server's model part choice (`0xAC` components; `ModelParts::shared`). Pass the supplier's shared `Arc`.
    pub parts: Option<std::sync::Arc<d2r_assets::monster_catalog::parts::PartSelection>>,
    /// Server-confirmed body colour shift (states.txt `colorshift`, 1-based: 108 freeze/cold/holywindcold,
    /// 104 poison, 73 revive).
    pub color_shift: Option<u32>,
    /// Server-confirmed `freeze` (state 1) pauses animation solid.
    pub frozen: bool,
    /// Server-confirmed `shatter` (state 107) triggers ice shatter particles and hides the corpse.
    pub shattered: bool,
}

impl WorldUnit {
    /// The external-unit key; None for a generation of 2^30 or more.
    pub fn key(&self) -> Option<u64> {
        server_key(self.generation, self.server_id)
    }

    fn same_asset(&self, other: &Self) -> bool {
        self.monstats == other.monstats && self.entity_path == other.entity_path
    }
}

/// One instruction of the unit feed, in supplier order.
#[derive(Clone, Debug, PartialEq)]
pub enum WorldUnitCommand {
    /// Drop every unit (a new act, or the supplier left).
    Reset,
    /// A new unit (a new key); an existing key is replaced by the fresh unit.
    Spawn(WorldUnit),
    /// New server state for a spawned unit; ignored for a key that was never spawned.
    Update(WorldUnit),
    Remove { server_id: u32, generation: u32 },
    /// The receipt revision of a confirmed local Act II Jab of a spawned unit (None: no Jab). The
    /// authoritative mode stays in `monmode`; a changed revision restarts the clip clock and draws SQ `sequence`.
    HirelingJab { server_id: u32, generation: u32, revision: Option<u64> },
    /// Server-confirmed monster state flags (`EXT_STATE_*`: freeze, cold, poison).
    StateFlags { server_id: u32, generation: u32, flags: u8 },
    /// The mount a spawned unit rides (`attached` state): `mount` is (server id, generation) of another spawned unit,
    /// None when it rides nothing. A rider draws at its mount ([`rider_bone`]) with the mount's facing.
    Mount { server_id: u32, generation: u32, mount: Option<(u32, u32)> },
    /// A server hit refresh of a spawned unit (monster message 19) that leaves its mode unchanged: a new `revision`
    /// asks for the hit overlay of `hit_class` at the unit ([`UnitFeed::hits`]), as the knockback branch of the
    /// hit overlay selector does for the refresh.
    HitRefresh { server_id: u32, generation: u32, revision: u64, hit_class: u8 },
    /// Optional attack and cast animation rate percentages (clamped 15..=175; `None` = 100% 1x speed).
    /// Applies to attack modes (`Attack1`, `Attack2`, and confirmed Act II `HirelingJab`) and cast (`Cast`).
    AnimRates { server_id: u32, generation: u32, attack_rate_pct: Option<u32>, cast_rate_pct: Option<u32> },
}

/// The rider seat of a mount kind: `D2R_RIDER_BONE`, else the kind's seat bone from [`RIDER_BONES`] (None: the
/// rider draws at the mount's ground point; the seat of that kind is UNRESOLVED).
pub fn rider_bone(mount_monstats: &str) -> Option<String> {
    if let Some(b) = std::env::var("D2R_RIDER_BONE").ok().filter(|b| !b.trim().is_empty()) {
        return Some(b.trim().to_string());
    }
    RIDER_BONES.iter().find(|(k, _)| mount_monstats.starts_with(k)).map(|(_, b)| b.to_string())
}

/// Mount kind prefix -> HD skeleton bone of the rider's seat. The installed skeletons name it `rider_attach_M_JNT`:
/// `siegebeast1` on the howdah box (bind height 10.45), `barricadetower` on the root (bind height 5.99)
/// (`installed_mount_skeleton_bones`).
pub const RIDER_BONES: &[(&str, &str)] = &[("siegebeast", "rider_attach_M_JNT"), ("barricadetower", "rider_attach_M_JNT")];

/// The drawn screen box of one server unit, tagged with the generation it was drawn as.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitBounds {
    pub server_id: u32,
    pub generation: u32,
    /// `[x, y, w, h]`, output pixels, y down.
    pub rect: [f32; 4],
}

impl UnitBounds {
    /// The server units among `external_bounds` pairs (keys no server unit gives are left out).
    pub fn of_external(bounds: &[(u64, [f32; 4])]) -> Vec<Self> {
        bounds.iter().filter_map(|&(key, rect)| server_unit(key).map(|(server_id, generation)| Self { server_id, generation, rect })).collect()
    }
}

/// Why a fed unit is not drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum UnitHeld {
    /// Neither walked nor died since its spawn: no original heading (module notes, UNRESOLVED).
    NoFacing,
    /// The monmode has no engine clip mode (S4, SQ).
    UnsupportedMode,
    /// The kind is not loaded and will not be (failed load, or no on-demand loading).
    KindNotLoaded,
    /// The kind is loading off the frame thread; drawn once ready.
    KindLoading,
    /// No resident terrain under the unit this frame.
    NoGround,
}

/// Where a fed unit's kind stands in the host's monster renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KindReady {
    Ready,
    Loading,
    Withheld,
}

/// What one [`WorldFrameHost::feed_units`] call did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnitFeed {
    pub spawned: usize,
    pub updated: usize,
    pub removed: usize,
    pub resets: usize,
    /// Commands refused: (server id, generation, reason).
    pub refused: Vec<(u32, u32, &'static str)>,
    /// The units whose GET_HIT (3), KNOCKBACK (13) or DEATH (0) mode (re)started in these
    /// commands with a hit class (the monster hit overlay selector allows these modes), and the units with a new
    /// [`WorldUnitCommand::HitRefresh`].
    /// The host plays the selected overlay at the unit.
    pub hits: Vec<UnitHit>,
}

/// One hit overlay request of [`UnitFeed::hits`]: HD ground (x, z) and facing as the unit store
/// holds them after the command.
#[derive(Clone, Debug, PartialEq)]
pub struct UnitHit {
    pub key: u64,
    pub hit_class: u8,
    pub ground_xz: [f32; 2],
    pub facing: Option<f32>,
    /// Monstats `Id` of the unit (the overlay.txt height term of its overlay).
    pub monstats: String,
}

/// monmode rows whose start shows the hit overlay (DT, GH, KB).
const HIT_MODES: [u8; 3] = [0, 3, 13];

/// What one stage of the fed units drew and held.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnitStage {
    pub drawn: usize,
    pub held: std::collections::BTreeMap<UnitHeld, usize>,
}

#[derive(Clone, Copy, Debug)]
struct TrackedFade {
    mode: crate::map_units::UnitMode,
    since: f64,
    clip_at_change: f64,
    at: f64,
    rate_scale: f64,
    clip: Option<&'static str>,
}

/// Authentic vertical descent of Act V Worldstone Tyrael (`tyrael3`, class 521) after Baal's death:
/// starts 300 classic vertical units (`300 * sqrt(6) / 24` HD units) above the chamber floor and descends
/// at 2 classic vertical units per 25 Hz frame (`50 * sqrt(6) / 24` HD units/s) over 6.00 seconds.
pub const TYRAEL_DESCENT_START_HEIGHT_HD: f32 = 30.618_622;
pub const TYRAEL_DESCENT_SPEED_HD: f32 = 5.103_103_6;
/// Maximum elapsed window after a confirmed live Baal death during which a freshly spawned `tyrael3`
/// performs his sky-to-floor entrance descent.
pub const TYRAEL_BAAL_DEATH_WINDOW_S: f64 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct UnitDescent {
    started_at: f64,
    start_height: f32,
    speed: f32,
}

impl UnitDescent {
    fn height_at(&self, now_s: f64) -> f32 {
        let elapsed = (now_s - self.started_at).max(0.0) as f32;
        (self.start_height - self.speed * elapsed).max(0.0)
    }
}

#[derive(Clone, Debug)]
struct Tracked {
    unit: WorldUnit,
    /// Derived or supplied facing, kept across updates.
    facing: Option<f32>,
    /// Host seconds when the current (monmode, token) arrived.
    mode_since: f64,
    /// Accumulated scaled clip seconds before `mode_rate_since` for the current mode.
    mode_clip_base: f64,
    /// Host seconds when the current playback rate began for this mode.
    mode_rate_since: f64,
    /// Optional attack rate percent (clamped 15..=175) for attack modes and confirmed Act II Jab.
    attack_rate_pct: Option<u32>,
    /// Optional cast rate percent (clamped 15..=175) for cast mode.
    cast_rate_pct: Option<u32>,
    /// Host seconds when the last spawn or update arrived (the travel start, `speed_xz`).
    moved_since: f64,
    /// The confirmed local Act II Jab receipt revision ([`WorldUnitCommand::HirelingJab`]).
    jab: Option<u64>,
    /// The last drawn-mode change, staged as [`external_units::UnitFade`] for [`FADE_KEEP_S`].
    fade: Option<TrackedFade>,
    /// The mode entries before the current one, oldest first (`sq_state::resolve`).
    held: Vec<crate::sq_state::ModeEntry>,
    /// The running classic turn of the drawn facing ([`MonsterTurn`]); None draws `facing` as it is.
    turn: Option<MonsterTurn>,
    /// Latched clip timestamp while `freeze` (state 1) holds animation solid.
    frozen_clip_t: Option<f32>,
    /// Whether this spawn held `freeze` (state 1) before dying.
    was_frozen: bool,
    /// Ensures frozen death ice shatter (`shatter`) fires at most once per spawn.
    shattered_emitted: std::cell::Cell<bool>,
    /// Server-confirmed monster state flags & held clip time while frozen.
    state_flags: u8,
    state_frozen_clip_t: Option<f32>,
    /// The external key of the ridden mount (`Mount`).
    mount: Option<u64>,
    /// The last [`WorldUnitCommand::HitRefresh`] revision of this spawn.
    hit_refresh: Option<u64>,
    /// Optional client-side vertical arrival descent (e.g. `tyrael3` flying down into Worldstone Chamber).
    descent: Option<UnitDescent>,
}

/// A monster's drawn facing turns by the classic law, as the hero's (`heading64::Turn`).
/// - SOURCE (D2MOO master `D2Common/src/Path/Path.cpp`, public legacy-code reconstruction): a new direction of a
///   player or a monster (the default unit-type branch) stores the target and a fixed step per frame
///   from the turn table. `D2COMMON_10193_PATH_AdjustDirection` adds it each frame and snaps once past the target.
///   Objects, items and missiles snap. The step is fixed at the change ([`crate::heading64::turn_step`]).
/// - The law runs on the classic 25 Hz frames from the change; between two frames the drawn facing moves toward the
///   next frame's by the clock phase (HYPOTHESIS as for the hero, `Turn::drawn`).
/// - A change that arrives mid-turn starts from the law's direction at that moment. A dying or dead unit snaps (the
///   server sends DEATH / DEAD with their direction, `MonsterMsg.cpp`).
/// - Observed in a 30 fps capture at 10.6 s: the
///   Act II hireling turned about 120 degrees between two frames as its Jab ended; the law turns 21 steps over 3
///   frames (0.12 s).
/// - Off switch: `D2R_MONSTER_TURN=0` (the facing snaps, as before).
#[derive(Clone, Copy, Debug, PartialEq)]
struct MonsterTurn {
    /// The 64-step direction the turn starts from, its target, the step per frame, the host time of the change.
    from: u8,
    to: u8,
    step: i8,
    since: f64,
}

impl MonsterTurn {
    /// The law's direction after `frames` whole frames, and the next frame's.
    fn frame(&self, frames: u32) -> (u8, u8) {
        let mut dir = self.from;
        for _ in 0..frames.min(64) {
            if dir == self.to {
                break;
            }
            dir = crate::heading64::turn_frame(dir, self.to, self.step);
        }
        (dir, crate::heading64::turn_frame(dir, self.to, self.step))
    }
    /// The whole-frame direction at `now_s`.
    fn dir_at(&self, now_s: f64) -> u8 {
        self.frame(((now_s - self.since).max(0.) * f64::from(crate::heading64::TURN_HZ)) as u32).0
    }
    /// The drawn direction at `now_s` in fractional steps; None once the turn is done.
    fn drawn_at(&self, now_s: f64) -> Option<f32> {
        let clock = (now_s - self.since).max(0.) * f64::from(crate::heading64::TURN_HZ);
        let (dir, next) = self.frame(clock as u32);
        if dir == self.to {
            return None;
        }
        let span = ((next as i32 - dir as i32 + 32).rem_euclid(64) - 32) as f32;
        let phase = if crate::heading64::turn_smooth_on() { clock.fract() as f32 } else { 0. };
        Some((f32::from(dir) + span * phase).rem_euclid(64.))
    }
}

/// True unless `D2R_MONSTER_TURN=0`.
fn monster_turn_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_MONSTER_TURN").map_or(true, |v| v.trim() != "0"))
}

/// The 64-step heading of a facing angle (`atan2(dz, dx)`, [`Tracked::facing_of`]).
fn heading_of(facing: f32) -> u8 {
    crate::heading64::heading64(facing.cos(), facing.sin())
}

/// The facing angle of a (fractional) 64-step heading, the inverse of [`heading_of`] (the helper's
/// heading `round((wrap(-atan2(x, z) - 3 pi/4) + pi) x 64 / 2 pi)` solved for `atan2(z, x)`): `h pi / 32 + pi / 4`.
fn facing_of_heading(h: f32) -> f32 {
    let f = h * std::f32::consts::PI / 32. + std::f32::consts::FRAC_PI_4;
    (f + std::f32::consts::PI).rem_euclid(2. * std::f32::consts::PI) - std::f32::consts::PI
}

/// How long a mode change is offered for a crossfade (longer than every installed transition seen,
/// 0.05..0.2 s; the stage ends the fade at the transition's own `crossfadeSeconds`). AUTHORED bound.
pub const FADE_KEEP_S: f64 = 1.0;

/// True unless `D2R_MONSTER_JAB_FADE=0` (the Jab end restages its fade from the Jab's first pose).
fn jab_fade_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_MONSTER_JAB_FADE").map_or(true, |v| v.trim() != "0"))
}

impl Tracked {
    /// The drawn mode: the server monmode, or the one-shot Act II Jab while its receipt holds and the unit lives.
    fn render_mode(&self) -> Option<crate::map_units::UnitMode> {
        if self.jab_receipt() {
            return Some(crate::map_units::UnitMode::HirelingJab);
        }
        external_units::mode_from_monmode(self.unit.monmode)
    }

    /// The one-shot Act II Jab receipt holds and the unit lives (the former `render_mode` condition).
    fn jab_receipt(&self) -> bool {
        let u = &self.unit;
        let mode = external_units::mode_from_monmode(u.monmode);
        self.jab.is_some()
            && u.monstats == "act2hire"
            && u.entity_path == "data/hd/character/enemy/act2hire.json"
            && !mode.is_some_and(|mode| !mode.live())
    }

    /// The current requested mode as a `sq_state` entry (the Act II Jab receipt carries no skill).
    fn entry(&self) -> Option<crate::sq_state::ModeEntry> {
        let mode = self.render_mode()?;
        let skill = if self.jab_receipt() { None } else { self.unit.skill };
        Some(crate::sq_state::ModeEntry { mode, skill, since: self.mode_since })
    }

    fn reset_mode_clock(&mut self, now_s: f64) {
        self.mode_since = now_s;
        self.mode_clip_base = 0.0;
        self.mode_rate_since = now_s;
    }

    fn rate_scale_for(&self, mode: crate::map_units::UnitMode) -> f64 {
        use crate::map_units::UnitMode as M;
        let pct = match mode {
            M::Attack1 | M::Attack2 => self.attack_rate_pct,
            M::HirelingJab if self.jab_receipt() => self.attack_rate_pct,
            M::Cast => self.cast_rate_pct,
            _ => None,
        };
        pct.map_or(1.0, |p| f64::from(p.clamp(15, 175)) / 100.0)
    }

    fn current_rate_scale(&self) -> f64 {
        self.render_mode().map_or(1.0, |mode| self.rate_scale_for(mode))
    }

    fn clip_t_for_draw(&self, draw: &crate::sq_state::Drawn, now_s: f64) -> f64 {
        if draw.since == self.mode_since {
            (self.mode_clip_base + (now_s - self.mode_rate_since).max(0.0) * self.rate_scale_for(draw.mode)).max(0.0)
        } else {
            (now_s - draw.since).max(0.0)
        }
    }

    fn clip_t_at(&self, now_s: f64) -> f64 {
        match self.draw_state() {
            Some(draw) => self.clip_t_for_draw(&draw, now_s),
            None => (self.mode_clip_base + (now_s - self.mode_rate_since).max(0.0) * self.current_rate_scale()).max(0.0),
        }
    }

    fn stage_fade(&self, now_s: f64) -> Option<TrackedFade> {
        let d = self.draw_state()?;
        let rate_scale = if d.since == self.mode_since { self.rate_scale_for(d.mode) } else { 1.0 };
        let clip_at_change = self.clip_t_for_draw(&d, now_s);
        Some(TrackedFade { mode: d.mode, since: d.since, clip_at_change, at: now_s, rate_scale, clip: d.clip })
    }

    /// What the unit draws: SQ / SC through the kind's skill states (`sq_state::resolve`); every
    /// other mode, the Act II Jab receipt and `D2R_MONSTER_SQ=0` as requested.
    fn draw_state(&self) -> Option<crate::sq_state::Drawn> {
        use crate::map_units::UnitMode as M;
        use crate::sq_state as sq;
        let e = self.entry()?;
        if self.jab_receipt() || !sq::on() || !matches!(e.mode, M::HirelingJab | M::Cast) {
            return Some(sq::Drawn::plain(e));
        }
        let clips = sq::skill_clips(&self.unit.monstats);
        Some(sq::resolve(e, &self.held, |s| clips.as_deref().and_then(|c| sq::clip_for(c, s))))
    }

    /// The facing drawn at `now_s`: along the running classic turn ([`MonsterTurn`]), else `facing`.
    fn drawn_facing(&self, now_s: f64) -> Option<f32> {
        match self.turn.and_then(|t| t.drawn_at(now_s)) {
            Some(h) => Some(facing_of_heading(h)),
            None => self.facing,
        }
    }

    /// A facing change at `now_s` from `old` to `self.facing` starts a classic turn (module notes of
    /// [`MonsterTurn`]); a dying or dead unit, a first facing or the off switch snaps.
    fn turn_to(&mut self, old: Option<f32>, now_s: f64) {
        let (Some(old), Some(new)) = (old, self.facing) else {
            self.turn = None;
            return;
        };
        let live = external_units::mode_from_monmode(self.unit.monmode).is_none_or(|m| m.live());
        if !monster_turn_on() || !live {
            self.turn = None;
            return;
        }
        let to = heading_of(new);
        let from = match self.turn {
            Some(t) if t.drawn_at(now_s).is_some() => t.dir_at(now_s),
            _ => heading_of(old),
        };
        if from == to {
            if self.turn.is_some_and(|t| t.to != to) {
                self.turn = None;
            }
            return;
        }
        if self.turn.is_some_and(|t| t.to == to && t.drawn_at(now_s).is_some()) {
            return; // the same target: the turn keeps its step
        }
        let step = crate::heading64::turn_step(((to as i32 - from as i32) & 63) as u8);
        self.turn = Some(MonsterTurn { from, to, step, since: now_s });
    }

    /// The drawn HD ground (x, z) at `now_s`: along the travel while it has a speed, else
    /// `ground_xz`.
    fn ground_at(&self, now_s: f64) -> [f32; 2] {
        let u = &self.unit;
        let (Some(to), Some(speed)) = (u.destination_xz, u.speed_xz) else {
            return u.ground_xz;
        };
        let (dx, dz) = (to[0] - u.ground_xz[0], to[1] - u.ground_xz[1]);
        let distance = dx.hypot(dz);
        if distance < f32::EPSILON || speed <= 0. {
            return u.ground_xz;
        }
        let travelled = (speed * (now_s - self.moved_since).max(0.) as f32).min(distance);
        [u.ground_xz[0] + dx * travelled / distance, u.ground_xz[1] + dz * travelled / distance]
    }

    fn descent_height(&self, now_s: f64) -> f32 {
        self.descent.map_or(0.0, |d| d.height_at(now_s))
    }

    fn facing_of(unit: &WorldUnit, kept: Option<f32>) -> Option<f32> {
        if unit.facing.is_some() {
            return unit.facing;
        }
        match unit.destination_xz {
            Some(d) => {
                let (dx, dz) = (d[0] - unit.ground_xz[0], d[1] - unit.ground_xz[1]);
                if dx != 0. || dz != 0. {
                    Some(dz.atan2(dx))
                } else {
                    kept
                }
            }
            None => kept,
        }
    }
}

/// The host's unit feed state (module notes): the supplier's units by key, with their kept facing and mode start.
#[derive(Clone, Debug, Default)]
pub struct WorldUnits {
    units: std::collections::BTreeMap<u64, Tracked>,
    /// Host timestamp of the most recent live Baal (`baalcrab` / `uberbaal`) DEATH transition in this world.
    baal_death_at: Option<f64>,
}

impl WorldUnits {
    /// Applies `commands` in order at host time `now_s` (seconds).
    pub fn apply(&mut self, commands: Vec<WorldUnitCommand>, now_s: f64) -> UnitFeed {
        let mut out = UnitFeed::default();
        for c in commands {
            match c {
                WorldUnitCommand::Reset => {
                    self.units.clear();
                    self.baal_death_at = None;
                    out.resets += 1;
                }
                WorldUnitCommand::Spawn(unit) => {
                    let Some(key) = unit.key() else {
                        out.refused.push((unit.server_id, unit.generation, "generation 2^30 or more"));
                        continue;
                    };
                    if self.units.get(&key).is_some_and(|t| !t.unit.same_asset(&unit)) {
                        out.refused.push((unit.server_id, unit.generation, "asset changed within a spawn"));
                        continue;
                    }
                    let facing = Tracked::facing_of(&unit, None);
                    if monster_admission::enabled() {
                        monster_admission::note(key, monster_admission::Phase::Host, "fed",
                            format_args!("xz={:?} facing={} mode={}", unit.ground_xz, facing.is_some(), unit.monmode));
                    }
                    let was_frozen = unit.frozen;
                    let frozen_clip_t = unit.frozen.then_some(0.0);
                    let prev_descent = self.units.get(&key).and_then(|t| t.descent);
                    let descent = prev_descent.or_else(|| {
                        let is_tyrael3 = unit.monstats.eq_ignore_ascii_case("tyrael3");
                        let after_baal = self.baal_death_at.is_some_and(|t| {
                            let dt = now_s - t;
                            (0.0..=TYRAEL_BAAL_DEATH_WINDOW_S).contains(&dt)
                        });
                        let live = !matches!(unit.monmode, 0 | 12);
                        (is_tyrael3 && after_baal && live).then_some(UnitDescent {
                            started_at: now_s,
                            start_height: TYRAEL_DESCENT_START_HEIGHT_HD,
                            speed: TYRAEL_DESCENT_SPEED_HD,
                        })
                    });
                    self.units.insert(key, Tracked {
                        unit,
                        facing,
                        mode_since: now_s,
                        mode_clip_base: 0.0,
                        mode_rate_since: now_s,
                        attack_rate_pct: None,
                        cast_rate_pct: None,
                        moved_since: now_s,
                        jab: None,
                        fade: None,
                        held: Vec::new(),
                        turn: None,
                        frozen_clip_t,
                        was_frozen,
                        shattered_emitted: std::cell::Cell::new(false),
                        state_flags: 0,
                        state_frozen_clip_t: None,
                        mount: None,
                        hit_refresh: None,
                        descent,
                    });
                    out.spawned += 1;
                }
                WorldUnitCommand::Update(unit) => {
                    let Some(t) = unit.key().and_then(|k| self.units.get_mut(&k)) else {
                        out.refused.push((unit.server_id, unit.generation, "update without a spawn"));
                        continue;
                    };
                    if !t.unit.same_asset(&unit) {
                        out.refused.push((unit.server_id, unit.generation, "asset changed within a spawn"));
                        continue;
                    }
                    let restarted = (t.unit.monmode, t.unit.mode_token) != (unit.monmode, unit.mode_token);
                    let baal_just_died = restarted
                        && unit.monmode == 0
                        && (unit.monstats.eq_ignore_ascii_case("baalcrab")
                            || unit.monstats.eq_ignore_ascii_case("uberbaal"));
                    if let (true, false, Some(skill)) = (restarted, unit.frozen, unit.skill) {
                        crate::cast_shake::cast(&unit.monstats, skill);
                    }
                    if unit.frozen {
                        t.frozen_clip_t.get_or_insert(t.clip_t_at(now_s) as f32);
                        t.was_frozen = true;
                        t.fade = None;
                    } else {
                        if t.frozen_clip_t.is_some() {
                            t.frozen_clip_t = None;
                            if !restarted {
                                t.reset_mode_clock(now_s);
                            }
                        }
                        if !matches!(unit.monmode, 0 | 12) {
                            t.was_frozen = false;
                        }
                        if restarted {
                            // The outgoing drawn mode fades out (map_cows move notes).
                            // The outgoing draw is the resolved one; the old entry is held for a miss.
                            t.fade = t.stage_fade(now_s);
                            if let Some(e) = t.entry() {
                                crate::sq_state::hold(&mut t.held, e);
                            }
                            t.reset_mode_clock(now_s);
                        }
                    }
                    let old_facing = t.facing;
                    t.facing = Tracked::facing_of(&unit, t.facing);
                    // A hit mode (re)start with a hit class asks for the hit overlay.
                    if let (true, Some(hit_class), Some(key)) = (restarted && HIT_MODES.contains(&unit.monmode), unit.hit_class, unit.key()) {
                        out.hits.push(UnitHit { key, hit_class, ground_xz: unit.ground_xz, facing: t.facing, monstats: unit.monstats.clone() });
                    }
                    t.unit = unit;
                    t.moved_since = now_s;
                    if t.facing != old_facing {
                        t.turn_to(old_facing, now_s);
                    }
                    if baal_just_died {
                        self.baal_death_at = Some(now_s);
                    }
                    out.updated += 1;
                }
                WorldUnitCommand::Remove { server_id, generation } => {
                    if server_key(generation, server_id).and_then(|k| self.units.remove(&k)).is_some() {
                        out.removed += 1;
                    }
                }
                WorldUnitCommand::HirelingJab { server_id, generation, revision } => {
                    let Some(t) = server_key(generation, server_id).and_then(|k| self.units.get_mut(&k)) else {
                        out.refused.push((server_id, generation, "jab without a spawn"));
                        continue;
                    };
                    if t.jab != revision {
                        // A mode restart of this same batch already staged the outgoing Jab at its own
                        // time (the Update comes first; its restart moved `mode_since` to now). Restaging here would
                        // fade out from the Jab's first pose (`from_t` 0). D2R_MONSTER_JAB_FADE=0: restage.
                        let staged = jab_fade_on() && t.fade.is_some_and(|f| f.at == now_s);
                        if !staged {
                            t.fade = t.stage_fade(now_s);
                        }
                        t.jab = revision;
                        t.reset_mode_clock(now_s);
                    }
                }
                WorldUnitCommand::StateFlags { server_id, generation, flags } => {
                    if let Some(t) = server_key(generation, server_id).and_then(|k| self.units.get_mut(&k)) {
                        let frozen_now = (flags & external_units::EXT_STATE_FROZEN) != 0;
                        let live = t.render_mode().is_some_and(|m| m.live());
                        if frozen_now && live {
                            t.state_frozen_clip_t.get_or_insert(t.clip_t_at(now_s) as f32);
                        } else {
                            t.state_frozen_clip_t = None;
                        }
                        t.state_flags = flags;
                    }
                }
                WorldUnitCommand::Mount { server_id, generation, mount } => {
                    let mount_key = mount.and_then(|(id, g)| server_key(g, id));
                    if let Some(kind) = mount_key.and_then(|k| self.units.get(&k)).map(|m| m.unit.monstats.clone()) {
                        if let Some(bone) = rider_bone(&kind) {
                            crate::map_monfx_bones::add_wanted_bones(&kind, &[bone]);
                        }
                    }
                    if let Some(t) = server_key(generation, server_id).and_then(|k| self.units.get_mut(&k)) {
                        t.mount = mount_key;
                    }
                }
                WorldUnitCommand::HitRefresh { server_id, generation, revision, hit_class } => {
                    let Some((key, t)) = server_key(generation, server_id).and_then(|k| Some((k, self.units.get_mut(&k)?))) else {
                        out.refused.push((server_id, generation, "hit refresh without a spawn"));
                        continue;
                    };
                    if t.hit_refresh != Some(revision) {
                        t.hit_refresh = Some(revision);
                        out.hits.push(UnitHit { key, hit_class, ground_xz: t.unit.ground_xz, facing: t.facing, monstats: t.unit.monstats.clone() });
                    }
                }
                WorldUnitCommand::AnimRates { server_id, generation, attack_rate_pct, cast_rate_pct } => {
                    let Some(t) = server_key(generation, server_id).and_then(|k| self.units.get_mut(&k)) else {
                        out.refused.push((server_id, generation, "anim rates without a spawn"));
                        continue;
                    };
                    let old_scale = t.current_rate_scale();
                    t.attack_rate_pct = attack_rate_pct.map(|p| p.clamp(15, 175));
                    t.cast_rate_pct = cast_rate_pct.map(|p| p.clamp(15, 175));
                    let new_scale = t.current_rate_scale();
                    if (old_scale - new_scale).abs() > f64::EPSILON {
                        t.mode_clip_base += (now_s - t.mode_rate_since).max(0.0) * old_scale;
                        t.mode_rate_since = now_s;
                    }
                }
            }
        }
        out
    }

    pub fn len(&self) -> usize {
        self.units.len()
    }
    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    /// Every tracked unit as (key, monstats, position, facing, mode) for the vine pod
    /// driver, which draws units whose body is a missile program (`vine_beast`); no kind or facing is required.
    pub fn units(&self, ground: &dyn Fn(f32, f32) -> Option<f32>) -> Vec<(u64, String, [f32; 3], f32, crate::map_units::UnitMode)> {
        self.units
            .iter()
            .filter_map(|(&key, t)| {
                let u = &t.unit;
                let mode = t.render_mode()?;
                let y = ground(u.ground_xz[0], u.ground_xz[1])?;
                Some((key, u.monstats.clone(), crate::unit_ray::feet(u.ground_xz, y), t.facing.unwrap_or(0.), mode)) // Unit ray
            })
            .collect()
    }

    /// The (monstats, resolved entity) pairs the tracked units need, once each.
    pub fn kinds(&self) -> std::collections::BTreeSet<(&str, &str)> {
        self.units.values().map(|t| (t.unit.monstats.as_str(), t.unit.entity_path.as_str())).collect()
    }

    /// Trace only. Sample the tracked position under the completed frame's camera.
    pub fn trace_projection(
        &self,
        now_s: f64,
        frame: u64,
        extent: [u32; 2],
        focus: [f32; 2],
        project: impl Fn([f32; 2]) -> Option<[f32; 2]>,
    ) {
        for (&key, tracked) in &self.units {
            monster_admission::projection(key, frame, extent, focus, project(tracked.ground_at(now_s)));
        }
    }

    /// Writes this frame's drawable units into `store` and removes every other key from it. `kind`: where a monstats
    /// kind stands in the host's renderer; `ground`: the resident terrain height at (x, z).
    pub fn stage(&self, now_s: f64, kind: &dyn Fn(&str, &str) -> KindReady, ground: &dyn Fn(f32, f32) -> Option<f32>, store: &mut external_units::ExternalUnits) -> UnitStage {
        let mut out = UnitStage::default();
        let mut drawn = std::collections::BTreeSet::new();
        let mut undrawn = std::collections::BTreeMap::new();
        let trace = monster_admission::enabled();
        for (&key, t) in &self.units {
            let u = &t.unit;
            // A rider follows its mount every frame (its ground and facing; its seat bone when known).
            let mount = t.mount.filter(|k| *k != key).and_then(|k| self.units.get(&k).map(|m| (k, m)));
            let at = match mount {
                Some((_, m)) => m.ground_at(now_s),
                None => t.ground_at(now_s),
            };
            let seat = mount.and_then(|(k, m)| {
                let bone = rider_bone(&m.unit.monstats)?;
                // The Cows stage keeps bone worlds by renderer id.
                crate::map_monfx_bones::bone_world(external_units::external_id(k)?, &bone).map(|w| [w[12], w[13], w[14]])
            });
            // Trigger `shatter` once when a non-boss monster enters `DEATH`/`DEAD` with
            // server-confirmed `state 107` (`shatter`) or `freeze` (`state 1`), before `corpse_hidden`
            // omits the corpse. Classic D2 pre-rolls `state 107` on cold hits while the monster is
            // still alive, so living modes never shatter or hide the unit, and Act/Prime bosses never shatter.
            let dead_or_dying = matches!(u.monmode, 0 | 12);
            #[cfg(feature = "map-particles")]
            let boss_immune = crate::map_particles::castapi::state::shatter::is_boss_immune(&u.monstats);
            #[cfg(not(feature = "map-particles"))]
            let boss_immune = matches!(
                u.monstats.to_ascii_lowercase().as_str(),
                "andariel"
                    | "duriel"
                    | "mephisto"
                    | "diablo"
                    | "diabloclone"
                    | "uberdiablo"
                    | "baalcrab"
                    | "baalclone"
                    | "uberbaal"
                    | "izual"
                    | "uberizual"
            );
            let can_shatter = dead_or_dying && !boss_immune;
            if can_shatter && (u.shattered || u.frozen || t.was_frozen) && !t.shattered_emitted.get() {
                if let Some(y) = ground(at[0], at[1]) {
                    t.shattered_emitted.set(true);
                    #[cfg(feature = "map-particles")]
                    crate::map_particles::castapi::state::shatter::push_frozen_death(
                        key,
                        &u.monstats,
                        crate::unit_ray::feet(at, y),
                    );
                }
            }
            if u.corpse_hidden || (can_shatter && (u.shattered || t.shattered_emitted.get())) {
                continue;
            }
            // Valkyrie/animation/combined.timelines `death` lasts 1.0s and `dead`
            // sets all mesh layers invisible; hide her once the death clip completes so no frozen corpse stays.
            if u.monstats == "valkyrie" && u.monmode == 0 && (now_s - t.mode_since) >= 1.0 {
                continue;
            }
            let readiness = kind(&u.monstats, &u.entity_path);
            let held = match (t.facing, t.render_mode()) {
                (_, None) => Err(UnitHeld::UnsupportedMode),
                (None, _) => Err(UnitHeld::NoFacing),
                (Some(facing), Some(mode)) => match readiness {
                    KindReady::Withheld => Err(UnitHeld::KindNotLoaded),
                    KindReady::Loading => Err(UnitHeld::KindLoading),
                    KindReady::Ready => match ground(at[0], at[1]) {
                        None => Err(UnitHeld::NoGround),
                        Some(y) => Ok((facing, mode, y)),
                    },
                },
            };
            if trace {
                let status = match held {
                    Err(UnitHeld::NoFacing) => "no_facing",
                    Err(UnitHeld::UnsupportedMode) => "unsupported_mode",
                    Err(UnitHeld::KindNotLoaded) => "kind_not_loaded",
                    Err(UnitHeld::KindLoading) => "kind_loading",
                    Err(UnitHeld::NoGround) => "no_ground",
                    Ok(_) => "staged",
                };
                let model = match readiness {
                    KindReady::Ready => "ready",
                    KindReady::Loading => "loading",
                    KindReady::Withheld => "withheld",
                };
                monster_admission::note(key, monster_admission::Phase::Model, model, format_args!(""));
                if let Some(revision) = t.jab {
                    monster_admission::note(key, monster_admission::Phase::Stage, status,
                        format_args!("xz={at:?} mode={} jab={revision} elapsed={:.3}", u.monmode, (now_s - t.mode_since).max(0.)));
                } else {
                    monster_admission::note(key, monster_admission::Phase::Stage, status, format_args!("xz={at:?} mode={} ghostly_mode={:?}", u.monmode, u.ghostly_mode));
                }
            }
            match held {
                Err(why) => {
                    *out.held.entry(why).or_default() += 1;
                    if let Some(y) = ground(at[0], at[1]) {
                        undrawn.insert(key, (crate::unit_ray::feet(at, y), t.drawn_facing(now_s)));
                    }
                }
                Ok((facing, mode, y)) => {
                    // The resolved draw (a skill state clip, or the state kept on a miss, with its own clock).
                    let draw_state = t.draw_state().unwrap_or(crate::sq_state::Drawn { mode, since: t.mode_since, clip: None });
                    let mode = draw_state.mode;
                    let frozen_pose = mode.live()
                        && external_units::monster_states_on()
                        && (t.state_flags & external_units::EXT_STATE_FROZEN) != 0;
                    let clip_t = if frozen_pose {
                        t.state_frozen_clip_t.unwrap_or_else(|| t.clip_t_for_draw(&draw_state, now_s) as f32)
                    } else {
                        t.clip_t_for_draw(&draw_state, now_s) as f32
                    };
                    let unit = external_units::ExternalUnit {
                        monstats: u.monstats.clone(),
                        pos: seat.unwrap_or_else(|| {
                            // Compute the floor contact along the camera ray first, then apply arrival
                            // flight altitude purely in world Y so Tyrael visibly descends from above
                            // instead of shifting along the camera ray at a fixed screen pixel.
                            let mut p = crate::unit_ray::feet(at, y);
                            p[1] += t.descent_height(now_s);
                            p
                        }),
                        facing: match mount {
                            Some((_, m)) => m.drawn_facing(now_s).or(Some(facing)),
                            None => t.drawn_facing(now_s).or(Some(facing)), // The classic turn
                        },
                        mode,
                        clip_t: if u.frozen { t.frozen_clip_t.unwrap_or(clip_t) } else { clip_t },
                        life: u.life,
                        rh: None,
                        sh: None,
                        ghostly_mode: u.ghostly_mode,
                        parts: u.parts.clone(),
                        color_shift: u.color_shift,
                    };
                    if store.set(key, unit) {
                        store.set_state_flags(key, t.state_flags);
                        store.set_clip(key, draw_state.clip);
                        // The running mode fade, while it can still be blending (paused solid while frozen).
                        // No fade when the draw did not change (a miss keeps the current state).
                        let fade = (!(u.frozen || frozen_pose)).then(|| {
                            t.fade
                                .filter(|f| now_s - f.at < FADE_KEEP_S)
                                .filter(|f| (f.mode, f.since, f.clip) != (draw_state.mode, draw_state.since, draw_state.clip))
                                .map(|f| external_units::UnitFade {
                                    from: f.mode,
                                    from_t: (f.clip_at_change + (now_s - f.at).max(0.) * f.rate_scale) as f32,
                                    elapsed: (now_s - f.at).max(0.) as f32,
                                    from_clip: f.clip,
                                })
                        }).flatten();
                        store.set_fade(key, fade);
                        drawn.insert(key);
                        out.drawn += 1;
                    }
                }
            }
        }
        let stale: Vec<u64> = store.iter().map(|(k, _)| k).filter(|k| !drawn.contains(k)).collect();
        for k in stale {
            store.remove(k);
        }
        store.set_undrawn(undrawn);
        out
    }

    /// Tracked monster world pose even when `corpse_hidden` omits the corpse
    /// body from `ExternalUnits`, so `states.txt` 99 (`redeemed`) can still spawn its rising soul VFX on the spot.
    pub fn pose_any(&self, key: u64, now_s: f64, ground: &dyn Fn(f32, f32) -> Option<f32>) -> Option<unit_overlay::OverlayPose> {
        let t = self.units.get(&key)?;
        let at = t.ground_at(now_s);
        let y = ground(at[0], at[1])?;
        let mut pos = crate::unit_ray::feet(at, y);
        pos[1] += t.descent_height(now_s);
        let facing = t.drawn_facing(now_s).or(t.facing).unwrap_or(0.);
        unit_overlay::OverlayPose::new(pos, facing, true)
    }
}

/// The present step of a world frame: the device and queue, the frame's encoder and the finished scene texture.
/// The client copies or presents the texture and records its UI into the same encoder.
/// The texture is in [`WorldFrameHost::presentation`]'s format (`Rgba8Unorm` SDR by
/// default, `Rgba16Float` linear scRGB only after a granted `display_hdr::host_request`). Copy it into the swap
/// image only when `display_hdr::present_copy_ok(texture.format(), swap.format())`; captures go through
/// `display_capture::ToRgba8`.
#[cfg(feature = "gpu")]
pub type Present<'a> = dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture) + 'a;

/// The server-assigned graphical hero of the currently open world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalHero {
    pub player: u32,
    pub class: u8,
    pub ground_hd: [f32; 2],
}

/// Another player unit of this frame (the client's movement lane; act HD like [`LocalHero`]).
#[derive(Clone, Debug, PartialEq)]
pub struct OtherPlayer {
    pub id: u32,
    /// The client's count of 0x59 assignments of this id: a new value draws a new actor.
    pub generation: u32,
    /// playerclass.txt row.
    pub class: u8,
    /// Interpolated toward the server's target, never past it; the actor faces its own motion.
    pub ground_hd: [f32; 2],
    pub pose: OtherPlayerPose,
    /// Worn items (items.txt code, body location `head` / `tors` / `rarm` / `larm`) from the 0x9C/0x9D item feed.
    pub worn: Vec<(String, String)>,
    /// A corpse: the player unit id whose facing it takes when it first draws (HYPOTHESIS, UNRESOLVED).
    pub corpse_of: Option<u32>,
}

/// The pose of an [`OtherPlayer`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OtherPlayerPose {
    /// Walk / run / neutral at the local hero's rule (`HeroMotion`).
    Loco(crate::locomotion::HeroMotion),
    /// The death clip (plrmode DT) once, then dead.
    Death,
    /// The dead clip (plrmode DD) held: a dead player or a corpse.
    Dead,
    /// A cast the server published (0x4C on a unit, 0x4D at a point): the skill's clip of the look's weapon family
    /// (`equip::Actions::for_skill`: its own state, else the generic state of its skills.txt `anim` mode)
    /// plays once per `serial`, facing `target_hd` (act HD like `ground_hd`; None keeps the facing). `stand` is the
    /// locomotion the unit stands in during and after the clip. The packets carry no rate: `rates` are the unit's
    /// cast and attack rates the client derived from the unit's worn items and state stat lists
    /// ([`CastRates`]); None plays the clip at its own rate.
    /// The optional effective level belongs only to this assignment and serial.
    Cast { skill: u32, serial: u32, level: Option<u8>, target_hd: Option<[f32; 2]>, stand: crate::locomotion::HeroMotion, rates: Option<CastRates> },
}

/// The animation rate inputs of another player's cast or attack, derived by the client from what
/// the 1.14d wire sends about that unit (its 0x20 base stats, its 0x9D worn items with their stat lists, its
/// 0xAA / 0xA8 state stat lists). SOURCE (D2MOO `D2Common/src/Units/Units.cpp`, legacy code reconstruction of 1.14d):
/// `UNITS_UpdateCastAnimRateAndVelocity` reads the merged faster cast rate (stat 105) and
/// `UNITS_UpdateAttackAnimRateAndVelocity` the merged attack rate (stat 68, weapon speed included) plus the
/// diminished faster attack rate (stat 93).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CastRates {
    /// The total faster cast rate (stat 105), before the diminishing (`attack::cast_rate_pct` applies it).
    pub fcr: u32,
    pub attack: crate::attack::AttackRates,
}

/// Output-pixel geometry from the staged body of a remote player in one resident frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeerOverheadPixels {
    pub root_px: [f32; 2],
    pub bounds_px: [f32; 4],
}

/// Current connected placement and movement assignment, read independently of a route receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalGroundAssignment {
    pub player: u32,
    pub placement_epoch: u64,
    pub assignment: u64,
}

/// Full identity of a successfully written point leg of one physical press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalGroundLeg {
    pub owner: LocalGroundAssignment,
    pub press: u64,
    pub serial: u64,
}

// crates/world-host: moved from world_host::client::equip (both types live below the world host;
// the orphan rule keeps the impl in this crate). Same gate as client.
#[cfg(feature = "map-viewer")]
impl From<LocalGroundLeg> for crate::map_actor::GroundLegId {
    fn from(leg: LocalGroundLeg) -> Self {
        Self { player: leg.owner.player, placement_epoch: leg.owner.placement_epoch,
            assignment: leg.owner.assignment, press: leg.press, serial: leg.serial }
    }
}

/// Current local pose authority. Whirlwind may present a locomotion row while it owns the body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalGroundPoseOwner {
    Ordinary,
    Whirlwind,
    OtherSpecial,
}

/// The live input's accepted Play receipt for one sample, including ordinary stand at a partial end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalGroundFrame {
    pub confirmed: LocalGroundAssignment,
    pub leg: LocalGroundLeg,
    pub predecessor: Option<LocalGroundLeg>,
    /// Completion returned by the click planner for this exact write.
    pub reached: bool,
    pub pose_owner: LocalGroundPoseOwner,
}

/// A local click endpoint in act subtiles. The planner reports completion against its adjusted target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClickEndpoint {
    /// The planner used intermediate waypoints and its direct player ray to the endpoint was blocked.
    pub detour: bool,
    pub end: [u16; 2],
    /// Present only when the planner supplied its completion result.
    pub reached: Option<bool>,
}

/// Native stage ticket and camera for a successful present callback on the open host.
#[cfg(feature = "map-shadow")]
#[derive(Clone, Copy, Debug)]
pub struct ExternalBodyFrame {
    pub ticket: crate::map_cows::external_body::FrameTicket,
    pub frame: u64,
    pub extent: [u32; 2],
    pub vp: [f32; 16],
}

#[cfg(feature = "map-shadow")]
pub mod whirlwind {
    pub use crate::map_actor::owner_pose::{Assignment, Edge, PoseReceipt, Resident, Write};
}

/// A supported missile revealed by a connected server.
#[derive(Clone, Copy, Debug)]
pub struct RevealedMissile {
    pub missile: u16,
    pub owner: (u8, u32),
    pub ground_xz: [f32; 2],
    pub first_point_xz: Option<[f32; 2]>,
    pub received: std::time::Instant,
    pub expires: std::time::Instant,
}

/// What one [`WorldFrameHost::resize_output`] call did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResizeOutput {
    /// The host has no live resize (the caller keeps the open extent and stretches it).
    Unsupported,
    /// Nothing wanted, or the wanted extent is the current one.
    Idle,
    /// Targets for the wanted extent are being prepared, or the queue was busy; call again next frame.
    Pending,
    /// The scene and the surface now use this output extent (published to `extent::ext`).
    Committed([u32; 2]),
    /// The wanted extent was refused (the reason); the open extent stays until a different extent is wanted.
    Rejected(String),
}

/// One active player state. A remote assignment is the 0x59 generation, a local one
/// comes from the HUD. Activation changes even for an off/on between render frames.
#[derive(Clone, Debug, PartialEq)]
pub struct DruidState {
    pub player: u32,
    pub remote_generation: Option<u32>,
    pub activation: u64,
    pub skill: u32,
    /// New 249 points in receipt order, in act HD on the client/host boundary.
    pub meteors_xz: Vec<[f32; 2]>,
}

/// A server skill event (`0xA3`, `SUNITMSG_QueueSkillEvent`) of a player
/// ([`WorldFrameHost::skill_event`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkillEvent {
    /// skills.txt row id.
    pub skill: u32,
    /// 0xA3 `param` byte (charge tier 1..=3).
    pub param: u8,
    /// Another player that caused it, with its HD ground (x, z) (None: the local hero).
    pub caster: Option<(u32, [f32; 2])>,
    /// The target unit's id (None: the event has none).
    pub target: Option<u32>,
    /// HD ground (x, z) of the target unit, else of the event's point (None: unknown).
    pub at_xz: Option<[f32; 2]>,
}

/// A server fact about a hydra unit ([`WorldFrameHost::hydra`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HydraEvent {
    /// `0xAC` of species 0..2 (monstats hydra1..hydra3) at HD ground (x, z).
    Spawn { id: u32, species: u8, at_xz: [f32; 2] },
    /// The unit's skill command; `aim_xz` = its target unit's or point's HD ground (None: target unknown).
    Attack { id: u32, aim_xz: Option<[f32; 2]> },
    /// DEATH mode (`death`) or removal.
    End { id: u32, death: bool },
}

/// The held cast of the local player ([`WorldFrameHost::player_held`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerHeld {
    /// skills.txt row id.
    pub skill: u32,
    /// HD ground (x, z) of the last sent held target (the act HD the client hands over, as `PlayerCast`).
    pub aim_xz: [f32; 2],
}

/// One presented cast of the local player ([`WorldFrameHost::player_cast`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerCast {
    /// skills.txt row id.
    pub skill: u32,
    /// HD ground (x, z) of the target: the target unit's or point's server subtile through the client's `ground_hd`.
    pub target_xz: [f32; 2],
}

/// One item-effect cast (0x99 / 0x9A) of any unit ([`WorldFrameHost::item_cast`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemCast {
    pub caster: unit_overlay::StagedOverlayOwner,
    pub skill: u32,
    pub level: u32,
    /// Act HD (x, z) of the caster, converted like [`PlayerCast::target_xz`].
    pub origin_xz: [f32; 2],
    /// Act HD (x, z) of the target; `origin_xz` for a cast on the caster.
    pub target_xz: [f32; 2],
}

static LOCAL_SKILL_LEVELS: std::sync::Mutex<std::collections::BTreeMap<u32, u8>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// The confirmed effective level (hard points + reported bonus) of a local cast of `skill`, noted at the
/// send. The warcry rings' do func 25 velocity adder (`cltcalc1`, Howl `ln12-par1`) reads it; None: the level-1 speed.
pub fn note_local_skill_level(skill: u32, level: Option<u8>) {
    if let Ok(mut levels) = LOCAL_SKILL_LEVELS.lock() {
        match level {
            Some(level) => {
                levels.insert(skill, level);
            }
            None => {
                levels.remove(&skill);
            }
        }
    }
    #[cfg(feature = "map-particles")]
    crate::classfx::war_cry_presentation::note_local_level(skill, level);
    #[cfg(feature = "map-shadow")]
    crate::shapeshift::note_local_level(skill, level);
}

/// Returns the last noted effective level of a local cast of `skill`, if any.
pub fn local_skill_level(skill: u32) -> Option<u8> {
    LOCAL_SKILL_LEVELS.lock().ok().and_then(|levels| levels.get(&skill).copied())
}

/// Clears all noted local skill levels (called on world open/leave).
pub fn clear_local_skill_levels() {
    if let Ok(mut levels) = LOCAL_SKILL_LEVELS.lock() {
        levels.clear();
    }
}

/// Echoing Strike uses learned points in Mirrored Blades independently of
/// the effective rank reported for a Mirrored Blades cast.
pub fn note_echo_synergy(hard: Option<u8>) {
    #[cfg(feature = "map-particles")]
    crate::classfx::warlock_blades::note_echo_synergy(hard);
    let _ = hard;
}

/// Record the typed unit target `(unit_type, unit_id)` of a local Enchant (52) cast (`None` = self/ground).
pub fn note_enchant_target(target: Option<(u8, u32)>) {
    #[cfg(feature = "map-particles")]
    crate::map_particles::castapi::state::note_enchant_target(target);
    #[cfg(not(feature = "map-particles"))]
    let _ = target;
}

static PLAYER_BUSY_HINT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// ord26 addendum: publish the latest `WorldFrameHost::player_busy()` state so scripted holds
/// observe the exact same FCR cast-clip busy transition as real mouse holds without modifying `window.rs`.
pub fn note_player_busy(busy: bool) {
    PLAYER_BUSY_HINT.store(busy, std::sync::atomic::Ordering::Relaxed);
}

pub fn player_busy_hint() -> bool {
    PLAYER_BUSY_HINT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Current server-assigned owner of the local War Cry presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalWarCryOwner {
    pub player: u32,
    pub assignment: u64,
}

/// The installed one-shot at the grounded origin of a bound local War Cry travel release.
#[derive(Clone, Copy, Debug)]
pub struct LocalWarCryTravel {
    pub owner: LocalWarCryOwner,
    pub sound: &'static str,
    pub world_hd: [f32; 3],
}

#[cfg(feature = "map-shadow")]
pub mod actors;

#[cfg(test)]
mod hireling_interruption;

#[cfg(test)]
mod tests {
    use super::*;

    /// Tiny authored fixture (no game data): a Blood Moor open as a host would send it.
    fn fixture() -> WorldOpenOptions {
        WorldOpenOptions { root: PathBuf::from("D2R"), extent: [1920, 1080], backend: "dx12".into(), seed: 0x1160, level: "Blood Moor".into(), difficulty: "normal".into() }
    }

    #[test]
    fn open_check_refuses_what_no_world_opens() {
        assert_eq!(fixture().check(), Ok(()));
        assert_eq!(WorldOpenOptions { difficulty: "2".into(), backend: "vulkan".into(), ..fixture() }.check(), Ok(()));
        assert_eq!(WorldOpenOptions { difficulty: "2".into(), backend: "metal".into(), ..fixture() }.check(), Ok(()));
        assert!(WorldOpenOptions { extent: [0, 1080], ..fixture() }.check().is_err());
        assert!(WorldOpenOptions { backend: "gl".into(), ..fixture() }.check().is_err());
        assert!(WorldOpenOptions { difficulty: "torment".into(), ..fixture() }.check().is_err());
        assert!(WorldOpenOptions { level: " ".into(), ..fixture() }.check().is_err());
    }

    /// Act-change fixture (authored, no game data): the client's open request (`open_request`: the `0x03` area as a
    /// levels.txt id) for Act I Rogue Encampment (level 1), then the server's act load into Act II Lut Gholein
    /// (level 40) with the same seed, difficulty, root, extent and backend.
    #[test]
    fn level_change_reopens_an_act_change_and_refuses_process_fixed_inputs() {
        let act1 = WorldOpenOptions { level: "1".into(), ..fixture() };
        let act2 = WorldOpenOptions { level: "40".into(), ..act1.clone() };
        assert_eq!(level_change(&act1, &act2), LevelChange::Reopen);
        assert_eq!(level_change(&act2, &act1), LevelChange::Reopen);
        assert_eq!(level_change(&act1, &act1.clone()), LevelChange::Same);
        assert_eq!(level_change(&act1, &WorldOpenOptions { seed: 0x1161, ..act1.clone() }), LevelChange::Reopen);
        assert_eq!(level_change(&act1, &WorldOpenOptions { difficulty: "nightmare".into(), ..act1.clone() }), LevelChange::Reopen);
        for fixed in [
            WorldOpenOptions { extent: [2560, 1440], ..act2.clone() },
            WorldOpenOptions { root: PathBuf::from("D2R-other"), ..act2.clone() },
            WorldOpenOptions { backend: "vulkan".into(), ..act2.clone() },
            WorldOpenOptions { difficulty: "torment".into(), ..act2.clone() },
            WorldOpenOptions { level: String::new(), ..act2.clone() },
        ] {
            assert!(matches!(level_change(&act1, &fixed), LevelChange::Refused(_)), "{fixed:?}");
        }
    }

    #[test]
    fn server_keys_stay_below_the_external_bit() {
        assert_eq!(server_key(0, 7), Some(7));
        assert_eq!(server_key(3, 0xFFFF_FFFF), Some((3 << 32) | 0xFFFF_FFFF));
        let top = server_key((1 << 30) - 1, u32::MAX).unwrap();
        assert!(top < external_units::EXTERNAL_BIT);
        assert!(external_units::external_id(top).is_some());
        assert_eq!(server_key(1 << 30, 0), None);
        assert_eq!(server_unit(server_key(3, 0xFFFF_FFFF).unwrap()), Some((0xFFFF_FFFF, 3)));
        assert_eq!(server_unit(external_units::EXTERNAL_BIT | 7), None);
    }

    /// Authored unit (no game data): fallen1 at HD (100, 200), neutral (monmode row 1), no walk, no parts.
    pub(super) fn unit(id: u32, generation: u32) -> WorldUnit {
        WorldUnit { server_id: id, generation, monstats: "fallen1".into(), entity_path: "data/hd/character/enemy/fallen1.json".into(), ground_xz: [100., 200.], destination_xz: None, speed_xz: None, facing: None, monmode: 1, corpse_hidden: false, mode_token: 0, skill: None, life: 1., hit_class: None, ghostly_mode: None, parts: None, color_shift: None, frozen: false, shattered: false }
    }

    fn loaded(m: &str, _: &str) -> KindReady {
        if m == "fallen1" {
            KindReady::Ready
        } else {
            KindReady::Withheld
        }
    }

    fn flat(_: f32, _: f32) -> Option<f32> {
        Some(5.)
    }

    /// A rider (`Mount`) draws at its walking mount's ground with the mount's facing; dismounted (None) or with
    /// its mount gone it draws at its own ground again; a mount link to an unknown unit is ignored.
    #[test]
    fn rider_follows_its_mount() {
        use WorldUnitCommand::{Mount, Remove, Spawn};
        let mut world = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let ready = |_: &str, _: &str| KindReady::Ready;
        let beast = WorldUnit { monstats: "siegebeast1".into(), entity_path: "data/hd/character/enemy/siegebeast1.json".into(), ground_xz: [0., 0.], destination_xz: Some([100., 0.]), speed_xz: Some(10.), monmode: 2, ..unit(7, 1) };
        let imp = WorldUnit { monstats: "imp1".into(), entity_path: "data/hd/character/enemy/imp1.json".into(), ground_xz: [500., 500.], facing: Some(2.0), ..unit(8, 3) };
        let (bk, ik) = (beast.key().unwrap(), imp.key().unwrap());
        world.apply(vec![Spawn(beast), Spawn(imp), Mount { server_id: 8, generation: 3, mount: Some((7, 1)) }], 0.);
        world.stage(2., &ready, &flat, &mut store);
        let (b, i) = (store.get(bk).unwrap().clone(), store.get(ik).unwrap().clone());
        assert_eq!(b.pos, crate::unit_ray::feet([20., 0.], 5.), "the beast walked");
        assert_eq!((i.pos, i.facing), (b.pos, b.facing), "the rider sits at the mount");
        world.apply(vec![Mount { server_id: 8, generation: 3, mount: None }], 2.);
        world.stage(2.5, &ready, &flat, &mut store);
        assert_eq!(store.get(ik).unwrap().pos, crate::unit_ray::feet([500., 500.], 5.), "dismounted");
        world.apply(vec![Mount { server_id: 8, generation: 3, mount: Some((7, 1)) }, Remove { server_id: 7, generation: 1 }], 3.);
        world.stage(3.5, &ready, &flat, &mut store);
        assert_eq!(store.get(ik).unwrap().pos, crate::unit_ray::feet([500., 500.], 5.), "the mount is gone");
        world.apply(vec![Mount { server_id: 8, generation: 3, mount: Some((99, 1)) }], 4.);
        world.stage(4.5, &ready, &flat, &mut store);
        assert_eq!(store.get(ik).unwrap().pos, crate::unit_ray::feet([500., 500.], 5.), "unknown mount");
        // The Cows stage keeps the mount's seat bone world under its renderer id; the rider sits on it.
        let beast2 = WorldUnit { monstats: "siegebeast1".into(), entity_path: "data/hd/character/enemy/siegebeast1.json".into(), ground_xz: [0., 0.], ..unit(7, 2) };
        let bk2 = beast2.key().unwrap();
        world.apply(vec![Spawn(beast2), Mount { server_id: 8, generation: 3, mount: Some((7, 2)) }], 5.);
        let mut seat = glam::Mat4::IDENTITY.to_cols_array();
        seat[12..15].copy_from_slice(&[1., 12., 2.]);
        let bone = rider_bone("siegebeast1").unwrap();
        crate::map_monfx_bones::put(external_units::external_id(bk2).unwrap(), "siegebeast1", &|n| (n == bone).then_some(0), &[seat], &glam::Mat4::IDENTITY.to_cols_array());
        world.stage(5.5, &ready, &flat, &mut store);
        assert_eq!(store.get(ik).unwrap().pos, [1., 12., 2.], "on the seat bone");
    }

    /// Installed data: the bones of the mount skeletons (Siege Beast, Barricade Tower) and the imp with their bind
    /// position; every `rider_attach*` bone of a mount is the seat [`RIDER_BONES`] names for it.
    #[test]
    #[ignore = "needs the installed game files (D2R_GAME_FILES)"]
    fn installed_mount_skeleton_bones() {
        let game = d2r_assets::gamefiles::require();
        let mut missing = Vec::new();
        for kind in ["siegebeast1", "barricadetower", "imp1"] {
            let entity = game.read(&format!("data/hd/character/enemy/{kind}.json")).unwrap();
            let definition = d2r_assets::actor::read_actor_definition(&entity, "lit").unwrap();
            let bytes = game.read(&definition.skeleton).unwrap();
            let s = d2r_assets::skeleton::read_skeleton(&mut d2r_assets::gr2::Reader::new(&bytes).unwrap()).unwrap();
            for (i, b) in s.bones.iter().enumerate() {
                let w = glam::Mat4::from_cols_array(&b.inverse).inverse();
                let t = w.w_axis;
                println!("MOUNT {kind} bone {i} {} parent {} bind ({:.3}, {:.3}, {:.3})", b.name, b.parent, t.x, t.y, t.z);
            }
            let seat = RIDER_BONES.iter().find(|(k, _)| kind.starts_with(k)).map(|(_, b)| *b);
            if let Some(seat) = seat {
                assert!(s.bones.iter().any(|b| b.name.eq_ignore_ascii_case(seat)), "{kind}: seat bone {seat} not in the skeleton");
            }
            for b in s.bones.iter().filter(|b| b.name.to_ascii_lowercase().starts_with("rider_attach")) {
                if seat != Some(b.name.as_str()) {
                    missing.push(format!("{kind}: {}", b.name));
                }
            }
        }
        assert!(missing.is_empty(), "rider bones without a seat entry: {missing:?}");
    }

    /// town_b (HirelingJab donor `hireling_jab_owns_only_the_keyed_clip_clock`, carried as a host command).
    #[test]
    fn hireling_jab_owns_only_the_keyed_clip_clock() {
        use crate::map_units::UnitMode as Mode;
        use WorldUnitCommand::{HirelingJab, Remove, Spawn, Update};
        let mut world = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let ready = |_: &str, _: &str| KindReady::Ready;
        let jab = WorldUnit {
            monstats: "act2hire".into(),
            entity_path: "data/hd/character/enemy/act2hire.json".into(),
            facing: Some(0.75),
            monmode: 2,
            ..unit(1, 2)
        };
        let key = jab.key().unwrap();
        let revision = |revision| HirelingJab { server_id: 1, generation: 2, revision };
        let tracked = |unit: WorldUnit, jab| Tracked { unit, facing: None, mode_since: 0., mode_clip_base: 0., mode_rate_since: 0., attack_rate_pct: None, cast_rate_pct: None, moved_since: 0., jab, fade: None, held: Vec::new(), turn: None, frozen_clip_t: None, was_frozen: false, shattered_emitted: std::cell::Cell::new(false), state_flags: 0, state_frozen_clip_t: None, mount: None, hit_refresh: None, descent: None };
        assert_eq!(external_units::mode_from_monmode(11), None);
        assert_eq!(tracked(WorldUnit { monmode: 11, ..jab.clone() }, None).render_mode(), None);
        assert_eq!(tracked(unit(1, 2), Some(1)).render_mode(), Some(Mode::Neutral));
        assert_eq!(tracked(WorldUnit { monmode: 0, ..jab.clone() }, Some(1)).render_mode(), Some(Mode::Death));
        assert_eq!(world.apply(vec![revision(Some(1))], 0.5).refused, [(1, 2, "jab without a spawn")]);
        assert!(world.apply(vec![Spawn(jab.clone()), revision(Some(1))], 1.).hits.is_empty());
        world.stage(1.125, &ready, &flat, &mut store);
        let pose = store.get(key).unwrap();
        assert_eq!((pose.mode, pose.clip_t), (Mode::HirelingJab, 0.125));

        // A placement under the same receipt keeps the clip clock.
        let placed = WorldUnit { ground_xz: [101., 202.], life: 0.75, ..jab };
        assert!(world.apply(vec![Update(placed.clone()), revision(Some(1))], 1.125).hits.is_empty());
        world.stage(1.25, &ready, &flat, &mut store);
        let pose = store.get(key).unwrap();
        assert_eq!((pose.mode, pose.clip_t, pose.life), (Mode::HirelingJab, 0.25, 0.75));
        world.apply(vec![Update(placed.clone()), revision(Some(2))], 1.25);
        world.stage(1.375, &ready, &flat, &mut store);
        assert_eq!(store.get(key).unwrap().clip_t, 0.125);

        let stop = WorldUnit { monmode: 1, ..placed };
        world.apply(vec![Update(stop.clone()), revision(None)], 1.5);
        world.stage(1.625, &ready, &flat, &mut store);
        assert_eq!((store.get(key).unwrap().mode, store.get(key).unwrap().clip_t), (Mode::Neutral, 0.125));
        let replacement = WorldUnit { generation: 3, ..stop };
        let next_key = replacement.key().unwrap();
        world.apply(vec![Remove { server_id: 1, generation: 2 }, Spawn(replacement)], 2.);
        world.stage(2., &ready, &flat, &mut store);
        assert!(store.get(key).is_none());
        assert_eq!(store.get(next_key).unwrap().mode, Mode::Neutral);
    }

    /// The heading helpers invert each other on every one of the 64 classic directions.
    #[test]
    fn move_facing_and_heading_round_trip() {
        for h in 0..64u8 {
            assert_eq!(heading_of(facing_of_heading(f32::from(h))), h, "{h}");
        }
        // The mid-step facing sits between its two neighbours.
        let mid = facing_of_heading(10.5);
        assert!((mid - (facing_of_heading(10.) + facing_of_heading(11.)) / 2.).abs() < 1e-5);
    }

    /// A monster facing change turns by the classic law at 25 Hz (21 steps: step 8, three frames), the drawn
    /// facing moves between frames, and the exact facing is drawn once the turn is done. Death snaps.
    #[test]
    fn move_monster_facing_turns_by_the_classic_law() {
        use WorldUnitCommand::{Spawn, Update};
        let mut world = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let f0 = facing_of_heading(0.);
        let f1 = facing_of_heading(21.);
        let start = WorldUnit { facing: Some(f0), ..unit(1, 2) };
        let key = start.key().unwrap();
        world.apply(vec![Spawn(start.clone())], 1.);
        world.apply(vec![Update(WorldUnit { facing: Some(f1), ..start.clone() })], 2.);
        let drawn = |world: &WorldUnits, store: &mut external_units::ExternalUnits, at: f64| {
            world.stage(at, &loaded, &flat, store);
            store.get(key).unwrap().facing.unwrap()
        };
        let near = |a: f32, b: f32| ((a - b + std::f32::consts::PI).rem_euclid(2. * std::f32::consts::PI) - std::f32::consts::PI).abs() < 1e-4;
        assert!(near(drawn(&world, &mut store, 2.), f0));
        // Half a frame in: halfway from 0 to 8. One and a half frames: halfway from 8 to 16. Then 16 -> 21.
        assert!(near(drawn(&world, &mut store, 2.02), facing_of_heading(4.)));
        assert!(near(drawn(&world, &mut store, 2.06), facing_of_heading(12.)));
        assert!(near(drawn(&world, &mut store, 2.1), facing_of_heading(18.5)));
        assert_eq!(drawn(&world, &mut store, 2.125), f1);
        // A change mid-turn starts from where the law is; a dying unit snaps.
        world.apply(vec![Update(WorldUnit { facing: Some(f0), ..start.clone() })], 3.);
        // 21 -> 0 turns by -8 (21, 13, 5, 0); at 1.5 frames it stands on 13 and the new target 21 turns by 1 from there.
        world.apply(vec![Update(WorldUnit { facing: Some(f1), ..start.clone() })], 3.06);
        assert!(near(drawn(&world, &mut store, 3.06), facing_of_heading(13.)));
        assert!(near(drawn(&world, &mut store, 3.08), facing_of_heading(13.5)));
        world.apply(vec![Update(WorldUnit { facing: Some(f0), monmode: 0, ..start })], 4.);
        assert_eq!(drawn(&world, &mut store, 4.), f0);
    }

    /// The Jab end sends the mode Update and the Jab clear in one batch; the Update restart stages the
    /// outgoing Jab at its own clip time and the clear keeps it (it used to restage it from the Jab's first pose).
    #[test]
    fn move_jab_end_fades_out_from_the_jab_pose_it_reached() {
        use crate::map_units::UnitMode as Mode;
        use WorldUnitCommand::{HirelingJab, Spawn, Update};
        let mut world = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let ready = |_: &str, _: &str| KindReady::Ready;
        let hire = WorldUnit {
            monstats: "act2hire".into(),
            entity_path: "data/hd/character/enemy/act2hire.json".into(),
            facing: Some(0.75),
            monmode: 14,
            mode_token: 1,
            ..unit(1, 2)
        };
        let jab = |revision| HirelingJab { server_id: 1, generation: 2, revision };
        world.apply(vec![Spawn(hire.clone()), jab(Some(1))], 1.);
        world.apply(vec![Update(WorldUnit { monmode: 1, mode_token: 2, ..hire }), jab(None)], 1.6);
        world.stage(1.65, &ready, &flat, &mut store);
        let fades = store.fades();
        let fade = fades.values().next().copied().unwrap();
        assert_eq!(fade.from, Mode::HirelingJab);
        assert!((fade.from_t - 0.65).abs() < 1e-5, "{fade:?}"); // the Jab clock at the stage, not 0.05
        assert!((fade.elapsed - 0.05).abs() < 1e-5, "{fade:?}");
    }

    /// A server unit in SQ draws its (used skill, step 0) state clip from the cast start; a miss keeps the
    /// state it drew, with its clock and no fade; a new cast restarts the clip; SC takes the skill state first.
    #[test]
    fn sq_sequence_mode_draws_the_skill_state_or_keeps_the_current_one() {
        use crate::map_units::UnitMode as Mode;
        use WorldUnitCommand::{Spawn, Update};
        crate::sq_state::register_skill_clips("sq-wf-shaman", vec![(181, "attack2"), (157, "cast")]);
        crate::sq_state::register_skill_clips("sq-wf-maggot", vec![]);
        let ready = |_: &str, _: &str| KindReady::Ready;
        let shaman = WorldUnit { monstats: "sq-wf-shaman".into(), facing: Some(0.5), monmode: 1, mode_token: 1, ..unit(3, 1) };
        let key = shaman.key().unwrap();
        let mut world = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        world.apply(vec![Spawn(shaman.clone())], 1.);
        // Hit: Resurrect (181) in SQ.
        world.apply(vec![Update(WorldUnit { monmode: 14, mode_token: 2, skill: Some(181), ..shaman.clone() })], 2.);
        world.stage(2.25, &ready, &flat, &mut store);
        let u = store.get(key).unwrap();
        assert_eq!((u.mode, u.clip_t), (Mode::HirelingJab, 0.25));
        assert_eq!(store.clips().get(&(key | external_units::EXTERNAL_BIT)), Some(&"attack2"));
        let fade = store.fades().values().next().copied().unwrap();
        assert_eq!((fade.from, fade.from_clip), (Mode::Neutral, None), "the neutral it left fades out");
        // Restart: a new cast of the same skill (new token) starts the clip again.
        world.apply(vec![Update(WorldUnit { monmode: 14, mode_token: 3, skill: Some(181), ..shaman.clone() })], 3.);
        world.stage(3.1, &ready, &flat, &mut store);
        assert!((store.get(key).unwrap().clip_t - 0.1).abs() < 1e-6);
        let fade = store.fades().values().next().copied().unwrap();
        assert_eq!((fade.from, fade.from_clip), (Mode::HirelingJab, Some("attack2")));
        // Miss after the hit: an unbound skill keeps the attack2 clip and its clock; nothing fades.
        world.apply(vec![Update(WorldUnit { monmode: 14, mode_token: 4, skill: Some(999), ..shaman.clone() })], 3.5);
        world.stage(3.6, &ready, &flat, &mut store);
        let u = store.get(key).unwrap();
        assert_eq!(u.mode, Mode::HirelingJab);
        assert!((u.clip_t - 0.6).abs() < 1e-6, "the held cast's clock: {}", u.clip_t);
        assert_eq!(store.clips().len(), 1);
        assert!(store.fades().is_empty(), "a miss keeps the state: no fade");
        // SC: the skill state first (157 -> cast), else the kind's own cast clip.
        world.apply(vec![Update(WorldUnit { monmode: 7, mode_token: 5, skill: Some(157), ..shaman.clone() })], 4.);
        world.stage(4.0, &ready, &flat, &mut store);
        assert_eq!(store.clips().values().copied().collect::<Vec<_>>(), ["cast"]);
        world.apply(vec![Update(WorldUnit { monmode: 7, mode_token: 6, skill: None, ..shaman.clone() })], 5.);
        world.stage(5.0, &ready, &flat, &mut store);
        assert_eq!((store.get(key).unwrap().mode, store.clips().len()), (Mode::Cast, 0));

        // Miss with no skill state at all (Maggot Queen MagottLay 163): the walk goes on from its own start.
        let maggot = WorldUnit { monstats: "sq-wf-maggot".into(), facing: Some(0.5), monmode: 2, mode_token: 1, ..unit(4, 1) };
        let mkey = maggot.key().unwrap();
        world.apply(vec![Spawn(maggot.clone())], 1.);
        world.apply(vec![Update(WorldUnit { monmode: 14, mode_token: 2, skill: Some(163), ..maggot.clone() })], 2.);
        world.stage(2.5, &ready, &flat, &mut store);
        let u = store.get(mkey).unwrap();
        assert_eq!((u.mode, u.clip_t), (Mode::Walk, 1.5));
        assert!(!store.clips().contains_key(&(mkey | external_units::EXTERNAL_BIT)));
        assert!(!store.fades().contains_key(&(mkey | external_units::EXTERNAL_BIT)));
    }

    #[test]
    fn resolved_town_npc_neutral_keeps_position_asset_and_generation() {
        let mut world = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let path = "data/hd/character/npc/charsi.json";
        let npc = WorldUnit {
            monstats: "charsi".into(), entity_path: path.into(),
            ground_xz: [8000., 9800.], facing: Some(0.75), ..unit(7, 1)
        };
        let key = npc.key().unwrap();
        let stale = WorldUnit {
            entity_path: "data/hd/character/enemy/charsi.json".into(), ground_xz: [1., 2.], ..npc.clone()
        };
        world.apply(vec![WorldUnitCommand::Spawn(npc.clone())], 1.);
        assert_eq!(world.apply(vec![WorldUnitCommand::Update(stale.clone())], 2.).refused,
            [(7, 1, "asset changed within a spawn")]);
        assert_eq!(world.apply(vec![WorldUnitCommand::Spawn(stale)], 2.).refused,
            [(7, 1, "asset changed within a spawn")]);
        let ready = |kind: &str, asset: &str| if (kind, asset) == ("charsi", path) {
            KindReady::Ready
        } else {
            KindReady::Withheld
        };
        let withheld = |_: &str, _: &str| KindReady::Withheld;
        assert_eq!(world.stage(2., &withheld, &flat, &mut store).drawn, 0);
        assert_eq!(world.stage(2., &ready, &flat, &mut store).drawn, 1);
        let actor = store.get(key).unwrap();
        assert_eq!((actor.pos, actor.facing, actor.mode), ([8000., 5., 9800.], Some(0.75), crate::map_units::UnitMode::Neutral));
        let bounds = UnitBounds::of_external(&[(key, [5., 6., 20., 25.])]);
        assert_eq!((bounds[0].server_id, bounds[0].generation), (7, 1));

        let next = WorldUnit { generation: 2, facing: None, ..npc.clone() };
        world.apply(vec![WorldUnitCommand::Remove { server_id: 7, generation: 1 }, WorldUnitCommand::Spawn(next)], 3.);
        assert_eq!(world.apply(vec![WorldUnitCommand::Update(npc)], 4.).refused,
            [(7, 1, "update without a spawn")]);
        assert_eq!(world.stage(4., &ready, &flat, &mut store).held.get(&UnitHeld::NoFacing), Some(&1));
        assert!(store.get(key).is_none());
        world.apply(vec![WorldUnitCommand::Reset], 5.);
        assert_eq!(world.stage(5., &ready, &flat, &mut store).drawn, 0);
    }

    #[test]
    fn move_frozen_monster_pauses_clip_and_shatters_on_death() {
        use WorldUnitCommand::{Spawn, Update};
        let mut world = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let base = WorldUnit { facing: Some(0.0), monmode: 2, color_shift: Some(108), ..unit(9, 1) };
        let key = base.key().unwrap();
        world.apply(vec![Spawn(base.clone())], 1.0);
        world.stage(1.4, &loaded, &flat, &mut store);
        assert!((store.get(key).unwrap().clip_t - 0.4).abs() < 1e-5);
        // Freeze latches clip_t solid at 0.5 s and holds it across later frames.
        world.apply(vec![Update(WorldUnit { frozen: true, ..base.clone() })], 1.5);
        world.stage(2.5, &loaded, &flat, &mut store);
        assert!((store.get(key).unwrap().clip_t - 0.5).abs() < 1e-5, "frozen animation stays paused");
        // Frozen death shatters and hides the corpse cleanly.
        world.apply(vec![Update(WorldUnit { monmode: 0, frozen: true, shattered: true, ..base })], 2.6);
        assert_eq!(world.stage(2.6, &loaded, &flat, &mut store).drawn, 0);
        assert!(store.get(key).is_none());
    }

    #[test]
    fn living_shatter_state_and_boss_cold_death_keep_unit_visible() {
        use WorldUnitCommand::{Spawn, Update};
        let mut world = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let fallen = WorldUnit { facing: Some(0.0), monmode: 2, shattered: true, ..unit(20, 1) };
        let meph = WorldUnit {
            facing: Some(0.0),
            monmode: 2,
            monstats: "mephisto".into(),
            entity_path: "data/hd/character/enemy/mephisto.json".into(),
            shattered: true,
            ..unit(21, 1)
        };
        let fk = fallen.key().unwrap();
        let mk = meph.key().unwrap();
        let all_ready = |_: &str, _: &str| KindReady::Ready;
        // Classic D2 pre-rolls state 107 (`shatter`) while living on cold hits: neither unit hides while alive.
        world.apply(vec![Spawn(fallen.clone()), Spawn(meph.clone())], 1.0);
        assert_eq!(world.stage(1.2, &all_ready, &flat, &mut store).drawn, 2);
        assert!(store.get(fk).is_some() && store.get(mk).is_some());
        // Entering DEATH (`monmode: 0`): regular monster shatters and hides; boss (`mephisto`) keeps its death animation.
        world.apply(
            vec![
                Update(WorldUnit { monmode: 0, ..fallen }),
                Update(WorldUnit { monmode: 0, frozen: true, ..meph }),
            ],
            2.0,
        );
        assert_eq!(world.stage(2.3, &all_ready, &flat, &mut store).drawn, 1);
        assert!(store.get(fk).is_none(), "regular monster shatters on cold death");
        let drawn_meph = store.get(mk).expect("boss keeps death animation even with cold shatter state");
        assert_eq!(drawn_meph.mode, crate::map_units::UnitMode::Death);
    }

    #[test]
    fn units_spawn_walk_update_and_remove_into_the_store() {
        let mut w = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let walker = WorldUnit { destination_xz: Some([100., 210.]), monmode: 2, mode_token: 40, ..unit(7, 1) };
        let f = w.apply(vec![WorldUnitCommand::Spawn(walker.clone()), WorldUnitCommand::Spawn(unit(8, 1))], 10.);
        assert_eq!((f.spawned, f.refused.len()), (2, 0));
        let s = w.stage(10.5, &loaded, &flat, &mut store);
        // The walker faces its destination (+z: atan2(10, 0)); the unit that never walked has no facing: held.
        assert_eq!((s.drawn, s.held.get(&UnitHeld::NoFacing)), (1, Some(&1)));
        let k7 = server_key(1, 7).unwrap();
        let drawn = store.get(k7).unwrap();
        assert_eq!((drawn.pos, drawn.mode, drawn.clip_t), ([100., 5., 200.], crate::map_units::UnitMode::Walk, 0.5));
        assert!((drawn.facing.unwrap() - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert_eq!(store.len(), 1);

        // Stop (neutral, no destination): the facing is kept, the clip restarts with the new mode.
        let stop = WorldUnit { ground_xz: [100., 210.], destination_xz: None, monmode: 1, mode_token: 90, ..walker.clone() };
        assert_eq!(w.apply(vec![WorldUnitCommand::Update(stop.clone())], 11.).updated, 1);
        w.stage(11.25, &loaded, &flat, &mut store);
        let drawn = store.get(k7).unwrap();
        assert_eq!((drawn.mode, drawn.clip_t, drawn.pos), (crate::map_units::UnitMode::Neutral, 0.25, [100., 5., 210.]));
        assert!((drawn.facing.unwrap() - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        // Same mode and token again (a life update): the clip keeps running.
        w.apply(vec![WorldUnitCommand::Update(WorldUnit { life: 0.5, ..stop })], 12.);
        w.stage(12.5, &loaded, &flat, &mut store);
        assert_eq!((store.get(k7).unwrap().clip_t, store.get(k7).unwrap().life), (1.5, 0.5));

        // Removal empties the store at the next stage.
        assert_eq!(w.apply(vec![WorldUnitCommand::Remove { server_id: 7, generation: 1 }], 13.).removed, 1);
        w.stage(13., &loaded, &flat, &mut store);
        assert!(store.is_empty());
    }

    /// A drawn-mode change stages the outgoing mode's clock and the time since the change, until
    /// FADE_KEEP_S; a same-mode update stages none.
    #[test]
    fn move_a_mode_change_stages_the_outgoing_mode_for_the_crossfade() {
        use crate::map_units::UnitMode;
        let mut w = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let walker = WorldUnit { destination_xz: Some([100., 210.]), monmode: 2, mode_token: 40, ..unit(7, 1) };
        w.apply(vec![WorldUnitCommand::Spawn(walker.clone())], 10.);
        w.stage(10.5, &loaded, &flat, &mut store);
        let id = external_units::external_id(server_key(1, 7).unwrap()).unwrap();
        assert!(store.fades().is_empty(), "a spawn has nothing to fade from");
        let attack = WorldUnit { monmode: 4, mode_token: 90, ..walker.clone() };
        w.apply(vec![WorldUnitCommand::Update(attack.clone())], 11.);
        w.stage(11.05, &loaded, &flat, &mut store);
        let f = store.fades()[&id];
        assert_eq!(f.from, UnitMode::Walk);
        assert!((f.from_t - 1.05).abs() < 1e-5 && (f.elapsed - 0.05).abs() < 1e-5, "{f:?}");
        w.apply(vec![WorldUnitCommand::Update(WorldUnit { life: 0.5, ..attack })], 11.1);
        w.stage(11.2, &loaded, &flat, &mut store);
        assert_eq!(store.fades()[&id].from, UnitMode::Walk, "a life update keeps the running fade");
        w.stage(11. + FADE_KEEP_S, &loaded, &flat, &mut store);
        assert!(store.fades().is_empty());
        w.apply(vec![WorldUnitCommand::Remove { server_id: 7, generation: 1 }], 13.);
        w.stage(13., &loaded, &flat, &mut store);
        assert!(store.fades().is_empty());
    }

    #[test]
    fn a_reused_id_is_a_new_unit_and_old_generations_never_draw() {
        let mut w = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let first = WorldUnit { destination_xz: Some([110., 200.]), ..unit(7, 1) };
        w.apply(vec![WorldUnitCommand::Spawn(first)], 0.);
        w.stage(1., &loaded, &flat, &mut store);
        // The server reuses id 7: the old generation goes, the new one starts without the old facing or clip.
        let second = WorldUnit { ground_xz: [300., 300.], ..unit(7, 2) };
        let f = w.apply(vec![WorldUnitCommand::Remove { server_id: 7, generation: 1 }, WorldUnitCommand::Spawn(second.clone())], 2.);
        assert_eq!((f.removed, f.spawned), (1, 1));
        let s = w.stage(2., &loaded, &flat, &mut store);
        assert_eq!((s.drawn, s.held.get(&UnitHeld::NoFacing)), (0, Some(&1)), "no facing inherited from generation 1");
        assert!(store.is_empty());
        // A late update for generation 1 is refused, never applied to generation 2.
        let f = w.apply(vec![WorldUnitCommand::Update(WorldUnit { destination_xz: Some([0., 0.]), ..unit(7, 1) })], 3.);
        assert_eq!(f.refused, [(7, 1, "update without a spawn")]);
        w.apply(vec![WorldUnitCommand::Update(WorldUnit { destination_xz: Some([300., 290.]), ..second })], 3.);
        w.stage(3., &loaded, &flat, &mut store);
        assert!(store.get(server_key(1, 7).unwrap()).is_none());
        assert_eq!(store.get(server_key(2, 7).unwrap()).unwrap().clip_t, 1.);
        // Bounds come back with the generation they were drawn as.
        let b = UnitBounds::of_external(&[(server_key(2, 7).unwrap(), [1., 2., 3., 4.]), (external_units::EXTERNAL_BIT, [0.; 4])]);
        assert_eq!(b, [UnitBounds { server_id: 7, generation: 2, rect: [1., 2., 3., 4.] }]);
        // Reset drops everything.
        assert_eq!(w.apply(vec![WorldUnitCommand::Reset], 4.).resets, 1);
        w.stage(4., &loaded, &flat, &mut store);
        assert!(w.is_empty() && store.is_empty());
    }

    #[test]
    fn unsupported_cases_are_held_not_substituted() {
        let mut w = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let walk = Some([0., 0.]);
        let squat = WorldUnit { monmode: 11, destination_xz: walk, ..unit(1, 1) }; // S4: no engine mode
        let other = WorldUnit { monstats: "zombie1".into(), entity_path: "data/hd/character/enemy/zombie1.json".into(), destination_xz: walk, ..unit(2, 1) };
        let edge = WorldUnit { ground_xz: [-50., 0.], destination_xz: walk, ..unit(3, 1) };
        let huge = unit(4, 1 << 30);
        let f = w.apply(vec![squat, other, edge, huge].into_iter().map(WorldUnitCommand::Spawn).collect(), 0.);
        assert_eq!(f.refused, [(4, 1 << 30, "generation 2^30 or more")]);
        let ground = |x: f32, _: f32| (x >= 0.).then_some(1f32);
        let s = w.stage(0., &loaded, &ground, &mut store);
        assert_eq!(s.drawn, 0);
        assert_eq!([UnitHeld::UnsupportedMode, UnitHeld::KindNotLoaded, UnitHeld::NoGround].map(|h| s.held.get(&h).copied()), [Some(1); 3]);
        assert!(store.is_empty());
    }

    #[test]
    fn a_loading_kind_holds_its_units_through_reuse_and_draws_them_once_ready() {
        let mut w = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let zombie = |id, generation, x| WorldUnit { monstats: "zombie1".into(), entity_path: "data/hd/character/enemy/zombie1.json".into(), ground_xz: [x, 0.], destination_xz: Some([x, 10.]), ..unit(id, generation) };
        // Two simultaneous instances of a kind outside the install list, plus a loaded one.
        w.apply(vec![zombie(1, 1, 0.), zombie(2, 1, 50.), WorldUnit { destination_xz: Some([0., 0.]), ..unit(3, 1) }].into_iter().map(WorldUnitCommand::Spawn).collect(), 0.);
        assert_eq!(w.kinds().into_iter().collect::<Vec<_>>(), [("fallen1", "data/hd/character/enemy/fallen1.json"), ("zombie1", "data/hd/character/enemy/zombie1.json")], "one request per kind");
        let mut ready = false;
        let kind = |ready: bool| move |m: &str, _: &str| match m {
            "fallen1" => KindReady::Ready,
            "zombie1" if ready => KindReady::Ready,
            "zombie1" => KindReady::Loading,
            _ => KindReady::Withheld,
        };
        let s = w.stage(0.5, &kind(ready), &flat, &mut store);
        assert_eq!((s.drawn, s.held.get(&UnitHeld::KindLoading)), (1, Some(&2)), "no stand-in kind while loading");
        assert!(store.iter().all(|(_, u)| u.monstats == "fallen1"));
        let mut points: Vec<_> = store.poses().map(|(key, (pos, _))| (key, pos)).collect();
        points.sort_by_key(|p| p.0);
        let at = |x, z| crate::unit_ray::feet([x, z], flat(x, z).unwrap());
        let expected = [(server_key(1, 1).unwrap(), at(0., 0.)), (server_key(1, 2).unwrap(), at(50., 0.)), (server_key(1, 3).unwrap(), at(100., 200.))];
        assert_eq!(points, expected, "a loading unit keeps its server point for the shots it fires");
        // Before the load completes the server removes one and reuses id 2.
        w.apply(vec![WorldUnitCommand::Remove { server_id: 1, generation: 1 }, WorldUnitCommand::Remove { server_id: 2, generation: 1 }, WorldUnitCommand::Spawn(zombie(2, 2, 80.))], 1.);
        assert_eq!(w.stage(1.5, &kind(ready), &flat, &mut store).held.get(&UnitHeld::KindLoading), Some(&1));
        // A second instance arrives; the kind becomes ready: both draw from that frame, the reused id as generation 2.
        w.apply(vec![WorldUnitCommand::Spawn(zombie(4, 1, 20.))], 2.);
        ready = true;
        let s = w.stage(2.5, &kind(ready), &flat, &mut store);
        assert_eq!((s.drawn, s.held.len()), (3, 0));
        assert_eq!(store.poses().count(), 3);
        assert!(store.get(server_key(1, 2).unwrap()).is_none() && store.get(server_key(1, 1).unwrap()).is_none());
        let reused = store.get(server_key(2, 2).unwrap()).unwrap();
        assert_eq!((reused.monstats.as_str(), reused.pos, reused.clip_t), ("zombie1", [80., 5., 0.], 1.5), "its clip runs from its own spawn");
        let b = UnitBounds::of_external(&[(server_key(2, 2).unwrap(), [1., 1., 2., 2.]), (server_key(1, 4).unwrap(), [3., 3., 2., 2.])]);
        assert_eq!(b.iter().map(|b| (b.server_id, b.generation)).collect::<Vec<_>>(), [(2, 2), (4, 1)]);
    }

    #[test]
    fn a_sent_death_direction_draws_a_unit_that_never_walked_and_a_walk_replaces_it() {
        let mut w = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let k = server_key(1, 9).unwrap();
        w.apply(vec![WorldUnitCommand::Spawn(unit(9, 1))], 0.);
        assert_eq!(w.stage(0., &loaded, &flat, &mut store).held.get(&UnitHeld::NoFacing), Some(&1), "assigned: heading unknown");
        // DEATH (monmode 0) with a supplier facing of 3/4 turn (-z; the client decodes it from the sent direction):
        // drawn, facing that way.
        let dying = WorldUnit { monmode: 0, mode_token: 5, facing: Some(48. * std::f32::consts::TAU / 64.), ..unit(9, 1) };
        w.apply(vec![WorldUnitCommand::Update(dying.clone())], 1.);
        assert_eq!(w.stage(1., &loaded, &flat, &mut store).drawn, 1);
        let f = store.get(k).unwrap().facing.unwrap();
        assert!((f.sin() + 1.).abs() < 1e-6 && f.cos().abs() < 1e-5, "3/4 turn faces -z: {f}");
        // DEAD without a new direction: the sent facing is kept.
        w.apply(vec![WorldUnitCommand::Update(WorldUnit { monmode: 12, mode_token: 6, facing: None, ..dying })], 2.);
        w.stage(2., &loaded, &flat, &mut store);
        assert!((store.get(k).unwrap().facing.unwrap() - f).abs() < 1e-6);
        // A later walk (a resurrected unit) replaces it with the walk direction.
        w.apply(vec![WorldUnitCommand::Update(WorldUnit { monmode: 2, mode_token: 7, destination_xz: Some([110., 200.]), ..unit(9, 1) })], 3.);
        w.stage(3., &loaded, &flat, &mut store);
        // A living unit turns by the classic 25 Hz law (`MonsterTurn`); the walk direction is reached
        // once the turn has run (16 steps from -z to +x).
        w.stage(5., &loaded, &flat, &mut store);
        assert!(store.get(k).unwrap().facing.unwrap().abs() < 1e-6, "walk toward +x");
        // The id is reused: the new spawn has no heading.
        w.apply(vec![WorldUnitCommand::Remove { server_id: 9, generation: 1 }, WorldUnitCommand::Spawn(unit(9, 2))], 4.);
        let s = w.stage(4., &loaded, &flat, &mut store);
        assert_eq!((s.drawn, s.held.get(&UnitHeld::NoFacing)), (0, Some(&1)));
        assert!(store.is_empty());
    }

    /// A GET_HIT / KNOCKBACK / DEATH (re)start with a hit class asks for the overlay once; a repeated
    /// update of the same mode token, another mode, or no hit class asks for none. A hit refresh asks once per
    /// revision; a refresh of an unknown spawn is refused.
    #[test]
    fn hit_mode_starts_with_a_hit_class_ask_for_the_hit_overlay() {
        let mut w = WorldUnits::default();
        w.apply(vec![WorldUnitCommand::Spawn(unit(5, 1))], 0.);
        let hit = WorldUnit { monmode: 3, mode_token: 1, hit_class: Some(0x23), ..unit(5, 1) };
        let feed = w.apply(vec![WorldUnitCommand::Update(hit.clone())], 1.);
        assert_eq!(feed.hits, vec![UnitHit { key: server_key(1, 5).unwrap(), hit_class: 0x23, ground_xz: [100., 200.], facing: None, monstats: hit.monstats.clone() }]);
        assert!(w.apply(vec![WorldUnitCommand::Update(hit.clone())], 1.1).hits.is_empty(), "same mode token");
        assert!(w.apply(vec![WorldUnitCommand::Update(WorldUnit { monmode: 1, mode_token: 2, ..hit.clone() })], 1.2).hits.is_empty(), "neutral");
        assert_eq!(w.apply(vec![WorldUnitCommand::Update(WorldUnit { monmode: 13, mode_token: 3, ..hit.clone() })], 1.3).hits.len(), 1, "knockback");
        assert_eq!(w.apply(vec![WorldUnitCommand::Update(WorldUnit { monmode: 0, mode_token: 4, ..hit.clone() })], 1.4).hits.len(), 1, "death");
        let none = WorldUnit { monmode: 3, mode_token: 5, hit_class: None, ..hit };
        assert!(w.apply(vec![WorldUnitCommand::Update(none)], 1.5).hits.is_empty(), "no hit class");
        let refresh = |revision| WorldUnitCommand::HitRefresh { server_id: 5, generation: 1, revision, hit_class: 0x4d };
        let feed = w.apply(vec![refresh(7)], 1.6);
        assert_eq!(feed.hits, vec![UnitHit { key: server_key(1, 5).unwrap(), hit_class: 0x4d, ground_xz: [100., 200.], facing: None, monstats: unit(5, 1).monstats }]);
        assert!(w.apply(vec![refresh(7)], 1.7).hits.is_empty(), "same refresh revision");
        assert_eq!(w.apply(vec![refresh(8)], 1.8).hits.len(), 1, "a new refresh");
        let stray = w.apply(vec![WorldUnitCommand::HitRefresh { server_id: 9, generation: 1, revision: 1, hit_class: 0x4d }], 1.9);
        assert!(stray.hits.is_empty() && stray.refused.len() == 1, "no spawn");
    }

    #[test]
    fn anim_rates_scale_attack_jab_and_cast_without_backward_jumps() {
        use crate::map_units::UnitMode as Mode;
        use WorldUnitCommand::{AnimRates, HirelingJab, Remove, Spawn, Update};
        let mut w = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let ready = |_: &str, _: &str| KindReady::Ready;
        let hire = WorldUnit {
            server_id: 7,
            generation: 1,
            monstats: "act2hire".into(),
            entity_path: "data/hd/character/enemy/act2hire.json".into(),
            facing: Some(0.5),
            monmode: 4, // A1
            mode_token: 1,
            ..unit(7, 1)
        };
        let key = hire.key().unwrap();
        let stray = w.apply(vec![AnimRates { server_id: 7, generation: 1, attack_rate_pct: Some(150), cast_rate_pct: Some(125) }], 0.5);
        assert_eq!(stray.refused.len(), 1);

        // Spawn in A1 with 150% attack rate and 130% cast rate.
        let feed = w.apply(
            vec![
                Spawn(hire.clone()),
                AnimRates { server_id: 7, generation: 1, attack_rate_pct: Some(150), cast_rate_pct: Some(130) },
            ],
            1.0,
        );
        assert!(feed.refused.is_empty());
        w.stage(1.2, &ready, &flat, &mut store);
        let u = store.get(key).unwrap();
        assert_eq!(u.mode, Mode::Attack1);
        assert!((u.clip_t - 0.3).abs() < 1e-5, "0.2s * 1.5 = 0.3s, got {}", u.clip_t);

        // Mid-swing debuff lowers attack rate to 75%: clip advances continuously from 0.3s without jumping back.
        w.apply(
            vec![AnimRates { server_id: 7, generation: 1, attack_rate_pct: Some(75), cast_rate_pct: Some(130) }],
            1.2,
        );
        w.stage(1.4, &ready, &flat, &mut store);
        let u = store.get(key).unwrap();
        assert!((u.clip_t - 0.45).abs() < 1e-5, "0.3s + 0.2s * 0.75 = 0.45s, got {}", u.clip_t);

        // Confirmed Act II Jab uses attack_rate_pct (clamped to 15..=175).
        w.apply(
            vec![
                HirelingJab { server_id: 7, generation: 1, revision: Some(1) },
                AnimRates { server_id: 7, generation: 1, attack_rate_pct: Some(250), cast_rate_pct: Some(130) },
            ],
            2.0,
        );
        w.stage(2.2, &ready, &flat, &mut store);
        let u = store.get(key).unwrap();
        assert_eq!(u.mode, Mode::HirelingJab);
        assert!((u.clip_t - 0.35).abs() < 1e-5, "0.2s * 1.75 (clamped) = 0.35s, got {}", u.clip_t);

        // Cast mode (SC = 7) scales with cast_rate_pct, not attack_rate_pct.
        w.apply(
            vec![
                Update(WorldUnit { monmode: 7, mode_token: 2, ..hire.clone() }),
                HirelingJab { server_id: 7, generation: 1, revision: None },
            ],
            3.0,
        );
        w.stage(3.5, &ready, &flat, &mut store);
        let u = store.get(key).unwrap();
        assert_eq!(u.mode, Mode::Cast);
        assert!((u.clip_t - 0.65).abs() < 1e-5, "0.5s * 1.30 = 0.65s, got {}", u.clip_t);

        // Neutral (NU = 1) stays at 1x speed even with rates set.
        w.apply(vec![Update(WorldUnit { monmode: 1, mode_token: 3, ..hire.clone() })], 4.0);
        w.stage(4.4, &ready, &flat, &mut store);
        let u = store.get(key).unwrap();
        assert_eq!(u.mode, Mode::Neutral);
        assert!((u.clip_t - 0.4).abs() < 1e-5, "neutral stays 1x, got {}", u.clip_t);

        // Clearing rates or respawning under a new generation returns to 1x speed.
        w.apply(
            vec![
                Remove { server_id: 7, generation: 1 },
                Spawn(WorldUnit { generation: 2, monmode: 4, mode_token: 4, ..hire }),
            ],
            5.0,
        );
        let next_key = server_key(2, 7).unwrap();
        w.stage(5.2, &ready, &flat, &mut store);
        let u = store.get(next_key).unwrap();
        assert!((u.clip_t - 0.2).abs() < 1e-5, "new spawn resets to 1x, got {}", u.clip_t);
    }

    #[test]
    fn tyrael3_descends_from_above_only_after_live_baal_death() {
        use WorldUnitCommand::{Reset, Spawn, Update};
        let mut w = WorldUnits::default();
        let mut store = external_units::ExternalUnits::default();
        let ready = |_: &str, _: &str| KindReady::Ready;

        let baal = WorldUnit {
            server_id: 50,
            generation: 1,
            monstats: "baalcrab".into(),
            entity_path: "data/hd/character/enemy/baalcrab.json".into(),
            facing: Some(0.0),
            monmode: 1,
            mode_token: 0,
            ..unit(50, 1)
        };
        let tyrael = WorldUnit {
            server_id: 51,
            generation: 1,
            monstats: "tyrael3".into(),
            entity_path: "data/hd/character/npc/tyrael3.json".into(),
            facing: Some(0.0),
            monmode: 1,
            mode_token: 0,
            ..unit(51, 1)
        };
        let tkey = tyrael.key().unwrap();
        let floor_y = flat(tyrael.ground_xz[0], tyrael.ground_xz[1]).unwrap();

        // 1. Live Baal spawns, dies at t=10.0, then Tyrael spawns at t=32.0 (22s later, as d2-server sends).
        w.apply(vec![Spawn(baal.clone())], 1.0);
        w.apply(vec![Update(WorldUnit { monmode: 0, mode_token: 1, ..baal.clone() })], 10.0);
        w.apply(vec![Spawn(tyrael.clone())], 32.0);

        w.stage(32.0, &ready, &flat, &mut store);
        let p0 = store.get(tkey).unwrap().pos;
        let expected_floor = crate::unit_ray::feet(tyrael.ground_xz, floor_y);
        assert!(
            (p0[0] - expected_floor[0]).abs() < 1e-4 && (p0[2] - expected_floor[2]).abs() < 1e-4,
            "arrival descent must lift purely in world Y without camera-ray XZ shear: got {p0:?}, floor {expected_floor:?}"
        );
        let y0 = p0[1];
        assert!(
            (y0 - (floor_y + TYRAEL_DESCENT_START_HEIGHT_HD)).abs() < 1e-3,
            "tyrael3 should spawn aloft at +{TYRAEL_DESCENT_START_HEIGHT_HD}, got {y0}"
        );

        w.stage(35.0, &ready, &flat, &mut store);
        let y_mid = store.get(tkey).unwrap().pos[1];
        assert!(
            (y_mid - (floor_y + TYRAEL_DESCENT_START_HEIGHT_HD * 0.5)).abs() < 0.05,
            "tyrael3 should be halfway down at +3.0s, got {y_mid}"
        );
        let overlay_mid = w.pose_any(tkey, 35.0, &flat).unwrap();
        assert!((overlay_mid.at[1] - y_mid).abs() < 1e-3, "overlay pose tracks descending Tyrael");

        // Duplicate Spawn packet mid-descent must NOT reset Tyrael back up into the sky.
        w.apply(vec![Spawn(tyrael.clone())], 35.0);
        w.stage(35.0, &ready, &flat, &mut store);
        assert!((store.get(tkey).unwrap().pos[1] - y_mid).abs() < 1e-3);

        w.stage(38.5, &ready, &flat, &mut store);
        let y_landed = store.get(tkey).unwrap().pos[1];
        assert!((y_landed - floor_y).abs() < 1e-3, "tyrael3 should rest on floor after 6s, got {y_landed}");

        // 2. After Reset (or when entering a chamber with Baal already dead on Spawn), tyrael3 starts on the floor.
        w.apply(vec![Reset, Spawn(WorldUnit { monmode: 12, ..baal }), Spawn(tyrael)], 100.0);
        w.stage(100.0, &ready, &flat, &mut store);
        let y_reenter = store.get(tkey).unwrap().pos[1];
        assert!((y_reenter - floor_y).abs() < 1e-3, "re-entering already-cleared chamber spawns Tyrael on floor, got {y_reenter}");
    }

    #[test]
    fn world_frame_telemetry_defaults_and_eq() {
        let def = WorldFrameTelemetry::default();
        assert_eq!(def.t_stream_us, 0);
        assert_eq!(def.t_stage_us, 0);
        assert_eq!(def.t_encode_us, 0);
        assert_eq!(def.t_submit_us, 0);
        assert_eq!(def.gpu_us, None);
        assert_eq!(def.model_draws, 0);
        assert_eq!(def.foliage_draws, 0);
        assert_eq!(def.particle_draws, 0);
        assert_eq!(def.point_lights, 0);
        assert_eq!(def.onscreen_missing, 0);
        assert_eq!(def.uploads_pending, 0);
        assert_eq!(WorldFrame::default().telemetry, def);

        let a = WorldFrameTelemetry {
            t_stream_us: 120,
            t_stage_us: 450,
            t_encode_us: 980,
            t_submit_us: 75,
            gpu_us: Some(3_250),
            model_draws: 42,
            foliage_draws: 11,
            particle_draws: 9,
            point_lights: 16,
            onscreen_missing: 1,
            uploads_pending: 3,
            detail: None,
        };
        let b = a;
        assert_eq!(a, b);
        assert_ne!(a, def);
        assert_ne!(a, WorldFrameTelemetry { gpu_us: None, ..a });
    }

    #[test]
    fn local_skill_level_tracks_noted_updates_and_clears() {
        const SKILL: u32 = 90_401;
        note_local_skill_level(SKILL, None);
        assert_eq!(local_skill_level(SKILL), None);
        note_local_skill_level(SKILL, Some(1));
        assert_eq!(local_skill_level(SKILL), Some(1));
        note_local_skill_level(SKILL, Some(18));
        assert_eq!(local_skill_level(SKILL), Some(18));
        note_local_skill_level(SKILL, Some(0));
        assert_eq!(local_skill_level(SKILL), Some(0));
        note_local_skill_level(SKILL, None);
        assert_eq!(local_skill_level(SKILL), None);
    }
}
