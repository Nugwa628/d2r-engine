//! water_materials (B3): the original water pass (pass key 0x400000) for the generated map.
//!
//! Programs: the original `vs_water_v` / `ps_water_p` (installed `data/hd/shaders`, through
//! Iridia controlled preparation with the generic `original-water0-v1` source projection: no
//! captured Water649 seal) and the three original fluid compute programs
//! (`cs_fluid_sim_{update,cull,accumulate}_c`) that produce the VS t11 field.
//!
//! Inputs, by grade:
//! * geometry, WaterMaterial words and map paths: the placed original `.model` files
//!   (`d2r_map` `window_packets::water_materials`), STATIC;
//! * t10..t13: the original map textures (flow = `WaterFlowTexture` or the installed
//!   `default_water.texture`), STATIC;
//! * frame/camera/light roots: the same canonical bank setter as Standard actors over the
//!   donor window's bank (`map_actor` donor rule), HOST POLICY (as Standard actors);
//! * t38: the original linearized depth (`ps_linearize_depth` output of the PPR chain,
//!   the common t38 slot the PPR shaders read too), t43: one copy per frame of the current
//!   opaque HDR scene colour, STATIC slot meaning;
//! * fluid field t11: HYPOTHESIS, the retained Fluid14 fixture (CB7 four-one + fill55, CB10
//!   time0, fill55 records/masks): a captured fixture, not native defaults (console line);
//! * CB4 (material) beyond the first 27 words (row 6.w, rows 7/8): UNRESOLVED, zero;
//! * depth test GREATER with write: STATIC, the original row default ([`depth_writes`]);
//! * blend off (the PS mixes the t43 scene colour itself), cull none, draw order inside
//!   0x400000: UNRESOLVED host choices, named in the receipt.
//!
//! Memory: CPU geometry/texture bytes are dropped after upload; textures and programs are
//! shared by every placement; per placement only bind groups and one staged bank per frame.
//! Glass can join as another technique of the same pass (see [`Technique`]).
use crate::forward_view as fv;
use crate::map_actor::{TERRAIN_DONOR, TerrainWindows, actor_source_bank, donor_inputs, upload_textures};
use crate::map_environment::{OriginalSampler, wgpu_sampler};
use crate::map_standard::{RAW20, StandardPipeline, StandardWindow, standard_guards, steady_state_root16};
use crate::map_terrain::{BANK_BYTES, BankRing, HOST_DEPTH};
use crate::map_viewer::M4;
use crate::{Error, Result, need};
use d2r_map::generation::window_packets::water_materials as w;
use d2r_shader_iridia::{self as shader, caller_projection::*, resource_contract as rc, stage_link::*};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use wgpu::util::DeviceExt;

const DISPLACEMENT_WORD: usize = 12;

fn bad(e: impl ToString) -> Error {
    Error::Invalid(format!("water: {}", e.to_string()))
}
pub mod waterbank;
type Read<'a> = dyn FnMut(&str) -> Result<Vec<u8>> + 'a;

/// The depth state of the
/// WaterMaterial row. STATIC: the original water builder
/// inserts its pass-0x400000 row through the row-container insert, which initialises a fresh row with the default
/// state (depth bytes 01 01 04 00 = test on, write on, GREATER, the decoding of "Material row contract968 r973"), and
/// the builder never writes the row's depth field; the Lava row (same pass) stores the same bytes explicitly. The
/// earlier host choice (test without write) let the opaque ground under the water reach the later passes: in
/// Kurast Docks the river bed and the bridge piles below the surface lie past the gameplay linear-depth far end
/// (1060) near the top of the screen, and the atmosphere apply drew them with its sky branch (flat grey sheets that
/// move with the hero). `D2R_WATER_DEPTH=legacy` restores the old state (no write, the host compare).
pub fn depth_writes() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_WATER_DEPTH").map_or(true, |v| v.trim() != "legacy"))
}

/// Forward techniques of pass 0x400000 this pass draws (Glass: later, parts).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Technique {
    Water,
}

// ------------------------------------------------------------------ sources

/// The original program of `identity` from its installed resource: the pinned slice when the
/// resource is the pinned one; otherwise (`D2R_VERSION_TOLERANT=1`) the pinned program found in
/// the installed resource, else the installed program at the pinned offset (both warn). The
/// returned flag is false for a non-pinned resource.
fn original_source(read: &mut Read<'_>, id: shader::SourceIdentity) -> Result<(shader::SourceShader, bool)> {
    let resource = read(&id.path)?;
    // the resource is hashed once here; `extract_original_from` runs the
    // checks of `extract_original` with that digest instead of hashing the bytes a second time.
    if resource.len() as u64 == id.resource_bytes {
        let resource_sha256 = shader::sha256(&resource);
        if resource_sha256 == id.resource_sha256 {
            let s = shader::shader_payload::source_cache::extract_original_from(&id, &resource, &resource_sha256).map_err(bad)?;
            return Ok((s, true));
        }
    }
    let code = d2r_shader::compiler::tolerant_dxbc(&id.path, &resource, id.offset as usize, id.byte_count as usize, &id.dxbc_sha256)
        .ok_or_else(|| bad(format!("{}: installed resource differs from the pinned one (set D2R_VERSION_TOLERANT=1 to search it)", id.path)))?
        .to_vec();
    let sha = shader::sha256(&code);
    let tolerant = shader::SourceIdentity { path: id.path.clone(), resource_sha256: sha.clone(), resource_bytes: code.len() as u64, offset: 0, byte_count: code.len() as u64, dxbc_sha256: sha, stage: id.stage };
    let s = shader::shader_payload::source_cache::extract_original_from(&tolerant, &code, &tolerant.resource_sha256).map_err(bad)?;
    Ok((s, false))
}
fn graphics_identity(stage: d2r_shader::compiler::Stage) -> shader::SourceIdentity {
    let p = d2r_shader::water::profile(stage);
    shader::SourceIdentity {
        path: p.path,
        resource_sha256: p.resource_sha256,
        resource_bytes: p.resource_bytes as u64,
        offset: p.offset as u64,
        byte_count: p.byte_count as u64,
        dxbc_sha256: p.dxbc_sha256,
        stage: if stage == d2r_shader::compiler::Stage::Vertex { shader::Stage::Vertex } else { shader::Stage::Fragment },
    }
}
fn fluid_identity(stage: d2r_shader::fluid::FluidStage) -> shader::SourceIdentity {
    let p = d2r_shader::fluid::profile(stage);
    shader::SourceIdentity {
        path: p.path,
        resource_sha256: p.resource_sha256,
        resource_bytes: p.resource_bytes as u64,
        offset: p.offset as u64,
        byte_count: p.byte_count as u64,
        dxbc_sha256: p.dxbc_sha256,
        stage: shader::Stage::Compute,
    }
}

// ---------------------------------------------------------------- contracts

