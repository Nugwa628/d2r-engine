//! Streamed original-Standard prop domain (878b, milestone 3a).
//!
//! Admits the SourceBank non-terrain meshes (rocks, trees and other map
//! props) of each streamed window and draws them with the original Standard
//! VS/PS (`vs_models_v`/`ps_models_p`, DXBC 86f4e86f/7a396f77). The programs
//! are the qualified Standard668 SPIR-V payloads of the authored scene path
//! (843/866/875 stage exports, byte-identical in all three; GPU-executed in
//! the 866 and 875 A' captures). No shader is authored or re-derived here.
//! The payloads declare SPIR-V FloatControls2, which only the consumed
//! lineage's naga accepts: build in a `tools/iridia-source-bootstrap` area;
//! a plain build refuses the payload at load time.
//!
//! Resources: every model's raw20 vertices, u32 indices, 28-root bank and
//! texture bindings are uploaded by the streaming store, which shares each
//! immutable buffer/texture by content key across draws and windows.
//!
//! Per-frame banks use the canonical SourceBank setter
//! (`patch_map_bank45`, unit-light flag per the 878 host policy):
//! - roots 3/14/15/17/24 are written by the setter from frame values only, so
//!   draws whose source roots are equal share one setter result per frame
//!   (checked byte-for-byte for every draw when the window is admitted);
//! - root 0 (world and normal rows) depends on the world and the camera
//!   rotation only. It is computed by the canonical setter when the window is
//!   admitted, checked translation-invariant at admission and re-audited
//!   against a fresh canonical setter result on a rotating subset every frame;
//! - roots 16/18/20 are not modified by the setter (checked) and bind straight
//!   from the uploaded original bank.
//!
//! Explicit, unresolved boundaries (never relabelled as native behavior):
//! - Standard668 was qualified under SourceBank flag word 2 (unit light on)
//!   and the scene's live19 light grid. The streamed windows run with flag 0
//!   and an empty grid (no point records, no unit). The program
//!   keeps the original control flow; only its proved source-NULL samples are
//!   projected. Behavior of those branches under flag 0 / empty grid is
//!   `StandardFlag0EmptyGridUnqualified` below.
//! - The remaining Standard668 bank guards (PS b1[0].x = 1, b10 rows 31/33/85/86
//!   .w = 0, b10[13].zw = 1) are required per draw after the setter.
//! - Draw order: all terrain of the frame, then each window's models in source
//!   order (the scene interleaves per tile; opaque depth-tested results differ
//!   only at exactly equal depths).
use crate::map_bind_input::StandardBindInput;
use crate::map_draw::{OriginalPrograms, Program};
use crate::map_streaming_gpu::{self as gpu, BufferRole, Key};
use crate::map_terrain::{BANK_BYTES, BankRing, HEIGHT, MapSetterRows, WIDTH};
/// Unit-light flag of Standard props: ON (original behaviour). The original per-entity object
/// CB builder writes CB2[20].x = the model's lightMask, and every Act I outdoor prop carries
/// lightMask 19 = scene lights 1 | unit light 2 | decals 16
/// (PROVEN STATIC + BYTES). The canonical setter ORs value 2 into the flag
/// word (root 16 + 320); root 16 is otherwise the uploaded original, so each draw binds a
/// per-window copy of its setter root 16 (written once at bind) instead of the uploaded bank's
/// root 16 (900). Bit 16 (decals) stays off (Terrain53/Standard668 projection, guard below).
/// The player light record itself comes from `map_lights::player_unit_light` through the
/// light grid the host already writes to `StandardPipeline::lights`.
pub const STANDARD_UNIT_LIGHT: bool = true;
/// Byte offset of the SourceBank flag word (CB2[20].x) inside a bank.
const FLAGS_AT: usize = 16 * 1536 + 320;
/// 930: byte offset of CB2[21].z inside a bank. ps_models_p writes o1 = (normal.xy, CB2[21].z, ..)
/// (`mov r1.w, cb2[21].z; mov o1, r1.xywz`), and the original ASSAO apply multiplies the HDR colour
/// by 1 + o1.z (ao - 1): CB2[21].z is the prop's AO weight. The original instance builder
/// writes it from the entity's FadeTarget settle value; a new FadeTarget record starts its values at 1.0
/// (STATIC);
/// the record's settle ramp only ever runs 0 -> 1 after a fade-in (research 910 item 5). A prop that
/// is not fading therefore draws with CB2[21].z = 1.0. Which record a prop without a targetId binds
/// is HYPOTHESIS-strong (the emplaced default); fading props (cottage roofs) are not modelled here.
const AO_WEIGHT_AT: usize = 16 * 1536 + 21 * 16 + 8;
/// Root 16 with the steady-state AO weight CB2[21].z = 1.0 (see [`AO_WEIGHT_AT`]).
/// The root-16 rule of the window draws, for an actor drawn with a donor bank.
pub fn steady_state_root16(root16: &[u8]) -> Vec<u8> {
    steady_state_ao_weight(root16)
}
fn steady_state_ao_weight(root16: &[u8]) -> Vec<u8> {
    let mut r = root16.to_vec();
    let at = AO_WEIGHT_AT - 16 * 1536;
    r[at..at + 4].copy_from_slice(&1f32.to_le_bytes());
    r
}
use crate::standard_rock_component::{AuthoredFrame, patch_map_bank45};
use crate::{Error, Result, need};
use d2r_map::renderer_prep::{self as src, RendererPrepared};
use d2r_map::streaming::Window;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map standard: {}", s.to_string()))
}
fn prep(e: src::Error) -> Error {
    bad(e)
}
fn rt(e: d2r_map::streaming_runtime::Error) -> Error {
    bad(e)
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Qualified Standard668 payloads (SPIR-V words of the projected original
/// pair), identical in the 843, 866 and 875 stage exports.
pub const VS_PAYLOAD_SHA256: &str = "8c000e8d11398f8994f60bd4ba853f33c422ed524906d817115e1b5e61e3444b";
pub const VS_PAYLOAD_BYTES: u64 = 11904;
pub const PS_PAYLOAD_SHA256: &str = "e44d7a48ee3027e5cedf4985b71ecb669fa6d619401625b083be3d8baf539b03";
pub const PS_PAYLOAD_BYTES: u64 = 383192;
pub const STANDARD_PROFILE: &str = "original-standard630-flag2-live19-668-v1";
pub const STAGE_EXPORT_SCHEMA: &str = "current-source-stage-export667-v1";
/// Roots the setter writes from frame values only (VS CB3; PS CB0/1/3/10).
pub const FRAME_ROOTS: [usize; 5] = [3, 14, 15, 17, 24];
/// Roots bound straight from the uploaded original bank (PS CB2/4/6).
pub const SOURCE_ROOTS: [usize; 3] = [16, 18, 20];
/// Original raw20 Standard vertex layout (format, offset) at locations 0..3,
/// the same layout the authored scene's Standard668 pipeline binds.
pub const RAW20: [(src::VertexFormat, u32); 4] =
    [(src::VertexFormat::Snorm16x4, 0), (src::VertexFormat::Snorm8x4, 8), (src::VertexFormat::Snorm8x4, 12), (src::VertexFormat::Float16x2, 16)];
/// Physically read PS images of the qualified pair: t10/t11/t12 material,
/// t34 IBL cube, t35/t37 environment (t36 is declared by no live path).
pub const PS_IMAGES: [u32; 6] = [10, 11, 12, 34, 35, 37];
/// Frames between a full canonical-setter audit of every cached root 0.
pub const ROOT0_AUDIT_PER_FRAME: usize = 4;
/// perf/bank_template (AUTHORED host policy): by default a viewer audits the cached
/// root-0 rows of ONE drawn window per frame, in rotation ([`StandardWindow::stage_frame_audited`]);
/// `D2R_ROOT0_AUDIT=all` audits every drawn window every frame (the former behaviour). A failed
/// audit fails as before.
pub fn root0_audit_all() -> bool {
    static ALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ALL.get_or_init(|| std::env::var("D2R_ROOT0_AUDIT").is_ok_and(|v| v == "all"))
}

/// Unresolved domain boundaries of the admitted Standard draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StandardBoundary {
    /// Standard668 qualified flag 2 + live19 lights; the streamed windows run
    /// flag 0 (unit light off) with an empty light grid.
    StandardFlag0EmptyGridUnqualified,
    /// The payload is consumed through the current consumed lineage (main's
    /// patched naga/wgpu, incl. the precise R2-R4 rules), newer than the
    /// lineage of the 875 A' capture that GPU-executed it.
    ConsumedLineageNewerThanSceneCapture,
    /// Terrain-then-models order instead of the scene's per-tile interleave.
    TerrainThenModelsOrder,
    /// s0/s1 from the original quality0 sampler table (886); the quality level
    /// selection beyond quality0 is unresolved.
    NativeSamplerTableUnresolved,
}
pub fn standard_boundaries() -> Vec<StandardBoundary> {
    use StandardBoundary::*;
    vec![StandardFlag0EmptyGridUnqualified, ConsumedLineageNewerThanSceneCapture, TerrainThenModelsOrder, NativeSamplerTableUnresolved]
}

// ------------------------------------------------------------- program ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindingKind {
    Uniform { size: u64 },
    Storage { min: u64 },
    Texture { cube: bool },
    /// receives_decals: a float 2D array (the decal receiver's t30 / t31 / t32 at 62 / 63 / 64).
    TextureArray,
    DepthArray,
    Sampler,
    ComparisonSampler,
}
/// Extents (t4 count, t5 indices, t8 records) of the light buffers Standard props allocate:
/// map_lights capacity, at least the 304 B the Standard pair reads and the lit particles' 1024 float4 (test
/// `map_foliage_stream::every_shared_light_consumer_accepts_the_same_t8`).
pub const LIGHT_BUFFER_BYTES: [u64; 3] = [crate::map_lights::TILED_T4_BYTES, crate::map_lights::TILED_T5_BYTES, crate::map_lights::T8_ALLOC_BYTES];
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reflected {
    pub group: u32,
    pub binding: u32,
    pub kind: BindingKind,
}
/// One qualified stage: validated naga module plus its used bindings.
pub struct StandardStage {
    pub module: naga::Module,
    pub entry: String,
    pub bindings: Vec<Reflected>,
    pub locations: Vec<u32>,
    pub payload_sha256: String,
    /// The qualified payload words (Vulkan passthrough route, 878c).
    pub words: std::sync::Arc<[u32]>,
}
pub struct StandardProgram {
    pub vertex: StandardStage,
    pub fragment: StandardStage,
    pub receipt: serde_json::Value,
}

fn type_size(layouter: &naga::proc::Layouter, module: &naga::Module, ty: naga::Handle<naga::Type>) -> Result<u64> {
    match &module.types[ty].inner {
        naga::TypeInner::Array { size: naga::ArraySize::Dynamic, stride, .. } => Ok(*stride as u64),
        naga::TypeInner::Struct { members, span } => {
            if let Some(last) = members.last() {
                if let naga::TypeInner::Array { size: naga::ArraySize::Dynamic, stride, .. } = module.types[last.ty].inner {
                    return Ok(last.offset as u64 + stride as u64);
                }
            }
            Ok(*span as u64)
        }
        _ => Ok(layouter[ty].size as u64),
    }
}
/// Parse, validate and reflect one payload. Only bindings the entry point
/// actually uses are returned (projected source-NULL declarations are unused).
pub fn reflect_stage(words: &[u8], expected_sha: &str, expected_bytes: u64, stage: naga::ShaderStage) -> Result<StandardStage> {
    need(words.len() as u64 == expected_bytes && hex(&Sha256::digest(words)) == expected_sha, "qualified Standard668 payload bytes/hash")?;
    need(words.len() % 4 == 0, "SPIR-V word alignment")?;
    let opts = naga::front::spv::Options { adjust_coordinate_space: false, strict_capabilities: true, block_ctx_dump_prefix: None };
    let module = naga::front::spv::Frontend::new(words.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())), &opts)
        .parse()
        .map_err(|e| bad(format!("SPIR-V parse: {e}")))?;
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .map_err(|e| bad(format!("naga validation: {e:?}")))?;
    need(module.entry_points.len() == 1 && module.entry_points[0].stage == stage, "single qualified entry point of the expected stage")?;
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
        let kind = match g.space {
            naga::AddressSpace::Uniform => BindingKind::Uniform { size: type_size(&layouter, &module, g.ty)? },
            naga::AddressSpace::Storage { access } => {
                need(!access.contains(naga::StorageAccess::STORE), "read-only storage")?;
                BindingKind::Storage { min: type_size(&layouter, &module, g.ty)? }
            }
            naga::AddressSpace::Handle => match &module.types[g.ty].inner {
                naga::TypeInner::Image { dim, arrayed: false, class: naga::ImageClass::Sampled { kind: naga::ScalarKind::Float, multi: false } } => {
                    need(matches!(dim, naga::ImageDimension::D2 | naga::ImageDimension::Cube), "2D/cube float image")?;
                    BindingKind::Texture { cube: *dim == naga::ImageDimension::Cube }
                }
                naga::TypeInner::Sampler { comparison: false } => BindingKind::Sampler,
                naga::TypeInner::Image { dim: naga::ImageDimension::D2, arrayed: true, class: naga::ImageClass::Sampled { kind: naga::ScalarKind::Float, multi: false } } => BindingKind::TextureArray,
                naga::TypeInner::Image { dim: naga::ImageDimension::D2, arrayed: true, class: naga::ImageClass::Depth { multi: false } } => BindingKind::DepthArray,
                naga::TypeInner::Sampler { comparison: true } => BindingKind::ComparisonSampler,
                other => return Err(bad(format!("unadmitted used handle {other:?} at {}/{}", rb.group, rb.binding))),
            },
            _ => return Err(bad("unadmitted global address space")),
        };
        bindings.push(Reflected { group: rb.group, binding: rb.binding, kind });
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
    let words = words.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<u32>>().into();
    Ok(StandardStage { entry: ep.name.clone(), module, bindings, locations, payload_sha256: expected_sha.into(), words })
}
/// Expected physical set of the qualified pair (Standard668 namespace:
/// CB = register, SRV = 32 + register, sampler = 96 + register; draw word 127).
pub fn check_physical_set(vertex: &StandardStage, fragment: &StandardStage) -> Result<()> {
    check_bindings(vertex, fragment, false)
}

pub(crate) fn check_bindings(vertex: &StandardStage, fragment: &StandardStage, shadows: bool) -> Result<()> {
    check_bindings_variant(vertex, fragment, shadows, false)
}

/// receives_decals: `decals` = the decal receiver (`standard_translate::decal_receiver_program`), a shadow
/// receiver that also reads t30 / t31 / t32 as float 2D arrays at 62 / 63 / 64.
pub(crate) fn check_bindings_variant(vertex: &StandardStage, fragment: &StandardStage, shadows: bool, decals: bool) -> Result<()> {
    check_bindings_variant_ext(vertex, fragment, shadows, decals, false)
}

pub(crate) fn check_bindings_variant_ext(
    vertex: &StandardStage,
    fragment: &StandardStage,
    shadows: bool,
    decals: bool,
    allow_t14: bool,
) -> Result<()> {
    need(shadows || !decals, "the decal receiver is a shadow receiver variant")?;
    let vs: Vec<(u32, u32)> = vertex.bindings.iter().map(|r| (r.group, r.binding)).collect();
    need(vs.iter().all(|(g, b)| *g == 0 && [0, 3, 127].contains(b)) && vs.contains(&(0, 0)) && vs.contains(&(0, 3)), "VS CB0/CB3 (+draw word) only")?;
    for r in &vertex.bindings {
        let ok = match (r.binding, &r.kind) {
            (0 | 3, BindingKind::Uniform { size }) => *size <= 1536,
            (127, BindingKind::Uniform { size }) => *size <= 16,
            _ => false,
        };
        need(ok, &format!("VS binding {r:?}"))?;
    }
    for r in &fragment.bindings {
        let ok = r.group == 1
            && match (r.binding, &r.kind) {
                (0 | 1 | 2 | 3 | 4 | 6 | 10, BindingKind::Uniform { size }) => *size <= 1536,
                (36, BindingKind::Storage { min }) => *min <= 4,
                (37, BindingKind::Storage { min }) => *min <= 1024,
                (40, BindingKind::Storage { min }) => *min <= 304,
                (46, BindingKind::Texture { cube: false }) => allow_t14,
                (b, BindingKind::Texture { cube }) if (32..96).contains(&b) => PS_IMAGES.contains(&(b - 32)) && *cube == (b == 66),
                (96 | 97, BindingKind::Sampler) => true,
                (71 | 72, BindingKind::DepthArray) | (99, BindingKind::Sampler) | (102, BindingKind::ComparisonSampler) => shadows,
                (62..=64, BindingKind::TextureArray) => decals,
                _ => false,
            };
        need(ok, &format!("PS binding outside the qualified physical set: {r:?}"))?;
    }
    if allow_t14 {
        need(
            fragment.bindings.iter().any(|r| r.binding == 46 && matches!(r.kind, BindingKind::Texture { cube: false })),
            "threshold variant reads ThresholdTexture at t14",
        )?;
    }
    if decals {
        need((62..=64).all(|b| fragment.bindings.iter().any(|r| r.binding == b)), "decal receiver reads the three decal arrays t30..t32")?;
    }
    if shadows {
        need([71, 72, 99, 102].iter().all(|b| fragment.bindings.iter().any(|r| r.binding == *b)),
            "shadow receiver uses both depth arrays and their s3/s6 samplers")?;
    }
    need(vertex.locations == vec![0, 1, 2, 3], &format!("VS raw20 locations 0..3 (actual {:?})", vertex.locations))?;
    // The qualified PS writes o0 (HDR) and o1 (normal) only; the scene's third
    // (velocity) attachment is never written by this pair.
    need(fragment.locations == vec![0, 1], &format!("PS targets HDR/normal (actual {:?})", fragment.locations))?;
    Ok(())
}
impl StandardProgram {
    /// `stage_export` is a `STAGE_EXPORT.private.json` of the authored scene
    /// path; its `standard_evidence` rows must name the map's original Standard
    /// DXBC and the pinned payload hashes. Payload files are read from the
    /// manifest's own directory.
    pub fn load(root: &Path, stage_export: &Path) -> Result<Arc<Self>> {
        let started = std::time::Instant::now();
        let originals = OriginalPrograms::load(root).map_err(rt)?;
        let dxbc = |p: Program| originals.get(p).map(|o| hex(&o.sha256)).ok_or_else(|| bad("original Standard program absent"));
        let (vs_dxbc, ps_dxbc) = (dxbc(Program::StandardVertex)?, dxbc(Program::StandardPixel)?);
        let manifest_bytes = std::fs::read(stage_export)?;
        let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes)?;
        need(manifest["schema"] == STAGE_EXPORT_SCHEMA, "authored scene stage export schema")?;
        let dir = stage_export.parent().ok_or_else(|| bad("stage export directory"))?;
        let mut rows = BTreeMap::new();
        for s in manifest["stages"].as_array().ok_or_else(|| bad("stage rows"))? {
            if s["role"] == "standard668" {
                rows.insert(s["stage"].as_str().unwrap_or("").to_string(), s.clone());
            }
        }
        need(rows.len() == 2, "exactly one qualified Standard668 pair in the export")?;
        let mut stages = vec![];
        for (name, dx, sha, n, st) in [
            ("Vertex", &vs_dxbc, VS_PAYLOAD_SHA256, VS_PAYLOAD_BYTES, naga::ShaderStage::Vertex),
            ("Fragment", &ps_dxbc, PS_PAYLOAD_SHA256, PS_PAYLOAD_BYTES, naga::ShaderStage::Fragment),
        ] {
            let r = rows.get(name).ok_or_else(|| bad("Standard668 stage row"))?;
            if r["source"]["dxbc_sha256"].as_str() != Some(dx.as_str()) {
                if !d2r_shader::compiler::version_tolerant() {
                    need(false, "export row names the map's original Standard DXBC")?;
                }
                eprintln!("VERSION WARN: standard: stage export {name} row was prepared from another Standard DXBC than the installed one; using the shipped payload");
            }
            need(r["payload_sha256"] == sha && r["spirv"]["sha256"] == sha && r["spirv"]["bytes"] == n, "export row names the pinned qualified payload")?;
            let file = r["spirv"]["path"].as_str().and_then(|p| p.rsplit(['/', '\\']).next()).ok_or_else(|| bad("payload file"))?;
            let words = std::fs::read(dir.join(file))?;
            stages.push((reflect_stage(&words, sha, n, st)?, r["prepared_key"].clone(), r["profile"].clone()));
        }
        let (fragment, fk, fp) = stages.pop().unwrap();
        let (vertex, vk, vp) = stages.pop().unwrap();
        check_physical_set(&vertex, &fragment)?;
        let receipt = serde_json::json!({
            "profile": STANDARD_PROFILE,
            "original_dxbc": {"vertex": vs_dxbc, "pixel": ps_dxbc},
            "payload_sha256": {"vertex": VS_PAYLOAD_SHA256, "pixel": PS_PAYLOAD_SHA256},
            "stage_export_sha256": hex(&Sha256::digest(&manifest_bytes)),
            "stage_export_prepared_keys": {"vertex": vk, "pixel": fk},
            "stage_export_native_profiles": {"vertex": vp, "pixel": fp},
            "used_bindings": {"vertex": vertex.bindings.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>(),
                              "pixel": fragment.bindings.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>()},
            "entry_points": {"vertex": vertex.entry, "pixel": fragment.entry},
            "boundaries": standard_boundaries().iter().map(|b| format!("{b:?}")).collect::<Vec<_>>(),
            "load_ms": started.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Arc::new(Self { vertex, fragment, receipt }))
    }
}

// ------------------------------------------------------- source checks ----

fn read(v: &src::ByteView) -> Result<Vec<u8>> {
    let mut b = vec![0; v.len() as usize];
    v.read_exact_at(0, &mut b).map_err(prep)?;
    Ok(b)
}
fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
/// Standard668 bank guards that remain required in the map domain (all but
/// the flag word, which follows the root unit-light decision).
pub fn standard_guards(bank: &[u8]) -> Result<()> {
    standard_directional_set_guards(bank, 1)
}
/// Check a frame bank built with a known original directional set instead of
/// the traversal's single key. The shader reads at most three three-row lights.
pub fn standard_directional_set_guards(bank: &[u8], expected_count: u32) -> Result<()> {
    standard_frame_guards(bank, expected_count, None)
}

fn standard_frame_guards(bank: &[u8], expected_count: u32, shadow_quality: Option<u32>) -> Result<()> {
    standard_frame_guards_with_decals(bank, expected_count, shadow_quality, false)
}
/// `decals`: a window bound with the decal receiver (`crate::model_decals`) may carry bit 16 (the decal loop gate).
fn standard_frame_guards_with_decals(bank: &[u8], expected_count: u32, shadow_quality: Option<u32>, decals: bool) -> Result<()> {
    need(bank.len() == BANK_BYTES, "whole28 bank")?;
    need(expected_count as usize <= d2r_map::environment::LIGHTS_PER_SET, "Standard directional set size")?;
    let tiles = d2r_map::bank_template::viewer_light_grid(); // The grid size the setter writes (1, 1 by default)
    let mut filter = shadow_quality.unwrap_or(0);
    // A window bound with a live quality (1..4) takes the
    // frame's filter mode, 0 (frame without a shadow fit) or the live Options quality; both slices carry the same mode.
    if shadow_quality.is_some_and(|q| q > 0) {
        let live = word(bank, 24 * 1536 + 31 * 16 + 12);
        need(live <= 4, &format!("Standard668 guard PS b10[31].w = filter mode 0..4 (actual {live:#x})"))?;
        filter = live;
    }
    for (cb, row, lane, value) in [(1, 0, 0, expected_count), (10, 31, 3, filter), (10, 33, 3, filter), (10, 85, 3, 0), (10, 86, 3, 0), (10, 13, 2, tiles[0]), (10, 13, 3, tiles[1])] {
        let at = (14 + cb) * 1536 + row * 16 + lane * 4;
        need(word(bank, at) == value, &format!("Standard668 guard PS b{cb}[{row}].{lane} = {value:#x} (actual {:#x})", word(bank, at)))?;
    }
    let flags = word(bank, 16 * 1536 + 320);
    need((flags & 16 == 0 || decals) && (flags & 2 != 0) == STANDARD_UNIT_LIGHT, "Standard bank flag: bit16 off (except decal receiver windows), unit light per host policy")
}
/// receives_decals: the per-draw root 16 copies (PS CB2) of a window, each as bound (the setter's root 16),
/// with CB2[20].x bit 16 ORed in when `on`.
#[cfg(test)]
fn decal_roots16<'a>(roots16: impl Iterator<Item = &'a [u8]>, on: bool) -> Vec<u8> {
    compose_roots16(roots16.map(|r| (r, None)), on)
}
/// The PS CB2[20].x word of one draw. The decoded original model PS (`ps_models_p`
/// via the translator) reads this word once, `CB2[20].x & (16, 2)`: 16 gates the decal loop, 2 gates the unit
/// (hero) light; no other bit of it is read (the point-light loop is not gated by CB2). `bound` is the setter's word
/// (bank flag word 0 with 2 ORed in per `STANDARD_UNIT_LIGHT`, bit 16 clear). `light_mask` is the placement's
/// `model.lightMask` (`None`: today's word): 2 stays only when both the setter and the placement carry it, and 16 is set
/// only in decal frames (`decal_on`) for placements whose mask carries it. Bits other than 2 and 16 keep the bound word.
pub fn draw_flags(bound: u32, light_mask: Option<u32>, decal_on: bool) -> u32 {
    match light_mask {
        None => if decal_on { bound | 16 } else { bound },
        Some(m) => (bound & !(2 | 16)) | (bound & m & 2) | if decal_on && m & 16 != 0 { 16 } else { 0 },
    }
}
/// The per-draw root 16 copies (PS CB2) of a window with each draw's flag word composed by
/// [`draw_flags`] from its bound copy and placement mask.
fn compose_roots16<'a>(roots16: impl Iterator<Item = (&'a [u8], Option<u32>)>, decal_on: bool) -> Vec<u8> {
    gated_roots16(roots16, decal_on, None)
}

// Aliases share a fixed PS CB2 offset. The rows must remain interchangeable
// both with the placement masks applied and with the decal gate toggled.
fn root16_alias_key(root: &[u8], receiver: bool, mask: Option<u32>) -> (&[u8], bool, Option<u32>) {
    (root, receiver, mask.map(|bits| bits & (2 | 16)))
}

