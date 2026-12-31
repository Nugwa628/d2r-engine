//! Original grass visibility and lighting draws for one streamed window (owner 881).
//!
//! Programs are the compiler's linked pairs for the original VS b39b1faa with the visibility PS
//! e76a442e and the lighting PS 332a05da, prepared with the source `triangle-strip` topology
//! (compiler 122d949d) and pinned by SHA-256. Visibility uses a two-sided
//! strip with strict Greater depth writes. It stores a record ID and blade UV.
//! Full-screen lighting selects the winning record's biome and uses the same
//! terrain layer in that biome's atlas. Single-biome replay mode instead
//! repeats the indirect draw with Equal depth and depth writes disabled.
//!
//! Carriers (documented, not math changes): typed-NULL views are shared zero texels (root-accepted:
//! D3D reads of a null SRV return 0). A comparison sampler whose only textures are typed NULL uses
//! compare `Never`, which returns 0 exactly like a D3D comparison sample of a null SRV. Samplers are
//! the diagnostic Bank45 host policy; the native sampler table is unresolved.
use crate::map_grass::{admit_strip, Dxbc, REFERENCE_HOST_INDIRECT};
use crate::map_grass_placement::WindowPlacement;
use std::num::NonZeroU64;

#[cfg(test)]
mod atlas_tests;

pub type Result<T> = std::result::Result<T, String>;

/// `prepare_graphics_pair` WGSL payloads (compiler 122d949d, adapter d2r-iridia865d-r3r4-v1-precision32).
pub const VIS_VS_SHA256: &str = "44198ec2ffc8f66ea15b5eec6f10f80284b0f79da5d14b17ed8e804f5d515584";
pub const VIS_FS_SHA256: &str = "2d0426e07b27a982577f1ba271e380359db273313ce54a5f0e366684ecaab31e";
pub const LIT_VS_SHA256: &str = "1f4cf4dae82da1cb5fce82efd0190e4be5860c713c68c1971eba96cd7cc6a1dc";
pub const LIT_FS_SHA256: &str = "c63818b6503727d8f40f773506d553c03742120fd41d9d74f73c1a5f1c7886ed";
pub const BANK_BYTES: u64 = 28 * 1536;
/// Lighting PS CB registers and their source roots (PS register n -> root 14+n; 2 and 4 replaced).
pub const LIT_BANK_CBS: [(u32, u64); 5] = [(0, 14), (1, 15), (3, 17), (6, 20), (10, 24)];
pub use crate::map_grass::LIGHT_GRID_BYTES;
/// Lighting PS comparison samplers and the only textures they sample (shader 332a05da).
pub const COMPARISON_USES: [(u32, &[u32]); 2] = [(70, &[39, 40]), (71, &[33])];

/// The shared directional shadow array (t39, `map_shadows::ShadowTargets`) and
/// the original s6 comparison sampler (the same object the terrain receiver binds), for the grass
/// lighting PS. With it bound, the PS takes its own CB10[33].w branch: the slice-1 (character view)
/// shadow at strength CB10[49].x (characterShadowDarkness), as the game's grass does.
#[derive(Clone)]
pub struct ShadowReceiver {
    pub array: wgpu::TextureView,
    pub s6: wgpu::Sampler,
}
/// Lighting-PS slots sampled through s6 only inside the spot-light loop, for a record whose shadow
/// slot is in 0..4 (shader 332a05da). The shared `map_lights` grid holds no spot
/// records (map presets carry no SpotLight component), so a typed-NULL t40 next to a bound t39 is
/// never read; the rule below allows exactly this slot and no other.
pub const SPOT_SHADOW_SLOTS: [u32; 1] = [40];
/// s6 users that may stay typed NULL while t39 is bound to the real shadow array.
pub fn receiver_nulls_allowed(null_slots: &[u32]) -> Result<()> {
    let (_, uses) = COMPARISON_USES[0];
    match uses.iter().find(|s| null_slots.contains(s) && !SPOT_SHADOW_SLOTS.contains(s)) {
        Some(s) => Err(format!("t{s} is typed NULL next to the bound shadow array (only the spot slots may be)")),
        None => Ok(()),
    }
}

fn hex(s: &str) -> [u8; 32] { std::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()) }
fn sha(b: &[u8]) -> [u8; 32] { use sha2::Digest; sha2::Sha256::digest(b).into() }

pub struct GrassPrograms { vis_vs: String, vis_fs: String, lit_vs: String, lit_fs: String }
impl GrassPrograms {
    pub fn from_compiler_wgsl(vis_vs: String, vis_fs: String, lit_vs: String, lit_fs: String) -> Result<Self> {
        for (t, h) in [(&vis_vs, VIS_VS_SHA256), (&vis_fs, VIS_FS_SHA256), (&lit_vs, LIT_VS_SHA256), (&lit_fs, LIT_FS_SHA256)] {
            if sha(t.as_bytes()) != hex(h) { return Err("grass pair payload differs from the pinned compiler output".into()); }
        }
        Ok(Self { vis_vs, vis_fs, lit_vs, lit_fs })
    }
}

/// Texture kinds of the lighting PS base/null slots (from the linked WGSL declarations).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind { FloatArray, DepthCube, FloatCube, Float2d, DepthArray, Float3d }
pub fn lighting_slot_kind(slot: u32) -> Option<SlotKind> {
    Some(match slot { 30..=32 => SlotKind::FloatArray, 33 => SlotKind::DepthCube, 34 => SlotKind::FloatCube, 37 => SlotKind::Float2d, 39 | 40 => SlotKind::DepthArray, 45..=48 => SlotKind::Float3d, _ => return None })
}
pub const LIT_BASE_SLOTS: [u32; 12] = [30, 31, 32, 33, 34, 37, 39, 40, 45, 46, 47, 48];

fn view_dim(k: SlotKind) -> wgpu::TextureViewDimension {
    use wgpu::TextureViewDimension as D;
    match k { SlotKind::FloatArray | SlotKind::DepthArray => D::D2Array, SlotKind::DepthCube | SlotKind::FloatCube => D::Cube, SlotKind::Float2d => D::D2, SlotKind::Float3d => D::D3 }
}
fn sample_type(k: SlotKind) -> wgpu::TextureSampleType {
    match k { SlotKind::DepthCube | SlotKind::DepthArray => wgpu::TextureSampleType::Depth, _ => wgpu::TextureSampleType::Float { filterable: true } }
}

/// Comparison sampler compare function: `Never` only when every texture it samples is typed NULL.
pub fn comparison_function(binding: u32, null_slots: &[u32]) -> Result<wgpu::CompareFunction> {
    let (_, uses) = COMPARISON_USES.iter().find(|(b, _)| *b == binding).ok_or("unknown comparison sampler")?;
    let nulls = uses.iter().filter(|s| null_slots.contains(s)).count();
    if nulls == uses.len() { Ok(wgpu::CompareFunction::Never) } else if nulls == 0 { Ok(wgpu::CompareFunction::LessEqual) } else { Err("comparison sampler mixes typed-NULL and bound textures; no carrier".into()) }
}

