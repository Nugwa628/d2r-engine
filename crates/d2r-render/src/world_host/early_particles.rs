//! Owned persistent particle worker for early select/update and late encode overlap.
use super::*;
use crate::world_host::{frame_end, generated, submit, weather_mask};
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::mpsc;

pub fn on(epoch: u64) -> bool {
    static ON: std::sync::OnceLock<(bool, u64)> = std::sync::OnceLock::new();
    let (on, ab) = *ON.get_or_init(|| {
        let on = std::env::var_os("D2R_PARTICLE_EARLY_START").is_none_or(|v| v != "0");
        let ab = std::env::var("D2R_PARTICLE_EARLY_START_AB").ok().and_then(|v| v.parse::<u64>().ok()).filter(|n| *n > 0).unwrap_or(0);
        println!(
            "906 particles early: {} (particle CPU work chained to the select worker, inputs at the terrain stage end; D2R_PARTICLE_EARLY_START=0 = after the unit stage){}",
            if on { "ON" } else { "OFF" },
            if ab > 0 { format!("; A/B every {ab} frames (odd blocks off)") } else { String::new() }
        );
        (on, ab)
    });
    on && (ab == 0 || (epoch / ab) % 2 == 0)
}

pub fn late_enabled_value(late_particles: Option<&str>, frame_end: Option<&str>) -> bool {
    late_particles.map_or(true, |v| v.trim() != "0") && frame_end.map_or(true, |v| v.trim() != "0")
}

pub fn late_on(frame: u64) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| {
        let lp = std::env::var("D2R_LATE_PARTICLES").ok();
        let fe = std::env::var("D2R_FRAME_END").ok();
        let on = late_enabled_value(lp.as_deref(), fe.as_deref());
        println!(
            "906 late particles: {} (particle CPU + encode overlap display/SMAA/UI via reserved segments; D2R_LATE_PARTICLES=0 = sync after hair)",
            if on { "ON" } else { "OFF" }
        );
        on
    });
    on && !submit::ab_off("late_particles", frame) && !submit::ab_off("frame_end", frame)
}

#[derive(Clone, Copy, Debug)]
pub struct LateEligibility {
    pub late_switch: bool,
    pub late_end_allowed: bool,
    pub early_submit: bool,
    pub finisher_early: bool,
    pub frame_end_ab_off: bool,
    pub warlock_outline_inactive: bool,
    pub copy_probe_zero: bool,
    pub body_none: bool,
    pub support_none: bool,
    pub bench_none: bool,
    pub bench_pass_none: bool,
    pub pass_trace_none: bool,
    pub grass_trace_none: bool,
    pub war_cry_trace_off: bool,
    pub shadow_readback_none: bool,
    pub contact_readback_none: bool,
}

impl LateEligibility {
    pub fn eligible(self) -> bool {
        self.late_switch
            && self.late_end_allowed
            && !self.early_submit
            && self.finisher_early
            && !self.frame_end_ab_off
            && self.warlock_outline_inactive
            && self.copy_probe_zero
            && self.body_none
            && self.support_none
            && self.bench_none
            && self.bench_pass_none
            && self.pass_trace_none
            && self.grass_trace_none
            && self.war_cry_trace_off
            && self.shadow_readback_none
            && self.contact_readback_none
    }
}

pub struct ParticleSlot<T>(Option<Box<T>>);

impl<T> ParticleSlot<T> {
    pub fn new(value: T) -> Self {
        Self(Some(Box::new(value)))
    }

    pub fn take(&mut self) -> Box<T> {
        self.0.take().expect("particle state already lent to late worker")
    }

    pub fn put(&mut self, value: Box<T>) {
        assert!(self.0.is_none(), "particle state returned while slot already occupied");
        self.0 = Some(value);
    }

    pub fn is_present(&self) -> bool {
        self.0.is_some()
    }

    pub(crate) fn as_ref(&self) -> Option<&T> {
        self.0.as_deref()
    }

    pub(crate) fn as_mut(&mut self) -> Option<&mut T> {
        self.0.as_deref_mut()
    }
}

