//! 908 end-to-end window producer: world seed + window key -> streamable window.
//!
//! For a window key `X-Z` (tiles; negative X allowed; Z outside `0..64` is
//! [`Corridor::Outside`]) the producer runs every ported stage in memory:
//!
//! 1. pieces: [`world::window_piece`] names the centre piece `p`; pieces
//!    `p-1..=p+1` are selected ([`world::select_piece`]) and assembled
//!    ([`world::assemble_piece`]) once each and kept in a bounded piece cache;
//! 2. floors (step F, [`floors::piece_floors`]) of the pieces under the window's
//!    18x18 cache tiles;
//! 3. stamps (step S, [`StampSet::from_assemblies`] over the neighbourhood, then
//!    [`StampSet::window_records`]);
//! 4. terrain compute input (step C phase 1, [`build_ring_packet`]) -> BMTC1101 bytes;
//! 5. original terrain compute (step C phase 2) through [`TerrainCompute`]
//!    (until the GPU path lands: [`RetainedRingFiles`], region-5 packets only);
//! 6. window data (steps P/R, [`prepare_window`]) -> bank, foliage, grass roles;
//! 7. a [`GeneratedWindow`] for [`super::stream_source::GeneratedWorld::add_window`],
//!    the runtime grass naming its grass input by content
//!    (`generated://sha256/<sha>`).
//!
//! [`WindowEngine`] is the deterministic, thread-safe per-window function with
//! bounded piece/neighbourhood caches; [`WindowProducer`] runs it on background
//! threads with a byte-budgeted LRU of finished windows.
//!
//! AUTHORED (908 endless adapter choices; region-5 equality is the constraint):
//! * scene/stamp neighbourhood of a window in piece `p` = assemblies of pieces
//!   `p-1, p, p+1` in piece order. Stamps reach < 640 HD units and the window's
//!   ring reaches only 2 tiles past the window, so no other piece can contribute;
//!   relative encounter order (presets of all three pieces, then clusters) is the
//!   region-5 order restricted to these pieces.
//! * stamp texture handles are neighbourhood-local: `handle_rank_base = 0`, rank =
//!   index in the neighbourhood [`StampSet`], handles `3r..3r+2`. The ring packet
//!   (`terrain_cache`) consumes exactly this numbering: used stamps = sorted ranks
//!   of the window block ([`stamps::used_ranks`], the region-5 `usedStamps` rule),
//!   mask paths from `stamps[r].mask`, and remaps handles `3r+c` to the window's
//!   mask array layers. Handles therefore never leave the window packet, and the
//!   packet equals the one a whole-world numbering would produce.
//! * floors: records of every piece intersecting the window's 18x18 cache tiles
//!   (pieces `floor(x/64)..=floor((x+17)/64)`), later pieces replacing earlier as
//!   in `terrain_cache::floor_lookup`.
//! * runtime grass embeds the content label of its grass input instead of the
//!   from_window_sources host path (the D2GRRUN1 label is a length-prefixed string; every
//!   other byte is unchanged) — the stream_source grass binding rule.
//!
//! UNRESOLVED: the original terrain compute for packets outside region-5 (GPU
//! stage pending; reported as [`WindowOutcome::ComputeUnavailable`]). Models outside
//! the region-5 catalog folders come from the ported model import stage
//! (`WindowInputs::endless`, `generation::model_import`) over the original files in
//! `.local/extracted`; a window without stamps has no mask array
//! (`terrain_cache` refuses it); everything listed as unresolved by the stage modules.
mod cache;
mod compute;
pub mod opening;
mod threads;

pub use compute::{MixedInput, MixedRing, RetainedRingFiles, TerrainCompute, fnv1a64_parts, fnv1a64_update, merge_ring_tiles};
pub use threads::{ProducerConfig, ProducerStats, WindowProducer, WindowState};

use super::assembly::{AssembledPiece, DefinitionReader, ExpansionCache, InstalledCatalog, PresetFiles, Roots};
use super::floors::{FloorReader, FloorTables, piece_floors};
use super::layout::LayoutTables;
use super::stamps::{self, StampSet, anchor_from_proof_json};
use super::stream_source::{GeneratedWindow, StreamPacket, WindowKey, content_label};
use super::terrain_cache::{self, FloorLookup, MaskChains, RingPacket, SourceMasks, WindowStamps, build_ring_packet};
use super::window_packets::{BuildPacket, WindowInputs, WindowScene, WindowTerrain, prepare_window_with_runtime};
use super::world::{
    AssemblyShared, Corridor, ORIGIN_TILE, PIECE_TILES, PieceRecord, WorldConfig, select_piece,
    window_piece,
};
use cache::SingleFlight;

/// Approved diagnostic (OFF by default, behind `--variant-interim
/// first`): every `ModelVariationDefinitionComponent` slot draws its first candidate in source
/// order. A placeholder rule, not the game's selection (that is [`VariationChoice::Original`]).
/// Word 0 makes the original weighted pick (`select_weighted`) return candidate 0. The label is
/// recorded with every selection (`model.variationSelection`).
pub const VARIANT_INTERIM_LABEL: &str = "variant choice unresolved (interim: first child)";
/// Status label of the default draw source (`--variant-source original`).
/// One generator serves both component kinds, so the label carries both grades.
pub const ORIGINAL_STATUS: &str = concat!(
    "variant rule (model variation: STATIC + CPU oracle + GPU frames agree with reference captures at ",
    "14 of 16 slots by eye, 2 undecidable, unapproved; transform variation on walkways: under test, ",
    "STATIC + CPU test, no capture)"
);

/// Model/transform variation draw source of every piece assembly (one path for the viewer
/// flags and `--seed`). Default: [`VariationChoice::Original`].
/// `--variant-source omit` restores [`VariationChoice::Omit`] (components omitted). Off and
/// behind their own switches: the nested-prefab generator hypothesis
/// (`OriginalDraws::with_nested_prefabs`), `--variant-interim first`, and the per-mesh
/// part admission (`D2R_PART_ADMISSION=mesh`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum VariationChoice {
    /// Variation components omitted (legacy default).
    Omit = 0,
    /// Diagnostic first child (approved diagnostic, OFF by default).
    InterimFirst = 1,
    /// variant's original draw source (default). Model variation: STATIC + CPU
    /// oracle + GPU frames agree visually with reference captures at 14 of 16 slots. Two remain
    /// undecidable and approval is pending. Walkway transform variation is under test (STATIC + CPU
    /// test, no capture).
    Original = 2,
}
static VARIATION_CHOICE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(VariationChoice::Original as u8);
pub fn set_variation_choice(c: VariationChoice) {
    VARIATION_CHOICE.store(c as u8, std::sync::atomic::Ordering::Relaxed);
}
pub fn variation_choice() -> VariationChoice {
    match VARIATION_CHOICE.load(std::sync::atomic::Ordering::Relaxed) {
        0 => VariationChoice::Omit,
        1 => VariationChoice::InterimFirst,
        _ => VariationChoice::Original,
    }
}
/// Receipt label of the active choice (`None` = components omitted).
pub fn variation_label() -> Option<String> {
    match variation_choice() {
        VariationChoice::Omit => None,
        VariationChoice::InterimFirst => Some(VARIANT_INTERIM_LABEL.into()),
        VariationChoice::Original => {
            Some(format!("{ORIGINAL_STATUS}: {}", super::variation_source::LABEL))
        }
    }
}
/// Draw-source factory of the active choice; `source` opens definition files (original).
pub fn variation_factory(source: SourceFactory) -> Option<super::seed_world::VariationFactory> {
    match variation_choice() {
        VariationChoice::Omit => None,
        VariationChoice::InterimFirst => Some(Arc::new(|| Box::new(FirstChildInterim))),
        VariationChoice::Original => Some(super::variation_source::OriginalDraws::factory(move || match source() {
            Ok(s) => s as Box<dyn AssetSource>,
            Err(_) => Box::new(super::assembly::Roots(Vec::new())),
        })),
    }
}
struct FirstChildInterim;
impl super::assembly::VariationDrawSource for FirstChildInterim {
    fn label(&self) -> &str {
        VARIANT_INTERIM_LABEL
    }
    fn draw(&mut self, _visit: &super::assembly::VariationVisit<'_>) -> Option<u32> {
        Some(0)
    }
}

/// arrow diagnostic (no dedupe rule): coincident placements of every assembled piece,
/// keyed by piece index. Written by [`coincident_placements`] when a piece is assembled.
pub static COINCIDENT: Mutex<std::collections::BTreeMap<i64, serde_json::Value>> = Mutex::new(std::collections::BTreeMap::new());
/// Coincidence tolerance (HD units) of [`coincident_placements`].
pub const COINCIDENT_TOLERANCE: f64 = 0.05;

/// Model family of an installed model path (diagnostic grouping, AUTHORED): the folder with a
/// `_staged` suffix removed, then the file stem up to its first digit. `l_wall01`,
/// `l_wall03_ivy02` -> `act1_outdoors_stonewalls/l_wall`.
pub fn model_family(path: &str) -> String {
    let mut parts = path.rsplit('/');
    let stem = parts.next().unwrap_or_default();
    let stem = stem.strip_suffix(".model").unwrap_or(stem);
    let folder = parts.next().unwrap_or_default();
    let folder = folder.strip_suffix("_staged").unwrap_or(folder);
    let cut = stem.find(|c: char| c.is_ascii_digit()).unwrap_or(stem.len());
    format!("{folder}/{}", stem[..cut].trim_end_matches('_'))
}

/// Placements of the same [`model_family`] whose world translations (offset + transform chain,
/// plan-local HD units, no anchor) lie within `tol` of each other, as a JSON receipt: the count
/// by kind (`slot` = drawn from a ModelVariationDefinitionComponent, `fixed` = an ordinary
/// ModelDefinitionComponent) and the list. Records what is placed; draws are not changed.
/// World translation of a placement (offset + transform chain, plan-local HD units, no preset
/// anchor), composed in the [`WindowScene`] order; `None` when a transform is refused.
pub fn placement_translation(p: &super::assembled::Placement) -> Option<[f64; 3]> {
    let mul = |a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]| {
        let mut c = [[0.0; 4]; 4];
        for i in 0..4 {
            for j in 0..4 {
                c[i][j] = (0..4).map(|q| a[i][q] * b[q][j]).sum();
            }
        }
        c
    };
    // The site's own product, as before.
    let world = crate::terrain::chain_world_by(&p.row.chain[..], mul, false).ok()?;
    let off = p.offset.f64s()?;
    Some([world[3][0] + off[0], world[3][1] + off[1], world[3][2] + off[2]])
}

pub fn coincident_placements(doc: &AssembledPiece, tol: f64) -> serde_json::Value {
    struct At {
        family: String,
        model: String,
        slot: bool,
        pos: [f64; 3],
        cell: serde_json::Value,
        entity: String,
    }
    let mut at: Vec<At> = Vec::new();
    let mut unplaced = 0usize;
    for p in &doc.placements {
        let Some(pos) = placement_translation(p) else {
            unplaced += 1;
            continue;
        };
        at.push(At {
            family: model_family(&p.row.resolved_model),
            model: p.row.resolved_model.to_string(),
            slot: p.row.model.get("variationSelection").is_some(),
            pos,
            cell: p.placement.cell().clone(),
            entity: p.row.chain.last().and_then(|l| l["entity"].as_str()).unwrap_or_default().to_owned(),
        });
    }
    let mut by_family: std::collections::BTreeMap<&str, Vec<usize>> = std::collections::BTreeMap::new();
    for (i, a) in at.iter().enumerate() {
        by_family.entry(a.family.as_str()).or_default().push(i);
    }
    let (mut slot_slot, mut slot_fixed, mut fixed_fixed) = (0usize, 0usize, 0usize);
    let mut list = Vec::new();
    for (family, idx) in &by_family {
        for (k, &i) in idx.iter().enumerate() {
            for &j in &idx[k + 1..] {
                let (a, b) = (&at[i], &at[j]);
                if (0..3).all(|c| (a.pos[c] - b.pos[c]).abs() <= tol) {
                    let kind = match (a.slot, b.slot) {
                        (true, true) => {
                            slot_slot += 1;
                            "slot+slot"
                        }
                        (false, false) => {
                            fixed_fixed += 1;
                            "fixed+fixed"
                        }
                        _ => {
                            slot_fixed += 1;
                            "slot+fixed"
                        }
                    };
                    let row = |x: &At| json!({"model": x.model, "slot": x.slot, "pos": x.pos, "cell": x.cell, "entity": x.entity});
                    list.push(json!({"family": family, "kind": kind, "a": row(a), "b": row(b)}));
                }
            }
        }
    }
    json!({
        "rule": "same model family (folder without _staged + file stem up to its first digit), world translations within tolerance on x, y and z; diagnostic only, nothing is removed",
        "tolerance": tol, "placements": at.len(), "unplaced": unplaced,
        "pairs": list.len(), "slotSlot": slot_slot, "slotFixed": slot_fixed, "fixedFixed": fixed_fixed,
        "variationSource": variation_label(),
        "list": list,
    })
}

use d2r_assets::source::AssetSource;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum ProducerError {
    /// Behaviour not available / not proven (e.g. the original terrain compute for
    /// a packet outside region-5). Never substituted.
    Unresolved(String),
    Failed(String),
}
impl std::fmt::Display for ProducerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unresolved(m) => write!(f, "UNRESOLVED: {m}"),
            Self::Failed(m) => f.write_str(m),
        }
    }
}
impl std::error::Error for ProducerError {}
pub type Result<T> = std::result::Result<T, ProducerError>;
fn fail(m: impl std::fmt::Display) -> ProducerError {
    ProducerError::Failed(m.to_string())
}

pub(crate) fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// Where the engine's pieces come from.
#[derive(Clone)]
pub enum PieceProvider {
    /// 908 endless corridor: piece `i` is the first port-valid generator layout for
    /// `stable_seed(world_seed, i, attempt)`.
    Corridor,
    /// An explicit [`crate::placement::MapPlan`] (arrow tile loader): piece 0 is the
    /// plan, every other index is an empty piece, windows outside the plan are outside.
    Plan(Arc<PlanPieces>),
    /// Sparse two-dimensional source layout with immutable committed pieces.
    Hybrid(Arc<super::hybrid::Runtime>),
}

/// A [`crate::placement::MapPlan`] prepared as engine piece 0.
pub struct PlanPieces {
    pub plan: crate::placement::MapPlan,
    /// Piece-local generator JSON (`PieceLayout` + `presetRooms`), padded to one
    /// 64x64-tile piece.
    pub layout: serde_json::Value,
    pub layout_sha256: String,
    /// Plan rectangle in tiles.
    pub tiles: [i64; 2],
}
impl PlanPieces {
    /// The whole plan is engine piece 0: its grid is the plan rounded up to whole
    /// 16-tile windows (2 cells), at least one 64x64-tile piece (8x8 cells, the size
    /// the corridor engine and the first plans used).
    pub fn new(plan: crate::placement::MapPlan, tables: &LayoutTables) -> Result<Self> {
        let min = (PIECE_TILES / 8) as i32;
        let grid = |c: i32| -> Result<i32> {
            if !(1..=256).contains(&c) {
                return Err(fail(format!("plan of {:?} cells outside 1..=256", plan.size_cells)));
            }
            Ok(((c + 1) / 2 * 2).max(min))
        };
        let (gw, gh) = (grid(plan.size_cells[0])?, grid(plan.size_cells[1])?);
        let mut layout = plan.to_layout(tables).map_err(fail)?;
        layout.grid_width = gw;
        layout.grid_height = gh;
        let value = serde_json::to_value(&layout).map_err(fail)?;
        let mut ident = value.clone();
        if let Some(o) = ident.as_object_mut() {
            o.remove("presetRooms");
        }
        let layout_sha256 = super::assembly::python_sha256(&ident);
        let tiles = plan_extent_tiles(&plan, tables);
        Ok(Self { plan, layout: value, layout_sha256, tiles })
    }
    /// Record of engine piece `i` (0 = the plan, otherwise empty).
    fn record(&self, i: i64) -> std::result::Result<PieceRecord, String> {
        let layout = if i == 0 {
            self.layout.clone()
        } else {
            let mut empty = crate::placement::MapPlan {
                pieces: Vec::new(),
                wild: Default::default(),
                ..self.plan.clone()
            }
            .to_layout(&NoSizes)
            .map_err(|e| e.to_string())?;
            empty.grid_width = (PIECE_TILES / 8) as i32;
            empty.grid_height = (PIECE_TILES / 8) as i32;
            empty.scope = format!("empty piece {i} beside the plan");
            serde_json::to_value(&empty).map_err(|e| e.to_string())?
        };
        Ok(PieceRecord {
            index: i,
            layout_seed: self.plan.seed,
            attempt: 0,
            rejected: Vec::new(),
            layout_sha256: if i == 0 { self.layout_sha256.clone() } else { String::new() },
            layout,
            assembly: None,
            layout_time: Duration::ZERO,
            assembly_time: Duration::ZERO,
        })
    }
    /// Does window `key` (16x16 tiles from its corner) overlap the plan rectangle?
    pub fn covers(&self, key: WindowKey) -> bool {
        let w = super::world::WINDOW_TILES;
        key.x < self.tiles[0] && key.x + w > 0 && key.z < self.tiles[1] && key.z + w > 0
    }
}
/// Plan rectangle in tiles. Wild (outdoor) rooms fill whole 8-tile cells, so a plan with
/// wild rooms spans `size_cells * 8`. A plan of presets alone ends where its pieces end:
/// a piece's extent is `PiecePlacement::size_tiles` when present (a preset level's
/// instance takes the level rect, whose last room row/column may be partial), else the
/// record's `lvlprest.txt` SizeX/SizeY. Window coverage (`covers`, `world::window_piece`),
/// the play-layer extent and the headless ground gate (`world::plan_tiles`) read this.
pub fn plan_extent_tiles(plan: &crate::placement::MapPlan, sizes: &dyn crate::placement::PieceSizes) -> [i64; 2] {
    let full = [plan.size_cells[0] as i64 * 8, plan.size_cells[1] as i64 * 8];
    let w = &plan.wild;
    if !w.cells.is_empty() || !w.rooms.is_empty() || plan.pieces.is_empty() {
        return full;
    }
    let mut e = [0i64; 2];
    for p in &plan.pieces {
        let Some(s) = p.size_tiles.or_else(|| sizes.size_tiles(p.def)) else { return full };
        for a in 0..2 {
            // The piece's tile origin (maze rooms and tile-joined levels set it).
            e[a] = e[a].max(p.tile_origin()[a] as i64 + s[a] as i64);
        }
    }
    [e[0].clamp(1, full[0]), e[1].clamp(1, full[1])]
}

