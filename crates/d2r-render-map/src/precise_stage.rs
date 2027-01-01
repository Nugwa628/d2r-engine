//! Precise-stage consumer (renderer infrastructure owner 882).
//!
//! An original D2R program whose DXBC carries `precise` arithmetic reaches the GPU only through
//! the compiler's precise payload (the iridia-precision879 lineage). The owner's [`PreciseMode`]
//! selects how its stages are handed to wgpu; the caller chooses it explicitly and neither mode
//! is ever a fallback for the other:
//!
//! - [`PreciseMode::NagaIr`] (runtime route, 919): every stage of a
//!   precise pipeline is the imported naga module with its arithmetic controls, created with
//!   `ShaderSource::Naga`. wgpu reflects it and applies its own binding map (Vulkan) or register
//!   assignment, HLSL writer and pinned DXC (DX12). On Vulkan the bootstrap-patched wgpu-hal
//!   enables `VK_KHR_shader_float_controls2` and gives naga the `FloatControls2` capability, so
//!   the SPIR-V writer emits the same R2 carrier form as the payload words.
//! - [`PreciseMode::Passthrough`] (evidence/test route, 882): Vulkan gets the R2/R3/R4 SPIR-V
//!   carrier words with only their `Binding` operands renumbered to wgpu-hal's descriptor numbers,
//!   through [`wgpu::Device::create_shader_module_passthrough`] on a device whose
//!   `vkCreateShaderModule` records driver receipts ([`VulkanPreciseOwner`]); DX12 gets HLSL with
//!   `precise` written with a replica of wgpu-hal's register assignment, compiled by the pinned
//!   SDK DXC and passed as signed DXIL (`iridia-adapter` builds only). Passthrough modules have no
//!   reflection, so every stage of such a pipeline is passthrough.
//! - Metal: [`PreciseMode::NagaIr`] uses the same imported module. naga's MSL writer cannot
//!   represent arithmetic controls, so [`crate::shader_checks::module`] lowers them and marks
//!   the vertex position invariant (`[[position, invariant]]`) before wgpu compiles the MSL.
//!   Passthrough stays refused: Metal has no SPIR-V or DXIL precise carrier.
//!
//! WGSL cannot represent arithmetic controls, so this module never writes, accepts or falls back
//! to WGSL for a precise stage. The pipeline layout comes from the compiler receipt's bindings
//! ([`PreciseLayout`]) and is checked against the interface that the payload words declare
//! ([`SpirvInterface`]).
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// Named refusal. Nothing in this module falls back silently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreciseError {
    /// Malformed payload, receipt or layout.
    Invalid(String),
    /// The payload, receipt and layout disagree.
    Mismatch(String),
    /// The request would drop or bypass arithmetic controls.
    Refused(String),
    /// No qualified consumer exists for this backend or build.
    Unresolved(String),
    /// The device or driver refused the module.
    Device(String),
}
impl std::fmt::Display for PreciseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for PreciseError {}
impl From<PreciseError> for crate::Error {
    fn from(e: PreciseError) -> Self {
        crate::Error::Invalid(e.to_string())
    }
}
pub type Result<T> = std::result::Result<T, PreciseError>;
fn invalid<T>(m: impl Into<String>) -> Result<T> {
    Err(PreciseError::Invalid(m.into()))
}
fn mismatch<T>(m: impl Into<String>) -> Result<T> {
    Err(PreciseError::Mismatch(m.into()))
}

/// SHA-256 of the little-endian bytes of the words (the compiler's payload digest).
pub fn words_sha256(words: &[u32]) -> String {
    let mut h = Sha256::new();
    for w in words {
        h.update(w.to_le_bytes());
    }
    format!("{:x}", h.finalize())
}
pub fn bytes_sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

// ---------------------------------------------------------------------------------------------
// SPIR-V interface scan (independent of naga, so it also reads FloatControls2 modules).
// ---------------------------------------------------------------------------------------------

pub mod spv {
    pub const MAGIC: u32 = 0x0723_0203;
    pub const OP_EXTENSION: u32 = 10;
    pub const OP_EXT_INST: u32 = 12;
    pub const OP_ENTRY_POINT: u32 = 15;
    pub const OP_EXECUTION_MODE: u32 = 16;
    pub const OP_CAPABILITY: u32 = 17;
    pub const OP_TYPE_VOID: u32 = 19;
    pub const OP_TYPE_BOOL: u32 = 20;
    pub const OP_TYPE_INT: u32 = 21;
    pub const OP_TYPE_FLOAT: u32 = 22;
    pub const OP_TYPE_VECTOR: u32 = 23;
    pub const OP_TYPE_MATRIX: u32 = 24;
    pub const OP_TYPE_IMAGE: u32 = 25;
    pub const OP_TYPE_SAMPLER: u32 = 26;
    pub const OP_TYPE_SAMPLED_IMAGE: u32 = 27;
    pub const OP_TYPE_ARRAY: u32 = 28;
    pub const OP_TYPE_RUNTIME_ARRAY: u32 = 29;
    pub const OP_TYPE_STRUCT: u32 = 30;
    pub const OP_TYPE_POINTER: u32 = 32;
    pub const OP_CONSTANT: u32 = 43;
    pub const OP_VARIABLE: u32 = 59;
    pub const OP_DECORATE: u32 = 71;
    pub const OP_MEMBER_DECORATE: u32 = 72;
    pub const OP_EXECUTION_MODE_ID: u32 = 331;

    pub const DEC_BLOCK: u32 = 2;
    pub const DEC_BUFFER_BLOCK: u32 = 3;
    pub const DEC_ARRAY_STRIDE: u32 = 6;
    pub const DEC_MATRIX_STRIDE: u32 = 7;
    pub const DEC_BUILTIN: u32 = 11;
    pub const DEC_NO_PERSPECTIVE: u32 = 13;
    pub const DEC_FLAT: u32 = 14;
    pub const DEC_CENTROID: u32 = 16;
    pub const DEC_SAMPLE: u32 = 17;
    pub const DEC_NON_WRITABLE: u32 = 24;
    pub const DEC_LOCATION: u32 = 30;
    pub const DEC_BINDING: u32 = 33;
    pub const DEC_DESCRIPTOR_SET: u32 = 34;
    pub const DEC_OFFSET: u32 = 35;
    pub const DEC_FP_FAST_MATH_MODE: u32 = 40;
    pub const DEC_NO_CONTRACTION: u32 = 42;

    pub const SC_UNIFORM_CONSTANT: u32 = 0;
    pub const SC_INPUT: u32 = 1;
    pub const SC_UNIFORM: u32 = 2;
    pub const SC_OUTPUT: u32 = 3;
    pub const SC_PUSH_CONSTANT: u32 = 9;
    pub const SC_STORAGE_BUFFER: u32 = 12;

