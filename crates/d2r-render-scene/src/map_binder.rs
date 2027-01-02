//! 900 (CPU frame pacing): background binder and deferred dropper for the
//! streamed traversal's per-window domain GPU state.
//!
//! Binding a window's Standard props (bind groups per draw, views, root-0
//! buffer), its shadow casters and its Foliage23 draws took 25-140 ms on the
//! frame thread (m3c-dx12-3: foliage bind 25-57 ms during traversal, 138 ms
//! before it). The binds use only the device, the queue, immutable pipelines
//! and a lease on the resident upload, so they run here; the same functions
//! also record each window's render bundles. The frame thread only submits a
//! job and later inserts the finished window (if the window is still bound).
//!
//! Dropping an evicted window's domain state destroys its GPU objects
//! synchronously when no in-flight submission uses them (idle windows), which
//! cost 25-90 ms of frame-thread time per eviction; [`Dropper`] releases them
//! on a normal-priority thread instead.
//!
//! Nothing here changes what is drawn: the bound objects are the ones the
//! frame thread created before, built by the same functions.
use crate::map_alpha_threshold::{AlphaThresholdPipelines, AlphaThresholdWindow};
use crate::map_bind_input::{AlphaThresholdBindInput, CasterBindInput, StandardBindInput};
use crate::map_shadows::{CasterPipeline, CasterWindow};
use crate::map_standard::{StandardPipeline, StandardSourceFacts, StandardWindow};
use crate::map_streaming_gpu::{DeviceHealth, UploadedWindow};
use d2r_map::renderer_prep::RendererPrepared;
use d2r_map::streaming::Window;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::host_jobs::upload_epoch::{RETIRE_LIMIT, poll_until_with_waited};

/// Kept by the constructor as well as each worker owner so partial construction reports its joins.
#[derive(Clone, Default)]
pub struct WorkerFailures(Arc<Mutex<Vec<String>>>);

impl WorkerFailures {
    pub fn record(&self, cause: String) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(cause);
    }

    pub fn join(&self, worker: std::thread::JoinHandle<()>) {
        let name = worker.thread().name().unwrap_or("render worker").to_owned();
        if worker.join().is_err() { self.record(format!("{name} panicked")); }
    }

    pub fn result(&self) -> Result<(), String> {
        let failures = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if failures.is_empty() { Ok(()) } else { Err(failures.join("; ")) }
    }
}

pub fn wake_collector(work: impl FnOnce(), wake: impl FnOnce()) {
    if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)) {
        wake();
        std::panic::resume_unwind(panic);
    }
}

/// Device objects every bind job uses.
pub struct BinderKit {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub standard: Arc<StandardPipeline>,
    pub casters: Arc<CasterPipeline>,
    /// Some = the Standard windows bind through the prop shadow receiver
    /// (`crate::prop_receiver`; off: `D2R_PROP_RECEIVER=0`). The AlphaThreshold draws keep `standard`.
    pub receiver: Option<Arc<crate::prop_receiver::PropReceiver>>,
}

pub enum BindJob {
    /// Standard props (own-bank windows with a render bundle) + shadow casters.
    Standard { key: String, window: Window, source: RendererPrepared, uploaded: UploadedWindow, facts: Arc<StandardSourceFacts>, bounds: Option<Arc<Vec<[[f32; 3]; 2]>>> },
    /// parts B1.0: Standard props + shadow casters (+ AlphaThreshold draws when the binder has
    /// their pipelines and `alpha` is given) from prepared bind inputs, whatever their route (B1.2:
    /// instance lists and the GPU asset cache). The casters bind the Standard input's ranges.
    /// `bounds` (caster AABBs of `standard.facts.models`) are required: no packet to derive them
    /// from. Delivered as [`BindDone::Standard`] (AlphaThreshold through [`Binder::take_alpha`]).
    StandardInput { key: String, standard: Arc<StandardBindInput>, alpha: Option<Arc<AlphaThresholdBindInput>>, bounds: Arc<Vec<[[f32; 3]; 2]>> },
    /// parts B1.2a: as [`Self::Standard`] (same fields, so a viewer switches routes at one
    /// submit), with the Standard rows' vertices, indices and model images resolved here (binder
    /// worker) from `models` ([`crate::map_instances::InstanceModels::rows`] +
    /// [`StandardBindInput::with_assets`]); bank and common images stay the packet's. The window
    /// waits for every asset (loads run on this thread): no per-draw readiness, no placeholder,
    /// and a failed resolve fails the window (never the packet's bytes instead). The bound input
    /// holds the asset leases.
    StandardAssets {
        key: String,
        window: Window,
        source: RendererPrepared,
        uploaded: UploadedWindow,
        facts: Arc<StandardSourceFacts>,
        bounds: Option<Arc<Vec<[[f32; 3]; 2]>>>,
        models: Arc<crate::map_instances::InstanceModels>,
    },
    /// parts tbind (perf cause 3): the window's terrain domain
    /// (`TerrainWindow::bind_ring`: source checks incl. the SHA-256 of the terrain vertex,
    /// index and constant views, domain basis, bind groups), off the frame thread. `ring` is the
    /// frame thread's `BankRing::buffer` (only bound here, never written). Jobs run in
    /// submission order, so a window's Terrain job finishes before a later Standard job of it.
    /// Delivered through [`Binder::try_recv_terrain`] (not [`BindDone`], so hosts that never
    /// submit it are unchanged).
    Terrain { key: String, window: Window, source: RendererPrepared, uploaded: UploadedWindow, pipeline: Arc<crate::map_terrain::TerrainPipeline>, ring: wgpu::Buffer },
    #[cfg(feature = "map-scene")]
    Foliage {
        key: String,
        window: Window,
        uploaded: UploadedWindow,
        root: std::path::PathBuf,
        row: Option<Arc<serde_json::Value>>,
        facts: Arc<crate::map_foliage_stream::FoliageFacts>,
        shared: Arc<crate::map_foliage_stream::FoliageShared>,
        frames: Arc<[crate::standard_rock_component::AuthoredFrame; 2]>,
        /// The host's shared per-frame light buffers (894c foliage unit light).
        lights: Option<[wgpu::Buffer; 3]>,
    },
}

