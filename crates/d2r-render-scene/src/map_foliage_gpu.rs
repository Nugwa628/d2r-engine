//! wgpu side of the streamed-map Foliage23 domain (880).
//!
//! Builds the pipeline layout, bind groups, current-bank buffers, host grid,
//! shared zero SRVs and host samplers from the source caller contracts of
//! `map_foliage`, and records the original OIT foliage pass. Shader modules
//! come from the precise-stage consumer (owner 882) and the linked pair from
//! the compiler owner (883); this module never creates a replacement shader.
//! Not executed until those land. No draw readiness is claimed.
use crate::map_foliage::{
    self as f, Candidate, FrameBanks, HostGridBytes, Result, ZeroDim, ZeroKey,
    FRAME_ROOT_BYTES, ROOT_BYTES, SETTER_ROOTS,
};
use crate::map_bind_input_foliage::FoliageBindInput;
use crate::map_foliage_cells as cells;
use crate::map_streaming_gpu::UploadedWindow;
use d2r_map::renderer_prep::PreparedToken;
use d2r_shader_iridia::resource_contract::{CallerContract, RegisterClass, ResourceContractKind as K};
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Rollback gate of the receiver s6 comparison record (`D2R_CLUTTER_S6CMP=0` = the former
/// non-comparison record, under which Clutter's shadow taps fail and it takes ambient light only).
fn s6_comparison() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CLUTTER_S6CMP").map_or(true, |v| v.trim() != "0"))
}

/// The Clutter submitter builds each Clutter draw's PS CB2 from the Foliage23 initializer, which
/// writes CB2[21].z = 1.0 (o1 ASSAO weight of `ps_foliage_p` key 0), and does not overwrite row 21. The bank
/// template leaves row 21 zero, so Clutter pixels took no ASSAO. `D2R_CLUTTER_CB2AO=0` = the former borrowed
/// row (weight 0).
fn clutter_cb2_ao() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CLUTTER_CB2AO").map_or(true, |v| v.trim() != "0"))
}

/// g8: the original Clutter/Foliage/models PS terrain-blend band (ps_foliage_p asm lines 112-217:
/// t41 height, t35 ring composite, CB10 rows 3 / 7..12 / 47 / 69..84 and CB2[28].xy). The game fills CB10 rows 69..84
/// every frame from the biome's `terrainModelBlendSettings` and gives each Clutter draw CB2[28] = the
/// instance's terrain blend pair. Clutter instances are created with (1, 0): mode Low, no (1 - Ny) factor. The
/// viewer left those rows zero (empty band). `D2R_CLUTTER_TBLEND=1`
/// binds them for Clutter (map_clutter_draw). Default ON (GPU A/B g16: the (1, 0) pair gives the retail translucent
/// clover mats); `D2R_CLUTTER_TBLEND=0` = the former empty band.
pub fn clutter_tblend() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_CLUTTER_TBLEND").map_or(true, |v| v.trim() != "0");
        println!("906 CLUTTER_TBLEND {} (Clutter PS terrain blend, CB2[28] = (1, 0); D2R_CLUTTER_TBLEND=0 = off)", if on { "on" } else { "off" });
        on
    })
}

fn err(e: impl ToString) -> String {
    e.to_string()
}

/// Source host OIT clears (particle_transparency.h l.43): accumulation 0,
/// revealage 1.
pub const ACCUMULATION_CLEAR: wgpu::Color = wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
pub const REVEALAGE_CLEAR: wgpu::Color = wgpu::Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

/// The count and index buffers must describe the same cells. A tiled count
/// cannot address a single row of indices, or vice versa. The record buffer
/// may hold extra lights up to the shared allocation limit.
pub fn shared_light_extents_ok(bound: [u64; 3], sealed: [u64; 3]) -> bool {
    use crate::map_lights::{T8_ALLOC_BYTES, TILED_T4_BYTES, TILED_T5_BYTES};
    let [counts, indices, records] = bound;
    let grid = [counts, indices];
    (grid == [sealed[0], sealed[1]] || grid == [TILED_T4_BYTES, TILED_T5_BYTES])
        && (sealed[2]..=T8_ALLOC_BYTES.max(sealed[2])).contains(&records)
}
/// Shared per-device zero SRVs of every declared kind.
pub struct ZeroResources {
    views: BTreeMap<ZeroKey, wgpu::TextureView>,
    _textures: Vec<wgpu::Texture>,
    /// 930: the original ASSAO output FA40 (global table slot 12 = PS t42 of the
    /// alpha-blended foliage variants, `rgb *= t42.x` at screen UV), when the host
    /// runs ASSAO. Unset: t42 binds the packet's own resource as before.
    ao_t42: std::sync::OnceLock<wgpu::TextureView>,
    /// The directional shadow array (PS t39) and the original
    /// s3/s6 of the shadow targets, for receiving callers (t39 kept by the projection).
    shadow: std::sync::OnceLock<crate::map_foliage_receiver::ShadowReceiver>,
}
impl ZeroResources {
    /// New textures are zero-initialized by wgpu; color kinds are also
    /// written with explicit zero texels.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let mut views = BTreeMap::new();
        let mut textures = Vec::new();
        for depth in [false, true] {
            for dim in [ZeroDim::D2, ZeroDim::D2Array, ZeroDim::Cube, ZeroDim::D3] {
                if depth && dim == ZeroDim::D3 {
                    continue;
                }
                let layers = if dim == ZeroDim::Cube { 6 } else { 1 };
                let format = if depth { wgpu::TextureFormat::Depth32Float } else { wgpu::TextureFormat::Rgba16Float };
                let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
                if depth {
                    usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
                }
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("foliage shared zero SRV"),
                    size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: layers },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: if dim == ZeroDim::D3 { wgpu::TextureDimension::D3 } else { wgpu::TextureDimension::D2 },
                    format,
                    usage,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                });
                if !depth {
                    queue.write_texture(
                        texture.as_image_copy(),
                        &vec![0u8; 8 * layers as usize],
                        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(8), rows_per_image: Some(1) },
                        wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: layers },
                    );
                }
                let view = texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("foliage shared zero SRV view"),
                    dimension: Some(view_dimension(dim)),
                    ..Default::default()
                });
                views.insert(ZeroKey { dim, depth }, view);
                textures.push(texture);
            }
        }
        Self { views, _textures: textures, ao_t42: std::sync::OnceLock::new(), shadow: std::sync::OnceLock::new() }
    }
    /// 930: bind the original ASSAO FA40 factor to PS t42 of windows bound from now on
    /// (set once, before the first foliage window binds). Returns false if already set.
    pub fn set_ao_t42(&self, view: wgpu::TextureView) -> bool {
        self.ao_t42.set(view).is_ok()
    }
    pub fn ao_t42_bound(&self) -> bool {
        self.ao_t42.get().is_some()
    }
    /// Bind the shadow array and samplers to PS t39/s3/s6 of
    /// receiving windows bound from now on (set once, before the first foliage window binds).
    pub fn set_shadow_receiver(&self, r: crate::map_foliage_receiver::ShadowReceiver) -> bool {
        self.shadow.set(r).is_ok()
    }
    pub fn shadow_receiver_bound(&self) -> bool {
        self.shadow.get().is_some()
    }
    /// 1208 probe: the shadow receiver resources, when set.
    pub fn shadow_receiver(&self) -> Option<&crate::map_foliage_receiver::ShadowReceiver> {
        self.shadow.get()
    }
    pub fn view(&self, key: ZeroKey) -> Result<&wgpu::TextureView> {
        self.views.get(&key).ok_or_else(|| format!("no shared zero SRV for {key:?}"))
    }
}
fn view_dimension(d: ZeroDim) -> wgpu::TextureViewDimension {
    match d {
        ZeroDim::D2 => wgpu::TextureViewDimension::D2,
        ZeroDim::D2Array => wgpu::TextureViewDimension::D2Array,
        ZeroDim::Cube => wgpu::TextureViewDimension::Cube,
        ZeroDim::D3 => wgpu::TextureViewDimension::D3,
    }
}
fn declared_view(dimension: &str, arrayed: bool) -> Result<wgpu::TextureViewDimension> {
    Ok(match (dimension, arrayed) {
        ("d2", false) => wgpu::TextureViewDimension::D2,
        ("d2", true) => wgpu::TextureViewDimension::D2Array,
        ("cube", false) => wgpu::TextureViewDimension::Cube,
        ("d3", false) => wgpu::TextureViewDimension::D3,
        _ => return Err(format!("declared texture view {dimension}/{arrayed} unsupported")),
    })
}

/// Shared per-device host samplers s0-s7.
pub struct HostSamplers(pub [wgpu::Sampler; 8]);
impl HostSamplers {
    pub fn new(device: &wgpu::Device) -> Result<Self> {
        let mut out = Vec::with_capacity(8);
        for r in 0..8 {
            out.push(device.create_sampler(&f::host_sampler_descriptor(r)?));
        }
        Ok(Self(out.try_into().map_err(|_| "sampler count")?))
    }
    /// 922: host samplers with the non-comparison registers replaced by `overrides`
    /// (register, descriptor), e.g. the original global sampler table. Comparison
    /// registers (s6/s7) keep the host descriptor; overriding them is refused.
    pub fn with_overrides(device: &wgpu::Device, overrides: &[(u32, wgpu::SamplerDescriptor<'static>)]) -> Result<Self> {
        let mut out = Vec::with_capacity(8);
        for r in 0..8 {
            let host = f::HostSampler::for_register(r);
            let mut it = overrides.iter().filter(|(x, _)| *x == r);
            let d = match (it.next(), it.next()) {
                (Some(_), Some(_)) => return Err("duplicate foliage sampler override".into()),
                (Some((_, d)), None) if !host.comparison && d.compare.is_none() => d.clone(),
                (Some(_), None) => return Err("foliage comparison sampler override refused".into()),
                (None, _) => f::host_sampler_descriptor(r)?,
            };
            out.push(device.create_sampler(&d));
        }
        Ok(Self(out.try_into().map_err(|_| "sampler count")?))
    }
}

/// Stage modules and interface facts supplied by the precise-stage consumer
/// (882) from a linked PreparedGraphics (883).
pub struct StageModules {
    pub vertex: wgpu::ShaderModule,
    pub vertex_entry: String,
    pub fragment: wgpu::ShaderModule,
    pub fragment_entry: String,
    /// raw24 semantic index -> shader location, from the prepared VS interface.
    pub vertex_locations: Vec<(u32, u32)>,
    /// Draw transport of the prepared VS: (group, binding, uniform bytes,
    /// first-instance byte offset).
    pub draw: Option<(u32, u32, u32, u32)>,
}

fn layout_entry(stage: wgpu::ShaderStages, r: &d2r_shader_iridia::resource_contract::ResourceContract) -> Result<Option<wgpu::BindGroupLayoutEntry>> {
    let ty = match &r.resource {
        K::UnreadDeclaration { .. } => return Ok(None),
        K::ConstantBuffer { bound_bytes } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(u64::from(*bound_bytes)),
        },
        K::StructuredBuffer { .. } | K::TypedBuffer { .. } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        K::Texture { dimension, arrayed, multisampled: false, sample } => wgpu::BindingType::Texture {
            sample_type: match sample.as_str() {
                "float" => wgpu::TextureSampleType::Float { filterable: true },
                "depth" => wgpu::TextureSampleType::Depth,
                s => return Err(format!("texture sample kind {s}")),
            },
            view_dimension: declared_view(dimension, *arrayed)?,
            multisampled: false,
        },
        K::Sampler { comparison } => wgpu::BindingType::Sampler(if *comparison {
            wgpu::SamplerBindingType::Comparison
        } else {
            wgpu::SamplerBindingType::Filtering
        }),
        other => return Err(format!("Foliage contract kind unsupported: {other:?}")),
    };
    Ok(Some(wgpu::BindGroupLayoutEntry { binding: r.binding, visibility: stage, ty, count: None }))
}

/// Comparison samplers of the original PS and the textures they sample
/// (ps_foliage_p-1 asm, compiler-883 evidence): s6 -> t39/t40, s7 -> t33.
/// A comparison sampler whose every physically bound
/// texture is a NULL (zero depth) slot uses compare=Never, which returns 0
/// exactly as D3D comparison sampling of a NULL view does.
pub const COMPARISON_USERS: [(u32, &[u32]); 2] = [(6, &[39, 40]), (7, &[33])];

/// Bind-group layouts plus pipeline layout. Either built here from the
/// prepared contracts or supplied by the precise-stage owner (882), whose
/// DX12 register map must match the layout exactly.
pub struct LayoutParts {
    pub bind_group_layouts: Vec<wgpu::BindGroupLayout>,
    pub pipeline_layout: wgpu::PipelineLayout,
}
/// Layout entries of the prepared pair: VS contract on its groups, the
/// PROJECTED PS contract (unread declarations carry no binding), the draw
/// transport if any.
pub fn layout_entries(
    vertex: &CallerContract,
    pixel: &CallerContract,
    draw: Option<(u32, u32, u32, u32)>,
) -> Result<BTreeMap<u32, Vec<wgpu::BindGroupLayoutEntry>>> {
    let mut groups: BTreeMap<u32, Vec<wgpu::BindGroupLayoutEntry>> = BTreeMap::new();
    for (contract, stage) in [(vertex, wgpu::ShaderStages::VERTEX), (pixel, wgpu::ShaderStages::FRAGMENT)] {
        for r in &contract.resources {
            if let Some(e) = layout_entry(stage, r)? {
                groups.entry(r.group).or_default().push(e);
            }
        }
    }
    if let Some((group, binding, bytes, _)) = draw {
        groups.entry(group).or_default().push(wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(u64::from(bytes)),
            },
            count: None,
        });
    }
    for entries in groups.values_mut() {
        entries.sort_by_key(|e| e.binding);
    }
    Ok(groups)
}
impl LayoutParts {
    pub fn build(device: &wgpu::Device, groups: &BTreeMap<u32, Vec<wgpu::BindGroupLayoutEntry>>) -> Self {
        let count = groups.keys().next_back().map_or(0, |g| g + 1);
        let bind_group_layouts: Vec<_> = (0..count)
            .map(|g| {
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("foliage group"),
                    entries: groups.get(&g).map(Vec::as_slice).unwrap_or(&[]),
                })
            })
            .collect();
        let refs: Vec<Option<&wgpu::BindGroupLayout>> = bind_group_layouts.iter().map(Some).collect();
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("foliage layout"),
            bind_group_layouts: &refs,
            immediate_size: 0,
        });
        Self { bind_group_layouts, pipeline_layout }
    }
}

