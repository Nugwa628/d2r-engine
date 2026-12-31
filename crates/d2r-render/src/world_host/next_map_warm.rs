use crate::world_frame::WorldOpenOptions;
use d2r_map::generation::terrain_cache::BasePacket;
use d2r_map::generation::window_producer::{
    PieceProvider, PlanPieces, PrewarmedPlan, ProducerError, ProducerInputs, TerrainCompute,
    WindowEngine,
};
use d2r_map::generation::world::WorldConfig;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const NEXT_MAP_EARLY_ENV: &str = "D2R_NEXT_MAP_EARLY";
pub const NEXT_MAP_WARM_MIB_ENV: &str = "D2R_NEXT_MAP_WARM_MIB";
pub const NEXT_MAP_WARM_MAX_MIB: usize = 160;
pub const NEXT_MAP_WARM_MAX_BYTES: usize = NEXT_MAP_WARM_MAX_MIB * 1024 * 1024;
const JOIN_MAX_WAIT: Duration = Duration::from_secs(60);
const JOIN_POLL_STEP: Duration = Duration::from_millis(200);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NextMapKey {
    pub canonical_root: PathBuf,
    pub seed: u32,
    pub difficulty: usize,
    pub plan_level: String,
    pub anchor_bits: [u32; 3],
    pub special_tiles: bool,
    pub variation_label: Option<String>,
}

impl NextMapKey {
    pub fn from_open(open: &WorldOpenOptions) -> Option<Self> {
        if open.level.trim().is_empty() {
            return None;
        }
        let difficulty = d2r_map::generation::seed_world::difficulty_ref(&open.difficulty)?;
        let plan_level = open.plan_level();
        let anchor = resolve_anchor(&open.root);
        Some(Self::from_parts(&open.root, open.seed, difficulty, &plan_level, anchor))
    }

    pub(crate) fn from_parts(
        root: &Path,
        seed: u32,
        difficulty: usize,
        plan_level: &str,
        anchor: [f32; 3],
    ) -> Self {
        Self {
            canonical_root: canonical_root(root),
            seed,
            difficulty,
            plan_level: canonical_plan_level(plan_level),
            anchor_bits: anchor.map(f32::to_bits),
            special_tiles: d2r_map::generation::special_tiles::enabled(),
            variation_label: d2r_map::generation::window_producer::variation_label(),
        }
    }
}

pub(crate) struct PrewarmedBuild {
    pub seed_meta: super::generated::SeedPlanMeta,
    pub plan_json: Value,
    pub plan_pieces: Arc<PlanPieces>,
    pub plan: PrewarmedPlan,
    pub biome: Option<(Arc<str>, Arc<BasePacket>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Priority {
    Speculative,
    Confirmed,
}

struct WarmRequest {
    epoch: u64,
    key: NextMapKey,
    root: PathBuf,
    arrival_level: Option<i32>,
    cancel: Arc<AtomicBool>,
    started: Instant,
}

enum Slot<T> {
    Idle,
    InFlight {
        epoch: u64,
        key: NextMapKey,
        priority: Priority,
        cancel: Arc<AtomicBool>,
        biome: Option<Arc<str>>,
    },
    Ready {
        epoch: u64,
        key: NextMapKey,
        priority: Priority,
        biome: Option<Arc<str>>,
        build_ms: f64,
        value: T,
    },
}

struct CoordinatorState<T> {
    next_epoch: u64,
    slot: Slot<T>,
    queued: Option<WarmRequest>,
    worker_busy: bool,
    shutdown: bool,
}

type Builder<T> = Arc<dyn Fn(&WarmRequest, &WarmPublish<'_, T>) -> Result<Option<T>, String> + Send + Sync>;

struct CoordinatorShared<T> {
    state: Mutex<CoordinatorState<T>>,
    wake: Condvar,
    builder: Builder<T>,
}

struct WarmPublish<'a, T> {
    shared: &'a CoordinatorShared<T>,
    epoch: u64,
}

impl<T> WarmPublish<'_, T> {
    fn set_biome(&self, stem: Arc<str>) {
        let mut g = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Slot::InFlight { epoch, biome, .. } = &mut g.slot {
            if *epoch == self.epoch {
                *biome = Some(stem);
            }
        }
    }
}

struct Coordinator<T: Send + 'static> {
    shared: Arc<CoordinatorShared<T>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl<T: Send + 'static> Coordinator<T> {
    fn new(builder: Builder<T>) -> Self {
        Self {
            shared: Arc::new(CoordinatorShared {
                state: Mutex::new(CoordinatorState {
                    next_epoch: 0,
                    slot: Slot::Idle,
                    queued: None,
                    worker_busy: false,
                    shutdown: false,
                }),
                wake: Condvar::new(),
                builder,
            }),
            worker: Mutex::new(None),
        }
    }

