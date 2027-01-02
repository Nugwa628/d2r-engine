//! world step 6 (monster): the engine world host for the parity client. [`WorldScene`] implements
//! [`WorldFrameHost`] with the moved Scene core, the scene source and the camera rig. It runs the viewer's normal
//! start sequence and per-frame driver for a generated level (`--seed N --level L --difficulty D`, window mode, no
//! script), lifted from the d2r-es viewer's main.rs `run` and `interactive`.
//!
//! Server authority: there is no local play layer. The local hero and camera focus come from the server.
//! Monsters are the supplier's units (`external_units`), drawn by the
//! scene's monster renderer once `install_monsters` loaded their kinds.
//!
//! The seed windows overlap the device open and `Scene::new` (prep W5, clientload; `D2R_SEED_OVERLAP=0`
//! produces them first, as before).
//!
//! Every number below is the viewer's: its `--generated` defaults (main.rs `args`) and its window-mode start values.
//! Nothing is tuned for the client.
//!
//! Start steps of the viewer that this host leaves out:
//! - its window, intro, loading logo and progress line;
//! - the stop watcher, the stdout relay, the render-core reservation (`--render-cores`), the memory sampler and the
//!   system-commit log;
//! - the DXIL cache directory (prep P5) and the particle pair cache (P4) are not set here: the client process
//!   sets both at its start, before any thread exists, as the viewer's main;
//! - DLSS NR and SR configuration. Both stay off, as in a viewer start without `--dlss-sr` / NR keys;
//! - every product hook (`scene_hooks` is inert without a host: no simulated monsters, sounds or item effects).
//!
//! UNRESOLVED (inputs this host does not have yet):
//! - Whether d2r-map's layout for (level, seed) equals the 1.14d server's. This is a HYPOTHESIS; see the client's
//!   `world_feed` notes.
//! - The ground height at the focus before its window is resident (`v::FALLBACK_FLOOR_Y` until then, as in the
//!   viewer).
//! - A server monster that never walked has no facing and is not drawn (world_frame "Unit feed").
//!
//! Kinds outside the `install_monsters` list load on demand (map_cows `on_demand`): a worker thread runs the
//! install loader for the kind, and its units are held as loading until a frame adopts it. Until the first kind is
//! loaded the renderer waits outside the scene (`cows_waiting`), so its bank ring is sized from a real kind.

use std::time::Instant;

use super::gameplay_nr;
use super::generated::{self, PlanArg};
use super::rig::{self, Mode, Rig, FLY_NEAR, PLAN_CATALOGUE_MAX, PLAY_FLY_MARGIN};
use super::scene::{self, Device, Scene, SceneArgs};
use super::source::Source;
use super::terrain::TerrainFrame;
use crate::map_cows::external_body::{FrameTicket, Readout};
use crate::map_viewer::{self as v, FlyInput, FlyParams};
use crate::object_pick::actors::{act_to_plan_hd, supply_host};
use crate::standard_rock_component::AuthoredFrame;
use crate::world_frame::{presented_bodies, PeerOverheadPixels};
use crate::world_frame::{
    ExternalBodyFrame,
    ClickEndpoint, MonsterInstall, Present, UnitFeed, UnitStage, WorldFrame, WorldFrameHost, WorldFrameDetail, WorldFrameTelemetry, WorldKind, WorldOpenOptions, WorldUnitCommand, WorldUnits,
};

/// The local player's avatar and presented casts (`cast` notes).
mod cast;
pub(crate) use cast::discard_ahead;
/// Other players' cast effects (0x4C / 0x4D on their drawn units).
pub mod other_casts;
pub mod meditation;
pub mod confirmed_auras;
pub mod enchant; // Server umods -> enchant
#[cfg(test)]
mod spray_dump; // CPU dump of the Fallen death sprays and the Shaman flash
#[cfg(test)]
mod terror_gpu;
#[cfg(all(test, feature = "map-scene"))]
mod grass_boundary;
#[cfg(test)]
mod critter_frames; // ui-critter: GPU frames of a critter taking off (before/after the drawn clip binding)
pub use cast::{plan, Plan}; // Per-class plan for the client tests
/// The hero avatar's load started with the world open (`cast::ahead`).
pub use cast::{ahead as avatar_ahead, AHEAD_ENV as AVATAR_AHEAD_ENV};

/// loadperf build 8 (root 2026-12-04, stage-to-world hand-over): character select shows a character of `class`
/// (`None`: none selected) and has presented a frame. The CPU loads every world of `root` needs whatever its act start
/// now and are handed to the world the player joins: the cast and buff effects (`castbg::preload`) and the
/// hero avatar (`cast::preload`). Call it again when the shown character changes; a running or kept load is
/// not started twice. Each part has its own off switch.
static ROOF_BOXES: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

pub fn preload_for_join(root: &std::path::Path, class: Option<u8>) {
    // The glass programs (a glass item can drop at join), prepared during character select.
    super::glass::preload_programs(root, "character select preload_for_join");
    // Mouse-over warp light programs (all 3 installed files), bound off the render thread before first hover.
    super::warp_light::preload_async();
    if cast::on() {
        crate::map_particles::castbg::preload(root);
    }
    if let Some(class) = class {
        cast::preload(root, class);
    }
}
mod walk; // Batch measurement of the drawn hero's feet
mod equip; // The local hero's worn items and weapon family
mod overlay_effects;
mod warcry_recipient_draw;
mod warlock;
pub use warlock::strikes::StrikePose;
mod preset; // receives_decals: preset decal points (diagnostics)
mod missile_view;
mod loot_pillars;
pub(crate) mod memory_budget;
/// When a side panel shifts `focus` laterally off the hero, sample the
/// terrain elevation at the hero's own unshifted `ground_hd` rather than the shifted `focus`.
/// `D2R_PANEL_CAMERA_HEIGHT_FIX=0` restores sampling at `*focus`.
pub(crate) fn panel_camera_height_fix_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PANEL_CAMERA_HEIGHT_FIX").map_or(true, |v| v.trim() != "0"))
}

/// Pure helper: choose the plan-local HD XZ point where gameplay camera floor height is sampled.
pub(crate) fn panel_camera_height_target(local_hero_ground: Option<[f32; 2]>, focus: [f32; 2], enabled: bool) -> [f32; 2] {
    if enabled { local_hero_ground.unwrap_or(focus) } else { focus }
}

fn resolve_unit_floor(floor: &crate::map_viewer::FloorMap, x: f32, z: f32, floorless: bool) -> Option<f32> {
    floor.unit_height(x, z).or_else(|| (floorless && !floor.has_primary_floors()).then_some(0.0))
}

fn resolve_terrain_unit_ground(terrain: &TerrainFrame, x: f32, z: f32, floorless: bool) -> Option<f32> {
    terrain.unit_ground(x, z).or_else(|| (floorless && terrain.has_no_primary_floors()).then_some(0.0))
}

fn active_floorless_ground(latched: bool, floor: &crate::map_viewer::FloorMap) -> bool {
    latched && !floor.has_primary_floors()
}

fn next_floorless_ground(
    previous: bool,
    frame: &TerrainFrame,
    floor_fields_empty: bool,
    focus_has_floor: bool,
    focus_awaited: bool,
) -> bool {
    if !floor_fields_empty || focus_has_floor || focus_awaited {
        false
    } else if frame.floorless_ground() {
        true
    } else {
        previous
    }
}

pub use crate::host_kind::cast_catalogue;

/// Run `f` (a headless cast entry conversion,
/// `d2r-client prepare-casts`) under the world host's scope, so the entry identity matches the world host's: the
/// cast pack params carry the world-only tag of [`cast_catalogue`] (`revealed-fire-wall-v1`, with its
/// ground_fire inputs). Outside that scope a CPU prepare published a second entry the world host never read (v38:
/// cpu `eadf6cb12cc142c5` vs host `2ba7a8d8e1dd816e`) and the first start converted again inside the GPU hold.
/// Errors when a renderer host is already open in this process.
pub fn prepare_as_world<R>(f: impl FnOnce() -> R) -> Result<R, String> {
    let _owner = crate::stage_policy::HostScope::acquire(crate::stage_policy::Host::World)?;
    cast::begin();
    Ok(f())
}

// The viewer's `--generated` defaults (main.rs `args`, generated defaults block) and its window-mode values.
/// loadperf build 13: preparation workers of the generated source. The start view has five or six seed windows;
/// with four workers the last one (the largest, 749 MiB in the Act I camp) was prepared in a second round and its
/// upload began 100 to 300 ms after the others. `D2R_SOURCE_WORKERS=<n>` (1 to 8); 4: as before.
fn source_workers() -> usize {
    std::env::var("D2R_SOURCE_WORKERS").ok().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(6).clamp(1, 8)
}
const GENERATED_PRODUCERS: usize = 2;
/// clientload seed4_1300: seed windows produced beside the device open and Scene::new (the start view's near set).
const SEED_WINDOWS: usize = 4;
/// At most this many on-screen start windows are seeded (AUTHORED host bound).
/// Maximum on-screen stamped windows seeded at open.
/// Raised from 6 to 8 so a 7-window start frustum does not spill its 7th window onto frame 5
/// (`D2R_SEED_ONSCREEN_MAX=6`: legacy cap of 6).
const SEED_ONSCREEN_MAX: usize = 8;
fn seed_onscreen_max() -> usize {
    static MAX: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *MAX.get_or_init(|| seed_onscreen_max_for(std::env::var("D2R_SEED_ONSCREEN_MAX").ok().as_deref()))
}
fn seed_onscreen_max_for(val: Option<&str>) -> usize {
    val.and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(SEED_ONSCREEN_MAX)
        .clamp(1, 16)
}
const GENERATED_CATALOGUE: usize = 22;
const GENERATED_PIECES: usize = 8;
const GENERATED_LEAD_S: f32 = 4.;
const GENERATED_PIN_MIB: u64 = 8192;
const CACHE_MIB: u64 = 4096;
const GPU_WINDOWS: usize = 16;
const EVICT_AFTER: u64 = 30;
const UPLOAD_MIB: u64 = 48;
const UPLOAD_DEST_MIB: u64 = 16384;
const VRAM_HEADROOM_MIB: u64 = 512;
const UPLOAD_MS: f64 = 8.;
const MARGIN_S: f32 = 3.;

#[path = "entry_floor.rs"]
mod entry_floor;
// drharro round 2 (Harrogath family port, connected-host / npc-floor-composition donors): the completed
// platform frame's candidate coordinates for the opt-in body observation. Draw placement stays on the unit ground
// ray (`unit_ray`), which covers this family's placement for every unit.
#[path = "platform_frame.rs"]
mod platform_frame;

enum UnitClock {
    Wall,
    BenchWorld,
}

impl UnitClock {
    fn for_frame_bench(flag: Option<&str>) -> Self {
        if flag == Some("1") { Self::BenchWorld } else { Self::Wall }
    }

    // Feed sees the last completed step. Stage samples after step_world_time, including settle frames.
    fn sample(&self, fixed_dt: Option<f32>, world: &super::world_time::WorldTime, started: Instant) -> f64 {
        match self {
            Self::BenchWorld if fixed_dt.is_some() => world.seconds,
            _ => started.elapsed().as_secs_f64(),
        }
    }
}

/// Only armed by the headless bench driver. Fixed dt alone also occurs in replay.
#[derive(Default)]
struct BenchActorTrace(bool);

impl BenchActorTrace {
    fn for_frame_bench(headless: bool, flag: Option<&str>) -> Self {
        Self(headless && flag == Some("1"))
    }

    fn selected(&self, host: u64, fixed_dt: Option<f32>) -> bool {
        self.0 && fixed_dt.is_some() && matches!(host, 1..=10 | 400..=404 | 488..=491 | 1024..=1091)
    }

    // Hash only the exact staged CPU bytes. This says nothing about bound texture contents.
    fn bank_fields(bank: Option<&[u8]>) -> String {
        match bank {
            Some(bytes) => format!("cpu_bank_bytes={} cpu_bank_sha256={}", bytes.len(), d2r_assets::prepared::sha256_hex(bytes)),
            None => "cpu_bank_bytes=missing cpu_bank_sha256=missing".into(),
        }
    }

    fn sample_fields(player: Option<u32>, actor: Option<&crate::map_actor::PlayerActor>) -> String {
        match (player, actor) {
            (None, _) => "actor=missing sample=missing_player".into(),
            (Some(id), None) => format!("actor=missing sample=not_staged player={id}"),
            (Some(id), Some(actor)) => {
                // The selected donor key is private and only exposed by the full receipt.
                let receipt = actor.receipt();
                let donor = receipt["donor_window"].as_str().unwrap_or("missing");
                format!("actor={id} sample=staged donor_window={donor} rebinds={} terrain_donor_frames={} {}",
                    actor.rebinds, actor.terrain_donor_frames, Self::bank_fields(actor.cached_bank()))
            }
        }
    }
}

/// The world host of one opened level.
pub struct WorldScene {
    scene: Scene,
    src: Option<Source>,
    rig: Rig,
    frame: u64,
    body_frame: Option<ExternalBodyFrame>,
    started: Instant,
    last: Instant,
    /// A fixed frame time instead of the real one ([`Self::set_fixed_dt`]).
    fixed_dt: Option<f32>,
    unit_clock: UnitClock,
    bench_actor_trace: BenchActorTrace,
    local_hero: Option<crate::world_frame::LocalHero>,
    fallback_owner: Option<(u32, u64)>,
    /// Server player focus in plan-local HD ground coordinates for the next frame.
    focus: [f32; 2],
    /// Act-space origin of this opened placement plan, in tiles.
    plan_origin_tiles: [i32; 2],
    walk_trace_scene: Option<super::walk_target::trace::Scene>,
    walk_grid_evidence: std::sync::OnceLock<super::walk_grid_observation::GridEvidence>,
    walk_collision: std::sync::OnceLock<Option<std::sync::Arc<d2r_game::walkability::CollisionGrid>>>, // Arc, shared with the movement lane
    /// `walk_collision` with the server's objects stamped (`set_walk_objects`); None: the plan grid.
    walk_objects: std::sync::Mutex<Option<std::sync::Arc<d2r_game::walkability::CollisionGrid>>>,
    /// The last floor height `walk_plane_target` found under the hero (f32 bits).
    plane_height: std::sync::atomic::AtomicU32,
    /// Ground supplied by the last completed terrain pass.
    terrain_frame: TerrainFrame,
    floorless_ground: bool,
    /// The on-screen window count last printed for the travel in progress.
    travel_awaited_line: Option<usize>,
    /// What the last frame's view still lacked (`WorldFrameHost::view_pending`).
    view_pending: crate::world_frame_host::ViewPending,
    harrogath_platform: Option<entry_floor::HarrogathPlatform>,
    harrogath_waypoint: Option<entry_floor::HarrogathWaypoint>,
    view_projection: [f32; 16],
    body_inventory: Option<presented_bodies::FrameInventory>,
    external_bounds: Vec<(u64, [f32; 4])>,
    /// The supplier's units (`feed_units`), written into the process external unit store before each `Scene::frame`.
    units: WorldUnits,
    /// Client-side ambient critters from `levels.txt` `cmon1..4`/`cpct1..4`.
    ambient_critters: super::ambient_critters::AmbientCritters,
    unit_stage: UnitStage,
    overlay_effects: overlay_effects::OverlayEffects,
    warcry_recipients: warcry_recipient_draw::RecipientDraw,
    warlock_draw: warlock::Draw,
    warlock_targets: warlock::Targets,
    meditation: meditation::MeditationDraw,
    auras: confirmed_auras::AuraDraw,
    aura_turns: confirmed_auras::AuraTurns,
    local_war_cry_owner: Option<crate::world_frame::LocalWarCryOwner>,
    /// monster on demand: the monster renderer while it has no loaded kind (empty install list); it joins the
    /// scene when its first on-demand kind is adopted.
    cows_waiting: Option<crate::map_cows::Cows>,
    /// The installed storage the server object kinds load from (camp_fx `load_models` source).
    objects_source: Option<d2r_assets::source::ExtractedFolder>,
    /// The server object boxes of the last frame (`ServerObjectHost::object_bounds`).
    object_bounds: Vec<(u64, [f32; 4])>,
    hidden_door_bounds: Vec<crate::object_pick::actors::hidden_doors::Row>,
    object_roots: Vec<(u64, [f32; 2])>,
    stash_root: Option<(u64, [f32; 2])>,
    loot_pillars: loot_pillars::Pillars,
    /// The ground item boxes of the last frame (`GroundItemHost`).
    ground_bounds: Vec<(u64, [f32; 4])>,
    /// The other player boxes of the last frame (`others::Others::bounds`).
    other_bounds: Vec<(u32, [f32; 4])>,
    /// The local player (`cast::Player`).
    player: cast::Player,
    /// The local hero's locomotion of the next frame (`set_local_motion`).
    motion: Option<crate::locomotion::HeroMotion>,
    /// The other player units of the next frame (plan HD; `set_other_players`).
    others: Vec<crate::world_frame::OtherPlayer>,
    observe_local_body: bool,
    local_ground: equip::LocalGround,
    whirlwind_owner: Option<crate::world_frame::whirlwind::Assignment>,
    /// Local `(player_id, skill_id)` armed for Leap (`132`) / Leap Attack (`143`) touchdown stomp.
    pending_local_leap: Option<(u32, u32)>,
    /// Local player ID while Whirlwind spin is admitted (`Edge::Admit`..`Edge::Release`).
    local_whirlwind_active: Option<u32>,
    /// True while the local hero is actively holding Whirlwind (`151`).
    local_held_whirlwind: bool,
    equip: equip::Equip,
    revealed_missiles: missile_view::MissileViews,
    /// The cast effects of the other players' casts (`other_casts`).
    other_casts: other_casts::OtherCasts,
    entry: Option<std::sync::Arc<crate::host_jobs::entry::Entry>>,
    host_scope: Option<crate::stage_policy::HostScope>,
    app: Option<super::app_device::Borrowed>,
    /// The live output resize ([`super::resize`]): the wanted extent and its
    /// generation, the scene's preparation state, and a prepared candidate waiting for a quiet queue.
    resize: Resize,
    /// True once cold startup/build caches have been released after the world settled.
    cold_caches_released: bool,
}

#[derive(Default)]
struct Resize {
    want: Option<([u32; 2], u32)>,
    generation: u64,
    state: super::resize::ResizeState,
    candidate: Option<Box<super::resize::ResizeReady>>,
    rejected: Option<u64>,
}

/// Exact installed-generator room rectangles for the connected Camp/Moor resolver.
/// Each record contains a level ID and [x, z, width, depth] in act tiles, the 0x07/0x08 basis.
pub fn connected_act1_room_rects(root: &std::path::Path, seed: u32, difficulty: usize) -> Result<Vec<(u16, [i32; 4])>, String> {
    use d2r_map::generation::seed_pairing::UserSeed;
    use d2r_map::generation::seed_world::{PlanOptions, SeedGenerator};

    d2r_assets::gamefiles::init_from_env().map_err(|e| e.to_string())?;
    let mut generator = SeedGenerator::open(root).map_err(|e| e.to_string())?;
    let seed = UserSeed::CommandLine(seed);
    let mut rects = Vec::new();
    for level in [1u16, 2] {
        let layout = generator.level_plan(seed, difficulty, i32::from(level), &PlanOptions::default())
            .map_err(|e| e.to_string())?.layout;
        let rooms = generator.act1_level_warps(seed, difficulty, &layout).map_err(|e| e.to_string())?;
        rects.extend(rooms.rooms.into_iter().map(|room| (level, room.rect)));
    }
    Ok(rects)
}

/// The installed generator's level rectangles (`SeedLevel`: link builder, level-set-position or maze
/// bounding box) of `levels`, which are of one act. Each record contains a level ID and [x, z, width, depth] in act
/// tiles, the 0x07/0x08 basis. Act creation and the link builder only: no level is generated.
pub fn connected_level_rects(root: &std::path::Path, seed: u32, difficulty: usize, levels: &[u16]) -> Result<Vec<(u16, [i32; 4])>, String> {
    use d2r_map::generation::seed_pairing::UserSeed;
    use d2r_map::generation::seed_world::SeedGenerator;

    d2r_assets::gamefiles::init_from_env().map_err(|e| e.to_string())?;
    let generator = SeedGenerator::open(root).map_err(|e| e.to_string())?;
    let ids: Vec<i32> = levels.iter().map(|&l| i32::from(l)).collect();
    let rects = generator.level_rects(UserSeed::CommandLine(seed), difficulty, &ids).map_err(|e| e.to_string())?;
    rects.into_iter().map(|(l, r)| u16::try_from(l).map(|l| (l, r)).map_err(|e| e.to_string())).collect()
}

fn ms_to_us_saturating(ms: f64) -> u32 {
    if ms.is_nan() || ms <= 0.0 {
        return 0;
    }
    let us = (ms * 1000.0).round();
    if !us.is_finite() || us >= u32::MAX as f64 { u32::MAX } else { us as u32 }
}

