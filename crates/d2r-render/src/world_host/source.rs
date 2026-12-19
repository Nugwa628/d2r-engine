//! Streamed window source for the viewer: the genuine native-host17 source
//! authority/validator with parallel prefetch readers (same recipe as the 878
//! traversal host's `start_source`, which lives in that binary and is copied
//! here until root moves it into a library), demand publishing for the
//! free-fly camera, a bounded prepared-window LRU, and the floor map built from
//! each prepared window's original terrain triangles (off the frame thread).
//!
//! `Source::start_generated` (endless lane 908, `--generated`) holds the
//! generated-world driver instead (see `generated.rs`); both drivers sit behind
//! `stream_source::WindowDriver`, so everything below is shared.
use super::generated::{self, Generated, Producer, SeedJob};
use d2r_map::{
    authority::{Authority, Domain, SnapshotStore, parse_sha},
    cache,
    encoded::{LocalResolver, Reference, VerifiedWorld, WindowValidator},
    generation::stream_source::{GeneratedDriver, SplitMemoRelease, WindowDriver, WindowKey},
    renderer_prep::RendererPrepared,
    streaming::{Priority, Window},
    streaming_runtime::{self as rt, Event, RequestedWindow},
};
use crate::map_viewer::{self as v, Class, HeightField};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

pub type Any = Box<dyn std::error::Error>;
const OWNER: &str = "artifacts/blood-moor-endless151/service52/native-host17/actual02/owner.json";
const OWNER_SHA: &str = "fd5a8a4e5188e3bd6b1b026f9f7f951d304598f0241f75e5372ca0e142fcaebd";
const EXTRA_ROWS: [&str; 2] = ["272-16", "272-32"];
const LATENCY_SAMPLES: usize = 16;

fn read(p: impl AsRef<Path>) -> Result<Value, Any> {
    Ok(serde_json::from_slice(&std::fs::read(p)?)?)
}
/// Same as the 878 host: create-new (a reused cache directory is refused).
fn fresh(p: &Path, v: &Value) -> Result<(), Any> {
    use std::io::Write;
    std::fs::create_dir_all(p.parent().ok_or("parent")?)?;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(p)?;
    f.write_all(&serde_json::to_vec(v)?)?;
    Ok(())
}
fn reference(p: &Path) -> Result<Value, Any> {
    let b = std::fs::read(p)?;
    Ok(json!({"path":p.canonicalize()?,"bytes":b.len(),"sha256":format!("{:x}",Sha256::digest(&b))}))
}
/// 913 portable package: the package launcher rewrites the owner's absolute paths to the
/// package's own install directory and re-hashes every dependent reference. The relocated
/// owner is admitted only when the package's relocation record maps it to the pinned original.
fn relocated_owner(root: &Path, sha: &str) -> bool {
    let Ok(Ok(r)) = std::fs::read(root.join("RELOCATION.json")).map(|b| serde_json::from_slice::<Value>(&b)) else { return false };
    r["files"][OWNER]["original_sha256"] == OWNER_SHA && r["files"][OWNER]["relocated_sha256"] == sha
}
pub fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

pub struct Cached {
    pub window: Window,
    /// bank_template P3 (S6): `None` once every domain of the window is bound on the GPU
    /// ([`Source::drop_payload`]); the window then lives only in VRAM. A payload-less entry stays
    /// so the window stays demanded (its token checks need a live ticket); it is never uploaded
    /// again: a GPU-evicted payload-less window is re-produced ([`Source::forget_payloadless`]).
    pub prepared: Option<RendererPrepared>,
    pub bytes: u64,
    pub last_used: u64,
    pub standard: Option<Result<Arc<crate::map_standard::StandardSourceFacts>, String>>,
    pub grass: Option<Result<Arc<crate::map_grass::GrassFacts>, String>>,
    #[cfg(feature = "map-scene")]
    pub foliage: Option<Result<Arc<crate::map_foliage_stream::FoliageFacts>, String>>,
}

pub struct Tile {
    pub key: String,
    pub bounds: [f32; 4],
}

/// Demand bound of the generated driver (wanted + retained prepared windows).
const GENERATED_DEMAND: usize = 64;
type HeightLayers = Option<super::height_layers::PreparedLayers>; // world: was audio::PreparedWindowLayers

type FloorInput = (Window, RendererPrepared);
type RetiredPayload = Box<dyn std::any::Any + Send>;
type FloorCompletion = (Window, Result<Arc<HeightField>, String>, HeightLayers, Option<crate::footprint::layers::PendingLayer>);
type PopulationInputs = (
    Vec<Tile>,
    super::scene_workers::Ingress<FloorInput>,
    mpsc::Receiver<FloorCompletion>,
    super::scene_workers::Ingress<RetiredPayload>,
);

pub struct Source {
    pub driver: Box<dyn WindowDriver>,
    /// Generated-world mode (908): producer threads and the world catalogue.
    pub generated: Option<Generated>,
    /// Keys classified by the last demand (never retired from the generated catalogue).
    last_wanted: BTreeSet<String>,
    /// orbfly B5 (AUTHORED host policy): the wanted set of the camera mode just left (F toggle
    /// fly <-> on foot) and the frame until which its store payloads are kept.
    mode_keep: (BTreeSet<String>, u64),
    /// The player (or, without a player, the camera
    /// focus) ground point [x, z] HD. The window under it and its 8 neighbours are never
    /// store-released (the 6 s black landing of sweep-g46: 64-16 was released while flying).
    /// AUTHORED cost: in free fly far from the player the 3x3 anchor holds up to 9
    /// store payloads that nothing may want (~0.55 GiB each in the user log, ~5 GiB), which counts
    /// against the RAM target (3.5 GB game, 10 GB beta).
    pub anchor: Option<[f32; 2]>,
    /// arrow B5 (c): the camera focus ground point [x, z] HD while flying with a player, else
    /// None. With the small fly anchor (`fly_anchor_small`) the anchor in fly is the player window
    /// plus the focus window instead of the player's 3x3.
    pub anchor_focus: Option<[f32; 2]>,
    /// arrow B5 (c), root approved (AUTHORED host policy): anchored windows are never
    /// GPU-evicted (env D2R_GPU_ANCHOR=0 turns it off for the cost A/B). A GPU-anchored window
    /// whose CPU payload P3 dropped needs no store copy: its store payload may be released.
    pub gpu_anchor: bool,
    hybrid_lent_gpu: BTreeSet<String>,
    /// arrow B5 (c) (AUTHORED): fly anchor = player window + focus window (env
    /// D2R_FLY_ANCHOR=small) instead of the player's 3x3 (D2R_FLY_ANCHOR=3x3).
    pub fly_anchor_small: bool,
    /// A bounded plan that fits the catalogue is demanded whole (HD bounds), nearest /
    /// first-reached windows first, so a walk never outruns production and nothing is retired.
    pub plan_area: Option<[f32; 4]>,
    /// A placement plan runs (the PLAN_RING_HD residency ring applies).
    pub plan_ring: bool,
    /// prep P1 (B12 start-up time): until the first presented frame the
    /// production demand is the start view's own area (no whole-plan demand, no residency ring),
    /// so the visible windows do not queue behind the rest of the plan. Cleared at the first
    /// presented frame; from then on the demand is unchanged (`plan_area` / ring).
    /// With priming on, also no per-frame upload budget and no store release
    /// before it. `D2R_FIRST_FRAME_DEMAND=plan` starts with this false, so priming, the release
    /// hold and the ramp are all off (the old start, a baseline only).
    pub first_frame: bool,
    /// prime ramp (root 17:21, AUTHORED host policy): after the first presented frame the
    /// plan demand grows from the camera demand outward instead of jumping to the whole plan
    /// (prep: the jump moved the burst behind the first frame, p99 29 -> 110-128 ms in the
    /// first 10 s, commit peak +1.3-1.6 GiB). (radius HD beyond the camera demand, frame of the
    /// last step); None = whole plan (`plan_area`). `D2R_PLAN_RAMP=0` keeps the old jump.
    pub ramp: Option<(f32, u64)>,
    pub rows: BTreeMap<String, Arc<Value>>,
    pub tiles: Vec<Tile>,
    pub prepared: BTreeMap<String, Cached>,
    pub desired: BTreeMap<String, Window>,
    demand_sig: Vec<(String, Class, u64)>,
    /// stream-row-limit 1210: the largest catalogued row bytes one demand publish referenced (logged per new MiB).
    demand_peak: usize,
    sequence: u64,
    pub floor: v::FloorMap,
    pub prep_walls: VecDeque<f32>,
    prep_seeded: bool,
    pub ever_prepared: BTreeSet<String>,
    pub reprepared: u64,
    pub cache_evictions: u64,
    /// arrow + bank_template: catalogued windows whose store payloads were released (row kept;
    /// re-produced and re-admitted through add_window when wanted again).
    pub released: BTreeSet<String>,
    /// bug 2: windows whose preparation failed (`Event::Failed`) since
    /// their last successful preparation. The scene counts them as covered (a hole, not an endless loading screen;
    /// `failed_covered`).
    pub failed: BTreeSet<String>,
    /// Re-admitted windows waiting for the next demand publish to put them back in the driver's
    /// desired set; request_again is sent then (the driver refuses keys it does not demand).
    again: BTreeSet<String>,
    /// Frame each generated window was (re-)admitted: kept from release for RELEASE_GRACE_FRAMES
    /// (bank_template: a window produced ahead of the camera is catalogued before demand wants it).
    added_at: BTreeMap<String, u64>,
    /// Last frame each window was wanted (classified) by demand; kept from store release
    /// for RELEASE_WANTED_HOLD_FRAMES after that (hysteresis at the edge of the wanted set).
    wanted_at: BTreeMap<String, u64>,
    pub released_total: u64,
    pub readmitted: u64,
    pub released_bytes: u64,
    /// bank_template P3 (S6): CPU payloads dropped after the last bind, and payload-less entries
    /// forgotten so that the window is re-produced (a GPU re-upload needed its payload).
    pub payload_drops: u64,
    pub payload_reproductions: u64,
    /// (frame, payload_drops) samples over the gate window (bind rate), and the
    /// frames on which the bind-rate bound held pending production.
    bind_samples: VecDeque<(u64, u64)>,
    bind_gate_t0: Option<u64>,
    /// ramp: the first frame after the first presented frame (the ramp bound lifts RAMP_LIFT_SECS later).
    ramp_t0: Option<std::time::Instant>,
    /// Mirror of `Scene::hole_last` so `bind_gate` lifts the producer ramp cap while an on-screen hole exists.
    pub hole_last: bool,
    pub bind_gated_frames: u64,
    hybrid_hold_logged: u64,
    pub cache_budget: u64,
    pub events: Vec<Value>,
    height_tx: super::scene_workers::Ingress<(Window, RendererPrepared)>,
    height_rx: mpsc::Receiver<FloorCompletion>,
    /// Large frees off the frame thread: evicted entries and (bank_template P3) dropped payloads.
    population: super::population::PopulationJobs,
    footprint_layers: crate::footprint::layers::OwnedLayers,
    drop_tx: super::scene_workers::Ingress<Box<dyn std::any::Any + Send>>,
    pub receipt: Value,
}