    fn ensure_worker(&self) -> bool {
        let mut guard = self.worker.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_some() {
            return true;
        }
        let shared = self.shared.clone();
        match std::thread::Builder::new().name("next-map-warm".into()).spawn(move || worker_loop(shared)) {
            Ok(handle) => {
                *guard = Some(handle);
                true
            }
            Err(e) => {
                eprintln!("next-map-warm: failed to spawn worker thread: {e}");
                false
            }
        }
    }

    fn hint_speculative(&self, key: NextMapKey, root: PathBuf) {
        self.hint_speculative_for(key, root, None);
    }

    fn hint_speculative_for(&self, key: NextMapKey, root: PathBuf, arrival_level: Option<i32>) {
        if !self.ensure_worker() {
            return;
        }
        let drop_old = {
            let mut g = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
            match &g.slot {
                Slot::InFlight { priority: Priority::Confirmed, .. }
                | Slot::Ready { priority: Priority::Confirmed, .. } => return,
                Slot::InFlight { key: cur, .. } | Slot::Ready { key: cur, .. } if *cur == key => return,
                _ => {}
            }
            self.replace_locked(&mut g, key, root, arrival_level, Priority::Speculative)
        };
        drop(drop_old);
    }

    fn promote_or_start(&self, key: NextMapKey, root: PathBuf) {
        self.promote_or_start_for(key, root, None);
    }

    fn promote_or_start_for(&self, key: NextMapKey, root: PathBuf, arrival_level: Option<i32>) {
        {
            let mut g = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
            match &mut g.slot {
                Slot::Ready { key: cur, priority, .. } | Slot::InFlight { key: cur, priority, .. }
                    if *cur == key =>
                {
                    *priority = Priority::Confirmed;
                    return;
                }
                _ => {}
            }
        }
        let spawned = self.ensure_worker();
        let drop_old = {
            let mut g = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
            match &mut g.slot {
                Slot::Ready { key: cur, priority, .. } | Slot::InFlight { key: cur, priority, .. }
                    if *cur == key =>
                {
                    *priority = Priority::Confirmed;
                    return;
                }
                _ => {}
            }
            if !spawned {
                self.clear_locked(&mut g)
            } else {
                self.replace_locked(&mut g, key, root, arrival_level, Priority::Confirmed)
            }
        };
        drop(drop_old);
    }

    fn clear(&self) {
        let drop_old = {
            let mut g = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
            self.clear_locked(&mut g)
        };
        drop(drop_old);
    }

    fn clear_if_speculative(&self) {
        let drop_old = {
            let mut g = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
            match &g.slot {
                Slot::InFlight { priority: Priority::Speculative, .. }
                | Slot::Ready { priority: Priority::Speculative, .. } => self.clear_locked(&mut g),
                _ => None,
            }
        };
        drop(drop_old);
    }

    fn pinned_biome(&self) -> Option<Arc<str>> {
        let g = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
        match &g.slot {
            Slot::InFlight { priority: Priority::Confirmed, biome, .. }
            | Slot::Ready { priority: Priority::Confirmed, biome, .. } => biome.clone(),
            _ => None,
        }
    }

