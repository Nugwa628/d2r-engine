//! world step 5d-2 (monster): the viewer's Scene core moved into the engine (d2r-es viewer scene.rs, with its
//! impl and its #[path] children shadow_trace / early_particles). Edits: paths, pub, and the host calls through
//! scene_hooks (watchdog exit, orb seed, sounds, item effects). The viewer's Scene wraps this one (Deref) with
//! its live Video switch kit, resize state, Backspace reset, Bestiary stage inputs and device recipe.
//! GPU side of the viewer: the 878 traversal host's per-frame orchestration
//! (upload, bind, evict, stage, encode) for the domains that exist on this
//! lineage - original terrain (Terrain53), Standard668 props, 886 environment
//! banks + light grid, 881 grass (programs translated at start; --grass-wgsl = diagnostic override), 880 foliage (feature
//! map-scene) and the 885 original display chain - driven by an arbitrary
//! camera frame instead of the host's scripted path. Domain code is reused
//! unchanged from the library modules; only the orchestration is mirrored
//! (the host keeps it inside `main`; see HANDOFF for the refactor proposal).
//! Particles (887) are not drawn: on this lineage they need the external
//! live_particles probes; the 878d hub's native 899 runtime replaces that.
use super::source::{Any, Source, ms};
use d2r_map::{
    renderer_prep::RendererPrepared,
    streaming::Window,
    streaming_runtime::{self as rt, UploadBudget, Uploads},
};
use crate::map_display as md;
use crate::map_environment as envm;
use crate::map_grass as gr;
use crate::map_standard as sm;
use crate::map_streaming_gpu as gpu;
use crate::map_terrain as t;
use crate::map_viewer::Class;
use crate::map_shadows as sh;
#[path = "shadow_trace.rs"]
pub mod shadow_trace;
#[path = "bench_scene_trace.rs"]
mod bench_scene_trace;
#[path = "bench_pass_trace.rs"]
mod bench_pass_trace;
use crate::map_alpha_threshold as at;
use crate::map_reflections as refl;
use d2r_map::reflective_planes as rp;
use crate::map_particles as mp;
use crate::map_binder as b9;
use crate::map_pieces as pz;
use d2r_map::generation::piece_environment::BoxKey;
use d2r_map::generation::piece_vfx as pv;
use crate::map_atmosphere as atm;
use crate::standard_rock_component::AuthoredFrame;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
#[cfg(feature = "map-scene")]
use crate::map_foliage_stream as fo;
/// The scene target descriptor (Scene::new and a live DLSS SR switch).
/// With the List-2 floor-model depth separation active, the
/// unmarked units (objects, camp object models, missiles) draw after the D0 restore so they keep their
/// unit depth. `D2R_FLOOR_OBJECTS=0` = former order (objects before the restore; their depth is lost).
/// The List-0 AlphaThreshold key 4 joins the D0 prepass (`D2R_AT_D0=0` = former).
fn at_d0() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_AT_D0").map_or(true, |v| v.trim() != "0");
        println!("regress at_d0: {} (D2R_AT_D0=0 = former D0 without the alpha-tested List-0 depth)", if on { "ON" } else { "OFF" });
        on
    })
}
/// The world StandardBlend / DetailNormal passes draw before the D0 capture (`D2R_EXTRA_D0=0` = former).
fn extra_d0() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_EXTRA_D0").map_or(true, |v| v.trim() != "0");
        println!("regress extra_d0: {} (D2R_EXTRA_D0=0 = former: world StandardBlend / DetailNormal drawn after the D0 capture)", if on { "ON" } else { "OFF" });
        on
    })
}
fn objects_after_d0() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_FLOOR_OBJECTS").map_or(true, |v| v.trim() != "0");
        println!("regress floor objects: {}", if on { "objects draw after the floor D0 restore (List-1 depth kept; D2R_FLOOR_OBJECTS=0 = former order)" } else { "OFF: former order (objects before the D0 restore)" });
        on
    })
}

pub fn scene_target(device: &wgpu::Device, format: wgpu::TextureFormat, label: &str, ext: [u32; 2]) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: ext[0], height: ext[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING | if label.starts_with("906 HDR o0") && crate::hdr_pair::on() { wgpu::TextureUsages::COPY_DST } else { wgpu::TextureUsages::empty() },
        texture_binding_view_dimension: None,
        view_formats: &[],
    })
} // Live Video settings (DLSS SR, AA, AO, Perspective) between two frames, scene/live.rs

pub const TS_RING: usize = 4;

/// The reason of the device loss (set once by the device-lost callback). After a loss any
/// GPU call may fail; `main` turns a panic of the frame thread after the loss into one FATAL line and
/// the normal exit path (no retry: the run ends).
pub static DEVICE_LOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
static HEALTH_HOOK: std::sync::RwLock<Option<fn(&str)>> = std::sync::RwLock::new(None);
#[cfg(test)]
pub(crate) static HEALTH_HOOK_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[derive(Default)]
pub struct Health {
    pub events: Mutex<Vec<String>>,
}
impl Health {
    /// Registers a process-wide callback invoked on every [`Health::mark`] message outside internal locks.
    pub fn set_hook(hook: fn(&str)) {
        *HEALTH_HOOK.write().unwrap_or_else(|p| p.into_inner()) = Some(hook);
    }
    /// Clears the process-wide [`Health::mark`] callback.
    pub fn clear_hook() {
        *HEALTH_HOOK.write().unwrap_or_else(|p| p.into_inner()) = None;
    }
    pub fn mark(&self, s: String) {
        eprintln!("906HEALTH {s}");
        self.events.lock().unwrap_or_else(|p| p.into_inner()).push(s.clone());
        let hook = *HEALTH_HOOK.read().unwrap_or_else(|p| p.into_inner());
        if let Some(hook) = hook {
            hook(&s);
        }
    }
    pub(super) fn install(dev: &Device) -> Arc<Self> {
        let health = Arc::new(Health::default());
        {
            let h = health.clone();
            #[cfg(windows)]
            crate::loss::prepare(&dev.device, dev.info.vendor, dev.info.device);
            dev.device.on_uncaptured_error(Arc::new(move |e| {
                #[cfg(windows)]
                crate::loss::note(&e.to_string());
                h.mark(format!("uncaptured: {e}"))
            }));
            let h = health.clone();
            dev.device.set_device_lost_callback(move |r, m| {
                let _ = DEVICE_LOST.set(format!("{r:?}: {m}"));
                h.mark(format!("device lost {r:?}: {m}"));
                if !matches!(r, wgpu::DeviceLostReason::Destroyed) {
                    let why = format!("{r:?}: {m}");
                    crate::card_lost::note(why.clone());
                    #[cfg(windows)]
                    crate::loss::block(&why);
                }
            });
        }
        health
    }
    pub(super) fn checked_events(&self) -> Result<(),String> {
        let events=self.events.lock().map_err(|_|"device health poisoned".to_string())?;
        if events.is_empty(){Ok(())}else{Err(format!("device health: {}",events.join("; ")))}
    }
    pub fn first(&self) -> Option<String> {
        self.events.lock().ok().and_then(|e| e.first().cloned())
    }
}
// SAFETY: the viewer owns device creation and installs both the uncaptured
// error and device-lost callbacks; events are sticky for the run.
unsafe impl gpu::DeviceHealth for Health {
    fn check(&self) -> rt::Result<()> {
        let e = self.events.lock().map_err(|_| rt::Error::Worker("health poisoned".into()))?;
        if let Some(first) = e.first() {
            return Err(rt::Error::Worker(format!("sticky device health: {first}")));
        }
        Ok(())
    }
}

pub struct Device {
    pub instance: wgpu::Instance,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub info: wgpu::AdapterInfo,
    #[cfg(feature = "map-scene")]
    pub owner: Arc<crate::precise_stage::PreciseOwner>,
}
/// world step 1 HOOK (monster): the device limits live in the engine (crate::world_device, moved
/// unchanged); this entry point stays for its callers.
pub fn limits_dev() -> wgpu::Limits {
    crate::world_device::limits()
}
/// 908-int4 AUTHORED allocator policy (placement only, no rendering change): suballocation
/// blocks of D2R_MEMBLOCK_MIB (default 16 MiB; 0 = wgpu's Performance 128-256 MiB).
/// gpu-allocator gives every resource larger than the block its own heap, freed with the
/// resource, so per-window grass inputs/records/atlas and large upload-store resources no
/// longer pin partly used 256 MiB blocks (int3 run 6: reserved crept 14.25 -> 15.75 GiB at
/// flat ~12 GiB allocated until the process passed its VRAM budget). Same hint on Vulkan.
pub fn memory_hints() -> wgpu::MemoryHints {
    crate::world_device::memory_hints() // world step 1 HOOK (monster): moved unchanged to the engine
}
// world step 2 HOOK (monster): the host limits (upload ledger, VRAM guard, idle keep), the terrain ring order and
// the frame watchdog live in the engine (crate::world_limits, moved unchanged with their tests); same names here.
pub use crate::world_limits::{
    LEDGER_ENTRIES_PER_WINDOW, upload_ledger_hint, window_resource_limit, VRAM_WINDOW_EST, vram_window_est, vram_window_est_at, VRAM_BASE_RESERVE, VRAM_WINDOWS_MIN, UPLOAD_STALL_S, FRAME_HANG_S, GPU_IDLE_KEEP_WINDOWS, GPU_IDLE_KEEP_HEADROOM, gpu_idle_keep, idle_evictions, vram_window_cap, window_admitted, yields_slot, heartbeat_waiting, FRAME_HOLD_S, WatchdogHold, TERRAIN_RING_MIN, TERRAIN_RING_MAX, terrain_ring_windows, TerrainDrawOrder, terrain_draw_order, eye_of,
};

pub struct SceneArgs {
    pub root: PathBuf,
    pub stage_export: PathBuf,
    pub grass_wgsl: PathBuf,
    pub backend: String,
    pub gpu_windows: usize,
    pub evict_after: u64,
    pub upload_mib: u64,
    pub upload_dest_mib: u64,
    /// 908-int4 AUTHORED residency budget check headroom (MiB, 0 = off).
    pub vram_headroom_mib: u64,
    pub upload_ms: f64,
    pub foliage: bool,
    /// AUTHORED viewer performance cap: foliage only for the N drawn windows
    /// nearest the eye (0 = every drawn window, the faithful default).
    pub foliage_windows: usize,
    pub shadows: bool,
    pub ppr: bool,
    pub particle_lit: bool,
    /// Original player unit light (901) placed at the camera focus (no player in free fly).
    pub unit_light: bool,
    /// parts B1.2a: Standard rows from the GPU asset cache (`--model-source instances`).
    pub model_source_instances: bool,
    /// `--clock-start slot,frac` (as traversal); None = allocated clock (tick 0).
    pub clock_start: Option<(d2r_map::environment::TimeOfDay, f64)>,
    /// 908 `--generated`: piece assemblies for the per-piece environment, map VFX,
    /// object effects and reflective planes of windows streamed in and out
    /// (`map_pieces`). None = the pinned region-5 assembly path (unchanged).
    pub generated_pieces: Option<pz::PieceSource>,
    /// arrow `--play`: live exp orbs (original 904 orb programs, host simulation).
    pub live_orbs: bool,
    // diablo player actor (bounded block): `--play` draws the installed Sorceress at the player.
    pub player_actor: bool,
    /// The upload stall guard
    /// exits only in headless/script proofs (true); window play prints the stall once per
    /// UPLOAD_STALL_S and keeps running (false).
    pub upload_stall_fatal: bool,
    /// prep P2: start work done on a thread while the map built (None = everything here).
    pub prewarm: Option<Prewarm>,
}

/// prep P2 (B12 start-up time): the scene's start work that depends on neither
/// the seed plan nor the GPU device, run on a thread from the viewer's t0 while the map builds
/// (block 1, ~10 s on the test machine): the program translations of the terrain, standard,
/// reflection, shadow, AlphaThreshold, display and atmosphere passes, and in generated mode the
/// particle catalogue with its pair translations. `Scene::new` takes each result instead of
/// preparing it again; an absent or failed one is prepared there as before (a failure prints and
/// is retried, so errors read the same). Nothing else changes: same inputs, same programs.
pub struct Prewarm {
    pub programs: JobSlot<Arc<t::TerrainPrograms>>,
    pub standard: JobSlot<Arc<sm::StandardProgram>>,
    pub refl: JobSlot<Arc<refl::ReflectionPrograms>>,
    pub caster: JobSlot<sh::CasterPrograms>,
    pub alpha: JobSlot<at::AlphaThresholdPrograms>,
    pub terrain_shadow: JobSlot<sh::TerrainShadowProgram>,
    /// Prepared against `limits_dev()` (the limits the device is opened with; checked in `Scene::new`).
    pub display: JobSlot<Arc<md::DisplayPrograms>>,
    pub atmosphere: JobSlot<Arc<atm::AtmospherePrograms>>,
    /// prep B12: SMAA/ASSAO programs (CPU Iridia lifts, 0.6-1.2 s) for the D2R_ANTIALIASING/D2R_AMBIENT_OCCLUSION settings; None when off.
    pub smaa: JobSlot<Arc<crate::map_smaa::SmaaPrograms>>,
    pub assao: JobSlot<crate::map_assao::AssaoPrograms>,
    /// Generated mode: the particle catalogue; its pairs are translated ahead (`particle_gpu`).
    /// prep #1a: with the GPU core built on the same thread when the device came (particles).
    pub particles: JobSlot<Particles>,
    /// prep #1a: `Scene::new` hands the device to the particle item here (closed when this set drops).
    pub device: Option<super::particles::CloseOnDrop<(wgpu::Device, wgpu::Queue)>>,
    /// prep split: (item, its own ms, done ms after `started`, ms `Scene::new` waited for it).
    pub log: Vec<(&'static str, f64, f64, f64)>,
}

/// prep #1a: the particle item's result: the catalogue and, when the device came, the GPU core
/// (result, own ms, ms the thread waited for the device).
pub struct Particles {
    pub catalogue: Arc<mp::Catalogue>,
    pub core: Option<(Result<mp::particle_gpu::Core, String>, f64, f64)>,
}

/// prep split (root 22:58): one prewarm item's result (None = not needed with these settings),
/// its own wall ms and when it was done (ms after the prewarm start).
pub type Out<T> = (Option<Result<T, String>>, f64, f64);
pub enum Item<T> {
    Pending(std::thread::JoinHandle<Out<T>>),
    Host(crate::host_jobs::Job<Out<T>>),
    Done(Out<T>),
}
pub type JobSlot<T> = Option<Item<T>>;
impl<T> Item<T> {
    pub fn join(self, what: &str) -> Out<T> {
        match self {
            Item::Pending(h) => {
                // start: the main thread keeps the window answering while it waits.
                while !h.is_finished() && crate::world_host::scene_hooks::wait_tick(what) {} // world step 5c HOOK (viewer: progress::wait_tick)
                h.join().unwrap_or_else(|_| (Some(Err("start thread panic".into())), 0., 0.))
            }
            Item::Host(h) => {
                while !h.is_finished() && crate::world_host::scene_hooks::wait_tick(what) {}
                h.join().unwrap_or_else(|_| (Some(Err("start thread panic".into())), 0., 0.))
            }
            Item::Done(o) => o,
        }
    }
}
pub fn error_string(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn spawn<T: Send + 'static>(what: &str, started: Instant, f: impl FnOnce() -> Option<Result<T, String>> + Send + 'static) -> JobSlot<T> {
    let h = crate::host_jobs::Builder::new().name(format!("906-prewarm {what}")).spawn(move || {
        let t = Instant::now();
        let r = f();
        (r, ms(t.elapsed()), ms(started.elapsed()))
    });
    Some(match h {
        Ok(crate::host_jobs::Job::Native(h)) => Item::Pending(h),
        Ok(h) => Item::Host(h),
        Err(e) => Item::Done((Some(Err(format!("start thread: {e}"))), 0., 0.)),
    })
}
/// D2R_PREWARM_SPLIT=0: the item is waited for now (the route before the split); returns its done ms.
pub fn settle<T>(slot: &mut JobSlot<T>) -> f64 {
    let o = match slot.take() {
        None => return 0.,
        Some(i) => i.join("the start items"),
    };
    let done = o.2;
    *slot = Some(Item::Done(o));
    done
}
impl Prewarm {
    /// D2R_PREWARM_SPLIT=0: waits for every item here; returns the last item's done ms.
    pub fn join_all(&mut self) -> f64 {
        [
            settle(&mut self.programs),
            settle(&mut self.standard),
            settle(&mut self.refl),
            settle(&mut self.caster),
            settle(&mut self.alpha),
            settle(&mut self.terrain_shadow),
            settle(&mut self.display),
            settle(&mut self.atmosphere),
            settle(&mut self.smaa),
            settle(&mut self.assao),
            settle(&mut self.particles),
        ]
        .into_iter()
        .fold(0., f64::max)
    }
}
impl Drop for Prewarm {
    /// prep split: one line with each item's laps once `Scene::new` is done with the items.
    fn drop(&mut self) {
        if self.log.is_empty() {
            return;
        }
        let waited: f64 = self.log.iter().map(|l| l.3).sum();
        let items = self.log.iter().map(|(w, own, done, wait)| format!("{w} {own:.0}/{done:.0}/{wait:.0}")).collect::<Vec<_>>().join("; ");
        println!("906 START prewarm split: Scene::new waited {waited:.0} ms in all; item own/done-after-start/waited ms: {items}");
        let (made, reused) = crate::shader_checks::memo_counts();
        println!("906 START module memo: {made} WGSL modules made, {reused} taken from the device's memo so far in this process (D2R_SHADER_MODULE_MEMO=0: all made anew)");
    }
}

/// Inputs of [`prewarm`] (all known from the command line at t0).
pub struct PrewarmArgs {
    pub root: PathBuf,
    pub stage_export: PathBuf,
    pub backend: String,
    pub generated: bool,
    pub live_orbs: bool,
    pub player_actor: bool,
    pub particle_lit: bool,
    /// The Act IV level whose `lava_fx` families load (`lava_fx::level_with_fx`).
    pub lava_fx: Option<u32>,
}

/// prep P2: start the source-independent scene work (see [`Prewarm`]); split (root 22:58):
/// every item on its own thread, taken by `Scene::new` where it needs it.
pub fn prewarm(p: PrewarmArgs) -> Prewarm {
    let started = Instant::now();
    let limits = limits_dev();
    // The glass programs with the other preloaded programs (nothing when character select started
    // them already); the glass pass takes them from the process-wide slot.
    super::glass::preload_programs(&p.root, "scene prewarm");
    let (root, export, backend) = (p.root.clone(), p.stage_export.clone(), p.backend.clone());
    let r = || root.clone();
    let b = || backend.clone();
    let l = || limits.clone();
    // prep #1b HOOK (order): the AlphaThreshold item starts first; the particle catalogue's
    // translate/decode step waits for it (D2R_ALPHA_FIRST=0: every item at once, as before).
    // By default only in a build that translates in-process (order module note).
    let alpha_gate = super::order::alpha_first().then(super::order::Gate::new);
    let alpha = {
        let (b, open) = (b(), alpha_gate.clone().map(super::order::OpenOnDrop));
        spawn("AlphaThreshold programs", started, move || {
            let _open = open;
            d2r_map::generation::window_packets::packet::alpha_threshold_in_bank().then(|| at::AlphaThresholdPrograms::prepare(&b).map_err(error_string))
        })
    };
    // prep #1a HOOK (particles): the device hand-over for the particle item (D2R_PARTICLE_PREWARM=0: none).
    let device = (p.generated && super::particles::particle_prewarm()).then(|| super::particles::CloseOnDrop(super::particles::HandOver::new()));
    let device_rx = device.as_ref().map(|c| c.0.clone());
    Prewarm {
        alpha,
        device,
        programs: {
            let r = r();
            spawn("terrain programs", started, move || Some(t::TerrainPrograms::prepare(&r).map_err(error_string)))
        },
        standard: {
            let (r, x) = (r(), export.clone());
            spawn("standard program", started, move || Some(crate::standard_translate::viewer_program(&r, &x).map_err(error_string)))
        },
        refl: {
            let r = r();
            spawn("reflection programs", started, move || Some(refl::ReflectionPrograms::prepare_at(&r, crate::world_host::extent::scene_ext()).map_err(error_string)))
        },
        caster: {
            let (r, b) = (r(), b());
            spawn("caster programs", started, move || Some(sh::CasterPrograms::prepare(&r, &b).map_err(error_string)))
        },
        terrain_shadow: {
            let r = r();
            spawn("terrain shadow program", started, move || Some(sh::TerrainShadowProgram::prepare(&r).map_err(error_string)))
        },
        display: {
            let (r, l) = (r(), l());
            spawn("display programs", started, move || Some(md::DisplayPrograms::prepare(&r, &l).map_err(error_string)))
        },
        atmosphere: {
            let (r, l) = (r(), l());
            spawn("atmosphere programs", started, move || Some(atm::AtmospherePrograms::prepare(&r, &l).map_err(error_string)))
        },
        smaa: {
            let (r, l) = (r(), l());
            spawn("SMAA programs", started, move || {
                use crate::map_smaa::{AaMode, SmaaPrograms};
                matches!(AaMode::from_env(), Ok(m) if m != AaMode::Off).then(|| SmaaPrograms::prepare(&r, &l).map_err(error_string))
            })
        },
        assao: {
            let (r, l) = (r(), l());
            spawn("ASSAO programs", started, move || {
                use crate::map_assao::{AoQuality, AssaoPrograms};
                match AoQuality::from_env() {
                    Ok(q) if q != AoQuality::Off => Some(AssaoPrograms::prepare(&r, &l, q).map_err(error_string)),
                    _ => None,
                }
            })
        },
        particles: if p.generated {
            let r = r();
            let (live_orbs, player_actor, lit) = (p.live_orbs, p.player_actor, p.particle_lit);
            let gate = alpha_gate.clone();
            spawn("particle catalogue", started, move || {
                Some((|| {
                    let c = generated_particle_catalogue(&r, live_orbs, player_actor, lit, p.lava_fx)?;
                    if let Some(g) = gate {
                        let waited = g.wait();
                        println!("906 START prewarm order: particle translate/decode started after the AlphaThreshold programs (waited {waited:.0} ms; D2R_ALPHA_FIRST=0 off)");
                    }
                    mp::particle_gpu::translate_pairs_ahead(&c, &r);
                    // prep #1a HOOK: the GPU core (everything but the soft depth view) once the device is here.
                    let core = device_rx.and_then(|h| {
                        let (d, waited) = h.wait();
                        let (device, queue) = d?;
                        let t0 = Instant::now();
                        let core = mp::particle_gpu::MapParticlesGpu::prepare_core(&device, &queue, &r, &c, t::HOST_DEPTH.compare(), crate::world_host::extent::scene_ext()).map_err(error_string);
                        Some((core, ms(t0.elapsed()), waited))
                    });
                    Ok(Particles { catalogue: c, core })
                })())
            })
        } else {
            None
        },
        log: Vec::new(),
    }
}

/// The front-end stage's particle start work on a thread beside the device and the scene:
/// the stage catalogue (with the stage's preloaded programs), its pair translations and texture decodes (several
/// threads), then the GPU core once `Scene::new` hands the device over (the world's particle item, `particles`).
/// In the profiled open this was one serial 1.28 s lap of `Scene::new` (PNG decodes 0.4 s on the open thread).
/// Called after every stage was built (the catalogue keeps the programs the stages place). Same inputs, same
/// programs; a failed item is prepared in `Scene::new` as before.
pub(super) fn stage_prewarm(root: &Path, mut preload: super::frontend::fx::StagePreload) -> Prewarm {
    let started = Instant::now();
    let device = super::particles::CloseOnDrop(super::particles::HandOver::new());
    let device_rx = device.0.clone();
    let r = root.to_path_buf();
    let particles = spawn("stage particle catalogue", started, move || {
        Some((|| {
            let c = catalogue_with_preload(&r, false, false, true, None, Some(&mut preload))?;
            mp::particle_gpu::translate_pairs_ahead(&c, &r);
            let (d, waited) = device_rx.wait();
            let core = d.map(|(device, queue)| {
                let t0 = Instant::now();
                let core = mp::particle_gpu::MapParticlesGpu::prepare_core(&device, &queue, &r, &c, t::HOST_DEPTH.compare(), crate::world_host::extent::scene_ext()).map_err(error_string);
                (core, ms(t0.elapsed()), waited)
            });
            Ok(Particles { catalogue: c, core })
        })())
    });
    Prewarm {
        programs: None,
        standard: None,
        refl: None,
        caster: None,
        alpha: None,
        terrain_shadow: None,
        display: None,
        atmosphere: None,
        smaa: None,
        assao: None,
        particles,
        device: Some(device),
        log: Vec::new(),
    }
}

/// Take a prepared start result: Ok = use it; a failure is printed and prepared again by the caller
/// (same error path as without the start thread). prep split: waits for the item's thread here.
pub fn take<T>(slot: &mut JobSlot<T>, log: &mut Vec<(&'static str, f64, f64, f64)>, what: &'static str) -> Option<T> {
    let t = Instant::now();
    let (r, own, done) = slot.take()?.join(what);
    log.push((what, own, done, ms(t.elapsed())));
    match r? {
        Ok(v) => Some(v),
        Err(e) => {
            println!("906 prewarm {what} failed on the start thread ({e}); prepared again");
            None
        }
    }
}

const COMMON_CATALOGUE_ENVS: &[&str] = &[
    "D2R_CAST_DIRECT_PVM",
    "D2R_PREPARED",
    "D2R_PREPARED_DIR",
    "D2R_PARTICLE_RELEASE",
    "D2R_WATER_MESH_TINT",
    "D2R_DMESH_COLORS",
    "D2R_DMESH_SRGB",
    "D2R_SHAPE_FRAME",
    "D2R_PVM_BOOL_DEFAULTS",
    "D2R_PVM_DECL_DEFAULTS",
    "D2R_PVM_DECL_FIRST",
    "D2R_PVM_DECL_FIRST_SCOPE",
];

const BASE_CATALOGUE_ENVS: &[&str] = &[
    "D2R_CAMP",
    "D2R_CAMP_LIT",
    "D2R_CAMP_FASTLIT",
    "D2R_CAMP_DIRECT_PVM",
    "D2R_PLACED",
    "D2R_CAMP_LIGHTONLY",
    "D2R_MAP_NATIVE_AXES",
    "D2R_OBJECT_FX",
    "D2R_OBJECT_DIRECT_PVM",
    "D2R_OBJECT_LAZY_BIND",
    "D2R_OBJECT_FX_ONLY",
    "D2R_OBJECT_HOST",
    "D2R_RED_PORTAL_FX",
    "D2R_SHRINE_FX",
    "D2R_FOREST_ALTAR_FX",
    "D2R_OBJFX_OMIT_UNPORTED",
    "D2R_OBJECT_PACKED",
    "D2R_OBJECT_STATES",
    "D2R_OBJECT_STATE_TRANSITION",
    "D2R_STANDARD_MESH_ALBEDO",
    "D2R_SOFT_BILLBOARD",
    "D2R_VIS_SCREEN",
    "D2R_VIS_DIRECT_PVM",
    "D2R_RAIN",
    "D2R_SNOW",
    "D2R_RAIN_DIRECT_PVM",
    "D2R_CORE_DIRECT_PVM",
    "D2R_MONSTERS",
    "D2R_MONSTER_KINDFALLEN1",
    "D2R_MONSTER_TORCH",
    "D2R_TORCH_DIRECT_PVM",
    "D2R_ACTOR_AMBIENT_FX",
    "D2R_ACTOR_AMBIENT_DIRECT_PVM",
    "D2R_ORB_SKULL_RECOLOUR",
];

const LAVA_CATALOGUE_ENVS: &[&str] = &[
    "D2R_LAVA_FX",
    "D2R_LAVA_BURST_SLOTS",
    "D2R_FORTRESS_OBJECTS",
    "D2R_RIVER_BRAZIERS",
    "D2R_LAVA_DIRECT_PVM",
];

fn snapshot_envs(slices: &[&[&str]]) -> Vec<Option<String>> {
    slices.iter().flat_map(|s| s.iter()).map(|k| std::env::var(k).ok()).collect()
}

fn catalogue_source_identity(root: &Path) -> (bool, Option<PathBuf>, PathBuf) {
    match d2r_assets::gamefiles::active() {
        Some(gf) => (true, Some(gf.mirror().to_path_buf()), root.to_path_buf()),
        None => (false, None, root.to_path_buf()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BaseCacheKey {
    gamefiles_active: bool,
    gamefiles_mirror: Option<PathBuf>,
    root: PathBuf,
    p_keys: BTreeSet<String>,
    live_orbs: bool,
    player_actor: bool,
    lit: bool,
    camp: bool,
    object_fx_wanted: bool,
    engine_item_fx: bool,
    env: Vec<Option<String>>,
}

impl BaseCacheKey {
    fn capture(
        root: &Path,
        p_keys: &BTreeSet<String>,
        live_orbs: bool,
        player_actor: bool,
        lit: bool,
        camp: bool,
        object_fx_wanted: bool,
        engine_item_fx: bool,
    ) -> Self {
        let (gamefiles_active, gamefiles_mirror, root) = catalogue_source_identity(root);
        Self {
            gamefiles_active,
            gamefiles_mirror,
            root,
            p_keys: p_keys.clone(),
            live_orbs,
            player_actor,
            lit,
            camp,
            object_fx_wanted,
            engine_item_fx,
            env: snapshot_envs(&[COMMON_CATALOGUE_ENVS, BASE_CATALOGUE_ENVS]),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LavaCacheKey {
    gamefiles_active: bool,
    gamefiles_mirror: Option<PathBuf>,
    root: PathBuf,
    lit: bool,
    lava_bucket: super::lava_fx::LavaBucket,
    env: Vec<Option<String>>,
}

impl LavaCacheKey {
    fn capture(root: &Path, lit: bool, lava_bucket: super::lava_fx::LavaBucket) -> Self {
        let (gamefiles_active, gamefiles_mirror, root) = catalogue_source_identity(root);
        Self {
            gamefiles_active,
            gamefiles_mirror,
            root,
            lit,
            lava_bucket,
            env: snapshot_envs(&[COMMON_CATALOGUE_ENVS, LAVA_CATALOGUE_ENVS]),
        }
    }
}

static BASE_CATALOGUE_CACHE: super::particles::SingleSlotCache<BaseCacheKey, Arc<mp::Catalogue>> =
    super::particles::SingleSlotCache::new();
static LAVA_CATALOGUE_CACHE: super::particles::SingleSlotCache<LavaCacheKey, Arc<mp::Catalogue>> =
    super::particles::SingleSlotCache::new();

/// Clears cached world particle catalogues so the next world open rebuilds from scratch.
pub fn clear_particle_catalogue_cache() {
    BASE_CATALOGUE_CACHE.clear();
    LAVA_CATALOGUE_CACHE.clear();
}

/// 908 generated: the particle catalogue (every qualified original recording, orbs, skull flights,
/// Diablo casts, camp extension). Moved here unchanged from `Scene::new` (prep P2).
pub fn generated_particle_catalogue(root: &Path, live_orbs: bool, player_actor: bool, lit: bool, lava_fx: Option<u32>) -> Result<Arc<mp::Catalogue>, String> {
    catalogue_with_preload(root, live_orbs, player_actor, lit, lava_fx, None)
}

fn catalogue_with_preload(root: &Path, live_orbs: bool, player_actor: bool, lit: bool, lava_fx: Option<u32>, preload: Option<&mut super::frontend::fx::StagePreload>) -> Result<Arc<mp::Catalogue>, String> {
    // 908 generated: every qualified original recording (BUNDLES); window
    // placements enter/leave with the generated catalogue (ParticleStreamer::set_window).
    let mut p_keys: BTreeSet<String> = mp::BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
    if live_orbs {
        p_keys.extend(mp::experience_orbs::ORB_BUNDLES.iter().map(|(k, _)| k.to_string()));
        // Skull flights are recorded-frame draws (NativeSet skips the skull
        // keys like the orb programs; a missing recorded bundle withholds only that flight).
        p_keys.extend(mp::skull::skull_keys().map(str::to_owned));
    }
    // diablo avatar casts (bounded block): DiabFire 195 needs the Flame Circle bundle; absent = cast effect withheld.
    if player_actor {
        for (k, dir) in mp::diablo::DIABLO_BUNDLES {
            if mp::diablo::bundle_available(root, dir) {
                p_keys.insert(k.to_string());
            } else {
                println!("906 skill DiabFire effect WITHHELD (unresolved input: {dir})");
            }
        }
    }
    // The front-end stage loads only the placed and camp programs its preset places (all elsewhere).
    let camp = crate::stage_policy::retain_map_particles(&mut p_keys, super::camp::fx::PROGRAMS.iter().map(|p| p.0));
    // start: a stop request ends the catalogue between its parts (and inside them, d2r_assets::stop).
    let stopped = || if d2r_assets::stop::requested() { Err(d2r_assets::stop::STOPPED.to_string()) } else { Ok(()) };
    // start: the cast and buff extensions only add their own programs (`or_insert`), so they load
    // on a second thread while the base catalogue loads; merged afterwards in the old order (base, camp,
    // casts, buffs; the first key wins as before). D2R_CATALOGUE_PARALLEL=0: one after the other.
    // The connected client loads a cached cast entry after the first frame too.
    let late = !player_actor && super::client::cast_catalogue() && mp::castbg::late_on();
    let extensions = |cat: &mut mp::Catalogue| {
        // An entry that needs a conversion is prepared after the first frame.
        if !mp::castbg::start_late(root, late) {
            mp::cast::extend_catalogue_lazy(cat, root);
        }
    };
    // The connected client host loads the cast and buff programs without the viewer's player path.
    let casts = player_actor || super::client::cast_catalogue();
    let keep_on = super::particles::catalogue_keep_on();
    if !keep_on {
        clear_particle_catalogue_cache();
    }
    let object_fx_wanted = crate::stage_policy::object_fx_wanted();
    let engine_item_fx = super::item_fx::engine_item_fx_on();
    let lava_bucket = lava_fx.and_then(super::lava_fx::bucket_for);
    let can_cache = keep_on
        && preload.is_none()
        && !crate::stage_policy::stage_active()
        && !super::frontend::fx::enabled()
        && camp
        && !d2r_assets::mod_hooks::has_global_asset_hooks()
        && (lava_fx.is_none() || lava_bucket.is_some());
    let base_key = can_cache.then(|| BaseCacheKey::capture(root, &p_keys, live_orbs, player_actor, lit, camp, object_fx_wanted, engine_item_fx));
    let lava_key = can_cache.then(|| lava_bucket.map(|b| LavaCacheKey::capture(root, lit, b))).flatten();
    if let Some(ref bkey) = base_key {
        if let Some(cached_base) = BASE_CATALOGUE_CACHE.get(bkey) {
            let t_hit = Instant::now();
            if camp && object_fx_wanted {
                super::object_fx::on_catalogue_cache_hit(root, lit);
            }
            stopped()?;
            let cached_lava = match (lava_bucket, lava_key) {
                (Some(bucket), Some(lkey)) => {
                    if let Some(hit) = LAVA_CATALOGUE_CACHE.get(&lkey) {
                        Some(hit)
                    } else {
                        let mut part = mp::Catalogue { effects: BTreeMap::new() };
                        super::lava_fx::extend_catalogue_bucket(&mut part, root, lit, bucket);
                        stopped()?;
                        let part = Arc::new(part);
                        LAVA_CATALOGUE_CACHE.put(lkey, Arc::clone(&part));
                        Some(part)
                    }
                }
                _ => None,
            };
            stopped()?;
            let need_cast_lazy = casts && !mp::castbg::start_late(root, late);
            stopped()?;
            let out = if cached_lava.is_none() && !need_cast_lazy {
                cached_base
            } else {
                let mut effects = cached_base.effects.clone();
                if let Some(lava) = cached_lava {
                    super::particles::merge_first_wins(&mut effects, lava.effects.iter().map(|(k, v)| (k.clone(), Arc::clone(v))));
                }
                let mut cat = mp::Catalogue { effects };
                if need_cast_lazy {
                    mp::cast::extend_catalogue_lazy(&mut cat, root);
                }
                stopped()?;
                Arc::new(cat)
            };
            println!(
                "906 particle catalogue (loadperf): kept base reused ({} effects) in {:.1} ms ({}=0: rebuild)",
                out.effects.len(),
                t_hit.elapsed().as_secs_f64() * 1e3,
                super::particles::CATALOGUE_KEEP_ENV
            );
            return Ok(out);
        }
    }
    let parallel = casts && std::env::var("D2R_CATALOGUE_PARALLEL").map_or(true, |v| v != "0");
    let t0 = std::time::Instant::now();
    let (base, ext) = std::thread::scope(|s| {
        let ext = parallel.then(|| {
            std::thread::Builder::new()
                .name("cast/buff catalogue".into())
                .spawn_scoped(s, || {
                    let mut ext = mp::Catalogue { effects: BTreeMap::new() };
                    extensions(&mut ext);
                    (ext, t0.elapsed().as_secs_f64())
                })
                .expect("cast/buff catalogue thread")
        });
        let base = (|| -> Result<(mp::Catalogue, Option<mp::Catalogue>), String> {
            // The camp, lava, server object, vis and weather extensions only add their
            // own programs (`or_insert`), so each loads on its own thread into its own catalogue beside the placed
            // bundles and is merged in the old order (the first key wins as before). They were one serial lap of the
            // catalogue thread (4.4 s of 4.9 s measured). D2R_CATALOGUE_PARTS=0: one after the other, as before.
            type Part<'a> = (&'static str, Box<dyn FnOnce(&mut mp::Catalogue) -> Vec<String> + Send + 'a>);
            let camp_on = camp && std::env::var("D2R_CAMP").map_or(true, |v| v != "0"); // Camp
            let camp_lit = lit && std::env::var("D2R_CAMP_LIT").map_or(true, |v| v != "0");
            let mut before: Vec<Part> = Vec::new(); // before the front-end and actor extensions
            if camp_on {
                before.push(("camp", Box::new(move |c| { super::camp::fx::extend_catalogue(c, root, camp_lit); vec![] }))); // camp HOOK; camplit lit
            }
            if let Some(level) = lava_fx {
                before.push(("lava", Box::new(move |c| { super::lava_fx::extend_catalogue(c, root, lit, level); vec![] })));
            }
            if camp && object_fx_wanted {
                before.push(("server objects", Box::new(move |c| super::object_fx::extend_catalogue(c, root, lit)))); // Server object effects (town portal)
            } else if camp {
                println!("realm front-end catalogue: server object effects not loaded (no server units on the stage; D2R_FE_OBJECT_FX=1 loads them)");
            }
            let after: Vec<Part> = vec![
                ("vis", Box::new(move |c| mp::vis::extend_catalogue(c, root))),
                ("weather", Box::new(move |c| mp::rain::extend_catalogue(c, root))),
            ];
            let beside = std::env::var("D2R_CATALOGUE_PARTS").map_or(true, |v| v.trim() != "0");
            let n_before = before.len();
            let mut laps: Vec<String> = Vec::new();
            let (c, lava_part, placed_s) = std::thread::scope(|scope| -> Result<_, String> {
                let mut jobs = Vec::new();
                let mut serial = Vec::new();
                for (name, f) in before.into_iter().chain(after) {
                    if beside {
                        let job = std::thread::Builder::new().name(format!("catalogue part {name}")).spawn_scoped(scope, move || {
                            let t = std::time::Instant::now();
                            let mut part = mp::Catalogue { effects: BTreeMap::new() };
                            let lines = f(&mut part);
                            (part, lines, t.elapsed().as_secs_f64())
                        });
                        jobs.push((name, job.map_err(|e| format!("catalogue part thread {name}: {e}"))));
                    } else {
                        serial.push((name, f));
                    }
                }
                let loaded = mp::Catalogue::load_with(root, &p_keys, lit).map_err(|e| e.to_string());
                let placed_s = t0.elapsed().as_secs_f64();
                // every started part is joined before a failure returns
                let mut parts = Vec::new();
                let mut failed = None;
                for (name, job) in jobs {
                    match job.and_then(|j| j.join().map_err(|_| format!("catalogue part thread {name} panicked"))) {
                        Ok(p) => parts.push((name, p)),
                        Err(e) => failed = failed.or(Some(e)),
                    }
                }
                let mut c = loaded?;
                if let Some(e) = failed {
                    return Err(e);
                }
                let mut lava_part: Option<mp::Catalogue> = None;
                let merge = |c: &mut mp::Catalogue, lava_out: &mut Option<mp::Catalogue>, laps: &mut Vec<String>, (name, (part, lines, s)): (&'static str, (mp::Catalogue, Vec<String>, f64))| {
                    if name == "lava" {
                        *lava_out = Some(part);
                    } else {
                        super::particles::merge_first_wins(&mut c.effects, part.effects);
                    }
                    for l in lines { println!("{l}"); }
                    laps.push(format!("{name} {s:.1} s"));
                };
                let mut parts = parts.into_iter();
                let mut serial = serial.into_iter();
                let run = |c: &mut mp::Catalogue, lava_out: &mut Option<mp::Catalogue>, laps: &mut Vec<String>, (name, f): Part| {
                    let t = std::time::Instant::now();
                    if name == "lava" {
                        let mut part = mp::Catalogue { effects: BTreeMap::new() };
                        for l in f(&mut part) { println!("{l}"); }
                        *lava_out = Some(part);
                    } else {
                        for l in f(c) { println!("{l}"); }
                    }
                    laps.push(format!("{name} {:.1} s", t.elapsed().as_secs_f64()));
                };
                for _ in 0..n_before {
                    if let Some(p) = parts.next() {
                        merge(&mut c, &mut lava_part, &mut laps, p);
                    } else if let Some(p) = serial.next() {
                        run(&mut c, &mut lava_part, &mut laps, p);
                    }
                }
                super::frontend::fx::extend_with_preload(&mut c, root, lit, preload);
                // D2r-client sets player_actor=false and opts in via
                // classfx::use_engine_item_fx(), so gate actor item FX catalogue extension on engine_item_fx_on too.
                if player_actor || engine_item_fx {
                    crate::world_host::scene_hooks::extend_catalogue_actors(&mut c, root); // world step 5c HOOK (viewer: monsters::extend_catalogue_torch); monster HOOK (torch: the Fallen torch flame program)
                }
                for p in parts { merge(&mut c, &mut lava_part, &mut laps, p) }
                for p in serial { run(&mut c, &mut lava_part, &mut laps, p) }
                Ok((c, lava_part, placed_s))
            })?;
            println!("906 particle catalogue base (start): placed/orb/skull/Diablo bundles {placed_s:.1} s ({} effects), camp effects {:.1} s", c.effects.len(), t0.elapsed().as_secs_f64() - placed_s);
            println!("906 particle catalogue parts (loadperf): {} ({}; D2R_CATALOGUE_PARTS=0: one after the other)", laps.join(", "), if beside { "each on its own thread beside the placed bundles" } else { "one after the other" });
            Ok((c, lava_part))
        })();
        let base_s = t0.elapsed().as_secs_f64();
        (base.map(|c| (c, base_s)), ext.map(|h| h.join().map_err(|_| "cast/buff catalogue thread panicked".to_string())))
    });
    let ((base_without_lava, lava_part), base_s) = base?;
    stopped()?;
    let (base_arc, mut p_catalogue) = if let Some(bkey) = base_key {
        let arc = Arc::new(base_without_lava);
        BASE_CATALOGUE_CACHE.put(bkey, Arc::clone(&arc));
        (Some(arc), None)
    } else {
        (None, Some(base_without_lava))
    };
    let lava_arc = match (lava_part, lava_key) {
        (Some(lava), Some(lkey)) => {
            let arc = Arc::new(lava);
            LAVA_CATALOGUE_CACHE.put(lkey, Arc::clone(&arc));
            Some(arc)
        }
        (Some(lava), None) => Some(Arc::new(lava)),
        (None, _) => None,
    };
    let ext_result = match ext {
        Some(ext) => {
            let (ext, ext_s) = ext?;
            stopped()?;
            Some((ext, ext_s))
        }
        None => None,
    };
    let need_sync_ext = ext_result.is_none() && casts && !mp::castbg::start_late(root, late);
    let has_ext_effects = ext_result.as_ref().is_some_and(|(e, _)| !e.effects.is_empty());
    let out = if lava_arc.is_none() && !has_ext_effects && !need_sync_ext {
        if let Some((_, ext_s)) = ext_result {
            println!("906 particle catalogue (start): base {base_s:.1} s, casts/buffs {ext_s:.1} s in parallel, both {:.1} s (D2R_CATALOGUE_PARALLEL=0: one after the other)", t0.elapsed().as_secs_f64());
        }
        match (base_arc, p_catalogue) {
            (Some(arc), _) => arc,
            (None, Some(cat)) => Arc::new(cat),
            (None, None) => unreachable!(),
        }
    } else {
        let mut cat = match p_catalogue.take() {
            Some(cat) => cat,
            None => mp::Catalogue { effects: base_arc.as_ref().expect("cached base").effects.clone() },
        };
        if let Some(lava) = lava_arc {
            super::particles::merge_first_wins(&mut cat.effects, lava.effects.iter().map(|(k, v)| (k.clone(), Arc::clone(v))));
        }
        if let Some((ext, ext_s)) = ext_result {
            super::particles::merge_first_wins(&mut cat.effects, ext.effects);
            println!("906 particle catalogue (start): base {base_s:.1} s, casts/buffs {ext_s:.1} s in parallel, both {:.1} s (D2R_CATALOGUE_PARALLEL=0: one after the other)", t0.elapsed().as_secs_f64());
        } else if need_sync_ext {
            mp::cast::extend_catalogue_lazy(&mut cat, root);
        }
        stopped()?;
        Arc::new(cat)
    };
    stopped()?;
    let (read, written, files) = mp::pack::stats();
    println!("906 particle catalogue bundle packs (start): {read} read, {written} written, {files} single files read ({}=0: files only)", mp::pack::ENV);
    let released = mp::RELEASED.load(std::sync::atomic::Ordering::Relaxed);
    println!("906 particle catalogue cast/buff recorded sample bodies released (start): {:.1} MiB (read back on first use; {}=0: kept)", released as f64 / 1048576.0, mp::RELEASE_ENV);
    Ok(out)
}

/// 908 generated mode: per-piece scene effects and the box keys of the
/// environment join currently applied to `MapEnvironment`/`AtmosphereEnvironment`.
pub struct GeneratedWorld {
    pub scene: pz::GeneratedScene,
    pub box_keys: Vec<BoxKey>,
    /// Placed effect keys without an original recording in the catalogue (not drawn; UNRESOLVED).
    pub unresolved_effects: BTreeMap<String, usize>,
    /// Camp object effects (torches, bonfire, waypoint fires) of the plan's DS1 objects.
    pub camp_fx: super::camp::fx::CampFx,
    /// Placed programs outside the start catalogue, packed late (`D2R_LATE_FX=0` off).
    pub late: Option<super::late_fx::LateFx>,
    /// Start-piece authored lights & light-only placements precomputed during `Scene::new`.
    pub camp_lights_pre: BTreeMap<i64, super::camp::PieceWork>,
}
impl GeneratedWorld {
    /// Window effects in/out of the particle streamer; piece events.
    pub fn apply(&mut self, d: &mut pz::WindowDelta, s: &mut mp::ParticleStreamer, events: &mut Vec<Value>, frame: u64) -> Result<(), Any> {
        for w in &d.removed {
            if let Some(l) = self.late.as_mut() {
                l.window_out(*w);
            }
            let n = s.remove_window(*w);
            events.push(json!({"frame":frame,"event":"generated_effects_out","window":d2r_map::map_vfx::window_name(*w),"despawned":n}));
        }
        self.camp_fx.extend(&mut d.added);
        for e in d.added.drain(..) {
            let known = |p: &d2r_map::map_vfx::VfxPlacement| s.catalogue.effects.contains_key(&p.effect_key());
            if let Some(l) = self.late.as_mut() {
                l.request(e.window, &e.vfx, &e.objects, &s.catalogue);
            }
            let (vfx, skip_v): (Vec<_>, Vec<_>) = e.vfx.into_iter().partition(|p| known(p));
            let (objects, skip_o): (Vec<_>, Vec<_>) = e.objects.into_iter().partition(|o| known(&o.placement));
            for k in skip_v.iter().map(|p| p.effect_key()).chain(skip_o.iter().map(|o| o.placement.effect_key())) {
                *self.unresolved_effects.entry(k).or_default() += 1;
            }
            events.push(json!({"frame":frame,"event":"generated_effects_in","window":d2r_map::map_vfx::window_name(e.window),"vfx":vfx.len(),"objects":objects.len(),"unresolved":skip_v.len() + skip_o.len()}));
            // One line per applied window with camp effects.
            let camp: Vec<String> = objects.iter().filter(|o| o.placement.entity.starts_with("camp")).map(|o| format!("{} y {:.2}", o.placement.entity.trim_start_matches("camp "), o.placement.world[3][1])).collect();
            let camp_skipped = skip_o.iter().filter(|o| o.placement.entity.starts_with("camp")).count();
            if !camp.is_empty() || camp_skipped > 0 {
                println!("906 camp window {} applied at frame {frame}: {} camp effects in, {camp_skipped} without a catalogued program: {}", d2r_map::map_vfx::window_name(e.window), camp.len(), camp.join(", "));
            }
            s.set_window(e.window, vfx, objects)?;
        }
        for (what, list) in [("generated_piece_in", &d.pieces_in), ("generated_piece_out", &d.pieces_out), ("generated_piece_absent", &d.absent)] {
            for i in list {
                events.push(json!({"frame":frame,"event":what,"piece":i}));
            }
        }
        for (i, e) in &d.failed {
            eprintln!("906 frame {frame} generated piece {i} FAILED: {e}");
            events.push(json!({"frame":frame,"event":"generated_piece_failed","piece":i,"error":e}));
        }
        Ok(())
    }
    pub fn receipt(&self) -> Value {
        let mut r = self.scene.receipt();
        r["unresolved_effects"] = json!(self.unresolved_effects);
        if let Some(l) = &self.late {
            r["late_fx"] = json!(l.packed);
        }
        r
    }
}

/// Per-frame statistics returned to the caller (HUD, CSV, assertions).
/// Upload time per priming frame (before the first presented
/// frame). Nothing is shown yet; the cap only keeps the window's message pump responsive.
pub const PRIMING_UPLOAD_MS: u64 = 200;
/// Pump rounds per priming frame (1 ms apart, inside
/// PRIMING_UPLOAD_MS), so the frame thread takes more than one `batch_copies` batch per window per
/// priming frame while the eager upload thread stages them.
pub const PRIMING_POLL_ROUNDS: usize = 4;
/// loadperf build 9 (AUTHORED host value): time of a priming frame spent taking staged uploads, 1 ms apart
/// (inside PRIMING_UPLOAD_MS). `D2R_PRIMING_PUMP_MS=<ms>`; 0: PRIMING_POLL_ROUNDS rounds, as before.
pub const PRIMING_PUMP_MS: u64 = 20;
/// loadperf build 10: the upload thread submits its own batches while the start windows prime
/// (`D2R_UPLOAD_LOADING_FLUSH=0`: one batch per window, taken by the frame thread, as before).
pub fn loading_flush_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_UPLOAD_LOADING_FLUSH").map_or(true, |v| v.trim() != "0"))
}
/// A travel's loading screen is up (`castspawn::travelling`) and its uploads take the
/// priming path. `D2R_TRAVEL_UPLOAD=0`: the in-play budget, as before. AUTHORED host policy.
pub fn travel_loading() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_TRAVEL_UPLOAD").map_or(true, |v| v.trim() != "0")) && crate::map_particles::castspawn::travelling()
}
/// When an in-play frame has an on-screen missing terrain window (`hole_last`, e.g. after a
/// short teleport under `TRAVEL_JUMP_HD`), let the background upload helpers burst/flush their batches
/// and lift the producer ramp cap until `onscreen_missing == 0`, keeping the frame thread's in-play budget
/// unchanged. `D2R_HOLE_FAST_UPLOAD=0`: paced single-worker upload, as before. AUTHORED host policy.
pub const HOLE_FAST_UPLOAD_ENV: &str = "D2R_HOLE_FAST_UPLOAD";
pub fn hole_fast_upload_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| hole_fast_upload_value(std::env::var(HOLE_FAST_UPLOAD_ENV).ok().as_deref()))
}
/// [`hole_fast_upload_on`] for a value of the switch: only `0` turns it off.
pub fn hole_fast_upload_value(v: Option<&str>) -> bool {
    v.map_or(true, |v| v.trim() != "0")
}
/// loadperf build 57: fill staging ring during `Scene::new` and run Frame 1 arena/staging prewarm
/// on a background worker instead of stalling Frame 1 (`evict_esc`). `D2R_PREWARM_ASYNC=0`: sync on Frame 1.
pub const PREWARM_ASYNC_ENV: &str = "D2R_PREWARM_ASYNC";
pub fn prewarm_async_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| hole_fast_upload_value(std::env::var(PREWARM_ASYNC_ENV).ok().as_deref()))
}
/// loadperf build 57: poll `castbg` at the start of `render_frame` (as well as the particle phase)
/// so a delivery that arrived during the previous frame launches `cast stream` immediately.
/// `D2R_CAST_POLL_EARLY=0`: end of frame only.
pub const CAST_POLL_EARLY_ENV: &str = "D2R_CAST_POLL_EARLY";
pub fn cast_poll_early_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| hole_fast_upload_value(std::env::var(CAST_POLL_EARLY_ENV).ok().as_deref()))
}
/// loadperf Report 78: pass `Arc::clone(row)` + field name to the `caster-prep` worker instead
/// of deep-cloning `bankDraws` / `foliageDraws` JSON arrays on the frame thread during `demand`.
/// `D2R_DEMAND_ARC_CASTER=0`: legacy `Value::clone` on the frame thread.
pub const DEMAND_ARC_CASTER_ENV: &str = "D2R_DEMAND_ARC_CASTER";
pub fn demand_arc_caster_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| hole_fast_upload_value(std::env::var(DEMAND_ARC_CASTER_ENV).ok().as_deref()))
}
/// loadperf Report 78: when `drawn` is empty on a transition frame (e.g. waypoint travel),
/// fall back to a generous camera-focus XZ box (`±480` world units) instead of `None` (unbounded)
/// so `camp_models` and `water_materials` do not stage/upload all off-screen props across every level
/// of a multi-level act (Act III `75..83` caused `151.75 ms camp + 26.10 ms water` spikes).
/// `D2R_EMPTY_DRAWN_CAMERA_CULL=0`: legacy `None` (unbounded) when `drawn` is empty.
pub const EMPTY_DRAWN_CAMERA_CULL_ENV: &str = "D2R_EMPTY_DRAWN_CAMERA_CULL";
pub fn empty_drawn_camera_cull_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| hole_fast_upload_value(std::env::var(EMPTY_DRAWN_CAMERA_CULL_ENV).ok().as_deref()))
}
pub fn camera_fallback_cull_xz(focus_xz: [f32; 2], pad: f32) -> [f32; 4] {
    [focus_xz[0] - pad, focus_xz[1] - pad, focus_xz[0] + pad, focus_xz[1] + pad]
}
/// loadperf build 14: the first priming frame repeats its poll and its upload admission for up to this long
/// while visible start windows whose rows are in the catalogue are still in preparation. A window prepared after
/// the poll began its upload only at the next frame, and the first world frame is 260 to 490 ms long (build 13:
/// uploads of the last window began up to 0.25 s after it was prepared). Now every window begins its upload when
/// its preparation ends, and the frame's own work runs beside the uploads instead of beside the preparation.
/// `D2R_PRIME_WAIT_MS=<ms>` (at most 2000); 0: one poll and one admission per frame, as before.
pub fn prime_wait_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| std::env::var("D2R_PRIME_WAIT_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(400u64).min(2000))
}
pub fn priming_pump_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| std::env::var("D2R_PRIMING_PUMP_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(PRIMING_PUMP_MS).min(PRIMING_UPLOAD_MS))
}

#[derive(Default, Clone, serde::Serialize)]
pub struct FrameStats {
    pub visible: usize,
    pub lookahead: usize,
    pub missing: usize,
    /// cover (a), root approved: Visible windows that pass this frame's draw test and are not
    /// terrain-bound (holes on screen). `missing` stays the footprint count.
    pub onscreen_missing: usize,
    /// Keys of the `onscreen_missing` windows (for the fly clipping list).
    pub onscreen_missing_keys: Vec<String>,
    /// Bound draw-test windows whose terrain was not drawn this frame (bank ring
    /// overflow, farthest first dropped), and the keys whose terrain was drawn (nearest first).
    pub terrain_skipped_keys: Vec<String>,
    pub terrain_drawn_keys: Vec<String>,
    /// arrow B6 (root GO): draw-test Visible windows with terrain bound whose models, grass,
    /// foliage (in that order) are pending (`Scene::parts_pending`). Reported, no FAIL.
    pub onscreen_parts_missing: [usize; 3],
    pub missing_models: usize,
    pub missing_grass: usize,
    pub missing_foliage: usize,
    pub drawn: usize,
    pub bound: usize,
    pub cached: usize,
    pub uploads_pending: usize,
    pub model_draws: usize,
    pub foliage_draws: usize,
    pub grass_windows: usize,
    pub escalations: usize,
    pub root0_refreshes: usize,
    pub particle_draws: usize,
    pub t_stream_ms: f64,
    pub t_stage_ms: f64,
    pub t_encode_ms: f64,
    pub t_submit_ms: f64,
    pub cpu_scene_ms: f64,
    pub pump_ms: f64,
    pub submit_ms: f64,
    pub gpu_ms: Option<f64>,
    /// 908-int3 frame-thread profile (ms per [`PHASES`]).
    pub phases: [f64; NPH],
    /// 908-int5: frame-thread executed cycles per [`PHASES`] (QueryThreadCycleTime, as ms at
    /// the calibrated cycle rate): wall >> cycles = blocked or descheduled, not working.
    pub phase_cpu: [f64; NPH],
    /// 908-int5: the last collect's slowest finisher segment: [queue wait, finish wall, finish
    /// executed] ms (`Finisher::last_timing`).
    pub fin: [f64; 3],
}
/// Cycles per millisecond of the frame thread's cycle counter (calibrated once, ~50 ms).
pub fn cycles_per_ms() -> f64 {
    static C: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *C.get_or_init(|| b9::cycles_per_ms().max(1.))
}
/// The calibration spins for about 50 ms; the first frame paid it on the frame thread. The world open
/// starts it on its own thread instead (a frame that asks earlier waits for that thread's result).
/// `D2R_CYCLES_AHEAD=0`: at the first use, as before.
pub fn calibrate_ahead() {
    if std::env::var("D2R_CYCLES_AHEAD").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    let _ = std::thread::Builder::new().name("cycles-calibration".into()).spawn(|| {
        cycles_per_ms();
    });
}
/// Frame-thread phases of [`Scene::frame`] (908-int3 pacing diagnosis).
/// Frames between two grass-pool trim steps (908-int3, see `Scene::frame`).
pub const GRASS_TRIM_FRAMES: u64 = 10;
/// Number of [`PHASES`] (908-int5 split encode and submit into their parts).
pub const NPH: usize = 16;
/// bundles cut 2 HOOK: the particle CPU work of one frame (window sync, vis hook, select,
/// lit environment, exposure, GPU update), moved here unchanged in order and inputs. The viewer runs
/// it on a scoped worker beside the static segment encode (shadow, terrain + Standard, grass / AO /
/// reflections, foliage, hair), or inline after the hair pass as before when
/// `D2R_PARTICLE_OVERLAP=0` or while the cast background converter (castbg) is live.
/// Select draws from the synchronized windows. It reads only the streamer, the bound windows, the environment and the frame,
/// so the viewer starts it on a scoped worker at the light pack, beside the stage phase (GPU run t3on: the frame
/// thread waited 2.7 ms per frame for it when it started after the stage). `D2R_PARTICLE_EARLY_SELECT=0`: inside
/// `particles_cpu` as before.
/// Debounced background release of lazy-bind shader/direct caches (`pair_cache`, `DirectSession`,
/// `actor_prepare_cache`) after 5 s of quiet following an on-demand GPU effect registration.
fn schedule_lazy_cache_release() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static GEN: AtomicU64 = AtomicU64::new(0);
    static WAITS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    GEN.fetch_add(1, Ordering::AcqRel);
    if WAITS.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new().name("lazy-cache-trim".into()).spawn(move || {
        loop {
            let ticket = GEN.load(Ordering::Acquire);
            std::thread::sleep(std::time::Duration::from_secs(5));
            if d2r_assets::stop::requested() {
                return;
            }
            if GEN.load(Ordering::Acquire) == ticket {
                break;
            }
        }
        WAITS.store(false, Ordering::Release);
        let pairs = crate::map_particles::pair_cache::release_memory();
        let actor = crate::actor_prepare_cache::release_memory();
        let direct = crate::prepared::packaging::direct::DirectSession::release_shared_idle();
        let total = pairs + actor + direct;
        if total >= (1 << 20) {
            println!(
                "906 lazy cache release: {:.1} MiB (pairs {:.1}, actor {:.1}, direct {:.1})",
                total as f64 / (1u64 << 20) as f64,
                pairs as f64 / (1u64 << 20) as f64,
                actor as f64 / (1u64 << 20) as f64,
                direct as f64 / (1u64 << 20) as f64,
            );
            d2r_assets::mem_hooks::request_worker_collect();
            std::thread::sleep(std::time::Duration::from_millis(60));
            crate::workers::trim_abandoned_and_purge();
        }
    });
    if spawned.is_err() {
        WAITS.store(false, Ordering::Release);
    }
}

pub fn particles_select(p_streamer: &mut mp::ParticleStreamer, mut st: mp::ParticleFrameStats, env: &envm::MapEnvironment, root: &Path, f: &AuthoredFrame, now: f64, unit_at: Option<[f32; 3]>) -> (Vec<mp::ParticleDraw>, mp::ParticleFrameStats) {
    let trace_start = Instant::now();
    mp::cast::absorb_lazy_catalogue(p_streamer);
    mp::vis::frame_hook(p_streamer, env, &f.view, now, root);
    mp::rain::frame_hook_at(p_streamer, unit_at, super::generated::plan_levels(), &f.view, now, root);
    let suppress_weather = super::weather_mask::before_select(p_streamer, env, now);
    let mut draws = p_streamer.select(now, &f.view, &f.projection, &mut st);
    super::weather_mask::filter_draws(p_streamer, &mut draws, suppress_weather);
    if let Some(n) = p_streamer.native.as_ref() { mp::native_decals::publish(n); }
    mp::cast_decals::publish(p_streamer.casts.iter().filter_map(|c| c.decal_input()));
    crate::world_host::scene_hooks::filter_particle_draws(p_streamer, &mut draws); // world step 5c HOOK (viewer: bestiary_stage::flames_off); bestiary HOOK (slice 6b): flames off in the stage child only
    crate::frame_trace::add_since(crate::frame_trace::Slot::ParticleSelectNs, trace_start);
    (draws, st)
}
pub fn early_select() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("D2R_PARTICLE_EARLY_SELECT").is_none_or(|v| v != "0");
        println!("906 perf early select: {} (particle sync + select start at the light pack, beside the stage phase; D2R_PARTICLE_EARLY_SELECT=0 = after the stage)", if on { "on" } else { "off" });
        on
    })
}
#[allow(clippy::too_many_arguments)]
pub fn particles_cpu(
    p_streamer: &mut mp::ParticleStreamer,
    p_gpu: &mut mp::particle_gpu::MapParticlesGpu,
    p_lit_images: &mut bool,
    bound: &BTreeMap<String, t::TerrainWindow>,
    env: &envm::MapEnvironment,
    root: &Path,
    drawn: &[(String, u32)],
    frame_banks: &BTreeMap<String, Arc<Vec<u8>>>,
    light_bytes: Option<&crate::map_lights::LightGrid>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    f: &AuthoredFrame,
    now: f64,
    atmosphere_exposure: f32,
    unit_at: Option<[f32; 3]>,
    sync_stats: &mp::ParticleFrameStats,
    selected_particles: Option<(Vec<mp::ParticleDraw>, mp::ParticleFrameStats)>,
) -> Result<(Vec<mp::ParticleDraw>, mp::ParticleFrameStats, mp::particle_gpu::ParticleGpuStats), Any> {
    // Sync + select already ran beside the stage phase, or run here as before.
    let (draws, st) = match selected_particles {
        Some(s) => {
            mp::cast::absorb_lazy_catalogue(p_streamer);
            s
        }
        None => particles_select(p_streamer, sync_stats.clone(), env, root, f, now, unit_at),
    };
    if p_gpu.start_first_use(device, queue, root, &f.projection) {
        schedule_lazy_cache_release();
    }
    let trace_start = Instant::now();
    if p_gpu.lit() {
        if let Some((k, w)) = drawn.first().map(|(k, _)| (k, &bound[k])).or_else(|| bound.iter().next()) {
            if !*p_lit_images {
                let [a34, a37] = w.lit_images()?;
                p_gpu.set_lit_images(a34, a37)?;
                *p_lit_images = true;
            }
            let bank: std::borrow::Cow<[u8]> = match frame_banks.get(k) {
                Some(b) => b.as_slice().into(),
                None => env.bank(w.original_bank(), f)?.into(),
            };
            p_gpu.set_environment(queue, &bank, light_bytes.ok_or("887c: light grid not packed")?)?;
        }
    }
    crate::frame_trace::add_since(crate::frame_trace::Slot::ParticleSetEnvNs, trace_start);
    let trace_start = Instant::now();
    crate::map_particles::exposure::announce();
    if crate::map_particles::exposure::on() {
        p_gpu.set_frame_exposure(atmosphere_exposure);
    }
    let gst = p_gpu.update(device, queue, p_streamer, &draws, &f.view, &f.projection)?;
    crate::frame_trace::add_since(crate::frame_trace::Slot::ParticleGpuUpdateNs, trace_start);
    Ok((draws, st, gst))
}

use crate::world_host::world_time; // world step 4 HOOK (the world clock moved to the engine)
#[path = "early_particles.rs"]
pub mod early_particles;
/// The deferred water load job (`Scene::water_job`).
/// The switch of the water load ahead of the first resident frame (`=0`: after it, as before).
pub const WATER_AHEAD_ENV: &str = "D2R_WATER_AHEAD";
/// Whether the water load starts at the world's first frame ([`WATER_AHEAD_ENV`], default on).
pub fn water_ahead() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| water_ahead_value(std::env::var(WATER_AHEAD_ENV).ok().as_deref()))
}
/// [`water_ahead`] for a value of the switch: only `0` turns it off.
pub fn water_ahead_value(v: Option<&str>) -> bool {
    v.map_or(true, |v| v.trim() != "0")
}

pub type WaterJob = super::scene_loads::DeferredWater<crate::map_water::WaterPass>;
use world_time::WorldTime;

pub const PHASES: [&str; NPH] = ["demand", "poll", "facts+gen", "residency", "pump", "bind", "evict+esc", "env", "stage", "enc_terrain_std", "enc_grass_refl", "enc_foliage", "enc_particles", "sub_collect", "submit", "complete"];

/// A frame ended late: recorded, its after-submit duties not run. `encoder`: its last commands until
/// [`Scene::hand_over`] takes them.
struct LateEnd {
    frame: u64,
    frame_seq: u64,
    encoder: Option<wgpu::CommandEncoder>,
    coverage: t::TerrainCoverage,
    model_coverage: sm::StandardCoverage,
    ts_slot: Option<usize>,
}

/// What the duties after a frame's last submit use, apart from the frame itself.
struct FrameEnd<'a> {
    late_end: &'a mut Option<LateEnd>,
    late_present_ms: &'a mut f32,
    finisher: &'a mut super::submit::SegmentQueue,
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    grass_dom: &'a Option<Arc<gr::GrassDomain>>,
    dropper: &'a b9::Dropper,
    frames_done: &'a Arc<std::sync::atomic::AtomicU64>,
    ts: &'a Option<Timestamps>,
    pending_gpu: &'a mut BTreeMap<u64, usize>,
    coverages: &'a mut std::collections::VecDeque<(t::TerrainCoverage, sm::StandardCoverage)>,
    coverage_submissions: &'a mut std::collections::VecDeque<wgpu::SubmissionIndex>,
}

/// [`FrameEnd`] of a scene of which other fields may be lent out.
macro_rules! frame_end {
    ($s:ident) => {
        FrameEnd {
            late_end: &mut $s.late_end,
            late_present_ms: &mut $s.late_present_ms,
            finisher: &mut $s.finisher,
            device: &$s.dev.device,
            queue: &$s.dev.queue,
            grass_dom: &$s.grass_dom,
            dropper: &$s.dropper,
            frames_done: &$s.frames_done,
            ts: &$s.ts,
            pending_gpu: &mut $s.pending_gpu,
            coverages: &mut $s.coverages,
            coverage_submissions: &mut $s.coverage_submissions,
        }
    };
}

impl FrameEnd<'_> {
    fn hand_over(&mut self, ui: Option<wgpu::CommandEncoder>, after: Option<super::frame_end::After>) -> Result<(), String> {
        let (frame_seq, encoder) = self
            .late_end
            .as_mut()
            .and_then(|l| Some((l.frame_seq, l.encoder.take()?)))
            .ok_or("frame end: no open frame to hand over")?;
        self.finisher.push_tag(encoder, super::submit::TAG_UI);
        if let Some(ui) = ui {
            self.finisher.push_tag(ui, super::submit::TAG_UI);
        }
        self.finisher.end_for(frame_seq, after)
    }
    fn settle(mut self) -> Result<bool, String> {
        let settled = self.settle_inner();
        if settled.is_err() {
            self.retire_lost();
        }
        settled
    }
    /// After a lost worker nothing more is submitted: every frame counts as done once the queue is, so releases that wait for one end.
    fn retire_lost(&mut self) {
        self.finisher.finish();
        let done = self.frames_done.clone();
        self.queue.on_submitted_work_done(move || done.store(u64::MAX, Ordering::Release));
        // The callback only runs inside a poll, and no later frame polls.
        if let Err(e) = super::client::finish_render_device(self.device) {
            eprintln!("frame end: {e}");
        }
    }
    fn settle_inner(&mut self) -> Result<bool, String> {
        if self.late_end.as_ref().is_some_and(|l| l.encoder.is_some())
            && let Err(e) = self.hand_over(None, None)
        {
            *self.late_end = None;
            let _ = super::frame_end::take();
            return Err(e);
        }
        let Some(late) = self.late_end.take() else { return self.finisher.check().map(|()| false) };
        let ended = super::frame_end::take().unwrap_or_else(|| Err("frame end: the handed-over frame has no result".into()));
        let ended = self.finisher.note(ended)?;
        self.finisher.set_last_timing(ended.timing);
        *self.late_present_ms = ended.after_ms;
        let index = self.finisher.note(ended.index.ok_or_else(|| "frame end: nothing was submitted".to_string()))?;
        self.after_submit(late.frame, late.coverage, late.model_coverage, late.ts_slot, index);
        Ok(true)
    }
    /// The duties after a frame's last submit.
    fn after_submit(&mut self, frame: u64, coverage: t::TerrainCoverage, model_coverage: sm::StandardCoverage, ts_slot: Option<usize>, submission: wgpu::SubmissionIndex) {
        let queue = self.queue;
        crate::frame_gpu::after_submit();
        // 908-int3: the grass pool's host duties (as in the 878 host): re-map returned staging
        // after the submit, and trim retained device resources while this process is over the
        // pool's video-memory budget fraction. The viewer never called them, so every returned
        // grass input/record set of another shape stayed allocated (per-processed-window device
        // creep with generated windows). Trim every GRASS_TRIM_FRAMES frames (AUTHORED cadence;
        // the host uses 120 for its pinned route), released on the dropper after completion.
        if let Some(gd) = self.grass_dom {
            gd.grass_pool.after_submit();
            if frame % GRASS_TRIM_FRAMES == 0 {
                // Without a pool prewarm (shapes vary per generated window) one trim step frees a
                // single excess staging buffer; drain the excess (and, while over budget, the
                // retained destination sets) completely each time (bounded loop).
                for _ in 0..4096 {
                    let t = gd.grass_pool.trim_step();
                    if t.0.is_empty() && t.1.is_empty() && t.2.is_empty() {
                        break;
                    }
                    self.dropper.drop_after_frame(frame, t);
                }
            }
        }
        {
            let (fd, done) = (self.frames_done.clone(), frame);
            queue.on_submitted_work_done(move || {
                fd.fetch_max(done, Ordering::Release);
            });
        }
        coverage.on_submitted(queue);
        model_coverage.on_submitted(queue);
        if let (Some(ts), Some(s)) = (self.ts, ts_slot) {
            let ready = ts.ready[s].clone();
            ready.store(false, Ordering::Release);
            ts.readback[s].slice(..).map_async(wgpu::MapMode::Read, move |res| {
                if res.is_ok() {
                    ready.store(true, Ordering::Release)
                }
            });
            self.pending_gpu.insert(frame, s);
        }
        self.coverages.push_back((coverage, model_coverage));
        self.coverage_submissions.push_back(submission);
    }
}

pub struct Timestamps {
    pub set: wgpu::QuerySet,
    pub resolve: wgpu::Buffer,
    pub readback: Vec<wgpu::Buffer>,
    pub ready: Vec<Arc<AtomicBool>>,
    pub busy: Vec<bool>,
    pub period: f32,
    pub next: usize,
}

/// One part of a window's grass/foliage facts. The foliage part comes first (see [`foliage_facts_early`]).
pub enum ExtraMsg {
    Foliage(String, Window, ExtraFoliage),
    Grass(String, Window, ExtraGrass),
}
pub type ExtraGrass = Option<Result<Arc<gr::GrassFacts>, String>>;
#[cfg(feature = "map-scene")]
pub type ExtraFoliage = Option<Result<Arc<fo::FoliageFacts>, String>>;
#[cfg(not(feature = "map-scene"))]
pub type ExtraFoliage = ();

/// Banks per frame in the shared model ring `ring_m` (player,
/// skull cores, Hydra heads, window models without their own bank buffer). 32 was filled by the 32
/// camp object instances, so later stages got RingFull; camp objects move to an
/// own ring (root 05:20). 64 x 3 frames x 43 KB = 8.3 MB.
pub const RING_M_BANKS: u32 = 64;
/// Frames a pending upload survives after its window left the
/// wanted set (2 s at 60 fps).
pub const UPLOAD_KEEP_FRAMES: u64 = 120;
/// D2R_UPLOAD_KEEP=0 withdraws pending uploads at once (the former behaviour).
pub fn upload_keep_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("D2R_UPLOAD_KEEP").is_ok_and(|v| v == "0");
        println!("906 turnring upload keep {} (AUTHORED: {UPLOAD_KEEP_FRAMES} frames, while the window count has room; D2R_UPLOAD_KEEP=0 off)", if on { "ON" } else { "OFF" });
        on
    })
}

/// D2R_UPLOAD_EAGER=0 keeps the upload thread paced unless priming or a hole is on screen.
pub fn upload_eager_pending() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("D2R_UPLOAD_EAGER").is_ok_and(|v| v == "0");
        println!("906 turnring upload thread eager while uploads are pending: {} (AUTHORED; D2R_UPLOAD_EAGER=0 = only while priming or with a hole on screen)", if on { "ON" } else { "OFF" });
        on
    })
}
/// Copies the frame thread takes from one pending upload per
/// poll, and copies the upload thread stages ahead of it (`Limits::batch_copies`, validated
/// maximum `MAX_BATCH_COPIES` 256). The former 16 made uploads copy-count bound, not byte bound:
/// run 77turnB took about 25 copies per frame (about 2.8 MB/frame against the 48 MiB / 8 ms frame
/// budget), so the 6348-copy start window 64-16 spent 264 of its 292 missing frames uploading.
/// 64 was still binding at the loaded host's ~27 fps (run 82turnB: windows reached in the turn
/// stayed "batch full" between polls). The frame thread polls each pending window once per frame,
/// so per-frame copies per window <= this value; the byte and time budget still bound each frame.
/// D2R_UPLOAD_BATCH=<1..256> overrides (16 = the first value, 64 = the second).
pub const UPLOAD_BATCH_COPIES: usize = 256;
pub fn upload_batch_copies() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        let n = std::env::var("D2R_UPLOAD_BATCH").ok().and_then(|v| v.parse::<usize>().ok()).filter(|n| (1..=gpu::MAX_BATCH_COPIES).contains(n)).unwrap_or(UPLOAD_BATCH_COPIES);
        println!("906 turnring upload batch {n} copies per poll (AUTHORED: {UPLOAD_BATCH_COPIES}; D2R_UPLOAD_BATCH=16 = the first value, 64 = the second)");
        n
    })
}

use super::scene_workers::{Ingress, SceneWorkers};

#[cfg(feature = "map-scene")]
struct FoliageArrival {
    kind: bool,
    weighted: Result<fo::FoliagePair, String>,
    opaque: Option<Result<crate::map_foliage_opaque::OpaquePairs, String>>,
    shadow: Option<Result<crate::map_foliage_shadow::CasterPair, String>>,
}

#[path = "support_forecast.rs"]
pub(super) mod support_forecast;
#[path = "body_submission.rs"]
pub(super) mod body_submission;
use body_submission::{ColourRecord, WorkerColour};
use super::others::fitted_body;

pub struct Scene {
    bench_trace: Option<Box<bench_scene_trace::Trace>>,
    bench_pass: Option<Box<bench_pass_trace::Trace>>,
    support_lease: Option<(u64, u64)>,
    support_request: Option<(u64, Arc<()>)>,
    support_submitted: Option<support_forecast::Submitted>,
    body_request: Option<body_submission::Request>,
    body_frame_owner: Option<(u32, u64)>,
    body_submitted: Option<(body_submission::Submission, body_submission::Submitted)>,
    render_workers: b9::WorkerFailures,
    pub dev: Device,
    pub ahead_views: Arc<crate::views_ahead::AheadViews>,
    pub health: Arc<Health>,
    pub args: SceneArgs,
    pub env: envm::MapEnvironment,
    pub light_sources: crate::map_lights::MapLightSources,
    pub camp: super::camp::Camp,
    pub sanctuary: crate::classfx::sanctuary::Area,
    /// Map anchor of the HD AudioEmitterComponents (independent of D2R_CAMP).
    pub emitter_anchor: Option<[f64; 3]>,
    pub env_objects: super::campfire::EnvObjects, // EnvEffect object modes (period of day, ClientFn table)
    pub light_bytes: Option<Arc<crate::map_lights::LightGrid>>,
    /// The per-tile lists the scene light buffers hold, and the tiled frames so far (log at 1 and 200).
    pub light_tiles: Option<crate::map_lights::TiledLights>,
    /// Reusable scratch and double-buffer for `tile_into` (zero 655 KiB alloc/memset per frame).
    pub light_tile_scratch: crate::map_lights::TileScratch,
    pub light_tiles_next: Option<crate::map_lights::TiledLights>,
    pub light_points: u32,
    /// Since the last TILES line: frames that wrote lights, changed tile rows, list bytes.
    pub light_tile_writes: [u64; 3],
    connected_hero: super::connected_hero::ConnectedHero,
    /// Confirmed Footsteps mask for the next connected avatar tick. Viewer scenes default to zero.
    pub(super) avatar_footsteps: u8,
    /// The front-end stage heroes (character create / select; `frontend`). None outside it.
    pub frontend: Option<super::frontend::FrontendHeroes>,
    pub(super) frontend_detail: Option<super::frontend::StageDetail>,
    /// Four-pass HDR Warlock weapon outline pipeline (lazily created on first Warlock weapon frame).
    pub(crate) warlock_outline: Option<crate::warlock_gpu::WarlockOutlinePass>,
    pub(crate) warlock_outline_withheld: bool,
    /// The other player units of the connected world (`others`). None until the first.
    pub others: Option<super::others::Others>,
    pub player_actor: Option<crate::map_avatar::Avatars>, // diablo avatars (bounded block): Sorceress + Diablo, loaded once
    /// Hide the resident Sorceress avatar while local life is `Dead` so she does
    /// not stand upright on top of her own `0x59` corpse (`D2R_HIDE_DEAD_AVATAR=0` disables).
    pub(super) hide_avatar_dead: bool,
    /// The play layer's player ground point (`--play`); the 901 unit light belongs to the player unit.
    pub unit_at: Option<[f32; 3]>,
    pub cast_clock: f64, // diablo avatars (bounded block): play seconds for D2R_CAST
    /// Skull head cores (original undeadmissile models, recorded 168 core streams, reused world list).
    pub skull_cores: Option<(crate::map_actor::ModelInstances, mp::skull::CoreFrames, Vec<(usize, [f32; 16])>)>,
    /// Model missiles: shared models (loaded again when registered rows bring new ones), reused world list.
    pub model_missiles: mp::model_ahead::MissileModels,
    pub hammer_body112: Option<Result<crate::map_actor::ModelInstances, String>>,
    /// The Standard model bodies of the Druid elemental programs, one model set
    /// per installed model (loaded ahead by `models_ahead`, else on its first cast).
    pub standard_bodies: Vec<(&'static str, Result<crate::map_actor::ModelInstances, String>)>,
    vine_death_ahead: mp::standard_body::VineDeathAhead,
    rock_ahead: mp::standard_body::RockAhead,
    models_ahead: mp::model_ahead::SetsAhead,
    /// Dedicated PopcornStencil mask pass and terrain cutout state (lazily initialized).
    stencil_mesh: mp::stencil_mesh::StencilMeshGpu,
    /// Static object models of the plan's DS1 objects (torches, stash, waypoint, flagpoles).
    pub camp_models: Option<super::camp::fx::CampModels>,
    /// Explicit visibility at open. The model set can also be absent because loading or staging failed.
    pub(crate) camp_models_enabled: bool,
    /// Hydra heads of castapi Hydra casts (skinned actors, staged like the camp models).
    pub hydra_heads: mp::castapi::hydra::actors::Heads,
    pub diab_prisons: mp::castapi::diabprison::actors::Prisons, // DiabPrison bone prisons
    pub cows: Option<crate::map_cows::Cows>, // Hell Bovines (one shared model set)
    /// Server objects not on a placed camp preset (`object_pick::actors`); set by the
    /// client host, None in the viewer (no server objects).
    pub objects: Option<crate::object_pick::actors::ServerObjects>,
    pub ground_items: Option<crate::ground_item::scene::GroundItems>,
    /// Server ground items (original HD dropped-item models); set by the client
    /// host, None in the viewer (no server items).
    pub ground_item_actors: Option<crate::ground_actors::GroundItemActors>,
    pub weapons: Option<crate::weaponcast::Held>, // The Sorceress's held weapon / shield
    /// The original water pass (pass key 0x400000) of the plan's WaterMaterial placements.
    pub water_materials: Option<crate::map_water::WaterPass>,
    /// Sampler table kept until the deferred water load starts.
    pub water_deferred: Option<Vec<envm::OriginalSampler>>,
    /// The deferred water load (started after the first presented frame).
    pub water_job: WaterJob,
    /// The original LavaMaterial pass (deferred load like the water; D2R_LAVA=0 off).
    pub lava: super::lava::LavaHost,
    /// The original GlassMaterial pass of object / item glass (worker load at scene start; D2R_GLASS=0 off).
    pub glass: super::glass::GlassHost,
    /// Gameplay world DetailNormalMaterial (Act I/III/V cliffs) + StandardBlend (Act II adobe houses).
    pub world_extra: super::world_extra_materials::WorldExtraMaterialsHost,
    pub pipeline: t::TerrainPipeline,
    pub ring: t::BankRing,
    pub standard_pipeline: Arc<sm::StandardPipeline>,
    pub ring_m: t::BankRing,
    pub grass_dom: Option<Arc<gr::GrassDomain>>,
    pub uploads: Uploads<gpu::UploadQueue>,
    pub limits: gpu::Limits,
    pub display: md::MapDisplay,
    pub atmosphere: atm::MapAtmosphere,
    pub smaa: crate::map_smaa::MapSmaa, // 925 HOOK
    pub assao: crate::map_assao::MapAssao, // 925 HOOK (AO)
    pub atmo_env: atm::AtmosphereEnvironment,
    pub caster_pipe: Arc<sh::CasterPipeline>,
    pub preview_alpha: Option<Arc<at::AlphaThresholdPipelines>>,
    /// Warm worker for generated caster culls (None: D2R_CASTER_PREP=0),
    /// the windows already sent, and the worker's per-window results.
    /// loadperf Report 78: carries `Arc<Value>` + optional provenance field to avoid cloning
    /// multi-megabyte `bankDraws` / `foliageDraws` JSON arrays on the frame thread.
    caster_warm: Option<Ingress<(String, Arc<Value>, Option<&'static str>)>>,
    pub caster_warm_sent: BTreeSet<String>,
    pub caster_warm_checked: BTreeSet<String>,
    pub caster_warm_rx: Option<mpsc::Receiver<(String, sh::GeneratedCasterStats, f64)>>,
    pub shadow_targets: sh::ShadowTargets,
    shadow_static_slice0: Option<(wgpu::Texture, wgpu::TextureView)>,
    shadow_slice0_cache: sh::Slice0CacheState,
    shadow_slice1_cache: sh::Slice1CacheState,
    shadow_static_casters_gen: u64,
    pub decals: Option<super::decals::Decals>,
    /// receives_decals: the model decal receiver's grid and arrays (None: off or not built).
    pub model_decals: Option<crate::model_decals::ModelDecals>,
    model_decals_logged: bool,
    /// receives_decals diagnostics (`D2R_MODEL_DECALS_TRACE`): decal windows already described.
    model_decals_traced: std::collections::BTreeSet<String>,
    /// lightmask diagnostics: decal windows whose decal-box receivers were listed.
    model_decals_boxed: std::collections::BTreeSet<String>,
    pub terrain_shadow: sh::TerrainShadowPipeline,
    pub depth_policy: sh::DepthPolicy,
    pub bestiary_key_off: bool,
    pub bound_casters: BTreeMap<String, sh::CasterWindow>,
    /// The FadeTarget records of the bound windows.
    pub roof: super::roof_fade::RoofFade,
    /// The fade rows' weighted targets, layer depth and resolve.
    pub roof_ghost: super::roof_ghost::RoofGhost,
    pub weighted: crate::weighted_frame::WeightedFrame,
    /// The world spot shadow pass (None: off, front end, or no prop receiver).
    pub world_spot: Option<super::world_spot_shadow::WorldSpotShadows>,
    /// parts 2b: AlphaThreshold draws per window (only windows whose packet has them).
    pub bound_alpha: BTreeMap<String, at::AlphaThresholdWindow>,
    pub caster_bounds: BTreeMap<String, Arc<Vec<[[f32; 3]; 2]>>>,
    pub bounds_rx: mpsc::Receiver<(String, Arc<Vec<[[f32; 3]; 2]>>)>,
    pub refl_programs: Arc<refl::ReflectionPrograms>,
    pub census_job: Option<std::thread::JoinHandle<Result<rp::PlaneCensus, String>>>,
    pub census: Option<rp::PlaneCensus>,
    pub generated: Option<GeneratedWorld>,
    pub refl_gpu: Option<refl::MapReflections>,
    pub p_streamer: early_particles::ParticleSlot<mp::ParticleStreamer>,
    pub p_gpu: early_particles::ParticleSlot<mp::particle_gpu::MapParticlesGpu>,
    // Declared ahead of `finisher` so plain drops join the particle worker before SegmentQueue closes.
    particle_worker: early_particles::LateParticleWorker,
    pending_particle_error: Option<String>,
    pub last_particle_wait_us: u64,
    last_particle_draws: usize,
    /// Particle frame-ring draws this frame / ring capacity / shared bind groups (SCENE line).
    pub p_slots: [u64; 3],
    /// The cast effects converted after the first frame, until they arrived.
    pub castbg: Option<mp::castbg::Background>,
    pub p_lit_images: bool,
    pub hdr: wgpu::Texture,
    pub hdr_v: wgpu::TextureView,
    pub normal_v: wgpu::TextureView,
    pub depth_v: wgpu::TextureView,
    pub caster_depth: Option<crate::classfx::paladin_aura::caster_depth::CasterDepth>,
    /// DLSS Super Resolution (None unless D2R_DLSS_SR / --dlss-sr).
    pub sr: Option<super::sr::ViewerSr>,
    /// Lightweight HDR + depth resampler when Render Scale is active without DLSS SR.
    pub render_scaler: Option<super::sr::RenderScaleUpscaler>,
    /// Active internal render scale percentage (`50..=150`, default `100`).
    pub resolution_scale: u32,
    /// Cached extent-independent SMAA programs reused across live resizes.
    pub smaa_programs: Option<Arc<crate::map_smaa::SmaaPrograms>>,
    /// What a live Video setting switch re-creates from (scene/live.rs).
    /// world step 5d-2: the live switch kit's inputs, taken by the viewer Scene (viewer scene.rs: Kit::new).
    pub kit_inputs: Option<(Arc<md::DisplayPrograms>, md::DisplayInputs, Arc<atm::AtmospherePrograms>)>,
    pub display_bloom: [f32; 4],
    pub ts: Option<Timestamps>,
    pub bound: BTreeMap<String, t::TerrainWindow>,
    /// Cached parsed `WindowKey`s of `self.bound` so `p_streamer.sync` never re-parses
    /// bound string keys or allocates a fresh `BTreeSet` every frame (`D2R_ENV_SCRATCH=0` off).
    pub resident_keys: BTreeSet<d2r_map::map_vfx::WindowKey>,
    pub bound_models: BTreeMap<String, sm::StandardWindow>,
    pub bound_grass: BTreeMap<String, gr::GrassWindow>,
    pub grass_released: BTreeSet<String>,
    #[cfg(feature = "map-scene")]
    pub bound_foliage: BTreeMap<String, fo::FoliageWindow>,
    #[cfg(feature = "map-scene")]
    pub foliage_shared: Option<Arc<fo::FoliageShared>>,
    /// 908-int3 (frame pacing, the 878 host's 900 recipe): Standard (own banks + render
    /// bundle), casters and foliage are bound on the binder thread; evicted windows
    /// domain state is released on the dropper thread after the frames that used it.
    pub binder: b9::Binder,
    /// parts B1.2a `--model-source instances`: the instance source the binder resolves
    /// Standard windows from (`None`: packet route).
    pub instance_models: Option<Arc<crate::map_instances::InstanceModels>>,
    pub finisher: super::submit::SegmentQueue, // Early in-order segment submits (D2R_SEGMENT_SUBMIT=0 off)
    pub dropper: b9::Dropper,
    pub frames_done: Arc<std::sync::atomic::AtomicU64>,
    /// (domain 0 Standard / 1 foliage, window) -> eviction generation at submission.
    pub bind_inflight: BTreeMap<(u8, String), u64>,
    pub evict_gen: BTreeMap<String, u64>,
    pub frame_now: u64,
    /// Scene clock (prep deterministic headless): `None` = held at 0 (headless initial load),
    /// `Some(b)` = clock `frame - b`. Interactive runs keep `Some(0)` (clock = frame counter).
    /// Render phase for T2x, atmosphere and scripted events. Placed particles use active game time.
    pub clock_base: Option<u64>,
    pub world_time: WorldTime,
    pub world_dt: f64,
    #[cfg(feature = "map-scene")]
    /// light1124 foliage20: (mesh kind, pair) from the first window holding draws of that kind
    /// (false = raw24 / VS key 1, true = raw20 / VS key 0).
    pair_rx: mpsc::Receiver<FoliageArrival>,
    #[cfg(feature = "map-scene")]
    pipes: Arc<crate::foliage_pipes::Pipes>, // Foliage pipelines created on the pair threads
    /// light1124 foliage20: refusal of a mesh kind's pair; windows needing that kind are refused.
    pub foliage_kind_refused: [Option<String>; 2],
    pub gpu_last_wanted: BTreeMap<String, u64>,
    pub upload_started: BTreeMap<String, Instant>,
    /// follow measurement: open visible-missing intervals (window -> start frame, frames per
    /// stage) and the per-stage window-frame totals of closed and open intervals.
    pub missing_open: BTreeMap<String, (u64, BTreeMap<&'static str, u64>)>,
    pub missing_stage_frames: BTreeMap<&'static str, u64>,
    pub missing_intervals: u64,
    pub upload_walls: std::collections::VecDeque<f32>,
    pub upload_seeded: bool,
    /// loadperf build 14: the first priming frame's wait for the start windows' preparation ran (`prime_wait_ms`).
    pub prime_waited: bool,
    /// While this window is neither uploaded nor bound, no other window begins its upload (set by
    /// the front end for the stage its first presented frame shows; None: every wanted window begins at once).
    pub upload_first: Option<String>,
    facts_tx: Ingress<(String, Window, RendererPrepared)>,
    pub facts_rx: mpsc::Receiver<(String, Window, Result<Arc<sm::StandardSourceFacts>, String>)>,
    extra_tx: Ingress<(String, Window, RendererPrepared)>,
    pub extra_rx: mpsc::Receiver<ExtraMsg>,
    /// startgate: windows whose grass/foliage facts arrived from the facts worker.
    pub extra_received: BTreeSet<String>,
    pub fact_frames: (AuthoredFrame, AuthoredFrame),
    pub coverages: std::collections::VecDeque<(t::TerrainCoverage, sm::StandardCoverage)>,
    pub coverage_submissions: std::collections::VecDeque<wgpu::SubmissionIndex>,
    /// The host lets the next frame end late: it calls [`Self::hand_over`] or [`Self::settle`] after it.
    pub late_end_allowed: bool,
    late_end: Option<LateEnd>,
    /// Time of the last handed-over present on the submit thread.
    pub late_present_ms: f32,
    pub pending_gpu: BTreeMap<u64, usize>,
    pub gpu_times: BTreeMap<u64, f64>,
    pub events: Vec<Value>,
    pub gpu_evictions: u64,
    pub cached_reuploads: u64,
    /// B10b: per-item refusals of this session (one console line per episode; PLAY.json).
    pub refusals: super::refusals::Refusals,
    /// Set by the caller each frame when its present hook submits by itself (DLSS NR
    /// on): segments 0-4 are then submitted before the hook. Default false (one submission).
    pub submit_before_present: bool,
    /// Pending uploads kept past the wanted set (frames x windows).
    pub upload_keeps: u64,
    /// B10b: (domain, window) binds refused for the current residency (0 Standard, 1 foliage, 2 terrain);
    /// cleared when the window is evicted (a re-upload binds again).
    pub bind_refused: BTreeSet<(u8, String)>,
    /// Windows ever GPU-evicted (re-upload accounting without scanning the event log).
    pub evicted_ever: BTreeSet<String>,
    pub prewarmed: bool,
    /// 908-int4 residency budget check: last DXGI local (usage, budget), the frame it was
    /// queried, frames non-visible uploads were held, idle windows retired for room.
    pub vram: Option<(u64, u64)>,
    /// perfb OP10: the VRAM Usage bar's figures from the same DXGI walk (vram_tracking::query_bar).
    pub vram_bar: Option<crate::vram_tracking::BarMemory>,
    /// perfb OP10 UMA: the rendering adapter's key (D3D12: its LUID and the game's unified-memory query), once.
    pub vram_key: Option<crate::vram_tracking::AdapterKey>,
    pub vram_at: u64,
    pub vram_holds: u64,
    pub vram_evictions: u64,
    /// Upload owners allowed for windows not in view: `vram_base`, lowered by the descriptor heap (descheap).
    pub vram_cap: usize,
    /// The cap from the current local budget at `window_est` bytes per window.
    pub vram_base: usize,
    /// Upload owners allowed for windows in view: the upload ledger, lowered by the descriptor heap only.
    pub view_cap: usize,
    pub window_est: u64,
    /// The idle keep before the cap lowers it.
    pub idle_wish: usize,
    pub vram_cap_holds: u64,
    /// arrow B5 (c): peak DXGI local usage seen (bytes) and peak count of GPU-anchored bound
    /// windows (the anchor's VRAM cost is the A/B of D2R_GPU_ANCHOR).
    pub vram_peak: u64,
    pub anchor_bound_peak: usize,
    /// follow step 4: idle windows kept bound up to this many (GPU_IDLE_KEEP_WINDOWS).
    pub idle_keep: usize,
    /// Set by the window priming loop; the frame
    /// streams, uploads and binds but draws nothing (no pass needs warm-up history before the
    /// first frame; one full offscreen frame runs after the start set is ready).
    pub prime_no_draw: bool,
    /// The last frame had an on-screen hole (eager upload stepping, see frame()).
    pub hole_last: bool,
    /// The last frame had an unbound `Class::Visible` footprint window (background upload fast flush).
    pub visible_missing_last: bool,
    /// Print the `906 UPLOAD PROBE` console line every probe interval (env D2R_UPLOAD_PROBE=1); otherwise only at a stall.
    pub upload_probe_print: bool,
    pub upload_progress_at: Option<Instant>,
    /// light1124 (B10): frames drawn without the shadow term because the key-light slice could
    /// not be fitted (total), and the first frame of the current unfitted run.
    pub shadow_unfitted_frames: u64,
    pub terrain_ring_overflow_logged: bool,
    /// Frame at which the shared model ring filled (one console line per episode).
    pub ring_m_full_since: Option<u64>,
    pub shadow_unfitted_since: Option<u64>,
    near_set_done: bool,
    copy_probe_tex: Option<wgpu::Texture>,
    pub receipt: Value,
    workers: SceneWorkers,
}

impl Scene {
    pub(super) fn start_bench_pass_trace(&mut self) {
        self.bench_pass = bench_pass_trace::Trace::open();
    }

    pub(super) fn finish_bench_pass_trace(&mut self) {
        if let Some(trace) = self.bench_pass.take() {
            trace.finish(&self.dev.device);
        }
    }

    pub fn new(dev: Device, args: SceneArgs, fact_frames: (AuthoredFrame, AuthoredFrame), window_keys: &[String]) -> Result<Self, Any> {
        Self::new_with_preload(dev, args, fact_frames, window_keys, None)
    }

    pub(super) fn new_with_preload(dev: Device, args: SceneArgs, fact_frames: (AuthoredFrame, AuthoredFrame), window_keys: &[String], preload: Option<&mut super::frontend::fx::StagePreload>) -> Result<Self, Any> {
        Self::new_on(dev,args,fact_frames,window_keys,preload,None)
    }

    pub(super) fn new_on(dev: Device, args: SceneArgs, fact_frames: (AuthoredFrame, AuthoredFrame), window_keys: &[String], preload: Option<&mut super::frontend::fx::StagePreload>, app: Option<&super::app_device::Borrowed>) -> Result<Self, Any> {
        // Ensure the production ramp bound starts fresh for every new scene/session.
        super::generated::NEAR_SET_DONE.store(false, std::sync::atomic::Ordering::Release);
        let render_workers = b9::WorkerFailures::default();
        let mut scene = SceneWorkers::construct(|workers| Self::build(dev, args, fact_frames, window_keys, workers, &render_workers, preload, app))
            .map_err(|cause| match render_workers.result() {
                Ok(()) => cause,
                Err(retire) => format!("{cause}; {retire}").into(),
            })?;
        // Construction resolves its initial catalogue synchronously. Only frame sync sends later requests.
        if let Some(g) = scene.generated.as_mut()
            && let Err(e) = g.scene.start_worker() {
            scene.stop_worker_ingress();
            return Err(super::scene_workers::failed(e, scene.finish_workers()).into());
        }
        Ok(scene)
    }

    pub(super) fn stop_worker_ingress(&mut self) {
        self.join_particles_latch();
        self.lava.seal();
        self.glass.seal();
        self.world_extra.seal();
        self.water_job.seal();
        self.water_deferred.take();
        if let Some(g) = self.generated.as_mut() { g.scene.stop_piece_ingress(); }
        if let Some(ps) = self.p_streamer.as_mut() {
            ps.footprints.jobs.cancel();
        }
        self.rock_ahead.cancel();
        self.workers.close_inputs();
    }

    pub(super) fn finish_workers(&mut self) -> Result<(), String> {
        self.finish_workers_with(|| {})
    }

    pub(super) fn finish_workers_with(&mut self, producers_stopped: impl FnOnce()) -> Result<(), String> {
        self.stop_worker_ingress();
        let pieces = self.generated.as_mut().map_or(Ok(()), |g| g.scene.finish_piece_worker());
        let footprints = self.p_streamer.as_mut().map_or(Ok(()), |ps| ps.footprints.jobs.finish());
        let sources = super::scene_workers::outcomes([pieces, self.workers.finish(), footprints, self.water_job.finish()]);
        self.lava.finish();
        self.world_extra.finish();
        self.binder.finish();
        let settled = self.settle().map(|_| ());
        self.particle_worker.finish();
        self.finisher.finish();
        producers_stopped();
        let drained = self.drain_checked(); // Drive callbacks before joining frame-gated releases.
        self.dropper.finish();
        super::scene_workers::outcomes([sources, settled, drained, self.render_workers.result()])
    }

    fn build(dev: Device, mut args: SceneArgs, fact_frames: (AuthoredFrame, AuthoredFrame), window_keys: &[String], workers: &mut SceneWorkers, render_workers: &b9::WorkerFailures, preload: Option<&mut super::frontend::fx::StagePreload>, app: Option<&super::app_device::Borrowed>) -> Result<Self, Any> {
        let frontend_scene = preload.is_some(); // Front-end stages run their own spot pass
        crate::vram_tracking::keep(&dev.device, &dev.info);
        // arrow VRAM guard (AUTHORED host limits): GPU window cap from the local budget.
        let vram_budget = crate::vram_tracking::query(dev.info.vendor, dev.info.device).map(|v| v.budget);
        // L11perf (PF3): the estimate follows the planned terrain ring edge (5904 at 4K); the peek does not freeze it.
        let window_mib_env = std::env::var("D2R_VRAM_WINDOW_MIB").ok();
        let ring_scaled = std::env::var("D2R_VRAM_RING_EST").map_or(true, |v| !matches!(v.trim(), "0" | "off"));
        let planned_ring = d2r_map::generation::terrain_cache::planned_ring_texels();
        let window_est = vram_window_est_at(window_mib_env.as_deref(), ring_scaled, planned_ring);
        let estimated_cap = vram_budget
            .map_or(args.gpu_windows.max(VRAM_WINDOWS_MIN), |b| vram_window_cap(b, window_est))
            .min(gpu::MAX_UPLOAD_WINDOWS);
        // The ledger only counts, so it always covers MAX_UPLOAD_WINDOWS: an app device keeps it for the whole session.
        let requested_limits = gpu::Limits {
            destination_bytes: args.upload_dest_mib << 20,
            staging_bytes: 256 << 20,
            resources: window_resource_limit(gpu::MAX_UPLOAD_WINDOWS),
            windows: gpu::MAX_UPLOAD_WINDOWS,
            chunk_bytes: 4 << 20,
            batch_copies: upload_batch_copies(),
            copy_estimate_ns: 150_000,
        };
        let limits = match app {
            Some(lease) => lease.upload_limits(requested_limits)?,
            None => requested_limits,
        };
        let vram_cap = estimated_cap.min(limits.windows);
        println!(
            "906 VRAM guard (AUTHORED host limits): local budget {} -> at most {vram_cap} GPU upload owners including retirements, up to {} for windows in view (requested {}, so {} rule; estimate {:.2} GiB each{}, {:.0} GiB reserve; DXGI usage guard holds non-visible uploads); upload stall exit after {UPLOAD_STALL_S} s, frame watchdog {FRAME_HANG_S} s",
            vram_budget.map_or("unavailable".to_string(), |b| format!("{:.2} GiB", b as f64 / (1u64 << 30) as f64)),
            limits.windows,
            args.gpu_windows,
            args.gpu_windows.min(vram_cap),
            window_est as f64 / (1u64 << 30) as f64,
            if window_mib_env.as_deref().and_then(|v| v.trim().parse::<u64>().ok()).is_some_and(|m| m > 0) {
                " (D2R_VRAM_WINDOW_MIB)".to_string()
            } else if window_est > VRAM_WINDOW_EST {
                format!(" (AUTHORED 0.25 GiB measured at ring 2304 + {:.1} MiB ring pair growth at ring {planned_ring}, L11perf)", (window_est - VRAM_WINDOW_EST) as f64 / (1u64 << 20) as f64)
            } else {
                format!(" (AUTHORED, measured 0.12-0.19 GiB per window at ring 2304; planned ring {planned_ring}{})", if ring_scaled { "" } else { ", D2R_VRAM_RING_EST=0" })
            },
            VRAM_BASE_RESERVE as f64 / (1u64 << 30) as f64
        );
        args.gpu_windows = args.gpu_windows.min(limits.windows);
        let idle_wish = gpu_idle_keep(std::env::var("D2R_GPU_IDLE_KEEP").ok().as_deref(), limits.windows);
        let idle_keep = idle_wish.min(vram_cap.saturating_sub(GPU_IDLE_KEEP_HEADROOM));
        println!("906 GPU idle keep (AUTHORED host limit GPU_IDLE_KEEP_WINDOWS {GPU_IDLE_KEEP_WINDOWS}, env D2R_GPU_IDLE_KEEP): idle windows stay bound up to {idle_keep} bound+pending (cap {vram_cap} minus {GPU_IDLE_KEEP_HEADROOM}); evict after {} idle frames above it", args.evict_after);
        crate::world_limits::start_frame_watchdog_checked(super::scene_hooks::frame_hang)?; // world step 5d-2 HOOK (viewer: settle the stdout relay, exit 3)
        let health = match app { Some(a) => a.health(&dev)?, None => Health::install(&dev) };
        let (device, queue) = (&dev.device, &dev.queue);
        let t0 = Instant::now();
        // The avatar and monster loads start now on their own threads and are joined at
        // their old place below (D2R_LOAD_PARALLEL1177=0: loaded there, one after the other).
        let mut loads = super::load::Loads::start(&args.root, args.player_actor);
        // Lap split of the setup (receipt `setup_split_ms`, in order).
        let mut split: Vec<(&str, f64)> = Vec::new();
        let mut lap = Instant::now();
        let mut mark = |name: &'static str, split: &mut Vec<(&str, f64)>| {
            split.push((name, ms(lap.elapsed())));
            lap = Instant::now();
        };
        // The start pieces (CPU only) are built on their own thread while the pipelines
        // below are created, and the grass domain starts at the rt pool switch instead of beside the terrain shadow
        // pipeline. Both were laps of this thread (measured 0.65 s and 1.0 s of a 3.1 s Scene::new).
        // D2R_SCENE_BESIDE=0: both in their old place, as before.
        let beside = scene_beside_on();
        let mut start_pieces = Some({
            let (root, source, keys, clock) = (args.root.clone(), args.generated_pieces.clone(), window_keys.to_vec(), args.clock_start);
            move || -> Result<Option<(GeneratedWorld, _)>, String> {
                let Some(source) = source else { return Ok(None) };
                let camp_on = std::env::var("D2R_CAMP").map_or(true, |v| v != "0");
                let start: BTreeSet<d2r_map::map_vfx::WindowKey> = keys.iter().map(|k| pv::parse_window_key(k)).collect::<Result<_, _>>().map_err(|e| e.to_string())?;
                let build_g = || -> Result<(pz::GeneratedScene, pz::WindowDelta), String> {
                    let mut builder = pz::PieceBuilder::new(&root, source.clone()).map_err(|e| e.to_string())?;
                    if frontend_scene {
                        builder = builder.with_frontend_planes(rp::rotated_planes_on());
                    }
                    let mut g = pz::GeneratedScene::new(builder).map_err(|e| e.to_string())?;
                    let pre = g.resolve_blocking(&start);
                    let mut d = g.sync(&start).map_err(|e| e.to_string())?;
                    d.pieces_in.extend(pre.pieces_in);
                    d.absent.extend(pre.absent);
                    d.failed.extend(pre.failed);
                    Ok((g, d))
                };
                let build_camp_fx = || -> super::camp::fx::CampFx {
                    if camp_on {
                        super::camp::fx::CampFx::from_plan(&root, &super::generated::plan_preset_units(), &super::campfire::initial(clock))
                    } else {
                        Default::default()
                    }
                };
                let build_camp_lights = |pieces: &[i64]| -> BTreeMap<i64, super::camp::PieceWork> {
                    if !camp_on || !super::camp::camp_lights_ahead_on() || pieces.is_empty() {
                        return BTreeMap::new();
                    }
                    let Ok(anchor) = mp::assembly_anchor(&root) else { return BTreeMap::new() };
                    let mut out = BTreeMap::new();
                    for &p in pieces {
                        if let Ok(Some(a)) = (source.assembly)(p) {
                            out.insert(p, super::camp::precompute_piece(p, &a, anchor));
                        }
                    }
                    out
                };
                // Overlap CampFx::from_plan (and piece-0 light precompute on plans)
                // beside GeneratedScene::resolve_blocking (`D2R_PIECE_SCENE_PAR=0`: sequential).
                let (g_res, camp_fx, pre_p0) = if crate::map_pieces::piece_scene_par_on() {
                    let seed_p0 = camp_on && super::camp::camp_lights_ahead_on() && source.area.is_some() && source.hybrid.is_none();
                    std::thread::scope(|s| {
                        let h_fx = s.spawn(build_camp_fx);
                        let h_l0 = seed_p0.then(|| s.spawn(|| build_camp_lights(&[0])));
                        let g_res = build_g();
                        let camp_fx = h_fx.join().unwrap_or_default();
                        let l0 = h_l0.and_then(|h| h.join().ok()).unwrap_or_default();
                        (g_res, camp_fx, l0)
                    })
                } else {
                    let g_res = build_g();
                    let camp_fx = build_camp_fx();
                    (g_res, camp_fx, BTreeMap::new())
                };
                let (g, d) = g_res?;
                let mut camp_lights_pre = pre_p0;
                if camp_on && super::camp::camp_lights_ahead_on() {
                    let rest: Vec<i64> = g.resident_pieces().into_iter().filter(|p| !camp_lights_pre.contains_key(p)).collect();
                    if !rest.is_empty() {
                        camp_lights_pre.extend(build_camp_lights(&rest));
                    }
                }
                let box_keys = g.environment().box_keys().to_vec();
                Ok(Some((GeneratedWorld { scene: g, box_keys, unresolved_effects: BTreeMap::new(), camp_fx, late: super::late_fx::on().then(|| super::late_fx::LateFx::new(&root)), camp_lights_pre }, d)))
            }
        });
        let mut pieces_job = match start_pieces.take_if(|_| beside) {
            Some(f) => Some(Beside::spawn("Scene::new start pieces", f)?),
            None => None,
        };
        // The camp object models (installed models of the plan's preset objects, no device object) load
        // on their thread from the top of Scene::new. In their old place, the last field of the scene, they held the
        // opening thread for 0.5 s after everything else was ready. D2R_CAMP_MODELS_BESIDE=0: there, as before.
        let camp_models_enabled = std::env::var("D2R_CAMP").map_or(true, |v| v != "0")
            && std::env::var("D2R_CAMP_MODELS").map_or(true, |v| v != "0");
        let mut camp_models_job = if camp_models_enabled && beside && !std::env::var("D2R_CAMP_MODELS_BESIDE").is_ok_and(|v| v.trim() == "0") {
            let root = args.root.clone();
            Some(Beside::spawn("Scene::new camp models", move || super::camp::fx::load_models(&root, &super::generated::plan_preset_units()))?)
        } else {
            None
        };
        // prep P2: results of the start thread (absent or failed ones are prepared below as before).
        let mut pre = args.prewarm.take();
        if let Some(p) = pre.as_mut() {
            if device.limits() != limits_dev() {
                println!("906 prewarm: device limits differ from the requested ones; display/atmosphere programs prepared again");
                (p.display, p.atmosphere) = (None, None);
            }
        }
        let pre_programs = pre.as_mut().and_then(|p| take(&mut p.programs, &mut p.log, "terrain programs"));
        let pre_standard = pre.as_mut().and_then(|p| take(&mut p.standard, &mut p.log, "standard program"));
        let mut census_job = None;
        let translations = super::scene_loads::translate(
            pre_programs,
            pre_standard,
            || t::TerrainPrograms::prepare(&args.root).map_err(|e| e.to_string()),
            || crate::standard_translate::viewer_program(&args.root, &args.stage_export).map_err(|e| e.to_string()),
            || {
                // 893 plane census off the frame thread (model roots as the 878 host's defaults).
                census_job = if args.generated_pieces.is_some() {
                    None
                } else {
                    let root = args.root.clone();
                    Some(std::thread::spawn(move || -> Result<rp::PlaneCensus, String> {
                        let roots: Vec<PathBuf> = ["artifacts/blood-moor-map-worker/source", "artifacts/blood-moor-endless151/source", ".local/extracted"].iter().map(|r| root.join(r)).collect();
                        let bytes = std::fs::read(root.join("artifacts/blood-moor-endless151/pipeline17/region-5/assembly.json")).map_err(|e| e.to_string())?;
                        rp::PlaneCensus::classify(&bytes, |m| {
                            for r in &roots {
                                if let Ok(b) = std::fs::read(r.join(m)) {
                                    return Ok(rp::model_planes(&b)?);
                                }
                            }
                            Err(rp::Error::Model { path: m.into(), message: "absent from every model root".into() })
                        })
                        .map_err(|e| e.to_string())
                    }))
                };
                match pre.as_mut().and_then(|p| take(&mut p.refl, &mut p.log, "reflection programs")) {
                    Some(r) => Ok(r),
                    None => refl::ReflectionPrograms::prepare_at(&args.root, crate::world_host::extent::scene_ext()).map_err(|e| e.to_string()),
                }
            },
        );
        let (programs, standard, refl_programs) = match translations {
            Ok(programs) => programs,
            Err(error) => {
                if let Some(job) = census_job {
                    let census = job.join().unwrap_or_else(|_| Err("plane census worker panicked".into())).map(drop);
                    return Err(super::scene_workers::failed(error, census).into());
                }
                return Err(error.into());
            }
        };
        mark("programs (terrain, standard, reflection)", &mut split);
        super::stop::check("Scene::new after programs (terrain, standard, reflection)")?; // start
        // 908 generated: pieces of the start catalogue built synchronously, later ones on a worker.
        // On their thread since the top of Scene::new, joined after the grass domain.
        let mut generated = match start_pieces.take() {
            Some(f) => f()?,
            None => None,
        };
        mark("generated start pieces", &mut split);
        super::stop::check("Scene::new after generated start pieces")?; // start
        let sampler_table = envm::original_sampler_table(&args.root)?;
        let sampler_descs: [wgpu::SamplerDescriptor<'static>; 2] = [envm::wgpu_sampler(&sampler_table[0])?, envm::wgpu_sampler(&sampler_table[1])?];
        mark("environment", &mut split);
        super::stop::check("Scene::new after environment")?; // start
        // The rt pool switch and the particle prewarm's device hand-over come
        // before the terrain pipelines (no pool member and no particle input is made in between), so the particle
        // start pipelines compile beside the scene's pipelines on a cold first start. D2R_SCENE_PIPES=0: after
        // the terrain shadow pipeline, as before.
        let start_pipelines_early = parallel_scene_pipelines_enabled();
        if start_pipelines_early {
            crate::rt_pool::enable();
            if let Some(h) = pre.as_ref().and_then(|p| p.device.as_ref()) {
                h.0.put((device.clone(), queue.clone()));
            }
        }
        // The grass domain starts here, after the rt pool switch (its place rule).
        let grass_job = if start_pipelines_early && beside {
            let (device, root, wgsl, ext) = (device.clone(), args.root.clone(), args.grass_wgsl.clone(), crate::world_host::extent::scene_ext());
            Some(Beside::spawn("Scene::new grass domain", move || gr::GrassDomain::new(&device, &root, &wgsl, [ext[0], ext[1]]))?)
        } else {
            None
        };
        // The shadow caster, AlphaThreshold and terrain shadow pipelines are built
        // at the same time as the terrain and Standard pipelines, each on its own thread, instead of in three steps one
        // after the other (GPU result, warm join: 369 + 364 + 305 ms of this thread). Their programs, the depth policy
        // and the shadow targets are taken here for that. D2R_SCENE_PIPES_ATONCE=0: the pipelines are built in
        // their old steps below (their inputs are still taken here).
        // 895 shadows (same recipe as the 878d host).
        let caster_programs = match pre.as_mut().and_then(|p| take(&mut p.caster, &mut p.log, "caster programs")) {
            Some(c) => c,
            None => sh::CasterPrograms::prepare(&args.root, &args.backend)?,
        };
        // The prop receiver pipeline builds beside the scene build; joined at
        // the binder start below.
        let receiver_start = crate::prop_receiver::PropReceiver::start(device, args.shadows);
        if args.shadows {
            crate::map_actor_shadow::unit_casters::prewarm(&dev.owner, &args.root);
        }
        let depth_policy = sh::depth_policy();
        let shadow_targets = sh::ShadowTargets::new(device, sh::RECEIVER_COMPARE);
        // The AlphaThreshold pipelines are built beside the caster pipeline
        // (their programs taken first); the receipt line and the errors keep their place.
        let alpha_threshold_programs = if d2r_map::generation::window_packets::packet::alpha_threshold_in_bank() {
            Some(match pre.as_mut().and_then(|p| take(&mut p.alpha, &mut p.log, "AlphaThreshold programs")) {
                Some(p) => p,
                None => at::AlphaThresholdPrograms::prepare(&args.backend)?,
            })
        } else {
            None
        };
        let terrain_shadow_prog = match pre.as_mut().and_then(|p| take(&mut p.terrain_shadow, &mut p.log, "terrain shadow program")) {
            Some(p) => p,
            None => sh::TerrainShadowProgram::prepare(&args.root)?,
        };
        // The Standard pipeline is built beside the terrain pipeline.
        let build_terrain_and_standard = || build_in_parallel("standard pipeline", || t::TerrainPipeline::new_order(device, &programs, t::terrain_last()), || sm::StandardPipeline::new_on(device, &standard, false));
        let build_caster_and_alpha = || {
            build_in_parallel(
                "AlphaThreshold pipelines",
                || sh::CasterPipeline::new(&dev.owner, &caster_programs, depth_policy).map_err(|e| e.to_string()),
                || alpha_threshold_programs.as_ref().map(|p| at::AlphaThresholdPipelines::new(&dev.owner, &args.root, p, depth_policy)),
            )
        };
        let terrain_shadow_new = || sh::TerrainShadowPipeline::new_order(device, &programs, &terrain_shadow_prog, &shadow_targets, t::terrain_last()).map_err(|e| e.to_string());
        let ((terrain_pipeline_result, standard_pipeline_result), mut caster_pair, terrain_shadow) = if start_pipelines_early && scene_pipes_at_once_on() {
            let (pair, (casters, shadow)) = build_in_parallel("caster, AlphaThreshold and terrain shadow pipelines", build_terrain_and_standard, || build_in_parallel("terrain shadow pipeline", build_caster_and_alpha, terrain_shadow_new));
            (pair, Some(casters), Some(shadow))
        } else {
            (build_terrain_and_standard(), None, None)
        };
        let mut pipeline = terrain_pipeline_result?;
        pipeline.use_samplers(t::original_samplers(device, &sampler_descs));
        // One bank slot per bound+pending window cap, so
        // every bound window can draw (was 8, from the 878 traversal host; the fly clipping).
        let ring = t::BankRing::new_terrain(device, 3, terrain_ring_windows(args.gpu_windows))?;
        println!("906 terrainring (AUTHORED host limit): terrain bank ring {} windows per frame (GPU window cap {}, floor {TERRAIN_RING_MIN}, ceiling {TERRAIN_RING_MAX}); drawn nearest-first from the eye", ring.capacity(), args.gpu_windows);
        let mut standard_pipeline = standard_pipeline_result?; // 919: naga-IR route on both backends
        standard_pipeline.use_samplers(t::original_samplers(device, &sampler_descs));
        standard_pipeline.lights = pipeline.lights.clone();
        if receiver_start.is_none() {
            // The in-world windows bind this pipeline (no prop receiver): its fade rows.
            crate::prop_receiver::install_ghost(device, &mut standard_pipeline, crate::standard_translate::StandardVariant::Typed);
        }
        let standard_pipeline = Arc::new(standard_pipeline);
        let ring_m = t::BankRing::new(device, 3, RING_M_BANKS)?; // Was 32
        mark("terrain and standard pipelines", &mut split);
        super::stop::check("Scene::new after terrain and standard pipelines")?; // start
        // Built above, at the same time as the terrain and Standard pipelines
        // (D2R_SCENE_PIPES_ATONCE=0: here, as before).
        let (caster_pipeline_result, alpha_pipeline_result) = caster_pair.take().unwrap_or_else(build_caster_and_alpha);
        let caster_pipe = Arc::new(caster_pipeline_result?);
        // A generated window's caster
        // culls (original model reads + mesh_binding_cull) are resolved on this worker when the window
        // enters the catalogue, so its bind-time add_generated hits the cache instead of reading models
        // on the frame thread (tbind runs: 0.8-0.96 s bind frames on 48-32). Rules and models unchanged.
        // D2R_CASTER_PREP=0: off (the reads happen at bind on the frame thread, as before).
        let (caster_warm, caster_warm_rx) = if std::env::var("D2R_CASTER_PREP").is_ok_and(|v| v.trim() == "0") {
            (None, None)
        } else {
            let (tx, rx) = workers.channel::<(String, Arc<Value>, Option<&'static str>)>()?;
            let (dtx, drx) = mpsc::channel();
            let (gate, root) = (caster_pipe.gate.clone(), args.root.clone());
            workers.spawner().spawn("caster-prep".into(), move |_| {
                while let Ok((k, row_or_draws, field)) = rx.recv() {
                    let t = Instant::now();
                    let draws = match field {
                        Some(f) => &row_or_draws["provenance"][f],
                        None => &*row_or_draws,
                    };
                    let s = gate.warm_generated(&root, draws);
                    if dtx.send((k, s, t.elapsed().as_secs_f64() * 1e3)).is_err() {
                        break;
                    }
                }
                Ok(())
            })?;
            (Some(tx), Some(drx))
        };
        // parts 2b: AlphaThreshold programs when the producer appends AT draws (default on since parts; D2R_AT_IN_BANK=0 turns them off).
        let alpha_pipe = match alpha_pipeline_result {
            // Built above beside the caster pipeline
            Some(pipe) => {
                let pipe = pipe?;
                println!("906 AlphaThreshold {}", pipe.receipt);
                Some(Arc::new(pipe))
            }
            None => None,
        };
        // parts B1.2a `--model-source instances`: Standard vertices, indices and model images
        // from the GPU asset cache, resolved per window on the binder. Only the pinned region-5
        // scene exists as an instance source; other windows are refused (standard_bind), never
        // drawn from the packet. Generated windows need the B1.2b references: refused at start.
        let instance_models = match (args.model_source_instances, args.generated_pieces.is_some()) {
            (false, _) => None,
            (true, true) => return Err("--model-source instances: generated windows need the B1.2b thin-packet model references (bank); refused, no packet fallback".into()),
            (true, false) => {
                let t = Instant::now();
                let m = crate::map_instances::InstanceModels::region5(&args.root, device.clone(), queue.clone(), 1 << 30).map_err(|e| e.to_string())?;
                println!("906 model source: instances (parts B1.2a; region-5 scene {:.0} ms; windows outside it are refused)", t.elapsed().as_secs_f64() * 1e3);
                Some(Arc::new(m))
            }
        };
        // The in-world Standard props bind through the shadow receiver pair
        // (`crate::prop_receiver`; off: D2R_PROP_RECEIVER=0). A failure keeps the old non-receiving pair.
        // The prop receiver is the decal receiver (`crate::model_decals`; off:
        // D2R_MODEL_DECALS=0) with its own decal-carrying grid and the terrain decal arrays.
        let model_decals = if receiver_start.is_some() { crate::model_decals::ModelDecals::new(device) } else { None };
        let receiver = crate::prop_receiver::PropReceiver::finish_with_decals(receiver_start, device, &standard_pipeline, &shadow_targets, model_decals.as_ref()).unwrap_or_else(|e| {
            println!("1208 prop receiver WITHHELD ({e}): in-world Standard props bind the non-receiving pair");
            None
        });
        let model_decals = model_decals.filter(|_| receiver.as_ref().is_some_and(|r| r.receives_decals));
        // The world spot shadow pass of the shadowCaster spots (prop receivers' t72 / CB6).
        let world_spot = if frontend_scene { None } else { super::world_spot_shadow::open(&dev, &args.root, caster_pipe.gate.clone(), receiver.as_ref()) };
        let binder = b9::Binder::try_start_with_alpha(b9::BinderKit { device: device.clone(), queue: queue.clone(), standard: standard_pipeline.clone(), casters: caster_pipe.clone(), receiver }, alpha_pipe.clone(), render_workers.clone())?;
        let dropper = b9::Dropper::try_start_with_device(
            Some(queue.clone()),
            Some(device.clone()),
            Some(health.clone()),
            render_workers.clone(),
        )?;
        let frames_done = dropper.frames_done();
        mark("shadow casters and AlphaThreshold", &mut split);
        super::stop::check("Scene::new after shadow casters and AlphaThreshold")?; // start
        // The terrain shadow pipeline built above, or built now.
        let terrain_shadow_get = move || match terrain_shadow {
            Some(built) => built,
            None => terrain_shadow_new(),
        };
        // With the early rt pool switch above, the grass domain is built beside
        // the terrain shadow pipeline (D2R_SCENE_PIPES=0: after it, as before).
        let (terrain_shadow, grass_domain_result) = if let Some(job) = grass_job {
            let ts = terrain_shadow_get()?;
            (ts, Some(job.join()))
        } else if start_pipelines_early {
            let (ts, g) = build_in_parallel("grass domain", terrain_shadow_get, || gr::GrassDomain::new(device, &args.root, &args.grass_wgsl, [crate::world_host::extent::scene_ext()[0], crate::world_host::extent::scene_ext()[1]]));
            (ts?, Some(g))
        } else {
            (terrain_shadow_get()?, None)
        };
        if !start_pipelines_early {
            crate::rt_pool::enable();
            if let Some(h) = pre.as_ref().and_then(|p| p.device.as_ref()) {
                h.0.put((device.clone(), queue.clone())); // prep #1a HOOK (particles): after the rt pool switch, so the OIT targets join it
            }
        }
        // Grass is on by default with programs translated at start; `--grass-wgsl <dir>`
        // is a labelled diagnostic override. A translator refusal leaves the run without grass, named.
        let grass_dom = match grass_domain_result.unwrap_or_else(|| gr::GrassDomain::new(device, &args.root, &args.grass_wgsl, [crate::world_host::extent::scene_ext()[0], crate::world_host::extent::scene_ext()[1]])) {
            // The grass lighting PS reads the shared shadow array (t39/s6); D2R_GRASS_SHADOW=0 off.
            Ok(mut g) => {
                if let Err(e) = g.draw.use_light_buffers(pipeline.lights.clone()) {
                    eprintln!("viewer: grass kept private light buffers ({e})");
                }
                Some(Arc::new(g.with_shadow_receiver(&shadow_targets)))
            }
            Err(e) => {
                eprintln!("viewer: GRASS OFF: {e}");
                None
            }
        };
        if let Some(gd) = &grass_dom {
            // Budget checks of the grass pool's trim (the 878 host sets the same adapter).
            gd.grass_pool.set_adapter(dev.info.vendor, dev.info.device);
            // Explicit retained-staging budget (AUTHORED; default = the earlier implicit 384 MiB).
            gd.grass_pool.set_staging_budget(crate::map_grass_placement::viewer_staging_budget());
        }
        // The window-independent grass/foliage start work
        // (the grass_clutter domain, the light1124 caster pair and the bush prepass translations) starts now on its
        // own thread instead of at the first window (D2R_PRETRANS_EARLY=0 off).
        #[cfg(feature = "map-scene")]
        super::early_vegetation::start(workers.spawner(), device, queue, grass_dom.as_ref(), args.foliage, &args.backend, window_keys);
        mark("terrain shadow and grass", &mut split);
        super::stop::check("Scene::new after terrain shadow and grass")?; // start
        if let Some(job) = pieces_job.take() {
            generated = job.join()?;
            mark("generated start pieces (waited, own thread)", &mut split);
            super::stop::check("Scene::new after generated start pieces")?; // start
        }
        // `--clock-start slot,frac` declares the clock start (as traversal); default allocated (tick 0).
        let clock_start = match args.clock_start {
            Some((t, f)) => envm::ClockStart::At(t, f),
            None => envm::ClockStart::Allocated,
        };
        let mut env = match &generated {
            Some((g, _)) => envm::MapEnvironment::load_generated(&args.root, g.scene.environment(), clock_start)?,
            None => envm::MapEnvironment::load(&args.root, clock_start)?,
        };
        super::frontend::vis::apply(&args.root, &mut env);
        // Admission rows produced by the environment (no captured setter-row files).
        let admission = env.admission_rows()?;
        let scope = if args.foliage { gpu::UploadScope::OriginalTerrainStandardFoliageDomain } else { gpu::UploadScope::OriginalTerrainAndStandardDomain };
        let queue_owner = match app {
            Some(lease) => lease.uploads(&dev, limits, scope)?,
            None => unsafe { gpu::UploadQueue::new_scoped(device.clone(), queue.clone(), 1, health.clone(), limits, scope)? },
        };
        let uploads = Uploads::new(queue_owner.for_attached_host()?, limits.windows)?;
        // loadperf build 57: fill the staging ring during Scene::new off the frame thread so
        // Frame 1 never stalls waiting on `prewarm_staging` (D2R_PREWARM_ASYNC=0: Frame 1 sync).
        if prewarm_async_on() {
            let q = uploads.queue().clone();
            workers.spawner().spawn("prewarm-staging".into(), move |_| {
                let _ = q.prewarm_staging();
                Ok(())
            })?;
        }
        mark("upload queue", &mut split);
        super::stop::check("Scene::new after upload queue")?; // start
        let target = |format, label| scene_target(device, format, label, crate::world_host::extent::scene_ext());
        let hdr = target(crate::formats::hdr_format(), "906 HDR o0");
        // The second HDR target of the ping-pong pair (D2R_HDR_PINGPONG=0: none).
        if crate::hdr_pair::on() {
            crate::hdr_pair::register(&hdr, &target(crate::formats::hdr_format(), "906 HDR o0 pair 1 (perf)"));
        }
        // Scene targets at the render extent; with SR the display chain, atmosphere and
        // NR read the SR output and an output-size depth (OFF unless D2R_DLSS_SR).
        let normal = target(crate::formats::scene_normal_format(), "906 normal o1");
        let depth = target(crate::scene_marks::scene_depth_format(device), "906 depth");
        let (hdr_v, normal_v, depth_v) = (hdr.create_view(&Default::default()), normal.create_view(&Default::default()), depth.create_view(&Default::default()));
        let sr = super::sr::ViewerSr::new(device, queue, &depth_v)?;
        let out_ext = super::extent::ext();
        let render_ext = super::extent::scene_ext();
        let render_scaler = if sr.is_none() && render_ext != out_ext {
            Some(super::sr::RenderScaleUpscaler::new(device, queue, &hdr, &depth_v, render_ext, out_ext)?)
        } else {
            None
        };
        let (display_in, out_depth_v) = match (&sr, &render_scaler) {
            (Some(s), _) => (s.output(), s.depth_out_view().clone()),
            (None, Some(sc)) => (sc.output(), sc.depth_out_view().clone()),
            (None, None) => (&hdr, depth_v.clone()),
        };
        let dp = match pre.as_mut().and_then(|p| take(&mut p.display, &mut p.log, "display programs")) {
            Some(p) => p,
            None => md::DisplayPrograms::prepare(&args.root, &device.limits())?,
        };
        // Bloom and grading LUT base constants from the active visual profile.
        let display_bloom = env.bloom_fields()?;
        let display_lut = env.grading_lut()?;
        let di = md::DisplayInputs::load_at_with_profile(&args.root, (super::extent::ext()[0], super::extent::ext()[1]), display_bloom, &display_lut)?;
        let display = md::MapDisplay::new(device, queue, &dp, &di, display_in)?;
        mark("display", &mut split);
        super::stop::check("Scene::new after display")?; // start
        // 896 atmosphere apply (hooks as the 878d host).
        let atmo_programs = match pre.as_mut().and_then(|p| take(&mut p.atmosphere, &mut p.log, "atmosphere programs")) {
            Some(p) => p,
            None => atm::AtmospherePrograms::prepare(&args.root, &device.limits())?,
        };
        // SMAA/ASSAO programs from the start thread when present (else prepared here);
        // keep the extent-independent SMAA programs cached on the scene for fast live resizes.
        let aa_mode = crate::map_smaa::AaMode::from_env()?;
        let prewarmed_smaa = pre.as_mut().and_then(|p| take(&mut p.smaa, &mut p.log, "SMAA programs"));
        let smaa_programs = if aa_mode == crate::map_smaa::AaMode::Off {
            None
        } else {
            match prewarmed_smaa {
                Some(p) => Some(p),
                None => Some(crate::map_smaa::SmaaPrograms::prepare(&args.root, &device.limits())?),
            }
        };
        let smaa_for_init = smaa_programs.clone();
        let assao_programs = pre.as_mut().and_then(|p| take(&mut p.assao, &mut p.log, "ASSAO programs"));
        let (atmosphere_result, assao_result) = build_in_parallel(
            "ASSAO",
            || -> Result<_, Any> {
                let atmosphere = atm::MapAtmosphere::new(device, queue, &atmo_programs, &out_depth_v, (super::extent::ext()[0], super::extent::ext()[1]), display.bloom_scene.format())?; // formats HOOK (HDR o0 in the original R11G11B10_FLOAT; off D2R_FORMAT_HDR=0) (the atmosphere writes the bloom scene)
                let atmo_env = atm::AtmosphereEnvironment::new(&env)?;
                let smaa = crate::map_smaa::MapSmaa::new_with(device, queue, &args.root, aa_mode, smaa_for_init, display.aa_target(), &out_depth_v, &atmosphere.linear_depth)?;
                Ok((atmosphere, atmo_env, smaa))
            },
            || crate::map_assao::MapAssao::from_env_with(device, queue, &args.root, assao_programs, &hdr, &normal_v, &depth_v), // 925 HOOK (AO): original ASSAO (D2R_AMBIENT_OCCLUSION)
        );
        let (atmosphere, atmo_env, smaa) = atmosphere_result?;
        let assao = assao_result?;
        mark("atmosphere, SMAA, ASSAO", &mut split);
        super::stop::check("Scene::new after atmosphere, SMAA, ASSAO")?; // start
        // 887/899 map particles: native original programs, object effects, lit variants.
        let mut start_events = vec![];
        let (p_streamer, p_gpu) = if let Some((g, d)) = generated.as_mut() {
            // prep P2: the catalogue (and its pair translations) from the start thread when present.
            let (p_catalogue, p_core) = match pre.as_mut().and_then(|p| take(&mut p.particles, &mut p.log, "particle catalogue")) {
                Some(b) => (b.catalogue, b.core),
                None => {
                    super::stop::check("Scene::new: particle catalogue")?; // start: no second build after a stop
                    let lava_fx = super::generated::plan_area()
                        .filter(|&(act, level)| super::lava::area_has_lava(act, level))
                        .and_then(|(_, level)| super::lava_fx::level_with_fx(level));
                    (catalogue_with_preload(&args.root, args.live_orbs, args.player_actor, args.particle_lit, lava_fx, preload)?, None)
                }
            };
            super::stop::check("Scene::new: particle catalogue taken")?; // start
            let mut p_streamer = mp::ParticleStreamer::new(p_catalogue.clone(), BTreeMap::new())?;
            g.apply(d, &mut p_streamer, &mut start_events, 0)?;
            p_streamer.attach_native(mp::native_particles::NativeConfig::new(&args.root))?;
            if args.live_orbs {
                p_streamer.attach_live_orbs(&args.root, None)?;
                // D2R_SKULL_LIVE=recorded|poses draws the flying skulls from live original
                // programs (recorded rows = the recordings' frames; poses = play mode); unset = recorded frames.
                // Unset and the skull records came from the prepared entry (no
                // recordings under --root) = live, rows by grass (pose rows without flight-history22.bin).
                let skull_live = std::env::var("D2R_SKULL_LIVE").ok().or_else(|| mp::skull::live_default(&p_streamer.catalogue).then(|| "auto".to_owned()));
                if let Some(v) = skull_live {
                    let r = if v == "auto" { p_streamer.attach_skulls_live_auto(&args.root).map(drop) } else { p_streamer.attach_skulls_live(&args.root, v != "poses") };
                    if let Err(e) = r {
                        println!("906 skull flights LIVE WITHHELD ({e}); packaged frames drawn");
                    }
                }
                println!("{}", mp::skull::route_line(&p_streamer, &args.root));
            }
            // 908-int5: the output extent (uhd923 converted only the pinned branch; `prepare` is
            // prepare_at(1920x1080), so --generated --extent 3840x2160 refused the HDR target).
            super::stop::check("Scene::new: particle pipelines")?; // start
            // prep #1a HOOK (particles): the core from the prewarm thread + the soft depth view here;
            // absent, failed or built for another extent / compare: prepared here as before.
            let ext = crate::world_host::extent::scene_ext();
            let prewarmed = match p_core {
                None => None,
                Some((Err(e), own, waited)) => {
                    println!("{}", super::particles::route_line(&format!("prewarm core failed ({e}); prepared in Scene::new"), own, waited));
                    None
                }
                Some((Ok(core), own, waited)) if core.extent() == ext => match core.finish(device, &depth_v, &fact_frames.0.projection) {
                    Ok(mut g) => {
                        if std::env::var("D2R_PARTICLE_RESOLVE_REBIND").map_or(true, |v| v.trim() != "0") {
                            g.attach_scene_pair(device, &hdr);
                        }
                        println!("{}", super::particles::route_line("GPU core from the prewarm thread, soft depth added in Scene::new", own, waited));
                        Some(g)
                    }
                    Err(e) => {
                        println!("{}", super::particles::route_line(&format!("prewarm core refused ({e}); prepared in Scene::new"), own, waited));
                        None
                    }
                },
                Some((Ok(core), own, waited)) => {
                    println!("{}", super::particles::route_line(&format!("prewarm core extent {:?} differs from the scene extent {ext:?}; prepared in Scene::new", core.extent()), own, waited));
                    None
                }
            };
            let p_gpu = match prewarmed {
                Some(g) => g,
                None => {
                    super::stop::check("Scene::new: particle pipelines (fallback)")?; // start
                    mp::particle_gpu::MapParticlesGpu::prepare_at(device, queue, &args.root, &p_catalogue, &depth_v, &fact_frames.0.projection, ext)?
                }
            };
            (p_streamer, p_gpu)
        } else {
            let p_assembly = std::fs::read(args.root.join(mp::PARTICLE_ASSEMBLY))?;
            let p_windows: Vec<d2r_map::map_vfx::WindowKey> = window_keys.iter().map(|k| d2r_map::map_vfx::parse_window(k)).collect::<Result<_, _>>()?;
            let p_index = d2r_map::map_vfx::WindowVfx::build(&p_assembly, mp::assembly_anchor(&args.root)?, &p_windows)?;
            let p_objects = mp::object_effects(&args.root, &p_assembly, &p_windows)?;
            let mut p_keys = p_index.effect_keys();
            p_keys.extend(p_objects.iter().map(|o| o.placement.effect_key()));
            // diablo avatar casts (bounded block): DiabFire 195 needs the Flame Circle bundle; absent = cast effect withheld.
            if args.player_actor {
                for (k, dir) in mp::diablo::DIABLO_BUNDLES {
                    if mp::diablo::bundle_available(&args.root, dir) {
                        p_keys.insert(k.to_string());
                    } else {
                        println!("906 skill DiabFire effect WITHHELD (unresolved input: {dir})");
                    }
                }
            }
            let p_catalogue = Arc::new(mp::Catalogue::load_with(&args.root, &p_keys, args.particle_lit)?);
            let mut p_streamer = mp::ParticleStreamer::new(p_catalogue.clone(), p_index.windows.clone())?;
            p_streamer.add_objects(p_objects)?;
            p_streamer.attach_native(mp::native_particles::NativeConfig::new(&args.root))?;
            let p_gpu = mp::particle_gpu::MapParticlesGpu::prepare_at(device, queue, &args.root, &p_catalogue, &depth_v, &fact_frames.0.projection, crate::world_host::extent::scene_ext())?;
            (p_streamer, p_gpu)
        };
        mark("particles", &mut split);
        super::stop::check("Scene::new after particles")?; // start
        let ts = device.features().contains(wgpu::Features::TIMESTAMP_QUERY).then(|| Timestamps {
            set: device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("906 frame timestamps"), ty: wgpu::QueryType::Timestamp, count: 2 * TS_RING as u32 }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor { label: Some("906 ts resolve"), size: wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT * TS_RING as u64, usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false }),
            readback: (0..TS_RING).map(|_| device.create_buffer(&wgpu::BufferDescriptor { label: Some("906 ts readback"), size: 16, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })).collect(),
            ready: (0..TS_RING).map(|_| Arc::new(AtomicBool::new(false))).collect(),
            busy: vec![false; TS_RING],
            period: queue.get_timestamp_period(),
            next: 0,
        });
        // Standard admission facts off the frame thread.
        let (facts_tx, facts_rx_worker) = workers.channel::<(String, Window, RendererPrepared)>()?;
        let (facts_done_tx, facts_rx) = mpsc::channel();
        let (bounds_tx, bounds_rx) = mpsc::channel();
        // A pool of facts threads on the one queue (`standard_facts`; results unchanged).
        let facts_rx_worker = Arc::new(Mutex::new(facts_rx_worker));
        for n in 0..super::standard_facts::threads() {
            let ff = fact_frames.clone();
            let (facts_rx_worker, bounds_tx, facts_done_tx) = (facts_rx_worker.clone(), bounds_tx.clone(), facts_done_tx.clone());
            workers.spawner().spawn(if n == 0 { "906 standard facts".into() } else { format!("906 standard facts {n}") }, move |_| {
                let setters = t::MapSetterRows { sh: admission.sh, day: admission.day, exposure: admission.exposure };
                loop {
                    let job = facts_rx_worker.lock().unwrap_or_else(|e| e.into_inner()).recv();
                    let Ok((k, w, src)) = job else { break };
                    let r = sm::check_standard_source(&src, [&ff.0, &ff.1], &setters).map(Arc::new).map_err(|e| e.to_string());
                    if let Ok(f) = &r {
                        if let Ok(b) = sh::caster_bounds(&src, f) {
                            let _ = bounds_tx.send((k.clone(), Arc::new(b)));
                        }
                    }
                    drop(src);
                    if facts_done_tx.send((k, w, r)).is_err() {
                        break;
                    }
                }
                Ok(())
            })?;
        }
        drop((bounds_tx, facts_done_tx));
        // Grass/foliage facts (and the first foliage pair) off the frame thread.
        let (extra_tx, extra_rx_worker) = workers.channel::<(String, Window, RendererPrepared)>()?;
        let (extra_done_tx, extra_rx) = mpsc::channel::<ExtraMsg>();
        #[cfg(feature = "map-scene")]
        let (pair_tx, pair_rx) = mpsc::channel::<FoliageArrival>();
        #[cfg(feature = "map-scene")]
        let pipes = crate::foliage_pipes::Pipes::new(dev.owner.clone(), queue.clone(), args.root.clone(), args.backend.clone(), depth_policy, caster_pipe.view_cb.clone(), crate::map_foliage::SetterRows { sh: admission.sh, day: admission.day, exposure: admission.exposure });
        {
            #[cfg(feature = "map-scene")]
            let pipes_w = pipes.clone();
            let root = args.root.clone();
            let (grass_on, foliage_on) = (grass_dom.is_some(), args.foliage);
            let route = args.backend.clone();
            let (dev_w, queue_w, grass_w) = (device.clone(), queue.clone(), grass_dom.clone());
            let submission_gate = uploads.queue().submission_gate();
            let frames_w = fact_frames.clone();
            workers.spawner().spawn("906 extra facts".into(), move |_children| {
                let _ = (&root, foliage_on, &route, &frames_w);
                #[cfg(feature = "map-scene")]
                let rows_w = crate::map_foliage::SetterRows { sh: admission.sh, day: admission.day, exposure: admission.exposure };
                #[cfg(feature = "map-scene")]
                let programs = Arc::new(crate::map_draw::OriginalPrograms::load(&root).map_err(|e| e.to_string())?);
                #[cfg(feature = "map-scene")]
                let mut pair_sent = [false; 2];
                // Deliver the primary before starting any optional tile material work.
                // Both admission paths share one scene-local sender. Its last drop
                // closes the receiver before SceneWorkers finishes joining children.
                let deliver = {
                    #[cfg(feature = "map-scene")]
                    let (requests, dev, queue, domain, gate) = (gr::secondary::Requests::default(),
                        dev_w.clone(), queue_w.clone(), grass_w.clone(), submission_gate.clone());
                    Arc::new(move |_workers: &super::scene_workers::Spawner, done: &mpsc::Sender<ExtraMsg>,
                        k: String, w: Window, src: RendererPrepared, grass: ExtraGrass| {
                        #[cfg(feature = "map-scene")]
                        let job = grass.as_ref().and_then(|r| r.as_ref().ok()).and_then(|g| requests.prepare(g, &src));
                        if done.send(ExtraMsg::Grass(k, w, grass)).is_err() { return false; }
                        #[cfg(feature = "map-scene")]
                        if let (Some(job), Some(d)) = (job, &domain) {
                            requests.enqueue(_workers, &dev, &queue, d, &gate, job);
                        }
                        drop(src);
                        true
                    })
                };
                // 878c: grass placement/atlas prebuilt off the frame thread.
                let grass_of = move |src: &RendererPrepared| -> ExtraGrass {
                    let grass = grass_on.then(|| {
                        let biome = super::generated::window_biome(src.key());
                        // the biome of the window's grass and Clutter
                        // domain (None = the Act I default).
                        println!("906 CLUTTER window {}: grass/clutter biome {}", src.key(), biome.as_deref().unwrap_or("None (act1_outdoors default)"));
                        gr::grass_facts_for_biome(src, biome.as_deref()).map(Arc::new).map_err(|e| e.to_string())
                    });
                    match (grass, &grass_w) {
                        (Some(Ok(g)), Some(gd)) => Some(
                            g.prebuild_with_submission(&dev_w, &queue_w, gd, src, &submission_gate)
                                .map(|_| g)
                                .map_err(|e| e.to_string()),
                        ),
                        (g, _) => g,
                    }
                };
                // early: the grass facts on their own thread, so a grass_clutter domain setup (seconds with cold
                // translations) does not hold back the foliage facts of this and every later window.
                let (grass_inline, grass_tx) = if foliage_facts_early() {
                    let (tx, rx) = mpsc::channel::<(String, Window, RendererPrepared)>();
                    let done = extra_done_tx.clone();
                    let deliver = deliver.clone();
                    _children
                        .spawn("906 grass facts (early)".into(), move |children| {
                            while let Ok((k, w, src)) = rx.recv() {
                                let grass = grass_of(&src);
                                if !deliver(children, &done, k, w, src, grass) {
                                    break;
                                }
                            }
                            Ok(())
                        })
                        .map_err(|e| format!("early: grass facts thread: {e}"))?;
                    (None, Some(tx))
                } else {
                    (Some(grass_of), None)
                };
                while let Ok((k, w, src)) = extra_rx_worker.recv() {
                    // The foliage facts and the first pair spawn before the grass
                    // prebuild (the first one creates the grass_clutter domain); D2R_PAIR_FIRST=0 = grass first.
                    let grass_early = grass_inline.as_ref().filter(|_| !crate::pairfirst::on()).map(|g| g(&src));
                    #[cfg(feature = "map-scene")]
                    let foliage = foliage_on.then(|| fo::foliage_facts(&root, &src, &programs).map(Arc::new).map_err(|e| e.to_string()));
                    #[cfg(feature = "map-scene")]
                    let foliage = match foliage {
                        Some(Ok(ff)) if ff.draws > 0 => Some(ff.preadmit(&rows_w, [&frames_w.0, &frames_w.1]).map(|_| ff).map_err(|e| e.to_string())),
                        f => f,
                    };
                    #[cfg(feature = "map-scene")]
                    // light1124 foliage20: one pair per mesh kind, from the first window holding that kind.
                    if let Some(Ok(ff)) = &foliage {
                        for kind in [false, true] {
                            if !pair_sent[usize::from(kind)] && ff.candidate.draws().iter().any(|d| d.foliage20 == kind) {
                                pair_sent[usize::from(kind)] = true;
                                let (ff, route, pair_tx) = (ff.clone(), route.clone(), pair_tx.clone());
                                let pipes_k = pipes_w.clone();
                                let build = move || {
                                    // The raw24 pair, the bush pairs and the light1124
                                    // caster pair are prepared at the same time (cold first start: 3.2 + 7.6 + 2.8 s of
                                    // translation one after another on this thread). Same requests and results; the stashes
                                    // still come before the raw24 pair is sent. D2R_PRETRANS_PREFETCH=0: one after another.
                                    let (mut pair, mut opaque, mut shadow) = (None, None, None);
                                    let mut jobs: Vec<Box<dyn FnOnce() + Send + '_>> = vec![Box::new(|| {
                                        pair = Some(fo::prepare_pair_of(&ff, &route, kind).map_err(|e| e.to_string()).and_then(|p| p.ok_or_else(|| "foliage20: no draw of this kind".to_string())));
                                    })];
                                    jobs.push(Box::new(|| opaque = Some(crate::map_foliage_opaque::prepare_kind(&ff, &route, kind))));
                                    if !kind {
                                        jobs.push(Box::new(|| shadow = Some(crate::map_foliage_shadow::prepare(&route))));
                                    }
                                    crate::pretrans::at_once(jobs);
                                    pipes_k.prebuild(kind, pair.as_ref(), opaque.as_ref(), shadow.as_ref()); // The objects the arrival created
                                    let _ = pair_tx.send(FoliageArrival {
                                        kind,
                                        weighted: pair.expect("prefetch1177: the pair job ran"),
                                        opaque: opaque.and_then(|r| r.map_err(|e| e.to_string()).transpose()),
                                        shadow: shadow.and_then(|r| r.map_err(|e| e.to_string()).transpose()),
                                    });
                                    pipes_k.sent(kind);
                                };
                                // The pair translations
                                // (prepare_pair_of + the bush/light1124 passes) run on their own thread, so the
                                // grass and foliage facts of every window no longer queue behind them (zip -20 first
                                // start: grass of the start windows bound ~20 s after the first frame, and the bind
                                // gate held production until then). Same order inside the pair.
                                // D2R_FOLIAGE_PAIR_THREAD=0 = former (inline on this worker).
                                if pair_thread() {
                                    if let Err(e) = _children.spawn(format!("906 foliage pair {} (pairthread)", u8::from(kind)), move |_| { build(); Ok(()) }) {
                                        return Err(format!("pairthread: foliage pair thread: {e}"));
                                    }
                                } else {
                                    build();
                                }
                            }
                        }
                    }
                    #[cfg(not(feature = "map-scene"))]
                    let foliage = ();
                    if let Some(tx) = &grass_tx {
                        if extra_done_tx.send(ExtraMsg::Foliage(k.clone(), w.clone(), foliage)).is_err() || tx.send((k, w, src)).is_err() {
                            break;
                        }
                        continue;
                    }
                    let grass = match (grass_early, &grass_inline) {
                        (Some(g), _) => g,
                        (None, Some(g)) => g(&src),
                        (None, None) => None,
                    };
                    if extra_done_tx.send(ExtraMsg::Foliage(k.clone(), w.clone(), foliage)).is_err() || !deliver(_children, &extra_done_tx, k, w, src, grass) {
                        break;
                    }
                }
                Ok(())
            })?;
        }
        let mut generated = generated.map(|(g, _)| g);
        let camp_lights_pre = generated.as_mut().map(|g| std::mem::take(&mut g.camp_lights_pre)).unwrap_or_default();
        mark("worker threads", &mut split);
        super::stop::check("Scene::new after worker threads")?; // start
        let mut receipt = json!({"adapter":dev.info.name,"memory_hints":format!("{:?} (908-int4 AUTHORED allocator policy)", memory_hints()),"backend":format!("{:?}",dev.info.backend),"terrain_prep_key":programs.receipt["pixel_preparation_key"],
            "standard":standard.receipt,"environment":env.receipt(),"grass":grass_dom.is_some(),"foliage":args.foliage,"particles":{"native":true,"lit":args.particle_lit},"shadows":args.shadows,"ppr":args.ppr,"atmosphere":atmosphere.receipt,
            "unit_light":if args.unit_light {"original player unit light (901) at the player (--play, also in free fly; face), else at the camera focus (authored placement: no player)"} else {"off"},
            "depth":"reversed infinite far, near 10 (t::HOST_DEPTH)","setup_ms":ms(t0.elapsed()),
            "setup_split_ms":split.iter().map(|(n, v)| json!([n, v])).collect::<Vec<_>>()});
        if let Some(g) = &generated {
            receipt["generated_scene"] = g.receipt();
        }
        // Original vs_water_v/ps_water_p + fluid programs, river models/textures shared by every
        // placement (D2R_WATER=0: off, on by default). arrow (AUTHORED host policy):
        // the programs + load (~2.8 s measured by witness) run on a worker thread started after the first
        // presented frame (`water_poll`), not on the path to it.
        let water_deferred = std::env::var("D2R_WATER").map_or(true, |v| v != "0").then(|| sampler_table.clone());
        let mut lava = super::lava::LavaHost::with_workers(&sampler_table, args.root.clone(), render_workers.clone());
        let glass = super::glass::GlassHost::start(device, queue, &sampler_table, args.root.clone(), render_workers.clone());
        if super::generated::plan_area().is_some_and(|(act, level)| super::lava::eager_lava_area(act, level)) {
            lava.start(device, queue);
        }
        let mut world_extra = super::world_extra_materials::WorldExtraMaterialsHost::with_workers(args.root.clone(), render_workers.clone());
        world_extra.start(device, queue);
        // A cast delivery that is already there (a kept load) streams from here.
        let (mut p_streamer, mut p_gpu) = (p_streamer, p_gpu);
        if crate::map_lights::tiles() && super::submit::particle_tiles()
            && let Err(e) = p_gpu.use_light_buffers(pipeline.lights.clone())
        {
            eprintln!("viewer: lit particles kept private light buffers ({e})");
        }
        let castbg = mp::castbg::take().map(|mut bg| {
            bg.early(device, queue, &args.root, &mut p_streamer, &mut p_gpu, &fact_frames.0.projection);
            bg
        });
        let mut decals = super::decals::Decals::new(&args.root, pipeline.clone()).map(|mut d| {
            if let Some(m) = &model_decals { d.share_model(m); }
            d
        });
        if generated.is_some() {
            let decal_pipeline = decals.as_mut().and_then(|d| d.pipeline_ahead(device, &shadow_targets));
            let (device, standard) = (device.clone(), standard_pipeline.clone());
            workers.spawner().spawn("first-use pipelines".into(), move |_| {
                #[cfg(feature = "iridia-adapter")]
                if let Err(e) = crate::map_standard::warm_threshold_pipelines(&device, &standard) {
                    println!("906 threshold pipelines not made ahead ({e})");
                }
                if let Some(make) = decal_pipeline {
                    make();
                }
                Ok(())
            })?;
        }
        let device_limits = device.limits(); // diablo startup: player program prewarm (B12)
        // Clear any transient previous-act warp lights and indoor weather mask state on scene open.
        super::warp_light::clear_state();
        super::weather_mask::reset();
        let mut scene = Self {
            bench_trace: bench_scene_trace::Trace::open(),
            bench_pass: None,
            ahead_views: crate::views_ahead::AheadViews::new(device, queue),
            render_workers: render_workers.clone(),
            finisher: super::submit::SegmentQueue::try_start(6 + usize::from(super::submit::split_seg1a()) + usize::from(super::submit::split_standard()) + (super::submit::seg1a0_parts() - 1), &queue, render_workers.clone())?, // 908-int5: one per segment (was 3); submit HOOK; clientload: + part 1a0
            binder,
            instance_models,
            dropper,
            frames_done,
            bind_inflight: BTreeMap::new(),
            evict_gen: BTreeMap::new(),
            frame_now: 0,
            clock_base: Some(0),
            world_time: WorldTime::default(),
            world_dt: 1. / 60., // preserve the environment fade during offscreen preload
            atmosphere,
            smaa, // 925 HOOK
            assao, // 925 HOOK (AO)
            atmo_env,
            caster_pipe,
            preview_alpha: alpha_pipe,
            caster_warm,
            caster_warm_sent: BTreeSet::new(),
            caster_warm_checked: BTreeSet::new(),
            caster_warm_rx,
            shadow_targets,
            shadow_static_slice0: None,
            shadow_slice0_cache: sh::Slice0CacheState::default(),
            shadow_slice1_cache: sh::Slice1CacheState::default(),
            shadow_static_casters_gen: 0,
            decals,
            model_decals,
            model_decals_logged: false,
            model_decals_traced: Default::default(),
            model_decals_boxed: Default::default(),
            terrain_shadow,
            depth_policy,
            bestiary_key_off: false,
            bound_casters: BTreeMap::new(),
            bound_alpha: BTreeMap::new(),
            caster_bounds: BTreeMap::new(),
            bounds_rx,
            refl_programs,
            census_job,
            census: None,
            generated,
            refl_gpu: None,
            p_streamer: early_particles::ParticleSlot::new(p_streamer),
            p_gpu: early_particles::ParticleSlot::new(p_gpu),
            particle_worker: early_particles::LateParticleWorker::new(),
            pending_particle_error: None,
            last_particle_wait_us: 0,
            last_particle_draws: 0,
            p_slots: [0; 3],
            castbg,
            p_lit_images: false,
            support_lease: app.filter(|a| a.retirement_device() == dev.device).map(|a| a.entry_lease()),
            support_request: None,
            support_submitted: None,
            body_request: None,
            body_frame_owner: None,
            body_submitted: None,
            dev,
            health,
            env,
            light_sources: crate::map_lights::MapLightSources::streamed_blood_moor(),
            // Authored map lights of the generated pieces (D2R_CAMP=0 turns them off).
            camp: if std::env::var("D2R_CAMP").map_or(true, |v| v != "0") {
                let mut camp = super::camp::Camp::new(mp::assembly_anchor(&args.root)?);
                camp.seed_precomputed(camp_lights_pre);
                camp
            } else {
                Default::default()
            },
            sanctuary: crate::classfx::sanctuary::Area::new(super::scene_hooks::orb_seed().unwrap_or_default()),
            emitter_anchor: mp::assembly_anchor(&args.root).ok(),
            env_objects: super::campfire::EnvObjects::new(args.clock_start),
            light_bytes: None,
            light_tiles: None,
            light_tile_scratch: Default::default(),
            light_tiles_next: None,
            light_points: 0,
            light_tile_writes: [0; 3],
            unit_at: None,
            hide_avatar_dead: false,
            // diablo avatars (bounded block): installed Sorceress and Diablo (entities, skeletons, drawn meshes,
            // idle/run and cast clips, skill lists) loaded once; D2R_AVATAR=diablo starts as Diablo.
            player_actor: if args.player_actor {
                let mut a = loads.avatars(&args.root)?;
                mp::cast::apply(&mut a); // Castable / withheld with the missing item
                crate::world_host::scene_hooks::avatars_loaded(&args.root, &device_limits); // world step 5c HOOK (viewer: classes::start); classes HOOK: class list + D2R_SKILLTEST start class load (own thread)
                if let Some(id) = std::env::var("D2R_AVATAR").ok().and_then(|n| crate::map_avatar::AvatarId::from_name(&n)) {
                    a.switch(id);
                }
                // diablo startup (B12): the active avatar's hair/skin program preparation starts
                // now on its own thread and is joined before the first player draw.
                a.active_actor_mut().prewarm_programs(&device_limits);
                println!("906 player actor (diablo): {}", a.active_actor().receipt());
                println!("906 avatars (diablo): {}", a.receipt());
                Some(a)
            } else {
                None
            },
            connected_hero: Default::default(),
            avatar_footsteps: 0,
            frontend: None,
            frontend_detail: None,
            warlock_outline: None,
            warlock_outline_withheld: false,
            others: None,
            cast_clock: 0.,
            // Skull cores (installed models through the GameFiles-aware source); any missing input withholds only the core.
            // D2R_SKULL_CORE=off (read once here): comparison frames without the core.
            // Object models (D2R_CAMP=0 or D2R_CAMP_MODELS=0: off).
            hydra_heads: Default::default(),
            diab_prisons: Default::default(),
            cows: if args.player_actor { loads.cows(&args.root) } else { None }, // monster HOOK; load HOOK (joined here)
            objects: None, // The client host sets it
            ground_items: args.player_actor.then(|| crate::ground_item::scene::GroundItems::new(&args.root)),
            ground_item_actors: None, // The client host sets it
            weapons: if args.player_actor { crate::weaponcast::Held::load_env(&args.root) } else { None },
            camp_models_enabled,
            camp_models: if let Some(job) = camp_models_job.take() {
                job.join()
            } else if camp_models_enabled {
                super::camp::fx::load_models(&args.root, &super::generated::plan_preset_units())
            } else {
                None
            },
            water_materials: None,
            water_deferred,
            water_job: WaterJob::default(),
            lava,
            glass,
            world_extra,
            model_missiles: Default::default(),
            hammer_body112: None,
            standard_bodies: Vec::new(),
            vine_death_ahead: Default::default(),
            rock_ahead: Default::default(),
            models_ahead: Default::default(),
            stencil_mesh: Default::default(),
            skull_cores: if args.live_orbs && std::env::var("D2R_SKULL_CORE").map_or(true, |v| v != "off") {
                let load = || -> Result<_, Any> {
                    let mut src = d2r_assets::source::ExtractedFolder::new(args.root.join(".local/extracted"))?;
                    let models = mp::skull::core_models();
                    Ok((crate::map_actor::ModelInstances::load(&mut src, &models)?, mp::skull::CoreFrames::load(&args.root)?, Vec::new()))
                };
                match load() {
                    Ok(c) => Some(c),
                    Err(e) => {
                        println!("906 skull core WITHHELD ({e})");
                        None
                    }
                }
            } else {
                None
            },
            pipeline,
            ring,
            standard_pipeline,
            ring_m,
            grass_dom,
            uploads,
            limits,
            display,
            hdr,
            hdr_v,
            sr,
            render_scaler,
            resolution_scale: super::extent::resolution_scale_pct(),
            smaa_programs,
            kit_inputs: Some((dp, di, atmo_programs)),
            display_bloom,
            normal_v,
            depth_v,
            caster_depth: None,
            ts,
            bound: BTreeMap::new(),
            resident_keys: BTreeSet::new(),
            bound_models: BTreeMap::new(),
            roof: Default::default(),
            roof_ghost: Default::default(),
            weighted: Default::default(),
            world_spot,
            bound_grass: BTreeMap::new(),
            grass_released: BTreeSet::new(),
            #[cfg(feature = "map-scene")]
            bound_foliage: BTreeMap::new(),
            #[cfg(feature = "map-scene")]
            foliage_shared: None,
            #[cfg(feature = "map-scene")]
            pair_rx,
            #[cfg(feature = "map-scene")]
            pipes,
            foliage_kind_refused: [None, None],
            gpu_last_wanted: BTreeMap::new(),
            upload_started: BTreeMap::new(),
            missing_open: BTreeMap::new(),
            missing_stage_frames: BTreeMap::new(),
            missing_intervals: 0,
            upload_walls: std::collections::VecDeque::from([0.5f32]),
            upload_seeded: true,
            prime_waited: false,
            upload_first: None,
            facts_tx,
            facts_rx,
            extra_tx,
            extra_rx,
            extra_received: BTreeSet::new(),
            fact_frames,
            coverages: Default::default(),
            coverage_submissions: Default::default(),
            late_end_allowed: false,
            late_end: None,
            late_present_ms: 0.0,
            pending_gpu: BTreeMap::new(),
            gpu_times: BTreeMap::new(),
            events: start_events,
            gpu_evictions: 0,
            cached_reuploads: 0,
            refusals: Default::default(),
            submit_before_present: false,
            upload_keeps: 0,
            bind_refused: BTreeSet::new(),
            evicted_ever: BTreeSet::new(),
            prewarmed: false,
            vram: None,
            vram_bar: None,
            vram_key: None,
            vram_at: 0,
            vram_holds: 0,
            vram_evictions: 0,
            vram_cap,
            vram_base: vram_cap,
            view_cap: limits.windows,
            window_est,
            idle_wish,
            vram_cap_holds: 0,
            vram_peak: 0,
            anchor_bound_peak: 0,
            idle_keep,
            prime_no_draw: false,
            hole_last: false,
            visible_missing_last: false,
            upload_probe_print: std::env::var("D2R_UPLOAD_PROBE").is_ok_and(|v| v.trim() == "1"),
            upload_progress_at: None,
            shadow_unfitted_frames: 0,
            terrain_ring_overflow_logged: false,
            ring_m_full_since: None,
            shadow_unfitted_since: None,
            near_set_done: false,
            copy_probe_tex: None,
            args,
            receipt,
            workers: std::mem::take(workers),
        };
        if let Some(cm) = &scene.camp_models {
            if !cm.object_lights.is_empty() {
                scene.camp.set_object_lights(cm.object_lights.clone());
            }
        }
        Ok(scene)
    }
    /// light1124 (B10): frames drawn without the shadow term (key-light slice not fitted).
    pub fn shadow_unfitted_report(&self) -> Value {
        json!({"unfitted_frames": self.shadow_unfitted_frames, "unfitted_since": self.shadow_unfitted_since,
            "rule": "HYPOTHESIS host handling (light1124 B10): a frame whose key-light slice cannot be fitted (empty light volume, e.g. free fly looking above the horizon, or a per-frame fit error) is drawn without shadow passes and without the terrain shadow term; the original fit is unguarded, its behaviour for this camera UNRESOLVED"})
    }
    pub fn upload_p95(&self) -> f32 {
        super::source::p95(&self.upload_walls)
    }
    pub fn on_prepared_sender(&self) -> impl FnMut(&str, &Window, &RendererPrepared) + use<> {
        let (a, b) = (self.facts_tx.clone(), self.extra_tx.clone());
        move |k, w, src| {
            let _ = a.send((k.to_string(), w.clone(), src.clone()));
            let _ = b.send((k.to_string(), w.clone(), src.clone()));
        }
    }
    /// Start the water load on a worker thread once the
    /// first frame was presented; take the pass when it is done. Any missing input withholds the water
    /// with its reason on the console.
    pub fn water_poll(&mut self, first_frame_pending: bool) {
        Self::poll_water_job(&mut self.water_deferred, &mut self.water_job, &mut self.water_materials, &self.dev, &self.args.root, first_frame_pending);
    }
    /// `water_poll` over the fields it uses (unchanged body), so the frame can
    /// call it while the particle fields are lent to the particle worker.
    pub fn poll_water_job(water_deferred: &mut Option<Vec<envm::OriginalSampler>>, water_job: &mut WaterJob, water_materials: &mut Option<crate::map_water::WaterPass>, dev: &Device, root: &Path, first_frame_pending: bool) {
        // The load starts at the world's first frame instead of
        // after the first resident one, so the pass and its first binds come while the ground is still priming (behind
        // the client's loading screen) and not in the first shown frames. The load runs on its worker thread as before.
        let ahead = first_frame_pending && water_ahead();
        let ready = water_job.poll(water_deferred, first_frame_pending && !ahead, |samplers| {
            if ahead {
                println!("906 water load starts ahead of the first resident frame (loadperf; {WATER_AHEAD_ENV}=0: after it)");
            }
            let (device, queue, root) = (dev.device.clone(), dev.queue.clone(), root.to_path_buf());
            std::thread::Builder::new().name("906 water load".into()).spawn(move || -> Result<_, String> {
                let places = super::generated::forward_places(d2r_map::generation::window_packets::water_materials::WATER).map_err(|e| e.to_string())?;
                if places.is_empty() {
                    return Err("no WaterMaterial placement in the plan".into());
                }
                let shader_root = root.join(refl::SHADER_SOURCE_ROOT);
                let mut read_shader = |p: &str| -> crate::Result<Vec<u8>> { Ok(d2r_assets::gamefiles::read_under(&shader_root, p)?) };
                let programs = crate::map_water::WaterPrograms::prepare(&mut read_shader, &device.limits()).map_err(|e| e.to_string())?;
                let models = d2r_map::generation::model_import::ModelRoots::endless(&root);
                let mut read = |p: &str| -> crate::Result<Vec<u8>> { models.read(p).map_err(|e| crate::Error::Invalid(e.0)) };
                crate::map_water::WaterPass::load(&device, &queue, &programs, &mut read, &samplers, &places, crate::formats::hdr_format(), crate::formats::scene_normal_format()).map_err(|e| e.to_string())
            })
        });
        if let Some((started, pass)) = ready {
            println!("906 water loaded behind the first frame: {:.0} ms on its worker thread (programs + models)", started.elapsed().as_secs_f64() * 1e3);
            *water_materials = Some(pass);
        }
    }
    /// Headless/script proofs wait for the water load before the first
    /// script frame (deterministic dumps); window play takes it asynchronously.
    pub fn water_wait(&mut self) {
        self.water_poll(false);
        while self.water_job.is_some() {
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.water_poll(false);
        }
        self.lava.wait(&self.dev.device, &self.dev.queue); // And the lava load
        self.glass.wait(&self.dev.device, &self.dev.queue); // And the glass programs (glass2: and the map glass)
        self.world_extra.wait(&self.dev.device, &self.dev.queue); // DetailNormal + StandardBlend
    }
    pub fn evict(&mut self, k: &str, src: &Source) {
        self.evicted_ever.insert(k.to_string());
        *self.evict_gen.entry(k.to_string()).or_insert(0) += 1;
        self.bind_refused.retain(|(_, key)| key != k); // B10b: a re-upload may bind again
        // Released on the dropper thread once the frames that used them completed.
        let f = self.frame_now;
        if let Some(detail) = self.frontend_detail.as_mut().filter(|d| d.key == k)
            && let Some(bound) = detail.bound.take()
        {
            self.dropper.drop_after_frame(f, bound);
            // Re-warm Act I DetailNormal off the frame thread on eviction
            // (e.g. Act I -> Act II) so returning to Act I rebinds all 32 cliff sections without a frame-thread hitch.
            if super::frontend::detail_reuse_on() && detail.prepared.is_none() {
                detail.prepared = super::frontend::detail_ahead(
                    self.args.root.clone(),
                    self.dev.device.clone(),
                    self.dev.queue.clone(),
                    detail.places.clone(),
                );
            }
        }
        if let Ok(wk) = d2r_map::map_vfx::parse_window(k) {
            self.resident_keys.remove(&wk);
        }
        let removed_caster = self.bound_casters.remove(k);
        let removed_alpha = self.bound_alpha.remove(k);
        if removed_caster.is_some() || removed_alpha.is_some() {
            self.shadow_static_casters_gen = self.shadow_static_casters_gen.wrapping_add(1);
        }
        self.dropper.drop_after_frame(f, (self.bound.remove(k), self.bound_models.remove(k), removed_caster, removed_alpha));
        self.dropper.drop_after_frame(f, self.grass_dom.as_ref().and_then(|d| d.height.as_ref()).and_then(|h| h.remove_terrain(k))); // grass B1
        if let Some(mut g) = self.bound_grass.remove(k) {
            // Remove the source with its terrain. A deferred destructor must
            // never unregister a later occupant of this key.
            let retired = g.detach_frame();
            self.dropper.drop_after_frame(f, (g, retired));
            if self.grass_released.remove(k) {
                // bank_template P3: a payload-less window is re-produced before it binds again.
                if let Some((c, p)) = src.prepared.get(k).and_then(|c| Some((c, c.prepared.as_ref()?))) {
                    let _ = self.extra_tx.send((k.to_string(), c.window.clone(), p.clone()));
                }
            }
        }
        #[cfg(feature = "map-scene")]
        self.dropper.drop_after_frame(f, self.bound_foliage.remove(k));
        self.gpu_evictions += 1;
    }
    // A room eviction may displace a window still in lower-priority demand.
    // Retire its upload now so bind_resident cannot immediately bind it again.
    pub fn evict_for_upload(&mut self, key: &str, src: &Source) -> rt::Result<()> {
        self.evict(key, src);
        self.uploads.retire(key)
    }
    /// The last video memory figures with the headroom of the ground windows' budget check (None: no budget known).
    pub fn kind_memory(&self) -> Option<crate::map_cows::release::Memory> {
        let headroom = self.args.vram_headroom_mib << 20;
        self.vram.filter(|_| headroom > 0).map(|(usage, budget)| crate::map_cows::release::Memory { usage, budget, headroom })
    }
    pub(crate) fn memory_pressed(&self, prev: bool) -> bool {
        self.cows.as_ref().is_some_and(|c| c.memory_pressed())
            || crate::map_cows::release::pressed(prev, self.kind_memory())
    }
    /// Residency counters for the run log (memory diagnosis).
    pub fn update_env_objects(&mut self) {
        self.join_particles_latch();
        let Some(ps) = self.p_streamer.as_mut() else { return };
        // EnvEffect objects (RogueBonfire) follow the period of day, written live into ObjectState.
        for s in self.env_objects.step(&self.env.clock, self.world_dt) {
            let sims = ps.set_object_state(s.program, s.mode);
            if let Some(g) = self.generated.as_mut() {
                g.camp_fx.set_object_state(s.program, s.mode);
            }
            self.env_objects.applied(&s, sims);
            self.receipt["campfire"] = self.env_objects.receipt();
        }
    }

    pub fn step_world_time(&mut self, dt: f64) {
        self.world_dt = self.world_time.advance(dt);
    }

    pub fn step_background(&mut self, dt: f64) {
        self.join_particles_latch();
        self.step_world_time(dt);
        if self.world_dt == 0. { return; }
        self.env.clock.advance(self.world_dt);
        self.update_env_objects();
        let Some(ps) = self.p_streamer.as_mut() else { return };
        ps.advance_placements(self.world_time.seconds);
        if self.camp.fire_lights_enabled() && let Some(n) = &ps.native {
            self.camp.light_only_lights(self.world_time.seconds, n, &mut self.light_sources);
        }
    }

    /// prep deterministic headless: hold the scene clock at 0 (initial load: particles spawn at
    /// time 0 and do not age, the T2x phase and atmosphere counter stay at 0).
    pub fn hold_clock(&mut self) {
        self.clock_base = None;
    }
    /// Pause menu open: the scene clock stays where it is for this frame (particles,
    /// T2x phase and atmosphere counter do not advance); a held clock (initial load) stays held.
    pub fn pause_clock(&mut self) {
        if let Some(b) = self.clock_base.as_mut() {
            *b += 1;
        }
    }
    /// prep deterministic headless: start the scene clock so that `frame == first` is clock 0.
    pub fn start_clock(&mut self, first: u64) {
        self.clock_base = Some(first);
        self.reset_env_clock();
    }
    /// Environment day clock back at its declared start (held frames and the first clocked frame then
    /// render the same time of day). The visual-box fades keep stepping during the hold and are settled
    /// when the clock starts (0.5 s fade; the load takes longer).
    pub fn reset_env_clock(&mut self) {
        self.env.clock = match self.env.start {
            envm::ClockStart::Allocated => d2r_map::environment::GameClock::allocated(),
            envm::ClockStart::At(t, f) => d2r_map::environment::GameClock::at(t, f),
        };
    }
    /// The environment day clock, read by the HUD time-of-day field.
    /// Whether a window's terrain is bound.
    pub fn is_bound(&self, key: &str) -> bool {
        self.bound.contains_key(key)
    }

    pub fn hybrid_gpu_cap(&self) -> usize {
        self.args.gpu_windows.min(self.vram_cap)
    }

    pub fn has_pending_uploads(&self) -> bool {
        self.uploads.pending_count() > 0
    }

    /// Releases the file caches of the window production once `settled` and unused for the idle time.
    fn release_idle_sources(&mut self, frame: u64, settled: bool) {
        if let Some(line) = d2r_map::generation::window_packets::source_cache_idle_tick(settled) {
            println!("906 SRCCACHE frame {frame}: {line}");
            self.events.push(json!({"frame":frame,"event":"srccache_release","line":line}));
            let epoch = d2r_map::generation::window_packets::source_cache_use_epoch();
            let monitor = crate::host_jobs::WorkerOwner::capture().monitor();
            let _ = crate::host_jobs::Builder::new().name("srccache-trim".into()).spawn(move || {
                let stopped = match monitor.as_ref() {
                    Some(m) => m.wait(std::time::Duration::from_millis(200)),
                    None => {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        false
                    }
                };
                if stopped
                    || crate::host_jobs::closing()
                    || d2r_map::generation::window_packets::source_cache_use_epoch() != epoch
                {
                    return;
                }
                let grass = d2r_map::generation::window_packets::grass::release_idle_caches();
                let producer = d2r_map::generation::window_producer::release_idle_caches();
                let pairs = crate::map_particles::pair_cache::release_memory();
                let actor = crate::actor_prepare_cache::release_memory();
                let direct = crate::prepared::packaging::direct::DirectSession::release_shared_idle();
                let gamefiles = d2r_assets::gamefiles::trim_mem_cache(16 << 20);
                let total = grass + producer + pairs + actor + direct + gamefiles;
                if total >= (1 << 20) {
                    println!(
                        "906 SRCCACHE idle release: {:.1} MiB (producer {:.1}, grass {:.1}, pairs {:.1}, actor {:.1}, direct {:.1}, gamefiles {:.1})",
                        total as f64 / (1u64 << 20) as f64,
                        producer as f64 / (1u64 << 20) as f64,
                        grass as f64 / (1u64 << 20) as f64,
                        pairs as f64 / (1u64 << 20) as f64,
                        actor as f64 / (1u64 << 20) as f64,
                        direct as f64 / (1u64 << 20) as f64,
                        gamefiles as f64 / (1u64 << 20) as f64,
                    );
                }
                d2r_assets::mem_hooks::request_worker_collect();
                let stopped_after = match monitor.as_ref() {
                    Some(m) => m.wait(std::time::Duration::from_millis(60)),
                    None => {
                        std::thread::sleep(std::time::Duration::from_millis(60));
                        false
                    }
                };
                if !stopped_after && !crate::host_jobs::closing() {
                    crate::workers::trim_abandoned_and_purge();
                }
            });
        }
    }

    /// The memory upkeep of [`Self::frame`] while the 2D view draws in its place: nothing waits for the HD windows
    /// then, so the idle rules count from the last use alone.
    pub fn idle_upkeep_for_legacy_2d(&mut self) {
        if self.uploads.pending_count() == 0 {
            self.uploads.queue().idle_tick(true);
        }
        self.release_idle_sources(0, true);
    }

    pub fn pause_for_legacy_2d(&mut self) -> usize {
        self.join_particles_latch();
        if let Some(ps) = self.p_streamer.as_mut() {
            mp::cast::pause_first_use(&mut ps.casts);
        }
        pause_uploads_for_legacy_2d(&mut self.uploads, &mut self.upload_started, &mut self.upload_progress_at)
    }

    pub fn hybrid_gpu_load(&self) -> usize {
        self.bound.len() + self.uploads.pending_count()
    }

    pub fn evict_hybrid_alias(&mut self, key: &str, src: &Source) -> rt::Result<bool> {
        if self.bound.contains_key(key) || self.uploads.is_resident(key) {
            self.evict_for_upload(key, src)?;
        }
        // An unused pending upload is withdrawn by the next Scene::frame;
        // a bind worker still owns its original Window and invalidation count.
        if self.uploads.is_owned(key) || self.bind_inflight.keys().any(|(_, name)| name == key) {
            return Ok(false);
        }
        self.gpu_last_wanted.remove(key);
        self.evict_gen.remove(key);
        self.evicted_ever.remove(key);
        self.extra_received.remove(key);
        self.bind_refused.retain(|(_, name)| name != key);
        self.upload_started.remove(key);
        self.grass_released.remove(key);
        let foliage = crate::map_foliage_shadow::gate_key(key);
        self.caster_pipe.gate.remove_generated(key);
        self.caster_pipe.gate.remove_generated(&foliage);
        self.caster_warm_sent.remove(key);
        self.caster_warm_sent.remove(&foliage);
        self.caster_warm_checked.remove(key);
        Ok(true)
    }

    pub fn hybrid_alias_piece_busy(&self, cell: d2r_map::generation::hybrid::Cell) -> bool {
        self.generated.as_ref().is_some_and(|g| g.scene.hybrid_piece_busy(cell))
    }

    pub fn hybrid_live_pieces(&self) -> impl Iterator<Item = d2r_map::generation::hybrid::Cell> + '_ {
        self.generated.as_ref().into_iter().flat_map(|g| g.scene.hybrid_live_pieces())
    }

    pub fn hybrid_effects_ready(&self, key: &str) -> bool {
        self.generated.as_ref().is_none_or(|g|
            pv::parse_window_key(key).is_ok_and(|w| g.scene.applied().contains(&w)))
    }

    pub fn shift_hybrid_origin(&mut self, delta: [f32; 2]) {
        self.join_particles_latch();
        if let Some(avatars) = &mut self.player_actor {
            avatars.active_actor_mut().translate_root_xz(delta);
        }
        let [dx, dz] = delta;
        if let Some(at) = &mut self.unit_at {
            at[0] += dx;
            at[2] += dz;
        }
        if let Some(ps) = self.p_streamer.as_mut() {
            if let Some(orbs) = &mut ps.orbs {
                for orb in &mut orbs.orbs {
                    orb.anchor[0] += dx;
                    orb.anchor[2] += dz;
                    orb.position[0] += dx;
                    orb.position[2] += dz;
                }
            }
            for skull in &mut ps.skulls {
                skull.position[0] += dx;
                skull.position[2] += dz;
            }
        }
        self.smaa.translate_history_xz(delta);
        if let Some(sr) = &mut self.sr { sr.request_reset(); }
    }
    pub fn game_clock(&self) -> d2r_map::environment::GameClock {
        self.env.clock
    }
    /// The visual event layer of the environment (key T, HUD).
    pub fn vis_event(&mut self) -> &mut crate::map_vis_event::VisEventLayer {
        &mut self.env.vis_event
    }
    pub fn world_tick_fractions(&self) -> impl Iterator<Item = f32> + use<> {
        self.world_time.tick_fractions()
    }

    pub fn tick_live_orbs(&mut self, view: &[f32; 16], frame: &mp::experience_orbs::TimelineFrame) {
        self.join_particles_latch();
        if let Some(orbs) = self.p_streamer.as_mut().and_then(|ps| ps.orbs.as_mut()) {
            if let Err(e) = orbs.step_frame(view, frame) {
                if orbs.report.errors.len() < 16 {
                    orbs.report.errors.push(e.to_string());
                }
            }
        }
    }
    /// The skull program `key` is loaded (else its orbs keep the walk-in pickup).
    pub fn skull_ready(&self, key: &str) -> bool {
        self.p_streamer.as_ref().is_some_and(|ps| ps.catalogue.effects.contains_key(key))
    }
    /// This tick's flying skulls (consumed by the next `frame`; buffer reused).
    pub fn set_skulls(&mut self, d: &[mp::skull::SkullDraw]) {
        self.join_particles_latch();
        if let Some(ps) = self.p_streamer.as_mut() {
            ps.skulls.clear();
            ps.skulls.extend_from_slice(d);
        }
    }
    // diablo player actor (bounded block): this tick's player (y = sampled terrain floor) for the next `frame`.
    pub fn set_player(&mut self, at: [f32; 3], running: bool, dt: f32) {
        self.join_particles_latch();
        if !self.p_streamer.is_present() {
            return;
        }
        self.unit_at = Some(at);
        #[cfg(feature = "map-audio")]
        { let _h = d2r_assets::hitch::span("sound tick"); super::scene_hooks::sound_tick(at, dt); } // Sound clock + level ambience; hitch HOOK: span
        mp::cast::advance_clock(dt); // Cast effects run on viewer time (any fps)
        // Without an avatar (a connected hero of a class with no
        // Avatars rig, or the Sorceress while hers loads) the world's own effects still run every tick.
        let Some(a) = self.player_actor.as_mut() else {
            self.cast_clock += dt.max(0.) as f64; // the enchant missiles' clock (the avatar path advances it below)
            return self.world_fx(dt);
        };
        a.active_actor_mut().set_heading64(crate::heading64::on()); // The 64-step facing
        if let Some(w) = self.weapons.as_mut() {
            w.tick(a, dt); // Key G / scripted set switches (after a playing cast)
        }
        let ground = self.connected_hero.ground.take();
        let gait = self.connected_hero.motion.map(|m| m.mode);
        let ground = gait.zip(ground);
        let had_leg = ground.is_some();
        a.set_player_with_ground(at, running, dt, ground);
        // The avatar hero's run phase witness (player id 0 = the Avatars hero), opt-in.
        if super::others::run_phase_trace_on() {
            let act = a.active_actor();
            super::others::run_phase_trace(0, running, had_leg, dt, act.pose_key_now().ok().map(|k| k.t), act.action().is_some());
        }
        // The active hero's run flag, drawn clip and run stop.
        static STOP_TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *STOP_TRACE.get_or_init(|| std::env::var("D2R_STOP_TRACE").is_ok_and(|v| v == "1")) {
            let act = a.active_actor();
            let drawn = act.pose_key_now().map(|k| format!("{} t {:.3} fade {:?}", k.clip, k.t, k.from.map(|f| (f.0, f.2)))).unwrap_or_else(|e| format!("ERR {e}"));
            println!("906 stop-trace running {running} dt {dt:.4} drawn {drawn} stop {:?}", act.stop());
        }
        if let Some(w) = self.weapons.as_mut() {
            w.holy_shield_frame(a, &mut self.p_streamer);
        }
        // State overlays (Energy Shield, armors) follow the active avatar root.
        let act = a.active_actor();
        mp::buff::set_avatar_root(a.active(), act.at(), act.yaw());
        #[cfg(feature = "map-audio")]
        super::scene_hooks::steps_layer(a, a.active_actor().run_layer()); // Footsteps of the run under a cast
        super::scene_hooks::hostless_steps(a.active_actor(), a.active_actor().run_layer()); // Connected-client hero footsteps
        // Headless proofs only: D2R_CAST=<play seconds>:<skill id>[,...] casts at a point 30 HD ahead (+Z).
        let t1 = self.cast_clock + dt.max(0.) as f64;
        if let Ok(list) = std::env::var("D2R_CAST") {
            for item in list.split(',') {
                let Some((t, id)) = item.split_once(':') else { continue };
                // diabskills: `<t>:<id>@<deg>` aims 30 HD at <deg> (0 = +Z, 90 = +X; AUTHORED headless proof field).
                // diabskills: `@<deg>/<dist>` aims <dist> HD instead of 30 (DiabRun charge length).
                let (id, deg, dist) = id.split_once('@').map_or((id, 0f32, 30f32), |(i, d)| {
                    let (d, l) = d.split_once('/').map_or((d, 30f32), |(d, l)| (d, l.trim().parse::<f32>().unwrap_or(30.)));
                    (i, d.trim().parse::<f32>().unwrap_or(0.), l)
                });
                let (Ok(t), Ok(id)) = (t.trim().parse::<f64>(), id.trim().parse::<u32>()) else { continue };
                if t > self.cast_clock && t <= t1 {
                    // D2R_CAST_AT_UNIT=1 (headless proofs) aims at the nearest live monster
                    // unit instead of 30 HD ahead (falls back to ahead when none is alive).
                    let d2 = |p: [f32; 3]| (p[0] - at[0]).powi(2) + (p[2] - at[2]).powi(2);
                    let aim = std::env::var("D2R_CAST_AT_UNIT").is_ok_and(|v| v == "1").then(mp::castapi::units::live_targets).and_then(|u| u.into_iter().map(|u| u.pos).min_by(|x, y| d2(*x).total_cmp(&d2(*y))));
                    let r = deg.to_radians();
                    a.cast(id, at, aim.unwrap_or([at[0] + dist * r.sin(), at[1], at[2] + dist * r.cos()]));
                }
            }
        }
        self.cast_clock = t1;
        for (c, action_stamp) in a.take_casts_with_actions() {
            #[cfg(feature = "map-audio")]
            { let _h = d2r_assets::hitch::span("sound cast"); super::scene_hooks::sound_cast(a, &c); } // Skill sounds of this cast; hitch HOOK: span
            if c.avatar == crate::map_avatar::AvatarId::Diablo && c.skill == crate::map_avatar::DIAB_RUN {
                continue; // DiabRun 198 has no effect program (the charge is the host walk, main.rs)
            }
            if c.skill != 195 {
                let _h = d2r_assets::hitch::span(format!("cast attach skill {}", c.skill));
                mp::cast::attach_actor_cast(&mut self.p_streamer, &self.args.root, a, &c, action_stamp);
                continue;
            }
            if !self.p_streamer.catalogue.effects.contains_key(mp::diablo::FLAME_KEY) {
                println!("906 skill DiabFire effect WITHHELD (Flame Circle bundle not in the catalogue)");
                continue;
            }
            match mp::diablo::DiabloFx::flame_circle_live(&self.args.root, &self.p_streamer.catalogue, c.origin, c.release_delay_s) {
                Ok(fx) => self.p_streamer.attach_diablo(fx),
                Err(e) => println!("906 skill DiabFire effect WITHHELD ({e})"),
            }
        }
        mp::cast::release_due(&mut self.p_streamer, &self.args.root, a); // Run + cast missile plans at their release tick
        self.world_fx(dt);
    }
    /// The tick's effects of the world after the avatar's casts,
    /// in their original order; they need no avatar (torch flames, monster clip effects, companions, enchant missiles,
    /// monster cast overlays, stun overlays, missile sounds). Only the hero footprints read the avatar (others
    /// actors get theirs from `footprint::units`).
    fn world_fx(&mut self, dt: f32) {
        self.join_particles_latch();
        if !self.p_streamer.is_present() {
            return;
        }
        { let _h = d2r_assets::hitch::span("monster torch flames"); super::scene_hooks::item_fx_frame(&mut self.p_streamer, &self.args.root); } // monster HOOK (torch: Fallen torch flames start / hard kill); hitch HOOK: span
        { let _h = d2r_assets::hitch::span("monfx clip effects"); crate::map_particles::castapi::monfx::clip_fx_frame(&mut self.p_streamer, &self.args.root); } // Monster clip effects (shaman cast flash, Fallen rise, death sprays)
        let footsteps = std::mem::take(&mut self.avatar_footsteps);
        if let Some(a) = self.player_actor.as_ref() {
            let _h = d2r_assets::hitch::span("footprint");
            let mask = if a.active() == crate::map_avatar::AvatarId::Sorceress { footsteps } else { 0 };
            crate::footprint::frame_with_chronicle(&mut self.p_streamer, &self.args.root, a, dt, mask);
        }
        crate::map_cows::companions::bind::bind_chain_frame(&mut self.p_streamer, &self.args.root, self.player_actor.as_ref());
        crate::map_cows::companions::death_effects_frame(&mut self.p_streamer, &self.args.root);
        { let _h = d2r_assets::hitch::span("monfx enchant effects"); crate::map_particles::castapi::enchant::enchant_frame(&mut self.p_streamer, &self.args.root, self.cast_clock); } // Unique-monster enchant missiles
        crate::map_particles::castapi::trap::trap_frame(&mut self.p_streamer, &self.args.root); // Server trap missiles
        { let _h = d2r_assets::hitch::span("monfx cast overlays"); crate::map_particles::castapi::castoverlay::castoverlay_frame(&mut self.p_streamer, &self.args.root); }
        { let cows = self.cows.as_ref(); crate::map_particles::castapi::castoverlay::castoverlay_server_frame(&mut self.p_streamer, &self.args.root, dt, &|m, c| cows.and_then(|k| k.clip_seconds(m, c))); } // The server monsters' cast overlays
        crate::classfx::paladin_might::stun_overlay::frame(&mut self.p_streamer, &self.args.root);
        #[cfg(feature = "map-audio")]
        { let _h = d2r_assets::hitch::span("sound cast units"); super::scene_hooks::sound_cast_units(); } // Missile travel / wall hit sounds of this tick's casts; hitch HOOK: span
    }
    pub fn corpse_at(&self, skill: u32, vp: &[f32; 16], pixel: [i32; 2], size: [f32; 2]) -> Option<crate::corpse::CorpseHandle> {
        self.cows.as_ref()?.corpse_at(skill, vp, pixel, size)
    }
    pub fn living_hostile_at(&self, vp: &[f32; 16], pixel: [i32; 2], size: [f32; 2]) -> Option<crate::corpse::LivingHandle> {
        self.cows.as_ref()?.living_hostile_at(vp, pixel, size)
    }
    /// paladin verification aid: see `Cows::hover_probe` (merged from fix/paladin into the engine scene).
    pub fn hover_probe(&self, vp: &[f32; 16], size: [f32; 2], near: [f32; 2], kind: &str, classic: [f32; 2]) -> Option<crate::map_cows::hover_box::HoverProbe> {
        self.cows.as_ref()?.hover_probe(vp, size, near, kind, classic)
    }
    pub fn monster_title_at(&self, vp: &[f32; 16], pixel: [i32; 2], size: [f32; 2]) -> Option<(u64, u64)> {
        self.cows.as_ref()?.monster_title_at(vp, pixel, size)
    }
    pub fn friendly_at(&self, vp: &[f32; 16], pixel: [i32; 2], size: [f32; 2]) -> Option<[f32; 3]> {
        self.cows.as_ref()?.friendly_at(vp, pixel, size)
    }
    pub fn ground_item_at(&self, vp: &[f32; 16], pixel: [i32; 2], size: [f32; 2]) -> Option<crate::ground_item::ItemHandle> {
        self.ground_items.as_ref()?.at(vp,pixel,size)
    }
    /// One frame only. Arm before sample_connected_hero and request the existing support comparison
    /// before frame entry. No runtime host enables this observation by default.
    pub(super) fn observe_next_local_body(&mut self, ordinal: u64, owner: (u32, u64)) {
        self.body_frame_owner = Some(owner);
        self.body_submitted = None;
        self.body_request = self.body_scope(ordinal).map(|scope| body_submission::Request { scope, sampled: None });
    }

    pub(super) fn body_scope(&self, ordinal: u64) -> Option<body_submission::Scope> {
        Self::body_output_scope(ordinal, self.support_lease, &self.display.output)
    }

    fn body_output_scope(ordinal: u64, lease: Option<(u64, u64)>, texture: &wgpu::Texture) -> Option<body_submission::Scope> {
        let output = super::extent::ext();
        (output == [texture.width(), texture.height()]).then_some(body_submission::Scope {
            ordinal, lease: lease?, era: mp::castspawn::gate_generation(), output,
        })
    }

    /// Take the command observation only alongside the matching independently recorded support.
    /// The caller still owns any check of actual surface presentation and local assignment.
    pub(super) fn take_local_body_submission(
        &mut self,
        ordinal: u64,
        forecast: support_forecast::Forecast,
        platform: (Arc<crate::map_viewer::HeightField>, Arc<crate::map_viewer::HeightField>),
    ) -> Option<(body_submission::Submission, body_submission::Submitted, support_forecast::CheckedDraws)> {
        let result = self.body_submitted.take()?;
        if !result.1.current(self.body_scope(ordinal)?, &platform.1) { return None; }
        let draws = forecast.matches_submission(self, ordinal, platform)?;
        Some((result.0, result.1, draws))
    }

    // diablo avatars (bounded block): skills drives switch / select / cast through this.
    pub(super) fn sample_connected_hero(
        &mut self,
        hero: Option<crate::world_frame::LocalHero>,
        owner: Option<(u32, u64)>,
        floor: impl FnOnce(f32, f32) -> Option<f32>,
        dt: f32,
    ) {
        self.connected_hero.sample(&self.args.root, hero, owner, floor, dt);
        if let Some(trace) = &mut self.bench_trace {
            trace.fallback_player = hero.map(|h| h.player);
        }
        if let Some(request) = &mut self.body_request {
            request.sampled = hero.filter(|h| owner == self.body_frame_owner && self.connected_hero.unit_overlay_actor(h.player).is_some());
        }
    }

    pub(super) fn connected_hero_ready(&self, player: u32) -> bool {
        self.connected_hero.unit_overlay_actor(player).is_some()
    }

    pub(super) fn unit_overlay_local_pose(&self, id: u32) -> Option<crate::world_frame::unit_overlay::OverlayPose> {
        let actor = self.player_actor.as_ref().map(|a| a.active_actor())
            .or_else(|| self.connected_hero.unit_overlay_actor(id))?;
        crate::world_frame::unit_overlay::OverlayPose::new(actor.at(), actor.yaw(), false)
    }

    /// The local hero's locomotion for the connected hero sample of this frame.
    pub(super) fn set_hero_motion(&mut self, motion: Option<crate::locomotion::HeroMotion>) {
        self.connected_hero.motion = motion;
    }
    /// The accepted ground leg of this frame for the
    /// Avatars hero (the Sorceress path), so a held route keeps its run phase across a one-frame standing gap
    /// between legs exactly like the other player path. Taken by the next
    /// `set_player`. `D2R_AVATAR_GROUND_LEG=0` restores the previous leg-less avatar step.
    pub(super) fn set_hero_ground(&mut self, leg: Option<crate::map_actor::AcceptedGroundLeg>) {
        self.connected_hero.ground = leg;
    }
    /// This frame's other player units (plan HD); the first non-empty frame starts the loader.
    pub(super) fn sample_others(&mut self, players: &[crate::world_frame::OtherPlayer], floor: &dyn Fn(f32, f32) -> Option<f32>, dt: f32, selection: Option<fitted_body::Selection<'_>>) {
        if self.others.is_none() && (players.is_empty() || !super::others::on()) {
            return;
        }
        let root = self.args.root.clone();
        let o = self.others.get_or_insert_with(|| super::others::Others::new(root));
        o.sample_with_fitted_body(if super::others::on() { players } else { &[] }, floor, dt, None, selection);
    }
    pub fn avatars(&mut self) -> Option<&mut crate::map_avatar::Avatars> {
        self.player_actor.as_mut()
    }
    /// The unit lighting inputs the Bestiary render view reads (environment rows, Standard
    /// pipeline, bound Standard and terrain windows for the donor rule); read only.
    pub fn bestiary_inputs(&self) -> (&envm::MapEnvironment, &sm::StandardPipeline, &BTreeMap<String, sm::StandardWindow>, &BTreeMap<String, t::TerrainWindow>, &crate::map_lights::MapLightSources, &md::MapDisplay) {
        (&self.env, &self.standard_pipeline, &self.bound_models, &self.bound, &self.light_sources, &self.display)
    }
    /// Bestiary-only paired capture of the Standard receiver with its direct key removed.
    pub fn set_bestiary_key_off(&mut self, off: bool) {
        self.bestiary_key_off = off;
    }
    pub fn bestiary_key(&self) -> crate::Result<[f32; 3]> {
        self.env.key_world()
    }
    pub fn bestiary_caster(&self) -> (&crate::precise_stage::PreciseOwner, &sh::CasterPipeline, sh::DepthPolicy) {
        (&self.dev.owner, &self.caster_pipe, self.depth_policy)
    }
    /// The held equipment (key G, HUD row).
    pub fn weapons(&mut self) -> Option<&mut crate::weaponcast::Held> {
        self.weapons.as_mut()
    }
    // diablo avatars (bounded block): run speed of the driven avatar and whether a cast clip holds movement.
    pub fn player_motion(&self) -> Option<(f32, bool)> {
        self.player_actor.as_ref().map(|a| (a.speed_hd_per_s(true), a.busy()))
    }
    // diablo avatars (bounded block): chest height of the active avatar (skeleton bone `chest`); None = unresolved.
    pub fn player_chest(&self) -> Option<f32> {
        self.player_actor.as_ref().and_then(|a| a.chest_height())
    }
    // diablo player actor (bounded block)
    pub fn player_receipt(&self) -> Option<Value> {
        self.player_actor.as_ref().map(|a| json!({
            "active": a.active_actor().receipt(),
            "avatars": a.receipt(),
            "flame_circle": self.p_streamer.as_ref().and_then(|ps| ps.diablo_report()).and_then(|r| serde_json::to_value(&r).ok()),
        }))
    }
    /// Skull core receipt (None = not loaded / withheld).
    pub fn camp_models_receipt(&self) -> Option<Value> {
        self.camp_models.as_ref().map(|c| c.models.receipt())
    }
    pub fn skull_cores_receipt(&self) -> Option<Value> {
        self.skull_cores.as_ref().map(|(c, _, _)| c.receipt())
    }
    pub fn orbs_report(&self) -> mp::experience_orbs::OrbReport {
        self.p_streamer.as_ref().map_or_else(Default::default, |ps| ps.orbs_report())
    }
    /// The GPU state of one window for the 906 WHERE line.
    pub fn window_state(&self, k: &str) -> &'static str {
        if self.bound.contains_key(k) {
            "bound"
        } else if self.uploads.is_owned(k) {
            "uploading/resident unbound"
        } else {
            "NOT on the GPU"
        }
    }
    /// bank_template labelsall (root 14:51 proof 3b): every device allocation label with bytes and count,
    /// largest first, for the per-label render-target census (`D2R_LABELS_ALL=1`, off by default;
    /// the SCENE line keeps only the 16 largest).
    pub fn labels_all(&self) -> String {
        let report = self.uploads.queue().actual_allocator_report();
        let mut by: BTreeMap<&str, (u64, usize)> = BTreeMap::new();
        for a in report.iter().flat_map(|r| r.allocations.iter()) {
            let e = by.entry(a.name.as_str()).or_insert((0, 0));
            e.0 += a.size;
            e.1 += 1;
        }
        let mut all: Vec<(&str, (u64, usize))> = by.into_iter().collect();
        all.sort_by(|x, y| y.1.0.cmp(&x.1.0));
        let total: u64 = all.iter().map(|x| x.1.0).sum();
        let rows: Vec<String> = all.iter().map(|(n, (b, c))| format!("{n}={:.1}M/{c}", *b as f64 / (1u64 << 20) as f64)).collect();
        format!("{} labels {:.2} GiB: {}", all.len(), total as f64 / (1u64 << 30) as f64, rows.join(" ; "))
    }
    pub(crate) fn last_particle_draws(&self) -> usize {
        self.last_particle_draws
    }
    pub fn diag(&self) -> String {
        let keeps = self.upload_keeps;
        let a = self.uploads.queue().alloc_stats();
        let g = |b: u64| b as f64 / (1u64 << 30) as f64;
        let p = self.uploads.queue().pool_stats();
        let ar = self.uploads.queue().arena_stats();
        let acc = self.uploads.queue().accounting();
        let report = self.uploads.queue().actual_allocator_report();
        let rep = report.as_ref().map(|r| (r.total_allocated_bytes, r.total_reserved_bytes)).unwrap_or((0, 0));
        // 908-int3: device bytes by resource label (which domain holds the memory).
        let mut by: BTreeMap<&str, (u64, usize)> = BTreeMap::new();
        for a in report.iter().flat_map(|r| r.allocations.iter()) {
            let e = by.entry(a.name.as_str()).or_insert((0, 0));
            e.0 += a.size;
            e.1 += 1;
        }
        let mut top: Vec<(&str, (u64, usize))> = by.into_iter().collect();
        top.sort_by(|x, y| y.1.0.cmp(&x.1.0));
        let labels: Vec<String> = top.iter().take(16).map(|(n, (b, c))| format!("{n}={:.2}G/{c}", g(*b))).collect();
        let vram = crate::vram_tracking::query(self.dev.info.vendor, self.dev.info.device).map(|v| (v.usage, v.budget)).unwrap_or((0, 0));
        let atl = self.grass_dom.as_ref().map(|g| g.atlas_share.stats()).unwrap_or_default();
        format!("upload keeps {keeps} | vram holds/evictions {}/{} | grass atlases resident/created/shared {}/{}/{} | gpu resident {} pending {} allocs b/t/s {}/{}/{} bound t/m/c/g {}/{}/{}/{} casters_bounds {} coverages {} events {} pending_gpu {} | ledger dest {:.2} GiB/{} staging {:.2} GiB | pool {} entries {:.2}/{:.2} GiB arena chunks {} {:.2} GiB free {:.2} | device alloc/reserved {:.2}/{:.2} GiB vram usage/budget {:.2}/{:.2} GiB | 887 ring draws/cap/groups {}/{}/{} | labels {}",
            self.vram_holds, self.vram_evictions, atl.0, atl.1, atl.2, self.uploads.resident_count(), self.uploads.pending_count(), a[0], a[1], a[2], self.bound.len(), self.bound_models.len(), self.bound_casters.len(), self.bound_grass.len(),
            self.caster_bounds.len(), self.coverages.len(), self.events.len(), self.pending_gpu.len(), g(acc.destination_reserved), acc.destination_entries, g(acc.staging_reserved), p[0], g(p[1]), g(p[2]), ar[0], g(ar[1]), g(ar[2]), g(rep.0), g(rep.1), g(vram.0), g(vram.1), self.p_slots[0], self.p_slots[1], self.p_slots[2], labels.join(" "))
    }
    /// arrow A0 (memory DESIGN section 4): the memory status for the 906 MEMSTAT line:
    /// local / non-local video memory (usage/budget), allocator allocated/reserved of the render
    /// device and the terrain-compute devices, grass pool held bytes, upload pool, arena, and
    /// windows held in the store / bound / pending upload.
    pub fn mem_status(&self, src: &Source) -> String {
        let g = |b: u64| b as f64 / (1u64 << 30) as f64;
        let (loc, non) = crate::vram_tracking::query_segments(self.dev.info.vendor, self.dev.info.device).map_or(((0, 0), (0, 0)), |(l, n)| ((l.usage, l.budget), (n.usage, n.budget)));
        let report = self.uploads.queue().actual_allocator_report();
        let rep = report.as_ref().map_or((0, 0), |r| (r.total_allocated_bytes, r.total_reserved_bytes));
        let ca = src.generated.as_ref().map_or((0, 0), |gn| gn.compute_alloc());
        // Device bytes by resource label, render (r) and compute (c) device; the four labels
        // memory names are always printed, then the largest others.
        let mut by: BTreeMap<String, [u64; 2]> = BTreeMap::new();
        for a in report.iter().flat_map(|r| r.allocations.iter()) {
            by.entry(a.name.clone()).or_default()[0] += a.size;
        }
        for (n, (b, _)) in src.generated.as_ref().map(|gn| gn.compute_labels()).unwrap_or_default() {
            by.entry(n).or_default()[1] += b;
        }
        const NAMED: [&str; 4] = ["original-map-staging", "900 grass staged texture upload (pooled)", "tc upload", "tc readback"];
        let mut rest: Vec<(&String, &[u64; 2])> = by.iter().filter(|(n, _)| !NAMED.contains(&n.as_str())).collect();
        rest.sort_by(|x, y| (y.1[0] + y.1[1]).cmp(&(x.1[0] + x.1[1])));
        let label = |n: &str, b: &[u64; 2]| format!("{n}=r{:.2}/c{:.2}", g(b[0]), g(b[1]));
        let labels: Vec<String> = NAMED.iter().map(|n| label(n, by.get(*n).unwrap_or(&[0, 0]))).chain(rest.iter().take(10).map(|(n, b)| label(n, b))).collect();
        let sp = self.uploads.queue().staging_pool_stats();
        let gp = self.grass_dom.as_ref().map(|d| d.grass_pool.held_bytes()).unwrap_or_default();
        let gs = self.grass_dom.as_ref().map(|d| d.grass_pool.staging_sizes_status(8)).unwrap_or_default();
        let gh = self.grass_dom.as_ref().and_then(|d| d.height.as_ref()).map(|h| format!(" | grass t41 {}", h.strip_status(8))).unwrap_or_default(); // grass B1
        let p = self.uploads.queue().pool_stats();
        let ar = self.uploads.queue().arena_stats();
        let acc = self.uploads.queue().accounting();
        let held = src.rows.len().saturating_sub(src.released.len());
        let prepared = src.prepared.values().map(|c| c.bytes).sum::<u64>();
        format!("vram local {:.2}/{:.2} non-local {:.2}/{:.2} GiB | alloc/reserved render {:.2}/{:.2} compute {:.2}/{:.2} GiB | grass pool retained {:.2} staging {:.2} returned {:.2} excess {:.2} GiB | grass staging {gs}{gh} | upload staging pool {} {:.2} GiB | retired-resource pool {} entries {:.2}/{:.2} GiB arena {} chunks {:.2} GiB free {:.2} ledger dest {:.2} staging {:.2} GiB | held {held} prepared {} ({:.2} GiB) bound {} pending {} | labels GiB {}",
            g(loc.0), g(loc.1), g(non.0), g(non.1), g(rep.0), g(rep.1), g(ca.0), g(ca.1), g(gp[0]), g(gp[1]), g(gp[2]), g(gp[3]), sp[0], g(sp[1]), p[0], g(p[1]), g(p[2]), ar[0], g(ar[1]), g(ar[2]), g(acc.destination_reserved), g(acc.staging_reserved), src.prepared.len(), g(prepared), self.bound.len(), self.uploads.pending_count(), labels.join(" "))
    }
    /// Initial-load readiness: every visible/lookahead window bound with its models.
    pub fn ready(&self, src: &Source, classes: &[(usize, Class, u64)]) -> bool {
        !classes.is_empty() && self.unready(src, classes).is_empty()
    }
    /// Windows that keep [`Self::ready`] false, with the first missing part.
    pub fn unready(&self, src: &Source, classes: &[(usize, Class, u64)]) -> Vec<String> {
        classes
            .iter()
            .filter(|c| c.1 != Class::Ring)
            .filter_map(|c| {
                let k = &src.tiles[c.0].key;
                self.window_missing(src, c).map(|m| format!("{k}:{m}"))
            })
            .collect()
    }
    /// startgate: start windows that pass [`Self::ready`] but whose grass/foliage are not settled
    /// ("key:domain"); see `startgate.rs` for the rule.
    pub fn start_domains_unready(&self, src: &Source, classes: &[(usize, Class, u64)]) -> Vec<String> {
        classes
            .iter()
            .filter(|c| c.1 != Class::Ring && self.window_missing(src, c).is_none())
            .filter_map(|c| {
                let k = &src.tiles[c.0].key;
                self.start_domains_missing(src, k).map(|m| format!("{k}:{m}"))
            })
            .collect()
    }
    pub fn start_domains_missing(&self, src: &Source, k: &String) -> Option<&'static str> {
        let c = src.prepared.get(k)?;
        // bank_template P3 dropped the payload: every domain was settled.
        let settled = c.prepared.is_none();
        #[cfg(feature = "map-scene")]
        let (foliage_on, foliage_needs_bind, foliage_bound) = (
            self.args.foliage,
            self.args.foliage
                && matches!(&c.foliage, Some(Ok(ff)) if ff.draws > 0)
                && !self.bind_refused.contains(&(1, k.clone()))
                && !(self.foliage_shared.is_none() && self.foliage_kind_refused.iter().all(Option::is_some)),
            self.bound_foliage.contains_key(k),
        );
        #[cfg(not(feature = "map-scene"))]
        let (foliage_on, foliage_needs_bind, foliage_bound) = (false, false, true);
        let facts_in = settled || self.extra_received.contains(k) || self.bound_grass.contains_key(k);
        super::startgate::window_pending(self.grass_dom.is_some() || foliage_on, facts_in, foliage_needs_bind && !settled, foliage_bound)
    }
    pub fn window_missing(&self, src: &Source, c: &(usize, Class, u64)) -> Option<&'static str> {
        {
            {
                let k = &src.tiles[c.0].key;
                // All-yaw disc lookahead (rank >= 50000): prepared with its floor is
                // enough (GPU capacity may be smaller than the disc).
                if c.1 == Class::Lookahead && c.2 >= 50_000 {
                    if !(src.prepared.contains_key(k) && src.floor.fields.contains_key(k)) {
                        return Some("disc prepared/floor");
                    }
                    // 908-int4: a disc window that already holds a GPU slot (resident or
                    // uploading) must finish like a visible one; otherwise the off-thread
                    // binder lets the load end with its upload pending and the first turn
                    // shows it missing (pinned dive frames 66-82). Without a slot (GPU
                    // capacity smaller than the disc) prepared with its floor stays enough.
                    if !self.bound.contains_key(k) && !self.uploads.is_owned(k) {
                        return None;
                    }
                }
                let models = match src.prepared.get(k).and_then(|p| p.standard.as_ref()) {
                    Some(Ok(f)) => f.models.is_empty() || self.bound_models.contains_key(k),
                    Some(Err(_)) => true,
                    None => false,
                };
                // Grass and foliage that prepared without
                // error must be bound too, so a headless still never lacks them (grass bound
                // ~1.2 s after the terrain in the piece-40 run).
                let p = src.prepared.get(k);
                let grass = self.grass_dom.is_none() || !p.is_some_and(|c| matches!(c.grass, Some(Ok(_)))) || self.bound_grass.contains_key(k);
                #[cfg(feature = "map-scene")]
                let foliage = self.foliage_shared.is_none() || !p.is_some_and(|c| matches!(&c.foliage, Some(Ok(ff)) if ff.draws > 0)) || self.bound_foliage.contains_key(k);
                #[cfg(not(feature = "map-scene"))]
                let foliage = true;
                [
                    (self.bound.contains_key(k), "terrain"),
                    (models, "models"),
                    (grass, "grass"),
                    (foliage, "foliage"),
                    (src.floor.fields.contains_key(k), "floor"),
                ]
                .into_iter()
                .find(|x| !x.0)
                .map(|x| x.1)
            }
        }
    }

    /// One frame: demand -> source events -> uploads -> binds -> evictions ->
    /// (optional synchronous escalation) -> stage -> encode -> `present` hook
    /// (copy/HUD into the caller's target) -> submit.
    ///
    /// Frame-thread `frame_upload::write`s go through the reused staging belt until the segment collect (off:
    /// `D2R_BELT=0`, in-run A/B name `belt`); each segment push first pushes the copies staged since the
    /// previous one.
    #[allow(clippy::too_many_arguments)]
    pub fn frame(
        &mut self,
        src: &mut Source,
        classes: &[(usize, Class, u64)],
        f: &AuthoredFrame,
        focus: [f32; 3],
        draw_test: &dyn Fn(&[f32; 4]) -> bool,
        frame: u64,
        escalate: bool,
        nr_mode: super::gameplay_nr::Mode,
        present: &mut dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture, super::gameplay_nr::SceneInputs<'_>),
    ) -> Result<FrameStats, Any> {
        let belt = crate::frame_upload::belt_on() && !super::submit::ab_off("belt", frame);
        if belt {
            crate::frame_upload::begin_frame(&self.dev.device, 1 << 20);
        }
        let r = self.frame_body(src, classes, f, focus, draw_test, frame, escalate, nr_mode, present);
        if r.is_err() {
            self.join_particles_latch();
        }
        gr::height::invalidate_on_frame_error(&r, || {
            if let Some(height) = self.grass_dom.as_ref().and_then(|domain| domain.height.as_ref()) {
                height.invalidate();
            }
        });
        if belt {
            // A frame that returned before its collect: its staged copies still go ahead of the next segment.
            if let Some(e) = crate::frame_upload::take_encoder() {
                self.finisher.push_tag(e, super::submit::TAG_BELT);
            }
            crate::frame_upload::pause();
        }
        r
    }

    #[allow(clippy::too_many_arguments)]
    fn frame_body(
        &mut self,
        src: &mut Source,
        classes: &[(usize, Class, u64)],
        f: &AuthoredFrame,
        focus: [f32; 3],
        draw_test: &dyn Fn(&[f32; 4]) -> bool,
        frame: u64,
        escalate: bool,
        nr_mode: super::gameplay_nr::Mode,
        present: &mut dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture, super::gameplay_nr::SceneInputs<'_>),
    ) -> Result<FrameStats, Any> {
        let joined_prev_late = self.particle_worker.is_in_flight();
        let joined = self.join_particles();
        if let Some(e) = self.pending_particle_error.take() {
            return Err(e.into());
        }
        joined?;
        if !self.p_streamer.is_present() || !self.p_gpu.is_present() {
            return Err("906 particles state unavailable after earlier worker failure".into());
        }
        let frame_seq = super::frame_end::next_frame_seq();
        self.body_submitted = None;
        let body_request = self.body_request.take();
        let body_owner = self.body_frame_owner.take();
        self.support_submitted = None;
        let mut support = support_forecast::Recording::begin(self, frame);
        let start = Instant::now();
        crate::timeline::set_frame(frame);
        crate::timeline::ev("frame_begin", 0);
        let now = self.world_time.seconds;
        let clock = self.clock_base.map_or(0, |b| frame.saturating_sub(b)); // prep scene clock
        let unjittered_projection = f.projection;
        let mut jittered_frame = f.clone(); // 925 HOOK: T2x jitter on this frame's camera
        self.smaa.begin_frame(&jittered_frame.view, &mut jittered_frame.projection, clock)?; // 925 HOOK
        if let Some(sr) = self.sr.as_mut() {
            sr.begin_frame(&jittered_frame.view, &mut jittered_frame.projection); // Original DLSS jitter (AA forced off)
        }
        let mut body = body_request.and_then(|request| {
            support.as_ref()?;
            request.begin(self.body_scope(frame)?, body_submission::Camera {
                host_view: f.view, host_projection: f.projection,
                view: jittered_frame.view, projection: jittered_frame.projection, extent: [jittered_frame.width, jittered_frame.height],
                scene_focus: focus, streaming_anchor: src.anchor,
            })
        });
        let current_fitted = |lease, output: &wgpu::Texture| {
            let scope = Self::body_output_scope(frame, lease, output)?;
            Some(scope.with_owner(body_owner?))
        };
        let mut bench = self.bench_trace.as_ref().map(|trace| bench_scene_trace::Frame::new(frame, clock, focus, f, &jittered_frame, trace.actor_flag));
        let mut pass_trace = self.bench_pass.as_mut().and_then(|t| t.select(frame, &self.dev.device));
        // Mutually exclusive schedules. The grass probe spends the same pending budget
        // on the placement and its immediate boundaries instead of the full pass list.
        let mut grass_trace = pass_trace.take_if(|t| t.grass_only);
        // Keep texture lookups (including the HDR pair lock) inside the opt-in branch.
        macro_rules! bench_targets {
            ($enc:ident, $($name:literal => $texture:expr),+ $(,)?) => {
                if let Some(trace) = &mut pass_trace {
                    $(trace.copy(&mut $enc, $name, $texture);)+
                }
            };
        }
        let f = &jittered_frame; // 925 HOOK
        #[cfg(feature = "dlss-nr")]
        let nr_motion = if let super::gameplay_nr::Mode::Temporal(previous) = nr_mode
            && self.supports_native_nr_guides()
        {
            let previous = previous.and_then(|sample| sample.previous_vp(frame, f));
            let vp = previous.unwrap_or_else(|| crate::map_nr::view_projection(&f.view, &f.projection));
            let scope = crate::map_velocity::gameplay_velocity_scope(frame, previous.is_some(), vp);
            Some((scope, previous.is_none()))
        } else {
            None
        };
        #[cfg(not(feature = "dlss-nr"))]
        let _ = nr_mode;
        let mut r = FrameStats::default();
        self.frame_now = frame;
        (self.vram_cap, self.view_cap) = crate::descheap::apply(self.vram_base, self.limits.windows, self.bound.len());
        self.idle_keep = self.idle_wish.min(self.vram_cap.saturating_sub(GPU_IDLE_KEEP_HEADROOM));
        let active_cap = self.hybrid_gpu_cap();
        let mut lap = Instant::now();
        let mut lap_c = b9::thread_cycles();
        macro_rules! mark {
            ($i:expr) => {
                r.phases[$i] += ms(lap.elapsed());
                lap = Instant::now();
                let c = b9::thread_cycles();
                r.phase_cpu[$i] += (c - lap_c) as f64 / cycles_per_ms();
                lap_c = c;
                crate::timeline::ev(PHASES[$i], $i as i64); // Phase end
            };
        }
        let t_d0 = Instant::now();
        gpu::DeviceHealth::check(self.health.as_ref()).map_err(|e| e.to_string())?;
        let _ = self.dev.device.poll(wgpu::PollType::Poll);
        let t_dpoll = t_d0.elapsed().as_secs_f64() * 1e3;
        let device = self.dev.device.clone();
        let queue = self.dev.queue.clone();
        // loadperf build 57: poll castbg at the start of the frame too (in addition to the
        // particle phase at the end of the frame) so a delivery that arrived during the previous
        // frame launches `cast stream` immediately rather than waiting ~350 ms for frame end.
        // D2R_CAST_POLL_EARLY=0: end of frame only, as before.
        let t_dc0 = Instant::now();
        if cast_poll_early_on() {
            let streams = self.p_gpu.late_streams();
            if let Some(bg) = self.castbg.as_mut().filter(|_| !mp::castbg::hold(src.first_frame, streams)) {
                if bg.poll(&device, &queue, &self.args.root, &mut self.p_streamer, &mut self.p_gpu, &f.projection, self.player_actor.as_mut()) {
                    self.castbg = None;
                }
            }
        }
        let t_dcast = t_dc0.elapsed().as_secs_f64() * 1e3;
        let keys: Vec<String> = src.tiles.iter().map(|t| t.key.clone()).collect();
        let key = |i: usize| keys[i].clone();
        let wanted: BTreeSet<String> = classes.iter().map(|c| key(c.0)).collect();
        let visible: Vec<String> = classes.iter().filter(|c| c.1 == Class::Visible).map(|c| key(c.0)).collect();
        r.visible = visible.len();
        r.lookahead = classes.iter().filter(|c| c.1 == Class::Lookahead).count();
        let (t_ddem, t_drel) = {
            let (bound, uploads) = (&self.bound, &self.uploads);
            let ts0 = Instant::now();
            src.demand(classes, frame, &|k| bound.contains_key(k) || uploads.is_owned(k))?;
            let ts1 = Instant::now();
            src.release_store(frame)?; // arrow + bank_template store payload release
            (ms(ts1 - ts0), ms(ts1.elapsed()))
        };
        // Catalogue windows not yet sent go to the caster warm worker.
        let t_dw0 = Instant::now();
        if let Some(tx) = &self.caster_warm {
            let arc_mode = demand_arc_caster_on();
            let fast_demand = d2r_map::generation::stream_source::demand_fast_on();
            for (k, r) in &src.rows {
                if fast_demand && self.caster_warm_checked.contains(k) {
                    continue;
                }
                if !self.caster_warm_sent.contains(k) {
                    let d = &r["provenance"]["bankDraws"];
                    if d.is_array() && !self.caster_pipe.gate.has(k) {
                        self.caster_warm_sent.insert(k.clone());
                        let msg = if arc_mode {
                            (k.clone(), Arc::clone(r), Some("bankDraws"))
                        } else {
                            (k.clone(), Arc::new(d.clone()), None)
                        };
                        let _ = tx.send(msg);
                    }
                }
                // The foliage draws' mesh culls too (foliage caster gate).
                let fd = &r["provenance"]["foliageDraws"];
                if fd.is_array() {
                    let fk = crate::map_foliage_shadow::gate_key(k);
                    if !self.caster_warm_sent.contains(&fk) && !self.caster_pipe.gate.has(&fk) {
                        self.caster_warm_sent.insert(fk.clone());
                        let msg = if arc_mode {
                            (fk, Arc::clone(r), Some("foliageDraws"))
                        } else {
                            (fk, Arc::new(fd.clone()), None)
                        };
                        let _ = tx.send(msg);
                    }
                }
                if fast_demand {
                    self.caster_warm_checked.insert(k.clone());
                }
            }
        }
        if let Some(rx) = &self.caster_warm_rx {
            while let Ok((k, s, ms)) = rx.try_recv() {
                super::caster_wait::warmed(&k); // A held bind may proceed
                self.events.push(json!({"frame":frame,"event":"caster_warm","window":k,"draws":s.draws,"cull_misses":s.misses,"read_mib":s.read_bytes as f64 / 1048576.,"read_ms":s.read_ms,"warm_ms":ms,"on":"caster-prep thread"}));
            }
        }
        let t_dwarm = ms(t_dw0.elapsed());
        let t_dtot = ms(t_d0.elapsed());
        if t_dtot > 1.0 && !src.first_frame && frame >= 10 {
            eprintln!(
                "906 demand_slow frame {frame}: {t_dtot:.3} ms (dev_poll {t_dpoll:.3}, castbg {t_dcast:.3}, src_demand {t_ddem:.3}, release_store {t_drel:.3}, caster_warm {t_dwarm:.3}; rows {})",
                src.rows.len()
            );
        }
        mark!(0);
        let mut sender = self.on_prepared_sender();
        src.poll(frame, 8, &mut sender)?;
        mark!(1);
        while let Ok((k, w, res)) = self.facts_rx.try_recv() {
            if let Some(c) = src.prepared.get_mut(&k) {
                if c.window == w {
                    if let Err(e) = &res {
                        self.events.push(json!({"frame":frame,"window":k,"domain":"standard","refused":e}));
                    }
                    super::reveal_parts::facts(&k, frame, res.as_ref().ok().map(|f| (f.check_ms, f.models.len()))); // arcane-reveal (log only)
                    c.standard = Some(res);
                }
            }
        }
        r.cached = src.prepared.len();
        // 908 generated: per-piece environment/VFX/object effects/planes follow the catalogue.
        if let Some(g) = self.generated.as_mut() {
            let catalogued: BTreeSet<d2r_map::map_vfx::WindowKey> = src.rows.keys().filter_map(|k| pv::parse_window_key(k).ok()).collect();
            let mut d = g.scene.sync(&catalogued)?;
            if let Some(l) = g.late.as_mut() {
                l.poll(&mut self.p_streamer, &mut self.events, frame, self.args.particle_lit)?; // maps late placed programs
            }
            if !d.is_empty() {
                g.apply(&mut d, &mut self.p_streamer, &mut self.events, frame)?;
                if d.env_rejoin.is_some() {
                    self.env.set_generated(&self.args.root, g.scene.environment())?;
                    let keys = g.scene.environment().box_keys().to_vec();
                    self.atmo_env.rejoin(&self.env, &g.box_keys, &keys)?;
                    self.events.push(json!({"frame":frame,"event":"generated_environment","pieces":g.scene.resident_pieces(),"visual_boxes":keys.len()}));
                    g.box_keys = keys;
                }
                self.receipt["generated_scene"] = g.receipt();
            }
        }
        mark!(2);
        // GPU residency in class/rank order, bounded window count.
        for c in classes {
            self.gpu_last_wanted.insert(key(c.0), frame);
        }
        // Residency priority: 0 unwanted, 1 ring, 2 all-yaw disc, 3 velocity lookahead, 4 visible
        // (v::residency_level). orbfly B5: the class and rank of every wanted window, for the
        // Visible-vs-Visible room eviction by distance (v::room_victim).
        let class_of: BTreeMap<String, (Class, u64)> = classes.iter().map(|c| (key(c.0), (c.1, c.2))).collect();
        let mut wanted_windows: Vec<Window> = classes.iter().filter_map(|c| {
            let name = &src.tiles[c.0].key;
            (!src.hybrid_gpu_lent(name)).then(|| src.prepared.get(name)).flatten().map(|p| p.window.clone())
        }).collect();
        // A pending upload was withdrawn on the first frame its
        // window left the wanted set, so a turn away and back restarted it from nothing (75turnA:
        // 80-64 lost 37 frames of upload and was begun again 117 frames later). A pending upload whose
        // window was wanted within UPLOAD_KEEP_FRAMES keeps its progress while the window count has
        // room. D2R_UPLOAD_KEEP=0: off.
        if upload_keep_on() && self.bound.len() + self.uploads.pending_count() < active_cap {
            for (k, &at) in &self.gpu_last_wanted {
                if at + UPLOAD_KEEP_FRAMES >= frame && !class_of.contains_key(k) && self.uploads.is_owned(k) && !self.uploads.is_resident(k) && !self.bound.contains_key(k) {
                    if let Some(p) = src.prepared.get(k) {
                        wanted_windows.push(p.window.clone());
                        self.upload_keeps += 1;
                    }
                }
            }
        }
        self.uploads.withdraw_pending(&wanted_windows)?;
        // 908-int4 residency budget check (AUTHORED host policy, no rendering change): DXGI
        // local usage every 10 frames; while usage + headroom exceeds the OS budget, retire
        // the least recently wanted unwanted window (no hysteresis) and let only visible
        // windows begin uploads, so the process stays inside its budget instead of paging.
        let budget_on = if self.args.vram_headroom_mib > 0 {
            if self.vram.is_none() || frame >= self.vram_at + 10 {
                // one walk for the residency check (the OS budget only, as vram_tracking::query) and the VRAM Usage bar
                let key = *self.vram_key.get_or_insert_with(|| crate::vram_tracking::adapter_key(&self.dev.device, &self.dev.info));
                self.vram_bar = crate::vram_tracking::query_bar_for(key);
                self.vram = self.vram_bar.filter(|b| b.os_budget).map(|b| (b.usage, b.budget));
                self.vram_at = frame;
                if let Some((_, budget)) = self.vram {
                    self.vram_base = vram_window_cap(budget, self.window_est).min(self.limits.windows);
                }
                self.vram_peak = self.vram_peak.max(self.vram.map_or(0, |v| v.0));
                self.anchor_bound_peak = self.anchor_bound_peak.max(self.bound.keys().filter(|k| src.gpu_anchored(k)).count());
                if self.vram.is_some_and(|(u, b)| u + (self.args.vram_headroom_mib << 20) > b) {
                    let victim = self.bound.keys().filter(|b| !wanted.contains(*b) && !src.gpu_anchored(b)).min_by_key(|b| self.gpu_last_wanted.get(*b).copied().unwrap_or(0)).cloned();
                    if let Some(vk) = victim {
                        self.evict_for_upload(&vk, src)?;
                        self.vram_evictions += 1;
                        self.events.push(json!({"frame":frame,"event":"gpu_evict_vram_budget","window":vk,"usage":self.vram.map(|v| v.0),"budget":self.vram.map(|v| v.1)}));
                    }
                }
            }
            true
        } else {
            false
        };
        // Each pending upload still grows usage by about one window (headroom ~ one window).
        let (vram_now, head) = (self.vram, self.args.vram_headroom_mib << 20);
        let over = |pending: usize| budget_on && vram_now.is_some_and(|(u, b)| u + head * (1 + pending as u64) > b);
        if over(self.uploads.pending_count()) {
            self.vram_holds += 1;
        }
        if self.uploads.owned_count() >= self.vram_cap {
            self.uploads.reap_retired()?;
        }
        // loadperf build 14 (see `prime_wait_ms`): on the first priming frame the admission below is repeated
        // while visible start windows are still in preparation. Every window begins its upload when its preparation
        // ends; the upload threads work on the admitted windows meanwhile.
        let prime_wait = (src.first_frame && !std::mem::replace(&mut self.prime_waited, true)).then(|| (Duration::from_millis(prime_wait_ms()), Instant::now())).filter(|(limit, _)| !limit.is_zero());
        if prime_wait.is_some() {
            self.uploads.queue().set_eager(true);
            self.uploads.queue().set_loading(loading_flush_on());
        }
        let mut prime_polls = 0;
        loop {
        for c in classes {
            let k = key(c.0);
            if src.hybrid_gpu_lent(&k) { continue; }
            if self.bound.contains_key(&k) || self.uploads.is_owned(&k) {
                continue;
            }
            // bank_template P3 (S6): a payload-less window cannot be uploaded again; it is re-produced.
            if src.forget_payloadless(&k, frame) {
                continue;
            }
            let Some(p) = src.prepared.get(&k) else { continue };
            // A request without a CPU payload cannot begin an upload; it
            // must not evict for room (64-0 was evicted and re-bound from its resident upload on 39
            // consecutive frames for such a request).
            if p.prepared.is_none() {
                continue;
            }
            if self.upload_first.as_ref().is_some_and(|f| *f != k && !self.bound.contains_key(f) && !self.uploads.is_resident(f)) {
                continue; // The shown stage's window uploads alone first
            }
            let tier = crate::map_viewer::demand_tier(c.1, c.2);
            while self.uploads.resident_count() + self.uploads.pending_count() >= active_cap {
                let held = self.uploads.resident_count() + self.uploads.pending_count();
                // Victim: never velocity lookahead; prefer unwanted, then ring, then the
                // all-yaw disc, least recently wanted first; only for a request of strictly
                // higher priority. orbfly B5 (AUTHORED host policy): a Visible request
                // also takes the slot of a Visible window farther by more than
                // v::VISIBLE_YIELD_HD (farthest first), so under the VRAM cap the nearest
                // Visible windows are the bound ones.
                // bank_template P3: within a level (and distance), windows that still hold
                // their payload go first (a re-upload); a GPU-only window comes back by
                // re-production (1-1.7 s). Merge: carried as a high offset on the last-wanted frame.
                const GPU_ONLY_LATER: u64 = 1 << 48;
                // arrow B5 (c): anchored windows are never GPU-evicted.
                let bound_now = self.bound.keys().filter(|b| !src.gpu_anchored(b) && yields_slot(class_of.get(*b).copied(), held, self.view_cap)).map(|b| (b.as_str(), class_of.get(b).copied(), self.gpu_last_wanted.get(b).copied().unwrap_or(0) + if src.gpu_only(b) { GPU_ONLY_LATER } else { 0 }));
                let victim = crate::map_viewer::room_victim(bound_now, (c.1, c.2)).map(str::to_string);
                let Some(vk) = victim else { break };
                self.evict_for_upload(&vk, src)?;
                self.events.push(json!({"frame":frame,"event":"gpu_evict_for_room","window":vk}));
            }
            // arrow B: an off-screen footprint corner (Visible by the box, failing the draw test) is
            // held like a non-visible window by the DXGI guard and the window count.
            if (over(self.uploads.pending_count()) || self.uploads.resident_count() + self.uploads.pending_count() >= active_cap) && tier != 0 {
                break;
            }
            // A window in view passes the budget cap: the driver may page, but a world without its ground never opens.
            if !window_admitted(tier, self.uploads.owned_count(), self.vram_cap, self.view_cap) {
                self.vram_cap_holds += 1;
                break;
            }
            let reupload = self.evicted_ever.contains(&k);
            let Some(prepared) = p.prepared.clone() else { continue };
            match self.uploads.begin_cached(p.window.clone(), prepared) {
                Ok(()) => {}
                Err(rt::Error::UploadCapacity) => {
                    self.vram_cap_holds += 1;
                    break;
                }
                Err(error) => return Err(error.into()),
            }
            self.cached_reuploads += reupload as u64;
            self.upload_started.insert(k.clone(), Instant::now());
            if src.first_frame { println!("906 primeline t {:.0} frame {frame}: upload begins {k}", crate::world_limits::t_ms()); } // loadperf timing only
            self.events.push(json!({"frame":frame,"event":"upload_begin","window":k,"class":format!("{:?}",c.1),"reupload":reupload}));
        }
            let Some((limit, t)) = prime_wait else { break };
            let left = visible.iter().filter(|k| src.rows.contains_key(k.as_str()) && !src.prepared.contains_key(k.as_str()) && !self.bound.contains_key(k.as_str()) && !self.uploads.is_owned(k.as_str())).count();
            if left == 0 || t.elapsed() >= limit {
                if prime_polls > 0 {
                    println!("906 primeline t {:.0} frame {frame}: admission went on for {:.0} ms while start windows were in preparation ({left} still preparing; D2R_PRIME_WAIT_MS=0: once per frame)", crate::world_limits::t_ms(), ms(t.elapsed()));
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
            src.poll(frame, 8, &mut sender)?;
            prime_polls += 1;
        }
        // Before the first presented frame the frame thread
        // takes the staged uploads without the per-frame budget (PRIMING_UPLOAD_MS per priming frame,
        // AUTHORED); the upload thread no longer waits on `--upload-ms/--upload-mib` while priming.
        // Under a travel's loading screen the in-play budget paced the
        // uploads of the destination (30-65 frames "uploading" per visible window, 1.4 s of a 2.1 s travel screen).
        // While that screen is up the uploads take the priming path of the start, as under the join's loading screen.
        let loading = src.first_frame || travel_loading();
        let mut budget = if loading {
            UploadBudget::priming(Duration::from_millis(PRIMING_UPLOAD_MS), 1 << 30, self.limits.chunk_bytes)?
        } else {
            UploadBudget::new(start, Duration::from_secs_f64(self.args.upload_ms / 1e3), self.args.upload_mib << 20, self.limits.chunk_bytes)?
        };
        mark!(3);
        let p0 = Instant::now();
        // follow step 3: the budget goes to pending uploads in class/rank order (visible first),
        // not in window-key order.
        let first: Vec<String> = classes.iter().map(|c| key(c.0)).collect();
        // Eager stepping also
        // while the last frame showed an on-screen hole (48-0/64-0 took 102 frames to upload at the
        // paced rate after the first frame).
        // Also eager while any upload is pending. Paced, the upload
        // thread stages one copy per window per ~1 ms tick, so a 5000-6000-copy window took 4-6 s
        // (runs 77turnB/79turnB: about 25 copies per frame per window, 0 budget refusals) and windows a
        // turn or flight brings on screen arrived late. D2R_UPLOAD_EAGER=0: the former rule.
        let hole_fast = (self.hole_last || self.visible_missing_last) && hole_fast_upload_on();
        self.uploads.queue().set_eager(loading || self.hole_last || (upload_eager_pending() && self.uploads.pending_count() > 0)); // prime eager upload thread while priming
        self.uploads.queue().set_loading((loading || hole_fast) && loading_flush_on()); // loadperf build 10 + build 53/55 visible-ring/hole burst
        // Eager rounds step the uploading windows, not the leased uploaded ones.
        self.uploads.queue().set_pending_rounds(super::generated::hybrid_runtime().is_some());
        // Retired-resource pool and wholly free arena chunks released after
        // D2R_IDLE_TRIM_S (2 s) without a pending upload (D2R_POOL_IDLE_TRIM=0 / D2R_ARENA_IDLE_TRIM=0 keep them).
        if let Some(t) = self.uploads.queue().idle_tick(!src.first_frame && self.uploads.pending_count() == 0) {
            if t["pool_entries"].as_u64().unwrap_or(0) + t["arena_chunks"].as_u64().unwrap_or(0) > 0 {
                println!("906 IDLE TRIM frame {frame}: {t}");
                self.events.push(json!({"frame":frame,"event":"idle_trim","trim":t}));
            }
        }
        // The producer catalogue's file caches (raw meshes, textures, imported
        // models) released once every desired window is bound (the near_set_bound rule, every frame)
        // and no production used them for D2R_SRCCACHE_IDLE_S (5 s); D2R_SRCCACHE_RELEASE=0 keeps them.
        let settled = !src.first_frame && !src.desired.is_empty() && src.desired.keys().all(|k| self.bound.contains_key(k) && src.gpu_only(k));
        self.release_idle_sources(frame, settled);
        { let _h = d2r_assets::hitch::span("upload pump_first"); self.uploads.pump_first(&mut budget, &first)?; } // Span
        if loading {
            // More pump rounds per priming frame (PRIMING_POLL_ROUNDS, AUTHORED).
            // loadperf build 9: the rounds go on for PRIMING_PUMP_MS of the frame. With four rounds the
            // frame thread took the staged copies during 4 ms of a 12 ms priming frame; for the other 8 ms the
            // upload thread filled its batches and slept (27% of priming in the build-8 profile).
            let pump = priming_pump_ms();
            let mut round = 1;
            loop {
                let more = if pump > 0 { p0.elapsed() < Duration::from_millis(pump) } else { round < PRIMING_POLL_ROUNDS };
                if !more || !budget.has_time() || self.uploads.pending_count() == 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
                self.uploads.pump_first(&mut budget, &first)?;
                round += 1;
            }
        }
        r.pump_ms = ms(p0.elapsed());
        mark!(4);
        self.bind_resident(src, &wanted, frame)?;
        // What the background
        // upload thread did for each pending upload, every UPLOAD_PROBE_FRAMES frames and at a stall.
        // The events always go to events.jsonl; the console line only at a stall or with
        // D2R_UPLOAD_PROBE=1.
        // Time the
        // frame thread spent in a held step does not count as upload stall time.
        let held = crate::world_limits::take_hold_credit_ms(); // world step 2 HOOK
        if held > 0 {
            self.upload_progress_at = self.upload_progress_at.map(|t| t + Duration::from_millis(held));
        }
        const UPLOAD_PROBE_FRAMES: u64 = 60;
        // The stall age starts no earlier than the oldest pending upload's begin.
        let first_begun = self.uploads.pending_entries().filter_map(|(k, _)| self.upload_started.get(k).copied()).min();
        let stall_age = self.upload_progress_at.map(|t| upload_stall_age(t, first_begun, Instant::now()));
        let stalled = self.uploads.pending_count() > 0 && stall_age.is_some_and(|a| a > Duration::from_secs(UPLOAD_STALL_S));
        let mut ledger_hint: Option<String> = None;
        if self.uploads.pending_count() > 0 && (frame % UPLOAD_PROBE_FRAMES == 0 || stalled) {
            for (k, p) in self.uploads.pending_entries() {
                let v = self.uploads.queue().pending_progress(p);
                let begun = self.upload_started.get(k).map(|t| t.elapsed().as_secs_f64());
                if stalled || self.upload_probe_print {
                    println!("906 UPLOAD PROBE frame {frame} {k} begun {} s ago: {v}", begun.map_or("?".to_string(), |s| format!("{s:.1}")));
                }
                if ledger_hint.is_none() {
                    ledger_hint = upload_ledger_hint(&v);
                }
                self.events.push(json!({"frame":frame,"event":"upload_progress","window":k,"begun_s":begun,"progress":v}));
            }
        }
        // arrow VRAM guard: upload stall = pending uploads and no window bound for UPLOAD_STALL_S.
        crate::world_limits::heartbeat_beat(); // world step 2 HOOK
        if self.uploads.pending_count() == 0 || self.upload_progress_at.is_none() {
            self.upload_progress_at = Some(Instant::now());
        } else if let Some(age) = stall_age.filter(|a| *a > Duration::from_secs(UPLOAD_STALL_S)) {
            let vram = crate::vram_tracking::query(self.dev.info.vendor, self.dev.info.device);
            let line = format!(
                "906 UPLOAD STALL (AUTHORED host limit {UPLOAD_STALL_S} s): {} pending uploads, {} windows bound, none bound for {:.0} s; vram usage/budget {}; {}{}",
                self.uploads.pending_count(),
                self.bound.len(),
                age.as_secs_f64(),
                vram.map_or("unavailable".to_string(), |v| format!("{:.2}/{:.2} GiB", v.usage as f64 / (1u64 << 30) as f64, v.budget as f64 / (1u64 << 30) as f64)),
                ledger_hint.map_or(String::new(), |h| format!("{h}; ")),
                if self.args.upload_stall_fatal { "exiting instead of hanging" } else { "window mode keeps running (AUTHORED host behaviour)" }
            );
            if self.args.upload_stall_fatal {
                return Err(line.into());
            }
            // Window play: report once per UPLOAD_STALL_S and keep running.
            println!("{line}");
            self.events.push(json!({"frame":frame,"event":"upload_stall","pending":self.uploads.pending_count(),"bound":self.bound.len()}));
            self.upload_progress_at = Some(Instant::now());
        }
        mark!(5);
        // Idle GPU eviction with hysteresis; retire through the last fence.
        // follow step 4 (AUTHORED): only above `idle_keep` bound+pending, least recently wanted first.
        let idle: Vec<(String, u64)> = self
            .bound
            .keys()
            .map(|k| (k, self.gpu_last_wanted.get(k).copied().unwrap_or(0)))
            // bank_template P3: a GPU-only window wanted within RELEASE_WANTED_HOLD_FRAMES keeps
            // its residency (its re-upload is a re-production).
            .filter(|(k, w)| !wanted.contains(*k) && frame.saturating_sub(*w) > self.args.evict_after && !(src.gpu_only(k) && src.recently_wanted(k, frame)) && !src.gpu_anchored(k))
            .map(|(k, w)| (k.clone(), w))
            .collect();
        let idle = idle_evictions(idle, self.bound.len() + self.uploads.pending_count(), self.idle_keep);
        for k in &idle {
            self.evict(k, src);
            self.events.push(json!({"frame":frame,"event":"gpu_evict_idle","window":k}));
        }
        // bank_template P3: an unbound resident window without its source cannot bind again; it retires
        // (and is re-produced) instead of being protected for a bind that never comes.
        let protected: Vec<Window> = self.uploads.resident_windows().into_iter().filter(|w| self.bound.contains_key(&w.key) || (wanted.contains(&w.key) && !self.uploads.sourceless(&w.key))).collect();
        if self.uploads.resident_count() > protected.len() {
            self.uploads.retire_unused(&protected)?;
        }
        if escalate {
            for k in visible.iter().filter(|k| !self.bound.contains_key(*k)).cloned().collect::<Vec<_>>() {
                let e0 = Instant::now();
                src.wait_prepared(&k, frame, Duration::from_secs(20), &mut sender)?;
                // bank_template P3: payload-less: re-produced through the normal path, no synchronous upload.
                if !self.uploads.is_owned(&k) && src.forget_payloadless(&k, frame) {
                    continue;
                }
                if !self.uploads.is_owned(&k) {
                    let tier = class_of.get(&k).map_or(u8::MAX, |c| crate::map_viewer::demand_tier(c.0, c.1));
                    // Make room using the same active and last-use ownership limits as normal admission.
                    while self.uploads.resident_count() + self.uploads.pending_count() >= active_cap {
                        let victim = self.bound.keys().filter(|b| !wanted.contains(*b) && !src.gpu_anchored(b)).min_by_key(|b| self.gpu_last_wanted.get(*b).copied().unwrap_or(0)).cloned();
                        let Some(vk) = victim else { break };
                        self.evict_for_upload(&vk, src)?;
                    }
                    while !window_admitted(tier, self.uploads.owned_count(), self.vram_cap, self.view_cap) && self.uploads.retiring_count() > 0 {
                        if e0.elapsed() > Duration::from_secs(40) {
                            return Err(format!("synchronous escalation: no retirement slot for {k} within 40 s").into());
                        }
                        let _ = device.poll(wgpu::PollType::Poll);
                        self.uploads.reap_retired()?;
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    if !window_admitted(tier, self.uploads.owned_count(), self.vram_cap, self.view_cap) {
                        self.vram_cap_holds += 1;
                        continue;
                    }
                    let p = &src.prepared[&k];
                    let Some(prepared) = p.prepared.clone() else { continue };
                    loop {
                        match self.uploads.begin_cached(p.window.clone(), prepared.clone()) {
                            Ok(()) => break,
                            Err(rt::Error::UploadCapacity) => {
                                if e0.elapsed() > Duration::from_secs(40) {
                                    return Err(format!("synchronous escalation: upload queue stayed full for {k}").into());
                                }
                                let _ = device.poll(wgpu::PollType::Poll);
                                self.uploads.reap_retired()?;
                                std::thread::sleep(Duration::from_millis(1));
                            }
                            Err(error) => return Err(error.into()),
                        }
                    }
                    self.upload_started.insert(k.clone(), Instant::now());
                }
                while !self.uploads.is_resident(&k) {
                    if e0.elapsed() > Duration::from_secs(40) {
                        return Err(format!("synchronous escalation: {k} not resident within 40 s").into());
                    }
                    let mut b = UploadBudget::new(Instant::now(), Duration::from_millis(15), 1 << 30, self.limits.chunk_bytes)?;
                    self.uploads.pump(&mut b)?;
                    let _ = device.poll(wgpu::PollType::Poll);
                }
                self.bind_resident(src, &wanted, frame)?;
                r.escalations += 1;
                self.events.push(json!({"frame":frame,"event":"synchronous_escalation","window":k,"total_s":e0.elapsed().as_secs_f64()}));
            }
        }
        r.missing = visible.iter().filter(|k| !self.bound.contains_key(*k)).count();
        self.track_missing(src, &visible, frame);
        // loadperf build 58: defer async `prewarm_buffers` spawn to Frame >= 2 so its D3D12
        // arena allocations do not contend with Frame 1 `env` (`light buffers` + `camp lights`).
        // (`prewarm_staging` already ran asynchronously in `Scene::new`.)
        if !self.prewarmed && (!prewarm_async_on() || frame >= 2) {
            if let Some(c) = src.prepared.values().find_map(|c| c.prepared.as_ref()) {
                // 900c replaced UploadQueue::prewarm with arena + staging prewarm (no budget cap here,
                // as the former call; the 878 host caps it with its DXGI budget room).
                // loadperf build 57: run arena + staging prewarm on a background worker so Frame 1
                // `evict_esc` does not stall (~463 ms) while concurrent uploads run lock-free.
                // D2R_PREWARM_ASYNC=0: synchronous on Frame 1, as before.
                if prewarm_async_on() {
                    let q = self.uploads.queue().clone();
                    let c = c.clone();
                    let copies = active_cap;
                    self.workers.spawner().spawn("prewarm-buffers".into(), move |_| {
                        let _ = q.prewarm_buffers(&[&c], copies, None);
                        let _ = q.prewarm_staging();
                        Ok(())
                    })?;
                    self.events.push(json!({"frame":frame,"event":"prewarm","async":true}));
                } else {
                    let buffers = self.uploads.queue().prewarm_buffers(&[c], active_cap, None)?;
                    let staging = self.uploads.queue().prewarm_staging()?;
                    self.events.push(json!({"frame":frame,"event":"prewarm","buffers":buffers,"staging_bytes":staging}));
                }
                self.prewarmed = true;
            }
        }
        // bug 2: a window whose preparation failed is counted covered (source.rs `failed`).
        r.onscreen_missing_keys = classes.iter().filter(|c| c.1 == Class::Visible && !self.bound.contains_key(&src.tiles[c.0].key) && !src.failed.contains(&src.tiles[c.0].key) && draw_test(&src.tiles[c.0].bounds)).map(|c| src.tiles[c.0].key.clone()).collect();
        r.onscreen_missing = r.onscreen_missing_keys.len();
        self.visible_missing_last = visible.iter().any(|k| !self.bound.contains_key(k) && !src.failed.contains(k));
        self.hole_last = r.onscreen_missing > 0;
        src.hole_last = self.hole_last;
        if (self.hole_last || self.visible_missing_last) && hole_fast_upload_on() && loading_flush_on() {
            self.uploads.queue().set_loading(true);
        }
        // arrow B6 (root GO): draw-test windows with terrain bound and a part pending
        // (models, grass, foliage; the bank_template P3 settled rule per part). Reported, no FAIL.
        r.onscreen_parts_missing = [0; 3];
        let mut standard = Vec::new(); // arcane-reveal (log only)
        for c in classes.iter().filter(|c| c.1 == Class::Visible && self.bound.contains_key(&src.tiles[c.0].key) && draw_test(&src.tiles[c.0].bounds)) {
            let parts = self.parts_pending(src, &src.tiles[c.0].key);
            if parts[0] && frame <= super::reveal_parts::FRAMES {
                standard.push((src.tiles[c.0].key.clone(), self.standard_stage(src, &src.tiles[c.0].key)));
            }
            for (n, p) in r.onscreen_parts_missing.iter_mut().zip(parts) {
                *n += p as usize;
            }
        }
        super::reveal_parts::pending(frame, standard);
        r.t_stream_ms = ms(start.elapsed());
        mark!(6);
        if self.prime_no_draw {
            self.settle()?;
            // Host duties of a frame without its passes (grass staging re-map, the
            // dropper's frame completion), then return.
            if let Some(gd) = &self.grass_dom {
                gd.grass_pool.after_submit();
            }
            let (fd, done) = (self.frames_done.clone(), frame);
            queue.on_submitted_work_done(move || {
                fd.fetch_max(done, Ordering::Release);
            });
            r.bound = self.bound.len();
            r.uploads_pending = self.uploads.pending_count();
            r.cpu_scene_ms = ms(start.elapsed());
            if let Some(b) = bench { b.finish(self, &[]); }
            if let (Some(t), Some(mut sample)) = (&self.bench_pass, pass_trace.or(grass_trace)) {
                sample.unavailable("scene", "prime_no_draw");
                t.submit(sample);
            }
            return Ok(r);
        }
        let t_stage = Instant::now();
        // loadperf build 11 (timing only): the parts of the `env` phase, printed when the phase took over 40 ms
        // (the first frame of a join: 110 to 140 ms).
        if src.first_frame { println!("906 primeline t {:.0} frame {frame}: env phase begins", crate::world_limits::t_ms()); }
        let mut envsplit: [(&'static str, f64); 10] = [("", 0.0); 10];
        let mut envsplit_len = 0usize;
        let mut envlap = Instant::now();
        macro_rules! envlap {
            ($n:expr) => {
                if envsplit_len < envsplit.len() {
                    envsplit[envsplit_len] = ($n, ms(envlap.elapsed()));
                    envsplit_len += 1;
                }
                envlap = Instant::now();
            };
        }
        if let Some(c) = self.cows.as_mut() {
            // The monster preskin jobs run on the pool while this phase stages the rest.
            let trace_start = Instant::now();
            c.set_view(&f.view, &f.projection); // Monsters outside this view are not staged
            c.post();
            crate::frame_trace::add_since(crate::frame_trace::Slot::PreskinPostNs, trace_start);
        }
        // Stage: environment, light grid, terrain banks, model banks.
        let current: Vec<Window> = visible.iter().filter_map(|k| src.prepared.get(k).map(|c| c.window.clone())).collect();
        let mut coverage = t::TerrainCoverage::new(frame, current.clone());
        let model_current: Vec<Window> = current
            .iter()
            .filter(|w| src.prepared.get(&w.key).and_then(|c| c.standard.as_ref()).map_or(true, |s| s.as_ref().map_or(false, |f| !f.models.is_empty())))
            .cloned()
            .collect();
        let mut model_coverage = sm::StandardCoverage::new(frame, model_current);
        self.ring.begin_frame(frame);
        // 886 environment, 896 atmosphere and the 901 unit light follow the camera
        // focus (ground point of the view; the 878 host uses the player focus).
        let eye = eye_of(&f.view);
        let focus_xz = [focus[0], focus[2]];
        if self.clock_base.is_none() {
            self.reset_env_clock(); // Held scene clock
        }
        envlap!("monsters, coverage");
        super::vis_event::before_update(&mut self.env, self.clock_base.map(|_| clock)); // --vis-event start and test plan (scene clock)
        self.env.set_focus_y(self.unit_at.map(|u| u[1])); // VisualDataBox test at the hero's height
        self.env.update(focus_xz, frame, self.world_dt)?;
        if let Ok(lut) = self.env.grading_lut() {
            if let Err(e) = self.display.sync_grading_lut(&queue, &self.args.root, &lut) {
                self.refusals.refuse("display_grading_lut", &lut, frame, &e);
            }
        }
        if let Ok(bloom) = self.env.bloom_fields() {
            if let Err(e) = self.display.sync_bloom(&queue, bloom) {
                self.refusals.refuse("display_bloom", "bloom", frame, &e);
            }
        }
        envlap!("env update");
        // house-roof-hide HOOK + Batch 16A systemic wall transparency, floor models, model bounds & data events:
        for l in self.roof.frame(&src.rows, &self.env.inside_target_ids(), self.unit_at.unwrap_or(focus), eye, self.world_dt as f32, &mut self.bound_models, &mut self.bound_casters, &mut self.bound_alpha) {
            println!("{l}");
        }
        #[cfg(feature = "map-scene")]
        for (k, hidden) in self.roof.hidden_foliage() {
            if let Some(w) = self.bound_foliage.get_mut(k) {
                w.gpu.set_hidden(&hidden);
                let ready = self.bound_models.get(k).is_some_and(|m| m.ghost_ready());
                w.gpu.set_ghost(&queue, if ready { self.roof.foliage_ghost(k) } else { Default::default() });
            }
        }
        // The Terror Zone look (Desecrated fading in or held) stands for "this level is terrorized" (music).
        #[cfg(feature = "map-audio")]
        d2r_audio::music::set_terror_zone(self.env.vis_event.state.active_event() == Some(d2r_map::vis_event::VisEvent::Desecrated));
        self.update_env_objects();
        // The EnvEffect objects' modes drive their object mode loops (bonfire brazier loop in modes 1 / 2).
        for (class, _, _) in super::campfire::ENV_EFFECT_OBJECTS {
            if let Some(m) = self.env_objects.mode(class) {
                #[cfg(feature = "map-audio")]
                crate::world_host::scene_hooks::object_mode(class, m); // world step 5c HOOK (viewer: audio)
                crate::world_host::scene_hooks::hostless_object_mode(class, m);
            }
        }
        let (atmosphere_fog, atmosphere_exposure, _atmosphere_weights) = self.atmo_env.update(&self.env, focus_xz, self.world_dt)?;
        self.atmosphere.update(&queue, &f.view, &f.projection, &atmosphere_fog, atmosphere_exposure, clock)?;
        envlap!("env objects, atmosphere");
        if atmosphere_fog.volumetric() {
            // B10b site 10: drawn without the volumetric term (UNRESOLVED), counted.
            self.refusals.refuse("atmosphere_volumetric", "fog", frame, &format!("blended fogDensity {} > 0: drawn WITHOUT the volumetric term (volumetric passes not hosted; UNRESOLVED)", atmosphere_fog.fog_density));
        }
        // With a player (--play) the unit light stays on the player in free fly too
        // (RESEARCH: the light is the player unit's); without one, at the camera focus.
        let unit_at = self.unit_at.unwrap_or(focus);
        self.sanctuary.frame(&mut self.p_streamer, mp::cast::clock(now), self.unit_at,
            super::generated::plan_levels(), &src.floor);
        envlap!("sanctuary");
        self.light_sources.unit = self.args.unit_light.then(|| crate::map_lights::player_unit_light(unit_at));
        if let (Some(g), Some(p)) = (self.generated.as_ref(), self.args.generated_pieces.as_ref()) {
            // A placement plan's piece 0 is the whole act assembly (every level preset).
            let floor_pieces = super::floor_physics::floor_pieces(g.scene.resident_pieces(), p.area.is_some() && p.hybrid.is_none());
            super::floor_physics::sync(&self.args.root, &floor_pieces, &p.assembly, &mut src.floor); // Bridge decks (D2R_FLOOR_PHYSICS=0: off)
        }
        envlap!("floor physics");
        static PRIORITY_LIGHT_SCHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let use_priority_sched = self.frontend.is_none()
            && *PRIORITY_LIGHT_SCHED.get_or_init(|| {
                std::env::var("D2R_LIGHT_PRIORITY_SCHED").map_or(true, |v| v.trim() != "0")
            });
        if let (Some(g), Some(src)) = (self.generated.as_ref(), self.args.generated_pieces.as_ref()) {
            let defer_camp_admit = use_priority_sched || super::camp::visible_cull_enabled();
            if self.camp.sync_with_scheduling(&g.scene.resident_pieces(), &*src.assembly, &mut self.light_sources, defer_camp_admit) {
                crate::spot_lights::sync(&g.scene.resident_pieces(), &*src.assembly, self.camp.anchor, &mut self.light_sources);
                self.receipt["camp"] = self.camp.receipt();
            }
            // HD map AudioEmitterComponents of the resident pieces (D2R_AUDIO_EMITTERS=0: off).
            #[cfg(feature = "map-audio")]
            if let Some(anchor) = self.emitter_anchor {
                crate::world_host::scene_hooks::emitters(&g.scene.resident_pieces(), &*src.assembly, anchor); // world step 5c HOOK (viewer: audio)
            }
            // A scene without a host table (the connected client) hands them to
            // its registered sound (D2R_HOST_EMITTERS=0: off there).
            if let Some(anchor) = self.emitter_anchor {
                crate::world_host::scene_hooks::hostless_emitters(&g.scene.resident_pieces(), &*src.assembly, anchor);
            }
        }
        envlap!("camp lights, emitters");
        // Sync placements before lights so the first visible sample and its light share a birth time.
        // Reuse cached `resident_keys` instead of re-parsing every bound key string
        // into a fresh `BTreeSet` every frame (`D2R_ENV_SCRATCH=0`: legacy per-frame rebuild).
        static ENV_SCRATCH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let env_scratch = *ENV_SCRATCH.get_or_init(|| std::env::var("D2R_ENV_SCRATCH").map_or(true, |v| v.trim() != "0"));
        let resident_fallback: Option<BTreeSet<d2r_map::map_vfx::WindowKey>> = (!env_scratch)
            .then(|| self.bound.keys().filter_map(|k| d2r_map::map_vfx::parse_window(k).ok()).collect());
        let resident: &BTreeSet<d2r_map::map_vfx::WindowKey> = resident_fallback.as_ref().unwrap_or(&self.resident_keys);
        let mut sync_stats = mp::ParticleFrameStats::default();
        let trace_start = Instant::now();
        self.p_streamer.sync(resident, now, &mut sync_stats);
        crate::frame_trace::add_since(crate::frame_trace::Slot::ParticleSyncNs, trace_start);
        envlap!("particle sync");
        let view_clip = d2r_animation::multiply(&f.view, &f.projection);
        if use_priority_sched {
            let mut candidates: Vec<crate::map_lights::WorldPointLight> = Vec::with_capacity(96);
            self.camp.collect_visible_candidates(&f.view, &f.projection, &mut candidates);
            let mut scratch = crate::map_lights::MapLightSources::default();
            if self.camp.fire_lights_enabled() {
                // Particle Light layers of the camp fires (torches, bonfire, waypoint).
                if let (Some(n), Ok(iv)) = (&mut self.p_streamer.native, mp::inverse(&f.view)) {
                    n.set_eye([iv[12], iv[13], iv[14]]);
                    n.set_view(f.view);
                }
                self.camp.fire_lights_culled(&mut self.p_streamer, &mut scratch, now, Some(&view_clip));
                candidates.append(&mut scratch.points);
            }
            let camp_on = self.camp.fire_lights_enabled();
            super::object_fx::object_lights_culled(&mut self.p_streamer, &mut scratch, now, camp_on, Some(&view_clip));
            candidates.append(&mut scratch.points);
            if let Some(o) = self.objects.as_ref() {
                o.collect_object_lights(&mut scratch);
                candidates.append(&mut scratch.points);
            }
            let warp_focus = self.unit_at.unwrap_or(focus);
            super::warp_light::lights(&mut scratch, warp_focus, &|x, z| src.floor.unit_height(x, z), crate::object_pick::actors::door_anim::now());
            candidates.append(&mut scratch.points);
            if let Some(w) = self.weapons.as_mut() {
                w.holy_shield_core(&mut self.p_streamer, &f.view, mp::cast::clock(now));
            }
            if let Some(o) = self.others.as_mut() {
                o.update_holy_shields(&mut self.p_streamer);
                o.holy_shield_cores(&mut self.p_streamer, &f.view, mp::cast::clock(now));
            }
            if crate::map_particle_lights::cast_lights_enabled() {
                crate::map_particle_lights::cast_lights(self.p_streamer.casts.iter().filter_map(|c| c.light_input()), &mut scratch, frame);
                candidates.append(&mut scratch.points);
            }
            let evicted = self.light_sources.schedule_frame_lights(
                candidates,
                unit_at,
                crate::map_lights::T8_BYTES,
                crate::map_lights::vfx_lighting_quality(),
            );
            if (frame == 1 || frame % 120 == 0) && evicted > 0 {
                println!(
                    "906 dynamic light pool: {} active point lights (evicted {} lower-priority overflow lights)",
                    self.light_sources.points.len(),
                    evicted
                );
            }
            if crate::map_particle_lights::cast_lights_enabled() {
                crate::classfx::cast_light_receipt(&self.light_sources, frame); // Sweep receipt only
            }
        } else {
            self.camp.river_visible_lights(&mut self.light_sources, &f.view, &f.projection, frame); // RF6 scoped adapter
            if self.camp.fire_lights_enabled() {
                // Particle Light layers of the camp fires (torches, bonfire, waypoint).
                if let (Some(n), Ok(iv)) = (&mut self.p_streamer.native, mp::inverse(&f.view)) {
                    n.set_eye([iv[12], iv[13], iv[14]]);
                    n.set_view(f.view);
                }
                self.camp.fire_lights_culled(&mut self.p_streamer, &mut self.light_sources, now, Some(&view_clip));
            }
            // The GeometryLight layers of the server-object effects (shrines, object fires)
            // and authored PointLightDefinitionComponents on live unbound server objects (e.g. Horadric Malus).
            let camp_on = self.camp.fire_lights_enabled();
            super::object_fx::object_lights_culled(&mut self.p_streamer, &mut self.light_sources, now, camp_on, Some(&view_clip));
            if let Some(o) = self.objects.as_ref() {
                o.collect_object_lights(&mut self.light_sources);
            }
            // The hovered warp's room-tile light (`warp_light`).
            let warp_focus = self.unit_at.unwrap_or(focus);
            super::warp_light::lights(&mut self.light_sources, warp_focus, &|x, z| src.floor.unit_height(x, z), crate::object_pick::actors::door_anim::now());
            if let Some(w) = self.weapons.as_mut() {
                w.holy_shield_core(&mut self.p_streamer, &f.view, mp::cast::clock(now));
            }
            if let Some(o) = self.others.as_mut() {
                o.update_holy_shields(&mut self.p_streamer);
                o.holy_shield_cores(&mut self.p_streamer, &f.view, mp::cast::clock(now));
            }
            if crate::map_particle_lights::cast_lights_enabled() {
                // Particle Light layers of the shown skill casts (cast), as of the
                // last cast select.
                crate::map_particle_lights::cast_lights(self.p_streamer.casts.iter().filter_map(|c| c.light_input()), &mut self.light_sources, frame);
                crate::classfx::cast_light_receipt(&self.light_sources, frame); // Sweep receipt only
            }
        }
        envlap!("fire and cast lights");
        let mut drawn: Vec<(String, u32)> = vec![];
        let mut light: Option<sh::FrameLight> = None;
        let mut secondary_shadow_frame = None;
        let mut slice1_fit: Option<crate::map_actor_shadow::secondary_shadow::Fit> = None;
        let mut shadow_receiver_banks = Vec::new();
        let mut contact_readback = None;
        // light1124 (B10): the slice is fitted once per frame, at the first drawn window.
        let mut shadow_fit: Option<Result<(), String>> = None;
        // Each drawn window's environment bank (`env.bank(original, f)`, before the
        // receiver patch) is built once per frame and reused by grass, PPR and particles (the same
        // pure function of the same inputs: identical bytes, one 43 KB setter run instead of up to four).
        let mut frame_banks: BTreeMap<String, Arc<Vec<u8>>> = BTreeMap::new();
        let select_early = crate::timeline::particle_overlap() && self.castbg.is_none() && early_select() && !super::submit::ab_off("early", frame);
        let skulls = if self.skull_cores.is_some() { self.p_streamer.skulls.clone() } else { vec![] };
        let chain = select_early && early_particles::on(crate::frame_trace::frame_epoch());
        if let Some(ps) = self.p_streamer.as_mut() {
            self.rock_ahead.request(&self.args.root, ps, frame);
        }
        let has_live_ground_aura = crate::classfx::paladin_aura::connected_depth_on()
            && self.p_streamer.casts.iter().any(|c| c.is_live_ground_aura());
        static HAMMER_SKIP_WAIT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let hammer_skip_wait = *HAMMER_SKIP_WAIT.get_or_init(|| std::env::var("D2R_HAMMER_SKIP_WAIT").map_or(true, |v| v.trim() != "0"));
        let need_hammer_recv = !hammer_skip_wait
            || self.p_streamer.casts.iter().any(mp::cast::CastFx::has_hammer_body112)
            || mp::stencil_mesh::has_live(&self.p_streamer, &self.args.root);
        let dominant_profile = (select_early || crate::timeline::particle_overlap())
            .then(|| mp::vis::on().then(|| self.env.dominant_profile()).flatten())
            .flatten();
        let indoor_roof_fade = if super::weather_mask::on() { self.env.indoor_roof_fade() } else { 0.0 };
        let (mut pending_hammer_rx, mut pending_go_tx, mut pending_enc_tx) = (None, None, None);
        let mut select_only_active = false;
        if chain {
            let inputs = early_particles::SelectInputs {
                dominant_profile: dominant_profile.clone(),
                indoor_roof_fade,
                root: self.args.root.clone(),
                f: f.clone(),
                now,
                atmosphere_exposure,
                unit_at: self.unit_at,
                sync_stats: sync_stats.clone(),
                device: device.clone(),
                queue: queue.clone(),
                frame_seq,
                frame,
            };
            let (hammer_rx, go_tx, enc_tx) = self.particle_worker.start_chained(&mut self.p_streamer, inputs)?;
            pending_hammer_rx = need_hammer_recv.then_some(hammer_rx);
            pending_go_tx = Some(go_tx);
            pending_enc_tx = Some(enc_tx);
        } else if select_early {
            let inputs = early_particles::SelectInputs {
                dominant_profile: dominant_profile.clone(),
                indoor_roof_fade,
                root: self.args.root.clone(),
                f: f.clone(),
                now,
                atmosphere_exposure,
                unit_at: self.unit_at,
                sync_stats: sync_stats.clone(),
                device: device.clone(),
                queue: queue.clone(),
                frame_seq,
                frame,
            };
            self.particle_worker.start_select_only(&mut self.p_streamer, inputs)?;
            select_only_active = true;
        }
        envlap!("particle worker start");
        // The world spot maps and receiver rows of this frame; the casting spots enter the grid.
        if let Some(mut ws) = self.world_spot.take() {
            if self.frontend.is_some() || self.light_sources.active_spot_piece.is_some() {
                ws.clear_pending();
                self.light_sources.world_casters.clear();
                self.world_spot = Some(ws);
            } else {
                match ws.prepare_frame(&self.dev, &mut self.light_sources, &self.bound_models, &self.caster_bounds, &f.view) {
                    Ok(()) => self.world_spot = Some(ws),
                    Err(e) => {
                        println!("1211 world spot shadow pass STOPPED ({e}): the casting spots leave the grid");
                        self.light_sources.world_casters.clear();
                    }
                }
            }
        }
        let grid = self.light_sources.pack(&f.view)?;
        if let Some(d) = &mut self.decals { d.collect(mp::cast::clock(now), f, &unjittered_projection); }
        // Preset DecalDefinitionComponent decals (D2R_PRESET_DECALS=0 off).
        if let (Some(d), Some(g)) = (&mut self.decals, &self.generated)
            && !crate::grass_probe::on("nodecals")
        {
            let presets: Vec<_> = g.scene.decal_lists().collect();
            d.collect_preset_lists(&presets, f, &unjittered_projection);
        }
        envlap!("light pack, decals");
        let mut decal_grid = None;
        #[cfg(feature = "map-scene")]
        if let Some(fs) = &self.foliage_shared {
            fs.check_light_grid(&grid.count, &grid.grid, &grid.data)?;
        }
        let decals_pending = self.decals.as_ref().is_some_and(|d| d.has_pending_records());
        let model_plan = self.model_decals.as_mut().map(|m| crate::model_decals::plan_base_upload(&mut m.dirty, decals_pending));
        let mut model_base_written = false;
        if crate::map_lights::tiles() {
            // The scene passes and the lit particles read per-tile lists
            // (CB10[13].zw = 32, 20 from the setter); D2R_PARTICLE_TILES=0 keeps the particles' one cell.
            let planes = super::submit::tile_planes() && !super::submit::ab_off("planes", frame);
            let data = (self.light_bytes.as_deref() != Some(&grid)).then_some(grid.data.as_slice());
            let mut sets = Vec::with_capacity(5);
            crate::map_lights::push_unique_light_set(&mut sets, self.pipeline.lights.each_ref(), false);
            crate::map_lights::push_unique_light_set(&mut sets, self.standard_pipeline.lights.each_ref(), false);
            if let (Some(m), Some(crate::model_decals::BaseUploadPlan::Upload { fresh })) = (&self.model_decals, model_plan) {
                crate::map_lights::push_unique_light_set(&mut sets, m.grid.each_ref(), fresh);
            }
            if let Some(gd) = &self.grass_dom {
                crate::map_lights::push_unique_light_set(&mut sets, gd.draw.light_buffers(), false);
            }
            if super::submit::particle_tiles()
                && let Some((bufs, fresh)) = self.p_gpu.light_buffers()
            {
                crate::map_lights::push_unique_light_set(&mut sets, bufs, fresh);
            }
            if crate::map_lights::light_tile_scratch_on() {
                let mut next = self.light_tiles_next.take().unwrap_or_else(crate::map_lights::TiledLights::empty);
                crate::map_lights::tile_into(&grid, &self.light_sources.points, &f.view, &unjittered_projection, [f.width, f.height], planes, &mut self.light_tile_scratch, &mut next)?;
                if crate::map_lights::light_tile_batch_on() {
                    let old = self.light_tiles.as_ref();
                    let diff = crate::map_lights::diff_tiled(&next, old);
                    let changed = data.is_some() || !diff.is_empty();
                    if changed || sets.iter().any(|s| s.1) {
                        let mut fresh_diff: Option<crate::map_lights::TileDiff> = None;
                        for (s, fresh) in sets {
                            if !(changed || fresh) {
                                continue;
                            }
                            if self.model_decals.as_ref().is_some_and(|m| m.grid.each_ref() == s) {
                                model_base_written = true;
                            }
                            let [rows, bytes] = if fresh {
                                let fd = fresh_diff.get_or_insert_with(|| crate::map_lights::diff_tiled(&next, None));
                                crate::map_lights::write_tiled_with_diff(&queue, s, &next, fd, Some(grid.data.as_slice()))?
                            } else {
                                crate::map_lights::write_tiled_with_diff(&queue, s, &next, &diff, data)?
                            };
                            self.light_tile_writes[1] += rows as u64;
                            self.light_tile_writes[2] += bytes as u64;
                        }
                        self.light_tile_writes[0] += 1;
                        let prev = self.light_tiles.replace(next);
                        self.light_tiles_next = prev;
                    } else {
                        self.light_tiles_next = Some(next);
                    }
                } else {
                    let changed = data.is_some() || self.light_tiles.as_ref().is_none_or(|old| !old.eq_used(&next));
                    if changed || sets.iter().any(|s| s.1) {
                        let old = self.light_tiles.as_ref();
                        for (s, fresh) in sets {
                            if !(changed || fresh) {
                                continue;
                            }
                            if self.model_decals.as_ref().is_some_and(|m| m.grid.each_ref() == s) {
                                model_base_written = true;
                            }
                            let (old, data) = if fresh { (None, Some(grid.data.as_slice())) } else { (old, data) };
                            let [rows, bytes] = crate::map_lights::write_tiled(&queue, s, &next, old, data)?;
                            self.light_tile_writes[1] += rows as u64;
                            self.light_tile_writes[2] += bytes as u64;
                        }
                        self.light_tile_writes[0] += 1;
                        let prev = self.light_tiles.replace(next);
                        self.light_tiles_next = prev;
                    } else {
                        self.light_tiles_next = Some(next);
                    }
                }
            } else {
                let tiled = crate::map_lights::tile_lights(&grid, &self.light_sources.points, &f.view, &unjittered_projection, [f.width, f.height], planes)?;
                let changed = data.is_some() || self.light_tiles.as_ref() != Some(&tiled);
                if changed || sets.iter().any(|s| s.1) {
                    let old = self.light_tiles.as_ref();
                    for (s, fresh) in sets {
                        if !(changed || fresh) {
                            continue;
                        }
                        if self.model_decals.as_ref().is_some_and(|m| m.grid.each_ref() == s) {
                            model_base_written = true;
                        }
                        // A consumer's first frame takes every row and the records, whatever the others hold.
                        let (old, data) = if fresh { (None, Some(grid.data.as_slice())) } else { (old, data) };
                        let [rows, bytes] = crate::map_lights::write_tiled(&queue, s, &tiled, old, data)?;
                        self.light_tile_writes[1] += rows as u64;
                        self.light_tile_writes[2] += bytes as u64;
                    }
                    self.light_tile_writes[0] += 1;
                    self.light_tiles = Some(tiled);
                }
            }
            self.light_points += 1;
            if let Some(t) = self.light_tiles.as_ref().filter(|_| self.light_points == 1 || self.light_points % 100 == 0) {
                let [frames, rows, bytes] = std::mem::take(&mut self.light_tile_writes);
                println!("perf TILES frame {}: {} point lights, at most {} in a tile, {:.2} per tile on average (one cell: {} for every pixel); since the last line: {frames} frames wrote lights, {rows} changed tile rows, {bytes} list bytes (all consumers)", self.light_points, grid.points(), t.max_points, t.sum_points as f32 / crate::map_lights::TILE_COUNT as f32, grid.points());
            }
            if data.is_some() || self.light_bytes.is_none() {
                self.light_bytes = Some(Arc::new(grid));
            }
        } else {
            let changed = self.light_bytes.as_deref() != Some(&grid);
            let mut sets = Vec::with_capacity(4);
            crate::map_lights::push_unique_light_set(&mut sets, self.pipeline.lights.each_ref(), false);
            crate::map_lights::push_unique_light_set(&mut sets, self.standard_pipeline.lights.each_ref(), false);
            if let (Some(m), Some(crate::model_decals::BaseUploadPlan::Upload { fresh })) = (&self.model_decals, model_plan) {
                crate::map_lights::push_unique_light_set(&mut sets, m.grid.each_ref(), fresh);
            }
            if let Some(gd) = &self.grass_dom {
                crate::map_lights::push_unique_light_set(&mut sets, gd.draw.light_buffers(), false);
            }
            for (s, fresh) in sets {
                if !(changed || fresh) {
                    continue;
                }
                if self.model_decals.as_ref().is_some_and(|m| m.grid.each_ref() == s) {
                    model_base_written = true;
                }
                t::write_light_buffers(&queue, &[s[0].clone(), s[1].clone(), s[2].clone()], &grid.count, &grid.grid, &grid.data)?;
            }
            if changed {
                self.light_bytes = Some(Arc::new(grid));
            }
        }
        if model_base_written && let Some(d) = &mut self.decals {
            d.invalidate_grid_cache();
        }
        envlap!("light buffers");
        let envsplit_slice = &envsplit[..envsplit_len];
        if envsplit_slice.iter().map(|p| p.1).sum::<f64>() > 40.0 {
            let parts: Vec<String> = envsplit_slice.iter().filter(|p| p.1 >= 1.0).map(|(n, v)| format!("{n} {v:.0}")).collect();
            eprintln!("906 envsplit frame {frame}: env phase parts over 1 ms: {}", parts.join(", "));
        }
        mark!(7);
        let trace_start = Instant::now();
        // The hidden Chaos capture keeps its original specular response under
        // the orbit camera. This anchor exists only in a Bestiary child scene.
        // world step 5c HOOK (viewer: bestiary_stage::reflection_anchor + bestiary_stone::floor_specular_light;
        // the key light is read only with an anchor, as before).
        let stage_specular = crate::world_host::scene_hooks::stage_specular(&|| self.env.key_world().ok(), f);
        // The draw-test windows are
        // drawn nearest-first from the eye's ground point; a ring overflow drops the farthest
        // (counted), never the ground under the camera. Before, the first 8 by key string drew.
        if let Some(avatars) = self.player_actor.as_mut() {
            let river = self.args.generated_pieces.as_ref().and_then(|p| p.area) == Some((3, 107));
            avatars.active_actor_mut().configure_river_shadow(river);
        }
        // Batch 16A (drharro, act2-sewers-walls-black-and-popping): test overhanging preset model bounds
        // alongside terrain window bounds so 120x110 HD dungeon rooms (e.g. Act II Sewers) never pop black when their
        // owner corner window leaves the camera footprint while walls/pillars remain on screen.
        // L18map: `D2R_WINDOW_MODEL_BOUNDS=0` restores the bare window test (before/after captures).
        // L18map (stony-field-mountain-walls): the DetailNormal / StandardBlend placements (cliffs, mountain
        // walls, adobe walls) are not bankDraws, so their owner window is widened by their placed mesh extent too
        // (`D2R_FORWARD_OWNER_BOUNDS=0` off).
        let model_bounds_on = super::roof_fade::model_bounds_on();
        let forward_owner = crate::forward_bounds::on().then(|| self.world_extra.owner_bounds());
        let effective_bounds = |k: &str, w: &t::TerrainWindow| -> [f32; 4] {
            let mut b = w.bounds;
            if model_bounds_on && let Some(mb) = self.bound_models.get(k).and_then(|m| m.model_bounds()) {
                b = [b[0].min(mb[0]), b[1].min(mb[1]), b[2].max(mb[2]), b[3].max(mb[3])];
            }
            if let Some(fb) = forward_owner.and_then(|o| o.get(k)) {
                b = crate::forward_bounds::union(b, *fb);
            }
            b
        };
        let order = terrain_draw_order([eye[0], eye[2]], self.bound.iter().filter(|(k, w)| draw_test(&effective_bounds(k, w))).map(|(k, w)| (k.as_str(), w.bounds)), self.ring.capacity() as usize);
        r.terrain_skipped_keys = order.skipped.iter().map(|k| k.to_string()).collect();
        if !order.skipped.is_empty() && !self.terrain_ring_overflow_logged {
            self.terrain_ring_overflow_logged = true;
            println!("906 terrainring: frame {frame}: {} draw-test terrain windows exceed the bank ring ({} per frame); the farthest are not drawn: {:?} (reported once; FrameStats terrain_skipped_keys)", order.drawn.len() + order.skipped.len(), self.ring.capacity(), order.skipped);
        }
        // Share identical or same-tail terrain environment banks across drawn terrain
        // windows in the same frame (`D2R_TERRAIN_BANK_SHARE=0`: legacy per-window setter + ring copy).
        static TERRAIN_BANK_SHARE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let terrain_bank_share = *TERRAIN_BANK_SHARE.get_or_init(|| std::env::var("D2R_TERRAIN_BANK_SHARE").map_or(true, |v| v.trim() != "0"));
        let rf6_trace = std::env::var_os("D2R_RIVER_SHADOW_TRACE").is_some() && matches!(clock, 120 | 540 | 960);
        let mut shared_terrain: Option<(&[u8], Arc<Vec<u8>>, u32)> = None;
        for k in order.drawn {
            let Some((k, w)) = self.bound.get_key_value(k) else { continue };
            {
                w.check()?;
                if terrain_bank_share && !rf6_trace
                    && let Some((orig0, b0_arc, off0)) = &shared_terrain
                    && w.original_bank() == *orig0
                {
                    frame_banks.insert(k.clone(), Arc::clone(b0_arc));
                    drawn.push((k.clone(), *off0));
                    continue;
                }
                let mut bank = None;
                let mut b_arc_for_share = None;
                if self.args.shadows && shadow_fit.as_ref().map_or(true, |r| r.is_ok()) {
                    // 895: the key-light slice is fitted around the focus, as in the host.
                    let b = if terrain_bank_share
                        && let Some((orig0, b0_arc, _)) = &shared_terrain
                        && w.original_bank().len() == orig0.len()
                        && w.original_bank()[crate::shared_bank::ROOT..] == orig0[crate::shared_bank::ROOT..]
                    {
                        let r0 = crate::shared_bank::terrain_root0(w.original_bank(), b0_arc)?;
                        crate::shared_bank::full(b0_arc, &r0)
                    } else {
                        self.env.bank(w.original_bank(), f)?
                    };
                    let b_arc = Arc::new(b);
                    frame_banks.insert(k.clone(), Arc::clone(&b_arc));
                    if shadow_fit.is_none() {
                        // light1124 (B10) HYPOTHESIS host handling: an empty light volume (free fly
                        // looking above the horizon) or a per-frame fit error draws this frame
                        // through the shadows-off path (no shadow passes, terrain without the
                        // shadow term). The original fit is unguarded (sh::EMPTY_LIGHT_VOLUME).
                        shadow_fit = Some(match sh::FrameLight::try_from_bank_snapped(&b_arc, focus, &f.view, &unjittered_projection, sh::shadow_quality() /* D2R_SHADOW_QUALITY=1..4 and the live seam; default 3 */) {
                            Ok(Some(mut l)) => {
                                if !self.hide_avatar_dead && let Some(a) = self.player_actor.as_mut() {
                                    secondary_shadow_frame = a.active_actor_mut().fresh_secondary_frame(
                                        &device, &self.shadow_targets, frame, focus, &f.view, &unjittered_projection, self.args.shadows)?;
                                    if let Some(secondary) = &secondary_shadow_frame {
                                        l.slice1 = secondary.fit.slice.clone();
                                        let darkness = sh::character_darkness_from_bank(&b_arc)?;
                                        l.receiver = sh::ReceiverRows::new(&f.view, &l.slice0, &l.slice1, sh::shadow_quality(), darkness, 0.)?;
                                    }
                                }
                                // The frame's one slice-1 fit. Without the player's RF6
                                // frame (a class drawn by the other player path, a hidden avatar) the same six-ray fit of the same
                                // focus, so the monsters, NPCs and other players still cast. D2R_UNIT_CASTERS=0: player only.
                                slice1_fit = secondary_shadow_frame.as_ref().map(|s| s.fit.clone());
                                if slice1_fit.is_none() && crate::map_actor_shadow::unit_casters::on() {
                                    match crate::map_actor_shadow::secondary_shadow::unit_fit(&self.shadow_targets, focus, &f.view, &unjittered_projection) {
                                        Ok(fit) => {
                                            l.slice1 = fit.slice.clone();
                                            let darkness = sh::character_darkness_from_bank(&b_arc)?;
                                            l.receiver = sh::ReceiverRows::new(&f.view, &l.slice0, &l.slice1, sh::shadow_quality(), darkness, 0.)?;
                                            slice1_fit = Some(fit);
                                        }
                                        Err(e) => println!("906 unit casters pf: slice-1 fit refused this frame ({e})"),
                                    }
                                }
                                light = Some(l);
                                Ok(())
                            }
                            Ok(None) => Err(sh::EMPTY_LIGHT_VOLUME.to_string()),
                            Err(e) => Err(e.to_string()),
                        });
                    }
                    if light.is_some() {
                        bank = Some((*b_arc).clone());
                        b_arc_for_share = Some(b_arc);
                    }
                }
                let decals_active = *decal_grid.get_or_insert_with(|| self.decals.as_mut().is_some_and(|d|
                    d.stage(&device, &queue, light.as_ref().map(|_| &self.shadow_targets), self.light_bytes.as_deref().expect("uploaded light grid"),
                        &self.light_sources, f, &unjittered_projection, frame)));
                let off = match (bank, &light) {
                    (Some(mut b), Some(l)) => {
                        l.receiver.patch_terrain_bank(&mut b)?;
                        if decals_active { crate::map_decal_receiver::set_decal_flag(&mut b, crate::map_decal_receiver::bank_bit())?; }
                        if rf6_trace {
                            let mut receipt = shadow_trace::terrain_bank_receipt(k, w.bounds, &b);
                            let [cube, lut] = w.lit_images()?;
                            receipt["ibl_images"] = json!({"t34":cube.0,"t37":lut.0});
                            shadow_receiver_banks.push(receipt);
                        }
                        if let Some(specular) = &stage_specular {
                            specular(&mut b[..]); // world step 5c HOOK (viewer: bestiary_stone::preserve_specular_light)
                        }
                        let off = self.ring.stage(&b)?;
                        if let Some(trace) = &mut bench { trace.bank(off, &b); }
                        if terrain_bank_share && shared_terrain.is_none()
                            && let Some(b_arc) = b_arc_for_share
                        {
                            shared_terrain = Some((w.original_bank(), b_arc, off));
                        }
                        off
                    }
                    _ if decals_active || stage_specular.is_some() => {
                        let mut b = self.env.bank(w.original_bank(), f)?;
                        if decals_active { crate::map_decal_receiver::set_decal_flag(&mut b, crate::map_decal_receiver::bank_bit())?; }
                        if let Some(specular) = &stage_specular { specular(&mut b[..]); } // world step 5c HOOK (viewer: bestiary_stone::preserve_specular_light)
                        let off = self.ring.stage(&b)?;
                        if let Some(trace) = &mut bench { trace.bank(off, &b); }
                        off
                    }
                    _ => self.env.stage(w, f, &mut self.ring)?,
                };
                drawn.push((k.clone(), off));
            }
        }
        if let (Some(m), Some(plan)) = (self.model_decals.as_mut(), model_plan)
            && crate::model_decals::finish_decal_stage(&mut m.dirty, plan, decal_grid == Some(true))
            && let Some(base) = self.light_bytes.as_deref()
        {
            if crate::map_lights::tiles() {
                if let Some(tiled) = self.light_tiles.as_ref() {
                    let fd = crate::map_lights::diff_tiled(tiled, None);
                    let [rows, bytes] = crate::map_lights::write_tiled_with_diff(&queue, m.grid.each_ref(), tiled, &fd, Some(base.data.as_slice()))?;
                    self.light_tile_writes[1] += rows as u64;
                    self.light_tile_writes[2] += bytes as u64;
                }
            } else {
                t::write_light_buffers(&queue, &m.grid, &base.count, &base.grid, &base.data)?;
            }
            if let Some(d) = &mut self.decals {
                d.invalidate_grid_cache();
            }
        }
        let model_decals_active = decal_grid == Some(true) && self.model_decals.is_some()
            && !crate::grass_probe::on("nomodeldecals");
        match shadow_fit {
            Some(Err(why)) => {
                self.shadow_unfitted_frames += 1;
                if self.shadow_unfitted_since.is_none() {
                    self.shadow_unfitted_since = Some(frame);
                    println!("906 shadow: frame {frame}: key-light slice not fitted ({why}); frames drawn without the shadow term until it fits (light1124 host handling HYPOTHESIS; the original fit is unguarded and its gameplay camera never looks above the horizon)");
                }
            }
            Some(Ok(())) => {
                if let Some(since) = self.shadow_unfitted_since.take() {
                    println!("906 shadow: frame {frame}: key-light slice fitted again after {} frames without the shadow term (since frame {since}; {} in total)", frame.saturating_sub(since), self.shadow_unfitted_frames);
                }
            }
            None => {}
        }
        r.terrain_drawn_keys = drawn.iter().map(|(k, _)| k.clone()).collect();
        if let Some(tx) = pending_go_tx.take() {
            let (lit_images, first_bank, light_grid) = if self.p_gpu.lit() {
                if let Some((k, w)) = drawn.first().map(|(k, _)| (k, &self.bound[k])).or_else(|| self.bound.iter().next()) {
                    let images = if !self.p_lit_images { Some(w.lit_images()?) } else { None };
                    let bank = match frame_banks.get(k) {
                        Some(b) => Arc::clone(b),
                        None => Arc::new(self.env.bank(w.original_bank(), f)?),
                    };
                    (images, Some(bank), self.light_bytes.clone())
                } else {
                    (None, None, None)
                }
            } else {
                (None, None, None)
            };
            crate::timeline::ev("early_go", 0);
            if let Err(mpsc::SendError(go)) = tx.send(early_particles::UpdateGo {
                p_gpu: self.p_gpu.take(),
                p_lit_images: self.p_lit_images,
                lit_images,
                first_bank,
                light_grid,
            }) {
                self.p_gpu.put(go.p_gpu);
            }
        }
        self.ring.flush(&queue);
        crate::frame_trace::add_since(crate::frame_trace::Slot::StageTerrainNs, trace_start);
        let trace_start = Instant::now();
        self.ring_m.begin_frame(frame);
        let mut drawn_models: Vec<(String, Vec<u32>)> = vec![];
        // perf/bank_template (AUTHORED, root): root-0 audit of ONE drawn window per frame in
        // rotation; D2R_ROOT0_AUDIT=all audits every drawn window (former behaviour).
        let audit_all = sm::root0_audit_all();
        let model_windows = drawn.iter().filter(|(k, _)| self.bound_models.contains_key(k)).count();
        let audit_pick = if model_windows > 0 { (frame % model_windows as u64) as usize } else { 0 };
        let mut model_index = 0;
        let mut alpha_ghost_windows = Vec::new();
        let mut model_decal_windows = 0usize; // receives_decals
        let world_spot_on = self.world_spot.is_some();
        let mut std_bank_cache = sm::StandardFrameBankCache::default();
        for (k, _) in &drawn {
            if let Some(m) = self.bound_models.get_mut(k) {
                let audit = if audit_all || model_index == audit_pick { sm::ROOT0_AUDIT_PER_FRAME } else { 0 };
                model_index += 1;
                m.check()?;
                let env = &self.env;
                // A prop receiver window's banks carry the frame's shadow receiver rows (as the terrain).
                let receiver_rows = light.as_ref().map(|l| &l.receiver).filter(|_| crate::prop_receiver::is_prop_receiver(m.shadow_quality()));
                let world_spot_bank = world_spot_on && crate::prop_receiver::is_prop_receiver(m.shadow_quality());
                let decal_window = m.receives_decals();
                // Each draw's placement `model.lightMask` (from the window's caster rules,
                // the producer's `bankDraws`) gives its unit light and decal gate bits (D2R_MODEL_LIGHTMASK=0 off).
                let masks = sm::lightmask_on() && !crate::grass_probe::on("nolightmask");
                if masks && !m.masks_bound() && crate::model_decals::trace() {
                    let rules = self.caster_pipe.gate.rules(k).map(|r| r.into_owned()).unwrap_or_default();
                    let draws = m.draw_masks();
                    let mut census = BTreeMap::new();
                    for &(_, _, mask) in &draws {
                        *census.entry(mask).or_insert(0usize) += 1;
                    }
                    println!("1210 lightmask window {k}: rules {} draws {:?}", rules.len(), census);
                    // The draws without the unit light bit (mask & 2 == 0): source and the NDC of their AABB centre.
                    if let Some(bounds) = self.caster_bounds.get(k) {
                        for (i, (mesh, standard, mask)) in draws.into_iter().enumerate() {
                            let (Some(mask), Some(b)) = (mask, bounds.get(i)) else { continue };
                            if mask & 2 != 0 { continue; }
                            let c = std::array::from_fn(|a| (b[0][a] + b[1][a]) * 0.5);
                            let r = rules.get(mesh - 1);
                            println!("1210 no-unit-light draw window {k} mesh {mesh} std {standard} mask {mask} {} {} aabb {:?} ndc {:?}",
                                r.map_or("", |r| r.source.as_str()), r.map_or("", |r| r.part.as_str()), b,
                                crate::world_host::preset_decals::ndc(c, &f.view, &f.projection));
                        }
                    }
                }
                // The decal gate the PS reads (per-draw root 16 copy, PS CB2[20].x bit 16).
                m.set_roots16(&queue, crate::model_decals::bit(decal_window, model_decals_active), masks);
                if let Some(a) = self.bound_alpha.get_mut(k) {
                    a.write_ghost(&queue, |i| m.root16_row(i));
                }
                if decal_window && model_decals_active && crate::model_decals::trace() && self.model_decals_traced.insert(k.clone()) {
                    println!("1209 model decal window {k} frame {frame}: {}", m.decal_census(&["tent", "canvas", "rock", "cliff", "clf", "roof", "barracks"]));
                }
                // The draws of this window whose world AABB meets an accepted preset
                // decal box (decal receiver windows, once per window with boxes in view).
                if decal_window && model_decals_active && crate::model_decals::trace()
                    && let (Some(d), Some(bounds)) = (&self.decals, self.caster_bounds.get(k))
                    && !d.preset_boxes.is_empty() && self.model_decals_boxed.insert(k.clone())
                {
                    let rules = self.caster_pipe.gate.rules(k).map(|r| r.into_owned()).unwrap_or_default();
                    let mut hits = vec![];
                    let source = self.uploads.resident(k).map(|(_, s, _)| s.clone()); // render-followups 1210 surface test
                    let at_decals = self.bound_alpha.get(k).is_some_and(|a| a.decals());
                    for (i, (mesh, standard, mask)) in m.draw_masks().into_iter().enumerate() {
                        let Some(b) = bounds.get(i) else { continue };
                        let over: Vec<usize> = (0..d.preset_boxes.len()).filter(|&j| crate::world_host::preset_decals::overlaps(b, &d.preset_boxes[j].2)).collect();
                        let boxes: Vec<String> = over.iter().map(|&j| format!("{}#{}", d.preset_boxes[j].0, d.preset_boxes[j].1)).collect();
                        if !boxes.is_empty() {
                            let r = rules.get(mesh - 1);
                            // render-followups 1210: the exact triangle / decal-box test of each overlapping box.
                            let tris = source.as_ref().map(|s| crate::world_host::preset_decals::draw_triangles(s, m.facts(), i));
                            let surface: Vec<serde_json::Value> = over.iter().map(|&j| match (&tris, d.preset_worlds.get(j)) {
                                (Some(Ok(t)), Some(w)) => serde_json::to_value(crate::world_host::preset_decals::surface(w, t.iter().copied())).unwrap_or_default(),
                                (Some(Err(e)), _) => serde_json::json!({"error": e}),
                                _ => serde_json::Value::Null,
                            }).collect();
                            hits.push(serde_json::json!({"mesh": mesh, "standard": standard, "lightMask": mask, "atDecals": !standard && at_decals,
                                "source": r.map(|r| r.source.as_str()), "part": r.map(|r| r.part.as_str()), "entity": r.map(|r| r.entity.as_str()),
                                "aabb": b, "boxes": boxes, "surface": surface}));
                        }
                    }
                    // Space check: the nearest draw AABB (centre distance) to each box.
                    let near: Vec<String> = d.preset_boxes.iter().map(|(e, _, x)| {
                        let cx: [f32; 3] = std::array::from_fn(|a| (x[0][a] + x[1][a]) * 0.5);
                        let best = bounds.iter().map(|b| (0..3).map(|a| ((b[0][a] + b[1][a]) * 0.5 - cx[a]).powi(2)).sum::<f32>().sqrt())
                            .fold(f32::INFINITY, f32::min);
                        format!("{e} box {x:.1?} nearest draw centre {best:.1}")
                    }).collect();
                    println!("1210 decal box receivers window {k} frame {frame}: boxes {} hits {} near {:?}", d.preset_boxes.len(), serde_json::Value::Array(hits), near);
                }
                // Free-fly rotates the camera: refresh the rotation-dependent root 0 rows.
                // `window_rows` = false for the front-end DetailNormal instances. They bind through the
                // non-receiving Standard pipeline (`self.standard_pipeline`) and check the bank with the plain
                // Standard guards, so they take neither this window's receiver rows (filter mode = live quality)
                // nor its decal gate. Before, a receiver front-end window failed Character Select at
                // "Standard668 guard PS b10[31].3 = 0x0 (actual 0x3)".
                let bank_for = |b: &[u8], window_rows: bool| {
                    let mut rows = env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT)?;
                    if window_rows {
                        crate::prop_receiver::patch_bank(receiver_rows, &mut rows);
                        crate::model_decals::bank(decal_window, model_decals_active, &mut rows)?;
                    }
                    if self.bestiary_key_off {
                        // PS CB1[1].rgb: direct key colour. Retain position, intensity rows, other
                        // light buffers, material response and the original post-processing.
                        const KEY_RGB: usize = 15 * 1536 + 16;
                        rows[KEY_RGB..KEY_RGB + 12].fill(0);
                    }
                    crate::spot_shadow::window_bank(k, &mut rows); // CB10[48].zw of a spot receiver stage window
                    if world_spot_bank && window_rows {
                        crate::spot_shadow::write_spot_offsets(&mut rows); // World spot receivers
                    }
                    // Standard668 requires the original single-light bank. The
                    // preview reflection override is for the terrain pass.
                    Ok(rows)
                };
                let bank = |b: &[u8]| bank_for(b, true);
                if m.refresh_root0(&queue, f, &bank)? {
                    r.root0_refreshes += 1;
                }
                if let Some(detail) = self.frontend_detail.as_mut().filter(|d| d.key == *k)
                    && let Some(bound) = detail.bound.as_mut()
                {
                    bound.prepare(&queue, frame, &|b: &[u8]| bank_for(b, false), 1)?; // Plain Standard bank
                }
                let spot_offsets = world_spot_bank || crate::spot_shadow::is_receiver_window(k);
                let bank_variant = u64::from(receiver_rows.is_some())
                    | (u64::from(decal_window) << 1)
                    | (u64::from(decal_window && model_decals_active) << 2)
                    | (u64::from(spot_offsets) << 3)
                    | (u64::from(m.shadow_quality().map_or(0, |q| q + 1)) << 8);
                drawn_models.push((k.clone(), m.stage_frame_cached(&bank, &mut self.ring_m, audit, &mut std_bank_cache, bank_variant)?));
                // Copy current root 16 after light/decal composition, including
                // settling frames which have no fractional pass of their own.
                if self.roof.alpha_pending(k) && let Some(a) = self.bound_alpha.get(k) {
                    a.write_ghost(&queue, m);
                    if a.has_ghost() {
                        alpha_ghost_windows.push(drawn_models.len() - 1);
                    }
                }
                model_decal_windows += usize::from(decal_window);
            }
        }
        if model_decals_active && model_decal_windows > 0 && !self.model_decals_logged {
            self.model_decals_logged = true;
            println!("1209 model decals frame {frame}: bit 16 set on the banks of {model_decal_windows} decal receiver windows ({} decal records in the grid)",
                self.decals.as_ref().map_or(0, |d| d.records()));
        }
        self.world_extra.poll(&device, &queue, &self.standard_pipeline, &self.bound_models);
        if self.world_extra.detail.is_some() || self.world_extra.blend.is_some() {
            // L18map: a forward placement draws with its owner terrain window, also when that window has no bound
            // Standard models (a cliff-only window); `D2R_FORWARD_OWNER_BOUNDS=0` keeps the model-window keys.
            let drawn_keys: std::collections::BTreeSet<String> = if crate::forward_bounds::on() {
                drawn.iter().map(|(k, _)| k.clone()).collect()
            } else {
                drawn_models.iter().map(|(k, _)| k.clone()).collect()
            };
            let env = &self.env;
            let bestiary_off = self.bestiary_key_off;
            let bank = |b: &[u8]| {
                let mut rows = env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT)?;
                if bestiary_off {
                    const KEY_RGB: usize = 15 * 1536 + 16;
                    rows[KEY_RGB..KEY_RGB + 12].fill(0);
                }
                Ok(rows)
            };
            self.world_extra.prepare(&queue, frame, &drawn_keys, &bank, 1);
        }
        crate::frame_trace::add_since(crate::frame_trace::Slot::StageModelsNs, trace_start);
        let trace_start = Instant::now();
        if !self.hide_avatar_dead && let Some(a) = self.player_actor.as_mut() {
            // diablo player actor (bounded block): re-skin, bind to the owner window's donor bank, stage the frame bank.
            // The original player light inputs (mask 5, CB1 set 1, character adjustment).
            let env = &self.env;
            let bank = |b: &[u8]| crate::map_player::player_bank(env, b, f);
            // B10b sites 14/15/16: a failing actor stage (donor window gone, non-finite world or pose, pose
            // time outside the clip) refuses the actor for this frame (not drawn, one line per episode).
            // Defer player_actor's upload copy encoder to `self.finisher` like `connected_hero`
            // (`D2R_PLAYER_UPLOAD_PUSH=0`: synchronous submit in stage).
            static PLAYER_UPLOAD_PUSH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            a.active_actor_mut().upload_push = *PLAYER_UPLOAD_PUSH.get_or_init(|| std::env::var("D2R_PLAYER_UPLOAD_PUSH").map_or(true, |v| v.trim() != "0"));
            let staged_actor = match a.active_actor_mut().stage_owned_terrain(&device, &queue, &self.standard_pipeline, &mut self.ring_m, &bank, &self.bound_models, &self.bound, Some((&self.dev.owner, &self.args.root))) {
                Err(e) => {
                    self.refusals.refuse("player_actor", "player", frame, &e);
                    false
                }
                Ok(()) => true,
            };
            // loadperf Report 73: if `stage_owned_terrain` rebound the player caster mid-frame
            // (e.g., equip dress or donor change in Act IV River of Flame), resync
            // `secondary_shadow_frame` to the newly-bound generation & already-staged serial so
            // `record_fresh_secondary` never fails with `RF6 initialized same-generation setup`.
            if crate::map_actor_shadow::secondary_shadow::reinit_gen_on() {
                if !staged_actor {
                    secondary_shadow_frame = None;
                } else {
                    let live_gen = a.active_actor().fresh_secondary_generation();
                    let prev_gen = secondary_shadow_frame.as_ref().map(|p| p.generation);
                    if live_gen.is_some() && live_gen != prev_gen {
                        secondary_shadow_frame = a.active_actor_mut().fresh_secondary_resync_after_stage(
                            &device,
                            &self.shadow_targets,
                            frame,
                            focus,
                            &f.view,
                            &unjittered_projection,
                            self.args.shadows,
                        )?;
                    }
                }
            }
            if let Some(o) = self.others.as_mut() {
                // The avatar's armor parts with their items' colours (key 104).
                if let Err(e) = o.stage_avatar(a.active_actor(), staged_actor, &device, &queue, &self.ring_m, &bank) {
                    self.refusals.refuse("equip_avatar", "avatar colours", frame, &e);
                }
            }
            if let Some(w) = self.weapons.as_mut() {
                let unit_bank = |b: &[u8]| env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT); // rigid items: the Standard unit bank (as the cows), not the skinned player bank
                let ethereal = self.others.as_ref().and_then(|o| o.avatar_ethereal());
                w.stage(&device, &queue, &self.standard_pipeline, &unit_bank, &self.bound_models, &self.bound, a, ethereal); // Held items at the drawn pose (own ring)
                // One line each time the avatar's staged held codes or
                // their fade modes change (GPU run evidence of the fade through a confirmed weapon-set swap).
                static HELD: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
                let report = w.colour_report();
                let now = format!("staged {} ethereal {} bound {}", report["staged"], report["etherealStaged"], report["bound"]);
                if let Ok(mut last) = HELD.lock()
                    && *last != now
                {
                    println!("world avatar held (frame {frame}): {now}");
                    *last = now;
                }
            }
        }
        if let Some(observation) = &mut body {
            observation.attached_world = src.floor.fields.get("harrogath-arrival-platform").cloned();
        }
        let fallback_generation = body.as_ref().and_then(|_| self.connected_hero.bound_generation(body_owner));
        if let Some(actor) = self.connected_hero.actor_mut() {
            // In-run A/B blocks of the player palette-rows and pose-sharing cuts (timing only).
            crate::map_actor::set_ab(super::submit::ab_off("rows", frame), super::submit::ab_off("pose", frame), super::submit::ab_off("belt", frame));
            let env = &self.env;
            let bank_root = std::cell::Cell::new(None);
            let observe_root = body.is_some();
            let bank = |b: &[u8]| {
                let staged = crate::map_player::player_bank(env, b, f)?;
                if observe_root {
                    let world = sm::root0_world(&staged);
                    bank_root.set(Some([world[12], world[13], world[14]]));
                }
                Ok(staged)
            };
            actor.upload_push = true; // This host submits the copies (segment queue)
            if let Err(e) = actor.stage_owned_terrain(
                &device, &queue, &self.standard_pipeline, &mut self.ring_m, &bank,
                &self.bound_models, &self.bound, Some((&self.dev.owner, &self.args.root)),
            ) {
                self.refusals.refuse("connected_hero", "local hero", frame, &e);
            } else if let (Some(observation), Some(root), Some(generation)) = (&mut body, bank_root.get(), fallback_generation)
                && actor.staged_on_frame()
            {
                observation.stage_fallback(root, generation);
            }
        }
        if let Some(h) = self.frontend.as_mut() {
            // Front-end stage heroes and held items (own bank ring).
            let hair = (&*self.dev.owner, self.args.root.as_path());
            if let Err(e) = h.stage(&device, &queue, &self.standard_pipeline, &self.env, f, &self.bound_models, &self.bound, hair) {
                self.refusals.refuse("frontend", "front-end hero", frame, &e);
            }
        }
        if let Some(o) = self.others.as_mut() {
            // Other player units and their held items (own bank ring).
            o.supply_warm(&self.dev.owner, &self.args.root); // Off-thread hair/caster/skin warm
            let hair = (&*self.dev.owner, self.args.root.as_path());
            let scope = body.as_ref().and_then(|_| current_fitted(self.support_lease, &self.display.output));
            if let Err(e) = o.stage_with_fitted_body(&device, &queue, &self.standard_pipeline, &self.env, f, &self.bound_models, &self.bound, hair, scope) {
                self.refusals.refuse("others", "other player", frame, &e);
            }
        }
        crate::frame_trace::add_since(crate::frame_trace::Slot::StageActorNs, trace_start);
        let trace_start = Instant::now();
        let t_units = trace_start;
        if let Some((cores, frames, worlds)) = self.skull_cores.as_mut() {
            // One skull core per flying skull (pickup170 core world), staged like the player.
            let env = &self.env;
            let bank = |b: &[u8]| env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
            self.ahead_views.queue_once("skull core", || cores.texture_sets()); // Device-local skull core texture uploads
            frames.worlds(&skulls, &|m| cores.index(m), worlds); // This frame's list, copied before the select worker started
            if let Err(e) = cores.stage_terrain(&device, &queue, &self.standard_pipeline, &mut self.ring_m, &bank, &self.bound_models, &self.bound, worlds) {
                println!("906 skull core WITHHELD ({e})");
                self.skull_cores = None;
            }
        }
        {
            // Model missiles: shared models loaded on a worker, one instance per flight.
            let inst = crate::map_particles::castapi::modelmissile::worlds();
            self.model_missiles.update(&self.args.root, &self.ahead_views, &inst);
            let mp::model_ahead::MissileModels { models, worlds, .. } = &mut self.model_missiles;
            if let Err(e) = crate::map_actor::ModelInstances::stage_missiles(models, |m| {
                let env = &self.env;
                let bank = |b: &[u8]| env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
                m.stage_terrain(&device, &queue, &self.standard_pipeline, &mut self.ring_m, &bank, &self.bound_models, &self.bound, worlds)
            }) {
                println!("906 monfx model missiles WITHHELD ({e})");
            }
        }
        let trace_start = { crate::frame_trace::add_since(crate::frame_trace::Slot::UnitsSkullNs, trace_start); Instant::now() };
        if let Some(cm) = self.camp_models.as_mut() {
            // Static camp object models on their own bank ring (ring; D2R_CAMP_OWNRING=0 = ring_m).
            // Pass padded XZ envelope of drawn terrain windows so distant off-screen camp props are skipped.
            let mut cull_xz: Option<[f32; 4]> = None;
            for (k, _) in &drawn {
                if let Some(w) = self.bound.get(k) {
                    let b = w.bounds;
                    cull_xz = Some(match cull_xz {
                        Some([x0, z0, x1, z1]) => [x0.min(b[0]), z0.min(b[1]), x1.max(b[2]), z1.max(b[3])],
                        None => [b[0], b[1], b[2], b[3]],
                    });
                }
            }
            let cull_xz = cull_xz
                .map(|[x0, z0, x1, z1]| [x0 - 32., z0 - 32., x1 + 32., z1 + 32.])
                .or_else(|| empty_drawn_camera_cull_on().then(|| camera_fallback_cull_xz(focus_xz, 480.)));
            let env = &self.env;
            let bank = |b: &[u8]| env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
            if let Err(e) = cm.stage_culled_clip(&device, &queue, &self.standard_pipeline, &mut self.ring_m, &bank, &self.bound_models, &self.bound, frame, cull_xz, Some(&view_clip)) {
                println!("906 objects WITHHELD (model placement: {e})");
                self.camp_models = None;
            }
        }
        if let Some(o) = self.objects.as_mut() {
            // Unbound server objects on their own bank rings (never ring_m), after the camp models.
            let env = &self.env;
            let bank = |b: &[u8]| env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
            crate::world_frame::actors::WorldActors::stage(o, &crate::world_frame::actors::StageInputs { device: &device, queue: &queue, pipeline: &self.standard_pipeline, bank: &bank, windows: &self.bound_models, terrain: &self.bound, hair: None });
        }
        if let Some(g) = self.ground_item_actors.as_mut() {
            // Server ground items on their own bank rings (never ring_m).
            let env = &self.env;
            let bank = |b: &[u8]| env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
            crate::world_frame::actors::WorldActors::stage(g, &crate::world_frame::actors::StageInputs { device: &device, queue: &queue, pipeline: &self.standard_pipeline, bank: &bank, windows: &self.bound_models, terrain: &self.bound, hair: None });
        }
        let trace_start = { crate::frame_trace::add_since(crate::frame_trace::Slot::UnitsCampNs, trace_start); Instant::now() };
        {
            // Hydra heads, posed at the scene clock, staged like the camp models.
            let env = &self.env;
            let bank = |b: &[u8]| env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
            self.hydra_heads.stage(&device, &queue, &self.standard_pipeline, &mut self.ring_m, &bank, &self.bound_models, &self.bound, clock as f64 / 60., Some((&self.dev.owner, &self.args.root))); // Velocity owner
            // DiabPrison bone prisons on their own ring; removed far from the character.
            self.diab_prisons.stage(&device, &queue, &self.standard_pipeline, &bank, &self.bound_models, &self.bound, clock as f64 / 60., self.unit_at);
        }
        let trace_start = { crate::frame_trace::add_since(crate::frame_trace::Slot::UnitsHydraNs, trace_start); Instant::now() };
        if let Some(c) = self.cows.as_mut() {
            // Hell Bovines posed at their registry clip, staged like the Hydra heads.
            let env = &self.env;
            let bank = |b: &[u8]| env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
            let _h = d2r_assets::hitch::span("monster stage");
            c.upload_push = true; // This host submits the upload copies (segment queue)
            let ghost = self.assao.ao_view().map(|ao| crate::map_cows::ghostly::Frame {
                owner: &self.dev.owner, root: &self.args.root, ao, extent: [self.hdr.width(), self.hdr.height()],
            });
            c.stage_world(&device, &queue, &self.standard_pipeline, &bank, &self.bound_models, &self.bound,
                Some((&self.dev.owner, &self.args.root)), ghost.as_ref()); // own bank ring, not ring_m; fur as the player hair
        }
        let trace_start = { crate::frame_trace::add_since(crate::frame_trace::Slot::UnitsCowsNs, trace_start); Instant::now() };
        let mut selected_particles = if select_only_active {
            self.join_select_only()?
        } else {
            None
        };
        let _ = (&drawn_models, t_units, trace_start);
        let (hammer_bodies, stencil_samples): early_particles::EarlyBodies = if let Some(rx) = pending_hammer_rx.take() {
            rx.recv().unwrap_or_default()
        } else if chain {
            (Vec::new(), Vec::new())
        } else {
            if (self.p_streamer.casts.iter().any(mp::cast::CastFx::has_hammer_body112)
                || mp::stencil_mesh::has_live(&self.p_streamer, &self.args.root))
                && selected_particles.is_none()
            {
                selected_particles = Some(particles_select(&mut self.p_streamer, sync_stats.clone(), &self.env,
                    &self.args.root, f, now, self.unit_at));
            }
            (
                self.p_streamer.casts.iter().flat_map(mp::cast::CastFx::standard_bodies).collect(),
                mp::stencil_mesh::collect_samples(&self.p_streamer, &self.args.root),
            )
        };
        // The hammer body keeps its own model set; the other Standard bodies stage below.
        let (hammer_bodies, standard_body_instances): (Vec<_>, Vec<_>) = hammer_bodies.into_iter()
            .partition(|(path, _)| *path == crate::classfx::blessed_hammer::BODY_LOD0);
        self.models_ahead.poll(&self.args.root, &self.ahead_views);
        if let Some((path, _)) = hammer_bodies.first() && self.hammer_body112.is_none() {
            let loaded = self.models_ahead.take(path).unwrap_or_else(|| mp::model_ahead::load(&self.args.root, path));
            self.hammer_body112 = Some(loaded.map(|(models, ..)| models).inspect_err(|e| {
                println!("906 Blessed Hammer Standard body WITHHELD ({e})");
            }));
        }
        if let Some(Ok(models)) = self.hammer_body112.as_mut() {
            let worlds: Vec<_> = hammer_bodies.into_iter().filter_map(|(path, world)| models.index(path).map(|i| (i, world))).collect();
            let bank = |b: &[u8]| self.env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
            if let Err(e) = models.stage_terrain(&device, &queue, &self.standard_pipeline, &mut self.ring_m,
                &bank, &self.bound_models, &self.bound, &worlds)
            {
                self.refusals.refuse("hammer_body112", "Blessed Hammer", frame, &e);
            }
        }
        // Load each new model set once, then stage every loaded set (an empty list
        // clears it). druid-skills3: an animated body's key carries its pose variant (`standard_body::split_key`).
        let standard_body_instances: Vec<(&'static str, usize, [f32; 16])> = standard_body_instances.into_iter()
            .map(|(key, world)| {
                let (set, variant) = mp::standard_body::split_key(key);
                (set, variant, world)
            })
            .collect();
        self.vine_death_ahead.request(&self.args.root, standard_body_instances.iter().map(|&(set, _, _)| set));
        // Frame-thread wall time. The first stage can upload and bind, later poses can bind too.
        let trace = crate::frame_trace::csv_enabled();
        let cached = self.standard_bodies.len();
        for (path, _, _) in &standard_body_instances {
            if !self.standard_bodies.iter().any(|(p, _)| p == path) {
                let ahead = self.models_ahead.take(path).or_else(|| self.vine_death_ahead.take(path).or_else(|| self.rock_ahead.take(path)).map(Ok));
                let loaded = if let Some(ready) = ahead {
                    if trace {
                        println!("906 standard-body CPU adopt {path} variants={} frame {frame}", ready.as_ref().map_or(0, |r| r.1));
                    }
                    ready
                } else {
                    let start = trace.then(Instant::now);
                    let loaded = mp::model_ahead::load(&self.args.root, path);
                    if let Some(t) = start {
                        let elapsed = ms(t.elapsed());
                        let variants = loaded.as_ref().map_or(0, |(_, n, _)| *n);
                        let label = format!("standard-body CPU load {path} variants={variants} ok={}", loaded.is_ok());
                        println!("906 {label} frame {frame}: {elapsed:.3} ms");
                        d2r_assets::hitch::record(label, elapsed);
                    }
                    loaded
                };
                let models = loaded.map(|(models, _, lines)| {
                    for line in lines {
                        println!("906 standard-body {line}");
                    }
                    models
                }).inspect_err(|e| println!("906 standard-body {path} WITHHELD ({e})"));
                if models.is_ok() {
                    println!("906 standard-body {path}: model with its own material");
                }
                self.standard_bodies.push((path, models));
            }
        }
        for (i, (path, models)) in self.standard_bodies.iter_mut().enumerate() {
            let Ok(models) = models else { continue };
            let worlds: Vec<_> = standard_body_instances.iter().filter(|(p, _, _)| p == path).map(|(_, k, world)| (*k, *world)).collect();
            let bank = |b: &[u8]| self.env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
            let start = (trace && !worlds.is_empty()).then(Instant::now);
            let staged = models.stage_terrain(&device, &queue, &self.standard_pipeline, &mut self.ring_m,
                &bank, &self.bound_models, &self.bound, &worlds);
            if let Some(t) = start {
                let elapsed = ms(t.elapsed());
                let first = i >= cached;
                if first || staged.is_err() || elapsed >= d2r_assets::hitch::SPAN_MIN_MS {
                    let label = format!("standard-body stage (GPU prep/bind) {path} first={first} staged={}/{} ok={}",
                        models.drawn_last_frame, worlds.len(), staged.is_ok());
                    println!("906 {label} frame {frame}: {elapsed:.3} ms");
                    d2r_assets::hitch::record(label, elapsed);
                }
            }
            if let Err(e) = staged {
                self.refusals.refuse("standard_body", path, frame, &e);
            }
        }
        Self::poll_water_job(&mut self.water_deferred, &mut self.water_job, &mut self.water_materials, &self.dev, &self.args.root, src.first_frame); // Deferred load behind the first frame; perfb HOOK: field form
        // Poll lava deferred load before computing shared drawn-window XZ cull box.
        self.lava.poll(&device, &queue, src.first_frame);
        self.glass.poll(&device, &queue, src.first_frame);
        let water_lava_xz = if self.water_materials.is_some() || self.lava.pass.is_some() || self.glass.env.is_some() {
            let mut env_xz: Option<[f32; 4]> = None;
            for (k, _) in &drawn {
                if let Some(w) = self.bound.get(k) {
                    let b = w.bounds;
                    env_xz = Some(match env_xz {
                        Some([x0, z0, x1, z1]) => [x0.min(b[0]), z0.min(b[1]), x1.max(b[2]), z1.max(b[3])],
                        None => [b[0], b[1], b[2], b[3]],
                    });
                }
            }
            env_xz
                .map(|[x0, z0, x1, z1]| [x0 - 96., z0 - 96., x1 + 96., z1 + 96.])
                .or_else(|| empty_drawn_camera_cull_on().then(|| camera_fallback_cull_xz(focus_xz, 480.)))
        } else {
            None
        };
        if let Some(wp) = self.water_materials.as_mut() {
            // Water banks from the same canonical setter as Standard actors (own ring).
            // Pass generously padded (96 world units) drawn-window XZ envelope to skip distant act water.
            let env = &self.env;
            let bank = |b: &[u8]| env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
            if let Err(e) = wp.stage_culled_clip(&device, &queue, &self.standard_pipeline, &bank, &self.bound_models, &self.bound, frame, water_lava_xz, Some(&view_clip)) {
                println!("906 water WITHHELD (stage: {e})");
                self.water_materials = None;
            }
        }
        // Lava banks after the water banks (same canonical setter, own ring).
        if self.lava.pass.is_some() {
            let env = &self.env;
            let bank = |b: &[u8]| env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
            self.lava.stage_culled(&device, &queue, &self.standard_pipeline, &bank, &self.bound_models, &self.bound, frame, water_lava_xz);
        }
        // The map glass placements after the lava banks (same canonical setter and envelope, own ring).
        if self.glass.env.is_some() {
            let env = &self.env;
            let bank = |b: &[u8]| env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
            self.glass.stage_env_clip(&device, &queue, &self.standard_pipeline, &bank, &self.bound_models, &self.bound, frame, water_lava_xz, Some(&view_clip));
        }
        if let Some(items) = &mut self.ground_items {
            let bank = |b: &[u8]| self.env.bank_unit(b, f, sm::STANDARD_UNIT_LIGHT);
            let view = crate::map_cows::view::View::new(&f.view, &f.projection);
            if let Err(e) = items.stage(&device, &queue, &self.standard_pipeline, &mut self.ring_m, view, &bank, &self.bound_models, &self.bound) {
                self.refusals.refuse("ground_items", "items", frame, &e);
            }
        }
        let ring_m_used = self.ring_m.flush(&queue) / t::BANK_BYTES;
        // A full ring refuses the later stages (player, skull cores, camp objects, Hydra
        // heads, in that order); some of them refuse silently, so the ring reports the episode.
        match (ring_m_used >= self.ring_m.capacity() as usize, self.ring_m_full_since) {
            (true, None) => {
                self.ring_m_full_since = Some(frame);
                println!("906 ringm: frame {frame}: shared model bank ring full ({} banks per frame); later actor/object stages are refused this frame (one line per episode)", self.ring_m.capacity());
            }
            (false, Some(since)) => {
                self.ring_m_full_since = None;
                println!("906 ringm: frame {frame}: shared model bank ring has room again ({ring_m_used} of {} banks; full since frame {since})", self.ring_m.capacity());
            }
            _ => {}
        }
        crate::frame_trace::add_since(crate::frame_trace::Slot::UnitsWaterNs, trace_start);
        crate::frame_trace::add_since(crate::frame_trace::Slot::StageUnitsNs, t_units);
        r.t_stage_ms = ms(t_stage.elapsed());
        mark!(8);
        let t_settle = Instant::now();
        if frame_end!(self).settle()? {
            crate::frame_trace::add_since(crate::frame_trace::Slot::CollectWaitNs, t_settle);
            let ft = self.finisher.last_timing();
            r.fin = [ft.queue_ms, ft.wall_ms, ft.cycles as f64 / cycles_per_ms()];
            r.submit_ms += ms(t_settle.elapsed());
        }
        mark!(13);
        let t_enc = Instant::now();
        // Encode.
        // The monster stage's upload copy encoder is the frame's first encoder, so its copies
        // precede the shadow segment and every reader in one command buffer (no own finish / submit on the frame thread);
        // its belt chunks are recalled after the frame's submit. D2R_UPLOAD_PUSH=0: submitted in the stage (former).
        // hitch HOOK (crowd cut 8) INVARIANT: the taken copy encoder MUST be submitted before the next frame's stage
        // (recall_upload after each frame submit confirms it); a recoverable frame error added later must submit it first.
        // Otherwise the next stage rebinds every unit (Cows::stage guard).
        // The local hero's upload copies are the frame's first segment (before every
        // reader; submitted by the segment queue, not on the frame thread); confirmed by recall_upload after the
        // frame's submit.
        let mut fitted_record = None;
        let mut worker = body.as_ref().and_then(|b| {
            let current = Self::body_output_scope(frame, self.support_lease, &self.display.output)?;
            WorkerColour::arm(&mut self.finisher, b, current, drawn.len(), drawn_models.len())
        });
        if let Some(e) = self.player_actor.as_mut().and_then(|a| a.active_actor_mut().take_upload()) {
            self.finisher.push_tag(e, super::submit::TAG_UPLOAD);
        }
        if let Some(e) = self.connected_hero.actor_mut().and_then(|a| a.take_upload()) {
            self.finisher.push_tag(e, super::submit::TAG_UPLOAD);
        }
        self.finisher.set_extra_off(super::submit::ab_off("fin", frame));
        crate::map_foliage_stream::set_ab(super::submit::ab_off("fpair", frame));
        crate::map_grass::height::set_ab(super::submit::ab_off("probe", frame));
        at::set_ab(super::submit::ab_off("atb", frame));
        crate::map_grass_draw::set_ab(super::submit::ab_off("gruv", frame));
        crate::map_grass_placement::set_ab(super::submit::ab_off("grasscb", frame));
        let mut encoder = self.cows.as_mut().and_then(|c| c.take_upload()).unwrap_or_else(|| device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame") }));
        use crate::frame_gpu as gpu_trace;
        gpu_trace::begin_frame(&device, &queue, frame);
        crate::hdr_pair::begin_frame(); // HDR pair target 0 current
        let ts_slot = self.ts.as_mut().and_then(|ts| {
            let s = ts.next;
            if ts.busy[s] {
                return None;
            }
            ts.busy[s] = true;
            ts.next = (s + 1) % TS_RING;
            Some(s)
        });
        let overlap = crate::timeline::particle_overlap() && self.castbg.is_none();
        let has_actor = self.player_actor.is_some()
            || self.connected_hero.actor_mut().is_some()
            || self.others.is_some()
            || self.cows.is_some();
        let any_actor_aura = has_live_ground_aura;
        if (crate::classfx::paladin_aura::uses_caster_depth(crate::classfx::paladin_aura::caster_depth_aura())
            || any_actor_aura)
            && has_actor
        {
            crate::classfx::paladin_aura::caster_depth::CasterDepth::for_scene(
                &mut self.caster_depth, &device, &self.depth_v);
        } else {
            self.caster_depth = None;
        }
        if pending_enc_tx.is_none() && overlap {
            let (lit_images, first_bank, light_grid) = if self.p_gpu.lit() {
                if let Some((k, w)) = drawn.first().map(|(k, _)| (k, &self.bound[k])).or_else(|| self.bound.iter().next()) {
                    let images = if !self.p_lit_images { Some(w.lit_images()?) } else { None };
                    let bank = match frame_banks.get(k) {
                        Some(b) => Arc::clone(b),
                        None => Arc::new(self.env.bank(w.original_bank(), f)?),
                    };
                    (images, Some(bank), self.light_bytes.clone())
                } else {
                    (None, None, None)
                }
            } else {
                (None, None, None)
            };
            let inputs = early_particles::UpdateOnlyInputs {
                dominant_profile,
                indoor_roof_fade,
                root: self.args.root.clone(),
                f: f.clone(),
                now,
                atmosphere_exposure,
                unit_at: self.unit_at,
                sync_stats: sync_stats.clone(),
                selected: selected_particles.take(),
                p_lit_images: self.p_lit_images,
                lit_images,
                first_bank,
                light_grid,
                device: device.clone(),
                queue: queue.clone(),
                frame_seq,
                frame,
            };
            pending_enc_tx = Some(self.particle_worker.start_update_only(&mut self.p_streamer, &mut self.p_gpu, inputs)?);
        }
        // Foliage keys and per-frame staging (moved here from the foliage section,
        // unchanged): the foliage key-4 prepass and key-1 opaque pass record in the Standard props pass.
        // Moved before the shadow slices (queue writes only), so the foliage casters
        // draw exactly the windows staged this frame, with this frame's wind time and rows.
        // Default, the foliage casters record the windows drawn this
        // frame. D2R_FOLIAGE_CASTERS_ALL=1 (opt-in): every BOUND foliage window with admitted caster
        // draws casts, as the props and AlphaThreshold casters record every bound window (the original
        // directional caster collection has no camera or frustum test; upstream
        // membership UNRESOLVED); bound windows outside the draw list are then staged too (roots, wind
        // time) on frames with a light. OPEN DIFFERENCE: the default flips to all windows once the
        // vs_models_shadows_v inline fix has landed and the caster cost is re-measured.
        #[cfg(feature = "map-scene")]
        let (foliage_keys, foliage_caster_keys): (Vec<String>, Vec<String>) = if self.foliage_shared.is_some() {
            let mut keys: Vec<String> = drawn.iter().map(|(k, _)| k.clone()).filter(|k| self.bound_foliage.contains_key(k)).collect();
            if self.args.foliage_windows > 0 {
                let d = |k: &String| {
                    let b = self.bound[k].bounds;
                    let (dx, dz) = ((b[0] + b[2]) * 0.5 - eye[0], (b[1] + b[3]) * 0.5 - eye[2]);
                    dx * dx + dz * dz
                };
                keys.sort_by(|a, b| d(a).total_cmp(&d(b)));
                keys.truncate(self.args.foliage_windows);
            }
            let e = self.env.rows()?; // Clock-blended rows
            let rows = Arc::new(crate::map_foliage::SetterRows { sh: e.sh, day: e.day, exposure: e.exposure });
            let key = self.env.key_world()?; // CB1[3] from the blended key direction, as terrain
            let wind = self.env.wind_row().ok(); // CB10[55] from the blended biome/box wind
            // B10b site 33: a window whose foliage stage fails is left out of this frame (one line per episode).
            let mut refused_keys: Vec<String> = vec![];
            let mut caster_keys: Vec<String> = if light.is_some() && self.args.foliage_windows == 0 && crate::map_foliage_shadow::casters_all_windows() {
                self.bound_foliage.iter().filter(|(_, w)| w.gpu.caster_count() > 0).map(|(k, _)| k.clone()).collect()
            } else {
                keys.clone()
            };
            let undrawn: Vec<String> = caster_keys.iter().filter(|k| !keys.contains(k)).cloned().collect();
            // This frame's shadow receiver rows (the terrain's) for PS b10.
            let receiver = light.as_ref().map(|l| l.receiver.rows.as_slice());
            let draw_start = Instant::now();
            let fol_rotate = crate::map_foliage_stream::foliage_audit_rotate();
            let fol_total = keys.len() + undrawn.len();
            let fol_audit_pick = if fol_total > 0 { (frame % fol_total as u64) as usize } else { 0 };
            for (fi, k) in keys.iter().chain(&undrawn).enumerate() {
                let w = self.bound_foliage.get_mut(k).unwrap();
                w.set_receiver(receiver);
                w.set_wind(wind);
                let audit_draws = if !fol_rotate { 4 } else if fi == fol_audit_pick { 1 } else { 0 };
                if let Err(e) = w.stage_keyed_audited(&queue, &rows, key, frame, f, audit_draws) {
                    self.refusals.refuse("foliage_stage", k, frame, &e);
                    refused_keys.push(k.clone());
                }
            }
            keys.retain(|k| !refused_keys.contains(k));
            caster_keys.retain(|k| !refused_keys.contains(k));
            crate::frame_trace::add_since(crate::frame_trace::Slot::EncFoliageStageNs, draw_start);
            (keys, caster_keys)
        } else {
            (vec![], vec![])
        };
        let draw_start = Instant::now();
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Shadow);
        if let Some(ws) = self.world_spot.as_mut() {
            if let Err(e) = ws.encode_pending(&queue, &mut encoder) {
                println!("1211 world spot shadow encode STOPPED ({e}): the casting spots leave the grid");
                self.light_sources.world_casters.clear();
                self.world_spot = None;
            }
        }
        #[allow(unused_mut)]
        let mut units_slice1 = 0usize; // Unit slice-1 caster draws this frame
        if let Some(l) = &light {
            let slot = (frame % 3) as u32;
            let slice0_player = !(crate::map_actor_shadow::secondary_shadow::unit_slice1_on() && secondary_shadow_frame.is_some());
            let held_slice0 = crate::held_casters::held_slice0_on();
            let has_foliage_casters = {
                #[cfg(feature = "map-scene")]
                {
                    self.foliage_shared.is_some() && !foliage_caster_keys.is_empty()
                }
                #[cfg(not(feature = "map-scene"))]
                {
                    false
                }
            };
            let has_dynamic_slice0 = has_foliage_casters
                || (!self.hide_avatar_dead && slice0_player && self.player_actor.is_some() && shadow_trace::player_caster_on())
                || (!self.hide_avatar_dead && (slice0_player || held_slice0) && self.weapons.is_some())
                || (held_slice0 && self.others.is_some())
                || (held_slice0 && self.cows.as_ref().is_some_and(|c| c.drawn_last_frame > 0));
            let hidden_hash = compute_shadow_hidden_hash(&self.bound_casters, &self.bound_alpha);
            let static_key = sh::StaticSlice0Key::new(&l.slice0.clip, self.shadow_static_casters_gen, hidden_hash);
            let s0_action = self.shadow_slice0_cache.plan(sh::shadow_cache_on(), static_key, has_dynamic_slice0);
            if matches!(
                s0_action,
                sh::Slice0Action::PromoteStaticAndDynamic
                    | sh::Slice0Action::BackupLiveAndDynamic
                    | sh::Slice0Action::CopyStaticAndDynamic
                    | sh::Slice0Action::RestoreStaticOnly
            ) && self.shadow_static_slice0.is_none()
            {
                self.shadow_static_slice0 = Some(sh::ShadowTargets::create_static_slice0(&device));
            }
            if !matches!(s0_action, sh::Slice0Action::SkipAll | sh::Slice0Action::RestoreStaticOnly) {
                self.caster_pipe.write_view(&queue, slot, &l.slice0.clip);
            }
            let record_static = |pass: &mut wgpu::RenderPass<'_>,
                                 caster_pipe: &sh::CasterPipeline,
                                 bound_casters: &BTreeMap<String, sh::CasterWindow>,
                                 bound_alpha: &BTreeMap<String, at::AlphaThresholdWindow>|
             -> Result<(), Any> {
                pass.set_pipeline(&caster_pipe.pipeline);
                if crate::map_actor_shadow::shadow_record_fast_on() {
                    let mut caster_bundles: Vec<&wgpu::RenderBundle> = Vec::with_capacity(bound_casters.len() * 4);
                    let mut partial_casters = Vec::new();
                    for c in bound_casters.values() {
                        c.check()?;
                        if c.collect_bundles_partial(slot, &l.slice0.clip, &mut caster_bundles).0 {
                            partial_casters.push(c);
                        }
                    }
                    if !caster_bundles.is_empty() {
                        pass.execute_bundles(caster_bundles);
                        pass.set_pipeline(&caster_pipe.pipeline);
                    }
                    for c in partial_casters {
                        let _ = c.record_partial(pass, slot, &l.slice0.clip);
                    }
                } else {
                    for c in bound_casters.values() {
                        c.check()?;
                        let _ = c.record(pass, slot, &l.slice0.clip);
                    }
                }
                if !bound_alpha.is_empty() {
                    for a in bound_alpha.values() {
                        a.check()?;
                        let _ = a.record_casters(pass, slot, &l.slice0.clip);
                    }
                    pass.set_pipeline(&caster_pipe.pipeline);
                }
                Ok(())
            };
            macro_rules! record_slice0_dynamic {
                ($pass:expr) => {{
                    #[cfg(feature = "map-scene")]
                    if let Some(fs) = &self.foliage_shared {
                        let mut n = 0;
                        let caster_start = Instant::now();
                        for k in &foliage_caster_keys {
                            if let Some(fw) = self.bound_foliage.get(k) {
                                n += fw.gpu.record_casters_clipped(&mut $pass, &fs.pipeline, slot, Some(&l.slice0.clip)).map_err(|e| format!("light1124 foliage casters {k}: {e}"))?;
                            }
                        }
                        crate::frame_trace::add_since(crate::frame_trace::Slot::EncFoliageCastersNs, caster_start);
                        if n > 0 {
                            $pass.set_pipeline(&self.caster_pipe.pipeline);
                        }
                    }
                    if !self.hide_avatar_dead && slice0_player && let Some(a) = self.player_actor.as_mut().filter(|_| shadow_trace::player_caster_on()) {
                        let draws = a.active_actor_mut().record_shadow(&queue, &mut $pass, &l.slice0.clip, &self.caster_pipe.pipeline);
                        bench_scene_trace::shadow(&mut bench, "avatar_slice0", draws, &l.slice0.clip);
                    }
                    if !self.hide_avatar_dead && (slice0_player || held_slice0) && let Some(w) = self.weapons.as_mut() {
                        let draws = w.record_shadow(&device, &queue, &mut $pass, &self.caster_pipe, slot);
                        bench_scene_trace::shadow(&mut bench, "avatar_held_slice0", draws, &l.slice0.clip);
                    }
                    if let Some(o) = self.others.as_mut() {
                        let draws = o.record_held_slice0(&device, &queue, &mut $pass, &self.caster_pipe, slot);
                        crate::map_actor_shadow::unit_casters::note_held(draws);
                        bench_scene_trace::shadow(&mut bench, "other_held_slice0", draws, &l.slice0.clip);
                    }
                    if let Some(c) = self.cows.as_mut() {
                        crate::map_actor_shadow::unit_casters::note_monster_held(c.record_held_slice0(&device, &queue, &mut $pass, &self.caster_pipe, slot));
                    }
                }};
            }
            match s0_action {
                sh::Slice0Action::SkipAll => {}
                sh::Slice0Action::RestoreStaticOnly => {
                    self.shadow_targets.copy_slice0_from(&mut encoder, &self.shadow_static_slice0.as_ref().unwrap().0);
                }
                sh::Slice0Action::RenderStaticDirect => {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("906 shadow slice0 key light"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.shadow_targets.slice_views[0],
                            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(self.depth_policy.clear), store: wgpu::StoreOp::Store }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    record_static(&mut pass, &self.caster_pipe, &self.bound_casters, &self.bound_alpha)?;
                }
                sh::Slice0Action::RenderAllDirect => {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("906 shadow slice0 key light"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.shadow_targets.slice_views[0],
                            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(self.depth_policy.clear), store: wgpu::StoreOp::Store }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    record_static(&mut pass, &self.caster_pipe, &self.bound_casters, &self.bound_alpha)?;
                    record_slice0_dynamic!(pass);
                }
                sh::Slice0Action::PromoteStaticAndDynamic => {
                    {
                        let static_view = &self.shadow_static_slice0.as_ref().unwrap().1;
                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("shadow slice0 static cache"),
                            color_attachments: &[],
                            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                                view: static_view,
                                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(self.depth_policy.clear), store: wgpu::StoreOp::Store }),
                                stencil_ops: None,
                            }),
                            ..Default::default()
                        });
                        record_static(&mut pass, &self.caster_pipe, &self.bound_casters, &self.bound_alpha)?;
                    }
                    self.shadow_targets.copy_slice0_from(&mut encoder, &self.shadow_static_slice0.as_ref().unwrap().0);
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("shadow slice0 dynamic overlay"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.shadow_targets.slice_views[0],
                            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    pass.set_pipeline(&self.caster_pipe.pipeline);
                    record_slice0_dynamic!(pass);
                }
                sh::Slice0Action::BackupLiveAndDynamic => {
                    self.shadow_targets.copy_slice0_to(&mut encoder, &self.shadow_static_slice0.as_ref().unwrap().0);
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("shadow slice0 dynamic overlay"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.shadow_targets.slice_views[0],
                            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    pass.set_pipeline(&self.caster_pipe.pipeline);
                    record_slice0_dynamic!(pass);
                }
                sh::Slice0Action::CopyStaticAndDynamic => {
                    self.shadow_targets.copy_slice0_from(&mut encoder, &self.shadow_static_slice0.as_ref().unwrap().0);
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("shadow slice0 dynamic overlay"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.shadow_targets.slice_views[0],
                            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    pass.set_pipeline(&self.caster_pipe.pipeline);
                    record_slice0_dynamic!(pass);
                }
            }

            let player_slice1 = secondary_shadow_frame.is_some()
                && !self.hide_avatar_dead
                && self.player_actor.is_some()
                && shadow_trace::player_caster_on();
            let unit_casters_on = crate::map_actor_shadow::unit_casters::on();
            let cows_slice1 = unit_casters_on && self.cows.as_ref().is_some_and(|c| c.drawn_last_frame > 0);
            let others_slice1 = unit_casters_on && self.others.as_ref().is_some_and(|o| o.actors().next().is_some());
            let slice1_has_casters = slice1_fit.is_some() && (player_slice1 || cows_slice1 || others_slice1);
            match self.shadow_slice1_cache.plan(sh::shadow_cache_on(), slice1_has_casters) {
                sh::Slice1Action::SkipClean => {}
                sh::Slice1Action::ClearOnly => {
                    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("shadow slice1 (character shadow)"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.shadow_targets.slice_views[1],
                            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(self.depth_policy.clear), store: wgpu::StoreOp::Store }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    }));
                }
                sh::Slice1Action::ClearAndDraw => {
                    let mut slice1_draws = 0usize;
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("shadow slice1 (character shadow)"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.shadow_targets.slice_views[1],
                            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(self.depth_policy.clear), store: wgpu::StoreOp::Store }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    if let Some(slice_fit) = &slice1_fit {
                        if let Some(secondary) = &secondary_shadow_frame
                            && !self.hide_avatar_dead && let Some(a) = self.player_actor.as_mut().filter(|_| shadow_trace::player_caster_on())
                        {
                            let draws = a.active_actor_mut().record_fresh_secondary(&queue, &mut pass, secondary, &self.caster_pipe.pipeline)?;
                            slice1_draws += draws;
                            bench_scene_trace::shadow(&mut bench, "avatar_slice1", draws, &secondary.fit.slice.clip);
                        }
                        if let Some(c) = self.cows.as_mut() {
                            let draws = c.record_slice1(&queue, &mut pass, slice_fit, self.args.shadows, &self.caster_pipe.pipeline);
                            units_slice1 += draws;
                            slice1_draws += draws;
                        }
                        if let Some(o) = self.others.as_mut() {
                            let draws = {
                                let capture = bench_scene_trace::capture(&mut bench, "other_slice1_actors");
                                let draws = o.record_slice1(&device, &queue, &mut pass, &self.shadow_targets, frame, focus, &f.view, &unjittered_projection, self.args.shadows, &self.caster_pipe.pipeline);
                                if let Some(c) = capture { c.finish(o.actors()); }
                                draws
                            };
                            units_slice1 += draws;
                            slice1_draws += draws;
                            bench_scene_trace::other_shadow(&mut bench, draws);
                        }
                    }
                    self.shadow_slice1_cache.record_draws(slice1_draws);
                }
            }
        } else {
            self.shadow_slice0_cache.invalidate();
            self.shadow_slice1_cache.invalidate();
        }
        gpu_trace::end(&mut encoder, gpu_trace::Pass::Shadow);
        bench_targets!(encoder, "shadow_depth" => &self.shadow_targets.texture);
        crate::map_actor_shadow::unit_casters::note_frame(units_slice1);
        crate::frame_trace::add_since(crate::frame_trace::Slot::EncShadowNs, draw_start);
        // 908-int3 (the 878 host's 900 segmented finish): earlier segments are finished on
        // the finisher threads while the frame thread records the next; one submission, in order.
        self.finisher.push(std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") }))); // segment 0 = shadow slices
        let draw_start = Instant::now();
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Terrain);
        // Original prepass order: the AlphaThreshold key-4 prepass of
        // every window in its own pass BEFORE the terrain; the frame's colour / depth clears move
        // here. D2R_AT_ORDER=0 = former order (prepass inside the Standard props pass).
        let at_first = at::original_order();
        if at_first {
            let clear = |v| Some(wgpu::RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } });
            let attachments = [clear(&self.hdr_v), clear(&self.normal_v)];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("906 AlphaThreshold prepass (atorder, before the terrain)"),
                color_attachments: &attachments,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &self.depth_v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(t::HOST_DEPTH.clear()), store: wgpu::StoreOp::Store }), stencil_ops: crate::scene_marks::stencil_clear(&self.depth_v) }),
                ..Default::default()
            });
            let at_cull = at::at_cull_on();
            for (k, _) in &drawn_models {
                if let Some(a) = self.bound_alpha.get(k) {
                    if at_cull {
                        a.record_prepass_culled(&mut pass, &view_clip);
                    } else {
                        a.record_prepass(&mut pass);
                    }
                }
            }
        }
        // Original order: the terrain depth belongs to the prepass
        // (here, after the AT prepass), the terrain colour is drawn EQUAL after the model colour
        // (below the Standard props pass). D2R_TERRAIN_LAST=0 = former one-pass terrain.
        let terrain_last = t::terrain_last();
        if terrain_last && !at_first {
            // the frame's colour clears (the depth-only terrain pass has no colour attachment)
            let clear = |v| Some(wgpu::RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } });
            let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("906 colour clear (terrainlast)"), color_attachments: &[clear(&self.hdr_v), clear(&self.normal_v)], ..Default::default() });
        }
        // Batch 16A: List-2 floor models (`modelType == 2` / `floorModel`)
        // separate their depth from List-0 so List-1 units (players, monsters, items) are never clipped by curbs/stairs.
        let floor_sep = terrain_last
            && crate::map_grunge_mask::floor_depth::on()
            && drawn_models.iter().any(|(k, _)| self.bound_models[k].has_floor_models());
        let floor_rule = crate::scene_marks::FloorRule::of(floor_sep, self.depth_v.texture().format(), self.frontend_detail.is_some());
        floor_rule.say_once();
        let units_first = floor_rule == crate::scene_marks::FloorRule::Marks;
        let extra_depth;
        let mut unit_depth: Option<wgpu::TextureView> = None;
        // Original PopcornStencil mask pass before the terrain depth prepass (no-op when no stencil mesh is live).
        let stencil_active = self.stencil_mesh.encode_mask(
            &device,
            &queue,
            &mut encoder,
            &self.args.root,
            &self.depth_v,
            &stencil_samples,
            &f.view,
            &f.projection,
            0.0,
        );
        {
            let color_load_op = |c| if at_first { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(c) };
            let color = |v| Some(wgpu::RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: color_load_op(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } });
            let attachments = [color(&self.hdr_v), color(&self.normal_v)];
            let attachments: &[Option<wgpu::RenderPassColorAttachment>] = if terrain_last { &[] } else { &attachments };
            let depth_load = if at_first { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(t::HOST_DEPTH.clear()) };
            if stencil_active && !terrain_last {
                // Capture pre-terrain depth before single-pass terrain when D2R_TERRAIN_LAST=0.
                if !at_first {
                    let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("PopcornStencil initial depth clear"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.depth_v,
                            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(t::HOST_DEPTH.clear()), store: wgpu::StoreOp::Store }),
                            stencil_ops: crate::scene_marks::stencil_clear(&self.depth_v),
                        }),
                        ..Default::default()
                    });
                }
                self.stencil_mesh.capture_pre_terrain_depth(&mut encoder);
            }
            let clears_depth = !at_first && !(stencil_active && !terrain_last);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(if terrain_last { "906 streamed original terrain depth (terrainlast prepass)" } else { "906 streamed original terrain" }),
                color_attachments: attachments,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_v,
                    depth_ops: Some(wgpu::Operations { load: if stencil_active && !terrain_last { wgpu::LoadOp::Load } else { depth_load }, store: wgpu::StoreOp::Store }),
                    stencil_ops: if clears_depth { crate::scene_marks::stencil_clear(&self.depth_v) } else { crate::scene_marks::stencil_keep(&self.depth_v) },
                }),
                timestamp_writes: match (&self.ts, ts_slot) {
                    (Some(ts), Some(s)) => Some(wgpu::RenderPassTimestampWrites { query_set: &ts.set, beginning_of_pass_write_index: Some(2 * s as u32), end_of_pass_write_index: None }),
                    _ => None,
                },
                ..Default::default()
            }).forget_lifetime(); // the depth-only pass may be cut into several encoders below (seg1a0_parts)
            extra_depth = if terrain_last {
                // Cut the depth-only prepass into encoders of about equal Standard draw counts; each cut ends the pass and
                // resumes it in a new encoder with depth Load / Store (every window sets its own pipeline and groups).
                let submission_parts = if super::submit::ab_off("seg1a0parts", frame) { 1 } else { super::submit::seg1a0_parts() };
                let step = if submission_parts > 1 {
                    drawn_models.iter().map(|(k, _)| self.bound_models[k].draw_count()).sum::<usize>().div_ceil(submission_parts)
                } else {
                    0
                };
                let (mut submitted_draws, mut cut) = (0usize, step);
                // Standard key-4 depth prepass before the terrain depth (off: D2R_STANDARD_PREZ=0).
                for (k, offs) in &drawn_models {
                    if step > 0 && submitted_draws >= cut {
                        while cut <= submitted_draws {
                            cut += step;
                        }
                        drop(pass);
                        let outgoing = std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") }));
                        WorkerColour::push(worker.as_mut(), &mut self.finisher, outgoing, Some(super::submit::TAG_SEG1A0P));
                        pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("906 streamed original terrain depth (terrainlast prepass, continued)"),
                            color_attachments: &[],
                            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &self.depth_v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: crate::scene_marks::stencil_keep(&self.depth_v) }),
                            ..Default::default()
                        }).forget_lifetime();
                    }
                    submitted_draws += self.bound_models[k].draw_count();
                    if floor_sep {
                        self.bound_models[k].record_depth_non_floor_culled(&mut pass, offs, &view_clip);
                    } else {
                        let _ = self.bound_models[k].record_depth_culled(&mut pass, offs, &view_clip);
                    }
                }
                let ed = self.world_extra.record_depth(&mut pass, &view_clip);
                if stencil_active {
                    drop(pass);
                    self.stencil_mesh.capture_pre_terrain_depth(&mut encoder);
                    pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("906 streamed original terrain depth (after PopcornStencil capture)"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &self.depth_v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: crate::scene_marks::stencil_keep(&self.depth_v) }),
                        ..Default::default()
                    }).forget_lifetime();
                }
                pass.set_pipeline(&self.pipeline.depth_only);
                ed
            } else {
                if let Some(dp) = self.decals.as_ref().and_then(|d| d.pipeline()) {
                    pass.set_pipeline(&dp.pipeline);
                    pass.set_bind_group(3, &dp.decal_group, &[]);
                } else if light.is_some() {
                    pass.set_pipeline(&self.terrain_shadow.pipeline);
                    pass.set_bind_group(3, &self.terrain_shadow.shadow_group, &[]);
                } else {
                    pass.set_pipeline(&self.pipeline.pipeline);
                }
                false
            };
            for (i, (k, off)) in drawn.iter().enumerate() {
                let w = &self.bound[k];
                w.record(&mut pass, *off);
                if !terrain_last && let Some(s) = &mut support {
                    s.terrain(w.window());
                    if let Some(w) = &mut worker { w.record(ColourRecord::Terrain(i)); }
                }
                coverage.recorded(w);
            }
        }
        if stencil_active {
            self.stencil_mesh.apply_terrain_hole(&mut encoder, &self.depth_v);
        }
        let at_early = floor_sep && !at_first && at_d0();
        let extra_early = floor_sep && extra_d0();
        #[cfg(feature = "map-scene")]
        let foliage_list: Vec<&fo::FoliageWindow> = foliage_keys.iter().map(|k| &self.bound_foliage[k]).collect();
        #[cfg(feature = "map-scene")]
        let mut foliage_depth: crate::Result<usize> = Ok(0);
        if at_early || extra_early || !foliage_keys.is_empty() {
            let keep = |v| Some(wgpu::RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } });
            let attachments = [keep(&self.hdr_v), keep(&self.normal_v)];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("1204 List-0 depth into D0 (world StandardBlend / DetailNormal, AlphaThreshold and foliage key 4)"),
                color_attachments: &attachments,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_v,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    stencil_ops: crate::scene_marks::stencil_keep(&self.depth_v),
                }),
                ..Default::default()
            });
            if extra_early && !extra_depth {
                self.world_extra.record_with_depth(&mut pass, &view_clip, false);
            }
            let mut n = 0usize;
            let at_cull = at::at_cull_on();
            for (k, _) in drawn_models.iter().filter(|_| at_early) {
                if let Some(a) = self.bound_alpha.get(k) {
                    let floor = self.bound_models[k].floor_all();
                    n += if at_cull {
                        a.record_prepass_list0_culled(&mut pass, floor, &view_clip)
                    } else {
                        a.record_prepass_list0(&mut pass, floor)
                    };
                }
            }
            static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if n > 0 && !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                eprintln!("906 frame {frame}: regress List-0 AlphaThreshold key 4 into D0: {n} draws (D2R_AT_D0=0 off)");
            }
            #[cfg(feature = "map-scene")]
            if let Some(fs) = &self.foliage_shared {
                foliage_depth = crate::map_foliage_opaque::record_pass(&mut pass, fs, &foliage_list, 0);
            }
        }
        macro_rules! floor_models_depth {
            () => {{
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("1204 List-2 floor-model depth prepass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth_v,
                        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                        stencil_ops: crate::scene_marks::stencil_keep(&self.depth_v),
                    }),
                    ..Default::default()
                });
                let floor_cull = floor_depth_cull_on();
                for (k, offs) in &drawn_models {
                    if floor_cull {
                        let _ = self.bound_models[k].record_depth_floor_culled(&mut pass, offs, &view_clip);
                    } else {
                        self.bound_models[k].record_depth_floor(&mut pass, offs);
                    }
                }
            }};
        }
        if floor_rule == crate::scene_marks::FloorRule::Copy {
            unit_depth = crate::map_grunge_mask::floor_depth::split_units(&device, &mut encoder, &self.depth_v);
            floor_models_depth!();
        }
        gpu_trace::end(&mut encoder, gpu_trace::Pass::Terrain);
        bench_targets!(encoder, "terrain_depth" => self.depth_v.texture());
        crate::frame_trace::add_since(crate::frame_trace::Slot::EncTerrainNs, draw_start);
        if super::submit::split_seg1a() && !super::submit::ab_off("seg1a", frame) {
            // Part 1a0 (AT prepass + terrain depth) goes to a finisher now; the Standard props pass
            // below starts the next encoder (it is its own render pass already).
            let outgoing = std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") }));
            WorkerColour::push(worker.as_mut(), &mut self.finisher, outgoing, Some(super::submit::TAG_SEG1A0));
        }
        self.glass.begin_frame(); // This frame's props pass queues the glass draws
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Standard);
        let mut grunge_mask = false;
        let units_v = unit_depth.as_ref().unwrap_or(&self.depth_v);
        let keep = |v| Some(wgpu::RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } });
        let attachments = [keep(&self.hdr_v), keep(&self.normal_v)];
        for props_pass in [!units_first, units_first] {
            if props_pass {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("906 streamed original Standard props"),
                    color_attachments: &attachments,
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &self.depth_v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: crate::scene_marks::stencil_keep(&self.depth_v) }),
                    ..Default::default()
                }).forget_lifetime();
                let timing = gpu_trace::standard_begin(&mut pass, gpu_trace::Pass::StandardProps);
                let split = super::submit::split_seg();
                let draw_start = Instant::now();
                if extra_early && extra_depth {
                    self.world_extra.record_with_depth(&mut pass, &view_clip, true);
                }
                crate::scene_marks::expect_no_marks(&mut pass, &self.standard_pipeline.pipeline);
                let half = (super::submit::split_standard() && !super::submit::ab_off("standard", frame)).then(|| drawn_models.iter().map(|(k, _)| self.bound_models[k].draw_count()).sum::<usize>() / 2);
                let (mut draws_so_far, mut split_done) = (0, false);
                for (i, (k, offs)) in drawn_models.iter().enumerate() {
                    let m = &self.bound_models[k];
                    if !split_done && half.is_some_and(|h| h > 0 && draws_so_far >= h) {
                        split_done = true;
                        drop(pass);
                        let outgoing = std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") }));
                        WorkerColour::push(worker.as_mut(), &mut self.finisher, outgoing, Some(super::submit::TAG_SEG1A1));
                        pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("906 streamed original Standard props (clientload second half)"),
                            color_attachments: &attachments,
                            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &self.depth_v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: crate::scene_marks::stencil_keep(&self.depth_v) }),
                            ..Default::default()
                        }).forget_lifetime();
                        crate::scene_marks::expect_no_marks(&mut pass, &self.standard_pipeline.pipeline);
                    }
                    draws_so_far += m.draw_count();
                    let recorded = m.record_culled(&mut pass, offs, &view_clip);
                    if let Some(trace) = &mut bench { trace.standard(k, m, recorded); }
                    if let Some(s) = &mut support {
                        s.standard(m);
                        if let Some(w) = &mut worker { w.record(ColourRecord::Standard(i)); }
                    }
                    let alpha = self.bound_alpha.get(k).map_or(0, |a| a.draw_count());
                    model_coverage.recorded(m.window(), m.draw_count() + alpha, m.facts().models.len());
                }
                if let Some(detail) = &self.frontend_detail
                    && drawn_models.iter().any(|(key, _)| key == &detail.key)
                    && let Some(bound) = &detail.bound
                {
                    bound.record(&mut pass);
                }
                if !extra_early {
                    self.world_extra.record_with_depth(&mut pass, &view_clip, extra_depth);
                }
                gpu_trace::standard_end(&mut pass, timing);
                let timing = gpu_trace::standard_begin(&mut pass, gpu_trace::Pass::StandardAlpha);
                let at_cull = at::at_cull_on();
                if !at_first {
                    let floor_only = should_record_at_floor_only_in_standard(at_early, at_prepass_dedup_on());
                    for (k, _) in &drawn_models {
                        if let Some(a) = self.bound_alpha.get(k) {
                            if floor_only {
                                a.record_prepass_floor_culled(&mut pass, self.bound_models[k].floor_all(), at_cull.then_some(&view_clip));
                            } else if at_cull {
                                a.record_prepass_culled(&mut pass, &view_clip);
                            } else {
                                a.record_prepass(&mut pass);
                            }
                        }
                    }
                }
                for (k, _) in &drawn_models {
                    if let Some(a) = self.bound_alpha.get(k) {
                        let recorded = if at_cull {
                            a.record_colour_culled(&mut pass, &view_clip)
                        } else {
                            a.record_colour(&mut pass)
                        };
                        if let Some(trace) = &mut bench { trace.alpha_colour.push((k.clone(), recorded)); }
                    }
                }
                gpu_trace::standard_end(&mut pass, timing);
                crate::frame_trace::add_since(crate::frame_trace::Slot::EncModelsNs, draw_start);
                if split {
                    drop(pass);
                    bench_targets!(encoder, "pre_foliage_hdr" => &self.hdr, "pre_foliage_depth" => self.depth_v.texture());
                    let outgoing = std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") }));
                    WorkerColour::push(worker.as_mut(), &mut self.finisher, outgoing, Some(super::submit::TAG_SEG1A));
                    pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("906 streamed original Standard props (draws part 1b: foliage key 1)"),
                        color_attachments: &attachments,
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &self.depth_v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: crate::scene_marks::stencil_keep(&self.depth_v) }),
                        ..Default::default()
                    }).forget_lifetime();
                    crate::scene_marks::expect_no_marks(&mut pass, &self.standard_pipeline.pipeline);
                }
                let draw_start = Instant::now();
                let timing = gpu_trace::standard_begin(&mut pass, gpu_trace::Pass::StandardFoliage);
                #[cfg(feature = "map-scene")]
                if let Some(fs) = &self.foliage_shared {
                    let recorded = std::mem::replace(&mut foliage_depth, Ok(0)).and_then(|p| {
                        let o = crate::map_foliage_opaque::record_pass(&mut pass, fs, &foliage_list, 1)?;
                        Ok((p, o))
                    });
                    match recorded {
                        Ok((p, o)) => {
                            if let Some(trace) = &mut bench { trace.foliage_depth_colour = Some([p, o]); }
                            static FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                            if p + o > 0 && !FIRST.swap(true, std::sync::atomic::Ordering::Relaxed) {
                                eprintln!("906 frame {frame}: FOLIAGE_OPAQUE first frame: prepass {p} draws, opaque {o} draws");
                            }
                        }
                        Err(e) => {
                            self.refusals.refuse("foliage_opaque", "frame", frame, &e.to_string());
                        }
                    }
                }
                gpu_trace::standard_end(&mut pass, timing);
                crate::frame_trace::add_since(crate::frame_trace::Slot::EncFoliageOpaqueNs, draw_start);
                drop(pass);
                if split {
                    bench_targets!(encoder, "post_foliage_hdr" => &self.hdr, "post_foliage_depth" => self.depth_v.texture());
                    if !units_first {
                        let tag = if super::submit::split_foliage() { super::submit::TAG_SEG1B2 } else { super::submit::TAG_SEG1B };
                        let outgoing = std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") }));
                        WorkerColour::push(worker.as_mut(), &mut self.finisher, outgoing, Some(tag));
                    }
                } else if let Some(trace) = &mut pass_trace {
                    for name in ["pre_foliage_hdr", "pre_foliage_depth", "post_foliage_hdr", "post_foliage_depth"] {
                        trace.unavailable(name, "inside unsplit Standard pass");
                    }
                }
                continue;
            }
            let draw_start = Instant::now();
            let units_pass = |encoder: &mut wgpu::CommandEncoder, label| {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(label),
                    color_attachments: &attachments,
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: units_v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: crate::scene_marks::stencil_keep(units_v) }),
                    ..Default::default()
                }).forget_lifetime();
                if units_first {
                    crate::scene_marks::mark_units(&mut pass);
                }
                pass
            };
            let mut pass = units_pass(&mut encoder, "906 streamed original Standard props (draws part 1c: units)");
            macro_rules! unmarked {
                () => {
                    if let Some((cores, _, _)) = &self.skull_cores {
                        cores.record(&mut pass);
                    }
                    if let Some(m) = &self.model_missiles.models {
                        m.record(&mut pass);
                    }
                    if let Some(Ok(m)) = &self.hammer_body112 {
                        m.record(&mut pass);
                    }
                    for (_, m) in &self.standard_bodies {
                        if let Ok(m) = m {
                            m.record(&mut pass);
                        }
                    }
                    if let Some(cm) = &self.camp_models {
                        cm.models.record(&mut pass);
                        cm.models.record_highlight(&mut pass);
                    }
                    if let Some(o) = &self.objects {
                        crate::world_frame::actors::WorldActors::record_props(o, &mut pass);
                        o.record_highlight(&mut pass);
                    }
                };
            }
            let want = crate::map_grunge_mask::on() && drawn_models.iter().filter_map(|(k, _)| self.bound_alpha.get(k)).any(|a| a.grunge_floor_count() > 0);
            let split_units = want || unit_depth.is_some() || units_first;
            if split_units || self.caster_depth.is_some() {
                if split_units { unmarked!(); }
                drop(pass);
                if want { grunge_mask = crate::map_grunge_mask::capture_before(&device, &mut encoder, units_v); }
                if let Some(depth) = &self.caster_depth { depth.before_player(&mut encoder, units_v.texture()); }
                pass = units_pass(&mut encoder, "906 equipped character depth boundary");
            }
            let timing = gpu_trace::standard_begin(&mut pass, gpu_trace::Pass::StandardActors);
            if !self.hide_avatar_dead && let Some(a) = &self.player_actor {
                let capture = bench_scene_trace::capture(&mut bench, "avatar");
                match &self.others {
                    Some(o) => o.record_avatar(a.active_actor(), &mut pass),
                    None => a.active_actor().record(&mut pass),
                }
                if let Some(c) = capture { c.finish([]); }
            }
            {
                let capture = bench_scene_trace::capture(&mut bench, "fallback");
                self.connected_hero.record(&mut pass);
                if let Some(c) = capture {
                    let id = self.bench_trace.as_ref().and_then(|t| t.fallback_player);
                    c.finish(id.and_then(|id| self.connected_hero.unit_overlay_actor(id).map(|a| (id, a))));
                }
            }
            if let Some(observation) = &mut body {
                let sampled = observation.sampled();
                let recorded = sampled.and_then(|h| self.connected_hero.unit_overlay_actor(h.player))
                    .filter(|a| a.staged_on_frame()).map(|a| a.at())
                    .zip(self.connected_hero.bound_generation(body_owner));
                let other = self.others.as_ref().is_some_and(|o|
                    sampled.is_none_or(|h| o.actor(h.player).is_some()));
                if observation.record_fallback(recorded, self.player_actor.is_some(), other)
                    && let Some(w) = &mut worker
                {
                    w.record(ColourRecord::FallbackBody);
                }
            }
            if let Some(h) = &self.frontend {
                h.record(&mut pass);
            }
            if let Some(o) = &self.others {
                let segment = body.as_ref()
                    .filter(|_| self.player_actor.is_none() && self.connected_hero.actor_mut().is_none())
                    .and_then(|_| current_fitted(self.support_lease, &self.display.output))
                    .map(|scope| fitted_body::ColourSegment::new(scope, gpu_trace::Pass::Standard));
                let capture = bench_scene_trace::capture(&mut bench, "other");
                let recorded = o.record_with_fitted_body(&mut pass, segment.as_ref());
                if let Some(c) = capture { c.finish(o.actors()); }
                fitted_record = segment.zip(recorded);
            }
            if !self.hide_avatar_dead && let Some(w) = &self.weapons {
                w.record(&mut pass);
            }
            self.hydra_heads.record(&mut pass);
            self.diab_prisons.record(&mut pass);
            if let Some(c) = &self.cows {
                c.record(&mut pass);
            }
            gpu_trace::standard_end(&mut pass, timing);
            if let Some(depth) = &self.caster_depth {
                drop(pass);
                depth.after_player(&mut encoder, units_v.texture());
                pass = units_pass(&mut encoder, "906 equipped character depth boundary");
            }
            if let Some(items) = &self.ground_items {items.record(&mut pass);}
            if let Some(g) = &self.ground_item_actors {
                crate::world_frame::actors::WorldActors::record_props(g, &mut pass);
            }
            if !split_units {
                unmarked!();
            }
            crate::frame_trace::add_since(crate::frame_trace::Slot::EncUnitsNs, draw_start);
            drop(pass);
            if grunge_mask {
                crate::map_grunge_mask::build_mask(&mut encoder);
            }
            if unit_depth.is_some() {
                crate::map_grunge_mask::floor_depth::merge_units(&mut encoder, &self.depth_v);
            }
            if units_first {
                if fitted_record.is_some() && let Some(w) = &mut worker {
                    w.record(ColourRecord::FittedBody);
                }
                let outgoing = std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") }));
                WorkerColour::push(worker.as_mut(), &mut self.finisher, outgoing, None);
                floor_models_depth!();
            }
        }
        gpu_trace::end(&mut encoder, gpu_trace::Pass::Standard);
        bench_targets!(encoder, "units_hdr" => &self.hdr);
        // The terrain colour LAST in the opaque models, depth EQUAL
        // without a write (original main-opaque order): a model texel whose depth ties the terrain shows the terrain.
        if terrain_last {
            let draw_start = Instant::now();
            gpu_trace::begin(&mut encoder, gpu_trace::Pass::TerrainColour);
            let keep = |v| Some(wgpu::RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } });
            let attachments = [keep(&self.hdr_v), keep(&self.normal_v)];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("906 streamed original terrain colour (terrainlast, EQUAL after the models)"),
                color_attachments: &attachments,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &self.depth_v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: crate::scene_marks::stencil_keep(&self.depth_v) }),
                ..Default::default()
            });
            if let Some(dp) = self.decals.as_ref().and_then(|d| d.pipeline()) {
                pass.set_pipeline(&dp.pipeline);
                pass.set_bind_group(3, &dp.decal_group, &[]);
            } else if light.is_some() {
                pass.set_pipeline(&self.terrain_shadow.pipeline);
                pass.set_bind_group(3, &self.terrain_shadow.shadow_group, &[]);
            } else {
                pass.set_pipeline(&self.pipeline.pipeline);
            }
            for (i, (k, off)) in drawn.iter().enumerate() {
                self.bound[k].record(&mut pass, *off);
                if let Some(s) = &mut support {
                    s.terrain(self.bound[k].window());
                    if let Some(w) = &mut worker { w.record(ColourRecord::Terrain(i)); }
                }
            }
            drop(pass);
            gpu_trace::end(&mut encoder, gpu_trace::Pass::TerrainColour);
            crate::frame_trace::add_since(crate::frame_trace::Slot::EncTerrainColourNs, draw_start);
        }
        if let Some(d) = self.decals.as_mut() {
            d.report_draws(frame, drawn.len());
            if terrain_last && d.contact_pending() {
                contact_readback = super::decals::contact::record(d, &device, &mut encoder, &self.depth_v, f, frame, drawn.len());
            }
        }
        bench_targets!(encoder, "opaque_hdr" => &self.hdr);
        if let Some(trace) = &mut grass_trace {
            trace.copy(&mut encoder, "opaque_hdr", &self.hdr);
            trace.copy(&mut encoder, "opaque_depth", self.depth_v.texture());
            trace.copy(&mut encoder, "opaque_normal", self.normal_v.texture());
        }
        let outgoing = std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") }));
        if !units_first && fitted_record.is_some() && let Some(w) = &mut worker {
            w.record(ColourRecord::FittedBody);
        }
        WorkerColour::push(worker.as_mut(), &mut self.finisher, outgoing, None); // segment 1 = terrain, Standard
        mark!(9);
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Grass);
        if let Some(gd) = &self.grass_dom {
            // grass/bank_template: once per run, when the player's world Y leaves |Y| < 8.165 (CB10[47] term).
            static CB47_WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if let Some(w) = gr::cb10_47_warning(self.unit_at.unwrap_or(focus)[1]).filter(|_| !CB47_WARNED.swap(true, std::sync::atomic::Ordering::Relaxed)) { eprintln!("906 frame {frame}: {w}"); }
            for (k, _) in &drawn {
                if let Some(gw) = self.bound_grass.get(k) {
                    // The window's environment bank, as its terrain (perf: built once per frame).
                    let bank: std::borrow::Cow<[u8]> = match frame_banks.get(k) {
                        Some(b) => b.as_slice().into(),
                        None => self.env.bank(self.bound[k].original_bank(), f)?.into(),
                    };
                    // The frame's receiver rows, as the terrain's (None: shadows-off frame).
                    gw.record_receiving(gd, &queue, &mut encoder, &bank, light.as_ref().map(|l| &l.receiver), f.seconds, &self.hdr_v, &self.depth_v, None)?;
                    r.grass_windows += 1;
                }
            }
            // The one frame square
            // around the player, with the bank of the window holding the player's cell (else the first
            // drawn window) and the frame's receiver rows. No-op in the per-window form.
            if let Some(fg) = gd.frame_grass() {
                let player = self.unit_at.unwrap_or(focus);
                let host = fg.host_for(player).filter(|k| self.bound.contains_key(k)).or_else(|| drawn.iter().map(|(k, _)| k.clone()).find(|k| self.bound.contains_key(k)));
                if let Some(k) = host {
                    let bank: std::borrow::Cow<[u8]> = match frame_banks.get(&k) {
                        Some(b) => b.as_slice().into(),
                        None => self.env.bank(self.bound[&k].original_bank(), f)?.into(),
                    };
                    gd.record_frame(&device, &queue, &mut encoder, player, &bank, light.as_ref().map(|l| &l.receiver), f.seconds, &self.hdr_v, &self.depth_v, None)?;
                    let donor = staged_clutter_donor(fg.host_key().as_deref(), &foliage_keys, &foliage_caster_keys, true)
                        .and_then(|k| self.bound_foliage.get(k));
                    fg.prepare_clutter_blend(&mut encoder, donor)?;
                    if let Some(trace) = &mut grass_trace {
                        trace.grass_inputs(&mut encoder, gd, &fg);
                    }
                }
            }
            r.missing_grass = visible.iter().filter(|k| self.bound.contains_key(*k) && src.prepared.get(*k).and_then(|c| c.grass.as_ref()).map_or(true, |g| g.is_ok()) && !self.bound_grass.contains_key(*k)).count();
        }
        // Original Clutter key 4 (depth prepass) then key 1 (opaque colour, depth EQUAL)
        // after this frame's Clutter placement and before ASSAO; the key-2 weighted pass stays in the foliage OIT pass
        // (D2R_CLUTTER_PREPASS=0 skips the extra foliage passes). All passes use the same
        // indirect argument layout from this frame's placement.
        bench_targets!(encoder, "grass_hdr" => &self.hdr);
        if let Some(trace) = &mut grass_trace {
            trace.grass_end(&mut encoder, &self.hdr, self.depth_v.texture(), self.normal_v.texture());
        }
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Clutter);
        #[cfg(feature = "map-scene")]
        if let (Some(gdom), true) = (&self.grass_dom, crate::map_clutter::enabled()) {
            use crate::map_clutter_draw::{ClutterTerrainFrame, OPAQUE, PREPASS, STANDARD_COLOUR, STANDARD_DEPTH};
            let (bg, bf) = (&self.bound_grass, &self.bound_foliage);
            let frame_grass = gdom.frame_grass();
            let terrain = |key: &str, pass: &mut wgpu::RenderPass<'_>, which, grass: Option<&gr::GrassWindow>| -> crate::Result<usize> {
                if !matches!(which, STANDARD_DEPTH | STANDARD_COLOUR | PREPASS | OPAQUE) {
                    return Ok(0);
                }
                let Some(window) = self.bound.get(key) else { return Ok(0) };
                let bank: std::borrow::Cow<'_, [u8]> = match frame_banks.get(key) {
                    Some(bank) => bank.as_slice().into(),
                    None => self.env.bank(window.original_bank(), f)?.into(),
                };
                let images = window.donor_images()?;
                let donor = ClutterTerrainFrame { device: &device, queue: &queue, bank: &bank, images: &images, standard: &self.standard_pipeline, ordinal: frame };
                if let Some(fg) = &frame_grass {
                    fg.record_terrain_clutter(gdom, pass, &donor, which)
                } else if let Some(grass) = grass {
                    grass.record_terrain_clutter(gdom, pass, &donor, which)
                } else {
                    Ok(0)
                }
            };
            let record = |pass: &mut wgpu::RenderPass<'_>, which| -> crate::Result<usize> {
                if let Some(fg) = &frame_grass {
                    let key = fg.host_key();
                    let foliage = staged_clutter_donor(key.as_deref(), &foliage_keys, &foliage_caster_keys, matches!(which, PREPASS | OPAQUE))
                        .and_then(|k| bf.get(k));
                    if let (Some(w), Some(fs)) = (foliage, &self.foliage_shared) {
                        fg.record_clutter_extra(gdom, &device, pass, w, fs, which)
                    } else {
                        key.or_else(|| drawn.first().map(|(k, _)| k.clone())).map_or(Ok(0), |k| terrain(&k, pass, which, None))
                    }
                } else {
                    drawn.iter().filter_map(|(k, _)| {
                        let grass = bg.get(k)?;
                        Some(match (bf.get(k), &self.foliage_shared) {
                            (Some(w), Some(fs)) => grass.record_clutter_extra(gdom, &device, pass, w, fs, which),
                            _ => terrain(k, pass, which, Some(grass)),
                        })
                    }).sum()
                }
            };
            let keep = |v| Some(wgpu::RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } });
            let keep_depth = || Some(wgpu::RenderPassDepthStencilAttachment { view: &self.depth_v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: None });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("906 Clutter Standard key 4 depth"),
                    depth_stencil_attachment: keep_depth(),
                    ..Default::default()
                });
                if let Err(e) = record(&mut pass, STANDARD_DEPTH) {
                    self.refusals.refuse("clutter", "frame", frame, &e.to_string());
                }
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("906 Clutter foliage key 4 prepass + key 1 opaque"),
                color_attachments: &[keep(&self.hdr_v), keep(&self.normal_v)],
                depth_stencil_attachment: keep_depth(),
                ..Default::default()
            });
            for which in [PREPASS, OPAQUE, STANDARD_COLOUR] {
                if let Err(e) = record(&mut pass, which) {
                    self.refusals.refuse("clutter", "frame", frame, &e.to_string());
                }
            }
        }
        gpu_trace::end(&mut encoder, gpu_trace::Pass::Clutter);
        gpu_trace::end(&mut encoder, gpu_trace::Pass::Grass);
        bench_targets!(encoder, "clutter_hdr" => &self.hdr, "clutter_depth" => self.depth_v.texture(), "clutter_normal" => self.normal_v.texture());
        // Part 2a (grass, Clutter) goes to a finisher now; ASSAO, PPR and water follow as the
        // rest of segment 2. Same commands, same order, one queue (D2R_SPLIT_SEG2=0 off).
        if super::submit::split_seg2() && !super::submit::ab_off("seg2", frame) {
            self.finisher.push_tag(std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") })), super::submit::TAG_SEG2A);
        }
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Assao);
        let mut assao_linear: Option<wgpu::TextureView> = None;
        let mut monster_dither = false;
        let fading_window = |k: &str| {
            Some(super::roof_ghost::Fading {
                standard: self.bound_models.get(k)?,
                alpha: self.bound_alpha.get(k),
                #[cfg(feature = "map-scene")]
                foliage: self.bound_foliage.get(k).zip(self.foliage_shared.as_deref()),
            })
        };
        let has_roof_ghost = self.bound_models.keys().any(|k| fading_window(k).is_some_and(|w| w.fades()));
        self.assao.encode_with_linear_depth(&queue, &mut encoder, &f.projection, |encoder, linear| {
            assao_linear = Some(linear.view.clone());
            if has_roof_ghost {
                super::roof_ghost::RoofGhost::dither(
                    &queue,
                    encoder,
                    self.bound_models.keys().filter_map(|k| fading_window(k).filter(|w| w.fades())),
                    &linear,
                    &self.depth_v,
                );
            }
            if let Some(cows) = &self.cows {
                monster_dither = cows.record_ghost_dither(&queue, encoder, linear, &self.depth_v);
            }
        })?;
        gpu_trace::end(&mut encoder, gpu_trace::Pass::Assao);
        bench_targets!(encoder, "assao_hdr" => &self.hdr);
        let assao_linear_usable = assao_linear.filter(|_| {
            liquid_depth_reusable(has_roof_ghost, monster_dither, self.assao.depth_range() == Some(crate::zoom_depth::range()))
        });
        let mut water_lava_linear: Option<wgpu::TextureView> = None;
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Ppr);
        if self.args.ppr {
            if self.census.is_none() && self.census_job.as_ref().is_some_and(|j| j.is_finished()) {
                // B10b site 31: without the region census there are no region PPR planes (one line, counted).
                match self.census_job.take().unwrap().join() {
                    Ok(Ok(c)) => self.census = Some(c),
                    Ok(Err(e)) => {
                        self.refusals.refuse("ppr_census", "region", frame, &e);
                    }
                    Err(_) => {
                        self.refusals.refuse("ppr_census", "region", frame, &"893 census worker panicked");
                    }
                }
            }
            // 908 generated: the planes of the applied windows (map_pieces) instead of the region census.
            let placed: Option<&[rp::PlacedPlanes]> = match &self.generated {
                Some(g) => Some(g.scene.placed_planes()),
                None => self.census.as_ref().map(|c| c.placed.as_slice()),
            };
            if let (Some(placed), Some((k, _))) = (placed, drawn.first()) {
                let w = &self.bound[k];
                let bank: std::borrow::Cow<[u8]> = match frame_banks.get(k) {
                    Some(b) => b.as_slice().into(),
                    None => self.env.bank(w.original_bank(), f)?.into(),
                };
                // B10b site 32: plane rows that fail for this frame skip the PPR pass (one line per episode).
                match refl::collect_frame(placed, &bank) {
                    Ok(col) => {
                        let need_water_or_lava = self.water_materials.is_some() || self.lava.pass.is_some();
                        if should_skip_empty_ppr(ppr_skip_empty_on(), col.records.is_empty(), need_water_or_lava, assao_linear_usable.is_some()) {
                            if need_water_or_lava {
                                water_lava_linear = assao_linear_usable;
                            }
                        } else {
                            if self.refl_gpu.is_none() {
                                let [_, t37] = w.lit_images()?;
                                self.refl_gpu = Some(refl::MapReflections::new(&device, &self.refl_programs, &self.normal_v, &self.depth_v, &t37.1)?);
                            }
                            match refl::frame_rows(&bank, &col) {
                                Ok(rows) => {
                                    let g = self.refl_gpu.as_ref().unwrap();
                                    g.write(&queue, &rows);
                                    match ppr_after_write(g.is_empty(), need_water_or_lava) {
                                        PprWork::Full => {
                                            g.encode(&mut encoder, &self.hdr, &self.hdr_v, None)?; // HDR_PAIR FIRST FLIP (perf: target 0 is current here; later passes take hdr_now)
                                            water_lava_linear = Some(g.linear_depth_view().clone());
                                        }
                                        PprWork::LinearizeOnly => {
                                            g.encode_linearize_only(&mut encoder, None);
                                            water_lava_linear = Some(g.linear_depth_view().clone());
                                        }
                                        PprWork::None => {}
                                    }
                                }
                                Err(e) => {
                                    self.refusals.refuse("ppr_rows", "frame", frame, &e);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        self.refusals.refuse("ppr_rows", "frame", frame, &e);
                    }
                }
            }
        }
        gpu_trace::end(&mut encoder, gpu_trace::Pass::Ppr);
        bench_targets!(encoder, "ppr_hdr" => &hdr_now(&self.hdr, &self.hdr_v).0);
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Water);
        // Pass 0x400000 after the opaque passes and PPR: t38 = the original linearized depth of
        // this frame (PPR or shared ASSAO linearize), t43 = one copy of the HDR scene colour. Without PPR this frame: no water draw.
        if let (Some(wp), Some(linear)) = (self.water_materials.as_mut(), water_lava_linear.as_ref()) {
            let (hdr, hdr_v) = hdr_now(&self.hdr, &self.hdr_v);
            match wp.encode(&device, &mut encoder, &hdr, &hdr_v, &self.normal_v, &self.depth_v, linear) {
                Ok(n) if wp.frames_drawn() == 1 => println!("906 water first frame: {n} section draws of {} placements", wp.placements()),
                Ok(_) => {}
                Err(e) => {
                    println!("906 water WITHHELD (encode: {e})");
                    self.water_materials = None;
                }
            }
        }
        // The lava draw after the water draw, same linear depth (t38); without PPR no lava draw.
        bench_targets!(encoder, "water_hdr" => &hdr_now(&self.hdr, &self.hdr_v).0);
        if self.lava.pass.is_some() {
            let (_lava_hdr, lava_hdr_view) = hdr_now(&self.hdr, &self.hdr_v);
            self.lava.encode(&device, &mut encoder, &lava_hdr_view, &self.normal_v, &self.depth_v, water_lava_linear.as_ref());
        }
        // The glass draws queued by the props pass, after the water and lava draws (t43 = a copy of the
        // HDR scene colour here); no PPR input.
        {
            bench_targets!(encoder, "lava_hdr" => &hdr_now(&self.hdr, &self.hdr_v).0);
            let (hdr, hdr_v) = hdr_now(&self.hdr, &self.hdr_v);
            self.glass.encode(&device, &mut encoder, &hdr, &hdr_v, &self.depth_v);
        }
        bench_targets!(encoder, "glass_hdr" => &hdr_now(&self.hdr, &self.hdr_v).0);
        gpu_trace::end(&mut encoder, gpu_trace::Pass::Water);
        self.finisher.push(std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") }))); // segment 2 = grass, AO, reflections
        mark!(10);
        // parts 2f HOOK: GrungeMaterial decals: weighted pass key 2 + original resolve, after the
        // Standard props and before the foliage weighted pass (host order; D2R_GRUNGE=0 off).
        {
            let list = drawn_models.iter().filter_map(|(k, _)| self.bound_alpha.get(k));
            let _h = d2r_assets::hitch::span("enc grunge");
            let (hdr, hdr_v) = hdr_now(&self.hdr, &self.hdr_v);
            self.weighted.begin(&device, &queue, &hdr);
            if let Err(e) = crate::map_grunge::encode(&device, &queue, &mut encoder, &hdr, &hdr_v, &self.depth_v, list) {
                self.refusals.refuse("grunge", "frame", frame, &e.to_string());
            }
        }
        bench_targets!(encoder, "grunge_hdr" => &hdr_now(&self.hdr, &self.hdr_v).0);
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Foliage);
        #[cfg(feature = "map-scene")]
        if let Some(fs) = &self.foliage_shared {
            // Keys and staging moved before the Standard props pass (same keys, same staging).
            // grassloop trace (D2R_GRASS_TRACE=1): host window, its foliage binding and staging per frame.
            if crate::map_grass::frame_grass::trace() {
                let host = self.grass_dom.as_ref().and_then(|g| g.frame_grass()).and_then(|fg| fg.host_key());
                eprintln!("grass scene frame {frame} s {:.4} models {} foliage {} host {host:?} host_foliage_bound {} host_staged {}", f.seconds, drawn_models.len(), foliage_keys.len(),
                    host.as_ref().is_some_and(|k| self.bound_foliage.contains_key(k)), staged_clutter_donor(host.as_deref(), &foliage_keys, &foliage_caster_keys, false).is_some());
            }
            let list: Vec<&fo::FoliageWindow> = foliage_keys.iter().map(|k| &self.bound_foliage[k]).collect();
            if !list.is_empty() {
                // Each window's Clutter draws in the same OIT pass, after the region Foliage.
                // `clutter_keys` MUST be the foliage key list `list` was built from (`foliage_keys` since
                // bush), not the frame-scope `keys` of all tiles. The OIT pass runs after the terrain
                // colour pass, so clutter is recorded after it.
                let clutter_keys: &[String] = &foliage_keys;
                let (bg, gdom, bf) = (&self.bound_grass, &self.grass_dom, &self.bound_foliage);
                let mut clutter = |pass: &mut wgpu::RenderPass<'_>| -> crate::Result<usize> {
                    let Some(gdom) = gdom else { return Ok(0) };
                    // In frame mode the frame square's Clutter draws once, with the
                    // host window's Foliage resources (else the first listed window's); the windows bind none.
                    if let Some(fg) = gdom.frame_grass() {
                        let foliage = staged_clutter_donor(fg.host_key().as_deref(), clutter_keys, &foliage_caster_keys, true)
                            .and_then(|k| bf.get(k));
                        return foliage.map_or(Ok(0), |w| fg.record_clutter(gdom, &device, pass, w, fs));
                    }
                    clutter_keys.iter().filter_map(|k| Some(bg.get(k)?.record_clutter(gdom, &device, pass, bf.get(k)?, fs))).sum()
                };
                let _h = d2r_assets::hitch::span("enc foliage OIT");
                let (hdr, hdr_v) = hdr_now(&self.hdr, &self.hdr_v);
                r.foliage_draws = fs.encode_with(&mut encoder, &list, &hdr, &hdr_v, &self.depth_v, None, &mut clutter)?;
                if let Some(trace) = &mut bench {
                    trace.foliage_oit = foliage_keys.iter().zip(&list).map(|(k, w)| (k.clone(), w.gpu.draw_count())).collect();
                }
            }
            r.missing_foliage = visible.iter().filter(|k| self.bound.contains_key(*k) && src.prepared.get(*k).and_then(|c| c.foliage.as_ref()).map_or(true, |g| g.is_ok()) && !self.bound_foliage.contains_key(*k)).count();
        }
        gpu_trace::end(&mut encoder, gpu_trace::Pass::Foliage);
        bench_targets!(encoder, "foliage_oit_hdr" => &hdr_now(&self.hdr, &self.hdr_v).0);
        { let _h = d2r_assets::hitch::span("finisher push segment 3"); self.finisher.push(std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") }))); } // segment 3 = foliage OIT; hitch HOOK: span
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Hair);
        // The player hair weighted pass 0x2 + original resolve (needs the ASSAO t42).
        // The player hair resolve copies and resolves only the projected
        // world box around the player (D2R_HAIR_RECT=0: full target).
        // When the other passes flipped an odd number of times last frame,
        // the hair resolve flips too (full screen, no copy) so the frame ends in o0 without the copy back.
        let hair_flips = crate::hdr_pair::views().is_some() && OTHER_FLIPS.load(std::sync::atomic::Ordering::Relaxed) % 2 == 1;
        let flips_before_hair = crate::hdr_pair::flips();
        {
            let rect = crate::rect::hair_box().filter(|_| !hair_flips).and_then(|(r, h)| crate::rect::project_box(&f.view, &f.projection, [self.hdr.width(), self.hdr.height()], self.unit_at.unwrap_or(focus), r, h));
            static SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if let Some(r) = rect.filter(|_| !SHOWN.swap(true, std::sync::atomic::Ordering::Relaxed)) {
                println!("906 frame {frame}: HAIR_RECT first rect {r:?} at player {:?}", self.unit_at.unwrap_or(focus));
            }
            crate::rect::set_hair(rect);
        }
        if !self.hide_avatar_dead && let Some(h) = self.player_actor.as_mut().and_then(|a| a.active_actor_mut().hair_mut()) {
            // B10b site 34: a failing hair pass is skipped for this frame (one line per episode).
            let _h = d2r_assets::hitch::span("enc player hair weighted");
            let (hdr, hdr_v) = hdr_now(&self.hdr, &self.hdr_v);
            let weighted = h.encode_weighted(&device, &queue, &mut encoder, &hdr, &hdr_v, &self.depth_v, self.assao.ao_view());
            bench_scene_trace::weighted(&mut bench, weighted.as_ref().ok().copied());
            if let Err(e) = weighted {
                self.refusals.refuse("player_hair", "player", frame, &e);
            }
        }
        HAIR_DID_FLIP.store(crate::hdr_pair::flips() - flips_before_hair, std::sync::atomic::Ordering::Relaxed); // read at the pair finish below (outside the bundles particle overlap scope)
        if let Some(c) = self.cows.as_mut() {
            // The cows' weighted fur pass 0x2, one shared OIT pair + one resolve after the player's (HOST POLICY).
            let _h = d2r_assets::hitch::span("enc monster fur weighted");
            let (hdr, hdr_v) = hdr_now(&self.hdr, &self.hdr_v);
            if let Err(e) = c.encode_fur_weighted(&device, &queue, &mut encoder, &hdr, &hdr_v, &self.depth_v, self.assao.ao_view()) {
                self.refusals.refuse("cow_fur", "monster", frame, &e);
            }
            if c.ghosts_seen() {
                self.weighted.flush(&mut encoder)?;
            }
            c.ghost_colour(&mut encoder, self.depth_v.texture(), eye, || hdr_now(&self.hdr, &self.hdr_v))?;
        }
        if let Some(o) = self.others.as_mut() {
            if o.ethereal_seen(self.weapons.as_ref()) {
                self.weighted.flush(&mut encoder)?;
            }
            let (hdr, hdr_v) = hdr_now(&self.hdr, &self.hdr_v);
            if let Err(e) = o.encode_ethereal(&device, &queue, &mut encoder, &hdr, &hdr_v, &self.depth_v, self.weapons.as_ref()) {
                self.refusals.refuse("ethereal", "equip", frame, &e);
            }
        }
        let fading_window = |k: &str| {
            Some(super::roof_ghost::Fading {
                standard: self.bound_models.get(k)?,
                alpha: self.bound_alpha.get(k),
                #[cfg(feature = "map-scene")]
                foliage: self.bound_foliage.get(k).zip(self.foliage_shared.as_deref()),
            })
        };
        if drawn_models.iter().any(|(k, _)| fading_window(k).is_some_and(|w| w.fades())) {
            self.weighted.flush(&mut encoder)?;
            let (hdr, hdr_v) = hdr_now(&self.hdr, &self.hdr_v);
            let windows: Vec<_> = drawn_models.iter().filter_map(|(k, offs)| Some((fading_window(k)?, offs.as_slice()))).collect();
            if let Err(e) = self.roof_ghost.encode(&device, &queue, &mut encoder, &windows, self.depth_v.texture(), &hdr, &hdr_v) {
                self.refusals.refuse("roof_ghost", "roof", frame, &e);
            }
        }
        if drawn_models.iter().any(|(k, _)| self.bound_models[k].has_transparent() || self.bound_models[k].has_highlight()) {
            self.weighted.flush(&mut encoder)?;
            let (_hdr, hdr_v) = hdr_now(&self.hdr, &self.hdr_v);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("1204 semi-transparent hut walls & warp highlight"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &hdr_v,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.normal_v,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_v,
                    depth_ops: None,
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for (k, offs) in &drawn_models {
                self.bound_models[k].record_transparent(&mut pass, offs);
                self.bound_models[k].record_highlight(&mut pass, offs);
            }
        }
        gpu_trace::end(&mut encoder, gpu_trace::Pass::Hair);
        static PROBE_N: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        let copy_probe = *PROBE_N.get_or_init(|| std::env::var("D2R_COPY_PROBE").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0));
        let warlock_outline_inactive = !(crate::warlock_gpu::outline_enabled()
            && !self.warlock_outline_withheld
            && self.frontend.as_ref().is_some_and(|fe| fe.warlock_outline_info().is_some()));
        let late_ptc = pending_enc_tx.is_some()
            && early_particles::LateEligibility {
                late_switch: early_particles::late_on(frame),
                late_end_allowed: self.late_end_allowed,
                early_submit: self.sr.is_some() || self.submit_before_present,
                finisher_early: self.finisher.early(),
                frame_end_ab_off: super::submit::ab_off("frame_end", frame),
                warlock_outline_inactive,
                copy_probe_zero: copy_probe == 0,
                body_none: body.is_none(),
                support_none: support.is_none(),
                bench_none: bench.is_none(),
                bench_pass_none: self.bench_pass.is_none(),
                pass_trace_none: pass_trace.is_none(),
                grass_trace_none: grass_trace.is_none(),
                war_cry_trace_off: !crate::classfx::war_cry_trace::enabled(),
                shadow_readback_none: !shadow_trace::shadow_trace_enabled(),
                contact_readback_none: contact_readback.is_none(),
            }
            .eligible();
        let war_cry_frame;
        let particles_late;
        if late_ptc {
            self.weighted.end(&mut encoder)?;
            let enc_tx = pending_enc_tx.take().expect("late particle encode channel");
            self.finisher.push_tag(
                std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") })),
                super::submit::TAG_HAIR,
            );
            let belt_slot = self.finisher.reserve(super::submit::TAG_BELT)?;
            let ptc_slot = self.finisher.reserve(super::submit::TAG_PARTICLES)?;
            let ts_particles = gpu_trace::reserve_pass(gpu_trace::Pass::Particles);
            let (hdr, hdr_v) = hdr_now(&self.hdr, &self.hdr_v);
            let hair_did_flip = HAIR_DID_FLIP.load(std::sync::atomic::Ordering::Relaxed);
            let _ = enc_tx.send(early_particles::EncodeGo::Late(early_particles::LateEncode {
                belt_slot,
                ptc_slot,
                hdr,
                hdr_v,
                depth_v: self.depth_v.clone(),
                caster_depth: self.caster_depth.clone(),
                ts_particles,
                hair_did_flip,
            }));
            mark!(11);
            war_cry_frame = None;
            r.particle_draws = self.last_particle_draws;
            particles_late = true;
        } else {
            if let Some(enc_tx) = pending_enc_tx.take() {
                let _ = enc_tx.send(early_particles::EncodeGo::Sync);
            }
            let particles = self.join_particles_sync()?;
            if particles.is_some()
                && let Some(e) = crate::frame_upload::take_worker()
            {
                self.finisher.push_tag(e, super::submit::TAG_BELT);
            }
            mark!(11);
            gpu_trace::begin(&mut encoder, gpu_trace::Pass::Particles);
            {
                let (draws, st, mut gst) = match particles {
                    Some(r) => r,
                    None => {
                        if !joined_prev_late {
                            self.last_particle_wait_us = 0;
                        }
                        let streams = self.p_gpu.late_streams();
                        if let Some(bg) = self.castbg.as_mut().filter(|_| !mp::castbg::hold(src.first_frame, streams)) {
                            if bg.poll(&device, &queue, &self.args.root, &mut self.p_streamer, &mut self.p_gpu, &f.projection, self.player_actor.as_mut()) {
                                self.castbg = None;
                            }
                        }
                        particles_cpu(&mut self.p_streamer, &mut self.p_gpu, &mut self.p_lit_images, &self.bound, &self.env, &self.args.root, &drawn, &frame_banks, self.light_bytes.as_deref(), &device, &queue, f, now, atmosphere_exposure, self.unit_at, &sync_stats, selected_particles.take())?
                    }
                };
                self.p_slots = [gst.slots_live as u64, gst.ring_cap as u64, gst.groups as u64];
                let released = self.p_gpu.take_released();
                if !released.is_empty() {
                    self.dropper.drop_after_frame(frame, released);
                }
                {
                    use crate::frame_trace::{Slot, add};
                    add(Slot::ParticleDraws, draws.len() as u64);
                    add(Slot::ParticleGpuDraws, gst.slots_live as u64);
                    add(Slot::ParticleExportNs, (gst.export_ms * 1e6) as u64);
                    add(Slot::ParticleWriteNs, (gst.write_ms * 1e6) as u64);
                    add(Slot::ParticleBendDraws, gst.bend_draws as u64);
                    add(Slot::ParticleVbWrites, gst.atlas_vb_writes as u64);
                    add(Slot::ParticleLitDraws, gst.lit_draws as u64);
                }
                self.refusals.count("particle_draw", gst.refused_draws as u64, gst.refused_episodes, frame);
                let trace_start = Instant::now();
                let (hdr, hdr_v) = hdr_now(&self.hdr, &self.hdr_v);
                if crate::classfx::war_cry_trace::enabled() {
                    let live = self.p_streamer.casts.iter().map(|fx| (fx.serial(), fx.report.war_cry_trace_cast));
                    gst.war_cry_frame = crate::classfx::war_cry_trace::Frame::collect(live, draws.iter().map(|d| d.instance));
                }
                bench_targets!(encoder, "pre_particles_hdr" => &hdr, "pre_particles_depth" => self.depth_v.texture());
                if let Err(e) = self.p_gpu.encode_with_caster_depth(&mut encoder, &hdr, &hdr_v, &self.depth_v, self.caster_depth.as_ref(), None, &mut gst) {
                    self.refusals.refuse("particle_pass", "particles", frame, &e);
                }
                self.weighted.end(&mut encoder)?;
                bench_targets!(encoder, "post_particles_hdr" => &hdr_now(&self.hdr, &self.hdr_v).0);
                crate::frame_trace::add_since(crate::frame_trace::Slot::ParticleEncodeNs, trace_start);
                war_cry_frame = gst.war_cry_frame.take();
                self.last_particle_draws = st.draws;
                r.particle_draws = st.draws;
                self.dropper.drop_after_frame(frame, draws);
            }
            {
                let takes_pair = self.sr.is_none() && self.render_scaler.is_none() && self.display.takes_pair();
                let flips = if takes_pair { crate::hdr_pair::flips() } else { crate::hdr_pair::finish_frame(&mut encoder) };
                OTHER_FLIPS.store(flips - HAIR_DID_FLIP.load(std::sync::atomic::Ordering::Relaxed), std::sync::atomic::Ordering::Relaxed);
                static LAST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
                if crate::hdr_pair::views().is_some() && LAST.swap(flips, std::sync::atomic::Ordering::Relaxed) != flips {
                    println!("906 frame {frame}: HDR_PINGPONG {flips} flips ({})", if flips % 2 == 1 && !takes_pair { "one copy back into o0" } else { "no copy" });
                }
            }
            gpu_trace::end(&mut encoder, gpu_trace::Pass::Particles);
            particles_late = false;
        }
        if !particles_late {
            if crate::warlock_gpu::outline_enabled() && !self.warlock_outline_withheld {
                if let Some(fe) = self.frontend.as_ref() {
                    if let Some((def, state)) = fe.warlock_outline_info() {
                        let needs_init = self
                            .warlock_outline
                            .as_ref()
                            .is_none_or(|p| p.hdr_format() != self.hdr.format());
                        if needs_init {
                            match crate::warlock_gpu::WarlockOutlinePass::new(
                                &self.dev.owner,
                                &self.args.root,
                                &self.standard_pipeline,
                                self.hdr.format(),
                                def,
                            ) {
                                Ok(pass) => self.warlock_outline = Some(pass),
                                Err(e) => {
                                    println!("warlock outline WITHHELD ({e})");
                                    self.warlock_outline_withheld = true;
                                }
                            }
                        }
                        if let Some(outline) = self.warlock_outline.as_mut() {
                            let (cur_hdr, cur_hdr_v) = hdr_now(&self.hdr, &self.hdr_v);
                            if let Err(e) = outline.encode(
                                &device,
                                &queue,
                                &mut encoder,
                                &cur_hdr,
                                &cur_hdr_v,
                                &self.depth_v,
                                f.seconds,
                                0.0,
                                def,
                                Some(state),
                                |pass, pipe, ps_group| fe.record_warlock_outline(pass, pipe, ps_group),
                            ) {
                                println!("warlock outline encode WITHHELD ({e})");
                                self.warlock_outline_withheld = true;
                            }
                        }
                    }
                }
            }
            if copy_probe > 0 {
                let hdr_size = self.hdr.size();
                let hdr_format = self.hdr.format();
                if self.copy_probe_tex.as_ref().is_none_or(|t| t.size() != hdr_size || t.format() != hdr_format) {
                    println!("906 COPY_PROBE {copy_probe} HDR copies per frame (diagnostic, timed as gpu_probe_ms)");
                    self.copy_probe_tex = Some(device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("perf HDR copy probe"),
                        size: hdr_size,
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: hdr_format,
                        usage: wgpu::TextureUsages::COPY_DST,
                        texture_binding_view_dimension: None,
                        view_formats: &[],
                    }));
                }
                if let Some(t) = self.copy_probe_tex.as_ref() {
                    gpu_trace::begin(&mut encoder, gpu_trace::Pass::Probe);
                    for _ in 0..copy_probe {
                        encoder.copy_texture_to_texture(self.hdr.as_image_copy(), t.as_image_copy(), hdr_size);
                    }
                    gpu_trace::end(&mut encoder, gpu_trace::Pass::Probe);
                }
            }
            self.finisher.push(std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") })));
        }
        // SR between the scene (render size) and the display chain (output size): the
        // inputs segment, one submit of segments 0-4, the NGX evaluation on the queue, then the
        // display chain reads the SR output.
        let mut caller_submission = None;
        let sr_submitted = if let Some(sr) = self.sr.as_mut() {
            sr.encode_inputs(&queue, &mut encoder, &self.hdr);
            // The player's, the cows' and the Hydra heads' original velocity draws over the stage A vectors.
            {
                let (player, cows, heads) = (self.player_actor.as_mut(), self.cows.as_mut(), &mut self.hydra_heads);
                sr.record_velocity(&mut encoder, &self.depth_v, |pass| {
                    player.map_or(0, |a| a.active_actor_mut().velocity_slot.record(pass)) + cows.map_or(0, |c| c.record_velocity(pass)) + heads.record_velocity(pass)
                });
            }
            self.finisher.push(std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") })));
            let p0 = Instant::now();
            let commands = WorkerColour::collect(worker.as_mut(), &mut self.finisher, ||
                Self::body_output_scope(frame, self.support_lease, &self.display.output))?;
            let ft = self.finisher.last_timing();
            r.fin = [ft.queue_ms, ft.wall_ms, ft.cycles as f64 / cycles_per_ms()];
            let collected_scene_segments = !commands.is_empty();
            let command = queue.submit(commands).ok_or("pre-SR scene submission failed")?;
            if body.is_some() { caller_submission = body_submission::Submission::caller(collected_scene_segments, command); }
            if let Some(c) = self.cows.as_mut() { c.recall_upload(); }
            if let Some(a) = self.player_actor.as_mut() { a.active_actor_mut().recall_upload(); }
            if let Some(a) = self.connected_hero.actor_mut() { a.recall_upload(); }
            sr.evaluate(&self.hdr);
            r.submit_ms = ms(p0.elapsed());
            true
        } else {
            false
        };
        let trace_start = Instant::now();
        // The display chain as segments of its own when the frame's segments are
        // collected after the present callback (the path without SR and without submit_before_present).
        let display_split = if !sr_submitted && !self.submit_before_present && !super::submit::ab_off("final", frame) { super::submit::split_final() } else { 0 };
        self.display.sync_sharpening(&queue); // Live Sharpening / Brightness / Color Blind rows (no-op unless changed)
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Display);
        if let Some(scaler) = self.render_scaler.as_ref() {
            scaler.encode(&mut encoder);
        }
        if let Some(trace) = &mut pass_trace {
            let cur_hdr = hdr_now(&self.hdr, &self.hdr_v).0;
            let (hdr, depth) = match (&self.sr, &self.render_scaler) {
                (Some(sr), _) => (sr.output(), sr.depth_out()),
                (None, Some(sc)) => (sc.output(), sc.depth_out()),
                (None, None) => (&cur_hdr, self.depth_v.texture()),
            };
            trace.copy(&mut encoder, "display_hdr", hdr);
            trace.copy(&mut encoder, "display_depth", depth);
        }
        self.display.encode_with_atmosphere_at(&mut encoder, &self.atmosphere, !particles_late)?;
        let bloomed = self.display.bloomed_at(!particles_late);
        bench_targets!(encoder, "bloom_scene" => &bloomed,
            "linear_depth" => &self.atmosphere.linear_depth, "pre_smaa" => self.display.aa_target());
        gpu_trace::end(&mut encoder, gpu_trace::Pass::Display);
        if display_split >= 2 {
            self.finisher.push_tag(std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") })), super::submit::TAG_DISPLAY);
        }
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Smaa);
        let smaa_frame = self.smaa.encode(&queue, &mut encoder)?; // 925 HOOK: original SMAA after the tonemap
        if let Some(trace) = &mut pass_trace {
            if smaa_frame.is_some() {
                trace.unavailable("smaa_history", "private SMAA bindings");
                trace.copy(&mut encoder, "post_smaa", self.display.aa_target());
            } else {
                trace.unavailable("smaa_history", "SMAA disabled");
                trace.unavailable("post_smaa", "SMAA disabled");
            }
        }
        if let Some(trace) = &mut bench { trace.smaa = smaa_frame; }
        let direct = pass_trace.is_none() && crate::final_direct::offer(|| self.display.final_pass());
        if !direct {
            self.display.encode_final(&mut encoder);
        }
        bench_targets!(encoder, "final_output" => &self.display.output);
        gpu_trace::end(&mut encoder, gpu_trace::Pass::Smaa);
        crate::frame_trace::add_since(crate::frame_trace::Slot::DisplaySmaaNs, trace_start);
        if display_split >= 1 {
            let tag = if display_split >= 2 { super::submit::TAG_SMAA } else { super::submit::TAG_DISPLAY };
            self.finisher.push_tag(std::mem::replace(&mut encoder, device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("906 frame segment") })), tag);
        }
        let frame_end_ts = |this: &Self, encoder: &mut wgpu::CommandEncoder| {
            if let (Some(ts), Some(s)) = (&this.ts, ts_slot) {
                drop(encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("906 frame end timestamp"),
                    timestamp_writes: Some(wgpu::ComputePassTimestampWrites { query_set: &ts.set, beginning_of_pass_write_index: None, end_of_pass_write_index: Some(2 * s as u32 + 1) }),
                }));
                encoder.resolve_query_set(&ts.set, 2 * s as u32..2 * s as u32 + 2, &ts.resolve, wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT * s as u64);
                encoder.copy_buffer_to_buffer(&ts.resolve, wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT * s as u64, &ts.readback[s], 0, 16);
            }
        };
        if !direct {
            frame_end_ts(self, &mut encoder);
        }
        // A present hook that submits by itself (DLSS NR on:
        // `submit_frame` sends the display segment, then the NGX evaluation) came before the
        // segments 0-4 below, so the display chain and NR of frame N read the HDR, depth and velocity
        // of frame N-1 and the frame-end stamp preceded the start stamp. With
        // `submit_before_present` the finished segments 0-4 are collected and submitted first (as the
        // 907 host did before `apply`). Off (the NR-off path): one submission at the end, unchanged.
        let early = if sr_submitted {
            true // Segments 0-4 went out before the SR evaluation
        } else if self.submit_before_present {
            let p0 = Instant::now();
            let commands = WorkerColour::collect(worker.as_mut(), &mut self.finisher, ||
                Self::body_output_scope(frame, self.support_lease, &self.display.output))?;
            let ft = self.finisher.last_timing();
            r.fin = [ft.queue_ms, ft.wall_ms, ft.cycles as f64 / cycles_per_ms()];
            let collected_scene_segments = !commands.is_empty();
            let command = queue.submit(commands).ok_or("pre-present scene submission failed")?;
            if body.is_some() { caller_submission = body_submission::Submission::caller(collected_scene_segments, command); }
            self.confirm_actor_uploads();
            r.submit_ms = ms(p0.elapsed());
            true
        } else {
            false
        };
        // NR begins here (NR input copies + NGX evaluate); its end mark is the first command of the
        // readers encoder (main.rs). `encoder` is now the frame's last-submitted buffer: resolve into it.
        gpu_trace::begin(&mut encoder, gpu_trace::Pass::Nr);
        let trace_start = Instant::now();
        #[cfg(feature = "dlss-nr")]
        if let Some((_, reset)) = nr_motion.as_ref() {
            let (mut player, mut cows, heads) = (self.player_actor.as_mut(), self.cows.as_mut(), &mut self.hydra_heads);
            let mut draw = |pass: &mut wgpu::RenderPass<'_>| {
                player.as_mut().map_or(0, |a| a.active_actor_mut().velocity_slot.record(pass))
                    + cows.as_mut().map_or(0, |c| c.record_velocity(pass))
                    + heads.record_velocity(pass)
            };
            present(&device, &queue, &mut encoder, &self.display.output, super::gameplay_nr::SceneInputs {
                camera: f, ordinal: frame, depth: &self.depth_v, reset: *reset, draw_actors: Some(&mut draw),
            });
        } else {
            present(&device, &queue, &mut encoder, &self.display.output, super::gameplay_nr::SceneInputs {
                camera: f, ordinal: frame, depth: &self.depth_v, reset: false, draw_actors: None,
            });
        }
        #[cfg(not(feature = "dlss-nr"))]
        present(&device, &queue, &mut encoder, &self.display.output, super::gameplay_nr::SceneInputs {
            camera: f, ordinal: frame, depth: &self.depth_v, reset: false, draw_actors: None,
        });
        if direct {
            crate::final_direct::settle(&mut encoder);
            frame_end_ts(self, &mut encoder);
        }
        let shadow_readback = shadow_trace::record(&device, &mut encoder, &self.shadow_targets,
            light.as_ref(), &hdr_now(&self.hdr, &self.hdr_v).1, &self.depth_v, &f.view, &f.projection,
            self.unit_at.unwrap_or(focus), |x, z| src.floor.sample(x, z), frame, clock,
            || json!({"fresh_secondary":secondary_shadow_frame.as_ref().map(|f|f.receipt()),
                "environment_now":self.env.receipt(),
                "caster":self.player_actor.as_ref().map(|a|a.active_actor().shadow_receipt()),
                "terrain_banks":shadow_receiver_banks}));
        crate::frame_trace::add_since(crate::frame_trace::Slot::PresentNs, trace_start);
        gpu_trace::resolve(&mut encoder);
        r.model_draws = model_coverage.recorded_draws;
        r.missing_models = model_coverage.required_current.iter().filter(|w| !model_coverage.windows.iter().any(|(x, rr, aa)| x == *w && rr == aa)).count();
        r.drawn = coverage.recorded_draws;
        r.t_encode_ms = ms(t_enc.elapsed());
        mark!(12);
        let late = self.late_end_allowed && !early && self.finisher.early() && !super::submit::ab_off("frame_end", frame)
            && body.is_none() && support.is_none() && war_cry_frame.is_none() && shadow_readback.is_none()
            && contact_readback.is_none() && bench.is_none() && self.bench_pass.is_none();
        if particles_late && !late {
            self.join_particles()?;
        }
        debug_assert!(!particles_late || late || !self.finisher.early());
        if late {
            self.finisher.flush_belt();
            crate::frame_upload::pause();
            self.confirm_actor_uploads();
            self.late_end = Some(LateEnd { frame, frame_seq, encoder: Some(encoder), coverage, model_coverage, ts_slot });
        } else {
            let p0 = Instant::now();
            let mut commands = Vec::new();
            // bundles HOOK cut 8: the frame encoder is finished before the wait for the segment submits (only its
            // submit must follow them; the submission order is unchanged). D2R_FINAL_FIRST=0: after the wait.
            let (finished, encoder) = if !early && crate::timeline::final_first() && !super::submit::ab_off("final", frame) {
                let _ = crate::timeline::hal_take();
                let tf = Instant::now();
                let c = encoder.finish();
                crate::frame_trace::add_since(crate::frame_trace::Slot::FinalFinishNs, tf);
                crate::timeline::ev_hal(frame, "final_finish", 1, crate::timeline::hal_take());
                (Some(c), None)
            } else {
                (None, Some(encoder))
            };
            if !early {
                let tw = Instant::now();
                commands = WorkerColour::collect(worker.as_mut(), &mut self.finisher, ||
                    Self::body_output_scope(frame, self.support_lease, &self.display.output))?;
                crate::frame_trace::add_since(crate::frame_trace::Slot::CollectWaitNs, tw);
                let ft = self.finisher.last_timing();
                crate::frame_trace::add(crate::frame_trace::Slot::FinQueueNs, (ft.queue_ms * 1e6) as u64);
                r.fin = [ft.queue_ms, ft.wall_ms, ft.cycles as f64 / cycles_per_ms()];
            }
            // collect_checked returns all scene buffers in caller-submit mode and none after a worker flush.
            // Test the collection before appending the final encoder, which can contain display work alone.
            let collected_scene_segments = !commands.is_empty();
            mark!(13);
            let trace_start = Instant::now();
            if let Some(encoder) = encoder {
                let _ = crate::timeline::hal_take();
                let tf = Instant::now();
                commands.push(encoder.finish());
                crate::frame_trace::add_since(crate::frame_trace::Slot::FinalFinishNs, tf);
                crate::timeline::ev_hal(frame, "final_finish", 0, crate::timeline::hal_take());
            }
            commands.extend(finished); // bundles HOOK cut 8
            let command = queue.submit(commands).ok_or("final frame submission failed")?;
            let coverage_submission = command.clone();
            if let (Some(t), Some(sample)) = (&self.bench_pass, pass_trace.or(grass_trace)) {
                t.submit(sample);
            }
            if let Some(trace) = war_cry_frame {
                trace.submitted(frame);
            }
            if !early && body.is_some() {
                caller_submission = body_submission::Submission::caller(collected_scene_segments, command);
            }
            self.confirm_actor_uploads();
            if let Some(readback) = shadow_readback {
                readback.finish(&device)?;
            }
            crate::timeline::ev("final_submit_end", 0);
            crate::frame_trace::add_since(crate::frame_trace::Slot::QueueSubmitNs, trace_start);
            let trace_start = Instant::now();
            frame_end!(self).after_submit(frame, coverage, model_coverage, ts_slot, coverage_submission);
            crate::frame_trace::add_since(crate::frame_trace::Slot::AfterSubmitNs, trace_start);
            r.submit_ms += ms(p0.elapsed()); // Plus the early submit
        }
        r.t_submit_ms = r.submit_ms;
        mark!(14);
        let w0 = Instant::now();
        let mut note_at = Duration::from_secs(5);
        while self.coverages.len() + usize::from(self.late_end.is_some()) > 2 {
            if self.coverages.front().is_some_and(|c| c.0.completed() && c.1.completed()) {
                self.coverages.pop_front();
                self.coverage_submissions.pop_front();
            } else {
                if w0.elapsed() > note_at {
                    // Keep waiting with one line every 5 s; a real hang is
                    // ended by the frame watchdog (FRAME_HANG_S), not by this wait.
                    println!("frame {frame}: frame completion callback not observed for {:.0} s; still waiting (frame watchdog {FRAME_HANG_S} s)", w0.elapsed().as_secs_f64());
                    note_at += Duration::from_secs(5);
                }
                let oldest = self.coverage_submissions.front().cloned();
                let _ = device.poll(wgpu::PollType::Wait {
                    submission_index: oldest,
                    timeout: Some(Duration::from_millis(5)),
                });
                if self.coverages.front().is_some_and(|c| !(c.0.completed() && c.1.completed())) {
                    std::thread::sleep(Duration::from_micros(250));
                }
            }
        }
        if let Some(ts) = self.ts.as_mut() {
            let done: Vec<(u64, usize)> = self.pending_gpu.iter().filter(|(_, s)| ts.ready[**s].load(Ordering::Acquire)).map(|(f, s)| (*f, *s)).collect();
            for (fr, s) in done {
                let (a, b) = {
                    let view = ts.readback[s].slice(..).get_mapped_range()?;
                    (u64::from_le_bytes(view[0..8].try_into()?), u64::from_le_bytes(view[8..16].try_into()?))
                };
                ts.readback[s].unmap();
                ts.busy[s] = false;
                ts.ready[s].store(false, Ordering::Release);
                self.pending_gpu.remove(&fr);
                if b > a {
                    let g = (b - a) as f64 * ts.period as f64 / 1e6;
                    self.gpu_times.insert(fr, g);
                    r.gpu_ms = Some(g);
                }
            }
        }
        r.bound = self.bound.len();
        r.uploads_pending = self.uploads.pending_count();
        r.cpu_scene_ms = ms(start.elapsed());
        mark!(15);
        d2r_assets::hitch::record("scene frame outside its phases", r.cpu_scene_ms - r.phases.iter().sum::<f64>());
        crate::frame_trace::end_frame(frame); // perf trace row (D2R_FRAME_TRACE=<csv>; timing only)
        let _ = (lap, lap_c);
        self.support_submitted = support.and_then(|s| s.submitted(self, src, frame, r.onscreen_missing));
        if self.support_submitted.is_some() {
            self.body_submitted = body.and_then(|mut b| {
                let submission = match worker {
                    Some(w) => w.finish(self.body_scope(frame)?),
                    None => caller_submission,
                };
                if let Some((segment, recorded)) = fitted_record {
                    b.join_fitted(current_fitted(self.support_lease, &self.display.output)?,
                        &segment, recorded, submission.as_ref()?);
                }
                b.submitted(submission)
            });
        }
        if let Some(b) = bench { b.finish(self, &drawn); }
        if let Some(readback) = contact_readback {
            readback.finish(&device)?;
        }
        Ok(r)
    }

    /// follow measurement (no behaviour change): for every visible window that is not bound,
    /// the stage it waits in this frame; an interval closes (one `missing_interval` event) when the
    /// window binds or leaves the visible set.
    pub fn track_missing(&mut self, src: &Source, visible: &[String], frame: u64) {
        /// A visible window unbound for this many frames gets a log line.
        const MISSING_LINE_FRAMES: u64 = 30;
        for k in visible.iter().filter(|k| !self.bound.contains_key(*k)) {
            let stage = if !src.rows.contains_key(k) {
                "not_catalogued"
            } else if src.released.contains(k) {
                "released"
            } else if !src.prepared.contains_key(k) {
                "preparing"
            } else if self.bind_inflight.contains_key(&(2, k.clone())) {
                // parts tbind: resident, terrain bind running on the 900 binder.
                "terrain_binding"
            } else if self.uploads.is_resident(k) {
                "resident_unbound"
            } else if self.upload_started.contains_key(k) {
                "uploading"
            } else {
                "upload_queued"
            };
            *self.missing_open.entry(k.clone()).or_insert_with(|| (frame, BTreeMap::new())).1.entry(stage).or_default() += 1;
            *self.missing_stage_frames.entry(stage).or_default() += 1;
        }
        let closed: Vec<String> = self.missing_open.keys().filter(|k| self.bound.contains_key(*k) || !visible.contains(*k)).cloned().collect();
        for k in closed {
            let (from, stages) = self.missing_open.remove(&k).unwrap();
            self.missing_intervals += 1;
            // A long hole names where its frames went (run r29 barbDt: the hero's window drew 5 s late
            // and the log did not say in which stage).
            if frame - from >= MISSING_LINE_FRAMES && !src.first_frame {
                println!("906 WINDOW missing {k} for {} frames up to frame {frame} ({}): frames by stage {stages:?}", frame - from, if self.bound.contains_key(&k) { "bound now" } else { "no longer visible" });
            }
            self.events.push(json!({"frame":frame,"event":"missing_interval","window":k,"from":from,"frames":frame - from,"bound":self.bound.contains_key(&k),"stages":stages}));
        }
    }

    /// Deterministically prepares, uploads and binds the initial demanded terrain and Standard
    /// windows before host frame 1 so cold benchmark captures start from an identical donor state.
    pub(super) fn prebind_initial_windows(&mut self, src: &mut Source, rig: &super::rig::Rig) -> Result<(), Any> {
        if src.desired.is_empty() {
            return Ok(());
        }
        let near = match rig.mode {
            super::rig::Mode::Gameplay(focus) => [focus[0], focus[2]],
            super::rig::Mode::Fly => [rig.cam.eye[0], rig.cam.eye[2]],
        };
        let mut ranked: Vec<(usize, Class, u64)> = src
            .tiles
            .iter()
            .enumerate()
            .filter(|(_, tile)| src.desired.contains_key(&tile.key))
            .map(|(i, _)| (i, Class::Visible, 0))
            .collect();
        crate::map_viewer::rank_visible_by_distance(&mut ranked, |i| src.tiles[i].bounds, near);
        let mut keys: Vec<String> = ranked.iter().map(|c| src.tiles[c.0].key.clone()).collect();
        for k in src.desired.keys() {
            if !keys.contains(k) {
                keys.push(k.clone());
            }
        }
        let wanted: BTreeSet<String> = keys.iter().cloned().collect();
        let t0 = Instant::now();
        let deadline = Duration::from_secs(60);
        let mut admitted = false;
        self.uploads.queue().set_eager(true);
        self.uploads.queue().set_loading(loading_flush_on());
        let mut sender = self.on_prepared_sender();
        loop {
            if t0.elapsed() > deadline {
                return Err(format!(
                    "prebind deadline exceeded after {:.1} s (prepared {}/{}, bound {}/{}, standard {}/{})",
                    t0.elapsed().as_secs_f64(),
                    keys.iter().filter(|k| src.prepared.contains_key(*k)).count(),
                    keys.len(),
                    keys.iter().filter(|k| self.bound.contains_key(*k)).count(),
                    keys.len(),
                    keys.iter().filter(|k| self.bound_models.contains_key(*k)).count(),
                    keys.len(),
                )
                .into());
            }
            let _ = self.dev.device.poll(wgpu::PollType::Poll);
            if let Some(tx) = &self.caster_warm {
                let arc_mode = demand_arc_caster_on();
                for k in &keys {
                    if let Some(r) = src.rows.get(k) {
                        if !self.caster_warm_sent.contains(k) {
                            let d = &r["provenance"]["bankDraws"];
                            if d.is_array() && !self.caster_pipe.gate.has(k) {
                                self.caster_warm_sent.insert(k.clone());
                                let msg = if arc_mode {
                                    (k.clone(), Arc::clone(r), Some("bankDraws"))
                                } else {
                                    (k.clone(), Arc::new(d.clone()), None)
                                };
                                let _ = tx.send(msg);
                            }
                        }
                    }
                }
            }
            if let Some(rx) = &self.caster_warm_rx {
                while let Ok((k, s, wms)) = rx.try_recv() {
                    super::caster_wait::warmed(&k);
                    self.events.push(json!({"frame":0,"event":"caster_warm","window":k,"draws":s.draws,"cull_misses":s.misses,"read_mib":s.read_bytes as f64 / 1048576.,"read_ms":s.read_ms,"warm_ms":wms,"on":"caster-prep thread"}));
                }
            }
            src.poll(0, 8, &mut sender)?;
            while let Ok((k, w, res)) = self.facts_rx.try_recv() {
                if let Some(c) = src.prepared.get_mut(&k)
                    && c.window == w
                {
                    if let Err(e) = &res {
                        self.events.push(json!({"frame":0,"window":k,"domain":"standard","refused":e}));
                    }
                    c.standard = Some(res);
                }
            }
            let all_prepared = keys.iter().all(|k| {
                src.prepared
                    .get(k)
                    .is_some_and(|c| c.prepared.is_some() && c.standard.is_some())
            });
            if all_prepared && !admitted {
                for k in &keys {
                    if self.bound.contains_key(k) || self.uploads.is_owned(k) {
                        continue;
                    }
                    if let Some(p) = src.prepared.get(k)
                        && let Some(prepared) = p.prepared.clone()
                    {
                        self.uploads.begin_cached(p.window.clone(), prepared)?;
                        self.upload_started.insert(k.clone(), Instant::now());
                    }
                }
                admitted = true;
            }
            if admitted {
                let mut budget = UploadBudget::priming(
                    Duration::from_millis(PRIMING_UPLOAD_MS),
                    1 << 30,
                    self.limits.chunk_bytes,
                )?;
                self.uploads.pump_first(&mut budget, &keys)?;
                let all_resident = keys
                    .iter()
                    .all(|k| self.bound.contains_key(k) || self.uploads.is_resident(k));
                if all_resident {
                    self.bind_resident(src, &wanted, 0)?;
                }
            }
            let all_bound = admitted
                && keys.iter().all(|k| {
                    let terrain_done =
                        self.bound.contains_key(k) || self.bind_refused.contains(&(2, k.clone()));
                    let needs_standard = src.prepared.get(k).is_some_and(|c| {
                        c.standard
                            .as_ref()
                            .is_some_and(|r| r.as_ref().is_ok_and(|f| !f.models.is_empty()))
                    });
                    let standard_done = !needs_standard
                        || self.bound_models.contains_key(k)
                        || self.bind_refused.contains(&(0, k.clone()));
                    terrain_done && standard_done
                })
                && !self
                    .bind_inflight
                    .keys()
                    .any(|(domain, k)| matches!(*domain, 0 | 2) && wanted.contains(k));
            if all_bound {
                let standard_n = keys.iter().filter(|k| self.bound_models.contains_key(*k)).count();
                println!(
                    "FRAMEBENCH prebind: {} initial windows bound (terrain={}, standard={}) in {:.1} ms before frame 1: {:?}",
                    keys.len(),
                    keys.iter().filter(|k| self.bound.contains_key(*k)).count(),
                    standard_n,
                    ms(t0.elapsed()),
                    keys,
                );
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn bind_resident(&mut self, src: &mut Source, wanted: &BTreeSet<String>, frame: u64) -> Result<(), Any> {
        let device = self.dev.device.clone();
        let queue = self.dev.queue.clone();
        // parts tbind (perf cause 3): the terrain bind (source checks incl. the SHA-256 of the
        // terrain views, 4-50 ms on bind frames) runs on the 900 binder thread; the frame thread
        // submits it and inserts the finished window below.
        // Bound synchronous frame-thread terrain binds during live gameplay so a burst of
        // level-seam windows finishing upload in the same frame cannot hitch the frame thread.
        // Loading/priming frames stay uncapped so the initial screen completes immediately.
        let inline_bind_cap = if src.first_frame || travel_loading() { 0 } else { terrain_bind_per_frame() };
        let mut inline_binds = 0usize;
        for w in self.uploads.resident_windows() {
            if self.bound.contains_key(&w.key) || !wanted.contains(&w.key) || self.bind_refused.contains(&(2, w.key.clone())) || self.bind_inflight.contains_key(&(2, w.key.clone())) {
                continue;
            }
            let Some((win, source, resident)) = self.uploads.resident(&w.key) else { continue };
            // D2R_TERRAIN_BINDER=1 binds on the 900 binder
            // thread; default (unset/0) binds inline on the frame thread as before.
            if !terrain_binder_on() {
                if inline_bind_cap > 0 && inline_binds >= inline_bind_cap {
                    break;
                }
                // B10b site 24: a window whose terrain bind fails stays unbound for this residency (counted as
                // missing; one line, counted) instead of ending the session.
                let t_bind = Instant::now();
                let tw = match t::TerrainWindow::bind(&device, &self.pipeline, resident, win, source, &self.ring) {
                    Ok(tw) => tw,
                    Err(e) => {
                        self.refusals.refuse("terrain_bind", &w.key, frame, &e);
                        self.events.push(json!({"frame":frame,"window":w.key,"domain":"terrain","refused":e.to_string()}));
                        self.bind_refused.insert((2, w.key.clone()));
                        continue;
                    }
                };
                inline_binds += 1;
                if let Some(i0) = self.upload_started.remove(&w.key) {
                    if src.first_frame { println!("906 primeline t {:.0} frame {frame}: terrain bound {} {:.0} ms after its upload began", crate::world_limits::t_ms(), w.key, ms(i0.elapsed())); } // loadperf timing only
                    if std::mem::take(&mut self.upload_seeded) {
                        self.upload_walls.clear();
                    }
                    self.upload_walls.push_back(i0.elapsed().as_secs_f32());
                    if self.upload_walls.len() > 16 {
                        self.upload_walls.pop_front();
                    }
                }
                self.events.push(json!({"frame":frame,"event":"resident_bound","window":w.key,"bind_ms":ms(t_bind.elapsed()),"bound_on":"frame thread"}));
                // grass B1: D2R_GRASS_HEIGHT_TERRAIN=all draws every bound terrain window into the t41 height pass.
                if let Some(Err(e)) = self.grass_dom.as_ref().and_then(|d| d.height.as_ref()).map(|h| h.add_terrain(&device, &w.key, resident, source)) { self.refusals.refuse("height_terrain", &w.key, frame, &e); }
                let mut tw = tw;
                super::frontend::empty_terrain_bounds(&mut tw, src, &w.key);
                if let Ok(wk) = d2r_map::map_vfx::parse_window(&w.key) {
                    self.resident_keys.insert(wk);
                }
                self.bound.insert(w.key.clone(), tw);
                self.upload_progress_at = Some(Instant::now());
                continue;
            }
            self.binder.submit(b9::BindJob::Terrain { key: w.key.clone(), window: win.clone(), source: source.clone(), uploaded: resident.share(), pipeline: Arc::new(self.pipeline.clone()), ring: self.ring.buffer.clone() });
            self.bind_inflight.insert((2, w.key.clone()), self.evict_gen.get(&w.key).copied().unwrap_or(0));
        }
        // Finished terrain jobs: inserted only when the window was not evicted since the submit and
        // the same window content is still resident and unbound (else released on the dropper thread).
        while let Some(d) = self.binder.try_recv_terrain() {
            let g = self.bind_inflight.remove(&(2, d.key.clone()));
            let current = g == self.evict_gen.get(&d.key).copied().or(Some(0)) && !self.bound.contains_key(&d.key) && self.uploads.resident(&d.key).is_some_and(|(win, _, _)| *win == d.window);
            match d.result {
                Ok(tw) if current => {
                    if let Some(i0) = self.upload_started.remove(&d.key) {
                        if src.first_frame { println!("906 primeline t {:.0} frame {frame}: terrain bound {} {:.0} ms after its upload began (binder thread)", crate::world_limits::t_ms(), d.key, ms(i0.elapsed())); } // loadperf timing only
                        if std::mem::take(&mut self.upload_seeded) {
                            self.upload_walls.clear();
                        }
                        self.upload_walls.push_back(i0.elapsed().as_secs_f32());
                        if self.upload_walls.len() > 16 {
                            self.upload_walls.pop_front();
                        }
                    }
                    self.events.push(json!({"frame":frame,"event":"resident_bound","window":d.key,"bind_ms":d.ms,"bound_on":"900 binder thread"}));
                    // grass B1: D2R_GRASS_HEIGHT_TERRAIN=all (binder path, as the frame-thread path above).
                    if let Some((_, source, resident)) = self.uploads.resident(&d.key) {
                        if let Some(Err(e)) = self.grass_dom.as_ref().and_then(|g| g.height.as_ref()).map(|h| h.add_terrain(&device, &d.key, resident, source)) { self.refusals.refuse("height_terrain", &d.key, frame, &e); }
                    }
                    let mut tw = tw;
                    super::frontend::empty_terrain_bounds(&mut tw, src, &d.key);
                    if let Ok(wk) = d2r_map::map_vfx::parse_window(&d.key) {
                        self.resident_keys.insert(wk);
                    }
                    self.bound.insert(d.key, tw);
                    self.upload_progress_at = Some(Instant::now());
                }
                Ok(stale) => self.dropper.drop_after_frame(frame, stale),
                Err(e) => {
                    // B10b site 24: a window whose terrain bind fails stays unbound for this residency
                    // (counted as missing; one line, counted) instead of ending the session.
                    self.refusals.refuse("terrain_bind", &d.key, frame, &format!("900 binder: terrain bind: {e}"));
                    self.events.push(json!({"frame":frame,"window":d.key,"domain":"terrain","refused":e}));
                    if current {
                        self.bind_refused.insert((2, d.key));
                    }
                }
            }
        }
        while let Ok((k, b)) = self.bounds_rx.try_recv() {
            self.caster_bounds.insert(k, b);
        }
        // Finished binder jobs: inserted while the window is still bound and was not
        // evicted since the job was submitted (else released on the dropper thread).
        while let Some(done) = self.binder.try_recv() {
            match done {
                b9::BindDone::Standard { key, window, result, ms: bms } => {
                    let g = self.bind_inflight.remove(&(0, key.clone()));
                    let current = g == self.evict_gen.get(&key).copied().or(Some(0)) && self.bound.get(&key).is_some_and(|t| *t.window() == window) && !self.bound_models.contains_key(&key);
                    // parts 2b: the window's AlphaThreshold draws (sent ahead of this result).
                    let aw = self.binder.take_alpha(&key);
                    match result {
                        Ok((mw, cw)) if current => {
                            if let Some(detail) = self.frontend_detail.as_mut().filter(|d| d.key == key) {
                                let places = detail.places.get().ok_or("Act I model bank arrived without its DetailNormal placement list")?;
                                // The source part comes from the thread begun at the open.
                                let stage_start = Instant::now();
                                let ahead = detail.prepared.take().map(|h| h.join());
                                let waited = ms(stage_start.elapsed());
                                detail.bound = match ahead {
                                    Some(Ok((Ok(prepared), took))) => {
                                        let bound = prepared.map(|p| p.bind(&device, &self.standard_pipeline, &mw)).transpose()?;
                                        println!("realm Act I DetailNormal prepared off the frame thread in {took:.0} ms (waited {waited:.0} ms for it at the bind, bound in {:.1} ms; D2R_FE_DETAIL_AHEAD=0: loaded at the bind)", ms(stage_start.elapsed()) - waited);
                                        bound
                                    }
                                    other => {
                                        if let Some(Ok((Err(e), _))) = &other {
                                            println!("realm Act I DetailNormal not prepared ahead ({e}); loaded at the bind");
                                        }
                                        let bound = crate::map_detail_normal::DetailNormalPass::load(
                                            &self.args.root, &device, &queue, &self.standard_pipeline, &mw, places,
                                        )?;
                                        println!("realm Act I DetailNormal loaded at the bind in {:.0} ms on the frame thread", ms(stage_start.elapsed()) - waited);
                                        bound
                                    }
                                };
                                let (insts, secs) = detail.bound.as_ref().map_or((0, 0), |b| (b.instance_count(), b.section_draws()));
                                println!("realm Act I DetailNormal window {key}: {} selected placements, bound {} ({insts} instances, {secs} section draws)", places.len(), detail.bound.is_some());
                            }
                            self.events.push(json!({"frame":frame,"event":"standard_bound","window":key,"draws":mw.draw_count(),"alphaThresholdDraws":aw.as_ref().map(|a| a.draw_count()),"bind_ms":bms,"bound_on":"900 binder thread (render bundles)"}));
                            if let Some(a) = aw {
                                self.bound_alpha.insert(key.clone(), a);
                            }
                            self.bound_casters.insert(key.clone(), cw);
                            self.shadow_static_casters_gen = self.shadow_static_casters_gen.wrapping_add(1);
                            super::reveal_parts::bound(&key, frame, mw.draw_count(), bms); // arcane-reveal (log only)
                            self.bound_models.insert(key, mw);
                        }
                        Ok(stale) => self.dropper.drop_after_frame(frame, (stale, aw)),
                        Err(e) => {
                            // B10b site 25: the window's Standard props are refused for this residency.
                            self.refusals.refuse("standard_bind", &key, frame, &format!("900 binder: Standard bind: {e}"));
                            self.events.push(json!({"frame":frame,"window":key,"domain":"standard","refused":format!("{e}")}));
                            if current {
                                self.bind_refused.insert((0, key));
                            }
                        }
                    }
                }
                #[cfg(feature = "map-scene")]
                b9::BindDone::Foliage { key, window, result, ms: bms } => {
                    let g = self.bind_inflight.remove(&(1, key.clone()));
                    let current = g == self.evict_gen.get(&key).copied().or(Some(0)) && self.bound.get(&key).is_some_and(|t| *t.window() == window) && !self.bound_foliage.contains_key(&key);
                    match result {
                        Ok(mut fw) if current => {
                            fw.set_free_camera(true);
                            // Foliage caster gate (placement shadowMask, cull, mirror) from foliageDraws.
                            let _h = d2r_assets::hitch::span(format!("foliage caster gate {key}"));
                            let casters = crate::map_foliage_shadow::gate_window(&self.caster_pipe.gate, &self.args.root, &key, src.rows.get(&key).map(|r| &r["provenance"]["foliageDraws"]).filter(|d| d.is_array()), &mut fw.gpu);
                            // The gated caster draws recorded once (D2R_FOLIAGE_BUNDLES=0 off).
                            if let (Ok(n), Some(fs)) = (&casters, &self.foliage_shared) {
                                if *n > 0 {
                                    fw.gpu.build_caster_bundles(&device, &fs.pipeline, crate::map_shadows::SHADOW_FORMAT);
                                }
                            }
                            // A withheld foliage caster gate is named on the console (once per bind).
                            if let Err(e) = &casters {
                                println!("906 light1124 foliage casters WITHHELD for window {key}: {e}");
                            }
                            self.events.push(json!({"frame":frame,"event":"foliage_casters","window":key,"casters":casters.as_ref().ok(),"withheld":casters.as_ref().err()}));
                            self.events.push(json!({"frame":frame,"event":"foliage_bound","window":key,"domain":"foliage","bound":true,"bind_ms":bms,"bound_on":"900 binder thread (render bundle)"}));
                            self.bound_foliage.insert(key, fw);
                        }
                        Ok(stale) => self.dropper.drop_after_frame(frame, stale),
                        Err(e) => {
                            // B10b site 25: the window's foliage is refused for this residency.
                            self.refusals.refuse("foliage_bind", &key, frame, &format!("900 binder: foliage bind: {e}"));
                            self.events.push(json!({"frame":frame,"window":key,"domain":"foliage","refused":format!("{e}")}));
                            if current {
                                self.bind_refused.insert((1, key));
                            }
                        }
                    }
                }
            }
        }
        for w in self.uploads.resident_windows() {
            if self.bound_models.contains_key(&w.key) || !self.bound.contains_key(&w.key) || self.bind_inflight.contains_key(&(0, w.key.clone())) || self.bind_refused.contains(&(0, w.key.clone())) {
                continue;
            }
            let Some(Some(Ok(facts))) = src.prepared.get(&w.key).map(|c| c.standard.clone()) else { continue };
            if facts.models.is_empty() {
                continue;
            }
            // 908 generated windows: caster rules from the producer's bank draw receipts.
            if !self.caster_pipe.gate.has(&w.key) {
                if let Some(d) = src.rows.get(&w.key).map(|r| &r["provenance"]["bankDraws"]).filter(|d| d.is_array()) {
                    // Wait (capped) for the caster warm of this window instead of reading its culls here.
                    if super::caster_wait::hold(&w.key, "standard", self.caster_warm_sent.contains(&w.key), frame) {
                        continue;
                    }
                    let _h = d2r_assets::hitch::span(format!("generated caster rules {}", w.key));
                    let t_caster = Instant::now(); // arrow casterprep timing
                    let n = match self.caster_pipe.gate.add_generated_timed(&self.args.root, &w.key, d) {
                        Ok(n) => n,
                        Err(e) => {
                            // B10b site 24: no caster rules = the window's Standard props are refused.
                            self.refusals.refuse("standard_bind", &w.key, frame, &format!("generated caster rules: {e}"));
                            self.bind_refused.insert((0, w.key.clone()));
                            continue;
                        }
                    };
                    self.events.push(json!({"frame":frame,"event":"generated_caster_rules","window":w.key,"draws":n.draws,"caster_ms":ms(t_caster.elapsed()),"cull_misses":n.misses,"read_mib":n.read_bytes as f64 / 1048576.,"read_ms":n.read_ms,"on":"frame thread"}));
                }
            }
            // parts 2b: packet draws from the producer's alphaThresholdFirst on are AlphaThreshold.
            let facts = match src.rows.get(&w.key).and_then(|r| r["provenance"]["alphaThresholdFirst"].as_u64()) {
                Some(n) => Arc::new(facts.with_alpha_threshold_first(Some(n as usize))),
                None => facts,
            };
            // parts 2f HOOK: packet draws from grungeFirst on are GrungeMaterial (weighted pass).
            let facts = match src.rows.get(&w.key).and_then(|r| r["provenance"]["grungeFirst"].as_u64()) {
                Some(n) => Arc::new(facts.with_grunge_first(Some(n as usize))),
                None => facts,
            };
            let Some((win, source, resident)) = self.uploads.resident(&w.key) else { continue };
            let (key, window, source, uploaded, bounds) = (w.key.clone(), win.clone(), source.clone(), resident.share(), self.caster_bounds.get(&w.key).cloned());
            self.binder.submit(match &self.instance_models {
                // parts B1.2a: a failed resolve comes back as a Standard bind error (refused).
                Some(models) => b9::BindJob::StandardAssets { key, window, source, uploaded, facts, bounds, models: models.clone() },
                None => b9::BindJob::Standard { key, window, source, uploaded, facts, bounds },
            });
            super::reveal_parts::submitted(&w.key, frame, self.bind_inflight.len()); // arcane-reveal (log only)
            self.bind_inflight.insert((0, w.key.clone()), self.evict_gen.get(&w.key).copied().unwrap_or(0));
        }
        while let Ok(msg) = self.extra_rx.try_recv() {
            match msg {
                ExtraMsg::Grass(k, w, grass) => {
                    if let Some(c) = src.prepared.get_mut(&k).filter(|c| c.window == w) {
                        self.extra_received.insert(k.clone()); // startgate
                        if let Some(Err(e)) = &grass {
                            self.events.push(json!({"frame":frame,"window":k,"domain":"grass","refused":e}));
                        }
                        c.grass = grass;
                    }
                }
                #[cfg(feature = "map-scene")]
                ExtraMsg::Foliage(k, w, foliage) => {
                    if let Some(c) = src.prepared.get_mut(&k).filter(|c| c.window == w) {
                        if let Some(Err(e)) = &foliage {
                            eprintln!("906 FOLIAGE WINDOW REFUSED {k} at frame {frame} (facts): {e}"); // palm (diagnostics)
                            self.events.push(json!({"frame":frame,"window":k,"domain":"foliage","refused":e}));
                        }
                        c.foliage = foliage;
                    }
                }
                #[cfg(not(feature = "map-scene"))]
                ExtraMsg::Foliage(..) => {}
            }
        }
        // The founding pair needs the environment setter rows, which exist only after the
        // first env.update() of this scene. A pair that arrives before it stays queued until the next
        // frame instead of refusing its mesh kind for the whole scene (D2R_FOLIAGE_ROWS_WAIT=0 off).
        #[cfg(feature = "map-scene")]
        let rows_test = rows_test().is_some_and(|n| frame < n); // palm TEST ONLY (off unless set)
        #[cfg(feature = "map-scene")]
        let rows_wait = self.foliage_shared.is_none() && (self.env.rows().is_err() || rows_test) && rows_wait();
        #[cfg(feature = "map-scene")]
        if rows_wait {
            static LOGGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if LOGGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 64 {
                eprintln!("906 palm: frame {frame}: no foliage pair arrival is taken (none may be waiting) while the environment setter rows are missing{} (D2R_FOLIAGE_ROWS_WAIT=0 off)", if rows_test { " [TEST D2R_FOLIAGE_ROWS_TEST]" } else { "" });
            }
        }
        #[cfg(feature = "map-scene")]
        while let Some(FoliageArrival { kind, weighted: pr, opaque, shadow }) = if rows_wait { None } else { self.pair_rx.try_recv().ok() } {
            let _span = d2r_assets::hitch::span(if kind { "foliage20 pair arrival" } else { "foliage raw24 pair arrival" });
            // The raw24 foliage prepass + opaque pipelines are created before the raw24
            // weighted pipeline, which tests EQUAL only when they exist (map_foliage_opaque::arm).
            let extra = opaque.map(|r| r.and_then(|p| self.pipes.opaque_for(kind, || crate::map_foliage_opaque::create(&self.dev.owner, &p)).map_err(|e| e.to_string()).map(|x| (x, p.receipt))));
            if !kind {
                crate::map_foliage_opaque::arm(matches!(extra, Some(Ok(_))));
            }
            let had_shared = self.foliage_shared.is_some();
            // The arrival order and the pair outcome of each mesh kind.
            eprintln!("906 FOLIAGE ARRIVAL foliage20 {kind} at frame {frame}: pair {}, shared state {}", match &pr { Ok(_) => "prepared".to_string(), Err(e) => format!("FAILED ({e})") }, if had_shared { "present (this kind attaches)" } else { "absent (this kind founds it)" });
            // light1124 foliage20: the first pair (either mesh kind) founds the shared state; the
            // other kind's pair attaches its pipeline (same sealed light layout and PS contract).
            let res = match &self.foliage_shared {
                None => {
                    // Admission rows from the environment (not the captured setter-row files).
                    // palm TEST ONLY: D2R_FOLIAGE_ROWS_TEST=N reports the rows missing before scene frame N.
                    let rows = if rows_test { Err("update() before staging [TEST D2R_FOLIAGE_ROWS_TEST]".to_string()) } else { self.env.rows().map(|e| std::sync::Arc::new(crate::map_foliage::SetterRows { sh: e.sh, day: e.day, exposure: e.exposure })).map_err(|e| e.to_string()) };
                    let ext = [crate::world_host::extent::scene_ext()[0], crate::world_host::extent::scene_ext()[1]];
                    pr.and_then(|p| self.pipes.shared(kind, &device, ext, rows?, |rows| fo::FoliageShared::new_with_rows(&self.dev.owner, &device, &queue, &self.args.root, &p, &self.args.backend, ext, rows)).map_err(|e| e.to_string())).map(|fs| { // Shared
                        self.events.push(json!({"frame":frame,"domain":"foliage","foliage20":kind,"shared_ready":fs.receipt}));
                        self.foliage_shared = Some(Arc::new(fs));
                    })
                }
                Some(fs) => pr.and_then(|p| self.pipes.other(fs, kind, &p).map_err(|e| e.to_string())).map(|()| { // Other (was attach_other)
                    self.events.push(json!({"frame":frame,"domain":"foliage","foliage20":kind,"other_kind_ready":fs.other_receipt()}));
                }),
            };
            // Foliage t42 = the ASSAO factor (D2R_FOLIAGE_AO=0 off), set before any window
            // binds; the raw24 extra passes attach to the raw24 pipeline before any raw24 window binds.
            if let (false, Some(fs)) = (had_shared, &self.foliage_shared) {
                let ao = crate::map_foliage_opaque::bind_ao(fs, self.assao.ao_view());
                self.events.push(json!({"frame":frame,"domain":"foliage","bush_ao_t42":ao}));
                // PS t39/s3/s6 = the shadow targets (D2R_FOLIAGE_SHADOW=0 off).
                let shadow = crate::map_foliage_receiver::receiver_on()
                    && fs.zero.set_shadow_receiver(crate::map_foliage_receiver::ShadowReceiver {
                        array: self.shadow_targets.array_view.clone(),
                        s3: self.shadow_targets.s3.clone(),
                        s6: self.shadow_targets.s6.clone(),
                    });
                println!("906 frame {frame}: FOLIAGE_SHADOW receiver {}", if shadow { "bound (t39 = shadow array)" } else { "off" });
                self.events.push(json!({"frame":frame,"domain":"foliage","bush_shadow_receiver":shadow}));
            }
            {
                let outcome = match (extra, &self.foliage_shared, &res) {
                    (None, _, _) => Err(if crate::map_foliage_opaque::opaque_on() { "no pair prepared".to_string() } else { "off".to_string() }),
                    (Some(Err(e)), _, _) => Err(e),
                    (Some(Ok((x, receipt))), Some(fs), Ok(())) => {
                        let n = x.len();
                        crate::map_foliage_opaque::attach_kind(fs, x, kind)
                            .map(|()| {
                                self.events.push(json!({"frame":frame,"domain":"foliage","foliage20":kind,"bush_opaque":receipt}));
                                n
                            })
                            .map_err(|e| e.to_string())
                    }
                    (Some(Ok(_)), _, _) => Err("weighted pipeline refused".to_string()),
                };
                if let (Err(e), true) = (&outcome, !kind && res.is_ok() && crate::map_foliage_opaque::oit_compare(false).is_some()) {
                    eprintln!("906 FOLIAGE KIND REFUSED foliage20 false at frame {frame}: bush extra passes not attached under an EQUAL weighted pipeline: {e}");
                    self.foliage_kind_refused[0] = Some(format!("bush: extra passes not attached under an EQUAL weighted pipeline: {e}"));
                }
                eprintln!("{}", crate::map_foliage_opaque::start_line(&outcome));
            }
            if !kind {
                if let Some(pair) = shadow {
                    let outcome = match (pair, &self.foliage_shared, &res) {
                        (Err(e), _, _) => Err(e),
                        (Ok(p), Some(fs), Ok(())) => self.pipes.casters(|| crate::map_foliage_shadow::create(&self.dev.owner, &p, self.depth_policy, &self.caster_pipe.view_cb)) // Casters
                            .and_then(|c| crate::map_foliage_shadow::attach(fs, c))
                            .map(|()| self.events.push(json!({"frame":frame,"domain":"foliage","light_casters":p.receipt})))
                            .map_err(|e| e.to_string()),
                        (Ok(_), _, _) => Err("raw24 weighted pipeline refused".to_string()),
                    };
                    eprintln!("{}", crate::map_foliage_shadow::start_line(&outcome));
                }
            }
            if let Err(e) = res {
                // A refused kind withholds every window holding it for the scene; say why
                // on stderr, so the realm session log records it.
                eprintln!("906 FOLIAGE KIND REFUSED foliage20 {kind} at frame {frame} (every window with this kind draws no foliage this scene): {e}");
                self.events.push(json!({"frame":frame,"domain":"foliage","foliage20":kind,"refused":e}));
                self.foliage_kind_refused[usize::from(kind)] = Some(e);
            }
        }
        if let Some(gd) = &self.grass_dom {
            for w in self.uploads.resident_windows() {
                if self.bound_grass.contains_key(&w.key) || !self.bound.contains_key(&w.key) {
                    continue;
                }
                let Some(Some(Ok(gf))) = src.prepared.get(&w.key).map(|c| c.grass.clone()) else { continue };
                let Some((_, source, resident)) = self.uploads.resident(&w.key) else { continue };
                let t_grass = Instant::now();
                let generated_row = src.generated.as_ref().and_then(|_| src.rows.get(&w.key)).map(Arc::as_ref);
                let gw = match gr::GrassWindow::bind_with_biomes(&device, &queue, gd, &gf, source, resident, generated_row) {
                    Ok(gw) => gw,
                    Err(e) => {
                        // B10b site 24: the window's grass is refused (prepared grass dropped: counted as
                        // missing grass; one line).
                        self.refusals.refuse("grass_bind", &w.key, frame, &e);
                        if let Some(c) = src.prepared.get_mut(&w.key) {
                            c.grass = None;
                        }
                        // bank_template P3: grass settled (refused) for the payload release.
                        self.bind_refused.insert((3, w.key.clone()));
                        continue;
                    }
                };
                // arrow B6: grass bind event (lag to resident_bound measurable, as standard_bound).
                self.events.push(json!({"frame":frame,"event":"grass_bound","window":w.key,"bind_ms":ms(t_grass.elapsed()),"bound_on":"frame thread"}));
                self.bound_grass.insert(w.key.clone(), gw);
                if let Some(c) = src.prepared.get_mut(&w.key) {
                    c.grass = None;
                    self.grass_released.insert(w.key.clone());
                }
                break;
            }
        }
        #[cfg(feature = "map-scene")]
        if let Some(fs) = self.foliage_shared.clone() {
            let frames = Arc::new([self.fact_frames.0.clone(), self.fact_frames.1.clone()]);
            for w in self.uploads.resident_windows() {
                if self.bound_foliage.contains_key(&w.key) || !self.bound.contains_key(&w.key) || self.bind_inflight.contains_key(&(1, w.key.clone())) || self.bind_refused.contains(&(1, w.key.clone())) {
                    continue;
                }
                let Some(Some(Ok(ff))) = src.prepared.get(&w.key).map(|c| c.foliage.clone()) else { continue };
                if ff.draws == 0 {
                    continue;
                }
                // light1124 foliage20: the producer's provenance foliage20First must equal the packet's
                // first stride-20 draw (AUTHORED host-container bit 31); a refused kind refuses the window.
                let t_check = Instant::now(); // Foliage_check_ms
                let want = src.rows.get(&w.key).and_then(|r| r["provenance"]["foliage20First"].as_u64()).map(|n| n as usize);
                // The producer opens its stride-20 pass at the current draw count, so a window
                // without stride-20 parts carries foliage20First = its model draw count (the end).
                let (got, models) = ff.candidate.source().packet(1).ok().map(|p| (p.foliage20_first(), p.models().len())).unwrap_or((None, 0));
                let kinds = [false, true].map(|k| ff.candidate.draws().iter().any(|d| d.foliage20 == k));
                let agree = match want {
                    None => got.is_none(),
                    Some(n) => got.unwrap_or(models) == n,
                };
                let refused = if !agree {
                    Some(format!("foliage20: provenance foliage20First {want:?} differs from the packet's first stride-20 draw {got:?}"))
                } else {
                    (0..2).find_map(|k| kinds[k].then(|| self.foliage_kind_refused[k].clone()).flatten())
                };
                let check_ms = ms(t_check.elapsed());
                if check_ms > 1.0 {
                    self.events.push(json!({"frame":frame,"event":"foliage_check","window":w.key,"foliage_check_ms":check_ms,"ready":fs.ready_for(&ff),"on":"frame thread"}));
                }
                if let Some(e) = refused {
                    eprintln!("906 FOLIAGE WINDOW REFUSED {} at frame {frame}: {e}", w.key); // palm (diagnostics)
                    self.events.push(json!({"frame":frame,"window":w.key,"domain":"foliage","refused":e}));
                    if let Some(c) = src.prepared.get_mut(&w.key) {
                        c.foliage = Some(Err(e));
                    }
                    continue;
                }
                if !fs.ready_for(&ff) {
                    continue; // the other kind's pipeline is still preparing
                }
                // Wait (capped) for the foliage caster warm (the gate reads the culls at insert).
                let fk = crate::map_foliage_shadow::gate_key(&w.key);
                if super::caster_wait::hold(&fk, "foliage", self.caster_warm_sent.contains(&fk), frame) {
                    continue;
                }
                let Some((win, _, resident)) = self.uploads.resident_token(&w.key) else { continue };
                self.binder.submit(b9::BindJob::Foliage { key: w.key.clone(), window: win.clone(), root: self.args.root.clone(), row: src.rows.get(&w.key).cloned(), uploaded: resident.share(), facts: ff, shared: fs.clone(), frames: frames.clone(), lights: Some(self.pipeline.lights.clone()) });
                self.bind_inflight.insert((1, w.key.clone()), self.evict_gen.get(&w.key).copied().unwrap_or(0));
            }
        }
        self.release_bound_payloads(src, frame);
        self.near_set_bound(src, frame);
        Ok(())
    }
    /// One line at the first frame after the first presented frame on which every desired (near)
    /// window is bound in every domain (terrain bound and GPU-only): the time to the full near set.
    pub fn near_set_bound(&mut self, src: &Source, frame: u64) {
        if src.first_frame || src.desired.is_empty() || self.near_set_done || !src.desired.keys().all(|k| self.bound.contains_key(k) && src.gpu_only(k)) {
            return;
        }
        self.near_set_done = true;
        super::generated::NEAR_SET_DONE.store(true, std::sync::atomic::Ordering::Release); // lifts the production bound
        println!(
            "906 NEAR SET BOUND at frame {frame}, {:.1} s after process start: {} desired windows all bound, every domain (bindgate measure; gated frames {})",
            crate::world_limits::PROCESS_T0.get().map_or(0., |t| t.elapsed().as_secs_f64()),
            src.desired.len(),
            src.bind_gated_frames
        );
    }
    /// bank_template P3 settled rule per part, as [models, grass, foliage] pending (arrow B6 shares it
    /// with the on-screen parts counter). A part is settled when bound, refused, absent or off.
    /// A window whose payload P3 already dropped had every part settled; no entry: nothing pending.
    /// The stage a window's pending Standard props wait in (`reveal_parts`).
    fn standard_stage(&self, src: &Source, k: &String) -> &'static str {
        if src.prepared.get(k).is_some_and(|c| c.standard.is_none()) {
            "facts"
        } else if self.bind_inflight.contains_key(&(0, k.clone())) {
            "binder"
        } else if !self.caster_pipe.gate.has(k) && self.caster_warm_sent.contains(k) {
            "caster"
        } else {
            "unsubmitted"
        }
    }
    pub fn parts_pending(&self, src: &Source, k: &String) -> [bool; 3] {
        let Some(c) = src.prepared.get(k) else { return [false; 3] };
        if c.prepared.is_none() {
            return [false; 3];
        }
        let standard = self.bound_models.contains_key(k)
            || self.bind_refused.contains(&(0, k.clone()))
            || matches!(&c.standard, Some(Err(_)))
            || matches!(&c.standard, Some(Ok(f)) if f.models.is_empty());
        let grass = self.grass_dom.is_none() || self.bound_grass.contains_key(k) || self.bind_refused.contains(&(3, k.clone())) || matches!(&c.grass, Some(Err(_)));
        #[cfg(feature = "map-scene")]
        let foliage = !self.args.foliage
            || self.bound_foliage.contains_key(k)
            || self.bind_refused.contains(&(1, k.clone()))
            || matches!(&c.foliage, Some(Err(_)))
            || matches!(&c.foliage, Some(Ok(f)) if f.draws == 0)
            || (self.foliage_shared.is_none() && self.foliage_kind_refused.iter().all(Option::is_some));
        #[cfg(not(feature = "map-scene"))]
        let foliage = true;
        [!standard, !grass, !foliage]
    }
    /// bank_template P3 (S6): drop the CPU payload of every bound window whose domains are all settled
    /// (bound, refused or absent): terrain bound; Standard bound, refused or without models (its
    /// casters and AlphaThreshold draws bind with it); grass bound, refused or off; foliage bound,
    /// refused, without draws or off. The window then lives only in VRAM: the upload store and every
    /// bound domain hold the payload-free token, the source entry keeps no payload, and the store
    /// copy is released by the next `release_store`. Env D2R_KEEP_WINDOW_PAYLOAD=1 keeps the former
    /// behaviour (A/B).
    pub fn release_bound_payloads(&mut self, src: &mut Source, frame: u64) {
        static KEEP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let keep = *KEEP.get_or_init(|| {
            let keep = std::env::var("D2R_KEEP_WINDOW_PAYLOAD").is_ok_and(|v| v == "1");
            println!(
                "906 P3 payload release: {} (bank AUTHORED host policy: the CPU payload of a window is dropped once every domain is bound; D2R_KEEP_WINDOW_PAYLOAD=1 keeps it)",
                if keep { "OFF (D2R_KEEP_WINDOW_PAYLOAD=1)" } else { "ON" }
            );
            keep
        });
        if keep {
            return;
        }
        let settled = |k: &String| -> bool {
            let Some(c) = src.prepared.get(k) else { return false };
            if c.prepared.is_none() || self.bind_inflight.keys().any(|(_, b)| b == k) {
                return false;
            }
            !self.parts_pending(src, k).contains(&true)
        };
        let keys: Vec<String> = self.bound.keys().filter(|k| settled(k)).cloned().collect();
        for k in keys {
            if src.drop_payload(&k, frame).is_some() {
                self.uploads.drop_source(&k);
                self.grass_released.remove(&k);
            }
        }
    }
    /// The cached DXGI local-segment (usage, budget) in bytes,
    /// refreshed every 10 frames by the residency budget check (vram_tracking::query); None before the first query.
    pub fn vram_usage(&self) -> Option<(u64, u64)> {
        self.vram
    }
    /// The cached bar figures (dedicated total, OS budget or its
    /// 9/10-of-total substitute, local usage), refreshed with [`Self::vram_usage`]; None before the first query or
    /// while the residency check is off (`--vram-headroom-mib 0`).
    pub fn vram_bar(&self) -> Option<crate::vram_tracking::BarMemory> {
        self.vram_bar
    }
    /// Bestiary stage child waits for the Act IV forward pass before its first capture.
    pub fn bestiary_stage_lava_drawn(&self) -> bool {
        self.lava.report().and_then(|report| report["draws_last_frame"].as_u64()).is_some_and(|n| n > 0)
    }
    #[cfg(feature = "dlss-nr")]
    pub fn supports_native_nr_guides(&self) -> bool {
        self.sr.is_none() && self.hdr.width() == self.display.output.width()
            && self.hdr.height() == self.display.output.height()
    }

    /// 921: scene depth (NR depth guide / motion vectors for the 165 and 188a-mv presets).
    pub fn depth_view(&self) -> &wgpu::TextureView {
        if let Some(sr) = &self.sr {
            return sr.depth_out_view(); // Output-size depth for NR
        }
        if let Some(scaler) = &self.render_scaler {
            return scaler.depth_out_view();
        }
        &self.depth_v
    }
    pub fn bestiary_display(&self) -> &wgpu::Texture {
        &self.display.output
    }
    /// Blocking readback of the original display output (RGBA8) for dumps.
    pub fn read_display(&self) -> Result<Vec<u8>, Any> {
        self.read_rgba_output(&self.display.output)
    }
    /// Dump the pixels at the texture's own extent, regardless of the next viewport.
    pub fn read_rgba_output(&self, texture: &wgpu::Texture) -> Result<Vec<u8>, Any> {
        let device = &self.dev.device;
        let mut e = device.create_command_encoder(&Default::default()); // Created first (was below)
        let mut capture_rgba8 = crate::display_capture::ToRgba8::default();
        let texture = capture_rgba8.rgba8(device, &self.dev.queue, &mut e, texture); // Rgba16Float linear -> RGBA8 (AUTHORED); SDR: the texture itself
        let row = texture.width() * 4;
        let padded = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buf = device.create_buffer(&wgpu::BufferDescriptor { label: Some("906 dump"), size: u64::from(padded) * u64::from(texture.height()), usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        e.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(texture.height()) } },
            texture.size(),
        );
        self.dev.queue.submit([e.finish()]).ok_or("display readback submission failed")?;
        let done = Arc::new(AtomicBool::new(false));
        let d2 = done.clone();
        buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            if r.is_ok() {
                d2.store(true, Ordering::Release)
            }
        });
        let t0 = Instant::now();
        while !done.load(Ordering::Acquire) {
            let _ = device.poll(wgpu::PollType::Poll);
            if t0.elapsed() > Duration::from_secs(10) {
                return Err("dump readback timeout".into());
            }
            std::thread::yield_now();
        }
        let view = buf.slice(..).get_mapped_range()?;
        let bytes = if row == padded {
            view.to_vec()
        } else {
            let mut bytes = Vec::with_capacity(row as usize * texture.height() as usize);
            for line in view.chunks_exact(padded as usize) {
                bytes.extend_from_slice(&line[..row as usize]);
            }
            bytes
        };
        Ok(bytes)
    }
    /// The actors' taken upload encoders are submitted, or queued ahead of every later one.
    fn confirm_actor_uploads(&mut self) {
        if let Some(c) = self.cows.as_mut() { c.recall_upload(); }
        if let Some(a) = self.player_actor.as_mut() { a.active_actor_mut().recall_upload(); }
        if let Some(a) = self.connected_hero.actor_mut() { a.recall_upload(); }
    }
    /// Whether the last frame ended late and still waits for [`Self::hand_over`].
    pub fn end_open(&self) -> bool {
        self.late_end.as_ref().is_some_and(|l| l.encoder.is_some())
    }
    /// Gives the frame's last commands, the host's UI and `after` (the present) to the submit thread. The next
    /// frame waits for them before its first commands.
    pub fn hand_over(&mut self, ui: Option<wgpu::CommandEncoder>, after: Option<super::frame_end::After>) -> Result<(), String> {
        let mut end = frame_end!(self);
        let handed = end.hand_over(ui, after);
        if handed.is_err() {
            end.retire_lost();
        }
        handed
    }
    pub(crate) fn join_particles_latch(&mut self) {
        let res = self.join_particles();
        early_particles::latch_particle_error(&mut self.pending_particle_error, res);
    }

    pub(crate) fn take_pending_particle_error(&mut self) -> Option<String> {
        self.pending_particle_error.take()
    }

    pub fn join_particles(&mut self) -> Result<(), String> {
        let Some(flight) = self.particle_worker.take_in_flight() else {
            return Ok(());
        };
        let t_wait = Instant::now();
        match flight {
            early_particles::InFlight::Select(rx) => {
                let done = match rx.recv() {
                    Ok(done) => done,
                    Err(_) => {
                        crate::frame_upload::discard_worker();
                        return Err("906 particles worker exited before returning streamer".to_string());
                    }
                };
                self.p_streamer.put(done.p_streamer);
                done.error.map_or(Ok(()), Err)
            }
            early_particles::InFlight::Late(rx) => {
                let done = match rx.recv() {
                    Ok(done) => done,
                    Err(_) => {
                        crate::frame_upload::discard_worker();
                        return Err("906 particles worker exited before returning state".to_string());
                    }
                };
                let wait_ns = t_wait.elapsed().as_nanos() as u64;
                crate::frame_trace::add(crate::frame_trace::Slot::ParticleJoinWaitNs, wait_ns);
                self.last_particle_wait_us = wait_ns.saturating_add(500) / 1000;
                crate::timeline::ev("particles_join", (wait_ns / 1000) as i64);
                self.p_streamer.put(done.p_streamer);
                if let Some(pg) = done.p_gpu {
                    self.p_gpu.put(pg);
                }
                if let Some(pl) = done.p_lit_images {
                    self.p_lit_images = pl;
                }
                if done.encoded_late {
                    let gst = &done.gst;
                    self.p_slots = [gst.slots_live as u64, gst.ring_cap as u64, gst.groups as u64];
                    if let Some(released) = done.released
                        && !released.is_empty()
                    {
                        self.dropper.drop_after_frame(done.frame, released);
                    }
                    {
                        use crate::frame_trace::{Slot, add};
                        add(Slot::ParticleDraws, done.draws.len() as u64);
                        add(Slot::ParticleGpuDraws, gst.slots_live as u64);
                        add(Slot::ParticleExportNs, (gst.export_ms * 1e6) as u64);
                        add(Slot::ParticleWriteNs, (gst.write_ms * 1e6) as u64);
                        add(Slot::ParticleBendDraws, gst.bend_draws as u64);
                        add(Slot::ParticleVbWrites, gst.atlas_vb_writes as u64);
                        add(Slot::ParticleLitDraws, gst.lit_draws as u64);
                        add(Slot::ParticleEncodeNs, done.encode_ns);
                    }
                    self.refusals.count("particle_draw", gst.refused_draws as u64, gst.refused_episodes, done.frame);
                    self.last_particle_draws = done.st.draws;
                    if !done.draws.is_empty() {
                        self.dropper.drop_after_frame(done.frame, done.draws);
                    }
                } else {
                    crate::frame_upload::discard_worker();
                    if let Some(released) = done.released
                        && !released.is_empty()
                    {
                        self.dropper.drop_after_frame(done.frame, released);
                    }
                    if !done.draws.is_empty() {
                        self.dropper.drop_after_frame(done.frame, done.draws);
                    }
                }
                done.error.map_or(Ok(()), Err)
            }
        }
    }

    fn join_select_only(&mut self) -> Result<Option<(Vec<mp::ParticleDraw>, mp::ParticleFrameStats)>, String> {
        let Some(flight) = self.particle_worker.take_in_flight() else {
            return Ok(None);
        };
        let early_particles::InFlight::Select(rx) = flight else {
            return Err("906 particles: unexpected late job during select join".into());
        };
        let done = rx.recv().map_err(|_| "906 select worker exited before returning streamer".to_string())?;
        self.p_streamer.put(done.p_streamer);
        if let Some(err) = done.error {
            return Err(err);
        }
        Ok(done.selected)
    }

    fn join_particles_sync(&mut self) -> Result<Option<(Vec<mp::ParticleDraw>, mp::ParticleFrameStats, mp::particle_gpu::ParticleGpuStats)>, String> {
        let Some(flight) = self.particle_worker.take_in_flight() else {
            return Ok(None);
        };
        let early_particles::InFlight::Late(rx) = flight else {
            crate::frame_upload::discard_worker();
            return Err("906 particles: unexpected select job during sync join".into());
        };
        let t_wait = Instant::now();
        let done = match rx.recv() {
            Ok(done) => done,
            Err(_) => {
                crate::frame_upload::discard_worker();
                return Err("906 particles worker exited before returning state".to_string());
            }
        };
        let wait_ns = t_wait.elapsed().as_nanos() as u64;
        crate::frame_trace::add(crate::frame_trace::Slot::ParticleJoinWaitNs, wait_ns);
        self.last_particle_wait_us = wait_ns.saturating_add(500) / 1000;
        crate::timeline::ev("particles_join", (wait_ns / 1000) as i64);
        self.p_streamer.put(done.p_streamer);
        if let Some(pg) = done.p_gpu {
            self.p_gpu.put(pg);
        }
        if let Some(pl) = done.p_lit_images {
            self.p_lit_images = pl;
        }
        if let Some(err) = done.error {
            if !done.encoded_late {
                crate::frame_upload::discard_worker();
            }
            return Err(err);
        }
        Ok(Some((done.draws, done.st, done.gst)))
    }

    /// Waits for a frame that ended late (an open one is handed over without a UI) and runs its after-submit
    /// duties. False without one.
    pub fn settle(&mut self) -> Result<bool, String> {
        let joined = self.join_particles();
        let latched = self.pending_particle_error.take().map_or(Ok(()), Err);
        let particle = super::scene_workers::outcomes([latched, joined]);
        let settled = frame_end!(self).settle();
        match (particle, settled) {
            (Ok(()), res) => res,
            (Err(e), Ok(_)) => Err(e),
            (Err(e), Err(e2)) => Err(format!("{e}; {e2}")),
        }
    }

    /// Waits for in-flight frames before teardown.
    pub fn drain(&mut self) {
        if let Err(e) = self.drain_checked() { println!("906 exit: {e}"); }
    }

    fn drain_checked(&mut self) -> Result<(), String> {
        use crate::host_jobs::upload_epoch::{RETIRE_LIMIT, poll_until};
        let settled = self.settle().map(|_| ());
        // The render device finishes its submitted work before the scene is dropped
        // (bounded wait; a device that does not finish is reported, never killed).
        let drained = super::client::finish_render_device(&self.dev.device).and_then(|()| poll_until("the frame completion callbacks", RETIRE_LIMIT, |step| {
            if self.coverages.iter().all(|c| c.0.completed() && c.1.completed()) { return Ok(true); }
            std::thread::sleep(step.min(Duration::from_millis(1)));
            super::client::poll_render_device(&self.dev.device).map(|()| false)
        }));
        super::scene_workers::outcomes([settled, drained])
    }
}

/// The parts tbind terrain bind on the 900 binder
/// thread is opt-in (D2R_TERRAIN_BINDER=1) until one walk A/B shows the hitch frames with and without.
pub fn terrain_binder_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_TERRAIN_BINDER").is_ok_and(|v| v == "1"))
}

/// palm TEST ONLY: `D2R_FOLIAGE_ROWS_TEST=N` makes the foliage founding see the environment setter rows as
/// missing before scene frame N, the state of a pair that arrives before the first `env.update()`. Off unless set.
#[cfg(feature = "map-scene")]
pub fn rows_test() -> Option<u64> {
    static N: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        let n = std::env::var("D2R_FOLIAGE_ROWS_TEST").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&n| n > 0);
        if let Some(n) = n {
            println!("906 palm TEST: the foliage founding sees the environment setter rows as missing before scene frame {n} (D2R_FOLIAGE_ROWS_TEST)");
        }
        n
    })
}

/// A foliage pair that arrives before the first environment update waits for the setter
/// rows instead of refusing its mesh kind for the scene (D2R_FOLIAGE_ROWS_WAIT=0 off).
#[cfg(feature = "map-scene")]
pub fn rows_wait() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_FOLIAGE_ROWS_WAIT").map_or(true, |v| v.trim() != "0");
        println!("906 palm: foliage pairs {}", if on { "wait for the environment setter rows (D2R_FOLIAGE_ROWS_WAIT=0 off)" } else { "found without waiting for the environment setter rows (D2R_FOLIAGE_ROWS_WAIT=0)" });
        on
    })
}

/// early: the facts worker sends each window's foliage facts as soon as they exist and builds the grass facts
/// on a thread of their own. Before, both left together after the grass prebuild, so the first grass_clutter domain
/// setup of a biome held back the foliage of every queued window (Kurast Docks tree without leaves at the first
/// frames). `D2R_FOLIAGE_FACTS_EARLY=0`: one message after the grass, on the worker, as before.
pub fn foliage_facts_early() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = foliage_facts_early_on(std::env::var("D2R_FOLIAGE_FACTS_EARLY").ok().as_deref());
        println!("906 early: foliage facts {}", if on { "sent before the grass facts, grass on its own thread (D2R_FOLIAGE_FACTS_EARLY=0 off)" } else { "sent with the grass facts (D2R_FOLIAGE_FACTS_EARLY=0)" });
        on
    })
}
pub fn foliage_facts_early_on(v: Option<&str>) -> bool {
    v.is_none_or(|v| v.trim() != "0")
}

/// The foliage pair translations on their own thread (D2R_FOLIAGE_PAIR_THREAD=0 off).
#[cfg(feature = "map-scene")]
pub fn pair_thread() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = pair_thread_on(std::env::var("D2R_FOLIAGE_PAIR_THREAD").ok().as_deref());
        println!("906 pairthread: foliage pair translations {}", if on { "on their own thread (D2R_FOLIAGE_PAIR_THREAD=0 off)" } else { "inline on the facts worker (D2R_FOLIAGE_PAIR_THREAD=0)" });
        on
    })
}
#[cfg(any(test, feature = "map-scene"))]
pub fn pair_thread_on(v: Option<&str>) -> bool {
    v.is_none_or(|v| v.trim() != "0")
}

/// "906 UPLOAD
/// STALL ... 2 pending uploads, 7 windows bound, none bound for 50 s" at frame 304 although both uploads (48-64,
/// 48-80) had begun 0.0 s before (UPLOAD PROBE: in_queue, steps 0, flights 0). The frame thread itself made frames
/// 300 -> 304 in about 48 s (t 36 -> 84 s; only MEM lines between), so the stall clock, last set on the frame 297
/// with nothing pending, had run while no upload existed. No scheduler race between the two queued windows: they
/// were queued in the frame that reported them. Now the stall age is measured from the later of the last progress
/// and the oldest pending upload's begin: an upload cannot have stalled longer than it has existed. A real stall
/// (an upload begun long ago, nothing bound since) still reports after [`UPLOAD_STALL_S`]. The 48 s frame-thread
/// block is separate (UNRESOLVED; the frame watchdog / hitch spans name it). `D2R_UPLOAD_STALL_BEGIN=0`: the
/// age from the last progress only, as before. AUTHORED host diagnostic. The connected client shares this path
/// (window mode: the false line printed and play continued).
pub const UPLOAD_STALL_BEGIN_ENV: &str = "D2R_UPLOAD_STALL_BEGIN";
fn upload_stall_begin_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(UPLOAD_STALL_BEGIN_ENV).map_or(true, |v| v.trim() != "0"))
}
/// How long the pending uploads have gone without a bound window (see [`UPLOAD_STALL_BEGIN_ENV`]).
pub fn upload_stall_age(progress_at: Instant, first_begun: Option<Instant>, now: Instant) -> Duration {
    stall_age_from(progress_at, first_begun.filter(|_| upload_stall_begin_on()), now)
}
fn stall_age_from(progress_at: Instant, first_begun: Option<Instant>, now: Instant) -> Duration {
    now.saturating_duration_since(first_begun.map_or(progress_at, |b| b.max(progress_at)))
}

trait LegacyUploadQueue {
    fn set_eager(&self, on: bool);
    fn set_loading(&self, on: bool);
    fn withdraw_all_pending(&mut self) -> usize;
    fn is_resident(&self, key: &str) -> bool;
    fn reap_retired(&mut self);
}

impl LegacyUploadQueue for Uploads<gpu::UploadQueue> {
    fn set_eager(&self, on: bool) {
        self.queue().set_eager(on);
    }
    fn set_loading(&self, on: bool) {
        self.queue().set_loading(on);
    }
    fn withdraw_all_pending(&mut self) -> usize {
        self.withdraw_pending(&[]).unwrap_or(0)
    }
    fn is_resident(&self, key: &str) -> bool {
        Uploads::is_resident(self, key)
    }
    fn reap_retired(&mut self) {
        let _ = Uploads::reap_retired(self);
    }
}

// Withdraw in-flight 3D uploads while Legacy 2D owns the swapchain so background workers never spin on full stage batches.
fn pause_uploads_for_legacy_2d<Q: LegacyUploadQueue>(
    uploads: &mut Q,
    upload_started: &mut BTreeMap<String, Instant>,
    upload_progress_at: &mut Option<Instant>,
) -> usize {
    uploads.set_eager(false);
    uploads.set_loading(false);
    let withdrawn = uploads.withdraw_all_pending();
    upload_started.retain(|k, _| uploads.is_resident(k));
    *upload_progress_at = None;
    uploads.reap_retired();
    withdrawn
}

/// Skip empty planar reflection passes when no reflective planes are visible in the frustum
/// (and water/lava either have no pass or can reuse ASSAO's linearized depth). Off: `D2R_PPR_SKIP_EMPTY=0`.
pub const PPR_SKIP_EMPTY_ENV: &str = "D2R_PPR_SKIP_EMPTY";

fn ppr_skip_empty_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| ppr_skip_empty_for(std::env::var(PPR_SKIP_EMPTY_ENV).ok().as_deref()))
}

fn ppr_skip_empty_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

fn liquid_depth_reusable(roof: bool, monster_dither: bool, matching_range: bool) -> bool {
    !roof && !monster_dither && matching_range
}

#[derive(Debug, PartialEq, Eq)]
enum PprWork {
    Full,
    LinearizeOnly,
    None,
}

// Even with the outer skip disabled, encode returns before linearizing empty rows.
fn ppr_after_write(planes_empty: bool, need_water_or_lava: bool) -> PprWork {
    if !planes_empty {
        PprWork::Full
    } else if need_water_or_lava {
        PprWork::LinearizeOnly
    } else {
        PprWork::None
    }
}

/// Decides whether the 4 full-res PPR passes can be skipped completely on this frame.
pub fn should_skip_empty_ppr(skip_enabled: bool, planes_empty: bool, need_water_or_lava: bool, assao_linear_usable: bool) -> bool {
    skip_enabled && planes_empty && (!need_water_or_lava || assao_linear_usable)
}

/// Skip repeating List-0 AlphaThreshold prepass in the Standard pass when it already ran before D0 capture
/// (only List-2 floor AT draws remain for the Standard pass). Off: `D2R_AT_PREPASS_DEDUP=0`.
pub const AT_PREPASS_DEDUP_ENV: &str = "D2R_AT_PREPASS_DEDUP";

fn at_prepass_dedup_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| at_prepass_dedup_for(std::env::var(AT_PREPASS_DEDUP_ENV).ok().as_deref()))
}

fn at_prepass_dedup_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

/// Decides whether the Standard-pass AlphaThreshold prepass only needs List-2 floor draws.
pub fn should_record_at_floor_only_in_standard(at_early: bool, dedup_enabled: bool) -> bool {
    at_early && dedup_enabled
}

/// Frustum-cull and front-to-back sort List-2 Standard floor-model depth chunks. Off: `D2R_FLOOR_DEPTH_CULL=0`.
pub const FLOOR_DEPTH_CULL_ENV: &str = "D2R_FLOOR_DEPTH_CULL";

fn floor_depth_cull_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| floor_depth_cull_for(std::env::var(FLOOR_DEPTH_CULL_ENV).ok().as_deref()))
}

fn floor_depth_cull_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

fn compute_shadow_hidden_hash(
    bound_casters: &BTreeMap<String, sh::CasterWindow>,
    bound_alpha: &BTreeMap<String, at::AlphaThresholdWindow>,
) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut any = false;
    for (k, c) in bound_casters {
        let ch = c.hidden_hash();
        if ch != 0 {
            any = true;
            for b in k.as_bytes() {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            h ^= ch;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    for (k, a) in bound_alpha {
        let hc = a.hidden_count() as u64;
        if hc != 0 {
            any = true;
            for b in k.as_bytes() {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            h ^= hc;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    if any { h } else { 0 }
}

#[cfg(test)]
mod stall_tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    /// The druid case: the clock ran 50 s with nothing pending, the uploads began now: no stall.
    #[test]
    fn stall_an_upload_begun_now_has_not_stalled() {
        let now = Instant::now() + Duration::from_secs(100);
        let progress = now - Duration::from_secs(50);
        assert_eq!(super::stall_age_from(progress, Some(now), now), Duration::ZERO);
        assert_eq!(super::stall_age_from(progress, None, now), Duration::from_secs(50), "off: as before");
    }
    /// A real stall: begun 40 s ago, nothing bound for 35 s: the age is 35 s, over the limit.
    #[test]
    fn stall_a_real_stall_still_counts() {
        let now = Instant::now() + Duration::from_secs(100);
        let age = super::stall_age_from(now - Duration::from_secs(35), Some(now - Duration::from_secs(40)), now);
        assert_eq!(age, Duration::from_secs(35));
        assert!(age > Duration::from_secs(super::UPLOAD_STALL_S));
        let age = super::stall_age_from(now - Duration::from_secs(60), Some(now - Duration::from_secs(31)), now);
        assert_eq!(age, Duration::from_secs(31), "the oldest pending begin bounds the age");
    }

    #[test]
    fn legacy_2d_pause_withdraws_pending_uploads_and_resets_stall_clock() {
        struct MockUploads {
            eager: AtomicBool,
            loading: AtomicBool,
            pending: BTreeSet<String>,
            resident: BTreeSet<String>,
            reaped: usize,
        }
        impl super::LegacyUploadQueue for MockUploads {
            fn set_eager(&self, on: bool) { self.eager.store(on, Ordering::Release); }
            fn set_loading(&self, on: bool) { self.loading.store(on, Ordering::Release); }
            fn withdraw_all_pending(&mut self) -> usize {
                let n = self.pending.len();
                self.pending.clear();
                n
            }
            fn is_resident(&self, key: &str) -> bool { self.resident.contains(key) }
            fn reap_retired(&mut self) { self.reaped += 1; }
        }

        let mut uploads = MockUploads {
            eager: AtomicBool::new(true),
            loading: AtomicBool::new(true),
            pending: ["96-192".into(), "112-80".into()].into_iter().collect(),
            resident: ["16-32".into()].into_iter().collect(),
            reaped: 0,
        };
        let t0 = Instant::now();
        let mut started = BTreeMap::from([
            ("96-192".into(), t0),
            ("112-80".into(), t0),
            ("16-32".into(), t0),
        ]);
        let mut progress_at = Some(t0);

        let withdrawn = super::pause_uploads_for_legacy_2d(&mut uploads, &mut started, &mut progress_at);
        assert_eq!(withdrawn, 2);
        assert!(!uploads.eager.load(Ordering::Acquire));
        assert!(!uploads.loading.load(Ordering::Acquire));
        assert!(uploads.pending.is_empty());
        assert!(uploads.resident.contains("16-32"), "already-resident 3D windows stay warm");
        assert_eq!(started.keys().cloned().collect::<Vec<_>>(), vec!["16-32".to_string()]);
        assert!(progress_at.is_none());
        assert_eq!(uploads.reaped, 1);
    }
}

/// Only successfully staged foliage has this frame's lighting and wind.
/// A bound but refused window can retain a previous frame's constants.
#[cfg(feature = "map-scene")]
fn staged_clutter_donor<'a>(host: Option<&str>, visible: &'a [String], casters: &'a [String], allow_fallback: bool) -> Option<&'a str> {
    host.and_then(|key| visible.iter().chain(casters).find(|k| k.as_str() == key))
        .or_else(|| if allow_fallback { visible.first() } else { None })
        .map(String::as_str)
}

#[cfg(test)]
pub mod pairthread_tests {
    #[cfg(feature = "map-scene")]
    #[test]
    fn clutter_donor_requires_successful_staging_and_keeps_terrain_fallback() {
        use super::staged_clutter_donor as select;
        let visible = ["first".into(), "second".into()];
        let casters = ["shadow".into()];
        assert_eq!(select(Some("second"), &visible, &casters, true), Some("second"));
        assert_eq!(select(Some("shadow"), &visible, &casters, true), Some("shadow"));
        assert_eq!(select(Some("refused"), &visible, &casters, true), Some("first"));
        assert_eq!(select(Some("refused"), &visible, &casters, false), None);
        assert_eq!(select(Some("refused"), &[], &casters, true), None);
        assert_eq!(select(None, &[], &casters, true), None);
    }

    #[test]
    fn the_pair_thread_is_on_unless_switched_off() {
        assert!(super::pair_thread_on(None));
        assert!(super::pair_thread_on(Some("1")));
        assert!(!super::pair_thread_on(Some("0")));
    }

    #[test]
    fn early_foliage_facts_are_on_unless_switched_off() {
        assert!(super::foliage_facts_early_on(None));
        assert!(super::foliage_facts_early_on(Some("1")));
        assert!(!super::foliage_facts_early_on(Some(" 0")));
    }

    #[test]
    fn demand_arc_caster_and_empty_drawn_cull_gates() {
        assert!(super::hole_fast_upload_value(None));
        assert!(super::hole_fast_upload_value(Some("1")));
        assert!(!super::hole_fast_upload_value(Some("0")));
        assert_eq!(super::camera_fallback_cull_xz([100.0, -50.0], 480.0), [-380.0, -530.0, 580.0, 430.0]);
    }

    #[test]
    fn terrain_bind_per_frame_cap_parses_defaults_and_overrides() {
        assert_eq!(super::terrain_bind_per_frame_for(None), 2);
        assert_eq!(super::terrain_bind_per_frame_for(Some("")), 2);
        assert_eq!(super::terrain_bind_per_frame_for(Some("bad")), 2);
        assert_eq!(super::terrain_bind_per_frame_for(Some("0")), 0);
        assert_eq!(super::terrain_bind_per_frame_for(Some("1")), 1);
        assert_eq!(super::terrain_bind_per_frame_for(Some(" 4 ")), 4);
    }

    #[test]
    fn session_render_state_reset_is_idempotent() {
        super::OTHER_FLIPS.store(3, std::sync::atomic::Ordering::Relaxed);
        super::HAIR_DID_FLIP.store(1, std::sync::atomic::Ordering::Relaxed);
        super::super::generated::NEAR_SET_DONE.store(true, std::sync::atomic::Ordering::Release);
        super::super::caster_wait::set_live();
        super::super::roof_fade::hover_warp_live([1.0, 2.0], None, 50.0);
        crate::map_environment::set_cloak_of_shadows(true);

        super::reset_session_render_state(true);
        assert_eq!(super::OTHER_FLIPS.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert_eq!(super::HAIR_DID_FLIP.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert!(!super::super::generated::NEAR_SET_DONE.load(std::sync::atomic::Ordering::Acquire));

        // Second call with full device pipeline release must stay idempotent and clean.
        super::reset_session_render_state(false);
        super::reset_session_render_state(false);
        assert_eq!(super::OTHER_FLIPS.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert_eq!(super::HAIR_DID_FLIP.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert!(!super::super::generated::NEAR_SET_DONE.load(std::sync::atomic::Ordering::Acquire));
    }

    #[test]
    fn monster_dither_requires_fresh_liquid_depth() {
        use super::{PprWork, liquid_depth_reusable, ppr_after_write, should_skip_empty_ppr};
        assert!(liquid_depth_reusable(false, false, true));
        assert!(!liquid_depth_reusable(true, false, true));
        assert!(!liquid_depth_reusable(false, false, false));
        let reusable = liquid_depth_reusable(false, true, true);
        assert!(should_skip_empty_ppr(true, true, false, reusable));
        assert!(!should_skip_empty_ppr(true, false, true, reusable));
        assert_eq!(ppr_after_write(false, true), PprWork::Full);
        assert!(!should_skip_empty_ppr(true, true, true, reusable),
            "liquids must not borrow monster-dithered depth");
        assert_eq!(ppr_after_write(true, true), PprWork::LinearizeOnly);
    }

    #[test]
    #[ignore = "installed game files (D2R_GAME_FILES)"]
    fn generated_particle_catalogue_cache_hit_matches_uncached_across_acts() {
        struct EnvGuard {
            key: &'static str,
            prev: Option<String>,
        }
        impl EnvGuard {
            fn set(key: &'static str, val: Option<&str>) -> Self {
                let prev = std::env::var(key).ok();
                unsafe {
                    match val {
                        Some(v) => std::env::set_var(key, v),
                        None => std::env::remove_var(key),
                    }
                }
                Self { key, prev }
            }
        }
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                unsafe {
                    match &self.prev {
                        Some(v) => std::env::set_var(self.key, v),
                        None => std::env::remove_var(self.key),
                    }
                }
            }
        }

        let _gf = d2r_assets::gamefiles::require();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let shape = |c: &crate::map_particles::Catalogue| -> std::collections::BTreeMap<String, usize> {
            c.effects.iter().map(|(k, v)| (k.clone(), v.records.len())).collect()
        };

        super::clear_particle_catalogue_cache();
        let _keep_on = EnvGuard::set(super::super::particles::CATALOGUE_KEEP_ENV, Some("1"));
        let cold_base = super::generated_particle_catalogue(&root, false, false, true, None).unwrap();
        let t_hit_base = std::time::Instant::now();
        let warm_base = super::generated_particle_catalogue(&root, false, false, true, None).unwrap();
        let hit_base_ms = t_hit_base.elapsed().as_secs_f64() * 1e3;
        assert!(hit_base_ms < 50.0, "base cache hit took {hit_base_ms:.2} ms (expected < 50 ms)");
        assert!(std::sync::Arc::ptr_eq(&cold_base, &warm_base));

        let fortress_first = super::generated_particle_catalogue(&root, false, false, true, Some(103)).unwrap();
        let t_hit_fort = std::time::Instant::now();
        let fortress_second = super::generated_particle_catalogue(&root, false, false, true, Some(103)).unwrap();
        let hit_fort_ms = t_hit_fort.elapsed().as_secs_f64() * 1e3;
        assert!(hit_fort_ms < 50.0, "Act IV Fortress cache hit took {hit_fort_ms:.2} ms (expected < 50 ms)");
        assert_eq!(shape(&fortress_first), shape(&fortress_second));

        let lava_first = super::generated_particle_catalogue(&root, false, false, true, Some(107)).unwrap();
        let t_hit_lava = std::time::Instant::now();
        let lava_second = super::generated_particle_catalogue(&root, false, false, true, Some(107)).unwrap();
        let hit_lava_ms = t_hit_lava.elapsed().as_secs_f64() * 1e3;
        assert!(hit_lava_ms < 50.0, "Act IV Lava cache hit took {hit_lava_ms:.2} ms (expected < 50 ms)");
        assert_eq!(shape(&lava_first), shape(&lava_second));

        drop(_keep_on);
        let _keep_off = EnvGuard::set(super::super::particles::CATALOGUE_KEEP_ENV, Some("0"));
        let uncached_base = super::generated_particle_catalogue(&root, false, false, true, None).unwrap();
        let uncached_fort = super::generated_particle_catalogue(&root, false, false, true, Some(103)).unwrap();
        let uncached_lava = super::generated_particle_catalogue(&root, false, false, true, Some(107)).unwrap();

        assert_eq!(shape(&warm_base), shape(&uncached_base));
        assert_eq!(shape(&fortress_second), shape(&uncached_fort));
        assert_eq!(shape(&lava_second), shape(&uncached_lava));
    }

    #[test]
    fn empty_ppr_skip_guard_matrix() {
        assert!(super::ppr_skip_empty_for(None));
        assert!(super::ppr_skip_empty_for(Some("1")));
        assert!(!super::ppr_skip_empty_for(Some("0")));
        assert!(!super::ppr_skip_empty_for(Some(" 0 ")));

        // Dry/dungeon frame (no planes, no water/lava): skip regardless of ASSAO state.
        assert!(super::should_skip_empty_ppr(true, true, false, false));
        assert!(super::should_skip_empty_ppr(true, true, false, true));
        // Water/lava present with no reflective planes: skip only when ASSAO linear depth is reusable.
        assert!(super::should_skip_empty_ppr(true, true, true, true));
        assert!(!super::should_skip_empty_ppr(true, true, true, false));
        // Reflective planes visible: never skip PPR.
        assert!(!super::should_skip_empty_ppr(true, false, false, true));
        assert!(!super::should_skip_empty_ppr(true, false, true, true));
        // Kill switch off: never skip PPR.
        assert!(!super::should_skip_empty_ppr(false, true, false, true));
    }

    #[test]
    fn alpha_prepass_dedup_and_floor_depth_cull_switches() {
        assert_eq!(super::AT_PREPASS_DEDUP_ENV, "D2R_AT_PREPASS_DEDUP");
        assert!(super::at_prepass_dedup_for(None));
        assert!(super::at_prepass_dedup_for(Some("1")));
        assert!(!super::at_prepass_dedup_for(Some("0")));
        assert!(!super::at_prepass_dedup_for(Some(" 0 ")));

        assert!(super::should_record_at_floor_only_in_standard(true, true));
        assert!(!super::should_record_at_floor_only_in_standard(true, false));
        assert!(!super::should_record_at_floor_only_in_standard(false, true));
        assert!(!super::should_record_at_floor_only_in_standard(false, false));

        assert_eq!(super::FLOOR_DEPTH_CULL_ENV, "D2R_FLOOR_DEPTH_CULL");
        assert!(super::floor_depth_cull_for(None));
        assert!(super::floor_depth_cull_for(Some("1")));
        assert!(!super::floor_depth_cull_for(Some("0")));
        assert!(!super::floor_depth_cull_for(Some(" 0 ")));
    }
}

/// Default cap on synchronous frame-thread `TerrainWindow::bind` calls per live gameplay frame
/// (`D2R_TERRAIN_BIND_PER_FRAME=0` uncapped). Loading and priming frames are always uncapped.
pub const DEFAULT_TERRAIN_BIND_PER_FRAME: usize = 2;

fn terrain_bind_per_frame_for(raw: Option<&str>) -> usize {
    raw.and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(DEFAULT_TERRAIN_BIND_PER_FRAME)
}

fn terrain_bind_per_frame() -> usize {
    static CAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| terrain_bind_per_frame_for(std::env::var("D2R_TERRAIN_BIND_PER_FRAME").ok().as_deref()))
}

/// Resets shared GPU/CPU render state at a frontend <-> gameplay session boundary so buffers,
/// timestamps, per-act lighting/shadow state, pending terrain rings and upload staging belts
/// never leak across repeated joins. When `keep_device_pipelines` is true (shared `AppGpu` stays
/// alive), compiled device pipelines stay warm for instant reuse on the next join; when false,
/// device-scoped pipeline and resident-ring caches are also dropped. Idempotent.
pub(crate) fn reset_session_render_state(keep_device_pipelines: bool) {
    crate::frame_upload::release();
    crate::framecap::viewer::reset();
    crate::terrain_cache_compute::release_pending_rings();
    crate::map_environment::reset_session_state();
    super::caster_wait::reset();
    super::roof_fade::clear_warp_hover();
    super::warp_light::reset_session();
    super::item_gleam::reset();
    super::reveal_parts::reset();
    super::ambient_critters::reset_session();
    super::generated::NEAR_SET_DONE.store(false, std::sync::atomic::Ordering::Release);
    OTHER_FLIPS.store(0, std::sync::atomic::Ordering::Relaxed);
    HAIR_DID_FLIP.store(0, std::sync::atomic::Ordering::Relaxed);
    if !keep_device_pipelines {
        crate::terrain_cache_compute::release_resident_rings();
        crate::map_terrain::release_pipeline_cache();
        crate::map_standard::release_pipeline_cache();
        #[cfg(feature = "map-particles")]
        crate::map_particles::particle_gpu::release_pair_pipeline_cache();
        crate::shader_checks::clear_memo();
    }
}

/// Flips of the passes other than the hair last frame, and the hair's flips this frame.
pub static OTHER_FLIPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static HAIR_DID_FLIP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// The HDR target holding the scene so far (the fixed `hdr` without a pair).
pub fn hdr_now(hdr: &wgpu::Texture, hdr_v: &wgpu::TextureView) -> (wgpu::Texture, wgpu::TextureView) {
    crate::hdr_pair::current_for(hdr).unwrap_or_else(|| (hdr.clone(), hdr_v.clone()))
}

/// `there` runs on a scoped thread while
/// `here` runs on this one, so two independent pipeline sets of `Scene::new` compile at the same time on a cold DXIL
/// cache. A thread that cannot start leaves `there` to this thread after `here`. `D2R_SCENE_PIPES=0`: `here`,
/// then `there`, on this thread (the former order).
fn build_in_parallel<A, B: Send>(name: &str, here: impl FnOnce() -> A, there: impl FnOnce() -> B + Send) -> (A, B) {
    if !parallel_scene_pipelines_enabled() {
        let a = here();
        return (a, there());
    }
    let slot = Mutex::new(Some(there));
    std::thread::scope(|scope| {
        let base = std::thread::current().name().unwrap_or("Scene::new").to_string();
        let handle = std::thread::Builder::new().name(format!("{base} {name} (pipes0130)")).spawn_scoped(scope, || slot.lock().unwrap_or_else(|p| p.into_inner()).take().map(|f| f())).ok();
        let a = here();
        let b = handle.and_then(|h| h.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
        let b = b.unwrap_or_else(|| (slot.lock().unwrap_or_else(|p| p.into_inner()).take().expect("beside0130: runs once"))());
        (a, b)
    })
}

/// `D2R_SCENE_BESIDE=0` builds the start pieces and the grass domain in their old
/// place in `Scene::new`.
fn scene_beside_on() -> bool {
    std::env::var("D2R_SCENE_BESIDE").map_or(true, |v| v.trim() != "0")
}

/// A start step on its own thread, joined where its result is needed, or when it is
/// dropped, so a failed `Scene::new` leaves no thread of its own behind.
struct Beside<T: Send + 'static>(Option<std::thread::JoinHandle<T>>);
impl<T: Send + 'static> Beside<T> {
    fn spawn(name: &str, f: impl FnOnce() -> T + Send + 'static) -> Result<Self, Any> {
        Ok(Self(Some(std::thread::Builder::new().name(name.into()).spawn(f)?)))
    }
    fn join(mut self) -> T {
        self.0.take().expect("Beside: joined once").join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }
}
impl<T: Send + 'static> Drop for Beside<T> {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            let _ = h.join();
        }
    }
}

/// `D2R_SCENE_PIPES_ATONCE=0` builds the shadow caster, AlphaThreshold and
/// terrain shadow pipelines after the terrain and Standard pipelines, in their old steps.
fn scene_pipes_at_once_on() -> bool {
    std::env::var("D2R_SCENE_PIPES_ATONCE").map_or(true, |v| v.trim() != "0")
}

/// `D2R_SCENE_PIPES=0` turns the parallel `Scene::new` pipeline sets off.
fn parallel_scene_pipelines_enabled() -> bool {
    std::env::var("D2R_SCENE_PIPES").map_or(true, |v| v.trim() != "0")
}

impl Scene {
    /// Drops the closed
    /// scene field by field in declaration order (the order a plain drop uses) and names the fields that took 20 ms
    /// or more. Timing only; `D2R_CLOSE_LAPS=0` drops it in one piece.
    pub(crate) fn drop_timed(mut self) -> String {
        self.join_particles_latch();
        self.particle_worker.finish();
        let t0 = std::time::Instant::now();
        let mut slow: Vec<String> = Vec::new();
        let Scene {
            avatar_footsteps: _,
            bench_trace: _,
            bench_pass: _,
            support_lease, support_request, support_submitted, body_request, body_frame_owner, body_submitted, render_workers, dev,
            ahead_views, health, args, env, light_sources, camp, sanctuary, emitter_anchor,
            env_objects, light_bytes, light_tiles, light_tile_scratch, light_tiles_next, light_points, light_tile_writes, connected_hero, frontend, frontend_detail, warlock_outline: _, warlock_outline_withheld: _,
            others, player_actor, hide_avatar_dead, unit_at, cast_clock, skull_cores, model_missiles, hammer_body112, standard_bodies,
            vine_death_ahead, rock_ahead, models_ahead, stencil_mesh,
            camp_models, camp_models_enabled, hydra_heads, diab_prisons, cows, objects, ground_items, ground_item_actors,
            weapons, water_materials, water_deferred, water_job, lava, world_extra, pipeline, ring, standard_pipeline,
            ring_m, grass_dom, uploads, limits, display, atmosphere, smaa, assao,
            atmo_env, caster_pipe, preview_alpha, caster_warm, caster_warm_sent, caster_warm_checked, caster_warm_rx, shadow_targets,
            shadow_static_slice0, shadow_slice0_cache: _, shadow_slice1_cache: _, shadow_static_casters_gen: _, decals,
            terrain_shadow, depth_policy, bestiary_key_off, bound_casters, bound_alpha, caster_bounds, bounds_rx, refl_programs,
            census_job, census, generated, refl_gpu, p_streamer, p_gpu, particle_worker, pending_particle_error: _, last_particle_wait_us: _, last_particle_draws: _, p_slots, castbg,
            p_lit_images, hdr, hdr_v, normal_v, depth_v, caster_depth, sr, render_scaler, resolution_scale: _, smaa_programs, kit_inputs,
            display_bloom, ts, bound, resident_keys, bound_models, bound_grass, grass_released, bound_foliage, foliage_shared,
            binder, instance_models, finisher, dropper, frames_done, bind_inflight, evict_gen, frame_now,
            clock_base, world_time, world_dt, pair_rx, pipes, foliage_kind_refused, gpu_last_wanted, upload_started,
            missing_open, missing_stage_frames, missing_intervals, upload_walls, upload_seeded, prime_waited, upload_first, facts_tx, facts_rx,
            extra_tx, extra_rx, extra_received, fact_frames, coverages, coverage_submissions, late_end_allowed: _, late_end: _, late_present_ms: _, pending_gpu, gpu_times, events,
            gpu_evictions, cached_reuploads, refusals, submit_before_present, upload_keeps, bind_refused, evicted_ever, prewarmed,
            vram, vram_bar, vram_key, vram_at, vram_holds, vram_evictions, vram_cap, vram_base, view_cap, window_est, idle_wish, vram_cap_holds,
            vram_peak, anchor_bound_peak, idle_keep, prime_no_draw, hole_last, visible_missing_last, upload_probe_print, upload_progress_at, shadow_unfitted_frames,
            terrain_ring_overflow_logged, ring_m_full_since, shadow_unfitted_since, near_set_done: _, copy_probe_tex, receipt, workers, roof: _, glass: _, roof_ghost: _, weighted: _, world_spot: _,
            model_decals: _, model_decals_logged: _, model_decals_traced: _, model_decals_boxed: _, // receives_decals / lightmask
        } = self;
        macro_rules! timed {
            ($($f:ident)*) => {$({
                let t = std::time::Instant::now();
                {
                    let _dropped = $f;
                }
                let ms = t.elapsed().as_secs_f64() * 1e3;
                if ms >= 20. {
                    slow.push(format!("{} {ms:.0}", stringify!($f)));
                }
            })*};
        }
        // Retire the scene token before either drop path starts tearing down workers.
        timed!(vine_death_ahead rock_ahead models_ahead);
        let par_drop = std::env::var("D2R_CLOSE_PAR_DROP").map_or(true, |v| v.trim() != "0");
        if par_drop {
            // loadperf Report 73: stop/drop worker threads first, then release the 4 heaviest
            // GPU resource groups concurrently inside `thread::scope` before dropping `dev`, so
            // `close` finishes in ~1/3 the wall time with 100% VRAM freed before return.
            // `D2R_CLOSE_PAR_DROP=0`: sequential drop, as before.
            timed!(
                support_lease support_request support_submitted body_request body_frame_owner body_submitted
                render_workers ahead_views particle_worker finisher dropper workers water_job census_job castbg caster_warm
            );
            let mut par_slow: Vec<String> = Vec::new();
            let (s_a, s_b, s_c, s_d) = std::thread::scope(|s| {
                let ha = s.spawn(move || {
                    let t = std::time::Instant::now();
                    drop((bound_casters, bound_alpha, caster_pipe, preview_alpha, shadow_targets, shadow_static_slice0, terrain_shadow, caster_bounds, bounds_rx, decals));
                    let ms = t.elapsed().as_secs_f64() * 1e3;
                    (ms >= 20.).then(|| format!("par_casters_alpha {ms:.0}"))
                });
                let hb = s.spawn(move || {
                    let t = std::time::Instant::now();
                    drop((bound_models, bound_foliage, bound_grass, bound, foliage_shared, instance_models, grass_released, resident_keys));
                    let ms = t.elapsed().as_secs_f64() * 1e3;
                    (ms >= 20.).then(|| format!("par_bounds_foliage {ms:.0}"))
                });
                let hc = s.spawn(move || {
                    let t = std::time::Instant::now();
                    drop((atmosphere, display, smaa, assao, atmo_env, grass_dom, refl_gpu, refl_programs, display_bloom, hdr, hdr_v, normal_v, depth_v, caster_depth, copy_probe_tex, render_scaler, smaa_programs, kit_inputs));
                    let ms = t.elapsed().as_secs_f64() * 1e3;
                    (ms >= 20.).then(|| format!("par_post_atmo {ms:.0}"))
                });
                let td = std::time::Instant::now();
                // DLSS SR stays on this thread: NGX calls (its Drop releases the feature and parameters) must not
                // move to a worker, and with D2R_NGX_SDK set its raw NGX handles are not Send.
                drop(sr);
                drop((
                    p_gpu, p_streamer, p_slots, p_lit_images, cows, camp, camp_models,
                    player_actor, connected_hero, others, frontend, frontend_detail, weapons,
                    lava, water_materials, water_deferred, pipeline, ring, standard_pipeline, ring_m, uploads,
                    skull_cores, model_missiles, hammer_body112, standard_bodies, stencil_mesh, hydra_heads,
                    diab_prisons, objects, ground_items, ground_item_actors, env_objects,
                ));
                let md = td.elapsed().as_secs_f64() * 1e3;
                let sd = (md >= 20.).then(|| format!("par_units_particles {md:.0}"));
                (ha.join().ok().flatten(), hb.join().ok().flatten(), hc.join().ok().flatten(), sd)
            });
            for item in [s_a, s_b, s_c, s_d].into_iter().flatten() {
                par_slow.push(item);
            }
            slow.extend(par_slow);
            timed!(
                health args env light_sources sanctuary emitter_anchor light_bytes light_tiles
                light_tile_scratch light_tiles_next light_points light_tile_writes
                unit_at cast_clock camp_models_enabled limits caster_warm_sent caster_warm_checked caster_warm_rx
                depth_policy bestiary_key_off census generated ts binder frames_done bind_inflight
                evict_gen frame_now clock_base world_time world_dt pair_rx pipes foliage_kind_refused
                gpu_last_wanted upload_started missing_open missing_stage_frames missing_intervals upload_walls
                upload_seeded prime_waited upload_first facts_tx facts_rx extra_tx extra_rx
                extra_received fact_frames coverages coverage_submissions pending_gpu gpu_times events gpu_evictions cached_reuploads
                refusals submit_before_present upload_keeps bind_refused evicted_ever prewarmed vram vram_bar
                vram_key vram_at vram_holds vram_evictions vram_cap vram_base view_cap window_est idle_wish vram_cap_holds vram_peak anchor_bound_peak
                idle_keep prime_no_draw hole_last visible_missing_last upload_probe_print upload_progress_at
                shadow_unfitted_frames terrain_ring_overflow_logged ring_m_full_since shadow_unfitted_since
                receipt dev
            );
            reset_session_render_state(super::client::keep_device_caches_live());
            return format!(
                "{:.0} ms in all (par_drop; D2R_CLOSE_PAR_DROP=0 seq); fields of 20 ms or more (ms): {}",
                t0.elapsed().as_secs_f64() * 1e3,
                if slow.is_empty() { "none".to_owned() } else { slow.join(", ") }
            );
        }
        timed!(
            support_lease support_request support_submitted body_request body_frame_owner body_submitted render_workers dev ahead_views health
            args env light_sources camp sanctuary emitter_anchor env_objects light_bytes light_tiles light_tile_scratch light_tiles_next light_points
            light_tile_writes connected_hero frontend frontend_detail others player_actor hide_avatar_dead unit_at cast_clock skull_cores model_missiles
            hammer_body112 standard_bodies stencil_mesh camp_models camp_models_enabled hydra_heads diab_prisons cows objects ground_items ground_item_actors
            weapons water_materials water_deferred water_job lava world_extra pipeline ring standard_pipeline ring_m grass_dom
            uploads limits display atmosphere smaa assao atmo_env caster_pipe preview_alpha caster_warm
            caster_warm_sent caster_warm_checked caster_warm_rx shadow_targets shadow_static_slice0 decals terrain_shadow depth_policy bestiary_key_off bound_casters bound_alpha caster_bounds
            bounds_rx refl_programs census_job census generated refl_gpu p_streamer p_gpu particle_worker p_slots castbg
            p_lit_images hdr hdr_v normal_v depth_v caster_depth copy_probe_tex sr render_scaler smaa_programs kit_inputs display_bloom ts
            bound resident_keys bound_models bound_grass grass_released bound_foliage foliage_shared binder instance_models finisher dropper
            frames_done bind_inflight evict_gen frame_now clock_base world_time world_dt pair_rx pipes foliage_kind_refused
            gpu_last_wanted upload_started missing_open missing_stage_frames missing_intervals upload_walls upload_seeded prime_waited upload_first facts_tx facts_rx
            extra_tx extra_rx extra_received fact_frames coverages coverage_submissions pending_gpu gpu_times events gpu_evictions cached_reuploads
            refusals submit_before_present upload_keeps bind_refused evicted_ever prewarmed vram vram_bar vram_key vram_at
            vram_holds vram_evictions vram_cap vram_base view_cap window_est idle_wish vram_cap_holds vram_peak anchor_bound_peak idle_keep prime_no_draw hole_last visible_missing_last upload_probe_print
            upload_progress_at shadow_unfitted_frames terrain_ring_overflow_logged ring_m_full_since shadow_unfitted_since receipt workers
        );
        reset_session_render_state(super::client::keep_device_caches_live());
        format!("{:.0} ms in all; fields of 20 ms or more (ms): {}", t0.elapsed().as_secs_f64() * 1e3, if slow.is_empty() { "none".to_owned() } else { slow.join(", ") })
    }
}

#[cfg(test)]
mod particle_pair_cache_lifecycle_tests {
    #[test]
    fn reset_session_render_state_keep_true_preserves_pair_pipeline_generation() {
        #[cfg(feature = "map-particles")]
        let before = crate::map_particles::particle_gpu::pair_pipeline_cache_generation();
        super::reset_session_render_state(true);
        #[cfg(feature = "map-particles")]
        assert_eq!(
            crate::map_particles::particle_gpu::pair_pipeline_cache_generation(),
            before
        );
    }

    #[test]
    fn reset_session_render_state_keep_false_releases_idempotently() {
        super::reset_session_render_state(false);
        #[cfg(feature = "map-particles")]
        let gen_after_first = crate::map_particles::particle_gpu::pair_pipeline_cache_generation();
        super::reset_session_render_state(false);
        #[cfg(feature = "map-particles")]
        {
            assert_eq!(
                crate::map_particles::particle_gpu::pair_pipeline_cache_generation(),
                gen_after_first
            );
            assert_eq!(crate::map_particles::particle_gpu::release_pair_pipeline_cache(), 0);
        }
    }

    #[test]
    fn world_scene_release_cold_caches_is_idempotent_without_live_device() {
        assert!(!super::super::client::keep_device_caches_live());
        super::super::client::WorldScene::release_cold_caches();
        super::super::client::WorldScene::release_cold_caches();
    }

    #[test]
    fn health_hook_invoked_on_mark_and_reentrant_safe() {
        use std::sync::Mutex;
        const PREFIX: &str = "health_hook_test:";
        static CAPTURED: Mutex<Vec<String>> = Mutex::new(Vec::new());
        struct ClearGuard;
        impl Drop for ClearGuard {
            fn drop(&mut self) {
                super::Health::clear_hook();
            }
        }
        fn record_and_clear(msg: &str) {
            if !msg.starts_with(PREFIX) {
                return;
            }
            CAPTURED.lock().unwrap_or_else(|p| p.into_inner()).push(msg.to_owned());
            if msg == "health_hook_test:reentrant-clear" {
                super::Health::clear_hook();
            }
        }

        let _test_lock = super::HEALTH_HOOK_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _guard = ClearGuard;
        CAPTURED.lock().unwrap_or_else(|p| p.into_inner()).clear();
        super::Health::set_hook(record_and_clear);

        let health = super::Health::default();
        health.mark("health_hook_test:uncaptured: test gpu error".to_owned());
        assert_eq!(health.first().as_deref(), Some("health_hook_test:uncaptured: test gpu error"));
        assert_eq!(
            CAPTURED.lock().unwrap_or_else(|p| p.into_inner()).as_slice(),
            &["health_hook_test:uncaptured: test gpu error"]
        );

        health.mark("health_hook_test:reentrant-clear".to_owned());
        health.mark("health_hook_test:after-clear".to_owned());
        assert_eq!(
            CAPTURED.lock().unwrap_or_else(|p| p.into_inner()).as_slice(),
            &["health_hook_test:uncaptured: test gpu error", "health_hook_test:reentrant-clear"]
        );
    }
}
