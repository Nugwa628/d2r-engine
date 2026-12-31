//! ui wgpu pass: draws a [`DrawList`] (textured quads, already clipped on the CPU) over a
//! target view. One texture per sprite sheet (shared by every quad that uses it, uploaded once),
//! one glyph atlas texture (re-uploaded when glyphs were added), a 1x1 white texture for fills.
//! Straight-alpha blending (`ALPHA_BLENDING`) of the stored RGBA, linear filtering, clamp:
//! shared with the viewer's skill bar pass. Orb HSV runs on the filtered sample before tint and blend.
//! perfb PF4: the immutable sheet textures and the white texture belong to one cache per device
//! ([`TexCache`]) that every [`Renderer`] of the device shares. The map viewer's Bestiary view draws its
//! top layer (drop-down lists and tooltips over the unit) with a second renderer that uses the same
//! `Arc<Sheet>`s, so a private cache would upload identical texels twice. Each renderer keeps its own
//! pipeline, vertex buffer, screen uniform and glyph atlas texture. The glyph texture is mutable: it is
//! rewritten with `queue.write_texture`. Two renderers can encode different atlas contents before a
//! single submit, and a shared texture would then show the last write to both draws.
//! `D2R_UI_SHARED_TEXTURES=0` gives every renderer a private sheet cache again.
use crate::draw::{DrawList, Tex};
use crate::text::Atlas;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

const SHADER: &str = r#"
struct Screen { size: vec2<f32>, pad: vec2<f32> };
@group(0) @binding(0) var<uniform> screen: Screen;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;
struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) hsv: vec4<f32>,
};
@vertex fn vs(
    @location(0) p: vec2<f32>, @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>, @location(3) hsv: vec4<f32>,
) -> VOut {
    var o: VOut;
    o.pos = vec4<f32>(p.x / screen.size.x * 2.0 - 1.0, 1.0 - p.y / screen.size.y * 2.0, 0.0, 1.0);
    o.uv = uv;
    o.color = color;
    o.hsv = hsv;
    return o;
}

fn orb_hsv(rgb: vec3<f32>, shift: vec3<f32>) -> vec3<f32> {
    let hi = max(max(rgb.r, rgb.g), rgb.b);
    let lo = min(min(rgb.r, rgb.g), rgb.b);
    let delta = hi - lo;
    var h = 0.0;
    var s = 0.0;
    if delta > 0.0 {
        if hi == rgb.r {
            h = (rgb.g - rgb.b) / delta;
        } else if hi == rgb.g {
            h = 2.0 + (rgb.b - rgb.r) / delta;
        } else {
            h = 4.0 + (rgb.r - rgb.g) / delta;
        }
        h /= 6.0;
    }
    if hi > 0.0 {
        s = delta / hi;
    }
    h = fract(h + shift.x);
    s += s * shift.y;
    let v = hi + hi * shift.z;
    let phase = fract(vec3<f32>(h) + vec3<f32>(0.0, 2.0 / 3.0, 1.0 / 3.0));
    let ramp = clamp(abs(phase * 6.0 - vec3<f32>(3.0)) - vec3<f32>(1.0), vec3<f32>(0.0), vec3<f32>(1.0));
    return v * (vec3<f32>(1.0) + (ramp - vec3<f32>(1.0)) * s);
}

@fragment fn fs(i: VOut) -> @location(0) vec4<f32> {
    let pixel = textureSample(tex, samp, i.uv);
    if i.hsv.w > 0.0 {
        return vec4<f32>(orb_hsv(pixel.rgb, i.hsv.xyz), pixel.a) * i.color;
    }
    return pixel * i.color;
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    p: [f32; 2],
    uv: [f32; 2],
    c: [f32; 4],
    hsv: [f32; 4],
}

struct Texture {
    _tex: wgpu::Texture,
    bind: wgpu::BindGroup,
    size: [f32; 2],
    /// frames repacked into a grid (strip stride, frame width, columns, frame height) when the sheet's strip is wider
    /// than the device's texture limit (e.g. `logoanimation`, 15822 px)
    grid: Option<(f32, f32, u32, f32)>,
    /// keeps the sheet alive while its texture is cached (pointer key)
    _keep: Option<Arc<crate::assets::Sheet>>,
}

/// perfb PF4: the immutable textures of the renderers on one device, written once at creation and never
/// rewritten: the bind group layout and sampler their bind groups are made with, the sheet textures (keyed
/// by `Arc<Sheet>` pointer; the entry keeps the sheet alive, so a key is never reused while it is cached)
/// and the 1x1 white texture. The cache lives while any renderer that holds it lives; nothing is evicted,
/// as before. The mutable glyph atlas texture is not here: each [`Renderer`] owns its own.
struct TexCache {
    device: wgpu::Device,
    /// The window device epoch the cache was made for ([`Renderer::with_epoch`]; 0: none)
    epoch: u64,
    tex_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    sampler_nearest: wgpu::Sampler,
    sheets: HashMap<(usize, bool), Texture>,
    white: Texture,
}