    fn take_or_join(&self, key: &NextMapKey) -> Option<T> {
        let mut g = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
        match &mut g.slot {
            Slot::Ready { key: cur, .. } if cur == key => {
                let Slot::Ready { value, build_ms, .. } = std::mem::replace(&mut g.slot, Slot::Idle) else {
                    return None;
                };
                drop(g);
                println!("next-map-warm: hit {} (saved {:.0} ms)", key.plan_level, build_ms);
                return Some(value);
            }
            Slot::InFlight { epoch, key: cur, priority, .. } if cur == key => {
                let target_epoch = *epoch;
                *priority = Priority::Confirmed;
                if g.worker_busy && g.queued.as_ref().is_some_and(|q| q.epoch == target_epoch) {
                    let old = self.clear_locked(&mut g);
                    drop(g);
                    drop(old);
                    println!("next-map-warm: miss {} (worker busy with cancelled job)", key.plan_level);
                    return None;
                }
                let wait_start = Instant::now();
                loop {
                    match &g.slot {
                        Slot::Ready { epoch: ready_epoch, key: ready_key, .. }
                            if *ready_epoch == target_epoch && ready_key == key =>
                        {
                            let Slot::Ready { value, build_ms, .. } =
                                std::mem::replace(&mut g.slot, Slot::Idle)
                            else {
                                return None;
                            };
                            drop(g);
                            let wait_ms = wait_start.elapsed().as_secs_f64() * 1e3;
                            println!(
                                "next-map-warm: joined {} (waited {:.0} ms, total {:.0} ms)",
                                key.plan_level, wait_ms, build_ms
                            );
                            return Some(value);
                        }
                        Slot::InFlight { epoch: cur_epoch, key: cur_key, .. }
                            if *cur_epoch == target_epoch && cur_key == key =>
                        {
                            let elapsed = wait_start.elapsed();
                            if d2r_assets::stop::requested() || elapsed >= JOIN_MAX_WAIT {
                                let old = self.clear_locked(&mut g);
                                drop(g);
                                drop(old);
                                println!("next-map-warm: miss {}", key.plan_level);
                                return None;
                            }
                            let step = (JOIN_MAX_WAIT - elapsed).min(JOIN_POLL_STEP);
                            let (guard, _) = self.shared.wake.wait_timeout(g, step).unwrap_or_else(|p| p.into_inner());
                            g = guard;
                        }
                        _ => {
                            drop(g);
                            println!("next-map-warm: miss {}", key.plan_level);
                            return None;
                        }
                    }
                }
            }
            _ => {
                let old = self.clear_locked(&mut g);
                drop(g);
                drop(old);
                println!("next-map-warm: miss {}", key.plan_level);
                None
            }
        }
    }

    fn replace_locked(
        &self,
        g: &mut CoordinatorState<T>,
        key: NextMapKey,
        root: PathBuf,
        arrival_level: Option<i32>,
        priority: Priority,
    ) -> Option<Slot<T>> {
        let old = self.clear_locked(g);
        g.next_epoch = g.next_epoch.wrapping_add(1).max(1);
        let epoch = g.next_epoch;
        let cancel = Arc::new(AtomicBool::new(false));
        g.slot = Slot::InFlight {
            epoch,
            key: key.clone(),
            priority,
            cancel: cancel.clone(),
            biome: None,
        };
        g.queued = Some(WarmRequest {
            epoch,
            key,
            root,
            arrival_level,
            cancel,
            started: Instant::now(),
        });
        self.shared.wake.notify_all();
        old
    }

    fn clear_locked(&self, g: &mut CoordinatorState<T>) -> Option<Slot<T>> {
        if let Some(req) = g.queued.take() {
            req.cancel.store(true, Ordering::Release);
        }
        if let Slot::InFlight { cancel, .. } = &g.slot {
            cancel.store(true, Ordering::Release);
        }
        let old = std::mem::replace(&mut g.slot, Slot::Idle);
        self.shared.wake.notify_all();
        (!matches!(old, Slot::Idle)).then_some(old)
    }
}

impl<T: Send + 'static> Drop for Coordinator<T> {
    fn drop(&mut self) {
        let old = {
            let mut g = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
            g.shutdown = true;
            self.clear_locked(&mut g)
        };
        drop(old);
        if let Some(handle) = self.worker.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = handle.join();
        }
    }
}

