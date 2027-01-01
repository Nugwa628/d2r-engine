//! The original skin program for the actor's `SkinShading = 1` material groups
//! (Sorceress `head1` and body skin), in the map host (viewer `--play`). On by default
//! (face: the accepted 177 render drew head and body with this program, ps_models_p 152,
//! captured game draw); `D2R_SKIN=0` keeps the groups on the Standard `ps_models_p`
//! substitution of map_actor (labelled before/after diagnostic).
//!
//! Source evidence (labelled):
//! - program: `vs_models_v`-4 + `ps_models_p` COLOR_VARIANT1 / ALPHA_THRESHOLD0 /
//!   MATERIAL_THRESHOLD0 / ALPHA_BLEND0 / SKIN_LIGHTING1 / FRESNEL1 = actor177 ActorSkin152
//!   (DXBC e961dcf8), the request of a VariantMaterial with SkinShading 1 (material
//!   request; actor42 request proof). CPU evidence;
//! - resources: the retained caller export (embedded as map_skin_contracts.json):
//!   the ActorBody104 set plus t15 (ThicknessTexture) and t16 (the global "Preintegrated
//!   Skin" lookup). CPU compare of the retained exports;
//! - t16: 256 x 256 RGBA8_UNORM, one level, written once at start by the installed compute
//!   `cs_skin_preintegrate_c` (DXBC 28ffbbc3), 32 x 32 x 1 groups of 8 x 8 x 1 threads.
//!   The program's declarations are: global flags, one typed UAV u4 (Texture2D, float),
//!   `vThreadID.xy`, 5 temps, thread group 8 x 8 x 1. It declares NO constant buffer, so the
//!   lookup depends on the program alone (CPU reading of the installed container's SHEX
//!   declaration tokens only);
//! - null images: the sealed actor177 ActorSkin152 rule of d2r_shader / iridia
//!   (t20..t24, t30..t33, t39, t40, t44..t48 null, "accepted177" provenance).
//!
//! Host policies (receipt, never presented as native):
//! - "no cascade shadow on skin (sealed skin null set)": t30..t32 (cascade shadow arrays)
//!   are null under the accepted177 rule (a known difference; the live binding UNRESOLVED);
//! - PS CB2 rows 0..17 = "no colourisation identity (native uploader UNPROVED)" and row 20.x
//!   = the frame bank's light mask without bit 16 (decal receiver off, UNRESOLVED), over the
//!   steady root16 of the frame bank (face: player mask 5, character adjustment rows);
//! - PS CB4 = the donor source root 18 (zeroed by the window producer rule), as the
//!   Standard actor path (the skin material row UNRESOLVED);
//! - pass state as the host's Standard actor body: GREATER_EQUAL (reversed), write on,
//!   cull none, FrontCCW, o0 -> HDR, o1 -> normal (original skin pass state UNRESOLVED);
//! - the lookup is generated on the host device at actor load (the original generates it
//!   at renderer start; same program, no inputs).
use crate::map_hair::{ContainerSlice, HairShaders, read_installed};
use crate::{Error, Result};
use serde_json::{Value, json};

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map skin: {}", s.to_string()))
}

/// On by default; `D2R_SKIN=0` keeps the Standard substitution (diagnostic).
pub fn skin_selected() -> bool {
    std::env::var("D2R_SKIN").as_deref() != Ok("0")
}

/// `cs_skin_preintegrate_c`-0 of the 3.3.93847 build (installed container slice).
pub const LUT_SOURCE: ContainerSlice = (
    "data/hd/shaders/cs_skin_preintegrate_c.bin",
    "e4e49d2d4266b0aa96a7683cba5e8adfb822126835cdd6faf8a750b991b9ada7",
    2072,
    236,
    1836,
    "28ffbbc3413d562c73e5bba33911dbfc01392618219accb6f20eb0a81d8e48de",
);
pub const LUT_PROFILE: &str = "skin-cs_skin_preintegrate_c-0";
/// "Preintegrated Skin": 256 x 256, one level, RGBA8_UNORM (source format 31 / native 28).
pub const LUT_SIZE: u32 = 256;
pub const LUT_GROUPS: u32 = 32;
/// Original containers the skin pair and the lookup lift (installed game), beyond the
/// hair set (`vs_models_v` is already there).
pub const SKIN_SHADER_FILES: [&str; 2] = ["data/hd/shaders/ps_models_p.bin", LUT_SOURCE.0];
pub const SKIN_CONTRACTS: &str = include_str!("map_skin_contracts.json");

/// The hair shader set plus the skin containers (asset source, else installed CASC).
pub fn read_shaders(source: &mut dyn d2r_assets::source::AssetSource, hair: &HairShaders) -> std::result::Result<HairShaders, String> {
    let mut out = hair.clone();
    for p in SKIN_SHADER_FILES {
        if out.get(p).is_ok() {
            continue;
        }
        let (b, from) = read_installed(source, p).map_err(|e| format!("unresolved input: {p} ({e})"))?;
        out.files.push((p.to_string(), b, from));
    }
    Ok(out)
}

/// The embedded skin row merged with the hair contracts (the VS row ActorVertex4).
pub fn skin_contracts() -> Result<Value> {
    let mut c = crate::map_hair::hair_contracts()?;
    let s: Value = serde_json::from_str(SKIN_CONTRACTS).map_err(bad)?;
    c["actor"]["ActorSkin152"] = s["actor"]["ActorSkin152"].clone();
    Ok(c)
}

/// The sealed ActorSkin152 null-image set: t39 under the primary accepted177 rule, the other
/// slots under the additional-image rule (d2r_shader::null_srv), as JSON rows.
pub fn skin_null_fixtures() -> Result<Vec<Value>> {
    use d2r_shader::null_srv::{ADDITIONAL_PROVENANCE, ADDITIONAL_REVISION, PROVENANCE, REVISION, additional_slots};
    let p = d2r_shader::actor::profile(d2r_shader::actor::ActorShader::ActorSkin152);
    let row = |slot: u32, revision: &str, provenance: &str| {
        let dimension = match slot {
            33 => "TextureCube",
            30..=32 | 39 | 40 => "Texture2DArray",
            45..=48 => "Texture3D",
            _ => "Texture2D",
        };
        json!({
            "profile": p.identity, "original_dxbc_sha256": p.dxbc_sha256, "group": 1, "binding": slot + 32,
            "original_register": format!("ps:t{slot}"), "api": "D3D12-descriptor-table-null-SRV", "resource_is_null": true,
            "dimension": dimension, "format": "R32G32B32A32_FLOAT", "array_layers": if dimension == "Texture2DArray" { 1 } else { 0 },
            "mip_levels": 1, "first_array_slice": 0, "most_detailed_mip": 0, "shader_component_mapping": 5768, "plane_slice": 0,
            "resource_min_lod_clamp_bits": 0, "accepted_host_provenance_sha256": provenance, "rule_revision": revision,
        })
    };
    let mut out = vec![row(39, REVISION, PROVENANCE)];
    for slot in additional_slots(&p.identity).map_err(bad)? {
        out.push(row(slot, ADDITIONAL_REVISION, ADDITIONAL_PROVENANCE));
    }
    Ok(out)
}

/// Caller of the lookup compute: the sole UAV u4, write-only RGBA8 Texture2D.
pub fn lut_contract() -> d2r_shader_iridia::resource_contract::CallerContract {
    use d2r_shader_iridia::resource_contract::{CallerContract, RESOURCE_REVISION, RegisterClass::*, ResourceContract, ResourceContractKind as K};
    CallerContract {
        revision: RESOURCE_REVISION.into(),
        resources: vec![ResourceContract {
            class: UnorderedAccess,
            register: 4,
            space: 0,
            count: 1,
            group: 2,
            binding: 100,
            resource: K::StorageImage { dimension: "d2".into(), arrayed: false, access: "write".into(), format: "Rgba8Unorm".into() },
        }],
    }
}