impl<T> Deref for ParticleSlot<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.0.as_deref().expect("particle state accessed while lent to late worker")
    }
}

impl<T> DerefMut for ParticleSlot<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.0.as_deref_mut().expect("particle state mutated while lent to late worker")
    }
}

pub type Hammer = Vec<(&'static str, [f32; 16])>;
pub type EarlyBodies = (Hammer, Vec<mp::stencil_mesh::StencilSample>);

pub(crate) struct SelectInputs {
    pub(crate) dominant_profile: Option<(String, f64)>,
    pub(crate) indoor_roof_fade: f32,
    pub(crate) root: PathBuf,
    pub(crate) f: AuthoredFrame,
    pub(crate) now: f64,
    pub(crate) atmosphere_exposure: f32,
    pub(crate) unit_at: Option<[f32; 3]>,
    pub(crate) sync_stats: mp::ParticleFrameStats,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) frame_seq: u64,
    pub(crate) frame: u64,
}

pub(crate) struct UpdateGo {
    pub(crate) p_gpu: Box<mp::particle_gpu::MapParticlesGpu>,
    pub(crate) p_lit_images: bool,
    pub(crate) lit_images: Option<[(String, wgpu::TextureView); 2]>,
    pub(crate) first_bank: Option<Arc<Vec<u8>>>,
    pub(crate) light_grid: Option<Arc<crate::map_lights::LightGrid>>,
}

pub(crate) struct UpdateOnlyInputs {
    pub(crate) dominant_profile: Option<(String, f64)>,
    pub(crate) indoor_roof_fade: f32,
    pub(crate) root: PathBuf,
    pub(crate) f: AuthoredFrame,
    pub(crate) now: f64,
    pub(crate) atmosphere_exposure: f32,
    pub(crate) unit_at: Option<[f32; 3]>,
    pub(crate) sync_stats: mp::ParticleFrameStats,
    pub(crate) selected: Option<(Vec<mp::ParticleDraw>, mp::ParticleFrameStats)>,
    pub(crate) p_lit_images: bool,
    pub(crate) lit_images: Option<[(String, wgpu::TextureView); 2]>,
    pub(crate) first_bank: Option<Arc<Vec<u8>>>,
    pub(crate) light_grid: Option<Arc<crate::map_lights::LightGrid>>,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) frame_seq: u64,
    pub(crate) frame: u64,
}

pub(crate) struct LateEncode {
    pub(crate) belt_slot: submit::ReservedSegment,
    pub(crate) ptc_slot: submit::ReservedSegment,
    pub(crate) hdr: wgpu::Texture,
    pub(crate) hdr_v: wgpu::TextureView,
    pub(crate) depth_v: wgpu::TextureView,
    pub(crate) caster_depth: Option<crate::classfx::paladin_aura::caster_depth::CasterDepth>,
    pub(crate) ts_particles: Option<crate::frame_gpu::ReservedPassStamp>,
    pub(crate) hair_did_flip: usize,
}

pub(crate) enum EncodeGo {
    Late(LateEncode),
    Sync,
}

pub(crate) struct LateDone {
    pub(crate) frame: u64,
    pub(crate) p_streamer: Box<mp::ParticleStreamer>,
    pub(crate) p_gpu: Option<Box<mp::particle_gpu::MapParticlesGpu>>,
    pub(crate) p_lit_images: Option<bool>,
    pub(crate) draws: Vec<mp::ParticleDraw>,
    pub(crate) st: mp::ParticleFrameStats,
    pub(crate) gst: mp::particle_gpu::ParticleGpuStats,
    pub(crate) released: Option<mp::particle_gpu::ReleasedBuffers>,
    pub(crate) encode_ns: u64,
    pub(crate) encoded_late: bool,
    pub(crate) error: Option<String>,
}

pub(crate) struct SelectDone {
    pub(crate) p_streamer: Box<mp::ParticleStreamer>,
    pub(crate) selected: Option<(Vec<mp::ParticleDraw>, mp::ParticleFrameStats)>,
    pub(crate) error: Option<String>,
}