fn count_to_u32_saturating(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

const _: () = assert!(scene::NPH == crate::world_frame::PHASE_NAMES.len());

/// Turns [`WorldFrameTelemetry::detail`] on or off; off costs one relaxed load per counter.
pub fn set_frame_detail(on: bool) {
    crate::frame_trace::set_live(on);
}

fn frame_detail(st: &scene::FrameStats, spot_lights: usize, max_tile_lights: Option<u32>, particle_wait_us: u64) -> WorldFrameDetail {
    use crate::frame_trace::{Slot, last};
    let us = |slot| u32::try_from(last(slot).saturating_add(500) / 1000).unwrap_or(u32::MAX);
    let [gpu_shadow_us, gpu_standard_us, gpu_particles_us, gpu_ao_us] =
        crate::frame_trace::take_gpu_live().map(|ns| ns.map(|ns| u32::try_from(ns / 1000).unwrap_or(u32::MAX)));
    WorldFrameDetail {
        phase_us: st.phases.map(ms_to_us_saturating),
        stage_terrain_us: us(Slot::StageTerrainNs),
        stage_models_us: us(Slot::StageModelsNs),
        stage_hero_us: us(Slot::StageActorNs),
        stage_camp_us: us(Slot::UnitsCampNs),
        stage_monsters_us: us(Slot::UnitsCowsNs),
        monsters: u32::try_from(last(Slot::CowUnits)).unwrap_or(u32::MAX),
        monster_pose_us: us(Slot::CowPoseNs),
        monster_bank_us: us(Slot::CowBankNs),
        monster_cold_us: us(Slot::CowColdNs),
        monster_fur_us: us(Slot::CowFurNs),
        enc_models_us: us(Slot::EncModelsNs),
        enc_shadow_us: us(Slot::EncShadowNs),
        enc_units_us: us(Slot::EncUnitsNs),
        particle_select_us: us(Slot::ParticleSelectNs),
        particle_update_us: us(Slot::ParticleGpuUpdateNs),
        particle_encode_us: us(Slot::ParticleEncodeNs),
        particle_wait_us,
        gpu_shadow_us,
        gpu_standard_us,
        gpu_particles_us,
        gpu_ao_us,
        spot_lights: count_to_u32_saturating(spot_lights),
        max_tile_lights,
    }
}

fn telemetry_from_frame_stats(st: &scene::FrameStats, point_lights: usize, detail: Option<WorldFrameDetail>) -> WorldFrameTelemetry {
    WorldFrameTelemetry {
        t_stream_us: ms_to_us_saturating(st.t_stream_ms),
        t_stage_us: ms_to_us_saturating(st.t_stage_ms),
        t_encode_us: ms_to_us_saturating(st.t_encode_ms),
        t_submit_us: ms_to_us_saturating(st.t_submit_ms),
        gpu_us: st.gpu_ms.map(ms_to_us_saturating),
        model_draws: count_to_u32_saturating(st.model_draws),
        foliage_draws: count_to_u32_saturating(st.foliage_draws),
        particle_draws: count_to_u32_saturating(st.particle_draws),
        point_lights: count_to_u32_saturating(point_lights),
        onscreen_missing: count_to_u32_saturating(st.onscreen_missing),
        uploads_pending: count_to_u32_saturating(st.uploads_pending),
        detail,
    }
}

/// (resources server-owned, local pool logged) for `D2R_CLIENT_SERVER_MANA`.
/// The connected client's resources are always server-owned; `0` only turns the local pool's log line on.
fn server_mana_switch(value: Option<&str>) -> (bool, bool) {
    (true, value.is_some_and(|v| v.trim() == "0"))
}

#[cfg(test)]
mod server_mana_tests {
    /// classfx boundary audit: no value of the switch hands the cast gate back to the local retail pool.
    #[test]
    fn the_server_mana_switch_is_log_only() {
        assert_eq!(super::server_mana_switch(None), (true, false));
        assert_eq!(super::server_mana_switch(Some("1")), (true, false));
        assert_eq!(super::server_mana_switch(Some(" 0 ")), (true, true));
        assert_eq!(crate::map_player_hit::local_mana_line(256), None, "log off by default");
    }
}

impl WorldScene {
    /// Pose inputs for this presented frame only. No target, impact or attack outcome is inferred.
    pub fn warlock_strike_poses(&self) -> &[StrikePose] {
        self.other_casts.strikes.poses()
    }

    /// Only the headless frame-bench driver calls this before its first frame. Replay also uses fixed dt.
    pub fn configure_frame_bench_clock(&mut self) {
        if self.app.is_none() && self.fixed_dt.is_some() {
            self.scene.start_bench_pass_trace();
            // Keep the local adapter identifier out of ordinary scene and replay logs.
            #[cfg(windows)]
            if std::env::var("D2R_BENCH_ADAPTER").as_deref() == Ok("1") {
                let dev = &self.scene.dev;
                if dev.info.backend == wgpu::Backend::Dx12 {
                    let key = self.scene.vram_key.get_or_insert_with(|| {
                        crate::vram_tracking::adapter_key(&dev.device, &dev.info)
                    });
                    let kind = dev.info.device_type;
                    match key.luid {
                        Some((high, low)) => println!("world render adapter backend=Dx12 type={kind:?} luid={high:08x}:{low:08x}"),
                        None => println!("world render adapter backend=Dx12 type={kind:?} luid=unavailable"),
                    }
                }
            }
        }
        self.bench_actor_trace = BenchActorTrace::for_frame_bench(
            self.app.is_none(), std::env::var("D2R_BENCH_ACTOR_TRACE").ok().as_deref(),
        );
        self.unit_clock = UnitClock::for_frame_bench(std::env::var("D2R_BENCH_UNIT_CLOCK").ok().as_deref());
        if matches!(self.unit_clock, UnitClock::BenchWorld) {
            println!("FRAMEBENCH verification enabled: fixed-step units follow world time");
        }
        if self.app.is_none()
            && self.fixed_dt.is_some()
            && std::env::var("D2R_BENCH_PREBIND").is_ok_and(|v| v.trim() == "1")
        {
            if let Some(src) = self.src.as_mut() {
                if let Err(e) = self.scene.prebind_initial_windows(src, &self.rig) {
                    eprintln!("FRAMEBENCH prebind failed: {e}");
                }
            }
        }
    }

    /// mem-footprint 1212: the scene's memory status (`Scene::mem_status`: bound and pending windows, upload and
    /// retired-resource pools, device bytes by label on the render and compute devices), for the frame-bench census.
    pub fn mem_status(&self) -> String {
        self.src.as_ref().map_or_else(|| "no source".to_string(), |s| self.scene.mem_status(s))
    }

    pub fn memory_pressed(&self, prev: bool) -> bool {
        self.scene.memory_pressed(prev)
    }
    /// Release startup/build-time CPU caches (decompressed shader pair & actor bundles,
    /// PopcornFX uber containers, cold CASC read entries, uncompressed grass templates, WGSL memo)
    /// and reclaim retired/abandoned allocator pages. Released caches reload lazily on demand.
    /// Off: `D2R_COLD_CACHE_RELEASE=0`.
    pub fn release_cold_caches() {
        if std::env::var("D2R_COLD_CACHE_RELEASE").is_ok_and(|v| v.trim() == "0") {
            return;
        }
        let pairs = crate::map_particles::pair_cache::release_memory();
        let actor = crate::actor_prepare_cache::release_memory();
        let direct = crate::prepared::packaging::direct::DirectSession::release_shared_idle();
        let gamefiles = d2r_assets::gamefiles::trim_mem_cache(16 << 20);
        let grass = d2r_map::generation::window_packets::grass::release_idle_caches();
        let srccache = d2r_map::generation::window_packets::source_cache_release_now();
        let shaders = if keep_device_caches_live() {
            0
        } else {
            crate::shader_checks::clear_memo()
        };
        #[cfg(feature = "map-particles")]
        if !crate::map_particles::particle_gpu::particle_pairs_keep_on() {
            crate::map_particles::particle_gpu::clear_all_pair_caches();
        }
        crate::workers::collect_all_and_trim();
        let total_mib = (pairs + actor + direct + gamefiles + grass + srccache) as f64 / (1u64 << 20) as f64;
        if total_mib >= 1.0 || shaders > 0 {
            println!(
                "world cold cache release: {:.1} MiB (pairs {:.1}, actor {:.1}, direct {:.1}, gamefiles {:.1}, grass {:.1}, srccache {:.1}; shader memo {shaders})",
                total_mib,
                pairs as f64 / (1u64 << 20) as f64,
                actor as f64 / (1u64 << 20) as f64,
                direct as f64 / (1u64 << 20) as f64,
                gamefiles as f64 / (1u64 << 20) as f64,
                grass as f64 / (1u64 << 20) as f64,
                srccache as f64 / (1u64 << 20) as f64,
            );
        }
    }

    /// Opens the device, the generated level and the scene (viewer main.rs `run`, generated seed path).
    ///
    /// world level lifecycle (monster): one world per process at a time. A second open while a world is open
    /// (or a closed one was not forgotten by [`Self::close`]) is refused. A failed open forgets its partial plan, so
    /// the next confirmed level can still open.
    pub fn open(o: WorldOpenOptions) -> Result<Self, String> {
        Self::open_with_avatar(o, None)
    }

    pub fn open_with_avatar(o: WorldOpenOptions, confirmed_class: Option<u8>) -> Result<Self, String> {
        Self::open_on(o,confirmed_class,None,None)
    }

    pub fn open_with_object_inputs(o: WorldOpenOptions, confirmed_class: Option<u8>, inputs: std::sync::Arc<super::object_state::Inputs>) -> Result<Self, String> {
        Self::open_on(o,confirmed_class,None,Some(inputs))
    }

    pub fn open_leased(o: WorldOpenOptions, confirmed_class: Option<u8>, ticket: super::app_device::SceneTicket, inputs: std::sync::Arc<super::object_state::Inputs>) -> Result<Self, String> {
        let backend=o.backend.clone();
        let (mut scene,app)=ticket.open(super::app_device::Host::World, &backend, |a| Self::open_on(o,confirmed_class,Some(a),Some(inputs)))?;
        let health=app.health(&scene.scene.dev);
        scene.app=Some(app);
        if let Err(e)=health{return Err(super::scene_workers::failed(e,scene.close()));}
        Ok(scene)
    }

    fn open_on(o: WorldOpenOptions, confirmed_class: Option<u8>, app:Option<&super::app_device::Borrowed>, inputs: Option<std::sync::Arc<super::object_state::Inputs>>) -> Result<Self, String> {
        o.check()?;
        let mut owner = crate::stage_policy::HostScope::acquire(crate::stage_policy::Host::World)?;
        if generated::plan_open() {
            return Err("world: a world is still open (close it first)".into());
        }
        super::extent::claim_extent(o.extent)?;
        // Publish the initial non-SR render scale extent before Scene::new builds targets.
        if super::sr::mode().is_none() {
            let scale = super::extent::resolution_scale_pct();
            let render = super::extent::scaled_extent(o.extent, scale, super::extent::RENDER_MAX_DIM);
            super::sr::live_scale_config(render, o.extent);
        }
        // The game sizes the terrain ring from the output size (D2R_TERRAIN_RING=formula; the first open wins).
        d2r_map::generation::terrain_cache::set_output_extent(o.extent[0], o.extent[1]);
        owner.own_jobs();
        // The client's units stand where the original unit ground ray meets the floor.
        if !crate::unit_ray::host() {
            println!("world unit ray (drharro): OFF (D2R_UNIT_RAY=0): units straight above their logical point");
        }
        let entry = app.filter(|_| std::env::var_os("D2R_ENTRY_TIMING").is_some_and(|v| v == "1"))
            .and_then(|lease| crate::host_jobs::bind_entry(
                lease.entry_lease(), crate::map_particles::castspawn::gate_generation(),
            ));
        if let Some(a)=app{a.bind_images()?;}
        if let Some(inputs) = inputs {
            let definitions = app.map(|a| a.object_definitions()).unwrap_or_default();
            crate::host_jobs::bind_world_objects(inputs, definitions)?;
        }
        // The server owns mana; the engine's local cast-mana gates admit every
        // cast the client sent (live run 10: Fire Wall and Inferno were withheld by the empty local pool while the
        // server took them). Always on in the client (classfx boundary audit, wiki "Retail combat boundary"):
        // D2R_CLIENT_SERVER_MANA=0 is log-only and prints the local pool's verdict beside each admitted cast.
        let (owned, mana_log) = server_mana_switch(std::env::var("D2R_CLIENT_SERVER_MANA").ok().as_deref());
        crate::map_player_hit::set_server_owned_resources(owned);
        crate::map_player_hit::set_local_mana_log(mana_log);
        // The server's hydra units drive the Hydra heads (bind, attacks); the local AI does not
        // think. Off switch D2R_CLIENT_SERVER_HYDRA=0 (the viewer's live AI against the drawn units).
        let server_hydra = std::env::var("D2R_CLIENT_SERVER_HYDRA").map_or(true, |v| v.trim() != "0");
        crate::map_particles::castapi::hydra::server::set_server(server_hydra);
        crate::map_particles::castapi::hydra::server::reset();
        // Thunder Storm strikes are the server's 0xA3 (target, period, damage); the local ticker keeps
        // the state clock only. Off switch D2R_CLIENT_SERVER_STORM=0 (the viewer's strikes on the drawn units).
        let server_storm = std::env::var("D2R_CLIENT_SERVER_STORM").map_or(true, |v| v.trim() != "0");
        crate::map_particles::castapi::storm_server::set_server(server_storm);
        crate::map_particles::castapi::storm_server::reset();
        // druid-recast 1212: each visible Druid's Armageddon meteors are the server's 0xA3 and its Armageddon / Hurricane
        // tickers run while the server holds the state (castapi::druid_state). Off switch
        // D2R_CLIENT_SERVER_DRUID=0 (the viewer's local meteor picks and table durations).
        let server_druid = std::env::var(crate::map_particles::castapi::druid_state::SERVER_ENV).map_or(true, |v| v.trim() != "0");
        crate::map_particles::cast::reset_druid();
        crate::map_particles::castapi::druid_state::set_server(server_druid);
        crate::map_particles::castapi::set_collision(None);
        crate::map_particles::castapi::reset_withheld();
        crate::world_frame::clear_local_skill_levels();
        let mut acquired = app.map(|a|a.retirement_device());
        let mut world = Self::open_inner(o, confirmed_class, &mut acquired, app).map_err(|error| {
            let out = super::extent::ext();
            if super::sr::mode().is_none() {
                super::sr::live_scale_config(out, out);
            }
            let jobs = owner.finish_jobs();
            let hair = release_world_caches();
            let plan = generated::close_plan();
            let idle = acquired.as_ref().map_or(Ok(()), finish_render_device);
            super::scene_workers::failed(error, super::scene_workers::outcomes([jobs, hair, plan, idle, owner.uploads_after_poll(|| acquired.as_ref().map_or(Ok(()), poll_render_device))]))
        })?;
        world.entry = entry;
        world.host_scope = Some(owner);
        Ok(world)
    }

    /// Sets the
    /// DXIL cache directory the patched wgpu-hal reads and enables the particle pair cache, both in
    /// the prepared cache, before any device exists. `D2R_DXIL_CACHE_DIR` set by the caller wins (empty = off);
    /// `D2R_PAIR_CACHE=0` turns the pair cache off, another value names its directory. Stale temporary files
    /// (older than one hour) are removed as in the viewer.
    ///
    /// # Safety
    /// Calls `std::env::set_var`: only from the process start while no other thread exists.
    pub unsafe fn process_caches() {
        use std::path::PathBuf;
        let prepared = || std::env::var_os(d2r_assets::prepared::ENV_DIR).filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(d2r_assets::prepared::default_dir);
        #[cfg(windows)]
        let dir = match std::env::var_os("D2R_DXIL_CACHE_DIR") {
            Some(d) => PathBuf::from(d),
            None => {
                let dir = prepared().join("dxil");
                // SAFETY: the caller's contract (single-threaded process start).
                unsafe { std::env::set_var("D2R_DXIL_CACHE_DIR", &dir) };
                dir
            }
        };
        #[cfg(windows)]
        if dir.as_os_str().is_empty() {
            println!("world DXIL cache off (D2R_DXIL_CACHE_DIR empty)");
        } else {
            let (n, bytes, removed) = wgpu_hal::dx12::scan_dxil_cache1204(&dir);
            println!("world DXIL cache {}: {n} results, {:.1} MB{}", dir.display(), bytes as f64 / 1e6, if removed > 0 { format!("; {removed} stale temporary files removed") } else { String::new() });
            wgpu_hal::dx12::prewarm_dxil_cache1204(dir);
        }
        let pair_env = std::env::var_os("D2R_PAIR_CACHE").filter(|v| !v.is_empty());
        if pair_env.as_ref().map_or(true, |v| v != "0") {
            let pairs = pair_env.map(PathBuf::from).unwrap_or_else(|| prepared().join("pairs"));
            let (n, bytes, removed) = crate::map_particles::pair_cache::enable(pairs.clone());
            println!("world particle pair cache {}: {n} entries, {:.1} MB{}", pairs.display(), bytes as f64 / 1e6, if removed > 0 { format!("; {removed} stale temporary files removed") } else { String::new() });
        } else {
            println!("world particle pair cache off (D2R_PAIR_CACHE=0)");
        }
        #[cfg(feature = "shader-client")]
        d2r_shader_client::rpc::prewarm_translator();
        // Connected d2r-client never uses Evil Survivors orb-attraction skulls (`prep-skulls`).
        crate::prepared::set_skip_es_skulls(true);
    }

    /// The scene, the source and the camera rig
    /// of this world, for a host that runs the viewer's headless stage child loop itself (`d2r-bestiary-view::stage`,
    /// viewer main.rs `headless` with `Child`). `None` after the source was shut down.
    pub fn stage_parts(&mut self) -> Option<(&mut Scene, &mut Source, &mut Rig)> {
        self.scene.join_particles_latch();
        Some((&mut self.scene, self.src.as_mut()?, &mut self.rig))
    }

    fn walk_grid(&self) -> Option<&d2r_game::walkability::CollisionGrid> {
        self.walk_collision.get_or_init(|| match generated::plan_collision_joined_with_evidence() {
            Ok((grid, _, evidence)) => {
                if let Some(evidence) = evidence {
                    let _ = self.walk_grid_evidence.set(evidence);
                }
                let grid = std::sync::Arc::new(grid);
                // The client moves its own missiles: straight missiles stop at the level's missile barriers.
                crate::map_particles::castapi::set_collision(Some(grid.clone()));
                Some(grid)
            }
            Err(e) => {
                eprintln!("world: walk collision unavailable: {e}");
                None
            }
        }).as_deref()
    }

    /// world level lifecycle: the output extent fixed by the first open of the process (`extent::OUTPUT_EXTENT`);
    /// a later open must ask for it (a reopen after a window resize included). `None` before the first open.
    pub fn process_extent() -> Option<[u32; 2]> {
        // The live pair once a reopen rebased it (`extent::rebase_extent`).
        super::extent::OUTPUT_EXTENT.get().map(|_| super::extent::ext())
    }

    fn open_inner(o: WorldOpenOptions, confirmed_class: Option<u8>, acquired: &mut Option<wgpu::Device>, app:Option<&super::app_device::Borrowed>) -> Result<Self, String> {
        let t0 = *crate::world_limits::PROCESS_T0.get_or_init(Instant::now);
        // The open's own clock. The stage lines below give both: the time into this open (the reload
        // cost) and the process clock (since the first open). The process clock alone read as a 111 s reload after
        // ten earlier worlds (travel run 6, TP back to Worldstone Keep Level 2: the open itself took 2.1 s).
        let open_t = Instant::now();
        let clock = move || open_clock_label(open_t.elapsed(), t0.elapsed()); // Copy: the seed-join thread takes it too
        crate::map_lights::tiles(); // Before the first bank setter, as the viewer's run
        if let Some(g) = d2r_assets::gamefiles::init_from_env().map_err(|e| e.0)? {
            eprintln!("world GAMEFILES mirror {}", g.mirror().display());
        }
        // The avatar worker chooses its asset source immediately. Start it only after
        // GameFiles has been activated, even for callers that open a world directly.
        if let Some(class) = confirmed_class { cast::ahead(&o.root, class); }
        // Translator warm-up: only this program's earlier requests, not every
        // logged request of every program and translator build on this PC (D2R_PRETRANS_WARM_SCOPE=all: all).
        crate::pretrans::start_warm_program();
        super::scene::calibrate_ahead(); // Off the first frame
        cast::begin(); // The cast programs join the particle catalogue (before the prewarm)
        // The prepared entries are process-wide (`prepared::install` once per
        // process); a reopened world (same-act waypoint, act change) reuses the first open's preparation instead of
        // failing with "entries already installed" (live run 8, 2026-11-28).
        crate::prepared::set_skip_es_skulls(true);
        crate::prepared::start_host(&o.root)?;
        let difficulty = d2r_map::generation::seed_world::difficulty_ref(&o.difficulty).ok_or("world: difficulty")?;
        let level = o.plan_level();
    println!("world connected geometry: requested level {}, plan {level}, map seed {:#010x}, difficulty {difficulty}", o.level, o.seed);
    crate::map_particles::rain::set_map_seed(o.seed);
    let walk_trace_scene = super::walk_grid_observation::enabled().then(|| super::walk_target::trace::Scene {
        open_level: o.level.clone(), plan: level.clone(), seed: o.seed, difficulty,
    });
    let plan = PlanArg::Seed { seed: o.seed, difficulty, level };
        // prep P2: the source-independent start work on a thread while the map builds (as the viewer).
        let prewarm = std::env::var("D2R_PREWARM").map_or(true, |v| v != "0").then(|| {
            scene::prewarm(scene::PrewarmArgs {
                root: o.root.clone(),
                stage_export: Default::default(),
                backend: o.backend.clone(),
                generated: true,
                live_orbs: false,
                player_actor: false,
                particle_lit: true,
                lava_fx: super::lava_fx::prewarm_for(Some(&plan)),
            })
        });
        super::load::start_early(&o.root, false); // No avatar load (no play layer)

        // The generated source: runtime producer, the plan's stamped windows nearest the start (viewer: --seed/--level).
        let (producer, pieces, facts) = generated::runtime_producer(&o.root, GENERATED_PIECES, Some(&plan), None).map_err(|e| e.to_string())?;
        let plan_origin_tiles = generated::with_plan(|plan| plan.origin_tiles)
            .ok_or("world: generated placement plan is unavailable")?;
        let near = generated::plan_start().unwrap_or([0., 0.]);
        {
            // grassref GR1: the terrain ring anchor from the start, before any window is produced (as the viewer).
            use d2r_map::generation::game_ring as gr;
            if generated::hybrid_runtime().is_none() {
                gr::set_ring_anchor(gr::anchor_from_world([near[0], 0., near[1]]));
            }
            println!("world {}", gr::anchor_status());
        }
        // The seed windows around the confirmed arrival (`generated::set_arrival`).
        let seed_near = match generated::arrival_near(plan_origin_tiles) {
            Some(at) => {
                println!("world seed at arrival: seed windows ranked around the hero's arrival [{:.0}, {:.0}] (play start [{:.0}, {:.0}]; D2R_SEED_AT_ARRIVAL=0 off)", at[0], at[1], near[0], near[1]);
                at
            }
            None => near,
        };
        let (stamped, _void) = generated::connected_stamped_windows(seed_near).map_err(|e| e.to_string())?;
        if stamped.is_empty() {
            return Err("world: no plan window has a terrain stamp".into());
        }
        let plan_cap = stamped.len().max(GENERATED_CATALOGUE).min(PLAN_CATALOGUE_MAX); // plan_caps_auto
        let plan_stamped = if generated::hybrid_runtime().is_none() { stamped.clone() } else { vec![] };
        // The four nearest stamped windows are the start view's near set, so all four
        // are produced while the device opens and Scene::new runs instead of two there and two in priming.
        // D2R_SEED_WINDOWS=<n>: n windows (2 = the producer count, as before).
        let seed_n = std::env::var("D2R_SEED_WINDOWS").ok().and_then(|v| v.parse::<usize>().ok()).filter(|&n| n > 0).unwrap_or(SEED_WINDOWS);
        // The seed is the stamped windows the start view draws (the frame's own on-screen
        // test: footprint hit and frustum), nearest first. The nearest four by centre left out a window of the start
        // view and held one outside it, so the first resident frame waited for a window produced in priming.
        // D2R_SEED_ONSCREEN=0: the nearest D2R_SEED_WINDOWS windows, as before.
        let seed: Vec<_> = {
            let onscreen = if std::env::var("D2R_SEED_ONSCREEN").is_ok_and(|v| v.trim() == "0") { vec![] } else {
                // The start view is the hero's arrival (run S5: seeds at the play start, black ground).
                let rig = Self::rig_at([seed_near[0], v::FALLBACK_FLOOR_Y, seed_near[1]]);
                let (f, fp) = (rig.frame(0.), rig.footprint());
                stamped.iter().copied().filter(|k| {
                    let b = Source::window_bounds(k);
                    v::hit(&b, &fp) && v::window_in_frustum(&b, &f.view, &f.projection)
                }).take(seed_onscreen_max()).collect()
            };
            if onscreen.is_empty() { stamped.into_iter().take(seed_n).collect() } else {
                println!("world loadperf seed view: {} stamped windows on screen at the start (D2R_SEED_ONSCREEN=0: the nearest {seed_n})", onscreen.len());
                onscreen
            }
        };
        println!("world seed4_1300: {} seed windows {:?} (D2R_SEED_WINDOWS={GENERATED_PRODUCERS}: as before)", seed.len(), seed.iter().map(|k| k.to_string()).collect::<Vec<_>>());
        let descriptor = serde_json::json!({"viewer":"world client host","world_seed":151,"producer":"runtime",
            "label":"908 WindowEngine: Rust stages + original terrain cache CS (GPU, SDK DXC -Od)","facts":facts});
        let gpu_windows = if plan_stamped.is_empty() { GPU_WINDOWS } else { plan_cap.max(GPU_WINDOWS) };
        let setup_windows = if plan_stamped.is_empty() { GPU_WINDOWS } else { plan_cap };
        // The seed windows are produced on their thread while
        // the device opens and Scene::new runs (it reads only their keys). D2R_SEED_OVERLAP=0: produced first, as
        // before.
        let overlap = std::env::var("D2R_SEED_OVERLAP").map_or(true, |v| v != "0");
        let (mut early, mut pending) = (None, None);
        if overlap {
            pending = Some(Source::begin_generated(&descriptor, "runtime", producer, &seed, source_workers(), GENERATED_PRODUCERS, plan_cap, CACHE_MIB << 20, GENERATED_PIN_MIB << 20).map_err(|e| e.to_string())?);
            println!("world seed windows started {} (W5: produced while the device opens and the scene is built)", clock());
        } else {
            let mut src = Source::start_generated(&descriptor, "runtime", producer, &seed, source_workers(), GENERATED_PRODUCERS, plan_cap, CACHE_MIB << 20, GENERATED_PIN_MIB << 20)
                .map_err(|e| e.to_string())?;
            if let Err(e) = rig::setup_generated_source(&mut src, setup_windows, &plan_stamped, plan_cap, &seed) {
                return Err(super::scene_workers::failed(e, src.shutdown().map_err(|e| e.to_string())));
            }
            println!("world source online {}: {}", clock(), src.receipt);
            early = Some(src);
        }
        // A failed step after this point joins the seed thread before it returns.
        let abandon = |early: Option<Source>, pending: Option<super::source::PendingSource>| {
            let shut = match (early, pending) {
                (Some(s), _) => s.shutdown(),
                (None, Some(p)) => p.finish().and_then(|s| s.shutdown()),
                (None, None) => Ok(()),
            };
            shut.map_err(|e| e.to_string())
        };

        // Device + scene. clientload HOOK: the earlier world's device when it is kept.
        let dev = if let Some(a)=app { a.scene_device() } else { match kept_device(&o.backend) {
            Some(dev) => {
                println!("world keepdev: the world device of the earlier world is used again ({}; {}=0: a new device per world)", dev.info.name, crate::map_particles::castspawn::KEEP_DEVICE_ENV);
                dev
            }
            None => {
                let d = match crate::world_device::open_world_device(&o.backend, false, "world client Vulkan owner", &crate::world_device::plain_vulkan_owner) {
                    Ok(d) => d,
                    Err(e) => {
                        return Err(super::scene_workers::failed(e, abandon(early, pending)));
                    }
                };
                if !crate::world_device::world_gpu_accepted(d.info.device_type) {
                    return Err(super::scene_workers::failed(format!("world: discrete GPU required, got {:?}", d.info.name), abandon(early, pending)));
                }
                let dev = Device { instance: d.instance, device: d.device, queue: d.queue, info: d.info, owner: d.owner };
                keep_new_device(&o.backend, &dev);
                dev
            }
        }};
        *acquired = Some(dev.device.clone());
        let rig = Self::rig_at([near[0], v::FALLBACK_FLOOR_Y, near[1]]);
        let f0 = rig.frame(0.);
        let mut moved = rig.cam;
        moved.eye[0] += 97.5;
        moved.eye[2] += 41.25;
        let f1 = AuthoredFrame { view: moved.view(), ..f0.clone() };
        let start_keys: Vec<String> = match (&early, &pending) {
            (Some(s), _) => s.tiles.iter().map(|t| t.key.clone()).collect(),
            (None, Some(p)) => p.key_strings(),
            (None, None) => unreachable!("a source or a pending generated source"),
        };
        let args = SceneArgs {
            root: o.root.clone(),
            stage_export: Default::default(),
            grass_wgsl: Default::default(),
            backend: o.backend.clone(),
            gpu_windows,
            evict_after: EVICT_AFTER,
            upload_mib: UPLOAD_MIB,
            upload_dest_mib: UPLOAD_DEST_MIB,
            vram_headroom_mib: VRAM_HEADROOM_MIB,
            upload_ms: UPLOAD_MS,
            foliage: true, // map-scene (implied by map-viewer)
            foliage_windows: 0,
            shadows: true,
            ppr: true,
            particle_lit: true,
            unit_light: true,
            model_source_instances: false,
            clock_start: clock_start(), // D2R_CLOCK_START=slot,frac (test clock; default allocated)
            generated_pieces: Some(pieces),
            live_orbs: false,
            player_actor: false,
            upload_stall_fatal: false, // window play: the stall prints and the frame continues
            prewarm,
        };
        // The seed windows are joined, admitted and demanded on a thread while Scene::new
        // runs, so their validation and renderer preparation start when they are produced instead of at the first
        // frame. D2R_SEED_JOIN_EARLY=0: joined after Scene::new and demanded by the first frame, as before.
        let join_early = pending.is_some() && !std::env::var("D2R_SEED_JOIN_EARLY").is_ok_and(|v| v.trim() == "0");
        let mut joining = None;
        if join_early && let Some(p) = pending.take() {
            let plan_stamped = plan_stamped.clone();
            joining = Some(spawn_seed_join(p, move |p| -> Result<Source, String> {
                let mut s = p.finish().map_err(|e| e.to_string())?;
                if let Err(e) = rig::setup_generated_source(&mut s, setup_windows, &plan_stamped, plan_cap, &[]) {
                    return Err(super::scene_workers::failed(e, s.shutdown().map_err(|e| e.to_string())));
                }
                println!("world source online {} (loadperf early join, beside Scene::new): {}", clock(), s.receipt);
                if let Err(e) = s.demand_start() {
                    return Err(super::scene_workers::failed(e, s.shutdown().map_err(|e| e.to_string())));
                }
                Ok(s)
            }, |work| std::thread::Builder::new().name("seed-join".into()).spawn(work),
                |p| abandon(None, Some(p)))?);
        }
        let join_source = |job: std::thread::JoinHandle<Result<Source, String>>| job.join().unwrap_or_else(|_| Err("world: seed join thread panic".into()));
        let mut scene = match Scene::new_on(dev, args, (f0, f1), &start_keys, None, app) {
            Ok(s) => s,
            Err(e) => {
                let shut = match joining {
                    Some(job) => join_source(job).and_then(|s| s.shutdown().map_err(|e| e.to_string())),
                    None => abandon(early, pending),
                };
                return Err(super::scene_workers::failed(e.to_string(), shut));
            }
        };
        // prep W5: the seed windows join here (produced while the device opened and the scene was built).
        let mut src = match (early, pending, joining) {
            (_, _, Some(job)) => join_source(job).map_err(|e| super::scene_workers::failed(e, scene.finish_workers()))?,
            (Some(s), _, None) => s,
            (None, Some(p), None) => {
                let mut s = p.finish().map_err(|e| super::scene_workers::failed(e, scene.finish_workers()))?;
                if let Err(e) = rig::setup_generated_source(&mut s, setup_windows, &plan_stamped, plan_cap, &[]) {
                    scene.stop_worker_ingress();
                    let shut = s.shutdown().map_err(|e| e.to_string());
                    return Err(super::scene_workers::failed(e, super::scene_workers::outcomes([shut, scene.finish_workers()])));
                }
                println!("world source online {} (W5, after Scene::new): {}", clock(), s.receipt);
                s
            }
            (None, None, None) => unreachable!("a source or a pending generated source"),
        };
        let observe_local_body = std::env::var("D2R_CLIENT_HARROGATH_BODY").as_deref() == Ok("1");
        let town = scene.args.generated_pieces.as_ref()
            .filter(|pieces| entry_floor::town_support(&o.level, pieces.hybrid.is_some()));
        let harrogath_waypoint = town.and_then(|pieces| {
            entry_floor::HarrogathWaypoint::load(&o.root, &pieces.assembly)
                .unwrap_or_else(|e| { eprintln!("world Harrogath waypoint floor withheld: {e}"); None })
        });
        let harrogath_platform = town
            .and_then(|pieces| match entry_floor::HarrogathPlatform::load(&o.root, &pieces.assembly, observe_local_body) {
                Ok(platform) => platform,
                Err(error) => {
                    eprintln!("world Harrogath arrival floor withheld: {error}");
                    None
                }
            });
        if let Some(platform) = &harrogath_platform {
            platform.add_to_source(&mut src.floor);
        }
        println!("world scene ready {}: {}", clock(), scene.receipt);
        #[cfg(windows)]
        wgpu_hal::dx12::flush_dxil_bundle1204();
        if let Some(s) = crate::pretrans::summary() {
            println!("world {s} (at scene ready)"); // clientload (log only)
        }
        crate::map_external_units::with_external_units(|u| u.clear()); // no unit of an earlier world in the process store
        // The server object set and its storage (the camp object models' source). Without the
        // storage there is no set: server objects on a camp preset still draw there, others are not drawn.
        let objects_source = match d2r_assets::source::ExtractedFolder::new(o.root.join(".local/extracted")) {
            Ok(s) => {
                use crate::object_pick::actors::{RING_WINDOWS, ServerObjects};
                let mut objects = ServerObjects::new(RING_WINDOWS).with_bank_visibility(scene.camp_models_enabled);
                // Server ground items load from the same storage.
                let mut ground = crate::ground_actors::GroundItemActors::new(crate::ground_actors::RING_WINDOWS);
                // hitch-prewarm: new object and ground item kinds load on workers from their own storage reader.
                let worker_root = o.root.join(".local/extracted");
                let worker_source: crate::ground_actors::WorkerSource = std::sync::Arc::new(move || {
                    d2r_assets::source::ExtractedFolder::new(&worker_root).ok().map(|s| Box::new(s) as Box<dyn d2r_assets::source::AssetSource + Send>)
                });
                objects.set_worker_source(worker_source.clone());
                ground.set_worker_source(worker_source);
                scene.objects = Some(objects);
                scene.ground_item_actors = Some(ground);
                Some(s)
            }
            Err(e) => {
                println!("world server objects WITHHELD (source: {e})");
                None
            }
        };
        let ambient_critters = super::ambient_critters::AmbientCritters::open(
            &o.root,
            o.seed,
            generated::plan_levels(),
        );
        let now = Instant::now();
        Ok(Self {
            scene,
            src: Some(src),
            rig,
            frame: 0,
            body_frame: None,
            started: now,
            last: now,
            fixed_dt: None,
            unit_clock: UnitClock::Wall,
            bench_actor_trace: BenchActorTrace::default(),
            local_hero: None,
            fallback_owner: None,
            focus: near,
            plan_origin_tiles,
            walk_trace_scene,
            walk_grid_evidence: std::sync::OnceLock::new(),
            walk_collision: std::sync::OnceLock::new(),
            walk_objects: std::sync::Mutex::new(None),
            plane_height: std::sync::atomic::AtomicU32::new(0f32.to_bits()),
            terrain_frame: TerrainFrame::default(),
            floorless_ground: false,
            travel_awaited_line: None,
            view_pending: Default::default(),
            harrogath_platform,
            harrogath_waypoint,
            view_projection: [0.; 16],
            body_inventory: None,
            external_bounds: vec![],
            units: WorldUnits::default(),
            ambient_critters,
            unit_stage: UnitStage::default(),
            overlay_effects: Default::default(),
            warcry_recipients: Default::default(),
            warlock_draw: Default::default(),
            warlock_targets: Default::default(),
            meditation: meditation::MeditationDraw::default(),
            auras: confirmed_auras::AuraDraw::default(),
            aura_turns: confirmed_auras::AuraTurns::default(),
            local_war_cry_owner: None,
            cows_waiting: None,
            objects_source,
            object_bounds: vec![],
            hidden_door_bounds: vec![],
            object_roots: Vec::new(),
            stash_root: None,
            loot_pillars: Default::default(),
            ground_bounds: vec![],
            other_bounds: vec![],
            player: Default::default(),
            motion: None,
            others: Vec::new(),
            observe_local_body,
            local_ground: Default::default(),
            whirlwind_owner: None,
            pending_local_leap: None,
            local_whirlwind_active: None,
            local_held_whirlwind: false,
            equip: Default::default(),
            entry: None,
            host_scope: None,
            app: None,
            revealed_missiles: Default::default(),
            other_casts: Default::default(),
            resize: Resize::default(), // (fullscreen B)
            cold_caches_released: false,
        })
    }

    /// The on-foot rig over `focus` in the original mode-1 framing (viewer main.rs `run` with `--play`, original camera).
    fn rig_at(focus: [f32; 3]) -> Rig {
        let cam = rig::foot_pose(focus, v::ORIGINAL_MODE1_DISTANCE);
        Rig {
            cam,
            mode: Mode::Gameplay(focus),
            params: FlyParams { margin: PLAY_FLY_MARGIN, ..FlyParams::default() },
            view_distance: v::VIEW_DISTANCE,
            prev_eye: cam.eye,
            velocity: [0., 0.],
            generated_lead: Some(GENERATED_LEAD_S),
            fly_min_distance: 2. * v::ORIGINAL_MODE1_DISTANCE,
            chase: None,
            chase_yaw: 0.,
            fly_near: FLY_NEAR,
            flyfeel: Default::default(),
            foot_distance: v::ORIGINAL_MODE1_DISTANCE,
            yaw_rate: 0.,
            prev_yaw: cam.yaw_deg,
        }
    }

    /// Ends the producers after the GPU work drained (viewer: `scene.drain()` then `src.shutdown()`).
    ///
    /// world level lifecycle (monster): then drops the scene with its device, its held units, server objects
    /// and ground items, and forgets the process plan (`generated::close_plan`), so the next confirmed level opens
    /// with [`Self::open`] in the same process.
    pub fn close(mut self) -> Result<(), String> {
        #[cfg(windows)]
        wgpu_hal::dx12::flush_dxil_bundle1204();
        crate::map_particles::pair_cache::flush_bundle();
        let joined = super::scene_workers::outcomes([
            self.scene.take_pending_particle_error().map_or(Ok(()), Err),
            self.scene.join_particles(),
        ]);
        self.reset_warcry_recipients();
        let app=self.app.take();
        let owner = self.host_scope.take();
        if let Some(g) = &owner { g.seal_jobs(); }
        let device = self.scene.dev.device.clone();
        // Each step is timed (one line per close), the evidence for a blocked teardown.
        let t = std::time::Instant::now();
        let mut laps = Vec::new();
        let mut lap = |name: &str, laps: &mut Vec<String>| laps.push(format!("{name} {:.2} s", t.elapsed().as_secs_f64()));
        self.scene.stop_worker_ingress();
        if self.scene.sr.is_none() {
            let out = super::extent::ext();
            super::sr::live_scale_config(out, out);
        }
        crate::map_external_units::with_external_units(|u| u.clear());
        crate::ragdoll::notify_scene_reset();
        let shut = self.src.take().map_or(Ok(()), |s| s.shutdown().map_err(|e| e.to_string()));
        let workers = self.scene.finish_workers_with(|| lap("producers stopped", &mut laps));
        lap("drain", &mut laps);
        self.reclaim_over_budget_after_drain(workers.is_ok());
        lap("over-budget drain", &mut laps);
        // The map scene (the first field, so the drop order is unchanged) is dropped
        // field by field and timed; the other fields follow at the end of the block, as before.
        let scene_drop = {
            let me = self;
            let WorldScene { scene, .. } = me;
            if std::env::var("D2R_CLOSE_LAPS").is_ok_and(|v| v.trim() == "0") {
                drop(scene);
                None
            } else {
                Some(scene.drop_timed())
            }
        };
        lap("scene dropped", &mut laps);
        println!("906 close (cumulative): {}", laps.join(", "));
        if let Some(fields) = scene_drop {
            println!("906 close loadperf map scene drop: {fields} (D2R_CLOSE_LAPS=0 off)");
        }
        // The shared render targets and the
        // HDR pair are process statics. The next open makes a new instance whose device hashes as the first one's
        // (the same wgpu-core id), so the pool handed the closed device's textures to the new display chain
        // (wgpu-core "Cannot get TextureViewId(20,2), found other resource TextureViewId(20,1)" at
        // `MapDisplay::new`, client-casts --reopen, 2026-11-28). Drop them with their device.
        let joined = world_jobs_outcome(joined, app.is_some());
        let jobs = world_jobs_outcome(owner.as_ref().map_or(Ok(()), |g| g.finish_jobs()), app.is_some());
        let hair = release_world_caches();
        let forgot = generated::close_plan();
        let idle = finish_render_device(&device);
        let result=super::scene_workers::outcomes([joined, shut, workers, jobs, hair, forgot, idle, owner.as_ref().map_or(Ok(()), |g| g.uploads_after_poll(|| poll_render_device(&device)))]);
        match app {Some(a)=>a.finish(result),None=>result}
    }
}

/// The world device of this
/// process, kept across the worlds a level change opens (each world was given a new device before, device). The
/// closed scene's objects are dropped with it as before ([`WorldScene::close`], [`release_device_caches`]);
/// only the device, its queue and instance stay. The window still gives up its own handles at a reopen and takes them
/// again with the next host (`Gfx::with_world`).
static KEPT_DEVICE: std::sync::Mutex<Option<(String, Device)>> = std::sync::Mutex::new(None);

pub(crate) fn has_kept_world_device() -> bool {
    KEPT_DEVICE.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

pub(crate) fn keep_device_caches_live() -> bool {
    super::app_device::has_live_app_gpu() || has_kept_world_device()
}

fn release_kept_device_caches() {
    if !super::app_device::has_live_app_gpu() {
        crate::map_terrain::release_pipeline_cache();
        crate::map_standard::release_pipeline_cache();
        #[cfg(feature = "map-particles")]
        crate::map_particles::particle_gpu::release_pair_pipeline_cache();
        crate::terrain_cache_compute::release_resident_rings();
        crate::shader_checks::clear_memo();
    }
}

/// Switching from connected gameplay to a front-end device ends same-device reuse between levels.
pub(super) fn retire_kept_world_device() {
    crate::map_particles::particle_gpu::imageshare::release_kept();
    let old = KEPT_DEVICE.lock().unwrap_or_else(|e| e.into_inner()).take();
    release_kept_device_caches();
    drop(old);
}

fn copy_device(d: &Device) -> Device {
    Device { instance: d.instance.clone(), device: d.device.clone(), queue: d.queue.clone(), info: d.info.clone(), owner: d.owner.clone() }
}
fn kept_device(backend: &str) -> Option<Device> {
    if !crate::map_particles::castspawn::keep_device_on() {
        return None;
    }
    let k = KEPT_DEVICE.lock().ok()?;
    k.as_ref().filter(|(b, _)| b == backend).map(|(_, d)| copy_device(d))
}
fn keep_new_device(backend: &str, dev: &Device) {
    let released = crate::map_particles::particle_gpu::imageshare::release_kept();
    if released > 0 {
        println!("world keepdev: a new world device; {released} cast images kept on the earlier one released");
    }
    release_kept_device_caches();
    let previous = if crate::map_particles::castspawn::keep_device_on() {
        let mut k = KEPT_DEVICE.lock().unwrap_or_else(|e| e.into_inner());
        k.replace((backend.to_string(), copy_device(dev)))
    } else {
        KEPT_DEVICE.lock().unwrap_or_else(|e| e.into_inner()).take()
    };
    drop(previous);
}

/// What the closed
/// world's own workers recorded (`host_jobs::record_failure`, a worker that panicked) is that world's outcome.
/// On the shared app device (`leased`, the connected client) it is printed here and no longer fails the close. A
/// failed close became the standing failure of the app device (`app_device::Borrowed::finish`); it refused
/// the next world's ticket with that text, so the act change ended the game and the process. The device's health,
/// its uploads, the producers, the scene workers and the plan's close still fail the close.
/// `D2R_WORLD_JOB_FAILURES_FATAL=1`: as before.
fn world_jobs_outcome(jobs: Result<(), String>, leased: bool) -> Result<(), String> {
    world_jobs_decision(jobs, leased && !std::env::var("D2R_WORLD_JOB_FAILURES_FATAL").is_ok_and(|v| v.trim() == "1"))
}
fn world_jobs_decision(jobs: Result<(), String>, logged_only: bool) -> Result<(), String> {
    match jobs {
        Err(e) if logged_only => {
            println!("906 close the closed world's workers reported: {e}; logged, the close goes on (D2R_WORLD_JOB_FAILURES_FATAL=1: fails the close)");
            Ok(())
        }
        other => other,
    }
}
/// The pending source already owns live seed and producer threads. Retain it on
/// the world opener until a worker can take it, even when spawning drops the closure.
fn spawn_seed_join<P: Send + 'static, R: Send + 'static>(
    pending: P,
    finish: impl FnOnce(P) -> R + Send + 'static,
    spawn: impl FnOnce(Box<dyn FnOnce() -> R + Send>) -> std::io::Result<std::thread::JoinHandle<R>>,
    abandon: impl FnOnce(P) -> Result<(), String>,
) -> Result<std::thread::JoinHandle<R>, String> {
    let owner = std::sync::Arc::new(std::sync::Mutex::new(Some(pending)));
    let take = |slot: &std::sync::Mutex<Option<P>>| {
        slot.lock().unwrap_or_else(|e| e.into_inner()).take().expect("pending seed source has one owner")
    };
    let worker = owner.clone();
    spawn(Box::new(move || finish(take(&worker)))).map_err(|e| {
        super::scene_workers::failed(format!("world: seed join thread: {e}"), abandon(take(&owner)))
    })
}

#[cfg(test)]
mod world_jobs_tests {
    #[test]
    fn seed_join_spawn_refusal_drains_pending_work_and_keeps_both_errors() {
        let pending = std::thread::spawn(|| "seed finished");
        let mut drained = false;
        let result = super::spawn_seed_join(
            pending,
            |_| panic!("no worker launched"),
            |_| Err(std::io::Error::other("refused")),
            |job| {
                assert_eq!(job.join().unwrap(), "seed finished");
                drained = true;
                Err("producer shutdown failed".into())
            },
        );
        assert!(drained);
        assert_eq!(result.err().as_deref(), Some("world: seed join thread: refused; producer shutdown failed"));
    }

    #[test]
    fn seed_join_success_transfers_pending_work_once() {
        let pending = std::thread::spawn(|| 37);
        let job = super::spawn_seed_join(
            pending, |job| job.join().unwrap(), |work| Ok(std::thread::spawn(work)),
            |_| panic!("successful spawn cannot abandon its source"),
        ).unwrap();
        assert_eq!(job.join().unwrap(), 37);
    }

    /// A worker failure of the closed world fails its close only where it is asked to.
    #[test]
    fn a_worker_failure_of_the_closed_world_is_logged_and_the_close_goes_on() {
        let failure = || Err::<(), String>("monster kind tyrael2: walk: Source animation not found".into());
        assert_eq!(super::world_jobs_decision(failure(), true), Ok(()));
        assert_eq!(super::world_jobs_decision(failure(), false), failure(), "standalone hosts and the off switch");
        assert_eq!(super::world_jobs_decision(Ok(()), true), Ok(()));
    }
}

/// The device-keyed process caches a closed world must drop (see [`WorldScene::close`]). clientload HOOK: a
/// failed open runs it as well; the level coverage batch opened Den of Evil after a refused Bloody Foothills open,
/// and the display chain took the refused open's pooled target ("Cannot get TextureViewId(20,2), found other
/// resource TextureViewId(20,1)" at `MapDisplay::new_with_aa`, levels1, 2026-11-28).
fn release_world_caches() -> Result<(), String> {
    let hair = release_device_caches();
    crate::map_particles::castapi::hydra::server::reset();
    crate::map_particles::castapi::storm_server::reset();
    crate::map_particles::cast::reset_druid();
    crate::map_particles::castapi::set_collision(None);
    crate::map_particles::castapi::reset_withheld();
    crate::world_frame::clear_local_skill_levels();
    let keep_biome = super::next_map_warm::pinned_biome();
    let _ = d2r_map::generation::window_producer::release_idle_caches_except(keep_biome.as_deref());
    WorldScene::release_cold_caches();
    hair
}

/// Waits for all submitted work. A slow card gets [`RETIRE_LIMIT`](crate::host_jobs::upload_epoch::RETIRE_LIMIT) with log lines.
pub(super) fn finish_render_device(device: &wgpu::Device) -> Result<(), String> {
    use crate::host_jobs::upload_epoch::{RETIRE_LIMIT, poll_until};
    poll_until("the graphics card's submitted work", RETIRE_LIMIT, |step| {
        match device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(step) }) {
            Ok(_) => Ok(true),
            Err(wgpu::PollError::Timeout) => Ok(false),
            Err(e) => Err(format!("{e:?}")),
        }
    }).map_err(|e| format!("renderer retirement device poll: {e}"))
}