/// CPU-prepared original skin pair and lookup compute (no device).
#[cfg(feature = "map-shadow")]
pub struct SkinPrograms {
    pub skin: d2r_shader_iridia::PreparedGraphics,
    pub lut: d2r_shader_iridia::PreparedShader,
    pub receipt: Value,
}
#[cfg(feature = "map-shadow")]
impl SkinPrograms {
    /// From the installed containers and the embedded contracts only (no repository reads).
    pub fn prepare(shaders: &HairShaders, limits: &wgpu::Limits) -> Result<Self> {
        use d2r_shader::actor::{self, ActorShader as A};
        let t0 = std::time::Instant::now();
        let pinned: Vec<(String, String)> = [A::ActorVertex4, A::ActorSkin152]
            .into_iter()
            .map(actor::profile)
            .map(|p| (p.path, p.resource_sha256))
            .chain([(LUT_SOURCE.0.to_string(), LUT_SOURCE.1.to_string())])
            .collect();
        let pinned: Vec<(&str, &str)> = pinned.iter().map(|(p, s)| (p.as_str(), s.as_str())).collect();
        let version_warnings = shaders.version_warnings(&pinned);
        for w in &version_warnings {
            eprintln!("{w}");
        }
        let target = crate::map_hair::ActorHairPrograms::target(limits);
        let skin = crate::map_hair::prepare_pair_with(shaders, &skin_contracts()?, &target, (A::ActorVertex4, A::ActorSkin152), Some(skin_null_fixtures()?))
            .map_err(|e| bad(format!("skin pair: {e}")))?;
        let (lut, sha) = prepare_lookup(shaders, limits)?;
        let receipt = json!({
            "skin": {"pair": "ActorVertex4 + ActorSkin152 (vs_models_v-4 + ps_models_p SKIN_LIGHTING1/FRESNEL1)", "vs": skin.vertex.identity().payload_sha256, "ps": skin.fragment.identity().payload_sha256},
            "lut": {"program": "cs_skin_preintegrate_c-0", "dxbc": sha, "payload": lut.identity().payload_bytes_sha256, /* the stored digest */ "kind": lut.payload().kind(), "size": [LUT_SIZE, LUT_SIZE], "format": "Rgba8Unorm", "groups": [LUT_GROUPS, LUT_GROUPS, 1], "constants": "none declared"},
            "null_images": "sealed actor177 ActorSkin152 set (t20-24, t30-33, t39, t40, t44-48)",
            "policies": [SHADOW_LABEL, "lookup generated at actor load on the host device"],
            "contracts": "embedded map_skin_contracts.json + map_hair_contracts.json (ActorVertex4)",
            "version_warnings": version_warnings,
            "prepare_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Self { skin, lut, receipt })
    }
}

#[cfg(feature = "map-shadow")]
pub(crate) fn prepare_lookup(shaders: &HairShaders, limits: &wgpu::Limits) -> Result<(d2r_shader_iridia::PreparedShader,String)> {
        let cs = shaders.extract(LUT_SOURCE, d2r_shader_iridia::Stage::Compute)?;
        let sha = cs.identity().dxbc_sha256.clone();
        let mut ct = crate::map_hair::ActorHairPrograms::target(limits);
        ct.compute = Some(d2r_shader_iridia::ComputeLimits {
            max_invocations_per_workgroup: limits.max_compute_invocations_per_workgroup,
            max_workgroup_size: [limits.max_compute_workgroup_size_x, limits.max_compute_workgroup_size_y, limits.max_compute_workgroup_size_z],
            max_workgroup_storage_size: limits.max_compute_workgroup_storage_size as u64,
        });
        let dir = crate::actor_prepare_cache::current();
        let lut = crate::actor_prepare_cache::compute(dir.as_deref(), LUT_PROFILE, &cs, json!({"caller": lut_contract(), "target": ct}), || {
            let p = d2r_shader_iridia::prepare_controlled_compute(LUT_PROFILE, &cs, &lut_contract(), &ct)?;
            p.validate_artifact()?;
            Ok(p)
        })
        .map_err(bad)?;
        Ok((lut, sha))
}

/// The "Preintegrated Skin" lookup from the original compute: one dispatch of 32 x 32 x 1
/// groups into a 256 x 256 RGBA8 texture (no constants, no inputs).
#[cfg(feature = "map-shadow")]
pub fn skin_lut(device: &wgpu::Device, queue: &wgpu::Queue, programs: &SkinPrograms) -> Result<wgpu::Texture> {
    render_lookup(device,queue,&programs.lut)
}

/// The lookup image of one prepared compute per device, rendered once and
/// shared (it has no inputs), so a surface rebind neither compiles nor dispatches it again.
/// Kept in the owner's device caches (released with the device's owner).
#[cfg(feature = "map-shadow")]
#[derive(Default)]
struct Lookups(std::sync::Mutex<std::collections::HashMap<String, wgpu::Texture>>);

#[cfg(feature = "map-shadow")]
pub(crate) fn shared_lookup(owner: &crate::precise_stage::PreciseOwner, s: &d2r_shader_iridia::PreparedShader) -> Result<wgpu::Texture> {
    let key = s.identity().payload_sha256.clone();
    let cache = owner.caches().get::<Lookups>();
    if let Some(found) = cache.0.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
        return Ok(found.clone());
    }
    let image = render_lookup(owner.device(), owner.queue(), s)?;
    Ok(cache.0.lock().unwrap_or_else(|p| p.into_inner()).entry(key).or_insert(image).clone())
}

#[cfg(feature = "map-shadow")]
pub(crate) fn render_lookup(device: &wgpu::Device, queue: &wgpu::Queue, s: &d2r_shader_iridia::PreparedShader) -> Result<wgpu::Texture> {
    use d2r_shader_iridia::shader_payload::ShaderPayload;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let source = match s.payload() {
        ShaderPayload::ControlledSpirv { words, .. } => wgpu::ShaderSource::SpirV(std::borrow::Cow::Borrowed(words)),
        ShaderPayload::Wgsl { .. } => wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(s.wgsl().map_err(bad)?)),
        _ => return Err(bad("skin lookup compute payload")),
    };
    let module = crate::shader_checks::game_module(&device, wgpu::ShaderModuleDescriptor { label: Some("1138 original cs_skin_preintegrate_c-0"), source });
    let empty = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("1138 skin lookup unused group"), entries: &[] });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("1138 skin lookup u4"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 100,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: wgpu::TextureFormat::Rgba8Unorm, view_dimension: wgpu::TextureViewDimension::D2 },
            count: None,
        }],
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("1138 skin lookup"), bind_group_layouts: &[Some(&empty), Some(&empty), Some(&layout)], immediate_size: 0 });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("1138 original cs_skin_preintegrate_c-0"),
        layout: Some(&pl),
        module: &module,
        entry_point: Some(s.entry_point().map_err(bad)?),
        compilation_options: Default::default(),
        cache: None,
    });
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("1138 Preintegrated Skin 256^2 RGBA8"),
        size: wgpu::Extent3d { width: LUT_SIZE, height: LUT_SIZE, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
        texture_binding_view_dimension: None,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let empty_group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1138 skin lookup unused"), layout: &empty, entries: &[] });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("1138 skin lookup u4"),
        layout: &layout,
        entries: &[wgpu::BindGroupEntry { binding: 100, resource: wgpu::BindingResource::TextureView(&view) }],
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("1138 skin lookup") });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("1138 original skin lookup"), timestamp_writes: None });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &empty_group, &[]);
        pass.set_bind_group(1, &empty_group, &[]);
        pass.set_bind_group(2, &group, &[]);
        pass.dispatch_workgroups(LUT_GROUPS, LUT_GROUPS, 1);
    }
    queue.submit([encoder.finish()]);
    if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
        return Err(bad(format!("skin lookup compute validation: {e}")));
    }
    Ok(tex)
}

/// Root's exact label for the null cascade inputs (a known difference, not a result).
pub const SHADOW_LABEL: &str = "no cascade shadow on skin (sealed skin null set)";
/// Label of the PS CB2 colourisation rows (host policy, not original behaviour).
pub const COLOURISATION_LABEL: &str = "no colourisation identity (native uploader UNPROVED)";
pub const SKIN_TECHNIQUE: &str = "VariantMaterial";
/// Maps of an ActorSkin152 group: t10/t11/t12/t13/t15 (retained caller export).
pub const SKIN_MAPS: [(u32, &str); 5] = [(10, "AlbedoTexture"), (11, "NormalTexture"), (12, "ORMTexture"), (13, "MaskTexture"), (15, "ThicknessTexture")];
/// PS CB2 rows 0..17: three blocks of colorAdjustment (0,0,0,1), hue/saturation rows 0,
/// colorTint (1,1,1,0) (face packet builder; [`COLOURISATION_LABEL`]).
pub const COLOURISATION_IDENTITY: [f32; 72] = {
    let mut v = [0f32; 72];
    let mut b = 0;
    while b < 3 {
        v[b * 24 + 3] = 1.;
        v[b * 24 + 20] = 1.;
        v[b * 24 + 21] = 1.;
        v[b * 24 + 22] = 1.;
        b += 1;
    }
    v
};
/// PS CB2 of the skin draw: the steady root16 of `first_bank` (as the Standard actor path)
/// with rows 0..17 = [`COLOURISATION_IDENTITY`] and row 20.x = the bank's light mask without
/// bit 16 (decal receiver off, UNRESOLVED). face: the player bank carries mask 5 (no
/// unit light) and the character adjustment rows 18/19.
pub fn skin_root16(first_bank: &[u8]) -> Result<Vec<u8>> {
    surface_root16(first_bank, false)
}