/// Shared immutable zero texels, one per kind (wgpu zero-initializes new textures).
struct Carriers { views: Vec<(SlotKind, wgpu::TextureView)>, _textures: Vec<wgpu::Texture> }
impl Carriers {
    fn new(device: &wgpu::Device) -> Self {
        use wgpu::*;
        let mut views = vec![];
        let mut textures = vec![];
        for k in [SlotKind::FloatArray, SlotKind::DepthCube, SlotKind::FloatCube, SlotKind::Float2d, SlotKind::DepthArray, SlotKind::Float3d] {
            let depth = matches!(k, SlotKind::DepthCube | SlotKind::DepthArray);
            let layers = if matches!(k, SlotKind::DepthCube | SlotKind::FloatCube) { 6 } else { 1 };
            let t = device.create_texture(&TextureDescriptor { label: Some("grass typed-NULL zero texel"), size: Extent3d { width: 1, height: 1, depth_or_array_layers: layers }, mip_level_count: 1, sample_count: 1, dimension: if k == SlotKind::Float3d { TextureDimension::D3 } else { TextureDimension::D2 }, format: if depth { TextureFormat::Depth32Float } else { TextureFormat::Rgba32Float }, usage: TextureUsages::TEXTURE_BINDING, texture_binding_view_dimension: None, view_formats: &[] });
            views.push((k, t.create_view(&TextureViewDescriptor { dimension: Some(view_dim(k)), ..Default::default() })));
            textures.push(t);
        }
        Self { views, _textures: textures }
    }
    fn view(&self, k: SlotKind) -> &wgpu::TextureView { &self.views.iter().find(|(x, _)| *x == k).unwrap().1 }
}

/// perf sprint (2026-11-22): how the original lighting program reaches its pixels.
/// STATIC: `ps_grass_lighting_p` takes SV_Position + TEXCOORD0.xy + TEXCOORD1.zw, exactly the output
/// of the original `vs_fullscreen_v`; it loads the blade ID (t10) and UV (t11) at the pixel and
/// discards when the record's biome word differs from CB2[0].x. So the original lights the grass
/// with a full-screen draw. The original draw's pixel rejection state is UNRESOLVED.
/// The full-screen modes use host mechanisms to select the same pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LitMode {
    /// Every blade again at depth EQUAL (the host pass adapter since 881).
    Replay,
    /// One full-screen triangle; the ID target is cleared to a reserved record whose biome word
    /// never matches, so the program's own discard rejects the pixels without grass.
    Full,
    /// As `Full`, behind a HOST depth mask of the pixels that hold a blade ID (early depth test).
    Mask,
}

/// `D2R_GRASS_LIT=replay|full|mask`. Default `mask` (GPU result t7mask / t7xmask, 2026-11-22: the grass draw
/// costs 1.14 ms against 1.73 ms for the replay at camp centre, native 4K); `replay` = the former form.
/// The full-screen lighting path's visibility pass loads the grass uv target instead of
/// clearing it. Source (cleanup, STATIC; Frame time wiki): the original's visibility pass clears the id
/// target to 0 and LOADS the uv target. The lighting program reads the uv only at pixels the mask lets through (ids
/// are cleared to the reserved record every frame, so only pixels a blade wrote this frame, where the visibility
/// program wrote the uv as well). Default on; `D2R_GRASS_UV_LOAD=0` clears (former); in-run A/B name `gruv`.
pub fn grass_uv_load() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_GRASS_UV_LOAD").map_or(true, |v| v.trim() != "0")) && !AB_UV.load(std::sync::atomic::Ordering::Relaxed)
}
static AB_UV: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The in-run A/B off block of `gruv` (timing only).
pub fn set_ab(off: bool) {
    AB_UV.store(off, std::sync::atomic::Ordering::Relaxed);
}
pub fn lit_mode() -> LitMode {
    static M: std::sync::OnceLock<LitMode> = std::sync::OnceLock::new();
    *M.get_or_init(|| {
        let m = match std::env::var("D2R_GRASS_LIT").as_deref() {
            Ok("full") => LitMode::Full,
            Ok("replay") => LitMode::Replay,
            _ => LitMode::Mask,
        };
        println!("grass LIT {m:?} (lighting pass form; D2R_GRASS_LIT=replay|full|mask)");
        m
    })
}

/// HOST full-screen triangle for the lighting program (locations 0 / 1 = the unused TEXCOORD pair).
const FULL_VS_WGSL: &str = "struct V { @invariant @builtin(position) p: vec4<f32>, @location(0) a: vec2<f32>, @location(1) b: vec2<f32> }
@vertex fn main(@builtin(vertex_index) i: u32) -> V {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return V(vec4<f32>(uv * 2.0 - 1.0, 1.0, 1.0), uv, uv);
}";
/// HOST mask: keeps depth 1 where the ID target holds a blade (below the reserved record).
const MASK_FS_WGSL: &str = "@group(0) @binding(0) var ids: texture_2d<u32>;
@group(0) @binding(1) var<uniform> s: vec4<u32>;
@fragment fn main(@builtin(position) p: vec4<f32>) { if (textureLoad(ids, vec2<i32>(p.xy), 0).x >= s.x) { discard; } }";
const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth16Unorm;

struct Full { lit: wgpu::RenderPipeline, mask: Option<(wgpu::RenderPipeline, wgpu::BindGroupLayout, wgpu::Buffer)> }

pub struct GrassDraw { full: Option<Full>, vis: wgpu::RenderPipeline, lit: wgpu::RenderPipeline, vis_layouts: [wgpu::BindGroupLayout; 4], lit_layouts: [wgpu::BindGroupLayout; 4], carriers: Carriers, linear: Vec<(u32, wgpu::Sampler)>, light_grid: Vec<(u32, wgpu::Buffer)>, biome: wgpu::Buffer, draw_base: wgpu::Buffer }

fn ubo(binding: u32, bytes: u64, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry { wgpu::BindGroupLayoutEntry { binding, visibility: vis, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: NonZeroU64::new(bytes) }, count: None } }
fn sbo(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry { wgpu::BindGroupLayoutEntry { binding, visibility: vis, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None }, count: None } }
fn tex(binding: u32, sample_type: wgpu::TextureSampleType, view_dimension: wgpu::TextureViewDimension) -> wgpu::BindGroupLayoutEntry { wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type, view_dimension, multisampled: false }, count: None } }
fn smp(binding: u32, ty: wgpu::SamplerBindingType) -> wgpu::BindGroupLayoutEntry { wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(ty), count: None } }

/// Bank45 diagnostic host samplers (848): linear, s0 wrap, others clamp, maxLOD FLT_MAX.
fn host_sampler(device: &wgpu::Device, register: u32, compare: Option<wgpu::CompareFunction>) -> wgpu::Sampler {
    let mode = if register == 0 { wgpu::AddressMode::Repeat } else { wgpu::AddressMode::ClampToEdge };
    device.create_sampler(&wgpu::SamplerDescriptor { label: Some("grass Bank45 host sampler"), address_mode_u: mode, address_mode_v: mode, address_mode_w: mode, mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, mipmap_filter: if compare.is_some() { wgpu::MipmapFilterMode::Nearest } else { wgpu::MipmapFilterMode::Linear }, lod_min_clamp: 0.0, lod_max_clamp: f32::MAX, compare, anisotropy_clamp: 1, border_color: None })
}

