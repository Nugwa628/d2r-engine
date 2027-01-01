//! 908 per-piece scene effects for generated windows (map-viewer `--generated`).
//!
//! The pinned viewer path reads the from_window_sources region-5 `assembly.json` once: the
//! 893 plane census, the 887 map VFX index and object effects of the START windows,
//! and the 886 region environment index. Generated windows have one assembly per
//! piece (region coordinates, absolute HD x = `640*i + ...`, any `i64` index). This
//! module derives, per piece, the already verified per-piece products
//!
//! * [`PieceEnvironment`] (886 `AreaIndex` over the piece subset),
//! * [`PieceVfx`] (887 `VfxDefinitionComponent` placements),
//! * [`PiecePlanes`] (893 plane placements),
//! * object effects: the unchanged objects-domain hook
//!   [`mp::object_effects_where`] over the piece's `units[]`, labelled with the
//!   pinned formula at the global units row (see below),
//!
//! and keeps them in step with the catalogue of streamed windows
//! ([`GeneratedScene::sync`]): a window that streams in is applied once the
//! pieces it may draw from (`p-1..=p+1`) are resolved (built, or reported absent
//! by the [`PieceSource`]); a window that streams out is removed; a piece no
//! catalogued window needs any more is dropped. Each sync returns the per-window
//! VFX placements and object effects to add/remove (`ParticleStreamer::set_window` /
//! `remove_window`) and whether the joined [`PieceEnvironmentSet`] changed
//! (`MapEnvironment::set_generated`, fades keyed by `box_keys`); the plane list
//! for the 893 collector is [`GeneratedScene::placed_planes`].
//!
//! Equality (CPU tests below, original data): for the 8 bridge windows the
//! per-piece path yields the same VFX placements, plane placements, object effects
//! (labels, ids and host-policy seed words included) and environment as the
//! region-5 `assembly.json` path of the pinned viewer.
//!
//! AUTHORED host rules (not original behaviour):
//! * neighbour set `p-1..=p+1` for VFX, objects and planes
//!   (`piece_vfx::window_pieces`, `piece_reflections::needed_pieces`);
//! * environment = the joined index of the resident pieces (the pieces catalogued
//!   windows need); a focus in a non-resident piece resolves to the act table, as
//!   the region index does outside region-5;
//! * planes = the region-order (class, piece, row) union of the 893 in-bounds sets
//!   of the applied windows (the pinned census holds every region-5 placement);
//! * object effect identity: the pinned label is a project pipeline convention,
//!   not game data: `object_effects` names a unit by its row in the region
//!   assembly `units[]` (entity `object{class}@units[{row}]`, id
//!   `0x8000_0000_0000_0000 | row`, source `assembly units[{row}] objects.txt id
//!   {class} ({def})`), and the root seed word is the 887b HOST POLICY
//!   FNV-1a32(source#entity_id@x,z) (the native root provider is UNRESOLVED, 887r
//!   A.3; no evidence links it to unit ids or map data). The region assembly
//!   `units[]` is the concatenation of the piece layouts' `units[]` for pieces
//!   0, 1, 2, ... (`assemble` copies `layout.units`), so a generated unit gets the
//!   SAME formula at the global row `offset(p) + k`, with `offset(p)` = the sum of
//!   the unit counts of pieces `0..p` (pieces >= 0; equal to the pinned labels and
//!   seeds for region-5, tested). Negative pieces: `offset(p) = -(sum of the unit
//!   counts of pieces p..-1)` (AUTHORED deterministic extension; the row is
//!   negative and the id keeps the low 63 bits of its two's complement). A piece
//!   whose offset needs an absent piece fails (UNRESOLVED);
//! * windows outside the corridor (z tiles outside 0..64) get no effects (2-D
//!   corridor policy UNRESOLVED upstream).
//!
//! BRIDGE ([`pinned_bridge_pieces`]): until the runtime window producer hands its
//! piece records to the viewer, the piece source returns from_window_sources source-world
//! `chunk-{i}.json` layouts assembled by the Rust `generation::assembly` (the input
//! the per-piece equality tests use) for the chunks that exist (0..4), `None`
//! otherwise. A runtime source passes `PieceRecord::assembly` instead.
use crate::map_environment::BLOOD_MOOR;
use crate::map_particles::{self as mp, ObjectEffect};
use crate::{Error, Result, need};
use d2r_map::generation::assembly::{AssembledPiece, AssemblyInputs, DefinitionReader, InstalledCatalog, PresetFiles, Roots, assemble_typed, join_piece};
use d2r_map::generation::piece_environment::{BoxKey, PieceEnvironment, PieceEnvironmentSet};
use d2r_map::generation::piece_reflections::{self as pr, PiecePlanes, PlaneModels};
use d2r_map::generation::piece_vfx::{self as pv, PieceVfx};
use d2r_map::generation::world::{Corridor, ORIGIN_TILE, window_piece};
use d2r_map::map_vfx::{VfxPlacement, WindowKey};
use d2r_map::reflective_planes::PlacedPlanes;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

fn bad(x: impl ToString) -> Error {
    Error::Invalid(format!("map_pieces: {}", x.to_string()))
}

type Lookup<T> = Arc<dyn Fn(i64) -> std::result::Result<Option<T>, String> + Send + Sync>;
pub type HybridNeighbours = Arc<dyn Fn(d2r_map::generation::hybrid::Cell) -> std::result::Result<u16, String> + Send + Sync>;

/// Per-piece inputs by index, `Ok(None)` when the source has no such piece.
/// Called from worker threads; must be deterministic and thread safe.
#[derive(Clone)]
pub struct PieceSource {
    /// Act and level IDs of a placement plan. The corridor and pinned bridge supply neither.
    pub area: Option<(u32, u32)>,
    /// Piece assembly (region coordinates; typed, shared with the producer's piece cache).
    pub assembly: Lookup<Arc<AssembledPiece>>,
    /// Row count of the piece layout's `units[]` (= the assembly's `units[]`);
    /// needed for the global units row of later pieces (object effect labels).
    pub unit_count: Lookup<usize>,
    pub hybrid: Option<HybridNeighbours>,
}

/// Scene inputs derived from one piece assembly (immutable; shared via `Arc`).
pub struct PieceScene {
    pub index: i64,
    pub environment: Arc<PieceEnvironment>,
    pub vfx: PieceVfx,
    pub planes: PiecePlanes,
    pub withheld_planes: Vec<String>,
    /// Object effects of the piece's `units[]`, labelled at the global units row.
    pub objects: Vec<ObjectEffect>,
    /// receives_decals: the piece's `DecalDefinitionComponent` entities (empty with
    /// `D2R_PRESET_DECALS=0`).
    pub decals: crate::world_host::preset_table::DecalList,
    pub build_ms: f64,
}

/// `object_effects` id flag (its id is `OBJECT_ID | units row`).
const OBJECT_ID: u64 = 0x8000_0000_0000_0000;

/// Relabel one object effect built over a piece's own `units[]` (so
/// `id & !OBJECT_ID` is the piece-local row k) with the `object_effects`
/// formula at the global row `offset + k`.
fn global_object(offset: i64, mut o: ObjectEffect) -> Result<ObjectEffect> {
    need(o.placement.id & OBJECT_ID != 0, "object id flag")?;
    let k = (o.placement.id & !OBJECT_ID) as i64;
    let g = offset.checked_add(k).ok_or_else(|| bad("units row overflow"))?;
    let (tag, src) = (format!("@units[{k}]"), format!("assembly units[{k}] "));
    need(o.placement.entity.ends_with(&tag) && o.placement.source.starts_with(&src), "object label")?;
    o.placement.entity = format!("{}@units[{g}]", &o.placement.entity[..o.placement.entity.len() - tag.len()]);
    o.placement.source = format!("assembly units[{g}] {}", &o.placement.source[src.len()..]);
    o.placement.id = OBJECT_ID | (g as u64 & !OBJECT_ID);
    Ok(o)
}

/// Run `PieceScene` sub-tasks (environment, VFX, reflective planes, object effects)
/// in parallel and reuse a process-wide `PlaneModels` cache across warps (`D2R_PIECE_SCENE_PAR=0` off).
pub fn piece_scene_par_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| piece_scene_par_for(std::env::var("D2R_PIECE_SCENE_PAR").ok().as_deref()))
}

fn piece_scene_par_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

static PLANE_MODELS_CACHE: Mutex<Option<BTreeMap<Vec<PathBuf>, Arc<PlaneModels>>>> = Mutex::new(None);