pub(crate) enum InFlight {
    Late(mpsc::Receiver<LateDone>),
    Select(mpsc::Receiver<SelectDone>),
}

enum WorkerCmd {
    Chained {
        p_streamer: Box<mp::ParticleStreamer>,
        inputs: SelectInputs,
        hammer_tx: mpsc::Sender<EarlyBodies>,
        go_rx: mpsc::Receiver<UpdateGo>,
        enc_rx: mpsc::Receiver<EncodeGo>,
        done_tx: mpsc::Sender<LateDone>,
    },
    SelectOnly {
        p_streamer: Box<mp::ParticleStreamer>,
        inputs: SelectInputs,
        done_tx: mpsc::Sender<SelectDone>,
    },
    UpdateOnly {
        p_streamer: Box<mp::ParticleStreamer>,
        p_gpu: Box<mp::particle_gpu::MapParticlesGpu>,
        inputs: UpdateOnlyInputs,
        enc_rx: mpsc::Receiver<EncodeGo>,
        done_tx: mpsc::Sender<LateDone>,
    },
}

pub(crate) struct LateParticleWorker {
    cmd_tx: Option<mpsc::Sender<WorkerCmd>>,
    thread: Option<std::thread::JoinHandle<()>>,
    in_flight: Option<InFlight>,
}

impl Default for LateParticleWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl LateParticleWorker {
    pub(crate) fn new() -> Self {
        Self { cmd_tx: None, thread: None, in_flight: None }
    }

    pub(crate) fn ensure_started(&mut self) -> Result<(), String> {
        if self.cmd_tx.is_some() {
            return Ok(());
        }
        let (tx, rx) = mpsc::channel::<WorkerCmd>();
        let thread = std::thread::Builder::new()
            .name("906 particles".into())
            .spawn(move || worker_loop(rx))
            .map_err(|e| format!("906 particles worker spawn: {e}"))?;
        self.cmd_tx = Some(tx);
        self.thread = Some(thread);
        Ok(())
    }