pub(super) fn poll_render_device(device: &wgpu::Device) -> Result<(), String> {
    device.poll(wgpu::PollType::Poll).map(|_| ()).map_err(|e| format!("renderer retirement device poll: {e:?}"))
}

pub(super) fn release_device_caches() -> Result<(), String> {
    crate::rt_pool::release();
    crate::hdr_pair::unregister();
    // The same for the device-keyed caches (key-4 skin pipeline, hair mip objects, dynamic group layouts).
    crate::map_actor::gpuskin::release();
    #[cfg(feature = "map-shadow")]
    crate::map_hair::release_mips();
    crate::dynoff::release();
    // The hero hair looks prepared beside the scene build (realm fur_shared).
    #[cfg(feature = "map-shadow")]
    let hair = super::scene_workers::outcomes([
        crate::fur_shared::release_checked().1,
        crate::fur_ready::release_checked().1,
    ]);
    #[cfg(not(feature = "map-shadow"))]
    let hair = Ok(());
    crate::gpumem::forget(); // The memory report's device
    crate::vram_tracking::forget();
    // The same for the caches that compare a view or hold one object per process: the grunge unit mask
    // (keyed by the scene depth view, which a same-plan reopen recreates with the same wgpu-core id, so the mask
    // drew into the closed instance's view: "Cannot get non-existent resource TextureViewId(1805,1)",
    // clientmap client-map-windows camp off/on, 2026-11-28), the grass record shift and the pass timestamps.
    crate::map_grunge_mask::release();
    crate::map_grass::grass_frame::release();
    crate::frame_gpu::release();
    hair
}

/// The environment has one event slot. Wait for any other event to finish fading out.
fn sync_terror_zone(layer: &mut crate::map_vis_event::VisEventLayer, confirmed: bool) {
    use d2r_map::vis_event::VisEvent::Desecrated;

    if layer.state.slot.is_some_and(|slot| slot.event != Desecrated) {
        return;
    }
    if confirmed {
        layer.start(Desecrated, false);
    } else {
        layer.stop(Desecrated, false);
    }
}

#[cfg(test)]
mod terror_zone_tests {
    use super::sync_terror_zone;
    use crate::map_vis_event::VisEventLayer;
    use d2r_map::vis_event::{EventDefinition, VisEvent::{Desecrated, TaintedSun}, VisEventMap};

    fn layer() -> VisEventLayer {
        let mut layer = VisEventLayer::default();
        let mut map = VisEventMap::default();
        for event in [Desecrated, TaintedSun] {
            map.events.insert(event, EventDefinition {
                in_seconds: 4.0,
                out_seconds: 4.0,
                single: None,
                per_biome: Default::default(),
            });
        }
        layer.map = Some(map);
        layer
    }

    #[test]
    fn repeated_membership_preserves_fades_and_reentry_reverses_exit() {
        let mut layer = layer();
        sync_terror_zone(&mut layer, true);
        layer.step(1.0);
        sync_terror_zone(&mut layer, true);
        layer.step(1.0);
        assert_eq!(layer.status(), Some((Desecrated, 0.5, true)));
        sync_terror_zone(&mut layer, false);
        layer.step(1.0);
        sync_terror_zone(&mut layer, false);
        layer.step(0.0);
        assert_eq!(layer.status(), Some((Desecrated, 0.25, false)));
        sync_terror_zone(&mut layer, true);
        layer.step(1.0);
        assert_eq!(layer.status(), Some((Desecrated, 0.5, true)));
        sync_terror_zone(&mut layer, false);
        layer.step(2.0);
        assert_eq!(layer.state.slot, None);
    }

    #[test]
    fn unrelated_event_keeps_the_slot_until_its_fade_finishes() {
        let mut layer = layer();
        assert!(layer.start(TaintedSun, true));
        for active in [true, false] {
            if !active {
                assert!(layer.stop(TaintedSun, false));
                layer.step(1.0);
            }
            let before = layer.state;
            sync_terror_zone(&mut layer, true);
            sync_terror_zone(&mut layer, false);
            assert_eq!(layer.state, before);
        }
        layer.step(3.0);
        sync_terror_zone(&mut layer, true);
        assert_eq!(layer.state.active_event(), Some(Desecrated));
    }
}

fn generic_event_level(skill: u32, caster: Option<(u32, [f32; 2])>) -> u32 {
    if caster.is_none() {
        other_casts::local_cast_level(skill)
    } else {
        1
    }
}

impl WorldScene {
    /// A server skill event of a repurposed or mod-added skill: what its row's program functions draw.
    fn generic_skill_event(&mut self, event: crate::world_frame::SkillEvent) -> Option<String> {
        use crate::map_particles::castapi;
        let withhold = |e: &str| castapi::withhold_once(event.skill, &format!("server event {} of skill {}: {e}", event.param, event.skill));
        let level = generic_event_level(event.skill, event.caster);
        let cast = match castapi::event_cast_at(event.skill, level, event.param.into()) {
            Ok(cast) => cast?,
            Err(e) => return withhold(&e),
        };
        let Some(xz) = event.at_xz else { return withhold("its position is unknown") };
        let p = act_to_plan_hd(xz, self.plan_origin_tiles);
        let y = self.src.as_ref().and_then(|s| s.floor.unit_height(p[0], p[1])).unwrap_or(0.0);
        let at = crate::unit_ray::feet(p, y);
        let caster = event.caster.map(|(_, xz)| act_to_plan_hd(xz, self.plan_origin_tiles)).or(self.local_hero.map(|h| h.ground_hd));
        let from = caster.map_or(at, |p| crate::unit_ray::feet(p, self.src.as_ref().and_then(|s| s.floor.unit_height(p[0], p[1])).unwrap_or(y)));
        let input = other_casts::cast_input(from, at, "", 0.0, 0.0);
        crate::classfx::double_throw::set_context_caster(event.caster.map(|(id, _)| id));
        self.scene.join_particles_latch();
        let Some(ps) = self.scene.p_streamer.as_mut() else { return None };
        let refusal = other_casts::start_event(ps, &self.scene.args.root, &cast, &input).map_or_else(Some, |started| started.refusal());
        refusal.and_then(|e| withhold(&e))
    }
}

impl WorldFrameHost for WorldScene {
    fn set_terrorized(&mut self, confirmed: bool) {
        sync_terror_zone(self.scene.vis_event(), confirmed);
    }

    fn device(&self) -> (&wgpu::Instance, &wgpu::Device, &wgpu::Queue) {
        (&self.scene.dev.instance, &self.scene.dev.device, &self.scene.dev.queue)
    }

    fn ground(&self, x: f32, z: f32) -> Option<f32> {
        self.terrain_frame.ground(x, z)
    }

    fn set_local_hero(&mut self, hero: Option<crate::world_frame::LocalHero>) {
        self.fallback_owner = None;
        if self.local_hero.map(|h| (h.player, h.class)) != hero.map(|h| (h.player, h.class)) {
            self.set_whirlwind_owner(None);
            self.set_local_ground(None);
        }
        self.local_hero = hero.map(|mut hero| {
            hero.ground_hd = act_to_plan_hd(hero.ground_hd, self.plan_origin_tiles);
            hero
        });
        crate::map_particles::castapi::druid_state::set_local(self.local_hero.map(|h| h.player));
    }

    fn break_local_particle_trails(&mut self) {
        for effect in &mut self.scene.p_streamer.casts {
            effect.break_local_trail();
        }
    }

    fn set_assigned_local_hero(&mut self, hero: Option<crate::world_frame::LocalHero>, owner: Option<(u32, u64)>) {
        self.set_local_hero(hero);
        if self.observe_local_body {
            self.fallback_owner = owner.filter(|&(id, _)| hero.is_some_and(|h| h.player == id));
        }
    }

    fn set_local_ground(&mut self, ground: Option<crate::world_frame::LocalGroundFrame>) {
        self.local_ground.update(ground, self.scene.others.as_mut());
    }

    fn set_local_motion(&mut self, motion: Option<crate::locomotion::HeroMotion>) {
        self.motion = motion;
    }

    fn local_action_hands_ready(&self, player: u32, class: u8, worn: &[(String, String)]) -> bool {
        if !crate::equip::on() || !super::others::on() {
            return true;
        }
        self.local_hero.is_some_and(|h| h.player == player && h.class == class)
            && self.scene.others.as_ref().is_some_and(|o| o.local_action_hands_ready(player, class, worn))
    }

    fn set_local_worn(&mut self, worn: Option<Vec<(String, String)>>) {
        if self.equip.set_worn(worn) {
            self.set_whirlwind_owner(None);
            self.set_local_ground(None);
        }
    }

    fn set_local_down(&mut self, down: Option<crate::world_frame::OtherPlayerPose>) {
        if down.is_some_and(|pose| !matches!(pose, crate::world_frame::OtherPlayerPose::Loco(_))) {
            self.set_whirlwind_owner(None);
            self.set_local_ground(None);
        }
        self.equip.set_down(down);
    }

    fn set_worn_colours(&mut self, colours: std::sync::Arc<std::collections::BTreeMap<u32, Vec<(String, crate::equip::colour::ColourItem)>>>) {
        self.equip.set_colours(colours);
    }

    fn set_other_players(&mut self, mut players: Vec<crate::world_frame::OtherPlayer>) {
        // Act HD -> plan HD as the local hero.
        for p in &mut players {
            p.ground_hd = act_to_plan_hd(p.ground_hd, self.plan_origin_tiles);
            if let crate::world_frame::OtherPlayerPose::Cast { target_hd: Some(t), .. } = &mut p.pose {
                *t = act_to_plan_hd(*t, self.plan_origin_tiles);
            }
        }
        self.others = players;
    }

    fn other_players_drawn(&self) -> [usize; 2] {
        self.scene.others.as_ref().map_or([self.others.len(), 0], |o| o.counts())
    }

    fn set_focus(&mut self, xz: [f32; 2]) {
        self.focus = act_to_plan_hd(xz, self.plan_origin_tiles);
    }

    /// Loads the kinds' shared actor sets into the scene's monster renderer (viewer monsters `load_cows`: the same
    /// `Cows::load_kinds` and ranked skeletons). The kinds are bare rows (`UnitKind::blank`). The supplier owns
    /// mode, clip time and life, so no simulation table is read.
    fn install_monsters(&mut self, kinds: &[WorldKind], ring_units: u32) -> Result<MonsterInstall, String> {
        use crate::map_units::UnitKind;
        let legacy = self.scene.args.root.join(".local/extracted");
        // viewer monsters reader: the installed game files under the legacy extraction root
        let read = move |rel: &str| d2r_assets::gamefiles::read_under(&legacy, rel).map_err(|e| format!("{rel}: {e}"));
        let rows: Vec<UnitKind> = kinds.iter().map(|k| UnitKind::blank(&k.monstats, &k.hd_token)).collect();
        // One shared selectable set per kind, per-unit masks from ExternalUnit::parts
        // (off switch D2R_MONSTER_APPEARANCE=0: every unit draws the kind's default body).
        let (mut c, loaded) = crate::map_cows::Cows::load_kinds_selectable(&read, rows, ring_units);
        // monster on demand: unlisted server classes load through the same reader on worker threads.
        c.enable_on_demand(read.clone(), ring_units);
        c.enable_ranked_skeletons(&loaded, read);
        let approved = |m: &str| crate::map_monsters::APPROVED_KINDS.iter().any(|a| a.monstats == m);
        let out = MonsterInstall {
            loaded: loaded.iter().map(|k| k.monstats.clone()).collect(),
            withheld: c.withheld.clone(),
            unapproved: loaded.iter().filter(|k| !approved(&k.monstats)).map(|k| k.monstats.clone()).collect(),
            notes: vec![format!("{}", c.receipt()), c.appearance_report().to_string()],
        };
        // The stage's once-only starters for the installed kinds (fur, texture
        // sets, key-4 meshes) and the late-kind handles now, not at the first stage. D2R_KIND_AHEAD=0: off.
        c.prewarm_kinds(&self.scene.dev.device, &self.scene.standard_pipeline, Some((&self.scene.dev.owner, &self.scene.args.root)));
        if loaded.is_empty() {
            self.scene.cows = None;
            self.cows_waiting = Some(c);
        } else {
            self.scene.cows = Some(c);
            self.cows_waiting = None;
        }
        Ok(out)
    }

    /// A completed frame with no on-screen window missing and drawn terrain supporting its focus.
    fn resident(&self) -> bool {
        self.terrain_frame.resident()
    }

    fn may_present(&self) -> bool {
        self.src.as_ref().is_some_and(|src| self.terrain_frame.may_present(src.first_frame))
    }

    fn view_pending(&self) -> crate::world_frame_host::ViewPending {
        self.view_pending
    }

    /// Applies the supplier's commands at host time (world_frame "Unit feed"); drawn from the next frame on.
    fn feed_units(&mut self, mut commands: Vec<WorldUnitCommand>) -> UnitFeed {
        let origin = self.plan_origin_tiles;
        for command in &mut commands {
            if matches!(command, WorldUnitCommand::Reset) {
                self.scene.join_particles_latch();
                self.warlock_draw.clear_openings(&mut self.scene);
                self.pending_local_leap = None;
                self.local_whirlwind_active = None;
                self.local_held_whirlwind = false;
                if crate::ragdoll::is_enabled() {
                    crate::ragdoll::notify_scene_reset();
                }
            }
            self.warlock_targets.observe(command, warlock::drawn_target);
            if let WorldUnitCommand::Spawn(unit) | WorldUnitCommand::Update(unit) = command {
                unit.ground_xz = act_to_plan_hd(unit.ground_xz, origin);
                unit.destination_xz = unit.destination_xz.map(|xz| act_to_plan_hd(xz, origin));
            }
        }
        let now_s = self.unit_clock.sample(self.fixed_dt, &self.scene.world_time, self.started);
        let feed = self.units.apply(commands, now_s);
        // The original monster hit overlay at each unit whose hit mode started (the companion
        // death_fx selector and programs; drawn by `Scene::frame` -> `death_effects_frame`).
        for h in &feed.hits {
            let y = self.src.as_ref().and_then(|s| s.floor.unit_height(h.ground_xz[0], h.ground_xz[1])).unwrap_or(0.);
            let feet = crate::unit_ray::feet(h.ground_xz, y);
            let queued = crate::map_cows::companions::death_fx::queue_at(h.hit_class, feet, h.facing.unwrap_or(0.), &h.monstats);
            enchant::hit(h.key); // The damaged column of the unit's umods (lightning enchanted)
            if crate::ragdoll::is_enabled() {
                let unit_id = h.key | crate::map_external_units::EXTERNAL_BIT;
                crate::ragdoll::notify_unit_hit(unit_id, feet, h.facing.unwrap_or(0.), None, 1.0);
            }
            // The first 40 per process, for the live cast runs.
            static LOGGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if LOGGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 40 {
                println!("world hit overlay (clientsorc): unit {:#x} hit class {:#04x} at {:?}: {}", h.key, h.hit_class, h.ground_xz, if queued { "queued" } else { "no overlay for this class" });
            }
        }
        feed
    }