/// Region draws use the same material face in the depth, opaque and weighted passes.
pub(crate) fn region_culling() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_FOLIAGE_CULL").map_or(true, |v| v.trim() != "0"))
}

pub(crate) fn region_variants(
    base: wgpu::PrimitiveState,
    make: impl Fn(wgpu::PrimitiveState) -> wgpu::RenderPipeline,
) -> Option<[wgpu::RenderPipeline; 2]> {
    region_culling().then(|| [wgpu::Face::Back, wgpu::Face::Front].map(|face| {
        make(wgpu::PrimitiveState { cull_mode: Some(face), ..base })
    }))
}

fn region_pipeline<'a, T>(base: &'a T, variants: Option<&'a [T; 2]>, face: Option<wgpu::Face>) -> Result<&'a T> {
    match face {
        None => Ok(base),
        Some(face) => Ok(&variants.ok_or("missing region foliage raster variants")?[usize::from(face == wgpu::Face::Front)]),
    }
}

pub const DEPTH_PASS: usize = 0;

pub struct FoliagePipeline {
    pub pipeline: wgpu::RenderPipeline,
    /// The same pipeline with cull BACK, built only for Clutter
    /// draws whose ClutterMaterial has `IsDoubleSided` 0 ([`Self::new_kind_cull`]).
    pub pipeline_back: Option<wgpu::RenderPipeline>,
    region: Option<[wgpu::RenderPipeline; 2]>,
    pub(crate) weighted_ghost: Option<crate::foliage_ghost::FacesPipes>,
    layouts: Vec<wgpu::BindGroupLayout>,
    vertex: CallerContract,
    pixel: CallerContract,
    draw: Option<(u32, u32, u32, u32)>,
    /// foliage20 1124: vertex stream stride (24 raw24, 20 raw20).
    stride: u64,
    /// foliage20 1124: the pipeline of the other mesh kind (raw20 = VS key 0 over 20-byte rows,
    /// raw24 = VS key 1; same PS, targets, blend and depth), attached once; see [`Self::attach_other`].
    other: std::sync::OnceLock<Box<FoliagePipeline>>,
    /// The extra original passes of this mesh kind (depth prepass, opaque colour;
    /// `map_foliage_opaque`), attached once before the first window binds.
    extra: std::sync::OnceLock<Vec<ExtraPass>>,
    dither: std::sync::OnceLock<ExtraPass>,
    /// light1124 (foliage shadow casters): the original caster pass of this mesh kind
    /// (`map_foliage_shadow`), attached once before the first window binds.
    casters: std::sync::OnceLock<FoliageCasters>,
}
/// light1124 (foliage shadow casters, `map_foliage_shadow`): the original caster pass of the
/// Foliage registrations 0x2000 / 0x4000 (`vs_models_shadows_v` key 1 + `ps_alpha_threshold_shadows_p`
/// key 1) over the same Foliage draws. `pipelines` in [`crate::map_shadows::caster_pipeline_index`]
/// order (cull BACK, cull NONE, mirrored FRONT). VS b3 binds the 895 caster view CB ring slot
/// (`view_cb`, 3 x [`ROOT_BYTES`]); every other binding resolves as the OIT and extra passes do
/// (same uploaded buffers, textures and frame roots; nothing is uploaded twice).
pub struct FoliageCasters {
    pub pipelines: [wgpu::RenderPipeline; 3],
    pub layouts: Vec<wgpu::BindGroupLayout>,
    pub vertex: CallerContract,
    pub pixel: CallerContract,
    pub draw: Option<(u32, u32, u32, u32)>,
    pub view_cb: wgpu::Buffer,
}
/// light1124: view CB ring slots of the caster pass (as `CasterPipeline::write_view`).
pub const CASTER_SLOTS: usize = 3;
/// The foliage extra passes and casters recorded once per window as render bundles
/// (same draws, order and bindings; no per-frame re-recording or per-draw re-validation). ON by default;
/// `D2R_FOLIAGE_BUNDLES=0` records them per frame as before.
pub fn bundles_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_FOLIAGE_BUNDLES").map_or(true, |v| v.trim() != "0"))
}
/// One extra original pass over the same Foliage draws (`map_foliage_opaque`):
/// its own pipeline and contracts, bound by [`FoliageWindowGpu::bind_input`] from the same
/// resources as the OIT groups (same uploaded buffers, textures, roots; nothing is uploaded twice).
pub struct ExtraPass {
    pub(crate) region: Option<[wgpu::RenderPipeline; 2]>,
    pub(crate) layer: Option<crate::foliage_ghost::FacesPipes>,
    pub pipeline: wgpu::RenderPipeline,
    pub layouts: Vec<wgpu::BindGroupLayout>,
    pub vertex: CallerContract,
    pub pixel: CallerContract,
    pub draw: Option<(u32, u32, u32, u32)>,
    /// The pass binds exactly the OIT groups (its layouts are the OIT pipeline's).
    pub shares_groups: bool,
}
impl FoliagePipeline {
    /// One pipeline for every raw24 Foliage23 draw of the prepared pair. `vertex`
    /// is the VS contract, `pixel` the projected PS contract.
    pub fn new(
        device: &wgpu::Device,
        modules: &StageModules,
        layout: LayoutParts,
        vertex: &CallerContract,
        pixel: &CallerContract,
    ) -> Result<Self> {
        Self::new_kind(device, modules, layout, vertex, pixel, false)
    }
    /// foliage20 1124: the pipeline of one mesh kind: raw24 (VS key 1, stride 24) or
    /// raw20 (VS key 0, stride 20, `f::pipeline_state20`). Everything but the vertex
    /// stream is the same state.
    pub fn new_kind(
        device: &wgpu::Device,
        modules: &StageModules,
        layout: LayoutParts,
        vertex: &CallerContract,
        pixel: &CallerContract,
        foliage20: bool,
    ) -> Result<Self> {
        Self::new_kind_with(device, modules, layout, vertex, pixel, foliage20, true)
    }
    /// Region foliage may use EQUAL when its matching prepass is active.
    pub fn new_kind_with(
        device: &wgpu::Device,
        modules: &StageModules,
        layout: LayoutParts,
        vertex: &CallerContract,
        pixel: &CallerContract,
        foliage20: bool,
        equal: bool,
    ) -> Result<Self> {
        Self::new_kind_cull(device, modules, layout, vertex, pixel, foliage20, equal, None)
    }
    /// [`Self::new_kind_with`], plus (when `back` names a face) a second pipeline over the same
    /// layout that culls that face (ClutterMaterial raster cull = `IsDoubleSided ? 0 : 2`, engine 2 = BACK, CCW front).
    #[allow(clippy::too_many_arguments)]
    pub fn new_kind_cull(
        device: &wgpu::Device,
        modules: &StageModules,
        layout: LayoutParts,
        vertex: &CallerContract,
        pixel: &CallerContract,
        foliage20: bool,
        equal: bool,
        back: Option<wgpu::Face>,
    ) -> Result<Self> {
        // 878d: the streamed-map hosts (traversal, foliage-scene) draw reversed-Z as the original.
        let depth = crate::scene_marks::scene_depth_format(device);
        let mut state = if foliage20 { f::pipeline_state20_with(depth) } else { f::pipeline_state_with(depth) }.reversed_depth();
        // The original 0x1000000 registration tests EQUAL against the key-4 prepass
        // depth when the prepass of this mesh kind is drawn (D2R_FOLIAGE_OPAQUE=0: host GreaterEqual).
        if let Some(c) = crate::map_foliage_opaque::oit_compare(foliage20).filter(|_| equal) {
            state.depth.depth_compare = Some(c);
        }
        Self::weighted_pipelines(device, modules, layout, vertex, pixel, state, back, back.is_none())
    }

    /// Build both raster variants with the same weighted pass state.
    pub fn new_weighted_with_state(
        device: &wgpu::Device,
        modules: &StageModules,
        layout: LayoutParts,
        vertex: &CallerContract,
        pixel: &CallerContract,
        state: f::PipelineState,
        back: Option<wgpu::Face>,
    ) -> Result<Self> {
        Self::weighted_pipelines(device, modules, layout, vertex, pixel, state, back, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn weighted_pipelines(
        device: &wgpu::Device,
        modules: &StageModules,
        layout: LayoutParts,
        vertex: &CallerContract,
        pixel: &CallerContract,
        state: f::PipelineState,
        back: Option<wgpu::Face>,
        region: bool,
    ) -> Result<Self> {
        let stride = state.stride;
        let foliage20 = stride == 20;
        let mut attributes = Vec::new();
        for (semantic, format, offset) in state.vertex {
            if let Some((_, location)) = modules.vertex_locations.iter().find(|(s, _)| *s == semantic) {
                attributes.push(wgpu::VertexAttribute { format, offset, shader_location: *location });
            }
        }
        let targets = state.targets.clone().map(Some);
        let make = |primitive: wgpu::PrimitiveState| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(if foliage20 { "foliage20 1124 original OIT pipeline (stride 20)" } else { "foliage original OIT pipeline" }),
            layout: Some(&layout.pipeline_layout),
            vertex: wgpu::VertexState {
                module: &modules.vertex,
                entry_point: Some(&modules.vertex_entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: stride,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attributes,
                })],
            },
            primitive,
            depth_stencil: Some(state.depth.clone()),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &modules.fragment,
                entry_point: Some(&modules.fragment_entry),
                compilation_options: Default::default(),
                targets: &targets,
            }),
            multiview_mask: None,
            cache: None,
        });
        let pipeline = make(state.primitive);
        let pipeline_back = back.map(|face| make(wgpu::PrimitiveState { cull_mode: Some(face), ..state.primitive }));
        let region_pipes = if region { region_variants(state.primitive, make) } else { None };
        let weighted_ghost = region.then(|| {
            let mut ghost_depth = state.depth.clone();
            ghost_depth.format = wgpu::TextureFormat::Depth32Float;
            ghost_depth.depth_compare = Some(wgpu::CompareFunction::Equal);
            ghost_depth.depth_write_enabled = Some(false);
            [Some(wgpu::Face::Back), None, Some(wgpu::Face::Front)].map(|cull_mode| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("foliage ghost weighted"),
                    layout: Some(&layout.pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &modules.vertex,
                        entry_point: Some(&modules.vertex_entry),
                        compilation_options: Default::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: stride,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &attributes,
                        })],
                    },
                    primitive: wgpu::PrimitiveState { cull_mode, ..state.primitive },
                    depth_stencil: Some(ghost_depth.clone()),
                    multisample: wgpu::MultisampleState::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &modules.fragment,
                        entry_point: Some(&modules.fragment_entry),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            })
        });
        Ok(Self { pipeline, pipeline_back, region: region_pipes, weighted_ghost, layouts: layout.bind_group_layouts, vertex: vertex.clone(), pixel: pixel.clone(), draw: modules.draw, stride, other: Default::default(), extra: Default::default(), dither: Default::default(), casters: Default::default() })
    }
    /// Attaches the extra passes of this mesh kind, once, before any window binds.
    pub fn attach_extra(&self, passes: Vec<ExtraPass>) -> Result<()> {
        self.attach_extra_with_dither(passes, None)
    }
    pub fn attach_extra_with_dither(&self, passes: Vec<ExtraPass>, dither: Option<ExtraPass>) -> Result<()> {
        self.extra.set(passes).map_err(|_| "bush: extra foliage passes already attached".to_string())?;
        if let Some(d) = dither {
            let _ = self.dither.set(d);
        }
        Ok(())
    }
    /// The attached extra passes of this mesh kind (empty when none).
    pub fn extra(&self) -> &[ExtraPass] {
        self.extra.get().map(Vec::as_slice).unwrap_or(&[])
    }
    pub fn dither(&self) -> Option<&ExtraPass> {
        self.dither.get()
    }
    pub fn draws_solid(&self) -> bool {
        self.extra().len() >= 2
    }
    /// light1124: attaches this kind's foliage caster pass, once, before any window binds.
    pub fn attach_casters(&self, casters: FoliageCasters) -> Result<()> {
        self.casters.set(casters).map_err(|_| "light1124: foliage casters already attached".into())
    }
    /// light1124: the attached foliage caster pass of this kind.
    pub fn casters(&self) -> Option<&FoliageCasters> {
        self.casters.get()
    }
    /// This kind's bind group layouts (an extra pass may share them).
    pub fn bind_group_layouts(&self) -> &[wgpu::BindGroupLayout] {
        &self.layouts
    }
    /// This kind's VS contract, projected PS contract and VS draw transport.
    pub fn contracts(&self) -> (&CallerContract, &CallerContract, Option<(u32, u32, u32, u32)>) {
        (&self.vertex, &self.pixel, self.draw)
    }
    /// foliage20 1124: attaches the pipeline of the other mesh kind, once (shared state built
    /// from either kind's pair first). Both must share the projected PS contract (same
    /// original PS, same caller, same t4/t5/t8 bindings).
    pub fn attach_other(&self, other: FoliagePipeline) -> Result<()> {
        if other.foliage20() == self.foliage20() || other.other.get().is_some() {
            return Err("foliage20: a pipeline takes one pipeline of the other mesh kind".into());
        }
        if other.pixel != self.pixel {
            return Err("foliage20: the other kind's PS contract differs".into());
        }
        self.other.set(Box::new(other)).map_err(|_| "foliage20: the other mesh kind is already attached".into())
    }
    /// Vertex stream stride of this pipeline.
    pub fn stride(&self) -> u64 {
        self.stride
    }
    /// True for the stride-20 pipeline (VS key 0).
    pub fn foliage20(&self) -> bool {
        self.stride == 20
    }
    /// True when draws of this mesh kind have a pipeline.
    pub fn has_kind(&self, foliage20: bool) -> bool {
        self.foliage20() == foliage20 || self.other.get().is_some()
    }
    /// The pipeline of a draw's mesh kind; a draw whose kind has no pipeline is refused.
    pub fn for_draw(&self, foliage20: bool) -> Result<&FoliagePipeline> {
        if self.foliage20() == foliage20 {
            return Ok(self);
        }
        match self.other.get() {
            Some(p) => Ok(p),
            None if foliage20 => Err("stride-20 Foliage draw without the VS key 0 (raw20) pipeline".into()),
            None => Err("raw24 Foliage draw without the VS key 1 (raw24) pipeline".into()),
        }
    }
}

