//! grass_clutter: the Clutter draw in the streamed-map foliage OIT pass.
//!
//! Rule (STATED, `wiki/Technical/Clutter placement.md`): a Clutter type whose material has
//! AlphaThresholdEnabled = 1 draws `vs_clutter_v` (key 1 with the model's colour stream, raw24 rows; key 0
//! without, raw20 rows) with `ps_foliage_p` key 0 and, at High and Very High, key 1. Each pass draws each part with
//! the type's placement count as instance count. The VS reads the type's records at
//! `CB0[0].x * 5184 + SV_InstanceID` of t4.
//!
//! Host form:
//! - pipeline: the generic compiler pair (`clutter_translate::translate_draw`) on the original
//!   Foliage OIT state ([`g::FoliagePipeline::new_kind`]: two Rgba16Float targets, the original
//!   blend, read-only reversed-Z depth);
//! - shared between all windows and instances: one vertex and index buffer per part (LOD0) and one
//!   texture per distinct map file (t10 Albedo, t11 Normal, t12 ORM, t13 Backscatter; a map name
//!   the material lacks binds `black4x4_alb`, as the original helper);
//! - VS CB0 = one 1536-byte root per type with `x` = the type index (the CS's type numbering);
//!   VS CB3 / CB10 = the region Foliage window's draw-0 frame roots (the same setter);
//! - PS group = the region Foliage window's draw-0 resources with t10..t13 replaced (HOST POLICY:
//!   the ClutterMaterial constant packing is UNRESOLVED; the Foliage material roots stand in);
//! - AlphaThresholdEnabled 0 parts use a vertex-only depth prepass and `ps_models_p` key 0
//!   for the opaque EQUAL pass. They do not enter weighted foliage.
//!
//! `D2R_CLUTTER=0` turns Clutter off (placement and draw).
use crate::clutter_translate as tr;
use crate::map_foliage_gpu as g;
use crate::{Error, Result};
use d2r_map::clutter_table as ct;
use d2r_map::generation::model_import as mi;
use d2r_shader_iridia::resource_contract::{CallerContract, RegisterClass, ResourceContractKind as K};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

mod blend;
mod combined;
pub use combined::CombinedClutter;
use combined::DrawRange;

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map clutter draw: {}", s.to_string()))
}

/// Foliage material map names in PS register order t10..t13.
pub const MAPS: [&str; 4] = ["AlbedoTexture", "NormalTexture", "ORMTexture", "BackscatterTexture"];
const FIRST_MAP: u32 = 10;

/// One pipeline of one vertex kind.
struct Pipe {
    pipeline: g::FoliagePipeline,
    layouts: Vec<wgpu::BindGroupLayout>,
    vertex: CallerContract,
    pixel: CallerContract,
    draw: Option<(u32, u32, u32, u32)>,
    words: Option<wgpu::Buffer>,
    /// g8: PS t41 non-filterable and s3 non-filtering in this layout ([`tblend_layout`]).
    tblend: bool,
}

struct Part {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    maps: Vec<wgpu::TextureView>,
    material_root: Option<wgpu::Buffer>,
    /// PS b4 root for
    /// alpha-tested parts after applying Environment Detail to the material threshold.
    /// Without this, `ps_alpha_threshold_velocity_p` read `cb4[0].x == 0.0` from `zero_root` or an
    /// unrelated Foliage draw-0 bank, disabling alpha clip on `_clutter_alphakit` bone ground skirts.
    alpha_threshold_root: Option<wgpu::Buffer>,
    /// Index into [`ClutterDraw::pipes`] (0 = raw20 / VS key 0, 1 = raw24 / VS key 1).
    kind: usize,
    /// Path-cached facts only. Kurast and Act I outdoors share the same weeds03 mesh.
    double_sided: bool,
    weed_blade: bool,
}

/// One placed type: its parts (LOD0) and its CB0 root.
struct Type {
    ty: u32,
    parts: Arc<[Part]>,
    cb0: wgpu::Buffer,
}

type DrawResource = (u32, RegisterClass, u32, g::BoundResource);

/// One extra original pass of one vertex kind (key 4 prepass or key 1 opaque).
struct Extra {
    pipeline: wgpu::RenderPipeline,
    layouts: Vec<wgpu::BindGroupLayout>,
    vertex: CallerContract,
    pixel: CallerContract,
    draw: Option<(u32, u32, u32, u32)>,
    words: Option<wgpu::Buffer>,
    /// g8: PS t41 non-filterable and s3 non-filtering in this layout ([`tblend_layout`]).
    tblend: bool,
    /// The same pipeline with cull BACK.
    pipeline_back: Option<wgpu::RenderPipeline>,
}

/// The ClutterMaterial constructor reads `IsDoubleSided` and stores the raster cull
/// `IsDoubleSided ? 0 : 2` (engine 2 = BACK, CCW front, row contract 968) in every pass it registers (Foliage keys
/// 4 / 1 / 2, Standard keys 1 / 4). The host drew every Clutter part with cull NONE. Parts whose material has
/// `IsDoubleSided` 0 draw with cull BACK in every Clutter pass. ON by default (root 1209, GPU g15 matches retail);
/// `D2R_CLUTTER_CULL=0` = the former cull NONE.
pub fn clutter_cull() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_CLUTTER_CULL").map_or(true, |v| v.trim() != "0");
        println!("906 CLUTTER_CULL {} (ClutterMaterial raster cull IsDoubleSided ? NONE : BACK; D2R_CLUTTER_CULL=0 = off)", if on { "on" } else { "off" });
        on
    })
}

/// Diagnostic: `D2R_CLUTTER_FACE=back` draws double-sided clutter parts with cull BACK as well, so only the
/// CCW front faces remain; `front` culls the front faces of double-sided parts instead (single-sided parts then draw
/// uncull). Unset: production culling, including the weed blade workaround.
pub fn clutter_face() -> Option<wgpu::Face> {
    static FACE: std::sync::OnceLock<Option<wgpu::Face>> = std::sync::OnceLock::new();
    *FACE.get_or_init(|| {
        let face = match std::env::var("D2R_CLUTTER_FACE").ok().as_deref().map(str::trim) {
            Some("back") => Some(wgpu::Face::Back),
            Some("front") => Some(wgpu::Face::Front),
            _ => None,
        };
        if face.is_some() {
            println!("906 CLUTTER_FACE {face:?} (double-sided clutter parts cull this face; diagnostic)");
        }
        face
    })
}

/// Empirical parity workaround for three Act I decorator meshes. Their material is
/// double-sided and the retail draw policy remains unknown. Match the normalized
/// physical path, including the selected detail level, to leave flat mats alone.
fn weed_blade(path: &str, mat: &mi::ImportedMaterial, stride: u32) -> bool {
    const DIR: &str = "data/hd/env/model/global/decorator/act1/outdoors/act1_outdoors_weeds/";
    let Some((stem, lod)) = path.strip_prefix(DIR).and_then(|name| name.rsplit_once("_lod")) else {
        return false;
    };
    matches!(stem, "weeds01" | "weeds02" | "weeds03")
        && matches!(lod, "0.model" | "1.model" | "2.model" | "3.model" | "4.model")
        && stride == 24
        && mat.material.as_deref() == Some("Weeds")
        && mat.technique.as_deref() == Some("ClutterMaterial")
        && mat.alpha_threshold_enabled == Some(1)
        && mat.grunge.is_double_sided == 1
}

fn weed_cull_enabled(setting: Option<&str>) -> bool {
    setting.map(str::trim) != Some("0")
}

fn weed_backface_culling() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = weed_cull_enabled(std::env::var("D2R_CLUTTER_WEED_BACKFACE_CULL").ok().as_deref());
        println!("D2R_CLUTTER_WEED_BACKFACE_CULL={} (Act I weed blades, 0 restores material culling)", u8::from(on));
        on
    })
}

/// The face the culling pipeline variant removes: BACK by default, or the diagnostic face.
fn clutter_part_cull_face() -> Option<wgpu::Face> {
    clutter_face().or(clutter_cull().then_some(wgpu::Face::Back))
}

/// Whether a part draws with the culling pipeline variant ([`clutter_part_cull_face`]).
fn part_culls(double_sided: bool, cull_weed: bool, material_cull: bool, face: Option<wgpu::Face>) -> bool {
    match face {
        None => material_cull && (!double_sided || cull_weed),
        Some(wgpu::Face::Back) => double_sided || material_cull,
        Some(wgpu::Face::Front) => double_sided,
    }
}

/// The domain owns the decision. Shared mesh parts never inherit the first biome's policy.
struct ClutterCulling {
    material: bool,
    face: Option<wgpu::Face>,
    weeds: bool,
}

impl ClutterCulling {
    fn new(biome: &str, material: bool, face: Option<wgpu::Face>, weed_switch: impl FnOnce() -> bool) -> Self {
        let weeds = biome == d2r_map::terrain_packet::ACT1_OUTDOORS && weed_switch();
        Self { material, face, weeds }
    }

    fn selects_variant(&self, double_sided: bool, weed_blade: bool) -> bool {
        part_culls(double_sided, self.weeds && weed_blade, self.material, self.face)
    }
}

/// A model-space transform of the vertex rows of double-sided clutter parts ([`clutter_xform`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Xform {
    /// Rotation by 180 degrees about Y: x and z of position, normal and tangent negated (det +1, winding kept).
    Turn,
    /// Mirror across the YZ plane: x of position, normal and tangent negated and the tangent handedness w negated
    /// (det -1; the index order is kept, so every triangle presents its other face, as a mirrored instance would).
    MirrorX,
}

/// Diagnostic: `D2R_CLUTTER_XFORM=turn|mirx` rewrites the vertex rows of every double-sided clutter part with
/// [`Xform`] before upload. Unset: the rows as stored. Not a retail rule; it only builds A/B frames.
pub fn clutter_xform() -> Option<Xform> {
    static X: std::sync::OnceLock<Option<Xform>> = std::sync::OnceLock::new();
    *X.get_or_init(|| {
        let x = parse_xform(std::env::var("D2R_CLUTTER_XFORM").ok().as_deref());
        if let Some(x) = x {
            println!("906 CLUTTER_XFORM {x:?} (double-sided clutter vertex rows transformed; diagnostic)");
        }
        x
    })
}

fn parse_xform(v: Option<&str>) -> Option<Xform> {
    match v.map(str::trim) {
        Some("turn") => Some(Xform::Turn),
        Some("mirx") => Some(Xform::MirrorX),
        _ => None,
    }
}

/// The vertex rows with [`Xform`] applied to the signed integer or float lanes of `Position`, `Normal` and
/// `Tangent` (BinormalInt8 / BinormalInt16 / Int8 / Int16 / Real32 / Real16). Other fields are copied.
pub fn xform_rows(raw: &mi::RawBlock, x: Xform) -> Vec<u8> {
    let mut rows = raw.bytes.clone();
    let stride = raw.stride as usize;
    if stride == 0 {
        return rows;
    }
    let lanes: &[usize] = match x {
        Xform::Turn => &[0, 2],
        Xform::MirrorX => &[0],
    };
    for f in &raw.fields {
        let width = match f.kind {
            11 | 13 => 1,
            15 | 17 | 21 => 2,
            10 => 4,
            _ => continue,
        };
        let mut negate: Vec<usize> = match f.name.as_str() {
            "Position" | "Normal" | "Tangent" => lanes.to_vec(),
            _ => continue,
        };
        if x == Xform::MirrorX && f.name == "Tangent" {
            negate.push(3);
        }
        for row in rows.chunks_exact_mut(stride) {
            for &lane in &negate {
                let at = f.offset as usize + lane * width;
                if at + width > (f.offset + f.size) as usize || at + width > row.len() {
                    continue;
                }
                let b = &mut row[at..at + width];
                match (f.kind, width) {
                    (_, 1) => b[0] = (b[0] as i8).saturating_neg() as u8,
                    (21, 2) => b[1] ^= 0x80,
                    (_, 2) => {
                        let v = i16::from_le_bytes([b[0], b[1]]).saturating_neg();
                        b.copy_from_slice(&v.to_le_bytes());
                    }
                    _ => {
                        let v = -f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                        b.copy_from_slice(&v.to_le_bytes());
                    }
                }
            }
        }
    }
    rows
}

/// weeds-re 1210 diagnostic: `D2R_CLUTTER_HIDE=weeds01,weeds02` withholds the clutter types whose model file
/// stem is listed (case-insensitive, `_lod0` ignored). Placement is unchanged; only the draws of those types are
/// skipped. Unset or empty: every placed type draws. Not a retail rule; it only builds A/B frames.
pub fn clutter_hide() -> &'static [String] {
    static LIST: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        let list = hide_list(std::env::var("D2R_CLUTTER_HIDE").ok().as_deref());
        if !list.is_empty() {
            println!("906 CLUTTER_HIDE {} (diagnostic: these clutter types are not drawn)", list.join(","));
        }
        list
    })
}

fn hide_list(v: Option<&str>) -> Vec<String> {
    v.unwrap_or("").split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect()
}

fn hidden(list: &[String], model: &str) -> bool {
    let stem = model.rsplit(['/', '\\']).next().unwrap_or(model).to_ascii_lowercase();
    let stem = stem.strip_suffix(".model").unwrap_or(&stem);
    let stem = stem.strip_suffix("_lod0").unwrap_or(stem);
    list.iter().any(|h| h == stem)
}

/// `vs_clutter_shadows_v` (key 0 raw20 / key 1 raw24, as `vs_clutter_v`).
pub const SHADOWS_VS_BIN: &str = "data/hd/shaders/vs_clutter_shadows_v.bin";
/// `ps_alpha_threshold_velocity_p` key 1 (ALPHA_THRESHOLD 1: discard albedo.a < cb4[0].x).
pub const VELOCITY_PS: (&str, u32) = ("data/hd/shaders/ps_alpha_threshold_velocity_p.bin", 1);
/// `ps_foliage_p` key 0 (ALPHA_BLEND 0), the opaque colour pass.
pub const OPAQUE_PS_KEY: u32 = 0;
/// Index of the extra passes: 0 = key 4 depth prepass, 1 = key 1 opaque colour.
pub const PREPASS: usize = 0;
pub const OPAQUE: usize = 1;
pub const STANDARD_DEPTH: usize = 2;
pub const STANDARD_COLOUR: usize = 3;
const EXTRA_PASSES: usize = 4;

/// The original ClutterMaterial (AlphaThresholdEnabled 1) registers pass key 4
/// (`clutter_shadows_v` + `alpha_threshold_velocity_p`, depth prepass), key 1 (`clutter_v` + `foliage_p` ALPHA_BLEND 0,
/// depth EQUAL, no write) and, at High or Very High, key 2 (weighted). `D2R_CLUTTER_PREPASS=0` disables 4 and 1.
pub fn extra_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::map_clutter::enabled() && std::env::var("D2R_CLUTTER_PREPASS").map_or(true, |v| v.trim() != "0");
        println!(
            "906 CLUTTER_PREPASS {} (original clutter key 4 depth prepass + key 1 opaque EQUAL after the grass, key 2 weighted pass at High and Very High)",
            if on { "on" } else { "off" }
        );
        on
    })
}

/// Device-wide Clutter draw state.
pub struct ClutterDraw {
    pipes: [Option<Arc<Pipe>>; 2],
    /// [prepass, opaque][vertex kind].
    extra: [[Option<Arc<Extra>>; 2]; 2],
    /// [vertex-only depth, opaque EQUAL][vertex kind].
    standard: [Option<Arc<[Extra; 2]>>; 2],
    types: Vec<Type>,
    culling: ClutterCulling,
    pub status: Vec<String>,
    pub bytes: u64,
}

