//! Original SourceFoliage map foliage domain (integrated from candidate 847).
//!
//! This module derives, off the frame thread, every original Foliage23 model draw
//! of a genuine streamed window: raw24 vertex/index/bank byte views, the 28
//! original 1536-byte constant roots, all 128 effective VS/PS SRV slots and the
//! declared PS caller associations. Nothing here grants a draw. map_draw's
//! `Frontier::FoliageOriginalCallerDomain` and `draw_ready=false` stay in force
//! until the original VS/PS pair is linked and prepared from the compiler
//! lineage and the physical bindings are admitted.
//!
//! Policies labeled "host reference" come from the retained source host
//! (`source_foliage23.h`); native game behavior for them is unresolved.
use crate::map_draw::{OriginalPrograms, Program, SourceRecipe};
use d2r_map::renderer_prep::{self as src, ByteView, RendererPrepared};
use d2r_shader_iridia as shader;
use std::{
    path::Path,
    sync::{Arc, OnceLock},
};

pub type Result<T> = std::result::Result<T, String>;
pub const VS_SHA: &str = "73fc27a632d87206f46ad99562fd0bb8b93e337f18c91c0e67592673439cce5f";
/// light1124 foliage20: the original vertex program of FoliageMaterial sections on 20-byte
/// meshes, `vs_models_v` key 0 (3.3.93847 identity; read from the installed container, a
/// changed installed DXBC is the cache identity only, as for the AlphaThreshold programs).
pub const VS20_SHA: &str = d2r_shader_iridia::caller_projection::foliage_policy::VS20;
pub const VS20_KEY: u32 = 0;
pub const PS_SHA: &str = "a3e7889bda18585cbc5ddb1f9fa7aecc21e63347816c27ddd19bff51ab49fdcf";
pub const VS_PATH: &str = "artifacts/synchronous-water/foliage21/private/vs_models_v-1.dxbc";
pub const PS_PATH: &str = "artifacts/synchronous-water/foliage21/private/ps_foliage_p-1.dxbc";
pub const VS_BYTES: u64 = 7800;
pub const PS_BYTES: u64 = 60168;
pub const SOURCE_PATH: &str = "artifacts/waypoint-flame148/scene156/scene161/native/src/source_foliage23.h";
pub const SOURCE_SHA: &str = "3d6ccac84867238809b74b988b5c1d2eeca48cad6306ecb5014fe540f66eeb69";
/// Original constant bank: 2 stages x 14 roots x 1536 bytes.
pub const ROOT_BYTES: u64 = 1536;
pub const BANK_BYTES: u64 = 28 * ROOT_BYTES;
pub const SRV_SLOTS: usize = 128;
/// PS t4/t5/t8 are the separately labeled source host point-grid domain.
pub const GRID_SLOTS: [u32; 3] = [4, 5, 8];
pub const GRID_RECORD_BYTES: u64 = 48;
pub const GRID_CAPACITY: u32 = 256;

fn err(e: impl ToString) -> String {
    e.to_string()
}

/// Shared immutable original stage sources. One owner per process; every
/// window candidate holds an `Arc` to it.
pub struct OriginalStages {
    vertex: shader::SourceShader,
    pixel: shader::SourceShader,
    pixel_inventory: OnceLock<Result<shader::SourceInventory>>,
    /// light1124 foliage20: `vs_models_v` key 0 from the installed container.
    vertex20: OnceLock<Result<shader::SourceShader>>,
}
impl OriginalStages {
    /// Builds both stages from the actual 841 program intake (exact SHA and
    /// stage-container checks), plus the retained Foliage23 source policy hash.
    pub fn from_programs(root: &Path, programs: &OriginalPrograms) -> Result<Arc<Self>> {
        // arrow GameFiles: the retained C++ policy file is a repository receipt, not a game
        // input; the programs come from the installed storage and their own hash is the identity.
        let storage = d2r_assets::gamefiles::active().is_some();
        if !storage {
            let policy = std::fs::read(root.join(SOURCE_PATH)).map_err(err)?;
            if shader::sha256(&policy) != SOURCE_SHA {
                return Err("Foliage23 source policy hash".into());
            }
        }
        let stage = |role: Program, path: &str, hash: &str, n: u64, stage| -> Result<shader::SourceShader> {
            let program = programs.get(role).ok_or("841 intake lacks Foliage program")?;
            let bytes = program.original_dxbc();
            let actual = shader::sha256(bytes);
            let (path, hash, n) = if storage { (path, actual.as_str(), bytes.len() as u64) } else { (path, hash, n) };
            if bytes.len() as u64 != n || shader::sha256(bytes) != hash {
                return Err("841 intake differs from Foliage original identity".into());
            }
            // The full retained DXBC file is the authenticated resource here,
            // not a claim about its original archive offset.
            let id = shader::SourceIdentity {
                path: path.into(),
                resource_sha256: hash.into(),
                resource_bytes: n,
                offset: 0,
                byte_count: n,
                dxbc_sha256: hash.into(),
                stage,
            };
            shader::extract_original(&id, |_| Ok(bytes.to_vec())).map_err(err)
        };
        Ok(Arc::new(Self {
            vertex: stage(Program::FoliageVertex, VS_PATH, VS_SHA, VS_BYTES, shader::Stage::Vertex)?,
            pixel: stage(Program::FoliagePixel, PS_PATH, PS_SHA, PS_BYTES, shader::Stage::Fragment)?,
            pixel_inventory: OnceLock::new(),
            vertex20: OnceLock::new(),
        }))
    }
    pub fn vertex(&self) -> &shader::SourceShader {
        &self.vertex
    }
    /// light1124 foliage20: the stride-20 Foliage vertex program (`vs_models_v` key 0) from the
    /// installed container. Without GameFiles it is unavailable and stride-20 draws are WITHHELD.
    pub fn vertex20(&self) -> Result<&shader::SourceShader> {
        self.vertex20
            .get_or_init(installed_vertex20)
            .as_ref()
            .map_err(Clone::clone)
    }
    pub fn pixel(&self) -> &shader::SourceShader {
        &self.pixel
    }
    /// Actual PS declaration inventory, lifted once per shared owner.
    pub fn pixel_inventory(&self) -> Result<&shader::SourceInventory> {
        self.pixel_inventory
            .get_or_init(|| shader::inspect_source(&self.pixel).map_err(err))
            .as_ref()
            .map_err(Clone::clone)
    }
    /// Actual source lift and ordinary WGSL/stock-Naga diagnostics. Success is
    /// not a PreparedShader, caller projection or stage-link admission. A
    /// precise program is expected to refuse WGSL; it must reach a consumer
    /// through the SPIR-V/HLSL payload of the compiler lineage.
    pub fn prepare_diagnostics(&self) -> StageDiagnostics {
        StageDiagnostics {
            vertex: shader::diagnostic_wgsl(&self.vertex).map_err(err),
            pixel: shader::diagnostic_wgsl(&self.pixel).map_err(err),
        }
    }
}
pub struct StageDiagnostics {
    pub vertex: Result<shader::DiagnosticWgsl>,
    pub pixel: Result<shader::DiagnosticWgsl>,
}