impl Source {
    pub fn start(root: &Path, out: &Path, workers: usize, prefetch_bytes: u64, cache_budget: u64) -> Result<Self, Any> {
        let started = Instant::now();
        let input = root.join(OWNER);
        let owner_bytes = std::fs::read(&input)?;
        let owner_sha = format!("{:x}", Sha256::digest(&owner_bytes));
        if owner_sha != OWNER_SHA && !relocated_owner(root, &owner_sha) {
            return Err("exact native-host17 source owner changed".into());
        }
        let owner: Value = serde_json::from_slice(&owner_bytes)?;
        let original_active = owner["active"].clone();
        let base = read(original_active["runtimeStorage"]["manifest"]["path"].as_str().ok_or("manifest path")?)?;
        let base_txn = read(original_active["runtimeStorage"]["transaction"]["path"].as_str().ok_or("transaction path")?)?;
        // One isolated active manifest/transaction copy for this viewer's cache directory.
        let mut active = original_active.clone();
        let manifest = out.join("active/stream-manifest50.json");
        fresh(&manifest, &base)?;
        let mut transaction = base_txn.clone();
        active["runtimeStorage"]["manifest"] = reference(&manifest)?;
        transaction["files"]["manifest"] = active["runtimeStorage"]["manifest"].clone();
        let txn = out.join("active/transaction50.json");
        fresh(&txn, &transaction)?;
        active["runtimeStorage"]["transaction"] = reference(&txn)?;
        let mut resolver = LocalResolver;
        let world = VerifiedWorld::load(&mut resolver, &active, &Reference::parse(&owner["originalCatalog"])?)?;
        let domain = Domain::new();
        let store = SnapshotStore::new(domain.clone())?;
        let authority = Arc::new(Authority::from_snapshots(domain.clone(), parse_sha(active["logical"]["assemblySHA256"].as_str().ok_or("assembly")?)?, world.facts())?);
        let store_root = PathBuf::from(base["windows"].as_object().ok_or("windows")?.values().next().ok_or("window")?["inputs"][0]["storeRoot"].as_str().ok_or("store root")?);
        let validator = WindowValidator::new(authority.source(), store, store_root, PathBuf::from(owner["inputRoot"].as_str().ok_or("input root")?), world)?;
        let baseline = validator.pin_base(&mut resolver)?;
        let revision = owner["activeRevision"].as_u64().ok_or("revision")?;
        let config = cache::Config { active, directory: out.to_path_buf(), active_revision: revision, world_seed: 151 };
        let driver = rt::Driver::start_prefetching(
            authority,
            validator,
            baseline,
            config,
            true,
            rt::Limits { windows: 8, completed: 8, total_row_bytes: 4 * 1024 * 1024, source_fact_cache_bytes: 32 * 1024 * 1024 },
            workers,
            prefetch_bytes,
        )?;
        let driver: Box<dyn WindowDriver> = Box::new(driver);
        let mut rows = BTreeMap::new();
        for (k, v) in base["windows"].as_object().ok_or("windows")? {
            rows.insert(k.clone(), v.clone());
        }
        for k in EXTRA_ROWS {
            rows.insert(k.to_string(), read(input.parent().unwrap().join(format!("{k}-row.json")))?);
        }
        let receipt = json!({"owner":OWNER,"owner_sha256":OWNER_SHA,"windows":rows.keys().collect::<Vec<_>>(),"prefetch_readers":workers,
            "prefetch_bytes":prefetch_bytes,"prepared_cache_bytes":cache_budget,"startup_ms":ms(started.elapsed())});
        Self::assemble(driver, None, rows, cache_budget, receipt)
    }
    /// Generated-world source (908): `GeneratedDriver` over a `GeneratedWorld`;
    /// `seed` windows are produced synchronously (the start catalogue), the
    /// rest on camera demand through `request_area` -> producer threads ->
    /// `poll` -> `add_window`.
    #[allow(clippy::too_many_arguments)]
    pub fn start_generated(descriptor: &Value, producer_name: &str, producer: Producer, seed: &[WindowKey], workers: usize, producers: usize, catalogue_cap: usize, cache_budget: u64, pin_budget: u64) -> Result<Self, Any> {
        let started = Instant::now();
        super::generated::lap("seed: start (start windows produced synchronously)");
        let mut g = Generated::start(descriptor, producer_name, producer.clone(), producers, catalogue_cap, pin_budget)?;
        let rows = match g.seed(&producer, seed) {
            Ok(value) => value,
            Err(e) => return Err(super::scene_workers::failed(e, g.shutdown_checked()).into()),
        };
        super::generated::lap("seed: windows produced and admitted");
        Self::finish_generated(started, g, rows, descriptor, producer_name, workers, producers, cache_budget, json!(null))
    }
    /// prep W5: as [`Self::start_generated`], with the seed windows produced on a thread:
    /// [`PendingSource::finish`] joins them (after `Scene::new`, which reads only the seed keys).
    #[allow(clippy::too_many_arguments)]
    pub fn begin_generated(descriptor: &Value, producer_name: &str, producer: Producer, seed: &[WindowKey], workers: usize, producers: usize, catalogue_cap: usize, cache_budget: u64, pin_budget: u64) -> Result<PendingSource, Any> {
        let started = Instant::now();
        super::generated::lap("seed: start (start windows produced on their thread, W5)");
        let g = Generated::start(descriptor, producer_name, producer.clone(), producers, catalogue_cap, pin_budget)?;
        let job = match g.spawn_seed(&producer, seed) {
            Ok(value) => value,
            Err(e) => return Err(super::scene_workers::failed(e, g.shutdown_checked()).into()),
        };
        Ok(PendingSource { started, g, job, keys: seed.to_vec(), descriptor: descriptor.clone(), producer_name: producer_name.into(), workers, producers, cache_budget })
    }
    #[allow(clippy::too_many_arguments)]
    fn finish_generated(started: Instant, g: Generated, rows: Vec<(String, Arc<Value>)>, descriptor: &Value, producer_name: &str, workers: usize, producers: usize, cache_budget: u64, overlap: Value) -> Result<Self, Any> {
        let seed_ms = ms(started.elapsed());
        let driver: Box<dyn WindowDriver> = match GeneratedDriver::start(
            &g.world,
            workers.clamp(1, 16),
            // Generated mode: demand = wanted + every retained prepared window (a window that leaves
            // the demand loses its ticket and its prepared owner), so the bound follows the catalogue.
            rt::Limits { windows: GENERATED_DEMAND, completed: 8, total_row_bytes: 16 * 1024 * 1024, source_fact_cache_bytes: 32 * 1024 * 1024 },
        ) {
            Ok(d) => Box::new(d),
            Err(e) => return Err(super::scene_workers::failed(e, g.shutdown_checked()).into()),
        };
        let receipt = json!({"generated":{"label":"908 generated-world source (GeneratedDriver)","descriptor":descriptor,"producer":producer_name,
            "seed":rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>(),"seed_ms":seed_ms,"producer_threads":producers,"preparation_workers":workers.clamp(1, 16),
            "unresolved":"per-piece environment/VFX/reflective-plane assembly: the scene still reads region-5 assembly.json for the seed keys only","seed_overlap":overlap},
            "prepared_cache_bytes":cache_budget,"startup_ms":ms(started.elapsed())});
        let mut s = Self::assemble(driver, Some(g), BTreeMap::new(), cache_budget, receipt)?;
        for (k, row) in rows {
            if let Err(e) = s.add_window_arc(&k, row) {
                return Err(super::scene_workers::failed(e, s.shutdown().map_err(|e| e.to_string())).into());
            }
        }
        super::generated::lap("seed: rows added to the source");
        if let Some(g) = &s.generated {
            g.set_held(s.rows.len());
            s.receipt["generated"]["stats"] = g.stats();
            // prep B12 W2a/W4: per seed window stages and bytes; start-up laps.
            s.receipt["generated"]["seed_windows"] = json!(g.seed_windows);
            s.receipt["generated"]["compute_setup"] = super::generated::compute_setup_facts();
            s.receipt["generated"]["start_laps_ms"] = super::generated::laps().0;
        }
        Ok(s)
    }
    /// prep W5: bounds of a generated window (HD), as its row's `bounds`.
    pub fn window_bounds(k: &WindowKey) -> [f32; 4] {
        let w = 16. * 10.;
        let (x, z) = (k.x as f32 * 10., k.z as f32 * 10.);
        [x, z, x + w, z + w]
    }
    fn population_inputs(population: &mut super::population::PopulationJobs, rows: &BTreeMap<String, Value>) -> Result<PopulationInputs, Any> {
        let mut tiles = vec![];
        for (k, row) in rows {
            let b: Vec<f32> = row["bounds"].as_array().ok_or("bounds")?.iter().map(|x| x.as_f64().unwrap_or(f64::NAN) as f32).collect();
            if b.len() != 4 || !b.iter().all(|x| x.is_finite()) {
                return Err(format!("window {k}: bounds").into());
            }
            tiles.push(Tile { key: k.clone(), bounds: [b[0], b[1], b[2], b[3]] });
        }
        // Floor worker: original terrain triangles of each prepared window.
        let (height_tx, hrx) = population.channel::<(Window, RendererPrepared)>()?;
        let (htx, height_rx) = mpsc::channel();
        let hybrid = super::generated::hybrid_runtime().is_some();
        population.spawn("source floor and footprint", move |permit| {
            'outer: while let Ok(first) = hrx.recv() {
                let mut item = Some(first);
                while let Some((window, src)) = item.take() {
                    if !permit.active() { break 'outer; }
                    let r = (|| -> Result<Arc<HeightField>, String> {
                        let m = src.packet(0).map_err(|e| e.to_string())?.terrain();
                        let mut vb = vec![0u8; m.vertices().len() as usize];
                        m.vertices().read_exact_at(0, &mut vb).map_err(|e| e.to_string())?;
                        let mut ib = vec![0u8; m.indices().len() as usize];
                        m.indices().read_exact_at(0, &mut ib).map_err(|e| e.to_string())?;
                        if m.stride() != 28 {
                            return Err("terrain stride is not raw28".into());
                        }
                        Ok(Arc::new(HeightField::from_raw28(&vb, &ib)?))
                    })();
                    if !permit.active() { break 'outer; }
                    let footprint = r.as_ref().ok().and_then(|h| crate::footprint::layers::prepare_owned(&window.key, h.bounds, &src));
                    let layers = if footprint.is_some() {
                        // Footstep audio shares the single packed LayerMap decoded by `footprint::layers`.
                        None
                    } else {
                        r.as_ref().ok().and_then(|h| {
                            if hybrid {
                                super::height_layers::prepare_window_layers(&window.key, h.bounds, &src)
                            } else {
                                permit.publish(|| super::height_layers::note_window_layers(&window.key, h.bounds, &src));
                                None
                            }
                        })
                    };
                    drop(src);
                    if permit.publish(|| htx.send((window, r, layers, footprint)).is_ok()) != Some(true) {
                        break 'outer;
                    }
                    item = hrx.try_recv().ok();
                }
                crate::workers::collect_current_thread();
            }
        })?;
        let (drop_tx, drop_rx) = population.channel::<Box<dyn std::any::Any + Send>>()?;
        population.spawn("source payload release", move |_| {
            let Some(pass) = SplitMemoRelease::from_env() else {
                while let Ok(c) = drop_rx.recv() {
                    drop(c);
                    drop_rx.try_iter().for_each(drop);
                    crate::workers::collect_current_thread();
                    d2r_assets::mem_hooks::request_worker_collect();
                    std::thread::sleep(Duration::from_millis(40));
                    crate::workers::trim_abandoned_and_purge();
                }
                return;
            };
            // Coalesce queued drops. A pin on another worker can outlive the last batch.
            let mut retries: &[u64] = &[];
            loop {
                let next = if let Some((&ms, rest)) = retries.split_first() {
                    retries = rest;
                    drop_rx.recv_timeout(Duration::from_millis(ms))
                } else {
                    drop_rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                };
                match next {
                    Ok(c) => {
                        drop(c);
                        drop_rx.try_iter().take(31).for_each(drop);
                        retries = &[100, 500, 2000];
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        crate::workers::collect_current_thread();
                        crate::workers::trim_abandoned_and_purge();
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                if !pass.after_release() {
                    retries = &[];
                }
            }
            pass.after_release();
            crate::workers::collect_current_thread();
        })?;
        Ok((tiles, height_tx, height_rx, drop_tx))
    }
    fn assemble(driver: Box<dyn WindowDriver>, generated: Option<Generated>, rows: BTreeMap<String, Value>, cache_budget: u64, receipt: Value) -> Result<Self, Any> {
        let mut population = super::population::PopulationJobs::default();
        let (tiles, height_tx, height_rx, drop_tx) = match Self::population_inputs(&mut population, &rows) {
            Ok(inputs) => inputs,
            Err(error) => {
                let jobs = population.finish();
                let driver = driver.shutdown().map_err(|e| e.to_string());
                let generated = generated.map_or(Ok(()), Generated::shutdown_checked);
                return Err(super::scene_workers::failed(error, super::scene_workers::outcomes([jobs, driver, generated])).into());
            }
        };
        Ok(Self {
            driver,
            generated,
            last_wanted: BTreeSet::new(),
            mode_keep: (BTreeSet::new(), 0),
            anchor: None,
            anchor_focus: None,
            gpu_anchor: std::env::var("D2R_GPU_ANCHOR").map_or(true, |v| v != "0"),
            hybrid_lent_gpu: BTreeSet::new(),
            fly_anchor_small: std::env::var("D2R_FLY_ANCHOR").is_ok_and(|v| v == "small"),
            plan_area: None,
            plan_ring: false,
            first_frame: false,
            ramp: None,
            rows: rows.into_iter().map(|(k, v)| (k, Arc::new(v))).collect(),
            tiles,
            prepared: BTreeMap::new(),
            desired: BTreeMap::new(),
            demand_sig: vec![],
            demand_peak: 0,
            sequence: 0,
            floor: v::FloorMap::default(),
            prep_walls: VecDeque::from([1.8f32]),
            prep_seeded: true,
            ever_prepared: BTreeSet::new(),
            reprepared: 0,
            cache_evictions: 0,
            released: BTreeSet::new(),
            failed: BTreeSet::new(),
            again: BTreeSet::new(),
            added_at: BTreeMap::new(),
            wanted_at: BTreeMap::new(),
            released_total: 0,
            readmitted: 0,
            payload_drops: 0,
            payload_reproductions: 0,
            bind_samples: VecDeque::new(),
            bind_gate_t0: None,
            ramp_t0: None,
            hole_last: false,
            bind_gated_frames: 0,
            hybrid_hold_logged: 0,
            released_bytes: 0,
            cache_budget,
            events: vec![],
            height_tx,
            height_rx,
            drop_tx,
            population,
            footprint_layers: Default::default(),
            receipt,
        })
    }
    /// Streamer API for generated windows (endless lane 908): adds a demandable
    /// window row (same row schema as the native-host17 manifest: `bounds`
    /// [x0,z0,x1,z1] plus the source inputs the driver validates). Demand,
    /// preparation, LRU, floor and GPU residency then treat it like any other.
    pub fn add_window(&mut self, key: &str, row: Value) -> Result<(), Any> {
        self.add_window_arc(key, Arc::new(row))
    }
    /// loadperf Report 79: keeps the shared `Arc<Value>` admitted by `GeneratedWorld` so
    /// `GeneratedDriver::publish_ranked_deferred` hits the producer-precomputed `(len, hash)` memo
    /// in O(1) via `Arc::ptr_eq`.
    pub fn add_window_arc(&mut self, key: &str, row: Arc<Value>) -> Result<(), Any> {
        if self.rows.contains_key(key) {
            return Err(format!("window {key} already in the catalogue").into());
        }
        let b: Vec<f32> = row["bounds"].as_array().ok_or("bounds")?.iter().map(|x| x.as_f64().unwrap_or(f64::NAN) as f32).collect();
        if b.len() != 4 || !b.iter().all(|x| x.is_finite()) || b[2] <= b[0] || b[3] <= b[1] {
            return Err(format!("window {key}: bounds").into());
        }
        let bounds = [b[0], b[1], b[2], b[3]];
        // Tiles are append-only (classification indices stay valid); a window
        // retired from the generated catalogue and produced again revives its tile.
        match self.tiles.iter().find(|t| t.key == key) {
            Some(t) if t.bounds != bounds => return Err(format!("window {key}: bounds changed on re-admission").into()),
            Some(_) => {}
            None => {
                let tile = Tile { key: key.to_string(), bounds };
                let reusable = super::generated::hybrid_runtime().is_some().then(|| self.tiles.iter_mut()
                    .find(|old| !self.rows.contains_key(&old.key) && !self.prepared.contains_key(&old.key)
                        && !self.desired.contains_key(&old.key) && !self.last_wanted.contains(&old.key))).flatten();
                if let Some(slot) = reusable { *slot = tile; } else { self.tiles.push(tile); }
            }
        }
        self.rows.insert(key.to_string(), row);
        Ok(())
    }
    /// Catalogued tiles (all of them in the pinned mode; retired generated
    /// windows keep their index but are not classified).
    pub fn classify_tiles(&self) -> Vec<([f32; 4], usize)> {
        self.tiles.iter().enumerate().filter(|(_, t)| self.rows.contains_key(&t.key)).map(|(i, t)| (t.bounds, i)).collect()
    }
    pub fn catalogue_bounds(&self) -> Vec<[f32; 4]> {
        self.tiles.iter().filter(|t| self.rows.contains_key(&t.key)).map(|t| t.bounds).collect()
    }
    /// Uncovered footprint area: against the start catalogue in the pinned mode
    /// (unchanged), against the live generated catalogue in the generated mode.
    pub fn uncovered(&self, start_catalogue: &[[f32; 4]], fp: [f32; 4]) -> f32 {
        if self.generated.is_some() {
            // Only the generated corridor (z tiles 0..64) is ever produced; ground
            // outside it is not generated by design (2-D policy UNRESOLVED upstream).
            // A placement plan: only the plan rectangle is generated.
            let c = match d2r_map::generation::world::plan_tiles() {
                Some(t) => [fp[0].max(0.), fp[1].max(0.), fp[2].min((t[0] * 10) as f32), fp[3].min((t[1] * 10) as f32)],
                None => {
                    let z1 = (d2r_map::generation::world::PIECE_TILES * 10) as f32;
                    [fp[0], fp[1].max(0.), fp[2], fp[3].min(z1)]
                }
            };
            // Windows the producer reported outside the map (a placement plan's
            // edge, `WindowOutcome::Outside`) are void by design, not missing ground.
            let mut covered = self.catalogue_bounds();
            if let Some(g) = &self.generated {
                covered.extend(g.unproducible.iter().map(|k| [(k.x * 10) as f32, (k.z * 10) as f32, ((k.x + 16) * 10) as f32, ((k.z + 16) * 10) as f32]));
            }
            if let Some(model) = super::generated::hybrid_runtime() {
                use d2r_map::generation::hybrid::{Cell, PIECE_HD};
                let low = super::generated::hybrid_cell([fp[0], fp[1]]);
                let high = super::generated::hybrid_cell([fp[2], fp[3]]);
                let mut missing = 0.;
                for z in low.0[1]..=high.0[1] {
                    for x in low.0[0]..=high.0[0] {
                        if !model.committed(Cell([x, z])).unwrap_or(false) { continue; }
                        let [a, b, c, d] = [x, z, x + 1, z + 1].map(|v| (v * PIECE_HD) as f32);
                        let clipped = [fp[0].max(a), fp[1].max(b), fp[2].min(c), fp[3].min(d)];
                        if clipped[0] < clipped[2] && clipped[1] < clipped[3] { missing += v::uncovered_area(&covered, clipped); }
                    }
                }
                return missing;
            }
            if c[3] <= c[1] || c[2] <= c[0] { 0. } else { v::uncovered_area(&covered, c) }
        } else {
            v::uncovered_area(start_catalogue, fp)
        }
    }
    /// The ground at the HD point `at` is still to come. Its window is catalogued and neither drawn
    /// (`drawn`: this frame's drawn terrain windows) nor failed; or it is not catalogued yet and the producer can
    /// still supply it (inside the generated ground, not reported outside the map). The floorless residency rule
    /// (`terrain::Floorless`) waits for such ground.
    pub fn onscreen_awaited(&self) -> usize {
        self.generated.as_ref().map_or(0, |g| g.onscreen_awaited.load(std::sync::atomic::Ordering::Relaxed))
    }
    pub fn ground_awaited(&self, at: [f32; 2], drawn: &[String]) -> bool {
        let holds = |b: &[f32; 4]| at[0] >= b[0] && at[0] < b[2] && at[1] >= b[1] && at[1] < b[3];
        match self.tiles.iter().find(|t| self.rows.contains_key(&t.key) && holds(&t.bounds)) {
            Some(t) => !drawn.contains(&t.key) && !self.failed.contains(&t.key),
            // One sample of `uncovered` at the point (its grid step is 4 HD).
            None => self.generated.is_some() && self.uncovered(&[], [at[0] - 2., at[1] - 2., at[0] + 2., at[1] + 2.]) > 0.,
        }
    }
    /// Camera demand for the generated producer (no-op in the pinned mode):
    /// `area` [x0,z0,x1,z1] HD is the ground the classification may reach.
    /// `motion` = (footprint, ground velocity): lookahead order along the flight
    /// direction (`Generated::request_area_moving`).
    /// `onscreen`: arrow B draw test (off-screen footprint corners rank below the swept windows).
    pub fn request_area(&self, area: [f32; 4], motion: Option<([f32; 4], [f32; 2])>, view: Option<super::generated::CameraDemand<'_>>) {
        if let Some(g) = &self.generated {
            g.sync_hybrid_catalogue(self.rows.keys().filter_map(|name| WindowKey::parse(name).ok()));
            let area = match (self.first_frame, self.ramp, self.plan_area) {
                (true, _, _) => area,
                (false, Some((r, _)), Some(p)) => ramp_area(area, r, p),
                _ => self.plan_area.unwrap_or(area),
            };
            g.request_area_moving(area, motion, view, &|k| self.rows.contains_key(k) && !(self.released.contains(k) && self.last_wanted.contains(k) && !self.gpu_only(k)));
        }
    }
    /// Produced rows -> catalogue; then retire far windows above the bound.
    fn pump_generated(&mut self, frame: u64) -> Result<(), Any> {
        let Some(g) = self.generated.as_mut() else { return Ok(()) };
        let produced = g.drain();
        let mut changed = !produced.is_empty();
        for p in produced {
            match p.result {
                // A re-admission the store released again before this drain (the window left the
                // keep set while its production was in flight) holds no payload: it stays released
                // and is produced again (preparing it would fail on absent content).
                Ok(Some((key, _))) if self.released.contains(&key) && self.generated.as_ref().map_or(Ok(false), |g| g.world.is_released(&key)).map_err(|e| e.to_string())? => {
                    println!("906 WINDOW re-admission lost {key} at frame {frame} (released again before the drain)");
                    self.events.push(json!({"frame":frame,"event":"readmission_lost","window":key}));
                }
                Ok(Some((key, row))) if self.released.contains(&key) => {
                    println!("906 WINDOW re-admitted {key} at frame {frame} (produce {:.0} ms, add {:.0} ms)", p.produce_ms, p.add_ms);
                    self.events.push(json!({"frame":frame,"event":"generated_readmitted","window":key,"produce_ms":p.produce_ms,"add_ms":p.add_ms}));
                    self.released.remove(&key);
                    self.readmitted += 1;
                    self.added_at.insert(key.clone(), frame);
                    // bank_template: a delivered or failed window is prepared again only on request_again;
                    // sent after the next demand publish (released windows were not demanded).
                    self.again.insert(key.clone());
                    self.rows.insert(key, row);
                }
                Ok(Some((key, row))) => {
                    println!("906 WINDOW + {key} at frame {frame} (produce {:.0} ms, add {:.0} ms)", p.produce_ms, p.add_ms);
                    self.events.push(json!({"frame":frame,"event":"generated","window":key,"produce_ms":p.produce_ms,"add_ms":p.add_ms,"stages":p.stages}));
                    self.added_at.insert(key.to_string(), frame);
                    self.add_window_arc(&key, row)?;
                }
                Ok(None) => {
                    println!("906 WINDOW unavailable {} at frame {frame}", p.key);
                    self.events.push(json!({"frame":frame,"event":"generated_unavailable","window":p.key.to_string()}))
                }
                Err(e) => {
                    eprintln!("906 frame {frame} generated producer FAILED {}: {e}", p.key);
                    self.events.push(json!({"frame":frame,"event":"generated_failed","window":p.key.to_string(),"error":e}));
                }
            }
        }
        let cap = self.generated.as_ref().map_or(usize::MAX, |g| g.catalogue_cap);
        // Production gate full with demand pending: make room by retiring windows the camera
        // no longer wants (not prepared, desired or classified) outside the production demand
        // area, behind the camera first (908-int3: farthest-first retired the windows produced
        // ahead along the flight, which were then produced again).
        let gated = self.generated.as_ref().is_some_and(|g| g.gated());
        if self.rows.len() > cap || gated {
            let g = self.generated.as_ref().unwrap();
            let hybrid = super::generated::hybrid_runtime().is_some();
            let inflight = g.hybrid_inflight_keys();
            let candidates: Vec<(String, [f32; 4])> = self
                .tiles
                .iter()
                .filter(|t| self.rows.contains_key(&t.key) && !self.prepared.contains_key(&t.key) && !self.desired.contains_key(&t.key) && !self.last_wanted.contains(&t.key))
                .filter(|t| !hybrid || (!self.anchored(&t.key)
                    // Demand ran before this pump. Give a published row one
                    // classification before treating its missing demand as stale.
                    && self.added_at.get(&t.key).is_none_or(|added| *added < frame)
                    && !WindowKey::parse(&t.key).is_ok_and(|key| inflight.contains(&key))
                    && !g.hybrid_handoff_wants_name(&t.key)))
                .map(|t| (t.key.clone(), t.bounds))
                .collect();
            let over = self.rows.len().saturating_sub(cap);
            let unblock_new = gated && self.rows.len() >= cap && super::generated::hybrid_runtime().is_some()
                && g.new_catalogue_admissions(&|key| self.rows.contains_key(key)) > 0;
            let mut far = g.retirement_order(candidates, retire_inside(over, hybrid, retire_in_area()) || unblock_new);
            far.truncate(if over > 0 { over } else if unblock_new { 1 } else { g.queue_len().0 });
            if hybrid && far.is_empty() && self.rows.len() >= cap && frame >= self.hybrid_hold_logged + 60 {
                // A full hybrid catalogue blocks new demand: name what holds each row.
                self.hybrid_hold_logged = frame;
                let holds: Vec<String> = self.rows.keys().map(|k| {
                    let mut why = String::new();
                    for (held, tag) in [(self.prepared.contains_key(k), 'p'), (self.desired.contains_key(k), 'd'),
                        (self.last_wanted.contains(k), 'w'), (self.anchored(k), 'a'),
                        (WindowKey::parse(k).is_ok_and(|key| inflight.contains(&key)), 'i'), (g.hybrid_handoff_wants_name(k), 'h')] {
                        if held { why.push(tag); }
                    }
                    format!("{k}:{why}")
                }).collect();
                println!("906 HYBRID CATALOGUE full frame {frame}: rows {} / {cap}, unblock {unblock_new}, holds {holds:?}", self.rows.len());
            }
            let g = self.generated.as_mut().unwrap();
            for k in far {
                g.world.remove_window(&k)?;
                g.retired += 1;
                self.rows.remove(&k);
                // A retired window leaves the released set too. A stale
                // key made `rows - released` wrap (iter: no overflow check) and closed the production
                // gate for good (cat 10, released 27 at frame 1080: pending 8, nothing produced again).
                self.released.remove(&k);
                if super::generated::hybrid_runtime().is_some() {
                    self.added_at.remove(&k);
                    self.wanted_at.remove(&k);
                    self.ever_prepared.remove(&k);
                }
                self.events.push(json!({"frame":frame,"event":"generated_retired","window":k}));
                // A window that leaves and is produced again shows in the log as - / + pairs.
                if !hybrid { println!("906 WINDOW - {k} at frame {frame} (catalogue {} of {cap})", self.rows.len()); }
                changed = true;
            }
        }
        if let Some(g) = &self.generated {
            // Released windows hold no store payload: they do not count against the production gate
            // (counting them closed the gate with the whole plan catalogued; none was re-produced).
            g.sync_hybrid_catalogue(self.rows.keys().filter_map(|name| WindowKey::parse(name).ok()));
            g.set_held(self.rows.keys().filter(|k| !self.released.contains(*k)).count());
        }
        self.bind_gate(frame);
        if changed {
            self.receipt["generated"]["stats"] = self.generated.as_ref().unwrap().stats();
        }
        if super::generated::hybrid_runtime().is_some() && self.events.len() > 1024 {
            self.events.drain(..self.events.len() - 1024);
        }
        Ok(())
    }
    /// Hand the producer the windows on
    /// their way to the binder and the bind-rate bound (`generated::bind_gate`). The bind count is
    /// `payload_drops` (bank_template P3: every domain of the window bound, CPU payload dropped).
    fn bind_gate(&mut self, frame: u64) {
        // ramp: productions in flight bounded until the near set is bound (lifted at most
        // RAMP_LIFT_SECS after the first frame; start-set windows exempt while priming).
        if let (Some(n), Some(g)) = (super::generated::ramp_producers(), self.generated.as_ref()) {
            if !self.first_frame {
                self.ramp_t0.get_or_insert_with(std::time::Instant::now);
            }
            let lifted = super::generated::NEAR_SET_DONE.load(std::sync::atomic::Ordering::Relaxed) || self.ramp_t0.is_some_and(|t| t.elapsed().as_secs() >= super::generated::RAMP_LIFT_SECS);
            // The headless load sets no priming start set: there the bound starts at the first frame.
            let unprimed = self.first_frame && g.priming.lock().map_or(true, |p| p.is_none());
            // A travel's loading screen is up (the ground at the destination is not resident): every
            // producer thread works, as for the start set while priming. The bound protects shown frames; the
            // loading screen shows none of the world. D2R_TRAVEL_PRODUCERS=0: the bound holds (A/B).
            let travelling = travel_producers() && crate::map_particles::castspawn::travelling();
            let hole = super::scene::hole_fast_upload_on() && self.hole_last;
            g.set_ramp_cap(if lifted || unprimed || travelling || hole { usize::MAX } else { n });
        }
        let (Some((n, floor)), Some(g)) = (super::generated::bind_gate(), self.generated.as_ref()) else { return };
        // Seed windows carry no admission frame: their age counts from the first gate frame.
        let t0 = *self.bind_gate_t0.get_or_insert(frame);
        self.bind_samples.push_back((frame, self.payload_drops));
        while self.bind_samples.len() > 1 && self.bind_samples.front().is_some_and(|s| frame.saturating_sub(s.0) > n) {
            self.bind_samples.pop_front();
        }
        let binds = self.payload_drops - self.bind_samples.front().map_or(self.payload_drops, |s| s.1);
        let hybrid = super::generated::hybrid_runtime().is_some();
        let unbound = self
            .rows
            .keys()
            .filter(|k| {
                let facts = GateFacts {
                    gpu_only: self.gpu_only(k),
                    payload: self.prepared.get(*k).is_some_and(|c| c.prepared.is_some()),
                    store: !self.released.contains(*k),
                    desired: self.desired.contains_key(*k),
                    wanted: self.last_wanted.contains(*k),
                    age: Some(frame.saturating_sub(self.added_at.get(*k).copied().unwrap_or(t0))),
                    frames: n,
                };
                on_way_to_binder(&facts) && (!hybrid || hybrid_heads_to_binder(&facts))
            })
            .count();
        let bind_cap = if super::scene::hole_fast_upload_on() && self.hole_last {
            usize::MAX
        } else {
            super::generated::bind_gate_cap(binds, floor)
        };
        g.set_unbound(unbound, bind_cap);
        if g.bind_gated() {
            self.bind_gated_frames += 1;
        }
    }
    /// One-line streaming state for the run log (memory diagnosis and supply/demand).
    pub fn status(&self) -> String {
        let prepared_gib = self.prepared.values().map(|c| c.bytes).sum::<u64>() as f64 / (1u64 << 30) as f64;
        let g = self.generated.as_ref().map(|g| {
            let (pending, inflight) = g.queue_len();
            let ca = g.compute_alloc();
            format!(" cat {} content {:.2} GiB produced {} admitted {} retired {} pending {pending} inflight {inflight} failed {} supply {} compute alloc/reserved {:.2}/{:.2} GiB{}", self.rows.len(), g.content_bytes() as f64 / (1u64 << 30) as f64, g.produced, g.admitted, g.retired, g.failed.len(), g.supply_rate(), ca.0 as f64 / (1u64 << 30) as f64, ca.1 as f64 / (1u64 << 30) as f64, g.bind_gate_status(self.bind_gated_frames))
        });
        format!("prepared {} ({prepared_gib:.2} GiB) floors {} desired {} evictions {} reprepared {} store released {} (total {}, {:.2} GiB freed, readmitted {}) srccache {}{}", self.prepared.len(), self.floor.fields.len(), self.desired.len(), self.cache_evictions, self.reprepared, self.released.len(), self.released_total, self.released_bytes as f64 / (1u64 << 30) as f64, self.readmitted, d2r_map::generation::window_packets::source_cache_census(), g.unwrap_or_default())
    }
    pub fn p95_prep(&self) -> f32 {
        p95(&self.prep_walls)
    }
    /// AUTHORED: frames a freshly (re-)admitted window is kept from store release (0.5 s at 60 fps:
    /// one demand cycle; uncatalogued windows are kept explicitly. 600 kept the whole startup
    /// production resident: campwalk3101c commit peak 31.78 GiB).
    pub const RELEASE_GRACE_FRAMES: u64 = 30;
    /// Frames a window stays kept from store release
    /// after demand last wanted it. User zip -8 town walk: windows at the edge of the wanted set
    /// (80-64, 64-64, 48-64) were released and re-produced every 80-160 frames (285 re-admissions
    /// in 710 s). 300 = 5 s at 60 fps.
    pub const RELEASE_WANTED_HOLD_FRAMES: u64 = 300;
    /// orbfly B5, AUTHORED host policy: after an F toggle (fly <-> on foot) the windows the left
    /// mode wanted keep their store payloads this many frames (10 s at 60 fps), so toggling back
    /// does not re-produce them. User log zip -8 frame 31216: the toggle fly -> foot released 16
    /// windows (9.13 GiB) at once and the toggle back ~33 frames later produced them again
    /// (0.6-1.0 s produce + 0.3-0.9 s add each). The payloads were already held while that mode
    /// was active, so this delays the release and does not raise the peak.
    pub const MODE_SWITCH_KEEP_FRAMES: u64 = 600;
    /// orbfly B5: the camera mode changed at `frame` (F toggle). The windows the previous mode
    /// wanted (the last demand) are kept from store release for MODE_SWITCH_KEEP_FRAMES.
    pub fn mode_switched(&mut self, frame: u64) {
        self.mode_keep = (self.last_wanted.clone(), frame + Self::MODE_SWITCH_KEEP_FRAMES);
        println!("906 mode switch at frame {frame}: {} windows of the left mode keep their store payloads for {} frames (AUTHORED MODE_SWITCH_KEEP_FRAMES)", self.mode_keep.0.len(), Self::MODE_SWITCH_KEEP_FRAMES);
    }
    /// bank_template P3 (S6): prepared, and its payload was dropped after the last GPU bind.
    /// b5fix / arrow B5 (c): `k` belongs to the anchor (the player/focus 3x3; in fly with
    /// the small fly anchor the player window and the focus window).
    pub fn anchored(&self, k: &str) -> bool {
        let Some(a) = self.anchor else { return false };
        let signed = super::generated::hybrid_runtime().is_some();
        match self.anchor_focus.filter(|_| self.fly_anchor_small) {
            Some(f) => window_of(k, signed).is_some_and(|w| w == window_at(a) || w == window_at(f)),
            None => near_anchor(k, a, signed),
        }
    }
    /// arrow B5 (c): `k` is anchored and GPU anchoring is on (never GPU-evicted).
    pub fn gpu_anchored(&self, k: &str) -> bool {
        self.gpu_anchor && !self.hybrid_gpu_lent(k) && self.anchored(k)
    }
    pub fn hybrid_gpu_lent(&self, key: &str) -> bool {
        self.hybrid_lent_gpu.contains(key)
    }
    pub fn set_hybrid_gpu_loans(&mut self, keys: BTreeSet<String>) {
        self.hybrid_lent_gpu = keys;
    }
    pub fn gpu_only(&self, k: &str) -> bool {
        self.prepared.get(k).is_some_and(|c| c.prepared.is_none())
    }

    /// Drop an old chart row only after GPU and producer ownership have
    /// drained. Driver demand is revoked by the next ordinary publication;
    /// any outstanding preparation results still carry the previous ticket.
    pub fn retire_hybrid_alias(&mut self, key: &str, frame: u64) -> Result<(), Any> {
        if !self.can_retire_hybrid_alias(key) {
            return Ok(());
        }
        if let Some(payload) = self.prepared.remove(key) {
            let _ = self.drop_tx.send(Box::new(payload));
        }
        if self.floor.fields.remove(key).is_some() {
            if !self.footprint_layers.forget(key) {
                super::height_layers::forget_window_layers(key);
            }
        }
        if self.desired.contains_key(key) {
            return Ok(());
        }
        let g = self.generated.as_mut().expect("generated hybrid source");
        g.world.remove_window(key)?;
        g.retired += 1;
        self.rows.remove(key);
        self.released.remove(key);
        self.again.remove(key);
        self.added_at.remove(key);
        self.wanted_at.remove(key);
        self.ever_prepared.remove(key);
        self.events.push(json!({"frame":frame,"event":"hybrid_alias_retired","window":key}));
        Ok(())
    }

    pub fn can_retire_hybrid_alias(&self, key: &str) -> bool {
        !self.last_wanted.contains(key) && !self.anchored(key)
    }

    /// Demand wanted `k` within RELEASE_WANTED_HOLD_FRAMES; for a GPU-only window this
    /// protects the GPU residency (a re-upload needs a re-production).
    pub fn recently_wanted(&self, k: &str, frame: u64) -> bool {
        self.last_wanted.contains(k) || self.wanted_at.get(k).is_some_and(|w| frame.saturating_sub(*w) < Self::RELEASE_WANTED_HOLD_FRAMES)
    }
    /// bank_template P3 (S6): every domain of `k` is bound on the GPU; drop the CPU payload (the
    /// prepared window and the foliage candidate). The entry stays (demand, floors, facts) with
    /// `bytes` 0. Returns the payload bytes the entry accounted, None if it held none.
    pub fn drop_payload(&mut self, k: &str, frame: u64) -> Option<u64> {
        let c = self.prepared.get_mut(k)?;
        let p = c.prepared.take()?;
        let bytes = std::mem::take(&mut c.bytes);
        #[cfg(feature = "map-scene")]
        let foliage = c.foliage.take();
        #[cfg(not(feature = "map-scene"))]
        let foliage = ();
        self.payload_drops += 1;
        self.events.push(json!({"frame":frame,"event":"payload_dropped","window":k,"bytes":bytes}));
        // Released on the dropper thread (the payload may be the last copy: large frees off the frame thread).
        let _ = self.drop_tx.send(Box::new((p, foliage)));
        Some(bytes)
    }
    /// bank_template P3 (S6): a payload-less window must be uploaded again (GPU evicted and retired):
    /// forget the entry; the window is store-released and wanted, so the producer re-produces it
    /// and the re-admission prepares it again (request_again). Returns whether an entry was forgotten.
    pub fn forget_payloadless(&mut self, k: &str, frame: u64) -> bool {
        if !self.gpu_only(k) {
            return false;
        }
        let c = self.prepared.remove(k).unwrap();
        // Store copy still present (not yet released, or D2R_STORE_RELEASE=0): the driver delivered
        // the window already, so it prepares it again only on request_again.
        if !self.released.contains(k) {
            self.again.insert(k.to_string());
        }
        self.payload_reproductions += 1;
        self.events.push(json!({"frame":frame,"event":"payload_reproduce","window":k,"released":self.released.contains(k)}));
        let _ = self.drop_tx.send(Box::new(c));
        true
    }
    /// arrow + bank_template (AUTHORED memory policy): release the store payloads of catalogued
    /// windows that are neither prepared, desired nor wanted (visible / lookahead / ring). The rows
    /// stay catalogued; a released window wanted again is produced and re-admitted (1-1.7 s).
    /// prime ramp: one window per step (AUTHORED).
    pub const RAMP_STEP_HD: f32 = 160.;
    /// prime ramp: at most one step per this many frames (AUTHORED).
    pub const RAMP_MIN_FRAMES: u64 = 30;
    /// prime ramp: starts at the first presented frame when a whole plan is demanded.
    pub fn start_ramp(&mut self, frame: u64) {
        if self.plan_area.is_some() && !std::env::var("D2R_PLAN_RAMP").is_ok_and(|v| v == "0") {
            self.ramp = Some((0., frame));
        }
    }
    /// prime ramp: grows the radius by one window once the current demand has drained
    /// (`drained`: no visible/lookahead window unready, production queue empty) and
    /// RAMP_MIN_FRAMES have passed; ends (whole plan) once the footprint grown by it covers the plan.
    pub fn ramp_step(&mut self, frame: u64, fp: [f32; 4], drained: bool) {
        let (Some((r, at)), Some(p)) = (self.ramp, self.plan_area) else { return };
        if !drained || frame.saturating_sub(at) < Self::RAMP_MIN_FRAMES {
            return;
        }
        let r = r + Self::RAMP_STEP_HD;
        if fp[0] - r <= p[0] && fp[1] - r <= p[1] && fp[2] + r >= p[2] && fp[3] + r >= p[3] {
            println!("906 RAMP done at frame {frame}: radius {r:.0} HD covers the plan, whole plan demanded");
            self.ramp = None;
        } else {
            println!("906 RAMP radius {r:.0} HD at frame {frame}");
            self.ramp = Some((r, frame));
        }
    }
    pub fn release_store(&mut self, frame: u64) -> Result<(), Any> {
        if std::env::var("D2R_STORE_RELEASE").is_ok_and(|v| v == "0") {
            return Ok(());
        }
        // Nothing is store-released before the first presented
        // frame (sweep-g46 released start window 64-0 at frame 1 and produced it again later).
        // Bounded because P1 demands only the start view before it; a first frame that never
        // comes (a stuck visible window) never releases.
        // bank_template primerel (AUTHORED host policy): before the first presented frame a GPU-only
        // window (every domain bound, CPU payload dropped) is still released by the keep rule
        // below: its store copy is the last CPU copy of a window already in VRAM, and holding it
        // through priming parked every start window twice (tagfg-1: store copies of 14 windows,
        // 2.96 GiB, all released at the first presented frame). Every other window keeps the
        // prime hold. D2R_PRIME_GPU_RELEASE=0 keeps the whole hold (A/B).
        let prime_hold = self.first_frame;
        if prime_hold && !prime_gpu_release() {
            return Ok(());
        }
        let Some(g) = self.generated.as_ref() else { return Ok(()) };
        let fast = d2r_map::generation::stream_source::demand_fast_on();
        let keep = |k: &d2r_map::generation::stream_source::WindowKey| {
            let staged = g.hybrid_handoff_wants(*k);
            let mut stack_buf = [0u8; 48];
            let k_owned;
            let k_str: &str = if fast {
                use std::io::Write;
                let mut cur = std::io::Cursor::new(&mut stack_buf[..]);
                if write!(cur, "{}-{}", k.x, k.z).is_ok() {
                    let n = cur.position() as usize;
                    std::str::from_utf8(&stack_buf[..n]).unwrap_or("")
                } else {
                    k_owned = k.to_string();
                    &k_owned
                }
            } else {
                k_owned = k.to_string();
                &k_owned
            };
            if prime_holds(prime_hold, self.gpu_only(k_str)) || (staged && !self.gpu_only(k_str)) {
                return true;
            }
            keep_payload(&KeepFacts {
                catalogued: self.rows.contains_key(k_str),
                released: self.released.contains(k_str),
                again: self.again.contains(k_str),
                prepared: self.prepared.contains_key(k_str),
                gpu_only: self.gpu_only(k_str),
                desired: self.desired.contains_key(k_str),
                wanted: self.last_wanted.contains(k_str),
                mode_kept: frame < self.mode_keep.1 && self.mode_keep.0.contains(k_str) && !crate::wgpu_log::commit_low(), // Keep cut while system commit is low
                // arrow B5 (c): a GPU-anchored GPU-only window keeps its VRAM copy; no store copy.
                anchored: self.anchored(k_str) && !(self.gpu_anchor && self.gpu_only(k_str)),
                added_at: self.added_at.get(k_str).copied(),
                wanted_at: self.wanted_at.get(k_str).copied(),
                frame,
            })
        };
        // perf/bank_template: nothing is freed on the frame thread. The world lock covers only the
        // row edit; the store's copies of the released payloads go to the dropper thread.
        // loadperf Report 80: fast path skips lock when 0 unreleased rows, uses try_lock to
        // never stall behind producer add_window, and releases ContentStore holds in one batch.
        let rel = g.world.release_payloads_deferred_try(&keep, fast).map_err(|e| e.to_string())?;
        let (n, bytes) = (rel.windows.len(), rel.bytes);
        if release_on_frame() {
            drop(rel.snapshots); // test switch: the old path (freed on the frame thread)
        } else if !rel.snapshots.is_empty() {
            let _ = self.drop_tx.send(Box::new(rel.snapshots));
        }
        if n > 0 {
            let fresh: Vec<String> = rel.windows.into_iter().filter(|k| self.rows.contains_key(k) && !self.released.contains(k)).collect();
            for k in &fresh {
                self.events.push(json!({"frame":frame,"event":"store_released","window":k}));
            }
            self.released.extend(fresh);
            self.released_total += n as u64;
            self.released_bytes += bytes;
            println!("906 store release at frame {frame}: {n} windows, {:.2} GiB (released now {})", bytes as f64 / (1u64 << 30) as f64, self.released.len());
        }
        Ok(())
    }
    /// Demands every catalogued start window (the seed) before the first frame, so the
    /// preparation workers validate and prepare them while the scene is still being built. The first frame's own
    /// demand replaces this one.
    pub fn demand_start(&mut self) -> Result<(), Any> {
        let classes: Vec<(usize, Class, u64)> = (0..self.tiles.len()).map(|i| (i, Class::Visible, 0)).collect();
        self.demand(&classes, 0, &|_| false)
    }
    /// LRU refresh/evict (never wanted or GPU-protected windows) and ranked publish on change.
    pub fn demand(&mut self, classes: &[(usize, Class, u64)], frame: u64, protect: &dyn Fn(&str) -> bool) -> Result<(), Any> {
        let wanted: BTreeSet<&str> = classes.iter().map(|c| self.tiles[c.0].key.as_str()).collect();
        for k in &wanted {
            if let Some(c) = self.prepared.get_mut(*k) {
                c.last_used = frame;
            }
        }
        let mut total: u64 = self.prepared.values().map(|c| c.bytes).sum();
        // Outside the hybrid runtime too (D2R_CATALOGUE_SEATS=0: hybrid only, as before). A
        // GPU-only window evicted from the GPU keeps its payload-less entry here until it is wanted again; such
        // entries kept every row of a full catalogue from retiring (see `retire_inside`).
        let mut seats = self.generated.as_ref().filter(|_| super::generated::hybrid_runtime().is_some() || catalogue_seats()).map_or(0, |g| {
            let incoming = g.new_catalogue_admissions(&|key| self.rows.contains_key(key));
            let shortfall = catalogue_vacancies_needed(self.rows.len(), g.catalogue_cap, incoming, 0);
            if shortfall == 0 {
                return 0;
            }
            // A detach leaves its row for pump_generated to retire. During the
            // handoff it already makes room and must count towards the same need.
            let retireable = self.rows.keys().filter(|k| {
                !self.prepared.contains_key(*k) && !wanted.contains(k.as_str()) && !self.anchored(k) && !protect(k)
                    && !g.hybrid_handoff_wants_name(k)
            }).count();
            catalogue_vacancies_needed(self.rows.len(), g.catalogue_cap, incoming, retireable)
        });
        while total > self.cache_budget || seats != 0 {
            let victim = self.prepared.iter().filter_map(|(k, c)| {
                if wanted.contains(k.as_str()) || protect(k) {
                    return None;
                }
                let frees_slot = seats != 0 && self.rows.contains_key(k) && !self.anchored(k)
                    && self.generated.as_ref().is_none_or(|g| !g.hybrid_handoff_wants_name(k))
                    && (c.prepared.is_some() || self.released.contains(k));
                let kind = cache_eviction_kind(c.bytes, total > self.cache_budget, frees_slot)?;
                Some((kind, c.last_used, k, frees_slot))
            }).min_by_key(|(kind, last, _, _)| (*kind, *last));
            let Some((kind, _, vk, frees_slot)) = victim else { break };
            let vk = vk.clone();
            let c = self.prepared.remove(&vk).unwrap();
            total -= c.bytes;
            seats -= usize::from(frees_slot);
            self.floor.fields.remove(&vk);
            if !self.footprint_layers.forget(&vk) {
                super::height_layers::forget_window_layers(&vk); // Its footstep layer map goes with its floor
            }
            let event = kind.event();
            let _ = self.drop_tx.send(Box::new(c));
            self.cache_evictions += 1;
            self.events.push(json!({"frame":frame,"event":event,"window":vk}));
        }
        // Driver demand = wanted classes + retained prepared windows (Safety).
        self.last_wanted = wanted.iter().map(|k| k.to_string()).collect();
        for k in &self.last_wanted {
            self.wanted_at.insert(k.clone(), frame);
        }
        // bank_template P3: a payload-less (GPU-only) window stays demanded after its store release.
        let mut want: Vec<(String, Class, u64, bool)> = classes.iter().filter(|(i, _, _)| self.rows.contains_key(&self.tiles[*i].key) && (!self.released.contains(&self.tiles[*i].key) || self.gpu_only(&self.tiles[*i].key))).map(|(i, c, rk)| (self.tiles[*i].key.clone(), *c, *rk / 250, false)).collect();
        for (k, c) in &self.prepared {
            if !wanted.contains(k.as_str()) {
                want.push((k.clone(), Class::Ring, 1_000_000 + frame.saturating_sub(c.last_used), true));
            }
        }
        // arrow B: demand tier order (off-screen Visible below velocity lookahead); without
        // off-screen ranks this is the former class order (rank is in 250 units here).
        want.sort_by(|x, y| (v::demand_tier(x.1, x.2 * 250), x.2, &x.0).cmp(&(v::demand_tier(y.1, y.2 * 250), y.2, &y.0)));
        want.truncate(if self.generated.is_some() { GENERATED_DEMAND } else { 8 });
        // Generated mode: republish on a change of the demanded set or classes only (908-int3:
        // each publish serialises and hashes every demanded row on the frame thread; a rank-only
        // change re-orders preparation, which the next set change carries).
        let generated = self.generated.is_some();
        // arrow B: in generated mode the signature carries the demand tier, so a window that turns
        // on screen (or leaves it) republishes with its new priority.
        let sig: Vec<_> = want.iter().map(|(k, c, rk, retained)| (k.clone(), *c, if *retained { 0 } else if generated { v::demand_tier(*c, *rk * 250) as u64 } else { *rk })).collect();
        if sig != self.demand_sig {
            self.sequence += 1;
            let req = want
                .iter()
                .map(|(k, c, rk, _)| {
                    let p = match c {
                        Class::Visible if v::demand_tier(*c, *rk * 250) == 2 => Priority::Forecast, // arrow B
                        Class::Visible => Priority::Current,
                        Class::Lookahead => Priority::Forecast,
                        Class::Ring => Priority::Safety,
                    };
                    (RequestedWindow { key: k.clone(), row: self.rows[k].clone(), priority: p }, *rk)
                })
                .collect();
            // perf/bank_template: stale completed windows (payload pins) are freed on the dropper
            // thread, not under the driver lock on the frame thread; a slow publish is an event.
            let t0 = std::time::Instant::now();
            let mut stale = Vec::new();
            self.driver.publish_ranked_deferred(self.sequence, req, &mut stale)?;
            let t_desired = std::time::Instant::now();
            self.desired = self.driver.desired()?.into_iter().map(|(w, _)| (w.key.clone(), w)).collect();
            let desired_ms = t_desired.elapsed().as_secs_f64() * 1e3;
            self.demand_sig = sig;
            let ms = t0.elapsed().as_secs_f64() * 1e3;
            let n_stale = stale.len();
            if release_on_frame() {
                drop(stale); // test switch: the old path (freed on the frame thread)
            } else if n_stale > 0 {
                let _ = self.drop_tx.send(Box::new(stale));
            }
            // stream-row-limit 1210: the catalogued rows a demand references (charged as references, not copies).
            if let Some(t) = self.driver.last_publish_timing() {
                if t.catalogued_bytes >> 20 > self.demand_peak >> 20 {
                    self.demand_peak = t.catalogued_bytes;
                    println!("906 demand frame {frame}: {} demanded rows reference {:.2} MiB of catalogued rows, charged {} bytes against the row bound (new peak)",
                        t.rows, t.catalogued_bytes as f64 / 1048576.0, t.charged_bytes);
                }
            }
            if ms > 2.0 || n_stale > 0 {
                // bank_template pubwait: the split of `ms` (hash before the lock, lock wait, work under it).
                let t = self.driver.last_publish_timing().unwrap_or_default();
                self.events.push(json!({"frame":frame,"event":"demand_publish","ms":ms,"rows":self.desired.len(),"stale_completed":n_stale,
                    "hash_ms":t.hash_ms,"hashed":t.hashed,"lock_wait_ms":t.lock_wait_ms,"locked_ms":t.locked_ms,"authority_ms":t.authority_ms,"run_ms":t.run_ms,"desired_ms":desired_ms,
                    "charged_bytes":t.charged_bytes,"catalogued_bytes":t.catalogued_bytes}));
            }
        }
        if !self.again.is_empty() {
            let ready: Vec<String> = self.again.iter().filter(|k| self.desired.contains_key(*k)).cloned().collect();
            for k in ready {
                self.again.remove(&k);
                if let Err(e) = self.driver.request_again(&k) {
                    // "already preparing": the publish restarted it; nothing to do.
                    self.events.push(json!({"frame":frame,"event":"request_again_skipped","window":k,"error":e.to_string()}));
                }
            }
        }
        Ok(())
    }
    /// Up to `max` source events; newly prepared windows are reported to `on_prepared`.
    pub fn poll(&mut self, frame: u64, max: usize, on_prepared: &mut dyn FnMut(&str, &Window, &RendererPrepared)) -> Result<usize, Any> {
        self.pump_generated(frame)?;
        let mut n = 0;
        for _ in 0..max {
            match self.driver.poll()? {
                Some(Event::Prepared(h)) => {
                    let key = h.window().key.clone();
                    let wall = h.preparation_wall().as_secs_f32();
                    if self.desired.get(&key) == Some(h.window()) && !self.prepared.contains_key(&key) {
                        if std::mem::take(&mut self.prep_seeded) {
                            self.prep_walls.clear();
                        }
                        self.prep_walls.push_back(wall);
                        if self.prep_walls.len() > LATENCY_SAMPLES {
                            self.prep_walls.pop_front();
                        }
                        if !self.ever_prepared.insert(key.clone()) {
                            self.reprepared += 1;
                        }
                        let window = h.window().clone();
                        // A ticket revoked between delivery and this poll (the demand changed) makes
                        // the handoff stale: drop it and ask again, as for an Event::Stale.
                        let src = match h.into_inputs() {
                            Ok(s) => s,
                            Err(e) => {
                                self.events.push(json!({"frame":frame,"event":"stale_handoff","window":key,"error":e.to_string()}));
                                let _ = self.driver.request_again(&key);
                                continue;
                            }
                        };
                        if self.failed.remove(&key) {
                            eprintln!("906 frame {frame} window {key} prepared after its failure; it is drawn again (failed_covered)");
                        }
                        let bytes = src.packet(0)?.logical_bytes() + src.packet(1)?.logical_bytes();
                        if self.first_frame { println!("906 primeline t {:.0} frame {frame}: prepared {key} ({:.0} ms preparation, {} MiB)", crate::world_limits::t_ms(), wall * 1e3, bytes >> 20); } // loadperf timing only
                        self.events.push(json!({"frame":frame,"event":"prepared","window":key,"preparation_ms":wall*1e3}));
                        let _ = self.height_tx.send((window.clone(), src.clone()));
                        on_prepared(&key, &window, &src);
                        self.prepared.insert(
                            key,
                            Cached {
                                window,
                                prepared: Some(src),
                                bytes,
                                last_used: frame,
                                standard: None,
                                grass: None,
                                #[cfg(feature = "map-scene")]
                                foliage: None,
                            },
                        );
                        n += 1;
                    }
                }
                Some(Event::Stale { key }) => self.events.push(json!({"frame":frame,"event":"stale","window":key})),
                Some(Event::Failed { key, error }) => {
                    eprintln!("906 frame {frame} source FAILED {key}: {error}");
                    if failed_covered() && self.failed.insert(key.to_string()) {
                        eprintln!("906 WINDOW FAILED {key}: counted covered, the world opens with a hole there (reason: {error}; D2R_FAILED_WINDOW_COVERED=0: it holds the loading screen as before)");
                    }
                    self.events.push(json!({"frame":frame,"event":"failed","window":key,"error":error.to_string()}));
                }
                None => break,
            }
        }
        while let Ok((window, r, layers, footprint)) = self.height_rx.try_recv() {
            let k = window.key.clone();
            let hybrid = super::generated::hybrid_runtime().is_some();
            let current = self.prepared.get(&k).map(|p| &p.window);
            if (hybrid || current.is_some()) && !hybrid_floor_current(current, &window) {
                self.events.push(json!({"frame":frame,"event":if hybrid { "hybrid_stale_floor" } else { "stale_floor" },"window":k}));
                continue;
            }
            match r {
                Ok(h) if self.prepared.contains_key(&k) => {
                    if let Some(map) = footprint {
                        self.footprint_layers.admit(&k, map);
                    } else {
                        self.footprint_layers.forget(&k);
                    }
                    if let Some(data) = layers { super::height_layers::admit_window_layers(&k, data); }
                    self.events.push(json!({"frame":frame,"event":"floor","window":k,"triangles":h.triangle_count(),"y_range":h.y_range,"bounds":h.bounds}));
                    self.floor.fields.insert(k, h);
                }
                Ok(_) => {
                    if !self.footprint_layers.forget(&k) && layers.is_some() {
                        super::height_layers::forget_window_layers(&k); // Evicted while its floor was read
                    }
                }
                Err(e) => self.events.push(json!({"frame":frame,"event":"floor_failed","window":k,"error":e})),
            }
        }
        Ok(n)
    }
    /// Synchronous escalation: block until `key` is prepared and its floor known.
    pub fn wait_prepared(&mut self, key: &str, frame: u64, timeout: Duration, on_prepared: &mut dyn FnMut(&str, &Window, &RendererPrepared)) -> Result<f64, Any> {
        let t0 = Instant::now();
        while !(self.prepared.contains_key(key) && self.floor.fields.contains_key(key)) {
            if t0.elapsed() > timeout {
                return Err(format!("synchronous escalation: {key} not prepared within {timeout:?}").into());
            }
            if self.poll(frame, 8, on_prepared)? == 0 {
                std::thread::sleep(Duration::from_micros(500));
            }
        }
        Ok(t0.elapsed().as_secs_f64())
    }
    pub fn shutdown(mut self) -> Result<(), Any> {
        self.population.cancel();
        let driver = self.driver.shutdown();
        let generated = self.generated.map_or(Ok(()), Generated::shutdown_checked);
        let population = self.population.finish();
        // Destroy unconsumed per-window completions and retract only this source's published maps.
        drop(self.height_rx);
        drop(self.footprint_layers);
        super::scene_workers::outcomes([driver.map_err(|e| e.to_string()), generated, population]).map_err(Into::into)
    }
    /// BRIDGE producer over the pinned native-host17 windows (see generated.rs).
    pub fn pinned_bridge(root: &Path) -> Result<(Producer, Vec<WindowKey>), Any> {
        generated::pinned_bridge(root, OWNER, OWNER_SHA, &EXTRA_ROWS)
    }
}
fn hybrid_floor_current(current: Option<&Window>, completed: &Window) -> bool {
    current == Some(completed)
}
pub fn p95(v: &VecDeque<f32>) -> f32 {
    let mut x: Vec<f32> = v.iter().copied().collect();
    if x.is_empty() {
        return 0.;
    }
    x.sort_by(|a, b| a.total_cmp(b));
    x[((x.len() as f32 * 0.95).ceil() as usize).saturating_sub(1).min(x.len() - 1)]
}

/// The facts [`keep_payload`] decides on, for one catalogued window at one frame.
#[derive(Clone, Copy, Default)]
struct KeepFacts {
    catalogued: bool,
    released: bool,
    again: bool,
    prepared: bool,
    /// bank_template P3: prepared, but the payload was dropped after the last GPU bind.
    gpu_only: bool,
    desired: bool,
    wanted: bool,
    /// orbfly B5: wanted by the camera mode left within MODE_SWITCH_KEEP_FRAMES.
    mode_kept: bool,
    /// The window under the player/focus or one of its 8 neighbours.
    anchored: bool,
    added_at: Option<u64>,
    wanted_at: Option<u64>,
    frame: u64,
}

/// Store-release keep rule (the policy itself is AUTHORED, see [`Source::release_store`]).
/// - Not catalogued yet: the world added the window but pump_generated has not drained it
///   (producer race).
/// - Released in the viewer's view: either already released in the world (then
///   `release_payloads` skips it anyway) or RE-ADMITTED in the world while its drain is pending.
///   Releasing it then dropped the fresh payload and the drain re-admitted a window without
///   content: "generated content absent" (final-walk-22 frames 3005/3012 for 48-80 and 64-80,
///   4953 for 48-0 and 64-0).
/// - Otherwise kept while re-requested, prepared, desired, wanted, within the grace frames after
///   admission, or within RELEASE_WANTED_HOLD_FRAMES after demand last wanted it.
/// - Kept while wanted by the camera mode left within MODE_SWITCH_KEEP_FRAMES (orbfly B5) or at
///   or next to the player, also when GPU-only: the store copy is then the last CPU
///   copy of a window the player stands on or returns to (merge of prime and bank_template P3).
/// - bank_template P3 (S6): a GPU-only window (payload dropped after its last bind) is not kept for
///   being prepared, desired, wanted or recent: the store copy is the last CPU copy. Its GPU
///   residency is protected instead (scene idle eviction, `Source::recently_wanted`).
fn keep_payload(f: &KeepFacts) -> bool {
    if !f.catalogued || f.released || f.again || f.mode_kept || f.anchored {
        return true;
    }
    !f.gpu_only && (f.prepared || f.desired || f.wanted || f.added_at.is_some_and(|a| f.frame.saturating_sub(a) < Source::RELEASE_GRACE_FRAMES) || f.wanted_at.is_some_and(|w| f.frame.saturating_sub(w) < Source::RELEASE_WANTED_HOLD_FRAMES))
}

/// prime ramp: the camera demand grown by `r` HD, clipped to the plan; the camera demand
/// itself when it lies outside the plan.
fn ramp_area(area: [f32; 4], r: f32, p: [f32; 4]) -> [f32; 4] {
    let a = [(area[0] - r).max(p[0]), (area[1] - r).max(p[1]), (area[2] + r).min(p[2]), (area[3] + r).min(p[3])];
    if a[2] <= a[0] || a[3] <= a[1] { area } else { a }
}

/// Window key "x-z" (16-tile window origin in tiles) at or next to the window holding
/// the anchor point (HD; 10 HD per tile). Unparsable keys are not anchored.
fn near_anchor(key: &str, a: [f32; 2], signed: bool) -> bool {
    const W: i64 = 16;
    let Some((x, z)) = window_of(key, signed) else { return false };
    let (ax, az) = window_at(a);
    (x - ax).abs() <= W && (z - az).abs() <= W
}

/// Window key "x-z" as tile origins; None when unparsable.
fn window_of(key: &str, signed: bool) -> Option<(i64, i64)> {
    if signed {
        return WindowKey::parse(key).ok().map(|key| (key.x, key.z));
    }
    key.split_once('-').and_then(|(x, z)| Some((x.parse::<i64>().ok()?, z.parse::<i64>().ok()?)))
}

/// Origin (tiles) of the 16-tile window holding the HD point `a` (10 HD per tile).
fn window_at(a: [f32; 2]) -> (i64, i64) {
    const W: i64 = 16;
    (((a[0] / 10.).floor() as i64).div_euclid(W) * W, ((a[1] / 10.).floor() as i64).div_euclid(W) * W)
}

/// A catalogue above its bound (`over` rows) also retires windows INSIDE the production demand area.
/// The hybrid runtime only (its production waits for a catalogue seat, so the retired window is not produced again).
/// Outside it the producer makes every uncatalogued window of that area, so a window retired there was produced
/// again at once: run r29 barbDt (Cold Plains waypoint arrival, catalogue 40 of 40, every other row prepared or
/// wanted) produced 192-48 and 144-80 24 times each, every 0.35 s, and retired each in the frame that added it.
/// There the catalogue stays above its bound by the unwanted windows of the area until they leave it; the production
/// gate bounds the rows that hold a payload. `in_area`: `D2R_RETIRE_IN_AREA=1`, the former rule (A/B).
fn retire_inside(over: usize, hybrid: bool, in_area: bool) -> bool {
    over > 0 && (hybrid || in_area)
}

fn retire_in_area() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_RETIRE_IN_AREA").is_ok_and(|v| v.trim() == "1"))
}

/// The travel's loading screen ended with the ground under the hero drawn
/// while windows on screen around it were not in the catalogue yet (only catalogued windows count as missing on
/// screen); they were produced during the next second and bound 40 to 90 frames later. While a travel's loading
/// screen is up, resident ground also needs every on-screen window of the demand to have arrived in the catalogue;
/// from there the on-screen hole count holds the screen until it is bound. `D2R_TRAVEL_ONSCREEN=0`: off.
/// AUTHORED host policy.
pub fn travel_resident(resident: bool, travelling: bool, onscreen_awaited: usize) -> bool {
    resident && !(travelling && onscreen_awaited > 0)
}
pub fn travel_onscreen() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_TRAVEL_ONSCREEN").map_or(true, |v| v.trim() != "0"))
}

fn travel_producers() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_TRAVEL_PRODUCERS").map_or(true, |v| v.trim() != "0"))
}

