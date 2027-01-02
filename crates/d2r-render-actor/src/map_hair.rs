//! 1121 step 3: the player's opaque hair in the map host (viewer `--play`).
//!
//! Inputs are original only:
//! - meshes: the actor's visible `StandardHair` material groups (Sorceress: hair,
//!   hair underlay, brows, lashes), uploaded as their unchanged raw28 rows and
//!   indices; skinned on the GPU by the original key-4 vertex programs over the
//!   original mesh palettes (`bone_palette`) of `pose_original` skin matrices;
//! - programs: the pinned actor177 pairs (`actor_prepare`): depth/velocity
//!   prepass `vs_models_shadows_v`-4 + `ps_hair_velocity_p`-0 (pass 0x4: depth
//!   GREATER, write on, cull none, FrontCCW) and opaque `vs_models_v`-4 +
//!   `ps_hair_p`-6 (pass 0x1: depth EQUAL, write off), as the hair
//!   pass-state proof; the reflectance mip chain from the original
//!   `cs_generate_hair_mips_c`-0 (five dispatches, 8x8x8 groups);
//! - material: GR2 `ExtendedData` of the group's material binding (technique
//!   `StandardHair`; Medulla/Cortex colours, SelfShadowing, Root/HeightInfluence,
//!   Thickness, Diffuse, Specular -> the 96-byte CB4 packing of hair), maps
//!   Albedo/HRT/Flow/Mask -> t10/t11/t12/t14 (hair texture proof), the
//!   `ReflectanceTexture` DDS (64^3 RGBA16F) -> t13 after the mip compute;
//! - lighting: the same frame bank as the actor body (roots 0/3 VS, 14/15/17/24
//!   PS CB0/1/3/10, steady root16 CB2, donor source root 20 CB6) and the host's
//!   light grid buffers t4/t5/t8.
//!
//! Labelled (receipt), never presented as native:
//! - the prepass velocity output is discarded (viewer has no velocity target);
//! - PS6 global images t33/t39/t40/t44/t45..t48 are null-projected by the sealed
//!   actor177 capability: "map-domain binding unresolved";
//! - CB6 is the donor window's source root 20 (as the Standard actor path);
//! - the reflectance cache keeps one volume per reflectance basename, first
//!   material in mesh order (original cache order unresolved); the compute SRV is
//!   one source mip per dispatch (as the compute native verification);
//! - PS7 (weighted hair) and the transparent resolve are withheld.
pub(crate) mod preview_sets;
use crate::{Error, Result, need};
use d2r_assets::gr2::{Node, Reader};
use d2r_assets::model::TextureMaps;
use d2r_assets::vertex::RawVertexStream;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

/// One transform block (6 vec4).
pub const BLOCK_BYTES: usize = 96;
/// The three channel blocks (PS CB2 rows 0..17).
pub const TRANSFORMS_BYTES: usize = 3 * BLOCK_BYTES;

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map hair: {}", s.to_string()))
}