fn surface_root16(first_bank: &[u8], authored_palette: bool) -> Result<Vec<u8>> {
    crate::need(first_bank.len() == crate::map_terrain::BANK_BYTES, "whole28 bank")?;
    let mut r = crate::map_standard::steady_state_root16(&first_bank[16 * 1536..17 * 1536]);
    crate::need(r.len() == 1536, "root16 1536 bytes")?;
    if !authored_palette {
        for (i, f) in COLOURISATION_IDENTITY.iter().enumerate() {
            r[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
        }
    }
    let mask = u32::from_le_bytes(r[20 * 16..20 * 16 + 4].try_into().unwrap()) & !16;
    r[20 * 16..20 * 16 + 4].copy_from_slice(&mask.to_le_bytes());
    Ok(r)
}

/// The SkinShading facts of a VariantMaterial group (selected when the value is not 0).
#[derive(Clone, Debug, PartialEq)]
pub struct SkinMaterial {
    pub skin_shading: f32,
    pub kind: u32,
}
/// The `VariantMaterial` group material `material` of mesh `mesh` with `SkinShading` != 0;
/// `None` for any other material (the Standard substitution of map_actor keeps it).
pub fn skin_material(model: &[u8], mesh: &str, material: u32) -> Result<Option<SkinMaterial>> {
    use d2r_assets::gr2::Reader;
    let e = |x: d2r_assets::Error| bad(format!("model material: {}", x.0));
    let mut r = Reader::new(model).map_err(e)?;
    let root = r.root();
    let f = r.find(root, "Meshes").map_err(e)?;
    let mut found = None;
    for node in r.array(f).map_err(e)? {
        let f = r.find(node, "Name").map_err(e)?;
        if r.string(f).map_err(e)? != mesh {
            continue;
        }
        crate::need(found.is_none(), "unique original mesh name")?;
        crate::need(r.has(node, "MaterialBindings").map_err(e)?, "mesh has material bindings")?;
        let f = r.find(node, "MaterialBindings").map_err(e)?;
        let bindings = r.array(f).map_err(e)?;
        let b = *bindings.get(material as usize).ok_or_else(|| bad("material index outside the bindings"))?;
        let f = r.find(b, "Material").map_err(e)?;
        let m = r.object(f).map_err(e)?;
        let mut out = None;
        if m.data.valid() && m.type_ref.valid() && r.has(m, "ExtendedData").map_err(e)? {
            let f = r.find(m, "ExtendedData").map_err(e)?;
            let x = r.object(f).map_err(e)?;
            if x.data.valid() && x.type_ref.valid() && r.has(x, "technique").map_err(e)? && r.has(x, "SkinShading").map_err(e)? {
                let t = r.find(x, "technique").map_err(e)?;
                let technique = if t.member.kind == 8 { r.string(t).map_err(e)? } else { String::new() };
                let f = r.find(x, "SkinShading").map_err(e)?;
                let kind = f.member.kind;
                let v = r.number(f, 0).map_err(e)?;
                if technique == SKIN_TECHNIQUE && v != 0. {
                    out = Some(SkinMaterial { skin_shading: v, kind });
                }
            }
        }
        found = Some(out);
    }
    found.ok_or_else(|| bad(format!("mesh {mesh} absent from the original model")))
}
/// The skin maps a group lacks (empty = drawable by the skin program).
pub fn skin_maps_missing(maps: &d2r_assets::model::TextureMaps) -> Vec<&'static str> {
    SKIN_MAPS.iter().map(|(_, n)| *n).filter(|n| !maps.contains_key(*n)).collect()
}

/// One skin material group of a mesh (also kept in the Standard body as the fallback).
// Clone for ActorSet::with_clips (a set that adds clips shares its meshes)
#[derive(Clone)]
pub struct SkinGroup {
    pub first_index: u32,
    pub index_count: u32,
    pub material_name: String,
    pub maps: d2r_assets::model::TextureMaps,
    pub material: SkinMaterial,
}
/// One original skin mesh: unchanged raw28 rows, indices, palette, groups.
// Clone for ActorSet::with_clips (a set that adds clips shares its meshes)
#[derive(Clone)]
pub struct SkinMesh {
    pub name: String,
    pub raw28: Vec<u8>,
    pub indices: Vec<u32>,
    pub palette: Vec<u32>,
    pub groups: Vec<SkinGroup>,
    pub raw_facts: Value,
    /// Index of the same mesh in the actor's Standard body meshes (its fallback draws).
    pub body_mesh: usize,
    /// True when this mesh belongs to the actor's `rarm` unit part.
    pub is_rarm: bool,
}
impl SkinMesh {
    /// Checks the raw28 rows against the decoded model ([`crate::map_hair::check_raw28`]).
    /// `body_mesh`: the index this mesh takes in the Standard body (mesh names can repeat
    /// across model components, so the fallback draws are matched by index, not by name).
    pub fn new(raw: &d2r_assets::vertex::RawVertexStream, mesh: &d2r_assets::model::Mesh, palette: &[u32], groups: Vec<SkinGroup>, body_mesh: usize) -> Result<Self> {
        let raw_facts = crate::map_hair::check_raw28(raw, mesh)?;
        Ok(Self { name: mesh.name.clone(), raw28: raw.bytes().to_vec(), indices: mesh.indices.clone(), palette: palette.to_vec(), groups, raw_facts, body_mesh, is_rarm: false })
    }
}
/// The Standard body draws (body mesh index, first index) the skin replaces while bound.
pub fn body_skip(meshes: &[SkinMesh]) -> Vec<(usize, u32)> {
    meshes.iter().flat_map(|m| m.groups.iter().map(move |g| (m.body_mesh, g.first_index))).collect()
}

#[cfg(feature = "map-shadow")]
struct SkinDraw {
    first: u32,
    count: u32,
    entries: Vec<(u32, crate::map_hair::Res)>,
    /// None for a fragment program without resources (Ghostly layer depth, ps_models_shadows_p key 0).
    ps: Option<wgpu::BindGroup>,
}
#[cfg(feature = "map-shadow")]
struct SkinMeshGpu {
    body_mesh: usize,
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    palette: wgpu::Buffer,
    bones: Vec<u32>,
    vs: wgpu::BindGroup,
    draws: Vec<SkinDraw>,
}
/// Donor environment images of the skin PS: t34 (cube) and t37 (bindings 66/69).
pub const DONOR_SLOTS: [u32; 2] = [34, 37];

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum SurfacePass {
    PlayerSkin, MonsterSkin, CutoutDepth(f32), CutoutColour,
    Ghost(crate::map_ghostly::Pass, crate::map_ghostly::Material),
}

#[cfg(feature = "map-shadow")]
/// The pipeline state a surface pass selects (everything of the pipeline except the programs).
#[derive(Clone, Debug, PartialEq)]
struct SurfaceState {
    depth_only: bool,
    depth_pair_vertex: bool,
    targets: Vec<Option<wgpu::ColorTargetState>>,
    cull_back: bool,
    equal: bool,
    depth_write: bool,
    compare: wgpu::CompareFunction,
    marks_unit: bool,
}

fn surface_state(pass: SurfacePass) -> SurfaceState {
    use crate::map_ghostly::Pass as Ghost;
    let depth_only = matches!(pass, SurfacePass::CutoutDepth(_) | SurfacePass::Ghost(Ghost::Depth, _));
    let targets = match pass {
        SurfacePass::Ghost(kind, _) => kind.targets(),
        _ => crate::formats::opaque_formats().map(|format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: if depth_only { wgpu::ColorWrites::empty() } else { wgpu::ColorWrites::ALL } })).to_vec(),
    };
    let equal = matches!(pass, SurfacePass::CutoutColour | SurfacePass::Ghost(Ghost::Weighted, _));
    SurfaceState {
        depth_only,
        depth_pair_vertex: depth_only || pass == SurfacePass::CutoutColour || matches!(pass, SurfacePass::Ghost(..)),
        targets,
        cull_back: match pass { SurfacePass::Ghost(_, material) => !material.double_sided, _ => pass == SurfacePass::MonsterSkin },
        equal,
        depth_write: !equal && !matches!(pass, SurfacePass::Ghost(Ghost::Dither, _)),
        marks_unit: matches!(pass, SurfacePass::PlayerSkin | SurfacePass::MonsterSkin | SurfacePass::CutoutDepth(_)),
        compare: if equal { wgpu::CompareFunction::Equal } else if matches!(pass, SurfacePass::Ghost(..)) { wgpu::CompareFunction::Greater } else { crate::map_terrain::HOST_DEPTH.compare() },
    }
}