pub(crate) struct DrawGpu {
    pub(crate) face: Option<wgpu::Face>,
    /// foliage20 1124: drawn with the raw20 pipeline.
    pub(crate) foliage20: bool,
    pub(crate) vertices: crate::map_streaming_gpu::BufferRange,
    pub(crate) indices: crate::map_streaming_gpu::BufferRange,
    pub(crate) index_count: u32,
    pub(crate) groups: Vec<GroupOff>,
    /// Groups of each extra pass of the draw's kind (empty when it shares the OIT groups).
    pub(crate) extra: Vec<Vec<GroupOff>>,
    pub(crate) dither: Option<Vec<GroupOff>>,
    /// light1124: caster groups per view ring slot (None: the kind has no caster pass).
    casters: Option<Vec<Vec<GroupOff>>>,
}
/// perfb dynoff: a draw's group and its dynamic offsets (binding order; empty for a static layout).
pub(crate) type GroupOff = (wgpu::BindGroup, Vec<u32>);
/// One streamed window's Foliage23 draws, bound to actual uploaded resources.
/// Placement of the 7 setter roots of every draw in the window's frame-roots
/// buffer. `PerDraw` is the 880 `FrameBanks` layout (draw-major, `SETTER_ROOTS`
/// order). `Grouped` (878c) binds the bytes each draw reads from where they are
/// identical by construction: root 0 per draw (constant under the fixed camera
/// rotation, written once), then roots 3/10/14/15/17/24 once per source-root
/// group (rewritten per frame). The bound bytes are identical; only the number
/// of uploaded copies changes.
#[derive(Clone, Debug)]
pub enum RootLayout {
    PerDraw,
    Grouped { of_draw: Vec<usize>, groups: usize },
}
impl RootLayout {
    fn buffer_bytes(&self, draws: usize) -> u64 {
        match self {
            Self::PerDraw => (draws * FRAME_ROOT_BYTES) as u64,
            Self::Grouped { groups, .. } => (draws as u64 + *groups as u64 * (SETTER_ROOTS.len() as u64 - 1)) * ROOT_BYTES,
        }
    }
    /// Byte offset of setter root `i` (index into `SETTER_ROOTS`) of draw `n`.
    pub(crate) fn offset(&self, draws: usize, n: usize, i: usize) -> u64 {
        match self {
            Self::PerDraw => ((n * SETTER_ROOTS.len() + i) as u64) * ROOT_BYTES,
            Self::Grouped { .. } if SETTER_ROOTS[i] == 0 => n as u64 * ROOT_BYTES,
            Self::Grouped { of_draw, .. } => (draws as u64 + (of_draw[n] * (SETTER_ROOTS.len() - 1) + i - 1) as u64) * ROOT_BYTES,
        }
    }
}

/// Neighbouring draws of a window, pre-recorded per camera pass (`map_foliage_cells`).
struct Cell {
    bounds: cells::SwayBox,
    members: Vec<usize>,
    draws: usize,
    oit: wgpu::RenderBundle,
    /// Extra pass `i` (bush key 4 / key 1): (bundle, draws); None: no draw of the cell has it. Empty with
    /// `D2R_FOLIAGE_BUNDLES=0` (direct recording).
    extra: Vec<Option<(wgpu::RenderBundle, usize)>>,
}

pub struct FoliageWindowGpu {
    /// bank_template P3: the payload-free check of the window (the candidate, its draw byte
    /// views and textures are dropped after bind; the bytes live only on the GPU).
    token: PreparedToken,
    pub(crate) draws: Vec<DrawGpu>,
    pub(crate) frame_roots: wgpu::Buffer,
    pub(crate) layout: RootLayout,
    _grid: [wgpu::Buffer; 3],
    _draw_words: [Option<wgpu::Buffer>; 2],
    /// Draw words of the extra passes.
    _extra_words: Vec<Option<wgpu::Buffer>>,
    /// light1124: draw words of the caster passes ([raw24, raw20]).
    _caster_words: [Option<wgpu::Buffer>; 2],
    /// light1124: per draw, the caster pipeline index of its placement rule (None: gated out by
    /// shadowMask, or no rule); empty until [`Self::set_caster_gate`] (no caster draws).
    caster_gate: Vec<Option<u8>>,
    _never: wgpu::Sampler,
    pub zero_bound: Vec<u32>,
    pub never_samplers: Vec<u32>,
    /// Some draw binds PS t39 to the shadow array, so this
    /// window's PS b10 may carry the receiver rows.
    pub receives_shadow: bool,
    /// The bounds and draws of every cell, taken by [`Self::build_bundles`].
    cell_draws: Vec<(cells::SwayBox, Vec<usize>)>,
    /// 900: the window's draws pre-recorded once (see [`Self::build_bundles`]).
    cells: Vec<Cell>,
    near_cells: Vec<usize>,
    draw_centers: Vec<[f32; 3]>,
    draw_boxes: Vec<Option<[[f32; 3]; 2]>>,
    /// The view and wind of the last [`Self::write_grouped_frame`] (None: every cell is drawn).
    view: Option<cells::FrameView>,
    /// Whole-window admitted caster draws and union AABB per view ring slot, after the gate.
    caster_bundles: Option<(Option<[[f32; 3]; 2]>, usize, [wgpu::RenderBundle; CASTER_SLOTS])>,
    hidden: std::collections::BTreeSet<usize>,
    pub(crate) ghost: Option<crate::foliage_ghost::GhostWindow>,
    /// 900c: the upload lease of the bound buffer ranges and textures (arena ranges
    /// are reused once the window's uploads are released), as the other domains hold it.
    /// parts B1.0: the bind input's lease only (bank_template P3: the candidate and its CPU
    /// payload are not kept after bind).
    _lease: Arc<dyn crate::map_bind_input_foliage::FoliageBindSource>,
    /// grass_clutter: the resources bound to the window's first draw, (stage 0 VS / 1 PS, register
    /// class, register, resource) without the draw words; the Clutter draw binds its PS group from
    /// them (HOST POLICY). Keyed by register, not binding: binding numbers differ between pairs.
    pub draw0_resources: Vec<(u32, RegisterClass, u32, BoundResource)>,
}
/// grass_clutter: an owned handle of one bound draw resource.
#[derive(Clone, Debug)]
pub enum BoundResource {
    Buffer { buffer: wgpu::Buffer, offset: u64, size: u64 },
    /// `comparison`: a comparison sampler (host s6/s7 or the compare=Never sampler).
    Sampler { sampler: wgpu::Sampler, comparison: bool },
    /// `zero`: a zero (NULL view) texture.
    View { view: wgpu::TextureView, zero: bool },
}
impl BoundResource {
    pub fn resource(&self) -> wgpu::BindingResource<'_> {
        match self {
            Self::Buffer { buffer, offset, size } => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer, offset: *offset, size: wgpu::BufferSize::new(*size) }),
            Self::Sampler { sampler, .. } => wgpu::BindingResource::Sampler(sampler),
            Self::View { view, .. } => wgpu::BindingResource::TextureView(view),
        }
    }
}
impl FoliageWindowGpu {
    /// Background factory over the pipeline's prepared contracts. Constant
    /// roots outside `SETTER_ROOTS` bind the shared uploaded original bank
    /// directly; the 7 setter roots bind the window's frame-roots buffer,
    /// rewritten with one queue write per frame. Physically required NULL
    /// slots bind the shared zero resource of the declared type (880a).
    #[allow(clippy::too_many_arguments)]
    pub fn bind(
        device: &wgpu::Device,
        pipeline: &FoliagePipeline,
        zero: &ZeroResources,
        samplers: &HostSamplers,
        candidate: Arc<Candidate>,
        grid: &HostGridBytes,
        uploaded: &UploadedWindow,
    ) -> Result<Self> {
        Self::bind_with_layout(device, pipeline, zero, samplers, candidate, grid, uploaded, RootLayout::PerDraw)
    }
    /// As [`Self::bind`] with an explicit setter-root layout.
    #[allow(clippy::too_many_arguments)]
    pub fn bind_with_layout(
        device: &wgpu::Device,
        pipeline: &FoliagePipeline,
        zero: &ZeroResources,
        samplers: &HostSamplers,
        candidate: Arc<Candidate>,
        grid: &HostGridBytes,
        uploaded: &UploadedWindow,
        layout: RootLayout,
    ) -> Result<Self> {
        Self::bind_lit(device, pipeline, zero, samplers, candidate, grid, uploaded, layout, None, false)
    }
    /// As [`Self::bind_with_layout`]. `lights`: t4/t5/t8 bind these shared per-frame light
    /// buffers (sized exactly as `grid`) instead of a static copy of `grid`. `unit_light`:
    /// PS CB2 (root 16) binds a copy of the original root with flag bit 1 set (894c).
    #[allow(clippy::too_many_arguments)]
    pub fn bind_lit(
        device: &wgpu::Device,
        pipeline: &FoliagePipeline,
        zero: &ZeroResources,
        samplers: &HostSamplers,
        candidate: Arc<Candidate>,
        grid: &HostGridBytes,
        uploaded: &UploadedWindow,
        layout: RootLayout,
        lights: Option<&[wgpu::Buffer; 3]>,
        unit_light: bool,
    ) -> Result<Self> {
        candidate.check()?;
        if let RootLayout::Grouped { of_draw, groups } = &layout {
            if of_draw.len() != candidate.draws().len() || of_draw.iter().any(|g| g >= groups) {
                return Err("grouped root layout does not match the window's draws".into());
            }
        }
        let input = Arc::new(FoliageBindInput::from_packet(uploaded, candidate)?);
        Self::bind_input(device, pipeline, zero, samplers, input, grid, layout, lights, unit_light)
    }
    /// parts B1.0: as [`Self::bind_lit`] from a prepared [`FoliageBindInput`] (packet route:
    /// [`FoliageBindInput::from_packet`]; B1.2: instance lists and the GPU asset cache).
    #[allow(clippy::too_many_arguments)]
    pub fn bind_input(
        device: &wgpu::Device,
        pipeline: &FoliagePipeline,
        zero: &ZeroResources,
        samplers: &HostSamplers,
        input: Arc<FoliageBindInput>,
        grid: &HostGridBytes,
        layout: RootLayout,
        lights: Option<&[wgpu::Buffer; 3]>,
        unit_light: bool,
    ) -> Result<Self> {
        Self::bind_input_with_caster_view(device, pipeline, zero, samplers, input, grid, layout, lights, unit_light, None)
    }

