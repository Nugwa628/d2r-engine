//! Floor decals never draw over units (the mud of the dirt path over the player's
//! feet at the camp exit). HOST FORM of an original stencil rule; the rule is the original's, the
//! mechanism below is the host's and is labelled as such.
//!
//! SOURCE (STATIC; the model
//! types are DATA, read from the installed `.model` files with the `model_sections` example):
//! - the model descriptor gets a category from the root `modelType`: type 2 (floor models: the
//!   `grunge_*` decals, wagon tracks, bridge tiles) goes to model list 2; a type with one of the
//!   bits 0x3D0 (objects 0x10, items 0x40, monsters 0x100, players 0x200) goes to list 1; every
//!   other type to list 0;
//! - the depth prepass (key 4) draws list 0 with stencil reference 0, list 1 with reference 0x30,
//!   list 2 with reference 0. A material of a model whose type has one of the bits 0x380 writes
//!   stencil bit 0x10 there (REPLACE, write mask 0x10); type 0x40 writes bit 0x20. So monsters and
//!   players mark 0x10, items 0x20; objects (0x10) and missiles (0x08, list 0) mark nothing;
//! - the GrungeMaterial constructor registers pass key 2 only. Its stencil record for a model of
//!   type 2 is: enabled, read mask 0x34, write mask 0, GREATER_EQUAL. The key-2 pass draws list 2
//!   with reference 0, so a floor decal fragment passes only where `(stencil & 0x34) == 0`: not on
//!   a monster or player pixel (0x10), not on an item pixel (0x20), not on a TerrainMask pixel
//!   (0x04). The decal plane may lie in front of the feet (`grunge_tracks_puddle03_02` at the camp
//!   exit lies 0.765 above the floor): the depth test passes there, the stencil test rejects.
//!
//! HOST FORM (not the original mechanism): the host scene depth target has no stencil plane, and
//! the host draws depth and colour of a unit in one pass. This module produces the same pixel set
//! without one:
//! 1. [`capture_before`]: the scene depth just before the stencil-writing units are drawn
//!    (monsters, players, held items), into an R32Float target;
//! 2. [`build_mask`]: right after those draws, an R8 mask = 1 where the scene depth changed, which
//!    is where a writer passed the depth test (the pixels the original REPLACE marks);
//! 3. [`record_erase`]: inside the grunge weighted pass, after the decal draws, the accumulation
//!    targets are set back to their clear values (sum 0, reveal 1) on the mask. The grunge pass
//!    owns its targets and resolves right after, so a cleared texel equals a rejected fragment.
//!
//! Only the decals of type-2 models are masked: the grunge pass draws them first, erases, then
//! draws the decals of every other model type (census of the installed GrungeMaterial sections:
//! 283 in type-2 models, 581 in type-0x20 wall / prop models, 1 in a type-0x10 object), which the
//! original does not stencil-test. The weighted accumulation is order independent apart from
//! render-target rounding when the split changes submission order.
//!
//! Differences from the original, labelled:
//! - HOST: the host draws units after the static depth, the original draws list 1 before the
//!   terrain depth; a unit fragment below the terrain marks stencil in the original and not here;
//! - UNRESOLVED / not ported: stencil bit 0x04 (TerrainMask models), the same type-2 test in the
//!   key-4 prepass of Standard / AlphaThreshold floor models, and the hair key-2 stencil write.
//!
//! The exact port is a stencil plane in the scene depth target (the original format is
//! D24_UNORM_S8_UINT) with the original records; it removes the three host steps. Listed as
//! follow-up in the wiki page.
//!
//! ON unless `D2R_GRUNGE_UNITMASK=0` (former host: a decal in front of a unit covers it).
use std::sync::{Mutex, OnceLock};

/// ON unless `D2R_GRUNGE_UNITMASK=0`. Read once.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_GRUNGE_UNITMASK").map_or(true, |v| v.trim() != "0");
        println!(
            "grunge unit mask: {} (D2R_GRUNGE_UNITMASK=0 = former host: a floor decal in front of a unit covers it)",
            if on { "floor decals skip monster / player / item pixels (original stencil 0x34 rule, host mask form)" } else { "OFF" }
        );
        on
    })
}