fn catalogue_seats() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CATALOGUE_SEATS").map_or(true, |v| v.trim() != "0"))
}

fn catalogue_vacancies_needed(rows: usize, cap: usize, incoming: usize, retireable: usize) -> usize {
    rows.saturating_add(incoming).saturating_sub(cap).saturating_sub(retireable)
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum CacheEviction {
    Bytes,
    CompactSlot,
    PayloadSlot,
}

impl CacheEviction {
    fn event(self) -> &'static str {
        match self {
            Self::Bytes => "prepared_cache_evict",
            Self::CompactSlot => "prepared_catalogue_evict",
            Self::PayloadSlot => "prepared_catalogue_payload_evict",
        }
    }
}

fn cache_eviction_kind(bytes: u64, over_bytes: bool, frees_slot: bool) -> Option<CacheEviction> {
    if over_bytes && bytes > 0 {
        Some(CacheEviction::Bytes)
    } else if frees_slot {
        Some(if bytes == 0 { CacheEviction::CompactSlot } else { CacheEviction::PayloadSlot })
    } else {
        None
    }
}

#[cfg(test)]
mod keep_tests {
    use super::*;

    /// Above its bound the catalogue retires windows inside the production demand area in the hybrid
    /// runtime only (or with the A/B switch); at or below the bound never.
    #[test]
    fn a_full_catalogue_keeps_the_windows_of_the_demand_area_outside_hybrid() {
        assert!(!retire_inside(1, false, false));
        assert!(retire_inside(1, true, false));
        assert!(retire_inside(1, false, true));
        assert!(!retire_inside(0, true, true));
    }