struct NoSizes;
impl crate::placement::PieceSizes for NoSizes {
    fn size_tiles(&self, _: u16) -> Option<[i32; 2]> {
        None
    }
}

/// Thread-local original asset reader factory (each producer thread owns one).
pub type SourceFactory = Arc<dyn Fn() -> Result<Box<dyn AssetSource + Send>> + Send + Sync>;

/// Build the 43.8 MiB `act1_outdoors` terrain base packet lazily on first
/// Act I / mixed-biome window instead of unconditionally inside `ProducerInputs::from_window_sources`
/// (~490 ms saved on Harrogath / Act III / WSK cold opens). `D2R_TERRAIN_BASE_LAZY=0`: eager.
pub const TERRAIN_BASE_LAZY_ENV: &str = "D2R_TERRAIN_BASE_LAZY";
pub fn terrain_base_lazy_for(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}
fn terrain_base_lazy_on() -> bool {
    terrain_base_lazy_for(std::env::var(TERRAIN_BASE_LAZY_ENV).ok().as_deref())
}

#[derive(Clone)]
pub struct LazyTerrainBase {
    inner: Arc<LazyTerrainBaseInner>,
}
struct LazyAttempt {
    result: Mutex<Option<std::result::Result<Arc<terrain_cache::BasePacket>, String>>>,
    done: std::sync::Condvar,
}
impl LazyAttempt {
    fn new() -> Self {
        Self { result: Mutex::new(None), done: std::sync::Condvar::new() }
    }
    fn finish(&self, outcome: std::result::Result<Arc<terrain_cache::BasePacket>, String>) {
        let mut g = self.result.lock().unwrap_or_else(|p| p.into_inner());
        *g = Some(outcome);
        self.done.notify_all();
    }
    fn wait(&self) -> std::result::Result<Arc<terrain_cache::BasePacket>, String> {
        let mut g = self.result.lock().unwrap_or_else(|p| p.into_inner());
        while g.is_none() {
            g = self.done.wait(g).unwrap_or_else(|p| p.into_inner());
        }
        g.as_ref().unwrap().clone()
    }
}
struct LazyTerrainBaseState {
    packet: Option<Arc<terrain_cache::BasePacket>>,
    in_flight: Option<Arc<LazyAttempt>>,
    fallback_identity: Option<Arc<str>>,
}
struct LazyTerrainBaseInner {
    repo: std::path::PathBuf,
    state: Mutex<LazyTerrainBaseState>,
}
impl LazyTerrainBase {
    fn new(repo: &Path) -> Self {
        Self {
            inner: Arc::new(LazyTerrainBaseInner {
                repo: repo.to_path_buf(),
                state: Mutex::new(LazyTerrainBaseState { packet: None, in_flight: None, fallback_identity: None }),
            }),
        }
    }
    pub fn get(&self) -> Result<Arc<terrain_cache::BasePacket>> {
        self.get_with(|| terrain_base_packet(&self.inner.repo, d2r_assets::gamefiles::active()))
    }
    pub fn insert_prewarmed(&self, base: Arc<terrain_cache::BasePacket>) {
        let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.packet.is_some() {
            return;
        }
        if base.identity().starts_with(terrain_cache::UNIQUE_BASE) && state.fallback_identity.is_none() {
            state.fallback_identity = Some(Arc::from(base.identity()));
        }
        state.packet = Some(base);
    }
    fn get_with(&self, load: impl FnOnce() -> Result<(Arc<[u8]>, Arc<str>)>) -> Result<Arc<terrain_cache::BasePacket>> {
        enum Action {
            Hit(Arc<terrain_cache::BasePacket>),
            Wait(Arc<LazyAttempt>),
            Load(Arc<LazyAttempt>, Option<Arc<str>>),
        }
        let action = {
            let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(base) = state.packet.as_ref() {
                Action::Hit(base.clone())
            } else if let Some(attempt) = state.in_flight.as_ref() {
                Action::Wait(attempt.clone())
            } else {
                let attempt = Arc::new(LazyAttempt::new());
                state.in_flight = Some(attempt.clone());
                Action::Load(attempt, state.fallback_identity.clone())
            }
        };
        let (attempt, fallback) = match action {
            Action::Hit(base) => return Ok(base),
            Action::Wait(attempt) => return attempt.wait().map_err(ProducerError::Failed),
            Action::Load(attempt, fallback) => (attempt, fallback),
        };
        struct InFlightGuard<'a> {
            inner: &'a LazyTerrainBaseInner,
            attempt: &'a Arc<LazyAttempt>,
            completed: bool,
        }
        impl Drop for InFlightGuard<'_> {
            fn drop(&mut self) {
                if !self.completed {
                    {
                        let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
                        if state.in_flight.as_ref().is_some_and(|a| Arc::ptr_eq(a, self.attempt)) {
                            state.in_flight = None;
                        }
                    }
                    self.attempt.finish(Err("terrain base load panicked".to_owned()));
                }
            }
        }
        let mut guard = InFlightGuard { inner: &self.inner, attempt: &attempt, completed: false };
        let built = (|| {
            let (bytes, identity) = load().map_err(|e| e.to_string())?;
            let resolved = if identity.is_empty() { fallback.unwrap_or(identity) } else { identity };
            terrain_cache::BasePacket::parse_named(bytes, resolved).map(Arc::new).map_err(|e| e.to_string())
        })();
        let outcome = {
            let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.in_flight.as_ref().is_some_and(|a| Arc::ptr_eq(a, &attempt)) {
                state.in_flight = None;
            }
            match built {
                Ok(base) => {
                    let cached = state.packet.get_or_insert(base).clone();
                    if cached.identity().starts_with(terrain_cache::UNIQUE_BASE) && state.fallback_identity.is_none() {
                        state.fallback_identity = Some(Arc::from(cached.identity()));
                    }
                    Ok(cached)
                }
                Err(e) => Err(e),
            }
        };
        attempt.finish(outcome.clone());
        guard.completed = true;
        outcome.map_err(ProducerError::Failed)
    }
    pub(crate) fn release_idle(&self) -> usize {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .packet
            .take()
            .map_or(0, |b| b.byte_len())
    }
}

/// Immutable inputs shared by every window (load once, share via `Arc`).
#[derive(Clone)]
pub struct ProducerInputs {
    pub world: WorldConfig,
    pub layout: Arc<LayoutTables>,
    pub assembly: Arc<AssemblyShared>,
    pub floors: Arc<FloorTables>,
    /// Retained BMTC1101 base packet (`terrain_cache` doc) of `act1_outdoors` (lazy unless `D2R_TERRAIN_BASE_LAZY=0`).
    pub terrain_base: LazyTerrainBase,
    /// terrain_packet: base packets of the other biomes, made on a window's first request.
    pub terrain_bases: Arc<crate::terrain_packet::BiomeBases>,
    pub masks: Arc<dyn MaskChains>,
    pub window: Arc<WindowInputs>,
    /// AUTHORED preset anchor (`bank45/shore27/anchor-proof.json`), as stamps use it.
    pub anchor: [f32; 3],
    pub compute: Arc<dyn TerrainCompute>,
    pub source: SourceFactory,
    /// Piece source (corridor by default).
    pub pieces: PieceProvider,
}

/// Process-wide reuse of immutable `ProducerInputs::from_window_sources` tables
/// across area warps (`D2R_PRODUCER_INPUTS_CACHE=0`: reload every table on every warp).
/// Keeps a fresh `SourceCatalog` per warp so `srccache` idle release is unchanged.
pub const PRODUCER_INPUTS_CACHE_ENV: &str = "D2R_PRODUCER_INPUTS_CACHE";
pub(crate) fn producer_inputs_cache_on() -> bool {
    std::env::var(PRODUCER_INPUTS_CACHE_ENV).map_or(true, |v| v.trim() != "0")
}

#[derive(Clone)]
struct SharedPipeline17Tables {
    layout: Arc<LayoutTables>,
    assembly: Arc<AssemblyShared>,
    floors: Arc<FloorTables>,
    terrain_base: LazyTerrainBase,
    terrain_bases: Arc<crate::terrain_packet::BiomeBases>,
    masks: Arc<dyn MaskChains>,
    window_base: Arc<super::window_packets::BasePacket>,
    window_grass: Arc<super::window_packets::GrassTemplate>,
    anchor: [f32; 3],
}

fn pipeline17_table_cache() -> &'static Mutex<std::collections::HashMap<(std::path::PathBuf, Option<std::path::PathBuf>), SharedPipeline17Tables>> {
    static MAP: std::sync::OnceLock<Mutex<std::collections::HashMap<(std::path::PathBuf, Option<std::path::PathBuf>), SharedPipeline17Tables>>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Release heavy reloadable producer caches (terrain base packets, decoded mask chains,
/// and direct grass template tails) once window production has settled or on world close.
/// All released tables reload lazily on demand if another window is produced later.
pub fn release_idle_caches() -> usize {
    release_idle_caches_except(None)
}

pub fn release_idle_caches_except(keep_biome: Option<&str>) -> usize {
    let tables: Vec<SharedPipeline17Tables> = pipeline17_table_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
        .cloned()
        .collect();
    let keep_act1 = keep_biome.is_some_and(|b| b == crate::terrain_packet::ACT1_OUTDOORS);
    let mut freed = crate::terrain_packet::release_direct_packet_cache_except(keep_biome);
    for t in &tables {
        if !keep_act1 {
            freed += t.terrain_base.release_idle();
        }
        freed += t.terrain_bases.release_idle_except(keep_biome);
        freed += t.masks.release_idle();
        freed += t.window_grass.release_idle();
    }
    freed
}

impl ProducerInputs {
    /// The from_window_sources original-data roots and retained adapter inputs, with `compute`
    /// as the terrain compute stage. No region-5 intermediate product is read here.
    pub fn from_window_sources(repo: &Path, world: WorldConfig, compute: Arc<dyn TerrainCompute>) -> Result<Self> {
        let gf = d2r_assets::gamefiles::active();
        let cache_key = (
            std::fs::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf()),
            gf.map(|g| g.mirror().to_path_buf()),
        );
        let use_cache = producer_inputs_cache_on();
        if use_cache {
            if let Some(shared) = pipeline17_table_cache().lock().unwrap_or_else(|p| p.into_inner()).get(&cache_key).cloned() {
                let window = WindowInputs::endless_with_shared(repo, shared.window_base.clone(), shared.window_grass.clone()).map_err(fail)?;
                let repo_owned = repo.to_path_buf();
                let source: SourceFactory = Arc::new(move || {
                    Ok(Box::new(endless_roots(&repo_owned)?) as Box<dyn AssetSource + Send>)
                });
                return Ok(Self {
                    world,
                    layout: shared.layout,
                    assembly: shared.assembly,
                    floors: shared.floors,
                    terrain_base: shared.terrain_base,
                    terrain_bases: shared.terrain_bases,
                    masks: shared.masks,
                    window: Arc::new(window),
                    anchor: shared.anchor,
                    compute,
                    source,
                    pieces: PieceProvider::Corridor,
                });
            }
        }
        let w = repo.join("artifacts/blood-moor-map-worker");
        let read = |p: &Path| std::fs::read(p).map_err(|e| fail(format!("{}: {e}", p.display())));
        // arrow GameFiles: with the game storage active, the installed catalogue is the
        // storage index and lvlprest.txt is read from the storage.
        let layout_of = || -> Result<LayoutTables> { LayoutTables::load(&mut Roots::layout(repo).map_err(fail)?).map_err(fail) };
        let assembly_of = || -> Result<AssemblyShared> {
            Ok(AssemblyShared {
                catalog: match gf {
                    Some(g) => InstalledCatalog::from_paths(g.paths().map(str::to_owned)),
                    None => InstalledCatalog::from_catalog_json(&read(&repo.join(".local/catalog.json"))?).map_err(fail)?,
                },
                presets: PresetFiles::from_lvlprest_txt(&String::from_utf8_lossy(&match gf {
                    Some(g) => g.read("data/global/excel/lvlprest.txt").map_err(fail)?,
                    None => read(&w.join("source/data/global/excel/lvlprest.txt"))?,
                }))
                .map_err(fail)?,
            })
        };
        let floors_of = || -> Result<FloorTables> { FloorTables::load(&mut Roots::from_window_sources(repo).map_err(fail)?).map_err(fail) };
        let lazy_base = terrain_base_lazy_on();
        let base_of = || -> Result<LazyTerrainBase> {
            let b = LazyTerrainBase::new(repo);
            if !lazy_base {
                let _ = b.get()?;
            }
            Ok(b)
        };
        let window_of = || -> Result<WindowInputs> { WindowInputs::endless(repo).map_err(fail) };
        // The five tables are independent of each other and were loaded one after the other on
        // the thread that opens the world (0.2 s before the plan of a join could start). They load side by side now;
        // a failure is reported in the old order. D2R_PRODUCER_INPUTS_PAR=0: one after the other, as before.
        let (layout, assembly, floors, terrain_base, window) = if std::env::var("D2R_PRODUCER_INPUTS_PAR").is_ok_and(|v| v.trim() == "0") {
            (layout_of(), assembly_of(), floors_of(), base_of(), window_of())
        } else {
            std::thread::scope(|s| {
                let named = || std::thread::Builder::new().name("producer inputs".into());
                let (a, f, b, win) = (named().spawn_scoped(s, &assembly_of), named().spawn_scoped(s, &floors_of), named().spawn_scoped(s, &base_of), named().spawn_scoped(s, &window_of));
                let layout = layout_of();
                fn done<'s, T>(job: std::io::Result<std::thread::ScopedJoinHandle<'s, Result<T>>>, own: impl FnOnce() -> Result<T>) -> Result<T> {
                    match job {
                        Ok(job) => job.join().unwrap_or_else(|_| Err(fail("producer inputs thread panicked"))),
                        Err(_) => own(),
                    }
                }
                (layout, done(a, &assembly_of), done(f, &floors_of), done(b, &base_of), done(win, &window_of))
            })
        };
        let (layout, assembly, floors, terrain_base, window) = (layout?, assembly?, floors?, terrain_base?, window?);
        let masks = SourceMasks::new(endless_roots(repo)?);
        let anchor = match gf {
            Some(_) => super::window_packets::PRESET_ANCHOR.map(|x| x as f32),
            None => anchor_from_proof_json(&read(&repo.join("artifacts/developer-update43/bank45/shore27/anchor-proof.json"))?).map_err(fail)?,
        };
        let layout = Arc::new(layout);
        let assembly = Arc::new(assembly);
        let floors = Arc::new(floors);
        let terrain_bases: Arc<crate::terrain_packet::BiomeBases> = Default::default();
        let masks: Arc<dyn MaskChains> = Arc::new(masks);
        let window = Arc::new(window);
        if use_cache {
            pipeline17_table_cache().lock().unwrap_or_else(|p| p.into_inner()).insert(
                cache_key,
                SharedPipeline17Tables {
                    layout: layout.clone(),
                    assembly: assembly.clone(),
                    floors: floors.clone(),
                    terrain_base: terrain_base.clone(),
                    terrain_bases: terrain_bases.clone(),
                    masks: masks.clone(),
                    window_base: window.base.clone(),
                    window_grass: window.grass.clone(),
                    anchor,
                },
            );
        }
        let repo_owned = repo.to_path_buf();
        let source: SourceFactory = Arc::new(move || {
            Ok(Box::new(endless_roots(&repo_owned)?) as Box<dyn AssetSource + Send>)
        });
        Ok(Self {
            world,
            layout,
            assembly,
            floors,
            terrain_base,
            terrain_bases,
            masks,
            window,
            anchor,
            compute,
            source,
            pieces: PieceProvider::Corridor,
        })
    }

    /// Drive the engine from an explicit placement plan instead of the corridor.
    pub fn with_plan(mut self, plan: crate::placement::MapPlan) -> Result<Self> {
        self.pieces = PieceProvider::Plan(Arc::new(PlanPieces::new(plan, &self.layout)?));
        Ok(self)
    }

    /// Engine piece containing window `key`, `None` outside the generated area.
    pub fn window_piece(&self, key: WindowKey) -> Option<i64> {
        // A plan is one piece 0 of any size; no corridor strip.
        if let PieceProvider::Plan(p) = &self.pieces {
            return p.covers(key).then_some(0);
        }
        if let PieceProvider::Hybrid(p) = &self.pieces {
            let cell = super::hybrid::Cell::for_window(key);
            return p.window_ready(key).ok().filter(|&present| present).and_then(|_| cell.engine_index().ok());
        }
        match (&self.pieces, window_piece(key.x, key.z)) {
            (_, Corridor::Outside) => None,
            (PieceProvider::Corridor, Corridor::Inside(p)) => Some(p),
            (PieceProvider::Plan(_) | PieceProvider::Hybrid(_), _) => None,
        }
    }
}

