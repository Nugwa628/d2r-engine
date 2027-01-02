//! grass B1: the game's t41 height pass for the original grass placement CS.
//!
//! STATIC. Every frame, right before the grass dispatch, the game renders
//! one resident 2048 x 2048 D16 depth target with the terrain material's key-0x800 technique:
//! - programs: the original terrain VS/HS/DS, and PS `models_shadows_p` variant 0, which is empty,
//!   so the pass is depth only;
//! - depth state: LESS, write, clear 1.0;
//! - camera: orthographic, looking down -Y. Eye (cx, 512, cz), up (0, 0, -1),
//!   OrthoOffCenterRH(-90, 90, -90, 90, 0, 4096), centred on the 180-unit square;
//! - encoding: depth = (512 - Y) / 4096, which the CS decodes as Y = 512 - 4096 * t41.r, sampled
//!   with s3 (point, clamp).
//!
//! Here: one resident D16 texture per grass domain. Before each window's placement dispatch we run
//! a depth-only pass over the terrain of the bound grass windows whose terrain overlaps that
//! window's square (CB10[47].zw .. + 180), with the 878 composed terrain VS prefix (VS+HS+DS at
//! factor 1) and no fragment stage. Position needs only root 0 rows 0..3 (world) and root 3
//! rows 21..24 (view-projection); root 3 rows 21..24 carry the height camera here.
//!
//! Not modelled / UNRESOLVED:
//! - The game draws every terrain entity (no frustum test). We draw the bound grass windows'
//!   terrain, and with `D2R_GRASS_HEIGHT_TERRAIN=all` every bound terrain window
//!   ([`HeightPass::add_terrain`]). Texels with no bound terrain keep the clear 1.0
//!   (Y = -3584): records placed there are underground. [`StripProbe`] counts them per window
//!   for the status line ([`HeightPass::strip_status`]).
//! - Per window, CB10[47].zw is the window origin (row-47 term 0); the B2 frame mode
//!   ([`super::frame_grass`]) adds the game's row-47 term.
//! - The key-0x800 rasterizer state (cull mode) is not decoded; the 878 terrain state (no culling,
//!   front face CW) is used.
//! - The look-at handedness is INFERRED from the RH ortho builder (m22 = 1/(zn - zf)). The WARP
//!   A/B checks it against a CPU raster on a window with relief.
use crate::{Error, Result};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, Weak};

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("grass height: {}", s.to_string()))
}

/// Height target extent.
pub const EXTENT: u32 = 2048;
/// Height target format (game: D16).
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth16Unorm;
/// Side of the grass square in world units (0x90 x 8 threads x 0.15625).
pub const SQUARE: f32 = 180.0;
/// Camera height (game constant 512).
pub const EYE_Y: f32 = 512.0;
/// Ortho far plane (game constant 4096); near is 0.
pub const FAR: f32 = 4096.0;
/// Bytes of one bank root.
const ROOT: usize = 1536;
/// Root 3 row of the view-projection the terrain VS reads (cb3[21..24]).
const VP_ROW: usize = 21;

/// `D2R_GRASS_HEIGHT_PASS=1` places grass with the GPU height pass (t41 = the resident D16 target);
/// anything else keeps the uploaded t41 from the window packet. Default off until the GPU A/B.
/// The B2 frame mode (default ON; `D2R_GRASS_FRAME=0` off) implies it.
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_GRASS_HEIGHT_PASS").is_ok_and(|v| v.trim() == "1") || super::frame_grass::enabled())
}

/// `D2R_GRASS_HEIGHT_TERRAIN=all`: the height pass also draws every bound terrain window, not only
/// the bound grass windows (the game draws all terrain entities). Default: bound grass windows.
pub fn all_terrain() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_GRASS_HEIGHT_TERRAIN").is_ok_and(|v| v.trim() == "all"))
}

/// Pure switch rule for `D2R_GRASS_HEIGHT_CACHE`: unset or anything other than `"0"` skips the
/// height render pass when the resident D16 target already holds the exact same square and draws.
pub fn parse_height_cache_switch(v: Option<&str>) -> bool {
    v.is_none_or(|v| v.trim() != "0")
}

/// Skip the 2048^2 D16 height render pass when the resident target already contains the exact
/// result for the same immutable [`HeightSquare`] and ordered [`HeightDraw`] set. Default ON;
/// `D2R_GRASS_HEIGHT_CACHE=0` redraws the height target every frame.
pub fn height_cache_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| parse_height_cache_switch(std::env::var("D2R_GRASS_HEIGHT_CACHE").ok().as_deref()))
}

static NEXT_HEIGHT_ID: AtomicU64 = AtomicU64::new(1);

fn next_height_id() -> u64 {
    NEXT_HEIGHT_ID.fetch_add(1, Ordering::Relaxed)
}

/// A successful height recording can still be lost when a later scene pass
/// fails before submission. Only look up the domain on the error path.
#[inline]
pub(crate) fn invalidate_on_frame_error<T, E>(result: &std::result::Result<T, E>, invalidate: impl FnOnce()) {
    if result.is_err() {
        invalidate();
    }
}

#[derive(Default)]
struct HeightCacheState {
    last: Option<(u64, Vec<u64>)>,
}

impl HeightCacheState {
    fn needs_record(&mut self, square_id: u64, draw_ids: impl Iterator<Item = u64> + Clone, enabled: bool) -> bool {
        if !enabled {
            self.last = None;
            return true;
        }
        if self.last.as_ref().is_some_and(|(sq, ids)| *sq == square_id && ids.iter().copied().eq(draw_ids.clone())) {
            return false;
        }
        let (sq, ids) = self.last.get_or_insert_with(|| (square_id, Vec::new()));
        *sq = square_id;
        ids.clear();
        ids.extend(draw_ids);
        true
    }

    fn invalidate(&mut self) {
        self.last = None;
    }
}

/// Strip probe (diagnostic, not a game shader): counts the placed records whose first float3 y is
/// below -100 (HYPOTHESIS: curve point 0; uncovered t41 texels decode to 512 - 4096 = -3584) and
/// the record total. counter[1] is the append count the placement CS writes.
const PROBE_WGSL: &str = "
@group(0) @binding(0) var<storage, read> records: array<u32>;
@group(0) @binding(1) var<storage, read> counter: array<u32>;
@group(0) @binding(2) var<storage, read_write> outs: array<atomic<u32>, 2>;
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) g: vec3<u32>) {
    let n = min(counter[1], arrayLength(&records) / 40u);
    if (g.x == 0u) { atomicStore(&outs[1], n); }
    if (g.x >= n) { return; }
    if (bitcast<f32>(records[g.x * 40u + 1u]) < -100.0) { atomicAdd(&outs[0], 1u); }
}
";