/// One compiled surface pipeline: the stage payloads, layout objects, pipeline and summary.
#[derive(Clone)]
pub(crate) struct SurfaceCompiled {
    pub vs: crate::precise_stage::StagePayload,
    pub fs: crate::precise_stage::StagePayload,
    pub obj: crate::precise_stage::PreciseLayoutObjects,
    pub pipeline: wgpu::RenderPipeline,
    pub summary: Value,
}

type SurfaceKey = (String, String, String);
/// The compiled surface pipelines of one device, in its owner's device caches.
#[derive(Default)]
struct SurfacePipelines(std::sync::Mutex<std::collections::HashMap<SurfaceKey, SurfaceCompiled>>);

fn surface_key(program: &d2r_shader_iridia::PreparedGraphics, pass: SurfacePass) -> SurfaceKey {
    (program.vertex.identity().payload_sha256.clone(), program.fragment.identity().payload_sha256.clone(), format!("{:?}", surface_state(pass)))
}

/// The module pair and pipeline of a surface pass. ghostfreeze: compiled once per device,
/// programs and pipeline state, then shared (wgpu handles are reference counted), so a Ghostly
/// or Zombie surface rebind does not compile its modules or pipelines again; a worker thread
/// may fill the cache ahead of the frame thread.
pub(crate) fn surface_pipeline(owner: &crate::precise_stage::PreciseOwner, program: &d2r_shader_iridia::PreparedGraphics, pass: SurfacePass)
    -> Result<(crate::precise_stage::StagePayload, crate::precise_stage::StagePayload, crate::precise_stage::PreciseLayoutObjects, wgpu::RenderPipeline, Value)> {
    let key = surface_key(program, pass);
    let cache = owner.caches().get::<SurfacePipelines>();
    let found = cache.0.lock().unwrap_or_else(|p| p.into_inner()).get(&key).cloned();
    let compiled = match found {
        Some(compiled) => compiled,
        None => {
            let compiled = compile_surface_pipeline(owner, program, pass)?;
            cache.0.lock().unwrap_or_else(|p| p.into_inner()).entry(key).or_insert(compiled).clone()
        }
    };
    Ok((compiled.vs, compiled.fs, compiled.obj, compiled.pipeline, compiled.summary))
}

fn compile_surface_pipeline(owner: &crate::precise_stage::PreciseOwner, program: &d2r_shader_iridia::PreparedGraphics, pass: SurfacePass) -> Result<SurfaceCompiled> {
    use crate::{map_hair::RAW28, precise_stage as ps};
    let device = owner.device();
    let state = surface_state(pass);
    // Its own scope: a cached pipeline must be valid wherever it is reused.
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let vs = ps::StagePayload::from_shader_payload(program.vertex.payload())?;
    let fs = ps::StagePayload::from_shader_payload(program.fragment.payload())?;
    let vs = vs.for_depth_pair(owner, state.depth_pair_vertex)?;
    let mods = ps::create_pair(owner, &vs, &fs)?;
    let obj = mods.layout.create(device, "skinned actor material");
    let formats = [wgpu::VertexFormat::Snorm16x4, wgpu::VertexFormat::Unorm8x4, wgpu::VertexFormat::Uint8x4, wgpu::VertexFormat::Snorm8x4, wgpu::VertexFormat::Snorm8x4, wgpu::VertexFormat::Float16x2];
    let attrs: Vec<wgpu::VertexAttribute> =
        RAW28.iter().zip(formats).enumerate().map(|(i, ((off, ..), format))| wgpu::VertexAttribute { format, offset: *off as u64, shader_location: i as u32 }).collect();
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("skinned actor material pass"),
        layout: Some(&obj.pipeline_layout),
        vertex: wgpu::VertexState {
            module: &mods.vertex.module,
            entry_point: Some(&mods.vertex.entry),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 28, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
        },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Ccw, cull_mode: state.cull_back.then_some(wgpu::Face::Back), ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: crate::scene_marks::scene_depth_format(device),
            depth_write_enabled: Some(state.depth_write),
            depth_compare: Some(state.compare),
            stencil: if state.marks_unit { crate::scene_marks::marks_units(crate::scene_marks::scene_depth_format(device)) } else { Default::default() },
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module: &mods.fragment.module, entry_point: Some(&mods.fragment.entry), compilation_options: Default::default(), targets: &state.targets }),
        multiview_mask: None,
        cache: None,
    });

    if let Some(error) = crate::map_terrain::pollster_block(scope.pop()) {
        return Err(bad(format!("surface pipeline validation: {error}")));
    }
    let summary = json!({"vertex": mods.vertex.summary(), "fragment": mods.fragment.summary()});
    Ok(SurfaceCompiled { vs: vs.into_owned(), fs, obj, pipeline, summary })
}

/// GPU side of the player's skin groups (one actor; the original skin pair and lookup).
#[cfg(feature = "map-shadow")]
pub struct SkinGpu {
    pipeline: wgpu::RenderPipeline,
    ps_layout: Option<wgpu::BindGroupLayout>,
    meshes: Vec<SkinMeshGpu>,
    roots: Vec<wgpu::Buffer>,
    ps2: wgpu::Buffer,
    ps2_rarm: Option<wgpu::Buffer>,
    warlock_effects: Option<(d2r_assets::warlock_effects::ModelEffects, u32)>,
    /// Optional Fresnel skin sub-pass covering only Warlock `rarm` skin groups so face/head/larm
    /// keep live `t40` spot-shadow reception on the base skin pipeline.
    pub(crate) warlock_rarm: Option<Box<SkinGpu>>,
    pub(crate) warlock_rarm_active: bool,
    ps4: wgpu::Buffer,
    donor_ps6: Option<wgpu::Buffer>,
    _static: Vec<wgpu::Buffer>,
    _images: Vec<wgpu::Texture>,
    previous: Option<Vec<[f32; 16]>>,
    pass: SurfacePass,
    /// (body mesh index, first index) of every skin group: the Standard body skips these draws.
    pub covers: Vec<(usize, u32)>,
    pub receipt: Value,
}
#[cfg(feature = "map-shadow")]
pub(crate) fn upload_surface_mesh(device: &wgpu::Device, m: &SkinMesh) -> (wgpu::Buffer, wgpu::Buffer) {
    use wgpu::util::DeviceExt;
    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1138 skin raw28"), contents: &m.raw28, usage: wgpu::BufferUsages::VERTEX });
    let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1138 skin u32 indices"), contents: &m.indices.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>(), usage: wgpu::BufferUsages::INDEX });
    (vb, ib)
}

