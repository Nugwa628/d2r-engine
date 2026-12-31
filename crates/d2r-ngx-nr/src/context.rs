//! 911: backend-agnostic NR owner. The wgpu side (input copies, original-encoding motion
//! vectors, depth guide) is recorded by the caller's frame thread into its own encoder; every
//! NGX call (init, create, evaluate, release, shutdown) runs on one dedicated recorder thread.
//!
//! Frame protocol (identical GPU order to the 907 path, without NGX CPU work on the frame thread):
//!   1. `encode_inputs` into the frame encoder (the segment that ends with the display output);
//!   2. `submit_frame(queue, before, after)`: `before` = command buffers up to and including that
//!      segment, `after` = the rest of the frame (readback of `output()`, ...). The NGX evaluation
//!      that the recorder thread recorded in advance runs between them on wgpu's queue:
//!      - D3D12: own command list, `ExecuteCommandLists` on wgpu's queue between two wgpu
//!        submits (D3D12 queues are free-threaded);
//!      - Vulkan: a wgpu command buffer encoded through `CommandEncoder::as_hal_mut` (raw
//!        encoding API) placed between `before` and `after` in ONE wgpu submit, so wgpu keeps
//!        exclusive ownership of the VkQueue (no external-synchronisation hazard with other
//!        submitting threads).
//!   3. right after the submit the recorder thread records the next evaluation. The recorded
//!      commands do not depend on frame data (fixed resources; per-evaluation only Reset), so
//!      recording ahead gives the same command stream as recording in place.
//!
//! wgpu-tracked states of the NR textures are constant between frames and every raw barrier
//! returns each texture to it: input COPY_DST, output COPY_SRC, depth guide STORAGE (UAV /
//! GENERAL), motion RENDER_TARGET (COLOR_ATTACHMENT_OPTIMAL).
use crate::{MotionInput, NrError, NrSettings, Recreated, Result};
use std::ffi::{c_char, c_int, CStr};
use std::io::Write;
use std::path::Path;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

/// Project identity of the retained C++ hosts (ngx_nr165.h), engine type CUSTOM.
pub(crate) const PROJECT_ID: &CStr = c"17ce63f6-dbe0-4753-845b-8165b8fa2ad3";
pub(crate) const ENGINE_VERSION: &CStr = c"D2RVS";
pub(crate) const RING: usize = 3;

static NGX_LOG: Mutex<Vec<Arc<std::fs::File>>> = Mutex::new(Vec::new());

// The SDK callback has no context ID. Keep the oldest live sink as the
// process log while the world and preview contexts coexist.
struct CallbackLog(Arc<std::fs::File>);

impl CallbackLog {
    fn open(dir: &Path) -> Option<Self> {
        let file = Arc::new(std::fs::File::create(dir.join("ngx-callback.log")).ok()?);
        NGX_LOG.lock().ok()?.push(file.clone());
        Some(Self(file))
    }
}

impl Drop for CallbackLog {
    fn drop(&mut self) {
        if let Ok(mut logs) = NGX_LOG.lock() {
            logs.retain(|file| !Arc::ptr_eq(file, &self.0));
        }
    }
}

pub(crate) unsafe extern "C" fn ngx_log(message: *const c_char, level: c_int, source: c_int) {
    if message.is_null() {
        return;
    }
    let s = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    if let Ok(logs) = NGX_LOG.lock() {
        if let Some(mut f) = logs.first().map(Arc::as_ref) {
            let _ = write!(f, "[level {level} feature {source}] {s}");
            if !s.ends_with('\n') {
                let _ = writeln!(f);
            }
        }
    }
}

pub(crate) fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// State shared between the recorder thread and the owner.
pub(crate) struct Shared {
    pub log: Mutex<std::fs::File>,
    pub report: Mutex<Vec<String>>,
    pub gpu_ms: Mutex<Vec<f64>>,
    pub record_ms: Mutex<Vec<f64>>,
}
impl Shared {
    pub fn line(&self, s: String) {
        if let Ok(mut f) = self.log.lock() {
            let _ = writeln!(f, "{s}");
        }
        if let Ok(mut r) = self.report.lock() {
            if r.len() < 64 {
                r.push(s);
            }
        }
    }
    /// Logs an NGX result code (`<call>=0x..`) and maps failures to `NrError::Ngx`.
    pub fn check(&self, call: &'static str, r: crate::ffi::NVSDK_NGX_Result) -> Result<()> {
        self.line(format!("{call}=0x{r:X}"));
        if crate::ffi::failed(r) { Err(NrError::Ngx { call, code: r }) } else { Ok(()) }
    }
}