fn texture_format(t: &d2r_assets::texture::Texture) -> Result<wgpu::TextureFormat> {
    use d2r_assets::texture::SourceViewFormat as S;
    Ok(match t.source_view_format().map_err(|e| bad(e.0))? {
        S::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        S::Bc1RgbaUnorm => wgpu::TextureFormat::Bc1RgbaUnorm,
        S::Bc1RgbaUnormSrgb => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
        S::Bc3RgbaUnorm => wgpu::TextureFormat::Bc3RgbaUnorm,
        S::Bc3RgbaUnormSrgb => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
        S::Bc4RUnorm => wgpu::TextureFormat::Bc4RUnorm,
        S::Bc5RgUnorm => wgpu::TextureFormat::Bc5RgUnorm,
    })
}

/// Uploads every stored mip of an original texture (exact tag-to-view format, no conversion).
fn upload_texture(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, bytes: &[u8]) -> Result<(wgpu::TextureView, u64)> {
    let t = d2r_assets::texture::read_texture(bytes).map_err(|e| bad(format!("{label}: {}", e.0)))?;
    let t = d2r_assets::texture::TextureQuality::startup().image(label, &t);
    let format = texture_format(&t)?;
    let (bw, bh) = t.format.block_dimensions();
    let levels = t.mips.len() as u32;
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: t.width, height: t.height, depth_or_array_layers: 1 },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        texture_binding_view_dimension: None,
        view_formats: &[],
    });
    let mut total = 0u64;
    for (level, m) in t.mips.iter().take(levels as usize).enumerate() {
        let row = m.width.div_ceil(bw) * t.format.block_bytes();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: level as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &m.bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(m.height.div_ceil(bh)) },
            // Block-compressed copies cover whole blocks (the physical mip extent).
            wgpu::Extent3d { width: m.width.next_multiple_of(bw), height: m.height.next_multiple_of(bh), depth_or_array_layers: 1 },
        );
        total += m.bytes.len() as u64;
    }
    Ok((tex.create_view(&Default::default()), total))
}

type ReadAsset<'a> = dyn Fn(&str) -> std::result::Result<Vec<u8>, String> + 'a;

#[derive(Default)]
struct Assets {
    models: BTreeMap<String, Arc<mi::ImportedModel>>,
    parts: BTreeMap<String, Arc<[Part]>>,
    textures: BTreeMap<String, wgpu::TextureView>,
}

fn asset_path(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

/// The material policy follows the process setting even if biome layers fall back to Ultra.
#[derive(Clone, Copy)]
struct ClutterDetail {
    threshold_scale: f32,
    weighted: bool,
}

impl ClutterDetail {
    fn new(settings: &d2r_quality::QualitySettings) -> Self {
        Self {
            threshold_scale: d2r_quality::terrain::alpha_threshold_scale(settings),
            weighted: settings.environment_flag(),
        }
    }

    fn threshold_bits(self, bits: u32) -> u32 {
        let value = f32::from_bits(bits);
        let threshold = if value.is_finite() && value > 0.0 { value } else { mi::ALPHA_THRESHOLD_DEFAULT };
        (threshold * self.threshold_scale).to_bits()
    }

    /// The depth and opaque passes are independent of key 2 on lower tiers.
    fn admit_extra(self, weighted_ready: bool) -> bool {
        !self.weighted || weighted_ready
    }

    /// Without key 2, avoid writing invisible depth or shading unrelated geometry if one pass failed.
    fn keep_complete_pairs<T>(self, passes: &mut [[Option<T>; 2]; 2]) {
        if self.weighted {
            return;
        }
        let [depth, opaque] = passes;
        for (z, colour) in depth.iter_mut().zip(opaque) {
            if z.is_none() || colour.is_none() {
                *z = None;
                *colour = None;
            }
        }
    }
}

impl Assets {
    fn model(&mut self, path: &str, read: &ReadAsset<'_>) -> Result<Arc<mi::ImportedModel>> {
        if let Some(model) = self.models.get(path) {
            return Ok(model.clone());
        }
        let model = Arc::new(mi::import_model(path, &read(path).map_err(bad)?).map_err(|e| bad(e.0))?);
        self.models.insert(path.to_owned(), model.clone());
        Ok(model)
    }

    fn parts(&mut self, path: &str, device: &wgpu::Device, queue: &wgpu::Queue, read: &ReadAsset<'_>, status: &mut Vec<String>, bytes: &mut u64) -> Result<Arc<[Part]>> {
        use wgpu::util::DeviceExt;
        if let Some(parts) = self.parts.get(path) {
            return Ok(parts.clone());
        }
        let model = self.model(path, read)?;
        let mut vertices = BTreeMap::<usize, wgpu::Buffer>::new();
        let mut parts = Vec::new();
        for p in &model.parts {
            let mut refuse = |reason: &str| status.push(format!("{path} part {}: {reason}", p.name));
            let Some(mat) = p.material_row.and_then(|r| model.materials.get(r)) else {
                refuse("no material");
                continue;
            };
            if mat.technique.as_deref() != Some("ClutterMaterial") {
                refuse(&format!("unresolved clutter technique {:?}", mat.technique));
                continue;
            }
            let Some(raw) = model.raw.get(p.raw_mesh).and_then(|r| r.vertices.as_ref()) else {
                refuse("no vertex rows");
                continue;
            };
            let kind = match raw.stride {
                20 => 0,
                24 => 1,
                stride => {
                    refuse(&format!("vertex stride {stride} outside raw20/raw24"));
                    continue;
                }
            };
            let standard = mat.alpha_threshold_enabled.is_none_or(|b| b == 0);
            let usages = if standard { &MAPS[..3] } else { &MAPS };
            let mut maps = Vec::with_capacity(usages.len());
            for usage in usages {
                let file = match mat.map_binding(usage) {
                    mi::MapBinding::File(f) => asset_path(f),
                    mi::MapBinding::Missing => mi::MISSING_MAP_TEXTURE.to_owned(),
                    mi::MapBinding::Refused => {
                        refuse(&format!("{usage} map entry has no file"));
                        break;
                    }
                };
                if let std::collections::btree_map::Entry::Vacant(slot) = self.textures.entry(file.clone()) {
                    match read(&file).map_err(bad).and_then(|data| upload_texture(device, queue, &file, &data)) {
                        Ok((view, n)) => {
                            *bytes += n;
                            slot.insert(view);
                        }
                        Err(e) => {
                            refuse(&e.to_string());
                            break;
                        }
                    }
                }
                maps.push(self.textures[&file].clone());
            }
            if maps.len() != usages.len() {
                continue;
            }
            let xform = clutter_xform().filter(|_| mat.grunge.is_double_sided != 0);
            let vertex = vertices.entry(p.raw_mesh).or_insert_with(|| {
                let rows = match xform {
                    Some(x) => std::borrow::Cow::Owned(xform_rows(raw, x)),
                    None => std::borrow::Cow::Borrowed(&raw.bytes[..]),
                };
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("clutter LOD0 vertices"), contents: &rows, usage: wgpu::BufferUsages::VERTEX });
                *bytes += buffer.size();
                buffer
            });
            let idx: Vec<u8> = p.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
            let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("clutter LOD0 indices"), contents: &idx, usage: wgpu::BufferUsages::INDEX });
            *bytes += indices.size();
            let material_root = standard.then(|| {
                let mut root = [0; tr::ROOT_BYTES as usize];
                for (dst, word) in root[..16].chunks_exact_mut(4).zip(mat.scalar_block) {
                    dst.copy_from_slice(&word.to_le_bytes());
                }
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("clutter Standard PS CB4"), contents: &root, usage: wgpu::BufferUsages::UNIFORM })
            });
            let alpha_threshold_root = (!standard).then(|| {
                let mut root = [0u8; tr::ROOT_BYTES as usize];
                let detail = ClutterDetail::new(d2r_map::model_detail::settings());
                let thresh = detail.threshold_bits(mat.alpha_threshold);
                root[..4].copy_from_slice(&thresh.to_le_bytes());
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("clutter AlphaThreshold PS CB4"), contents: &root, usage: wgpu::BufferUsages::UNIFORM })
            });
            parts.push(Part {
                vertices: vertex.clone(), indices, index_count: p.indices.len() as u32, maps,
                material_root, alpha_threshold_root, kind,
                double_sided: mat.grunge.is_double_sided != 0,
                weed_blade: weed_blade(path, mat, raw.stride),
            });
        }
        let parts: Arc<[Part]> = parts.into();
        self.parts.insert(path.to_owned(), parts.clone());
        Ok(parts)
    }
}

fn build_shared_draw_pipes(
    device: &wgpu::Device,
    read: &ReadAsset<'_>,
    records: u64,
    detail: ClutterDetail,
    seed_standard_kinds: [bool; 2],
    standard_cache: &[OnceLock<SharedStandardPipe>; 2],
) -> Result<SharedDrawPipes> {
    let weighted_sources = if detail.weighted {
        let vs_bin = read(tr::VS_BIN).map_err(bad)?;
        let ps = tr::permutation(&read(tr::PS_BIN).map_err(bad)?, tr::PS_KEY, tr::PS_BIN).map_err(bad)?;
        Some((vs_bin, ps))
    } else {
        None
    };
    let mut pipes: [Option<Arc<Pipe>>; 2] = [None, None];
    // Both VS keys are translated at the same time (cold first start: 3.3 + 3.4 s
    // of translation one after another). Same requests and results. D2R_PRETRANS_PREFETCH=0: one after another.
    let keys = [(0usize, tr::VS_KEY_PLAIN), (1, tr::VS_KEY_COLOUR)];
    let mut translated = if let Some((vs_bin, ps)) = weighted_sources {
        let mut vss = Vec::with_capacity(keys.len());
        for (_, key) in keys {
            vss.push(tr::permutation(&vs_bin, key, tr::VS_BIN).map_err(bad)?);
        }
        let (mut plain, mut colour) = (None, None);
        crate::pretrans::at_once(vec![
            Box::new(|| plain = Some(tr::translate_draw(&vss[0], &ps, records))),
            Box::new(|| colour = Some(tr::translate_draw(&vss[1], &ps, records))),
        ]);
        [plain, colour]
    } else {
        [None, None]
    };
    // Every clutter pipeline of the domain is built at the same time (build_pipelines): optional weighted pipes,
    // depth and opaque pipes, and any uncached Standard pipes needed by the initializing biome. Their payloads are
    // read here first (`read` stays on this thread); statuses, pipes and the first error keep the former order.
    // D2R_CLUTTER_PIPES=0: one after the other, as before.
    let together = parallel_clutter_pipelines_enabled();
    let seed_standard: [bool; 2] = std::array::from_fn(|kind| seed_standard_kinds[kind] && standard_cache[kind].get().is_none());
    let extra_bins = (together && extra_on()).then(|| extra_bins(read));
    let standard_bins = (together && seed_standard.contains(&true)).then(|| load_standard_binaries(read));
    let mut jobs: Vec<Box<dyn FnOnce() -> BuiltPipeline + Send + '_>> = Vec::new();
    let mut paired = [!detail.weighted; 2];
    if detail.weighted {
        for (kind, key) in keys {
            let translated = translated[kind].take().expect("weighted clutter key job ran");
            paired[kind] = translated.is_ok();
            jobs.push(Box::new(move || BuiltPipeline::Main(build_main_pipeline(device, kind, key, translated))));
        }
    }
    if let Some(Ok(bins)) = &extra_bins {
        for (which, kind, key) in extra_slots() {
            if paired[kind] {
                jobs.push(Box::new(move || BuiltPipeline::Extra(extra_job(device, which, kind, key, bins, records))));
            }
        }
    }
    if let Some(Ok((vs, ps))) = &standard_bins {
        for (kind, key) in standard_pipeline_slots() {
            if seed_standard[kind] {
                jobs.push(Box::new(move || BuiltPipeline::Standard(build_standard_pipeline(device, kind, key, vs, ps, records))));
            }
        }
    }
    let mut built = build_pipelines(jobs).into_iter();
    let mut status = Vec::new();
    if detail.weighted {
        for slot in &mut pipes {
            let Some(BuiltPipeline::Main(made)) = built.next() else { unreachable!("weighted clutter pipes come first") };
            let (pipe, st) = made?;
            status.extend(st);
            *slot = pipe.map(Arc::new);
        }
    }
    let admitted = pipes.each_ref().map(|pipe| detail.admit_extra(pipe.is_some()));
    let mut extra: [[Option<Arc<Extra>>; 2]; 2] = match extra_bins {
        None if !together => {
            if extra_on() {
                extra_pipes(device, read, records, admitted, &mut status).map(|row| row.map(|pipe| pipe.map(Arc::new)))
            } else {
                Default::default()
            }
        }
        None => Default::default(),
        Some(Err(e)) => {
            status.push(format!("CLUTTER_PREPASS WITHHELD (programs: {e})"));
            Default::default()
        }
        Some(Ok(_)) => {
            let mut out: [[Option<Arc<Extra>>; 2]; 2] = Default::default();
            for (which, kind, key) in extra_slots() {
                if !paired[kind] {
                    continue;
                }
                let Some(BuiltPipeline::Extra(made)) = built.next() else { unreachable!("extra clutter pipes follow") };
                if !admitted[kind] {
                    continue;
                }
                match made {
                    Ok(e) => out[which][kind] = Some(Arc::new(e)),
                    Err(e) => status.push(format!("{} VS key {key} WITHHELD ({e})", extra_label(which))),
                }
            }
            out
        }
    };
    detail.keep_complete_pairs(&mut extra);
    if let Some(Ok(_)) = &standard_bins {
        for (kind, key) in standard_pipeline_slots() {
            if !seed_standard[kind] {
                continue;
            }
            let Some(BuiltPipeline::Standard(made)) = built.next() else { unreachable!("standard clutter pipes come last") };
            let entry = match made {
                Ok(p) => SharedStandardPipe { pipes: Some(Arc::new(p)), status: Vec::new() },
                Err(e) => SharedStandardPipe { pipes: None, status: vec![format!("Standard VS key {key} withheld ({e})")] },
            };
            let _ = standard_cache[kind].set(entry);
        }
    }
    Ok(SharedDrawPipes { pipes, extra, status })
}

