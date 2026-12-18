//! The original LavaMaterial pass (`crate::map_lava`) in the viewer.
//!
//! The River and Sanctuary start the original lava worker after scene setup, alongside first-world streaming.
//! Other Act IV plans use the deferred first-presentation policy, and headless
//! script proofs wait for it (`wait`, beside `water_wait`). Banks from the frame's canonical setter
//! (stage, after the water stage); the draw after the water draw with the same PPR linear depth
//! (encode). Any missing input withholds the lava with its reason on the console.
//! Off: `D2R_LAVA=0`.
use crate::map_actor::TerrainWindows;
use crate::map_environment::OriginalSampler;
use crate::map_lava::{LAVA, LavaPass, LavaPrograms};
use crate::map_standard::{StandardPipeline, StandardWindow};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

type Job = std::thread::JoinHandle<Result<(LavaPass, std::time::Duration), String>>;

pub fn load_original_lava(
    root: &Path,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    samplers: &[OriginalSampler],
    places: &[d2r_map::generation::window_packets::water_materials::ForwardPlace],
) -> Result<LavaPass, String> {
    if places.is_empty() {
        return Err("no LavaMaterial placement in the plan".into());
    }
    let shader_root = root.join(crate::map_reflections::SHADER_SOURCE_ROOT);
    let mut read_shader = |p: &str| -> crate::Result<Vec<u8>> { Ok(d2r_assets::gamefiles::read_under(&shader_root, p)?) };
    let programs = LavaPrograms::prepare(&mut read_shader, &device.limits()).map_err(|e| e.to_string())?;
    let models = d2r_map::generation::model_import::ModelRoots::endless(root);
    let mut read = |p: &str| -> crate::Result<Vec<u8>> { models.read(p).map_err(|e| crate::Error::Invalid(e.0)) };
    LavaPass::load(device, queue, &programs, &mut read, samplers, places,
        crate::formats::hdr_format(), crate::formats::scene_normal_format()).map_err(|e| e.to_string())
}

pub struct LavaHost {
    pub pass: Option<LavaPass>,
    deferred: Option<(Vec<OriginalSampler>, PathBuf)>,
    job: Option<Job>,
    sealed: bool,
    failures: crate::map_binder::WorkerFailures,
}

fn join_job<P>(
    pass: &mut Option<P>,
    job: &mut Option<std::thread::JoinHandle<Result<(P, std::time::Duration), String>>>,
    failures: &crate::map_binder::WorkerFailures,
    adopt: bool,
) {
    let Some(job) = job.take() else { return };
    match job.join() {
        Ok(Ok((p, elapsed))) if adopt => {
            println!("906 lava loaded: {:.0} ms on its worker thread (programs + models + textures)", elapsed.as_secs_f64() * 1e3);
            *pass = Some(p);
        }
        Ok(Ok(_)) => {}
        Ok(Err(e)) => println!("906 lava WITHHELD ({e})"),
        Err(_) => {
            failures.record("906 lava load panicked".into());
            println!("906 lava WITHHELD (load thread panicked)");
        }
    }
}

/// Enable original `LavaMaterial` pass & lava VFX in Act V Hell portals
/// (`LvlType 35: Act 5 - Lava`, levels 125 Abaddon / 126 Pit of Acheron / 127 Infernal Pit, which reuse the exact
/// `Act4/Lava/*.dt1` tileset). Off: `D2R_ACT5_LAVA=0` (Act IV only).
pub fn act5_lava_on() -> bool {
    std::env::var("D2R_ACT5_LAVA").map_or(true, |v| v.trim() != "0")
}

/// Whether `(act, level)` can place `LavaMaterial` surfaces (Act IV, or Act V Hell portals 125..=127).
pub fn area_has_lava(act: u32, level: u32) -> bool {
    act == 3 || (act5_lava_on() && act == 4 && matches!(level, 125..=127))
}

/// Whether `(act, level)` starts the original `LavaMaterial` load eagerly during scene setup.
pub fn eager_lava_area(act: u32, level: u32) -> bool {
    (act == 3 && matches!(level, 107 | 108)) || (act5_lava_on() && act == 4 && matches!(level, 125..=127))
}