// A decal-only receiver can restrict bit 16 without changing the donor's unit-light decision.
fn gated_roots16<'a>(roots16: impl Iterator<Item = (&'a [u8], Option<u32>)>, decal_on: bool, receivers: Option<&[bool]>) -> Vec<u8> {
    let mut staged = Vec::new();
    for (i, (r, mask)) in roots16.enumerate() {
        staged.extend_from_slice(r);
        let at = staged.len() - r.len() + (FLAGS_AT - 16 * 1536);
        let w = u32::from_le_bytes(staged[at..at + 4].try_into().unwrap());
        let enabled = decal_on && receivers.is_none_or(|rows| rows[i]);
        staged[at..at + 4].copy_from_slice(&draw_flags(w, mask, enabled).to_le_bytes());
    }
    staged
}
/// Default on; `D2R_MODEL_LIGHTMASK=0` (or the `nolightmask` probe variant) keeps
/// every draw on the setter's word (the unit light on every model, the decal gate on every decal receiver draw).
pub fn lightmask_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("D2R_MODEL_LIGHTMASK").is_ok_and(|v| v.trim() == "0"))
}
fn root(b: &[u8], r: usize) -> &[u8] {
    &b[r * 1536..(r + 1) * 1536]
}
/// The canonical current bank of one model.
pub fn current_bank(source: &[u8], frame: &AuthoredFrame, rows: &MapSetterRows) -> Result<Vec<u8>> {
    patch_map_bank45(source, frame, &rows.sh, &rows.day, &rows.exposure, STANDARD_UNIT_LIGHT)
}
fn group_key(source: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    for r in FRAME_ROOTS {
        h.update(root(source, r));
    }
    h.finalize().into()
}

// ------------------------------------------------------ mirror (910) ----
/// Byte offset of CB0[16].x (VS root 0), the model VS tangent-frame sign
/// (`o3.w = ATTR2.w * CB0[16].x`, research 910 items 1/4).
pub const TANGENT_SIGN_AT: usize = 16 * 16;
/// World rows (row-vector, rows 0..3) of a root 0.
pub fn root0_world(root0: &[u8]) -> [f32; 16] {
    std::array::from_fn(|k| f32::from_le_bytes(root0[k * 4..k * 4 + 4].try_into().unwrap()))
}
/// Per-placement mirror selector (research 910 item 1, STATIC + EMULATED): the
/// instantiation writer stores `0.0 > det` (strict, f32) of the
/// world's upper 3x3 (`dot(row0, cross(row1, row2))`, scale included, rows as
/// stored) into a render-transform byte once per instance; per-frame
/// transform updates never rewrite it.
pub fn mirror_selector(world: &[f32; 16]) -> bool {
    let r = |i: usize| [world[i * 4], world[i * 4 + 1], world[i * 4 + 2]];
    let (a, b, c) = (r(0), r(1), r(2));
    let cross = [b[1] * c[2] - b[2] * c[1], b[2] * c[0] - b[0] * c[2], b[0] * c[1] - b[1] * c[0]];
    0.0 > a[0] * cross[0] + a[1] * cross[1] + a[2] * cross[2]
}
/// CB0[16].x written from the same byte by the item builder:
/// -1.0 for mirrored placements, +1.0 otherwise.
pub fn tangent_sign(mirrored: bool) -> f32 {
    if mirrored { -1.0 } else { 1.0 }
}
/// Mirrored pipeline variant of a model pass (910 item 1, STATIC): a copy of the pass raster state with cull FRONT, forced also
/// over a base cull NONE; front face (CCW) and depth state unchanged. The
/// variant also swaps the stencil front/back ops; these passes use no stencil.
/// The recorder binds it per draw when the selector byte is 1.
pub fn mirrored_primitive(base: wgpu::PrimitiveState) -> wgpu::PrimitiveState {
    wgpu::PrimitiveState { cull_mode: Some(wgpu::Face::Front), ..base }
}
/// Raster state of the Standard props pass (host base: cull NONE, CCW front)
/// and its mirrored variant.
pub fn standard_primitive(mirrored: bool) -> wgpu::PrimitiveState {
    let base = wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Ccw, cull_mode: None, ..Default::default() };
    if mirrored { mirrored_primitive(base) } else { base }
}

/// One admitted model draw of a window (CPU facts, no GPU access).
#[derive(Clone)]
pub struct ModelFacts {
    pub mesh: usize,
    pub index_count: u32,
    pub(crate) vertices: Key,
    pub(crate) indices: Key,
    pub(crate) bank: Key,
    pub(crate) material_pages: Arc<[u8]>,
    pub group: usize,
    /// slot -> uploaded texture identity, for every PS image the pair reads.
    pub images: Vec<(u32, String)>,
    pub root0: Vec<u8>,
    /// 900: the setter's root 16 (PS CB2: the uploaded original with the unit-light flag).
    pub root16: Vec<u8>,
    /// 910: mirror selector of the placement ([`mirror_selector`] of the root 0 world).
    pub mirrored: bool,
}
fn material_pages_of(bank: &[u8]) -> [&[u8]; 2] {
    [root(bank, 18), root(bank, 20)]
}
fn material_first<'a>(first: &mut std::collections::HashMap<&'a [u8], usize>, pages: &'a [u8], i: usize) -> usize {
    *first.entry(pages).or_insert(i)
}
/// Admitted Standard domain of one window: per-draw facts, the per-group
/// representative source banks and the bind-time frame proof.
#[derive(Clone)]
pub struct StandardSourceFacts {
    pub models: Vec<ModelFacts>,
    pub group_sources: Vec<Arc<[u8]>>,
    pub refused: Vec<(usize, String)>,
    pub distinct_geometry: usize,
    pub distinct_textures: usize,
    pub logical_bytes: u64,
    pub base_flags: BTreeMap<u32, usize>,
    /// 930: census of the uploaded banks' CB2[21].z (bits) before the steady-state AO weight 1.0.
    pub source_ao_weights: BTreeMap<u32, usize>,
    pub check_ms: f64,
    /// parts 2b: packet draw index of the first AlphaThresholdMaterial draw (producer
    /// provenance `alphaThresholdFirst`); those draws keep their roots here but are recorded by
    /// `map_alpha_threshold`, never with the Standard program. `None` = all Standard.
    pub alpha_threshold_first: Option<usize>,
    /// parts 2f: packet draw index of the first GrungeMaterial draw (producer provenance
    /// `grungeFirst`, after the AT draws). Not Standard draws (they lie past
    /// `alpha_threshold_first`); `map_alpha_threshold` draws them with the weighted grunge
    /// pass instead of the AT passes. `None` = no grunge draws.
    pub grunge_first: Option<usize>,
}
/// parts 2b: whether packet mesh `mesh` (draw index + 1) is drawn by the Standard program.
pub fn standard_program_draw(mesh: usize, alpha_threshold_first: Option<usize>) -> bool {
    alpha_threshold_first.is_none_or(|n| mesh.saturating_sub(1) < n)
}
impl StandardSourceFacts {
    /// The same facts with the producer's `alphaThresholdFirst` (window row provenance).
    pub fn with_alpha_threshold_first(&self, n: Option<usize>) -> Self {
        Self { alpha_threshold_first: n, ..self.clone() }
    }
    /// parts 2f: the same facts with the producer's `grungeFirst` (window row provenance).
    pub fn with_grunge_first(&self, n: Option<usize>) -> Self {
        Self { grunge_first: n, ..self.clone() }
    }
    /// Admitted draws the Standard program records (the coverage count of this domain).
    pub fn standard_admitted(&self) -> usize {
        self.models.iter().filter(|m| standard_program_draw(m.mesh, self.alpha_threshold_first)).count()
    }
}
fn image_shape_ok(slot: u32, d: &src::TextureDescriptor) -> bool {
    d.width > 0 && d.mips > 0 && d.layers == if slot == 34 { 6 } else { 1 }
}
/// Every source-side admission check of the Standard domain, run off the
/// frame thread when a window is prepared. `frames` are two frames of the
/// authored camera at different focus points (translation-invariance proof).
pub fn check_standard_source(source: &RendererPrepared, frames: [&AuthoredFrame; 2], rows: &MapSetterRows) -> Result<StandardSourceFacts> {
    let started = std::time::Instant::now();
    source.check().map_err(prep)?;
    let packet = source.packet(0).map_err(prep)?;
    need(packet.profile() == src::Profile::SourceBank && packet.extent() == [WIDTH, HEIGHT], "SourceBank45 native1080 packet")?;
    let mut common = BTreeMap::new();
    for b in packet.terrain().bindings() {
        need(b.stage() == src::BindingStage::VertexPixelMask(2), "common images are pixel-stage")?;
        common.insert(b.slot(), b.texture().clone());
    }
    // mesh: the upload plan's key (stored mesh keys / backing identity), no content hash.
    let key = |v: &src::ByteView, role| -> Result<Key> { gpu::buffer_key(v, role).map_err(rt) };
    let mut models = vec![];
    let mut refused = vec![];
    let mut groups: BTreeMap<[u8; 32], usize> = BTreeMap::new();
    let mut group_sources: Vec<Arc<[u8]>> = vec![];
    let mut group_frame_roots: Vec<Vec<u8>> = vec![];
    let mut materials: std::collections::HashSet<Arc<[u8]>> = std::collections::HashSet::new();
    let mut geometry = BTreeSet::new();
    let mut textures = BTreeSet::new();
    let mut base_flags = BTreeMap::new();
    let mut source_ao_weights = BTreeMap::new();
    let mut logical = 0u64;
    for (n, m) in packet.models().iter().enumerate() {
        let mesh = n + 1;
        let r: Result<ModelFacts> = (|| {
            need(m.stride() == 20 && m.topology() == src::Topology::TriangleList, "raw20 triangle-list Standard mesh")?;
            need(m.index_count() > 0 && m.index_count() % 3 == 0 && m.indices().len() == m.index_count() as u64 * 4, "complete u32 triangle list")?;
            need(m.vertices().len() == m.vertex_count() as u64 * 20 && m.vertex_count() > 0, "complete raw20 vertices")?;
            let attrs: Vec<(src::VertexFormat, u32)> = m.attributes().iter().map(|a| (a.format, a.offset)).collect();
            need(attrs == RAW20, &format!("original raw20 attribute layout (actual {attrs:?})"))?;
            let source = read(m.constants())?;
            need(source.len() == BANK_BYTES, "whole28 model bank")?;
            *base_flags.entry(word(&source, 16 * 1536 + 320)).or_insert(0usize) += 1;
            *source_ao_weights.entry(word(&source, AO_WEIGHT_AT)).or_insert(0usize) += 1;
            let mut images: BTreeMap<u32, Arc<src::Texture>> = common.clone();
            for b in m.bindings() {
                need(b.stage() == src::BindingStage::VertexPixelMask(2), "Standard material images are pixel-stage")?;
                images.insert(b.slot(), b.texture().clone());
            }
            let mut bound = vec![];
            for slot in PS_IMAGES {
                let t = images.get(&slot).ok_or_else(|| bad(format!("model lacks original image t{slot}; NULL may not be fabricated")))?;
                need(image_shape_ok(slot, &t.descriptor()), &format!("original image t{slot} shape"))?;
                bound.push((slot, t.identity().to_string()));
            }
            // Canonical setter at two camera translations: guards, untouched
            // source roots, translation-invariant root 0.
            let a = current_bank(&source, frames[0], rows)?;
            let b = current_bank(&source, frames[1], rows)?;
            standard_guards(&a)?;
            for r in SOURCE_ROOTS {
                if r == 16 && STANDARD_UNIT_LIGHT {
                    // 900: only the flag word may differ, by exactly the unit-light value 2.
                    let w = |b: &[u8]| u32::from_le_bytes(b[FLAGS_AT..FLAGS_AT + 4].try_into().unwrap());
                    let (mut x, mut y) = (root(&a, 16).to_vec(), root(&source, 16).to_vec());
                    x[320..324].fill(0);
                    y[320..324].fill(0);
                    need(x == y && w(&a) == w(&source) | 2, "setter changed source root 16 only by the unit-light flag value 2")?;
                } else {
                    need(root(&a, r) == root(&source, r), &format!("setter left source root {r} unchanged"))?;
                }
            }
            need(root(&a, 0) == root(&b, 0), "root 0 invariant under camera translation")?;
            // 910: the selector byte also drives CB0[16].x; the source bank must carry that sign.
            let mirrored = mirror_selector(&root0_world(root(&a, 0)));
            let sign = f32::from_le_bytes(root(&a, 0)[TANGENT_SIGN_AT..TANGENT_SIGN_AT + 4].try_into().unwrap());
            need(sign == tangent_sign(mirrored), &format!("CB0[16].x tangent sign {sign} = mirror selector {mirrored}"))?;
            let gk = group_key(&source);
            let group = *groups.entry(gk).or_insert_with(|| {
                group_sources.push(source.clone().into());
                group_frame_roots.push(FRAME_ROOTS.iter().flat_map(|r| root(&a, *r).to_vec()).collect());
                group_sources.len() - 1
            });
            let frame_roots: Vec<u8> = FRAME_ROOTS.iter().flat_map(|r| root(&a, *r).to_vec()).collect();
            need(frame_roots == group_frame_roots[group], "frame roots equal to the group representative's setter result")?;
            let pages = material_pages_of(&source).concat();
            let material_pages = materials.get(pages.as_slice()).cloned().unwrap_or_else(|| {
                let pages: Arc<[u8]> = pages.into();
                materials.insert(pages.clone());
                pages
            });
            Ok(ModelFacts {
                mesh,
                index_count: m.index_count(),
                vertices: key(m.vertices(), BufferRole::Vertex)?,
                indices: key(m.indices(), BufferRole::Index)?,
                bank: key(m.constants(), BufferRole::ConstantBank)?,
                material_pages,
                group,
                images: bound,
                root0: root(&a, 0).to_vec(),
                root16: steady_state_ao_weight(root(&a, 16)),
                mirrored,
            })
        })();
        match r {
            Ok(f) => {
                geometry.insert((f.vertices.clone(), f.indices.clone()));
                for (_, id) in &f.images {
                    textures.insert(id.clone());
                }
                logical += m.vertices().len() + m.indices().len() + m.constants().len();
                models.push(f);
            }
            Err(e) => refused.push((mesh, e.to_string())),
        }
    }
    Ok(StandardSourceFacts {
        distinct_geometry: geometry.len(),
        distinct_textures: textures.len(),
        models,
        group_sources,
        refused,
        logical_bytes: logical,
        base_flags,
        source_ao_weights,
        check_ms: started.elapsed().as_secs_f64() * 1e3,
        alpha_threshold_first: None,
        grunge_first: None,
    })
}

// ----------------------------------------------------------------- GPU ----

#[derive(Clone)]
pub struct StandardPipeline {
    pub pipeline: wgpu::RenderPipeline,
    /// 910: the mirrored (cull FRONT) variant, bound per draw for mirrored placements.
    pub pipeline_mirrored: wgpu::RenderPipeline,
    layouts: [wgpu::BindGroupLayout; 2],
    vertex_bindings: Vec<Reflected>,
    fragment_bindings: Vec<Reflected>,
    samplers: [wgpu::Sampler; 2],
    pub lights: [wgpu::Buffer; 3],
    draw_word: wgpu::Buffer,
    /// The qualified Standard PS module and entry, unchanged, for the
    /// key-4 (GPU-skinned) actor pipeline that pairs it with the original skinned VS.
    pub ps: (wgpu::ShaderModule, String),
    /// Fragment IR backing [`Self::ps`] for derived cut-out pipelines.
    pub ps_ir: Arc<naga::Module>,
    /// Standard depth prepass + EQUAL colour (off: `D2R_STANDARD_PREZ=0`).
    pub prez: Option<Prez>,
    /// [plain, mirrored] semi-transparent Standard pipelines
    /// reusing the exact original `vs_models_v` + `ps_models_p` with constant-alpha blend and read-only depth.
    pub transparent: [wgpu::RenderPipeline; 2],
    /// [plain, mirrored] additive doorway-highlight Standard pipelines for hovered
    /// `LitVersion == 1` level warps (`base * (1 + highlightBrightnessAdjustment)`, depth EQUAL, no depth write).
    pub highlight: [wgpu::RenderPipeline; 2],
    /// receives_decals: the decal arrays t30 / t31 / t32 a decal receiver pipeline binds at 62 / 63 / 64
    /// (`crate::model_decals`); None on every other Standard pipeline.
    pub decal_arrays: Option<[wgpu::TextureView; 3]>,
    /// The qualified Standard VS module and entry (naga route; None on the Vulkan passthrough route),
    /// for the fade rows ([`Self::install_ghost`]).
    ghost_vertex_shader: Option<(wgpu::ShaderModule, String)>,
    /// The original roof fade rows (layer depth, weighted colour, ghost depth dither); None = the
    /// constant-alpha stand-in.
    ghost: Option<Arc<GhostRows>>,
    instanced: Arc<std::sync::OnceLock<Option<InstancedPipelines>>>,
    instanced_recipe: Option<Arc<(naga::Module, Vec<wgpu::BindGroupLayoutEntry>, String)>>,
}

#[derive(Clone)]
struct InstancedPipelines {
    layout0: wgpu::BindGroupLayout,
    depth: [wgpu::RenderPipeline; 2],
    equal: [wgpu::RenderPipeline; 2],
    transparent: [wgpu::RenderPipeline; 2],
    highlight: [wgpu::RenderPipeline; 2],
    block: u32,
    slot: u32,
    max: u32,
}

/// Typed bindings of a Standard window with the original shadow reads enabled.
#[derive(Clone, Copy)]
pub struct StandardShadows<'a> {
    pub directional: &'a wgpu::TextureView,
    pub spots: &'a wgpu::TextureView,
    pub point_clamp: &'a wgpu::Sampler,
    pub comparison: &'a wgpu::Sampler,
    pub spot_matrices: &'a wgpu::Buffer,
    pub quality: u32,
}
/// The original registers Standard under pass key 4 (depth prepass,
/// depth write) and key 1 (colour, depth EQUAL, no write). Host form here: the same qualified VS with no PS writes the depth in the
/// depth-only terrain pass; the colour pass keeps the qualified pair with EQUAL. Standard has no discard, so the
/// depth equals the single-pass depth. HOST DIFFERENCE: the original key-4 programs (`models_shadows_v` +
/// `models_velocity_p`, velocity output) are not used yet; this prepass writes no velocity.
#[derive(Clone)]
pub struct Prez {
    /// [plain, mirrored] depth-only prepass.
    pub depth: [wgpu::RenderPipeline; 2],
    /// [plain, mirrored] colour, depth EQUAL, no write.
    pub equal: [wgpu::RenderPipeline; 2],
}
/// loadperf Report 85: give `StandardPipeline` depth prepass (`fragment: None`) a 1-group
/// pipeline layout (group 0 only) so depth bundles never bind per-draw pixel `group1` (~15 textures/buffers
/// per draw), and sort depth-only chunk draws by `(mirrored, vb, ib)` with VB/IB dedup.
/// Off: `D2R_STD_PREZ_GROUP0=0`.
pub const STD_PREZ_GROUP0_ENV: &str = "D2R_STD_PREZ_GROUP0";
pub(crate) fn std_prez_group0_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std_prez_group0_for(std::env::var(STD_PREZ_GROUP0_ENV).ok().as_deref()))
}
fn std_prez_group0_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}
fn std_buf_key(b: &wgpu::Buffer) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

/// The Standard depth prepass is ON by default (GPU result 2026-11-22: Standard -0.76 / -0.56 ms at 4K, prepass
/// +0.20 / +0.10 ms, pixels at the A/A floor); `D2R_STANDARD_PREZ=0` = the former single pass. Needs
/// the terrainlast depth-only terrain pass (the prepass records there).
pub fn prez_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("D2R_STANDARD_PREZ").map_or(true, |v| v.trim() != "0");
        let on = asked && crate::map_terrain::terrain_last();
        println!(
            "906 STANDARD_PREZ {} (Standard depth prepass in the terrain depth pass, colour EQUAL; needs terrainlast; D2R_STANDARD_PREZ=0 = former single pass)",
            if on { "on" } else if asked { "REFUSED (terrainlast off)" } else { "off" }
        );
        on
    })
}
/// The layout entry rule of this pipeline (dynamic bank roots), for map_gpuskin.
pub fn layout_entry(r: &Reflected, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    entry(r, vis)
}
fn entry(r: &Reflected, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    let dynamic = r.group == 0 && matches!(r.binding, 0 | 3) || r.group == 1 && matches!(r.binding, 0 | 1 | 3 | 10);
    let ty = match &r.kind {
        BindingKind::Uniform { size } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: wgpu::BufferSize::new(*size),
        },
        BindingKind::Storage { min } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(*min),
        },
        BindingKind::Texture { cube } => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: if *cube { wgpu::TextureViewDimension::Cube } else { wgpu::TextureViewDimension::D2 },
            multisampled: false,
        },
        BindingKind::Sampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        BindingKind::ComparisonSampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
        BindingKind::TextureArray => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
        BindingKind::DepthArray => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
    };
    wgpu::BindGroupLayoutEntry { binding: r.binding, visibility: vis, ty, count: None }
}
/// Dynamic uniform roots per draw: VS (root0 buffer, CB3) and PS CB0/1/3/10.
pub const DYNAMIC_PER_DRAW: usize = 6;
/// Dynamic uniform roots for an opaque alpha-threshold draw: the standard 6 plus dynamic PS CB4.
pub const DYNAMIC_THRESHOLD_PER_DRAW: usize = 7;

fn entry_with_dynamic_cb4(r: &Reflected, vis: wgpu::ShaderStages, dynamic_cb4: bool) -> wgpu::BindGroupLayoutEntry {
    let dynamic = (r.group == 0 && matches!(r.binding, 0 | 3))
        || (r.group == 1 && (matches!(r.binding, 0 | 1 | 3 | 10) || (dynamic_cb4 && r.binding == 4)));
    let ty = match &r.kind {
        BindingKind::Uniform { size } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: wgpu::BufferSize::new(*size),
        },
        BindingKind::Storage { min } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(*min),
        },
        BindingKind::Texture { cube } => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: if *cube { wgpu::TextureViewDimension::Cube } else { wgpu::TextureViewDimension::D2 },
            multisampled: false,
        },
        BindingKind::Sampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        BindingKind::ComparisonSampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
        BindingKind::TextureArray => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
        BindingKind::DepthArray => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
    };
    wgpu::BindGroupLayoutEntry { binding: r.binding, visibility: vis, ty, count: None }
}

/// Opaque `ps_models_p` threshold pipeline (`ALPHA_THRESHOLD` 2 or 3) with dynamic PS `CB4` (binding 4)
/// and `ThresholdTexture` at `t14` (binding 46) for per-instance material property fades.
#[cfg(feature = "iridia-adapter")]
pub struct StandardThresholdPipeline {
    pub pipeline: wgpu::RenderPipeline,
    pub layouts: [wgpu::BindGroupLayout; 2],
    pub vertex_bindings: Vec<Reflected>,
    pub fragment_bindings: Vec<Reflected>,
    pub cb4_dynamic_slot: usize,
    pub fragment_dynamic_count: usize,
}

#[cfg(feature = "iridia-adapter")]
impl StandardThresholdPipeline {
    pub fn new(device: &wgpu::Device, program: &StandardProgram) -> Result<Self> {
        need(
            device.limits().max_dynamic_uniform_buffers_per_pipeline_layout as usize >= DYNAMIC_THRESHOLD_PER_DRAW,
            "7 dynamic uniform buffers for threshold pipeline",
        )?;
        let e0: Vec<_> = program.vertex.bindings.iter().map(|r| entry_with_dynamic_cb4(r, wgpu::ShaderStages::VERTEX, true)).collect();
        let e1: Vec<_> = program.fragment.bindings.iter().map(|r| entry_with_dynamic_cb4(r, wgpu::ShaderStages::FRAGMENT, true)).collect();
        let mut cb4_dynamic_slot = None;
        let mut fragment_dynamic_count = 0usize;
        for (r, e) in program.fragment.bindings.iter().zip(&e1) {
            if matches!(e.ty, wgpu::BindingType::Buffer { has_dynamic_offset: true, .. }) {
                if r.binding == 4 {
                    cb4_dynamic_slot = Some(fragment_dynamic_count);
                }
                fragment_dynamic_count += 1;
            }
        }
        let cb4_dynamic_slot = cb4_dynamic_slot.ok_or_else(|| bad("threshold PS missing dynamic CB4 binding"))?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let vs = crate::shader_checks::game_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("Standard threshold VS (vs_models_v)"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(program.vertex.module.clone())),
            },
        );
        let ps = crate::shader_checks::game_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("Standard threshold PS (ps_models_p)"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(program.fragment.module.clone())),
            },
        );
        let layouts = [e0, e1].map(|e| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Standard threshold bind group"),
                entries: &e,
            })
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Standard threshold pipeline layout"),
            bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1])],
            immediate_size: 0,
        });
        let attrs: Vec<wgpu::VertexAttribute> = RAW20
            .iter()
            .enumerate()
            .map(|(i, (f, o))| wgpu::VertexAttribute {
                format: match f {
                    src::VertexFormat::Snorm16x4 => wgpu::VertexFormat::Snorm16x4,
                    src::VertexFormat::Snorm8x4 => wgpu::VertexFormat::Snorm8x4,
                    _ => wgpu::VertexFormat::Float16x2,
                },
                offset: *o as u64,
                shader_location: i as u32,
            })
            .collect();
        let targets = crate::formats::opaque_formats()
            .map(|format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL }));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Standard opaque alpha-threshold props"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &vs,
                entry_point: Some(&program.vertex.entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
            },
            primitive: standard_primitive(false),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::scene_marks::scene_depth_format(device),
                depth_write_enabled: Some(true),
                depth_compare: Some(crate::map_terrain::HOST_DEPTH.compare()),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &ps,
                entry_point: Some(&program.fragment.entry),
                compilation_options: Default::default(),
                targets: &targets,
            }),
            multiview_mask: None,
            cache: None,
        });
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("Standard threshold pipeline validation: {e}")));
        }
        Ok(Self {
            pipeline,
            layouts,
            vertex_bindings: program.vertex.bindings.clone(),
            fragment_bindings: program.fragment.bindings.clone(),
            cb4_dynamic_slot,
            fragment_dynamic_count,
        })
    }
}

#[cfg(feature = "iridia-adapter")]
struct ThresholdPipelineCache {
    device: wgpu::Device,
    entries: Vec<(crate::standard_translate::StandardVariant, u8, Arc<StandardThresholdPipeline>)>,
}

#[cfg(feature = "iridia-adapter")]
static THRESHOLD_PIPELINE_CACHE: std::sync::Mutex<Option<ThresholdPipelineCache>> = std::sync::Mutex::new(None);

/// One builder at a time: a frame that needs a pipeline the worker is making waits for it, not for a second build.
#[cfg(feature = "iridia-adapter")]
static THRESHOLD_BUILD: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(feature = "iridia-adapter")]
struct PrimaryThresholdPipelineCache {
    device: wgpu::Device,
    entries: Vec<(crate::standard_translate::StandardVariant, Arc<StandardPipeline>)>,
}

#[cfg(feature = "iridia-adapter")]
static PRIMARY_THRESHOLD_PIPELINE_CACHE: std::sync::Mutex<Option<PrimaryThresholdPipelineCache>> = std::sync::Mutex::new(None);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct StandardPipelineKey {
    vertex_sha256: String,
    fragment_sha256: String,
    vertex_entry: String,
    fragment_entry: String,
    vulkan_passthrough: bool,
    prez: bool,
    prez_group0: bool,
    opaque_formats: [wgpu::TextureFormat; 2],
    depth_format: wgpu::TextureFormat,
    shader_unchecked: bool,
}