    /// Bind an isolated consumer's caster views while sharing the original
    /// foliage pipeline and otherwise using the same draw resources.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind_input_with_caster_view(
        device: &wgpu::Device, pipeline: &FoliagePipeline, zero: &ZeroResources, samplers: &HostSamplers,
        input: Arc<FoliageBindInput>, grid: &HostGridBytes, layout: RootLayout,
        lights: Option<&[wgpu::Buffer; 3]>, unit_light: bool, caster_view: Option<&wgpu::Buffer>,
    ) -> Result<Self> {
        Self::bind_input_with_fades(device, pipeline, zero, samplers, input, grid, layout, lights, unit_light, caster_view, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind_input_with_fades(
        device: &wgpu::Device, pipeline: &FoliagePipeline, zero: &ZeroResources, samplers: &HostSamplers,
        input: Arc<FoliageBindInput>, grid: &HostGridBytes, layout: RootLayout,
        lights: Option<&[wgpu::Buffer; 3]>, unit_light: bool, caster_view: Option<&wgpu::Buffer>,
        fades: Option<&[bool]>,
    ) -> Result<Self> {
        use wgpu::util::DeviceExt;
        let caster_slots = match caster_view {
            Some(view) if view.size() >= ROOT_BYTES && view.size() % ROOT_BYTES == 0 => (view.size() / ROOT_BYTES) as usize,
            Some(_) => return Err("invalid private foliage caster CB3 extent".into()),
            None => CASTER_SLOTS,
        };
        input.check()?;
        let candidate = input.candidate.clone();
        if let RootLayout::Grouped { of_draw, groups } = &layout {
            if of_draw.len() != candidate.draws().len() || of_draw.iter().any(|g| g >= groups) {
                return Err("grouped root layout does not match the window's draws".into());
            }
        }
        let storage = |label, contents: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage: wgpu::BufferUsages::STORAGE })
        };
        let grid_buffers = match lights {
            Some(l) => {
                let sizes = [grid.count.len(), grid.indices.len(), grid.records.len()];
                // T4/t5 form a pair. The shared t8 may exceed the sealed records (map_lights::T8_ALLOC_BYTES
                // capacity; the per-frame payload is checked by check_light_grid).
                if !shared_light_extents_ok([l[0].size(), l[1].size(), l[2].size()], sizes.map(|n| n as u64)) {
                    return Err("shared light buffers differ from the sealed grid extents".into());
                }
                l.clone()
            }
            None => [
                storage("foliage host grid t4 count", &grid.count),
                storage("foliage host grid t5 indices", &grid.indices),
                storage("foliage host grid t8 records", &grid.records),
            ],
        };
        // PS CB2 (root 16) is a constant root bound from the original bank; the unit-light
        // flag (CB2[20].x bit 1, original lightMask 19) needs a patched copy per draw.
        const FLAG_ROOT: u64 = 16;
        let has_fades = fades.is_some_and(|f| f.len() == candidate.draws().len() && f.iter().any(|&v| v));
        let (unit_roots, unit_bytes) = if unit_light || has_fades {
            let mut bytes = vec![0u8; candidate.draws().len() * ROOT_BYTES as usize];
            for (d, dst) in candidate.draws().iter().zip(bytes.chunks_mut(ROOT_BYTES as usize)) {
                d.bank.read_exact_at(FLAG_ROOT * ROOT_BYTES, dst).map_err(err)?;
                if unit_light {
                    let flags = u32::from_le_bytes(dst[320..324].try_into().unwrap()) | 2;
                    dst[320..324].copy_from_slice(&flags.to_le_bytes());
                }
            }
            let usage = wgpu::BufferUsages::UNIFORM | if has_fades { wgpu::BufferUsages::COPY_DST } else { wgpu::BufferUsages::empty() };
            let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("foliage_c unit-light CB2 roots"), contents: &bytes, usage });
            (Some(buf), if has_fades { bytes } else { vec![] })
        } else {
            (None, vec![])
        };
        // foliage20 1124: every draw's pipeline exists before anything is created.
        for d in candidate.draws() {
            pipeline.for_draw(d.foliage20)?;
        }
        let words_of = |p: &FoliagePipeline| {
            p.draw.map(|(_, _, bytes, first_instance)| {
                let mut words = vec![0u8; bytes as usize];
                // DrawIndexed first instance is 0 for every Foliage draw.
                words[first_instance as usize..first_instance as usize + 4].copy_from_slice(&0u32.to_le_bytes());
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("foliage draw words"),
                    contents: &words,
                    usage: wgpu::BufferUsages::UNIFORM,
                })
            })
        };
        // [raw24, raw20] draw words (each pipeline's own VS draw transport).
        let kinds = [false, true].map(|k| candidate.draws().iter().any(|d| d.foliage20 == k));
        let draw_words = [false, true].map(|k| if kinds[usize::from(k)] { pipeline.for_draw(k).ok().and_then(words_of) } else { None });
        // Each extra pass's own VS draw transport.
        let extra_words: [Vec<Option<wgpu::Buffer>>; 2] = [false, true].map(|k| match pipeline.for_draw(k) {
            Ok(p) if kinds[usize::from(k)] => p
                .extra()
                .iter()
                .map(|x| {
                    x.draw.map(|(_, _, bytes, first_instance)| {
                        let mut words = vec![0u8; bytes as usize];
                        words[first_instance as usize..first_instance as usize + 4].copy_from_slice(&0u32.to_le_bytes());
                        device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("bush extra pass draw words"), contents: &words, usage: wgpu::BufferUsages::UNIFORM })
                    })
                })
                .collect(),
            _ => vec![],
        });
        // light1124: the caster pass's own VS draw transport (per mesh kind).
        let caster_words: [Option<wgpu::Buffer>; 2] = [false, true].map(|k| match pipeline.for_draw(k) {
            Ok(p) if kinds[usize::from(k)] => p.casters().and_then(|c| {
                c.draw.map(|(_, _, bytes, first_instance)| {
                    let mut words = vec![0u8; bytes as usize];
                    words[first_instance as usize..first_instance as usize + 4].copy_from_slice(&0u32.to_le_bytes());
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("light1124 foliage caster draw words"), contents: &words, usage: wgpu::BufferUsages::UNIFORM })
                })
            }),
            _ => None,
        });
        let dither_words: [Option<wgpu::Buffer>; 2] = [false, true].map(|k| match pipeline.for_draw(k) {
            Ok(p) if kinds[usize::from(k)] => p.dither().and_then(|x| {
                x.draw.map(|(_, _, bytes, first_instance)| {
                    let mut words = vec![0u8; bytes as usize];
                    words[first_instance as usize..first_instance as usize + 4].copy_from_slice(&0u32.to_le_bytes());
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("foliage dither draw words"), contents: &words, usage: wgpu::BufferUsages::UNIFORM })
                })
            }),
            _ => None,
        });
        let never = device.create_sampler(&f::never_comparison_sampler_descriptor());
        let mut unread_desc = f::never_comparison_sampler_descriptor();
        unread_desc.compare = None;
        unread_desc.label = Some("foliage unread declaration sampler (never sampled)");
        let unread_sampler = device.create_sampler(&unread_desc);
        let draws_n = candidate.draws().len();
        let any_dither = has_fades && [false, true].into_iter().any(|k| kinds[usize::from(k)] && pipeline.for_draw(k).is_ok_and(|p| p.dither().is_some()));
        let frame_roots = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("foliage window frame setter roots"),
            size: layout.buffer_bytes(draws_n),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST | if clutter_tblend() || any_dither { wgpu::BufferUsages::COPY_SRC } else { wgpu::BufferUsages::empty() },
            mapped_at_creation: false,
        });
        let ghost = if has_fades {
            let dither = any_dither.then(|| crate::foliage_ghost::DitherRoots::new(device, layout.buffer_bytes(draws_n)));
            Some(crate::foliage_ghost::GhostWindow::new(unit_roots.clone().unwrap(), &unit_bytes, fades.unwrap(), dither))
        } else {
            None
        };
        let physical = |r: &d2r_shader_iridia::resource_contract::ResourceContract| !matches!(r.resource, K::UnreadDeclaration { .. });
        let mut zero_bound = std::collections::BTreeSet::new();
        let mut never_samplers = std::collections::BTreeSet::new();
        let mut receives_shadow = false;
        let shadow = zero.shadow.get();
        let mut draws = Vec::with_capacity(draws_n);
        let mut draw0_resources = Vec::new();
        // This window's groups by content; the previous draw's group per slot.
        let mut cache: std::collections::HashMap<(wgpu::BindGroupLayout, Vec<(u32, Key)>), wgpu::BindGroup> = std::collections::HashMap::new();
        let mut last: std::collections::HashMap<(usize, usize), wgpu::BindGroup> = std::collections::HashMap::new();
        type Class = (bool, wgpu::Buffer, u64, u64, wgpu::Buffer, u64, u64, u32, Vec<(u32, Key)>);
        let mut classes: std::collections::HashSet<Class> = std::collections::HashSet::new();
        let oit_tex: std::cell::RefCell<Vec<(u32, Key)>> = std::cell::RefCell::new(Vec::new());
        for (n, d) in candidate.draws().iter().enumerate() {
            let kind_pipeline = pipeline.for_draw(d.foliage20)?;
            let vertices = input.draws[n].vertices.clone();
            let indices = input.draws[n].indices.clone();
            let original = &input.draws[n].bank;
            // The same resolution for the OIT pass, each extra pass and (light1124)
            // the caster pass of view ring slot s; `only`: build just that group (the caster
            // slots 1..2 rebuild only the group holding VS b3).
            let mut build = |which: Which, only: Option<usize>| -> Result<Vec<GroupOff>> {
            type Parts<'p> = (&'p CallerContract, &'p CallerContract, Option<(u32, u32, u32, u32)>, &'p [wgpu::BindGroupLayout], &'p Option<wgpu::Buffer>);
            let (pv, pp, pdraw, players, draw_words): Parts<'_> = match which {
                Which::Oit => (&kind_pipeline.vertex, &kind_pipeline.pixel, kind_pipeline.draw, &kind_pipeline.layouts, &draw_words[usize::from(d.foliage20)]),
                Which::Extra(i) => {
                    let x = &kind_pipeline.extra()[i];
                    (&x.vertex, &x.pixel, x.draw, &x.layouts, &extra_words[usize::from(d.foliage20)][i])
                }
                Which::Dither => {
                    let x = kind_pipeline.dither().ok_or("foliage ghost dither without a dither pass")?;
                    (&x.vertex, &x.pixel, x.draw, &x.layouts, &dither_words[usize::from(d.foliage20)])
                }
                Which::Caster(_) => {
                    let c = kind_pipeline.casters().ok_or("light1124: caster groups without a caster pass")?;
                    (&c.vertex, &c.pixel, c.draw, &c.layouts, &caster_words[usize::from(d.foliage20)])
                }
            };
            // NULL slots of this draw that the projected PS still reads.
            let ps_zero: Vec<u32> = pp
                .resources
                .iter()
                .filter(|r| physical(r) && r.class == RegisterClass::ShaderResource)
                .filter(|r| matches!(d.srvs[64 + r.register as usize], f::Srv::TypedNull(_)))
                // A kept t39 binds the shadow array, not a zero slot.
                .filter(|r| !(r.register == 39 && shadow.is_some()))
                .map(|r| r.register)
                .collect();
            let mut views = Vec::new();
            let mut view_keys: Vec<(wgpu::Texture, wgpu::TextureViewDimension)> = Vec::new();
            let mut entries: BTreeMap<u32, Vec<(u32, Res)>> = BTreeMap::new();
            let mut registers: BTreeMap<(u32, u32), (u32, RegisterClass, u32)> = BTreeMap::new();
            for (contract, stage) in [(pv, 0usize), (pp, 1usize)] {
                for r in contract.resources.iter().filter(|r| physical(r)) {
                    let res = match (&r.resource, r.class) {
                        (K::ConstantBuffer { .. }, RegisterClass::ConstantBuffer) => {
                            let root = stage * 14 + r.register as usize;
                            if let (Which::Caster(slot), 3) = (which, root) {
                                // light1124: VS b3 of the caster pass = the slice's caster view (895 ring slot).
                                entries.entry(r.group).or_default().push((r.binding, Res::CasterView(slot as u64 * ROOT_BYTES)));
                                continue;
                            }
                            match SETTER_ROOTS.iter().position(|s| *s == root) {
                                Some(i) => Res::Frame(layout.offset(draws_n, n, i)),
                                None if root as u64 == FLAG_ROOT && unit_roots.is_some() => Res::UnitRoot(n as u64 * ROOT_BYTES),
                                None => Res::Original(root as u64 * ROOT_BYTES),
                            }
                        }
                        // S3 / s6 of a receiving caller are the shadow targets' own.
                        (K::Sampler { .. }, _) if stage == 1 && matches!(r.register, 3 | 6) && shadow.is_some() => Res::ShadowSampler(r.register),
                        (K::Sampler { comparison }, _) => {
                            let zero_users = COMPARISON_USERS.iter().find(|(s, _)| *s == r.register).is_some_and(|(_, users)| {
                                let bound: Vec<u32> = users
                                    .iter()
                                    .copied()
                                    .filter(|t| pp.resources.iter().any(|x| physical(x) && x.class == RegisterClass::ShaderResource && x.register == *t))
                                    .collect();
                                !bound.is_empty() && bound.iter().all(|t| ps_zero.contains(t))
                            });
                            if *comparison && stage == 1 && zero_users {
                                never_samplers.insert(r.register);
                                Res::Never
                            } else if !*comparison && f::HostSampler::for_register(r.register).comparison {
                                // A projected-unread comparison sampler that the module
                                // re-declares as a plain sampler: never sampled.
                                Res::Unread
                            } else {
                                Res::Sampler(r.register as usize)
                            }
                        }
                        (K::StructuredBuffer { .. } | K::TypedBuffer { .. }, _) => match r.register {
                            4 => Res::Grid(0),
                            5 => Res::Grid(1),
                            8 => Res::Grid(2),
                            _ => return Err(format!("unexpected buffer t{}", r.register)),
                        },
                        // 930: PS t42 = the original ASSAO factor FA40 (global table slot 12).
                        (K::Texture { dimension, arrayed, .. }, _) if stage == 1 && r.register == 42 && zero.ao_t42.get().is_some() => {
                            if declared_view(dimension, *arrayed)? != wgpu::TextureViewDimension::D2 {
                                return Err("foliage t42 is not a 2D texture".into());
                            }
                            Res::Ao
                        }
                        // PS t39 kept by the projection = the shadow array.
                        (K::Texture { dimension, arrayed, .. }, _) if stage == 1 && r.register == 39 && shadow.is_some() => {
                            if declared_view(dimension, *arrayed)? != wgpu::TextureViewDimension::D2Array {
                                return Err("foliage t39 is not a 2D array".into());
                            }
                            receives_shadow = true;
                            Res::Shadow
                        }
                        (K::Texture { dimension, arrayed, sample, .. }, _) => match &d.srvs[stage * 64 + r.register as usize] {
                            f::Srv::TypedNull(_) => {
                                let dim = match declared_view(dimension, *arrayed)? {
                                    wgpu::TextureViewDimension::D2 => ZeroDim::D2,
                                    wgpu::TextureViewDimension::D2Array => ZeroDim::D2Array,
                                    wgpu::TextureViewDimension::Cube => ZeroDim::Cube,
                                    _ => ZeroDim::D3,
                                };
                                zero_bound.insert(r.register);
                                Res::Zero(ZeroKey { dim, depth: sample == "depth" })
                            }
                            f::Srv::Texture { source, .. } => {
                                let t = input.texture(source.identity())?;
                                view_keys.push((t.clone(), declared_view(dimension, *arrayed)?));
                                views.push(t.create_view(&wgpu::TextureViewDescriptor {
                                    label: Some("foliage original texture"),
                                    dimension: Some(declared_view(dimension, *arrayed)?),
                                    ..Default::default()
                                }));
                                Res::View(views.len() - 1)
                            }
                            f::Srv::HostPointGrid { slot } => return Err(format!("host grid t{slot} declared as texture")),
                        },
                        (other, _) => return Err(format!("Foliage resource unsupported: {other:?}")),
                    };
                    registers.insert((r.group, r.binding), (stage as u32, r.class, r.register));
                    entries.entry(r.group).or_default().push((r.binding, res));
                }
            }
            if let (Some((group, binding, _, _)), Some(_)) = (pdraw, draw_words.as_ref()) {
                entries.entry(group).or_default().push((binding, Res::DrawWords));
            }
            let mut groups = Vec::with_capacity(players.len());
            for (g, layout) in players.iter().enumerate() {
                if only.is_some_and(|o| o != g) {
                    continue;
                }
                let list = entries.get(&(g as u32)).map(Vec::as_slice).unwrap_or(&[]);
                let mut out = Vec::with_capacity(list.len());
                // perfb dynoff: the layout's dynamic constant buffers bind at offset 0; the draw passes the offset.
                let dynamic_bindings = crate::dynoff::bindings(layout);
                let mut offs: Vec<(u32, u64)> = Vec::with_capacity(dynamic_bindings.len());
                for (binding, res) in list {
                    let resource = match res {
                        Res::Original(offset) => wgpu::BindingResource::Buffer(original.binding(*offset, wgpu::BufferSize::new(ROOT_BYTES))),
                        Res::Frame(offset) => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: if which == Which::Dither {
                                &ghost.as_ref().and_then(|g| g.dither.as_ref()).expect("dither frame roots").roots
                            } else {
                                &frame_roots
                            },
                            offset: *offset,
                            size: wgpu::BufferSize::new(ROOT_BYTES),
                        }),
                        Res::UnitRoot(offset) => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: unit_roots.as_ref().unwrap(),
                            offset: *offset,
                            size: wgpu::BufferSize::new(ROOT_BYTES),
                        }),
                        Res::Grid(i) => grid_buffers[*i].as_entire_binding(),
                        Res::Sampler(i) => wgpu::BindingResource::Sampler(&samplers.0[*i]),
                        Res::Never => wgpu::BindingResource::Sampler(&never),
                        Res::Unread => wgpu::BindingResource::Sampler(&unread_sampler),
                        Res::Zero(key) => wgpu::BindingResource::TextureView(zero.view(*key)?),
                        Res::View(i) => wgpu::BindingResource::TextureView(&views[*i]),
                        Res::Ao => wgpu::BindingResource::TextureView(zero.ao_t42.get().unwrap()),
                        Res::Shadow => wgpu::BindingResource::TextureView(&shadow.unwrap().array),
                        Res::ShadowSampler(3) => wgpu::BindingResource::Sampler(&shadow.unwrap().s3),
                        Res::ShadowSampler(_) => wgpu::BindingResource::Sampler(&shadow.unwrap().s6),
                        Res::DrawWords => draw_words.as_ref().unwrap().as_entire_binding(),
                        Res::CasterView(offset) => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: caster_view.unwrap_or(&kind_pipeline.casters().ok_or("light1124: caster view without a caster pass")?.view_cb),
                            offset: *offset,
                            size: wgpu::BufferSize::new(ROOT_BYTES),
                        }),
                    };
                    if n == 0 {
                        let owned = match &resource {
                            wgpu::BindingResource::Buffer(b) => Some(BoundResource::Buffer { buffer: b.buffer.clone(), offset: b.offset, size: b.size.map_or(b.buffer.size() - b.offset, |s| s.get()) }),
                            wgpu::BindingResource::Sampler(s) => Some(BoundResource::Sampler {
                                sampler: (*s).clone(),
                                comparison: match res {
                                    Res::Never => true,
                                    Res::Sampler(i) => f::HostSampler::for_register(*i as u32).comparison,
                                    // The receiver's s6 is the original comparison sampler
                                    // (border0 GREATER); s3 is point clamp. Recording s6 as non-comparison made
                                    // Clutter (which reuses draw 0's resources) fall back to the host LessEqual
                                    // s6 against this shadow array: every texel failed, weeds took ambient only.
                                    Res::ShadowSampler(r) => *r == 6 && s6_comparison(),
                                    _ => false,
                                },
                            }),
                            wgpu::BindingResource::TextureView(v) => Some(BoundResource::View { view: (*v).clone(), zero: matches!(res, Res::Zero(_)) }),
                            _ => None,
                        };
                        if let (Some(o), Some(&(stage, class, register))) = (owned.filter(|_| !matches!(res, Res::DrawWords)), registers.get(&(g as u32, *binding))) {
                            draw0_resources.push((stage, class, register, o));
                        }
                    }
                    let resource = match resource {
                        wgpu::BindingResource::Buffer(b) if dynamic_bindings.contains(binding) => {
                            offs.push((*binding, b.offset));
                            wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: b.buffer, offset: 0, size: b.size })
                        }
                        _ if dynamic_bindings.contains(binding) => return Err(format!("dynoff: dynamic binding {binding} of group {g} is not a buffer").into()),
                        r => r,
                    };
                    out.push(wgpu::BindGroupEntry { binding: *binding, resource });
                }
                if offs.len() != dynamic_bindings.len() {
                    return Err(format!("dynoff: group {g} binds {} of its {} dynamic constant buffers", offs.len(), dynamic_bindings.len()).into());
                }
                // A group whose entries name the same resources as an earlier
                // group of this window (same layout, same buffers / offsets / sizes, samplers, textures + view
                // dimension) is that group; wgpu then skips the repeated set in bundles and passes.
                let key = Some(()).map(|()| {
                    let k: Vec<(u32, Key)> = out
                        .iter()
                        .zip(list)
                        .map(|(e, (_, res))| {
                            let k = match (&e.resource, res) {
                                (_, Res::View(i)) => Key::Tex(view_keys[*i].0.clone(), view_keys[*i].1),
                                (wgpu::BindingResource::Buffer(b), _) => Key::Buf(b.buffer.clone(), b.offset, b.size.map(|s| s.get())),
                                (wgpu::BindingResource::Sampler(x), _) => Key::Sampler((*x).clone()),
                                (wgpu::BindingResource::TextureView(v), _) => Key::View((*v).clone()),
                                _ => Key::Other,
                            };
                            (e.binding, k)
                        })
                        .collect();
                    (layout.clone(), k)
                });
                if let (Which::Oit, Some((_, k))) = (which, key.as_ref()) {
                    oit_tex.borrow_mut().extend(k.iter().filter(|(_, x)| !matches!(x, Key::Buf(..))).map(|(b, x)| (*b + 1000 * g as u32, x.clone())));
                }
                let key = key.filter(|_| dedup_on());
                let reuse = key.as_ref().filter(|(_, k)| !k.iter().any(|(_, x)| matches!(x, Key::Other))).and_then(|k| cache.get(k).cloned());
                let group = match reuse {
                    Some(g) => {
                        DEDUP_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        g
                    }
                    None => {
                        let g = device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("foliage draw group"),
                            layout,
                            entries: &out,
                        });
                        if let Some(k) = key.filter(|(_, k)| !k.iter().any(|(_, x)| matches!(x, Key::Other))) {
                            cache.insert(k, g.clone());
                        }
                        g
                    }
                };
                DEDUP_GROUPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                // Timing diagnostic: a set wgpu skips = the same group as the previous draw's at this slot and pass.
                let tag = (match which { Which::Oit => 0, Which::Extra(i) => 1 + i, Which::Dither => 99, Which::Caster(s) => 100 + s }, g);
                if last.get(&tag) == Some(&group) {
                    DEDUP_REPEATS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                last.insert(tag, group.clone());
                groups.push((group, crate::dynoff::offsets(offs)?));
            }
            Ok(groups)
            };
            oit_tex.borrow_mut().clear();
            let groups = build(Which::Oit, None)?;
            classes.insert((d.foliage20, vertices.buffer().clone(), vertices.offset(), vertices.size(), indices.buffer().clone(), indices.offset(), indices.size(), d.index_count, oit_tex.borrow().clone()));
            let mut extra = Vec::with_capacity(kind_pipeline.extra().len());
            for (i, x) in kind_pipeline.extra().iter().enumerate() {
                extra.push(if x.shares_groups { vec![] } else { build(Which::Extra(i), None)? });
            }
            let dithers = fades.is_some_and(|f| f.get(n).copied().unwrap_or(false))
                && kind_pipeline.dither().is_some()
                && ghost.as_ref().is_some_and(|g| g.dither.is_some());
            let dither = dithers
                .then(|| build(Which::Dither, None))
                .transpose()
                .unwrap_or_else(|e| {
                    println!("foliage ghost dither WITHHELD for draw {n} ({e})");
                    None
                });
            // light1124: caster groups per view ring slot; only the group holding VS b3 differs.
            let casters = match kind_pipeline.casters() {
                Some(c) => {
                    let view_group = c
                        .vertex
                        .resources
                        .iter()
                        .find(|r| physical(r) && r.class == RegisterClass::ConstantBuffer && r.register == 3)
                        .map(|r| r.group as usize)
                        .ok_or("light1124: caster VS declares no b3")?;
                    let first = build(Which::Caster(0), None)?;
                    let mut slots = vec![vec![]; caster_slots];
                    for (s, out) in slots.iter_mut().enumerate().skip(1) {
                        let view = build(Which::Caster(s), Some(view_group))?.pop().ok_or("light1124: caster view group")?;
                        *out = first.iter().enumerate().map(|(g, b)| if g == view_group { view.clone() } else { b.clone() }).collect();
                    }
                    slots[0] = first;
                    Some(slots)
                }
                None => None,
            };
            draws.push(DrawGpu { face: None, foliage20: d.foliage20, vertices, indices, index_count: d.index_count, groups, extra, dither, casters });
        }
        INST_DRAWS.fetch_add(draws.len() as u64, std::sync::atomic::Ordering::Relaxed);
        INST_CLASSES.fetch_add(classes.len() as u64, std::sync::atomic::Ordering::Relaxed);
        candidate.check()?;
        let (draw_centers, draw_boxes) = draw_world_bounds(candidate.draws());
        Ok(Self {
            token: candidate.source().token(),
            draws,
            frame_roots,
            layout,
            _grid: grid_buffers,
            _draw_words: draw_words,
            _extra_words: extra_words.into_iter().flatten().chain(dither_words).collect(),
            _caster_words: caster_words,
            caster_gate: vec![],
            _never: never,
            zero_bound: zero_bound.into_iter().collect(),
            never_samplers: never_samplers.into_iter().collect(),
            receives_shadow,
            cell_draws: cells::cells(candidate.draws())?,
            cells: vec![],
            near_cells: vec![],
            draw_centers,
            draw_boxes,
            view: None,
            caster_bundles: None,
            hidden: Default::default(),
            ghost,
            _lease: input.source.clone(),
            draw0_resources: {
                let mut draw0_resources = draw0_resources;
                // Clutter's own PS CB2 = draw 0's root 16 (with the unit-light flag as bound) and the
                // original initializer's CB2[21].z = 1.0. Only map_clutter_draw consumes draw0_resources.
                if clutter_cb2_ao() {
                    if let (Some(slot), Some(d0)) = (draw0_resources.iter_mut().find(|(s, c, r, _)| *s == 1 && *c == RegisterClass::ConstantBuffer && *r == 2), candidate.draws().first()) {
                        let mut root = vec![0u8; ROOT_BYTES as usize];
                        d0.bank.read_exact_at(FLAG_ROOT * ROOT_BYTES, &mut root).map_err(err)?;
                        if unit_roots.is_some() {
                            let flags = u32::from_le_bytes(root[320..324].try_into().unwrap()) | 2;
                            root[320..324].copy_from_slice(&flags.to_le_bytes());
                        }
                        root[21 * 16 + 8..21 * 16 + 12].copy_from_slice(&1f32.to_le_bytes());
                        // g8 (1209, D2R_CLUTTER_TBLEND=1): CB2[28].xy = the terrain blend pair of the Clutter
                        // model instance, created as (terrainBlendMode 1, 0), i.e. no
                        // (1 - Ny) factor. The asm adds .x as an integer and tests .y for non-zero.
                        if clutter_tblend() {
                            // Diagnostics (not a source value): D2R_CLUTTER_TBLEND_CB2 = "x,y" overrides the pair
                            // (e.g. "1,1" = the former ModelDefinition-default hypothesis with the (1 - Ny) factor).
                            let pair = std::env::var("D2R_CLUTTER_TBLEND_CB2").ok().and_then(|v| {
                                let mut it = v.split(',').map(|x| x.trim().parse::<u32>().ok());
                                Some((it.next()??, it.next()??))
                            }).unwrap_or((1, 0));
                            root[28 * 16..28 * 16 + 4].copy_from_slice(&pair.0.to_le_bytes());
                            root[28 * 16 + 4..28 * 16 + 8].copy_from_slice(&pair.1.to_le_bytes());
                        }
                        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("clutter PS CB2 (row 21.z = 1)"), contents: &root, usage: wgpu::BufferUsages::UNIFORM });
                        slot.3 = BoundResource::Buffer { buffer, offset: 0, size: ROOT_BYTES };
                    }
                }
                draw0_resources
            },
        })
    }
    #[cfg(feature = "map-scene")]
    pub(crate) fn set_region_faces(&mut self, faces: &[Option<wgpu::Face>]) -> Result<()> {
        if faces.is_empty() {
            return Ok(());
        }
        if !self.cells.is_empty() || self.draws.len() != faces.len() {
            return Err("region foliage requires one face per draw before bundle recording".into());
        }
        for (draw, &face) in self.draws.iter_mut().zip(faces) {
            draw.face = face;
        }
        Ok(())
    }

    /// 900 (CPU frame pacing): records this window's draws once into render bundles, one per cell and camera pass:
    /// the same pipelines, bind groups, buffers and draw arguments as the direct recording, in draw order within a
    /// cell (every binding of a Foliage draw is static; per-frame data reaches the GPU through the window's
    /// frame-roots buffer). Executing them replaces per-frame re-validation of every draw in
    /// `CommandEncoder::finish`.
    pub fn set_hidden(&mut self, hidden: &std::collections::BTreeSet<usize>) {
        self.hidden.clone_from(hidden);
    }

    pub fn build_bundles(&mut self, device: &wgpu::Device, pipeline: &FoliagePipeline) -> Result<()> {
        let passes = if bundles_on() {
            [false, true].iter().filter_map(|k| pipeline.for_draw(*k).ok()).map(|p| p.extra().len()).max().unwrap_or(0)
        } else {
            0
        };
        let forward = crate::camera::pose([0.; 3], 1.).forward();
        let nearness = |p: [f32; 3]| -(p[0] * forward[0] + p[1] * forward[1] + p[2] * forward[2]);
        let mut cell_near = Vec::new();
        self.cells = std::mem::take(&mut self.cell_draws)
            .into_iter()
            .map(|(bounds, members)| {
                let oit = self.build_oit(device, pipeline, &members)?;
                let mut near = members.clone();
                near.sort_by(|&a, &b| nearness(self.draw_centers[b]).total_cmp(&nearness(self.draw_centers[a])));
                let center = if members.is_empty() {
                    [0.; 3]
                } else {
                    let sum = members.iter().fold([0f32; 3], |a, &i| [a[0] + self.draw_centers[i][0], a[1] + self.draw_centers[i][1], a[2] + self.draw_centers[i][2]]);
                    let inv = 1.0 / members.len() as f32;
                    [sum[0] * inv, sum[1] * inv, sum[2] * inv]
                };
                cell_near.push(nearness(center));
                let extra = (0..passes)
                    .map(|i| self.build_extra(device, pipeline, i, if i == DEPTH_PASS { &near } else { &members }))
                    .collect::<Result<_>>()?;
                let draws = members.len();
                Ok(Cell { bounds, members, draws, oit, extra })
            })
            .collect::<Result<_>>()?;
        let mut order: Vec<usize> = (0..self.cells.len()).collect();
        order.sort_by(|&a, &b| cell_near[b].total_cmp(&cell_near[a]));
        self.near_cells = order;
        Ok(())
    }
    /// The weighted draws `members` for the [`begin_oit_pass`] attachments: two Rgba16Float targets, read-only D32.
    ///
    /// foliage20 1124: the raw20 pipeline is set at the first stride-20 draw.
    fn build_oit(&self, device: &wgpu::Device, pipeline: &FoliagePipeline, members: &[usize]) -> Result<wgpu::RenderBundle> {
        let state = f::pipeline_state_with(crate::scene_marks::scene_depth_format(device));
        let formats = state.targets.clone().map(|t| Some(t.format));
        let mut e = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
            label: Some("900 foliage OIT draws (bundle)"),
            color_formats: &formats,
            depth_stencil: Some(wgpu::RenderBundleDepthStencil { format: state.depth.format, depth_read_only: true, stencil_read_only: true }),
            sample_count: 1,
            multiview: None,
        });
        let mut kind = None;
        for d in members.iter().map(|&i| &self.draws[i]) {
            if kind != Some((d.foliage20, d.face)) {
                let p = pipeline.for_draw(d.foliage20)?;
                e.set_pipeline(region_pipeline(&p.pipeline, p.region.as_ref(), d.face)?);
                kind = Some((d.foliage20, d.face));
            }
            for (g, (group, offs)) in d.groups.iter().enumerate() {
                e.set_bind_group(g as u32, group, offs);
            }
            e.set_vertex_buffer(0, d.vertices.slice(..));
            e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            e.draw_indexed(0..d.index_count, 0, 0..1);
        }
        Ok(e.finish(&wgpu::RenderBundleDescriptor { label: Some("900 foliage OIT draws (bundle)") }))
    }
    /// [`Self::record_extra`] recorded into a render bundle: the same draws, order,
    /// pipelines, bind groups and buffers, for the Standard props pass attachments (HDR o0 + normal o1
    /// Rgba16Float, scene depth written, stencil untouched; as `map_standard::standard_bundle_encoder`).
    /// Ok(None): no draw of `members` has the pass.
    fn build_extra(&self, device: &wgpu::Device, pipeline: &FoliagePipeline, index: usize, members: &[usize]) -> Result<Option<(wgpu::RenderBundle, usize)>> {
        let mut e = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
            label: Some("draws foliage extra pass (bundle)"),
            color_formats: &crate::formats::opaque_formats().map(Some),
            depth_stencil: Some(wgpu::RenderBundleDepthStencil { format: crate::scene_marks::scene_depth_format(device), depth_read_only: false, stencil_read_only: true }),
            sample_count: 1,
            multiview: None,
        });
        let mut bound = None;
        let mut n = 0;
        for d in members.iter().map(|&i| &self.draws[i]) {
            let kp = pipeline.for_draw(d.foliage20)?;
            let Some(x) = kp.extra().get(index) else { continue };
            let groups = if x.shares_groups { &d.groups } else { d.extra.get(index).ok_or("draws: extra pass groups missing")? };
            if groups.len() != x.layouts.len() {
                return Err("draws: extra pass groups missing".into());
            }
            if bound != Some((d.foliage20, d.face)) {
                e.set_pipeline(region_pipeline(&x.pipeline, x.region.as_ref(), d.face)?);
                bound = Some((d.foliage20, d.face));
            }
            for (g, (group, offs)) in groups.iter().enumerate() {
                e.set_bind_group(g as u32, group, offs);
            }
            e.set_vertex_buffer(0, d.vertices.slice(..));
            e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            e.draw_indexed(0..d.index_count, 0, 0..1);
            n += 1;
        }
        if n == 0 {
            return Ok(None);
        }
        Ok(Some((e.finish(&wgpu::RenderBundleDescriptor { label: Some("draws foliage extra pass (bundle)") }), n)))
    }
    /// [`Self::record_casters`] recorded once per view ring slot into render bundles for
    /// the shadow slice pass (shadow depth written, no colour, as the 900 caster chunk bundles; `shadow_format` = `map_shadows::SHADOW_FORMAT`). Call after
    /// [`Self::set_caster_gate`]; nothing is built with the switch off, no admitted caster, or an error (the
    /// direct recording then runs and reports).
    pub fn build_caster_bundles(&mut self, device: &wgpu::Device, pipeline: &FoliagePipeline, shadow_format: wgpu::TextureFormat) {
        self.caster_bundles = None;
        if !bundles_on() || self.caster_count() == 0 {
            return;
        }
        // Keep one whole-window caster bundle per slot so Vulkan native_vk caches it as a secondary command buffer.
        let members: Vec<usize> = self
            .draws
            .iter()
            .zip(&self.caster_gate)
            .enumerate()
            .filter(|(_, (d, g))| d.casters.is_some() && g.is_some())
            .map(|(i, _)| i)
            .collect();
        let bounds = union_caster_bounds(members.iter().map(|&i| self.draw_boxes.get(i).copied().flatten()));
        let build_slot = |slot: usize| -> Result<wgpu::RenderBundle> {
            let mut e = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
                label: Some("draws foliage casters (bundle)"),
                color_formats: &[],
                depth_stencil: Some(wgpu::RenderBundleDepthStencil { format: shadow_format, depth_read_only: false, stencil_read_only: true }),
                sample_count: 1,
                multiview: None,
            });
            let mut bound: Option<(bool, u8)> = None;
            for &i in &members {
                let d = &self.draws[i];
                let (Some(variant), Some(groups)) = (self.caster_gate[i], &d.casters) else { continue };
                let c = pipeline.for_draw(d.foliage20)?.casters().ok_or("light1124: caster groups without a caster pass")?;
                if bound != Some((d.foliage20, variant)) {
                    e.set_pipeline(&c.pipelines[variant as usize]);
                    bound = Some((d.foliage20, variant));
                }
                for (g, (group, offs)) in groups[slot % CASTER_SLOTS].iter().enumerate() {
                    e.set_bind_group(g as u32, group, offs);
                }
                e.set_vertex_buffer(0, d.vertices.slice(..));
                e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                e.draw_indexed(0..d.index_count, 0, 0..1);
            }
            Ok(e.finish(&wgpu::RenderBundleDescriptor { label: Some("draws foliage casters (bundle)") }))
        };
        let built: Result<Vec<wgpu::RenderBundle>> = (0..CASTER_SLOTS).map(build_slot).collect();
        let Ok(v) = built else { return };
        let Ok(arr) = <[wgpu::RenderBundle; CASTER_SLOTS]>::try_from(v) else { return };
        self.caster_bundles = Some((bounds, members.len(), arr));
    }
    /// The cells this frame's view can see.
    fn visible_cells(&self, near_first: bool) -> impl Iterator<Item = &Cell> {
        let view = self.view.filter(|_| cells::cull_on());
        (0..self.cells.len())
            .map(move |i| &self.cells[if near_first && self.near_cells.len() == self.cells.len() { self.near_cells[i] } else { i }])
            .filter(move |c| view.is_none_or(|v| c.bounds.visible(&v)))
    }
    pub fn write_frame(&self, queue: &wgpu::Queue, frame: &FrameBanks) -> Result<()> {
        if !matches!(self.layout, RootLayout::PerDraw) {
            return Err("write_frame needs the per-draw root layout".into());
        }
        write_setter_roots(queue, &self.frame_roots, self.draws.len(), frame)
    }
    /// Grouped layout: root 0 of every draw (draw order, 1536 B each).
    pub fn write_grouped_root0(&self, queue: &wgpu::Queue, root0: &[u8]) -> Result<()> {
        if !matches!(self.layout, RootLayout::Grouped { .. }) || root0.len() as u64 != self.draws.len() as u64 * ROOT_BYTES {
            return Err("grouped root 0 bytes".into());
        }
        queue.write_buffer(&self.frame_roots, 0, root0);
        Ok(())
    }
    /// Grouped layout: this frame's group roots (group-major, `SETTER_ROOTS[1..]` order).
    /// The camera passes are culled with the view and the wind of these bytes.
    pub fn write_grouped_frame(&mut self, queue: &wgpu::Queue, group_roots: &[u8]) -> Result<()> {
        let RootLayout::Grouped { groups, .. } = &self.layout else { return Err("grouped frame needs the grouped root layout".into()) };
        if group_roots.len() as u64 != *groups as u64 * (SETTER_ROOTS.len() as u64 - 1) * ROOT_BYTES {
            return Err("grouped frame root bytes".into());
        }
        crate::frame_upload::write(queue, &self.frame_roots, self.draws.len() as u64 * ROOT_BYTES, group_roots);
        self.view = cells::FrameView::of_group_roots(group_roots);
        Ok(())
    }
    /// Records every Foliage23 draw into an OIT pass begun with
    /// [`begin_oit_pass`], without the cells out of view. Returns the number of recorded draws.
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &FoliagePipeline) -> Result<usize> {
        self.record_solid(pass, pipeline, false)
    }
    pub fn record_solid(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &FoliagePipeline, solid_drawn: bool) -> Result<usize> {
        self.token.check().map_err(err)?;
        let solid = [
            solid_drawn && pipeline.for_draw(false).is_ok_and(FoliagePipeline::draws_solid),
            solid_drawn && pipeline.for_draw(true).is_ok_and(FoliagePipeline::draws_solid),
        ];
        if !self.cells.is_empty() {
            let mut n = 0;
            for c in self.visible_cells(false) {
                let hides = (!self.hidden.is_empty() && c.members.iter().any(|i| self.hidden.contains(i)))
                    || c.members.iter().any(|&i| solid[usize::from(self.draws[i].foliage20)]);
                if !hides {
                    pass.execute_bundles(std::iter::once(&c.oit));
                    n += c.draws;
                    continue;
                }
                let mut kind = None;
                for &i in &c.members {
                    if self.hidden.contains(&i) {
                        continue;
                    }
                    let d = &self.draws[i];
                    if solid[usize::from(d.foliage20)] {
                        continue;
                    }
                    if kind != Some((d.foliage20, d.face)) {
                        let p = pipeline.for_draw(d.foliage20)?;
                        pass.set_pipeline(region_pipeline(&p.pipeline, p.region.as_ref(), d.face)?);
                        kind = Some((d.foliage20, d.face));
                    }
                    for (g, (group, offs)) in d.groups.iter().enumerate() {
                        pass.set_bind_group(g as u32, group, offs);
                    }
                    pass.set_vertex_buffer(0, d.vertices.slice(..));
                    pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..d.index_count, 0, 0..1);
                    n += 1;
                }
            }
            return Ok(n);
        }
        for d in &self.draws {
            pipeline.for_draw(d.foliage20)?;
        }
        let mut kind = None;
        let mut n = 0;
        for (i, d) in self.draws.iter().enumerate() {
            if self.hidden.contains(&i) || solid[usize::from(d.foliage20)] {
                continue;
            }
            if kind != Some((d.foliage20, d.face)) {
                let p = pipeline.for_draw(d.foliage20)?;
                pass.set_pipeline(region_pipeline(&p.pipeline, p.region.as_ref(), d.face)?);
                kind = Some((d.foliage20, d.face));
            }
            for (g, (group, offs)) in d.groups.iter().enumerate() {
                pass.set_bind_group(g as u32, group, offs);
            }
            pass.set_vertex_buffer(0, d.vertices.slice(..));
            pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..d.index_count, 0, 0..1);
            n += 1;
        }
        Ok(n)
    }
    pub fn draw_count(&self) -> usize {
        self.draws.len()
    }
    /// Records extra pass `index` of every draw whose kind has it, into a pass with
    /// that pass's attachments (`map_foliage_opaque`), without the cells out of view. Returns recorded draws.
    pub fn record_extra(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &FoliagePipeline, index: usize) -> Result<usize> {
        self.token.check().map_err(err)?;
        if self.cells.first().is_some_and(|c| index < c.extra.len()) {
            let mut n = 0;
            for c in self.visible_cells(index == DEPTH_PASS) {
                let hides = !self.hidden.is_empty() && c.members.iter().any(|i| self.hidden.contains(i));
                if !hides {
                    if let Some((b, k)) = c.extra[index].as_ref() {
                        pass.execute_bundles(std::iter::once(b));
                        n += *k;
                    }
                    continue;
                }
                let mut bound = None;
                for &i in &c.members {
                    if self.hidden.contains(&i) {
                        continue;
                    }
                    let d = &self.draws[i];
                    let kp = pipeline.for_draw(d.foliage20)?;
                    let Some(x) = kp.extra().get(index) else { continue };
                    let groups = if x.shares_groups { &d.groups } else { d.extra.get(index).ok_or("bush: extra pass groups missing (window bound before the attach)")? };
                    if groups.len() != x.layouts.len() {
                        return Err("bush: extra pass groups missing (window bound before the attach)".into());
                    }
                    if bound != Some((d.foliage20, d.face)) {
                        pass.set_pipeline(region_pipeline(&x.pipeline, x.region.as_ref(), d.face)?);
                        bound = Some((d.foliage20, d.face));
                    }
                    for (g, (group, offs)) in groups.iter().enumerate() {
                        pass.set_bind_group(g as u32, group, offs);
                    }
                    pass.set_vertex_buffer(0, d.vertices.slice(..));
                    pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..d.index_count, 0, 0..1);
                    n += 1;
                }
            }
            return Ok(n);
        }
        let mut bound = None;
        let mut n = 0;
        for (i, d) in self.draws.iter().enumerate() {
            if self.hidden.contains(&i) {
                continue;
            }
            let kp = pipeline.for_draw(d.foliage20)?;
            let Some(x) = kp.extra().get(index) else { continue };
            let groups = if x.shares_groups { &d.groups } else { d.extra.get(index).ok_or("bush: extra pass groups missing (window bound before the attach)")? };
            if groups.len() != x.layouts.len() {
                return Err("bush: extra pass groups missing (window bound before the attach)".into());
            }
            if bound != Some((d.foliage20, d.face)) {
                pass.set_pipeline(region_pipeline(&x.pipeline, x.region.as_ref(), d.face)?);
                bound = Some((d.foliage20, d.face));
            }
            for (g, (group, offs)) in groups.iter().enumerate() {
                pass.set_bind_group(g as u32, group, offs);
            }
            pass.set_vertex_buffer(0, d.vertices.slice(..));
            pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..d.index_count, 0, 0..1);
            n += 1;
        }
        Ok(n)
    }
    /// light1124: sets the per-draw caster pipeline index (None = no caster), in candidate draw
    /// order; a length other than the draw count is refused (the gate does not belong here).
    pub fn set_caster_gate(&mut self, gate: Vec<Option<u8>>) -> Result<()> {
        if gate.len() != self.draws.len() {
            return Err(format!("light1124: caster gate of {} draws for a window of {}", gate.len(), self.draws.len()));
        }
        self.caster_gate = gate;
        self.caster_bundles = None; // Rebuilt by build_caster_bundles
        Ok(())
    }
    /// light1124: the mesh kind of every draw (true = stride-20), in candidate draw order.
    pub fn foliage20_flags(&self) -> Vec<bool> {
        self.draws.iter().map(|d| d.foliage20).collect()
    }
    /// light1124: true when some draw was bound with caster groups (its kind has a caster pass).
    pub fn has_caster_groups(&self) -> bool {
        self.draws.iter().any(|d| d.casters.is_some())
    }
    /// light1124: draws admitted as casters by the gate and bound with caster groups.
    pub fn caster_count(&self) -> usize {
        self.draws.iter().zip(&self.caster_gate).filter(|(d, g)| d.casters.is_some() && g.is_some()).count()
    }
    /// light1124: records the admitted caster draws into a shadow slice pass (view ring slot
    /// `slot`, as `CasterWindow::record`). Returns recorded draws. The pass pipeline state is
    /// left on the last variant: the caller binds its own pipeline again. Never culled: the light's view is not the
    /// camera's, and a plant out of view can cast into it.
    pub fn record_casters(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &FoliagePipeline, slot: u32) -> Result<usize> {
        self.record_casters_clipped(pass, pipeline, slot, None)
    }

    pub fn record_casters_clipped(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &FoliagePipeline, slot: u32, clip: Option<&crate::map_shadows::M4>) -> Result<usize> {
        if let Some((bounds, count, bundles)) = &self.caster_bundles {
            self.token.check().map_err(err)?;
            if let (Some(b), Some(c)) = (bounds, clip) {
                if !crate::map_shadows::box_in_clip(b, c) {
                    return Ok(0);
                }
            }
            pass.execute_bundles(std::iter::once(&bundles[slot as usize % CASTER_SLOTS]));
            return Ok(*count);
        }
        if self.caster_gate.is_empty() {
            return Ok(0);
        }
        self.record_casters_with_gate(pass, pipeline, slot as usize % CASTER_SLOTS, &self.caster_gate)
    }

    /// Direct recording with the original material and an explicit light's
    /// selection over these draws. A private view selects its own CB3 slot.
    pub fn record_casters_with_gate(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &FoliagePipeline, slot: usize,
        gate: &[Option<u8>]) -> Result<usize> {
        self.token.check().map_err(err)?;
        if self.draws.len() != gate.len() {
            return Err("private foliage caster gate does not match the draws".into());
        }
        let mut bound: Option<(bool, u8)> = None;
        let mut n = 0;
        for (d, gate) in self.draws.iter().zip(gate) {
            let (Some(variant), Some(groups)) = (gate, &d.casters) else { continue };
            let c = pipeline.for_draw(d.foliage20)?.casters().ok_or("light1124: caster groups without a caster pass")?;
            if bound != Some((d.foliage20, *variant)) {
                pass.set_pipeline(&c.pipelines[*variant as usize]);
                bound = Some((d.foliage20, *variant));
            }
            let groups = groups.get(slot).ok_or("foliage caster view not bound")?;
            for (g, (group, offs)) in groups.iter().enumerate() {
                pass.set_bind_group(g as u32, group, offs);
            }
            pass.set_vertex_buffer(0, d.vertices.slice(..));
            pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..d.index_count, 0, 0..1);
            n += 1;
        }
        Ok(n)
    }
}