impl GrassDraw {
    /// Registers of the non-comparison samplers the grass stages declare (bindings 64 + register).
    pub const LINEAR_REGISTERS: [u32; 4] = [0, 1, 3, 4];
    /// 922: replaces the Bank45 diagnostic host samplers with the given descriptors
    /// (the original global sampler table, see `map_environment::original_sampler_table`).
    /// Every register in [`Self::LINEAR_REGISTERS`] must be supplied exactly once; comparison
    /// samplers (s6/s7, typed-NULL users) are unchanged. Call before binding windows.
    /// 922: writes one frame's packed t4/t5/t8 light payloads (the host's shared 886
    /// `map_lights` grid, same layout and sizes as the terrain domain's) into the grass
    /// lighting buffers, replacing the empty grid. The original lighting PS loops over the
    /// unit records (`t4 >> 24`) and the ordinary lights (`t4 & 63`) of that grid.
    /// The t4 / t5 / t8 buffers `write_light_grid` fills, for the tiled writer.
    pub fn light_buffers(&self) -> [&wgpu::Buffer; 3] {
        std::array::from_fn(|i| &self.light_grid[i].1)
    }
    /// Replaces the grass lighting buffers with the scene's shared `(t4, t5, t8)` buffers before window bind.
    pub fn use_light_buffers(&mut self, buffers: [wgpu::Buffer; 3]) -> Result<()> {
        for ((_, min), buf) in LIGHT_GRID_BYTES.iter().zip(&buffers) {
            if buf.size() < *min || !buf.usage().contains(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST) {
                return Err("shared light buffer does not satisfy grass lighting requirements".into());
            }
        }
        for (slot, buf) in self.light_grid.iter_mut().zip(buffers) {
            slot.1 = buf;
        }
        Ok(())
    }
    pub fn write_light_grid(&self, queue: &wgpu::Queue, count: &[u8], grid: &[u8], data: &[u8]) -> Result<()> {
        for ((b, buf), bytes) in self.light_grid.iter().zip([count, grid, data]) {
            if bytes.len() as u64 > buf.size() || bytes.len() % 4 != 0 {
                return Err(format!("grass light payload for binding {b} does not fit").into());
            }
            if !bytes.is_empty() {
                crate::frame_upload::write(queue, buf, 0, bytes);
            }
        }
        Ok(())
    }
    pub fn use_samplers(&mut self, device: &wgpu::Device, descs: &[(u32, wgpu::SamplerDescriptor<'static>)]) -> Result<()> {
        if descs.len() != Self::LINEAR_REGISTERS.len() || Self::LINEAR_REGISTERS.iter().any(|r| descs.iter().filter(|(x, _)| x == r).count() != 1) || descs.iter().any(|(_, d)| d.compare.is_some()) {
            return Err("grass sampler override: registers 0, 1, 3, 4 once each, non-comparison".into());
        }
        self.linear = descs.iter().map(|(r, d)| (64 + r, device.create_sampler(d))).collect();
        Ok(())
    }
    /// `vs`/`vis_ps`/`lit_ps` are the authenticated original stages; the strip state is derived
    /// from them by [`admit_strip`] rather than restated here.
    pub fn new(device: &wgpu::Device, p: &GrassPrograms, vs: &Dxbc, vis_ps: &Dxbc, lit_ps: &Dxbc) -> Result<Self> {
        use wgpu::*;
        let strip = admit_strip(vs, &[vis_ps, lit_ps], REFERENCE_HOST_INDIRECT)?;
        let (v, f) = (ShaderStages::VERTEX, ShaderStages::FRAGMENT);
        let g0 = [ubo(3, 1536, v), ubo(4, 256, v)];
        let g1 = [ubo(0, 16, v), sbo(4, v)];
        let vis_g2 = [ubo(4, 56336, f)];
        let vis_g3 = [tex(10, TextureSampleType::Float { filterable: true }, TextureViewDimension::D2Array), smp(65, SamplerBindingType::Filtering)];
        let mut lit_g2: Vec<_> = LIT_BANK_CBS.iter().map(|(r, _)| ubo(*r, 1536, f)).collect();
        lit_g2.extend([ubo(2, 256, f), ubo(4, 56336, f), sbo(27, f)]);
        lit_g2.extend(LIGHT_GRID_BYTES.iter().map(|(b, _)| sbo(*b, f)));
        let mut lit_g3 = vec![tex(10, TextureSampleType::Uint, TextureViewDimension::D2), tex(11, TextureSampleType::Float { filterable: true }, TextureViewDimension::D2), tex(12, TextureSampleType::Float { filterable: true }, TextureViewDimension::D2Array)];
        lit_g3.extend(LIT_BASE_SLOTS.iter().map(|s| { let k = lighting_slot_kind(*s).unwrap(); tex(*s, sample_type(k), view_dim(k)) }));
        lit_g3.extend([64, 65, 67, 68].map(|b| smp(b, SamplerBindingType::Filtering)));
        lit_g3.extend([70, 71].map(|b| smp(b, SamplerBindingType::Comparison)));
        let mk = |e: &[BindGroupLayoutEntry]| device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some("grass draw"), entries: e });
        let vis_layouts = [mk(&g0), mk(&g1), mk(&vis_g2), mk(&vis_g3)];
        let lit_layouts = [mk(&g0), mk(&g1), mk(&lit_g2), mk(&lit_g3)];
        let module = |label, text: &str| crate::shader_checks::module(&device, ShaderModuleDescriptor { label: Some(label), source: ShaderSource::Wgsl(text.into()) });
        let pipeline = |label, layouts: &[BindGroupLayout; 4], vs: &ShaderModule, fs: &ShaderModule, targets: &[Option<ColorTargetState>], depth: DepthStencilState| {
            let pl = device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1]), Some(&layouts[2]), Some(&layouts[3])], immediate_size: 0 });
            device.create_render_pipeline(&RenderPipelineDescriptor { label: Some(label), layout: Some(&pl), vertex: VertexState { module: vs, entry_point: Some("main"), compilation_options: Default::default(), buffers: &[] }, primitive: strip.primitive, depth_stencil: Some(depth), multisample: MultisampleState::default(), fragment: Some(FragmentState { module: fs, entry_point: Some("main"), compilation_options: Default::default(), targets }), multiview_mask: None, cache: None })
        };
        let target = |format| Some(ColorTargetState { format, blend: None, write_mask: ColorWrites::ALL });
        let vis = pipeline("grass original visibility", &vis_layouts, &crate::shader_checks::depth_vertex_wgsl(device, "grass VS b39b1faa (visibility link)", &p.vis_vs)?, &module("grass PS e76a442e", &p.vis_fs), &[target(TextureFormat::R32Uint), target(crate::formats::grass_uv_format())],
            // 878d + drharro: reversed-Z visibility pass uses strict Greater (clear 0) so
            // non-deterministic `imm_atomic_iadd` blade append order never flickers equal-depth overlapping blades;
            // the lighting pass keeps Equal against the winning visibility depth.
            DepthStencilState { format: crate::map_terrain::scene_depth_format() /* depth24 */, depth_write_enabled: Some(true), depth_compare: Some(CompareFunction::Greater), stencil: Default::default(), bias: Default::default() });
        let lit = pipeline("grass original lighting", &lit_layouts, &crate::shader_checks::depth_vertex_wgsl(device, "grass VS b39b1faa (lighting link)", &p.lit_vs)?, &module("grass PS 332a05da", &p.lit_fs), &[target(crate::formats::hdr_format()), crate::formats::grass_normal_target().then(|| target(TextureFormat::Rgba16Float).unwrap())],
            DepthStencilState { format: crate::map_terrain::scene_depth_format() /* depth24 */, depth_write_enabled: Some(false), depth_compare: Some(CompareFunction::Equal), stencil: Default::default(), bias: Default::default() });
        // perf sprint: the full-screen lighting forms (made only for the chosen mode).
        let mode = lit_mode();
        let full = (mode != LitMode::Replay).then(|| {
            let fvs = device.create_shader_module(ShaderModuleDescriptor { label: Some("grass HOST full-screen triangle"), source: ShaderSource::Wgsl(FULL_VS_WGSL.into()) });
            let masked = mode == LitMode::Mask;
            let pl = device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some("grass full-screen lighting"), bind_group_layouts: &[Some(&lit_layouts[0]), Some(&lit_layouts[1]), Some(&lit_layouts[2]), Some(&lit_layouts[3])], immediate_size: 0 });
            let lit_fs = module("grass PS 332a05da (full-screen)", &p.lit_fs);
            let lit = device.create_render_pipeline(&RenderPipelineDescriptor { label: Some("grass original lighting, full-screen"), layout: Some(&pl), vertex: VertexState { module: &fvs, entry_point: Some("main"), compilation_options: Default::default(), buffers: &[] }, primitive: PrimitiveState::default(),
                depth_stencil: masked.then(|| DepthStencilState { format: MASK_FORMAT, depth_write_enabled: Some(false), depth_compare: Some(CompareFunction::Equal), stencil: Default::default(), bias: Default::default() }),
                multisample: MultisampleState::default(), fragment: Some(FragmentState { module: &lit_fs, entry_point: Some("main"), compilation_options: Default::default(), targets: &[target(crate::formats::hdr_format()), crate::formats::grass_normal_target().then(|| target(TextureFormat::Rgba16Float).unwrap())] }), multiview_mask: None, cache: None });
            let mask = masked.then(|| {
                let l = device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some("grass mask"), entries: &[tex(0, TextureSampleType::Uint, TextureViewDimension::D2), ubo(1, 16, ShaderStages::FRAGMENT)] });
                let mpl = device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some("grass mask"), bind_group_layouts: &[Some(&l)], immediate_size: 0 });
                let mfs = device.create_shader_module(ShaderModuleDescriptor { label: Some("grass HOST ID mask"), source: ShaderSource::Wgsl(MASK_FS_WGSL.into()) });
                let mp = device.create_render_pipeline(&RenderPipelineDescriptor { label: Some("grass HOST ID mask"), layout: Some(&mpl), vertex: VertexState { module: &fvs, entry_point: Some("main"), compilation_options: Default::default(), buffers: &[] }, primitive: PrimitiveState::default(),
                    depth_stencil: Some(DepthStencilState { format: MASK_FORMAT, depth_write_enabled: Some(true), depth_compare: Some(CompareFunction::Always), stencil: Default::default(), bias: Default::default() }),
                    multisample: MultisampleState::default(), fragment: Some(FragmentState { module: &mfs, entry_point: Some("main"), compilation_options: Default::default(), targets: &[] }), multiview_mask: None, cache: None });
                (mp, l, device.create_buffer(&BufferDescriptor { label: Some("grass reserved record index"), size: 16, usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST, mapped_at_creation: false }))
            });
            Full { lit, mask }
        });
        let linear = [0u32, 1, 3, 4].iter().map(|r| (64 + r, host_sampler(device, *r, None))).collect();
        let zeros = |label, size| device.create_buffer(&BufferDescriptor { label: Some(label), size, usage: BufferUsages::STORAGE | BufferUsages::UNIFORM, mapped_at_creation: false });
        // 922: COPY_DST so the host can write the shared light grid (write_light_grid); zero until then.
        let light_grid = LIGHT_GRID_BYTES.iter().map(|(b, n)| (*b, device.create_buffer(&BufferDescriptor { label: Some("grass light grid"), size: *n, usage: BufferUsages::STORAGE | BufferUsages::UNIFORM | BufferUsages::COPY_DST, mapped_at_creation: false }))).collect();
        Ok(Self { full, vis, lit, vis_layouts, lit_layouts, carriers: Carriers::new(device), linear, light_grid, biome: zeros("grass zero biome CB", 256), draw_base: zeros("grass first-instance 0", 16) })
    }
}

