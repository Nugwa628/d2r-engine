//! Original map grass stage domains for the streamed map (owner 881).
//!
//! This module admits only what the original DXBC stages and the reference host state prove:
//! the source triangle-strip draw domain, the lighting interface carrier that replaces the
//! reference host's authored pass-through GS, and the lighting/visibility resource domains.
//! It never edits shader math, relabels topology or supplies replacement shaders. Compiler
//! refusals are carried as exact records ([`CompilerRefusal`]) until the owning compiler admits
//! them; nothing here is a draw permit.
use crate::map_draw::{OriginalProgram, Program, ResourceRequirement, Slot};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub type Result<T> = std::result::Result<T, String>;

// ----------------------------------------------------------------------------------------------
// Bounded original DXBC reader: container, ISGN/OSGN signatures and SHEX declarations/opcodes.

/// D3D_NAME system-value codes used by the admission rules.
pub mod system_value {
    pub const UNDEFINED: u32 = 0;
    pub const POSITION: u32 = 1;
    pub const VERTEX_ID: u32 = 6;
    pub const PRIMITIVE_ID: u32 = 7;
    pub const INSTANCE_ID: u32 = 8;
    pub const IS_FRONT_FACE: u32 = 9;
    pub const SAMPLE_INDEX: u32 = 10;
}
/// D3D10_SB opcodes used by the admission rules.
pub mod opcode {
    pub const LD: u32 = 45;
    pub const CUSTOMDATA: u32 = 53;
    pub const RESINFO: u32 = 61;
    pub const SAMPLE_C_LZ: u32 = 71;
    pub const SAMPLE_L: u32 = 72;
    pub const SAMPLE_D: u32 = 73;
    pub const DCL_RESOURCE: u32 = 88;
    pub const DCL_CONSTANT_BUFFER: u32 = 89;
    pub const DCL_SAMPLER: u32 = 90;
    pub const DCL_INPUT_PS: u32 = 98;
    pub const DCL_INPUT_PS_SGV: u32 = 99;
    pub const DCL_INPUT_PS_SIV: u32 = 100;
    pub const LOD: u32 = 108;
    pub const GATHER4: u32 = 109;
    pub const SAMPLE_POS: u32 = 110;
    pub const SAMPLE_INFO: u32 = 111;
    pub const BUFINFO: u32 = 121;
    pub const GATHER4_C: u32 = 126;
    pub const GATHER4_PO: u32 = 127;
    pub const GATHER4_PO_C: u32 = 128;
    pub const DCL_UAV_RAW: u32 = 157;
    pub const DCL_UAV_STRUCTURED: u32 = 158;
    pub const DCL_RESOURCE_RAW: u32 = 161;
    pub const DCL_RESOURCE_STRUCTURED: u32 = 162;
    pub const IMM_ATOMIC_IADD: u32 = 180;
    /// Raw/structured UAV loads/stores and every atomic (ld_raw/store_raw, atomic_and .. imm_atomic_umin).
    pub const RAW_UAV_ACCESS: &[u32] = &[165, 166, 169, 170, 171, 172, 173, 174, 175, 176, 177, 178, 179, 180, 181, 182, 183, 184, 185, 186, 187, 188, 189];
    /// Instructions whose result depends on a bound view's existence/extent, not only on its texels.
    pub const VIEW_QUERIES: &[u32] = &[RESINFO, LOD, GATHER4, SAMPLE_POS, SAMPLE_INFO, BUFINFO, GATHER4_C, GATHER4_PO, GATHER4_PO_C];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderStage { Pixel, Vertex, Geometry, Hull, Domain, Compute }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureElement { pub name: String, pub index: u32, pub system_value: u32, pub component_type: u32, pub register: u32, pub mask: u8, pub rw_mask: u8 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceDimension { Buffer, Texture2d, Texture2dArray, Texture3d, TextureCube, Raw, Structured { stride: u32 }, Other(u32) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Declaration {
    ConstantBuffer { register: u32, vectors: u32 },
    Sampler { register: u32, comparison: bool },
    Resource { register: u32, dimension: ResourceDimension },
    Uav { register: u32, structured_stride: Option<u32> },
}

/// Facts read from one authenticated original DXBC container.
#[derive(Clone, Debug)]
pub struct Dxbc {
    pub sha256: [u8; 32],
    pub stage: ShaderStage,
    pub inputs: Vec<SignatureElement>,
    pub outputs: Vec<SignatureElement>,
    pub declarations: Vec<Declaration>,
    pub opcodes: BTreeSet<u32>,
    /// Pixel input registers declared with constant (nointerpolation) interpolation.
    pub flat_registers: BTreeSet<u32>,
    pub opcode_counts: std::collections::BTreeMap<u32, u32>,
}

fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    b.get(at..at + 4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).ok_or_else(|| "DXBC bounds".to_string())
}

fn signature(chunk: &[u8]) -> Result<Vec<SignatureElement>> {
    let count = u32_at(chunk, 0)? as usize;
    if count > 64 || u32_at(chunk, 4)? != 8 { return Err("signature header".into()); }
    (0..count).map(|i| {
        let at = 8 + 24 * i;
        let name_at = u32_at(chunk, at)? as usize;
        let tail = chunk.get(name_at..).ok_or("signature name bounds")?;
        let end = tail.iter().position(|c| *c == 0).ok_or("unterminated semantic")?;
        let name = std::str::from_utf8(&tail[..end]).map_err(|_| "semantic utf8")?.to_string();
        let mask = *chunk.get(at + 20).ok_or("signature bounds")?;
        let rw_mask = *chunk.get(at + 21).ok_or("signature bounds")?;
        Ok(SignatureElement { name, index: u32_at(chunk, at + 4)?, system_value: u32_at(chunk, at + 8)?, component_type: u32_at(chunk, at + 12)?, register: u32_at(chunk, at + 16)?, mask, rw_mask })
    }).collect()
}

/// Reads one operand with immediate32 indices; returns (indices, next token position).
fn operand(t: &[u32], mut at: usize) -> Result<(Vec<u32>, usize)> {
    let tok = *t.get(at).ok_or("operand bounds")?;
    at += 1;
    if tok >> 31 != 0 { at += 1; }
    let dims = ((tok >> 20) & 3) as usize;
    let mut idx = Vec::with_capacity(dims);
    for d in 0..dims {
        if (tok >> (22 + 3 * d)) & 7 != 0 { return Err("non-immediate declaration index".into()); }
        idx.push(*t.get(at).ok_or("operand index bounds")?);
        at += 1;
    }
    Ok((idx, at))
}

type Body = (ShaderStage, Vec<Declaration>, BTreeSet<u32>, BTreeSet<u32>, std::collections::BTreeMap<u32, u32>);
fn shex(chunk: &[u8]) -> Result<Body> {
    if chunk.len() % 4 != 0 || chunk.len() < 8 { return Err("SHEX extent".into()); }
    let t: Vec<u32> = chunk.chunks_exact(4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect();
    let stage = match t[0] >> 16 { 0 => ShaderStage::Pixel, 1 => ShaderStage::Vertex, 2 => ShaderStage::Geometry, 3 => ShaderStage::Hull, 4 => ShaderStage::Domain, 5 => ShaderStage::Compute, _ => return Err("SHEX program type".into()) };
    if t[1] as usize != t.len() { return Err("SHEX declared length".into()); }
    let (mut at, mut decls, mut ops, mut flat, mut counts) = (2usize, Vec::new(), BTreeSet::new(), BTreeSet::new(), std::collections::BTreeMap::new());
    while at < t.len() {
        let tok = t[at];
        let op = tok & 0x7ff;
        let len = if op == opcode::CUSTOMDATA { *t.get(at + 1).ok_or("customdata bounds")? as usize } else { ((tok >> 24) & 0x7f) as usize };
        if len == 0 || at + len > t.len() { return Err("SHEX instruction length".into()); }
        let body = &t[..at + len];
        let mut first = at + 1;
        if op != opcode::CUSTOMDATA {
            // Extended opcode tokens precede the operands.
            let mut ext = tok;
            while ext >> 31 != 0 { ext = *body.get(first).ok_or("extended opcode bounds")?; first += 1; }
        }
        match op {
            opcode::DCL_CONSTANT_BUFFER => { let (i, _) = operand(body, first)?; if i.len() != 2 { return Err("CB declaration".into()); } decls.push(Declaration::ConstantBuffer { register: i[0], vectors: i[1] }); }
            opcode::DCL_SAMPLER => { let (i, _) = operand(body, first)?; decls.push(Declaration::Sampler { register: *i.first().ok_or("sampler declaration")?, comparison: (tok >> 11) & 0xf == 1 }); }
            opcode::DCL_RESOURCE => {
                let (i, _) = operand(body, first)?;
                let dimension = match (tok >> 11) & 0x1f { 1 => ResourceDimension::Buffer, 3 => ResourceDimension::Texture2d, 5 => ResourceDimension::Texture3d, 6 => ResourceDimension::TextureCube, 8 => ResourceDimension::Texture2dArray, d => ResourceDimension::Other(d) };
                decls.push(Declaration::Resource { register: *i.first().ok_or("resource declaration")?, dimension });
            }
            opcode::DCL_RESOURCE_RAW => { let (i, _) = operand(body, first)?; decls.push(Declaration::Resource { register: *i.first().ok_or("raw declaration")?, dimension: ResourceDimension::Raw }); }
            opcode::DCL_RESOURCE_STRUCTURED => { let (i, next) = operand(body, first)?; decls.push(Declaration::Resource { register: *i.first().ok_or("structured declaration")?, dimension: ResourceDimension::Structured { stride: *body.get(next).ok_or("structured stride")? } }); }
            opcode::DCL_INPUT_PS | opcode::DCL_INPUT_PS_SGV | opcode::DCL_INPUT_PS_SIV => { let (i, _) = operand(body, first)?; if (tok >> 11) & 0xf == 1 { flat.insert(*i.first().ok_or("input declaration")?); } }
            opcode::DCL_UAV_RAW => { let (i, _) = operand(body, first)?; decls.push(Declaration::Uav { register: *i.first().ok_or("UAV declaration")?, structured_stride: None }); }
            opcode::DCL_UAV_STRUCTURED => { let (i, next) = operand(body, first)?; decls.push(Declaration::Uav { register: *i.first().ok_or("UAV declaration")?, structured_stride: Some(*body.get(next).ok_or("UAV stride")?) }); }
            _ => {}
        }
        ops.insert(op);
        *counts.entry(op).or_insert(0u32) += 1;
        at += len;
    }
    Ok((stage, decls, ops, flat, counts))
}

impl Dxbc {
    /// Parses an authenticated original container. Refuses anything it cannot bound exactly.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 36 || bytes.len() > 2 * 1024 * 1024 || &bytes[..4] != b"DXBC" || u32_at(bytes, 24)? as usize != bytes.len() { return Err("DXBC container".into()); }
        let n = u32_at(bytes, 28)? as usize;
        if n > 128 { return Err("DXBC chunk count".into()); }
        let (mut inputs, mut outputs, mut body) = (None, None, None);
        for i in 0..n {
            let at = u32_at(bytes, 32 + 4 * i)? as usize;
            let size = u32_at(bytes, at + 4)? as usize;
            let chunk = bytes.get(at + 8..at + 8 + size).ok_or("DXBC chunk span")?;
            match bytes.get(at..at + 4) {
                Some(b"ISGN") => { if inputs.replace(signature(chunk)?).is_some() { return Err("duplicate ISGN".into()); } }
                Some(b"OSGN") => { if outputs.replace(signature(chunk)?).is_some() { return Err("duplicate OSGN".into()); } }
                Some(b"SHEX") | Some(b"SHDR") => { if body.replace(shex(chunk)?).is_some() { return Err("duplicate shader body".into()); } }
                Some(b"ISG1") | Some(b"OSG1") | Some(b"OSG5") | Some(b"PCSG") => return Err("unsupported signature variant".into()),
                _ => {}
            }
        }
        let (stage, declarations, opcodes, flat_registers, opcode_counts) = body.ok_or("missing shader body")?;
        Ok(Self { sha256: Sha256::digest(bytes).into(), stage, inputs: inputs.ok_or("missing ISGN")?, outputs: outputs.ok_or("missing OSGN")?, declarations, opcodes, flat_registers, opcode_counts })
    }
    pub fn from_original(p: &OriginalProgram) -> Result<Self> {
        let d = Self::parse(p.original_dxbc())?;
        if d.sha256 != p.sha256 { return Err("original program identity".into()); }
        Ok(d)
    }
    fn consumed_inputs(&self) -> impl Iterator<Item = &SignatureElement> { self.inputs.iter().filter(|e| e.rw_mask != 0) }
}

fn hex(s: &str) -> [u8; 32] { std::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()) }
pub const VS_SHA256: &str = "b39b1faa0603830f5f4f76315a63edba35c6f57829be9c321caff66bc245c1fa";
pub const VISIBILITY_SHA256: &str = "e76a442eff51bd6cf6b7d5cdba93f31f4c9f82a7a7eda250491785daf3dcfd99";
pub const LIGHTING_SHA256: &str = "332a05da3da2717fcca68ae5dacde3beeee3e7412d39a21bf0e6727188495ae3";

// ----------------------------------------------------------------------------------------------
// Compiler boundary records. These are exact refusals reported to root; never bypassed here.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilerRefusal { pub site: &'static str, pub message: &'static str, pub proposal: &'static str }

pub const TOPOLOGY_REFUSAL: CompilerRefusal = CompilerRefusal {
    site: "crates/d2r-shader-iridia/src/stage_link.rs apply_draw_inner (line 67) and check_link (line 304)",
    message: "Unsupported(\"unsupported draw revision/topology\")",
    proposal: "admit \"triangle-strip\" for non-indexed draws with the unchanged first-instance normalization and the same semantic link checks; the stage modules are topology-independent",
};
pub const LIGHTING_LINK_REFUSAL: CompilerRefusal = CompilerRefusal {
    site: "graphics.rs prepare_controlled_graphics -> stage_link::link_payload_pair -> precision_carrier::prepare_spirv(VS, feeds: lighting PS interface)",
    message: "Unsupported(\"the pipeline cannot take this program: the lowered module: Type [13] 'Out' is invalid: Structure member[3] at 28 overlaps the previous member\")",
    proposal: "exclude consumer inputs with used == false (read mask 0) from the producer output layout, as check_link already excludes them from linkage",
};
pub const STANDALONE_LOD_REFUSAL: CompilerRefusal = CompilerRefusal {
    site: "lib.rs prepare_precise_spirv (single stage) does not run sample_lod::repair_exact_lod",
    message: "Unsupported(\"invalid program: module: Entry point main at Fragment is invalid: Expression [5713] is invalid: Sample level (exact) type [5710] has an invalid type\")",
    proposal: "none required for drawing: the controlled pair path already applies the receipted depth-exact-positive-zero-integer-handle-v2 pass; optionally run the same pass in prepare_precise_spirv",
};

// ----------------------------------------------------------------------------------------------
// Step 2: source triangle-strip draw domain.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndirectKind { Draw, DrawIndexed }
/// Host indirect argument layout and the words the host writes before placement increments
/// InstanceCount. D3D12_DRAW_ARGUMENTS and wgpu DrawIndirectArgs share the same 16-byte order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndirectLayout { pub kind: IndirectKind, pub stride: u32, pub reset: [u32; 4] }
/// Reference host (`source_grass_runtime.h`): DRAW signature, stride 16, reset `{11,0,0,0}`.
/// Native game provenance of these words is unresolved.
pub const REFERENCE_HOST_INDIRECT: IndirectLayout = IndirectLayout { kind: IndirectKind::Draw, stride: 16, reset: [11, 0, 0, 0] };

/// Source facts established by inspecting a specific original VS.
/// The admission is limited to that exact SHA.
pub const VS_FLAT_OUTPUTS_INSTANCE_UNIFORM: &[(&str, &str)] = &[(VS_SHA256, "o2.xyzw are written only from SV_InstanceID and records loaded at index SV_InstanceID")];

#[derive(Clone, Debug)]
pub struct StripAdmission {
    pub primitive: wgpu::PrimitiveState,
    /// Value the compiler's existing D3D first-instance transport must carry (instance_index - 0).
    pub first_instance: u32,
    pub reset_vertices_per_instance: u32,
    pub indirect_stride: u32,
    pub facts: Vec<&'static str>,
    pub compiler: CompilerRefusal,
}

/// Proves the source strip draw is topology-faithful under wgpu without changing any stage.
pub fn admit_strip(vs: &Dxbc, pixels: &[&Dxbc], layout: IndirectLayout) -> Result<StripAdmission> {
    use system_value as sv;
    if vs.stage != ShaderStage::Vertex || pixels.is_empty() || pixels.iter().any(|p| p.stage != ShaderStage::Pixel) { return Err("strip domain requires one VS and pixel stages".into()); }
    let mut vin: Vec<u32> = vs.inputs.iter().map(|e| e.system_value).collect();
    vin.sort();
    if vin != [sv::VERTEX_ID, sv::INSTANCE_ID] { return Err("strip domain requires a VS fed only by SV_VertexID/SV_InstanceID (no input-assembler buffers)".into()); }
    for p in pixels {
        if p.consumed_inputs().any(|e| matches!(e.system_value, sv::PRIMITIVE_ID | sv::IS_FRONT_FACE | sv::SAMPLE_INDEX)) { return Err("pixel stage reads primitive id/front face/sample index: strip/list or winding equivalence unproved".into()); }
        // Integer varyings are always flat; float varyings are flat when declared constant.
        let flat_consumed = p.consumed_inputs().any(|e| e.system_value == sv::UNDEFINED && (e.component_type != 3 || p.flat_registers.contains(&e.register)));
        if flat_consumed && !VS_FLAT_OUTPUTS_INSTANCE_UNIFORM.iter().any(|(h, _)| hex(h) == vs.sha256) { return Err("integer varyings consumed from a VS whose instance uniformity was not inspected: provoking-vertex equivalence unproved".into()); }
    }
    if layout.kind != IndirectKind::Draw || layout.stride != 16 { return Err("strip domain requires non-indexed 16-byte draw arguments (no strip index format/restart)".into()); }
    if layout.reset[2] != 0 { return Err("nonzero StartVertexLocation is unresolved".into()); }
    if layout.reset[3] != 0 { return Err("nonzero StartInstanceLocation requires INDIRECT_FIRST_INSTANCE and a GPU-side transport; unresolved".into()); }
    Ok(StripAdmission {
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            strip_index_format: None,
            // Source CullMode NONE and no pixel stage reads SV_IsFrontFace: winding is unobservable.
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            // Source DepthClipEnable TRUE.
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        first_instance: layout.reset[3],
        reset_vertices_per_instance: layout.reset[0],
        indirect_stride: layout.stride,
        facts: vec![
            "VS reads only SV_VertexID/SV_InstanceID: no vertex buffers, no index buffer, no strip restart index",
            "strips restart per instance in both D3D12 and WebGPU",
            "no pixel stage reads SV_PrimitiveID, SV_IsFrontFace or SV_SampleIndex",
            "consumed integer (flat) varyings are instance-uniform for this VS: provoking vertex is unobservable",
            "D3D12_DRAW_ARGUMENTS and wgpu DrawIndirectArgs have the same 16-byte word order; StartInstance 0",
        ],
        compiler: TOPOLOGY_REFUSAL,
    })
}

// ----------------------------------------------------------------------------------------------
// Step 3: lighting interface carrier for the reference host's authored pass-through GS.

/// The reference host's GS (`source_grass_shade45.h`) is authored, not game data: for each input
/// strip triangle it emits the same three clip positions and zero TEXCOORD0/1. Its only effect is
/// signature adaptation. The faithful wgpu equivalent is a direct VS->PS link of SV_Position with
/// the unread pixel inputs elided; no compute expansion or vertex pulling is required.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LightingInterfaceCarrier {
    pub linked_position_register: u32,
    pub elided_unread_inputs: Vec<(String, u32)>,
    pub facts: Vec<&'static str>,
    pub compiler: CompilerRefusal,
}