/// One coalesced queue write of a frame's setter roots for every draw. Queue
/// order guarantees the previous frame's reads complete first.
pub fn write_setter_roots(queue: &wgpu::Queue, frame_roots: &wgpu::Buffer, draws: usize, frame: &FrameBanks) -> Result<()> {
    if frame.draws != draws || frame_roots.size() != frame.roots.len() as u64 {
        return Err("frame banks belong to another window".into());
    }
    crate::frame_upload::write(queue, frame_roots, 0, &frame.roots);
    Ok(())
}
/// Frame-roots buffer of one window without the draw pipeline (used by the
/// bank-update measurement; FoliageWindowGpu owns its own).
pub struct FrameRootsGpu {
    pub frame_roots: wgpu::Buffer,
    pub draws: usize,
}
impl FrameRootsGpu {
    pub fn new(device: &wgpu::Device, draws: usize) -> Self {
        let frame_roots = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("foliage frame setter roots"),
            size: (draws * FRAME_ROOT_BYTES) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Self { frame_roots, draws }
    }
    pub fn write_frame(&self, queue: &wgpu::Queue, frame: &FrameBanks) -> Result<()> {
        write_setter_roots(queue, &self.frame_roots, self.draws, frame)
    }
}

/// Vertex input locations of a prepared VS: (semantic index, location) for
/// every used input; the location is the original D3D input register.
pub fn vertex_locations(prepared_vertex_manifest: &serde_json::Value) -> Result<Vec<(u32, u32)>> {
    let inputs = prepared_vertex_manifest["prepared_interface"]["inputs"].as_array().ok_or("prepared VS inputs")?;
    let mut out = Vec::new();
    for i in inputs.iter().filter(|i| i["used"] == true && i["system"].is_null()) {
        let index = i["label"]["index"].as_u64().ok_or("input semantic index")? as u32;
        let register = i["provenance"]["d3d"]["register"].as_u64().ok_or("input register")? as u32;
        out.push((index, register));
    }
    Ok(out)
}

