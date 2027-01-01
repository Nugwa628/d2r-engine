//! rof (lava pass): the original LavaMaterial surface (River of Flame flow model
//! `act4_lava_river_flow/lava_lavan`) for the generated map, after the opaque passes and PPR, in
//! the forward position of the water pass.
//!
//! Programs: the original `vs_lava_v` / `ps_lava_p` (installed `data/hd/shaders`), translated with
//! the map typed-NULL authority `map_lava` (the Water source-null set t33, t39, t40, t44..t48
//! bound as typed NULL descriptors, as the water pass does; their reads become the NULL-SRV zero).
//! The caller is the program's own declaration list under the map namespace
//! (`alpha_threshold::contract`), t38 in its own frame group.
//!
//! Inputs, by grade:
//! * geometry, LavaMaterial fields and map paths: the placed original `.model` files
//!   (`d2r_map` `window_packets::lava`), STATIC;
//! * t10: the original `LavaFlowTexture`; t11..t14: Texture2DArray of the three material layers
//!   (slices `""`, `"2"`, `"Top"`), t11 NormalTexture, t12 AlbedoTexture, t13 ORMTexture,
//!   t14 MaskTexture: STATIC by the program's channel use and the installed formats (t11 reads
//!   `.yw` of the BC3 normal maps, t12 `.xyzw` of the BC3 sRGB albedo, t13 `.xyw` of the BC3 ORM,
//!   t14 `.x` of the BC4 noise mask); all three layers of one map have the same size and format;
//! * CB4: `lava::material_rows` (layout and lane grades there; the row 7.z flag UNRESOLVED,
//!   zero);
//! * frame/camera/light roots: the canonical bank setter over the donor window's bank, as the
//!   water pass and Standard actors (HOST POLICY, `map_actor` donor rule);
//! * t38: the original linearized depth of the PPR chain, b10[53] its range (as the water pass);
//! * enabled depth/write/Greater: original Lava material row; the old no-write state remains a diagnostic control;
//! * blend off, cull none and draw order after water remain labelled host choices.
//!
//! Memory: CPU geometry/texture bytes are dropped after upload; textures and programs are shared
//! by every placement; per placement only bind groups and one staged bank per frame.
//! Off: `D2R_LAVA=0` (viewer).
use crate::map_actor::{TERRAIN_DONOR, TerrainWindows, actor_source_bank, donor_inputs, donor};
use crate::map_environment::OriginalSampler;
use crate::map_standard::{RAW20, StandardPipeline, StandardWindow, standard_directional_set_guards, steady_state_root16};
use crate::map_terrain::{BANK_BYTES, BankRing, HOST_DEPTH};
use crate::map_water::{Kind, Refl, bank_reads, dynamic, f32_world, layout_entry, reflect, sampler_desc, target};
use crate::{Error, Result, need};
use d2r_map::generation::window_packets::lava as l;
use d2r_map::generation::window_packets::water_materials::ForwardPlace;
use d2r_shader_iridia::{self as shader, caller_projection::map_lava, resource_contract as rc, stage_link::*};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use wgpu::util::DeviceExt;

fn bad(e: impl ToString) -> Error {
    Error::Invalid(format!("lava: {}", e.to_string()))
}
type Read<'a> = dyn FnMut(&str) -> Result<Vec<u8>> + 'a;

pub use d2r_map::generation::window_packets::lava::LAVA;
/// The original lava pair (installed shader containers, key 0).
pub const VS_BIN: &str = "data/hd/shaders/vs_lava_v.bin";
pub const PS_BIN: &str = "data/hd/shaders/ps_lava_p.bin";
/// The Water source-null set the map host binds as typed NULL descriptors (`map_lava` NULLS).
pub const NULL_IMAGES: [u32; 8] = [33, 39, 40, 44, 45, 46, 47, 48];
/// The frame-target image of the PS (t38 linear depth): its own group.
pub const FRAME_IMAGE: u32 = 38;
const FRAME_GROUP: u32 = 2;
/// Texture2DArray slots and the material map (index into `lava::LAYER_MAPS`
/// = Albedo, Normal, ORM, Mask) each holds, by the program's channel use.
pub const ARRAY_SLOTS: [(u32, usize); 4] = [(11, 1), (12, 0), (13, 2), (14, 3)];

// ----------------------------------------------------------------- programs