/// Host namespace: CB r, SRV 32 + r, sampler 96 + r, UAV 80 + r (compute only); draw word 127.
fn binding(class: rc::RegisterClass, register: u32) -> u32 {
    match class {
        rc::RegisterClass::ConstantBuffer => register,
        rc::RegisterClass::ShaderResource => 32 + register,
        rc::RegisterClass::Sampler => 96 + register,
        rc::RegisterClass::UnorderedAccess => 80 + register,
    }
}
fn row(class: rc::RegisterClass, register: u32, group: u32, resource: rc::ResourceContractKind) -> rc::ResourceContract {
    rc::ResourceContract { class, register, space: 0, count: 1, group, binding: binding(class, register), resource }
}
fn texture(dimension: &str, arrayed: bool) -> rc::ResourceContractKind {
    rc::ResourceContractKind::Texture { dimension: dimension.into(), arrayed, multisampled: false, sample: "float".into() }
}
/// Frame-target images of the PS (t38 linear depth, t43 scene colour): their own group, so the
/// per-placement groups never change when the targets do.
pub const FRAME_IMAGES: [u32; 2] = [38, 43];
const FRAME_GROUP: u32 = 2;
/// The physical caller descriptors of the original water pair (the declarations
/// `water_policy::check_contract` pins: every CBV 1536 B, t8 19 x 16 B).
fn caller(vertex: bool) -> rc::CallerContract {
    use rc::RegisterClass::*;
    use rc::ResourceContractKind as K;
    let mut r = vec![];
    if vertex {
        for b in [0, 3, 4, 10] {
            r.push(row(ConstantBuffer, b, 0, K::ConstantBuffer { bound_bytes: 1536 }));
        }
        for t in [10, 11] {
            r.push(row(ShaderResource, t, 0, texture("d2", false)));
        }
        for s in [0, 3] {
            r.push(row(Sampler, s, 0, K::Sampler { comparison: false }));
        }
    } else {
        for b in [0, 1, 2, 3, 4, 6, 10] {
            r.push(row(ConstantBuffer, b, 1, K::ConstantBuffer { bound_bytes: 1536 }));
        }
        for (s, stride) in [(4u32, 4u32), (5, 1024)] {
            r.push(row(
                ShaderResource,
                s,
                1,
                K::StructuredBuffer { stride_bytes: stride, view: rc::BufferView { source_first_element: 0, source_num_elements: 1, source_stride_bytes: stride as u64, source_resource_bytes: stride as u64 } },
            ));
        }
        r.push(row(
            ShaderResource,
            8,
            1,
            K::TypedBuffer { format: "R32G32B32A32_FLOAT".into(), view: rc::BufferView { source_first_element: 0, source_num_elements: 19, source_stride_bytes: 16, source_resource_bytes: 304 } },
        ));
        for t in [10, 11, 12, 13, 33, 34, 37, 38, 39, 40, 43, 44, 45, 46, 47, 48] {
            let dim = match t {
                33 | 34 => "cube",
                45..=48 => "d3",
                _ => "d2",
            };
            let group = if FRAME_IMAGES.contains(&t) { FRAME_GROUP } else { 1 };
            r.push(row(ShaderResource, t, group, texture(dim, matches!(t, 39 | 40))));
        }
        for s in [0, 1, 3, 4, 6, 7] {
            r.push(row(Sampler, s, 1, K::Sampler { comparison: s >= 6 }));
        }
    }
    rc::CallerContract { revision: rc::RESOURCE_REVISION.into(), resources: r }
}
/// The original NULL descriptor set of `original-water0-v1` (t33, t39/t40, t44..t48).
fn capability() -> Result<CallerCapability> {
    let ps = graphics_identity(d2r_shader::compiler::Stage::Fragment);
    let fixtures = d2r_shader::water::NULL_SLOTS
        .iter()
        .map(|&s| NullImageFixture {
            profile: d2r_shader::water::PROFILE_ID.into(),
            original_dxbc_sha256: ps.dxbc_sha256.clone(),
            group: 1,
            binding: 32 + s,
            original_register: format!("ps:t{s}"),
            api: "D3D12-descriptor-table-null-SRV".into(),
            resource_is_null: true,
            dimension: match s {
                33 => "TextureCube",
                39 | 40 => "Texture2DArray",
                45..=48 => "Texture3D",
                _ => "Texture2D",
            }
            .into(),
            format: "R32G32B32A32_FLOAT".into(),
            array_layers: if matches!(s, 39 | 40) { 1 } else { 0 },
            mip_levels: 1,
            first_array_slice: 0,
            most_detailed_mip: 0,
            shader_component_mapping: 5768,
            plane_slice: 0,
            resource_min_lod_clamp_bits: 0,
            accepted_host_provenance_sha256: d2r_shader::water::HOST_PROVENANCE.into(),
            rule_revision: d2r_shader::water::INPUT_REVISION.into(),
        })
        .collect();
    CallerCapability::seal(d2r_shader::water::PROFILE_ID, fixtures, None).map_err(bad)
}
pub(crate) fn target(l: &wgpu::Limits, compute: bool) -> shader::TargetContract { // Pub(crate) (lava pass)
    shader::TargetContract {
        revision: "d2r-iridia50-target-v1".into(),
        backend: "dx12".into(),
        max_bind_groups: l.max_bind_groups,
        max_bindings_per_bind_group: l.max_bindings_per_bind_group,
        max_uniform_buffer_binding_size: l.max_uniform_buffer_binding_size as u64,
        max_storage_buffer_binding_size: l.max_storage_buffer_binding_size as u64,
        compute: compute.then(|| shader::ComputeLimits {
            max_invocations_per_workgroup: l.max_compute_invocations_per_workgroup,
            max_workgroup_size: [l.max_compute_workgroup_size_x, l.max_compute_workgroup_size_y, l.max_compute_workgroup_size_z],
            max_workgroup_storage_size: l.max_compute_workgroup_storage_size as u64,
        }),
    }
}
/// Fluid buffer views of the retained component domain (u0 records, u1 masks; 256 B guard tails).
const RECORD_BYTES: u64 = 16384;
const MASK_BYTES: u64 = 65536;
const GUARD_BYTES: u64 = 256;
const FIELD: u32 = 256;
/// One declared fluid compute resource.
#[derive(Clone, Debug)]
struct FluidDecl {
    class: rc::RegisterClass,
    register: u32,
    binding: u32,
    /// "read" / "write" / "read_write" (UAVs).
    access: String,
    image: bool,
    cb_bytes: u64,
}
/// Caller contract from the program's own source inventory (every declaration bound).
fn fluid_contract(s: &shader::SourceShader) -> Result<(rc::CallerContract, Vec<FluidDecl>)> {
    let inv = shader::inspect_source(s).map_err(bad)?;
    let mut resources = vec![];
    let mut decls = vec![];
    for r in inv.interface["resources"].as_array().ok_or_else(|| bad("fluid resource inventory"))? {
        let reg = &r["provenance"]["d3d"];
        let register = reg["register"].as_u64().ok_or_else(|| bad("fluid register"))? as u32;
        need(reg["space"] == 0 && r["count"] == 1, "fluid resource space/array")?;
        let k = &r["kind"];
        let (class, resource, decl) = match reg["class"].as_str().unwrap_or("") {
            "constant_buffer" => {
                let size = k["constant_buffer"]["layout"]["size"].as_u64().ok_or_else(|| bad("fluid CB size"))?;
                need(size <= 256, "fluid CB within the 256 B fixture buffer")?;
                let c = rc::RegisterClass::ConstantBuffer;
                (c, rc::ResourceContractKind::ConstantBuffer { bound_bytes: size as u32 }, FluidDecl { class: c, register, binding: binding(c, register), access: String::new(), image: false, cb_bytes: size })
            }
            "unordered_access" => {
                let c = rc::RegisterClass::UnorderedAccess;
                let access = k["storage"]["access"].as_str().ok_or_else(|| bad(format!("fluid UAV access {k}")))?.to_owned();
                let t = &k["storage"]["target"];
                if t["image"].is_object() {
                    need(t["image"]["dim"] == "d2" && t["image"]["arrayed"] != true, "fluid field is a 2D image")?;
                    (
                        c,
                        rc::ResourceContractKind::StorageImage { dimension: "d2".into(), arrayed: false, access: access.clone(), format: "Rgba32Float".into() },
                        FluidDecl { class: c, register, binding: binding(c, register), access, image: true, cb_bytes: 0 },
                    )
                } else {
                    let stride = t["buffer"]["structured"]["stride"].as_u64().ok_or_else(|| bad(format!("fluid UAV shape {k}")))?;
                    let bytes = match register {
                        0 => RECORD_BYTES,
                        1 => MASK_BYTES,
                        r => return Err(bad(format!("fluid buffer u{r} outside the retained domain"))),
                    };
                    need(stride > 0 && bytes % stride == 0, "fluid view stride")?;
                    let view = rc::BufferView { source_first_element: 0, source_num_elements: bytes / stride, source_stride_bytes: stride, source_resource_bytes: bytes };
                    (
                        c,
                        rc::ResourceContractKind::StorageBuffer { access: access.clone(), stride_bytes: stride as u32, view },
                        FluidDecl { class: c, register, binding: binding(c, register), access, image: false, cb_bytes: 0 },
                    )
                }
            }
            other => return Err(bad(format!("fluid resource class {other} not in the retained domain"))),
        };
        resources.push(rc::ResourceContract { class, register, space: 0, count: 1, group: 0, binding: decl.binding, resource });
        decls.push(decl);
    }
    Ok((rc::CallerContract { revision: rc::RESOURCE_REVISION.into(), resources }, decls))
}

// ----------------------------------------------------------------- programs