impl ClutterDraw {
    /// Translates the draw pairs, loads the placed types' LOD0 models and their maps through
    /// `read` (installed game files) and creates or reuses the shared device resources.
    fn new(biome: &str, device: &wgpu::Device, queue: &wgpu::Queue, table: &ct::ClutterTable, read: &ReadAsset<'_>, cache: &ClutterDomains) -> Result<Self> {
        use wgpu::util::DeviceExt;
        let records = contract_records();
        let detail = ClutterDetail::new(d2r_map::model_detail::settings());
        let mut status = vec![];
        let mut bytes = 0u64;
        let mut types = Vec::new();
        {
            let mut assets = cache.assets.lock().map_err(|_| bad("asset cache poisoned"))?;
            for ty in table.placed_types() {
                let path = ct::lod0_path(&asset_path(&table.types[ty as usize]));
                if hidden(clutter_hide(), &path) {
                    status.push(format!("type {ty} {path}: hidden (D2R_CLUTTER_HIDE)"));
                    continue;
                }
                let parts = match assets.parts(&path, device, queue, read, &mut status, &mut bytes) {
                    Ok(parts) if !parts.is_empty() => parts,
                    Ok(_) => continue,
                    Err(e) => {
                        status.push(format!("type {ty} {path}: {e}"));
                        continue;
                    }
                };
                let mut root = vec![0u8; tr::ROOT_BYTES as usize];
                root[..4].copy_from_slice(&ty.to_le_bytes());
                let cb0 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("clutter VS CB0 type root"), contents: &root, usage: wgpu::BufferUsages::UNIFORM });
                types.push(Type { ty, parts, cb0 });
            }
        }
        let standard_kinds: [bool; 2] = std::array::from_fn(|kind| types.iter().flat_map(|t| t.parts.iter()).any(|p| p.kind == kind && p.material_root.is_some()));
        let shared = cache
            .draw_pipes
            .get_or_init(|| {
                build_shared_draw_pipes(device, read, records, detail, standard_kinds, &cache.standard_pipes)
                    .map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(bad)?;
        let pipes = shared.pipes.clone();
        let extra = shared.extra.clone();
        status.extend(shared.status.iter().cloned());
        let missing_standard: [bool; 2] = std::array::from_fn(|kind| standard_kinds[kind] && cache.standard_pipes[kind].get().is_none());
        if missing_standard.contains(&true) {
            let mut std_status = Vec::new();
            let built = standard_pipes(device, read, records, missing_standard, &mut std_status);
            for (kind, built_opt) in built.into_iter().enumerate() {
                if let Some(pipes) = built_opt {
                    let _ = cache.standard_pipes[kind].set(SharedStandardPipe { pipes: Some(Arc::new(pipes)), status: Vec::new() });
                }
            }
            status.extend(std_status);
        }
        let mut standard: [Option<Arc<[Extra; 2]>>; 2] = [None, None];
        for kind in 0..2 {
            if !standard_kinds[kind] {
                continue;
            }
            if let Some(cached) = cache.standard_pipes[kind].get() {
                standard[kind] = cached.pipes.clone();
                status.extend(cached.status.iter().cloned());
            }
        }
        let culling = ClutterCulling::new(biome, clutter_cull(), clutter_face(), || {
            types.iter().any(|t| t.parts.iter().any(|p| p.weed_blade)) && weed_backface_culling()
        });
        Ok(Self { pipes, extra, standard, types, culling, status, bytes })
    }

    /// (type, indexed indirect args with instance count 0) of every draw, in draw order.
    pub fn arg_rows(&self) -> Vec<(u32, [u32; 5])> {
        self.types.iter().flat_map(|t| t.parts.iter().map(move |p| (t.ty, [p.index_count, 0, 0, 0, 0]))).collect()
    }

    /// Number of draws per window.
    pub fn draws(&self) -> usize {
        self.types.iter().flat_map(|t| t.parts.iter()).filter(|p| {
            if p.material_root.is_some() {
                self.standard[p.kind].is_some()
            } else {
                self.pipes[p.kind].is_some() || self.extra[OPAQUE][p.kind].is_some()
            }
        }).count()
    }

    fn extra_pipe(&self, p: &Part, pass: usize) -> Option<&Extra> {
        match (p.material_root.is_some(), pass) {
            (true, STANDARD_DEPTH) => self.standard[p.kind].as_deref().map(|pipes| &pipes[0]),
            (true, STANDARD_COLOUR) => self.standard[p.kind].as_deref().map(|pipes| &pipes[1]),
            (false, PREPASS | OPAQUE) => self.extra[pass][p.kind].as_deref(),
            _ => None,
        }
    }

    /// The window's bind groups over its records and the region Foliage window's draw-0
    /// resources. Bindings the Foliage draw lacks bind the shared zero resource of the declared
    /// type (textures), the host sampler of the register, or a zero root (CBs).
    fn bind(&self, device: &wgpu::Device, records: &wgpu::Buffer, src: &[DrawResource], zero: &g::ZeroResources, samplers: &g::HostSamplers, zero_root: &wgpu::Buffer, weighted: bool, tb: Option<&TBlendWindow>, range: Option<DrawRange>) -> Result<ClutterBinding> {
        // By (stage, class, register): the region Foliage pair numbers its bindings differently
        // (GPU hold P5: a comparison sampler binding received a non-comparison sampler).
        let find = |stage: u32, class: RegisterClass, register: u32| src.iter().find(|(s, c, r, _)| *s == stage && *c == class && *r == register).map(|(_, _, _, res)| res);
        // GPU hold P6: the clutter PS reads comparison samplers that the region Foliage pair projects
        // unread (bound there as plain samplers). Same rule as the Foliage: a
        // comparison sampler whose every bound user texture is a zero view samples with compare=Never.
        // See [`sampler_choice`].
        let never = device.create_sampler(&crate::map_foliage::never_comparison_sampler_descriptor());
        let unread = device.create_sampler(&unread_sampler_descriptor());
        // 1208 probe (diagnostics, OFF by default): `D2R_CLUTPROBE` = comma list of
        // `lit` (every comparison sampler compares Always: no shadow) and `shadow` (PS t39/s3/s6 = the foliage
        // shadow receiver's array and samplers). One line per bind lists the s3/s6/s7 and t33/t39/t40 sources.
        let probe = std::env::var("D2R_CLUTPROBE").unwrap_or_default();
        let (lit, shadow) = (probe.split(',').any(|v| v.trim() == "lit"), probe.split(',').any(|v| v.trim() == "shadow").then(|| zero.shadow_receiver()).flatten());
        let always = device.create_sampler(&wgpu::SamplerDescriptor { compare: Some(wgpu::CompareFunction::Always), label: Some("clutter probe Always"), ..crate::map_foliage::never_comparison_sampler_descriptor() });
        let trace = std::sync::Mutex::new(std::collections::BTreeSet::<String>::new());
        // g8: the game's point s3 for a terrain-blend layout; PS t35 / t41 / CB10 from the window.
        let point = device.create_sampler(&point_s3());
        let mut groups = vec![];
        let mut extra_groups: [Vec<Option<Vec<wgpu::BindGroup>>>; EXTRA_PASSES] = Default::default();
        // One pass's groups (the weighted pass, or an extra original pass with its own layouts).
        let make = |t: &Type, p: &Part, layouts: &[wgpu::BindGroupLayout], vertex: &CallerContract, pixel: &CallerContract, draw: Option<(u32, u32, u32, u32)>, words: &Option<wgpu::Buffer>, tblend: bool| -> Result<Vec<wgpu::BindGroup>> {
                let mut per = vec![];
                for (gi, layout) in layouts.iter().enumerate() {
                    let gi = gi as u32;
                    let mut out: Vec<(u32, wgpu::BindingResource<'_>)> = vec![];
                    for (contract, stage) in [(vertex, 0u32), (pixel, 1u32)] {
                        for r in contract.resources.iter().filter(|r| r.group == gi && !matches!(r.resource, K::UnreadDeclaration { .. })) {
                            let tbw = tb.filter(|_| tblend && stage == 1);
                            let res = match (&r.resource, r.class) {
                                (K::ConstantBuffer { .. }, _) if weighted && r.register == 10 && tbw.is_some() => tbw.unwrap().cb10.as_entire_binding(),
                                (K::Texture { .. }, RegisterClass::ShaderResource) if r.register == 35 && tbw.is_some() => wgpu::BindingResource::TextureView(&tbw.unwrap().t35),
                                (K::Texture { .. }, RegisterClass::ShaderResource) if r.register == 41 && tbw.is_some() => wgpu::BindingResource::TextureView(&tbw.unwrap().t41),
                                (K::Sampler { comparison: false }, _) if tblend && stage == 1 && r.register == 3 => wgpu::BindingResource::Sampler(&point),
                                (K::ConstantBuffer { .. }, _) if stage == 0 && r.register == 0 => t.cb0.as_entire_binding(),
                                (K::ConstantBuffer { .. }, _) if stage == 1 && r.register == 4 && p.material_root.is_some() => p.material_root.as_ref().unwrap().as_entire_binding(),
                                (K::ConstantBuffer { .. }, _) if stage == 1 && r.register == 4 && p.alpha_threshold_root.is_some() && std::env::var("D2R_CLUTTER_ALPHA_ROOT").map_or(true, |v| v.trim() != "0") => p.alpha_threshold_root.as_ref().unwrap().as_entire_binding(),
                                (K::ConstantBuffer { .. }, _) => match find(stage, r.class, r.register).or_else(|| (stage == 0).then(|| find(1, r.class, r.register)).flatten()) {
                                    Some(b) => b.resource(),
                                    None => zero_root.as_entire_binding(),
                                },
                                (K::StructuredBuffer { .. }, _) if stage == 0 && r.register == 4 => match range {
                                    Some(view) => view.binding(records),
                                    None => records.as_entire_binding(),
                                },
                                (K::Texture { .. }, RegisterClass::ShaderResource) if stage == 1 && r.register == 39 && shadow.is_some() => {
                                    trace.lock().unwrap().insert("t39=probe shadow array".into());
                                    wgpu::BindingResource::TextureView(&shadow.unwrap().array)
                                }
                                (K::Texture { .. }, RegisterClass::ShaderResource) if stage == 1 && (FIRST_MAP..FIRST_MAP + p.maps.len() as u32).contains(&r.register) => {
                                    wgpu::BindingResource::TextureView(&p.maps[(r.register - FIRST_MAP) as usize])
                                }
                                (K::Texture { dimension, arrayed, sample, .. }, _) => match find(stage, r.class, r.register).inspect(|b| {
                                    if stage == 1 && matches!(r.register, 33 | 39 | 40 | 42) {
                                        trace.lock().unwrap().insert(format!("t{} = foliage draw0 {}", r.register, match b { g::BoundResource::View { zero, .. } => if *zero { "zero view" } else { "view" }, _ => "other" }));
                                    }
                                }) {
                                    Some(b) => b.resource(),
                                    None => {
                                        if stage == 1 && matches!(r.register, 33 | 39 | 40 | 42) {
                                            trace.lock().unwrap().insert(format!("t{} = shared zero (foliage draw0 lacks it)", r.register));
                                        }
                                        let dim = match (dimension.as_str(), arrayed) {
                                            ("d2", false) => crate::map_foliage::ZeroDim::D2,
                                            ("d2", true) => crate::map_foliage::ZeroDim::D2Array,
                                            ("cube", _) => crate::map_foliage::ZeroDim::Cube,
                                            _ => crate::map_foliage::ZeroDim::D3,
                                        };
                                        wgpu::BindingResource::TextureView(zero.view(crate::map_foliage::ZeroKey { dim, depth: sample == "depth" }).map_err(bad)?)
                                    }
                                },
                                (K::Sampler { comparison: true }, _) if lit => {
                                    trace.lock().unwrap().insert(format!("s{}=probe Always", r.register));
                                    wgpu::BindingResource::Sampler(&always)
                                }
                                (K::Sampler { .. }, _) if stage == 1 && matches!(r.register, 3 | 6) && shadow.is_some() => {
                                    trace.lock().unwrap().insert(format!("s{}=probe shadow sampler", r.register));
                                    wgpu::BindingResource::Sampler(if r.register == 3 { &shadow.unwrap().s3 } else { &shadow.unwrap().s6 })
                                }
                                (K::Sampler { comparison }, _) => {
                                    let found = find(stage, r.class, r.register);
                                    let users = g::COMPARISON_USERS.iter().find(|(s, _)| *s == r.register).map_or(&[][..], |(_, u)| *u);
                                    let bound: Vec<u32> = users
                                        .iter()
                                        .copied()
                                        .filter(|t| contract.resources.iter().any(|x| !matches!(x.resource, K::UnreadDeclaration { .. }) && x.class == RegisterClass::ShaderResource && x.register == *t))
                                        .collect();
                                    // A user texture the Foliage does not bind gets a zero view here.
                                    let zero_users = !bound.is_empty()
                                        && bound.iter().all(|t| !matches!(find(stage, RegisterClass::ShaderResource, *t), Some(g::BoundResource::View { zero: false, .. })));
                                    let foliage_flag = match found {
                                        Some(g::BoundResource::Sampler { comparison: c, .. }) => Some(*c),
                                        _ => None,
                                    };
                                    trace.lock().unwrap().insert(format!("s{} stage{} cmp {} foliage {:?} zero_users {} -> {:?}", r.register, stage, comparison, foliage_flag, zero_users, sampler_choice(*comparison, r.register, stage, foliage_flag, zero_users).ok()));
                                    match sampler_choice(*comparison, r.register, stage, foliage_flag, zero_users)? {
                                        SamplerChoice::Foliage => found.ok_or_else(|| bad("Foliage sampler"))?.resource(),
                                        SamplerChoice::Never => wgpu::BindingResource::Sampler(&never),
                                        SamplerChoice::Host(i) => wgpu::BindingResource::Sampler(&samplers.0[i as usize]),
                                        SamplerChoice::Unread => wgpu::BindingResource::Sampler(&unread),
                                    }
                                }
                                (K::StructuredBuffer { .. } | K::TypedBuffer { .. }, _) => find(stage, r.class, r.register).ok_or_else(|| bad(format!("Foliage draw 0 has no light buffer t{}", r.register)))?.resource(),
                                (other, _) => return Err(bad(format!("resource kind {other:?}"))),
                            };
                            out.push((r.binding, res));
                        }
                    }
                    if let (Some((dg, db, _, _)), Some(w)) = (draw, words) {
                        if dg == gi {
                            out.push((db, w.as_entire_binding()));
                        }
                    }
                    out.sort_by_key(|(b, _)| *b);
                    let entries: Vec<wgpu::BindGroupEntry<'_>> = out.into_iter().map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource }).collect();
                    per.push(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("clutter draw group"), layout, entries: &entries }));
                }
                Ok(per)
        };
        for t in &self.types {
            for p in t.parts.iter() {
                let pipe = self.pipes[p.kind].as_deref().filter(|_| weighted && p.material_root.is_none());
                groups.push(pipe.map(|pipe| make(t, p, &pipe.layouts, &pipe.vertex, &pipe.pixel, pipe.draw, &pipe.words, pipe.tblend)).transpose()?);
                for (which, slot) in extra_groups.iter_mut().enumerate() {
                    slot.push(match self.extra_pipe(p, which).filter(|_| weighted || p.material_root.is_some() || p.alpha_threshold_root.is_some()) {
                        Some(e) => Some(make(t, p, &e.layouts, &e.vertex, &e.pixel, e.draw, &e.words, e.tblend)?),
                        None => None,
                    });
                }
            }
        }
        if !probe.is_empty() {
            eprintln!("CLUTPROBE bind (weighted {weighted}, probe {probe:?}): {:?}", trace.lock().unwrap());
        }
        Ok(ClutterBinding { groups, extra_groups, source: src.first().map(|(_, _, _, r)| r.clone()), tblend: tb.is_some(), first_draw: range.map_or(0, |r| r.first_draw) })
    }

    /// Records the window's draws into the open OIT pass (indirect, instance count from the
    /// window's placement of this frame).
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>, b: &ClutterBinding, args: &wgpu::Buffer) -> usize {
        let mut drawn = 0;
        let mut current = None;
        for (n, p) in self.types.iter().flat_map(|t| t.parts.iter()).enumerate() {
            let (Some(pipe), Some(groups)) = (self.pipes[p.kind].as_deref(), &b.groups[n]) else { continue };
            let back = pipe.pipeline.pipeline_back.as_ref().filter(|_| self.culling.selects_variant(p.double_sided, p.weed_blade));
            if current != Some((p.kind, back.is_some())) {
                pass.set_pipeline(back.unwrap_or(&pipe.pipeline.pipeline));
                current = Some((p.kind, back.is_some()));
            }
            for (g, group) in groups.iter().enumerate() {
                pass.set_bind_group(g as u32, group, &[]);
            }
            pass.set_vertex_buffer(0, p.vertices.slice(..));
            pass.set_index_buffer(p.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed_indirect(args, (b.first_draw + n) as u64 * crate::map_clutter::ARGS_BYTES);
            drawn += 1;
        }
        drawn
    }
}