/// Prepared original programs (once, shared by every lava placement).
pub struct LavaPrograms {
    pub pair: Arc<shader::PreparedGraphics>,
    /// Bank rows `(root, row)` the original VS/PS read (VS b0/b3 -> roots 0/3, PS b0/b1/b2/b3/b6/b10
    /// -> roots 14/15/16/17/20/24); b4 (material) is per draw and not listed.
    pub bank_reads: Vec<(usize, usize)>,
    pub receipt: Value,
}
impl LavaPrograms {
    /// `read(path)`: installed original resource bytes (GameFiles or an extracted root).
    pub fn prepare(read: &mut Read<'_>, limits: &wgpu::Limits) -> Result<Self> {
        let t0 = std::time::Instant::now();
        let (vc_bytes, pc_bytes) = (read(VS_BIN)?, read(PS_BIN)?);
        let vs = crate::alpha_threshold::source(VS_BIN, &vc_bytes, 0, shader::Stage::Vertex).map_err(bad)?;
        let ps = crate::alpha_threshold::source(PS_BIN, &pc_bytes, 0, shader::Stage::Fragment).map_err(bad)?;
        let vc = crate::alpha_threshold::contract(&vs, 0).map_err(bad)?;
        let mut pc = crate::alpha_threshold::contract(&ps, 1).map_err(bad)?;
        for r in &mut pc.resources {
            if r.class == rc::RegisterClass::ShaderResource && r.register == FRAME_IMAGE {
                r.group = FRAME_GROUP;
            }
        }
        let declared: Vec<u32> = pc.resources.iter().filter(|r| matches!(r.resource, rc::ResourceContractKind::Texture { .. })).map(|r| r.register).collect();
        let missing: Vec<u32> = NULL_IMAGES.iter().chain(ARRAY_SLOTS.iter().map(|(s, _)| s)).chain([&10, &FRAME_IMAGE]).copied().filter(|s| !declared.contains(s)).collect();
        need(missing.is_empty(), &format!("ps_lava_p declares the lava images (missing {missing:?})"))?;
        let cap = map_lava::MapLavaCapability::seal(&vs, &ps, &NULL_IMAGES).map_err(bad)?;
        let projected = shader::projected_caller_contract(&ps, &pc, cap.projection()).map_err(bad)?;
        let draw = DrawContract { revision: DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 };
        let pair = shader::prepare_controlled_graphics(map_lava::PROFILE, &vs, &ps, &vc, &projected, &draw, &target(limits, false), Some(cap.projection())).map_err(bad)?;
        pair.validate_for_profile(map_lava::PROFILE, vs.identity(), ps.identity()).map_err(bad)?;
        pair.validate_artifact().map_err(bad)?;
        let mut reads = bank_reads(vs.bytes(), 0, &[0, 3])?;
        reads.extend(bank_reads(ps.bytes(), 1, &[0, 1, 2, 3, 6, 10])?);
        let kinds = |p: &shader::PreparedShader| json!({"payload": p.payload().kind(), "payload_sha256": p.identity().payload_bytes_sha256}); // the stored digest
        let id = |s: &shader::SourceShader| json!({"path": s.identity().path, "offset": s.identity().offset, "bytes": s.identity().byte_count, "dxbc_sha256": s.identity().dxbc_sha256});
        let receipt = json!({
            "profile": map_lava::PROFILE, "vertex": id(&vs), "fragment": id(&ps), "authority": cap.receipt(),
            "declared_images": declared, "null_images": NULL_IMAGES,
            "pair": [kinds(&pair.vertex), kinds(&pair.fragment)], "prepare_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Self { pair: Arc::new(pair), bank_reads: reads.into_iter().collect(), receipt })
    }
}

// --------------------------------------------------------------- resources

struct GpuMesh {
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
}
struct GpuSection {
    mesh: usize,
    first: u32,
    count: u32,
    /// CB4 (PS b4): the 20 rows of `material_rows`, then zeros, 1536 B.
    material: wgpu::Buffer,
    /// t10 flow map path, then the array keys of t11..t14 (`ARRAY_SLOTS` order).
    flow: String,
    arrays: [String; 4],
}
struct GpuModel {
    meshes: Vec<GpuMesh>,
    /// (section, mesh render layer).
    sections: Vec<(GpuSection, u32)>,
    /// pf cull-origin-only: model-space position box (min, max) of every raw20 row.
    aabb: Option<([f32; 3], [f32; 3])>,
}
struct Placement {
    model: String,
    world: [f32; 16],
    visible: u32,
    entity: String,
    bound: Option<Bound>,
    /// pf cull-origin-only: world XZ box [x0, z0, x1, z1] of the placed model (None: no rows).
    xz: Option<[f32; 4]>,
}

/// pf cull-origin-only (as `map_water::water_cull_extent_on`): the drawn-window lava cull tests the
/// placed model's world XZ box instead of its origin. Off: `D2R_LAVA_CULL_EXTENT=0` (origin test).
pub(crate) fn lava_cull_extent_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_LAVA_CULL_EXTENT").map_or(true, |v| v.trim() != "0"))
}

/// Whether a world XZ box misses the envelope `[x0, z0, x1, z1]`.
#[inline]
pub(crate) fn box_culled([bx0, bz0, bx1, bz1]: [f32; 4], [x0, z0, x1, z1]: [f32; 4]) -> bool {
    bx1 < x0 || bx0 > x1 || bz1 < z0 || bz0 > z1
}
struct Bound {
    donor: String,
    source_bank: Vec<u8>,
    _source: wgpu::Buffer,
    _root16: wgpu::Buffer,
    /// (group0, group1, section index) per drawn section.
    draws: Vec<(wgpu::BindGroup, wgpu::BindGroup, usize)>,
}

/// loadperf Report 84: drawn-window XZ culling + persistent `shared_bank::Frame`
/// root-0-only staging + stack `[u8; 1536]`/`[u32; 8]` dynamic offsets + empty-flush skip for
/// `LavaPass` and `WaterPass` (cuts River of Flame `units_water_ms` from ~1.07 ms to
/// ~0.10 ms and `bank_builds` from 93 to ~18). Off: `D2R_WATER_LAVA_FAST=0`.
pub const WATER_LAVA_FAST_ENV: &str = "D2R_WATER_LAVA_FAST";

pub fn water_lava_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| water_lava_fast_for(std::env::var(WATER_LAVA_FAST_ENV).ok().as_deref()))
}

fn water_lava_fast_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

#[inline]
pub(crate) fn xz_culled(world: &[f32; 16], cull: Option<[f32; 4]>) -> bool {
    if let Some([x0, z0, x1, z1]) = cull {
        let (wx, wz) = (world[12], world[14]);
        wx < x0 || wx > x1 || wz < z0 || wz > z1
    } else {
        false
    }
}

