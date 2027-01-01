//! The original GlassMaterial pass (`crate::map_glass`) in the viewer.
//!
//! The programs are prepared ahead: [`preload_programs`] starts them at character select
//! (`client::preload_for_join`) and with the scene's other preloaded programs (`scene::prewarm`); the
//! pass load started with the scene takes them from that process-wide slot and creates its pipelines in parallel, so
//! a glass item dropped at join finds the pass ready. Headless script proofs wait for it (`wait`, beside
//! `water_wait`). The model sets that draw in the Standard props pass queue their glass groups
//! (`map_actor::glass`); the map's own glass placements (`crate::map_glass_env`) load behind the first
//! frame, as the lava placements, and are staged with the lava banks; [`GlassHost::encode`] draws both after the
//! water and lava draws. Any missing input withholds the glass with its reason on the console.
//! Off: `D2R_GLASS=0` (all glass), `D2R_GLASS_ENV=0` (the map placements only).
use crate::map_actor::TerrainWindows;
use crate::map_environment::OriginalSampler;
use crate::map_glass::{GlassPass, programs};
use crate::map_glass_env::{GlassEnv, glass_env_on};
use crate::map_standard::{StandardPipeline, StandardWindow};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

type Job = std::thread::JoinHandle<Result<(GlassPass, Duration), String>>;
type EnvJob = std::thread::JoinHandle<Result<(GlassEnv, Duration), String>>;

/// Start preparing the glass programs for the world of `root` (the viewer root) on their own thread;
/// the glass pass takes them when it loads. `why`: the caller, for the console.
pub fn preload_programs(root: &Path, why: &str) {
    crate::map_glass::preload(&root.join(crate::map_reflections::SHADER_SOURCE_ROOT), &crate::world_device::limits(), why);
}