/// perfb PF4: the live per-device caches. Weak entries, so the registry never extends a cache's lifetime.
static TEX_CACHES: Mutex<Vec<Weak<Mutex<TexCache>>>> = Mutex::new(Vec::new());

/// The shared caches of `device` are no longer handed to new renderers; the
/// renderers that hold one keep it. wgpu compares devices by their id in their own instance only
/// (`impl_eq_ord_hash_proxy!(CoreDevice => .id)`), so a device of a new instance can equal the closing one; the
/// client calls this when its window gives a device up, before the next device exists (live run: at a
/// level reopen the new window's `Renderer::new` took the closing world device's cache and panicked on its
/// bind group layout in `create_pipeline_layout`). Returns the number of entries retired.
pub fn retire_device(device: &wgpu::Device) -> usize {
    let mut all = lock(&TEX_CACHES);
    let before = all.len();
    all.retain(|w| w.upgrade().is_some_and(|c| lock(&c).device != *device));
    before - all.len()
}

fn shared_textures_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_UI_SHARED_TEXTURES").is_none_or(|v| v != "0"))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl TexCache {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("ui"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let sampler_nearest = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("ui nearest"), mag_filter: wgpu::FilterMode::Nearest, min_filter: wgpu::FilterMode::Nearest, ..Default::default() });
        let white = make_texture(device, queue, &tex_layout, &sampler, 1, 1, &[255; 4], None);
        TexCache { device: device.clone(), epoch: 0, tex_layout, sampler, sampler_nearest, sheets: HashMap::new(), white }
    }

    /// The device's shared cache (created on first use), or a private one with `D2R_UI_SHARED_TEXTURES=0`.
    /// With a window device epoch (`epoch` not 0) only a cache of the same epoch is shared: wgpu
    /// compares devices by their id within their own instance, so a device of another instance can equal this one
    /// (measured in the clientui two-instance GPU run, `a == b` true) and its cache's objects would be looked up
    /// in the wrong registry. Without an epoch: the newest cache of an equal device, as before (device retires
    /// the caches of a device the window gives up).
    fn of_device(device: &wgpu::Device, queue: &wgpu::Queue, epoch: u64) -> Arc<Mutex<TexCache>> {
        let made = || {
            let mut c = TexCache::new(device, queue);
            c.epoch = epoch;
            Arc::new(Mutex::new(c))
        };
        if !shared_textures_on() {
            return made();
        }
        let mut all = lock(&TEX_CACHES);
        all.retain(|w| w.strong_count() > 0);
        let fits = |c: &TexCache| c.device == *device && (epoch == 0 || c.epoch == epoch);
        if let Some(c) = all.iter().rev().filter_map(Weak::upgrade).find(|c| fits(&lock(c))) {
            return c;
        }
        let c = made();
        all.push(Arc::downgrade(&c));
        c
    }
}

pub struct Renderer {
    pipeline: wgpu::RenderPipeline,
    screen: wgpu::Buffer,
    screen_bind: wgpu::BindGroup,
    vbuf: Option<(wgpu::Buffer, u64)>,
    /// perfb PF4: sheet and white textures shared with the device's other renderers (immutable)
    textures: Arc<Mutex<TexCache>>,
    /// this renderer's own glyph atlas texture, the atlas id it mirrors, and the atlas version it holds (mutable, never shared)
    glyphs: Option<(Texture, u64, u64)>,
    max_dim: u32,
    /// sheets too large for one texture (skipped, listed once)
    pub refused: Vec<String>,
    /// This renderer's generation ([`Renderer::device_epoch`])
    epoch: u64,
    /// loadperf + Round 54: reusable vertex/batch buffers and last screen uniform size (`D2R_UI_HUD_CACHE=0` off).
    verts_scratch: Vec<Vertex>,
    batches_scratch: Vec<(Option<usize>, u8, u32, u32)>,
    last_screen: [u32; 2],
}