/// terrain_packet: the terrain-cache base packet (header with CB4, arrays t10..t13 and t34).
///
/// - Prepared entry `terrain-base-act1_outdoors` installed at start: its cached packet
///   (same bytes as the build below).
/// - GameFiles active: built from the installed files (consts CB4 + terrain_packet arrays,
///   byte-equal to the capture, CPU test `d2r-assets --test terrain_arrays`).
/// - No GameFiles: the labelled LEGACY capture `region24/cache-packet.bin`.
/// - `D2R_TERRAIN_BASE=capture` forces the capture; `D2R_TERRAIN_BASE=installed` forces the
///   built packet and fails without GameFiles.
///
/// With the packet's source identity (`terrain_cache::BasePacket::parse_named`):
/// the prepared entry's output list, the CASC content keys of the files a build read, or the capture file's
/// identity (canonical path, length, modification time, unchanged across the read). Empty when the source
/// cannot be named; the base is then named uniquely in this process.
fn terrain_base_packet(repo: &Path, gf: Option<&d2r_assets::gamefiles::GameFiles>) -> Result<(Arc<[u8]>, Arc<str>)> {
    const CAPTURE: &str = "artifacts/blood-moor-map-worker/region24/cache-packet.bin";
    let switch = std::env::var("D2R_TERRAIN_BASE").ok();
    // Prepared at start (prep entry `terrain-base-act1_outdoors`, built from the installed files once).
    if switch.as_deref() != Some("capture") {
        if let Some(packet) = crate::terrain_packet::installed_named(crate::terrain_packet::ACT1_OUTDOORS) {
            let (packet, identity) = packet.map_err(fail)?;
            eprintln!("terrain arrays: {} B base packet from the prepared cache", packet.len());
            return Ok((packet.into(), identity));
        }
    }
    let gf = match (switch.as_deref(), gf) {
        (Some("capture"), _) | (None, None) => {
            let p = super::window_packets::residue(repo, CAPTURE);
            eprintln!("terrain arrays: LEGACY captured packet {}", p.display());
            let before = capture_identity(&p);
            let bytes: Arc<[u8]> = std::fs::read(&p).map_err(|e| fail(format!("{}: {e}", p.display())))?.into();
            let identity = before.filter(|b| Some(b) == capture_identity(&p).as_ref() && b.ends_with(&format!("|{}", bytes.len())));
            return Ok((bytes, Arc::from(identity.unwrap_or_default())));
        }
        (Some("installed") | None, Some(g)) => g,
        (Some("installed"), None) => return Err(fail("D2R_TERRAIN_BASE=installed needs the installed game files (set D2R_GAME_FILES)")),
        (Some(other), _) => return Err(fail(format!("D2R_TERRAIN_BASE={other}: expected `capture` or `installed`"))),
    };
    let t = std::time::Instant::now();
    if crate::terrain_packet::terrain_direct_on() {
        let (packet, identity) = crate::terrain_packet::build_biome_direct_named(crate::terrain_packet::ACT1_OUTDOORS, gf).map_err(fail)?;
        eprintln!("terrain arrays: {} B base packet from direct parallel CASC in {:.2} s", packet.len(), t.elapsed().as_secs_f64());
        return Ok((packet, identity));
    }
    let (packet, identity) = crate::terrain_packet::build_biome_named(crate::terrain_packet::ACT1_OUTDOORS, gf).map_err(fail)?;
    eprintln!("terrain arrays: {} B base packet from installed files in {:.1} s", packet.len(), t.elapsed().as_secs_f64());
    Ok((packet.into(), identity))
}

/// `capture|<canonical path>|<modification time ns>|<length>` of the LEGACY
/// capture file (metadata only), `None` when it cannot be read.
fn capture_identity(p: &Path) -> Option<String> {
    let path = std::fs::canonicalize(p).ok()?;
    let meta = std::fs::metadata(&path).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some(format!("capture|{}|{modified}|{}", path.display(), meta.len()))
}

/// AUTHORED read order: the from_window_sources roots (first hit wins, so region-5 inputs are
/// unchanged), then the full extraction `.local/extracted` when present, for
/// original files that the from_window_sources extractions lack (endless pieces use stamps,
/// definitions and channel textures outside the region-5 set).
pub fn endless_roots(repo: &Path) -> Result<Roots> {
    let mut roots = Roots::from_window_sources(repo).map_err(fail)?;
    let full = repo.join(".local/extracted");
    if full.exists() && d2r_assets::gamefiles::active().is_none() {
        roots.0.push(d2r_assets::source::ExtractedFolder::new(full).map_err(fail)?);
    }
    Ok(roots)
}

/// Cache bounds of a [`WindowEngine`].
#[derive(Clone, Copy, Debug)]
pub struct EngineConfig {
    /// Assembled pieces kept (each neighbourhood build needs 3).
    pub max_pieces: usize,
    /// Neighbourhood scenes + stamp sets kept (one per centre piece).
    pub max_neighbourhoods: usize,
}
impl Default for EngineConfig {
    fn default() -> Self {
        Self { max_pieces: 5, max_neighbourhoods: 2 }
    }
}

/// One generated piece with its step-F floor records.
pub struct PieceData {
    plan_stamps: std::sync::OnceLock<std::result::Result<Arc<StampSet>, String>>,
    pub record: PieceRecord,
    /// Region tile -> four floor mask words (`combined` records, later replace earlier).
    pub floors: FloorLookup,
    pub floor_records: usize,
    pub floor_unresolved: usize,
    pub floors_time: Duration,
    /// Region tile -> biome key of its room (coldplains, [`super::floors::PieceFloors::tile_biomes`]).
    pub biomes: std::collections::HashMap<[i64; 2], Arc<str>>,
}

/// Scene and stamps of the pieces `centre-1..=centre+1` (AUTHORED neighbourhood).
pub struct Neighbourhood {
    window_inputs: Arc<WindowInputs>,
    pub centre: i64,
    /// (index, layout seed, attempt, layout SHA-256) per piece in order.
    pub pieces: Vec<(i64, u32, u32, String)>,
    /// Window-data scene; `Err` when a placement's model is neither in the region-5
    /// catalog folders nor importable from the original files (the window data stage
    /// then reports UNRESOLVED; the compute input stages do not need the scene).
    pub scene: std::result::Result<WindowScene, String>,
    pub stamps: Arc<StampSet>,
    pub build_time: Duration,
}

#[derive(Clone, Debug, Default)]
pub struct WindowTiming {
    /// Waiting for / building pieces + neighbourhood (0 when cached).
    pub neighbourhood: Duration,
    pub floors: Duration,
    pub stamps: Duration,
    pub packet: Duration,
    /// BMTC1101 serialization + SHA-256.
    pub serialize: Duration,
    pub compute: Duration,
    pub bank: Duration,
    pub foliage: Duration,
    pub grass: Duration,
    /// Grass-input content hash + runtime grass label.
    pub label: Duration,
    pub total: Duration,
}

/// A finished window: the streamer roles and producer facts.
pub struct ProducedWindow<P = Arc<[u8]>> {
    pub key: WindowKey,
    pub piece: i64,
    pub window: GeneratedWindow<P>,
    pub packet_sha256: String,
    pub packet_bytes: u64,
    pub timing: WindowTiming,
}
impl ProducedWindow {
    /// Bytes of the five roles.
    pub fn bytes(&self) -> u64 {
        let w = &self.window;
        (w.bank.len() + w.foliage.len() + w.grass_runtime.len() + w.grass_input.len() + w.source_wind.len()) as u64
    }
    /// A `GeneratedWindow` sharing this window's byte allocations.
    pub fn generated(&self) -> GeneratedWindow {
        let w = &self.window;
        GeneratedWindow {
            key: w.key,
            bank: w.bank.clone(),
            foliage: w.foliage.clone(),
            grass_runtime: w.grass_runtime.clone(),
            grass_input: w.grass_input.clone(),
            source_wind: w.source_wind.clone(),
            grass_input_label: w.grass_input_label.clone(),
            provenance: w.provenance.clone(),
        }
    }
}

/// The CPU stages ran; the original terrain compute is not available for the packet.
#[derive(Clone, Debug)]
pub struct ComputeUnavailable {
    pub key: WindowKey,
    pub piece: i64,
    pub packet_sha256: String,
    pub packet_bytes: u64,
    pub timing: WindowTiming,
    pub reason: String,
    /// Window-data scene / source problem (models, raw vertices, texture files of the
    /// owned placements) that would apply after the compute stage.
    pub scene_error: Option<String>,
}

pub enum WindowOutcome<P = Arc<[u8]>> {
    Ready(ProducedWindow<P>),
    /// Z outside the authored strip: not generated.
    Outside(WindowKey),
    ComputeUnavailable(ComputeUnavailable),
}

/// gate1177: off switch of the early collision gate ([`WindowEngine::piece_gate`]).
pub const GATE_EARLY_ENV: &str = "D2R_GATE_EARLY1177";
/// gate1177: on unless the switch reads `0`.
pub fn gate_early(v: Option<&str>) -> bool {
    v.is_none_or(|v| v.trim() != "0")
}

/// Deterministic, thread-safe window function with bounded caches.
pub struct WindowEngine {
    inputs: ProducerInputs,
    cache: Arc<EngineCache>,
}

type PieceFrame = Option<[i64; 2]>;

pub struct PrewarmedPlan {
    pub piece0: Arc<PieceData>,
    pub stamps: Arc<StampSet>,
    pub hood0: Option<Arc<Neighbourhood>>,
}

struct EngineCache {
    pieces: SingleFlight<(PieceFrame, i64), PieceData>,
    hoods: SingleFlight<(PieceFrame, i64, u16), Neighbourhood>,
    prewarmed_piece0: Option<Arc<PieceData>>,
    prewarmed_hood0: Option<Arc<Neighbourhood>>,
    sources: Mutex<Vec<Box<dyn AssetSource + Send>>>,
    /// Definition expansions shared by every piece assembly of this engine (928; immutable
    /// original data, the same result one reader reused across pieces gives).
    expansions: ExpansionCache,
    /// Variation draw-source factory of [`variation_choice`] (built on first assembly).
    variation: std::sync::OnceLock<Option<super::seed_world::VariationFactory>>,
    /// LvlTypes/LvlPrest columns of the preset floor variant picks (loaded on first piece).
    special: std::sync::OnceLock<std::result::Result<Arc<super::special_tiles::PickTables>, String>>,
    /// Per-engine memo of a cross-warp `plan_piece_cache` hit (piece 0).
    plan_piece_hit: std::sync::OnceLock<Option<Arc<PieceData>>>,
}

/// Compute-input stage result of one window.
pub struct StagedWindow {
    pub key: WindowKey,
    pub piece: i64,
    pub neighbourhood: Arc<Neighbourhood>,
    pub packet: RingPacket,
    /// mixed: the window's other biomes ([`MixedPart`]); empty for a one-biome window.
    pub mixed: Vec<MixedPart>,
    /// The window's own grass template and bank IBL ([`WindowInputs`] of its biome); `None` keeps the
    /// neighbourhood's inputs (act1_outdoors windows, room-less windows, switches off).
    pub inputs: Option<Arc<WindowInputs>>,
    pub stamp_block: Vec<u8>,
    pub floor_unresolved: usize,
    pub timing: WindowTiming,
}

/// Mixed biomes (Act IV town): one more biome of a window whose ring tiles name several biomes. The
/// original terrain dispatch takes each tile's effective biome resource (its 672-byte parameter block and the tile's
/// output material slot, STATIC). Here the window's ring is composited once per biome base packet (same stamps, floors
/// and masks) and the ring tiles of this biome are taken from its composite
/// ([`compute::TerrainCompute::compute_mixed`]). The
/// numeric output material slot (tile record byte 384) stays 0 for every biome (UNRESOLVED; it selects the grass rows).
pub struct MixedPart {
    pub stem: Arc<str>,
    pub packet: RingPacket,
    /// Ring tile indices `k = z * 18 + x` this biome owns.
    pub tiles: Vec<usize>,
}

/// Act IV: the frame grass table follows the plan biomes in acts II-V (off `D2R_PLAN_GRASS=0`).
pub fn plan_grass_on() -> bool {
    std::env::var("D2R_PLAN_GRASS").as_deref() != Ok("0")
}
/// The bank IBL (t34/t37) of the window's own biome cubemap (`biomes/{stem}.json` cubemap, as the River of
/// Flame plan did plan-wide in secondary_shadows); `D2R_WINDOW_IBL=0`: the act1_outdoors IBL of the base packet.
pub fn window_ibl_on() -> bool {
    std::env::var("D2R_WINDOW_IBL").map_or(true, |v| v.trim() != "0")
}
type BankBase = std::result::Result<Arc<super::window_packets::BasePacket>, String>;
static BANK_IBL: std::sync::OnceLock<Mutex<std::collections::HashMap<String, BankBase>>> = std::sync::OnceLock::new();
/// mixed: `D2R_MIXED_BIOME=0` keeps the act1_outdoors base packet for a mixed window (WITHHELD, as before).
pub fn mixed_biomes_on() -> bool {
    std::env::var("D2R_MIXED_BIOME").map_or(true, |v| v.trim() != "0")
}

/// Build neighbourhood `WindowScene` in lazy terrain mode (`WindowScene::from_pieces_lazy`),
/// importing and building terrain surfaces only for placements within `TERRAIN_MARGIN` of demanded windows
/// instead of all 200+ TerrainMaterial models across the entire 4-level plan upfront.
/// `D2R_HOOD_LAZY_TERRAIN=0`: eager `WindowScene::from_pieces`, as before.
pub(crate) fn hood_lazy_terrain() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| hood_lazy_terrain_for(std::env::var("D2R_HOOD_LAZY_TERRAIN").ok().as_deref()))
}
fn hood_lazy_terrain_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

/// Thread-safe cache of original model pieces and neighbourhoods.
impl WindowEngine {
    /// Resolve the window's inputs from its biome assets. Grass rows,
    /// blade atlas and wind of its biome ([`GrassTemplate::for_biome`]) and the bank IBL of its biome's cubemap,
    /// in place of the act1_outdoors defaults. act1_outdoors windows keep the neighbourhood's inputs (byte-identical).
    /// A mixed window takes its primary biome (the terrain composite's primary); when another biome's grass differs
    /// that is reported: the original selects each tile's biome slot (grass rows 2920 + b*150, per-biome draws on
    /// CB2[0].x), which this producer does not implement yet (b = 0 only).
    fn window_inputs(&self, key: WindowKey, hood: &Neighbourhood, primary: &str, stems: &std::collections::BTreeSet<&str>, src: &mut dyn AssetSource) -> Result<Option<Arc<WindowInputs>>> {
        if primary == crate::terrain_packet::ACT1_OUTDOORS {
            return Ok(None);
        }
        let mut inputs = (*hood.window_inputs).clone();
        let mut changed = false;
        let biome_bytes = |src: &mut dyn AssetSource, stem: &str| src.read(&format!("data/hd/env/biome/{stem}.json")).map(|b| b.bytes().to_vec())
            .map_err(|e| ProducerError::Unresolved(format!("window {key}: biome {stem}: {e}")));
        if super::window_packets::window_grass_on() {
            let bytes = biome_bytes(src, primary)?;
            match hood.window_inputs.grass.for_biome(primary, &bytes) {
                Ok(t) => {
                    for &other in stems.iter().filter(|&&s| s != primary) {
                        let ob = biome_bytes(src, other)?;
                        let same = match hood.window_inputs.grass.for_biome(other, &ob) { Ok(o) => t.same_grass(&o), Err(_) => false };
                        if !same {
                            eprintln!("906 GRASS window {key}: biome {other} tiles take the grass of primary {primary} (UNRESOLVED here: per-tile biome slot b, rows 2920 + b*150, not implemented)");
                        }
                    }
                    inputs.grass = t;
                    changed = true;
                }
                Err(_) => {} // reported once per biome by for_biome
            }
        }
        if window_ibl_on() {
            let cache = BANK_IBL.get_or_init(Default::default);
            let cached = cache.lock().map_err(|_| fail("bank IBL lock"))?.get(primary).cloned();
            let r = match cached {
                Some(r) => r,
                None => {
                    let path = format!("data/hd/env/biome/{primary}.json");
                    let r = hood.window_inputs.base.river_ibl(std::iter::once(path.as_str()), &mut |p| src.read(p)
                        .map(|b| b.bytes().to_vec()).map_err(|e| super::window_packets::WindowError(e.to_string())))
                        .map(Arc::new).map_err(|e| e.to_string());
                    match &r {
                        Ok(_) => eprintln!("906 IBL biome {primary}: bank IBL t34/t37 from the biome's cubemap"),
                        Err(e) => eprintln!("906 IBL biome {primary}: UNRESOLVED {e}; act1_outdoors IBL kept"),
                    }
                    cache.lock().map_err(|_| fail("bank IBL lock"))?.insert(primary.to_owned(), r.clone());
                    r
                }
            };
            if let Ok(base) = r {
                inputs.base = base;
                changed = true;
            }
        }
        Ok(changed.then(|| Arc::new(inputs)))
    }