    pub const MODEL_VERTEX: u32 = 0;
    pub const MODEL_FRAGMENT: u32 = 4;
    pub const CAP_FLOAT_CONTROLS2: u32 = 6029;
    pub const MODE_FP_FAST_MATH_DEFAULT: u32 = 6028;
    pub const FC2_EXTENSION: &str = "SPV_KHR_float_controls2";
    /// R2 rule 3 (CARRIER_RULE870): `FPFastMathDefault f32 0x7000F`.
    pub const R2_DEFAULT_MASK: u32 = 0x7000F;
    /// R2 rule 1: NoContraction on float results becomes `FPFastMathMode 0x7`.
    pub const R2_MODE_MASK: u32 = 0x7;
    /// Exp2 (kept) and R3/R4 strict producers: `FPFastMathMode 0`.
    pub const STRICT_MODE_MASK: u32 = 0x0;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub enum TexDim {
    D1,
    D2,
    D2Array,
    Cube,
    CubeArray,
    D3,
}
impl TexDim {
    pub fn view_dimension(self) -> wgpu::TextureViewDimension {
        match self {
            TexDim::D1 => wgpu::TextureViewDimension::D1,
            TexDim::D2 => wgpu::TextureViewDimension::D2,
            TexDim::D2Array => wgpu::TextureViewDimension::D2Array,
            TexDim::Cube => wgpu::TextureViewDimension::Cube,
            TexDim::CubeArray => wgpu::TextureViewDimension::CubeArray,
            TexDim::D3 => wgpu::TextureViewDimension::D3,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum SampleKind {
    Float { filterable: bool },
    Depth,
    Sint,
    Uint,
}
/// A binding as declared by the compiler receipt (caller contract) for one stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum BindingKind {
    Uniform { min_bytes: u64 },
    Storage { read_only: bool },
    Texture { dim: TexDim, sample: SampleKind, multisampled: bool },
    Sampler { comparison: bool },
}
impl BindingKind {
    pub fn wgpu(self) -> wgpu::BindingType {
        match self {
            BindingKind::Uniform { min_bytes } => wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(min_bytes),
            },
            BindingKind::Storage { read_only } => wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            BindingKind::Texture { dim, sample, multisampled } => wgpu::BindingType::Texture {
                sample_type: match sample {
                    SampleKind::Float { filterable } => wgpu::TextureSampleType::Float { filterable },
                    SampleKind::Depth => wgpu::TextureSampleType::Depth,
                    SampleKind::Sint => wgpu::TextureSampleType::Sint,
                    SampleKind::Uint => wgpu::TextureSampleType::Uint,
                },
                view_dimension: dim.view_dimension(),
                multisampled,
            },
            BindingKind::Sampler { comparison } => wgpu::BindingType::Sampler(if comparison {
                wgpu::SamplerBindingType::Comparison
            } else {
                wgpu::SamplerBindingType::Filtering
            }),
        }
    }
}

/// What the words declare for one descriptor binding. Sampler comparison and texture
/// filterability are not expressible in SPIR-V declarations and come from the receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum DeclaredKind {
    UniformBlock { bytes: Option<u64> },
    StorageBlock { read_only: bool },
    Image { dim: TexDim, depth: Option<bool>, multisampled: bool, scalar: ScalarKind },
    StorageImage,
    Sampler,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeclaredResource {
    pub group: u32,
    pub binding: u32,
    pub kind: DeclaredKind,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ScalarKind {
    F32,
    I32,
    U32,
    Other,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Interpolation {
    Perspective,
    NoPerspective,
    Flat,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Varying {
    pub location: u32,
    pub components: u32,
    pub scalar: ScalarKind,
    pub interpolation: Interpolation,
    pub centroid: bool,
    pub sample: bool,
}

/// The interface and carrier declarations read directly from the payload words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SpirvInterface {
    pub version: (u8, u8),
    pub bound: u32,
    pub capabilities: BTreeSet<u32>,
    pub extensions: BTreeSet<String>,
    pub execution_model: u32,
    pub entry: String,
    /// `(float width, mask)` from `OpExecutionModeId FPFastMathDefault` on the entry point.
    pub fast_math_default: Vec<(u32, u32)>,
    /// `FPFastMathMode` mask -> decoration count.
    pub fast_math_modes: BTreeMap<u32, usize>,
    pub float_no_contraction: usize,
    pub other_no_contraction: usize,
    pub resources: Vec<DeclaredResource>,
    pub inputs: Vec<Varying>,
    pub outputs: Vec<Varying>,
    pub builtin_inputs: Vec<u32>,
    pub builtin_outputs: Vec<u32>,
}

#[derive(Clone, Debug)]
enum Ty {
    Void,
    Bool,
    Int { width: u32, signed: bool },
    Float { width: u32 },
    Vector { elem: u32, n: u32 },
    Matrix { n: u32 },
    Image { sampled_type: u32, dim: u32, depth: u32, arrayed: bool, ms: bool, sampled: u32 },
    Sampler,
    SampledImage,
    Array { len: u32 },
    RuntimeArray,
    Struct(Vec<u32>),
    Pointer { pointee: u32 },
}

fn spv_string(words: &[u32]) -> Result<(String, usize)> {
    let mut bytes = Vec::new();
    for (i, w) in words.iter().enumerate() {
        for b in w.to_le_bytes() {
            if b == 0 {
                return String::from_utf8(bytes)
                    .map(|s| (s, i + 1))
                    .map_err(|_| PreciseError::Invalid("SPIR-V literal string".into()));
            }
            bytes.push(b);
        }
    }
    invalid("unterminated SPIR-V literal string")
}

/// Opcodes whose word 1 is a result type and word 2 a result id. Used only to type the targets
/// of NoContraction decorations; an untyped target is refused, never assumed.
fn has_typed_result(op: u32) -> bool {
    matches!(op, 12 | 41..=46 | 57 | 61 | 65 | 77..=83 | 86..=107 | 109..=124 | 126..=200 | 245)
}

impl SpirvInterface {
    pub fn scan(words: &[u32]) -> Result<Self> {
        if words.len() < 5 || words[0] != spv::MAGIC {
            return invalid("SPIR-V header");
        }
        let version = (((words[1] >> 16) & 0xff) as u8, ((words[1] >> 8) & 0xff) as u8);
        let bound = words[3];
        let mut capabilities = BTreeSet::new();
        let mut extensions = BTreeSet::new();
        let mut entries: Vec<(u32, u32, String, Vec<u32>)> = Vec::new();
        let mut modes_id: Vec<(u32, u32, Vec<u32>)> = Vec::new();
        let mut types: HashMap<u32, Ty> = HashMap::new();
        let mut constants: HashMap<u32, u32> = HashMap::new();
        let mut decorations: HashMap<u32, Vec<(u32, Vec<u32>)>> = HashMap::new();
        let mut member_decorations: HashMap<(u32, u32), Vec<(u32, Vec<u32>)>> = HashMap::new();
        let mut variables: Vec<(u32, u32, u32)> = Vec::new();
        let mut result_types: HashMap<u32, u32> = HashMap::new();
        let mut i = 5;
        while i < words.len() {
            let count = (words[i] >> 16) as usize;
            let op = words[i] & 0xffff;
            if count == 0 || i + count > words.len() {
                return invalid("SPIR-V instruction extent");
            }
            let w = &words[i + 1..i + count];
            match op {
                spv::OP_CAPABILITY if !w.is_empty() => {
                    capabilities.insert(w[0]);
                }
                spv::OP_EXTENSION => {
                    extensions.insert(spv_string(w)?.0);
                }
                spv::OP_ENTRY_POINT if w.len() >= 3 => {
                    let (name, used) = spv_string(&w[2..])?;
                    entries.push((w[0], w[1], name, w[2 + used..].to_vec()));
                }
                spv::OP_EXECUTION_MODE_ID if w.len() >= 2 => modes_id.push((w[0], w[1], w[2..].to_vec())),
                spv::OP_TYPE_VOID if !w.is_empty() => {
                    types.insert(w[0], Ty::Void);
                }
                spv::OP_TYPE_BOOL if !w.is_empty() => {
                    types.insert(w[0], Ty::Bool);
                }
                spv::OP_TYPE_INT if w.len() >= 3 => {
                    types.insert(w[0], Ty::Int { width: w[1], signed: w[2] != 0 });
                }
                spv::OP_TYPE_FLOAT if w.len() >= 2 => {
                    types.insert(w[0], Ty::Float { width: w[1] });
                }
                spv::OP_TYPE_VECTOR if w.len() >= 3 => {
                    types.insert(w[0], Ty::Vector { elem: w[1], n: w[2] });
                }
                spv::OP_TYPE_MATRIX if w.len() >= 3 => {
                    types.insert(w[0], Ty::Matrix { n: w[2] });
                }
                spv::OP_TYPE_IMAGE if w.len() >= 8 => {
                    types.insert(
                        w[0],
                        Ty::Image { sampled_type: w[1], dim: w[2], depth: w[3], arrayed: w[4] != 0, ms: w[5] != 0, sampled: w[6] },
                    );
                }
                spv::OP_TYPE_SAMPLER if !w.is_empty() => {
                    types.insert(w[0], Ty::Sampler);
                }
                spv::OP_TYPE_SAMPLED_IMAGE if !w.is_empty() => {
                    types.insert(w[0], Ty::SampledImage);
                }
                spv::OP_TYPE_ARRAY if w.len() >= 3 => {
                    types.insert(w[0], Ty::Array { len: w[2] });
                }
                spv::OP_TYPE_RUNTIME_ARRAY if !w.is_empty() => {
                    types.insert(w[0], Ty::RuntimeArray);
                }
                spv::OP_TYPE_STRUCT if !w.is_empty() => {
                    types.insert(w[0], Ty::Struct(w[1..].to_vec()));
                }
                spv::OP_TYPE_POINTER if w.len() >= 3 => {
                    types.insert(w[0], Ty::Pointer { pointee: w[2] });
                }
                spv::OP_DECORATE if w.len() >= 2 => decorations.entry(w[0]).or_default().push((w[1], w[2..].to_vec())),
                spv::OP_MEMBER_DECORATE if w.len() >= 3 => {
                    member_decorations.entry((w[0], w[1])).or_default().push((w[2], w[3..].to_vec()))
                }
                spv::OP_VARIABLE if w.len() >= 3 => variables.push((w[1], w[0], w[2])),
                _ => {}
            }
            if op == spv::OP_CONSTANT && w.len() >= 3 {
                constants.insert(w[1], w[2]);
            }
            if has_typed_result(op) && w.len() >= 2 {
                result_types.entry(w[1]).or_insert(w[0]);
            }
            i += count;
        }
        if entries.len() != 1 {
            return invalid("a precise payload has exactly one entry point");
        }
        let (execution_model, entry_id, entry, interface) = entries.pop().unwrap();
        let dec = |id: u32, d: u32| decorations.get(&id).and_then(|v| v.iter().find(|(k, _)| *k == d)).map(|(_, o)| o.clone());
        let has = |id: u32, d: u32| decorations.get(&id).is_some_and(|v| v.iter().any(|(k, _)| *k == d));
        let mut fast_math_default = Vec::new();
        for (target, mode, ops) in &modes_id {
            if *target == entry_id && *mode == spv::MODE_FP_FAST_MATH_DEFAULT {
                let (Some(ty), Some(c)) = (ops.first(), ops.get(1)) else { return invalid("FPFastMathDefault operands") };
                let Some(Ty::Float { width }) = types.get(ty) else { return invalid("FPFastMathDefault target type") };
                let Some(mask) = constants.get(c) else { return invalid("FPFastMathDefault mask constant") };
                fast_math_default.push((*width, *mask));
            }
        }
        let is_float = |t: u32| match types.get(&t) {
            Some(Ty::Float { .. }) => Some(true),
            Some(Ty::Vector { elem, .. }) => Some(matches!(types.get(elem), Some(Ty::Float { .. }))),
            Some(Ty::Matrix { .. }) => Some(true),
            Some(_) => Some(false),
            None => None,
        };
        let mut fast_math_modes = BTreeMap::new();
        let (mut float_no_contraction, mut other_no_contraction) = (0, 0);
        for (id, list) in &decorations {
            for (d, ops) in list {
                if *d == spv::DEC_FP_FAST_MATH_MODE {
                    *fast_math_modes.entry(*ops.first().unwrap_or(&u32::MAX)).or_insert(0) += 1;
                }
                if *d == spv::DEC_NO_CONTRACTION {
                    let ty = result_types.get(id).copied().ok_or_else(|| PreciseError::Invalid("untyped NoContraction target".into()))?;
                    match is_float(ty) {
                        Some(true) => float_no_contraction += 1,
                        Some(false) => other_no_contraction += 1,
                        None => return invalid("NoContraction target type"),
                    }
                }
            }
        }
        // Resources.
        let size = |root: u32| -> Option<u64> { struct_bytes(root, &types, &constants, &decorations, &member_decorations) };
        let mut resources = Vec::new();
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        let mut builtin_inputs = Vec::new();
        let mut builtin_outputs = Vec::new();
        for &(id, ptr, class) in &variables {
            let Some(Ty::Pointer { pointee }) = types.get(&ptr) else { return invalid("variable pointer type") };
            let pointee = *pointee;
            match class {
                spv::SC_INPUT | spv::SC_OUTPUT => {
                    if !interface.contains(&id) {
                        continue;
                    }
                    if let Some(b) = dec(id, spv::DEC_BUILTIN) {
                        if class == spv::SC_INPUT { builtin_inputs.push(b[0]) } else { builtin_outputs.push(b[0]) }
                        continue;
                    }
                    let Some(location) = dec(id, spv::DEC_LOCATION).and_then(|v| v.first().copied()) else {
                        return invalid("user varying without Location");
                    };
                    let (components, scalar) = match types.get(&pointee) {
                        Some(Ty::Vector { elem, n }) => (*n, scalar_kind(types.get(elem))),
                        other => (1, scalar_kind(other)),
                    };
                    let interpolation = if has(id, spv::DEC_FLAT) {
                        Interpolation::Flat
                    } else if has(id, spv::DEC_NO_PERSPECTIVE) {
                        Interpolation::NoPerspective
                    } else {
                        Interpolation::Perspective
                    };
                    let v = Varying { location, components, scalar, interpolation, centroid: has(id, spv::DEC_CENTROID), sample: has(id, spv::DEC_SAMPLE) };
                    if class == spv::SC_INPUT { inputs.push(v) } else { outputs.push(v) }
                }
                spv::SC_UNIFORM | spv::SC_STORAGE_BUFFER | spv::SC_UNIFORM_CONSTANT => {
                    let (Some(set), Some(binding)) = (
                        dec(id, spv::DEC_DESCRIPTOR_SET).and_then(|v| v.first().copied()),
                        dec(id, spv::DEC_BINDING).and_then(|v| v.first().copied()),
                    ) else {
                        return invalid("resource without DescriptorSet/Binding");
                    };
                    if let Some(Ty::Array { .. } | Ty::RuntimeArray) = types.get(&pointee) {
                        return Err(PreciseError::Unresolved("binding arrays in a precise payload".into()));
                    }
                    let kind = if class == spv::SC_UNIFORM_CONSTANT {
                        match types.get(&pointee) {
                            Some(Ty::Sampler) => DeclaredKind::Sampler,
                            Some(Ty::Image { sampled_type, dim, depth, arrayed, ms, sampled }) => {
                                if *sampled == 2 {
                                    DeclaredKind::StorageImage
                                } else {
                                    let dim = match (dim, arrayed) {
                                        (0, false) => TexDim::D1,
                                        (1, false) => TexDim::D2,
                                        (1, true) => TexDim::D2Array,
                                        (2, false) => TexDim::D3,
                                        (3, false) => TexDim::Cube,
                                        (3, true) => TexDim::CubeArray,
                                        _ => return Err(PreciseError::Unresolved(format!("image dim {dim} arrayed {arrayed}"))),
                                    };
                                    DeclaredKind::Image {
                                        dim,
                                        depth: match depth { 0 => Some(false), 1 => Some(true), _ => None },
                                        multisampled: *ms,
                                        scalar: scalar_kind(types.get(sampled_type)),
                                    }
                                }
                            }
                            Some(Ty::SampledImage) => return Err(PreciseError::Unresolved("combined image samplers".into())),
                            _ => return invalid("UniformConstant resource type"),
                        }
                    } else {
                        let block = has(pointee, spv::DEC_BLOCK);
                        let buffer_block = has(pointee, spv::DEC_BUFFER_BLOCK);
                        if class == spv::SC_UNIFORM && block && !buffer_block {
                            DeclaredKind::UniformBlock { bytes: size(pointee) }
                        } else if (class == spv::SC_STORAGE_BUFFER && block) || (class == spv::SC_UNIFORM && buffer_block) {
                            let members = match types.get(&pointee) { Some(Ty::Struct(m)) => m.len() as u32, _ => 0 };
                            let read_only = has(id, spv::DEC_NON_WRITABLE)
                                || (members > 0
                                    && (0..members).all(|m| member_decorations.get(&(pointee, m)).is_some_and(|v| v.iter().any(|(d, _)| *d == spv::DEC_NON_WRITABLE))));
                            DeclaredKind::StorageBlock { read_only }
                        } else {
                            return invalid("buffer resource block decoration");
                        }
                    };
                    resources.push(DeclaredResource { group: set, binding, kind });
                }
                spv::SC_PUSH_CONSTANT => return Err(PreciseError::Unresolved("push constants in a precise payload".into())),
                _ => {}
            }
        }
        resources.sort_by_key(|r| (r.group, r.binding));
        for pair in resources.windows(2) {
            if pair[0].group == pair[1].group && pair[0].binding == pair[1].binding {
                return invalid("aliased descriptor binding");
            }
        }
        inputs.sort_by_key(|v| v.location);
        outputs.sort_by_key(|v| v.location);
        builtin_inputs.sort_unstable();
        builtin_outputs.sort_unstable();
        Ok(Self {
            version,
            bound,
            capabilities,
            extensions,
            execution_model,
            entry,
            fast_math_default,
            fast_math_modes,
            float_no_contraction,
            other_no_contraction,
            resources,
            inputs,
            outputs,
            builtin_inputs,
            builtin_outputs,
        })
    }

    /// R2 (CARRIER_RULE870) and R3/R4 (CARRIER_RULE865D) as they appear in the words.
    pub fn check_precise_carrier(&self) -> Result<()> {
        if !self.capabilities.contains(&spv::CAP_FLOAT_CONTROLS2) || !self.extensions.contains(spv::FC2_EXTENSION) {
            return Err(PreciseError::Refused("precise payload lacks FloatControls2 / SPV_KHR_float_controls2 (R2 carrier)".into()));
        }
        if !self.fast_math_default.contains(&(32, spv::R2_DEFAULT_MASK)) {
            return Err(PreciseError::Refused("precise payload lacks FPFastMathDefault f32 0x7000F (R2 rule 3)".into()));
        }
        if self.float_no_contraction != 0 {
            return Err(PreciseError::Refused(format!(
                "{} float NoContraction decorations remain (R2 rule 1 requires FPFastMathMode 0x7)",
                self.float_no_contraction
            )));
        }
        if let Some(m) = self.fast_math_modes.keys().find(|m| **m != spv::R2_MODE_MASK && **m != spv::STRICT_MODE_MASK) {
            return Err(PreciseError::Refused(format!("FPFastMathMode mask {m:#x} is outside the R2/R3/R4 carrier")));
        }
        if self.fast_math_modes.values().sum::<usize>() == 0 {
            return Err(PreciseError::Refused("precise payload carries no FPFastMathMode decoration".into()));
        }
        Ok(())
    }
}

fn scalar_kind(t: Option<&Ty>) -> ScalarKind {
    match t {
        Some(Ty::Float { width: 32 }) => ScalarKind::F32,
        Some(Ty::Int { width: 32, signed: true }) => ScalarKind::I32,
        Some(Ty::Int { width: 32, signed: false }) => ScalarKind::U32,
        _ => ScalarKind::Other,
    }
}

fn struct_bytes(
    root: u32,
    types: &HashMap<u32, Ty>,
    constants: &HashMap<u32, u32>,
    decorations: &HashMap<u32, Vec<(u32, Vec<u32>)>>,
    members: &HashMap<(u32, u32), Vec<(u32, Vec<u32>)>>,
) -> Option<u64> {
    fn type_bytes(
        t: u32,
        matrix_stride: Option<u64>,
        types: &HashMap<u32, Ty>,
        constants: &HashMap<u32, u32>,
        decorations: &HashMap<u32, Vec<(u32, Vec<u32>)>>,
        members: &HashMap<(u32, u32), Vec<(u32, Vec<u32>)>>,
    ) -> Option<u64> {
        match types.get(&t)? {
            Ty::Int { width, .. } | Ty::Float { width } => Some(u64::from(*width) / 8),
            Ty::Bool => Some(4),
            Ty::Vector { elem, n } => Some(type_bytes(*elem, None, types, constants, decorations, members)? * u64::from(*n)),
            Ty::Matrix { n, .. } => Some(matrix_stride? * u64::from(*n)),
            Ty::Array { len, .. } => {
                let stride = decorations.get(&t)?.iter().find(|(d, _)| *d == spv::DEC_ARRAY_STRIDE)?.1.first().copied()?;
                Some(u64::from(stride) * u64::from(*constants.get(len)?))
            }
            Ty::Struct(m) => {
                let mut end = 0u64;
                for (i, mt) in m.iter().enumerate() {
                    let md = members.get(&(t, i as u32))?;
                    let offset = md.iter().find(|(d, _)| *d == spv::DEC_OFFSET)?.1.first().copied()?;
                    let stride = md.iter().find(|(d, _)| *d == spv::DEC_MATRIX_STRIDE).and_then(|(_, o)| o.first().copied()).map(u64::from);
                    end = end.max(u64::from(offset) + type_bytes(*mt, stride, types, constants, decorations, members)?);
                }
                Some(end)
            }
            _ => None,
        }
    }
    type_bytes(root, None, types, constants, decorations, members)
}

// ---------------------------------------------------------------------------------------------
// Receipt and payload.
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum PreciseStageKind {
    Vertex,
    Fragment,
}
impl PreciseStageKind {
    pub fn visibility(self) -> wgpu::ShaderStages {
        match self {
            PreciseStageKind::Vertex => wgpu::ShaderStages::VERTEX,
            PreciseStageKind::Fragment => wgpu::ShaderStages::FRAGMENT,
        }
    }
    fn model(self) -> u32 {
        match self {
            PreciseStageKind::Vertex => spv::MODEL_VERTEX,
            PreciseStageKind::Fragment => spv::MODEL_FRAGMENT,
        }
    }
    pub fn naga(self) -> naga::ShaderStage {
        match self {
            PreciseStageKind::Vertex => naga::ShaderStage::Vertex,
            PreciseStageKind::Fragment => naga::ShaderStage::Fragment,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ReceiptBinding {
    pub group: u32,
    pub binding: u32,
    pub kind: BindingKind,
}

/// The compiler-side facts the consumer relies on. `identity` is the precision receipt identity
/// and `records` its record count; `bindings` come from the caller contract that the compiler
/// applied (or, for a single-stage payload, from the compiler's sealed module).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreciseReceipt {
    pub identity: String,
    pub records: usize,
    pub bindings: Vec<ReceiptBinding>,
}

/// One precise stage: the carrier words and the receipt. Construction checks the digest, the
/// carrier rules and that the receipt bindings are exactly the declared interface.
#[derive(Clone, Debug)]
pub struct PrecisePayload {
    stage: PreciseStageKind,
    words: Arc<[u32]>,
    sha256: String,
    receipt: PreciseReceipt,
    interface: SpirvInterface,
    #[cfg(feature = "iridia-adapter")]
    module: Option<Arc<naga::Module>>,
}
impl PrecisePayload {
    pub fn new(stage: PreciseStageKind, words: Arc<[u32]>, sha256: &str, receipt: PreciseReceipt) -> Result<Self> {
        if words_sha256(&words) != sha256 {
            return mismatch("payload digest differs from the receipt (PrecisionPayloadDigestMismatch)");
        }
        if receipt.records == 0 {
            return Err(PreciseError::Refused("not precision-bearing; use the qualified naga path, not the precise consumer".into()));
        }
        let interface = SpirvInterface::scan(&words)?;
        if interface.execution_model != stage.model() {
            return mismatch("payload execution model differs from the requested stage");
        }
        interface.check_precise_carrier()?;
        check_receipt_interface(&receipt.bindings, &interface.resources)?;
        Ok(Self {
            stage,
            words,
            sha256: sha256.into(),
            receipt,
            interface,
            #[cfg(feature = "iridia-adapter")]
            module: None,
        })
    }
    pub fn stage(&self) -> PreciseStageKind {
        self.stage
    }
    pub fn words(&self) -> &Arc<[u32]> {
        &self.words
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn entry(&self) -> &str {
        &self.interface.entry
    }
    pub fn receipt(&self) -> &PreciseReceipt {
        &self.receipt
    }
    pub fn interface(&self) -> &SpirvInterface {
        &self.interface
    }
    /// Shader locations of the vertex inputs, for the vertex buffer layout.
    pub fn vertex_inputs(&self) -> &[Varying] {
        &self.interface.inputs
    }
}

/// Every declared resource must have exactly one receipt binding of a compatible kind, and every
/// receipt binding must be declared by the words.
pub fn check_receipt_interface(receipt: &[ReceiptBinding], declared: &[DeclaredResource]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for b in receipt {
        if !seen.insert((b.group, b.binding)) {
            return invalid(format!("receipt binds ({}, {}) twice", b.group, b.binding));
        }
    }
    for d in declared {
        let Some(b) = receipt.iter().find(|b| b.group == d.group && b.binding == d.binding) else {
            return mismatch(format!("payload declares ({}, {}) but the receipt has no binding", d.group, d.binding));
        };
        compatible(&b.kind, &d.kind)?;
    }
    for b in receipt {
        if !declared.iter().any(|d| d.group == b.group && d.binding == b.binding) {
            return mismatch(format!("receipt binding ({}, {}) is not declared by the payload", b.group, b.binding));
        }
    }
    Ok(())
}

fn compatible(r: &BindingKind, d: &DeclaredKind) -> Result<()> {
    let ok = match (r, d) {
        (BindingKind::Uniform { min_bytes }, DeclaredKind::UniformBlock { bytes }) => {
            if let Some(b) = bytes {
                if min_bytes < b {
                    return mismatch(format!("receipt uniform size {min_bytes} is below the declared block size {b}"));
                }
            }
            *min_bytes > 0
        }
        (BindingKind::Storage { read_only }, DeclaredKind::StorageBlock { read_only: d }) => read_only == d,
        (BindingKind::Texture { dim, sample, multisampled }, DeclaredKind::Image { dim: dd, depth, multisampled: dm, scalar }) => {
            let sample_ok = match sample {
                SampleKind::Depth => *depth != Some(false) && *scalar == ScalarKind::F32,
                SampleKind::Float { .. } => *depth != Some(true) && *scalar == ScalarKind::F32,
                SampleKind::Sint => *scalar == ScalarKind::I32,
                SampleKind::Uint => *scalar == ScalarKind::U32,
            };
            dim == dd && multisampled == dm && sample_ok
        }
        (BindingKind::Sampler { .. }, DeclaredKind::Sampler) => true,
        _ => false,
    };
    if ok { Ok(()) } else { mismatch(format!("receipt kind {r:?} is incompatible with declared {d:?}")) }
}

// ---------------------------------------------------------------------------------------------
// Pipeline layout from receipts.
// ---------------------------------------------------------------------------------------------

/// perfb dynoff: wgpu-hal 30.0.1 DX12 `max_dynamic_uniform_buffers_per_pipeline_layout`.
pub const DYNAMIC_UNIFORMS_MAX: usize = 8;

/// The pipeline layout of one precise pipeline, built only from receipt bindings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreciseLayout {
    groups: BTreeMap<u32, BTreeMap<u32, (BindingKind, wgpu::ShaderStages)>>,
    /// perfb dynoff: uniform bindings (group, binding) declared `has_dynamic_offset` (DX12 root CBVs).
    dynamic: BTreeSet<(u32, u32)>,
}
impl PreciseLayout {
    /// Merges the receipt bindings of the stages of one pipeline. A binding used by two stages
    /// must have the same kind in both receipts.
    pub fn from_receipts(stages: &[(PreciseStageKind, &[ReceiptBinding])]) -> Result<Self> {
        let mut groups: BTreeMap<u32, BTreeMap<u32, (BindingKind, wgpu::ShaderStages)>> = BTreeMap::new();
        for (stage, bindings) in stages {
            for b in *bindings {
                let slot = groups.entry(b.group).or_default().entry(b.binding).or_insert((b.kind, wgpu::ShaderStages::NONE));
                if slot.0 != b.kind {
                    return mismatch(format!("({}, {}) has different kinds in the stage receipts", b.group, b.binding));
                }
                slot.1 |= stage.visibility();
            }
        }
        if groups.keys().next_back().is_some_and(|g| *g >= 8) {
            return invalid("bind group index above the wgpu maximum");
        }
        Ok(Self { groups, dynamic: BTreeSet::new() })
    }
    /// perfb dynoff: the uniform bindings that take a dynamic offset (the caller's per-draw constant
    /// buffers). Every one must be a uniform buffer of this layout; at most 8 (the wgpu-hal DX12
    /// `max_dynamic_uniform_buffers_per_pipeline_layout`). The register map ([`Self::dx12_hlsl_options`])
    /// and the layout entries follow.
    pub fn with_dynamic(mut self, dynamic: BTreeSet<(u32, u32)>) -> Result<Self> {
        for (g, b) in &dynamic {
            if !matches!(self.groups.get(g).and_then(|e| e.get(b)), Some((BindingKind::Uniform { .. }, _))) {
                return mismatch(format!("dynamic offset binding ({g}, {b}) is not a uniform buffer of the layout"));
            }
        }
        if dynamic.len() > DYNAMIC_UNIFORMS_MAX {
            return invalid(format!("{} dynamic uniform buffers, above the DX12 limit {DYNAMIC_UNIFORMS_MAX}", dynamic.len()));
        }
        self.dynamic = dynamic;
        Ok(self)
    }
    /// perfb dynoff: the dynamic offset bindings (empty = none).
    pub fn dynamic(&self) -> &BTreeSet<(u32, u32)> {
        &self.dynamic
    }
    pub fn from_payloads(payloads: &[&PrecisePayload]) -> Result<Self> {
        let stages: Vec<_> = payloads.iter().map(|p| (p.stage, p.receipt.bindings.as_slice())).collect();
        Self::from_receipts(&stages)
    }
    pub fn group_count(&self) -> u32 {
        self.groups.keys().next_back().map_or(0, |g| g + 1)
    }
    /// Entries of one group, sorted by binding (wgpu-core sorts them the same way).
    pub fn entries(&self, group: u32) -> Vec<wgpu::BindGroupLayoutEntry> {
        self.groups
            .get(&group)
            .map(|g| {
                g.iter()
                    .map(|(binding, (kind, visibility))| {
                        let mut ty = kind.wgpu();
                        if let wgpu::BindingType::Buffer { has_dynamic_offset, .. } = &mut ty {
                            *has_dynamic_offset = self.dynamic.contains(&(group, *binding));
                        }
                        wgpu::BindGroupLayoutEntry { binding: *binding, visibility: *visibility, ty, count: None }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
    /// For an owner that builds its own layout (880/881): its entries must equal the receipt's.
    pub fn require_entries(&self, group: u32, entries: &[wgpu::BindGroupLayoutEntry]) -> Result<()> {
        let mut theirs = entries.to_vec();
        theirs.sort_by_key(|e| e.binding);
        if theirs != self.entries(group) {
            return mismatch(format!("group {group} layout differs from the receipt bindings"));
        }
        Ok(())
    }
    /// The Vulkan descriptor numbers that wgpu-hal 30.0.1 assigns to this layout:
    /// `create_bind_group_layout` (`vulkan/device.rs:1405-1455`) numbers each set's descriptors
    /// densely in binding order and the naga path remaps resources through `binding_map`
    /// (`vulkan/device.rs:1611-1630`). A passthrough module must carry these numbers.
    pub fn vulkan_bindings(&self) -> BTreeMap<(u32, u32), u32> {
        let mut out = BTreeMap::new();
        for (group, entries) in &self.groups {
            for (i, binding) in entries.keys().enumerate() {
                out.insert((*group, *binding), i as u32);
            }
        }
        out
    }
    pub fn vulkan_binding_map(&self) -> naga::back::spv::BindingMap {
        self.vulkan_bindings()
            .into_iter()
            .map(|((group, binding), b)| {
                (naga::ResourceBinding { group, binding }, naga::back::spv::BindingInfo { descriptor_set: group, binding: b, binding_array_size: None, external_texture: false })
            })
            .collect()
    }
    pub fn create(&self, device: &wgpu::Device, label: &str) -> PreciseLayoutObjects {
        let bind_group_layouts: Vec<_> = (0..self.group_count())
            .map(|g| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries: &self.entries(g) }))
            .collect();
        let refs: Vec<Option<&wgpu::BindGroupLayout>> = bind_group_layouts.iter().map(Some).collect();
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &refs, immediate_size: 0 });
        PreciseLayoutObjects { bind_group_layouts, pipeline_layout }
    }

    /// The HLSL register assignment that wgpu-hal 30.0.1 DX12 `create_pipeline_layout`
    /// (`dx12/device.rs:887-1492`) derives for this layout: one space-0 counter per register
    /// class over all groups in order, entries in binding order, samplers as indices into the
    /// per-group sampler index buffer (an SRV after the group's views) and the global sampler
    /// heaps (s0 / s2048), then the special-constants CBV, which wgpu-core always requests
    /// (`FIRST_VERTEX_INSTANCE | NUM_WORK_GROUPS`). No immediates or external textures exist in a
    /// precise layout. perfb dynoff: dynamic-offset uniform buffers leave the group's table
    /// (`continue` in the table loop) and take the next CBV registers after the group's sampler index
    /// buffer, in binding order, with `restrict_indexing` (the root-descriptor loop of
    /// `create_pipeline_layout`).
    pub fn dx12_hlsl_options(&self, shader_model: naga::back::hlsl::ShaderModel, limits: &wgpu::Limits) -> naga::back::hlsl::Options {
        use naga::back::hlsl;
        let target = |register: u32, space: u8| hlsl::BindTarget { space, register, binding_array_size: None, dynamic_storage_buffer_offsets_index: None, restrict_indexing: false };
        let (mut cbv, mut srv, mut uav) = (0u32, 0u32, 0u32);
        let mut binding_map = hlsl::BindingMap::default();
        let mut sampler_buffer_binding_map = hlsl::SamplerIndexBufferBindingMap::default();
        for group in 0..self.group_count() {
            let Some(entries) = self.groups.get(&group) else { continue };
            for (binding, (kind, _)) in entries {
                if self.dynamic.contains(&(group, *binding)) {
                    continue;
                }
                let counter = match kind {
                    BindingKind::Uniform { .. } => &mut cbv,
                    BindingKind::Storage { read_only: false } => &mut uav,
                    BindingKind::Storage { read_only: true } | BindingKind::Texture { .. } => &mut srv,
                    BindingKind::Sampler { .. } => continue,
                };
                binding_map.insert(naga::ResourceBinding { group, binding: *binding }, target(*counter, 0));
                *counter += 1;
            }
            let mut sampler_index = 0;
            for (binding, (kind, _)) in entries {
                if let BindingKind::Sampler { .. } = kind {
                    binding_map.insert(naga::ResourceBinding { group, binding: *binding }, target(sampler_index, 255));
                    sampler_index += 1;
                }
            }
            if sampler_index != 0 {
                sampler_buffer_binding_map.insert(hlsl::SamplerIndexBufferKey { group }, target(srv, 0));
                srv += 1;
            }
            for binding in entries.keys().filter(|b| self.dynamic.contains(&(group, **b))) {
                binding_map.insert(naga::ResourceBinding { group, binding: *binding }, hlsl::BindTarget { restrict_indexing: true, ..target(cbv, 0) });
                cbv += 1;
            }
        }
        let mut o = hlsl::Options::default();
        o.shader_model = shader_model;
        o.binding_map = binding_map;
        o.fake_missing_bindings = false;
        o.special_constants_binding = Some(target(cbv, 0));
        o.immediates_target = None;
        o.sampler_heap_target = hlsl::SamplerHeapBindTargets { standard_samplers: target(0, 0), comparison_samplers: target(2048, 0) };
        o.sampler_buffer_binding_map = sampler_buffer_binding_map;
        o.dynamic_storage_buffer_offsets_targets = Default::default();
        o.external_texture_binding_map = Default::default();
        o.zero_initialize_workgroup_memory = true;
        o.restrict_indexing = true;
        o.force_loop_bounding = false;
        o.task_dispatch_limits = Some(naga::back::TaskDispatchLimits {
            max_mesh_workgroups_per_dim: limits.max_mesh_workgroups_per_dimension,
            max_mesh_workgroups_total: limits.max_mesh_workgroup_total_count,
        });
        o.mesh_shader_primitive_indices_clamp = true;
        o.ray_query_initialization_tracking = true;
        o
    }
}
#[derive(Clone)]
pub struct PreciseLayoutObjects {
    pub bind_group_layouts: Vec<wgpu::BindGroupLayout>,
    pub pipeline_layout: wgpu::PipelineLayout,
}

// ---------------------------------------------------------------------------------------------
// Backend selection.
// ---------------------------------------------------------------------------------------------

/// How a precise owner hands its stages to wgpu (see the module documentation). Chosen
/// explicitly when the owner is opened; one mode never falls back to the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum PreciseMode {
    /// Runtime route: `ShaderSource::Naga` for every stage (919).
    NagaIr,
    /// Evidence/test route: passthrough SPIR-V words or pinned-DXC DXIL (882).
    Passthrough,
}
impl PreciseMode {
    /// Parses a command-line value (`naga-ir` or `passthrough`).
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "naga-ir" => Ok(Self::NagaIr),
            "passthrough" => Ok(Self::Passthrough),
            o => invalid(format!("precise mode {o:?} (naga-ir | passthrough)")),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NagaIr => "naga-ir",
            Self::Passthrough => "passthrough",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum PreciseRoute {
    /// The imported naga module with its controls through `ShaderSource::Naga` (Vulkan, DX12, or Metal).
    NagaIr,
    /// The precise SPIR-V words (R2 carrier) through Vulkan passthrough (evidence route).
    VulkanSpirv,
    /// Precise HLSL compiled by the pinned SDK DXC to signed DXIL, through DX12 passthrough
    /// (evidence route).
    Dx12Dxil,
}
pub const METAL_PASSTHROUGH_UNRESOLVED: &str = "Metal precise passthrough unresolved: Metal has no SPIR-V or DXIL carrier; use the naga-IR route";

/// Selects a CPU planning route. Before requesting a Vulkan instance, check
/// [`VulkanPreciseOwner::require_support`] for the native backend in this build.
pub fn select_route(backend: wgpu::Backend, mode: PreciseMode) -> Result<PreciseRoute> {
    match (backend, mode) {
        (wgpu::Backend::Vulkan | wgpu::Backend::Dx12 | wgpu::Backend::Metal, PreciseMode::NagaIr) => {
            if cfg!(feature = "iridia-adapter") {
                Ok(PreciseRoute::NagaIr)
            } else {
                Err(PreciseError::Unresolved(
                    "the naga-IR precise route needs the iridia-adapter generated workspace (patched naga with arithmetic controls and the FloatControls2-enabling wgpu-hal)".into(),
                ))
            }
        }
        (wgpu::Backend::Vulkan, PreciseMode::Passthrough) => Ok(PreciseRoute::VulkanSpirv),
        (wgpu::Backend::Dx12, PreciseMode::Passthrough) => {
            if cfg!(feature = "iridia-adapter") {
                Ok(PreciseRoute::Dx12Dxil)
            } else {
                Err(PreciseError::Unresolved(
                    "DX12 precise HLSL needs the iridia-adapter generated workspace (patched naga HLSL arithmetic-control writer and qualified DXC owner)".into(),
                ))
            }
        }
        (wgpu::Backend::Metal, PreciseMode::Passthrough) => Err(PreciseError::Unresolved(METAL_PASSTHROUGH_UNRESOLVED.into())),
        (other, _) => Err(PreciseError::Refused(format!("{other:?} has no precise-stage consumer; WGSL/GLSL would drop arithmetic controls"))),
    }
}

/// The CPU-side module source chosen for one stage, before any device call.
#[derive(Clone, Debug)]
pub enum PreciseModuleSource {
    /// The naga module handed to `ShaderSource::Naga`; `controls` counts its arithmetic controls.
    Naga { module: Arc<naga::Module>, controls: usize },
    Spirv { words: Arc<[u32]>, sha256: String },
    Dxil { hlsl: Arc<str>, hlsl_sha256: String, dxil: Arc<[u8]>, dxil_sha256: String, profile: String, entry: String },
}
#[derive(Clone, Debug)]
pub struct PreciseModulePlan {
    pub stage: PreciseStageKind,
    pub route: PreciseRoute,
    pub entry: String,
    /// The precise payload digest, or for a companion stage the digest of its generated words
    /// (Vulkan) or HLSL text (DX12).
    pub payload_sha256: String,
    /// False for a companion stage, or after lowering to the Metal compatibility path.
    pub precise: bool,
    pub source: PreciseModuleSource,
}

/// Arithmetic controls carried by a naga module (patched naga only).
#[cfg(feature = "iridia-adapter")]
pub fn module_controls(module: &naga::Module) -> usize {
    module.functions.iter().map(|(_, f)| f.expression_controls.len()).sum::<usize>() + module.entry_points.iter().map(|e| e.function.expression_controls.len()).sum::<usize>()
}

/// naga-IR plan of a precise payload (runtime route): the payload's imported module with its
/// arithmetic controls, unchanged. wgpu reflects it against the receipt layout and maps the
/// bindings itself (Vulkan `binding_map`, DX12 register assignment), so no renumbering or
/// register replica is involved.
#[cfg(feature = "iridia-adapter")]
pub fn plan_naga(payload: &PrecisePayload, layout: &PreciseLayout) -> Result<PreciseModulePlan> {
    check_layout_covers(payload.stage, &payload.receipt.bindings, layout)?;
    let module = payload.module.clone().ok_or_else(|| PreciseError::Invalid("payload has no imported module for the naga-IR route".into()))?;
    let controls = module_controls(&module);
    if controls == 0 {
        return Err(PreciseError::Refused("imported module carries no arithmetic controls; the naga-IR stage would not be precise".into()));
    }
    if !module.entry_points.iter().any(|e| e.name == payload.entry() && e.stage == payload.stage.naga()) {
        return mismatch("imported module entry differs from the payload words");
    }
    Ok(PreciseModulePlan {
        stage: payload.stage,
        route: PreciseRoute::NagaIr,
        entry: payload.entry().into(),
        payload_sha256: payload.sha256.clone(),
        precise: true,
        source: PreciseModuleSource::Naga { module, controls },
    })
}

/// naga-IR plan of a non-precise stage of a precise pipeline (a compiler ordinary stage or an
/// authored companion module). `digest` identifies the stage (its words or text).
#[cfg(feature = "iridia-adapter")]
pub fn plan_naga_companion(stage: PreciseStageKind, module: Arc<naga::Module>, entry: &str, layout: &PreciseLayout, digest: String) -> Result<PreciseModulePlan> {
    let controls = module_controls(&module);
    if controls != 0 {
        return Err(PreciseError::Refused("a module with arithmetic controls is a precise payload, not a companion".into()));
    }
    if !module.entry_points.iter().any(|e| e.name == entry && e.stage == stage.naga()) {
        return Err(PreciseError::Invalid("companion entry point".into()));
    }
    check_layout_covers(stage, &bindings_from_module(&module)?, layout)?;
    Ok(PreciseModulePlan { stage, route: PreciseRoute::NagaIr, entry: entry.into(), payload_sha256: digest, precise: false, source: PreciseModuleSource::Naga { module, controls } })
}

/// Vulkan passthrough plan (evidence route): the payload words with only their `Binding`
/// decoration operands renumbered to wgpu-hal's descriptor numbers
/// ([`PreciseLayout::vulkan_bindings`]). No other word changes; the carrier is re-checked on the
/// submitted words.
pub fn plan_vulkan(payload: &PrecisePayload, layout: &PreciseLayout) -> Result<PreciseModulePlan> {
    check_layout_covers(payload.stage, &payload.receipt.bindings, layout)?;
    let words: Arc<[u32]> = remap_vulkan_bindings(&payload.words, &layout.vulkan_bindings())?.into();
    let submitted = SpirvInterface::scan(&words)?;
    submitted.check_precise_carrier()?;
    if submitted.fast_math_modes != payload.interface.fast_math_modes || submitted.fast_math_default != payload.interface.fast_math_default {
        return mismatch("binding renumbering changed the carrier");
    }
    let sha256 = words_sha256(&words);
    Ok(PreciseModulePlan {
        stage: payload.stage,
        route: PreciseRoute::VulkanSpirv,
        entry: payload.entry().into(),
        payload_sha256: payload.sha256.clone(),
        precise: true,
        source: PreciseModuleSource::Spirv { words, sha256 },
    })
}

/// Renumbers `OpDecorate <var> Binding <b>` for every resource variable using its
/// `DescriptorSet`; every declared `(set, binding)` must be in `map`. Returns new words; the
/// words differ from the input only in those operands.
pub fn remap_vulkan_bindings(words: &[u32], map: &BTreeMap<(u32, u32), u32>) -> Result<Vec<u32>> {
    if words.len() < 5 || words[0] != spv::MAGIC {
        return invalid("SPIR-V header");
    }
    let mut sets: HashMap<u32, u32> = HashMap::new();
    let mut i = 5;
    while i < words.len() {
        let n = (words[i] >> 16) as usize;
        if n == 0 || i + n > words.len() {
            return invalid("SPIR-V instruction extent");
        }
        if words[i] & 0xffff == spv::OP_DECORATE && n >= 4 && words[i + 2] == spv::DEC_DESCRIPTOR_SET {
            sets.insert(words[i + 1], words[i + 3]);
        }
        i += n;
    }
    let mut out = words.to_vec();
    let mut i = 5;
    while i < out.len() {
        let n = (out[i] >> 16) as usize;
        if out[i] & 0xffff == spv::OP_DECORATE && n >= 4 && out[i + 2] == spv::DEC_BINDING {
            let set = *sets.get(&out[i + 1]).ok_or_else(|| PreciseError::Invalid("Binding without DescriptorSet".into()))?;
            out[i + 3] = *map.get(&(set, out[i + 3])).ok_or_else(|| PreciseError::Mismatch(format!("({set}, {}) is not in the layout", out[i + 3])))?;
        }
        i += n;
    }
    Ok(out)
}

fn check_layout_covers(stage: PreciseStageKind, bindings: &[ReceiptBinding], layout: &PreciseLayout) -> Result<()> {
    for b in bindings {
        match layout.groups.get(&b.group).and_then(|g| g.get(&b.binding)) {
            Some((kind, vis)) if *kind == b.kind && vis.contains(stage.visibility()) => {}
            _ => return mismatch(format!("layout lacks receipt binding ({}, {}) for {stage:?}", b.group, b.binding)),
        }
    }
    Ok(())
}

/// The SPIR-V writer options for a companion stage, following wgpu-hal 30.0.1 Vulkan
/// (`vulkan/adapter.rs:2771-2850`) and its per-layout descriptor `binding_map`: no coordinate-space adjustment and no fragment-depth clamp
/// (wgpu flips Y with a negative viewport), point size forced, varyings labeled, restricted
/// indexing. Buffer and image bounds use `Restrict`, wgpu-hal's choice without robustness2.
pub fn companion_spv_options(layout: &PreciseLayout) -> naga::back::spv::Options<'static> {
    use naga::back::spv;
    let mut flags = spv::WriterFlags::empty();
    flags.set(spv::WriterFlags::LABEL_VARYINGS, true);
    flags.set(spv::WriterFlags::FORCE_POINT_SIZE, true);
    spv::Options {
        lang_version: (1, 3),
        flags,
        capabilities: None,
        bounds_check_policies: naga::proc::BoundsCheckPolicies {
            index: naga::proc::BoundsCheckPolicy::Restrict,
            buffer: naga::proc::BoundsCheckPolicy::Restrict,
            image_load: naga::proc::BoundsCheckPolicy::Restrict,
            binding_array: naga::proc::BoundsCheckPolicy::Unchecked,
        },
        binding_map: layout.vulkan_binding_map(),
        ..Default::default()
    }
}

/// Plans a passthrough companion stage (evidence route): an ordinary (non-precise) naga module
/// that shares a pipeline with a passthrough precise stage. wgpu-core checks a reflected stage
/// against the previous stage's reflected outputs, and a passthrough stage has none, so every
/// stage of a passthrough precise pipeline is passthrough. The companion is written with
/// wgpu-hal's own writer options for the backend. The naga-IR route uses
/// [`plan_naga_companion`] instead.
pub fn plan_companion(
    backend: wgpu::Backend,
    stage: PreciseStageKind,
    module: &naga::Module,
    entry: &str,
    layout: &PreciseLayout,
    limits: &wgpu::Limits,
    fragment: Option<FragmentLink<'_>>,
) -> Result<PreciseModulePlan> {
    #[cfg(feature = "iridia-adapter")]
    {
        let controls = module.functions.iter().map(|(_, f)| f.expression_controls.len()).sum::<usize>()
            + module.entry_points.iter().map(|e| e.function.expression_controls.len()).sum::<usize>();
        if controls != 0 {
            return Err(PreciseError::Refused("a module with arithmetic controls is a precise payload, not a companion".into()));
        }
    }
    let ep = module.entry_points.iter().find(|e| e.name == entry && e.stage == stage.naga()).ok_or_else(|| PreciseError::Invalid("companion entry point".into()))?;
    let _ = ep;
    check_layout_covers(stage, &bindings_from_module(module)?, layout)?;
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(module)
        .map_err(|e| PreciseError::Invalid(format!("companion validation: {e:?}")))?;
    let _ = (&limits, &fragment, &info);
    match select_route(backend, PreciseMode::Passthrough)? {
        PreciseRoute::VulkanSpirv => {
            let pipeline = naga::back::spv::PipelineOptions { shader_stage: stage.naga(), entry_point: entry.into() };
            let words: Arc<[u32]> = naga::back::spv::write_vec(module, &info, &companion_spv_options(layout), Some(&pipeline))
                .map_err(|e| PreciseError::Invalid(format!("companion SPIR-V: {e}")))?
                .into();
            let sha256 = words_sha256(&words);
            Ok(PreciseModulePlan {
                stage,
                route: PreciseRoute::VulkanSpirv,
                entry: entry.into(),
                payload_sha256: sha256.clone(),
                precise: false,
                source: PreciseModuleSource::Spirv { words, sha256 },
            })
        }
        #[cfg(all(feature = "iridia-adapter", windows))]
        PreciseRoute::Dx12Dxil => dx12::compile_plan(stage, module, &info, entry, layout, limits, fragment, false, None),
        #[allow(unreachable_patterns)]
        _ => Err(PreciseError::Unresolved("companion route unavailable in this build".into())),
    }
}

/// Vulkan passthrough plan (evidence route) for an ordinary (non-precise) compiler SPIR-V stage of a precise pipeline, e.g.
/// the 883 controlled foliage PS: the words with wgpu-hal descriptor numbers, after checking
/// that `bindings` equal the declared interface.
pub fn plan_ordinary_words(stage: PreciseStageKind, words: &[u32], bindings: &[ReceiptBinding], layout: &PreciseLayout) -> Result<PreciseModulePlan> {
    let interface = SpirvInterface::scan(words)?;
    if interface.execution_model != stage.model() {
        return mismatch("ordinary stage execution model");
    }
    check_receipt_interface(bindings, &interface.resources)?;
    check_layout_covers(stage, bindings, layout)?;
    let words: Arc<[u32]> = remap_vulkan_bindings(words, &layout.vulkan_bindings())?.into();
    let sha256 = words_sha256(&words);
    Ok(PreciseModulePlan { stage, route: PreciseRoute::VulkanSpirv, entry: interface.entry, payload_sha256: sha256.clone(), precise: false, source: PreciseModuleSource::Spirv { words, sha256 } })
}

/// Receipt-form bindings of a naga module's globals. Sampler comparison follows the sampler
/// type; float textures are reported filterable, depth images as depth.
pub fn bindings_from_module(module: &naga::Module) -> Result<Vec<ReceiptBinding>> {
    use naga::{AddressSpace, ImageClass, ImageDimension, ScalarKind as S, TypeInner};
    let mut out = Vec::new();
    for (_, g) in module.global_variables.iter() {
        let Some(rb) = g.binding else { continue };
        let kind = match (&g.space, &module.types[g.ty].inner) {
            (AddressSpace::Uniform, inner) => BindingKind::Uniform { min_bytes: u64::from(inner.size(module.to_ctx())) },
            (AddressSpace::Storage { access }, _) => BindingKind::Storage { read_only: !access.contains(naga::StorageAccess::STORE) },
            (AddressSpace::Handle, TypeInner::Sampler { comparison }) => BindingKind::Sampler { comparison: *comparison },
            (AddressSpace::Handle, TypeInner::Image { dim, arrayed, class }) => {
                let dim = match (dim, arrayed) {
                    (ImageDimension::D1, false) => TexDim::D1,
                    (ImageDimension::D2, false) => TexDim::D2,
                    (ImageDimension::D2, true) => TexDim::D2Array,
                    (ImageDimension::D3, false) => TexDim::D3,
                    (ImageDimension::Cube, false) => TexDim::Cube,
                    (ImageDimension::Cube, true) => TexDim::CubeArray,
                    _ => return invalid("module image dimension"),
                };
                let (sample, multisampled) = match class {
                    ImageClass::Sampled { kind: S::Float, multi } => (SampleKind::Float { filterable: true }, *multi),
                    ImageClass::Sampled { kind: S::Sint, multi } => (SampleKind::Sint, *multi),
                    ImageClass::Sampled { kind: S::Uint, multi } => (SampleKind::Uint, *multi),
                    ImageClass::Depth { multi } => (SampleKind::Depth, *multi),
                    _ => return Err(PreciseError::Unresolved("module image class".into())),
                };
                BindingKind::Texture { dim, sample, multisampled }
            }
            _ => return invalid("module global binding kind"),
        };
        out.push(ReceiptBinding { group: rb.group, binding: rb.binding, kind });
    }
    out.sort_by_key(|b| (b.group, b.binding));
    Ok(out)
}

/// Metal cannot represent the arithmetic controls in a Naga payload.
/// Keep the imported source and digest untouched for other backends.
#[cfg(feature = "iridia-adapter")]
fn plan_for_backend(backend: wgpu::Backend, mut plan: PreciseModulePlan) -> Result<PreciseModulePlan> {
    if backend != wgpu::Backend::Metal {
        return Ok(plan);
    }
    let PreciseModuleSource::Naga { module, controls } = &mut plan.source else {
        return Err(PreciseError::Unresolved(METAL_PASSTHROUGH_UNRESOLVED.into()));
    };
    if module.has_arithmetic_controls() {
        crate::shader_checks::lower_metal_arithmetic_controls(Arc::make_mut(module))
            .map_err(|why| PreciseError::Refused(format!("Metal vertex position invariant unavailable: {why}")))?;
    }
    *controls = module_controls(module);
    if *controls != 0 {
        return Err(PreciseError::Refused("Metal lowering left unsupported arithmetic controls".into()));
    }
    plan.precise = false;
    Ok(plan)
}

/// A created stage module and its evidence.
pub struct PreciseStageModule {
    pub backend: wgpu::Backend,
    pub module: wgpu::ShaderModule,
    pub entry: String,
    pub plan: PreciseModulePlan,
    /// Vulkan: SHA-256 of the exact bytes that reached `vkCreateShaderModule`.
    pub driver_received_sha256: Option<String>,
}
impl PreciseStageModule {
    /// The single entry: picks the route from the owner's backend and mode, plans the source and
    /// creates the module. `fragment` is the linked fragment stage of a vertex payload (DX12
    /// passthrough output pruning, the same input wgpu-hal gives its own HLSL writer; the
    /// naga-IR route leaves linking to wgpu).
    pub fn create(owner: &PreciseOwner, payload: &PrecisePayload, layout: &PreciseLayout, fragment: Option<FragmentLink<'_>>) -> Result<Self> {
        let route = select_route(owner.backend(), owner.mode())?;
        let plan = match (route, owner) {
            #[cfg(feature = "iridia-adapter")]
            (PreciseRoute::NagaIr, _) => plan_naga(payload, layout)?,
            #[cfg(any(windows, all(unix, not(target_vendor = "apple"))))]
            (PreciseRoute::VulkanSpirv, PreciseOwner::Vulkan(_)) => plan_vulkan(payload, layout)?,
            #[cfg(all(feature = "iridia-adapter", windows))]
            (PreciseRoute::Dx12Dxil, PreciseOwner::Dx12(o)) => dx12::plan(o, payload, layout, fragment)?,
            _ => return Err(PreciseError::Refused("owner/backend route mismatch".into())),
        };
        let _ = &fragment;
        owner.create_module(plan)
    }
    /// A non-precise stage of a precise pipeline (naga-IR: [`plan_naga_companion`];
    /// passthrough: [`plan_companion`]).
    pub fn create_companion(
        owner: &PreciseOwner,
        stage: PreciseStageKind,
        module: &naga::Module,
        entry: &str,
        layout: &PreciseLayout,
        fragment: Option<FragmentLink<'_>>,
    ) -> Result<Self> {
        let plan = match select_route(owner.backend(), owner.mode())? {
            #[cfg(feature = "iridia-adapter")]
            PreciseRoute::NagaIr => plan_naga_companion(stage, Arc::new(module.clone()), entry, layout, bytes_sha256(format!("{module:?}").as_bytes()))?,
            _ => plan_companion(owner.backend(), stage, module, entry, layout, &owner.device().limits(), fragment)?,
        };
        owner.create_module(plan)
    }
    /// Route summary for run reports.
    pub fn summary(&self) -> serde_json::Value {
        match &self.plan.source {
            PreciseModuleSource::Naga { controls, .. } if self.backend == wgpu::Backend::Metal => {
                serde_json::json!({"route":"metal-naga-ir","precise":false,"payload":self.plan.payload_sha256,"controls":controls,"arithmetic_controls_supported":false})
            }
            PreciseModuleSource::Naga { controls, .. } => serde_json::json!({"route":"naga-ir","precise":self.plan.precise,"payload":self.plan.payload_sha256,"controls":controls}),
            PreciseModuleSource::Dxil { hlsl_sha256, dxil_sha256, profile, hlsl, .. } => {
                serde_json::json!({"route":"dx12-dxil","hlsl":hlsl_sha256,"dxil":dxil_sha256,"profile":profile,"precise_declarations":hlsl.matches("precise ").count()})
            }
            PreciseModuleSource::Spirv { sha256, .. } => serde_json::json!({"route":"vulkan-spirv","words":sha256,"driver_received":self.driver_received_sha256}),
        }
    }
}

/// The linked fragment stage of a vertex payload, as a naga module (DX12 HLSL output pruning).
#[derive(Clone, Copy)]
pub struct FragmentLink<'a> {
    pub module: &'a naga::Module,
    pub entry: &'a str,
}

/// perfb handoff: objects cached for one owner's device (pipelines, lookup
/// images), one value per type. Clones of an owner share it, so it lives exactly as long as the
/// device's owner: a replaced device takes its caches with it instead of a process-wide map keeping
/// the old device and its objects alive.
#[derive(Clone, Default)]
pub struct DeviceCaches(Arc<std::sync::Mutex<HashMap<std::any::TypeId, Arc<dyn std::any::Any + Send + Sync>>>>);

impl DeviceCaches {
    /// This device's `T` cache (made empty on first use).
    pub fn get<T: std::any::Any + Send + Sync + Default>(&self) -> Arc<T> {
        let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(std::any::TypeId::of::<T>()).or_insert_with(|| Arc::new(T::default()) as Arc<dyn std::any::Any + Send + Sync>).clone();
        entry.downcast::<T>().unwrap_or_else(|_| unreachable!("keyed by its own type"))
    }
}

/// The device owners that may consume precise payloads. A device that was not opened by one of
/// these owners cannot create a precise module. Cloning shares the same device and queue
/// (a worker thread may prepare programs and pipelines for the frame thread).
#[derive(Clone)]
pub enum PreciseOwner {
    #[cfg(any(windows, all(unix, not(target_vendor = "apple"))))]
    Vulkan(VulkanPreciseOwner),
    #[cfg(all(feature = "iridia-adapter", windows))]
    Dx12(dx12::Dx12PreciseOwner),
    #[cfg(target_vendor = "apple")]
    Metal(MetalPreciseOwner),
}
impl PreciseOwner {
    pub fn backend(&self) -> wgpu::Backend {
        match self {
            #[cfg(any(windows, all(unix, not(target_vendor = "apple"))))]
            PreciseOwner::Vulkan(_) => wgpu::Backend::Vulkan,
            #[cfg(all(feature = "iridia-adapter", windows))]
            PreciseOwner::Dx12(_) => wgpu::Backend::Dx12,
            #[cfg(target_vendor = "apple")]
            PreciseOwner::Metal(_) => wgpu::Backend::Metal,
        }
    }
    pub fn device(&self) -> &wgpu::Device {
        match self {
            #[cfg(any(windows, all(unix, not(target_vendor = "apple"))))]
            PreciseOwner::Vulkan(o) => &o.device,
            #[cfg(all(feature = "iridia-adapter", windows))]
            PreciseOwner::Dx12(o) => &o.device,
            #[cfg(target_vendor = "apple")]
            PreciseOwner::Metal(o) => &o.device,
        }
    }
    pub fn queue(&self) -> &wgpu::Queue {
        match self {
            #[cfg(any(windows, all(unix, not(target_vendor = "apple"))))]
            PreciseOwner::Vulkan(o) => &o.queue,
            #[cfg(all(feature = "iridia-adapter", windows))]
            PreciseOwner::Dx12(o) => &o.queue,
            #[cfg(target_vendor = "apple")]
            PreciseOwner::Metal(o) => &o.queue,
        }
    }
    /// The caches of objects made for this owner's device.
    pub fn caches(&self) -> &DeviceCaches {
        match self {
            #[cfg(any(windows, all(unix, not(target_vendor = "apple"))))]
            PreciseOwner::Vulkan(o) => &o.caches,
            #[cfg(all(feature = "iridia-adapter", windows))]
            PreciseOwner::Dx12(o) => &o.caches,
            #[cfg(target_vendor = "apple")]
            PreciseOwner::Metal(o) => &o.caches,
        }
    }
    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        match self {
            #[cfg(any(windows, all(unix, not(target_vendor = "apple"))))]
            PreciseOwner::Vulkan(o) => &o.info,
            #[cfg(all(feature = "iridia-adapter", windows))]
            PreciseOwner::Dx12(o) => &o.info,
            #[cfg(target_vendor = "apple")]
            PreciseOwner::Metal(o) => &o.info,
        }
    }
    /// The route mode the owner was opened with.
    pub fn mode(&self) -> PreciseMode {
        match self {
            #[cfg(any(windows, all(unix, not(target_vendor = "apple"))))]
            PreciseOwner::Vulkan(o) => o.mode,
            #[cfg(all(feature = "iridia-adapter", windows))]
            PreciseOwner::Dx12(o) => o.mode,
            #[cfg(target_vendor = "apple")]
            PreciseOwner::Metal(o) => o.mode,
        }
    }
    pub fn create_module(&self, plan: PreciseModulePlan) -> Result<PreciseStageModule> {
        // Both the owner and the CPU plan have public fields. Reject Vulkan even if a
        // caller assembled one directly or passed a SPIR-V plan to a DX12 owner.
        #[cfg(all(windows, not(feature = "vulkan")))]
        if matches!(self, Self::Vulkan(_))
            || plan.route == PreciseRoute::VulkanSpirv
            || matches!(&plan.source, PreciseModuleSource::Spirv { .. })
        {
            return Err(VulkanPreciseOwner::unsupported());
        }
        let device = self.device();
        if (plan.route == PreciseRoute::NagaIr) != (self.mode() == PreciseMode::NagaIr) {
            return Err(PreciseError::Refused(format!("{:?} plan on a {:?} owner (routes never mix)", plan.route, self.mode())));
        }
        #[cfg(feature = "iridia-adapter")]
        let plan = plan_for_backend(self.backend(), plan)?;
        #[cfg(feature = "iridia-adapter")]
        if let PreciseModuleSource::Naga { module, .. } = &plan.source {
            let route = if self.backend() == wgpu::Backend::Metal { "Metal compatibility" } else { "precise" };
            let label = format!("{route} naga-IR {:?} {}", plan.stage, &plan.payload_sha256[..16]);
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let module = crate::shader_checks::game_module(&device, wgpu::ShaderModuleDescriptor { label: Some(&label), source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned((**module).clone())) });
            if let Some(e) = crate::block_on(scope.pop()) {
                return Err(PreciseError::Device(format!("naga-IR module refused: {e}")));
            }
            return Ok(PreciseStageModule { backend: self.backend(), module, entry: plan.entry.clone(), plan, driver_received_sha256: None });
        }
        if !device.features().contains(wgpu::Features::PASSTHROUGH_SHADERS) {
            return Err(PreciseError::Device("device lacks Features::PASSTHROUGH_SHADERS".into()));
        }
        let label = format!("precise {:?} {}", plan.stage, &plan.payload_sha256[..16]);
        let entry_points = [wgpu::PassthroughShaderEntryPoint { name: plan.entry.clone().into(), workgroup_size: (0, 0, 0) }];
        let mut desc = wgpu::ShaderModuleDescriptorPassthrough { label: Some(&label), entry_points: entry_points[..].into(), ..Default::default() };
        let mut before = 0;
        match &plan.source {
            PreciseModuleSource::Spirv { words, .. } => {
                before = driver::receipts().len();
                desc.spirv = Some(words[..].into());
            }
            PreciseModuleSource::Dxil { dxil, .. } => desc.dxil = Some(dxil[..].into()),
            PreciseModuleSource::Naga { .. } => return Err(PreciseError::Unresolved("naga-IR module in a build without iridia-adapter".into())),
        }
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        // SAFETY: the words/DXIL passed the carrier, interface and receipt checks above; the
        // pipeline layout is built from the same receipt bindings.
        let module = unsafe { device.create_shader_module_passthrough(desc) };
        if let Some(e) = crate::block_on(scope.pop()) {
            return Err(PreciseError::Device(format!("passthrough module refused: {e}")));
        }
        let driver_received_sha256 = match &plan.source {
            PreciseModuleSource::Spirv { sha256, .. } => {
                let received = driver::receipts()[before..].iter().find(|r| &r.sha256 == sha256).map(|r| r.sha256.clone());
                if received.is_none() {
                    return Err(PreciseError::Device("vkCreateShaderModule did not receive the precise payload words".into()));
                }
                received
            }
            PreciseModuleSource::Dxil { .. } | PreciseModuleSource::Naga { .. } => None,
        };
        Ok(PreciseStageModule { backend: self.backend(), module, entry: plan.entry.clone(), plan, driver_received_sha256 })
    }
}

// ---------------------------------------------------------------------------------------------
// Vulkan owner: FloatControls2 device and the driver-entry receipt.
// ---------------------------------------------------------------------------------------------

/// Bytes observed at the driver's `vkCreateShaderModule` entry, recorded by the owner's
/// dispatch shim before forwarding the unchanged call.
pub mod driver {
    use std::sync::Mutex;
    #[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
    pub struct DriverModuleReceipt {
        pub device: u64,
        pub code_bytes: usize,
        pub sha256: String,
    }
    pub(super) static RECEIPTS: Mutex<Vec<DriverModuleReceipt>> = Mutex::new(Vec::new());
    pub fn receipts() -> Vec<DriverModuleReceipt> {
        RECEIPTS.lock().map(|r| r.clone()).unwrap_or_default()
    }
    /// Warning/error messages from `VK_EXT_debug_utils` (e.g. VK_LAYER_KHRONOS_validation)
    /// captured by the Vulkan owner when the instance has debug utils enabled.
    pub(super) static MESSAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());
    pub fn validation_messages() -> Vec<String> {
        MESSAGES.lock().map(|r| r.clone()).unwrap_or_default()
    }
}

#[cfg(any(windows, all(unix, not(target_vendor = "apple"))))]
pub use vulkan::VulkanPreciseOwner;
#[cfg(any(windows, all(unix, not(target_vendor = "apple"))))]
mod vulkan {
    use super::{PreciseError, PreciseMode, Result};