    pub(crate) fn start_chained(
        &mut self,
        p_streamer: &mut ParticleSlot<mp::ParticleStreamer>,
        inputs: SelectInputs,
    ) -> Result<(mpsc::Receiver<EarlyBodies>, mpsc::Sender<UpdateGo>, mpsc::Sender<EncodeGo>), String> {
        assert!(self.in_flight.is_none(), "late particle worker already busy");
        self.ensure_started()?;
        let (hammer_tx, hammer_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        let (enc_tx, enc_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let tx = self.cmd_tx.as_ref().expect("worker started");
        let p_streamer_box = p_streamer.take();
        if let Err(mpsc::SendError(cmd)) = tx.send(WorkerCmd::Chained { p_streamer: p_streamer_box, inputs, hammer_tx, go_rx, enc_rx, done_tx }) {
            if let WorkerCmd::Chained { p_streamer: recovered, .. } = cmd {
                p_streamer.put(recovered);
            }
            return Err("906 particles worker exited".to_string());
        }
        self.in_flight = Some(InFlight::Late(done_rx));
        Ok((hammer_rx, go_tx, enc_tx))
    }

    pub(crate) fn start_select_only(
        &mut self,
        p_streamer: &mut ParticleSlot<mp::ParticleStreamer>,
        inputs: SelectInputs,
    ) -> Result<(), String> {
        assert!(self.in_flight.is_none(), "late particle worker already busy");
        self.ensure_started()?;
        let (done_tx, done_rx) = mpsc::channel();
        let tx = self.cmd_tx.as_ref().expect("worker started");
        let p_streamer_box = p_streamer.take();
        if let Err(mpsc::SendError(cmd)) = tx.send(WorkerCmd::SelectOnly { p_streamer: p_streamer_box, inputs, done_tx }) {
            if let WorkerCmd::SelectOnly { p_streamer: recovered, .. } = cmd {
                p_streamer.put(recovered);
            }
            return Err("906 particles worker exited".to_string());
        }
        self.in_flight = Some(InFlight::Select(done_rx));
        Ok(())
    }

    pub(crate) fn start_update_only(
        &mut self,
        p_streamer: &mut ParticleSlot<mp::ParticleStreamer>,
        p_gpu: &mut ParticleSlot<mp::particle_gpu::MapParticlesGpu>,
        inputs: UpdateOnlyInputs,
    ) -> Result<mpsc::Sender<EncodeGo>, String> {
        assert!(self.in_flight.is_none(), "late particle worker already busy");
        self.ensure_started()?;
        let (enc_tx, enc_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let tx = self.cmd_tx.as_ref().expect("worker started");
        let p_streamer_box = p_streamer.take();
        let p_gpu_box = p_gpu.take();
        if let Err(mpsc::SendError(cmd)) = tx.send(WorkerCmd::UpdateOnly {
            p_streamer: p_streamer_box,
            p_gpu: p_gpu_box,
            inputs,
            enc_rx,
            done_tx,
        }) {
            if let WorkerCmd::UpdateOnly { p_streamer: rec_s, p_gpu: rec_g, .. } = cmd {
                p_streamer.put(rec_s);
                p_gpu.put(rec_g);
            }
            return Err("906 particles worker exited".to_string());
        }
        self.in_flight = Some(InFlight::Late(done_rx));
        Ok(enc_tx)
    }

    pub(crate) fn is_in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    pub(crate) fn take_in_flight(&mut self) -> Option<InFlight> {
        self.in_flight.take()
    }

    pub(crate) fn finish(&mut self) {
        if let Some(flight) = self.in_flight.take() {
            match flight {
                InFlight::Late(rx) => {
                    let _ = rx.recv();
                }
                InFlight::Select(rx) => {
                    let _ = rx.recv();
                }
            }
        }
        drop(self.cmd_tx.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for LateParticleWorker {
    fn drop(&mut self) {
        self.finish();
    }
}

fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        format!("906 particles worker panicked: {s}")
    } else if let Some(s) = payload.downcast_ref::<String>() {
        format!("906 particles worker panicked: {s}")
    } else {
        "906 particles worker panicked".into()
    }
}

fn worker_loop(rx: mpsc::Receiver<WorkerCmd>) {
    while let Ok(cmd) = rx.recv() {
        match cmd {
            WorkerCmd::Chained { p_streamer, inputs, hammer_tx, go_rx, enc_rx, done_tx } => {
                run_chained(p_streamer, inputs, hammer_tx, go_rx, enc_rx, done_tx);
            }
            WorkerCmd::SelectOnly { p_streamer, inputs, done_tx } => {
                run_select_only(p_streamer, inputs, done_tx);
            }
            WorkerCmd::UpdateOnly { p_streamer, p_gpu, inputs, enc_rx, done_tx } => {
                run_update_only(p_streamer, p_gpu, inputs, enc_rx, done_tx);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn particles_select_owned(
    p_streamer: &mut mp::ParticleStreamer,
    mut st: mp::ParticleFrameStats,
    dominant_profile: Option<&(String, f64)>,
    indoor_roof_fade: f32,
    root: &Path,
    f: &AuthoredFrame,
    now: f64,
    unit_at: Option<[f32; 3]>,
) -> (Vec<mp::ParticleDraw>, mp::ParticleFrameStats) {
    let trace_start = Instant::now();
    mp::cast::absorb_lazy_catalogue(p_streamer);
    mp::vis::frame_hook_with(p_streamer, dominant_profile.map(|(p, w)| (p.as_str(), *w)), &f.view, now, root);
    mp::rain::frame_hook_at(p_streamer, unit_at, generated::plan_levels(), &f.view, now, root);
    let suppress_weather = weather_mask::before_select_with(p_streamer, indoor_roof_fade, now);
    let mut draws = p_streamer.select(now, &f.view, &f.projection, &mut st);
    weather_mask::filter_draws(p_streamer, &mut draws, suppress_weather);
    if let Some(n) = p_streamer.native.as_ref() {
        mp::native_decals::publish(n);
    }
    mp::cast_decals::publish(p_streamer.casts.iter().filter_map(|c| c.decal_input()));
    crate::world_host::scene_hooks::filter_particle_draws(p_streamer, &mut draws);
    crate::frame_trace::add_since(crate::frame_trace::Slot::ParticleSelectNs, trace_start);
    (draws, st)
}

#[allow(clippy::too_many_arguments)]
pub fn particles_cpu_owned(
    p_streamer: &mut mp::ParticleStreamer,
    p_gpu: &mut mp::particle_gpu::MapParticlesGpu,
    p_lit_images: &mut bool,
    lit_images: Option<[(String, wgpu::TextureView); 2]>,
    first_bank: Option<&[u8]>,
    light_bytes: Option<&crate::map_lights::LightGrid>,
    dominant_profile: Option<&(String, f64)>,
    indoor_roof_fade: f32,
    root: &Path,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    f: &AuthoredFrame,
    now: f64,
    atmosphere_exposure: f32,
    unit_at: Option<[f32; 3]>,
    sync_stats: &mp::ParticleFrameStats,
    selected_particles: Option<(Vec<mp::ParticleDraw>, mp::ParticleFrameStats)>,
) -> Result<(Vec<mp::ParticleDraw>, mp::ParticleFrameStats, mp::particle_gpu::ParticleGpuStats), String> {
    let (draws, st) = match selected_particles {
        Some(s) => {
            mp::cast::absorb_lazy_catalogue(p_streamer);
            s
        }
        None => particles_select_owned(p_streamer, sync_stats.clone(), dominant_profile, indoor_roof_fade, root, f, now, unit_at),
    };
    if p_gpu.start_first_use(device, queue, root, &f.projection) {
        schedule_lazy_cache_release();
    }
    let trace_start = Instant::now();
    if p_gpu.lit() {
        if let Some(bank) = first_bank {
            if !*p_lit_images {
                let [a34, a37] = lit_images.ok_or("887c: particle lit images not staged")?;
                p_gpu.set_lit_images(a34, a37).map_err(|e| e.to_string())?;
                *p_lit_images = true;
            }
            p_gpu.set_environment(queue, bank, light_bytes.ok_or("887c: light grid not packed")?).map_err(|e| e.to_string())?;
        }
    }
    crate::frame_trace::add_since(crate::frame_trace::Slot::ParticleSetEnvNs, trace_start);
    let trace_start = Instant::now();
    crate::map_particles::exposure::announce();
    if crate::map_particles::exposure::on() {
        p_gpu.set_frame_exposure(atmosphere_exposure);
    }
    let gst = p_gpu.update(device, queue, p_streamer, &draws, &f.view, &f.projection).map_err(|e| e.to_string())?;
    crate::frame_trace::add_since(crate::frame_trace::Slot::ParticleGpuUpdateNs, trace_start);
    Ok((draws, st, gst))
}

fn run_select_only(mut p_streamer: Box<mp::ParticleStreamer>, inputs: SelectInputs, done_tx: mpsc::Sender<SelectDone>) {
    let _lane = frame_end::Lane::enter_frame(inputs.frame_seq);
    let SelectInputs { dominant_profile, indoor_roof_fade, root, f, now, unit_at, sync_stats, .. } = inputs;
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        particles_select_owned(&mut p_streamer, sync_stats, dominant_profile.as_ref(), indoor_roof_fade, &root, &f, now, unit_at)
    }));
    let (selected, error) = match res {
        Ok(sel) => (Some(sel), None),
        Err(payload) => (None, Some(panic_message(payload))),
    };
    let _ = done_tx.send(SelectDone { p_streamer, selected, error });
}

fn run_chained(
    mut p_streamer: Box<mp::ParticleStreamer>,
    inputs: SelectInputs,
    hammer_tx: mpsc::Sender<EarlyBodies>,
    go_rx: mpsc::Receiver<UpdateGo>,
    enc_rx: mpsc::Receiver<EncodeGo>,
    done_tx: mpsc::Sender<LateDone>,
) {
    let _lane = frame_end::Lane::enter_frame(inputs.frame_seq);
    let SelectInputs {
        dominant_profile,
        indoor_roof_fade,
        root,
        f,
        now,
        atmosphere_exposure,
        unit_at,
        sync_stats,
        device,
        queue,
        frame_seq: _,
        frame,
    } = inputs;

    let mut error = None;
    let mut selected = None;
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let sel = particles_select_owned(&mut p_streamer, sync_stats.clone(), dominant_profile.as_ref(), indoor_roof_fade, &root, &f, now, unit_at);
        crate::timeline::ev("early_select_end", 0);
        let hammer: Hammer = p_streamer.casts.iter().flat_map(mp::cast::CastFx::standard_bodies).collect();
        let stencil = mp::stencil_mesh::collect_samples(&p_streamer, &root);
        (sel, (hammer, stencil))
    })) {
        Ok((sel, bodies)) => {
            selected = Some(sel);
            let _ = hammer_tx.send(bodies);
        }
        Err(payload) => {
            error = Some(panic_message(payload));
            let _ = hammer_tx.send((Vec::new(), Vec::new()));
        }
    }

    let Ok(go) = go_rx.recv() else {
        let _ = done_tx.send(LateDone {
            frame,
            p_streamer,
            p_gpu: None,
            p_lit_images: None,
            draws: Vec::new(),
            st: mp::ParticleFrameStats::default(),
            gst: mp::particle_gpu::ParticleGpuStats::default(),
            released: None,
            encode_ns: 0,
            encoded_late: false,
            error,
        });
        return;
    };

    run_update_and_encode(
        frame,
        p_streamer,
        go,
        dominant_profile.as_ref(),
        indoor_roof_fade,
        &root,
        &device,
        &queue,
        &f,
        now,
        atmosphere_exposure,
        unit_at,
        &sync_stats,
        selected,
        error,
        enc_rx,
        done_tx,
    );
}

fn run_update_only(
    p_streamer: Box<mp::ParticleStreamer>,
    p_gpu: Box<mp::particle_gpu::MapParticlesGpu>,
    inputs: UpdateOnlyInputs,
    enc_rx: mpsc::Receiver<EncodeGo>,
    done_tx: mpsc::Sender<LateDone>,
) {
    let _lane = frame_end::Lane::enter_frame(inputs.frame_seq);
    let go = UpdateGo {
        p_gpu,
        p_lit_images: inputs.p_lit_images,
        lit_images: inputs.lit_images,
        first_bank: inputs.first_bank,
        light_grid: inputs.light_grid,
    };
    run_update_and_encode(
        inputs.frame,
        p_streamer,
        go,
        inputs.dominant_profile.as_ref(),
        inputs.indoor_roof_fade,
        &inputs.root,
        &inputs.device,
        &inputs.queue,
        &inputs.f,
        inputs.now,
        inputs.atmosphere_exposure,
        inputs.unit_at,
        &inputs.sync_stats,
        inputs.selected,
        None,
        enc_rx,
        done_tx,
    );
}

#[allow(clippy::too_many_arguments)]
fn run_update_and_encode(
    frame: u64,
    mut p_streamer: Box<mp::ParticleStreamer>,
    go: UpdateGo,
    dominant_profile: Option<&(String, f64)>,
    indoor_roof_fade: f32,
    root: &Path,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    f: &AuthoredFrame,
    now: f64,
    atmosphere_exposure: f32,
    unit_at: Option<[f32; 3]>,
    sync_stats: &mp::ParticleFrameStats,
    selected: Option<(Vec<mp::ParticleDraw>, mp::ParticleFrameStats)>,
    mut error: Option<String>,
    enc_rx: mpsc::Receiver<EncodeGo>,
    done_tx: mpsc::Sender<LateDone>,
) {
    let UpdateGo { mut p_gpu, mut p_lit_images, lit_images, first_bank, light_grid } = go;
    let mut draws = Vec::new();
    let mut st = mp::ParticleFrameStats::default();
    let mut gst = mp::particle_gpu::ParticleGpuStats::default();

    if error.is_none() {
        let belt = crate::frame_upload::worker_belt_on();
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::timeline::ev("early_update_start", 0);
            if belt {
                crate::frame_upload::begin_worker(device, 1 << 20);
            }
            particles_cpu_owned(
                &mut p_streamer,
                &mut p_gpu,
                &mut p_lit_images,
                lit_images,
                first_bank.as_deref().map(|b| b.as_slice()),
                light_grid.as_deref(),
                dominant_profile,
                indoor_roof_fade,
                root,
                device,
                queue,
                f,
                now,
                atmosphere_exposure,
                unit_at,
                sync_stats,
                selected,
            )
        }));
        if belt {
            crate::frame_upload::pause_worker();
        }
        crate::timeline::ev("early_update_end", 0);
        match res {
            Ok(Ok((d, s, g))) => {
                draws = d;
                st = s;
                gst = g;
            }
            Ok(Err(e)) => {
                crate::frame_upload::discard_worker();
                error = Some(e);
            }
            Err(payload) => {
                crate::frame_upload::discard_worker();
                error = Some(panic_message(payload));
            }
        }
    }

    match enc_rx.recv() {
        Ok(EncodeGo::Late(late)) => {
            let mut encode_ns = 0;
            let mut released = None;
            let mut encoded_late = false;
            let encode_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if error.is_some() {
                    crate::frame_upload::discard_worker();
                    late.belt_slot.skip();
                } else {
                    match crate::frame_upload::take_worker() {
                        Some(enc) => late.belt_slot.submit(enc),
                        None => late.belt_slot.skip(),
                    }
                }
                let mut p_enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 particles late") });
                if let Some(ts) = &late.ts_particles {
                    ts.begin(&mut p_enc);
                }
                let t_enc = Instant::now();
                if error.is_none()
                    && let Err(e) = p_gpu.encode_with_caster_depth(&mut p_enc, &late.hdr, &late.hdr_v, &late.depth_v, late.caster_depth.as_ref(), None, &mut gst)
                {
                    error = Some(e.to_string());
                }
                let elapsed_ns = t_enc.elapsed().as_nanos() as u64;
                let flips = crate::hdr_pair::finish_frame(&mut p_enc);
                super::OTHER_FLIPS.store(flips.saturating_sub(late.hair_did_flip), std::sync::atomic::Ordering::Relaxed);
                static LAST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
                if crate::hdr_pair::views().is_some() && LAST.swap(flips, std::sync::atomic::Ordering::Relaxed) != flips {
                    println!(
                        "906 frame {frame}: HDR_PINGPONG {flips} flips ({})",
                        if flips % 2 == 1 { "one copy back into o0" } else { "no copy" }
                    );
                }
                if let Some(ts) = &late.ts_particles {
                    ts.end(&mut p_enc);
                }
                // Always submit ptc_slot so reserved GPU pass timestamps are written before resolve.
                late.ptc_slot.submit(p_enc);
                (elapsed_ns, p_gpu.take_released())
            }));
            match encode_res {
                Ok((elapsed_ns, rel)) => {
                    encode_ns = elapsed_ns;
                    released = Some(rel);
                    encoded_late = true;
                }
                Err(payload) => {
                    crate::frame_upload::discard_worker();
                    if error.is_none() {
                        error = Some(panic_message(payload));
                    }
                }
            }
            let _ = done_tx.send(LateDone {
                frame,
                p_streamer,
                p_gpu: Some(p_gpu),
                p_lit_images: Some(p_lit_images),
                draws,
                st,
                gst,
                released,
                encode_ns,
                encoded_late,
                error,
            });
        }
        Ok(EncodeGo::Sync) => {
            if error.is_some() {
                crate::frame_upload::discard_worker();
            }
            let _ = done_tx.send(LateDone {
                frame,
                p_streamer,
                p_gpu: Some(p_gpu),
                p_lit_images: Some(p_lit_images),
                draws,
                st,
                gst,
                released: None,
                encode_ns: 0,
                encoded_late: false,
                error,
            });
        }
        Err(_) => {
            crate::frame_upload::discard_worker();
            let _ = done_tx.send(LateDone {
                frame,
                p_streamer,
                p_gpu: Some(p_gpu),
                p_lit_images: Some(p_lit_images),
                draws,
                st,
                gst,
                released: None,
                encode_ns: 0,
                encoded_late: false,
                error,
            });
        }
    }
}