impl ClutterDraw {
    /// Records the window's draws of one extra original pass (`PREPASS` /
    /// `OPAQUE`) into an open pass over the HDR + normal targets and the scene depth; the same indirect
    /// arguments (instance counts of this frame's placement) as the weighted pass. Draws without the pass skip.
    pub fn record_extra(&self, pass: &mut wgpu::RenderPass<'_>, b: &ClutterBinding, args: &wgpu::Buffer, which: usize) -> usize {
        let mut drawn = 0;
        let mut current = None;
        for (n, p) in self.types.iter().flat_map(|t| t.parts.iter()).enumerate() {
            if let (Some(e), Some(Some(groups))) = (self.extra_pipe(p, which), b.extra_groups[which].get(n)) {
                let back = e.pipeline_back.as_ref().filter(|_| self.culling.selects_variant(p.double_sided, p.weed_blade));
                let kind = (p.kind, p.material_root.is_some(), back.is_some());
                if current != Some(kind) {
                    pass.set_pipeline(back.unwrap_or(&e.pipeline));
                    current = Some(kind);
                }
                for (g, group) in groups.iter().enumerate() {
                    pass.set_bind_group(g as u32, group, &[]);
                }
                pass.set_vertex_buffer(0, p.vertices.slice(..));
                pass.set_index_buffer(p.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed_indirect(args, (b.first_draw + n) as u64 * crate::map_clutter::ARGS_BYTES);
                drawn += 1;
            }
        }
        drawn
    }
}

/// The installed programs of the extra passes: `vs_clutter_shadows_v`, `vs_clutter_v`,
/// `ps_alpha_threshold_velocity_p` and `ps_foliage_p`.
struct ExtraBins {
    shadows_vs: Vec<u8>,
    vs_bin: Vec<u8>,
    velocity_ps: Vec<u8>,
    foliage_ps: Vec<u8>,
}

fn extra_bins(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>) -> std::result::Result<ExtraBins, String> {
    Ok(ExtraBins { shadows_vs: read(SHADOWS_VS_BIN)?, vs_bin: read(tr::VS_BIN)?, velocity_ps: read(VELOCITY_PS.0)?, foliage_ps: read(tr::PS_BIN)? })
}

/// The translation inputs of one extra pair: the permuted VS with every precise mark cleared, the
/// permuted PS and the number of cleared marks. [`extra_pipes`] and the clutterpre1177 prefetch both take
/// their request from here, so the prefetch asks for exactly the pair the pipeline asks for later.
fn extra_inputs(which: usize, key: u32, bins: &ExtraBins) -> tr::Result<(Vec<u8>, Vec<u8>, usize)> {
    let (vs_bytes, vs_name, ps_bytes, ps_name, ps_key) =
        if which == PREPASS { (&bins.shadows_vs, SHADOWS_VS_BIN, &bins.velocity_ps, VELOCITY_PS.0, VELOCITY_PS.1) } else { (&bins.vs_bin, tr::VS_BIN, &bins.foliage_ps, tr::PS_BIN, OPAQUE_PS_KEY) };
    let mut vs = tr::permutation(vs_bytes, key, vs_name)?;
    let ps = tr::permutation(ps_bytes, ps_key, ps_name)?;
    // HOST POLICY precise-refused, one lift: the weighted pair's loop ends with every mark cleared
    // (refused marks, then all), so the extra pairs clear every mark first and lift once (the loop
    // re-lifted once per refused mark: 43 s instead of 3 s of clutter set-up in hold ckc1).
    let marks = clear_extra_precise(&mut vs)?;
    Ok((vs, ps, marks))
}

fn clear_extra_precise(vs: &mut [u8]) -> tr::Result<usize> {
    let marks = if tr::precise_clear_enabled() { tr::precise_words(vs)? } else { vec![] };
    for w in &marks {
        tr::clear_precise(vs, *w)?;
    }
    Ok(marks.len())
}

/// Per-window clutter record count for a biome table (used for GPU buffer allocation).
fn records(table: &ct::ClutterTable) -> u64 {
    table.types.len().max(1) as u64 * u64::from(ct::RECORDS_PER_TYPE)
}

/// Canonical clutter record count for shader draw contracts, matching the placement CS's
/// 39-type contract capacity so translated shaders share one cache entry across all biomes.
fn contract_records() -> u64 {
    u64::from(tr::RECORD_CAPACITY)
}

pub const CLUTTERPRE_ENV: &str = "D2R_CLUTTERPRE1177";

fn clutterpre_on(own: Option<&str>, prefetch: Option<&str>) -> bool {
    own.is_none_or(|v| v.trim() != "0") && prefetch.is_none_or(|v| v.trim() != "0")
}

/// On a first start the clutter domain translated, one after another, the
/// placement CS (0.8 s), the two weighted keys (at once, 3.4 s), then the four extra pairs (two of them 2.4 and
/// 3.0 s) (GPU hold 9, translator request times). None of the CS or extra-pair requests needs a pipeline or a
/// window, so they start here at once on their own thread when the table exists. The serial steps after
/// it then read the cached results or wait on the request in flight. Same requests and results (the inputs
/// come from [`extra_inputs`] and [`contract_records`]); a refusal comes back again to the serial call.
/// Translator builds only (in process there is no cache to fill). `D2R_CLUTTERPRE1177=0` or
/// `D2R_PRETRANS_PREFETCH=0`: off.
fn prefetch(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, records: u64, need_cs: bool, need_extra: bool) {
    if (!need_cs && !need_extra)
        || !crate::pretrans::client()
        || !clutterpre_on(std::env::var(CLUTTERPRE_ENV).ok().as_deref(), std::env::var("D2R_PRETRANS_PREFETCH").ok().as_deref())
    {
        return;
    }
    let cs = need_cs.then(|| read(tr::CS_BIN).ok()).flatten();
    let bins = (need_extra && extra_on()).then(|| extra_bins(read).ok().map(Arc::new)).flatten();
    if cs.is_none() && bins.is_none() {
        return;
    }
    let spawned = std::thread::Builder::new().name("clutter prefetch (clutterpre1177)".into()).spawn(move || {
        let t0 = std::time::Instant::now();
        let mut jobs: Vec<Box<dyn FnOnce() + Send>> = vec![];
        // The longest first: the opaque pairs, then the CS, then the small prepass pairs.
        for which in [OPAQUE, PREPASS] {
            for key in [tr::VS_KEY_PLAIN, tr::VS_KEY_COLOUR] {
                if let Some(b) = bins.clone() {
                    jobs.push(Box::new(move || {
                        if let Ok((vs, ps, _)) = extra_inputs(which, key, &b) {
                            let _ = tr::translate_draw(&vs, &ps, records);
                        }
                    }));
                }
            }
            if which == OPAQUE {
                if let Some(cs) = cs.clone() {
                    jobs.push(Box::new(move || {
                        if let Ok(d) = tr::dxbc_from_container(&cs) {
                            let _ = tr::translate(&d);
                        }
                    }));
                }
            }
        }
        let n = jobs.len();
        crate::pretrans::at_once(jobs);
        println!("906 clutterpre1177: {n} clutter translations (placement CS, extra pairs) prefetched at the table in {:.1} s ({CLUTTERPRE_ENV}=0 off)", t0.elapsed().as_secs_f64());
    });
    if let Err(e) = spawned {
        println!("906 clutterpre1177: thread refused ({e}); the clutter translations run one after another");
    }
}

/// Key-4 prepass and key-1 opaque pipelines for each admitted vertex layout.
fn extra_pipes(device: &wgpu::Device, read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, records: u64, admitted: [bool; 2], status: &mut Vec<String>) -> [[Option<Extra>; 2]; 2] {
    let mut out: [[Option<Extra>; 2]; 2] = Default::default();
    let bins = match extra_bins(read) {
        Ok(b) => b,
        Err(e) => {
            status.push(format!("CLUTTER_PREPASS WITHHELD (programs: {e})"));
            return out;
        }
    };
    // The (pass, key) pipelines are built at the same time (build_pipelines); the
    // statuses keep this order. D2R_CLUTTER_PIPES=0: one after the other.
    let mut jobs = Vec::new();
    let mut slots = Vec::new();
    for (which, kind, key) in extra_slots() {
        if !admitted[kind] {
            continue;
        }
        let bins = &bins;
        slots.push((which, kind, key));
        jobs.push(Box::new(move || extra_job(device, which, kind, key, bins, records)) as Box<dyn FnOnce() -> Result<Extra> + Send + '_>);
    }
    for ((which, kind, key), made) in slots.into_iter().zip(build_pipelines(jobs)) {
        match made {
            Ok(e) => out[which][kind] = Some(e),
            Err(e) => status.push(format!("{} VS key {key} WITHHELD ({e})", extra_label(which))),
        }
    }
    out
}

/// One pipeline build of the clutter domain batch in `ClutterDraw::new`.
enum BuiltPipeline {
    Main(Result<(Option<Pipe>, Vec<String>)>),
    Extra(Result<Extra>),
    Standard(Result<[Extra; 2]>),
}

/// The weighted pipe of one VS key (statuses in their former order), as before in `ClutterDraw::new`.
/// g8 (1209, `D2R_CLUTTER_TBLEND=1`): the PS terrain-blend reads t41 (the height pass's D16 target)
/// through s3 (`sample_l t41, s3`; s3 is point CLAMP). A
/// depth texture binds only as non-filterable float, so this layout declares PS t41 non-filterable and PS s3
/// non-filtering (s3 also samples t39, which stays as declared). True when patched.
fn tblend_layout(entries: &mut BTreeMap<u32, Vec<wgpu::BindGroupLayoutEntry>>, pixel: &CallerContract) -> bool {
    if !g::clutter_tblend() {
        return false;
    }
    let find = |class: RegisterClass, register: u32| pixel.resources.iter().find(|r| r.class == class && r.register == register && !matches!(r.resource, K::UnreadDeclaration { .. })).map(|r| (r.group, r.binding));
    let (Some(t41), Some(s3)) = (find(RegisterClass::ShaderResource, 41), find(RegisterClass::Sampler, 3)) else { return false };
    let mut patched = 0;
    for ((group, binding), ty) in [(t41, 0), (s3, 1)] {
        if let Some(e) = entries.get_mut(&group).and_then(|v| v.iter_mut().find(|e| e.binding == binding && e.visibility == wgpu::ShaderStages::FRAGMENT)) {
            match (&mut e.ty, ty) {
                (wgpu::BindingType::Texture { sample_type, .. }, 0) => {
                    *sample_type = wgpu::TextureSampleType::Float { filterable: false };
                    patched += 1;
                }
                (wgpu::BindingType::Sampler(kind), 1) => {
                    *kind = wgpu::SamplerBindingType::NonFiltering;
                    patched += 1;
                }
                _ => {}
            }
        }
    }
    patched == 2
}

/// g8: the game's s3 (point, CLAMP), bound at PS s3 of a [`tblend_layout`] layout.
fn point_s3() -> wgpu::SamplerDescriptor<'static> {
    wgpu::SamplerDescriptor {
        label: Some("clutter s3 point clamp"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    }
}

/// The opaque clutter pass already shaded samples at the prepass depth.
/// Key 2 blends only fragments strictly closer to the camera in reversed Z.
fn clutter_weighted_state(raw20: bool, setting: Option<&str>) -> crate::map_foliage::PipelineState {
    use crate::map_foliage::{pipeline_state, pipeline_state20};
    let mut state = if raw20 { pipeline_state20() } else { pipeline_state() }.reversed_depth();
    if setting.map(str::trim) != Some("0") {
        state.depth.depth_compare = Some(wgpu::CompareFunction::Greater);
    }
    state
}

fn build_main_pipeline(device: &wgpu::Device, kind: usize, key: u32, translated: tr::Result<tr::DrawPair>) -> Result<(Option<Pipe>, Vec<String>)> {
    use wgpu::util::DeviceExt;
    let mut status = Vec::new();
    let pair = match translated {
        Ok(p) => {
            if !p.cleared.is_empty() {
                let (all, refused): (Vec<_>, Vec<_>) = p.cleared.iter().partition(|(_, r)| r.starts_with("all marks"));
                let then = all.first().map_or(String::new(), |(_, r)| format!("; then {} remaining marks ({r})", all.len()));
                status.push(format!("VS key {key}: HOST POLICY precise-refused, refused marks cleared {refused:?}{then} (D2R_CLUTTER_PRECISE_CLEAR=0: withheld)"));
            }
            p
        }
        Err(e) => {
            status.push(format!("VS key {key} WITHHELD ({e})"));
            return Ok((None, status));
        }
    };
    let module = |label: &str, text: &str| crate::shader_checks::game_module(device, wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(text.into()) });
    let draw = pair.prepared.vertex.draw_transport().map_err(bad)?.map(|d| (d.group, d.binding, d.uniform_bytes, d.first_instance_offset));
    let modules = g::StageModules {
        vertex: module("clutter vs_clutter_v", pair.prepared.vertex.wgsl().map_err(bad)?),
        vertex_entry: "main".into(),
        fragment: module("clutter ps_foliage_p key 1", pair.prepared.fragment.wgsl().map_err(bad)?),
        fragment_entry: "main".into(),
        // vs_clutter_v reads SV_InstanceID in v0, so its ATTR inputs sit in registers
        // v1..v4 (v1..v5 key 1), while the emitted WGSL numbers them @location(ATTR index).
        // The pipeline attribute goes to the ATTR index, not the D3D register (GPU hold P4:
        // "Location[0] Float32x4 is not provided" with the register mapping).
        vertex_locations: g::vertex_locations(pair.prepared.vertex.manifest()).map_err(bad)?.into_iter().map(|(index, _register)| (index, index)).collect(),
        draw,
    };
    let mut entries = g::layout_entries(&pair.vertex, &pair.pixel, draw).map_err(bad)?;
    let tblend = tblend_layout(&mut entries, &pair.pixel);
    let layout = g::LayoutParts::build(device, &entries);
    let layouts = layout.bind_group_layouts.clone();
    // D2R_CLUTTER_STRICT_DEPTH=0 restores the previous GreaterEqual test.
    let setting = std::env::var("D2R_CLUTTER_STRICT_DEPTH").ok();
    let mut state = clutter_weighted_state(kind == 0, setting.as_deref());
    state.depth.format = crate::scene_marks::scene_depth_format(device);
    let pipeline = g::FoliagePipeline::new_weighted_with_state(
        device, &modules, layout, &pair.vertex, &pair.pixel, state, clutter_part_cull_face(),
    ).map_err(bad)?;
    let words = draw.map(|(_, _, n, _)| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("clutter draw words (first instance 0)"), contents: &vec![0u8; n as usize], usage: wgpu::BufferUsages::UNIFORM }));
    Ok((Some(Pipe { pipeline, layouts, vertex: pair.vertex, pixel: pair.pixel, draw, words, tblend }), status))
}

/// The (pass, kind, VS key) order of the perf extra pipes.
fn extra_slots() -> [(usize, usize, u32); 4] {
    [(PREPASS, 0, tr::VS_KEY_PLAIN), (PREPASS, 1, tr::VS_KEY_COLOUR), (OPAQUE, 0, tr::VS_KEY_PLAIN), (OPAQUE, 1, tr::VS_KEY_COLOUR)]
}

fn extra_label(which: usize) -> &'static str {
    if which == PREPASS { "perf clutter key-4 prepass" } else { "perf clutter key-1 opaque" }
}

/// One perf extra pipe (translation and pipeline), as before in [`extra_pipes`].
fn extra_job(device: &wgpu::Device, which: usize, kind: usize, key: u32, bins: &ExtraBins, records: u64) -> Result<Extra> {
    let label = extra_label(which);
    let t0 = std::time::Instant::now();
    let (vs, ps, marks) = extra_inputs(which, key, bins).map_err(bad)?;
    let pair = tr::translate_draw(&vs, &ps, records).map_err(bad)?;
    println!("906 {label} VS key {key}: HOST POLICY precise-refused, all {} precise marks cleared before one lift ({} ms)", marks + pair.cleared.len(), t0.elapsed().as_millis());
    make_extra_pipeline(device, kind, which == PREPASS, false, &pair, label)
}

/// The (kind, VS key) order of the Standard pipes.
fn standard_pipeline_slots() -> [(usize, u32); 2] {
    [(0, tr::VS_KEY_PLAIN), (1, tr::VS_KEY_COLOUR)]
}

/// The Standard pipes' payloads (VS container, permuted PS), as before in [`standard_pipes`].
fn load_standard_binaries(read: &ReadAsset<'_>) -> std::result::Result<(Vec<u8>, Vec<u8>), String> {
    read(tr::VS_BIN).and_then(|vs| {
        let path = crate::standard_translate::PS_BIN;
        let ps = tr::permutation(&read(path)?, crate::standard_translate::PERMUTATION, path)?;
        Ok((vs, ps))
    })
}