// ------------------------------------------------ original OIT resolve ----

/// Original transparent resolve (source_foliage_resolve23.h): copies the HDR
/// target to a base texture, then draws the full-screen quad with t10 base,
/// t11 accumulation, t12 revealage, t13 the 1x1 zero "absent additive", s0
/// linear clamp, ONE/ZERO blend into the HDR target.
pub struct ResolveGpu {
    pipeline: wgpu::RenderPipeline,
    layout1: wgpu::BindGroupLayout,
    group0: wgpu::BindGroup,
    quad: wgpu::Buffer,
    sampler: wgpu::Sampler,
}
impl ResolveGpu {
    pub fn new(device: &wgpu::Device, prepared: &d2r_shader_iridia::PreparedGraphics) -> Result<Self> {
        use wgpu::util::DeviceExt;
        let module = |text: &str, label| {
            crate::shader_checks::game_module(&device, wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(text.into()) })
        };
        let vs = module(prepared.vertex.wgsl().map_err(err)?, "foliage original resolve VS");
        let ps = module(prepared.fragment.wgsl().map_err(err)?, "foliage original resolve PS");
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None };
        let layout0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("foliage resolve group0"),
            entries: &[entry(
                3,
                wgpu::ShaderStages::VERTEX,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(256),
                },
            )],
        });
        let texture = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let layout1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("foliage resolve group1"),
            entries: &[
                entry(42, wgpu::ShaderStages::FRAGMENT, texture),
                entry(43, wgpu::ShaderStages::FRAGMENT, texture),
                entry(44, wgpu::ShaderStages::FRAGMENT, texture),
                entry(45, wgpu::ShaderStages::FRAGMENT, texture),
                entry(96, wgpu::ShaderStages::FRAGMENT, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("foliage resolve layout"),
            bind_group_layouts: &[Some(&layout0), Some(&layout1)],
            immediate_size: 0,
        });
        let mut attributes = Vec::new();
        for (semantic, location) in vertex_locations(prepared.vertex.manifest())? {
            // Source host input layout: ATTR0 R32G32B32 at 0, ATTR3 R32G32 at 12.
            let (format, offset) = match semantic {
                0 => (wgpu::VertexFormat::Float32x3, 0),
                3 => (wgpu::VertexFormat::Float32x2, 12),
                s => return Err(format!("resolve VS reads unexpected ATTR{s}")),
            };
            attributes.push(wgpu::VertexAttribute { format, offset, shader_location: location });
        }
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("foliage original resolve"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &vs,
                entry_point: Some(prepared.vertex.entry_point().map_err(err)?),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 20,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attributes,
                })],
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &ps,
                entry_point: Some(prepared.fragment.entry_point().map_err(err)?),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::formats::hdr_format(),
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let constants = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("foliage resolve constants"),
            contents: &f::resolve_constants(),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("foliage resolve group0"),
            layout: &layout0,
            entries: &[wgpu::BindGroupEntry { binding: 3, resource: constants.as_entire_binding() }],
        });
        let quad = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("foliage resolve quad"),
            contents: bytemuck::cast_slice(&f::RESOLVE_QUAD),
            usage: wgpu::BufferUsages::VERTEX,
        });
        // Source resolve static sampler: MIN_MAG_MIP_LINEAR, CLAMP, MaxLOD FLT_MAX.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("foliage resolve sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            lod_min_clamp: 0.0,
            lod_max_clamp: f32::MAX,
            compare: None,
            anisotropy_clamp: 1,
            border_color: None,
        });
        Ok(Self { pipeline, layout1, group0, quad, sampler })
    }
    /// Bind group for one target set; `base` is a same-size Rgba16Float copy
    /// destination of the HDR target.
    pub fn bind(
        &self,
        device: &wgpu::Device,
        base: &wgpu::TextureView,
        accumulation: &wgpu::TextureView,
        revealage: &wgpu::TextureView,
        zero: &ZeroResources,
    ) -> Result<wgpu::BindGroup> {
        let zero = zero.view(ZeroKey { dim: ZeroDim::D2, depth: false })?;
        Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("foliage resolve group1"),
            layout: &self.layout1,
            entries: &[
                wgpu::BindGroupEntry { binding: 42, resource: wgpu::BindingResource::TextureView(base) },
                wgpu::BindGroupEntry { binding: 43, resource: wgpu::BindingResource::TextureView(accumulation) },
                wgpu::BindGroupEntry { binding: 44, resource: wgpu::BindingResource::TextureView(revealage) },
                wgpu::BindGroupEntry { binding: 45, resource: wgpu::BindingResource::TextureView(zero) },
                wgpu::BindGroupEntry { binding: 96, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        }))
    }
    /// Copies `hdr` to `base`, then resolves into `hdr`.
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        hdr: &wgpu::Texture,
        hdr_view: &wgpu::TextureView,
        base: &wgpu::Texture,
        group1: &wgpu::BindGroup,
        timestamps: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        encoder.copy_texture_to_texture(hdr.as_image_copy(), base.as_image_copy(), hdr.size());
        self.encode_pass(encoder, hdr_view, group1, timestamps);
    }
    /// The resolve pass alone into `target` (no copy): `group1`'s t42 is already
    /// the scene colour this pass replaces (an HDR pair target, hdr_pair).
    pub fn encode_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        group1: &wgpu::BindGroup,
        timestamps: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("foliage original resolve"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: timestamps,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group0, &[]);
        pass.set_bind_group(1, group1, &[]);
        pass.set_vertex_buffer(0, self.quad.slice(..));
        pass.draw(0..6, 0..1);
    }
}