/// Exact typed-NULL descriptor kinds of the source host's default table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NullKind {
    Texture2dFloat4,
    CubeFloat4,
    ArrayFloat4,
    Texture3dFloat4,
    Structured4,
    Structured1024,
    Float4Buffer,
}
#[derive(Clone)]
pub enum Srv {
    TypedNull(NullKind),
    Texture { source: Arc<src::Texture>, original_header: Option<[u32; 8]> },
    HostPointGrid { slot: u32 },
}
/// `stage` 0 = VS, 1 = PS.
pub fn null_kind(stage: usize, slot: usize) -> NullKind {
    use NullKind::*;
    match (stage, slot) {
        (1, 4) => Structured4,
        (1, 5) => Structured1024,
        (1, 8) => Float4Buffer,
        (1, 33 | 34) => CubeFloat4,
        (1, 39 | 40) => ArrayFloat4,
        (1, 45..=48) => Texture3dFloat4,
        _ => Texture2dFloat4,
    }
}
fn default_slots() -> Vec<Srv> {
    (0..2).flat_map(|s| (0..64).map(move |t| Srv::TypedNull(null_kind(s, t)))).collect()
}
fn overlay(slots: &mut [Srv], bindings: &[src::TextureBinding]) -> Result<()> {
    for b in bindings {
        let src::BindingStage::VertexPixelMask(mask) = b.stage() else {
            return Err("Foliage binding stage".into());
        };
        if mask == 0 || mask > 3 || b.slot() >= 64 {
            return Err("Foliage slot/mask".into());
        }
        for stage in 0..2 {
            if mask & (1 << stage) != 0 {
                slots[stage * 64 + b.slot() as usize] =
                    Srv::Texture { source: b.texture().clone(), original_header: b.header() };
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Factor {
    Zero,
    One,
    SrcColor,
    OneMinusSrcAlpha,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Blend {
    pub src_color: Factor,
    pub dst_color: Factor,
    pub src_alpha: Factor,
    pub dst_alpha: Factor,
}
/// Exact source OIT state: ADD operations, full RGBA writes, Rgba16Float x2;
/// D32Float LessEqual read-only, no cull, solid and depth clip enabled, sample 1.
pub const OIT: [Blend; 2] = [
    Blend { src_color: Factor::One, dst_color: Factor::One, src_alpha: Factor::One, dst_alpha: Factor::One },
    Blend {
        src_color: Factor::Zero,
        dst_color: Factor::SrcColor,
        src_alpha: Factor::Zero,
        dst_alpha: Factor::OneMinusSrcAlpha,
    },
];
pub fn raw24_attributes() -> [src::Attribute; 5] {
    use src::VertexFormat::*;
    let layout = [(Snorm16x4, 0), (Snorm8x4, 8), (Snorm8x4, 12), (Unorm8x4, 16), (Float16x2, 20)];
    std::array::from_fn(|i| src::Attribute { semantic_index: i as u32, format: layout[i].0, offset: layout[i].1 })
}
/// light1124 foliage20: the raw20 rows of FoliageMaterial sections on 20-byte meshes (the
/// SourceBank layout: position, normal, tangent, uv).
pub fn raw20_attributes() -> [src::Attribute; 4] {
    use src::VertexFormat::*;
    let layout = [(Snorm16x4, 0), (Snorm8x4, 8), (Snorm8x4, 12), (Float16x2, 16)];
    std::array::from_fn(|i| src::Attribute { semantic_index: i as u32, format: layout[i].0, offset: layout[i].1 })
}
/// light1124 foliage20: `vs_models_v` key 0 from the installed container (GameFiles).
pub fn installed_vertex20() -> Result<shader::SourceShader> {
    let g = d2r_assets::gamefiles::active().ok_or("stride-20 Foliage VS (vs_models_v key 0) reads the installed containers (GameFiles inactive)")?;
    let rel = crate::alpha_threshold::MODELS_VS_BIN;
    let raw = g.read(rel).map_err(|e| format!("{rel}: {}", e.0))?;
    let vs = crate::alpha_threshold::source(rel, &raw, VS20_KEY, shader::Stage::Vertex)?;
    if vs.identity().dxbc_sha256 != VS20_SHA {
        eprintln!("map_foliage: {rel}#{VS20_KEY}: installed DXBC differs from the 3.3.93847 identity {VS20_SHA} (cache identity only)");
    }
    Ok(vs)
}
fn validate_mesh(m: &src::Mesh, foliage20: bool) -> Result<()> {
    let (stride, layout_ok) = if foliage20 { (20, m.attributes() == raw20_attributes()) } else { (24, m.attributes() == raw24_attributes()) };
    if m.stride() != stride
        || m.topology() != src::Topology::TriangleList
        || !layout_ok
        || m.constants().len() != BANK_BYTES
        || m.vertices().len() != u64::from(m.vertex_count()) * u64::from(stride)
        || m.indices().len() != u64::from(m.index_count()) * 4
    {
        return Err(if foliage20 { "original Foliage raw20/layout/bank/index span" } else { "original Foliage raw24/layout/bank/index span" }.into());
    }
    Ok(())
}

pub struct Draw {
    pub mesh: usize,
    /// light1124 foliage20: a FoliageMaterial section on 20-byte rows (VS key 0 pipeline).
    pub foliage20: bool,
    pub vertices: ByteView,
    pub indices: ByteView,
    pub bank: ByteView,
    pub vertex_count: u32,
    pub index_count: u32,
    pub geometry_sha256: [u8; 32],
    pub world: [u8; 64],
    pub srvs: Vec<Srv>,
}
/// Resource association for one ORIGINAL declared stage resource. It holds
/// live source owners and cannot be deserialized into a caller capability.
pub enum BindingSource {
    BankRoot { original: ByteView, offset: u64, bound_bytes: u32 },
    Srv(Srv),
    HostSampler(HostSampler),
}
/// Labeled source-host sampler policy (s0 wrap, others clamp; s6/s7 comparison
/// with comparison mip-point). Native sampler provenance is unresolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostSampler {
    pub register: u32,
    pub comparison: bool,
    pub wrap: bool,
}
impl HostSampler {
    pub fn for_register(register: u32) -> Self {
        Self { register, comparison: register >= 6, wrap: register == 0 }
    }
}
pub struct CallerBinding {
    pub resource_id: u32,
    pub class: DeclClass,
    pub register: u32,
    pub group: u32,
    pub binding: u32,
    pub source: BindingSource,
}
pub struct PixelCallerPlan {
    pub bindings: Vec<CallerBinding>,
    pub typed_null_projection_required: bool,
}

/// One declared resource of the actual original PS inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclClass {
    ConstantBuffer,
    ShaderResource,
    Sampler,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Declaration {
    pub resource_id: u32,
    pub class: DeclClass,
    pub register: u32,
    /// Declared CB size for constant buffers, comparison flag for samplers.
    pub cb_bytes: u64,
    pub comparison: bool,
    pub shape: Shape,
}
/// Declared SRV shape from the actual source inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    None,
    Texture { dim: TexDim, arrayed: bool, multisampled: bool, sample: Sample },
    Structured { stride: u32 },
    TypedFloat4,
    Other,
}
/// Declared texture read kind (iridia `SampleType`); `Depth` marks a
/// comparison-sampled declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    Float,
    Depth,
    Sint,
    Uint,
}
impl Sample {
    fn name(self) -> &'static str {
        match self {
            Self::Float => "float",
            Self::Depth => "depth",
            Self::Sint => "sint",
            Self::Uint => "uint",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TexDim {
    D1,
    D2,
    D3,
    Cube,
}
impl TexDim {
    fn name(self) -> &'static str {
        match self {
            Self::D1 => "d1",
            Self::D2 => "d2",
            Self::D3 => "d3",
            Self::Cube => "cube",
        }
    }
}
fn shape(kind: &serde_json::Value) -> Shape {
    if let Some(t) = kind.get("texture") {
        let dim = match t["dim"].as_str() {
            Some("d1") => TexDim::D1,
            Some("d2") => TexDim::D2,
            Some("d3") => TexDim::D3,
            Some("cube") => TexDim::Cube,
            _ => return Shape::Other,
        };
        let sample = match t["sample"].as_str() {
            Some("float") => Sample::Float,
            Some("depth") => Sample::Depth,
            Some("sint") => Sample::Sint,
            Some("uint") => Sample::Uint,
            _ => return Shape::Other,
        };
        return Shape::Texture { dim, arrayed: t["arrayed"] == true, multisampled: t["multisampled"] == true, sample };
    }
    if let Some(b) = kind.get("buffer") {
        if let Some(stride) = b["structured"]["stride"].as_u64() {
            return Shape::Structured { stride: stride as u32 };
        }
        let typed = &b["typed"];
        if typed["scalar"] == "float" && typed["width"] == 4 {
            return Shape::TypedFloat4;
        }
    }
    Shape::Other
}
/// Parses every declared resource of an actual source inventory and refuses
/// anything outside the Foliage23 binding domain.
pub fn declarations(inventory: &shader::SourceInventory) -> Result<Vec<Declaration>> {
    let resources = inventory.interface["resources"].as_array().ok_or("source resource inventory")?;
    let mut out = Vec::with_capacity(resources.len());
    for r in resources {
        let resource_id = r["id"].as_u64().ok_or("source resource id")? as u32;
        let reg = &r["provenance"]["d3d"];
        let register = reg["register"].as_u64().ok_or("source resource register")? as u32;
        let class = reg["class"].as_str().ok_or("source resource class")?;
        if reg["space"] != 0 || r["count"] != 1 {
            return Err("Foliage source resource array/space unsupported".into());
        }
        let decl = match class {
            "constant_buffer" if register < 14 => {
                let size = r["kind"]["constant_buffer"]["layout"]["size"].as_u64().ok_or("source CB declaration size")?;
                if size > ROOT_BYTES {
                    return Err("original CB exceeds 1536B root".into());
                }
                Declaration { resource_id, class: DeclClass::ConstantBuffer, register, cb_bytes: size, comparison: false, shape: Shape::None }
            }
            "shader_resource" if register < 64 => {
                Declaration { resource_id, class: DeclClass::ShaderResource, register, cb_bytes: 0, comparison: false, shape: shape(&r["kind"]) }
            }
            "sampler" if register < 8 => {
                let comparison = r["kind"]["sampler"]["comparison"].as_bool().ok_or("source sampler kind")?;
                if comparison != HostSampler::for_register(register).comparison {
                    return Err("source sampler differs from labeled host reference table".into());
                }
                Declaration { resource_id, class: DeclClass::Sampler, register, cb_bytes: 0, comparison, shape: Shape::None }
            }
            _ => return Err(format!("source Foliage unsupported resource {class}{register}")),
        };
        out.push(decl);
    }
    Ok(out)
}
/// Host bind-group destination of a PS declaration (group 1 namespace).
pub fn destination(d: &Declaration) -> (u32, u32) {
    stage_destination(1, d)
}
/// Stage namespace: VS group 0, PS group 1; CB r, SRV 32+r, sampler 96+r.
pub fn stage_destination(stage: usize, d: &Declaration) -> (u32, u32) {
    let group = stage as u32;
    match d.class {
        DeclClass::ConstantBuffer => (group, d.register),
        DeclClass::ShaderResource => (group, 32 + d.register),
        DeclClass::Sampler => (group, 96 + d.register),
    }
}

/// Exact HOST REFERENCE grid policy; native game spatial culling is unresolved.
/// Empty records stay empty; the source host's 48B zero padding is neither
/// allocated nor silently admitted.
pub struct HostGrid {
    pub records: ByteView,
    pub point_count: u32,
    pub encoded_count: u32,
    pub indices: [u32; GRID_CAPACITY as usize],
}
/// Source host single-cell index list: `i*3` for each point, zero beyond.
pub fn host_grid_indices(point_count: u32) -> Result<[u32; GRID_CAPACITY as usize]> {
    if point_count > GRID_CAPACITY {
        return Err("source host grid point count".into());
    }
    let mut indices = [0; GRID_CAPACITY as usize];
    for (i, v) in indices.iter_mut().enumerate().take(point_count as usize) {
        *v = i as u32 * 3;
    }
    Ok(indices)
}
impl HostGrid {
    fn derive(p: &src::Packet) -> Result<Self> {
        if p.points().len() != u64::from(p.point_count()) * GRID_RECORD_BYTES {
            return Err("source host grid point span".into());
        }
        Ok(Self {
            indices: host_grid_indices(p.point_count())?,
            records: p.points().clone(),
            point_count: p.point_count(),
            encoded_count: p.point_count() << 6,
        })
    }
    pub fn t8_elements(&self) -> u64 {
        self.records.len() / 16
    }
}

pub struct Candidate {
    source: RendererPrepared,
    stages: Arc<OriginalStages>,
    window_key: String,
    content: [u8; 32],
    extent: [u32; 2],
    draws: Vec<Draw>,
    grid: HostGrid,
}
impl Candidate {
    /// Background factory from an existing 841 source recipe. Retains the
    /// recipe's genuine RendererPrepared; never replaces its queue/view checks.
    pub fn from_recipe(recipe: &SourceRecipe, stages: Arc<OriginalStages>) -> Result<Arc<Self>> {
        recipe.check().map_err(err)?;
        Self::derive(recipe.source_inputs().clone(), stages)
    }
    /// Caller authority derives solely from the genuine live RendererPrepared.
    /// No bool, fixture identity, unrelated permit or serialized domain is accepted.
    pub fn derive(source: RendererPrepared, stages: Arc<OriginalStages>) -> Result<Arc<Self>> {
        source.check().map_err(err)?;
        let t = source.ticket().map_err(err)?;
        let window_key = t.key().to_string();
        let content = t.content();
        let p = source.packet(1).map_err(err)?;
        if p.profile() != src::Profile::SourceFoliage {
            return Err("genuine SourceFoliage23 profile".into());
        }
        let grid = HostGrid::derive(p)?;
        let mut base = default_slots();
        overlay(&mut base, p.terrain().bindings())?;
        let mut draws = Vec::with_capacity(p.models().len());
        for (mesh, m) in p.models().iter().enumerate() {
            let foliage20 = p.foliage20_first().is_some_and(|f| mesh >= f);
            validate_mesh(m, foliage20)?;
            let mut srvs = base.clone();
            overlay(&mut srvs, m.bindings())?;
            for slot in GRID_SLOTS {
                srvs[64 + slot as usize] = Srv::HostPointGrid { slot };
            }
            let mut world = [0; 64];
            m.constants().read_exact_at(0, &mut world).map_err(err)?;
            draws.push(Draw {
                mesh: mesh + 1,
                foliage20,
                vertices: m.vertices().clone(),
                indices: m.indices().clone(),
                bank: m.constants().clone(),
                vertex_count: m.vertex_count(),
                index_count: m.index_count(),
                geometry_sha256: m.geometry_sha256(),
                world,
                srvs,
            });
        }
        let extent = p.extent();
        source.check().map_err(err)?;
        Ok(Arc::new(Self { source, stages, window_key, content, extent, draws, grid }))
    }
    pub fn check(&self) -> Result<()> {
        self.source.check().map_err(err)?;
        let t = self.source.ticket().map_err(err)?;
        if t.key() != self.window_key || t.content() != self.content {
            return Err("Foliage current ticket changed".into());
        }
        Ok(())
    }
    pub fn source(&self) -> &RendererPrepared {
        &self.source
    }
    pub fn draws(&self) -> &[Draw] {
        &self.draws
    }
    /// light1124 foliage20: index into [`Self::draws`] of the first stride-20 draw (they are
    /// contiguous at the end); None for a raw24-only window.
    pub fn foliage20_first(&self) -> Option<usize> {
        self.draws.iter().position(|d| d.foliage20)
    }
    pub fn grid(&self) -> &HostGrid {
        &self.grid
    }
    pub fn stages(&self) -> &Arc<OriginalStages> {
        &self.stages
    }
    pub fn extent(&self) -> [u32; 2] {
        self.extent
    }
    pub fn window_key(&self) -> &str {
        &self.window_key
    }
    /// Associates every declared PS CB/SRV/sampler with genuine draw owners.
    /// Typed NULLs stay typed NULLs and require a Foliage-specific source
    /// projection; they are never replaced by dummy image bindings.
    pub fn pixel_caller_plan(&self, draw: usize) -> Result<PixelCallerPlan> {
        self.check()?;
        let d = self.draws.get(draw).ok_or("Foliage draw index")?;
        let decls = declarations(self.stages.pixel_inventory()?)?;
        let mut bindings = Vec::with_capacity(decls.len());
        let mut typed_null_projection_required = false;
        for decl in decls {
            let (group, binding) = destination(&decl);
            let source = match decl.class {
                DeclClass::ConstantBuffer => BindingSource::BankRoot {
                    original: d.bank.clone(),
                    offset: u64::from(14 + decl.register) * ROOT_BYTES,
                    bound_bytes: ROOT_BYTES as u32,
                },
                DeclClass::ShaderResource => {
                    let srv = d.srvs[64 + decl.register as usize].clone();
                    typed_null_projection_required |= matches!(srv, Srv::TypedNull(_));
                    BindingSource::Srv(srv)
                }
                DeclClass::Sampler => BindingSource::HostSampler(HostSampler::for_register(decl.register)),
            };
            bindings.push(CallerBinding {
                resource_id: decl.resource_id,
                class: decl.class,
                register: decl.register,
                group,
                binding,
                source,
            });
        }
        self.check()?;
        Ok(PixelCallerPlan { bindings, typed_null_projection_required })
    }
    /// Exact 1536-byte VS/PS bank roots. Reading requires live source ownership.
    pub fn bank_root(&self, draw: usize, stage: usize, register: usize) -> Result<[u8; 1536]> {
        self.check()?;
        if stage > 1 || register >= 14 {
            return Err("Foliage CB register/stage".into());
        }
        let d = self.draws.get(draw).ok_or("Foliage draw index")?;
        let mut b = [0; 1536];
        d.bank.read_exact_at((stage * 14 + register) as u64 * ROOT_BYTES, &mut b).map_err(err)?;
        Ok(b)
    }
    /// Compares source CB3 of both stages with the current renderer's full CB3
    /// bytes. Never rewrites a bank; equality alone is not GPU authority.
    pub fn require_current_cb3(&self, draw: usize, current_vs: &[u8; 1536], current_ps: &[u8; 1536]) -> Result<()> {
        if self.bank_root(draw, 0, 3)? != *current_vs || self.bank_root(draw, 1, 3)? != *current_ps {
            return Err("qualified Foliage current VS/PS bank setter required".into());
        }
        Ok(())
    }
    pub fn unresolved(&self) -> Vec<&'static str> {
        let mut out = vec![
            "original VS precise program: consumer must use the compiler lineage SPIR-V/HLSL payload",
            "Foliage genuine caller projection/typed-NULL proof and linked stage preparation",
            "source host samplers diagnostic; native sampler provenance unresolved",
            "host single-cell grid is explicit reference; native spatial domain unresolved",
            "qualified complete current-frame bank setters",
            "actual uploaded resources/current targets/draw submission/fence coverage",
        ];
        if self.grid.records.is_empty() {
            out.push("empty point records use the source host 48B zero padding (host reference policy, not native)");
        }
        out
    }
}

// ------------------------------------------------- step 2: admission ----

/// Label carried by every source-host reference policy admitted below.
pub const HOST_POLICY: &str = "source_foliage23.h host reference policy; native behavior unresolved";
/// Profile name proposed for a compiler-side Foliage23 caller projection.
/// The canonical compiler does not know it yet, so sealing refuses.
pub const FOLIAGE_PROFILE: &str = "original-foliage23-source-host-v1";
pub const FOLIAGE_NULL_RULE: &str = "foliage23-source-host-typed-null-srv-v1";
/// D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING.
pub const DEFAULT_COMPONENT_MAPPING: u32 = 5768;

/// Exact bytes of the source host single-cell grid (source_foliage23.h
/// l.115-131): t4 count `pointCount<<6` (4B, structured stride 4, 1 element),
/// t5 index grid (1024B, structured stride 1024, 1 element), t8 records as
/// R32G32B32A32_FLOAT with NumElements = bytes/16. An empty record list is
/// uploaded as 48 zero bytes, exactly as the source host does (l.123).
pub struct HostGridBytes {
    pub count: [u8; 4],
    pub indices: Vec<u8>,
    pub records: Vec<u8>,
    pub padded_empty_records: bool,
}
impl HostGridBytes {
    pub fn t8_elements(&self) -> u64 {
        self.records.len() as u64 / 16
    }
}
impl HostGrid {
    /// Host-reference grid admission. The unit-light adapter of the source
    /// host (`D2R_BANK_UNIT_LIGHT`) is not selected.
    pub fn host_bytes(&self) -> Result<HostGridBytes> {
        let mut records = vec![0; self.records.len() as usize];
        self.records.read_exact_at(0, &mut records).map_err(err)?;
        let padded_empty_records = records.is_empty();
        if padded_empty_records {
            records.resize(GRID_RECORD_BYTES as usize, 0);
        }
        Ok(HostGridBytes {
            count: self.encoded_count.to_le_bytes(),
            indices: self.indices.iter().flat_map(|v| v.to_le_bytes()).collect(),
            records,
            padded_empty_records,
        })
    }
}

/// wgpu form of the source host static sampler `register` (l.139-143):
/// MIN_MAG_MIP_LINEAR, or COMPARISON_MIN_MAG_LINEAR_MIP_POINT for s6/s7;
/// s0 WRAP, others CLAMP; LESS_EQUAL; MinLOD 0, MaxLOD FLT_MAX, bias 0.
pub fn host_sampler_descriptor(register: u32) -> Result<wgpu::SamplerDescriptor<'static>> {
    if register >= 8 {
        return Err("Foliage host sampler register".into());
    }
    let s = HostSampler::for_register(register);
    let address = if s.wrap { wgpu::AddressMode::Repeat } else { wgpu::AddressMode::ClampToEdge };
    Ok(wgpu::SamplerDescriptor {
        label: Some("foliage host sampler"),
        address_mode_u: address,
        address_mode_v: address,
        address_mode_w: address,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: if s.comparison { wgpu::MipmapFilterMode::Nearest } else { wgpu::MipmapFilterMode::Linear },
        lod_min_clamp: 0.0,
        lod_max_clamp: f32::MAX,
        compare: s.comparison.then_some(wgpu::CompareFunction::LessEqual),
        anisotropy_clamp: 1,
        border_color: None,
    })
}

/// Comparison sampler for NULL depth slots. D3D returns 0
/// for comparison samples of a NULL view; compare=Never always returns 0.
pub fn never_comparison_sampler_descriptor() -> wgpu::SamplerDescriptor<'static> {
    wgpu::SamplerDescriptor {
        label: Some("foliage NULL-depth comparison (Never)"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        lod_min_clamp: 0.0,
        lod_max_clamp: f32::MAX,
        compare: Some(wgpu::CompareFunction::Never),
        anisotropy_clamp: 1,
        border_color: None,
    }
}

/// Pinned SourceBank host setter rows (same files and SHA-256 as the
/// terrain setter rows): ambient38 SH, ibl40 day profile, moon36 exposure.
pub const SETTER_ROWS: [(&str, usize, &str); 3] = [
    ("artifacts/synchronous-water/ambient38/source-shader-rows.bin", 144, "8ea6b479783beeb6b969d49706e05de125d45591bbdc75f5ca45f2f68733e6d5"),
    ("artifacts/synchronous-water/ibl40/day-profile.bin", 80, "5ca929e14171d2371845baf29e88c74f0a8d566804cdb7429f1dfb0fb418f23f"),
    ("artifacts/synchronous-water/moon36/camera.bin", 1568, "91b0d8be0e81c5beeca0aa7d1b00bfab81aa5aafbebff015fd79dc60ab4881b8"),
];
pub struct SetterRows {
    pub sh: [u8; 144],
    pub day: [u8; 80],
    pub exposure: [u8; 1568],
}
impl SetterRows {
    /// bank_template: the setter rows produced from the installed game (Blood Moor level biome at
    /// the capture clock, `d2r_map::setter_rows::installed`); every byte the setter reads
    /// equals the retained files. The retained files are no longer opened here.
    pub fn load(root: &Path) -> Result<Self> {
        let r = d2r_map::setter_rows::installed(root)?;
        Ok(Self { sh: r.sh, day: r.day, exposure: r.exposure })
    }
    /// The retained capture files (reference for CPU comparisons only).
    pub fn load_retained(root: &Path) -> Result<Self> {
        let mut rows = Vec::new();
        for (path, n, hash) in SETTER_ROWS {
            let b = std::fs::read(root.join(path)).map_err(err)?;
            if b.len() != n || shader::sha256(&b) != hash {
                return Err("pinned SourceBank45 setter row changed".into());
            }
            rows.push(b);
        }
        Ok(Self {
            sh: rows[0].as_slice().try_into().unwrap(),
            day: rows[1].as_slice().try_into().unwrap(),
            exposure: rows[2].as_slice().try_into().unwrap(),
        })
    }
}

impl Candidate {
    /// Current-frame bank of one Foliage draw. The source host applies its one
    /// per-draw `patch` lambda to every Foliage model (l.188-205); canonical
    /// `patch_map_bank45` is that lambda's body. The unit-light flag
    /// is off (source host default without `D2R_BANK_UNIT_LIGHT`). Bytes
    /// outside the setter rows stay the original bank bytes.
    pub fn current_bank(
        &self,
        draw: usize,
        frame: &crate::standard_rock_component::AuthoredFrame,
        rows: &SetterRows,
    ) -> Result<Vec<u8>> {
        self.check()?;
        let d = self.draws.get(draw).ok_or("Foliage draw index")?;
        let mut bank = vec![0; BANK_BYTES as usize];
        d.bank.read_exact_at(0, &mut bank).map_err(err)?;
        let out = crate::standard_rock_component::patch_map_bank45(&bank, frame, &rows.sh, &rows.day, &rows.exposure, false)
            .map_err(err)?;
        self.check()?;
        Ok(out)
    }

    /// Source caller contract for one stage (0 = VS, 1 = PS) of one draw,
    /// derived from the actual source inventory and the genuine draw owners,
    /// plus the exact typed-NULL descriptor records of the declared slots that
    /// the source host leaves NULL. The contract is evidence for the compiler
    /// lineage; it grants nothing without a sealed caller projection.
    pub fn caller_contract(
        &self,
        stage: usize,
        draw: usize,
        inventory: &shader::SourceInventory,
        grid: &HostGridBytes,
    ) -> Result<FoliageCallerContract> {
        use shader::resource_contract::{CallerContract, RegisterClass, ResourceContract, ResourceContractKind as K};
        self.check()?;
        if stage > 1 {
            return Err("Foliage stage".into());
        }
        let d = self.draws.get(draw).ok_or("Foliage draw index")?;
        // foliage20 1124: stage 0 is the vertex program of the draw's mesh kind (key 1 VS_SHA
        // for raw24 rows, key 0 VS20_SHA for raw20 rows); the PS is the same for both.
        let sha = match (stage, d.foliage20) {
            (0, false) => VS_SHA,
            (0, true) => VS20_SHA,
            _ => PS_SHA,
        };
        if inventory.source.dxbc_sha256 != sha {
            return Err("inventory is not the Foliage original of this stage and draw kind".into());
        }
        let mut resources = Vec::new();
        let mut null_images = Vec::new();
        let mut mismatched_nulls = Vec::new();
        let mut zero_bindings = Vec::new();
        for decl in declarations(inventory)? {
            let (group, binding) = stage_destination(stage, &decl);
            let (class, resource) = match decl.class {
                DeclClass::ConstantBuffer => (RegisterClass::ConstantBuffer, K::ConstantBuffer { bound_bytes: ROOT_BYTES as u32 }),
                DeclClass::Sampler => (RegisterClass::Sampler, K::Sampler { comparison: decl.comparison }),
                DeclClass::ShaderResource => {
                    let srv = &d.srvs[stage * 64 + decl.register as usize];
                    if matches!(srv, Srv::TypedNull(_)) {
                        zero_bindings.push((group, binding, ZeroKey::for_declaration(&decl)?));
                    }
                    let kind = srv_contract(stage, sha, &decl, srv, grid, group, binding, &mut null_images, &mut mismatched_nulls)?;
                    (RegisterClass::ShaderResource, kind)
                }
            };
            resources.push(ResourceContract { class, register: decl.register, space: 0, count: 1, group, binding, resource });
        }
        // The receiving caller binds PS t39 to the directional shadow
        // array, so t39 is neither a host NULL descriptor nor a zero binding.
        if stage == 1 && crate::map_foliage_receiver::receiver_on() {
            null_images.retain(|n| n.original_register != "ps:t39");
            zero_bindings.retain(|(g, b, _)| !resources.iter().any(|r| r.class == RegisterClass::ShaderResource && r.register == 39 && r.group == *g && r.binding == *b));
        }
        self.check()?;
        Ok(FoliageCallerContract {
            contract: CallerContract { revision: shader::resource_contract::RESOURCE_REVISION.into(), resources },
            null_images,
            mismatched_nulls,
            zero_bindings,
        })
    }
}
#[allow(clippy::too_many_arguments)]
fn srv_contract(
    stage: usize,
    sha: &str,
    decl: &Declaration,
    srv: &Srv,
    grid: &HostGridBytes,
    group: u32,
    binding: u32,
    null_images: &mut Vec<shader::caller_projection::NullImageFixture>,
    mismatched_nulls: &mut Vec<u32>,
) -> Result<shader::resource_contract::ResourceContractKind> {
    use shader::resource_contract::{BufferView, ResourceContractKind as K};
    let view = |n: u64, stride: u64, bytes: u64| BufferView {
        source_first_element: 0,
        source_num_elements: n,
        source_stride_bytes: stride,
        source_resource_bytes: bytes,
    };
    let texture = |dim: TexDim, arrayed: bool, sample: Sample| K::Texture {
        dimension: dim.name().into(),
        arrayed,
        multisampled: false,
        sample: sample.name().into(),
    };
    Ok(match (srv, decl.shape) {
        (Srv::HostPointGrid { slot }, shape) => match (*slot, shape) {
            (4, Shape::Structured { stride: 4 }) => K::StructuredBuffer { stride_bytes: 4, view: view(1, 4, 4) },
            (5, Shape::Structured { stride: 1024 }) => {
                K::StructuredBuffer { stride_bytes: 1024, view: view(1, 1024, grid.indices.len() as u64) }
            }
            (8, Shape::TypedFloat4) => K::TypedBuffer {
                format: "R32G32B32A32_FLOAT".into(),
                view: view(grid.t8_elements(), 16, grid.records.len() as u64),
            },
            _ => return Err(format!("host grid t{slot} differs from source declaration {shape:?}")),
        },
        (Srv::Texture { source, .. }, Shape::Texture { dim, arrayed, multisampled: false, sample: sample @ (Sample::Float | Sample::Depth) }) => {
            let v = source.descriptor().view;
            let actual = match v {
                src::TextureView::Texture2d => (TexDim::D2, false),
                src::TextureView::Texture2dArray => (TexDim::D2, true),
                src::TextureView::Texture3d => (TexDim::D3, false),
                src::TextureView::Cube => (TexDim::Cube, false),
            };
            if actual != (dim, arrayed) {
                return Err(format!("source texture t{} view {v:?} differs from declaration", decl.register));
            }
            texture(dim, arrayed, sample)
        }
        (Srv::TypedNull(kind), Shape::Texture { dim, arrayed, multisampled: false, sample: sample @ (Sample::Float | Sample::Depth) }) => {
            let (dimension, layers, matches) = match kind {
                NullKind::Texture2dFloat4 => ("Texture2D", 0, (dim, arrayed) == (TexDim::D2, false)),
                NullKind::CubeFloat4 => ("TextureCube", 0, (dim, arrayed) == (TexDim::Cube, false)),
                NullKind::ArrayFloat4 => ("Texture2DArray", 1, (dim, arrayed) == (TexDim::D2, true)),
                NullKind::Texture3dFloat4 => ("Texture3D", 0, (dim, arrayed) == (TexDim::D3, false)),
                _ => return Err(format!("buffer NULL kind at texture declaration t{}", decl.register)),
            };
            if !matches {
                // Native mismatched-NULL reads are unresolved; never relabel the
                // source descriptor as the declared type.
                mismatched_nulls.push(decl.register);
            }
            null_images.push(shader::caller_projection::NullImageFixture {
                profile: FOLIAGE_PROFILE.into(),
                original_dxbc_sha256: sha.into(),
                group,
                binding,
                original_register: format!("{}:t{}", if stage == 0 { "vs" } else { "ps" }, decl.register),
                api: "D3D12-descriptor-table-null-SRV".into(),
                resource_is_null: true,
                dimension: dimension.into(),
                format: "R32G32B32A32_FLOAT".into(),
                array_layers: layers,
                mip_levels: 1,
                first_array_slice: 0,
                most_detailed_mip: 0,
                shader_component_mapping: DEFAULT_COMPONENT_MAPPING,
                plane_slice: 0,
                resource_min_lod_clamp_bits: 0,
                accepted_host_provenance_sha256: SOURCE_SHA.into(),
                rule_revision: FOLIAGE_NULL_RULE.into(),
            });
            texture(dim, arrayed, sample)
        }
        (_, shape) => return Err(format!("Foliage t{} source/declaration pair unsupported: {shape:?}", decl.register)),
    })
}
pub struct FoliageCallerContract {
    pub contract: shader::resource_contract::CallerContract,
    pub null_images: Vec<shader::caller_projection::NullImageFixture>,
    /// Declared registers whose source NULL kind differs from the declaration.
    pub mismatched_nulls: Vec<u32>,
    /// (group, binding, declared zero resource) for every NULL slot (880a).
    pub zero_bindings: Vec<(u32, u32, ZeroKey)>,
}
impl FoliageCallerContract {
    /// Attempts the compiler-side seal. The canonical compiler has a closed
    /// profile set without Foliage23, so this currently returns its refusal.
    pub fn seal(&self) -> Result<shader::caller_projection::CallerCapability> {
        shader::caller_projection::CallerCapability::seal(FOLIAGE_PROFILE, self.null_images.clone(), None)
    }
}

// ------------------------------------------- per-frame bank worker ----

/// Roots the canonical setter rewrites with the unit-light flag OFF (root
/// decision 880b): VS/PS CB0 normal rows, CB3 camera, CB10 time/exposure,
/// PS CB0/CB1 profile/SH/light rows (roots 14/15). Root 16 changes only when
/// the unit flag is on. Verified exactly against the full setter at spawn.
pub const SETTER_ROOTS: [usize; 7] = [0, 3, 10, 14, 15, 17, 24];
pub const FRAME_ROOT_BYTES: usize = SETTER_ROOTS.len() * ROOT_BYTES as usize;

/// One frame of current setter roots for every draw: draw-major, then the
/// `SETTER_ROOTS` order, 1536 bytes each.
pub struct FrameBanks {
    pub ordinal: u64,
    pub roots: Vec<u8>,
    pub draws: usize,
    pub compute: std::time::Duration,
}
impl FrameBanks {
    pub fn draw_roots(&self, draw: usize) -> &[u8] {
        &self.roots[draw * FRAME_ROOT_BYTES..(draw + 1) * FRAME_ROOT_BYTES]
    }
}
type FrameRequest = (u64, crate::standard_rock_component::AuthoredFrame);
/// Background producer of current setter roots, off the frame thread. The
/// frame thread only posts a request and takes finished results.
pub struct BankWorker {
    requests: Option<std::sync::mpsc::Sender<FrameRequest>>,
    results: std::sync::mpsc::Receiver<Result<FrameBanks>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
/// Setter roots of one chunk of draws for one frame (canonical setter body).
fn compute_chunk(
    originals: &[Arc<[u8]>],
    rows: &SetterRows,
    frame: &crate::standard_rock_component::AuthoredFrame,
    dst: &mut [u8],
) -> Result<()> {
    for (bank, dst) in originals.iter().zip(dst.chunks_mut(FRAME_ROOT_BYTES)) {
        let patched = crate::standard_rock_component::patch_map_bank45(bank, frame, &rows.sh, &rows.day, &rows.exposure, false)
            .map_err(err)?;
        for (i, root) in SETTER_ROOTS.iter().enumerate() {
            let r = root * ROOT_BYTES as usize;
            dst[i * ROOT_BYTES as usize..(i + 1) * ROOT_BYTES as usize].copy_from_slice(&patched[r..r + ROOT_BYTES as usize]);
        }
    }
    Ok(())
}
type PoolJob = Arc<crate::standard_rock_component::AuthoredFrame>;
/// Persistent pool: each thread owns a fixed chunk of draws and its output.
struct Pool {
    jobs: Vec<std::sync::mpsc::Sender<PoolJob>>,
    done: std::sync::mpsc::Receiver<(usize, Result<Vec<u8>>)>,
    threads: Vec<std::thread::JoinHandle<()>>,
    chunk: usize,
}
impl Pool {
    fn new(originals: Arc<Vec<Arc<[u8]>>>, rows: Arc<SetterRows>, threads: usize) -> Result<Self> {
        let chunk = originals.len().div_ceil(threads.max(1)).max(1);
        let (done_tx, done) = std::sync::mpsc::channel();
        let mut jobs = Vec::new();
        let mut handles = Vec::new();
        for (i, start) in (0..originals.len()).step_by(chunk).enumerate() {
            let (tx, rx) = std::sync::mpsc::channel::<PoolJob>();
            let (originals, rows, done_tx) = (originals.clone(), rows.clone(), done_tx.clone());
            let end = (start + chunk).min(originals.len());
            handles.push(
                std::thread::Builder::new()
                    .name(format!("foliage-banks-{i}"))
                    .spawn(move || {
                        let mut out = vec![0; (end - start) * FRAME_ROOT_BYTES];
                        while let Ok(frame) = rx.recv() {
                            let r = compute_chunk(&originals[start..end], &rows, &frame, &mut out).map(|()| out.clone());
                            if done_tx.send((i, r)).is_err() {
                                break;
                            }
                        }
                    })
                    .map_err(err)?,
            );
            jobs.push(tx);
        }
        Ok(Self { jobs, done, threads: handles, chunk })
    }
    fn run(&self, frame: PoolJob, out: &mut [u8]) -> Result<()> {
        for tx in &self.jobs {
            tx.send(frame.clone()).map_err(err)?;
        }
        let mut first = None;
        for _ in 0..self.jobs.len() {
            let (i, r) = self.done.recv().map_err(err)?;
            match r {
                Ok(bytes) => {
                    let at = i * self.chunk * FRAME_ROOT_BYTES;
                    out[at..at + bytes.len()].copy_from_slice(&bytes);
                }
                Err(e) => first = first.or(Some(e)),
            }
        }
        first.map_or(Ok(()), Err)
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        self.jobs.clear();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}
impl BankWorker {
    /// Caches the immutable original banks once and proves on `probe` that
    /// the full canonical setter changes nothing outside `SETTER_ROOTS`.
    pub fn spawn(
        candidate: &Candidate,
        rows: Arc<SetterRows>,
        probe: &crate::standard_rock_component::AuthoredFrame,
        threads: usize,
    ) -> Result<Self> {
        candidate.check()?;
        let mut originals = Vec::with_capacity(candidate.draws.len());
        for d in &candidate.draws {
            let mut bank = vec![0; BANK_BYTES as usize];
            d.bank.read_exact_at(0, &mut bank).map_err(err)?;
            originals.push(Arc::<[u8]>::from(bank));
        }
        for bank in &originals {
            let full = crate::standard_rock_component::patch_map_bank45(bank, probe, &rows.sh, &rows.day, &rows.exposure, false)
                .map_err(err)?;
            for root in (0..28).filter(|r| !SETTER_ROOTS.contains(r)) {
                let r = root * ROOT_BYTES as usize..(root + 1) * ROOT_BYTES as usize;
                if full[r.clone()] != bank[r] {
                    return Err(format!("canonical setter changed root {root} outside SETTER_ROOTS"));
                }
            }
        }
        let draws = originals.len();
        let pool = Pool::new(Arc::new(originals), rows, threads)?;
        let (request_tx, request_rx) = std::sync::mpsc::channel::<FrameRequest>();
        let (result_tx, results) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("foliage-banks".into())
            .spawn(move || {
                let mut buffer = vec![0; draws * FRAME_ROOT_BYTES];
                while let Ok(mut request) = request_rx.recv() {
                    // Coalesce: only the newest pending frame is computed.
                    while let Ok(newer) = request_rx.try_recv() {
                        request = newer;
                    }
                    let started = std::time::Instant::now();
                    let result = pool.run(Arc::new(request.1), &mut buffer).map(|()| FrameBanks {
                        ordinal: request.0,
                        roots: buffer.clone(),
                        draws,
                        compute: started.elapsed(),
                    });
                    if result_tx.send(result).is_err() {
                        break;
                    }
                }
            })
            .map_err(err)?;
        Ok(Self { requests: Some(request_tx), results, thread: Some(thread) })
    }
    pub fn request(&self, ordinal: u64, frame: crate::standard_rock_component::AuthoredFrame) -> Result<()> {
        frame.validate().map_err(err)?;
        self.requests.as_ref().ok_or("bank worker stopped")?.send((ordinal, frame)).map_err(err)
    }
    /// Non-blocking: the newest finished frame, if any.
    pub fn try_take(&self) -> Option<Result<FrameBanks>> {
        let mut last = None;
        while let Ok(r) = self.results.try_recv() {
            last = Some(r);
        }
        last
    }
    pub fn wait(&self) -> Result<FrameBanks> {
        self.results.recv().map_err(err)?
    }
}
impl Drop for BankWorker {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ------------------------------------------ zero SRVs ----

/// A declared SRV that the source host leaves NULL, or
/// whose NULL descriptor type differs from the declaration (t30-t32), binds a
/// shared zero resource of the DECLARED type and view dimension. D3D NULL SRV
/// reads return 0 regardless of type, so a zero texel is faithful for ordinary
/// loads/samples. One caveat stays unresolved: a comparison sample of a NULL
/// SRV returns 0 in D3D, but a zero-depth texel compared LESS_EQUAL returns 1
/// when the reference is <= 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ZeroKey {
    pub dim: ZeroDim,
    pub depth: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ZeroDim {
    D2,
    D2Array,
    Cube,
    D3,
}
impl ZeroKey {
    pub fn for_declaration(d: &Declaration) -> Result<Self> {
        let Shape::Texture { dim, arrayed, multisampled: false, sample } = d.shape else {
            return Err(format!("zero SRV for non-texture declaration t{}", d.register));
        };
        let dim = match (dim, arrayed) {
            (TexDim::D2, false) => ZeroDim::D2,
            (TexDim::D2, true) => ZeroDim::D2Array,
            (TexDim::Cube, false) => ZeroDim::Cube,
            (TexDim::D3, false) => ZeroDim::D3,
            _ => return Err(format!("zero SRV dimension unsupported t{}", d.register)),
        };
        let depth = match sample {
            Sample::Float => false,
            Sample::Depth => true,
            _ => return Err(format!("zero SRV sample kind unsupported t{}", d.register)),
        };
        Ok(Self { dim, depth })
    }
}

// --------------------------------------------- original OIT resolve ----

/// Original transparent resolve pair used by the source host after the
/// Foliage23 pass (source_foliage_resolve23.h): composes accumulation and
/// revealage into the HDR target. A separate stage domain; not drawn here.
pub const RESOLVE_VS: (&str, &str, u64) = (
    "artifacts/blizzard-worker/weighted-mrt01/shaders/vs_transparent_resolve-0.dxbc",
    "a23789185ad92ecd1f4fda84538b3e114498e0d3d68da36dcff0c3a81ca9a177",
    428,
);
pub const RESOLVE_PS: (&str, &str, u64) = (
    "artifacts/blizzard-worker/weighted-mrt01/shaders/ps_transparent_resolve-0.dxbc",
    "37c94a4e28eae010f720e258267f9035b8b9fcfe83c3ffa5486eadddfac4364c",
    756,
);
pub struct ResolveStages {
    pub vertex: shader::SourceShader,
    pub pixel: shader::SourceShader,
}
impl ResolveStages {
    pub fn load(root: &Path) -> Result<Self> {
        let read = |(path, hash, n): (&str, &str, u64), stage| -> Result<shader::SourceShader> {
            let id = shader::SourceIdentity {
                path: path.into(),
                resource_sha256: hash.into(),
                resource_bytes: n,
                offset: 0,
                byte_count: n,
                dxbc_sha256: hash.into(),
                stage,
            };
            shader::extract_original(&id, |p| Ok(std::fs::read(root.join(p))?)).map_err(err)
        };
        // arrow GameFiles: the original resolve pair from the installed storage
        // (single-permutation resources; the captured hash is a cache identity only).
        if d2r_assets::gamefiles::active().is_some() {
            let pick = |res: &str, (_, hash, _): (&str, &str, u64), stage| -> Result<shader::SourceShader> {
                let code = d2r_assets::gamefiles::shader_permutation(res, 0).map_err(|e| e.0)?;
                let h = shader::sha256(&code);
                if h != hash {
                    eprintln!("map_foliage: {res}: installed DXBC differs from the 3.3.93847 identity (cache key only)");
                }
                let id = shader::SourceIdentity { path: res.into(), resource_sha256: h.clone(), resource_bytes: code.len() as u64, offset: 0, byte_count: code.len() as u64, dxbc_sha256: h, stage };
                shader::extract_original(&id, |_| Ok(code.clone())).map_err(err)
            };
            return Ok(Self {
                vertex: pick("data/hd/shaders/vs_transparent_resolve.bin", RESOLVE_VS, shader::Stage::Vertex)?,
                pixel: pick("data/hd/shaders/ps_transparent_resolve.bin", RESOLVE_PS, shader::Stage::Fragment)?,
            });
        }
        Ok(Self { vertex: read(RESOLVE_VS, shader::Stage::Vertex)?, pixel: read(RESOLVE_PS, shader::Stage::Fragment)? })
    }
}

pub const RESOLVE_PROFILE: &str = "original-foliage23-oit-resolve-source-host-v1";
/// Source host resolve constants (source_foliage_resolve23.h): 64 floats with
/// cb[12]=cb[13]=1 (VS CB3 row 3 xy scale), all others 0.
pub fn resolve_constants() -> [u8; 256] {
    let mut cb = [0u8; 256];
    for i in [12, 13] {
        cb[i * 4..i * 4 + 4].copy_from_slice(&1f32.to_le_bytes());
    }
    cb
}
/// Source host full-screen quad: (x, y, z, u, v) x 6, stride 20; ATTR0 xyz at
/// 0, ATTR3 uv at 12 (ATTR1/ATTR2 are declared, unread aliases at 0).
pub const RESOLVE_QUAD: [f32; 30] =
    [-1., 1., 0., 0., 0., 1., 1., 0., 1., 0., -1., -1., 0., 0., 1., -1., -1., 0., 0., 1., 1., 1., 0., 1., 0., 1., -1., 0., 1., 1.];
impl ResolveStages {
    /// Caller contracts of the resolve pair from the actual inventories: CB
    /// roots bound at the source host's 256 bytes, PS t10-t13 2D float views
    /// (base copy, sum, transmission, zero additive) and s0.
    pub fn contracts(&self) -> Result<(shader::resource_contract::CallerContract, shader::resource_contract::CallerContract)> {
        use shader::resource_contract::{CallerContract, RegisterClass, ResourceContract, ResourceContractKind as K};
        let build = |source: &shader::SourceShader, stage: usize| -> Result<CallerContract> {
            let inv = shader::inspect_source(source).map_err(err)?;
            let mut resources = Vec::new();
            for d in declarations(&inv)? {
                let (group, binding) = stage_destination(stage, &d);
                let (class, resource) = match (d.class, d.shape) {
                    (DeclClass::ConstantBuffer, _) => (RegisterClass::ConstantBuffer, K::ConstantBuffer { bound_bytes: 256 }),
                    (DeclClass::Sampler, _) => (RegisterClass::Sampler, K::Sampler { comparison: d.comparison }),
                    (DeclClass::ShaderResource, Shape::Texture { dim: TexDim::D2, arrayed: false, multisampled: false, sample: Sample::Float }) => (
                        RegisterClass::ShaderResource,
                        K::Texture { dimension: "d2".into(), arrayed: false, multisampled: false, sample: "float".into() },
                    ),
                    _ => return Err(format!("resolve declaration unsupported {d:?}")),
                };
                resources.push(ResourceContract { class, register: d.register, space: 0, count: 1, group, binding, resource });
            }
            Ok(CallerContract { revision: shader::resource_contract::RESOURCE_REVISION.into(), resources })
        };
        Ok((build(&self.vertex, 0)?, build(&self.pixel, 1)?))
    }
    /// Ordinary (non-precise) original pair preparation through the compiler.
    pub fn prepare(&self, backend: &str) -> Result<shader::PreparedGraphics> {
        let (v, p) = self.contracts()?;
        shader::prepare_graphics_pair(RESOLVE_PROFILE, &self.vertex, &self.pixel, &v, &p, &draw_contract(), &target_contract(backend), None)
            .map_err(err)
    }
}

// ------------------------------------- step 3: compiler lineage linkage ----

/// Draw/target contracts in the established iridia convention (draw words at
/// group 0 binding 127; VS group 0, PS group 1; 1536-byte uniform roots).
pub fn draw_contract() -> shader::stage_link::DrawContract {
    shader::stage_link::DrawContract {
        revision: shader::stage_link::DRAW_REVISION.into(),
        topology: "triangle-list".into(),
        base_group: 0,
        base_binding: 127,
    }
}
pub fn target_contract(backend: &str) -> shader::TargetContract {
    shader::TargetContract {
        revision: "d2r-iridia50-target-v1".into(),
        backend: backend.into(),
        max_bind_groups: 3,
        max_bindings_per_bind_group: 128,
        max_uniform_buffer_binding_size: ROOT_BYTES,
        max_storage_buffer_binding_size: 134_217_728,
        compute: None,
    }
}
fn blend_factor(f: Factor) -> wgpu::BlendFactor {
    match f {
        Factor::Zero => wgpu::BlendFactor::Zero,
        Factor::One => wgpu::BlendFactor::One,
        Factor::SrcColor => wgpu::BlendFactor::Src,
        Factor::OneMinusSrcAlpha => wgpu::BlendFactor::OneMinusSrcAlpha,
    }
}
/// wgpu form of the exact source OIT pipeline state (source_foliage23.h
/// l.169-176): two Rgba16Float targets with the `OIT` factors, ADD, full
/// writes; D32Float LessEqual read-only depth; triangle list, no cull, depth
/// clip on. Vertex locations come from the prepared VS interface, not here.
/// The source host draws forward depth; the streamed-map hosts draw the original
/// reversed-Z convention and use [`PipelineState::reversed_depth`] (878d).
pub struct PipelineState {
    pub targets: [wgpu::ColorTargetState; 2],
    pub depth: wgpu::DepthStencilState,
    pub primitive: wgpu::PrimitiveState,
    /// (semantic index, format, byte offset) of the vertex stream (raw24; raw20 for
    /// [`pipeline_state20`]).
    pub vertex: Vec<(u32, wgpu::VertexFormat, u64)>,
    /// light1124 foliage20: the vertex stream stride (24 raw24, 20 raw20).
    pub stride: u64,
}
impl PipelineState {
    /// The same depth test under the reversed-Z convention (LessEqual -> GreaterEqual).
    pub fn reversed_depth(mut self) -> Self {
        self.depth.depth_compare = self.depth.depth_compare.map(|c| match c {
            wgpu::CompareFunction::LessEqual => wgpu::CompareFunction::GreaterEqual,
            wgpu::CompareFunction::Less => wgpu::CompareFunction::Greater,
            c => c,
        });
        self
    }
}
pub fn pipeline_state() -> PipelineState {
    pipeline_state_with(crate::map_terrain::scene_depth_format())
}
pub fn pipeline_state_with(depth: wgpu::TextureFormat) -> PipelineState {
    state_with(depth, &raw24_attributes(), 24)
}
/// light1124 foliage20: the same original state (targets, blend, depth, primitive) for the
/// stride-20 Foliage draws: only the vertex stream differs (raw20, stride 20).
pub fn pipeline_state20() -> PipelineState {
    pipeline_state20_with(crate::map_terrain::scene_depth_format())
}
pub fn pipeline_state20_with(depth: wgpu::TextureFormat) -> PipelineState {
    state_with(depth, &raw20_attributes(), 20)
}
fn state_with(depth: wgpu::TextureFormat, attributes: &[src::Attribute], stride: u64) -> PipelineState {
    let target = |b: Blend| wgpu::ColorTargetState {
        format: wgpu::TextureFormat::Rgba16Float,
        blend: Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: blend_factor(b.src_color),
                dst_factor: blend_factor(b.dst_color),
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: blend_factor(b.src_alpha),
                dst_factor: blend_factor(b.dst_alpha),
                operation: wgpu::BlendOperation::Add,
            },
        }),
        write_mask: wgpu::ColorWrites::ALL,
    };
    let vertex = attributes.iter().map(|a| {
        let format = match a.format {
            src::VertexFormat::Snorm16x4 => wgpu::VertexFormat::Snorm16x4,
            src::VertexFormat::Snorm8x4 => wgpu::VertexFormat::Snorm8x4,
            src::VertexFormat::Unorm8x4 => wgpu::VertexFormat::Unorm8x4,
            src::VertexFormat::Float16x2 => wgpu::VertexFormat::Float16x2,
            _ => unreachable!("raw24/raw20 layouts are fixed"),
        };
        (a.semantic_index, format, u64::from(a.offset))
    }).collect();
    PipelineState {
        targets: [target(OIT[0]), target(OIT[1])],
        depth: wgpu::DepthStencilState {
            format: depth,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            unclipped_depth: false,
            ..Default::default()
        },
        vertex,
        stride,
    }
}
/// Precise VS payload from the compiler lineage (SPIR-V carrier). WGSL can
/// not carry its arithmetic controls.
#[cfg(feature = "map-foliage-precise")]
pub struct PreciseStage {
    pub words: Arc<[u32]>,
    pub payload_sha256: String,
    pub receipt_records: usize,
}
#[cfg(feature = "map-foliage-precise")]
impl OriginalStages {
    pub fn precise_vertex(&self) -> Result<PreciseStage> {
        let p = shader::prepare_precise_spirv(&self.vertex).map_err(err)?;
        p.validate_payload(p.words())?;
        Ok(PreciseStage {
            words: Arc::from(p.words()),
            payload_sha256: p.payload_sha256().into(),
            receipt_records: p.receipt().records().len(),
        })
    }
}
impl OriginalStages {
    /// Actual VS declaration inventory; requires a lineage that lifts the VS.
    pub fn vertex_inventory(&self) -> Result<shader::SourceInventory> {
        shader::inspect_source(&self.vertex).map_err(err)
    }
    /// foliage20 1124: declaration inventory of the stride-20 vertex program (key 0).
    pub fn vertex20_inventory(&self) -> Result<shader::SourceInventory> {
        shader::inspect_source(self.vertex20()?).map_err(err)
    }
    /// The vertex program of a draw kind: key 1 (raw24) or key 0 (raw20).
    pub fn vertex_of(&self, foliage20: bool) -> Result<&shader::SourceShader> {
        if foliage20 {
            self.vertex20()
        } else {
            Ok(&self.vertex)
        }
    }
}
/// Result of one original pair preparation attempt. Never a draw permit.
pub struct PairAttempt {
    pub vertex_contract: FoliageCallerContract,
    pub pixel_contract: FoliageCallerContract,
    pub seal: Result<()>,
    pub prepared: Result<shader::PreparedGraphics>,
}
impl Candidate {
    /// Links and prepares the original VS/PS pair through the compiler-883
    /// Foliage23 profile: `FoliageCapability::seal` over the source pair,
    /// the 12 source-host NULL records and the consumed host t4 bytes, then
    /// `prepare_foliage_graphics` with the VS contract and the PHYSICAL PS
    /// contract. The returned fragment contract is the projected one.
    ///
    /// foliage20 1124: the vertex program is the one of the draw's mesh kind
    /// (`Draw::foliage20`): VS key 1 for raw24 rows, VS key 0 (`VS20_SHA`) for raw20 rows.
    /// The PS, its contract and the shared light layout are the same for both.
    #[cfg(feature = "map-foliage-precise")]
    pub fn prepare_pair(&self, draw: usize, grid: &HostGridBytes, backend: &str) -> Result<PairAttempt> {
        use shader::caller_projection::foliage_policy::FoliageCapability;
        let foliage20 = self.draws.get(draw).ok_or("Foliage draw index")?.foliage20;
        let vertex = self.stages.vertex_of(foliage20)?;
        let inventory = if foliage20 { self.stages.vertex20_inventory()? } else { self.stages.vertex_inventory()? };
        let vertex_contract = self.caller_contract(0, draw, &inventory, grid)?;
        let pixel_contract = self.caller_contract(1, draw, self.stages.pixel_inventory()?, grid)?;
        // 894c: a grid with unit lights (t4 >> 24, original lightMask 19) is sealed over its
        // t5 offset row and t8 records, which must keep t33 unobserved (outdoor slot -1).
        let cap = if u32::from_le_bytes(grid.count) >> 24 != 0 {
            FoliageCapability::seal_unit_lights(vertex, &self.stages.pixel, pixel_contract.null_images.clone(), &grid.count, &grid.indices, &grid.records)
        } else {
            FoliageCapability::seal(vertex, &self.stages.pixel, pixel_contract.null_images.clone(), &grid.count)
        }
        .map_err(err);
        let prepared = match &cap {
            Ok(cap) => shader::prepare_foliage_graphics(
                vertex,
                &self.stages.pixel,
                &vertex_contract.contract,
                &pixel_contract.contract,
                &draw_contract(),
                &target_contract(backend),
                cap,
            )
            .map_err(err),
            Err(e) => Err(format!("Foliage23 seal: {e}")),
        };
        Ok(PairAttempt { seal: cap.map(|_| ()), vertex_contract, pixel_contract, prepared })
    }
}

#[cfg(test)]
#[path = "map_foliage_tests.rs"]
mod tests;