/// Grass-only current targets (shape of the current view).
pub struct GrassTargets { /** perf sprint: HOST depth mask of the blade pixels (`LitMode::Mask` only). */ pub depth_mask: Option<wgpu::TextureView>, pub ids: wgpu::TextureView, pub uv: wgpu::TextureView, /** None = the original's set (no grass normal target). */ pub normal: Option<wgpu::TextureView>, _t: Vec<wgpu::Texture>, /** Identity of this set (a live resize makes a new one). */ pub target_generation: u64 }
impl GrassTargets {
    pub fn new(device: &wgpu::Device, extent: [u32; 2]) -> Self {
        let mk = |format, label, class: Option<crate::rt_pool::Class>| { let d = wgpu::TextureDescriptor { label: Some(label), size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC, texture_binding_view_dimension: None, view_formats: &[] }; match class { Some(c) => crate::rt_pool::texture(device, &d, c), None => device.create_texture(&d) } };
        // The normal target is written by the lighting pass and read by no pass.
        let mut t = vec![mk(wgpu::TextureFormat::R32Uint, "grass IDs", None), mk(crate::formats::grass_uv_format(), "grass UV", None)];
        if crate::formats::grass_normal_target() { t.push(mk(wgpu::TextureFormat::Rgba16Float, "grass normal", Some(crate::rt_pool::Class::OitSum))); }
        let v = |i: usize| t[i].create_view(&Default::default());
        static GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let depth_mask = (lit_mode() == LitMode::Mask).then(|| device.create_texture(&wgpu::TextureDescriptor { label: Some("grass HOST ID mask"), size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: MASK_FORMAT, usage: wgpu::TextureUsages::RENDER_ATTACHMENT, texture_binding_view_dimension: None, view_formats: &[] }).create_view(&Default::default()));
        Self { depth_mask, ids: v(0), uv: v(1), normal: (t.len() > 2).then(|| v(2)), _t: t, target_generation: GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) }
    }
}

/// Uploads the window's original grass atlas (R8G8B8A8_UNORM_SRGB, 10 layers, stored mips).
pub fn upload_atlas(device: &wgpu::Device, queue: &wgpu::Queue, atlas: &d2r_map::renderer_prep::Texture) -> Result<wgpu::Texture> {
    let d = atlas.descriptor();
    if d.format != d2r_map::renderer_prep::TextureFormat::Rgba8Srgb || d.layers != 10 || atlas.subresources().len() as u32 != d.layers * d.mips { return Err("grass atlas shape".into()); }
    let t = device.create_texture(&wgpu::TextureDescriptor { label: Some("grass original atlas"), size: wgpu::Extent3d { width: d.width, height: d.height, depth_or_array_layers: d.layers }, mip_level_count: d.mips, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8UnormSrgb, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] });
    for layer in 0..d.layers {
        for mip in 0..d.mips {
            let v = &atlas.subresources()[(layer * d.mips + mip) as usize];
            let (w, h) = ((d.width >> mip).max(1), (d.height >> mip).max(1));
            let mut b = vec![0u8; v.len() as usize];
            v.read_exact_at(0, &mut b).map_err(|e| e.to_string())?;
            if b.len() as u64 != u64::from(w) * u64::from(h) * 4 { return Err("grass atlas mip footprint".into()); }
            queue.write_texture(wgpu::TexelCopyTextureInfo { texture: &t, mip_level: mip, origin: wgpu::Origin3d { x: 0, y: 0, z: layer }, aspect: wgpu::TextureAspect::All }, &b, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) }, wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 });
        }
    }
    Ok(t)
}