/// A new renderer generation (never 0).
fn next_epoch() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Renderer {
    /// This renderer's generation, unique per renderer and never 0. A window makes its renderer
    /// with each device it draws on (the realm window's `Gfx::new` / `Gfx::with_stage`), so the window's other passes
    /// key on it to follow the device: wgpu's `Device` equality compares only a per-instance id, and a window's
    /// devices are separate instances.
    pub fn device_epoch(&self) -> u64 {
        self.epoch
    }

    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        Self::with_epoch(device, queue, format, 0)
    }

    /// A renderer for a window device with its epoch (d2r-client `hud::next_device_epoch`,
    /// unique per window device, never 0): the shared texture cache is taken only from renderers of the same epoch
    /// (`TexCache::of_device`), and [`Renderer::device_epoch`] returns it. 0: [`Renderer::new`].
    pub fn with_epoch(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat, epoch: u64) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("ui"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let screen_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui screen"),
            entries: &[wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::VERTEX, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }],
        });
        // perfb PF4: the bind group layout of the device's shared texture cache (its bind groups bind here).
        let textures = TexCache::of_device(device, queue, epoch); // Epoch
        let cache = lock(&textures);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("ui"), bind_group_layouts: &[Some(&screen_layout), Some(&cache.tex_layout)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ui"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<Vertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4] })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        drop(cache);
        let screen = device.create_buffer(&wgpu::BufferDescriptor { label: Some("ui screen"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let screen_bind = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("ui screen"), layout: &screen_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: screen.as_entire_binding() }] });
        Renderer { pipeline, screen, screen_bind, vbuf: None, textures, glyphs: None, max_dim: device.limits().max_texture_dimension_2d, refused: Vec::new(), epoch: if epoch != 0 { epoch } else { next_epoch() }, verts_scratch: Vec::new(), batches_scratch: Vec::new(), last_screen: [0, 0] }
    }

    /// Drops the device texture of `sheet` from this device's shared cache (the
    /// loading screen's 10-frame image, about 69 MB, once the client no longer draws it). A later draw uploads it again.
    /// Returns whether one was cached.
    pub fn forget_sheet(&self, sheet: &crate::assets::SheetRef) -> bool {
        let mut tc = lock(&self.textures);
        let k = Arc::as_ptr(sheet) as usize;
        let removed_linear = tc.sheets.remove(&(k, false)).is_some();
        let removed_nearest = tc.sheets.remove(&(k, true)).is_some();
        removed_linear || removed_nearest
    }

    /// Uploads what the list needs (new sheets, a changed glyph atlas) and records the pass.
    pub fn encode(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, list: &DrawList, glyphs: &Atlas, w: u32, h: u32) {
        if list.quads.is_empty() {
            return;
        }
        // perfb PF4: the device's shared textures (held for the whole pass; one renderer encodes at a time)
        let textures = self.textures.clone();
        let mut tc = lock(&textures);
        // textures
        for q in &list.quads {
            let (s, nearest) = match &q.tex {
                Tex::Sheet(s) => (s, false),
                Tex::SheetNearest(s) => (s, true),
                _ => continue,
            };
            let k = (Arc::as_ptr(s) as usize, nearest);
            if !tc.sheets.contains_key(&k) {
                let fits = s.strip_w > 0 && s.h > 0 && s.strip_w <= self.max_dim && s.h <= self.max_dim;
                let grid = (!fits).then(|| grid_of(s, self.max_dim)).flatten();
                if !fits && grid.is_none() {
                    if !self.refused.contains(&s.name) {
                        eprintln!("906 ui WARNING sprite {} ({}x{}) exceeds the texture limit {}: not drawn", s.name, s.strip_w, s.h, self.max_dim);
                        self.refused.push(s.name.clone());
                    }
                    continue;
                }
                let sampler = if nearest { &tc.sampler_nearest } else { &tc.sampler };
                let t = match grid {
                    None => make_texture(device, queue, &tc.tex_layout, sampler, s.strip_w, s.h, &s.rgba, Some(s.clone())),
                    Some(cols) => {
                        // one frame per grid cell, same pixels (the strip is only re-arranged).
                        // perfb PF4: every frame is written into its cell straight from the strip, the
                        // source rows read at the strip's own pitch, so there is no zero-filled CPU grid and no
                        // CPU repack (logoanimation: 2 x ~20 MiB on its first frame). wgpu zero-initialises
                        // the texels no frame covers (the unused cells) before the first partial write, as the
                        // zeroed grid did.
                        let rows = s.frames.div_ceil(cols);
                        let (gw, gh) = (cols * s.frame_w, rows * s.h);
                        let mut t = new_texture(device, &tc.tex_layout, sampler, gw, gh, Some(s.clone()));
                        let pitch = s.strip_w * 4;
                        for (src, cx, cy) in grid_cells(s, cols) {
                            queue.write_texture(
                                wgpu::TexelCopyTextureInfo { texture: &t._tex, mip_level: 0, origin: wgpu::Origin3d { x: cx, y: cy, z: 0 }, aspect: wgpu::TextureAspect::All },
                                &s.rgba[src],
                                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch), rows_per_image: Some(s.h) },
                                wgpu::Extent3d { width: s.frame_w, height: s.h, depth_or_array_layers: 1 },
                            );
                        }
                        t.grid = Some((s.stride as f32, s.frame_w as f32, cols, s.h as f32));
                        t
                    }
                };
                tc.sheets.insert(k, t);
            }
        }
        // the glyph atlas texture is owned per renderer (its bind group uses the shared layout and sampler)
        if list.quads.iter().any(|q| matches!(q.tex, Tex::Glyphs)) {
            let need_recreate = self.glyphs.as_ref().is_none_or(|(t, _, _)| t.size != [glyphs.w as f32, glyphs.h as f32]);
            if need_recreate {
                let tex = new_texture(device, &tc.tex_layout, &tc.sampler, glyphs.w, glyphs.h, None);
                self.glyphs = Some((tex, glyphs.id(), 0));
            }
            if let Some((t, atlas_id, synced)) = self.glyphs.as_mut() {
                if *atlas_id != glyphs.id() {
                    if let Some(plan) = atlas_upload_rect(glyphs, [0, 0, glyphs.w, glyphs.h]) {
                        write_atlas_upload(queue, &t._tex, glyphs, plan);
                    }
                    *atlas_id = glyphs.id();
                    *synced = glyphs.version;
                } else if *synced != glyphs.version {
                    if let Some(plan) = atlas_upload_plan(glyphs, *synced) {
                        write_atlas_upload(queue, &t._tex, glyphs, plan);
                    }
                    *synced = glyphs.version;
                }
            }
        }
        // vertices + batches (consecutive quads of one texture; reuse scratch Vecs across frames)
        let reuse = crate::playtest_hud::ui_hud_cache_on();
        let mut verts: Vec<Vertex> = if reuse {
            let mut v = std::mem::take(&mut self.verts_scratch);
            v.clear();
            let need_verts = list.quads.len() * 6;
            if v.capacity() < need_verts {
                v.reserve(need_verts - v.len());
            }
            v
        } else {
            Vec::with_capacity(list.quads.len() * 6)
        };
        let mut batches: Vec<(Option<usize>, u8, u32, u32)> = if reuse {
            let mut b = std::mem::take(&mut self.batches_scratch);
            b.clear();
            b
        } else {
            Vec::new()
        }; // (sheet key, kind 0 white 1 linear sheet 2 glyphs 3 nearest sheet, first, count)
        for q in &list.quads {
            let (kind, key, size, grid) = match &q.tex {
                Tex::White => (0u8, None, [1., 1.], None),
                Tex::Sheet(s) => {
                    let k = Arc::as_ptr(s) as usize;
                    match tc.sheets.get(&(k, false)) {
                        Some(t) => (1, Some(k), t.size, t.grid),
                        None => continue,
                    }
                }
                Tex::SheetNearest(s) => {
                    let k = Arc::as_ptr(s) as usize;
                    match tc.sheets.get(&(k, true)) {
                        Some(t) => (3, Some(k), t.size, t.grid),
                        None => continue,
                    }
                }
                Tex::Glyphs => (2, None, [glyphs.w as f32, glyphs.h as f32], None),
            };
            let [x, y, dw, dh] = q.dst;
            // grid-packed sheet: strip coordinates -> the frame's cell (a quad never spans two frames)
            let q_src = if let Some(g) = grid { grid_src(q.src, g) } else { q.src };
            let (u0, v0, u1, v1) = if kind == 0 {
                (0.5, 0.5, 0.5, 0.5)
            } else {
                (q_src[0] / size[0], q_src[1] / size[1], (q_src[0] + q_src[2]) / size[0], (q_src[1] + q_src[3]) / size[1])
            };
            let c = q.tint;
            let hsv = q.hsv.map_or([0.; 4], |[h, s, v]| [h, s, v, 1.]);
            let a = Vertex { p: [x, y], uv: [u0, v0], c, hsv };
            let b = Vertex { p: [x + dw, y], uv: [u1, v0], c, hsv };
            let cc = Vertex { p: [x + dw, y + dh], uv: [u1, v1], c, hsv };
            let d = Vertex { p: [x, y + dh], uv: [u0, v1], c, hsv };
            let first = verts.len() as u32;
            verts.extend_from_slice(&[a, b, cc, a, cc, d]);
            match batches.last_mut() {
                Some(l) if l.0 == key && l.1 == kind => l.3 += 6,
                _ => batches.push((key, kind, first, 6)),
            }
        }
        if verts.is_empty() {
            if reuse {
                self.verts_scratch = verts;
                self.batches_scratch = batches;
            }
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(&verts);
        let need = bytes.len() as u64;
        if self.vbuf.as_ref().is_none_or(|v| v.1 < need) {
            let size = need.next_power_of_two().max(64 * 1024);
            self.vbuf = Some((device.create_buffer(&wgpu::BufferDescriptor { label: Some("ui vertices"), size, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }), size));
        }
        let Some((vbuf, _)) = self.vbuf.as_ref() else {
            if reuse {
                self.verts_scratch = verts;
                self.batches_scratch = batches;
            }
            return;
        };
        queue.write_buffer(vbuf, 0, bytes);
        if !reuse || self.last_screen != [w, h] {
            queue.write_buffer(&self.screen, 0, bytemuck::cast_slice(&[w as f32, h as f32, 0., 0.]));
            self.last_screen = [w, h];
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ui overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.screen_bind, &[]);
        pass.set_vertex_buffer(0, vbuf.slice(..need));
        for &(key, kind, first, count) in &batches {
            let bind = match (kind, key) {
                (1, Some(k)) => &tc.sheets[&(k, false)].bind,
                (3, Some(k)) => &tc.sheets[&(k, true)].bind,
                (2, _) => match &self.glyphs {
                    Some((t, _, _)) => &t.bind,
                    None => continue,
                },
                _ => &tc.white.bind,
            };
            pass.set_bind_group(1, bind, &[]);
            pass.draw(first..first + count, 0..1);
        }
        drop(pass);
        if reuse {
            self.verts_scratch = verts;
            self.batches_scratch = batches;
        }
    }

    /// Headless: the pass over a copy of a dumped RGBA8 frame (`Rgba8Unorm` pipeline); returns the
    /// composited RGBA8 (the dumped scene colour itself is not modified).
    pub fn composite_rgba(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, rgba: &[u8], w: u32, h: u32, list: &DrawList, glyphs: &Atlas) -> Result<Vec<u8>, String> {
        if list.quads.is_empty() {
            return Ok(rgba.to_vec());
        }
        Self::composite_rgba_with(device, queue, rgba, w, h, |enc, view| self.encode(device, queue, enc, view, list, glyphs, w, h))
    }

    /// Record the same presentation passes used by the window over the readback image.
    pub fn composite_rgba_with(device: &wgpu::Device, queue: &wgpu::Queue, rgba: &[u8], w: u32, h: u32,
        encode: impl FnOnce(&mut wgpu::CommandEncoder, &wgpu::TextureView)) -> Result<Vec<u8>, String> {
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let tex = device.create_texture(&wgpu::TextureDescriptor { label: Some("ui composite"), size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC, texture_binding_view_dimension: None, view_formats: &[] });
        queue.write_texture(tex.as_image_copy(), rgba, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) }, size);
        let row = (w * 4).div_ceil(256) * 256;
        let buf = device.create_buffer(&wgpu::BufferDescriptor { label: Some("ui readback"), size: row as u64 * h as u64, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut e = device.create_command_encoder(&Default::default());
        encode(&mut e, &tex.create_view(&Default::default()));
        e.copy_texture_to_buffer(tex.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) } }, size);
        queue.submit([e.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r.is_ok());
        });
        let t0 = std::time::Instant::now();
        loop {
            let _ = device.poll(wgpu::PollType::Poll);
            match rx.try_recv() {
                Ok(true) => break,
                Ok(false) => return Err("ui readback map failed".into()),
                Err(_) if t0.elapsed() > std::time::Duration::from_secs(10) => return Err("ui readback timeout".into()),
                Err(_) => std::thread::yield_now(),
            }
        }
        let m = buf.slice(..).get_mapped_range().map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            out.extend_from_slice(&m[y * row as usize..y * row as usize + w as usize * 4]);
        }
        Ok(out)
    }
}