fn worker_loop<T: Send + 'static>(shared: Arc<CoordinatorShared<T>>) {
    loop {
        let req = {
            let mut g = shared.state.lock().unwrap_or_else(|p| p.into_inner());
            loop {
                if g.shutdown {
                    return;
                }
                if let Some(req) = g.queued.take() {
                    if req.cancel.load(Ordering::Acquire) {
                        continue;
                    }
                    g.worker_busy = true;
                    break req;
                }
                g = shared.wake.wait(g).unwrap_or_else(|p| p.into_inner());
            }
        };
        let publish = WarmPublish { shared: &shared, epoch: req.epoch };
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (shared.builder)(&req, &publish)));
        let build_ms = req.started.elapsed().as_secs_f64() * 1e3;
        let drop_later = {
            let mut g = shared.state.lock().unwrap_or_else(|p| p.into_inner());
            g.worker_busy = false;
            let still_current = matches!(&g.slot, Slot::InFlight { epoch, .. } if *epoch == req.epoch)
                && !req.cancel.load(Ordering::Acquire)
                && !g.shutdown;
            match (still_current, outcome) {
                (true, Ok(Ok(Some(value)))) => {
                    if let Slot::InFlight { key, priority, biome, .. } =
                        std::mem::replace(&mut g.slot, Slot::Idle)
                    {
                        g.slot = Slot::Ready {
                            epoch: req.epoch,
                            key,
                            priority,
                            biome,
                            build_ms,
                            value,
                        };
                    }
                    shared.wake.notify_all();
                    None
                }
                (true, Ok(Ok(None))) => {
                    g.slot = Slot::Idle;
                    shared.wake.notify_all();
                    None
                }
                (true, Ok(Err(err))) => {
                    eprintln!("next-map-warm: build failed for {}: {err}", req.key.plan_level);
                    g.slot = Slot::Idle;
                    shared.wake.notify_all();
                    None
                }
                (true, Err(_)) => {
                    eprintln!("next-map-warm: build panicked for {}", req.key.plan_level);
                    g.slot = Slot::Idle;
                    shared.wake.notify_all();
                    None
                }
                (false, Ok(Ok(Some(value)))) => {
                    shared.wake.notify_all();
                    Some(value)
                }
                (false, _) => {
                    shared.wake.notify_all();
                    None
                }
            }
        };
        drop(drop_later);
    }
}

struct NoopTerrainCompute;

impl TerrainCompute for NoopTerrainCompute {
    fn compute(&self, _packet: &[u8]) -> d2r_map::generation::window_producer::Result<d2r_map::generation::window_packets::RingOutputs> {
        Err(ProducerError::Unresolved("next-map-warm prewarm engine never dispatches terrain compute".into()))
    }

    fn label(&self) -> String {
        "next-map-warm-cpu-only".into()
    }
}

fn enabled_from(val: Option<&str>) -> bool {
    val.map_or(true, |v| v.trim() != "0")
}

pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| enabled_from(std::env::var(NEXT_MAP_EARLY_ENV).ok().as_deref()))
}

fn warm_budget_from(val: Option<&str>) -> usize {
    val.and_then(|v| v.trim().parse::<usize>().ok())
        .map(|mib| mib.saturating_mul(1024 * 1024))
        .unwrap_or(NEXT_MAP_WARM_MAX_BYTES)
}

fn warm_budget_bytes() -> usize {
    warm_budget_from(std::env::var(NEXT_MAP_WARM_MIB_ENV).ok().as_deref())
}

fn canonical_root(root: &Path) -> PathBuf {
    std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}

fn canonical_plan_level(level: &str) -> String {
    if let Some(ids) = d2r_map::generation::seed_world::level_refs(level) {
        return ids.into_iter().map(|id| id.to_string()).collect::<Vec<_>>().join("+");
    }
    level.trim().to_ascii_lowercase()
}

fn resolve_anchor(root: &Path) -> [f32; 3] {
    if d2r_assets::gamefiles::active().is_some() {
        return d2r_map::generation::window_packets::PRESET_ANCHOR.map(|x| x as f32);
    }
    std::fs::read(root.join("artifacts/developer-update43/bank45/shore27/anchor-proof.json"))
        .ok()
        .and_then(|b| d2r_map::generation::stamps::anchor_from_proof_json(&b).ok())
        .unwrap_or_else(|| d2r_map::generation::window_packets::PRESET_ANCHOR.map(|x| x as f32))
}

fn primary_biome_from_tiles(biomes: &HashMap<[i64; 2], Arc<str>>) -> Option<Arc<str>> {
    primary_biome_for_arrival(biomes, None)
}

