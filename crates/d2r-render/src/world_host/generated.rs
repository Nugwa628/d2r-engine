//! Generated-world window source for the viewer (endless lane 908, `--generated`).
//!
//! The viewer's `Source` keeps its demand/LRU/floor/GPU logic; in this mode its
//! driver is `stream_source::GeneratedDriver` over a `GeneratedWorld`, and rows
//! enter the catalogue through `GeneratedWorld::add_window` ->
//! `Source::add_window` as windows are produced.
//!
//! Production is driven by camera demand: every frame the viewer names the
//! ground box it may need (look disc + ring), the window keys in it that lie in
//! the generated corridor (`generation::world::window_piece`) and are not
//! catalogued are queued nearest-first (the queue is replaced by each demand
//! snapshot, so a key the camera left is never produced), and producer threads
//! call the [`Producer`] callback, admit the bytes into the world and hand the
//! row back to the frame thread (`drain`). Windows far from the camera that are
//! neither wanted, desired nor prepared leave the catalogue when it exceeds its
//! bound, and are produced again if demanded later.
//!
//! Producers:
//! * [`runtime_producer`] (default): the 908 `WindowEngine` (pieces, floors,
//!   stamps, BMTC1101 ring packet, original terrain cache CS on the GPU through
//!   `GpuTerrainCompute`, window data) for every corridor window; its piece
//!   records also feed the scene's per-piece environment/VFX/planes.
//! * [`pinned_bridge`] (explicit test option `--generated-producer bridge`,
//!   never a fallback): the produced bytes of the 8 pinned native-host17
//!   region-5 windows read from disk, `None` for every other key.
use d2r_map::generation::stream_source::{GeneratedWorld, StreamPacket, WindowKey, runtime_grass_input_label};
use d2r_map::generation::hybrid::{Cell, RenderFrame, Runtime};
use d2r_map::generation::window_producer::{EngineConfig, ProducerInputs, TerrainCompute, WindowEngine, WindowOutcome};
use d2r_map::generation::window_producer::opening::PlanCoverage;
use d2r_map::generation::world::{Corridor, WINDOW_TILES, WorldConfig, select_piece, window_piece};
use crate::map_pieces::PieceSource;
use crate::terrain_cache_compute::GpuTerrainCompute;
use super::plan_engines::{ENGINE, HYBRID_ENGINES, HybridEngines, hybrid_engine, plan_engine};
pub use super::plan_engines::window_biome;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub type Any = Box<dyn std::error::Error>;
type GeneratedWindow = d2r_map::generation::stream_source::GeneratedWindow<StreamPacket>;

/// Producer callback: the five original renderer roles of window `key`, or
/// `Ok(None)` when this producer cannot supply that window. Called from
/// producer threads; must be deterministic and thread safe.
pub type Producer = Arc<dyn Fn(WindowKey) -> Result<Option<GeneratedWindow>, String> + Send + Sync>;

