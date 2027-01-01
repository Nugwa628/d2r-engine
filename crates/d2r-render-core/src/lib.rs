//! d2r-render-core: the base layer of the renderer (frame, upload, trace and host infrastructure, camera,
//! viewer core). The d2r-render-* crates above re-export it; `d2r_render` re-exports them all.
//!
//! Original-asset renderer on direct wgpu. CPU preparation never publishes GPU residency.
// pretrans: the GPL translator crates are never linked; their API names resolve to the GPL-free
// client, which runs each translation in dxbc-shader-translator.exe.
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_shader_iridia;
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_iridia_terrain;
#[cfg(feature = "gpu")]
pub mod actor_materials;
#[cfg(feature = "gpu")]
pub mod actor_resolve;
#[cfg(feature = "gpu")]
pub mod frame_upload;
/// Persistent worker threads for per-frame parallel steps (std only).
pub mod workers;
/// perf (draws) cut 11: per-frame buffer uploads through one staging belt.
#[cfg(feature = "gpu")]
pub mod upload;
/// Per-frame trace counters (D2R_FRAME_TRACE=<csv>; timing only, std only).
pub mod frame_trace;
pub mod wgpu_log; // Part O wgpu log sink + system commit lines
pub mod heaptrace; // Part O big Rust heap blocks per call site (906 HEAPBIG)
#[cfg(feature = "gpu")]
pub mod gpumem; // Part O live GPU allocations per owner label (906 GPUMEM)
pub mod prodgate; // One window producer at a time above the heap limit (Part O item 2)
pub mod shadersrc; // One shared copy per installed original shader container (RAM cut 3)
#[cfg(feature = "map-foliage")]
pub mod dynoff;
#[cfg(feature = "gpu")]
pub mod descheap; // Window cap from the shader-visible descriptor heap (PF3)
/// Per-pass GPU timestamps into the frame trace (timing only).
#[cfg(feature = "gpu")]
pub mod frame_gpu;
pub mod rect;
#[cfg(feature = "gpu")]
pub mod hdr_pair;
#[cfg(feature = "gpu")]
pub mod shader_checks;
#[cfg(feature = "gpu")]
pub mod gpu_pose;
#[cfg(feature = "gpu")]
pub mod record_shift;
pub mod dred;
pub mod wgsl_hooks;
/// Transient render-target pool (alias classes of non-overlapping extent targets).
#[cfg(feature = "gpu")]
pub mod rt_pool;
#[cfg(feature = "gpu")]
pub mod submit_log;
pub mod crowd; // hitch: crowd split (timing only)
#[doc(hidden)]
pub mod host_jobs;
pub mod host_kind; // Renderer host kind and cast catalogue flag (read below the world host)
pub mod pause; // Pause gate for steps outside the dt / scene clock (EXP orbs)
/// Independent start-up loads at the same time (D2R_LOAD_PARALLEL1177=0 off).
pub mod load;
/// pretrans stage B: the translator warm-up at viewer start and the start-log summary. No-ops
/// without the shader client.
pub mod pretrans {
    #[cfg(feature = "shader-client")]
    const CLIENT: bool = true;
    #[cfg(not(feature = "shader-client"))]
    const CLIENT: bool = false;
    /// Starts `dxbc-shader-translator warm` in the background (`D2R_PRETRANS_WARM=0` off).
    pub fn start_warm() {
        #[cfg(feature = "shader-client")]
        d2r_shader_client::rpc::start_warm();
    }
    /// The warm-up scoped to this program's own earlier requests (`rpc::start_warm_program`).
    pub fn start_warm_program() {
        #[cfg(feature = "shader-client")]
        d2r_shader_client::rpc::start_warm_program();
    }
    /// `PRETRANS shader translations: H cached, M translated` in a translator-client build.
    pub fn summary() -> Option<String> {
        #[cfg(feature = "shader-client")]
        return Some(d2r_shader_client::rpc::summary());
        #[allow(unreachable_code)]
        None
    }
    /// Stops persistent translator worker processes cleanly (`rpc::shutdown_workers`).
    pub fn shutdown() {
        #[cfg(feature = "shader-client")]
        d2r_shader_client::rpc::shutdown_workers();
    }
    /// prefetch: runs `jobs` at the same time when the translations go to the translator program
    /// (`d2r_shader_client::rpc::in_order`: up to half the logical processors), else one after another.
    /// `D2R_PRETRANS_PREFETCH=0`: one after another. Same requests, keys and results either way.
    pub fn at_once<'a>(jobs: Vec<Box<dyn FnOnce() + Send + 'a>>) {
        #[cfg(feature = "shader-client")]
        {
            d2r_shader_client::rpc::in_order(jobs);
            return;
        }
        #[allow(unreachable_code)]
        for job in jobs {
            job();
        }
    }
    pub const fn client() -> bool {
        CLIENT
    }
}
#[cfg(feature = "gpu")]
pub mod vram_tracking;
// 906: interactive viewer core (authored free-fly camera, floor clamp, scripts); CPU only.
pub mod map_viewer;
// The original unit ground ray (units drawn along the view ray onto raised floors), client host only.
pub mod unit_ray;
// world step 2 (monster): host limits, terrain ring order and frame watchdog, moved from the d2r-es viewer (CPU).
pub mod world_limits;
// The end of a GPU batch bin with TerminateProcess after the flushed results (no teardown in the hold).
pub mod batch_exit;
/// Run-time variant switches for the camp grass parity batch (diagnostics, OFF by default).
pub mod grass_probe;
// camera: original gameplay projection type (orthographic with "Perspective" off) and fixed rotation (CPU).
pub mod camera;
// framecap: the game's "Framerate Cap" (Options > Video) pacing after the present (CPU arithmetic + the viewer call).
pub mod framecap;
// formats: render targets in the original's formats (grass visibility first; switches, CPU tests).
#[cfg(feature = "gpu")]
pub mod formats;
// First-start preparation list; the particle entries and their registry are in d2r-render-skills.
pub mod prepared {
    pub mod grass;
    pub mod mesh;
    pub mod shape_frame;
    pub mod texture;
}