pub(crate) fn latch_particle_error(slot: &mut Option<String>, result: Result<(), String>) {
    if let Err(e) = result {
        slot.get_or_insert(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_eligible() -> LateEligibility {
        LateEligibility {
            late_switch: true,
            late_end_allowed: true,
            early_submit: false,
            finisher_early: true,
            frame_end_ab_off: false,
            warlock_outline_inactive: true,
            copy_probe_zero: true,
            body_none: true,
            support_none: true,
            bench_none: true,
            bench_pass_none: true,
            pass_trace_none: true,
            grass_trace_none: true,
            war_cry_trace_off: true,
            shadow_readback_none: true,
            contact_readback_none: true,
        }
    }

    #[test]
    fn late_particles_switch_and_eligibility_matrix() {
        assert!(late_enabled_value(None, None));
        assert!(late_enabled_value(Some("1"), None));
        assert!(late_enabled_value(Some("1"), Some("1")));
        assert!(!late_enabled_value(Some("0"), None));
        assert!(!late_enabled_value(Some(" 0 "), Some("1")));
        assert!(!late_enabled_value(None, Some("0")));
        assert!(!late_enabled_value(Some("1"), Some("0")));

        let base = all_eligible();
        assert!(base.eligible());
        assert!(!LateEligibility { late_switch: false, ..base }.eligible());
        assert!(!LateEligibility { late_end_allowed: false, ..base }.eligible());
        assert!(!LateEligibility { early_submit: true, ..base }.eligible());
        assert!(!LateEligibility { finisher_early: false, ..base }.eligible());
        assert!(!LateEligibility { frame_end_ab_off: true, ..base }.eligible());
        assert!(!LateEligibility { warlock_outline_inactive: false, ..base }.eligible());
        assert!(!LateEligibility { copy_probe_zero: false, ..base }.eligible());
        assert!(!LateEligibility { body_none: false, ..base }.eligible());
        assert!(!LateEligibility { support_none: false, ..base }.eligible());
        assert!(!LateEligibility { bench_none: false, ..base }.eligible());
        assert!(!LateEligibility { bench_pass_none: false, ..base }.eligible());
        assert!(!LateEligibility { pass_trace_none: false, ..base }.eligible());
        assert!(!LateEligibility { grass_trace_none: false, ..base }.eligible());
        assert!(!LateEligibility { war_cry_trace_off: false, ..base }.eligible());
        assert!(!LateEligibility { shadow_readback_none: false, ..base }.eligible());
        assert!(!LateEligibility { contact_readback_none: false, ..base }.eligible());
    }

    #[test]
    fn particle_slot_as_ref_and_as_mut_reflect_lent_state() {
        let mut slot = ParticleSlot::new(42u32);
        assert!(slot.is_present());
        assert_eq!(slot.as_ref(), Some(&42));
        if let Some(v) = slot.as_mut() {
            *v = 99;
        }
        assert_eq!(slot.as_ref(), Some(&99));

        let lent = slot.take();
        assert!(!slot.is_present());
        assert_eq!(slot.as_ref(), None);
        assert_eq!(slot.as_mut(), None);

        slot.put(lent);
        assert!(slot.is_present());
        assert_eq!(slot.as_ref(), Some(&99));
    }

    #[test]
    fn latch_particle_error_preserves_first_error_and_drains() {
        let mut pending: Option<String> = None;
        latch_particle_error(&mut pending, Ok(()));
        assert_eq!(pending, None);

        latch_particle_error(&mut pending, Err("first failure".into()));
        latch_particle_error(&mut pending, Err("second failure".into()));
        assert_eq!(pending.as_deref(), Some("first failure"));
        assert_eq!(pending.take().as_deref(), Some("first failure"));
        assert_eq!(pending, None);
    }
}