pub const HAIR_TECHNIQUE: &str = "StandardHair";
/// Original hair map names -> PS6 registers (hair texture proof: ordered names
/// Albedo, HRT, Flow, (reflectance), Mask -> t10..t14).
pub const HAIR_MAPS: [(u32, &str); 4] = [(10, "AlbedoTexture"), (11, "HRTTexture"), (12, "FlowTexture"), (14, "MaskTexture")];
/// ExtendedData scalar -> byte offset in the 96-byte CB4 packing, component count.
pub const HAIR_VALUES: [(&str, usize, usize); 8] = [
    ("MedullaColor", 0, 3),
    ("CortexColor", 16, 3),
    ("SelfShadowing", 68, 1),
    ("RootInfluence", 72, 1),
    ("HeightInfluence", 76, 1),
    ("Thickness", 80, 1),
    ("Diffuse", 84, 1),
    ("Specular", 88, 1),
];
/// Reflectance volume: 64^3 RGBA16F, 6 mips (compute native verification).
pub const VOLUME: u32 = 64;
pub const VOLUME_MIPS: u32 = 6;
/// Palette CB2: 512 x 3 float4 rows; current at entry j, previous at j + 256.
pub const PALETTE_BYTES: usize = 24576;
pub const PREVIOUS_ENTRY: usize = 256;
/// Original container slice: (installed path, container sha256, container bytes, offset,
/// byte count, DXBC sha256) of the 3.3.93847 build. Read from the installed game at run
/// time; another build follows `D2R_VERSION_TOLERANT` (`d2r_shader_iridia::extract_original`).
pub type ContainerSlice = (&'static str, &'static str, u64, u64, u64, &'static str);
/// `cs_generate_hair_mips_c`-0 (the hair retained DXBC 7555e365 is this slice).
pub const MIPS_SOURCE: ContainerSlice = (
    "data/hd/shaders/cs_generate_hair_mips_c.bin",
    "77b2f8c651fa62332a634c4c312f54ad37b8800fa4bcf9ab866ac11ff5e7faa1",
    1696,
    236,
    1460,
    "7555e36509d1378b530d1b7e86cabf9123066d2590766b3f48197b968e5d0a40",
);
/// Original shader containers the player hair and caster programs lift (installed game).
pub const HAIR_SHADER_FILES: [&str; 7] = [
    "data/hd/shaders/vs_models_v.bin",
    "data/hd/shaders/vs_models_shadows_v.bin",
    "data/hd/shaders/ps_hair_p.bin",
    "data/hd/shaders/ps_hair_velocity_p.bin",
    "data/hd/shaders/cs_generate_hair_mips_c.bin",
    "data/hd/shaders/ps_hair_shadows_p.bin",
    "data/hd/shaders/ps_models_shadows_p.bin",
];
/// Authored host caller contracts of the hair pairs and the accepted ps_hair_p-6 null-SRV
/// fixtures, embedded (copied from the retained iridia50 exports; no evidence files).
pub const HAIR_CONTRACTS: &str = include_str!("map_hair_contracts.json");
pub const MIPS_PROFILE: &str = "hair-cs_generate_hair_mips_c-0";

#[derive(Clone, Debug, PartialEq)]
pub struct HairMaterial {
    ghost_colour_variant: u8,
    pub reflectance: String,
    pub values: Vec<(String, Vec<f32>)>,
    pub packed96: [u8; 96],
    /// ExtendedData member names/kinds (receipt).
    pub members: Vec<(String, u32, u32)>,
}

/// The `StandardHair` material of group material `material` of mesh `mesh` of an
/// original `.model`; `None` for any other technique.
pub fn hair_material(model: &[u8], mesh: &str, material: u32) -> Result<Option<HairMaterial>> {
    let mut r = Reader::new(model)?;
    let root = r.root();
    let f = r.find(root, "Meshes")?;
    let mut found = None;
    for node in r.array(f)? {
        let f = r.find(node, "Name")?;
        if r.string(f)? != mesh {
            continue;
        }
        need(found.is_none(), "unique original mesh name")?;
        need(r.has(node, "MaterialBindings")?, "mesh has material bindings")?;
        let f = r.find(node, "MaterialBindings")?;
        let bindings = r.array(f)?;
        let b = *bindings.get(material as usize).ok_or_else(|| bad("material index outside the bindings"))?;
        let f = r.find(b, "Material")?;
        let m = r.object(f)?;
        found = Some(read_hair(&mut r, m)?);
    }
    found.ok_or_else(|| bad(format!("mesh {mesh} absent from the original model")))
}
fn read_hair(r: &mut Reader, m: Node) -> Result<Option<HairMaterial>> {
    if !(m.data.valid() && m.type_ref.valid()) || !r.has(m, "ExtendedData")? {
        return Ok(None);
    }
    let f = r.find(m, "ExtendedData")?;
    let x = r.object(f)?;
    if !(x.data.valid() && x.type_ref.valid()) || !r.has(x, "technique")? {
        return Ok(None);
    }
    let f = r.find(x, "technique")?;
    if f.member.kind != 8 || r.string(f)? != HAIR_TECHNIQUE {
        return Ok(None);
    }
    let members: Vec<(String, u32, u32)> = r.members(x)?.into_iter().map(|m| (m.name, m.kind, m.array)).collect();
    let mut packed96 = [0u8; 96];
    let mut values = vec![];
    for (name, at, n) in HAIR_VALUES {
        need(r.has(x, name)?, &format!("StandardHair {name}"))?;
        let f = r.find(x, name)?;
        let mut v = vec![];
        for i in 0..n {
            let s = r.number(f.clone(), i as u32)?;
            need(s.is_finite(), &format!("finite {name}"))?;
            packed96[at + i * 4..at + i * 4 + 4].copy_from_slice(&s.to_le_bytes());
            v.push(s);
        }
        values.push((name.to_string(), v));
    }
    need(r.has(x, "ReflectanceTexture")?, "StandardHair ReflectanceTexture")?;
    let f = r.find(x, "ReflectanceTexture")?;
    need(f.member.kind == 8, &format!("ReflectanceTexture is a string (kind {})", f.member.kind))?;
    let reflectance = r.string(f)?;
    need(reflectance.ends_with(".dds") && !reflectance.is_empty(), "reflectance DDS path")?;
    let mut enabled = |name| -> Result<bool> {
        if !r.has(x, name)? { return Ok(false); }
        let f = r.find(x, name)?;
        Ok(r.bytes(f.data, 1)?[0] != 0)
    };
    let ghost_colour_variant = if enabled("VariantMaterial")? { 1 } else if enabled("ColorizationEnabled")? { 2 } else { 0 };
    Ok(Some(HairMaterial { reflectance, values, packed96, members, ghost_colour_variant }))
}

/// Raw28 declaration consumed by the key-4 VS (`actor_pipeline::vertex_layout`):
/// offset, bytes, original kind (None = recorded only), array length.
pub const RAW28: [(u32, u32, Option<u32>, u32, &str); 6] = [
    (0, 8, Some(17), 4, "Position"),
    (8, 4, None, 4, "weights"),
    (12, 4, None, 4, "joints"),
    (16, 4, Some(13), 4, "Normal"),
    (20, 4, Some(13), 4, "Tangent"),
    (24, 4, Some(21), 2, "TextureCoordinates0"),
];
/// Checks a mesh's raw stream against [`RAW28`] and its joints/weights against the
/// decoded model vertices. Returns the field facts.
pub fn check_raw28(raw: &RawVertexStream, mesh: &d2r_assets::model::Mesh) -> Result<Value> {
    need(raw.stride() == 28, &format!("{}: raw stride 28 (got {})", mesh.name, raw.stride()))?;
    let fields = raw.fields();
    need(fields.len() == RAW28.len(), "six raw28 fields")?;
    let mut facts = vec![];
    for (off, bytes, kind, array, name) in RAW28 {
        let f = fields.iter().find(|f| f.offset == off).ok_or_else(|| bad(format!("raw field at {off}")))?;
        need(f.byte_size == bytes && f.array_len == array, &format!("raw field {} at {off}: {bytes} bytes x{array}", f.name))?;
        if let Some(k) = kind {
            need(f.original_kind == k && f.name == name, &format!("raw field {name} kind {k}"))?;
        }
        facts.push(json!({"offset": off, "name": f.name, "kind": f.original_kind, "array": f.array_len, "bytes": f.byte_size}));
    }
    let (mut joint_mismatch, mut weight_err) = (0usize, 0f32);
    for (i, v) in mesh.vertices.iter().enumerate() {
        let row = raw.row(i as u32)?;
        for k in 0..4 {
            if v.weights[k] != 0. && row[12 + k] as u32 != v.joints[k] {
                joint_mismatch += 1;
            }
            weight_err = weight_err.max((row[8 + k] as f32 / 255. - v.weights[k]).abs());
        }
    }
    need(joint_mismatch == 0, "raw joints are the mesh-palette indices of the model")?;
    need(weight_err <= 1. / 255., "raw weights are the model weights (unorm8)")?;
    Ok(json!({"fields": facts, "weight_max_abs": weight_err}))
}

/// CB2 palette of one mesh (`actor_materials::accepted_palette` layout): entry j row
/// `axis` = column `axis` of the row-vector skin matrix of palette bone j; previous
/// pose at entry j + 256.
/// loadperf Report 88: stack-buffer variant of [`palette_bytes`] (zero per-mesh heap alloc).
pub fn palette_bytes_into(skin: &[[f32; 16]], palette: &[u32], previous: &[[f32; 16]], out: &mut [u8; PALETTE_BYTES]) -> Result<()> {
    need(palette.len() <= PREVIOUS_ENTRY, "mesh palette fits 256 entries")?;
    out.fill(0);
    for (pose, base) in [(skin, 0usize), (previous, PREVIOUS_ENTRY)] {
        for (j, &bone) in palette.iter().enumerate() {
            let m = pose.get(bone as usize).ok_or_else(|| bad("palette bone outside the pose"))?;
            for axis in 0..3 {
                for row in 0..4 {
                    let v = m[row * 4 + axis];
                    need(v.is_finite(), "finite skin matrix")?;
                    let to = ((base + j) * 12 + axis * 4 + row) * 4;
                    out[to..to + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
        }
    }
    Ok(())
}

pub fn palette_bytes(skin: &[[f32; 16]], palette: &[u32], previous: &[[f32; 16]]) -> Result<Vec<u8>> {
    need(palette.len() <= PREVIOUS_ENTRY, "mesh palette fits 256 entries")?;
    let mut out = vec![0u8; PALETTE_BYTES];
    for (pose, base) in [(skin, 0usize), (previous, PREVIOUS_ENTRY)] {
        for (j, &bone) in palette.iter().enumerate() {
            let m = pose.get(bone as usize).ok_or_else(|| bad("palette bone outside the pose"))?;
            for axis in 0..3 {
                for row in 0..4 {
                    let v = m[row * 4 + axis];
                    need(v.is_finite(), "finite skin matrix")?;
                    let to = ((base + j) * 12 + axis * 4 + row) * 4;
                    out[to..to + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
        }
    }
    Ok(out)
}

/// The used entries of one pose of [`palette_bytes`] (entries 0..palette.len(), the
/// same bytes and checks), written at entry 0 (current) or [`PREVIOUS_ENTRY`] (previous); the entries past
/// palette.len() of the 24 KB buffer hold the zeros it was created with.
pub fn palette_rows(pose: &[[f32; 16]], palette: &[u32], out: &mut Vec<u8>) -> Result<()> {
    need(palette.len() <= PREVIOUS_ENTRY, "mesh palette fits 256 entries")?;
    out.clear();
    out.reserve(palette.len() * 48);
    for &bone in palette {
        let m = pose.get(bone as usize).ok_or_else(|| bad("palette bone outside the pose"))?;
        for axis in 0..3 {
            for row in 0..4 {
                let v = m[row * 4 + axis];
                need(v.is_finite(), "finite skin matrix")?;
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    Ok(())
}

// Writes only the used current and previous pose slices of a bone palette, leaving zero-initialized tail entries untouched.
pub fn write_palette(queue: &mut dyn crate::upload::Write, buf: &wgpu::Buffer, bones: usize, full: &[u8]) {
    for r in palette_ranges(bones) {
        queue.write(buf, r.start as u64, &full[r]);
    }
}

fn palette_ranges(bones: usize) -> impl Iterator<Item = std::ops::Range<usize>> {
    let at = [0, PREVIOUS_ENTRY * 48];
    let whole = bones == PREVIOUS_ENTRY;
    let ranges = if whole { [0..PALETTE_BYTES, 0..0] } else { at.map(|a| a..a + bones * 48) };
    ranges.into_iter().filter(|r| !r.is_empty())
}

/// CB8 of mip dispatch `m` (1..=5): material bytes 0..0x5c, source mip at 0x5c,
/// destination extent at 0x60, source extent at 0x70 (fallen-monster
/// mip-constant proof of the original callback).
pub fn mip_constants(packed96: &[u8; 96], m: u32) -> Result<[u8; 128]> {
    need((1..VOLUME_MIPS).contains(&m), "mip dispatch 1..5")?;
    let mut cb = [0u8; 128];
    cb[..0x5c].copy_from_slice(&packed96[..0x5c]);
    cb[0x5c..0x60].copy_from_slice(&(m - 1).to_le_bytes());
    for c in 0..3 {
        cb[0x60 + c * 4..0x64 + c * 4].copy_from_slice(&(VOLUME >> m).to_le_bytes());
        cb[0x70 + c * 4..0x74 + c * 4].copy_from_slice(&(VOLUME >> (m - 1)).to_le_bytes());
    }
    Ok(cb)
}

/// Payload of the original reflectance DDS: 128-byte header (64^3, FourCC 113 =
/// A16B16G16R16F), then mip 0.
pub fn reflectance_mip0(dds: &[u8]) -> Result<&[u8]> {
    let n = (VOLUME * VOLUME * VOLUME * 8) as usize;
    need(dds.len() == 128 + n && &dds[..4] == b"DDS ", "reflectance DDS: 128-byte header + 64^3 RGBA16F")?;
    let u = |o: usize| u32::from_le_bytes(dds[o..o + 4].try_into().unwrap());
    need(u(12) == VOLUME && u(16) == VOLUME && u(24) == VOLUME && u(84) == 113, "reflectance DDS 64^3 FourCC 113")?;
    Ok(&dds[128..])
}

/// One hair material group of a mesh.
// Clone for ActorSet::with_clips (a set that adds clips shares its meshes)
#[derive(Clone)]
pub struct HairGroup {
    pub(crate) source_group: usize,
    pub first_index: u32,
    pub index_count: u32,
    pub maps: TextureMaps,
    pub material: HairMaterial,
}
/// One original hair mesh: unchanged raw28 rows, indices, palette, groups.
// Clone for ActorSet::with_clips (a set that adds clips shares its meshes)
#[derive(Clone)]
pub struct HairMesh {
    pub(crate) sets: Option<preview_sets::MaterialSets>,
    pub name: String,
    pub raw28: Vec<u8>,
    pub indices: Vec<u32>,
    pub palette: Vec<u32>,
    pub groups: Vec<HairGroup>,
    pub raw_facts: Value,
}

/// Read an original asset from `source`, else from the installed game storage
/// (`CascSource::locate`; the extracted tree does not hold global hair volumes).
pub fn read_installed(source: &mut dyn d2r_assets::source::AssetSource, path: &str) -> Result<(Arc<[u8]>, &'static str)> {
    crate::shadersrc::shared(path, || match source.read(path) {
        Ok(b) => Ok((b, "asset source")),
        Err(first) => {
            let mut casc = d2r_assets::casc::CascSource::locate().map_err(|e| bad(format!("{path}: {} / CASC: {}", first.0, e.0)))?;
            Ok((d2r_assets::source::AssetSource::read(&mut casc, path)?, "installed CASC storage (CascSource::locate)"))
        }
    })
}

/// The installed original shader containers of [`HAIR_SHADER_FILES`] (asset source, else
/// installed CASC), read once when the actor loads. No repository files.
#[derive(Clone, Default)]
pub struct HairShaders {
    pub files: Vec<(String, Arc<[u8]>, &'static str)>,
}
impl HairShaders {
    /// Err = the first unreadable path (`unresolved input: <path> (<reason>)`).
    pub fn read(source: &mut dyn d2r_assets::source::AssetSource) -> std::result::Result<Self, String> {
        let mut files = vec![];
        for p in HAIR_SHADER_FILES {
            let (b, from) = read_installed(source, p).map_err(|e| format!("unresolved input: {p} ({e})"))?;
            files.push((p.to_string(), b, from));
        }
        Ok(Self { files })
    }
    pub fn get(&self, path: &str) -> std::result::Result<Arc<[u8]>, String> {
        self.files.iter().find(|(p, ..)| p == path).map(|(_, b, _)| b.clone()).ok_or_else(|| format!("unresolved input: {path}"))
    }
    /// Lift one original program slice of an installed container.
    pub fn extract(&self, (path, sha, n, offset, count, dxbc): ContainerSlice, stage: d2r_shader_iridia::Stage) -> Result<d2r_shader_iridia::SourceShader> {
        let id = d2r_shader_iridia::SourceIdentity { path: path.into(), resource_sha256: sha.into(), resource_bytes: n, offset, byte_count: count, dxbc_sha256: dxbc.into(), stage };
        let bytes = self.get(path).map_err(bad)?;
        // `extract_original` without the container copy; the container digest is
        // computed once while the shared container lives (same checks, same identity).
        d2r_shader_iridia::shader_payload::source_cache::extract_original_shared(&id, &bytes).map_err(|e| bad(format!("{path}#{offset}: {e}")))
    }
    /// One `VERSION WARN:` line per installed container whose bytes differ from the pinned
    /// 3.3.93847 container (`pinned`: path, sha256).
    pub fn version_warnings(&self, pinned: &[(&str, &str)]) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for (p, want) in pinned {
            let Ok(b) = self.get(p) else { continue };
            // remembered for the shared container (the extracts reuse it).
            let found = d2r_shader_iridia::shader_payload::source_cache::sha256_shared(&b);
            let line = format!("VERSION WARN: {p} {want} -> {found}");
            if found != *want && !out.contains(&line) {
                out.push(line);
            }
        }
        out
    }
}
/// Logical reads of `actor_prepare::source_from` (`<base>/data/hd/shaders/<file>`) map
/// to the installed container.
impl crate::actor_program_inputs::ProgramInput for HairShaders {
    fn read(&self, logical: &str) -> d2r_shader_iridia::Result<Arc<[u8]>> {
        let at = logical.find("data/hd/shaders/").ok_or_else(|| d2r_shader_iridia::Error::Io(format!("unresolved input: {logical}")))?;
        self.get(&logical[at..]).map_err(d2r_shader_iridia::Error::Io)
    }
}
/// The embedded hair contracts, parsed.
pub fn hair_contracts() -> Result<Value> {
    serde_json::from_str(HAIR_CONTRACTS).map_err(bad)
}
/// One actor177 hair pair from the installed containers and the embedded contracts (the
/// `actor_prepare::prepare_from` steps without its evidence/resolve inputs).
#[cfg(feature = "map-shadow")]
pub(crate) fn prepare_pair( // Map_gpuskin prepares the ActorVertex4 stage the same way
    shaders: &HairShaders,
    contracts: &Value,
    target: &d2r_shader_iridia::TargetContract,
    pair: (d2r_shader::actor::ActorShader, d2r_shader::actor::ActorShader),
) -> d2r_shader_iridia::Result<d2r_shader_iridia::PreparedGraphics> {
    prepare_pair_with(shaders, contracts, target, pair, None)
}
/// `fixtures` = an explicit reviewed null-SRV set (JSON rows of
/// `NullImageFixture`) for a program whose set is not embedded (the skin program).
#[cfg(feature = "map-shadow")]
pub(crate) fn prepare_pair_with(
    shaders: &HairShaders,
    contracts: &Value,
    target: &d2r_shader_iridia::TargetContract,
    (va, fa): (d2r_shader::actor::ActorShader, d2r_shader::actor::ActorShader),
    fixtures: Option<Vec<Value>>,
) -> d2r_shader_iridia::Result<d2r_shader_iridia::PreparedGraphics> {
    use d2r_shader_iridia::{caller_projection::*, resource_contract::CallerContract, stage_link::{DRAW_REVISION, DrawContract}, Error as E};
    let (vp, fp) = (d2r_shader::actor::profile(va), d2r_shader::actor::profile(fa));
    let v = crate::actor_prepare::source_from(shaders, &vp)?;
    let f = crate::actor_prepare::source_from(shaders, &fp)?;
    let row = |p: &d2r_shader::compiler::OriginalProfile| -> d2r_shader_iridia::Result<(CallerContract, Value)> {
        let name = p.identity.trim_start_matches("actor177-").trim_end_matches("-v1");
        let r = &contracts["actor"][name];
        if r["original"]["original_dxbc_sha256"] != p.dxbc_sha256 || r["original"]["original_resource_sha256"] != p.resource_sha256 {
            return Err(E::Identity(format!("embedded caller contract {name} is for another program")));
        }
        Ok((serde_json::from_value(r["caller"].clone())?, r["original"].clone()))
    };
    let (vc, _) = row(&vp)?;
    let (fc, original) = row(&fp)?;
    // PS7 (weighted) carries the same sealed null-SRV fixture set as PS6.
    // The sealed rows also go into the preparation cache key.
    let mut sealed: Option<Vec<NullImageFixture>> = None;
    let cap = if let Some(rows) = fixtures {
        let set = rows.into_iter().map(serde_json::from_value::<NullImageFixture>).collect::<std::result::Result<Vec<_>, _>>()?;
        sealed = Some(set.clone());
        Some(CallerCapability::seal(&fp.identity, set, None).map_err(E::Unsupported)?)
    } else if matches!(fa, d2r_shader::actor::ActorShader::HairOpaque6 | d2r_shader::actor::ActorShader::HairWeighted7) {
        let mut fixtures = vec![serde_json::from_value::<NullImageFixture>(original["null_srv_fixture"].clone())?];
        for x in original["additional_null_srv_fixtures"].as_array().ok_or_else(|| E::Identity("null fixtures absent".into()))? {
            fixtures.push(serde_json::from_value(x.clone())?);
        }
        sealed = Some(fixtures.clone());
        Some(CallerCapability::seal(&fp.identity, fixtures, None).map_err(E::Unsupported)?)
    } else {
        None
    };
    let fc = match &cap {
        Some(cap) => d2r_shader_iridia::projected_caller_contract(&f, &fc, cap)?,
        None => fc,
    };
    let draw = DrawContract { revision: DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 };
    // Served from the player program cache when one is on (same checks as a fresh result).
    let dir = crate::actor_prepare_cache::current();
    let key = serde_json::json!({"caller_vertex": vc, "caller_fragment": fc, "fixtures": sealed, "draw": draw, "target": target});
    crate::actor_prepare_cache::graphics(dir.as_deref(), &fp.identity, &v, &f, key, || {
        let out = d2r_shader_iridia::prepare_controlled_graphics(&fp.identity, &v, &f, &vc, &fc, &draw, target, cap.as_ref())?;
        out.validate_for_profile(&fp.identity, v.identity(), f.identity())?;
        Ok(out)
    })
}

/// CPU-prepared original hair programs (no device).
#[cfg(feature = "map-shadow")]
pub struct ActorHairPrograms {
    pub depth: d2r_shader_iridia::PreparedGraphics,
    pub opaque: d2r_shader_iridia::PreparedGraphics,
    /// Pass 0x2 `vs_models_v`-4 + `ps_hair_p`-7; Err = withheld reason.
    pub weighted: std::result::Result<d2r_shader_iridia::PreparedGraphics, String>,
    pub mips: d2r_shader_iridia::PreparedShader,
    pub null_fixtures: Value,
    pub receipt: Value,
}
#[cfg(feature = "map-shadow")]
impl ActorHairPrograms {
    pub fn target(l: &wgpu::Limits) -> d2r_shader_iridia::TargetContract {
        d2r_shader_iridia::TargetContract {
            revision: "d2r-iridia50-target-v1".into(),
            backend: "dx12".into(),
            max_bind_groups: l.max_bind_groups,
            max_bindings_per_bind_group: l.max_bindings_per_bind_group,
            max_uniform_buffer_binding_size: l.max_uniform_buffer_binding_size as u64,
            max_storage_buffer_binding_size: l.max_storage_buffer_binding_size as u64,
            compute: None,
        }
    }
    /// Source caller of the mip compute: b8 128 B, t10 3D, s5, write-only u4 RGBA16F 3D.
    pub fn mips_contract() -> d2r_shader_iridia::resource_contract::CallerContract {
        use d2r_shader_iridia::resource_contract::{CallerContract, RESOURCE_REVISION, RegisterClass::*, ResourceContract, ResourceContractKind as K};
        let row = |class, register, binding, resource| ResourceContract { class, register, space: 0, count: 1, group: 2, binding, resource };
        CallerContract {
            revision: RESOURCE_REVISION.into(),
            resources: vec![
                row(ConstantBuffer, 8, 8, K::ConstantBuffer { bound_bytes: 128 }),
                row(ShaderResource, 10, 42, K::Texture { dimension: "d3".into(), arrayed: false, multisampled: false, sample: "float".into() }),
                row(Sampler, 5, 69, K::Sampler { comparison: false }),
                row(UnorderedAccess, 4, 100, K::StorageImage { dimension: "d3".into(), arrayed: false, access: "write".into(), format: "Rgba16Float".into() }),
            ],
        }
    }
    /// From the installed containers and the embedded contracts only (no repository reads).
    pub fn prepare(shaders: &HairShaders, limits: &wgpu::Limits) -> Result<Self> {
        use d2r_shader::actor::{self, ActorShader as A};
        let t0 = std::time::Instant::now();
        let profiles: Vec<(String, String)> = [A::ActorVertex4, A::ActorDepthVertex4, A::HairOpaque6, A::HairWeighted7, A::HairDepthVelocity0]
            .into_iter()
            .map(actor::profile)
            .map(|p| (p.path, p.resource_sha256))
            .chain([(MIPS_SOURCE.0.to_string(), MIPS_SOURCE.1.to_string())])
            .collect();
        let pinned: Vec<(&str, &str)> = profiles.iter().map(|(p, s)| (p.as_str(), s.as_str())).collect();
        let version_warnings = shaders.version_warnings(&pinned);
        for w in &version_warnings {
            eprintln!("{w}");
        }
        let contracts = hair_contracts()?;
        let target = Self::target(limits);
        let depth = prepare_pair(shaders, &contracts, &target, (A::ActorDepthVertex4, A::HairDepthVelocity0)).map_err(|e| bad(format!("depth pair: {e}")))?;
        let opaque = prepare_pair(shaders, &contracts, &target, (A::ActorVertex4, A::HairOpaque6)).map_err(|e| bad(format!("opaque pair: {e}")))?;
        let id = &contracts["actor"]["HairOpaque6"]["original"];
        let null_fixtures = json!({"null_srv_fixture": id["null_srv_fixture"], "additional": id["additional_null_srv_fixtures"]});
        // The weighted pair; a refusal withholds only pass 0x2.
        let weighted = weighted_fixtures_match(&contracts)
            .and_then(|_| prepare_pair(shaders, &contracts, &target, (A::ActorVertex4, A::HairWeighted7)).map_err(|e| format!("weighted pair: {e}")));
        let cs = shaders.extract(MIPS_SOURCE, d2r_shader_iridia::Stage::Compute)?;
        let sha = cs.identity().dxbc_sha256.clone();
        let mut ct = target.clone();
        ct.compute = Some(d2r_shader_iridia::ComputeLimits {
            max_invocations_per_workgroup: limits.max_compute_invocations_per_workgroup,
            max_workgroup_size: [limits.max_compute_workgroup_size_x, limits.max_compute_workgroup_size_y, limits.max_compute_workgroup_size_z],
            max_workgroup_storage_size: limits.max_compute_workgroup_storage_size as u64,
        });
        let dir = crate::actor_prepare_cache::current();
        let mips = crate::actor_prepare_cache::compute(dir.as_deref(), MIPS_PROFILE, &cs, json!({"caller": Self::mips_contract(), "target": ct}), || {
            let p = d2r_shader_iridia::prepare_controlled_compute(MIPS_PROFILE, &cs, &Self::mips_contract(), &ct)?;
            p.validate_artifact()?;
            Ok(p)
        })
        .map_err(bad)?;
        let receipt = json!({
            "depth": {"pair": "ActorDepthVertex4 + HairDepthVelocity0 (vs_models_shadows_v-4 + ps_hair_velocity_p-0)", "vs": depth.vertex.identity().payload_sha256, "ps": depth.fragment.identity().payload_sha256},
            "opaque": {"pair": "ActorVertex4 + HairOpaque6 (vs_models_v-4 + ps_hair_p-6)", "vs": opaque.vertex.identity().payload_sha256, "ps": opaque.fragment.identity().payload_sha256},
            "weighted": match &weighted {
                Ok(w) => json!({"pair": "ActorVertex4 + HairWeighted7 (vs_models_v-4 + ps_hair_p-7)", "vs": w.vertex.identity().payload_sha256, "ps": w.fragment.identity().payload_sha256}),
                Err(e) => json!({"withheld": e}),
            },
            "mips": {"dxbc": sha, "payload": mips.payload().bytes_sha256(), "kind": mips.payload().kind()},
            "null_projection": null_fixtures,
            "inputs": shaders.files.iter().map(|(p, b, from)| json!({"path": p, "bytes": b.len(), "sha256": d2r_shader_iridia::shader_payload::source_cache::sha256_shared(b), "from": from})).collect::<Vec<_>>(),
            "contracts": "embedded map_hair_contracts.json",
            "version_warnings": version_warnings,
            "prepare_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Self { depth, opaque, weighted, mips, null_fixtures, receipt })
    }
}

/// PS7 is bound with PS6's null-SRV fixture set; refuse if the embedded PS7
/// identity names a different set (registers, bindings, dimensions).
pub fn weighted_fixtures_match(contracts: &Value) -> std::result::Result<(), String> {
    let set = |name: &str| -> Vec<(Value, Value, Value)> {
        let o = &contracts["actor"][name]["original"];
        std::iter::once(&o["null_srv_fixture"]).chain(o["additional_null_srv_fixtures"].as_array().into_iter().flatten()).map(|f| (f["original_register"].clone(), f["binding"].clone(), f["dimension"].clone())).collect()
    };
    let (six, seven) = (set("HairOpaque6"), set("HairWeighted7"));
    if seven.is_empty() || six != seven {
        return Err(format!("unresolved input: embedded HairWeighted7 null-SRV fixtures {seven:?} differ from HairOpaque6 {six:?}"));
    }
    Ok(())
}

/// PS6 global images that the sealed actor177 capability null-projects, with the
/// branch that reads each (ps_hair_p-6 asm) and the frame-bank words of that branch.
pub const NULL_GLOBALS: [(&str, &str); 8] = [
    ("t33", "point-light shadow cube (s7 cmp): tiled point lights with a shadow (t5/t8 light records)"),
    ("t39", "sun shadow cascades (s6 cmp, s3): cb10[33].w > 0 (cb1[0].x == 1) or cb10[31].w > 0 (cb1[2].w == 0)"),
    ("t40", "spot shadow array (s6 cmp): tiled lights with shadow index 0..3 (cb6 rows)"),
    ("t44", "screen-space light occlusion (s0): sampled unconditionally, applied when cb2[20].y * cb1[3].w > 0 (sun), cb2[20].y * cb1[6].w > 0, cb2[20].y * light.z > 0"),
    ("t45", "volume (s1): cb10[85].w != 0 and t46 > 0"),
    ("t46", "volume (s4): cb10[85].w != 0"),
    ("t47", "volume (s1): cb10[85].w != 0 and t48 > 0"),
    ("t48", "volume (s4): cb10[85].w != 0"),
];
/// PS CB2 of the hair draws = the steady root16 of the frame bank with rows 0..17 =
/// [`crate::map_skin::COLOURISATION_IDENTITY`] (three blocks: colorAdjustment (0,0,0,1), four
/// hue/saturation rows 0, colorTint (1,1,1,0)), as the skin draw of the same character.
/// SOURCE (CPU reading of ps_hair_p-7): cb2 rows 0..5 are the first colourisation block (hue offset
/// cb2[0].x, hue-sector rows 1..4, `exp2(log2(saturate(rgb)) * cb2[0].w)`, tint lerp cb2[5]); row 6
/// starts the next block. The bank's own rows 0..17 belong to the donor window, not to the
/// character: with cb2[0].w <= 0 the gamma step returns NaN for a colour channel of exactly 0
/// (GPU result nan onset run: every NaN hair texel starts in that step). The Sorceress has no
/// variantdata dependency (wiki Sorceress reflection scene input42); the native default uploader
/// stays UNPROVED ([`crate::map_skin::COLOURISATION_LABEL`]).
pub fn hair_root16(bank_root16: &[u8]) -> Vec<u8> {
    let mut r = crate::map_standard::steady_state_root16(bank_root16);
    for (i, f) in crate::map_skin::COLOURISATION_IDENTITY.iter().enumerate() {
        r[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
    }
    r
}
/// The bank's PS CB2 rows 0..5 (first colourisation block) as read, for the start report.
fn colourisation_rows(bank_root16: &[u8]) -> Vec<[f32; 4]> {
    (0..6).map(|row| std::array::from_fn(|c| f32::from_le_bytes(bank_root16[row * 16 + c * 4..row * 16 + c * 4 + 4].try_into().unwrap()))).collect()
}
fn f32_at(b: &[u8], root: usize, row: usize, c: usize) -> f32 {
    let o = root * 1536 + row * 16 + c * 4;
    f32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn i32_at(b: &[u8], root: usize, row: usize, c: usize) -> i32 {
    let o = root * 1536 + row * 16 + c * 4;
    i32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
/// Which null globals PS6 reads under the frame bank `b` (roots: CB1 = 15, CB2 =
/// steady `root16`, CB10 = 24). Tiled-light reads (t33/t40) depend on the light
/// grid contents and are reported as such.
pub fn null_reads(b: &[u8], root16: &[u8]) -> Value {
    NullWords::read(b, root16).report()
}
/// The bank words [`null_reads`] reports; the report is rebuilt only when they change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NullWords {
    cb2_20y: f32,
    m33: i32,
    m31: i32,
    c0x: i32,
    c2w: i32,
    sun_w: f32,
    l2_w: f32,
    v85: i32,
}
impl NullWords {
    /// Bit-equal words (so +0 / -0 and NaN payloads, which the report prints, count as changes).
    pub fn same(&self, o: &Self) -> bool {
        let f = |a: f32, b: f32| a.to_bits() == b.to_bits();
        f(self.cb2_20y, o.cb2_20y) && f(self.sun_w, o.sun_w) && f(self.l2_w, o.l2_w) && (self.m33, self.m31, self.c0x, self.c2w, self.v85) == (o.m33, o.m31, o.c0x, o.c2w, o.v85)
    }
    pub fn read(b: &[u8], root16: &[u8]) -> Self {
        Self {
            cb2_20y: f32::from_le_bytes(root16[20 * 16 + 4..20 * 16 + 8].try_into().unwrap()),
            m33: i32_at(b, 24, 33, 3),
            m31: i32_at(b, 24, 31, 3),
            c0x: i32_at(b, 15, 0, 0),
            c2w: i32_at(b, 15, 2, 3),
            sun_w: f32_at(b, 15, 3, 3),
            l2_w: f32_at(b, 15, 6, 3),
            v85: i32_at(b, 24, 85, 3),
        }
    }
    pub fn report(self) -> Value {
        let Self { cb2_20y, m33, m31, c0x, c2w, sun_w, l2_w, v85 } = self;
        null_report(cb2_20y, m33, m31, c0x, c2w, sun_w, l2_w, v85)
    }
}
#[allow(clippy::too_many_arguments)]
fn null_report(cb2_20y: f32, m33: i32, m31: i32, c0x: i32, c2w: i32, sun_w: f32, l2_w: f32, v85: i32) -> Value {
    let t39 = (c0x == 1 && m33 > 0) || (c0x == 1 && c2w == 0 && m31 > 0);
    let t44 = cb2_20y * sun_w > 0. || cb2_20y * l2_w > 0.;
    json!({
        "words": {"cb10[33].w": m33, "cb10[31].w": m31, "cb1[0].x": c0x, "cb1[2].w": c2w, "cb2[20].y": cb2_20y, "cb1[3].w": sun_w, "cb1[6].w": l2_w, "cb10[85].w": v85},
        "t39_read": t39,
        "t44_applied_directional": t44,
        "t44_applied_tiled": format!("when a tiled light has z > 0 and cb2[20].y ({cb2_20y}) > 0"),
        "t45_t48_read": v85 != 0,
        "t33_t40_read": "only for tiled lights with shadows (host light grid contents)",
        "null_value": "null SRV: every sample/compare returns 0",
    })
}

/// Original D3D12 comparison function code -> wgpu.
fn compare_fn(code: u32) -> Result<wgpu::CompareFunction> {
    use wgpu::CompareFunction as C;
    Ok(match code {
        1 => C::Never,
        2 => C::Less,
        3 => C::Equal,
        4 => C::LessEqual,
        5 => C::Greater,
        6 => C::NotEqual,
        7 => C::GreaterEqual,
        8 => C::Always,
        _ => return Err(bad(format!("comparison function {code}"))),
    })
}
/// Sampler of the original table entry `s`, including comparison entries
/// (filter 0x80 point / 0x95 linear comparison).
/// `compare` = whether the stage declares a comparison sampler at this register.
pub fn table_sampler(device: &wgpu::Device, s: &crate::map_environment::OriginalSampler, compare: bool) -> Result<(wgpu::Sampler, Value)> {
    let fact = json!({"register": s.register, "filter": s.filter, "address": s.address, "aniso": s.max_anisotropy, "comparison": s.comparison, "border": s.border, "lod": [s.min_lod, s.max_lod]});
    if s.filter & 0x80 == 0 {
        let d = crate::map_environment::wgpu_sampler(s)?;
        return Ok((device.create_sampler(&d), fact));
    }
    let lin = match s.filter {
        0x80 => false,
        0x95 => true,
        f => return Err(bad(format!("comparison sampler filter {f:#x} not admitted"))),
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
    let border = if s.address.contains(&4) {
        Some(match s.border {
            [0., 0., 0., 0.] => wgpu::SamplerBorderColor::TransparentBlack,
            [0., 0., 0., 1.] => wgpu::SamplerBorderColor::OpaqueBlack,
            [1., 1., 1., 1.] => wgpu::SamplerBorderColor::OpaqueWhite,
            _ => return Err(bad("border colour outside the wgpu set")),
        })
    } else {
        None
    };
    let (f, m) = if lin { (wgpu::FilterMode::Linear, wgpu::MipmapFilterMode::Linear) } else { (wgpu::FilterMode::Nearest, wgpu::MipmapFilterMode::Nearest) };
    let d = wgpu::SamplerDescriptor {
        label: Some("1121 hair original comparison sampler"),
        address_mode_u: addr(s.address[0])?,
        address_mode_v: addr(s.address[1])?,
        address_mode_w: addr(s.address[2])?,
        mag_filter: f,
        min_filter: f,
        mipmap_filter: m,
        lod_min_clamp: s.min_lod,
        lod_max_clamp: s.max_lod.min(32.),
        compare: if compare { Some(compare_fn(s.comparison)?) } else { None },
        anisotropy_clamp: 1,
        border_color: border,
    };
    Ok((device.create_sampler(&d), fact))
}

/// Depth-compare sample sites of a prepared stage (naga `ImageSample` with
/// `depth_ref`), keyed by sampler binding. Any such site needs a comparison sampler.
pub fn compare_sites(module: &naga::Module) -> Value {
    let mut sites = std::collections::BTreeMap::<String, usize>::new();
    let funcs = module.functions.iter().map(|(_, f)| f).chain(module.entry_points.iter().map(|e| &e.function));
    for f in funcs {
        for (_, e) in f.expressions.iter() {
            if let naga::Expression::ImageSample { sampler, depth_ref: Some(_), .. } = e {
                let key = match f.expressions[*sampler] {
                    naga::Expression::GlobalVariable(g) => match &module.global_variables[g].binding {
                        Some(b) => format!("{}:{}", b.group, b.binding),
                        None => "unbound".into(),
                    },
                    _ => "indirect".into(),
                };
                *sites.entry(key).or_default() += 1;
            }
        }
    }
    json!(sites)
}

#[cfg(feature = "map-shadow")]
struct HairDraw {
    active: bool,
    first: u32,
    count: u32,
    ps_depth: wgpu::BindGroup,
    ps_opaque: wgpu::BindGroup,
    /// PS7 entries (t42 = [`Res::Ao`]), built into a group at encode time.
    ps_weighted: Option<Vec<(u32, Res)>>,
}
/// PS7 t42 binding (register 42 + 32).
pub const AO_BINDING: u32 = 74;
/// An owned bind-group resource; `Ao` = the host ASSAO factor view (t42).
#[derive(Clone)]
pub enum Res {
    Buffer(wgpu::Buffer),
    View(wgpu::TextureView),
    Sampler(wgpu::Sampler),
    Ao,
}
#[cfg(feature = "map-shadow")]
pub(crate) fn res_group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, entries: &[(u32, Res)], ao: Option<&wgpu::TextureView>, label: &str) -> Result<wgpu::BindGroup> {
    let mut e = vec![];
    for (binding, r) in entries {
        let resource = match r {
            Res::Buffer(b) => b.as_entire_binding(),
            Res::View(v) => wgpu::BindingResource::TextureView(v),
            Res::Sampler(s) => wgpu::BindingResource::Sampler(s),
            Res::Ao => wgpu::BindingResource::TextureView(ao.ok_or_else(|| bad("t42 AO view absent"))?),
        };
        e.push(wgpu::BindGroupEntry { binding: *binding, resource });
    }
    Ok(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout, entries: &e }))
}
#[cfg(feature = "map-shadow")]
struct HairMeshGpu {
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    palette: wgpu::Buffer,
    bones: Vec<u32>,
    vs_depth: wgpu::BindGroup,
    vs_opaque: wgpu::BindGroup,
    vs_weighted: Option<wgpu::BindGroup>,
    draws: Vec<HairDraw>,
}
/// The skin matrices to write, and their shared copy when the caller has one.
struct Pose<'a> {
    skin: &'a [[f32; 16]],
    shared: Option<&'a crate::palette_ahead::Skin>,
}
/// Frame-bank roots copied into the hair programs' static CBs: (binding name, bank root).
pub const HAIR_ROOTS: [(&str, usize); 6] = [("VS CB0", 0), ("VS CB3", 3), ("PS CB0", 14), ("PS CB1", 15), ("PS CB3", 17), ("PS CB10", 24)];

#[cfg(feature = "map-shadow")]
struct SharedHairMesh {
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    materials: Vec<wgpu::Buffer>,
}
/// A player look key covers mip materials but can span different mesh uploads.
#[cfg(feature = "map-shadow")]
pub(crate) enum HairMeshInputs<'a> {
    MaterialsOnly(&'a [HairMesh]),
    Fixed(&'a [HairMesh]),
}

#[cfg(feature = "map-shadow")]
impl<'a> HairMeshInputs<'a> {
    fn split(self) -> (&'a [HairMesh], &'a [HairMesh]) {
        match self {
            Self::MaterialsOnly(meshes) => (meshes, &[]),
            Self::Fixed(meshes) => (meshes, meshes),
        }
    }
}

/// This structure holds the part of a hair
/// bind that depends only on the programs, the hair meshes' materials and the reflectance DDS (stage
/// modules, layouts, the depth/opaque/weighted pipelines, the original samplers, the reflectance volumes,
/// immutable mesh vertex/index/material/draw-base buffers and the null-SRV zero images). Immutable once
/// created, so every unit of a kind shares one copy (`Arc`) and it can be created off the frame thread.
#[cfg(feature = "map-shadow")]
struct HairStages {
    dvs: Vec<crate::precise_stage::ReceiptBinding>,
    dfs: Vec<crate::precise_stage::ReceiptBinding>,
    ovs: Vec<crate::precise_stage::ReceiptBinding>,
    ofs: Vec<crate::precise_stage::ReceiptBinding>,
    wvs_bindings: Vec<crate::precise_stage::ReceiptBinding>,
    wfs_bindings: Vec<crate::precise_stage::ReceiptBinding>,
    dobj: crate::precise_stage::PreciseLayoutObjects,
    oobj: crate::precise_stage::PreciseLayoutObjects,
    wobj: Option<crate::precise_stage::PreciseLayoutObjects>,
    depth: wgpu::RenderPipeline,
    opaque: wgpu::RenderPipeline,
    weighted_pipeline: Option<wgpu::RenderPipeline>,
    weighted_err: String,
    pipelines_receipt: Value,
    weighted_fragment: Option<Value>,
    compare_sites: usize,
}

#[cfg(any(test, feature = "map-shadow"))]
struct OncePerKey<T>(std::sync::Mutex<std::collections::HashMap<String, Arc<std::sync::Mutex<Option<Arc<T>>>>>>);
#[cfg(any(test, feature = "map-shadow"))]
impl<T> Default for OncePerKey<T> {
    fn default() -> Self {
        Self(Default::default())
    }
}
#[cfg(any(test, feature = "map-shadow"))]
impl<T> OncePerKey<T> {
    fn get(&self, key: String, make: impl FnOnce() -> Result<(T, bool)>) -> Result<Arc<T>> {
        let slot = self.0.lock().unwrap_or_else(|p| p.into_inner()).entry(key).or_default().clone();
        let mut slot = slot.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(have) = &*slot {
            return Ok(have.clone());
        }
        let (made, keep) = make()?;
        let made = Arc::new(made);
        if keep {
            *slot = Some(made.clone());
        }
        Ok(made)
    }
}

#[cfg(feature = "map-shadow")]
fn stages_of(owner: &crate::precise_stage::PreciseOwner, programs: &ActorHairPrograms) -> Result<Arc<HairStages>> {
    if std::env::var_os("D2R_PS7_WGSL").is_some() {
        return HairStages::new(owner, programs).map(Arc::new);
    }
    let pair = |p: &d2r_shader_iridia::PreparedGraphics| [p.vertex.payload().digest(), p.fragment.payload().digest()];
    let key = format!(
        "{:?} {:?} {:?} {:?}",
        pair(&programs.depth),
        pair(&programs.opaque),
        programs.weighted.as_ref().map(pair),
        crate::formats::opaque_formats(),
    );
    owner.caches().get::<OncePerKey<HairStages>>().get(key, || {
        let made = HairStages::new(owner, programs)?;
        let keep = made.weighted_pipeline.is_some() || programs.weighted.is_err();
        Ok((made, keep))
    })
}

#[cfg(feature = "map-shadow")]
pub struct HairShared {
    stages: Arc<HairStages>,
    samplers: Vec<wgpu::Sampler>,
    sampler_facts: Vec<Value>,
    sampler_of: std::collections::BTreeMap<usize, usize>,
    _volumes: Vec<(String, wgpu::Texture)>,
    volume_views: Vec<(String, wgpu::TextureView)>,
    volume_facts: Vec<Value>,
    fixture_bindings: Vec<u32>,
    zero: Vec<((crate::precise_stage::TexDim, bool), wgpu::Texture, wgpu::TextureView)>,
    draw_word: wgpu::Buffer,
    shared_meshes: Vec<SharedHairMesh>,
    pub create_ms: f64,
}
#[cfg(feature = "map-shadow")]
impl HairStages {
    fn new(owner: &crate::precise_stage::PreciseOwner, programs: &ActorHairPrograms) -> Result<Self> {
        use crate::precise_stage as ps;
        let device = owner.device();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pair = |p: &d2r_shader_iridia::PreparedGraphics| -> Result<(ps::StagePayload, ps::StagePayload)> {
            Ok((ps::StagePayload::from_shader_payload(p.vertex.payload())?, ps::StagePayload::from_shader_payload(p.fragment.payload())?))
        };
        let hitch_span = d2r_assets::hitch::span("fur bind: depth + opaque shader modules");
        let (dvs, dfs) = pair(&programs.depth)?;
        let (ovs, ofs) = pair(&programs.opaque)?;
        let dvs_depth = dvs.for_depth_pair(owner, true)?;
        let dmods = ps::create_pair(owner, &dvs_depth, &dfs)?;
        let ovs_depth = ovs.for_depth_pair(owner, true)?;
        let omods = ps::create_pair(owner, &ovs_depth, &ofs)?;
        drop(hitch_span);
        let dobj = dmods.layout.create(device, "hair depth prepass");
        let oobj = omods.layout.create(device, "hair opaque");
        let wstages = programs.weighted.as_ref().map_err(|e| e.clone()).and_then(|w| pair(w).map_err(|e| e.to_string()));
        let wstages = match (wstages, std::env::var("D2R_PS7_WGSL")) {
            (Ok((v, f)), Ok(path)) => (|| -> Result<(ps::StagePayload, ps::StagePayload)> {
                let text = std::fs::read_to_string(&path).map_err(|e| bad(format!("{path}: {e}")))?;
                let module = naga::front::wgsl::parse_str(&text).map_err(|e| bad(format!("{path}: {}", e.emit_to_string(&text))))?;
                let bindings = ps::bindings_from_module(&module)?;
                let ps::StagePayload::Ordinary { words, .. } = &f else {
                    return Err(bad("PS7 is a precise stage; the WGSL override is refused"));
                };
                println!("player hair weighted DIAGNOSTIC: PS7 from {path} (D2R_PS7_WGSL; not the original program)");
                Ok((v, ps::StagePayload::Ordinary { stage: ps::PreciseStageKind::Fragment, words: words.clone(), module: Arc::new(module), bindings }))
            })()
            .map_err(|e| e.to_string()),
            (w, _) => w,
        };
        let hitch_span = d2r_assets::hitch::span("fur bind: weighted shader modules");
        let wmods = wstages.as_ref().map_err(|e| e.clone()).and_then(|(v, f)| ps::create_pair(owner, v, f).map_err(|e| e.to_string()));
        drop(hitch_span);
        let wobj = wmods.as_ref().ok().map(|m| m.layout.create(device, "hair weighted 0x2"));
        let formats = [wgpu::VertexFormat::Snorm16x4, wgpu::VertexFormat::Unorm8x4, wgpu::VertexFormat::Uint8x4, wgpu::VertexFormat::Snorm8x4, wgpu::VertexFormat::Snorm8x4, wgpu::VertexFormat::Float16x2];
        let attrs: Vec<wgpu::VertexAttribute> =
            RAW28.iter().zip(formats).enumerate().map(|(i, ((off, ..), format))| wgpu::VertexAttribute { format, offset: *off as u64, shader_location: i as u32 }).collect();
        let primitive = wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Ccw, cull_mode: None, ..Default::default() };
        let silent = crate::formats::opaque_formats().map(|format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::empty() }));
        let written = crate::formats::opaque_formats().map(|format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL }));
        let depth_format = crate::scene_marks::scene_depth_format(device);
        let create = |label: &str, mods: &ps::PrecisePipelineModules, layout: &wgpu::PipelineLayout, targets: &[Option<wgpu::ColorTargetState>], write: bool, compare: wgpu::CompareFunction| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &mods.vertex.module,
                    entry_point: Some(&mods.vertex.entry),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 28, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
                },
                primitive,
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(write),
                    depth_compare: Some(compare),
                    stencil: if write { crate::scene_marks::marks_units(depth_format) } else { Default::default() },
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState { module: &mods.fragment.module, entry_point: Some(&mods.fragment.entry), compilation_options: Default::default(), targets }),
                multiview_mask: None,
                cache: None,
            })
        };
        need(crate::map_terrain::HOST_DEPTH == crate::map_terrain::DepthConvention::Reversed, "reversed host depth (original convention)")?;
        let hitch_span = d2r_assets::hitch::span("fur bind: render pipelines");
        let depth = create("hair prepass 0x4 (vs_models_shadows_v-4 + ps_hair_velocity_p-0, GREATER, velocity discarded)", &dmods, &dobj.pipeline_layout, &silent, true, wgpu::CompareFunction::Greater);
        let opaque = create("hair opaque 0x1 (vs_models_v-4 + ps_hair_p-6, EQUAL)", &omods, &oobj.pipeline_layout, &written, false, wgpu::CompareFunction::Equal);
        let wtargets = crate::map_hair_weighted::weighted_targets();
        let weighted_pipeline = match (&wmods, &wobj) {
            (Ok(m), Some(o)) => Some(create("hair weighted 0x2 (vs_models_v-4 + ps_hair_p-7, GREATER, write off)", m, &o.pipeline_layout, &wtargets, false, wgpu::CompareFunction::Greater)),
            _ => None,
        };
        drop(hitch_span);
        let wfs_bindings: Vec<ps::ReceiptBinding> = wstages.as_ref().map(|(_, f)| f.bindings().to_vec()).unwrap_or_default();
        let wvs_bindings: Vec<ps::ReceiptBinding> = wstages.as_ref().map(|(v, _)| v.bindings().to_vec()).unwrap_or_default();
        let hitch_span = d2r_assets::hitch::span("fur bind: validation scope");
        let popped = crate::map_terrain::pollster_block(scope.pop());
        drop(hitch_span);
        if let Some(e) = popped {
            return Err(bad(format!("hair pipeline/bind validation: {e}")));
        }
        let pipelines_receipt = json!({"depth": {"vertex": dmods.vertex.summary(), "fragment": dmods.fragment.summary(), "state": "0x4: GREATER, write on, cull none, FrontCCW; colour write mask 0 on HDR/normal (velocity discarded: no velocity target in viewer)"},
            "opaque": {"vertex": omods.vertex.summary(), "fragment": omods.fragment.summary(), "state": "0x1: EQUAL, write off, cull none, FrontCCW; o0 -> HDR, o1 -> normal target"}});
        let weighted_fragment = wmods.as_ref().map(|m| m.fragment.summary()).ok();
        let weighted_err = if weighted_pipeline.is_some() { String::new() } else { wmods.err().unwrap_or_else(|| "pipeline not created".into()) };
        let sites = |s: &ps::StagePayload| compare_sites(s.module()).as_object().map_or(0, |m| m.len());
        Ok(Self {
            compare_sites: sites(&dfs) + sites(&ofs) + wstages.as_ref().map_or(0, |(_, f)| sites(f)),
            dvs: dvs.bindings().to_vec(),
            dfs: dfs.bindings().to_vec(),
            ovs: ovs.bindings().to_vec(),
            ofs: ofs.bindings().to_vec(),
            wvs_bindings,
            wfs_bindings,
            dobj,
            oobj,
            wobj,
            depth,
            opaque,
            weighted_pipeline,
            weighted_err,
            pipelines_receipt,
            weighted_fragment,
        })
    }

    fn fragment_bindings(&self) -> impl Iterator<Item = &crate::precise_stage::ReceiptBinding> {
        self.dfs.iter().chain(&self.ofs).chain(&self.wfs_bindings)
    }
}
#[cfg(feature = "map-shadow")]
impl HairShared {
    pub fn volume_bytes(&self) -> u64 {
        self._volumes.iter().map(|(_, t)| crate::gpumem::texture_bytes(t)).sum()
    }

    pub fn new(owner: &crate::precise_stage::PreciseOwner, root: &Path, programs: &ActorHairPrograms, meshes: &[HairMesh], reflectance: &[(String, Arc<[u8]>, &'static str)]) -> Result<Self> {
        Self::build(owner, root, programs, HairMeshInputs::Fixed(meshes), reflectance)
    }

    pub(crate) fn build(owner: &crate::precise_stage::PreciseOwner, root: &Path, programs: &ActorHairPrograms, inputs: HairMeshInputs<'_>, reflectance: &[(String, Arc<[u8]>, &'static str)]) -> Result<Self> {
        let (meshes, geometry) = inputs.split();
        use crate::precise_stage as ps;
        let t0 = std::time::Instant::now();
        let device = owner.device();
        let queue = owner.queue();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let hitch_span = d2r_assets::hitch::span("fur bind: original sampler table");
        let table = crate::map_environment::original_sampler_table(root)?;
        drop(hitch_span);
        let stages = stages_of(owner, programs)?;

        let mut samplers = vec![];
        let mut sampler_facts = vec![];
        let mut sampler_of = std::collections::BTreeMap::new();
        for b in stages.fragment_bindings() {
            if let ps::BindingKind::Sampler { comparison } = b.kind {
                let reg = (b.binding - 128) as usize;
                if sampler_of.contains_key(&reg) {
                    continue;
                }
                let s = table.get(reg).ok_or_else(|| bad(format!("sampler s{reg} outside the original table")))?;
                let original_compare = s.filter & 0x80 != 0;
                if original_compare && !comparison {
                    need(stages.compare_sites == 0, &format!("s{reg}: original comparison sampler declared plain while a depth-compare site exists"))?;
                }
                need(!comparison || original_compare, &format!("s{reg}: the stage compares but the original entry is not a comparison sampler"))?;
                let (sampler, mut fact) = table_sampler(device, s, comparison)?;
                if original_compare && !comparison {
                    fact["status"] = json!("original comparison sampler; the prepared PS has 0 depth-compare sites (t33/t39/t40 null-projected), so it is bound plain with the original filter/address/border; compare function not exercised");
                }
                sampler_of.insert(reg, samplers.len());
                samplers.push(sampler);
                sampler_facts.push(fact);
            }
        }

        // Reflectance volumes (t13), one per path, from the original mip compute.
        let s5 = &table[5];
        let (s5_sampler, _) = table_sampler(device, s5, false)?;
        let hitch_span = d2r_assets::hitch::span("fur bind: reflectance volumes");
        let mut volumes: Vec<(String, wgpu::Texture)> = vec![];
        let mut volume_facts = vec![];
        let first_material = |path: &str| meshes.iter().flat_map(|m| m.groups.iter()).find(|g| g.material.reflectance == path).map(|g| g.material.packed96);
        for (path, dds, from) in reflectance {
            let packed = first_material(path).ok_or_else(|| bad("reflectance without a material"))?;
            let tex = reflectance_volume(device, queue, programs, &s5_sampler, &packed, reflectance_mip0(dds)?)?;
            // the shared DDS digest once while it lives (not per bind).
            volume_facts.push(json!({"path": path, "dds_sha256": d2r_shader_iridia::shader_payload::source_cache::sha256_shared(dds), "from": from, "mips": VOLUME_MIPS, "material_packed96_sha256": d2r_shader_iridia::sha256(&packed)}));
            volumes.push((path.clone(), tex));
        }
        drop(hitch_span);
        let volume_views: Vec<(String, wgpu::TextureView)> = volumes.iter().map(|(p, t)| (p.clone(), t.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D3), ..Default::default() }))).collect();

        // Sealed null-SRV slots (actor177 capability fixtures): a 1x1 zero image of the
        // declared kind, as D3D12 null SRV reads return 0 (foliage shared zero SRV rule).
        let fixture_bindings: Vec<u32> = std::iter::once(&programs.null_fixtures["null_srv_fixture"])
            .chain(programs.null_fixtures["additional"].as_array().into_iter().flatten())
            .map(|f| f["binding"].as_u64().map(|b| b as u32).ok_or_else(|| bad("null fixture binding")))
            .collect::<Result<_>>()?;
        let mut zero: Vec<((ps::TexDim, bool), wgpu::Texture, wgpu::TextureView)> = vec![];
        for r in stages.fragment_bindings() {
            let ps::BindingKind::Texture { dim, sample, multisampled } = r.kind else { continue };
            if !fixture_bindings.contains(&r.binding) {
                continue;
            }
            need(!multisampled && matches!(sample, ps::SampleKind::Depth | ps::SampleKind::Float { .. }), "null fixture image kind")?;
            let key = (dim, sample == ps::SampleKind::Depth);
            if zero.iter().any(|(k, ..)| *k == key) {
                continue;
            }
            let (tdim, layers, vdim) = match dim {
                ps::TexDim::D2 => (wgpu::TextureDimension::D2, 1, wgpu::TextureViewDimension::D2),
                ps::TexDim::D2Array => (wgpu::TextureDimension::D2, 1, wgpu::TextureViewDimension::D2Array),
                ps::TexDim::Cube => (wgpu::TextureDimension::D2, 6, wgpu::TextureViewDimension::Cube),
                ps::TexDim::D3 => (wgpu::TextureDimension::D3, 1, wgpu::TextureViewDimension::D3),
                d => return Err(bad(format!("null fixture dimension {d:?}"))),
            };
            need(!(key.1 && tdim == wgpu::TextureDimension::D3), "3D depth null fixture")?;
            let format = if key.1 { wgpu::TextureFormat::Depth32Float } else { wgpu::TextureFormat::Rgba16Float };
            let usage = wgpu::TextureUsages::TEXTURE_BINDING | if key.1 { wgpu::TextureUsages::RENDER_ATTACHMENT } else { wgpu::TextureUsages::COPY_DST };
            let t = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("1121 hair null-SRV zero image"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: layers },
                mip_level_count: 1,
                sample_count: 1,
                dimension: tdim,
                format,
                usage,
                texture_binding_view_dimension: None,
                view_formats: &[],
            });
            if !key.1 {
                queue.write_texture(t.as_image_copy(), &vec![0u8; 8 * layers as usize], wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(8), rows_per_image: Some(1) }, wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: layers });
            }
            let v = t.create_view(&wgpu::TextureViewDescriptor { label: Some("1121 hair null-SRV zero view"), dimension: Some(vdim), ..Default::default() });
            zero.push((key, t, v));
        }
        use wgpu::util::DeviceExt;
        let draw_word = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hair draw base 0"),
            contents: &d2r_shader::draw::uniform_bytes(0),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let shared_meshes: Vec<SharedHairMesh> = if !geometry.is_empty() && geometry.iter().all(|m| !m.raw28.is_empty() && !m.indices.is_empty()) {
            geometry
                .iter()
                .map(|m| {
                    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("hair raw28"),
                        contents: &m.raw28,
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                    let ib_bytes: Vec<u8> = m.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
                    let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("hair u32 indices"),
                        contents: &ib_bytes,
                        usage: wgpu::BufferUsages::INDEX,
                    });
                    let materials = m
                        .groups
                        .iter()
                        .map(|g| {
                            let mut cb = [0u8; 1536];
                            cb[..96].copy_from_slice(&g.material.packed96);
                            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("hair PS CB4 (StandardHair packed96)"),
                                contents: &cb,
                                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                            })
                        })
                        .collect();
                    SharedHairMesh { vb, ib, materials }
                })
                .collect()
        } else {
            Vec::new()
        };
        let hitch_span = d2r_assets::hitch::span("fur bind: validation scope");
        let popped = crate::map_terrain::pollster_block(scope.pop());
        drop(hitch_span);
        if let Some(e) = popped {
            return Err(bad(format!("hair pipeline/bind validation: {e}")));
        }
        Ok(Self {
            stages,
            samplers,
            sampler_facts,
            sampler_of,
            _volumes: volumes,
            volume_views,
            volume_facts,
            fixture_bindings,
            zero,
            draw_word,
            shared_meshes,
            create_ms: t0.elapsed().as_secs_f64() * 1e3,
        })
    }
}