/// The depth and opaque Standard pipes of one kind, as before in [`standard_pipes`].
fn build_standard_pipeline(device: &wgpu::Device, kind: usize, key: u32, vs: &[u8], ps: &[u8], records: u64) -> Result<[Extra; 2]> {
    let mut vs = tr::permutation(vs, key, tr::VS_BIN).map_err(bad)?;
    clear_extra_precise(&mut vs).map_err(bad)?;
    let pair = tr::translate_draw(&vs, ps, records).map_err(bad)?;
    let depth = make_extra_pipeline(device, kind, true, true, &pair, "clutter Standard key-4 depth")?;
    let opaque = make_extra_pipeline(device, kind, false, false, &pair, "clutter Standard key-1 opaque")?;
    Ok([depth, opaque])
}

/// Runs `jobs` on scoped threads at the same
/// time (each pipeline's DXC compile on its own core when the DXIL cache is cold) and returns the results in job
/// order. A job whose thread cannot start runs on this thread. Each job creates its pipelines (and their wgpu error
/// scopes) on its own thread, as before on this one. `D2R_CLUTTER_PIPES=0`: one after the other on this thread.
fn build_pipelines<'a, T: Send>(jobs: Vec<Box<dyn FnOnce() -> T + Send + 'a>>) -> Vec<T> {
    if !parallel_clutter_pipelines_enabled() || jobs.len() < 2 {
        return jobs.into_iter().map(|j| j()).collect();
    }
    type Slot<'a, T> = std::sync::Arc<std::sync::Mutex<Option<Box<dyn FnOnce() -> T + Send + 'a>>>>;
    let base = std::thread::current().name().unwrap_or("clutter").to_string();
    std::thread::scope(|scope| {
        let mut started = Vec::new();
        for (n, job) in jobs.into_iter().enumerate() {
            // the job stays in its slot until its thread takes it: a thread that cannot start leaves it for this one
            let slot: Slot<'a, T> = std::sync::Arc::new(std::sync::Mutex::new(Some(job)));
            let theirs = slot.clone();
            let handle = std::thread::Builder::new()
                .name(format!("{base} pipes0130-{n}"))
                .spawn_scoped(scope, move || {
                    let job = theirs.lock().unwrap_or_else(|p| p.into_inner()).take();
                    job.map(|j| j())
                })
                .ok();
            started.push((handle, slot));
        }
        started
            .into_iter()
            .map(|(handle, slot)| {
                let ran = handle.and_then(|h| h.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
                match ran {
                    Some(t) => t,
                    None => (slot.lock().unwrap_or_else(|p| p.into_inner()).take().expect("pipes0130: a job runs once"))(),
                }
            })
            .collect()
    })
}

fn parallel_clutter_pipelines_enabled() -> bool {
    std::env::var("D2R_CLUTTER_PIPES").map_or(true, |v| v.trim() != "0")
}

fn standard_pipes(device: &wgpu::Device, read: &ReadAsset<'_>, records: u64, kinds: [bool; 2], status: &mut Vec<String>) -> [Option<[Extra; 2]>; 2] {
    let mut out = [None, None];
    if !kinds.into_iter().any(|used| used) {
        return out;
    }
    let (vs, ps) = match load_standard_binaries(read) {
        Ok(bins) => bins,
        Err(e) => {
            status.push(format!("Standard shader payloads withheld ({e})"));
            return out;
        }
    };
    // Both kinds at the same time (build_pipelines); statuses keep the kind order.
    let mut jobs = Vec::new();
    let mut slots = Vec::new();
    for (kind, key) in standard_pipeline_slots() {
        if !kinds[kind] {
            continue;
        }
        let (vs, ps) = (&vs, &ps);
        slots.push((kind, key));
        jobs.push(Box::new(move || build_standard_pipeline(device, kind, key, vs, ps, records)) as Box<dyn FnOnce() -> Result<[Extra; 2]> + Send + '_>);
    }
    for ((kind, key), made) in slots.into_iter().zip(build_pipelines(jobs)) {
        match made {
            Ok(pipes) => out[kind] = Some(pipes),
            Err(e) => status.push(format!("Standard VS key {key} withheld ({e})")),
        }
    }
    out
}

fn make_extra_pipeline(device: &wgpu::Device, kind: usize, depth_write: bool, vertex_only: bool, pair: &tr::DrawPair, label: &str) -> Result<Extra> {
    use wgpu::util::DeviceExt;
    let module = |text: &str| crate::shader_checks::game_module(device, wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(text.into()) });
    let draw = pair.prepared.vertex.draw_transport().map_err(bad)?.map(|d| (d.group, d.binding, d.uniform_bytes, d.first_instance_offset));
    let vs = crate::shader_checks::depth_vertex_wgsl(device, label, pair.prepared.vertex.wgsl().map_err(bad)?).map_err(bad)?;
    let (ps, pixel) = if vertex_only {
        (None, CallerContract { revision: pair.pixel.revision.clone(), resources: Vec::new() })
    } else {
        (Some(module(pair.prepared.fragment.wgsl().map_err(bad)?)), pair.pixel.clone())
    };
    let mut entries = g::layout_entries(&pair.vertex, &pixel, draw).map_err(bad)?;
    let tblend = tblend_layout(&mut entries, &pixel);
    let layout = g::LayoutParts::build(device, &entries);
    let locations = g::vertex_locations(pair.prepared.vertex.manifest()).map_err(bad)?;
    let depth_format = crate::scene_marks::scene_depth_format(device);
    let state = if kind == 0 {
        crate::map_foliage::pipeline_state20_with(depth_format)
    } else {
        crate::map_foliage::pipeline_state_with(depth_format)
    }
    .reversed_depth();
    let attributes: Vec<wgpu::VertexAttribute> = state.vertex.iter()
        .filter(|(semantic, _, _)| locations.iter().any(|(index, _)| semantic == index))
        .map(|(semantic, format, offset)| wgpu::VertexAttribute { format: *format, offset: *offset, shader_location: *semantic })
        .collect();
    let targets = crate::formats::opaque_formats().map(|format| Some(wgpu::ColorTargetState {
        format,
        blend: None,
        write_mask: if depth_write { wgpu::ColorWrites::empty() } else { wgpu::ColorWrites::ALL },
    }));
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let make = |primitive: wgpu::PrimitiveState| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout.pipeline_layout),
        vertex: wgpu::VertexState {
            module: &vs,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout { array_stride: state.stride, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attributes })],
        },
        primitive,
        depth_stencil: Some(wgpu::DepthStencilState {
            format: state.depth.format,
            depth_write_enabled: Some(depth_write),
            depth_compare: Some(if depth_write { wgpu::CompareFunction::Greater } else { wgpu::CompareFunction::Equal }),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: ps.as_ref().map(|module| wgpu::FragmentState {
            module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    });
    let pipeline = make(state.primitive);
    // The cull BACK variant for `IsDoubleSided` 0 parts (`clutter_cull`).
    let pipeline_back = clutter_part_cull_face().map(|face| make(wgpu::PrimitiveState { cull_mode: Some(face), ..state.primitive }));
    if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
        return Err(bad(format!("{label}: pipeline validation: {e}")));
    }
    let words = draw.map(|(_, _, n, _)| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("clutter draw words (first instance 0)"), contents: &vec![0u8; n as usize], usage: wgpu::BufferUsages::UNIFORM }));
    Ok(Extra { pipeline, layouts: layout.bind_group_layouts, vertex: pair.vertex.clone(), pixel, draw, words, tblend, pipeline_back })
}

/// Which sampler a clutter sampler slot binds (see [`sampler_choice`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SamplerChoice {
    /// The region Foliage draw-0 sampler at the same (stage, register).
    Foliage,
    /// The compare=Never sampler.
    Never,
    /// The host sampler of this register.
    Host(u32),
    /// A plain sampler at a host comparison register that the program never samples.
    Unread,
}

impl SamplerChoice {
    /// The comparison flag of the sampler this choice binds, read from the descriptors that
    /// create those samplers. `foliage` is the Foliage sampler's flag (if one is bound there).
    pub fn comparison(self, foliage: Option<bool>) -> Result<bool> {
        Ok(match self {
            Self::Foliage => foliage.ok_or_else(|| bad("Foliage sampler choice without a Foliage sampler"))?,
            Self::Never => crate::map_foliage::never_comparison_sampler_descriptor().compare.is_some(),
            Self::Host(r) => crate::map_foliage::host_sampler_descriptor(r).map_err(bad)?.compare.is_some(),
            Self::Unread => unread_sampler_descriptor().compare.is_some(),
        })
    }
}

/// The plain sampler bound at a host comparison register that the program declares as a plain
/// sampler but the Foliage leaves unread (never sampled).
pub fn unread_sampler_descriptor() -> wgpu::SamplerDescriptor<'static> {
    let mut d = crate::map_foliage::never_comparison_sampler_descriptor();
    d.compare = None;
    d.label = Some("clutter unread declaration sampler (never sampled)");
    d
}

/// The sampler for a clutter sampler slot.
/// `comparison`: the layout's flag for the slot; `foliage`: the comparison flag of the region
/// Foliage draw-0 sampler at the same (stage, register), if there is one; `zero_users`: every
/// user texture of this comparison register (Foliage COMPARISON_USERS) the program binds is a
/// zero view.
/// GPU hold P6: the clutter PS reads comparison samplers s6/s7 that the region Foliage pair leaves
/// unread (bound there as plain samplers). Same rule as the Foliage: a
/// comparison sampler whose every bound user texture is a zero view samples with compare=Never;
/// otherwise the host comparison sampler of that register.
pub fn sampler_choice(comparison: bool, register: u32, stage: u32, foliage: Option<bool>, zero_users: bool) -> Result<SamplerChoice> {
    let host_comparison = register < 8 && crate::map_foliage::HostSampler::for_register(register).comparison;
    Ok(match foliage {
        Some(c) if c == comparison => SamplerChoice::Foliage,
        _ if comparison && stage == 1 && zero_users => SamplerChoice::Never,
        _ if comparison && host_comparison => SamplerChoice::Host(register),
        _ if comparison => return Err(bad(format!("no comparison sampler for s{register}"))),
        _ if host_comparison => SamplerChoice::Unread,
        _ => SamplerChoice::Host(register.min(7)),
    })
}

/// One window's Clutter bind groups (per draw, per group) and the Foliage draw-0 resource it was
/// built from (rebuilt when the window's Foliage binding changes).
pub struct ClutterBinding {
    first_draw: usize,
    groups: Vec<Option<Vec<wgpu::BindGroup>>>,
    /// Per extra pass, per draw (None: the pass has no pipeline for the draw's kind).
    extra_groups: [Vec<Option<Vec<wgpu::BindGroup>>>; EXTRA_PASSES],
    source: Option<g::BoundResource>,
    /// g8: built with the window's terrain-blend inputs.
    tblend: bool,
}
impl ClutterBinding {
    /// True while built from this Foliage window's current resources.
    pub fn built_from(&self, foliage: &g::FoliageWindowGpu) -> bool {
        match (&self.source, foliage.draw0_resources.first()) {
            (Some(g::BoundResource::Buffer { buffer: a, offset: x, .. }), Some((_, _, _, g::BoundResource::Buffer { buffer: b, offset: y, .. }))) => a == b && x == y,
            (Some(g::BoundResource::View { view: a, .. }), Some((_, _, _, g::BoundResource::View { view: b, .. }))) => a == b,
            (Some(g::BoundResource::Sampler { sampler: a, .. }), Some((_, _, _, g::BoundResource::Sampler { sampler: b, .. }))) => a == b,
            _ => false,
        }
    }
}

/// Shared handle.
pub type SharedClutterDraw = Arc<ClutterDraw>;

/// Pinned region-5 windows use this same biome in their terrain ring.
pub const DEFAULT_BIOME: &str = d2r_map::terrain_packet::ACT1_OUTDOORS;
/// Very High Environment Detail (stored value 5, the default), matching the terrain producer.
pub const DATA_SET: &str = "terrainDataUltra";

/// The clutter `terrainLayers` of the biome block the process Environment Detail selects, and
/// that block's name. The original biome parser picks `terrainDataLow/Med/High/Ultra` by the Environment Detail tier,
/// deserializes only that block's `terrainLayers` into the biome's one layer vector, and the Clutter encoder
/// builds the CB11 entries from that vector. Same selector and Ultra fallback as the grass rows, terrain CB4
/// and arrays (`d2r_quality::terrain::layers`), so one process never mixes blocks. Ultra (5) returns
/// [`DATA_SET`] and the former table bytes.
fn clutter_layers(biome: &serde_json::Value, environment_detail: u8) -> Result<(&'static str, &serde_json::Value)> {
    d2r_quality::terrain::layers(biome, environment_detail).ok_or_else(|| bad("biome has no terrainLayers"))
}

type DomainSlot = Arc<OnceLock<Option<Arc<ClutterDomain>>>>;

struct SharedDrawPipes {
    pipes: [Option<Arc<Pipe>>; 2],
    extra: [[Option<Arc<Extra>>; 2]; 2],
    status: Vec<String>,
}

struct SharedStandardPipe {
    pipes: Option<Arc<[Extra; 2]>>,
    status: Vec<String>,
}

/// GPU resources with the lifetime of their grass device. Biome tables and type numbering
/// are independent; compiled draw pipelines, placement CS, models and textures reached by
/// multiple tables are built or uploaded once.
#[derive(Default)]
pub struct ClutterDomains {
    domains: Mutex<BTreeMap<String, DomainSlot>>,
    assets: Mutex<Assets>,
    placement: OnceLock<std::result::Result<Arc<crate::map_clutter::ClutterPlacement>, String>>,
    draw_pipes: OnceLock<std::result::Result<SharedDrawPipes, String>>,
    standard_pipes: [OnceLock<SharedStandardPipe>; 2],
    terrain: OnceLock<std::result::Result<TerrainResources, String>>,
}

struct TerrainResources {
    zero: g::ZeroResources,
    samplers: g::HostSamplers,
}

/// Frame roots and donor images from a bound terrain window. The terrain producer also uses
/// this window's base bank and environment images for Standard model parts.
pub struct ClutterTerrainFrame<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub bank: &'a [u8],
    pub images: &'a [(u32, wgpu::TextureView)],
    pub standard: &'a crate::map_standard::StandardPipeline,
    pub ordinal: u64,
}

struct TerrainBinding {
    groups: ClutterBinding,
    roots: wgpu::Buffer,
    images: Vec<(u32, wgpu::TextureView)>,
    ordinal: Option<u64>,
}

impl ClutterDomains {
    fn slot(&self, biome: &str) -> DomainSlot {
        self.domains.lock().unwrap_or_else(|e| e.into_inner()).entry(biome.to_ascii_lowercase()).or_default().clone()
    }

    fn prefetch_needed(&self) -> (bool, bool) {
        (self.placement.get().is_none(), self.draw_pipes.get().is_none())
    }

    pub fn get(&self, biome: &str, device: &wgpu::Device, queue: &wgpu::Queue, height: bool) -> Option<Arc<ClutterDomain>> {
        if crate::stage_policy::skip_clutter() {
            return None; // The front-end stage skips the domain (off elsewhere; D2R_FE_CLUTTER=1 builds it)
        }
        if !crate::map_clutter::enabled() {
            return None;
        }
        let biome = biome.to_ascii_lowercase();
        self.slot(&biome).get_or_init(|| match ClutterDomain::new(&biome, device, queue, height, self) {
            Ok(Some(domain)) => {
                println!("{}", domain.line());
                for row in &domain.draw.status {
                    println!("clutter {biome}   {row}");
                }
                Some(Arc::new(domain))
            }
            Ok(None) => {
                println!("clutter {biome}: no terrain-layer clutter");
                None
            }
            Err(e) => {
                println!("clutter {biome} WITHHELD ({e})");
                None
            }
        }).clone()
    }
}