/// Row-vector RH look-at (D3DX `LookAtRH` convention).
fn look_at_rh(eye: [f32; 3], at: [f32; 3], up: [f32; 3]) -> [f32; 16] {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let norm = |a: [f32; 3]| {
        let l = dot(a, a).sqrt();
        [a[0] / l, a[1] / l, a[2] / l]
    };
    let z = norm(sub(eye, at));
    let x = norm(cross(up, z));
    let y = cross(z, x);
    [x[0], y[0], z[0], 0., x[1], y[1], z[1], 0., x[2], y[2], z[2], 0., -dot(x, eye), -dot(y, eye), -dot(z, eye), 1.]
}

/// Row-vector OrthoOffCenterRH, as the game's builder (m22 = 1/(zn - zf), m32 = zn/(zn - zf)).
fn ortho_off_center_rh(l: f32, r: f32, b: f32, t: f32, zn: f32, zf: f32) -> [f32; 16] {
    [2. / (r - l), 0., 0., 0., 0., 2. / (t - b), 0., 0., 0., 0., 1. / (zn - zf), 0., (l + r) / (l - r), (t + b) / (b - t), zn / (zn - zf), 1.]
}

fn mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    std::array::from_fn(|i| (0..4).map(|k| a[(i / 4) * 4 + k] * b[k * 4 + i % 4]).sum())
}

/// Row-vector view-projection of the height camera for the square starting at `origin`
/// (CB10[47].zw): eye at the square's centre, Y = 512, looking down -Y, up (0, 0, -1).
pub fn view_projection(origin: [f32; 2]) -> [f32; 16] {
    let (cx, cz) = (origin[0] + SQUARE / 2., origin[1] + SQUARE / 2.);
    let view = look_at_rh([cx, EYE_Y, cz], [cx, EYE_Y - 1., cz], [0., 0., -1.]);
    let h = SQUARE / 2.;
    mul(&view, &ortho_off_center_rh(-h, h, -h, h, 0., FAR))
}

/// The domain-wide height pass: resident D16 target and the depth-only terrain pipeline.
pub struct HeightPass {
    pipeline: wgpu::RenderPipeline,
    layouts: [wgpu::BindGroupLayout; 2],
    _texture: wgpu::Texture,
    target: wgpu::TextureView,
    sampled: wgpu::TextureView,
    /// Factor-1 domain corners, shared by every draw (grown to the largest generated count).
    domain: Mutex<Option<(u32, wgpu::Buffer)>>,
    /// Bound windows' terrain draws (registered at bind, dropped with the grass window).
    draws: Mutex<Vec<Weak<HeightDraw>>>,
    /// `D2R_GRASS_HEIGHT_TERRAIN=all`: draws held for bound terrain windows, by window key.
    terrain: Mutex<HashMap<String, Arc<HeightDraw>>>,
    probe: (wgpu::ComputePipeline, wgpu::BindGroupLayout),
    probes: Mutex<Vec<Weak<StripProbe>>>,
    /// Last `(square_id, draw_ids)` rasterized into `_texture` so unchanged frames skip redrawing t41.
    cache: Mutex<HeightCacheState>,
}

fn uniform(binding: u32, size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::VERTEX, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(size) }, count: None }
}
fn storage(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::VERTEX, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(4) }, count: None }
}