/// The original stencil values of the rule (documentation and tests; the host form has no stencil).
pub mod original {
    /// Root modelType of a floor model (list 2; GrungeMaterial key 2 tests the stencil).
    pub const FLOOR_TYPE: u32 = 2;
    /// modelType bits that route a model to list 1 (prepass stencil reference [`LIST1_REFERENCE`]).
    pub const LIST1_TYPES: u32 = 0x3D0;
    /// modelType bits whose materials write [`UNIT_BIT`]; type [`ITEM_TYPE`] writes [`ITEM_BIT`].
    pub const UNIT_TYPES: u32 = 0x380;
    pub const ITEM_TYPE: u32 = 0x40;
    pub const UNIT_BIT: u8 = 0x10;
    pub const ITEM_BIT: u8 = 0x20;
    pub const TERRAIN_MASK_BIT: u8 = 0x04;
    pub const LIST1_REFERENCE: u8 = 0x30;
    /// Floor decal test: read mask, reference of list 2 in the key-2 pass; GREATER_EQUAL.
    pub const FLOOR_READ_MASK: u8 = 0x34;
    pub const FLOOR_REFERENCE: u8 = 0;

    /// The stencil bits a model of root type `t` leaves in the key-4 prepass (list routing and
    /// reference included): 0 for every type outside list 1 or without a writing material state.
    pub fn prepass_mark(t: u32) -> u8 {
        if t == FLOOR_TYPE || t & LIST1_TYPES == 0 {
            return 0; // list 2 / list 0: reference 0, and no write state for these types
        }
        let write_mask = if t == ITEM_TYPE {
            ITEM_BIT
        } else if t & UNIT_TYPES != 0 {
            UNIT_BIT
        } else {
            0
        };
        LIST1_REFERENCE & write_mask
    }
    /// The floor decal stencil test of the key-2 pass: `(ref & mask) >= (stencil & mask)`.
    pub fn floor_decal_passes(stencil: u8) -> bool {
        (FLOOR_REFERENCE & FLOOR_READ_MASK) >= (stencil & FLOOR_READ_MASK)
    }
    /// Whether a model of root type `t` hides a floor decal fragment on its pixels (the host mask
    /// membership of a unit draw).
    pub fn masks_floor_decals(t: u32) -> bool {
        !floor_decal_passes(prepass_mark(t))
    }
}

/// Root `ExtendedData.modelType` of an original `.model` file (`None` = the file declares none).
fn model_type(r: &mut d2r_assets::gr2::Reader) -> Result<Option<u32>, String> {
    let e = |x: d2r_assets::Error| format!("model type: {}", x.0);
    let root = r.root();
    if !r.has(root, "ExtendedData").map_err(e)? {
        return Ok(None);
    }
    let f = r.find(root, "ExtendedData").map_err(e)?;
    let x = r.object(f).map_err(e)?;
    if !(x.data.valid() && x.type_ref.valid()) || !r.has(x, "modelType").map_err(e)? {
        return Ok(None);
    }
    let f = r.find(x, "modelType").map_err(e)?;
    Ok(Some(match f.member.kind {
        19 | 20 => r.int(f.data).map_err(e)?,
        _ => r.number(f, 0).map_err(e)? as u32,
    }))
}

fn types() -> &'static Mutex<std::collections::HashMap<String, Option<u32>>> {
    static T: OnceLock<Mutex<std::collections::HashMap<String, Option<u32>>>> = OnceLock::new();
    T.get_or_init(Default::default)
}
/// Records the root model type of `source` from its file bytes. Called where the caster gate
/// reads a placed model (its mesh cull, off the frame thread for generated windows), so the grunge
/// bind needs no file read of its own. One parse per source.
pub fn note_model(source: &str, reader: &mut d2r_assets::gr2::Reader) {
    if !on() {
        return;
    }
    let Ok(mut t) = types().lock() else { return };
    if !t.contains_key(source) {
        let kind = model_type(reader).unwrap_or_else(|e| {
            eprintln!("906 grunge unit mask: could not read model type of {source}: {e}");
            None
        });
        t.insert(source.to_owned(), kind);
    }
}
/// Whether the decals of the model `source` take the floor stencil test (root type
/// [`original::FLOOR_TYPE`]). `None`: the model was never noted (reported once by the caller).
pub fn floor_model(source: &str) -> Option<bool> {
    types().lock().ok()?.get(source).map(|t| *t == Some(original::FLOOR_TYPE))
}

