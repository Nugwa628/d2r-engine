//! GPU side of map particles 887 on the traversal's raw wgpu device.
//! Draw state, bindings, blend and resolve follow recorded_particles_gpu /
//! scene_particles647; product helpers are copied VERBATIM (marked).
use super::*;
pub use super::weighted::*;
use crate::iridia_pipeline::create_shader_module;
use d2r_shader_iridia::{
    resource_contract::{BindingManifestEntry, BufferView, CallerContract, RegisterClass, ResourceContract, ResourceContractKind as K, RESOURCE_REVISION},
    PreparedGraphics, SourceIdentity, SourceShader, Stage,
};
use std::num::NonZeroU64;
use wgpu::util::DeviceExt;

/// VERBATIM product `vertex_attributes`.
pub fn vertex_attributes(billboard: bool) -> Vec<wgpu::VertexAttribute> {
    let rows = if billboard {
        vec![(0, wgpu::VertexFormat::Float32x4), (44, wgpu::VertexFormat::Float32x2), (52, wgpu::VertexFormat::Float32x2), (28, wgpu::VertexFormat::Float32x4), (28, wgpu::VertexFormat::Float32x4)]
    } else {
        vec![(0, wgpu::VertexFormat::Float32x4), (16, wgpu::VertexFormat::Float32x3), (28, wgpu::VertexFormat::Float32x4), (44, wgpu::VertexFormat::Float32x2)]
    };
    rows.into_iter().enumerate().map(|(location, (offset, format))| wgpu::VertexAttribute { format, offset, shader_location: location as u32 }).collect()
}
/// Native painted mesh input layout (ATTR0 position, ATTR1 normal, ATTR2 tangent,
/// ATTR3 colour at VFX76 60, ATTR4 uv at 44; 875 reader of the painted skull meshes).
pub fn vertex_attributes_painted() -> Vec<wgpu::VertexAttribute> {
    [(0, wgpu::VertexFormat::Float32x4), (16, wgpu::VertexFormat::Float32x3), (28, wgpu::VertexFormat::Float32x4), (60, wgpu::VertexFormat::Float32x4), (44, wgpu::VertexFormat::Float32x2)]
        .into_iter()
        .enumerate()
        .map(|(location, (offset, format))| wgpu::VertexAttribute { format, offset, shader_location: location as u32 })
        .collect()
}
/// Input layout of a prepared pair (painted skull meshes; every other pair unchanged 887c).
pub fn pair_attributes(p: &ShaderPair) -> Vec<wgpu::VertexAttribute> {
    if p.painted { vertex_attributes_painted() } else { vertex_attributes_with_lighting(p.billboard, p.lit) }
}
/// VERBATIM product `layout_entry`.
pub fn layout_entry(r: &BindingManifestEntry, stage: wgpu::ShaderStages) -> Result<wgpu::BindGroupLayoutEntry> {
    let ty = match &r.resource {
        K::ConstantBuffer { bound_bytes } => wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: NonZeroU64::new(*bound_bytes as u64) },
        K::RawBuffer { view } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: NonZeroU64::new({
                let r = view.range().map_err(bad)?;
                r.end - r.start
            }),
        },
        K::Texture { dimension, arrayed: false, multisampled: false, sample } if dimension == "d2" && sample == "float" => wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        K::Sampler { comparison: false } => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        _ => return Err(bad(format!("unsupported actual particle binding {:?}", r.resource))),
    };
    Ok(wgpu::BindGroupLayoutEntry { binding: r.binding, visibility: stage, ty, count: None })
}
/// 887c: input layout of the original lit billboard VS (POPCORN_LIGHTING=1): its signature adds ATTR1.xyz and
/// ATTR2.xyzw, which take the VFX76 normal (16) and tangent (28) in the VfxVertex field order
/// (d2r_particles::packing::VfxVertex: position, normal, tangent, uv, uv2, color); ATTR5/6 are declared, unread.
pub fn vertex_attributes_with_lighting(billboard: bool, lit: bool) -> Vec<wgpu::VertexAttribute> {
    if !(billboard && lit) {
        return vertex_attributes(billboard);
    }
    [(0, wgpu::VertexFormat::Float32x4), (16, wgpu::VertexFormat::Float32x3), (28, wgpu::VertexFormat::Float32x4), (44, wgpu::VertexFormat::Float32x2), (52, wgpu::VertexFormat::Float32x2), (60, wgpu::VertexFormat::Float32x4), (60, wgpu::VertexFormat::Float32x4)]
        .into_iter()
        .enumerate()
        .map(|(location, (offset, format))| wgpu::VertexAttribute { format, offset, shader_location: location as u32 })
        .collect()
}
/// 887c: `layout_entry` plus the lit PS resources (light grid t4/t5/t8 as read-only storage, t34 cube, t45..t48 3D),
/// same mapping as the map_foliage_gpu precedent.
pub fn layout_entry_with_lighting(r: &BindingManifestEntry, stage: wgpu::ShaderStages) -> Result<wgpu::BindGroupLayoutEntry> {
    let ty = match &r.resource {
        K::StructuredBuffer { .. } | K::TypedBuffer { .. } => wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
        K::Texture { dimension, arrayed: false, multisampled: false, sample } if sample == "float" && (dimension == "cube" || dimension == "d3") => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: if dimension == "cube" { wgpu::TextureViewDimension::Cube } else { wgpu::TextureViewDimension::D3 },
            multisampled: false,
        },
        _ => return layout_entry(r, stage),
    };
    Ok(wgpu::BindGroupLayoutEntry { binding: r.binding, visibility: stage, ty, count: None })
}
/// 887c: t8 capacity of the lit particle light grid (float4 elements).
pub const T8_ELEMENTS: u64 = 1024;
const _: () = assert!(T8_ELEMENTS * 16 <= crate::map_lights::T8_ALLOC_BYTES);
/// 887c: shared per-frame lit environment buffer: PS CB0 @0, PS CB1 @256, PS CB10 @512 (1536).
pub const LIT_ENV_BYTES: u64 = 2048;
fn lit_env_offset(r: u32) -> Option<u64> {
    match r {
        0 => Some(0),
        1 => Some(256),
        10 => Some(512),
        _ => None,
    }
}
/// VERBATIM product scene_particles647 `cb_offset`.
fn cb_offset(stage: usize, r: u32) -> Result<u64> {
    Ok(match (stage, r) {
        (0, 3) => 0,
        (0, 4) => 512,
        (0, 10) => 1024,
        (1, 3) => 2560,
        (1, 4) => 1280,
        (1, 10) => 1536,
        _ => return Err(bad("actual original native CB page unmatched")),
    })
}
// Original vs_popcorn_mesh_v variants 8 and 12 (COLORS=0/1, FRESNEL=0), with VertexDisplacement sampled at t13.
const DISPLACEMENT_T13_VS: &str = "74e22ffa65eaa03f2bd8e87502e3bc57ac28051a00e9012cb65a08011e1e0765";
const COLOR_DISPLACEMENT_T13_VS: &str = "931d7ae5b372b54815ce49aa34066f3559d15b914ea7f170a079203aa56576f9";
// Original Blessed Hammer transparent mesh variants 40 and 44 (COLORS=0/1, FRESNEL=1), with the same authored resource slot.
const HAMMER_DISPLACEMENT_T13_VS: &str = "70e3afe4029a0b19a9d20549ce427277bec48b492beec91cc095417c38e1db95";
const HAMMER_COLOR_DISPLACEMENT_T13_VS: &str = "beed093f3251f1b617f98caafa35ea6b1c41c63ee94d5897354d046bc6f49dbc";
// Variants 24 and 28 (VERTEX_ALPHA=1, COLORS=0/1, FRESNEL=0): the same declarations as 8 and 12 plus the vertex
// colour input (Default_Mesh models that declare DiffuseColor0, e.g. the Sand Maggot burrow dirt piles).
const ALPHA_DISPLACEMENT_T13_VS: &str = "37c0a46a4241c3223b4ac39be10dcd13faec613a17dd83b878bddb069aa9f34a";
const ALPHA_COLOR_DISPLACEMENT_T13_VS: &str = "4a95797c5a4086142aa6f32985611108d1825accb6edc311ef76c2ca1dfc70cd";

fn displacement_t13_vs(sha: &str) -> bool {
    matches!(
        sha,
        DISPLACEMENT_T13_VS
            | COLOR_DISPLACEMENT_T13_VS
            | HAMMER_DISPLACEMENT_T13_VS
            | HAMMER_COLOR_DISPLACEMENT_T13_VS
            | ALPHA_DISPLACEMENT_T13_VS
            | ALPHA_COLOR_DISPLACEMENT_T13_VS
    )
}

/// Original particle caller contract from scene_environment `caller`.
pub fn shader_caller(source: &SourceShader) -> Result<CallerContract> {
    let report = d2r_shader_iridia::inspect_source(source).map_err(bad)?;
    let vertex = source.identity().stage == Stage::Vertex;
    let displacement_t13 = vertex && displacement_t13_vs(&source.identity().dxbc_sha256);
    let rows = report.interface["resources"].as_array().ok_or_else(|| bad("actual original declarations"))?;
    // 887c: the original POPCORN_LIGHTING PS declares CB1 (directional light records).
    let lit = !vertex && rows.iter().any(|row| row["provenance"]["d3d"]["class"] == "constant_buffer" && row["provenance"]["d3d"]["register"] == 1);
    let view = |n: u64, stride: u64| BufferView { source_first_element: 0, source_num_elements: n, source_stride_bytes: stride, source_resource_bytes: n * stride };
    let mut resources = Vec::new();
    for row in rows {
        let d = &row["provenance"]["d3d"];
        let r = d["register"].as_u64().ok_or_else(|| bad("source register"))? as u32;
        let space = d["space"].as_u64().ok_or_else(|| bad("space"))? as u32;
        let (class, binding, resource) = match d["class"].as_str() {
            Some("constant_buffer") => {
                let lit_cb = lit && [0, 1].contains(&r);
                need([3, 4, 10].contains(&r) || lit_cb, "undeclared native CB constructor")?;
                (RegisterClass::ConstantBuffer, r, K::ConstantBuffer { bound_bytes: if lit_cb { 256 } else if lit && r == 10 { 1536 } else if !vertex && r == 10 { 1024 } else if r == 10 { 256 } else if vertex { 512 } else { 256 } })
            }
            // 887c lit PS: light grid (t4 count words, t5 offsets, t8 float4 records; 886 map_lights packing).
            Some("shader_resource") if lit && r == 4 => (RegisterClass::ShaderResource, 36, K::StructuredBuffer { stride_bytes: 4, view: view(crate::map_lights::TILE_COUNT as u64, 4) }), // One count word per tile
            Some("shader_resource") if lit && r == 5 => (RegisterClass::ShaderResource, 37, K::StructuredBuffer { stride_bytes: 1024, view: view(crate::map_lights::TILE_COUNT as u64, 1024) }), // One row per tile
            Some("shader_resource") if lit && r == 8 => (RegisterClass::ShaderResource, 40, K::TypedBuffer { format: "R32G32B32A32_FLOAT".into(), view: view(T8_ELEMENTS, 16) }),
            // t34 environment cube, t37 2D (terrain image walk identities), t45..t48 light volumes.
            Some("shader_resource") if lit && (r == 34 || r == 37 || (45..=48).contains(&r)) => (
                RegisterClass::ShaderResource,
                46 + r, // 80, 83, 91..94: free group-1 bindings below the 128 target limit
                K::Texture { dimension: if r == 34 { "cube" } else if r == 37 { "d2" } else { "d3" }.into(), arrayed: false, multisampled: false, sample: "float".into() },
            ),
            Some("sampler") if lit && r == 4 => (RegisterClass::Sampler, 64 + r, K::Sampler { comparison: false }),
            Some("shader_resource") if vertex && r == 4 => {
                need(row["kind"] == serde_json::json!({"buffer":"raw"}) && row["count"] == 1, "actual raw t4 declaration retained even without RDEF")?;
                (RegisterClass::ShaderResource, 32 + r, K::RawBuffer { view: BufferView { source_first_element: 0, source_num_elements: 128, source_stride_bytes: 4, source_resource_bytes: 512 } })
            }
            Some("shader_resource") if (!vertex && ((10..20).contains(&r) || (lit && r == 20) || r == 38)) || (vertex && r == 18) || (displacement_t13 && r == 13) => (RegisterClass::ShaderResource, if r == 38 { 76 } else { 32 + r }, K::Texture { dimension: "d2".into(), arrayed: false, multisampled: false, sample: "float".into() }),
            Some("sampler") if (!vertex && [0, 1, 3, 5, 6, 7, 8, 9, 10].contains(&r)) || (vertex && r == 0) => (RegisterClass::Sampler, 64 + r, K::Sampler { comparison: false }),
            _ => return Err(bad(format!("unsupported actual source binding stage={:?} class={} register={r}", source.identity().stage, d["class"]))),
        };
        resources.push(ResourceContract { class, register: r, space, count: 1, group: if vertex { 0 } else { 1 }, binding, resource });
    }
    Ok(CallerContract { revision: RESOURCE_REVISION.into(), resources })
}

/// One unique original pair of the placed set.
#[derive(Clone)]
pub struct ShaderPair {
    pub vs: SourceShader,
    pub ps: SourceShader,
    pub prepared: Arc<PreparedGraphics>,
    pub pass: ParticlePass,
    pub billboard: bool,
    /// 887c: original POPCORN_LIGHTING pair (PS declares CB1).
    pub lit: bool,
    /// Painted mesh record (vertex-colors.d12): five-attribute layout, colour at 60.
    pub painted: bool,
    /// prep B12 (scene item 1b): `prepared.validate_artifact()` made with the translation (on
    /// its thread); `None` = not made yet (`prepare_at` validates).
    pub validated: Option<std::result::Result<(), String>>,
}

type PreparedPairs = (Vec<ShaderPair>, BTreeMap<(String, usize), usize>, serde_json::Value);

/// Immutable original shader translations for one preview catalogue. Build on the
/// asset loader thread, then use the same data for each depth target or extent.
pub struct PreviewSources {
    catalogue: Arc<Catalogue>,
    pairs: PreparedPairs,
}

impl PreviewSources {
    pub fn prepare(repo: &Path, catalogue: Arc<Catalogue>) -> Result<Self> {
        let pairs = prepare_pairs_scoped(&catalogue, repo, false)?;
        Ok(Self { catalogue, pairs })
    }

    pub fn catalogue(&self) -> &Arc<Catalogue> {
        &self.catalogue
    }
}
/// A record's DXBC container, read and hashed once for both stages. The identity values
/// (path label, resource SHA-256 and extent) are exactly those `extract_original` received before.
struct ShaderContainer {
    rel: String,
    bytes: Arc<[u8]>,
    sha256: String,
}

#[cfg(test)]
fn shader_source(repo: &Path, rec: &ParticleRecord, stage: Stage) -> Result<SourceShader> {
    shader_slice(&load_shader_container(repo, rec)?, rec, stage)
}

/// Both stages of a record from one container read and one resource hash (was two reads, two resource hashes
/// and two more inside `extract_original`).
fn shader_sources(repo: &Path, rec: &ParticleRecord) -> (Result<SourceShader>, Result<SourceShader>) {
    match load_shader_container(repo, rec) {
        Ok(c) => (shader_slice(&c, rec, Stage::Vertex), shader_slice(&c, rec, Stage::Fragment)),
        Err(e) => {
            let e = e.to_string();
            (Err(crate::Error::Invalid(e.clone())), Err(crate::Error::Invalid(e)))
        }
    }
}

/// The identity is made from these very bytes, so `extract_original`'s second resource
/// hash could never differ; the slice is authenticated against its DXBC digest by `from_authenticated_slice`.
fn shader_slice(c: &ShaderContainer, rec: &ParticleRecord, stage: Stage) -> Result<SourceShader> {
    let (offset, n, sha) = if stage == Stage::Vertex { rec.vs.clone() } else { rec.ps.clone() };
    let id = SourceIdentity { path: c.rel.clone(), resource_sha256: c.sha256.clone(), resource_bytes: c.bytes.len() as u64, offset: offset as u64, byte_count: n as u64, dxbc_sha256: sha, stage };
    id.validate().map_err(bad)?;
    let slice = offset.checked_add(n).and_then(|end| c.bytes.get(offset..end)).ok_or_else(|| bad("slice extent"))?;
    SourceShader::from_authenticated_slice(id, Arc::from(slice)).map_err(bad)
}

fn load_shader_container(repo: &Path, rec: &ParticleRecord) -> Result<ShaderContainer> {
    let bytes: Arc<[u8]> = match &rec.container_bytes {
        Some(b) => b.clone(),
        None => super::pack::read_file(&rec.container)?.into(),
    };
    let rel = match rec.container.strip_prefix(repo) {
        Ok(r) => r.to_string_lossy().replace('\\', "/"),
        Err(_) => {
            let parts: Vec<String> = rec.container.components().filter_map(|c| match c {
                std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            }).collect();
            let from = parts.iter().rposition(|s| s.eq_ignore_ascii_case("prepared")).unwrap_or(parts.len().saturating_sub(4));
            format!("prepared/{}", parts[(from + 1).min(parts.len())..].join("/"))
        }
    };
    let sha256 = hash(&bytes);
    Ok(ShaderContainer { rel, bytes, sha256 })
}
/// castbg: the catalogue order of the pair numbering (profiles `map-particles/pair<index>`, and
/// with them the pair cache keys): the effects of other entries first, then those of the cast entry
/// [`super::cast::ENTRY`], each by key. A start whose cast effects arrive after the first frame
/// then numbers its pairs like a start with them, and the late pairs take the indices that follow, so
/// both starts hit the same pair cache entries.
fn pair_order(catalogue: &Catalogue) -> Vec<(&String, &Arc<ParticleEffect>)> {
    let cast = |e: &ParticleEffect| e.bundle.components().any(|c| c.as_os_str().to_string_lossy().starts_with(super::cast::ENTRY));
    let mut v: Vec<_> = catalogue.effects.iter().filter(|(_, e)| !cast(e)).collect();
    v.extend(catalogue.effects.iter().filter(|(_, e)| cast(e)));
    v
}
/// The draw pass of a record (sorccold: a Default-mesh record is opaque).
/// Town portal appearance: material mode (word 1) 4 = `Transparency.Type` 4, which the source draws as an
/// opaque depth-EQUAL main-pass material. Before 1204 only standard-mesh
/// records (sidecar) took the opaque pass; the town portal's `portalBack` sphere (Smoke_Mesh, Type 4) and the red
/// portal's went through the weighted pass and came out see-through. `D2R_PARTICLE_MODE4_OPAQUE=0` turns it off.
pub fn mode4_opaque_on() -> bool {
    std::env::var("D2R_PARTICLE_MODE4_OPAQUE").map_or(true, |v| v.trim() != "0")
}
/// A mode-4 record without the standard-mesh sidecar that the 1204 rule moves into the opaque pass.
fn mode4_moved(rec: &ParticleRecord) -> bool {
    !rec.files.contains_key(super::default_mesh::SIDECAR) && u32::from_le_bytes(rec.material[4..8].try_into().unwrap()) == 4 && mode4_opaque_on()
}
/// The pair key of a record. The original (VS, PS) digests, with an opaque-pass tag on the PS digest for a
/// record [`mode4_moved`] moves: the town portal's mode-4 sphere shares its shader pair with mode-3 records, and
/// one pair has one pipeline state, so the moved record gets a pair of its own (same shaders, opaque state).
pub(super) fn pair_key(rec: &ParticleRecord) -> (String, String) {
    if mode4_moved(rec) { (rec.vs.2.clone(), format!("{}#opaque", rec.ps.2)) } else { (rec.vs.2.clone(), rec.ps.2.clone()) }
}
fn particle_pass(rec: &ParticleRecord) -> ParticlePass {
    if super::default_mesh::opaque(rec.files.contains_key(super::default_mesh::SIDECAR), &rec.material) || mode4_moved(rec) {
        ParticlePass::Opaque // sorccold HOOK; tp HOOK
    } else if rec.additive {
        ParticlePass::Additive
    } else {
        ParticlePass::Weighted
    }
}
/// Every unique (VS, PS) pair of the catalogue through the scene's controlled
/// preparation (`prepare_original_particles`). In-process, like 878 Terrain53;
/// no SDK/HAL runtime qualification is claimed.
pub fn prepare_pairs(catalogue: &Catalogue, repo: &Path) -> Result<(Vec<ShaderPair>, BTreeMap<(String, usize), usize>, serde_json::Value)> {
    prepare_pairs_scoped(catalogue, repo, true)
}

/// Optional per-catalogue wall times. No shader identities or paths are logged.
#[derive(Default)]
struct PairRetryTiming {
    reused: usize,
    missing_opaque: (usize, u128),
    missing_other: (usize, u128),
    shifted: (usize, u128),
}

impl PairRetryTiming {
    fn retry(&mut self, had_entry: bool, key: &str, micros: u128) {
        let bucket = if had_entry {
            &mut self.shifted
        } else if key.ends_with("#opaque") {
            &mut self.missing_opaque
        } else {
            &mut self.missing_other
        };
        bucket.0 += 1;
        bucket.1 += micros;
    }
}

fn prepare_pairs_scoped(catalogue: &Catalogue, repo: &Path, gameplay: bool) -> Result<(Vec<ShaderPair>, BTreeMap<(String, usize), usize>, serde_json::Value)> {
    // prep B12 (start-up time): every unique pair is translated first, in parallel, with the
    // profile name the serial order below gives it when no earlier pair is refused; the serial pass
    // then assembles pairs, rows and errors exactly as before (a pair whose profile index moved
    // because an earlier pair was refused is translated again there, serially).
    // prep P2: translations a start thread made ahead for this same catalogue are taken over.
    let mut timing = (gameplay && std::env::var("D2R_PAIR_RETRY_TIMING").as_deref() == Ok("1"))
        .then(|| (std::time::Instant::now(), PairRetryTiming::default()));
    let early = if gameplay { take_early_pairs(catalogue) } else { None };
    let inherited = early.is_some();
    let mut early = early.unwrap_or_else(|| translate_pairs_parallel(catalogue, repo));
    let available = early.len();
    let acquisition_us = timing.as_ref().map_or(0, |(start, _)| start.elapsed().as_micros());
    let mut pairs: Vec<ShaderPair> = Vec::new();
    let mut by_sha = BTreeMap::<(String, String), usize>::new();
    // 904: refused pairs of the dynamic orbs (record withheld, reported); map effects keep the hard error.
    let mut refused = BTreeMap::<(String, String), String>::new();
    let mut of_record = BTreeMap::new();
    let mut rows = Vec::new();
    for (key, effect) in pair_order(catalogue) {
        if d2r_assets::stop::requested() {
            return Err(bad(d2r_assets::stop::STOPPED)); // start
        }
        for (r, rec) in effect.records.iter().enumerate() {
            let pass = particle_pass(rec);
            let sha = pair_key(rec);
            let orb = super::experience_orbs::ORB_BUNDLES.iter().any(|(k, _)| k == key) || super::diablo::DIABLO_BUNDLES.iter().any(|(k, _)| k == key) || super::skull::is_skull(key);
            if let Some(e) = refused.get(&sha) {
                rows.push(serde_json::json!({"withheld":true,"effect":key,"record":r,"part":rec.part,"VS":sha.0,"PS":sha.1,"error":e}));
                continue;
            }
            let index = if let Some(i) = by_sha.get(&sha) {
                need(pairs[*i].pass == pass && pairs[*i].billboard == rec.billboard() && pairs[*i].painted == rec.files.contains_key("vertex-colors.d12"), "one source material state and one vertex input layout for each original shader pair")?;
                *i
            } else {
                let t = match early.remove(&sha) {
                    Some(t) if t.index == pairs.len() => {
                        if let Some((_, stats)) = &mut timing {
                            stats.reused += 1;
                        }
                        t
                    }
                    previous => {
                        let had_entry = previous.is_some();
                        let start = timing.as_ref().map(|_| std::time::Instant::now());
                        let translated = translate_pair(repo, rec, pairs.len(), super::pair_cache::current().as_deref());
                        if let (Some((_, stats)), Some(start)) = (&mut timing, start) {
                            stats.retry(had_entry, &sha.1, start.elapsed().as_micros());
                        }
                        translated
                    }
                };
                let (vs, ps) = (t.vs?, t.ps?);
                let ms = t.ms;
                // A dynamic-effect pair whose source inspection fails is withheld (reported) like a refused pair.
                let (_cv, cp) = match t.callers.expect("callers follow valid sources") {
                    (Ok(cv), Ok(cp)) => (cv, cp),
                    (Err(e), _) | (_, Err(e)) if orb => {
                        let e = format!("original pair {}/{} source inspection gap: {e}", &sha.0[..12], &sha.1[..12]);
                        rows.push(serde_json::json!({"withheld":true,"effect":key,"record":r,"part":rec.part,"VS":sha.0,"PS":sha.1,"error":e}));
                        refused.insert(sha, e);
                        continue;
                    }
                    (Err(e), _) | (_, Err(e)) => return Err(e),
                };
                let prepared = match t.prepared.expect("preparation follows valid callers") {
                    Ok(p) => p,
                    Err(e) if orb => {
                        let e = format!("original pair {}/{} controlled-stage gap: {e}", &sha.0[..12], &sha.1[..12]);
                        rows.push(serde_json::json!({"withheld":true,"effect":key,"record":r,"part":rec.part,"VS":sha.0,"PS":sha.1,"error":e}));
                        refused.insert(sha, e);
                        continue;
                    }
                    Err(e) => return Err(bad(format!("original pair {}/{} controlled-stage gap: {e}", &sha.0[..12], &sha.1[..12]))),
                };
                rows.push(serde_json::json!({"pair":pairs.len(),"VS":sha.0,"PS":sha.1,"pass":format!("{pass:?}"),"billboard":rec.billboard(),
                    "VS_payload":prepared.vertex.identity().payload_bytes_sha256,"PS_payload":prepared.fragment.identity().payload_bytes_sha256,"preparation_ms":ms})); // The stored digest (validate_artifact proves it equals payload().bytes_sha256() at store time), not a hash per start
                let lit = cp.resources.iter().any(|r| r.class == RegisterClass::ConstantBuffer && r.register == 1);
                pairs.push(ShaderPair { vs, ps, prepared, pass, billboard: rec.billboard(), lit, painted: rec.files.contains_key("vertex-colors.d12"), validated: t.validated });
                by_sha.insert(sha, pairs.len() - 1);
                pairs.len() - 1
            };
            of_record.insert((key.clone(), r), index);
        }
    }
    if let Some((start, stats)) = timing {
        println!(
            "particle pair timing inherited={inherited} available={available} unused={} accepted={} refused={} reused={} acquisition_us={acquisition_us} missing_opaque_n={} missing_opaque_us={} missing_other_n={} missing_other_us={} shifted_n={} shifted_us={} scope_us={}",
            early.len(), pairs.len(), refused.len(), stats.reused, stats.missing_opaque.0, stats.missing_opaque.1,
            stats.missing_other.0, stats.missing_other.1, stats.shifted.0, stats.shifted.1, start.elapsed().as_micros()
        );
    }
    Ok((pairs, of_record, serde_json::json!({"pairs":rows,"SDK_or_runtime_qualification":false,"preparation":"prepare_controlled_graphics + caller contract, in-process"})))
}

/// One pair's sources, caller contracts and controlled preparation (profile
/// `map-particles/pair<index>`). Each later step runs only when the earlier one succeeded.
pub(super) struct TranslatedPair {
    index: usize,
    vs: Result<SourceShader>,
    ps: Result<SourceShader>,
    callers: Option<(Result<CallerContract>, Result<CallerContract>)>,
    prepared: Option<std::result::Result<Arc<d2r_shader_iridia::PreparedGraphics>, String>>,
    /// prep B12 (1b): `validate_artifact` of a prepared pair (outside `ms`).
    validated: Option<std::result::Result<(), String>>,
    /// Caller inspection + preparation (the receipt's `preparation_ms`).
    ms: f64,
}

impl TranslatedPair {
    /// prep prefetch: the profile index this pair was translated with.
    pub(super) fn index(&self) -> usize {
        self.index
    }
}

/// `cache`: the prep P4 pair cache directory (None = translate).
/// Summed per-pair laps in µs: sources, callers, cache load/prepare, validate.
pub(super) static LAPS: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];
fn record_pair_lap(i: usize, t: std::time::Instant) -> std::time::Instant {
    LAPS[i].fetch_add(t.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
    std::time::Instant::now()
}
pub(super) fn laps() -> String {
    let v = LAPS.each_ref().map(|a| a.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e3);
    format!("summed ms: sources {:.0}, callers {:.0}, cache load/prepare {:.0}, validate {:.0}", v[0], v[1], v[2], v[3])
}
pub(super) fn translate_pair(repo: &Path, rec: &ParticleRecord, index: usize, cache: Option<&Path>) -> TranslatedPair {
    translate_pair_as(repo, rec, index, format!("map-particles/pair{index}"), cache)
}
/// The profile of a pair first used after the start: by content, so the caches hold it whatever is cast first.
fn first_use_profile(rec: &ParticleRecord) -> String {
    format!("map-particles/use-{}-{}", &rec.vs.2[..16], &rec.ps.2[..16])
}
fn translate_pair_as(repo: &Path, rec: &ParticleRecord, index: usize, profile: String, cache: Option<&Path>) -> TranslatedPair {
    let lap_start = std::time::Instant::now();
    let mut keep_lookup = None;
    let (vs, ps) = shader_sources(repo, rec);
    let lap_start = record_pair_lap(0, lap_start);
    let mut t = TranslatedPair { index, vs, ps, callers: None, prepared: None, validated: None, ms: 0. };
    let (Ok(vs), Ok(ps)) = (&t.vs, &t.ps) else { return t };
    let started = std::time::Instant::now();
    let callers = (shader_caller(vs), shader_caller(ps));
    let lap_start = record_pair_lap(1, lap_start);
    if let (Ok(cv), Ok(cp)) = &callers {
        let draw = d2r_shader_iridia::stage_link::DrawContract { revision: d2r_shader_iridia::stage_link::DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 };
        let target = crate::background_iridia::background_target();
        let entry = super::pair_cache::entry(cache, &profile, vs, ps, cv, cp, &draw, &target);
        if pair_keep::particle_pairs_keep_on() && let Some(e) = &entry {
            keep_lookup = pair_keep::CpuPairLookup::from_authenticated(rec, cache, e.preparation_key());
            if let Some(prepared) = keep_lookup.as_ref().and_then(pair_keep::cpu_pair_get) {
                t.prepared = Some(Ok(prepared));
                t.validated = Some(Ok(()));
                t.callers = Some(callers);
                t.ms = started.elapsed().as_secs_f64() * 1e3;
                record_pair_lap(2, lap_start);
                return t;
            }
        }
        let cache = entry;
        t.prepared = Some(match cache.as_ref().and_then(|c| c.load(&profile, vs, ps)) {
            Some(p) => {
                t.validated = Some(Ok(()));
                Ok(Arc::new(p))
            }
            None => {
                let r = d2r_shader_iridia::prepare_controlled_graphics(&profile, vs, ps, cv, cp, &draw, &target, None).map_err(|e| e.to_string());
                if let (Some(c), Ok(p)) = (&cache, &r) {
                    c.store(p);
                }
                r.map(Arc::new)
            }
        });
    }
    let lap_start = record_pair_lap(2, lap_start);
    t.callers = Some(callers);
    t.ms = started.elapsed().as_secs_f64() * 1e3;
    if let (Some(Ok(p)), None) = (&t.prepared, &t.validated) {
        t.validated = Some(p.validate_artifact().map_err(|e| e.to_string()));
    }
    record_pair_lap(3, lap_start);
    if let Some(lookup) = keep_lookup
        && !d2r_assets::stop::requested()
        && matches!(t.validated, Some(Ok(())))
        && let Some(Ok(prepared)) = &t.prepared
    {
        pair_keep::cpu_pair_put(lookup, Arc::clone(prepared));
    }
    t
}

/// prep P2 (B12 start-up time): the pair translations of one catalogue, made ahead on a start
/// thread while the map builds (`translate_pairs_ahead`) and taken over by `prepare_pairs`
/// for that same catalogue only: the slot holds a `Weak` to it, accepted while it is alive and the
/// very same allocation (a dropped catalogue whose address is reused never matches). The CPU
/// copies are dropped when `prepare_pairs` has consumed them (no copy is kept after upload).
type EarlyPairs = (std::sync::Weak<Catalogue>, BTreeMap<(String, String), TranslatedPair>);
static EARLY_PAIRS: std::sync::Mutex<Option<EarlyPairs>> = std::sync::Mutex::new(None);

/// prep P2: translate every unique pair of `catalogue` now (in parallel) and keep the results
/// for the `prepare_pairs` call on the same catalogue.
/// When the first pair job of the process started.
static FIRST: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
pub fn translate_pairs_ahead(catalogue: &std::sync::Arc<Catalogue>, repo: &Path) {
    // Laps of the ahead work, part of the scene's "particle catalogue" start item.
    let t0 = std::time::Instant::now();
    let (mut pairs_n, mut pairs_s, mut images_n, mut images_s) = (0usize, 0f64, None, None);
    let (mut dhits, mut dmisses) = (0u64, 0u64);
    std::thread::scope(|s| {
        // prep B12 (scene item 1a): the record textures decoded meanwhile (D2R_IMAGES_AHEAD=0: in prepare_at, as before).
        let images = std::env::var("D2R_IMAGES_AHEAD").map_or(true, |v| v != "0").then(|| {
            s.spawn(|| {
                let t = std::time::Instant::now();
                let m = decode_textures_parallel(catalogue);
                let bcn = read_bcn_parallel(catalogue);
                (m, bcn, t.elapsed().as_secs_f64())
            })
        });
        let before_keep = pair_keep::cpu_pair_cache_stats();
        let done = translate_pairs_parallel(catalogue, repo);
        let after_keep = pair_keep::cpu_pair_cache_stats();
        dmisses = after_keep.0.saturating_sub(before_keep.0);
        dhits = after_keep.1.saturating_sub(before_keep.1);
        (pairs_n, pairs_s) = (done.len(), t0.elapsed().as_secs_f64());
        *EARLY_PAIRS.lock().unwrap_or_else(|p| p.into_inner()) = Some((std::sync::Arc::downgrade(catalogue), done));
        if let Some(Ok((images, bcn, s))) = images.map(|j| j.join().inspect_err(|_| crate::host_jobs::record_panic("cast image decode"))) {
            (images_n, images_s) = (Some(images.len() + bcn.len()), Some(s));
            *EARLY_IMAGES.lock().unwrap_or_else(|p| p.into_inner()) = Some((std::sync::Arc::downgrade(catalogue), images));
            *EARLY_BCN.lock().unwrap_or_else(|p| p.into_inner()) = Some((std::sync::Arc::downgrade(catalogue), bcn));
        }
    });
    println!(
        "906 particle catalogue ahead (catlap1177): {pairs_n} unique pairs in {pairs_s:.1} s, {} images decoded in {} beside them, both {:.1} s; pair cache (paircause): {}; pair_keep: {dhits} hits, {dmisses} misses",
        images_n.map_or("-".to_owned(), |n| n.to_string()),
        images_s.map_or("- (D2R_IMAGES_AHEAD=0)".to_owned(), |s| format!("{s:.1} s")),
        t0.elapsed().as_secs_f64(),
        format!("{}; {}; first pair job started {:.0} ms after the call", super::pair_cache::causes(), laps(), FIRST.get().map_or(-1.0, |t| t.duration_since(t0).as_secs_f64() * 1e3))
    );
}

/// prep B12 (scene item 1a) + loadperf build 58: PNG decodes of one catalogue's record textures
/// made ahead, keyed by path text (`OsString`, avoiding `Path::compare_components` overhead) and
/// content-hash-deduplicated (`by_hash`) so duplicate PNG bytes or images already resident in
/// `shared.images` are never decoded more than once.
#[derive(Default)]
struct AheadImages {
    by_path: std::collections::HashMap<std::ffi::OsString, (String, Option<(u32, u32)>)>,
    by_hash: std::collections::HashMap<String, TexturePixels>,
}
impl AheadImages {
    fn new() -> Self {
        Self::default()
    }
    fn len(&self) -> usize {
        self.by_path.len()
    }
    fn decoded_len(&self) -> usize {
        self.by_hash.len()
    }
    fn is_empty(&self) -> bool {
        self.by_path.is_empty()
    }
    fn clear(&mut self) {
        self.by_path.clear();
        self.by_hash.clear();
    }
    fn take(&mut self, path: &std::ffi::OsStr) -> Option<(String, Option<TexturePixels>, Option<(u32, u32)>)> {
        let (k, ext) = self.by_path.remove(path)?;
        let px = self.by_hash.remove(&k);
        Some((k, px, ext))
    }
    #[cfg(test)]
    fn get(&self, path: &std::ffi::OsStr) -> Option<(&String, &TexturePixels)> {
        let (k, _) = self.by_path.get(path)?;
        Some((k, self.by_hash.get(k)?))
    }
}
type EarlyImages = (std::sync::Weak<Catalogue>, AheadImages);
static EARLY_IMAGES: std::sync::Mutex<Option<EarlyImages>> = std::sync::Mutex::new(None);
type AheadBcn = std::collections::HashMap<(String, u8), crate::prepared::packaging::direct::ParsedBcn>;
type EarlyBcn = (std::sync::Weak<Catalogue>, AheadBcn);
static EARLY_BCN: std::sync::Mutex<Option<EarlyBcn>> = std::sync::Mutex::new(None);

/// loadperf build 58: skip decoding PNGs whose content hash is already in `shared.images`
/// or already claimed by another path in the same ahead batch. Off: `D2R_AHEAD_SKIP_KNOWN=0`.
pub(crate) const AHEAD_SKIP_KNOWN_ENV: &str = "D2R_AHEAD_SKIP_KNOWN";
fn ahead_skip_known_on() -> bool {
    std::env::var(AHEAD_SKIP_KNOWN_ENV).map_or(true, |v| v.trim() != "0")
}

/// Deduplicate direct BCn `.texture` uploads across different CASC paths sharing
/// the same MD5 content key (`GameFiles::content_key`, O(1) RAM lookup). Off: `D2R_BCN_CKEY_DEDUP=0`.
pub(crate) const BCN_DEDUP_ENV: &str = "D2R_BCN_CKEY_DEDUP";
fn bcn_dedup_on() -> bool {
    std::env::var(BCN_DEDUP_ENV).map_or(true, |v| v.trim() != "0")
}
pub(super) fn direct_bcn_identity(rel: &str) -> String {
    if bcn_dedup_on() {
        if let Some(ck) = d2r_assets::gamefiles::active().and_then(|g| g.content_key(rel)) {
            return format!("ck:{ck}");
        }
    }
    rel.to_ascii_lowercase()
}

fn take_early_images(catalogue: &Catalogue) -> Option<AheadImages> {
    let (weak, done) = EARLY_IMAGES.lock().unwrap_or_else(|p| p.into_inner()).take()?;
    let alive = weak.upgrade()?;
    std::ptr::eq(std::sync::Arc::as_ptr(&alive), catalogue).then_some(done)
}

fn take_early_bcn(catalogue: &Catalogue) -> Option<AheadBcn> {
    let (weak, done) = EARLY_BCN.lock().unwrap_or_else(|p| p.into_inner()).take()?;
    let alive = weak.upgrade()?;
    std::ptr::eq(std::sync::Arc::as_ptr(&alive), catalogue).then_some(done)
}

/// Every non-direct PNG texture of every record of `catalogue` read and decoded on up to 8 threads.
fn decode_textures_parallel(catalogue: &Catalogue) -> AheadImages {
    let mut seen = BTreeSet::new();
    let jobs: Vec<&std::path::PathBuf> = catalogue
        .effects
        .values()
        .filter(|e| e.direct_pvm.is_none())
        .flat_map(|e| e.textures.iter().flatten())
        .filter(|p| seen.insert(p.as_os_str()))
        .collect();
    decode_paths_parallel(&jobs, &std::collections::HashSet::new())
}

/// Every direct-PVM start-catalogue `.texture` (e.g. `objfx`, `objshrine`, `camp`)
/// read and parsed from CASC on up to 8 threads in parallel, deduplicated by CASC content key.
fn read_bcn_parallel(catalogue: &Catalogue) -> AheadBcn {
    let live_keys = imageshare::live_keys_for_app_device();
    let mut seen: BTreeSet<(String, u8)> = BTreeSet::new();
    let mut jobs: Vec<(String, String, super::DirectTexMode, u8, std::path::PathBuf)> = Vec::new();
    for (k, e) in &catalogue.effects {
        if deferred_cast(k, e) {
            continue;
        }
        let Some(direct) = &e.direct_pvm else { continue };
        for (r, paths) in e.textures.iter().enumerate() {
            let Some(tpl) = direct.templates.get(r) else { continue };
            for (slot, p) in paths.iter().enumerate() {
                let rel = p.to_string_lossy().replace('\\', "/");
                let mode = tpl.texture_mode(slot);
                let tag = direct_tex_mode_tag(mode);
                let dedup_id = direct_bcn_identity(&rel);
                if !live_keys.is_empty() && live_keys.contains(&format!("casc-bcn:{tag}:{dedup_id}")) {
                    continue;
                }
                if seen.insert((dedup_id.clone(), tag)) {
                    jobs.push((dedup_id, rel, mode, tag, direct.legacy.clone()));
                }
            }
        }
    }
    if jobs.is_empty() {
        return AheadBcn::new();
    }
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8).min(jobs.len()).max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(AheadBcn::with_capacity(jobs.len()));
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                if d2r_assets::stop::requested() {
                    break;
                }
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some((dedup_id, rel, mode, tag, legacy)) = jobs.get(i) else { break };
                let Ok(bytes) = d2r_assets::gamefiles::read_under(legacy, rel) else { continue };
                let Ok(parsed) = crate::prepared::packaging::direct::parse_particle_texture(&bytes, *mode) else { continue };
                done.lock().unwrap_or_else(|p| p.into_inner()).insert((dedup_id.clone(), *tag), parsed);
            });
        }
    });
    done.into_inner().unwrap_or_else(|p| p.into_inner())
}