#[cfg(feature = "map-shadow")]
impl SkinGpu {
    /// `views`: the actor's uploaded original textures (skin maps included); `lights`: the
    /// host light grid buffers (t4/t5/t8); `first_bank`: the setter's first bank (steady
    /// root16); `donor_images`: the donor window's environment images (t34/t37 used).
    #[allow(clippy::too_many_arguments)]
    pub fn bind(
        owner: &crate::precise_stage::PreciseOwner,
        root: &std::path::Path,
        programs: &SkinPrograms,
        meshes: &[SkinMesh],
        views: &[(String, wgpu::TextureView)],
        lights: &[wgpu::Buffer; 3],
        first_bank: &[u8],
        donor_images: &[(u32, wgpu::TextureView)],
    ) -> Result<Self> {
        let lut = skin_lut(owner.device(), owner.queue(), programs)?;
        let mut gpu = Self::bind_surface(owner, root, &programs.skin, Some(lut), SurfacePass::PlayerSkin, meshes, views, lights, first_bank, donor_images, None)?;
        gpu.receipt["programs"] = programs.receipt.clone();
        Ok(gpu)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind_surface(owner: &crate::precise_stage::PreciseOwner, root: &std::path::Path,
        program: &d2r_shader_iridia::PreparedGraphics, lut: Option<wgpu::Texture>, pass: SurfacePass, meshes: &[SkinMesh],
        views: &[(String,wgpu::TextureView)], lights: &[wgpu::Buffer;3], first_bank: &[u8], donor_images: &[(u32,wgpu::TextureView)], shadows: Option<crate::map_standard::StandardShadows<'_>>) -> Result<Self> {
        Self::bind_surface_with_warlock(owner, root, program, lut, pass, meshes, views, lights, first_bank, donor_images, shadows, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind_surface_geometry(owner: &crate::precise_stage::PreciseOwner, root: &std::path::Path,
        program: &d2r_shader_iridia::PreparedGraphics, lut: Option<wgpu::Texture>, pass: SurfacePass, meshes: &[SkinMesh],
        views: &[(String,wgpu::TextureView)], lights: &[wgpu::Buffer;3], first_bank: &[u8], donor_images: &[(u32,wgpu::TextureView)], shadows: Option<crate::map_standard::StandardShadows<'_>>,
        geometry: Option<&std::collections::BTreeMap<usize, (wgpu::Buffer, wgpu::Buffer)>>) -> Result<Self> {
        Self::bind_surface_with_warlock(owner, root, program, lut, pass, meshes, views, lights, first_bank, donor_images, shadows, geometry, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind_surface_with_warlock(owner: &crate::precise_stage::PreciseOwner, root: &std::path::Path,
        program: &d2r_shader_iridia::PreparedGraphics, lut: Option<wgpu::Texture>, pass: SurfacePass, meshes: &[SkinMesh],
        views: &[(String,wgpu::TextureView)], lights: &[wgpu::Buffer;3], first_bank: &[u8], donor_images: &[(u32,wgpu::TextureView)], shadows: Option<crate::map_standard::StandardShadows<'_>>,
        geometry: Option<&std::collections::BTreeMap<usize, (wgpu::Buffer, wgpu::Buffer)>>,
        warlock: Option<(&d2r_assets::warlock_effects::ModelEffects, u32, &crate::warlock_gpu::WarlockEffectTextures)>) -> Result<Self> {
        use crate::map_hair::{HAIR_ROOTS, PALETTE_BYTES, Res, compare_sites, table_sampler};
        use crate::need;
        use crate::precise_stage as ps;
        use wgpu::util::DeviceExt;
        let device = owner.device();
        let queue = owner.queue();
        need(first_bank.len() == crate::map_terrain::BANK_BYTES, "whole28 bank")?;
        need(!meshes.is_empty(), "skin meshes")?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let table = crate::map_environment::original_sampler_table(root)?;
        let (vs, fs, obj, pipeline, mut pipeline_summary) = surface_pipeline(owner, program, pass)?;

        // Static CBs (bank roots written per frame by `stage`).
        let uniform = |label: &str, bytes: &[u8]| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: bytes, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        let roots: Vec<wgpu::Buffer> = HAIR_ROOTS.iter().map(|(n, r)| uniform(n, &first_bank[r * 1536..(r + 1) * 1536])).collect();
        let mut base_r16 = skin_root16(first_bank)?;
        if warlock.is_some() {
            d2r_assets::warlock_effects::write_cb2_slice(&mut base_r16, None, d2r_assets::warlock_effects::ModelRole::Disabled, None).map_err(bad)?;
        }
        let ps2 = uniform("skin PS CB2", &base_r16);
        let ps2_rarm = if let Some((def, mask_channel, _)) = warlock {
            let mut rarm_r16 = base_r16.clone();
            let role = if crate::warlock_gpu::fresnel_enabled() {
                d2r_assets::warlock_effects::ModelRole::Arm { mask_channel }
            } else {
                d2r_assets::warlock_effects::ModelRole::Disabled
            };
            d2r_assets::warlock_effects::write_cb2_slice(&mut rarm_r16, Some(def), role, None).map_err(bad)?;
            Some(uniform("skin PS CB2 (warlock rarm)", &rarm_r16))
        } else {
            None
        };
        let ps4 = uniform("1138 skin PS CB4 (donor source root 18)", &[0u8; 1536]);
        let donor_ps6 = shadows.is_none().then(|| uniform("1138 skin PS CB6 (donor source root 20)", &[0u8; 1536]));
        let ps6 = shadows.map(|shadow| shadow.spot_matrices).or(donor_ps6.as_ref()).expect("material CB6");
        let draw_word = uniform("1138 skin draw base 0", &d2r_shader::draw::uniform_bytes(0));

        // Samplers of the original table, by register (the hair rule for null-projected compares).
        let sampler_base = if pass == SurfacePass::PlayerSkin {128} else {96};
        let sites = compare_sites(fs.module());
        let mut samplers: Vec<(usize, wgpu::Sampler)> = vec![];
        let mut sampler_facts = vec![];
        for b in fs.bindings() {
            let ps::BindingKind::Sampler { comparison } = b.kind else { continue };
            let reg = (b.binding - sampler_base) as usize;
            if samplers.iter().any(|(r, _)| *r == reg) {
                continue;
            }
            let s = table.get(reg).ok_or_else(|| bad(format!("sampler s{reg} outside the original table")))?;
            let original_compare = s.filter & 0x80 != 0;
            let consumes_depth = sites.get(format!("1:{}", b.binding)).is_some()
                || sites.get("indirect").is_some() || sites.get("unbound").is_some();
            need(!(original_compare && !comparison) || !consumes_depth, &format!("s{reg}: original comparison sampler declared plain while it has a depth-compare site"))?;
            need(!comparison || original_compare, &format!("s{reg}: the stage compares but the original entry is not a comparison sampler"))?;
            let (sampler, mut fact) = table_sampler(device, s, comparison)?;
            if original_compare && !comparison {
                fact["status"] = json!("original comparison sampler; the prepared PS has 0 depth-compare sites for this sampler (null-projected), bound plain with the original filter/address/border");
            }
            samplers.push((reg, sampler));
            sampler_facts.push(fact);
        }

        // Sealed null-SRV slots: a 1x1 zero image of the declared kind (D3D12 null SRV reads 0).
        let mut fixture_bindings: Vec<u32> = if pass == SurfacePass::PlayerSkin {
            skin_null_fixtures()?.iter().map(|f| f["binding"].as_u64().map(|b| b as u32).ok_or_else(|| bad("null fixture binding"))).collect::<Result<_>>()?
        } else {
            [20,21,22,23,24,30,31,32,33,39,40,41,44,45,46,47,48].map(|s|s+32).to_vec()
        };
        if warlock.is_some() {
            fixture_bindings.retain(|b| !(52..=56).contains(b));
        }
        let mut images: Vec<wgpu::Texture> = vec![];
        let mut zero: Vec<((ps::TexDim, bool), wgpu::TextureView)> = vec![];
        for r in fs.bindings() {
            let ps::BindingKind::Texture { dim, sample, multisampled } = r.kind else { continue };
            if !fixture_bindings.contains(&r.binding) {
                continue;
            }
            need(!multisampled && matches!(sample, ps::SampleKind::Depth | ps::SampleKind::Float { .. }), "null fixture image kind")?;
            let key = (dim, sample == ps::SampleKind::Depth);
            if zero.iter().any(|(k, _)| *k == key) {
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
            let size = wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: layers };
            let t = device.create_texture(&wgpu::TextureDescriptor { label: Some("1138 skin null-SRV zero image"), size, mip_level_count: 1, sample_count: 1, dimension: tdim, format, usage, texture_binding_view_dimension: None, view_formats: &[] });
            if !key.1 {
                queue.write_texture(t.as_image_copy(), &vec![0u8; 8 * layers as usize], wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(8), rows_per_image: Some(1) }, size);
            }
            zero.push((key, t.create_view(&wgpu::TextureViewDescriptor { label: Some("1138 skin null-SRV zero view"), dimension: Some(vdim), ..Default::default() })));
            images.push(t);
        }
        let lut_view = lut.as_ref().map(|t|t.create_view(&wgpu::TextureViewDescriptor::default()));
        images.extend(lut);
        let view = |path: &str| -> Result<&wgpu::TextureView> { views.iter().find(|(p, _)| p == path).map(|(_, v)| v).ok_or_else(|| bad(format!("uploaded {path}"))) };

        let mut gpu_meshes = vec![];
        let mut bound = vec![];
        let mut covers = vec![];
        for m in meshes {
            let (vb, ib) = if let Some(shared) = geometry {
                shared.get(&m.body_mesh).cloned().ok_or_else(|| bad("missing Ghostly mesh buffers"))?
            } else {
                upload_surface_mesh(device, m)
            };
            let palette = uniform("1138 skin CB2 palette", &vec![0u8; PALETTE_BYTES]);
            let mut e = vec![];
            for r in vs.bindings() {
                need(r.group == 0, "VS bindings in group 0")?;
                let resource = match r.binding {
                    0 => roots[0].as_entire_binding(),
                    2 => palette.as_entire_binding(),
                    3 => roots[1].as_entire_binding(),
                    127 => draw_word.as_entire_binding(),
                    b => return Err(bad(format!("unbound skin VS binding {b}"))),
                };
                e.push(wgpu::BindGroupEntry { binding: r.binding, resource });
            }
            let vs_group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1138 skin VS"), layout: &obj.bind_group_layouts[0], entries: &e });
            let mut draws = vec![];
            for g in &m.groups {
                let mut entries = vec![];
                for r in fs.bindings() {
                    need(r.group == 1, "PS bindings in group 1")?;
                    let resource = match (r.binding, r.kind) {
                        (0, _) => Res::Buffer(roots[2].clone()),
                        (1, _) => Res::Buffer(roots[3].clone()),
                        (2, _) => Res::Buffer(if m.is_rarm { ps2_rarm.as_ref().unwrap_or(&ps2).clone() } else { ps2.clone() }),
                        (3, _) => Res::Buffer(roots[4].clone()),
                        (4, _) => Res::Buffer(ps4.clone()),
                        (6, _) => Res::Buffer(ps6.clone()),
                        (10, _) => Res::Buffer(roots[5].clone()),
                        (36, _) => Res::Buffer(lights[0].clone()),
                        (37, _) => Res::Buffer(lights[1].clone()),
                        (40, _) => Res::Buffer(lights[2].clone()),
                        (72, ps::BindingKind::Texture { .. }) if shadows.is_some() => Res::View(shadows.unwrap().spots.clone()),
                        (48, ps::BindingKind::Texture { .. }) => Res::View(lut_view.clone().ok_or_else(||bad("missing preintegrated skin LUT"))?),
                        (b @ 52..=56, ps::BindingKind::Texture { .. }) if warlock.is_some() => {
                            let (_, _, textures) = warlock.unwrap();
                            let v = textures.view_for_slot(b - 32, 0x200, &g.material_name).ok_or_else(|| bad(format!("warlock skin texture t{}", b - 32)))?;
                            Res::View(v.clone())
                        }
                        (b @ (42 | 43 | 44 | 45 | 47), _) => {
                            let name = SKIN_MAPS.iter().find(|(s, _)| *s == b - 32).map(|(_, n)| *n).ok_or_else(|| bad("skin map slot"))?;
                            let path = g.maps.get(name).ok_or_else(|| bad(format!("{}: skin map {name}", m.name)))?;
                            Res::View(view(path)?.clone())
                        }
                        // ghostly130: the threshold maps of a Ghostly material (t14 / t17..t19)
                        (b @ (46 | 49 | 50 | 51), ps::BindingKind::Texture { .. }) if matches!(pass, SurfacePass::Ghost(..)) => {
                            let name = crate::map_ghostly::THRESHOLD_MAPS.iter().find(|(s, _)| *s == b - 32).map(|(_, n)| *n).ok_or_else(|| bad("threshold map slot"))?;
                            let path = g.maps.get(name).ok_or_else(|| bad(format!("{}: Ghostly threshold map {name}", m.name)))?;
                            Res::View(view(path)?.clone())
                        }
                        (b, ps::BindingKind::Texture { .. }) if b >= 32 && donor_images.iter().any(|(s,_)| *s == b - 32) => {
                            let v = donor_images.iter().find(|(s, _)| *s == b - 32).ok_or_else(|| bad(format!("donor image t{}", b - 32)))?;
                            Res::View(v.1.clone())
                        }
                        (b, ps::BindingKind::Sampler { .. }) => {
                            Res::Sampler(samplers.iter().find(|(r, _)| *r == (b - sampler_base) as usize).map(|(_, s)| s.clone()).ok_or_else(|| bad("sampler"))?)
                        }
                        (b, k) if fixture_bindings.contains(&b) => {
                            let ps::BindingKind::Texture { dim, sample, .. } = k else { return Err(bad(format!("null fixture binding {b} is not an image"))) };
                            Res::View(zero.iter().find(|(key, _)| *key == (dim, sample == ps::SampleKind::Depth)).map(|(_, v)| v.clone()).ok_or_else(|| bad("null fixture view"))?)
                        }
                        (b, k) => return Err(bad(format!("unbound skin PS binding {b} {k:?} (map-domain binding unresolved)"))),
                    };
                    entries.push((r.binding, resource));
                }
                let ps = obj.bind_group_layouts.get(1).map(|layout| crate::map_hair::res_group(device, layout, &entries, None, "1138 skin PS")).transpose()?;
                bound.push(json!({"mesh": m.name, "body_mesh": m.body_mesh, "first": g.first_index, "count": g.index_count, "maps": g.maps, "skin_shading": g.material.skin_shading, "kind": g.material.kind}));
                covers.push((m.body_mesh, g.first_index));
                draws.push(SkinDraw { first: g.first_index, count: g.index_count, entries, ps });
            }
            gpu_meshes.push(SkinMeshGpu { body_mesh: m.body_mesh, vb, ib, palette, bones: m.palette.clone(), vs: vs_group, draws });
        }
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("skin pipeline/bind validation: {e}")));
        }
        let list = |b: &[ps::ReceiptBinding]| -> Vec<Value> { b.iter().map(|r| json!({"group": r.group, "binding": r.binding, "kind": format!("{:?}", r.kind)})).collect() };
        let state = match pass {
            SurfacePass::PlayerSkin => "host Standard actor body state: GREATER_EQUAL (reversed), write on, cull none, FrontCCW; o0 -> HDR, o1 -> normal (original skin pass state UNRESOLVED)",
            SurfacePass::MonsterSkin => "original skin key 56; GREATER_EQUAL, depth write, back cull",
            SurfacePass::CutoutDepth(_) => "original velocity key 1; GREATER_EQUAL, depth write, two-sided, colour writes disabled",
            SurfacePass::CutoutColour => "original material key 8; EQUAL, read-only depth, two-sided",
            SurfacePass::Ghost(kind, _) => kind.label(),
        };
        pipeline_summary["state"] = json!(state);
        let mut receipt = json!({
            "programs": program.fragment.identity().payload_sha256,
            "pipeline": pipeline_summary,
            "bindings": {"vs": list(vs.bindings()), "ps": list(fs.bindings())},
            "samplers": sampler_facts,
            "cb": {"VS CB0/CB3": "bank roots 0/3", "VS CB2": "palette of pose_original skin (current; previous at entry 256)", "PS CB0/1/3/10": "bank roots 14/15/17/24",
                "PS CB2": format!("steady root16 of the first bank; rows 0-17 {COLOURISATION_LABEL}; row 20.x = frame-bank light mask without bit 16 (decal receiver off, UNRESOLVED); rewritten every frame from the frame bank"),
                "PS CB4": "donor source root 18 (zeroed by the window producer rule), as the Standard actor path (skin material row UNRESOLVED)",
                "PS CB6": "donor source root 20 (as the Standard actor path)", "t4/t5/t8": "host light grid buffers"},
            "images": {"t10/t11/t12/t13/t15": "the group's original Albedo/Normal/ORM/Mask/Thickness maps", "t16": "Preintegrated Skin from the original cs_skin_preintegrate_c-0 on the host device",
                "t34/t37": "donor window environment images (as the Standard actor path)", "null": "sealed actor177 ActorSkin152 set as 1x1 zero images"},
            "known_differences": [SHADOW_LABEL],
            "draws": bound,
        });
        if pass != SurfacePass::PlayerSkin {
            receipt["cb"]["PS CB2"] = json!("frame-bank actor palette when supplied, otherwise identity; steady AO and light mask without bit 16");
            receipt["images"] = json!({ "group_maps": "original maps at the reflected registers", "has_skin_lookup": lut_view.is_some(),
                "environment": donor_images.iter().map(|(slot, _)| slot).collect::<Vec<_>>(), "fallback": "typed zero images for unavailable stage resources" });
            if let SurfacePass::CutoutDepth(cutoff) = pass {
                receipt["cb"]["PS CB4"] = json!({ "primary_alpha_threshold": cutoff });
            }
        }
        Ok(Self {
            pipeline,
            ps_layout: obj.bind_group_layouts.get(1).cloned(),
            meshes: gpu_meshes,
            roots,
            ps2,
            ps2_rarm,
            warlock_effects: warlock.map(|(def, ch, _)| (def.clone(), ch)),
            warlock_rarm: None,
            warlock_rarm_active: false,
            ps4,
            donor_ps6,
            _static: vec![draw_word],
            _images: images,
            previous: None,
            pass,
            covers,
            receipt,
        })
    }
    /// A donor change (as the Standard actor rebind): new t34/t37 and the new first bank's root16.
    pub fn set_donor(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, first_bank: &[u8], donor_images: &[(u32, wgpu::TextureView)]) -> Result<()> {
        use crate::map_hair::Res;
        queue.write_buffer(&self.ps2, 0, &skin_root16(first_bank)?);
        for m in &mut self.meshes {
            for d in &mut m.draws {
                for (b, r) in &mut d.entries {
                    if *b >= 32 && DONOR_SLOTS.contains(&(*b - 32)) {
                        let v = donor_images.iter().find(|(s, _)| *s == *b - 32).ok_or_else(|| bad(format!("donor image t{}", *b - 32)))?;
                        *r = Res::View(v.1.clone());
                    }
                }
                d.ps = self.ps_layout.as_ref().map(|layout| crate::map_hair::res_group(device, layout, &d.entries, None, "1138 skin PS")).transpose()?;
            }
        }
        if let Some(rarm) = self.warlock_rarm.as_deref_mut() {
            rarm.set_donor(device, queue, first_bank, donor_images)?;
        }
        Ok(())
    }
    /// This frame's bank roots, donor roots 18/20 and palettes (pose skin matrices).
    pub fn stage(&mut self, queue: &wgpu::Queue, bank: &[u8], source_bank: &[u8], skin: &[[f32; 16]]) -> Result<()> {
        self.stage_surface(queue, bank, source_bank, skin, false)
    }

    pub(crate) fn stage_surface(&mut self, queue: &wgpu::Queue, bank: &[u8], source_bank: &[u8], skin: &[[f32; 16]], authored_palette: bool) -> Result<()> {
        self.stage_surface_via(&mut crate::upload::Queued(queue), bank, source_bank, skin, authored_palette)
    }
    /// [`Self::stage`] into any write sink (the player stage's belt).
    pub fn stage_via(&mut self, queue: &mut dyn crate::upload::Write, bank: &[u8], source_bank: &[u8], skin: &[[f32; 16]]) -> Result<()> {
        self.stage_surface_via_warlock(queue, bank, source_bank, skin, false, None)
    }
    /// [`Self::stage_via`] with live Warlock runtime state for `rarm` skin FRESNEL parameters.
    pub fn stage_warlock_via(
        &mut self,
        queue: &mut dyn crate::upload::Write,
        bank: &[u8],
        source_bank: &[u8],
        skin: &[[f32; 16]],
        warlock_state: Option<&d2r_assets::warlock_effects::RuntimeState>,
    ) -> Result<()> {
        self.stage_surface_via_warlock(queue, bank, source_bank, skin, false, warlock_state)
    }
    /// [`Self::stage_surface`] into any write sink.
    pub(crate) fn stage_surface_via(&mut self, queue: &mut dyn crate::upload::Write, bank: &[u8], source_bank: &[u8], skin: &[[f32; 16]], authored_palette: bool) -> Result<()> {
        self.stage_surface_via_warlock(queue, bank, source_bank, skin, authored_palette, None)
    }
    fn stage_surface_via_warlock(
        &mut self,
        queue: &mut dyn crate::upload::Write,
        bank: &[u8],
        source_bank: &[u8],
        skin: &[[f32; 16]],
        authored_palette: bool,
        warlock_state: Option<&d2r_assets::warlock_effects::RuntimeState>,
    ) -> Result<()> {
        use crate::map_hair::{HAIR_ROOTS, palette_bytes};
        let n = crate::map_terrain::BANK_BYTES;
        crate::need(bank.len() == n && source_bank.len() == n, "whole28 banks")?;
        for ((_, r), buf) in HAIR_ROOTS.iter().zip(&self.roots) {
            queue.write(buf, 0, &bank[r * 1536..(r + 1) * 1536]);
        }
        // PS CB2 follows the frame bank (player rows 18..20).
        let mut root16 = surface_root16(bank, authored_palette)?;
        if matches!(self.pass, SurfacePass::Ghost(..)) {
            root16[19 * 16 + 8..19 * 16 + 12].copy_from_slice(&crate::map_ghostly::OPACITY.to_le_bytes());
        }
        if self.warlock_effects.is_some() {
            d2r_assets::warlock_effects::write_cb2_slice(&mut root16, None, d2r_assets::warlock_effects::ModelRole::Disabled, None).map_err(bad)?;
        }
        queue.write(&self.ps2, 0, &root16);
        if let (Some(ps2_rarm), Some((def, mask_channel))) = (&self.ps2_rarm, &self.warlock_effects) {
            let mut rarm_r16 = root16.clone();
            let role = if crate::warlock_gpu::fresnel_enabled() {
                d2r_assets::warlock_effects::ModelRole::Arm { mask_channel: *mask_channel }
            } else {
                d2r_assets::warlock_effects::ModelRole::Disabled
            };
            d2r_assets::warlock_effects::write_cb2_slice(&mut rarm_r16, Some(def), role, warlock_state).map_err(bad)?;
            queue.write(ps2_rarm, 0, &rarm_r16);
        }
        match self.pass {
            SurfacePass::CutoutDepth(cutoff) => queue.write(&self.ps4, 0, &cutoff.to_le_bytes()),
            SurfacePass::Ghost(_, material) => queue.write(&self.ps4, 0, bytemuck::cast_slice(&material.block)),
            _ => queue.write(&self.ps4, 0, &source_bank[18 * 1536..19 * 1536]),
        }
        if let Some(cb) = &self.donor_ps6 { queue.write(cb, 0, &source_bank[20 * 1536..21 * 1536]); }
        self.warlock_rarm_active = self.warlock_rarm.is_some()
            && crate::warlock_gpu::fresnel_enabled()
            && warlock_state.is_none_or(|s| s.arm_fresnel_enabled && s.hand_fresnel_alpha > 0.0);
        if self.warlock_rarm_active {
            if let Some(rarm) = self.warlock_rarm.as_deref_mut() {
                rarm.stage_surface_via_warlock(queue, bank, source_bank, skin, authored_palette, warlock_state)?;
            }
        }
        let mut previous = self.previous.take().unwrap_or_else(|| skin.to_vec());
        if crate::map_actor::palette_rows() {
            // The used entries of both poses only; the rest of each 24 KB palette
            // keeps its creation zeros, so the buffer bytes equal the full palette_bytes write.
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
            previous.clear();
            previous.extend_from_slice(skin);
            self.previous = Some(previous);
            return Ok(());
        }
        for m in &self.meshes {
            crate::map_hair::write_palette(queue, &m.palette, m.bones.len(), &palette_bytes(skin, &m.bones, &previous)?);
        }
        self.previous = Some(skin.to_vec());
        Ok(())
    }
    pub(crate) fn bind_animated_materials(&mut self, device: &wgpu::Device, actor: &crate::map_actor::ActorGpu) -> Result<()> {
        for mesh in &mut self.meshes {
            for draw in &mut mesh.draws {
                let Some(buffer) = actor.animated_material(mesh.body_mesh, draw.first) else { continue };
                let Some((_, binding)) = draw.entries.iter_mut().find(|(slot, _)| *slot == 4) else { continue };
                *binding = crate::map_hair::Res::Buffer(buffer.clone());
                draw.ps = self.ps_layout.as_ref().map(|layout| crate::map_hair::res_group(device, layout, &draw.entries, None, "Ghostly animated surface")).transpose()?;
            }
        }
        Ok(())
    }

    #[cfg(feature = "map-atmosphere")]
    pub(crate) fn stage_linear_depth(&self, queue: &wgpu::Queue, target: &crate::map_assao::LinearDepthTarget<'_>) {
        queue.write_buffer(&self.roots[4], 37 * 16, target.camera_row);
        queue.write_buffer(&self.roots[5], 53 * 16, bytemuck::bytes_of(&target.range_row));
        if let Some(rarm) = self.warlock_rarm.as_deref() {
            rarm.stage_linear_depth(queue, target);
        }
    }

    /// Draw in the Standard props pass after the body (which skips [`Self::covers`]).
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.record_except(pass, &[]);
    }