/// Sub-rect upload parameters for copying dirty glyph texels from [`Atlas::rgba`] to the GPU texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AtlasUpload {
    origin: [u32; 2],
    extent: [u32; 2],
    offset: usize,
    end: usize,
    bytes_per_row: u32,
}

impl AtlasUpload {
    /// Exact RGBA8 texel bytes written into the destination sub-rect (`width * height * 4`).
    #[cfg(test)]
    fn texel_bytes(&self) -> usize {
        self.extent[0] as usize * self.extent[1] as usize * 4
    }
}

/// Computes the `queue.write_texture` source slice and layout for `rect = [x, y, w, h]` within `atlas`.
fn atlas_upload_rect(atlas: &Atlas, rect: [u32; 4]) -> Option<AtlasUpload> {
    let [x, y, w, h] = rect;
    if w == 0 || h == 0 || x.saturating_add(w) > atlas.w || y.saturating_add(h) > atlas.h {
        return None;
    }
    let pitch = atlas.w as usize * 4;
    let offset = (y as usize * atlas.w as usize + x as usize) * 4;
    let end = offset + (h as usize - 1) * pitch + w as usize * 4;
    if end > atlas.rgba.len() {
        return None;
    }
    Some(AtlasUpload { origin: [x, y], extent: [w, h], offset, end, bytes_per_row: atlas.w * 4 })
}