pub enum BindDone {
    Standard { key: String, window: Window, result: Result<(StandardWindow, CasterWindow), String>, ms: f64 },
    #[cfg(feature = "map-scene")]
    Foliage { key: String, window: Window, result: Result<crate::map_foliage_stream::FoliageWindow, String>, ms: f64 },
}

/// The model decal receiver pipeline the AlphaThreshold colour pass binds in decal receiver windows.
fn decal_receiver(kit: &BinderKit) -> Option<&crate::map_standard::StandardPipeline> {
    kit.receiver.as_ref().filter(|r| r.receives_decals).map(|r| &*r.pipeline)
}

/// The shadow inputs of the prop receiver every in-world Standard window of this binder binds; the
/// AlphaThreshold colour and grunge shadow receiver passes of the same window bind them too.
fn receiver_shadows(kit: &BinderKit) -> Option<crate::map_standard::StandardShadows<'_>> {
    kit.receiver.as_ref().map(|r| r.shadows())
}

/// Resolve the same placement rules for packet, prebound and asset-backed draws.
fn bind_standard_window(
    kit: &BinderKit,
    input: Arc<StandardBindInput>,
    bounds: Option<&[[[f32; 3]; 2]]>,
) -> crate::Result<StandardWindow> {
    let rules = kit.casters.gate.rules(&input.window.key)?;
    let pipeline = kit.receiver.as_ref().map_or(kit.standard.as_ref(), |r| r.pipeline.as_ref());
    StandardWindow::bind_own_with_placements(
        &kit.device, &kit.queue, pipeline, input, receiver_shadows(kit), bounds, &rules,
    )
}

/// Standard props + shadow casters (+ AlphaThreshold) from a prepared Standard input.
fn bind_standard_input(
    kit: &BinderKit,
    alpha: Option<&Arc<AlphaThresholdPipelines>>,
    alpha_tx: &mpsc::Sender<(String, AlphaThresholdWindow)>,
    key: &str,
    standard: Arc<StandardBindInput>,
    alpha_input: Option<Arc<AlphaThresholdBindInput>>,
    bounds: &Arc<Vec<[[f32; 3]; 2]>>,
) -> crate::Result<(StandardWindow, CasterWindow)> {
    let mw = bind_standard_window(kit, standard.clone(), Some(bounds.as_slice()))?;
    let casters_input = Arc::new(CasterBindInput::from_standard(&standard));
    let cw = CasterWindow::bind_input(&kit.device, &kit.queue, &kit.casters, casters_input, mw.facts(), bounds)?;
    if let (Some(p), Some(input)) = (alpha, alpha_input) {
        if let Some(aw) = AlphaThresholdWindow::bind_input_decals(&kit.device, p, &kit.standard, decal_receiver(kit), receiver_shadows(kit), &kit.casters, input, &mw, Some(bounds.as_slice()))? {
            let _ = alpha_tx.send((key.to_string(), aw));
        }
    }
    Ok((mw, cw))
}

/// parts tbind: a finished [`BindJob::Terrain`]. The host keeps its evict-generation and
/// anchoring checks: a result for a window that left meanwhile goes to the dropper.
pub struct TerrainDone {
    pub key: String,
    pub window: Window,
    pub result: Result<crate::map_terrain::TerrainWindow, String>,
    pub ms: f64,
}