    pub(crate) fn record_except(&self, pass: &mut wgpu::RenderPass<'_>, excluded: &[(usize, u32)]) {
        self.record_skin(pass, excluded, &mut ());
    }

    // Compare the retained PS entries to the actor's retained views, without
    // looking up a possibly replaced window or emitting process-local IDs.
    #[cold]
    pub(crate) fn bench_inputs(&self, donors: &[(u32, wgpu::TextureView)]) -> Value {
        use crate::map_hair::Res;
        let matches: Vec<_> = self.meshes.iter().flat_map(|m| m.draws.iter().map(move |d| {
            let same = DONOR_SLOTS.map(|slot| {
                let (_, Res::View(view)) = d.entries.iter().find(|(b, _)| *b == 32 + slot)? else { return None };
                let (_, donor) = donors.iter().find(|(s, _)| *s == slot)?;
                Some(view == donor)
            });
            (m.body_mesh, d.first, same)
        })).collect();
        json!({"donor_slots": DONOR_SLOTS, "same_view_by_mesh_first": matches,
            "retained_skin_sha256": self.previous.as_deref().map(crate::map_actor::bench_draw::matrices)})
    }

    pub(crate) fn record_skin(&self, pass: &mut wgpu::RenderPass<'_>, excluded: &[(usize, u32)], trace: &mut impl crate::map_actor::bench_draw::Draws) {
        let active_rarm = self.warlock_rarm.as_deref().filter(|_| self.warlock_rarm_active);
        pass.set_pipeline(&self.pipeline);
        for m in &self.meshes {
            pass.set_vertex_buffer(0, m.vb.slice(..));
            pass.set_index_buffer(m.ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.set_bind_group(0, &m.vs, &[]);
            for d in &m.draws {
                if excluded.contains(&(m.body_mesh, d.first))
                    || active_rarm.is_some_and(|r| r.covers.contains(&(m.body_mesh, d.first)))
                {
                    continue;
                }
                if let Some(ps) = &d.ps { pass.set_bind_group(1, ps, &[]); }
                pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
                trace.indexed("skin", m.body_mesh, d.first, d.count);
            }
        }
        if let Some(rarm) = active_rarm {
            rarm.record_skin(pass, excluded, trace);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn repo() -> std::path::PathBuf {
        std::path::PathBuf::from(std::env::var("D2R_REPO").expect("D2R_REPO"))
    }
    #[test]
    fn null_fixtures_are_the_sealed_skin_set() {
        let rows = skin_null_fixtures().unwrap();
        let set: Vec<d2r_shader_iridia::caller_projection::NullImageFixture> = rows.into_iter().map(|r| serde_json::from_value(r).unwrap()).collect();
        d2r_shader_iridia::caller_projection::CallerCapability::seal("actor177-ActorSkin152-v1", set, None).unwrap();
    }
    #[test]
    fn colourisation_identity_rows() {
        // Three blocks: colorAdjustment (0,0,0,1), four zero rows, colorTint (1,1,1,0).
        let block: [f32; 24] = [0., 0., 0., 1., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 1., 1., 1., 0.];
        for b in 0..3 {
            assert_eq!(&COLOURISATION_IDENTITY[b * 24..b * 24 + 24], &block[..]);
        }
        let mut bank = vec![0xffu8; crate::map_terrain::BANK_BYTES];
        bank[16 * 1536..17 * 1536].fill(0x3c);
        let r = skin_root16(&bank).unwrap();
        let steady = crate::map_standard::steady_state_root16(&bank[16 * 1536..17 * 1536]);
        for (i, f) in COLOURISATION_IDENTITY.iter().enumerate() {
            assert_eq!(f32::from_le_bytes(r[i * 4..i * 4 + 4].try_into().unwrap()), *f);
        }
        let mask = u32::from_le_bytes(steady[320..324].try_into().unwrap()) & !16;
        assert_eq!(&r[320..324], &mask.to_le_bytes());
        assert_eq!(&r[288..320], &steady[288..320]);
        assert_eq!(&r[324..], &steady[324..]);
        let surface = surface_root16(&bank, true).unwrap();
        assert_eq!(&surface[..288], &steady[..288]);
        assert_eq!(&surface[288..], &r[288..]);
    }
    /// CPU: the Sorceress head selects the skin program for the SkinShading 1 groups only.
    #[test]
    #[ignore = "needs the installed game: D2R_EXTRACTED=<extracted tree> --include-ignored"]
    fn sorceress_head_skin_groups() {
        use d2r_assets::source::AssetSource;
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").unwrap())).unwrap();
        let b = src.read("data/hd/character/player/sorceress/head_lod0.model").unwrap();
        let model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(b.bytes()).unwrap()).unwrap();
        let mut picked = vec![];
        for m in &model.meshes {
            for g in &m.groups {
                if let Some(s) = skin_material(b.bytes(), &m.name, g.material).unwrap() {
                    assert!(skin_maps_missing(&g.texture_maps).is_empty(), "{} maps {:?}", m.name, g.texture_maps);
                    picked.push((m.name.clone(), g.first_index, s));
                }
            }
        }
        println!("{picked:?}");
        assert!(picked.iter().any(|(n, ..)| n == "bodyCropped1_transferredShape"));
        assert!(picked.iter().all(|(n, ..)| n != "headband_meshShape"));
    }
    #[test]
    fn embedded_contract_names_t15_and_t16() {
        let c = skin_contracts().unwrap();
        let r = &c["actor"]["ActorSkin152"];
        assert_eq!(r["original"]["original_dxbc_sha256"], d2r_shader::actor::profile(d2r_shader::actor::ActorShader::ActorSkin152).dxbc_sha256);
        let regs: Vec<u64> = r["caller"]["resources"].as_array().unwrap().iter().filter(|x| x["class"] == "shader_resource").map(|x| x["register"].as_u64().unwrap()).collect();
        for t in [10, 11, 12, 13, 15, 16] {
            assert!(regs.contains(&t), "t{t}");
        }
        assert!(c["actor"]["ActorVertex4"].is_object());
    }
    #[test]
    #[ignore = "needs the retained iridia50 export (local artifacts, not in git): D2R_REPO=<repo> --include-ignored"]
    fn embedded_contract_matches_the_retained_export() {
        let s: Value = serde_json::from_str(SKIN_CONTRACTS).unwrap();
        let row = &s["actor"]["ActorSkin152"];
        let path = row["retained"]["path"].as_str().unwrap();
        let b = std::fs::read(repo().join(path)).unwrap();
        assert_eq!(d2r_shader_iridia::sha256(&b), row["retained"]["sha256"].as_str().unwrap());
        let v: Value = serde_json::from_slice(b.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&b)).unwrap();
        assert_eq!(row["caller"], v);
    }
    /// CPU: the installed containers translate (skin pair with the sealed null set; the lookup
    /// compute with its sole UAV), from the extracted tree `D2R_EXTRACTED` (asset source, else
    /// installed CASC).
    #[cfg(feature = "map-shadow")]
    #[test]
    #[ignore = "needs the installed game: D2R_EXTRACTED=<extracted tree> --include-ignored"]
    fn skin_programs_prepare_cpu() {
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").unwrap())).unwrap();
        let hair = HairShaders::read(&mut src).unwrap();
        let shaders = read_shaders(&mut src, &hair).unwrap();
        let p = SkinPrograms::prepare(&shaders, &wgpu::Limits::default()).unwrap();
        println!("{}", serde_json::to_string_pretty(&p.receipt).unwrap());
    }
}

#[cfg(all(test, feature = "map-shadow"))]
mod ghost_freeze_tests {
    use super::*;
    use crate::map_ghostly::{Material, Pass};

