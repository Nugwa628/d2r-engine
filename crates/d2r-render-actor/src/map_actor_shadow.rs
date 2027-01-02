//! diablo player shadow: the player actor as a slice-0 (key light, 0x2000)
//! directional caster with the original shadow programs of its materials.
//!
//! Source selection (S0 column):
//! - VariantMaterial body/armour parts at skinning I=4, ALPHA_THRESHOLD P=S=0:
//!   `vs_models_shadows_v`-4 + `ps_models_shadows_p`-0 (the 172-byte empty fragment);
//! - StandardHair parts: `vs_models_shadows_v`-4 + `ps_hair_shadows_p`-0 (8b12e6ea),
//!   t10 = the part's AlbedoTexture, s0 = the original global sampler table s0,
//!   `discard` when `2 * t10.a - 1 < 0`.
//! The Sorceress ModelDefinitionComponent shadowMask is 3 on every part: slice 0 only
//! ([`crate::map_shadows::casts_into_slice`]); slice 1 (mask & 0xc) stays empty.
//!
//! VS4 reads (vs_models_shadows_v-4 asm): o0 = skinned position x cb0[0..3] x
//! cb3[21..24]; o1 = previous world cb0[12..15] x cb3[29..32]; o2 = uv; o3 = cb3[5..8]
//! (view). The original passes the same shadow clip in both clip slots.
//! Neither caster PS reads o1 or o3.
//!
//! Raster: depth GREATER + write, bias 0 ([`crate::map_shadows::depth_policy`]);
//! cull BACK unless the part's material is `IsDoubleSided` or hair (cull NONE).
//!
//! Unresolved (labelled in the receipt): the shadow view rows cb3[5..8] (the fit's
//! separate light view is not produced by `fit_slice`; feeds only o3, unread);
//! skinned depth-only program admission beyond this pair (dither S270 programs,
//! point/spot casters); the native item bank's optional slice (not read by
//! these two PS).
#[cfg(feature = "map-shadow")]
use crate::map_hair::{HAIR_MAPS, PALETTE_BYTES, RAW28, palette_bytes};
use crate::{Error, Result, need};
use d2r_assets::gr2::Reader;
use serde_json::{Value, json};
use std::path::Path;

#[cfg(feature = "map-shadow")]
pub mod secondary_shadow;
/// Slice-1 casters of the monster-renderer units.
#[cfg(feature = "map-shadow")]
pub mod unit_casters;

/// loadperf Report 88: skip per-frame diagnostic SHA-256 / JSON receipts in `PlayerCaster`
/// and `secondary_shadow` when `D2R_RIVER_SHADOW_TRACE` is unset, dirty-check constant `cb3` / item
/// `bank` writes, avoid per-frame heap `Vec` in `record_layers`, and batch `CasterWindow`
/// render-bundle execution across windows. Off: `D2R_SHADOW_RECORD_FAST=0`.
pub const SHADOW_RECORD_FAST_ENV: &str = "D2R_SHADOW_RECORD_FAST";
pub fn shadow_record_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(SHADOW_RECORD_FAST_ENV).map_or(true, |v| v.trim() != "0"))
}

pub(crate) fn rf6_trace_receipts_needed() -> bool {
    if !shadow_record_fast_on() || secondary_shadow::enabled() {
        return true;
    }
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("D2R_RIVER_SHADOW_TRACE").is_some())
}

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map actor shadow: {}", s.to_string()))
}

/// Original container slices (3.3.93847 identity; installed game at run time). VS4 is the
/// actor177 ActorDepthVertex4 profile (`d2r_shader::actor`).
pub const HAIR_PS: crate::map_hair::ContainerSlice = (
    "data/hd/shaders/ps_hair_shadows_p.bin",
    "3ccadb18f372055910532748dba05b4b1a01abb9ac9aab3061243e82e4d99796",
    608,
    236,
    372,
    "8b12e6ea52cfe28c38d3ad01c78758a3bbcbc8a59078d9ef6757bf3260c93208",
);
/// `ps_models_shadows_p`-0 (the terrain_shadow retained DXBC be197549 is this slice).
pub const BODY_PS: crate::map_hair::ContainerSlice = (
    "data/hd/shaders/ps_models_shadows_p.bin",
    "4d0524ae036d610f481fb13293d495032f77e371fc7a4d79f97da75ffbdcb2d8",
    2084,
    336,
    172,
    "be1975491388c4ac9fe72b9c93e3c6f76e4703548c10b05bfcf4001da392c544",
);
pub const BODY_PROFILE: &str = "diablo1121-player-caster-vs4-models-shadows0-v1";
pub const HAIR_PROFILE: &str = "diablo1121-player-caster-vs4-hair-shadows0-v1";
/// Slice-0 shadow mask bit of ModelDefinitionComponent.shadowMask.
pub const SLICE: u32 = 0;