    fn unit_stage(&self) -> UnitStage {
        self.unit_stage.clone()
    }

    fn allow_late_end(&mut self, allowed: bool) {
        self.scene.late_end_allowed = allowed;
    }
    fn end_open(&self) -> bool {
        self.scene.end_open()
    }
    fn hand_over(&mut self, ui: wgpu::CommandEncoder, after: Box<dyn FnOnce(&wgpu::Queue) + Send>) -> Result<(), String> {
        self.scene.hand_over(Some(ui), Some(after))
    }
    fn settle_end(&mut self) -> Result<(), String> {
        self.scene.settle().map(|_| ())
    }
    fn late_after_ms(&self) -> f32 {
        self.scene.late_present_ms
    }

    /// [`super::resize`] driven like the viewer's WM1 window controller
    /// (`map-viewer/window_resize.rs`): one request per wanted extent, a refused generation is not retried, a
    /// prepared candidate waits for a quiet queue, and the surface is restored when its reconfiguration fails.
    fn resize_output(
        &mut self,
        want: Option<[u32; 2]>,
        configure: &mut dyn FnMut(&wgpu::Device, [u32; 2]) -> Result<(), String>,
    ) -> crate::world_frame::ResizeOutput {
        use super::resize::ResizePoll;
        use crate::world_frame::ResizeOutput as Out;
        let current = super::extent::ext();
        let current_scale = self.scene.resolution_scale;
        let desired_scale = super::extent::resolution_scale_pct();
        let target_output = want.filter(|w| !w.contains(&0)).unwrap_or(current);
        let scale_changed = self.scene.sr.is_none() && desired_scale != current_scale;
        let want_pair = (target_output != current || scale_changed).then_some((target_output, desired_scale));
        if want_pair.is_some()
            && let Err(e) = self.scene.settle()
        {
            return Out::Rejected(e);
        }
        let r = &mut self.resize;
        if want_pair != r.want {
            r.want = want_pair;
            r.generation += 1;
            r.candidate = None;
        }
        let Some((output, resolution_scale)) = want_pair else {
            r.state.request(None);
            let _ = self.scene.poll_resize(&mut r.state); // drop a finished stale worker
            return Out::Idle;
        };
        if r.rejected == Some(r.generation) {
            return Out::Idle;
        }
        let request = self.scene.resize_request(r.generation, output, resolution_scale);
        r.state.request_with_candidate(request, &mut r.candidate, |state, candidate| {
            candidate.generation == request.generation && self.scene.ready_resize(state, candidate)
        });
        if r.candidate.is_none() {
            match self.scene.poll_resize(&mut r.state) {
                ResizePoll::Idle | ResizePoll::Pending { .. } => return Out::Pending,
                ResizePoll::Rejected { generation, reason } => {
                    eprintln!("world live resize: generation {generation} to {output:?} (scale {resolution_scale}%) refused: {reason}");
                    r.rejected = Some(r.generation);
                    r.state.request(None);
                    return Out::Rejected(reason);
                }
                ResizePoll::Ready(ready) => r.candidate = Some(ready),
            }
        }
        let mut candidate = r.candidate.take().expect("prepared live resize candidate");
        let output_changed = output != current;
        let accepted = self.scene.with_resize_candidate(&r.state, &mut candidate, |device| {
            if output_changed {
                configure(device, output).map_err(Into::into)
            } else {
                Ok(())
            }
        });
        match accepted {
            Ok(None) => {
                r.candidate = Some(candidate);
                Out::Pending
            }
            Err(error) => {
                let reason = error.to_string();
                eprintln!("world live resize: generation {} to {output:?} (scale {resolution_scale}%) not applied: {reason}", r.generation);
                r.rejected = Some(r.generation);
                r.state.request(None);
                Out::Rejected(reason)
            }
            Ok(Some(())) => {
                let render = candidate.render;
                let committed = self.scene.commit_resize(&mut r.state, candidate);
                r.want = None;
                eprintln!("world live resize: generation {} committed at frame {}: output {committed:?}, scene render {render:?} ({resolution_scale}%)", r.generation, self.frame);
                Out::Committed(committed)
            }
        }
    }

    /// One frame of the viewer's window loop (main.rs `interactive`) on foot without input. The rig's focus is the
    /// server focus; the height comes from the floor. Then the anchor, the demand classes, the ramp, the frame camera
    /// and `Scene::frame` run with the legacy NR mode. `present` receives the display output.
    fn frame(&mut self, present: &mut Present<'_>) -> Result<WorldFrame, String> {
        self.frame_with_unit_overlays(present, None)
    }

    fn frame_with_unit_overlays(&mut self, present: &mut Present<'_>, update: Option<&mut crate::world_frame::unit_overlay::OverlayUpdate<'_>>) -> Result<WorldFrame, String> {
        self.frame_with_warcry_recipients(present, update, None, None)
    }

    fn hide_warcry_recipients(&mut self) {
        self.scene.join_particles_latch();
        self.other_casts.strikes.clear();
        self.warlock_targets.reset();
        self.warlock_draw.clear_openings(&mut self.scene);
        self.warcry_recipients.hide();
    }

    fn reset_warcry_recipients(&mut self) {
        self.scene.join_particles_latch();
        self.other_casts.reset_tracked_roots();
        self.other_casts.strikes.clear();
        self.warlock_targets.reset();
        self.warlock_draw.clear_openings(&mut self.scene);
        self.warcry_recipients.reset();
    }