#[derive(Clone)]
struct CachedStandardPipelines {
    pipeline: wgpu::RenderPipeline,
    pipeline_mirrored: wgpu::RenderPipeline,
    prez: Option<Prez>,
    transparent: [wgpu::RenderPipeline; 2],
    highlight: [wgpu::RenderPipeline; 2],
    layouts: [wgpu::BindGroupLayout; 2],
    ps: (wgpu::ShaderModule, String),
    ps_ir: Arc<naga::Module>,
    ghost_vertex_shader: Option<(wgpu::ShaderModule, String)>,
}

struct StandardPipelineCache {
    device: wgpu::Device,
    entries: std::collections::HashMap<StandardPipelineKey, CachedStandardPipelines>,
}

static STANDARD_PIPELINE_CACHE: std::sync::Mutex<Option<StandardPipelineCache>> = std::sync::Mutex::new(None);
static STANDARD_PIPELINE_CACHE_STATS: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

/// Returns `(misses, hits)` for the device-scoped `StandardPipeline` cache.
pub fn pipeline_cache_stats() -> (u64, u64) {
    (
        STANDARD_PIPELINE_CACHE_STATS[0].load(Ordering::Relaxed),
        STANDARD_PIPELINE_CACHE_STATS[1].load(Ordering::Relaxed),
    )
}

/// Drops all cached `StandardPipeline` and `StandardThresholdPipeline` handles (called when the
/// shared GPU device retires or on standalone teardown). Returns total cached entries released.
/// Idempotent.
pub fn release_pipeline_cache() -> usize {
    let mut released = 0usize;
    if let Ok(mut slot) = STANDARD_PIPELINE_CACHE.lock() {
        released += slot.take().map_or(0, |c| c.entries.len());
    }
    #[cfg(feature = "iridia-adapter")]
    if let Ok(mut slot) = THRESHOLD_PIPELINE_CACHE.lock() {
        released += slot.take().map_or(0, |c| c.entries.len());
    }
    #[cfg(feature = "iridia-adapter")]
    if let Ok(mut slot) = PRIMARY_THRESHOLD_PIPELINE_CACHE.lock() {
        released += slot.take().map_or(0, |c| c.entries.len());
    }
    released
}

fn standard_pipeline_cache_get(device: &wgpu::Device, key: &StandardPipelineKey) -> Option<CachedStandardPipelines> {
    let slot = STANDARD_PIPELINE_CACHE.lock().ok()?;
    let hit = slot.as_ref().filter(|c| c.device == *device)?.entries.get(key).cloned();
    STANDARD_PIPELINE_CACHE_STATS[hit.is_some() as usize].fetch_add(1, Ordering::Relaxed);
    hit
}

fn standard_pipeline_cache_put(device: &wgpu::Device, key: StandardPipelineKey, value: CachedStandardPipelines) {
    let Ok(mut slot) = STANDARD_PIPELINE_CACHE.lock() else { return };
    if slot.as_ref().is_none_or(|c| c.device != *device) {
        *slot = Some(StandardPipelineCache { device: device.clone(), entries: std::collections::HashMap::new() });
    }
    if let Some(c) = slot.as_mut() {
        c.entries.insert(key, value);
    }
}

#[cfg(feature = "iridia-adapter")]
fn cached_threshold(device: &wgpu::Device, variant: crate::standard_translate::StandardVariant, alpha_threshold: u8) -> Option<Arc<StandardThresholdPipeline>> {
    let guard = THRESHOLD_PIPELINE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let entries = &guard.as_ref().filter(|c| c.device == *device)?.entries;
    entries.iter().find(|(v, a, _)| *v == variant && *a == alpha_threshold).map(|(_, _, hit)| Arc::clone(hit))
}

/// Device-cached opaque threshold pipeline (`ALPHA_THRESHOLD` 2 or 3) matching `pipeline`'s shadow/decal variant.
/// Holds only the active device's compiled pipelines and never caches transient build errors.
#[cfg(feature = "iridia-adapter")]
pub fn threshold_pipeline(
    device: &wgpu::Device,
    pipeline: &StandardPipeline,
    alpha_threshold: u8,
) -> Result<Arc<StandardThresholdPipeline>> {
    let variant = pipeline.variant();
    if let Some(hit) = cached_threshold(device, variant, alpha_threshold) {
        return Ok(hit);
    }
    let _build = THRESHOLD_BUILD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = cached_threshold(device, variant, alpha_threshold) {
        return Ok(hit);
    }
    let _span = d2r_assets::hitch::span(format!("threshold pipeline {alpha_threshold}"));
    let built = crate::standard_translate::threshold_program(alpha_threshold, variant)
        .and_then(|(prog, _)| StandardThresholdPipeline::new(device, &prog).map(Arc::new).map_err(|e| e.to_string()))
        .map_err(bad)?;
    let mut guard = THRESHOLD_PIPELINE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_none_or(|c| c.device != *device) {
        *guard = Some(ThresholdPipelineCache { device: device.clone(), entries: Vec::new() });
    }
    if let Some(cache) = guard.as_mut() {
        cache.entries.push((variant, alpha_threshold, Arc::clone(&built)));
    }
    Ok(built)
}

#[cfg(feature = "iridia-adapter")]
fn cached_primary_threshold(device: &wgpu::Device, variant: crate::standard_translate::StandardVariant) -> Option<Arc<StandardPipeline>> {
    let guard = PRIMARY_THRESHOLD_PIPELINE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let entries = &guard.as_ref().filter(|c| c.device == *device)?.entries;
    entries.iter().find(|(v, _)| *v == variant).map(|(_, hit)| Arc::clone(hit))
}

/// Device-cached opaque primary alpha-threshold `StandardPipeline` (`ALPHA_THRESHOLD = 1`,
/// discarding `albedo.a < cb4[0].x` with static per-draw `CB4`) matching `pipeline`'s shadow/decal variant.
#[cfg(feature = "iridia-adapter")]
pub fn primary_threshold_pipeline(
    device: &wgpu::Device,
    pipeline: &StandardPipeline,
) -> Result<Arc<StandardPipeline>> {
    let variant = pipeline.variant();
    if let Some(hit) = cached_primary_threshold(device, variant) {
        return Ok(hit);
    }
    let _build = THRESHOLD_BUILD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = cached_primary_threshold(device, variant) {
        return Ok(hit);
    }
    let _span = d2r_assets::hitch::span("threshold pipeline 1");
    let built = crate::standard_translate::threshold_program(1, variant)
        .and_then(|(prog, _)| StandardPipeline::new_on(device, &prog, false).map(Arc::new).map_err(|e| e.to_string()))
        .map_err(bad)?;
    let mut guard = PRIMARY_THRESHOLD_PIPELINE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_none_or(|c| c.device != *device) {
        *guard = Some(PrimaryThresholdPipelineCache { device: device.clone(), entries: Vec::new() });
    }
    if let Some(cache) = guard.as_mut() {
        cache.entries.push((variant, Arc::clone(&built)));
    }
    Ok(built)
}

/// Makes every alpha-threshold pipeline of `pipeline`'s variant, so the first unit that uses one does not wait for it.
#[cfg(feature = "iridia-adapter")]
pub fn warm_threshold_pipelines(device: &wgpu::Device, pipeline: &StandardPipeline) -> Result<()> {
    primary_threshold_pipeline(device, pipeline)?;
    for mode in [2, 3] {
        threshold_pipeline(device, pipeline, mode)?;
    }
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn standard_pass_pipeline(
    device: &wgpu::Device,
    vs: &wgpu::ShaderModule,
    vs_entry: &str,
    ps: &wgpu::ShaderModule,
    ps_entry: &str,
    layout: &wgpu::PipelineLayout,
    depth_layout: &wgpu::PipelineLayout,
    mirrored: bool,
    kind: u8,
) -> wgpu::RenderPipeline {
    let attrs: Vec<wgpu::VertexAttribute> = RAW20
        .iter()
        .enumerate()
        .map(|(i, (f, o))| wgpu::VertexAttribute {
            format: match f {
                src::VertexFormat::Snorm16x4 => wgpu::VertexFormat::Snorm16x4,
                src::VertexFormat::Snorm8x4 => wgpu::VertexFormat::Snorm8x4,
                _ => wgpu::VertexFormat::Float16x2,
            },
            offset: *o as u64,
            shader_location: i as u32,
        })
        .collect();
    let opaque_fmts = crate::formats::opaque_formats();
    let depth_fmt = crate::scene_marks::scene_depth_format(device);
    let targets = opaque_fmts
        .map(|format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL }));
    let transparent_blend = wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Constant,
            dst_factor: wgpu::BlendFactor::OneMinusConstant,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent::OVER,
    };
    let transparent_targets = [
        Some(wgpu::ColorTargetState { format: opaque_fmts[0], blend: Some(transparent_blend), write_mask: wgpu::ColorWrites::ALL }),
        Some(wgpu::ColorTargetState { format: opaque_fmts[1], blend: None, write_mask: wgpu::ColorWrites::empty() }),
    ];
    let highlight_blend = wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Constant,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
    };
    let highlight_targets = [
        Some(wgpu::ColorTargetState { format: opaque_fmts[0], blend: Some(highlight_blend), write_mask: wgpu::ColorWrites::ALL }),
        Some(wgpu::ColorTargetState { format: opaque_fmts[1], blend: None, write_mask: wgpu::ColorWrites::empty() }),
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(match (kind, mirrored) {
            (1, false) => "Standard depth prepass",
            (1, true) => "Standard depth prepass (mirrored)",
            (2, false) => "Original Standard props (depth EQUAL)",
            (2, true) => "Original Standard props (depth EQUAL, mirrored)",
            (3, false) => "Original Standard props (semi-transparent fade)",
            (3, true) => "Original Standard props (semi-transparent fade, mirrored)",
            (4, false) => "Original Standard props (warp doorway highlight)",
            (4, true) => "Original Standard props (warp doorway highlight, mirrored)",
            (_, true) => "Original Standard props (mirrored, cull front)",
            _ => "Original Standard props",
        }),
        layout: Some(if kind == 1 { depth_layout } else { layout }),
        vertex: wgpu::VertexState {
            module: vs,
            entry_point: Some(vs_entry),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
        },
        primitive: standard_primitive(mirrored),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth_fmt,
            depth_write_enabled: Some(kind != 2 && kind != 3 && kind != 4),
            depth_compare: Some(if kind == 2 || kind == 4 { wgpu::CompareFunction::Equal } else { crate::map_terrain::HOST_DEPTH.compare() }),
            stencil: match kind {
                0 => crate::scene_marks::marks_units(depth_fmt),
                2 => crate::scene_marks::keeps_off_units(depth_fmt),
                _ => Default::default(),
            },
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: if kind == 1 {
            None
        } else {
            Some(wgpu::FragmentState {
                module: ps,
                entry_point: Some(ps_entry),
                compilation_options: Default::default(),
                targets: if kind == 3 {
                    &transparent_targets
                } else if kind == 4 {
                    &highlight_targets
                } else {
                    &targets
                },
            })
        },
        multiview_mask: None,
        cache: None,
    })
}

impl StandardPipeline {
    fn instanced(&self, device: &wgpu::Device) -> Option<&InstancedPipelines> {
        let recipe = self.instanced_recipe.as_ref()?;
        self.instanced.get_or_init(|| {
            let (ir, e0_base, vs_entry) = (&recipe.0, &recipe.1, &recipe.2);
            let v = match crate::standard_instanced::instanced_vertex(ir) {
                Ok(v) => v,
                Err(why) => {
                    println!("Standard instancing: not used by this pipeline ({why}); one call per draw");
                    return None;
                }
            };
            if u64::from(v.max * v.slot) > u64::from(device.limits().max_uniform_buffer_binding_size)
                || v.slot % device.limits().min_uniform_buffer_offset_alignment != 0
            {
                println!("Standard instancing: not used by this pipeline (uniform binding limits); one call per draw");
                return None;
            }
            let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
            let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let vs_i = crate::shader_checks::game_module(device, wgpu::ShaderModuleDescriptor {
                label: Some("Standard instanced VS (CB0 per instance)"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(v.module)),
            });
            let mut e0 = e0_base.clone();
            for e in e0.iter_mut().filter(|e| e.binding == 0) {
                e.ty = wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(u64::from(v.max * v.slot)),
                };
            }
            let layout0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Standard instanced group 0"),
                entries: &e0,
            });
            let layout_i = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Standard instanced pipeline layout"),
                bind_group_layouts: &[Some(&layout0), Some(&self.layouts[1])],
                immediate_size: 0,
            });
            let depth_layout_i = std_prez_group0_on().then(|| {
                device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("Standard instanced depth prepass layout"),
                    bind_group_layouts: &[Some(&layout0)],
                    immediate_size: 0,
                })
            });
            let depth_or_colour = depth_layout_i.as_ref().unwrap_or(&layout_i);
            let kind = |k: u8| {
                [false, true].map(|mirrored| {
                    standard_pass_pipeline(device, &vs_i, vs_entry, &self.ps.0, &self.ps.1, &layout_i, depth_or_colour, mirrored, k)
                })
            };
            let made = InstancedPipelines {
                depth: kind(1),
                equal: kind(2),
                transparent: kind(3),
                highlight: kind(4),
                layout0,
                block: v.block,
                slot: v.slot,
                max: v.max,
            };
            let errors = [crate::map_terrain::pollster_block(validation.pop()), crate::map_terrain::pollster_block(internal.pop())];
            if let Some(e) = errors.into_iter().flatten().next() {
                println!("Standard instancing: device refused variant ({e}); one call per draw");
                return None;
            }
            println!(
                "Standard instancing: enabled (CB0 {} bytes, slot {}, up to {} instances/call)",
                made.block, made.slot, made.max
            );
            Some(made)
        }).as_ref()
    }
    /// Layouts and reflected bindings for an actor draw in this pipeline.
    pub fn actor_layouts(&self) -> (&[wgpu::BindGroupLayout; 2], &[Reflected], &[Reflected]) {
        (&self.layouts, &self.vertex_bindings, &self.fragment_bindings)
    }
    /// Receiver variant matching this pipeline's fragment bindings.
    #[cfg(feature = "iridia-adapter")]
    pub fn variant(&self) -> crate::standard_translate::StandardVariant {
        let shadows = self.fragment_bindings.iter().any(|r| r.binding == 71);
        let decals = self.fragment_bindings.iter().any(|r| r.binding == 62);
        match (shadows, decals) {
            (true, true) => crate::standard_translate::StandardVariant::Decal,
            (true, false) => crate::standard_translate::StandardVariant::Shadow,
            _ => crate::standard_translate::StandardVariant::Typed,
        }
    }
    pub fn sampler(&self, i: usize) -> &wgpu::Sampler {
        &self.samplers[i]
    }
    pub fn draw_word(&self) -> &wgpu::Buffer {
        &self.draw_word
    }
    /// Original quality0 s0/s1 (886) instead of the retained host policy.
    pub fn use_samplers(&mut self, samplers: [wgpu::Sampler; 2]) {
        self.samplers = samplers;
    }
    pub fn source_samplers(&self) -> [wgpu::Sampler; 2] {
        self.samplers.clone()
    }
    pub fn new(device: &wgpu::Device, program: &StandardProgram) -> Result<Self> {
        Self::new_on(device, program, false)
    }
    /// `vulkan_passthrough` (878c): on a Vulkan precise-owner device the
    /// qualified payload words are submitted unchanged except for their
    /// `Binding` operands, renumbered to wgpu-hal's dense per-set descriptor
    /// numbers of this pipeline's own layouts (the 882 rule,
    /// `precise_stage::PreciseLayout::vulkan_bindings`). wgpu's SPIR-V writer is
    /// not involved, so the payload's FloatControls2 float controls reach the
    /// driver as qualified. Declared-but-unused globals get set-unique numbers
    /// outside the layout (never statically used by the entry point).
    pub fn new_on(device: &wgpu::Device, program: &StandardProgram, vulkan_passthrough: bool) -> Result<Self> {
        need(device.limits().max_dynamic_uniform_buffers_per_pipeline_layout as usize >= DYNAMIC_PER_DRAW, "6 dynamic bank roots")?;
        let e0: Vec<_> = program.vertex.bindings.iter().map(|r| entry(r, wgpu::ShaderStages::VERTEX)).collect();
        let e1: Vec<_> = program.fragment.bindings.iter().map(|r| entry(r, wgpu::ShaderStages::FRAGMENT)).collect();
        let dynamic = e0.iter().chain(&e1).filter(|e| matches!(e.ty, wgpu::BindingType::Buffer { has_dynamic_offset: true, .. })).count();
        need(dynamic == DYNAMIC_PER_DRAW, "qualified pair reads exactly the six per-frame roots")?;
        if vulkan_passthrough {
            need(device.features().contains(wgpu::Features::PASSTHROUGH_SHADERS), "Vulkan precise owner device (PASSTHROUGH_SHADERS)")?;
        }
        let opaque_fmts = crate::formats::opaque_formats();
        let depth_fmt = crate::scene_marks::scene_depth_format(device);
        let use_prez = prez_on();
        let use_prez_group0 = std_prez_group0_on();
        let e0_recipe = e0.clone();
        let vertex_ir = if !vulkan_passthrough && use_prez && crate::standard_instanced::instancing_on() {
            let mut vertex = program.vertex.module.clone();
            crate::shader_checks::invariant_vertex_position(&mut vertex).map_err(bad)?;
            Some(vertex)
        } else {
            None
        };
        let cache_key = StandardPipelineKey {
            vertex_sha256: program.vertex.payload_sha256.clone(),
            fragment_sha256: program.fragment.payload_sha256.clone(),
            vertex_entry: program.vertex.entry.clone(),
            fragment_entry: program.fragment.entry.clone(),
            vulkan_passthrough,
            prez: use_prez,
            prez_group0: use_prez_group0,
            opaque_formats: opaque_fmts,
            depth_format: depth_fmt,
            shader_unchecked: crate::shader_checks::unchecked(),
        };
        let cached = if let Some(hit) = standard_pipeline_cache_get(device, &cache_key) {
            hit
        } else {
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let (vs, ps) = if vulkan_passthrough {
                let mut dense: BTreeMap<(u32, u32), u32> = BTreeMap::new();
                for (g, entries) in [(0u32, &e0), (1u32, &e1)] {
                    let mut b: Vec<u32> = entries.iter().map(|e| e.binding).collect();
                    b.sort();
                    for (i, binding) in b.into_iter().enumerate() {
                        dense.insert((g, binding), i as u32);
                    }
                }
                let module = |s: &StandardStage, label: &str| -> Result<wgpu::ShaderModule> {
                    let declared = crate::precise_stage::SpirvInterface::scan(&s.words).map_err(|e| bad(format!("{label}: {e}")))?;
                    let mut map = dense.clone();
                    for (k, r) in declared.resources.iter().enumerate() {
                        map.entry((r.group, r.binding)).or_insert(4096 + k as u32);
                    }
                    let words = crate::precise_stage::remap_vulkan_bindings(&s.words, &map).map_err(|e| bad(format!("{label}: {e}")))?;
                    let entry_points = [wgpu::PassthroughShaderEntryPoint { name: s.entry.clone().into(), workgroup_size: (0, 0, 0) }];
                    let desc = wgpu::ShaderModuleDescriptorPassthrough { label: Some(label), entry_points: entry_points[..].into(), spirv: Some(words[..].into()), ..Default::default() };
                    // SAFETY: the words are the hash-pinned qualified payload (validated by
                    // naga at load), only Binding operands renumbered to this layout.
                    Ok(unsafe { device.create_shader_module_passthrough(desc) })
                };
                (module(&program.vertex, "878c qualified Standard668 VS (Vulkan passthrough)")?, module(&program.fragment, "878c qualified Standard668 PS (Vulkan passthrough)")?)
            } else {
                let module = |ir, label| crate::shader_checks::game_module(device, wgpu::ShaderModuleDescriptor {
                    label: Some(label), source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(ir)),
                });
                let mut vertex = program.vertex.module.clone();
                if use_prez {
                    crate::shader_checks::invariant_vertex_position(&mut vertex).map_err(bad)?;
                }
                (module(vertex, "878b qualified Standard668 VS (original vs_models_v)"), module(program.fragment.module.clone(), "878b qualified Standard668 PS (original ps_models_p)"))
            };
            let ghost_vertex_shader = (!vulkan_passthrough).then(|| (vs.clone(), program.vertex.entry.clone()));
            let layouts = [e0, e1].map(|e| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("878b Standard exact group"), entries: &e }));
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("878b Standard pipeline layout"),
                bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1])],
                immediate_size: 0,
            });
            let depth_layout = use_prez_group0.then(|| {
                device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("878b Standard depth prepass layout (group 0 only, loadperf)"),
                    bind_group_layouts: &[Some(&layouts[0])],
                    immediate_size: 0,
                })
            });
            let depth_or_colour = depth_layout.as_ref().unwrap_or(&layout);
            let create_kind = |mirrored: bool, kind: u8| {
                standard_pass_pipeline(
                    device,
                    &vs,
                    &program.vertex.entry,
                    &ps,
                    &program.fragment.entry,
                    &layout,
                    depth_or_colour,
                    mirrored,
                    kind,
                )
            };
            let create = |mirrored: bool| create_kind(mirrored, 0);
            let pipeline = create(false);
            let pipeline_mirrored = create(true);
            let prez = use_prez.then(|| Prez { depth: [create_kind(false, 1), create_kind(true, 1)], equal: [create_kind(false, 2), create_kind(true, 2)] });
            let transparent = [create_kind(false, 3), create_kind(true, 3)];
            let highlight = [create_kind(false, 4), create_kind(true, 4)];
            if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
                return Err(bad(format!("Standard shader/pipeline validation: {e}")));
            }
            let built = CachedStandardPipelines {
                pipeline,
                pipeline_mirrored,
                prez,
                transparent,
                highlight,
                layouts,
                ps: (ps, program.fragment.entry.clone()),
                ps_ir: Arc::new(program.fragment.module.clone()),
                ghost_vertex_shader,
            };
            standard_pipeline_cache_put(device, cache_key, built.clone());
            built
        };
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let samplers = std::array::from_fn(|i| {
            let a = if i == 0 { wgpu::AddressMode::Repeat } else { wgpu::AddressMode::ClampToEdge };
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("878b retained SourceBank45 host sampler"),
                address_mode_u: a,
                address_mode_v: a,
                address_mode_w: a,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                lod_min_clamp: 0.,
                lod_max_clamp: f32::MAX,
                anisotropy_clamp: 1,
                ..Default::default()
            })
        });
        // Empty light grid (count 0, no unit bit, zero records), same as terrain.
        let lights = LIGHT_BUFFER_BYTES.map(|n| {
            device.create_buffer(&wgpu::BufferDescriptor { label: Some("878b empty light grid"), size: n, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
        });
        use wgpu::util::DeviceExt;
        let draw_word = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("878b original draw base 0"),
            contents: &d2r_shader::draw::uniform_bytes(0),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("Standard sampler/light validation: {e}")));
        }
        let instanced_recipe = vertex_ir.filter(|_| cached.prez.is_some()).map(|ir| Arc::new((ir, e0_recipe, program.vertex.entry.clone())));
        Ok(Self {
            pipeline: cached.pipeline,
            pipeline_mirrored: cached.pipeline_mirrored,
            prez: cached.prez,
            transparent: cached.transparent,
            highlight: cached.highlight,
            decal_arrays: None,
            layouts: cached.layouts,
            vertex_bindings: program.vertex.bindings.clone(),
            fragment_bindings: program.fragment.bindings.clone(),
            samplers,
            lights,
            draw_word,
            ps: cached.ps,
            ps_ir: cached.ps_ir,
            ghost_vertex_shader: cached.ghost_vertex_shader,
            ghost: None,
            instanced: Default::default(),
            instanced_recipe,
        })
    }
}

struct DrawGpu {
    group1: Arc<wgpu::BindGroup>,
    group1_id: u32,
    vertices: gpu::BufferRange,
    indices: gpu::BufferRange,
    count: u32,
    group: usize,
    root0_offset: u32,
    /// 910: selects [`StandardPipeline::pipeline_mirrored`].
    mirrored: bool,
    /// The packet draw index (`ModelFacts::mesh`, `bankDraws` order).
    mesh: usize,
    /// The admitted model index (`facts.models`) of this draw.
    model: usize,
    /// Owned copies of the group 1 entries (shared by the draws of one group), to rebind a
    /// hovered warp draw to a patched root 16 copy ([`StandardWindow::set_highlight`]).
    recipe: Option<Arc<Vec<(u32, G1Res)>>>,
}

/// An owned group 1 entry (the borrowed `wgpu::BindingResource` of the bind time).
#[derive(Clone)]
enum G1Res {
    Buf(wgpu::Buffer, u64, Option<wgpu::BufferSize>),
    View(wgpu::TextureView),
    Sampler(wgpu::Sampler),
}

fn g1_recipe(entries: &[wgpu::BindGroupEntry<'_>]) -> Option<Arc<Vec<(u32, G1Res)>>> {
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        let r = match &e.resource {
            wgpu::BindingResource::Buffer(b) => G1Res::Buf(b.buffer.clone(), b.offset, b.size),
            wgpu::BindingResource::TextureView(v) => G1Res::View((*v).clone()),
            wgpu::BindingResource::Sampler(v) => G1Res::Sampler((*v).clone()),
            _ => return None,
        };
        out.push((e.binding, r));
    }
    Some(Arc::new(out))
}

/// Den of Evil entrance hover, opt-in (`D2R_WARP_COMPOSER=1`): the hovered warp doorway draws take the HD
/// material composer's highlight fields in their own PS CB2 copy instead of the additive Batch 25 pass. Off by
/// default: on GPU it brightens the entrance rocks like the additive pass and does not give the retail glow inside
/// the cave mouth (UNRESOLVED).
pub fn warp_composer_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_WARP_COMPOSER").is_ok_and(|v| v.trim() == "1"))
}

/// The material composer's highlight fields in one root 16 copy (PS CB2): [19].x = `scalar`
/// (value adjustment), [19].w = 1 (adjust on), [20].x |= 8, [20].y = 0 (shadow attenuation off). The same words as
/// the object and corpse highlight of a whole frame bank.
pub fn composer_highlight_root16(cb: &mut [u8], scalar: f32) {
    cb[304..308].copy_from_slice(&scalar.to_le_bytes());
    cb[316..320].copy_from_slice(&1_u32.to_le_bytes());
    let w = u32::from_le_bytes(cb[320..324].try_into().unwrap()) | 8;
    cb[320..324].copy_from_slice(&w.to_le_bytes());
    cb[324..328].copy_from_slice(&0_f32.to_le_bytes());
}

/// The private root 16 copies and group 1 bind groups of the highlighted draws (draw index).
struct Composer {
    buffer: wgpu::Buffer,
    slots: Vec<usize>,
    groups: BTreeMap<usize, Arc<wgpu::BindGroup>>,
}