/// One caster mesh: unchanged original raw28 + indices + bone palette, draws per group.
// Clone for ActorSet::with_clips (a set that adds clips shares its meshes)
#[derive(Clone)]
pub struct CasterMesh {
    pub name: String,
    pub render_layer: u32,
    pub raw28: Vec<u8>,
    pub indices: Vec<u32>,
    pub palette: Vec<u32>,
    /// (first index, index count, double sided)
    pub groups: Vec<(u32, u32, bool)>,
    /// Cut-out groups: (first index, albedo texture path).
    pub cutouts: Vec<(u32, String)>,
}

/// Whether `threshold_bits` (f32 bits from material block word 0) requests an alpha-tested shadow.
pub fn cuts_shadow(threshold_bits: u32) -> bool {
    let t = f32::from_bits(threshold_bits);
    t.is_finite() && t >= 0.25
}

impl CasterMesh {
    /// Albedo paths for every group when all groups of this mesh are cut-outs.
    pub fn cutout_albedos(&self) -> Option<Vec<&str>> {
        if self.cutouts.is_empty() || self.cutouts.len() != self.groups.len() {
            return None;
        }
        self.groups
            .iter()
            .map(|(first, _, _)| self.cutouts.iter().find(|(f, _)| *f == *first).map(|(_, p)| p.as_str()))
            .collect()
    }
}

/// `IsDoubleSided` of material binding `material` of mesh `mesh` (absent = 0).
/// prison: `index` = the mesh's position in the original `Meshes` array. With it the mesh is taken by
/// position (its name must agree), so a model whose meshes share one name (boneprison1..4: every bone piece
/// is `SIM_OUT`) resolves; without it the name must be unique, as before.
pub fn material_double_sided(model: &[u8], mesh: &str, index: Option<usize>, material: u32) -> Result<bool> {
    let e = |x: d2r_assets::Error| bad(format!("model material: {}", x.0));
    let mut r = Reader::new(model).map_err(e)?;
    let root = r.root();
    let f = r.find(root, "Meshes").map_err(e)?;
    let mut found = None;
    for (at, node) in r.array(f).map_err(e)?.into_iter().enumerate() {
        if index.is_some_and(|i| i != at) {
            continue;
        }
        let f = r.find(node, "Name").map_err(e)?;
        if r.string(f).map_err(e)? != mesh {
            need(index.is_none(), "mesh name at the given index")?;
            continue;
        }
        need(found.is_none(), "unique original mesh name")?;
        need(r.has(node, "MaterialBindings").map_err(e)?, "mesh has material bindings")?;
        let f = r.find(node, "MaterialBindings").map_err(e)?;
        let bindings = r.array(f).map_err(e)?;
        let b = *bindings.get(material as usize).ok_or_else(|| bad("material index outside the bindings"))?;
        let f = r.find(b, "Material").map_err(e)?;
        let m = r.object(f).map_err(e)?;
        let mut double = false;
        if m.data.valid() && m.type_ref.valid() && r.has(m, "ExtendedData").map_err(e)? {
            let f = r.find(m, "ExtendedData").map_err(e)?;
            let x = r.object(f).map_err(e)?;
            if x.data.valid() && x.type_ref.valid() && r.has(x, "IsDoubleSided").map_err(e)? {
                let f = r.find(x, "IsDoubleSided").map_err(e)?;
                double = r.number(f, 0).map_err(e)? != 0.;
            }
        }
        found = Some(double);
    }
    found.ok_or_else(|| bad(format!("mesh {mesh} absent from the original model")))
}