/// HD units per tile (window bounds are tiles * 10).
const HD_PER_TILE: i64 = 10;
/// Retry policy for failed windows (scheduling only; a retry produces the same bytes).
const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(2);
const MAX_ATTEMPTS: u32 = 5;
/// At most this many windows queued or in
/// flight, including produced results not yet drained into the catalogue. Their store payloads are
/// held until the catalogue sees them (store release keeps uncatalogued windows), so an unbounded
/// queue let campwalk3101d produce the whole plan at once (about 20 windows drained in one frame;
/// heap peak 21.2 GiB, commit 28.0 GiB). Nearest-first order is kept. `D2R_PRODUCE_AHEAD=N` overrides.
/// A1 (memory Stage A, AUTHORED): 8 -> 2; each produced window holds about 1.1 GiB of
/// transient production memory until the catalogue takes it.
pub const PRODUCE_AHEAD_MAX: usize = 2;
/// Current draw work this close to arrival precedes work on the staged basis.
pub const HYBRID_CURRENT_RUNWAY_MS: u64 = 4_500;
fn produce_ahead() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        let n = std::env::var("D2R_PRODUCE_AHEAD").ok().and_then(|v| v.parse().ok()).unwrap_or(PRODUCE_AHEAD_MAX).max(1);
        println!("906 produce-ahead (AUTHORED host limit): at most {n} windows queued or in flight before the catalogue takes them");
        n
    })
}
/// arrow B: producer queue rank of a window under a moving demand. `sweep` = ms until the swept
/// footprint box reaches it (None: never in the area), `d` = distance to the demand centre, `onscreen`
/// = the draw test (None: not given). A window already in the footprint box (sweep 0) that fails the
/// draw test ranks after every swept window and before the never-reached ones.
fn producer_rank(sweep: Option<u64>, d: u64, onscreen: Option<bool>) -> u64 {
    match (sweep, onscreen) {
        (Some(0), Some(false)) => crate::map_viewer::offscreen_rank(d),
        (Some(t), _) => t,
        (None, _) => 10_000_000 + d,
    }
}
/// Producer queue rank of a window under a standing demand (no motion). `d` = HD from the demand
/// area's centre, `onscreen` = the draw test, `hero` = HD from the hero's ground point to the window. With both
/// given, the windows on screen go first, nearest to the hero first, and the off-screen corners of the footprint
/// after them. Run r29 barbDt (Cold Plains waypoint arrival): the centre of the footprint lies far ahead of the
/// hero in the on-foot view, so the window under the hero was the 12th produced, 2.5 s after the travel.
/// A window of the demand that is on screen (the viewer's draw test) and still to come: not in the
/// catalogue, not outside the map, its production not given up. Without a draw test nothing is counted.
fn onscreen_awaited(unproducible: bool, gave_up: bool, in_catalogue: bool, onscreen: Option<bool>) -> bool {
    onscreen == Some(true) && !unproducible && !gave_up && !in_catalogue
}
fn standing_rank(d: u64, onscreen: Option<bool>, hero: Option<u64>) -> u64 {
    match (onscreen, hero) {
        (Some(true), Some(near)) => near,
        (Some(false), Some(_)) => crate::map_viewer::offscreen_rank(d),
        _ => d,
    }
}
pub enum CameraDemand<'a> {
    Draw(&'a dyn Fn(&[f32; 4]) -> bool),
    /// The draw test and the hero's ground point (HD), see [`standing_rank`].
    DrawNear(&'a dyn Fn(&[f32; 4]) -> bool, [f32; 2]),
    HybridArrival(&'a dyn Fn(&[f32; 4]) -> Option<u64>),
}

#[derive(Default)]
enum HybridLaunch {
    #[default]
    Unset,
    Near([f32; 2]),
    Complete,
}

/// Demand box bound in windows per axis (guards against a huge look box).
const MAX_SPAN_WINDOWS: i64 = 64;
/// Stage names of [`STAGES`] samples (ms): producer stages, then admission.
pub const STAGE_NAMES: [&str; 12] = ["hood", "floors", "stamps", "packet", "serialize", "compute", "bank", "foliage", "grass", "label", "total", "add"];
/// Per-window producer stage timings handed from the runtime producer callback to
/// `produce` (scheduling facts for the receipt; never part of a window's bytes).
static STAGES: OnceLock<Mutex<BTreeMap<WindowKey, [f64; 11]>>> = OnceLock::new();
/// The runtime producer's compute pool (stats for the receipt).
/// prep B12 W4: start-up laps of the generated source (name, instant), in order.
static START_LAPS: Mutex<Vec<(&'static str, Instant)>> = Mutex::new(Vec::new());
/// prep B12 W4: records start-up lap `name` now.
pub fn lap(name: &'static str) {
    if let Ok(mut l) = START_LAPS.lock() {
        l.push((name, Instant::now()));
    }
}
/// prep B12 W4: the laps so far as [[name, ms after the first lap], ...] and the first instant.
pub fn laps() -> (Value, Option<Instant>) {
    let l = START_LAPS.lock().map(|l| l.clone()).unwrap_or_default();
    let first = l.first().map(|x| x.1);
    let v = l.iter().map(|(n, t)| json!([n, first.map_or(0., |f| (t.duration_since(f).as_secs_f64() * 1e4).round() / 10.)])).collect::<Vec<_>>();
    (json!(v), first)
}
/// Whether a plan engine is set: a world is open, or a closed one was not forgotten ([`close_plan`]).
pub fn plan_open() -> bool {
    plan_engine().is_some()
}
/// world (monster) level lifecycle: forgets the plan of a closed world (engine, play start, level list,
/// plan extent, ramp and gate state, per-window seed parts, stage times and start-up laps) so the host can open the
/// next confirmed level in the same process. Call after the source shut down. The plan root, the lazy compute pool
/// and the window extent stay process-wide, so the next level must use the same root and extent
/// (`world_frame::level_change` refuses others). Refused for a hybrid world (chart route reset UNRESOLVED).
pub fn close_plan() -> Result<(), String> {
    if HYBRID_ENGINES.get().is_some() {
        return Err("world: a hybrid world has no close (chart route reset UNRESOLVED)".into());
    }
    if let Some((job, _)) = GATE_JOB.lock().unwrap_or_else(|p| p.into_inner()).take() {
        let _ = job.join();
    }
    *ENGINE.write().unwrap_or_else(|p| p.into_inner()) = None;
    *PLAY_START.lock().unwrap_or_else(|p| p.into_inner()) = None;
    *PLAN_LEVELS.lock().unwrap_or_else(|p| p.into_inner()) = None;
    *CACHED_COLLISION.lock().unwrap_or_else(|p| p.into_inner()) = None;
    NEAR_SET_DONE.store(false, std::sync::atomic::Ordering::Release);
    SEED_PARTS.lock().unwrap_or_else(|p| p.into_inner()).clear();
    if let Some(s) = STAGES.get() {
        s.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }
    START_LAPS.lock().unwrap_or_else(|p| p.into_inner()).clear();
    d2r_map::generation::world::clear_plan_tiles();
    Ok(())
}

fn runtime_of(engine: &WindowEngine) -> Option<&Arc<Runtime>> {
    use d2r_map::generation::window_producer::PieceProvider;
    match &engine.inputs().pieces {
        PieceProvider::Hybrid(runtime) => Some(runtime),
        _ => None,
    }
}

fn hybrid_active_cell(cell: Cell) -> bool {
    HYBRID_ENGINES.get().and_then(|route| route.lock().ok()).is_none_or(|route|
        route.overlay.as_ref().is_none_or(|(_, cells)| !cells.contains(&cell)))
}

pub fn hybrid_stage(frame: RenderFrame, cells: BTreeSet<Cell>) {
    let mut route = HYBRID_ENGINES.get().unwrap().lock().unwrap();
    assert!(route.overlay.is_none());
    let engine = route.active.with_hybrid_frame(frame).expect("hybrid engine");
    route.overlay = Some((Arc::new(engine), cells));
}

pub fn hybrid_switch(outgoing: BTreeSet<Cell>) {
    let mut route = HYBRID_ENGINES.get().unwrap().lock().unwrap();
    let (next, _) = route.overlay.take().expect("destination chart staged");
    let old = std::mem::replace(&mut route.active, next);
    route.overlay = Some((old, outgoing));
}

pub fn hybrid_drop_overlay() {
    HYBRID_ENGINES.get().unwrap().lock().unwrap().overlay = None;
}
/// arrow joined plans (`--level a+b`): the play start (HD) = the centre of the first level.
/// world level lifecycle: one value per open world (the first set wins, as with the earlier OnceLock), cleared
/// by [`close_plan`].
static PLAY_START: Mutex<Option<[f32; 2]>> = Mutex::new(None);
fn play_start_get() -> Option<[f32; 2]> {
    *PLAY_START.lock().unwrap_or_else(|p| p.into_inner())
}
fn play_start_set(start: [f32; 2]) {
    PLAY_START.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert(start);
}
/// arrow joined plans: (name, [offset x, offset z, size x, size z]) in tiles per level.
/// world level lifecycle: callers borrow the list for the process (`&'static`), so each open world's list is
/// leaked once (a few short level names per opened world); the first set wins (as with the earlier OnceLock) and
/// [`close_plan`] forgets it.
static PLAN_LEVELS: Mutex<Option<&'static [(String, [i64; 4])]>> = Mutex::new(None);
fn plan_levels_set(levels: Vec<(String, [i64; 4])>) {
    let mut l = PLAN_LEVELS.lock().unwrap_or_else(|p| p.into_inner());
    if l.is_none() {
        *l = Some(Vec::leak(levels));
    }
}
/// The confirmed hero's
/// act HD point when the client opens a world (`set_arrival`, the client's `Prime::focus`). A joined plan's
/// play start is its FIRST level's start (the Rogue Encampment for plan 1+2+3+4+17), so a waypoint arrival in the Cold
/// Plains ranked its seed windows around the camp, 1250 HD away from the hero, who then ran over undrawn ground until
/// the ramp reached him (live run: 5 seed windows 80-16..96-32, hero at plan HD [736, 1496]). The seed windows
/// are ranked around the arrival instead when it lies inside a level of the plan; the ring anchor keeps the play start.
/// `D2R_SEED_AT_ARRIVAL=0`: the play start, as before.
static ARRIVAL: Mutex<Option<[f32; 2]>> = Mutex::new(None);

/// The confirmed hero's act HD point for the next open (None: unknown).
pub fn set_arrival(act_hd: Option<[f32; 2]>) {
    *ARRIVAL.lock().unwrap_or_else(|p| p.into_inner()) = act_hd;
}

/// The arrival in plan HD when it lies inside a level of the open plan (see [`set_arrival`]).
pub(super) fn arrival_near(plan_origin_tiles: [i32; 2]) -> Option<[f32; 2]> {
    if std::env::var("D2R_SEED_AT_ARRIVAL").is_ok_and(|v| v.trim() == "0") {
        return None;
    }
    let act_hd = (*ARRIVAL.lock().unwrap_or_else(|p| p.into_inner()))?;
    let local = crate::object_pick::actors::act_to_plan_hd(act_hd, plan_origin_tiles);
    inside_levels(local, plan_levels()).then_some(local)
}

/// The map tile of plan HD point `p`.
pub(super) fn tile_of(p: [f32; 2]) -> [i64; 2] {
    p.map(|v| (v / HD_PER_TILE as f32).floor() as i64)
}

/// Whether plan HD point `p` lies in one of `levels` ((name, [offset x, offset z, size x, size z]) in tiles).
fn inside_levels(p: [f32; 2], levels: &[(String, [i64; 4])]) -> bool {
    let t = tile_of(p);
    levels.iter().any(|(_, [x, z, w, h])| (*x..x + w).contains(&t[0]) && (*z..z + h).contains(&t[1]))
}

/// The repo root of the runtime producer (objects.txt for the plan grid).
static PLAN_ROOT: OnceLock<PathBuf> = OnceLock::new();
pub fn plan_levels() -> &'static [(String, [i64; 4])] {
    PLAN_LEVELS.lock().unwrap_or_else(|p| p.into_inner()).unwrap_or(&[])
}
/// `f` on the running placement plan (overlay map rooms and cells); None
/// without a runtime producer running a plan.
pub fn with_plan<T>(f: impl FnOnce(&d2r_map::placement::MapPlan) -> T) -> Option<T> {
    match &plan_engine()?.inputs().pieces {
        d2r_map::generation::window_producer::PieceProvider::Plan(p) => Some(f(&p.plan)),
        _ => None,
    }
}

/// arrow play layer: the plan's original static collision (engine piece 0,
/// `WindowEngine::piece_gate`; BMCOL grid with origin world (0,0)) and the plan
/// centre (HD). Errors without a runtime producer running a placement plan.
pub fn plan_collision() -> Result<(d2r_game::walkability::CollisionGrid, [f32; 2]), Any> {
    let (grid, start, _) = plan_collision_with_evidence()?;
    Ok((grid, start))
}

static CACHED_COLLISION: Mutex<Option<Arc<d2r_game::walkability::CollisionGrid>>> = Mutex::new(None);

/// Returns the most recently built static+object collision grid for the active placement plan, if ready.
pub fn cached_plan_collision() -> Option<Arc<d2r_game::walkability::CollisionGrid>> {
    CACHED_COLLISION.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

type CollisionLoad = (d2r_game::walkability::CollisionGrid, [f32; 2], Option<super::walk_grid_observation::GridEvidence>);

fn plan_collision_with_evidence() -> Result<CollisionLoad, Any> {
    let e = plan_engine().ok_or("--play needs the runtime producer")?;
    if hybrid_runtime().is_some() {
        let start = plan_start().ok_or("hybrid start position is unavailable")?;
        return Ok((hybrid_collision(hybrid_cell(start))?.0, start, None));
    }
    let d2r_map::generation::window_producer::PieceProvider::Plan(p) = &e.inputs().pieces else {
        return Err("--play needs --plan or --piece".into());
    };
    let bytes = match e.opening_collision()? {
        Some(opening) => opening.gate().to_bmcol(),
        None => {
            let gate = e.piece_gate(0)?;
            if gate.origin != [0, 0] {
                return Err(format!("plan collision origin {:?} (expected [0,0])", gate.origin).into());
            }
            gate.to_bmcol()
        }
    };
    let mut grid = d2r_game::walkability::CollisionGrid::from_bmcol(&bytes).map_err(|x| format!("{x:?}"))?;
    // DS1 preset objects and wild substitution objects block their
    // objects.txt footprint (SOURCE spawn rule, mode 0; D2R_OBJECT_COLLISION=0 off).
    let stamp = if d2r_game::objcol::enabled() {
        let legacy = PLAN_ROOT.get().map_or_else(|| PathBuf::from(".local/extracted"), |r| r.join(".local/extracted"));
        let read = |rel: &str| d2r_assets::gamefiles::read_under(&legacy, rel).map_err(|e| format!("{rel}: {e}"));
        let presets = p.plan.preset_units.iter().filter(|u| u.unit_type == 2).filter_map(|u| u.objects_record.map(|r| (r, u.subtile)));
        let o = d2r_map::generation::world::ORIGIN_TILE;
        let wild = p.plan.wild.units.iter().filter(|u| u.unit_type == 2).map(|u| (u.id, [(u.room[0] as i64 - o[0]) * 5 + u.subtile[0] as i64, (u.room[1] as i64 - o[1]) * 5 + u.subtile[1] as i64]));
        match read("data/global/excel/objects.txt").and_then(|ob| Ok((ob, read("data/global/excel/objpreset.txt")?))).and_then(|(ob, op)| d2r_game::objcol::stamp_plan_objects(&mut grid, &ob, &op, p.plan.act as u32, presets, wild)) {
            Ok((r, w)) => {
                println!(
                    "906 objcol objects: presets {} blocking ({} doors), {} passable, {} unknown, {} cells; wild {} blocking, {} passable, {} unknown, {} cells (D2R_OBJECT_COLLISION=0 off)",
                    r.blocked, r.doors, r.passable, r.unknown, r.cells, w.blocked, w.passable, w.unknown, w.cells
                );
                "applied"
            }
            Err(e) => {
                println!("906 objcol WITHHELD: {e}; grid without object footprints");
                "withheld"
            }
        }
    } else { "disabled" };
    let evidence = super::walk_grid_observation::enabled().then(|| {
        super::walk_grid_observation::GridEvidence::new(bytes, &grid, stamp, d2r_map::generation::collision::agreed_cells_on())
    });
    *CACHED_COLLISION.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::new(grid.clone()));
    Ok((grid, play_start_get().unwrap_or([p.tiles[0] as f32 * 5., p.tiles[1] as f32 * 5.]), evidence))
}
/// gate1177 (pretrans, ranked list row 4): `plan_collision` on its own thread, started once the engine exists
/// (`start_plan_collision`, after `runtime_producer`), so the collision gate runs beside the piece 0 assembly,
/// the neighbourhood and the seed windows' start instead of after them. `plan_collision_joined` takes its result
/// where `plan_collision` ran before (same grid, same centre). `D2R_GATE_EARLY1177=0`: no thread, `plan_collision` in
/// place, and the engine gate waits for the whole piece, as before.
type GateJob = std::thread::JoinHandle<(Result<CollisionLoad, String>, f64)>;
static GATE_JOB: std::sync::Mutex<Option<(GateJob, Instant)>> = std::sync::Mutex::new(None);

pub fn start_plan_collision() {
    use d2r_map::generation::window_producer::{gate_early, GATE_EARLY_ENV};
    if !plan_open() || !gate_early(std::env::var(GATE_EARLY_ENV).ok().as_deref()) {
        return;
    }
    if let Err(e) = start_collision_job() {
        println!("906 gate1177: thread refused ({e}); plan collision in place");
    }
}

/// A connected maker uses this same plan job without the standalone viewer's startup switch.
pub(super) fn start_collision_job() -> std::io::Result<()> {
    let mut slot = GATE_JOB.lock().unwrap_or_else(|p| p.into_inner());
    if slot.is_none() {
        let job = std::thread::Builder::new().name("906 plan collision (gate1177)".into()).spawn(|| {
            let t = Instant::now();
            (plan_collision_with_evidence().map_err(|e| e.to_string()), t.elapsed().as_secs_f64())
        })?;
        *slot = Some((job, Instant::now()));
        println!("906 gate1177: plan collision started on a worker");
    }
    Ok(())
}

pub(super) fn try_plan_collision() -> Option<Result<CollisionLoad, String>> {
    let mut slot = GATE_JOB.lock().unwrap_or_else(|p| p.into_inner());
    if !slot.as_ref().is_some_and(|(job, _)| job.is_finished()) {
        return None;
    }
    let job = slot.take();
    drop(slot);
    job.map(|(job, at)| joined_collision(job, at))
}

pub fn plan_collision_joined() -> Result<(d2r_game::walkability::CollisionGrid, [f32; 2]), Any> {
    let (grid, start, _) = plan_collision_joined_with_evidence()?;
    Ok((grid, start))
}

pub(super) fn plan_collision_joined_with_evidence() -> Result<CollisionLoad, Any> {
    let job = GATE_JOB.lock().unwrap_or_else(|p| p.into_inner()).take();
    let Some((j, at)) = job else { return plan_collision_with_evidence() };
    Ok(joined_collision(j, at)?)
}

fn joined_collision(j: GateJob, at: Instant) -> Result<CollisionLoad, String> {
    let waited = Instant::now();
    let (r, own) = j.join().map_err(|_| "plan collision worker panicked".to_string())?;
    println!("906 gate1177: plan collision {own:.2} s on its thread, joined {:.2} s after it began (waited {:.2} s)", at.elapsed().as_secs_f64(), waited.elapsed().as_secs_f64());
    r
}

/// The plan's DS1 object layer (coldplains `MapPlan::preset_units`; empty
/// without a runtime producer running a placement plan).
pub fn plan_preset_units() -> Vec<d2r_map::placement::PresetUnit> {
    with_plan(|plan| {
        let connected = crate::host_kind::world_active();
        plan.preset_units.iter().filter(|u| !live_summit_object(connected, plan.level, u.objects_record)).cloned().collect()
    }).unwrap_or_default()
}

// A static model claims the server key and bypasses the live object's per-part mode clocks.
// Collision and automap still read the complete plan. The viewer keeps its preset models.
fn live_summit_object(connected: bool, level: u16, record: Option<i32>) -> bool {
    connected && level == 137 && matches!(record, Some(583..=586))
}
// The engine lock also protects the serial. Closing clears only the engine.
// A completed region cache can outlive every reference to its original engine.
struct PlanSlot<'a, T> {
    serial: std::sync::atomic::AtomicUsize,
    engine: &'a std::sync::RwLock<Option<Arc<T>>>,
}

impl<'a, T> PlanSlot<'a, T> {
    const fn new(engine: &'a std::sync::RwLock<Option<Arc<T>>>) -> Self {
        Self { engine, serial: std::sync::atomic::AtomicUsize::new(0) }
    }

    fn install(&self, engine: &Arc<T>) {
        use std::sync::atomic::Ordering::Relaxed;
        self.engine.write().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(|| {
            let next = self.serial.load(Relaxed).checked_add(1).expect("plan identity exhausted");
            self.serial.store(next, Relaxed);
            engine.clone()
        });
    }

    fn snapshot(&self) -> Option<(usize, Arc<T>)> {
        let slot = self.engine.read().unwrap_or_else(|p| p.into_inner());
        slot.as_ref().map(|e| (self.serial.load(std::sync::atomic::Ordering::Relaxed), e.clone()))
    }

    fn publish<R>(&self, state: &mut Option<(usize, Option<R>)>, id: usize, regions: R) {
        let slot = self.engine.read().unwrap_or_else(|p| p.into_inner());
        if slot.is_some() && self.serial.load(std::sync::atomic::Ordering::Relaxed) == id
            && state.as_ref().is_some_and(|(pid, _)| *pid == id)
        {
            *state = Some((id, Some(regions)));
        }
    }
}

static OPEN_PLAN: PlanSlot<'static, WindowEngine> = PlanSlot::new(&ENGINE);

/// Identity of the open plan (0: none). A host that opens several levels in one run
/// (the connected client) keys its per-plan caches with it.
pub fn plan_id() -> usize {
    OPEN_PLAN.snapshot().map_or(0, |(id, _)| id)
}
/// The open plan's classic Wall2 wall tiles and logical regions (piece 0 layout, plan-local tiles).
/// Built once per plan on a worker thread; `None` until it is ready, without a plan, or when it failed (logged once).
pub fn wall2_regions() -> Option<Arc<d2r_map::generation::wall2_regions::Wall2Regions>> {
    type Regions = Arc<d2r_map::generation::wall2_regions::Wall2Regions>;
    static STATE: Mutex<Option<(usize, Option<Regions>)>> = Mutex::new(None);
    let mut g = STATE.lock().ok()?;
    let (id, engine) = OPEN_PLAN.snapshot()?;
    if runtime_of(&engine).is_some() || hybrid_runtime().is_some() {
        return None;
    }
    if let Some((pid, r)) = g.as_ref() && *pid == id {
        return r.clone();
    }
    *g = Some((id, None));
    std::thread::Builder::new().name("wall2 regions 1208".into()).spawn(move || {
        let t = Instant::now();
        match engine.wall2_regions(0) {
            Ok(r) => {
                println!(
                    "fade wall2 regions: {} presets ({} logical), {} logical rooms, {} wall tiles in {:.0} ms (D2R_WALL2_FADE=0 off)",
                    r.presets, r.logical_presets, r.rooms(), r.wall_tiles(), t.elapsed().as_secs_f64() * 1e3
                );
                if let Ok(mut g) = STATE.lock() {
                    OPEN_PLAN.publish(&mut *g, id, Arc::new(r));
                }
            }
            Err(e) => eprintln!("fade wall2 regions UNAVAILABLE: {e}; walls stay opaque"),
        }
    }).ok()?;
    None
}

/// Bestiary stage: use the same placed model transform as the window renderer.
pub fn plan_model_place(model: &str) -> Result<(String, u32, [[f64; 4]; 4]), Any> {
    let e = plan_engine().ok_or("stage placement needs the runtime producer")?;
    let (_, entity, visible, world) = model_place_in(&e, model)?;
    Ok((entity, visible, world))
}

pub fn model_place_in(e: &WindowEngine, model: &str) -> Result<([i32; 2], String, u32, [[f64; 4]; 4]), Any> {
    let d2r_map::generation::window_producer::PieceProvider::Plan(p) = &e.inputs().pieces else {
        return Err("stage placement needs a plan".into());
    };
    let hood = e.neighbourhood(0).map_err(|x| x.to_string())?;
    let scene = hood.scene.as_ref().map_err(|x| x.clone())?;
    let keys = (0..p.tiles[1]).step_by(16).flat_map(|z| (0..p.tiles[0]).step_by(16).map(move |x| [x as i32, z as i32]));
    let mut places = keys.flat_map(|key| scene.owned(key).map(move |place| (key, place)))
        .filter(|(_, place)| place.model.as_ref() == model && place.visible & 1 != 0);
    let (key, place) = places.next().ok_or_else(|| format!("stage model {model} is absent from the plan"))?;
    if places.next().is_some() {
        return Err(format!("stage model {model} has multiple visible placements").into());
    }
    Ok((key, place.entity.to_string(), place.visible, place.world))
}
/// pf test driver (`D2R_BRIDGE_TOUR=1`, a3-water-bridge-end): plan-local HD XZ origins of every resident
/// Act III bridge piece (`act3_jungle_bridges/`, `act3_docktown_bridge/`), keyed `bridge:<model>@<x>,<z>`, so the
/// gate route's roof tour can walk onto bridge ends whose position follows the game's map seed. Default off.
pub(super) fn bridge_points() -> Vec<(String, [f32; 2])> {
    let Some(e) = plan_engine() else { return Vec::new() };
    let Ok(hood) = e.neighbourhood(0) else { return Vec::new() };
    let Ok(scene) = hood.scene.as_ref() else { return Vec::new() };
    let mut out = Vec::new();
    for [x, z] in scene.owner_windows() {
        for p in scene.owned([x as i32, z as i32]) {
            let m: &str = p.model.as_ref();
            if m.contains("act3_jungle_bridges/") || m.contains("act3_docktown_bridge/") {
                let c = [p.world[3][0] as f32, p.world[3][2] as f32];
                out.push((format!("bridge:{m}@{:.0},{:.0}", c[0], c[1]), c));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

/// Every plan placement whose model binds the forward `technique` (WaterMaterial; Glass later).
pub fn forward_places(technique: &str) -> Result<Vec<d2r_map::generation::window_packets::water_materials::ForwardPlace>, Any> {
    let e = plan_engine().ok_or("forward places need the runtime producer")?;
    forward_places_in(&e, technique)
}

pub fn forward_places_in(e: &WindowEngine, technique: &str) -> Result<Vec<d2r_map::generation::window_packets::water_materials::ForwardPlace>, Any> {
    let d2r_map::generation::window_producer::PieceProvider::Plan(p) = &e.inputs().pieces else {
        return Err("forward places need a plan".into());
    };
    let hood = e.neighbourhood(0).map_err(|x| x.to_string())?;
    let scene = hood.scene.as_ref().map_err(|x| x.clone())?;
    // Act III Kurast Docks water missing at end of bridge:
    // presets like `docktown3.json` place water meshes at negative local X/Z offsets (e.g. `docktown3_01` at
    // `[-1.4, 0, 6562.1]` -> owner `[-16, 656]` and `docktown3_02` at `[-651.4, 0, 6558.6]` -> owner `[-80, 656]`).
    // Querying `scene.owner_windows()` covers every resident placement window (including negative X/Z) instead of
    // truncating to `(0..p.tiles)`. Off switch: `D2R_WATER_ALL_OWNER_WINDOWS=0`.
    let keys: Vec<[i32; 2]> = if std::env::var_os("D2R_WATER_ALL_OWNER_WINDOWS").is_none_or(|v| v != "0") {
        let mut all: Vec<[i32; 2]> = scene.owner_windows().into_iter().map(|[x, z]| [x as i32, z as i32]).collect();
        all.sort_by_key(|&[x, z]| (z, x));
        all
    } else {
        (0..p.tiles[1]).step_by(16).flat_map(|z| (0..p.tiles[0]).step_by(16).map(move |x| [x as i32, z as i32])).collect()
    };
    Ok(d2r_map::generation::window_packets::water_materials::forward_places(scene, keys, technique))
}

/// The compact Bestiary uses the same compute device as the world.
pub fn terrain_compute() -> Result<Arc<dyn d2r_map::generation::window_producer::TerrainCompute>, String> {
    current_compute().map(|compute| compute as _)
        .ok_or_else(|| "Chaos preview needs the terrain compute service".to_owned())
}

// world: was #[cfg(test)] in the viewer; the viewer's bestiary_view tests call it across the crate boundary,
// where the engine's cfg(test) is off, so it is built (unused) in every engine build.
pub fn chaos_engine_with_compute(
    root: &Path,
    compute: Arc<dyn d2r_map::generation::window_producer::TerrainCompute>,
) -> Result<WindowEngine, Any> {
    use d2r_map::generation::seed_world::{PlanOptions, SeedGenerator, level_ref};
    let inputs = ProducerInputs::from_window_sources(root, WorldConfig::default(), compute).map_err(|e| e.to_string())?;
    let level = level_ref(crate::world_host::rof::CHAOS_LEVEL).ok_or("no Chaos Sanctuary level ID")?;
    let options = PlanOptions { variation: d2r_map::generation::window_producer::variation_factory(inputs.source.clone()) };
    let plan = SeedGenerator::open(root).map_err(|e| e.to_string())?.act1_level_plan(
        d2r_map::generation::seed_pairing::UserSeed::CommandLine(crate::world_host::rof::DEFAULT_SEED),
        0, level, &options,
    ).map_err(|e| e.to_string())?.plan;
    let inputs = inputs.with_plan(plan).map_err(|e| e.to_string())?;
    Ok(WindowEngine::new(inputs, EngineConfig::default()))
}
/// The play start of the plan (HD): the first level's centre of a joined plan, else the plan centre.
pub fn plan_start() -> Option<[f32; 2]> {
    if hybrid_runtime().is_some() { return play_start_get(); }
    let e = plan_engine()?;
    let d2r_map::generation::window_producer::PieceProvider::Plan(p) = &e.inputs().pieces else { return None };
    Some(play_start_get().unwrap_or([p.tiles[0] as f32 * 5., p.tiles[1] as f32 * 5.]))
}

/// Whether the single-level generator found the requested `--start-map` destination.
pub fn map_start_resolved() -> bool {
    crate::world_host::rof::start().is_some() && play_start_get().is_some()
}

fn plan_area_of(engine: &WindowEngine) -> Option<(u32, u32)> {
    if matches!(engine.inputs().pieces, d2r_map::generation::window_producer::PieceProvider::Hybrid(_)) { return Some((0, 2)); }
    let d2r_map::generation::window_producer::PieceProvider::Plan(p) = &engine.inputs().pieces else { return None };
    Some((u32::from(p.plan.act), u32::from(p.plan.level)))
}

pub fn plan_area() -> Option<(u32, u32)> {
    let engine = plan_engine()?; // `&expr?` would pin the `?` to WindowEngine (E0308); deref at the call
    plan_area_of(&engine)
}

/// Connected Act I can rank all windows from piece layout. Its existing seed workers
/// resolve the full scene on first demand, alongside device/scene construction.
pub(super) fn connected_stamped_windows(near: [f32; 2]) -> Result<(Vec<WindowKey>, Vec<WindowKey>), Any> {
    use d2r_map::generation::window_producer::PieceProvider;
    let engine = plan_engine().ok_or("connected catalogue needs the runtime producer")?;
    let PieceProvider::Plan(plan) = &engine.inputs().pieces else { return stamped_windows(near) };
    // Every act's plan, `D2R_OPENING_ALL_ACTS=0` Act I only (d2r-map `opening`).
    let act1 = plan.plan.act == 0;
    if (!act1 && !d2r_map::generation::window_producer::opening::opening_all_acts()) || hybrid_runtime().is_some() { return stamped_windows(near); }
    if act1 {
        start_plan_collision();
    }
    lap("stamped windows: start");
    let opening = engine.opening_plan()?.ok_or("joined plan opening layout unavailable")?;
    lap("piece 0 assembled with opening stamps");
    collect_plan_windows(plan.tiles, near, act1, |key| {
        opening.coverage(key).ok_or_else(|| format!("window {key} outside the opening plan").into())
    })
}

/// Every plan window a terrain stamp record touches (the producer's `stage_with` test), nearest to
/// `near` (HD) first, and the void ones (UNRESOLVED ground, skipped; logged once here).
pub fn stamped_windows(near: [f32; 2]) -> Result<(Vec<WindowKey>, Vec<WindowKey>), Any> {
    let e = plan_engine().ok_or("stamped windows need the runtime producer")?;
    if let Some(p) = hybrid_runtime() {
        let cell = hybrid_cell(near);
        let cell = if p.committed(cell)? { cell } else { p.start() };
        let [x0, z0] = cell.tile_origin()?;
        let i = cell.engine_index()?;
        let piece = e.piece(i).map_err(|err| err.to_string())?;
        let hood = e.neighbourhood(i).map_err(|err| err.to_string())?;
        let (mut stamped, mut void) = (Vec::new(), Vec::new());
        for z in (z0..z0 + 64).step_by(16) {
            for x in (x0..x0 + 64).step_by(16) {
                let key = WindowKey::new(x, z)?;
                if !p.window_ready(key)? { continue; }
                let records = hood.stamps.window_records_biomes([x, z], &piece.biomes);
                if d2r_map::generation::stamps::used_ranks(&records).is_empty() { void.push(key); }
                else { stamped.push(key); }
            }
        }
        let d = |k: &WindowKey| ((k.x as f32 + 8.) * 10. - near[0]).powi(2) + ((k.z as f32 + 8.) * 10. - near[1]).powi(2);
        stamped.sort_by(|a, b| d(a).total_cmp(&d(b)));
        return Ok((stamped, void));
    }
    let d2r_map::generation::window_producer::PieceProvider::Plan(p) = &e.inputs().pieces else {
        return Err("stamped windows need a plan".into());
    };
    lap("stamped windows: start");
    let piece = e.piece(0).map_err(|x| x.to_string())?;
    lap("piece 0 assembled (assembly, coincident placements, floors)");
    let hood = e.neighbourhood(0).map_err(|x| x.to_string())?;
    lap("neighbourhood 0 (window scene, stamp set)");
    let zero_ok = d2r_map::generation::window_producer::zero_stamp_windows(p.plan.act);
    let act1 = p.plan.act == 0;
    collect_plan_windows(p.tiles, near, act1, |key| {
        let block = hood.stamps.window_records_biomes([key.x, key.z], &piece.biomes);
        Ok(if !d2r_map::generation::stamps::used_ranks(&block).is_empty() {
            PlanCoverage::Stamped
        } else if zero_ok && act1 && !d2r_map::generation::window_producer::window_has_room_tile(key, &piece.biomes) {
            PlanCoverage::Roomless
        } else if zero_ok {
            PlanCoverage::ZeroStampRoom
        } else {
            PlanCoverage::NoStamps
        })
    })
}

fn collect_plan_windows(
    tiles: [i64; 2],
    near: [f32; 2],
    act1: bool,
    mut classify: impl FnMut(WindowKey) -> Result<PlanCoverage, Any>,
) -> Result<(Vec<WindowKey>, Vec<WindowKey>), Any> {
    let (mut stamped, mut void) = (vec![], vec![]);
    let (mut zero, mut roomless) = (vec![], vec![]);
    for z in (0..tiles[1]).step_by(16) {
        for x in (0..tiles[0]).step_by(16) {
            let k = WindowKey::new(x, z)?;
            match classify(k)? {
                PlanCoverage::Stamped => stamped.push(k),
                PlanCoverage::ZeroStampRoom => {
                    zero.push(k.to_string());
                    stamped.push(k);
                }
                PlanCoverage::Roomless => {
                    roomless.push(k.to_string());
                    void.push(k);
                }
                PlanCoverage::NoStamps => void.push(k),
            }
        }
    }
    if !zero.is_empty() {
        println!("906 rof zero-stamp windows built (STATIC: stamp count 0, no mask read; D2R_ZERO_STAMP=0 skips them{}): {}",
            if act1 { ", Act I clientmap: D2R_ZERO_STAMP_ACT1=0" } else { "" }, zero.join(" "));
    }
    if !roomless.is_empty() {
        println!("906 clientmap windows outside every level (no stamp, no room tile; nothing to draw, skipped): {}", roomless.join(" "));
    }
    let void_logged: Vec<_> = void.iter().filter(|k| !roomless.contains(&k.to_string())).collect();
    let d = |k: &WindowKey| ((k.x as f32 + 8.) * 10. - near[0]).powi(2) + ((k.z as f32 + 8.) * 10. - near[1]).powi(2);
    stamped.sort_by(|a, b| d(a).total_cmp(&d(b)));
    if !void_logged.is_empty() {
        println!("906 WINDOW VOID (UNRESOLVED, no terrain stamps; skipped): {}", void_logged.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(" "));
    }
    lap("stamped windows: end");
    Ok((stamped, void))
}
/// The first plan window (row-major) a terrain stamp record touches: the same test as the
/// window producer's `stage_with` ("no terrain stamps" when `used_ranks` is empty). Windows
/// before it stay void (UNRESOLVED, logged) and are skipped as start.
pub fn first_stamped_window() -> Result<WindowKey, Any> {
    if hybrid_runtime().is_some() {
        let start = plan_start().ok_or("hybrid start position is unavailable")?;
        return stamped_windows(start)?.0.into_iter().next()
            .ok_or_else(|| "hybrid start has no stamped window".into());
    }
    let e = plan_engine().ok_or("first stamped window needs the runtime producer")?;
    let d2r_map::generation::window_producer::PieceProvider::Plan(p) = &e.inputs().pieces else {
        return Ok(WindowKey::new(0, 0)?);
    };
    let (piece, hood) = (e.piece(0).map_err(|x| x.to_string())?, e.neighbourhood(0).map_err(|x| x.to_string())?);
    for z in (0..p.tiles[1]).step_by(16) {
        for x in (0..p.tiles[0]).step_by(16) {
            let block = hood.stamps.window_records_biomes([x, z], &piece.biomes);
            // Acts II-V plans build windows without a used stamp (the producer's gate).
            // Act I too, when the window holds a room tile of its own.
            let k = WindowKey::new(x, z)?;
            let zero = d2r_map::generation::window_producer::zero_stamp_windows(p.plan.act)
                && (p.plan.act != 0 || d2r_map::generation::window_producer::window_has_room_tile(k, &piece.biomes));
            if !d2r_map::generation::stamps::used_ranks(&block).is_empty() || zero {
                return Ok(WindowKey::new(x, z)?);
            }
            println!("906 WINDOW VOID (UNRESOLVED, skipped as start): {x}-{z}");
        }
    }
    Err("--generated: no plan window has a terrain stamp".into())
}
fn stages() -> &'static Mutex<BTreeMap<WindowKey, [f64; 11]>> {
    STAGES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

struct Queue {
    pending: VecDeque<WindowKey>,
    inflight: BTreeSet<WindowKey>,
    stopping: bool,
    /// Generated rows held by the catalogue (set by the frame thread).
    held: usize,
    /// Hybrid rows reserve their catalogue seat even while their payloads are released.
    catalogued: Option<BTreeSet<WindowKey>>,
    /// Production gate: a window starts only while held + in flight < cap (bounds
    /// memory: every catalogued window holds its content, a prepared one also its packets).
    cap: usize,
    /// Catalogued windows on their way to the binder (CPU copies, not yet bound;
    /// set by the frame thread) and the bind-rate bound on them plus the in-flight productions
    /// (usize::MAX = off). A window starts only while unbound + in flight < bind_cap.
    unbound: usize,
    bind_cap: usize,
    /// ramp: productions in flight from the start until the near set is bound (usize::MAX = off),
    /// except windows of the start set while priming (`start`).
    ramp_cap: usize,
    /// ramp: the priming start set (empty after the first frame).
    start: BTreeSet<WindowKey>,
}
impl Queue {
    fn room(&self) -> bool {
        self.held + self.inflight.len() < self.cap && self.unbound + self.inflight.len() < self.bind_cap
    }
    /// ramp: room for `k`: the catalogue and bind-rate bounds, and the ramp bound unless `k` is
    /// a start-set window while priming (the start set keeps every producer thread).
    fn room_for(&self, k: &WindowKey) -> bool {
        self.room() && self.has_catalogue_seat(k) && (self.inflight.len() < self.ramp_cap || self.start.contains(k))
    }

    fn has_catalogue_seat(&self, key: &WindowKey) -> bool {
        self.catalogued.as_ref().is_none_or(|rows| {
            if rows.contains(key) { return true; }
            // The rank-ordered prefix that fits owns the available pending
            // seats. The rest wait for retirement. A popped request stays
            // charged, including while its completion waits to be drained.
            let started = self.inflight.iter().filter(|key| !rows.contains(key)).count();
            let earlier = self.pending.iter().take_while(|prior| *prior != key)
                .filter(|prior| !rows.contains(prior)).count();
            rows.len() + started + earlier < self.cap
        })
    }
}
/// ramp (AUTHORED host limit, root 2026-11-21 00:27 decision (b); measured first as census
/// D2R_RAMP_PRODUCERS): productions in flight are bounded from the start until every desired window
/// is bound in every domain (the NEAR SET BOUND line), or until [`RAMP_LIFT_SECS`] after the first
/// presented frame. Start-set windows are exempt while priming, so the start keeps both producer
/// threads. Default 1 (two producer threads); D2R_RAMP_PRODUCERS=0 = off, =n = n in flight.
pub const RAMP_PRODUCERS: usize = 1;
/// ramp (AUTHORED): the bound lifts this long after the first frame even if the near set never
/// completes (a window that never binds must not slow production for good).
pub const RAMP_LIFT_SECS: u64 = 30;
/// ramp: set by the scene once every desired window is bound in every domain.
pub static NEAR_SET_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// ramp: Some(n) productions in flight while the bound holds; None = off (D2R_RAMP_PRODUCERS=0).
pub fn ramp_producers() -> Option<usize> {
    static N: OnceLock<Option<usize>> = OnceLock::new();
    *N.get_or_init(|| {
        let n = ramp_producers_from(std::env::var("D2R_RAMP_PRODUCERS").ok().as_deref());
        match n {
            Some(n) => println!("906 ramp production bound ON (AUTHORED host limit): {n} production(s) in flight until the near set is bound (at most {RAMP_LIFT_SECS} s after the first frame); start-set windows exempt while priming; D2R_RAMP_PRODUCERS=0 off"),
            None => println!("906 ramp production bound OFF (D2R_RAMP_PRODUCERS=0)"),
        }
        n
    })
}
fn ramp_producers_from(v: Option<&str>) -> Option<usize> {
    match v.map(str::trim) {
        None | Some("") => Some(RAMP_PRODUCERS),
        Some(v) => match v.parse::<usize>() {
            Ok(0) => None,
            Ok(n) => Some(n),
            Err(_) => Some(RAMP_PRODUCERS),
        },
    }
}
/// Production and
/// admission follow the bind rate. No more windows start production while the windows already on
/// their way to the binder (catalogued, CPU copy held, not yet bound) plus the ones in production
/// reach the number of windows the binder bound in the last BIND_GATE_FRAMES frames (at least
/// BIND_GATE_FLOOR). Nearest-first order is unchanged: the gate only delays the next pop.
/// D2R_BIND_GATE=0 = off (catalogue cap only); D2R_BIND_GATE_FRAMES / D2R_BIND_GATE_FLOOR override.
pub const BIND_GATE_FRAMES: u64 = 240;
/// Two producer threads, two windows each.
pub const BIND_GATE_FLOOR: usize = 4;
/// A window unbound this many gate windows after its admission no
/// longer counts (a window that never binds must not close production for good).
pub const BIND_GATE_STUCK: u64 = 4;
/// Some((frames, floor)) when on. Off with D2R_BIND_GATE=0 and with
/// D2R_KEEP_WINDOW_PAYLOAD=1 (no payload drop = no bind count).
pub fn bind_gate() -> Option<(u64, usize)> {
    static G: OnceLock<Option<(u64, usize)>> = OnceLock::new();
    *G.get_or_init(|| {
        let env = |k: &str| std::env::var(k).ok();
        let off = env("D2R_BIND_GATE").is_some_and(|v| v.trim() == "0");
        let keep = env("D2R_KEEP_WINDOW_PAYLOAD").is_some_and(|v| v == "1");
        let frames = env("D2R_BIND_GATE_FRAMES").and_then(|v| v.trim().parse().ok()).unwrap_or(BIND_GATE_FRAMES).max(1);
        let floor = env("D2R_BIND_GATE_FLOOR").and_then(|v| v.trim().parse().ok()).unwrap_or(BIND_GATE_FLOOR).max(1);
        let g = (!off && !keep).then_some((frames, floor));
        match g {
            Some((n, f)) => println!("906 bindgate production gate ON (AUTHORED host limit): windows on their way to the binder + in production <= max({f}, windows bound in the last {n} frames); nearest-first order kept; D2R_BIND_GATE=0 off"),
            None => println!("906 bindgate production gate OFF ({})", if keep { "D2R_KEEP_WINDOW_PAYLOAD=1: no bind count" } else { "D2R_BIND_GATE=0" }),
        }
        g
    })
}
/// The bound for `binds` windows bound within the gate window.
pub fn bind_gate_cap(binds: u64, floor: usize) -> usize {
    floor.max(usize::try_from(binds).unwrap_or(usize::MAX))
}
struct Shared {
    queue: Mutex<Queue>,
    wake: Arc<Condvar>,
}
pub struct Produced {
    pub key: WindowKey,
    pub result: Result<Option<(String, Arc<Value>)>, String>,
    pub produce_ms: f64,
    pub add_ms: f64,
    /// Producer stage timings + admission ([`STAGE_NAMES`]), runtime producer only.
    pub stages: Option<[f64; 12]>,
}

pub struct Generated {
    pub world: GeneratedWorld,
    pub producer_name: String,
    shared: Arc<Shared>,
    rx: mpsc::Receiver<Produced>,
    threads: Vec<JoinHandle<()>>,
    /// Keys the producer returned `None` for (never asked again).
    pub unproducible: BTreeSet<WindowKey>,
    /// Keys whose production failed (never asked again; reported).
    pub failed: BTreeMap<WindowKey, String>,
    /// Failed attempts per key and the latest failure instant: a failure (e.g. a transient
    /// device out-of-memory) is retried after [`RETRY_AFTER`], at most [`MAX_ATTEMPTS`] times.
    pub attempts: BTreeMap<WindowKey, (u32, Instant)>,
    /// Windows of the latest demand that pass the viewer's draw test and are still to come (not in
    /// the catalogue, producible, not given up). A travel's loading screen waits for them.
    pub onscreen_awaited: std::sync::atomic::AtomicUsize,
    /// Latest demand box centre.
    pub focus: Mutex<[f32; 2]>,
    /// Latest production demand: (area [x0,z0,x1,z1] HD, footprint centre, ground velocity).
    /// Retirement keeps every window inside the area (it is what the camera reaches next).
    pub demand: Mutex<Option<([f32; 4], [f32; 2], [f32; 2])>>,
    /// While walking on hybrid terrain, the collision support around the actual player.
    player_anchor: Mutex<Option<[f32; 2]>>,
    hybrid_launch: Mutex<HybridLaunch>,
    handoff_keys: Vec<WindowKey>,
    handoff_stationary_current: Option<BTreeSet<WindowKey>>,
    /// The walking player has stood still past the quiet interval with no
    /// handoff in progress; the camera demand then previews the next windows.
    hybrid_stopped: bool,
    /// Catalogue bound (generated rows held by the world).
    pub catalogue_cap: usize,
    pub produced: u64,
    pub retired: u64,
    pub produce_ms: VecDeque<f64>,
    pub add_ms: VecDeque<f64>,
    pub stage_samples: VecDeque<[f64; 12]>,
    /// First and latest admission instants (supply rate).
    pub first_admit: Option<Instant>,
    pub last_admit: Option<Instant>,
    /// Windows admitted through `drain` (after the seed).
    pub admitted: u64,
    /// prep B12 W2a: per seed window: produce/add ms, producer stages, byte table.
    pub seed_windows: Vec<Value>,
    /// Before the first presented frame, (player ground point,
    /// on-screen start set as window tile origins). While set, the queue is ordered by distance to
    /// the player and the start set is exempt from the produce-ahead limit (bounded by the worker
    /// threads); `None` after the first frame (A1 limits apply).
    pub priming: Mutex<Option<([f32; 2], Vec<(i64, i64)>)>>,
}

impl Generated {
    pub fn start(descriptor: &Value, producer_name: &str, producer: Producer, threads: usize, catalogue_cap: usize, pin_budget: u64) -> Result<Self, Any> {
        if threads == 0 || threads > 16 {
            return Err("--generated-producers must be 1..=16".into());
        }
        let world = GeneratedWorld::with_pin_budget(descriptor, pin_budget)?;
        let wake = Arc::new(Condvar::new());
        d2r_assets::mem_hooks::register_idle_condvar(&wake);
        let shared = Arc::new(Shared { queue: Mutex::new(Queue { pending: VecDeque::new(), inflight: BTreeSet::new(), stopping: false, held: 0, catalogued: hybrid_runtime().map(|_| BTreeSet::new()), cap: catalogue_cap.max(1), unbound: 0, bind_cap: usize::MAX, ramp_cap: usize::MAX, start: BTreeSet::new() }), wake });
        let (tx, rx) = mpsc::channel();
        let mut handles = vec![];
        for i in 0..threads {
            let (s, w, p, tx) = (shared.clone(), world.clone(), producer.clone(), tx.clone());
            match std::thread::Builder::new().name(format!("viewer-producer-{i}")).spawn(move || producer_thread(s, w, p, tx)) {
                Ok(job) => handles.push(job),
                Err(e) => return Err(super::scene_workers::failed(e, Self::join_producers(&shared, handles)).into()),
            }
        }
        Ok(Self {
            world,
            producer_name: producer_name.into(),
            shared,
            rx,
            threads: handles,
            unproducible: BTreeSet::new(),
            failed: BTreeMap::new(),
            attempts: BTreeMap::new(),
            onscreen_awaited: Default::default(),
            focus: Mutex::new([0., 0.]),
            demand: Mutex::new(None),
            player_anchor: Mutex::new(None),
            hybrid_launch: Default::default(),
            handoff_keys: Vec::new(),
            handoff_stationary_current: None,
            hybrid_stopped: false,
            catalogue_cap,
            produced: 0,
            retired: 0,
            produce_ms: VecDeque::new(),
            add_ms: VecDeque::new(),
            stage_samples: VecDeque::new(),
            priming: Mutex::new(None),
            first_admit: None,
            last_admit: None,
            admitted: 0,
            seed_windows: Vec::new(),
        })
    }
    /// Synchronous production of the start windows (parallel); returns the rows
    /// admitted in key order. Keys the producer cannot supply are skipped.
    pub fn seed(&mut self, producer: &Producer, keys: &[WindowKey]) -> Result<Vec<(String, Arc<Value>)>, Any> {
        let results = produce_seed(&self.world, producer, keys, seed_threads(self.threads.len()));
        self.admit_seed(results)
    }
    /// prep W5: the seed windows produced on their own thread (map ready does not wait
    /// for them); [`Self::admit_seed`] takes the joined results.
    pub fn spawn_seed(&self, producer: &Producer, keys: &[WindowKey]) -> Result<SeedJob, Any> {
        let (w, p, k, n) = (self.world.clone(), producer.clone(), keys.to_vec(), seed_threads(self.threads.len()));
        Ok(std::thread::Builder::new().name("seed-windows".into()).spawn(move || produce_seed(&w, &p, &k, n))?)
    }
    /// Admits produced seed windows (key order); see [`Self::seed`].
    pub fn admit_seed(&mut self, results: Vec<(WindowKey, Result<Option<SeedProduced>, String>)>) -> Result<Vec<(String, Arc<Value>)>, Any> {
        let mut rows = vec![];
        for (k, r) in results {
            match r {
                Ok(Some((row, produce_ms, add_ms, st, parts))) => {
                    self.produced += 1;
                    // prep B12 W2a: the seed windows' stage timings and byte table (receipt
                    // generated.seed_windows; not part of the steady-state stage means).
                    let mut stages = serde_json::Map::new();
                    if let Some(st) = st {
                        for (i, n) in STAGE_NAMES.iter().enumerate() {
                            stages.insert(n.to_string(), json!((st[i] * 10.).round() / 10.));
                        }
                    }
                    let bytes: serde_json::Map<String, Value> = SEED_PART_NAMES.iter().zip(parts).map(|(n, b)| (n.to_string(), json!(b))).collect();
                    let r = |x: f64| (x * 10.).round() / 10.;
                    self.seed_windows.push(json!({"window":k.to_string(),"produce_ms":r(produce_ms),"add_ms":r(add_ms),"stages_ms":stages,"bytes":bytes}));
                    rows.push(row);
                }
                Ok(None) => {
                    self.unproducible.insert(k);
                }
                Err(e) => return Err(format!("seed window {k}: {e}").into()),
            }
        }
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(rows)
    }
    /// Demand snapshot: queue the corridor windows in `area` ([x0,z0,x1,z1] HD)
    /// that are not catalogued, nearest to the area centre first.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn request_area(&self, area: [f32; 4], catalogued: &dyn Fn(&str) -> bool) {
        self.request_area_moving(area, None, None, catalogued)
    }
    pub fn set_hybrid_player(&self, player: Option<[f32; 2]>) {
        if let Ok(mut anchor) = self.player_anchor.lock() {
            *anchor = player;
        }
    }

    pub fn begin_hybrid_launch(&self, player: [f32; 2]) {
        if let Ok(mut launch) = self.hybrid_launch.lock() {
            *launch = HybridLaunch::Near(player);
        }
    }

    pub fn hybrid_launch_near(&self, player: [f32; 2]) -> bool {
        let Ok(mut launch) = self.hybrid_launch.lock() else { return false };
        match *launch {
            HybridLaunch::Near(origin) => {
                let width = (WINDOW_TILES * HD_PER_TILE) as f32;
                if (player[0] - origin[0]).hypot(player[1] - origin[1]) < width {
                    true
                } else {
                    *launch = HybridLaunch::Complete;
                    false
                }
            }
            HybridLaunch::Unset | HybridLaunch::Complete => false,
        }
    }

    pub fn set_hybrid_stopped(&mut self, stopped: bool) {
        self.hybrid_stopped = stopped;
    }

    pub fn hybrid_stopped(&self) -> bool {
        self.hybrid_stopped
    }

    fn player_anchor(&self) -> Option<[f32; 2]> {
        self.player_anchor.lock().ok().and_then(|anchor| *anchor)
    }

    pub fn hybrid_handoff_keys(&mut self, keys: Vec<WindowKey>, stationary_current: Option<BTreeSet<WindowKey>>) {
        self.handoff_stationary_current = if keys.is_empty() { None } else { stationary_current };
        self.handoff_keys = keys;
    }

    pub fn hybrid_handoff_wants(&self, key: WindowKey) -> bool {
        self.handoff_keys.contains(&key)
    }

    pub fn hybrid_handoff_wants_name(&self, name: &str) -> bool {
        !self.handoff_keys.is_empty() && WindowKey::parse(name).is_ok_and(|key| self.hybrid_handoff_wants(key))
    }

    /// Withdraw pending work before replacing a chart lease. Popped keys stay
    /// in flight through world admission and main-thread delivery.
    pub fn hybrid_alias_inflight(&self, cells: &BTreeSet<Cell>) -> BTreeSet<WindowKey> {
        let mut q = self.shared.queue.lock().unwrap();
        q.pending.retain(|key| !cells.contains(&Cell::for_window(*key)));
        q.inflight.iter().filter(|key| cells.contains(&Cell::for_window(**key))).copied().collect()
    }

    pub fn hybrid_live_keys(&self) -> Vec<WindowKey> {
        let q = self.shared.queue.lock().unwrap();
        q.inflight.iter().chain(&q.pending).copied().collect()
    }

    pub fn hybrid_inflight_keys(&self) -> BTreeSet<WindowKey> {
        self.shared.queue.lock().ok().filter(|q| q.catalogued.is_some())
            .map_or_else(BTreeSet::new, |q| q.inflight.iter().chain(&q.pending).copied().collect())
    }

    pub fn hybrid_clear_alias_outcomes(&mut self, cells: &BTreeSet<Cell>) {
        let keep = |key: &WindowKey| !cells.contains(&Cell::for_window(*key));
        self.unproducible.retain(keep);
        self.failed.retain(|key, _| keep(key));
        self.attempts.retain(|key, _| keep(key));
    }
    /// As [`Self::request_area`]; with `motion` = (footprint, ground velocity HD/s)
    /// the queue is ordered by the time until the footprint, swept along the
    /// velocity, first covers the window (AUTHORED lookahead along the flight
    /// direction: what the camera reaches first is produced first); windows the
    /// sweep never reaches inside the area follow, nearest first.
    /// arrow B (root 22:37, AUTHORED host policy): with `onscreen` (the viewer's draw test), a moving
    /// demand ranks a window inside the footprint box that fails the draw test (an off-screen corner) at
    /// map_viewer::offscreen_rank, i.e. after every window the sweep reaches (< 45 s) and before the
    /// windows it never reaches; before, such corners had sweep time 0 and were produced first.
    pub fn request_area_moving(&self, area: [f32; 4], motion: Option<([f32; 4], [f32; 2])>, view: Option<CameraDemand<'_>>, catalogued: &dyn Fn(&str) -> bool) {
        if !area.iter().all(|x| x.is_finite()) {
            return;
        }
        let (draw, forecast, hero) = match view {
            Some(CameraDemand::Draw(draw)) => (Some(draw), None, None),
            Some(CameraDemand::DrawNear(draw, hero)) => (Some(draw), None, Some(hero)),
            Some(CameraDemand::HybridArrival(forecast)) => (None, Some(forecast), None),
            None => (None, None, None),
        };
        let motion = motion.filter(|(fp, v)| fp.iter().chain(v.iter()).all(|x| x.is_finite()) && (v[0] * v[0] + v[1] * v[1]) > 1.0);
        let sweep = |b: [f32; 4]| -> Option<u64> {
            let (fp, v) = motion?;
            let speed = (v[0] * v[0] + v[1] * v[1]).sqrt();
            // Sweep until the footprint has crossed the whole area (bounded).
            let span = ((area[2] - area[0]).max(area[3] - area[1]) / speed).min(60.);
            let steps = (span / 0.05).ceil() as u32;
            (0..=steps).map(|s| s as f32 * 0.05).find(|t| {
                let f = [fp[0] + v[0] * t, fp[1] + v[1] * t, fp[2] + v[0] * t, fp[3] + v[1] * t];
                b[0] < f[2] && b[2] > f[0] && b[1] < f[3] && b[3] > f[1]
            }).map(|t| (t * 1000.) as u64)
        };
        let centre = [(area[0] + area[2]) * 0.5, (area[1] + area[3]) * 0.5];
        if let Ok(mut f) = self.focus.lock() {
            *f = centre;
        }
        if let Ok(mut d) = self.demand.lock() {
            let (c, v) = motion.map_or((centre, [0., 0.]), |(fp, v)| ([(fp[0] + fp[2]) * 0.5, (fp[1] + fp[3]) * 0.5], v));
            *d = Some((area, c, v));
        }
        let w = (WINDOW_TILES * HD_PER_TILE) as f32;
        let (x0, x1) = ((area[0] / w).floor() as i64, ((area[2] / w).ceil() as i64).min((area[0] / w).floor() as i64 + MAX_SPAN_WINDOWS));
        let (z0, z1) = ((area[1] / w).floor() as i64, ((area[3] / w).ceil() as i64).min((area[1] / w).floor() as i64 + MAX_SPAN_WINDOWS));
        let priming = self.priming.lock().ok().and_then(|p| p.clone());
        let mut keys = Vec::new();
        let hybrid = hybrid_runtime();
        let player = self.player_anchor();
        let anchor = player;
        let player_grid = player.map(|p| p.map(|axis| (axis / w).floor() as i64));
        let player_windows = player.zip(player_grid).into_iter().flat_map(|(p, [x, z])| {
            (x - 1..=x + 1).flat_map(move |gx| (z - 1..=z + 1).map(move |gz| (gx, gz, Some(p))))
        });
        let camera_windows = (x0..x1).flat_map(|gx| (z0..z1).map(move |gz| (gx, gz, None)))
            .filter(|&(gx, gz, _)| player_grid.is_none_or(|[x, z]| gx.abs_diff(x) > 1 || gz.abs_diff(z) > 1));
        // Hybrid stall diagnosis: forecast windows that cannot be requested yet.
        let mut unready: Vec<String> = Vec::new();
        let mut awaited = 0;
        for (gx, gz, player) in player_windows.chain(camera_windows) {
            let (xt, zt) = (gx * WINDOW_TILES, gz * WINDOW_TILES);
            let Ok(k) = WindowKey::new(xt, zt) else { continue };
            let b = [xt as f32 * HD_PER_TILE as f32, zt as f32 * HD_PER_TILE as f32, (xt + WINDOW_TILES) as f32 * HD_PER_TILE as f32, (zt + WINDOW_TILES) as f32 * HD_PER_TILE as f32];
            let covered = hybrid.as_deref().map_or_else(|| matches!(window_piece(xt, zt), Corridor::Inside(_)), |p| {
                hybrid_active_cell(Cell::for_window(k)) && p.window_ready(k).unwrap_or(false)
            });
            if !covered {
                if let Some(p) = hybrid.as_deref() && (player.is_some() || forecast.is_some_and(|view| view(&b).is_some())) {
                    let why = if !hybrid_active_cell(Cell::for_window(k)) { "overlay" }
                        else { match p.window_ready(k) { Ok(_) => "source", Err(_) => "error" } };
                    unready.push(format!("{k}:{why}"));
                }
                continue;
            }
            let retry_wait = self.attempts.get(&k).is_some_and(|(n, t)| *n >= MAX_ATTEMPTS || t.elapsed() < RETRY_AFTER);
            let in_catalogue = catalogued(&k.to_string());
            let gave_up = self.attempts.get(&k).is_some_and(|(n, _)| *n >= MAX_ATTEMPTS);
            awaited += onscreen_awaited(self.unproducible.contains(&k), gave_up, in_catalogue, draw.map(|o| o(&b))) as usize;
            if self.unproducible.contains(&k) || retry_wait || in_catalogue {
                continue;
            }
            let arrival = match (player, forecast) {
                (None, Some(view)) => {
                    let Some(arrival) = view(&b) else { continue };
                    Some(arrival)
                }
                _ => None,
            };
            let c = [(xt as f32 + 8.) * HD_PER_TILE as f32, (zt as f32 + 8.) * HD_PER_TILE as f32];
            let d = ((c[0] - centre[0]).powi(2) + (c[1] - centre[1]).powi(2)).sqrt() as u64;
            let start = priming.as_ref().is_some_and(|(_, s)| s.contains(&(xt, zt)));
            let rank = match (&priming, player, motion, arrival) {
                // The bounded startup set uses the same draw order. Leave
                // optional previews behind the required first-view windows.
                (Some(_), None, _, Some(rank)) => rank + if start { 0 } else { 50_000 },
                (Some((p, _)), _, _, _) => {
                    let dx = (b[0] - p[0]).max(p[0] - b[2]).max(0.);
                    let dz = (b[1] - p[1]).max(p[1] - b[3]).max(0.);
                    (dx * dx + dz * dz).sqrt() as u64
                }
                (None, Some(p), _, _) => hybrid_support_rank(b, p),
                (None, None, _, Some(rank)) => rank,
                (None, None, None, None) => standing_rank(d, draw.map(|o| o(&b)), hero.map(|p| hybrid_support_rank(b, p))),
                (None, None, Some(_), None) => producer_rank(sweep(b), d, draw.map(|o| o(&b))),
            };
            // Equal forecast ranks (a whole preview ring) go nearest to the
            // walking player first: any next walk starts from there.
            let tie = match (player, arrival, anchor) {
                (None, Some(_), Some(a)) => hybrid_support_rank(b, a),
                _ => 0,
            };
            let hole = super::scene::hole_fast_upload_on() && draw.is_some_and(|o| o(&b));
            keys.push((player.is_none(), rank, tie, k, start, hole));
        }
        self.onscreen_awaited.store(awaited, std::sync::atomic::Ordering::Relaxed);
        keys.sort();
        // While walking, let the entire current forecast go first. At a stop
        // the renderer lends offscreen GPU slots to staging. Avoid repeatedly
        // producing previews that have no slot until the handoff ends.
        if !self.handoff_keys.is_empty() {
            if let Some(current) = &self.handoff_stationary_current {
                keys.retain(|(camera, rank, _, key, _, _)| !camera || *rank == 0 || current.contains(key));
            }
            let stage = self.handoff_keys.iter().copied().filter(|k| {
                !self.unproducible.contains(k) && !catalogued(&k.to_string())
                    && self.attempts.get(k).is_none_or(|(n, t)| *n < MAX_ATTEMPTS && t.elapsed() >= RETRY_AFTER)
            }).map(|key| (true, 0, 0, key, false, false));
            keys.extend(stage);
        }
        let Ok(mut q) = self.shared.queue.lock() else { return };
        let room = produce_ahead().saturating_sub(q.inflight.len());
        // The on-screen start set may fill the worker threads before the first frame.
        let room_start = self.threads.len().max(produce_ahead()).saturating_sub(q.inflight.len());
        // An on-screen missing window after a rapid teleport may use up to 4 producer slots
        // (bypassing the 2-window steady-state cap while keeping transient production RAM bounded).
        let room_hole = self.threads.len().min(4).max(produce_ahead()).saturating_sub(q.inflight.len());
        let mut pending: VecDeque<WindowKey> = VecDeque::new();
        let start_set: BTreeSet<WindowKey> = keys.iter().filter(|x| x.4).map(|x| x.3).collect();
        if start_set != q.start {
            q.start = start_set; // ramp: start-set windows are exempt from the ramp bound while priming
            self.shared.wake.notify_all();
        }
        let wanted = keys.len();
        for (_, _, _, k, start, hole) in keys {
            if q.inflight.contains(&k) {
                continue;
            }
            if pending.len() < room || (start && pending.len() < room_start) || (hole && pending.len() < room_hole) {
                pending.push_back(k);
            }
        }
        if hybrid.is_some() && q.inflight.is_empty() && (wanted > 0 || !unready.is_empty()) {
            // Name the gate that leaves the producers idle under demand, once a second.
            static LAST: Mutex<Option<Instant>> = Mutex::new(None);
            if let Ok(mut last) = LAST.lock() && last.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                *last = Some(Instant::now());
                let head = pending.front().copied();
                println!("906 HYBRID PRODUCER idle: wanted {wanted}, head {:?} room {}, seat {}, held {} / cap {}, rows {}, unbound {} / bind {}, ramp {}; unready {:?}",
                    head.map(|k| k.to_string()), head.is_some_and(|k| q.room_for(&k)), head.is_some_and(|k| q.has_catalogue_seat(&k)),
                    q.held, q.cap, q.catalogued.as_ref().map_or(0, |rows| rows.len()), q.unbound,
                    if q.bind_cap == usize::MAX { -1 } else { q.bind_cap as i64 }, if q.ramp_cap == usize::MAX { -1 } else { q.ramp_cap as i64 }, unready);
            }
        }
        if pending != q.pending {
            q.pending = pending;
            self.shared.wake.notify_all();
        }
    }
    /// Produced results since the last call (nonblocking).
    pub fn drain(&mut self) -> Vec<Produced> {
        let mut out = vec![];
        while let Ok(p) = self.rx.try_recv() {
            if let Ok(mut q) = self.shared.queue.lock() {
                if matches!(&p.result, Ok(Some(_))) && let Some(rows) = &mut q.catalogued {
                    rows.insert(p.key);
                }
                q.inflight.remove(&p.key);
            }
            match &p.result {
                Ok(Some(_)) => {
                    // A retried window that succeeds is no longer failed (attempts stay counted).
                    self.failed.remove(&p.key);
                    self.produced += 1;
                    push(&mut self.produce_ms, p.produce_ms);
                    push(&mut self.add_ms, p.add_ms);
                    if let Some(st) = p.stages {
                        self.stage_samples.push_back(st);
                        if self.stage_samples.len() > 64 {
                            self.stage_samples.pop_front();
                        }
                    }
                    let now = Instant::now();
                    self.first_admit.get_or_insert(now);
                    self.last_admit = Some(now);
                    self.admitted += 1;
                }
                Ok(None) => {
                    self.unproducible.insert(p.key);
                }
                Err(e) => {
                    self.failed.insert(p.key, e.clone());
                    let a = self.attempts.entry(p.key).or_insert((0, Instant::now()));
                    a.0 += 1;
                    a.1 = Instant::now();
                }
            }
            out.push(p);
        }
        if hybrid_runtime().is_some() && let Some((area, _, _)) = self.demand.lock().ok().and_then(|demand| *demand) {
            let player_bounds = self.player_anchor().map(hybrid_support_bounds);
            let near = |key: &WindowKey| {
                let [x, z] = [key.x as f32 * 10., key.z as f32 * 10.];
                self.handoff_keys.contains(key) || x >= area[0] - 160. && x <= area[2] + 160. && z >= area[1] - 160. && z <= area[3] + 160.
                    || player_bounds.is_some_and(|b| x >= b[0] && x < b[2] && z >= b[1] && z < b[3])
            };
            self.unproducible.retain(near);
            self.failed.retain(|key, _| near(key));
            self.attempts.retain(|key, _| near(key));
        }
        out
    }
    /// Retirement order of catalogued windows `(key, bounds)` that may leave: windows
    /// outside the production demand area only (a window produced ahead stays until
    /// the camera has passed it), behind the camera (against the ground velocity)
    /// first, then farthest first. `all` also admits windows inside the area (catalogue
    /// above its bound), after every outside one.
    pub fn retirement_order(&self, candidates: Vec<(String, [f32; 4])>, all: bool) -> Vec<String> {
        let Some((area, c, v)) = self.demand.lock().ok().and_then(|d| *d) else {
            return candidates.into_iter().map(|(k, _)| k).collect();
        };
        let player = self.player_anchor().map(hybrid_support_bounds);
        let mut ranked: Vec<_> = candidates
            .into_iter()
            .filter_map(|(k, b)| {
                let inside = b[0] < area[2] && b[2] > area[0] && b[1] < area[3] && b[3] > area[1];
                let supports_player = player.is_some_and(|p| crate::map_viewer::hit(&b, &p));
                if (inside || supports_player) && !all {
                    return None;
                }
                let m = [(b[0] + b[2]) * 0.5 - c[0], (b[1] + b[3]) * 0.5 - c[1]];
                let behind = m[0] * v[0] + m[1] * v[1] < 0.;
                Some((supports_player, inside, !behind, -((m[0] * m[0] + m[1] * m[1]).sqrt() as i64), k))
            })
            .collect();
        ranked.sort();
        ranked.into_iter().map(|r| r.4).collect()
    }
    pub fn focus(&self) -> [f32; 2] {
        self.focus.lock().map(|f| *f).unwrap_or([0., 0.])
    }
    /// Catalogue rows now held (production gate input; frame thread).
    pub fn set_held(&self, held: usize) {
        if let Ok(mut q) = self.shared.queue.lock() {
            if q.held != held {
                q.held = held;
                self.shared.wake.notify_all();
            }
        }
    }
    pub fn sync_hybrid_catalogue(&self, rows: impl Iterator<Item = WindowKey>) {
        if HYBRID_ENGINES.get().is_none() { return; }
        if let Ok(mut q) = self.shared.queue.lock() && let Some(current) = &mut q.catalogued {
            let next = rows.collect();
            if *current != next {
                *current = next;
                self.shared.wake.notify_all();
            }
        }
    }
    /// Windows on their way to the binder and the bind-rate bound (frame thread).
    pub fn set_unbound(&self, unbound: usize, cap: usize) {
        if let Ok(mut q) = self.shared.queue.lock() {
            if (q.unbound, q.bind_cap) != (unbound, cap) {
                q.unbound = unbound;
                q.bind_cap = cap;
                self.shared.wake.notify_all();
            }
        }
    }
    /// ramp: productions in flight while the ramp bound holds (usize::MAX = lifted).
    pub fn set_ramp_cap(&self, cap: usize) {
        if let Ok(mut q) = self.shared.queue.lock() {
            if q.ramp_cap != cap {
                q.ramp_cap = cap;
                self.shared.wake.notify_all();
            }
        }
    }
    /// Demand pending, catalogue room, but the bind-rate bound holds production.
    pub fn bind_gated(&self) -> bool {
        self.shared.queue.lock().map(|q| !q.pending.is_empty() && q.held + q.inflight.len() < q.cap && q.unbound + q.inflight.len() >= q.bind_cap).unwrap_or(false)
    }
    /// Status suffix (" bindgate unbound U cap C gated-frames F"), empty when off.
    pub fn bind_gate_status(&self, gated_frames: u64) -> String {
        if bind_gate().is_none() {
            return String::new();
        }
        self.shared.queue.lock().map(|q| format!(" bindgate unbound {} cap {} gated-frames {gated_frames}", q.unbound, q.bind_cap)).unwrap_or_default()
    }
    /// Production gate full (no room for another window) while demand is pending.
    pub fn gated(&self) -> bool {
        self.shared.queue.lock().map(|q| q.pending.front().is_some_and(|key|
            q.held + q.inflight.len() >= q.cap || !q.has_catalogue_seat(key))).unwrap_or(false)
    }
    /// (pending, in flight) demand queue lengths.
    pub fn queue_len(&self) -> (usize, usize) {
        self.shared.queue.lock().map(|q| (q.pending.len(), q.inflight.len())).unwrap_or((0, 0))
    }
    /// Rows in flight that will need a new catalogue slot. When the production
    /// gate prevents a queued new row from starting, make room for one job.
    pub fn new_catalogue_admissions(&self, catalogued: &dyn Fn(&str) -> bool) -> usize {
        let Ok(q) = self.shared.queue.lock() else { return 0 };
        let needs_slot = |key: &WindowKey| !catalogued(&key.to_string());
        let incoming = q.inflight.iter().filter(|key| needs_slot(key)).count();
        let blocked = q.pending.iter().any(|key| needs_slot(key) &&
            (q.held + q.inflight.len() >= q.cap || !q.has_catalogue_seat(key)));
        incoming.max(usize::from(blocked))
    }
    /// Content store bytes.
    pub fn content_bytes(&self) -> u64 {
        self.world.content().stats().map(|(b, _)| b).unwrap_or(0)
    }
    /// Mean of the recent stage samples ([`STAGE_NAMES`], ms) and the compute pool stats.
    pub fn stage_means(&self) -> Value {
        let n = self.stage_samples.len().max(1) as f64;
        let mut m = serde_json::Map::new();
        for (i, name) in STAGE_NAMES.iter().enumerate() {
            m.insert(name.to_string(), json!((self.stage_samples.iter().map(|s| s[i]).sum::<f64>() / n * 10.).round() / 10.));
        }
        json!({"samples":self.stage_samples.len(),"mean_ms":m,"compute":current_gpu_compute().map(|c| c.stats())})
    }
    /// Compute devices' allocator (allocated, reserved) bytes.
    pub fn compute_alloc(&self) -> (u64, u64) {
        current_gpu_compute().map_or((0, 0), |c| c.allocator_bytes())
    }
    /// arrow A0: compute devices' allocator bytes / allocations by resource label.
    pub fn compute_labels(&self) -> BTreeMap<String, (u64, usize)> {
        current_gpu_compute().map(|c| c.allocator_labels()).unwrap_or_default()
    }
    pub fn stats(&self) -> Value {
        let content = self.world.content().stats().ok();
        json!({"producer":self.producer_name,"world_sha256":hex(&self.world.identity()),"catalogued":self.world.len(),"catalogue_cap":self.catalogue_cap,
            "produced":self.produced,"retired":self.retired,"unproducible":self.unproducible.len(),"failed":self.failed.iter().map(|(k, e)| json!({"window":k.to_string(),"error":e})).collect::<Vec<_>>(),"failed_attempts":self.attempts.values().map(|a| a.0 as u64).sum::<u64>(),
            "produce_ms_p95":p95(&self.produce_ms),"add_ms_p95":p95(&self.add_ms),"content_store":content.map(|(b, n)| json!({"allocations":n,"bytes":b})),
            "admitted":self.admitted,"supply_windows_per_s":self.supply_rate(),"stages":self.stage_means()})
    }
    /// Admissions per second between the first and the latest admission after the seed.
    pub fn supply_rate(&self) -> Value {
        match (self.first_admit, self.last_admit) {
            (Some(a), Some(b)) if b > a => json!((self.admitted - 1) as f64 / (b - a).as_secs_f64()),
            _ => Value::Null,
        }
    }
    pub fn shutdown(self) {
        if let Err(e) = self.shutdown_checked() { eprintln!("generated source: {e}"); }
    }

    pub(super) fn shutdown_checked(self) -> Result<(), String> {
        Self::join_producers(&self.shared, self.threads)
    }

    fn join_producers(shared: &Shared, jobs: Vec<JoinHandle<()>>) -> Result<(), String> {
        let mut errors = Vec::new();
        {
            let mut queue = shared.queue.lock().unwrap_or_else(|e| {
                errors.push("generated producer queue poisoned".to_owned());
                e.into_inner()
            });
            queue.stopping = true;
            queue.pending.clear();
        }
        shared.wake.notify_all();
        for job in jobs {
            let name = job.thread().name().unwrap_or("generated producer").to_owned();
            if job.join().is_err() { errors.push(format!("{name} panicked")); }
        }
        if errors.is_empty() { Ok(()) } else { Err(errors.join(", ")) }
    }
}

// world: the crate's established HANDLE type (map_binder, map_streaming_gpu; clashing_extern_declarations).
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThread() -> *mut std::ffi::c_void;
    fn SetThreadPriority(thread: *mut std::ffi::c_void, priority: i32) -> i32;
}
fn producer_thread(s: Arc<Shared>, world: GeneratedWorld, producer: Producer, tx: mpsc::Sender<Produced>) {
    // Background production below the frame thread (pacing); scheduling only.
    // SAFETY: documented Win32 calls on the current thread's pseudo handle.
    #[cfg(windows)]
    unsafe { SetThreadPriority(GetCurrentThread(), -1) };
    let mut my_epoch = d2r_assets::mem_hooks::collect_epoch();
    loop {
        let key = {
            let Ok(mut q) = s.queue.lock() else { return };
            loop {
                if q.stopping {
                    return;
                }
                if q.pending.front().is_some_and(|k| q.room_for(k)) {
                    if let Some(k) = q.pending.pop_front() {
                        q.inflight.insert(k);
                        break k;
                    }
                }
                let cur = d2r_assets::mem_hooks::collect_epoch();
                if cur != my_epoch {
                    my_epoch = cur;
                    drop(q);
                    d2r_assets::mem_hooks::collect_current_thread();
                    q = match s.queue.lock() {
                        Ok(q) => q,
                        Err(_) => return,
                    };
                    continue;
                }
                q = match s.wake.wait(q) {
                    Ok(q) => q,
                    Err(_) => return,
                };
            }
        };
        let (result, produce_ms, add_ms, stages) = match produce(&world, &producer, key) {
            Ok(Some((row, p, a, st))) => (Ok(Some(row)), p, a, st),
            Ok(None) => (Ok(None), 0., 0., None),
            Err(e) => (Err(e), 0., 0., None),
        };
        // The key stays in flight until drain hands the row to the frame thread, so a
        // demand snapshot taken in between cannot queue it again.
        if tx.send(Produced { key, result, produce_ms, add_ms, stages }).is_err() {
            return;
        }
    }
}

/// Producer callback + admission into the world (content addressing and the
/// texture split happen in `add_window`, off the frame thread).
#[allow(clippy::type_complexity)]
fn produce(world: &GeneratedWorld, producer: &Producer, key: WindowKey) -> Result<Option<((String, Arc<Value>), f64, f64, Option<[f64; 12]>)>, String> {
    let _gate = crate::prodgate::enter(); // Heap burst bound
    let t0 = Instant::now();
    let produced = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| producer(key))).map_err(|_| "producer panic".to_string())??;
    let Some(w) = produced else { return Ok(None) };
    if w.key != key {
        return Err(format!("producer returned window {} for {key}", w.key));
    }
    let produce_ms = t0.elapsed().as_secs_f64() * 1e3;
    let t1 = Instant::now();
    let row = world.add_stream_window_arc(w).map_err(|e| e.to_string())?;
    let add_ms = t1.elapsed().as_secs_f64() * 1e3;
    let st = stages().lock().ok().and_then(|mut m| m.remove(&key)).map(|s| {
        let mut a = [0.; 12];
        a[..11].copy_from_slice(&s);
        a[11] = add_ms;
        a
    });
    Ok(Some((row, produce_ms, add_ms, st)))
}