fn primary_biome_for_arrival(
    biomes: &HashMap<[i64; 2], Arc<str>>,
    arrival_rect: Option<[i64; 4]>,
) -> Option<Arc<str>> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    if let Some([ox, oy, w, h]) = arrival_rect {
        for (&[tx, ty], stem) in biomes {
            if tx >= ox && tx < ox + w && ty >= oy && ty < oy + h {
                *counts.entry(stem.as_ref()).or_default() += 1;
            }
        }
    }
    if counts.is_empty() {
        for stem in biomes.values() {
            *counts.entry(stem.as_ref()).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .max_by(|(a_stem, a_cnt), (b_stem, b_cnt)| a_cnt.cmp(b_cnt).then_with(|| b_stem.cmp(a_stem)))
        .map(|(stem, _)| Arc::from(stem))
}

fn arrival_level_rect(seed_meta: &super::generated::SeedPlanMeta, arrival_level: Option<i32>) -> Option<[i64; 4]> {
    let target = arrival_level?;
    let joined = seed_meta.joined.as_ref()?;
    joined.joined_levels.iter().find(|l| l.level == target).map(|l| {
        [
            l.offset_tiles[0] as i64,
            l.offset_tiles[1] as i64,
            l.size_tiles[0] as i64,
            l.size_tiles[1] as i64,
        ]
    })
}

fn estimate_plan_bytes(plan: &PrewarmedPlan) -> usize {
    let floor_bytes = plan.piece0.floors.len().saturating_mul(64);
    let biome_bytes = plan.piece0.biomes.len().saturating_mul(48);
    let assembly_bytes = plan.piece0.record.assembly.as_ref().map_or(0, |a| {
        a.placements
            .len()
            .saturating_mul(512)
            .saturating_add(a.entities.len().saturating_mul(128))
            .saturating_add(a.biomes.len().saturating_mul(128))
    });
    let stamp_bytes = plan.stamps.stamps.len().saturating_mul(256);
    let hood_bytes = if plan.hood0.is_some() {
        plan.piece0.record.assembly.as_ref().map_or(0, |a| a.placements.len().saturating_mul(256))
    } else {
        0
    };
    floor_bytes
        .saturating_add(biome_bytes)
        .saturating_add(assembly_bytes)
        .saturating_add(stamp_bytes)
        .saturating_add(hood_bytes)
}

fn build_prewarmed(
    req: &WarmRequest,
    publish: &WarmPublish<'_, PrewarmedBuild>,
) -> Result<Option<PrewarmedBuild>, String> {
    let cancelled = || req.cancel.load(Ordering::Acquire) || d2r_assets::stop::requested();
    let budget = warm_budget_bytes();
    if budget == 0 || cancelled() {
        return Ok(None);
    }

    let mut inputs = ProducerInputs::from_window_sources(
        &req.root,
        WorldConfig::default(),
        Arc::new(NoopTerrainCompute),
    )
    .map_err(|e| e.to_string())?;
    if cancelled() {
        return Ok(None);
    }

    let (map_plan, seed_meta) = super::generated::build_seed_plan(
        &req.root,
        req.key.seed,
        req.key.difficulty,
        &req.key.plan_level,
        inputs.source.clone(),
    )?;
    if cancelled() {
        return Ok(None);
    }

    let plan_json = serde_json::to_value(&map_plan).map_err(|e| e.to_string())?;
    let plan_pieces = Arc::new(PlanPieces::new(map_plan, &inputs.layout).map_err(|e| e.to_string())?);
    inputs.pieces = PieceProvider::Plan(plan_pieces.clone());
    if cancelled() {
        return Ok(None);
    }

    let expansions = super::generated::shared_expansions(&req.root);
    let engine = WindowEngine::with_expansions(
        inputs.clone(),
        super::generated::plan_engine_config(3),
        expansions,
    );
    let Some(plan) = engine.prewarm_plan_cancellable(true, &req.cancel).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    if cancelled() {
        return Ok(None);
    }

    let plan_bytes = estimate_plan_bytes(&plan);
    if plan_bytes > budget {
        return Ok(None);
    }

    let arrival_rect = arrival_level_rect(&seed_meta, req.arrival_level);
    let primary_biome = primary_biome_for_arrival(&plan.piece0.biomes, arrival_rect);
    let biome = if let Some(stem) = primary_biome {
        publish.set_biome(stem.clone());
        if cancelled() {
            return Ok(None);
        }
        let expected_base = match d2r_map::terrain_packet::Form::selected() {
            d2r_map::terrain_packet::Form::Stored => 46 * 1024 * 1024,
            d2r_map::terrain_packet::Form::Rgba8 => 192 * 1024 * 1024,
        };
        if plan_bytes.saturating_add(expected_base) <= budget {
            // Isolated loads for every biome: warming never contends on or poisons the active world's slot.
            let loaded = if stem.as_ref() == d2r_map::terrain_packet::ACT1_OUTDOORS {
                inputs.terrain_base.get_speculative().map_err(|e| e.to_string())
            } else {
                d2r_map::terrain_packet::BiomeBases::default()
                    .get(&stem)
                    .map_err(|e| e.to_string())
            };
            match loaded {
                Ok(base) => {
                    if cancelled() {
                        return Ok(None);
                    }
                    if plan_bytes.saturating_add(base.byte_len()) <= budget {
                        Some((stem, base))
                    } else {
                        None
                    }
                }
                Err(e) => {
                    eprintln!("next-map-warm: biome {stem} preload skipped: {e}");
                    None
                }
            }
        } else {
            None
        }
    } else {
        None
    };

    if cancelled() {
        return Ok(None);
    }

    Ok(Some(PrewarmedBuild {
        seed_meta,
        plan_json,
        plan_pieces,
        plan,
        biome,
    }))
}

fn global() -> &'static Coordinator<PrewarmedBuild> {
    static GLOBAL: OnceLock<Coordinator<PrewarmedBuild>> = OnceLock::new();
    GLOBAL.get_or_init(|| Coordinator::new(Arc::new(build_prewarmed)))
}