    pub fn new(inputs: ProducerInputs, cfg: EngineConfig) -> Self {
        Self::with_expansions(inputs, cfg, ExpansionCache::default())
    }
    /// An engine whose definition expansions live in `expansions` (see
    /// [`ExpansionCache::of_root`]); [`Self::new`] gives every engine its own, as before.
    pub fn with_expansions(inputs: ProducerInputs, cfg: EngineConfig, expansions: ExpansionCache) -> Self {
        Self {
            inputs,
            cache: Arc::new(EngineCache {
                pieces: SingleFlight::new(cfg.max_pieces.max(3)),
                hoods: SingleFlight::new(cfg.max_neighbourhoods),
                prewarmed_piece0: None,
                prewarmed_hood0: None,
                sources: Mutex::new(Vec::new()),
                expansions,
                variation: std::sync::OnceLock::new(),
                special: std::sync::OnceLock::new(),
                plan_piece_hit: std::sync::OnceLock::new(),
            }),
        }
    }

    pub fn with_prewarmed_plan(
        inputs: ProducerInputs,
        cfg: EngineConfig,
        expansions: ExpansionCache,
        piece0: Arc<PieceData>,
        hood0: Option<Arc<Neighbourhood>>,
        stamp_set: Option<Arc<StampSet>>,
    ) -> Self {
        if let Some(stamps) = stamp_set.or_else(|| hood0.as_ref().map(|h| h.stamps.clone())) {
            let _ = piece0.plan_stamps.set(Ok(stamps));
        }
        let engine = Self {
            inputs,
            cache: Arc::new(EngineCache {
                pieces: SingleFlight::new(cfg.max_pieces.max(3)),
                hoods: SingleFlight::new(cfg.max_neighbourhoods),
                prewarmed_piece0: Some(piece0.clone()),
                prewarmed_hood0: hood0,
                sources: Mutex::new(Vec::new()),
                expansions,
                variation: std::sync::OnceLock::new(),
                special: std::sync::OnceLock::new(),
                plan_piece_hit: std::sync::OnceLock::new(),
            }),
        };
        if let Some(k) = engine.plan_piece_key(0) {
            Self::plan_piece_insert(k, piece0);
        }
        engine
    }

    /// An immutable projection with the same cache and original input budget.
    pub fn with_hybrid_frame(&self, frame: super::hybrid::RenderFrame) -> Option<Self> {
        let PieceProvider::Hybrid(runtime) = &self.inputs.pieces else { return None };
        let mut inputs = self.inputs.clone();
        inputs.pieces = PieceProvider::Hybrid(Arc::new(runtime.with_frame(frame)));
        Some(Self { inputs, cache: self.cache.clone() })
    }

    fn piece_frame(&self) -> PieceFrame {
        match &self.inputs.pieces {
            PieceProvider::Hybrid(runtime) => Some(runtime.render_frame().origin().0),
            _ => None,
        }
    }
    pub fn inputs(&self) -> &ProducerInputs {
        &self.inputs
    }
    /// Approximate heap bytes of the shared definition expansions (928b accounting).
    pub fn expansion_bytes(&self) -> usize {
        self.cache.expansions.heap_bytes()
    }
    /// Resident (piece indices, neighbourhood centres) and eviction counters.
    pub fn residency(&self) -> (Vec<i64>, Vec<i64>, u64, u64) {
        let mut p: Vec<_> = self.cache.pieces.resident().into_iter().map(|(_, piece)| piece).collect();
        let mut h: Vec<_> = self.cache.hoods.resident().into_iter().map(|(_, piece, _)| piece).collect();
        if self.cache.prewarmed_piece0.is_some() && !p.contains(&0) {
            p.push(0);
        }
        if self.cache.prewarmed_hood0.is_some() && !h.contains(&0) {
            h.push(0);
        }
        p.sort_unstable();
        h.sort_unstable();
        (p, h, self.cache.pieces.evicted(), self.cache.hoods.evicted())
    }

    /// The preset definitions of a piece's layout expanded on several threads, with the variation
    /// tables of their sites, before the assembly places them one by one. The default increases from 6 to
    /// `available_parallelism().clamp(6, 12)` (`D2R_PREEXPAND_WIDE=0`: legacy 6, max 8) during `opening_plan` when
    /// no seed windows are running yet. `D2R_PREEXPAND_THREADS=<n>` overrides explicitly.
    fn preexpand_threads_for(explicit: Option<&str>, wide: bool, cpus: usize) -> usize {
        if let Some(n) = explicit.and_then(|v| v.trim().parse::<usize>().ok()) {
            return n.min(if wide { 16 } else { 8 });
        }
        if wide {
            cpus.clamp(6, 12)
        } else {
            6
        }
    }
    fn preexpand_threads() -> usize {
        static THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *THREADS.get_or_init(|| {
            let wide = std::env::var("D2R_PREEXPAND_WIDE").map_or(true, |v| v.trim() != "0");
            let cpus = std::thread::available_parallelism().map(usize::from).unwrap_or(8);
            Self::preexpand_threads_for(std::env::var("D2R_PREEXPAND_THREADS").ok().as_deref(), wide, cpus)
        })
    }
    /// The definitions of `layout`'s tiles the expansion cache lacks (empty: nothing worth a thread).
    fn preexpand_todo(&self, layout: &serde_json::Value) -> Vec<String> {
        if Self::preexpand_threads() < 2 {
            return Vec::new();
        }
        let inputs = super::assembly::AssemblyInputs { catalog: &self.inputs.assembly.catalog, presets: &self.inputs.assembly.presets };
        let todo = super::assembly::tile_definitions(layout, &inputs, &self.cache.expansions);
        if todo.len() < 4 { Vec::new() } else { todo }
    }
    /// Expands `todo` on this thread and up to `threads - 1` more.
    fn preexpand_run_cancellable(&self, todo: &[String], cancel: Option<&std::sync::atomic::AtomicBool>) {
        if todo.is_empty() || cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            return;
        }
        let t = Instant::now();
        let threads = Self::preexpand_threads().clamp(1, todo.len());
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let _ = self.with_source(|src| {
                let mut draws = self.cache.variation.get_or_init(|| variation_factory(self.inputs.source.clone())).as_ref().map(|f| f());
                while let Some(name) = todo.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
                        break;
                    }
                    super::assembly::expand_into(name, &self.inputs.assembly.catalog, src, &self.cache.expansions, draws.as_deref_mut());
                }
                Ok(())
            });
        };
        std::thread::scope(|s| {
            for _ in 1..threads {
                if std::thread::Builder::new().name("definitions".into()).spawn_scoped(s, &work).is_err() {
                    break;
                }
            }
            work();
        });
        eprintln!("906 definitions: {} preset definitions expanded on {} threads in {:.0} ms beside the layout annotation", todo.len(), threads, t.elapsed().as_secs_f64() * 1e3);
    }
    fn with_source<T>(&self, f: impl FnOnce(&mut dyn AssetSource) -> Result<T>) -> Result<T> {
        let pooled = self.cache.sources.lock().unwrap_or_else(|p| p.into_inner()).pop();
        let mut src = match pooled {
            Some(s) => s,
            None => (self.inputs.source)()?,
        };
        let r = f(&mut *src);
        self.cache.sources.lock().unwrap_or_else(|p| p.into_inner()).push(src);
        r
    }

    /// Generated + assembled piece `i` with its floors (cached, single flight).
    pub fn piece(&self, i: i64) -> Result<Arc<PieceData>> {
        if i == 0 && self.piece_frame().is_none() {
            if let Some(hit) = &self.cache.prewarmed_piece0 {
                return Ok(hit.clone());
            }
        }
        if let Some(hit) = self.cache.pieces.get_built((self.piece_frame(), i)) {
            return Ok(hit);
        }
        self.with_source(|src| self.piece_with(i, src))
    }
    /// The piece record of piece `i` with the stone preset floor variant picks in its layout: the input of both the
    /// assembly ([`Self::piece`]) and the collision gate ([`Self::piece_gate`]). `log`: print the picks line.
    fn annotated_record(&self, i: i64, src: &mut dyn AssetSource, log: bool) -> std::result::Result<PieceRecord, String> {
        self.annotated_record_cancellable(i, src, log, log, None)?
            .ok_or_else(|| "piece record build cancelled".to_owned())
    }
    fn annotated_record_cancellable(
        &self,
        i: i64,
        src: &mut dyn AssetSource,
        log: bool,
        preexpand: bool,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> std::result::Result<Option<PieceRecord>, String> {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            return Ok(None);
        }
        let inputs = &self.inputs;
        let mut record = match &inputs.pieces {
            PieceProvider::Corridor => select_piece(&inputs.layout, &inputs.world, i)?,
            PieceProvider::Plan(p) => p.record(i)?,
            PieceProvider::Hybrid(p) => p.piece_record(i)?,
        };
        let todo = if preexpand { self.preexpand_todo(&record.layout) } else { Vec::new() };
        std::thread::scope(|scope| -> std::result::Result<(), String> {
            if !todo.is_empty() {
                let todo = &todo;
                let _ = std::thread::Builder::new().name("definitions".into()).spawn_scoped(scope, move || self.preexpand_run_cancellable(todo, cancel));
            }
            if super::special_tiles::enabled() && !cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
                let tables = self
                    .cache
                    .special
                    .get_or_init(|| super::special_tiles::PickTables::load(&mut *src).map(Arc::new).map_err(|e| e.0))
                    .clone()
                    .map_err(|e| format!("special tiles tables: {e}"))?;
                let mut pr = super::special_tiles::PickReader::default();
                let make_src = || (inputs.source)().map_err(|e| super::special_tiles::PickError(e.to_string()));
                let rep = super::special_tiles::annotate_layout_par(
                    &mut record.layout,
                    &tables,
                    &inputs.assembly.presets,
                    &mut pr,
                    &mut *src,
                    &make_src,
                    super::special_tiles::BorderPolicy::default(),
                );
                if let Err(e) = std::thread::Builder::new().name("pick reader drop".into()).spawn(move || drop(pr)) {
                    eprintln!("906 pick reader drop: no thread ({e}); freed by the spawn error");
                }
                let rep = rep.map_err(|e| format!("special tiles piece {i}: {e}"))?;
                if log {
                    eprintln!(
                        "stone special tile picks piece {i}: {} picks, {} with an HD special preset, {} room draws, {} rooms skipped",
                        rep.picks, rep.special, rep.draws, rep.skipped.len()
                    );
                }
            }
            Ok(())
        })?;
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            return Ok(None);
        }
        Ok(Some(record))
    }

}
/// The piece floors are built beside the piece assembly (`D2R_PIECE_FLOORS_PAR=0`: after it).
fn piece_floors_parallel() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PIECE_FLOORS_PAR").map_or(true, |v| v.trim() != "0"))
}

/// Bounded 4-slot LRU cache of assembled immutable `PieceData` for
/// `PieceProvider::Plan` (keyed by `layout_sha256`, anchor, `special_tiles::enabled()`, and
/// `variation_label()`), so revisiting another level in the same joined plan (e.g. Harrogath 109
/// -> Act IV / Act II -> Frigid Highlands 111) skips re-running `stone` + `assemble_typed` +
/// `piece_floors` + `StampSet::from_pieces`. `D2R_PLAN_PIECE_CACHE=0`: rebuild on every warp.
pub const PLAN_PIECE_CACHE_ENV: &str = "D2R_PLAN_PIECE_CACHE";
fn plan_piece_cache_on() -> bool {
    std::env::var(PLAN_PIECE_CACHE_ENV).map_or(true, |v| v.trim() != "0")
}
type PlanPieceKey = (String, [u32; 3], bool, Option<String>);
fn plan_piece_cache() -> &'static Mutex<Vec<(PlanPieceKey, Arc<PieceData>)>> {
    static CACHE: std::sync::OnceLock<Mutex<Vec<(PlanPieceKey, Arc<PieceData>)>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

