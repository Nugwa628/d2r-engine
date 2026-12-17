//! The Default-mesh adapter for `Diablo_Default_Mesh.pkma` records.
//!
//! PORT of tools/standard_mesh_material.py `bind_default_meshes` (the D2STDM01 path first verified with Blessed
//! Hammer), with the native standardMesh binding of native/src/ice_source_preview.h. The accepted Energy Shield
//! control (tools/energy_shield_worker_default_mesh.py, bundle fx-3599a2791a78) is this adapter's no-feature case:
//! original `vs_popcorn_mesh_v` / `ps_popcorn_mesh_p` permutation 0, source mode 4, source Diffuse.DiffuseMap at t10,
//! captured Diffuse.Color / Diffuse.UVScaleAndOffset at raw 64 / 80.
//!
//! Pieces:
//! * packaging (`PackOptions::default_mesh_adapter`, only the cast pack sets it): binds the record with [`bind`],
//!   writes [`SIDECAR`] and effect.json `alphaBinding` = [`BINDING`];
//! * live_particles `convert_rows`: [`FIELDS`] instead of the Uber fields when `ConversionConfig::default_mesh`;
//! * map_particles `export_frame_at`: [`WORDS`] when the record has [`SIDECAR`];
//! * particle_gpu: mode-4 records ([`opaque`]) draw in an opaque pass (native `opaqueSource`).
//!
//! Not ported (labelled): model lighting (Lit; the tool keeps POPCORN_LIGHTING 0), soft particles (the tool binds
//! no SOFT_PARTICLES), atlas records. Meshes that declare `DiffuseColor0` bind with `VERTEX_ALPHA` 1 and their
//! vertex colour stream ([`bind_painted`]; `D2R_DMESH_VERTEX_ALPHA=0` keeps them outside, as before).
use crate::prepared::shaders::{Features, Selected};

/// The material family the adapter binds.
pub const FAMILY: &str = "Diablo_Default_Mesh.pkma";
/// effect.json `alphaBinding` of an adapter-bound record (standard_mesh_material.py).
pub const BINDING: &str = "default-mesh-source-fields-v1";
/// The original shader families (standard_mesh_material.py `shader(builder, ...)`).
pub const FAMILIES: [&str; 2] = ["vs_popcorn_mesh_v", "ps_popcorn_mesh_p"];
/// Record sidecar that selects the native standard-mesh binding (ice_source_preview.h `standardMesh`).
pub const SIDECAR: &str = "standard-mesh.d12";
pub const MARKER: &[u8; 8] = b"D2STDM01";
pub const PRISON_DEBRIS: &str = "data/hd/vfx/particles/character/enemy/boneprison1/boneprison_skill1_debris.particles";
pub const MESH_TANGENTS: &str = "mesh-tangents.d12";

/// One tangent stream per geometry group, in the same original order as prepared::mesh::parts.
pub fn mesh_tangents(bytes: &[u8]) -> d2r_assets::Result<Vec<Vec<u8>>> {
    let model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(bytes)?)?;
    let mut groups = Vec::new();
    for mesh in model.meshes {
        let raw = &mesh.raw_vertices;
        let field = raw.field("Tangent")?;
        if (field.original_kind, field.array_len) != (13, 4) {
            return Err(d2r_assets::Error(format!("{}: expected original SNORM8x4 Tangent", mesh.name)));
        }
        let mut stream = Vec::with_capacity(raw.count() as usize * 16);
        for i in 0..raw.count() {
            for lane in raw.attribute(i, "Tangent")? {
                stream.extend_from_slice(&lane.to_le_bytes());
            }
        }
        groups.extend(mesh.groups.iter().map(|_| stream.clone()));
    }
    Ok(groups)
}
const WHITE: &str = "data/hd/vfx/textures/default/white.texture";
/// standard_mesh_material.py `fields`: raw byte offset, float count, source input name, fallback.
pub const FIELDS: [(usize, usize, &str, [f64; 4]); 7] = [
    (64, 4, "Diffuse.Color", [1., 1., 1., 1.]),
    (80, 4, "Diffuse.UVScaleAndOffset", [1., 1., 0., 0.]),
    (96, 4, "VertexDisplacement.DisplacementUVScaleAndOffset", [1., 1., 0., 0.]),
    (144, 1, "VertexDisplacement.DisplacementDistance", [0.; 4]),
    (156, 1, "Exposure.ExposureMultiplier", [1.; 4]),
    (160, 1, "Exposure.PhysicalIntensity", [0.; 4]),
    (176, 1, "Fresnel.FresnelCursor", [0.; 4]),
];
/// ice_source_preview.h `if(standardMesh)`: material table words (u32 index from bank byte 512; the saved
/// standard-mesh VS reads float4 indices for UV/colour fields and byte offsets for scalar fields).
pub const WORDS: [(usize, u32); 8] = [(64, 5), (66, 4), (67, 160), (68, 156), (70, 0), (71, 6), (72, 144), (73, 176)];