/// GPU side of the player's opaque hair (one actor, shared immutable hair textures).
#[cfg(feature = "map-shadow")]
/// One donor's fur bank root buffers r3/r14/r15/r17/r24 (`HAIR_ROOTS[1..]`), bound by
/// the fur of every unit of that donor ([`HairGpu::bind_donor`]): those units stage the same bytes there (the
/// donor's shared frame bank, `shared_bank`), so they are written once per stage here.
pub struct FurRoots {
    pub id: u64,
    bufs: Vec<wgpu::Buffer>,
    written: Vec<Vec<u8>>,
    staged: Option<Arc<Vec<u8>>>,
}
impl FurRoots {
    /// The buffers with `bank`'s roots (any whole28 bank of the donor).
    pub fn new(device: &wgpu::Device, bank: &[u8]) -> Result<Self> {
        use wgpu::util::DeviceExt;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        need(bank.len() == crate::map_terrain::BANK_BYTES, "whole28 bank")?;
        let bufs = HAIR_ROOTS[1..].iter().map(|(n, r)| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(*n), contents: &bank[r * 1536..(r + 1) * 1536], usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST })).collect();
        Ok(Self { id: NEXT.fetch_add(1, Ordering::Relaxed), bufs, written: vec![vec![]; HAIR_ROOTS.len() - 1], staged: None })
    }
    /// Write `bank`'s roots unless this bank (the same shared bank, by identity) was staged already; each buffer
    /// through `write_changed` (crowd cut 3). Returns the writes.
    pub fn stage(&mut self, queue: &mut dyn crate::upload::Write, bank: &Arc<Vec<u8>>) -> Result<usize> {
        need(bank.len() == crate::map_terrain::BANK_BYTES, "whole28 bank")?;
        if self.staged.as_ref().is_some_and(|s| Arc::ptr_eq(s, bank)) {
            return Ok(0);
        }
        let track = crate::shared_bank::fur_unchanged_on();
        let mut n = 0;
        for (((_, r), buf), last) in HAIR_ROOTS[1..].iter().zip(&self.bufs).zip(self.written.iter_mut()) {
            n += crate::shared_bank::write_changed(queue, buf, last, &bank[r * 1536..(r + 1) * 1536], track) as usize;
        }
        self.staged = Some(bank.clone());
        Ok(n)
    }
}
pub struct HairGpu {
    #[cfg(feature = "map-particles")]
    ghost: Option<ghost::HairPasses>,
    depth: wgpu::RenderPipeline,
    opaque: wgpu::RenderPipeline,
    /// Pass 0x2 pipeline + its PS group layout; Err = withheld reason.
    weighted: std::result::Result<(wgpu::RenderPipeline, wgpu::BindGroupLayout), String>,
    /// PS7 groups (built at the first encode with the host t42) and targets.
    weighted_groups: Vec<Vec<wgpu::BindGroup>>,
    #[cfg(feature = "map-particles")]
    weighted_targets: Option<crate::map_hair_weighted::WeightedTargets>,
    weighted_reported: bool,
    pub weighted_draws: usize,
    meshes: Vec<HairMeshGpu>,
    roots: Vec<wgpu::Buffer>,
    ps6: wgpu::Buffer,
    _static: Vec<wgpu::Buffer>,
    /// The shared pipelines, samplers, reflectance volumes and zero images (kept alive).
    _shared: Arc<HairShared>,
    previous: Option<crate::palette_ahead::Skin>,
    /// The rows of each mesh's palette buffer (`meshes` order).
    palette_plans: Arc<Vec<crate::palette_pack::BufferPlan>>,
    root16: Vec<u8>,
    /// The bytes last written to the 6 root buffers, ps6 and ps2 (empty = unknown).
    written: [Vec<u8>; 8],
    /// `roots[1..]` are the buffers of this donor root set ([`FurRoots::id`]).
    donor_roots: Option<u64>,
    /// The palettes hold palette(previous, previous).
    palette_held: bool,
    /// The words `last_reads` was built from (rebuilt only when they change).
    reads: Option<NullWords>,
    pub receipt: Value,
    pub last_reads: Value,
}
#[cfg(feature = "map-shadow")]
impl HairGpu {
    /// `views`: the actor's uploaded original textures (hair maps included);
    /// `reflectance`: (path, original DDS bytes) per distinct reflectance basename;
    /// `lights`: the host light grid buffers bound at t4/t5/t8; `first_bank`: the
    /// setter's first bank (steady root16).
    #[allow(clippy::too_many_arguments)]
    pub fn bind(
        owner: &crate::precise_stage::PreciseOwner,
        root: &Path,
        programs: &ActorHairPrograms,
        meshes: &[HairMesh],
        views: &[(String, wgpu::TextureView)],
        reflectance: &[(String, Arc<[u8]>, &'static str)],
        lights: &[wgpu::Buffer; 3],
        first_bank: &[u8],
    ) -> Result<Self> {
        // The former single bind = the shared part + the per-unit part (same calls, same objects).
        need(first_bank.len() == crate::map_terrain::BANK_BYTES, "whole28 bank")?;
        let shared = Arc::new(HairShared::new(owner, root, programs, meshes, reflectance)?);
        Self::bind_shared(owner, programs, &shared, meshes, views, lights, first_bank)
    }
    /// The per-unit part of a hair bind (the unit's buffers and bind groups) over a
    /// [`HairShared`] created from the same `programs` and `meshes`.
    pub fn bind_shared(
        owner: &crate::precise_stage::PreciseOwner,
        programs: &ActorHairPrograms,
        shared: &Arc<HairShared>,
        meshes: &[HairMesh],
        views: &[(String, wgpu::TextureView)],
        lights: &[wgpu::Buffer; 3],
        first_bank: &[u8],
    ) -> Result<Self> {
        Self::bind_donor(owner, programs, shared, meshes, views, lights, first_bank, None)
    }
    /// [`Self::bind_shared`] with the bank roots r3/r14/r15/r17/r24 bound at the
    /// donor's root set `donor` (the same bind slots; root 0, ps2, ps6 and the palettes stay the unit's own).
    #[allow(clippy::too_many_arguments)]
    pub fn bind_donor(
        owner: &crate::precise_stage::PreciseOwner,
        programs: &ActorHairPrograms,
        shared: &Arc<HairShared>,
        meshes: &[HairMesh],
        views: &[(String, wgpu::TextureView)],
        lights: &[wgpu::Buffer; 3],
        first_bank: &[u8],
        donor: Option<&FurRoots>,
    ) -> Result<Self> {
        use crate::precise_stage as ps;
        use wgpu::util::DeviceExt;
        let device = owner.device();
        need(first_bank.len() == crate::map_terrain::BANK_BYTES, "whole28 bank")?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let sh = &**shared;
        let st = &*sh.stages;
        let (dvs, dfs, ovs, ofs) = (&st.dvs[..], &st.dfs[..], &st.ovs[..], &st.ofs[..]);
        let (dobj, oobj, wobj) = (&st.dobj, &st.oobj, &st.wobj);
        let (wvs_bindings, wfs_bindings) = (&st.wvs_bindings, &st.wfs_bindings);
        let weighted_pipeline = &st.weighted_pipeline;
        let (samplers, sampler_of, fixture_bindings, volume_views) = (&sh.samplers, &sh.sampler_of, &sh.fixture_bindings, &sh.volume_views);

        // Static CBs.
        let uniform = |label: &str, bytes: &[u8]| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: bytes, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        let roots: Vec<wgpu::Buffer> = match donor {
            // The unit's own root 0, the donor's other roots.
            Some(d) => std::iter::once(uniform(HAIR_ROOTS[0].0, &first_bank[..1536])).chain(d.bufs.iter().cloned()).collect(),
            None => HAIR_ROOTS.iter().map(|(n, r)| uniform(n, &first_bank[r * 1536..(r + 1) * 1536])).collect(),
        };
        let donor_rows = colourisation_rows(&first_bank[16 * 1536..17 * 1536]);
        let root16 = hair_root16(&first_bank[16 * 1536..17 * 1536]);
        let ps2 = uniform("hair PS CB2 (steady root16, colourisation identity rows 0..17)", &root16);
        let ps6 = uniform("hair PS CB6 (donor source root 20)", &[0u8; 1536]);
        let draw_word = &sh.draw_word;
        let shared_ready = sh.shared_meshes.len() == meshes.len()
            && sh.shared_meshes.iter().zip(meshes).all(|(sm, m)| sm.materials.len() == m.groups.len());

        let zero_view = |k: ps::BindingKind| -> Option<&wgpu::TextureView> {
            let ps::BindingKind::Texture { dim, sample, .. } = k else { return None };
            sh.zero.iter().find(|(key, ..)| *key == (dim, sample == ps::SampleKind::Depth)).map(|(_, _, v)| v)
        };
        let view = |path: &str| -> Result<&wgpu::TextureView> { views.iter().find(|(p, _)| p == path).map(|(_, v)| v).ok_or_else(|| bad(format!("uploaded {path}"))) };
        let mut gpu_meshes = vec![];
        let mut materials = vec![];
        let mut bound = vec![];
        for (mi, m) in meshes.iter().enumerate() {
            let (vb, ib) = if shared_ready {
                (sh.shared_meshes[mi].vb.clone(), sh.shared_meshes[mi].ib.clone())
            } else {
                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("hair raw28"), contents: &m.raw28, usage: wgpu::BufferUsages::VERTEX });
                let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("hair u32 indices"), contents: &m.indices.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>(), usage: wgpu::BufferUsages::INDEX });
                (vb, ib)
            };
            let palette = uniform("hair CB2 palette", &vec![0u8; PALETTE_BYTES]);
            let vs_group = |layout: &wgpu::BindGroupLayout, bindings: &[ps::ReceiptBinding]| -> Result<wgpu::BindGroup> {
                let mut e = vec![];
                for r in bindings {
                    need(r.group == 0, "VS bindings in group 0")?;
                    let resource = match r.binding {
                        0 => roots[0].as_entire_binding(),
                        2 => palette.as_entire_binding(),
                        3 => roots[1].as_entire_binding(),
                        127 => draw_word.as_entire_binding(),
                        b => return Err(bad(format!("unbound hair VS binding {b}"))),
                    };
                    e.push(wgpu::BindGroupEntry { binding: r.binding, resource });
                }
                Ok(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("hair VS"), layout, entries: &e }))
            };
            let vs_depth = vs_group(&dobj.bind_group_layouts[0], dvs)?;
            let vs_opaque = vs_group(&oobj.bind_group_layouts[0], ovs)?;
            let vs_weighted = match (wobj, weighted_pipeline.is_some()) {
                (Some(o), true) => Some(vs_group(&o.bind_group_layouts[0], wvs_bindings)?),
                _ => None,
            };
            let mut draws = vec![];
            for (gi, g) in m.groups.iter().enumerate() {
                let owned_material = if shared_ready {
                    None
                } else {
                    let mut cb = [0u8; 1536];
                    cb[..96].copy_from_slice(&g.material.packed96);
                    Some(uniform("hair PS CB4 (StandardHair packed96)", &cb))
                };
                let material = if shared_ready {
                    &sh.shared_meshes[mi].materials[gi]
                } else {
                    owned_material.as_ref().expect("fallback material")
                };
                let volume = volume_views.iter().find(|(p, _)| *p == g.material.reflectance).map(|(_, v)| v).ok_or_else(|| bad("reflectance volume"))?;
                // Owned entries, so the PS7 group can be built once the host's t42 exists.
                let ps_entries = |bindings: &[ps::ReceiptBinding]| -> Result<Vec<(u32, Res)>> {
                    let mut e = vec![];
                    for r in bindings {
                        need(r.group == 1, "PS bindings in group 1")?;
                        let resource = match (r.binding, r.kind) {
                            (0, _) => Res::Buffer(roots[2].clone()),
                            (1, _) => Res::Buffer(roots[3].clone()),
                            (2, _) => Res::Buffer(ps2.clone()),
                            (3, _) => Res::Buffer(roots[4].clone()),
                            (4, _) => Res::Buffer(material.clone()),
                            (6, _) => Res::Buffer(ps6.clone()),
                            (10, _) => Res::Buffer(roots[5].clone()),
                            (36, _) => Res::Buffer(lights[0].clone()),
                            (37, _) => Res::Buffer(lights[1].clone()),
                            (40, _) => Res::Buffer(lights[2].clone()),
                            (45, _) => Res::View(volume.clone()),
                            (b @ (42 | 43 | 44 | 46), _) => {
                                let name = HAIR_MAPS.iter().find(|(s, _)| *s == b - 32).map(|(_, n)| *n).ok_or_else(|| bad("hair map slot"))?;
                                let path = g.maps.get(name).ok_or_else(|| bad(format!("group map {name}")))?;
                                Res::View(view(path)?.clone())
                            }
                            // PS7 t42: the host ASSAO factor target, supplied at encode time.
                            (AO_BINDING, ps::BindingKind::Texture { .. }) => Res::Ao,
                            (b, ps::BindingKind::Sampler { .. }) => Res::Sampler(samplers[*sampler_of.get(&((b - 128) as usize)).ok_or_else(|| bad("sampler"))?].clone()),
                            (b, k) if fixture_bindings.contains(&b) => Res::View(zero_view(k).ok_or_else(|| bad("null fixture view"))?.clone()),
                            (b, k) => return Err(bad(format!("unbound hair PS binding {b} {k:?} (map-domain binding unresolved)"))),
                        };
                        e.push((r.binding, resource));
                    }
                    Ok(e)
                };
                let ps_group = |layout: &wgpu::BindGroupLayout, bindings: &[ps::ReceiptBinding]| -> Result<wgpu::BindGroup> { res_group(device, layout, &ps_entries(bindings)?, None, "hair PS") };
                let ps_depth = ps_group(&dobj.bind_group_layouts[1], dfs)?;
                let ps_opaque = ps_group(&oobj.bind_group_layouts[1], ofs)?;
                let ps_weighted = if weighted_pipeline.is_some() { Some(ps_entries(wfs_bindings)?) } else { None };
                bound.push(json!({"mesh": m.name, "first": g.first_index, "count": g.index_count, "maps": g.maps, "reflectance": g.material.reflectance, "values": g.material.values}));
                draws.push(HairDraw { active: true, first: g.first_index, count: g.index_count, ps_depth, ps_opaque, ps_weighted });
                if let Some(m) = owned_material {
                    materials.push(m);
                }
            }
            gpu_meshes.push(HairMeshGpu { vb, ib, palette, bones: m.palette.clone(), vs_depth, vs_opaque, vs_weighted, draws });
        }
        let hitch_span = d2r_assets::hitch::span("fur bind: validation scope");
        let popped = crate::map_terrain::pollster_block(scope.pop());
        drop(hitch_span);
        if let Some(e) = popped {
            return Err(bad(format!("hair pipeline/bind validation: {e}")));
        }
        let list = |b: &[ps::ReceiptBinding]| -> Vec<Value> { b.iter().map(|r| json!({"group": r.group, "binding": r.binding, "kind": format!("{:?}", r.kind)})).collect() };
        let bound_regs: Vec<u32> = ofs.iter().filter(|r| matches!(r.kind, ps::BindingKind::Texture { .. })).map(|r| r.binding - 32).collect();
        let nulls: Vec<Value> = NULL_GLOBALS
            .iter()
            .map(|(t, why)| {
                let reg: u32 = t[1..].parse().unwrap();
                json!({"image": t, "declared": bound_regs.contains(&reg), "bound_as": if fixture_bindings.contains(&(reg + 32)) { "1x1 zero image (sealed null-SRV fixture; reads return 0)" } else { "not a fixture" }, "status": "map-domain binding unresolved (null-projected by the sealed actor177 capability)", "read_when": why})
            })
            .collect();
        let mut static_buffers = vec![ps2];
        static_buffers.extend(materials);
        let receipt = json!({
            "programs": programs.receipt,
            "pipelines": st.pipelines_receipt,
            "bindings": {"depth_vs": list(dvs), "depth_ps": list(dfs), "opaque_vs": list(ovs), "opaque_ps": list(ofs)},
            "samplers": sh.sampler_facts,
            "reflectance": sh.volume_facts,
            "reflectance_cache": "one volume per reflectance path, first material in mesh order (original cache order unresolved); compute SRV = one source mip per dispatch (compute native verification)",
            "null_globals": nulls,
            "cb": {"VS CB0": "bank root 0", "VS CB3": "bank root 3", "VS CB2": "palette of pose_original skin (current; previous at entry 256)", "PS CB0/1/3/10": "bank roots 14/15/17/24",
                "PS CB2": format!("steady root16 of the first bank with rows 0..17 = colourisation identity (nan, as the skin draw: {}); the bank rows replaced: {donor_rows:?}", crate::map_skin::COLOURISATION_LABEL), "PS CB4": "StandardHair packed96", "PS CB6": "donor source bank root 20 (as the Standard actor path)", "t4/t5/t8": "host light grid buffers"},
            "draws": bound,
            "weighted": match (weighted_pipeline, wobj) {
                (Some(_), Some(_)) => json!({"pass": "0x2: vs_models_v-4 + ps_hair_p-7, GREATER, write off, cull none; RT0 ONE+ONE, RT1 colour ZERO+SRC_COLOR alpha ZERO+INV_SRC_ALPHA (hair pass-state proof)",
                    "fragment": st.weighted_fragment, "bindings": list(wfs_bindings),
                    "t42": "host ASSAO factor target (map_assao925 ao_view), s1", "resolve": "original vs/ps_transparent_resolve-0 translated from the installed game, own accumulation/reveal targets",
                    "host_policy": "own OIT targets and resolve right after the weighted hair draws, after ASSAO and before particles (original OIT target sharing and frame position UNRESOLVED)"}),
                _ => json!({"withheld": st.weighted_err}),
            },
            "withheld": if weighted_pipeline.is_some() { json!([]) } else { json!(["PS7 weighted hair (pass 0x2) and the transparent resolve"]) },
        });
        let weighted = match (weighted_pipeline, wobj) {
            (Some(p), Some(o)) => Ok((p.clone(), o.bind_group_layouts[1].clone())),
            _ => Err(st.weighted_err.clone()),
        };
        Ok(Self {
            #[cfg(feature = "map-particles")]
            ghost: None,
            depth: st.depth.clone(),
            opaque: st.opaque.clone(),
            weighted,
            weighted_groups: vec![],
            #[cfg(feature = "map-particles")]
            weighted_targets: None,
            weighted_reported: false,
            weighted_draws: 0,
            palette_plans: Arc::new(gpu_meshes.iter().map(|m| crate::palette_pack::BufferPlan::single(&m.bones)).collect()),
            meshes: gpu_meshes,
            roots,
            ps6,
            _static: static_buffers,
            _shared: shared.clone(),
            previous: None,
            root16,
            written: Default::default(),
            donor_roots: donor.map(|d| d.id),
            palette_held: false,
            reads: None,
            receipt,
            last_reads: Value::Null,
        })
    }
    /// This frame's bank roots, donor root 20 and palettes (pose skin matrices).
    pub fn stage(&mut self, queue: &wgpu::Queue, bank: &[u8], source_bank: &[u8], skin: &[[f32; 16]]) -> Result<()> {
        self.stage_via(&mut crate::upload::Queued(queue), bank, source_bank, skin)
    }
    /// Stage the original variant channels already packed in the actor's bank.
    pub fn stage_variant(&mut self, queue: &wgpu::Queue, bank: &[u8], source_bank: &[u8], skin: &[[f32; 16]]) -> Result<()> {
        self.stage_bank(&mut crate::upload::Queued(queue), bank, None, source_bank, Some(Pose { skin, shared: None }), false, true)
    }
    /// `stage` into any write sink (the monster stage's belt).
    pub fn stage_via(&mut self, queue: &mut dyn crate::upload::Write, bank: &[u8], source_bank: &[u8], skin: &[[f32; 16]]) -> Result<()> {
        self.stage_via_root0(queue, bank, None, source_bank, skin)
    }
    /// [`Self::stage_via`] with root 0 taken from `root0` (the unit's
    /// own root 0) and the other roots from `bank` (the donor's shared frame bank); the same bytes per root.
    pub fn stage_via_root0(&mut self, queue: &mut dyn crate::upload::Write, bank: &[u8], root0: Option<&[u8]>, source_bank: &[u8], skin: &[[f32; 16]]) -> Result<()> {
        self.stage_bank(queue, bank, root0, source_bank, Some(Pose { skin, shared: None }), false, false)
    }
    /// The donor root set this fur is bound to (None = its own root buffers).
    pub fn donor_roots_id(&self) -> Option<u64> {
        self.donor_roots
    }
    /// [`Self::stage_via_root0`]; `donor_staged` = the donor's root set holds this
    /// stage's `bank` roots ([`FurRoots::stage`]), so only root 0 of the bank roots is written here. A fur bound
    /// to a donor root set takes only that donor's shared bank (`root0` given). `ahead`: the palettes of `skin` when
    /// a worker packed them.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_donor(&mut self, up: &mut crate::upload::Writer<'_>, bank: &[u8], root0: Option<&[u8]>, source_bank: &[u8], skin: &crate::palette_ahead::Skin, ahead: Option<&crate::palette_ahead::Packed>, donor_staged: bool) -> Result<()> {
        let copied = ahead.is_some_and(|p| p.copy(up, crate::palette_ahead::Set::Fur, &self.palette_plans, self.previous.as_ref(), |i| &self.meshes[i].palette));
        if copied {
            self.previous = Some(skin.clone());
            self.palette_held = false;
        }
        self.stage_bank(up, bank, root0, source_bank, (!copied).then_some(Pose { skin, shared: Some(skin) }), donor_staged, false)
    }
    /// Adds the fur palettes to `plan` ([`crate::palette_ahead`]).
    pub fn plan_palettes(&self, plan: &mut crate::palette_ahead::Plan) {
        if let (true, Some(previous)) = (crate::shared_bank::fur_rows_on(), &self.previous) {
            plan.add(crate::palette_ahead::Set::Fur, &self.palette_plans, Some(previous));
        }
    }

    fn stage_bank(&mut self, queue: &mut dyn crate::upload::Write, bank: &[u8], root0: Option<&[u8]>, source_bank: &[u8], pose: Option<Pose<'_>>, donor_staged: bool, source_palette: bool) -> Result<()> {
        need(bank.len() == crate::map_terrain::BANK_BYTES && source_bank.len() == crate::map_terrain::BANK_BYTES && root0.is_none_or(|r| r.len() == 1536), "whole28 banks")?;
        need(self.donor_roots.is_none() || root0.is_some(), "a fur bound to a donor root set staged with its donor's shared bank")?;
        let donor_staged = donor_staged && self.donor_roots.is_some();
        // A constant buffer whose bytes equal the bytes last written to it is not written
        // again (it holds them); D2R_FUR_UNCHANGED=0 writes every stage.
        let track = crate::shared_bank::fur_unchanged_on();
        let [w0, w1, w2, w3, w4, w5, w6, _] = &mut self.written;
        let mut written = [w0, w1, w2, w3, w4, w5];
        for (((_, r), buf), last) in HAIR_ROOTS.iter().zip(&self.roots).zip(written.iter_mut()).take(if donor_staged { 1 } else { HAIR_ROOTS.len() }) {
            let bytes = match (r, root0) {
                (0, Some(r0)) => r0,
                _ => &bank[r * 1536..(r + 1) * 1536],
            };
            crate::shared_bank::write_changed(queue, buf, last, bytes, track);
        }
        crate::shared_bank::write_changed(queue, &self.ps6, w6, &source_bank[20 * 1536..21 * 1536], track);
        // Used palette rows only, the null-read report rebuilt only when its words change,
        // the previous-pose allocation reused; D2R_FUR_ROWS=0 off.
        let use_palette_rows = crate::shared_bank::fur_rows_on();
        if let Some(pose) = pose {
            self.write_palettes(queue, pose, use_palette_rows)?;
        }
        // PS CB2 follows the frame bank (player rows 18..20 may change with the profile).
        let root16 = &bank[16 * 1536..17 * 1536];
        self.root16 = hair_root16(root16);
        if source_palette {
            let n = TRANSFORMS_BYTES;
            self.root16[..n].copy_from_slice(&root16[..n]);
        }
        crate::shared_bank::write_changed(queue, &self._static[0], &mut self.written[7], &self.root16, track); // _static[0] = ps2; hitch HOOK (crowd cut 3)
        if use_palette_rows {
            // The report is rebuilt only when its words change (same Value as null_reads).
            let w = NullWords::read(bank, &self.root16);
            if !self.reads.is_some_and(|r| r.same(&w)) {
                self.last_reads = w.report();
                self.reads = Some(w);
            }
        } else {
            self.reads = None;
            self.last_reads = null_reads(bank, &self.root16);
        }
        Ok(())
    }
    /// The palettes of `pose` and of the pose before it.
    fn write_palettes(&mut self, queue: &mut dyn crate::upload::Write, Pose { skin, shared }: Pose<'_>, use_palette_rows: bool) -> Result<()> {
        let mut previous = self.previous.take().unwrap_or_else(|| Arc::new(skin.to_vec()));
        // An unchanged pose (a corpse) keeps the palettes it holds; D2R_FUR_STILL=0 off.
        if crate::shared_bank::palette_write(&previous, skin, &mut self.palette_held, crate::shared_bank::fur_still_on()) {
            let mut rows = Vec::new();
            for m in &self.meshes {
                if use_palette_rows {
                    if m.bones.is_empty() {
                        continue; // nothing used: the buffer keeps its creation zeros
                    }
                    palette_rows(skin, &m.bones, &mut rows)?;
                    queue.write(&m.palette, 0, &rows);
                    palette_rows(&previous, &m.bones, &mut rows)?;
                    queue.write(&m.palette, (PREVIOUS_ENTRY * 48) as u64, &rows);
                } else if crate::map_actor_shadow::shadow_record_fast_on() {
                    let mut buf = [0u8; PALETTE_BYTES];
                    palette_bytes_into(skin, &m.bones, &previous, &mut buf)?;
                    queue.write(&m.palette, 0, &buf);
                } else {
                    queue.write(&m.palette, 0, &palette_bytes(skin, &m.bones, &previous)?);
                }
            }
        }
        if let Some(shared) = shared {
            previous = shared.clone();
        } else {
            let held = Arc::make_mut(&mut previous);
            held.clear();
            held.extend_from_slice(skin);
        }
        self.previous = Some(previous);
        Ok(())
    }
    /// The weighted hair pass 0x2 and its resolve into `hdr`, after the host ASSAO
    /// (`ao` = its factor target, PS7 t42) with the scene depth read-only. Prints one
    /// `906 player hair weighted ...` line the first time (drawn or WITHHELD). Returns draws.
    /// `D2R_HAIR_WEIGHTED=0` skips the pass (labelled before/after diagnostic).
    #[cfg(feature = "map-particles")]
    pub fn encode_weighted(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture, hdr_view: &wgpu::TextureView, depth: &wgpu::TextureView, ao: Option<&wgpu::TextureView>) -> Result<usize> {
        let report = |done: &mut bool, line: String| {
            if !*done {
                println!("{line}");
                *done = true;
            }
        };
        if std::env::var("D2R_HAIR_WEIGHTED").as_deref() == Ok("0") {
            report(&mut self.weighted_reported, "906 player hair weighted OFF (D2R_HAIR_WEIGHTED=0, diagnostic)".into());
            return Ok(0);
        }
        // For weighted hair rendering,
        // the bind-group preparation and the draws are split out (prepare_weighted / record_weighted) so the
        // monster fur can draw into one shared OIT pair; the player's commands and their order are unchanged.
        if let Some(why) = self.prepare_weighted(device, ao)? {
            report(&mut self.weighted_reported, format!("906 player hair weighted WITHHELD ({why})"));
            return Ok(0);
        }
        let extent = [hdr.width(), hdr.height()];
        if self.weighted_targets.as_ref().is_none_or(|t| t.extent != extent) {
            let wgsl = match crate::map_hair_weighted::resolve_wgsl() {
                Ok(w) => w,
                Err(e) => {
                    report(&mut self.weighted_reported, format!("906 player hair weighted WITHHELD (transparent resolve: {e})"));
                    return Ok(0);
                }
            };
            self.weighted_targets = Some(crate::map_hair_weighted::WeightedTargets::new(device, queue, extent, (&wgsl.0, &wgsl.1, &wgsl.2))?);
        }
        let t = self.weighted_targets.as_ref().unwrap();
        let draws;
        let joined = crate::weighted_frame::join(encoder, &t.sum_view, &t.reveal_view, hdr);
        {
            let [sum_load, reveal_load] = joined.unwrap_or([wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), wgpu::LoadOp::Clear(wgpu::Color::WHITE)]);
            let colors = [
                Some(wgpu::RenderPassColorAttachment { view: &t.sum_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: sum_load, store: wgpu::StoreOp::Store } }),
                Some(wgpu::RenderPassColorAttachment { view: &t.reveal_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: reveal_load, store: wgpu::StoreOp::Store } }),
            ];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("1138 hair weighted 0x2"),
                color_attachments: &colors,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: depth, depth_ops: None, stencil_ops: None }),
                ..Default::default()
            });
            draws = self.record_weighted(&mut pass);
        }
        let rect = crate::rect::take_hair();
        if joined.is_some() {
            crate::weighted_frame::drawn(draws);
        } else {
            t.resolve.encode_rect(encoder, hdr, hdr_view, rect)?;
        }
        report(&mut self.weighted_reported, format!("906 player hair weighted (face): {draws} draws, pass 0x2 + original transparent resolve ({})", t.source));
        self.weighted_draws = draws;
        Ok(draws)
    }

    /// Reveal texture of the weighted pass for a preview with a separate stage image.
    #[cfg(feature = "map-particles")]
    pub fn weighted_reveal(&self) -> Option<&wgpu::TextureView> {
        (self.weighted_draws != 0).then_some(self.weighted_targets.as_ref()).flatten()
            .map(|targets| &targets.reveal_view)
    }
    /// Readies the weighted pass 0x2 of this hair (the PS7 bind
    /// groups with the ASSAO factor at t42). `Ok(Some(reason))` = withheld (no weighted pipeline, or no
    /// AO target); `Ok(None)` = [`Self::record_weighted`] draws.
    pub fn prepare_weighted(&mut self, device: &wgpu::Device, ao: Option<&wgpu::TextureView>) -> Result<Option<String>> {
        let layout = match &self.weighted {
            Ok((_, l)) => l,
            Err(e) => return Ok(Some(format!("{e}"))),
        };
        let Some(ao) = ao else {
            return Ok(Some("t42: no host ASSAO factor target (AO925=0); the original t42 binding with AO off is unresolved".into()));
        };
        if self.weighted_groups.is_empty() {
            for m in &self.meshes {
                let mut v = vec![];
                for d in &m.draws {
                    let e = d.ps_weighted.as_ref().ok_or_else(|| bad("PS7 entries"))?;
                    v.push(res_group(device, layout, e, Some(ao), "1138 hair PS7")?);
                }
                self.weighted_groups.push(v);
            }
        }
        Ok(None)
    }
    /// Select the installed group range for each animated Bestiary hair mesh before any of its passes.
    pub fn select_preview_material_sets(&mut self, meshes: &[HairMesh], clip: &str, seconds: f32, trace: bool) {
        for (gpu, mesh) in self.meshes.iter_mut().zip(meshes) {
            let Some(sets) = &mesh.sets else { continue };
            let (hash, range) = sets.active(clip, seconds);
            let mut changed = false;
            for (draw, group) in gpu.draws.iter_mut().zip(&mesh.groups) {
                let active = range.contains(&group.source_group);
                changed |= active != draw.active;
                draw.active = active;
            }
            if changed && trace {
                println!("906 bestiary hair mesh={} clip={clip} seconds={seconds:.8} material_set={hash} groups={range:?}", mesh.name);
            }
        }
    }

    /// Bestiary resident parts: after [`Self::select_preview_material_sets`], deactivate every draw
    /// of the hair meshes flagged in `hidden` (a part variant not selected this frame) and reactivate
    /// the draws of unflagged meshes without material sets (the material-set meshes keep the
    /// selection made above). `hidden` is parallel to `meshes`; missing entries are visible.
    pub fn hide_meshes(&mut self, meshes: &[HairMesh], hidden: &[bool]) {
        for (index, (gpu, mesh)) in self.meshes.iter_mut().zip(meshes).enumerate() {
            if hidden.get(index).copied().unwrap_or(false) {
                for draw in &mut gpu.draws {
                    draw.active = false;
                }
            } else if mesh.sets.is_none() {
                for draw in &mut gpu.draws {
                    draw.active = true;
                }
            }
        }
    }

    /// Draw the weighted pass into the accumulation/reveal pair after [`Self::prepare_weighted`].
    pub fn record_weighted(&self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        let Ok((pipeline, _)) = &self.weighted else { return 0 };
        let mut draws = 0;
        pass.set_pipeline(pipeline);
        for (m, groups) in self.meshes.iter().zip(&self.weighted_groups) {
            let Some(vs) = &m.vs_weighted else { continue };
            pass.set_vertex_buffer(0, m.vb.slice(..));
            pass.set_index_buffer(m.ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.set_bind_group(0, vs, &[]);
            for (d, g) in m.draws.iter().zip(groups) {
                if !d.active { continue; }
                pass.set_bind_group(1, g, &[]);
                pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
                draws += 1;
            }
        }
        draws
    }
    /// All prepass draws, then all opaque draws (inside the Standard props pass, after the body).
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.record_hair(pass, &mut ());
    }

    #[cold]
    pub(crate) fn bench_inputs(&self) -> Value {
        json!({"retained_skin_sha256": self.previous.as_ref().map(|p| crate::map_actor::bench_draw::matrices(p)),
            "root16_sha256": d2r_shader::sha256(&self.root16)})
    }

    pub(crate) fn record_hair(&self, pass: &mut wgpu::RenderPass<'_>, trace: &mut impl crate::map_actor::bench_draw::Draws) {
        for (pipeline, opaque) in [(&self.depth, false), (&self.opaque, true)] {
            let part = if opaque { "hair_opaque" } else { "hair_depth" };
            pass.set_pipeline(pipeline);
            for (mesh, m) in self.meshes.iter().enumerate() {
                pass.set_vertex_buffer(0, m.vb.slice(..));
                pass.set_index_buffer(m.ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.set_bind_group(0, if opaque { &m.vs_opaque } else { &m.vs_depth }, &[]);
                for d in &m.draws {
                    if !d.active { continue; }
                    pass.set_bind_group(1, if opaque { &d.ps_opaque } else { &d.ps_depth }, &[]);
                    pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
                    trace.indexed(part, mesh, d.first, d.count);
                }
            }
        }
    }
}