    /// A Vulkan precise owner. On Windows, opening one requires the `vulkan` feature.
    /// [`PreciseMode::NagaIr`] (runtime): a stock
    /// `Adapter::request_device` device; the bootstrap-patched wgpu-hal enables
    /// `VK_KHR_shader_float_controls2` and gives naga the `FloatControls2` capability, which the
    /// owner verifies (a stock wgpu-hal is refused here, not at pipeline creation).
    /// [`PreciseMode::Passthrough`] (evidence): a device opened from the wgpu-hal adapter with
    /// everything wgpu-hal enables itself (`required_device_extensions` /
    /// `physical_device_features`, as `open_with_callback` does) plus FC2 and
    /// `PASSTHROUGH_SHADERS`, with `vkCreateShaderModule` routed through the receipt shim.
    #[derive(Clone)]
    pub struct VulkanPreciseOwner {
        pub device: wgpu::Device,
        pub queue: wgpu::Queue,
        pub info: wgpu::AdapterInfo,
        pub enabled_extensions: Vec<String>,
        pub float_controls2: bool,
        pub mode: PreciseMode,
        pub caches: crate::precise_stage::DeviceCaches,
    }
    impl VulkanPreciseOwner {
        pub fn open(adapter: &wgpu::Adapter, desc: wgpu::DeviceDescriptor<'_>, mode: PreciseMode) -> Result<Self> {
            Self::open_with_extensions(adapter, desc, &[], mode)
        }
    }