impl LavaHost {
    /// `samplers`: the original sampler table; `root`: the viewer root (shader + model roots).
    pub fn new(samplers: &[OriginalSampler], root: PathBuf) -> Self {
        Self::with_workers(samplers, root, Default::default())
    }

    pub(super) fn with_workers(samplers: &[OriginalSampler], root: PathBuf, failures: crate::map_binder::WorkerFailures) -> Self {
        let on = crate::world_host::generated::plan_area().is_some_and(|(act, level)| area_has_lava(act, level))
            && std::env::var("D2R_LAVA").map_or(true, |v| v != "0");
        Self { pass: None, deferred: on.then(|| (samplers.to_vec(), root)), job: None, sealed: false, failures }
    }

    pub fn start(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.sealed {
            return;
        }
        if let Some((samplers, root)) = self.deferred.take() {
            let (device, queue) = (device.clone(), queue.clone());
            let job = std::thread::Builder::new().name("906 lava load".into()).spawn(move || -> Result<_, String> {
                let load_start = Instant::now();
                let places = crate::world_host::generated::forward_places(LAVA).map_err(|e| e.to_string())?;
                let pass = load_original_lava(&root, &device, &queue, &samplers, &places)?;
                Ok((pass, load_start.elapsed()))
            });
            match job {
                Ok(h) => self.job = Some(h),
                Err(e) => println!("906 lava WITHHELD (load thread: {e})"),
            }
        }
    }

    pub fn poll(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, first_frame_pending: bool) {
        if !first_frame_pending && !self.sealed {
            self.start(device, queue);
        }
        if self.job.as_ref().is_some_and(|j| j.is_finished()) {
            self.join(!self.sealed);
        }
    }

    pub(super) fn seal(&mut self) {
        self.sealed = true;
        self.deferred.take();
    }

    pub(super) fn finish(&mut self) {
        self.seal();
        self.join(false);
    }

    fn join(&mut self, adopt: bool) {
        join_job(&mut self.pass, &mut self.job, &self.failures, adopt);
    }