/// Additional geometry for an admitted Standard draw. Its original material,
/// world transform and bank bindings remain on the donor window.
pub struct StandardExtraGeometry {
    draw: usize,
    pipeline: wgpu::RenderPipeline,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
}
#[path = "standard_ghost.rs"]
mod standard_ghost; // The original roof fade rows (new file)
pub use standard_ghost::{FADE_AT, GhostRows, SETTLE_AT, ghost_root16};
#[path = "standard_receiver.rs"]
mod standard_receiver; // In-place spot receiver rebind of a front-end stage window (new file)
/// The colour pipeline of a window draw: EQUAL after the prepass when it is on.
fn colour(p: &StandardPipeline, mirrored: bool) -> &wgpu::RenderPipeline {
    match (&p.prez, mirrored) {
        (Some(z), m) => &z.equal[m as usize],
        (None, false) => &p.pipeline,
        (None, true) => &p.pipeline_mirrored,
    }
}
/// Spatial 48-unit chunk RenderBundles + view-frustum culling for `StandardWindow`
/// (both depth prepass and colour pass). Off: `D2R_STD_CHUNK_CULL=0`.
pub const STD_CHUNK_CULL_ENV: &str = "D2R_STD_CHUNK_CULL";
/// Cell-bounded spatial chunks (32u cells, max 24 draws/chunk, never merging
/// separate cells into one giant spanning AABB) in `StandardWindow`.
/// Off: `D2R_TIGHT_CHUNKS=0` (legacy 48u cross-cell `.chunks(32)`).
pub const TIGHT_CHUNKS_ENV: &str = "D2R_TIGHT_CHUNKS";
const STANDARD_CHUNK: usize = 32;
const STANDARD_TIGHT_CHUNK: usize = 24;

pub fn tight_chunks_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(TIGHT_CHUNKS_ENV).map_or(true, |v| v.trim() != "0"))
}

/// loadperf Report 86: deduplicate `StandardWindow` colour `group1` BindGroups per
/// `(root16_alias, bank_slice, texture_views)` + sort opaque depth-prepassed (`Equal`) colour
/// chunks by `(mirrored, group1_id, group, vb, ib)` and skip redundant `set_bind_group(1)` /
/// VB / IB calls. Off: `D2R_STD_GROUP1_DEDUP=0`.
pub const STD_GROUP1_DEDUP_ENV: &str = "D2R_STD_GROUP1_DEDUP";

pub fn std_group1_dedup_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(STD_GROUP1_DEDUP_ENV).map_or(true, |v| v.trim() != "0"))
}

pub fn std_chunk_cull_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(STD_CHUNK_CULL_ENV).map_or(true, |v| v.trim() != "0"))
}