/// Prepared original programs (once, shared by every water placement).
pub struct WaterPrograms {
    pub pair: Arc<shader::PreparedGraphics>,
    fluid: Vec<(shader::PreparedShader, Vec<FluidDecl>)>,
    /// Bank rows `(root, row)` the original VS/PS read (DXBC token walk, `bank_template::constant_reads`):
    /// VS b0/b3/b10 -> roots 0/3/10, PS b0/b1/b2/b3/b6/b10 -> roots 14/15/16/17/20/24; relative
    /// reads count their whole declared register. b4 (material) is per draw and not listed.
    pub bank_reads: Vec<(usize, usize)>,
    pub receipt: Value,
}
/// Bank rows read by one original program of `stage` (0 VS, 1 PS) over the bank registers.
pub(crate) fn bank_reads(dxbc: &[u8], stage: usize, registers: &[u32]) -> Result<std::collections::BTreeSet<(usize, usize)>> {
    let r = d2r_map::bank_template::constant_reads(dxbc).map_err(|e| bad(format!("constant reads: {e:?}")))?;
    let mut out = std::collections::BTreeSet::new();
    for &(cb, row) in &r.rows {
        if registers.contains(&cb) {
            out.insert((d2r_map::bank_template::block(stage, cb as usize), row as usize));
        }
    }
    for &(cb, _) in &r.relative {
        if registers.contains(&cb) {
            for row in 0..r.declared.get(&cb).copied().unwrap_or(0).min(96) {
                out.insert((d2r_map::bank_template::block(stage, cb as usize), row as usize));
            }
        }
    }
    Ok(out)
}
impl WaterPrograms {
    /// `read(path)`: installed original resource bytes (GameFiles or an extracted root).
    pub fn prepare(read: &mut Read<'_>, limits: &wgpu::Limits) -> Result<Self> {
        let t0 = std::time::Instant::now();
        let (vs, vs_exact) = original_source(read, graphics_identity(d2r_shader::compiler::Stage::Vertex))?;
        let (ps, ps_exact) = original_source(read, graphics_identity(d2r_shader::compiler::Stage::Fragment))?;
        let profile = d2r_shader::water::PROFILE_ID;
        let cap = capability()?;
        let (vc, pc_initial) = (caller(true), caller(false));
        let pc = shader::projected_caller_contract(&ps, &pc_initial, &cap).map_err(bad)?;
        let draw = DrawContract { revision: DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 };
        let pair = shader::prepare_controlled_graphics(profile, &vs, &ps, &vc, &pc, &draw, &target(limits, false), Some(&cap)).map_err(bad)?;
        pair.validate_for_profile(profile, vs.identity(), ps.identity()).map_err(bad)?;
        pair.validate_artifact().map_err(bad)?;
        let mut fluid = vec![];
        let mut fluid_rows = vec![];
        for stage in d2r_shader::fluid::FluidStage::ALL {
            let id = fluid_identity(stage);
            let (src, exact) = original_source(read, id.clone())?;
            let (contract, decls) = fluid_contract(&src)?;
            let p = shader::prepare_controlled_compute(&format!("water-{}", d2r_shader::fluid::profile(stage).identity), &src, &contract, &target(limits, true)).map_err(bad)?;
            p.validate_artifact().map_err(bad)?;
            fluid_rows.push(json!({"stage": format!("{stage:?}"), "path": id.path, "dxbc_sha256": id.dxbc_sha256, "pinned_resource": exact,
                "payload": p.payload().kind(), "payload_sha256": p.payload().bytes_sha256(),
                "bindings": decls.iter().map(|d| format!("{:?}{} -> 0/{} {}", d.class, d.register, d.binding, d.access)).collect::<Vec<_>>()}));
            fluid.push((p, decls));
        }
        let mut reads = bank_reads(vs.bytes(), 0, &[0, 3, 10])?;
        reads.extend(bank_reads(ps.bytes(), 1, &[0, 1, 2, 3, 6, 10])?);
        let bank_reads: Vec<(usize, usize)> = reads.into_iter().collect();
        let kinds = |p: &shader::PreparedShader| json!({"payload": p.payload().kind(), "payload_sha256": p.payload().bytes_sha256()});
        let receipt = json!({
            "profile": profile, "vertex": {"path": vs.identity().path, "dxbc_sha256": vs.identity().dxbc_sha256, "pinned_resource": vs_exact},
            "fragment": {"path": ps.identity().path, "dxbc_sha256": ps.identity().dxbc_sha256, "pinned_resource": ps_exact},
            "projection": "generic original-water0-v1 NULL set t33 t39 t40 t44..t48 (no captured Water649 seal)",
            "pair": [kinds(&pair.vertex), kinds(&pair.fragment)], "fluid": fluid_rows,
            "prepare_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Self { pair: Arc::new(pair), fluid, bank_reads, receipt })
    }
    /// The used bindings / locations of the final modules (CPU: naga reflection only).
    pub fn interfaces(&self) -> Result<Value> {
        let row = |r: &Reflected| json!({"entry": r.entry, "locations": r.locations,
            "bindings": r.bindings.iter().map(|b| format!("{}/{} {:?}", b.group, b.binding, b.kind)).collect::<Vec<_>>()});
        let vs = reflect(&self.pair.vertex, naga::ShaderStage::Vertex)?;
        let ps = reflect(&self.pair.fragment, naga::ShaderStage::Fragment)?;
        let mut fluid = vec![];
        for (p, _) in &self.fluid {
            fluid.push(row(&reflect(p, naga::ShaderStage::Compute)?));
        }
        Ok(json!({"vertex": row(&vs), "fragment": row(&ps), "fluid": fluid}))
    }
}

// --------------------------------------------------------------- reflection

// Kind / Refl / Reflected / reflect / layout_entry / sampler_desc pub(crate) (the lava pass reuses them).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Kind {
    Uniform(u64),
    Storage { read_only: bool, min: u64 },
    Texture { dim: wgpu::TextureViewDimension, sample: wgpu::TextureSampleType },
    StorageTexture { dim: wgpu::TextureViewDimension, format: wgpu::TextureFormat, access: wgpu::StorageTextureAccess },
    Sampler { comparison: bool },
}
#[derive(Clone, Debug)]
pub(crate) struct Refl {
    pub(crate) group: u32,
    pub(crate) binding: u32,
    pub(crate) kind: Kind,
}
pub(crate) struct Reflected {
    pub(crate) entry: String,
    pub(crate) bindings: Vec<Refl>,
    /// VS input / PS output locations.
    pub(crate) locations: Vec<u32>,
}
fn type_size(layouter: &naga::proc::Layouter, module: &naga::Module, ty: naga::Handle<naga::Type>) -> u64 {
    match &module.types[ty].inner {
        naga::TypeInner::Array { size: naga::ArraySize::Dynamic, stride, .. } => *stride as u64,
        naga::TypeInner::Struct { members, span } => {
            if let Some(last) = members.last() {
                if let naga::TypeInner::Array { size: naga::ArraySize::Dynamic, stride, .. } = module.types[last.ty].inner {
                    return last.offset as u64 + stride as u64;
                }
            }
            *span as u64
        }
        _ => layouter[ty].size as u64,
    }
}
fn storage_format(f: naga::StorageFormat) -> Result<wgpu::TextureFormat> {
    match f {
        naga::StorageFormat::Rgba32Float => Ok(wgpu::TextureFormat::Rgba32Float),
        other => Err(bad(format!("storage image format {other:?} outside the fluid domain"))),
    }
}
/// The final module of `p` and the bindings / locations its entry point actually uses.
pub(crate) fn reflect(p: &shader::PreparedShader, stage: naga::ShaderStage) -> Result<Reflected> {
    let module = p.payload().module().map_err(bad)?;
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .map_err(|e| bad(format!("naga validation: {e:?}")))?;
    need(module.entry_points.len() == 1 && module.entry_points[0].stage == stage, "single final entry point of the expected stage")?;
    let ep = &module.entry_points[0];
    let uses = info.get_entry_point(0);
    let mut layouter = naga::proc::Layouter::default();
    layouter.update(module.to_ctx()).map_err(|e| bad(format!("layout: {e:?}")))?;
    let mut bindings = vec![];
    for (h, g) in module.global_variables.iter() {
        let Some(rb) = &g.binding else { continue };
        if uses[h].is_empty() {
            continue;
        }
        let dim = |d: naga::ImageDimension, arrayed: bool| match (d, arrayed) {
            (naga::ImageDimension::D1, _) => wgpu::TextureViewDimension::D1,
            (naga::ImageDimension::D2, false) => wgpu::TextureViewDimension::D2,
            (naga::ImageDimension::D2, true) => wgpu::TextureViewDimension::D2Array,
            (naga::ImageDimension::D3, _) => wgpu::TextureViewDimension::D3,
            (naga::ImageDimension::Cube, false) => wgpu::TextureViewDimension::Cube,
            (naga::ImageDimension::Cube, true) => wgpu::TextureViewDimension::CubeArray,
        };
        let kind = match g.space {
            naga::AddressSpace::Uniform => Kind::Uniform(type_size(&layouter, &module, g.ty)),
            naga::AddressSpace::Storage { access } => Kind::Storage { read_only: !access.contains(naga::StorageAccess::STORE), min: type_size(&layouter, &module, g.ty) },
            naga::AddressSpace::Handle => match &module.types[g.ty].inner {
                naga::TypeInner::Image { dim: d, arrayed, class } => match class {
                    naga::ImageClass::Sampled { kind: naga::ScalarKind::Float, multi: false } => Kind::Texture { dim: dim(*d, *arrayed), sample: wgpu::TextureSampleType::Float { filterable: true } },
                    naga::ImageClass::Depth { multi: false } => Kind::Texture { dim: dim(*d, *arrayed), sample: wgpu::TextureSampleType::Depth },
                    naga::ImageClass::Storage { format, access } => Kind::StorageTexture {
                        dim: dim(*d, *arrayed),
                        format: storage_format(*format)?,
                        access: if access.contains(naga::StorageAccess::LOAD) { wgpu::StorageTextureAccess::ReadWrite } else { wgpu::StorageTextureAccess::WriteOnly },
                    },
                    other => return Err(bad(format!("used image class {other:?} at {}/{}", rb.group, rb.binding))),
                },
                naga::TypeInner::Sampler { comparison } => Kind::Sampler { comparison: *comparison },
                other => return Err(bad(format!("used handle {other:?} at {}/{}", rb.group, rb.binding))),
            },
            _ => return Err(bad("used global in an unadmitted address space")),
        };
        bindings.push(Refl { group: rb.group, binding: rb.binding, kind });
    }
    bindings.sort_by_key(|r| (r.group, r.binding));
    let mut locations = vec![];
    let mut push = |b: &Option<naga::Binding>| {
        if let Some(naga::Binding::Location { location, .. }) = b {
            locations.push(*location);
        }
    };
    if stage == naga::ShaderStage::Vertex {
        for a in &ep.function.arguments {
            push(&a.binding);
            if let naga::TypeInner::Struct { members, .. } = &module.types[a.ty].inner {
                members.iter().for_each(|m| push(&m.binding));
            }
        }
    } else if let Some(r) = &ep.function.result {
        push(&r.binding);
        if let naga::TypeInner::Struct { members, .. } = &module.types[r.ty].inner {
            members.iter().for_each(|m| push(&m.binding));
        }
    }
    locations.sort();
    Ok(Reflected { entry: ep.name.clone(), bindings, locations })
}
/// Dynamic bank roots: VS CB0/3/10 (roots 0/3/10), PS CB0/1/3/10 (roots 14/15/17/24).
pub(crate) fn dynamic(group: u32, binding: u32) -> bool { // Pub(crate)
    group == 0 && matches!(binding, 0 | 3 | 10) || group == 1 && matches!(binding, 0 | 1 | 3 | 10)
}
pub(crate) fn layout_entry(r: &Refl, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    let ty = match &r.kind {
        Kind::Uniform(size) => wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: dynamic(r.group, r.binding), min_binding_size: wgpu::BufferSize::new(*size) },
        Kind::Storage { read_only, min } => wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: *read_only }, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(*min) },
        Kind::Texture { dim, sample } => wgpu::BindingType::Texture { sample_type: *sample, view_dimension: *dim, multisampled: false },
        Kind::StorageTexture { dim, format, access } => wgpu::BindingType::StorageTexture { access: *access, format: *format, view_dimension: *dim },
        Kind::Sampler { comparison } => wgpu::BindingType::Sampler(if *comparison { wgpu::SamplerBindingType::Comparison } else { wgpu::SamplerBindingType::Filtering }),
    };
    wgpu::BindGroupLayoutEntry { binding: r.binding, visibility: vis, ty, count: None }
}