/// Plans the incremental sub-rect (or initial/fallback) upload needed to sync `last_uploaded_version` to `atlas`.
fn atlas_upload_plan(atlas: &Atlas, last_uploaded_version: u64) -> Option<AtlasUpload> {
    let rect = atlas.dirty_rect_since(last_uploaded_version)?;
    atlas_upload_rect(atlas, rect)
}

fn write_atlas_upload(queue: &wgpu::Queue, tex: &wgpu::Texture, atlas: &Atlas, plan: AtlasUpload) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d { x: plan.origin[0], y: plan.origin[1], z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        &atlas.rgba[plan.offset..plan.end],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(plan.bytes_per_row),
            rows_per_image: Some(plan.extent[1]),
        },
        wgpu::Extent3d { width: plan.extent[0], height: plan.extent[1], depth_or_array_layers: 1 },
    );
}

#[allow(clippy::too_many_arguments)]
fn make_texture(device: &wgpu::Device, queue: &wgpu::Queue, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, w: u32, h: u32, rgba: &[u8], keep: Option<Arc<crate::assets::Sheet>>) -> Texture {
    let t = new_texture(device, layout, sampler, w, h, keep);
    queue.write_texture(t._tex.as_image_copy(), rgba, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) }, wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 });
    t
}

/// perfb PF4: a sprite texture and its bind group, contents not yet written (zero until written: wgpu
/// initialises unwritten texels before they are read).
fn new_texture(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, w: u32, h: u32, keep: Option<Arc<crate::assets::Sheet>>) -> Texture {
    let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    let tex = device.create_texture(&wgpu::TextureDescriptor { label: Some("ui sprite"), size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] });
    let view = tex.create_view(&Default::default());
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ui sprite"),
        layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) }],
    });
    Texture { _tex: tex, bind, size: [w as f32, h as f32], grid: None, _keep: keep }
}