#[cfg(feature = "map-shadow")]
/// CPU-prepared caster pairs (no device).
pub struct CasterPrograms {
    pub body: d2r_shader_iridia::PreparedGraphics,
    pub hair: d2r_shader_iridia::PreparedGraphics,
    pub receipt: Value,
}
#[cfg(feature = "map-shadow")]
impl CasterPrograms {
    /// From the installed containers and the embedded VS4 caller contract (no repository reads).
    pub fn prepare(shaders: &crate::map_hair::HairShaders, limits: &wgpu::Limits) -> Result<Self> {
        use d2r_shader_iridia::resource_contract::{CallerContract, RESOURCE_REVISION, RegisterClass, ResourceContract, ResourceContractKind as K};
        use d2r_shader_iridia::Stage;
        let t0 = std::time::Instant::now();
        let vp = d2r_shader::actor::profile(d2r_shader::actor::ActorShader::ActorDepthVertex4);
        let vs = crate::actor_prepare::source_from(shaders, &vp).map_err(|e| bad(format!("{}: {e}", vp.path)))?;
        let version_warnings = shaders.version_warnings(&[(HAIR_PS.0, HAIR_PS.1), (BODY_PS.0, BODY_PS.1)]);
        for w in &version_warnings {
            eprintln!("{w}");
        }
        let body_ps = shaders.extract(BODY_PS, Stage::Fragment)?;
        let hair_ps = shaders.extract(HAIR_PS, Stage::Fragment)?;
        let contracts = crate::map_hair::hair_contracts()?;
        let vc: CallerContract = serde_json::from_value(contracts["actor"]["ActorDepthVertex4"]["caller"].clone()).map_err(bad)?;
        let empty = CallerContract { revision: RESOURCE_REVISION.into(), resources: vec![] };
        let row = |class, register, binding, resource| ResourceContract { class, register, space: 0, count: 1, group: 1, binding, resource };
        let hair_pc = CallerContract {
            revision: RESOURCE_REVISION.into(),
            resources: vec![
                row(RegisterClass::ShaderResource, 10, 42, K::Texture { dimension: "d2".into(), arrayed: false, multisampled: false, sample: "float".into() }),
                row(RegisterClass::Sampler, 0, 128, K::Sampler { comparison: false }),
            ],
        };
        let target = crate::map_hair::ActorHairPrograms::target(limits);
        let draw = d2r_shader_iridia::stage_link::DrawContract { revision: d2r_shader_iridia::stage_link::DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 };
        let body = d2r_shader_iridia::prepare_controlled_graphics(BODY_PROFILE, &vs, &body_ps, &vc, &empty, &draw, &target, None).map_err(bad)?;
        body.validate_artifact().map_err(bad)?;
        let hair = d2r_shader_iridia::prepare_controlled_graphics(HAIR_PROFILE, &vs, &hair_ps, &vc, &hair_pc, &draw, &target, None).map_err(bad)?;
        hair.validate_artifact().map_err(bad)?;
        let receipt = json!({
            "vs": {"file": vp.path, "dxbc_sha256": vs.identity().dxbc_sha256, "caller": "embedded map_hair_contracts.json ActorDepthVertex4", "payload": body.vertex.identity().payload_sha256},
            "body_ps": {"file": BODY_PS.0, "dxbc_sha256": body_ps.identity().dxbc_sha256, "payload": body.fragment.identity().payload_sha256, "selection": "ps_models_shadows_p ALPHA_THRESHOLD=0 (VariantMaterial at I=4, P=S=0)"},
            "hair_ps": {"file": HAIR_PS.0, "dxbc_sha256": hair_ps.identity().dxbc_sha256, "payload": hair.fragment.identity().payload_sha256, "selection": "ps_hair_shadows_p-0 (StandardHair, empty option list)"},
            "version_warnings": version_warnings,
            "prepare_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Self { body, hair, receipt })
    }
}

#[cfg(feature = "map-shadow")]
struct CasterDraw {
    first: u32,
    count: u32,
    /// 0 body cull back, 1 body cull none, 2 hair (cull none)
    pipeline: usize,
    ps: Option<wgpu::BindGroup>,
}
#[cfg(feature = "map-shadow")]
struct CasterMeshGpu {
    render_layer: u32,
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    palette: wgpu::Buffer,
    bones: Vec<u32>,
    vs: [Option<wgpu::BindGroup>; 2],
    draws: Vec<CasterDraw>,
}

#[cfg(feature = "map-shadow")]
/// The part of the caster bind that does not depend on the actor: the stage payloads and modules of
/// the two pairs, their layouts, the three render pipelines and the s0 sampler. Before, every actor's bind made them
/// again (8 to 17 ms on the frame thread per front-end hero, GPU result); `caster_shared` keeps one per device.
pub struct CasterShared {
    bvs: crate::precise_stage::StagePayload,
    bfs: crate::precise_stage::StagePayload,
    hvs: crate::precise_stage::StagePayload,
    hfs: crate::precise_stage::StagePayload,
    bobj: crate::precise_stage::PreciseLayoutObjects,
    hobj: crate::precise_stage::PreciseLayoutObjects,
    pipelines: [wgpu::RenderPipeline; 3],
    summaries: Value,
    sampler: wgpu::Sampler,
    s0_fact: Value,
    depth: crate::map_shadows::DepthPolicy,
}
#[cfg(feature = "map-shadow")]
impl CasterShared {
    pub fn new(owner: &crate::precise_stage::PreciseOwner, root: &Path, programs: &CasterPrograms, depth: crate::map_shadows::DepthPolicy) -> Result<Self> {
        use crate::map_shadows as sh;
        use crate::precise_stage as ps;
        let device = owner.device();
        // Its own scope: these objects must be valid wherever they are reused.
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pair = |p: &d2r_shader_iridia::PreparedGraphics| -> Result<(ps::StagePayload, ps::StagePayload)> {
            Ok((ps::StagePayload::from_shader_payload(p.vertex.payload())?, ps::StagePayload::from_shader_payload(p.fragment.payload())?))
        };
        let (bvs, bfs) = pair(&programs.body)?;
        let (hvs, hfs) = pair(&programs.hair)?;
        let bmods = ps::create_pair(owner, &bvs, &bfs)?;
        let hmods = ps::create_pair(owner, &hvs, &hfs)?;
        let bobj = bmods.layout.create(device, "1121 player caster body");
        let hobj = hmods.layout.create(device, "1121 player caster hair");
        let formats = [wgpu::VertexFormat::Snorm16x4, wgpu::VertexFormat::Unorm8x4, wgpu::VertexFormat::Uint8x4, wgpu::VertexFormat::Snorm8x4, wgpu::VertexFormat::Snorm8x4, wgpu::VertexFormat::Float16x2];
        let attrs: Vec<wgpu::VertexAttribute> =
            RAW28.iter().zip(formats).enumerate().map(|(i, ((off, ..), format))| wgpu::VertexAttribute { format, offset: *off as u64, shader_location: i as u32 }).collect();
        let create = |label: &str, mods: &ps::PrecisePipelineModules, layout: &wgpu::PipelineLayout, cull: sh::CasterCull| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &mods.vertex.module,
                    entry_point: Some(&mods.vertex.entry),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 28, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
                },
                primitive: sh::caster_primitive(cull),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: sh::SHADOW_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(depth.compare),
                    stencil: Default::default(),
                    bias: depth.bias,
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState { module: &mods.fragment.module, entry_point: Some(&mods.fragment.entry), compilation_options: Default::default(), targets: &[] }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipelines = [
            create("1121 player caster vs_models_shadows_v-4 + ps_models_shadows_p-0 (cull back)", &bmods, &bobj.pipeline_layout, sh::CasterCull::Back),
            create("1121 player caster vs_models_shadows_v-4 + ps_models_shadows_p-0 (cull none, IsDoubleSided)", &bmods, &bobj.pipeline_layout, sh::CasterCull::None),
            create("1121 player caster vs_models_shadows_v-4 + ps_hair_shadows_p-0 (cull none)", &hmods, &hobj.pipeline_layout, sh::CasterCull::None),
        ];
        let table = crate::map_environment::original_sampler_table(root)?;
        let (sampler, s0_fact) = crate::map_hair::table_sampler(device, table.first().ok_or_else(|| bad("sampler table s0"))?, false)?;
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("caster pipeline validation: {e}")));
        }
        let summaries = json!({"body": {"vertex": bmods.vertex.summary(), "fragment": bmods.fragment.summary()}, "hair": {"vertex": hmods.vertex.summary(), "fragment": hmods.fragment.summary()}});
        Ok(Self { bvs, bfs, hvs, hfs, bobj, hobj, pipelines, summaries, sampler, s0_fact, depth })
    }
}