fn shared_plane_models(roots: Vec<PathBuf>) -> Arc<PlaneModels> {
    if !piece_scene_par_on() || !d2r_map::generation::piece_reflections::plane_models_global_on() {
        return PlaneModels::from_roots(roots);
    }
    if let Ok(mut guard) = PLANE_MODELS_CACHE.lock() {
        let map = guard.get_or_insert_with(BTreeMap::new);
        if let Some(cached) = map.get(&roots) {
            return cached.clone();
        }
        let created = PlaneModels::from_roots(roots.clone());
        map.insert(roots, created.clone());
        return created;
    }
    PlaneModels::from_roots(roots)
}

#[derive(Clone, Copy)]
enum PlanePolicy {
    World,
    Frontend { horizontal: bool },
}

impl PieceScene {
    /// `units_offset`: global units row of the piece's first unit (see module docs).
    pub fn from_assembly(repo: &Path, index: i64, a: &AssembledPiece, units_offset: i64, anchor: [f64; 3], models: &PlaneModels, area: Option<(u32, u32)>) -> Result<Self> {
        Self::from_source_assembly(repo, index, a, units_offset, anchor, models, area, false, PlanePolicy::World)
    }

    fn from_source_assembly(
        repo: &Path, index: i64, a: &AssembledPiece, units_offset: i64, anchor: [f64; 3], models: &PlaneModels,
        area: Option<(u32, u32)>, hybrid: bool, plane_policy: PlanePolicy,
    ) -> Result<Self> {
        let t0 = Instant::now();
        let (act, level) = area.unwrap_or(BLOOD_MOOR);
        // Withhold rotated/scaled reflective-plane rows on piece 0 so town
        // plans succeed and waypoint flames / braziers apply (`D2R_PLANES_WITHHOLD_A{2,3,5}_1204=0` off).
        let withhold = index == 0 && (
            (act == 1 && std::env::var("D2R_PLANES_WITHHOLD_A2").map_or(true, |v| v.trim() != "0"))
            || (act == 2 && std::env::var("D2R_PLANES_WITHHOLD_A3").map_or(true, |v| v.trim() != "0"))
            || act == 3
            || (act == 4 && std::env::var("D2R_PLANES_WITHHOLD_A5").map_or(true, |v| v.trim() != "0"))
        );
        let build_env = || -> Result<(Arc<PieceEnvironment>, f64)> {
            let s = Instant::now();
            let environment = if hybrid { PieceEnvironment::from_hybrid_piece(index, a, act, level) }
                else { PieceEnvironment::from_piece(index, a, act, level) };
            Ok((Arc::new(environment.map_err(|e| bad(format!("piece {index} environment: {e}")))?), s.elapsed().as_secs_f64() * 1e3))
        };
        let build_vfx = || -> Result<(PieceVfx, f64)> {
            let s = Instant::now();
            let vfx = PieceVfx::from_piece_runtime(index, a, anchor).map_err(|e| bad(format!("piece {index} vfx: {e}")))?;
            Ok((vfx, s.elapsed().as_secs_f64() * 1e3))
        };
        let build_planes = || -> Result<((PiecePlanes, Vec<String>, Option<d2r_map::generation::piece_reflections::PlaneStageTiming>), f64)> {
            let s = Instant::now();
            // Frontend stages can occupy any piece. Turning off horizontal retention
            // still reports unsupported rows without dropping the stage's other effects.
            let (withhold, rotated) = match plane_policy {
                PlanePolicy::Frontend { horizontal } => (true, horizontal),
                PlanePolicy::World => {
                    let rotated = hybrid && index == 0 && d2r_map::reflective_planes::rotated_planes_on();
                    (withhold || rotated, rotated)
                }
            };
            let (planes, withheld_planes, timing) = PiecePlanes::classify_piece_timed(index, a, models, withhold, rotated)
                .map_err(|e| bad(format!("piece {index} planes: {e}")))?;
            if hybrid { planes.check_hybrid_reach() } else { planes.check_reach() }.map_err(|e| bad(format!("piece {index} planes: {e}")))?;
            Ok(((planes, withheld_planes, timing), s.elapsed().as_secs_f64() * 1e3))
        };
        let build_objects = || -> Result<(Vec<ObjectEffect>, f64)> {
            let s = Instant::now();
            if hybrid && crate::world_host::object_fx::forest_altar_fx_enabled() {
                // In connected/hybrid worlds `forest_altar` (objects.txt 81, the sole
                // OBJECTS entry) is spawned by server 0x51 and driven through Neutral/Operating/Opened by
                // `object_fx` (`1204forestaltar`); skip the static state-0 preset duplicate here.
                return Ok((Vec::new(), s.elapsed().as_secs_f64() * 1e3));
            }
            let list = if mp::piece_obj_direct_on() {
                mp::object_effects_from_units(repo, &a.units, &|_| true, true)?
            } else {
                let units = serde_json::to_vec(&json!({ "units": a.units }))?;
                mp::object_effects_where(repo, &units, &|_| true)?
            };
            let objects = list.into_iter().map(|o| global_object(units_offset, o)).collect::<Result<Vec<_>>>()?;
            Ok((objects, s.elapsed().as_secs_f64() * 1e3))
        };
        let par = piece_scene_par_on();
        let ((environment, env_ms), (vfx, vfx_ms), ((planes, withheld_planes, plane_timing), planes_ms), (objects, obj_ms)) = if par {
            let (env_r, vfx_r, planes_r, obj_r) = std::thread::scope(|s| {
                let h_env = s.spawn(build_env);
                let h_vfx = s.spawn(build_vfx);
                let h_obj = s.spawn(build_objects);
                let planes_r = build_planes();
                let env_r = h_env.join().unwrap_or_else(|_| Err(bad("piece environment thread panicked")));
                let vfx_r = h_vfx.join().unwrap_or_else(|_| Err(bad("piece vfx thread panicked")));
                let obj_r = h_obj.join().unwrap_or_else(|_| Err(bad("piece objects thread panicked")));
                (env_r, vfx_r, planes_r, obj_r)
            });
            (env_r?, vfx_r?, planes_r?, obj_r?)
        } else {
            (build_env()?, build_vfx()?, build_planes()?, build_objects()?)
        };
        let build_ms = t0.elapsed().as_secs_f64() * 1e3;
        let split = match plane_timing {
            Some(t) => format!(
                "; s1={:.1} s2={:.1} s3={:.1} s4={:.1} ur={} dm={} ch={} dh={} cm={}",
                t.s1_ms, t.s2_ms, t.s3_ms, t.s4_ms, t.unique_rows, t.distinct_models, t.cache_hits, t.disk_hits, t.casc_misses
            ),
            None => String::new(),
        };
        eprintln!(
            "906 PieceScene piece {index} (act {act} level {level}): {build_ms:.1} ms (env {env_ms:.1}, vfx {vfx_ms:.1}, planes {planes_ms:.1} [{} placed, {} withheld{split}], obj {obj_ms:.1}; par={par})",
            planes.placed.len(),
            withheld_planes.len()
        );
        // Preset decal entities (a failure withholds this piece's decals only).
        let decals = if crate::world_host::preset_decals::preset_decals_on() {
            d2r_map::generation::piece_decals::piece_decals(a, anchor).unwrap_or_else(|e| {
                eprintln!("906 PieceScene piece {index}: preset decals withheld: {e}");
                Vec::new()
            })
        } else {
            Vec::new()
        };
        Ok(Self { index, environment, vfx, planes, withheld_planes, objects, decals: Arc::new(decals), build_ms })
    }
}