/// A source rect in strip coordinates -> the same rect in the grid-packed texture.
fn grid_src(mut src: [f32; 4], (stride, fw, cols, fh): (f32, f32, u32, f32)) -> [f32; 4] {
    let f = ((src[0] + 0.01) / stride).floor().max(0.) as u32;
    src[0] = src[0] - f as f32 * stride + (f % cols) as f32 * fw;
    src[1] += (f / cols) as f32 * fh;
    src
}

/// perfb PF4: per frame of a grid-packed sheet, the byte range of `s.rgba` its rows span (first row start to
/// last row end, rows `s.strip_w * 4` bytes apart, `s.frame_w * 4` bytes each) and the origin of its grid cell.
/// Panics like the former CPU repack when a frame lies outside the strip.
fn grid_cells(s: &crate::assets::Sheet, cols: u32) -> impl Iterator<Item = (std::ops::Range<usize>, u32, u32)> + '_ {
    let pitch = s.strip_w as usize * 4;
    (0..s.frames).map(move |f| {
        let r = s.frame_rect(f);
        assert!(r[0] + r[2] <= s.strip_w && r[2] == s.frame_w && r[3] == s.h, "{}: frame {f} lies outside the strip", s.name);
        let start = (r[1] as usize * s.strip_w as usize + r[0] as usize) * 4;
        let end = start + (r[3] as usize - 1) * pitch + r[2] as usize * 4;
        (start..end, (f % cols) * s.frame_w, (f / cols) * s.h)
    })
}