struct StandardChunk<B = wgpu::RenderBundle> {
    bounds: [[f32; 3]; 2],
    draws: usize,
    members: Vec<usize>,
    has_hidden: bool,
    has_floor: bool,
    bundle: B,
    depth_bundle: Option<B>,
    non_floor_depth_bundle: Option<B>,
    floor_depth_bundle: Option<B>,
    non_floor_draws: usize,
    floor_draws: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DepthSubset {
    All,
    NonFloor,
    Floor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DepthBundleKind {
    All,
    NonFloor,
    Floor,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DepthChunkMeta {
    pub bounds: [[f32; 3]; 2],
    pub draws: usize,
    pub non_floor_draws: usize,
    pub floor_draws: usize,
    pub has_hidden: bool,
    pub has_floor: bool,
    pub has_depth_bundle: bool,
    pub has_non_floor_bundle: bool,
    pub has_floor_bundle: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ChunkDepthAction {
    Empty,
    Culled,
    Bundle(DepthBundleKind, usize, f32),
    Direct(f32),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct DepthChunkPlan {
    pub bundled: Vec<(usize, DepthBundleKind, usize)>,
    pub direct: Vec<usize>,
    pub culled_chunks: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChunkColourAction {
    Culled,
    Bundle(usize),
    Direct,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ColourChunkPlan {
    pub bundled: Vec<(usize, usize)>,
    pub direct: Vec<usize>,
    pub culled_chunks: usize,
}

/// Reversed-Z NDC depth of a chunk AABB center for front-to-back depth prepass ordering
/// (larger values are closer to the camera in reversed-Z; points on or behind the near plane sort first).
pub(crate) fn chunk_clip_depth(bounds: &[[f32; 3]; 2], clip: &[f32; 16]) -> f32 {
    let cx = (bounds[0][0] + bounds[1][0]) * 0.5;
    let cy = (bounds[0][1] + bounds[1][1]) * 0.5;
    let cz = (bounds[0][2] + bounds[1][2]) * 0.5;
    let z = cx * clip[2] + cy * clip[6] + cz * clip[10] + clip[14];
    let w = cx * clip[3] + cy * clip[7] + cz * clip[11] + clip[15];
    if !z.is_finite() || !w.is_finite() || w <= 1e-6 {
        f32::INFINITY
    } else {
        z / w
    }
}

pub(crate) fn classify_depth_chunk(
    c: &DepthChunkMeta,
    clip: &[f32; 16],
    subset: DepthSubset,
) -> ChunkDepthAction {
    let count = match subset {
        DepthSubset::All => c.draws,
        DepthSubset::NonFloor => c.non_floor_draws,
        DepthSubset::Floor => c.floor_draws,
    };
    if count == 0 {
        return ChunkDepthAction::Empty;
    }
    if !crate::map_shadows::box_in_clip(&c.bounds, clip) {
        return ChunkDepthAction::Culled;
    }
    let depth_key = chunk_clip_depth(&c.bounds, clip);
    if !c.has_hidden {
        match subset {
            DepthSubset::All if c.has_depth_bundle => {
                return ChunkDepthAction::Bundle(DepthBundleKind::All, count, depth_key);
            }
            DepthSubset::NonFloor if !c.has_floor && c.has_depth_bundle => {
                return ChunkDepthAction::Bundle(DepthBundleKind::All, count, depth_key);
            }
            DepthSubset::NonFloor if c.has_floor && c.has_non_floor_bundle => {
                return ChunkDepthAction::Bundle(DepthBundleKind::NonFloor, count, depth_key);
            }
            DepthSubset::Floor if c.has_floor_bundle => {
                return ChunkDepthAction::Bundle(DepthBundleKind::Floor, count, depth_key);
            }
            _ => {}
        }
    }
    ChunkDepthAction::Direct(depth_key)
}

pub(crate) fn classify_colour_chunk(
    bounds: &[[f32; 3]; 2],
    draws: usize,
    has_direct_override: bool,
    clip: &[f32; 16],
) -> ChunkColourAction {
    if draws == 0 || !crate::map_shadows::box_in_clip(bounds, clip) {
        return ChunkColourAction::Culled;
    }
    if has_direct_override {
        ChunkColourAction::Direct
    } else {
        ChunkColourAction::Bundle(draws)
    }
}

#[cfg(test)]
pub(crate) fn plan_depth_chunks(
    window_bounds: Option<&[[f32; 3]; 2]>,
    chunks: &[DepthChunkMeta],
    clip: &[f32; 16],
    subset: DepthSubset,
) -> DepthChunkPlan {
    if let Some(wb) = window_bounds
        && !crate::map_shadows::box_in_clip(wb, clip)
    {
        return DepthChunkPlan {
            bundled: Vec::new(),
            direct: Vec::new(),
            culled_chunks: chunks.len(),
        };
    }
    let mut bundled_keys: Vec<(f32, usize, DepthBundleKind, usize)> = Vec::new();
    let mut direct_keys: Vec<(f32, usize)> = Vec::new();
    let mut culled_chunks = 0usize;
    for (ci, c) in chunks.iter().enumerate() {
        match classify_depth_chunk(c, clip, subset) {
            ChunkDepthAction::Empty => {}
            ChunkDepthAction::Culled => culled_chunks += 1,
            ChunkDepthAction::Bundle(kind, count, key) => bundled_keys.push((key, ci, kind, count)),
            ChunkDepthAction::Direct(key) => direct_keys.push((key, ci)),
        }
    }
    bundled_keys.sort_by(|a, b| b.0.total_cmp(&a.0));
    direct_keys.sort_by(|a, b| b.0.total_cmp(&a.0));
    DepthChunkPlan {
        bundled: bundled_keys.into_iter().map(|(_, ci, kind, count)| (ci, kind, count)).collect(),
        direct: direct_keys.into_iter().map(|(_, ci)| ci).collect(),
        culled_chunks,
    }
}

#[cfg(test)]
pub(crate) fn plan_colour_chunks(
    window_bounds: Option<&[[f32; 3]; 2]>,
    chunks: &[([[f32; 3]; 2], usize, bool)],
    clip: &[f32; 16],
) -> ColourChunkPlan {
    if let Some(wb) = window_bounds
        && !crate::map_shadows::box_in_clip(wb, clip)
    {
        return ColourChunkPlan {
            bundled: Vec::new(),
            direct: Vec::new(),
            culled_chunks: chunks.len(),
        };
    }
    let mut plan = ColourChunkPlan::default();
    for (ci, &(bounds, draws, has_direct_override)) in chunks.iter().enumerate() {
        match classify_colour_chunk(&bounds, draws, has_direct_override, clip) {
            ChunkColourAction::Culled => plan.culled_chunks += 1,
            ChunkColourAction::Bundle(count) => plan.bundled.push((ci, count)),
            ChunkColourAction::Direct => plan.direct.push(ci),
        }
    }
    plan
}

struct InstWindow {
    buffer: wgpu::Buffer,
    group0: wgpu::BindGroup,
    block: u32,
    slot: u32,
    max: usize,
    models: Vec<usize>,
    slots: Vec<u32>,
}

static INSTANCED_DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static INSTANCED_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn take_instancing_counts() -> (u64, u64) {
    (INSTANCED_DRAWS.swap(0, Ordering::Relaxed), INSTANCED_CALLS.swap(0, Ordering::Relaxed))
}

fn count_instanced(draws: usize, calls: usize) {
    INSTANCED_DRAWS.fetch_add(draws as u64, Ordering::Relaxed);
    INSTANCED_CALLS.fetch_add(calls as u64, Ordering::Relaxed);
}

fn draw_key_of(d: &DrawGpu, material: u32) -> crate::standard_instanced::DrawKey {
    crate::standard_instanced::DrawKey {
        mirrored: d.mirrored,
        material,
        group: d.group,
        vertices: (std_buf_key(d.vertices.buffer()), d.vertices.offset(), d.vertices.size()),
        indices: (std_buf_key(d.indices.buffer()), d.indices.offset(), d.indices.size()),
        index_count: d.count,
    }
}

fn colour_sort_order(draws: &[DrawGpu], indices: &[usize], sort: bool) -> Vec<usize> {
    let mut m = indices.to_vec();
    if sort {
        m.sort_by_key(|&idx| {
            let d = &draws[idx];
            (
                d.mirrored,
                d.group1_id,
                d.group,
                std_buf_key(d.vertices.buffer()),
                d.vertices.offset(),
                d.vertices.size(),
                std_buf_key(d.indices.buffer()),
                d.indices.offset(),
                d.indices.size(),
                idx,
            )
        });
    }
    m
}

fn build_depth_bundle(
    device: &wgpu::Device,
    depth: &[wgpu::RenderPipeline; 2],
    group0: &wgpu::BindGroup,
    draws: &[DrawGpu],
    indices: &[usize],
) -> wgpu::RenderBundle {
    build_depth_bundle_instanced(device, depth, group0, draws, indices, None)
}

fn build_depth_bundle_instanced(
    device: &wgpu::Device,
    depth: &[wgpu::RenderPipeline; 2],
    group0: &wgpu::BindGroup,
    draws: &[DrawGpu],
    indices: &[usize],
    inst: Option<&InstWindow>,
) -> wgpu::RenderBundle {
    let prez_group0 = std_prez_group0_on();
    let mut e = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
        label: Some("Standard depth prepass (bundle)"),
        color_formats: &[],
        depth_stencil: Some(wgpu::RenderBundleDepthStencil {
            format: crate::scene_marks::scene_depth_format(device),
            depth_read_only: false,
            stencil_read_only: true,
        }),
        sample_count: 1,
        multiview: None,
    });
    let (order, calls): (Vec<usize>, Vec<std::ops::Range<usize>>) = match inst {
        Some(iw) => {
            let order = colour_sort_order(draws, indices, true);
            let max = iw.max.max(1);
            let mut calls: Vec<std::ops::Range<usize>> = Vec::new();
            let mut prev_key: Option<crate::standard_instanced::DrawKey> = None;
            let mut prev_slot: Option<u32> = None;
            for (i, &di) in order.iter().enumerate() {
                let k = draw_key_of(&draws[di], 0);
                let s = iw.slots[di];
                match calls.last_mut() {
                    Some(last) if prev_key == Some(k) && prev_slot.is_some_and(|p| p + 1 == s) && last.len() < max => {
                        last.end = i + 1;
                    }
                    _ => calls.push(i..i + 1),
                }
                prev_key = Some(k);
                prev_slot = Some(s);
            }
            (order, calls)
        }
        None => {
            let order: Vec<usize> = if prez_group0 {
                let mut m = indices.to_vec();
                m.sort_by_key(|&idx| {
                    let d = &draws[idx];
                    (
                        d.mirrored,
                        std_buf_key(d.vertices.buffer()),
                        d.vertices.offset(),
                        d.vertices.size(),
                        std_buf_key(d.indices.buffer()),
                        d.indices.offset(),
                        d.indices.size(),
                        idx,
                    )
                });
                m
            } else {
                indices.to_vec()
            };
            let calls = (0..order.len()).map(|i| i..i + 1).collect();
            (order, calls)
        }
    };
    e.set_pipeline(&depth[0]);
    let mut mirrored = false;
    let mut last_vb: Option<(&wgpu::Buffer, u64, u64)> = None;
    let mut last_ib: Option<(&wgpu::Buffer, u64, u64)> = None;
    for call in &calls {
        let di = order[call.start];
        let d = &draws[di];
        if d.mirrored != mirrored {
            mirrored = d.mirrored;
            e.set_pipeline(&depth[mirrored as usize]);
        }
        let o = (d.group * BANK_BYTES) as u32;
        let (g0, o0) = match inst {
            Some(iw) => (&iw.group0, iw.slots[di] * iw.slot),
            None => (group0, d.root0_offset),
        };
        e.set_bind_group(0, g0, &[o0, o]);
        if prez_group0 {
            let vb = (d.vertices.buffer(), d.vertices.offset(), d.vertices.size());
            if last_vb != Some(vb) {
                e.set_vertex_buffer(0, d.vertices.slice(..));
                last_vb = Some(vb);
            }
            let ib = (d.indices.buffer(), d.indices.offset(), d.indices.size());
            if last_ib != Some(ib) {
                e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                last_ib = Some(ib);
            }
        } else {
            e.set_bind_group(1, d.group1.as_ref(), &[o; 4]);
            e.set_vertex_buffer(0, d.vertices.slice(..));
            e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
        }
        e.draw_indexed(0..d.count, 0, 0..call.len() as u32);
    }
    e.finish(&wgpu::RenderBundleDescriptor { label: Some("Standard depth prepass (bundle)") })
}

/// Pure spatial chunk partition helper. When `cell_bounded` is true (Report 82 `D2R_TIGHT_CHUNKS`),
/// groups draws strictly within each 32-unit `(cx, cz)` cell (sub-splitting dense cells at `chunk_size`)
/// so no chunk ever bridges two distant cells into one un-cullable spanning AABB.
pub(crate) fn partition_standard_chunks(
    draw_bounds: &[[[f32; 3]; 2]],
    chunk_size: usize,
) -> Vec<([[f32; 3]; 2], Vec<usize>)> {
    partition_standard_chunks_mode(draw_bounds, chunk_size, true)
}

pub(crate) fn partition_standard_chunks_mode(
    draw_bounds: &[[[f32; 3]; 2]],
    chunk_size: usize,
    cell_bounded: bool,
) -> Vec<([[f32; 3]; 2], Vec<usize>)> {
    if draw_bounds.is_empty() || chunk_size == 0 {
        return Vec::new();
    }
    let cell_w = if cell_bounded { 32.0 } else { 48.0 };
    let cell = |b: &[[f32; 3]; 2]| {
        let c = |k: usize| ((b[0][k] + b[1][k]) * 0.5 / cell_w).floor() as i64;
        (c(0), c(2))
    };
    let mut order: Vec<(i64, i64, usize)> = (0..draw_bounds.len())
        .map(|i| {
            let (cx, cz) = cell(&draw_bounds[i]);
            (cx, cz, i)
        })
        .collect();
    order.sort_unstable();
    let emit = |members: &[(i64, i64, usize)]| {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        let mut idxs = Vec::with_capacity(members.len());
        for &(_, _, i) in members {
            idxs.push(i);
            for k in 0..3 {
                lo[k] = lo[k].min(draw_bounds[i][0][k]);
                hi[k] = hi[k].max(draw_bounds[i][1][k]);
            }
        }
        ([lo, hi], idxs)
    };
    if !cell_bounded {
        return order.chunks(chunk_size).map(emit).collect();
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < order.len() {
        let (cx, cz, _) = order[start];
        let mut end = start + 1;
        while end < order.len() && order[end].0 == cx && order[end].1 == cz {
            end += 1;
        }
        for sub in order[start..end].chunks(chunk_size) {
            out.push(emit(sub));
        }
        start = end;
    }
    out
}

/// One streamed window's admitted Standard draws bound to genuinely uploaded,
/// content-shared resources. Retains the upload lease and the payload-free source token
/// (bank_template P3: no RendererPrepared after bind, so the window's CPU payload can go).
pub struct StandardWindow {
    window: Window,
    /// parts B1.0: what the draws bind (leases, views, source banks).
    input: Arc<StandardBindInput>,
    facts: Arc<StandardSourceFacts>,
    roots0: wgpu::Buffer,
    group0: wgpu::BindGroup,
    draws: Vec<DrawGpu>,
    _roots16: wgpu::Buffer,
    audit_cursor: usize,
    /// 906: current per-draw root 0 (admitted rows until `refresh_root0`).
    root0_now: Vec<u8>,
    root0_rotation: Option<[u32; 9]>,
    root0_sources: Vec<(Vec<u8>, [f32; 16])>,
    /// 900: the window's own current-bank buffer (see [`Self::bind_own`]).
    own: Option<OwnBanks>,
    /// 900: the window's draws pre-recorded once (own-bank windows only).
    bundle: Option<wgpu::RenderBundle>,
    /// 900: set before direct draws (a preceding bundle resets pass state).
    pipeline: wgpu::RenderPipeline,
    /// 910: mirrored variant (cull FRONT), switched per draw.
    pipeline_mirrored: wgpu::RenderPipeline,
    /// Depth prepass pipelines [plain, mirrored] and the pre-recorded depth bundles.
    depth: Option<[wgpu::RenderPipeline; 2]>,
    depth_bundle: Option<wgpu::RenderBundle>,
    non_floor_depth_bundle: Option<wgpu::RenderBundle>,
    floor_depth_bundle: Option<wgpu::RenderBundle>,
    /// Spatial chunks (colour + depth prepass bundles), per-draw AABBs & whole-window union AABB.
    chunks: Vec<StandardChunk>,
    draw_bounds: Vec<[[f32; 3]; 2]>,
    window_bounds: Option<[[f32; 3]; 2]>,
    shadow_quality: Option<u32>,
    /// receives_decals: bound with the decal receiver pipeline (its banks may carry bit 16).
    receives_decals: bool,
    /// receives_decals: the decal bit currently in the flag word of every per-draw root 16 copy (PS CB2).
    decal_bit: bool,
    /// Optional per-draw eligibility for bit 16 only, in admitted model order.
    decal_receivers: Option<Vec<bool>>,
    /// Each admitted draw's placement `model.lightMask` (facts order; None until installed).
    light_masks: Option<Vec<Option<u32>>>,
    /// The per-draw copies currently carry the placement masks.
    masks_bound: bool,
    /// Packet draws left out of the opaque pass while their entity fades.
    /// Non-empty: the bundles are bypassed and the draws recorded directly.
    hidden: std::collections::BTreeSet<usize>,
    /// Faded draws rendered semi-transparent after actors (`mesh -> alpha`).
    transparent_pipeline: [wgpu::RenderPipeline; 2],
    transparent: BTreeMap<usize, f32>,
    /// Hovered `LitVersion == 1` warp doorway draws brightened additively (`(meshes, scalar)`).
    highlight_pipeline: [wgpu::RenderPipeline; 2],
    highlight: (std::collections::BTreeSet<usize>, f32),
    /// The composer highlight of the hovered warp draws (see [`warp_composer_on`]).
    composer: Option<Composer>,
    gpu: (wgpu::Device, wgpu::Queue, wgpu::BindGroupLayout),
    /// Batch 16A: List-2 floor models (`modelType == 2` or
    /// `floorModel == true`: Act II curb stones, Cave stairs, floor slabs) that never occlude List-1 units.
    floor_models: std::collections::BTreeSet<usize>,
    /// Every List-2 floor-model mesh of the window's packet
    /// (`ModelFacts::mesh`), also those drawn by the AlphaThreshold window, so its List-0 key-4 prepass can join D0.
    floor_all: std::collections::BTreeSet<usize>,
    /// Batch 16A (drharro, act2-sewers-walls-black-and-popping): world XZ bounds `[min_x, min_z, max_x, max_z]`
    /// expanded to cover overhanging preset models owned by this window (e.g. 120x110 HD Act II Sewer rooms).
    model_bounds: Option<[f32; 4]>,
    /// The pipeline's fade rows and this window's fading / settling draws.
    ghost_rows: Option<Arc<GhostRows>>,
    ghost: Option<standard_ghost::GhostState>,
    inst: Option<InstWindow>,
    chunk_calls: Vec<usize>,
    bundle_calls: usize,
}
/// 900: one whole 28-root current bank per frame-root group of this window,
/// at a fixed offset (`group * BANK_BYTES`), rewritten with one queue write per
/// frame. The bytes are the same canonical setter results the shared ring
/// receives; only their location is per window, so the dynamic offsets of
/// every draw are constant and the draws can be recorded once.
type FrameRootBytes = [[u8; 1536]; FRAME_ROOTS.len()];

fn frame_roots_hash(source: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for r in FRAME_ROOTS {
        root(source, r).hash(&mut h);
    }
    source[FLAGS_AT..FLAGS_AT + 4].hash(&mut h);
    h.finish()
}

fn frame_roots_source_eq(a: &[u8], b: &[u8]) -> bool {
    a[FLAGS_AT..FLAGS_AT + 4] == b[FLAGS_AT..FLAGS_AT + 4]
        && FRAME_ROOTS.iter().all(|&r| root(a, r) == root(b, r))
}

fn extract_frame_roots(bank: &[u8]) -> FrameRootBytes {
    std::array::from_fn(|i| root(bank, FRAME_ROOTS[i]).try_into().unwrap())
}

fn diff_frame_root_writes(
    group: usize,
    prev: Option<&FrameRootBytes>,
    next: &FrameRootBytes,
    mut write: impl FnMut(u64, &[u8]),
) {
    let base = (group * BANK_BYTES) as u64;
    let changed = |i: usize| prev.is_none_or(|p| p[i] != next[i]);
    if changed(0) {
        write(base + 3 * 1536, &next[0]);
    }
    match (changed(1), changed(2)) {
        (true, true) => {
            let mut pair = [0u8; 3072];
            pair[..1536].copy_from_slice(&next[1]);
            pair[1536..].copy_from_slice(&next[2]);
            write(base + 14 * 1536, &pair);
        }
        (true, false) => write(base + 14 * 1536, &next[1]),
        (false, true) => write(base + 15 * 1536, &next[2]),
        (false, false) => {}
    }
    if changed(3) {
        write(base + 17 * 1536, &next[3]);
    }
    if changed(4) {
        write(base + 24 * 1536, &next[4]);
    }
}

struct FrameBankCacheEntry {
    variant: u64,
    hash: u64,
    source: Arc<[u8]>,
    roots: FrameRootBytes,
}

/// Per-frame deduplication of patched `FRAME_ROOTS` across drawn `StandardWindow`s sharing source roots and patch variant.
#[derive(Default)]
pub struct StandardFrameBankCache {
    entries: Vec<FrameBankCacheEntry>,
}

impl StandardFrameBankCache {
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn get_or_build(
        &mut self,
        variant: u64,
        hash: u64,
        source: &Arc<[u8]>,
        build: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<&FrameRootBytes> {
        if let Some(idx) = self.entries.iter().position(|e| {
            e.variant == variant
                && e.hash == hash
                && (Arc::ptr_eq(&e.source, source) || frame_roots_source_eq(&e.source, source))
        }) {
            return Ok(&self.entries[idx].roots);
        }
        let bank = build()?;
        need(bank.len() == BANK_BYTES, "whole28 bank")?;
        let roots = extract_frame_roots(&bank);
        self.entries.push(FrameBankCacheEntry {
            variant,
            hash,
            source: Arc::clone(source),
            roots,
        });
        Ok(&self.entries.last().unwrap().roots)
    }
}

struct OwnBanks {
    buffer: wgpu::Buffer,
    queue: wgpu::Queue,
    last_roots: Vec<Option<FrameRootBytes>>,
    group_hashes: Vec<u64>,
}
/// Where a window's frame-root groups live: the host's shared per-frame ring
/// (offsets returned by `BankRing::stage`) or the window's own buffer.
enum Roots<'a> {
    Ring(&'a BankRing),
    Own,
}
/// 900: render-bundle attachment context of the Standard props pass
/// (HDR o0 Rgba16Float + normal o1 `formats::scene_normal_format`, D32 depth written, no stencil).
pub fn standard_bundle_encoder<'a>(device: &'a wgpu::Device, label: &'a str) -> wgpu::RenderBundleEncoder<'a> {
    device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
        label: Some(label),
        color_formats: &crate::formats::opaque_formats().map(Some),
        depth_stencil: Some(wgpu::RenderBundleDepthStencil {
            format: crate::scene_marks::scene_depth_format(device),
            depth_read_only: false,
            stencil_read_only: true,
        }),
        sample_count: 1,
        multiview: None,
    })
}
/// Rotation part (upper 3x3) of a row-vector view, bitwise.
pub fn view_rotation_key(view: &[f32; 16]) -> [u32; 9] {
    [0, 1, 2, 4, 5, 6, 8, 9, 10].map(|i| view[i].to_bits())
}
impl StandardWindow {
    pub fn extra_geometry(&self, device: &wgpu::Device, pipeline: &StandardPipeline,
        (model_ordinal, original_vertices, original_indices): (usize, &[u8], &[u32]),
        vertices: &[u8], indices: &[u32]) -> Result<StandardExtraGeometry>
    {
        use wgpu::util::DeviceExt as _;
        // Packet draw receipts count only models. Standard's source-mesh
        // numbering also reserves mesh zero for terrain.
        let (row, source) = self.facts.models.iter().enumerate().find(|(_, model)| model.mesh == model_ordinal + 1)
            .ok_or_else(|| bad(format!("Standard geometry extension packet model {model_ordinal} was not admitted")))?;
        // Model admission checks the raw20 layout. mesh (user decision 2026-12-09: mesh-id
        // comparison only, no content comparison): the retained upload keys name the draw's views by
        // the packet's stored mesh keys, not by content, so the donor bytes are matched by length
        // against the admitted draw's vertex and index buffers (the draw itself is chosen by its
        // receipt). A same-length byte difference is no longer detected here.
        let length = |k: &Key| match k { Key::Buffer(_, _, n) => Some(*n), _ => None };
        need(length(&source.vertices) == Some(original_vertices.len() as u64)
            && length(&source.indices) == Some(std::mem::size_of_val(original_indices) as u64),
            "Standard extension must match its original packet vertex and index lengths")?;
        let draw = self.draws.iter().position(|draw| draw.root0_offset as usize == row * 1536)
            .ok_or_else(|| bad("Standard extension donor is absent from the color pass"))?;
        need(!vertices.is_empty() && vertices.len() % 20 == 0 && !indices.is_empty()
            && indices.len() % 3 == 0 && indices.iter().all(|&i| i as usize * 20 < vertices.len()),
            "Standard geometry extension needs indexed raw20 triangles")?;
        let buffer = |label, contents, usage| device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label), contents, usage,
        });
        Ok(StandardExtraGeometry {
            draw,
            pipeline: if self.draws[draw].mirrored { &pipeline.pipeline_mirrored } else { &pipeline.pipeline }.clone(),
            vertices: buffer("Standard extension vertices", vertices, wgpu::BufferUsages::VERTEX),
            indices: buffer("Standard extension indices", bytemuck::cast_slice(indices), wgpu::BufferUsages::INDEX),
            count: indices.len() as u32,
        })
    }

    pub fn record_extra_geometry(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32],
        geometry: &StandardExtraGeometry,
    ) {
        let draw = &self.draws[geometry.draw];
        let offset = self.own.as_ref().map_or_else(|| offsets[draw.group], |_| (draw.group * BANK_BYTES) as u32);
        // The added rim's long triangles are clipped at the viewport edge.
        // Use the original Standard single pass so its fragments use the
        // same rasterization for color and depth on that edge.
        pass.set_pipeline(&geometry.pipeline);
        pass.set_bind_group(0, &self.group0, &[draw.root0_offset, offset]);
        pass.set_bind_group(1, draw.group1.as_ref(), &[offset; 4]);
        pass.set_vertex_buffer(0, geometry.vertices.slice(..));
        pass.set_index_buffer(geometry.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..geometry.count, 0, 0..1);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bind(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        uploaded: &gpu::UploadedWindow,
        window: &Window,
        source: &RendererPrepared,
        facts: Arc<StandardSourceFacts>,
        ring: &BankRing,
    ) -> Result<Self> {
        let input = Arc::new(StandardBindInput::from_packet(uploaded, window, source, facts)?);
        Self::bind_roots(device, queue, pipeline, input, Roots::Ring(ring), None, None, None)
    }
    /// 900 (CPU frame pacing): as [`Self::bind`], but the frame-root groups
    /// live in the window's own buffer (one whole bank per group at
    /// `group * BANK_BYTES`), so every draw's dynamic offsets are constant and
    /// the draws are recorded once into a render bundle: the same pipeline,
    /// bind groups, offsets, buffers, draw arguments and source order as
    /// [`Self::record`]. [`Self::stage_frame`] then writes the window's banks
    /// itself (one queue write, same canonical setter bytes) and the ring is
    /// not used. Needs no frame-thread state, so it can run on a binder thread.
    pub fn bind_own(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        uploaded: &gpu::UploadedWindow,
        window: &Window,
        source: &RendererPrepared,
        facts: Arc<StandardSourceFacts>,
    ) -> Result<Self> {
        Self::bind_own_with_bounds(device, queue, pipeline, uploaded, window, source, facts, None)
    }
    /// [`Self::bind_own`] with optional per-model world AABBs (`caster_bounds`) for
    /// spatial 48u chunk frustum culling (`D2R_STD_CHUNK_CULL=0` off).
    #[allow(clippy::too_many_arguments)]
    pub fn bind_own_with_bounds(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        uploaded: &gpu::UploadedWindow,
        window: &Window,
        source: &RendererPrepared,
        facts: Arc<StandardSourceFacts>,
        bounds: Option<&[[[f32; 3]; 2]]>,
    ) -> Result<Self> {
        let input = Arc::new(StandardBindInput::from_packet(uploaded, window, source, facts)?);
        Self::bind_own_input_with_bounds(device, queue, pipeline, input, bounds)
    }
    /// parts B1.0: [`Self::bind_own`] from a bind input of any route.
    pub fn bind_own_input(device: &wgpu::Device, queue: &wgpu::Queue, pipeline: &StandardPipeline, input: Arc<StandardBindInput>) -> Result<Self> {
        Self::bind_own_shadows_with_bounds(device, queue, pipeline, input, None, None)
    }
    /// [`Self::bind_own_input`] with optional per-model world AABBs for spatial chunk culling.
    pub fn bind_own_input_with_bounds(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        input: Arc<StandardBindInput>,
        bounds: Option<&[[[f32; 3]; 2]]>,
    ) -> Result<Self> {
        Self::bind_own_shadows_with_bounds(device, queue, pipeline, input, None, bounds)
    }

    pub fn bind_own_shadows(device: &wgpu::Device, queue: &wgpu::Queue, pipeline: &StandardPipeline,
        input: Arc<StandardBindInput>, shadows: Option<StandardShadows<'_>>) -> Result<Self> {
        Self::bind_own_shadows_with_bounds(device, queue, pipeline, input, shadows, None)
    }

    pub fn bind_own_shadows_with_bounds(device: &wgpu::Device, queue: &wgpu::Queue, pipeline: &StandardPipeline,
        input: Arc<StandardBindInput>, shadows: Option<StandardShadows<'_>>, bounds: Option<&[[[f32; 3]; 2]]>) -> Result<Self> {
        let w = Self::bind_roots(device, queue, pipeline, input, Roots::Own, shadows, None, None)?;
        Self::own_bundles(w, device, pipeline, bounds)
    }

    /// The caster rules are in packet order. Capture placement masks before sharing
    /// any constant-buffer offsets, including rows skipped by the Standard pass.
    pub fn bind_own_with_placements(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        input: Arc<StandardBindInput>,
        shadows: Option<StandardShadows<'_>>,
        bounds: Option<&[[[f32; 3]; 2]]>,
        rules: &[crate::map_shadows::CasterRule],
    ) -> Result<Self> {
        let masks: Vec<_> = input.facts.models.iter().map(|m| {
            m.mesh.checked_sub(1).and_then(|i| rules.get(i)).and_then(|rule| rule.light_mask)
        }).collect();
        let mut w = Self::bind_roots(device, queue, pipeline, input, Roots::Own, shadows, None, Some(&masks))?;
        w.light_masks = Some(masks);
        Self::own_bundles(w, device, pipeline, bounds)
    }

    /// Bind a second Standard colour window over the donor's resources. Only the decal
    /// gate follows placement eligibility, independently of the unit-light flag.
    pub fn bind_own_decal_receiver(device: &wgpu::Device, queue: &wgpu::Queue, pipeline: &StandardPipeline,
        input: Arc<StandardBindInput>, shadows: StandardShadows<'_>, receivers: Vec<bool>) -> Result<Self> {
        need(pipeline.decal_arrays.is_some() && receivers.len() == input.facts.models.len(),
            "Standard decal arrays and one receiver decision per admitted draw")?;
        let w = Self::bind_roots(device, queue, pipeline, input, Roots::Own, Some(shadows), Some(receivers), None)?;
        Self::own_bundles(w, device, pipeline, None)
    }

    fn own_bundles(mut w: Self, device: &wgpu::Device, pipeline: &StandardPipeline, bounds: Option<&[[[f32; 3]; 2]]>) -> Result<Self> {
        let prez_group0 = std_prez_group0_on();
        let dedup_g1 = std_group1_dedup_on();
        let prez = pipeline.prez.is_some();
        let chunked: Option<(Vec<[[f32; 3]; 2]>, Vec<([[f32; 3]; 2], Vec<usize>)>)> = if std_chunk_cull_on()
            && !w.draws.is_empty()
            && let Some(model_bounds) = bounds.filter(|b| b.len() == w.facts.models.len())
        {
            let draw_bounds: Vec<[[f32; 3]; 2]> = w
                .draws
                .iter()
                .map(|d| model_bounds[d.root0_offset as usize / 1536])
                .collect();
            let tight = tight_chunks_on();
            let parts = partition_standard_chunks_mode(
                &draw_bounds,
                if tight { STANDARD_TIGHT_CHUNK } else { STANDARD_CHUNK },
                tight,
            );
            Some((draw_bounds, parts))
        } else {
            None
        };
        let all: Vec<usize> = (0..w.draws.len()).collect();
        if dedup_g1
            && prez_group0
            && prez
            && !w.draws.is_empty()
            && w.own.is_some()
            && let Some(inst) = pipeline.instanced(device)
            && let Some(own_buffer) = w.own.as_ref().map(|o| o.buffer.clone())
        {
            let mut models = Vec::with_capacity(w.draws.len());
            let mut slots = vec![0u32; w.draws.len()];
            let sets: Vec<&[usize]> = match &chunked {
                Some((_, parts)) => parts.iter().map(|(_, members)| members.as_slice()).collect(),
                None => vec![all.as_slice()],
            };
            for members in sets {
                for idx in colour_sort_order(&w.draws, members, true) {
                    slots[idx] = models.len() as u32;
                    models.push(w.draws[idx].model);
                }
            }
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Standard instance slots (CB0 per draw)"),
                size: (models.len() as u64 + u64::from(inst.max)) * u64::from(inst.slot),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut e0 = vec![];
            for r in &pipeline.vertex_bindings {
                let resource = match r.binding {
                    0 => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(u64::from(inst.max * inst.slot)),
                    }),
                    3 => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &own_buffer,
                        offset: 3 * 1536,
                        size: wgpu::BufferSize::new(1536),
                    }),
                    127 => pipeline.draw_word.as_entire_binding(),
                    _ => return Err(bad("unbound qualified VS binding")),
                };
                e0.push(wgpu::BindGroupEntry { binding: r.binding, resource });
            }
            let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Standard instanced window"),
                layout: &inst.layout0,
                entries: &e0,
            });
            w.pipeline = inst.equal[0].clone();
            w.pipeline_mirrored = inst.equal[1].clone();
            w.depth = Some(inst.depth.clone());
            w.transparent_pipeline = inst.transparent.clone();
            w.highlight_pipeline = inst.highlight.clone();
            w.inst = Some(InstWindow { buffer, group0, block: inst.block, slot: inst.slot, max: inst.max as usize, models, slots });
            w.write_instances(&w.gpu.1);
        }
        let record_colour = |indices: &[usize]| -> (wgpu::RenderBundle, usize) {
            let mut e = standard_bundle_encoder(device, "900 Standard window draws (bundle)");
            let order = colour_sort_order(&w.draws, indices, dedup_g1 && prez);
            let calls: Vec<std::ops::Range<usize>> = match &w.inst {
                Some(iw) => crate::standard_instanced::batches(
                    &order.iter().map(|&idx| draw_key_of(&w.draws[idx], w.draws[idx].group1_id)).collect::<Vec<_>>(),
                    iw.max,
                ),
                None => (0..order.len()).map(|i| i..i + 1).collect(),
            };
            e.set_pipeline(&w.pipeline);
            let mut mirrored = false;
            let mut last_g1: Option<(u32, u32)> = None;
            let mut last_vb: Option<(&wgpu::Buffer, u64, u64)> = None;
            let mut last_ib: Option<(&wgpu::Buffer, u64, u64)> = None;
            for call in &calls {
                let di = order[call.start];
                let d = &w.draws[di];
                if d.mirrored != mirrored {
                    mirrored = d.mirrored;
                    e.set_pipeline(if mirrored { &w.pipeline_mirrored } else { &w.pipeline });
                }
                let o = (d.group * BANK_BYTES) as u32;
                let (g0, o0) = w.g0_binding(di, d);
                e.set_bind_group(0, g0, &[o0, o]);
                if !dedup_g1 || last_g1 != Some((d.group1_id, o)) {
                    e.set_bind_group(1, d.group1.as_ref(), &[o; 4]);
                    last_g1 = Some((d.group1_id, o));
                }
                if prez_group0 || dedup_g1 {
                    let vb = (d.vertices.buffer(), d.vertices.offset(), d.vertices.size());
                    if last_vb != Some(vb) {
                        e.set_vertex_buffer(0, d.vertices.slice(..));
                        last_vb = Some(vb);
                    }
                    let ib = (d.indices.buffer(), d.indices.offset(), d.indices.size());
                    if last_ib != Some(ib) {
                        e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                        last_ib = Some(ib);
                    }
                } else {
                    e.set_vertex_buffer(0, d.vertices.slice(..));
                    e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                }
                e.draw_indexed(0..d.count, 0, 0..call.len() as u32);
            }
            (e.finish(&wgpu::RenderBundleDescriptor { label: Some("900 Standard window draws (bundle)") }), calls.len())
        };
        let record_depth = |indices: &[usize]| -> Option<wgpu::RenderBundle> {
            let p = w.depth.as_ref()?;
            Some(build_depth_bundle_instanced(device, p, &w.group0, &w.draws, indices, w.inst.as_ref()))
        };
        if let Some((draw_bounds, parts)) = chunked {
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            let mut chunks = Vec::with_capacity(parts.len());
            let mut chunk_calls = Vec::with_capacity(parts.len());
            for (cb, members) in parts {
                for k in 0..3 {
                    lo[k] = lo[k].min(cb[0][k]);
                    hi[k] = hi[k].max(cb[1][k]);
                }
                let (bundle, calls) = record_colour(&members);
                let depth_bundle = record_depth(&members);
                let count = members.len();
                chunks.push(StandardChunk {
                    bounds: cb,
                    draws: count,
                    members,
                    has_hidden: false,
                    has_floor: false,
                    bundle,
                    depth_bundle,
                    non_floor_depth_bundle: None,
                    floor_depth_bundle: None,
                    non_floor_draws: count,
                    floor_draws: 0,
                });
                chunk_calls.push(calls);
            }
            w.window_bounds = Some([lo, hi]);
            w.draw_bounds = draw_bounds;
            w.chunks = chunks;
            w.chunk_calls = chunk_calls;
            return Ok(w);
        }
        let (bundle, calls) = record_colour(&all);
        let depth = record_depth(&all);
        w.bundle = Some(bundle);
        w.bundle_calls = calls;
        w.depth_bundle = depth;
        Ok(w)
    }
    fn g0_binding(&self, di: usize, d: &DrawGpu) -> (&wgpu::BindGroup, u32) {
        match &self.inst {
            Some(i) => (&i.group0, i.slots[di] * i.slot),
            None => (&self.group0, d.root0_offset),
        }
    }
    fn write_instances(&self, queue: &wgpu::Queue) {
        if let Some(i) = &self.inst {
            queue.write_buffer(
                &i.buffer,
                0,
                &crate::standard_instanced::instance_bytes(&self.root0_now, &i.models, i.block as usize, i.slot as usize),
            );
        }
    }
    pub fn instanced(&self) -> bool {
        self.inst.is_some()
    }
    #[allow(clippy::too_many_arguments)]
    fn bind_roots(device: &wgpu::Device, queue: &wgpu::Queue, pipeline: &StandardPipeline, input: Arc<StandardBindInput>, roots: Roots<'_>,
        shadows: Option<StandardShadows<'_>>, decal_receivers: Option<Vec<bool>>, light_masks: Option<&[Option<u32>]>) -> Result<Self> {
        need(pipeline.fragment_bindings.iter().any(|r| r.binding == 71) == shadows.is_some(),
            "shadow program and both physical shadow arrays belong to the same Standard window")?;
        let shadow_quality = shadows.as_ref().map(|s| s.quality);
        need(shadow_quality.is_none_or(|quality| quality <= 4), "Standard shadow filter mode")?;
        let facts = input.facts.clone();
        need(input.draws.len() == facts.models.len(), "bind input draws per admitted draw")?;
        let roots0 = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("878b admitted root0 (world/normal rows) per draw"),
            size: facts.models.len() as u64 * 1536,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // 900: per-draw root 16 with the unit-light flag (written once; static binding).
        let roots16 = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("900 Standard root16 (PS CB2, unit-light flag) per draw"),
            size: facts.models.len() as u64 * 1536,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut staged16 = Vec::with_capacity(facts.models.len() * 1536);
        let own = match roots {
            Roots::Ring(_) => None,
            Roots::Own => {
                let groups = facts.group_sources.len().max(1);
                need(facts.models.iter().all(|m| m.group < groups), "draw group inside the window's frame-root groups")?;
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("900 Standard window current banks (one whole bank per frame-root group)"),
                    size: (groups * BANK_BYTES) as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group_hashes = facts.group_sources.iter().map(|s| frame_roots_hash(s)).collect();
                Some(OwnBanks { buffer, queue: queue.clone(), last_roots: vec![None; groups], group_hashes })
            }
        };
        let roots_buffer: &wgpu::Buffer = match (&roots, &own) {
            (Roots::Ring(ring), _) => &ring.buffer,
            (Roots::Own, Some(o)) => &o.buffer,
            (Roots::Own, None) => unreachable!(),
        };
        let mut staged = Vec::with_capacity(facts.models.len() * 1536);
        let mut draws = vec![];
        let dedup_g1 = std_group1_dedup_on();
        let has_r16_b2 = STANDARD_UNIT_LIGHT
            && pipeline.fragment_bindings.iter().any(|r| r.binding == 2 && matches!(r.kind, BindingKind::Uniform { .. }));
        let has_bank_root = pipeline.fragment_bindings.iter().any(|r| {
            matches!(r.kind, BindingKind::Uniform { .. })
                && (r.binding == 4
                    || (r.binding == 2 && !STANDARD_UNIT_LIGHT)
                    || (r.binding == 6 && shadows.is_none()))
        });
        let tex_slots: Vec<u32> = pipeline
            .fragment_bindings
            .iter()
            .filter_map(|r| matches!(r.kind, BindingKind::Texture { .. }).then_some(r.binding))
            .collect();
        let mut root16_first = std::collections::HashMap::new();
        let mut material_banks = std::collections::HashMap::new();
        type Group1Key = (Option<usize>, Option<(u64, u64, u64)>, Vec<usize>);
        let mut group1_cache: std::collections::HashMap<Group1Key, (u32, Arc<wgpu::BindGroup>, Option<Arc<Vec<(u32, G1Res)>>>)> =
            std::collections::HashMap::new();
        let mut next_g1_id = 0u32;
        for (i, m) in facts.models.iter().enumerate() {
            staged.extend_from_slice(&m.root0);
            need(m.root16.len() == 1536, "admitted root 16")?;
            staged16.extend_from_slice(&m.root16);
            let r16_alias = if dedup_g1 && has_r16_b2 {
                let receiver = decal_receivers.as_ref().is_none_or(|rows| rows[i]);
                let key = root16_alias_key(&m.root16, receiver, light_masks.and_then(|rows| rows[i]));
                *root16_first.entry(key).or_insert(i)
            } else {
                i
            };
            let Some(d) = &input.draws[i] else {
                continue; // parts 2b: AlphaThreshold draw (roots staged above; own programs)
            };
            need(standard_program_draw(m.mesh, facts.alpha_threshold_first), "bind input draw is a Standard program draw")?;
            let (vb, ib) = (d.vertices.clone(), d.indices.clone());
            let pages = if shadows.is_some() { m.material_pages.get(..1536).unwrap_or(&m.material_pages) } else { &m.material_pages[..] };
            let alike = material_first(&mut material_banks, pages, i);
            let bank = &input.draws[alike].as_ref().ok_or_else(|| bad("the draw a material is taken from has a bank"))?.bank;
            let (group1_id, group1, recipe) = if dedup_g1 {
                let mut imgs = Vec::with_capacity(tex_slots.len());
                for &b in &tex_slots {
                    let v = d.images.iter().find(|(s, _)| *s + 32 == b).ok_or_else(|| bad("bound image slot"))?.1;
                    imgs.push(v);
                }
                let bank_k = has_bank_root.then(|| (std_buf_key(bank.buffer()), bank.offset(), bank.size()));
                let key: Group1Key = (has_r16_b2.then_some(r16_alias), bank_k, imgs);
                if let Some((id, bg, recipe)) = group1_cache.get(&key) {
                    (*id, Arc::clone(bg), recipe.clone())
                } else {
                    let ring_root = |r: u32| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: roots_buffer, offset: r as u64 * 1536, size: wgpu::BufferSize::new(1536) });
                    let bank_root = |r: u32| wgpu::BindingResource::Buffer(bank.binding(r as u64 * 1536, wgpu::BufferSize::new(1536)));
                    let mut e1 = Vec::with_capacity(pipeline.fragment_bindings.len());
                    for r in &pipeline.fragment_bindings {
                        let resource = match (r.binding, &r.kind) {
                            (0 | 1 | 3 | 10, BindingKind::Uniform { .. }) => ring_root(14 + r.binding),
                            (2, BindingKind::Uniform { .. }) if STANDARD_UNIT_LIGHT => {
                                wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &roots16, offset: (r16_alias * 1536) as u64, size: wgpu::BufferSize::new(1536) })
                            }
                            (6, BindingKind::Uniform { .. }) => shadows.as_ref().map_or_else(
                                || bank_root(20), |shadow| shadow.spot_matrices.as_entire_binding()),
                            (2 | 4, BindingKind::Uniform { .. }) => bank_root(14 + r.binding),
                            (36, _) => pipeline.lights[0].as_entire_binding(),
                            (37, _) => pipeline.lights[1].as_entire_binding(),
                            (40, _) => pipeline.lights[2].as_entire_binding(),
                            (96, _) => wgpu::BindingResource::Sampler(&pipeline.samplers[0]),
                            (97, _) => wgpu::BindingResource::Sampler(&pipeline.samplers[1]),
                            (71 | 72, BindingKind::DepthArray) => {
                                let shadow = shadows.as_ref().ok_or_else(|| bad("missing shadow array"))?;
                                wgpu::BindingResource::TextureView(if r.binding == 71 { shadow.directional } else { shadow.spots })
                            }
                            (99, BindingKind::Sampler) => wgpu::BindingResource::Sampler(
                                shadows.as_ref().ok_or_else(|| bad("missing shadow point sampler"))?.point_clamp),
                            (102, BindingKind::ComparisonSampler) => wgpu::BindingResource::Sampler(
                                shadows.as_ref().ok_or_else(|| bad("missing shadow comparison sampler"))?.comparison),
                            (b @ 62..=64, BindingKind::TextureArray) => wgpu::BindingResource::TextureView(
                                &pipeline.decal_arrays.as_ref().ok_or_else(|| bad("decal receiver arrays"))?[(b - 62) as usize]),
                            (b, BindingKind::Texture { .. }) => {
                                let v = d.images.iter().find(|(s, _)| *s + 32 == b).ok_or_else(|| bad("bound image slot"))?.1;
                                wgpu::BindingResource::TextureView(&input.views[v])
                            }
                            _ => return Err(bad(format!("unbound qualified PS binding {r:?}"))),
                        };
                        e1.push(wgpu::BindGroupEntry { binding: r.binding, resource });
                    }
                    let id = next_g1_id;
                    next_g1_id += 1;
                    let bg = Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("878b Standard draw"), layout: &pipeline.layouts[1], entries: &e1 }));
                    let recipe = g1_recipe(&e1);
                    group1_cache.insert(key, (id, Arc::clone(&bg), recipe.clone()));
                    (id, bg, recipe)
                }
            } else {
                let ring_root = |r: u32| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: roots_buffer, offset: r as u64 * 1536, size: wgpu::BufferSize::new(1536) });
                let bank_root = |r: u32| wgpu::BindingResource::Buffer(bank.binding(r as u64 * 1536, wgpu::BufferSize::new(1536)));
                let mut e1 = vec![];
                for r in &pipeline.fragment_bindings {
                    let resource = match (r.binding, &r.kind) {
                        (0 | 1 | 3 | 10, BindingKind::Uniform { .. }) => ring_root(14 + r.binding),
                        (2, BindingKind::Uniform { .. }) if STANDARD_UNIT_LIGHT => {
                            wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &roots16, offset: (i * 1536) as u64, size: wgpu::BufferSize::new(1536) })
                        }
                        (6, BindingKind::Uniform { .. }) => shadows.as_ref().map_or_else(
                            || bank_root(20), |shadow| shadow.spot_matrices.as_entire_binding()),
                        (2 | 4, BindingKind::Uniform { .. }) => bank_root(14 + r.binding),
                        (36, _) => pipeline.lights[0].as_entire_binding(),
                        (37, _) => pipeline.lights[1].as_entire_binding(),
                        (40, _) => pipeline.lights[2].as_entire_binding(),
                        (96, _) => wgpu::BindingResource::Sampler(&pipeline.samplers[0]),
                        (97, _) => wgpu::BindingResource::Sampler(&pipeline.samplers[1]),
                        (71 | 72, BindingKind::DepthArray) => {
                            let shadow = shadows.as_ref().ok_or_else(|| bad("missing shadow array"))?;
                            wgpu::BindingResource::TextureView(if r.binding == 71 { shadow.directional } else { shadow.spots })
                        }
                        (99, BindingKind::Sampler) => wgpu::BindingResource::Sampler(
                            shadows.as_ref().ok_or_else(|| bad("missing shadow point sampler"))?.point_clamp),
                        (102, BindingKind::ComparisonSampler) => wgpu::BindingResource::Sampler(
                            shadows.as_ref().ok_or_else(|| bad("missing shadow comparison sampler"))?.comparison),
                        (b @ 62..=64, BindingKind::TextureArray) => wgpu::BindingResource::TextureView(
                            &pipeline.decal_arrays.as_ref().ok_or_else(|| bad("decal receiver arrays"))?[(b - 62) as usize]),
                        (b, BindingKind::Texture { .. }) => {
                            let v = d.images.iter().find(|(s, _)| *s + 32 == b).ok_or_else(|| bad("bound image slot"))?.1;
                            wgpu::BindingResource::TextureView(&input.views[v])
                        }
                        _ => return Err(bad(format!("unbound qualified PS binding {r:?}"))),
                    };
                    e1.push(wgpu::BindGroupEntry { binding: r.binding, resource });
                }
                let id = next_g1_id;
                next_g1_id += 1;
                (id, Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("878b Standard draw"), layout: &pipeline.layouts[1], entries: &e1 })), g1_recipe(&e1))
            };
            draws.push(DrawGpu { group1, group1_id, vertices: vb, indices: ib, count: m.index_count, group: m.group, root0_offset: (i * 1536) as u32, mirrored: m.mirrored, mesh: m.mesh, model: i, recipe });
        }
        queue.write_buffer(&roots0, 0, &staged);
        queue.write_buffer(&roots16, 0, &staged16);
        let mut e0 = vec![];
        for r in &pipeline.vertex_bindings {
            let resource = match r.binding {
                0 => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &roots0, offset: 0, size: wgpu::BufferSize::new(1536) }),
                3 => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: roots_buffer, offset: 3 * 1536, size: wgpu::BufferSize::new(1536) }),
                127 => pipeline.draw_word.as_entire_binding(),
                _ => return Err(bad("unbound qualified VS binding")),
            };
            e0.push(wgpu::BindGroupEntry { binding: r.binding, resource });
        }
        let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("878b Standard window"), layout: &pipeline.layouts[0], entries: &e0 });
        let root0_now = facts.models.iter().flat_map(|m| m.root0.iter().copied()).collect();
        Ok(Self { window: input.window.clone(), input, facts, roots0, group0, draws, audit_cursor: 0, root0_now, root0_rotation: None, root0_sources: vec![], _roots16: roots16, own, bundle: None, pipeline: colour(pipeline, false).clone(), pipeline_mirrored: colour(pipeline, true).clone(), depth: pipeline.prez.as_ref().map(|p| p.depth.clone()), depth_bundle: None, non_floor_depth_bundle: None, floor_depth_bundle: None, chunks: Vec::new(), draw_bounds: Vec::new(), window_bounds: None, shadow_quality, receives_decals: pipeline.decal_arrays.is_some(), decal_bit: false, decal_receivers, light_masks: None, masks_bound: false, hidden: Default::default(), transparent_pipeline: pipeline.transparent.clone(), transparent: Default::default(), highlight_pipeline: pipeline.highlight.clone(), highlight: Default::default(), composer: None, gpu: (device.clone(), queue.clone(), pipeline.layouts[1].clone()), floor_models: Default::default(), floor_all: Default::default(), model_bounds: None, ghost_rows: pipeline.ghost.clone(), ghost: None, inst: None, chunk_calls: Vec::new(), bundle_calls: 0 })
    }
    pub fn window(&self) -> &Window {
        &self.window
    }
    /// Donor inputs for an actor lit like this window: draw 0's original
    /// source bank and its environment images (slots 34 cube, 35, 37).
    pub fn actor_donor(&self) -> Result<(Vec<u8>, Vec<(u32, wgpu::TextureView)>)> {
        let m = self.facts.models.first().ok_or_else(|| bad("donor window has no admitted draw"))?;
        let source = self.input.source.source_bank(0)?;
        // parts B1.0: the window's own views of draw 0 (slot 34 cube, others 2D, as before).
        let mut views = vec![];
        for (slot, _) in &m.images {
            if ![34, 35, 37].contains(slot) {
                continue;
            }
            let v = self.input.image(0, *slot).ok_or_else(|| bad(format!("donor image t{slot}")))?;
            views.push((*slot, v.clone()));
        }
        need(views.len() == 3, "donor images 34/35/37")?;
        Ok((source, views))
    }
    /// The shadow filter mode the window was bound with (None: the non-receiving pair).
    pub fn shadow_quality(&self) -> Option<u32> {
        self.shadow_quality
    }
    /// receives_decals: bound with the decal receiver pipeline (`crate::model_decals`).
    pub fn receives_decals(&self) -> bool {
        self.receives_decals
    }
    /// receives_decals (diagnostics, `D2R_MODEL_DECALS_TRACE`): the window's draw split (Standard program /
    /// AlphaThreshold or grunge), the census of the bound CB2[20].x words, and the draws whose images name `needles`.
    pub fn decal_census(&self, needles: &[&str]) -> serde_json::Value {
        let at = self.facts.alpha_threshold_first;
        let mut flags: BTreeMap<u32, usize> = BTreeMap::new();
        let (mut standard, mut other) = (0usize, 0usize);
        let mut hits = vec![];
        for m in &self.facts.models {
            let std_draw = standard_program_draw(m.mesh, at);
            if std_draw { standard += 1 } else { other += 1 }
            let at16 = FLAGS_AT - 16 * 1536;
            *flags.entry(u32::from_le_bytes(m.root16[at16..at16 + 4].try_into().unwrap())).or_insert(0) += 1;
            let names: Vec<&str> = m.images.iter().map(|(_, s)| s.as_str()).filter(|s| needles.iter().any(|n| s.contains(n))).collect();
            if !names.is_empty() && hits.len() < 24 {
                hits.push(serde_json::json!({"mesh": m.mesh, "standard": std_draw, "images": names}));
            }
        }
        serde_json::json!({"draws": self.facts.models.len(), "standard": standard, "alpha_threshold_or_grunge": other,
            "cb2_20x": flags, "decal_bit": self.decal_bit, "named": hits})
    }
    /// receives_decals: PS CB2 of each draw is the window's per-draw root 16 copy (written once at bind, the
    /// 900 unit-light rule), not the frame bank's root 16, so the decal gate CB2[20].x bit 16 is set here: `on` ORs it
    /// into every draw's flag word, `off` restores the bound value (the setter's word, bit 16 clear). Only decal
    /// receiver windows change; the buffer is rewritten only when the state changes. The AlphaThreshold and spot
    /// receiver draws that share this copy bind the shared Standard grid (no decal records: count 0, loop skipped).
    pub fn set_decal_bit(&mut self, queue: &wgpu::Queue, on: bool) {
        self.set_roots16(queue, on, self.masks_bound);
    }
    /// Whether the current per-draw flags use the placement masks.
    pub fn masks_bound(&self) -> bool {
        self.masks_bound
    }
    /// receives_decals / lightmask: rewrites the per-draw root 16 copies (PS CB2) when the decal gate
    /// (decal receiver windows only) or the use of the placement masks changes; each word is [`draw_flags`].
    pub fn set_roots16(&mut self, queue: &wgpu::Queue, decal_on: bool, masks: bool) {
        let decal_on = decal_on && self.receives_decals;
        let masks = masks && self.light_masks.is_some();
        if self.decal_bit == decal_on && self.masks_bound == masks {
            return;
        }
        let per = self.light_masks.as_deref().filter(|_| masks);
        let staged = gated_roots16(self.facts.models.iter().enumerate().map(|(i, m)| (m.root16.as_slice(), per.and_then(|p| p[i]))),
            decal_on, self.decal_receivers.as_deref());
        crate::frame_upload::write(queue, &self._roots16, 0, &staged);
        self.decal_bit = decal_on;
        self.masks_bound = masks;
        self.write_composer();
        self.write_ghost();
    }
    /// Each admitted draw's (mesh, Standard program draw, placement mask).
    pub fn draw_masks(&self) -> Vec<(usize, bool, Option<u32>)> {
        let at = self.facts.alpha_threshold_first;
        self.facts.models.iter().enumerate().map(|(i, m)| (m.mesh, standard_program_draw(m.mesh, at),
            self.light_masks.as_ref().and_then(|p| p[i]))).collect()
    }
    pub fn draw_count(&self) -> usize {
        self.draws.len()
    }
    pub fn group_count(&self) -> usize {
        self.facts.group_sources.len()
    }
    pub fn facts(&self) -> &StandardSourceFacts {
        &self.facts
    }
    /// parts 2b: the buffers the window's AlphaThreshold draws share (own-bank windows only):
    /// per-draw root 0 rows, per-draw root 16 rows (both at `i * 1536`, every admitted draw) and
    /// the window's current banks (`group * BANK_BYTES`).
    pub fn shared_roots(&self) -> Option<(&wgpu::Buffer, &wgpu::Buffer, &wgpu::Buffer)> {
        self.own.as_ref().map(|o| (&self.roots0, &self._roots16, &o.buffer))
    }
    pub fn check(&self) -> Result<()> {
        self.input.source.check()
    }
    /// parts B1.0: the window's bind input.
    pub fn bind_input(&self) -> &Arc<StandardBindInput> {
        &self.input
    }
    /// Current bank once per frame-root group (`bank` = the canonical setter,
    /// optionally environment-fed), staged into the frame's coalesced ring;
    /// returns the ring offsets, one per group. Also re-audits
    /// `ROOT0_AUDIT_PER_FRAME` cached root-0 rows against a fresh `bank` run.
    /// Own-bank windows ([`Self::bind_own`]) write their banks with one queue
    /// write instead (the ring is untouched) and return their fixed offsets.
    pub fn stage_frame(&mut self, bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>, ring: &mut BankRing) -> Result<Vec<u32>> {
        self.stage_frame_audited(bank, ring, ROOT0_AUDIT_PER_FRAME)
    }
    /// [`Self::stage_frame`] auditing `audit` cached root-0 rows (0 = none this frame; the
    /// caller rotates the audited window, see [`root0_audit_all`]).
    pub fn stage_frame_audited(&mut self, bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>, ring: &mut BankRing, audit: usize) -> Result<Vec<u32>> {
        self.stage_frame_with_directional_set(bank, ring, audit, 1)
    }

    pub fn stage_frame_cached(
        &mut self,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        ring: &mut BankRing,
        audit: usize,
        cache: &mut StandardFrameBankCache,
        variant: u64,
    ) -> Result<Vec<u32>> {
        self.stage_frame_with_directional_set_cached(bank, ring, audit, 1, Some((cache, variant)))
    }

    pub fn stage_frame_with_directional_set(&mut self, bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>, ring: &mut BankRing,
        audit: usize, directional_count: u32) -> Result<Vec<u32>> {
        self.stage_frame_with_directional_set_cached(bank, ring, audit, directional_count, None)
    }

    fn stage_frame_with_directional_set_cached(
        &mut self,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        ring: &mut BankRing,
        audit: usize,
        directional_count: u32,
        mut cache: Option<(&mut StandardFrameBankCache, u64)>,
    ) -> Result<Vec<u32>> {
        let mut offsets = Vec::with_capacity(self.facts.group_sources.len());
        if let Some(own) = self.own.as_mut() {
            let shadow_quality = self.shadow_quality;
            let receives_decals = self.receives_decals;
            for (g, s) in self.facts.group_sources.iter().enumerate() {
                let hash = own.group_hashes[g];
                let build = || -> Result<Vec<u8>> {
                    let b = bank(s)?;
                    standard_frame_guards_with_decals(&b, directional_count, shadow_quality, receives_decals)?;
                    need(b.len() == BANK_BYTES, "whole28 bank")?;
                    Ok(b)
                };
                let next_owned;
                let next: &FrameRootBytes = if let Some((cache, variant)) = cache.as_mut() {
                    cache.get_or_build(*variant, hash, s, build)?
                } else {
                    next_owned = extract_frame_roots(&build()?);
                    &next_owned
                };
                diff_frame_root_writes(g, own.last_roots[g].as_ref(), next, |offset, bytes| {
                    crate::frame_upload::write(&own.queue, &own.buffer, offset, bytes);
                });
                own.last_roots[g] = Some(*next);
                offsets.push((g * BANK_BYTES) as u32);
            }
        } else {
            for s in &self.facts.group_sources {
                let b = bank(s)?;
                standard_frame_guards_with_decals(&b, directional_count, self.shadow_quality, self.receives_decals)?;
                offsets.push(ring.stage(&b)?);
            }
        }
        let n = self.facts.models.len();
        if audit.min(n) > 0 {
            self.input.source.check()?;
        }
        for _ in 0..audit.min(n) {
            let i = self.audit_cursor % n;
            self.audit_cursor += 1;
            let m = &self.facts.models[i];
            let source = self.input.source.source_bank(i)?;
            let b = bank(&source)?;
            need(root(&b, 0) == &self.root0_now[i * 1536..(i + 1) * 1536], &format!("root0 audit: draw {} changed under the current frame", m.mesh))?;
        }
        Ok(offsets)
    }
    /// 906 (rotating cameras): root 0 depends on the camera rotation, which the
    /// 878 host never changes. When `frame`'s view rotation differs from the
    /// last refresh, every admitted draw's root 0 is recomputed with `bank`
    /// (the same canonical/environment setter as `stage_frame`) and the per-draw
    /// buffer is rewritten. Hosts that never call this keep the admitted rows.
    /// Returns true when the rows were rewritten. Call before `stage_frame`.
    pub fn refresh_root0(&mut self, queue: &wgpu::Queue, frame: &AuthoredFrame, bank: &(dyn Fn(&[u8]) -> Result<Vec<u8>> + Sync)) -> Result<bool> {
        let key = view_rotation_key(&frame.view);
        if self.root0_rotation == Some(key) {
            return Ok(false);
        }
        self.input.source.check()?;
        if self.root0_sources.is_empty() {
            for i in 0..self.facts.models.len() {
                let b = self.input.source.source_bank(i)?;
                let t = crate::standard_rock_component::source_bank_normal_transpose(&b)?;
                self.root0_sources.push((root(&b, 0).to_vec(), t));
            }
        }
        // Setter arithmetic for root 0 only (cached world factor); the first draw is
        // checked against the full `bank` here and `stage_frame` audits more per frame.
        let mut rows = Vec::with_capacity(self.root0_sources.len() * 1536);
        for (r0, t) in &self.root0_sources {
            rows.extend(crate::standard_rock_component::source_bank_root0(r0, t, &frame.view)?);
        }
        if !self.facts.models.is_empty() {
            let full = bank(&self.input.source.source_bank(0)?)?;
            need(root(&full, 0) == &rows[..1536], "906 root 0 fast path equals the full setter")?;
        }
        self.root0_now = rows;
        crate::frame_upload::write(queue, &self.roots0, 0, &self.root0_now);
        self.write_instances(queue);
        self.root0_rotation = Some(key);
        Ok(true)
    }
    fn chunk_has_colour_override(&self, c: &StandardChunk) -> bool {
        c.has_hidden
            || self.composer.as_ref().is_some_and(|comp| c.members.iter().any(|di| comp.groups.contains_key(di)))
            || (self.settling() && c.members.iter().any(|&di| self.ghost_g1(di).is_some()))
    }

    fn record_colour_chunks_direct(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        offsets: &[u32],
        chunk_indices: &[usize],
        clip: Option<&[f32; 16]>,
    ) -> usize {
        let mut drawn = 0usize;
        pass.set_pipeline(&self.pipeline);
        let mut mirrored = false;
        for &ci in chunk_indices {
            let c = &self.chunks[ci];
            for &di in &c.members {
                let d = &self.draws[di];
                if self.hidden.contains(&d.mesh) {
                    continue;
                }
                if let Some(clip) = clip
                    && let Some(b) = self.draw_bounds.get(di)
                    && !crate::map_shadows::box_in_clip(b, clip)
                {
                    continue;
                }
                if d.mirrored != mirrored {
                    mirrored = d.mirrored;
                    pass.set_pipeline(if mirrored { &self.pipeline_mirrored } else { &self.pipeline });
                }
                let o = self.group_offset(d, offsets);
                let g1 = self
                    .composer
                    .as_ref()
                    .and_then(|comp| comp.groups.get(&di))
                    .or_else(|| self.ghost_g1(di))
                    .unwrap_or(&d.group1);
                let (g0, o0) = self.g0_binding(di, d);
                pass.set_bind_group(0, g0, &[o0, o]);
                pass.set_bind_group(1, g1.as_ref(), &[o; 4]);
                pass.set_vertex_buffer(0, d.vertices.slice(..));
                pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..d.count, 0, 0..1);
                drawn += 1;
            }
        }
        if mirrored {
            pass.set_pipeline(&self.pipeline);
        }
        count_instanced(drawn, drawn);
        drawn
    }

    /// Own-bank windows execute their pre-recorded bundles (which set the
    /// Standard pipeline themselves; `offsets` are the fixed ones they were recorded with).
    /// Chunks unaffected by hidden roofs, highlights, or settling stay bundled.
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32]) {
        if !self.chunks.is_empty() {
            let any_override = !self.hidden.is_empty() || self.composer.is_some() || self.settling();
            if !any_override {
                pass.execute_bundles(self.chunks.iter().map(|c| &c.bundle));
                count_instanced(self.draws.len(), self.chunk_calls.iter().copied().sum());
                return;
            }
            if self.chunks.len() <= 64 {
                let mut bundles: [Option<&wgpu::RenderBundle>; 64] = [None; 64];
                let mut direct = [0usize; 64];
                let (mut nb, mut nd, mut b_draws, mut b_calls) = (0usize, 0usize, 0usize, 0usize);
                for (ci, c) in self.chunks.iter().enumerate() {
                    if self.chunk_has_colour_override(c) {
                        direct[nd] = ci;
                        nd += 1;
                    } else {
                        bundles[nb] = Some(&c.bundle);
                        nb += 1;
                        b_draws += c.draws;
                        b_calls += self.chunk_calls.get(ci).copied().unwrap_or(c.draws);
                    }
                }
                if nb > 0 {
                    pass.execute_bundles(bundles[..nb].iter().flatten().copied());
                    count_instanced(b_draws, b_calls);
                }
                if nd > 0 {
                    let _ = self.record_colour_chunks_direct(pass, offsets, &direct[..nd], None);
                }
            } else {
                let mut bundles: Vec<&wgpu::RenderBundle> = Vec::with_capacity(self.chunks.len());
                let mut direct: Vec<usize> = Vec::new();
                let (mut b_draws, mut b_calls) = (0usize, 0usize);
                for (ci, c) in self.chunks.iter().enumerate() {
                    if self.chunk_has_colour_override(c) {
                        direct.push(ci);
                    } else {
                        bundles.push(&c.bundle);
                        b_draws += c.draws;
                        b_calls += self.chunk_calls.get(ci).copied().unwrap_or(c.draws);
                    }
                }
                if !bundles.is_empty() {
                    pass.execute_bundles(bundles);
                    count_instanced(b_draws, b_calls);
                }
                if !direct.is_empty() {
                    let _ = self.record_colour_chunks_direct(pass, offsets, &direct, None);
                }
            }
            return;
        }
        let direct = !self.hidden.is_empty() || self.composer.is_some() || self.settling();
        if let Some(b) = self.bundle.as_ref().filter(|_| !direct) {
            pass.execute_bundles(std::iter::once(b));
            count_instanced(self.draws.len(), self.bundle_calls);
            return;
        }
        let mut drawn_direct = 0usize;
        pass.set_pipeline(&self.pipeline);
        let mut mirrored = false;
        for (di, d) in self.draws.iter().enumerate().filter(|(_, d)| !self.hidden.contains(&d.mesh)) {
            if d.mirrored != mirrored {
                mirrored = d.mirrored;
                pass.set_pipeline(if mirrored { &self.pipeline_mirrored } else { &self.pipeline });
            }
            let o = self.group_offset(d, offsets);
            let g1 = self.composer.as_ref().and_then(|c| c.groups.get(&di)).or_else(|| self.ghost_g1(di)).unwrap_or(&d.group1);
            let (g0, o0) = self.g0_binding(di, d);
            pass.set_bind_group(0, g0, &[o0, o]);
            pass.set_bind_group(1, g1.as_ref(), &[o; 4]);
            pass.set_vertex_buffer(0, d.vertices.slice(..));
            pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..d.count, 0, 0..1);
            drawn_direct += 1;
        }
        count_instanced(drawn_direct, drawn_direct);
        if mirrored {
            pass.set_pipeline(&self.pipeline);
        }
    }
    /// [`Self::record`] frustum-culling spatial chunks against `clip` (`view * projection`).
    /// Chunks unaffected by hidden roofs, highlights, or settling keep executing pre-recorded
    /// bundles; only affected visible chunks fall back to per-draw frustum-culled direct draws.
    /// Off (`D2R_STD_CHUNK_CULL=0`) or without chunk bounds: executes all draws as [`Self::record`].
    pub fn record_culled(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32], clip: &[f32; 16]) -> usize {
        if std_chunk_cull_on() && !self.chunks.is_empty() {
            if let Some(wb) = &self.window_bounds
                && !crate::map_shadows::box_in_clip(wb, clip)
            {
                return 0;
            }
            let any_override = !self.hidden.is_empty() || self.composer.is_some() || self.settling();
            let mut drawn = 0usize;
            let mut calls = 0usize;
            if self.chunks.len() <= 64 {
                let mut stack: [Option<&wgpu::RenderBundle>; 64] = [None; 64];
                let mut direct = [0usize; 64];
                let (mut n, mut nd) = (0usize, 0usize);
                for (ci, c) in self.chunks.iter().enumerate() {
                    let has_override = any_override && self.chunk_has_colour_override(c);
                    match classify_colour_chunk(&c.bounds, c.draws, has_override, clip) {
                        ChunkColourAction::Culled => {}
                        ChunkColourAction::Bundle(count) => {
                            stack[n] = Some(&c.bundle);
                            n += 1;
                            drawn += count;
                            calls += self.chunk_calls.get(ci).copied().unwrap_or(count);
                        }
                        ChunkColourAction::Direct => {
                            direct[nd] = ci;
                            nd += 1;
                        }
                    }
                }
                if n > 0 {
                    pass.execute_bundles(stack[..n].iter().flatten().copied());
                    count_instanced(drawn, calls);
                }
                if nd > 0 {
                    drawn += self.record_colour_chunks_direct(pass, offsets, &direct[..nd], Some(clip));
                }
            } else {
                let mut list: Vec<&wgpu::RenderBundle> = Vec::with_capacity(self.chunks.len());
                let mut direct: Vec<usize> = Vec::new();
                for (ci, c) in self.chunks.iter().enumerate() {
                    let has_override = any_override && self.chunk_has_colour_override(c);
                    match classify_colour_chunk(&c.bounds, c.draws, has_override, clip) {
                        ChunkColourAction::Culled => {}
                        ChunkColourAction::Bundle(count) => {
                            list.push(&c.bundle);
                            drawn += count;
                            calls += self.chunk_calls.get(ci).copied().unwrap_or(count);
                        }
                        ChunkColourAction::Direct => {
                            direct.push(ci);
                        }
                    }
                }
                if !list.is_empty() {
                    pass.execute_bundles(list);
                    count_instanced(drawn, calls);
                }
                if !direct.is_empty() {
                    drawn += self.record_colour_chunks_direct(pass, offsets, &direct, Some(clip));
                }
            }
            return drawn;
        }
        self.record(pass, offsets);
        self.draws.len().saturating_sub(self.hidden.len())
    }
    fn chunk_depth_meta(c: &StandardChunk) -> DepthChunkMeta {
        DepthChunkMeta {
            bounds: c.bounds,
            draws: c.draws,
            non_floor_draws: c.non_floor_draws,
            floor_draws: c.floor_draws,
            has_hidden: c.has_hidden,
            has_floor: c.has_floor,
            has_depth_bundle: c.depth_bundle.is_some(),
            has_non_floor_bundle: c.non_floor_depth_bundle.is_some(),
            has_floor_bundle: c.floor_depth_bundle.is_some(),
        }
    }

    fn chunk_depth_bundle(c: &StandardChunk, kind: DepthBundleKind) -> Option<&wgpu::RenderBundle> {
        match kind {
            DepthBundleKind::All => c.depth_bundle.as_ref(),
            DepthBundleKind::NonFloor => c.non_floor_depth_bundle.as_ref(),
            DepthBundleKind::Floor => c.floor_depth_bundle.as_ref(),
        }
    }

    fn mesh_in_depth_subset(&self, mesh: usize, subset: DepthSubset) -> bool {
        match subset {
            DepthSubset::All => true,
            DepthSubset::NonFloor => !self.floor_models.contains(&mesh),
            DepthSubset::Floor => self.floor_models.contains(&mesh),
        }
    }

    fn record_depth_chunks_direct(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        offsets: &[u32],
        chunk_indices: &[usize],
        clip: Option<&[f32; 16]>,
        subset: DepthSubset,
    ) -> usize {
        let Some(p) = &self.depth else { return 0 };
        let prez_group0 = std_prez_group0_on();
        let mut drawn = 0usize;
        pass.set_pipeline(&p[0]);
        let mut mirrored = false;
        for &ci in chunk_indices {
            let c = &self.chunks[ci];
            for &di in &c.members {
                let d = &self.draws[di];
                if self.hidden.contains(&d.mesh) || !self.mesh_in_depth_subset(d.mesh, subset) {
                    continue;
                }
                if let Some(clip) = clip
                    && let Some(b) = self.draw_bounds.get(di)
                    && !crate::map_shadows::box_in_clip(b, clip)
                {
                    continue;
                }
                if d.mirrored != mirrored {
                    mirrored = d.mirrored;
                    pass.set_pipeline(&p[mirrored as usize]);
                }
                let o = self.group_offset(d, offsets);
                let (g0, o0) = self.g0_binding(di, d);
                pass.set_bind_group(0, g0, &[o0, o]);
                if !prez_group0 {
                    pass.set_bind_group(1, d.group1.as_ref(), &[o; 4]);
                }
                pass.set_vertex_buffer(0, d.vertices.slice(..));
                pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..d.count, 0, 0..1);
                drawn += 1;
            }
        }
        drawn
    }

    fn record_depth_subset(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32], subset: DepthSubset) -> usize {
        if self.depth.is_none() || (subset == DepthSubset::Floor && self.floor_models.is_empty()) {
            return 0;
        }
        if !self.chunks.is_empty() {
            let mut drawn = 0usize;
            if self.chunks.len() <= 64 {
                let mut bundles: [Option<&wgpu::RenderBundle>; 64] = [None; 64];
                let mut direct = [0usize; 64];
                let (mut nb, mut nd) = (0usize, 0usize);
                for (ci, c) in self.chunks.iter().enumerate() {
                    let count = match subset {
                        DepthSubset::All => c.draws,
                        DepthSubset::NonFloor => c.non_floor_draws,
                        DepthSubset::Floor => c.floor_draws,
                    };
                    if count == 0 {
                        continue;
                    }
                    let bundle = (!c.has_hidden).then(|| match subset {
                        DepthSubset::All => c.depth_bundle.as_ref(),
                        DepthSubset::NonFloor if !c.has_floor => c.depth_bundle.as_ref(),
                        DepthSubset::NonFloor => c.non_floor_depth_bundle.as_ref(),
                        DepthSubset::Floor => c.floor_depth_bundle.as_ref(),
                    }).flatten();
                    if let Some(b) = bundle {
                        bundles[nb] = Some(b);
                        nb += 1;
                        drawn += count;
                    } else {
                        direct[nd] = ci;
                        nd += 1;
                    }
                }
                if nb > 0 {
                    pass.execute_bundles(bundles[..nb].iter().flatten().copied());
                }
                if nd > 0 {
                    drawn += self.record_depth_chunks_direct(pass, offsets, &direct[..nd], None, subset);
                }
            } else {
                let mut bundles: Vec<&wgpu::RenderBundle> = Vec::with_capacity(self.chunks.len());
                let mut direct: Vec<usize> = Vec::new();
                for (ci, c) in self.chunks.iter().enumerate() {
                    let count = match subset {
                        DepthSubset::All => c.draws,
                        DepthSubset::NonFloor => c.non_floor_draws,
                        DepthSubset::Floor => c.floor_draws,
                    };
                    if count == 0 {
                        continue;
                    }
                    let bundle = (!c.has_hidden).then(|| match subset {
                        DepthSubset::All => c.depth_bundle.as_ref(),
                        DepthSubset::NonFloor if !c.has_floor => c.depth_bundle.as_ref(),
                        DepthSubset::NonFloor => c.non_floor_depth_bundle.as_ref(),
                        DepthSubset::Floor => c.floor_depth_bundle.as_ref(),
                    }).flatten();
                    if let Some(b) = bundle {
                        bundles.push(b);
                        drawn += count;
                    } else {
                        direct.push(ci);
                    }
                }
                if !bundles.is_empty() {
                    pass.execute_bundles(bundles);
                }
                if !direct.is_empty() {
                    drawn += self.record_depth_chunks_direct(pass, offsets, &direct, None, subset);
                }
            }
            return drawn;
        }
        if self.hidden.is_empty() {
            let bundle = match subset {
                DepthSubset::All => self.depth_bundle.as_ref(),
                DepthSubset::NonFloor if self.floor_models.is_empty() => self.depth_bundle.as_ref(),
                DepthSubset::NonFloor => self.non_floor_depth_bundle.as_ref(),
                DepthSubset::Floor => self.floor_depth_bundle.as_ref(),
            };
            if let Some(b) = bundle {
                pass.execute_bundles(std::iter::once(b));
                return match subset {
                    DepthSubset::All => self.draws.len(),
                    DepthSubset::NonFloor => self.draws.len().saturating_sub(self.floor_models.len()),
                    DepthSubset::Floor => self.floor_models.len(),
                };
            }
        }
        self.record_depth_filtered(pass, offsets, |m| self.mesh_in_depth_subset(m, subset))
    }

    fn record_depth_subset_culled(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        offsets: &[u32],
        clip: &[f32; 16],
        subset: DepthSubset,
    ) -> usize {
        if self.depth.is_none() || (subset == DepthSubset::Floor && self.floor_models.is_empty()) {
            return 0;
        }
        if std_chunk_cull_on() && !self.chunks.is_empty() {
            if let Some(wb) = &self.window_bounds
                && !crate::map_shadows::box_in_clip(wb, clip)
            {
                return 0;
            }
            let mut drawn = 0usize;
            if self.chunks.len() <= 64 {
                let mut bundled: [(f32, Option<&wgpu::RenderBundle>); 64] = [(0.0, None); 64];
                let mut direct: [(f32, usize); 64] = [(0.0, 0); 64];
                let (mut nb, mut nd) = (0usize, 0usize);
                for (ci, c) in self.chunks.iter().enumerate() {
                    let meta = Self::chunk_depth_meta(c);
                    match classify_depth_chunk(&meta, clip, subset) {
                        ChunkDepthAction::Empty | ChunkDepthAction::Culled => {}
                        ChunkDepthAction::Bundle(kind, count, depth_key) => {
                            if let Some(b) = Self::chunk_depth_bundle(c, kind) {
                                bundled[nb] = (depth_key, Some(b));
                                nb += 1;
                                drawn += count;
                            } else {
                                direct[nd] = (depth_key, ci);
                                nd += 1;
                            }
                        }
                        ChunkDepthAction::Direct(depth_key) => {
                            direct[nd] = (depth_key, ci);
                            nd += 1;
                        }
                    }
                }
                if nb > 0 {
                    bundled[..nb].sort_by(|a, b| b.0.total_cmp(&a.0));
                    pass.execute_bundles(bundled[..nb].iter().filter_map(|(_, b)| *b));
                }
                if nd > 0 {
                    direct[..nd].sort_by(|a, b| b.0.total_cmp(&a.0));
                    let mut idxs = [0usize; 64];
                    for (k, &(_, ci)) in direct[..nd].iter().enumerate() {
                        idxs[k] = ci;
                    }
                    drawn += self.record_depth_chunks_direct(pass, offsets, &idxs[..nd], Some(clip), subset);
                }
            } else {
                let mut bundled: Vec<(f32, &wgpu::RenderBundle)> = Vec::with_capacity(self.chunks.len());
                let mut direct: Vec<(f32, usize)> = Vec::new();
                for (ci, c) in self.chunks.iter().enumerate() {
                    let meta = Self::chunk_depth_meta(c);
                    match classify_depth_chunk(&meta, clip, subset) {
                        ChunkDepthAction::Empty | ChunkDepthAction::Culled => {}
                        ChunkDepthAction::Bundle(kind, count, depth_key) => {
                            if let Some(b) = Self::chunk_depth_bundle(c, kind) {
                                bundled.push((depth_key, b));
                                drawn += count;
                            } else {
                                direct.push((depth_key, ci));
                            }
                        }
                        ChunkDepthAction::Direct(depth_key) => {
                            direct.push((depth_key, ci));
                        }
                    }
                }
                if !bundled.is_empty() {
                    bundled.sort_by(|a, b| b.0.total_cmp(&a.0));
                    pass.execute_bundles(bundled.into_iter().map(|(_, b)| b));
                }
                if !direct.is_empty() {
                    direct.sort_by(|a, b| b.0.total_cmp(&a.0));
                    let idxs: Vec<usize> = direct.into_iter().map(|(_, ci)| ci).collect();
                    drawn += self.record_depth_chunks_direct(pass, offsets, &idxs, Some(clip), subset);
                }
            }
            return drawn;
        }
        self.record_depth_subset(pass, offsets, subset)
    }

    /// The window's draws depth only (prepass pipelines), in a pass without colour
    /// attachments. No-op when the prepass is off.
    pub fn record_depth(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32]) {
        let _ = self.record_depth_subset(pass, offsets, DepthSubset::All);
    }
    /// Depth prepass of List-0 (non-floor) draws with spatial chunk frustum culling,
    /// front-to-back chunk ordering, and cached per-chunk depth bundles even when floor models
    /// or hidden roofs exist in the window.
    pub fn record_depth_non_floor_culled(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32], clip: &[f32; 16]) {
        let _ = self.record_depth_subset_culled(pass, offsets, clip, DepthSubset::NonFloor);
    }
    /// Depth prepass of List-0 (non-floor) draws only.
    pub fn record_depth_non_floor(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32]) {
        let _ = self.record_depth_subset(pass, offsets, DepthSubset::NonFloor);
    }
    /// Depth prepass of List-2 (floor) draws only, reusing cached floor depth bundles.
    pub fn record_depth_floor(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32]) {
        let _ = self.record_depth_subset(pass, offsets, DepthSubset::Floor);
    }
    /// Depth prepass of List-2 (floor) draws with spatial chunk frustum culling and cached floor bundles.
    pub fn record_depth_floor_culled(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32], clip: &[f32; 16]) -> usize {
        self.record_depth_subset_culled(pass, offsets, clip, DepthSubset::Floor)
    }
    fn record_depth_filtered(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32], keep: impl Fn(usize) -> bool) -> usize {
        let Some(p) = &self.depth else { return 0 };
        let prez_group0 = std_prez_group0_on();
        let mut drawn = 0usize;
        pass.set_pipeline(&p[0]);
        let mut mirrored = false;
        for (di, d) in self.draws.iter().enumerate().filter(|(_, d)| !self.hidden.contains(&d.mesh) && keep(d.mesh)) {
            if d.mirrored != mirrored {
                mirrored = d.mirrored;
                pass.set_pipeline(&p[mirrored as usize]);
            }
            let o = self.group_offset(d, offsets);
            let (g0, o0) = self.g0_binding(di, d);
            pass.set_bind_group(0, g0, &[o0, o]);
            if !prez_group0 {
                pass.set_bind_group(1, d.group1.as_ref(), &[o; 4]);
            }
            pass.set_vertex_buffer(0, d.vertices.slice(..));
            pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..d.count, 0, 0..1);
            drawn += 1;
        }
        drawn
    }
    /// Sets this window's List-2 floor-model draw indices (`mesh`) and caches partitioned
    /// non-floor/floor depth prepass bundles for affected chunks.
    pub fn set_floor_models(&mut self, floor_models: &std::collections::BTreeSet<usize>) {
        self.floor_all = floor_models.clone();
        let own_floor: std::collections::BTreeSet<usize> = self
            .draws
            .iter()
            .map(|d| d.mesh)
            .filter(|m| floor_models.contains(m))
            .collect();
        if self.floor_models == own_floor {
            return;
        }
        self.floor_models = own_floor;
        self.rebuild_floor_depth();
    }

    /// The subsets also need fresh bundles when the group layout or pipeline changes.
    fn rebuild_floor_depth(&mut self) {
        let can_bundle = self.own.is_some() && self.depth.is_some();
        if !self.chunks.is_empty() {
            for c in &mut self.chunks {
                let has_floor = !self.floor_models.is_empty()
                    && c.members.iter().any(|&di| self.floor_models.contains(&self.draws[di].mesh));
                if !has_floor {
                    c.has_floor = false;
                    c.non_floor_depth_bundle = None;
                    c.floor_depth_bundle = None;
                    c.non_floor_draws = c.members.len();
                    c.floor_draws = 0;
                    continue;
                }
                let mut non_floor = Vec::with_capacity(c.members.len());
                let mut floor = Vec::new();
                for &di in &c.members {
                    if self.floor_models.contains(&self.draws[di].mesh) {
                        floor.push(di);
                    } else {
                        non_floor.push(di);
                    }
                }
                c.has_floor = true;
                c.non_floor_draws = non_floor.len();
                c.floor_draws = floor.len();
                if can_bundle {
                    let depth = self.depth.as_ref().unwrap();
                    c.non_floor_depth_bundle = (!non_floor.is_empty())
                        .then(|| build_depth_bundle_instanced(&self.gpu.0, depth, &self.group0, &self.draws, &non_floor, self.inst.as_ref()));
                    c.floor_depth_bundle = (!floor.is_empty())
                        .then(|| build_depth_bundle_instanced(&self.gpu.0, depth, &self.group0, &self.draws, &floor, self.inst.as_ref()));
                } else {
                    c.non_floor_depth_bundle = None;
                    c.floor_depth_bundle = None;
                }
            }
            self.non_floor_depth_bundle = None;
            self.floor_depth_bundle = None;
        } else if can_bundle && !self.floor_models.is_empty() {
            let depth = self.depth.as_ref().unwrap();
            let mut non_floor = Vec::with_capacity(self.draws.len());
            let mut floor = Vec::new();
            for (di, d) in self.draws.iter().enumerate() {
                if self.floor_models.contains(&d.mesh) {
                    floor.push(di);
                } else {
                    non_floor.push(di);
                }
            }
            self.non_floor_depth_bundle = (!non_floor.is_empty())
                .then(|| build_depth_bundle_instanced(&self.gpu.0, depth, &self.group0, &self.draws, &non_floor, self.inst.as_ref()));
            self.floor_depth_bundle = (!floor.is_empty())
                .then(|| build_depth_bundle_instanced(&self.gpu.0, depth, &self.group0, &self.draws, &floor, self.inst.as_ref()));
        } else {
            self.non_floor_depth_bundle = None;
            self.floor_depth_bundle = None;
        }
    }
    pub fn has_floor_models(&self) -> bool {
        !self.floor_models.is_empty()
    }
    /// Every List-2 floor-model mesh of the packet (Standard and AlphaThreshold draws).
    pub fn floor_all(&self) -> &std::collections::BTreeSet<usize> {
        &self.floor_all
    }
    /// Batch 16A: sets this window's world XZ bounds expanded to cover overhanging preset models.
    pub fn set_model_bounds(&mut self, bounds: [f32; 4]) {
        self.model_bounds = Some(bounds);
    }
    pub fn model_bounds(&self) -> Option<[f32; 4]> {
        self.model_bounds
    }
    /// The frame-root group offset of a direct draw: the window's own bank (fixed
    /// `group * BANK_BYTES`, as its bundles) or the shared ring's offsets.
    fn group_offset(&self, d: &DrawGpu, offsets: &[u32]) -> u32 {
        if self.own.is_some() { (d.group * BANK_BYTES) as u32 } else { offsets[d.group] }
    }
    /// The packet draws to leave out (a fading roof). Returns whether it changed.
    pub fn set_hidden(&mut self, hidden: &std::collections::BTreeSet<usize>) -> bool {
        if hidden.is_empty() && self.hidden.is_empty() {
            return false;
        }
        // Only this window's own draws (the set also names the packet's AlphaThreshold draws).
        let unchanged = self.hidden.iter().all(|m| hidden.contains(m))
            && !self.draws.iter().any(|d| hidden.contains(&d.mesh) && !self.hidden.contains(&d.mesh));
        if unchanged {
            return false;
        }
        let own: std::collections::BTreeSet<usize> = if hidden.is_empty() {
            Default::default()
        } else {
            self.draws.iter().map(|d| d.mesh).filter(|m| hidden.contains(m)).collect()
        };
        self.hidden = own;
        for c in &mut self.chunks {
            c.has_hidden = !self.hidden.is_empty()
                && c.members.iter().any(|&di| self.hidden.contains(&self.draws[di].mesh));
        }
        true
    }
    pub fn hidden(&self) -> &std::collections::BTreeSet<usize> {
        &self.hidden
    }
    /// Draws rendered semi-transparent after actors (`mesh -> alpha`).
    pub fn set_transparent(&mut self, alphas: &BTreeMap<usize, f32>) -> bool {
        if alphas.is_empty() && self.transparent.is_empty() {
            return false;
        }
        let own: BTreeMap<usize, f32> = self.draws.iter()
            .filter_map(|d| alphas.get(&d.mesh).map(|&a| (d.mesh, a)))
            .collect();
        let same = self.transparent.len() == own.len()
            && self.transparent.iter().zip(&own).all(|((k0, a0), (k1, a1))| k0 == k1 && (a0 - a1).abs() < 0.005);
        if same {
            return false;
        }
        self.transparent = own;
        true
    }
    pub fn has_transparent(&self) -> bool {
        !self.transparent.is_empty()
    }
    pub fn transparent_count(&self) -> usize {
        self.transparent.len()
    }
    /// Record semi-transparent `WallTransparencyComponent` hut walls & fading roofs using constant-alpha blend.
    pub fn record_transparent(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32]) {
        if self.transparent.is_empty() {
            return;
        }
        let mut mirrored = None;
        let mut last_alpha = -1.0f32;
        for (di, d) in self.draws.iter().enumerate() {
            let Some(&alpha) = self.transparent.get(&d.mesh) else { continue };
            if mirrored != Some(d.mirrored) {
                mirrored = Some(d.mirrored);
                pass.set_pipeline(&self.transparent_pipeline[d.mirrored as usize]);
            }
            if (alpha - last_alpha).abs() >= 0.005 {
                last_alpha = alpha;
                let a = f64::from(alpha.clamp(0.0, 1.0));
                pass.set_blend_constant(wgpu::Color { r: a, g: a, b: a, a });
            }
            let o = self.group_offset(d, offsets);
            let (g0, o0) = self.g0_binding(di, d);
            pass.set_bind_group(0, g0, &[o0, o]);
            // loadperf dynfix (ZIP 47 Act IV): the kind-3 colour pipeline uses the full two-group layout, so group 1
            // is always bound here. The Report 85 group-0-only guard (`D2R_STD_PREZ_GROUP0`) belongs to the depth
            // prepass (kind 1); the int-z23 cherry-pick (e329dd447) matched these lines and placed it here by mistake.
            pass.set_bind_group(1, d.group1.as_ref(), &[o; 4]);
            pass.set_vertex_buffer(0, d.vertices.slice(..));
            pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..d.count, 0, 0..1);
        }
    }
    /// [`Self::record_depth`] frustum-culling spatial chunks against `clip` (`view * projection`)
    /// with front-to-back chunk ordering and per-chunk hidden-roof fallback.
    pub fn record_depth_culled(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32], clip: &[f32; 16]) -> usize {
        self.record_depth_subset_culled(pass, offsets, clip, DepthSubset::All)
    }
    /// Sets hovered `LitVersion == 1` warp doorway draws (`mesh`) and brighten scalar.
    pub fn set_highlight(&mut self, meshes: &std::collections::BTreeSet<usize>, scalar: f32) -> bool {
        if meshes.is_empty() && self.highlight.0.is_empty() {
            return false;
        }
        let own: std::collections::BTreeSet<usize> = self.draws.iter().map(|d| d.mesh).filter(|m| meshes.contains(m) && !self.hidden.contains(m)).collect();
        let sc = if own.is_empty() { 0.0 } else { scalar.clamp(0.0, 1.5) };
        if self.highlight.0 == own && (self.highlight.1 - sc).abs() < 0.005 {
            return false;
        }
        self.highlight = (own, sc);
        self.build_composer();
        true
    }
    pub fn has_highlight(&self) -> bool {
        !self.highlight.0.is_empty() && self.highlight.1 > 0.001 && self.composer.is_none()
    }
    /// The highlighted draws with a PS CB2 root 16 copy of their own (composer fields).
    pub fn composer_draws(&self) -> usize {
        self.composer.as_ref().map_or(0, |c| c.slots.len())
    }
    fn build_composer(&mut self) {
        self.composer = None;
        let (set, sc) = (&self.highlight.0, self.highlight.1);
        if !warp_composer_on() || !STANDARD_UNIT_LIGHT || set.is_empty() || sc <= 0.001 {
            return;
        }
        let slots: Vec<usize> = self
            .draws
            .iter()
            .enumerate()
            .filter(|(_, d)| set.contains(&d.mesh) && d.recipe.as_ref().is_some_and(|r| r.iter().any(|(b, _)| *b == 2)))
            .map(|(di, _)| di)
            .collect();
        if slots.is_empty() {
            return;
        }
        let (device, _, layout) = &self.gpu;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("878b warp highlight root 16"),
            size: (slots.len() * 1536) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut groups = BTreeMap::new();
        for (k, &di) in slots.iter().enumerate() {
            let recipe = self.draws[di].recipe.as_ref().unwrap();
            let entries: Vec<wgpu::BindGroupEntry<'_>> = recipe
                .iter()
                .map(|(b, r)| {
                    let resource = match (b, r) {
                        (2, G1Res::Buf(..)) => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &buffer, offset: (k * 1536) as u64, size: wgpu::BufferSize::new(1536) }),
                        (_, G1Res::Buf(buf, offset, size)) => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: buf, offset: *offset, size: *size }),
                        (_, G1Res::View(v)) => wgpu::BindingResource::TextureView(v),
                        (_, G1Res::Sampler(v)) => wgpu::BindingResource::Sampler(v),
                    };
                    wgpu::BindGroupEntry { binding: *b, resource }
                })
                .collect();
            groups.insert(di, Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("878b warp highlight draw"), layout, entries: &entries })));
        }
        self.composer = Some(Composer { buffer, slots, groups });
        self.write_composer();
    }
    /// The composer copies follow the current per-draw root 16 words (decal bit, light masks).
    fn write_composer(&self) {
        let Some(c) = &self.composer else { return };
        let per = self.light_masks.as_deref().filter(|_| self.masks_bound);
        let at = FLAGS_AT - 16 * 1536;
        let mut staged = Vec::with_capacity(c.slots.len() * 1536);
        let mut slot = [0u8; 1536];
        for &di in &c.slots {
            let i = self.draws[di].model;
            slot.copy_from_slice(&self.facts.models[i].root16);
            let base = u32::from_le_bytes(slot[at..at + 4].try_into().unwrap());
            let word = draw_flags(base, per.and_then(|p| p[i]), self.decal_bit);
            slot[at..at + 4].copy_from_slice(&word.to_le_bytes());
            composer_highlight_root16(&mut slot, self.highlight.1);
            staged.extend_from_slice(&slot);
        }
        crate::frame_upload::write(&self.gpu.1, &c.buffer, 0, &staged);
    }
    /// Additive depth-EQUAL brighten pass for hovered `LitVersion == 1` warp doorways.
    pub fn record_highlight(&self, pass: &mut wgpu::RenderPass<'_>, offsets: &[u32]) {
        if !self.has_highlight() {
            return;
        }
        let s = f64::from(self.highlight.1);
        pass.set_blend_constant(wgpu::Color { r: s, g: s, b: s, a: 0.0 });
        let mut mirrored = None;
        for (di, d) in self.draws.iter().enumerate() {
            if !self.highlight.0.contains(&d.mesh) {
                continue;
            }
            if mirrored != Some(d.mirrored) {
                mirrored = Some(d.mirrored);
                pass.set_pipeline(&self.highlight_pipeline[d.mirrored as usize]);
            }
            let o = self.group_offset(d, offsets);
            let (g0, o0) = self.g0_binding(di, d);
            pass.set_bind_group(0, g0, &[o0, o]);
            pass.set_bind_group(1, d.group1.as_ref(), &[o; 4]);
            pass.set_vertex_buffer(0, d.vertices.slice(..));
            pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..d.count, 0, 0..1);
        }
    }
    /// Mirrored (cull FRONT) draws of this window (910).
    pub fn mirrored_count(&self) -> usize {
        self.draws.iter().filter(|d| d.mirrored).count()
    }
    /// Content identities of every uploaded resource the draws reference
    /// (shared immutable buffers/textures appear once per key).
    pub fn resource_ids(&self) -> impl Iterator<Item = String> + '_ {
        self.input.keys.iter().map(|k| format!("{k:?}"))
    }
    pub fn roots0_bytes(&self) -> u64 {
        self.roots0.size()
    }
}