impl HeightPass {
    /// `vertex_wgsl`: the 878 composed terrain VS prefix ([`crate::map_terrain::TerrainPrograms`]).
    pub fn new(device: &wgpu::Device, vertex_wgsl: &str) -> Result<Self> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = crate::shader_checks::game_module(&device, wgpu::ShaderModuleDescriptor { label: Some("grass height terrain VS+HS+DS prefix"), source: wgpu::ShaderSource::Wgsl(vertex_wgsl.into()) });
        // Groups as the 878 terrain pipeline: 0 = bank roots 0 and 3, 2 = vb, ib, domain, draw words.
        let layouts = [
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("grass height roots"), entries: &[uniform(0, ROOT as u64), uniform(3, ROOT as u64)] }),
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("grass height terrain"), entries: &[storage(0), storage(1), storage(2), uniform(3, 32)] }),
        ];
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("grass height"), bind_group_layouts: &[Some(&layouts[0]), None, Some(&layouts[1])], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("grass height key-0x800 depth only"),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("main"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Cw, cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState { format: FORMAT, depth_write_enabled: Some(true), depth_compare: Some(wgpu::CompareFunction::Less), stencil: Default::default(), bias: Default::default() }),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("grass height t41 D16 2048^2"),
            size: wgpu::Extent3d { width: EXTENT, height: EXTENT, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let target = texture.create_view(&wgpu::TextureViewDescriptor { label: Some("grass height depth target"), ..Default::default() });
        let sampled = texture.create_view(&wgpu::TextureViewDescriptor { label: Some("grass height t41"), dimension: Some(wgpu::TextureViewDimension::D2), aspect: wgpu::TextureAspect::DepthOnly, ..Default::default() });
        let probe_module = crate::shader_checks::module(&device, wgpu::ShaderModuleDescriptor { label: Some("grass height strip probe"), source: wgpu::ShaderSource::Wgsl(PROBE_WGSL.into()) });
        let pe = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(if binding == 2 { 8 } else { 4 }) }, count: None };
        let probe_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("grass height strip probe"), entries: &[pe(0, true), pe(1, true), pe(2, false)] });
        let probe_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("grass height strip probe"), bind_group_layouts: &[Some(&probe_layout)], immediate_size: 0 });
        let probe_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("grass height strip probe"), layout: Some(&probe_pl), module: &probe_module, entry_point: Some("main"), compilation_options: Default::default(), cache: None });
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("height pass pipeline validation: {e}")));
        }
        Ok(Self { pipeline, layouts, _texture: texture, target, sampled, domain: Mutex::new(None), draws: Mutex::new(vec![]), terrain: Mutex::new(HashMap::new()), probe: (probe_pipeline, probe_layout), probes: Mutex::new(vec![]), cache: Mutex::default() })
    }
    /// The t41 view for the placement CS (bound as unfilterable float with the point s3).
    pub fn t41_view(&self) -> &wgpu::TextureView {
        &self.sampled
    }
    /// The resident target (A/B readback).
    pub fn texture(&self) -> &wgpu::Texture {
        &self._texture
    }
    /// Device bytes of the resident target.
    pub fn resident_bytes(&self) -> u64 {
        u64::from(EXTENT) * u64::from(EXTENT) * 2
    }
    fn domain(&self, device: &wgpu::Device, generated: u32) -> Result<wgpu::Buffer> {
        let mut d = self.domain.lock().map_err(|_| bad("domain poisoned"))?;
        if let Some((n, b)) = d.as_ref() {
            if *n >= generated {
                return Ok(b.clone());
            }
        }
        use wgpu::util::DeviceExt;
        let bytes = crate::map_terrain::domain_basis(generated)?;
        let b = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("grass height factor1 domain basis"), contents: &bytes, usage: wgpu::BufferUsages::STORAGE });
        *d = Some((generated, b.clone()));
        Ok(b)
    }
    /// Registers a bound window's terrain draw (kept while the caller holds the Arc).
    pub fn register(&self, draw: &Arc<HeightDraw>) {
        if let Ok(mut v) = self.draws.lock() {
            v.retain(|w| w.strong_count() > 0);
            v.push(Arc::downgrade(draw));
        }
    }
    /// Live registered draws whose terrain bounds overlap the square at `origin` (one per window
    /// key: a window registered by its grass and by its terrain is drawn once).
    pub fn overlapping(&self, origin: [f32; 2]) -> Vec<Arc<HeightDraw>> {
        let Ok(v) = self.draws.lock() else { return vec![] };
        let mut seen = std::collections::HashSet::new();
        v.iter().filter_map(Weak::upgrade).filter(|d| d.overlaps(origin) && (d.key.is_empty() || seen.insert(d.key.clone()))).collect()
    }
    /// `D2R_GRASS_HEIGHT_TERRAIN=all`: draws a bound terrain window's terrain in every overlapping
    /// square until [`Self::remove_terrain`]. No-op without the switch or when already held.
    pub fn add_terrain(&self, device: &wgpu::Device, key: &str, uploaded: &crate::map_streaming_gpu::UploadedWindow, source: &d2r_map::renderer_prep::RendererPrepared) -> Result<()> {
        if !all_terrain() || self.terrain.lock().map_err(|_| bad("terrain poisoned"))?.contains_key(key) {
            return Ok(());
        }
        let (d, _) = HeightDraw::bind(device, self, uploaded, source)?;
        let d = Arc::new(d);
        self.register(&d);
        self.terrain.lock().map_err(|_| bad("terrain poisoned"))?.insert(key.to_string(), d);
        Ok(())
    }
    /// Stops drawing the terrain window `key`; the caller drops the returned draw after the frames
    /// that used it (its upload lease).
    pub fn remove_terrain(&self, key: &str) -> Option<Arc<HeightDraw>> {
        self.terrain.lock().ok()?.remove(key)
    }
    /// Status text: records below -100 (underground, t41 texels with no bound terrain) of all
    /// records, summed over the live windows' latest probe readbacks, then the `top` windows by
    /// count as `key below/total`.
    pub fn strip_status(&self, top: usize) -> String {
        let mut rows: Vec<(String, [u32; 2])> = match self.probes.lock() {
            Ok(mut v) => {
                v.retain(|w| w.strong_count() > 0);
                v.iter().filter_map(Weak::upgrade).filter_map(|p| p.last().map(|l| (p.key.clone(), l))).collect()
            }
            Err(_) => vec![],
        };
        let (below, total) = rows.iter().fold((0u64, 0u64), |a, (_, l)| (a.0 + u64::from(l[0]), a.1 + u64::from(l[1])));
        let with = rows.iter().filter(|(_, l)| l[0] > 0).count();
        rows.sort_by(|a, b| b.1[0].cmp(&a.1[0]));
        let held = self.terrain.lock().map(|t| t.len()).unwrap_or(0);
        let tops: Vec<String> = rows.iter().filter(|(_, l)| l[0] > 0).take(top).map(|(k, l)| format!("{k} {}/{}", l[0], l[1])).collect();
        format!("strip records below -100 {below} of {total} in {} windows ({with} with any; terrain {}{held}) {}", rows.len(), if all_terrain() { "all +" } else { "grass-only " }, tops.join(" "))
    }
    /// Clears the cached `(square, draws)` state so the next [`Self::record`] always rasterizes t41.
    pub fn invalidate(&self) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.invalidate();
        }
    }
    /// The height pass for `square`: clear 1.0, then every draw with that square's camera.
    /// Skipped when the resident target already holds the exact output of the same immutable
    /// `square` and ordered `draws` (controlled by `D2R_GRASS_HEIGHT_CACHE`, default ON).
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder, square: &HeightSquare, draws: &[Arc<HeightDraw>]) {
        let draw_ids = draws.iter().map(|d| d.id);
        let should_record = self.cache.lock().map(|mut c| c.needs_record(square.id, draw_ids, height_cache_enabled())).unwrap_or(true);
        if !should_record {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("grass height t41 pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &self.target, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &square.roots_group, &[]);
        for d in draws {
            pass.set_bind_group(2, &d.terrain_group, &[]);
            pass.draw(0..d.generated, 0..1);
        }
    }
}

fn check_bank(bank: &[u8]) -> Result<()> {
    if bank.len() != 28 * ROOT {
        return Err(bad("whole28 terrain bank"));
    }
    // World = identity: the terrain vertices are world positions (the CPU raster and the square
    // selection by vertex bounds assume it; the window packet writes identity rows).
    let identity: [f32; 16] = std::array::from_fn(|i| if i % 5 == 0 { 1. } else { 0. });
    let world: [f32; 16] = std::array::from_fn(|i| f32::from_le_bytes(bank[i * 4..i * 4 + 4].try_into().unwrap()));
    if world != identity {
        return Err(bad("terrain root 0 world is not identity"));
    }
    Ok(())
}

/// One grass window's square: the roots the height VS reads. Root 0 is the window bank's root 0
/// (identity world). Root 3 is its root 3 with rows 21..24 = the height camera for the square.
/// Static per window (the square does not move): written once at creation.
pub struct HeightSquare {
    id: u64,
    pub origin: [f32; 2],
    _roots: wgpu::Buffer,
    roots_group: wgpu::BindGroup,
}

impl HeightSquare {
    /// `bank`: the window's whole 28-root terrain bank; `origin`: CB10[47].zw of its grass constants.
    pub fn new(device: &wgpu::Device, pass: &HeightPass, bank: &[u8], origin: [f32; 2]) -> Result<Self> {
        check_bank(bank)?;
        if !origin.iter().all(|v| v.is_finite()) {
            return Err(bad("square origin"));
        }
        let mut roots = vec![0u8; 2 * ROOT];
        roots[..ROOT].copy_from_slice(&bank[..ROOT]);
        roots[ROOT..].copy_from_slice(&bank[3 * ROOT..4 * ROOT]);
        let vp = view_projection(origin);
        roots[ROOT + VP_ROW * 16..ROOT + VP_ROW * 16 + 64].copy_from_slice(bytemuck::cast_slice(&vp));
        use wgpu::util::DeviceExt;
        let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("grass height roots 0/3"), contents: &roots, usage: wgpu::BufferUsages::UNIFORM });
        let root = |r: u64| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &buf, offset: r * ROOT as u64, size: wgpu::BufferSize::new(ROOT as u64) });
        let roots_group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("grass height roots"), layout: &pass.layouts[0], entries: &[wgpu::BindGroupEntry { binding: 0, resource: root(0) }, wgpu::BindGroupEntry { binding: 3, resource: root(1) }] });
        Ok(Self { id: next_height_id(), origin, _roots: buf, roots_group })
    }
}