/// 900: as [`upload_atlas`] without queue writes (worker threads): the
/// subresources are staged in buffers mapped at creation; the returned copies
/// must be encoded before the atlas is first sampled.
pub fn upload_atlas_deferred(device: &wgpu::Device, atlas: &d2r_map::renderer_prep::Texture) -> Result<(wgpu::Texture, Vec<crate::map_grass_placement::PendingTextureCopy>)> {
    upload_atlas_pooled(device, atlas, None)
}
/// 900: the atlas texture descriptor of a window's original grass atlas.
pub fn atlas_desc(atlas: &d2r_map::renderer_prep::Texture) -> Result<wgpu::TextureDescriptor<'static>> {
    let d = atlas.descriptor();
    if d.format != d2r_map::renderer_prep::TextureFormat::Rgba8Srgb || d.layers != 10 || atlas.subresources().len() as u32 != d.layers * d.mips { return Err("grass atlas shape".into()); }
    Ok(wgpu::TextureDescriptor { label: Some("grass original atlas"), size: wgpu::Extent3d { width: d.width, height: d.height, depth_or_array_layers: d.layers }, mip_level_count: d.mips, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8UnormSrgb, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] })
}
/// 900: as [`upload_atlas_deferred`]; with a pool the texture and the staging
/// are recycled (every layer and mip is rewritten by the staged copies).
pub fn upload_atlas_pooled(device: &wgpu::Device, atlas: &d2r_map::renderer_prep::Texture, pool: Option<&std::sync::Arc<crate::map_grass_placement::GrassPool>>) -> Result<(wgpu::Texture, Vec<crate::map_grass_placement::PendingTextureCopy>)> {
    let desc = atlas_desc(atlas)?;
    let d = atlas.descriptor();
    let t = match pool {
        Some(pool) => {
            pool.note_set(std::iter::once(&desc));
            pool.take_texture(device, &desc)
        }
        None => device.create_texture(&desc),
    };
    let mut copies = vec![];
    for layer in 0..d.layers {
        for mip in 0..d.mips {
            let v = &atlas.subresources()[(layer * d.mips + mip) as usize];
            let (w, h) = ((d.width >> mip).max(1), (d.height >> mip).max(1));
            let mut b = vec![0u8; v.len() as usize];
            v.read_exact_at(0, &mut b).map_err(|e| e.to_string())?;
            if b.len() as u64 != u64::from(w) * u64::from(h) * 4 { return Err("grass atlas mip footprint".into()); }
            copies.push(crate::map_grass_placement::PendingTextureCopy::stage_pooled(device, pool, &t, mip, layer, wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, w * 4, &b)?);
        }
    }
    Ok((t, copies))
}

/// Bank45 base views of the window's terrain packet bound for the lighting PS (pixel-stage terrain
/// bindings at lighting base slots), from the actual uploaded window. Absent slots stay typed NULL.
pub fn uploaded_base_views(uploaded: &crate::map_streaming_gpu::UploadedWindow, source: &d2r_map::renderer_prep::RendererPrepared) -> Result<Vec<(u32, wgpu::TextureView)>> {
    use crate::map_streaming_gpu::{Key, Raw};
    let handles = uploaded.source_handles(source).map_err(|e| e.to_string())?;
    let mut base = vec![];
    for b in source.packet(0).map_err(|e| e.to_string())?.terrain().bindings() {
        let d2r_map::renderer_prep::BindingStage::VertexPixelMask(m) = b.stage() else { continue };
        let Some(kind) = lighting_slot_kind(b.slot()) else { continue };
        if m & 2 == 0 || (30..=32).contains(&b.slot()) { continue; }
        let key = Key::Texture(b.texture().identity().into());
        let Some((_, Raw::Texture(tex))) = handles.resources().find(|(k, _)| **k == key) else { return Err(format!("uploaded base view t{} absent", b.slot())) };
        base.push((b.slot(), tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(view_dim(kind)), ..Default::default() })));
    }
    Ok(base)
}

/// The window's resident terrain ring textures (terrain packet slots
/// 35 and 36: u4/u5 at mip 0, u6/u7 at mip 1) from the actual uploaded window, for the placement
/// CS t35/t36 ([`crate::map_grass_placement::WindowPlacement::bind_ring`]).
pub fn uploaded_ring_textures(uploaded: &crate::map_streaming_gpu::UploadedWindow, source: &d2r_map::renderer_prep::RendererPrepared) -> Result<[wgpu::Texture; 2]> {
    use crate::map_streaming_gpu::{Key, Raw};
    let handles = uploaded.source_handles(source).map_err(|e| e.to_string())?;
    let packet = source.packet(0).map_err(|e| e.to_string())?;
    let find = |slot: u32| -> Result<wgpu::Texture> {
        let b = packet.terrain().bindings().iter().find(|b| b.slot() == slot).ok_or_else(|| format!("terrain ring t{slot} absent"))?;
        let key = Key::Texture(b.texture().identity().into());
        match handles.resources().find(|(k, _)| **k == key) {
            Some((_, Raw::Texture(tex))) => Ok(tex.clone()),
            _ => Err(format!("uploaded terrain ring t{slot} absent")),
        }
    };
    Ok([find(35)?, find(36)?])
}

/// Both original programs compare the record's u32 at byte 92 with the first
/// word of a constant buffer (VS CB4, lighting PS CB2). PS CB4 is the shared
/// grass table and must remain the same for every selector.
fn selector_bytes(slot: u32) -> [u8; 256] {
    let mut bytes = [0; 256];
    bytes[..4].copy_from_slice(&slot.to_le_bytes());
    bytes
}

fn check_slots<T>(slots: &[(u32, T)]) -> Result<()> {
    if slots.is_empty() || slots.iter().any(|(s, _)| *s as usize >= d2r_map::clutter_table::MAX_BIOMES) {
        return Err("grass needs at least one valid biome slot in 0..4".into());
    }
    // Strict Greater depth makes draw order observable for tied blade depths.
    if slots.windows(2).any(|p| p[0].0 >= p[1].0) {
        return Err("grass biome slots must be unique and increasing".into());
    }
    Ok(())
}

struct SlotBindings {
    atlas_v: wgpu::TextureView,
    vis_groups: [wgpu::BindGroup; 4],
    lit_groups: [wgpu::BindGroup; 4],
}

/// One shared bank, placement and set of targets across every active atlas.
pub struct WindowGrass {
    bank: wgpu::Buffer,
    slots: Box<[SlotBindings]>,
    comparison: Vec<wgpu::Sampler>,
    live: LitViews,
    /// The HOST ID mask group of a target set (`GrassTargets::target_generation`).
    mask: std::sync::Mutex<Option<(u64, wgpu::BindGroup)>>,
}

/// What the lighting views group binds besides the shared targets (a live DLSS SR switch makes
/// the group again over the new targets, [`WindowGrass::rebind_targets`]).
struct LitViews { base: Vec<(u32, wgpu::TextureView)>, shadow: Option<ShadowReceiver>, targets_gen: u64 }

/// All lighting groups for one existing grass draw and a candidate target set.
pub struct PreparedGrassBinding {
    groups: Box<[wgpu::BindGroup]>,
    targets_gen: u64,
}