/// The NR textures (wgpu-owned; raw handles are taken by the backend recorders).
#[derive(Clone)]
pub(crate) struct Textures {
    pub input: wgpu::Texture,
    pub output: wgpu::Texture,
    pub depth: wgpu::Texture,
    pub mvec: wgpu::Texture,
}

pub(crate) struct Job {
    pub index: u64,
    pub reset: bool,
}

/// What the recorder produced for one evaluation; run by the owner in queue order.
pub(crate) enum Recorded {
    Dx12(crate::dx12::ListToRun),
    Wgpu(wgpu::CommandBuffer),
}

pub(crate) trait Recorder {
    fn record(&mut self, job: &Job) -> Result<Recorded>;
    fn submitted(&mut self, _: u64) {}
    /// GPU work up to and including evaluation `executed - 1` was submitted; wait for it before
    /// the recorder (and NGX) is dropped.
    fn wait_executed(&mut self, executed: u64);
    /// Release the feature and create it with `settings`, NGX kept initialised;
    /// `executed` = evaluations submitted so far (the one recorded ahead for that index was dropped).
    fn recreate(&mut self, settings: NrSettings, executed: u64) -> Recreated {
        let _ = (settings, executed);
        let no = || Err(NrError::Unavailable("keep-Init re-creation is D3D12 only".into()));
        Recreated { result: no(), restore: Some(no()), wait_ms: 0.0, release_ms: 0.0, create_ms: 0.0, restore_ms: 0.0 }
    }
}

enum ToWorker {
    Record(Job),
    Submitted(u64),
    Stop { executed: u64 },
    /// Keep-Init feature re-creation (preset / style switch).
    Recreate { settings: NrSettings, executed: u64 },
}

/// Frame-thread side of a backend: runs a recorded evaluation between `before` and `after`.
pub(crate) enum Runner {
    Dx12(crate::dx12::Dx12Runner),
    Vulkan,
}

#[derive(Clone, Debug, Default)]
pub struct NrTimings {
    /// Recorder thread: NGX parameter set + EvaluateFeature recording per evaluation (off the frame thread).
    pub record_ms: Vec<f64>,
    /// Frame thread: wait for the evaluation recorded in advance (0 unless the recorder lags).
    pub wait_ms: Vec<f64>,
    /// Frame thread: submit_frame total (wgpu submit(s) + raw execute of the NGX list).
    pub submit_ms: Vec<f64>,
    /// Frame thread: encode_inputs (motion-vector pass, input copies, depth guide).
    pub encode_ms: Vec<f64>,
    /// Frame thread, per evaluation: [wgpu submit of `before`, raw NGX execute (D3D12; 0 on
    /// Vulkan), wgpu submit of `after` (D3D12) or of the whole frame (Vulkan)] in ms.
    pub submit_parts_ms: Vec<[f64; 3]>,
    /// 911b: GPU frame span per evaluation (evaluation index, ms): queue timestamp at the start
    /// of the frame's first command buffer to the timestamp after the NGX evaluation (all frame
    /// GPU work including NR; only the readback segment after NR is outside).
    pub frame_gpu_ms: Vec<(u64, f64)>,
}

/// 911b: frame GPU span measurement (wgpu pass timestamps; needs TIMESTAMP_QUERY). Opt-in with
/// D2R_DLSS_NR_FRAME_GPU=1; the stamp command buffers are recorded on the recorder thread together
/// with the evaluation, so the frame thread only submits them (and maps a 16-byte readback).
const FRAME_RING: usize = 4;
/// Slot and (start, end) stamp command buffers of one evaluation.
pub(crate) type Span = (usize, wgpu::CommandBuffer, wgpu::CommandBuffer);
struct FrameGpu {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: Vec<wgpu::Buffer>,
    /// Per slot: evaluation index whose readback is pending (None = free).
    busy: Mutex<[Option<u64>; FRAME_RING]>,
    tx: mpsc::Sender<usize>,
    rx: Mutex<mpsc::Receiver<usize>>,
    period_ns: f64,
    out: Mutex<Vec<(u64, f64)>>,
}