/// The lava pass of the generated map (one pipeline, shared programs/textures).
pub struct LavaPass {
    pipeline: wgpu::RenderPipeline,
    depth_writes: bool,
    layouts: [wgpu::BindGroupLayout; 3],
    vs: Vec<Refl>,
    ps: Vec<Refl>,
    samplers: BTreeMap<u32, wgpu::Sampler>,
    draw_word: wgpu::Buffer,
    /// 2D maps (t10) and arrays (t11..t14) by key.
    textures: BTreeMap<String, wgpu::TextureView>,
    models: BTreeMap<String, GpuModel>,
    places: Vec<Placement>,
    ring: BankRing,
    /// (placement index, root-0 dynamic offset, frame-bank dynamic offset).
    staged: Vec<(usize, u32, u32)>,
    shared_frame: crate::shared_bank::Frame,
    vs_dyn_zero_first: bool,
    n0_dyn: usize,
    n1_dyn: usize,
    logged: bool,
    bank_reads: Vec<(usize, usize)>,
    withheld: Vec<String>,
    pub receipt: Value,
    frames_drawn: u64,
    draws_last_frame: usize,
    g2_cache: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

fn material_bytes(rows: &[[u32; 4]; l::CB4_ROWS]) -> Vec<u8> {
    let mut b = vec![0u8; 1536];
    for (i, w) in rows.iter().flatten().enumerate() {
        b[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    b
}
fn wgpu_format(t: &d2r_assets::texture::Texture) -> Result<wgpu::TextureFormat> {
    use d2r_assets::texture::SourceViewFormat as S;
    Ok(match t.source_view_format().map_err(|e| bad(e.0))? {
        S::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        S::Bc1RgbaUnorm => wgpu::TextureFormat::Bc1RgbaUnorm,
        S::Bc1RgbaUnormSrgb => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
        S::Bc3RgbaUnorm => wgpu::TextureFormat::Bc3RgbaUnorm,
        S::Bc3RgbaUnormSrgb => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
        S::Bc4RUnorm => wgpu::TextureFormat::Bc4RUnorm,
        S::Bc5RgUnorm => wgpu::TextureFormat::Bc5RgUnorm,
    })
}
/// One original texture as a 2D image (`layers` = 1) or the original textures of `paths` as one
/// Texture2DArray (slice k = paths[k]); every slice must have the same size, format and mips.
pub(crate) fn upload(device: &wgpu::Device, queue: &wgpu::Queue, read: &mut Read<'_>, paths: &[String], array: bool) -> Result<wgpu::TextureView> {
    let mut ts = vec![];
    for p in paths {
        let b = read(p)?;
        ts.push(d2r_assets::texture::read_texture(&b).map_err(|e| bad(format!("{p}: {}", e.0)))?);
    }
    let t0 = &ts[0];
    let format = wgpu_format(t0)?;
    for (p, t) in paths.iter().zip(&ts) {
        need(wgpu_format(t)? == format && t.width == t0.width && t.height == t0.height && t.mips.len() == t0.mips.len(), &format!("{p}: array slices of one size, format and mip count"))?;
        need(t.format == d2r_assets::texture::Format::Rgba8 || (t.width % 4 == 0 && t.height % 4 == 0), &format!("{p}: block-aligned original texture"))?;
    }
    let data: Vec<u8> = ts.iter().flat_map(|t| t.mips.iter().flat_map(|m| m.bytes.iter().copied())).collect();
    let tex = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some(if array { "1261 lava layer array" } else { "1261 lava flow map" }),
            size: wgpu::Extent3d { width: t0.width, height: t0.height, depth_or_array_layers: ts.len() as u32 },
            mip_level_count: t0.mips.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            texture_binding_view_dimension: None,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &data,
    );
    Ok(tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(if array { wgpu::TextureViewDimension::D2Array } else { wgpu::TextureViewDimension::D2 }), ..Default::default() }))
}