/// True unless `D2R_FOLIAGE_DEDUP=0`.
pub fn dedup_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_FOLIAGE_DEDUP").map_or(true, |v| v.trim() != "0"))
}
/// Bind groups requested, reused by content, and equal to the previous draw's.
pub static DEDUP_GROUPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static DEDUP_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static DEDUP_REPEATS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Foliage draws of the built windows, and the
/// instancing classes among them (same pipeline kind, same vertex + index range and count, same textures and
/// samplers in every OIT-pass group: draws that differ only in their buffer bindings / root offsets).
pub static INST_DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static INST_CLASSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// One bind group entry's resource, by identity (wgpu handles compare by object).
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Buf(wgpu::Buffer, u64, Option<u64>),
    Sampler(wgpu::Sampler),
    View(wgpu::TextureView),
    Tex(wgpu::Texture, wgpu::TextureViewDimension),
    Other,
}
/// Which pass a draw's groups are built for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Oit,
    Extra(usize),
    Dither,
    /// light1124: the caster pass, view ring slot.
    Caster(usize),
}
enum Res {
    /// light1124: VS b3 of the caster pass at this offset of the caster view CB.
    CasterView(u64),
    Never,
    Unread,
    Original(u64),
    Frame(u64),
    UnitRoot(u64),
    Grid(usize),
    Sampler(usize),
    Zero(ZeroKey),
    View(usize),
    Ao,
    DrawWords,
    /// PS t39 = the shadow array; s3 / s6 of the shadow targets.
    Shadow,
    ShadowSampler(u32),
}
fn draw_world_bounds(draws: &[f::Draw]) -> (Vec<[f32; 3]>, Vec<Option<[[f32; 3]; 2]>>) {
    use d2r_map::caster_bounds as cb;
    let mut centers = Vec::with_capacity(draws.len());
    let mut boxes = Vec::with_capacity(draws.len());
    let mut meshes: std::collections::HashMap<([u8; 32], bool), [[f32; 3]; 2]> = std::collections::HashMap::new();
    for d in draws {
        let Ok(world) = cb::root0_world(&d.world) else {
            centers.push([0.; 3]);
            boxes.push(None);
            continue;
        };
        centers.push([world[12], world[13], world[14]]);
        let key = (d.geometry_sha256, d.foliage20);
        let mesh_box = *meshes.entry(key).or_insert_with(|| {
            let stride = if d.foliage20 { 20 } else { 24 };
            let mut v = vec![0u8; d.vertices.len() as usize];
            if d.vertices.read_exact_at(0, &mut v).is_err() || v.len() % stride != 0 {
                return [[-2.; 3], [2.; 3]];
            }
            let mut b = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
            for row in v.chunks_exact(stride) {
                let p = cb::raw20_position(row);
                for c in 0..3 {
                    b[0][c] = b[0][c].min(p[c]);
                    b[1][c] = b[1][c].max(p[c]);
                }
            }
            if !b[0][0].is_finite() { [[-2.; 3], [2.; 3]] } else { b }
        });
        let margin = if d.foliage20 { 0.5 } else { 5.0 };
        let (l, _, t) = cb::split_world_linear(&world);
        let center = std::array::from_fn(|i| (mesh_box[0][i] + mesh_box[1][i]) * 0.5);
        let half = std::array::from_fn(|i| (mesh_box[1][i] - mesh_box[0][i]) * 0.5);
        let col = |c: usize| [l[c], l[3 + c], l[6 + c]];
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let at: [f32; 3] = std::array::from_fn(|c| dot(center, col(c)) + t[c]);
        let ext: [f32; 3] = std::array::from_fn(|c| dot(half, col(c).map(f32::abs)) + margin);
        boxes.push(Some([std::array::from_fn(|c| at[c] - ext[c]), std::array::from_fn(|c| at[c] + ext[c])]));
    }
    (centers, boxes)
}