/// One binder thread (jobs run in submission order).
pub struct Binder {
    failures: WorkerFailures,
    tx: Option<mpsc::Sender<BindJob>>,
    rx: mpsc::Receiver<BindDone>,
    /// parts 2b: AlphaThreshold windows, sent before their [`BindDone::Standard`].
    alpha_rx: Mutex<(mpsc::Receiver<(String, AlphaThresholdWindow)>, Vec<(String, AlphaThresholdWindow)>)>,
    /// parts tbind: finished [`BindJob::Terrain`] jobs.
    terrain_rx: mpsc::Receiver<TerrainDone>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Binder {
    pub fn start(kit: BinderKit) -> Self {
        Self::start_with_alpha(kit, None)
    }
    /// parts 2b: as [`Self::start`]; with `alpha`, each Standard job also binds the
    /// window's AlphaThreshold draws (packet draws from the facts' `alpha_threshold_first`
    /// on), delivered through [`Self::take_alpha`]. `None` binds exactly what `start` binds.
    pub fn start_with_alpha(kit: BinderKit, alpha: Option<Arc<AlphaThresholdPipelines>>) -> Self {
        Self::try_start_with_alpha(kit, alpha, Default::default()).expect("900 binder thread")
    }

    pub fn try_start_with_alpha(kit: BinderKit, alpha: Option<Arc<AlphaThresholdPipelines>>, failures: WorkerFailures) -> std::io::Result<Self> {
        let (tx, jobs) = mpsc::channel::<BindJob>();
        let (done_tx, rx) = mpsc::channel::<BindDone>();
        let (alpha_tx, alpha_recv) = mpsc::channel::<(String, AlphaThresholdWindow)>();
        let (terrain_tx, terrain_rx) = mpsc::channel::<TerrainDone>();
        let thread = std::thread::Builder::new()
            .name("900 binder".into())
            .spawn(move || {
                while let Ok(job) = jobs.recv() {
                    let t0 = Instant::now();
                    let done = match job {
                        BindJob::Standard { key, window, source, uploaded, facts, bounds } => {
                            let result = (|| -> crate::Result<(StandardWindow, CasterWindow)> {
                                let bounds = bounds.filter(|b| b.len() == facts.models.len());
                                let input = Arc::new(StandardBindInput::from_packet(&uploaded, &window, &source, facts)?);
                                let mw = bind_standard_window(&kit, input, bounds.as_deref().map(|b| b.as_slice()))?;
                                let cw = match &bounds {
                                    Some(b) => CasterWindow::bind_with_bounds(&kit.device, &kit.queue, &kit.casters, &uploaded, &window, &source, mw.facts(), b)?,
                                    None => CasterWindow::bind(&kit.device, &kit.queue, &kit.casters, &uploaded, &window, &source, mw.facts())?,
                                };
                                // parts 2b: the window's AlphaThreshold draws, sent ahead of its Standard result.
                                if let Some(p) = &alpha {
                                    if let Some(aw) = AlphaThresholdWindow::bind_decals(&kit.device, p, &kit.standard, decal_receiver(&kit), receiver_shadows(&kit), &kit.casters, &uploaded, &window, &source, &mw, bounds.as_deref().map(|b| b.as_slice()))? {
                                        let _ = alpha_tx.send((key.clone(), aw));
                                    }
                                }
                                Ok((mw, cw))
                            })()
                            .map_err(|e| e.to_string());
                            BindDone::Standard { key, window, result, ms: t0.elapsed().as_secs_f64() * 1e3 }
                        }
                        BindJob::StandardInput { key, standard, alpha: alpha_input, bounds } => {
                            let window = standard.window.clone();
                            let result = bind_standard_input(&kit, alpha.as_ref(), &alpha_tx, &key, standard, alpha_input, &bounds).map_err(|e| e.to_string());
                            BindDone::Standard { key, window, result, ms: t0.elapsed().as_secs_f64() * 1e3 }
                        }
                        BindJob::StandardAssets { key, window, source, uploaded, facts, bounds, models } => {
                            let result = (|| -> crate::Result<(StandardWindow, CasterWindow)> {
                                // The packet route checks this in CasterWindow::bind_with_bounds.
                                let packet_models = source.packet(0).map_err(|e| crate::Error::Invalid(format!("900 binder: packet: {e}")))?.models().len();
                                if kit.casters.gate.rules(&window.key)?.len() != packet_models {
                                    return Err(crate::Error::Invalid("900 binder: caster rules cover the packet models".into()));
                                }
                                let bounds = match bounds.filter(|b| b.len() == facts.models.len()) {
                                    Some(b) => b,
                                    None => Arc::new(crate::map_shadows::caster_bounds(&source, &facts)?),
                                };
                                let alpha_input = match &alpha {
                                    Some(_) => Some(Arc::new(AlphaThresholdBindInput::from_packet(&uploaded, &window, &source, &facts)?)),
                                    None => None,
                                };
                                let packet = StandardBindInput::from_packet(&uploaded, &window, &source, facts.clone())?;
                                let rows = models.rows(&key, &facts)?;
                                let standard = Arc::new(StandardBindInput::with_assets(&packet, rows.rows, Arc::new(rows.leases))?);
                                drop(packet);
                                bind_standard_input(&kit, alpha.as_ref(), &alpha_tx, &key, standard, alpha_input, &bounds)
                            })()
                            .map_err(|e| e.to_string());
                            BindDone::Standard { key, window, result, ms: t0.elapsed().as_secs_f64() * 1e3 }
                        }
                        BindJob::Terrain { key, window, source, uploaded, pipeline, ring } => {
                            let result = crate::map_terrain::TerrainWindow::bind_ring(&kit.device, &pipeline, &uploaded, &window, &source, &ring).map_err(|e| e.to_string());
                            drop(source);
                            let _ = terrain_tx.send(TerrainDone { key, window, result, ms: t0.elapsed().as_secs_f64() * 1e3 });
                            continue;
                        }
                        #[cfg(feature = "map-scene")]
                        BindJob::Foliage { key, window, root, row, uploaded, facts, shared, frames, lights } => {
                            let faces = region_faces(&key, &kit.casters.gate, &root, row.as_deref(), facts.candidate.draws());
                            let fades = region_fades(row.as_deref(), facts.candidate.draws().len());
                            let result = crate::map_foliage_stream::FoliageWindow::bind_with_faces(
                                &kit.device, &kit.queue, &shared, &facts, &uploaded, [&frames[0], &frames[1]], lights.as_ref(), None, &faces, fades.as_deref(),
                            ).map_err(|e| e.to_string());
                            BindDone::Foliage { key, window, result, ms: t0.elapsed().as_secs_f64() * 1e3 }
                        }
                    };
                    if done_tx.send(done).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { failures, tx: Some(tx), rx, alpha_rx: Mutex::new((alpha_recv, Vec::new())), terrain_rx, thread: Some(thread) })
    }
    /// parts 2b: the AlphaThreshold window bound with `key`'s Standard job; call it once
    /// per received [`BindDone::Standard`] (an Ok result whose packet has AT draws has one).
    pub fn take_alpha(&self, key: &str) -> Option<AlphaThresholdWindow> {
        let mut g = self.alpha_rx.lock().ok()?;
        let (rx, pending) = &mut *g;
        while let Ok(a) = rx.try_recv() {
            pending.push(a);
        }
        let i = pending.iter().position(|(k, _)| k == key)?;
        Some(pending.remove(i).1)
    }
    pub fn submit(&self, job: BindJob) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(job);
        }
    }
    pub fn try_recv(&self) -> Option<BindDone> {
        self.rx.try_recv().ok()
    }
    /// parts tbind: the next finished [`BindJob::Terrain`] (submission order).
    pub fn try_recv_terrain(&self) -> Option<TerrainDone> {
        self.terrain_rx.try_recv().ok()
    }
}
impl Binder {
    pub fn finish(&mut self) {
        drop(self.tx.take());
        while self.rx.try_recv().is_ok() {}
        while self.terrain_rx.try_recv().is_ok() {}
        if let Some(t) = self.thread.take() {
            self.failures.join(t);
        }
    }
}
impl Drop for Binder {
    fn drop(&mut self) { self.finish(); }
}

/// Releases owned values (evicted windows' domain state, stale bind results)
/// on a normal-priority thread, in order.
///
/// 900b: with a queue, a value is released only after every submission made
/// before [`Self::drop_later`] has completed (its `on_submitted_work_done`
/// callback ran). wgpu releases a completed submission's resource references
/// in `triage_submissions` while holding the queue's life-tracker lock; when
/// such a reference was the last one, the GPU objects were destroyed inside
/// that lock (on whichever thread polled), and the frame thread's
/// `Queue::submit`, which takes the same lock, waited up to 669 ms after an
/// eviction (900-vk-r7 frame 2977, submit cpu 1 ms). Waiting for completion
/// makes this thread's drop the last reference, so the destruction runs here,
/// outside the queue's locks.
///
/// 900d: `Queue::on_submitted_work_done` flushes the queue's pending writes
/// (a submission under the pending-writes lock) and takes the life-tracker
/// lock, so calling it per dropped value on the frame thread blocked an
/// eviction frame for 80 ms (900d-dx12-r16 frame 1133: evict 80.5 ms, two
/// windows = six registrations). [`Self::drop_after_frame`] instead tags the
/// value with the frame number; the host publishes each frame's completion
/// through [`Self::frames_done`] from the completion callback it already
/// registers after that frame's submit. Submissions complete in order, so a
/// completed frame N implies every submission made before the tag completed.
pub struct Dropper {
    failures: WorkerFailures,
    tx: Option<mpsc::Sender<(Gate, Box<dyn Send>)>>,
    queue: Option<wgpu::Queue>,
    frames_done: Arc<std::sync::atomic::AtomicU64>,
    thread: Option<std::thread::JoinHandle<()>>,
}
enum Gate {
    None,
    Flag(Arc<std::sync::atomic::AtomicBool>),
    Frame(u64),
}
const DROPPER_IDLE_POLL_AFTER: std::time::Duration = std::time::Duration::from_millis(200);

fn panic_payload(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

fn run_idle_poll(
    poll: &mut dyn FnMut() -> Result<(), String>,
    health: Option<&dyn Fn() -> Result<(), String>>,
) -> Result<(), String> {
    if let Some(check) = health {
        check()?;
    }
    let poll_result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(poll)) {
        Ok(res) => res,
        Err(payload) => {
            if let Some(check) = health {
                check()?;
            }
            return Err(format!("device poll panicked: {}", panic_payload(payload)));
        }
    };
    if let Some(check) = health {
        check()?;
    }
    poll_result
}

fn wait_for_gate(
    limit: std::time::Duration,
    mut ready: impl FnMut() -> bool,
    mut idle_poll: Option<&mut dyn FnMut() -> Result<(), String>>,
    health: Option<&dyn Fn() -> Result<(), String>>,
) -> Result<(), String> {
    poll_until_with_waited("the GPU work of a released object", limit, |step, waited| {
        if ready() {
            return Ok(true);
        }
        if crate::card_lost::is_lost() {
            return Err("graphics device lost".to_owned());
        }
        if waited >= DROPPER_IDLE_POLL_AFTER {
            if let Some(poll) = idle_poll.as_mut() {
                run_idle_poll(*poll, health)?;
                if ready() {
                    return Ok(true);
                }
            } else if let Some(check) = health {
                check()?;
            }
            std::thread::sleep(step);
        } else {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Ok(ready())
    })
}

fn run_dropper_loop(
    rx: mpsc::Receiver<(Gate, Box<dyn Send>)>,
    frames_done: Arc<std::sync::atomic::AtomicU64>,
    timeout: WorkerFailures,
    limit: std::time::Duration,
    mut idle_poll: Option<Box<dyn FnMut() -> Result<(), String> + Send>>,
    health: Option<Box<dyn Fn() -> Result<(), String> + Send>>,
) {
    let mut device_failed = false;
    while let Ok((gate, v)) = rx.recv() {
        if device_failed {
            drop(v);
            continue;
        }
        // Completion callbacks normally run on another thread's poll; poll here only after idle waits.
        let ready = || match &gate {
            Gate::None => true,
            Gate::Flag(done) => done.load(std::sync::atomic::Ordering::Acquire),
            Gate::Frame(f) => frames_done.load(std::sync::atomic::Ordering::Acquire) >= *f,
        };
        let mut poll_failed = false;
        let failed = &mut poll_failed;
        let mut checked_poll = idle_poll.as_mut().map(move |poll| {
            let poll = poll.as_mut();
            move || {
                let res = poll();
                if res.is_err() {
                    *failed = true;
                }
                res
            }
        });
        let health_ref = health.as_deref().map(|f| f as &dyn Fn() -> Result<(), String>);
        let waited = wait_for_gate(
            limit,
            ready,
            checked_poll.as_mut().map(|f| f as &mut dyn FnMut() -> Result<(), String>),
            health_ref,
        );
        if let Err(e) = waited {
            if poll_failed || crate::card_lost::is_lost() || health_ref.is_some_and(|check| check().is_err()) || e.contains("device poll panicked:") {
                device_failed = true;
            }
            timeout.record(format!("900 dropper completion gate failed: {e}"));
        }
        drop(v);
    }
}

impl Dropper {
    /// `queue`: release only after the GPU completed the work submitted before each drop.
    pub fn start(queue: Option<wgpu::Queue>) -> Self {
        Self::try_start(queue, Default::default()).expect("900 dropper thread")
    }

    pub fn try_start(queue: Option<wgpu::Queue>, failures: WorkerFailures) -> std::io::Result<Self> {
        Self::try_start_with_device(queue, None, None, failures)
    }

    /// Like [`Self::try_start`], with an optional device polled only after idle waits (`>= 200 ms`)
    /// and an optional device health check queried around idle polls.
    pub fn try_start_with_device(
        queue: Option<wgpu::Queue>,
        device: Option<wgpu::Device>,
        health: Option<Arc<dyn DeviceHealth>>,
        failures: WorkerFailures,
    ) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel::<(Gate, Box<dyn Send>)>();
        let frames_done = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let fd = frames_done.clone();
        let timeout = failures.clone();
        let thread = std::thread::Builder::new()
            .name("900 dropper".into())
            .spawn(move || {
                let poll_device = device.map(|d| -> Box<dyn FnMut() -> Result<(), String> + Send> {
                    Box::new(move || {
                        d.poll(wgpu::PollType::Poll)
                            .map(|_| ())
                            .map_err(|e| format!("device poll failed: {e}"))
                    })
                });
                let health_check: Option<Box<dyn Fn() -> Result<(), String> + Send>> = match health {
                    Some(h) => Some(Box::new(move || {
                        if crate::card_lost::is_lost() {
                            return Err("graphics device lost".to_owned());
                        }
                        h.check().map_err(|e| e.to_string())
                    })),
                    None => Some(Box::new(|| {
                        if crate::card_lost::is_lost() {
                            return Err("graphics device lost".to_owned());
                        }
                        Ok(())
                    })),
                };
                run_dropper_loop(rx, fd, timeout, RETIRE_LIMIT, poll_device, health_check);
            })?;
        Ok(Self { failures, tx: Some(tx), queue, frames_done, thread: Some(thread) })
    }
    pub fn drop_later<T: Send + 'static>(&self, v: T) {
        let gate = match &self.queue {
            Some(q) => {
                let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let d = done.clone();
                q.on_submitted_work_done(move || d.store(true, std::sync::atomic::Ordering::Release));
                Gate::Flag(done)
            }
            None => Gate::None,
        };
        self.send(gate, v);
    }
    /// 900d: released once the host published completion of frame `frame`
    /// (the frame being recorded when the value was handed over) through
    /// [`Self::frames_done`]; no wgpu call on the calling thread. Without a
    /// queue the value is released in order without waiting.
    pub fn drop_after_frame<T: Send + 'static>(&self, frame: u64, v: T) {
        let gate = if self.queue.is_some() { Gate::Frame(frame) } else { Gate::None };
        self.send(gate, v);
    }
    pub fn passed(&self) -> Arc<std::sync::atomic::AtomicBool> {
        struct Mark(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Mark {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::Release);
            }
        }
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.send(Gate::None, Mark(flag.clone()));
        flag
    }
    /// 900d: the host stores (fetch_max) the number of each frame whose
    /// submission completed, from that frame's `on_submitted_work_done` callback.
    pub fn frames_done(&self) -> Arc<std::sync::atomic::AtomicU64> {
        self.frames_done.clone()
    }
    fn send<T: Send + 'static>(&self, gate: Gate, v: T) {
        match &self.tx {
            Some(tx) => {
                if let Err(e) = tx.send((gate, Box::new(v))) {
                    drop(e);
                }
            }
            None => drop(v),
        }
    }
}
impl Dropper {
    pub fn finish(&mut self) {
        drop(self.tx.take());
        if let Some(t) = self.thread.take() {
            self.failures.join(t);
        }
    }
}
impl Drop for Dropper {
    fn drop(&mut self) { self.finish(); }
}

