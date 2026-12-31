//! The original Standard pair (map props) translated at first start (pure, no file access).
//!
//! Until 1129 the streamed map drew the Standard pair from `stage14.spirv` / `stage15.spirv`, which
//! lane 875's authored-scene host exported (`STAGE_EXPORT`) after preparing the pair under the
//! authored-scene authority (`prepare_standard_graphics`). The map never has the authored scene's
//! inputs, and it does not need them: it binds the six physical images and a typed NULL
//! descriptor on every other declared image. This module prepares the installed
//! `vs_models_v.bin` / `ps_models_p.bin` (permutation 0) under the separately sealed map authority
//! (`d2r_shader_iridia::caller_projection::standard_map`), with the unchanged Standard668
//! physical caller recipe and source-null projection, and returns the controlled SPIR-V words.
use d2r_shader_iridia::{self as compiler, Stage, TargetContract};
use compiler::caller_projection::standard_map::MapStandardCapability;
use compiler::resource_contract::{BufferView, CallerContract, RegisterClass as C, ResourceContract, ResourceContractKind as K, RESOURCE_REVISION};
use compiler::stage_link::{DrawContract, DRAW_REVISION};

pub type Result<T> = std::result::Result<T, String>;

pub const VS_BIN: &str = "data/hd/shaders/vs_models_v.bin";
pub const PS_BIN: &str = "data/hd/shaders/ps_models_p.bin";
pub const PERMUTATION: u32 = 0;
/// Output names (the payload words as little-endian bytes).
pub const OUT_FILES: [&str; 2] = ["standard-vs.spirv", "standard-ps.spirv"];
/// 3.3.93847 DXBC identities (vs, ps) — informational console line only.
pub const REFERENCE_DXBC_SHA256: [&str; 2] =
    ["86f4e86f236d3c5ae512733c3d54e319f08e6c8c299057eebbb3b6708e262340", "7a396f77cfddbd13aec8f29a33bc1a3262a557fca37dcb8ada0fa97458b5fd1d"];
/// Map host image binding: the six physical images; every other declared image is a typed NULL.
pub const PHYSICAL_IMAGES: [u32; 6] = [10, 11, 12, 34, 35, 37];
pub const NULL_IMAGES: [u32; 12] = [30, 31, 32, 33, 39, 40, 41, 44, 45, 46, 47, 48];

/// The three map Standard variants (translator `standard_map::{PROFILE, SHADOW_PROFILE, DECAL_PROFILE}`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StandardVariant {
    /// Every non-physical image a typed NULL.
    Typed,
    /// t39 / t40 live (directional and spot shadow arrays).
    Shadow,
    /// receives_decals: t39 / t40 and the decal arrays t30 / t31 / t32 live.
    Decal,
}
impl StandardVariant {
    pub fn shadows(self) -> bool {
        self != Self::Typed
    }
    pub fn decals(self) -> bool {
        self == Self::Decal
    }
    fn nulls(self) -> &'static [u32] {
        use compiler::caller_projection::standard_map as map;
        match self { Self::Typed => &NULL_IMAGES, Self::Shadow => &map::SHADOW_NULLS, Self::Decal => &map::DECAL_NULLS }
    }
    #[cfg(feature = "map-traversal")]
    fn profile(self) -> &'static str {
        use compiler::caller_projection::standard_map as map;
        match self { Self::Typed => map::PROFILE, Self::Shadow => map::SHADOW_PROFILE, Self::Decal => map::DECAL_PROFILE }
    }
}