/// One window's terrain for the height pass: its terrain buffers (the same resources as its 878
/// terrain draw) and the shared factor-1 domain basis.
pub struct HeightDraw {
    id: u64,
    terrain_group: wgpu::BindGroup,
    _draw_words: wgpu::Buffer,
    generated: u32,
    /// Terrain XZ bounds [min x, min z, max x, max z] (world; root 0 is checked to be identity).
    pub bounds: [f32; 4],
    /// Upload lease of the bound window: its terrain buffers stay resident while the draw lives.
    _lease: Option<crate::map_streaming_gpu::UploadedHandles>,
    /// Window key (empty for drawings built from parts).
    pub key: String,
}

impl HeightDraw {
    /// From the window's terrain buffers (raw28 vertices, u32 indices, as storage), its whole
    /// 28-root bank, vertex/index counts and the vertex bytes (for the bounds).
    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(device: &wgpu::Device, pass: &HeightPass, vb: wgpu::BindingResource<'_>, ib: wgpu::BindingResource<'_>, bank: &[u8], vertex_count: u32, index_count: u32, vertices: &[u8]) -> Result<Self> {
        check_bank(bank)?;
        if index_count == 0 || index_count % 3 != 0 || vertices.len() != vertex_count as usize * 28 {
            return Err(bad("raw28 triangle-list terrain"));
        }
        let mut bounds = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
        for v in vertices.chunks_exact(28) {
            let f = |k: usize| f32::from_le_bytes(v[k * 4..k * 4 + 4].try_into().unwrap());
            let (x, z) = (f(0), f(2));
            bounds = [bounds[0].min(x), bounds[1].min(z), bounds[2].max(x), bounds[3].max(z)];
        }
        use wgpu::util::DeviceExt;
        let params = d2r_shader::terrain::DrawParameters { vertex_word_base: 0, index_word_base: 0, first_index: 0, generated_first_vertex: 0, domain_word_base: 0, source_base_vertex: 0, vertex_count, generated_vertex_count: index_count };
        let draw_words = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("grass height draw words"), contents: &params.uniform_bytes(), usage: wgpu::BufferUsages::UNIFORM });
        let domain = pass.domain(device, index_count)?;
        let domain_binding = wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &domain, offset: 0, size: wgpu::BufferSize::new(u64::from(index_count) * 12) });
        let terrain_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("grass height terrain"),
            layout: &pass.layouts[1],
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: vb }, wgpu::BindGroupEntry { binding: 1, resource: ib }, wgpu::BindGroupEntry { binding: 2, resource: domain_binding }, wgpu::BindGroupEntry { binding: 3, resource: draw_words.as_entire_binding() }],
        });
        Ok(Self { id: next_height_id(), terrain_group, _draw_words: draw_words, generated: index_count, bounds, _lease: None, key: String::new() })
    }
    /// From a bound streamed window: the uploaded terrain vertex/index buffers of `source` (the
    /// same resources the 878 terrain draw binds). Returns the draw and the window's bank.
    pub fn bind(device: &wgpu::Device, pass: &HeightPass, uploaded: &crate::map_streaming_gpu::UploadedWindow, source: &d2r_map::renderer_prep::RendererPrepared) -> Result<(Self, Vec<u8>)> {
        use crate::map_streaming_gpu::{BufferRole, Raw};
        let handles = uploaded.source_handles(source).map_err(bad)?;
        let m = source.packet(0).map_err(bad)?.terrain();
        if m.stride() != 28 || m.topology() != d2r_map::renderer_prep::Topology::PatchList3 {
            return Err(bad("raw28 3-control-point terrain"));
        }
        let read = |v: &d2r_map::renderer_prep::ByteView| -> Result<Vec<u8>> {
            let mut b = vec![0; v.len() as usize];
            v.read_exact_at(0, &mut b).map_err(bad)?;
            Ok(b)
        };
        let find = |v: &d2r_map::renderer_prep::ByteView, role: BufferRole| -> Result<crate::map_streaming_gpu::BufferRange> {
            // mesh: the upload plan's key (backing identity for terrain views), no content hash.
            let k = crate::map_streaming_gpu::buffer_key(v, role).map_err(bad)?;
            match handles.resources().find(|(kk, _)| **kk == k) {
                Some((_, Raw::Buffer(b))) if b.usage().contains(wgpu::BufferUsages::STORAGE) => Ok(b.clone()),
                _ => Err(bad(format!("uploaded terrain {role:?} buffer absent"))),
            }
        };
        let (vb, ib) = (find(m.vertices(), BufferRole::Vertex)?, find(m.indices(), BufferRole::Index)?);
        let (bank, vertices) = (read(m.constants())?, read(m.vertices())?);
        let mut d = Self::from_parts(device, pass, vb.as_entire_binding(), ib.as_entire_binding(), &bank, m.vertex_count(), m.index_count(), &vertices)?;
        d._lease = Some(handles);
        d.key = source.key().to_string();
        Ok((d, bank))
    }
    /// True when the terrain's XZ bounds overlap the square [origin, origin + 180).
    pub fn overlaps(&self, origin: [f32; 2]) -> bool {
        self.bounds[0] < origin[0] + SQUARE && self.bounds[2] > origin[0] && self.bounds[1] < origin[1] + SQUARE && self.bounds[3] > origin[1]
    }
}

/// Per grass window: counts its placed records below -100 right after its dispatch (the records
/// buffer is shared, so the count is recorded before the next window places). The result comes
/// back through a small ring of readback slots without stalling: a slot recorded at record call n
/// is mapped at call n + 2 or later, read when mapped, then reused.
pub struct StripProbe {
    pub key: String,
    out: wgpu::Buffer,
    group: wgpu::BindGroup,
    groups: u32,
    slots: Vec<(wgpu::Buffer, Arc<AtomicU8>)>,
    /// Record call that filled each slot.
    filled: Mutex<(u64, Vec<u64>)>,
    last: Mutex<Option<[u32; 2]>>,
}

/// The strip probe (a status-line count of records below -100: one clear, one compute
/// dispatch over every record and one copy between the grass placement and the draw) is recorded every N calls
/// instead of every frame. `D2R_GRASS_PROBE_EVERY=<n>`, default 30; 1 = every frame (former). The in-run A/B
/// name `probe` records it every frame ([`set_ab`]). Nothing drawn reads it.
pub fn probe_every() -> u64 {
    static N: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    if AB_PROBE.load(Ordering::Relaxed) {
        return 1;
    }
    *N.get_or_init(|| std::env::var("D2R_GRASS_PROBE_EVERY").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(30).max(1))
}
static AB_PROBE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The in-run A/B off block of `probe` (timing only).
pub fn set_ab(off: bool) {
    AB_PROBE.store(off, Ordering::Relaxed);
}

const FREE: u8 = 0;
const RECORDED: u8 = 1;
const MAPPING: u8 = 2;
const MAPPED: u8 = 3;