    #[test]
    fn live_handoff_drops_late_floor_for_reused_local_key() {
        let outgoing = Window { key: "-272-16".into(), content: [1; 32] };
        let incoming = Window { key: outgoing.key.clone(), content: [2; 32] };
        assert!(!hybrid_floor_current(None, &outgoing));
        assert!(!hybrid_floor_current(Some(&incoming), &outgoing));
        assert!(hybrid_floor_current(Some(&incoming), &incoming));
    }

    #[test]
    fn live_handoff_source_anchors_all_signed_local_keys() {
        for (key, centre) in [("32-16", [335., 173.]), ("-32-16", [-305., 173.]),
            ("32--16", [335., -147.]), ("-32--16", [-305., -147.])] {
            assert!(near_anchor(key, centre, true), "{key}");
            assert!(!near_anchor(key, [centre[0] + 400., centre[1]], true), "{key}");
        }
    }

    #[test]
    fn one_new_slot_preserves_five_other_prepared_payloads() {
        let mut available = [true; 6];
        let mut retireable = 0;
        for _ in 0..8 {
            let mut need = catalogue_vacancies_needed(22, 22, 1, retireable);
            for row in &mut available {
                if *row && cache_eviction_kind(2048, false, need != 0).is_some() {
                    *row = false;
                    need -= 1;
                    retireable += 1;
                }
            }
            assert_eq!(need, 0);
        }
        assert_eq!(retireable, 1, "the detached row awaits actual retirement");
        assert_eq!(available.into_iter().filter(|p| *p).count(), 5);
        assert_eq!(catalogue_vacancies_needed(22, 22, 0, 0), 0, "new row has arrived");
        assert_eq!(catalogue_vacancies_needed(21, 22, 1, 0), 0, "open slot suffices");
    }