#[cfg(feature = "map-shadow")]
/// GPU side of the player's slice-0 caster.
pub struct PlayerCaster {
    fresh_secondary: Option<secondary_shadow::Caster>,
    pipelines: [wgpu::RenderPipeline; 3],
    body_empty: Vec<wgpu::BindGroup>,
    meshes: Vec<CasterMeshGpu>,
    cb0: wgpu::Buffer,
    cb3: wgpu::Buffer,
    _static: Vec<wgpu::Buffer>,
    _sampler: wgpu::Sampler,
    previous: Option<Vec<[f32; 16]>>,
    /// Bestiary resident parts: caster meshes (body meshes, then hair meshes, in bind order)
    /// skipped by [`Self::record_layers`]; empty = every mesh casts.
    hidden: Vec<bool>,
    last_cb3: Option<[u8; 1536]>,
    last_draws: Option<usize>,
    pub receipt: Value,
    pub last: Value,
}
#[cfg(feature = "map-shadow")]
impl PlayerCaster {
    /// Bestiary resident parts: flag the caster meshes (bind order: `body`, then `hair`) of the
    /// part variants not selected this frame. Missing entries cast.
    pub fn hide_meshes(&mut self, hidden: &[bool]) {
        self.hidden.clear();
        self.hidden.extend_from_slice(hidden);
    }