/// 900: per-thread executed CPU cycles (QueryThreadCycleTime), for telling
/// frame-thread blocking (lock waits, preemption) from computation.
#[cfg(windows)]
pub fn thread_cycles() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryThreadCycleTime(thread: *mut std::ffi::c_void, cycles: *mut u64) -> i32;
        fn GetCurrentThread() -> *mut std::ffi::c_void;
    }
    let mut c = 0u64;
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut c) };
    c
}
#[cfg(not(windows))]
pub fn thread_cycles() -> u64 {
    0
}
/// Cycles per millisecond of the cycle counter (calibrated once over ~50 ms of spinning).
pub fn cycles_per_ms() -> f64 {
    let (c0, t0) = (thread_cycles(), Instant::now());
    while t0.elapsed().as_millis() < 50 {
        std::hint::spin_loop();
    }
    (thread_cycles() - c0) as f64 / (t0.elapsed().as_secs_f64() * 1e3)
}

/// 900: parallel `CommandEncoder::finish` for a frame recorded in segments.
///
/// wgpu 30 validates and encodes every recorded command in `finish`, which
/// was the frame thread's largest cost (4-5 ms p50, 10-20 ms under machine
/// contention). The host records the frame into consecutive encoders (same
/// commands, same order) and hands each completed segment to this pool;
/// segments finish concurrently with the recording of the next ones, and the
/// command buffers are submitted in recording order in one `queue.submit`
/// (wgpu resolves resource states across command buffers in submission order).
pub struct Finisher {
    failures: WorkerFailures,
    tx: Option<mpsc::Sender<(u64, Instant, wgpu::CommandEncoder)>>,
    rx: mpsc::Receiver<Option<(u64, wgpu::CommandBuffer, FinishTiming)>>,
    threads: Vec<std::thread::JoinHandle<()>>,
    next: u64,
    outstanding: usize,
    failed: bool,
    last: FinishTiming,
}
/// 900: timing of the segments of one [`Finisher::collect`] (maxima over the
/// segments): push-to-start queue wait, `finish` wall time and the finisher
/// thread's executed cycles during `finish`.
#[derive(Clone, Copy, Debug, Default)]
pub struct FinishTiming {
    pub queue_ms: f64,
    pub wall_ms: f64,
    pub cycles: u64,
}
impl Finisher {
    /// `n` finisher threads at the frame thread's priority (THREAD_PRIORITY_HIGHEST).
    pub fn start(n: usize) -> Self {
        Self::try_start(n, Default::default()).expect("900 finisher thread")
    }