impl StripProbe {
    /// For a window whose placement writes `records` (capacity records of 160 bytes) and `counter`.
    pub fn new(device: &wgpu::Device, pass: &HeightPass, key: &str, records: &wgpu::Buffer, counter: &wgpu::Buffer, capacity: u32) -> Arc<Self> {
        let out = device.create_buffer(&wgpu::BufferDescriptor { label: Some("grass height strip probe out"), size: 8, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("grass height strip probe"),
            layout: &pass.probe.1,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: records.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: counter.as_entire_binding() }, wgpu::BindGroupEntry { binding: 2, resource: out.as_entire_binding() }],
        });
        let slots = (0..4).map(|_| (device.create_buffer(&wgpu::BufferDescriptor { label: Some("grass height strip probe readback"), size: 8, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }), Arc::new(AtomicU8::new(FREE)))).collect();
        let p = Arc::new(Self { key: key.to_string(), out, group, groups: capacity.div_ceil(256), slots, filled: Mutex::new((0, vec![0; 4])), last: Mutex::new(None) });
        if let Ok(mut v) = pass.probes.lock() {
            v.retain(|w| w.strong_count() > 0);
            v.push(Arc::downgrade(&p));
        }
        p
    }
    /// The latest read-back [below -100, total].
    pub fn last(&self) -> Option<[u32; 2]> {
        self.last.lock().ok().and_then(|l| *l)
    }
    /// Right after the window's placement dispatch: collect finished readbacks, then count.
    pub fn record(&self, pass: &HeightPass, encoder: &mut wgpu::CommandEncoder) {
        let Ok(mut f) = self.filled.lock() else { return };
        f.0 += 1;
        let call = f.0;
        for (i, (buf, st)) in self.slots.iter().enumerate() {
            match st.load(Ordering::Acquire) {
                MAPPED => {
                    if let Ok(v) = buf.slice(..).get_mapped_range() {
                        let w = |k: usize| u32::from_le_bytes(v[k * 4..k * 4 + 4].try_into().unwrap());
                        if let Ok(mut l) = self.last.lock() {
                            *l = Some([w(0), w(1)]);
                        }
                    }
                    buf.unmap();
                    st.store(FREE, Ordering::Release);
                }
                RECORDED if call >= f.1[i] + 2 => {
                    st.store(MAPPING, Ordering::Release);
                    let s = st.clone();
                    buf.slice(..).map_async(wgpu::MapMode::Read, move |r| s.store(if r.is_ok() { MAPPED } else { FREE }, Ordering::Release));
                }
                _ => {}
            }
        }
        // The count is a status-line diagnostic only; it is recorded on the first
        // call and then every `probe_every()` calls (the readback ring is collected on every call).
        let every = probe_every();
        if every > 1 && (call - 1) % every != 0 {
            return;
        }
        let Some(i) = self.slots.iter().position(|(_, st)| st.load(Ordering::Acquire) == FREE) else { return };
        encoder.clear_buffer(&self.out, 0, None);
        {
            let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("grass height strip probe"), timestamp_writes: None });
            cp.set_pipeline(&pass.probe.0);
            cp.set_bind_group(0, &self.group, &[]);
            cp.dispatch_workgroups(self.groups, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&self.out, 0, &self.slots[i].0, 0, 8);
        f.1[i] = call;
        self.slots[i].1.store(RECORDED, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The camera maps the square to the full target: u along +X, v along +Z, depth (512 - Y) / 4096.
    #[test]
    fn height_camera_maps_the_square_as_the_cs_reads_it() {
        let o = [2880., 160.];
        let vp = view_projection(o);
        let clip = |p: [f32; 3]| -> [f32; 4] { std::array::from_fn(|c| p[0] * vp[c] + p[1] * vp[4 + c] + p[2] * vp[8 + c] + vp[12 + c]) };
        for (p, uvd) in [([2880., 0., 160.], [0., 0., 0.125]), ([3060., 5., 340.], [1., 1., (512. - 5.) / 4096.]), ([2970., -3., 205.], [0.5, 0.25, (512. + 3.) / 4096.])] {
            let c = clip(p);
            assert!((c[3] - 1.).abs() < 1e-6);
            let (u, v) = ((c[0] + 1.) / 2., (1. - c[1]) / 2.);
            assert!((u - uvd[0]).abs() < 1e-5 && (v - uvd[1]).abs() < 1e-5 && (c[2] - uvd[2]).abs() < 1e-6, "{p:?} -> {c:?}");
        }
    }

    #[test]
    fn discarded_frame_forces_a_redraw_even_when_the_height_key_matches() {
        let mut cache = HeightCacheState::default();
        let record = |state: &mut HeightCacheState, draws: &[u64]| state.needs_record(7, draws.iter().copied(), true);

        // Only the empty pass actually reached the queue. The replacement and
        // a second use of its key were both in the abandoned encoder.
        assert!(record(&mut cache, &[]));
        assert!(record(&mut cache, &[3, 4]));
        assert!(!record(&mut cache, &[3, 4]));
        invalidate_on_frame_error(&Err::<(), _>("discard"), || cache.invalidate());
        assert!(record(&mut cache, &[3, 4]));

        invalidate_on_frame_error(&Ok::<_, ()>(()), || cache.invalidate());
        assert!(!record(&mut cache, &[3, 4]));
    }

    #[test]
    fn height_cache_switch_defaults_on() {
        assert!(parse_height_cache_switch(None));
        assert!(parse_height_cache_switch(Some("1")));
        assert!(parse_height_cache_switch(Some("")));
        assert!(!parse_height_cache_switch(Some("0")));
        assert!(!parse_height_cache_switch(Some(" 0 ")));
    }

    #[test]
    fn height_cache_skips_only_exact_same_square_and_draws() {
        let mut cache = HeightCacheState::default();
        // First call must always clear and rasterize even with an empty draw list.
        assert!(cache.needs_record(1, [].into_iter(), true));
        assert!(!cache.needs_record(1, [].into_iter(), true));
        // Any change in draws (addition, order, replacement, removal) forces a redraw.
        assert!(cache.needs_record(1, [10, 20].into_iter(), true));
        assert!(!cache.needs_record(1, [10, 20].into_iter(), true));
        assert!(cache.needs_record(1, [20, 10].into_iter(), true));
        assert!(cache.needs_record(1, [20, 30].into_iter(), true));
        assert!(cache.needs_record(1, [20].into_iter(), true));
        // Moving to a new square ID forces a redraw; returning later also redraws.
        assert!(cache.needs_record(2, [20].into_iter(), true));
        assert!(!cache.needs_record(2, [20].into_iter(), true));
        assert!(cache.needs_record(1, [20].into_iter(), true));
        // Explicit invalidation forces a redraw.
        cache.invalidate();
        assert!(cache.needs_record(1, [20].into_iter(), true));
        assert!(!cache.needs_record(1, [20].into_iter(), true));
        // Disabling the switch always redraws and clears cached state.
        assert!(cache.needs_record(1, [20].into_iter(), false));
        assert!(cache.needs_record(1, [20].into_iter(), true));
    }
}

/// grass B1 WARP A/B on the retained region-5 windows (CPU adapter; no game, no GPU).
#[cfg(test)]
pub(crate) mod ab_tests {
    use super::*;
    use crate::map_grass_placement as pl;
    use std::path::{Path, PathBuf};