/// Builds [`PieceScene`]s from a [`PieceSource`] (model planes cached once).
pub struct PieceBuilder {
    pub repo: PathBuf,
    pub anchor: [f64; 3],
    pub models: Arc<PlaneModels>,
    pub source: PieceSource,
    plane_policy: PlanePolicy,
    /// Unit counts by piece (global units rows; immutable per index).
    unit_counts: Mutex<BTreeMap<i64, usize>>,
}
impl PieceBuilder {
    /// Anchor and model roots as the pinned path (`assembly_anchor`, host census roots).
    pub fn new(repo: &Path, source: PieceSource) -> Result<Self> {
        Ok(Self::from_inputs(repo, source, mp::assembly_anchor(repo)?, shared_plane_models(PlaneModels::host_roots(repo))))
    }
    fn from_inputs(repo: &Path, source: PieceSource, anchor: [f64; 3], models: Arc<PlaneModels>) -> Self {
        Self { repo: repo.into(), anchor, models, source, plane_policy: PlanePolicy::World, unit_counts: Mutex::new(BTreeMap::new()) }
    }
    pub(crate) fn with_frontend_planes(mut self, horizontal: bool) -> Self {
        self.plane_policy = PlanePolicy::Frontend { horizontal };
        self
    }
    fn unit_count(&self, q: i64) -> std::result::Result<usize, String> {
        if let Some(n) = self.unit_counts.lock().map_err(|_| "unit count lock")?.get(&q) {
            return Ok(*n);
        }
        let n = (self.source.unit_count)(q)?.ok_or_else(|| format!("UNRESOLVED: global units row needs absent piece {q}"))?;
        self.unit_counts.lock().map_err(|_| "unit count lock")?.insert(q, n);
        Ok(n)
    }
    /// Global units row of piece `p`'s first unit (module docs).
    pub fn units_offset(&self, p: i64) -> std::result::Result<i64, String> {
        if self.source.hybrid.is_some() {
            let [x, z] = d2r_map::generation::hybrid::Cell::from_engine_index(p).0;
            let x = i16::try_from(x).map_err(|e| e.to_string())? as u16;
            let z = i16::try_from(z).map_err(|e| e.to_string())? as u16;
            return Ok((i64::from(x) << 32) | (i64::from(z) << 16));
        }
        let sum = |r: std::ops::Range<i64>| -> std::result::Result<i64, String> { r.map(|q| self.unit_count(q).map(|n| n as i64)).sum() };
        if p >= 0 { sum(0..p) } else { Ok(-sum(p..0)?) }
    }
    pub fn build(&self, index: i64) -> std::result::Result<Option<Arc<PieceScene>>, String> {
        let t0 = Instant::now();
        let Some(a) = (self.source.assembly)(index)? else { return Ok(None) };
        let units = a.units.as_array().map_or(0, Vec::len);
        if self.source.hybrid.is_some() && units >= (1 << 16) {
            return Err(format!("piece {index}: too many source units for x/z-scoped IDs"));
        }
        if self.source.hybrid.is_none() && let Some(n) = self.unit_counts.lock().map_err(|_| "unit count lock")?.insert(index, units) {
            if n != units {
                return Err(format!("piece {index}: assembly has {units} units, unit_count said {n}"));
            }
        }
        let offset = self.units_offset(index)?;
        let mut p = PieceScene::from_source_assembly(
            &self.repo, index, &a, offset, self.anchor, &self.models, self.source.area, self.source.hybrid.is_some(), self.plane_policy,
        ).map_err(|e| e.to_string())?;
        p.build_ms = t0.elapsed().as_secs_f64() * 1e3;
        Ok(Some(Arc::new(p)))
    }
}

/// Effects of one window that streamed in.
pub struct WindowEffects {
    pub window: WindowKey,
    pub vfx: Vec<VfxPlacement>,
    pub objects: Vec<ObjectEffect>,
}

/// Result of one [`GeneratedScene::sync`].
#[derive(Default)]
pub struct WindowDelta {
    pub added: Vec<WindowEffects>,
    pub removed: Vec<WindowKey>,
    pub pieces_in: Vec<i64>,
    pub pieces_out: Vec<i64>,
    pub absent: Vec<i64>,
    pub failed: Vec<(i64, String)>,
    /// Box keys before the environment re-join (Some only when it changed).
    pub env_rejoin: Option<Vec<BoxKey>>,
}
impl WindowDelta {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.pieces_in.is_empty() && self.pieces_out.is_empty() && self.absent.is_empty() && self.failed.is_empty()
    }
}

type Built = (i64, std::result::Result<Option<Arc<PieceScene>>, String>);

/// Per-piece scene state of the generated catalogue (CPU only).
pub struct GeneratedScene {
    builder: Arc<PieceBuilder>,
    worker: Option<(mpsc::Sender<i64>, mpsc::Receiver<Built>)>,
    piece_jobs: crate::world_host::population::PopulationJobs,
    requested: BTreeSet<i64>,
    pieces: BTreeMap<i64, Arc<PieceScene>>,
    absent: BTreeSet<i64>,
    failed: BTreeMap<i64, String>,
    applied: BTreeSet<WindowKey>,
    env: PieceEnvironmentSet,
    planes: Vec<PlacedPlanes>,
    pub built: u64,
    pub build_ms: Vec<f64>,
}

/// Pieces window `w` may draw from (None: outside the generated corridor).
pub fn window_needs(w: WindowKey) -> Option<[i64; 3]> {
    match window_piece(w.0 as i64, w.1 as i64) {
        Corridor::Inside(_) => Some(pv::window_pieces(w)),
        Corridor::Outside => None,
    }
}

impl Drop for GeneratedScene {
    fn drop(&mut self) {
        self.stop_piece_ingress();
    }
}

/// Placement plans (`area.is_some()`, `hybrid.is_none()`) live entirely in piece `0`;
/// pieces `-1` and `+1` are empty synthetic plans. Skip building those empty neighbour pieces on every
/// placement plan (`D2R_PLAN_SINGLE_PIECE=0`: legacy `[-1, 0, 1]`).
pub fn plan_single_piece_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| plan_single_piece_for(std::env::var("D2R_PLAN_SINGLE_PIECE").ok().as_deref()))
}

fn plan_single_piece_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

fn non_hybrid_pieces_for(window: WindowKey, has_area: bool, single_piece: bool) -> Option<Vec<i64>> {
    let needs = window_needs(window)?;
    if has_area && single_piece {
        Some(vec![0])
    } else {
        Some(Vec::from(needs))
    }
}