    // Keep host hooks and cloned owner handles source-compatible in DX12-only builds.
    #[cfg(all(windows, not(feature = "vulkan")))]
    impl VulkanPreciseOwner {
        pub(super) fn unsupported() -> PreciseError {
            PreciseError::Unresolved("Vulkan support is disabled in this Windows build. Enable d2r-render-map/vulkan for development.".into())
        }

        /// Reject Vulkan before instance creation in a DX12-only build.
        pub fn require_support() -> Result<()> {
            Err(Self::unsupported())
        }

        pub fn open_with_extensions(
            _adapter: &wgpu::Adapter,
            _desc: wgpu::DeviceDescriptor<'_>,
            _extra: &[&'static std::ffi::CStr],
            _mode: PreciseMode,
        ) -> Result<Self> {
            Err(Self::unsupported())
        }
    }

    #[test]
    fn vulkan_owner_support_matches_build() {
        let support = VulkanPreciseOwner::require_support();
        if cfg!(all(windows, not(feature = "vulkan"))) {
            assert!(matches!(support, Err(PreciseError::Unresolved(message)) if message.contains("d2r-render-map/vulkan")));
        } else {
            assert_eq!(support, Ok(()));
        }
    }
}

#[cfg(any(all(windows, feature = "vulkan"), all(unix, not(target_vendor = "apple"))))]
mod vulkan_device {
    use super::{PreciseError, PreciseMode, Result, VulkanPreciseOwner, driver};
    use ash::vk;
    use std::collections::HashMap;
    use std::ffi::{CStr, c_void};
    use std::sync::Mutex;