    /// `body`: the Standard (VariantMaterial) caster meshes; `hair`: the StandardHair
    /// meshes (AlbedoTexture of each group = t10); `views`: the actor's uploaded textures.
    pub fn bind(
        owner: &crate::precise_stage::PreciseOwner,
        root: &Path,
        programs: &CasterPrograms,
        body: &[CasterMesh],
        hair: &[crate::map_hair::HairMesh],
        views: &[(String, wgpu::TextureView)],
        depth: crate::map_shadows::DepthPolicy,
    ) -> Result<Self> {
        Self::bind_with_secondary(owner, root, programs, body, hair, views, depth, secondary_shadow::enabled())
    }

    /// Explicit per-actor setup selection; other callers retain the original bind contract.
    pub fn bind_with_secondary(
        owner: &crate::precise_stage::PreciseOwner,
        root: &Path,
        programs: &CasterPrograms,
        body: &[CasterMesh],
        hair: &[crate::map_hair::HairMesh],
        views: &[(String, wgpu::TextureView)],
        depth: crate::map_shadows::DepthPolicy,
        fresh_secondary: bool,
    ) -> Result<Self> {
        let shared = CasterShared::new(owner, root, programs, depth)?;
        Self::bind_shared(owner, root, programs, &shared, body, hair, views, fresh_secondary)
    }