    /// Headless/script proofs: wait for the load before the first script frame.
    pub fn wait(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.poll(device, queue, false);
        while self.job.is_some() {
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.poll(device, queue, false);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> crate::Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        frame: u64,
    ) {
        self.stage_culled(device, queue, standard, bank, windows, terrain, frame, None);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stage_culled(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> crate::Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        frame: u64,
        cull_xz: Option<[f32; 4]>,
    ) {
        if let Some(p) = self.pass.as_mut() {
            if let Err(e) = p.stage_culled(device, queue, standard, bank, windows, terrain, frame, cull_xz) {
                println!("906 lava WITHHELD (stage: {e})");
                self.pass = None;
            }
        }
    }

    /// After the water draw: `linear` = this frame's PPR linear depth (t38). Without PPR no lava draw.
    pub fn encode(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, hdr_v: &wgpu::TextureView, normal_v: &wgpu::TextureView, depth_v: &wgpu::TextureView, linear: Option<&wgpu::TextureView>) {
        let (Some(p), Some(linear)) = (self.pass.as_mut(), linear) else { return };
        match p.encode(device, encoder, hdr_v, normal_v, depth_v, linear) {
            Ok(n) if p.frames_drawn() == 1 => println!("906 lava first frame: {n} section draws of {} placements", p.placements()),
            Ok(_) => {}
            Err(e) => {
                println!("906 lava WITHHELD (encode: {e})");
                self.pass = None;
            }
        }
    }

    pub fn report(&self) -> Option<serde_json::Value> {
        self.pass.as_ref().map(|p| p.report())
    }
}

impl Drop for LavaHost {
    fn drop(&mut self) { self.finish(); }
}

#[cfg(test)]
mod environment_regression_tests {
    use super::*;

    #[test]
    fn act5_lava_portals_enabled() {
        assert!(act5_lava_on());
        assert!(area_has_lava(3, 107) && area_has_lava(3, 108));
        assert!(eager_lava_area(3, 107) && eager_lava_area(3, 108));
        for level in [125u32, 126, 127] {
            assert!(area_has_lava(4, level), "Act V lava level {level}");
            assert!(eager_lava_area(4, level), "Act V lava eager {level}");
            assert_eq!(crate::world_host::lava_fx::level_with_fx(level), Some(level));
        }
        assert!(!area_has_lava(4, 109), "Harrogath has no lava");
        assert!(!area_has_lava(4, 113), "Crystalline Passage has no lava");
        assert_eq!(crate::world_host::lava_fx::level_with_fx(113), None);
    }
}

#[cfg(test)]
mod retirement_tests {
    use super::*;
    use crate::map_binder::WorkerFailures;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier, mpsc};
    use std::time::Duration;

    fn host_with(
        deferred: Option<(Vec<OriginalSampler>, PathBuf)>,
        job: Option<Job>,
        failures: WorkerFailures,
    ) -> LavaHost {
        LavaHost {
            pass: None,
            deferred,
            job,
            sealed: false,
            failures,
        }
    }

    #[test]
    fn seal_clears_pending_deferred_load_and_marks_host_sealed() {
        let failures = WorkerFailures::default();
        let mut host = host_with(
            Some((Vec::new(), PathBuf::from("unused-root"))),
            None,
            failures.clone(),
        );
        assert!(host.deferred.is_some());
        assert!(!host.sealed);

        host.seal();

        assert!(host.sealed);
        assert!(host.deferred.is_none());
        assert!(host.job.is_none());
        assert!(host.pass.is_none());
        assert!(host.report().is_none());
        assert_eq!(failures.result(), Ok(()));
    }

    #[test]
    fn finish_blocks_until_in_flight_job_exits_and_is_idempotent() {
        let failures = WorkerFailures::default();
        let started = Arc::new(Barrier::new(2));
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let job_completed = Arc::new(AtomicBool::new(false));
        let finish_returned = Arc::new(AtomicBool::new(false));

        let started_bg = started.clone();
        let completed_bg = job_completed.clone();
        let job = std::thread::spawn(move || -> Result<(LavaPass, Duration), String> {
            started_bg.wait();
            let _ = release_rx.recv();
            completed_bg.store(true, Ordering::Release);
            Err("cancelled at close".into())
        });

        let mut host = host_with(
            Some((Vec::new(), PathBuf::from("unused-root"))),
            Some(job),
            failures.clone(),
        );
        started.wait();
        assert!(!job_completed.load(Ordering::Acquire));

        let finish_returned_bg = finish_returned.clone();
        let finisher = std::thread::spawn(move || {
            host.finish();
            finish_returned_bg.store(true, Ordering::Release);
            host
        });

        // Give the finisher thread a moment to enter join(); it must stay blocked until release_tx fires.
        std::thread::sleep(Duration::from_millis(25));
        assert!(!finish_returned.load(Ordering::Acquire), "finish must wait for active in-flight job");
        assert!(!job_completed.load(Ordering::Acquire));

        release_tx.send(()).unwrap();
        let mut host = finisher.join().unwrap();

        assert!(job_completed.load(Ordering::Acquire));
        assert!(finish_returned.load(Ordering::Acquire));
        assert!(host.sealed);
        assert!(host.deferred.is_none());
        assert!(host.job.is_none());
        assert!(host.pass.is_none());
        assert!(host.report().is_none());
        assert_eq!(failures.result(), Ok(()));

        // Repeated finish() and Drop remain idempotent.
        host.finish();
        drop(host);
        assert_eq!(failures.result(), Ok(()));
    }

    #[test]
    fn finish_records_in_flight_job_panic_into_worker_failures_once() {
        let failures = WorkerFailures::default();
        let entered = Arc::new(Barrier::new(2));
        let entered_bg = entered.clone();
        let job = std::thread::spawn(move || -> Result<(LavaPass, Duration), String> {
            entered_bg.wait();
            panic!("synthetic lava load panic");
        });

        let mut host = host_with(None, Some(job), failures.clone());
        entered.wait();
        host.finish();

        assert!(host.job.is_none());
        assert!(host.pass.is_none());
        let first_err = failures.result().unwrap_err();
        assert!(first_err.contains("lava load panicked"), "{first_err}");

        // A second finish() or Drop must not duplicate the recorded failure.
        host.finish();
        drop(host);
        assert_eq!(failures.result(), Err(first_err));
    }

    #[test]
    fn drop_joins_in_flight_jobs_and_propagates_panic_to_worker_failures() {
        // Non-panicking in-flight job is joined before Drop returns.
        let clean_failures = WorkerFailures::default();
        let started = Arc::new(Barrier::new(2));
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let completed = Arc::new(AtomicBool::new(false));
        let started_bg = started.clone();
        let completed_bg = completed.clone();
        let clean_job = std::thread::spawn(move || -> Result<(LavaPass, Duration), String> {
            started_bg.wait();
            let _ = release_rx.recv();
            completed_bg.store(true, Ordering::Release);
            Err("withheld during drop".into())
        });
        let host = host_with(None, Some(clean_job), clean_failures.clone());
        started.wait();
        let dropper = std::thread::spawn(move || drop(host));
        std::thread::sleep(Duration::from_millis(25));
        assert!(!completed.load(Ordering::Acquire));
        release_tx.send(()).unwrap();
        dropper.join().unwrap();
        assert!(completed.load(Ordering::Acquire));
        assert_eq!(clean_failures.result(), Ok(()));

        // Panicking in-flight job is joined by Drop and reported into WorkerFailures.
        let panic_failures = WorkerFailures::default();
        let panic_job = std::thread::spawn(|| -> Result<(LavaPass, Duration), String> {
            panic!("synthetic lava panic on drop");
        });
        let panic_host = host_with(None, Some(panic_job), panic_failures.clone());
        drop(panic_host);
        let err = panic_failures.result().unwrap_err();
        assert!(err.contains("lava load panicked"), "{err}");
    }

    #[test]
    fn join_job_discards_and_drops_completed_pass_on_close_with_zero_leak() {
        struct StubPass(Arc<AtomicUsize>);
        impl Drop for StubPass {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::AcqRel);
            }
        }