const VERTEX_WGSL: &str = r#"
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const DEPTH_WGSL: &str = r#"
@group(0) @binding(0) var scene_depth: texture_depth_2d;
@group(0) @binding(1) var depth_before: texture_2d<f32>;

// Step 1: the scene depth before the stencil-writing units.
@fragment
fn capture(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(scene_depth, vec2<i32>(p.xy), 0), 0.0, 0.0, 0.0);
}

// Step 2: 1 where a writer passed the depth test (the depth changed), else the cleared 0.
@fragment
fn mask(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let c = vec2<i32>(p.xy);
    if (textureLoad(scene_depth, c, 0) == textureLoad(depth_before, c, 0).x) {
        discard;
    }
    return vec4<f32>(1.0, 0.0, 0.0, 0.0);
}
"#;

const ERASE_WGSL: &str = r#"
@group(0) @binding(0) var unit_mask: texture_2d<f32>;

struct Weighted {
    @location(0) sum: vec4<f32>,
    @location(1) reveal: vec4<f32>,
}

// Step 3: the weighted targets back to their clear values on the mask.
@fragment
fn erase(@builtin(position) p: vec4<f32>) -> Weighted {
    if (textureLoad(unit_mask, vec2<i32>(p.xy), 0).x < 0.5) {
        discard;
    }
    return Weighted(vec4<f32>(0.0), vec4<f32>(1.0));
}
"#;
fn erase_wgsl() -> String {
    [VERTEX_WGSL, ERASE_WGSL].concat()
}
fn depth_wgsl() -> String {
    [VERTEX_WGSL, DEPTH_WGSL].concat()
}

const BEFORE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Idle,
    Captured,
    MaskReady,
}

struct Gpu {
    extent: [u32; 2],
    depth_view: wgpu::TextureView,
    before_v: wgpu::TextureView,
    mask_v: wgpu::TextureView,
    capture: wgpu::RenderPipeline,
    capture_bg: wgpu::BindGroup,
    mask: wgpu::RenderPipeline,
    mask_bg: wgpu::BindGroup,
    erase_layout: wgpu::PipelineLayout,
    erase_module: wgpu::ShaderModule,
    erase_bg: wgpu::BindGroup,
    erase: Option<([wgpu::TextureFormat; 2], wgpu::TextureFormat, wgpu::RenderPipeline)>,
    _before: wgpu::Texture,
    _mask: wgpu::Texture,
}

#[derive(Default)]
struct State {
    gpu: Option<Gpu>,
    stage: Option<Stage>,
    failed: bool,
    frames: u64,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Drops the host targets, programs and bind groups with the world that made
/// them. The next open makes a new wgpu instance whose first views get the same wgpu-core ids, so on a same-plan
/// reopen the new scene depth view compared equal to `Gpu::depth_view` and the closed instance's `before_v` was drawn
/// into (wgpu-core "Cannot get non-existent resource TextureViewId(1805,1)", client-map-windows camp off/on,
/// 2026-11-28). Called by `WorldScene::close`.
pub fn release() {
    let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
    *s = State::default();
    floor_depth::release();
}

fn texture_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        count: None,
    }
}

fn fullscreen(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    entry: &str,
    targets: &[Option<wgpu::ColorTargetState>],
    depth_stencil: Option<wgpu::DepthStencilState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState { module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
        depth_stencil,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module, entry_point: Some(entry), compilation_options: Default::default(), targets }),
        multiview_mask: None,
        cache: None,
    })
}