    /// The actor's part of the bind (uniform, vertex, index and palette buffers and the bind
    /// groups) with the device's shared part (`caster_shared`). The same calls and objects as the single bind.
    #[allow(clippy::too_many_arguments)]
    pub fn bind_shared(
        owner: &crate::precise_stage::PreciseOwner,
        root: &Path,
        programs: &CasterPrograms,
        shared: &CasterShared,
        body: &[CasterMesh],
        hair: &[crate::map_hair::HairMesh],
        views: &[(String, wgpu::TextureView)],
        fresh_secondary: bool,
    ) -> Result<Self> {
        use crate::precise_stage as ps;
        use wgpu::util::DeviceExt;
        let device = owner.device();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let CasterShared { bvs, bfs, hvs, hfs, bobj, hobj, pipelines, summaries, sampler, s0_fact, depth } = shared;
        let uniform = |label: &str, bytes: &[u8]| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: bytes, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        let cb0 = uniform("1121 player caster VS CB0 (actor object rows)", &[0u8; 1536]);
        let cb3 = uniform("1121 player caster VS CB3 (slice-0 clip at rows 21..24 and 29..32)", &[0u8; 1536]);
        let draw_word = uniform("1121 player caster draw base 0", &d2r_shader::draw::uniform_bytes(0));
        let vs_group = |layouts: &[wgpu::BindGroupLayout], bindings: &[ps::ReceiptBinding], palette: &wgpu::Buffer| -> Result<Option<wgpu::BindGroup>> {
            let mut e = vec![];
            for r in bindings {
                need(r.group == 0, "caster VS bindings in group 0")?;
                let resource = match r.binding {
                    0 => cb0.as_entire_binding(),
                    2 => palette.as_entire_binding(),
                    3 => cb3.as_entire_binding(),
                    127 => draw_word.as_entire_binding(),
                    b => return Err(bad(format!("unbound caster VS binding {b}"))),
                };
                e.push(wgpu::BindGroupEntry { binding: r.binding, resource });
            }
            Ok(Some(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1121 player caster VS"), layout: &layouts[0], entries: &e })))
        };
        need(bfs.bindings().is_empty(), "ps_models_shadows_p-0 declares no resources")?;
        // Groups of the body layout above 0 have no entries (empty PS): bind empty groups.
        let body_empty: Vec<wgpu::BindGroup> =
            bobj.bind_group_layouts.iter().skip(1).map(|l| device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1121 player caster body (empty group)"), layout: l, entries: &[] })).collect();
        let view = |path: &str| -> Result<&wgpu::TextureView> { views.iter().find(|(p, _)| p == path).map(|(_, v)| v).ok_or_else(|| bad(format!("uploaded {path}"))) };
        let albedo = HAIR_MAPS.iter().find(|(s, _)| *s == 10).map(|(_, n)| *n).ok_or_else(|| bad("hair t10 map name"))?;
        let mut meshes = vec![];
        let mut facts = vec![];
        let mut mesh_gpu = |name: &str, raw28: &[u8], indices: &[u32], bones: &[u32]| {
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1121 player caster raw28"), contents: raw28, usage: wgpu::BufferUsages::VERTEX });
            let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1121 player caster indices"), contents: &indices.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>(), usage: wgpu::BufferUsages::INDEX });
            let palette = uniform(&format!("1121 player caster CB2 palette {name}"), &vec![0u8; PALETTE_BYTES]);
            (vb, ib, palette, bones.to_vec())
        };
        for m in body {
            let (vb, ib, palette, bones) = mesh_gpu(&m.name, &m.raw28, &m.indices, &m.palette);
            let vs = [vs_group(&bobj.bind_group_layouts, bvs.bindings(), &palette)?, None];
            let draws: Vec<CasterDraw> = m.groups.iter().map(|(first, count, double)| CasterDraw { first: *first, count: *count, pipeline: if *double { 1 } else { 0 }, ps: None }).collect();
            facts.push(json!({"mesh": m.name, "program": "body", "groups": m.groups.iter().map(|(f, c, d)| json!({"first": f, "count": c, "cull": if *d { "none (IsDoubleSided)" } else { "back" }})).collect::<Vec<_>>()}));
            meshes.push(CasterMeshGpu { render_layer: m.render_layer, vb, ib, palette, bones, vs, draws });
        }
        for m in hair {
            let (vb, ib, palette, bones) = mesh_gpu(&m.name, &m.raw28, &m.indices, &m.palette);
            let vs = [None, vs_group(&hobj.bind_group_layouts, hvs.bindings(), &palette)?];
            let mut draws = vec![];
            for g in &m.groups {
                let path = g.maps.get(albedo).ok_or_else(|| bad(format!("{}: hair {albedo}", m.name)))?;
                let mut e = vec![];
                for r in hfs.bindings() {
                    need(r.group == 1, "hair caster PS bindings in group 1")?;
                    let resource = match (r.binding, r.kind) {
                        (42, ps::BindingKind::Texture { .. }) => wgpu::BindingResource::TextureView(view(path)?),
                        (128, ps::BindingKind::Sampler { comparison: false }) => wgpu::BindingResource::Sampler(sampler),
                        (b, k) => return Err(bad(format!("unbound hair caster PS binding {b} {k:?}"))),
                    };
                    e.push(wgpu::BindGroupEntry { binding: r.binding, resource });
                }
                let ps = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1121 player caster hair PS"), layout: &hobj.bind_group_layouts[1], entries: &e });
                draws.push(CasterDraw { first: g.first_index, count: g.index_count, pipeline: 2, ps: Some(ps) });
            }
            facts.push(json!({"mesh": m.name, "program": "hair", "groups": m.groups.iter().map(|g| json!({"first": g.first_index, "count": g.index_count, "t10": g.maps.get(albedo), "cull": "none (Hair builder)"})).collect::<Vec<_>>()}));
            meshes.push(CasterMeshGpu { render_layer: u32::MAX, vb, ib, palette, bones, vs, draws });
        }
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("caster pipeline/bind validation: {e}")));
        }
        let list = |b: &[ps::ReceiptBinding]| -> Vec<Value> { b.iter().map(|r| json!({"group": r.group, "binding": r.binding, "kind": format!("{:?}", r.kind)})).collect() };
        let receipt = json!({
            "programs": programs.receipt,
            "slice": "0 (key light 0x2000); shadowMask 3 -> slice 0 only",
            "pipelines": summaries,
            "bindings": {"vs": list(bvs.bindings()), "body_ps": list(bfs.bindings()), "hair_ps": list(hfs.bindings())},
            "s0": s0_fact,
            "depth": format!("{depth:?}"),
            "meshes": facts,
            "cb3": "rows 21..24 and 29..32 = slice-0 clip (same operand in both clip slots, 8CF2B0 callsite); rows 5..8 zero",
            "unresolved": [
                "cb3 rows 5..8 (shadow state +0x40 light view): not produced by fit_slice; feeds o3 only, unread by both caster PS",
                "S270 (slice 1) dither programs not used: shadowMask 3 has no 0xc bit",
                "item optional slice +0x88 / PS b1: not declared by these PS",
                "previous palette rows (o1) are the previous staged pose; o1 unread"
            ],
        });
        let mut bound = Self { fresh_secondary: None, pipelines: pipelines.clone(), body_empty, meshes, cb0, cb3, _static: vec![draw_word], _sampler: sampler.clone(), previous: None, hidden: vec![], last_cb3: None, last_draws: None, receipt, last: Value::Null };
        if fresh_secondary {
            let secondary = secondary_shadow::Caster::bind(owner, root, &bound, hair, views)?;
            bound.receipt["rf6_fresh_secondary"] = secondary.receipt.clone();
            bound.fresh_secondary = Some(secondary);
        }
        Ok(bound)
    }
    /// Per-frame actor rows (bank root 0) and palettes of the current pose.
    pub fn stage(&mut self, queue: &wgpu::Queue, bank: &[u8], skin: &[[f32; 16]]) -> Result<()> {
        self.stage_via(&mut crate::upload::Queued(queue), bank, skin)
    }
    /// [`Self::stage`] into any write sink (the player stage's belt).
    pub fn stage_via(&mut self, queue: &mut dyn crate::upload::Write, bank: &[u8], skin: &[[f32; 16]]) -> Result<()> {
        need(bank.len() == crate::map_terrain::BANK_BYTES, "whole28 bank")?;
        queue.write(&self.cb0, 0, &bank[..1536]);
        let previous = self.previous.take().unwrap_or_else(|| skin.to_vec());
        // The used palette entries of both poses only (hitch crowd cut 9's
        // writes); the entries past the mesh palette keep the zeros the buffer was created with, so the buffer bytes
        // equal the full palette_bytes write. The fresh RF6 diagnostic keeps the full write (it hashes it).
        if self.fresh_secondary.is_none() && crate::map_actor::palette_rows() {
            let mut rows = Vec::new();
            for m in &self.meshes {
                if m.bones.is_empty() {
                    continue;
                }
                crate::map_hair::palette_rows(skin, &m.bones, &mut rows)?;
                queue.write(&m.palette, 0, &rows);
                crate::map_hair::palette_rows(&previous, &m.bones, &mut rows)?;
                queue.write(&m.palette, (crate::map_hair::PREVIOUS_ENTRY * 48) as u64, &rows);
            }
            let mut previous = previous;
            previous.clear();
            previous.extend_from_slice(skin);
            self.previous = Some(previous);
            return Ok(());
        }
        let mut palette_receipts = vec![];
        let need_receipts = self.fresh_secondary.is_some() && rf6_trace_receipts_needed();
        if shadow_record_fast_on() {
            let mut buf = [0u8; crate::map_hair::PALETTE_BYTES];
            for (index, m) in self.meshes.iter().enumerate() {
                crate::map_hair::palette_bytes_into(skin, &m.bones, &previous, &mut buf)?;
                if need_receipts {
                    palette_receipts.push(json!({"mesh":index,"bones":m.bones,"uploaded_bytes":buf.len(),"sha256":d2r_shader_iridia::sha256(&buf)}));
                }
                crate::map_hair::write_palette(queue, &m.palette, m.bones.len(), &buf);
            }
        } else {
            for (index, m) in self.meshes.iter().enumerate() {
                let bytes = palette_bytes(skin, &m.bones, &previous)?;
                if need_receipts {
                    palette_receipts.push(json!({"mesh":index,"bones":m.bones,"uploaded_bytes":bytes.len(),"sha256":d2r_shader_iridia::sha256(&bytes)}));
                }
                crate::map_hair::write_palette(queue, &m.palette, m.bones.len(), &bytes);
            }
        }
        self.previous = Some(skin.to_vec());
        if let Some(fresh) = self.fresh_secondary.as_mut() { fresh.stage(bank, palette_receipts); }
        Ok(())
    }
    /// Writes the slice-0 clip rows and records every caster draw into the open slice-0 pass.
    /// The pass pipeline is reset to `restore` afterwards (the host's caster pipeline).
    pub fn record(&mut self, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>, clip: &crate::map_shadows::M4, restore: &wgpu::RenderPipeline) -> usize {
        self.record_layers(queue, pass, clip, restore, None)
    }