impl WindowEngine {
    fn plan_piece_key(&self, i: i64) -> Option<PlanPieceKey> {
        if i != 0 || !plan_piece_cache_on() {
            return None;
        }
        if let PieceProvider::Plan(p) = &self.inputs.pieces {
            Some((
                p.layout_sha256.clone(),
                self.inputs.anchor.map(f32::to_bits),
                super::special_tiles::enabled(),
                variation_label(),
            ))
        } else {
            None
        }
    }
    fn plan_piece_insert(k: PlanPieceKey, piece: Arc<PieceData>) {
        let mut lru = plan_piece_cache().lock().unwrap_or_else(|p| p.into_inner());
        lru.retain(|(ek, _)| ek != &k);
        lru.insert(0, (k, piece));
        lru.truncate(4);
    }
    fn plan_piece_peek(k: &PlanPieceKey) -> Option<Arc<PieceData>> {
        let lru = plan_piece_cache().lock().unwrap_or_else(|p| p.into_inner());
        lru.iter().find(|(ek, _)| ek == k).map(|(_, p)| p.clone())
    }
    fn plan_piece_get(k: &PlanPieceKey) -> Option<Arc<PieceData>> {
        let mut lru = plan_piece_cache().lock().unwrap_or_else(|p| p.into_inner());
        let pos = lru.iter().position(|(ek, _)| ek == k)?;
        let entry = lru.remove(pos);
        let hit = entry.1.clone();
        lru.insert(0, entry);
        Some(hit)
    }
    fn plan_piece_hit(&self, k: &PlanPieceKey) -> Option<Arc<PieceData>> {
        self.cache.plan_piece_hit.get_or_init(|| {
            let hit = Self::plan_piece_get(k)?;
            eprintln!(
                "plan_piece_cache hit layout={} ({}=0 off)",
                &k.0[..k.0.len().min(12)],
                PLAN_PIECE_CACHE_ENV
            );
            Some(hit)
        }).clone()
    }
    fn build_piece_data(
        &self,
        i: i64,
        src: &mut dyn AssetSource,
        cancel: Option<&std::sync::atomic::AtomicBool>,
        run_coincident: bool,
    ) -> std::result::Result<Option<PieceData>, String> {
        let cancelled = || cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed));
        if cancelled() {
            return Ok(None);
        }
        let inputs = &self.inputs;
        let Some(mut record) = self.annotated_record_cancellable(i, &mut *src, run_coincident, true, cancel)? else {
            return Ok(None);
        };
        if cancelled() {
            return Ok(None);
        }
        let hybrid = matches!(inputs.pieces, PieceProvider::Hybrid(_));
        let cell = hybrid.then(|| super::hybrid::Cell::from_engine_index(i));
        let assemble = |record: &PieceRecord, src: &mut dyn AssetSource| -> std::result::Result<Option<(Arc<super::assembly::AssembledPiece>, Duration)>, String> {
            if cancelled() {
                return Ok(None);
            }
            let mut reader = DefinitionReader::with_cache(&mut *src, self.cache.expansions.clone());
            if let Some(f) = self.cache.variation.get_or_init(|| variation_factory(inputs.source.clone())) {
                reader.set_variation_draw_source(f());
            }
            let source = super::assembly::AssemblyInputs { catalog: &inputs.assembly.catalog, presets: &inputs.assembly.presets };
            let started = Instant::now();
            let layout = match cell {
                Some(cell) => super::hybrid::translated_layout(&record.layout, cell)?,
                None => super::assembly::join_piece(&record.layout, record.index),
            };
            self.preexpand_run_cancellable(&self.preexpand_todo(&layout), cancel);
            if cancelled() {
                return Ok(None);
            }
            let doc = super::assembly::assemble_typed(&layout, ORIGIN_TILE, &source, &mut reader).map_err(|e| e.to_string())?;
            let time = started.elapsed();
            let doc = Arc::new(doc);
            if run_coincident && !hybrid {
                let count = move |doc: &AssembledPiece| {
                    let c = coincident_placements(doc, COINCIDENT_TOLERANCE);
                    eprintln!(
                        "906 COINCIDENT placements piece {i}: {} pairs (slot+slot {}, slot+fixed {}, fixed+fixed {}) of {} placements",
                        c["pairs"], c["slotSlot"], c["slotFixed"], c["fixedFixed"], c["placements"]
                    );
                    if let Ok(mut m) = COINCIDENT.lock() {
                        m.insert(i, c);
                    }
                };
                let beside = !std::env::var("D2R_COINCIDENT_BESIDE").is_ok_and(|v| v.trim() == "0");
                let job = doc.clone();
                if !beside || std::thread::Builder::new().name("coincident placements".into()).spawn(move || count(&job)).is_err() {
                    count(&doc);
                }
            }
            Ok(Some((doc, time)))
        };
        let floors_of = |layout: &serde_json::Value| {
            if cancelled() {
                return Ok(None);
            }
            let t = Instant::now();
            let make_src = || (inputs.source)().map_err(|e| super::floors::FloorError(e.to_string()));
            let f = super::floors::piece_floors_par(
                layout,
                if cell.is_some() { 0 } else { i },
                ORIGIN_TILE,
                &inputs.floors,
                &make_src,
            )
            .map_err(|e| e.to_string())?;
            Ok::<_, String>(Some((f, t.elapsed())))
        };
        let (assembled, floored) = if piece_floors_parallel() {
            std::thread::scope(|scope| {
                let layout = &record.layout;
                let job = std::thread::Builder::new().name("piece floors".into()).spawn_scoped(scope, || {
                    floors_of(layout)
                });
                let assembled = assemble(&record, &mut *src);
                let floored = match job {
                    Ok(job) => job.join().unwrap_or_else(|_| Err("piece floors thread panicked".into())),
                    Err(_) => floors_of(layout),
                };
                (assembled, floored)
            })
        } else {
            let assembled = assemble(&record, &mut *src);
            let floored = floors_of(&record.layout);
            (assembled, floored)
        };
        let Some((doc, assembly_time)) = assembled? else {
            return Ok(None);
        };
        let Some((f, floors_time)) = floored? else {
            return Ok(None);
        };
        if cancelled() {
            return Ok(None);
        }
        record.assembly = Some(doc);
        record.assembly_time = assembly_time;
        let mut floors = terrain_cache::floor_lookup(&f.combined);
        let mut biomes = f.tile_biomes;
        if let Some(cell) = cell {
            let [dx, dz] = cell.tile_origin()?;
            floors = floors.into_iter().map(|([x, z], value)| ([x + dx, z + dz], value)).collect();
            biomes = biomes.into_iter().map(|([x, z], value)| ([x + dx, z + dz], value)).collect();
        }
        Ok(Some(PieceData {
            plan_stamps: Default::default(),
            floors,
            floor_records: f.combined.len(),
            floor_unresolved: f.unresolved.len(),
            floors_time,
            biomes,
            record,
        }))
    }
    pub fn prewarm_plan_cancellable(
        &self,
        build_hood: bool,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<PrewarmedPlan>> {
        if !matches!(&self.inputs.pieces, PieceProvider::Plan(_)) {
            return Err(fail("prewarm_plan_cancellable requires PieceProvider::Plan"));
        }
        let cancelled = || cancel.load(std::sync::atomic::Ordering::Relaxed);
        if cancelled() {
            return Ok(None);
        }
        let piece0 = if let Some(hit) = &self.cache.prewarmed_piece0 {
            hit.clone()
        } else if let Some(hit) = self.cache.pieces.get_built((None, 0)) {
            hit
        } else if let Some(hit) = self.plan_piece_key(0).as_ref().and_then(Self::plan_piece_peek) {
            hit
        } else {
            let Some(built) = self.with_source(|src| {
                self.build_piece_data(0, src, Some(cancel), false).map_err(ProducerError::Failed)
            })? else {
                return Ok(None);
            };
            Arc::new(built)
        };
        if cancelled() {
            return Ok(None);
        }
        let stamps = piece0.joined_stamps(self.inputs.anchor).map_err(fail)?;
        if cancelled() {
            return Ok(None);
        }
        let hood0 = if build_hood {
            if let Some(hit) = &self.cache.prewarmed_hood0 {
                Some(hit.clone())
            } else {
                let hood = self.with_source(|src| {
                    self.build_neighbourhood(0, std::slice::from_ref(&piece0), src).map_err(ProducerError::Failed)
                })?;
                if cancelled() {
                    return Ok(None);
                }
                Some(Arc::new(hood))
            }
        } else {
            None
        };
        Ok(Some(PrewarmedPlan { piece0, stamps, hood0 }))
    }
    fn piece_with(&self, i: i64, src: &mut dyn AssetSource) -> Result<Arc<PieceData>> {
        if i == 0 && self.piece_frame().is_none() {
            if let Some(hit) = &self.cache.prewarmed_piece0 {
                return Ok(hit.clone());
            }
        }
        if let Some(hit) = self.cache.pieces.get_built((self.piece_frame(), i)) {
            return Ok(hit);
        }
        let plan_key = self.plan_piece_key(i);
        if let Some(ref k) = plan_key {
            if let Some(hit) = self.plan_piece_hit(k) {
                return Ok(hit);
            }
        }
        let built = self.cache.pieces
            .get_or_build((self.piece_frame(), i), || {
                self.build_piece_data(i, &mut *src, None, true)?
                    .ok_or_else(|| "piece build cancelled".to_owned())
            })
            .map_err(ProducerError::Failed)?;
        if let Some(k) = plan_key {
            Self::plan_piece_insert(k, built.clone());
        }
        Ok(built)
    }

    /// Original static collision of piece `i` (step K: DS1/DT1 subtile flags; BMCOL
    /// layout, origin = the piece's region subtile origin). Not cached.
    ///
    /// gate1177 (pretrans, ranked list row 4): the gate reads only the piece layout (with the stone picks), not
    /// the assembly. When piece `i` is not built yet, the gate makes its own annotated record
    /// ([`Self::annotated_record`], the same calls and inputs as the piece build) instead of waiting for the assembly,
    /// so a gate started on another thread runs beside the assembly. A built piece is used as before.
    /// `D2R_GATE_EARLY1177=0`: the gate always builds or waits for the whole piece, as before.
    pub fn piece_gate(&self, i: i64) -> Result<super::collision::PieceGate> {
        if matches!(&self.inputs.pieces, PieceProvider::Hybrid(_)) {
            let mut gate = self.with_source(|src| {
                let record = self.annotated_record(i, src, false).map_err(ProducerError::Failed)?;
                self.gate_of(&record.layout, 0, src)
            })?;
            gate.origin = super::hybrid::Cell::from_engine_index(i).tile_origin().map_err(fail)?.map(|t| t * 5);
            return Ok(gate);
        }
        self.with_source(|src| {
            if i == 0 {
                if let Some(hit) = &self.cache.prewarmed_piece0 {
                    return self.gate_of(&hit.record.layout, i, &mut *src);
                }
            }
            if let Some(ref k) = self.plan_piece_key(i) {
                if let Some(hit) = self.plan_piece_hit(k) {
                    return self.gate_of(&hit.record.layout, i, &mut *src);
                }
            }
            if gate_early(std::env::var(GATE_EARLY_ENV).ok().as_deref()) && self.cache.pieces.get_built((None, i)).is_none() {
                let record = self.annotated_record(i, &mut *src, false).map_err(ProducerError::Failed)?;
                return self.gate_of(&record.layout, i, &mut *src);
            }
            let p = self.piece_with(i, &mut *src)?;
            self.gate_of(&p.record.layout, i, &mut *src)
        })
    }
    /// The classic Wall2 wall tiles and logical regions of piece `i` (the layout [`Self::piece_gate`]
    /// reads; plan-local tiles). Not cached.
    pub fn wall2_regions(&self, i: i64) -> Result<super::wall2_regions::Wall2Regions> {
        if matches!(&self.inputs.pieces, PieceProvider::Hybrid(_)) {
            return Err(fail("wall2 regions: hybrid pieces are not supported"));
        }
        self.with_source(|src| {
            let layout = if i == 0 && self.cache.prewarmed_piece0.is_some() {
                self.cache.prewarmed_piece0.as_ref().unwrap().record.layout.clone()
            } else {
                match self.plan_piece_key(i).and_then(|k| self.plan_piece_hit(&k)) {
                    Some(hit) => hit.record.layout.clone(),
                    None if self.cache.pieces.get_built((None, i)).is_none() => {
                        self.annotated_record(i, &mut *src, false).map_err(ProducerError::Failed)?.layout
                    }
                    None => self.piece_with(i, &mut *src)?.record.layout.clone(),
                }
            };
            let tables = super::collision::CollisionTables::load(&mut *src).map_err(|e| fail(e.0))?;
            let mut cr = super::collision::CollisionReader::new(&mut *src);
            let mut r = super::wall2_regions::Wall2Regions::build(&layout, i, &tables, &mut cr).map_err(|e| fail(e.0))?;
            r.wall_alpha = src.read(super::wall2_regions::SETTINGS).ok().and_then(|b| super::wall2_regions::wall_alpha_in(b.bytes()));
            Ok(r)
        })
    }
    fn gate_of(&self, layout: &serde_json::Value, i: i64, src: &mut dyn AssetSource) -> Result<super::collision::PieceGate> {
        use super::collision::{CollisionReader, CollisionTables, piece_collision};
        let tables = CollisionTables::load(&mut *src).map_err(|e| fail(e.0))?;
        let floors = {
            let mut fr = FloorReader::new(&mut *src);
            piece_floors(layout, i, ORIGIN_TILE, &self.inputs.floors, &mut fr).map_err(|e| fail(e.to_string()))?
        };
        let mut cr = CollisionReader::new(&mut *src);
        let mut c = piece_collision(layout, i, &floors, &tables, &mut cr).map_err(|e| fail(e.0))?;
        // A variant-dependent tile without a pick is known on the sub-tiles all its
        // candidates agree on (D2R_AGREED_CELLS=0: the from_window_sources gate).
        if super::collision::agreed_cells_on() {
            let n = super::collision::open_agreed_cells(&mut c, i, layout).map_err(|e| fail(e.0))?;
            eprintln!("variant agreed cells piece {i}: {n} sub-tiles of unpicked variant-dependent tiles opened ({}=0 off)", super::collision::AGREED_CELLS_ENV);
        }
        c.gate.ok_or_else(|| fail(format!("piece {i}: no collision gate")))
    }

    /// Scene + stamps of pieces `centre-1..=centre+1` (cached, single flight).
    pub fn neighbourhood(&self, centre: i64) -> Result<Arc<Neighbourhood>> {
        if centre == 0 && self.piece_frame().is_none() {
            if let Some(hit) = &self.cache.prewarmed_hood0 {
                return Ok(hit.clone());
            }
        }
        self.with_source(|src| self.neighbourhood_with(centre, None, src))
    }
    fn build_neighbourhood(
        &self,
        centre: i64,
        pieces: &[Arc<PieceData>],
        src: &mut dyn AssetSource,
    ) -> std::result::Result<Neighbourhood, String> {
        let t = Instant::now();
        let docs = pieces
            .iter()
            .map(|p| p.record.assembly.as_deref().ok_or_else(|| format!("piece {} not assembled", p.record.index)))
            .collect::<std::result::Result<Vec<&AssembledPiece>, String>>()?;
        let scene = if hood_lazy_terrain() {
            WindowScene::from_pieces_lazy(self.inputs.window.catalog.clone(), &docs)
        } else {
            WindowScene::from_pieces(self.inputs.window.catalog.clone(), &docs)
        }
        .map_err(|e| e.to_string());
        let stamps = if centre == 0 && matches!(&self.inputs.pieces, PieceProvider::Plan(p) if p.plan.act == 0 || opening::opening_all_acts()) {
            pieces[0].joined_stamps(self.inputs.anchor)?
        } else if centre == 0 && matches!(&self.inputs.pieces, PieceProvider::Plan(_)) {
            if let Some(Ok(cached)) = pieces[0].plan_stamps.get() {
                cached.clone()
            } else {
                Arc::new(StampSet::from_pieces(&docs, ORIGIN_TILE, self.inputs.anchor, 0).map_err(|e| e.to_string())?)
            }
        } else {
            Arc::new(StampSet::from_pieces(&docs, ORIGIN_TILE, self.inputs.anchor, 0).map_err(|e| e.to_string())?)
        };
        let mut window_inputs = self.inputs.window.clone();
        if matches!(&self.inputs.pieces, PieceProvider::Plan(_)) && !super::window_packets::window_grass_on() {
            let biomes: std::collections::BTreeSet<&str> = pieces[0].biomes.values().map(AsRef::as_ref).collect();
            if biomes.contains("act4_lava") && biomes.iter().all(|b| matches!(*b, "act4_lava" | "act4_diab")) {
                let lava = src.read("data/hd/env/biome/act4_lava.json").map_err(|e| e.to_string())?;
                let bridge = biomes.contains("act4_diab").then(|| src.read("data/hd/env/biome/act4_diab.json")).transpose().map_err(|e| e.to_string())?;
                if let Some(grass) = window_inputs.grass.with_lava_biomes(lava.bytes(), bridge.as_ref().map(|b| b.bytes())).map_err(|e| e.to_string())? {
                    Arc::make_mut(&mut window_inputs).grass = Arc::new(grass);
                }
            } else if matches!(&self.inputs.pieces, PieceProvider::Plan(p) if p.plan.act != 0) && plan_grass_on()
                && biomes.iter().any(|b| *b != "act1_outdoors") {
                let bytes = biomes.iter().map(|b| src.read(&format!("data/hd/env/biome/{b}.json")).map(|r| r.bytes().to_vec()))
                    .collect::<std::result::Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
                let mut chosen = None;
                'primary: for (i, primary) in bytes.iter().enumerate() {
                    let mut grass = None;
                    for (j, other) in bytes.iter().enumerate() {
                        let o = (i != j).then_some(other.as_slice());
                        match window_inputs.grass.with_lava_biomes(primary, o).map_err(|e| e.to_string())? {
                            Some(g) => if grass.is_none() { grass = Some(g) },
                            None => continue 'primary,
                        }
                    }
                    chosen = grass.map(|g| (i, g));
                    break;
                }
                let names: Vec<&str> = biomes.iter().copied().collect();
                match chosen {
                    Some((i, grass)) => {
                        eprintln!("906 GRASS plan biomes {names:?}: frame grass table from {}", names[i]);
                        Arc::make_mut(&mut window_inputs).grass = Arc::new(grass);
                    }
                    None => {
                        let mut tiles: std::collections::BTreeMap<&str, usize> = Default::default();
                        for b in pieces[0].biomes.values() {
                            *tiles.entry(b.as_ref()).or_default() += 1;
                        }
                        let i = (0..names.len()).max_by_key(|&i| (tiles.get(names[i]).copied().unwrap_or(0), std::cmp::Reverse(i))).unwrap_or(0);
                        if let Some(grass) = window_inputs.grass.with_lava_biomes(&bytes[i], None).map_err(|e| e.to_string())? {
                            eprintln!("906 GRASS plan biomes {names:?} ({tiles:?} tiles): grass rows differ, frame grass table from {} (HYPOTHESIS: most tiles)", names[i]);
                            Arc::make_mut(&mut window_inputs).grass = Arc::new(grass);
                        }
                    }
                }
            }
        }
        if matches!(&self.inputs.pieces, PieceProvider::Plan(p) if (p.plan.act,p.plan.level)==(3,107))
            && std::env::var("D2R_RIVER_IBL").as_deref() != Ok("legacy") && !window_ibl_on() {
            let biomes = docs.iter().flat_map(|d| d.biomes.iter())
                .filter(|b| b["source"].as_str().is_some_and(|s| s.contains("/preset/")))
                .filter_map(|b| b["biomeFilename"].as_str());
            let base = window_inputs.base.river_ibl(biomes, &mut |p| src.read(p)
                .map(|b| b.bytes().to_vec()).map_err(|e| super::window_packets::WindowError(e.to_string())))
                .map_err(|e| e.to_string())?;
            Arc::make_mut(&mut window_inputs).base = Arc::new(base);
        }
        Ok(Neighbourhood {
            window_inputs,
            centre,
            pieces: pieces
                .iter()
                .map(|p| (p.record.index, p.record.layout_seed, p.record.attempt, p.record.layout_sha256.clone()))
                .collect(),
            scene,
            stamps,
            build_time: t.elapsed(),
        })
    }
    fn neighbourhood_with(&self, centre: i64, window_mask: Option<u16>, src: &mut dyn AssetSource) -> Result<Arc<Neighbourhood>> {
        let cell = super::hybrid::Cell::from_engine_index(centre);
        let mask = match (&self.inputs.pieces, window_mask) {
            (PieceProvider::Hybrid(_), Some(mask)) => mask,
            (PieceProvider::Hybrid(p), None) => p.neighbour_mask(cell).map_err(fail)?,
            _ => 0,
        };
        if centre == 0 && mask == 0 && self.piece_frame().is_none() {
            if let Some(hit) = &self.cache.prewarmed_hood0 {
                return Ok(hit.clone());
            }
        }
        self.cache.hoods
            .get_or_build((self.piece_frame(), centre, mask), || {
                let indices = match &self.inputs.pieces {
                    PieceProvider::Plan(_) => vec![centre],
                    PieceProvider::Corridor => (centre - 1..=centre + 1).collect(),
                    PieceProvider::Hybrid(_) => (0..9).filter(|slot| mask & (1 << slot) != 0)
                        .map(|slot| super::hybrid::neighbour_at(cell, slot).engine_index()).collect::<std::result::Result<Vec<_>, _>>()?,
                };
                let pieces = indices.into_iter()
                    .map(|i| self.piece_with(i, &mut *src).map_err(|e| e.to_string()))
                    .collect::<std::result::Result<Vec<_>, String>>()?;
                self.build_neighbourhood(centre, &pieces, src)
            })
            .map_err(ProducerError::Failed)
    }

    /// Stages 1-4: pieces, floors, stamps and the BMTC1101 compute input packet.
    /// `Ok(None)` for windows outside the authored strip.
    pub fn stage(&self, key: WindowKey) -> Result<Option<StagedWindow>> {
        self.with_source(|src| self.stage_with(key, src))
    }
    fn stage_with(&self, key: WindowKey, src: &mut dyn AssetSource) -> Result<Option<StagedWindow>> {
        let (piece, window_mask) = match &self.inputs.pieces {
            PieceProvider::Hybrid(runtime) => {
                let Some(mask) = runtime.window_source_mask(key).map_err(fail)? else { return Ok(None) };
                let cell = super::hybrid::Cell::for_window(key);
                (cell.engine_index().map_err(fail)?, Some(mask))
            }
            _ => {
                let Some(piece) = self.inputs.window_piece(key) else { return Ok(None) };
                (piece, None)
            }
        };
        let mut timing = WindowTiming::default();
        let t = Instant::now();
        let hood = self.neighbourhood_with(piece, window_mask, src)?;
        timing.neighbourhood = t.elapsed();

        let t = Instant::now();
        let ring = terrain_cache::RING_TILES;
        let mut floors = FloorLookup::new();
        let mut biomes: std::collections::HashMap<[i64; 2], Arc<str>> = std::collections::HashMap::new();
        let mut floor_unresolved = 0;
        let floor_pieces = match &self.inputs.pieces {
            PieceProvider::Plan(_) => vec![0],
            PieceProvider::Corridor => (key.x.div_euclid(PIECE_TILES)..=(key.x + ring - 1).div_euclid(PIECE_TILES)).collect(),
            PieceProvider::Hybrid(_) => hood.pieces.iter().map(|p| p.0).collect(),
        };
        for i in floor_pieces {
            let p = self.piece_with(i, src)?;
            floor_unresolved += p.floor_unresolved;
            for tz in key.z..key.z + ring {
                for tx in key.x..key.x + ring {
                    if let Some(r) = p.floors.get(&[tx, tz]) {
                        floors.insert([tx, tz], *r);
                    }
                    if let Some(b) = p.biomes.get(&[tx, tz]) {
                        biomes.insert([tx, tz], b.clone());
                    }
                }
            }
        }
        timing.floors = t.elapsed();

        let t = Instant::now();
        // Each tile's own biome (floor records), not the Act I fixture.
        let block = hood.stamps.window_records_biomes([key.x, key.z], &biomes);
        let used = stamps::used_ranks(&block)
            .into_iter()
            .map(|r| {
                hood.stamps
                    .stamps
                    .get(r as usize)
                    .map(|s| (r, s.mask.clone()))
                    .ok_or_else(|| fail(format!("window {key}: stamp rank {r} outside the neighbourhood set")))
            })
            .collect::<Result<Vec<_>>>()?;
        // A window with no used stamp is built with stamp count 0 (terrain_cache's
        // placeholder mask array), the game's own case (terrain_packet STATIC); before, it was refused
        // as "no terrain stamps". Plans of Acts II-V only: Act I plans and the corridor keep the
        // refusal (their output stays byte-identical). D2R_ZERO_STAMP=0 refuses everywhere.
        let plan_act = match &self.inputs.pieces {
            PieceProvider::Plan(p) => Some(p.plan.act),
            PieceProvider::Corridor | PieceProvider::Hybrid(_) => None,
        };
        // Act I plans take the same zero-stamp build (terrain_packet STATIC: the game
        // composites every cell with a biome at stamp count 0); a window none of whose own 16x16
        // tiles is a room tile lies outside every level and is Outside (no floor, nothing to draw).
        // D2R_ZERO_STAMP_ACT1=0 keeps the Act I refusal.
        let zero_ok = zero_stamp_gate(plan_act);
        if used.is_empty() && !zero_ok {
            return Err(ProducerError::Unresolved(format!(
                "window {key}: no terrain stamps, the original compute input has no mask array (terrain_cache refuses it)"
            )));
        }
        if used.is_empty() && plan_act == Some(0) && !window_has_room_tile(key, &biomes) {
            println!("906 clientmap window {key}: no terrain stamp and no room tile (outside every level; nothing to draw, counted covered)");
            return Ok(None);
        }
        let stamps = WindowStamps { offset: [key.x, key.z], grid: block.clone().into(), used };
        timing.stamps = t.elapsed();

        // terrain_packet: the base packet of the window's own biome when every room tile of the ring
        // names one stem (room-less tiles name none); act1_outdoors and mixed windows keep the
        // start packet. Mixed windows: one CB4 + t10..t13 set per biome is UNRESOLVED.
        let stems: std::collections::BTreeSet<&str> = biomes.values().map(|b| &**b).collect();
        let base_of = |stem: &str| -> Result<Arc<terrain_cache::BasePacket>> {
            if stem == crate::terrain_packet::ACT1_OUTDOORS {
                return self.inputs.terrain_base.get();
            }
            self.inputs.terrain_bases.get(stem)
                .map_err(|e| ProducerError::Unresolved(format!("window {key}: terrain base packet of biome {stem}: {e}")))
        };
        // mixed: ring tile index -> its biome stem (room-less tiles name none and go with the primary biome).
        let tile_stem = |k: usize| biomes.get(&[key.x + (k % 18) as i64, key.z + (k / 18) as i64]).map(|b| &**b);
        let mut others: Vec<(Arc<str>, Arc<terrain_cache::BasePacket>, Vec<usize>)> = Vec::new();
        let mut primary_stem: Option<&str> = (stems.len() == 1).then(|| *stems.iter().next().unwrap());
        let base = match stems.iter().next() {
            Some(&stem) if stems.len() == 1 && stem != crate::terrain_packet::ACT1_OUTDOORS => base_of(stem)?,
            _ if stems.len() > 1 && mixed_biomes_on() => {
                // The primary biome owns the most ring tiles (ties: the first stem in name order); its composite is the
                // window's ring, the others' tiles are copied in.
                let count = |stem: &str| (0..terrain_cache::TILE_COUNT).filter(|&k| tile_stem(k) == Some(stem)).count();
                let primary = *stems.iter().rev().max_by_key(|s| count(s)).expect("two stems");
                for &stem in stems.iter().filter(|&&s| s != primary) {
                    let tiles: Vec<usize> = (0..terrain_cache::TILE_COUNT).filter(|&k| tile_stem(k) == Some(stem)).collect();
                    others.push((Arc::from(stem), base_of(stem)?, tiles));
                }
                println!("906 WINDOW mixed window {key}: biomes {stems:?}; primary {primary} ({} tiles), per-biome composite of {:?}",
                    count(primary), others.iter().map(|(s, _, t)| (s.to_string(), t.len())).collect::<Vec<_>>());
                primary_stem = Some(primary);
                base_of(primary)?
            }
            _ => {
                if stems.len() > 1 {
                    eprintln!("906 WINDOW mixed biomes WITHHELD (UNRESOLVED) window {key}: {stems:?}; act1_outdoors base packet kept");
                }
                self.inputs.terrain_base.get()?
            }
        };

        let inputs = match primary_stem {
            Some(primary) => self.window_inputs(key, &hood, primary, &stems, src)?,
            None => None,
        };
        let t = Instant::now();
        let packet = build_ring_packet(&base, ORIGIN_TILE, &stamps, &floors, &*self.inputs.masks)
            .map_err(fail)?;
        let mixed = others.into_iter().map(|(stem, base, tiles)| {
            build_ring_packet(&base, ORIGIN_TILE, &stamps, &floors, &*self.inputs.masks)
                .map(|packet| MixedPart { stem, packet, tiles }).map_err(fail)
        }).collect::<Result<Vec<_>>>()?;
        super::floor_dump::dump([key.x, key.z], &packet, floor_unresolved); // grassref hook: CB7 floor words probe, off unless D2R_FLOOR_DUMP
        timing.packet = t.elapsed();
        Ok(Some(StagedWindow { key, piece, neighbourhood: hood, packet, mixed, inputs, stamp_block: block, floor_unresolved, timing }))
    }

    /// All stages for window `key`. Deterministic per key.
    pub fn produce(&self, key: WindowKey) -> Result<WindowOutcome> {
        self.produce_with(key)
    }

    /// Viewer production retains source levels through content-store admission.
    pub fn produce_for_stream(&self, key: WindowKey) -> Result<WindowOutcome<StreamPacket>> {
        self.produce_with(key)
    }

    fn produce_with<P: BuildPacket + Send>(&self, key: WindowKey) -> Result<WindowOutcome<P>> {
        let started = Instant::now();
        let Some(staged) = self.stage(key)? else { return Ok(WindowOutcome::Outside(key)) };
        let StagedWindow { piece, neighbourhood: hood, packet, mixed, inputs, floor_unresolved, mut timing, .. } = staged;
        let window_inputs = inputs.unwrap_or_else(|| hood.window_inputs.clone());
        if d2r_assets::stop::requested() {
            return Err(fail(d2r_assets::stop::STOPPED)); // start: the viewer is leaving (stop file)
        }

        // The models and textures of the window's bank and foliage packets load on a thread
        // beside the terrain packet serialisation and the terrain compute (they depend on the scene alone).
        let sources = super::window_packets::packet::window_sources_beside().then(|| {
            let hood = hood.clone();
            std::thread::Builder::new().name("window sources".into()).spawn(move || {
                let mut split = (0f64, 0f64);
                if let (Ok(scene), Ok(x), Ok(z)) = (hood.scene.as_ref(), i32::try_from(key.x), i32::try_from(key.z)) {
                    if super::window_packets::packet::warm_pool_on() {
                        // Warm models/textures and lazy terrain surfaces through the
                        // single bounded global WarmPool (no 40-thread per-window spawn storms).
                        let tw = Instant::now();
                        super::window_packets::packet::warm_window(scene, [x, z]);
                        split.0 = tw.elapsed().as_secs_f64() * 1e3;
                        let tt = Instant::now();
                        if let Some(phases) = scene.prewarm_terrain_phases([x, z]) {
                            for phase in phases {
                                if phase.is_empty() {
                                    continue;
                                }
                                let phase_arc = std::sync::Arc::new(phase);
                                let hood_t = hood.clone();
                                let n = phase_arc.len();
                                super::window_packets::packet::warm_pool_for_each(n, move |i| {
                                    if let Ok(sc) = hood_t.scene.as_ref() {
                                        sc.warm_terrain_surface(phase_arc[i]);
                                    }
                                });
                            }
                        }
                        split.1 = tt.elapsed().as_secs_f64() * 1e3;
                    } else if super::window_packets::model_singleflight_on() {
                        std::thread::scope(|s| {
                            let terrain = s.spawn(|| scene.prewarm_terrain([x, z]));
                            super::window_packets::packet::warm_window(scene, [x, z]);
                            let _ = terrain.join();
                        });
                    } else {
                        super::window_packets::packet::warm_window(scene, [x, z]);
                        scene.prewarm_terrain([x, z]);
                    }
                }
                split
            }).ok()
        }).flatten();

        // int-z23 merge: the loadperf Report 88 RingPacket path serves single-biome windows; mixed
        // multi-biome windows composite each biome's packet and copy the other biomes' tiles in.
        // Avoid hashing large inputs on load. Every packet is named by
        // `RingPacket::identity_name` (base identity, mask chain identities and trim, offset, tile records)
        // and a mixed ring by `terrain_cache::mixed_name`; the producer neither serializes nor hashes a packet
        // (`compute_ring` / `compute_mixed_ring` serialize only for a backend that needs the bytes).
        let t = Instant::now();
        let packet_name = packet.identity_name();
        // mixed: the physical ring slot each tile record names (record bytes 8..16, `build_ring_packet`).
        let parts: Vec<(String, Vec<[u32; 2]>)> = mixed
            .iter()
            .map(|m| {
                let slots = m.tiles.iter().map(|&k| {
                    let r = m.packet.tile_record(k);
                    [u32::from_le_bytes(r[8..12].try_into().unwrap()), u32::from_le_bytes(r[12..16].try_into().unwrap())]
                }).collect::<Vec<[u32; 2]>>();
                (m.packet.identity_name(), slots)
            })
            .collect();
        let packet_bytes = packet.byte_len() + mixed.iter().map(|m| m.packet.byte_len()).sum::<u64>();
        // mixed: the window's name covers every packet and the tile split.
        let packet_sha256 = if mixed.is_empty() {
            packet_name
        } else {
            super::terrain_cache::mixed_name(&packet_name, mixed.iter().zip(&parts).map(|(m, (name, _))| (name.as_str(), m.tiles.as_slice())))
        };
        timing.serialize = t.elapsed();

        let t = Instant::now();
        let computed = if mixed.is_empty() {
            self.inputs.compute.compute_ring(&packet, &packet_sha256)
        } else {
            let parts: Vec<MixedRing<'_>> = mixed
                .iter()
                .zip(&parts)
                .map(|(m, (name, slots))| MixedRing { packet: &m.packet, name, slots })
                .collect();
            self.inputs.compute.compute_mixed_ring(&packet, &packet_sha256, &parts)
        };
        drop(parts);
        drop(mixed);
        drop(packet);
        let ring = match computed {
            Ok(r) => r,
            Err(ProducerError::Unresolved(reason)) => {
                timing.compute = t.elapsed();
                timing.total = started.elapsed();
                return Ok(WindowOutcome::ComputeUnavailable(ComputeUnavailable {
                    key,
                    piece,
                    packet_sha256,
                    packet_bytes,
                    timing,
                    reason,
                    scene_error: match &hood.scene {
                        Err(e) => Some(e.clone()),
                        Ok(scene) => i32::try_from(key.x)
                            .ok()
                            .zip(i32::try_from(key.z).ok())
                            .and_then(|(x, z)| scene.check_window_sources([x, z]).err().map(|e| e.to_string())),
                    },
                }));
            }
            Err(e) => return Err(e),
        };
        timing.compute = t.elapsed();
        if d2r_assets::stop::requested() {
            return Err(fail(d2r_assets::stop::STOPPED)); // start
        }

        let k32 = [
            i32::try_from(key.x).map_err(|_| fail("window x exceeds i32"))?,
            i32::try_from(key.z).map_err(|_| fail("window z exceeds i32"))?,
        ];
        let scene = hood.scene.as_ref().map_err(|e| {
            ProducerError::Unresolved(format!(
                "window {key}: window data scene: {e} (source models: region-5 catalog folders, then the model import stage)"
            ))
        })?;
        enum RuntimeInput {
            Terrain(WindowTerrain),
            Contiguous(Vec<u8>),
        }
        let segmented = std::env::var_os("D2R_GRASS_SEGMENTS").is_none_or(|v| v != "0");
        let gap_t = Instant::now();
        let mut sources_split = (0f64, 0f64);
        if let Some(job) = sources {
            // a failed load is not cached: the packet build below reports it
            sources_split = job.join().unwrap_or((0., 0.));
        }
        let sources_wait = gap_t.elapsed();
        let prep_t = Instant::now();
        let data = prepare_window_with_runtime::<_, P>(&window_inputs, scene, k32, &ring, |grass, terrain, _| {
            Ok(if segmented { RuntimeInput::Terrain(terrain) } else { RuntimeInput::Contiguous(grass.runtime(&terrain, "")) })
        }).map_err(fail)?;
        let prepare_wall = prep_t.elapsed();
        // A window of an Acts II-V plan with no terrain vertex (no floor tile; the
        // River of Flame's void around the river) is void: the packet grammar refuses a zero
        // vertex count, and the original draws nothing there. It is reported Outside (the viewer
        // counts it covered) instead of failing admission. A window with model draws but no
        // terrain vertex is reported too (WITHHELD, UNRESOLVED). Act I plans and the corridor are
        // unchanged (their windows always have floor; the gate is the zero-stamp gate).
        if let Some(draws) = empty_terrain(data.bank.header()) {
            let plan_act = match &self.inputs.pieces {
                PieceProvider::Plan(p) => Some(p.plan.act),
                PieceProvider::Corridor | PieceProvider::Hybrid(_) => None,
            };
            if zero_stamp_gate(plan_act) { // Act I under the same gate
                if draws == 0 {
                    println!("906 rof void window {key}: no terrain vertex, no model draw (nothing to draw; counted covered)");
                    return Ok(WindowOutcome::Outside(key));
                }
                // Missing surroundings at Arreat Summit and void in River of Flame: the window's models
                // (vistas, cliffs below the walkable floor) draw with the empty terrain mesh of the realm path
                // (convert / renderer_prep / map_terrain accept a mesh with no vertex and no index).
                // `D2R_VOID_MODELS=0`: withheld as before.
                if std::env::var("D2R_VOID_MODELS").is_ok_and(|v| v.trim() == "0") {
                    println!("906 rof void window {key}: no terrain vertex, {draws} model draws WITHHELD (D2R_VOID_MODELS=0)");
                    return Ok(WindowOutcome::Outside(key));
                }
                eprintln!("906 VOID window {key}: no terrain vertex, {draws} model draws with the empty terrain mesh");
            }
        }
        // b3ring S1b: admission declares the resident ring slots of both packets.
        if let Some(ids) = ring.resident {
            data.bank.note_resident(ids);
            data.foliage.note_resident(ids);
        }
        drop(ring);
        timing.bank = data.timing.bank;
        timing.foliage = data.timing.foliage;
        timing.grass = data.timing.grass + data.timing.terrain;

        let t = Instant::now();
        // Avoid hashing large inputs on load. The ring-resident grass
        // input (~20 MiB) is named by its identity address (`grass::input_identity`: the 57,864 B
        // constants head and the terrain mesh, XXH3-64, under a domain-separated SHA-256 of small fields)
        // instead of its SHA-256, and the runtime grass spans by their identities
        // (`segmented_runtime_named`). The uploaded form (`D2R_GRASS_RING_RESIDENT=0`, ring texels in
        // the bytes) and the contiguous runtime form (`D2R_GRASS_SEGMENTS=0`) hash as before.
        let named = match &data.runtime_grass {
            RuntimeInput::Terrain(terrain) => {
                let mesh = super::window_packets::grass::MeshDigest::of(terrain);
                super::window_packets::grass::input_identity(&data.grass_input, k32, &mesh).map(|id| (id, mesh))
            }
            RuntimeInput::Contiguous(_) => None,
        };
        let input_address: [u8; 32] = match &named {
            Some((id, _)) => {
                // Admission takes this address for the same allocation (never evicted while it lives).
                super::stream_source::GeneratedWorld::note_grass_input_identity(&data.grass_input, *id);
                *id
            }
            None => {
                let input_sha: [u8; 32] = Sha256::digest(&data.grass_input[..]).into();
                // bank_template: admission uses this digest of the same allocation (no second hash).
                super::stream_source::note_hashed(&data.grass_input, input_sha);
                input_sha
            }
        };
        let label = content_label(&input_address);
        let runtime = match data.runtime_grass {
            RuntimeInput::Terrain(terrain) => match &named {
                Some((_, mesh)) => window_inputs.grass.segmented_runtime_named(&terrain, &label, mesh).map_err(fail)?,
                None => window_inputs.grass.segmented_runtime(&terrain, &label).map_err(fail)?,
            },
            RuntimeInput::Contiguous(bytes) => relabel_runtime_grass(&bytes, &label)?.into(),
        };
        timing.label = t.elapsed();
        let prov_t = Instant::now();

        let provenance = json!({
            "producer": "d2r-map generation::window_producer (908)",
            "worldSeed": self.inputs.world.world_seed,
            "window": key.to_string(),
            "piece": piece,
            "neighbourhood": hood.pieces.iter().map(|(i, seed, attempt, sha)| json!({
                "index": i, "layoutSeed": seed, "attempt": attempt, "layoutSHA256": sha})).collect::<Vec<_>>(),
            "stamps": {"set": hood.stamps.stamps.len(), "handleRankBase": 0, "numbering": "AUTHORED neighbourhood-local"},
            "floorsUnresolved": floor_unresolved,
            "terrainPacketSHA256": packet_sha256,
            "terrainCompute": self.inputs.compute.label(),
            "grassInput": label,
            // Per bank draw in packet order: the placement facts the pinned path reads from the
            // from_window_sources preparation receipts (draw-X-Z/preparation.json) and region assembly
            // (shadow casters of map_shadows).
            // "mesh" = the part's original Meshes position (caster gate, repeated mesh names).
            "bankDraws": data.bank_stats.receipts.iter().map(|d| json!({"source": d.source, "entity": d.entity, "part": d.part, "mesh": d.mesh, "material": d.material,
                "shadowMask": d.shadow_mask, "lightMask": d.light_mask, "world": d.world, "technique": d.technique, "alphaThreshold": d.alpha_threshold})).collect::<Vec<_>>(),
        });
        // "fadeTarget" / "ghostShadows" on the bank draws of a fading
        // entity (FadeTargetComponent), from this window's scene. Runtime provenance only.
        let mut provenance = provenance;
        if let Some(draws) = provenance["bankDraws"].as_array_mut() {
            for (row, d) in draws.iter_mut().zip(&data.bank_stats.receipts) {
                if let Some((target, ghost, wall_transparency)) = scene.fade_target(&d.entity, &d.world) {
                    if !target.is_empty() {
                        row["fadeTarget"] = json!(target);
                    }
                    row["ghostShadows"] = json!(ghost);
                    if wall_transparency {
                        row["wallTransparency"] = json!(true);
                        // The linked wall tile (preset origin + `wallTileLocalCoord`).
                        if let Some(t) = scene.wall_link(&d.entity, &d.world) {
                            row["wallTile"] = json!(t);
                        }
                    }
                }
                if scene.floor_model(&d.entity, &d.world) {
                    row["floorModel"] = json!(true);
                }
                if let Some((pop_group, event_name, vis_on_ev)) = scene.data_event(&d.entity, &d.world) {
                    row["dataEventPopGroup"] = json!(pop_group);
                    if let Some(name) = event_name {
                        row["dataEventName"] = json!(name);
                    }
                    row["visibleOnEvent"] = json!(vis_on_ev);
                }
            }
        }
        // parts 2b: present only when the bank packet carries appended AlphaThreshold draws
        // (D2R_AT_IN_BANK=1): draws [alphaThresholdFirst..] are AT draws, the rest Standard.
        let mut provenance = provenance;
        if let Some(n) = data.bank_stats.alpha_threshold_first {
            provenance["alphaThresholdFirst"] = json!(n);
        }
        // parts 2f: present only when the bank packet carries appended GrungeMaterial draws
        // (default on, D2R_GRUNGE=0 off): bank draws [grungeFirst..] are grunge draws, drawn only
        // by the weighted grunge consumer; the AT range ends there.
        if let Some(n) = data.bank_stats.grunge_first {
            provenance["grungeFirst"] = json!(n);
        }
        // parts 2c: present only when the foliage packet carries stride-20 draws
        // (D2R_FOLIAGE20=1): foliage draws [foliage20First..] carry vertex-count bit 31.
        if let Some(n) = data.foliage_stats.foliage20_first {
            provenance["foliage20First"] = json!(n);
        }
        // Per FOLIAGE packet draw in packet
        // order, the same placement facts as `bankDraws` (shadowMask gate, mesh cull, mirror selector).
        // Runtime provenance only: not part of the packet bytes or packet_sha256.
        provenance["foliageDraws"] = json!(data.foliage_stats.receipts.iter().map(|d| json!({"source": d.source, "entity": d.entity, "part": d.part, "mesh": d.mesh, "material": d.material,
            "shadowMask": d.shadow_mask, "world": d.world, "technique": d.technique})).collect::<Vec<_>>());
        let window = GeneratedWindow {
            key,
            bank: data.bank,
            foliage: data.foliage,
            grass_runtime: runtime,
            grass_input: data.grass_input,
            source_wind: data.source_wind.into(),
            grass_input_label: None,
            provenance,
        };
        timing.total = started.elapsed();
        if window_gap_trace() {
            // Timing only (`D2R_WINDOW_GAP_TRACE=1`): the stages the receipt does not name.
            let ms = |d: Duration| d.as_secs_f64() * 1e3;
            println!(
                "906 window gap {key}: sources join waited {:.1} ms, prepare wall {:.1} ms, provenance {:.1} ms, total {:.1} ms;                  warm models+textures {:.1} ms, terrain surfaces {:.1} ms; {}",
                ms(sources_wait),
                ms(prepare_wall),
                ms(prov_t.elapsed()),
                ms(timing.total),
                sources_split.0,
                sources_split.1,
                warm_trace::line()
            );
        }
        Ok(WindowOutcome::Ready(ProducedWindow { key, piece, window, packet_sha256, packet_bytes, timing }))
    }
}