pub fn hint_speculative(open: &WorldOpenOptions) {
    if !enabled() || d2r_assets::stop::requested() {
        return;
    }
    let Some(key) = NextMapKey::from_open(open) else {
        return;
    };
    let arrival = d2r_map::generation::seed_world::level_ref(&open.level);
    global().hint_speculative_for(key, open.root.clone(), arrival);
}

pub fn promote_or_start(open: &WorldOpenOptions) {
    if !enabled() || d2r_assets::stop::requested() {
        return;
    }
    let Some(key) = NextMapKey::from_open(open) else {
        global().clear();
        return;
    };
    let arrival = d2r_map::generation::seed_world::level_ref(&open.level);
    global().promote_or_start_for(key, open.root.clone(), arrival);
}

pub fn clear() {
    global().clear();
}

pub fn clear_if_speculative() {
    global().clear_if_speculative();
}

pub fn pinned_biome() -> Option<Arc<str>> {
    global().pinned_biome()
}

pub(crate) fn take_or_join(key: &NextMapKey) -> Option<PrewarmedBuild> {
    if !enabled() {
        return None;
    }
    global().take_or_join(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn test_key(plan_level: &str) -> NextMapKey {
        NextMapKey {
            canonical_root: PathBuf::from("/virtual/root"),
            seed: 3101,
            difficulty: 0,
            plan_level: plan_level.to_owned(),
            anchor_bits: [0, 0, 0],
            special_tiles: true,
            variation_label: Some("original".to_owned()),
        }
    }

    fn wait_until(cond: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !cond() {
            assert!(Instant::now() < deadline, "timed out waiting for coordinator state");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn speculative_hit_is_consumed_once_and_mismatched_key_misses() {
        let builds = Arc::new(AtomicUsize::new(0));
        let builds_c = builds.clone();
        let coord = Coordinator::<u32>::new(Arc::new(move |req, _pub| {
            let n = builds_c.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(Some((n as u32) * 10 + req.key.seed % 10))
        }));

        let key_a = test_key("1+2");
        let key_b = test_key("103");
        coord.hint_speculative(key_a.clone(), PathBuf::from("/virtual/root"));
        wait_until(|| matches!(coord.shared.state.lock().unwrap().slot, Slot::Ready { .. }));

        assert_eq!(coord.take_or_join(&key_a), Some(11));
        assert_eq!(coord.take_or_join(&key_a), None, "ready slot must be consumed once");

        coord.hint_speculative(key_a.clone(), PathBuf::from("/virtual/root"));
        wait_until(|| matches!(coord.shared.state.lock().unwrap().slot, Slot::Ready { .. }));

        assert_eq!(coord.take_or_join(&key_b), None, "mismatched key must miss");
        assert_eq!(coord.take_or_join(&key_a), None, "mismatched miss must clear stale slot");
        assert_eq!(builds.load(Ordering::SeqCst), 2);
        assert!(enabled_from(None) && enabled_from(Some("1")) && !enabled_from(Some("0")) && !enabled_from(Some(" 0 ")));
        assert_eq!(warm_budget_from(None), NEXT_MAP_WARM_MAX_BYTES);
        assert_eq!(warm_budget_from(Some("64")), 64 * 1024 * 1024);
        assert_eq!(warm_budget_from(Some("0")), 0);
    }

    #[test]
    fn rapid_retarget_and_clear_cancel_in_flight_job_without_leak() {
        let entered = Arc::new(AtomicUsize::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let cancelled_count = Arc::new(AtomicUsize::new(0));
        let started_levels = Arc::new(Mutex::new(Vec::<String>::new()));

        let entered_c = entered.clone();
        let active_c = active.clone();
        let cancelled_c = cancelled_count.clone();
        let levels_c = started_levels.clone();
        let coord = Coordinator::<u32>::new(Arc::new(move |req, _pub| {
            active_c.fetch_add(1, Ordering::SeqCst);
            levels_c.lock().unwrap().push(req.key.plan_level.clone());
            entered_c.fetch_add(1, Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_secs(5);
            while !req.cancel.load(Ordering::Acquire) {
                assert!(Instant::now() < deadline, "in-flight job was never cancelled");
                std::thread::sleep(Duration::from_millis(2));
            }
            cancelled_c.fetch_add(1, Ordering::SeqCst);
            active_c.fetch_sub(1, Ordering::SeqCst);
            Ok(None)
        }));

        coord.hint_speculative(test_key("8"), PathBuf::from("/virtual/root"));
        wait_until(|| entered.load(Ordering::SeqCst) == 1);

        coord.hint_speculative(test_key("9"), PathBuf::from("/virtual/root"));
        coord.hint_speculative(test_key("10"), PathBuf::from("/virtual/root"));
        coord.hint_speculative(test_key("11"), PathBuf::from("/virtual/root"));
        wait_until(|| entered.load(Ordering::SeqCst) == 2);

        coord.clear();
        wait_until(|| cancelled_count.load(Ordering::SeqCst) == 2);
        assert_eq!(coord.take_or_join(&test_key("11")), None);

        drop(coord);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        let levels = started_levels.lock().unwrap();
        assert_eq!(levels.as_slice(), &["8".to_owned(), "11".to_owned()]);
    }

    #[test]
    fn promote_or_start_reuses_matching_in_flight_job_and_pins_biome() {
        let starts = Arc::new(AtomicUsize::new(0));
        let stage = Arc::new((Mutex::new(0u8), Condvar::new()));
        let starts_c = starts.clone();
        let stage_c = stage.clone();

        let coord = Arc::new(Coordinator::<u32>::new(Arc::new(move |req, publish| {
            starts_c.fetch_add(1, Ordering::SeqCst);
            let (lock, cv) = &*stage_c;
            {
                let mut s = lock.lock().unwrap();
                *s = 1;
                cv.notify_all();
                while *s < 2 && !req.cancel.load(Ordering::Acquire) {
                    s = cv.wait(s).unwrap();
                }
            }
            if req.cancel.load(Ordering::Acquire) {
                return Ok(None);
            }
            publish.set_biome(Arc::from("act2_desert"));
            {
                let mut s = lock.lock().unwrap();
                *s = 3;
                cv.notify_all();
                while *s < 4 && !req.cancel.load(Ordering::Acquire) {
                    s = cv.wait(s).unwrap();
                }
            }
            if req.cancel.load(Ordering::Acquire) {
                return Ok(None);
            }
            Ok(Some(77))
        })));

        let key_a = test_key("40");
        let key_b = test_key("75");
        coord.hint_speculative(key_a.clone(), PathBuf::from("/virtual/root"));
        {
            let (lock, cv) = &*stage;
            let mut s = lock.lock().unwrap();
            while *s < 1 {
                s = cv.wait(s).unwrap();
            }
        }
        assert_eq!(coord.pinned_biome(), None, "speculative job must not pin biome");

        coord.promote_or_start(key_a.clone(), PathBuf::from("/virtual/root"));
        coord.clear_if_speculative();
        coord.hint_speculative(key_b, PathBuf::from("/virtual/root"));
        assert_eq!(starts.load(Ordering::SeqCst), 1, "promote must reuse matching in-flight job");

        {
            let (lock, cv) = &*stage;
            let mut s = lock.lock().unwrap();
            *s = 2;
            cv.notify_all();
            while *s < 3 {
                s = cv.wait(s).unwrap();
            }
        }
        assert_eq!(
            coord.pinned_biome().as_deref(),
            Some("act2_desert"),
            "confirmed in-flight job must expose discovered primary biome"
        );

        let coord_join = coord.clone();
        let key_join = key_a.clone();
        let joiner = std::thread::spawn(move || coord_join.take_or_join(&key_join));
        {
            let (lock, cv) = &*stage;
            let mut s = lock.lock().unwrap();
            *s = 4;
            cv.notify_all();
        }
        assert_eq!(joiner.join().unwrap(), Some(77));
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(coord.pinned_biome(), None, "consumed slot must clear pinned biome");
    }

    #[test]
    fn failed_warm_does_not_poison_slot() {
        let attempt = Arc::new(AtomicUsize::new(0));
        let attempt_c = attempt.clone();
        let coord = Coordinator::<u32>::new(Arc::new(move |_req, _publish| {
            match attempt_c.fetch_add(1, Ordering::SeqCst) {
                0 => Err("simulated CASC read error".to_owned()),
                1 => panic!("simulated prewarm panic"),
                _ => Ok(Some(42)),
            }
        }));

        let key = test_key("107");
        coord.promote_or_start(key.clone(), PathBuf::from("/virtual/root"));
        assert_eq!(coord.take_or_join(&key), None, "error must resolve cleanly as miss");

        coord.promote_or_start(key.clone(), PathBuf::from("/virtual/root"));
        assert_eq!(coord.take_or_join(&key), None, "panic must not poison slot");

        coord.promote_or_start(key.clone(), PathBuf::from("/virtual/root"));
        assert_eq!(coord.take_or_join(&key), Some(42), "slot must recover after error and panic");
        assert_eq!(attempt.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn arrival_level_biome_outranks_larger_joined_neighbor_biome() {
        let mut biomes: HashMap<[i64; 2], Arc<str>> = HashMap::new();
        // Small town rect [10..14, 20..24] -> act2_town (4 tiles)
        for x in 10..12 {
            for y in 20..22 {
                biomes.insert([x, y], Arc::from("act2_town"));
            }
        }
        // Much larger neighboring outdoor area -> act2_outdoors (100 tiles)
        for x in 20..30 {
            for y in 20..30 {
                biomes.insert([x, y], Arc::from("act2_outdoors"));
            }
        }
        assert_eq!(primary_biome_from_tiles(&biomes).as_deref(), Some("act2_outdoors"));
        assert_eq!(
            primary_biome_for_arrival(&biomes, Some([10, 20, 4, 4])).as_deref(),
            Some("act2_town")
        );
        // Empty arrival rect falls back to overall majority biome.
        assert_eq!(
            primary_biome_for_arrival(&biomes, Some([100, 100, 4, 4])).as_deref(),
            Some("act2_outdoors")
        );
    }

    #[test]
    fn take_or_join_bails_immediately_when_target_is_still_queued_behind_cancelled_job() {
        let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let started = Arc::new(Mutex::new(Vec::<String>::new()));
        let gate_c = gate.clone();
        let started_c = started.clone();

        let coord = Coordinator::<u32>::new(Arc::new(move |req, _publish| {
            started_c.lock().unwrap().push(req.key.plan_level.clone());
            if req.key.plan_level == "10" {
                let (lock, cv) = &*gate_c;
                let mut s = lock.lock().unwrap();
                s.0 = true;
                cv.notify_all();
                while !s.1 {
                    s = cv.wait(s).unwrap();
                }
                return Ok(Some(10));
            }
            Ok(Some(20))
        }));

        coord.hint_speculative(test_key("10"), PathBuf::from("/virtual/root"));
        {
            let (lock, cv) = &*gate;
            let mut s = lock.lock().unwrap();
            while !s.0 {
                s = cv.wait(s).unwrap();
            }
        }

        let target = test_key("20");
        coord.promote_or_start(target.clone(), PathBuf::from("/virtual/root"));

        let t0 = Instant::now();
        let res = coord.take_or_join(&target);
        let elapsed = t0.elapsed();
        assert_eq!(res, None, "must bail immediately when target is queued behind a cancelled job");
        assert!(
            elapsed < Duration::from_millis(50),
            "take_or_join blocked for {:?}, expected <50ms",
            elapsed
        );

        {
            let (lock, cv) = &*gate;
            let mut s = lock.lock().unwrap();
            s.1 = true;
            cv.notify_all();
        }
        wait_until(|| !coord.shared.state.lock().unwrap().worker_busy);
        assert_eq!(
            started.lock().unwrap().as_slice(),
            &["10".to_owned()],
            "cancelled queued target must not start after bailout"
        );

        let follow_up = test_key("30");
        coord.promote_or_start(follow_up.clone(), PathBuf::from("/virtual/root"));
        assert_eq!(coord.take_or_join(&follow_up), Some(20));
    }
}