/// Prepare the glass programs here (no device), so the translator cache
/// holds them before the first world opens. Returns the prepared pair count and the milliseconds taken.
pub fn prepare_programs_cpu(root: &Path) -> Result<(usize, f64), String> {
    let t0 = Instant::now();
    let p = programs(&root.join(crate::map_reflections::SHADER_SOURCE_ROOT), &crate::world_device::limits()).map_err(|e| e.to_string())?;
    if !p.withheld.is_empty() {
        return Err(format!("glass pairs withheld: {:?}", p.withheld));
    }
    Ok((p.programs.len(), t0.elapsed().as_secs_f64() * 1e3))
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct BladeProbe {
    pub samples: Option<(wgpu::Buffer, u32, u32, usize)>,
}

#[cfg(test)]
pub(crate) mod lantern;

pub struct GlassHost {
    #[cfg(test)]
    pub(crate) lantern_probe: Option<lantern::Probe>,
    #[cfg(test)]
    pub(crate) blade_probe: Option<BladeProbe>,
    pub pass: Option<GlassPass>,
    job: Option<Job>,
    /// The map's glass placements.
    pub env: Option<GlassEnv>,
    env_deferred: Option<PathBuf>,
    env_job: Option<EnvJob>,
    failures: crate::map_binder::WorkerFailures,
}

impl GlassHost {
    /// Starts the load (`samplers`: the original sampler table; `root`: the viewer root).
    pub(super) fn start(device: &wgpu::Device, queue: &wgpu::Queue, samplers: &[OriginalSampler], root: PathBuf, failures: crate::map_binder::WorkerFailures) -> Self {
        let mut host = Self {
            #[cfg(test)]
            lantern_probe: None,
            #[cfg(test)]
            blade_probe: None,
            pass: None, job: None, env: None, env_deferred: None, env_job: None, failures };
        if !crate::map_actor::glass::glass_on() {
            return host;
        }
        host.env_deferred = glass_env_on().then(|| root.clone());
        let (device, queue, samplers) = (device.clone(), queue.clone(), samplers.to_vec());
        let job = std::thread::Builder::new().name("906 glass load".into()).spawn(move || -> Result<_, String> {
            let t0 = Instant::now();
            let shader_root = root.join(crate::map_reflections::SHADER_SOURCE_ROOT);
            let programs = programs(&shader_root, &device.limits()).map_err(|e| e.to_string())?;
            let t1 = t0.elapsed();
            let pass = GlassPass::load(&device, &queue, &programs, &samplers, crate::formats::hdr_format()).map_err(|e| e.to_string())?;
            println!("906 glass programs taken after {:.0} ms, pipelines {:.0} ms", t1.as_secs_f64() * 1e3, (t0.elapsed() - t1).as_secs_f64() * 1e3);
            Ok((pass, t0.elapsed()))
        });
        match job {
            Ok(h) => host.job = Some(h),
            Err(e) => println!("906 glass WITHHELD (load thread: {e})"),
        }
        host
    }

    /// `first_frame_pending`: the map placements start loading behind the first frame (as the lava placements).
    pub fn poll(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, first_frame_pending: bool) {
        if !first_frame_pending {
            self.start_env(device, queue);
        }
        if self.job.as_ref().is_some_and(|j| j.is_finished()) {
            self.join();
        }
        if self.env_job.as_ref().is_some_and(|j| j.is_finished()) {
            self.join_env(true);
        }
    }

    fn start_env(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let Some(root) = self.env_deferred.take() else { return };
        let (device, queue) = (device.clone(), queue.clone());
        let job = std::thread::Builder::new().name("906 glass env load".into()).spawn(move || -> Result<_, String> {
            let t0 = Instant::now();
            let places = crate::world_host::generated::forward_places(d2r_map::generation::window_packets::glass::GLASS).map_err(|e| e.to_string())?;
            if places.is_empty() {
                return Err("no GlassMaterial placement in the plan".into());
            }
            let models = d2r_map::generation::model_import::ModelRoots::endless(&root);
            let mut read = |p: &str| -> crate::Result<Vec<u8>> { models.read(p).map_err(|e| crate::Error::Invalid(e.0)) };
            let env = GlassEnv::load(&device, &queue, &mut read, &places).map_err(|e| e.to_string())?;
            Ok((env, t0.elapsed()))
        });
        match job {
            Ok(h) => self.env_job = Some(h),
            Err(e) => println!("906 glass env WITHHELD (load thread: {e})"),
        }
    }

    fn join(&mut self) {
        let Some(job) = self.job.take() else { return };
        match job.join() {
            Ok(Ok((p, elapsed))) => {
                println!("906 glass loaded: {:.0} ms on its worker thread (programs + pipelines)", elapsed.as_secs_f64() * 1e3);
                self.pass = Some(p);
                crate::map_actor::glass::set_consumer(true);
            }
            Ok(Err(e)) => println!("906 glass WITHHELD ({e})"),
            Err(_) => {
                self.failures.record("906 glass load panicked".into());
                println!("906 glass WITHHELD (load thread panicked)");
            }
        }
    }

    fn join_env(&mut self, adopt: bool) {
        let Some(job) = self.env_job.take() else { return };
        match job.join() {
            Ok(Ok((e, elapsed))) if adopt => {
                println!("906 glass env loaded: {} placements in {:.0} ms on its worker thread", e.placements(), elapsed.as_secs_f64() * 1e3);
                self.env = Some(e);
            }
            Ok(Ok(_)) => {}
            Ok(Err(e)) => println!("906 glass env: {e}"),
            Err(_) => {
                self.failures.record("906 glass env load panicked".into());
                println!("906 glass env WITHHELD (load thread panicked)");
            }
        }
    }

    /// The scene stops its worker ingress: no map placement load starts after this.
    pub(super) fn seal(&mut self) {
        self.env_deferred.take();
    }

    /// Headless/script proofs: wait for the load before the first script frame (the programs and the map placements,
    /// started here as the lava wait does).
    pub fn wait(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.start_env(device, queue);
        while self.job.as_ref().is_some_and(|j| !j.is_finished()) {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.join();
        while self.env_job.as_ref().is_some_and(|j| !j.is_finished()) {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.join_env(true);
    }

    /// The world frame's props pass starts: drop draws queued outside it.
    pub fn begin_frame(&self) {
        crate::map_actor::glass::begin_frame();
    }

    /// Stage the map placements (after the lava banks, same canonical setter and cull envelope).
    #[allow(clippy::too_many_arguments)]
    pub fn stage_env(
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
        self.stage_env_clip(device, queue, standard, bank, windows, terrain, frame, cull_xz, None);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stage_env_clip(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> crate::Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        frame: u64,
        cull_xz: Option<[f32; 4]>,
        clip: Option<&crate::map_viewer::M4>,
    ) {
        if self.pass.is_none() {
            return;
        }
        if let Some(e) = self.env.as_mut() {
            if let Err(err) = e.stage_culled_clip(device, queue, standard, bank, windows, terrain, frame, cull_xz, clip) {
                println!("906 glass env WITHHELD (stage: {err})");
                self.env = None;
            }
        }
    }

    /// After the water and lava draws.
    pub fn encode(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture, hdr_v: &wgpu::TextureView, depth_v: &wgpu::TextureView) {
        let env = self.env.as_mut().map(|e| e.take_draws()).unwrap_or_default();
        let Some(p) = self.pass.as_mut() else { return };
        #[cfg(test)]
        if let Some(probe) = self.lantern_probe.as_mut() {
            probe.capture(device, encoder, hdr, depth_v.texture(), p, env);
            return;
        }
        // A single diagnostic frame after the unmodified still. Use the actual
        // queued blade and original pass against this frame's colour and depth.
        #[cfg(test)]
        if let Some(probe) = self.blade_probe.as_mut() {
            let mut draws = crate::map_actor::glass::take_frame();
            draws.retain(|d| d.material.label.split_whitespace().any(|s| s == "crystal_sword_bladeShape"));
            let bytes = match hdr.format() {
                wgpu::TextureFormat::Rg11b10Ufloat => 4u32,
                wgpu::TextureFormat::Rgba16Float => 8,
                _ => return,
            };
            let (w, h) = (hdr.width(), hdr.height());
            let row = (w * bytes).div_ceil(256) * 256;
            let size = u64::from(row) * u64::from(h);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Crystal Sword glass before and after"),
                size: 2 * size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let copy = |encoder: &mut wgpu::CommandEncoder, offset| {
                encoder.copy_texture_to_buffer(
                    hdr.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset,
                            bytes_per_row: Some(row),
                            rows_per_image: Some(h),
                        },
                    },
                    hdr.size(),
                );
            };
            copy(encoder, 0);
            let count = p.encode(device, encoder, hdr, hdr_v, depth_v, draws);
            copy(encoder, size);
            match count {
                Ok(n) if n > 0 => probe.samples = Some((buffer, w, h, bytes as usize)),
                Ok(_) => eprintln!("no Crystal Sword blade draw"),
                Err(e) => eprintln!("Crystal Sword glass encode failed: {e}"),
            }
            return;
        }
        let n_env = env.len();
        match p.encode(device, encoder, hdr, hdr_v, depth_v, env) {
            Ok(n) if n > 0 && p.frames_drawn() == 1 => println!("906 glass first frame: {n} glass draws ({n_env} map placement draws)"),
            Ok(_) => {}
            Err(e) => {
                println!("906 glass WITHHELD (encode: {e})");
                self.pass = None;
                crate::map_actor::glass::set_consumer(false);
            }
        }
    }

    pub fn report(&self) -> Option<serde_json::Value> {
        self.pass.as_ref().map(|p| {
            let mut r = p.report();
            r["env"] = self.env.as_ref().map_or(serde_json::Value::Null, |e| e.report());
            r
        })
    }
}

impl Drop for GlassHost {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            let _ = job.join();
        }
        self.join_env(false);
        crate::map_actor::glass::set_consumer(false);
    }
}