impl FrameGpu {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if std::env::var("D2R_DLSS_NR_FRAME_GPU").as_deref() != Ok("1") || !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let set = device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("911b NR frame GPU span"), ty: wgpu::QueryType::Timestamp, count: (2 * FRAME_RING) as u32 });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor { label: Some("911b frame span resolve"), size: 256 * FRAME_RING as u64, usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        let readback = (0..FRAME_RING).map(|_| device.create_buffer(&wgpu::BufferDescriptor { label: Some("911b frame span readback"), size: 16, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false })).collect();
        let (tx, rx) = mpsc::channel();
        Some(Self { set, resolve, readback, busy: Mutex::new([None; FRAME_RING]), tx, rx: Mutex::new(rx), period_ns: queue.get_timestamp_period() as f64, out: Mutex::new(Vec::new()) })
    }
    /// Empty compute pass whose end-of-pass timestamp writes query `index`.
    fn stamp(&self, device: &wgpu::Device, index: u32) -> wgpu::CommandEncoder {
        let mut e = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("911b frame span stamp") });
        drop(e.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("911b frame span stamp"),
            timestamp_writes: Some(wgpu::ComputePassTimestampWrites { query_set: &self.set, beginning_of_pass_write_index: None, end_of_pass_write_index: Some(index) }),
        }));
        e
    }
    /// Takes completed readbacks (results keyed by evaluation index) and frees their slots.
    fn drain(&self) {
        let mut busy = self.busy.lock().unwrap();
        let rx = self.rx.lock().unwrap();
        while let Ok(k) = rx.try_recv() {
            if let Some(eval) = busy[k].take() {
                if let Ok(v) = self.readback[k].slice(..).get_mapped_range() {
                    let t0 = u64::from_le_bytes(v[0..8].try_into().unwrap());
                    let t1 = u64::from_le_bytes(v[8..16].try_into().unwrap());
                    if t1 >= t0 && t0 != 0 {
                        self.out.lock().unwrap().push((eval, (t1 - t0) as f64 * self.period_ns / 1e6));
                    }
                }
                self.readback[k].unmap();
            }
        }
    }
    /// Recorder thread: (slot, start, end) command buffers for evaluation `eval`. The frame thread
    /// submits them only if the slot's previous readback was taken (`usable`), else drops them.
    fn record(&self, device: &wgpu::Device, eval: u64) -> Span {
        let k = (eval % FRAME_RING as u64) as usize;
        let q = 2 * k as u32;
        let start = self.stamp(device, q).finish();
        let mut end = self.stamp(device, q + 1);
        end.resolve_query_set(&self.set, q..q + 2, &self.resolve, 256 * k as u64);
        end.copy_buffer_to_buffer(&self.resolve, 256 * k as u64, &self.readback[k], 0, 16);
        (k, start, end.finish())
    }
    /// Frame thread: takes completed readbacks; true when slot `k` is free for this frame.
    fn usable(&self, k: usize) -> bool {
        self.drain();
        self.busy.lock().unwrap()[k].is_none()
    }
    /// After the submit that carried slot `k`'s end buffer.
    fn submitted(&self, k: usize, eval: u64) {
        self.busy.lock().unwrap()[k] = Some(eval);
        let tx = self.tx.clone();
        self.readback[k].slice(..).map_async(wgpu::MapMode::Read, move |r| {
            if r.is_ok() {
                let _ = tx.send(k);
            }
        });
    }
}

const MOTION_WGSL: &str = r#"
struct M { inv_vp: mat4x4<f32>, prev_vp: mat4x4<f32>, params: vec4<f32> };
@group(0) @binding(0) var<uniform> m: M;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let t = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(t * 2.0 - 1.0, 0.0, 1.0);
}
@fragment
fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(depth_tex));
    let d = textureLoad(depth_tex, vec2<i32>(p.xy), 0);
    if (d == m.params.x) { return vec4<f32>(0.0); }
    let uv = p.xy / size;
    var w = m.inv_vp * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    w = w / w.w;
    let c = m.prev_vp * w;
    let prev_uv = vec2<f32>(c.x / c.w * 0.5 + 0.5, 0.5 - c.y / c.w * 0.5);
    return vec4<f32>(uv - prev_uv, 0.0, 0.0);
}
"#;