    #[test]
    fn ordinary_byte_victim_can_supply_the_same_slot_as_a_compact_candidate() {
        let need = catalogue_vacancies_needed(22, 22, 1, 0);
        let byte = cache_eviction_kind(2048, true, need != 0).unwrap();
        let compact = cache_eviction_kind(0, true, need != 0).unwrap();
        assert_eq!(byte, CacheEviction::Bytes);
        assert_eq!(compact, CacheEviction::CompactSlot);
        assert!(byte < compact, "credit the ordinary byte eviction first");
        assert_eq!(cache_eviction_kind(0, false, need.saturating_sub(1) != 0), None);
        assert_eq!(cache_eviction_kind(2048, false, false), None, "idle at cap");
    }

    /// prime ramp: the camera demand grown by r and clipped to the plan.
    #[test]
    fn prime_ramp_area_clips_to_the_plan() {
        let p = [0., 0., 960., 960.];
        assert_eq!(ramp_area([400., 400., 560., 560.], 160., p), [240., 240., 720., 720.]);
        assert_eq!(ramp_area([400., 400., 560., 560.], 1000., p), p);
        assert_eq!(ramp_area([2000., 0., 2100., 100.], 160., p), [2000., 0., 2100., 100.]);
    }
    /// arrow B5 (c): the small fly anchor is the player window plus the focus window.
    #[test]
    fn arrow_small_fly_anchor_is_player_and_focus_window() {
        assert_eq!(window_at([665., 245.]), (64, 16));
        assert_eq!(window_at([-5., 3.]), (-16, 0));
        assert_eq!(window_of("64-16", false), Some((64, 16)));
        assert_eq!(window_of("-16-0", false), None, "ordinary corridor ignores negative X");
    }
    /// The player at [665, 245] HD stands in window 64-16 (tiles 64..80, 16..32); that
    /// window and its 8 neighbours are anchored, windows two steps away are not.
    #[test]
    fn b5fix_anchor_keeps_the_player_window_and_neighbours() {
        let p = [665., 245.];
        for k in ["64-16", "48-0", "48-16", "48-32", "64-0", "64-32", "80-0", "80-16", "80-32"] {
            assert!(near_anchor(k, p, false), "{k}");
        }
        for k in ["32-16", "96-16", "64-48", "48-48", "x-16", "64"] {
            assert!(!near_anchor(k, p, false), "{k}");
        }
        // Outside the plan (x < 0): the anchor window is -16-0; 0-0 is its neighbour, 16-0 is not.
        assert!(near_anchor("0-0", [-5., 3.], false) && !near_anchor("16-0", [-5., 3.], false));
    }