    static REAL: Mutex<Option<HashMap<u64, vk::PFN_vkCreateShaderModule>>> = Mutex::new(None);

    unsafe extern "system" fn create_shader_module_shim(
        device: vk::Device,
        info: *const vk::ShaderModuleCreateInfo<'_>,
        allocator: *const vk::AllocationCallbacks<'_>,
        out: *mut vk::ShaderModule,
    ) -> vk::Result {
        use ash::vk::Handle;
        let real = REAL.lock().ok().and_then(|m| m.as_ref().and_then(|m| m.get(&device.as_raw()).copied()));
        let Some(real) = real else { return vk::Result::ERROR_INITIALIZATION_FAILED };
        // SAFETY: Vulkan guarantees `info` and `p_code[..code_size]` are valid for this call.
        unsafe {
            let i = &*info;
            let code = std::slice::from_raw_parts(i.p_code.cast::<u8>(), i.code_size);
            if let Ok(mut r) = driver::RECEIPTS.lock() {
                r.push(driver::DriverModuleReceipt { device: device.as_raw(), code_bytes: code.len(), sha256: super::bytes_sha256(code) });
            }
            real(device, info, allocator, out)
        }
    }

    unsafe extern "system" fn messenger(
        severity: vk::DebugUtilsMessageSeverityFlagsEXT,
        _types: vk::DebugUtilsMessageTypeFlagsEXT,
        data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
        _user: *mut c_void,
    ) -> vk::Bool32 {
        // SAFETY: the loader passes valid callback data for the duration of the call.
        let text = unsafe { data.as_ref().and_then(|d| d.message_as_c_str()).map(|m| m.to_string_lossy().into_owned()).unwrap_or_default() };
        if let Ok(mut m) = driver::MESSAGES.lock() {
            if m.len() < 512 {
                m.push(format!("{severity:?}: {text}"));
            }
        }
        vk::FALSE
    }