// ------------------------------------------------------------------ samplers

/// wgpu descriptor of an original D3D12 sampler; comparison filters (0x80 bit) with the
/// D3D12 comparison function (1 NEVER .. 8 ALWAYS). Non-comparison: [`wgpu_sampler`].
pub(crate) fn sampler_desc(s: &OriginalSampler) -> Result<wgpu::SamplerDescriptor<'static>> {
    if s.filter & 0x80 == 0 {
        return wgpu_sampler(s);
    }
    let base = s.filter & 0x7f;
    let (lin, mip, aniso) = match base {
        0x55 => (true, true, s.max_anisotropy.clamp(1, 16) as u16),
        b if b & !0x15 == 0 => ((b >> 4) & 1 == 1 && (b >> 2) & 1 == 1, b & 1 == 1, 1),
        _ => return Err(bad(format!("comparison sampler s{} filter {:#x} not admitted", s.register, s.filter))),
    };
    need(base == 0x55 || (base >> 4) & 1 == (base >> 2) & 1, "comparison sampler with equal min/mag filters")?;
    let compare = match s.comparison {
        1 => wgpu::CompareFunction::Never,
        2 => wgpu::CompareFunction::Less,
        3 => wgpu::CompareFunction::Equal,
        4 => wgpu::CompareFunction::LessEqual,
        5 => wgpu::CompareFunction::Greater,
        6 => wgpu::CompareFunction::NotEqual,
        7 => wgpu::CompareFunction::GreaterEqual,
        8 => wgpu::CompareFunction::Always,
        c => return Err(bad(format!("comparison function {c}"))),
    };
    let addr = |a: u32| -> Result<wgpu::AddressMode> {
        Ok(match a {
            1 => wgpu::AddressMode::Repeat,
            2 => wgpu::AddressMode::MirrorRepeat,
            3 => wgpu::AddressMode::ClampToEdge,
            4 => wgpu::AddressMode::ClampToBorder,
            _ => return Err(bad("sampler address mode")),
        })
    };
    let f = if lin { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest };
    Ok(wgpu::SamplerDescriptor {
        label: Some("1134 original comparison sampler"),
        address_mode_u: addr(s.address[0])?,
        address_mode_v: addr(s.address[1])?,
        address_mode_w: addr(s.address[2])?,
        mag_filter: f,
        min_filter: f,
        mipmap_filter: if mip { wgpu::MipmapFilterMode::Linear } else { wgpu::MipmapFilterMode::Nearest },
        lod_min_clamp: s.min_lod,
        lod_max_clamp: s.max_lod,
        compare: Some(compare),
        anisotropy_clamp: aniso,
        border_color: if s.address.contains(&4) { Some(wgpu::SamplerBorderColor::TransparentBlack) } else { None },
    })
}

// ------------------------------------------------------------------- fluid

/// Retained Fluid14 fixture buffers (HYPOTHESIS: captured fixture, not native defaults):
/// CB7 = 256 B fill55 with four f32 1.0 first; CB10 = 256 B fill55 with time0 at byte 44;
/// records / masks fill55 (views plus 256 B guard tails).
fn fixture(index: usize) -> Vec<u8> {
    let len = [256, 256, (RECORD_BYTES + GUARD_BYTES) as usize, (MASK_BYTES + GUARD_BYTES) as usize][index];
    let mut b = vec![0x55u8; len];
    if index == 0 {
        for word in b[..16].chunks_exact_mut(4) {
            word.copy_from_slice(&1f32.to_le_bytes());
        }
    }
    if index == 1 {
        b[44..48].copy_from_slice(&0f32.to_bits().to_le_bytes());
    }
    b
}
/// Runs update / cull / accumulate once into a new 256x256 Rgba32Float field; returns the
/// field and its statistics (min, max, non-finite texels) read back once.
fn run_fluid(device: &wgpu::Device, queue: &wgpu::Queue, programs: &WaterPrograms, read_stats: bool) -> Result<(wgpu::Texture, Value)> {
    let field = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("1134 original fluid field (VS t11)"),
        size: wgpu::Extent3d { width: FIELD, height: FIELD, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        texture_binding_view_dimension: None,
        view_formats: &[],
    });
    // Initial field: the component's explicit fill55 transport poison, not a wave substitute.
    queue.write_texture(field.as_image_copy(), &vec![0x55u8; (FIELD * FIELD * 16) as usize], wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(FIELD * 16), rows_per_image: Some(FIELD) }, field.size());
    let field_v = field.create_view(&Default::default());
    let buffers: Vec<wgpu::Buffer> = (0..4)
        .map(|i| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(["1134 fluid CB7 fixture", "1134 fluid CB10 fixture", "1134 fluid records", "1134 fluid masks"][i]),
                contents: &fixture(i),
                usage: if i < 2 { wgpu::BufferUsages::UNIFORM } else { wgpu::BufferUsages::STORAGE },
            })
        })
        .collect();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("1134 original fluid") });
    let mut keep = vec![];
    for (i, (p, decls)) in programs.fluid.iter().enumerate() {
        let r = reflect(p, naga::ShaderStage::Compute)?;
        need(r.bindings.iter().all(|b| b.group == 0), "fluid bindings in group 0")?;
        let entries: Vec<_> = r.bindings.iter().map(|b| layout_entry(&Refl { group: 9, ..b.clone() }, wgpu::ShaderStages::COMPUTE)).collect();
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("1134 fluid"), entries: &entries });
        let mut ge = vec![];
        for b in &r.bindings {
            let d = decls.iter().find(|d| d.binding == b.binding).ok_or_else(|| bad(format!("fluid binding {} not declared", b.binding)))?;
            let res = match (d.class, d.register, d.image) {
                (rc::RegisterClass::ConstantBuffer, 7, _) => buffers[0].as_entire_binding(),
                (rc::RegisterClass::ConstantBuffer, 10, _) => buffers[1].as_entire_binding(),
                (rc::RegisterClass::UnorderedAccess, _, true) => wgpu::BindingResource::TextureView(&field_v),
                (rc::RegisterClass::UnorderedAccess, 0, false) => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &buffers[2], offset: 0, size: wgpu::BufferSize::new(RECORD_BYTES) }),
                (rc::RegisterClass::UnorderedAccess, 1, false) => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &buffers[3], offset: 0, size: wgpu::BufferSize::new(MASK_BYTES) }),
                _ => return Err(bad(format!("fluid resource {:?}{} has no fixture", d.class, d.register))),
            };
            let _ = d.cb_bytes;
            ge.push(wgpu::BindGroupEntry { binding: b.binding, resource: res });
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1134 fluid"), layout: &bgl, entries: &ge });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("1134 fluid"), bind_group_layouts: &[Some(&bgl)], immediate_size: 0 });
        let module = crate::iridia_pipeline::create_shader_module(device, p.payload(), naga::ShaderStage::Compute, &r.entry)?;
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("1134 original fluid"), layout: Some(&pl), module: &module, entry_point: Some(&r.entry), compilation_options: Default::default(), cache: None });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(["1134 fluid update", "1134 fluid cull", "1134 fluid accumulate"][i]), timestamp_writes: None });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            let d = d2r_shader::fluid::FluidDomain::retained_component(d2r_shader::fluid::FluidStage::ALL[i]).dispatch;
            pass.dispatch_workgroups(d[0], d[1], d[2]);
        }
        keep.push((pipeline, group));
    }
    let stats = if read_stats {
        field_statistics(device, queue, encoder, &field)?
    } else {
        // Later draws on this queue observe all three original compute passes in order.
        queue.submit([encoder.finish()]);
        Value::Null
    };
    Ok((field, stats))
}