pub fn lighting_interface_carrier(vs: &Dxbc, lighting: &Dxbc) -> Result<LightingInterfaceCarrier> {
    use system_value as sv;
    if vs.stage != ShaderStage::Vertex || lighting.stage != ShaderStage::Pixel { return Err("carrier requires the grass VS and lighting PS".into()); }
    let consumed: Vec<_> = lighting.consumed_inputs().collect();
    if consumed.len() != 1 || consumed[0].system_value != sv::POSITION || consumed[0].rw_mask & !0b0011 != 0 { return Err("lighting PS consumes more than SV_Position.xy: the authored GS outputs would be observable".into()); }
    let pos = vs.outputs.iter().filter(|e| e.system_value == sv::POSITION).collect::<Vec<_>>();
    if pos.len() != 1 || pos[0].mask != 0xf { return Err("VS must write exactly one full SV_Position".into()); }
    let elided = lighting.inputs.iter().filter(|e| e.rw_mask == 0).map(|e| (e.name.clone(), e.index)).collect();
    Ok(LightingInterfaceCarrier {
        linked_position_register: pos[0].register,
        elided_unread_inputs: elided,
        facts: vec![
            "GS copies SV_Position unchanged (o.p = a[k].p) and emits each input triangle once: identical primitives",
            "source cull NONE and the lighting PS does not read SV_IsFrontFace or SV_PrimitiveID: GS winding normalization is unobservable",
            "the GS's zero TEXCOORD0/1 feed inputs with read mask 0: their values are unobservable",
            "SV_Position is rasterized the same with or without a GS; the lighting PS reads it as pixel coordinates only",
            "the original game's full-screen lighting VS is not available; the reference baseline replays blades with EQUAL depth (unresolved original)",
        ],
        compiler: LIGHTING_LINK_REFUSAL,
    })
}