/// `D2R_WINDOW_GAP_TRACE=1` prints the untimed parts of a produced window (timing only).
pub(crate) fn window_gap_trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_WINDOW_GAP_TRACE").is_some_and(|v| v == "1"))
}

/// With `D2R_WINDOW_GAP_TRACE=1`, collect timing-only process-wide warm-load counters
/// (summed over all threads; cumulative since start).
pub(crate) mod warm_trace {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    pub(crate) const TEX_READ: usize = 0;
    pub(crate) const TEX_PARSE: usize = 1;
    pub(crate) const TEX_GATE: usize = 2;
    pub(crate) const TEX_BC3: usize = 3;
    pub(crate) const MODEL: usize = 4;
    pub(crate) const TEX_SHA: usize = 5;
    const NAMES: [&str; 6] = ["tex read", "tex parse", "tex gate wait", "bc3 scan", "model warm", "tex sha"];
    static NS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
    static N: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
    static BYTES: AtomicU64 = AtomicU64::new(0);
    pub(crate) fn on() -> bool {
        super::window_gap_trace()
    }
    pub(crate) fn add(i: usize, t0: std::time::Instant) {
        NS[i].fetch_add(t0.elapsed().as_nanos() as u64, Relaxed);
        N[i].fetch_add(1, Relaxed);
    }
    pub(crate) fn bytes(n: usize) {
        BYTES.fetch_add(n as u64, Relaxed);
    }
    pub(crate) fn line() -> String {
        let mut s = String::from("cumulative cpu");
        for (i, n) in NAMES.iter().enumerate() {
            s += &format!(" | {n} {:.0} ms /{}", NS[i].load(Relaxed) as f64 / 1e6, N[i].load(Relaxed));
        }
        s += &format!(" | tex read {:.0} MiB", BYTES.load(Relaxed) as f64 / 1048576.);
        s
    }
}