fn field_statistics(device: &wgpu::Device, queue: &wgpu::Queue, mut encoder: wgpu::CommandEncoder, field: &wgpu::Texture) -> Result<Value> {
    let readback = device.create_buffer(&wgpu::BufferDescriptor { label: Some("1134 fluid stats readback"), size: (FIELD * FIELD * 16) as u64, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    encoder.copy_texture_to_buffer(
        field.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &readback, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(FIELD * 16), rows_per_image: Some(FIELD) } },
        field.size(),
    );
    queue.submit([encoder.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| bad(format!("fluid readback: {e:?}")))?;
    let stats = {
        let d = readback.slice(..).get_mapped_range().map_err(|e| bad(format!("{e:?}")))?;
        let mut lo = [f32::INFINITY; 4];
        let mut hi = [f32::NEG_INFINITY; 4];
        let mut nonfinite = 0usize;
        let mut fill55 = 0usize;
        for (i, c) in d.chunks_exact(4).enumerate() {
            let bits = u32::from_le_bytes(c.try_into().unwrap());
            let v = f32::from_bits(bits);
            if bits == 0x5555_5555 {
                fill55 += 1;
            }
            if !v.is_finite() {
                nonfinite += 1;
                continue;
            }
            lo[i % 4] = lo[i % 4].min(v);
            hi[i % 4] = hi[i % 4].max(v);
        }
        json!({"min": lo, "max": hi, "nonfinite_words": nonfinite, "fill55_words": fill55, "words": d.len() / 4})
    };
    readback.unmap();
    Ok(stats)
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
    /// CB4 (VS b4 and PS b4): the 27 original words, then zeros (UNRESOLVED rows), 1536 B.
    material: wgpu::Buffer,
    maps: [String; 4],
    section_box: Option<fv::Box3>,
    waves: f32,
}
struct GpuModel {
    meshes: Vec<GpuMesh>,
    /// pf a3-water-bridge-end: model-space position box (min, max) of every raw20 row.
    aabb: Option<([f32; 3], [f32; 3])>,
    /// (section, mesh render layer).
    sections: Vec<(GpuSection, u32)>,
}
struct Placement {
    model: String,
    world: [f32; 16],
    visible: u32,
    entity: String,
    bound: Option<Bound>,
    /// pf a3-water-bridge-end: world XZ box [x0, z0, x1, z1] of the placed model (None: no rows).
    xz: Option<[f32; 4]>,
    boxes: Vec<Option<fv::Box3>>,
}
struct Bound {
    donor: String,
    source_bank: Vec<u8>,
    _source: wgpu::Buffer,
    _root16: wgpu::Buffer,
    /// (group0, group1, section index) per drawn section.
    draws: Vec<(wgpu::BindGroup, wgpu::BindGroup, usize)>,
}
struct SceneCopy {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// The water pass of the generated map (one pipeline, shared programs/textures).
pub struct WaterPass {
    pipeline: wgpu::RenderPipeline,
    layouts: [wgpu::BindGroupLayout; 3],
    vs: Vec<Refl>,
    ps: Vec<Refl>,
    samplers: BTreeMap<u32, wgpu::Sampler>,
    draw_word: wgpu::Buffer,
    _field: wgpu::Texture,
    field_v: wgpu::TextureView,
    textures: BTreeMap<String, wgpu::TextureView>,
    models: BTreeMap<String, GpuModel>,
    places: Vec<Placement>,
    ring: BankRing,
    clip: Option<M4>,
    staged: Vec<(usize, u32, u32)>, // bundles HOOK cut 11: (placement, root 0 offset, frame bank offset)
    shared_frame: crate::shared_bank::Frame,
    scene: Option<SceneCopy>,
    logged_row53: bool,
    bank_reads: Vec<(usize, usize)>,
    withheld: Vec<String>,
    pub receipt: Value,
    frames_drawn: u64,
    draws_last_frame: usize,
    g2_cache: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

/// pf a3-water-bridge-end: world XZ box [x0, z0, x1, z1] of a model-space box under the
/// row-vector world matrix (`f32_world`: translation at 12..14), from its eight corners.
pub(crate) fn world_xz_box(w: &[f32; 16], (lo, hi): ([f32; 3], [f32; 3])) -> [f32; 4] {
    let mut r = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for c in 0..8 {
        let p = [if c & 1 == 0 { lo[0] } else { hi[0] }, if c & 2 == 0 { lo[1] } else { hi[1] }, if c & 4 == 0 { lo[2] } else { hi[2] }];
        let x = p[0] * w[0] + p[1] * w[4] + p[2] * w[8] + w[12];
        let z = p[0] * w[2] + p[1] * w[6] + p[2] * w[10] + w[14];
        r = [r[0].min(x), r[1].min(z), r[2].max(x), r[3].max(z)];
    }
    r
}

/// pf a3-water-bridge-end: the loadperf drawn-window cull tested only the placement
/// origin, so a large water model (the Kurast Docks `docktown3` sheet, origin at the preset
/// edge) was dropped while its surface still lay under the drawn windows (the lower bridge
/// end). On: cull by the placed model's world XZ box overlap. Off: `D2R_WATER_CULL_EXTENT=0`.
pub(crate) fn water_cull_extent_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_WATER_CULL_EXTENT").map_or(true, |v| v.trim() != "0"))
}

pub(crate) fn f32_world(m: &[[f64; 4]; 4]) -> [f32; 16] {
    std::array::from_fn(|i| m[i / 4][i % 4] as f32)
}
fn material_bytes(words: &[u32; 27]) -> Vec<u8> {
    let mut b = vec![0u8; 1536];
    for (i, w) in words.iter().enumerate() {
        b[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    b
}

impl WaterPass {
    /// `read`: installed original files (models, textures); `samplers`: the original global
    /// sampler table; `places`: the water placements of the scene. Programs and textures are
    /// shared by every placement; CPU model/texture bytes are dropped after upload.
    #[allow(clippy::too_many_arguments)]
    pub fn load(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        programs: &WaterPrograms,
        read: &mut Read<'_>,
        samplers: &[OriginalSampler],
        places: &[w::ForwardPlace],
        hdr_format: wgpu::TextureFormat,
        normal_format: wgpu::TextureFormat,
    ) -> Result<Self> {
        Self::load_with_field_statistics(device, queue, programs, read, samplers, places, hdr_format, normal_format, true)
    }

    /// A live stage can submit the field and sample it on the same queue. Set
    /// `read_stats` for the diagnostic receipt when CPU readback is required.
    #[allow(clippy::too_many_arguments)]
    pub fn load_with_field_statistics(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        programs: &WaterPrograms,
        read: &mut Read<'_>,
        samplers: &[OriginalSampler],
        places: &[w::ForwardPlace],
        hdr_format: wgpu::TextureFormat,
        normal_format: wgpu::TextureFormat,
        read_stats: bool,
    ) -> Result<Self> {
        let t0 = std::time::Instant::now();
        let mut withheld = vec![];
        // Programs and pipeline.
        let vs = reflect(&programs.pair.vertex, naga::ShaderStage::Vertex)?;
        let ps = reflect(&programs.pair.fragment, naga::ShaderStage::Fragment)?;
        need(vs.bindings.iter().all(|r| r.group == 0) && ps.bindings.iter().all(|r| r.group == 1 || r.group == FRAME_GROUP || r.group == 0 && r.binding == 127), "water bindings in groups 0/1/2")?;
        // The final VS reads Position (0) and TextureCoordinates0 (3) of raw20; unread attributes stay declared.
        need(vs.locations.contains(&0) && vs.locations.iter().all(|l| *l < 4), &format!("water VS reads raw20 locations within 0..3 (actual {:?})", vs.locations))?;
        // o0 HDR colour, o1 octahedral normal + roughness (the viewer's normal target), o2.xy screen
        // motion vector: the viewer has no motion target, so o2 has no attachment (discarded).
        need(ps.locations.contains(&0) && ps.locations.iter().all(|l| *l < 3), &format!("water PS writes o0..o2 at most (actual {:?})", ps.locations))?;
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
        need(dynamic_count as u32 <= device.limits().max_dynamic_uniform_buffers_per_pipeline_layout, "water dynamic bank roots within the device limit")?;
        let layouts = e.map(|e| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("1134 water group"), entries: &e }));
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("1134 water"),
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
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("1134 original water (pass 0x400000)"),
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
                // The original row state (see `depth_writes`).
                depth_write_enabled: Some(depth_writes()),
                depth_compare: Some(if depth_writes() { wgpu::CompareFunction::Greater } else { HOST_DEPTH.compare() }),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &fm, entry_point: Some(&ps.entry), compilation_options: Default::default(), targets: &targets }),
            multiview_mask: None,
            cache: None,
        });
        if let Some(err) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("water pipeline: {err}")));
        }
        // Samplers of the table the pair reads (shared).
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
        let draw_word = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1134 original draw base 0"), contents: &d2r_shader::draw::uniform_bytes(0), usage: wgpu::BufferUsages::UNIFORM });
        // Fluid field (HYPOTHESIS fixture), once.
        let (field, field_stats) = run_fluid(device, queue, programs, read_stats)?;
        println!(
            "1134 water fluid field t11: HYPOTHESIS - the three original compute programs (update/cull/accumulate) run once with the retained Fluid14 fixture (CB7 four f32 1.0 + fill55, CB10 time0 at byte 44, fill55 records/masks): captured fixture, not native defaults; fluid time/animation UNRESOLVED; field {field_stats}"
        );
        if field_stats["nonfinite_words"].as_u64().is_some_and(|n| n > 0) {
            println!("1134 water WARNING: the fixture field has non-finite words; the surface normals that read it are not trustworthy (fixture HYPOTHESIS)");
        }
        let field_v = field.create_view(&Default::default());
        // Models (shared per path) and textures (shared per path).
        let mut models = BTreeMap::new();
        let mut paths: Vec<String> = places.iter().map(|p| p.model.clone()).collect();
        paths.sort();
        paths.dedup();
        let mut texture_paths = std::collections::BTreeSet::new();
        let mut model_rows = vec![];
        for path in &paths {
            let parsed = read(path).map_err(|e| e.to_string()).and_then(|b| w::read_water_model(path, &b).map_err(|e| e.0));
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
                let mut points = Vec::with_capacity(mesh.vertex_count as usize);
                for row in mesh.raw.chunks_exact(20) {
                    let q = crate::map_shadows::decode_position(row);
                    points.push(q);
                    let (lo, hi) = aabb.get_or_insert((q, q));
                    for k in 0..3 {
                        lo[k] = lo[k].min(q[k]);
                        hi[k] = hi[k].max(q[k]);
                    }
                }
                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1134 water raw20"), contents: &mesh.raw, usage: wgpu::BufferUsages::VERTEX });
                let ib_bytes: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
                let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1134 water indices"), contents: &ib_bytes, usage: wgpu::BufferUsages::INDEX });
                meshes.push(GpuMesh { vb, ib });
                for s in &mesh.sections {
                    let material = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1134 water CB4"), contents: &material_bytes(&s.words), usage: wgpu::BufferUsages::UNIFORM });
                    let maps = [s.maps[0].clone(), s.maps[1].clone(), s.maps[2].clone(), s.flow.clone()];
                    texture_paths.extend(maps.iter().cloned());
                    model_rows.push(json!({"model": path, "mesh": mesh.name, "first": s.first_index, "count": s.index_count, "maps": maps, "use_flow": s.use_flow,
                        "words": s.words.iter().map(|w| f32::from_bits(*w)).collect::<Vec<_>>(), "vertex_scale": mesh.vertex_scale}));
                    let section_box = mesh.indices.get(s.first_index as usize..(s.first_index + s.index_count) as usize).and_then(|i| fv::section_box(&points, i));
                    let waves = f32::from_bits(s.words[DISPLACEMENT_WORD]);
                    sections.push((GpuSection { mesh: mi, first: s.first_index, count: s.index_count, material, maps, section_box, waves }, mesh.render_layer));
                }
            }
            // The parsed CPU model (raw rows, indices) is dropped here.
            models.insert(path.clone(), GpuModel { meshes, sections, aabb });
        }
        let mut textures = BTreeMap::new();
        for p in &texture_paths {
            let t = read(p).and_then(|b| Ok(d2r_assets::texture::read_texture(&b)?)).and_then(|t| upload_textures(device, queue, &[(p.clone(), t)]));
            match t {
                Ok(mut v) => {
                    textures.insert(p.clone(), v.remove(0).1);
                }
                Err(e) => withheld.push(format!("texture {p}: {e}")),
            }
        }
        // Placements whose model has a drawable section.
        let mut list = vec![];
        let peak = fv::field_peak(&field_stats);
        for p in places {
            let Some(m) = models.get(&p.model) else { continue };
            if !m.sections.iter().any(|(s, layer)| p.visible & layer != 0 && s.maps.iter().all(|t| textures.contains_key(t))) {
                withheld.push(format!("{} at {:?}: no visible section with all textures", p.model, [p.world[3][0], p.world[3][2]]));
                continue;
            }
            let world = f32_world(&p.world);
            let xz = m.aabb.map(|b| world_xz_box(&world, b));
            let boxes = m.sections.iter().map(|(s, _)| Some(fv::placed_box(&world, s.section_box.as_ref()?, fv::wave_reach(s.waves, peak, &world)?))).collect();
            list.push(Placement { model: p.model.clone(), world, visible: p.visible, entity: p.entity.clone(), bound: None, xz, boxes });
        }
        let ring = BankRing::new(device, 3, list.len().max(1) as u32)?;
        for wl in &withheld {
            println!("1134 water WITHHELD: {wl}");
        }
        let receipt = json!({
            "programs": programs.receipt, "vs_bindings": vs.bindings.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>(),
            "ps_bindings": ps.bindings.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>(),
            "ps_outputs": ps.locations, "samplers": sampler_rows, "fluid_field": field_stats,
            "placements": list.len(), "models": model_rows, "textures": texture_paths.len(), "withheld": withheld,
            "hypotheses": [
                "fluid t11: retained Fluid14 fixture (captured, not native defaults), run once",
                "CB4: the 27 original words then zeros (row 6.w, rows 7/8 UNRESOLVED)",
                "VS b0 (root 0): the Standard per-draw block (world rows 0..3, normal rows, tangent sign) from the canonical setter, as Standard actors",
                "raw20 rows uploaded unchanged (VertexScale decode as Standard)",
                "t43: one copy per frame of the HDR scene colour after the opaque passes and PPR",
                "VS/PS b10[53] = cb10_53(gameplay linear-depth range 550..1060), the CB10 frame block row (STATIC, original behaviour) the tile bank leaves zero",
            ],
            "not_consumed": ["PS o2.xy screen motion vector: the viewer has no motion target"],
            "depth_state": {"enabled": true, "write": depth_writes(), "compare": if depth_writes() { "Greater (STATIC row default)" } else { "host compare, no write (D2R_WATER_DEPTH=legacy)" }},
            "unresolved": ["draw order inside pass 0x400000", "blend (off: the PS mixes t43 itself), cull (none)", "fluid time/animation", "unit-light flag for water (on, as Standard actors)"],
            "host_policy": ["donor window bank (frame/camera/light roots) = map_actor donor rule of the placement's position"],
            "load_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        println!(
            "1134 water pass: {} placements, {} models, {} textures, {} WITHHELD, programs {} ms, load {:.0} ms",
            list.len(),
            models.len(),
            textures.len(),
            receipt["withheld"].as_array().map_or(0, |a| a.len()),
            programs.receipt["prepare_ms"].as_f64().unwrap_or(0.).round(),
            t0.elapsed().as_secs_f64() * 1e3
        );
        Ok(Self {
            pipeline,
            layouts,
            vs: vs.bindings,
            ps: ps.bindings,
            samplers: sampler_map,
            draw_word,
            _field: field,
            field_v,
            textures,
            models,
            places: list,
            ring,
            clip: None,
            staged: vec![],
            shared_frame: crate::shared_bank::Frame::default(),
            scene: None,
            logged_row53: false,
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
        let source = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1134 water donor source bank (root 20)"), contents: &source_bank, usage: wgpu::BufferUsages::UNIFORM });
        let r16 = steady_state_root16(&first_bank[16 * 1536..17 * 1536]);
        let root16 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1134 water root16"), contents: &r16, usage: wgpu::BufferUsages::UNIFORM });
        let ring_root = |r: u64| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.ring.buffer, offset: r * 1536, size: wgpu::BufferSize::new(1536) });
        let model = self.models.get(&p.model).ok_or_else(|| bad("bound water model"))?;
        let mut draws = vec![];
        for (si, (s, layer)) in model.sections.iter().enumerate() {
            if p.visible & layer == 0 || !s.maps.iter().all(|t| self.textures.contains_key(t)) {
                continue;
            }
            let tex = |slot: u32| -> Result<&wgpu::TextureView> {
                match slot {
                    10..=13 => Ok(&self.textures[&s.maps[(slot - 10) as usize]]),
                    _ => images.iter().find(|(t, _)| *t == slot).map(|(_, v)| v).ok_or_else(|| bad(format!("donor image t{slot}"))),
                }
            };
            let sampler = |b: u32| self.samplers.get(&(b - 96)).ok_or_else(|| bad(format!("sampler s{}", b - 96)));
            let mut e0 = vec![];
            for r in &self.vs {
                let res = match (r.binding, &r.kind) {
                    (0 | 3 | 10, Kind::Uniform(_)) => ring_root(r.binding as u64),
                    (4, Kind::Uniform(_)) => s.material.as_entire_binding(),
                    (42, Kind::Texture { .. }) => wgpu::BindingResource::TextureView(&self.textures[&s.maps[3]]),
                    (43, Kind::Texture { .. }) => wgpu::BindingResource::TextureView(&self.field_v),
                    (b, Kind::Sampler { .. }) if b >= 96 => wgpu::BindingResource::Sampler(sampler(b)?),
                    _ => return Err(bad(format!("unbound water VS binding {r:?}"))),
                };
                e0.push(wgpu::BindGroupEntry { binding: r.binding, resource: res });
            }
            let mut e1 = vec![];
            for r in self.ps.iter().filter(|r| r.group != FRAME_GROUP) {
                if r.group == 0 {
                    // Draw word (binding 127) in group 0.
                    if !e0.iter().any(|x| x.binding == r.binding) {
                        e0.push(wgpu::BindGroupEntry { binding: r.binding, resource: self.draw_word.as_entire_binding() });
                    }
                    continue;
                }
                if e0.iter().any(|x| x.binding == r.binding) && r.group == 0 {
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
                    _ => return Err(bad(format!("unbound water PS binding {r:?}"))),
                };
                e1.push(wgpu::BindGroupEntry { binding: r.binding, resource: res });
            }
            if self.vs.iter().any(|r| r.binding == 127) && !e0.iter().any(|x| x.binding == 127) {
                e0.push(wgpu::BindGroupEntry { binding: 127, resource: self.draw_word.as_entire_binding() });
            }
            let g0 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1134 water VS"), layout: &self.layouts[0], entries: &e0 });
            let g1 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1134 water PS"), layout: &self.layouts[1], entries: &e1 });
            draws.push((g0, g1, si));
        }
        Ok(Bound { donor, source_bank, _source: source, _root16: root16, draws })
    }

    /// Stage this frame's water banks (call in the Standard stage step, with the frame's
    /// canonical setter `bank`, as `ModelInstances::stage_terrain`).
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
        self.stage_at_depth_range_culled(device, queue, standard, bank, windows, terrain, frame_ordinal, crate::zoom_depth::range(), None, None)
    }

    /// [`Self::stage`] with optional padded drawn-window XZ envelope culling (`D2R_WATER_CULL_DRAWN=0` off).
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
        self.stage_at_depth_range_culled(device, queue, standard, bank, windows, terrain, frame_ordinal, crate::zoom_depth::range(), cull_xz, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stage_culled_clip(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        frame_ordinal: u64,
        cull_xz: Option<[f32; 4]>,
        clip: Option<&M4>,
    ) -> Result<()> {
        self.stage_at_depth_range_culled(device, queue, standard, bank, windows, terrain, frame_ordinal, crate::zoom_depth::range(), cull_xz, clip)
    }

    /// Stage against the linear-depth range used by the caller's t38.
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
        self.stage_at_depth_range_culled(device, queue, standard, bank, windows, terrain, frame_ordinal, depth_range, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn stage_at_depth_range_culled(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        frame_ordinal: u64,
        depth_range: (f32, f32),
        cull_xz: Option<[f32; 4]>,
        clip: Option<&M4>,
    ) -> Result<()> {
        static WATER_CULL_ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let cull = cull_xz.filter(|_| *WATER_CULL_ON.get_or_init(|| std::env::var("D2R_WATER_CULL_DRAWN").map_or(true, |v| v.trim() != "0")));
        self.clip = clip.copied();
        let fast = crate::map_lava::water_lava_fast_on();
        self.ring.begin_frame(frame_ordinal);
        self.staged.clear();
        // bundles HOOK cut 11: the donor frame banks of this frame (shared_bank); needs root 0 at VS binding 0.
        let use_shared = waterbank::on() && self.vs_dynamic().first() == Some(&0);
        if fast {
            self.shared_frame.clear_keep_cap();
        } else {
            self.shared_frame = crate::shared_bank::Frame::default();
        }
        let row53 = crate::map_terrain::cb10_53(depth_range);
        let mut bytes53 = [0u8; 16];
        for (j, v) in row53.iter().enumerate() {
            bytes53[j * 4..j * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        static WRITE53: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let write53 = *WRITE53.get_or_init(|| std::env::var("D2R_WATER_ROW53").map_or(true, |v| v != "0"));
        let mut r0_buf = [0u8; 1536];
        let extent = water_cull_extent_on();
        let mut culled = 0u32;
        let mut donors = fv::Donors::default();
        let mut out_of_view = 0usize;
        // Staged here but outside the envelope by origin (what the loadperf origin test culled).
        let mut rescued: Vec<usize> = Vec::new();
        for i in 0..self.places.len() {
            let world = self.places[i].world;
            if let Some([x0, z0, x1, z1]) = cull {
                let (wx, wz) = (world[12], world[14]);
                let out = match self.places[i].xz.filter(|_| extent) {
                    Some([bx0, bz0, bx1, bz1]) => bx1 < x0 || bx0 > x1 || bz1 < z0 || bz0 > z1,
                    None => wx < x0 || wx > x1 || wz < z0 || wz > z1,
                };
                if out {
                    culled += 1;
                    continue;
                }
                if wx < x0 || wx > x1 || wz < z0 || wz > z1 {
                    rescued.push(i);
                }
            }
            let cur_donor = self.places[i].bound.as_ref().map(|b| b.donor.as_str());
            let Some(key) = donors.of([world[12], 0., world[14]], cur_donor, windows, terrain) else { continue };
            if cur_donor != Some(key) {
                let key = key.to_owned();
                let (donor, images) = donor_inputs(&key, windows, terrain)?;
                if key.starts_with(TERRAIN_DONOR) {
                    println!("1134 water donor HOST POLICY: {key} for {} (no bound Standard window with a draw)", self.places[i].model);
                }
                let sb = actor_source_bank(&donor, &world)?;
                let first = bank(&sb)?;
                // Which donor each placement binds, against its owner window (diagnostic).
                let owner = d2r_map::map_vfx::window_name(d2r_map::map_vfx::owner_window([world[12] as f64, 0., world[14] as f64]));
                println!("1134 water bind {} at plan HD [{:.1}, {:.1}, {:.1}] donor {key} (owner window {owner}, was {cur_donor:?}, frame {frame_ordinal})", self.places[i].model, world[12], world[13], world[14]);
                let b = self.bind(device, standard, &self.places[i], key, sb, &first, &images)?;
                self.places[i].bound = Some(b);
            }
            if !self.places[i].boxes.iter().any(|b| fv::seen(b, clip)) {
                out_of_view += 1;
                continue;
            }
            let b = self.places[i].bound.as_ref().ok_or_else(|| bad("bound placement"))?;
            // bundles HOOK cut 11: a later placement of a donor (same source bank outside root 0) stages its
            // root 0 only; the first one (no bank of the donor yet: `get` builds nothing) takes the whole path below.
            if use_shared {
                if let Some((sb, frame_off)) = self.shared_frame.get(&b.donor, &b.source_bank, || Err(bad("first placement of the donor"))).ok().flatten() {
                    let off = if fast {
                        crate::shared_bank::unit_root0_into(&b.source_bank, &world, &sb, &mut r0_buf)?;
                        self.ring.stage_root(&r0_buf)?
                    } else {
                        let r0 = crate::shared_bank::unit_root0(&b.source_bank, &world, &sb)?;
                        self.ring.stage_root(&r0)?
                    };
                    self.staged.push((i, off, frame_off));
                    continue;
                }
            }
            let mut cur = bank(&actor_source_bank(&b.source_bank, &world)?)?;
            standard_guards(&cur)?;
            // CB10[53] = the gameplay linear-depth range (max - min, 1/(max - min), min, 0): the
            // game's CB10 frame block writes it every frame (STATIC, research 910
            // item 2); the tile-path bank leaves it zero because no tile program reads it
            // (bank_template). The water PS decodes t38 with it, as the PPR family (map_reflections
            // frame_rows) and ASSAO do. VS root 10 and PS root 24.
            if write53 {
                for root in [10usize, 24] {
                    let at = root * 1536 + 53 * 16;
                    cur[at..at + 16].copy_from_slice(&bytes53);
                }
            }
            if !self.logged_row53 {
                if write53 {
                    println!("1134 water t38 decode b10[53] (VS root 10, PS root 24): {row53:?} = linear-depth range {depth_range:?} (STATIC frame block (original behaviour); donor {} carried zero; D2R_WATER_ROW53=0 turns this off)", b.donor);
                } else {
                    println!("1134 water t38 decode b10[53]: OFF (D2R_WATER_ROW53=0): donor {} bank row kept", b.donor);
                }
                // Static audit: the bank rows the original programs read that the staged bank
                // holds as all-zero (inputs that may be bound as zero; meanings UNRESOLVED here).
                let zero: Vec<String> = self.bank_reads.iter().filter(|(root, row)| cur[root * 1536 + row * 16..root * 1536 + row * 16 + 16].iter().all(|x| *x == 0))
                    .map(|(root, row)| format!("{}b{}[{row}]", if *root < 14 { "VS " } else { "PS " }, root % 14)).collect();
                println!("1134 water bank rows read by vs_water_v/ps_water_p and zero in the staged bank (donor {}): {} of {}: {}", b.donor, zero.len(), self.bank_reads.len(), zero.join(" "));
                self.logged_row53 = true;
            }
            let off = self.ring.stage(&cur)?;
            self.staged.push((i, off, off));
            if use_shared {
                self.shared_frame.get(&b.donor, &b.source_bank, || Ok((cur, off)))?; // bundles HOOK cut 11: the donor's frame bank
            }
        }
        if cull.is_some() {
            // pf diagnostic: staged/culled counts, logged when they change.
            let staged = self.staged.len() + out_of_view;
            static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
            let key = (staged as u64) << 40 | (rescued.len() as u64) << 20 | culled as u64;
            if LAST.swap(key, std::sync::atomic::Ordering::Relaxed) != key {
                let names: Vec<String> = rescued.iter().map(|&i| {
                    let p = &self.places[i];
                    format!("{} origin [{:.0}, {:.0}] box {:?}", p.model.rsplit('/').next().unwrap_or(&p.model), p.world[12], p.world[14], p.xz.map(|b| b.map(|v| v.round())))
                }).collect();
                println!("1208 water cull: {} staged, {culled} culled of {} (extent {}, box {cull:?}, frame {frame_ordinal}); {} staged only by the extent (origin outside: the old test culled them): {names:?}",
                    staged, self.places.len(), if extent { "on" } else { "off (D2R_WATER_CULL_EXTENT=0)" }, rescued.len());
            }
        }
        if !fast || !self.staged.is_empty() {
            self.ring.flush(queue);
        }
        Ok(())
    }

    /// Record the water pass: one HDR scene-colour copy (t43), then every staged placement.
    /// `linear_depth`: the original linearized depth of this frame (t38, R32Float).
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        hdr: &wgpu::Texture,
        hdr_v: &wgpu::TextureView,
        normal_v: &wgpu::TextureView,
        depth_v: &wgpu::TextureView,
        linear_depth: &wgpu::TextureView,
    ) -> Result<usize> {
        self.draws_last_frame = 0;
        if self.staged.is_empty() {
            return Ok(0);
        }
        let size = hdr.size();
        if self.scene.as_ref().is_none_or(|s| s.texture.size() != size || s.texture.format() != hdr.format()) {
            let texture = crate::rt_pool::texture(device, &wgpu::TextureDescriptor {
                label: Some("1134 water t43 scene colour copy"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: hdr.format(),
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                texture_binding_view_dimension: None,
                view_formats: &[],
            }, crate::rt_pool::Class::HdrCopy);
            let view = texture.create_view(&Default::default());
            self.scene = Some(SceneCopy { texture, view });
            self.g2_cache = None;
        }
        let scene = self.scene.as_ref().unwrap();
        encoder.copy_texture_to_texture(hdr.as_image_copy(), scene.texture.as_image_copy(), size);
        let g2_owned;
        let g2: &wgpu::BindGroup = if crate::map_reflections::refl_lava_fast_on() {
            if self.g2_cache.as_ref().is_none_or(|(v, _)| v != linear_depth) {
                let mut e2 = vec![];
                for r in self.ps.iter().filter(|r| r.group == FRAME_GROUP) {
                    let v = match r.binding - 32 {
                        38 => linear_depth,
                        43 => &scene.view,
                        t => return Err(bad(format!("frame image t{t}"))),
                    };
                    e2.push(wgpu::BindGroupEntry { binding: r.binding, resource: wgpu::BindingResource::TextureView(v) });
                }
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1134 water frame images"), layout: &self.layouts[2], entries: &e2 });
                self.g2_cache = Some((linear_depth.clone(), bg));
            }
            &self.g2_cache.as_ref().unwrap().1
        } else {
            let mut e2 = vec![];
            for r in self.ps.iter().filter(|r| r.group == FRAME_GROUP) {
                let v = match r.binding - 32 {
                    38 => linear_depth,
                    43 => &scene.view,
                    t => return Err(bad(format!("frame image t{t}"))),
                };
                e2.push(wgpu::BindGroupEntry { binding: r.binding, resource: wgpu::BindingResource::TextureView(v) });
            }
            g2_owned = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1134 water frame images"), layout: &self.layouts[2], entries: &e2 });
            &g2_owned
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("1134 original water pass 0x400000"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment { view: hdr_v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } }),
                Some(wgpu::RenderPassColorAttachment { view: normal_v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } }),
                // o2 (motion vector): no viewer target; the slot matches the pipeline's None target.
                None,
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: depth_v, depth_ops: depth_writes().then_some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: None }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(2, g2, &[]);
        // bundles HOOK cut 11: group 0 offsets in binding order, binding 0 (root 0) at the placement's
        // root 0, every other root at its frame bank (both the same for a whole bank).
        let vs_dyn = self.vs_dynamic();
        let n1 = self.ps.iter().filter(|r| r.group == 1 && dynamic(r.group, r.binding) && matches!(r.kind, Kind::Uniform(_))).count();
        for &(i, off, frame_off) in &self.staged {
            let o0: Vec<u32> = vs_dyn.iter().map(|b| if *b == 0 { off } else { frame_off }).collect();
            let p = &self.places[i];
            let (Some(b), Some(m)) = (&p.bound, self.models.get(&p.model)) else { continue };
            for (g0, g1, si) in &b.draws {
                if !fv::seen(&p.boxes[*si], self.clip.as_ref()) {
                    continue;
                }
                let s = &m.sections[*si].0;
                let mesh = &m.meshes[s.mesh];
                pass.set_bind_group(0, g0, &o0);
                pass.set_bind_group(1, g1, &vec![frame_off; n1]);
                pass.set_vertex_buffer(0, mesh.vb.slice(..));
                pass.set_index_buffer(mesh.ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(s.first..s.first + s.count, 0, 0..1);
                self.draws_last_frame += 1;
            }
        }
        drop(pass);
        self.frames_drawn += 1;
        Ok(self.draws_last_frame)
    }

    /// bundles HOOK cut 11: the dynamic VS bank bindings of group 0 in binding order.
    fn vs_dynamic(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.vs.iter().filter(|r| dynamic(r.group, r.binding) && matches!(r.kind, Kind::Uniform(_))).map(|r| r.binding).collect();
        v.sort_unstable();
        v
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
mod behavior_tests {
    use super::world_xz_box;

    #[test]
    fn world_xz_box_covers_the_rotated_translated_model() {
        // 90 degrees about Y (row-vector: x' = -z, z' = x), then translated by (100, 0, 200).
        let w = [0., 0., 1., 0., 0., 1., 0., 0., -1., 0., 0., 0., 100., 0., 200., 1.];
        let b = world_xz_box(&w, ([-10., 0., 0.], [500., 5., 40.]));
        assert_eq!(b, [60., 190., 100., 700.]);
    }
}