/// One installed program: the container bytes and the permutation's DXBC span inside it.
pub struct Installed {
    pub rel: &'static str,
    pub container: Vec<u8>,
    pub offset: usize,
    pub len: usize,
}
impl Installed {
    pub fn from_container(rel: &'static str, container: Vec<u8>) -> Result<Self> {
        Self::from_container_key(rel, container, PERMUTATION)
    }
    /// Another permutation of the same container (the weighted request of the fade row).
    pub fn from_container_key(rel: &'static str, container: Vec<u8>, key: u32) -> Result<Self> {
        let r = d2r_assets::shader_container::ShaderResource::parse(&container).map_err(|e| format!("{rel}: {}", e.0))?;
        let d = r.dxbc(key).map_err(|e| format!("{rel}#{key}: {}", e.0))?;
        let offset = d.as_ptr() as usize - container.as_ptr() as usize;
        let len = d.len();
        Ok(Self { rel, container, offset, len })
    }
    pub fn dxbc(&self) -> &[u8] {
        &self.container[self.offset..self.offset + self.len]
    }
    fn source(&self, stage: Stage) -> Result<compiler::SourceShader> {
        // The identity names the original resource and the permutation's span in it.
        // the same identity (path, container SHA-256 and length, span and its
        // SHA-256) with each digest computed once; formerly the container was hashed, cloned and hashed
        // again by `extract_original`.
        let resource_sha256 = compiler::shader_payload::source_cache::sha256_memo(&self.container);
        compiler::shader_payload::source_cache::extract_span(self.rel, &self.container, resource_sha256, self.offset, self.len, stage).map_err(|e| e.to_string())
    }
}

fn binding(class: C, register: u32, group: u32, binding: u32, resource: K) -> ResourceContract {
    ResourceContract { class, register, space: 0, count: 1, group, binding, resource }
}
fn view(n: u64, stride: u64) -> BufferView {
    BufferView { source_first_element: 0, source_num_elements: n, source_stride_bytes: stride, source_resource_bytes: n * stride }
}
/// VS: CB0 and CB3, group 0, binding = register, 1536-byte roots.
pub fn vertex_contract() -> CallerContract {
    CallerContract { revision: RESOURCE_REVISION.into(), resources: [0, 3].map(|r| binding(C::ConstantBuffer, r, 0, r, K::ConstantBuffer { bound_bytes: 1536 })).into() }
}
/// PS physical caller (group 1): CBs at the register, images at 32 + register, samplers at
/// 96 + register; t4/t5 structured (4 / 1024 B, one element), t8 a 19-row float4 buffer.
pub fn fragment_contract() -> CallerContract {
    fragment_contract_with_shadows(false)
}

fn fragment_contract_with_shadows(shadows: bool) -> CallerContract {
    fragment_contract_variant(if shadows { StandardVariant::Shadow } else { StandardVariant::Typed })
}

/// The PS physical caller of one variant: the decal receiver binds t30..t32 as float 2D arrays (their source
/// declaration), the shadow variants t39 / t40 as depth arrays.
pub fn fragment_contract_variant(variant: StandardVariant) -> CallerContract {
    let (shadows, decals) = (variant.shadows(), variant.decals());
    let mut r: Vec<ResourceContract> = [0, 1, 2, 3, 4, 6, 10].map(|s| binding(C::ConstantBuffer, s, 1, s, K::ConstantBuffer { bound_bytes: 1536 })).into();
    r.push(binding(C::ShaderResource, 4, 1, 36, K::StructuredBuffer { stride_bytes: 4, view: view(1, 4) }));
    r.push(binding(C::ShaderResource, 5, 1, 37, K::StructuredBuffer { stride_bytes: 1024, view: view(1, 1024) }));
    r.push(binding(C::ShaderResource, 8, 1, 40, K::TypedBuffer { format: "R32G32B32A32_FLOAT".into(), view: view(19, 16) }));
    let mut images: Vec<u32> = PHYSICAL_IMAGES.iter().chain(NULL_IMAGES.iter()).copied().collect();
    images.sort_unstable();
    for s in images {
        let dimension = match s { 33 | 34 => "cube", 45..=48 => "d3", _ => "d2" };
        let arrayed = matches!(s, 39 | 40) || (decals && matches!(s, 30..=32));
        let sample = if shadows && matches!(s, 39 | 40) { "depth" } else { "float" };
        r.push(binding(C::ShaderResource, s, 1, 32 + s, K::Texture { dimension: dimension.into(), arrayed, multisampled: false, sample: sample.into() }));
    }
    for s in [0, 1, 3, 4, 6, 7] {
        r.push(binding(C::Sampler, s, 1, 96 + s, K::Sampler { comparison: s >= 6 }));
    }
    CallerContract { revision: RESOURCE_REVISION.into(), resources: r }
}
fn target() -> TargetContract {
    TargetContract {
        revision: "d2r-iridia50-target-v1".into(),
        backend: "vulkan".into(),
        max_bind_groups: 4,
        max_bindings_per_bind_group: 128,
        max_uniform_buffer_binding_size: 65536,
        max_storage_buffer_binding_size: 268_435_456,
        compute: None,
    }
}
fn list() -> DrawContract {
    DrawContract { revision: DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 }
}