    pub fn try_start(n: usize, failures: WorkerFailures) -> std::io::Result<Self> {
        let (tx, jobs) = mpsc::channel::<(u64, Instant, wgpu::CommandEncoder)>();
        let jobs = Arc::new(std::sync::Mutex::new(jobs));
        let (done_tx, rx) = mpsc::channel();
        let mut pool = Self { failures, tx: Some(tx), rx, threads: Vec::with_capacity(n), next: 0, outstanding: 0, failed: false, last: FinishTiming::default() };
        for i in 0..n {
                let (jobs, done_tx) = (jobs.clone(), done_tx.clone());
                let wake = done_tx.clone();
                let thread = std::thread::Builder::new()
                    .name(format!("900 finisher {i}"))
                    .spawn(move || wake_collector(|| {
                        set_thread_priority_highest();
                        loop {
                            let job = jobs.lock().ok().and_then(|j| j.recv().ok());
                            let Some((seq, pushed, enc)) = job else { break };
                            let (t0, c0) = (Instant::now(), thread_cycles());
                            let commands = enc.finish();
                            let timing = FinishTiming { queue_ms: (t0 - pushed).as_secs_f64() * 1e3, wall_ms: t0.elapsed().as_secs_f64() * 1e3, cycles: thread_cycles() - c0 };
                            if done_tx.send(Some((seq, commands, timing))).is_err() {
                                break;
                            }
                        }
                    }, || { let _ = wake.send(None); }))?;
            pool.threads.push(thread);
        }
        Ok(pool)
    }
    /// Finishes `encoder` (a completed segment) in the background.
    pub fn push(&mut self, encoder: wgpu::CommandEncoder) {
        if let Some(tx) = &self.tx {
            if tx.send((self.next, Instant::now(), encoder)).is_ok() {
                self.next += 1;
                self.outstanding += 1;
            }
        }
    }
    /// Every pushed segment's command buffer, in push order (blocks until finished).
    pub fn collect(&mut self) -> Vec<wgpu::CommandBuffer> {
        self.collect_checked().expect("900 finisher could not complete its frame")
    }