        // Close path (adopt = false): in-flight job finishes with Ok(pass), must NOT be stored and must be dropped.
        let drops = Arc::new(AtomicUsize::new(0));
        let failures = WorkerFailures::default();
        let started = Arc::new(Barrier::new(2));
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let started_bg = started.clone();
        let drops_bg = drops.clone();
        let mut job = Some(std::thread::spawn(move || -> Result<(StubPass, Duration), String> {
            started_bg.wait();
            let _ = release_rx.recv();
            Ok((StubPass(drops_bg), Duration::from_millis(3)))
        }));
        started.wait();
        release_tx.send(()).unwrap();

        let mut pass: Option<StubPass> = None;
        join_job(&mut pass, &mut job, &failures, false);
        assert!(job.is_none());
        assert!(pass.is_none(), "post-close result must never be adopted");
        assert_eq!(drops.load(Ordering::Acquire), 1, "discarded pass must be dropped before close returns");
        assert_eq!(failures.result(), Ok(()));

        // Active path (adopt = true): completed Ok(pass) is installed and retained until explicitly dropped.
        let active_drops = Arc::new(AtomicUsize::new(0));
        let active_drops_bg = active_drops.clone();
        let mut active_job = Some(std::thread::spawn(move || -> Result<(StubPass, Duration), String> {
            Ok((StubPass(active_drops_bg), Duration::from_millis(2)))
        }));
        let mut active_pass: Option<StubPass> = None;
        join_job(&mut active_pass, &mut active_job, &failures, true);
        assert!(active_job.is_none());
        assert!(active_pass.is_some());
        assert_eq!(active_drops.load(Ordering::Acquire), 0);
        assert_eq!(failures.result(), Ok(()));
        drop(active_pass);
        assert_eq!(active_drops.load(Ordering::Acquire), 1);

        // Panic on either adopt mode records failure and leaves pass empty.
        let panic_failures = WorkerFailures::default();
        let mut panic_job = Some(std::thread::spawn(|| -> Result<(StubPass, Duration), String> {
            panic!("synthetic adopt panic");
        }));
        let mut panic_pass: Option<StubPass> = None;
        join_job(&mut panic_pass, &mut panic_job, &panic_failures, true);
        assert!(panic_job.is_none());
        assert!(panic_pass.is_none());
        let err = panic_failures.result().unwrap_err();
        assert!(err.contains("lava load panicked"), "{err}");
    }
}