/// `jobs` (unique paths) read and decoded on up to 8 threads; skips decoding content hashes
/// already in `known` or duplicated within `jobs` when `D2R_AHEAD_SKIP_KNOWN` is on.
fn decode_paths_parallel(jobs: &[&std::path::PathBuf], known: &std::collections::HashSet<String>) -> AheadImages {
    let skip_known = ahead_skip_known_on();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8).min(jobs.len()).max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let claimed = std::sync::Mutex::new(std::collections::HashSet::<String>::with_capacity(jobs.len()));
    let done = std::sync::Mutex::new(AheadImages {
        by_path: std::collections::HashMap::with_capacity(jobs.len()),
        by_hash: std::collections::HashMap::with_capacity(jobs.len()),
    });
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
            // one stamp check per path and thread (the jobs are unique paths).
            let mut load = pathkey::Load::default();
            loop {
                if d2r_assets::stop::requested() {
                    break; // start: a stop request takes no new item
                }
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(path) = jobs.get(i) else { break };
                // a path read before in this process and unchanged since (length and
                // modification time, pathkey) keeps its key: no hash, and no read when its decode is skipped.
                let memo = pathkey::known(path, &mut load);
                if skip_known && let Some((k, ext)) = &memo
                    && (known.contains(k) || !claimed.lock().unwrap_or_else(|p| p.into_inner()).insert(k.clone()))
                {
                    done.lock().unwrap_or_else(|p| p.into_inner()).by_path.insert(path.as_os_str().to_os_string(), (k.clone(), *ext));
                    continue;
                }
                let Ok(bytes) = super::pack::read_image(path) else { continue };
                let memo_key = memo.is_some();
                let k = match memo {
                    Some((k, _)) => k,
                    None => hash(&bytes),
                };
                // A memoised key was claimed above already.
                let skip_decode = skip_known && !memo_key
                    && (known.contains(&k) || !claimed.lock().unwrap_or_else(|p| p.into_inner()).insert(k.clone()));
                if skip_decode {
                    let ext = imageshare::png_extent(&bytes);
                    done.lock().unwrap_or_else(|p| p.into_inner()).by_path.insert(path.as_os_str().to_os_string(), (k, ext));
                    continue;
                }
                let Ok(px) = decode_texture_pixels(&bytes) else { continue };
                let ext = Some((px.width, px.height));
                let mut g = done.lock().unwrap_or_else(|p| p.into_inner());
                g.by_path.insert(path.as_os_str().to_os_string(), (k.clone(), ext));
                g.by_hash.insert(k, px);
            }
            });
        }
    });
    done.into_inner().unwrap_or_else(|p| p.into_inner())
}

/// loadperf build 57: stream-local `OsString -> Arc<ParticleImage>` fast path in `record_gpu`
/// (eliminates per-record `MEMO.lock()` + `BTreeMap` searches across ~87k duplicate texture slots).
/// Off: `D2R_CAST_FAST_LOOKUP=0`.
pub(crate) const FAST_LOOKUP_ENV: &str = "D2R_CAST_FAST_LOOKUP";
fn fast_lookup_on() -> bool {
    std::env::var(FAST_LOOKUP_ENV).map_or(true, |v| v.trim() != "0")
}

fn take_early_pairs(catalogue: &Catalogue) -> Option<BTreeMap<(String, String), TranslatedPair>> {
    let (weak, done) = EARLY_PAIRS.lock().unwrap_or_else(|p| p.into_inner()).take()?;
    let alive = weak.upgrade()?;
    std::ptr::eq(std::sync::Arc::as_ptr(&alive), catalogue).then_some(done)
}

/// prep B12: the first record of every unique (VS, PS) pair, in catalogue order, translated on
/// up to `available_parallelism` threads. Index = position among the unique pairs (the serial
/// profile index when no earlier pair is refused).
fn translate_pairs_parallel(catalogue: &Catalogue, repo: &Path) -> BTreeMap<(String, String), TranslatedPair> {
    let mut seen = BTreeSet::new();
    let jobs: Vec<((String, String), &ParticleRecord)> = pair_order(catalogue)
        .into_iter()
        .flat_map(|(_, e)| e.records.iter())
        .filter(|rec| seen.insert((rec.vs.2.clone(), rec.ps.2.clone())))
        .map(|rec| ((rec.vs.2.clone(), rec.ps.2.clone()), rec.as_ref()))
        .collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(jobs.len()).max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(BTreeMap::new());
    let cache = super::pair_cache::current(); // prep P4
    let cache = cache.as_deref();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                if d2r_assets::stop::requested() {
                    break; // start: a stop request takes no new item
                }
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some((sha, rec)) = jobs.get(i) else { break };
                let _ = FIRST.set(std::time::Instant::now()); // paircause (diagnostic only)
                let t = translate_pair(repo, rec, i, cache);
                done.lock().unwrap_or_else(|p| p.into_inner()).insert(sha.clone(), t);
            });
        }
    });
    super::pair_cache::flush_after_catalogue();
    done.into_inner().unwrap_or_else(|p| p.into_inner())
}

/// VERBATIM product `decode` (PNG -> RGBA8, single mip).
pub struct TexturePixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
pub fn decode_texture_pixels(bytes: &[u8]) -> Result<TexturePixels> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(bad)?;
    let size = reader.output_buffer_size().ok_or_else(|| bad("PNG output extent"))?;
    need(size <= 256 * 1024 * 1024, "particle566 PNG allocation bound")?;
    let mut buf = vec![0; size];
    let info = reader.next_frame(&mut buf).map_err(bad)?;
    need(info.bit_depth == png::BitDepth::Eight && info.width > 0 && info.height > 0 && info.width <= 8192 && info.height <= 8192, "particle566 native PNG format/extent")?;
    let b = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => b.to_vec(),
        png::ColorType::Rgb => b.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        _ => return Err(bad("particle566 WIC RGBA source conversion unsupported")),
    };
    Ok(TexturePixels { width: info.width, height: info.height, rgba })
}

/// grass P7: the original transparent resolve pair as WGSL in the resolve09 binding layout:
/// the first-start prepared entry `resolve-wgsl`, else the installed DXBC translated now
/// (`resolve_translate`), else (no installed game) the stored resolve09 text, labelled LEGACY.
/// `D2R_RESOLVE_WGSL=resolve09` selects the stored text as a labelled diagnostic override.
fn resolve_wgsl(repo: &Path) -> Result<(String, String, String)> {
    use crate::resolve_translate as t;
    let legacy = |why: &str| -> Result<(String, String, String)> {
        eprintln!("887 resolve: {why}: stored resolve09 WGSL (not translated from the installed game)");
        let p = crate::actor_resolve::OriginalResolveProgram::load_frozen_resolve(repo)?;
        let (v, f) = p.wgsl();
        Ok((v.into(), f.into(), format!("{why}: resolve09 receipt {}", p.receipt_sha256)))
    };
    if std::env::var("D2R_RESOLVE_WGSL").as_deref() == Ok("resolve09") {
        return legacy("DIAGNOSTIC OVERRIDE D2R_RESOLVE_WGSL=resolve09");
    }
    if let Some(e) = d2r_assets::prepared::get("resolve-wgsl") {
        let rd = |n: &str| e.read_to_string(n).map_err(|x| bad(format!("{n}: {}", x.0)));
        return Ok((rd(t::OUT_FILES[0])?, rd(t::OUT_FILES[1])?, format!("prepared at first start ({})", e.dir.display())));
    }
    let Some(g) = d2r_assets::gamefiles::active() else { return legacy("LEGACY (GameFiles inactive)") };
    let rd = |rel: &str| g.read(rel).map_err(|x| bad(x.0));
    let dxbc = t::dxbc_from_containers(&rd(t::VS_BIN)?, &rd(t::PS_BIN)?).map_err(bad)?;
    for n in t::version_notes(&dxbc) {
        eprintln!("{n}");
    }
    let [(_, v), (_, f)] = t::translate(&dxbc).map_err(bad)?.files;
    Ok((v, f, "translated at start from the installed game".into()))
}

const SOFT_DEPTH: &str = include_str!("../map_particles_depth.wgsl");
/// Pure dirty-check and stack-buffer packing for `SoftDepth`'s 16-byte uniform buffer
/// (`[P33, P43, far, reversed]`). Returns `(byte_offset, stack_bytes, valid_len)` when a write is needed.
fn soft_depth_uniform_update(
    cached_p33_p43: [u32; 2],
    cached_far: f32,
    camera_enabled: bool,
    p33_p43: [f32; 2],
    far: f32,
) -> Option<(u64, [u8; 12], usize)> {
    let next_bits = [p33_p43[0].to_bits(), p33_p43[1].to_bits()];
    let update_proj = camera_enabled && next_bits != cached_p33_p43;
    let update_far = far != cached_far && far.is_finite() && far > 0.0;
    if update_proj && update_far {
        let mut bytes = [0u8; 12];
        bytes[0..4].copy_from_slice(&p33_p43[0].to_le_bytes());
        bytes[4..8].copy_from_slice(&p33_p43[1].to_le_bytes());
        bytes[8..12].copy_from_slice(&far.to_le_bytes());
        Some((0, bytes, 12))
    } else if update_proj {
        let mut bytes = [0u8; 12];
        bytes[0..4].copy_from_slice(&p33_p43[0].to_le_bytes());
        bytes[4..8].copy_from_slice(&p33_p43[1].to_le_bytes());
        Some((0, bytes, 8))
    } else if update_far {
        let mut bytes = [0u8; 12];
        bytes[0..4].copy_from_slice(&far.to_le_bytes());
        Some((8, bytes, 4))
    } else {
        None
    }
}

/// Whether a fragment binding list samples the soft-depth linear depth texture (`t38`).
fn pair_uses_soft_depth(ps_bindings: &[BindingManifestEntry]) -> bool {
    ps_bindings.iter().any(|r| r.register == 38 && matches!(r.resource, K::Texture { .. }))
}

/// Pure gate deciding whether the full-res soft-depth linearization pass must run this frame.
fn should_encode_soft_depth(stage_soft: bool, has_soft_target: bool, active_soft_particles: bool) -> bool {
    stage_soft && has_soft_target && active_soft_particles
}

/// `SoftDepth` on the traversal depth: PS t38 R32 absolute linear depth via host transport.
struct SoftDepth {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    _projection: wgpu::Buffer,
    sampler: wgpu::Sampler,
    /// Last written `(projection[10], projection[14])` bit patterns.
    p33_p43: [u32; 2],
    /// The background (sky) depth last written (follows `transport_near_far`).
    far: f32,
}
impl SoftDepth {
    /// The background depth follows the frame's linear-depth range (on-foot zoom).
    fn set_far(&mut self, queue: &wgpu::Queue, projection: &M4) -> Result<()> {
        let (_, far) = crate::map_terrain::transport_near_far(projection)?;
        let camera_on = crate::camera::enabled();
        let p33_p43 = [projection[10], projection[14]];
        if let Some((offset, bytes, len)) = soft_depth_uniform_update(self.p33_p43, self.far, camera_on, p33_p43, far) {
            crate::frame_upload::write(queue, &self._projection, offset, &bytes[..len]);
            if offset == 0 {
                self.p33_p43 = [p33_p43[0].to_bits(), p33_p43[1].to_bits()];
            }
            if offset == 8 || len == 12 {
                self.far = far;
            }
        }
        Ok(())
    }
    fn prepare(device: &wgpu::Device, depth: &wgpu::TextureView, projection: &M4, extent: [u32; 2]) -> Result<Self> {
        // z = P43 / (d - P33) for both conventions; background = far (forward far plane, or the
        // labelled RETAINED_LAYOUT_FAR stand-in for the reversed infinite projection).
        let (a, b) = (projection[10], projection[14]);
        let reversed = crate::map_terrain::depth_convention(projection)? == crate::map_terrain::DepthConvention::Reversed;
        let (_, far) = crate::map_terrain::transport_near_far(projection)?;
        need([a, b, far].iter().all(|x| x.is_finite()) && far > 0.0, "exact finite current projection required")?;
        let mut init_bytes = [0u8; 16];
        init_bytes[0..4].copy_from_slice(&a.to_le_bytes());
        init_bytes[4..8].copy_from_slice(&b.to_le_bytes());
        init_bytes[8..12].copy_from_slice(&far.to_le_bytes());
        init_bytes[12..16].copy_from_slice(&(if reversed { 1.0f32 } else { 0.0f32 }).to_le_bytes());
        let pbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("soft-depth P33/P43/far/reversed"), contents: &init_bytes, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST }); // Far follows the zoom
        let texture = crate::rt_pool::texture(device, &wgpu::TextureDescriptor { label: Some("887 absolute linear depth t38 (SourceLinearDepth45 HOST)"), size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::R32Float, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, texture_binding_view_dimension: None, view_formats: &[] }, crate::rt_pool::Class::LinearDepth);
        let view = texture.create_view(&Default::default());
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("SourceLinearDepth45 HOST/887"), source: wgpu::ShaderSource::Wgsl(SOFT_DEPTH.into()) });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("887 forwardD32 -> absoluteR32"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: NonZeroU64::new(16) }, count: None },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("887 HOST depth transport"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("887 soft depth HOST"),
            layout: Some(&pl),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vertex"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some("fragment"), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::R32Float, blend: None, write_mask: wgpu::ColorWrites::RED })] }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("887 current D32 -> absoluteR32"), layout: &layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&crate::scene_marks::depth_read_view(depth)) }, wgpu::BindGroupEntry { binding: 1, resource: pbuf.as_entire_binding() }] });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("887 original soft-depth s3 POINT/CLAMP (native sourceSoft)"), ..Default::default() });
        Ok(Self { _texture: texture, view, pipeline, group, _projection: pbuf, sampler, p33_p43: [a.to_bits(), b.to_bits()], far })
    }
}

#[derive(Clone)]
struct ShaderPairGpu {
    pipeline: wgpu::RenderPipeline,
    layouts: [wgpu::BindGroupLayout; 2],
    bindings: [Vec<BindingManifestEntry>; 2],
    pass: ParticlePass,
    transport: bool,
    billboard: bool,
    lit: bool,
    soft: bool,
    /// Per stage, the frame-ring bindings in binding order (dynamic offsets).
    dynamic: [Vec<Dyn>; 2],
}
struct ParticleImage {
    _texture: wgpu::Texture,
    /// imageshare: the device of `_texture` (its texture keeps it alive anyway); checked before a reuse.
    device: wgpu::Device,
    view: wgpu::TextureView,
    /// The shared bind-group key includes the view format and mip level count. The sorccold orb
    /// can use an sRGB or UNORM view over all stored levels.
    view_key: (u64, u32),
}
/// (view format, mip level count) as a plain key (TextureFormat has no Ord; built once per image).
fn view_key(format: wgpu::TextureFormat, levels: u32) -> (u64, u32) {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format.hash(&mut h);
    (h.finish(), levels)
}
/// Immutable per-record GPU state shared by every instance of the effect.
#[derive(Clone)]
struct RecordGpu {
    pair: usize,
    group_key: std::sync::OnceLock<GroupKey>,
    vertex: Arc<wgpu::Buffer>,
    index: Arc<wgpu::Buffer>,
    count: u32,
    textures: BTreeMap<u32, Arc<ParticleImage>>,
    samplers: BTreeMap<u32, Arc<wgpu::Sampler>>,
}
#[derive(Clone)]
struct RecordEntry {
    key: (String, usize),
    gpu: RecordGpu,
}
/// Dense indexed table of prepared GPU records (`effect_key, record_index -> record_id`),
/// supporting zero-allocation `&str` lookups in the per-frame pre-pass and O(1) indexing in commit/encode.
#[derive(Clone, Default)]
pub(super) struct RecordTable {
    items: Vec<RecordEntry>,
    by_effect: std::collections::HashMap<String, Vec<Option<usize>>>,
}
impl RecordTable {
    fn insert(&mut self, key: (String, usize), gpu: RecordGpu) -> usize {
        if let Some(id) = self.id(&key.0, key.1) {
            self.items[id].gpu = gpu;
            return id;
        }
        let id = self.items.len();
        let (effect, rec) = (key.0.clone(), key.1);
        self.items.push(RecordEntry { key, gpu });
        let slots = self.by_effect.entry(effect).or_default();
        if slots.len() <= rec {
            slots.resize(rec + 1, None);
        }
        slots[rec] = Some(id);
        id
    }
    fn extend(&mut self, iter: impl IntoIterator<Item = ((String, usize), RecordGpu)>) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
    #[inline]
    fn id(&self, effect: &str, record: usize) -> Option<usize> {
        self.by_effect.get(effect)?.get(record).copied().flatten()
    }
    #[inline]
    fn get_by_id(&self, id: usize) -> &RecordGpu {
        &self.items[id].gpu
    }
    #[inline]
    pub(super) fn key_by_id(&self, id: usize) -> &(String, usize) {
        &self.items[id].key
    }
    #[inline]
    fn contains(&self, effect: &str, record: usize) -> bool {
        self.id(effect, record).is_some()
    }
}
/// Particle draws share immutable GPU data across instances of the same model.
/// - Immutable, one copy per program record (SOURCE: the .particles program file, built at preparation):
///   pipeline + layouts per shader pair, shared VFX76 vertices and indices, textures and samplers
///   (`RecordGpu`), and one constant instance-zero row for every draw (`zero`).
/// - Per draw of this frame: the bank (3072 B: the exported CB pages, model-view, frame sample, lit
///   camera rows) and the stream (512 B) of `export_frame_at` (instance world, frame data, camera),
///   and the VFX76 vertices of a draw whose atlas tile / NormalBend differs from the shared ones. They
///   are rebuilt every frame, so they live in one frame ring (`Ring`), written with one belt write
///   per buffer, and bound with dynamic offsets. Nothing is kept per instance: an ended effect leaves
///   nothing behind, and the ring holds at most the draws of the busiest frame so far.
/// - Bind groups are shared by every draw with the same pair, textures and samplers (`GroupKey`).
/// A dynamic-offset binding of a pair: the bank page at `cb_offset` or the stream.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Dyn {
    Bank(u64),
    Stream,
}
/// Which bindings of a pair read the frame ring (dynamic offset); the others (lit
/// environment pages, light grid, textures, samplers, soft depth, instance zero) are shared.
fn dyn_of(r: &BindingManifestEntry, stage: usize, lit: bool) -> Result<Option<Dyn>> {
    Ok(match &r.resource {
        K::ConstantBuffer { .. } if lit && stage == 1 && lit_env_offset(r.register).is_some() => None,
        K::ConstantBuffer { bound_bytes } => {
            let o = cb_offset(stage, r.register)?;
            need(o + *bound_bytes as u64 <= BANK as u64, "CB page inside the bank")?;
            note_page(o, *bound_bytes as u64);
            Some(Dyn::Bank(o))
        }
        K::RawBuffer { .. } => Some(Dyn::Stream),
        _ => None,
    })
}
const PAGES: [usize; 6] = [0, 512, 1024, 1280, 1536, 2560];
fn page(k: usize) -> std::ops::Range<usize> {
    PAGES[k]..PAGES.get(k + 1).copied().unwrap_or(BANK)
}
type Places = [u32; PAGES.len()];
fn at(places: &Places, o: u64) -> u32 {
    places[PAGES.iter().position(|p| *p as u64 == o).expect("a page of cb_offset")]
}
// Falls back to whole-bank storage if any shader binds across page boundaries.
static WHOLE_BANKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn inside_page(o: u64, bound: u64) -> bool {
    (0..PAGES.len()).any(|k| page(k).start as u64 == o && o + bound <= page(k).end as u64)
}
fn note_page(o: u64, bound: u64) {
    if !inside_page(o, bound) {
        WHOLE_BANKS.store(true, std::sync::atomic::Ordering::Release);
    }
}
fn offsets<'v>(dynamic: &[Dyn], places: &[Places], i: usize, out: &'v mut Vec<u32>) -> &'v [u32] {
    out.clear();
    out.extend(dynamic.iter().map(|d| match d {
        Dyn::Bank(o) => at(&places[i], *o),
        Dyn::Stream => (i * STREAM) as u32,
    }));
    out
}
/// Bind groups are shared per (pair, textures, samplers) = what a group binds besides the ring.
/// A texture entry is (binding, image identity, view format, mip level count); images and samplers
/// live as long as their records (never removed), so an identity is not reused while its group is held.
type GroupKey = (usize, Arc<[(u32, usize, (u64, u32))]>);
fn group_key(rg: &RecordGpu) -> GroupKey {
    let t = rg.textures.iter().map(|(b, x)| (*b, Arc::as_ptr(x) as *const u8 as usize, x.view_key));
    let s = rg.samplers.iter().map(|(b, x)| (*b | 1 << 31, Arc::as_ptr(x) as *const u8 as usize, (0, 0)));
    (rg.pair, t.chain(s).collect())
}
/// Dense indexed table of shared bind-group pairs with a direct `record_id -> group_id` fast path.
#[derive(Default)]
struct GroupTable {
    items: Vec<[wgpu::BindGroup; 2]>,
    keys: Vec<GroupKey>,
    by_key: BTreeMap<GroupKey, usize>,
    by_record: Vec<Option<usize>>,
}
impl GroupTable {
    fn clear(&mut self) {
        self.items.clear();
        self.keys.clear();
        self.by_key.clear();
        self.by_record.clear();
    }
    #[inline]
    fn len(&self) -> usize {
        self.items.len()
    }
    #[inline]
    fn get_by_id(&self, id: usize) -> Option<&[wgpu::BindGroup; 2]> {
        self.items.get(id)
    }
    #[inline]
    fn key_by_id(&self, id: usize) -> &GroupKey {
        &self.keys[id]
    }
    #[inline]
    fn for_record(&self, record_id: usize) -> Option<usize> {
        self.by_record.get(record_id).copied().flatten()
    }
    #[inline]
    fn bind_record(&mut self, record_id: usize, group_id: usize) {
        if self.by_record.len() <= record_id {
            self.by_record.resize(record_id + 1, None);
        }
        self.by_record[record_id] = Some(group_id);
    }
    #[inline]
    fn id_by_key(&self, key: &GroupKey) -> Option<usize> {
        self.by_key.get(key).copied()
    }
    fn insert(&mut self, key: GroupKey, groups: [wgpu::BindGroup; 2]) -> usize {
        if let Some(&id) = self.by_key.get(&key) {
            self.items[id] = groups;
            return id;
        }
        let id = self.items.len();
        self.items.push(groups);
        self.keys.push(key.clone());
        self.by_key.insert(key, id);
        id
    }
}
/// Ring capacity in draws for `need` draws (powers of two from 64; never shrinks, so the
/// high-water mark is the busiest frame).
fn ring_cap(cap: usize, need: usize) -> usize {
    if need <= cap { cap } else { need.next_power_of_two().max(64) }
}
/// The frame ring's GPU buffers (bank and stream of `cap` draws).
struct Ring {
    bank: wgpu::Buffer,
    stream: wgpu::Buffer,
    cap: usize,
}
/// This frame's ring bytes on the CPU, rebuilt every frame (`begin`).
/// Retains `bank`/`stream` lengths at high-water mark so steady frames avoid zero-filling.
#[derive(Default)]
struct RingCpu {
    bank: Vec<u8>,
    places: Vec<Places>,
    recent: [[Option<u32>; 8]; PAGES.len()],
    stream: Vec<u8>,
    vb: Vec<u8>,
    draws: usize,
    stream_draws: usize,
}
impl RingCpu {
    fn begin(&mut self) {
        self.bank.clear();
        self.places.clear();
        self.recent = Default::default();
        self.vb.clear();
        self.draws = 0;
        self.stream_draws = 0;
    }
    #[inline]
    fn bank_bytes(&self) -> &[u8] {
        &self.bank
    }
    #[inline]
    fn stream_bytes(&self) -> &[u8] {
        &self.stream[..self.stream_draws * STREAM]
    }
    fn push_bank(&mut self, bank: &[u8], whole: bool) {
        let at = self.bank.len() as u32;
        if whole {
            self.bank.extend_from_slice(bank);
            self.places.push(PAGES.map(|p| at + p as u32));
            return;
        }
        let places = std::array::from_fn(|k| {
            let slice = &bank[page(k)];
            let recent = &mut self.recent[k];
            if let Some(same) = recent.iter().flatten().find(|o| self.bank[**o as usize..][..slice.len()] == *slice) {
                return *same;
            }
            let at = self.bank.len() as u32;
            self.bank.extend_from_slice(slice);
            recent.rotate_right(1);
            recent[0] = Some(at);
            at
        });
        self.places.push(places);
    }
    fn push(&mut self, bank: &[u8], stream: &[u8], vertex: Option<&[u8]>) -> (usize, Option<(u64, u64)>) {
        debug_assert!(bank.len() == BANK && stream.len() == STREAM);
        debug_assert_eq!(self.draws, self.stream_draws);
        let idx = self.draws;
        self.push_bank(bank, WHOLE_BANKS.load(std::sync::atomic::Ordering::Acquire));
        let s_end = (idx + 1) * STREAM;
        if self.stream.len() < s_end {
            self.stream.resize(s_end, 0);
        }
        self.stream[idx * STREAM..s_end].copy_from_slice(stream);
        let vb = vertex.map(|v| {
            let at = self.vb.len() as u64;
            self.vb.extend_from_slice(v);
            (at, v.len() as u64)
        });
        self.draws = idx + 1;
        self.stream_draws = idx + 1;
        (idx, vb)
    }
    // Batched draws read their SoA stream from `gstream`, so they skip `ring.stream` slots when placed after direct draws.
    fn push_batch(&mut self, bank: &[u8], vertex: &[u8]) -> (usize, Option<(u64, u64)>) {
        debug_assert!(bank.len() == BANK);
        let idx = self.draws;
        self.push_bank(bank, WHOLE_BANKS.load(std::sync::atomic::Ordering::Acquire));
        let at = self.vb.len() as u64;
        self.vb.extend_from_slice(vertex);
        self.draws = idx + 1;
        (idx, Some((at, vertex.len() as u64)))
    }
}
/// One draw of this frame.
struct Item {
    instance: u64,
    pass: ParticlePass,
    behind_caster: bool,
    record_id: usize,
    group_id: usize,
    ring: usize,
    vb: Option<(u64, u64)>,
    /// batch: index into `placed` (a batch of N quads of one renderer).
    batch: Option<usize>,
    level: u8,
}
/// Ribbon segments are never folded into billboard batches. The model page,
/// instance, pipeline, resource group and transparency level must all agree.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct RibbonKey {
    instance: u64,
    group: usize,
    pair: usize,
    pass: u8,
    level: u8,
}

struct PendingRibbon {
    item: usize,
    bank: Vec<u8>,
    streams: Vec<[u8; STREAM]>,
    vertices: Vec<Vec<u8>>,
}

#[derive(Default)]
struct RibbonQueue {
    open: BTreeMap<RibbonKey, usize>,
    draws: Vec<PendingRibbon>,
}
impl RibbonQueue {
    fn clear(&mut self) {
        self.open.clear();
        self.draws.clear();
    }
    /// Returns true only for the first segment in a new item.
    fn push(
        &mut self,
        key: RibbonKey,
        item: usize,
        bank: &[u8; BANK],
        stream: &[u8; STREAM],
        vertices: Vec<u8>,
    ) -> bool {
        if let Some(&idx) = self.open.get(&key) {
            let draw = &mut self.draws[idx];
            if draw.streams.len() < crate::prepared::packaging::DRAW_LIMIT
                && super::batch::same_bank(super::batch::Kind::Ribbon, &draw.bank, bank)
            {
                draw.streams.push(*stream);
                draw.vertices.push(vertices);
                return false;
            }
        }
        self.open.insert(key, self.draws.len());
        self.draws.push(PendingRibbon {
            item,
            bank: bank.to_vec(),
            streams: vec![*stream],
            vertices: vec![vertices],
        });
        true
    }

    /// The direct stream ring must hold a matching slot for every bank up
    /// to the first multi-draw batch. Finish these before any push_batch.
    fn place_singles(&mut self, cpu: &mut RingCpu, items: &mut [Item], st: &mut ParticleGpuStats) {
        self.open.clear();
        self.draws.retain(|d| {
            if d.streams.len() != 1 {
                return true;
            }
            let item = &mut items[d.item];
            (item.ring, item.vb) = cpu.push(&d.bank, &d.streams[0], Some(&d.vertices[0]));
            st.atlas_vb_writes += 1;
            st.bank_bytes_written += BANK + STREAM;
            false
        });
    }
}
impl MapParticlesGpu {
    #[allow(clippy::too_many_arguments)]
    fn queue_ribbon(
        &mut self,
        instance: u64,
        record_id: usize,
        group_id: usize,
        pass: ParticlePass,
        behind: bool,
        lit: bool,
        bank: &[u8; BANK],
        stream: &[u8; STREAM],
        own: &mut Option<Vec<u8>>,
    ) -> bool {
        if own.is_none()
            || lit
            || pass == ParticlePass::Opaque
            || !super::ribbon_batch::on()
            || !super::ribbon_batch::batchable(bank, stream, own.as_deref())
            || !super::batch::on()
        {
            return false;
        }
        let r = self.records.key_by_id(record_id);
        let level = self
            .transp
            .as_ref()
            .map_or(0, |t| t.level(&r.0, r.1, behind, pass));
        let key = RibbonKey {
            instance,
            group: group_id,
            pair: self.records.get_by_id(record_id).pair,
            pass: super::batch::pass_key(pass, level, behind),
            level,
        };
        if self.ribbons.push(
            key,
            self.frame_items.len(),
            bank,
            stream,
            own.take().unwrap(),
        ) {
            self.frame_items.push(Item {
                instance,
                pass,
                behind_caster: behind,
                record_id,
                group_id,
                ring: usize::MAX,
                vb: None,
                batch: None,
                level,
            });
        }
        true
    }
    fn finish_ribbons(&mut self, st: &mut ParticleGpuStats) {
        let mut draws = std::mem::take(&mut self.ribbons.draws);
        for d in draws.drain(..) {
            let members: Vec<(&[u8], &[u8])> =
                d.streams.iter().map(|s| (&d.bank[..], &s[..])).collect();
            match super::ribbon_batch::build(&members, &d.vertices) {
                Ok((bank, soa, vertices, indices)) => self.place_batch(
                    d.item,
                    members.len(),
                    &super::batch::BatchScratch {
                        bank,
                        soa,
                        vertices,
                        indices,
                    },
                    st,
                ),
                Err(e) => {
                    st.refused_draws += members.len();
                    println!(
                        "particles: ribbon batch of {} segments refused ({e})",
                        members.len()
                    );
                }
            }
        }
        self.ribbons.draws = draws;
    }
}

#[cfg(test)]
mod ribbon_queue_tests {
    use super::*;
    #[test]
    fn ribbon_queue_rejects_cross_instance_model_material_and_level_merges() {
        let mut queue = RibbonQueue::default();
        let k = RibbonKey {
            instance: 1,
            pair: 2,
            pass: 3,
            group: 4,
            level: 5,
        };
        let bank = [0u8; BANK];
        let stream = [0u8; STREAM];
        assert!(queue.push(k, 0, &bank, &stream, vec![1]));
        assert!(!queue.push(k, 1, &bank, &stream, vec![2]));
        for (i, key) in [
            RibbonKey { instance: 2, ..k },
            RibbonKey { pair: 3, ..k },
            RibbonKey { pass: 4, ..k },
            RibbonKey { group: 5, ..k },
            RibbonKey { level: 6, ..k },
        ]
        .into_iter()
        .enumerate()
        {
            assert!(queue.push(key, i + 1, &bank, &stream, vec![3]));
        }
        let mut model = bank;
        model[80] = 1;
        assert!(super::super::batch::same_draw(&bank, &model));
        assert!(queue.push(k, 6, &model, &stream, vec![4]));
        let mut material = model;
        material[1280] = 123;
        assert!(queue.push(k, 7, &material, &stream, vec![5]));
        assert_eq!(queue.draws.len(), 8);
        assert_eq!(queue.draws[0].vertices, [vec![1], vec![2]]);
        queue.clear();
        assert!(queue.push(k, 0, &bank, &stream, vec![6]));
    }

    #[test]
    fn ribbon_singleton_keeps_own_vertices_before_quad_batches() {
        let mut q = RibbonQueue::default();
        let key = RibbonKey {
            instance: 1,
            pair: 0,
            group: 0,
            pass: 0,
            level: 0,
        };
        let mut cpu = RingCpu::default();
        let mut stats = ParticleGpuStats::default();
        let mut items = [1, 2].map(|instance| Item {
            instance,
            pass: ParticlePass::Weighted,
            behind_caster: false,
            record_id: 0,
            group_id: 0,
            level: 0,
            ring: usize::MAX,
            vb: None,
            batch: None,
        });
        let bank = [42u8; BANK];
        let stream = [17u8; STREAM];
        cpu.push(&bank, &stream, None);
        assert!(q.push(key, 0, &bank, &stream, vec![1]));
        assert!(!q.push(key, 1, &bank, &stream, vec![2]));
        assert!(q.push(
            RibbonKey { instance: 2, ..key },
            1,
            &bank,
            &stream,
            vec![3; 304]
        ));
        q.place_singles(&mut cpu, &mut items, &mut stats);
        assert_eq!(items[0].ring, usize::MAX);
        assert_eq!((items[1].ring, items[1].vb), (1, Some((0, 304))));
        assert_eq!(&cpu.stream_bytes()[STREAM..], &stream);
        assert_eq!(&cpu.vb[..], &[3u8; 304]);
        assert_eq!(q.draws.len(), 1);
        assert_eq!(q.draws[0].item, 0);
        let (quad, _) = cpu.push_batch(&bank, &[0u8; 304]);
        assert_eq!(quad, 2);
        assert_eq!(cpu.stream_bytes().len(), 2 * STREAM);
    }
}