/// Replaces the grass-input name recorded in D2GRRUN1 runtime grass bytes
/// (`magic, u32 length, label, rest`; the rest is independent of the label).
/// bank_template: written in place into the exact-size shared bytes the window holds.
pub fn relabel_runtime_grass(runtime: &[u8], label: &str) -> Result<std::sync::Arc<[u8]>> {
    if runtime.len() < 12 || &runtime[..8] != b"D2GRRUN1" {
        return Err(fail("runtime grass magic"));
    }
    let n = u32::from_le_bytes(runtime[8..12].try_into().unwrap()) as usize;
    let rest = runtime.get(12 + n..).ok_or_else(|| fail("runtime grass label bound"))?;
    let mut out = std::sync::Arc::<[u8]>::new_uninit_slice(12 + label.len() + rest.len());
    let o = std::sync::Arc::get_mut(&mut out).expect("new allocation is unique");
    let mut at = 0;
    for part in [&b"D2GRRUN1"[..], &(label.len() as u32).to_le_bytes(), label.as_bytes(), rest] {
        // SAFETY: `at + part.len() <= o.len()` (sized from the same parts); u8 has no drop.
        unsafe { std::ptr::copy_nonoverlapping(part.as_ptr(), o[at..at + part.len()].as_mut_ptr().cast::<u8>(), part.len()) };
        at += part.len();
    }
    debug_assert_eq!(at, o.len());
    // SAFETY: the four parts fill all `o.len()` bytes.
    Ok(unsafe { out.assume_init() })
}

/// rof: `Some(model draws)` when the bank packet (BMMP2101: magic, extent, then terrain
/// vertex / index / model counts) has no terrain vertex.
fn empty_terrain(bank: &[u8]) -> Option<u32> {
    if bank.len() < 28 || &bank[..8] != b"BMMP2101" {
        return None;
    }
    let u = |i: usize| u32::from_le_bytes([bank[i], bank[i + 1], bank[i + 2], bank[i + 3]]);
    (u(16) == 0).then(|| u(24))
}

/// rof: whether a window with no used stamp is built (stamp count 0) instead of refused.
/// `plan_act`: the plan's act (0 = Act I), `None` for the corridor. Act I plans and the corridor
/// always refuse (byte-identical to before); `D2R_ZERO_STAMP=0` refuses everywhere.
fn zero_stamp_window_allowed(plan_act: Option<u8>, env: Option<&str>) -> bool {
    matches!(plan_act, Some(a) if a > 0) && env != Some("0")
}

/// rof: [`zero_stamp_window_allowed`] for a plan of `plan_act` under the process
/// environment: the same gate the producer applies, for callers that list windows (the viewer's
/// stamped-window lists).
pub fn zero_stamp_windows(plan_act: u8) -> bool {
    zero_stamp_gate(Some(plan_act)) // Act I plans too (see zero_stamp_allowed)
}

/// The zero-stamp gate with Act I plans. Acts II-V as [`zero_stamp_window_allowed`];
/// an Act I plan (`Some(0)`) builds a window with no used stamp too unless
/// `D2R_ZERO_STAMP_ACT1=0` (or `D2R_ZERO_STAMP=0`, which refuses everywhere). The corridor
/// (`None`) keeps the refusal.
fn zero_stamp_allowed(plan_act: Option<u8>, zero_stamp_env: Option<&str>, act1_zero_stamp_env: Option<&str>) -> bool {
    zero_stamp_window_allowed(plan_act, zero_stamp_env) || (plan_act == Some(0) && zero_stamp_env != Some("0") && act1_zero_stamp_env != Some("0"))
}

fn zero_stamp_gate(plan_act: Option<u8>) -> bool {
    let env = |k: &str| std::env::var(k).ok();
    zero_stamp_allowed(plan_act, env("D2R_ZERO_STAMP").as_deref(), env("D2R_ZERO_STAMP_ACT1").as_deref())
}

/// Whether any of the window's own 16x16 tiles is a room tile (has a floor biome).
/// `biomes` may hold the whole ring or the whole plan.
pub fn window_has_room_tile(key: WindowKey, biomes: &std::collections::HashMap<[i64; 2], Arc<str>>) -> bool {
    (key.z..key.z + 16).any(|z| (key.x..key.x + 16).any(|x| biomes.contains_key(&[x, z])))
}

#[cfg(test)]
mod zero_stamp_tests {
    use super::zero_stamp_window_allowed as ok;
    #[test]
    fn act_one_and_corridor_keep_the_refusal() {
        assert!(!ok(None, None), "corridor");
        assert!(!ok(Some(0), None), "Act I plan");
        assert!(!ok(Some(0), Some("1")), "Act I plan, switch on");
        assert!(ok(Some(3), None), "Act IV plan");
        assert!(ok(Some(1), Some("1")));
        assert!(!ok(Some(3), Some("0")), "off switch");
    }
    #[test]
    fn act_one_gate() {
        use super::zero_stamp_allowed as g;
        assert!(g(Some(0), None, None), "Act I plan: built at stamp count 0");
        assert!(!g(Some(0), None, Some("0")), "Act I off switch");
        assert!(!g(Some(0), Some("0"), None), "D2R_ZERO_STAMP=0 refuses everywhere");
        assert!(!g(None, None, None), "corridor keeps the refusal");
        assert!(g(Some(2), None, Some("0")), "Acts II-V unchanged by the Act I switch");
        assert!(!g(Some(2), Some("0"), None));
    }
    #[test]
    fn room_tile() {
        use std::collections::HashMap;
        use std::sync::Arc;
        let k = crate::generation::stream_source::WindowKey::new(16, 32).unwrap();
        let mut b: HashMap<[i64; 2], Arc<str>> = HashMap::new();
        b.insert([32, 32], "act1_outdoors".into()); // next window
        b.insert([15, 40], "act1_outdoors".into()); // previous window
        b.insert([20, 48], "act1_outdoors".into()); // ring row below, not the window's own
        assert!(!super::window_has_room_tile(k, &b));
        b.insert([31, 47], "act1_outdoors".into());
        assert!(super::window_has_room_tile(k, &b));
    }
    #[test]
    fn empty_terrain_header() {
        let mut b = b"BMMP2101".to_vec();
        for w in [64u32, 64, 0, 0, 0] {
            b.extend(w.to_le_bytes());
        }
        assert_eq!(super::empty_terrain(&b), Some(0));
        b[24..28].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(super::empty_terrain(&b), Some(3));
        b[16..20].copy_from_slice(&3530u32.to_le_bytes());
        assert_eq!(super::empty_terrain(&b), None);
        assert_eq!(super::empty_terrain(b"TRNP0801"), None);
    }
}

#[cfg(test)]
mod coincident_tests {
    use super::model_family;
    #[test]
    fn wall_children_share_a_family() {
        let a = model_family("data/hd/env/model/act1/outdoors/act1_outdoors_stonewalls/l_wall01.model");
        let b = model_family("data/hd/env/model/act1/outdoors/act1_outdoors_stonewalls_staged/l_wall03_ivy02.model");
        assert_eq!(a, "act1_outdoors_stonewalls/l_wall");
        assert_eq!(a, b);
        assert_ne!(a, model_family("data/hd/env/model/act1/outdoors/act1_outdoors_stonewalls/r_wall01.model"));
        assert_eq!(model_family("data/hd/env/model/act1/outdoors/act1_outdoors_stonewalls/l_top_cap02.model"), "act1_outdoors_stonewalls/l_top_cap");
    }

    #[test]
    fn terrain_base_lazy_gate() {
        assert!(super::terrain_base_lazy_for(None));
        assert!(super::terrain_base_lazy_for(Some("1")));
        assert!(!super::terrain_base_lazy_for(Some("0")));
        assert!(!super::terrain_base_lazy_for(Some(" 0 ")));
    }

    #[test]
    fn lazy_terrain_base_preserves_fallback_identity_across_release_idle() {
        use super::super::terrain_cache::{HEADER_BYTES, MAGIC, RING_DIMENSION, UNIQUE_BASE};
        let minimal_base = || -> std::sync::Arc<[u8]> {
            let mut raw = vec![0u8; HEADER_BYTES];
            raw[..8].copy_from_slice(MAGIC);
            raw[8..12].copy_from_slice(&RING_DIMENSION.to_le_bytes());
            raw[12..16].copy_from_slice(&RING_DIMENSION.to_le_bytes());
            raw.extend_from_slice(&1u32.to_le_bytes());
            for v in [10u32, 2, 2, 1, 1, 0] {
                raw.extend_from_slice(&v.to_le_bytes());
            }
            raw.extend_from_slice(&16u32.to_le_bytes());
            raw.extend_from_slice(&[7u8; 16]);
            raw.into()
        };
        let lazy = super::LazyTerrainBase::new(std::path::Path::new("."));
        let first = lazy.get_with(|| Ok((minimal_base(), std::sync::Arc::from("")))).unwrap();
        assert!(first.identity().starts_with(UNIQUE_BASE));
        let freed = lazy.release_idle();
        assert_eq!(freed, first.byte_len());
        let second = lazy.get_with(|| Ok((minimal_base(), std::sync::Arc::from("")))).unwrap();
        assert_eq!(second.identity(), first.identity(), "fallback base identity must stay identical across release_idle");
    }