/// One biome's layer table and draw list, using the shared placement CS and assets.
pub struct ClutterDomain {
    placement: Arc<crate::map_clutter::ClutterPlacement>,
    pub table: ct::ClutterTable,
    pub draw: ClutterDraw,
    zero_root: wgpu::Buffer,
    pub receipt: serde_json::Value,
    probe: Probe,
    /// g8: CB10 rows 69..72 (biome slot 0, modes 0..3) from the biome's `terrainModelBlendSettings`.
    tblend_rows: Option<[[f32; 4]; 4]>,
}

/// g8: rows 69 + 4·slot + mode of one biome object: mode 0 = (0, 0, 12, 0); modes 1..3 =
/// (heightRange.x, heightRange.y, 12·noiseFrequency, noiseScale) of the presets low / medium / high (preset order =
/// parser registration order, HYPOTHESIS). `None` when the block has no complete `terrainModelBlendSettings`.
fn tblend_rows(block: &serde_json::Value) -> Option<[[f32; 4]; 4]> {
    let s = block.get("terrainModelBlendSettings")?;
    let mut rows = [[0.0, 0.0, 12.0, 0.0]; 4];
    for (m, name) in ["low", "medium", "high"].into_iter().enumerate() {
        let p = s.get(name)?;
        let f = |v: Option<&serde_json::Value>| v.and_then(serde_json::Value::as_f64).map(|x| x as f32);
        let h = p.get("heightRange")?;
        rows[m + 1] = [f(h.get("x"))?, f(h.get("y"))?, 12.0 * f(p.get("noiseFrequency"))?, f(p.get("noiseScale"))?];
    }
    Some(rows)
}

/// Diagnostic (off by default): `D2R_CLUTTER_TBROWS=x,y,z,w` replaces the terrain-blend rows of modes 1..3.
fn diag_rows() -> Option<[f32; 4]> {
    static V: std::sync::OnceLock<Option<[f32; 4]>> = std::sync::OnceLock::new();
    *V.get_or_init(|| {
        let v: Vec<f32> = std::env::var("D2R_CLUTTER_TBROWS").ok()?.split(',').filter_map(|t| t.trim().parse().ok()).collect();
        let r = <[f32; 4]>::try_from(v).ok()?;
        println!("clutter diagnostic tblend rows {r:?}");
        Some(r)
    })
}

/// Diagnostic (off by default): a world-unit pair from `name` (`dx,dz`).
fn diag_pair(name: &str) -> Option<[f32; 2]> {
    let v: Vec<f32> = std::env::var(name).ok()?.split(',').filter_map(|t| t.trim().parse().ok()).collect();
    <[f32; 2]>::try_from(v).ok()
}

/// g8: one window's terrain-blend inputs for the Clutter PS: the frame square's t35 ring and t41
/// height views (the placement's own inputs) and a Clutter-own PS CB10 = region Foliage draw 0's CB10 with rows
/// 3, 7..12, 47 (the frame placement constants, in our world frame), 52.w = 1 and 69..84 overlaid, copied every
/// frame in the placement encoder ([`ClutterDomain::record_place`]).
pub struct TBlendWindow {
    t35: wgpu::TextureView,
    t41: wgpu::TextureView,
    cb10: wgpu::Buffer,
    overlay: wgpu::Buffer,
    /// Region Foliage draw 0's PS CB10 (buffer, offset, size), recorded at bind.
    source: Mutex<Option<(wgpu::Buffer, u64, u64)>>,
    rows_set: std::sync::atomic::AtomicBool,
    primed: std::sync::atomic::AtomicBool,
}
/// Overlay byte ranges (offset, size): row 3, rows 7..12, row 47, row 52.w, rows 69..84.
const TBLEND_RANGES: [(u64, u64); 5] = [(3 * 16, 16), (7 * 16, 96), (47 * 16, 16), (52 * 16 + 12, 4), (69 * 16, 256)];

/// Diagnostics (GPU hold P7 drew nothing visible): bind / placement / draw counts printed once,
/// and with `D2R_CLUTTER_PROBE=1` a one-time readback of the per-type counters and the indirect
/// instance counts of a few windows.
#[derive(Default)]
struct Probe {
    bound: std::sync::atomic::AtomicU64,
    unbound: std::sync::atomic::AtomicU64,
    places: std::sync::atomic::AtomicU64,
    draw_calls: std::sync::atomic::AtomicU64,
    draws: std::sync::atomic::AtomicU64,
    terrain_draw_calls: std::sync::atomic::AtomicU64,
    /// Calls and draws of the other passes (Standard depth/colour, key 4, key 1), with or without region Foliage.
    extra_draw_calls: std::sync::atomic::AtomicU64,
    extra_draws: std::sync::atomic::AtomicU64,
    /// Set with `D2R_CLUTTER_PROBE=1`.
    device: Option<wgpu::Device>,
    reads: std::sync::Mutex<Vec<ProbeRead>>,
}
/// One window's counters (bytes 0..256) and indirect arguments (from 256) copied into `staging`
/// (state 0 copied, 1 map requested, 2 mapped, 3 failed, 4 printed).
struct ProbeRead {
    place: u64,
    staging: wgpu::Buffer,
    state: Arc<std::sync::atomic::AtomicU8>,
}
/// Placement call at which the probe copies start, the number of windows probed, and the
/// placement calls between a copy and its map request (the copy's frame is submitted by then).
/// A short hold places only a few windows per frame (P8b: 90 frames printed nothing at 400), so
/// the probe starts within the first frames.
const PROBE_FIRST: u64 = 4;
const PROBE_WINDOWS: usize = 6;
const PROBE_LAG: u64 = 16;
/// Placement and draw-call counts at which the stats line prints.
const STATS_AT: [u64; 3] = [4, 64, 512];
fn probe_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CLUTTER_PROBE").is_ok_and(|v| v.trim() == "1"))
}

impl Probe {
    fn stats(&self, at: &str, n: u64) {
        use std::sync::atomic::Ordering::Relaxed;
        println!(
            "clutter stats at {at} {n}: windows bound {}, not bound (grass inputs pending) {}, placements {}, weighted draw calls {}, draws {}; other passes draw calls {}, draws {} (terrain donor Standard colour calls {})",
            self.bound.load(Relaxed),
            self.unbound.load(Relaxed),
            self.places.load(Relaxed),
            self.draw_calls.load(Relaxed),
            self.draws.load(Relaxed),
            self.extra_draw_calls.load(Relaxed),
            self.extra_draws.load(Relaxed),
            self.terrain_draw_calls.load(Relaxed)
        );
    }
    fn extra(&self, draws: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        if draws != 0 {
            self.extra_draw_calls.fetch_add(1, Relaxed);
            self.extra_draws.fetch_add(draws as u64, Relaxed);
        }
    }
    fn place(&self, encoder: &mut wgpu::CommandEncoder, w: &crate::map_clutter::ClutterWindow) {
        use std::sync::atomic::Ordering::Relaxed;
        let n = self.places.fetch_add(1, Relaxed);
        if STATS_AT.contains(&n) {
            self.stats("placement", n);
        }
        let Some(device) = &self.device else { return };
        let Ok(mut reads) = self.reads.lock() else { return };
        for r in reads.iter_mut() {
            match r.state.load(Relaxed) {
                0 if n >= r.place + PROBE_LAG => {
                    r.state.store(1, Relaxed);
                    let s = r.state.clone();
                    r.staging.map_async(wgpu::MapMode::Read, .., move |res| s.store(if res.is_ok() { 2 } else { 3 }, Relaxed));
                }
                2 => {
                    let words: Vec<u32> = match r.staging.slice(..).get_mapped_range() {
                        Ok(m) => m.chunks(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect(),
                        Err(_) => vec![0; 64],
                    };
                    let counts: Vec<(usize, u32)> = words[..64].iter().copied().enumerate().filter(|(_, v)| *v != 0).collect();
                    let args: Vec<[u32; 2]> = words[64..].chunks(5).filter(|x| x.len() == 5).map(|x| [x[0], x[1]]).collect();
                    println!("clutter probe placement {}: counters (type, count) {counts:?}; indirect (index count, instance count) per draw {args:?}", r.place);
                    r.staging.unmap();
                    r.state.store(4, Relaxed);
                }
                3 => {
                    println!("clutter probe placement {}: map failed", r.place);
                    r.state.store(4, Relaxed);
                }
                _ => {}
            }
        }
        if n >= PROBE_FIRST && reads.len() < PROBE_WINDOWS {
            let counter = w.counter.size();
            let staging = device.create_buffer(&wgpu::BufferDescriptor { label: Some("clutter probe"), size: 256 + w.args.size(), usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            encoder.copy_buffer_to_buffer(&w.counter, 0, &staging, 0, counter.min(256));
            encoder.copy_buffer_to_buffer(&w.args, 0, &staging, 256, w.args.size());
            reads.push(ProbeRead { place: n, staging, state: Default::default() });
        }
    }
}

impl ClutterDomain {
    /// Reads the biome table and the models from the installed game files, translates the
    /// placement CS and the draw pairs. `height`: the grass placement reads t41 as the height
    /// pass's depth target.
    fn new(biome: &str, device: &wgpu::Device, queue: &wgpu::Queue, height: bool, cache: &ClutterDomains) -> Result<Option<Self>> {
        use wgpu::util::DeviceExt;
        let t0 = std::time::Instant::now();
        let gf = d2r_assets::gamefiles::active().ok_or_else(|| bad("GameFiles inactive (Clutter reads the installed biome, models and shaders)"))?;
        let read = |p: &str| gf.read(p).map_err(|e| format!("{p}: {}", e.0));
        let path = format!("data/hd/env/biome/{biome}.json");
        let b = read(&path).map_err(bad)?;
        let v: serde_json::Value = serde_json::from_slice(b.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&b)).map_err(bad)?;
        let extents = std::sync::Mutex::new(Vec::<String>::new());
        let extent = |declared: &str| -> [f32; 2] {
            let path = ct::lod0_path(&asset_path(declared));
            match cache.assets.lock().map_err(|_| bad("asset cache poisoned")).and_then(|mut assets| assets.model(&path, &read)) {
                Ok(m) => ct::model_extent(&m),
                Err(e) => {
                    if let Ok(mut l) = extents.lock() {
                        l.push(format!("{path}: {e}"));
                    }
                    [0.0; 2]
                }
            }
        };
        // The tier is fixed per process (`model_detail::settings` is read once), so the per-biome domain slot is
        // the whole identity; draw shader contracts use the canonical `contract_records()` capacity while each
        // window allocates only `records(&table)` slots.
        let (data_set, layers) = clutter_layers(&v, d2r_map::model_detail::settings().environment_detail)?;
        let tblend_rows = g::clutter_tblend().then(|| v.get(data_set).and_then(tblend_rows)).flatten();
        if g::clutter_tblend() {
            println!("clutter tblend {path} {data_set}: rows 69..72 {tblend_rows:?}");
        }
        // The same 10 layers as terrain CB4, the arrays and the grass rows.
        let table = ct::ClutterTable::new(&d2r_map::captured_inputs::capped_layers(layers), &extent).map_err(bad)?;
        let placed = table.placed_types();
        if placed.is_empty() {
            return Ok(None);
        }
        // The CS and extra-pair translations start now beside the weighted keys when not already cached;
        // the CS is taken after the draw pairs (only the placement below uses it).
        let (need_cs, need_extra) = cache.prefetch_needed();
        prefetch(&read, contract_records(), need_cs, need_extra);
        // The placement CS pipeline (1.3 s cold) is built beside the draw pipes
        // (its container read here, `read` stays on this thread); taken as before after the draw pipes.
        // D2R_CLUTTER_PIPES=0: after them, as before.
        let place_cs = |cs: std::result::Result<Vec<u8>, String>| -> std::result::Result<Arc<crate::map_clutter::ClutterPlacement>, String> {
            let cs = tr::translate(&tr::dxbc_from_container(&cs?)?)?;
            crate::map_clutter::ClutterPlacement::new(device, &cs, height).map(Arc::new).map_err(|e| e.to_string())
        };
        let (draw, early_place) = if parallel_clutter_pipelines_enabled() && cache.placement.get().is_none() {
            let cs = read(tr::CS_BIN);
            std::thread::scope(|scope| {
                let name = format!("{} placement (pipes0130)", std::thread::current().name().unwrap_or("clutter"));
                let place = std::thread::Builder::new().name(name).spawn_scoped(scope, || place_cs(cs));
                let draw = ClutterDraw::new(biome, device, queue, &table, &read, cache);
                let place = match place {
                    Ok(h) => h.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                    Err(e) => Err(format!("placement thread refused ({e})")),
                };
                (draw, Some(place))
            })
        } else {
            (ClutterDraw::new(biome, device, queue, &table, &read, cache), None)
        };
        let draw = draw?;
        let placement = cache.placement.get_or_init(|| match early_place {
            Some(Ok(p)) => Ok(p),
            // no thread or a refusal there: built here, as before
            _ => place_cs(read(tr::CS_BIN)),
        }).as_ref().map_err(bad)?.clone();
        let types = table.types.len();
        let zero_root = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("clutter zero root"), contents: &[0u8; tr::ROOT_BYTES as usize], usage: wgpu::BufferUsages::UNIFORM });
        let missing = extents.lock().map(|l| l.clone()).unwrap_or_default();
        let receipt = serde_json::json!({"biome":path,"data_set":data_set,"types":types,"placed":placed,"draws_per_window":draw.draws(),"shared_bytes":draw.bytes,"window_record_bytes":records(&table)*u64::from(tr::RECORD_STRIDE),"status":draw.status,"extent_errors":missing,"create_ms":t0.elapsed().as_secs_f64()*1e3,
            "host_policy":["LOD0 models","Foliage keeps its draw-0 frame roots and material map override (ClutterMaterial packing UNRESOLVED)","Standard binds the original material scalar block, with terrain frame roots and Standard lighting resources where region Foliage is absent","indirect instance count = the type's counter (game's argument construction UNRESOLVED)"]});
        crate::clutter_rec_dump::domain(device, biome, &table.types);
        let probe = Probe { device: probe_on().then(|| device.clone()), ..Default::default() };
        if probe.device.is_some() {
            let models: Vec<_> = draw.types.iter().map(|t| {
                let standard = t.parts.iter().filter(|p| p.material_root.is_some()).count();
                (t.ty, &table.types[t.ty as usize], standard, t.parts.len() - standard)
            }).collect();
            println!("clutter {biome} probe (type, model, Standard parts, Foliage parts): {models:?}");
        }
        Ok(Some(Self { placement, table, draw, zero_root, receipt, probe, tblend_rows }))
    }
    /// One line for the console.
    pub fn line(&self) -> String {
        format!("clutter {}: {} types, {} draws/window, {:.1} MiB new shared assets, {:.1} MiB records/window, {:.0} ms; {} status entries", self.receipt["biome"], self.receipt["types"], self.draw.draws(), self.draw.bytes as f64 / 1048576.0, self.receipt["window_record_bytes"].as_f64().unwrap_or(0.0) / 1048576.0, self.receipt["create_ms"].as_f64().unwrap_or(0.0), self.draw.status.len())
    }
    /// The window's placement state (None while its grass inputs are not bound).
    pub fn bind_window(&self, device: &wgpu::Device, grass: &crate::map_grass_placement::PlacementPipeline, w: &crate::map_grass_placement::WindowPlacement) -> Result<Option<ClutterWindowState>> {
        if self.draw.draws() == 0 {
            return Ok(None);
        }
        self.bind_layout(device, grass, w, records(&self.table), &self.draw.arg_rows())
    }