    pub(crate) fn repo() -> PathBuf {
        PathBuf::from(option_env!("D2R_MAP_FIXTURE_ROOT").unwrap_or(concat!(env!("CARGO_MANIFEST_DIR"), "/../../..")))
    }
    pub(crate) fn region5() -> PathBuf {
        repo().join("artifacts/blood-moor-endless151/pipeline17/region-5/terrain")
    }
    /// BMMP2101 prefix of a region-5 draw packet: (bank, vertex bytes, index bytes, vertex count, index count).
    pub(crate) fn packet(dir: &Path) -> (Vec<u8>, Vec<u8>, Vec<u8>, u32, u32) {
        use std::io::Read;
        let mut f = std::fs::File::open(dir.join("packet.bin")).unwrap();
        let mut h = [0u8; 28];
        f.read_exact(&mut h).unwrap();
        assert_eq!(&h[..8], b"BMMP2101");
        let w = |i: usize| u32::from_le_bytes(h[8 + 4 * i..12 + 4 * i].try_into().unwrap());
        let (nv, ni) = (w(2), w(3));
        let mut bank = vec![0u8; 28 * ROOT];
        let mut v = vec![0u8; nv as usize * 28];
        let mut i = vec![0u8; ni as usize * 4];
        f.read_exact(&mut bank).unwrap();
        f.read_exact(&mut v).unwrap();
        f.read_exact(&mut i).unwrap();
        (bank, v, i, nv, ni)
    }
    /// CPU depth-only raster at the D16 texel centres: max Y over all triangles (barycentric,
    /// inclusive edges), quantized as the D16 target ((512 - Y) / 4096, rounded to nearest).
    fn cpu_d16(terrains: &[(Vec<u8>, Vec<u8>)], origin: [f32; 2]) -> Vec<u16> {
        let n = EXTENT as usize;
        let step = SQUARE as f64 / n as f64;
        let mut top = vec![f64::NEG_INFINITY; n * n];
        for (v, ix) in terrains {
            let p = |k: u32| -> [f64; 3] {
                let o = k as usize * 28;
                std::array::from_fn(|c| f32::from_le_bytes(v[o + 4 * c..o + 4 * c + 4].try_into().unwrap()) as f64)
            };
            for t in ix.chunks_exact(12) {
                let k: [u32; 3] = std::array::from_fn(|j| u32::from_le_bytes(t[4 * j..4 * j + 4].try_into().unwrap()));
                let [a, b, c] = k.map(p);
                let det = (b[2] - c[2]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[2] - c[2]);
                if det.abs() < 1e-12 {
                    continue;
                }
                let lo = |q: usize| [a[q], b[q], c[q]].into_iter().fold(f64::INFINITY, f64::min);
                let hi = |q: usize| [a[q], b[q], c[q]].into_iter().fold(f64::NEG_INFINITY, f64::max);
                let r = |l: f64, h: f64, o: f32| {
                    let first = ((l - o as f64) / step - 0.5).ceil().max(0.) as usize;
                    let end = ((((h - o as f64) / step - 0.5).floor() + 1.).max(0.) as usize).min(n);
                    (first, end)
                };
                let (x0, x1) = r(lo(0), hi(0), origin[0]);
                let (z0, z1) = r(lo(2), hi(2), origin[1]);
                for row in z0..z1 {
                    let zz = origin[1] as f64 + (row as f64 + 0.5) * step;
                    for col in x0..x1 {
                        let xx = origin[0] as f64 + (col as f64 + 0.5) * step;
                        let l0 = ((b[2] - c[2]) * (xx - c[0]) + (c[0] - b[0]) * (zz - c[2])) / det;
                        let l1 = ((c[2] - a[2]) * (xx - c[0]) + (a[0] - c[0]) * (zz - c[2])) / det;
                        let l2 = 1. - l0 - l1;
                        if l0 >= -1e-9 && l1 >= -1e-9 && l2 >= -1e-9 {
                            let y = l0 * a[1] + l1 * b[1] + l2 * c[1];
                            let h = &mut top[row * n + col];
                            if y > *h {
                                *h = y;
                            }
                        }
                    }
                }
            }
        }
        top.iter().map(|y| if y.is_finite() { (((EYE_Y as f64 - y) / FAR as f64).clamp(0., 1.) * 65535.).round() as u16 } else { u16::MAX }).collect()
    }