    fn frame_with_warcry_recipients(
        &mut self,
        present: &mut Present<'_>,
        update: Option<&mut crate::world_frame::unit_overlay::OverlayUpdate<'_>>,
        warcry: Option<crate::world_frame::warcry_recipients::Frame<'_>>,
        mut travel: Option<&mut Option<crate::world_frame::LocalWarCryTravel>>,
    ) -> Result<WorldFrame, String> {
        self.body_frame = None;
        self.other_casts.strikes.begin_frame();
        if let Some(travel) = travel.as_deref_mut() {
            *travel = None;
        }
        // sorc-skills2 (CL1.skill-38): build the plan collision grid on the first frame, not on the first pointer pick or
        // walk route: until then `set_collision` had no grid, so the casts of a fresh level (Charged Bolt, Teleport,
        // revealed missiles) ran without walls. Once built this is a OnceLock read.
        let _ = self.walk_grid();
        let t_begin = Instant::now(); // Phases
        self.body_inventory = None;
        let was_resident = self.terrain_frame.resident();
        self.hidden_door_bounds.clear();
        self.object_roots.clear();
        self.stash_root = None;
        self.terrain_frame = TerrainFrame::default();
        self.view_pending = Default::default();
        let Self { scene, src, rig, frame, started, last, fixed_dt, local_hero, focus, units, ambient_critters, unit_stage, overlay_effects, warcry_recipients, meditation, auras, aura_turns, local_war_cry_owner, pending_local_leap, local_whirlwind_active, local_held_whirlwind, cows_waiting, objects_source, object_bounds, ground_bounds, loot_pillars, player, motion, others, equip, local_ground, other_casts, revealed_missiles, walk_collision, walk_grid_evidence, plan_origin_tiles, view_projection, .. } = self;
        let src = src.as_mut().ok_or("world: closed")?;
        let joined = scene.join_particles();
        let latched = scene.take_pending_particle_error().map_or(Ok(()), Err);
        super::scene_workers::outcomes([latched, joined])?;
        if let Some(waypoint) = &mut self.harrogath_waypoint {
            waypoint.revalidate(src, scene);
        }
        *frame += 1;
        let now = Instant::now();
        let raw_dt = now.duration_since(*last).as_secs_f32();
        let covered = !was_resident || crate::map_particles::castspawn::waiting_now();
        let dt = (*fixed_dt).unwrap_or_else(|| crate::map_particles::castspawn::clamp_frame_dt(raw_dt, covered)); // clientmove HOOK + loadperf clock clamp
        *last = now;
        // The scene world clock (particles, camp torches, waypoint and bonfire
        // flames, fog) advances by the frame time as in the viewer (map-viewer `step_world_time` per frame);
        // without it every camp simulation stayed at tick 1. D2R_CLIENT_WORLD_CLOCK=0 off.
        static WORLD_CLOCK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *WORLD_CLOCK.get_or_init(|| std::env::var("D2R_CLIENT_WORLD_CLOCK").map_or(true, |v| v != "0")) {
            scene.step_world_time(f64::from(dt));
        }
        // The camera centres on the hero's drawn foot (the unit ray's floor point); the planar floor
        // keeps serving the eye probe. No unit-ray floor under the focus: the previous planar focus.
        // When a side panel shifts `focus` horizontally off the hero,
        // sample terrain height at the hero's own unshifted `ground_hd` rather than the shifted `focus` so walking
        // with Inventory/Character/etc. open never jumps vertically/horizontally across roofs, stairs, or void.
        // `D2R_PANEL_CAMERA_HEIGHT_FIX=0` restores sampling at `*focus`.
        let height_fix = panel_camera_height_fix_on();
        let height_at = panel_camera_height_target(local_hero.map(|h| h.ground_hd), *focus, height_fix);
        let ray_focus = crate::unit_ray::on()
            .then(|| src.floor.unit_height(height_at[0], height_at[1]))
            .flatten()
            .map(|y| crate::unit_ray::feet(*focus, y));
        let mut resolved_focus = ray_focus.is_some();
        if let Mode::Gameplay(f) = &mut rig.mode {
            match ray_focus {
                Some(p) => *f = p,
                None => {
                    f[0] = focus[0];
                    f[2] = focus[1];
                    if height_fix {
                        if let Some(y) = src.floor.sample(height_at[0], height_at[1]) {
                            f[1] = y;
                            resolved_focus = true;
                        }
                    }
                }
            }
        }
        let mut lap_at = t_begin;
        let mut lap = |part: &'static str| {
            d2r_assets::hitch::record(part, lap_at.elapsed().as_secs_f64() * 1e3);
            lap_at = Instant::now();
        };
        lap("world focus");
        let floor = |x: f32, z: f32| src.floor.sample(x, z);
        let floorless_ground = active_floorless_ground(self.floorless_ground, &src.floor);
        // The units' floor: where the unit ray of a logical point meets it (planar when off).
        let unit_floor = |x: f32, z: f32| resolve_unit_floor(&src.floor, x, z, floorless_ground);
        revealed_missiles.frame(walk_collision, &unit_floor, walk_grid_evidence, now, &mut scene.p_streamer.casts);
        // No double Sorceress (the Avatars avatar draws her once it is resident).
        scene.set_hero_motion(*motion);
        // The Avatars hero's accepted ground leg (before `local_ground.sample` retires it).
        scene.set_hero_ground(avatar_ground_leg_on().then(|| local_ground.avatar_leg(*local_hero)).flatten());
        player.motion = *motion;
        let local_hero_sample = equip.frame(scene, *local_hero, cast::hero_sample(*local_hero, scene.player_actor.is_some()));
        lap("hero equipment");
        // The loading screen waits while the hero's avatar is not placed and dressed.
        crate::map_particles::castspawn::avatar(player.loading() || equip.settling(scene, *local_hero));
        // A shape-shifted player whose form kind is Ready leaves the human draw (other player list, the
        // local hero's sample); its form unit is written after the server units' stage below. D2R_CLIENT_SHAPESHIFT=0 off.
        let (fitted, appended) = equip.others(others, *local_hero, *motion);
        let appended = appended.filter(|_| local_hero_sample.is_none() && scene.player_actor.is_none());
        let (fitted_players, local_hero_sample) = {
            let (cows, drawn) = (scene.cows.as_ref(), scene.others.as_ref());
            crate::shapeshift::split(&fitted, local_hero_sample, *local_hero, *motion, &scene.args.root,
                &|m| cows.is_some_and(|c| c.kind_state(m) == crate::map_cows::KindState::Ready),
                &|id| drawn.and_then(|o| o.actor(id)).and_then(|a| crate::shapeshift::facing_of_yaw(a.set().root_rotation, a.yaw())))
        };
        let glow_local = local_hero_sample.map(|h| h.player); // The local hero drawn through set_player
        // Frame.local is the window's current, independently cross-checked HUD assignment.
        // The class-specific cast owner and a locomotion receipt have different lifetimes.
        let observe = (self.observe_local_body && self.harrogath_platform.is_some()).then(|| {
            let hero = (*local_hero)?;
            let owner = warcry.as_ref()?.local.filter(|&(id, _)| id == hero.player)?;
            let scope = scene.body_scope(*frame)?;
            crate::shapeshift::witnessed_human(hero.player).then_some((hero, owner, scope))
        }).flatten();
        let selection = observe.and_then(|(hero, owner, scope)| {
            scene.observe_next_local_body(*frame, owner);
            super::others::fitted_body::Selection::select(scope.with_owner(owner),
                warcry.as_ref()?.local, Some(hero), appended, &fitted_players)
        });
        scene.sample_connected_hero(local_hero_sample, self.fallback_owner, unit_floor, dt);
        // The fit is the unique local append that survived the form split. It also has to
        // use the requested wardrobe and pass the normal floor and actor sample below.
        if let Some(actors) = scene.others.as_mut() {
            actors.next_spin_owner = self.whirlwind_owner.filter(|scope|
                Some(scope.player) == appended && fitted_players.last().is_some_and(|p|
                    p.id == scope.player && p.generation == 0 && p.corpse_of.is_none()
                        && matches!(p.pose, crate::world_frame::OtherPlayerPose::Loco(_))));
        }
        local_ground.sample(scene, &fitted_players, appended, &unit_floor, dt, selection);
        if let Some(input) = warcry.as_ref()
            && input.peers_current
            && let Some((id, _)) = input.local
            && local_hero.is_some_and(|hero| hero.player == id)
            && let Some(peers) = scene.others.as_mut()
        {
            peers.begin_peer_overheads(*frame, id, super::extent::ext());
        }
        let warlock_local = appended.filter(|&id| {
            warcry.as_ref().is_some_and(|input| input.warlock.is_some() && input.local.is_some_and(|(player, _)| player == id))
                && local_hero.is_some_and(|hero| hero.class == 7 && hero.player == id)
        });
        lap("players");
        other_casts.frame_with_warlock(scene, others, &unit_floor, dt, warlock_local);
        if let Some([x, z]) = local_hero.map(|h| h.ground_hd) {
            other_casts.beam_frame(scene, crate::unit_ray::feet([x, z], unit_floor(x, z).unwrap_or(0.0)), dt);
        }
        lap("player casts and world effects");
        let prior_targets = self.warlock_targets.before_stage(
            warcry.as_ref().and_then(|input| input.warlock), now, warlock::drawn_target,
        );
        #[cfg(feature = "map-viewer")]
        {
            let owners = crate::host_jobs::world_objects().map(|world| world.inputs.chronicle_footsteps());
            let mask = |player_id: u32| u8::from(owners.as_ref().is_some_and(|ids| ids.contains(&player_id)));
            // The resident Sorceress skips hero_sample. Use the same confirmed ID and snapshot as the peers.
            scene.avatar_footsteps = local_hero.as_ref().filter(|h| h.class == cast::SORCERESS)
                .map_or(0, |h| mask(h.player));
            crate::footprint::units_with_chronicle(
                &mut scene.p_streamer, &scene.args.root, scene.others.as_ref(), dt, mask,
            );
        }
        // Connected-client hero footsteps for all worn / non-Sorceress classes drawn through `others`.
        if scene.player_actor.is_none()
            && let Some(h) = *local_hero
            && let Some(actor) = scene.others.as_ref().and_then(|o| o.actor(h.player))
        {
            super::scene_hooks::hostless_steps(actor, actor.run_layer());
        }
        // The other players' animation sounds (their clips' weapon events) where their actors are drawn.
        if let Some(others) = scene.others.as_ref() {
            let local = (*local_hero).map(|h| h.player);
            for (id, actor) in others.actors().filter(|(id, _)| Some(*id) != local) {
                super::scene_hooks::hostless_peer_steps(id, actor, actor.run_layer());
            }
        }
        rig.step_with_play_focus(&FlyInput::default(), dt, &floor, resolved_focus);
        let anchor = rig.focus();
        src.anchor = Some([anchor[0], anchor[2]]);
        src.anchor_focus = None; // no free fly
        let classes = rig.classes(src, rig::horizon(src, Some(&*scene), MARGIN_S));
        rig::ramp(src, scene, rig, &classes, *frame);
        lap("camera and tile classes");
        let unit_now_s;
        {
            // monster unit feed: this frame's drawable server units into the external store the monster renderer
            // stages inside `Scene::frame` (same host clock as `feed_units`; ground from the resident terrain).
            // On demand: request the tracked units' unloaded kinds and adopt finished ones (never blocks).
            use crate::map_cows::KindState;
            use crate::world_frame::KindReady;
            let mut states = std::collections::BTreeMap::new();
            if let Some(c) = scene.cows.as_mut().or(cows_waiting.as_mut()) {
                c.poll_on_demand();
                for (monstats, entity_path) in units.kinds() {
                    let ready = match c.request_resolved_kind(monstats, entity_path) {
                        KindState::Ready => KindReady::Ready,
                        KindState::Loading => KindReady::Loading,
                        KindState::Withheld(_) => KindReady::Withheld,
                    };
                    states.entry(monstats).or_insert_with(std::collections::BTreeMap::new).insert(entity_path, ready);
                }
            }
            lap("monster kinds");
            // Kinds and idle item models nothing near the hero needs leave through the dropper.
            if crate::map_cows::release::on() {
                let memory = scene.kind_memory();
                let tile = generated::tile_of(*focus);
                if let Some(c) = scene.cows.as_mut().or(cows_waiting.as_mut())
                    && let Some(released) = c.release_unused(tile, memory, Some(&scene.ahead_views))
                {
                    scene.dropper.drop_after_frame(*frame, released);
                }
                let pressed = scene.cows.as_ref().is_some_and(|c| c.memory_pressed());
                if let Some(g) = scene.ground_item_actors.as_mut()
                    && let Some(released) = g.release_idle(pressed, &scene.ahead_views)
                {
                    scene.dropper.drop_after_frame(*frame, released);
                }
            }
            if scene.cows.is_none() && cows_waiting.as_ref().is_some_and(|c| !c.kind_names().is_empty()) {
                scene.cows = cows_waiting.take();
            }
            if scene.cows.is_none() {
                // The renderer waits for its first kind outside the scene: nothing of it is drawn this frame.
                for r in states.values_mut().flat_map(|assets| assets.values_mut()).filter(|r| **r == KindReady::Ready) {
                    *r = KindReady::Loading;
                }
            }
            lap("release unused kinds");
            unit_now_s = self.unit_clock.sample(*fixed_dt, &scene.world_time, *started);
            let floor = &src.floor;
            let kind = |monstats: &str, entity_path: &str| {
                states.get(monstats).and_then(|assets| assets.get(entity_path)).copied().unwrap_or(KindReady::Withheld)
            };
            *unit_stage = crate::map_external_units::with_external_units(|store| {
                let stage = units.stage(unit_now_s, &kind, &|x, z| resolve_unit_floor(floor, x, z, floorless_ground), store);
                crate::classfx::assassin::sync_blade_sentinels(store);
                stage
            });
            self.warlock_draw.deliver(scene, warcry.as_ref(), warlock_local, &fitted_players, &prior_targets, now);
            // Server-fed vines draw their pods (missile programs) from their server
            // mode; tables from the server object storage (D2R_VINE_POD=0 off). Notes to clientwire /
            // clientmove / others: read-only on the tracked units.
            #[cfg(feature = "map-viewer")]
            if let Some(source) = objects_source.as_mut() {
                use d2r_assets::source::AssetSource;
                let mut read = |rel: &str| source.read(rel).map(|b| b.bytes().to_vec()).map_err(|e| e.to_string());
                let list = units.units(&|x, z| resolve_unit_floor(floor, x, z, floorless_ground));
                crate::map_cows::companions::vines::client_frame(&mut read, list, dt);
            }
            lap("unit feed");
            // The form kinds on demand, then the shaped players' form units (after the stage, which
            // removes every key it did not write); footprints (units) and clip effects (monfx) read them from the store.
            if let Some(c) = scene.cows.as_mut().or(cows_waiting.as_mut()) {
                for (m, d) in crate::shapeshift::wanted_kinds() {
                    let _ = c.request_kind(&m, &d);
                }
                // druid-skills3 (CL1.skill-223/228): the forms of the present classes, preloaded before any form state.
                for (m, d) in crate::shapeshift::prefetch_kinds() {
                    let _ = c.preload_kind(&m, &crate::map_cows::entity_path(&d));
                }
            }
            let cows = scene.cows.as_ref();
            crate::map_external_units::with_external_units(|store| crate::shapeshift::stage(store, &|m, clip| cows.and_then(|c| c.clip_seconds(m, clip)), &|x, z| resolve_unit_floor(floor, x, z, floorless_ground), dt));
            // Feed the local hero's live form ("human"/"wolf"/"bear") to druid::Morph (into vs undo overlay)
            // and feed live connected Druid summons/spirits in ExternalUnits to summon_body (glowcards & spawn/body VFX).
            if let Some(h) = *local_hero {
                crate::map_particles::castapi::druid::set_form(crate::shapeshift::form_name(h.player));
            }
            {
                use crate::classfx::summon_body::{publish, Summon};
                use crate::map_units::UnitMode;
                let summons: Vec<Summon> = crate::map_external_units::with_external_units(|store| {
                    store.iter().filter_map(|(key, u)| {
                        if matches!(u.mode, UnitMode::Death | UnitMode::Dead) {
                            return None;
                        }
                        let skill = match u.monstats.as_str() {
                            "druidhawk" => 221,
                            "oaksage" => 226,
                            "spiritwolf" => 227,
                            "heartofwolverine" => 236,
                            "fenris" => 237,
                            "spiritofbarbs" => 246,
                            "druidbear" => 247,
                            _ => return None,
                        };
                        if !d2r_assets::skill_identity::retail(skill) {
                            return None;
                        }
                        let unit = key | crate::map_external_units::EXTERNAL_BIT;
                        Some(Summon { skill, unit, monstats: u.monstats.clone(), pos: u.pos, facing: u.facing.unwrap_or(0.0) })
                    }).collect()
                });
                publish(summons);
            }
            // Client-side ambient critters from `levels.txt` `cmon1..4`/`cpct1..4`
            // (non-hoverable, non-targetable; `D2R_AMBIENT_CRITTERS=0` off).
            let grid_ref = walk_collision.get().and_then(Option::as_deref);
            let critter_walkable = |x: f32, z: f32| match grid_ref {
                Some(g) => g.player_walkable_cell((x * 0.5).floor() as i64, (z * 0.5).floor() as i64),
                None => true,
            };
            let cows_mut = scene.cows.as_mut().or(cows_waiting.as_mut());
            crate::map_external_units::with_external_units(|store| {
                ambient_critters.frame(*focus, dt, &|x, z| resolve_unit_floor(floor, x, z, floorless_ground), &critter_walkable, cows_mut, store);
            });
            let players = crate::shapeshift::player_states();
            if crate::ragdoll::is_enabled() {
                const STATE_HURRICANE: u16 = 144;
                const STATE_WHIRLWIND: u16 = 174;
                const SKILL_WHIRLWIND: u32 = 151;
                const SKILL_HURRICANE: u32 = 250;
                let hero_pos = if let Some(h) = *local_hero {
                    let hy = floor.unit_height(h.ground_hd[0], h.ground_hd[1]).unwrap_or(anchor[1]);
                    crate::unit_ray::feet(h.ground_hd, hy)
                } else {
                    anchor
                };
                let hurricane_retail = d2r_assets::skill_identity::retail(SKILL_HURRICANE);
                let whirlwind_retail = d2r_assets::skill_identity::retail(SKILL_WHIRLWIND);
                let druid_hurricane_owners: Vec<u32> = if hurricane_retail {
                    crate::map_particles::castapi::druid_state::owners()
                        .into_iter()
                        .filter_map(|(id, skill, _)| (skill == SKILL_HURRICANE).then_some(id))
                        .collect()
                } else {
                    Vec::new()
                };
                let mut sustained_vortices: Vec<(u32, u32, [f32; 3])> = Vec::new();
                if let Some(h) = *local_hero {
                    let states = players.get(&h.player);
                    let has_hurricane = hurricane_retail
                        && (states.is_some_and(|s| s.contains(&STATE_HURRICANE))
                            || druid_hurricane_owners.contains(&h.player));
                    if has_hurricane {
                        sustained_vortices.push((h.player, SKILL_HURRICANE, hero_pos));
                    }
                    let has_whirlwind = whirlwind_retail
                        && (states.is_some_and(|s| s.contains(&STATE_WHIRLWIND))
                            || *local_whirlwind_active == Some(h.player)
                            || *local_held_whirlwind);
                    if has_whirlwind {
                        sustained_vortices.push((h.player, SKILL_WHIRLWIND, hero_pos));
                    }
                }
                let local_caster_id = local_hero.map_or(0, |h| h.player);
                let live_missile_vortices =
                    crate::map_particles::cast::active_vortex_missiles_with_caster(
                        &scene.p_streamer,
                        local_caster_id,
                    );
                let [neg_ox, neg_oz] = act_to_plan_hd([0.0, 0.0], *plan_origin_tiles);
                let plan_origin_hd = [-neg_ox, -neg_oz];
                let mut casters: Vec<(u32, [f32; 3])> = Vec::with_capacity(others.len() + 1);
                let mut peer_casts: Vec<(u32, u32, u32, [f32; 3], [f32; 3])> = Vec::new();
                if let Some(h) = *local_hero {
                    casters.push((h.player, hero_pos));
                }
                for p in others.iter() {
                    let py = floor.unit_height(p.ground_hd[0], p.ground_hd[1]).unwrap_or(hero_pos[1]);
                    let ppos = crate::unit_ray::feet(p.ground_hd, py);
                    casters.push((p.id, ppos));
                    let alive_peer = p.corpse_of.is_none()
                        && !matches!(
                            p.pose,
                            crate::world_frame::OtherPlayerPose::Dead
                                | crate::world_frame::OtherPlayerPose::Death
                        );
                    if alive_peer && local_hero.is_none_or(|h| h.player != p.id) {
                        let states = players.get(&p.id);
                        if hurricane_retail
                            && (states.is_some_and(|s| s.contains(&STATE_HURRICANE))
                                || druid_hurricane_owners.contains(&p.id))
                        {
                            sustained_vortices.push((p.id, SKILL_HURRICANE, ppos));
                        }
                        if whirlwind_retail && states.is_some_and(|s| s.contains(&STATE_WHIRLWIND)) {
                            sustained_vortices.push((p.id, SKILL_WHIRLWIND, ppos));
                        }
                    }
                    if let crate::world_frame::OtherPlayerPose::Cast { skill, serial, target_hd, .. } = p.pose {
                        // Tornado (245) & Twister (240) vortices track live `CastFx` missile trajectories via `live_missile_vortices`.
                        if !(d2r_assets::skill_identity::retail(skill) && matches!(skill, 240 | 245)) {
                            let tgt_xz = target_hd.unwrap_or(p.ground_hd);
                            let ty = floor.unit_height(tgt_xz[0], tgt_xz[1]).unwrap_or(py);
                            let tpos = crate::unit_ray::feet(tgt_xz, ty);
                            peer_casts.push((p.id, serial, skill, ppos, tpos));
                        }
                    }
                }
                let handled_by_mod = crate::ragdoll::notify_frame_tick(
                    dt,
                    Some(hero_pos),
                    Some(plan_origin_hd),
                    &casters,
                    &sustained_vortices,
                    &live_missile_vortices,
                    &peer_casts,
                );
                let settled_corpses = crate::ragdoll::with_global_world_mut(|pw| {
                    if !handled_by_mod {
                        pw.set_plan_origin_hd(plan_origin_hd);
                        pw.update_hero_motion(hero_pos, dt);
                        for &(cid, cpos) in &casters {
                            pw.update_caster_position_with_dt(cid, cpos, dt);
                        }
                        for &(pid, serial, skill, ppos, tpos) in &peer_casts {
                            pw.emit_peer_skill_cast(pid, serial, skill, ppos, tpos);
                        }
                        pw.sync_active_sustained_vortices(&sustained_vortices);
                        pw.sync_active_missile_vortices_with_caster(&live_missile_vortices, dt);
                    }
                    let terrain = crate::ragdoll::ClosureTerrain {
                        height_fn: |x, z| floor.unit_height(x, z).unwrap_or(hero_pos[1]),
                        walkable_fn: |x, z| critter_walkable(x, z),
                    };
                    pw.step(dt, &terrain);
                    pw.drain_settled_corpses()
                });
                if !settled_corpses.is_empty() {
                    crate::ragdoll::notify_corpses_settled(&settled_corpses);
                }
            }
            // The item-granted state overlays (full-set glow, Trang-Oul cast) on the drawn players: the
            // shaped form units just written, the others actors, the set_player hero. D2R_CLIENT_ITEMSTATE=0 off.
            let local_actor = glow_local.and_then(|id| scene.player_actor.as_ref().map(|a| (id, a.active_actor())));
            let owners = crate::itemstate::owners(scene.others.as_ref(), local_actor, players.keys().copied());
            crate::itemstate::frame(&mut scene.p_streamer, &scene.args.root, &players, &owners, dt);
            aura_turns.frame(&scene.p_streamer.casts, dt); // move / aura-turn 1212: the classic aura turn of every unit before the aura draws
            meditation.frame(&mut scene.p_streamer, &scene.args.root, &owners);
            auras.frame(&mut scene.p_streamer, &scene.args.root, &owners);
            crate::map_particles::castapi::boss_deaths::frame_with_floor(
                &mut scene.p_streamer,
                &scene.args.root,
                &|x, z| resolve_unit_floor(floor, x, z, floorless_ground),
                &critter_walkable,
            );
        }
        // With a fixed frame time (`set_fixed_dt`) the frame clock (grass CB10[2].w,
        // foliage and Clutter wind time) follows the scene world clock, so a batch that saves every frame sees the
        // same clock step per frame. The live client keeps the wall clock.
        let frame_s = if fixed_dt.is_some() { scene.world_time.seconds as f32 } else { started.elapsed().as_secs_f32() };
        let f = rig.frame(frame_s);
        let fp = rig.footprint();
        // Server objects. A failed frame leaves no boxes. The supplied objects bind against the
        // regular camp presets (bound: drawn and boxed by the camp models; unbound: this set), then take the floor
        // height and this frame's camera before the scene stages them.
        object_bounds.clear();
        if let Some(camp) = &mut scene.camp_models {
            camp.hidden_doors.clear();
        }
        if let (Some(o), Some(s)) = (scene.objects.as_mut(), objects_source.as_mut()) {
            let presets = scene.camp_models.as_ref().map(|c| c.presets.as_slice());
            o.set_may_wait(!covered);
            for (key, why) in o.rebind(presets, s) {
                println!("world server object {key:#x} WITHHELD ({why})");
            }
            if floorless_ground {
                o.resolve_ground(&|x, z| resolve_unit_floor(&src.floor, x, z, true));
            } else {
                o.resolve_ground_floor(&src.floor);
            }
            shrine_feet_trace(o, &src.floor, was_resident);
            crate::world_frame::actors::WorldActors::begin(o, &f.view, &f.projection);
        }
        // Server ground items. A failed frame leaves no boxes. New kinds resolve and
        // load (one per frame), then the floor height, the host clock and this frame's camera before the scene stages
        // them.
        ground_bounds.clear();
        if let (Some(g), Some(s)) = (scene.ground_item_actors.as_mut(), objects_source.as_mut()) {
            for (key, why) in g.realize(s) {
                println!("world ground item {key:#x} WITHHELD ({why})");
            }
            // Pass post-realize Instant::now() so multi-item chest bursts never lose
            // their opening launch frames to synchronous first-load skinning time.
            let now = Instant::now();
            #[cfg(test)]
            let now = critter_frames::drop_movie_now().unwrap_or(now);
            g.resolve_ground(&|x, z| resolve_unit_floor(&src.floor, x, z, floorless_ground), now);
            crate::world_frame::actors::WorldActors::begin(g, &f.view, &f.projection);
        }
        {
            // Effect instances of the supplied server objects that no camp preset draws.
            let bound: std::collections::BTreeSet<u64> = scene.objects.as_ref().map(|o| o.binding().bound.iter().map(|b| b.0).collect()).unwrap_or_default();
            // the bound presets show their server object's mode (door clips on the camp models).
            crate::object_pick::actors::door_anim::set_bound(scene.objects.as_ref().map_or(&[][..], |o| o.binding().bound.as_slice()));
            let now_s = scene.world_time.seconds;
            // Camp object effects and models stand on their unit floor and re-lift when late
            // collision floors (such as the Harrogath waypoint platform) are admitted.
            if let Some(g) = scene.generated.as_mut() {
                if let Some(l) = g.camp_fx.floor_map(&mut scene.p_streamer, &src.floor) {
                    println!("{l}");
                }
            }
            if let Some(cm) = scene.camp_models.as_mut() {
                if let Some(l) = cm.floor_map(&src.floor) {
                    println!("{l}");
                }
            }
            super::object_fx::set_hero_ground(local_hero.map(|h| h.ground_hd).unwrap_or([focus[0], focus[1]]));
            for l in super::object_fx::frame(&mut scene.p_streamer, &|k| bound.contains(&k), &|x, z| resolve_unit_floor(&src.floor, x, z, floorless_ground), now_s) {
                println!("{l}");
            }
            loot_pillars.frame(&mut scene.p_streamer, scene.ground_item_actors.as_ref());
            // The overlay.txt `itemgleam` loop on every placed ground item.
            let gleam_at = scene.ground_item_actors.as_ref().map(|g| g.placed_points()).unwrap_or_default();
            for l in super::item_gleam::frame(&mut scene.p_streamer, &gleam_at, now_s, view_projection) {
                println!("{l}");
            }
            // house-roof-hide, check aid: each fading house box once, centre as an act subtile.
            for bx in scene.env.index.visual_boxes.iter().filter(|bx| bx.target_id.is_some()) {
                let c = [(bx.min[0] + bx.max[0]) * 0.5, (bx.min[2] + bx.max[2]) * 0.5];
                let line = format!("roof box {} {} centre act subtile {:?}", bx.target_id.as_deref().unwrap_or_default(), bx.entity, super::walk_target::ground_subtile(c, *plan_origin_tiles));
                if ROOF_BOXES.lock().is_ok_and(|mut s| s.insert(line.clone())) {
                    println!("{line}");
                }
            }
        }
        // glass2, check aid: each map environment glass placement once, as an act subtile.
        if let Some(env) = scene.glass.env.as_ref() {
            for (model, c) in env.centres() {
                let line = format!("glass env place {model} act subtile {:?}", super::walk_target::ground_subtile(c, *plan_origin_tiles));
                if ROOF_BOXES.lock().is_ok_and(|mut s| s.insert(line.clone())) {
                    println!("{line}");
                }
            }
        }
        player.frame(scene, *local_hero, rig.focus(), dt, &|x, z| resolve_unit_floor(&src.floor, x, z, floorless_ground)); // Avatar at the server position (LocalHero), sent casts
        for (owner, row) in other_casts.take_cast_overlays() {
            overlay_effects.cast(owner, row);
        }
        for (at, row) in other_casts.take_target_overlays() {
            overlay_effects.cast_at(at, row);
        }
        overlay_effects.frame(scene, *local_hero, glow_local, others, units, unit_now_s, &|x, z| resolve_unit_floor(&src.floor, x, z, floorless_ground), update);
        let pending_warcries = if let Some(input) = &warcry {
            let local = input.local.filter(|&(id, _)| local_hero.is_some_and(|hero| {
                hero.player == id && resolve_unit_floor(&src.floor, hero.ground_hd[0], hero.ground_hd[1], floorless_ground).is_some()
            }));
            let actors = warcry_recipient_draw::FrameActors {
                local,
                sampled_local: glow_local,
                players: if input.peers_current { others.as_slice() } else { &[] },
            };
            Some(warcry_recipients.frame(scene, input.active, actors, *frame))
        } else {
            warcry_recipients.hide();
            None
        };
        let local_war_cry_release = local_war_cry_owner
            .filter(|owner| local_hero.is_some_and(|hero| hero.player == owner.player))
            .and_then(|owner| Some((owner, scene.others.as_mut()?.release_local_war_cry(owner)?)));
        if let (Some((owner, _)), Some((leap_player, leap_skill))) =
            (local_war_cry_release.as_ref(), *pending_local_leap)
            && owner.player == leap_player
        {
            *pending_local_leap = None;
            if crate::ragdoll::is_enabled() {
                let landing_pos = scene
                    .others
                    .as_ref()
                    .and_then(|o| o.actor(leap_player))
                    .map(|a| a.at())
                    .unwrap_or_else(|| {
                        local_hero.map_or(anchor, |h| {
                            let hy = src.floor.unit_height(h.ground_hd[0], h.ground_hd[1]).unwrap_or(anchor[1]);
                            crate::unit_ray::feet(h.ground_hd, hy)
                        })
                    });
                crate::ragdoll::notify_leap_landing(leap_skill, landing_pos, Some(leap_player));
            }
        }
        let mut presented = false;
        let mut platform_camera = None;
        let draw_test = |b: &[f32; 4]| v::hit(b, &fp) && v::window_in_frustum(b, &f.view, &f.projection);
        let forecast = observe.and_then(|_| {
            let eye = scene::eye_of(&f.view);
            self.harrogath_platform.as_ref()?.forecast(src, scene, *frame, [eye[0], eye[2]], &draw_test)
        });
        let scene_focus = rig.focus();
        let streaming_anchor = src.anchor;
        let mut hand = |d: &wgpu::Device, q: &wgpu::Queue, e: &mut wgpu::CommandEncoder, t: &wgpu::Texture, inputs: gameplay_nr::SceneInputs<'_>| {
            if forecast.is_some() {
                platform_camera = Some((inputs.ordinal, scene::body_submission::Camera {
                    host_view: f.view, host_projection: f.projection,
                    view: inputs.camera.view, projection: inputs.camera.projection,
                    extent: [inputs.camera.width, inputs.camera.height], scene_focus, streaming_anchor,
                }));
            }
            presented = true;
            present(d, q, e, t);
        };
        lap("forms, critters and objects");
        let t_scene = Instant::now(); // Phases
        let body_ticket = scene.cows.as_mut().and_then(|cows| cows.begin_external_body_frame(*frame));
        let mut inventory = presented_bodies::enabled().then(|| {
            presented_bodies::FrameInventory::new(*frame, v::mul(&f.view, &f.projection), super::extent::ext())
        });
        if let Some(cows) = scene.cows.as_mut() {
            cows.body_inventory = inventory.take();
        }
        let result = scene.frame(src, &classes, &f, scene_focus, &draw_test, *frame, false, gameplay_nr::Mode::Legacy, &mut hand);
        // The current actor stage and the presentation result are both known now.
        other_casts.strikes.finish(
            scene.others.as_ref(), warcry.as_ref(), warlock_local, &fitted_players,
            result.is_ok() && presented,
        );
        if let Some(pending) = pending_warcries {
            warcry_recipients.finish_frame(pending);
        }
        if let Some(cows) = scene.cows.as_mut() {
            inventory = cows.body_inventory.take();
        }
        if let Some(waypoint) = &mut self.harrogath_waypoint {
            let drawn = result.as_ref().ok().filter(|_| presented)
                .map_or(&[][..], |stats| stats.terrain_drawn_keys.as_slice());
            waypoint.finish_frame(src, scene, drawn);
        }
        let st = result.map_err(|e| e.to_string())?;
        if presented {
            self.body_inventory = inventory;
        }
        if let (true, Some(travel), Some((owner, release))) = (presented, travel, local_war_cry_release.as_ref()) {
            *travel = release.take_travel().map(|(sound, [x, y, z])| {
                // The ring anchors in plan HD, but the audio listener uses act HD.
                let [origin_x, origin_z] = act_to_plan_hd([0., 0.], self.plan_origin_tiles);
                crate::world_frame::LocalWarCryTravel {
                    owner: *owner,
                    sound,
                    world_hd: [x - origin_x, y, z - origin_z],
                }
            });
        }
        lap("scene frame");
        let t_after = Instant::now();
        let vp = v::mul(&f.view, &f.projection);
        let size = super::extent::ext();
        static SETTLEMENT_TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let settlement_sample = (presented && *SETTLEMENT_TRACE.get_or_init(|| {
            std::env::var_os("D2R_MOVE_SETTLEMENT_TRACE").is_some_and(|v| v == "1")
        })).then(|| {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let player = appended.filter(|&id| fitted_players.last().is_some_and(|p| p.id == id));
            let actor = player.and_then(|id| scene.others.as_ref()?.staged_actor_for_settlement(id));
            let pose = actor.and_then(|a| a.pose_key_now().ok());
            let loops = actor.map(|a| { let (gait, idle, _) = a.locomotion(); (gait, idle) });
            let root = actor.map(|a| a.at());
            let ndc = root.and_then(|[x, y, z]| {
                let [cx, cy, cz, w] = v::transform([x, y, z, 1.], &vp);
                (w > 0.).then(|| [cx / w, cy / w, cz / w])
            });
            let origin = act_to_plan_hd([0., 0.], self.plan_origin_tiles);
            eprintln!("settlement render id={id} frame={} player={player:?} camera={:?} origin={origin:?} root={root:?} ndc={ndc:?} extent={size:?} loops={loops:?} pose={pose:?}",
                *frame, rig.focus());
            if self.bench_actor_trace.selected(*frame, *fixed_dt) {
                let fields = BenchActorTrace::sample_fields(player, actor);
                eprintln!("BENCH_ACTOR host={} settlement={id} {fields}", *frame);
            }
            id
        });
        if crate::world_frame::monster_admission::enabled() {
            let floor = &src.floor;
            units.trace_projection(unit_now_s, *frame, size, *focus, |[x, z]| {
                let y = resolve_unit_floor(floor, x, z, floorless_ground)?;
                let [x, y, z] = crate::unit_ray::feet([x, z], y);
                let [cx, cy, cz, w] = v::transform([x, y, z, 1.], &vp);
                (w > 0. && cz >= 0.).then(|| [cx / w, cy / w])
            });
        }
        self.external_bounds = self.scene.cows.as_ref().map_or_else(Vec::new, |c| {
            c.external_bounds(&vp, [size[0] as f32, size[1] as f32])
                .into_iter()
                .filter(|(k, _)| !super::ambient_critters::is_critter_key(*k))
                .collect()
        });
        let t_units = Instant::now();
        // This frame's server object boxes, from what this frame staged (camp models for the bound
        // objects, the set for the rest), under this frame's camera.
        let regular = self.scene.camp_models.as_ref().map(|c| c.bounds_input()); // The staged subset
        let object_extent = [size[0] as f32, size[1] as f32];
        self.object_bounds = crate::object_pick::actors::bounds_host(
            self.scene.objects.as_ref(), regular, &vp, object_extent,
        );
        let regular_roots = self.scene.camp_models.as_ref()
            .map(|c| (c.presets.as_slice(), &c.object_roots));
        if let Some(objects) = self.scene.objects.as_ref() {
            self.object_roots = objects.object_roots_at(
                regular_roots, &self.object_bounds, &vp, object_extent,
            );
            self.stash_root = objects.stash_root_at(
                regular_roots, &self.object_bounds, &vp, object_extent,
            );
        }
        let t_objects = Instant::now();
        // This frame's ground item boxes, drawn items only, under this frame's camera.
        self.ground_bounds = crate::ground_actors::bounds_host(self.scene.ground_item_actors.as_ref(), &vp, [size[0] as f32, size[1] as f32]);
        // This frame's other player boxes, under this frame's camera (the client's player pick).
        self.other_bounds = self.scene.others.as_mut().map_or_else(Vec::new, |o| o.bounds(&vp, [size[0] as f32, size[1] as f32]));
        // A worn local hero shares the remote-player renderer, but cannot be a player interaction target.
        if let Some(hero) = self.local_hero {
            self.other_bounds.retain(|(id, _)| *id != hero.player);
        }
        let t_ground = Instant::now();
        self.view_projection = vp;
        let authored_support = self.harrogath_platform.as_ref().and_then(|platform| {
            platform.recorded_floor(src, &self.scene, &st.terrain_drawn_keys, *focus)
        });
        let focus_awaited = src.ground_awaited(*focus, &st.terrain_drawn_keys);
        self.terrain_frame = TerrainFrame::record_with_support(
            &src.floor, &st.terrain_drawn_keys, *focus, st.onscreen_missing, presented, authored_support, focus_awaited,
        );
        let has_primary_floors = src.floor.has_primary_floors();
        let focus_has_floor = self.terrain_frame.primary_ground(focus[0], focus[1]).is_some()
            || (has_primary_floors
                && (src.floor.unit_height(height_at[0], height_at[1]).is_some()
                    || src.floor.sample(height_at[0], height_at[1]).is_some()));
        self.floorless_ground = next_floorless_ground(
            self.floorless_ground,
            &self.terrain_frame,
            !has_primary_floors,
            focus_has_floor,
            focus_awaited,
        );
        if presented && self.terrain_frame.resident()
            && let Some(objects) = self.scene.objects.as_ref()
        {
            let regular = self.scene.camp_models.as_ref()
                .map(|c| (c.presets.as_slice(), &c.object_roots, &c.hidden_doors));
            self.hidden_door_bounds = objects.hidden_doors_at(regular, &self.object_bounds, &vp, object_extent,
                |[x, z]| resolve_terrain_unit_ground(&self.terrain_frame, x, z, self.floorless_ground).is_some_and(f32::is_finite));
        }
        let scene_sample = settlement_sample.filter(|_| self.observe_local_body && (self.harrogath_platform.is_some() || body_ticket.is_some()));
        self.terrain_frame.associated_sample = scene_sample;
        let mut submitted_owner = None;
        // A successful host callback observes the camera. It has no swap-copy or present status.
        if let (Some((hero, owner, expected)), Some(forecast), Some((ordinal, camera))) =
            (observe, forecast, platform_camera)
        {
            let observed = (|| {
                let current = self.scene.body_scope(*frame)?;
                let fields = self.harrogath_platform.as_ref()?.fields()?;
                let (submission, receipt, draws) = self.scene.take_local_body_submission(*frame, forecast, fields.clone())?;
                if current != expected || ordinal != *frame || self.app.as_ref()?.entry_lease() != current.lease
                    || size != current.output || warcry.as_ref()?.local != Some(owner) || self.local_hero != Some(hero)
                    || !self.terrain_frame.resident() || !crate::shapeshift::witnessed_human(hero.player)
                {
                    return None;
                }
                let body = receipt.local_body(current, owner, hero, camera)?;
                // drharro round 2: the family's candidate point (coordinates only, the aggregate sampler has
                // no supplier tag). `None` when a drawn window's terrain field is not the bound one.
                let generation = platform_frame::Generation { lease: current.lease, era: current.era, frame: ordinal };
                let candidate = st.terrain_drawn_keys.iter().map(|key| {
                    let prepared = src.prepared.get(key)?;
                    (self.scene.bound.get(key)?.window() == &prepared.window)
                        .then(|| src.floor.fields.get(key).cloned()).flatten()
                }).collect::<Option<Vec<_>>>().and_then(|terrain| platform_frame::PlatformFrame::record(generation, true, size,
                    v::mul(&camera.view, &camera.projection), fields.0.clone(), fields.1.clone(), terrain,
                    super::floor_physics::fields(&src.floor).collect()))
                    .and_then(|frame| frame.point(generation, hero.ground_hd)).map(|p| p.world);
                Some((submission, body, draws, candidate))
            })();
            if let Some((submission, body, draws, candidate)) = observed {
                use std::io::Write;
                if let Some(sample) = scene_sample {
                    use scene::body_submission::Body;
                    let root = match body {
                        Body::Fallback { root, .. } => Some(root),
                        Body::Fitted(b) => Some(b.root),
                        Body::Unknown(_) => None,
                    };
                    if let Some(root) = root {
                        submitted_owner = Some(owner);
                        let support = self.terrain_frame.body_support(root).and_then(|(floor, triangle, hit)| {
                            Some(serde_json::json!({"draw":draws.supplier(floor)?, "triangle":triangle,"hit":hit}))
                        });
                        let row = serde_json::json!({"sample":sample,"frame":ordinal,"lease":expected.lease,
                            "era":expected.era,"extent":size,"owner":owner,"root":root,
                            "variant":if matches!(body, Body::Fitted(_)) {"fitted"} else {"fallback"},
                            "camera":scene_focus,"host_vp":v::mul(&camera.host_view, &camera.host_projection),
                            "scene_vp":v::mul(&camera.view, &camera.projection),"support":support,
                            "submission":submission.command_rows()});
                        let _ = writeln!(std::io::stderr().lock(), "harrogath submitted-v1 {row}");
                    }
                }
                let _ = writeln!(std::io::stderr().lock(),
                    "world body command frame={ordinal} lease={:?} era={} output={size:?} frame_owner={owner:?} body={body:?} camera_focus={scene_focus:?} logical_focus={focus:?} candidate_point={candidate:?} submission={submission:?}",
                    expected.lease, expected.era);
            }
        }
        lap("bounds and ground");
        let t_terrain = Instant::now();
        // Adopt the viewer's post-prime streaming policy once the completed frame has
        // drawn ground under the confirmed player and has no on-screen residency hole.
        let resident = self.terrain_frame.resident();
        // A travel's loading screen also waits for the on-screen windows that are still to come.
        let travelling = crate::map_particles::castspawn::travelling();
        let awaited = src.onscreen_awaited();
        self.view_pending = crate::world_frame_host::ViewPending { holes: st.onscreen_missing, awaited, parts: st.onscreen_parts_missing };
        if travelling && resident && awaited > 0 && self.travel_awaited_line != Some(awaited) {
            self.travel_awaited_line = Some(awaited);
            println!("906 travel frame {}: the ground under the hero is resident, {awaited} window(s) on screen still to come; the travel screen {} (D2R_TRAVEL_ONSCREEN=0: ends)", *frame, if super::source::travel_onscreen() { "stays" } else { "ends" });
        }
        if !travelling { self.travel_awaited_line = None; }
        let arrived = super::source::travel_resident(resident, travelling && super::source::travel_onscreen(), awaited);
        crate::map_particles::castspawn::terrain(*focus, arrived);
        if resident && std::mem::take(&mut src.first_frame) {
            src.start_ramp(*frame);
            // The client has no start gate; timeline's frame window
            // (D2R_TIMELINE_FRAMES) counts from the first resident terrain frame.
            crate::timeline::gate_open(*frame);
            println!("world first resident terrain frame {}: focus {:?}, floor {:?}, drawn windows {:?}",
                *frame, *focus, self.terrain_frame.ground(focus[0], focus[1]), st.terrain_drawn_keys);
        }
        if resident != was_resident
            && std::env::var_os("D2R_CLIENT_PRESENT_TRACE").is_some_and(|value| value != "0")
        {
            eprintln!("world terrain readiness frame={} resident={} focus_floor={} visible_holes={} may_present={}",
                *frame, resident, self.terrain_frame.may_present(false), st.onscreen_missing,
                self.terrain_frame.may_present(src.first_frame));
        }
        if matches!(*frame, 1 | 120 | 1200) {
            // What the frame camera covers against the source's windows.
            let fp = rig.footprint();
            let c = [(fp[0] + fp[2]) / 2., (fp[1] + fp[3]) / 2.];
            let near = src.tiles.iter().min_by(|a, b| {
                let d = |t: &super::source::Tile| ((t.bounds[0] + t.bounds[2]) / 2. - c[0]).hypot((t.bounds[1] + t.bounds[3]) / 2. - c[1]);
                d(a).total_cmp(&d(b))
            });
            let (lo, hi) = src.tiles.iter().fold(([f32::MAX; 2], [f32::MIN; 2]), |(lo, hi), t| ([lo[0].min(t.bounds[0]), lo[1].min(t.bounds[1])], [hi[0].max(t.bounds[2]), hi[1].max(t.bounds[3])]));
            println!("world frame {} view: focus {:?} footprint {:?}; {} source windows spanning {lo:?}..{hi:?}, nearest {:?}; bound {}, visible {}, on-screen missing {}, resident {resident}",
                *frame, *focus, fp, src.tiles.len(), near.map(|t| (&t.key, t.bounds)), self.scene.bound.len(), st.visible, st.onscreen_missing);
        }
        dump::maybe(&self.scene.dev.device, &self.scene.dev.queue, &self.scene.display.output, self.frame);
        phases::row(self.frame, [t_begin, t_scene, t_after, t_units, t_objects, t_ground, t_terrain], &st.phases, &st.phase_cpu);
        // The window admits this stamp only after its own copy and residency checks.
        self.body_frame = body_ticket
            .filter(|_| presented && !size.contains(&0) && vp.iter().all(|n| n.is_finite()))
            .map(|ticket| ExternalBodyFrame { ticket, frame: self.frame, extent: size, vp });
        let harrogath_scene = scene_sample.map(|sample| crate::world_frame::HarrogathScene {
            sample, body_owner: submitted_owner,
        });
        if !self.cold_caches_released
            && self.player_ready()
            && st.missing == 0
            && crate::map_particles::castspawn::wait().is_none()
        {
            self.cold_caches_released = true;
            Self::release_cold_caches();
        }
        let detail = crate::frame_trace::live().then(|| {
            let lights = &self.scene.light_sources;
            frame_detail(&st, lights.active_spots().len() + lights.world_casters.len(), self.scene.light_tiles.as_ref().map(|t| t.max_points), self.scene.last_particle_wait_us)
        });
        let telemetry = telemetry_from_frame_stats(&st, self.scene.light_sources.points.len(), detail);
        Ok(WorldFrame { frame: self.frame, settlement_sample, harrogath_scene, presented, visible: st.visible, missing: st.missing, telemetry })
    }

    fn body_frame_stamp(&self) -> Option<ExternalBodyFrame> {
        self.body_frame
    }

    fn external_body_at(
        &self, copied: ExternalBodyFrame, supplier: u64, guid: u32, generation: u32, pixel: [u32; 2],
    ) -> Option<(FrameTicket, Readout)> {
        let active = self.body_frame?;
        if active.ticket != copied.ticket || active.frame != copied.frame || self.frame != active.frame
            || active.extent != copied.extent || active.vp.map(f32::to_bits) != copied.vp.map(f32::to_bits)
        {
            return None;
        }
        let row = self.scene.cows.as_ref()?.external_body_geometry(
            active.ticket, active.frame, supplier, guid, generation, &active.vp, active.extent, Some(pixel),
        )?;
        Some((active.ticket, row))
    }

    fn presentation(&self) -> crate::display_hdr::Presentation {
        self.scene.display.display_presentation()
    }

    fn walk_target(&self, pixel: [f32; 2], extent: [u32; 2]) -> Option<[u16; 2]> {
        use super::walk_target::{screen_ray, trace::Pick, walk_subtile};
        let host_extent = super::extent::ext();
        let cache_state = || match self.walk_collision.get() {
            None => "uninitialized",
            Some(None) => "unavailable",
            Some(Some(_)) => "loaded",
        };
        let cache_before = self.walk_trace_scene.as_ref().map(|_| cache_state());
        let mut pick = Pick::default();
        let target = (|| {
            if extent != host_extent {
                return None;
            }
            pick.ray = screen_ray(pixel, extent, &self.view_projection());
            let (near, ray) = pick.ray?;
            pick.hit = self.terrain_frame.ray_ground(near, ray);
            let hit = pick.hit?;
            let grid = self.walk_grid()?;
            let solve = d2r_game::click_path::on();
            pick.solve = Some(solve);
            walk_subtile(hit, self.plan_origin_tiles, grid, solve)
        })();
        if let Some(scene) = &self.walk_trace_scene {
            static SAMPLE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let sample = SAMPLE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let grid = self.walk_collision.get().and_then(Option::as_deref);
            let mut row = pick.row(scene, self.frame, pixel, extent, host_extent, &self.terrain_frame,
                self.plan_origin_tiles, self.focus, grid, self.walk_grid_evidence.get(), target);
            if let Some(id) = self.terrain_frame.associated_sample {
                row["terrain_settlement_sample"] = serde_json::json!(id);
                row["queried_host_vp"] = serde_json::json!(self.view_projection());
            }
            if let (Some((near, ray)), Some(_)) = (pick.ray, pick.hit) {
                let platform = self.harrogath_platform.as_ref().map(|p| p.planar_field());
                row["walk_surface"] = serde_json::json!(self.terrain_frame.walk_surface_evidence(near, ray, platform));
            }
            row["cache_before"] = serde_json::json!(cache_before);
            row["cache_after"] = serde_json::json!(cache_state());
            // A closed diagnostic sink must not discard the movement result.
            use std::io::Write;
            let _ = writeln!(std::io::stderr().lock(), "world walk-pick sample={sample} {row}");
        }
        target
    }

    fn ground_target(&self, pixel: [f32; 2], extent: [u32; 2]) -> Option<[u16; 2]> {
        if extent != super::extent::ext() {
            return None;
        }
        let (near, ray) = super::walk_target::screen_ray(pixel, extent, &self.view_projection())?;
        let hit = self.terrain_frame.ray_ground(near, ray)?;
        super::walk_target::ground_subtile(hit, self.plan_origin_tiles)
    }

    fn external_cursor_hits(&self, pixel: [f32; 2], extent: [u32; 2]) -> Option<Vec<u64>> {
        let size = extent.map(|n| n as f32);
        if extent != super::extent::ext()
            || !(0.0..size[0]).contains(&pixel[0])
            || !(0.0..size[1]).contains(&pixel[1])
        {
            return Some(Vec::new());
        }
        Some(self.scene.cows.as_ref().map_or_else(Vec::new, |units| {
            units.external_hits(&self.view_projection(), pixel.map(|v| v.floor() as i32), size)
        }))
    }

    fn view_projection(&self) -> [f32; 16] {
        self.view_projection
    }

    fn peer_overhead(&self, frame: u64, id: u32, generation: u32) -> Option<PeerOverheadPixels> {
        if frame != self.frame || !self.terrain_frame.resident() {
            return None;
        }
        let body = self.scene.others.as_ref()?.peer_overhead(frame, id, generation)?;
        Some(PeerOverheadPixels { root_px: body.root_px, bounds_px: body.bounds_px })
    }

    fn take_body_inventory(&mut self, frame: u64) -> Option<presented_bodies::FrameInventory> {
        presented_bodies::FrameInventory::take_for(&mut self.body_inventory, frame)
    }

    fn external_bounds(&self) -> Vec<(u64, [f32; 4])> {
        self.external_bounds.clone()
    }

    /// The last stage's name anchors under the last frame's camera and output extent.
    fn external_name_anchors(&self) -> Vec<(u64, [f32; 2])> {
        let size = super::extent::ext().map(|n| n as f32);
        self.scene.cows.as_ref().map_or_else(Vec::new, |c| {
            c.external_name_anchors(&self.view_projection, size)
                .into_iter()
                .filter(|(k, _)| !super::ambient_critters::is_critter_key(*k))
                .collect()
        })
    }

    /// [`others::Others::bounds`] of the last frame.
    fn other_bounds(&self) -> Vec<(u32, [f32; 4])> {
        self.other_bounds.clone()
    }

    /// world level lifecycle (monster): [`WorldScene::close`].
    fn close_world(self: Box<Self>) -> Result<(), String> {
        (*self).close()
    }

    /// `cast::Player::class`.
    fn player_class(&mut self, class: u8) {
        self.player.class(class, &self.scene.args.root);
    }

    /// `cast::Player::cast`.
    fn player_cast(&mut self, cast: crate::world_frame::PlayerCast) -> Result<(), String> {
        self.player_cast_with_fcr(cast, None, false, None)
    }

    fn item_cast(&mut self, cast: crate::world_frame::ItemCast) -> Result<(), String> {
        let floorless_ground = self.src.as_ref().is_some_and(|s| active_floorless_ground(self.floorless_ground, &s.floor));
        use crate::world_frame::unit_overlay::StagedOverlayOwner;
        match cast.caster {
            StagedOverlayOwner::Other { id, generation } if generation != 0 && self.others.iter()
                .any(|p| p.id == id && p.generation == generation && p.corpse_of.is_none()) => {}
            StagedOverlayOwner::Local(id) if self.local_hero.is_some_and(|hero| hero.player == id) => {}
            _ => return Err("item effect requires a current player assignment".into()),
        }
        let [origin, target] = [cast.origin_xz, cast.target_xz].map(|at| {
            let at = act_to_plan_hd(at, self.plan_origin_tiles);
            crate::unit_ray::feet(at, resolve_terrain_unit_ground(&self.terrain_frame, at[0], at[1], floorless_ground).unwrap_or(0.0))
        });
        self.scene.join_particles()?;
        if let Some(line) = self.other_casts.item_cast(&mut self.scene, cast.caster, cast.skill, cast.level, origin, target) {
            println!("world item cast {line}");
        }
        Ok(())
    }

    fn set_local_war_cry_owner(&mut self, owner: Option<crate::world_frame::LocalWarCryOwner>) {
        if self.local_war_cry_owner != owner {
            if let (Some(old), Some(actors)) = (self.local_war_cry_owner, self.scene.others.as_mut()) {
                actors.clear_local_war_cry(old.player);
            }
            self.pending_local_leap = None;
            self.local_war_cry_owner = owner;
        }
    }

    fn set_whirlwind_owner(&mut self, owner: Option<crate::world_frame::whirlwind::Assignment>) {
        if self.whirlwind_owner != owner {
            if let Some(old) = self.whirlwind_owner
                && let Some(actors) = self.scene.others.as_mut()
            {
                actors.revoke_spin(old.player);
            }
            self.local_whirlwind_active = None;
            self.whirlwind_owner = owner;
        }
    }

    fn fitted_whirlwind(&self) -> Option<crate::world_frame::whirlwind::Resident> {
        let owner = self.whirlwind_owner?;
        self.scene.others.as_ref()?.fitted_spin(owner)
    }

    fn whirlwind_receipt(&mut self, receipt: crate::world_frame::whirlwind::PoseReceipt) {
        match receipt.edge {
            crate::world_frame::whirlwind::Edge::Admit => {
                self.local_whirlwind_active = Some(receipt.write.owner.player);
            }
            crate::world_frame::whirlwind::Edge::Release => {
                if self.local_whirlwind_active == Some(receipt.write.owner.player) {
                    self.local_whirlwind_active = None;
                }
            }
        }
        if let Some(actors) = self.scene.others.as_mut() {
            actors.receive_spin(receipt);
        }
    }

    fn player_cast_with_fcr(&mut self, cast: crate::world_frame::PlayerCast, fcr: Option<u32>, held_fire_bolt: bool, war_cry: Option<crate::world_frame::LocalWarCryOwner>) -> Result<(), String> {
        self.player_cast_with_owner(cast, fcr, held_fire_bolt, war_cry, None)
    }

    fn player_cast_with_owner(&mut self, cast: crate::world_frame::PlayerCast, fcr: Option<u32>, held_fire_bolt: bool,
        war_cry: Option<crate::world_frame::LocalWarCryOwner>,
        spin: Option<(crate::world_frame::whirlwind::Write, crate::world_frame::whirlwind::Resident)>,
    ) -> Result<(), String> {
        use crate::classfx::war_cry_trace;
        let skill_retail = d2r_assets::skill_identity::retail(cast.skill);
        let ring_skill = skill_retail && crate::classfx::war_cry_presentation::local_ring_skill(cast.skill); // Every warcry ring
        let landing_ring = skill_retail && crate::classfx::war_cry_presentation::landing_ring_skill(cast.skill); // Leap rings
        let trace_cast = if ring_skill || landing_ring { war_cry_trace::start() } else { 0 };
        if trace_cast != 0 {
            war_cry_trace::event(trace_cast, format_args!(
                "host_cast owner={war_cry:?} current_owner={:?} player_class={:?} local_fx={} actors_present={}",
                self.local_war_cry_owner, self.local_hero.map(|h| (h.player, h.class)),
                other_casts::local_on(), self.scene.others.is_some()
            ));
        }
        self.pending_local_leap = None;
        // The target arrives in act HD like every server position; the host draws in plan HD.
        let target_xz = act_to_plan_hd(cast.target_xz, self.plan_origin_tiles);
        // A hero drawn by the other player path plays the skill's clip of its weapon family.
        let floorless_ground = self.src.as_ref().is_some_and(|s| active_floorless_ground(self.floorless_ground, &s.floor));
        let floor = |x: f32, z: f32| resolve_terrain_unit_ground(&self.terrain_frame, x, z, floorless_ground);
        let other_timing = self.local_hero.and_then(|h| {
            let family = self.scene.others.as_ref().and_then(|o| o.look(h.player)).map(|(_, fam, _)| fam).unwrap_or("hth");
            self.player.spell_timing(h.class, cast.skill, family, fcr)
        });
        let ragdoll_positions = crate::ragdoll::is_enabled().then(|| {
            let caster_xz = self.local_hero.map(|h| h.ground_hd).unwrap_or(self.focus);
            let cy = floor(caster_xz[0], caster_xz[1]).unwrap_or(0.0);
            let ty = floor(target_xz[0], target_xz[1]).unwrap_or(cy);
            (
                crate::unit_ray::feet(caster_xz, cy),
                crate::unit_ray::feet(target_xz, ty),
            )
        });
        // Non-leap skills emit immediately (or at their FCR-scaled cast action frame for
        // Corpse Explosion 74 and War Cry 154). Leap (132) & Leap Attack (143) schedule their
        // stomp for touchdown; Tornado (245) & Twister (240) vortices are driven frame-for-frame
        // by their live `CastFx` missile world positions via `sync_active_missile_vortices`.
        if let Some((caster_pos, target_pos)) = ragdoll_positions
            && !(skill_retail && matches!(cast.skill, 132 | 143 | 240 | 245))
        {
            let delay = (skill_retail && matches!(cast.skill, 74 | 154))
                .then(|| other_timing.as_ref().map(|t| t.action_s))
                .flatten()
                .filter(|s| s.is_finite() && *s > 0.0);
            crate::ragdoll::notify_skill_cast(
                cast.skill,
                caster_pos,
                target_pos,
                self.local_hero.map(|h| h.player),
                0,
                delay,
                false,
            );
        }
        // When the local hero is drawn in a shape-shifted form (shapeshift removed it from others),
        // play the form's attack/cast clip via shapeshift and attach its cast effects (Shock Wave 243, Armageddon
        // 249, Werewolf/Werebear revert undo overlays, etc.) via other_casts::local_shaped.
        if let Some(h) = self.local_hero
            && crate::shapeshift::is_shaped(h.player)
        {
            let cows = self.scene.cows.as_ref();
            if let Some((monstats, clip, origin, facing, clip_s)) = crate::shapeshift::local_cast(
                h.player,
                cast.skill,
                target_xz,
                &|m, c| cows.and_then(|k| k.clip_seconds(m, c)),
                &floor,
            ) {
                println!("world player cast (shapeshift) skill {}: {} {} ({clip_s:.3} s)", cast.skill, monstats, clip);
                let y = floor(target_xz[0], target_xz[1]);
                self.scene.join_particles()?;
                if let Some(line) = self.other_casts.local_shaped(&mut self.scene, h.player, cast.skill, origin, facing, &clip, clip_s, target_xz, y) {
                    println!("world player cast (clientsorc) {line}");
                }
                return Ok(());
            }
        }
        // Attack-rate skills (A1/A2/TH/KK) use classic IAS timing when no SC spell timing applies.
        let attack_timing = self.local_hero.filter(|_| other_timing.is_none()).and_then(|h| {
            let family = self.scene.others.as_ref().and_then(|o| o.look(h.player)).map(|(_, fam, _)| fam).unwrap_or("hth");
            self.player.attack_timing(h.class, cast.skill, family)
        });
        if let Some(r) = self.equip.cast(
            &mut self.scene,
            self.local_hero,
            &crate::world_frame::PlayerCast { target_xz, ..cast },
            other_timing.as_ref().or(attack_timing.as_ref()),
            &floor,
        ) {
            war_cry_trace::event(trace_cast, format_args!("equip_result={r:?}"));
            // Local hero cast effects routed through the other-player presentation entry; a failed clip keeps them.
            if let Some(h) = self.local_hero {
                if let Some((write, resident)) = spin.filter(|(w, _)| r.is_ok() && other_casts::binds_spin(cast.skill, skill_retail)
                    && w.owner.player == h.player && Some(w.owner) == self.whirlwind_owner)
                    && let Some(actors) = self.scene.others.as_mut()
                {
                    actors.bind_spin(write, resident);
                }
                let y = floor(target_xz[0], target_xz[1]);
                let release_delay_s = local_release_delay_s(other_timing.as_ref(), attack_timing.as_ref());
                self.scene.join_particles()?;
                if let Some(line) = self.other_casts.local(&mut self.scene, h.player, cast.skill, target_xz, y, release_delay_s, r.is_ok()) {
                    println!("world player cast (clientsorc) {line}");
                }
                let owner = war_cry.filter(|owner| r.is_ok() && Some(*owner) == self.local_war_cry_owner && owner.player == h.player);
                if ring_skill && other_casts::local_on() {
                    if let (Some(owner), Some(actors)) = (owner, self.scene.others.as_mut()) {
                        actors.arm_local_war_cry(owner, cast.skill, trace_cast);
                    }
                }
                if landing_ring && h.class == 4 {
                    if let (Some(owner), Some(actors)) = (owner, self.scene.others.as_mut()) {
                        actors.arm_local_leap(owner, cast.skill, trace_cast);
                        self.pending_local_leap = Some((h.player, cast.skill));
                    }
                }
                if let Some((caster_pos, target_pos)) = ragdoll_positions
                    && skill_retail
                    && matches!(cast.skill, 132 | 143)
                {
                    crate::ragdoll::notify_skill_cast(
                        cast.skill,
                        caster_pos,
                        target_pos,
                        Some(h.player),
                        0,
                        None,
                        self.pending_local_leap.is_some(),
                    );
                }
            }
            // User bug 2310: no clip presents it, so the classic mode length holds the cast gate.
            if r.is_err() && crate::attack::on() {
                self.player.unpresented(cast.skill, equipped_family(&self.scene, self.local_hero));
            }
            return r;
        }
        if let Some((caster_pos, target_pos)) = ragdoll_positions
            && skill_retail
            && matches!(cast.skill, 132 | 143)
        {
            crate::ragdoll::notify_skill_cast(
                cast.skill,
                caster_pos,
                target_pos,
                self.local_hero.map(|h| h.player),
                0,
                None,
                false,
            );
        }
        war_cry_trace::event(trace_cast, format_args!("equipped_route_unavailable"));
        // The avatar path of a repurposed or mod-added skill: the generic presenter draws it (or one WITHHELD line); the clip still plays.
        if let Some(h) = self.local_hero.filter(|_| !skill_retail) {
            let ground = floor(h.ground_hd[0], h.ground_hd[1]).unwrap_or(0.0);
            let origin = crate::unit_ray::feet(h.ground_hd, ground);
            let target = crate::unit_ray::feet(target_xz, floor(target_xz[0], target_xz[1]).unwrap_or(ground));
            let avatar_timing = if self.scene.player_actor.is_some() {
                let family = crate::weaponcast::weapon_class().token();
                self.player
                    .spell_timing(h.class, cast.skill, family, fcr)
                    .or_else(|| self.player.attack_timing(h.class, cast.skill, family))
                    .or(other_timing)
                    .or(attack_timing)
            } else {
                other_timing.or(attack_timing)
            };
            let release_s = avatar_timing.as_ref().map_or(0.0, |t| t.action_s);
            let root = self.scene.args.root.clone();
            crate::classfx::double_throw::set_context_caster(None);
            self.scene.join_particles()?;
            let level = other_casts::local_cast_level(cast.skill);
            let handled = other_casts::dispatch_at(&mut self.scene.p_streamer, &root, cast.skill, level, || other_casts::cast_input(origin, target, "", 0.0, release_s));
            let generic_presented = generic_handled_avatar_clip(&handled, self.scene.player_actor.is_some());
            if let Some(line) = handled.done() {
                self.other_casts.cast_overlay(crate::world_frame::unit_overlay::StagedOverlayOwner::Local(h.player), cast.skill, origin, target);
                self.other_casts.begin_beam(cast.skill, level, release_s);
                if let Some(line) = line {
                    println!("world player cast (generic) {line}");
                }
            }
            if let Some(generic_presented) = generic_presented {
                let outcome = self.scene.avatars().map_or(AvatarGenericClipOutcome::Unpresented, |a| {
                    play_avatar_generic_clip(a, cast.skill, target, avatar_timing.as_ref(), generic_presented)
                });
                if should_arm_unpresented_clock(outcome, cast.skill, crate::attack::on()) {
                    self.player.unpresented(cast.skill, equipped_family(&self.scene, self.local_hero));
                }
                return Ok(());
            }
        }
        self.player.cast(crate::world_frame::PlayerCast { target_xz, ..cast }, fcr, held_fire_bolt, &self.scene)
    }

    /// The avatar's cast clip holds (`Scene::player_motion`).
    fn player_busy(&self) -> bool {
        let busy = self.scene.player_motion().is_some_and(|(_, busy)| busy) || self.equip.busy(&self.scene, self.local_hero)
            || self.local_hero.is_some_and(|h| crate::shapeshift::local_busy(h.player)) // Shape-shifted local cast
            || self.player.busy(); // user bug 2310: the classic mode of an unpresented cast
        crate::world_frame::note_player_busy(busy);
        busy
    }

    fn entry_frame(&self, frame: u64, confirmed: Option<crate::world_frame::LocalHero>) -> (u64, bool) {
        let (Some(lease), Some(entry), Some(current)) = (&self.app, &self.entry, crate::host_jobs::entry()) else {
            return (0, false);
        };
        if self.frame != frame || frame == 0 || !std::sync::Arc::ptr_eq(entry, &current) {
            return (0, false);
        }
        let era = entry.frame_era(lease.entry_lease(), crate::map_particles::castspawn::gate_generation());
        let ready = confirmed.is_some_and(|mut hero| {
            hero.ground_hd = act_to_plan_hd(hero.ground_hd, self.plan_origin_tiles);
            self.local_hero == Some(hero)
                && crate::host_jobs::entry::same_ground(hero.ground_hd, self.focus, self.rig.focus())
                && ((hero.class == cast::SORCERESS && self.scene.player_actor.is_some())
                    || self.equip.drawn_as_other(&self.scene, Some(hero))
                    || self.connected_hero_fallback_ready(hero))
        }) && self.terrain_frame.resident()
            && !self.player.loading() && !self.equip.settling(&self.scene, self.local_hero);
        (era, era != 0 && ready)
    }

    /// The avatar was adopted by `cast::Player::frame`.
    fn player_ready(&self) -> bool {
        self.scene.player_actor.is_some()
            || self.equip.drawn_as_other(&self.scene, self.local_hero)
            || self.local_hero.is_some_and(|h| self.connected_hero_fallback_ready(h))
    }

    /// `walk_route::route_cells` over the Walk click's plan collision
    /// (the same grid), act subtiles to plan subtiles and back.
    fn roof_boxes(&self) -> Vec<(String, [u16; 2], bool)> {
        // The boxes are plan-local HD: act subtiles as the "roof box... centre act subtile" check aid; the
        // flag is the environment's INSIDE list (what the roof fade hides by).
        let inside = self.scene.env.inside_target_ids();
        // pf test driver: `D2R_BRIDGE_TOUR=1` publishes the Act III bridge pieces instead of the roof boxes
        // (cached per plan origin; never INSIDE, so the tour walks to each piece's origin).
        if std::env::var_os("D2R_BRIDGE_TOUR").is_some_and(|v| v == "1") {
            static CACHE: std::sync::Mutex<Option<([i32; 2], Vec<(String, [f32; 2])>)>> = std::sync::Mutex::new(None);
            let mut g = CACHE.lock().unwrap_or_else(|p| p.into_inner());
            if g.as_ref().is_none_or(|(o, v)| *o != self.plan_origin_tiles || v.is_empty()) {
                let v = super::generated::bridge_points();
                if !v.is_empty() || g.as_ref().is_none_or(|(o, _)| *o != self.plan_origin_tiles) {
                    eprintln!("pf bridge tour: {} bridge pieces in the plan at origin tiles {:?}", v.len(), self.plan_origin_tiles);
                }
                *g = Some((self.plan_origin_tiles, v));
            }
            let pts = g.as_ref().map(|(_, v)| v.clone()).unwrap_or_default();
            return pts.into_iter().filter_map(|(id, c)| Some((id, super::walk_target::ground_subtile(c, self.plan_origin_tiles)?, false))).collect();
        }
        self.scene
            .env
            .target_box_centers()
            .into_iter()
            .filter_map(|(id, c)| {
                let s = super::walk_target::ground_subtile(c, self.plan_origin_tiles)?;
                let i = inside.contains(&id.as_str());
                Some((id, s, i))
            })
            .collect()
    }

    fn walk_route(&self, from: [u16; 2], to: [u16; 2]) -> Option<Vec<[u16; 2]>> {
        use super::walk_route::{route_cells, route_points, ROUTE_MARGIN};
        let stamped = self.walk_objects.lock().ok().and_then(|g| g.clone());
        let collision = stamped.as_deref().or(self.walk_grid())?;
        let o = self.plan_origin_tiles.map(|t| i64::from(t) * 5);
        // `d2r_game::client_route`, the route whose run targets
        // the source player path completes. Answer: [start, first leg, the legs after it ...] (act sub-tiles); the
        // script runs to the first leg while it stands at the start (`cast_script::route_step`).
        // D2R_CLIENT_ROUTE=0: the breadth-first route below.
        if d2r_game::client_route::on() {
            use d2r_game::client_route as cr;
            let cell = |a: [u16; 2]| [(i64::from(a[0]) - o[0]) as i32, (i64::from(a[1]) - o[1]) as i32];
            let act = |c: [i32; 2]| Some([u16::try_from(i64::from(c[0]) + o[0]).ok()?, u16::try_from(i64::from(c[1]) + o[1]).ok()?]);
            let t = std::time::Instant::now();
            let r = cr::client_route(collision, cell(from), cell(to));
            let (leg, route) = r.leg?;
            let mut legs = vec![leg];
            if !r.direct {
                legs = cr::route_legs(collision, &r);
            }
            eprintln!(
                "world client route from {from:?} toward {to:?}: {} (source {route:?} leg to {:?}), {} legs, end {:?} reached {}, {} cells, {} nodes, {:.1} ms",
                if r.direct { "direct" } else { "around (HOST POLICY global route)" },
                act(leg), legs.len(), act(r.end), r.reached, r.cells.len(), r.nodes, t.elapsed().as_secs_f64() * 1e3
            );
            return std::iter::once(from).map(Some).chain(legs.into_iter().map(act)).collect();
        }
        let plan = |a: [u16; 2]| [i64::from(a[0]) - o[0], i64::from(a[1]) - o[1]];
        let cells = route_cells(|x, z| collision.player_walkable_cell(x, z), plan(from), plan(to), ROUTE_MARGIN)?;
        route_points(&cells, 5).into_iter().map(|c| Some([u16::try_from(c[0] + o[0]).ok()?, u16::try_from(c[1] + o[1]).ok()?])).collect()
    }

    /// `d2r_game::click_path` over the plan collision the
    /// cursor's walk target already uses (`walk_target`), act sub-tiles to plan sub-tiles and back.
    fn click_end(&self, from: [u16; 2], click: [u16; 2]) -> Option<Option<[u16; 2]>> {
        Some(self.click_route(from, click)?.map(|point| point.end))
    }

    /// The same grid as `click_route` (loaded by the cursor's walk target), one shared copy.
    fn walk_planner(&self) -> Option<d2r_game::click_path::WalkPlanner> {
        let grid = self.walk_collision.get()?.as_ref()?.clone();
        Some(d2r_game::click_path::WalkPlanner { grid, origin: self.plan_origin_tiles.map(|t| i64::from(t) * 5) })
    }

    /// The cursor ray on the plane at the hero's floor height. HOST POLICY: where no
    /// floor is resident under `at` the last height this function found is used (0 before the first).
    fn walk_plane_target(&self, pixel: [f32; 2], extent: [u32; 2], at: [u16; 2]) -> Option<[u16; 2]> {
        use super::walk_target::{ground_subtile, screen_ray};
        use std::sync::atomic::Ordering;
        if extent != super::extent::ext() {
            return None;
        }
        let (near, ray) = screen_ray(pixel, extent, &self.view_projection())?;
        let plan = |act: u16, origin: i32| (f32::from(act) - (origin * 5) as f32 + 0.5) * d2r_game::units::HD_UNITS_PER_SUBTILE;
        let [x, z] = [plan(at[0], self.plan_origin_tiles[0]), plan(at[1], self.plan_origin_tiles[1])];
        let height = match self.terrain_frame.unit_ground(x, z).filter(|y| y.is_finite()) {
            Some(y) => {
                self.plane_height.store(y.to_bits(), Ordering::Relaxed);
                y
            }
            None => f32::from_bits(self.plane_height.load(Ordering::Relaxed)),
        };
        let t = (height - near[1]) / ray[1];
        if !t.is_finite() || t <= 0. {
            return None;
        }
        // a cursor beyond the plan's first row or column aims at that edge
        let hit = crate::unit_ray::plan(std::array::from_fn(|i| near[i] + t * ray[i])).map(|axis| axis.max(0.));
        ground_subtile(hit, self.plan_origin_tiles)
    }

    /// The click path and the test route plan on `stamped` (this host's plan grid with the server's
    /// objects, d2r-client `play::movement::objects`) while it fits the plan grid; None: the plan grid.
    fn set_walk_objects(&self, stamped: Option<d2r_game::click_path::WalkPlanner>) {
        let origin = self.plan_origin_tiles.map(|t| i64::from(t) * 5);
        let base = self.walk_collision.get().and_then(Option::as_ref);
        let grid = stamped
            .filter(|s| s.origin == origin && base.is_some_and(|b| !std::sync::Arc::ptr_eq(b, &s.grid) && (b.width, b.height) == (s.grid.width, s.grid.height)))
            .map(|s| s.grid);
        if let Ok(mut slot) = self.walk_objects.lock() {
            let same = match (&*slot, &grid) {
                (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            if !same {
                *slot = grid;
            }
        }
    }

    fn click_route(&self, from: [u16; 2], click: [u16; 2]) -> Option<Option<ClickEndpoint>> {
        use d2r_game::click_path::{self as cp, ClickEnd};
        if !cp::on() {
            return None;
        }
        let stamped = self.walk_objects.lock().ok().and_then(|g| g.clone());
        let collision = stamped.as_deref().or(self.walk_collision.get()?.as_deref())?;
        let o = self.plan_origin_tiles.map(|t| i64::from(t) * 5);
        let cell = |a: [u16; 2]| [(i64::from(a[0]) - o[0]) as i32, (i64::from(a[1]) - o[1]) as i32];
        let act = |c: [i32; 2]| Some([u16::try_from(i64::from(c[0]) + o[0]).ok()?, u16::try_from(i64::from(c[1]) + o[1]).ok()?]);
        let (endpoint, detour) = cp::click_route(collision, cell(from), cell(click));
        match endpoint {
            ClickEnd::Send { end, route, reached } => {
                let end = act(end)?;
                if end != click {
                    eprintln!("world click path from {from:?} on {click:?}: sends the path end {end:?} ({route:?}, reached {reached})");
                }
                Some(Some(ClickEndpoint { end, reached: Some(reached), detour }))
            }
            ClickEnd::Refused(why) => {
                eprintln!("world click path from {from:?} on {click:?}: no path ({why}), nothing sent");
                Some(None)
            }
            ClickEnd::Unknown => super::walk_target::unresolved_walk_click(collision, cell(click))
                .map(|decision| decision.map(|end| ClickEndpoint { end, reached: None, detour: false })),
        }
    }

    fn set_druid_states(&mut self, mut states: Vec<crate::world_frame::DruidState>) {
        use crate::map_particles::castapi::druid_state as ds;
        if !ds::server_on() {
            return;
        }
        for state in &mut states {
            for i in 0..state.meteors_xz.len() {
                let act = state.meteors_xz[i];
                let plan = act_to_plan_hd(act, self.plan_origin_tiles);
                ds::trace(state, "point", format_args!("act_hd={act:?} origin_tiles={:?} plan_hd={plan:?}", self.plan_origin_tiles));
                state.meteors_xz[i] = plan;
            }
        }
        let ended = ds::replace(states);
        if !ended.is_empty() {
            self.scene.join_particles_latch();
            if let Some(ps) = self.scene.p_streamer.as_mut() {
                for (player, skill) in ended {
                    let _ = crate::map_particles::cast::end_druid(ps, player, skill);
                }
            }
        }
    }

    /// `cast::end_state`.
    fn player_state_end(&mut self, skill: u32) -> Option<String> {
        if crate::ragdoll::is_enabled()
            && d2r_assets::skill_identity::retail(skill)
            && matches!(skill, 151 | 250)
            && let Some(h) = self.local_hero
        {
            crate::ragdoll::notify_clear_sustained_vortex(h.player, skill);
        }
        self.scene.join_particles_latch();
        let ps = self.scene.p_streamer.as_mut()?;
        crate::map_particles::cast::end_state(ps, skill)
    }

    /// The held cast, reported to the viewer's held channel by `cast::Player::frame`.
    fn player_held(&mut self, held: Option<crate::world_frame::PlayerHeld>) {
        self.local_held_whirlwind = held.is_some_and(|h| d2r_assets::skill_identity::retail(h.skill) && h.skill == 151);
        let origin = self.plan_origin_tiles;
        self.player.held(held.map(|h| crate::world_frame::PlayerHeld { aim_xz: act_to_plan_hd(h.aim_xz, origin), ..h }));
    }

    fn revealed_missile(&mut self, wall: Option<crate::world_frame::RevealedMissile>) {
        if let Some(mut wall) = wall {
            let plan = |xz| act_to_plan_hd(xz, self.plan_origin_tiles);
            wall.ground_xz = plan(wall.ground_xz);
            wall.first_point_xz = wall.first_point_xz.map(plan);
            self.revealed_missiles.push(wall, &self.walk_collision);
        } else {
            self.scene.join_particles_latch();
            self.warlock_targets.reset();
            self.warlock_draw.clear_openings(&mut self.scene);
            self.revealed_missiles.clear();
            if let Some(ps) = self.scene.p_streamer.as_mut() {
                self.loot_pillars.clear(ps);
                ps.casts.retain(|fx| !fx.is_revealed_missile());
            }
        }
    }

    /// `castapi::storm_server` + move Assassin Martial Arts `0xA3` charge releases.
    fn skill_event(&mut self, event: crate::world_frame::SkillEvent) -> Option<String> {
        use crate::map_particles::castapi::storm_server as storm;
        let skill_retail = d2r_assets::skill_identity::retail(event.skill);
        if skill_retail && event.caster.is_some() {
            return None;
        }
        if skill_retail && let Some(xz) = event.at_xz {
            let p = act_to_plan_hd(xz, self.plan_origin_tiles);
            let y = self.src.as_ref().and_then(|s| s.floor.unit_height(p[0], p[1])).unwrap_or(0.0);
            let world_at = crate::unit_ray::feet(p, y);
            if let Some(units) = crate::classfx::assassin::ma_release_units(event.skill, event.param, world_at) {
                self.scene.join_particles_latch();
                let ps = self.scene.p_streamer.as_mut()?;
                let total = units.len();
                let mut started = 0usize;
                for unit in units {
                    match crate::map_particles::cast::CastFx::equipment_fx(
                        &self.scene.args.root,
                        &ps.catalogue,
                        unit,
                    ) {
                        Ok(fx) => {
                            ps.casts.push(fx);
                            started += 1;
                        }
                        Err(e) => eprintln!("world assassin MA release skill {} param {} unit err: {e}", event.skill, event.param),
                    }
                }
                return Some(format!(
                    "Assassin Martial Arts release skill {} charge {} at {:?}: {started}/{total} units",
                    event.skill, event.param, p
                ));
            }
        }
        if !skill_retail {
            return self.generic_skill_event(event);
        }
        if event.skill != storm::STORM_SKILL {
            return Some(format!("server skill event of skill {} not drawn (only Thunder Storm {} and Assassin MA releases are)", event.skill, storm::STORM_SKILL));
        }
        if !storm::on() {
            return None;
        }
        let Some(xz) = event.at_xz else {
            return Some(format!("Thunder Storm server strike on unit {:?} not drawn: its position is unknown", event.target));
        };
        let p = act_to_plan_hd(xz, self.plan_origin_tiles);
        storm::push(event.target.unwrap_or(u32::MAX), [p[0], 0.0, p[1]]);
        None
    }

    /// `hydra::server`, act HD to plan HD.
    fn hydra(&mut self, event: crate::world_frame::HydraEvent) -> Option<String> {
        use crate::map_particles::castapi::hydra::server::{server, ServerHydra};
        use crate::world_frame::HydraEvent as E;
        let origin = self.plan_origin_tiles;
        let world = |xz: [f32; 2]| {
            let p = act_to_plan_hd(xz, origin);
            [p[0], 0.0, p[1]]
        };
        server(match event {
            E::Spawn { id, species, at_xz } => ServerHydra::Spawn { id, species: species as usize, at: world(at_xz) },
            E::Attack { id, aim_xz } => ServerHydra::Attack { id, aim: aim_xz.map(world) },
            E::End { id, death } => ServerHydra::End { id, death },
        })
    }

    /// The scene and the rig focus for the client's Bestiary render view (as the viewer's frame hook).
    fn bestiary_scene(&mut self) -> Option<(&mut Scene, [f32; 3])> {
        self.scene.join_particles_latch();
        let focus = self.rig.focus();
        Some((&mut self.scene, focus))
    }

    fn memory_pressed(&self, prev: bool) -> bool {
        self.scene.memory_pressed(prev)
    }
}

/// `D2R_CLIENT_DUMP=<dir>` with `D2R_CLIENT_DUMP_FRAMES=<n>,<n>,...` reads the
/// display output back after world frame n (the frame stalls on the readback) and writes `<dir>/frame<n>.raw`: a header
/// line `w h bytes_per_pixel format` then the tightly packed rows.
mod dump {
    use std::io::Write;
    use std::sync::OnceLock;

    fn config() -> Option<&'static (std::path::PathBuf, Vec<u64>)> {
        static C: OnceLock<Option<(std::path::PathBuf, Vec<u64>)>> = OnceLock::new();
        C.get_or_init(|| {
            let dir = std::env::var_os("D2R_CLIENT_DUMP").filter(|v| !v.is_empty())?;
            let frames = std::env::var("D2R_CLIENT_DUMP_FRAMES").ok()?.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            let _ = std::fs::create_dir_all(&dir);
            Some((dir.into(), frames))
        })
        .as_ref()
    }

    pub(super) fn maybe(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, frame: u64) {
        let Some((dir, frames)) = config() else { return };
        if !frames.contains(&frame) {
            return;
        }
        if let Err(e) = dump(device, queue, texture, &dir.join(format!("frame{frame}.raw"))) {
            eprintln!("dump: frame {frame}: {e}");
        }
    }

    fn dump(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, path: &std::path::Path) -> Result<(), String> {
        let format = texture.format();
        let bpp = format.block_copy_size(None).ok_or("format without a copy size")?;
        let (w, h) = (texture.width(), texture.height());
        let row = w * bpp;
        let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("dump readback"), size: u64::from(padded * h), usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("dump") });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let submission = queue.submit([encoder.finish()]).ok_or("display dump submission failed")?;
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        device.poll(wgpu::PollType::Wait { submission_index: Some(submission), timeout: Some(std::time::Duration::from_secs(30)) }).map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let data = slice.get_mapped_range().map_err(|e| format!("{e:?}"))?;
        let mut f = std::io::BufWriter::new(std::fs::File::create(path).map_err(|e| e.to_string())?);
        writeln!(f, "{w} {h} {bpp} {format:?}").map_err(|e| e.to_string())?;
        for y in 0..h as usize {
            let s = y * padded as usize;
            f.write_all(&data[s..s + row as usize]).map_err(|e| e.to_string())?;
        }
        eprintln!("dump: wrote {} ({w}x{h} {format:?})", path.display());
        Ok(())
    }
}