    /// A window the viewer still holds as released but whose re-production the world
    /// has already admitted (drain pending) keeps its payload, even when it is not wanted at that
    /// frame (the camera turned while the production was in flight).
    #[test]
    fn readmission_in_flight_keeps_its_payload() {
        let f = KeepFacts { catalogued: true, released: true, frame: 3003, added_at: Some(533), ..Default::default() };
        assert!(keep_payload(&f));
    }

    /// The rule still releases an idle catalogued window past its grace frames, and keeps it within
    /// them or while it is prepared, desired, wanted or re-requested.
    #[test]
    fn idle_windows_release_after_grace_only() {
        let idle = KeepFacts { catalogued: true, frame: 600, added_at: Some(503), ..Default::default() };
        assert!(!keep_payload(&idle));
        assert!(keep_payload(&KeepFacts { frame: 503 + Source::RELEASE_GRACE_FRAMES - 1, ..idle }));
        assert!(!keep_payload(&KeepFacts { frame: 503 + Source::RELEASE_GRACE_FRAMES, ..idle }));
        for k in [
            KeepFacts { prepared: true, ..idle },
            KeepFacts { desired: true, ..idle },
            KeepFacts { wanted: true, ..idle },
            KeepFacts { again: true, ..idle },
            KeepFacts { mode_kept: true, ..idle },
            KeepFacts { anchored: true, ..idle },
            KeepFacts { catalogued: false, ..idle },
        ] {
            assert!(keep_payload(&k));
        }
    }