impl GeneratedScene {
    fn pieces_for(&self, window: WindowKey) -> Option<Vec<i64>> {
        use d2r_map::generation::hybrid::{Cell, neighbour_at};
        let Some(model) = &self.builder.source.hybrid else {
            return non_hybrid_pieces_for(window, self.builder.source.area.is_some(), plan_single_piece_on());
        };
        let cell = Cell::for_tile(i64::from(window.0), i64::from(window.1));
        let mask = model(cell).ok()?;
        let indices = (0..9).filter(|slot| mask & (1 << slot) != 0)
            .filter_map(|slot| neighbour_at(cell, slot).engine_index().ok()).collect();
        Some(indices)
    }
    pub fn new(builder: PieceBuilder) -> Result<Self> {
        let (act, level) = builder.source.area.unwrap_or(BLOOD_MOOR);
        let env = PieceEnvironmentSet::new(act, level).map_err(bad)?;
        Ok(Self { builder: Arc::new(builder), worker: None, piece_jobs: Default::default(), requested: BTreeSet::new(), pieces: BTreeMap::new(), absent: BTreeSet::new(), failed: BTreeMap::new(), applied: BTreeSet::new(), env, planes: vec![], built: 0, build_ms: vec![] })
    }
    /// Background piece builder for windows produced after start (one thread;
    /// pieces are requested by `sync`, results drained by the next `sync`).
    pub fn start_worker(&mut self) -> Result<()> {
        if self.worker.is_some() { return Ok(()); }
        let (req_tx, req_rx) = mpsc::channel::<i64>();
        let (done_tx, done_rx) = mpsc::channel::<Built>();
        let b = self.builder.clone();
        self.piece_jobs.spawn_checked("viewer-pieces", move |permit| {
            let mut first_panic = None;
            while let Ok(i) = req_rx.recv() {
                if !permit.active() { break; }
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| b.build(i)))
                    .unwrap_or_else(|_| {
                        first_panic.get_or_insert_with(|| format!("piece {i}: builder panic"));
                        Err("piece builder panic".into())
                    });
                if permit.publish(|| done_tx.send((i, result)).is_ok()) != Some(true) { break; }
            }
            first_panic.map_or(Ok(()), Err)
        }).map_err(bad)?;
        self.worker = Some((req_tx, done_rx));
        Ok(())
    }

    pub(crate) fn stop_piece_ingress(&mut self) {
        self.piece_jobs.cancel();
        self.worker.take();
    }

    pub(crate) fn finish_piece_worker(&mut self) -> std::result::Result<(), String> {
        self.stop_piece_ingress();
        self.piece_jobs.finish()
    }

    fn resolved(&self, i: i64) -> bool {
        self.pieces.contains_key(&i) || self.absent.contains(&i) || self.failed.contains_key(&i)
    }
    fn accept(&mut self, (i, r): Built, d: &mut WindowDelta) {
        self.requested.remove(&i);
        match r {
            Ok(Some(p)) => match self.env.insert(p.environment.clone()) {
                Ok(()) => {
                    self.built += 1;
                    self.build_ms.push(p.build_ms);
                    self.pieces.insert(i, p);
                    d.pieces_in.push(i);
                }
                Err(e) => {
                    self.failed.insert(i, format!("environment join: {e}"));
                    d.failed.push((i, format!("environment join: {e}")));
                }
            },
            Ok(None) => {
                self.absent.insert(i);
                d.absent.push(i);
            }
            Err(e) => {
                self.failed.insert(i, e.clone());
                d.failed.push((i, e));
            }
        }
    }
    /// Build the pieces `windows` need synchronously (parallel; start catalogue
    /// and tests). Results are applied by the next `sync`.
    pub fn resolve_blocking(&mut self, windows: &BTreeSet<WindowKey>) -> WindowDelta {
        let need: BTreeSet<i64> = windows.iter().filter_map(|w| self.pieces_for(*w)).flatten().filter(|i| !self.resolved(*i)).collect();
        let b = self.builder.clone();
        let built: Vec<Built> = std::thread::scope(|s| {
            let jobs: Vec<_> = need.iter().map(|&i| (i, s.spawn({ let b = b.clone(); move || b.build(i) }))).collect();
            jobs.into_iter().map(|(i, j)| (i, j.join().unwrap_or_else(|_| Err("piece builder panic".into())))).collect()
        });
        let mut d = WindowDelta::default();
        for r in built {
            self.accept(r, &mut d);
        }
        d
    }
    /// Effects of window `w` from its resident neighbour pieces (region order).
    fn effects(&self, w: WindowKey, near: &[i64]) -> WindowEffects {
        let ps: Vec<&PieceScene> = near.iter().filter_map(|i| self.pieces.get(i)).map(|p| p.as_ref()).collect();
        let vfx_refs: Vec<&PieceVfx> = ps.iter().map(|p| &p.vfx).collect();
        let vfx = pv::window_placements(w, &vfx_refs);
        let objects = ps.iter().flat_map(|p| p.objects.iter().filter(|o| o.placement.window == w).cloned()).collect();
        WindowEffects { window: w, vfx, objects }
    }
    /// Follow the catalogue: apply windows whose pieces are resolved, remove
    /// windows that left it, request missing pieces, drop unneeded pieces.
    pub fn sync(&mut self, catalogued: &BTreeSet<WindowKey>) -> Result<WindowDelta> {
        let mut d = WindowDelta::default();
        let old_keys = self.env.box_keys().to_vec();
        let mut built = vec![];
        if let Some((_, rx)) = &self.worker {
            while let Ok(r) = rx.try_recv() {
                built.push(r);
            }
        }
        for r in built {
            self.accept(r, &mut d);
        }
        for w in self.applied.iter().filter(|w| !catalogued.contains(w)).copied().collect::<Vec<_>>() {
            self.applied.remove(&w);
            d.removed.push(w);
        }
        let needed: BTreeSet<i64> = catalogued.iter().filter_map(|w| self.pieces_for(*w)).flatten().collect();
        if self.builder.source.hybrid.is_some() {
            self.absent.retain(|i| needed.contains(i));
            self.failed.retain(|i, _| needed.contains(i));
        }
        let mut missing = BTreeSet::new();
        let pending: Vec<WindowKey> = catalogued.iter().filter(|w| !self.applied.contains(w)).copied().collect();
        for w in pending {
            let Some(near) = self.pieces_for(w) else {
                self.applied.insert(w);
                d.added.push(WindowEffects { window: w, vfx: vec![], objects: vec![] });
                continue;
            };
            if near.iter().all(|i| self.resolved(*i)) {
                // A failed neighbour blocks the window (reported in `failed`).
                if near.iter().all(|i| !self.failed.contains_key(i)) {
                    self.applied.insert(w);
                    d.added.push(self.effects(w, &near));
                }
            } else {
                missing.extend(near.iter().copied().filter(|i| !self.resolved(*i)));
            }
        }
        if let Some((tx, _)) = &self.worker {
            for i in missing {
                if self.requested.insert(i) {
                    tx.send(i).map_err(|_| bad("piece worker stopped"))?;
                }
            }
        }
        for i in self.pieces.keys().filter(|i| !needed.contains(i)).copied().collect::<Vec<_>>() {
            self.pieces.remove(&i);
            self.env.remove(i).map_err(bad)?;
            d.pieces_out.push(i);
        }
        if !d.pieces_in.is_empty() || !d.pieces_out.is_empty() {
            d.env_rejoin = Some(old_keys);
        }
        if !d.added.is_empty() || !d.removed.is_empty() || d.env_rejoin.is_some() {
            self.planes = self.window_planes()?;
        }
        Ok(d)
    }
    /// Region-order union of the 893 in-bounds sets of the applied windows.
    fn window_planes(&self) -> Result<Vec<PlacedPlanes>> {
        let mut keep = HashSet::new();
        for w in &self.applied {
            let Some(near) = self.pieces_for(*w) else { continue };
            let ps = near.iter().filter_map(|i| self.pieces.get(i)).map(|p| &p.planes);
            let selected = if self.builder.source.hybrid.is_some() {
                pr::window_placed_hybrid(ps, w.0 as i64, w.1 as i64)
            } else {
                pr::window_placed(ps, w.0 as i64, w.1 as i64)
            };
            for e in selected.map_err(bad)? {
                keep.insert(e.record);
            }
        }
        Ok(pr::world_placed(self.pieces.values().map(|p| &p.planes)).into_iter().filter(|e| keep.contains(&e.record)).collect())
    }
    pub fn environment(&self) -> &PieceEnvironmentSet {
        &self.env
    }
    pub fn placed_planes(&self) -> &[PlacedPlanes] {
        &self.planes
    }
    pub fn applied(&self) -> &BTreeSet<WindowKey> {
        &self.applied
    }
    /// receives_decals: decal entities of the resident pieces (piece order, then entity order).
    pub fn piece_decals(&self) -> impl Iterator<Item = &d2r_map::generation::piece_decals::PieceDecal> + '_ {
        self.pieces.values().flat_map(|p| p.decals.iter())
    }
    pub fn decal_lists(&self) -> impl Iterator<Item = &crate::world_host::preset_table::DecalList> + '_ {
        self.pieces.values().map(|p| &p.decals).filter(|l| !l.is_empty())
    }
    pub fn resident_pieces(&self) -> Vec<i64> {
        self.pieces.keys().copied().collect()
    }
    /// A render key cannot acquire a new basis while an older piece build or
    /// its environment/effect entry still owns that local piece index.
    pub fn hybrid_piece_busy(&self, cell: d2r_map::generation::hybrid::Cell) -> bool {
        cell.engine_index().is_ok_and(|i| self.pieces.contains_key(&i) || self.requested.contains(&i))
    }
    pub fn hybrid_live_pieces(&self) -> impl Iterator<Item = d2r_map::generation::hybrid::Cell> + '_ {
        self.pieces.keys().chain(&self.requested).copied().map(d2r_map::generation::hybrid::Cell::from_engine_index)
    }
    /// Effect keys of every resident piece (catalogue checks).
    pub fn effect_keys(&self) -> BTreeSet<String> {
        self.pieces.values().flat_map(|p| p.vfx.placements.iter().map(|x| x.vfx.effect_key()).chain(p.objects.iter().map(|o| o.placement.effect_key()))).collect()
    }
    pub fn receipt(&self) -> Value {
        json!({"label":"908 per-piece environment/VFX/object effects/reflective planes for generated windows (map_pieces)",
            "resident_pieces":self.resident_pieces(),"absent_pieces":self.absent,"failed_pieces":self.failed,"applied_windows":self.applied.len(),
            "requested":self.requested,"built":self.built,"build_ms":self.build_ms,"planes":self.planes.len(),"visual_boxes":self.env.box_keys().len(),
            "withheld_planes":self.pieces.values().flat_map(|p| &p.withheld_planes).collect::<Vec<_>>(),
            "rules":["neighbour pieces p-1..=p+1 (AUTHORED)","environment = joined index of resident pieces (AUTHORED); non-resident focus -> act table",
                "planes = region-order union of applied windows' 893 in-bounds sets (AUTHORED)",
                "object effect labels: pinned object_effects formula at the global units row (sum of preceding pieces' unit counts + local row; pipeline convention; negative pieces AUTHORED extension); seed word = 887b HOST POLICY, native root provider UNRESOLVED",
                "windows outside the corridor: no effects (2-D policy UNRESOLVED)"]})
    }
}