fn union_caster_bounds(boxes: impl IntoIterator<Item = Option<[[f32; 3]; 2]>>) -> Option<[[f32; 3]; 2]> {
    let mut out: Option<[[f32; 3]; 2]> = None;
    for b in boxes {
        let b = b?;
        out = Some(match out {
            None => b,
            Some(mut a) => {
                for k in 0..3 {
                    a[0][k] = a[0][k].min(b[0][k]);
                    a[1][k] = a[1][k].max(b[1][k]);
                }
                a
            }
        });
    }
    out
}

/// The source host OIT pass: accumulation cleared to 0, revealage to 1, the
/// opaque depth attached read-only (foliage follows terrain/opaque depth).
pub fn begin_oit_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    accumulation: &wgpu::TextureView,
    revealage: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    timestamps: Option<wgpu::RenderPassTimestampWrites<'e>>,
) -> wgpu::RenderPass<'e> {
    begin_oit_pass_with_loads(
        encoder,
        accumulation,
        revealage,
        depth,
        timestamps,
        [wgpu::LoadOp::Clear(ACCUMULATION_CLEAR), wgpu::LoadOp::Clear(REVEALAGE_CLEAR)],
    )
}

pub fn begin_oit_pass_with_loads<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    accumulation: &wgpu::TextureView,
    revealage: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    timestamps: Option<wgpu::RenderPassTimestampWrites<'e>>,
    [accumulation_load, revealage_load]: [wgpu::LoadOp<wgpu::Color>; 2],
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("foliage original OIT pass"),
        color_attachments: &[
            Some(wgpu::RenderPassColorAttachment {
                view: accumulation,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: accumulation_load, store: wgpu::StoreOp::Store },
            }),
            Some(wgpu::RenderPassColorAttachment {
                view: revealage,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: revealage_load, store: wgpu::StoreOp::Store },
            }),
        ],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: depth, depth_ops: None, stencil_ops: None }),
        timestamp_writes: timestamps,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// Submission-fence coverage of one frame's Foliage draws.
pub struct FoliageCoverage {
    pub frame_ordinal: u64,
    pub required: usize,
    pub recorded: usize,
    completed: Arc<AtomicBool>,
}
impl FoliageCoverage {
    pub fn new(frame_ordinal: u64, required: usize) -> Self {
        Self { frame_ordinal, required, recorded: 0, completed: Arc::new(AtomicBool::new(false)) }
    }
    pub fn covers(&self) -> bool {
        self.recorded == self.required
    }
    /// Call right after the submit that carries the recorded pass.
    pub fn on_submitted(&self, queue: &wgpu::Queue) {
        let done = self.completed.clone();
        queue.on_submitted_work_done(move || done.store(true, Ordering::Release));
    }
    pub fn completed(&self) -> bool {
        self.completed.load(Ordering::Acquire)
    }
}

#[test]
fn region_foliage_pipeline_selection() {
    let variants = [1, 2];
    let select = |face| region_pipeline(&0, Some(&variants), face).copied().unwrap();
    assert_eq!([None, Some(wgpu::Face::Back), Some(wgpu::Face::Front), None].map(select), [0, 1, 2, 0]);
    assert!(region_pipeline(&0, None, Some(wgpu::Face::Back)).is_err());
    assert_eq!(region_pipeline(&0, None, None), Ok(&0));
}

#[test]
fn foliage_union_caster_bounds_is_conservative() {
    assert_eq!(union_caster_bounds(std::iter::empty()), None);
    let a = [[-1.0, 2.0, -3.0], [4.0, 5.0, 6.0]];
    let b = [[-5.0, 1.0, 0.0], [2.0, 8.0, 9.0]];
    assert_eq!(union_caster_bounds([Some(a)]), Some(a));
    assert_eq!(union_caster_bounds([Some(a), Some(b)]), Some([[-5.0, 1.0, -3.0], [4.0, 8.0, 9.0]]));
    assert_eq!(union_caster_bounds([Some(a), None, Some(b)]), None);
}