struct PendingMember {
    bank: Box<[u8; BANK]>,
    stream: Box<[u8; STREAM]>,
    record_id: usize,
    atlas_tile: Option<[u8; 32]>,
    bend_corners: Option<[d2r_particles::normal_bend::Corner; 4]>,
}
struct Pending {
    item: usize,
    record_id: usize,
    mv: M4,
    lit: bool,
    cross_instance: bool,
    members: Vec<PendingMember>,
}
struct Placed {
    stream: (u64, u64),
    ib: (u64, u32),
    group: Option<wgpu::BindGroup>,
    group_key: Option<(usize, u64)>,
}
/// 900e: GPU buffers retired by `update` (ring growth), dropped by the host after the frame.
pub struct ReleasedBuffers(Vec<wgpu::Buffer>);
impl ReleasedBuffers {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct ParticleGpuStats {
    #[serde(skip)]
    pub war_cry_frame: Option<Box<crate::classfx::war_cry_trace::Frame>>,
    /// 904: draws of records withheld at preparation (refused orb shader pair).
    pub withheld_draws: usize,
    /// Plane quads skipped this frame because their source axes span no plane
    /// (`Error::ZeroAreaQuad`: no area, nothing rasterised).
    pub zero_area_draws: usize,
    /// B10b: draws refused this frame (export/slot/frame data error of that draw; one console
    /// line per (effect, record) episode) and the session's refusal episodes so far.
    pub refused_draws: usize,
    pub refused_episodes: u64,
    pub atlas_vbs_created: usize,
    pub atlas_vb_writes: usize,
    /// 902: draws whose VB carries native NormalBend normals/tangents.
    pub bend_draws: usize,
    pub slots_live: usize,
    pub slots_created: u64,
    pub weighted_draws: usize,
    pub additive_draws: usize,
    /// Standard-mesh mode-4 draws (ParticlePass::Opaque).
    #[serde(rename = "opaque_draws")]
    pub opaque_draws: usize,
    pub bank_bytes_written: usize,
    pub export_ms: f64,
    pub write_ms: f64,
    pub lit_draws: usize,
    /// `slots_live` = draws placed in the frame ring this frame, `slots_created` = shared
    /// bind groups built in the session, `released_pending` = retired ring buffers not yet taken.
    pub released_pending: usize,
    /// Frame ring capacity in draws (high-water mark) and shared bind groups held.
    #[serde(rename = "ring_cap")]
    pub ring_cap: usize,
    #[serde(rename = "groups")]
    pub groups: usize,
    pub encode_ms: f64,
    /// batch: batched draws this frame, the record draws they hold, and the frame's draw items after batching.
    #[serde(rename = "batches")]
    pub batches: usize,
    #[serde(rename = "batched_draws")]
    pub batched_draws: usize,
    #[serde(rename = "batch_items")]
    pub batch_items: usize,
    /// Draws encoded at half and quarter resolution this frame.
    #[serde(rename = "half_draws")]
    pub half_draws: usize,
    #[serde(rename = "quarter_draws")]
    pub quarter_draws: usize,
}
/// Cast effects (diablo DiabFire bundles, cast skill programs)
/// get their pipelines and records on a thread started when `prepare_at` returns (off the
/// first-frame path); a draw that needs one before the thread finished waits for it (one line).
/// D2R_CAST_DEFERRED=0 builds them in `prepare_at`, as before.
pub fn deferred_cast(key: &str, effect: &ParticleEffect) -> bool {
    std::env::var("D2R_CAST_DEFERRED").map_or(true, |v| v != "0")
        && (super::diablo::DIABLO_BUNDLES.iter().any(|(k, _)| *k == key) || effect.bundle.components().any(|c| c.as_os_str().to_string_lossy().starts_with(super::cast::ENTRY)))
}
/// Shared GPU objects of the records (deduplicated by content).
#[derive(Default, Clone)]
struct SharedResources {
    images: BTreeMap<String, Arc<ParticleImage>>,
    samplers: BTreeMap<(u32, u32), Arc<wgpu::Sampler>>,
    /// Keyed by the record's own (vertex, index) bytes (shared `Arc`s, no copy), compared
    /// exactly; was the SHA-256 hex of both per record. In-memory only, never persisted.
    geometry: BTreeMap<(Arc<[u8]>, Arc<[u8]>), (Arc<wgpu::Buffer>, Arc<wgpu::Buffer>)>,
}
impl SharedResources {
    fn payload_bytes(&self) -> u64 {
        let geometry: u64 = self.geometry.values().map(|(vertex, index)| vertex.size() + index.size()).sum();
        let textures: u64 = self.images.values().map(|image| {
            let texture = &image._texture;
            let (block_w, block_h) = texture.format().block_dimensions();
            let block_bytes = u64::from(texture.format().block_copy_size(None).unwrap_or(0));
            (0..texture.mip_level_count()).map(|mip| {
                let size = texture.size().mip_level_size(mip, texture.dimension());
                u64::from(size.width.div_ceil(block_w)) * u64::from(size.height.div_ceil(block_h))
                    * u64::from(size.depth_or_array_layers) * block_bytes
            }).sum::<u64>()
        }).sum();
        geometry + textures
    }
}

/// prep B12 scene item 1: preparation laps (ms).
#[derive(Default)]
struct GpuTimings {
    validate: f64,
    modules: f64,
    pipelines: f64,
    read: f64,
    decode: f64,
    upload: f64,
    geometry: f64,
    ahead_used: usize,
    /// imageshare: PNG images reused from another live particle cache of the device (off: 0).
    shared: usize,
    /// Record textures found by their known path without a file read.
    pathkey: usize,
    /// The paths whose stamp this load checked already.
    stamped: pathkey::Load,
    /// The file reads (with their hash) of this load: count and ms.
    fresh: (usize, f64),
    /// loadperf build 57: PNG paths already resolved to a GPU image in this load (avoids per-record
    /// `MEMO.lock()` + `BTreeMap` lookups when the same texture path repeats across thousands of records).
    resolved: std::collections::HashMap<std::ffi::OsString, Arc<ParticleImage>>,
    /// loadperf direct PVM: `(rel_path, mode_tag)` already resolved to a direct BCn GPU image in this load.
    resolved_bcn: std::collections::HashMap<(String, u8), Arc<ParticleImage>>,
    /// loadperf direct PVM: pre-read & parsed BCn `.texture` payloads from parallel CASC read-ahead,
    /// keyed by `(dedup_id, mode_tag)`.
    ahead_bcn: AheadBcn,
    /// Count of distinct CASC paths that reused an existing BCn GPU texture by content key.
    bcn_dedup: usize,
}
fn lap(t: &mut std::time::Instant) -> f64 {
    let ms = t.elapsed().as_secs_f64() * 1e3;
    *t = std::time::Instant::now();
    ms
}
/// Physical binding rows of both stages and the draw transport of a prepared pair (no GPU objects).
fn pair_bindings(pair: &PreparedGraphics) -> Result<([Vec<BindingManifestEntry>; 2], bool)> {
    let mut bindings = [pair.vertex.binding_layout().map_err(bad)?.resources, pair.fragment.binding_layout().map_err(bad)?.resources];
    for rows in &mut bindings {
        rows.retain(|r| r.physical_binding_required);
    }
    let transport = pair.vertex.draw_transport().map_err(bad)?.is_some();
    Ok((bindings, transport))
}
/// One pair's layouts, modules and render pipeline (moved unchanged from `prepare_at`).
fn pair_gpu(device: &wgpu::Device, p: &ShaderPair, compare: wgpu::CompareFunction, laps: &mut GpuTimings) -> Result<ShaderPairGpu> {
    let pair = &p.prepared;
    let mut lt = std::time::Instant::now();
    match &p.validated {
        Some(Ok(())) => {}
        Some(Err(e)) => return Err(bad(e)),
        None => pair.validate_artifact().map_err(bad)?,
    }
    laps.validate += lap(&mut lt);
    let vs_entry = pair.vertex.entry_point().map_err(bad)?;
    let ps_entry = pair.fragment.entry_point().map_err(bad)?;
    let keep_key = pair_keep::particle_pairs_keep_on()
        .then(|| pair_keep::ParticlePairPipelineKey::from_pair(device, p, vs_entry, ps_entry, compare));
    if let Some(key) = &keep_key
        && let Some(cached) = pair_keep::gpu_pair_get(device, key)
    {
        return Ok(cached);
    }
    let scopes = [
        device.push_error_scope(wgpu::ErrorFilter::Validation),
        device.push_error_scope(wgpu::ErrorFilter::OutOfMemory),
        device.push_error_scope(wgpu::ErrorFilter::Internal),
    ];
    let built = (|| -> Result<ShaderPairGpu> {
        let (bindings, transport) = pair_bindings(pair)?;
        let mut layouts = Vec::new();
        let mut dynamic: [Vec<(u32, Dyn)>; 2] = Default::default();
        for (stage, rows) in bindings.iter().enumerate() {
            let mut entries = rows.iter().map(|r| layout_entry_with_lighting(r, if stage == 0 { wgpu::ShaderStages::VERTEX } else { wgpu::ShaderStages::FRAGMENT })).collect::<Result<Vec<_>>>()?;
            // The bank pages and the stream are read at the draw's frame-ring place.
            for (e, r) in entries.iter_mut().zip(rows) {
                if let Some(d) = dyn_of(r, stage, p.lit)? {
                    if let wgpu::BindingType::Buffer { has_dynamic_offset, .. } = &mut e.ty {
                        *has_dynamic_offset = true;
                    }
                    dynamic[stage].push((r.binding, d));
                }
            }
            if stage == 0 && transport {
                entries.push(wgpu::BindGroupLayoutEntry { binding: 127, visibility: wgpu::ShaderStages::VERTEX, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: NonZeroU64::new(16) }, count: None });
            }
            layouts.push(device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("887 original stage resources"), entries: &entries }));
        }
        let layouts: [wgpu::BindGroupLayout; 2] = layouts.try_into().map_err(|_| bad("two original stage groups"))?;
        let dynamic: [Vec<Dyn>; 2] = dynamic.map(|mut v| {
            v.sort_by_key(|x| x.0);
            v.into_iter().map(|x| x.1).collect()
        });
        let (uniform, storage) = dynamic.iter().flatten().fold((0u32, 0u32), |(u, s), d| if *d == Dyn::Stream { (u, s + 1) } else { (u + 1, s) });
        let limits = device.limits();
        need(uniform <= limits.max_dynamic_uniform_buffers_per_pipeline_layout && storage <= limits.max_dynamic_storage_buffers_per_pipeline_layout, "frame-ring bindings within the dynamic offset limits")?;
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("887 exact original material"), bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1])], immediate_size: 0 });
        lap(&mut lt);
        let vs = create_shader_module(device, pair.vertex.payload(), naga::ShaderStage::Vertex, vs_entry)?;
        let ps = create_shader_module(device, pair.fragment.payload(), naga::ShaderStage::Fragment, ps_entry)?;
        laps.modules += lap(&mut lt);
        let mut attrs = pair_attributes(p);
        super::enchant::deform_attributes(&p.vs.identity().path, &mut attrs);
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("887 original map particle pair"),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: &vs, entry_point: Some(vs_entry), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 76, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })] },
            primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState { format: crate::scene_marks::scene_depth_format(device), depth_write_enabled: Some(opaque_depth_write(p.pass)), depth_compare: Some(compare), stencil: Default::default(), bias: Default::default() }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &ps, entry_point: Some(ps_entry), compilation_options: Default::default(), targets: &particle_color_targets(p.pass) }),
            multiview_mask: None,
            cache: None,
        });
        laps.pipelines += lap(&mut lt);
        let soft = pair_uses_soft_depth(&bindings[1]);
        Ok(ShaderPairGpu { pipeline, layouts, bindings, pass: p.pass, transport, billboard: p.billboard, lit: p.lit, soft, dynamic })
    })();
    let errors: Vec<String> = scopes
        .into_iter()
        .rev()
        .filter_map(|sc| crate::map_terrain::pollster_block(sc.pop()))
        .map(|e| e.to_string())
        .collect();
    let built = match built {
        Ok(g) if errors.is_empty() => g,
        Ok(_) => return Err(bad(format!("GPU preparation errors: {errors:?}"))),
        Err(e) if errors.is_empty() => return Err(e),
        Err(e) => return Err(bad(format!("{e}; GPU scope errors: {errors:?}"))),
    };
    if let Some(key) = keep_key && !d2r_assets::stop::requested() {
        pair_keep::gpu_pair_put(device, key, built.clone());
    }
    Ok(built)
}
/// One record's geometry, textures and samplers (moved unchanged from `prepare_at`).
#[allow(clippy::too_many_arguments)]
/// Native05 `ice_source_preview.h` opaqueSource: DepthEnable, DepthWriteMask ALL,
/// LESS_EQUAL (here the scene's own depth convention `compare`); the other passes keep depth read-only.
/// `D2R_ES_ORB=0` keeps the opaque pass read-only as before.
fn opaque_depth_write(pass: ParticlePass) -> bool {
    pass == ParticlePass::Opaque && super::default_mesh::orb_on()
}

/// The soft depth t38 is made after the opaque particle pass, so it holds the depth that pass writes
/// (the town portal's black `portalBack` sphere, `Transparency.Type` 4). A SoftParticles record in front of such a
/// mesh then fades against it, as against any other opaque surface (the portal's open "glow" billboard,
/// SoftnessDistance 3, over the sphere). The soft depth was made before that pass, so the glow lit the inside of the
/// sphere with a hard edge. The original draws mode-4 materials in its opaque main pass (depth EQUAL after its
/// prepass), before the transparent particles that read the linear depth; the exact producer of t38 is UNRESOLVED.
/// Off: `D2R_SOFT_AFTER_OPAQUE=0` (soft depth first, as before).
pub fn soft_after_opaque_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| soft_after_opaque_from(std::env::var(SOFT_AFTER_OPAQUE_ENV).ok().as_deref()))
}
/// The switch of [`soft_after_opaque_on`].
pub const SOFT_AFTER_OPAQUE_ENV: &str = "D2R_SOFT_AFTER_OPAQUE";
/// The decision of [`soft_after_opaque_on`] for a [`SOFT_AFTER_OPAQUE_ENV`] value (`None` = unset).
pub fn soft_after_opaque_from(value: Option<&str>) -> bool {
    value.map_or(true, |v| v.trim() != "0")
}
/// The soft depth waits for the opaque pass (switch on and that pass writes depth).
fn soft_after_opaque() -> bool {
    soft_after_opaque_on() && opaque_depth_write(ParticlePass::Opaque)
}

/// Native05 texture upload for a record with `source-texture-levels.d12`: every stored
/// level of the slot (`MipLevels = count`), RGBA8 storage, the view sRGB for source tag 62 and UNORM otherwise.
/// None: no sidecar, no level for this slot, or `D2R_ES_ORB=0` (the single-mip PNG path).
fn stored_image(device: &wgpu::Device, queue: &wgpu::Queue, rec: &ParticleRecord, slot: usize, shared: &mut SharedResources) -> Result<Option<Arc<ParticleImage>>> {
    use super::default_mesh as dm;
    let Some(bytes) = rec.files.get(dm::LEVELS_SIDECAR).filter(|_| dm::orb_on()) else { return Ok(None) };
    let slots = dm::decode_levels(bytes).map_err(bad)?;
    let Some((tag, levels)) = slots.into_iter().nth(slot).filter(|(_, l)| !l.is_empty()) else { return Ok(None) };
    let key = format!("levels:{tag}:{}", hash(&levels[0].rgba));
    if let Some(i) = shared.images.get(&key) {
        return Ok(Some(i.clone()));
    }
    let srgb = dm::srgb_tag(tag);
    let view_format = if srgb { wgpu::TextureFormat::Rgba8UnormSrgb } else { wgpu::TextureFormat::Rgba8Unorm };
    // The same stored levels already live in another cache of this device.
    let share_key = imageshare::on().then(|| imageshare::levels_key(&key, &levels));
    if let Some(sk) = &share_key {
        let expect = imageshare::Expect { view_format, levels: levels.len() as u32, width: levels[0].width, height: levels[0].height };
        if let Some(i) = imageshare::find(device, sk, Some(expect), &key, shared) {
            return Ok(Some(i));
        }
    }
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("887 sorccold stored source levels"),
        size: wgpu::Extent3d { width: levels[0].width, height: levels[0].height, depth_or_array_layers: 1 },
        mip_level_count: levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        texture_binding_view_dimension: None,
        view_formats: if srgb { &[wgpu::TextureFormat::Rgba8UnormSrgb] } else { &[] },
    });
    for (m, l) in levels.iter().enumerate() {
        let dst = wgpu::TexelCopyTextureInfo { texture: &t, mip_level: m as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All };
        queue.write_texture(dst, &l.rgba, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(l.width * 4), rows_per_image: Some(l.height) }, wgpu::Extent3d { width: l.width, height: l.height, depth_or_array_layers: 1 });
    }
    let view = t.create_view(&wgpu::TextureViewDescriptor { format: Some(view_format), ..Default::default() });
    let i = Arc::new(ParticleImage { view, view_key: view_key(view_format, levels.len() as u32), _texture: t, device: device.clone() });
    if let Some(sk) = &share_key {
        imageshare::register(sk, &i);
    }
    shared.images.insert(key, i.clone());
    Ok(Some(i))
}

fn material_texture_slot(rec: &ParticleRecord, stage: usize, register: u32) -> Result<usize> {
    if stage == 1 && register == 20 {
        need(rec.files.contains_key("source-lit.d12"), "t20 requires a lit particle material")?;
        return Ok(10);
    }
    need((10..20).contains(&register), "original particle texture table; absent soft t38 not invented")?;
    if stage == 0 && register == 13 {
        need(displacement_t13_vs(&rec.vs.2) && rec.files.contains_key("vertex-displacement.d12"), "vertex t13 requires the original VertexDisplacement record")?;
        // packaging puts VertexDisplacement.DisplacementMap at slot 8. Fragment t13 uses AlphaMask at slot 3.
        return Ok(8);
    }
    Ok((register - 10) as usize)
}

/// loadperf direct PVM: upload an original `.texture` directly from CASC as a compressed BCn
/// GPU texture (with full stored mip chain, zero PNG conversion, zero CPU BCn decode).
fn direct_tex_mode_tag(mode: super::DirectTexMode) -> u8 {
    match mode {
        super::DirectTexMode::ParticleUnorm1024 => 0,
        super::DirectTexMode::EnergyShieldSrgb1024 => 1,
        super::DirectTexMode::NativeSourceView => 2,
    }
}

fn direct_bcn_wgpu_format(tag: u16, srgb: bool) -> Result<wgpu::TextureFormat> {
    Ok(match (tag, srgb) {
        (31, false) => wgpu::TextureFormat::Rgba8Unorm,
        (31, true) => wgpu::TextureFormat::Rgba8UnormSrgb,
        (57 | 58, false) => wgpu::TextureFormat::Bc1RgbaUnorm,
        (57 | 58, true) => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
        (61 | 62, false) => wgpu::TextureFormat::Bc3RgbaUnorm,
        (61 | 62, true) => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
        (63, _) => wgpu::TextureFormat::Bc4RUnorm,
        (65, _) => wgpu::TextureFormat::Bc5RgUnorm,
        _ => return Err(bad(format!("unsupported direct BCn texture format tag {tag}"))),
    })
}

fn direct_bcn_image(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    legacy: &Path,
    path: &Path,
    mode: super::DirectTexMode,
    shared: &mut SharedResources,
    laps: &mut GpuTimings,
) -> Result<Arc<ParticleImage>> {
    let rel = path.to_string_lossy().replace('\\', "/");
    let tag = direct_tex_mode_tag(mode);
    let lookup_key = (rel.clone(), tag);
    if let Some(i) = laps.resolved_bcn.get(&lookup_key) {
        laps.pathkey += 1;
        return Ok(i.clone());
    }
    let dedup_id = direct_bcn_identity(&rel);
    let cache_key = format!("casc-bcn:{tag}:{dedup_id}");
    if let Some(i) = shared.images.get(&cache_key) {
        laps.bcn_dedup += 1;
        laps.resolved_bcn.insert(lookup_key, i.clone());
        return Ok(i.clone());
    }
    if let Some(i) = imageshare::find(device, &cache_key, None, &cache_key, shared) {
        laps.shared += 1;
        laps.resolved_bcn.insert(lookup_key, i.clone());
        return Ok(i);
    }
    let mut lt = std::time::Instant::now();
    let parsed = match laps.ahead_bcn.remove(&(dedup_id, tag)) {
        Some(p) => {
            laps.ahead_used += 1;
            p
        }
        None => {
            let bytes = d2r_assets::gamefiles::read_under(legacy, &rel)
                .map_err(|e| bad(format!("direct BCn texture {rel}: {e}")))?;
            laps.read += lap(&mut lt);
            let p = crate::prepared::packaging::direct::parse_particle_texture(&bytes, mode)
                .map_err(|e| bad(format!("direct BCn parse {rel}: {}", e.0)))?;
            laps.decode += lap(&mut lt);
            p
        }
    };
    let format = direct_bcn_wgpu_format(parsed.format_tag, parsed.srgb)?;
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some(&rel),
            size: wgpu::Extent3d { width: parsed.width, height: parsed.height, depth_or_array_layers: 1 },
            mip_level_count: parsed.mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &parsed.data,
    );
    let image = Arc::new(ParticleImage {
        view: texture.create_view(&Default::default()),
        view_key: view_key(format, parsed.mips),
        _texture: texture,
        device: device.clone(),
    });
    imageshare::register(&cache_key, &image);
    shared.images.insert(cache_key, image.clone());
    laps.resolved_bcn.insert(lookup_key, image.clone());
    laps.upload += lap(&mut lt);
    Ok(image)
}

fn native_material_wgpu_format(dxgi: u32) -> Option<wgpu::TextureFormat> {
    match dxgi {
        28 => Some(wgpu::TextureFormat::Rgba8Unorm),
        _ => crate::map_assets::dxgi_format(dxgi).map(|f| f.0),
    }
}

/// A prepared native material texture contains the installed block data, view tag and mip chain.
fn native_material_image(
    device: &wgpu::Device, queue: &wgpu::Queue, path: &Path, shared: &mut SharedResources,
) -> Result<Arc<ParticleImage>> {
    let key = format!("native-material:{}", path.display());
    if let Some(image) = shared.images.get(&key) {
        return Ok(image.clone());
    }
    let source = d2r_assets::texture::read_texture(&super::pack::read_image(path)?)?;
    let dxgi = source.source_view_format()?.dxgi_format();
    let format = native_material_wgpu_format(dxgi)
        .ok_or_else(|| bad(format!("{}: unsupported native mesh material DXGI {dxgi}", path.display())))?;
    let mut blocks = Vec::with_capacity(source.mips.iter().map(|m| m.bytes.len()).sum());
    for mip in &source.mips {
        blocks.extend_from_slice(&mip.bytes);
    }
    let levels = source.mips.len() as u32;
    let texture = device.create_texture_with_data(queue, &wgpu::TextureDescriptor {
        label: path.to_str(), size: wgpu::Extent3d { width: source.width, height: source.height, depth_or_array_layers: 1 },
        mip_level_count: levels, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING, texture_binding_view_dimension: None, view_formats: &[],
    }, wgpu::util::TextureDataOrder::LayerMajor, &blocks);
    let image = Arc::new(ParticleImage {
        view: texture.create_view(&Default::default()), view_key: view_key(format, levels), _texture: texture, device: device.clone(),
    });
    if std::env::var_os("D2R_BESTIARY_DIABLO_MATERIAL_TRACE").is_some() {
        eprintln!("DiabPrison material upload {} {:?} {}x{} mips={} block_bytes={} block_sha256={}",
            path.display(), format, source.width, source.height, levels, blocks.len(), hash(&blocks));
    }
    shared.images.insert(key, image.clone());
    Ok(image)
}

fn material_sampler(rec: &ParticleRecord, register: u32) -> Result<(u32, u32)> {
    let bytes = rec.files.get("samplers.d12").ok_or_else(|| bad("original sampler source absent"))?;
    need(bytes.len() == 44 && &bytes[..8] == b"D2SAMP01", "exact source sampler policy")?;
    let anisotropy = u32_at(bytes, 8)?;
    let slot = [0, 5, 6, 7, 8, 9, 10, 1].iter().position(|s| *s == register).ok_or_else(|| bad("original VS/PS sampler missing source policy"))?;
    let address = u32_at(bytes, 12 + slot * 4)?;
    need([1, 2, 4, 8, 16].contains(&anisotropy) && [1, 3].contains(&address), "actual original sampler address/anisotropy")?;
    Ok((anisotropy, address))
}