/// One adapter-bound renderer (everything standard_mesh_material.py writes for it except the samples).
#[derive(Clone, Debug)]
pub struct Bound {
    /// Source transparency mode (particle_material.py `source_transparency_mode`), = PS word 1.
    pub mode: u32,
    pub additive: bool,
    pub vs: Features,
    pub ps: Features,
    /// PS material words 0..28 (word 1 mode, 3 physical, 12-15 Fresnel, 25 MipBias).
    pub words: [u32; 28],
    pub physical: u32,
    /// Source texture paths of the 10 slots t10..t19 (0 diffuse, 3 displacement, 4 Fresnel gradient).
    pub textures: [String; 10],
    pub notes: Vec<String>,
}

pub fn is_family(feature_set: &str) -> bool {
    feature_set.ends_with(FAMILY)
}

/// The Default_Mesh factory uses the low byte of Lit for the pixel lighting request.
/// The mesh VS carries the normal, tangent and original UV for either PS.
pub fn bind_prison_surface(
    binding: &mut Bound, lit: u32, normal: String, rough_metal: String,
) -> Result<(), String> {
    if lit & 0xff == 0 || normal.is_empty() || rough_metal.is_empty() || binding.mode != 4 {
        return Err("expected opaque lit prison debris with original normal and rough-metal textures".into());
    }
    binding.ps.insert("POPCORN_LIGHTING".into(), "1".into());
    binding.textures[1] = normal;
    binding.textures[2] = rough_metal;
    binding.notes.retain(|note| !note.starts_with("Default Mesh model lighting not ported"));
    Ok(())
}

/// Bone Armor 68 / Corpse Explosion 74 / Poison Explosion 83 / Clay Golem spawn & death:
/// enable `POPCORN_LIGHTING=1` with original `Lit.NormalMap` (t11) and `Lit.RoughMetalMap` (t12)
/// for lit `Diablo_Default_Mesh` programs in alpha-blend (`mode == 2 | 3`) or opaque (`mode == 4`)
/// mode (`D2R_NECRO_LIT_MESH=0` off).
pub fn necro_lit_mesh_on() -> bool {
    necro_lit_mesh_from(std::env::var(NECRO_LIT_MESH_ENV).ok().as_deref())
}
/// The switch of [`necro_lit_mesh_on`] (read on every call).
pub const NECRO_LIT_MESH_ENV: &str = "D2R_NECRO_LIT_MESH";
/// The decision of [`necro_lit_mesh_on`] for a [`NECRO_LIT_MESH_ENV`] value (`None` = unset).
pub fn necro_lit_mesh_from(value: Option<&str>) -> bool {
    value.map_or(true, |v| v.trim() != "0")
}