    /// The adapter must advertise `VK_KHR_shader_float_controls2`, support `shaderFloatControls2`
    /// and `shaderSignedZeroInfNanPreserveFloat32` (`FPFastMathMode None` on f32).
    fn check_float_controls2(adapter: &wgpu::Adapter) -> Result<()> {
        // SAFETY: read-only physical-device queries on the live hal adapter.
        unsafe {
            let hal = adapter.as_hal::<wgpu::hal::api::Vulkan>().ok_or_else(|| PreciseError::Device("no Vulkan hal adapter".into()))?;
            let instance = hal.shared_instance().raw_instance();
            let phd = hal.raw_physical_device();
            let props = instance.enumerate_device_extension_properties(phd).map_err(|e| PreciseError::Device(format!("{e:?}")))?;
            if !props.iter().any(|p| p.extension_name_as_c_str().ok() == Some(ash::khr::shader_float_controls2::NAME)) {
                return Err(PreciseError::Unresolved("driver does not advertise VK_KHR_shader_float_controls2".into()));
            }
            let mut query = vk::PhysicalDeviceShaderFloatControls2FeaturesKHR::default();
            let mut f2 = vk::PhysicalDeviceFeatures2::default().push_next(&mut query);
            instance.get_physical_device_features2(phd, &mut f2);
            if query.shader_float_controls2 != vk::TRUE {
                return Err(PreciseError::Unresolved("shaderFloatControls2 is not supported".into()));
            }
            let mut fc = vk::PhysicalDeviceFloatControlsProperties::default();
            let mut p2 = vk::PhysicalDeviceProperties2::default().push_next(&mut fc);
            instance.get_physical_device_properties2(phd, &mut p2);
            if fc.shader_signed_zero_inf_nan_preserve_float32 != vk::TRUE {
                return Err(PreciseError::Unresolved("shaderSignedZeroInfNanPreserveFloat32 is not supported (FPFastMathMode None on f32)".into()));
            }
        }
        Ok(())
    }

    impl VulkanPreciseOwner {
        /// Check build support before creating a Vulkan instance. Adapter and driver
        /// capabilities are checked separately when the owner opens.
        pub fn require_support() -> Result<()> {
            Ok(())
        }

        /// 911 HOOK: as `open`, plus `extra` device extensions (e.g. the NGX DLSS Neural Rendering
        /// requirements from `d2r_ngx_nr::vulkan_required_extensions`). They are added before the
        /// hal feature selection, so `VK_KHR_buffer_device_address` also enables its feature.
        /// 919: with extra extensions the naga-IR owner opens its device from the hal adapter
        /// (stock `request_device` cannot add device extensions), without the receipt shim and
        /// without `PASSTHROUGH_SHADERS`.
        pub fn open_with_extensions(adapter: &wgpu::Adapter, desc: wgpu::DeviceDescriptor<'_>, extra: &[&'static CStr], mode: PreciseMode) -> Result<Self> {
            let info = adapter.get_info();
            if info.backend != wgpu::Backend::Vulkan {
                return Err(PreciseError::Refused("Vulkan precise owner needs a Vulkan adapter".into()));
            }
            check_float_controls2(adapter)?;
            match mode {
                PreciseMode::NagaIr if extra.is_empty() => Self::open_naga_ir(adapter, desc, info),
                _ => Self::open_raw(adapter, desc, info, extra, mode),
            }
        }
        fn open_naga_ir(adapter: &wgpu::Adapter, desc: wgpu::DeviceDescriptor<'_>, info: wgpu::AdapterInfo) -> Result<Self> {
            if desc.required_features.contains(wgpu::Features::PASSTHROUGH_SHADERS) {
                return Err(PreciseError::Refused("the naga-IR owner never requests PASSTHROUGH_SHADERS".into()));
            }
            let (device, queue) = crate::block_on(adapter.request_device(&desc)).map_err(|e| PreciseError::Device(e.to_string()))?;
            // SAFETY: read-only access to the hal device's enabled extension list.
            let enabled_extensions: Vec<String> = unsafe {
                let hal = device.as_hal::<wgpu::hal::api::Vulkan>().ok_or_else(|| PreciseError::Device("no Vulkan hal device".into()))?;
                hal.enabled_device_extensions().iter().map(|s| s.to_string_lossy().into_owned()).collect()
            };
            Self::require_hal_fc2(&enabled_extensions)?;
            Ok(Self { device, queue, info, enabled_extensions, float_controls2: true, mode: PreciseMode::NagaIr, caches: Default::default() })
        }
        /// The naga-IR route needs the 919 wgpu-hal: it lists FC2 itself (and hands naga the capability).
        fn require_hal_fc2(enabled: &[String]) -> Result<()> {
            if !enabled.iter().any(|e| e.as_bytes() == ash::khr::shader_float_controls2::NAME.to_bytes()) {
                return Err(PreciseError::Unresolved(
                    "wgpu-hal did not enable VK_KHR_shader_float_controls2 (the bootstrap wgpu-hal edit is missing); the naga-IR precise route refuses".into(),
                ));
            }
            Ok(())
        }
        /// Device from the hal adapter: passthrough (evidence; `PASSTHROUGH_SHADERS` + receipt shim)
        /// or naga IR with extra device extensions (911 NR).
        fn open_raw(adapter: &wgpu::Adapter, mut desc: wgpu::DeviceDescriptor<'_>, info: wgpu::AdapterInfo, extra: &[&'static CStr], mode: PreciseMode) -> Result<Self> {
            let passthrough = mode == PreciseMode::Passthrough;
            if passthrough {
                desc.required_features |= wgpu::Features::PASSTHROUGH_SHADERS;
            } else if desc.required_features.contains(wgpu::Features::PASSTHROUGH_SHADERS) {
                return Err(PreciseError::Refused("the naga-IR owner never requests PASSTHROUGH_SHADERS".into()));
            }
            if !adapter.features().contains(desc.required_features) {
                return Err(PreciseError::Device("adapter lacks the requested features".into()));
            }
            // SAFETY: the hal adapter outlives this call; the device is created from it with the
            // hal-selected extensions/features plus FC2, as `device_from_raw` requires.
            let open = unsafe {
                let hal = adapter.as_hal::<wgpu::hal::api::Vulkan>().ok_or_else(|| PreciseError::Device("no Vulkan hal adapter".into()))?;
                let instance = hal.shared_instance().raw_instance();
                let phd = hal.raw_physical_device();
                if hal.shared_instance().extensions().contains(&ash::ext::debug_utils::NAME) {
                    let du = ash::ext::debug_utils::Instance::new(hal.shared_instance().entry(), instance);
                    let info = vk::DebugUtilsMessengerCreateInfoEXT::default()
                        .message_severity(vk::DebugUtilsMessageSeverityFlagsEXT::WARNING | vk::DebugUtilsMessageSeverityFlagsEXT::ERROR)
                        .message_type(vk::DebugUtilsMessageTypeFlagsEXT::GENERAL | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE)
                        .pfn_user_callback(Some(messenger));
                    // Lives for the instance (diagnostic capture); destroyed with the instance.
                    let _ = du.create_debug_utils_messenger(&info, None);
                }
                let fc2_name: &'static CStr = ash::khr::shader_float_controls2::NAME;
                let props = instance.enumerate_device_extension_properties(phd).map_err(|e| PreciseError::Device(format!("{e:?}")))?;
                // The 919 wgpu-hal lists FC2 itself and chains its feature struct; a stock
                // wgpu-hal does neither, so the passthrough owner adds both (never twice). The
                // naga-IR route requires the 919 wgpu-hal (naga needs the capability too).
                let mut extensions = hal.required_device_extensions(desc.required_features);
                let hal_enables_fc2 = extensions.contains(&fc2_name);
                if !hal_enables_fc2 {
                    if !passthrough {
                        Self::require_hal_fc2(&[])?;
                    }
                    extensions.push(fc2_name);
                }
                for e in extra {
                    if !props.iter().any(|p| p.extension_name_as_c_str().ok() == Some(*e)) {
                        return Err(PreciseError::Unresolved(format!("driver does not advertise {e:?}")));
                    }
                    if !extensions.contains(e) {
                        extensions.push(e);
                    }
                }
                let mut features = hal.physical_device_features(&extensions, desc.required_features);
                let priorities = [1.0f32];
                let family = [vk::DeviceQueueCreateInfo::default().queue_family_index(0).queue_priorities(&priorities)];
                let names: Vec<*const std::ffi::c_char> = extensions.iter().map(|s| s.as_ptr()).collect();
                let mut enable = vk::PhysicalDeviceShaderFloatControls2FeaturesKHR::default().shader_float_controls2(true);
                let mut pre = vk::DeviceCreateInfo::default().queue_create_infos(&family).enabled_extension_names(&names);
                if !hal_enables_fc2 {
                    pre = pre.push_next(&mut enable);
                }
                let create = features.add_to_device_create(pre);
                let loaded = instance.create_device(phd, &create, None).map_err(|e| PreciseError::Device(format!("vkCreateDevice: {e:?}")))?;
                let handle = loaded.handle();
                let gdpa = instance.fp_v1_0().get_device_proc_addr;
                let real = gdpa(handle, c"vkCreateShaderModule".as_ptr()).ok_or_else(|| PreciseError::Device("vkCreateShaderModule".into()))?;
                if passthrough {
                    use ash::vk::Handle;
                    let mut m = REAL.lock().map_err(|_| PreciseError::Device("shim table".into()))?;
                    m.get_or_insert_with(HashMap::new).insert(handle.as_raw(), std::mem::transmute::<unsafe extern "system" fn(), vk::PFN_vkCreateShaderModule>(real));
                }
                let shimmed = ash::Device::load_with(
                    |name| {
                        if passthrough && name == c"vkCreateShaderModule" {
                            create_shader_module_shim as *const c_void
                        } else {
                            std::mem::transmute::<vk::PFN_vkVoidFunction, *const c_void>(gdpa(handle, name.as_ptr()))
                        }
                    },
                    handle,
                );
                let open = hal
                    .device_from_raw(shimmed, None, &extensions, desc.required_features, &desc.required_limits, &desc.memory_hints, 0, 0)
                    .map_err(|e| PreciseError::Device(format!("device_from_raw: {e:?}")))?;
                (open, extensions.iter().map(|s| s.to_string_lossy().into_owned()).collect::<Vec<_>>())
            };
            let (open, enabled_extensions) = open;
            // SAFETY: `open` was created from this adapter with `desc`'s features and limits.
            let (device, queue) = unsafe { adapter.create_device_from_hal(open, &desc) }.map_err(|e| PreciseError::Device(format!("{e}")))?;
            Ok(Self { device, queue, info, enabled_extensions, float_controls2: true, mode, caches: Default::default() })
        }
    }
}

// ---------------------------------------------------------------------------------------------
// DX12 owner and HLSL/DXIL route (generated workspace only).
// ---------------------------------------------------------------------------------------------

/// Compatibility name for callers locating the bundled DXC. A compiler alone suffices.
pub fn exe_folder_dxc_pair() -> Option<std::path::PathBuf> {
    let d = std::env::current_exe().ok()?.parent()?.to_path_buf();
    d.join("dxcompiler.dll").is_file().then_some(d)
}

#[cfg(all(feature = "iridia-adapter", windows))]
pub mod dx12 {
    use super::*;
    pub use crate::dxc::{DXC, DXC_SHA256};
    /// The validator is supplied by the compiler itself.
    pub const VALIDATOR: &str = DXC;
    pub const VALIDATOR_SHA256: &str = DXC_SHA256;