/// `D2R_CLIENT_PHASES=<csv path>` writes one row per client
/// world frame: `pre_ms` (focus, rig, unit feed, objects before `Scene::frame`), `scene_ms` (`Scene::frame`),
/// `post_ms` (bounds, residency after it), then the scene's frame-thread phases ([`super::scene::PHASES`]) as wall
/// ms and as executed-cycle ms (`cpu_` prefix; wall >> cpu = waiting).
mod phases {
    use std::io::Write;
    use std::sync::Mutex;
    use std::sync::OnceLock;
    use std::time::Instant;

    fn file() -> Option<&'static Mutex<std::io::BufWriter<std::fs::File>>> {
        static F: OnceLock<Option<Mutex<std::io::BufWriter<std::fs::File>>>> = OnceLock::new();
        F.get_or_init(|| {
            let path = std::env::var_os("D2R_CLIENT_PHASES").filter(|v| !v.is_empty() && v != "0")?;
            let mut w = std::io::BufWriter::new(std::fs::File::create(&path).map_err(|e| eprintln!("phases: {e}")).ok()?);
            let names = super::super::scene::PHASES;
            let wall: Vec<String> = names.iter().map(|n| n.replace(['+', ' '], "_")).collect();
            let cpu: Vec<String> = wall.iter().map(|n| format!("cpu_{n}")).collect();
            let _ = writeln!(w, "frame,t_ms,pre_ms,scene_ms,post_ms,post_units_ms,post_objects_ms,post_ground_ms,post_terrain_ms,{},{}", wall.join(","), cpu.join(","));
            Some(Mutex::new(w))
        })
        .as_ref()
    }

    /// `t`: frame start, scene start, scene end, then the ends of the unit, object, ground-item bounds and the terrain
    /// record after the scene.
    pub(super) fn row(frame: u64, t: [Instant; 7], wall: &[f64], cpu: &[f64]) {
        static T0: OnceLock<Instant> = OnceLock::new();
        let Some(f) = file() else { return };
        let now = Instant::now();
        let t0 = *T0.get_or_init(|| t[0]); // t_ms: frame start since the first row (frame interval = its difference)
        let ms = |a: Instant, b: Instant| (b - a).as_secs_f64() * 1e3;
        let mut line = format!("{frame},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4}", ms(t0, t[0]), ms(t[0], t[1]), ms(t[1], t[2]), ms(t[2], now),
            ms(t[2], t[3]), ms(t[3], t[4]), ms(t[4], t[5]), ms(t[5], t[6]));
        for v in wall.iter().chain(cpu) {
            line.push_str(&format!(",{v:.4}"));
        }
        let mut w = f.lock().unwrap_or_else(|e| e.into_inner());
        let _ = writeln!(w, "{line}");
        if frame % 120 == 0 {
            let _ = w.flush();
        }
    }
}