    /// grass B1 A/B. Env: D2R_GRASS_WGSL (the CS payload), D2R_GRASS_OUT (report dir),
    /// D2R_GRASS_HEIGHT_KEY (window, default 288-16, the region-5 window with relief), D2R_GRASS_BACKEND=dx12-warp.
    /// - A: today's form (packet t41 uploaded, every static sampler linear).
    /// - B: the CPU raster of the same terrains at the D16 texel centres, written into a D16
    ///   target, with the height-mode pipeline (s3 = original point clamp).
    /// - C: the GPU height pass (this module) with the height-mode pipeline.
    /// B vs C isolates the GPU pass; A vs B the s3 / grid / D16 change.
    #[test]
    #[ignore = "device: WARP (CPU) or a GPU under a root grant; reads retained region-5 files"]
    fn b1_height_pass_ab() {
        let root = repo();
        let wgsl = std::fs::read_to_string(std::env::var("D2R_GRASS_WGSL").unwrap()).unwrap();
        let out = PathBuf::from(std::env::var("D2R_GRASS_OUT").unwrap());
        std::fs::create_dir_all(&out).unwrap();
        let key = std::env::var("D2R_GRASS_HEIGHT_KEY").unwrap_or("288-16".into());
        let inputs = pl::PlacementInputs::parse_d2grass1(&std::fs::read(region5().join(format!("grass-height-{key}/input.d12"))).unwrap()).unwrap();
        let plan = pl::PlacementPlan::new(&inputs).unwrap();
        let warp = std::env::var("D2R_GRASS_BACKEND").as_deref() == Ok("dx12-warp");
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = if warp { wgpu::Backends::DX12 } else { wgpu::Backends::VULKAN };
        desc.flags = wgpu::InstanceFlags::empty();
        let instance = wgpu::Instance::new(desc);
        let adapter = crate::map_terrain::pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: warp, compatible_surface: None, apply_limit_buckets: false })).unwrap();
        if warp {
            assert_eq!(adapter.get_info().device_type, wgpu::DeviceType::Cpu, "WARP only");
        }
        let (device, queue) = crate::map_terrain::pollster_block(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("b1 height A/B"), required_features: pl::required_features(), required_limits: pl::required_limits(&plan, wgpu::Limits::default()), ..Default::default() })).unwrap();
        let shader = pl::PlacementShader::from_compiler_wgsl(&wgsl).unwrap();
        let programs = crate::map_terrain::TerrainPrograms::prepare(&root).unwrap();
        let hp = HeightPass::new(&device, &programs.vertex_wgsl).unwrap();
        let table = crate::map_environment::original_sampler_table(&root).unwrap();
        let s3 = crate::map_environment::wgpu_sampler(&table[3]).unwrap();
        let cb10 = &inputs.constants[0];
        let f = |at: usize| f32::from_le_bytes(cb10[at..at + 4].try_into().unwrap());
        let origin = [f(47 * 16 + 8), f(47 * 16 + 12)];
        // Every retained window whose terrain overlaps the square (the game draws all terrain).
        let mut draws = vec![];
        let mut cpu = vec![];
        let mut used = vec![];
        let mut own_bank = None;
        let mut buffers = vec![];
        for e in std::fs::read_dir(region5()).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().to_string_lossy().to_string();
            let Some(k) = name.strip_prefix("draw-") else { continue };
            let (bank, v, ix, nv, ni) = packet(&e.path());
            use wgpu::util::DeviceExt;
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &v, usage: wgpu::BufferUsages::STORAGE });
            let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &ix, usage: wgpu::BufferUsages::STORAGE });
            let d = HeightDraw::from_parts(&device, &hp, vb.as_entire_binding(), ib.as_entire_binding(), &bank, nv, ni, &v).unwrap();
            if k == key {
                own_bank = Some(bank.clone());
            }
            if d.overlaps(origin) {
                used.push((k.to_string(), d.bounds));
                draws.push(Arc::new(d));
                cpu.push((v, ix));
            }
            buffers.push((vb, ib));
        }
        let square = HeightSquare::new(&device, &hp, own_bank.as_ref().unwrap(), origin).unwrap();
        // C: the GPU height pass, read back.
        let row = EXTENT * 2;
        let rb = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: u64::from(row) * u64::from(EXTENT), usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut e = device.create_command_encoder(&Default::default());
        hp.record(&mut e, &square, &draws);
        let extent = wgpu::Extent3d { width: EXTENT, height: EXTENT, depth_or_array_layers: 1 };
        e.copy_texture_to_buffer(wgpu::TexelCopyTextureInfo { texture: hp.texture(), mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::DepthOnly }, wgpu::TexelCopyBufferInfo { buffer: &rb, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(EXTENT) } }, extent);
        let sub = queue.submit([e.finish()]).expect("GPU test submission failed");
        rb.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(std::time::Duration::from_secs(600)) }).unwrap();
        let gpu: Vec<u16> = bytemuck::cast_slice(&rb.slice(..).get_mapped_range().unwrap()).to_vec();
        rb.unmap();
        let cpu16 = cpu_d16(&cpu, origin);
        let y = |d: u16| EYE_Y as f64 - FAR as f64 * d as f64 / 65535.;
        let (mut diff_max, mut over, mut cov_gpu, mut cov_cpu, mut cov_mismatch) = (0f64, 0u64, 0u64, 0u64, 0u64);
        let (mut ymin, mut ymax) = (f64::INFINITY, f64::NEG_INFINITY);
        for (g, c) in gpu.iter().zip(&cpu16) {
            let (gc, cc) = (*g != u16::MAX, *c != u16::MAX);
            cov_gpu += gc as u64;
            cov_cpu += cc as u64;
            if gc != cc {
                cov_mismatch += 1;
                continue;
            }
            if gc {
                let dy = (y(*g) - y(*c)).abs();
                diff_max = diff_max.max(dy);
                over += (dy > 0.07) as u64;
                ymin = ymin.min(y(*g));
                ymax = ymax.max(y(*g));
            }
        }
        // The packet's t41 (from_window_sources reference raster, 2304^2) at the nearest texel of each D16 centre.
        let t41 = inputs.textures.iter().find(|t| t.slot == 41).unwrap();
        let (tw, stride) = (t41.width as usize, t41.stride() as usize);
        let (mut ref_max, mut ref_over) = (0f64, 0u64);
        for r in 0..EXTENT as usize {
            for c in 0..EXTENT as usize {
                let g = gpu[r * EXTENT as usize + c];
                if g == u16::MAX {
                    continue;
                }
                let tr = ((r as f64 + 0.5) / EXTENT as f64 * tw as f64) as usize;
                let tc = ((c as f64 + 0.5) / EXTENT as f64 * tw as f64) as usize;
                let o = (tr * tw + tc) * stride;
                let v = f32::from_le_bytes(t41.texels[o..o + 4].try_into().unwrap()) as f64;
                let dy = (y(g) - (EYE_Y as f64 - FAR as f64 * v)).abs();
                ref_max = ref_max.max(dy);
                ref_over += (dy > 0.07) as u64;
            }
        }
        // Placement: A (today), B (CPU raster in D16, point s3), C (GPU pass, point s3).
        let read = |pipe: &pl::PlacementPipeline, inputs: &pl::PlacementInputs, pre: Option<(&HeightSquare, &[Arc<HeightDraw>])>| -> Vec<[u8; 160]> {
            let consts = inputs.constants.clone().map(|c| c.to_vec());
            let w = pl::WindowPlacement::new(&device, &queue, pipe, inputs, &consts).unwrap();
            let rc = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 32, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let rr = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: plan.record_bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let mut e = device.create_command_encoder(&Default::default());
            if let Some((sq, d)) = pre {
                hp.record(&mut e, sq, d);
            }
            w.record(pipe, &mut e);
            e.copy_buffer_to_buffer(&w.counter, 0, &rc, 0, 32);
            e.copy_buffer_to_buffer(&w.records, 0, &rr, 0, plan.record_bytes);
            let sub = queue.submit([e.finish()]).expect("GPU test submission failed");
            let (tx, rx) = std::sync::mpsc::channel();
            for buf in [&rc, &rr] {
                let tx = tx.clone();
                buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                    let _ = tx.send(r);
                });
            }
            device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(std::time::Duration::from_secs(1200)) }).unwrap();
            for _ in 0..2 {
                rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().unwrap();
            }
            let n = bytemuck::pod_read_unaligned::<u32>(&rc.slice(..).get_mapped_range().unwrap()[4..8]) as usize;
            let mut recs: Vec<[u8; 160]> = rr.slice(..).get_mapped_range().unwrap()[..n * 160].chunks_exact(160).map(|c| c.try_into().unwrap()).collect();
            recs.sort_unstable();
            recs
        };
        let ra = read(&pl::PlacementPipeline::new(&device, &shader), &inputs, None);
        let mut hinputs = inputs.clone();
        for t in hinputs.textures.iter_mut().filter(|t| t.slot == 41) {
            t.texels = Arc::from(Vec::<u8>::new());
        }
        let cpu_tex = device.create_texture(&wgpu::TextureDescriptor { label: Some("b1 cpu raster D16"), size: extent, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: FORMAT, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] });
        queue.write_texture(wgpu::TexelCopyTextureInfo { texture: &cpu_tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::DepthOnly }, bytemuck::cast_slice(&cpu16), wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(EXTENT) }, extent);
        let cpu_view = cpu_tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2), aspect: wgpu::TextureAspect::DepthOnly, ..Default::default() });
        let rb_ = read(&pl::PlacementPipeline::with_height(&device, &shader, &s3, cpu_view).unwrap(), &hinputs, None);
        let rc_ = read(&pl::PlacementPipeline::with_height(&device, &shader, &s3, hp.t41_view().clone()).unwrap(), &hinputs, Some((&square, &draws)));
        // D: the packet's own t41 (R32Float, its size) with the point s3: A vs D = the sampler alone,
        // D vs B = the height source alone (reference raster at its size vs D16 2048^2).
        let pk_extent = wgpu::Extent3d { width: t41.width, height: t41.height, depth_or_array_layers: 1 };
        let pk_tex = device.create_texture(&wgpu::TextureDescriptor { label: Some("b1 packet t41 R32F"), size: pk_extent, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::R32Float, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] });
        // The packet form is RGBA32F or R32F; the CS reads t41.r only.
        let r32: Vec<u8> = t41.texels.chunks_exact(stride).flat_map(|t| t[..4].to_vec()).collect();
        queue.write_texture(wgpu::TexelCopyTextureInfo { texture: &pk_tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All }, &r32, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(t41.width * 4), rows_per_image: Some(t41.height) }, pk_extent);
        let rd_ = read(&pl::PlacementPipeline::with_height(&device, &shader, &s3, pk_tex.create_view(&Default::default())).unwrap(), &hinputs, None);
        // A coarse placement key: bytes 0..4 and 8..12 = x and z of the first stored float3
        // (HYPOTHESIS: curve point 0), so a record whose height alone moved keeps its key.
        let keys = |r: &[[u8; 160]]| r.iter().map(|x| { let mut k = [0u8; 8]; k[..4].copy_from_slice(&x[..4]); k[4..].copy_from_slice(&x[8..12]); k }).collect::<std::collections::BTreeSet<_>>();
        type Set = std::collections::BTreeSet<[u8; 160]>;
        let set = |r: &[[u8; 160]]| r.iter().copied().collect::<Set>();
        let (sa, sb, sc, sd) = (set(&ra), set(&rb_), set(&rc_), set(&rd_));
        let only = |x: &Set, y: &Set| x.difference(y).count();
        let (ka, kb, kd) = (keys(&ra), keys(&rb_), keys(&rd_));
        // Records whose first float3 y (HYPOTHESIS: curve point 0) is below -100 (uncovered texels
        // decode to 512 - 4096 = -3584), and records whose x/z lie outside the own window's terrain.
        let fy = |x: &[u8; 160], at: usize| f32::from_le_bytes(x[at..at + 4].try_into().unwrap());
        let low = |r: &[[u8; 160]]| r.iter().filter(|x| fy(x, 4) < -100.0).count();
        let own = used.iter().find(|(k, _)| k == &key).map(|(_, b)| *b).unwrap_or([0.0; 4]);
        let outside = |r: &[[u8; 160]]| r.iter().filter(|x| { let (px, pz) = (fy(x, 0), fy(x, 8)); px < own[0] || pz < own[1] || px >= own[2] || pz >= own[3] }).count();
        // The viewer's strip probe on C: its non-blocking readback equals the CPU count.
        let probe_last = {
            let pc = pl::PlacementPipeline::with_height(&device, &shader, &s3, hp.t41_view().clone()).unwrap();
            let consts = hinputs.constants.clone().map(|c| c.to_vec());
            let wc = pl::WindowPlacement::new(&device, &queue, &pc, &hinputs, &consts).unwrap();
            let probe = StripProbe::new(&device, &hp, &key, &wc.records, &wc.counter, plan.capacity);
            let mut e = device.create_command_encoder(&Default::default());
            hp.record(&mut e, &square, &draws);
            wc.record(&pc, &mut e);
            probe.record(&hp, &mut e);
            queue.submit([e.finish()]).expect("GPU test submission failed");
            let mut last = None;
            for _ in 0..8 {
                let mut e = device.create_command_encoder(&Default::default());
                probe.record(&hp, &mut e);
                queue.submit([e.finish()]).expect("GPU test submission failed");
                device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(600)) }).unwrap();
                if let Some(l) = probe.last() {
                    last = Some(l);
                    break;
                }
            }
            assert!(hp.strip_status(4).contains("below -100"));
            last.expect("strip probe read back")
        };
        let report = serde_json::json!({
            "key": key, "origin": origin,
            "terrains": used.iter().map(|(k, b)| serde_json::json!({"key": k, "bounds": b})).collect::<Vec<_>>(),
            "s3": format!("{:?}/{:?}/{:?} {:?}", s3.mag_filter, s3.min_filter, s3.mipmap_filter, s3.address_mode_u),
            "d16_gpu_vs_cpu": {"covered_gpu": cov_gpu, "covered_cpu": cov_cpu, "coverage_mismatch": cov_mismatch, "max_abs_dy": diff_max, "texels_dy_over_0_07": over, "y_range": [ymin, ymax]},
            "d16_gpu_vs_packet_t41": {"max_abs_dy": ref_max, "texels_dy_over_0_07": ref_over},
            "records": {"a_today": ra.len(), "b_cpu_d16_point_s3": rb_.len(), "c_gpu_pass_point_s3": rc_.len(),
                "only_a_vs_b": only(&sa, &sb), "only_b_vs_a": only(&sb, &sa), "only_b_vs_c": only(&sb, &sc), "only_c_vs_b": only(&sc, &sb),
                "only_a_vs_c": only(&sa, &sc), "only_c_vs_a": only(&sc, &sa),
                "d_packet_t41_point_s3": rd_.len(), "only_a_vs_d": only(&sa, &sd), "only_d_vs_a": only(&sd, &sa), "only_d_vs_b": only(&sd, &sb), "only_b_vs_d": only(&sb, &sd),
                "strip_probe_c": probe_last, "y_below_-100": {"a": low(&ra), "b": low(&rb_), "c": low(&rc_), "d": low(&rd_)}, "outside_own_terrain": {"a": outside(&ra), "b": outside(&rb_), "c": outside(&rc_), "d": outside(&rd_)},
                "xz_only_a_vs_d": ka.difference(&kd).count(), "xz_only_d_vs_a": kd.difference(&ka).count(), "xz_only_d_vs_b": kd.difference(&kb).count(), "xz_only_b_vs_d": kb.difference(&kd).count()},
        });
        println!("B1AB {report}");
        std::fs::write(out.join(format!("b1ab-{key}.json")), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        // The CPU raster's shared-edge tie rule is not D3D's top-left rule: a few edge texels may
        // swap (test tolerance, not a render parameter).
        assert!(cov_mismatch * 100_000 <= cov_cpu.max(1), "GPU and CPU coverage differ in {cov_mismatch} texels");
        assert!(diff_max <= 0.07, "GPU height differs from the CPU raster by {diff_max}");
        assert_eq!(probe_last, [low(&rc_) as u32, rc_.len() as u32], "strip probe vs CPU count");
    }
}