    /// Preserve the two-path diagnostics API while identifying one library.
    pub fn compiler_paths() -> (std::path::PathBuf, std::path::PathBuf) {
        let path = crate::dxc::selected_path().expect("invalid DXC configuration");
        (path.clone(), path)
    }
    /// HLSL text is written for SM 6.0 semantics and compiled at the CPU-proof profile of the
    /// patched wgpu-hal (`experimental_cpu_compile` admits only `*_6_2`).
    pub const HLSL_MODEL: naga::back::hlsl::ShaderModel = naga::back::hlsl::ShaderModel::V6_0;

    /// DynamicDxc, FTZ and arithmetic-control out-results. The fork gets
    /// IDxcValidator from this compiler and matches the validator target to the shader model ceiling.
    pub fn compiler_options() -> wgpu::Dx12BackendOptions {
        checked_options().expect("DXC qualification failed")
    }
    fn checked_options() -> Result<wgpu::Dx12BackendOptions> {
        let compiler = crate::dxc::qualified().map_err(PreciseError::Refused)?;
        Ok(options_for(&compiler.path))
    }
    fn options_for(path: &std::path::Path) -> wgpu::Dx12BackendOptions {
        wgpu::Dx12BackendOptions {
            shader_compiler: wgpu::Dx12Compiler::DynamicDxc { dxc_path: path.to_string_lossy().into_owned() },
            dxc_denormal_mode: Some(wgpu::DxcDenormalMode::FlushToZero),
            experimental_arithmetic_control_out_results: true,
            experimental_dxc_validator_path: None,
            ..Default::default()
        }
    }
    pub fn check_compiler_files() -> Result<()> {
        crate::dxc::qualified().map(|_| ()).map_err(PreciseError::Refused)
    }

    #[test]
    fn internal_validation_preserves_precise_settings() {
        let opts = options_for(std::path::Path::new("test/dxcompiler.dll"));
        assert!(matches!(opts.shader_compiler, wgpu::Dx12Compiler::DynamicDxc { dxc_path } if dxc_path == "test/dxcompiler.dll"));
        assert!(opts.experimental_arithmetic_control_out_results);
        assert!(matches!(opts.dxc_denormal_mode, Some(wgpu::DxcDenormalMode::FlushToZero)));
        assert!(opts.experimental_dxc_validator_path.is_none());
    }

    /// Writes precise HLSL from the payload's imported module with the layout's wgpu-hal binding
    /// map and `experimental_arithmetic_control_out_results`. Refuses if controls would drop.
    /// Writes HLSL with the layout's wgpu-hal binding map and the out-result option. For a
    /// precise stage (`precise`), refuses unless controls exist and `precise` appears.
    pub fn write_hlsl(
        stage: PreciseStageKind,
        module: &naga::Module,
        info: &naga::valid::ModuleInfo,
        entry: &str,
        layout: &PreciseLayout,
        limits: &wgpu::Limits,
        fragment: Option<FragmentLink<'_>>,
        precise: bool,
    ) -> Result<(String, String)> {
        let mut options = layout.dx12_hlsl_options(HLSL_MODEL, limits);
        options.experimental_arithmetic_control_out_results = true;
        let pipeline = naga::back::hlsl::PipelineOptions { entry_point: Some((stage.naga(), entry.into())), multisampled: false };
        let frag = match fragment {
            Some(f) => Some(naga::back::hlsl::FragmentEntryPoint::new(f.module, f.entry).ok_or_else(|| PreciseError::Invalid("fragment link entry".into()))?),
            None => None,
        };
        let mut text = String::new();
        // 891: the NVIDIA D3D12 compiler keeps `[noinline]` helpers as real calls through
        // memory (Foliage23 VS: 469 calls, 3.7 ms vs 0.08 ms GPU inlined, bit-identical frame).
        // The writer drops the attribute only for a function whose controlled operations stay
        // isolated without it (DXC precise propagation can only reach controlled or exact
        // operations); every other function keeps the `[noinline]` helpers.
        let reflection = naga::back::hlsl::Writer::new(&mut text, &options, &pipeline)
            .set_experimental_arithmetic_control_inline_isolated(true)
            .write(module, info, frag.as_ref())
            .map_err(|e| PreciseError::Refused(format!("HLSL writer: {e:?}")))?;
        let entry = reflection.entry_point_names.into_iter().next().ok_or_else(|| PreciseError::Invalid("HLSL entry".into()))?.map_err(|e| PreciseError::Invalid(format!("{e:?}")))?;
        if precise && !text.contains("precise ") {
            return Err(PreciseError::Refused("HLSL text has no precise declaration".into()));
        }
        Ok((text, entry))
    }

    pub fn precise_hlsl(payload: &PrecisePayload, layout: &PreciseLayout, limits: &wgpu::Limits, fragment: Option<FragmentLink<'_>>) -> Result<(String, String)> {
        let (module, info) = payload_module(payload)?;
        write_hlsl(payload.stage, module, &info, payload.entry(), layout, limits, fragment, true)
    }
    fn payload_module(payload: &PrecisePayload) -> Result<(&naga::Module, naga::valid::ModuleInfo)> {
        let module = payload.module.as_ref().ok_or_else(|| PreciseError::Invalid("payload has no imported module for HLSL".into()))?;
        let controls = module.functions.iter().map(|(_, f)| f.expression_controls.len()).sum::<usize>()
            + module.entry_points.iter().map(|e| e.function.expression_controls.len()).sum::<usize>();
        if controls == 0 {
            return Err(PreciseError::Refused("imported module carries no arithmetic controls; HLSL would not be precise".into()));
        }
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(module)
            .map_err(|e| PreciseError::Invalid(format!("imported module validation: {e:?}")))?;
        Ok((module, info))
    }

    /// CPU half of the DX12 route: HLSL, then DXIL from the identical qualified compile body.
    pub fn plan_cpu(payload: &PrecisePayload, layout: &PreciseLayout, limits: &wgpu::Limits, fragment: Option<FragmentLink<'_>>) -> Result<PreciseModulePlan> {
        check_layout_covers(payload.stage, &payload.receipt.bindings, layout)?;
        let (module, info) = payload_module(payload)?;
        compile_plan(payload.stage, module, &info, payload.entry(), layout, limits, fragment, true, Some(&payload.sha256))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn compile_plan(
        stage: PreciseStageKind,
        module: &naga::Module,
        info: &naga::valid::ModuleInfo,
        entry: &str,
        layout: &PreciseLayout,
        limits: &wgpu::Limits,
        fragment: Option<FragmentLink<'_>>,
        precise: bool,
        payload_sha256: Option<&str>,
    ) -> Result<PreciseModulePlan> {
        let options = checked_options()?;
        let (hlsl, entry) = write_hlsl(stage, module, info, entry, layout, limits, fragment, precise)?;
        let profile = match stage {
            PreciseStageKind::Vertex => "vs_6_2",
            PreciseStageKind::Fragment => "ps_6_2",
        };
        let dxil = wgpu::hal::dx12::experimental_cpu_compile300(&options, &hlsl, &entry, profile).map_err(|e| PreciseError::Device(format!("DXC: {e}")))?;
        if dxil.get(..4) != Some(b"DXBC") || dxil.get(4..20).is_none_or(|b| b.iter().all(|v| *v == 0)) {
            return Err(PreciseError::Device("unsigned DXIL container refused".into()));
        }
        let hlsl_sha256 = bytes_sha256(hlsl.as_bytes());
        Ok(PreciseModulePlan {
            stage,
            route: PreciseRoute::Dx12Dxil,
            entry: entry.clone(),
            payload_sha256: payload_sha256.map(str::to_string).unwrap_or_else(|| hlsl_sha256.clone()),
            precise,
            source: PreciseModuleSource::Dxil {
                hlsl_sha256,
                hlsl: hlsl.into(),
                dxil_sha256: bytes_sha256(&dxil),
                dxil: dxil.into(),
                profile: profile.into(),
                entry,
            },
        })
    }
    pub(super) fn plan(owner: &Dx12PreciseOwner, payload: &PrecisePayload, layout: &PreciseLayout, fragment: Option<FragmentLink<'_>>) -> Result<PreciseModulePlan> {
        plan_cpu(payload, layout, &owner.device.limits(), fragment)
    }

    /// Hardware D3D12 device with the qualified compiler options (pinned DXC, FTZ,
    /// arithmetic-control out-results, internal validator). [`PreciseMode::NagaIr`]: wgpu-hal's own
    /// HLSL writer (with the 891 isolated-helper inlining, which the out-results option enables)
    /// and the same DXC compile body. [`PreciseMode::Passthrough`]: adds `PASSTHROUGH_SHADERS`
    /// for the CPU-compiled DXIL evidence route.
    #[derive(Clone)]
    pub struct Dx12PreciseOwner {
        pub adapter: wgpu::Adapter,
        pub instance: wgpu::Instance,
        pub device: wgpu::Device,
        pub queue: wgpu::Queue,
        pub info: wgpu::AdapterInfo,
        pub mode: PreciseMode,
        pub caches: crate::precise_stage::DeviceCaches,
    }
    impl Dx12PreciseOwner {
        pub fn open(features: wgpu::Features, limits: wgpu::Limits, flags: wgpu::InstanceFlags, mode: PreciseMode) -> Result<Self> {
            Self::open_with(features, limits, flags, false, mode)
        }
        /// `warp_dry_run` admits only the WARP software adapter, for CPU dry runs of the whole
        /// path; such a device is never a hardware result.
        pub fn open_with(features: wgpu::Features, limits: wgpu::Limits, flags: wgpu::InstanceFlags, warp_dry_run: bool, mode: PreciseMode) -> Result<Self> {
            Self::open_with_memory(features, limits, flags, warp_dry_run, mode, wgpu::MemoryHints::default())
        }
        /// As [`Self::open_with`] with the device's allocator hints (908-int4: the streaming
        /// viewer's smaller suballocation blocks; placement only, no rendering change).
        pub fn open_with_memory(features: wgpu::Features, limits: wgpu::Limits, flags: wgpu::InstanceFlags, warp_dry_run: bool, mode: PreciseMode, memory_hints: wgpu::MemoryHints) -> Result<Self> {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = wgpu::Backends::DX12;
            desc.flags = flags;
            desc.backend_options.dx12 = checked_options()?;
            let instance = wgpu::Instance::new(desc);
            let adapter = crate::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: warp_dry_run,
                compatible_surface: None,
                apply_limit_buckets: false,
            }))
            .map_err(|e| PreciseError::Device(e.to_string()))?;
            let info = adapter.get_info();
            let hardware = matches!(info.device_type, wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu);
            if info.backend != wgpu::Backend::Dx12 || hardware == warp_dry_run {
                return Err(PreciseError::Refused("hardware D3D12 required (WARP only for an explicit dry run)".into()));
            }
            let features = match mode {
                PreciseMode::Passthrough => features | wgpu::Features::PASSTHROUGH_SHADERS,
                PreciseMode::NagaIr if features.contains(wgpu::Features::PASSTHROUGH_SHADERS) => {
                    return Err(PreciseError::Refused("the naga-IR owner never requests PASSTHROUGH_SHADERS".into()));
                }
                PreciseMode::NagaIr => features,
            };
            // Drop the optional stencil feature when the adapter lacks it; scene depth falls back to Depth32Float.
            let features = features.difference(wgpu::Features::DEPTH32FLOAT_STENCIL8.difference(adapter.features()));
            if !adapter.features().contains(features) {
                return Err(PreciseError::Device("adapter lacks requested features".into()));
            }
            let (device, queue) = crate::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some(match mode {
                    PreciseMode::NagaIr => "precise DX12 owner (naga-IR)",
                    PreciseMode::Passthrough => "precise DX12 owner (passthrough evidence)",
                }),
                required_features: features,
                required_limits: limits,
                memory_hints,
                ..Default::default()
            }))
            .map_err(|e| PreciseError::Device(e.to_string()))?;
            Ok(Self { instance, adapter, device, queue, info, mode, caches: Default::default() })
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Compiler glue (generated workspace only).
// ---------------------------------------------------------------------------------------------