pub fn is_necro_lit_program(source: &str) -> bool {
    source.eq_ignore_ascii_case("data/hd/vfx/particles/overlays/necro/bonearmor_front/vfx_bonearmor_front.particles")
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/corpse_explode_guts/vfx_corpse_explosion.particles")
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/corpse_explode_guts_poison/vfx_poison_explosion.particles")
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/character/enemy/claygolem/spawn/vfx_claygolem_spawn_dirtspray.particles")
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/character/enemy/claygolem/death/vfx_claygolem_deathn_dirtspray.particles")
        // Lit Standard Mesh vine pods & trails.
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/expansion_pod_neutral_1/vfx_vine_beast_neutral1.particles")
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/expansion_pod_walk_1/vfx_vine_beast_walk1.particles")
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/expansion_pod_walk_2/vfx_vine_beast_walk2.particles")
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/expansion_pod_attack_1/vfx_vine_beast_attack1.particles")
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/expansion_pod_death_1/vfx_vine_beast_death.particles")
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/expansion_vines/vfx_expansion_vines_trail.particles")
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/expansion_vines_death/vfx_expansion_vines_death.particles")
        || crate::map_particles::castapi::andariel::lit_debris(source) // Andariel ceiling debris shatter
        // The Sand Maggot burrow dirt piles (VERTEX_ALPHA meshes with the original Lit.NormalMap and
        // Lit.RoughMetalMap of the sand terrain texture set).
        || source.eq_ignore_ascii_case(SAND_MAGGOT_BURROW)
        // Horadric Staff orifice ritual mesh (`horadric_staff.model`, Lit.NormalMap + Lit.RoughMetalMap).
        || source.eq_ignore_ascii_case(HORADRIC_STAFF_FX)
        // Baal death falling ceiling chunk shatter (`ceiling_chunk_01.model`) and death guts (`Baal_meatbits.model`,
        // `guts04.model`), all lit Default_Mesh rock/organic meshes with original Lit.NormalMap + Lit.RoughMetalMap.
        || source.eq_ignore_ascii_case(BAAL_CEILING_CHUNK_BREAK)
        || source.eq_ignore_ascii_case(BAAL_DEATH_GUTS)
        // Catapult meteor flying lava rock fragments (`act4_lava_stone01` lit Default_Mesh lobes).
        || source.eq_ignore_ascii_case(CATAPULT_MOLTEN_FRAGMENT)
}

/// The Sand Maggot burrow program (lit dirt-pile meshes, pack token `lit-mesh-maggot`).
pub const SAND_MAGGOT_BURROW: &str = "data/hd/vfx/particles/character/enemy/sandmaggot1/vfx_sandmaggot_skill1.particles";
/// The Horadric Staff orifice ritual missile program (`horadric_staff.model` lit Default_Mesh).
pub const HORADRIC_STAFF_FX: &str = "data/hd/vfx/particles/missiles/horadric_staff/fx_horadric_staff.particles";
/// Baal death shattering ceiling chunk program (`ceiling_chunk_01.model` lit Default_Mesh).
pub const BAAL_CEILING_CHUNK_BREAK: &str =
    "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_break/b_ceiling_chunk_break.particles";
/// Baal death meat/guts debris program (`Baal_meatbits.model` + `guts04.model` lit Default_Mesh).
pub const BAAL_DEATH_GUTS: &str = "data/hd/vfx/particles/character/enemy/baalcrab/death_guts.particles";
/// Catapult meteor / molten boulder flying rock fragments (`act4_lava_stone01` lit Default_Mesh).
pub const CATAPULT_MOLTEN_FRAGMENT: &str =
    "data/hd/vfx/particles/missiles/expansion_molten_fragment_d/vfx_expansion_molten_fragment_d.particles";

pub fn bind_lit_surface(
    binding: &mut Bound, lit: u32, normal: String, rough_metal: String,
) -> Result<(), String> {
    if lit & 0xff == 0 || normal.is_empty() || rough_metal.is_empty() || !matches!(binding.mode, 2 | 3 | 4) {
        return Err("expected alpha-blend or opaque lit Default_Mesh with original normal and rough-metal textures".into());
    }
    binding.ps.insert("POPCORN_LIGHTING".into(), "1".into());
    binding.textures[1] = normal;
    binding.textures[2] = rough_metal;
    binding.notes.retain(|note| !note.starts_with("Default Mesh model lighting not ported"));
    Ok(())
}