const DEPTH_COPY_WGSL: &str = r#"
@group(0) @binding(0) var src: texture_depth_2d;
@group(0) @binding(1) var dst: texture_storage_2d<r32float, write>;
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(dst);
    if (id.x >= size.x || id.y >= size.y) { return; }
    textureStore(dst, vec2<i32>(id.xy), vec4<f32>(textureLoad(src, vec2<i32>(id.xy), 0), 0.0, 0.0, 0.0));
}
"#;

// Initial value of the depth guide (written once so its wgpu state is STORAGE from the start).
const DEPTH_CLEAR_WGSL: &str = r#"
@group(0) @binding(0) var dst: texture_storage_2d<r32float, write>;
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(dst);
    if (id.x >= size.x || id.y >= size.y) { return; }
    textureStore(dst, vec2<i32>(id.xy), vec4<f32>(0.0));
}
"#;

fn nr_texture(device: &wgpu::Device, label: &str, w: u32, h: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        texture_binding_view_dimension: None,
        view_formats: &[],
    })
}

pub struct NrContext {
    device: wgpu::Device,
    queue: wgpu::Queue,
    settings: NrSettings,
    width: u32,
    height: u32,
    tex: Textures,
    depth_view: wgpu::TextureView,
    mvec_view: wgpu::TextureView,
    depth_pipeline: wgpu::ComputePipeline,
    mv_pipeline: wgpu::RenderPipeline,
    mv_uniform: wgpu::Buffer,
    runner: Runner,
    tx: Option<mpsc::Sender<ToWorker>>,
    rx: mpsc::Receiver<(Result<Recorded>, Option<Span>)>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// A job for evaluation `evaluations` was sent to the recorder and its reply not yet taken.
    pending: bool,
    /// `encode_inputs` ran since the last `submit_frame`.
    encoded: bool,
    evaluations: u64,
    shared: Arc<Shared>,
    callback_log: Option<CallbackLog>,
    backend: &'static str,
    timings: NrTimings,
    frame_gpu: Option<Arc<FrameGpu>>,
    /// Settings of a re-creation in progress and the recorder's answer channel;
    /// the first evaluation after a re-creation resets.
    recreating: Option<NrSettings>,
    recreate_rx: mpsc::Receiver<Recreated>,
    reset_next: bool,
}