impl LavaPass {
    /// `read`: installed original files (models, textures); `samplers`: the original global
    /// sampler table; `places`: the LavaMaterial placements of the scene.
    #[allow(clippy::too_many_arguments)]
    pub fn load(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        programs: &LavaPrograms,
        read: &mut Read<'_>,
        samplers: &[OriginalSampler],
        places: &[ForwardPlace],
        hdr_format: wgpu::TextureFormat,
        normal_format: wgpu::TextureFormat,
    ) -> Result<Self> {
        let t0 = std::time::Instant::now();
        let mut withheld = vec![];
        let vs = reflect(&programs.pair.vertex, naga::ShaderStage::Vertex)?;
        let ps = reflect(&programs.pair.fragment, naga::ShaderStage::Fragment)?;
        need(vs.bindings.iter().all(|r| r.group == 0) && ps.bindings.iter().all(|r| r.group == 1 || r.group == FRAME_GROUP || r.group == 0 && r.binding == 127), "lava bindings in groups 0/1/2")?;
        // vs_lava_v reads Position (0) and TextureCoordinates0 (3) of raw20.
        need(vs.locations.contains(&0) && vs.locations.iter().all(|l| *l < 4), &format!("lava VS reads raw20 locations within 0..3 (actual {:?})", vs.locations))?;
        // o0 HDR colour, o1 normal + roughness, o2.xy motion vector (no viewer target: discarded).
        need(ps.locations.contains(&0) && ps.locations.iter().all(|l| *l < 3), &format!("lava PS writes o0..o2 at most (actual {:?})", ps.locations))?;
        let mut e = [vec![], vec![], vec![]];
        for r in &vs.bindings {
            e[r.group as usize].push(layout_entry(r, wgpu::ShaderStages::VERTEX));
        }
        for r in &ps.bindings {
            if let Some(x) = e[r.group as usize].iter_mut().find(|x| x.binding == r.binding) {
                x.visibility |= wgpu::ShaderStages::FRAGMENT;
            } else {
                e[r.group as usize].push(layout_entry(r, wgpu::ShaderStages::FRAGMENT));
            }
        }
        let dynamic_count = e.iter().flatten().filter(|x| matches!(x.ty, wgpu::BindingType::Buffer { has_dynamic_offset: true, .. })).count();
        need(dynamic_count as u32 <= device.limits().max_dynamic_uniform_buffers_per_pipeline_layout, "lava dynamic bank roots within the device limit")?;
        let layouts = e.map(|e| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("1261 lava group"), entries: &e }));
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("1261 lava"),
            bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1]), Some(&layouts[2])],
            immediate_size: 0,
        });
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let vm = crate::iridia_pipeline::create_shader_module(device, programs.pair.vertex.payload(), naga::ShaderStage::Vertex, &vs.entry)?;
        let fm = crate::iridia_pipeline::create_shader_module(device, programs.pair.fragment.payload(), naga::ShaderStage::Fragment, &ps.entry)?;
        let attrs: Vec<wgpu::VertexAttribute> = RAW20
            .iter()
            .enumerate()
            .map(|(i, (f, o))| {
                Ok(wgpu::VertexAttribute {
                    format: match f {
                        d2r_map::renderer_prep::VertexFormat::Snorm16x4 => wgpu::VertexFormat::Snorm16x4,
                        d2r_map::renderer_prep::VertexFormat::Snorm8x4 => wgpu::VertexFormat::Snorm8x4,
                        d2r_map::renderer_prep::VertexFormat::Float16x2 => wgpu::VertexFormat::Float16x2,
                        other => return Err(bad(format!("raw20 format {other:?}"))),
                    },
                    offset: *o as u64,
                    shader_location: i as u32,
                })
            })
            .collect::<Result<_>>()?;
        let writes = |l: u32| if ps.locations.contains(&l) { wgpu::ColorWrites::ALL } else { wgpu::ColorWrites::empty() };
        let targets = [Some(wgpu::ColorTargetState { format: hdr_format, blend: None, write_mask: writes(0) }), Some(wgpu::ColorTargetState { format: normal_format, blend: None, write_mask: writes(1) }), None];
        // Original Lava material row depth bytes are enabled/write/Greater.
        // Retain the old state only for matched surface-compositing qualification.
        let depth_writes = std::env::var("D2R_RIVER_LAVA_DEPTH").as_deref() != Ok("legacy");
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("1261 original lava (forward)"),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &vm,
                entry_point: Some(&vs.entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Ccw, cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::scene_marks::scene_depth_format(device),
                depth_write_enabled: Some(depth_writes),
                depth_compare: Some(if depth_writes { wgpu::CompareFunction::Greater } else { HOST_DEPTH.compare() }),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &fm, entry_point: Some(&ps.entry), compilation_options: Default::default(), targets: &targets }),
            multiview_mask: None,
            cache: None,
        });
        if let Some(err) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("lava pipeline: {err}")));
        }
        let mut sampler_map = BTreeMap::new();
        let mut sampler_rows = vec![];
        for r in vs.bindings.iter().chain(&ps.bindings) {
            if let Kind::Sampler { comparison } = r.kind {
                let s = r.binding - 96;
                if sampler_map.contains_key(&s) {
                    continue;
                }
                let o = samplers.iter().find(|o| o.register == s).ok_or_else(|| bad(format!("original sampler s{s} absent")))?;
                need((o.filter & 0x80 != 0) == comparison, &format!("s{s}: comparison filter matches the declaration"))?;
                sampler_map.insert(s, device.create_sampler(&sampler_desc(o)?));
                sampler_rows.push(json!({"s": s, "filter": format!("{:#x}", o.filter), "address": o.address, "comparison": o.comparison, "max_anisotropy": o.max_anisotropy}));
            }
        }
        let draw_word = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1261 original draw base 0"), contents: &d2r_shader::draw::uniform_bytes(0), usage: wgpu::BufferUsages::UNIFORM });
        // Models (shared per path); textures and arrays (shared per key).
        let mut models = BTreeMap::new();
        let mut paths: Vec<String> = places.iter().map(|p| p.model.clone()).collect();
        paths.sort();
        paths.dedup();
        let mut flows = std::collections::BTreeSet::new();
        let mut arrays: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut model_rows = vec![];
        for path in &paths {
            let parsed = read(path).map_err(|e| e.to_string()).and_then(|b| l::read_lava_model(path, &b).map_err(|e| e.0));
            let m = match parsed {
                Ok(m) => m,
                Err(e) => {
                    withheld.push(format!("{path}: {e}"));
                    continue;
                }
            };
            withheld.extend(m.withheld.iter().cloned());
            let mut meshes = vec![];
            let mut sections = vec![];
            let mut aabb: Option<([f32; 3], [f32; 3])> = None;
            for (mi, mesh) in m.meshes.iter().enumerate() {
                need(mesh.stride == 20 && mesh.raw.len() == mesh.vertex_count as usize * 20, "raw20 rows")?;
                for row in mesh.raw.chunks_exact(20) {
                    let q = crate::map_shadows::decode_position(row);
                    let (lo, hi) = aabb.get_or_insert((q, q));
                    for k in 0..3 {
                        lo[k] = lo[k].min(q[k]);
                        hi[k] = hi[k].max(q[k]);
                    }
                }
                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1261 lava raw20"), contents: &mesh.raw, usage: wgpu::BufferUsages::VERTEX });
                let ib_bytes: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
                let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1261 lava indices"), contents: &ib_bytes, usage: wgpu::BufferUsages::INDEX });
                meshes.push(GpuMesh { vb, ib });
                for s in &mesh.sections {
                    let rows = l::material_rows(s);
                    let material = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1261 lava CB4"), contents: &material_bytes(&rows), usage: wgpu::BufferUsages::UNIFORM });
                    let keys: [String; 4] = std::array::from_fn(|a| {
                        let slices: Vec<String> = (0..l::LAYERS).map(|k| s.maps[k][ARRAY_SLOTS[a].1].clone()).collect();
                        let key = slices.join("|");
                        arrays.insert(key.clone(), slices);
                        key
                    });
                    flows.insert(s.flow.clone());
                    model_rows.push(json!({"model": path, "mesh": mesh.name, "first": s.first_index, "count": s.index_count, "flow": s.flow,
                        "arrays": ARRAY_SLOTS.iter().zip(&keys).map(|((t, _), k)| json!({"t": t, "slices": k.split('|').collect::<Vec<_>>()})).collect::<Vec<_>>(),
                        "cb4": rows.iter().take(20).map(|r| r.map(f32::from_bits)).collect::<Vec<_>>(), "vertex_scale": mesh.vertex_scale}));
                    sections.push((GpuSection { mesh: mi, first: s.first_index, count: s.index_count, material, flow: s.flow.clone(), arrays: keys }, mesh.render_layer));
                }
            }
            models.insert(path.clone(), GpuModel { meshes, sections, aabb });
        }
        let mut textures = BTreeMap::new();
        for p in &flows {
            match upload(device, queue, read, std::slice::from_ref(p), false) {
                Ok(v) => {
                    textures.insert(p.clone(), v);
                }
                Err(e) => withheld.push(format!("texture {p}: {e}")),
            }
        }
        for (key, slices) in &arrays {
            match upload(device, queue, read, slices, true) {
                Ok(v) => {
                    textures.insert(key.clone(), v);
                }
                Err(e) => withheld.push(format!("array {key}: {e}")),
            }
        }
        let drawable = |s: &GpuSection| textures.contains_key(&s.flow) && s.arrays.iter().all(|k| textures.contains_key(k));
        let mut list = vec![];
        for p in places {
            let Some(m) = models.get(&p.model) else { continue };
            if !m.sections.iter().any(|(s, layer)| p.visible & layer != 0 && drawable(s)) {
                withheld.push(format!("{} at {:?}: no visible section with all textures", p.model, [p.world[3][0], p.world[3][2]]));
                continue;
            }
            let world = f32_world(&p.world);
            let xz = m.aabb.map(|b| crate::map_water::world_xz_box(&world, b));
            list.push(Placement { model: p.model.clone(), world, visible: p.visible, entity: p.entity.clone(), bound: None, xz });
        }
        let ring = BankRing::new(device, 3, list.len().max(1) as u32)?;
        for wl in &withheld {
            println!("1261 lava WITHHELD: {wl}");
        }
        let receipt = json!({
            "programs": programs.receipt, "vs_bindings": vs.bindings.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>(),
            "ps_bindings": ps.bindings.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>(),
            "ps_outputs": ps.locations, "samplers": sampler_rows, "placements": list.len(), "models": model_rows, "textures": textures.len(), "withheld": withheld,
            "static": ["geometry, LavaMaterial fields and maps from the placed original .model", "t11 Normal / t12 Albedo / t13 ORM / t14 Mask arrays by channel use and installed formats",
                "CB4 rows 1, 2, layer rows +6 and +7.xy by use (lava::material_rows)", "b10[53] = gameplay linear-depth range (the CB10 frame block row, as the water pass)"],
            "hypotheses": ["CB4 row 0 (Simulation*) packed in file order (not read by ps_lava_p)", "CB4 layer row +5 .x HeightBlendThreshold / .w HeightBias pairing",
                "VS b0 (root 0): the Standard per-draw block from the canonical setter, as the water pass"],
            "depth_state": {"enabled":true,"write":depth_writes,"compare":if depth_writes {"Greater"} else {"GreaterEqual"},
                "source":"original Lava material row", "legacy_control":!depth_writes},
            "unresolved": ["CB4 layer row +7.z integer flag (no file field): zero", "blend off, cull none (forward pass state)", "draw order (after the water pass)"],
            "not_consumed": ["PS o2.xy screen motion vector: the viewer has no motion target"],
            "host_policy": ["donor window bank (frame/camera/light roots) = map_actor donor rule of the placement's position"],
            "load_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        println!(
            "1261 lava pass: {} placements, {} models, {} textures/arrays, {} WITHHELD, programs {} ms, load {:.0} ms",
            list.len(),
            models.len(),
            textures.len(),
            withheld.len(),
            programs.receipt["prepare_ms"].as_f64().unwrap_or(0.).round(),
            t0.elapsed().as_secs_f64() * 1e3
        );
        let vs_dyn: Vec<u32> = vs.bindings.iter().filter(|r| dynamic(r.group, r.binding) && matches!(r.kind, Kind::Uniform(_))).map(|r| r.binding).collect();
        let vs_dyn_zero_first = vs_dyn.first() == Some(&0);
        let n0_dyn = vs_dyn.len();
        let n1_dyn = ps.bindings.iter().filter(|r| r.group == 1 && dynamic(r.group, r.binding) && matches!(r.kind, Kind::Uniform(_))).count();
        Ok(Self {
            pipeline,
            depth_writes,
            layouts,
            vs: vs.bindings,
            ps: ps.bindings,
            samplers: sampler_map,
            draw_word,
            textures,
            models,
            places: list,
            ring,
            staged: vec![],
            shared_frame: crate::shared_bank::Frame::default(),
            vs_dyn_zero_first,
            n0_dyn,
            n1_dyn,
            logged: false,
            bank_reads: programs.bank_reads.clone(),
            withheld,
            receipt,
            frames_drawn: 0,
            draws_last_frame: 0,
            g2_cache: None,
        })
    }

    fn bind(&self, device: &wgpu::Device, standard: &StandardPipeline, p: &Placement, donor: String, source_bank: Vec<u8>, first_bank: &[u8], images: &[(u32, wgpu::TextureView)]) -> Result<Bound> {
        need(first_bank.len() == BANK_BYTES && source_bank.len() == BANK_BYTES, "whole28 banks")?;
        let source = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1261 lava donor source bank (root 20)"), contents: &source_bank, usage: wgpu::BufferUsages::UNIFORM });
        let r16 = steady_state_root16(&first_bank[16 * 1536..17 * 1536]);
        let root16 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1261 lava root16"), contents: &r16, usage: wgpu::BufferUsages::UNIFORM });
        let ring_root = |r: u64| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.ring.buffer, offset: r * 1536, size: wgpu::BufferSize::new(1536) });
        let model = self.models.get(&p.model).ok_or_else(|| bad("bound lava model"))?;
        let mut draws = vec![];
        for (si, (s, layer)) in model.sections.iter().enumerate() {
            if p.visible & layer == 0 || !self.textures.contains_key(&s.flow) || !s.arrays.iter().all(|k| self.textures.contains_key(k)) {
                continue;
            }
            let tex = |slot: u32| -> Result<&wgpu::TextureView> {
                match slot {
                    10 => Ok(&self.textures[&s.flow]),
                    11..=14 => {
                        let a = ARRAY_SLOTS.iter().position(|(t, _)| *t == slot).ok_or_else(|| bad("array slot"))?;
                        Ok(&self.textures[&s.arrays[a]])
                    }
                    _ => images.iter().find(|(t, _)| *t == slot).map(|(_, v)| v).ok_or_else(|| bad(format!("donor image t{slot}"))),
                }
            };
            let sampler = |b: u32| self.samplers.get(&(b - 96)).ok_or_else(|| bad(format!("sampler s{}", b - 96)));
            let mut e0 = vec![];
            for r in &self.vs {
                let res = match (r.binding, &r.kind) {
                    (0 | 3 | 10, Kind::Uniform(_)) => ring_root(r.binding as u64),
                    (4, Kind::Uniform(_)) => s.material.as_entire_binding(),
                    (127, Kind::Uniform(_)) => self.draw_word.as_entire_binding(),
                    (b, Kind::Sampler { .. }) if b >= 96 => wgpu::BindingResource::Sampler(sampler(b)?),
                    _ => return Err(bad(format!("unbound lava VS binding {r:?}"))),
                };
                e0.push(wgpu::BindGroupEntry { binding: r.binding, resource: res });
            }
            let mut e1 = vec![];
            for r in self.ps.iter().filter(|r| r.group != FRAME_GROUP) {
                if r.group == 0 {
                    if !e0.iter().any(|x| x.binding == r.binding) {
                        e0.push(wgpu::BindGroupEntry { binding: r.binding, resource: self.draw_word.as_entire_binding() });
                    }
                    continue;
                }
                let res = match (r.binding, &r.kind) {
                    (0 | 1 | 3 | 10, Kind::Uniform(_)) => ring_root(14 + r.binding as u64),
                    (2, Kind::Uniform(_)) => root16.as_entire_binding(),
                    (4, Kind::Uniform(_)) => s.material.as_entire_binding(),
                    (6, Kind::Uniform(_)) => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &source, offset: 20 * 1536, size: wgpu::BufferSize::new(1536) }),
                    (36, Kind::Storage { .. }) => standard.lights[0].as_entire_binding(),
                    (37, Kind::Storage { .. }) => standard.lights[1].as_entire_binding(),
                    (40, Kind::Storage { .. }) => standard.lights[2].as_entire_binding(),
                    (b, Kind::Texture { .. }) if (32..96).contains(&b) => wgpu::BindingResource::TextureView(tex(b - 32)?),
                    (b, Kind::Sampler { .. }) if b >= 96 => wgpu::BindingResource::Sampler(sampler(b)?),
                    _ => return Err(bad(format!("unbound lava PS binding {r:?}"))),
                };
                e1.push(wgpu::BindGroupEntry { binding: r.binding, resource: res });
            }
            if self.vs.iter().any(|r| r.binding == 127) && !e0.iter().any(|x| x.binding == 127) {
                e0.push(wgpu::BindGroupEntry { binding: 127, resource: self.draw_word.as_entire_binding() });
            }
            let g0 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1261 lava VS"), layout: &self.layouts[0], entries: &e0 });
            let g1 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1261 lava PS"), layout: &self.layouts[1], entries: &e1 });
            draws.push((g0, g1, si));
        }
        Ok(Bound { donor, source_bank, _source: source, _root16: root16, draws })
    }

    /// Stage this frame's lava banks (the Standard stage step, with the frame's canonical setter
    /// `bank`, as the water pass).
    #[allow(clippy::too_many_arguments)]
    pub fn stage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        frame_ordinal: u64,
    ) -> Result<()> {
        self.stage_culled(device, queue, standard, bank, windows, terrain, frame_ordinal, None)
    }

    /// loadperf Report 84: stage visible lava placements within `cull_xz` (`±96` padded drawn
    /// window envelope) using persistent `shared_bank::Frame` root-0-only staging.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_culled(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        frame_ordinal: u64,
        cull_xz: Option<[f32; 4]>,
    ) -> Result<()> {
        self.stage_with_directional_set_culled(
            device,
            queue,
            standard,
            bank,
            windows,
            terrain,
            frame_ordinal,
            crate::zoom_depth::range(),
            1,
            cull_xz,
        )
    }

    /// Stage against the depth range used by the caller's own t38.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_at_depth_range(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        frame_ordinal: u64,
        depth_range: (f32, f32),
    ) -> Result<()> {
        self.stage_with_directional_set_culled(device, queue, standard, bank, windows, terrain, frame_ordinal, depth_range, 1, None)
    }

    /// Stage with a known original scene directional set and a scene-local t38.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_with_directional_set(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        frame_ordinal: u64,
        depth_range: (f32, f32),
        directional_count: u32,
    ) -> Result<()> {
        self.stage_with_directional_set_culled(device, queue, standard, bank, windows, terrain, frame_ordinal, depth_range, directional_count, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn stage_with_directional_set_culled(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        frame_ordinal: u64,
        depth_range: (f32, f32),
        directional_count: u32,
        cull_xz: Option<[f32; 4]>,
    ) -> Result<()> {
        let fast = water_lava_fast_on();
        let cull = cull_xz.filter(|_| fast);
        let use_shared = fast && self.vs_dyn_zero_first;
        self.ring.begin_frame(frame_ordinal);
        self.staged.clear();
        self.shared_frame.clear_keep_cap();
        let row53 = crate::map_terrain::cb10_53(depth_range);
        let mut bytes53 = [0u8; 16];
        for (j, v) in row53.iter().enumerate() {
            bytes53[j * 4..j * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        let mut r0_buf = [0u8; 1536];
        let extent = lava_cull_extent_on();
        // Placements whose origin is outside the envelope while their box overlaps it (kept with the extent
        // test, dropped by the origin test).
        let mut edge: Vec<usize> = Vec::new();
        for i in 0..self.places.len() {
            let world = self.places[i].world;
            let origin_out = xz_culled(&world, cull);
            let box_out = match (self.places[i].xz, cull) {
                (Some(b), Some(c)) => box_culled(b, c),
                _ => origin_out,
            };
            if origin_out && !box_out {
                edge.push(i);
            }
            if if extent { box_out } else { origin_out } {
                continue;
            }
            let cur_donor = self.places[i].bound.as_ref().map(|b| b.donor.as_str());
            let Some(key) = donor([world[12], 0., world[14]], cur_donor, windows, terrain) else { continue };
            if cur_donor != Some(key.as_str()) {
                let (donor, images) = donor_inputs(&key, windows, terrain)?;
                if key.starts_with(TERRAIN_DONOR) && !self.logged {
                    println!("1261 lava donor HOST POLICY: {key} for {} (no bound Standard window with a draw)", self.places[i].model);
                }
                let sb = actor_source_bank(&donor, &world)?;
                let first = bank(&sb)?;
                let b = self.bind(device, standard, &self.places[i], key, sb, &first, &images)?;
                self.places[i].bound = Some(b);
            }
            let b = self.places[i].bound.as_ref().ok_or_else(|| bad("bound placement"))?;
            if use_shared {
                if let Some((sb, frame_off)) = self.shared_frame.get(&b.donor, &b.source_bank, || Err(bad("first"))).ok().flatten() {
                    crate::shared_bank::unit_root0_into(&b.source_bank, &world, &sb, &mut r0_buf)?;
                    let r0_off = self.ring.stage_root(&r0_buf)?;
                    self.staged.push((i, r0_off, frame_off));
                    continue;
                }
            }
            let mut cur = bank(&b.source_bank)?;
            standard_directional_set_guards(&cur, directional_count)?;
            // b10[53] = the gameplay linear-depth range (STATIC CB10 frame block row; the water pass
            // writes it for the same t38 decode). PS root 24 (the VS reads no b10).
            let at = 24 * 1536 + 53 * 16;
            cur[at..at + 16].copy_from_slice(&bytes53);
            if !self.logged {
                let zero: Vec<String> = self.bank_reads.iter().filter(|(root, row)| cur[root * 1536 + row * 16..root * 1536 + row * 16 + 16].iter().all(|x| *x == 0))
                    .map(|(root, row)| format!("{}b{}[{row}]", if *root < 14 { "VS " } else { "PS " }, root % 14)).collect();
                println!("1261 lava t38 decode b10[53] (PS root 24): {row53:?}; bank rows read by vs_lava_v/ps_lava_p and zero in the staged bank (donor {}): {} of {}: {}", b.donor, zero.len(), self.bank_reads.len(), zero.join(" "));
                self.logged = true;
            }
            let off = self.ring.stage(&cur)?;
            self.staged.push((i, off, off));
            if use_shared {
                let _ = self.shared_frame.get(&b.donor, &b.source_bank, || Ok((cur, off)));
            }
        }
        if let Some(c) = cull {
            // pf diagnostic: staged count and the edge placements (origin outside, box inside), logged on change.
            static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
            let key = (self.staged.len() as u64) << 32 | edge.len() as u64;
            if LAST.swap(key, std::sync::atomic::Ordering::Relaxed) != key {
                let names: Vec<String> = edge.iter().map(|&i| {
                    let p = &self.places[i];
                    format!("{} origin [{:.0}, {:.0}] box {:?}", p.model.rsplit('/').next().unwrap_or(&p.model), p.world[12], p.world[14], p.xz.map(|b| b.map(|v| v.round())))
                }).collect();
                println!("1208 lava cull: {} staged of {} (extent {}, box {c:?}, frame {frame_ordinal}); {} with the origin outside and the box inside ({}): {names:?}",
                    self.staged.len(), self.places.len(), if extent { "on" } else { "off (D2R_LAVA_CULL_EXTENT=0)" }, edge.len(),
                    if extent { "kept by the extent test" } else { "DROPPED by the origin test" });
            }
        }
        if !fast || !self.staged.is_empty() {
            self.ring.flush(queue);
        }
        Ok(())
    }

    /// Record the lava pass: every staged placement. `linear_depth`: the original linearized depth
    /// of this frame (t38, R32Float).
    #[allow(clippy::too_many_arguments)]
    pub fn encode(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, hdr_v: &wgpu::TextureView, normal_v: &wgpu::TextureView, depth_v: &wgpu::TextureView, linear_depth: &wgpu::TextureView) -> Result<usize> {
        self.draws_last_frame = 0;
        if self.staged.is_empty() {
            return Ok(0);
        }
        let g2_owned;
        let g2: &wgpu::BindGroup = if crate::map_reflections::refl_lava_fast_on() {
            if self.g2_cache.as_ref().is_none_or(|(v, _)| v != linear_depth) {
                let mut e2 = vec![];
                for r in self.ps.iter().filter(|r| r.group == FRAME_GROUP) {
                    need(r.binding == 32 + FRAME_IMAGE, &format!("frame image binding {}", r.binding))?;
                    e2.push(wgpu::BindGroupEntry { binding: r.binding, resource: wgpu::BindingResource::TextureView(linear_depth) });
                }
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1261 lava frame images"), layout: &self.layouts[2], entries: &e2 });
                self.g2_cache = Some((linear_depth.clone(), bg));
            }
            &self.g2_cache.as_ref().unwrap().1
        } else {
            let mut e2 = vec![];
            for r in self.ps.iter().filter(|r| r.group == FRAME_GROUP) {
                need(r.binding == 32 + FRAME_IMAGE, &format!("frame image binding {}", r.binding))?;
                e2.push(wgpu::BindGroupEntry { binding: r.binding, resource: wgpu::BindingResource::TextureView(linear_depth) });
            }
            g2_owned = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1261 lava frame images"), layout: &self.layouts[2], entries: &e2 });
            &g2_owned
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("1261 original lava pass"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment { view: hdr_v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } }),
                Some(wgpu::RenderPassColorAttachment { view: normal_v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } }),
                None,
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: depth_v,
                depth_ops: self.depth_writes.then_some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: None }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(2, g2, &[]);
        let n0 = self.n0_dyn;
        let n1 = self.n1_dyn;
        let mut offs0 = [0u32; 8];
        let mut offs1 = [0u32; 8];
        for &(i, r0_off, frame_off) in &self.staged {
            let p = &self.places[i];
            let (Some(b), Some(m)) = (&p.bound, self.models.get(&p.model)) else { continue };
            if n0 <= offs0.len() && n1 <= offs1.len() {
                offs0[..n0].fill(frame_off);
                if n0 > 0 {
                    offs0[0] = r0_off;
                }
                offs1[..n1].fill(frame_off);
                for (g0, g1, si) in &b.draws {
                    let s = &m.sections[*si].0;
                    let mesh = &m.meshes[s.mesh];
                    pass.set_bind_group(0, g0, &offs0[..n0]);
                    pass.set_bind_group(1, g1, &offs1[..n1]);
                    pass.set_vertex_buffer(0, mesh.vb.slice(..));
                    pass.set_index_buffer(mesh.ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(s.first..s.first + s.count, 0, 0..1);
                    self.draws_last_frame += 1;
                }
            } else {
                let mut v0 = vec![frame_off; n0];
                if !v0.is_empty() {
                    v0[0] = r0_off;
                }
                let v1 = vec![frame_off; n1];
                for (g0, g1, si) in &b.draws {
                    let s = &m.sections[*si].0;
                    let mesh = &m.meshes[s.mesh];
                    pass.set_bind_group(0, g0, &v0);
                    pass.set_bind_group(1, g1, &v1);
                    pass.set_vertex_buffer(0, mesh.vb.slice(..));
                    pass.set_index_buffer(mesh.ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(s.first..s.first + s.count, 0, 0..1);
                    self.draws_last_frame += 1;
                }
            }
        }
        drop(pass);
        self.frames_drawn += 1;
        Ok(self.draws_last_frame)
    }

    pub fn frames_drawn(&self) -> u64 {
        self.frames_drawn
    }
    pub fn placements(&self) -> usize {
        self.places.len()
    }
    pub fn withheld(&self) -> &[String] {
        &self.withheld
    }
    /// Receipt with this run's counters.
    pub fn report(&self) -> Value {
        let mut r = self.receipt.clone();
        r["frames_drawn"] = self.frames_drawn.into();
        r["draws_last_frame"] = self.draws_last_frame.into();
        r["bound"] = self.places.iter().map(|p| json!({"model": p.model, "entity": p.entity, "at": [p.world[12], p.world[13], p.world[14]], "donor": p.bound.as_ref().map(|b| b.donor.clone())})).collect::<Vec<_>>().into();
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_lava_fast_gate_and_cull_check() {
        assert!(water_lava_fast_for(None));
        assert!(water_lava_fast_for(Some("1")));
        assert!(!water_lava_fast_for(Some("0")));
        assert!(!water_lava_fast_for(Some(" 0 ")));

        let mut w = [0.0f32; 16];
        w[12] = 100.0;
        w[14] = 200.0;
        assert!(!xz_culled(&w, None));
        assert!(!xz_culled(&w, Some([50.0, 150.0, 150.0, 250.0])));
        assert!(xz_culled(&w, Some([101.0, 150.0, 200.0, 250.0])));
        assert!(xz_culled(&w, Some([50.0, 201.0, 150.0, 250.0])));
    }
}

#[cfg(test)]
mod texture_tests;

#[cfg(test)]
mod behavior_tests {
    use super::*;

    /// River of Flame case from the pf same-seed run: a 250 HD lava tile placed at its north-west corner
    /// (origin [479, 1439]) whose box reaches into the drawn-window envelope; the origin test drops it.
    #[test]
    fn lava_extent_keeps_a_tile_whose_corner_origin_is_off_the_envelope() {
        let mut w = [0.0f32; 16];
        (w[0], w[5], w[10], w[15], w[12], w[14]) = (1.0, 1.0, 1.0, 1.0, 479.0, 1439.0);
        let b = crate::map_water::world_xz_box(&w, ([0.0, 0.0, 0.0], [250.0, 4.0, 250.0]));
        assert_eq!(b, [479.0, 1439.0, 729.0, 1689.0]);
        let env = [541.1501, 1661.732, 1011.09143, 2336.6533];
        assert!(xz_culled(&w, Some(env)), "the origin test culls it");
        assert!(!box_culled(b, env), "the box test keeps it");
        assert!(box_culled(b, [730.0, 1661.0, 1011.0, 2336.0]), "a box that misses the envelope is still culled");
    }
}