/// BRIDGE piece source (see module docs): from_window_sources source-world chunk layouts
/// assembled by the Rust assembler for the chunks that exist; `None` otherwise.
pub fn pinned_bridge_pieces(repo: &Path) -> Result<PieceSource> {
    let catalog = InstalledCatalog::from_catalog_json(&std::fs::read(repo.join(".local/catalog.json"))?).map_err(bad)?;
    let presets = PresetFiles::from_lvlprest_txt(&std::fs::read_to_string(repo.join("artifacts/blood-moor-map-worker/source/data/global/excel/lvlprest.txt"))?).map_err(bad)?;
    let roots = Roots::from_window_sources(repo)?;
    let dir = repo.join("artifacts/blood-moor-endless151/pipeline17/source-world/pieces");
    let chunk = move |i: i64| -> std::result::Result<Option<Value>, String> {
        let path = dir.join(format!("chunk-{i}.json"));
        if i < 0 || !path.is_file() {
            return Ok(None);
        }
        serde_json::from_slice(&std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?).map(Some).map_err(|e| e.to_string())
    };
    let chunk = Arc::new(chunk);
    let c2 = chunk.clone();
    let unit_count: Lookup<usize> = Arc::new(move |i| Ok(c2(i)?.map(|c| c["layout"]["units"].as_array().map_or(0, Vec::len))));
    let state = Mutex::new((catalog, presets, roots));
    let assembly: Lookup<Arc<AssembledPiece>> = Arc::new(move |i: i64| -> std::result::Result<Option<Arc<AssembledPiece>>, String> {
        let Some(chunk) = chunk(i)? else { return Ok(None) };
        let mut g = state.lock().map_err(|_| "bridge piece source lock poisoned".to_string())?;
        let (catalog, presets, roots) = &mut *g;
        let inputs = AssemblyInputs { catalog: &*catalog, presets: &*presets };
        let mut reader = DefinitionReader::new(roots);
        assemble_typed(&join_piece(&chunk["layout"], i), ORIGIN_TILE, &inputs, &mut reader).map(|a| Some(Arc::new(a))).map_err(|e| format!("bridge piece {i}: {e}"))
    });
    Ok(PieceSource { area: None, assembly, unit_count, hybrid: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::live_particles::PlacementSeed;
    use crate::map_particles::{Catalogue, ParticleEffect, ParticleFrameStats, ParticleOwner, ParticleStreamer};
    use d2r_map::environment::AreaIndex;
    use d2r_map::generation::piece_environment::piece_of_x;
    use d2r_map::map_vfx::{WindowVfx, window_name};
    use d2r_map::reflective_planes::{self as rp, PlaneCensus};

    #[test]
    fn act_iv_scene_keeps_vfx_and_environment_when_one_plane_is_unsupported() {
        let preset = "data/hd/env/preset/act4/lava/warpmesa.json";
        let lava_biome = "data/hd/env/biome/act4_lava.json";
        let identity = json!({"position": {"x": 0, "y": 0, "z": 0},
            "orientation": {"x": 0, "y": 0, "z": 0, "w": 1}, "scale": {"x": 1, "y": 1, "z": 1}});
        let mut fixture = json!({
            "biomes": [{"source": preset, "biomeFilename": lava_biome, "perTileBiomeOverrides": []}],
            "entities": [{"entity": "lava glow", "id": 1, "source": preset, "offsetWorld": [0, 0, 0],
                "placement": {"kind": "preset", "cell": [0, 0]},
                "transformChain": [{"source": preset, "transform": identity}],
                "components": [{"type": "VfxDefinitionComponent", "filename": "data/lava.particles"}]}],
            "placements": [
                {"resolvedModel": "rotated.model", "offsetWorld": [0, 0, 0], "placement": {"kind": "preset"},
                 "transformChain": [{"transform": {"position": {"x": 0, "y": 0, "z": 0},
                     "orientation": {"x": 0, "y": 1, "z": 0, "w": 0}, "scale": {"x": 1, "y": 1, "z": 1}}}]},
                {"resolvedModel": "translated.model", "offsetWorld": [10, 0, 10], "placement": {"kind": "preset"},
                 "transformChain": [{"transform": null}]}
            ],
            "units": []
        });
        let models = PlaneModels::new(|_| Ok(vec![rp::SourcePlane { position: [0.; 3], normal: [0., 1., 0.], size: [1.; 3] }]));
        let build = |fixture: &Value, area| {
            let assembly = AssembledPiece::from_json(fixture).unwrap();
            PieceScene::from_assembly(Path::new("."), 0, &assembly, 0, [0.; 3], &models, area)
        };
        let piece = build(&fixture, Some((3, 107))).unwrap();
        assert_eq!(piece.environment.area.resolve(1., 1.).biome, lava_biome);
        assert_eq!(piece.environment.area.resolve(200., 200.).biome, "data/hd/env/biome/act4_mesa.json");
        assert_eq!(piece.vfx.placements.len(), 1);
        assert_eq!(piece.planes.placed.len(), 1);
        assert_eq!(piece.planes.placed[0].row, 1);
        assert_eq!(piece.withheld_planes.len(), 1);
        assert!(piece.withheld_planes[0].contains("piece[0].placements[0] rotated.model"));

        for area in [None, Some(BLOOD_MOOR)] {
            assert!(build(&fixture, area).err().unwrap().to_string().contains("rotated/scaled"));
        }
        fixture["placements"][0]["offsetWorld"] = Value::Null;
        assert!(build(&fixture, Some((3, 107))).err().unwrap().to_string().contains("region assembly: offsetWorld"));
    }

    /// The 8 bridge windows (6 base manifest rows + 272-16/272-32).
    const BRIDGE8: [WindowKey; 8] = [(224, 16), (224, 32), (240, 16), (240, 32), (256, 16), (256, 32), (272, 16), (272, 32)];

    fn repo() -> Option<PathBuf> {
        let cands = ["D2R_WINDOW_FIXTURE_ROOT", "D2R_ROOT", "D2R_MAP_FIXTURE_ROOT"].iter().filter_map(|v| std::env::var(v).ok()).map(PathBuf::from).chain([Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")]);
        for r in cands {
            if r.join(crate::map_environment::STREAMED_ASSEMBLY).is_file() && r.join(".local/catalog.json").is_file() {
                return Some(r);
            }
        }
        None
    }
    fn set(ws: &[WindowKey]) -> BTreeSet<WindowKey> {
        ws.iter().copied().collect()
    }
    fn plane_key(e: &PlacedPlanes) -> String {
        // Everything but the record label (region-wide vs piece-local index); bit patterns.
        format!("{}|{:?}|{:?}|{:?}", e.model, e.translation.map(f32::to_bits), e.scale.map(f32::to_bits), e.planes)
    }
    fn vfx_key(p: &VfxPlacement) -> String {
        format!("{p:?}")
    }
    /// Object effect without its identity fields (entity, id, source).
    fn object_key(o: &ObjectEffect) -> String {
        let p = &o.placement;
        format!("{:?}|{}|{}|{:?}|{:?}", p.window, p.filename, p.hard_kill_on_destroy, p.world, o.owner)
    }
    fn sorted(mut v: Vec<String>) -> Vec<String> {
        v.sort();
        v
    }
    fn bridge(repo: &Path) -> GeneratedScene {
        GeneratedScene::new(PieceBuilder::new(repo, pinned_bridge_pieces(repo).unwrap()).unwrap()).unwrap()
    }
    fn window_rect(w: WindowKey) -> [f32; 4] {
        pr::window_bounds(w.0 as i64, w.1 as i64)
    }

    /// Per-piece path vs the pinned region-5 `assembly.json` path for the 8 bridge
    /// windows. Compared as sets: the per-piece path merges pieces in the AUTHORED
    /// region order, but only the membership is the claim here (visual box indices
    /// differ by construction because only pieces 2..4 are resident).
    #[test]
    #[ignore = "reads the region-5 streamed assembly and pieces outside git (D2R_WINDOW_FIXTURE_ROOT)"]
    fn bridge_windows_match_region5_assembly() {
        let r = repo().expect("region-5 inputs (D2R_WINDOW_FIXTURE_ROOT)");
        let t = Instant::now();
        let bytes = std::fs::read(r.join(mp::PARTICLE_ASSEMBLY)).unwrap();
        let anchor = mp::assembly_anchor(&r).unwrap();
        let want_vfx = WindowVfx::build(&bytes, anchor, &BRIDGE8).unwrap();
        let want_objects = mp::object_effects(&r, &bytes, &BRIDGE8).unwrap();
        let roots = PlaneModels::host_roots(&r);
        let census = PlaneCensus::classify(&bytes, |m| {
            for d in &roots {
                if let Ok(b) = std::fs::read(d.join(m)) {
                    return Ok(rp::model_planes(&b)?);
                }
            }
            Err(rp::Error::Model { path: m.into(), message: "absent".into() })
        })
        .unwrap();
        let want_env = AreaIndex::from_assembly(&bytes, BLOOD_MOOR.0, BLOOD_MOOR.1).unwrap();
        drop(bytes);
        eprintln!("region path: {} vfx, {} objects, {} census placements, {} boxes ({:?})", want_vfx.total(), want_objects.len(), census.placed.len(), want_env.visual_boxes.len(), t.elapsed());

        let t = Instant::now();
        let mut g = bridge(&r);
        let w8 = set(&BRIDGE8);
        let pre = g.resolve_blocking(&w8);
        assert_eq!(pre.pieces_in, [2, 3, 4], "bridge pieces resident");
        assert_eq!(pre.absent, [5], "piece 5 does not exist in region-5");
        let d = g.sync(&w8).unwrap();
        eprintln!("per-piece path: {:?} (build ms {:?})", t.elapsed(), g.build_ms);
        assert_eq!(d.added.len(), 8);
        assert!(d.removed.is_empty() && d.failed.is_empty());

        // VFX placements per window (bit-equal structs).
        let mut total = 0;
        for e in &d.added {
            let want = want_vfx.placements(e.window);
            assert_eq!(sorted(e.vfx.iter().map(vfx_key).collect()), sorted(want.iter().map(vfx_key).collect()), "vfx {}", window_name(e.window));
            total += e.vfx.len();
        }
        assert_eq!(total, want_vfx.total());
        assert_eq!(total, 25, "887 traversal windows: 3+6+2+5+0+0+5+4");

        // Object effects: identical, labels and ids included (global units row).
        let got_objects: Vec<ObjectEffect> = d.added.iter().flat_map(|e| e.objects.clone()).collect();
        assert_eq!(sorted(got_objects.iter().map(object_key).collect()), sorted(want_objects.iter().map(object_key).collect()));
        assert_eq!(sorted(got_objects.iter().map(|o| format!("{o:?}")).collect()), sorted(want_objects.iter().map(|o| format!("{o:?}")).collect()), "object effects incl. identity");
        assert_eq!(got_objects.len(), 2, "two forest altars in 240-32");
        // Host-policy seed words of the spawned instances (live_particles::PlacementSeed).
        let words = |objects: Vec<ObjectEffect>| {
            let keys: BTreeSet<String> = objects.iter().map(|o| o.placement.effect_key()).collect();
            let mut s = ParticleStreamer::new(dummy_catalogue(&keys), BTreeMap::new()).unwrap();
            s.add_objects(objects).unwrap();
            s.sync(&w8, 0., &mut ParticleFrameStats::default());
            sorted(s.instances.values().map(|i| format!("{} {} {}", i.source, i.entity_id, PlacementSeed::word(i))).collect())
        };
        let (wg, ww) = (words(got_objects.clone()), words(want_objects.clone()));
        assert_eq!(wg, ww, "seed words");
        assert_eq!(sorted(got_objects.iter().map(|o| o.placement.entity.clone()).collect()), ["object81@units[15]", "object81@units[18]"]);
        eprintln!("objects: {ww:?}");

        // Reflective planes: union of the 8 windows' in-bounds sets.
        let mut seen = HashSet::new();
        let mut want_planes: Vec<&PlacedPlanes> = vec![];
        for e in &census.placed {
            if BRIDGE8.iter().any(|w| census.in_bounds(window_rect(*w)).iter().any(|x| std::ptr::eq(*x, e))) && seen.insert(e.record.clone()) {
                want_planes.push(e);
            }
        }
        let got_planes = g.placed_planes();
        assert!(!want_planes.is_empty());
        assert_eq!(sorted(got_planes.iter().map(plane_key).collect()), sorted(want_planes.iter().map(|e| plane_key(e)).collect()), "plane placements");
        let (cg, cw) = (rp::collect(got_planes.iter(), |_| true).unwrap(), rp::collect(want_planes.iter().copied(), |_| true).unwrap());
        assert_eq!((cg.records, cg.overflow, cg.merged), (cw.records, cw.overflow, cw.merged), "collector over all offered planes");
        eprintln!("planes: {} placements equal", got_planes.len());

        // Environment: boxes of the resident pieces, resolves and boxes per window.
        let env = g.environment();
        assert_eq!(env.resident().collect::<Vec<_>>(), [2, 3, 4]);
        let gi = env.area_index();
        let jbox = |b: &d2r_map::environment::VisualBox| serde_json::to_string(b).unwrap();
        let want_boxes: Vec<String> = want_env.visual_boxes.iter().filter(|b| (2..=4).contains(&piece_of_x((b.min[0] + b.max[0]) * 0.5))).map(jbox).collect();
        assert_eq!(sorted(gi.visual_boxes.iter().map(jbox).collect()), sorted(want_boxes), "visual boxes of pieces 2..4");
        let mut n = 0;
        for w in BRIDGE8 {
            let rect = window_rect(w);
            assert_eq!(sorted(gi.boxes_in(rect).into_iter().map(jbox).collect()), sorted(want_env.boxes_in(rect).into_iter().map(jbox).collect()), "boxes_in {}", window_name(w));
            let mut x = rect[0];
            while x <= rect[2] {
                let mut z = rect[1];
                while z <= rect[3] {
                    let (a, b) = (gi.resolve(x, z), want_env.resolve(x, z));
                    assert_eq!((&a.biome, &a.source), (&b.biome, &b.source), "resolve {x},{z}");
                    assert_eq!(a.visual_box.map(|i| jbox(&gi.visual_boxes[i])), b.visual_box.map(|i| jbox(&want_env.visual_boxes[i])), "box at {x},{z}");
                    n += 1;
                    z += 5.;
                }
                x += 5.;
            }
        }
        eprintln!("environment: {} boxes, {n} resolves equal", gi.visual_boxes.len());
    }

    /// Evidence for the global units row: region-5 `units[]` = the joined piece
    /// layouts' `units[]` of pieces 0..4 in order, and the bridge unit counts agree.
    #[test]
    #[ignore = "reads the region-5 streamed assembly and pieces outside git (D2R_WINDOW_FIXTURE_ROOT)"]
    fn region_units_are_the_piece_concatenation() {
        let r = repo().expect("region-5 inputs (D2R_WINDOW_FIXTURE_ROOT)");
        let region: Value = serde_json::from_slice(&std::fs::read(r.join(mp::PARTICLE_ASSEMBLY)).unwrap()).unwrap();
        let src = pinned_bridge_pieces(&r).unwrap();
        let dir = r.join("artifacts/blood-moor-endless151/pipeline17/source-world/pieces");
        let mut joined = vec![];
        for i in 0..5i64 {
            let chunk: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("chunk-{i}.json"))).unwrap()).unwrap();
            let units = join_piece(&chunk["layout"], i)["units"].as_array().unwrap().clone();
            assert_eq!((src.unit_count)(i).unwrap(), Some(units.len()));
            joined.extend(units);
        }
        assert_eq!((src.unit_count)(5).unwrap(), None);
        assert_eq!(region["units"].as_array().unwrap(), &joined);
        let b = PieceBuilder::new(&r, src).unwrap();
        assert_eq!((b.units_offset(3).unwrap(), b.units_offset(4).unwrap()), (15, 20));
        assert!(b.units_offset(6).is_err() && b.units_offset(-1).is_err(), "absent pieces: UNRESOLVED");
        eprintln!("region units: {} rows = pieces 0..4 joined", joined.len());
    }

    fn dummy_catalogue(keys: &BTreeSet<String>) -> Arc<Catalogue> {
        let effects = keys
            .iter()
            .map(|k| (k.clone(), Arc::new(ParticleEffect { key: k.clone(), bundle: PathBuf::new(), duration: 1., bounds: [0.; 6], records: vec![], geometry: vec![], textures: vec![], atlas_tiles: vec![], direct_pvm: None })))
            .collect();
        Arc::new(Catalogue { effects })
    }

    /// Windows that stream out lose their VFX, object effects and planes; pieces
    /// no window needs leave the environment (fade keys follow the re-join).
    #[test]
    #[ignore = "reads the region-5 streamed assembly and pieces outside git (D2R_WINDOW_FIXTURE_ROOT)"]
    fn stream_out_removes_window_effects() {
        let r = repo().expect("region-5 inputs (D2R_WINDOW_FIXTURE_ROOT)");
        let mut g = bridge(&r);
        let w8 = set(&BRIDGE8);
        g.resolve_blocking(&w8);
        let d = g.sync(&w8).unwrap();
        let keys: BTreeSet<String> = d.added.iter().flat_map(|e| e.vfx.iter().map(VfxPlacement::effect_key).chain(e.objects.iter().map(|o| o.placement.effect_key()))).collect();
        let mut s = ParticleStreamer::new(dummy_catalogue(&keys), BTreeMap::new()).unwrap();
        for e in d.added {
            s.set_window(e.window, e.vfx, e.objects).unwrap();
        }
        let mut st = ParticleFrameStats::default();
        s.sync(&w8, 0., &mut st);
        assert_eq!(st.spawned, 27, "25 map VFX + 2 altars");
        let planes8 = g.placed_planes().len();
        let boxes8 = g.environment().box_keys().to_vec();
        assert!(boxes8.iter().any(|k| k.0 == 2));

        // Windows of piece 3 stream out: 256/272 need pieces 3..5 only -> piece 2 leaves.
        let keep = set(&[(256, 16), (256, 32), (272, 16), (272, 32)]);
        let d = g.sync(&keep).unwrap();
        assert_eq!(sorted(d.removed.iter().map(|w| window_name(*w)).collect()), ["224-16", "224-32", "240-16", "240-32"]);
        assert!(d.added.is_empty());
        assert_eq!(d.pieces_out, [2]);
        assert_eq!(d.env_rejoin.as_deref(), Some(boxes8.as_slice()));
        assert_eq!(g.environment().resident().collect::<Vec<_>>(), [3, 4]);
        assert!(g.environment().box_keys().iter().all(|k| k.0 != 2));
        assert!(g.placed_planes().len() < planes8 || planes8 == 0);
        for e in g.placed_planes() {
            assert!(!e.record.starts_with("piece[2]"), "{}", e.record);
            let hit = keep.iter().any(|w| {
                let b = window_rect(*w);
                e.planes.iter().any(|p| {
                    let (lo, hi) = rp::corners(e, p);
                    hi[0] >= b[0] && lo[0] <= b[2] && hi[2] >= b[1] && lo[2] <= b[3]
                })
            });
            assert!(hit, "plane {} outside the remaining windows", e.record);
        }
        let mut despawned = 0;
        for w in &d.removed {
            despawned += s.remove_window(*w);
        }
        assert_eq!(despawned, 3 + 6 + 2 + 5 + 2);
        assert!(d.removed.iter().all(|w| !s.placement_windows().contains_key(w)));
        // A removed window still bound for a while spawns nothing again.
        let mut st = ParticleFrameStats::default();
        s.sync(&w8, 1., &mut st);
        assert_eq!((st.spawned, st.despawned, s.instances.len()), (0, 0, 9));

        // Everything streams out.
        let d = g.sync(&BTreeSet::new()).unwrap();
        assert_eq!(d.removed.len(), 4);
        assert_eq!(d.pieces_out, [3, 4]);
        assert!(g.placed_planes().is_empty() && g.environment().box_keys().is_empty() && g.resident_pieces().is_empty());
        // Streaming back in re-requests nothing without a worker until resolved again.
        let d = g.sync(&keep).unwrap();
        assert!(d.added.is_empty(), "pieces 3/4 dropped: windows wait for them");
        let pre = g.resolve_blocking(&keep);
        assert_eq!(pre.pieces_in, [3, 4]);
        assert_eq!(g.sync(&keep).unwrap().added.len(), 4);
    }

    /// Streamer set/remove on synthetic placements (no game data).
    #[test]
    fn streamer_set_and_remove_window() {
        let p = |w: WindowKey, id: u64, f: &str| VfxPlacement { window: w, entity: format!("e{id}"), id, source: "s".into(), filename: f.into(), hard_kill_on_destroy: false, world: [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [10., 0., 10., 1.]] };
        let cat = dummy_catalogue(&["a.particles".to_string(), "b.particles".to_string()].into_iter().collect());
        let mut s = ParticleStreamer::new(cat, BTreeMap::new()).unwrap();
        let obj = ObjectEffect { placement: p((0, 0), OBJECT_ID | 1, "b.particles"), owner: ParticleOwner { q: [0., 0., 0., 1.], state: 0 } };
        assert!(s.set_window((0, 0), vec![p((0, 0), 1, "c.particles")], vec![]).is_err(), "unknown effect refused");
        assert!(s.set_window((0, 0), vec![p((16, 0), 1, "a.particles")], vec![]).is_err(), "foreign window refused");
        s.set_window((0, 0), vec![p((0, 0), 1, "a.particles")], vec![obj.clone()]).unwrap();
        assert!(s.set_window((16, 0), vec![], vec![ObjectEffect { placement: p((16, 0), OBJECT_ID | 1, "b.particles"), ..obj.clone() }]).is_err(), "object id collision refused");
        let mut st = ParticleFrameStats::default();
        s.sync(&set(&[(0, 0)]), 0., &mut st);
        assert_eq!(st.spawned, 2);
        assert!(s.instances.values().any(|i| i.owner.is_some()));
        // Re-setting a resident window despawns its instances; the next sync respawns.
        assert_eq!(s.set_window((0, 0), vec![p((0, 0), 1, "a.particles")], vec![]).unwrap(), 2);
        let mut st = ParticleFrameStats::default();
        s.sync(&set(&[(0, 0)]), 1., &mut st);
        assert_eq!((st.spawned, s.instances.len()), (1, 1));
        assert!(s.instances.values().all(|i| i.owner.is_none()));
        assert_eq!(s.remove_window((0, 0)), 1);
        assert!(s.instances.is_empty() && s.placement_windows().is_empty());
        // The freed object id may be used again.
        s.set_window((16, 0), vec![], vec![ObjectEffect { placement: p((16, 0), OBJECT_ID | 1, "b.particles"), ..obj }]).unwrap();
    }

    #[test]
    fn object_label_uses_the_global_units_row() {
        let o = ObjectEffect {
            placement: VfxPlacement { window: (240, 32), entity: "object81@units[3]".into(), id: OBJECT_ID | 3, source: "assembly units[3] objects.txt id 81 (x)".into(), filename: "f".into(), hard_kill_on_destroy: false, world: [[0.; 4]; 4] },
            owner: ParticleOwner { q: [0., 0., 0., 1.], state: 0 },
        };
        let a = global_object(15, o.clone()).unwrap();
        assert_eq!(a.placement.entity, "object81@units[18]");
        assert_eq!(a.placement.source, "assembly units[18] objects.txt id 81 (x)");
        assert_eq!(a.placement.id, OBJECT_ID | 18);
        assert_eq!(global_object(0, o.clone()).unwrap().placement, o.placement);
        let b = global_object(-10, o.clone()).unwrap();
        assert_eq!(b.placement.entity, "object81@units[-7]");
        assert_eq!(b.placement.id, OBJECT_ID | ((-7i64) as u64 & !OBJECT_ID));
        assert!(global_object(0, ObjectEffect { placement: VfxPlacement { id: 3, ..o.placement.clone() }, ..o }).is_err());
    }

    #[test]
    fn corridor_windows_need_three_pieces() {
        assert_eq!(window_needs((224, 16)), Some([2, 3, 4]));
        assert_eq!(window_needs((-16, 0)), Some([-2, -1, 0]));
        assert_eq!(window_needs((224, 64)), None);
        assert_eq!(window_needs((224, -16)), None);
    }

    #[test]
    fn piece_scene_par_gate_defaults_on_and_rolls_back() {
        assert!(piece_scene_par_for(None));
        assert!(piece_scene_par_for(Some("1")));
        assert!(!piece_scene_par_for(Some("0")));
        assert!(!piece_scene_par_for(Some(" 0 ")));
    }

    #[test]
    fn plan_single_piece_gate_and_pieces_for() {
        assert!(plan_single_piece_for(None));
        assert!(plan_single_piece_for(Some("1")));
        assert!(!plan_single_piece_for(Some("0")));
        assert!(!plan_single_piece_for(Some(" 0 ")));
        // Placement plan (area = Some) inside corridor -> piece 0 only; outside -> None.
        assert_eq!(non_hybrid_pieces_for((224, 16), true, true), Some(vec![0]));
        assert_eq!(non_hybrid_pieces_for((224, 64), true, true), None);
        // Rollback (=0) or corridor (area = None) -> legacy 3-piece neighbourhood.
        assert_eq!(non_hybrid_pieces_for((224, 16), true, false), Some(vec![2, 3, 4]));
        assert_eq!(non_hybrid_pieces_for((224, 16), false, true), Some(vec![2, 3, 4]));
    }
}

#[cfg(test)]
mod frontend_planes {
    use super::*;
    use d2r_map::reflective_planes::{self as rp, SourcePlane};

    const BIOME: &str = "data/hd/env/biome/stage.json";
    const LOCAL: [SourcePlane; 2] = [
        SourcePlane { position: [0., 1., 0.], normal: [0., 1., 0.], size: [4., 0., 10.] },
        SourcePlane { position: [2., 3., 4.], normal: [0., 1., 0.], size: [2., 0., 2.] },
    ];

    fn window(index: i64) -> WindowKey {
        (64 * index as i32 + 32, 16)
    }

    fn stage(index: i64) -> Value {
        let preset = "data/hd/env/preset/stage.json";
        let x = window(index).0 * 10;
        let offset = [x, 0, 160];
        let owner = json!({"source": preset, "transform": {
            "position": {"x": 160, "y": 0, "z": 1280},
            "orientation": {"x": 0, "y": 0, "z": 0, "w": 1}, "scale": {"x": 1, "y": 1, "z": 1}
        }});
        let row = |dx: i32, dz: i32, [qx, qy, qw]: [f64; 3], sx: i32, sz: i32| json!({
            "resolvedModel": "shared.model", "offsetWorld": offset, "placement": {"kind": "cluster"},
            "transformChain": [owner, {"transform": {
                "position": {"x": dx, "y": 5, "z": dz},
                "orientation": {"x": qx, "y": qy, "z": 0, "w": qw}, "scale": {"x": sx, "y": 1, "z": sz}
            }}]
        });
        let s = std::f64::consts::FRAC_1_SQRT_2;
        let yaw = [0., s, s];
        json!({
            "units": [],
            "biomes": [{"source": preset, "biomeFilename": BIOME, "perTileBiomeOverrides": []}],
            "entities": [{"entity": "stage glow", "id": 1, "source": preset, "offsetWorld": offset,
                "placement": {"kind": "preset", "cell": [x / 80, 2]}, "transformChain": [owner],
                "components": [{"type": "VfxDefinitionComponent", "filename": "data/glow.particles"}]}],
            "placements": [
                row(-120, -1220, yaw, 2, 3),
                row(-80, -1220, [0., 0., 1.], 1, 1),
                row(-30, -1320, yaw, 2, 3),
                row(-90, -1220, [s, 0., s], 1, 1)
            ]
        })
    }

    fn builder(index: i64, data: Value) -> PieceBuilder {
        let assembly = Arc::new(AssembledPiece::from_json(&data).unwrap());
        let source = PieceSource {
            area: None,
            hybrid: None,
            assembly: Arc::new(move |i| Ok((i == index).then(|| assembly.clone()))),
            unit_count: Arc::new(|_| Ok(Some(0))),
        };
        let models = PlaneModels::new(|path| match path {
            "shared.model" => Ok(LOCAL.to_vec()),
            _ => Err(rp::Error::Model { path: path.into(), message: "decode failed".into() }),
        });
        PieceBuilder::from_inputs(Path::new("."), source, [0.; 3], models)
    }

    fn applied(index: i64, horizontal: bool, withheld: &[usize]) -> GeneratedScene {
        let key = window(index);
        let windows = BTreeSet::from([key]);
        let mut scene = GeneratedScene::new(builder(index, stage(index)).with_frontend_planes(horizontal)).unwrap();
        let pre = scene.resolve_blocking(&windows);
        assert!(pre.failed.is_empty(), "{:?}", pre.failed);
        assert_eq!(pre.pieces_in, [index]);
        assert_eq!(pre.absent, [index - 1, index + 1]);
        assert_eq!(scene.resident_pieces(), [index]);
        assert_eq!(scene.environment().resolve((key.0 * 10 + 1) as f32, 161.).unwrap().biome, BIOME);
        let first = scene.sync(&windows).unwrap();
        assert_eq!(first.added.len(), 1);
        let effects = &first.added[0];
        assert_eq!(effects.window, key);
        assert!(effects.objects.is_empty());
        assert_eq!(effects.vfx.len(), 1);
        assert_eq!(effects.vfx[0].entity, "stage glow");
        assert_eq!(effects.vfx[0].window, key);
        let receipt = scene.receipt();
        let rows = receipt["withheld_planes"].as_array().unwrap();
        assert_eq!(rows.len(), withheld.len(), "{rows:?}");
        for (row, i) in rows.iter().zip(withheld) {
            let expected = format!("piece[{index}].placements[{i}] shared.model: {}", rp::Error::UnsupportedPlacementTransform);
            assert_eq!(row.as_str().unwrap(), expected);
        }
        let planes = scene.placed_planes().to_vec();
        assert!(scene.resolve_blocking(&windows).is_empty());
        assert!(scene.sync(&windows).unwrap().is_empty());
        assert_eq!(scene.applied(), &windows);
        assert_eq!(scene.placed_planes(), planes);
        assert_eq!(scene.receipt(), receipt);
        scene
    }

    #[test]
    fn enabled_retains_horizontal_clusters_and_applies_once() {
        for index in [4, 7] {
            let scene = applied(index, true, &[3]);
            let x = (window(index).0 * 10) as f32;
            let piece = &scene.pieces[&index].planes;
            // Classification appends retained rows. Selection restores source order
            // and excludes row 2 (below the window in Z) despite its contribution to reach.
            assert_eq!(piece.placed.iter().map(|p| p.row).collect::<Vec<_>>(), [1, 0, 2]);
            assert_eq!(piece.x_range, Some([x + 25., x + 145.]));
            assert_eq!(piece.placed[2].planes[0].position, [x + 130., 6., 120.]);
            let selected = scene.placed_planes();
            assert_eq!(selected.len(), 2);
            assert_eq!(selected[0].record, format!("piece[{index}].placements[0]"));
            assert_eq!(selected[0].translation, [0.; 3]);
            assert_eq!(selected[0].scale, [1.; 3]);
            assert_eq!(selected[0].planes, [
                SourcePlane { position: [x + 40., 6., 220.], normal: [0., 1., 0.], size: [30., 0., 8.] },
                SourcePlane { position: [x + 52., 8., 216.], normal: [0., 1., 0.], size: [6., 0., 4.] },
            ]);
            assert_eq!(selected[1].record, format!("piece[{index}].placements[1]"));
            assert_eq!(selected[1].translation, [x + 80., 5., 220.]);
            assert_eq!(selected[1].planes, LOCAL);
            assert_eq!(&*scene.builder.models.get("shared.model").unwrap(), &LOCAL);
        }
    }

    #[test]
    fn disabled_reports_rotated_rows_and_keeps_stage_effects() {
        let scene = applied(7, false, &[0, 2, 3]);
        assert_eq!(scene.placed_planes().len(), 1);
        assert_eq!(scene.placed_planes()[0].record, "piece[7].placements[1]");
        assert_eq!(scene.placed_planes()[0].planes, LOCAL);
    }

    fn blocked(builder: PieceBuilder, reason: &str) {
        let windows = BTreeSet::from([window(7)]);
        let mut scene = GeneratedScene::new(builder).unwrap();
        let pre = scene.resolve_blocking(&windows);
        assert_eq!(pre.failed.len(), 1, "{reason}");
        let (index, error) = &pre.failed[0];
        assert_eq!(*index, 7);
        assert!(error.contains("piece 7 planes") && error.contains(reason), "{error}");
        assert!(scene.sync(&windows).unwrap().is_empty());
        assert!(scene.resolve_blocking(&windows).is_empty());
        assert!(scene.sync(&windows).unwrap().is_empty());
        assert_eq!(scene.failed.get(&7), Some(error));
        assert!(scene.resident_pieces().is_empty());
        assert!(scene.applied().is_empty());
        assert!(scene.placed_planes().is_empty());
    }

    #[test]
    fn world_without_area_stays_strict() {
        let b = builder(7, stage(7));
        let a = (b.source.assembly)(7).unwrap().unwrap();
        let err = PieceScene::from_assembly(&b.repo, 7, &a, 0, b.anchor, &b.models, None).err().unwrap();
        assert!(err.to_string().contains("rotated/scaled"));
        blocked(b, "rotated/scaled");
    }

    #[test]
    fn frontend_still_fails_on_bad_input_or_reach() {
        for (pointer, value, reason) in [
            ("/placements/0/offsetWorld", Value::Null, "region assembly: offsetWorld"),
            ("/placements/0/transformChain/1/transform/scale/x", Value::Null, "scale component"),
            ("/placements/2/resolvedModel", json!("bad.model"), "bad.model: decode failed"),
            ("/placements/0/transformChain/1/transform/position/x", json!(2000), "beyond the neighbour strip"),
        ] {
            let mut data = stage(7);
            *data.pointer_mut(pointer).unwrap() = value;
            blocked(builder(7, data).with_frontend_planes(true), reason);
        }
    }
}