    #[test]
    fn lazy_terrain_base_singleflights_concurrent_callers() {
        use super::super::terrain_cache::{HEADER_BYTES, MAGIC, RING_DIMENSION};
        use std::sync::{Arc, Barrier, atomic::{AtomicUsize, Ordering}};
        let minimal_base = || -> Arc<[u8]> {
            let mut raw = vec![0u8; HEADER_BYTES];
            raw[..8].copy_from_slice(MAGIC);
            raw[8..12].copy_from_slice(&RING_DIMENSION.to_le_bytes());
            raw[12..16].copy_from_slice(&RING_DIMENSION.to_le_bytes());
            raw.extend_from_slice(&1u32.to_le_bytes());
            for v in [10u32, 2, 2, 1, 1, 0] {
                raw.extend_from_slice(&v.to_le_bytes());
            }
            raw.extend_from_slice(&16u32.to_le_bytes());
            raw.extend_from_slice(&[9u8; 16]);
            raw.into()
        };

        let lazy = super::LazyTerrainBase::new(std::path::Path::new("."));
        let calls = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(4));
        let mut results = Vec::new();
        std::thread::scope(|s| {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    let lazy = lazy.clone();
                    let calls = calls.clone();
                    let barrier = barrier.clone();
                    s.spawn(move || {
                        barrier.wait();
                        lazy.get_with(|| {
                            calls.fetch_add(1, Ordering::SeqCst);
                            std::thread::sleep(std::time::Duration::from_millis(25));
                            Ok((minimal_base(), Arc::from("src-act1")))
                        })
                        .unwrap()
                    })
                })
                .collect();
            for h in handles {
                results.push(h.join().unwrap());
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1, "concurrent callers must singleflight load()");
        for r in &results[1..] {
            assert!(Arc::ptr_eq(&results[0], r), "all callers must receive the same Arc<BasePacket>");
        }

        let retryable = super::LazyTerrainBase::new(std::path::Path::new("."));
        assert!(retryable.get_with(|| Err(super::fail("transient failure"))).is_err());
        let recovered = retryable.get_with(|| Ok((minimal_base(), Arc::from("src-retry")))).unwrap();
        assert_eq!(recovered.identity(), "src-retry");

        let panicking = super::LazyTerrainBase::new(std::path::Path::new("."));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (panic_tx, panic_rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let p1 = panicking.clone();
            let leader = s.spawn(move || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _ = p1.get_with(|| {
                        let _ = entered_tx.send(());
                        let _ = panic_rx.recv();
                        panic!("simulated load panic");
                    });
                }))
            });
            entered_rx.recv().unwrap();
            let p2 = panicking.clone();
            let waiter = s.spawn(move || p2.get_with(|| Ok((minimal_base(), Arc::from("waiter-must-not-run")))));
            std::thread::sleep(std::time::Duration::from_millis(15));
            let _ = panic_tx.send(());
            assert!(leader.join().unwrap().is_err());
            assert!(waiter.join().unwrap().is_err(), "waiter must unblock with Err when leader panics");
        });
        let after_panic = panicking.get_with(|| Ok((minimal_base(), Arc::from("src-after-panic")))).unwrap();
        assert_eq!(after_panic.identity(), "src-after-panic");
    }
}

/// arrow probe (ignored, needs D2R_GAME_FILES): parts and material techniques of the
/// Cott5A cottage models (black quad in Cold Plains s3101 cell (7,3)).
#[cfg(test)]
mod cottage_probe {
    #[test]
    #[ignore]
    fn cott5a_model_techniques() {
        let g = d2r_assets::gamefiles::require();
        let roots = super::super::model_import::ModelRoots(vec![g.mirror().to_path_buf()]);
        for m in [
            "cottage05", "cottage05_floor", "cottage05_front", "roof05", "cottage_fireplace01", "cottage_fireplace_top01",
        ] {
            let path = format!("data/hd/env/model/act1/outdoors/act1_outdoors_cottages/{m}_lod0.model");
            match roots.import(&path) {
                Ok(x) => {
                    let parts: Vec<_> = x.parts.iter().map(|p| (p.name.clone(), p.render_layer, p.surface.name())).collect();
                    let mats: Vec<_> = x.materials.iter().map(|t| (t.mesh.clone(), t.technique.clone())).collect();
                    let raw: Vec<_> = x.raw.iter().map(|r| (r.name.clone(), r.vertices.as_ref().map(|v| v.stride))).collect();
                    let maps: Vec<_> = x.parts.iter().map(|p| p.material_maps.iter().map(|(u, _)| u.clone()).collect::<Vec<_>>()).collect();
                    println!("{m}: type {:?} parts {parts:?} techniques {mats:?} raw {raw:?} maps {maps:?}", x.model_type);
                    // Bank packet texture filters (window_packets::packet::build): tag 61/62 only,
                    // and the slot-12 ORM map must be BC3 with opaque alpha in every block.
                    for p in &x.parts {
                        for (u, v) in p.material_maps.iter() {
                            let path = v.as_str();
                            let Some(f) = d2r_assets::gamefiles::find(&[g.mirror().to_path_buf()], &path.to_lowercase()) else {
                                println!("  {} {u}: {path} MISSING", p.name);
                                continue;
                            };
                            let b = std::fs::read(&f).unwrap();
                            let tag = u16::from_le_bytes([b[4], b[5]]);
                            let at = 36 + 4 + u32::from_le_bytes(b[40..44].try_into().unwrap()) as usize;
                            let n = u32::from_le_bytes(b[36..40].try_into().unwrap()) as usize;
                            let lvl = &b[at..(at + n).min(b.len())];
                            let blocks = lvl.chunks(16).filter(|k| k.len() >= 8).count();
                            let full = lvl.chunks(16).filter(|k| k.len() >= 8 && k[0] == 255 && k[1] == 255).count();
                            println!("  {} {u}: {path} tag {tag} level0 blocks {blocks} alpha-endpoints-255 {full}", p.name);
                        }
                    }
                }
                Err(e) => println!("{m}: import error {e:?}"),
            }
        }
    }
}

#[cfg(test)]
mod extent_tests {
    use super::plan_extent_tiles;
    use crate::placement::{MapPlan, PieceSizes};
    struct Zero;
    impl PieceSizes for Zero {
        fn size_tiles(&self, _: u16) -> Option<[i32; 2]> {
            Some([0, 0])
        }
    }
    #[test]
    fn size_tiles_gives_the_partial_extent() {
        // A preset level instance of 64x18 tiles: 8x3 rooms, the last room row 2 tiles deep.
        let mut plan = MapPlan::single(1, 0, [64, 18], vec![0; 24]).unwrap();
        assert_eq!(plan.size_cells, [8, 3]);
        plan.pieces[0].size_tiles = Some([64, 18]);
        assert_eq!(plan_extent_tiles(&plan, &Zero), [64, 18]);
        // Without the instance size the record's lvlprest size bounds the plan.
        struct Rec;
        impl PieceSizes for Rec {
            fn size_tiles(&self, _: u16) -> Option<[i32; 2]> {
                Some([64, 20])
            }
        }
        plan.pieces[0].size_tiles = None;
        assert_eq!(plan_extent_tiles(&plan, &Rec), [64, 20]);
    }

    #[test]
    fn hood_lazy_terrain_gate_defaults_on_and_rolls_back() {
        assert!(super::hood_lazy_terrain_for(None));
        assert!(super::hood_lazy_terrain_for(Some("1")));
        assert!(!super::hood_lazy_terrain_for(Some("0")));
        assert!(!super::hood_lazy_terrain_for(Some(" 0 ")));
    }
}

#[cfg(test)]
mod packet_name_source_tests {
    /// The window terrain block (single-biome and mixed) names its packets by
    /// source identity; it neither serializes a packet nor hashes packet bytes, and calls the RingPacket
    /// entry points (`compute_ring` / `compute_mixed_ring`), not the byte-buffer ones.
    #[test]
    fn window_terrain_block_neither_serializes_nor_hashes_the_packets() {
        let src = include_str!("window_producer.rs").replace("\r\n", "\n");
        let start = src
            .find("// int-z23 merge: the loadperf Report 88 RingPacket path serves single-biome windows")
            .expect("terrain block start");
        let end = start + src[start..].find("if d2r_assets::stop::requested()").expect("terrain block end");
        let block = &src[start..end];
        for needle in ["identity_name()", "mixed_name(", "compute_ring(", "compute_mixed_ring("] {
            assert!(block.contains(needle), "terrain block lacks {needle}");
        }
        for banned in [
            "write_to(",
            "sha256_hex(",
            "sha256_hex_fast(",
            "Sha256",
            "Digest",
            "compute_named(",
            "compute_mixed(&",
            "MixedInput {",
        ] {
            assert!(!block.contains(banned), "terrain block still contains {banned}");
        }
    }
}

#[cfg(test)]
mod prewarm_plan_cache_tests {
    use super::*;
    use d2r_assets::source::{AssetBytes, AssetSource};
    use std::collections::HashMap;
    use std::sync::atomic::AtomicBool;

    struct MemSource(HashMap<String, Vec<u8>>);
    impl AssetSource for MemSource {
        fn read(&mut self, path: &str) -> d2r_assets::Result<AssetBytes> {
            let key = path.replace('\\', "/").to_ascii_lowercase();
            self.0
                .get(&key)
                .map(|b| AssetBytes::new(key, b.clone()))
                .ok_or_else(|| d2r_assets::Error(format!("missing test asset {path}")))
        }
    }

    struct DummyMasks;
    impl MaskChains for DummyMasks {
        fn chain(&self, path: &str) -> super::super::terrain_cache::Result<Arc<super::super::terrain_cache::mips::Chain>> {
            Err(super::super::terrain_cache::TerrainCacheError(format!("unused test mask {path}")))
        }
    }

    struct DummyCompute;
    impl TerrainCompute for DummyCompute {
        fn compute(&self, _packet: &[u8]) -> Result<super::super::window_packets::RingOutputs> {
            Err(ProducerError::Unresolved("unused test compute".into()))
        }
        fn label(&self) -> String {
            "test-dummy".into()
        }
    }

    fn mem_files() -> HashMap<String, Vec<u8>> {
        let mut files = HashMap::new();
        let mut lvltypes = String::from("Id\tAct");
        for i in 1..=32 {
            lvltypes.push_str(&format!("\tFile {i}"));
        }
        lvltypes.push_str("\n2\t1");
        for _ in 1..=32 {
            lvltypes.push('\t');
        }
        lvltypes.push('\n');
        files.insert("data/global/excel/lvltypes.txt".into(), lvltypes.into_bytes());
        files.insert(
            "data/global/excel/lvlprest.txt".into(),
            b"Def\tFiles\tSizeX\tSizeY\tDt1Mask\tKillEdge\tFillBlanks\tAutoMap\tLevelId\tScan\tFile1\tFile2\tFile3\tFile4\tFile5\tFile6\n"
                .to_vec(),
        );
        files.insert(
            "data/global/excel/lvlsub.txt".into(),
            b"Type\tFile\tBordType\tGridSize\tDt1Mask\n".to_vec(),
        );
        files.insert("data/global/excel/objpreset.txt".into(), b"Act\tIndex\tObjectClass\n".to_vec());
        files.insert("data/global/excel/objects.txt".into(), b"Class\t*ID\n".to_vec());
        files.insert("data/global/excel/levels.txt".into(), b"Id\tLevelType\n".to_vec());
        files.insert("data/global/excel/lvlwarp.txt".into(), b"Id\tLitVersion\n".to_vec());
        files.insert(
            super::super::floors::ACT1_OUTDOOR_BIOME.into(),
            br#"{"terrainDataUltra":{"terrainLayers":[]}}"#.to_vec(),
        );
        files
    }

    fn test_plan_inputs(seed: u32, sha: &str) -> ProducerInputs {
        let files = mem_files();
        let mut src = MemSource(files.clone());
        let layout = Arc::new(LayoutTables::load(&mut src).unwrap());
        let floors = Arc::new(FloorTables::load(&mut src).unwrap());
        let mat_dir = std::env::temp_dir().join(format!(
            "d2r-map-prewarm-plan-cache-test-{}-{seed}",
            std::process::id()
        ));
        std::fs::create_dir_all(&mat_dir).unwrap();
        let mut rt = b"D2GRRUN1".to_vec();
        rt.extend_from_slice(&[0u8; 16]);
        std::fs::write(mat_dir.join("runtime-grass.d12"), &rt).unwrap();
        std::fs::write(mat_dir.join("source-wind.d12"), &[]).unwrap();
        let biome = br#"{"terrainDataUltra":{"terrainLayers":[]}}"#;
        let grass = Arc::new(super::super::window_packets::GrassTemplate::load_biome_bytes(biome, &mat_dir).unwrap());
        let _ = std::fs::remove_dir_all(&mat_dir);
        let base = Arc::new(
            super::super::window_packets::BasePacket::from_parts(
                vec![0u8; super::super::window_packets::packet::CB_BYTES],
                Vec::new(),
                0,
            )
            .unwrap(),
        );
        let window = Arc::new(WindowInputs {
            catalog: Arc::new(super::super::window_packets::SourceCatalog::import_only(
                Path::new("."),
                [0.0; 3],
                super::super::model_import::ModelRoots(Vec::new()),
            )),
            base,
            grass,
            camera: super::super::window_packets::Camera::source_fixture(),
        });
        let mut plan = crate::placement::MapPlan::single(1, 0, [8, 8], vec![seed]).unwrap();
        plan.seed = seed;
        plan.pieces.clear();
        let mut plan_pieces = PlanPieces::new(plan, &layout).unwrap();
        plan_pieces.layout_sha256 = sha.to_owned();
        let files_arc = Arc::new(files);
        let source: SourceFactory = Arc::new(move || Ok(Box::new(MemSource((*files_arc).clone()))));
        ProducerInputs {
            world: WorldConfig::default(),
            layout,
            assembly: Arc::new(AssemblyShared {
                catalog: InstalledCatalog::default(),
                presets: PresetFiles::default(),
            }),
            floors,
            terrain_base: LazyTerrainBase::new(Path::new(".")),
            terrain_bases: Default::default(),
            masks: Arc::new(DummyMasks),
            window,
            anchor: [0.0; 3],
            compute: Arc::new(DummyCompute),
            source,
            pieces: PieceProvider::Plan(Arc::new(plan_pieces)),
        }
    }

    #[test]
    fn with_prewarmed_plan_populates_plan_piece_cache_with_4_slot_lru_cap() {
        let cancel = AtomicBool::new(false);
        let tag = format!("test-prewarm-lru-{}", std::process::id());
        let shas: Vec<String> = (0..5).map(|i| format!("{tag}-{i}")).collect();

        let inputs0 = test_plan_inputs(100, &shas[0]);
        let bg = WindowEngine::with_expansions(inputs0.clone(), EngineConfig::default(), ExpansionCache::default());
        let key0 = bg.plan_piece_key(0).expect("plan_piece_cache should be enabled");
        assert!(WindowEngine::plan_piece_peek(&key0).is_none());

        let prewarmed0 = bg.prewarm_plan_cancellable(false, &cancel).unwrap().expect("prewarmed plan");
        assert!(
            WindowEngine::plan_piece_peek(&key0).is_none(),
            "background prewarm_plan_cancellable must not mutate plan_piece_cache"
        );

        let _adopted0 = WindowEngine::with_prewarmed_plan(
            inputs0.clone(),
            EngineConfig::default(),
            ExpansionCache::default(),
            prewarmed0.piece0.clone(),
            prewarmed0.hood0.clone(),
            Some(prewarmed0.stamps.clone()),
        );
        let cached0 = WindowEngine::plan_piece_peek(&key0).expect("with_prewarmed_plan must populate plan_piece_cache");
        assert!(Arc::ptr_eq(&cached0, &prewarmed0.piece0));

        let reopened0 = WindowEngine::with_expansions(inputs0, EngineConfig::default(), ExpansionCache::default());
        assert!(Arc::ptr_eq(&reopened0.piece(0).unwrap(), &prewarmed0.piece0));

        let mut kept = Vec::new();
        for (i, sha) in shas.iter().enumerate().skip(1) {
            let inputs = test_plan_inputs(100 + i as u32, sha);
            let bg_i = WindowEngine::with_expansions(inputs.clone(), EngineConfig::default(), ExpansionCache::default());
            let key_i = bg_i.plan_piece_key(0).unwrap();
            let pre = bg_i.prewarm_plan_cancellable(false, &cancel).unwrap().unwrap();
            assert!(WindowEngine::plan_piece_peek(&key_i).is_none());
            let _adopted = WindowEngine::with_prewarmed_plan(
                inputs,
                EngineConfig::default(),
                ExpansionCache::default(),
                pre.piece0.clone(),
                pre.hood0.clone(),
                Some(pre.stamps.clone()),
            );
            kept.push((key_i, pre.piece0));
        }

        let cache_len = plan_piece_cache().lock().unwrap().len();
        assert_eq!(cache_len, 4, "plan_piece_cache must retain its 4-slot LRU cap");
        assert!(
            WindowEngine::plan_piece_peek(&key0).is_none(),
            "oldest adopted plan must be evicted past 4-slot cap"
        );
        for (k, piece) in &kept {
            let hit = WindowEngine::plan_piece_peek(k).expect("4 most recent adopted plans must remain cached");
            assert!(Arc::ptr_eq(&hit, piece));
        }

        plan_piece_cache()
            .lock()
            .unwrap()
            .retain(|(ek, _)| !ek.0.starts_with(&tag));
    }
}