    fn bind_layout(&self, device: &wgpu::Device, grass: &crate::map_grass_placement::PlacementPipeline, w: &crate::map_grass_placement::WindowPlacement, elements: u64, rows: &[ct::frame::ArgRow]) -> Result<Option<ClutterWindowState>> {
        let tblend = match (self.tblend_rows, w.input_view(grass, 35), w.input_view(grass, 41)) {
            (Some(_), Some(t35), Some(t41)) => {
                let buffer = |label, usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: u64::from(tr::ROOT_BYTES), usage, mapped_at_creation: false });
                Some(TBlendWindow {
                    t35,
                    t41,
                    cb10: buffer("clutter PS CB10 (terrain blend)", wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST),
                    overlay: buffer("clutter CB10 overlay rows", wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST),
                    source: Mutex::new(None),
                    rows_set: Default::default(),
                    primed: Default::default(),
                })
            }
            _ => None,
        };
        let state = self.placement.bind(device, grass, w, elements, rows)?.map(|place| ClutterWindowState { place, draw: Default::default(), tblend });
        let n = if state.is_some() { &self.probe.bound } else { &self.probe.unbound };
        if n.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 2 {
            println!("clutter window {}", if state.is_some() { "bound" } else { "NOT bound (grass t36/t41 inputs not bound yet; no retry)" });
        }
        Ok(state)
    }
    /// g8: the frame placement's CB10 (`cb10`, 928 B, after the grassref shift by `d`) gives the
    /// overlay rows 3 and 47 (moved back to our world frame, where the Clutter PS sees world positions and the t41
    /// square sits) and 7..12 (ring cell biome-slot mask); 52.w = 1 and rows 69..84 = biome slot 0 (cleared,
    /// then each listed biome object's 4 rows; the camp lists act1_outdoors
    /// only, HYPOTHESIS slot 0). Written before the placement encoder is submitted.
    pub fn set_frame_rows(&self, queue: &wgpu::Queue, w: &ClutterWindowState, cb10: &[u8], d: Option<[f32; 2]>) {
        let (Some(tb), Some(rows)) = (&w.tblend, self.tblend_rows) else { return };
        if cb10.len() < 48 * 16 {
            return;
        }
        Self::write_overlay(queue, tb, cb10, d, None, [(0, rows)], &mut vec![0; tr::ROOT_BYTES as usize]);
    }

    fn write_overlay(queue: &wgpu::Queue, tb: &TBlendWindow, cb10: &[u8], d: Option<[f32; 2]>, cells: Option<&[u8; 96]>, biomes: impl IntoIterator<Item = (u8, [[f32; 4]; 4])>, o: &mut [u8]) {
        o[3 * 16..13 * 16].copy_from_slice(&cb10[3 * 16..13 * 16]);
        if let Some(cells) = cells {
            o[7 * 16..13 * 16].copy_from_slice(cells);
        }
        o[47 * 16..48 * 16].copy_from_slice(&cb10[47 * 16..48 * 16]);
        if let Some([dx, dz]) = d {
            for (row, delta) in [(3usize, [dx, dz]), (47, [dx, dz])] {
                for (c, v) in [(2usize, delta[0]), (3, delta[1])] {
                    let at = row * 16 + c * 4;
                    let x = f32::from_le_bytes(o[at..at + 4].try_into().unwrap()) - v;
                    o[at..at + 4].copy_from_slice(&x.to_le_bytes());
                }
            }
        }
        if let Some([dx, dz]) = diag_pair("D2R_CLUTTER_TBR3SHIFT") {
            for (c, v) in [(2usize, dx), (3, dz)] {
                let at = 3 * 16 + c * 4;
                let x = f32::from_le_bytes(o[at..at + 4].try_into().unwrap()) + v;
                o[at..at + 4].copy_from_slice(&x.to_le_bytes());
            }
        }
        o[52 * 16 + 12..52 * 16 + 16].copy_from_slice(&1u32.to_le_bytes());
        combined::write_blend_rows(o, biomes, diag_rows());
        queue.write_buffer(&tb.overlay, 0, o);
        if !tb.rows_set.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let words: Vec<u32> = o[7 * 16..13 * 16].chunks(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
            let mut slots = std::collections::BTreeMap::<u32, u32>::new();
            for cell in 0..324u32 {
                let word = words[(cell >> 6) as usize * 4 + ((cell >> 4) & 3) as usize];
                *slots.entry((word >> ((cell & 15) * 2)) & 3).or_default() += 1;
            }
            let fl = |at: usize| f32::from_le_bytes(o[at..at + 4].try_into().unwrap());
            println!("clutter tblend rows: row3.zw ({:.2}, {:.2}) row47.zw ({:.2}, {:.2}) d {d:?}; ring cell biome slots (slot: cells) {slots:?}", fl(3 * 16 + 8), fl(3 * 16 + 12), fl(47 * 16 + 8), fl(47 * 16 + 12));
        }
    }
    /// The window's placement dispatch (right after its grass placement: same CBs, same t41).
    pub fn record_place(&self, encoder: &mut wgpu::CommandEncoder, w: &ClutterWindowState) {
        self.placement.record(encoder, &w.place);
        // Refresh the previously selected donor. A mixed frame can also select
        // a new donor after placement and before the first foliage pass.
        if let Some(tb) = &w.tblend {
            tb.refresh(encoder);
        }
        self.probe.place(encoder, &w.place);
        crate::clutter_rec_dump::place(encoder, &w.place);
    }
    /// The window's draws into the open Foliage OIT pass.
    pub fn record_draw(&self, device: &wgpu::Device, pass: &mut wgpu::RenderPass<'_>, w: &ClutterWindowState, foliage: &g::FoliageWindowGpu, zero: &g::ZeroResources, samplers: &g::HostSamplers) -> Result<usize> {
        self.record_foliage(device, pass, w, &w.draw, foliage, zero, samplers, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn record_foliage(&self, device: &wgpu::Device, pass: &mut wgpu::RenderPass<'_>, w: &ClutterWindowState, draw: &WindowDraw, foliage: &g::FoliageWindowGpu, zero: &g::ZeroResources, samplers: &g::HostSamplers, which: Option<usize>) -> Result<usize> {
        let mut slot = draw.binding.lock().map_err(|_| bad("binding poisoned"))?;
        let tb = w.tblend.as_ref().and_then(|tb| {
            let ready = tb.select(blend::donor(foliage));
            #[cfg(test)]
            if draw.range.is_some() {
                tb.check_live_donor(ready);
            }
            ready.then_some(tb)
        });
        if !slot.as_ref().is_some_and(|b| b.built_from(foliage) && b.tblend == tb.is_some()) {
            *slot = Some(self.draw.bind(device, &w.place.records, &foliage.draw0_resources, zero, samplers, &self.zero_root, true, tb, draw.range)?);
        }
        if let Some(which) = which {
            let draws = self.draw.record_extra(pass, slot.as_ref().unwrap(), &w.place.args, which);
            self.probe.extra(draws);
            return Ok(draws);
        }
        let n = self.draw.record(pass, slot.as_ref().unwrap(), &w.place.args);
        let calls = self.probe.draw_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.probe.draws.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
        if STATS_AT.contains(&calls) {
            self.probe.stats("draw call", calls);
        }
        Ok(n)
    }
}

impl ClutterDomain {
    /// The window's draws of one extra original pass (`PREPASS` / `OPAQUE`)
    /// into an open pass over the HDR + normal targets and the scene depth (after its placement this frame).
    pub fn record_extra(&self, device: &wgpu::Device, pass: &mut wgpu::RenderPass<'_>, w: &ClutterWindowState, foliage: &g::FoliageWindowGpu, zero: &g::ZeroResources, samplers: &g::HostSamplers, which: usize) -> Result<usize> {
        self.record_foliage(device, pass, w, &w.draw, foliage, zero, samplers, Some(which))
    }

    /// If the window has no Foliage draws, bind the Standard environment supplied by its
    /// terrain packet. Both depth and opaque shading consume the same staged camera roots.
    pub fn record_terrain_extra(&self, cache: &ClutterDomains, pass: &mut wgpu::RenderPass<'_>, w: &ClutterWindowState, frame: &ClutterTerrainFrame<'_>, which: usize) -> Result<usize> {
        self.record_terrain_at(cache, pass, w, &w.draw, frame, which, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn record_terrain_at(&self, cache: &ClutterDomains, pass: &mut wgpu::RenderPass<'_>, w: &ClutterWindowState, draw: &WindowDraw, frame: &ClutterTerrainFrame<'_>, which: usize, overlay: Option<&[u8]>) -> Result<usize> {
        if !self.draw.types.iter().flat_map(|t| t.parts.iter()).any(|p| self.draw.extra_pipe(p, which).is_some()) {
            return Ok(0);
        }
        let root_size = u64::from(tr::ROOT_BYTES);
        if frame.bank.len() as u64 != root_size * 28 {
            return Err(bad("terrain donor bank must contain 28 roots"));
        }
        let mut slot = draw.terrain.lock().map_err(|_| bad("terrain binding poisoned"))?;
        if !slot.as_ref().is_some_and(|s| s.images == frame.images) {
            use g::BoundResource as B;
            use RegisterClass as C;
            let shared = cache.terrain.get_or_init(|| Ok(TerrainResources {
                zero: g::ZeroResources::new(frame.device, frame.queue),
                samplers: g::HostSamplers::new(frame.device)?,
            })).as_ref().map_err(bad)?;
            let roots = frame.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("clutter terrain donor frame roots"),
                size: root_size * 28,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let uniform = |root: u32| B::Buffer { buffer: roots.clone(), offset: u64::from(root) * root_size, size: root_size };
            let mut src = vec![(0, C::ConstantBuffer, 3, uniform(3)), (0, C::ConstantBuffer, 10, uniform(10))];
            src.extend((0..14).map(|r| (1, C::ConstantBuffer, r, uniform(14 + r))));
            src.extend([4, 5, 8].into_iter().zip(&frame.standard.lights).map(|(r, buffer)| (1, C::ShaderResource, r, B::Buffer { buffer: buffer.clone(), offset: 0, size: buffer.size() })));
            src.extend([0, 1].map(|r| (1, C::Sampler, r, B::Sampler { sampler: frame.standard.sampler(r as usize).clone(), comparison: false })));
            src.extend(frame.images.iter().map(|(r, view)| (1, C::ShaderResource, *r, B::View { view: view.clone(), zero: false })));
            let tb = overlay.and(w.tblend.as_ref());
            let groups = self.draw.bind(frame.device, &w.place.records, &src, &shared.zero, &shared.samplers, &self.zero_root, false, tb, draw.range)?;
            *slot = Some(TerrainBinding { groups, roots, images: frame.images.to_vec(), ordinal: None });
        }
        let terrain = slot.as_mut().expect("terrain bind groups prepared");
        if terrain.ordinal != Some(frame.ordinal) {
            frame.queue.write_buffer(&terrain.roots, 0, frame.bank);
            // The terrain donor supplies its own PS CB10 at root 14 + 10.
            // Preserve all other roots and the donor's lighting constants.
            if let Some(bytes) = overlay {
                for (offset, size) in TBLEND_RANGES {
                    frame.queue.write_buffer(&terrain.roots, 24 * root_size + offset, &bytes[offset as usize..(offset + size) as usize]);
                }
            }
            terrain.ordinal = Some(frame.ordinal);
        }
        let draws = self.draw.record_extra(pass, &terrain.groups, &w.place.args, which);
        self.probe.extra(draws);
        if draws != 0 && which == STANDARD_COLOUR {
            let n = self.probe.terrain_draw_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n == 0 {
                println!("clutter {}: {draws} Standard indirect draws using the terrain donor", self.receipt["biome"]);
            }
        }
        Ok(draws)
    }
}

/// One grass window's Clutter: its placement state and its draw bind groups.
pub struct ClutterWindowState {
    pub place: crate::map_clutter::ClutterWindow,
    draw: WindowDraw,
    /// g8: terrain-blend inputs (None: switch off or the grass inputs lack t35 / t41).
    tblend: Option<TBlendWindow>,
}
#[derive(Default)]
struct WindowDraw {
    range: Option<DrawRange>,
    binding: Mutex<Option<ClutterBinding>>,
    terrain: Mutex<Option<TerrainBinding>>,
}
#[cfg(test)]
mod clutter_weighted_depth_tests {
    use super::clutter_weighted_state;
    use wgpu::CompareFunction::{Greater, GreaterEqual};

    #[test]
    fn weighted_clutter_excludes_equal_depth_on_both_layouts() {
        for (raw20, stride) in [(true, 20), (false, 24)] {
            let state = clutter_weighted_state(raw20, None);
            assert_eq!(state.stride, stride);
            assert_eq!(state.depth.depth_compare, Some(Greater));
            assert_eq!(state.depth.depth_write_enabled, Some(false));
            assert_eq!(state.primitive.cull_mode, None);
            assert_eq!(state.primitive.front_face, wgpu::FrontFace::Ccw);
        }
    }

    #[test]
    fn rollback_restores_region_default_and_only_changes_depth_compare() {
        for raw20 in [true, false] {
            let mut active = clutter_weighted_state(raw20, Some("1"));
            let previous = clutter_weighted_state(raw20, Some(" 0 "));
            assert_eq!(active.depth.depth_compare, Some(Greater));
            assert_eq!(previous.depth.depth_compare, Some(GreaterEqual));
            active.depth.depth_compare = Some(GreaterEqual);
            assert_eq!(active.depth, previous.depth);
            assert_eq!(active.primitive, previous.primitive);
            assert_eq!(active.targets, previous.targets);
            assert_eq!(active.vertex, previous.vertex);
        }
    }
}

#[cfg(test)]
mod clutter_xform_tests {
    use d2r_map::generation::model_import as mi;

    fn field(name: &str, kind: u32, offset: u32, size: u32) -> mi::RawField {
        mi::RawField { name: name.into(), kind, array: 4, offset, size }
    }

    fn block() -> mi::RawBlock {
        let mut row = Vec::new();
        for v in [100i16, 200, -300, 7] {
            row.extend_from_slice(&v.to_le_bytes());
        }
        row.extend_from_slice(&[10i8 as u8, 20, (-30i8) as u8, 0]);
        row.extend_from_slice(&[40i8 as u8, (-50i8) as u8, 60, 127]);
        row.extend_from_slice(&[0x00, 0x3c, 0x00, 0xbc]);
        mi::RawBlock {
            count: 1,
            stride: row.len() as u32,
            fields: vec![
                field("Position", 17, 0, 8),
                field("Normal", 13, 8, 4),
                field("Tangent", 13, 12, 4),
                field("TextureCoordinates0", 21, 16, 4),
            ],
            bytes: row,
        }
    }

    #[test]
    fn parse_accepts_turn_and_mirx_only() {
        assert_eq!(super::parse_xform(Some(" turn ")), Some(super::Xform::Turn));
        assert_eq!(super::parse_xform(Some("mirx")), Some(super::Xform::MirrorX));
        assert_eq!(super::parse_xform(Some("back")), None);
        assert_eq!(super::parse_xform(None), None);
    }

    #[test]
    fn turn_negates_x_and_z_and_mirx_negates_x_and_handedness() {
        let raw = block();
        let t = super::xform_rows(&raw, super::Xform::Turn);
        let i16_at = |r: &[u8], o: usize| i16::from_le_bytes([r[o], r[o + 1]]);
        assert_eq!([i16_at(&t, 0), i16_at(&t, 2), i16_at(&t, 4), i16_at(&t, 6)], [-100, 200, 300, 7]);
        assert_eq!(&t[8..12], &[(-10i8) as u8, 20, 30, 0]);
        assert_eq!(&t[12..16], &[(-40i8) as u8, (-50i8) as u8, (-60i8) as u8, 127]);
        assert_eq!(&t[16..20], &raw.bytes[16..20]);
        let m = super::xform_rows(&raw, super::Xform::MirrorX);
        assert_eq!([i16_at(&m, 0), i16_at(&m, 2), i16_at(&m, 4), i16_at(&m, 6)], [-100, 200, -300, 7]);
        assert_eq!(&m[8..12], &[(-10i8) as u8, 20, (-30i8) as u8, 0]);
        assert_eq!(&m[12..16], &[(-40i8) as u8, (-50i8) as u8, 60, (-127i8) as u8]);
        assert_eq!(&m[16..20], &raw.bytes[16..20]);
    }
}

#[cfg(test)]
mod weed_backface_tests {
    use super::{ClutterCulling, asset_path, mi, part_culls, weed_blade, weed_cull_enabled};

    #[test]
    fn only_exact_outdoors_domain_can_activate_weed_culling() {
        for biome in ["act3_kurast", "act1_tristram", "act1_court", "act1_outdoors_extra", "outdoors", ""] {
            let other = ClutterCulling::new(biome, true, None, || panic!("weed switch read for {biome}"));
            assert!(!other.selects_variant(true, true));
            assert!(!other.selects_variant(true, false));
            assert!(other.selects_variant(false, false));
        }
        let rollback = ClutterCulling::new("act1_outdoors", true, None, || false);
        assert!(!rollback.selects_variant(true, true));
    }

    #[test]
    fn installed_decorator_blades_and_mats_are_distinct_at_each_lod() {
        let game = d2r_assets::gamefiles::require();
        let dir = "data/hd/env/model/global/decorator/act1/outdoors/act1_outdoors_weeds";
        for (stem, blade) in [
            ("weeds01", true), ("weeds02", true), ("weeds03", true),
            ("weeds_patch01", false), ("weeds_dark_patch01", false),
        ] {
            for lod in 0..=4 {
                let path = format!("{dir}/{stem}_lod{lod}.model");
                let bytes = game.read_io(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
                let model = mi::import_model(&path, &bytes).unwrap();
                assert!(!model.parts.is_empty(), "{path}");
                for part in &model.parts {
                    let mat = &model.materials[part.material_row.unwrap()];
                    let stride = model.raw[part.raw_mesh].vertices.as_ref().unwrap().stride;
                    assert_eq!(mat.grunge.is_double_sided, 1, "{path}");
                    // Both domains use the same path-cached facts, in either load order.
                    let cached_blade = weed_blade(&path, mat, stride);
                    assert_eq!(cached_blade, blade, "{path}");
                    for order in [["act1_outdoors", "act3_kurast"], ["act3_kurast", "act1_outdoors"]] {
                        let domains = order.map(|biome| ClutterCulling::new(biome, true, None, || true));
                        for (biome, domain) in order.into_iter().zip(domains) {
                            assert_eq!(
                                domain.selects_variant(true, cached_blade),
                                biome == "act1_outdoors" && blade,
                                "{biome} {path}",
                            );
                        }
                    }
                    if blade {
                        assert!(!weed_blade(&path, mat, 20));
                        assert!(!weed_blade(&path.replace("weeds0", "act1_weeds0"), mat, stride));
                        assert!(!weed_blade(&path.replace("/decorator/", "/foliage/"), mat, stride));
                        assert!(!weed_blade(&path.replace(stem, "weeds04"), mat, stride));
                        let mut standard = mat.clone();
                        standard.alpha_threshold_enabled = None;
                        assert!(!weed_blade(&path, &standard, stride));
                        let mixed = path.to_ascii_uppercase().replace('/', "\\");
                        assert!(weed_blade(&asset_path(&mixed), mat, stride));
                    }
                }
            }
        }
    }

    #[test]
    fn rollback_and_explicit_face_diagnostics_keep_material_semantics() {
        use wgpu::Face::{Back, Front};
        assert!(part_culls(true, weed_cull_enabled(None), true, None));
        assert!(!part_culls(true, weed_cull_enabled(Some(" 0 ")), true, None));
        assert!(!part_culls(true, false, true, None));
        assert!(!part_culls(true, true, false, None));
        assert!(part_culls(false, false, true, None));
        assert!(!part_culls(false, false, false, None));
        for weed in [true, false] {
            assert!(part_culls(true, weed, true, Some(Front)));
            assert!(part_culls(true, weed, false, Some(Back)));
        }
        assert!(!part_culls(false, false, true, Some(Front)));
    }
}

#[cfg(test)]
mod clutter_hide_tests {
    #[test]
    fn hide_list_matches_model_stems_only() {
        let list = super::hide_list(Some(" Weeds01, weeds02 ,,weeds03 "));
        assert_eq!(list, ["weeds01", "weeds02", "weeds03"]);
        let p = "data/hd/env/model/global/decorator/act1/outdoors/act1_outdoors_weeds/";
        assert!(super::hidden(&list, &format!("{p}weeds01_lod0.model")));
        assert!(super::hidden(&list, &format!("{p}WEEDS03.model")));
        assert!(!super::hidden(&list, &format!("{p}weeds_patch01_lod0.model")));
        assert!(!super::hidden(&list, &format!("{p}weeds_dark_patch01_lod0.model")));
        assert!(super::hide_list(None).is_empty());
        assert!(super::hide_list(Some(" , ")).is_empty());
        assert!(!super::hidden(&[], &format!("{p}weeds01_lod0.model")));
    }
}

#[cfg(test)]
mod clutterpre_tests {
    #[test]
    fn on_unless_either_switch_is_zero() {
        assert!(super::clutterpre_on(None, None));
        assert!(super::clutterpre_on(Some("1"), Some("")));
        assert!(!super::clutterpre_on(Some(" 0"), None));
        assert!(!super::clutterpre_on(None, Some("0")));
    }
}

#[cfg(test)]
mod clutter_biome_tests {
    use super::*;

    #[test]
    fn biome_slots_are_independent_across_switches() {
        let cache = ClutterDomains::default();
        let camp = cache.slot(DEFAULT_BIOME);
        let river = cache.slot("act4_lava");
        assert!(!Arc::ptr_eq(&camp, &river));
        assert!(camp.set(None).is_ok());
        assert!(river.get().is_none());
        assert!(Arc::ptr_eq(&river, &cache.slot("ACT4_LAVA")));
        assert!(Arc::ptr_eq(&camp, &cache.slot(DEFAULT_BIOME)));
    }

    #[test]
    fn clutter_detail_scales_alpha_and_gates_weighted_only() {
        use d2r_quality::QualitySettings;
        for (word, stored, cutoff, weighted) in [
            ("low", 2u8, 0.26f32, false),
            ("medium", 3, 0.26, false),
            ("high", 4, 0.52, true),
            ("very-high", 5, 0.52, true),
        ] {
            for value in [word.to_owned(), stored.to_string()] {
                let settings = QualitySettings::default().with_env(|k| (k == "D2R_ENVIRONMENT_DETAIL").then(|| value.clone()));
                assert_eq!(settings.environment_detail, stored);
                let detail = ClutterDetail::new(&settings);
                assert_eq!(detail.threshold_bits(0.52f32.to_bits()), cutoff.to_bits());
                assert_eq!(detail.weighted, weighted);
                assert_eq!(detail.admit_extra(false), !weighted);
                assert!(detail.admit_extra(true));
            }
        }
    }

    #[test]
    fn clutter_detail_keeps_complete_unweighted_layouts_independently() {
        use d2r_quality::{QualitySettings, Row};
        let mut settings = QualitySettings::default();
        for tier in [2, 3] {
            settings.set(Row::EnvironmentDetail, tier);
            let detail = ClutterDetail::new(&settings);
            for kind in 0..2 {
                for missing in [PREPASS, OPAQUE] {
                    let mut passes = [[Some(4), Some(4)], [Some(1), Some(1)]];
                    passes[missing][kind] = None;
                    detail.keep_complete_pairs(&mut passes);
                    assert_eq!(passes[PREPASS][kind], None);
                    assert_eq!(passes[OPAQUE][kind], None);
                    assert_eq!(passes[PREPASS][1 - kind], Some(4));
                    assert_eq!(passes[OPAQUE][1 - kind], Some(1));
                }
            }
        }
        let full = ClutterDetail::new(&QualitySettings::default());
        let original = [[Some(4), None], [None, Some(1)]];
        let mut passes = original;
        full.keep_complete_pairs(&mut passes);
        assert_eq!(passes, original);
    }

    #[test]
    fn clutter_detail_defaults_and_fallbacks_preserve_material_policy() {
        use d2r_quality::{QualitySettings, Row};
        let mut settings = QualitySettings::default();
        assert_eq!(settings.environment_detail, 5);
        let full = ClutterDetail::new(&settings);
        assert!(full.weighted);
        let menu = settings.with_env(|k| (k == "D2R_ENVIRONMENT_DETAIL").then(|| "veryhigh".to_owned()));
        assert_eq!(menu, settings);
        settings.set(Row::EnvironmentDetail, 3);
        let low = ClutterDetail::new(&settings);
        let biome = serde_json::json!({"terrainDataUltra":{"terrainLayers":[{}]}});
        assert_eq!(clutter_layers(&biome, settings.environment_detail).unwrap().0, DATA_SET);
        assert!(!low.weighted);
        for value in [0.30f32, 0.52, 1.0] {
            assert_eq!(full.threshold_bits(value.to_bits()), value.to_bits());
            assert_eq!(low.threshold_bits(value.to_bits()), (value * 0.5).to_bits());
        }
        for invalid in [0.0f32, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(full.threshold_bits(invalid.to_bits()), mi::ALPHA_THRESHOLD_DEFAULT.to_bits());
            assert_eq!(low.threshold_bits(invalid.to_bits()), (mi::ALPHA_THRESHOLD_DEFAULT * 0.5).to_bits());
        }
    }

    #[test]
    fn environment_detail_selects_the_clutter_block_and_keeps_ultra() {
        // Synthetic biome; each block names its own model so the selected block is visible.
        let row = |m: &str, cap: f64| serde_json::json!({"terrainLayers":[{"ClutterDensity":cap,"Clutter":[{"ModelFilename":m,"Density":0.1,"Scale":{"x":1,"y":1},"Sink":{"x":0,"y":0},"RotationMax":180}]}]});
        let v = serde_json::json!({"terrainDataLow":row("low",0.005),"terrainDataMed":row("med",0.2),"terrainDataHigh":row("high",0.2),"terrainDataUltra":row("ultra",0.2)});
        let model = |e: u8| {
            let (block, layers) = clutter_layers(&v, e).unwrap();
            (block, ct::ClutterTable::new(layers, &|_| [0.0; 2]).unwrap().types[0].clone())
        };
        assert_eq!(model(5), (DATA_SET, "ultra".to_string()));
        assert_eq!(model(4), ("terrainDataHigh", "high".to_string()));
        assert_eq!(model(3), ("terrainDataMed", "med".to_string()));
        assert_eq!(model(2), ("terrainDataLow", "low".to_string()));
        // Ultra keeps the former table: the same bytes as reading `DATA_SET` directly.
        let former = ct::ClutterTable::new(&v[DATA_SET]["terrainLayers"], &|_| [0.0; 2]).unwrap();
        assert_eq!(ct::ClutterTable::new(clutter_layers(&v, 5).unwrap().1, &|_| [0.0; 2]).unwrap(), former);
        // A lower block with another layer count falls back to Ultra (shared selector policy).
        let mut odd = v.clone();
        odd["terrainDataLow"]["terrainLayers"] = serde_json::json!([]);
        assert_eq!(clutter_layers(&odd, 2).unwrap().0, DATA_SET);
    }

    #[test]
    fn decorations_share_the_normalized_lod_path_across_tables() {
        let declared = "DATA\\HD\\Example.MODEL";
        let lod_path = "data/hd/example_lod0.model";
        assert_eq!(ct::lod0_path(&asset_path(declared)), lod_path);
        assert_eq!(ct::lod0_path(&asset_path(lod_path)), lod_path);
    }

    #[test]
    fn draw_contract_records_matches_placement_capacity_while_window_records_scale_with_biome() {
        assert_eq!(contract_records(), u64::from(tr::RECORD_CAPACITY));
        for count in [1usize, 4, 7, 14, 18, 21] {
            let entries: Vec<_> = (0..count)
                .map(|i| serde_json::json!({"ModelFilename": format!("model_{i}.model"), "Density": 0.1, "Scale": {"x": 1, "y": 1}, "Sink": {"x": 0, "y": 0}, "RotationMax": 180}))
                .collect();
            let layers = serde_json::json!([{"ClutterDensity": 0.2, "Clutter": entries}]);
            let table = ct::ClutterTable::new(&layers, &|_| [0.0; 2]).unwrap();
            assert_eq!(table.types.len(), count);
            assert_eq!(records(&table), count as u64 * u64::from(ct::RECORDS_PER_TYPE));
            assert!(records(&table) <= contract_records());
        }
    }

    #[test]
    fn shared_draw_pipeline_cache_skips_extra_prefetch_once_populated() {
        let cache = ClutterDomains::default();
        assert_eq!(cache.prefetch_needed(), (true, true));
        assert!(cache.draw_pipes.get().is_none());
        assert!(cache.standard_pipes[0].get().is_none());
        assert!(cache.standard_pipes[1].get().is_none());
        assert!(cache
            .draw_pipes
            .set(Ok(SharedDrawPipes {
                pipes: [None, None],
                extra: [[None, None], [None, None]],
                status: vec!["cached".into()],
            }))
            .is_ok());
        assert_eq!(cache.prefetch_needed(), (true, false));
        assert!(cache.standard_pipes[0].set(SharedStandardPipe { pipes: None, status: Vec::new() }).is_ok());
        assert!(cache.standard_pipes[0].get().is_some());
        assert!(cache.standard_pipes[1].get().is_none());
    }

    #[test]
    fn installed_clutter_draw_contract_capacity_produces_identical_wgsl_and_layouts() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel);
        let vs_bin = read(tr::VS_BIN).unwrap();
        let ps_bin = read(tr::PS_BIN).unwrap();
        let mut vs = tr::permutation(&vs_bin, tr::VS_KEY_PLAIN, tr::VS_BIN).unwrap();
        clear_extra_precise(&mut vs).unwrap();
        let ps = tr::permutation(&ps_bin, OPAQUE_PS_KEY, tr::PS_BIN).unwrap();
        let canonical = tr::translate_draw(&vs, &ps, contract_records()).unwrap();
        let biome_sized = tr::translate_draw(&vs, &ps, 4 * u64::from(ct::RECORDS_PER_TYPE)).unwrap();
        assert_eq!(canonical.prepared.vertex.wgsl().unwrap(), biome_sized.prepared.vertex.wgsl().unwrap());
        assert_eq!(canonical.prepared.fragment.wgsl().unwrap(), biome_sized.prepared.fragment.wgsl().unwrap());
        let draw_c = canonical.prepared.vertex.draw_transport().unwrap().map(|d| (d.group, d.binding, d.uniform_bytes, d.first_instance_offset));
        let draw_b = biome_sized.prepared.vertex.draw_transport().unwrap().map(|d| (d.group, d.binding, d.uniform_bytes, d.first_instance_offset));
        assert_eq!(draw_c, draw_b);
        assert_eq!(
            g::layout_entries(&canonical.vertex, &canonical.pixel, draw_c).unwrap(),
            g::layout_entries(&biome_sized.vertex, &biome_sized.pixel, draw_b).unwrap(),
        );
    }

    #[test]
    fn installed_standard_shader_links_both_clutter_vertex_layouts() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel);
        let vs = read(tr::VS_BIN).unwrap();
        let ps_path = crate::standard_translate::PS_BIN;
        let ps = tr::permutation(&read(ps_path).unwrap(), crate::standard_translate::PERMUTATION, ps_path).unwrap();
        for (key, type_count) in [(tr::VS_KEY_PLAIN, 7), (tr::VS_KEY_COLOUR, 18)] {
            let mut v = tr::permutation(&vs, key, tr::VS_BIN).unwrap();
            clear_extra_precise(&mut v).unwrap();
            let pair = tr::translate_draw(&v, &ps, type_count * u64::from(ct::RECORDS_PER_TYPE)).unwrap();
            for (class, regs) in [(RegisterClass::ConstantBuffer, &[4][..]), (RegisterClass::ShaderResource, &[4, 5, 8, 10, 11, 12, 34, 35, 37][..])] {
                assert!(regs.iter().all(|reg| pair.pixel.resources.iter().any(|r| r.class == class && r.register == *reg)));
            }
        }
    }
}