/// Little-endian payload bytes of the two stages (vertex, pixel).
pub struct StandardSpirv {
    pub files: [(&'static str, Vec<u8>); 2],
}
fn words(p: &compiler::PreparedShader) -> Result<Vec<u8>> {
    match p.payload() {
        compiler::shader_payload::ShaderPayload::ControlledSpirv { words, .. } => Ok(words.iter().flat_map(|w| w.to_le_bytes()).collect()),
        other => Err(format!("controlled SPIR-V payload expected, got {}", other.kind())),
    }
}
/// Prepares the pair. Pure: the same installed bytes give the same words.
pub fn translate(vs: &Installed, ps: &Installed) -> Result<StandardSpirv> {
    translate_standard(vs, ps, false)
}

fn translate_standard(vs: &Installed, ps: &Installed, shadows: bool) -> Result<StandardSpirv> {
    translate_variant(vs, ps, if shadows { StandardVariant::Shadow } else { StandardVariant::Typed })
}

pub fn translate_variant(vs: &Installed, ps: &Installed, variant: StandardVariant) -> Result<StandardSpirv> {
    let (v, p) = (vs.source(Stage::Vertex)?, ps.source(Stage::Fragment)?);
    let cap = MapStandardCapability::seal(&v, &p, variant.nulls()).map_err(|e| e.to_string())?;
    let pair = compiler::prepare_standard_map_graphics(&v, &p, &vertex_contract(), &fragment_contract_variant(variant), &list(), &target(), &cap).map_err(|e| format!("Standard pair: {e}"))?;
    Ok(StandardSpirv { files: [(OUT_FILES[0], words(&pair.vertex)?), (OUT_FILES[1], words(&pair.fragment)?)] })
}
pub fn version_notes(vs: &Installed, ps: &Installed) -> Vec<String> {
    [("vs_models_v", vs), ("ps_models_p", ps)]
        .into_iter()
        .zip(REFERENCE_DXBC_SHA256)
        .filter(|((_, i), want)| compiler::sha256(i.dxbc()) != *want)
        .map(|((name, i), want)| format!("standard: VERSION {name}: installed DXBC {} differs from the 3.3.93847 identity {want} (translated as installed)", compiler::sha256(i.dxbc())))
        .collect()
}

/// prep preparer: kind `standard-spirv`, outputs [`OUT_FILES`] plus `NOTES.txt`.
pub struct StandardSpirvPreparer;
impl d2r_assets::prepared::Preparer for StandardSpirvPreparer {
    fn kind(&self) -> String {
        "standard-spirv".into()
    }
    fn version(&self) -> u32 {
        1
    }
    fn label(&self) -> String {
        "prop shader translation".into()
    }
    fn params(&self) -> Vec<u8> {
        format!("authority=map-standard;adapter={};topology=triangle-list", compiler::ADAPTER_REVISION).into_bytes()
    }
    fn prepare(&self, input: &d2r_assets::prepared::Inputs, out: &mut d2r_assets::prepared::Outputs) -> d2r_assets::Result<()> {
        let e = |s: String| d2r_assets::Error(s);
        let vs = Installed::from_container(VS_BIN, input.game(VS_BIN)?.to_vec()).map_err(e)?;
        let ps = Installed::from_container(PS_BIN, input.game(PS_BIN)?.to_vec()).map_err(e)?;
        let notes = version_notes(&vs, &ps);
        for n in &notes {
            eprintln!("{n}");
        }
        input.progress(0, 1, "translating the Standard pair");
        for (name, bytes) in translate(&vs, &ps).map_err(e)?.files {
            out.put(name, bytes)?;
        }
        out.put("NOTES.txt", notes.join("\n").into_bytes())?;
        input.progress(1, 1, "done");
        Ok(())
    }
}

/// The map Standard words: the first-start prepared entry `standard-spirv`, else the installed
/// pair translated now (GameFiles). Returns `(vertex, pixel, source)`.
pub fn map_words() -> Result<(Vec<u8>, Vec<u8>, String)> {
    if let Some(e) = d2r_assets::prepared::get("standard-spirv") {
        let rd = |n: &str| e.read(n).map_err(|x| format!("{n}: {}", x.0));
        return Ok((rd(OUT_FILES[0])?, rd(OUT_FILES[1])?, format!("prepared at first start ({})", e.dir.display())));
    }
    let g = d2r_assets::gamefiles::active().ok_or("Standard translation needs the installed game (GameFiles)")?;
    let rd = |rel: &'static str| Installed::from_container(rel, g.read(rel).map_err(|e| format!("{rel}: {}", e.0))?);
    let (vs, ps) = (rd(VS_BIN)?, rd(PS_BIN)?);
    for n in version_notes(&vs, &ps) {
        eprintln!("{n}");
    }
    let started = std::time::Instant::now();
    let [(_, v), (_, f)] = translate(&vs, &ps)?.files;
    eprintln!("standard: Standard pair translated from the installed game in {:.0} ms", started.elapsed().as_secs_f64() * 1e3);
    Ok((v, f, "translated at start from the installed game".into()))
}

/// viewer hookup: the map's Standard program from the translated words, with the same reflection
/// and physical-set checks as the stage-export route (`map_standard::StandardProgram::load`).
/// The words' own hash is the cache key, not a pin.
#[cfg(feature = "map-traversal")]
pub fn map_program() -> Result<std::sync::Arc<crate::map_standard::StandardProgram>> {
    let (v, f, source) = map_words()?;
    reflected_program(&v, &f, &source, StandardVariant::Typed)
}

/// The original Standard pair with the directional and spot shadow inputs kept live.
#[cfg(feature = "map-traversal")]
pub fn shadow_receiver_program() -> Result<std::sync::Arc<crate::map_standard::StandardProgram>> {
    let game = d2r_assets::gamefiles::active().ok_or("Standard receiver needs the installed game")?;
    let read = |rel: &'static str| Installed::from_container(rel, game.read(rel).map_err(|e| format!("{rel}: {}", e.0))?);
    let [(_, v), (_, f)] = translate_standard(&read(VS_BIN)?, &read(PS_BIN)?, true)?.files;
    reflected_program(&v, &f, "installed Standard shadow receiver", StandardVariant::Shadow)
}

/// receives_decals: the shadow receiver pair with the decal arrays t30 / t31 / t32 live as well (the model
/// analogue of the terrain decal receiver `terrain_scene::decal`). SOURCE: `ps_models_p` declares t30..t32 as
/// `Texture2DArray` and reads them only inside the `t4 & 63` decal loop under `cb2[20].x & 16`.
#[cfg(feature = "map-traversal")]
pub fn decal_receiver_program() -> Result<std::sync::Arc<crate::map_standard::StandardProgram>> {
    let game = d2r_assets::gamefiles::active().ok_or("Standard decal receiver needs the installed game")?;
    let read = |rel: &'static str| Installed::from_container(rel, game.read(rel).map_err(|e| format!("{rel}: {}", e.0))?);
    let [(_, v), (_, f)] = translate_variant(&read(VS_BIN)?, &read(PS_BIN)?, StandardVariant::Decal)?.files;
    reflected_program(&v, &f, "installed Standard decal receiver", StandardVariant::Decal)
}

/// The `ps_models_p` request of the fade row 0x1000000 for the map's opaque request 0 (every define 0,
/// the Standard668 request): the same defines with ALPHA_BLEND = 1, resolved by the installed container's own symbol
/// table (wiki `Roof fade` evidence: "computed per material by the request resolver, not assumed to be 24").
pub fn weighted_key(ps_container: &[u8]) -> Result<u32> {
    // The map's request 0 = every define at its first value (`ShaderResource::key` sums value index x multiplier).
    let meta = d2r_assets::shader_container::ShaderResource::parse(ps_container).map_err(|e| e.0)?;
    let sym = meta.symbols.iter().find(|s| s.name == "ALPHA_BLEND").ok_or("ps_models_p has no ALPHA_BLEND symbol")?;
    let key = meta.key(&[("ALPHA_BLEND", "1")]).map_err(|e| e.0)?;
    if key != PERMUTATION + sym.multiplier || key == PERMUTATION {
        return Err(format!("ps_models_p ALPHA_BLEND=1 request {key} != {PERMUTATION} + multiplier {}", sym.multiplier));
    }
    Ok(key)
}

/// `vs_models_shadows_v` / `ps_ghost_depth_dither_p` of the fade row 0x20000000 (ALPHA_THRESHOLD 0: the
/// map Standard request; VS key 0 = no vertex colours, no skinning).
pub const SHADOWS_VS_BIN: &str = "data/hd/shaders/vs_models_shadows_v.bin";
pub const DITHER_PS_BIN: &str = "data/hd/shaders/ps_ghost_depth_dither_p.bin";
/// The dither request for ALPHA_THRESHOLD 0 (the container's own resolver).
pub fn dither_key(ps_container: &[u8]) -> Result<u32> {
    let meta = d2r_assets::shader_container::ShaderResource::parse(ps_container).map_err(|e| e.0)?;
    meta.key(&[("ALPHA_THRESHOLD", "0")]).map_err(|e| e.0)
}

/// The weighted pair `vs_models_v#0 + ps_models_p#<weighted>` beside the Standard `variant` it fades, so
/// it binds that variant's layouts and bind groups. The Standard authorities are sealed to the opaque request's program;
/// the weighted request is prepared under its own structural authority `map_roof_weighted` with the variant's
/// typed-NULL set (the map NULL table restricted to the images the weighted PS declares, minus the variant's bound
/// images). Returns the program and the weighted request.
#[cfg(feature = "map-traversal")]
pub fn weighted_program(variant: StandardVariant) -> Result<(std::sync::Arc<crate::map_standard::StandardProgram>, u32)> {
    let game = d2r_assets::gamefiles::active().ok_or("roof ghost weighted program needs the installed game")?;
    let raw = |rel: &'static str| game.read(rel).map_err(|e| format!("{rel}: {}", e.0));
    let ps_container = raw(PS_BIN)?;
    let key = weighted_key(&ps_container)?;
    let (v, f) = weighted_words(&raw(VS_BIN)?, &ps_container, key, variant).map_err(|e| format!("ps_models_p#{key} ({variant:?}): {e}"))?;
    let p = reflected_program(&v, &f, &format!("installed Standard weighted fade row ps_models_p#{key} ({variant:?})"), variant)?;
    Ok((p, key))
}

/// The weighted pair's words (see [`weighted_program`]).
pub fn weighted_words(vs_container: &[u8], ps_container: &[u8], key: u32, variant: StandardVariant) -> Result<(Vec<u8>, Vec<u8>)> {
    use crate::alpha_threshold as at;
    use compiler::caller_projection::map_roof_weighted as auth;
    let vs = at::source(VS_BIN, vs_container, PERMUTATION, Stage::Vertex)?;
    let ps = at::source(PS_BIN, ps_container, key, Stage::Fragment)?;
    let physical = at::contract(&ps, 1)?;
    let declared = |s: &u32| physical.resources.iter().any(|r| r.class == compiler::resource_contract::RegisterClass::ShaderResource && r.register == *s);
    let null_images: Vec<u32> = variant.nulls().iter().copied().filter(declared).collect();
    let cap = auth::MapRoofWeightedCapability::seal(&vs, &ps, &null_images).map_err(|e| e.to_string())?;
    let want = match variant { StandardVariant::Typed => auth::PROFILE, StandardVariant::Shadow => auth::SHADOW_PROFILE, StandardVariant::Decal => auth::DECAL_PROFILE };
    let profile = cap.projection().evidence().profile.clone();
    if profile != want {
        return Err(format!("weighted null set {null_images:?} sealed {profile}, not {want}"));
    }
    let projected = compiler::projected_caller_contract(&ps, &physical, cap.projection()).map_err(|e| format!("weighted projection: {e}"))?;
    let pair = compiler::prepare_controlled_graphics(&profile, &vs, &ps, &vertex_contract(), &projected, &list(), &target(), Some(cap.projection()))
        .map_err(|e| format!("weighted pair: {e}"))?;
    Ok((words(&pair.vertex)?, words(&pair.fragment)?))
}

/// The ghost depth dither pair (fade row 0x20000000), prepared on the physical map route (every declared
/// resource bound, as the AlphaThreshold prepass pair): `(vertex, pixel, receipt)` reflected stages.
#[cfg(feature = "map-traversal")]
pub fn dither_pair() -> Result<(crate::map_standard::StandardStage, crate::map_standard::StandardStage, serde_json::Value)> {
    use crate::alpha_threshold as at;
    let game = d2r_assets::gamefiles::active().ok_or("roof ghost dither needs the installed game")?;
    let raw = |rel: &'static str| game.read(rel).map_err(|e| format!("{rel}: {}", e.0));
    let (vsc, psc) = (raw(SHADOWS_VS_BIN)?, raw(DITHER_PS_BIN)?);
    let key = dither_key(&psc)?;
    let vs = at::source(SHADOWS_VS_BIN, &vsc, 0, Stage::Vertex)?;
    let ps = at::source(DITHER_PS_BIN, &psc, key, Stage::Fragment)?;
    let pair = compiler::prepare_controlled_graphics("map-roof-ghost-dither1211-v1", &vs, &ps, &at::contract(&vs, 0)?, &at::contract(&ps, 1)?, &at::triangle_list(), &target(), None)
        .map_err(|e| format!("ghost dither pair: {e}"))?;
    let (v, f) = (words(&pair.vertex)?, words(&pair.fragment)?);
    let (vs_sha, ps_sha) = (compiler::sha256(&v), compiler::sha256(&f));
    use crate::map_standard as sm;
    let vertex = sm::reflect_stage(&v, &vs_sha, v.len() as u64, naga::ShaderStage::Vertex).map_err(|e| format!("ghost dither VS: {e}"))?;
    let fragment = sm::reflect_stage(&f, &ps_sha, f.len() as u64, naga::ShaderStage::Fragment).map_err(|e| format!("ghost dither PS: {e}"))?;
    let receipt = serde_json::json!({
        "pair": format!("vs_models_shadows_v#0 + ps_ghost_depth_dither_p#{key}"),
        "dxbc": {"vertex": vs.identity().dxbc_sha256, "pixel": ps.identity().dxbc_sha256},
        "payload_sha256": {"vertex": vs_sha, "pixel": ps_sha},
        "used_bindings": {"vertex": vertex.bindings.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>(),
                          "pixel": fragment.bindings.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>()},
        "locations": {"vertex": vertex.locations, "pixel": fragment.locations},
    });
    Ok((vertex, fragment, receipt))
}

/// The `ps_models_p` request for an opaque `ALPHA_THRESHOLD` permutation (`1` = primary
/// `cb4[0].x` via `t10.a`, `2` = secondary cloud threshold in `cb4[0].y` via `t14`, `3` =
/// primary `cb4[0].x` via `t10.a` plus secondary `cb4[0].y` via `t14`), resolved from the
/// installed container's symbol table.
pub fn threshold_key(ps_container: &[u8], alpha_threshold: u8) -> Result<u32> {
    let val = match alpha_threshold {
        1 => "1",
        2 => "2",
        3 => "3",
        other => return Err(format!("unsupported opaque alpha threshold mode {other}")),
    };
    let meta = d2r_assets::shader_container::ShaderResource::parse(ps_container).map_err(|e| e.0)?;
    meta.key(&[("ALPHA_THRESHOLD", val)]).map_err(|e| e.0)
}

/// Translates the opaque threshold pair `vs_models_v#0 + ps_models_p#<key>` for `alpha_threshold`
/// (`1`, `2`, or `3`) under the host `variant`'s typed-NULL set, keeping `t14` live when `>= 2`.
#[cfg(feature = "map-traversal")]
pub fn threshold_program(alpha_threshold: u8, variant: StandardVariant) -> Result<(std::sync::Arc<crate::map_standard::StandardProgram>, u32)> {
    let game = d2r_assets::gamefiles::active().ok_or("Standard threshold program needs the installed game")?;
    let raw = |rel: &'static str| game.read(rel).map_err(|e| format!("{rel}: {}", e.0));
    let ps_container = raw(PS_BIN)?;
    let key = threshold_key(&ps_container, alpha_threshold)?;
    let (v, f) = weighted_words(&raw(VS_BIN)?, &ps_container, key, variant)
        .map_err(|e| format!("ps_models_p#{key} ({variant:?}): {e}"))?;
    let p = reflected_program_with_threshold(
        &v,
        &f,
        &format!("installed Standard threshold ps_models_p#{key} ({variant:?})"),
        variant,
        alpha_threshold >= 2,
    )?;
    Ok((p, key))
}

#[cfg(feature = "map-traversal")]
fn reflected_program(v: &[u8], f: &[u8], source: &str, variant: StandardVariant) -> Result<std::sync::Arc<crate::map_standard::StandardProgram>> {
    reflected_program_with_threshold(v, f, source, variant, false)
}

#[cfg(feature = "map-traversal")]
fn reflected_program_with_threshold(
    v: &[u8],
    f: &[u8],
    source: &str,
    variant: StandardVariant,
    allow_t14: bool,
) -> Result<std::sync::Arc<crate::map_standard::StandardProgram>> {
    use crate::map_standard as sm;

    let started = std::time::Instant::now();
    let (vs_sha, ps_sha) = (compiler::sha256(&v), compiler::sha256(&f));
    let vertex = sm::reflect_stage(&v, &vs_sha, v.len() as u64, naga::ShaderStage::Vertex).map_err(|e| format!("Standard VS: {e}"))?;
    let fragment = sm::reflect_stage(&f, &ps_sha, f.len() as u64, naga::ShaderStage::Fragment).map_err(|e| format!("Standard PS: {e}"))?;
    sm::check_bindings_variant_ext(&vertex, &fragment, variant.shadows(), variant.decals(), allow_t14).map_err(|e| e.to_string())?;
    let receipt = serde_json::json!({
        "profile": variant.profile(),
        "source": source,
        "payload_sha256": {"vertex": vs_sha, "pixel": ps_sha},
        "used_bindings": {"vertex": vertex.bindings.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>(),
                          "pixel": fragment.bindings.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>()},
        "entry_points": {"vertex": vertex.entry, "pixel": fragment.entry},
        "boundaries": sm::standard_boundaries().iter().map(|b| format!("{b:?}")).collect::<Vec<_>>(),
        "load_ms": started.elapsed().as_secs_f64() * 1e3,
    });
    eprintln!("standard: map Standard program from {source} (vs {vs_sha}, ps {ps_sha})");
    Ok(std::sync::Arc::new(sm::StandardProgram { vertex, fragment, receipt }))
}

/// viewer Standard source.
///
/// Default: the words translated at start ([`map_program`]). viewer hands wgpu the naga module
/// parsed from the words on every backend (`StandardPipeline::new_on(.., false)`), and for the
/// installed 3.3.93847 pair that module equals the stage-export module (test
/// `installed_translation_reaches_the_dx12_route_as_the_stage_export_module`; the words differ
/// only by the R2 carrier encoding of the VS precision controls). The Vulkan passthrough route
/// (map-traversal's 878c route, which hands the driver the words themselves) still loads the
/// stage export through `StandardProgram::load` until it has its own A/B.
///
/// `D2R_STANDARD=stage` selects the authored-scene stage export (`--stage-export`), labelled.
/// If the translation is unavailable (no installed game, refusal), the stage export is used,
/// labelled LEGACY.
#[cfg(feature = "map-traversal")]
pub fn viewer_program(root: &std::path::Path, stage_export: &std::path::Path) -> Result<std::sync::Arc<crate::map_standard::StandardProgram>> {
    let export = |why: &str| {
        eprintln!("standard: {why}: Standard words from the authored-scene stage export (not translated from the installed game)");
        crate::map_standard::StandardProgram::load(root, stage_export).map_err(|e| e.to_string())
    };
    if std::env::var("D2R_STANDARD").as_deref() == Ok("stage") {
        return export("DIAGNOSTIC OVERRIDE D2R_STANDARD=stage");
    }
    match map_program() {
        Ok(p) => Ok(p),
        Err(e) => export(&format!("LEGACY (translation unavailable: {e})")),
    }
}

#[cfg(test)]
#[path = "standard_translate_tests.rs"]
mod tests;

#[cfg(test)]
mod threshold_tests;

#[cfg(test)]
mod route_tests;