// ----------------------------------------------------------------------------------------------
// Step 4: lighting SampleLevel and current resource domains.

/// The ten lighting `sample_l ... t39 ... l(0)` sites: t39 is lifted as a depth array because
/// comparison samples also use it, and Naga requires an integer LOD for depth images. The
/// compiler's receipted pass replaces only direct positive-zero f32 LODs with an earlier integer
/// zero (same mip 0). CPU: the controlled pair path runs it during source preparation (passes
/// map); its PS emission is not reached while LIGHTING_LINK_REFUSAL stands. Stock-Naga SPIR-V of
/// the repaired module re-imports and validates (432,664 B).
pub const LIGHTING_EXACT_ZERO_LOD_SITES: usize = 10;
pub const LIGHTING_EXACT_ZERO_LOD_PASS: &str = "depth-exact-positive-zero-integer-handle-v2";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Domain {
    /// Source Bank45 constant root (1536 B).
    BankRoot { root: u32 },
    /// Reference host zero biome CB (256 B) at root 4/16.
    ZeroBiome256 { root: u32 },
    /// Source grass CB2 at root 18 (56,336 B).
    GrassConstants { root: u32 },
    Records,
    /// Current visibility targets read by the lighting pass.
    CurrentIds,
    CurrentUv,
    SourceAtlas,
    /// Typed NULL descriptor carried by one shared immutable zero texel view (root-accepted
    /// carrier: D3D reads of a null SRV return 0).
    TypedNullZero,
    /// Source light grid slot (current admission unresolved).
    LightGrid { slot: u32 },
    /// Bank45 base descriptor table view (original texture or typed NULL).
    BaseView { slot: u32, original: Option<String> },
    /// Host sampler policy (native sampler table unresolved).
    HostSampler { register: u32, comparison: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DomainEntry { pub stage: ShaderStage, pub declaration: Declaration, pub domain: Domain }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DomainTable { pub entries: Vec<DomainEntry>, pub unresolved: Vec<&'static str> }

pub const BANK_ROOT_BYTES: u32 = 1536;
pub const BIOME_BYTES: u32 = 256;
pub const GRASS_CB2_BYTES: u32 = 56336;

fn cb_domain(stage: ShaderStage, register: u32) -> Result<(Domain, u32)> {
    let root = match stage { ShaderStage::Vertex => register, ShaderStage::Pixel => 14 + register, _ => return Err("grass CB stage".into()) };
    if register > 13 { return Err("CB register outside the 14-root source bank".into()); }
    Ok(match root { 4 | 16 => (Domain::ZeroBiome256 { root }, BIOME_BYTES), 18 => (Domain::GrassConstants { root }, GRASS_CB2_BYTES), _ => (Domain::BankRoot { root }, BANK_ROOT_BYTES) })
}

/// A zero texel view returns the same values as a typed NULL descriptor for every texel read
/// (load, sample, sample_d/l/c) but not for extent/existence queries. Admit only programs that
/// contain none of those queries.
pub fn typed_null_carrier_admissible(p: &Dxbc) -> bool { !opcode::VIEW_QUERIES.iter().any(|o| p.opcodes.contains(o)) }

fn base_view(base: &[Slot], register: u32, dimension: ResourceDimension, p: &Dxbc) -> Result<Domain> {
    let slot = base.iter().find(|s| s.stage == 1 && s.slot == register).ok_or("Bank45 base pixel slot absent")?;
    match &slot.resource {
        ResourceRequirement::OriginalTexture(id) => Ok(Domain::BaseView { slot: register, original: Some(id.clone()) }),
        ResourceRequirement::SourcePointGrid { slot, .. } => Ok(Domain::LightGrid { slot: *slot }),
        ResourceRequirement::TypedNull(_) if matches!(dimension, ResourceDimension::Buffer | ResourceDimension::Structured { .. } | ResourceDimension::Raw) => Err("typed NULL buffer view has no zero-texel carrier".into()),
        ResourceRequirement::TypedNull(_) if typed_null_carrier_admissible(p) => Ok(Domain::BaseView { slot: register, original: None }),
        ResourceRequirement::TypedNull(_) => Err("typed NULL base view read by a program with view queries".into()),
    }
}

/// Visibility pass: VS CB3 bank/CB4 zero biome/t4 records; PS CB4 grass CB2, s1, t10 atlas.
pub fn visibility_domains(vs: &Dxbc, visibility: &Dxbc) -> Result<DomainTable> {
    let mut entries = Vec::new();
    for p in [vs, visibility] {
        for d in &p.declarations {
            let domain = match (*d, p.stage) {
                (Declaration::ConstantBuffer { register, vectors }, s) => { let (dom, bytes) = cb_domain(s, register)?; if vectors * 16 > bytes { return Err(format!("CB{register} declared {} B exceeds bound {bytes} B", vectors * 16)); } dom }
                (Declaration::Resource { register: 4, dimension: ResourceDimension::Structured { stride: 160 } }, ShaderStage::Vertex) => Domain::Records,
                (Declaration::Resource { register: 10, dimension: ResourceDimension::Texture2dArray }, ShaderStage::Pixel) => Domain::SourceAtlas,
                (Declaration::Sampler { register, comparison }, ShaderStage::Pixel) => Domain::HostSampler { register, comparison },
                (d, s) => return Err(format!("undomained visibility declaration {d:?} in {s:?}")),
            };
            entries.push(DomainEntry { stage: p.stage, declaration: *d, domain });
        }
    }
    Ok(DomainTable { entries, unresolved: vec!["native sampler table (host policy is diagnostic)", "current Bank45 camera/time setters for the grass draw", "zero biome CB provenance (reference host value)"] })
}

/// Lighting pass domains. `base` is the Bank45 base draw's slot table (packet 0, terrain mesh).
pub fn lighting_domains(lighting: &Dxbc, base: &[Slot]) -> Result<DomainTable> {
    if lighting.stage != ShaderStage::Pixel { return Err("lighting PS stage".into()); }
    let mut entries = Vec::new();
    for d in &lighting.declarations {
        let domain = match *d {
            Declaration::ConstantBuffer { register, vectors } => { let (dom, bytes) = cb_domain(ShaderStage::Pixel, register)?; if vectors * 16 > bytes { return Err(format!("CB{register} declared {} B exceeds bound {bytes} B", vectors * 16)); } dom }
            Declaration::Sampler { register, comparison } => Domain::HostSampler { register, comparison },
            Declaration::Resource { register: 7, dimension: ResourceDimension::Structured { stride: 160 } } => Domain::Records,
            Declaration::Resource { register: 10, dimension: ResourceDimension::Texture2d } => Domain::CurrentIds,
            Declaration::Resource { register: 11, dimension: ResourceDimension::Texture2d } => Domain::CurrentUv,
            Declaration::Resource { register: 12, dimension: ResourceDimension::Texture2dArray } => Domain::SourceAtlas,
            Declaration::Resource { register: 30..=32, dimension: ResourceDimension::Texture2dArray } => {
                if !typed_null_carrier_admissible(lighting) { return Err("t30..32 typed NULL read by a program with view queries".into()); }
                Domain::TypedNullZero
            }
            Declaration::Resource { register, dimension } => base_view(base, register, dimension, lighting)?,
            Declaration::Uav { .. } => return Err("lighting PS declares a UAV".into()),
        };
        entries.push(DomainEntry { stage: ShaderStage::Pixel, declaration: *d, domain });
    }
    Ok(DomainTable {
        entries,
        unresolved: vec![
            "native sampler table (host policy is diagnostic)",
            "current source light grid admission (t4/t5/t8)",
            "current Bank45 camera/time setters for the grass draw",
            "zero biome CB provenance (reference host value)",
        ],
    })
}

/// The shared immutable zero texel used for every typed-NULL float4 2D-array view (t30..32).
/// Root accepted (881): D3D reads of a null SRV return 0, and a zero texel returns 0 for every
/// texel read; programs with view queries are refused by [`typed_null_carrier_admissible`].
/// One instance per device; never per window or per frame.
pub fn typed_null_zero_descriptor() -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: Some("map-grass typed-NULL zero texel"),
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        texture_binding_view_dimension: None,
        view_formats: &[],
    }
}

// ----------------------------------------------------------------------------------------------
// Composed status for the four original stages.

#[derive(Clone, Debug)]
pub struct GrassStageDomains {
    pub strip: StripAdmission,
    pub lighting_interface: LightingInterfaceCarrier,
    pub visibility: DomainTable,
    pub lighting: DomainTable,
}

impl GrassStageDomains {
    pub fn from_programs(vs: &OriginalProgram, visibility: &OriginalProgram, lighting: &OriginalProgram, base: &[Slot]) -> Result<Self> {
        if vs.role != Program::GrassVertex || visibility.role != Program::GrassVisibilityPixel || lighting.role != Program::GrassLightingPixel { return Err("grass program roles".into()); }
        let (v, p, l) = (Dxbc::from_original(vs)?, Dxbc::from_original(visibility)?, Dxbc::from_original(lighting)?);
        if v.sha256 != hex(VS_SHA256) || p.sha256 != hex(VISIBILITY_SHA256) || l.sha256 != hex(LIGHTING_SHA256) { return Err("exact original grass stage identity".into()); }
        Ok(Self { strip: admit_strip(&v, &[&p, &l], REFERENCE_HOST_INDIRECT)?, lighting_interface: lighting_interface_carrier(&v, &l)?, visibility: visibility_domains(&v, &p)?, lighting: lighting_domains(&l, base)? })
    }
    /// Domains are admitted on the CPU; drawing stays refused while a compiler refusal stands.
    pub fn draw_ready(&self) -> bool { false }
    pub fn compiler_refusals(&self) -> [CompilerRefusal; 2] { [self.strip.compiler.clone(), self.lighting_interface.compiler.clone()] }
    pub fn unresolved(&self) -> &'static [&'static str] {
        &[
            "compiler: triangle-strip pair admission (TOPOLOGY_REFUSAL)",
            "compiler: lighting VS output layout against unread PS inputs (LIGHTING_LINK_REFUSAL)",
            "original placement crop/compaction/sort/indirect ownership (reference host authored programs)",
            "native sampler table; current light grid; current bank setters",
            "original full-screen lighting VS",
        ]
    }
}

/// The grass draw's light grid bindings and sizes.
/// Empty light grid (t4 counts 4 B, t5 indices 1024 B, t8 records 10 x float4): no point light and
/// no unit light (unit-light flag OFF), the same payload sizes as the terrain domain's empty grid.
/// T8 sized for map_lights::MAX_POINTS point records + the unit record (AUTHORED host capacity).
pub const LIGHT_GRID_BYTES: [(u32, u64); 3] = [(24, crate::map_lights::TILED_T4_BYTES), (25, crate::map_lights::TILED_T5_BYTES), (28, crate::map_lights::T8_ALLOC_BYTES)];

#[cfg(test)]
#[path = "map_grass_tests.rs"]
mod tests;