fn record_gpu(device: &wgpu::Device, queue: &wgpu::Queue, effect: &ParticleEffect, r: usize, pair: usize, bindings: &[Vec<BindingManifestEntry>; 2], lit: bool, shared: &mut SharedResources, ahead: &mut AheadImages, laps: &mut GpuTimings) -> Result<RecordGpu> {
    let rec = &effect.records[r];
    let (vb, ib) = &effect.geometry[r];
    let mut lt = std::time::Instant::now();
    let gk = (vb.clone(), ib.clone()); // exact byte key, no hash per record
    let (vertex, index) = shared
        .geometry
        .entry(gk)
        .or_insert_with(|| {
            (
                Arc::new(device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("887 shared original native VFX76"), contents: vb, usage: wgpu::BufferUsages::VERTEX })),
                Arc::new(device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("887 shared original indices"), contents: ib, usage: wgpu::BufferUsages::INDEX })),
            )
        })
        .clone();
    laps.geometry += lap(&mut lt);
        let mut tex = BTreeMap::new();
        let mut smp = BTreeMap::new();
        for (stage, rows) in bindings.iter().enumerate() {
            for b in rows {
                match b.class {
                    RegisterClass::ShaderResource if matches!(b.resource, K::Texture { .. }) && b.register != 38 && !(lit && b.register >= 34) => {
                        let slot = material_texture_slot(rec, stage, b.register)?;
                        // The accepted orb's stored levels and source view (default_mesh).
                        let path = effect.textures[r].get(slot)
                            .ok_or_else(|| bad(format!("missing particle texture t{}", b.register)))?;
                        let image = if let Some(direct) = &effect.direct_pvm {
                            let mode = direct.templates.get(r).map_or(super::DirectTexMode::ParticleUnorm1024, |t| t.texture_mode(slot));
                            direct_bcn_image(device, queue, &direct.legacy, path, mode, shared, laps)?
                        } else if path.extension().is_some_and(|ext| ext == "texture") {
                            native_material_image(device, queue, path, shared)?
                        } else if let Some(image) = stored_image(device, queue, rec, slot, shared)? {
                            image
                        } else {
                            lap(&mut lt);
                            if fast_lookup_on()
                                && let Some(i) = laps.resolved.get(path.as_os_str())
                            {
                                laps.pathkey += 1;
                                laps.read += lap(&mut lt);
                                i.clone()
                            } else {
                            // prep B12 (1a): the decode made ahead for this path, else read here.
                            let (k, early, bytes) = match ahead.take(path.as_os_str()) {
                                Some((k, Some(px), _)) => {
                                    // The later records of this path find the image by its key without a read
                                    pathkey::note(path, &k, Some((px.width, px.height)), &mut laps.stamped);
                                    (k, Some(px), None)
                                }
                                Some((k, None, ext)) => {
                                    pathkey::note(path, &k, ext, &mut laps.stamped);
                                    if shared.images.contains_key(&k) {
                                        (k, None, None)
                                    } else {
                                        let fresh_start = std::time::Instant::now();
                                        let bytes = super::pack::read_image(path)?;
                                        laps.fresh.0 += 1;
                                        laps.fresh.1 += fresh_start.elapsed().as_secs_f64() * 1e3;
                                        (k, None, Some(bytes))
                                    }
                                }
                                // A known, unchanged path finds its image without a read.
                                None => match pathkey::known(path, &mut laps.stamped).and_then(|(k, extent)| {
                                    if shared.images.contains_key(&k) {
                                        return Some((k, false));
                                    }
                                    let (w, h) = extent?;
                                    imageshare::find(device, &k, Some(imageshare::png_expect(w, h)), &k, shared).map(|_| (k, true))
                                }) {
                                    Some((k, kept)) => {
                                        laps.pathkey += 1;
                                        laps.shared += usize::from(kept); // imageshare: an image kept on the device, found by its path
                                        (k, None, None)
                                    }
                                    None => {
                                        let fresh_start = std::time::Instant::now();
                                        let bytes = super::pack::read_image(path)?;
                                        let k = hash(&bytes);
                                        laps.fresh.0 += 1;
                                        laps.fresh.1 += fresh_start.elapsed().as_secs_f64() * 1e3;
                                        pathkey::note(path, &k, imageshare::png_extent(&bytes), &mut laps.stamped);
                                        (k, None, Some(bytes))
                                    }
                                },
                            };
                            laps.read += lap(&mut lt);
                            // The extent from the decode made ahead or the PNG header.
                            let reused = if shared.images.contains_key(&k) || !imageshare::on() {
                                None
                            } else {
                                let extent = early.as_ref().map(|px| (px.width, px.height)).or_else(|| bytes.as_deref().and_then(imageshare::png_extent));
                                extent.and_then(|(w, h)| imageshare::find(device, &k, Some(imageshare::png_expect(w, h)), &k, shared))
                            };
                            let resolved = if let Some(i) = shared.images.get(&k) {
                                if reused.is_some() {
                                    laps.shared += 1; // imageshare: reused, not decoded or uploaded again
                                }
                                i.clone()
                            } else {
                                let px = match (early, bytes) {
                                    (Some(px), _) => {
                                        laps.ahead_used += 1;
                                        px
                                    }
                                    (None, Some(bytes)) => decode_texture_pixels(&bytes)?,
                                    (None, None) => unreachable!("a path is decoded ahead, read here or found by its key (pathkey)"),
                                };
                                laps.decode += lap(&mut lt);
                                let t = device.create_texture(&wgpu::TextureDescriptor { label: Some("887 shared original single-mip PNG"), size: wgpu::Extent3d { width: px.width, height: px.height, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] });
                                queue.write_texture(t.as_image_copy(), &px.rgba, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(px.width * 4), rows_per_image: Some(px.height) }, t.size());
                                let i = Arc::new(ParticleImage { view: t.create_view(&Default::default()), view_key: view_key(t.format(), t.mip_level_count()), _texture: t, device: device.clone() });
                                imageshare::register(&k, &i);
                                shared.images.insert(k, i.clone());
                                laps.upload += lap(&mut lt);
                                i
                            };
                            if fast_lookup_on() {
                                laps.resolved.insert(path.as_os_str().to_os_string(), resolved.clone());
                            }
                            resolved
                            }
                        };
                        // The pooled record keys textures by binding number. Both stages can share
                        // 45 for this shader only when their original material images agree.
                        if stage == 1 && b.register == 13 && displacement_t13_vs(&rec.vs.2) {
                            need(tex.get(&b.binding).is_none_or(|vs| Arc::ptr_eq(vs, &image)), "vertex and fragment t13 resolve to different images")?;
                        }
                        tex.insert(b.binding, image);
                    }
                    RegisterClass::Sampler if b.register == 3 || (lit && b.register == 4) => {}
                    RegisterClass::Sampler => {
                        let (anisotropy, address) = material_sampler(rec, b.register)?;
                        let s = shared
                            .samplers
                            .entry((anisotropy, address))
                            .or_insert_with(|| {
                                let a = if address == 1 { wgpu::AddressMode::Repeat } else { wgpu::AddressMode::ClampToEdge };
                                Arc::new(device.create_sampler(&wgpu::SamplerDescriptor { label: Some("887 original sampler incl VS s0"), address_mode_u: a, address_mode_v: a, address_mode_w: a, mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, mipmap_filter: wgpu::MipmapFilterMode::Linear, lod_max_clamp: 16., anisotropy_clamp: anisotropy as u16, ..Default::default() }))
                            })
                            .clone();
                        smp.insert(b.binding, s);
                    }
                    _ => {}
                }
            }
        }
        if bindings[1].iter().any(|b| b.register == 38) {
            need(rec.soft_distance().is_some(), "t38 only for original source-soft11 records")?;
        }
    Ok(RecordGpu { pair, group_key: Default::default(), vertex, index, count: (ib.len() / 4) as u32, textures: tex, samplers: smp })
}
/// The cast builder's result: (pairs built there, records, new images, ms).
/// + the builder's shared objects (kept only by the opt-in preload).
type DeferredOut = std::result::Result<(Vec<(usize, ShaderPairGpu)>, BTreeMap<(String, usize), RecordGpu>, usize, f64, SharedResources), String>;
struct Deferred {
    keys: BTreeSet<String>,
    job: Option<crate::host_jobs::Job<DeferredOut>>,
    started: std::time::Instant,
    /// The effects arrive one at a time; `None` = one build (off).
    stream: Option<stream::Stream>,
    /// A late build ([`MapParticlesGpu::add_late`]): its pairs, for the builds after it to share.
    late: Option<Arc<std::sync::OnceLock<NewPairs>>>,
    /// No pair of this build has this number or a later one.
    end: usize,
}
/// The pairs a late build adds to [`Known`].
type NewPairs = Vec<((String, String), (usize, ParticlePass, bool, bool))>;
fn new_pairs(effects: &BTreeMap<String, Arc<ParticleEffect>>, base: usize, known: &Known) -> Result<NewPairs> {
    let (unique, _) = late_unique(effects, base, known)?;
    Ok(unique.into_iter().enumerate().map(|(i, rec)| (pair_key(rec), (base + i, particle_pass(rec), rec.billboard(), rec.files.contains_key("vertex-colors.d12")))).collect())
}
/// The particles GPU closes with its world while the streamed cast builder
/// still runs (it did at every Bestiary check teardown, r9-r11: no summary line). Dropping the stream cancels the
/// builder (`stream`, checked before each pair and record); the close then waits up to
/// [`DEFERRED_STOP_WAIT`] for it to end, so it does not keep building on a closed world through the next open or
/// the process exit. A builder still inside one pipeline after that is left to finish it (reported, never killed).
impl Drop for Deferred {
    fn drop(&mut self) {
        let Some(stream) = self.stream.take() else { return };
        drop(stream);
        let Some(job) = self.job.as_ref() else { return };
        if matches!(job, crate::host_jobs::Job::Attached { .. }) { return; } // The host joins after dropping frame receivers.
        if !stream::cancel_enabled() {
            println!("906 cast stream: the particles GPU closed {:.0} ms after the build started; the builder {} ({}=0: not cancelled)", self.started.elapsed().as_secs_f64() * 1e3, if job.is_finished() { "had ended" } else { "runs on detached" }, stream::CANCEL_ENV);
            return;
        }
        let t = std::time::Instant::now();
        while !job.is_finished() && t.elapsed() < DEFERRED_STOP_WAIT {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let (ms, done) = (t.elapsed().as_secs_f64() * 1e3, job.is_finished());
        println!("906 cast stream: the particles GPU closed {:.0} ms after the build started; the builder {} after {ms:.0} ms", self.started.elapsed().as_secs_f64() * 1e3, if done { "stopped" } else { "is still in its current pipeline (left to finish it)" });
    }
}
/// How long a closing particles GPU waits for its cancelled cast builder.
const DEFERRED_STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// The cast effects' pairs and records, on their thread (own error scopes).
#[allow(clippy::too_many_arguments)]
fn build_deferred(device: &wgpu::Device, queue: &wgpu::Queue, effects: BTreeMap<String, Arc<ParticleEffect>>, jobs: Vec<((String, usize), usize)>, to_build: BTreeMap<usize, ShaderPair>, known: BTreeMap<usize, ([Vec<BindingManifestEntry>; 2], bool)>, compare: wgpu::CompareFunction, shared: SharedResources, ahead: AheadImages) -> DeferredOut {
    build_registration(device, queue, effects, jobs, to_build, known, compare, shared, ahead, None)
}

#[allow(clippy::too_many_arguments)]
fn build_registration(device: &wgpu::Device, queue: &wgpu::Queue, effects: BTreeMap<String, Arc<ParticleEffect>>, jobs: Vec<((String, usize), usize)>, to_build: BTreeMap<usize, ShaderPair>, known: BTreeMap<usize, ([Vec<BindingManifestEntry>; 2], bool)>, compare: wgpu::CompareFunction, mut shared: SharedResources, mut ahead: AheadImages, immediate: Option<&crate::host_jobs::WorkerOwner>) -> DeferredOut {
    let mut prepared = match immediate {
        Some(owner) => pipes::build_immediate(device, &to_build, compare, owner).map_err(|e| e.to_string())?,
        None => BTreeMap::new(),
    };
    let stopped = || immediate.is_some_and(|o| d2r_assets::stop::requested() || o.closed());
    let t = std::time::Instant::now();
    let n0 = shared.images.len();
    let scopes = [device.push_error_scope(wgpu::ErrorFilter::Validation), device.push_error_scope(wgpu::ErrorFilter::OutOfMemory), device.push_error_scope(wgpu::ErrorFilter::Internal)];
    let r = (|| -> Result<_> {
        let mut laps = GpuTimings::default();
        let mut bind = known;
        let mut built = Vec::new();
        for (i, p) in &to_build {
            need(!stopped(), d2r_assets::stop::STOPPED)?;
            let g = match prepared.remove(i) {
                Some(gpu) => gpu,
                None => pair_gpu(device, p, compare, &mut laps)?,
            };
            bind.insert(*i, (g.bindings.clone(), g.lit));
            built.push((*i, g));
        }
        let mut records = BTreeMap::new();
        for ((key, r), pair) in jobs {
            need(!stopped(), d2r_assets::stop::STOPPED)?;
            let (b, lit) = bind.get(&pair).ok_or_else(|| bad("cast record pair absent"))?;
            let rg = record_gpu(device, queue, &effects[&key], r, pair, b, *lit, &mut shared, &mut ahead, &mut laps)?;
            records.insert((key, r), rg);
        }
        Ok((built, records, laps.shared))
    })();
    let errors = scopes.into_iter().rev().filter_map(|s| crate::map_terrain::pollster_block(s.pop())).map(|e| e.to_string()).collect::<Vec<_>>();
    match r {
        Err(e) => Err(format!("{e}; GPU scope cleanup={errors:?}")),
        Ok(_) if !errors.is_empty() => Err(format!("GPU preparation errors: {errors:?}")),
        // imageshare: images reused from another live cache are not new (off: 0).
        Ok((built, records, reused)) => Ok((built, records, (shared.images.len() - n0).saturating_sub(reused), t.elapsed().as_secs_f64() * 1e3, shared)),
    }
}
/// Streamed effects into the GPU state. A late pair index past the start's pairs grows
/// the list. As [`MapParticlesGpu::late_done`] checks for a whole late build, an effect with a lit pair
/// without the start's lit inputs, or a soft pair without its soft depth, is WITHHELD (one line); a record whose pair
/// is not built (its effect withheld or failed) is not taken, so a draw of it counts as withheld. `false`: one was withheld.
fn absorb_chunks(pairs: &mut Vec<Option<ShaderPairGpu>>, records: &mut RecordTable, lit: bool, soft: bool, chunks: Vec<stream::Chunk>) -> bool {
    let mut all = true;
    for (key, r) in chunks {
        let Ok((built, recs)) = r else { continue };
        let lit_missing = !lit && built.iter().any(|(_, g)| g.lit);
        let soft_missing = !soft && built.iter().any(|(_, g)| g.bindings[1].iter().any(|r| r.register == 38 && matches!(r.resource, K::Texture { .. })));
        if lit_missing || soft_missing {
            println!("906 particles: cast effect {key} WITHHELD (a {} pair, and the start catalogue prepared no {} inputs)", if lit_missing { "lit" } else { "soft" }, if lit_missing { "lit" } else { "soft depth" });
            all = false;
            continue;
        }
        for (i, g) in built {
            if pairs.len() <= i {
                pairs.resize_with(i + 1, || None);
            }
            pairs[i] = Some(g);
        }
        records.extend(recs.into_iter().filter(|(_, rg)| pairs.get(rg.pair).is_some_and(|p| p.is_some())));
    }
    all
}
/// `D2R_CAST_LATE_STREAM=0` builds the late effects in one block as before.
pub fn late_stream_on() -> bool {
    std::env::var("D2R_CAST_LATE_STREAM").map_or(true, |v| v.trim() != "0")
}
/// castbg: the builder of effects added after the first frame (their count, the
/// pair index they start at, the thread, when it started).
struct Late {
    keys: usize,
    base: usize,
    /// As [`Deferred::end`].
    end: usize,
    job: crate::host_jobs::Job<DeferredOut>,
    started: std::time::Instant,
    /// Set when the particles GPU closes ([`late_pairs_until`]).
    _cancel: CancelOnDrop,
}
/// Sets its flag when dropped.
struct CancelOnDrop(Arc<std::sync::atomic::AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
    }
}
/// castbg: translation threads of a late build (AUTHORED host value, background work on
/// at most 2 workers at background priority, so the frame keeps the 60 fps at 4K minimum).
pub const LATE_WORKERS: usize = 2;
/// prep prefetch: `D2R_LATE_WORKERS` = 1..16 overrides [`LATE_WORKERS`]
/// for the late build and its prefetch (host measurement of 2 against 4 workers; no output byte depends on it).
pub fn late_workers() -> usize {
    std::env::var("D2R_LATE_WORKERS").ok().and_then(|v| v.trim().parse::<usize>().ok()).filter(|n| (1..=16).contains(n)).unwrap_or(LATE_WORKERS)
}
/// The start's pairs a late build reuses: (VS, PS) digest -> (index, pass, billboard, painted).
pub(super) type Known = BTreeMap<(String, String), (usize, ParticlePass, bool, bool)>;
/// castbg: the late build's unique new pairs (first record of each, in effect and record order;
/// pair `i` gets profile index `base + i`) and every record's pair index. A record whose pair the
/// start already built uses that pair (`known`), as one start with all effects numbers them
/// ([`pair_order`]). Shared by [`late_pairs`] and the prefetch (`castbg`), so both number
/// the pairs alike.
pub(super) fn late_unique<'a>(effects: &'a BTreeMap<String, Arc<ParticleEffect>>, base: usize, known: &Known) -> Result<(Vec<&'a ParticleRecord>, BTreeMap<(String, usize), usize>)> {
    let mut by_sha = BTreeMap::<(String, String), usize>::new();
    let mut unique: Vec<&ParticleRecord> = Vec::new();
    let mut of_record = BTreeMap::new();
    for (key, e) in effects {
        for (r, rec) in e.records.iter().enumerate() {
            let sha = pair_key(rec);
            if let Some(&(i, pass, billboard, painted)) = known.get(&sha) {
                need(pass == particle_pass(rec) && billboard == rec.billboard() && painted == rec.files.contains_key("vertex-colors.d12"), "one source material state and one vertex input layout for each original shader pair")?;
                of_record.insert((key.clone(), r), i);
                continue;
            }
            let i = *by_sha.entry(sha).or_insert_with(|| {
                unique.push(rec.as_ref());
                unique.len() - 1
            });
            of_record.insert((key.clone(), r), base + i);
        }
    }
    Ok((unique, of_record))
}
/// castbg: the unique pairs of `effects` (profiles `map-particles/pair<base + i>`, unique in the
/// process, numbered by [`late_unique`]), translated on [`late_workers`] background threads.
/// Every failure fails the late build (these are cast effects: no orb withholding).
/// prep prefetch: translations the prefetch made for exactly this numbering are taken over
/// (same function, same index, same digests); only the rest is translated here.
fn late_pairs(effects: &BTreeMap<String, Arc<ParticleEffect>>, repo: &Path, base: usize, known: &Known) -> Result<(Vec<ShaderPair>, BTreeMap<(String, usize), usize>)> {
    late_pairs_until(effects, repo, base, known, &std::sync::atomic::AtomicBool::new(false))
}
/// [`late_pairs`] that takes no further pair once `cancel` is set (its particles GPU closed) and
/// then fails as a stopped build does. Measured (GPU result, join bench b43-W1): with the late pairs missing from the
/// translation cache, a world closed 1 s after its join waited for 72 pair translations (more than 40 s, about 150
/// translator processes); the close joins this thread.
fn late_pairs_until(effects: &BTreeMap<String, Arc<ParticleEffect>>, repo: &Path, base: usize, known: &Known, cancel: &std::sync::atomic::AtomicBool) -> Result<(Vec<ShaderPair>, BTreeMap<(String, usize), usize>)> {
    let (unique, of_record) = late_unique(effects, base, known)?;
    let shas: Vec<(String, String)> = unique.iter().map(|rec| (rec.vs.2.clone(), rec.ps.2.clone())).collect();
    let ahead = super::castbg::take_prefetch(base, &shas);
    let todo: Vec<usize> = (0..unique.len()).filter(|i| !ahead.contains_key(i)).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(ahead);
    let cache = super::pair_cache::current();
    let cache = cache.as_deref();
    std::thread::scope(|s| {
        for _ in 0..late_workers().min(todo.len()) {
            s.spawn(|| {
                super::castbg::background_thread();
                loop {
                    if d2r_assets::stop::requested() || cancel.load(std::sync::atomic::Ordering::Acquire) {
                        break;
                    }
                    let Some(&i) = todo.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) else { break };
                    let rec = unique[i];
                    let t = translate_pair(repo, rec, base + i, cache);
                    done.lock().unwrap_or_else(|p| p.into_inner()).insert(i, t);
                }
            });
        }
    });
    super::pair_cache::flush_after_catalogue();
    let mut done = done.into_inner().unwrap_or_else(|p| p.into_inner());
    let mut pairs = Vec::with_capacity(unique.len());
    for (i, rec) in unique.iter().enumerate() {
        let t = done.remove(&i).ok_or_else(|| bad(d2r_assets::stop::STOPPED))?;
        pairs.push(late_pair(rec, t)?);
    }
    for ((key, r), &i) in &of_record {
        let rec = &effects[key].records[*r];
        let Some(p) = i.checked_sub(base).map(|i| &pairs[i]) else { continue };
        need(p.pass == particle_pass(rec) && p.billboard == rec.billboard() && p.painted == rec.files.contains_key("vertex-colors.d12"), "one source material state and one vertex input layout for each original shader pair")?;
    }
    Ok((pairs, of_record))
}
/// The late pair of `rec` from its translation (the first failed step is the error).
fn late_pair(rec: &ParticleRecord, t: TranslatedPair) -> Result<ShaderPair> {
    let (vs, ps) = (t.vs?, t.ps?);
    let (_cv, cp) = match t.callers.expect("callers follow valid sources") {
        (Ok(cv), Ok(cp)) => (cv, cp),
        (Err(e), _) | (_, Err(e)) => return Err(e),
    };
    let prepared = t.prepared.expect("preparation follows valid callers").map_err(|e| bad(format!("original pair {}/{} controlled-stage gap: {e}", &rec.vs.2[..12], &rec.ps.2[..12])))?;
    let lit = cp.resources.iter().any(|r| r.class == RegisterClass::ConstantBuffer && r.register == 1);
    Ok(ShaderPair { vs, ps, prepared, pass: particle_pass(rec), billboard: rec.billboard(), lit, painted: rec.files.contains_key("vertex-colors.d12"), validated: t.validated })
}
/// Whether a streamed late build hands its untranslated pairs to the stream's
/// pool (on unless `D2R_CAST_PAIRS_LAZY=0`).
pub fn lazy_pairs_on() -> bool {
    pipes::lazy_on()
}
/// The late pairs `0..n` in the stream's first-use order: the effects in the stream's order
/// (`classpre::order`: the hero's class, the shared ones, the rest), their records in order.
pub(super) fn late_first_use(repo: &Path, effects: &BTreeMap<String, Arc<ParticleEffect>>, of_record: &BTreeMap<(String, usize), usize>, base: usize, n: usize) -> Vec<usize> {
    let (order, _, _) = classpre::order(repo, &effects.keys().cloned().collect());
    let mut seen = BTreeSet::new();
    let mut out: Vec<usize> = Vec::with_capacity(n);
    for key in order {
        let Some(e) = effects.get(&key) else { continue };
        for r in 0..e.records.len() {
            if let Some(i) = of_record.get(&(key.clone(), r)).and_then(|i| i.checked_sub(base)).filter(|i| *i < n && seen.insert(*i)) {
                out.push(i);
            }
        }
    }
    out.extend((0..n).filter(|i| !seen.contains(i)));
    out
}
/// What [`late_pairs_lazy`] returns: the pairs translated already (by index), the translations to make (by
/// index), every record's pair index.
type LazyPairs = (BTreeMap<usize, ShaderPair>, BTreeMap<usize, pipes::Later>, BTreeMap<(String, usize), usize>);
/// [`late_pairs`] for a streamed late build that does not wait for the translations: the pairs the
/// prefetch has translated so far are taken (it is told to stop after the pairs it is working on), every other pair
/// is returned as its translation to make (the very same [`translate_pair`] call with the same index), which the
/// stream's pool runs in first-use order. The check that the records of one pair agree in pass, billboard and
/// vertex layout runs here, on the records (it needs no translation). A failed pair fails the effects that use it.
fn late_pairs_lazy(effects: &BTreeMap<String, Arc<ParticleEffect>>, repo: &Path, base: usize, known: &Known) -> Result<LazyPairs> {
    let (unique, _) = late_unique(effects, base, known)?;
    let shas: Vec<(String, String)> = unique.iter().map(|rec| (rec.vs.2.clone(), rec.ps.2.clone())).collect();
    late_pairs_from(effects, repo, base, |i, _| format!("map-particles/pair{i}"), known, super::castbg::take_prefetch_now(base, &shas))
}
/// [`late_pairs_lazy`] with the translations made `ahead`; `profile` names pair `i`.
fn late_pairs_from(effects: &BTreeMap<String, Arc<ParticleEffect>>, repo: &Path, base: usize, profile: impl Fn(usize, &ParticleRecord) -> String, known: &Known, mut ahead: BTreeMap<usize, TranslatedPair>) -> Result<LazyPairs> {
    let (unique, of_record) = late_unique(effects, base, known)?;
    for ((key, r), &i) in &of_record {
        let rec = &effects[key].records[*r];
        let Some(first) = i.checked_sub(base).map(|i| unique[i]) else { continue };
        need(particle_pass(first) == particle_pass(rec) && first.billboard() == rec.billboard() && first.files.contains_key("vertex-colors.d12") == rec.files.contains_key("vertex-colors.d12"), "one source material state and one vertex input layout for each original shader pair")?;
    }
    // The first record of each pair, shared with its translation.
    let mut first: BTreeMap<usize, Arc<ParticleRecord>> = BTreeMap::new();
    for (key, e) in effects {
        for (r, rec) in e.records.iter().enumerate() {
            if let Some(i) = of_record.get(&(key.clone(), r)).and_then(|i| i.checked_sub(base)) {
                first.entry(i).or_insert_with(|| rec.clone());
            }
        }
    }
    let cache = super::pair_cache::current();
    let (mut ready, mut later) = (BTreeMap::new(), BTreeMap::<usize, pipes::Later>::new());
    for i in 0..unique.len() {
        let rec = first.get(&i).cloned().ok_or_else(|| bad("late pair without a record"))?;
        match ahead.remove(&i).map(|t| late_pair(&rec, t)) {
            Some(Ok(p)) => {
                ready.insert(base + i, p);
            }
            Some(Err(e)) => {
                let e = e.to_string();
                later.insert(base + i, Box::new(move || Err(bad(e))));
            }
            None => {
                let (repo, cache, profile) = (repo.to_path_buf(), cache.clone(), profile(base + i, &rec));
                later.insert(base + i, Box::new(move || late_pair(&rec, translate_pair_as(&repo, &rec, base + i, profile, cache.as_deref()))));
            }
        }
    }
    Ok((ready, later, of_record))
}
/// prep #1a: [`MapParticlesGpu`] without its soft depth view; made before the scene's depth target exists
/// (on the prewarm thread) and finished in `Scene::new` with [`Core::finish`].
pub struct Core {
    gpu: MapParticlesGpu,
    needs_soft: bool,
    compare: wgpu::CompareFunction,
}
impl Core {
    pub fn compare(&self) -> wgpu::CompareFunction {
        self.compare
    }
    fn preview_assets(&self, device: &wgpu::Device, source: &Arc<PreviewSources>) -> Arc<PreviewGpuAssets> {
        Arc::new(PreviewGpuAssets {
            source: Arc::downgrade(source),
            device: device.clone(),
            compare: self.compare,
            pairs: self.gpu.pairs.clone(),
            records: self.gpu.records.clone(),
            shared: self.gpu.shared.clone(),
            needs_soft: self.needs_soft,
            any_lit: self.gpu.lit.is_some(),
            payload_bytes: self.gpu.shared.payload_bytes(),
        })
    }
    pub fn extent(&self) -> [u32; 2] {
        self.gpu.extent
    }
    /// The soft depth view t38 over the scene's `depth` (when a pair binds it); refuses a projection whose depth
    /// compare differs from the one the pipelines were built with.
    pub fn finish(self, device: &wgpu::Device, depth: &wgpu::TextureView, projection: &M4) -> Result<MapParticlesGpu> {
        let compare = crate::map_terrain::depth_convention(projection)?.compare();
        need(compare == self.compare, &format!("particle pipelines built with depth compare {:?}, scene projection needs {compare:?}", self.compare))?;
        let mut gpu = self.gpu;
        if self.needs_soft {
            let scopes = [device.push_error_scope(wgpu::ErrorFilter::Validation), device.push_error_scope(wgpu::ErrorFilter::OutOfMemory), device.push_error_scope(wgpu::ErrorFilter::Internal)];
            let soft = SoftDepth::prepare(device, depth, projection, gpu.extent);
            let errors = scopes.into_iter().rev().filter_map(|s| crate::map_terrain::pollster_block(s.pop())).map(|e| e.to_string()).collect::<Vec<_>>();
            gpu.soft = Some(soft.map_err(|e| bad(format!("first_error={e}; GPU scope cleanup={errors:?}")))?);
            need(errors.is_empty(), &format!("map particle soft depth errors: {errors:?}"))?;
        }
        // The reduced levels' targets over the scene depth.
        if let Some(t) = gpu.transp.as_ref() {
            let targets = t.targets(device, depth, gpu.extent);
            gpu.transp.as_mut().unwrap().targets = Some(targets);
        }
        Ok(gpu)
    }
}

/// Bestiary particle programs and read-only record buffers, without an output extent,
/// depth view or any of the simulation and per-frame render state.
pub struct PreviewGpuAssets {
    source: std::sync::Weak<PreviewSources>,
    device: wgpu::Device,
    compare: wgpu::CompareFunction,
    pairs: Vec<Option<ShaderPairGpu>>,
    records: RecordTable,
    shared: SharedResources,
    needs_soft: bool,
    any_lit: bool,
    payload_bytes: u64,
}

impl PreviewGpuAssets {
    pub fn same_configuration(&self, other: &Self) -> bool {
        self.device == other.device && self.source.ptr_eq(&other.source) && self.compare == other.compare
    }

    /// Logical bytes for retained vertex/index buffers and texture mips.
    pub fn payload_bytes(&self) -> u64 { self.payload_bytes }

    pub fn matches(
        &self, device: &wgpu::Device, source: &Arc<PreviewSources>, projection: &M4,
    ) -> bool {
        self.device == *device && self.source.ptr_eq(&Arc::downgrade(source))
            && crate::map_terrain::depth_convention(projection).is_ok_and(|depth| depth.compare() == self.compare)
    }
}

/// Extent-bound particle resources waiting for the scene's WM1 resize commit.
pub struct PreparedParticleResize {
    soft: Option<SoftDepth>,
    sum: wgpu::Texture,
    reveal: wgpu::Texture,
    add: wgpu::Texture,
    sum_view: wgpu::TextureView,
    reveal_view: wgpu::TextureView,
    add_view: wgpu::TextureView,
    resolve: WeightedResolve,
    extent: [u32; 2],
    transp: Option<transp::Targets>,
}

pub struct MapParticlesGpu {
    pub receipt: serde_json::Value,
    /// `None` = a cast-only pair whose builder thread has not delivered it yet.
    pairs: Vec<Option<ShaderPairGpu>>,
    records: RecordTable,
    soft: Option<SoftDepth>,
    lit: Option<LitResources>,
    _sum: wgpu::Texture,
    _reveal: wgpu::Texture,
    _add: wgpu::Texture,
    sum_view: wgpu::TextureView,
    reveal_view: wgpu::TextureView,
    add_view: wgpu::TextureView,
    resolve: WeightedResolve,
    /// The frame ring, its CPU bytes, the vertex ring (buffer, capacity) and the shared groups.
    ring: Option<Ring>,
    cpu: RingCpu,
    vb: Option<(wgpu::Buffer, u64)>,
    groups: GroupTable,
    groups_created: u64,
    /// The transport binding 127 (draw first instance 0) of every slot: one constant 16-byte
    /// buffer for all, created at preparation (was one per slot, created on the frame thread).
    zero: wgpu::Buffer,
    /// 900e: retired GPU buffers, released off the frame thread by the host (`take_released`).
    released: Vec<wgpu::Buffer>,
    /// Effects whose zero-area plane quads were reported (one line per effect).
    zero_area_reported: BTreeSet<String>,
    /// B10b: (effect, record) refused in the previous frame (episode start = refused now, not then).
    refused_prev: BTreeSet<(String, usize)>,
    refused_episodes: u64,
    frame_items: Vec<Item>,
    /// 923: output extent (targets, viewports, soft-particle b3 reciprocal).
    extent: [u32; 2],
    /// The cast effects' builder thread.
    deferred: Option<Deferred>,
    first_use: first_use::Lanes,
    /// castbg (P2): effects added after the first frame ([`MapParticlesGpu::add_late`]).
    late: Option<Late>,
    /// castbg: the start's pairs by (VS, PS) digest (index, pass, billboard, painted), reused by late effects.
    known: BTreeMap<(String, String), (usize, ParticlePass, bool, bool)>,
    /// castbg: the start's shared images, samplers and geometry (late effects reuse them: one copy in VRAM).
    shared: SharedResources,    /// The frame's profile exposure for VS b10[0].x (None = the former constant 1).
    exposure: Option<f32>,
    /// batch: open batches by (instance, shared group id, pass), this frame's batches and placed batches, their SoA
    /// stream and index bytes, and the stream / index rings (buffer, capacity).
    open: BTreeMap<(u64, usize, u8, u64), usize>,
    batches: Vec<Pending>,
    ribbons: RibbonQueue,
    placed: Vec<Placed>,
    bstream: Vec<u8>,
    bib: Vec<u8>,
    gstream: Option<(wgpu::Buffer, u64)>,
    gib: Option<(wgpu::Buffer, u64)>,
    /// The batch group-0 cache of the split update (`pcpu::Cache`).
    pcpu: pcpu::Cache,
    /// Held cast effects of the opt-in class-aware preload (off: empty).
    class: classpre::Pre,
    /// The reduced-resolution levels below Ultra Transparency Quality (None = the former path).
    transp: Option<transp::Transp>,
    /// The cast path's original liquid receiver (drawn in the weighted pass).
    liquid: super::liquid::Receiver,
}
/// 887c: shared inputs of the original lit (POPCORN_LIGHTING) particle PS.
struct LitResources {
    env: wgpu::Buffer,
    lights: [wgpu::Buffer; 3],
    _zero: wgpu::Texture,
    zero3d: wgpu::TextureView,
    volume_sampler: wgpu::Sampler,
    images: Option<[(String, wgpu::TextureView); 2]>,
    camera_rows: Option<[u8; 208]>,
    light: Option<crate::map_lights::LightGrid>,
    /// The scene's tiled writer fills `lights` (see `light_buffers`).
    tiled: bool,
    /// `lights` are the scene's shared buffers (`use_light_buffers`): the one-cell pack must never write them.
    shared: bool,
}
impl LitResources {
    fn prepare(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let buf = |label, size| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let env = device.create_buffer(&wgpu::BufferDescriptor { label: Some("887c lit environment PS CB0/CB1/CB10"), size: LIT_ENV_BYTES, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        // T4 / t5 hold the 32 x 20 tiles; the one-cell pack uses their first row.
        let lights = [buf("887c light grid t4", crate::map_lights::TILED_T4_BYTES), buf("887c light grid t5", crate::map_lights::TILED_T5_BYTES), buf("887c light grid t8", T8_ELEMENTS * 16)];
        let zero = device.create_texture(&wgpu::TextureDescriptor { label: Some("887c unobserved light volume (zero)"), size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D3, format: wgpu::TextureFormat::Rgba16Float, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] });
        queue.write_texture(zero.as_image_copy(), &[0u8; 8], wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(8), rows_per_image: Some(1) }, zero.size());
        let zero3d = zero.create_view(&Default::default());
        let volume_sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("887c unobserved volume sampler s4"), ..Default::default() });
        Self { env, lights, _zero: zero, zero3d, volume_sampler, images: None, camera_rows: None, light: None, tiled: false, shared: false }
    }
}
/// 887c: the lit PS pages of one environment bank (whole 28x1536 SourceBank bank after the 886 setter):
/// (CB0 160 B, CB1 160 B, CB3 rows 0..12, CB10 rows 0..89). PS root n = page 14 + n.
pub fn lit_pages(bank: &[u8]) -> Result<([u8; 160], [u8; 160], [u8; 208], Vec<u8>)> {
    need(bank.len() == 28 * 1536, "whole28 environment bank")?;
    let page = |n: usize| &bank[(14 + n) * 1536..(15 + n) * 1536];
    Ok((page(0)[..160].try_into().unwrap(), page(1)[..160].try_into().unwrap(), page(3)[..208].try_into().unwrap(), page(10)[..1440].to_vec()))
}

#[test]
fn live_soft_depth_plane_lit() {
    let mut bank = vec![0xa5; 28 * 1536];
    let row = 24 * 1536 + 53 * 16;
    bank[row..row + 12].fill(0);
    let (_, _, _, mut page) = lit_pages(&bank).unwrap();
    super::set_absolute_soft_depth(&mut page);
    let mut expected = bank[24 * 1536..24 * 1536 + 1440].to_vec();
    expected[53 * 16..53 * 16 + 8].copy_from_slice(&[0, 0, 128, 63, 0, 0, 128, 63]);
    assert_eq!(page, expected);
}
impl MapParticlesGpu {
    /// 887c: whether the catalogue holds original lit pairs (needs `set_lit_images` + `set_environment`).
    pub fn lit(&self) -> bool {
        self.lit.is_some()
    }
    /// Per frame, before `update`: the profile exposure every draw takes in VS b10[0].x
    /// (map_particles::exposure; `D2R_PARTICLE_EXPOSURE=0` keeps the former constant 1).
    pub fn set_frame_exposure(&mut self, exposure: f32) {
        self.exposure = Some(exposure);
    }
    /// 887c: the lit PS environment images (t34 cube, t37 2D) with their source identities (terrain image walk).
    /// Must precede the first lit draw; an identity change rebuilds the shared bind groups (perf (b)).
    pub fn set_lit_images(&mut self, t34: (String, wgpu::TextureView), t37: (String, wgpu::TextureView)) -> Result<()> {
        let Some(lit) = self.lit.as_mut() else { return Ok(()) };
        if let Some(cur) = &lit.images {
            if cur[0].0 == t34.0 && cur[1].0 == t37.0 {
                return Ok(());
            }
        }
        lit.images = Some([t34, t37]);
        self.groups.clear();
        self.pcpu.invalidate();
        Ok(())
    }
    /// The lit t4 / t5 / t8 buffers for the scene's tiled writer
    /// (`map_lights::write_tiled`), and whether this is the first call (the caller then writes every row and
    /// the records). From the first call on `set_environment` leaves the light buffers and CB10[13].zw alone.
    pub fn light_buffers(&mut self) -> Option<([&wgpu::Buffer; 3], bool)> {
        let lit = self.lit.as_mut()?;
        let first = !std::mem::replace(&mut lit.tiled, true);
        Some((lit.lights.each_ref(), first && !lit.shared))
    }
    /// Takes the scene's shared `(t4, t5, t8)` buffers (already filled by the tiled writer for the other consumers)
    /// instead of the private triple; false when the catalogue has no lit pairs. Call before the first draw.
    pub fn use_light_buffers(&mut self, buffers: [wgpu::Buffer; 3]) -> Result<bool> {
        let Some(lit) = self.lit.as_mut() else { return Ok(false) };
        let min = [crate::map_lights::TILED_T4_BYTES, crate::map_lights::TILED_T5_BYTES, T8_ELEMENTS * 16];
        need(
            buffers.iter().zip(min).all(|(b, n)| b.size() >= n && b.usage().contains(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST)),
            "shared light buffers fit the lit t4 / t5 / t8",
        )?;
        lit.lights = buffers;
        lit.shared = true;
        self.groups.clear();
        self.pcpu.invalidate();
        Ok(true)
    }
    /// 887c: per frame, before `update`: the frame's environment bank (any drawn window; environment rows and
    /// camera are window independent) and the 886 light grid packed for the same view.
    pub fn set_environment(&mut self, queue: &wgpu::Queue, bank: &[u8], grid: &crate::map_lights::LightGrid) -> Result<()> {
        let Some(lit) = self.lit.as_mut() else { return Ok(()) };
        need(bank.len() == 28 * 1536, "whole28 environment bank")?;
        let page = |n: usize| &bank[(14 + n) * 1536..(15 + n) * 1536];
        let cam: [u8; 208] = page(3)[..208].try_into().unwrap();
        let mut env = [0u8; LIT_ENV_BYTES as usize];
        env[..160].copy_from_slice(&page(0)[..160]);
        env[256..416].copy_from_slice(&page(1)[..160]);
        env[512..512 + 1440].copy_from_slice(&page(10)[..1440]);
        // Lit draws bind this shared page instead of the per-draw page. Its depth
        // encoding must describe our t38, even when the terrain bank leaves row 53 zero.
        static ABSOLUTE_DEPTH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if self.soft.is_some() && *ABSOLUTE_DEPTH.get_or_init(|| std::env::var("D2R_LIT_SOFT_DEPTH").map_or(true, |v| v != "0")) {
            super::set_absolute_soft_depth(&mut env[512..512 + 1440]);
        }
        // With the scene's tiled writer on these buffers (`light_buffers`) the
        // lit PS keeps the setter's CB10[13].zw (32, 20) and reads the same per-tile lists as terrain, as the
        // original does; otherwise one cell (their own t4 / t5 / t8, written from the one-cell pack below).
        if !lit.tiled {
            env[512 + 13 * 16 + 8..512 + 13 * 16 + 12].copy_from_slice(&1u32.to_le_bytes());
            env[512 + 13 * 16 + 12..512 + 13 * 16 + 16].copy_from_slice(&1u32.to_le_bytes());
        }
        super::plane_lit::diag("rogue_bonfire", 0, "env", || {
            let hex = |b: &[u8]| b.chunks_exact(4).map(|w| format!("{:08x}", u32::from_le_bytes(w.try_into().unwrap()))).collect::<Vec<_>>().join(" ");
            let uploaded_cb10 = &env[512..512 + 1440];
            let row = |n: usize| hex(&uploaded_cb10[n * 16..n * 16 + 16]);
            format!("cb0[0..10] {} | cb1[0..10] {} | cb10[0] {} [13] {} [53] {} [85..90] {}", hex(&env[..160]), hex(&env[256..416]), row(0), row(13), row(53), hex(&uploaded_cb10[85 * 16..90 * 16]))
        });
        crate::frame_upload::write(queue, &lit.env, 0, &env);
        lit.camera_rows = Some(cam);
        if !lit.tiled && !lit.shared && lit.light.as_ref() != Some(grid) {
            need(grid.data.len() as u64 <= T8_ELEMENTS * 16 && grid.grid.len() == 1024, "light grid fits the lit t5/t8 buffers")?;
            crate::map_terrain::write_light_buffers(queue, &lit.lights, &grid.count, &grid.grid, &grid.data)?;
            lit.light = Some(grid.clone());
        }
        Ok(())
    }
    /// Pipelines, shared textures/samplers/geometry and the original resolve, once
    /// before the frame loop. `depth` must be the traversal D32 view (TEXTURE_BINDING).
    pub fn prepare(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, catalogue: &Catalogue, depth: &wgpu::TextureView, projection: &M4) -> Result<Self> {
        Self::prepare_at(device, queue, repo, catalogue, depth, projection, [WIDTH, HEIGHT])
    }
    /// The render-size targets at a new extent with `prepare_at`'s
    /// descriptors: soft depth t38 over `depth` (when the start made one), OIT sum/revealage, the original resolve; the
    /// shared draw groups (they bind t38) are made again by the next frame.
    pub fn resize(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, depth: &wgpu::TextureView, projection: &M4, extent: [u32; 2]) -> Result<()> {
        // The synchronous caller already registered its replacement HDR pair.
        let prepared = self.prepare_resize_targets(device, queue, repo, depth, projection, extent, true)?;
        self.commit_resize(prepared);
        Ok(())
    }

    /// Prepare targets over the candidate scene depth, with the scene's wgpu error scopes active.
    /// The candidate HDR pair is unpublished here, so this resolve uses its existing HDR copy path.
    pub fn prepare_resize(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        repo: &Path,
        depth: &wgpu::TextureView,
        projection: &M4,
        extent: [u32; 2],
    ) -> Result<PreparedParticleResize> {
        self.prepare_resize_targets(device, queue, repo, depth, projection, extent, false)
    }

    fn prepare_resize_targets(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        repo: &Path,
        depth: &wgpu::TextureView,
        projection: &M4,
        extent: [u32; 2],
        use_registered_pair: bool,
    ) -> Result<PreparedParticleResize> {
        need(extent[0] > 0 && extent[1] > 0, "particle target extent must be nonzero")?;
        let (resolve_vs, resolve_fs, _) = resolve_wgsl(repo)?;
        let soft = self.soft.as_ref().map(|_| SoftDepth::prepare(device, depth, projection, extent)).transpose()?;
        let texture = |name, class| crate::rt_pool::texture(device, &wgpu::TextureDescriptor { label: Some(name), size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba16Float, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, texture_binding_view_dimension: None, view_formats: &[] }, class);
        let sum = texture("887 original OIT accumulation", crate::rt_pool::Class::OitSum);
        let reveal = texture("887 original OIT revealage", crate::rt_pool::Class::OitReveal);
        let (add, add_view) = additive_target(device, extent);
        let (sum_view, reveal_view) = (sum.create_view(&Default::default()), reveal.create_view(&Default::default()));
        let resolve = WeightedResolve::prepare_with_additive(
            device, queue, (&resolve_vs, &resolve_fs), "887 original transparent resolve0",
            &sum_view, &reveal_view, Some(&add_view), extent, use_registered_pair,
        )?;
        let transp = self.transp.as_ref().map(|t| t.targets(device, depth, extent));
        Ok(PreparedParticleResize { soft, sum, reveal, add, sum_view, reveal_view, add_view, resolve, extent, transp })
    }

    /// Hand off a prewarmed particle core to its scene after the HDR pair is registered.
    pub fn attach_scene_pair(&mut self, device: &wgpu::Device, hdr: &wgpu::Texture) {
        self.resolve.attach_scene_pair(device, hdr, &self.sum_view, &self.reveal_view, &self.add_view);
    }

    /// Install after the scene validates the generation and quiesces its old frame.
    pub fn commit_resize(&mut self, prepared: PreparedParticleResize) {
        let PreparedParticleResize { soft, sum, reveal, add, sum_view, reveal_view, add_view, resolve, extent, transp } = prepared;
        if let Some(t) = self.transp.as_mut() {
            t.targets = transp;
        }
        self.soft = soft;
        self._sum = sum;
        self._reveal = reveal;
        self._add = add;
        self.sum_view = sum_view;
        self.reveal_view = reveal_view;
        self.add_view = add_view;
        self.resolve = resolve;
        self.extent = extent;
        self.groups.clear();
        self.pcpu.invalidate();
    }
    /// 923: `prepare` at an output extent (`depth` has that extent).
    /// prep #1a: = [`Self::prepare_core`] + [`Core::finish`] (same programs, records and targets).
    pub fn prepare_at(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, catalogue: &Catalogue, depth: &wgpu::TextureView, projection: &M4, extent: [u32; 2]) -> Result<Self> {
        let compare = crate::map_terrain::depth_convention(projection)?.compare();
        Self::prepare_core(device, queue, repo, catalogue, compare, extent)?.finish(device, depth, projection)
    }

    /// Build a private particle pass for the Bestiary's colour and depth targets. The preview
    /// takes no ownership of scene prewarm results and publishes no late-cast numbering.
    pub fn prepare_preview(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, catalogue: &Catalogue, depth: &wgpu::TextureView, projection: &M4, extent: [u32; 2]) -> Result<Self> {
        let compare = crate::map_terrain::depth_convention(projection)?.compare();
        Self::prepare_core_scoped(device, queue, repo, catalogue, compare, extent, false, None, None)?.finish(device, depth, projection)
    }

    pub fn prepare_translated_preview(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, source: &PreviewSources,
        depth: &wgpu::TextureView, projection: &M4, extent: [u32; 2]) -> Result<Self> {
        let compare = crate::map_terrain::depth_convention(projection)?.compare();
        Self::prepare_core_scoped(device, queue, repo, source.catalogue(), compare, extent, false, Some(&source.pairs), None)?
            .finish(device, depth, projection)
    }

    /// Reuse the source's immutable bindings, then create fresh depth, OIT and frame state.
    pub fn prepare_cached_preview(
        device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, source: &Arc<PreviewSources>,
        depth: &wgpu::TextureView, projection: &M4, extent: [u32; 2], assets: Option<Arc<PreviewGpuAssets>>,
    ) -> Result<(Self, Arc<PreviewGpuAssets>)> {
        let compare = crate::map_terrain::depth_convention(projection)?.compare();
        let assets = assets.filter(|assets| assets.matches(device, source, projection));
        let core = Self::prepare_core_scoped(
            device, queue, repo, source.catalogue(), compare, extent, false, Some(&source.pairs), assets.as_deref(),
        )?;
        let assets = assets.unwrap_or_else(|| core.preview_assets(device, source));
        let gpu = core.finish(device, depth, projection)?;
        Ok((gpu, assets))
    }

    /// Only the immutable part of a Bestiary preview (pair modules and pipelines,
    /// records, read and decoded images), for a thread other than the frame's. Pairs, records and
    /// images do not depend on the output extent, so the small targets made here are dropped;
    /// [`Self::prepare_cached_preview`] then makes the extent and depth state on the frame.
    pub fn prepare_preview_assets(
        device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, source: &Arc<PreviewSources>, compare: wgpu::CompareFunction,
    ) -> Result<Arc<PreviewGpuAssets>> {
        let core = Self::prepare_core_scoped(device, queue, repo, source.catalogue(), compare, [8, 8], false, Some(&source.pairs), None)?;
        Ok(core.preview_assets(device, source))
    }

    /// prep #1a: everything of `prepare_at` except the soft depth view (t38), which needs the scene's depth
    /// target: pairs, modules, pipelines, records, textures, OIT targets and the resolve. `compare` is the depth
    /// compare of the scene's projection convention; [`Core::finish`] checks it against the real projection.
    pub fn prepare_core(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, catalogue: &Catalogue, compare: wgpu::CompareFunction, extent: [u32; 2]) -> Result<Core> {
        Self::prepare_core_scoped(device, queue, repo, catalogue, compare, extent, true, None, None)
    }