    /// A window demand wanted recently is kept for RELEASE_WANTED_HOLD_FRAMES, then released.
    #[test]
    fn recently_wanted_windows_are_held() {
        let idle = KeepFacts { catalogued: true, frame: 2000, added_at: Some(10), ..Default::default() };
        assert!(!keep_payload(&idle));
        assert!(keep_payload(&KeepFacts { wanted_at: Some(2000 - Source::RELEASE_WANTED_HOLD_FRAMES + 1), ..idle }));
        assert!(!keep_payload(&KeepFacts { wanted_at: Some(2000 - Source::RELEASE_WANTED_HOLD_FRAMES), ..idle }));
    }

    /// bank_template primerel: priming holds every store copy except a GPU-only window's.
    #[test]
    fn bindgate_counts_windows_on_their_way_to_the_binder() {
        let n = 240;
        let fresh = GateFacts { store: true, age: Some(0), frames: n, ..Default::default() };
        assert!(on_way_to_binder(&fresh), "a fresh catalogued window counts");
        assert!(!on_way_to_binder(&GateFacts { age: Some(Source::RELEASE_GRACE_FRAMES), ..fresh }), "parked: not prepared, desired or wanted after the grace");
        assert!(on_way_to_binder(&GateFacts { age: Some(100), desired: true, ..fresh }));
        assert!(on_way_to_binder(&GateFacts { age: Some(100), wanted: true, ..fresh }));
        assert!(on_way_to_binder(&GateFacts { age: Some(100), store: false, payload: true, ..fresh }), "store released at upload, payload still alive");
        assert!(!on_way_to_binder(&GateFacts { gpu_only: true, desired: true, ..fresh }), "bound");
        assert!(!on_way_to_binder(&GateFacts { store: false, desired: true, ..fresh }), "no CPU copy");
        assert!(!on_way_to_binder(&GateFacts { age: Some(super::super::generated::BIND_GATE_STUCK * n), desired: true, ..fresh }), "stuck windows stop counting");
        assert!(!on_way_to_binder(&GateFacts { age: None, desired: true, ..fresh }));
        assert_eq!(super::super::generated::bind_gate_cap(0, 4), 4);
        assert_eq!(super::super::generated::bind_gate_cap(9, 4), 9);
    }
    #[test]
    fn live_handoff_bindgate_skips_rows_the_walking_view_left() {
        let grace = Source::RELEASE_GRACE_FRAMES;
        // Start support produced at the walk start, now behind the view.
        let behind = GateFacts { payload: true, store: true, desired: true, age: Some(grace + 300), frames: 240, ..Default::default() };
        assert!(on_way_to_binder(&behind), "the shared rule still counts it");
        assert!(!hybrid_heads_to_binder(&behind), "a payload no view wants does not hold the forecast");
        assert!(hybrid_heads_to_binder(&GateFacts { wanted: true, ..behind }), "a wanted upload still counts");
        assert!(hybrid_heads_to_binder(&GateFacts { age: Some(grace - 1), ..behind }), "a fresh admission keeps its grace");
    }
    #[test]
    fn primerel_holds_every_window_but_gpu_only_ones_during_priming() {
        assert!(prime_holds(true, false), "priming: a window not yet in VRAM keeps its store copy");
        assert!(!prime_holds(true, true), "priming: a GPU-only window goes on to the keep rule");
        assert!(!prime_holds(false, false) && !prime_holds(false, true), "after the first frame: keep rule only");
        // A GPU-only window next to the player still keeps its store copy (keep rule, anchored).
        let anchored = KeepFacts { catalogued: true, prepared: true, gpu_only: true, anchored: true, frame: 10, ..Default::default() };
        assert!(keep_payload(&anchored));
        assert!(!keep_payload(&KeepFacts { anchored: false, ..anchored }));
    }