#[cfg(feature = "iridia-adapter")]
mod iridia_glue {
    use super::*;
    use d2r_shader_iridia::precision_carrier::PreparedSpirv;
    use d2r_shader_iridia::resource_contract::{CallerContract, ResourceContractKind as K};

    fn dim(d: &str, arrayed: bool) -> Result<TexDim> {
        Ok(match (d, arrayed) {
            ("d1", false) => TexDim::D1,
            ("d2", false) => TexDim::D2,
            ("d2", true) => TexDim::D2Array,
            ("d3", false) => TexDim::D3,
            ("cube", false) => TexDim::Cube,
            ("cube", true) => TexDim::CubeArray,
            _ => return invalid(format!("contract texture dimension {d} arrayed {arrayed}")),
        })
    }

    impl ReceiptBinding {
        /// Receipt bindings from the caller contract the compiler applied. Unread declarations
        /// carry no binding.
        pub fn from_contract(contract: &CallerContract) -> Result<Vec<ReceiptBinding>> {
            let mut out = Vec::new();
            for r in &contract.resources {
                let kind = match &r.resource {
                    K::ConstantBuffer { bound_bytes } => BindingKind::Uniform { min_bytes: u64::from(*bound_bytes) },
                    K::StructuredBuffer { .. } | K::TypedBuffer { .. } | K::RawBuffer { .. } => BindingKind::Storage { read_only: true },
                    K::StorageBuffer { access, .. } => BindingKind::Storage { read_only: access == "read" },
                    K::Texture { dimension, arrayed, multisampled, sample } => BindingKind::Texture {
                        dim: dim(dimension, *arrayed)?,
                        sample: match sample.as_str() {
                            "float" => SampleKind::Float { filterable: true },
                            "depth" => SampleKind::Depth,
                            "sint" => SampleKind::Sint,
                            "uint" => SampleKind::Uint,
                            s => return invalid(format!("contract sample kind {s}")),
                        },
                        multisampled: *multisampled,
                    },
                    K::Sampler { comparison } => BindingKind::Sampler { comparison: *comparison },
                    K::UnreadDeclaration { .. } => continue,
                    K::StorageImage { .. } => return Err(PreciseError::Unresolved("storage images in a precise layout".into())),
                };
                out.push(ReceiptBinding { group: r.group, binding: r.binding, kind });
            }
            Ok(out)
        }
    }

    /// One stage of a compiler-prepared pair (883 `PreparedGraphics`): precise when its words
    /// carry the FloatControls2 carrier, otherwise an ordinary controlled stage.
    #[derive(Clone)]
    pub enum StagePayload {
        Precise(PrecisePayload),
        Ordinary { stage: PreciseStageKind, words: Arc<[u32]>, module: Arc<naga::Module>, bindings: Vec<ReceiptBinding> },
    }
    impl StagePayload {
        /// Keep the original IR and words for passthrough. Only the reflected runtime
        /// vertex stage gets the output qualifier for depth prepass / EQUAL pairs.
        pub fn for_depth_pair(&self, owner: &PreciseOwner, paired: bool) -> Result<std::borrow::Cow<'_, Self>> {
            if !paired || owner.mode() != PreciseMode::NagaIr {
                return Ok(std::borrow::Cow::Borrowed(self));
            }
            let mut stage = self.clone();
            let module = match &mut stage {
                Self::Precise(p) => p.module.as_mut().ok_or_else(|| PreciseError::Invalid("missing vertex IR".into()))?,
                Self::Ordinary { module, .. } => module,
            };
            crate::shader_checks::invariant_vertex_position(Arc::make_mut(module))
                .map_err(|e| PreciseError::Invalid(e.into()))?;
            Ok(std::borrow::Cow::Owned(stage))
        }
        pub fn from_shader_payload(p: &d2r_shader_iridia::shader_payload::ShaderPayload) -> Result<Self> {
            use d2r_shader_iridia::shader_payload::ShaderPayload as P;
            let P::ControlledSpirv { words, .. } = p else {
                return Err(PreciseError::Refused(format!("{} payload is not a controlled SPIR-V stage", p.kind())));
            };
            p.validate().map_err(|e| PreciseError::Mismatch(e.to_string()))?;
            let module = p.module().map_err(|e| PreciseError::Invalid(e.to_string()))?;
            let stage = match module.entry_points.as_slice() {
                [e] if e.stage == naga::ShaderStage::Vertex => PreciseStageKind::Vertex,
                [e] if e.stage == naga::ShaderStage::Fragment => PreciseStageKind::Fragment,
                _ => return invalid("one vertex or fragment entry point"),
            };
            let bindings = bindings_from_module(&module)?;
            let interface = SpirvInterface::scan(words)?;
            let controls = module.functions.iter().map(|(_, f)| f.expression_controls.len()).sum::<usize>()
                + module.entry_points.iter().map(|e| e.function.expression_controls.len()).sum::<usize>();
            if interface.capabilities.contains(&spv::CAP_FLOAT_CONTROLS2) || controls != 0 {
                let receipt = PreciseReceipt { identity: p.digest(), records: controls.max(1), bindings };
                let mut payload = PrecisePayload::new(stage, words.clone(), &words_sha256(words), receipt)?;
                payload.module = Some(Arc::new(module));
                Ok(Self::Precise(payload))
            } else {
                Ok(Self::Ordinary { stage, words: words.clone(), module: Arc::new(module), bindings })
            }
        }
        pub fn stage(&self) -> PreciseStageKind {
            match self {
                Self::Precise(p) => p.stage(),
                Self::Ordinary { stage, .. } => *stage,
            }
        }
        pub fn bindings(&self) -> &[ReceiptBinding] {
            match self {
                Self::Precise(p) => &p.receipt().bindings,
                Self::Ordinary { bindings, .. } => bindings,
            }
        }
        pub fn module(&self) -> &naga::Module {
            match self {
                Self::Precise(p) => p.module.as_ref().expect("from_shader_payload keeps the module"),
                Self::Ordinary { module, .. } => module,
            }
        }
        pub fn entry(&self) -> &str {
            &self.module().entry_points[0].name
        }
    }

    /// The two stage modules (both naga IR, or both passthrough) and the receipt layout of one precise pipeline.
    pub struct PrecisePipelineModules {
        pub layout: PreciseLayout,
        pub vertex: PreciseStageModule,
        pub fragment: PreciseStageModule,
    }
    /// Creates both stages of a prepared pair on a precise owner. At least one stage must be
    /// precise. Both stages follow the owner's mode: naga IR for both, or (evidence) passthrough
    /// for both (see [`plan_companion`]).
    pub fn create_pair(owner: &PreciseOwner, vs: &StagePayload, fs: &StagePayload) -> Result<PrecisePipelineModules> {
        create_pair_dynamic(owner, vs, fs, BTreeSet::new())
    }
    /// perfb dynoff: [`create_pair`] with dynamic-offset uniform bindings (see [`PreciseLayout::with_dynamic`]).
    pub fn create_pair_dynamic(owner: &PreciseOwner, vs: &StagePayload, fs: &StagePayload, dynamic: BTreeSet<(u32, u32)>) -> Result<PrecisePipelineModules> {
        if vs.stage() != PreciseStageKind::Vertex || fs.stage() != PreciseStageKind::Fragment {
            return invalid("pair stage order");
        }
        if !matches!(vs, StagePayload::Precise(_)) && !matches!(fs, StagePayload::Precise(_)) {
            return Err(PreciseError::Refused("no precise stage; use the qualified naga path".into()));
        }
        let layout = PreciseLayout::from_receipts(&[(PreciseStageKind::Vertex, vs.bindings()), (PreciseStageKind::Fragment, fs.bindings())])?.with_dynamic(dynamic)?;
        let link = FragmentLink { module: fs.module(), entry: fs.entry() };
        let one = |s: &StagePayload, link: Option<FragmentLink<'_>>| -> Result<PreciseStageModule> {
            match s {
                StagePayload::Precise(p) => PreciseStageModule::create(owner, p, &layout, link),
                StagePayload::Ordinary { stage, words, module, bindings } => match select_route(owner.backend(), owner.mode())? {
                    PreciseRoute::NagaIr => owner.create_module(plan_naga_companion(*stage, module.clone(), &module.entry_points[0].name, &layout, words_sha256(words))?),
                    PreciseRoute::VulkanSpirv => owner.create_module(plan_ordinary_words(*stage, words, bindings, &layout)?),
                    PreciseRoute::Dx12Dxil => PreciseStageModule::create_companion(owner, *stage, module, &module.entry_points[0].name, &layout, link),
                },
            }
        };
        let vertex = one(vs, Some(link))?;
        let fragment = one(fs, None)?;
        Ok(PrecisePipelineModules { layout, vertex, fragment })
    }

    impl PrecisePayload {
        /// Consumes the compiler's precise SPIR-V artifact. The payload correspondence is
        /// re-validated (`validate_payload`), and the stock-imported module is kept for HLSL.
        pub fn from_prepared(prepared: &PreparedSpirv, bindings: Vec<ReceiptBinding>) -> Result<Self> {
            prepared.validate_payload(prepared.words()).map_err(PreciseError::Mismatch)?;
            let module = prepared.imported_module();
            let stage = match module.entry_points.as_slice() {
                [e] if e.stage == naga::ShaderStage::Vertex => PreciseStageKind::Vertex,
                [e] if e.stage == naga::ShaderStage::Fragment => PreciseStageKind::Fragment,
                _ => return invalid("precise payload must have one vertex or fragment entry point"),
            };
            let receipt = PreciseReceipt { identity: prepared.receipt().identity().to_string(), records: prepared.receipt().records().len(), bindings };
            let mut payload = PrecisePayload::new(stage, Arc::from(prepared.words()), prepared.payload_sha256(), receipt)?;
            if payload.entry() != module.entry_points[0].name {
                return mismatch("imported module entry differs from the words");
            }
            payload.module = Some(Arc::new(module.clone()));
            Ok(payload)
        }
        pub fn imported_module(&self) -> Option<&Arc<naga::Module>> {
            self.module.as_ref()
        }
    }
}

#[cfg(feature = "iridia-adapter")]
pub use iridia_glue::{PrecisePipelineModules, StagePayload, create_pair, create_pair_dynamic};

#[cfg(test)]
#[path = "precise_stage_tests.rs"]
mod tests;

#[cfg(test)]
mod device_caches_tests {
    use super::DeviceCaches;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Pipelines(Mutex<Vec<u32>>);
    #[derive(Default)]
    struct Lookups(Mutex<Vec<u32>>);

    #[test]
    fn each_device_keeps_its_own_caches_and_drops_them_with_its_owner() {
        let (first, second) = (DeviceCaches::default(), DeviceCaches::default());
        first.get::<Pipelines>().0.lock().unwrap().push(1);
        assert_eq!(*first.clone().get::<Pipelines>().0.lock().unwrap(), [1], "an owner's clone shares its caches");
        assert!(first.get::<Lookups>().0.lock().unwrap().is_empty(), "one value per type");
        assert!(second.get::<Pipelines>().0.lock().unwrap().is_empty(), "another device starts empty");
        let held = Arc::downgrade(&first.get::<Pipelines>());
        drop(first);
        assert!(held.upgrade().is_none(), "a released owner takes its caches with it");
        assert!(second.get::<Lookups>().0.lock().unwrap().is_empty());
    }
}

// ---------------------------------------------------------------------------------------------
// Apple Metal owner: wgpu Metal device. The naga-IR route lowers arithmetic controls for MSL
// in `shader_checks::module`; passthrough stays refused because Metal has no precise carrier.
// ---------------------------------------------------------------------------------------------

#[cfg(target_vendor = "apple")]
#[derive(Clone)]
pub struct MetalPreciseOwner {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub info: wgpu::AdapterInfo,
    pub mode: PreciseMode,
    pub caches: DeviceCaches,
}

#[cfg(target_vendor = "apple")]
impl MetalPreciseOwner {
    pub fn open(adapter: &wgpu::Adapter, desc: wgpu::DeviceDescriptor<'_>, mode: PreciseMode) -> Result<Self> {
        let info = adapter.get_info();
        select_route(wgpu::Backend::Metal, mode)?;
        if info.backend != wgpu::Backend::Metal {
            return Err(PreciseError::Refused("Metal precise owner needs a Metal adapter".into()));
        }
        if desc.required_features.contains(wgpu::Features::PASSTHROUGH_SHADERS) {
            return Err(PreciseError::Refused("the Metal owner never requests PASSTHROUGH_SHADERS".into()));
        }
        let (device, queue) = crate::block_on(adapter.request_device(&desc)).map_err(|e| PreciseError::Device(e.to_string()))?;
        println!("Metal compatibility mode: shader arithmetic controls unavailable, invariant vertex positions requested");
        Ok(Self { device, queue, info, mode, caches: Default::default() })
    }
}

/// Host hooks still name a Vulkan owner. On Apple the Vulkan precise path is unavailable.
#[cfg(target_vendor = "apple")]
#[derive(Clone)]
pub struct VulkanPreciseOwner;

#[cfg(target_vendor = "apple")]
impl VulkanPreciseOwner {
    pub(super) fn unsupported() -> PreciseError {
        PreciseError::Unresolved("Vulkan support is disabled in this Apple build. Use the Metal world backend.".into())
    }
    pub fn require_support() -> Result<()> {
        Err(Self::unsupported())
    }
    pub fn open(_adapter: &wgpu::Adapter, _desc: wgpu::DeviceDescriptor<'_>, _mode: PreciseMode) -> Result<Self> {
        Err(Self::unsupported())
    }
}