fn build(device: &wgpu::Device, depth_view: &wgpu::TextureView) -> Result<Gpu, String> {
    let depth = depth_view.texture();
    let extent = [depth.width(), depth.height()];
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let target = |label: &str, format| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        })
    };
    let before = target("1263 scene depth before the stencil-writing units (R32Float)", BEFORE_FORMAT);
    let mask = target("1263 unit mask (R8, 1 = a unit passed the depth test)", MASK_FORMAT);
    let (before_v, mask_v) = (before.create_view(&Default::default()), mask.create_view(&Default::default()));
    let unfilterable = wgpu::TextureSampleType::Float { filterable: false };
    let capture_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("1263 capture layout"),
        entries: &[texture_entry(0, wgpu::TextureSampleType::Depth)],
    });
    let mask_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("1263 mask layout"),
        entries: &[texture_entry(0, wgpu::TextureSampleType::Depth), texture_entry(1, unfilterable)],
    });
    let erase_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("1263 erase layout"), entries: &[texture_entry(0, unfilterable)] });
    let layout = |label: &str, bgl: &wgpu::BindGroupLayout| device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &[Some(bgl)], immediate_size: 0 });
    let depth_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("1263 capture / mask"), source: wgpu::ShaderSource::Wgsl(depth_wgsl().into()) });
    let erase_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("1263 erase"), source: wgpu::ShaderSource::Wgsl(erase_wgsl().into()) });
    let colour = |format| [Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })];
    let capture = fullscreen(device, "1263 capture (scene depth before the units)", &layout("1263 capture", &capture_bgl), &depth_module, "capture", &colour(BEFORE_FORMAT), None);
    let mask_pipe = fullscreen(device, "1263 unit mask (depth changed)", &layout("1263 mask", &mask_bgl), &depth_module, "mask", &colour(MASK_FORMAT), None);
    fn view(texture: &wgpu::TextureView, binding: u32) -> wgpu::BindGroupEntry<'_> {
        wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(texture),
        }
    }
    let capture_bg = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1263 capture"), layout: &capture_bgl, entries: &[view(depth_view, 0)] });
    let mask_bg = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1263 mask"), layout: &mask_bgl, entries: &[view(depth_view, 0), view(&before_v, 1)] });
    let erase_bg = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1263 erase"), layout: &erase_bgl, entries: &[view(&mask_v, 0)] });
    let erase_layout = layout("1263 erase", &erase_bgl);
    if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
        return Err(format!("validation: {e}"));
    }
    Ok(Gpu {
        extent,
        depth_view: depth_view.clone(),
        before_v,
        mask_v,
        capture,
        capture_bg,
        mask: mask_pipe,
        mask_bg,
        erase_layout,
        erase_module,
        erase_bg,
        erase: None,
        _before: before,
        _mask: mask,
    })
}

fn fullscreen_pass(encoder: &mut wgpu::CommandEncoder, label: &str, target: &wgpu::TextureView, pipeline: &wgpu::RenderPipeline, bind: &wgpu::BindGroup) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind, &[]);
    pass.draw(0..3, 0..1);
}

/// Step 1 (module docs). Call between two render passes, after every static depth writer and the
/// units that mark no stencil in the original, before the monsters, players and held items.
/// `depth_view` is the scene depth view (not attached at this point). Returns whether the depth
/// was captured; `false` when the switch is off or the host programs failed (reported once).
pub fn capture_before(device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, depth_view: &wgpu::TextureView) -> bool {
    if !on() {
        return false;
    }
    let Ok(mut s) = state().lock() else { return false };
    s.stage = Some(Stage::Idle);
    if s.failed {
        return false;
    }
    let depth = depth_view.texture();
    if s.gpu.as_ref().is_none_or(|g| g.extent != [depth.width(), depth.height()] || g.depth_view != *depth_view) {
        match build(device, depth_view) {
            Ok(g) => {
                println!("906 grunge unit mask: host targets {}x{} (R32Float depth before the units, R8 mask)", g.extent[0], g.extent[1]);
                s.gpu = Some(g);
            }
            Err(e) => {
                eprintln!("906 grunge unit mask: OFF for this run, host programs refused: {e}");
                s.failed = true;
                s.gpu = None;
                return false;
            }
        }
    }
    let g = s.gpu.as_ref().unwrap();
    fullscreen_pass(encoder, "1263 scene depth before the stencil-writing units", &g.before_v, &g.capture, &g.capture_bg);
    s.stage = Some(Stage::Captured);
    true
}

/// Step 2 (module docs). Call right after the render pass that drew the stencil-writing units,
/// before any other depth writer. Nothing happens without a [`capture_before`] in this frame.
pub fn build_mask(encoder: &mut wgpu::CommandEncoder) -> bool {
    let Ok(mut s) = state().lock() else { return false };
    if s.stage != Some(Stage::Captured) {
        return false;
    }
    let Some(g) = s.gpu.as_ref() else { return false };
    fullscreen_pass(encoder, "1263 unit mask", &g.mask_v, &g.mask, &g.mask_bg);
    s.stage = Some(Stage::MaskReady);
    true
}