    /// bank_template P3 (S6): a GPU-only window (payload dropped after its last bind) is released from
    /// the store even while prepared, desired, wanted, fresh or recently wanted; re-requested,
    /// released or uncatalogued windows keep the former rule.
    #[test]
    fn gpu_only_windows_release_their_store_copy() {
        let busy = KeepFacts { catalogued: true, prepared: true, desired: true, wanted: true, frame: 600, added_at: Some(599), wanted_at: Some(600), ..Default::default() };
        assert!(keep_payload(&busy));
        assert!(!keep_payload(&KeepFacts { gpu_only: true, ..busy }));
        for k in [KeepFacts { again: true, ..busy }, KeepFacts { released: true, ..busy }, KeepFacts { catalogued: false, ..busy }] {
            assert!(keep_payload(&KeepFacts { gpu_only: true, ..k }));
        }
    }
}

/// bank_template primerel: during priming (`prime_hold`) only a GPU-only window goes on to the keep rule.
/// What the gate counts of one catalogued window.
#[derive(Clone, Copy, Default)]
struct GateFacts {
    gpu_only: bool,
    /// Prepared CPU payload alive.
    payload: bool,
    /// Store copy held (not released).
    store: bool,
    desired: bool,
    wanted: bool,
    /// Frames since the (re-)admission.
    age: Option<u64>,
    /// Gate window (frames).
    frames: u64,
}
/// A window is on its way to the binder while it holds a CPU copy (store
/// copy or prepared payload), is not bound (GPU-only), and is prepared, desired, wanted or fresh
/// (within RELEASE_GRACE_FRAMES of its admission). Parked windows (kept by the release hysteresis
/// only) are the store rule's (bank_template); a window unbound BIND_GATE_STUCK gate windows after its
/// admission no longer counts.
fn on_way_to_binder(f: &GateFacts) -> bool {
    let Some(age) = f.age else { return false };
    if f.gpu_only || !(f.payload || f.store) || age >= super::generated::BIND_GATE_STUCK * f.frames {
        return false;
    }
    f.payload || f.desired || f.wanted || age < Source::RELEASE_GRACE_FRAMES
}
/// A walking view leaves rows behind that it no longer
/// classifies. Their retained CPU payload and Safety demand never reach the binder,
/// so after the admission grace they stop holding production for the forecast.
fn hybrid_heads_to_binder(f: &GateFacts) -> bool {
    f.wanted || f.age.is_some_and(|age| age < Source::RELEASE_GRACE_FRAMES)
}
fn prime_holds(prime_hold: bool, gpu_only: bool) -> bool {
    prime_hold && !gpu_only
}

/// bank_template primerel: GPU-only windows are store-released during priming too (default ON;
/// `D2R_PRIME_GPU_RELEASE=0` keeps the whole prime hold).
fn prime_gpu_release() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("D2R_PRIME_GPU_RELEASE").is_ok_and(|v| v == "0");
        println!("906 primerel: GPU-only windows store-released during priming {}", if on { "ON (D2R_PRIME_GPU_RELEASE=0 off)" } else { "OFF (D2R_PRIME_GPU_RELEASE=0)" });
        on
    })
}

/// perf/bank_template TEST switch: `D2R_RELEASE_ON_FRAME=1` frees released store payloads and stale
/// completed windows on the frame thread (the path before relfree), for a same-exe A/B.
fn release_on_frame() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_RELEASE_ON_FRAME").is_ok_and(|v| v == "1"))
}

/// prep W5: a generated source whose seed windows are still produced on their thread.
pub struct PendingSource {
    started: Instant,
    g: Generated,
    job: SeedJob,
    pub keys: Vec<WindowKey>,
    descriptor: Value,
    producer_name: String,
    workers: usize,
    producers: usize,
    cache_budget: u64,
}
impl PendingSource {
    /// Region of the seed windows (union of their bounds), as `region` of the finished source.
    pub fn region(&self) -> [f32; 4] {
        self.keys.iter().map(Source::window_bounds).fold([f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY], |b, t| [b[0].min(t[0]), b[1].min(t[1]), b[2].max(t[2]), b[3].max(t[3])])
    }
    pub fn key_strings(&self) -> Vec<String> {
        self.keys.iter().map(|k| k.to_string()).collect()
    }
    /// Joins the seed thread (`waited_ms`: what the caller paid) and admits the windows.
    pub fn finish(self) -> Result<Source, Any> {
        let t = Instant::now();
        let at = ms(self.started.elapsed());
        let keys = self.key_strings();
        let results = match self.job.join() {
            Ok(rows) => rows,
            Err(_) => return Err(super::scene_workers::failed("seed windows thread panic", self.g.shutdown_checked()).into()),
        };
        let waited = ms(t.elapsed());
        super::generated::lap("seed: windows joined (W5)");
        let mut g = self.g;
        let rows = match g.admit_seed(results) {
            Ok(value) => value,
            Err(e) => return Err(super::scene_workers::failed(e, g.shutdown_checked()).into()),
        };
        super::generated::lap("seed: windows produced and admitted");
        let overlap = json!({"label":"prep W5: map ready does not wait for the seed windows (D2R_SEED_OVERLAP=0: off)","joined_at_ms":at,"waited_ms":waited,
            "scene_keys":keys,"rows":rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>()});
        let s = Source::finish_generated(self.started, g, rows, &self.descriptor, &self.producer_name, self.workers, self.producers, self.cache_budget, overlap)?;
        let empty_unproducible = BTreeSet::new();
        let unproducible = s.generated.as_ref().map_or(&empty_unproducible, |g| &g.unproducible);
        for warning in seed_tile_mismatch_warnings(&self.keys, &s.tiles, unproducible) {
            eprintln!("{warning}");
        }
        println!("906 START W5: seed windows joined {at:.0} ms after the seed start, waited {waited:.0} ms (after Scene::new)");
        // loadperf build 15 (timing only): where the texture payload hashes of this process were computed so far.
        let ([hashed, memo], ahead, texcache) = (
            d2r_map::generation::stream_source::payload_sha_memo_stats(),
            d2r_map::generation::stream_source::payload_sha_ahead_bytes(),
            d2r_map::generation::stream_source::payload_sha_tex_cache_bytes(),
        );
        println!("906 START payload hashes: {:.0} MiB hashed ({:.0} MiB of them at the file load, ahead of the split), {:.0} MiB taken from the memo ({:.0} MiB from texsha cache; D2R_TEX_SHA_CACHE=0 off; D2R_PAYLOAD_SHA_AHEAD=0: hashed by the split)", hashed as f64 / 1048576., ahead as f64 / 1048576., memo as f64 / 1048576., texcache as f64 / 1048576.);
        Ok(s)
    }
}

/// bug 2: a window whose preparation failed counts as covered, so a
/// failure never holds the loading screen forever (the world opens with a hole there; logged with the window and the
/// reason). `D2R_FAILED_WINDOW_COVERED=0`: the failed window stays missing (former behaviour).
pub fn failed_covered() -> bool {
    failed_covered_for(std::env::var("D2R_FAILED_WINDOW_COVERED").ok().as_deref())
}

fn failed_covered_for(value: Option<&str>) -> bool {
    !value.is_some_and(|v| v.trim() == "0")
}

fn seed_tile_mismatch_warnings(
    keys: &[WindowKey],
    tiles: &[Tile],
    unproducible: &BTreeSet<WindowKey>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let expected: BTreeMap<String, WindowKey> = keys.iter().map(|&k| (k.to_string(), k)).collect();
    let mut matched = BTreeSet::new();
    for tile in tiles {
        match expected.get(&tile.key) {
            Some(&k) => {
                matched.insert(k);
                let bounds = Source::window_bounds(&k);
                if tile.bounds != bounds {
                    warnings.push(format!(
                        "906 W5 WARNING: seed key {k} bounds {bounds:?} != tile {} {:?}",
                        tile.key, tile.bounds
                    ));
                }
            }
            None => {
                warnings.push(format!(
                    "906 W5 WARNING: unexpected admitted tile {} {:?}",
                    tile.key, tile.bounds
                ));
            }
        }
    }
    let outside = expected.values().filter(|k| unproducible.contains(k)).count();
    let missing = expected
        .values()
        .filter(|k| !matched.contains(k) && !unproducible.contains(k))
        .count();
    if missing > 0 {
        warnings.push(format!(
            "906 W5 WARNING: {} seed keys ({} missing, {} outside), {} windows admitted (the scene was built for the keys)",
            expected.len(),
            missing,
            outside,
            tiles.len()
        ));
    }
    warnings
}

#[cfg(test)]
mod failed_covered_tests {
    use super::*;

    #[test]
    fn a_failed_window_counts_as_covered_by_default() {
        assert!(super::failed_covered_for(None));
        assert!(super::failed_covered_for(Some("1")));
        assert!(!super::failed_covered_for(Some(" 0")));
    }

    #[test]
    fn outside_seed_key_does_not_shift_remaining_admitted_tiles() {
        let k_outside = WindowKey { x: 400, z: 176 };
        let k_a = WindowKey { x: 400, z: 192 };
        let k_b = WindowKey { x: 416, z: 176 };
        let keys = vec![k_outside, k_a, k_b];
        let tiles = vec![
            Tile { key: k_a.to_string(), bounds: Source::window_bounds(&k_a) },
            Tile { key: k_b.to_string(), bounds: Source::window_bounds(&k_b) },
        ];
        let unproducible = BTreeSet::from([k_outside]);

        assert!(seed_tile_mismatch_warnings(&keys, &tiles, &unproducible).is_empty());

        let bad_tiles = vec![
            Tile { key: k_a.to_string(), bounds: Source::window_bounds(&k_a) },
            Tile { key: k_b.to_string(), bounds: [0.0, 0.0, 1.0, 1.0] },
        ];
        let warnings = seed_tile_mismatch_warnings(&keys, &bad_tiles, &unproducible);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("416-176"));

        let missing_warnings = seed_tile_mismatch_warnings(&keys, &tiles, &BTreeSet::new());
        assert_eq!(missing_warnings.len(), 1);
        assert!(missing_warnings[0].contains("1 missing"));
    }
}