    fn prepare_core_scoped(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, catalogue: &Catalogue, compare: wgpu::CompareFunction, extent: [u32; 2], gameplay: bool, translated: Option<&PreparedPairs>, preview: Option<&PreviewGpuAssets>) -> Result<Core> {
        debug_assert!(!gameplay || preview.is_none());
        let _start_share = imageshare::StartShareGuard::enter(gameplay && imageshare::start_image_share_on());
        let started = std::time::Instant::now();
        let (pairs, of_record, pair_receipt) = match translated {
            Some(pairs) => pairs.clone(),
            None => prepare_pairs_scoped(catalogue, repo, gameplay)?,
        };
        let known: BTreeMap<(String, String), (usize, ParticlePass, bool, bool)> = of_record
            .iter()
            .map(|((k, r), &i)| {
                let rec = &catalogue.effects[k].records[*r];
                (pair_key(rec), (i, pairs[i].pass, pairs[i].billboard, pairs[i].painted))
            })
            .collect();
        // prep B12 scene item 1: where prepare_at spends its time (receipt split_ms + one line).
        let pairs_ms = started.elapsed().as_secs_f64() * 1e3;
        let mut laps = GpuTimings::default();
        let (resolve_vs, resolve_fs, resolve_source) = resolve_wgsl(repo)?;
        let mut ahead = if gameplay { take_early_images(catalogue).unwrap_or_default() } else { AheadImages::new() };
        if gameplay {
            if let Some(bcn) = take_early_bcn(catalogue) {
                laps.ahead_bcn = bcn;
            }
        }
        let ahead_n = ahead.len() + laps.ahead_bcn.len();
        // Cast effects and the pairs only they use are built on a thread afterwards.
        let deferred_keys: BTreeSet<String> = catalogue.effects.iter().filter(|(k, e)| gameplay && deferred_cast(k, e)).map(|(k, _)| k.clone()).collect();
        let now_pairs: BTreeSet<usize> = of_record.iter().filter(|((k, _), _)| !deferred_keys.contains(k)).map(|(_, &i)| i).collect();
        // The late build's numbering (base, start pairs built now) for the prefetch.
        if gameplay {
            super::castbg::start_pairs(pairs.len(), known.iter().filter(|(_, v)| now_pairs.contains(&v.0)).map(|(k, v)| (k.clone(), *v)).collect());
        }
        let scopes = [device.push_error_scope(wgpu::ErrorFilter::Validation), device.push_error_scope(wgpu::ErrorFilter::OutOfMemory), device.push_error_scope(wgpu::ErrorFilter::Internal)];
        let result = (move || -> Result<Core> {
            let (gpus, records, shared, needs_soft, any_lit, gpu_pairs_done) = if let Some(assets) = preview {
                need(!d2r_assets::stop::requested(), d2r_assets::stop::STOPPED)?;
                (assets.pairs.clone(), assets.records.clone(), assets.shared.clone(), assets.needs_soft, assets.any_lit,
                    started.elapsed().as_secs_f64() * 1e3)
            } else {
                let mut gpus: Vec<Option<ShaderPairGpu>> = Vec::new();
                let (mut needs_soft, mut any_lit) = (false, false);
                // The start pairs built by worker threads
                // first; the loop takes them (D2R_START_PIPE_THREADS=0: none, every pair below as before).
                let mut start = if gameplay { pipes::build_start(device, &pairs, &now_pairs, compare, &mut laps)? } else { BTreeMap::new() };
                for (i, p) in pairs.iter().enumerate() {
                    if d2r_assets::stop::requested() {
                        return Err(bad(d2r_assets::stop::STOPPED)); // start
                    }
                    let (bindings, _) = pair_bindings(&p.prepared)?;
                    needs_soft |= pair_uses_soft_depth(&bindings[1]);
                    any_lit |= p.lit;
                    gpus.push(if now_pairs.contains(&i) { Some(match start.remove(&i) { Some(g) => g, None => pair_gpu(device, p, compare, &mut laps)? }) } else { None });
                }
                let gpu_pairs_done = started.elapsed().as_secs_f64() * 1e3;
                let mut shared = SharedResources::default();
                let mut records = RecordTable::default();
                for (key, effect) in &catalogue.effects {
                    if deferred_keys.contains(key) {
                        continue;
                    }
                    if d2r_assets::stop::requested() {
                        return Err(bad(d2r_assets::stop::STOPPED)); // start
                    }
                    for r in 0..effect.records.len() {
                        // 904: records withheld at preparation get no GPU record (draws counted as withheld).
                        let Some(&pair) = of_record.get(&(key.clone(), r)) else { continue };
                        let gpu = gpus[pair].as_ref().ok_or_else(|| bad("pair of a placed record not built"))?;
                        let rg = record_gpu(device, queue, effect, r, pair, &gpu.bindings, gpu.lit, &mut shared, &mut ahead, &mut laps)?;
                        records.insert((key.clone(), r), rg);
                    }
                }
                if gameplay && imageshare::start_image_share_on() {
                    imageshare::keep_start(device, shared.images.values().cloned().collect());
                }
                (gpus, records, shared, needs_soft, any_lit, gpu_pairs_done)
            };
            let lit = if any_lit { Some(LitResources::prepare(device, queue)) } else { None };
            let texture = |name, class| crate::rt_pool::texture(device, &wgpu::TextureDescriptor { label: Some(name), size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba16Float, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, texture_binding_view_dimension: None, view_formats: &[] }, class);
            let sum = texture("887 original OIT accumulation", crate::rt_pool::Class::OitSum);
            let reveal = if gameplay {
                texture("887 original OIT revealage", crate::rt_pool::Class::OitReveal)
            } else {
                // The preview samples transmission again after the gameplay frame has rendered.
                device.create_texture(&wgpu::TextureDescriptor { label: Some("Bestiary particle transmission"),
                    size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
                    mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba16Float,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, texture_binding_view_dimension: None, view_formats: &[],
                })
            };
            let (add, add_view) = additive_target(device, extent);
            let sum_view = sum.create_view(&Default::default());
            let reveal_view = reveal.create_view(&Default::default());
            let resolve = WeightedResolve::prepare_with_additive(device, queue, (&resolve_vs, &resolve_fs), "887 original transparent resolve0", &sum_view, &reveal_view, Some(&add_view), extent, true)?;
            let total = started.elapsed().as_secs_f64() * 1e3;
            let split = serde_json::json!({"pairs (prepare_pairs)":pairs_ms,"validate_artifact":laps.validate,"shader modules":laps.modules,"render pipelines":laps.pipelines,
                "bind group and pipeline layouts":0f64.max(gpu_pairs_done - pairs_ms - laps.validate - laps.modules - laps.pipelines),
                "texture read":laps.read,"texture decode":laps.decode,"texture create+upload":laps.upload,"geometry buffers":laps.geometry,
                "soft depth, lit, records, samplers, OIT targets, resolve":0f64.max(total - gpu_pairs_done - laps.read - laps.decode - laps.upload - laps.geometry)});
            let validated_ahead = pairs.iter().filter(|p| p.validated.is_some()).count();
            let built = gpus.iter().filter(|g| g.is_some()).count();
            let deferred_records = of_record.keys().filter(|(k, _)| deferred_keys.contains(k)).count();
            if imageshare::on() {
                println!("906 imageshare: {} of {} start particle images reused from live particle caches of this device ({}=1)", laps.shared, shared.images.len(), imageshare::ENV);
            }
            if laps.bcn_dedup > 0 {
                println!("906 bcn_dedup: {} duplicate start direct BCn texture paths deduplicated by CASC content key ({BCN_DEDUP_ENV}=0: off)", laps.bcn_dedup);
            }
            println!("906 particles prepared in {total:.0} ms ({built} of {} pairs, {validated_ahead} validated with the translation; {} images, {} of {ahead_n} decoded ahead; {} cast effects ({deferred_records} records, {} pairs) built on a thread from now, D2R_CAST_DEFERRED=0 builds them here): {split}", pairs.len(), shared.images.len(), laps.ahead_used, deferred_keys.len(), pairs.len() - built);
            let receipt = serde_json::json!({"split_ms":split,"ahead":{"validated_pairs":validated_ahead,"images_decoded_ahead":ahead_n,"images_used_ahead":laps.ahead_used},"pairs":pair_receipt,"shared_images":shared.images.len(),"shared_geometry":shared.geometry.len(),"shared_samplers":shared.samplers.len(),"soft_depth_host_transport":needs_soft,
                "deferred_casts":{"effects":deferred_keys.iter().collect::<Vec<_>>(),"records":deferred_records,"pairs":pairs.len() - built,"rule":"prep (c): built on a thread after preparation; a draw before it finished waits (one line)"},
                "resolve":{"source":resolve_source,"vs_bytes":resolve_vs.len(),"fs_bytes":resolve_fs.len()}, /* No hash at runtime (was vs_sha256/fs_sha256) */"prepare_ms":started.elapsed().as_secs_f64()*1e3});
            // The builder thread (pairs it builds, bindings of the pairs built here).
            // Held cast effects leave the builder's set (off: unchanged).
            let (deferred_keys, class) = classpre::Pre::split(gameplay, repo, catalogue, deferred_keys, &of_record, &pairs, &gpus, device, queue, compare);
            let deferred = if deferred_keys.is_empty() {
                None
            } else {
                let effects: BTreeMap<String, Arc<ParticleEffect>> = deferred_keys.iter().map(|k| (k.clone(), catalogue.effects[k].clone())).collect();
                let jobs: Vec<((String, usize), usize)> = of_record.iter().filter(|((k, _), _)| deferred_keys.contains(k)).map(|(k, &i)| (k.clone(), i)).collect();
                let mut pairs: Vec<Option<ShaderPair>> = pairs.into_iter().map(Some).collect();
                let mut to_build = BTreeMap::new();
                let mut known = BTreeMap::new();
                for &(_, i) in &jobs {
                    match &gpus[i] {
                        Some(g) => {
                            known.insert(i, (g.bindings.clone(), g.lit));
                        }
                        None => {
                            if let Some(p) = pairs[i].take() {
                                to_build.insert(i, p);
                            }
                        }
                    }
                }
                let (dev, q, sh, ah) = (device.clone(), queue.clone(), shared.clone(), std::mem::take(&mut ahead));
                // One effect at a time, drawn effects first, no frame wait.
                let (job, stream) = if stream::enabled() {
                    let (job, s) = stream::start(&dev, &q, repo, effects, jobs, to_build, known, compare, sh, ah)?;
                    (job, Some(s))
                } else {
                    (crate::host_jobs::Builder::new().name("particles-casts".into()).spawn(move || build_deferred(&dev, &q, effects, jobs, to_build, known, compare, sh, ah)).map_err(|e| bad(format!("cast builder thread: {e}")))?, None)
                };
                Some(Deferred { keys: deferred_keys, job: Some(job), started: std::time::Instant::now(), stream, late: None, end: gpus.len() })
            };
            let mut gpu = Self { liquid: super::liquid::Receiver::new(repo, compare), receipt, pairs: gpus, records, soft: None, lit, _sum: sum, _reveal: reveal, _add: add, sum_view, reveal_view, add_view, resolve, ring: None, cpu: RingCpu::default(), vb: None, groups: GroupTable::default(), groups_created: 0, zero: device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("887 original instance zero (one for all slots, leak)"), contents: &d2r_shader::draw::uniform_bytes(0), usage: wgpu::BufferUsages::UNIFORM }), released: Vec::new(), zero_area_reported: BTreeSet::new(), refused_prev: BTreeSet::new(), refused_episodes: 0, frame_items: Vec::new(), extent, deferred, first_use: Default::default(), late: None, known, shared: shared, exposure: None, open: BTreeMap::new(), batches: Vec::new(), ribbons: RibbonQueue::default(), placed: Vec::new(), bstream: Vec::new(), bib: Vec::new(), gstream: None, gib: None, pcpu: Default::default(), transp: transp::Transp::prepare(device, catalogue, gameplay), class };
            // cast-stability 1212 HOOK (liquid ahead): the liquid programs of the hero's class and the shared effects,
            // in the cast stream's order (classpre::order), computed and loaded on the receiver's worker.
            if super::liquid::ahead_on() {
                let (repo, keys) = (repo.to_path_buf(), catalogue.effects.keys().cloned().collect::<BTreeSet<String>>());
                let direct: BTreeMap<String, Arc<d2r_particles::pvm::EffectProgram>> =
                    catalogue.effects.iter().filter_map(|(k, e)| e.direct_pvm.as_ref().map(|d| (k.clone(), d.program.clone()))).collect();
                // hitch-prewarm 1212 HOOK: then the rest of the catalogue (monster death sprays such as the Fallen and Fallen
                // Shaman clip programs, corpse explosion guts), which held the connected client's frames for 40-176 ms at
                // their first sight (`D2R_LIQUID_REST=0`: the hero's class and the shared effects only).
                let rest = super::liquid::rest_on();
                gpu.liquid.ahead(Box::new(move || {
                    let (order, _, sizes) = classpre::order(&repo, &keys);
                    let take = if rest { order.len() } else { sizes[0] + sizes[1] };
                    order.into_iter().take(take).map(|k| { let d = direct.get(&k).cloned(); (k, d) }).collect()
                }));
            }
            Ok(Core { gpu, needs_soft, compare })
        })();
        let errors = scopes.into_iter().rev().filter_map(|s| crate::map_terrain::pollster_block(s.pop())).map(|e| e.to_string()).collect::<Vec<_>>();
        match result {
            Err(e) => Err(bad(format!("first_error={e}; GPU scope cleanup={errors:?}"))),
            Ok(v) => {
                need(errors.is_empty(), &format!("map particle GPU preparation errors: {errors:?}"))?;
                Ok(v)
            }
        }
    }
    /// castbg: effects that arrived after the first frame (the cast programs of a
    /// first start after an update): their pairs are translated and their pipelines and records built
    /// on a thread ([`LATE_WORKERS`] background translation threads); [`Self::late_done`] takes
    /// them. Their draws count as withheld until then (the host casts them only after it).
    ///
    /// Returns `true` when the build streams per effect ([`stream::start_late`];
    /// the effects arrive one at a time through the deferred build's channel, a drawn one first, the frame never waits),
    /// `false` for the one-block build that [`Self::late_done`] takes. Streamed unless `D2R_CAST_STREAM=0` or
    /// `D2R_CAST_LATE_STREAM=0`, and only while no deferred build runs.
    /// Whether [`Self::add_late`] would stream now (its own thread).
    pub fn late_streams(&self) -> bool {
        stream::enabled() && late_stream_on() && self.deferred.as_ref().is_none_or(|d| d.job.is_none())
    }
    pub fn add_late(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, effects: BTreeMap<String, Arc<ParticleEffect>>, projection: &M4) -> Result<bool> {
        need(self.late.is_none(), "one late effect build at a time")?;
        let compare = crate::map_terrain::depth_convention(projection)?.compare();
        let (base, keys) = (self.pairs.len(), effects.len());
        let end = base + effects.values().map(|e| e.records.len()).sum::<usize>();
        // Admit late liquid before the stream filters out effects with zero packed records.
        if super::liquid::ahead_on() && super::liquid::on()
            && let Some(batch) = liquid_ahead::late_batch(&effects, super::castspawn::hero_class(), super::liquid::rest_on())
        {
            self.liquid.ahead(batch);
        }
        // Only pairs the start has built are reused (a deferred start pair still building is translated again).
        let known: Known = self.known.iter().filter(|(_, v)| self.pairs.get(v.0).is_some_and(|p| p.is_some())).map(|(k, v)| (k.clone(), *v)).collect();
        let bindings: BTreeMap<usize, ([Vec<BindingManifestEntry>; 2], bool)> = known.values().filter_map(|v| self.pairs[v.0].as_ref().map(|g| (v.0, (g.bindings.clone(), g.lit)))).collect();
        let (dev, q, repo, shared) = (device.clone(), queue.clone(), repo.to_path_buf(), self.shared.clone());
        if stream::enabled() && late_stream_on() && self.deferred.as_ref().is_none_or(|d| d.job.is_none()) {
            let late_keys: BTreeSet<String> = effects.keys().cloned().collect();
            let prepare_repo = repo.clone();
            let shared_pairs = Arc::new(std::sync::OnceLock::new());
            let pairs_out = shared_pairs.clone();
            let prepare: stream::LatePrepare = Box::new(move |cancel| {
                super::castbg::background_thread();
                let t = std::time::Instant::now();
                let _ = pairs_out.set(new_pairs(&effects, base, &known)?);
                if lazy_pairs_on() {
                    let (to_build, later, of_record) = late_pairs_lazy(&effects, &prepare_repo, base, &known)?;
                    println!(
                        "906 castbg lazy: {} of {} late pairs translated or loaded ahead, {} to translate in the stream's pool in first-use order ({:.1} s; {} records, {} on the start's pairs); the stream starts now ({}=0: after every late pair)",
                        to_build.len(),
                        to_build.len() + later.len(),
                        later.len(),
                        t.elapsed().as_secs_f64(),
                        of_record.len(),
                        of_record.values().filter(|&&i| i < base).count(),
                        pipes::LAZY_ENV
                    );
                    let jobs: Vec<((String, usize), usize)> = of_record.into_iter().collect();
                    return Ok((effects, jobs, to_build, bindings, later));
                }
                let (pairs, of_record) = late_pairs_until(&effects, &prepare_repo, base, &known, cancel)?;
                println!("906 castbg: {} late pairs translated or loaded in {:.1} s ({} records, {} on the start's pairs); streaming their pipelines and records per effect (late stream)", pairs.len(), t.elapsed().as_secs_f64(), of_record.len(), of_record.values().filter(|&&i| i < base).count());
                let jobs: Vec<((String, usize), usize)> = of_record.into_iter().collect();
                let to_build: BTreeMap<usize, ShaderPair> = pairs.into_iter().enumerate().map(|(i, p)| (base + i, p)).collect();
                Ok((effects, jobs, to_build, bindings, BTreeMap::new()))
            });
            let (job, stream) = stream::start_late(device, queue, &repo, late_keys.clone(), prepare, compare, shared)?;
            self.deferred = Some(Deferred { keys: late_keys, job: Some(job), started: std::time::Instant::now(), stream: Some(stream), late: Some(shared_pairs), end });
            return Ok(true);
        }
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancelled = cancel.clone();
        let job = crate::host_jobs::Builder::new()
            .name("particles-late".into())
            .spawn(move || {
                super::castbg::background_thread();
                let t = std::time::Instant::now();
                let (pairs, of_record) = late_pairs_until(&effects, &repo, base, &known, &cancelled).map_err(|e| e.to_string())?;
                println!("906 castbg: {} late pairs translated or loaded in {:.1} s ({} records, {} on the start's pairs); building their pipelines and records", pairs.len(), t.elapsed().as_secs_f64(), of_record.len(), of_record.values().filter(|&&i| i < base).count());
                let jobs: Vec<((String, usize), usize)> = of_record.into_iter().collect();
                let to_build: BTreeMap<usize, ShaderPair> = pairs.into_iter().enumerate().map(|(i, p)| (base + i, p)).collect();
                build_deferred(&dev, &q, effects, jobs, to_build, bindings, compare, shared, AheadImages::new())
            })
            .map_err(|e| bad(format!("late effect builder thread: {e}")))?;
        self.late = Some(Late { keys, base, end, job, started: std::time::Instant::now(), _cancel: CancelOnDrop(cancel) });
        Ok(false)
    }
    /// clientsorc first: no late or deferred build runs and no streamed effect is still due, so the next
    /// [`Self::add_late`] numbers its pairs after every pair built so far.
    pub fn late_idle(&self) -> bool {
        self.late.is_none() && self.deferred.as_ref().is_none_or(|d| d.job.is_none() && d.stream.is_none())
    }
    /// Synchronously build pipelines, textures, and records for a small batch of lazily bound
    /// effects so they draw on the same frame without withholding. Caller must ensure [`Self::late_idle`].
    pub fn add_immediate(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        repo: &Path,
        effects: BTreeMap<String, Arc<ParticleEffect>>,
        projection: &M4,
    ) -> Result<()> {
        if effects.is_empty() {
            return Ok(());
        }
        need(self.late_idle(), "add_immediate requires idle late builder")?;
        let owner = crate::host_jobs::WorkerOwner::capture();
        need(!d2r_assets::stop::requested() && !owner.closed(), d2r_assets::stop::STOPPED)?;
        let compare = crate::map_terrain::depth_convention(projection)?.compare();
        if super::liquid::ahead_on() && super::liquid::on()
            && let Some(batch) = liquid_ahead::late_batch(&effects, super::castspawn::hero_class(), super::liquid::rest_on())
        {
            self.liquid.ahead(batch);
        }
        let base = self.pairs.len();
        let known: Known = self.known.iter()
            .filter(|(_, v)| self.pairs.get(v.0).is_some_and(|p| p.is_some()))
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        let bindings: BTreeMap<usize, ([Vec<BindingManifestEntry>; 2], bool)> = known.values()
            .filter_map(|v| self.pairs[v.0].as_ref().map(|g| (v.0, (g.bindings.clone(), g.lit))))
            .collect();
        let new_known: Vec<((String, String), (usize, ParticlePass, bool, bool))> = {
            let (unique, _) = late_unique(&effects, base, &known)?;
            unique
                .into_iter()
                .enumerate()
                .map(|(i, rec)| {
                    (
                        pair_key(rec),
                        (base + i, particle_pass(rec), rec.billboard(), rec.files.contains_key("vertex-colors.d12")),
                    )
                })
                .collect()
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let (pairs, of_record) = late_pairs_until(&effects, repo, base, &known, &cancel)?;
        let jobs: Vec<((String, usize), usize)> = of_record.into_iter().collect();
        let to_build: BTreeMap<usize, ShaderPair> = pairs.into_iter().enumerate().map(|(i, p)| (base + i, p)).collect();
        let (built, records, _images, _ms, shared) = build_registration(
            device,
            queue,
            effects,
            jobs,
            to_build,
            bindings,
            compare,
            self.shared.clone(),
            AheadImages::new(),
            Some(&owner),
        )
        .map_err(bad)?;
        if built.iter().any(|(_, g)| g.lit) && self.lit.is_none() {
            return Err(bad("lazy effect requires lit inputs unavailable on this scene"));
        }
        if built.iter().any(|(_, g)| g.soft) && self.soft.is_none() {
            return Err(bad("lazy effect requires soft depth unavailable on this scene"));
        }
        need(!d2r_assets::stop::requested() && !owner.closed(), d2r_assets::stop::STOPPED)?;
        self.absorb(shared);
        for (i, g) in built {
            if self.pairs.len() <= i {
                self.pairs.resize_with(i + 1, || None);
            }
            self.pairs[i] = Some(g);
        }
        for (k, v) in new_known {
            self.known.entry(k).or_insert(v);
        }
        self.records.extend(records);
        Ok(())
    }
    /// castbg: `None` while the late build runs; then its result once (`Ok` = the console line).
    pub fn late_done(&mut self) -> Option<std::result::Result<String, String>> {
        if !self.late.as_ref()?.job.is_finished() {
            return None;
        }
        let l = self.late.take()?;
        let since = l.started.elapsed().as_secs_f64() * 1e3;
        Some(match l.job.join().unwrap_or_else(|_| Err("late effect builder thread panic".into())) {
            Ok((built, records, images, ms, shared)) => {
                self.absorb(shared);
                let (np, nr) = (built.len(), records.len());
                // The soft depth (t38) and lit inputs exist only when the start catalogue needed them.
                if built.iter().any(|(_, g)| g.lit) && self.lit.is_none() {
                    return Some(Err("late effects WITHHELD (a lit pair, and the start catalogue prepared no lit inputs)".into()));
                }
                if built.iter().any(|(_, g)| g.soft) && self.soft.is_none() {
                    return Some(Err("late effects WITHHELD (a soft pair, and the start catalogue prepared no soft depth)".into()));
                }
                for (i, g) in built {
                    if self.pairs.len() <= i {
                        self.pairs.resize_with(i + 1, || None);
                    }
                    self.pairs[i] = Some(g);
                }
                self.records.extend(records);
                Ok(format!("{} late effects ({nr} records, {np} pipelines from pair {}, {images} new images) built on their thread in {ms:.0} ms, taken {since:.0} ms after they arrived", l.keys, l.base))
            }
            Err(e) => Err(format!("late effects WITHHELD (their builder failed after {since:.0} ms: {e})")),
        })
    }
    /// Takes the cast builder's result when it finished (or, `waiting_for` a cast
    /// effect drawn now, waits for it); one console line either way.
    fn poll_deferred(&mut self, waiting_for: Option<&str>) {
        let Some(d) = self.deferred.as_mut() else { return };
        // Take the effects that arrived (non-blocking).
        if let Some(s) = d.stream.as_mut() {
            absorb_chunks(&mut self.pairs, &mut self.records, self.lit.is_some(), self.soft.is_some(), s.take()); // clientsorc (late stream)
        }
        let Some(job) = d.job.as_ref() else { return };
        // With the stream the frame never joins a running builder.
        // A drawn record still missing after its effect arrived (the effect failed, or the record was withheld at
        // preparation) stays withheld; before, that draw joined the whole remaining build on the frame thread.
        if (waiting_for.is_none() || d.stream.is_some()) && !job.is_finished() {
            return;
        }
        let (job, n, since) = (d.job.take().expect("checked above"), d.keys.len(), d.started.elapsed().as_secs_f64() * 1e3);
        let t = std::time::Instant::now();
        let out = job.join().unwrap_or_else(|_| Err("cast builder thread panic".into()));
        let waited = t.elapsed().as_secs_f64() * 1e3;
        // The last effects sent before the thread ended, then one summary line.
        if let Some(mut s) = d.stream.take() {
            absorb_chunks(&mut self.pairs, &mut self.records, self.lit.is_some(), self.soft.is_some(), s.take()); // clientsorc (late stream)
            for (k, v) in d.late.take().and_then(|l| Arc::into_inner(l)?.into_inner()).into_iter().flatten() {
                if self.pairs.get(v.0).is_some_and(|p| p.is_some()) {
                    self.known.entry(k).or_insert(v);
                }
            }
            s.settle_rest(out.is_err());
            match out {
                Ok((_, _, images, ms, shared)) => {
                    self.absorb(shared);
                    let (e, nr, np, failed) = s.got;
                    println!("906 particles: {e} of {n} cast effects ({nr} records, {np} pipelines, {images} new images) streamed from their thread in {ms:.0} ms, {failed} failed (cast stream; done {since:.0} ms after preparation)");
                }
                Err(e) => println!("906 particles: cast stream builder failed after {since:.0} ms: {e}; effects not arrived count as withheld"),
            }
            return;
        }
        match out {
            Ok((built, records, images, ms, shared)) => {
                self.absorb(shared);
                let (np, nr) = (built.len(), records.len());
                for (i, g) in built {
                    self.pairs[i] = Some(g);
                }
                self.records.extend(records);
                match waiting_for {
                    Some(k) => println!("906 particles: cast effect {k} drawn before its pipelines were built: waited {waited:.0} ms; {n} cast effects ({nr} records, {np} pipelines, {images} new images) built in {ms:.0} ms"),
                    None => println!("906 particles: {n} cast effects ({nr} records, {np} pipelines, {images} new images) built on their thread in {ms:.0} ms, taken {since:.0} ms after preparation"),
                }
            }
            Err(e) => println!("906 particles: cast effects WITHHELD (their builder failed after {since:.0} ms: {e}); their draws count as withheld"),
        }
    }
    /// One draw of `update` (B10b: moved unchanged from the loop body; its errors refuse this draw).
    #[allow(clippy::too_many_arguments)]
    fn draw_particle(&mut self, device: &wgpu::Device, streamer: &ParticleStreamer, d: &ParticleDraw, record_id: usize, view: &M4, projection: &M4, camera: &mut Option<(u64, ExportCamera)>, st: &mut ParticleGpuStats) -> Result<()> {
        let inst = &streamer.instances[&d.instance];
        let hitch_span = d2r_assets::hitch::span("particles draw bind group");
        let group_id = self.group_id(device, record_id)?;
        drop(hitch_span);
        let rec = &streamer.catalogue.effects[&inst.key].records[d.record];
        // Decided before the export (was after it; a pure predicate), so the export knows the level.
        let behind_caster = behind_caster(crate::classfx::paladin_aura::caster_depth_aura(), streamer, &inst.key, d.instance, d.record);
        let pass = self.pairs[self.records.get_by_id(record_id).pair].as_ref().expect("a drawn record's pair is built with it").pass;
        let level = self.transp.as_ref().map_or(0, |t| t.level(&inst.key, d.record, behind_caster, pass));
        let extent = transp::extent(self.extent, level);
        let t0 = std::time::Instant::now();
        let camera = match camera {
            Some((id, current)) if *id == d.instance => current,
            slot => &mut slot.insert((d.instance, ExportCamera::new(&inst.world, view, projection))).1,
        };
        let exported = match &d.data {
            Some(fr) => export_camera(rec, fr, camera, extent),
            None => rec.store.frame(d.frame).and_then(|fr| export_camera(rec, &fr, camera, extent)),
        };
        let (bank, stream) = match exported {
            Ok(x) => x,
            Err(crate::Error::ZeroAreaQuad(_)) => {
                // Zero-area plane quad: skipped, counted; one console line per effect.
                super::plane_lit::diag(&inst.key, d.record, "export", || "zero-area quad, skipped".into());
                st.zero_area_draws += 1;
                if self.zero_area_reported.insert(inst.key.clone()) {
                    println!("906 particles {}: zero-area plane quads skipped (record {} first; source axes span no plane)", inst.key, d.record);
                }
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        st.export_ms += t0.elapsed().as_secs_f64() * 1e3;
        let mut bank = bank;
        crate::map_particles::exposure::patch(&mut bank[..], crate::map_particles::exposure::frame_value(self.exposure, true));
        let gpu = self.pairs[self.records.get_by_id(record_id).pair].as_ref().expect("a drawn record's pair is built with it");
        let (billboard_pair, lit, pass) = (gpu.billboard, gpu.lit, gpu.pass);
        if lit {
            let rows = self.lit.as_ref().and_then(|l| l.camera_rows.as_ref()).ok_or_else(|| bad("lit environment not set for this frame (set_environment)"))?;
            bank[2560..2560 + 208].copy_from_slice(rows);
            transp::patch_lit_rows(&mut bank[2560..2560 + 208], self.extent, extent);
            st.lit_draws += 1;
        }
        let baked = streamer.catalogue.effects[&inst.key].atlas_tiles[d.record];
        let mut custom_vb: Option<Vec<u8>> = d.data.as_ref().and_then(super::enchant::node_vb);
        if custom_vb.is_none() {
            custom_vb = d.data.as_ref().and_then(|fr| super::castapi::diabclip::objfx_vb_part(fr, &streamer.catalogue.effects[&inst.key].geometry[d.record].0, Some(rec.part as usize)));
        }
        let mut atlas_tile: Option<[u8; 32]> = None;
        let mut bend_corners: Option<[d2r_particles::normal_bend::Corner; 4]> = None;
        if baked.is_some() || lit {
            let recorded;
            let fr = match &d.data {
                Some(fr) => fr,
                None => {
                    recorded = rec.store.frame(d.frame)?;
                    &recorded
                }
            };
            let shared = &streamer.catalogue.effects[&inst.key].geometry[d.record].0;
            if let Some(baked) = baked {
                let tile: [u8; 32] = fr.side.get("atlas.d12").and_then(|b| b.get(..32)).ok_or_else(|| bad("atlas frame"))?.try_into().unwrap();
                if tile != baked {
                    need(shared.len() == 4 * super::batch::VFX76, "four-corner atlas geometry")?;
                    custom_vb = None;
                    atlas_tile = Some(tile);
                }
            }
            if lit {
                let corners = if let Some(corners) = record_normal_bend_with_inverse(rec, fr, || camera.inverse())? {
                    Some(corners)
                } else if let Some(corners) = super::plane_lit::corners(rec, fr)? {
                    super::plane_lit::diag(&inst.key, d.record, "bend", || format!("plane5 corners {:?}", corners[0]));
                    Some(corners)
                } else {
                    super::fastlit_billboard::oriented_corners(rec, fr, camera, &stream[..])?
                };
                if let Some(corners) = corners {
                    if let Some(vb) = custom_vb.as_mut() {
                        apply_normal_bend(vb, &corners)?;
                    } else {
                        super::batch::validate_bend_quad(shared)?;
                        bend_corners = Some(corners);
                    }
                    st.bend_draws += 1;
                }
                super::plane_lit::diag(&inst.key, d.record, "lit", || format!("pass {pass:?} pos {:?} scale {:?} plane5 {:?}", floats::<4>(&fr.sample[..], 0).ok(), floats::<4>(&fr.sample[..], 16).ok(), fr.side.get("source-plane5.d12").and_then(|p| floats::<7>(p, 0).ok())));
            }
        }
        let mut stream = stream;
        if lit {
            super::plane_lit::gain(&inst.key, rec, &mut stream[..]);
            super::plane_lit::diag(&inst.key, d.record, "dump", || {
                let hex = |b: &[u8]| b.chunks_exact(4).map(|w| format!("{:08x}", u32::from_le_bytes(w.try_into().unwrap()))).collect::<Vec<_>>().join(" ");
                let shared = &streamer.catalogue.effects[&inst.key].geometry[d.record].0;
                let mat_vb = (custom_vb.is_none() && (atlas_tile.is_some() || bend_corners.is_some()))
                    .then(|| super::batch::materialize_quad(shared, atlas_tile.as_ref(), bend_corners.as_ref()).ok())
                    .flatten();
                let vb_hex = custom_vb
                    .as_deref()
                    .or(mat_vb.as_ref().map(|a| &a[..]))
                    .map_or("shared".into(), |b| hex(&b[..b.len().min(76 * 4)]));
                format!("cb3[0..17] {} | vscb4[0..18] {} | vscb10[0] {} | pscb4[0..8] {} | pscb3 {} | stream {} | vb {}", hex(&bank[..272]), hex(&bank[512..512 + 288]), hex(&bank[1024..1040]), hex(&bank[1280..1280 + 128]), hex(&bank[2560..2560 + 208]), hex(&stream[..304]), vb_hex)
            });
        }
        let (svb, sib) = &streamer.catalogue.effects[&inst.key].geometry[d.record];
        if super::batch::can_batch_draw(pass, billboard_pair, super::batch::on(), custom_vb.is_some(), &bank[..], &stream[..], svb, sib) {
            let cross_instance = super::batch::cross_instance_on() && !crate::classfx::war_cry_trace::enabled();
            let bank_hash = super::batch::bank_hash(&bank[..]);
            self.join(d.instance, record_id, group_id, pass, behind_caster, lit, cross_instance, bank_hash, camera.model_view, PendingMember { bank, stream, record_id, atlas_tile, bend_corners });
            return Ok(());
        }
        let shared = &streamer.catalogue.effects[&inst.key].geometry[d.record].0;
        if self.queue_ribbon(d.instance, record_id, group_id, pass, behind_caster, lit, &bank, &stream, &mut custom_vb) {
            return Ok(());
        }
        let mat_vb = if custom_vb.is_none() && (atlas_tile.is_some() || bend_corners.is_some()) {
            Some(super::batch::materialize_quad(shared, atlas_tile.as_ref(), bend_corners.as_ref())?)
        } else {
            None
        };
        let vb_slice = custom_vb.as_deref().or(mat_vb.as_ref().map(|a| &a[..]));
        let t0 = std::time::Instant::now();
        let (ring, vb) = self.cpu.push(&bank[..], &stream[..], vb_slice);
        st.atlas_vb_writes += vb.is_some() as usize;
        st.write_ms += t0.elapsed().as_secs_f64() * 1e3;
        st.bank_bytes_written += BANK + STREAM;
        self.frame_items.push(Item { instance: d.instance, pass, behind_caster, record_id, group_id, ring, vb, batch: None, level });
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn join(&mut self, instance: u64, record_id: usize, group_id: usize, pass: ParticlePass, behind_caster: bool, lit: bool, cross_instance: bool, bank_hash: u64, mv: M4, member: PendingMember) {
        let rkey = self.records.key_by_id(record_id);
        let level = self.transp.as_ref().map_or(0, |t| t.level(&rkey.0, rkey.1, behind_caster, pass));
        let pass_lvl = super::batch::pass_key(pass, level, behind_caster);
        let scope = if cross_instance { 0 } else { instance };
        let key = (scope, group_id, pass_lvl, bank_hash);
        if let Some(&i) = self.open.get(&key) {
            let b = &mut self.batches[i];
            if b.members.len() < crate::prepared::packaging::DRAW_LIMIT && super::batch::same_draw(&b.members[0].bank[..], &member.bank[..]) {
                b.members.push(member);
                return;
            }
        }
        self.open.insert(key, self.batches.len());
        self.batches.push(Pending { item: self.frame_items.len(), record_id, mv, lit, cross_instance, members: vec![member] });
        self.frame_items.push(Item { instance, pass, behind_caster, record_id, group_id, ring: usize::MAX, vb: None, batch: None, level });
    }
    /// Places one built batch: its bank page and vertices in the frame ring, its SoA stream and indices in the batch rings.
    pub(super) fn place_batch(&mut self, item: usize, members: usize, built: &super::batch::BatchScratch, st: &mut ParticleGpuStats) {
        let (ring, vb) = self.cpu.push_batch(&built.bank, &built.vertices);
        let stream = (self.bstream.len() as u64, built.soa.len() as u64);
        self.bstream.extend_from_slice(&built.soa);
        let padded = self.bstream.len().next_multiple_of(super::batch::STREAM_ALIGN);
        self.bstream.resize(padded, 0);
        let ib = (self.bib.len() as u64, (built.indices.len() / 4) as u32);
        self.bib.extend_from_slice(&built.indices);
        let it = &mut self.frame_items[item];
        (it.ring, it.vb, it.batch) = (ring, vb, Some(self.placed.len()));
        self.placed.push(Placed { stream, ib, group: None, group_key: None });
        st.batches += 1;
        st.batched_draws += members;
        st.bank_bytes_written += BANK + built.soa.len();
    }
    fn finish(&mut self, streamer: &ParticleStreamer, st: &mut ParticleGpuStats) {
        self.open.clear();
        self.bstream.clear();
        self.bib.clear();
        self.placed.clear();
        self.ribbons.place_singles(&mut self.cpu, &mut self.frame_items, st);
        let batches = std::mem::take(&mut self.batches);
        let mut multi = Vec::new();
        for b in batches {
            if b.members.len() == 1 {
                let m = &b.members[0];
                let rkey = self.records.key_by_id(m.record_id);
                let mat_vb = (m.atlas_tile.is_some() || m.bend_corners.is_some()).then(|| {
                    streamer
                        .catalogue
                        .effects
                        .get(&rkey.0)
                        .and_then(|e| e.geometry.get(rkey.1))
                        .ok_or_else(|| bad("shared quad of the batch"))
                        .and_then(|(svb, _)| super::batch::materialize_quad(svb, m.atlas_tile.as_ref(), m.bend_corners.as_ref()))
                });
                let mat_vb = match mat_vb.transpose() {
                    Ok(v) => v,
                    Err(e) => {
                        st.refused_draws += 1;
                        println!("906 particles batch {} record {}: single draw REFUSED ({e})", rkey.0, rkey.1);
                        continue;
                    }
                };
                let (ring, vb) = self.cpu.push(&m.bank[..], &m.stream[..], mat_vb.as_ref().map(|a| &a[..]));
                let it = &mut self.frame_items[b.item];
                it.ring = ring;
                it.vb = vb;
                st.atlas_vb_writes += vb.is_some() as usize;
                st.bank_bytes_written += BANK + STREAM;
            } else {
                multi.push(b);
            }
        }
        let mut scratch = self.pcpu.scratch.take();
        for b in multi {
            let rkey = self.records.key_by_id(b.record_id);
            let members: Result<Vec<super::batch::BatchMember<'_>>> = b
                .members
                .iter()
                .map(|m| {
                    let mk = self.records.key_by_id(m.record_id);
                    let (svb, sib) = streamer.catalogue.effects.get(&mk.0).and_then(|e| e.geometry.get(mk.1)).ok_or_else(|| bad("shared quad of the batch"))?;
                    Ok(super::batch::BatchMember {
                        bank: &m.bank[..],
                        stream: &m.stream[..],
                        shared_vb: svb,
                        shared_ib: sib,
                        atlas_tile: m.atlas_tile,
                        bend_corners: m.bend_corners,
                    })
                })
                .collect();
            let mv = (!b.cross_instance).then_some(&b.mv);
            match members.and_then(|m| super::batch::build_members(&m, mv, b.lit, &mut scratch)) {
                Ok(()) => self.place_batch(b.item, b.members.len(), &scratch, st),
                Err(e) => {
                    st.refused_draws += b.members.len();
                    println!("906 particles batch {} record {}: batch of {} REFUSED from frame draw ({e})", rkey.0, rkey.1, b.members.len());
                }
            }
        }
        self.pcpu.scratch.give(scratch);
        self.finish_ribbons(st);
        st.batch_items = self.frame_items.len();
    }
    /// Grow (if needed) and upload the batch SoA stream and index rings.
    /// Always invalidates `self.pcpu` cached bind groups whenever `self.gstream` is replaced,
    /// regardless of whether the upload came from `flush_batches` or `pcpu::flush`.
    pub(super) fn upload_batch_rings(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let need_stream = self
            .placed
            .iter()
            .map(|p| p.stream.0 + super::batch::stream_bind_bytes(p.stream.1))
            .max()
            .unwrap_or(0)
            .max(self.bstream.len() as u64);
        let mut regrown = false;
        for (cpu, need_cap, gpu, usage, label, is_stream) in [
            (&self.bstream, need_stream, &mut self.gstream, wgpu::BufferUsages::STORAGE, "887 batch SoA stream ring", true),
            (&self.bib, self.bib.len() as u64, &mut self.gib, wgpu::BufferUsages::INDEX, "887 batch index ring", false),
        ] {
            if gpu.as_ref().is_none_or(|g| g.1 < need_cap) {
                let cap = need_cap.next_power_of_two().max(1 << 16);
                if let Some((old, _)) = gpu.take() {
                    self.released.push(old);
                }
                *gpu = Some((device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: cap, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }), cap));
                regrown |= is_stream;
            }
            crate::frame_upload::write(queue, &gpu.as_ref().unwrap().0, 0, cpu);
        }
        if regrown {
            self.pcpu.invalidate();
        }
    }
    fn flush_batches(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> Result<()> {
        if self.placed.is_empty() {
            return Ok(());
        }
        self.upload_batch_rings(device, queue);
        let buffer = &self.gstream.as_ref().expect("written above").0;
        let mut groups = Vec::with_capacity(self.placed.len());
        for it in self.frame_items.iter().filter(|it| it.batch.is_some()) {
            let i = it.batch.unwrap();
            let p = &self.placed[i];
            let bucket = super::batch::stream_bind_bytes(p.stream.1);
            groups.push((i, (it.group_id, bucket), self.make_group(device, it.record_id, 0, Some((buffer, bucket)))?));
        }
        for (i, key, g0) in groups {
            self.placed[i].group = Some(g0);
            self.placed[i].group_key = Some(key);
        }
        Ok(())
    }
    /// The shared bind group id of a record (built on first use; one per pair, textures and
    /// samplers; rebuilt after a ring growth or new lit images).
    fn group_id(&mut self, device: &wgpu::Device, record_id: usize) -> Result<usize> {
        if let Some(gid) = self.groups.for_record(record_id) {
            return Ok(gid);
        }
        let rg = self.records.get_by_id(record_id);
        let key = Self::group_key_of(rg);
        if let Some(gid) = self.groups.id_by_key(&key) {
            self.groups.bind_record(record_id, gid);
            return Ok(gid);
        }
        let groups = [self.make_group(device, record_id, 0, None)?, self.make_group(device, record_id, 1, None)?];
        let gid = self.groups.insert(key, groups);
        self.groups.bind_record(record_id, gid);
        self.groups_created += 1;
        Ok(gid)
    }
    fn make_group(&self, device: &wgpu::Device, record_id: usize, stage: usize, stream: Option<(&wgpu::Buffer, u64)>) -> Result<wgpu::BindGroup> {
        let rg = self.records.get_by_id(record_id);
        let gpu = &self.pairs[rg.pair].as_ref().expect("a drawn record's pair is built with it");
        let ring = self.ring.as_ref().ok_or_else(|| bad("frame ring before the first update"))?;
        let rows = &gpu.bindings[stage];
        let mut entries = Vec::with_capacity(rows.len() + 1);
        for r in rows {
            let lit = self.lit.as_ref().filter(|_| gpu.lit && stage == 1);
            let resource = match &r.resource {
                K::ConstantBuffer { bound_bytes } if lit.is_some() && lit_env_offset(r.register).is_some() => {
                    wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &lit.unwrap().env, offset: lit_env_offset(r.register).unwrap(), size: NonZeroU64::new(*bound_bytes as u64) })
                }
                K::StructuredBuffer { .. } | K::TypedBuffer { .. } if lit.is_some() => lit.unwrap().lights[match r.register {
                    4 => 0,
                    5 => 1,
                    8 => 2,
                    _ => return Err(bad("lit light-grid register")),
                }]
                .as_entire_binding(),
                K::Texture { .. } if lit.is_some() && (r.register == 34 || r.register == 37) => {
                    let images = lit.unwrap().images.as_ref().ok_or_else(|| bad("lit t34/t37 images not supplied (set_lit_images)"))?;
                    wgpu::BindingResource::TextureView(&images[(r.register == 37) as usize].1)
                }
                K::Texture { .. } if lit.is_some() && (45..=48).contains(&r.register) => wgpu::BindingResource::TextureView(&lit.unwrap().zero3d),
                K::Sampler { .. } if lit.is_some() && r.register == 4 => wgpu::BindingResource::Sampler(&lit.unwrap().volume_sampler),
                K::ConstantBuffer { bound_bytes } => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &ring.bank, offset: 0, size: NonZeroU64::new(*bound_bytes as u64) }),
                K::RawBuffer { view } => {
                    need(view.source_first_element == 0 && view.source_num_elements == 128 && view.source_stride_bytes == 4 && view.source_resource_bytes == 512, "unchanged accurate raw uint word view")?;
                    let (buffer, bytes) = stream.unwrap_or((&ring.stream, STREAM as u64));
                    wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer, offset: 0, size: NonZeroU64::new(bytes) })
                }
                K::Texture { .. } if stage == 1 && r.register == 38 => wgpu::BindingResource::TextureView(&self.soft.as_ref().ok_or_else(|| bad("soft depth t38 absent"))?.view),
                K::Texture { .. } => wgpu::BindingResource::TextureView(&rg.textures.get(&r.binding).ok_or_else(|| bad("missing original texture binding"))?.view),
                K::Sampler { .. } if r.register == 3 && stage == 1 => wgpu::BindingResource::Sampler(&self.soft.as_ref().ok_or_else(|| bad("soft sampler absent"))?.sampler),
                K::Sampler { .. } => wgpu::BindingResource::Sampler(rg.samplers.get(&r.binding).ok_or_else(|| bad("missing original sampler binding"))?),
                _ => return Err(bad("unsupported original particle binding")),
            };
            entries.push(wgpu::BindGroupEntry { binding: r.binding, resource });
        }
        if stage == 0 && gpu.transport {
            entries.push(wgpu::BindGroupEntry { binding: 127, resource: self.zero.as_entire_binding() });
        }
        Ok(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("particle shared draw group"), layout: &gpu.layouts[stage], entries: &entries }))
    }
    /// A ring for `need` draws; a growth retires the old buffers (dropped by the host after
    /// the frame) and the groups that bound them.
    fn ensure_ring(&mut self, device: &wgpu::Device, need: usize) {
        let cap = self.ring.as_ref().map_or(0, |r| r.cap);
        let want = ring_cap(cap, need);
        if want == cap && self.ring.is_some() {
            return;
        }
        if let Some(old) = self.ring.take() {
            self.released.push(old.bank);
            self.released.push(old.stream);
        }
        self.groups.clear();
        self.pcpu.invalidate();
        self.ring = Some(Ring {
            bank: device.create_buffer(&wgpu::BufferDescriptor { label: Some("887 frame bank ring (perf)"), size: (want * BANK) as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
            stream: device.create_buffer(&wgpu::BufferDescriptor { label: Some("887 frame stream ring (perf)"), size: (want * STREAM) as u64, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
            cap: want,
        });
    }
    /// Stages this frame's ring bytes (one belt write per buffer); grows the vertex ring.
    fn flush_ring(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, st: &mut ParticleGpuStats) {
        if self.cpu.draws > 0 {
            let r = self.ring.as_ref().expect("ring sized before the draws");
            crate::frame_upload::write(queue, &r.bank, 0, self.cpu.bank_bytes());
            crate::frame_upload::write(queue, &r.stream, 0, self.cpu.stream_bytes());
        }
        let n = self.cpu.vb.len() as u64;
        if n > 0 {
            if self.vb.as_ref().is_none_or(|v| v.1 < n) {
                let cap = n.next_power_of_two().max(1 << 16);
                if let Some((old, _)) = self.vb.take() {
                    self.released.push(old);
                }
                self.vb = Some((device.create_buffer(&wgpu::BufferDescriptor { label: Some("887 frame vertex ring (perf)"), size: cap, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }), cap));
                st.atlas_vbs_created += 1;
            }
            crate::frame_upload::write(queue, &self.vb.as_ref().unwrap().0, 0, &self.cpu.vb);
        }
    }
    /// Whether a live particle record has a prepared GPU binding.
    pub fn has_prepared_record(&self, key: &str, record: usize) -> bool {
        self.records.contains(key, record)
    }

    /// torch diagnostic: with `D2R_PARTICLE_CENSUS=<part of an effect key>` (e.g. `tikitorch`), every
    /// 120th frame one line per matching resident instance: placement, bounds visible or culled, selected draws (live records
    /// with a particle), and how many of those have a prepared GPU record. Off by default; console only.
    fn census(&self, streamer: &ParticleStreamer, draws: &[ParticleDraw], view: &M4, projection: &M4) {
        static FILTER: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        static FRAME: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let Some(part) = FILTER.get_or_init(|| std::env::var("D2R_PARTICLE_CENSUS").ok().filter(|v| !v.is_empty() && v != "0").map(|v| v.to_ascii_lowercase())) else { return };
        let frame = FRAME.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if frame % 120 != 0 {
            return;
        }
        let (mut placed, mut visible) = (0usize, 0usize);
        let mut lines = Vec::new();
        for inst in streamer.instances.values().filter(|i| i.key.to_ascii_lowercase().contains(part.as_str())) {
            placed += 1;
            let vis = super::visible(&inst.world_bounds, view, projection);
            visible += vis as usize;
            let mine: Vec<&ParticleDraw> = draws.iter().filter(|d| d.instance == inst.serial).collect();
            let prepared = mine.iter().filter(|d| self.records.contains(&inst.key, d.record)).count();
            let b = &inst.world_bounds;
            lines.push(format!(
                "  serial {} window {:?} at ({:.1}, {:.1}, {:.1}) bounds [{:.1} {:.1} {:.1} .. {:.1} {:.1} {:.1}] {} draws {} prepared {} key {}",
                inst.serial, inst.window, inst.world[12], inst.world[13], inst.world[14], b[0], b[1], b[2], b[3], b[4], b[5],
                if vis { "VISIBLE" } else { "culled" }, mine.len(), prepared, inst.key
            ));
        }
        println!("887 census frame {frame} '{part}': placed {placed}, visible {visible}, culled {}, all draws {}", placed - visible, draws.len());
        for l in lines {
            println!("{l}");
        }
    }
    /// Export the current banks/streams of the selected draws into the frame ring and write it.
    /// Must run before `encode` of the same frame.
    pub fn update(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, streamer: &ParticleStreamer, draws: &[ParticleDraw], view: &M4, projection: &M4) -> Result<ParticleGpuStats> {
        self.poll_first_use();
        self.class_frame(streamer, draws);
        if let Some(t) = self.transp.as_mut() {
            t.follow(&streamer.catalogue);
        }
        // Parallel prepare + in-order commit, same bytes (D2R_PARTICLE_CPU=0 = the former loop).
        let st = if self.split() {
            self.update_parallel(device, queue, streamer, draws, view, projection)?
        } else {
            let t0 = std::time::Instant::now();
            let r = self.update_former(device, queue, streamer, draws, view, projection);
            self.former_done(t0);
            r?
        };
        self.liquid_update(device, queue, streamer, view, projection)?;
        Ok(st)
    }

    /// This frame's original liquid draws of the shown casts, with the scene's lit inputs
    /// (t4/t5/t8, CB0/CB1/CB10, t34/t37, the zero volume, the bank camera rows). Without them nothing is drawn and the
    /// live liquid renderers are counted as refused.
    fn liquid_update(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, streamer: &ParticleStreamer, view: &M4, projection: &M4) -> Result<()> {
        let lit = self.lit.as_ref().and_then(|l| {
            let [(_, environment), (_, brdf)] = l.images.as_ref()?;
            Some(super::liquid_billboard::MapLit {
                env: &l.env,
                lights: [&l.lights[0], &l.lights[1], &l.lights[2]],
                environment,
                brdf,
                zero_volume: &l.zero3d,
                camera_rows: l.camera_rows?,
            })
        });
        // The material's DrawResolution words follow the effective AA setting (the Duriel host's rule; SR forces AA off).
        let aa = crate::map_smaa::AaMode::from_env().map_or(3, |m| m.setting());
        let casts = streamer.casts.iter().filter_map(|c| c.liquid_input());
        self.liquid.update(device, queue, casts, view, projection, lit.as_ref(), aa)
    }

    /// paladin liquid: this frame's receiver counts (renderers, draws, quads, refused, programs, load time).
    pub fn liquid_stats(&self) -> &super::liquid::Stats {
        &self.liquid.stats
    }
    /// The former `update` loop (perfb: unchanged; `D2R_PARTICLE_CPU=0`, the A/B blocks and the check).
    fn update_former(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, streamer: &ParticleStreamer, draws: &[ParticleDraw], view: &M4, projection: &M4) -> Result<ParticleGpuStats> {
        let mut st = ParticleGpuStats::default();
        self.frame_items.clear();
        self.open.clear(); // batch: nothing left from a failed frame
        self.batches.clear();
        self.ribbons.clear();
        self.cpu.begin();
        self.poll_deferred(None); // prep (c)
        if let Some(soft) = self.soft.as_mut() {
            soft.set_far(queue, projection)?;
        }
        self.census(streamer, draws, view, projection); // D2R_PARTICLE_CENSUS=<key part> (diagnostic, off by default)
        // At most one ring place per draw; sized before any group binds the ring.
        self.ensure_ring(device, draws.len());
        let mut refused_now = BTreeSet::new();
        static REUSE_CAMERA: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let reuse = *REUSE_CAMERA.get_or_init(|| std::env::var("D2R_PARTICLE_EXPORT_CAMERA").as_deref() != Ok("0"));
        let mut camera = None;
        for d in draws {
            let inst = &streamer.instances[&d.instance];
            let record_id = if let Some(id) = self.records.id(&inst.key, d.record) {
                id
            } else {
                if self.deferred.as_ref().is_some_and(|x| x.job.is_some() && x.keys.contains(&inst.key))
                    && !self.deferred.as_mut().and_then(|x| x.stream.as_mut()).is_some_and(|s| s.ask(&inst.key)) // Asked first, not waited for
                {
                    let _h = d2r_assets::hitch::span(format!("particles wait for cast pipelines {}", inst.key));
                    self.poll_deferred(Some(&inst.key)); // This cast waits for its pipelines
                }
                if let Some(id) = self.records.id(&inst.key, d.record) {
                    id
                } else {
                    // 904: record withheld at preparation (refused orb pair, see receipt "withheld").
                    st.withheld_draws += 1;
                    continue;
                }
            };
            // B10b: a failing draw is refused for this frame (counted, one console line per
            // (effect, record) episode = consecutive frames with a refusal); never silent. The frame-order
            // invariant (lit draw without this frame's set_environment) stays FATAL, checked here first.
            if self.pairs[self.records.get_by_id(record_id).pair].as_ref().expect("a drawn record's pair is built with it").lit && self.lit.as_ref().and_then(|l| l.camera_rows.as_ref()).is_none() {
                return Err(bad("lit environment not set for this frame (set_environment)"));
            }
            if !reuse {
                camera = None;
            }
            if let Err(e) = self.draw_particle(device, streamer, d, record_id, view, projection, &mut camera, &mut st) {
                st.refused_draws += 1;
                let k = (inst.key.clone(), d.record);
                if refused_now.insert(k.clone()) && !self.refused_prev.contains(&k) {
                    println!("906 particles {} record {} REFUSED from frame draw (B10b per-draw refusal; episode {}): {e}", inst.key, d.record, self.refused_episodes + 1);
                    self.refused_episodes += 1;
                }
            }
        }
        self.refused_prev = refused_now;
        let t0 = std::time::Instant::now();
        self.finish(streamer, &mut st); // batch
        self.flush_ring(device, queue, &mut st);
        self.flush_batches(device, queue)?; // batch
        st.write_ms += t0.elapsed().as_secs_f64() * 1e3;
        st.refused_episodes = self.refused_episodes;
        st.slots_live = self.frame_items.len();
        st.slots_created = self.groups_created;
        st.ring_cap = self.ring.as_ref().map_or(0, |r| r.cap);
        st.groups = self.groups.len();
        st.released_pending = self.released.len();
        st.weighted_draws = self.frame_items.iter().filter(|x| x.pass == ParticlePass::Weighted).count();
        st.additive_draws = self.frame_items.iter().filter(|x| x.pass == ParticlePass::Additive).count();
        st.opaque_draws = self.frame_items.iter().filter(|x| x.pass == ParticlePass::Opaque).count();
        Ok(st)
    }
    /// 900e: the GPU buffers retired by `update` (drop them after the frame's GPU work, off the frame
    /// thread). Every host must call this each frame it calls `update`.
    pub fn take_released(&mut self) -> ReleasedBuffers {
        ReleasedBuffers(std::mem::take(&mut self.released))
    }
    /// Transmission from this preview's weighted pass, available after encoding the current frame.
    pub fn preview_transmission(&self) -> Option<wgpu::TextureView> {
        self.frame_items.iter().any(|item| item.pass == ParticlePass::Weighted && item.ring != usize::MAX)
            .then(|| self.reveal_view.clone())
    }

    /// Original scene order: (soft depth HOST) -> weighted accumulation -> original
    /// resolve -> additive, depth attachment read-only. `timestamps` brackets the
    /// whole particle work (begin of first pass, end of last pass).
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture, hdr_view: &wgpu::TextureView, depth_view: &wgpu::TextureView, timestamps: Option<(&wgpu::QuerySet, u32)>, st: &mut ParticleGpuStats) -> Result<()> {
        self.encode_with_caster_depth(encoder, hdr, hdr_view, depth_view, None, timestamps, st)
    }

    pub fn encode_with_caster_depth(&self, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture, hdr_view: &wgpu::TextureView, depth_view: &wgpu::TextureView, caster: Option<&crate::classfx::paladin_aura::caster_depth::CasterDepth>, timestamps: Option<(&wgpu::QuerySet, u32)>, st: &mut ParticleGpuStats) -> Result<()> {
        self.encode_passes(encoder, hdr, hdr_view, depth_view, caster, timestamps, st, None, Stages::ALL)
    }

    /// An additional prepared, nonempty preview draw joins the same accumulation pass and resolve.
    /// The callback returns the number of draw commands it actually recorded.
    pub fn encode_preview_weighted(
        &self, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture, hdr_view: &wgpu::TextureView,
        depth: &wgpu::TextureView, st: &mut ParticleGpuStats,
        record: &mut dyn FnMut(&mut wgpu::RenderPass<'_>) -> usize,
    ) -> Result<Option<wgpu::TextureView>> {
        let prior = st.weighted_draws;
        self.encode_passes(encoder, hdr, hdr_view, depth, None, None, st, Some(record), Stages::ALL)?;
        Ok(if st.weighted_draws > prior {
            Some(self.reveal_view.clone())
        } else {
            self.preview_transmission()
        })
    }

    /// Draw two Bestiary previews with a shared weighted pass. Submit both
    /// instances as ONE particle frame, in the order of a single instance's [`Self::encode`]:
    /// soft depth (both, from the same scene depth, before any opaque write) -> opaque (this, then `guest`) -> one
    /// weighted accumulation holding both instances' weighted items -> this instance's resolve -> additive (this,
    /// then `guest`). The original draws all particles of a frame in one accumulation and resolve; two sequential
    /// resolves differ where the two weighted layers overlap. Each instance draws its items with its own pipelines,
    /// ring, groups and soft-depth view. Returns the reveal for the composite, as [`Self::encode_preview_weighted`].
    /// Both instances must have run `update` this frame over `depth` (the view both were prepared over). Refused
    /// (Err, nothing encoded) when the extents differ or either instance has reduced Transparency Quality levels
    /// this frame (transp; previews keep the full path).
    pub fn encode_joint_preview(
        &self, guest: &Self, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture, hdr_view: &wgpu::TextureView,
        depth: &wgpu::TextureView, st: &mut ParticleGpuStats,
    ) -> Result<Option<wgpu::TextureView>> {
        if guest.extent != self.extent {
            return Err(bad(format!("joint: preview extents differ ({:?} and {:?})", self.extent, guest.extent)));
        }
        if [self, guest].iter().any(|g| g.transp.as_ref().and_then(|t| t.frame(&g.frame_items)).is_some()) {
            return Err(bad("joint: a preview instance has reduced Transparency Quality levels this frame"));
        }
        let t0 = std::time::Instant::now();
        let only = Stages::only;
        // The soft depth of both instances after both opaque passes when the opaque pass writes depth.
        let soft_after = soft_after_opaque();
        if !soft_after {
            for g in [self, guest] {
                g.encode_passes(encoder, hdr, hdr_view, depth, None, None, st, None, only(true, &[]))?;
            }
        }
        for g in [self, guest] {
            g.encode_passes(encoder, hdr, hdr_view, depth, None, None, st, None, only(false, &[ParticlePass::Opaque]))?;
        }
        if soft_after {
            for g in [self, guest] {
                g.encode_passes(encoder, hdr, hdr_view, depth, None, None, st, None, only(true, &[]))?;
            }
        }
        let prior = st.weighted_draws;
        let guest_weighted = guest.frame_items.iter().any(|x| x.pass == ParticlePass::Weighted && x.ring != usize::MAX);
        let mut failed = None;
        {
            let mut record = |pass: &mut wgpu::RenderPass<'_>| match guest.record_weighted(pass) {
                Ok(n) => n,
                Err(e) => {
                    failed = Some(e);
                    0
                }
            };
            let extra: Option<&mut dyn FnMut(&mut wgpu::RenderPass<'_>) -> usize> = if guest_weighted { Some(&mut record) } else { None };
            self.encode_passes(encoder, hdr, hdr_view, depth, None, None, st, extra, only(false, &[ParticlePass::Weighted]))?;
        }
        if let Some(e) = failed {
            return Err(e);
        }
        for g in [self, guest] {
            g.encode_passes(encoder, hdr, hdr_view, depth, None, None, st, None, only(false, &[ParticlePass::Additive]))?;
        }
        st.encode_ms = t0.elapsed().as_secs_f64() * 1e3;
        Ok(if st.weighted_draws > prior { Some(self.reveal_view.clone()) } else { self.preview_transmission() })
    }

    /// joint: this instance's level-0 weighted items into a weighted pass another preview instance opened (its
    /// sum / reveal targets, scene depth). The caster split of `encode_passes` does not apply (previews pass no
    /// caster depth). Returns the number of draws recorded.
    fn record_weighted(&self, pass: &mut wgpu::RenderPass<'_>) -> Result<usize> {
        let items: Vec<&Item> = self.frame_items.iter().filter(|x| x.pass == ParticlePass::Weighted).collect();
        self.draw_group(pass, &items, None)?;
        Ok(items.iter().filter(|x| x.ring != usize::MAX).count())
    }

    /// Whether any active (non-refused) particle draw queued for the current frame samples soft depth (t38).
    fn has_active_soft_particles(&self) -> bool {
        self.frame_items.iter().any(|it| {
            it.ring != usize::MAX
                && self
                    .pairs
                    .get(self.records.get_by_id(it.record_id).pair)
                    .and_then(|p| p.as_ref())
                    .is_some_and(|gpu| gpu.soft)
        })
    }

    fn encode_passes(
        &self, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture, hdr_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView, caster: Option<&crate::classfx::paladin_aura::caster_depth::CasterDepth>,
        timestamps: Option<(&wgpu::QuerySet, u32)>, st: &mut ParticleGpuStats,
        mut extra_weighted: Option<&mut dyn FnMut(&mut wgpu::RenderPass<'_>) -> usize>,
        stages: Stages, // prep joint: the parts this call encodes (ALL = the former sequence)
    ) -> Result<()> {
        let t0 = std::time::Instant::now();
        let mut waiting = crate::weighted_frame::waits(encoder, &self.sum_view, &self.reveal_view, hdr);
        if self.frame_items.is_empty() && extra_weighted.is_none() && self.liquid.is_empty() && !waiting {
            return Ok(());
        }
        let begin = |first: bool| timestamps.filter(|_| first).map(|(q, base)| wgpu::RenderPassTimestampWrites { query_set: q, beginning_of_pass_write_index: Some(base), end_of_pass_write_index: None });
        let mut first = true;
        // Below Ultra, the reduced levels first (depth mips, quarter and half draws); the passes below
        // then draw level 0 only. None: every item is level 0 (the former path).
        let low = self.transp.as_ref().and_then(|t| t.frame(&self.frame_items));
        // With the opaque pass writing depth, the soft depth follows it (see [`soft_after_opaque_on`]);
        // the reduced Transparency Quality levels draw before the opaque pass, so they keep the former order.
        let mut soft_pending = should_encode_soft_depth(stages.soft, self.soft.is_some(), self.has_active_soft_particles());
        if soft_pending && !(soft_after_opaque() && low.is_none()) {
            self.encode_soft_depth(encoder, begin(first));
            first = false;
            soft_pending = false;
        }
        let mut caster_depth = None;
        if let Some(t) = low {
            self.encode_levels(t, encoder, begin(first), st)?;
            first = false;
        }
        let separate_add = separate_additive_on()
            && stages.kinds.contains(&ParticlePass::Weighted)
            && stages.kinds.contains(&ParticlePass::Additive);
        let ts_pair = |is_first: bool, is_last: bool| match (timestamps, is_first, is_last) {
            (Some((q, base)), true, true) => Some(wgpu::RenderPassTimestampWrites { query_set: q, beginning_of_pass_write_index: Some(base), end_of_pass_write_index: Some(base + 1) }),
            (Some((q, base)), true, false) => Some(wgpu::RenderPassTimestampWrites { query_set: q, beginning_of_pass_write_index: Some(base), end_of_pass_write_index: None }),
            (Some((q, base)), false, true) => Some(wgpu::RenderPassTimestampWrites { query_set: q, beginning_of_pass_write_index: None, end_of_pass_write_index: Some(base + 1) }),
            _ => None,
        };
        if separate_add {
            let filter_items = |kind: ParticlePass| -> Vec<&Item> {
                self.frame_items.iter().filter(|x| x.pass == kind && (low.is_none() || self.level(x) == 0)).collect()
            };
            let opaque_items = if stages.kinds.contains(&ParticlePass::Opaque) { filter_items(ParticlePass::Opaque) } else { Vec::new() };
            let weighted_items = filter_items(ParticlePass::Weighted);
            let additive_items = filter_items(ParticlePass::Additive);
            let has_opaque = !opaque_items.is_empty();
            let has_weighted = !weighted_items.is_empty() || extra_weighted.is_some() || low.is_some() || !self.liquid.is_empty();
            let has_additive = !additive_items.is_empty();
            if has_opaque {
                if waiting {
                    let (t, v) = crate::hdr_pair::current().ok_or_else(|| bad("the scene colour pair of the waiting weighted passes"))?;
                    self.resolve.encode(encoder, &t, &v)?;
                    crate::weighted_frame::resolved(encoder, &self.sum_view, &self.reveal_view, hdr);
                    waiting = false;
                }
                let out = crate::hdr_pair::follow(hdr_view);
                let mut colors = vec![Some(wgpu::RenderPassColorAttachment { view: &out, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })];
                let will_resolve = has_weighted || has_additive;
                let ts = ts_pair(first, !soft_pending && !will_resolve);
                first = false;
                self.encode_pass_items(encoder, &mut colors, depth_view, caster, &mut caster_depth, &opaque_items, ParticlePass::Opaque, None, ts, st)?;
            }
            let will_resolve = has_weighted || has_additive || waiting;
            if soft_pending {
                let ts = ts_pair(first, !will_resolve);
                self.encode_soft_depth(encoder, ts);
                first = false;
                soft_pending = false;
            }
            if has_weighted {
                let [sum_load, reveal_load] = if waiting {
                    [wgpu::LoadOp::Load; 2]
                } else {
                    [wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), wgpu::LoadOp::Clear(wgpu::Color::WHITE)]
                };
                let mut colors = vec![
                    Some(wgpu::RenderPassColorAttachment { view: &self.sum_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: sum_load, store: wgpu::StoreOp::Store } }),
                    Some(wgpu::RenderPassColorAttachment { view: &self.reveal_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: reveal_load, store: wgpu::StoreOp::Store } }),
                ];
                let ts = ts_pair(first, false);
                first = false;
                self.encode_pass_items(encoder, &mut colors, depth_view, caster, &mut caster_depth, &weighted_items, ParticlePass::Weighted, extra_weighted.take(), ts, st)?;
            }
            if has_additive {
                let mut colors = vec![Some(wgpu::RenderPassColorAttachment { view: &self.add_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } })];
                let ts = ts_pair(first, false);
                first = false;
                self.encode_pass_items(encoder, &mut colors, depth_view, caster, &mut caster_depth, &additive_items, ParticlePass::Additive, None, ts, st)?;
            }
            if let Some(t) = low {
                self.encode_upsample(t, encoder, has_additive);
            }
            if will_resolve {
                let out = crate::hdr_pair::follow(hdr_view);
                let hdr_now = crate::hdr_pair::current().filter(|_| crate::hdr_pair::index_of(hdr).is_some()).map(|(t, _)| t).unwrap_or_else(|| hdr.clone());
                let ts = ts_pair(first, true);
                self.resolve.encode_with_options(encoder, &hdr_now, &out, has_weighted || waiting, has_additive || low.is_some(), ts)?;
                if has_weighted || waiting {
                    crate::weighted_frame::resolved(encoder, &self.sum_view, &self.reveal_view, hdr);
                }
            }
        } else {
            for &kind in stages.kinds {
                if soft_pending && kind != ParticlePass::Opaque {
                    self.encode_soft_depth(encoder, begin(first));
                    first = false;
                    soft_pending = false;
                }
                let items: Vec<_> = self.frame_items.iter().filter(|x| x.pass == kind && (low.is_none() || self.level(x) == 0)).collect();
                if items.is_empty() && (kind == ParticlePass::Opaque || (kind == ParticlePass::Weighted && extra_weighted.is_none() && low.is_none() && self.liquid.is_empty() && !waiting)) {
                    continue;
                }
                if waiting && kind != ParticlePass::Weighted {
                    let (t, v) = crate::hdr_pair::current().ok_or_else(|| bad("the scene colour pair of the waiting weighted passes"))?;
                    self.resolve.encode(encoder, &t, &v)?;
                    crate::weighted_frame::resolved(encoder, &self.sum_view, &self.reveal_view, hdr);
                    waiting = false;
                }
                let out = crate::hdr_pair::follow(hdr_view);
                let hdr_now = crate::hdr_pair::current().filter(|_| crate::hdr_pair::index_of(hdr).is_some()).map(|(t, _)| t).unwrap_or_else(|| hdr.clone());
                let mut colors = if kind == ParticlePass::Weighted {
                    let [sum, reveal] = if waiting {
                        [wgpu::LoadOp::Load; 2]
                    } else {
                        [wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), wgpu::LoadOp::Clear(wgpu::Color::WHITE)]
                    };
                    vec![
                        Some(wgpu::RenderPassColorAttachment { view: &self.sum_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: sum, store: wgpu::StoreOp::Store } }),
                        Some(wgpu::RenderPassColorAttachment { view: &self.reveal_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: reveal, store: wgpu::StoreOp::Store } }),
                    ]
                } else {
                    vec![Some(wgpu::RenderPassColorAttachment { view: &out, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })]
                };
                let ts = ts_pair(first, kind == ParticlePass::Additive);
                first = false;
                let extra = if kind == ParticlePass::Weighted { extra_weighted.take() } else { None };
                self.encode_pass_items(encoder, &mut colors, depth_view, caster, &mut caster_depth, &items, kind, extra, ts, st)?;
                if kind == ParticlePass::Weighted {
                    if let Some(t) = low {
                        self.encode_upsample(t, encoder, false);
                    }
                    self.resolve.encode_with_options(encoder, &hdr_now, &out, true, low.is_some(), None)?;
                    crate::weighted_frame::resolved(encoder, &self.sum_view, &self.reveal_view, hdr);
                    waiting = false;
                }
            }
        }
        if soft_pending {
            self.encode_soft_depth(encoder, begin(first));
        }
        st.encode_ms = t0.elapsed().as_secs_f64() * 1e3;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_pass_items<'a>(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        colors: &mut [Option<wgpu::RenderPassColorAttachment<'_>>],
        depth_view: &'a wgpu::TextureView,
        caster: Option<&'a crate::classfx::paladin_aura::caster_depth::CasterDepth>,
        caster_depth: &mut Option<&'a wgpu::TextureView>,
        items: &[&Item],
        kind: ParticlePass,
        mut extra_weighted: Option<&mut dyn FnMut(&mut wgpu::RenderPass<'_>) -> usize>,
        ts: Option<wgpu::RenderPassTimestampWrites<'_>>,
        st: &mut ParticleGpuStats,
    ) -> Result<()> {
        let mut items = items.to_vec();
        if kind != ParticlePass::Opaque {
            items.sort_by_key(|i| i.behind_caster); // Order-independent blends: one pass for each depth
        }
        let mut remaining = &items[..];
        let mut liquid_done = kind != ParticlePass::Weighted;
        loop {
            let use_caster = |i: &Item| i.behind_caster && caster.is_some();
            let protected = remaining.first().is_some_and(|i| use_caster(i));
            let end = remaining.iter().position(|i| use_caster(i) != protected).unwrap_or(remaining.len());
            let (group, rest) = remaining.split_at(end);
            if protected && caster_depth.is_none() {
                *caster_depth = caster.map(|c| c.build(encoder));
            }
            let depth = if protected { caster_depth.unwrap_or(depth_view) } else { depth_view };
            let timestamp_writes = ts.as_ref().map(|t| wgpu::RenderPassTimestampWrites {
                query_set: t.query_set,
                beginning_of_pass_write_index: t.beginning_of_pass_write_index.filter(|_| remaining.len() == items.len()),
                end_of_pass_write_index: t.end_of_pass_write_index.filter(|_| rest.is_empty()),
            }).filter(|t| t.beginning_of_pass_write_index.is_some() || t.end_of_pass_write_index.is_some());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("original map particle pass"),
                color_attachments: colors,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: depth, depth_ops: opaque_depth_write(kind).then_some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: None }),
                timestamp_writes,
                ..Default::default()
            });
            pass.set_viewport(0., 0., self.extent[0] as f32, self.extent[1] as f32, 0., 1.);
            pass.set_scissor_rect(0, 0, self.extent[0], self.extent[1]);
            self.draw_group(&mut pass, group, st.war_cry_frame.as_deref_mut())?;
            if !liquid_done && (!protected || rest.is_empty()) {
                st.weighted_draws += self.liquid.encode(&mut pass);
                liquid_done = true;
            }
            if kind == ParticlePass::Weighted && let Some(record) = extra_weighted.take() {
                st.weighted_draws += record(&mut pass);
            }
            drop(pass);
            if opaque_depth_write(kind) {
                if protected { caster.unwrap().commit_opaque(encoder); }
                *caster_depth = None;
            }
            if rest.is_empty() { break; }
            for target in colors.iter_mut().flatten() { target.ops.load = wgpu::LoadOp::Load; }
            remaining = rest;
        }
        Ok(())
    }

    /// The soft depth t38 from the current scene depth (one full-screen pass).
    fn encode_soft_depth(&self, encoder: &mut wgpu::CommandEncoder, timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>) {
        let Some(soft) = self.soft.as_ref() else { return };
        let colors = [Some(wgpu::RenderPassColorAttachment { view: &soft.view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } })];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("887 current D32 -> soft-depth absoluteR32 t38"), color_attachments: &colors, timestamp_writes, ..Default::default() });
        pass.set_pipeline(&soft.pipeline);
        pass.set_bind_group(0, &soft.group, &[]);
        pass.set_viewport(0., 0., self.extent[0] as f32, self.extent[1] as f32, 0., 1.);
        pass.draw(0..3, 0..1);
    }
    fn draw_group(&self, pass: &mut wgpu::RenderPass<'_>, group: &[&Item], mut trace: Option<&mut crate::classfx::war_cry_trace::Frame>) -> Result<()> {
        let sorted = sort_order_independent_items(group, |rid| self.records.get_by_id(rid).pair);
        let items = sorted.as_deref().unwrap_or(group);
        let mut offs = Vec::with_capacity(16);
        let mut state = PassStateTracker::default();
        for it in items {
            if it.ring == usize::MAX {
                continue;
            }
            let rg = self.records.get_by_id(it.record_id);
            let gpu = self.pairs[rg.pair].as_ref().expect("a drawn record's pair is built with it");
            let groups = self.groups.get_by_id(it.group_id).ok_or_else(|| bad("shared draw group dropped between update and encode"))?;
            if state.need_pipeline(rg.pair) {
                pass.set_pipeline(&gpu.pipeline);
            }
            if let Some(batch_idx) = it.batch {
                let p = &self.placed[batch_idx];
                let (g0, ib) = (p.group.as_ref().ok_or_else(|| bad("batch group not built"))?, &self.gib.as_ref().ok_or_else(|| bad("batch index ring"))?.0);
                let vb = &self.vb.as_ref().ok_or_else(|| bad("batch vertex ring"))?.0;
                let (o, n) = it.vb.ok_or_else(|| bad("batch vertices"))?;
                offs.clear();
                offs.extend(gpu.dynamic[0].iter().map(|d| match d {
                    Dyn::Bank(c) => at(&self.cpu.places[it.ring], *c),
                    Dyn::Stream => p.stream.0 as u32,
                }));
                let bg0_key = match p.group_key {
                    Some((gid, bucket)) => BgKey::Batch(gid, bucket),
                    None => BgKey::BatchUnique(batch_idx),
                };
                if state.need_bind_group(0, bg0_key, &offs) {
                    pass.set_bind_group(0, g0, &offs);
                }
                let offs1 = offsets(&gpu.dynamic[1], &self.cpu.places, it.ring, &mut offs);
                if state.need_bind_group(1, BgKey::Shared(it.group_id), offs1) {
                    pass.set_bind_group(1, &groups[1], offs1);
                }
                if state.need_vb(VbKey::Ring(o, n)) {
                    pass.set_vertex_buffer(0, vb.slice(o..o + n));
                }
                if state.need_ib(IbKey::BatchRing) {
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                }
                debug_assert_eq!(p.ib.0 % 4, 0);
                let first_index = (p.ib.0 / 4) as u32;
                pass.draw_indexed(first_index..first_index + p.ib.1, 0, 0..1);
                if let Some(frame) = trace.as_deref_mut() {
                    frame.encoded(it.instance, p.ib.1);
                }
                continue;
            }
            let offs0 = offsets(&gpu.dynamic[0], &self.cpu.places, it.ring, &mut offs);
            if state.need_bind_group(0, BgKey::Shared(it.group_id), offs0) {
                pass.set_bind_group(0, &groups[0], offs0);
            }
            let offs1 = offsets(&gpu.dynamic[1], &self.cpu.places, it.ring, &mut offs);
            if state.need_bind_group(1, BgKey::Shared(it.group_id), offs1) {
                pass.set_bind_group(1, &groups[1], offs1);
            }
            match (it.vb, &self.vb) {
                (Some((o, n)), Some((vb, _))) => {
                    if state.need_vb(VbKey::Ring(o, n)) {
                        pass.set_vertex_buffer(0, vb.slice(o..o + n));
                    }
                }
                _ => {
                    if state.need_vb(VbKey::Shared(Arc::as_ptr(&rg.vertex) as usize)) {
                        pass.set_vertex_buffer(0, rg.vertex.slice(..));
                    }
                }
            }
            if state.need_ib(IbKey::Shared(Arc::as_ptr(&rg.index) as usize)) {
                pass.set_index_buffer(rg.index.slice(..), wgpu::IndexFormat::Uint32);
            }
            pass.draw_indexed(0..rg.count, 0, 0..1);
            if let Some(frame) = trace.as_deref_mut() {
                frame.encoded(it.instance, rg.count);
            }
        }
        Ok(())
    }
}