/// Step 3 (module docs). Call inside the grunge weighted pass after its decal draws: `targets` are
/// the formats of the pass's two colour attachments (sum, reveal) and `depth` the format of its
/// read-only depth attachment. Returns whether the erase was drawn (a mask of this frame exists).
pub fn record_erase(device: &wgpu::Device, pass: &mut wgpu::RenderPass<'_>, targets: [wgpu::TextureFormat; 2], depth: wgpu::TextureFormat) -> bool {
    let Ok(mut s) = state().lock() else { return false };
    if s.stage != Some(Stage::MaskReady) {
        return false;
    }
    s.stage = Some(Stage::Idle);
    s.frames += 1;
    let first = s.frames == 1;
    let Some(g) = s.gpu.as_mut() else { return false };
    if g.erase.as_ref().is_none_or(|(t, d, _)| *t != targets || *d != depth) {
        let states = targets.map(|format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL }));
        let depth_state = wgpu::DepthStencilState { format: depth, depth_write_enabled: Some(false), depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(), bias: Default::default() };
        let pipeline = fullscreen(device, "1263 erase (weighted sum 0 / reveal 1 on unit pixels)", &g.erase_layout, &g.erase_module, "erase", &states, Some(depth_state));
        g.erase = Some((targets, depth, pipeline));
    }
    let Some((_, _, pipeline)) = &g.erase else { return false };
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &g.erase_bg, &[]);
    pass.draw(0..3, 0..1);
    if first {
        println!("906 grunge unit mask: first frame with the mask (floor decals erased on monster / player / item pixels)");
    }
    true
}

/// List-2 floor-model (`modelType == 2` /
/// `floorModel == true`) depth separation (HOST FORM of original D2R List-2 stencil rule).
///
/// 1. Prepass draws Terrain + List-0 models (`modelType != 2`) -> `capture_d0` saves `D0`.
/// 2. List-2 floor models (`modelType == 2`: Act II curb stones, Cave stairs, floor slabs) write depth + shade.
/// 3. Before List-1 units (players, monsters, items): `capture_d02` saves `D02`, `restore_d0` resets
///    `scene_depth = D0` so List-1 units are occluded by walls/pillars (List 0) but NEVER clipped by List-2 curbs/stairs.
/// 4. After List-1 units (and after `mudfeet::build_mask`): `merge_d02` writes `max(scene_depth, D02)`
///    (reversed-Z `Greater`) so Terrain colour, Grass, Clutter, ASSAO, Water, Grunge, and Soft Particles see
///    exact `max(D0, D1, D2)`.
///
/// Off: `D2R_FLOOR_MODEL_DEPTH=0`.
pub mod floor_depth {
    use super::{BEFORE_FORMAT, VERTEX_WGSL, fullscreen, fullscreen_pass, texture_entry};
    use std::sync::{Mutex, OnceLock};

    const WRITE_DEPTH_WGSL: &str = r#"
@group(0) @binding(0) var saved_depth: texture_2d<f32>;

@fragment
fn write_depth(@builtin(position) p: vec4<f32>) -> @builtin(frag_depth) f32 {
    return textureLoad(saved_depth, vec2<i32>(p.xy), 0).x;
}
"#;