    pub fn collect_checked(&mut self) -> Result<Vec<wgpu::CommandBuffer>, String> {
        if self.failed { return Err("900 finisher lost a frame segment".into()); }
        let mut got: Vec<(u64, wgpu::CommandBuffer)> = Vec::with_capacity(self.outstanding);
        self.last = FinishTiming::default();
        while self.outstanding > 0 {
            match self.rx.recv() {
                Ok(Some((seq, commands, t))) => {
                    got.push((seq, commands));
                    self.last.queue_ms = self.last.queue_ms.max(t.queue_ms);
                    self.last.wall_ms = self.last.wall_ms.max(t.wall_ms);
                    self.last.cycles = self.last.cycles.max(t.cycles);
                    self.outstanding -= 1;
                }
                Ok(None) | Err(_) => { self.failed = true; return Err("900 finisher lost a frame segment".into()); }
            }
        }
        got.sort_by_key(|(s, _)| *s);
        Ok(got.into_iter().map(|(_, c)| c).collect())
    }
    /// Timing of the last [`Self::collect`].
    pub fn last_timing(&self) -> FinishTiming {
        self.last
    }
}
impl Finisher {
    pub fn finish(&mut self) {
        drop(self.tx.take());
        for t in self.threads.drain(..) {
            self.failures.join(t);
        }
    }
}
impl Drop for Finisher {
    fn drop(&mut self) { self.finish(); }
}
#[cfg(windows)]
fn set_thread_priority_highest() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetThreadPriority(h: *mut std::ffi::c_void, priority: i32) -> i32;
        fn GetCurrentThread() -> *mut std::ffi::c_void;
    }
    unsafe { SetThreadPriority(GetCurrentThread(), 2) };
}
#[cfg(not(windows))]
fn set_thread_priority_highest() {}