/// hitch: the hair mip compute objects of one device and mip payload (see [`reflectance_volume`]).
#[cfg(feature = "map-shadow")]
#[derive(Clone)]
struct Mips {
    device: wgpu::Device,
    key: String,
    empty: wgpu::BindGroupLayout,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
}
#[cfg(feature = "map-shadow")]
static MIPS: std::sync::Mutex<Vec<Mips>> = std::sync::Mutex::new(Vec::new());
/// Forgets the closed device's mip objects. A new
/// wgpu instance's device compares equal to the closed one (`m.device == *device`), so a kept entry would bind across
/// devices in the reopened world.
#[cfg(feature = "map-shadow")]
pub fn release_mips() {
    MIPS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}
/// hitch: the mip compute objects are reused unless `D2R_HAIR_MIPS_CACHE=0`.
pub fn mips_cache() -> bool {
    std::env::var("D2R_HAIR_MIPS_CACHE").map_or(true, |v| v != "0")
}

/// The original reflectance mip chain: mip 0 = DDS payload, then five dispatches of
/// `cs_generate_hair_mips_c`-0 (SRV mip m-1, UAV mip m, CB8 = [`mip_constants`]).
#[cfg(feature = "map-shadow")]
pub fn reflectance_volume(device: &wgpu::Device, queue: &wgpu::Queue, programs: &ActorHairPrograms, s5: &wgpu::Sampler, packed96: &[u8; 96], mip0: &[u8]) -> Result<wgpu::Texture> {
    use d2r_shader_iridia::shader_payload::ShaderPayload;
    use wgpu::util::DeviceExt;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let s = &programs.mips;
    let source = match s.payload() {
        ShaderPayload::ControlledSpirv { words, .. } => wgpu::ShaderSource::SpirV(std::borrow::Cow::Borrowed(words)),
        ShaderPayload::Wgsl { .. } => wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(s.wgsl().map_err(bad)?)),
        _ => return Err(bad("hair mip compute payload")),
    };
    // The module, layouts and compute pipeline are created once per device and mip
    // payload and reused by every volume (the same objects each call created); D2R_HAIR_MIPS_CACHE=0 off.
    // the payload digest once per call (memoised in the payload as well).
    let key = s.payload().bytes_sha256();
    let make = || -> Result<Mips> {
        let module = crate::shader_checks::game_module(&device, wgpu::ShaderModuleDescriptor { label: Some("1121 original cs_generate_hair_mips_c-0"), source });
        let cs = wgpu::ShaderStages::COMPUTE;
        let empty = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("1121 hair mips unused group"), entries: &[] });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("1121 hair mips b8/t10/s5/u4"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 8, visibility: cs, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(128) }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 42, visibility: cs, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D3, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 69, visibility: cs, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                wgpu::BindGroupLayoutEntry {
                    binding: 100,
                    visibility: cs,
                    ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: wgpu::TextureFormat::Rgba16Float, view_dimension: wgpu::TextureViewDimension::D3 },
                    count: None,
                },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("1121 hair mips"), bind_group_layouts: &[Some(&empty), Some(&empty), Some(&layout)], immediate_size: 0 });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("1121 original cs_generate_hair_mips_c-0"),
            layout: Some(&pl),
            module: &module,
            entry_point: Some(s.entry_point().map_err(bad)?),
            compilation_options: Default::default(),
            cache: None,
        });
        Ok(Mips { device: device.clone(), key: key.clone(), empty, layout, pipeline })
    };
    let mips = if mips_cache() {
        let mut cache = MIPS.lock().unwrap_or_else(|e| e.into_inner());
        match cache.iter().position(|m| m.device == *device && m.key == key) {
            Some(i) => cache[i].clone(),
            None => {
                let m = make()?;
                cache.push(m.clone());
                m
            }
        }
    } else {
        make()?
    };
    let Mips { empty, layout, pipeline, .. } = mips;
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("1121 hair reflectance 64^3 RGBA16F"),
        size: wgpu::Extent3d { width: VOLUME, height: VOLUME, depth_or_array_layers: VOLUME },
        mip_level_count: VOLUME_MIPS,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        texture_binding_view_dimension: None,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        mip0,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(VOLUME * 8), rows_per_image: Some(VOLUME) },
        wgpu::Extent3d { width: VOLUME, height: VOLUME, depth_or_array_layers: VOLUME },
    );
    let empty_group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1121 hair mips unused"), layout: &empty, entries: &[] });
    let mut keep = vec![];
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("1121 hair reflectance mips") });
    for m in 1..VOLUME_MIPS {
        let cb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1121 hair mip CB8"), contents: &mip_constants(packed96, m)?, usage: wgpu::BufferUsages::UNIFORM });
        let mip = |level: u32| tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D3), base_mip_level: level, mip_level_count: Some(1), ..Default::default() });
        let (src, dst) = (mip(m - 1), mip(m));
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("1121 hair mip"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 8, resource: cb.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 42, resource: wgpu::BindingResource::TextureView(&src) },
                wgpu::BindGroupEntry { binding: 69, resource: wgpu::BindingResource::Sampler(s5) },
                wgpu::BindGroupEntry { binding: 100, resource: wgpu::BindingResource::TextureView(&dst) },
            ],
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("1121 original hair mip"), timestamp_writes: None });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &empty_group, &[]);
            pass.set_bind_group(1, &empty_group, &[]);
            pass.set_bind_group(2, &group, &[]);
            let n = (VOLUME >> m).div_ceil(8);
            pass.dispatch_workgroups(n, n, n);
        }
        keep.push((cb, group));
    }
    queue.submit([encoder.finish()]);
    if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
        return Err(bad(format!("hair mip compute validation: {e}")));
    }
    Ok(tex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "map-shadow")]
    #[test]
    fn player_materials_exclude_populated_geometry() {
        let hair = [HairMesh {
            sets: None, name: String::new(), raw28: vec![0; 84], indices: vec![0, 1, 2],
            palette: vec![], groups: vec![], raw_facts: serde_json::Value::Null,
        }];
        let (materials, geometry) = HairMeshInputs::MaterialsOnly(&hair).split();
        assert!(std::ptr::eq(materials, &hair[..]));
        assert!(geometry.is_empty());
        let (materials, geometry) = HairMeshInputs::Fixed(&hair).split();
        assert!(std::ptr::eq(materials, &hair[..]));
        assert!(std::ptr::eq(geometry, &hair[..]));
    }

    fn repo() -> std::path::PathBuf {
        std::path::PathBuf::from(std::env::var("D2R_REPO").expect("D2R_REPO"))
    }
    /// The per-mip source diagnostics below read every stored level of the original map, while the
    /// actor payload keeps only the levels the startup Texture Quality uploads (actor_mips order 11). So they
    /// decode the original file whole here, and check that every level the payload kept is that file's level.
    fn full_chain(src: &mut dyn d2r_assets::source::AssetSource, path: &str, kept: &d2r_assets::texture::Texture) -> d2r_assets::texture::Texture {
        let full = d2r_assets::texture::read_texture(src.read(path).unwrap().bytes()).unwrap();
        assert_eq!((kept.width, kept.height, kept.mips.len(), kept.format), (full.width, full.height, full.mips.len(), full.format), "{path}");
        for (level, (k, f)) in kept.mips.iter().zip(&full.mips).enumerate() {
            assert_eq!((k.width, k.height), (f.width, f.height), "{path} m{level}");
            assert!(k.bytes.is_empty() || k.bytes == f.bytes, "{path} m{level}: a kept level differs from the original file");
        }
        assert!(!kept.mips.last().unwrap().bytes.is_empty(), "{path}: the payload keeps at least the last level");
        full
    }
    /// Hair PS CB2 rows 0..17 are the colourisation identity, everything else is the steady root16.
    #[test]
    fn hair_root16_colourisation_identity() {
        let bank: Vec<u8> = (0..1536u32).map(|i| (i * 7 % 251) as u8).collect();
        let r = hair_root16(&bank);
        let steady = crate::map_standard::steady_state_root16(&bank);
        for (i, f) in crate::map_skin::COLOURISATION_IDENTITY.iter().enumerate() {
            assert_eq!(f32::from_le_bytes(r[i * 4..i * 4 + 4].try_into().unwrap()), *f);
        }
        assert_eq!(&r[288..], &steady[288..]);
        assert_eq!(colourisation_rows(&bank).len(), 6);
    }
    /// The PS7 gamma step exp2(log2(x) * g) on a zero channel
    /// is NaN for g = 0, +Inf for g < 0 (then Inf * tint - Inf = NaN in the tint step), and 0 for the identity g = 1.
    #[test]
    fn gamma_step_of_a_zero_channel() {
        let step = |x: f32, g: f32| (x.log2() * g).exp2();
        assert!(step(0., 0.).is_nan());
        assert!(step(0., -1.).is_infinite() && (step(0., -1.) * 1.0f32).mul_add(1., -step(0., -1.)).is_nan());
        assert_eq!(step(0., 1.), 0.);
        assert_eq!(step(0.25, 1.), 0.25);
    }
    #[test]
    #[ignore = "needs the retained hair callback blobs (local artifacts, not in git): D2R_REPO=<repo> --include-ignored"]
    fn mip_constants_match_the_original_callback_layout() {
        // hair blobs: original callback output for a (Fallen) material; same layout.
        let base = repo().join("artifacts/sorc-face-quality177/hair177");
        for m in 1..6u32 {
            let blob = std::fs::read(base.join(format!("hair-mip-{m}-cb128.bin"))).unwrap();
            let mut p = [0u8; 96];
            p.copy_from_slice(&blob[..96]);
            assert_eq!(mip_constants(&p, m).unwrap().as_slice(), blob.as_slice(), "mip {m}");
        }
    }
    /// Prepass coverage (CPU): `ps_hair_velocity_p`-0 discards where 2*t10.a-1 < 0, and the
    /// opaque `ps_hair_p`-6 pass tests EQUAL against that depth. Fraction of each hair mesh's
    /// samples (7 barycentric points per triangle, nearest texel, wrap) with AlbedoTexture
    /// alpha >= 0.5, per mip.
    #[test]
    #[ignore = "lane probe: prints the hair prepass coverage per mip"]
    fn hair_prepass_coverage_cpu() {
        use crate::map_actor::{ActorSet, SORCERESS_ENTITY};
        fn h2f(b: u16) -> f32 {
            let (s, e, m) = ((b >> 15) as u32, ((b >> 10) & 31) as i32, (b & 1023) as f32);
            let v = if e == 0 { m / 1024. * 2f32.powi(-14) } else { (1. + m / 1024.) * 2f32.powi(e - 15) };
            if s == 1 { -v } else { v }
        }
        d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::new()).unwrap();
        let set = ActorSet::load(&mut src, SORCERESS_ENTITY, "lit", &["hth_neutral"], 0).unwrap();
        let bary = [[1. / 3., 1. / 3.], [1., 0.], [0., 1.], [0., 0.], [0.5, 0.5], [0.5, 0.], [0., 0.5]];
        for m in &set.hair {
            let uv = |i: u32| {
                let o = i as usize * 28 + 24;
                [h2f(u16::from_le_bytes([m.raw28[o], m.raw28[o + 1]])), h2f(u16::from_le_bytes([m.raw28[o + 2], m.raw28[o + 3]]))]
            };
            for g in &m.groups {
                let path = &g.maps["AlbedoTexture"];
                let snapshot = set.textures.snapshot().unwrap();
                let (_, kept) = snapshot.iter().find(|(p, _)| p == path).unwrap();
                let t = &full_chain(&mut src, path, kept);
                let tri = &m.indices[g.first_index as usize..(g.first_index + g.index_count) as usize];
                let (mut umin, mut umax) = ([f32::MAX; 2], [f32::MIN; 2]);
                for &i in tri {
                    let u = uv(i);
                    for k in 0..2 {
                        umin[k] = umin[k].min(u[k]);
                        umax[k] = umax[k].max(u[k]);
                    }
                }
                let mut line = format!("{} group {} tris {} albedo {path} {:?} uv {:?}..{:?} pass(a>=0.5):", m.name, g.first_index, tri.len() / 3, t.format, umin, umax);
                for mip in 0..t.mips.len().min(9) {
                    let (w, h) = (t.mips[mip].width as i64, t.mips[mip].height as i64);
                    let px = t.rgba8(mip).unwrap();
                    let (mut pass, mut n, mut amax) = (0usize, 0usize, 0u8);
                    for c in tri.chunks(3) {
                        let (a, b, d) = (uv(c[0]), uv(c[1]), uv(c[2]));
                        for [l1, l2] in bary {
                            let l0 = 1. - l1 - l2;
                            let (u, v) = (l0 * a[0] + l1 * b[0] + l2 * d[0], l0 * a[1] + l1 * b[1] + l2 * d[1]);
                            let x = ((u * w as f32).floor() as i64).rem_euclid(w);
                            let y = ((v * h as f32).floor() as i64).rem_euclid(h);
                            let al = px[((y * w + x) * 4 + 3) as usize];
                            amax = amax.max(al);
                            n += 1;
                            pass += (al >= 128) as usize;
                        }
                    }
                    line += &format!(" m{mip}({w}x{h}) {:.3} amax {amax};", pass as f64 / n as f64);
                }
                println!("{line}");
            }
        }
    }
    /// The instrumented PS7 WGSL for D2R_PS7_WGSL parses, validates and keeps the
    /// bindings of the translated PS7 (`D2R_DIAG_WGSL=<file> D2R_GAME_FILES=<mirror> --ignored diag_wgsl_validates`).
    #[test]
    #[ignore = "lane tool: validates the instrumented PS7 WGSL in D2R_DIAG_WGSL"]
    #[cfg(feature = "map-shadow")]
    fn diag_wgsl_validates() {
        let path = std::env::var("D2R_DIAG_WGSL").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let module = naga::front::wgsl::parse_str(&text).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&text)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
        let diag = crate::precise_stage::bindings_from_module(&module).unwrap();
        d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::new()).unwrap();
        let shaders = HairShaders::read(&mut src).unwrap();
        let limits = wgpu::Limits { max_compute_workgroup_storage_size: 32768, max_compute_invocations_per_workgroup: 1024, max_compute_workgroup_size_x: 1024, max_compute_workgroup_size_y: 1024, max_compute_workgroup_size_z: 64, ..wgpu::Limits::default() };
        let programs = ActorHairPrograms::prepare(&shaders, &limits).unwrap();
        let w = programs.weighted.as_ref().unwrap();
        let orig = crate::precise_stage::StagePayload::from_shader_payload(w.fragment.payload()).unwrap();
        let (a, b) = (format!("{:?}", orig.bindings()), format!("{diag:?}"));
        println!("diag bindings {} entries; original {} entries; equal {}", diag.len(), orig.bindings().len(), a == b);
        assert_eq!(a, b);
    }
    /// Can the FlowTexture (t12, 2x-1, then the frame normalize(n.y, -n.x)) give n.x = n.y = 0,
    /// where rsq(0) * 0 makes the PS7 tangent frame NaN? Counts per mip the texels at exactly 0.5 in R and G
    /// (8-bit decode) and the 2x2 neighbourhoods where a bilinear weight on the 1/256 grid gives
    /// sum(w * k) = 127.5 in both R and G (`D2R_GAME_FILES=<mirror> --ignored flow_zero_cpu`).
    #[test]
    #[ignore = "lane probe: counts the FlowTexture zero texels (prints only)"]
    fn flow_zero_cpu() {
        use crate::map_actor::{ActorSet, SORCERESS_ENTITY};
        d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::new()).unwrap();
        let set = ActorSet::load(&mut src, SORCERESS_ENTITY, "lit", &["hth_neutral"], 0).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for m in &set.hair {
            for g in &m.groups {
                let Some(path) = g.maps.get("FlowTexture") else { continue };
                if !seen.insert(path.clone()) {
                    continue;
                }
                let snapshot = set.textures.snapshot().unwrap();
                let (_, kept) = snapshot.iter().find(|(p, _)| p == path).unwrap();
                let t = &full_chain(&mut src, path, kept);
                println!("flow {path} {:?} mips {}", t.format, t.mips.len());
                for mip in 0..t.mips.len() {
                    let (w, h) = (t.mips[mip].width as usize, t.mips[mip].height as usize);
                    let px = t.rgba8(mip).unwrap();
                    let at = |x: usize, y: usize, c: usize| px[((y % h) * w + (x % w)) * 4 + c] as i64;
                    let (mut flat, mut hoods, mut hits) = (0usize, 0usize, 0usize);
                    let mut hist = std::collections::BTreeMap::new();
                    for y in 0..h {
                        for x in 0..w {
                            *hist.entry((at(x, y, 0), at(x, y, 1))).or_insert(0usize) += 1;
                            let q = [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)];
                            let r: Vec<i64> = q.iter().map(|&(a, b)| at(a, b, 0)).collect();
                            let gg: Vec<i64> = q.iter().map(|&(a, b)| at(a, b, 1)).collect();
                            let spans = |v: &[i64]| *v.iter().min().unwrap() * 2 <= 255 && *v.iter().max().unwrap() * 2 >= 255;
                            if !(spans(&r) && spans(&gg)) {
                                continue;
                            }
                            hoods += 1;
                            // exact: sum over corners of wx*wy*k with wx, wy in i/256 -> compare 2*sum == 255 * 256^2
                            let mut hit = false;
                            'f: for fy in 0..=256i64 {
                                for fx in 0..=256i64 {
                                    let wgt = [(256 - fx) * (256 - fy), fx * (256 - fy), (256 - fx) * fy, fx * fy];
                                    let sr: i64 = (0..4).map(|i| wgt[i] * r[i]).sum();
                                    let sg: i64 = (0..4).map(|i| wgt[i] * gg[i]).sum();
                                    if 2 * sr == 255 * 65536 && 2 * sg == 255 * 65536 {
                                        hit = true;
                                        break 'f;
                                    }
                                }
                            }
                            hits += hit as usize;
                        }
                    }
                    // raw BC1: the 3-colour mode (c0 <= c1) midpoint (a + b) / 2 is exactly 0.5 when R5 a + b = 31
                    // and G6 a + b = 63 (a 4-colour third can never be 0.5); counts blocks and texels using it
                    let (mut three, mut half_blocks, mut half_texels) = (0usize, 0usize, 0usize);
                    for blk in t.mips[mip].bytes.chunks_exact(8) {
                        let c0 = u16::from_le_bytes([blk[0], blk[1]]);
                        let c1 = u16::from_le_bytes([blk[2], blk[3]]);
                        if c0 > c1 {
                            continue;
                        }
                        three += 1;
                        let (r0, r1, g0, g1) = (c0 >> 11, c1 >> 11, (c0 >> 5) & 63, (c1 >> 5) & 63);
                        if r0 + r1 == 31 && g0 + g1 == 63 {
                            half_blocks += 1;
                            let idx = u32::from_le_bytes([blk[4], blk[5], blk[6], blk[7]]);
                            half_texels += (0..16).filter(|i| (idx >> (2 * i)) & 3 == 2).count();
                        }
                    }
                    println!("  m{mip} raw BC1: 3-colour blocks {three}; with the exact 0.5 R and G midpoint {half_blocks}; texels on it {half_texels}");
                    flat += hist.iter().filter(|((r, g), _)| *r * 2 == 255 && *g * 2 == 255).count();
                    let top: Vec<_> = { let mut v: Vec<_> = hist.iter().collect(); v.sort_by(|a, b| b.1.cmp(a.1)); v.into_iter().take(4).map(|(k, n)| format!("{k:?}x{n}")).collect() };
                    println!("  m{mip} {w}x{h}: exact-0.5 texels {flat}; neighbourhoods spanning 127.5 in R and G {hoods}; with a 1/256 bilinear weight hitting 127.5 in both {hits}; top RG {}", top.join(" "));
                    if w * h > 1 << 20 && mip == 0 {
                        // keep going; the scan is bounded by the span filter
                    }
                }
            }
        }
    }
    /// Dump the weighted pair and PS7 WGSL for the non-finite search. VS4's arithmetic
    /// controls require SPIR-V (`D2R_GAME_FILES=<mirror> D2R_DUMP_DIR=<dir> --ignored dump_weighted_ps`).
    #[test]
    #[ignore = "lane tool: writes the translated weighted hair PS to D2R_DUMP_DIR"]
    #[cfg(feature = "map-shadow")]
    fn dump_weighted_ps() {
        use d2r_shader_iridia::shader_payload::ShaderPayload;
        use wgpu::naga::back::wgsl;
        d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::new()).unwrap();
        let shaders = HairShaders::read(&mut src).unwrap();
        let limits = wgpu::Limits { max_compute_workgroup_storage_size: 32768, max_compute_invocations_per_workgroup: 1024, max_compute_workgroup_size_x: 1024, max_compute_workgroup_size_y: 1024, max_compute_workgroup_size_z: 64, ..wgpu::Limits::default() };
        let p = ActorHairPrograms::prepare(&shaders, &limits).unwrap();
        let w = p.weighted.as_ref().unwrap();
        let dir = std::path::PathBuf::from(std::env::var("D2R_DUMP_DIR").unwrap());
        for (n, s) in [("ps7", &w.fragment), ("vs4", &w.vertex)] {
            match s.payload() {
                ShaderPayload::Wgsl { text } => std::fs::write(dir.join(format!("{n}.wgsl")), text.as_bytes()).unwrap(),
                ShaderPayload::ControlledSpirv { words, .. } => {
                    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                    std::fs::write(dir.join(format!("{n}.spv")), &bytes).unwrap();
                    let module = wgpu::naga::front::spv::parse_u8_slice(&bytes, &Default::default()).unwrap();
                    let info = wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::all()).validate(&module).unwrap();
                    let path = dir.join(format!("{n}.from-spv.wgsl"));
                    // The pinned WGSL writer cannot preserve VS4's NoContraction controls.
                    assert_eq!(module.has_arithmetic_controls(), n == "vs4", "{n}: arithmetic control mismatch");
                    match wgsl::write_string(&module, &info, wgsl::WriterFlags::empty()) {
                        Ok(text) if n == "ps7" => std::fs::write(path, text.as_bytes()).unwrap(),
                        Err(wgsl::Error::UnsupportedArithmeticControls) if n == "vs4" => {
                            assert!(!path.try_exists().unwrap(), "stale {}: use a fresh D2R_DUMP_DIR", path.display());
                            println!("Validated vs4.spv. WGSL export unsupported (UnsupportedArithmeticControls).");
                        }
                        Ok(_) => panic!("{n}: unexpected WGSL export with arithmetic controls"),
                        Err(e) => panic!("{n}: WGSL export failed: {e:?}"),
                    }
                }
                other => panic!("{n}: unexpected payload kind {}", other.kind()),
            }
        }
    }
    /// Installed-data probe: `D2R_GAME_FILES=<mirror> D2R_REPO=<repo> cargo test
    /// --features map-viewer -- --ignored sorceress_hair`.
    #[test]
    #[ignore = "reads the packed hair material capture and its retained sources outside git (D2R_ROOT)"]
    #[cfg(feature = "map-shadow")]
    fn sorceress_hair_cpu() {
        use crate::map_actor::{ActorSet, SORCERESS_ENTITY};
        let root = repo();
        d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::new()).unwrap();
        let set = ActorSet::load(&mut src, SORCERESS_ENTITY, "lit", &["hth_neutral"], 0).unwrap();
        println!("withheld {}", serde_json::to_string(&set.withheld).unwrap());
        let names: Vec<&str> = set.hair.iter().map(|m| m.name.as_str()).collect();
        println!("hair meshes {names:?}");
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(sorted, ["browsShape", "eyelashesShape", "hairShape", "hair_underlay_meshShape"], "four visible hair meshes (hair packets proof)");
        let packed = std::fs::read(root.join("artifacts/sorc-face-quality177/hair177/hair-material-packed96.bin")).unwrap();
        for m in &set.hair {
            println!("{} raw {} palette {:?}", m.name, m.raw_facts, m.palette);
            for g in &m.groups {
                assert_eq!(g.material.packed96.as_slice(), packed.as_slice(), "packed96 = hair 7099fb4d");
                println!("  group {} {} maps {:?} refl {} members {:?}", g.first_index, g.index_count, g.maps, g.material.reflectance, g.material.members);
                for (_, n) in HAIR_MAPS {
                    let path = &g.maps[n];
                    let snapshot = set.textures.snapshot().unwrap();
                    let (_, t) = snapshot.iter().find(|(p, _)| p == path).unwrap();
                    println!("    {n} {path} tag {} {:?}", t.source_format, t.source_view_format().unwrap());
                }
            }
        }
        assert_eq!(d2r_shader_iridia::sha256(&packed), "7099fb4d4c6182fa275e9d26b4b536d5a65e401c174622ec096953256a5d1f2e");
        for (p, b, from) in &set.reflectance {
            println!("reflectance {p} {} bytes from {from} sha {}", b.len(), d2r_shader_iridia::sha256(b));
            let retained = std::fs::read(root.join("artifacts/sorc-face-quality177/hair177/source").join(p)).unwrap();
            assert_eq!(b.as_ref(), retained.as_slice(), "installed DDS = retained hair source");
            reflectance_mip0(b).unwrap();
        }
        let table = crate::map_environment::original_sampler_table(&root).unwrap();
        for s in &table {
            println!("sampler {s:?}");
        }
        let mut limits = wgpu::Limits::default();
        limits.max_bind_groups = 4;
        limits.max_bindings_per_bind_group = 1000;
        limits.max_uniform_buffer_binding_size = 65536;
        limits.max_storage_buffer_binding_size = 1 << 27;
        limits.max_compute_invocations_per_workgroup = 1024;
        limits.max_compute_workgroup_size_z = 64;
        let shaders = set.shaders.as_ref().expect("installed hair shader containers");
        for (p, b, from) in &shaders.files {
            println!("shader container {p} {} bytes from {from}", b.len());
        }
        let p = ActorHairPrograms::prepare(shaders, &limits).unwrap();
        println!("programs {}", p.receipt);
        use crate::precise_stage as ps;
        for (n, g) in [("depth", &p.depth), ("opaque", &p.opaque)] {
            for (st, s) in [("vs", &g.vertex), ("ps", &g.fragment)] {
                let sp = ps::StagePayload::from_shader_payload(s.payload()).unwrap();
                println!("{n} {st} precise {} bindings {:?}", matches!(sp, ps::StagePayload::Precise(_)), sp.bindings());
                println!("{n} {st} depth-compare sample sites {}", compare_sites(sp.module()));
            }
        }
        println!("mips payload {} entry {}", p.mips.payload().kind(), p.mips.entry_point().unwrap());
    }
    /// The embedded contracts are verbatim copies of the retained iridia50 callers (and the
    /// CALLER_CONTRACTS01 identities): `D2R_REPO=<repo> --include-ignored`.
    #[test]
    #[ignore = "needs the retained iridia50 exports (local artifacts, not in git): D2R_REPO=<repo> --include-ignored"]
    fn embedded_contracts_match_the_retained_exports() {
        let c = hair_contracts().unwrap();
        let read = |p: &str| -> Value {
            let b = std::fs::read(repo().join(p)).unwrap();
            serde_json::from_slice(b.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&b)).unwrap()
        };
        let meta = read("artifacts/rust-migration192/iridia50/baseline54/CALLER_CONTRACTS01.json");
        let rows = c["actor"].as_object().unwrap();
        assert_eq!(rows.len(), 5); // + HairWeighted7
        for (name, row) in rows {
            let path = row["retained"]["path"].as_str().unwrap();
            let bytes = std::fs::read(repo().join(path)).unwrap();
            assert_eq!(d2r_shader_iridia::sha256(&bytes), row["retained"]["sha256"].as_str().unwrap(), "{name}");
            assert_eq!(row["caller"], read(path), "{name} caller");
            assert!(!path.contains("evidence"), "{name}: no evidence input");
            let stage = if name.contains("Vertex") { "vs" } else { "ps" };
            let id = &meta["identities"].as_array().unwrap().iter().find(|x| x["profile"] == format!("actor177-{name}-v1") && x["stage"] == stage).unwrap()["identity"];
            for (k, v) in row["original"].as_object().unwrap() {
                assert_eq!(v, &id[k], "{name} {k}");
            }
        }
    }
    /// The pinned container slices lift the retained hair/terrain_shadow DXBC byte for byte
    /// (the retained repository copies of the 3.3.93847 containers).
    #[test]
    #[ignore = "needs the retained hair/corpus42 containers (local artifacts, not in git): D2R_REPO=<repo> --include-ignored"]
    fn container_slices_lift_the_retained_dxbc() {
        let corpus = "artifacts/rust-migration192/shader/corpus42/source";
        let mut files = vec![];
        for p in HAIR_SHADER_FILES {
            files.push((p.to_string(), Arc::from(std::fs::read(repo().join(corpus).join(p)).unwrap()), "retained corpus42"));
        }
        let shaders = HairShaders { files };
        assert!(shaders.version_warnings(&[(MIPS_SOURCE.0, MIPS_SOURCE.1)]).is_empty());
        for (slice, retained) in [
            (MIPS_SOURCE, "artifacts/sorc-face-quality177/hair177/cs_generate_hair_mips_c-0.dxbc"),
            (crate::map_actor_shadow::HAIR_PS, "artifacts/sorc-face-quality177/hair177/ps_hair_shadows_p-0.dxbc"),
            (crate::map_actor_shadow::BODY_PS, ".local/shadow895/dxbc/ps_models_shadows_p-0.dxbc"),
        ] {
            let s = shaders.extract(slice, d2r_shader_iridia::Stage::Fragment).unwrap();
            assert_eq!(s.bytes(), std::fs::read(repo().join(retained)).unwrap().as_slice(), "{}", slice.0);
        }
    }
    /// A missing installed container is an error naming the path (the stage turns it into
    /// the WITHHELD line), never a panic.
    #[test]
    #[cfg(feature = "map-shadow")]
    fn missing_container_names_the_unresolved_input() {
        let e = ActorHairPrograms::prepare(&HairShaders::default(), &wgpu::Limits::default()).err().expect("refused");
        assert!(e.to_string().contains("unresolved input: data/hd/shaders/"), "{e}");
    }
    #[test]
    fn embedded_contracts_cover_the_hair_pairs() {
        let c = hair_contracts().unwrap();
        for name in ["ActorVertex4", "ActorDepthVertex4", "HairDepthVelocity0", "HairOpaque6", "HairWeighted7"] {
            let _: d2r_shader_iridia::resource_contract::CallerContract = serde_json::from_value(c["actor"][name]["caller"].clone()).unwrap();
        }
        assert!(c["actor"]["HairOpaque6"]["original"]["null_srv_fixture"].is_object());
        // PS7 is bound with PS6's fixture set; its only extra input is t42.
        weighted_fixtures_match(&c).unwrap();
        let regs = |n: &str| -> std::collections::BTreeSet<(String, u64)> {
            c["actor"][n]["caller"]["resources"].as_array().unwrap().iter().map(|r| (r["class"].as_str().unwrap().to_string(), r["register"].as_u64().unwrap())).collect()
        };
        let extra: Vec<_> = regs("HairWeighted7").difference(&regs("HairOpaque6")).cloned().collect();
        assert_eq!(extra, vec![("shader_resource".to_string(), 42)]);
        assert!(regs("HairOpaque6").is_subset(&regs("HairWeighted7")));
        assert!(!HAIR_CONTRACTS.contains("\"evidence\""));
    }
    #[test]
    fn palette_layout_is_accepted_palette() {
        let mut skin = vec![[0f32; 16]; 3];
        for (b, m) in skin.iter_mut().enumerate() {
            for (i, v) in m.iter_mut().enumerate() {
                *v = (b * 100 + i) as f32;
            }
        }
        let first: Vec<u8> = (0..181).flat_map(|b| (0..16).flat_map(move |i| (if b < 3 { (b * 100 + i) as f32 } else { 0. }).to_le_bytes())).collect();
        let p = palette_bytes(&skin, &[2, 0], &skin).unwrap();
        let a = crate::actor_materials::accepted_palette(&first, &[2, 0]).unwrap();
        assert_eq!(&p[..96], &a[..96]);
        assert_eq!(&p[PREVIOUS_ENTRY * 48..PREVIOUS_ENTRY * 48 + 96], &a[..96]);
    }
    #[test]
    fn palette_rows_are_the_used_entries() {
        // hitch crowd cut 9: rows written at 0 and PREVIOUS_ENTRY over a zero buffer give palette_bytes exactly.
        let pose = |k: f32| -> Vec<[f32; 16]> { (0..5).map(|b| std::array::from_fn(|i| k * (b * 16 + i) as f32 - 7.5)).collect() };
        let (skin, previous) = (pose(1.25), pose(-0.5));
        let palette = [4u32, 0, 2, 2];
        let full = palette_bytes(&skin, &palette, &previous).unwrap();
        let mut buf = vec![0u8; PALETTE_BYTES];
        let mut rows = Vec::new();
        palette_rows(&skin, &palette, &mut rows).unwrap();
        buf[..rows.len()].copy_from_slice(&rows);
        palette_rows(&previous, &palette, &mut rows).unwrap();
        buf[PREVIOUS_ENTRY * 48..PREVIOUS_ENTRY * 48 + rows.len()].copy_from_slice(&rows);
        assert_eq!(rows.len(), palette.len() * 48);
        assert_eq!(buf, full);
        assert!(palette_rows(&skin, &[9], &mut rows).is_err());
        let mut bad = skin.clone();
        bad[0][0] = f32::NAN;
        assert!(palette_rows(&bad, &palette, &mut rows).is_err() && palette_bytes(&bad, &palette, &previous).is_err());
        let mut stack_buf = [0u8; PALETTE_BYTES];
        palette_bytes_into(&skin, &palette, &previous, &mut stack_buf).unwrap();
        assert_eq!(stack_buf.as_slice(), full.as_slice(), "palette_bytes_into matches palette_bytes bit-for-bit");
    }
    #[test]
    fn once_per_key_builds_once_for_concurrent_callers() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let (store, made) = (OncePerKey::<usize>::default(), AtomicUsize::new(0));
        let make = |keep| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            Ok((made.fetch_add(1, SeqCst), keep))
        };
        assert!(store.get("a".into(), || Err(bad("refused"))).is_err());
        assert_eq!(*store.get("a".into(), || make(false)).unwrap(), 0);
        let all: Vec<Arc<usize>> = std::thread::scope(|s| {
            let jobs: Vec<_> = (0..8).map(|_| s.spawn(|| store.get("a".into(), || make(true)).unwrap())).collect();
            jobs.into_iter().map(|j| j.join().unwrap()).collect()
        });
        assert_eq!((*all[0], made.load(SeqCst)), (1, 2));
        assert!(all.iter().all(|v| Arc::ptr_eq(v, &all[0])));
        assert_eq!(*store.get("b".into(), || make(true)).unwrap(), 2);
        assert!(Arc::ptr_eq(&store.get("a".into(), || make(true)).unwrap(), &all[0]));
    }
    #[test]
    fn palette_ranges_cover_used_entries() {
        let pose = |k: usize| -> Vec<[f32; 16]> { (0..PREVIOUS_ENTRY).map(|b| std::array::from_fn(|i| (k * 7919 + b * 16 + i) as f32 + 0.5)).collect() };
        for bones in [0usize, 1, 37, 255, 256] {
            let palette: Vec<u32> = (0..bones as u32).rev().collect();
            let mut buf = vec![0u8; PALETTE_BYTES];
            for k in 0..4 {
                let full = palette_bytes(&pose(k + 1), &palette, &pose(k)).unwrap();
                let mut bytes = 0;
                for r in palette_ranges(bones) {
                    bytes += r.len();
                    buf[r.clone()].copy_from_slice(&full[r]);
                }
                assert_eq!((bytes, &buf), (bones * 96, &full), "{bones} bones, pose {k}");
            }
        }
    }
    #[test]
    fn null_words_report_is_null_reads() {
        let mut b = vec![0u8; crate::map_terrain::BANK_BYTES];
        for (i, x) in b.iter_mut().enumerate() {
            *x = (i * 7 % 251) as u8;
        }
        let root16 = b[16 * 1536..17 * 1536].to_vec();
        assert_eq!(NullWords::read(&b, &root16).report(), null_reads(&b, &root16));
        // Rebuilt only on a bit change: equal words are the same; +0 / -0 in a printed float word is a change.
        let w = NullWords::read(&b, &root16);
        assert!(w.same(&NullWords::read(&b, &root16)));
        let mut r2 = root16.clone();
        r2[20 * 16 + 4..20 * 16 + 8].copy_from_slice(&0f32.to_le_bytes());
        let mut r3 = root16.clone();
        r3[20 * 16 + 4..20 * 16 + 8].copy_from_slice(&(-0f32).to_le_bytes());
        assert!(!NullWords::read(&b, &r2).same(&NullWords::read(&b, &r3)));
        let mut b2 = b.clone();
        b2[24 * 1536 + 85 * 16 + 12] ^= 1; // cb10[85].w
        assert!(!w.same(&NullWords::read(&b2, &root16)));
    }
}

#[cfg(all(feature = "map-particles", feature = "map-shadow"))]
#[path = "map_ghostly_hair.rs"]
mod ghost;
#[cfg(all(feature = "map-particles", feature = "map-shadow"))]
pub(crate) use ghost::{ghost_hair_variants, prewarm_ghost_hair};