    const CAPTURE_WGSL: &str = r#"
@group(0) @binding(0) var scene_depth: texture_depth_2d;

@fragment
fn capture(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(scene_depth, vec2<i32>(p.xy), 0), 0.0, 0.0, 0.0);
}
"#;

    pub(super) fn write_depth_wgsl() -> String {
        [VERTEX_WGSL, WRITE_DEPTH_WGSL].concat()
    }
    pub(super) fn capture_wgsl() -> String {
        [VERTEX_WGSL, CAPTURE_WGSL].concat()
    }

    pub fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| {
            let on = std::env::var("D2R_FLOOR_MODEL_DEPTH").map_or(true, |v| v.trim() != "0");
            println!(
                "floor_depth: {} (D2R_FLOOR_MODEL_DEPTH=0 = former host: floor models clip character feet)",
                if on { "List-2 floor models (modelType 2 / floorModel) never clip List-1 units" } else { "OFF" }
            );
            on
        })
    }

    struct FloorGpu {
        extent: [u32; 2],
        depth_view: wgpu::TextureView,
        d0_v: wgpu::TextureView,
        d02_v: wgpu::TextureView,
        capture: wgpu::RenderPipeline,
        capture_bg: wgpu::BindGroup,
        restore_d0: wgpu::RenderPipeline,
        restore_d0_bg: wgpu::BindGroup,
        merge_d02: wgpu::RenderPipeline,
        merge_d02_bg: wgpu::BindGroup,
        _d0: wgpu::Texture,
        _d02: wgpu::Texture,
    }

    #[derive(Default)]
    struct FloorState {
        gpu: Option<FloorGpu>,
        failed: bool,
        first_logged: bool,
    }

    fn state() -> &'static Mutex<FloorState> {
        static S: OnceLock<Mutex<FloorState>> = OnceLock::new();
        S.get_or_init(Default::default)
    }

    pub fn release() {
        let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
        *s = FloorState::default();
    }

    fn build(device: &wgpu::Device, depth_view: &wgpu::TextureView) -> Result<FloorGpu, String> {
        let depth = depth_view.texture();
        let extent = [depth.width(), depth.height()];
        let depth_fmt = depth.format();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mk_tex = |label: &str| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: BEFORE_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                texture_binding_view_dimension: None,
                view_formats: &[],
            })
        };
        let d0 = mk_tex("1204 floor_depth D0 (Terrain + List 0)");
        let d02 = mk_tex("1204 floor_depth D02 (Terrain + List 0 + List 2)");
        let (d0_v, d02_v) = (d0.create_view(&Default::default()), d02.create_view(&Default::default()));
        let unfilterable = wgpu::TextureSampleType::Float { filterable: false };
        let cap_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("1204 floor_depth capture bgl"),
            entries: &[texture_entry(0, wgpu::TextureSampleType::Depth)],
        });
        let write_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("1204 floor_depth write bgl"),
            entries: &[texture_entry(0, unfilterable)],
        });
        let layout = |label: &str, bgl: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &[Some(bgl)], immediate_size: 0 })
        };
        let cap_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("1204 floor_depth capture"),
            source: wgpu::ShaderSource::Wgsl(capture_wgsl().into()),
        });
        let write_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("1204 floor_depth write"),
            source: wgpu::ShaderSource::Wgsl(write_depth_wgsl().into()),
        });
        let colour = [Some(wgpu::ColorTargetState { format: BEFORE_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL })];
        let capture = fullscreen(device, "1204 floor_depth capture", &layout("1204 capture", &cap_bgl), &cap_mod, "capture", &colour, None);
        let depth_state = |compare| {
            Some(wgpu::DepthStencilState {
                format: depth_fmt,
                depth_write_enabled: Some(true),
                depth_compare: Some(compare),
                stencil: Default::default(),
                bias: Default::default(),
            })
        };
        let w_layout = layout("1204 write_depth", &write_bgl);
        let restore_d0 = fullscreen(device, "1204 floor_depth restore D0", &w_layout, &write_mod, "write_depth", &[], depth_state(wgpu::CompareFunction::Always));
        let merge_d02 = fullscreen(device, "1204 floor_depth merge D02", &w_layout, &write_mod, "write_depth", &[], depth_state(wgpu::CompareFunction::Greater));
        let bg = |label, layout: &wgpu::BindGroupLayout, v: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(v) }],
            })
        };
        let capture_bg = bg("1204 capture_bg", &cap_bgl, depth_view);
        let restore_d0_bg = bg("1204 restore_d0_bg", &write_bgl, &d0_v);
        let merge_d02_bg = bg("1204 merge_d02_bg", &write_bgl, &d02_v);
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(format!("validation: {e}"));
        }
        Ok(FloorGpu { extent, depth_view: depth_view.clone(), d0_v, d02_v, capture, capture_bg, restore_d0, restore_d0_bg, merge_d02, merge_d02_bg, _d0: d0, _d02: d02 })
    }

    pub fn capture_d0(device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, depth_view: &wgpu::TextureView) -> bool {
        if !on() {
            return false;
        }
        let Ok(mut s) = state().lock() else { return false };
        if s.failed {
            return false;
        }
        let ext = [depth_view.texture().width(), depth_view.texture().height()];
        let stale = !s.gpu.as_ref().is_some_and(|g| g.extent == ext && g.depth_view == *depth_view);
        if stale {
            match build(device, depth_view) {
                Ok(g) => s.gpu = Some(g),
                Err(e) => {
                    s.failed = true;
                    eprintln!("906 floor_depth WITHHELD ({e})");
                    return false;
                }
            }
        }
        let g = s.gpu.as_ref().unwrap();
        fullscreen_pass(encoder, "1204 capture D0 (Terrain + List 0)", &g.d0_v, &g.capture, &g.capture_bg);
        true
    }

    pub fn swap_to_d0_before_units(encoder: &mut wgpu::CommandEncoder, depth_view: &wgpu::TextureView) -> bool {
        let Ok(mut s) = state().lock() else { return false };
        let Some(g) = &s.gpu else { return false };
        if g.depth_view != *depth_view {
            return false;
        }
        fullscreen_pass(encoder, "1204 capture D02 (Terrain + List 0 + List 2)", &g.d02_v, &g.capture, &g.capture_bg);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("1204 restore scene_depth = D0 before List-1 units"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&g.restore_d0);
            pass.set_bind_group(0, &g.restore_d0_bg, &[]);
            pass.draw(0..3, 0..1);
        }
        if !s.first_logged {
            s.first_logged = true;
            println!("906 floor_depth: first frame active (List-2 curbs/stairs separated from List-1 unit depth)");
        }
        true
    }

    pub fn merge_d02_after_units(encoder: &mut wgpu::CommandEncoder, depth_view: &wgpu::TextureView) {
        let Ok(s) = state().lock() else { return };
        let Some(g) = &s.gpu else { return };
        if g.depth_view != *depth_view {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("1204 merge D02 into scene_depth after List-1 units"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&g.merge_d02);
        pass.set_bind_group(0, &g.merge_d02_bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule with the model types read from the installed files (wiki page): players 0x200 and
    /// monsters 0x100 mark 0x10, items 0x40 mark 0x20; objects 0x10, missiles 0x08, walls 0x20 and
    /// floor models 2 mark nothing; a floor decal passes only on unmarked pixels.
    #[test]
    fn original_rule_by_model_type() {
        use original::*;
        assert_eq!(prepass_mark(0x200), 0x10);
        assert_eq!(prepass_mark(0x100), 0x10);
        assert_eq!(prepass_mark(0x80), 0x10);
        assert_eq!(prepass_mark(0x40), 0x20);
        for t in [0, 1, 2, 4, 8, 0x10, 0x20] {
            assert_eq!(prepass_mark(t), 0, "type {t:#x} marks nothing");
            assert!(!masks_floor_decals(t));
        }
        for t in [0x40, 0x80, 0x100, 0x200] {
            assert!(masks_floor_decals(t), "type {t:#x} hides floor decals");
        }
        assert!(floor_decal_passes(0));
        assert!(floor_decal_passes(0x01 | 0x02 | 0x08)); // grass mark, UI mask, SMAA: outside the read mask
        assert!(!floor_decal_passes(UNIT_BIT));
        assert!(!floor_decal_passes(ITEM_BIT));
        assert!(!floor_decal_passes(TERRAIN_MASK_BIT));
    }

    /// The two host module texts parse and validate, and carry the entry points the pipelines name.
    #[test]
    fn host_programs_validate() {
        for (text, entries) in [
            (depth_wgsl(), &["vs", "capture", "mask"][..]),
            (erase_wgsl(), &["vs", "erase"][..]),
            (floor_depth::capture_wgsl(), &["vs", "capture"][..]),
            (floor_depth::write_depth_wgsl(), &["vs", "write_depth"][..]),
        ] {
            let module = naga::front::wgsl::parse_str(&text).unwrap_or_else(|e| panic!("WGSL: {}", e.emit_to_string(&text)));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).expect("valid");
            for e in entries {
                assert!(module.entry_points.iter().any(|p| p.name == *e), "entry point {e}");
            }
            assert_eq!(module.entry_points.len(), entries.len());
        }
    }
}