/// Server objects by supplier key (d2r-client `stash_pick::ObjectCommand::host_command` pairs).
impl WorldScene {
    /// Queue the monster kinds the server can send in this world (the connected client's plan levels) on the
    /// on-demand loader right after `install_monsters`, so a unit the server announces is drawn from its first frame
    /// instead of waiting for its kind to load (`Cows::preload_kind`; units' own requests go first). Returns
    /// the kinds queued or already loaded.
    pub fn preload_kinds(&mut self, kinds: &[(String, String)]) -> usize {
        use crate::map_cows::KindState;
        let Some(c) = self.scene.cows.as_mut().or(self.cows_waiting.as_mut()) else { return 0 };
        kinds.iter().filter(|(monstats, entity_path)| matches!(c.preload_kind(monstats, entity_path), KindState::Ready | KindState::Loading)).count()
    }

    /// The kinds the server can spawn in each level of the open plan, in the order of [`generated::plan_levels`].
    /// The kinds near the hero load as he comes near (`preload`), the others are released
    /// (`map_cows::release`). False with that switched off, without a monster renderer, or when `kinds` does not
    /// match the plan: the caller then preloads every kind ([`Self::preload_kinds`]).
    pub fn set_level_kinds(&mut self, kinds: Vec<Vec<(String, String)>>, preload: bool) -> bool {
        use crate::map_cows::release::{on, LevelKinds};
        let levels = generated::plan_levels();
        let Some(c) = self.scene.cows.as_mut().or(self.cows_waiting.as_mut()) else { return false };
        if !on() || levels.is_empty() || levels.len() != kinds.len() {
            return false;
        }
        c.set_level_kinds(levels.iter().zip(kinds).map(|((_, rect), kinds)| LevelKinds { rect: *rect, kinds }).collect(), preload);
        true
    }

    /// The state of each named kind in the monster renderer (`Cows::kind_state`), without requesting anything.
    /// None before `install_monsters`. A test driver waits on it until the kinds [`Self::preload_kinds`] queued
    /// are adopted or withheld.
    pub fn kind_states(&self, monstats: &[String]) -> Option<Vec<crate::map_cows::KindState>> {
        let c = self.scene.cows.as_ref().or(self.cows_waiting.as_ref())?;
        Some(monstats.iter().map(|m| c.kind_state(m)).collect())
    }

    fn connected_hero_fallback_ready(&self, hero: crate::world_frame::LocalHero) -> bool {
        if !self.scene.connected_hero_ready(hero.player) {
            return false;
        }
        if hero.class == cast::SORCERESS && cast::on() {
            self.player.withheld()
        } else {
            self.equip.other_fallback_terminal(&self.scene, hero)
        }
    }

    /// Units actually staged and drawn by the monster renderer on the last frame, and new-unit
    /// binds deferred by the per-stage bind budget on that frame.
    pub fn monster_stage_counts(&self) -> (usize, usize) {
        self.scene.cows.as_ref().map_or((0, 0), |c| (c.drawn_last_frame, c.binds_last.1))
    }

    pub fn set_deterministic_unit_clock(&mut self, on: bool) {
        self.unit_clock = if on { UnitClock::BenchWorld } else { UnitClock::Wall };
    }

    pub fn clip_seconds(&self, monstats: &str, clip: &str) -> Option<f32> {
        self.scene.cows.as_ref()?.clip_seconds(monstats, clip)
    }

    pub fn kind_inspection(&self, monstats: &str) -> Option<serde_json::Value> {
        self.scene.cows.as_ref()?.kind_inspection(monstats)
    }

    pub fn cows_receipt(&self) -> Option<serde_json::Value> {
        self.scene.cows.as_ref().map(|c| c.receipt())
    }

    pub fn vfx_ready(&self) -> bool {
        if self.scene.castbg.is_some()
            || crate::map_particles::cast::has_lazy_gpu()
            || self.scene.p_gpu.as_ref().is_some_and(|g| !g.late_idle())
        {
            return false;
        }
        let snap = super::item_fx::actor_ambient_fx_snapshot();
        if snap.pending_binds > 0 {
            return false;
        }
        snap.slots.iter().all(|slot| {
            slot.serial.is_some()
                || matches!(slot.late_bind, Some(super::item_fx::AmbientBindState::Withheld(_)))
        })
    }