/// prep B12 W2a: a seed window: row, produce ms, add ms, stages, byte table ([`SEED_PART_NAMES`]).
pub type SeedProduced = ((String, Arc<Value>), f64, f64, Option<[f64; 12]>, [u64; 7]);
/// prep W5: seed windows produced on a thread.
pub type SeedJob = std::thread::JoinHandle<Vec<(WindowKey, Result<Option<SeedProduced>, String>)>>;
/// The seed windows of a join are produced together instead of in batches of the producer count: the
/// second batch waited for the first, whose windows pay the first read of the area's models and textures.
/// Build 11: five threads, one per seed window of a join (four before; measured on build 10 the seed took 1.08 to
/// 1.26 s with five against 1.27 to 1.34 s with four). `D2R_SEED_THREADS=<n>`: n at a time (0 = the producer
/// count, as before).
fn seed_threads(producers: usize) -> usize {
    seed_threads_for(producers, std::env::var("D2R_SEED_THREADS").ok().as_deref())
}
fn seed_threads_for(producers: usize, val: Option<&str>) -> usize {
    const SEED_THREADS: usize = 8;
    match val.and_then(|v| v.trim().parse::<usize>().ok()) {
        Some(0) => producers,
        Some(n) => n,
        None => SEED_THREADS.max(producers),
    }
}
/// The seed windows, in parallel: at most `threads` at a time (bounds the transient memory).
fn produce_seed(world: &GeneratedWorld, producer: &Producer, keys: &[WindowKey], threads: usize) -> Vec<(WindowKey, Result<Option<SeedProduced>, String>)> {
    // The threads take the keys in order from one queue (a batch per thread count made a window of
    // the second batch wait for the slowest window of the first).
    let next = std::sync::atomic::AtomicUsize::new(0);
    // loadperf build 9: the seed threads share the compute device side by side while they run.
    let _inflight = crate::terrain_cache_compute::LoadingInflight::hold(threads.clamp(1, keys.len().max(1)));
    let done: Mutex<Vec<(usize, Result<Option<SeedProduced>, String>)>> = Mutex::new(Vec::with_capacity(keys.len()));
    std::thread::scope(|scope| {
        for _ in 0..threads.clamp(1, keys.len().max(1)) {
            let (next, done) = (&next, &done);
            let (w, p) = (world.clone(), producer.clone());
            scope.spawn(move || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&k) = keys.get(i) else { break };
                // start: a stop request skips the windows not started (the join reports them)
                let r = if d2r_assets::stop::requested() {
                    Err(d2r_assets::stop::STOPPED.to_string())
                } else {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| produce_parts(&w, &p, k))).unwrap_or_else(|_| Err("seed producer panic".into()))
                };
                done.lock().unwrap_or_else(|e| e.into_inner()).push((i, r));
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_by_key(|d| d.0);
    done.into_iter().map(|(i, r)| (keys[i], r)).collect()
}
/// Byte table of a seed window: the produced parts, then the content store before and after.
const SEED_PART_NAMES: [&str; 7] = ["bank", "foliage", "grass_runtime", "grass_input", "source_wind", "store_before_add", "store_after_add"];
static SEED_PARTS: Mutex<BTreeMap<WindowKey, [u64; 7]>> = Mutex::new(BTreeMap::new());
/// prep B12 W2a: [`produce`] for the seed windows, with the byte table of the produced
/// window (bank, foliage, grass runtime, grass input, source wind) and the content-store
/// bytes before and after its admission (seed windows admit concurrently: the store
/// figures include the other seed windows admitted meanwhile).
fn produce_parts(world: &GeneratedWorld, producer: &Producer, key: WindowKey) -> Result<Option<SeedProduced>, String> {
    let sized: Producer = {
        let (p, w) = (producer.clone(), world.clone());
        Arc::new(move |k: WindowKey| {
            let r = p(k)?;
            if let Some(g) = &r {
                let store = w.content().stats().map_or(0, |s| s.0);
                let b = [g.bank.len(), g.foliage.len(), g.grass_runtime.len(), g.grass_input.len(), g.source_wind.len()].map(|n| n as u64);
                if let Ok(mut m) = SEED_PARTS.lock() {
                    m.insert(k, [b[0], b[1], b[2], b[3], b[4], store, 0]);
                }
            }
            Ok(r)
        })
    };
    let Some((row, p, a, st)) = produce(world, &sized, key)? else { return Ok(None) };
    let mut parts = SEED_PARTS.lock().ok().and_then(|mut m| m.remove(&key)).unwrap_or_default();
    parts[6] = world.content().stats().map_or(0, |s| s.0);
    Ok(Some((row, p, a, st, parts)))
}

fn push(q: &mut VecDeque<f64>, x: f64) {
    q.push_back(x);
    if q.len() > 64 {
        q.pop_front();
    }
}
fn p95(q: &VecDeque<f64>) -> f64 {
    let mut v: Vec<f64> = q.iter().copied().collect();
    if v.is_empty() {
        return 0.;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() as f64 * 0.95).ceil() as usize).saturating_sub(1).min(v.len() - 1)]
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Runtime producer: one shared [`WindowEngine`] (immutable inputs and bounded
/// piece/neighbourhood caches shared by every producer thread) with the original
/// terrain cache CS on a dedicated device. Both startup paths use the platform
/// default from `GpuTerrainCompute::new`, Vulkan Naga IR on Linux and SDK DXC
/// on Windows. A separate DX12 instance keeps -Od local to terrain compute.
///
/// arrow tile loader input of the runtime producer.
#[derive(Clone, Debug)]
pub enum PlanArg {
    /// A `d2r_map::placement::MapPlan` JSON file.
    File(PathBuf),
    /// Authored hybrid map JSON and its durable journal directory.
    Hybrid(PathBuf, PathBuf),
    /// Standalone piece `<def>[:<file>]` and its level seed.
    Piece(String, u32),
    /// Act I level generated from the game's map seed (`D2R.exe -seed N`) by
    /// `seed_world` (no plan file).
    /// `--seed N --level a[+b...]`: one Act I level, or several joined in act coordinates.
    Seed { seed: u32, difficulty: usize, level: String },
}

/// prep B12 W1c: `GpuTerrainCompute` set up on a thread, joined on the first use.
struct LazyCompute {
    root: PathBuf,
    started: Instant,
    /// The setup thread: (result, setup wall ms on the thread).
    job: Mutex<Option<mpsc::Receiver<(Result<GpuTerrainCompute, String>, f64)>>>,
    cell: OnceLock<Result<Arc<GpuTerrainCompute>, String>>,
    /// (setup ms on its thread, ms the first user waited, joined at ms after `started`, first user)
    joined: Mutex<Option<(f64, f64, f64, &'static str)>>,
}
static LAZY_COMPUTE: Mutex<Option<Arc<LazyCompute>>> = Mutex::new(None);
/// A setup that takes longer never comes back (a driver or window system call that hangs).
const COMPUTE_SETUP_LIMIT: Duration = Duration::from_secs(60);

fn current_compute() -> Option<Arc<LazyCompute>> {
    LAZY_COMPUTE.lock().unwrap_or_else(|p| p.into_inner()).clone()
}
fn current_gpu_compute() -> Option<Arc<GpuTerrainCompute>> {
    current_compute()?.cell.get()?.as_ref().ok().cloned()
}

/// Start (or reuse) the process-wide lazy terrain compute setup thread early
/// (e.g. at the start of `FrontendScene::open_scoped` so device creation overlaps `StageState::build`
/// and is already warm when the world opens after character select).
pub(crate) fn shared_lazy_compute(root: &Path) -> Arc<dyn TerrainCompute> {
    shared_compute(root)
}

/// The process's terrain compute: every world uses the same device until it fails or the root changes.
fn shared_compute(root: &Path) -> Arc<LazyCompute> {
    let mut current = LAZY_COMPUTE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(c) = current.as_ref().filter(|c| c.usable(root)) {
        eprintln!("906 terrain compute: the existing device is used again");
        return c.clone();
    }
    current.insert(Arc::new(LazyCompute::start(root))).clone()
}

/// Preserve the non-prewarmed frontend route without running device setup on the caller.
pub(super) fn separate_compute(root: &Path) -> Result<Arc<dyn TerrainCompute>, String> {
    Ok(LazyCompute::start(root).get("frontend without prewarm")?.clone())
}

impl LazyCompute {
    fn start(root: &Path) -> Self {
        let started = Instant::now();
        let root_for_identity = root.to_path_buf();
        let root = root_for_identity.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let job = std::thread::Builder::new()
            .name("terrain-compute-setup".into())
            .spawn(move || {
                #[cfg(all(feature = "compute-setup-faults", debug_assertions))]
                setup_fault();
                let t = Instant::now();
                let r = GpuTerrainCompute::new(&root).map_err(|e| e.to_string());
                lap("terrain compute ready on its thread (device, lift, pipeline)");
                let ms = t.elapsed().as_secs_f64() * 1e3;
                eprintln!("906 terrain compute setup (thread): {ms:.0} ms");
                if started.elapsed() > COMPUTE_SETUP_LIMIT {
                    let _ = tx.send(setup_timeout(COMPUTE_SETUP_LIMIT));
                } else {
                    let _ = tx.send((r, ms));
                }
            })
            .map(|_| rx)
            .map_err(|e| eprintln!("906 terrain compute setup thread not started ({e})"))
            .ok();
        Self { root: root_for_identity, started, job: Mutex::new(job), cell: OnceLock::new(), joined: Mutex::new(None) }
    }
    /// Still being set up, or set up and working.
    fn usable(&self, root: &Path) -> bool {
        self.root == root && self.cell.get().is_none_or(|c| c.as_ref().is_ok_and(|c| c.healthy()))
    }
    /// Still being set up, or set up and working.
    fn usable(&self, root: &Path) -> bool {
        self.root == root && self.cell.get().is_none_or(|c| c.as_ref().is_ok_and(|c| c.healthy()))
    }
    fn get(&self, who: &'static str) -> Result<&Arc<GpuTerrainCompute>, String> {
        self.cell
            .get_or_init(|| {
                let w = Instant::now();
                let job = self.job.lock().ok().and_then(|mut j| j.take());
                let (r, setup_ms) = match job {
                    Some(j) => setup_result(&j, self.started, COMPUTE_SETUP_LIMIT),
                    None => (Err("terrain compute setup thread not started".into()), 0.0),
                };
                let waited = w.elapsed().as_secs_f64() * 1e3;
                let at = self.started.elapsed().as_secs_f64() * 1e3;
                lap("terrain compute joined (first dispatch)");
                if let Ok(mut j) = self.joined.lock() {
                    *j = Some((setup_ms, waited, at, who));
                }
                r.map(Arc::new)
            })
            .as_ref()
            .map_err(Clone::clone)
    }
    fn ready(&self) -> Result<&Arc<GpuTerrainCompute>, String> {
        self.get("producer start (D2R_LAZY_COMPUTE=0)")
    }
}
fn setup_timeout<T>(limit: Duration) -> (Result<T, String>, f64) {
    (Err(format!("the graphics setup for the terrain did not finish within {} s", limit.as_secs_f64())), limit.as_secs_f64() * 1e3)
}
fn setup_result<T>(job: &mpsc::Receiver<(Result<T, String>, f64)>, started: Instant, limit: Duration) -> (Result<T, String>, f64) {
    use mpsc::RecvTimeoutError::{Disconnected, Timeout};
    job.recv_timeout(limit.saturating_sub(started.elapsed())).unwrap_or_else(|e| match e {
        Timeout => setup_timeout(limit),
        Disconnected => (Err("terrain compute setup panicked".into()), 0.0),
    })
}
/// `D2R_COMPUTE_SETUP_FAULT=N`: the first N setups never finish.
#[cfg(all(feature = "compute-setup-faults", debug_assertions))]
fn setup_fault() {
    static SETUPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = SETUPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if std::env::var("D2R_COMPUTE_SETUP_FAULT").ok().and_then(|v| v.parse::<u32>().ok()).is_some_and(|hang| n < hang) {
        eprintln!("906 terrain compute setup {n}: hangs on request");
        loop {
            std::thread::park();
        }
    }
}
impl d2r_map::generation::window_producer::TerrainCompute for LazyCompute {
    fn compute(&self, packet: &[u8]) -> d2r_map::generation::window_producer::Result<d2r_map::generation::window_packets::RingOutputs> {
        let c = self.get("first ring dispatch").map_err(d2r_map::generation::window_producer::ProducerError::Failed)?;
        c.compute(packet)
    }
    fn compute_named(&self, packet: &[u8], packet_sha256: &str) -> d2r_map::generation::window_producer::Result<d2r_map::generation::window_packets::RingOutputs> {
        let c = self.get("first ring dispatch").map_err(d2r_map::generation::window_producer::ProducerError::Failed)?;
        c.compute_named(packet, packet_sha256)
    }
    fn compute_ring(
        &self,
        packet: &d2r_map::generation::terrain_cache::RingPacket,
        packet_sha256: &str,
    ) -> d2r_map::generation::window_producer::Result<d2r_map::generation::window_packets::RingOutputs> {
        let c = self.get("first ring dispatch").map_err(d2r_map::generation::window_producer::ProducerError::Failed)?;
        c.compute_ring(packet, packet_sha256)
    }
    fn label(&self) -> String {
        match self.get("label") {
            Ok(c) => c.label(),
            Err(e) => format!("terrain compute unavailable: {e}"),
        }
    }
    fn device_identity(&self) -> Vec<u8> {
        match self.get("device identity") {
            Ok(c) => c.device_identity(),
            Err(e) => format!("terrain compute unavailable: {e}").into_bytes(),
        }
    }
}

/// The terrain compute facts once set up (joins the setup thread when no window did yet):
/// label, devices, setup ms on its thread (`setupMs`; the wall time of the setup, not a wait)
/// and the ms the first dispatch waited for it (`waitMs`, what the start actually paid).
pub fn compute_setup_facts() -> Value {
    let Some(l) = current_compute() else { return Value::Null };
    let c = l.get("receipt");
    let j = l.joined.lock().ok().and_then(|j| *j);
    let mut v = json!({"route": if std::env::var("D2R_LAZY_COMPUTE").map_or(true, |v| v != "0") { "thread (W1c)" } else { "before the inputs" },
        "setupMs": j.map(|j| j.0), "waitMs": j.map(|j| j.1), "joinedAtMs": j.map(|j| j.2), "firstUser": j.map(|j| j.3)});
    match c {
        Ok(c) => {
            v["terrainCompute"] = json!(c.label());
            v["computeDevice"] = json!(c.gpu().info);
            v["computeDevices"] = json!(c.devices());
        }
        Err(e) => v["error"] = json!(e),
    }
    v
}

pub(crate) struct JoinedSeedMeta {
    level_start_hd: Option<[f32; 2]>,
    first_centre_tiles: [f32; 2],
    pub(crate) joined_levels: Vec<d2r_map::generation::seed_world::JoinedLevel>,
}

pub(crate) struct SeedPlanMeta {
    pub plan_levels: Vec<(String, [i64; 4])>,
    pub act_offset: Option<([i32; 2], bool)>,
    pub seed_facts: Value,
    pub joined: Option<JoinedSeedMeta>,
}

pub(crate) fn shared_expansions(root: &Path) -> d2r_map::generation::assembly::ExpansionCache {
    if std::env::var("D2R_EXPANSIONS_SHARED").is_ok_and(|v| v.trim() == "0") {
        Default::default()
    } else {
        d2r_map::generation::assembly::ExpansionCache::of_root(root)
    }
}

pub(crate) fn plan_engine_config(max_pieces: usize) -> EngineConfig {
    EngineConfig { max_pieces: max_pieces.max(3), max_neighbourhoods: 3 }
}

pub(crate) fn build_seed_plan(
    root: &Path,
    seed: u32,
    difficulty: usize,
    level: &str,
    source: d2r_map::generation::window_producer::SourceFactory,
) -> Result<(d2r_map::placement::MapPlan, SeedPlanMeta), String> {
    use d2r_map::generation::seed_pairing::UserSeed;
    use d2r_map::generation::seed_world::{PlanOptions, SeedGenerator, level_ref, level_refs};
    let opts = PlanOptions { variation: d2r_map::generation::window_producer::variation_factory(source) };
    if level.contains('+') {
        let ids = level_refs(level).ok_or_else(|| format!("--level {level}: unknown level name or id"))?;
        let t = Instant::now();
        let mut g = SeedGenerator::open(root).map_err(|e| e.to_string())?;
        let j = g.joined_plan(UserSeed::CommandLine(seed), difficulty, &ids, &opts).map_err(|e| e.to_string())?;
        let first_centre_tiles = j.level_centre_tiles(ids[0]).ok_or("joined plan lacks its first level")?;
        let level_start_hd = j.level_start_hd(ids[0]);
        let plan_levels = j
            .levels
            .iter()
            .map(|l| (l.name.to_string(), [l.offset_tiles[0] as i64, l.offset_tiles[1] as i64, l.size_tiles[0] as i64, l.size_tiles[1] as i64]))
            .collect();
        let seed_facts = json!({
            "mapSeed": seed,
            "difficulty": difficulty,
            "levels": j.levels.iter().map(|l| json!({"level":l.level,"name":l.name,"originTiles":l.origin_tiles,"sizeTiles":l.size_tiles,"offsetTiles":l.offset_tiles})).collect::<Vec<_>>(),
            "planSizeCells": j.plan.size_cells,
            "playStartHd": [first_centre_tiles[0] * 10., first_centre_tiles[1] * 10.],
            "seedPlanMs": t.elapsed().as_secs_f64() * 1e3,
        });
        let lv: Vec<_> = j.levels.iter().map(|l| (l.origin_tiles, l.offset_tiles)).collect();
        let act_offset = crate::map_grass::grass_frame::joined_offset(&lv);
        let meta = SeedPlanMeta {
            plan_levels,
            act_offset,
            seed_facts,
            joined: Some(JoinedSeedMeta { level_start_hd, first_centre_tiles, joined_levels: j.levels }),
        };
        Ok((j.plan, meta))
    } else {
        let id = level_ref(level).ok_or_else(|| format!("--level {level}: unknown level name or id"))?;
        let t = Instant::now();
        let mut g = SeedGenerator::open(root).map_err(|e| e.to_string())?;
        let p = g.act1_level_plan(UserSeed::CommandLine(seed), difficulty, id, &opts).map_err(|e| e.to_string())?;
        let mut seed_facts = p.facts_json();
        seed_facts["seedPlanMs"] = json!(t.elapsed().as_secs_f64() * 1e3);
        let plan_levels = vec![(p.level.name.to_string(), [0, 0, p.level.size_tiles[0] as i64, p.level.size_tiles[1] as i64])];
        let meta = SeedPlanMeta {
            plan_levels,
            act_offset: Some((p.level.origin_tiles, true)),
            seed_facts,
            joined: None,
        };
        Ok((p.plan, meta))
    }
}

fn apply_seed_plan_globals(
    root: &Path,
    plan: &d2r_map::placement::MapPlan,
    meta: &mut SeedPlanMeta,
) -> Result<(), String> {
    use crate::map_grass::grass_frame as gf;
    if let Some(joined) = &meta.joined {
        let c = joined.first_centre_tiles;
        println!(
            "906 play start: {}",
            match joined.level_start_hd {
                Some(s) => format!("[{:.0},{:.0}] original type-0 level point of the first level (towns preset special tile, main 30 sub 0)", s[0], s[1]),
                None => format!("[{:.0},{:.0}] level centre (fallback: no single type-0 level point)", c[0] * 10., c[1] * 10.),
            }
        );
        if crate::world_host::rof::start().is_some() {
            let g = d2r_map::generation::seed_world::SeedGenerator::open(root).map_err(|e| e.to_string())?;
            let j = d2r_map::generation::seed_world::JoinedPlan {
                plan: plan.clone(),
                levels: joined.joined_levels.clone(),
            };
            if let Some(s) = crate::world_host::rof::play_start_joined(root, g.tables(), &j) {
                play_start_set(s);
            }
        }
        play_start_set(joined.level_start_hd.unwrap_or([c[0] * 10., c[1] * 10.]));
        plan_levels_set(meta.plan_levels.clone());
        println!("906 seed plan (joined): {}", meta.seed_facts);
        match meta.act_offset {
            Some((d, same)) => {
                gf::set_act_offset_tiles(d);
                if !same {
                    println!("906 grass frame: WARNING the joined levels disagree on act - plan tiles; the first level's {d:?} is used");
                }
            }
            None => gf::clear_act_offset(),
        }
        println!("906 {}", gf::status());
    } else {
        plan_levels_set(meta.plan_levels.clone());
        if crate::world_host::rof::start().is_some() {
            let g = d2r_map::generation::seed_world::SeedGenerator::open(root).map_err(|e| e.to_string())?;
            if let Some(s) = crate::world_host::rof::play_start(root, g.tables(), plan) {
                play_start_set(s);
                meta.seed_facts["playStartHd"] = json!(s);
            }
        }
        println!("906 seed plan: {}", meta.seed_facts);
        if let Some((d, _)) = meta.act_offset {
            gf::set_act_offset_tiles(d);
        }
        println!("906 {}", gf::status());
    }
    Ok(())
}

pub fn runtime_producer(root: &Path, max_pieces: usize, plan: Option<&PlanArg>, requested_start: Option<[f64; 2]>) -> Result<(Producer, PieceSource, Value), Any> {
    lap("runtime producer: start");
    let lazy = std::env::var("D2R_LAZY_COMPUTE").map_or(true, |v| v != "0");
    let compute = shared_compute(root);
    let _ = PLAN_ROOT.set(root.to_path_buf());
    if !lazy {
        compute.ready()?;
    }
    let t = Instant::now();
    let mut inputs = ProducerInputs::from_window_sources(root, WorldConfig::default(), compute.clone()).map_err(|e| e.to_string())?;
    lap("producer inputs (pipeline17)");
    let mut plan_json = Value::Null;
    let mut seed_facts = Value::Null;
    let mut prewarmed_plan = None;
    crate::map_grass::grass_frame::clear_act_offset();
    if let Some(PlanArg::Hybrid(path, journal)) = plan {
        let spec: d2r_map::generation::hybrid::Spec = serde_json::from_slice(&std::fs::read(path)?)?;
        let runtime = Arc::new(d2r_map::generation::hybrid::Runtime::open_at(root, &spec, journal, requested_start)?);
        #[cfg(feature = "hybrid-crossing-fixture")]
        let runtime = if std::env::var_os("D2R_HYBRID_FIXTURE_START_FRAME").is_some() {
            let initial = spec.pieces.iter().find(|piece| piece.id == spec.start_piece)
                .ok_or("missing authored hybrid start")?;
            Arc::new(runtime.with_frame(RenderFrame::for_spawn(initial.cell)?))
        } else {
            runtime
        };
        let frame = runtime.render_frame();
        let start = match requested_start {
            Some(start) => frame.project_hd(start)?,
            None => hybrid_point(runtime.start())?,
        };
        println!("906 HYBRID render origin {:?}; logical spawn {:?}; local spawn {start:?}", frame.origin(), frame.logical_hd(start));
        play_start_set(start);
        runtime.demand(hybrid_cell(start));
        plan_json = serde_json::to_value(&spec)?;
        inputs.pieces = d2r_map::generation::window_producer::PieceProvider::Hybrid(runtime);
    } else if let Some(arg) = plan {
        match arg {
            PlanArg::Seed { seed, difficulty, level } => {
                let key = super::next_map_warm::NextMapKey::from_parts(root, *seed, *difficulty, level, inputs.anchor);
                if let Some(mut prewarmed) = super::next_map_warm::take_or_join(&key) {
                    apply_seed_plan_globals(root, &prewarmed.plan_pieces.plan, &mut prewarmed.seed_meta)?;
                    seed_facts = prewarmed.seed_meta.seed_facts;
                    plan_json = prewarmed.plan_json;
                    d2r_map::generation::world::set_plan_tiles(prewarmed.plan_pieces.tiles)?;
                    inputs.pieces = d2r_map::generation::window_producer::PieceProvider::Plan(prewarmed.plan_pieces);
                    if let Some((stem, base)) = prewarmed.biome {
                        if stem.as_ref() == d2r_map::terrain_packet::ACT1_OUTDOORS {
                            inputs.terrain_base.insert_prewarmed(base);
                        } else {
                            inputs.terrain_bases.insert_prewarmed(&stem, base);
                        }
                    }
                    prewarmed_plan = Some(prewarmed.plan);
                } else {
                    let (built_plan, mut meta) = build_seed_plan(root, *seed, *difficulty, level, inputs.source.clone())?;
                    apply_seed_plan_globals(root, &built_plan, &mut meta)?;
                    seed_facts = meta.seed_facts;
                    plan_json = serde_json::to_value(&built_plan)?;
                    inputs = inputs.with_plan(built_plan).map_err(|e| e.to_string())?;
                    if let d2r_map::generation::window_producer::PieceProvider::Plan(p) = &inputs.pieces {
                        d2r_map::generation::world::set_plan_tiles(p.tiles)?;
                    }
                }
            }
            PlanArg::File(p) => {
                let plan = serde_json::from_slice::<d2r_map::placement::MapPlan>(&std::fs::read(p)?)?;
                plan_json = serde_json::to_value(&plan)?;
                inputs = inputs.with_plan(plan).map_err(|e| e.to_string())?;
                if let d2r_map::generation::window_producer::PieceProvider::Plan(p) = &inputs.pieces {
                    d2r_map::generation::world::set_plan_tiles(p.tiles)?;
                }
            }
            PlanArg::Hybrid(..) => unreachable!("hybrid uses the sparse source"),
            PlanArg::Piece(spec, seed) => {
                let plan = d2r_map::placement::standalone_plan(&inputs.layout, spec, *seed).map_err(|e| e.to_string())?;
                plan_json = serde_json::to_value(&plan)?;
                inputs = inputs.with_plan(plan).map_err(|e| e.to_string())?;
                if let d2r_map::generation::window_producer::PieceProvider::Plan(p) = &inputs.pieces {
                    d2r_map::generation::world::set_plan_tiles(p.tiles)?;
                }
            }
        }
    }
    lap("seed plan + engine");
    let expansions = shared_expansions(root);
    let cfg = plan_engine_config(max_pieces);
    let engine = match prewarmed_plan {
        Some(p) => Arc::new(WindowEngine::with_prewarmed_plan(inputs, cfg, expansions, p.piece0, p.hood0, Some(p.stamps))),
        None => Arc::new(WindowEngine::with_expansions(inputs, cfg, expansions)),
    };
    // The compute facts (label, devices, setup and wait ms) are in the receipt's
    // generated.compute_setup once joined (compute_setup_facts); here only the route.
    let facts = json!({"terrainCompute":"908 terrain cache CS (GPU); device facts in generated.compute_setup","computeSetup":if lazy { "thread from the producer start, joined at the first dispatch (W1c)" } else { "before the inputs (D2R_LAZY_COMPUTE=0)" },
        "inputsMs":t.elapsed().as_secs_f64() * 1e3,"worldSeed":WorldConfig::default().world_seed,"maxPieces":max_pieces.max(3),"plan":plan_json,"seed":seed_facts,
        "variationSource":d2r_map::generation::window_producer::variation_label()});
    OPEN_PLAN.install(&engine);
    if runtime_of(&engine).is_some() {
        let _ = HYBRID_ENGINES.set(Mutex::new(HybridEngines { active: engine.clone(), overlay: None }));
    }
    let e = engine.clone();
    let producer: Producer = Arc::new(move |key: WindowKey| -> Result<Option<GeneratedWindow>, String> {
        // The tile's lease is kept until this completion is drained. Cloning
        // the engine here pins the whole assembly and compute to that basis.
        let engine = hybrid_engine(Cell::for_window(key)).unwrap_or_else(|| e.clone());
        let outcome = match engine.produce_for_stream(key) {
            Ok(o) => o,
            // A plan window no terrain stamp record touches (e.g. the Rogue
            // Encampment's corner window 0-0). The original ground of a stamp-less region is
            // UNRESOLVED (the ring compute needs a mask array); the window stays void
            // (unproducible, logged) instead of failing the run. No ground is substituted.
            Err(x) if x.to_string().contains("no terrain stamps") => {
                println!("906 WINDOW VOID (UNRESOLVED): {x}");
                return Ok(None);
            }
            Err(x) => return Err(x.to_string()),
        };
        match outcome {
            WindowOutcome::Ready(w) => {
                let t = &w.timing;
                let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3;
                let s = [ms(t.neighbourhood), ms(t.floors), ms(t.stamps), ms(t.packet), ms(t.serialize), ms(t.compute), ms(t.bank), ms(t.foliage), ms(t.grass), ms(t.label), ms(t.total)];
                if let Ok(mut m) = stages().lock() {
                    m.insert(key, s);
                }
                Ok(Some(w.window))
            }
            WindowOutcome::Outside(_) => Ok(None),
            WindowOutcome::ComputeUnavailable(c) => Err(format!("terrain compute unavailable: {}", c.reason)),
        }
    });
    let ea = engine.clone();
    let assembly = Arc::new(move |i: i64| -> Result<Option<Arc<d2r_map::generation::assembled::AssembledPiece>>, String> {
        let cell = Cell::from_engine_index(i);
        let engine = hybrid_engine(cell).unwrap_or_else(|| ea.clone());
        if let Some(p) = runtime_of(&engine) {
            if !p.committed(cell)? { return Ok(None); }
        }
        let p = engine.piece(i).map_err(|x| x.to_string())?;
        p.record.assembly.clone().map(Some).ok_or_else(|| format!("piece {i} not assembled"))
    });
    // Unit counts need only the layout (no assembly): the original layout generator.
    let area = plan_area_of(&engine);
    let hybrid = runtime_of(&engine).map(|_| {
        let around: crate::map_pieces::HybridNeighbours = Arc::new(|cell| {
            let engine = hybrid_engine(cell).expect("hybrid engine");
            runtime_of(&engine).expect("hybrid projection").neighbour_mask(cell)
        });
        around
    });
    let el = engine;
    let unit_count = Arc::new(move |i: i64| -> Result<Option<usize>, String> {
        let inputs = el.inputs();
        if matches!(inputs.pieces, d2r_map::generation::window_producer::PieceProvider::Plan(_)) {
            let p = el.piece(i).map_err(|x| x.to_string())?;
            return Ok(Some(p.record.layout["units"].as_array().map_or(0, Vec::len)));
        }
        let r = select_piece(&inputs.layout, &inputs.world, i)?;
        Ok(Some(r.layout["units"].as_array().map_or(0, Vec::len)))
    });
    Ok((producer, PieceSource { area, assembly, unit_count, hybrid }, facts))
}

pub fn hybrid_runtime() -> Option<Arc<Runtime>> {
    runtime_of(&HYBRID_ENGINES.get()?.lock().ok()?.active).cloned()
}

pub fn hybrid_cell(position: [f32; 2]) -> d2r_map::generation::hybrid::Cell {
    use d2r_map::generation::hybrid::{Cell, PIECE_HD};
    Cell(position.map(|a| (a.floor() as i64).div_euclid(PIECE_HD)))
}

/// Window under the player and its eight neighbours, including signed coordinates.
pub fn hybrid_support_bounds(player: [f32; 2]) -> [f32; 4] {
    let width = (WINDOW_TILES * HD_PER_TILE) as f32;
    let [x, z] = player.map(|axis| (axis / width).floor() * width);
    [x - width, z - width, x + 2. * width, z + 2. * width]
}

pub fn hybrid_support_rank(bounds: [f32; 4], player: [f32; 2]) -> u64 {
    let dx = (bounds[0] - player[0]).max(player[0] - bounds[2]).max(0.);
    let dz = (bounds[1] - player[1]).max(player[1] - bounds[3]).max(0.);
    dx.hypot(dz) as u64
}

fn hybrid_point(cell: d2r_map::generation::hybrid::Cell) -> Result<[f32; 2], Any> {
    Ok(cell.tile_origin()?.map(|tile| (tile * 10 + 320) as f32))
}

pub fn hybrid_collision(cell: d2r_map::generation::hybrid::Cell) -> Result<(d2r_game::walkability::CollisionGrid, [f32; 2]), Any> {
    let model = hybrid_runtime().ok_or("hybrid collision needs a hybrid source")?;
    hybrid_collision_in(&model, cell)
}

pub fn hybrid_collision_in(model: &Runtime, cell: Cell) -> Result<(d2r_game::walkability::CollisionGrid, [f32; 2]), Any> {
    use d2r_game::walkability::CollisionGrid;
    const EDGE: usize = 320;
    const WIDTH: usize = EDGE * 3;
    let mut grid = CollisionGrid { width: WIDTH as u32, height: WIDTH as u32, flags: vec![0; WIDTH * WIDTH], known: vec![0; WIDTH * WIDTH], sha256: String::new() };
    for (slot, gate) in model.gates_around(cell)?.into_iter().enumerate() {
        let Some(gate) = gate else { continue };
        let start = (slot / 3) * EDGE * WIDTH + (slot % 3) * EDGE;
        for row in 0..EDGE {
            let source = row * EDGE;
            let dest = start + row * WIDTH;
            grid.known[dest..dest + EDGE].copy_from_slice(&gate.known[source..source + EDGE]);
            for (to, &from) in grid.flags[dest..dest + EDGE].iter_mut().zip(&gate.flags[source..source + EDGE]) { *to = u16::from(from); }
        }
    }
    Ok((grid, hybrid_collision_origin(cell)))
}

pub fn hybrid_collision_origin(cell: d2r_map::generation::hybrid::Cell) -> [f32; 2] {
    use d2r_map::generation::hybrid::{PIECE_HD, neighbour_at};
    neighbour_at(cell, 0).0.map(|a| (a * PIECE_HD) as f32)
}

/// BRIDGE producer (see module docs): produced bytes of the 8 pinned
/// native-host17 windows (6 base manifest rows + 2 append rows) read from disk
/// on the producer threads; `None` for any other key. Returns the producer and
/// its window keys (the default seed set).
pub fn pinned_bridge(root: &Path, owner_rel: &str, owner_sha: &str, extra_rows: &[&str]) -> Result<(Producer, Vec<WindowKey>), Any> {
    let input = root.join(owner_rel);
    let owner_bytes = std::fs::read(&input)?;
    if format!("{:x}", Sha256::digest(&owner_bytes)) != owner_sha {
        return Err("exact native-host17 source owner changed".into());
    }
    let owner: Value = serde_json::from_slice(&owner_bytes)?;
    let manifest: Value = serde_json::from_slice(&std::fs::read(owner["active"]["runtimeStorage"]["manifest"]["path"].as_str().ok_or("manifest path")?)?)?;
    let mut rows: BTreeMap<WindowKey, Value> = BTreeMap::new();
    for (k, v) in manifest["windows"].as_object().ok_or("windows")? {
        rows.insert(WindowKey::parse(k)?, v.clone());
    }
    let dir: PathBuf = input.parent().ok_or("owner parent")?.to_path_buf();
    for k in extra_rows {
        rows.insert(WindowKey::parse(k)?, serde_json::from_slice(&std::fs::read(dir.join(format!("{k}-row.json")))?)?);
    }
    let keys: Vec<WindowKey> = rows.keys().copied().collect();
    let rows = Arc::new(rows);
    let producer: Producer = Arc::new(move |key: WindowKey| -> Result<Option<GeneratedWindow>, String> {
        let Some(row) = rows.get(&key) else { return Ok(None) };
        bridge_window(key, row).map(Some).map_err(|e| format!("bridge read {key}: {e}"))
    });
    Ok((producer, keys))
}
/// Same reads as the stream_source equality test: the bank/foliage BMMP2101
/// source packets and the three original files of the pinned row.
fn bridge_window(key: WindowKey, row: &Value) -> Result<GeneratedWindow, Any> {
    let item = |role: &str| -> Result<Value, Any> { row["inputs"].as_array().ok_or("inputs")?.iter().find(|i| i["role"] == role).cloned().ok_or_else(|| format!("role {role}").into()) };
    let packet = |role: &str| -> Result<Arc<[u8]>, Any> { Ok(std::fs::read(item(role)?["provenance"]["sourcePacket"]["path"].as_str().ok_or("source packet path")?)?.into()) };
    let original = |role: &str| -> Result<Arc<[u8]>, Any> { Ok(std::fs::read(item(role)?["reference"]["path"].as_str().ok_or("reference path")?)?.into()) };
    let grass_runtime = original("grass-runtime")?;
    Ok(GeneratedWindow {
        key,
        bank: StreamPacket::Original(packet("bank")?),
        foliage: StreamPacket::Original(packet("foliage")?),
        // The pinned D2GRRUN1 bytes embed the pinned disk path of their grass
        // input; the bridge binds that label (a runtime producer embeds the
        // content label instead; see stream_source notes, AUTHORED rule).
        grass_input_label: Some(runtime_grass_input_label(&grass_runtime)?),
        grass_runtime: grass_runtime.into(),
        grass_input: original("grass-input")?,
        source_wind: original("source-wind")?,
        provenance: json!({"producer":"viewer pinned bridge","label":"BRIDGE: pinned native-host17 region-5 window bytes read from disk until the runtime window producer lands; not newly generated","window":key.to_string()}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_setup_that_hangs_or_panics_ends_as_an_error() {
        let (tx, rx) = mpsc::sync_channel::<(Result<u8, String>, f64)>(1);
        assert!(setup_result(&rx, Instant::now(), Duration::from_millis(20)).0.unwrap_err().contains("did not finish"));
        tx.send((Ok(7), 1.)).unwrap();
        assert_eq!(setup_result(&rx, Instant::now(), Duration::from_millis(20)).0, Ok(7));
        drop(tx);
        assert!(setup_result(&rx, Instant::now(), Duration::from_secs(60)).0.unwrap_err().contains("panicked"));
    }

    #[test]
    fn prewarm_uses_the_same_deadline_as_first_dispatch() {
        let (tx, rx) = mpsc::sync_channel::<(Result<u8, String>, f64)>(1);
        let limit = Duration::from_secs(5);
        let now = Instant::now();
        let started = now - limit;
        assert!(setup_result(&rx, started, limit).0.unwrap_err().contains("did not finish"));
        assert!(now.elapsed() < limit);
        tx.send((Ok(7), 1.)).unwrap();
        assert_eq!(setup_result(&rx, started, limit).0, Ok(7));
    }

    #[test]
    fn terrain_compute_is_replaced_after_a_failed_setup_or_another_root() {
        let compute = |cell: Option<Result<Arc<GpuTerrainCompute>, String>>| LazyCompute {
            root: "a".into(), started: Instant::now(), job: Mutex::new(None),
            cell: cell.map_or_else(OnceLock::new, OnceLock::from), joined: Mutex::new(None),
        };
        let failed = compute(None);
        assert!(failed.get("no worker").err().unwrap().contains("not started"));
        assert!(!failed.usable(Path::new("a")));
        assert!(compute(None).usable(Path::new("a")));
        assert!(!compute(None).usable(Path::new("b")));
        assert!(!compute(Some(Err("no device".into()))).usable(Path::new("a")));
    }

    /// A standing demand with the draw test and the hero's point: on-screen windows by their distance
    /// from the hero, off-screen ones after every on-screen one; without both, the distance from the centre.
    #[test]
    fn standing_demand_ranks_onscreen_windows_nearest_to_the_hero_first() {
        let (under_hero, far_onscreen, offscreen_near_centre) = (standing_rank(900, Some(true), Some(0)), standing_rank(100, Some(true), Some(640)), standing_rank(10, Some(false), Some(200)));
        assert!(under_hero < far_onscreen && far_onscreen < offscreen_near_centre);
        assert_eq!(standing_rank(321, Some(true), None), 321);
        // Only an on-screen window that can still arrive is awaited by a travel's loading screen.
        assert!(onscreen_awaited(false, false, false, Some(true)));
        assert!(!onscreen_awaited(false, false, false, Some(false)) && !onscreen_awaited(false, false, false, None));
        assert!(!onscreen_awaited(true, false, false, Some(true)) && !onscreen_awaited(false, true, false, Some(true)) && !onscreen_awaited(false, false, true, Some(true)));
        assert!(super::super::source::travel_resident(true, false, 3) && !super::super::source::travel_resident(true, true, 3));
        assert!(super::super::source::travel_resident(true, true, 0) && !super::super::source::travel_resident(false, true, 0));
        assert_eq!(standing_rank(321, None, Some(5)), 321);
        // A travel step is longer than one window; a run or flight step is not.
        assert!(super::super::rig::travel_step([1300., 300.]) && !super::super::rig::travel_step([20., 10.]));
    }

    #[test]
    fn live_handoff_waits_for_popped_alias_and_withdraws_old_pending() {
        let p: Producer = Arc::new(|_| Ok(None));
        let g = Generated::start(&json!({"test":"hybrid alias retirement"}), "none", p, 1, 22, 1 << 31).unwrap();
        let popped = WindowKey::new(-16, 0).unwrap();
        let pending = WindowKey::new(-32, 16).unwrap();
        let unrelated = WindowKey::new(256, 0).unwrap();
        {
            let mut q = g.shared.queue.lock().unwrap();
            q.stopping = true;
            q.pending.extend([pending, unrelated]);
            q.inflight.insert(popped);
        }
        g.shared.wake.notify_all();
        let cells = BTreeSet::from([Cell::for_window(popped)]);
        assert_eq!(g.hybrid_alias_inflight(&cells), BTreeSet::from([popped]));
        assert_eq!(g.hybrid_live_keys(), [popped, unrelated]);
        g.shared.queue.lock().unwrap().inflight.remove(&popped);
        assert!(g.hybrid_alias_inflight(&cells).is_empty());
        g.shutdown();
    }

    #[test]
    fn demand_box_queues_corridor_windows_nearest_first() {
        let p: Producer = Arc::new(|_| Ok(None));
        let g = Generated::start(&json!({"test":"viewer generated demand"}), "none", p, 1, 8, 1 << 31).unwrap();
        // Stop the thread from consuming the queue so it can be inspected.
        g.shared.queue.lock().unwrap().stopping = true;
        g.shared.wake.notify_all();
        g.request_area([2240., -400., 2560., 1000.], &|k| k == "240-16");
        let q: Vec<String> = g.shared.queue.lock().unwrap().pending.iter().map(|k| k.to_string()).collect();
        // Corridor only (z tiles 0..64), catalogued 240-16 excluded, nearest to the centre first.
        assert!(q.iter().all(|k| WindowKey::parse(k).map(|w| (0..64).contains(&w.z)).unwrap()));
        assert!(!q.contains(&"240-16".to_string()));
        // 7 corridor windows qualify; the queue holds at most PRODUCE_AHEAD_MAX of them (A1: 2).
        assert_eq!(q.len(), (2 * 4 - 1).min(produce_ahead()));
        assert!(q[0] == "224-16" || q[0] == "224-32" || q[0] == "240-32");
        g.shutdown();
    }
    /// arrow B (root 22:37): cold p2 22:33 order. The east corners 160-x were inside the footprint
    /// box (sweep 0) but off screen; 96-48 lay in the walk direction (sweep 1800 ms). Before: corners
    /// first. With the draw test: 96-48 first, corners after every swept window, never-reached last.
    #[test]
    fn offscreen_corners_produced_after_the_walk_direction() {
        let corner = producer_rank(Some(0), 300, Some(false));
        let ahead = producer_rank(Some(1800), 600, Some(true));
        let onscreen_now = producer_rank(Some(0), 100, Some(true));
        let never = producer_rank(None, 50, Some(false));
        assert_eq!(producer_rank(Some(0), 300, None), 0, "without the draw test: the former rank (sweep 0)");
        assert!(onscreen_now < ahead && ahead < corner && corner < never, "{onscreen_now} {ahead} {corner} {never}");
        assert!(producer_rank(Some(44_999), 0, Some(true)) < corner, "every swept window (< 45 s) before a corner");
    }

    #[test]
    fn hybrid_camera_queue_uses_forecast_rank_and_rejects_unreached_windows() {
        let p: Producer = Arc::new(|_| Ok(None));
        let g = Generated::start(&json!({"test":"hybrid camera demand order"}), "none", p, 1, 8, 1 << 31).unwrap();
        g.shared.queue.lock().unwrap().stopping = true;
        g.shared.wake.notify_all();
        let area = [2240., -400., 2560., 1000.];
        let forecast = |bounds: &[f32; 4]| match (bounds[0], bounds[1]) {
            (2400., 320.) => Some(500),
            (2240., 320.) => Some(3000),
            _ => None,
        };
        g.request_area_moving(area, Some((area, [-32., 0.])), Some(CameraDemand::HybridArrival(&forecast)), &|_| false);
        let actual: Vec<_> = g.shared.queue.lock().unwrap().pending.iter().map(WindowKey::to_string).collect();
        assert_eq!(actual, ["240-32", "224-32"][..produce_ahead().min(2)]);
        g.shutdown();
    }

    #[test]
    fn live_handoff_stationary_production_matches_the_gpu_lending_plan() {
        let p: Producer = Arc::new(|_| Ok(None));
        let mut g = Generated::start(&json!({"test":"hybrid handoff production order"}), "none", p, 1, 8, 1 << 31).unwrap();
        g.shared.queue.lock().unwrap().stopping = true;
        g.shared.wake.notify_all();
        let area = [2240., 160., 2560., 480.];
        let stage = WindowKey::new(-256, 32).unwrap();
        let current = WindowKey::new(240, 32).unwrap();
        let forecast = |bounds: &[f32; 4]| match (bounds[0], bounds[1]) {
            (2240., 160.) => Some(0),
            (2240., 320.) => Some(3000),
            (2400., 320.) => Some(5500),
            _ => None,
        };
        let check = |g: &Generated, front: &[&str], exclude: &str| {
            g.request_area_moving(area, None, Some(CameraDemand::HybridArrival(&forecast)), &|_| false);
            let queue = g.shared.queue.lock().unwrap();
            let order: Vec<_> = queue.pending.iter().map(WindowKey::to_string).collect();
            let expected = &front[..front.len().min(produce_ahead())];
            assert_eq!(order.iter().map(String::as_str).collect::<Vec<_>>(), expected);
            assert!(!order.iter().any(|key| key == exclude));
        };

        g.hybrid_handoff_keys(vec![stage], Some(BTreeSet::new()));
        check(&g, &["224-16", "-256-32"], "224-32");
        g.hybrid_handoff_keys(vec![stage], Some(BTreeSet::from([current])));
        check(&g, &["224-16", "240-32", "-256-32"], "224-32");
        g.hybrid_handoff_keys(vec![stage], None);
        check(&g, &["224-16", "224-32", "240-32", "-256-32"], "240-16");
        g.hybrid_handoff_keys(Vec::new(), None);
        check(&g, &["224-16", "224-32", "240-32"], "-256-32");
        g.shutdown();
    }

    #[test]
    fn hybrid_equal_preview_ranks_go_nearest_to_the_player_first() {
        let p: Producer = Arc::new(|_| Ok(None));
        let mut g = Generated::start(&json!({"test":"hybrid preview tie"}), "none", p, 1, 8, 1 << 31).unwrap();
        g.shared.queue.lock().unwrap().stopping = true;
        g.shared.wake.notify_all();
        let area = [2240., 160., 2560., 480.];
        let forecast = |bounds: &[f32; 4]| match (bounds[0], bounds[1]) {
            (2240., 160.) | (2400., 320.) => Some(60_000),
            _ => None,
        };
        // The player's own support rows are already held.
        let held = |name: &str| WindowKey::parse(name).is_ok_and(|k| k.to_string().split('-').last().is_some_and(|z| z.parse::<i64>().is_ok_and(|z| z >= 64)));
        let order = |g: &Generated| {
            g.request_area_moving(area, None, Some(CameraDemand::HybridArrival(&forecast)), &held);
            g.shared.queue.lock().unwrap().pending.iter().map(WindowKey::to_string).collect::<Vec<_>>()
        };
        assert_eq!(order(&g), ["224-16", "240-32"]);
        g.set_hybrid_player(Some([2320., 800.]));
        assert_eq!(order(&g), ["240-32", "224-16"]);
        g.set_hybrid_stopped(true);
        assert!(g.hybrid_stopped());
        g.shutdown();
    }

    #[test]
    fn hybrid_launch_preview_finishes_after_one_window_of_player_motion() {
        let p: Producer = Arc::new(|_| Ok(None));
        let g = Generated::start(&json!({"test":"hybrid launch"}), "none", p, 1, 8, 1 << 31).unwrap();
        assert!(!g.hybrid_launch_near([-5., -12.]));
        g.begin_hybrid_launch([-5., -12.]);
        assert!(g.hybrid_launch_near([-5., -12.]));
        assert!(g.hybrid_launch_near([154., -12.]));
        assert!(!g.hybrid_launch_near([155., -12.]));
        assert!(!g.hybrid_launch_near([-5., -12.]));
        g.shutdown();
    }
}

#[cfg(test)]
mod close_plan_tests {
    use super::*;

    /// world level lifecycle (CPU, authored values, no game data): within one world the first play start and level
    /// list win (as with the earlier OnceLocks); a closed plan forgets them, so the next world (an act change: Act I
    /// Rogue Encampment, then Act II Lut Gholein) sets its own. No engine and no hybrid route are set in this test.
    #[test]
    fn close_plan_forgets_the_first_worlds_start_and_levels() {
        assert!(!plan_open());
        play_start_set([1., 2.]);
        play_start_set([3., 4.]);
        assert_eq!(play_start_get(), Some([1., 2.]));
        plan_levels_set(vec![("Rogue Encampment".into(), [0, 0, 8, 8])]);
        plan_levels_set(vec![("Blood Moor".into(), [0, 0, 1, 1])]);
        assert_eq!(plan_levels()[0].0, "Rogue Encampment");
        close_plan().unwrap();
        assert_eq!(play_start_get(), None);
        assert!(plan_levels().is_empty());
        assert_eq!(d2r_map::generation::world::plan_tiles(), None);
        play_start_set([5., 6.]);
        plan_levels_set(vec![("Lut Gholein".into(), [0, 0, 8, 8])]);
        assert_eq!(play_start_get(), Some([5., 6.]));
        assert_eq!(plan_levels()[0].0, "Lut Gholein");
        close_plan().unwrap();
        assert!(plan_levels().is_empty());
    }
}

#[cfg(test)]
mod ramp_tests {
    use super::*;

    fn q(inflight: &[(i64, i64)], start: &[(i64, i64)], ramp_cap: usize) -> Queue {
        let k = |&(x, z): &(i64, i64)| WindowKey::new(x, z).unwrap();
        Queue { pending: VecDeque::new(), inflight: inflight.iter().map(k).collect(), stopping: false, held: 0, catalogued: None, cap: 64, unbound: 0, bind_cap: usize::MAX, ramp_cap, start: start.iter().map(k).collect() }
    }

    #[test]
    fn live_handoff_catalogue_last_seat_survives_cancel_retry_and_undrained_completion() {
        let mut queue = q(&[], &[], usize::MAX);
        queue.cap = 22;
        let known: BTreeSet<_> = (0..21).map(|i| WindowKey::new(i * 16, 0).unwrap()).collect();
        let old = *known.first().unwrap();
        let a = WindowKey::new(-16, 0).unwrap();
        let b = WindowKey::new(-32, 0).unwrap();
        queue.catalogued = Some(known);
        queue.pending.extend([a, b]);
        assert!(queue.has_catalogue_seat(&a));
        assert!(!queue.has_catalogue_seat(&b));
        assert!(queue.has_catalogue_seat(&old), "readmission needs no additional seat");
        queue.pending.pop_front(); // cancel the first pending request
        assert!(queue.has_catalogue_seat(&b));
        queue.inflight.insert(queue.pending.pop_front().unwrap());
        queue.pending.push_back(a);
        assert!(!queue.has_catalogue_seat(&a), "completed but undrained is still reserved");
        queue.inflight.remove(&b); // failed completion releases its reservation
        assert!(queue.has_catalogue_seat(&a));
        queue.inflight.insert(queue.pending.pop_front().unwrap());
        queue.catalogued.as_mut().unwrap().insert(a); // publish and transfer reservation
        queue.inflight.remove(&a);
        queue.pending.push_back(b);
        assert!(!queue.has_catalogue_seat(&b));
        queue.catalogued.as_mut().unwrap().remove(&old);
        assert!(queue.has_catalogue_seat(&b), "one retirement admits the retry");
    }

    #[test]
    fn live_handoff_concurrent_workers_cannot_take_the_same_last_seat() {
        let mut queue = q(&[], &[], usize::MAX);
        queue.cap = 22;
        queue.catalogued = Some((0..21).map(|i| WindowKey::new(i * 16, 0).unwrap()).collect());
        queue.pending.extend([WindowKey::new(-16, 0).unwrap(), WindowKey::new(-32, 0).unwrap()]);
        let queue = Mutex::new(queue);
        let start = std::sync::Barrier::new(2);
        let winners = std::thread::scope(|scope| {
            let take = || {
                start.wait();
                let mut q = queue.lock().unwrap();
                let key = q.pending.front().copied().filter(|key| q.room_for(key))?;
                q.pending.pop_front();
                q.inflight.insert(key);
                Some(key)
            };
            let other = scope.spawn(take);
            let own = take();
            [own, other.join().unwrap()].into_iter().flatten().count()
        });
        assert_eq!(winners, 1);
        let q = queue.lock().unwrap();
        assert_eq!(q.catalogued.as_ref().unwrap().len() + q.inflight.len(), 22);
        assert_eq!(q.pending.len(), 1);
    }

    #[test]
    fn the_bound_holds_other_windows_but_never_starves_production() {
        let w = WindowKey::new(32, 0).unwrap();
        // nothing in flight: always room (cap >= 1), so production never stops
        assert!(q(&[], &[], 1).room_for(&w));
        // one in flight: the next non-start window waits for it
        assert!(!q(&[(0, 0)], &[], 1).room_for(&w));
        assert!(q(&[(0, 0)], &[], 2).room_for(&w));
        // lifted
        assert!(q(&[(0, 0), (16, 0)], &[], usize::MAX).room_for(&w));
    }

    #[test]
    fn start_set_windows_keep_every_producer_while_priming() {
        let w = WindowKey::new(32, 0).unwrap();
        assert!(q(&[(0, 0)], &[(32, 0)], 1).room_for(&w));
        // the catalogue and bind-rate bounds still apply to start windows
        let mut full = q(&[(0, 0)], &[(32, 0)], 1);
        full.cap = 1;
        assert!(!full.room_for(&w));
    }

    #[test]
    fn the_switch_reads_zero_as_off() {
        assert_eq!(ramp_producers_from(None), Some(RAMP_PRODUCERS));
        assert_eq!(ramp_producers_from(Some("0")), None);
        assert_eq!(ramp_producers_from(Some("2")), Some(2));
        assert_eq!(ramp_producers_from(Some("x")), Some(RAMP_PRODUCERS));
    }
}

#[cfg(test)]
mod arrival_tests {
    #[test]
    fn native_summit_objects_have_one_visual_owner() {
        for rec in 583..=586 {
            assert!(super::live_summit_object(true, 137, Some(rec)));
            assert!(!super::live_summit_object(false, 137, Some(rec)));
            assert!(!super::live_summit_object(true, 120, Some(rec)));
        }
        for rec in [60, 474, 475, 476, 546] {
            assert!(!super::live_summit_object(true, 137, Some(rec)));
        }
    }

    #[test]
    fn the_arrival_counts_only_inside_a_plan_level() {
        // plan 1+2+3+4+17 of the live run: Cold Plains at tiles [16, 136] size [80, 80]
        let levels = vec![("Rogue Encampment".to_owned(), [56, 0, 56, 40]), ("Cold Plains".to_owned(), [16, 136, 80, 80])];
        assert!(super::inside_levels([736., 1496.], &levels));
        assert!(!super::inside_levels([100., 100.], &levels));
        assert!(!super::inside_levels([-5., 1496.], &levels));
    }

    #[test]
    fn seed_threads_parses_default_and_rollback() {
        assert_eq!(super::seed_threads_for(2, None), 8);
        assert_eq!(super::seed_threads_for(2, Some("5")), 5);
        assert_eq!(super::seed_threads_for(2, Some("0")), 2);
        assert_eq!(super::seed_threads_for(10, None), 10);
    }
}

#[cfg(test)]
mod plan_identity_tests {
    use super::*;
    use std::sync::RwLock;

    #[test]
    fn reopened_plan_invalidates_completed_and_failed_regions() {
        let engine = RwLock::new(None);
        let slot = PlanSlot::new(&engine);
        assert!(slot.snapshot().is_none());
        let mut allocation = Arc::new("north");
        slot.install(&allocation);
        let (first, held) = slot.snapshot().unwrap();
        assert_ne!(first, 0);
        slot.install(&Arc::new("ignored"));
        assert_eq!(slot.snapshot().unwrap(), (first, held.clone()));
        let cached = [(first, Some(*held)), (first, None)];
        drop(held);
        *engine.write().unwrap() = None;
        assert!(slot.snapshot().is_none());
        // Change the payload in place, with no remaining owner in either cache entry.
        *Arc::get_mut(&mut allocation).unwrap() = "south";
        slot.install(&allocation);
        let (next, current) = slot.snapshot().unwrap();
        assert_eq!(*current, "south");
        assert_ne!(next, 0);
        assert!(cached.iter().all(|(id, _)| *id != next));
    }

    #[test]
    fn concurrent_install_keeps_one_pair_and_reopen_retires_held_work() {
        let engine = RwLock::new(None);
        let slot = PlanSlot::new(&engine);
        let barrier = std::sync::Barrier::new(2);
        let (first, held) = std::thread::scope(|scope| {
            let (slot, barrier) = (&slot, &barrier);
            let open = move |value| {
                barrier.wait();
                slot.install(&Arc::new(value));
                slot.snapshot().unwrap()
            };
            let other = scope.spawn(move || open(1));
            let winner = open(2);
            assert_eq!(other.join().unwrap(), winner);
            winner
        });
        let (release, wait) = mpsc::channel();
        std::thread::scope(|scope| {
            let plan = &slot;
            let late = scope.spawn(move || {
                wait.recv().unwrap();
                let mut waiting = Some((first, None));
                plan.publish(&mut waiting, first, *held);
                assert_eq!(waiting, Some((first, None)), "B has not requested regions yet");
                let next = plan.snapshot().unwrap().0;
                let mut ready = Some((next, None));
                plan.publish(&mut ready, next, 3);
                plan.publish(&mut ready, first, *held);
                assert_eq!(ready, Some((next, Some(3))));
            });
            *engine.write().unwrap() = None;
            slot.install(&Arc::new(3));
            release.send(()).unwrap();
            late.join().unwrap();
            assert_eq!(*slot.snapshot().unwrap().1, 3);
        });
    }

    #[test]
    fn unpublished_regions_require_both_an_open_plan_and_a_matching_request() {
        let engine = RwLock::new(None);
        let slot = PlanSlot::new(&engine);
        slot.install(&Arc::new(1));
        let first = slot.snapshot().unwrap().0;
        let mut state = Some((first, None));
        *engine.write().unwrap() = None;
        slot.publish(&mut state, first, 10);
        assert_eq!(state, Some((first, None)));
        slot.install(&Arc::new(2));
        let next = slot.snapshot().unwrap().0;
        slot.publish(&mut state, next, 20);
        assert_eq!(state, Some((first, None)));
        state = Some((next, None));
        slot.publish(&mut state, next, 20);
        assert_eq!(state, Some((next, Some(20))));
    }

    #[test]
    fn exhausted_identity_does_not_wrap_or_install_an_engine() {
        let engine = RwLock::new(None);
        let slot = PlanSlot::new(&engine);
        slot.serial.store(usize::MAX, std::sync::atomic::Ordering::Relaxed);
        assert!(std::panic::catch_unwind(|| slot.install(&Arc::new(1))).is_err());
        assert!(slot.snapshot().is_none());
    }

    #[test]
    #[ignore = "run alone with installed data and no active host"]
    fn installed_wall_regions_have_a_distinct_owner_after_reopen() {
        use d2r_map::generation::window_producer::{ProducerError, Result as ProducerResult, TerrainCompute};
        struct GeometryOnly;
        impl TerrainCompute for GeometryOnly {
            fn compute(&self, _: &[u8]) -> ProducerResult<d2r_map::generation::window_packets::RingOutputs> {
                Err(ProducerError::Unresolved("geometry only".into()))
            }
            fn label(&self) -> String { "offline world".into() }
        }
        let _game = d2r_assets::gamefiles::require();
        let root = std::path::PathBuf::from(std::env::var_os("D2R_ROOT").expect("set D2R_ROOT to the workspace root"));
        let build = || Arc::new(chaos_engine_with_compute(&root, Arc::new(GeometryOnly)).unwrap());
        let wait_for_regions = || {
            let start = std::time::Instant::now();
            loop {
                if let Some(regions) = wall2_regions() { break regions; }
                assert!(start.elapsed().as_secs() < 25, "missing wall regions");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        assert_eq!(plan_id(), 0);
        let a = build();
        OPEN_PLAN.install(&a);
        let first = plan_id();
        let regions = wait_for_regions();
        let preview = build();
        assert_eq!(plan_id(), first);
        assert!(Arc::ptr_eq(&a, &plan_engine().unwrap()));
        assert!(Arc::ptr_eq(&regions, &wait_for_regions()));
        close_plan().unwrap();
        assert_eq!(plan_id(), 0);
        assert!(wall2_regions().is_none());
        // Reinstall the very same allocation. Close must revoke the earlier generation.
        OPEN_PLAN.install(&a);
        assert_ne!(plan_id(), first);
        assert!(wall2_regions().is_none());
        let next = wait_for_regions();
        assert!(!Arc::ptr_eq(&regions, &next));
        assert_eq!((next.wall_tiles(), next.rooms()), (regions.wall_tiles(), regions.rooms()));
        assert!(Arc::ptr_eq(&a, &plan_engine().unwrap()));
        drop(preview);
        close_plan().unwrap();
        assert_eq!(plan_id(), 0);
    }
}