/// 900: (resource references summed over windows, distinct resources) of the
/// given windows, by content key (the counts `resource_ids` gave, without
/// formatting every key).
pub fn shared_resource_counts<'a>(windows: impl Iterator<Item = &'a StandardWindow>) -> (usize, usize) {
    let mut union: BTreeSet<&Key> = BTreeSet::new();
    let mut sum = 0usize;
    for w in windows {
        sum += w.input.keys.len();
        union.extend(w.input.keys.iter());
    }
    (sum, union.len())
}

/// Current-frame model-domain coverage: per window, every admitted draw was
/// recorded into this frame's submission; completion only by the queue's own
/// callback (fence).
pub struct StandardCoverage {
    pub frame_ordinal: u64,
    pub windows: Vec<(Window, usize, usize)>,
    pub recorded_draws: usize,
    pub required_current: Vec<Window>,
    completed: Arc<AtomicBool>,
}
impl StandardCoverage {
    pub fn new(frame_ordinal: u64, required_current: Vec<Window>) -> Self {
        Self { frame_ordinal, windows: vec![], recorded_draws: 0, required_current, completed: Arc::new(AtomicBool::new(false)) }
    }
    /// `recorded` draws of a window that admitted `admitted` draws.
    pub fn recorded(&mut self, window: &Window, recorded: usize, admitted: usize) {
        self.windows.push((window.clone(), recorded, admitted));
        self.recorded_draws += recorded;
    }
    /// Every Current window recorded all of its admitted Standard draws.
    pub fn covers_current(&self) -> bool {
        self.required_current.iter().all(|w| self.windows.iter().any(|(x, r, a)| x == w && r == a && *a > 0))
    }
    pub fn on_submitted(&self, queue: &wgpu::Queue) {
        let c = self.completed.clone();
        queue.on_submitted_work_done(move || c.store(true, Ordering::Release));
    }
    pub fn completed(&self) -> bool {
        self.completed.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod standard_tests {
    use super::*;
    #[test]
    fn composer_highlight_root16_words() {
        let mut cb = vec![0u8; 1536];
        let at = FLAGS_AT - 16 * 1536;
        cb[at..at + 4].copy_from_slice(&2u32.to_le_bytes());
        cb[324..328].copy_from_slice(&1f32.to_le_bytes());
        let flags = compose_roots16(std::iter::once((cb.as_slice(), Some(16))), true);
        let mut slot = flags.clone();
        composer_highlight_root16(&mut slot, 0.3);
        let word = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        assert_eq!(at, 320, "CB2[20].x is the flag word");
        assert_eq!(f32::from_le_bytes(slot[304..308].try_into().unwrap()), 0.3, "CB2[19].x value adjustment");
        assert_eq!(word(&slot, 316), 1, "CB2[19].w adjust on");
        assert_eq!(word(&slot, 320), word(&flags, 320) | 8, "CB2[20].x keeps the draw word and ORs 8");
        assert_eq!(f32::from_le_bytes(slot[324..328].try_into().unwrap()), 0.0, "CB2[20].y shadow attenuation off");
        assert_eq!(slot[..304], flags[..304]);
        assert_eq!(slot[328..], flags[328..]);
    }
    fn frame(tx: f32) -> AuthoredFrame {
        let mut view = [0f32; 16];
        // Rotated authored view (rows) plus a translation.
        let (c, s) = (0.766_044_4f32, 0.642_787_6f32);
        view[0] = 1.;
        view[5] = c;
        view[6] = s;
        view[9] = -s;
        view[10] = c;
        view[12] = -568.36 + tx;
        view[13] = 9.8;
        view[14] = 238.2;
        view[15] = 1.;
        let mut projection = [0f32; 16];
        projection[0] = 1.08055;
        projection[5] = 1.92098;
        projection[10] = 1.001;
        projection[11] = 1.;
        projection[14] = -1.001;
        AuthoredFrame { width: WIDTH, height: HEIGHT, seconds: 1.5, view, projection }
    }
    fn rows() -> MapSetterRows {
        let mut day = [0u8; 80];
        day[16..20].copy_from_slice(&1u32.to_le_bytes());
        let mut exposure = [0u8; 1568];
        exposure[1552..1556].copy_from_slice(&1f32.to_le_bytes());
        MapSetterRows { sh: [0; 144], day, exposure }
    }
    fn bank(world_scale: f32, tx: f32, tile_word: f32) -> Vec<u8> {
        let mut b = vec![0u8; BANK_BYTES];
        let mut w = [0f32; 16];
        w[0] = world_scale;
        w[5] = world_scale * 0.5;
        w[10] = world_scale;
        w[12] = tx;
        w[15] = 1.;
        for (i, v) in w.iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            b[64 + i * 4..68 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        let g = |cb: usize, row: usize, lane: usize| (14 + cb) * 1536 + row * 16 + lane * 4;
        b[g(10, 13, 2)..g(10, 13, 2) + 4].copy_from_slice(&1u32.to_le_bytes());
        b[g(10, 13, 3)..g(10, 13, 3) + 4].copy_from_slice(&1u32.to_le_bytes());
        b[(14 + 10) * 1536 + 60..(14 + 10) * 1536 + 64].copy_from_slice(&tile_word.to_le_bytes());
        b
    }
    #[test]
    fn frame_roots_are_shared_per_group_and_root0_is_translation_invariant() {
        let r = rows();
        let (f0, f1) = (frame(0.), frame(137.25));
        let (a, b, c) = (bank(1., 10., -240.), bank(2.5, 300., -240.), bank(1., 10., -60.));
        let (a0, b0, c0, a1) = (current_bank(&a, &f0, &r).unwrap(), current_bank(&b, &f0, &r).unwrap(), current_bank(&c, &f0, &r).unwrap(), current_bank(&a, &f1, &r).unwrap());
        // Same source frame roots: identical setter output in every frame root.
        assert_eq!(group_key(&a), group_key(&b));
        for rr in FRAME_ROOTS {
            assert_eq!(root(&a0, rr), root(&b0, rr), "root {rr}");
        }
        // A different tile word is a different group (root 24 keeps it).
        assert_ne!(group_key(&a), group_key(&c));
        assert_ne!(root(&a0, 24), root(&c0, 24));
        // World differs: root 0 differs; camera translation leaves root 0 alone.
        assert_ne!(root(&a0, 0), root(&b0, 0));
        assert_eq!(root(&a0, 0), root(&a1, 0));
        assert_ne!(root(&a0, 3), root(&a1, 3));
        for rr in SOURCE_ROOTS {
            if rr == 16 && STANDARD_UNIT_LIGHT {
                // 900: root 16 differs only by the unit-light flag value 2 (original lightMask 19).
                let (mut x, mut y) = (root(&a0, 16).to_vec(), root(&a, 16).to_vec());
                let w = |b: &[u8]| u32::from_le_bytes(b[320..324].try_into().unwrap());
                assert_eq!(w(&x), w(&y) | 2);
                x[320..324].fill(0);
                y[320..324].fill(0);
                assert_eq!(x, y);
            } else {
                assert_eq!(root(&a0, rr), root(&a, rr));
            }
        }
        standard_guards(&a0).unwrap();
    }
    #[test]
    fn draw_flags_take_unit_light_and_decal_gate_from_the_placement_mask() {
        // Setter word 2 (unit light on), the census masks 19 / 18 / 17 / 16 / 1 / 0.
        for (mask, decal, want) in [(19, false, 2), (19, true, 18), (18, true, 18), (17, false, 0), (17, true, 16),
            (16, true, 16), (16, false, 0), (1, true, 0), (0, true, 0), (0, false, 0)] {
            assert_eq!(draw_flags(2, Some(mask), decal), want, "mask {mask} decal {decal}");
        }
        // Unknown mask: today's word. Setter without the unit light: never 2.
        assert_eq!((draw_flags(2, None, false), draw_flags(2, None, true)), (2, 18));
        assert_eq!(draw_flags(0, Some(19), true), 16);
        // Bits the PS does not read keep the bound word.
        assert_eq!(draw_flags(2 | 0x100 | 1, Some(16), false), 0x101);
        let mut a = vec![5u8; 1536];
        a[320..324].copy_from_slice(&2u32.to_le_bytes());
        let s = compose_roots16([(a.as_slice(), Some(17)), (a.as_slice(), None), (a.as_slice(), Some(19))].into_iter(), true);
        let w = |i: usize| u32::from_le_bytes(s[i * 1536 + 320..i * 1536 + 324].try_into().unwrap());
        assert_eq!((w(0), w(1), w(2)), (16, 18, 18));
        assert!(s.iter().enumerate().all(|(i, b)| (320..324).contains(&(i % 1536)) || *b == 5));
    }
    #[test]
    fn root16_aliases_match_staged_unit_light_and_decal_flags() {
        let mut donor = vec![0u8; 1536];
        donor[320] = 2;
        let masks = [Some(19), Some(1), Some(17), Some(3), Some(0x113), None];
        let key = |i: usize| root16_alias_key(&donor, true, masks[i]);
        let mut first = std::collections::HashMap::new();
        let alias = (0..masks.len()).map(|i| *first.entry(key(i)).or_insert(i)).collect::<Vec<_>>();
        assert_eq!(alias, [0, 1, 2, 3, 0, 5]);
        for on in [false, true] {
            let staged = compose_roots16(masks.iter().map(|&mask| (donor.as_slice(), mask)), on);
            let flags = |i: usize| staged[i * 1536 + 320];
            assert_eq!(flags(0), if on { 18 } else { 2 });
            assert_eq!(flags(1), 0);
            for (i, &row) in alias.iter().enumerate() {
                assert_eq!(flags(i), flags(row));
            }
        }
    }

    #[test]
    fn stage_receiver_splits_cb2_aliases_and_preserves_donor_lighting() {
        let mut donor = vec![0x5a; 1536];
        donor[320..324].copy_from_slice(&0x103u32.to_le_bytes());
        let receivers = [false, true, true];
        let key = |i: usize| root16_alias_key(&donor, receivers[i], None);
        assert_ne!(key(0), key(1));
        assert_eq!(key(1), key(2));
        assert_eq!(key(1), root16_alias_key(&donor, true, None));
        let stage = |on| gated_roots16([(donor.as_slice(), None); 3].into_iter(), on, Some(&receivers));
        let mut expected = donor.repeat(3);
        assert_eq!(stage(false), expected);
        for i in [1, 2] { expected[i * 1536 + 320] |= 16; }
        assert_eq!(stage(true), expected);
        assert_eq!(stage(false), donor.repeat(3));
    }

    #[test]
    fn stage_receiver_quality_zero_keeps_the_donor_directional_set() {
        let mut b = current_bank(&bank(1., 0., -60.), &frame(0.), &rows()).unwrap();
        b[FLAGS_AT] |= 16;
        for count in [1u32, 2] {
            b[15 * 1536..15 * 1536 + 4].copy_from_slice(&count.to_le_bytes());
            standard_frame_guards_with_decals(&b, count, Some(0), true).unwrap();
            assert!(standard_frame_guards_with_decals(&b, count, None, false).is_err());
            assert!(standard_frame_guards_with_decals(&b, count + 1, Some(0), true).is_err());
        }
        b[24 * 1536 + 31 * 16 + 12] = 1;
        assert!(standard_frame_guards_with_decals(&b, 2, Some(0), true).is_err());
    }

    #[test]
    fn decal_roots16_sets_only_the_cb2_decal_bit() {
        let mut a = vec![7u8; 1536];
        a[320..324].copy_from_slice(&3u32.to_le_bytes());
        let mut b = vec![9u8; 1536];
        b[320..324].copy_from_slice(&19u32.to_le_bytes());
        let off = decal_roots16([a.as_slice(), b.as_slice()].into_iter(), false);
        assert_eq!(off, [a.clone(), b.clone()].concat(), "off = the bound copies");
        let on = decal_roots16([a.as_slice(), b.as_slice()].into_iter(), true);
        let w = |x: &[u8], i: usize| u32::from_le_bytes(x[i * 1536 + 320..i * 1536 + 324].try_into().unwrap());
        assert_eq!((w(&on, 0), w(&on, 1)), (19, 19));
        for (i, (x, y)) in on.iter().zip(&off).enumerate() {
            if !(320..324).contains(&(i % 1536)) {
                assert_eq!(x, y, "byte {i}");
            }
        }
    }
    #[test]
    fn standard_guards_refuse_each_changed_guard_and_unit_flag() {
        let r = rows();
        let good = current_bank(&bank(1., 0., -60.), &frame(0.), &r).unwrap();
        standard_guards(&good).unwrap();
        for (cb, row, lane, v) in [(1usize, 0usize, 0usize, 0u32), (10, 31, 3, 1), (10, 33, 3, 1), (10, 85, 3, 1), (10, 86, 3, 1), (10, 13, 2, 0), (10, 13, 3, 0)] {
            let mut b = good.clone();
            let at = (14 + cb) * 1536 + row * 16 + lane * 4;
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
            assert!(standard_guards(&b).is_err(), "cb{cb}[{row}].{lane}");
        }
        let mut b = good.clone();
        b[16 * 1536 + 320..16 * 1536 + 324].copy_from_slice(&if STANDARD_UNIT_LIGHT { 0u32 } else { 2u32 }.to_le_bytes());
        assert!(standard_guards(&b).is_err());
        b[16 * 1536 + 320..16 * 1536 + 324].copy_from_slice(&16u32.to_le_bytes());
        assert!(standard_guards(&b).is_err());
        let mut b = good;
        b[15 * 1536..15 * 1536 + 4].copy_from_slice(&2u32.to_le_bytes());
        assert!(standard_directional_set_guards(&b, 2).is_ok());
        assert!(standard_guards(&b).is_err());
        b[24 * 1536 + 31 * 16 + 12..24 * 1536 + 32 * 16].copy_from_slice(&1u32.to_le_bytes());
        assert!(standard_directional_set_guards(&b, 2).is_err());
    }
    /// A prop receiver window's bank (pf receiver rows at the live quality) passes that window's guard
    /// but not the plain Standard guard the front-end DetailNormal instances check
    /// (`map_detail_normal::prepare` -> `standard_directional_set_guards`). The scene therefore prepares those
    /// instances with the bank before the receiver rows (`bank_for(b, false)` in `world_host/scene.rs`); with the
    /// receiver bank, Character Select failed at "Standard668 guard PS b10[31].3 = 0x0 (actual 0x3)".
    #[test]
    fn detail_normal_instances_need_the_bank_without_the_receiver_rows() {
        let r = rows();
        let plain = current_bank(&bank(1., 0., -60.), &frame(0.), &r).unwrap();
        let quality = 3u32;
        let rx = crate::map_shadows::ReceiverRows { rows: vec![(31, [0., 0., 0., f32::from_bits(quality)]), (33, [0., 0., 0., f32::from_bits(quality)])] };
        let mut receiver = plain.clone();
        rx.patch_terrain_bank(&mut receiver).unwrap();
        standard_frame_guards_with_decals(&receiver, 1, Some(quality), false).expect("the receiver window's own guard");
        let detail = standard_directional_set_guards(&receiver, 1).expect_err("DetailNormal guard refuses the receiver bank");
        assert!(detail.to_string().contains("b10[31].3 = 0x0 (actual 0x3)"), "{detail}");
        standard_directional_set_guards(&plain, 1).expect("DetailNormal guard accepts the plain bank");
    }
    #[test]
    fn coverage_requires_every_admitted_draw_of_each_current_window() {
        let w = |k: &str| Window { key: k.into(), content: [1; 32] };
        let mut c = StandardCoverage::new(7, vec![w("a"), w("b")]);
        c.recorded(&w("a"), 12, 12);
        assert!(!c.covers_current());
        c.recorded(&w("b"), 3, 4);
        assert!(!c.covers_current());
        let mut c = StandardCoverage::new(7, vec![w("a")]);
        c.recorded(&w("a"), 12, 12);
        assert!(c.covers_current() && !c.completed());
    }
    #[test]
    fn boundaries_stay_explicit() {
        assert!(standard_boundaries().contains(&StandardBoundary::StandardFlag0EmptyGridUnqualified));
        assert_eq!(RAW20.len(), 4);
        assert_eq!(FRAME_ROOTS.iter().chain(&SOURCE_ROOTS).collect::<BTreeSet<_>>().len(), 8);
    }
    /// Qualified payload fixture (private stage export): parse, validate,
    /// reflect and check the physical set. CPU only.
    #[test]
    #[ignore = "private authored-scene stage export; set D2R_STANDARD_STAGE_EXPORT"]
    fn qualified_standard_payloads_reflect_to_the_physical_set() {
        let p = std::path::PathBuf::from(std::env::var("D2R_STANDARD_STAGE_EXPORT").unwrap());
        let prog = StandardProgram::load(Path::new(option_env!("D2R_MAP_FIXTURE_ROOT").unwrap_or(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.."))), &p).unwrap();
        println!("{}", serde_json::to_string_pretty(&prog.receipt).unwrap());
        assert_eq!(prog.vertex.locations, vec![0, 1, 2, 3]);
    }
}

/// parts 2b: the AlphaThreshold split of the Standard domain is a no-op without the
/// producer's `alphaThresholdFirst` (old packets, prepared entries), and records exactly the
/// draws before it otherwise (refused draws keep their packet mesh index).
#[cfg(test)]
mod alpha_threshold_split {
    use super::*;
    #[test]
    fn copies_of_a_mesh_bind_one_material_bank() {
        let bank = |at: usize, value: u8| {
            let mut b = vec![7u8; BANK_BYTES];
            b[at] = value;
            material_pages_of(&b).concat()
        };
        let pages = [bank(0, 1), bank(12, 2), bank(18 * 1536, 3), bank(20 * 1536 + 1535, 4), bank(18 * 1536, 3), bank(19 * 1536, 5)];
        let mut first = std::collections::HashMap::new();
        let taken: Vec<usize> = pages.iter().enumerate().map(|(i, p)| material_first(&mut first, p, i)).collect();
        assert_eq!(taken, [0, 0, 2, 3, 2, 0]);
    }
    fn facts(meshes: &[usize]) -> StandardSourceFacts {
        let k = || Key::Texture("t".into());
        let models = meshes
            .iter()
            .map(|&mesh| ModelFacts { mesh, index_count: 3, vertices: k(), indices: k(), bank: k(), material_pages: Vec::new().into(), group: 0, images: vec![], root0: vec![], root16: vec![], mirrored: false })
            .collect();
        StandardSourceFacts { models, group_sources: vec![], refused: vec![], distinct_geometry: 0, distinct_textures: 0, logical_bytes: 0, base_flags: BTreeMap::new(), source_ao_weights: BTreeMap::new(), check_ms: 0.0, alpha_threshold_first: None, grunge_first: None }
    }
    #[test]
    fn absent_first_draws_everything() {
        let f = facts(&[1, 2, 3, 5]);
        assert_eq!(f.alpha_threshold_first, None);
        assert_eq!(f.standard_admitted(), 4);
        assert!(f.models.iter().all(|m| standard_program_draw(m.mesh, f.alpha_threshold_first)));
        assert_eq!(f.with_alpha_threshold_first(None).standard_admitted(), 4);
    }
    #[test]
    fn present_first_splits_by_packet_draw_index() {
        // packet draws 0..=4 (meshes 1..=5), draw 3 refused by the source checks; AT from draw 3.
        let f = facts(&[1, 2, 3, 5]).with_alpha_threshold_first(Some(3));
        assert_eq!(f.standard_admitted(), 3);
        let at: Vec<usize> = f.models.iter().filter(|m| !standard_program_draw(m.mesh, f.alpha_threshold_first)).map(|m| m.mesh).collect();
        assert_eq!(at, vec![5]);
        assert_eq!(facts(&[1, 2]).with_alpha_threshold_first(Some(0)).standard_admitted(), 0);
    }

    #[test]
    fn standard_chunk_partition_and_frustum_cull() {
        // 5 draws spread across two distant 48u spatial cells: chunk size 2 groups cell (0,0) together
        // and cell (10,10) together, with exact union AABBs.
        let bounds = vec![
            [[500.0, 0.0, 500.0], [510.0, 10.0, 510.0]],
            [[2.0, 0.0, 2.0], [10.0, 8.0, 10.0]],
            [[505.0, -2.0, 502.0], [515.0, 12.0, 512.0]],
            [[12.0, 1.0, 4.0], [20.0, 9.0, 12.0]],
        ];
        let chunks = partition_standard_chunks(&bounds, 2);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].1, vec![1, 3]);
        assert_eq!(chunks[0].0, [[2.0, 0.0, 2.0], [20.0, 9.0, 12.0]]);
        assert_eq!(chunks[1].1, vec![0, 2]);
        assert_eq!(chunks[1].0, [[500.0, -2.0, 500.0], [515.0, 12.0, 512.0]]);
        // Report 82 (D2R_TIGHT_CHUNKS): cell_bounded=true keeps draws in separate 32u cells
        // in separate chunks even when chunk_size >= total draws (never bridging distant cells into
        // one giant spanning AABB), while legacy cell_bounded=false merges them.
        let tight = partition_standard_chunks_mode(&bounds, 24, true);
        assert_eq!(tight.len(), 2);
        assert_eq!(tight[0].1, vec![1, 3]);
        assert_eq!(tight[1].1, vec![0, 2]);
        let legacy = partition_standard_chunks_mode(&bounds, 24, false);
        assert_eq!(legacy.len(), 1);
        assert_eq!(legacy[0].1.len(), 4);
        // Identity clip matrix: NDC x,y in [-1,1], z in [0,1].
        let id = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        assert!(crate::map_shadows::box_in_clip(&[[-0.5, -0.5, 0.1], [0.5, 0.5, 0.9]], &id));
        assert!(!crate::map_shadows::box_in_clip(&[[2.0, -0.5, 0.1], [3.0, 0.5, 0.9]], &id));
        // Non-finite AABB must conservatively stay visible (never culled).
        assert!(crate::map_shadows::box_in_clip(&[[f32::NAN, 0.0, 0.0], [1.0, 1.0, 1.0]], &id));
    }

    #[test]
    fn std_prez_group0_gate() {
        assert!(std_prez_group0_for(None));
        assert!(std_prez_group0_for(Some("1")));
        assert!(!std_prez_group0_for(Some("0")));
        assert!(!std_prez_group0_for(Some(" 0 ")));
    }

    #[test]
    fn std_group1_dedup_gate() {
        assert_eq!(STD_GROUP1_DEDUP_ENV, "D2R_STD_GROUP1_DEDUP");
        assert!(std_group1_dedup_on());
    }

    #[test]
    fn depth_non_floor_culled_preserves_frustum_culling_and_bundles_with_floor_models() {
        // Identity clip matrix: NDC x,y in [-1, 1], z in [0, 1].
        // Larger z sorts earlier for reversed-Z front-to-back Hi-Z ordering.
        let id = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let chunks = vec![
            // Chunk 0: visible, farther (z ~ 0.2), non-floor only -> reuses full depth bundle.
            DepthChunkMeta {
                bounds: [[-0.5, -0.5, 0.15], [0.5, 0.5, 0.25]],
                draws: 5,
                non_floor_draws: 5,
                floor_draws: 0,
                has_hidden: false,
                has_floor: false,
                has_depth_bundle: true,
                has_non_floor_bundle: false,
                has_floor_bundle: false,
            },
            // Chunk 1: visible, closer (z ~ 0.8), mixed floor + non-floor -> uses partitioned bundles.
            DepthChunkMeta {
                bounds: [[-0.4, -0.4, 0.75], [0.4, 0.4, 0.85]],
                draws: 6,
                non_floor_draws: 4,
                floor_draws: 2,
                has_hidden: false,
                has_floor: true,
                has_depth_bundle: true,
                has_non_floor_bundle: true,
                has_floor_bundle: true,
            },
            // Chunk 2: outside clip frustum, mixed floor + non-floor -> frustum-culled.
            DepthChunkMeta {
                bounds: [[5.0, -0.5, 0.4], [6.0, 0.5, 0.6]],
                draws: 8,
                non_floor_draws: 6,
                floor_draws: 2,
                has_hidden: false,
                has_floor: true,
                has_depth_bundle: true,
                has_non_floor_bundle: true,
                has_floor_bundle: true,
            },
            // Chunk 3: visible, middle depth (z ~ 0.5), floor-only -> skipped in non-floor pass.
            DepthChunkMeta {
                bounds: [[-0.2, -0.2, 0.45], [0.2, 0.2, 0.55]],
                draws: 3,
                non_floor_draws: 0,
                floor_draws: 3,
                has_hidden: false,
                has_floor: true,
                has_depth_bundle: true,
                has_non_floor_bundle: false,
                has_floor_bundle: true,
            },
        ];
        let window_bounds = [[-0.5, -0.5, 0.15], [6.0, 0.5, 0.85]];
        let non_floor = plan_depth_chunks(Some(&window_bounds), &chunks, &id, DepthSubset::NonFloor);
        assert_eq!(non_floor.culled_chunks, 1, "off-screen chunk stays culled when floor models exist");
        assert!(non_floor.direct.is_empty(), "all visible chunks stay bundled without direct fallback");
        assert_eq!(
            non_floor.bundled,
            vec![
                (1, DepthBundleKind::NonFloor, 4),
                (0, DepthBundleKind::All, 5),
            ],
            "closer mixed chunk executes its non-floor bundle first, then farther non-floor chunk reuses full bundle"
        );

        let floor = plan_depth_chunks(Some(&window_bounds), &chunks, &id, DepthSubset::Floor);
        assert_eq!(floor.culled_chunks, 1);
        assert!(floor.direct.is_empty());
        assert_eq!(
            floor.bundled,
            vec![
                (1, DepthBundleKind::Floor, 2),
                (3, DepthBundleKind::Floor, 3),
            ],
            "floor pass executes only visible chunks with floor models in front-to-back order"
        );

        // Whole-window cull rejects all chunks immediately.
        let off_window = [[10.0, 0.0, 0.2], [12.0, 1.0, 0.8]];
        let rejected = plan_depth_chunks(Some(&off_window), &chunks, &id, DepthSubset::NonFloor);
        assert!(rejected.bundled.is_empty() && rejected.direct.is_empty());
        assert_eq!(rejected.culled_chunks, chunks.len());
    }

    #[test]
    fn hidden_roof_filtering_preserves_culling_and_bundles_for_visible_non_roof_chunks() {
        let id = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let window_bounds = [[-0.8, -0.5, 0.1], [8.0, 0.5, 0.9]];
        let colour_chunks = vec![
            ([[-0.6, -0.4, 0.2], [-0.2, 0.4, 0.3]], 8usize, false),
            ([[-0.1, -0.4, 0.6], [0.2, 0.4, 0.7]], 5usize, true),  // visible hidden-roof chunk
            ([[0.3, -0.4, 0.4], [0.7, 0.4, 0.5]], 12usize, false),
            ([[5.0, -0.4, 0.3], [7.0, 0.4, 0.5]], 9usize, true),  // off-screen hidden-roof chunk
        ];
        let colour = plan_colour_chunks(Some(&window_bounds), &colour_chunks, &id);
        assert_eq!(colour.culled_chunks, 1, "off-screen roof chunk is culled instead of drawing directly");
        assert_eq!(colour.bundled, vec![(0, 8), (2, 12)], "visible non-roof chunks remain bundled");
        assert_eq!(colour.direct, vec![1], "only the visible chunk containing a hidden roof falls back to direct");

        let depth_chunks = vec![
            DepthChunkMeta {
                bounds: colour_chunks[0].0,
                draws: 8,
                non_floor_draws: 8,
                floor_draws: 0,
                has_hidden: false,
                has_floor: false,
                has_depth_bundle: true,
                has_non_floor_bundle: false,
                has_floor_bundle: false,
            },
            DepthChunkMeta {
                bounds: colour_chunks[1].0,
                draws: 5,
                non_floor_draws: 4,
                floor_draws: 1,
                has_hidden: true,
                has_floor: true,
                has_depth_bundle: true,
                has_non_floor_bundle: true,
                has_floor_bundle: true,
            },
            DepthChunkMeta {
                bounds: colour_chunks[2].0,
                draws: 12,
                non_floor_draws: 10,
                floor_draws: 2,
                has_hidden: false,
                has_floor: true,
                has_depth_bundle: true,
                has_non_floor_bundle: true,
                has_floor_bundle: true,
            },
            DepthChunkMeta {
                bounds: colour_chunks[3].0,
                draws: 9,
                non_floor_draws: 9,
                floor_draws: 0,
                has_hidden: true,
                has_floor: false,
                has_depth_bundle: true,
                has_non_floor_bundle: false,
                has_floor_bundle: false,
            },
        ];
        let depth = plan_depth_chunks(Some(&window_bounds), &depth_chunks, &id, DepthSubset::NonFloor);
        assert_eq!(depth.culled_chunks, 1);
        assert_eq!(
            depth.bundled,
            vec![
                (2, DepthBundleKind::NonFloor, 10),
                (0, DepthBundleKind::All, 8),
            ],
            "visible non-roof chunks keep using depth bundles in front-to-back order"
        );
        assert_eq!(depth.direct, vec![1], "only the visible hidden-roof chunk uses direct culled depth draws");
    }

    #[test]
    fn standard_pipeline_cache_key_discriminates_variants_and_release_is_idempotent() {
        let fmts = [wgpu::TextureFormat::Rgba16Float, wgpu::TextureFormat::Rg16Float];
        let depth = wgpu::TextureFormat::Depth32Float;
        let key = |vs: &str, ps: &str, passthrough: bool, prez: bool| StandardPipelineKey {
            vertex_sha256: vs.into(),
            fragment_sha256: ps.into(),
            vertex_entry: "main".into(),
            fragment_entry: "main".into(),
            vulkan_passthrough: passthrough,
            prez,
            prez_group0: true,
            opaque_formats: fmts,
            depth_format: depth,
            shader_unchecked: false,
        };
        let a = key("vs1", "ps1", false, true);
        assert_eq!(a, key("vs1", "ps1", false, true));
        assert_ne!(a, key("vs2", "ps1", false, true));
        assert_ne!(a, key("vs1", "ps2", false, true));
        assert_ne!(a, key("vs1", "ps1", true, true));
        assert_ne!(a, key("vs1", "ps1", false, false));
        assert_eq!(release_pipeline_cache(), 0);
        assert_eq!(release_pipeline_cache(), 0);
        let _ = pipeline_cache_stats();
    }

    #[test]
    fn standard_frame_bank_cache_dedups_and_invalidates() {
        let make_src = |seed: u8, flags: u32| -> Arc<[u8]> {
            let mut b = vec![0u8; BANK_BYTES];
            for (i, r) in FRAME_ROOTS.iter().enumerate() {
                b[r * 1536..r * 1536 + 16].fill(seed.wrapping_add(i as u8));
            }
            b[FLAGS_AT..FLAGS_AT + 4].copy_from_slice(&flags.to_le_bytes());
            Arc::from(b)
        };
        let s1 = make_src(1, 2);
        let s1_clone = make_src(1, 2);
        let mut s1_root0_diff = s1.to_vec();
        s1_root0_diff[0..64].fill(0xaa);
        let s1_root0_diff: Arc<[u8]> = Arc::from(s1_root0_diff);
        let s2_root_diff = make_src(2, 2);
        let s3_flags_diff = make_src(1, 18);

        let mut cache = StandardFrameBankCache::default();
        let mut builds = 0usize;
        let run = |cache: &mut StandardFrameBankCache, variant: u64, src: &Arc<[u8]>, tag: u8, builds: &mut usize| -> FrameRootBytes {
            let h = frame_roots_hash(src);
            *cache
                .get_or_build(variant, h, src, || {
                    *builds += 1;
                    let mut out = src.to_vec();
                    out[3 * 1536] = tag;
                    out[24 * 1536] = variant as u8;
                    Ok(out)
                })
                .unwrap()
        };

        let a = run(&mut cache, 1, &s1, 10, &mut builds);
        assert_eq!(builds, 1);
        assert_eq!(run(&mut cache, 1, &s1_clone, 99, &mut builds), a);
        assert_eq!(builds, 1, "identical source FRAME_ROOTS and variant hits cache");
        assert_eq!(run(&mut cache, 1, &s1_root0_diff, 99, &mut builds), a);
        assert_eq!(builds, 1, "root0-only difference still hits cache");
        let b = run(&mut cache, 2, &s1, 20, &mut builds);
        assert_eq!(builds, 2, "variant change misses cache");
        assert_ne!(b, a);
        let _ = run(&mut cache, 1, &s2_root_diff, 30, &mut builds);
        assert_eq!(builds, 3, "FRAME_ROOTS source byte change misses cache");
        let _ = run(&mut cache, 1, &s3_flags_diff, 40, &mut builds);
        assert_eq!(builds, 4, "FLAGS_AT change misses cache");
        cache.clear();
        let c = run(&mut cache, 1, &s1, 50, &mut builds);
        assert_eq!(builds, 5, "clear invalidates for next frame");
        assert_eq!(c[0][0], 50);
    }

    #[test]
    fn diff_frame_root_writes_emits_only_changed_roots_and_coalesces_14_15() {
        let mut base: FrameRootBytes = [[0u8; 1536]; 5];
        for (i, r) in base.iter_mut().enumerate() {
            r.fill((i + 1) as u8);
        }
        let collect = |group: usize, prev: Option<&FrameRootBytes>, next: &FrameRootBytes| -> Vec<(u64, usize)> {
            let mut spans = Vec::new();
            diff_frame_root_writes(group, prev, next, |off, bytes| spans.push((off, bytes.len())));
            spans
        };
        assert_eq!(
            collect(0, None, &base),
            vec![(3 * 1536, 1536), (14 * 1536, 3072), (17 * 1536, 1536), (24 * 1536, 1536)],
            "initial frame uploads all five FRAME_ROOTS with 14+15 coalesced"
        );
        assert!(collect(0, Some(&base), &base).is_empty(), "unchanged frame uploads zero bytes");
        let mut next = base;
        next[4][44] = 99;
        assert_eq!(
            collect(2, Some(&base), &next),
            vec![(2 * BANK_BYTES as u64 + 24 * 1536, 1536)],
            "only root 24 changes uploads 1536 bytes at group offset"
        );
        next[1][0] = 77;
        assert_eq!(
            collect(1, Some(&base), &next),
            vec![(BANK_BYTES as u64 + 14 * 1536, 1536), (BANK_BYTES as u64 + 24 * 1536, 1536)],
        );
        next[2][0] = 88;
        assert_eq!(
            collect(1, Some(&base), &next),
            vec![(BANK_BYTES as u64 + 14 * 1536, 3072), (BANK_BYTES as u64 + 24 * 1536, 1536)],
        );
    }
}