/// Columns of a grid that holds every frame of `s` within `max_dim` (None: it cannot fit).
fn grid_of(s: &crate::assets::Sheet, max_dim: u32) -> Option<u32> {
    if !s.frame_rects.is_empty() || s.frame_w == 0 || s.frame_w > max_dim || s.h == 0 || s.h > max_dim || s.frames == 0 {
        return None;
    }
    let cols = (max_dim / s.frame_w).min(s.frames);
    (s.frames.div_ceil(cols) * s.h <= max_dim).then_some(cols)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::Sheet;

    #[test]
    fn wide_strips_are_packed_into_a_grid_of_whole_frames() {
        // logoanimation-like: 16 frames of 989 x 328 = 15824 px strip > 8192
        let s = Sheet::solid("wide", 989, 328, 16, [1, 2, 3, 4]);
        let cols = grid_of(&s, 8192).expect("fits as a grid");
        assert_eq!(cols, 8);
        assert!(s.frames.div_ceil(cols) * s.h <= 8192);
        let g = (s.stride as f32, s.frame_w as f32, cols, s.h as f32);
        // frame 9, a part 10 px into it -> column 1, row 1
        let r = s.frame_rect(9);
        let src = grid_src([r[0] as f32 + 10., 5., 20., 30.], g);
        assert_eq!(src, [989. + 10., 328. + 5., 20., 30.]);
        // frame 0 unchanged
        assert_eq!(grid_src([0., 0., 989., 328.], g), [0., 0., 989., 328.]);
        // a frame taller than the limit cannot be packed
        assert!(grid_of(&Sheet::solid("tall", 10, 9000, 2, [0; 4]), 8192).is_none());
    }

    /// perfb PF4: the per-frame writes (`grid_cells` ranges at the strip pitch into a texture that starts at
    /// zero) give the same texels as the former zero-filled CPU grid repack, including the unused cells and a
    /// strip with gaps between frames (stride > frame width, as logoanimation's 586 / 584).
    #[test]
    fn per_frame_grid_writes_match_the_former_cpu_repack() {
        let (frame_w, h, frames, stride) = (7u32, 5u32, 11u32, 9u32);
        let strip_w = stride * frames;
        let rgba: Vec<u8> = (0..strip_w * h * 4).map(|i| (i.wrapping_mul(2654435761) >> 7) as u8).collect();
        let s = Sheet { name: "gappy".into(), frame_w, h, frames, stride, strip_w, rgba, frame_rects: Vec::new() };
        let cols = 4; // 3 rows, one unused cell
        let (gw, gh) = (cols * frame_w, frames.div_ceil(cols) * h);
        // the former repack (verbatim)
        let mut former = vec![0u8; (gw * gh * 4) as usize];
        for f in 0..s.frames {
            let r = s.frame_rect(f);
            let (cx, cy) = ((f % cols) * s.frame_w, (f / cols) * s.h);
            for y in 0..r[3] {
                let so = (((r[1] + y) * s.strip_w + r[0]) * 4) as usize;
                let d = (((cy + y) * gw + cx) * 4) as usize;
                former[d..d + (r[2] * 4) as usize].copy_from_slice(&s.rgba[so..so + (r[2] * 4) as usize]);
            }
        }
        // the writes as wgpu's write_texture reads them (rows `bytes_per_row` apart, `width * 4` bytes each)
        let mut written = vec![0u8; former.len()];
        let pitch = (s.strip_w * 4) as usize;
        let mut writes = 0;
        for (src, cx, cy) in grid_cells(&s, cols) {
            let data = &s.rgba[src];
            assert_eq!(data.len(), (s.h as usize - 1) * pitch + s.frame_w as usize * 4, "exactly the bytes write_texture requires");
            for y in 0..s.h as usize {
                let d = ((cy as usize + y) * gw as usize + cx as usize) * 4;
                written[d..d + s.frame_w as usize * 4].copy_from_slice(&data[y * pitch..y * pitch + s.frame_w as usize * 4]);
            }
            writes += 1;
        }
        assert_eq!(writes, frames);
        assert_eq!(written, former);
        // logoanimation itself: 14 columns x 2 rows, every frame's range inside the strip
        let logo = Sheet::solid("logo", 584, 328, 27, [1, 2, 3, 4]);
        let logo = Sheet { stride: 586, strip_w: 586 * 27, rgba: vec![0; (586 * 27 * 328 * 4) as usize], ..logo };
        let cols = grid_of(&logo, 8192).unwrap();
        assert_eq!((cols, logo.frames.div_ceil(cols)), (14, 2));
        assert!(grid_cells(&logo, cols).all(|(r, cx, cy)| r.end <= logo.rgba.len() && cx + 584 <= 14 * 584 && cy + 328 <= 2 * 328));
    }

    fn apply_upload(dst: &mut [u8], atlas: &Atlas, plan: AtlasUpload) {
        let data = &atlas.rgba[plan.offset..plan.end];
        let pitch = plan.bytes_per_row as usize;
        let row_bytes = plan.extent[0] as usize * 4;
        assert_eq!(data.len(), (plan.extent[1] as usize - 1) * pitch + row_bytes);
        for row in 0..plan.extent[1] as usize {
            let src_start = row * pitch;
            let dst_start = ((plan.origin[1] as usize + row) * atlas.w as usize + plan.origin[0] as usize) * 4;
            dst[dst_start..dst_start + row_bytes].copy_from_slice(&data[src_start..src_start + row_bytes]);
        }
    }

    #[test]
    fn atlas_sub_rect_uploads_match_full_atlas_across_multiple_renderers() {
        let mut atlas = Atlas::new();
        let full_bytes = (atlas.w as usize) * (atlas.h as usize) * 4;

        // Seed one glyph before initial bootstrap
        let g0 = atlas.alloc_and_fill_for_test(16, 20, [255, 255, 255, 190]).unwrap();
        assert_eq!(g0, [1, 1, 16, 20]);

        // Renderer A bootstraps from version 0 into a zero-initialized GPU texture
        let mut tex_a = vec![0u8; full_bytes];
        let init_a = atlas_upload_plan(&atlas, 0).expect("initial bootstrap upload");
        assert_eq!(init_a.origin, [0, 0]);
        assert_eq!(init_a.extent, [atlas.w, 21]);
        assert_eq!(init_a.offset, 0);
        assert_eq!(init_a.bytes_per_row, atlas.w * 4);
        apply_upload(&mut tex_a, &atlas, init_a);
        assert_eq!(tex_a, atlas.rgba);
        let mut ver_a = atlas.version;
        assert_eq!(atlas_upload_plan(&atlas, ver_a), None);

        // Renderer B also bootstraps at the same point
        let mut tex_b = vec![0u8; full_bytes];
        let init_b = atlas_upload_plan(&atlas, 0).expect("renderer B bootstrap");
        apply_upload(&mut tex_b, &atlas, init_b);
        assert_eq!(tex_b, atlas.rgba);
        let mut ver_b = atlas.version;

        // Add glyph 1: Renderer A uploads only the tight sub-rect
        let g1 = atlas.alloc_and_fill_for_test(14, 18, [255, 255, 255, 230]).unwrap();
        assert_eq!(g1, [18, 1, 14, 18]);
        let plan_a1 = atlas_upload_plan(&atlas, ver_a).expect("renderer A incremental");
        assert_eq!(plan_a1.origin, [18, 1]);
        assert_eq!(plan_a1.extent, [14, 18]);
        assert_eq!(plan_a1.offset, ((atlas.w + 18) * 4) as usize);
        assert_eq!(plan_a1.bytes_per_row, atlas.w * 4);
        assert_eq!(plan_a1.texel_bytes(), 14 * 18 * 4);
        assert!(plan_a1.texel_bytes() * 1000 < full_bytes);
        apply_upload(&mut tex_a, &atlas, plan_a1);
        assert_eq!(tex_a, atlas.rgba);
        ver_a = atlas.version;

        // Add glyph 2 after filling to the right edge so it wraps onto row 2
        let g2 = atlas.alloc_and_fill_for_test(2020, 12, [255, 255, 255, 120]).unwrap();
        assert_eq!(g2[1], 22);
        let plan_a2 = atlas_upload_plan(&atlas, ver_a).expect("renderer A row 2");
        assert_eq!(plan_a2.origin, [g2[0], g2[1]]);
        assert_eq!(plan_a2.extent, [g2[2], g2[3]]);
        apply_upload(&mut tex_a, &atlas, plan_a2);
        assert_eq!(tex_a, atlas.rgba);
        ver_a = atlas.version;

        // Renderer B catches up over both g1 and g2 in one union sub-rect upload
        let plan_b = atlas_upload_plan(&atlas, ver_b).expect("renderer B union");
        assert_eq!(plan_b.origin, [1, 1]);
        assert_eq!(plan_b.extent, [2020, 33]);
        assert!(plan_b.texel_bytes() < full_bytes / 40);
        apply_upload(&mut tex_b, &atlas, plan_b);
        assert_eq!(tex_b, atlas.rgba);
        ver_b = atlas.version;
        assert_eq!(atlas_upload_plan(&atlas, ver_a), None);
        assert_eq!(atlas_upload_plan(&atlas, ver_b), None);

        // Switching to a different Atlas instance does a clean full-atlas upload that clears stale texels
        let mut atlas2 = Atlas::new();
        assert_ne!(atlas.id(), atlas2.id());
        atlas2.alloc_and_fill_for_test(10, 10, [255, 255, 255, 77]).unwrap();
        let full_plan = atlas_upload_rect(&atlas2, [0, 0, atlas2.w, atlas2.h]).expect("full upload");
        assert_eq!(full_plan.origin, [0, 0]);
        assert_eq!(full_plan.extent, [atlas2.w, atlas2.h]);
        assert_eq!(full_plan.offset, 0);
        assert_eq!(full_plan.texel_bytes(), full_bytes);
        apply_upload(&mut tex_a, &atlas2, full_plan);
        assert_eq!(tex_a, atlas2.rgba);
    }
}