/// Resolve the material of each packet draw on the binder, before recording any bundles.
/// The shadow cache already knows these bindings. A non-casting placement still has a visible pass.
#[cfg(feature = "map-scene")]
fn region_faces(
    key: &str,
    gate: &crate::map_shadows::CasterGate,
    root: &std::path::Path,
    row: Option<&serde_json::Value>,
    draws: &[crate::map_foliage::Draw],
) -> Vec<Option<wgpu::Face>> {
    if draws.is_empty() || !crate::map_foliage_gpu::region_culling() {
        return vec![];
    }
    let rows = row.and_then(|r| r["provenance"]["foliageDraws"].as_array());
    let Some(rows) = rows.filter(|r| r.len() == draws.len()) else {
        eprintln!("Region foliage {key}: missing or mismatched placement rows, keeping unculled draws");
        return vec![];
    };
    let mut stats = crate::map_shadows::GeneratedCasterStats::default();
    let mut unresolved = 0;
    let faces = rows.iter().zip(draws).map(|(r, d)| {
        let face = region_face(r, &d.world, |source, part, mesh, binding| {
            gate.cull_for_at(root, source, part, Some(mesh), Some(binding), &mut stats).ok()
        });
        if face.is_none() {
            unresolved += 1;
        }
        face.flatten()
    }).collect();
    if unresolved != 0 {
        eprintln!("Region foliage {key}: keeping {unresolved} unresolved draws unculled");
    }
    faces
}

#[cfg(feature = "map-scene")]
fn region_fades(row: Option<&serde_json::Value>, count: usize) -> Option<Vec<bool>> {
    let rows = row.and_then(|r| r["provenance"]["foliageDraws"].as_array()).filter(|r| r.len() == count)?;
    Some(
        rows.iter()
            .map(|d| d["fadeTarget"].as_str().is_some_and(|t| !t.is_empty()) || d["wallTransparency"].as_bool().unwrap_or(false))
            .collect(),
    )
}

#[cfg(feature = "map-scene")]
fn region_face(
    row: &serde_json::Value,
    world: &[u8; 64],
    lookup: impl FnOnce(&str, &str, usize, usize) -> Option<crate::map_shadows::CasterCull>,
) -> Option<Option<wgpu::Face>> {
    let matrix = crate::map_standard::root0_world(world);
    if row["technique"] != "FoliageMaterial" || matrix.iter().enumerate().any(|(i, v)| {
        row["world"][i / 4][i % 4].as_f64().map(|x| x as f32) != Some(*v)
    }) {
        return None;
    }
    let cull = lookup(
        row["source"].as_str()?, row["part"].as_str()?,
        row["mesh"].as_u64()?.try_into().ok()?, row["material"].as_u64()?.try_into().ok()?,
    )?;
    Some(crate::map_shadows::caster_variant(cull, crate::map_standard::mirror_selector(&matrix)).cull_mode)
}