use serde::Serialize;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("render input: {0}")]
    Invalid(String),
    #[error("source asset: {0}")]
    Asset(#[from] d2r_assets::Error),
    #[error("source animation: {0}")]
    Animation(#[from] d2r_animation::Error),
    #[error("source motion: {0}")]
    Motion(#[from] d2r_motion::Error),
    #[error("source shader: {0}")]
    Shader(#[from] d2r_shader::ShaderError),
    #[error("IO: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// A plane-oriented particle quad whose source axes span no
    /// plane (a zero or parallel axis). Its quad has no area, so it rasterises nothing; that the
    /// original draws nothing for it is inferred, not GPU-compared. Hosts skip and count the draw.
    #[error("render input: zero-area plane quad ({0}); not drawn")]
    ZeroAreaQuad(String),
    /// A particle program calling functions the native runtime has not ported (a host may leave that effect out).
    #[error("render input: {0}")]
    UnportedProgram(String),
}
pub type Result<T> = std::result::Result<T, Error>;
/// Runs one future to completion on the calling thread (parks until woken).
/// Replaces the Bevy tasks `block_on` (futures-lite) with the same
/// park/unpark loop and no deadline.
pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
    use std::task::{Context, Poll, Wake, Waker};
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.unpark()
        }
    }
    let waker = Waker::from(std::sync::Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}

pub fn block<F: std::future::Future>(f: F) -> F::Output {
    use std::task::{Context, Poll, Wake, Waker};
    struct W(std::thread::Thread);
    impl Wake for W {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.unpark()
        }
    }
    let waker = Waker::from(std::sync::Arc::new(W(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = Box::pin(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park_timeout(std::time::Duration::from_millis(1));
    }
}

/// `Err(Error::Invalid(message))` unless `ok`. Inlined with the failure out of line: hot loops check per element.
#[inline]
pub fn need(ok: bool, message: &str) -> Result<()> {
    #[cold]
    #[inline(never)]
    fn fail(message: &str) -> Result<()> {
        Err(Error::Invalid(message.into()))
    }
    if ok { Ok(()) } else { fail(message) }
}

/// Receipts and original-derived output always go to a new explicit directory.
pub fn new_output(path: &Path) -> Result<()> {
    need(
        !path.exists(),
        "Output exists; preserve prior evidence and choose a new directory",
    )?;
    std::fs::create_dir_all(path)?;
    Ok(())
}
pub fn write_receipt(path: &Path, value: &impl Serialize) -> Result<()> {
    need(!path.exists(), "Receipt already exists")?;
    std::fs::write(path, serde_json::to_string_pretty(value)? + "\n")?;
    Ok(())
}

/// Compilation with the GPU feature does not initialize graphics. Callers must
/// explicitly enter the separately reviewed offscreen path.
pub fn gpu_compiled() -> bool {
    cfg!(feature = "gpu")
}

#[cfg(feature="iridia-adapter")]
pub mod iridia_pipeline;

// diablo: the hair pairs are also prepared by map_hair (map-shadow).
#[cfg(feature="map-shadow")]
#[allow(dead_code)]
pub mod actor_prepare;

#[cfg(feature="map-shadow")]
#[allow(dead_code)]
pub mod actor_program_inputs;

mod actor_input_source;

// prep P5: DXIL result cache (patched wgpu-hal), CPU test only.
#[cfg(all(test, feature = "gpu", windows))]
mod dxil_cache_tests;