    #[test]
    fn surface_cache_key_is_the_pipeline_state_only() {
        // the cutout threshold and the material block are bind data, not pipeline state
        assert_eq!(format!("{:?}", surface_state(SurfacePass::CutoutDepth(0.25))), format!("{:?}", surface_state(SurfacePass::CutoutDepth(0.5))));
        let mut lit = Material::HAIR;
        lit.block = [1, 2, 3, 4];
        assert_eq!(format!("{:?}", surface_state(SurfacePass::Ghost(Pass::Weighted, lit))), format!("{:?}", surface_state(SurfacePass::Ghost(Pass::Weighted, Material::HAIR))));
        // every state difference stays a different pipeline
        let states: Vec<String> = [SurfacePass::MonsterSkin, SurfacePass::PlayerSkin, SurfacePass::CutoutDepth(0.5), SurfacePass::CutoutColour,
            SurfacePass::Ghost(Pass::Depth, Material::HAIR), SurfacePass::Ghost(Pass::Weighted, Material::HAIR), SurfacePass::Ghost(Pass::Dither, Material::HAIR)]
            .into_iter().map(|pass| format!("{:?}", surface_state(pass))).collect();
        let mut single = Material::HAIR;
        single.double_sided = false;
        let culled = format!("{:?}", surface_state(SurfacePass::Ghost(Pass::Weighted, single)));
        assert!(!states.contains(&culled));
        for (i, a) in states.iter().enumerate() {
            for b in &states[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }
}