/// standard_mesh_material.py `bind_default_meshes` for one renderer. `num` / `path` read the source renderer
/// properties (numeric first word, absent = 0; lower-case path, absent = ""), `mode` is the source transparency
/// mode, `colors` whether the mesh declares `DiffuseColor0`. Err = outside the ported coverage (the caller keeps the
/// record's previous binding).
pub fn bind(mode: u32, num: &dyn Fn(&str) -> u32, path: &dyn Fn(&str) -> String, colors: bool, quad: bool) -> Result<Bound, String> {
    bind_painted(mode, num, path, colors, quad, vertex_alpha_on())
}

/// `D2R_DMESH_VERTEX_ALPHA=0`: a Default Mesh whose model declares `DiffuseColor0` stays outside the adapter
/// (the record keeps the retained Uber binding, which reads none of the `Diffuse.*` slots and draws it white).
pub const VERTEX_ALPHA_ENV: &str = "D2R_DMESH_VERTEX_ALPHA";

/// mound: on unless [`VERTEX_ALPHA_ENV`] is `0` (pack token `dmesh-color0`).
pub fn vertex_alpha_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| vertex_alpha_from(std::env::var(VERTEX_ALPHA_ENV).ok().as_deref()))
}
/// The decision of [`vertex_alpha_on`] for a [`VERTEX_ALPHA_ENV`] value (`None` = unset).
pub fn vertex_alpha_from(value: Option<&str>) -> bool {
    value.map_or(true, |v| v.trim() != "0")
}