fn sort_order_independent_items<'a>(group: &[&'a Item], pair_of: impl Fn(usize) -> usize) -> Option<Vec<&'a Item>> {
    if group.len() <= 1 || group.iter().any(|it| it.pass == ParticlePass::Opaque) {
        return None;
    }
    let mut sorted = group.to_vec();
    sorted.sort_by_key(|it| (pair_of(it.record_id), it.batch.is_some(), it.group_id, it.record_id));
    Some(sorted)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BgKey {
    Shared(usize),
    Batch(usize, u64),
    BatchUnique(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VbKey {
    Shared(usize),
    Ring(u64, u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IbKey {
    Shared(usize),
    BatchRing,
}

#[derive(Default)]
struct PassStateTracker {
    pipeline: Option<usize>,
    bind_group: [Option<BgKey>; 2],
    dyn_offs: [Vec<u32>; 2],
    vb: Option<VbKey>,
    ib: Option<IbKey>,
}

impl PassStateTracker {
    fn need_pipeline(&mut self, pair: usize) -> bool {
        if self.pipeline == Some(pair) {
            return false;
        }
        self.pipeline = Some(pair);
        // Distinct shader pairs own distinct pipeline layouts, so previously bound groups are invalidated.
        self.bind_group = [None, None];
        self.dyn_offs[0].clear();
        self.dyn_offs[1].clear();
        true
    }

    fn need_bind_group(&mut self, slot: usize, key: BgKey, offs: &[u32]) -> bool {
        if self.bind_group[slot] == Some(key) && self.dyn_offs[slot].as_slice() == offs {
            return false;
        }
        self.bind_group[slot] = Some(key);
        self.dyn_offs[slot].clear();
        self.dyn_offs[slot].extend_from_slice(offs);
        true
    }

    fn need_vb(&mut self, key: VbKey) -> bool {
        if self.vb == Some(key) {
            return false;
        }
        self.vb = Some(key);
        true
    }

    fn need_ib(&mut self, key: IbKey) -> bool {
        if self.ib == Some(key) {
            return false;
        }
        self.ib = Some(key);
        true
    }
}

/// Separate 0-cleared additive accumulation target composited through `ps_transparent_resolve` `t13`.
/// Off switch: `D2R_SEPARATE_ADDITIVE=0` draws additive particles directly into scene HDR after resolve.
fn separate_additive_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SEPARATE_ADDITIVE").map_or(true, |v| v != "0"))
}

fn additive_target(device: &wgpu::Device, extent: [u32; 2]) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("original particle additive accumulation (resolve t13)"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: crate::formats::hdr_format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        texture_binding_view_dimension: None,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    (tex, view)
}

/// prep joint: the parts of `encode_passes` one call encodes. [`Stages::ALL`] is the former whole
/// sequence (soft depth, then opaque, weighted with its resolve, additive); `encode_joint_preview` encodes two
/// instances stage by stage.
#[derive(Clone, Copy)]
struct Stages {
    soft: bool,
    kinds: &'static [ParticlePass],
}
impl Stages {
    const ALL: Self = Self { soft: true, kinds: &[ParticlePass::Opaque, ParticlePass::Weighted, ParticlePass::Additive] };
    const fn only(soft: bool, kinds: &'static [ParticlePass]) -> Self {
        Self { soft, kinds }
    }
}

/// Paladin caster-depth aura (`paladin_aura::uses_caster_depth` or any actor's live `EnableAuraStencil` overlay):
/// a ground layer that lies behind any actor (local hero, merc, party member, summon, monster) is drawn through the
/// posed caster-depth path. One predicate for the serial `draw_particle` and the split `pcpu` pre-pass.
fn behind_caster(aura: u32, streamer: &ParticleStreamer, program: &str, instance: u64, record: usize) -> bool {
    (crate::classfx::paladin_aura::uses_caster_depth(aura)
        || crate::classfx::paladin_aura::connected_depth_on())
        && crate::classfx::paladin_aura::ground_program(program)
        && streamer.casts.iter().any(|cast| cast.ground_layer_behind_player(instance, record))
}

/// The split particle update (PF5 particle CPU).
mod pcpu;
/// transp (OP3): Transparency Quality reduced-resolution transparent passes.
mod levels;
mod transp;
/// The shared images per record.
pub mod census;
/// The opt-in class-aware cast preload (D2R_CLASS_PRELOAD=1; unset = unchanged).
pub mod classpre;
/// The deferred cast build streamed per effect (no frame wait on a first cast).
pub(crate) mod stream;
mod first_use;
mod liquid_ahead;
mod pipes; // The cast stream's pairs built on worker threads
/// Record texture keys by path, no read for a known unchanged file.
pub(crate) mod pathkey;
/// imageshare (perfb PF4, integrated by hitch): opt-in image reuse between particle caches of one device.
pub mod imageshare;
mod pair_keep;
pub use pair_keep::{
    PARTICLE_PAIRS_KEEP_ENV, clear_all_pair_caches, clear_cpu_pair_cache, cpu_pair_cache_stats,
    pair_pipeline_cache_generation, pair_pipeline_cache_stats, particle_pairs_keep_from,
    particle_pairs_keep_on, release_pair_pipeline_cache,
};

#[cfg(all(test, windows))]
mod soft_rogue;

#[cfg(test)]
mod tests {
    /// Crash regression (replaces the leak slot test). Exercise N cast lifecycles through the
    /// production frame-ring placement. Nothing is kept per instance: each frame places only its own
    /// draws, the ring capacity is the busiest frame's draws (power of two from 64) and stays there,
    /// and after the casts end a frame holds only the map draws again. The bind-group key is per
    /// (pair, textures, samplers), so a second instance of the same record shares its groups.
    /// The shared bind-group key separates the sorccold orb's sRGB and UNORM
    /// views and their stored level counts.
    #[test]
    fn native_material_wgpu_format_matches_direct_for_uber_normal_formats() {
        use d2r_assets::texture::SourceViewFormat;
        for (view, tag, srgb, expected) in [
            (SourceViewFormat::Rgba8Unorm, 31, false, wgpu::TextureFormat::Rgba8Unorm),
            (SourceViewFormat::Bc3RgbaUnorm, 61, false, wgpu::TextureFormat::Bc3RgbaUnorm),
            (SourceViewFormat::Bc3RgbaUnormSrgb, 62, true, wgpu::TextureFormat::Bc3RgbaUnormSrgb),
        ] {
            let packed = native_material_wgpu_format(view.dxgi_format()).expect("packed format");
            let direct = direct_bcn_wgpu_format(tag, srgb).expect("direct format");
            assert_eq!(packed, expected);
            assert_eq!(packed, direct);
        }
        assert_eq!(
            native_material_wgpu_format(SourceViewFormat::Bc4RUnorm.dxgi_format()),
            Some(wgpu::TextureFormat::Bc4RUnorm),
        );
        assert_eq!(native_material_wgpu_format(0), None);
    }

    #[test]
    fn group_key_carries_view_format_and_levels() {
        let (srgb, unorm) = (wgpu::TextureFormat::Rgba8UnormSrgb, wgpu::TextureFormat::Rgba8Unorm);
        assert_eq!(view_key(srgb, 9), view_key(srgb, 9));
        assert_ne!(view_key(srgb, 9), view_key(unorm, 9));
        assert_ne!(view_key(unorm, 9), view_key(unorm, 1));
    }
    #[test]
    fn cast_lifecycles_keep_the_frame_ring_bounded() {
        let mut cpu = RingCpu::default();
        let (bank, stream) = (vec![7u8; BANK], vec![9u8; STREAM]);
        let quad = vec![1u8; 4 * 76];
        let mut instances: BTreeMap<u64, usize> = (0..5u64).map(|s| (s, 3)).collect(); // 5 map instances x 3 records
        let mut next = 1u64 << 40;
        let mut ends: Vec<(u64, u64)> = Vec::new();
        let (mut cap, mut most) = (0usize, 0usize);
        for frame in 0..4000u64 {
            if frame < 3000 && frame % 40 == 0 {
                for k in 0..23u64 {
                    instances.insert(next, if k < 3 { 2 } else { 1 });
                    ends.push((next, frame + 30 + (k * 7) % 170));
                    next += 1;
                }
            }
            ends.retain(|&(s, end)| if frame > end { instances.remove(&s); false } else { true });
            let draws: usize = instances.values().sum();
            cap = ring_cap(cap, draws);
            most = most.max(draws);
            cpu.begin();
            for (i, (_, &n)) in instances.iter().enumerate() {
                for r in 0..n {
                    let (at, vb) = cpu.push(&bank, &stream, (r == 0 && i % 2 == 0).then_some(&quad[..]));
                    assert!(at < cap, "every draw has a ring place");
                    if let Some((o, l)) = vb {
                        assert_eq!((o % 4, l), (0, quad.len() as u64), "vertex ring places are 4-aligned");
                    }
                }
            }
            assert_eq!((cpu.draws, cpu.bank_bytes().len(), cpu.stream_bytes().len()), (draws, BANK, draws * STREAM), "equal banks are stored once");
        }
        assert_eq!(cpu.draws, 15, "after the last cast only the map draws are placed");
        assert_eq!(cap, most.next_power_of_two().max(64), "capacity = the busiest frame, not the casts made (75 x 26 instance records)");
        assert!(cap * (BANK + STREAM) < 2 << 20, "ring bytes {} for {most} draws at most", cap * (BANK + STREAM));
        assert_eq!(ring_cap(cap, 3), cap, "never shrinks below the high-water mark");
        let mut offs = Vec::new();
        cpu.begin();
        (0..6u8).for_each(|b| cpu.push_bank(&[b; BANK], b < 4));
        assert_eq!(offsets(&[Dyn::Bank(0), Dyn::Bank(1024), Dyn::Stream], &cpu.places, 3, &mut offs), [3 * 3072, 3 * 3072 + 1024, 3 * 512]);
        assert!(offsets(&[Dyn::Bank(2560), Dyn::Stream], &cpu.places, 5, &mut offs).iter().all(|o| o % 256 == 0), "dynamic offsets keep the 256 alignment");
        assert_eq!(offs.len(), 2, "the reused Vec holds only the last draw's offsets");
    }
    use super::*;

    #[test]
    fn pair_retry_timing_separates_missing_keys_from_shifted_profiles() {
        let mut stats = PairRetryTiming::default();
        stats.retry(false, "abc#opaque", 200);
        stats.retry(false, "abc", 90);
        stats.retry(true, "abc", 7);
        stats.retry(true, "abc#opaque", 8);
        assert_eq!(stats.missing_opaque, (1, 200));
        assert_eq!(stats.missing_other, (1, 90));
        assert_eq!(stats.shifted, (2, 15));
        assert_eq!(stats.reused, 0);
    }
    #[test]
    #[ignore = "CPU replay of the original installed Succubus flight packet and its translator"]
    fn installed_displacement_material_bindings() {
        let bundle = PathBuf::from(std::env::var_os("D2R_SUCCUBUS_FLIGHT").unwrap());
        let root = bundle.parent().and_then(Path::parent).unwrap();
        let flight = ParticleEffect::load("succubus-flight", &bundle, root).unwrap();
        let mut manifests = Vec::new();
        for index in [2, 3] {
            let rec = &flight.records[index];
            assert_eq!(rec.vs.2, DISPLACEMENT_T13_VS);
            let translation = translate_pair(root, rec, 0, None);
            translation.validated.unwrap().unwrap();
            let (bindings, _) = pair_bindings(&translation.prepared.unwrap().unwrap()).unwrap();
            let t13 = bindings[0].iter().find(|r| r.class == RegisterClass::ShaderResource && r.register == 13).unwrap();
            let s0 = bindings[0].iter().find(|r| r.class == RegisterClass::Sampler && r.register == 0).unwrap();
            assert_eq!((t13.group, t13.binding, s0.group, s0.binding), (0, 45, 0, 64));
            let texture_layout = layout_entry_with_lighting(t13, wgpu::ShaderStages::VERTEX).unwrap();
            let sampler_layout = layout_entry_with_lighting(s0, wgpu::ShaderStages::VERTEX).unwrap();
            assert_eq!(texture_layout.visibility, wgpu::ShaderStages::VERTEX);
            assert_eq!(texture_layout.ty, wgpu::BindingType::Texture {
                view_dimension: wgpu::TextureViewDimension::D2,
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                multisampled: false,
            });
            assert_eq!(sampler_layout.visibility, wgpu::ShaderStages::VERTEX);
            assert_eq!(sampler_layout.ty, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering));
            let displacement = material_texture_slot(rec, 0, t13.register).unwrap();
            let alpha_mask = material_texture_slot(rec, 1, 13).unwrap();
            assert_eq!((displacement, alpha_mask), (8, 3));
            let image = &flight.textures[index][displacement];
            assert_eq!(image, &flight.textures[index][alpha_mask]);
            assert_eq!(hash(&std::fs::read(image).unwrap()), "74ebd720cee9a06ebbd6008d1ff58ce16c5dc062cbb69869741e1599a289497f");
            assert_eq!(material_sampler(rec, 0).unwrap(), (1, 1));
            println!("Succubus record {index}: vertex t13 -> group 0 binding 45 slot 8, s0 -> group 0 binding 64 repeat/aniso1");
            manifests.push(bindings);
        }
        assert_eq!(manifests[0], manifests[1]);

        let ordinary = &flight.records[1];
        assert_ne!(ordinary.vs.2, DISPLACEMENT_T13_VS);
        assert!(material_texture_slot(ordinary, 0, 13).is_err());
        assert_eq!(material_texture_slot(ordinary, 1, 13).unwrap(), 3);
        assert_ne!(flight.textures[1][3], flight.textures[1][8]);
        let legacy = shader_caller(&shader_source(root, ordinary, Stage::Vertex).unwrap()).unwrap();
        let t18 = legacy.resources.iter().find(|r| r.class == RegisterClass::ShaderResource && r.register == 18).unwrap();
        assert_eq!((t18.group, t18.binding, material_texture_slot(ordinary, 0, 18).unwrap()), (0, 50, 8));
        println!("Ordinary record 1: existing vertex t18 -> group 0 binding 50 slot 8, distinct fragment t13 slot 3");
    }

    #[test]
    #[ignore = "requires the original prepared Hammer bundle and patched translator"]
    fn installed_hammer_displacement_pair112() {
        let bundle = PathBuf::from(std::env::var_os("D2R_HAMMER112_BUNDLE").unwrap());
        let root = bundle.parent().and_then(Path::parent).unwrap();
        let mut loaded = ParticleEffect::load("blessedhammer", &bundle, root).unwrap();
        let effect = Arc::get_mut(&mut loaded).unwrap();
        let other_shader = effect.records[0].vs.clone();
        let index = effect.records.iter().position(|r| r.part == 2).unwrap();
        let record = Arc::get_mut(&mut effect.records[index]).unwrap();
        assert!(matches!(record.vs.2.as_str(), HAMMER_DISPLACEMENT_T13_VS | HAMMER_COLOR_DISPLACEMENT_T13_VS));
        assert_eq!(record.ps.2, "34605c9bea1b8aa01b36f1ec33019f5c8383e9b53958d1e412e92571cee1f828");
        let stream_name = "vertex-displacement.d12";
        let stream = record.files.remove(stream_name).unwrap();
        assert_eq!(&stream[..8], b"D2VDS001");
        assert_eq!(stream.len(), 12 + 20 * record.frames);
        let stream_size = stream.len();
        assert!(material_texture_slot(record, 0, 13).is_err());
        record.files.insert(stream_name.into(), stream);
        let slot = material_texture_slot(record, 0, 13).unwrap();
        assert_eq!(slot, 8);
        assert!(std::fs::metadata(&effect.textures[index][slot]).unwrap().len() > 0);
        assert_ne!(effect.textures[index][slot], effect.textures[index][0]);
        let original = std::mem::replace(&mut record.vs, other_shader);
        assert!(material_texture_slot(record, 0, 13).is_err());
        record.vs = original;

        let translation = translate_pair(root, record, 2, None);
        translation.validated.unwrap().unwrap();
        let (bindings, _) = pair_bindings(&translation.prepared.unwrap().unwrap()).unwrap();
        let image = bindings[0].iter().find(|r| r.class == RegisterClass::ShaderResource && r.register == 13).unwrap();
        let sampler = bindings[0].iter().find(|r| r.class == RegisterClass::Sampler && r.register == 0).unwrap();
        assert_eq!((image.group, image.binding, sampler.group, sampler.binding), (0, 45, 0, 64));
        assert_eq!(layout_entry_with_lighting(image, wgpu::ShaderStages::VERTEX).unwrap().ty, wgpu::BindingType::Texture {
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            multisampled: false,
        });
        assert_eq!(layout_entry_with_lighting(sampler, wgpu::ShaderStages::VERTEX).unwrap().ty,
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering));
        assert!(!bindings[1].iter().any(|r| r.class == RegisterClass::ShaderResource && r.binding == 45));
        assert_eq!(material_texture_slot(record, 1, 13).unwrap(), 3);
        println!("Hammer record 2 original VS/PS, t13 -> slot {slot} / binding 45, {stream_size} stream bytes, no fragment alias");
    }

    #[test]
    fn original_blend_states() {
        let w = particle_color_targets(ParticlePass::Weighted);
        assert_eq!(w.len(), 2);
        let r = w[1].as_ref().unwrap().blend.unwrap();
        assert_eq!(r.color.dst_factor, wgpu::BlendFactor::Src);
        assert_eq!(r.alpha.dst_factor, wgpu::BlendFactor::OneMinusSrcAlpha);
        assert_eq!(particle_color_targets(ParticlePass::Additive).len(), 1);
        assert_eq!(vertex_attributes(true).len(), 5);
    }
    /// prep B12: the parallel pair translation gives the serial result (profile names and both
    /// payloads of every pair, in order) for the viewer's generated-mode catalogue, lit and unlit.
    #[test]
    #[ignore = "reads the local particle bundles and translates every pair; CPU only (no device)"]
    fn parallel_pairs_equal_serial() {
        let repo = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let mut keys: BTreeSet<String> = BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
        keys.extend(super::super::experience_orbs::ORB_BUNDLES.iter().map(|(k, _)| k.to_string()));
        keys.extend(super::super::skull::skull_keys().map(str::to_owned));
        for lit in [false, true] {
            let cat = Catalogue::load_with(&repo, &keys, lit).unwrap();
            let t = std::time::Instant::now();
            let (pairs, _, _) = prepare_pairs(&cat, &repo).unwrap();
            let parallel = t.elapsed().as_secs_f64();
            let t = std::time::Instant::now();
            let (mut seen, mut serial) = (BTreeSet::new(), Vec::new());
            for rec in cat.effects.values().flat_map(|e| e.records.iter()) {
                if seen.insert((rec.vs.2.clone(), rec.ps.2.clone())) {
                    if let Some(Ok(p)) = translate_pair(&repo, rec, serial.len(), None).prepared {
                        serial.push(p);
                    }
                }
            }
            let serial_s = t.elapsed().as_secs_f64();
            assert_eq!(pairs.len(), serial.len(), "lit {lit}");
            for (a, b) in pairs.iter().zip(&serial) {
                assert_eq!(a.prepared.profile, b.profile);
                assert_eq!(a.prepared.vertex.payload().bytes_sha256(), b.vertex.payload().bytes_sha256(), "{}", b.profile);
                assert_eq!(a.prepared.fragment.payload().bytes_sha256(), b.fragment.payload().bytes_sha256(), "{}", b.profile);
            }
            eprintln!("lit {lit}: {} pairs equal; parallel {parallel:.2} s, serial {serial_s:.2} s", pairs.len());
        }
    }
    /// prep P2: pairs translated ahead are taken over by `prepare_pairs` for the same
    /// catalogue only (equal results, no translation there), and never for another catalogue.
    #[test]
    #[ignore = "reads the local particle bundles and translates every pair; CPU only (no device)"]
    fn pairs_ahead_taken_over() {
        let repo = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let keys: BTreeSet<String> = BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
        let cat = std::sync::Arc::new(Catalogue::load_with(&repo, &keys, true).unwrap());
        let (plain, _, _) = prepare_pairs(&cat, &repo).unwrap();
        translate_pairs_ahead(&cat, &repo);
        let t = std::time::Instant::now();
        let (ahead, _, _) = prepare_pairs(&cat, &repo).unwrap();
        let taken_s = t.elapsed().as_secs_f64();
        assert!(EARLY_PAIRS.lock().unwrap().is_none(), "consumed");
        assert_eq!(plain.len(), ahead.len());
        for (a, b) in plain.iter().zip(&ahead) {
            assert_eq!(a.prepared.profile, b.prepared.profile);
            assert_eq!(a.prepared.vertex.payload().bytes_sha256(), b.prepared.vertex.payload().bytes_sha256());
            assert_eq!(a.prepared.fragment.payload().bytes_sha256(), b.prepared.fragment.payload().bytes_sha256());
        }
        // Another catalogue: the translations ahead are not used (and are dropped).
        let other = Catalogue::load_with(&repo, &keys, true).unwrap();
        translate_pairs_ahead(&cat, &repo);
        assert!(take_early_pairs(&other).is_none());
        assert!(EARLY_PAIRS.lock().unwrap().is_none(), "dropped");
        // A dropped catalogue: its translations are never taken (the Weak no longer upgrades),
        // whatever catalogue asks next, and they are dropped.
        let gone = std::sync::Arc::new(Catalogue::load_with(&repo, &keys, true).unwrap());
        translate_pairs_ahead(&gone, &repo);
        drop(gone);
        let next = Catalogue::load_with(&repo, &keys, true).unwrap();
        assert!(take_early_pairs(&next).is_none());
        assert!(EARLY_PAIRS.lock().unwrap().is_none(), "dropped after the catalogue");
        eprintln!("{} pairs equal; prepare with pairs ahead {taken_s:.2} s", ahead.len());
    }
    /// prep prefetch: late pairs prefetched for the late build's numbering are taken over
    /// (every pair, byte-equal to the late build's own translation); the late build with the prefetch
    /// gives the same pairs and record map; another numbering takes nothing and the output is still
    /// equal; a prefetch without numbering stops when the late build asks.
    #[test]
    #[ignore = "reads the local particle bundles and translates every pair; CPU only (no device)"]
    fn late_pairs_prefetch_equal() {
        use super::super::castbg::{reset_prefetch_for_test, start_pairs, start_prefetch, take_prefetch};
        let repo = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let keys: BTreeSet<String> = BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
        let cat = Catalogue::load_with(&repo, &keys, true).unwrap();
        let (known, base) = (Known::new(), 7);
        reset_prefetch_for_test();
        let t = std::time::Instant::now();
        let (plain, plain_rec) = late_pairs(&cat.effects, &repo, base, &known).unwrap();
        let plain_s = t.elapsed().as_secs_f64();
        let same = |a: &ShaderPair, b: &ShaderPair| {
            assert_eq!(a.prepared.profile, b.prepared.profile);
            assert_eq!(a.prepared.vertex.payload().bytes_sha256(), b.prepared.vertex.payload().bytes_sha256(), "{}", a.prepared.profile);
            assert_eq!(a.prepared.fragment.payload().bytes_sha256(), b.prepared.fragment.payload().bytes_sha256(), "{}", a.prepared.profile);
            assert_eq!(serde_json::to_vec(&*a.prepared).unwrap(), serde_json::to_vec(&*b.prepared).unwrap(), "{}", a.prepared.profile);
            assert_eq!((a.pass, a.billboard, a.lit, a.painted, &a.validated), (b.pass, b.billboard, b.lit, b.painted, &b.validated));
        };
        let (unique, _) = late_unique(&cat.effects, base, &known).unwrap();
        let shas: Vec<(String, String)> = unique.iter().map(|r| (r.vs.2.clone(), r.ps.2.clone())).collect();
        assert_eq!(shas.len(), plain.len());
        // 1. Same numbering: every pair taken, byte-equal.
        start_prefetch(&cat.effects, &repo);
        start_pairs(base, known.clone());
        let taken = take_prefetch(base, &shas);
        assert_eq!(taken.len(), shas.len(), "every late pair prefetched and taken");
        for (i, t) in taken {
            assert_eq!(t.index(), base + i);
            let p = t.prepared.unwrap().unwrap();
            assert_eq!(serde_json::to_vec(&*p).unwrap(), serde_json::to_vec(&*plain[i].prepared).unwrap(), "{}", p.profile);
        }
        // 2. End to end: the late build with a finished prefetch gives the same pairs and record map.
        start_prefetch(&cat.effects, &repo);
        let t = std::time::Instant::now();
        let (ahead, ahead_rec) = late_pairs(&cat.effects, &repo, base, &known).unwrap();
        let ahead_s = t.elapsed().as_secs_f64();
        assert_eq!(plain_rec, ahead_rec);
        assert_eq!(plain.len(), ahead.len());
        plain.iter().zip(&ahead).for_each(|(a, b)| same(a, b));
        // 3. Another numbering (base + 1): nothing taken, the late build's output still equal.
        reset_prefetch_for_test();
        start_pairs(base + 1, known.clone());
        start_prefetch(&cat.effects, &repo);
        assert!(take_prefetch(base, &shas).is_empty(), "another base is never taken");
        start_prefetch(&cat.effects, &repo);
        let (other, other_rec) = late_pairs(&cat.effects, &repo, base, &known).unwrap();
        assert_eq!(plain_rec, other_rec);
        plain.iter().zip(&other).for_each(|(a, b)| same(a, b));
        // 4. No numbering published: the prefetch stops when the late build asks.
        reset_prefetch_for_test();
        start_prefetch(&cat.effects, &repo);
        let t = std::time::Instant::now();
        assert!(take_prefetch(base, &shas).is_empty());
        assert!(t.elapsed().as_secs_f64() < 5.0, "an unnumbered prefetch stops at once");
        reset_prefetch_for_test();
        // 5. lazy: without a prefetch every pair is a translation to make, equal to the late build's pair; with
        // a prefetch that is stopped, the taken pairs and the translations together are the same pairs.
        let (ready, later, lazy_rec) = late_pairs_lazy(&cat.effects, &repo, base, &known).unwrap();
        assert!(ready.is_empty());
        assert_eq!((later.len(), &lazy_rec), (plain.len(), &plain_rec));
        for (i, translate) in later {
            same(&plain[i - base], &translate().unwrap());
        }
        start_pairs(base, known.clone());
        start_prefetch(&cat.effects, &repo);
        let (ready, later, lazy_rec) = late_pairs_lazy(&cat.effects, &repo, base, &known).unwrap();
        assert_eq!((ready.len() + later.len(), &lazy_rec), (plain.len(), &plain_rec));
        assert!(ready.keys().all(|i| !later.contains_key(i)));
        let taken = ready.len();
        ready.iter().for_each(|(i, p)| same(&plain[i - base], p));
        for (i, translate) in later {
            same(&plain[i - base], &translate().unwrap());
        }
        let order = late_first_use(&repo, &cat.effects, &plain_rec, base, plain.len());
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..plain.len()).collect::<Vec<_>>(), "the first-use order holds every late pair once");
        reset_prefetch_for_test();
        eprintln!("lazy: {} late pairs equal as translations to make; {taken} taken from a stopped prefetch; first-use order {:?}", plain.len(), &order[..order.len().min(12)]);
        eprintln!("prefetch: {} late pairs equal; late build {plain_s:.2} s alone, {ahead_s:.2} s with the prefetch (includes the prefetch run, joined); workers {}", plain.len(), late_workers());
    }
    /// prep prefetch (host measurement, CPU only): the late pairs of the real cast entry (from
    /// `D2R_PREPARED_DIR`; converted there when absent) translated at the background priority with the
    /// worker counts of `D2R_WORKER_ROUNDS` (default 2,4,2,4), back to back; each round numbers the
    /// pairs from a fresh base (1000 + 100 x round), so every profile name is new and the translator
    /// cache misses. No start pairs are known, so the shared pairs are translated too.
    #[test]
    #[ignore = "host measurement: needs game files, the cast entry or its inputs, and a translator; CPU only"]
    fn late_workers_cost() {
        let repo = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let mut cat = Catalogue { effects: BTreeMap::new() };
        let t = std::time::Instant::now();
        super::super::cast::Pending::build(&mut cat, &repo).expect("the cast entry");
        eprintln!("workers: cast entry ready, {} programs in {:.1} s", cat.effects.len(), t.elapsed().as_secs_f64());
        let rounds = std::env::var("D2R_WORKER_ROUNDS").unwrap_or_else(|_| "2,4,2,4".into());
        for (k, w) in rounds.split(',').map(str::trim).enumerate() {
            // SAFETY: the test runs alone (--exact, --test-threads 1); no other thread reads the environment now.
            unsafe { std::env::set_var("D2R_LATE_WORKERS", w) };
            let base = 1000 + 100 * k;
            let t = std::time::Instant::now();
            let (pairs, _) = late_pairs(&cat.effects, &repo, base, &Known::new()).unwrap();
            eprintln!("workers round {k}: {} workers, {} pairs translated in {:.1} s", late_workers(), pairs.len(), t.elapsed().as_secs_f64());
        }
    }
    /// prep B12 (scene item 1a/1b): the record textures decoded ahead equal the serial read +
    /// decode_texture_pixels of `prepare_at` byte for byte (key, extent, RGBA); they are taken for the same
    /// catalogue only; every prepared pair carries its validation.
    #[test]
    #[ignore = "reads the local particle bundles and decodes every texture; CPU only (no device)"]
    fn images_ahead_equal_serial() {
        let repo = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let keys: BTreeSet<String> = BUNDLES.iter().chain(super::super::experience_orbs::ORB_BUNDLES.iter()).map(|(k, _)| k.to_string()).collect();
        let cat = std::sync::Arc::new(Catalogue::load_with(&repo, &keys, true).unwrap());
        let t = std::time::Instant::now();
        let ahead = decode_textures_parallel(&cat);
        let ahead_s = t.elapsed().as_secs_f64();
        let t = std::time::Instant::now();
        let mut serial = 0;
        let mut seen = BTreeSet::new();
        for path in cat.effects.values().flat_map(|e| e.textures.iter().flatten()) {
            if !seen.insert(path.clone()) {
                continue;
            }
            let bytes = std::fs::read(path).unwrap();
            let px = decode_texture_pixels(&bytes).unwrap();
            let (k, a) = ahead.get(path.as_os_str()).unwrap_or_else(|| panic!("{} not decoded ahead", path.display()));
            assert_eq!(*k, hash(&bytes), "{}", path.display());
            assert_eq!((a.width, a.height), (px.width, px.height), "{}", path.display());
            assert!(a.rgba == px.rgba, "{}: RGBA differs", path.display());
            serial += 1;
        }
        let serial_s = t.elapsed().as_secs_f64();
        assert!(serial > 0);
        assert_eq!(serial, ahead.len());
        // Taken for the same catalogue only.
        translate_pairs_ahead(&cat, &repo);
        let other = Catalogue::load_with(&repo, &keys, true).unwrap();
        assert!(take_early_images(&other).is_none());
        assert!(EARLY_IMAGES.lock().unwrap().is_none(), "dropped");
        translate_pairs_ahead(&cat, &repo);
        assert_eq!(take_early_images(&cat).map(|m| m.len()), Some(serial));
        let (pairs, _, _) = prepare_pairs(&cat, &repo).unwrap();
        assert!(pairs.iter().all(|p| matches!(p.validated, Some(Ok(())))), "every pair validated with its translation");
        eprintln!("{serial} images equal; ahead {ahead_s:.2} s (8 threads), serial {serial_s:.2} s; {} pairs validated", pairs.len());
    }
    /// prep P4: the pair cache stores every preparation on the first pass and loads all of them
    /// on the second, with results equal to a plain translation; a corrupt entry is refused,
    /// translated again and rewritten.
    #[test]
    #[ignore = "reads the local 887 bundles; CPU only (no device)"]
    fn pair_cache_store_load() {
        use super::super::pair_cache as pc;
        use std::{fs, io::Read, path::PathBuf};
        use structured_zstd::{decoding::StreamingDecoder, encoding::{compress_slice_to_vec, CompressionLevel}};

        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                pc::set_for_test(None);
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let repo = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let keys: BTreeSet<String> = BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
        let cat = Catalogue::load_with(&repo, &keys, true).unwrap();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("pair_cache_p4_{}_{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let scratch = Scratch(root);
        let dir = scratch.0.join("cold");
        let bundled = pc::bundle_on();
        // set_for_test resets counters, but a bundle at the same path stays in memory.
        // Wait for publication and force the next pass to open a distinct disk snapshot.
        let snapshot = |from: &std::path::Path, phase: &str| {
            if !bundled {
                return from.to_path_buf();
            }
            pc::flush_bundle();
            let next = scratch.0.join(phase);
            fs::create_dir(&next).unwrap();
            fs::copy(from.join("bundle1204.zstb"), next.join("bundle1204.zstb")).unwrap();
            next
        };
        let same = |a: &[ShaderPair], b: &[ShaderPair]| {
            assert_eq!(a.len(), b.len());
            for (a, b) in a.iter().zip(b) {
                assert_eq!(a.prepared, b.prepared);
            }
        };
        clear_cpu_pair_cache();
        pc::set_for_test(None);
        assert!(pc::current().is_none(), "plain pass needs an uncached process");
        let t = std::time::Instant::now();
        let (plain, _, _) = prepare_pairs(&cat, &repo).unwrap();
        let plain_s = t.elapsed().as_secs_f64();
        clear_cpu_pair_cache();
        pc::set_for_test(Some(dir.clone()));
        let (cold, _, _) = prepare_pairs(&cat, &repo).unwrap();
        let n = plain.len();
        assert!(n > 0, "need a stored pair to corrupt");
        assert_eq!(pc::counts(), (0, n, 0), "cold: every pair stored");
        same(&plain, &cold);
        let dir = snapshot(&dir, "warm");
        clear_cpu_pair_cache();
        pc::set_for_test(Some(dir.clone()));
        let t = std::time::Instant::now();
        let (warm, _, _) = prepare_pairs(&cat, &repo).unwrap();
        let warm_s = t.elapsed().as_secs_f64();
        assert_eq!(pc::counts(), (n, 0, 0), "warm: every pair loaded");
        same(&plain, &warm);
        let dir = snapshot(&dir, "repair");
        let mut files: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
        files.sort();
        assert_eq!(files.len(), if bundled { 1 } else { n });
        let first = &files[0];
        let mut bytes = fs::read(first).unwrap();
        let compressed = bundled || first.extension().is_some_and(|ext| ext == "zst");
        if compressed {
            let mut decoder = StreamingDecoder::new(bytes.as_slice());
            decoder.decoder_mut().set_max_window_size(1 << 27).unwrap();
            let mut decoded = Vec::new();
            decoder.read_to_end(&mut decoded).unwrap();
            drop(decoder);
            bytes = decoded;
        }
        if bundled {
            // Damage one store-time validation mark, keeping the other records readable.
            // V1 ends with the marks. V2 and V3 append a 64-byte archive digest.
            assert_eq!(&bytes[..8], b"D2PB1204");
            let end = match u32::from_le_bytes(bytes[8..12].try_into().unwrap()) {
                1 => bytes.len(),
                2 | 3 => bytes.len() - 64,
                version => panic!("unexpected pair bundle version {version}"),
            };
            let marks = end - n;
            assert_eq!(&bytes[marks - 12..marks - 4], b"D2PBVAL1");
            assert_eq!(&bytes[marks - 4..marks], &(n as u32).to_le_bytes());
            assert!(bytes[marks..end].iter().all(|&m| m == 1));
            bytes[marks] = 0;
            if end < bytes.len() {
                let digest = d2r_shader_iridia::sha256(&bytes[..end]);
                bytes[end..].copy_from_slice(digest.as_bytes());
            }
        } else {
            // Keep the file mark intact and break the JSON body in either loose format.
            assert!(bytes.starts_with(pc::STORE_MARK));
            assert_eq!(bytes.pop(), Some(b'}'));
        }
        if compressed {
            bytes = compress_slice_to_vec(&bytes, CompressionLevel::from_level(5));
        }
        fs::write(first, bytes).unwrap();
        clear_cpu_pair_cache();
        pc::set_for_test(Some(dir.clone()));
        let (repaired, _, _) = prepare_pairs(&cat, &repo).unwrap();
        assert_eq!(pc::counts(), (n - 1, 1, 1), "one refused and rewritten");
        same(&plain, &repaired);
        let dir = snapshot(&dir, "verified");
        clear_cpu_pair_cache();
        pc::set_for_test(Some(dir.clone()));
        let (verified, _, _) = prepare_pairs(&cat, &repo).unwrap();
        assert_eq!(pc::counts(), (n, 0, 0), "repaired cache must reload from disk");
        same(&plain, &verified);
        let bytes: u64 = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum();
        eprintln!("{n} pairs: translated {plain_s:.2} s, loaded {warm_s:.2} s; cache {:.1} MB", bytes as f64 / 1e6);
    }
    /// The three placed original pairs prepare through the scene's controlled path.
    /// M3.4: the original lit variants (POPCORN_LIGHTING=1) prepare; report every
    /// resource they declare beyond the unlit soft pairs (inputs a lit draw would need).
    #[test]
    #[ignore = "reads the local 887 lit bundles; CPU only (no device)"]
    fn lit_pairs_declare() {
        let repo = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let mut effects = BTreeMap::new();
        for (key, dir) in &BUNDLES[..3] {
            effects.insert(key.to_string(), ParticleEffect::load(key, &repo.join(dir.replace("package-soft", "package-lit")), &repo).unwrap());
        }
        // Actual original declarations of the lit pairs (the 631 caller contract has no lit CB constructors).
        let mut seen = BTreeSet::new();
        for e in effects.values() {
            for rec in &e.records {
                for stage in [Stage::Vertex, Stage::Fragment] {
                    let src = shader_source(&repo, rec, stage).unwrap();
                    if !seen.insert((format!("{stage:?}"), if stage == Stage::Vertex { rec.vs.2.clone() } else { rec.ps.2.clone() })) {
                        continue;
                    }
                    let report = d2r_shader_iridia::inspect_source(&src).unwrap();
                    let rows: Vec<String> = report.interface["resources"].as_array().unwrap().iter().map(|r| format!("{}{}{}", r["provenance"]["d3d"]["class"].as_str().unwrap_or("?"), r["provenance"]["d3d"]["register"], if r["kind"].is_null() { String::new() } else { format!("({})", r["kind"]) })).collect();
                    eprintln!("lit {stage:?} {}: {}", &(if stage == Stage::Vertex { &rec.vs.2 } else { &rec.ps.2 })[..8], rows.join(" "));
                }
            }
        }
    }
    /// 887c: the original lit pairs (package-lit) prepare through the controlled path with the lit caller
    /// contract (CB0/CB1/CB10[90], light grid t4/t5/t8, t34 cube, t37, t45..t48 3D, s1/s4) and the lit
    /// VFX76 layout; every lit record exports the native cb4[5].z/w words.
    #[test]
    #[ignore = "reads the local 887 lit bundles; CPU only (no device)"]
    fn lit_pairs_prepare() {
        let repo = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let mut effects = BTreeMap::new();
        for (key, dir) in &BUNDLES[..3] {
            effects.insert(key.to_string(), ParticleEffect::load(key, &repo.join(dir.replace("package-soft", "package-lit")), &repo).unwrap());
        }
        let catalogue = Catalogue { effects };
        let (pairs, _, receipt) = prepare_pairs(&catalogue, &repo).unwrap();
        eprintln!("{}", serde_json::to_string_pretty(&receipt).unwrap());
        assert_eq!(pairs.len(), 3);
        for p in &pairs {
            assert!(p.lit && p.billboard);
            let ps = p.prepared.fragment.binding_layout().unwrap().resources;
            let req: Vec<String> = ps.iter().filter(|r| r.physical_binding_required).map(|r| format!("{:?}{}@{}", r.class, r.register, r.binding)).collect();
            eprintln!("lit pair PS required: {}", req.join(" "));
            for r in [0u32, 1, 10] {
                assert!(ps.iter().any(|x| x.class == RegisterClass::ConstantBuffer && x.register == r && x.physical_binding_required), "PS CB{r}");
            }
            assert_eq!(vertex_attributes_with_lighting(true, true).len(), 7);
        }
        let ident: M4 = std::array::from_fn(|i| if i % 5 == 0 { 1. } else { 0. });
        for e in catalogue.effects.values() {
            for rec in &e.records {
                let (cb, _) = export_particles(rec, 1, &ident, &ident, &ident).unwrap();
                assert_eq!(f32::from_le_bytes(cb[1280 + 88..1280 + 92].try_into().unwrap()), 1.0, "cb4[5].z = NormalWrap.WrapFactor");
                assert_eq!(u32::from_le_bytes(cb[1280 + 92..1280 + 96].try_into().unwrap()), 3, "cb4[5].w = 3");
            }
        }
    }
    /// 887c: lit PS pages from the native streamed environment bank (thin.bin, native-host17): light volumes
    /// disabled (CB10[85].w = CB10[86].w = 0 -> t45..t48 unread), one light-grid cell (CB10[13].zw = 1,1),
    /// soft-depth row 53 equal to the exporter's on the read lanes (.x,.z), one directional record, and the
    /// camera rows 9..12 = inverse(view*flip) of the camera decoded from the same bank.
    #[test]
    #[ignore = "reads the local native streamed bank; CPU only"]
    fn lit_environment_pages() {
        let repo = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let b = std::fs::read(repo.join("artifacts/blood-moor-endless151/service52/native-host17/actual02/store/packets/bank-b6ae9beb48e227dee3c79016-1/thin.bin")).unwrap();
        let bank = &b[28..28 + 28 * 1536];
        let (_cb0, cb1, cam, cb10) = lit_pages(bank).unwrap();
        let u = |b: &[u8], row: usize, lane: usize| u32::from_le_bytes(b[row * 16 + lane * 4..row * 16 + lane * 4 + 4].try_into().unwrap());
        let f = |b: &[u8], row: usize, lane: usize| f32::from_le_bytes(b[row * 16 + lane * 4..row * 16 + lane * 4 + 4].try_into().unwrap());
        assert_eq!((u(&cb10, 85, 3), u(&cb10, 86, 3)), (0, 0), "light volumes disabled");
        assert_eq!((u(&cb10, 13, 2), u(&cb10, 13, 3), f(&cb10, 13, 1)), (1, 1, 0.), "one grid cell, mip bias 0");
        assert_eq!((f(&cb10, 53, 0), f(&cb10, 53, 2)), (1., 0.), "soft-depth lanes equal export (1, _, 0)");
        assert_eq!(u(&cb1, 0, 0), 1, "one directional record");
        let c = crate::map_terrain::OriginalCamera::from_bank(bank).unwrap();
        let iv = inverse(&mat(&c.view, &scale([1., 1., -1.]))).unwrap();
        for row in 0..4 {
            for lane in 0..3 {
                assert!((f(&cam, 9 + row, lane) - iv[row * 4 + lane]).abs() < 2e-3 * (1. + iv[row * 4 + lane].abs()), "CB3 row {} lane {lane}", 9 + row);
            }
        }
        assert_eq!((f(&cam, 1, 2), f(&cam, 1, 3)), (1. / 1920., 1. / 1080.));
    }
    #[test]
    #[ignore = "reads installed placed particles or prepared bundles; CPU only (no device)"]
    fn placed_pairs_prepare() {
        let repo = &std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let direct = crate::prepared::packaging::direct::core_direct_pvm_on();
        if direct {
            d2r_assets::gamefiles::require();
        }
        let keys = BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
        let catalogue = Catalogue::load(repo, &keys).unwrap();
        let (pairs, of_record, receipt) = prepare_pairs(&catalogue, repo).unwrap();
        eprintln!("{}", serde_json::to_string_pretty(&receipt).unwrap());
        if direct {
            // Direct binding counts renderer groups. Captured bundles count recorded particles.
            // Fog, mist and FogBase each have one. The altar has both additive and weighted billboards.
            assert_eq!(pairs.len(), 5);
            assert_eq!(of_record.len(), 23);
            let mut sources = BTreeSet::new();
            for ((key, _), expected) in BUNDLES.into_iter().zip([[1usize, 0], [1, 0], [0, 1], [10, 10]]) {
                let mut counts = [0usize; 2];
                for (r, rec) in catalogue.effects[key].records.iter().enumerate() {
                    let p = &pairs[of_record[&(key.to_owned(), r)]];
                    assert_eq!(p.vs.identity().dxbc_sha256, rec.vs.2, "{key} record {r}");
                    assert_eq!(p.ps.identity().dxbc_sha256, rec.ps.2, "{key} record {r}");
                    assert_eq!(p.pass, if rec.additive { ParticlePass::Additive } else { ParticlePass::Weighted });
                    counts[usize::from(!rec.additive)] += 1;
                    sources.insert((&rec.vs.2, &rec.ps.2));
                }
                assert_eq!(counts, expected, "{key} [additive, weighted]");
            }
            assert_eq!(sources.len(), pairs.len());
        } else {
            assert_eq!(pairs.len(), 4);
            assert_eq!(of_record.len(), 14);
        }
        // Original soft variants declare the soft-depth input t38 (binding 76) in every soft record's PS.
        for ((key, r), pi) in &of_record {
            let soft = catalogue.effects[key].records[*r].soft_distance().is_some();
            let t38 = pairs[*pi].prepared.fragment.binding_layout().unwrap().resources.iter().any(|x| x.register == 38 && x.physical_binding_required);
            assert_eq!(soft, t38, "{key} record {r}");
        }
        for (i, p) in pairs.iter().enumerate() {
            // Private diagnostic text of the prepared stages (HLSL with arithmetic controls admitted).
            for (stage, shader) in [("vs", &p.prepared.vertex), ("ps", &p.prepared.fragment)] {
                let module = shader.payload().module().unwrap();
                let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
                let mut opts = naga::back::hlsl::Options::default();
                opts.shader_model = naga::back::hlsl::ShaderModel::V6_2;
                opts.experimental_arithmetic_control_out_results = true;
                let mut text = String::new();
                let r = naga::back::hlsl::Writer::new(&mut text, &opts, &Default::default()).write(&module, &info, None);
                std::fs::write(repo.join(format!("S/particles887/diag/pair{i}-{stage}.private.hlsl")), if r.is_ok() { text } else { format!("{r:?}") }).unwrap();
            }
            let ps = p.prepared.fragment.binding_layout().unwrap().resources;
            eprintln!("pair PS registers {:?}", ps.iter().filter(|r| r.physical_binding_required).map(|r| (format!("{:?}", r.class), r.register)).collect::<Vec<_>>());
        }
        std::fs::write(repo.join("S/particles887/PAIRS887.private.json"), serde_json::to_vec_pretty(&serde_json::json!({"visibility":"private","publish":false,"draft":true,"CPU_only":true,"receipt":receipt})).unwrap()).unwrap();
    }

    #[test]
    fn ahead_osstring_decode_parallel_matches_serial() {
        let dir = std::env::temp_dir().join(format!("ahead-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("tiny.png");
        // Valid 1x1 RGBA PNG (red pixel 255,0,0,255) encoded via png crate or image crate.
        let mut png_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png_bytes, 1, 1);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[255, 0, 0, 255]).unwrap();
        }
        std::fs::write(&p, &png_bytes).unwrap();
        let p2 = dir.join("tiny-dup.png");
        let p3 = dir.join("tiny-known.png");
        std::fs::write(&p2, &png_bytes).unwrap();
        let mut blue_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut blue_bytes, 1, 1);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[0, 0, 255, 255]).unwrap();
        }
        std::fs::write(&p3, &blue_bytes).unwrap();
        let known = std::collections::HashSet::from([hash(&blue_bytes)]);
        let mut ahead = decode_paths_parallel(&[&p, &p2, &p3], &known);
        assert_eq!(ahead.len(), 3);
        assert_eq!(ahead.decoded_len(), 1, "known hash and duplicate content decoded at most once");
        // Visit duplicate path first: still retrieves the single decoded TexturePixels regardless of order.
        let (k2, px2, _) = ahead.take(p2.as_os_str()).expect("dup path present");
        let px2 = px2.expect("first visit gets decoded pixels");
        assert_eq!(k2, hash(&png_bytes));
        assert_eq!((px2.width, px2.height), (1, 1));
        assert_eq!(px2.rgba, vec![255, 0, 0, 255]);
        let (k1, px1, _) = ahead.take(p.as_os_str()).expect("original path present");
        assert_eq!(k1, hash(&png_bytes));
        assert!(px1.is_none(), "second visit of same content hash reuses shared.images");
        let (k3, px3, _) = ahead.take(p3.as_os_str()).expect("known path present");
        assert_eq!(k3, hash(&blue_bytes));
        assert!(px3.is_none(), "already-known hash skipped decode");
        assert!(ahead.is_empty());
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(&p2);
        let _ = std::fs::remove_file(&p3);
        let _ = std::fs::remove_dir(&dir);
    }

    /// A path pathkey knows unchanged keeps its key in the decode made ahead (no hash);
    /// a known key is not decoded again, and a changed file is hashed as before.
    #[test]
    fn ahead_decode_uses_the_memoised_path_key() {
        fn png(width: u32, rgba: &[u8]) -> Vec<u8> {
            let mut out = Vec::new();
            let mut enc = png::Encoder::new(&mut out, width, 1);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(rgba).unwrap();
            out
        }
        let dir = std::env::temp_dir().join(format!("ahead-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("memo.png");
        std::fs::write(&p, png(1, &[255, 0, 0, 255])).unwrap();
        pathkey::note(&p, "memo-key", Some((1, 1)), &mut pathkey::Load::default());
        let mut ahead = decode_paths_parallel(&[&p], &std::collections::HashSet::new());
        let (k, px, _) = ahead.take(p.as_os_str()).expect("memoised path present");
        assert_eq!(k, "memo-key", "the memoised key, not a hash of the bytes");
        assert_eq!(px.expect("an unknown key is decoded").rgba, vec![255, 0, 0, 255]);
        let known = std::collections::HashSet::from(["memo-key".to_owned()]);
        let mut ahead = decode_paths_parallel(&[&p], &known);
        let (k, px, ext) = ahead.take(p.as_os_str()).expect("known memoised path present");
        assert_eq!((k.as_str(), px.is_none(), ext), ("memo-key", true, Some((1, 1))));
        let changed = png(2, &[0, 0, 255, 255, 0, 255, 0, 255]);
        std::fs::write(&p, &changed).unwrap();
        let mut ahead = decode_paths_parallel(&[&p], &known);
        let (k, px, _) = ahead.take(p.as_os_str()).expect("changed path present");
        assert_eq!(k, hash(&changed), "a changed file is hashed");
        assert_eq!(px.expect("changed content decoded").width, 2);
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn soft_depth_gate_skips_when_zero_soft_particles_queued() {
        assert!(!should_encode_soft_depth(true, true, false), "skip linearization when 0 soft particles are active");
        assert!(should_encode_soft_depth(true, true, true), "encode linearization when an active soft particle is queued");
        assert!(!should_encode_soft_depth(false, true, true), "stage without soft flag never linearizes");
        assert!(!should_encode_soft_depth(true, false, true), "missing soft-depth target never linearizes");

        let make_entry = |register: u32, resource: K| BindingManifestEntry {
            source_resource_id: register,
            class: RegisterClass::ShaderResource,
            register,
            space: 0,
            group: 1,
            binding: register,
            resource,
            physical_binding_required: true,
        };
        let tex_2d = K::Texture {
            dimension: "d2".into(),
            arrayed: false,
            multisampled: false,
            sample: "float".into(),
        };
        let non_soft = [
            make_entry(10, tex_2d.clone()),
            make_entry(38, K::Sampler { comparison: false }),
        ];
        assert!(!pair_uses_soft_depth(&non_soft));
        let soft = [
            make_entry(10, tex_2d.clone()),
            make_entry(38, tex_2d),
        ];
        assert!(pair_uses_soft_depth(&soft));
    }

    #[test]
    fn soft_depth_uniform_update_skips_unchanged_and_packs_on_stack() {
        let p33 = 0.0f32;
        let p43 = 1.0f32;
        let cached = [p33.to_bits(), p43.to_bits()];
        // Unchanged projection and far -> 0 buffer writes.
        assert_eq!(soft_depth_uniform_update(cached, 1060.0, true, [p33, p43], 1060.0), None);
        // Camera disabled ignores projection change when far is unchanged.
        assert_eq!(soft_depth_uniform_update(cached, 1060.0, false, [0.5, 2.0], 1060.0), None);
        // Far-only update writes 4 bytes at offset 8.
        let (off, bytes, len) = soft_depth_uniform_update(cached, 1060.0, true, [p33, p43], 800.0).unwrap();
        assert_eq!((off, len), (8, 4));
        assert_eq!(&bytes[..4], &800.0f32.to_le_bytes());
        // Projection-only update writes 8 bytes at offset 0.
        let (off, bytes, len) = soft_depth_uniform_update(cached, 1060.0, true, [0.25, 4.0], 1060.0).unwrap();
        assert_eq!((off, len), (0, 8));
        assert_eq!(&bytes[0..4], &0.25f32.to_le_bytes());
        assert_eq!(&bytes[4..8], &4.0f32.to_le_bytes());
        // Combined projection + far update coalesces into one 12-byte write at offset 0.
        let (off, bytes, len) = soft_depth_uniform_update(cached, 1060.0, true, [0.25, 4.0], 900.0).unwrap();
        assert_eq!((off, len), (0, 12));
        assert_eq!(&bytes[0..4], &0.25f32.to_le_bytes());
        assert_eq!(&bytes[4..8], &4.0f32.to_le_bytes());
        assert_eq!(&bytes[8..12], &900.0f32.to_le_bytes());
    }

    #[test]
    fn direct_bcn_identity_normalizes_case_without_gamefiles() {
        assert_eq!(
            direct_bcn_identity("data/HD/VFX/Textures/White.Texture"),
            direct_bcn_identity("data/hd/vfx/textures/white.texture")
        );
    }

    fn blood_boil_inputs() -> (crate::prepared::packaging::EffectSpec, crate::prepared::packaging::PackOptions) {
        use crate::classfx::warlock_fire::{BLOOD_BOIL, skill};
        use crate::prepared::packaging::PackOptions;
        let game = d2r_assets::gamefiles::require();
        use crate::map_particles::cast::{missile_pack_options, missile_pack_spec};
        let plan = skill(BLOOD_BOIL).unwrap().plan(&|p| game.read(p).map_err(|e| e.to_string())).unwrap();
        let spec = missile_pack_spec(&plan);
        let opt = missile_pack_options(&spec, &plan, PackOptions {
            soft_all_records: true, painted_meshes: true, axial_quads: true,
            default_mesh_adapter: true, omit_liquid: true, liquid_receiver: true,
            ..Default::default()
        });
        (spec, opt)
    }

    #[test]
    #[ignore = "requires installed particle programs and material textures"]
    fn installed_streamed_blood_boil_keeps_native_normal() {
        use crate::map_particles::DirectTexMode;
        use crate::prepared::packaging::direct::{DirectSession, bind_direct_effect};

        let game = d2r_assets::gamefiles::require();
        let session = DirectSession::new(game.mirror()).unwrap();
        let (spec, opt) = blood_boil_inputs();
        let effect = bind_direct_effect(&session, &spec, &opt).unwrap();
        let direct = effect.direct_pvm.as_ref().unwrap();
        assert_eq!(effect.textures.len(), direct.templates.len());

        let mut mapped = Vec::new();
        let mut ordinary = 0;
        for (paths, tpl) in effect.textures.iter().zip(&direct.templates) {
            let slots: Vec<_> = stream::read_ahead_slots(tpl, paths).collect();
            assert_eq!(slots.len(), paths.len());
            for (i, &mode) in tpl.tex_modes.iter().enumerate() {
                assert_eq!(slots[i], (&paths[i], mode));
            }
            if matches!(tpl.convert.layer, 16 | 18) {
                assert_eq!(slots.len(), 11);
                assert_eq!(slots[10], (&paths[10], DirectTexMode::NativeSourceView));
                assert!(paths[10].ends_with("t_fx_fluid_blood_tile_n.texture"));
                mapped.push(tpl.convert.layer);
            } else {
                assert_eq!(slots.len(), 10);
                ordinary += 1;
            }
        }
        assert!(ordinary > 0);
        assert_eq!(mapped, [16, 18]);
    }

    #[test]
    #[ignore = "packs installed Blood Boil assets in a fresh cache"]
    fn installed_uber_normal_pack_matches_direct() {
        use crate::prepared::packaging::{self, direct::{DirectSession, bind_direct_effect}};
        use d2r_assets::prepared::{Cache, Inputs, InstalledGame, Mode, Outputs, Preparer};
        struct BloodBoil(packaging::EffectSpec, packaging::PackOptions);
        impl Preparer for BloodBoil {
            fn kind(&self) -> String { "blood-boil-test".into() }
            fn version(&self) -> u32 { 1 }
            fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
                let session = packaging::Session::new(input, "blood-boil")?;
                packaging::pack_with(&session, &self.0, &self.1, out)?;
                session.write_textures(out)
            }
        }
        let (spec, opt) = blood_boil_inputs();
        let game = d2r_assets::gamefiles::require();
        let direct = bind_direct_effect(&DirectSession::new(game.mirror()).unwrap(), &spec, &opt).unwrap();
        let key = spec.key.clone();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("uber-normal-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let cache = Cache::open(&dir, Mode::On).unwrap();
        let entry = cache.ensure(&BloodBoil(spec, opt), &InstalledGame).unwrap();
        let packed = ParticleEffect::load(&key, &entry.path(&format!("bundles/fx-{key}")), &entry.dir).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for (rec, paths) in packed.records.iter().zip(&packed.textures) {
            if !rec.files.contains_key("uber-normal.d12") {
                assert_eq!(paths.len(), 10);
                continue;
            }
            assert_eq!(paths.len(), 11);
            let image = std::fs::read(&paths[10]).unwrap();
            let index = direct.records.iter().enumerate().position(|(i, r)| direct.textures[i].len() == 11
                && r.vs.2 == rec.vs.2 && r.ps.2 == rec.ps.2).unwrap();
            assert_eq!(image, game.read(direct.textures[index][10].to_str().unwrap()).unwrap());
            seen.insert(paths[10].clone());
        }
        assert_eq!(seen.len(), 1, "both splash layers share a single original texture");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "DX12 hardware, installed shader packages, translator and exclusive HDR pair"]
    fn installed_prewarmed_resolve_pair_handoff_dx12() {
        use crate::{hdr_pair, resolve_translate as t};
        let game = d2r_assets::gamefiles::require();
        let dxbc = t::dxbc_from_containers(&game.read(t::VS_BIN).unwrap(), &game.read(t::PS_BIN).unwrap()).unwrap();
        let [(_, vs), (_, ps)] = t::translate(&dxbc).unwrap().files;
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::DX12;
        desc.backend_options.dx12 = crate::precise_stage::dx12::compiler_options();
        let instance = wgpu::Instance::new(desc);
        let adapter = crate::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        })).unwrap();
        let info = adapter.get_info();
        assert!(matches!(info.device_type, wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu));
        let (device, queue) = crate::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::RG11B10UFLOAT_RENDERABLE,
            required_limits: adapter.limits(), ..Default::default()
        })).unwrap();
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                hdr_pair::unregister();
                hdr_pair::begin_frame();
            }
        }
        assert!(hdr_pair::views_gen().is_none(), "run this test alone");
        let _guard = Reset;
        let texture = |format, width| device.create_texture(&wgpu::TextureDescriptor {
            label: None, size: wgpu::Extent3d { width, height: 8, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let [sum, reveal] = std::array::from_fn(|_| {
            texture(wgpu::TextureFormat::Rgba16Float, 16).create_view(&Default::default())
        });
        let (_add, add) = additive_target(&device, [16, 8]);
        let fmt = crate::formats::hdr_format();
        let [fixed, other, foreign] = std::array::from_fn(|_| texture(fmt, 16));
        let mut resolve = WeightedResolve::prepare_with_additive(
            &device, &queue, (&vs, &ps), "prewarm before HDR registration",
            &sum, &reveal, Some(&add), [16, 8], true,
        ).unwrap();
        let attach = |r: &mut WeightedResolve, hdr| r.attach_scene_pair(&device, hdr, &sum, &reveal, &add);
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut draw = |r: &WeightedResolve, t: &wgpu::Texture, weighted, additive, flips| {
            let view = t.create_view(&Default::default());
            let before = hdr_pair::flips();
            r.encode_with_options(&mut encoder, t, &view, weighted, additive, None).unwrap();
            assert_eq!(hdr_pair::flips() - before, flips);
        };
        hdr_pair::begin_frame();
        attach(&mut resolve, &fixed);
        assert!(resolve.hdr_views.is_none());
        hdr_pair::register(&fixed, &other);
        attach(&mut resolve, &foreign);
        assert!(resolve.hdr_views.is_none());
        draw(&resolve, &fixed, true, true, 0);
        attach(&mut resolve, &fixed);
        let generation = hdr_pair::generation();
        assert_eq!(resolve.hdr_views.as_ref().unwrap().1, generation);
        draw(&resolve, &foreign, true, true, 0);
        draw(&resolve, &fixed, false, false, 0);
        draw(&resolve, &fixed, true, true, 1);
        draw(&resolve, &other, false, true, 1);
        draw(&resolve, &fixed, true, false, 1);
        assert_eq!(hdr_pair::cur(), 1);
        // Re-registering the very same textures must still invalidate the old bindings.
        hdr_pair::register(&fixed, &other);
        draw(&resolve, &fixed, true, true, 0);
        attach(&mut resolve, &fixed);
        assert_ne!(resolve.hdr_views.as_ref().unwrap().1, generation);
        draw(&resolve, &fixed, true, true, 1);
        hdr_pair::register(&fixed, &texture(fmt, 32));
        attach(&mut resolve, &fixed);
        draw(&resolve, &fixed, true, true, 0);
        hdr_pair::unregister();
        draw(&resolve, &fixed, true, true, 0);
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "DX12 hardware, installed shader packages, translator and GPU lock"]
    fn installed_uber_normal_pipelines_dx12() {
        use crate::prepared::shaders::{Features, Uber};
        let game = d2r_assets::gamefiles::require();
        let uber = Uber::new(&|path| Ok(Arc::from(game.read(path)?))).unwrap();
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::DX12;
        desc.backend_options.dx12 = crate::precise_stage::dx12::compiler_options();
        let instance = wgpu::Instance::new(desc);
        let adapter = crate::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        })).unwrap();
        let info = adapter.get_info();
        assert!(matches!(info.device_type, wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu));
        let (device, queue) = crate::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::TEXTURE_COMPRESSION_BC,
            required_limits: adapter.limits(), ..Default::default()
        })).unwrap();
        for billboard in [true, false] {
            let f = Features::from([("POPCORN_LIGHTING".into(), "2".into()), ("SOFT_PARTICLES".into(), "1".into())]);
            let [(vs, v), (ps, p)] = uber.select(&f, billboard).unwrap();
            let folder = PathBuf::from("prepared/uber");
            let mut files = BTreeMap::new();
            let name = if billboard { "billboard-source.d12" } else { "mesh-preview.d12" };
            let mut bytes = if billboard { b"D2NVB101".to_vec() } else { b"D2ICE001".to_vec() };
            bytes.extend_from_slice(&1u32.to_le_bytes());
            if !billboard { bytes.extend_from_slice(&60f32.to_le_bytes()); }
            bytes.extend_from_slice(&(vs.len() as u32).to_le_bytes());
            let vo = bytes.len();
            bytes.extend_from_slice(&vs);
            bytes.extend_from_slice(&(ps.len() as u32).to_le_bytes());
            let po = bytes.len();
            bytes.extend_from_slice(&ps);
            let bytes: Arc<[u8]> = bytes.into();
            files.insert(name.to_string(), bytes.clone());
            let mut rec = ParticleRecord {
                part: 0, additive: false, frames: 1, container: folder.join(name), folder,
                vs: (vo, vs.len(), v.sha256), ps: (po, ps.len(), p.sha256),
                material: [0; 112], physical: 0, store: Default::default(), files, container_bytes: Some(bytes),
            };
            assert!(material_texture_slot(&rec, 1, 20).is_err());
            let mut lit = b"D2LIT001".to_vec();
            for word in [0u32, 3, 0, 0] {
                lit.extend_from_slice(&word.to_le_bytes());
            }
            rec.files.insert("source-lit.d12".to_string(), lit.into());
            assert_eq!(material_texture_slot(&rec, 1, 20).unwrap(), 10);
            assert!(material_texture_slot(&rec, 0, 20).is_err());
            let translated = translate_pair(Path::new("."), &rec, billboard as usize, None);
            let pair = late_pair(&rec, translated).unwrap();
            assert!(pair.lit && pair.billboard == billboard);
            let gpu = pair_gpu(&device, &pair, wgpu::CompareFunction::GreaterEqual, &mut GpuTimings::default()).unwrap();
            assert!(gpu.soft && gpu.bindings[1].iter().any(|b| b.class == RegisterClass::ShaderResource && b.register == 20));
            eprintln!("{}: {} {} + {} {} ready", info.name, v.family, v.index, p.family, p.index);
        }

        // An actual cast also exercises per-layer admission, camera basis,
        // native texture upload and the reflected material sampler.
        use crate::prepared::packaging::direct::{DirectSession, bind_direct_effect};
        let (spec, mut opt) = blood_boil_inputs();
        let session = DirectSession::new(game.mirror()).unwrap();
        let effect = bind_direct_effect(&session, &spec, &opt).unwrap();
        opt.normal_mapped_atlas = false;
        let old = bind_direct_effect(&session, &spec, &opt).unwrap();
        assert_eq!(effect.records.len(), old.records.len());
        let mut mapped = Vec::new();
        let mut shared = SharedResources::default();
        for (i, rec) in effect.records.iter().enumerate() {
            let tpl = &effect.direct_pvm.as_ref().unwrap().templates[i];
            let layer = tpl.convert.layer;
            if !matches!(layer, 16 | 18) {
                assert_eq!(rec.vs, old.records[i].vs);
                assert_eq!(rec.ps, old.records[i].ps);
                assert_eq!(effect.textures[i], old.textures[i]);
                continue;
            }
            assert!(tpl.convert.screen_aligned && rec.billboard());
            assert!(effect.textures[i][10].ends_with("t_fx_fluid_blood_tile_n.texture"));
            assert_ne!(rec.ps.2, old.records[i].ps.2);
            let pair = late_pair(rec, translate_pair(Path::new("."), rec, i, None)).unwrap();
            assert!(pair.lit);
            let mut timings = GpuTimings::default();
            let gpu = pair_gpu(&device, &pair, wgpu::CompareFunction::GreaterEqual, &mut timings).unwrap();
            assert!(gpu.bindings[1].iter().any(|b| b.class == RegisterClass::ShaderResource && b.register == 20));
            let _record = record_gpu(&device, &queue, &effect, i, 0, &gpu.bindings, true, &mut shared, &mut AheadImages::default(), &mut timings).unwrap();
            mapped.push(layer);
        }
        assert_eq!(mapped, [16, 18]);
        eprintln!("Blood Boil layers {mapped:?} bound on DX12, {} records checked", effect.records.len());
    }

    #[test]
    fn pass_state_tracker_deduplicates_and_invalidates_on_pipeline_or_offset_change() {
        let mut st = PassStateTracker::default();
        assert!(st.need_pipeline(0));
        assert!(!st.need_pipeline(0));
        assert!(st.need_bind_group(0, BgKey::Shared(1), &[0, 512, 0]));
        assert!(!st.need_bind_group(0, BgKey::Shared(1), &[0, 512, 0]));
        assert!(st.need_bind_group(0, BgKey::Shared(1), &[3072, 3584, 512]), "dynamic offset change must rebind");
        assert!(st.need_bind_group(1, BgKey::Shared(1), &[]));
        assert!(!st.need_bind_group(1, BgKey::Shared(1), &[]), "static group 1 skips rebind");
        assert!(st.need_vb(VbKey::Shared(0x1000)));
        assert!(!st.need_vb(VbKey::Shared(0x1000)));
        assert!(st.need_ib(IbKey::BatchRing));
        assert!(!st.need_ib(IbKey::BatchRing));

        assert!(st.need_pipeline(2), "pipeline change invalidates both bind groups");
        assert!(st.need_bind_group(0, BgKey::Shared(1), &[3072, 3584, 512]));
        assert!(st.need_bind_group(1, BgKey::Shared(1), &[]));
        assert!(!st.need_vb(VbKey::Shared(0x1000)), "pipeline change keeps vertex buffer bound");
        assert!(!st.need_ib(IbKey::BatchRing), "pipeline change keeps index buffer bound");

        assert!(st.need_bind_group(0, BgKey::Batch(1, 1024), &[0, 512, 256]));
        assert!(!st.need_bind_group(0, BgKey::Batch(1, 1024), &[0, 512, 256]));
        assert!(st.need_bind_group(0, BgKey::Batch(1, 2048), &[0, 512, 256]), "distinct bucket rebinds");
        assert!(st.need_vb(VbKey::Ring(0, 304)));
        assert!(st.need_vb(VbKey::Ring(304, 304)));
        assert!(st.need_ib(IbKey::Shared(0x2000)));
    }

    #[test]
    fn ring_cpu_push_batch_omits_dummy_stream_slots() {
        let mut cpu = RingCpu::default();
        let bank = [3u8; BANK];
        let stream = [7u8; STREAM];
        let verts = [9u8; 4 * 76 * 3];
        cpu.begin();
        let (r0, vb0) = cpu.push(&bank, &stream, None);
        let (r1, vb1) = cpu.push_batch(&bank, &verts);
        let (r2, vb2) = cpu.push_batch(&bank, &verts);
        assert_eq!((r0, r1, r2), (0, 1, 2));
        assert!(vb0.is_none());
        assert_eq!(vb1, Some((0, verts.len() as u64)));
        assert_eq!(vb2, Some((verts.len() as u64, verts.len() as u64)));
        assert_eq!(cpu.bank_bytes().len(), BANK, "equal banks deduplicate to one copy");
        assert_eq!(cpu.stream_bytes().len(), STREAM, "batched slots must not inflate stream uploads");
    }

    #[test]
    fn draws_share_equal_pages_and_read_their_own_bytes() {
        for (stage, r) in [(0, 3), (0, 4), (0, 10), (1, 3), (1, 4), (1, 10)] {
            assert!(PAGES.contains(&(cb_offset(stage, r).unwrap() as usize)));
        }
        assert!((0..PAGES.len()).all(|k| page(k).len() % 256 == 0));
        assert!(inside_page(1024, 256) && !inside_page(1024, 272) && inside_page(2560, 512));
        let mut x = 5u64;
        let mut cpu = RingCpu::default();
        for frame in 0..50 {
            cpu.begin();
            let mut banks = Vec::new();
            for _ in 0..frame * 4 {
                let mut bank = [0u8; BANK];
                for k in 0..PAGES.len() {
                    x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    bank[page(k).end - 1] = ((x >> 40) % [1, 2, 5, 12, 200, 3][k]) as u8;
                }
                cpu.push_bank(&bank, false);
                banks.push(bank);
            }
            assert!(cpu.places.len() == banks.len() && cpu.bank.len() <= banks.len() * BANK);
            for (bank, places) in banks.iter().zip(&cpu.places) {
                for k in 0..PAGES.len() {
                    let pos = at(places, PAGES[k] as u64) as usize;
                    assert!(pos % 256 == 0 && cpu.bank[pos..pos + page(k).len()] == bank[page(k)], "frame {frame}, page {k}");
                }
            }
            assert!(frame < 10 || cpu.bank.len() < banks.len() * BANK * 2 / 3);
        }
    }

    #[test]
    fn order_independent_draw_sort_preserves_opaque_and_groups_transparent_by_pipeline() {
        let mk = |pass, record_id, group_id, batch| Item {
            instance: 1,
            pass,
            behind_caster: false,
            record_id,
            group_id,
            ring: 0,
            vb: None,
            batch,
            level: 0,
        };
        let opaque = [
            mk(ParticlePass::Opaque, 2, 1, None),
            mk(ParticlePass::Opaque, 0, 0, None),
            mk(ParticlePass::Opaque, 1, 0, None),
        ];
        let opaque_refs: Vec<&Item> = opaque.iter().collect();
        assert!(sort_order_independent_items(&opaque_refs, |rid| rid).is_none(), "opaque pass order must never change");

        let weighted = [
            mk(ParticlePass::Weighted, 2, 1, None),
            mk(ParticlePass::Weighted, 0, 0, Some(0)),
            mk(ParticlePass::Weighted, 1, 0, None),
            mk(ParticlePass::Weighted, 3, 1, Some(1)),
        ];
        let w_refs: Vec<&Item> = weighted.iter().collect();
        let pairs = [1usize, 0, 1, 0];
        let sorted = sort_order_independent_items(&w_refs, |rid| pairs[rid]).unwrap();
        let got: Vec<usize> = sorted.iter().map(|it| it.record_id).collect();
        assert_eq!(got, vec![1, 3, 2, 0], "weighted items group by (pair, is_batch, group_id, record_id)");
    }

    /// Every vs_popcorn_mesh_v VERTEX_DISPLACEMENT variant the Default Mesh adapter selects (COLORS and
    /// VERTEX_ALPHA, FRESNEL 0, no skinning) reads the displacement map at vertex t13, so each one must be
    /// accepted by the vertex t13 rule.
    #[test]
    fn installed_displacement_t13_variants() {
        use crate::map_particles::default_mesh::{select, FAMILIES};
        let game = d2r_assets::gamefiles::require();
        let bin = game.read(&format!("data/hd/shaders/{}.bin", FAMILIES[0])).unwrap();
        for (colors, alpha, index) in [(0, 0, 8), (1, 0, 12), (0, 1, 24), (1, 1, 28)] {
            let f: crate::prepared::shaders::Features =
                [("COLORS", colors), ("VERTEX_ALPHA", alpha), ("VERTEX_DISPLACEMENT", 1)].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            let (_, sel) = select(&bin, FAMILIES[0], &f).unwrap();
            println!("t13 1211 COLORS {colors} VERTEX_ALPHA {alpha} index {} sha {}", sel.index, sel.sha256);
            assert_eq!(sel.index, index);
            assert!(displacement_t13_vs(&sel.sha256), "variant {index} reads vertex t13 but is not accepted");
        }
    }
}