    pub fn record_layers(&mut self, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>, clip: &crate::map_shadows::M4, restore: &wgpu::RenderPipeline, layers: Option<u32>) -> usize {
        if self.fresh_secondary.is_some() { return 0; }
        let fast = shadow_record_fast_on();
        let mut cb = [0u8; 1536];
        for row in [21usize, 29] {
            for (i, v) in clip.iter().enumerate() {
                cb[row * 16 + i * 4..row * 16 + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        if !(fast && self.last_cb3.as_ref() == Some(&cb)) {
            queue.write_buffer(&self.cb3, 0, &cb);
            if fast {
                self.last_cb3 = Some(cb);
            }
        }
        let mut n = 0;
        let mut bound = usize::MAX;
        for (index, m) in self.meshes.iter().enumerate() {
            if layers.is_some_and(|mask| m.render_layer & mask == 0) { continue; }
            if self.hidden.get(index).copied().unwrap_or(false) { continue; }
            pass.set_vertex_buffer(0, m.vb.slice(..));
            pass.set_index_buffer(m.ib.slice(..), wgpu::IndexFormat::Uint32);
            for d in &m.draws {
                if d.pipeline != bound {
                    bound = d.pipeline;
                    pass.set_pipeline(&self.pipelines[bound]);
                }
                let vs = if bound == 2 { &m.vs[1] } else { &m.vs[0] };
                if let Some(g) = vs {
                    pass.set_bind_group(0, g, &[]);
                }
                if let Some(g) = &d.ps {
                    pass.set_bind_group(1, g, &[]);
                } else {
                    for (i, g) in self.body_empty.iter().enumerate() {
                        pass.set_bind_group(1 + i as u32, g, &[]);
                    }
                }
                pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
                n += 1;
            }
        }
        pass.set_pipeline(restore);
        if !(fast && self.last_draws == Some(n)) {
            self.last = json!({"draws": n});
            self.last_draws = Some(n);
        }
        n
    }

    pub fn fresh_secondary_frame(&mut self, device: &wgpu::Device, targets: &crate::map_shadows::ShadowTargets,
        frame: u64, focus: [f32;3], view: &crate::map_shadows::M4, projection: &crate::map_shadows::M4, enabled: bool,
    ) -> Result<Option<secondary_shadow::Frame>> {
        self.fresh_secondary.as_mut().map(|s| s.frame(device, targets, frame, focus, view, projection, enabled)).transpose()
    }

    pub fn fresh_secondary_generation(&self) -> Option<u64> {
        self.fresh_secondary.as_ref().map(|s| s.generation())
    }

    pub fn fresh_secondary_resync_after_stage(&mut self, device: &wgpu::Device, targets: &crate::map_shadows::ShadowTargets,
        frame: u64, focus: [f32;3], view: &crate::map_shadows::M4, projection: &crate::map_shadows::M4, enabled: bool,
    ) -> Result<Option<secondary_shadow::Frame>> {
        self.fresh_secondary.as_mut().map(|s| s.resync_after_stage(device, targets, frame, focus, view, projection, enabled)).transpose()
    }

    pub fn record_fresh_secondary(&mut self, queue:&wgpu::Queue, pass:&mut wgpu::RenderPass<'_>,
        frame:&secondary_shadow::Frame, restore:&wgpu::RenderPipeline,
    ) -> Result<usize> {
        let s=self.fresh_secondary.as_mut().ok_or_else(||bad("RF6 fresh secondary not initialized"))?;
        let (draws, last) = s.record_fast(queue,pass,&self.meshes,&self.hidden,&self.cb3,frame,restore)?;
        if let Some(v) = last {
            self.last = v;
        }
        Ok(draws)
    }
    pub fn fresh_secondary_inputs(&self) -> Option<Value> {
        self.fresh_secondary.as_ref().map(|s|s.current_inputs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Sorceress body caster geometry and original body and hair shaders, without a GPU.
    #[test]
    #[ignore = "requires installed game files (D2R_GAME_FILES) and shader translation"]
    #[cfg(feature = "map-shadow")]
    fn player_caster_cpu() {
        use crate::map_actor::{ActorSet, SORCERESS_ENTITY};
        use crate::precise_stage as ps;
        let files = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
        let set = ActorSet::load(&mut src, SORCERESS_ENTITY, "lit", &["hth_neutral"], 0).unwrap();
        println!("caster meshes {:?}", set.casters.iter().map(|m| (&m.name, &m.groups)).collect::<Vec<_>>());
        println!("caster withheld {}", serde_json::to_string(&set.caster_withheld).unwrap());
        assert!(!set.casters.is_empty(), "body caster meshes");
        assert!(set.caster_withheld.is_empty(), "every drawn mesh has raw28 caster input");
        let mut limits = wgpu::Limits::default();
        limits.max_bind_groups = 4;
        limits.max_bindings_per_bind_group = 1000;
        limits.max_uniform_buffer_binding_size = 65536;
        limits.max_storage_buffer_binding_size = 1 << 27;
        let shaders = crate::map_hair::HairShaders::read(&mut src).unwrap();
        let p = CasterPrograms::prepare(&shaders, &limits).unwrap();
        println!("programs {}", p.receipt);
        for (n, g) in [("body", &p.body), ("hair", &p.hair)] {
            for (st, s) in [("vs", &g.vertex), ("ps", &g.fragment)] {
                let sp = ps::StagePayload::from_shader_payload(s.payload()).unwrap();
                println!("{n} {st} precise {} bindings {:?}", matches!(sp, ps::StagePayload::Precise(_)), sp.bindings());
            }
        }
        let vs = ps::StagePayload::from_shader_payload(p.body.vertex.payload()).unwrap();
        let regs: Vec<u32> = vs.bindings().iter().map(|b| b.binding).collect();
        assert!(regs.contains(&0) && regs.contains(&2) && regs.contains(&3), "VS4 reads CB0, CB2 palette, CB3");
    }

    #[test]
    fn shadow_record_fast_gate() {
        assert_eq!(SHADOW_RECORD_FAST_ENV, "D2R_SHADOW_RECORD_FAST");
        assert!(shadow_record_fast_on());
    }
}