/// [`bind`] with the `DiffuseColor0` rule given. `painted` on: a model that declares `DiffuseColor0` binds with
/// the original mesh VS permutation `VERTEX_ALPHA` 1 and the record's vertex colour stream (the painted-mesh stream
/// `vertex-colors.d12` the direct and pack paths already write for such models), as the Uber painted meshes do. The
/// original selects `VERTEX_ALPHA` from a material flag bit (with no skinning), not from the vertex type; that this
/// bit is set for the Sand Maggot burrow dirt piles (alpha-only colours: RGB 0, alpha 0 on the mound's rim) is a
/// HYPOTHESIS. Off: such a model is refused, as before.
pub fn bind_painted(mode: u32, num: &dyn Fn(&str) -> u32, path: &dyn Fn(&str) -> String, colors: bool, quad: bool, painted: bool) -> Result<Bound, String> {
    let on = |n: &str| (num(n) & 0xff != 0) as u32;
    if quad {
        return Err("Default Mesh adapter needs a mesh (General.Mesh)".into());
    }
    if path("Diffuse.DiffuseMap").is_empty() {
        return Err("Default Mesh requires explicit source diffuse".into());
    }
    if colors && !painted {
        return Err("mesh declares DiffuseColor0: COLORS stream binding UNRESOLVED".into());
    }
    if num("Atlas") != 0 {
        return Err("atlas on a Default Mesh record".into());
    }
    let additive = mode <= 1;
    let (vd, fresnel) = (on("VertexDisplacement"), on("Fresnel"));
    let f = |kv: &[(&str, u32)]| -> Features { kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
    // standard_mesh_material.py asks COLORS=1; with no DiffuseColor0 the accepted Energy Shield control is COLORS=0.
    let mut vs = f(&[("COLORS", 0), ("VERTEX_DISPLACEMENT", vd), ("FRESNEL", fresnel)]);
    if colors {
        vs.insert("VERTEX_ALPHA".into(), "1".into()); // mound: the painted-mesh stream (see bind_painted)
    }
    let ps = f(&[("FRESNEL", fresnel), ("ALPHA_BLEND", [2, 3].contains(&mode) as u32), ("POPCORN_ADDITIVE", additive as u32)]);
    let mut words = [0u32; 28];
    words[1] = mode;
    words[12] = num("Fresnel.BlendOp");
    // drharro (user stamina/exp shrine ref 2026-12-06; same original 0/1 rule as packaging::uber_fresnel_bools /
    // commit 78d2bbaa3): PopcornFX stores true Booleans as 0xFFFFFFFF while the original pixel shader compares the
    // Fresnel Boolean words to 1; raw 0xFFFFFFFF disabled Fresnel.ApplyToAlpha on torso_shell_lod0 (White.texture),
    // covering the entire Stamina/Experience shrine icon in opaque white.
    for (w, n) in [(13, "Fresnel.ApplyToColor"), (14, "Fresnel.ApplyToAlpha"), (15, "Fresnel.DoubleSided")] {
        words[w] = on(n);
    }
    words[25] = num("General.MipBias");
    let physical = on("Exposure") & on("Exposure.PhysicalExposure");
    words[3] = physical;
    let or_white = |p: String| if p.is_empty() { WHITE.to_string() } else { p };
    let mut textures: [String; 10] = std::array::from_fn(|_| WHITE.to_string());
    textures[0] = path("Diffuse.DiffuseMap");
    textures[3] = or_white(path("VertexDisplacement.DisplacementMap"));
    textures[4] = or_white(path("Fresnel.Gradient"));
    let mut notes = vec![format!("Default Mesh source binding {BINDING}: original {} / {}, mode {mode}", FAMILIES[0], FAMILIES[1])];
    if num("Lit") != 0 || num("FastLit") != 0 || num("FullLit") != 0 {
        notes.push("Default Mesh model lighting not ported (POPCORN_LIGHTING 0, as standard_mesh_material.py)".into());
    }
    if num("SoftParticles") != 0 {
        notes.push("Default Mesh soft particles not ported (SOFT_PARTICLES 0, as standard_mesh_material.py)".into());
    }
    Ok(Bound { mode, additive, vs, ps, words, physical, textures, notes })
}

/// The original permutation of `family` for `features` (absent symbols = "0"), from the resource `bytes`.
pub fn select(bytes: &[u8], family: &str, features: &Features) -> d2r_assets::Result<(Vec<u8>, Selected)> {
    let r = d2r_assets::shader_container::ShaderResource::parse(bytes)?;
    for k in features.keys() {
        if !r.symbols.iter().any(|s| &s.name == k) {
            return Err(d2r_assets::Error(format!("{family}: no symbol {k}")));
        }
    }
    let req: Vec<(&str, &str)> = r.symbols.iter().map(|s| (s.name.as_str(), features.get(&s.name).map_or("0", |v| v.as_str()))).collect();
    let key = r.key(&req)?;
    let b = r.dxbc(key)?.to_vec();
    let sha = d2r_assets::prepared::sha256_hex(&b);
    Ok((b, Selected { family: family.into(), index: key, sha256: sha }))
}

/// A record the adapter bound (effect.json): `featureSetPath` of the family and `alphaBinding` [`BINDING`].
pub fn bound_record(rec: &serde_json::Value) -> bool {
    rec["featureSetPath"].as_str().is_some_and(is_family) && rec["alphaBinding"] == BINDING
}

/// Native `opaqueSource` (ice_source_preview.h: gallery and PS material word 1 == 4) for a standard-mesh record:
/// no blending, written straight into the scene colour. Depth write is NOT ported (the particle passes keep the
/// depth attachment read-only).
pub fn opaque(files_has_sidecar: bool, material: &[u8; 112]) -> bool {
    files_has_sidecar && u32::from_le_bytes(material[4..8].try_into().unwrap()) == 4
}

/// `convert_rows` raw fields of an adapter-bound record (standard_mesh_material.py `fields`; non-finite or
/// absent values take the fallback).
pub fn write_raw_fields(named: &std::collections::BTreeMap<&str, [f64; 4]>, raw: &mut [u8; 256]) { // Borrowed names
    for (off, count, name, fallback) in FIELDS {
        let mut v = named.get(name).copied().unwrap_or(fallback);
        if !v[..count].iter().all(|x| x.is_finite()) {
            v = fallback;
        }
        for k in 0..count {
            raw[off + k * 4..off + k * 4 + 4].copy_from_slice(&(v[k] as f32).to_le_bytes());
        }
    }
}

/// The accepted Energy Shield orb (accepted07 package; native05 `ice_source_preview.h`, packet 3599a2791a78):
/// every record of these programs carries the original stored texture levels and the source view tag of
/// each of its ten texture slots (native05 `source-texture-formats.d12` + `source-texture-mips.d12`).
/// The wider use for other particles is not ported here (Technical/Energy Shield rendering: "applying the
/// format distinction is a separate renderer checkpoint").
pub const STORED_LEVELS_PROGRAMS: [&str; 1] = ["data/hd/vfx/particles/overlays/sorceress/energyshield/energyshield_Overlay.particles"];
/// One record sidecar: `D2PMIPR1`, u32 10, then per slot u32 source tag, u32 level count, and per level
/// u32 width, u32 height, width*height*4 RGBA8 bytes (decoded storage, as native05; no generated level).
pub const LEVELS_SIDECAR: &str = "source-texture-levels.d12";
pub const LEVELS_MAGIC: &[u8; 8] = b"D2PMIPR1";
/// `D2R_ES_ORB=0`: the orb records draw as before this port (single-mip UNORM textures, the opaque pass
/// without a depth write).
pub const ORB_ENV: &str = "D2R_ES_ORB";
pub fn orb_on() -> bool {
    std::env::var(ORB_ENV).map_or(true, |v| v != "0")
}
pub fn stored_levels_program(source: &str) -> bool {
    STORED_LEVELS_PROGRAMS.iter().any(|p| p.eq_ignore_ascii_case(source))
}
/// Source view tags native05 accepts (31 RGBA8, 61 BC3, 62 BC3 sRGB, 63 BC4); 62 alone is viewed as sRGB.
pub fn srgb_tag(tag: u32) -> bool {
    tag == 62
}
#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
/// The source tag (header byte 4, as native05) and the stored levels of one `.texture`, from the first level
/// whose larger side is at most `cap` (the pack's PNG base, so level 0 equals the packed PNG) to the last.
/// `decode(bytes, max_dimension)` is the pack's existing decoder (prepared::texture::decode).
pub fn source_levels(bytes: &[u8], cap: u32, decode: &dyn Fn(&[u8], i32) -> Result<Level, String>) -> Result<(u32, Vec<Level>), String> {
    let at = |o: usize| bytes.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or("truncated texture header");
    if bytes.len() < 44 {
        return Err("truncated texture header".into());
    }
    let tag = bytes[4] as u32;
    if ![31, 61, 62, 63].contains(&tag) {
        return Err(format!("source tag {tag} outside the native05 contract (31/61/62/63)"));
    }
    let (w0, h0, mips) = (at(8)?, at(12)?, at(28)?);
    if !(1..=16).contains(&mips) || w0 == 0 || h0 == 0 {
        return Err("invalid dimensions or level count".into());
    }
    let mut levels = Vec::new();
    for m in 0..mips {
        let (w, h) = ((w0 >> m).max(1), (h0 >> m).max(1));
        if w.max(h) > cap {
            continue;
        }
        let l = decode(bytes, w.max(h) as i32)?;
        if (l.width, l.height) != (w, h) || l.rgba.len() != (w * h * 4) as usize {
            return Err(format!("stored level {m}: decoded {}x{}, expected {w}x{h}", l.width, l.height));
        }
        if let Some(prev) = levels.last().map(|p: &Level| (p.width, p.height)) {
            if ((prev.0 / 2).max(1), (prev.1 / 2).max(1)) != (w, h) {
                return Err(format!("stored level {m} {w}x{h} does not halve {}x{}", prev.0, prev.1));
            }
        }
        levels.push(l);
    }
    if levels.is_empty() {
        return Err("no stored level within the cap".into());
    }
    Ok((tag, levels))
}
pub fn encode_levels(slots: &[(u32, Vec<Level>)]) -> Vec<u8> {
    let mut v = LEVELS_MAGIC.to_vec();
    v.extend_from_slice(&(slots.len() as u32).to_le_bytes());
    for (tag, levels) in slots {
        v.extend_from_slice(&tag.to_le_bytes());
        v.extend_from_slice(&(levels.len() as u32).to_le_bytes());
        for l in levels {
            v.extend_from_slice(&l.width.to_le_bytes());
            v.extend_from_slice(&l.height.to_le_bytes());
            v.extend_from_slice(&l.rgba);
        }
    }
    v
}
pub fn decode_levels(b: &[u8]) -> Result<Vec<(u32, Vec<Level>)>, String> {
    let mut at = 0usize;
    let u = |at: &mut usize| -> Result<u32, String> {
        let x = b.get(*at..*at + 4).ok_or("truncated levels sidecar")?;
        *at += 4;
        Ok(u32::from_le_bytes(x.try_into().unwrap()))
    };
    if b.len() < 12 || &b[..8] != LEVELS_MAGIC {
        return Err("levels sidecar signature".into());
    }
    at += 8;
    let n = u(&mut at)?;
    if n != 10 {
        return Err("levels sidecar: ten slots".into());
    }
    let mut out = Vec::new();
    for _ in 0..n {
        let tag = u(&mut at)?;
        let count = u(&mut at)?;
        if count > 16 {
            return Err("levels sidecar: more than 16 levels".into());
        }
        let mut levels = Vec::new();
        for _ in 0..count {
            let (w, h) = (u(&mut at)?, u(&mut at)?);
            let len = (w as usize) * (h as usize) * 4;
            let px = b.get(at..at + len).ok_or("truncated level")?.to_vec();
            at += len;
            levels.push(Level { width: w, height: h, rgba: px });
        }
        out.push((tag, levels));
    }
    if at != b.len() {
        return Err("levels sidecar length".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn props(kv: &'static [(&'static str, u32)]) -> impl Fn(&str) -> u32 {
        move |n| kv.iter().find(|(k, _)| *k == n).map_or(0, |(_, v)| *v)
    }
    #[test]
    fn energy_shield_subset_is_the_no_feature_case() {
        let num = props(&[("Transparency", 1), ("Transparency.Type", 4)]);
        let path = |n: &str| if n == "Diffuse.DiffuseMap" { "data/hd/vfx/textures/fx_t_energy_shield_alb.texture".to_string() } else { String::new() };
        let b = bind(4, &num, &path, false, false).unwrap();
        assert!(!b.additive);
        assert_eq!(b.words[1], 4);
        assert!(b.vs.values().chain(b.ps.values()).all(|v| v == "0"), "accepted control: permutation 0 of both families");
        assert_eq!(b.textures[0], "data/hd/vfx/textures/fx_t_energy_shield_alb.texture");
        assert!(b.textures.iter().skip(1).all(|t| t == WHITE));
        assert!(bind_painted(4, &num, &path, true, false, false).is_err(), "Color0 meshes stay outside with the switch off");
        let painted = bind_painted(4, &num, &path, true, false, true).unwrap();
        assert_eq!(painted.vs.get("VERTEX_ALPHA").map(String::as_str), Some("1"), "Color0 meshes read their vertex alpha");
        assert!(b.vs.get("VERTEX_ALPHA").is_none(), "no Color0: the accepted permutation 0");
        assert!(bind(4, &num, &|_| String::new(), false, false).is_err(), "explicit diffuse required");
    }
    #[test]
    fn modes_select_alpha_blend_and_additive() {
        let num = props(&[]);
        let path = |n: &str| if n == "Diffuse.DiffuseMap" { "x".to_string() } else { String::new() };
        for (mode, blend, add) in [(0, "0", "1"), (1, "0", "1"), (2, "1", "0"), (3, "1", "0"), (4, "0", "0")] {
            let b = bind(mode, &num, &path, false, false).unwrap();
            assert_eq!((b.ps["ALPHA_BLEND"].as_str(), b.ps["POPCORN_ADDITIVE"].as_str()), (blend, add), "mode {mode}");
        }
    }
    #[test]
    fn raw_fields_and_words() {
        let mut named = std::collections::BTreeMap::new();
        named.insert("Diffuse.Color", [0.5, 0.25, 1., 1.]);
        named.insert("Exposure.PhysicalIntensity", [20000., 0., 0., 0.]);
        let mut raw = [0u8; 256];
        write_raw_fields(&named, &mut raw);
        let f = |o: usize| f32::from_le_bytes(raw[o..o + 4].try_into().unwrap());
        assert_eq!([f(64), f(68), f(72), f(76)], [0.5, 0.25, 1., 1.]);
        assert_eq!([f(80), f(84), f(88), f(92)], [1., 1., 0., 0.]);
        assert_eq!((f(144), f(156), f(160), f(176)), (0., 1., 20000., 0.));
        let mut m = [0u8; 112];
        m[4..8].copy_from_slice(&4u32.to_le_bytes());
        assert!(opaque(true, &m) && !opaque(false, &m));
        // native standardMesh words: only 64, 71 and 72 differ from the 887 table.
        assert_eq!(WORDS.iter().filter(|(i, _)| [64, 71, 72].contains(i)).count(), 3);
    }
    #[test]
    fn fresnel_booleans_pack_as_0_or_1() {
        let num = props(&[
            ("Fresnel", 0xFFFF_FFFF),
            ("Fresnel.BlendOp", 2),
            ("Fresnel.ApplyToColor", 0),
            ("Fresnel.ApplyToAlpha", 0xFFFF_FFFF),
            ("Fresnel.DoubleSided", 0xFFFF_FFFF),
            ("General.MipBias", 0x3f80_0000),
        ]);
        let path = |n: &str| if n == "Diffuse.DiffuseMap" { "x".to_string() } else { String::new() };
        let b = bind(3, &num, &path, false, false).unwrap();
        assert_eq!((b.words[12], b.words[13], b.words[14], b.words[15], b.words[25]), (2, 0, 1, 1, 0x3f80_0000));
        assert_eq!((b.vs["FRESNEL"].as_str(), b.ps["FRESNEL"].as_str(), b.ps["ALPHA_BLEND"].as_str()), ("1", "1", "1"));
    }
    #[test]
    fn stored_levels_round_trip_and_halve() {
        // A synthetic 8x4 BC-less header: tag 62, 4 levels; decode returns a flat level of the asked size.
        let mut h = vec![0u8; 44];
        h[4] = 62;
        h[8..12].copy_from_slice(&8u32.to_le_bytes());
        h[12..16].copy_from_slice(&4u32.to_le_bytes());
        h[28..32].copy_from_slice(&4u32.to_le_bytes());
        let dec = |b: &[u8], md: i32| -> Result<Level, String> {
            let (w0, h0) = (8u32, 4u32);
            let m = (0..4).find(|m| (w0 >> m).max(h0 >> m) as i32 <= md).unwrap();
            let (w, hh) = ((w0 >> m).max(1), (h0 >> m).max(1));
            assert_eq!(b[4], 62);
            Ok(Level { width: w, height: hh, rgba: vec![m as u8; (w * hh * 4) as usize] })
        };
        let (tag, levels) = source_levels(&h, 4, &dec).unwrap();
        assert_eq!(tag, 62);
        assert!(srgb_tag(tag));
        assert_eq!(levels.iter().map(|l| (l.width, l.height)).collect::<Vec<_>>(), vec![(4, 2), (2, 1), (1, 1)], "the cap drops level 0; 1x1 ends the chain");
        let mut slots = vec![(61u32, Vec::new()); 10];
        slots[0] = (tag, levels.clone());
        let back = decode_levels(&encode_levels(&slots)).unwrap();
        assert_eq!(back[0], (62, levels));
        assert_eq!(back[1], (61, vec![]));
        h[4] = 70;
        assert!(source_levels(&h, 4, &dec).is_err(), "tags outside the native05 contract are refused");
        assert!(stored_levels_program("data/hd/vfx/particles/overlays/sorceress/energyshield/energyshield_overlay.particles"));
    }
}