fn lit_views_group(device: &wgpu::Device, draw: &GrassDraw, targets: &GrassTargets, atlas_v: &wgpu::TextureView, v: &LitViews, comparison: &[wgpu::Sampler]) -> wgpu::BindGroup {
    use wgpu::*;
    let linear = |b: u32| BindingResource::Sampler(&draw.linear.iter().find(|(x, _)| *x == b).unwrap().1);
    let mut e3 = vec![BindGroupEntry { binding: 10, resource: BindingResource::TextureView(&targets.ids) }, BindGroupEntry { binding: 11, resource: BindingResource::TextureView(&targets.uv) }, BindGroupEntry { binding: 12, resource: BindingResource::TextureView(atlas_v) }];
    for s in LIT_BASE_SLOTS {
        let view = match &v.shadow { Some(r) if s == 39 => &r.array, _ => v.base.iter().find(|(b, _)| *b == s).map(|(_, v)| v).unwrap_or_else(|| draw.carriers.view(lighting_slot_kind(s).unwrap())) };
        e3.push(BindGroupEntry { binding: s, resource: BindingResource::TextureView(view) });
    }
    e3.extend([64, 65, 67, 68].map(|b| BindGroupEntry { binding: b, resource: linear(b) }));
    e3.extend([70u32, 71].iter().zip(comparison).map(|(b, s)| BindGroupEntry { binding: *b, resource: BindingResource::Sampler(s) }));
    device.create_bind_group(&BindGroupDescriptor { label: Some("grass lighting views"), layout: &draw.lit_layouts[3], entries: &e3 })
}

impl WindowGrass {
    /// `base` = bound Bank45 base views by lighting slot (t34 cube, t37 ...); absent slots are typed NULL.
    pub fn new(device: &wgpu::Device, draw: &GrassDraw, placement: &WindowPlacement, atlas: &wgpu::Texture, base: &[(u32, wgpu::TextureView)], targets: &GrassTargets) -> Result<Self> {
        Self::new_receiving(device, draw, placement, atlas, base, targets, None)
    }
    /// As [`Self::new`]; `shadow` binds t39 and s6 to the shared shadow array and sampler.
    pub fn new_receiving(device: &wgpu::Device, draw: &GrassDraw, placement: &WindowPlacement, atlas: &wgpu::Texture, base: &[(u32, wgpu::TextureView)], targets: &GrassTargets, shadow: Option<&ShadowReceiver>) -> Result<Self> {
        Self::build(device, draw, placement, &[(0, atlas)], base, targets, shadow)
    }

    /// Build once per validated set of active slots. Sparse slot numbers must match
    /// the frame's packed grass table, placement records and atlas slice mappings.
    /// The caller keeps each atlas resident for this draw's lifetime.
    pub fn new_receiving_slots(
        device: &wgpu::Device,
        draw: &GrassDraw,
        placement: &WindowPlacement,
        slots: &[(u32, &wgpu::Texture)],
        base: &[(u32, wgpu::TextureView)],
        targets: &GrassTargets,
        shadow: Option<&ShadowReceiver>,
    ) -> Result<Self> {
        check_slots(slots)?;
        if draw.full.is_none() {
            return Err("grass biome slots require full-screen lighting".into());
        }
        Self::build(device, draw, placement, slots, base, targets, shadow)
    }