impl NrContext {
    /// Creates the NR feature for `width`x`height` frames on the wgpu device (DX12 or Vulkan).
    /// `runtime_dir` holds the signed official `nvngx_dlssnr.dll`; NGX logs go to `log_dir`.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32, settings: NrSettings, runtime_dir: &Path, log_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(log_dir).map_err(|e| NrError::Backend(e.to_string()))?;
        let log_dir = std::path::absolute(log_dir).map_err(|e| NrError::Backend(e.to_string()))?;
        let runtime_dir = std::path::absolute(runtime_dir).map_err(|e| NrError::Backend(e.to_string()))?;
        if !runtime_dir.join("nvngx_dlssnr.dll").is_file() {
            return Err(NrError::Unavailable(format!("{} has no nvngx_dlssnr.dll", runtime_dir.display())));
        }
        let backend = if unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }.is_some() {
            "dx12"
        } else if unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }.is_some() {
            "vulkan"
        } else {
            return Err(NrError::Unavailable("wgpu device is neither DX12 nor Vulkan".into()));
        };
        let log = std::fs::File::create(log_dir.join("nr.log")).map_err(|e| NrError::Backend(e.to_string()))?;
        let callback_log = CallbackLog::open(&log_dir);
        let shared = Arc::new(Shared { log: Mutex::new(log), report: Mutex::new(Vec::new()), gpu_ms: Mutex::new(Vec::new()), record_ms: Mutex::new(Vec::new()) });
        shared.line(settings.describe());
        shared.line(format!("size={width}x{height} RGBA8_UNORM color/output (165 format path); backend={backend}; runtime_dir={}", runtime_dir.display()));
        shared.line("911: NGX on a dedicated recorder thread; evaluation recorded ahead, run in queue order between the input and readback segments".into());

        use wgpu::TextureUsages as U;
        let tex = Textures {
            input: nr_texture(device, "907 NR color input", width, height, wgpu::TextureFormat::Rgba8Unorm, U::COPY_DST | U::COPY_SRC | U::TEXTURE_BINDING),
            output: nr_texture(device, "907 NR output", width, height, wgpu::TextureFormat::Rgba8Unorm, U::STORAGE_BINDING | U::COPY_SRC | U::COPY_DST | U::TEXTURE_BINDING),
            depth: nr_texture(device, "907 NR depth R32F", width, height, wgpu::TextureFormat::R32Float, U::STORAGE_BINDING | U::TEXTURE_BINDING),
            mvec: nr_texture(device, "907 NR motion RG16F", width, height, wgpu::TextureFormat::Rg16Float, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING),
        };
        let depth_view = tex.depth.create_view(&Default::default());
        let mvec_view = tex.mvec.create_view(&Default::default());

        // Establish the constant wgpu-tracked states the raw barriers return to:
        // input COPY_DST, output COPY_SRC, depth STORAGE, mvec RENDER_TARGET (zero).
        let zeros = vec![0u8; (width * height * 4) as usize];
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) };
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        queue.write_texture(tex.output.as_image_copy(), &zeros, layout, size);
        let clear_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("911 depth guide clear"), source: wgpu::ShaderSource::Wgsl(DEPTH_CLEAR_WGSL.into()) });
        let clear_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("911 depth guide clear"), layout: None, module: &clear_module, entry_point: Some("main"), compilation_options: Default::default(), cache: None });
        let clear_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("911 depth guide clear"),
            layout: &clear_pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&depth_view) }],
        });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("907 NR init") });
        {
            let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("907 zero motion"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &mvec_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } })],
                ..Default::default()
            });
        }
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("911 depth guide clear"), timestamp_writes: None });
            pass.set_pipeline(&clear_pipeline);
            pass.set_bind_group(0, &clear_bg, &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
        enc.copy_texture_to_texture(tex.output.as_image_copy(), tex.input.as_image_copy(), size);
        queue.submit([enc.finish()]);

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("907 depth copy"), source: wgpu::ShaderSource::Wgsl(DEPTH_COPY_WGSL.into()) });
        let depth_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("907 depth copy"), layout: None, module: &module, entry_point: Some("main"), compilation_options: Default::default(), cache: None });
        let mv_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("907 motion vectors"), source: wgpu::ShaderSource::Wgsl(MOTION_WGSL.into()) });
        let mv_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("907 motion vectors"),
            layout: None,
            vertex: wgpu::VertexState { module: &mv_module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &mv_module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::Rg16Float, blend: None, write_mask: wgpu::ColorWrites::ALL })] }),
            multiview_mask: None,
            cache: None,
        });
        let mv_uniform = device.create_buffer(&wgpu::BufferDescriptor { label: Some("907 motion matrices"), size: 144, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        // The init commands must be complete before NGX creates the feature on the same resources.
        device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| NrError::Backend(format!("poll: {e:?}")))?;

        let runner = match backend {
            "dx12" => Runner::Dx12(crate::dx12::Dx12Runner::new(device, queue)?),
            _ => Runner::Vulkan,
        };
        // Recorder thread: owns every NGX call from Init to Shutdown.
        let (tx, wrx) = mpsc::channel::<ToWorker>();
        let (wtx, rx) = mpsc::channel::<(Result<Recorded>, Option<Span>)>();
        let frame_gpu = FrameGpu::new(device, queue).map(Arc::new);
        let wspan = frame_gpu.clone();
        let (itx, irx) = mpsc::channel::<Result<()>>();
        let (rtx, recreate_rx) = mpsc::channel::<Recreated>();
        let make_shared = shared.clone();
        let (wdev, wq, wtex, wset) = (device.clone(), queue.clone(), tex.clone(), settings.clone());
        let fence = match &runner {
            Runner::Dx12(r) => Some(crate::dx12::SendCom(r.fence.clone())),
            Runner::Vulkan => None,
        };
        let worker = std::thread::Builder::new()
            .name("d2r-ngx-nr".into())
            .spawn(move || {
                let made: Result<Box<dyn Recorder>> = match fence {
                    Some(f) => crate::dx12::Dx12Recorder::new(&wdev, &wq, &wtex, width, height, wset, &runtime_dir, &log_dir, f.0, make_shared.clone()).map(|r| Box::new(r) as Box<dyn Recorder>),
                    None => crate::vk::VkRecorder::new(&wdev, &wq, &wtex, width, height, wset, &runtime_dir, &log_dir, make_shared.clone()).map(|r| Box::new(r) as Box<dyn Recorder>),
                };
                let mut rec = match made {
                    Ok(r) => {
                        let _ = itx.send(Ok(()));
                        r
                    }
                    Err(e) => {
                        let _ = itx.send(Err(e));
                        return;
                    }
                };
                while let Ok(msg) = wrx.recv() {
                    match msg {
                        ToWorker::Record(job) => {
                            let t0 = Instant::now();
                            let r = rec.record(&job);
                            if let Ok(mut v) = make_shared.record_ms.lock() {
                                v.push(t0.elapsed().as_secs_f64() * 1e3);
                            }
                            let span = wspan.as_ref().map(|g| g.record(&wdev, job.index));
                            if wtx.send((r, span)).is_err() {
                                break;
                            }
                        }
                        ToWorker::Submitted(index) => rec.submitted(index),
                        ToWorker::Stop { executed } => {
                            rec.wait_executed(executed);
                            break;
                        }
                        ToWorker::Recreate { settings, executed } => {
                            if rtx.send(rec.recreate(settings, executed)).is_err() {
                                break;
                            }
                        }
                    }
                }
                drop(rec); // NGX release / destroy / shutdown on this thread
            })
            .map_err(|e| NrError::Backend(format!("recorder thread: {e}")))?;
        irx.recv().map_err(|_| NrError::Backend("recorder thread ended during init".into()))??;
        let mut ctx = NrContext {
            device: device.clone(),
            queue: queue.clone(),
            settings,
            width,
            height,
            tex,
            depth_view,
            mvec_view,
            depth_pipeline,
            mv_pipeline,
            mv_uniform,
            runner,
            tx: Some(tx),
            rx,
            worker: Some(worker),
            pending: false,
            encoded: false,
            evaluations: 0,
            shared,
            callback_log,
            backend,
            timings: NrTimings::default(),
            frame_gpu,
            recreating: None,
            recreate_rx,
            reset_next: false,
        };
        ctx.kick();
        Ok(ctx)
    }

    fn kick(&mut self) {
        let index = self.evaluations;
        let reset = self.settings.reset_every_frame || index == 0 || std::mem::take(&mut self.reset_next);
        if let Some(tx) = &self.tx {
            self.pending = tx.send(ToWorker::Record(Job { index, reset })).is_ok();
        }
    }

    /// Records the NR inputs into `encoder` (the frame segment that ends with `color`): the
    /// original-encoding motion vectors (guides + motion), the color copy and the depth guide.
    pub fn encode_inputs(&mut self, encoder: &mut wgpu::CommandEncoder, color: &wgpu::Texture, depth: Option<&wgpu::TextureView>, motion: Option<MotionInput>) {
        let t0 = Instant::now();
        if let (true, true, Some(depth)) = (self.settings.guides, self.settings.motion, depth) {
            // Without a usable camera (singular view-projection) the vectors are zero; the
            // MVecScale of the recorded evaluation then multiplies zero, as in the 165 path.
            if let Some(mi) = motion {
                let mut bytes = [0u8; 144];
                let far = if self.settings.depth_inverted { 0f32 } else { 1f32 };
                for (k, v) in mi.inv_view_proj.iter().chain(&mi.prev_view_proj).chain(&[far, 0., 0., 0.]).enumerate() {
                    bytes[4 * k..4 * k + 4].copy_from_slice(&v.to_le_bytes());
                }
                self.queue.write_buffer(&self.mv_uniform, 0, &bytes);
            }
            let bg = motion.map(|_| {
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("907 motion vectors"),
                    layout: &self.mv_pipeline.get_bind_group_layout(0),
                    entries: &[wgpu::BindGroupEntry { binding: 0, resource: self.mv_uniform.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(depth) }],
                })
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("907 original-encoding motion vectors"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &self.mvec_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } })],
                ..Default::default()
            });
            if let Some(bg) = &bg {
                pass.set_pipeline(&self.mv_pipeline);
                pass.set_bind_group(0, bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        let size = wgpu::Extent3d { width: self.width, height: self.height, depth_or_array_layers: 1 };
        encoder.copy_texture_to_texture(color.as_image_copy(), self.tex.input.as_image_copy(), size);
        if let (true, Some(depth)) = (self.settings.guides, depth) {
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("907 depth guide copy"),
                layout: &self.depth_pipeline.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(depth) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.depth_view) }],
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("907 depth guide copy"), timestamp_writes: None });
            pass.set_pipeline(&self.depth_pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(self.width.div_ceil(8), self.height.div_ceil(8), 1);
        }
        self.encoded = true;
        self.timings.encode_ms.push(t0.elapsed().as_secs_f64() * 1e3);
    }

    /// Submits one frame with the NR evaluation in queue order between `before` (ends with the
    /// segment carrying `encode_inputs`) and `after` (readers of `output()`). Without a preceding
    /// `encode_inputs` this is a plain submit of both.
    pub fn submit_frame<I: IntoIterator<Item = wgpu::CommandBuffer>>(&mut self, queue: &wgpu::Queue, before: I, after: Option<wgpu::CommandBuffer>) -> Result<()> {
        let t0 = Instant::now();
        if !self.encoded || self.recreating.is_some() {
            self.encoded = false;
            queue.submit(before.into_iter().chain(after));
            return Ok(());
        }
        self.encoded = false;
        if !self.pending {
            return Err(NrError::Backend("NR recorder thread is not running".into()));
        }
        let recorded = self.rx.recv().map_err(|_| NrError::Backend("NR recorder thread ended".into()));
        self.pending = false;
        self.timings.wait_ms.push(t0.elapsed().as_secs_f64() * 1e3);
        let (recorded, span) = match recorded {
            Ok((r, span)) => (Ok(r), span),
            Err(e) => (Err(e), None),
        };
        let recorded = match recorded.and_then(|r| r) {
            Ok(r) => r,
            Err(e) => {
                // Keep the frame's own work flowing; NR output is stale for this frame.
                queue.submit(before.into_iter().chain(after));
                return Err(e);
            }
        };
        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
        // 911b: frame GPU span stamps (first command buffer of the frame, right after NGX).
        let (span_k, span_start, span_end) = match (span, self.frame_gpu.as_ref()) {
            (Some((k, s, e)), Some(g)) if g.usable(k) => (Some(k), Some(s), Some(e)),
            _ => (None, None, None),
        };
        let parts = match (recorded, &self.runner) {
            (Recorded::Dx12(list), Runner::Dx12(run)) => {
                let t = Instant::now();
                queue.submit(span_start.into_iter().chain(before));
                let a = ms(t);
                let t = Instant::now();
                run.execute(list)?;
                let b = ms(t);
                let t = Instant::now();
                queue.submit(span_end.into_iter().chain(after));
                [a, b, ms(t)]
            }
            (Recorded::Wgpu(cb), _) => {
                let t = Instant::now();
                queue.submit(span_start.into_iter().chain(before).chain(std::iter::once(cb)).chain(span_end).chain(after));
                [0.0, 0.0, ms(t)]
            }
            _ => return Err(NrError::Backend("recorded evaluation does not match the backend".into())),
        };
        if let (Some(g), Some(k)) = (self.frame_gpu.as_ref(), span_k) {
            g.submitted(k, self.evaluations);
        }
        self.timings.submit_parts_ms.push(parts);
        let index = self.evaluations;
        self.evaluations += 1;
        if matches!(&self.runner, Runner::Dx12(_)) {
            // FIFO with the next Record. The allocator and its timer now
            // have a real queue signal to wait for, even if Record is canceled.
            self.tx.as_ref().ok_or_else(|| NrError::Backend("NR recorder has stopped".into()))?
                .send(ToWorker::Submitted(index))
                .map_err(|_| NrError::Backend("NR recorder has stopped".into()))?;
        }
        self.timings.submit_ms.push(t0.elapsed().as_secs_f64() * 1e3);
        self.kick();
        Ok(())
    }

    /// 907 compatibility: evaluate after the caller already submitted the `encode_inputs` encoder.
    pub fn evaluate(&mut self, queue: &wgpu::Queue) -> Result<()> {
        self.submit_frame(queue, std::iter::empty(), None)
    }

    /// The exact NR input of the last evaluation (the NR-off reference of the same frame).
    pub fn input(&self) -> &wgpu::Texture {
        &self.tex.input
    }

    /// Camera reprojection writes this attachment before the host's actor overlay.
    pub fn motion_attachment(&self) -> Option<&wgpu::TextureView> {
        (self.settings.guides && self.settings.motion).then_some(&self.mvec_view)
    }
    /// NR output (RGBA8, COPY_SRC between evaluations).
    pub fn output(&self) -> &wgpu::Texture {
        &self.tex.output
    }
    pub fn evaluations(&self) -> u64 {
        self.evaluations
    }
    pub fn backend(&self) -> &'static str {
        self.backend
    }
    pub fn report(&self) -> String {
        self.shared.report.lock().map(|r| r.join("\n")).unwrap_or_default()
    }
    /// GPU time of each completed NGX evaluation (queue timestamps around EvaluateFeature).
    pub fn gpu_ms(&self) -> Vec<f64> {
        self.shared.gpu_ms.lock().map(|v| v.clone()).unwrap_or_default()
    }
    /// The settings the feature was created with (last accepted switch).
    pub fn settings(&self) -> &NrSettings {
        &self.settings
    }

    /// Starts a feature re-creation with `settings` on the recorder thread and
    /// returns at once; NGX stays initialised (Remix `initialize`: wait for idle, release, create).
    /// Until `poll_recreate` returns the answer, no evaluation runs: `submit_frame` submits
    /// the frame alone and `output()` keeps the last NR frame. D3D12 only.
    pub fn begin_recreate(&mut self, settings: NrSettings) -> Result<()> {
        if self.recreating.is_some() {
            return Err(NrError::Backend("a re-creation is already running".into()));
        }
        if self.backend != "dx12" {
            return Err(NrError::Unavailable(format!("keep-Init re-creation is D3D12 only (backend {})", self.backend)));
        }
        let Some(tx) = &self.tx else { return Err(NrError::Backend("NR recorder thread is not running".into())) };
        if self.pending {
            // The evaluation recorded ahead for index `evaluations` is dropped unexecuted.
            let _ = self.rx.recv();
            self.pending = false;
        }
        self.encoded = false;
        tx.send(ToWorker::Recreate { settings: settings.clone(), executed: self.evaluations }).map_err(|_| NrError::Backend("NR recorder thread ended".into()))?;
        self.shared.line(format!("1245 re-creation requested after {} evaluations: {}", self.evaluations, settings.describe()));
        self.recreating = Some(settings);
        Ok(())
    }

    /// The recorder's answer once the re-creation finished (non-blocking). On
    /// acceptance the new settings apply; after a refusal the restored previous ones stay. When
    /// neither feature exists the recorder records nothing more and `submit_frame` reports it.
    pub fn poll_recreate(&mut self) -> Option<Recreated> {
        self.recreating.as_ref()?;
        let r = match self.recreate_rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Recreated { result: Err(NrError::Backend("NR recorder thread ended".into())), restore: Some(Err(NrError::Backend("NR recorder thread ended".into()))), wait_ms: 0.0, release_ms: 0.0, create_ms: 0.0, restore_ms: 0.0 },
        };
        let settings = self.recreating.take().unwrap();
        if r.result.is_ok() {
            self.settings = settings;
        }
        if r.result.is_ok() || matches!(r.restore, Some(Ok(()))) {
            self.reset_next = true;
            self.kick();
        }
        Some(r)
    }

    /// A re-creation is in progress.
    pub fn recreating(&self) -> bool {
        self.recreating.is_some()
    }

    /// Reset the next submitted evaluation after a preview source discontinuity.
    pub fn reset_history(&mut self) {
        if self.settings.reset_every_frame || self.recreating.is_some() {
            return;
        }
        if self.pending {
            // The queued recording still carries the previous frame's reset parameter.
            let _ = self.rx.recv();
            self.pending = false;
        }
        self.reset_next = true;
        self.kick();
    }

    pub fn timings(&self) -> NrTimings {
        let mut t = self.timings.clone();
        t.record_ms = self.shared.record_ms.lock().map(|v| v.clone()).unwrap_or_default();
        if let Some(g) = &self.frame_gpu {
            g.drain();
            t.frame_gpu_ms = g.out.lock().map(|v| v.clone()).unwrap_or_default();
        }
        t
    }
}

impl Drop for NrContext {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(ToWorker::Stop { executed: self.evaluations });
        }
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        drop(self.callback_log.take());
    }
}