    pub fn vfx_report(&self) -> serde_json::Value {
        use super::item_fx::AmbientBindState;
        let snap = super::item_fx::actor_ambient_fx_snapshot();
        let castbg_active = self.scene.castbg.is_some();
        let lazy_gpu_pending = crate::map_particles::cast::has_lazy_gpu();
        let gpu_late_idle = self.scene.p_gpu.as_ref().is_none_or(|g| g.late_idle());
        let streamer = self.scene.p_streamer.as_ref();
        let slots: Vec<serde_json::Value> = snap
            .slots
            .iter()
            .map(|slot| {
                let in_catalogue = streamer
                    .is_some_and(|s| s.catalogue.effects.contains_key(&slot.program));
                let template_records = streamer
                    .and_then(|s| s.catalogue.effects.get(&slot.program))
                    .map(|e| e.records.len());
                let live_cast = slot
                    .serial
                    .and_then(|ser| streamer.and_then(|s| s.casts.iter().find(|c| c.serial() == ser)));
                let (bind_state, withheld_reason, late_records) = match &slot.late_bind {
                    Some(AmbientBindState::Pending) => ("pending", None, None),
                    Some(AmbientBindState::Bound(n)) => ("bound", None, Some(*n)),
                    Some(AmbientBindState::Withheld(why)) => ("withheld", Some(why.as_str()), None),
                    None if in_catalogue => ("catalogue", None, template_records),
                    None => ("unrequested", None, None),
                };
                let (live_records, live_ticks, drawn_max, finished, errors) = match live_cast {
                    Some(fx) => (
                        fx.probe().1.len(),
                        fx.report.live_ticks,
                        fx.report.drawn_max,
                        fx.report.finished,
                        fx.report.errors.clone(),
                    ),
                    None => (0, 0, 0, false, Vec::new()),
                };
                serde_json::json!({
                    "unit": slot.unit,
                    "slot_key": slot.slot_key,
                    "part_entity": slot.part_entity,
                    "target_bone": slot.target_bone,
                    "program": slot.program,
                    "object_context": slot.object_context,
                    "world_pos": slot.world_pos,
                    "in_catalogue": in_catalogue,
                    "bind_state": bind_state,
                    "withheld_reason": withheld_reason,
                    "template_records": template_records.or(late_records),
                    "started": slot.serial.is_some(),
                    "serial": slot.serial,
                    "live_ticks": live_ticks,
                    "drawn_max": drawn_max,
                    "live_records": live_records,
                    "finished": finished,
                    "errors": errors,
                })
            })
            .collect();
        let active_casts: Vec<serde_json::Value> = streamer
            .map(|s| {
                s.casts
                    .iter()
                    .filter(|c| !c.report.finished)
                    .map(|c| {
                        let (pos, rows) = c.probe();
                        serde_json::json!({
                            "serial": c.serial(),
                            "label": c.report.skill,
                            "program": c.report.program,
                            "position": pos,
                            "live_ticks": c.report.live_ticks,
                            "drawn_max": c.report.drawn_max,
                            "live_records": rows.len(),
                            "visible": c.report.visible,
                            "errors": c.report.errors,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let live_ambient_slots = snap.slots.iter().filter(|s| s.serial.is_some()).count();
        serde_json::json!({
            "on": snap.on,
            "engine_host": snap.engine_host,
            "ready": self.vfx_ready(),
            "castbg_active": castbg_active,
            "lazy_gpu_pending": lazy_gpu_pending,
            "gpu_late_idle": gpu_late_idle,
            "pending_binds": snap.pending_binds,
            "started_total": snap.started,
            "hard_kills_total": snap.hard_kills,
            "start_retries_total": snap.start_retries,
            "posed_ambient_slots": snap.slots.len(),
            "live_ambient_slots": live_ambient_slots,
            "active_cast_count": active_casts.len(),
            "last_particle_draws": self.scene.last_particle_draws(),
            "slots": slots,
            "active_casts": active_casts,
        })
    }
}

impl crate::object_pick::actors::ServerObjectHost for WorldScene {
    fn object_command(&mut self, key: u64, object: Option<(i32, &str, [f32; 2])>) {
        self.hidden_door_bounds.retain(|row| row.0 != key);
        if let Some((_, definition, _)) = object
            && definition.eq_ignore_ascii_case("data/hd/objects/doors/duriel_portal.json")
        {
            self.scene.roof.trigger_data_event("TalRashaDoorCreated");
        }
        let local = object.map(|(record, definition, xz)| {
            (record, definition, act_to_plan_hd(xz, self.plan_origin_tiles))
        });
        super::object_fx::supply(key, local.map(|(_, definition, hd)| (definition, hd)));
        supply_host(self.scene.objects.as_mut(), key, local);
    }

    fn object_bounds(&self) -> Vec<(u64, [f32; 4])> {
        self.object_bounds.clone()
    }

    fn exact_object_box(&self, key: u64) -> Option<Option<[f32; 4]>> {
        let regular = self.scene.camp_models.as_ref().map(|c| c.bounds_input());
        self.scene.objects.as_ref()?.exact_box_at(key, regular, &self.view_projection, super::extent::ext().map(|n| n as f32))
    }

    fn hidden_door_bounds(&self) -> Vec<crate::object_pick::actors::hidden_doors::Row> {
        self.hidden_door_bounds.clone()
    }

    fn object_root_pixels(&self) -> &[(u64, [f32; 2])] {
        &self.object_roots
    }

    fn stash_root_pixels(&self) -> Option<(u64, [f32; 2])> {
        self.stash_root
    }
}

impl WorldScene {
    /// Replace the complete set of ground items selected for a light pillar.
    pub fn loot_pillars(&mut self, keys: impl Iterator<Item = u64>) {
        self.loot_pillars.select(keys);
    }
}

/// Server ground items by supplier key (d2r-client `ground_pick::ground_items`).
impl crate::ground_actors::GroundItemHost for WorldScene {
    fn loot_pillars(&mut self, keys: &[u64]) {
        self.loot_pillars(keys.iter().copied());
    }

    fn loot_arrivals(&mut self, keys: &[u64]) {
        self.loot_pillars.arriving(keys.iter().copied());
    }

    fn ground_item_actors(&mut self, items: &[(u64, crate::ground_actors::GroundItemInput<'_>)]) {
        let local: Vec<_> = items.iter().map(|&(key, mut item)| {
            item.ground_hd = act_to_plan_hd(item.ground_hd, self.plan_origin_tiles);
            item.origin_hd = item.origin_hd.map(|o| act_to_plan_hd(o, self.plan_origin_tiles));
            (key, item)
        }).collect();
        crate::ground_actors::sync_host(self.scene.ground_item_actors.as_mut(), &local);
    }

    fn ground_item_bounds(&self) -> Vec<(u64, [f32; 4])> {
        self.ground_bounds.clone()
    }

    fn ground_item_flights(&self) -> Vec<(u64, u64)> {
        self.scene.ground_item_actors.as_ref().map_or_else(Vec::new, |set| set.flights())
    }
}

/// For each placed shrine, its foot height from the
/// collision fields and from the visual fields (the drawn terrain and floor models) separately, a line per shrine when
/// the previous frame's residency changes (at most 48 lines).
fn shrine_feet_trace(o: &crate::object_pick::actors::ServerObjects, floor: &crate::map_viewer::FloorMap, resident: bool) {
    use std::sync::Mutex;
    static SEEN: Mutex<(u32, Vec<(u64, bool)>)> = Mutex::new((0, Vec::new()));
    let Ok(mut seen) = SEEN.lock() else { return };
    for (key, kind, at, placed) in o.feet() {
        if !kind.contains("shrine") || seen.1.contains(&(key, resident)) {
            continue;
        }
        seen.1.push((key, resident));
        seen.0 += 1;
        if seen.0 > 48 {
            return;
        }
        let (collision, visual, keys) = floor.split_heights(at[0], at[1]);
        println!("world shrine feet {key:#x} {kind} at {at:?} placed {placed} (terrain resident {resident}): collision {collision:?} visual {visual:?} fields {keys:?}");
    }
}

/// A world open stage's time, into this open and on the process clock (since the first open of the
/// process, `world_limits::PROCESS_T0`). Reload measurements read the first; the second orders the stages of one
/// log. Example: `at 1153 ms into this open (process clock 111.0 s)`.
fn open_clock_label(open: std::time::Duration, process: std::time::Duration) -> String {
    format!("at {:.0} ms into this open (process clock {:.1} s)", open.as_secs_f64() * 1000., process.as_secs_f64())
}

#[cfg(test)]
mod bench_actor_trace {
    use super::BenchActorTrace as Trace;

    #[test]
    fn requires_headless_bench_exact_opt_in_and_fixed_step() {
        assert!(!Trace::default().selected(491, Some(0.))); // fixed-step replay
        assert!(!Trace::for_frame_bench(false, Some("1")).selected(491, Some(0.)));
        for flag in [None, Some("0"), Some("true"), Some(" 1 ")] {
            assert!(!Trace::for_frame_bench(true, flag).selected(491, Some(0.)));
        }
        assert!(!Trace::for_frame_bench(true, Some("1")).selected(491, None));
    }

    #[test]
    fn selects_only_requested_host_frames_including_frozen_load() {
        let trace = Trace::for_frame_bench(true, Some("1"));
        let expected = (1u64..=10).chain(400..=404).chain(488..=491).chain(1024..=1091);
        for dt in [0., 1. / 30.] {
            let selected = (0..=1700).filter(|&host| trace.selected(host, Some(dt)));
            assert!(selected.eq(expected.clone()));
        }
    }

    #[test]
    fn distinguishes_missing_player_from_unstaged_actor() {
        assert_eq!(Trace::sample_fields(None, None), "actor=missing sample=missing_player");
        assert_eq!(Trace::sample_fields(Some(17), None), "actor=missing sample=not_staged player=17");
    }

    #[test]
    fn fingerprints_exact_bytes_and_distinguishes_missing_bank() {
        assert_eq!(Trace::bank_fields(None), "cpu_bank_bytes=missing cpu_bank_sha256=missing");
        assert_eq!(Trace::bank_fields(Some(b"abc")),
            "cpu_bank_bytes=3 cpu_bank_sha256=ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let mut bank = vec![0; crate::map_terrain::BANK_BYTES];
        let baseline = Trace::bank_fields(Some(&bank));
        *bank.last_mut().unwrap() = 1;
        assert_ne!(Trace::bank_fields(Some(&bank)), baseline);
    }
}

#[cfg(test)]
mod bench_unit_clock {
    use super::{Instant, UnitClock};
    use crate::world_frame::{KindReady, WorldUnit, WorldUnitCommand, WorldUnits};
    use crate::world_host::world_time::WorldTime;

    #[test]
    fn wall_time_unless_bench_opted_in_and_fixed() {
        let started = Instant::now();
        let mut world = WorldTime::default();
        world.advance(2.);
        let wall = |clock: UnitClock, dt| {
            let before = started.elapsed().as_secs_f64();
            let sample = clock.sample(dt, &world, started);
            assert!((before..=started.elapsed().as_secs_f64()).contains(&sample));
        };
        wall(UnitClock::Wall, Some(0.)); // fixed-step replay
        for flag in [None, Some("0"), Some("true"), Some(" 1 ")] {
            wall(UnitClock::for_frame_bench(flag), Some(1. / 30.));
        }
        wall(UnitClock::for_frame_bench(Some("1")), None);
    }

    #[test]
    fn zero_dt_holds_even_after_progress() {
        let clock = UnitClock::for_frame_bench(Some("1"));
        let started = Instant::now();
        let mut world = WorldTime::default();
        for expected in [0., 0.125] {
            world.advance(expected);
            for _ in 0..400 {
                world.advance(0.);
                assert_eq!(clock.sample(Some(0.), &world, started), expected);
            }
        }
    }

    #[test]
    fn clip_age_counts_settle_and_cast_steps_since_feed() {
        const DT: f32 = 1. / 30.;
        let clock = UnitClock::for_frame_bench(Some("1"));
        let started = Instant::now();
        let mut world = WorldTime::default();
        for _ in 0..690 { // warm, town, walk
            world.advance(f64::from(DT));
        }
        let unit = WorldUnit {
            server_id: 200, generation: 1, monstats: "fallen1".into(), entity_path: "data/hd/character/enemy/fallen1.json".into(),
            ground_xz: [100., 200.], destination_xz: None, speed_xz: None, facing: Some(0.), monmode: 1, corpse_hidden: false,
            mode_token: 0, skill: None, life: 1., hit_class: None, ghostly_mode: None, parts: None, color_shift: None,
            frozen: false, shattered: false,
        };
        let key = unit.key().unwrap();
        let mut units = WorldUnits::default();
        let mut store = crate::map_external_units::ExternalUnits::default();
        units.apply(vec![WorldUnitCommand::Spawn(unit)], clock.sample(Some(DT), &world, started));
        for step in 1..=121 {
            world.advance(f64::from(DT));
            let now = clock.sample(Some(DT), &world, started);
            units.stage(now, &|_, _| KindReady::Ready, &|_, _| Some(0.), &mut store);
            assert_eq!(store.get(key).unwrap().clip_t, step as f32 * DT);
        }
    }
}

#[cfg(test)]
mod open_clock_tests {
    use std::time::Duration;

    #[test]
    fn open_clock_label_names_the_open_time_first() {
        let s = super::open_clock_label(Duration::from_millis(1153), Duration::from_millis(110_970));
        assert_eq!(s, "at 1153 ms into this open (process clock 111.0 s)");
        // the reload parser (d2r-client tools/recorder/reload_times.py) reads the number before "ms into this open"
        assert!(s.starts_with("at ") && s.contains(" ms into this open"));
    }
}

#[cfg(test)]
mod seed_onscreen_tests {
    #[test]
    fn seed_onscreen_max_parses_default_and_rollback() {
        assert_eq!(super::seed_onscreen_max_for(None), 8);
        assert_eq!(super::seed_onscreen_max_for(Some("6")), 6);
        assert_eq!(super::seed_onscreen_max_for(Some("0")), 8);
        assert_eq!(super::seed_onscreen_max_for(Some("99")), 16);
        assert_eq!(super::seed_onscreen_max_for(Some("bad")), 8);
    }
}

#[cfg(test)]
mod panel_camera_height_tests {
    use super::panel_camera_height_target;

    #[test]
    fn panel_shift_camera_samples_floor_height_at_hero_not_shifted_focus() {
        let hero = [100.0, 200.0];
        let shifted_focus = [112.5, 187.5];
        assert_eq!(panel_camera_height_target(Some(hero), shifted_focus, true), hero);
        assert_eq!(panel_camera_height_target(None, shifted_focus, true), shifted_focus);
        assert_eq!(panel_camera_height_target(Some(hero), shifted_focus, false), shifted_focus);
    }
}

#[cfg(test)]
mod floorless_ground_tests {
    use std::sync::Arc;
    use super::{active_floorless_ground, next_floorless_ground, resolve_terrain_unit_ground, resolve_unit_floor, TerrainFrame};
    use crate::map_viewer::{FloorMap, HeightField};
    use crate::world_frame::{KindReady, UnitHeld, WorldUnit, WorldUnitCommand, WorldUnits};
    use crate::world_host::terrain::Floorless;

    fn sample_unit(server_id: u32, ground_xz: [f32; 2]) -> WorldUnit {
        WorldUnit {
            server_id,
            generation: 1,
            monstats: "fallen1".into(),
            entity_path: "data/hd/character/enemy/fallen1.json".into(),
            ground_xz,
            destination_xz: None,
            speed_xz: None,
            facing: Some(0.0),
            monmode: 1,
            corpse_hidden: false,
            mode_token: 0,
            skill: None,
            life: 1.0,
            hit_class: None,
            ghostly_mode: None,
            parts: None,
            color_shift: None,
            frozen: false,
            shattered: false,
        }
    }

    fn flat_field(x0: f32, z0: f32, size: f32, y: f32) -> Arc<HeightField> {
        let (x1, z1) = (x0 + size, z0 + size);
        Arc::new(
            HeightField::from_triangles(vec![
                [[x0, y, z0], [x1, y, z0], [x0, y, z1]],
                [[x1, y, z0], [x1, y, z1], [x0, y, z1]],
            ])
            .unwrap(),
        )
    }

    #[test]
    fn floorless_world_resolves_monster_and_sibling_ground_to_zero() {
        let empty_floor = FloorMap::default();
        let drawn = ["0-0".to_owned()];
        let focus = [100.0, 200.0];

        let priming = TerrainFrame::record_with_policy(&empty_floor, &drawn, focus, 1, true, None, Floorless::Resident);
        assert!(!next_floorless_ground(false, &priming, true, false, false));
        let awaited = TerrainFrame::record_with_policy(&empty_floor, &drawn, focus, 0, true, None, Floorless::Awaited);
        assert!(!next_floorless_ground(false, &awaited, true, false, true));
        let disabled = TerrainFrame::record_with_policy(&empty_floor, &drawn, focus, 0, true, None, Floorless::Off);
        assert!(!next_floorless_ground(false, &disabled, true, false, false));

        let resident = TerrainFrame::record_with_policy(&empty_floor, &drawn, focus, 0, true, None, Floorless::Resident);
        let floorless = next_floorless_ground(false, &resident, true, false, false);
        assert!(floorless);
        assert!(active_floorless_ground(floorless, &empty_floor));
        assert!(next_floorless_ground(floorless, &priming, true, false, false));
        assert!(!next_floorless_ground(floorless, &awaited, true, false, true));
        assert!(!next_floorless_ground(floorless, &resident, false, false, false));
        assert!(!next_floorless_ground(floorless, &resident, true, true, false));

        assert_eq!(resolve_unit_floor(&empty_floor, 100.0, 200.0, floorless), Some(0.0));
        assert_eq!(resolve_terrain_unit_ground(&resident, 100.0, 200.0, floorless), Some(0.0));

        let unit = sample_unit(10, [100.0, 200.0]);
        let key = unit.key().unwrap();
        let mut units = WorldUnits::default();
        units.apply(vec![WorldUnitCommand::Spawn(unit)], 1.0);
        let mut store = crate::map_external_units::ExternalUnits::default();
        let ground = |x: f32, z: f32| resolve_unit_floor(&empty_floor, x, z, floorless);
        let stage = units.stage(1.0, &|_, _| KindReady::Ready, &ground, &mut store);
        assert_eq!(stage.drawn, 1);
        assert_eq!(stage.held.get(&UnitHeld::NoGround), None);
        assert_eq!(store.get(key).unwrap().pos, crate::unit_ray::feet([100.0, 200.0], 0.0));
        assert_eq!(units.units(&ground).len(), 1);
        assert!(units.pose_any(key, 1.0, &ground).is_some());

        // Real floor arrival immediately disables floorless fallback before frame-end updates.
        let mut arrived = FloorMap::default();
        arrived.fields.insert("0-0".into(), flat_field(0.0, 0.0, 20.0, 4.5));
        assert!(!active_floorless_ground(floorless, &arrived));
        assert_eq!(resolve_unit_floor(&arrived, 5.0, 5.0, true), Some(4.5));
        assert_eq!(resolve_unit_floor(&arrived, 100.0, 200.0, true), None);
    }

    #[test]
    fn floored_world_still_holds_off_floor_monsters_with_no_ground() {
        let mut floored = FloorMap::default();
        floored.fields.insert("0-0".into(), flat_field(0.0, 0.0, 20.0, 4.5));
        let drawn = ["0-0".to_owned()];

        let frame = TerrainFrame::record_with_policy(&floored, &drawn, [5.0, 5.0], 0, true, None, Floorless::Resident);
        let floorless = next_floorless_ground(false, &frame, false, true, false);
        assert!(!floorless);

        // Even if focus moves onto an unfloored spot on a floored world, floorless fallback stays off.
        let off_focus = TerrainFrame::record_with_policy(&floored, &drawn, [80.0, 80.0], 0, true, None, Floorless::Resident);
        assert!(!off_focus.floorless_ground());
        assert!(!next_floorless_ground(false, &off_focus, false, false, false));
        assert!(!next_floorless_ground(false, &off_focus, false, true, false));

        assert_eq!(resolve_unit_floor(&floored, 5.0, 5.0, floorless), Some(4.5));
        assert_eq!(resolve_unit_floor(&floored, 80.0, 80.0, floorless), None);
        assert_eq!(resolve_terrain_unit_ground(&frame, 80.0, 80.0, floorless), None);
        assert_eq!(resolve_terrain_unit_ground(&frame, 80.0, 80.0, true), None);

        let on_floor = sample_unit(11, [5.0, 5.0]);
        let off_floor = sample_unit(12, [80.0, 80.0]);
        let off_key = off_floor.key().unwrap();
        let mut units = WorldUnits::default();
        units.apply(vec![WorldUnitCommand::Spawn(on_floor), WorldUnitCommand::Spawn(off_floor)], 1.0);
        let mut store = crate::map_external_units::ExternalUnits::default();
        let ground = |x: f32, z: f32| resolve_unit_floor(&floored, x, z, floorless);
        let stage = units.stage(1.0, &|_, _| KindReady::Ready, &ground, &mut store);
        assert_eq!(stage.drawn, 1);
        assert_eq!(stage.held.get(&UnitHeld::NoGround), Some(&1));
        assert_eq!(units.units(&ground).len(), 1);
        assert!(units.pose_any(off_key, 1.0, &ground).is_none());
    }

    #[test]
    fn model_only_world_with_partial_floor_models_keeps_floorless_fallback_until_primary_floor_arrives() {
        let mut model_only = FloorMap::default();
        model_only.fields.insert("floormodel:0".into(), flat_field(10.0, 10.0, 20.0, 2.5));
        let drawn = ["0-0".to_owned()];

        let on_prop = TerrainFrame::record_with_policy(&model_only, &drawn, [15.0, 15.0], 0, true, None, Floorless::Resident);
        assert!(on_prop.resident());
        assert!(on_prop.floorless_ground());
        let floorless = next_floorless_ground(false, &on_prop, !model_only.has_primary_floors(), on_prop.primary_ground(15.0, 15.0).is_some(), false);
        assert!(floorless);
        assert!(active_floorless_ground(floorless, &model_only));

        assert_eq!(resolve_unit_floor(&model_only, 15.0, 15.0, floorless), Some(2.5));
        assert_eq!(resolve_unit_floor(&model_only, 100.0, 200.0, floorless), Some(0.0));
        assert_eq!(resolve_terrain_unit_ground(&on_prop, 15.0, 15.0, floorless), Some(2.5));
        assert_eq!(resolve_terrain_unit_ground(&on_prop, 100.0, 200.0, floorless), Some(0.0));

        let mut with_terrain = FloorMap::default();
        with_terrain.fields.insert("floormodel:0".into(), flat_field(10.0, 10.0, 20.0, 2.5));
        with_terrain.fields.insert("0_0".into(), flat_field(0.0, 0.0, 10.0, 1.0));
        assert!(!active_floorless_ground(floorless, &with_terrain));
        assert_eq!(resolve_unit_floor(&with_terrain, 100.0, 200.0, true), None);
        assert!(!next_floorless_ground(floorless, &on_prop, !with_terrain.has_primary_floors(), false, false));

        let mut with_physics = model_only;
        with_physics.fields.insert("physics:0".into(), flat_field(0.0, 0.0, 10.0, 4.0));
        assert!(!active_floorless_ground(floorless, &with_physics));
        assert_eq!(resolve_unit_floor(&with_physics, 100.0, 200.0, true), None);
        assert!(!next_floorless_ground(floorless, &on_prop, !with_physics.has_primary_floors(), false, false));
    }
}

/// `D2R_AVATAR_GROUND_LEG=0` keeps the Avatars hero on the previous leg-less step.
fn avatar_ground_leg_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_AVATAR_GROUND_LEG").map_or(true, |v| v.trim() != "0"))
}

/// pf_b test hook: D2R_CLOCK_START=<dawn1|dawn2|day|dusk1|dusk2|night>,<frac> starts the game clock at
/// that slot (as map-traversal --clock-start). Unset or unparsable: the allocated clock, as before.
fn clock_start() -> Option<(d2r_map::environment::TimeOfDay, f64)> {
    let v = std::env::var("D2R_CLOCK_START").ok()?;
    let (t, f) = v.trim().split_once(',')?;
    let r = (d2r_map::environment::TimeOfDay::parse(t.trim()).ok()?, f.trim().parse::<f64>().ok()?);
    eprintln!("pf clock start {:?} {}", r.0, r.1);
    Some(r)
}

#[derive(Debug, PartialEq, Eq)]
struct AvatarGenericClip {
    action: String,
    clip: String,
    mode: String,
    fade_state: String,
    is_sequence: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AvatarGenericClipOutcome {
    Played,
    Busy,
    Unpresented,
}

#[derive(Debug)]
enum AvatarClipTiming {
    ClassicPose(crate::attack::ClassicSpellPose),
    ActionRate(f32),
    Unscaled,
}

/// The weapon family the drawn local hero holds (None: not drawn by the other player path).
fn equipped_family(scene: &scene::Scene, hero: Option<crate::world_frame::LocalHero>) -> Option<&str> {
    let look = scene.others.as_ref()?.look(hero?.player)?;
    Some(look.1)
}

fn local_release_delay_s(
    other_timing: Option<&crate::attack::SpellTiming>,
    attack_timing: Option<&crate::attack::SpellTiming>,
) -> f32 {
    other_timing.or(attack_timing).map_or(0.0, |t| t.action_s)
}

fn should_arm_unpresented_clock(outcome: AvatarGenericClipOutcome, skill: u32, attack_on: bool) -> bool {
    outcome == AvatarGenericClipOutcome::Unpresented && attack_on && skill != u32::MAX
}

fn generic_handled_avatar_clip(handled: &other_casts::Handled, avatar_resident: bool) -> Option<bool> {
    if !avatar_resident {
        return None;
    }
    match handled {
        other_casts::Handled::Retail => None,
        other_casts::Handled::Shown(_) => Some(true),
        other_casts::Handled::Withheld(_) => Some(false),
    }
}

fn resolve_avatar_generic_clip(
    skills: &[crate::map_avatar::SkillEntry],
    row: Option<&crate::map_avatar::SkillRow>,
    skill: u32,
    generic_presented: bool,
    loaded_clip: impl Fn(&str) -> Option<String>,
) -> Option<AvatarGenericClip> {
    let entry = skills.iter().find(|s| s.id == skill);
    if entry.is_some_and(|e| e.passive) || row.is_some_and(|r| r.passive) {
        return None;
    }
    if let Some(entry) = entry
        && let Some((state, clip)) = entry.clip.as_ref()
    {
        let is_sequence = entry.sequence.is_some();
        let action = if is_sequence { crate::map_avatar::sequence_name(entry.id) } else { clip.clone() };
        let fade_state = entry.fade_state.as_deref().unwrap_or(state).to_string();
        return Some(AvatarGenericClip { action, clip: clip.clone(), mode: entry.mode.clone(), fade_state, is_sequence });
    }
    // A row without a cast mode animates only when the presenter drew something for it.
    let mode = match row.and_then(crate::map_avatar::SkillRow::action_mode) {
        Some(mode) => mode,
        None if entry.is_none() && generic_presented => "SC",
        None => return None,
    };
    let (fade_state, clip) = crate::map_avatar::generic_mode_clip(skills, mode, loaded_clip)?;
    Some(AvatarGenericClip { action: clip.clone(), clip, mode: mode.to_string(), fade_state, is_sequence: false })
}

fn select_avatar_clip_timing(
    timing: &crate::attack::SpellTiming,
    is_sequence: bool,
    clip_duration: Option<f32>,
    release_s: Option<f32>,
    action_duration: f32,
    forwarded_on: bool,
) -> AvatarClipTiming {
    let pose = if is_sequence {
        None
    } else {
        let forwarded = clip_duration.and_then(|d| crate::attack::ClassicSpellPose::forwarded(timing, d));
        forwarded.or_else(|| {
            release_s
                .zip(clip_duration)
                .and_then(|(release, d)| crate::attack::ClassicSpellPose::new(timing, release, d))
        })
    };
    if let Some(pose) = pose {
        AvatarClipTiming::ClassicPose(pose)
    } else if let (Some(rate), true) = (timing.hd_rate.filter(|_| forwarded_on), is_sequence) {
        AvatarClipTiming::ActionRate(rate)
    } else if action_duration.is_finite() && action_duration > 0.0 && timing.cycle_s > 0.0 {
        AvatarClipTiming::ActionRate(action_duration / timing.cycle_s)
    } else {
        AvatarClipTiming::Unscaled
    }
}

fn play_avatar_generic_clip(
    avatars: &mut crate::map_avatar::Avatars,
    skill: u32,
    target: [f32; 3],
    timing: Option<&crate::attack::SpellTiming>,
    generic_presented: bool,
) -> AvatarGenericClipOutcome {
    if avatars.busy() {
        return AvatarGenericClipOutcome::Busy;
    }
    let class = crate::weaponcast::weapon_class();
    let resolved = resolve_avatar_generic_clip(avatars.skills(avatars.active()), avatars.skill_row(skill), skill, generic_presented, |state| {
        crate::weaponcast::clip_for(class, state).filter(|c| avatars.active_actor().set().has_clip(c))
    });
    let Some(resolved) = resolved else {
        return AvatarGenericClipOutcome::Unpresented;
    };
    let plain = (!resolved.is_sequence).then_some(resolved.clip.as_str());
    let run = crate::runcast::decide_actor(&resolved.mode, skill, plain, avatars.active_actor());
    let actor = avatars.active_actor_mut();
    if !run || crate::map_actor::cast_face_fix_on() {
        actor.face(target);
    }
    let Ok(action_duration) = actor.play_action_as(&resolved.action, Some(&resolved.fade_state)) else {
        return AvatarGenericClipOutcome::Unpresented;
    };
    if let Some(timing) = timing {
        let duration = actor.set().duration(&resolved.clip).ok();
        match select_avatar_clip_timing(
            timing,
            resolved.is_sequence,
            duration,
            crate::runcast::release_s(&resolved.clip),
            action_duration,
            crate::attack::forwarded_on(),
        ) {
            AvatarClipTiming::ClassicPose(pose) => actor.set_classic_spell_pose(pose),
            AvatarClipTiming::ActionRate(rate) => actor.set_action_rate(rate),
            AvatarClipTiming::Unscaled => {}
        }
    }
    if run {
        crate::runcast::begin_actor(actor, &resolved.clip);
    }
    AvatarGenericClipOutcome::Played
}

#[cfg(test)]
mod generic_avatar_cast_tests {
    use super::{
        generic_event_level, generic_handled_avatar_clip, local_release_delay_s, other_casts, resolve_avatar_generic_clip,
        select_avatar_clip_timing, should_arm_unpresented_clock, AvatarClipTiming, AvatarGenericClip,
        AvatarGenericClipOutcome,
    };
    use crate::attack::SpellTiming;
    use crate::map_actor::{ActionStep, StepLength};
    use crate::map_avatar::{CastState, SkillEntry, SkillRow};

    fn entry(id: u32, mode: &str, clip: Option<(&str, &str)>, fade_state: Option<&str>, sequence: bool, passive: bool) -> SkillEntry {
        SkillEntry {
            id,
            name: format!("Skill {id}"),
            class: "sor".into(),
            icon: None,
            passive,
            mode: mode.into(),
            clip: clip.map(|(st, c)| (st.into(), c.into())),
            fade_state: fade_state.map(str::to_string),
            sequence: sequence.then(|| vec![ActionStep { clip: "stf_cast".into(), length: StepLength::Plays(1), state: None }]),
            cast: CastState::NotStarted,
            note: Vec::new(),
        }
    }

    fn timing(hd_rate: Option<f32>) -> SpellTiming {
        SpellTiming {
            action_ticks: 6,
            cycle_ticks: 12,
            action_s: 0.24,
            cycle_s: 0.48,
            source: "test".into(),
            hd_rate,
        }
    }

    #[test]
    fn generic_handled_skips_retail_withheld_only_when_avatar_resident() {
        let presented = other_casts::Handled::Shown(Some("generic presenter: skill 51 Custom 3 units".into()));
        let withheld = other_casts::Handled::Withheld(Some("906 cast WITHHELD (skill 51: unported)".into()));
        let silent = other_casts::Handled::Withheld(None);
        let no_missile = other_casts::Handled::Shown(None);

        assert_eq!(generic_handled_avatar_clip(&other_casts::Handled::Retail, true), None);
        assert_eq!(generic_handled_avatar_clip(&other_casts::Handled::Retail, false), None);
        assert_eq!(generic_handled_avatar_clip(&presented, false), None);
        assert_eq!(generic_handled_avatar_clip(&presented, true), Some(true));
        assert_eq!(generic_handled_avatar_clip(&withheld, true), Some(false));
        assert_eq!(generic_handled_avatar_clip(&silent, true), Some(false));
        assert_eq!(generic_handled_avatar_clip(&no_missile, true), Some(true), "an aura or summon without missile art still plays the cast clip");
    }

    #[test]
    fn arms_unpresented_clock_only_for_unpresented_non_probe_casts() {
        assert!(!should_arm_unpresented_clock(AvatarGenericClipOutcome::Played, 51, true));
        assert!(!should_arm_unpresented_clock(AvatarGenericClipOutcome::Busy, 51, true));
        assert!(should_arm_unpresented_clock(AvatarGenericClipOutcome::Unpresented, 51, true));
        assert!(!should_arm_unpresented_clock(AvatarGenericClipOutcome::Unpresented, u32::MAX, true));
        assert!(!should_arm_unpresented_clock(AvatarGenericClipOutcome::Unpresented, 51, false));
    }

    #[test]
    fn sequence_actions_never_attach_classic_spell_pose_and_use_action_duration() {
        let with_rate = timing(Some(1.25));
        match select_avatar_clip_timing(&with_rate, true, Some(0.8), Some(0.3), 1.44, true) {
            AvatarClipTiming::ActionRate(rate) => assert!((rate - 1.25).abs() < 1e-6),
            other => panic!("expected forwarded rate for sequence, got {other:?}"),
        }
        match select_avatar_clip_timing(&with_rate, true, Some(0.8), Some(0.3), 1.44, false) {
            AvatarClipTiming::ActionRate(rate) => assert!((rate - 3.0).abs() < 1e-6),
            other => panic!("expected action_duration / cycle_s for sequence, got {other:?}"),
        }
        let no_rate = timing(None);
        match select_avatar_clip_timing(&no_rate, true, Some(0.8), Some(0.3), 0.96, true) {
            AvatarClipTiming::ActionRate(rate) => assert!((rate - 2.0).abs() < 1e-6),
            other => panic!("expected action_duration / cycle_s without ClassicSpellPose, got {other:?}"),
        }
        match select_avatar_clip_timing(&no_rate, false, Some(0.8), Some(0.3), 0.8, true) {
            AvatarClipTiming::ClassicPose(pose) => assert_eq!(pose.rate(), None),
            other => panic!("expected release-mapped ClassicSpellPose for plain clip, got {other:?}"),
        }
        match select_avatar_clip_timing(&with_rate, false, Some(0.8), Some(0.3), 0.8, true) {
            AvatarClipTiming::ClassicPose(pose) => assert_eq!(pose.rate(), Some(1.25)),
            other => panic!("expected forwarded ClassicSpellPose for plain clip, got {other:?}"),
        }
        match select_avatar_clip_timing(&no_rate, false, Some(0.8), None, 0.96, true) {
            AvatarClipTiming::ActionRate(rate) => assert!((rate - 2.0).abs() < 1e-6),
            other => panic!("expected action_duration / cycle_s when release is absent, got {other:?}"),
        }
        assert!(matches!(select_avatar_clip_timing(&no_rate, false, None, None, 0.0, true), AvatarClipTiming::Unscaled));
    }

    #[test]
    fn resolves_entry_sequence_passive_and_generic_fallback_clips() {
        let skills = vec![
            entry(51, "SC", Some(("State_Cast", "stf_cast")), None, false, false),
            entry(52, "SQ", Some(("State_Cast", "stf_cast")), Some("State_Skill2"), true, false),
            entry(53, "", None, None, false, true),
            entry(54, "", None, None, false, false),
        ];

        let none = |_: &str| None::<String>;
        let cast = |clip: &'static str| move |state: &str| (state == "State_Cast").then(|| clip.to_string());
        assert_eq!(
            resolve_avatar_generic_clip(&skills, None, 51, true, none),
            Some(AvatarGenericClip { action: "stf_cast".into(), clip: "stf_cast".into(), mode: "SC".into(), fade_state: "State_Cast".into(), is_sequence: false })
        );
        assert_eq!(
            resolve_avatar_generic_clip(&skills, None, 52, false, none),
            Some(AvatarGenericClip {
                action: crate::map_avatar::sequence_name(52),
                clip: "stf_cast".into(),
                mode: "SQ".into(),
                fade_state: "State_Skill2".into(),
                is_sequence: true,
            })
        );
        assert_eq!(resolve_avatar_generic_clip(&skills, None, 53, true, cast("stf_cast")), None);
        assert_eq!(resolve_avatar_generic_clip(&skills, None, 54, true, cast("stf_cast")), None);
        assert_eq!(
            resolve_avatar_generic_clip(&skills, None, 400, true, cast("1hs_cast")),
            Some(AvatarGenericClip { action: "1hs_cast".into(), clip: "1hs_cast".into(), mode: "SC".into(), fade_state: "State_Cast".into(), is_sequence: false })
        );
        assert_eq!(
            resolve_avatar_generic_clip(&skills, None, 400, true, none),
            Some(AvatarGenericClip { action: "stf_cast".into(), clip: "stf_cast".into(), mode: "SC".into(), fade_state: "State_Cast".into(), is_sequence: false })
        );
        assert_eq!(resolve_avatar_generic_clip(&skills, None, u32::MAX, false, cast("1hs_cast")), None);
    }

    #[test]
    fn a_skill_outside_the_avatar_list_plays_its_row_mode_even_without_effects() {
        let skills = vec![entry(51, "SC", Some(("State_Cast", "stf_cast")), None, false, false)];
        let row = |mode: &str, seqtrans: &str, passive: bool| SkillRow { mode: mode.into(), seqtrans: seqtrans.into(), passive, use_attack_rate: false };
        let loaded = |state: &str| Some(format!("clip_{state}"));
        for (mode, trans, played, state) in [("A1", "", "A1", "State_Attack1"), ("A2", "", "A2", "State_Attack2"), ("TH", "", "TH", "State_Throw"), ("SQ", "A1", "A1", "State_Attack1")] {
            for presented in [true, false] {
                let got = resolve_avatar_generic_clip(&skills, Some(&row(mode, trans, false)), 400, presented, loaded).expect("a cast clip");
                assert_eq!((got.mode.as_str(), got.fade_state.as_str()), (played, state), "{mode} presented={presented}");
                assert_eq!(got.clip, format!("clip_{state}"));
            }
        }
        assert_eq!(resolve_avatar_generic_clip(&skills, Some(&row("A1", "", true)), 400, true, loaded), None);
        assert_eq!(resolve_avatar_generic_clip(&skills, Some(&row("", "", false)), 400, false, loaded), None);
    }

    #[test]
    fn telemetry_from_frame_stats_converts_and_saturates() {
        use super::{scene, telemetry_from_frame_stats};
        use crate::world_frame::WorldFrameTelemetry;

        let stats = scene::FrameStats {
            t_stream_ms: 0.25,
            t_stage_ms: 1.4996,
            t_encode_ms: 12.3454,
            t_submit_ms: -2.0,
            gpu_ms: Some(6.789),
            model_draws: 140,
            foliage_draws: 27,
            particle_draws: 53,
            onscreen_missing: 2,
            uploads_pending: 8,
            ..scene::FrameStats::default()
        };
        let t = telemetry_from_frame_stats(&stats, 19, None);
        assert_eq!(
            t,
            WorldFrameTelemetry {
                t_stream_us: 250,
                t_stage_us: 1_500,
                t_encode_us: 12_345,
                t_submit_us: 0,
                gpu_us: Some(6_789),
                model_draws: 140,
                foliage_draws: 27,
                particle_draws: 53,
                point_lights: 19,
                onscreen_missing: 2,
                uploads_pending: 8,
                detail: None,
            }
        );

        let extreme = scene::FrameStats {
            t_stream_ms: f64::NAN,
            t_stage_ms: f64::NEG_INFINITY,
            t_encode_ms: f64::INFINITY,
            t_submit_ms: 5_000_000.0,
            gpu_ms: None,
            model_draws: usize::MAX,
            ..scene::FrameStats::default()
        };
        let t_extreme = telemetry_from_frame_stats(&extreme, usize::MAX, None);
        assert_eq!(t_extreme.t_stream_us, 0);
        assert_eq!(t_extreme.t_stage_us, 0);
        assert_eq!(t_extreme.t_encode_us, u32::MAX);
        assert_eq!(t_extreme.t_submit_us, u32::MAX);
        assert_eq!(t_extreme.gpu_us, None);
        assert_eq!(t_extreme.model_draws, u32::MAX);
        assert_eq!(t_extreme.point_lights, u32::MAX);
    }

    #[test]
    fn local_release_delay_falls_back_to_attack_timing_when_spell_timing_is_absent() {
        let spell = SpellTiming { action_s: 0.24, ..timing(None) };
        let attack = SpellTiming { action_ticks: 8, cycle_ticks: 16, action_s: 0.32, cycle_s: 0.64, ..timing(None) };
        assert!((local_release_delay_s(Some(&spell), None) - 0.24).abs() < 1e-6);
        assert!((local_release_delay_s(Some(&spell), Some(&attack)) - 0.24).abs() < 1e-6);
        assert!((local_release_delay_s(None, Some(&attack)) - 0.32).abs() < 1e-6);
        assert_eq!(local_release_delay_s(None, None), 0.0);
    }

    #[test]
    fn generic_event_level_uses_noted_level_only_for_local_events() {
        const SKILL: u32 = 90_403;
        crate::world_frame::note_local_skill_level(SKILL, None);
        assert_eq!(generic_event_level(SKILL, None), 1);
        crate::world_frame::note_local_skill_level(SKILL, Some(0));
        assert_eq!(generic_event_level(SKILL, None), 1);
        crate::world_frame::note_local_skill_level(SKILL, Some(17));
        assert_eq!(generic_event_level(SKILL, None), 17);
        assert_eq!(generic_event_level(SKILL, Some((42, [10.0, 20.0]))), 1);
        crate::world_frame::note_local_skill_level(SKILL, None);
    }
}

#[cfg(test)]
mod cosmetic_frames;