#[cfg(test)]
mod dropper_idle_poll_tests {
    use super::wait_for_gate;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn fast_path_completes_without_idle_polling() {
        let polls = AtomicUsize::new(0);
        let checks = AtomicUsize::new(0);
        let mut poll = || {
            polls.fetch_add(1, Ordering::Relaxed);
            Ok(())
        };
        let res = wait_for_gate(
            Duration::from_secs(2),
            || checks.fetch_add(1, Ordering::Relaxed) >= 3,
            Some(&mut poll),
            None,
        );
        assert_eq!(res, Ok(()));
        assert_eq!(polls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn idle_wait_polls_device_and_completes_gate() {
        let done = AtomicBool::new(false);
        let polls = AtomicUsize::new(0);
        let mut poll = || {
            polls.fetch_add(1, Ordering::Relaxed);
            done.store(true, Ordering::Release);
            Ok(())
        };
        let res = wait_for_gate(
            Duration::from_secs(2),
            || done.load(Ordering::Acquire),
            Some(&mut poll),
            None,
        );
        assert_eq!(res, Ok(()));
        assert_eq!(polls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn idle_poll_error_is_surfaced_cleanly() {
        let mut poll = || Err("device poll failed: device lost".to_owned());
        let err = wait_for_gate(Duration::from_secs(2), || false, Some(&mut poll), None).unwrap_err();
        assert!(err.contains("device lost"), "{err}");
    }

    #[test]
    fn idle_poll_callback_reported_device_loss_is_surfaced() {
        let lost = AtomicBool::new(false);
        let mut poll = || {
            // Simulate wgpu dispatching set_device_lost_callback during Device::poll while returning Ok.
            lost.store(true, Ordering::Release);
            Ok(())
        };
        let health = || {
            if lost.load(Ordering::Acquire) {
                Err("sticky device health: device lost Unknown: DXGI_ERROR_DEVICE_REMOVED".to_owned())
            } else {
                Ok(())
            }
        };
        let err = wait_for_gate(Duration::from_secs(2), || false, Some(&mut poll), Some(&health)).unwrap_err();
        assert!(err.contains("DXGI_ERROR_DEVICE_REMOVED"), "{err}");
    }

    #[test]
    fn idle_poll_panic_is_caught_at_worker_boundary() {
        let mut panicking_poll = || -> Result<(), String> {
            panic!("wgpu backend fatal poll failure");
        };
        let err = wait_for_gate(Duration::from_secs(2), || false, Some(&mut panicking_poll), None).unwrap_err();
        assert!(err.contains("device poll panicked"), "{err}");
        assert!(err.contains("wgpu backend fatal poll failure"), "{err}");

        // When the health callback recorded device loss before/during the panic, prefer that sticky reason.
        let lost = AtomicBool::new(false);
        let mut panicking_with_callback = || -> Result<(), String> {
            lost.store(true, Ordering::Release);
            panic!("wgpu backend fatal poll failure");
        };
        let health = || {
            if lost.load(Ordering::Acquire) {
                Err("sticky device health: device lost Unknown: driver reset".to_owned())
            } else {
                Ok(())
            }
        };
        let err = wait_for_gate(
            Duration::from_secs(2),
            || false,
            Some(&mut panicking_with_callback),
            Some(&health),
        )
        .unwrap_err();
        assert!(err.contains("driver reset"), "{err}");
    }

    #[test]
    fn dropper_worker_survives_poll_panic_and_drains_remaining_gates() {
        check_terminal_poll(true);
    }

    #[test]
    fn dropper_worker_does_not_retry_plain_poll_error() {
        check_terminal_poll(false);
    }

    fn check_terminal_poll(panic_on_poll: bool) {
        use super::{Gate, WorkerFailures, run_dropper_loop};
        use std::sync::{Arc, atomic::AtomicU64, mpsc};

        struct CountDrop(Arc<AtomicUsize>);
        impl Drop for CountDrop {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::AcqRel);
            }
        }

        let (tx, rx) = mpsc::channel();
        let failures = WorkerFailures::default();
        let frames_done = Arc::new(AtomicU64::new(0));
        let polls = Arc::new(AtomicUsize::new(0));
        let dropped = Arc::new(AtomicUsize::new(0));

        let polls_bg = polls.clone();
        let failures_bg = failures.clone();
        let fd_bg = frames_done.clone();
        let handle = std::thread::Builder::new()
            .name("900 dropper test".into())
            .spawn(move || {
                run_dropper_loop(
                    rx,
                    fd_bg,
                    failures_bg,
                    Duration::from_secs(2),
                    Some(Box::new(move || {
                        polls_bg.fetch_add(1, Ordering::AcqRel);
                        if panic_on_poll {
                            panic!("simulated wgpu poll panic");
                        }
                        Err("plain poll error".to_owned())
                    })),
                    None,
                );
            })
            .unwrap();

        tx.send((Gate::Frame(1), Box::new(CountDrop(dropped.clone())) as Box<dyn Send>)).unwrap();
        tx.send((Gate::Frame(2), Box::new(CountDrop(dropped.clone())) as Box<dyn Send>)).unwrap();
        drop(tx);
        failures.join(handle);

        assert_eq!(dropped.load(Ordering::Acquire), 2, "both queued objects must drop cleanly");
        assert_eq!(polls.load(Ordering::Acquire), 1, "must not re-poll after fatal poll failure");
        let err = failures.result().unwrap_err();
        let expected = if panic_on_poll { "device poll panicked: simulated wgpu poll panic" } else { "plain poll error" };
        assert!(err.contains(expected), "{err}");
        assert!(!err.contains("900 dropper test panicked"), "worker thread must not unwind: {err}");
    }
}

#[cfg(all(test, feature = "map-scene"))]
mod region_foliage_tests {
    use super::region_face;
    use crate::map_shadows::CasterCull;
    use serde_json::json;
    use wgpu::Face;

    #[test]
    fn resolves_each_binding_without_using_shadow_mask() {
        for (x, binding, expected) in [(1., 0, Some(Face::Back)), (1., 1, None), (-1., 0, Some(Face::Front)), (-1., 1, Some(Face::Front))] {
            let world: [[f32; 4]; 4] = [[x, 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]];
            let mut raw = [0; 64];
            for (dst, v) in raw.chunks_exact_mut(4).zip(world.iter().flatten()) {
                dst.copy_from_slice(&v.to_le_bytes());
            }
            let mut row = json!({"technique":"FoliageMaterial", "world":world, "source":"plant", "part":"leaf",
                "mesh":3, "material":binding, "shadowMask":0});
            let actual = region_face(&row, &raw, |source, part, mesh, index| {
                assert_eq!((source, part, mesh), ("plant", "leaf", 3));
                Some([CasterCull::Back, CasterCull::None][index])
            });
            assert_eq!(actual, Some(expected));
            assert_eq!(region_face(&row, &[0; 64], |_, _, _, _| unreachable!()), None);
            row["technique"] = json!("ClutterMaterial");
            assert_eq!(region_face(&row, &raw, |_, _, _, _| unreachable!()), None);
            row["technique"] = json!("FoliageMaterial");
            row["material"] = json!(null);
            assert_eq!(region_face(&row, &raw, |_, _, _, _| unreachable!()), None);
        }
    }

    #[test]
    fn installed_act_one_weed_bindings() {
        let game = d2r_assets::gamefiles::require();
        let parts: [&[&str]; 3] = [
            &["act1_weeds07Shape", "act1_weeds01Shape"],
            &["polySurface101Shape", "polySurface15Shape", "polySurfaceShape101"],
            &["act1_weeds08Shape", "act1_weeds03Shape"],
        ];
        for (i, names) in parts.iter().enumerate() {
            let n = i + 1;
            for lod in 0..=4 {
                let preset = format!("data/hd/env/foliage/global/model/act1_weeds/act1_weeds0{n}_lod{lod}.model");
                let bytes = game.read(&preset).unwrap();
                for (mesh, name) in names.iter().enumerate() {
                    let actual = crate::map_shadows::mesh_binding_cull_at(&bytes, name, Some(mesh), Some(0)).unwrap();
                    assert_eq!(actual, CasterCull::Back, "{preset} {name}");
                }
                let decorator = format!("data/hd/env/model/global/decorator/act1/outdoors/act1_outdoors_weeds/weeds0{n}_lod{lod}.model");
                let bytes = game.read(&decorator).unwrap();
                let name = format!("weeds0{n}Shape");
                let actual = crate::map_shadows::mesh_binding_cull_at(&bytes, &name, Some(0), Some(0)).unwrap();
                assert_eq!(actual, CasterCull::None, "{decorator}");
            }
        }
    }
}