    fn build(
        device: &wgpu::Device,
        draw: &GrassDraw,
        placement: &WindowPlacement,
        slots: &[(u32, &wgpu::Texture)],
        base: &[(u32, wgpu::TextureView)],
        targets: &GrassTargets,
        shadow: Option<&ShadowReceiver>,
    ) -> Result<Self> {
        use wgpu::util::DeviceExt;
        use wgpu::*;
        for (s, _) in base { if lighting_slot_kind(*s).is_none() || (30..=32).contains(s) || (shadow.is_some() && *s == 39) { return Err(format!("t{s} is not a Bank45 base view slot")); } }
        let nulls: Vec<u32> = LIT_BASE_SLOTS.iter().copied().filter(|s| !base.iter().any(|(b, _)| b == s) && !(shadow.is_some() && *s == 39)).collect();
        if shadow.is_some() { receiver_nulls_allowed(&nulls)?; }
        let bank = device.create_buffer(&BufferDescriptor { label: Some("grass current Bank45"), size: BANK_BYTES, usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST, mapped_at_creation: false });
        let slice = |root: u64| BindingResource::Buffer(BufferBinding { buffer: &bank, offset: root * 1536, size: NonZeroU64::new(1536) });
        let comparison: Vec<Sampler> = [70u32, 71].iter().map(|b| match (b, shadow) { (70, Some(r)) => Ok(r.s6.clone()), _ => comparison_function(*b, &nulls).map(|c| host_sampler(device, b - 64, Some(c))) }).collect::<Result<_>>()?;
        let g1 = |l| device.create_bind_group(&BindGroupDescriptor { label: Some("grass VS records"), layout: l, entries: &[BindGroupEntry { binding: 0, resource: draw.draw_base.as_entire_binding() }, BindGroupEntry { binding: 4, resource: placement.records.as_entire_binding() }] });
        let linear = |b: u32| BindingResource::Sampler(&draw.linear.iter().find(|(x, _)| *x == b).unwrap().1);
        let live = LitViews { base: base.to_vec(), shadow: shadow.cloned(), targets_gen: targets.target_generation };
        let vis_records = g1(&draw.vis_layouts[1]);
        let lit_records = g1(&draw.lit_layouts[1]);
        let vis_constants = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grass visibility CB"),
            layout: &draw.vis_layouts[2],
            entries: &[BindGroupEntry { binding: 4, resource: placement.grass_constants().as_entire_binding() }],
        });
        let mut bindings = Vec::with_capacity(slots.len());
        for &(slot, atlas) in slots {
            let biome = if slot == 0 {
                draw.biome.clone()
            } else {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("grass biome selector"),
                    contents: &selector_bytes(slot),
                    usage: BufferUsages::UNIFORM,
                })
            };
            let atlas_v = atlas.create_view(&TextureViewDescriptor { dimension: Some(TextureViewDimension::D2Array), ..Default::default() });
            let g0 = |l| device.create_bind_group(&BindGroupDescriptor { label: Some("grass VS banks"), layout: l, entries: &[BindGroupEntry { binding: 3, resource: slice(3) }, BindGroupEntry { binding: 4, resource: biome.as_entire_binding() }] });
            let vis_groups = [
                g0(&draw.vis_layouts[0]),
                vis_records.clone(),
                vis_constants.clone(),
                device.create_bind_group(&BindGroupDescriptor {
                    label: Some("grass visibility atlas"),
                    layout: &draw.vis_layouts[3],
                    entries: &[
                        BindGroupEntry { binding: 10, resource: BindingResource::TextureView(&atlas_v) },
                        BindGroupEntry { binding: 65, resource: linear(65) },
                    ],
                }),
            ];
            let mut e2: Vec<BindGroupEntry> = LIT_BANK_CBS.iter().map(|(r, root)| BindGroupEntry { binding: *r, resource: slice(*root) }).collect();
            e2.extend([BindGroupEntry { binding: 2, resource: biome.as_entire_binding() }, BindGroupEntry { binding: 4, resource: placement.grass_constants().as_entire_binding() }, BindGroupEntry { binding: 27, resource: placement.records.as_entire_binding() }]);
            e2.extend(draw.light_grid.iter().map(|(b, buf)| BindGroupEntry { binding: *b, resource: buf.as_entire_binding() }));
            let lit_groups = [
                g0(&draw.lit_layouts[0]),
                lit_records.clone(),
                device.create_bind_group(&BindGroupDescriptor { label: Some("grass lighting CBs/buffers"), layout: &draw.lit_layouts[2], entries: &e2 }),
                lit_views_group(device, draw, targets, &atlas_v, &live, &comparison),
            ];
            bindings.push(SlotBindings { atlas_v, vis_groups, lit_groups });
        }
        Ok(Self { bank, slots: bindings.into_boxed_slice(), comparison, live, mask: std::sync::Mutex::new(None) })
    }
    /// The lighting views group again over `targets`. Ok(false) when it
    /// was built on them already.
    pub fn rebind_targets(&mut self, device: &wgpu::Device, draw: &GrassDraw, targets: &GrassTargets) -> Result<bool> {
        let Some(prepared) = self.prepare_binding(device, draw, targets) else {
            return Ok(false);
        };
        self.install_binding(prepared);
        Ok(true)
    }

    /// Allocate only the extent-dependent groups, leaving the old draw intact.
    /// The caller checks wgpu error scopes before installing a WM1 candidate.
    pub fn prepare_binding(
        &self,
        device: &wgpu::Device,
        draw: &GrassDraw,
        targets: &GrassTargets,
    ) -> Option<PreparedGrassBinding> {
        if self.live.targets_gen == targets.target_generation {
            return None;
        }
        Some(PreparedGrassBinding {
            groups: self.slots.iter().map(|slot| {
                lit_views_group(device, draw, targets, &slot.atlas_v, &self.live, &self.comparison)
            }).collect(),
            targets_gen: targets.target_generation,
        })
    }

    /// Install the checked group on the draw that prepared it.
    pub fn install_binding(&mut self, prepared: PreparedGrassBinding) {
        assert_eq!(self.slots.len(), prepared.groups.len());
        for (slot, group) in self.slots.iter_mut().zip(prepared.groups.into_vec()) {
            slot.lit_groups[3] = group;
        }
        // The mask group holds the old ID texture even when no draw follows.
        *self.mask.get_mut().unwrap() = None;
        self.live.targets_gen = prepared.targets_gen;
    }

    /// True when t39/s6 are the shared shadow array and sampler (the receiver rows may be written).
    pub fn receives_shadow(&self) -> bool { self.live.shadow.is_some() }
    /// The current frame's Bank45 bytes (the same setter output the terrain draw uses).
    pub fn write_bank(&self, queue: &wgpu::Queue, bank: &[u8]) -> Result<()> {
        if bank.len() as u64 != BANK_BYTES { return Err("whole28 source bank".into()); }
        crate::frame_upload::write(queue, &self.bank, 0, bank);
        Ok(())
    }
    /// Visibility by the blades, then one full-screen lighting draw per slot
    /// ([`LitMode::Full`] / [`LitMode::Mask`]). The ID target is cleared to the reserved
    /// record (index = capacity, biome word all ones, written here), which the program discards.
    /// Returns false (nothing recorded) in replay mode.
    pub fn record_full(&self, draw: &GrassDraw, placement: &WindowPlacement, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::TextureView, depth: &wgpu::TextureView, targets: &GrassTargets) -> bool {
        use wgpu::*;
        let Some(full) = &draw.full else { return false };
        let reserved = placement.plan.capacity;
        crate::frame_upload::write(queue, &placement.records, u64::from(reserved) * crate::map_grass_placement::RECORD_STRIDE + 92, &u32::MAX.to_le_bytes());
        let att = |view, load| Some(RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: Operations { load, store: StoreOp::Store } });
        {
            // The uv target is loaded, as the original's visibility pass does.
            // Under deterministic ordering, clear uncovered texels so raw UV captures do not inherit prior frames.
            let uv_load = if grass_uv_load() && !crate::map_grass_placement::deterministic_order() {
                LoadOp::Load
            } else {
                LoadOp::Clear(Color::TRANSPARENT)
            };
            let colors = [att(&targets.ids, LoadOp::Clear(Color { r: f64::from(reserved), g: 0.0, b: 0.0, a: 0.0 })), att(&targets.uv, uv_load)];
            let stamps = crate::frame_gpu::grass_stamps(crate::frame_gpu::Pass::GrassVisibility);
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor { label: Some("grass original visibility"), color_attachments: &colors, depth_stencil_attachment: Some(RenderPassDepthStencilAttachment { view: depth, depth_ops: Some(Operations { load: LoadOp::Load, store: StoreOp::Store }), stencil_ops: None }), timestamp_writes: stamps.as_ref().map(|s| s.writes()), ..Default::default() });
            pass.set_pipeline(&draw.vis);
            for slot in &self.slots {
                for (i, g) in slot.vis_groups.iter().enumerate() { pass.set_bind_group(i as u32, g, &[]); }
                pass.draw_indirect(&placement.args, 0);
            }
        }
        let mask = match (&full.mask, &targets.depth_mask) {
            (Some((pipe, layout, ubo)), Some(view)) => {
                let word = [reserved, 0u32, 0, 0];
                crate::frame_upload::write(queue, ubo, 0, bytemuck::cast_slice(&word));
                // The group (ids view + word buffer) is made once per target set.
                let make = || device.create_bind_group(&BindGroupDescriptor { label: Some("grass mask"), layout, entries: &[BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&targets.ids) }, BindGroupEntry { binding: 1, resource: ubo.as_entire_binding() }] });
                let g = if self.slots.len() > 1 || crate::map_grass_placement::grass_cb_skip() {
                    let mut c = self.mask.lock().unwrap_or_else(|p| p.into_inner());
                    match c.as_ref().filter(|(target_generation, _)| *target_generation == targets.target_generation) {
                        Some((_, g)) => g.clone(),
                        None => {
                            let g = make();
                            *c = Some((targets.target_generation, g.clone()));
                            g
                        }
                    }
                } else {
                    make()
                };
                let stamps = crate::frame_gpu::grass_stamps(crate::frame_gpu::Pass::GrassMask);
                let mut pass = encoder.begin_render_pass(&RenderPassDescriptor { label: Some("grass HOST ID mask"), color_attachments: &[], depth_stencil_attachment: Some(RenderPassDepthStencilAttachment { view, depth_ops: Some(Operations { load: LoadOp::Clear(0.0), store: StoreOp::Store }), stencil_ops: None }), timestamp_writes: stamps.as_ref().map(|s| s.writes()), ..Default::default() });
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, &g, &[]);
                pass.draw(0..3, 0..1);
                Some(view)
            }
            _ => None,
        };
        {
            let colors = [att(hdr, LoadOp::Load), targets.normal.as_ref().and_then(|n| att(n, LoadOp::Clear(Color::TRANSPARENT)))];
            let stamps = crate::frame_gpu::grass_stamps(crate::frame_gpu::Pass::GrassLighting);
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor { label: Some("grass original lighting, full-screen"), color_attachments: &colors, depth_stencil_attachment: mask.map(|view| RenderPassDepthStencilAttachment { view, depth_ops: None, stencil_ops: None }), timestamp_writes: stamps.as_ref().map(|s| s.writes()), ..Default::default() });
            pass.set_pipeline(&full.lit);
            for slot in &self.slots {
                for (i, g) in slot.lit_groups.iter().enumerate() { pass.set_bind_group(i as u32, g, &[]); }
                pass.draw(0..3, 0..1);
            }
        }
        true
    }
    /// Visibility then lighting, each replaying the placement's indirect draw. `timestamps` =
    /// (query set, first index): writes 4 timestamps (visibility begin/end, lighting begin/end).
    pub fn record(&self, draw: &GrassDraw, placement: &WindowPlacement, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::TextureView, depth: &wgpu::TextureView, targets: &GrassTargets, timestamps: Option<(&wgpu::QuerySet, u32)>) {
        use wgpu::*;
        let att = |view, load| Some(RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: Operations { load, store: StoreOp::Store } });
        let tsw = |i: u32| timestamps.map(|(q, b)| RenderPassTimestampWrites { query_set: q, beginning_of_pass_write_index: Some(b + i), end_of_pass_write_index: Some(b + i + 1) });
        {
            let colors = [att(&targets.ids, LoadOp::Clear(Color::TRANSPARENT)), att(&targets.uv, LoadOp::Clear(Color::TRANSPARENT))];
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor { label: Some("grass original visibility"), color_attachments: &colors, depth_stencil_attachment: Some(RenderPassDepthStencilAttachment { view: depth, depth_ops: Some(Operations { load: LoadOp::Load, store: StoreOp::Store }), stencil_ops: None }), timestamp_writes: tsw(0), ..Default::default() });
            pass.set_pipeline(&draw.vis);
            for slot in &self.slots {
                for (i, g) in slot.vis_groups.iter().enumerate() { pass.set_bind_group(i as u32, g, &[]); }
                pass.draw_indirect(&placement.args, 0);
            }
        }
        {
            let colors = [att(hdr, LoadOp::Load), targets.normal.as_ref().and_then(|n| att(n, LoadOp::Clear(Color::TRANSPARENT)))];
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor { label: Some("grass original lighting"), color_attachments: &colors, depth_stencil_attachment: Some(RenderPassDepthStencilAttachment { view: depth, depth_ops: None, stencil_ops: None }), timestamp_writes: tsw(2), ..Default::default() });
            pass.set_pipeline(&draw.lit);
            for slot in &self.slots {
                for (i, g) in slot.lit_groups.iter().enumerate() { pass.set_bind_group(i as u32, g, &[]); }
                pass.draw_indirect(&placement.args, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grass_slots_accept_sparse_selectors_and_reject_invalid_draw_orders() {
        // Atlas identity does not determine the selector. Two materials may
        // use the same atlas with different grass rows.
        assert!(check_slots(&[(1, "shared"), (3, "shared")]).is_ok());
        assert!(check_slots(&[(3, ())]).is_ok());
        assert!(check_slots(&[(0, ()), (1, ()), (2, ()), (3, ())]).is_ok());
        assert!(check_slots::<()>(&[]).is_err());
        assert!(check_slots(&[(1, ()), (1, ())]).is_err());
        assert!(check_slots(&[(3, ()), (2, ())]).is_err());
        assert!(check_slots(&[(0, ()), (4, ())]).is_err());
        assert!(check_slots(&[(u32::MAX, ())]).is_err());
        for slot in 0..4 {
            let bytes = selector_bytes(slot);
            assert_eq!(bytes.len(), 256);
            assert_eq!(&bytes[..4], &slot.to_le_bytes());
            assert!(bytes[4..].iter().all(|&b| b == 0));
        }
    }

    #[test]
    fn grass_slot_bindings_match_installed_visibility_and_lighting_declarations() {
        use crate::map_draw::Program;
        use crate::map_grass::{Declaration::*, ResourceDimension::*};
        let p = crate::map_draw::OriginalPrograms::load(d2r_assets::gamefiles::require().mirror()).unwrap();
        let declarations = |role| Dxbc::from_original(p.get(role).unwrap()).unwrap().declarations;
        let vs = declarations(Program::GrassVertex);
        let vis = declarations(Program::GrassVisibilityPixel);
        let lit = declarations(Program::GrassLightingPixel);
        assert!(vs.contains(&ConstantBuffer { register: 4, vectors: 1 }));
        assert!(lit.contains(&ConstantBuffer { register: 2, vectors: 1 }));
        assert!(vs.contains(&Resource { register: 4, dimension: Structured { stride: 160 } }));
        assert!(lit.contains(&Resource { register: 7, dimension: Structured { stride: 160 } }));
        assert!(vis.contains(&Resource { register: 10, dimension: Texture2dArray }));
        assert!(lit.contains(&Resource { register: 12, dimension: Texture2dArray }));
        for ps in [&vis, &lit] {
            assert!(ps.contains(&ConstantBuffer { register: 4, vectors: 3521 }));
        }
    }
    #[test]
    fn receiver_allows_only_the_spot_slot_null() {
        assert!(receiver_nulls_allowed(&[40]).is_ok());
        assert!(receiver_nulls_allowed(&[33, 40, 45]).is_ok());
        assert!(receiver_nulls_allowed(&[39, 40]).is_err());
        assert_eq!(COMPARISON_USES[0], (70, &[39u32, 40][..]));
    }
    #[test]
    fn comparison_null_carrier_requires_all_sampled_slots_null() {
        assert_eq!(comparison_function(70, &[39, 40]).unwrap(), wgpu::CompareFunction::Never);
        assert_eq!(comparison_function(71, &[33]).unwrap(), wgpu::CompareFunction::Never);
        assert_eq!(comparison_function(70, &[]).unwrap(), wgpu::CompareFunction::LessEqual);
        assert!(comparison_function(70, &[39]).is_err());
        assert!(comparison_function(72, &[]).is_err());
    }
    #[test]
    fn base_slot_kinds_match_the_lighting_link() {
        assert_eq!(LIT_BASE_SLOTS.map(|s| lighting_slot_kind(s).unwrap()), [SlotKind::FloatArray, SlotKind::FloatArray, SlotKind::FloatArray, SlotKind::DepthCube, SlotKind::FloatCube, SlotKind::Float2d, SlotKind::DepthArray, SlotKind::DepthArray, SlotKind::Float3d, SlotKind::Float3d, SlotKind::Float3d, SlotKind::Float3d]);
        assert!(lighting_slot_kind(12).is_none());
    }
    #[test]
    fn payloads_are_pinned() {
        assert!(GrassPrograms::from_compiler_wgsl("a".into(), "b".into(), "c".into(), "d".into()).is_err());
    }
    #[test]
    #[cfg(feature = "map-traversal")]
    fn shared_light_buffer_sizes_match_terrain_and_standard() {
        let grass = LIGHT_GRID_BYTES.map(|(_, n)| n);
        assert_eq!(grass, crate::map_terrain::LIGHT_BUFFER_BYTES);
        assert_eq!(grass, crate::map_standard::LIGHT_BUFFER_BYTES);
    }
    #[test]
    fn comparison_uses_match_the_original_lighting_ps() {
        let p = crate::map_draw::OriginalPrograms::load(d2r_assets::gamefiles::require().mirror()).unwrap();
        let lit = Dxbc::from_original(p.get(crate::map_draw::Program::GrassLightingPixel).unwrap()).unwrap();
        let cmp: Vec<u32> = lit.declarations.iter().filter_map(|d| match d { crate::map_grass::Declaration::Sampler { register, comparison: true } => Some(64 + register), _ => None }).collect();
        assert_eq!(cmp, COMPARISON_USES.map(|(b, _)| b));
    }
}
