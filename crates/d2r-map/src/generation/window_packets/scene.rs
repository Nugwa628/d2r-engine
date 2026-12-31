//! Port of the project's Python region-5 scene generator, covering ordered model
//! catalogs, placement world matrices, terrain surfaces and the projected window crop.
//!
//! AUTHORED host rules (scene, not original game code): ordered first-wins
//! catalog precedence, the preset anchor offset, the room-ground diagonal scale,
//! a ground projection factor of 1.224745 with a -1e-7 crop tolerance, and window ownership of
//! placements by `floor(offsetWorld / 160) * 16`.
use super::numerics::{gemm, inv, transpose};
use super::{Result, err};
use crate::generation::assembled::{AssembledPiece, Offset, Placement, PtrHashMap};
use crate::generation::model_import::ModelRoots;

/// CPU rest-pose bake of skinned env meshes (raw28 -> raw20) at model import.
#[path = "rest_bake.rs"]
pub mod rest_bake;
use crate::terrain::{Mat, identity};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// One ordered model catalog: `asset.json` (+ sibling `mesh.bin`) and its
/// material inventory.
#[derive(Clone, Debug)]
pub struct CatalogFolder {
    pub assets: PathBuf,
    pub materials: PathBuf,
}

impl CatalogFolder {
    /// AUTHORED scene folder order for from_window_sources region-5.
    pub fn retained_region5(repo: &Path) -> Vec<CatalogFolder> {
        let w = repo.join("artifacts/blood-moor-map-worker");
        let e = repo.join("artifacts/blood-moor-endless151");
        let mut out = Vec::new();
        for f in ["assets07", "layout14", "layout18", "ground20"] {
            out.push(CatalogFolder {
                assets: w.join(f).join("models/asset.json"),
                materials: w.join(f).join("material-inventory.json"),
            });
        }
        for f in [
            e.clone(),
            e.join("land13"),
            e.join("land14/region-v2"),
            e.join("pipeline17/region-4"),
            e.join("pipeline17/region-5"),
        ] {
            out.push(CatalogFolder {
                assets: f.join("region-models/asset.json"),
                materials: f.join("model-audit/material-inventory.json"),
            });
        }
        out
    }
}

#[derive(Clone, Copy)]
pub(super) struct Field {
    pub offset: usize,
    pub count: usize,
}

pub(super) struct Part {
    pub name: String,
    pub render_layer: u32,
    pub mesh: Arc<[u8]>,
    pub positions: Field,
    pub normals: Field,
    pub indices: Field,
    pub maps: Value,
    /// Inventory row (`MaterialRecord::materials`) of the material this part's
    /// topology group binds (original `Groups[k].MaterialIndex` into the mesh bindings).
    /// `None` for pipeline folder entries, whose `asset.json` does not carry the group.
    pub material_row: Option<usize>,
    /// The group's original `MaterialIndex` into its mesh's `MaterialBindings`
    /// (`None` for folder entries and for an index outside the bindings).
    pub material_binding: Option<u32>,
    /// The bound material's original 16-byte scalar block (PS b4; see
    /// `model_import::scalar_block`). `None` for folder entries.
    pub scalar_block: Option<[u32; 4]>,
    /// Index of the part's mesh in the model's raw mesh list (`None` for folder entries,
    /// which fall back to the first mesh of that name).
    pub raw_mesh: Option<usize>,
    /// parts 2d: the bound material's original `Maps` list (`None` for folder entries, which
    /// keep the `materialMaps` rule). See [`Part::texture_path`].
    pub original_maps: Option<Arc<crate::generation::model_import::ImportedMaterial>>,
}

impl Part {
    /// parts 2d: the texture file the original binds for map `name`, or `None` when the part is
    /// not drawn. Imported parts follow the original material texture helper
    /// ([`ImportedMaterial::map_binding`](crate::generation::model_import::ImportedMaterial::map_binding)):
    /// first entry of that `Usage`, a missing name binds the original
    /// [`MISSING_MAP_TEXTURE`](crate::generation::model_import::MISSING_MAP_TEXTURE), an empty entry
    /// refuses. `D2R_MISSING_MAP=skip` restores the previous rule (a missing name refuses).
    /// Folder parts keep the `materialMaps` rule.
    pub(super) fn texture_path(&self, name: &str) -> Result<Option<&str>> {
        use crate::generation::model_import::{MISSING_MAP_TEXTURE, MapBinding};
        static SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let skip = *SKIP.get_or_init(|| {
            let s = std::env::var("D2R_MISSING_MAP").is_ok_and(|v| v == "skip");
            eprintln!("MISSING_MAP {} (parts; D2R_MISSING_MAP=skip = previous rule)", if s { "skip" } else { "original-default" });
            s
        });
        if let Some(m) = &self.original_maps {
            return Ok(match m.map_binding(name) {
                MapBinding::File(f) => Some(f),
                MapBinding::Missing if !skip => Some(MISSING_MAP_TEXTURE),
                MapBinding::Missing | MapBinding::Refused => None,
            });
        }
        match self.maps.get(name) {
            Some(v) => v.as_str().map(Some).ok_or_else(|| super::WindowError("texture path type".into())),
            None => Ok(None),
        }
    }
    /// Index of this part's raw mesh: the recorded mesh ordinal, else (folder entries)
    /// the first mesh with the part's name.
    pub(super) fn raw_index(&self, raw: &[RawMesh]) -> Option<usize> {
        static BY_NAME: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let by_name = *BY_NAME.get_or_init(|| {
            let n = std::env::var("D2R_RAW_MESH").is_ok_and(|v| v == "name");
            eprintln!("RAW_MESH {} (parts; D2R_RAW_MESH=name = previous first-name lookup)", if n { "name" } else { "own-mesh" });
            n
        });
        match self.raw_mesh.filter(|_| !by_name) {
            Some(i) => (i < raw.len() && raw[i].name == self.name).then_some(i),
            None => raw.iter().position(|m| m.name == self.name),
        }
    }
    pub fn index_bytes(&self) -> &[u8] {
        &self.mesh[self.indices.offset..self.indices.offset + self.indices.count * 4]
    }
    fn words(&self, f: Field) -> impl Iterator<Item = u32> + '_ {
        self.mesh[f.offset..f.offset + f.count * 4]
            .chunks_exact(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    }
}

pub(super) struct MaterialRecord {
    /// (mesh, technique) in inventory order.
    pub materials: Vec<(String, Option<String>)>,
    pub raw_vertices: Option<String>,
    /// In-memory raw vertices of an imported model (no inventory file).
    pub raw: Option<Arc<Vec<RawMesh>>>,
}

impl MaterialRecord {
    /// Techniques that admit `part`. A part with a known material row (imported
    /// from the original `.model`: one part per topology group) is judged by the technique
    /// of the one material its group binds; a folder part (no group) by every inventory row
    /// of its mesh ([`Self::techniques`], the previous rule). `D2R_PART_ADMISSION=mesh`
    /// restores the mesh rule for every part (comparison frames only).
    pub fn part_techniques(&self, part: &Part) -> Vec<Option<&str>> {
        static MESH_RULE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let mesh_rule = *MESH_RULE.get_or_init(|| {
            let mesh = std::env::var("D2R_PART_ADMISSION").is_ok_and(|v| v == "mesh");
            eprintln!("PART_ADMISSION {} (parts; D2R_PART_ADMISSION=mesh = previous per-mesh rule)", if mesh { "mesh" } else { "per-section" });
            mesh
        });
        match part.material_row {
            Some(r) if !mesh_rule => vec![self.materials.get(r).and_then(|(m, t)| (*m == part.name).then_some(t.as_deref())).flatten()],
            _ => self.techniques(&part.name),
        }
    }
    pub fn techniques(&self, mesh: &str) -> Vec<Option<&str>> {
        self.materials
            .iter()
            .filter(|(m, _)| m == mesh)
            .map(|(_, t)| t.as_deref())
            .collect()
    }
}

pub(super) struct RawMesh {
    pub name: String,
    pub vertices: Option<RawVertices>,
}

pub(super) struct RawVertices {
    pub count: u32,
    pub stride: u64,
    pub bytes: Vec<u8>,
}

pub(super) struct TextureFile {
    pub bytes: Vec<u8>,
    pub tag: u16,
    pub width: u32,
    pub height: u32,
    pub levels: Vec<(usize, usize)>,
    pub omitted_bc3_opaque: bool,
    pub(super) bc3_opaque: std::sync::OnceLock<bool>,
}

impl TextureFile {
    pub(super) fn parse(bytes: Vec<u8>) -> Result<Self> {
        let u32_at = |b: &[u8], at: usize| -> Result<u32> {
            b.get(at..at + 4)
                .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
                .ok_or_else(|| super::WindowError("texture header".into()))
        };
        if bytes.len() < 36 {
            return err("texture header");
        }
        let tag = u16::from_le_bytes([bytes[4], bytes[5]]);
        let width = u32_at(&bytes, 8)?;
        let height = u32_at(&bytes, 12)?;
        let mips = u32_at(&bytes, 28)? as usize;
        let mut levels = Vec::with_capacity(mips);
        for i in 0..mips {
            let e = 36 + 8 * i;
            let n = u32_at(&bytes, e)? as usize;
            let rel = u32_at(&bytes, e + 4)? as usize;
            let start = e + 4 + rel;
            if start + n > bytes.len() {
                return err("texture level range");
            }
            levels.push((start, n));
        }
        Ok(Self { bytes, tag, width, height, levels, omitted_bc3_opaque: true, bc3_opaque: std::sync::OnceLock::new() })
    }
    fn select_quality(mut self, key: &str, quality: d2r_assets::texture::TextureQuality, compact: bool) -> Result<Self> {
        let block = if matches!(self.tag, 57 | 58 | 61 | 62 | 63) { (4, 4) } else { (1, 1) };
        let first = quality.first_mip(key, self.width, self.height, self.levels.len(), block);
        if first == 0 { return Ok(self); }
        if compact && matches!(self.tag, 61 | 62) {
            // Draw admission for an ORM examines all original BC3 alpha selectors.
            self.omitted_bc3_opaque = (0..first).all(|i| super::packet::bc3_alpha_opaque(self.level(i)));
        }
        self.levels.drain(..first);
        self.width >>= first;
        self.height >>= first;
        if compact {
            let len = self.levels.iter().try_fold(0usize, |n, &(_, size)| n.checked_add(size))
                .ok_or_else(|| super::WindowError("retained texture size overflow".into()))?;
            let mut bytes = Vec::with_capacity(len);
            for (offset, size) in &mut self.levels {
                let start = *offset;
                *offset = bytes.len();
                bytes.extend_from_slice(&self.bytes[start..start + *size]);
            }
            self.bytes = bytes;
        }
        Ok(self)
    }
    pub fn level(&self, i: usize) -> &[u8] {
        let (s, n) = self.levels[i];
        &self.bytes[s..s + n]
    }
    /// Memoised BC3 ORM alpha-opacity verdict across all mip levels (immutable bytes),
    /// avoiding repeated full-mip scans across warm threads and seed windows.
    pub(super) fn bc3_opaque(&self) -> bool {
        *self.bc3_opaque.get_or_init(|| {
            self.omitted_bc3_opaque && (0..self.levels.len()).all(|i| super::packet::bc3_alpha_opaque(self.level(i)))
        })
    }
    pub(super) fn bc3_opaque_ready(&self) -> bool {
        self.bc3_opaque.get().is_some()
    }
}

/// perfb PF3: an admitted texture payload may borrow the file's bytes (see `PacketSpans::shared_run`).
impl AsRef<[u8]> for TextureFile {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

/// Immutable ordered model catalogs plus lazily shared raw-vertex and texture
/// files. Thread-safe; share through `Arc`.
///
/// With [`SourceCatalog::with_model_import`], models absent from every catalog
/// folder are imported on first use from original `.model` files
/// ([`crate::generation::model_import`], the ported offline import stage) and
/// shared; catalog folders keep first-wins precedence, so folder entries are
/// never replaced.
pub struct SourceCatalog {
    repo: PathBuf,
    texture_roots: Vec<PathBuf>,
    anchor: [f64; 3],
    parts: HashMap<String, Arc<[Arc<Part>]>>,
    records: HashMap<String, Arc<MaterialRecord>>,
    /// The lazy raw-vertex, texture and imported-model caches (released when the
    /// catalogue is idle, see [`source_cache_idle_tick`]).
    caches: Arc<SourceCaches>,
    import: Option<ModelImport>,
    /// Keep only the first part per mesh name, as the pipeline folder loader
    /// does (comparison with the folder route; `D2R_FOLDER_PART_RULE=1`).
    first_part_per_name: bool,
}

/// Lazy original-model import for models outside the catalog folders.
type IndexedModel = crate::generation::model_import::IndexedModel;

/// loadperf Report 78: `D2R_MODEL_SINGLEFLIGHT=0` disables per-model/technique single-flight
/// deduplication and concurrent terrain/bank prewarm overlap inside `window sources`.
pub const MODEL_SINGLEFLIGHT_ENV: &str = "D2R_MODEL_SINGLEFLIGHT";

pub(in crate::generation) fn model_singleflight_for(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}

pub(in crate::generation) fn model_singleflight_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| model_singleflight_for(std::env::var(MODEL_SINGLEFLIGHT_ENV).ok().as_deref()))
}

struct ModelImport {
    roots: ModelRoots,
    /// Distinct original material techniques, shared by terrain and forward-pass discovery.
    index: Mutex<HashMap<String, std::result::Result<Arc<[String]>, String>>>,
    /// loadperf Report 78: single-flight gate per model key so concurrent seed-window threads
    /// do not duplicate-read `.model` files for technique probing.
    technique_loads: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// The technique names of earlier runs, by content key (GameFiles-only source).
    memo: Option<TechniqueMemo>,
}

/// `D2R_TECHNIQUE_MEMO=0` reads every model's technique names from its file again.
pub const TECHNIQUE_MEMO_ENV: &str = "D2R_TECHNIQUE_MEMO";
/// The file name carries the version of the name extraction (`names_from` over
/// `model_import::binding_techniques`); change it when that result changes.
const TECHNIQUE_MEMO_FILE: &str = "techniques1204-v1.tsv";

/// The distinct material technique names of original models, kept across runs.
/// The names are a function of the model bytes alone, and the game storage names those bytes by
/// their content key, so a model whose key is listed needs no read and no decompression to answer
/// the technique index (676 of 770 models of a profiled Act I join were read for a "no").
/// One line per model beside the mirror manifest: key hex, the names, a closing `.` field, tab
/// separated; a line without the closing field (interrupted write) is ignored.
struct TechniqueMemo {
    known: HashMap<[u8; 16], Arc<[String]>>,
    file: Mutex<Option<std::fs::File>>,
}

impl TechniqueMemo {
    fn open(roots: &ModelRoots) -> Option<Self> {
        if std::env::var(TECHNIQUE_MEMO_ENV).is_ok_and(|v| v == "0") {
            return None;
        }
        let g = d2r_assets::gamefiles::active()?;
        (roots.0.len() == 1 && roots.0[0] == g.mirror()).then(|| Self::open_at(&g.mirror().join(TECHNIQUE_MEMO_FILE)))
    }
    fn open_at(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let known = text.lines().filter_map(Self::parse).collect();
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok();
        Self { known, file: Mutex::new(file) }
    }
    fn parse(line: &str) -> Option<([u8; 16], Arc<[String]>)> {
        let mut fields = line.split('\t');
        let hex = fields.next()?;
        let mut names: Vec<&str> = fields.collect();
        if names.pop()? != "." || hex.len() != 32 || !hex.is_ascii() || names.iter().any(|n| n.is_empty()) {
            return None;
        }
        let mut key = [0u8; 16];
        for (i, b) in key.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
        }
        Some((key, names.into_iter().map(str::to_owned).collect()))
    }
    fn line(key: &[u8; 16], names: &[String]) -> Option<String> {
        if names.iter().any(|n| n.is_empty() || n.contains(['\t', '\n', '\r'])) {
            return None;
        }
        let mut s: String = key.iter().map(|b| format!("{b:02x}")).collect();
        for n in names {
            s.push('\t');
            s.push_str(n);
        }
        s.push_str("\t.\n");
        Some(s)
    }
    /// Appends one model (one write per line; best effort).
    fn note(&self, key: &[u8; 16], names: &[String]) {
        use std::io::Write;
        let Some(line) = Self::line(key, names) else { return };
        if let Some(f) = self.file.lock().unwrap().as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

/// loadperf Report 72: persistent binary cache of immutable CASC texture payload SHA-256s
/// (`D2R_TEX_SHA_CACHE=0`: re-hash texture payloads on every process start / warp).
/// Stored beside `techniques-v1.tsv` in `g.mirror()` as fixed 57-byte records keyed by
/// `(16-byte CASC content key, TextureQuality tag, byte range start, byte range end) -> sha256`.
pub const TEX_SHA_CACHE_ENV: &str = "D2R_TEX_SHA_CACHE";
const TEX_SHA_CACHE_FILE: &str = "texsha1204-v1.bin";
const TEX_SHA_MAGIC: &[u8; 8] = b"D2TSH01\0";
const TEX_SHA_REC_LEN: usize = 16 + 1 + 4 + 4 + 32;

type TexShaKey = ([u8; 16], u8, u32, u32);

struct TextureShaMemo {
    known: std::sync::RwLock<HashMap<TexShaKey, [u8; 32]>>,
    file: Mutex<Option<std::fs::File>>,
}

fn tex_quality_tag(q: d2r_assets::texture::TextureQuality) -> u8 {
    match q {
        d2r_assets::texture::TextureQuality::Low => 2,
        d2r_assets::texture::TextureQuality::Medium => 3,
        d2r_assets::texture::TextureQuality::High => 4,
        d2r_assets::texture::TextureQuality::VeryHigh => 5,
    }
}

fn parse_content_key16(hex: &str) -> Option<[u8; 16]> {
    if hex.len() != 32 || !hex.is_ascii() {
        return None;
    }
    let mut key = [0u8; 16];
    for (i, b) in key.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(key)
}

impl TextureShaMemo {
    fn open_at(path: &Path) -> Self {
        use std::io::Write;
        let mut map = HashMap::new();
        let mut valid_len = 0u64;
        if let Ok(bytes) = std::fs::read(path) {
            if bytes.len() >= 8 && &bytes[..8] == TEX_SHA_MAGIC {
                let body = &bytes[8..];
                let count = body.len() / TEX_SHA_REC_LEN;
                map.reserve(count);
                for chunk in body[..count * TEX_SHA_REC_LEN].chunks_exact(TEX_SHA_REC_LEN) {
                    let ckey: [u8; 16] = chunk[0..16].try_into().unwrap();
                    let q = chunk[16];
                    let start = u32::from_le_bytes(chunk[17..21].try_into().unwrap());
                    let end = u32::from_le_bytes(chunk[21..25].try_into().unwrap());
                    let sha: [u8; 32] = chunk[25..57].try_into().unwrap();
                    map.insert((ckey, q, start, end), sha);
                }
                valid_len = (8 + count * TEX_SHA_REC_LEN) as u64;
            }
        }
        let mut file = std::fs::OpenOptions::new().create(true).read(true).write(true).open(path).ok();
        if let Some(f) = file.as_mut() {
            if valid_len < 8 {
                let _ = f.set_len(0);
                let _ = f.write_all(TEX_SHA_MAGIC);
            } else {
                let _ = f.set_len(valid_len);
                let _ = std::io::Seek::seek(f, std::io::SeekFrom::End(0));
            }
        }
        Self { known: std::sync::RwLock::new(map), file: Mutex::new(file) }
    }

    fn global() -> Option<&'static Self> {
        static MEMO: std::sync::OnceLock<Option<TextureShaMemo>> = std::sync::OnceLock::new();
        MEMO.get_or_init(|| {
            if std::env::var(TEX_SHA_CACHE_ENV).is_ok_and(|v| v.trim() == "0") {
                return None;
            }
            let g = d2r_assets::gamefiles::active()?;
            Some(Self::open_at(&g.mirror().join(TEX_SHA_CACHE_FILE)))
        })
        .as_ref()
    }

    fn get(&self, key: &TexShaKey) -> Option<[u8; 32]> {
        self.known.read().ok().and_then(|m| m.get(key).copied())
    }

    fn note(&self, key: TexShaKey, sha: [u8; 32]) {
        use std::io::Write;
        if let Ok(mut m) = self.known.write() {
            if m.insert(key, sha) == Some(sha) {
                return;
            }
        }
        let mut rec = [0u8; TEX_SHA_REC_LEN];
        rec[0..16].copy_from_slice(&key.0);
        rec[16] = key.1;
        rec[17..21].copy_from_slice(&key.2.to_le_bytes());
        rec[21..25].copy_from_slice(&key.3.to_le_bytes());
        rec[25..57].copy_from_slice(&sha);
        if let Some(f) = self.file.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            let _ = f.write_all(&rec);
        }
    }
}

#[cfg(test)]
mod tex_sha_memo_tests {
    use super::TextureShaMemo as Memo;

    #[test]
    fn tex_sha_memo_roundtrip_and_truncation_safe() {
        let dir = std::env::temp_dir().join(format!("tex-sha-memo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("texsha.bin");
        let _ = std::fs::remove_file(&path);
        let k1 = ([0x11u8; 16], 5u8, 128u32, 4096u32);
        let s1 = [0xAAu8; 32];
        let k2 = ([0x22u8; 16], 4u8, 128u32, 1024u32);
        let s2 = [0xBBu8; 32];
        {
            let m = Memo::open_at(&path);
            assert_eq!(m.get(&k1), None);
            m.note(k1, s1);
            m.note(k2, s2);
            assert_eq!(m.get(&k1), Some(s1));
        }
        // Append a torn partial trailing record -> cleanly ignored on reload.
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            f.write_all(&[0x33u8; 19]).unwrap();
        }
        let m2 = Memo::open_at(&path);
        assert_eq!(m2.get(&k1), Some(s1));
        assert_eq!(m2.get(&k2), Some(s2));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod technique_memo_tests {
    use super::TechniqueMemo as Memo;

    #[test]
    fn noted_models_are_known_again_and_unfinished_lines_are_not() {
        let dir = std::env::temp_dir().join(format!("technique-memo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("memo.tsv");
        let _ = std::fs::remove_file(&path);
        let (a, b, c) = ([1u8; 16], [0xabu8; 16], [3u8; 16]);
        let memo = Memo::open_at(&path);
        assert!(memo.known.is_empty());
        memo.note(&a, &["StandardMaterial".to_owned(), "TerrainMaterial".to_owned()]);
        memo.note(&b, &[]);
        memo.note(&c, &["bad\tname".to_owned()]); // not representable: left out
        drop(memo);
        // An interrupted write: no closing field.
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("04040404040404040404040404040404\tStandardMat");
        std::fs::write(&path, text).unwrap();
        let memo = Memo::open_at(&path);
        assert_eq!(memo.known.len(), 2);
        assert_eq!(&*memo.known[&a], ["StandardMaterial".to_owned(), "TerrainMaterial".to_owned()]);
        assert!(memo.known[&b].is_empty());
        assert!(!memo.known.contains_key(&c) && !memo.known.contains_key(&[4u8; 16]));
        drop(memo);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

struct Imported {
    parts: Arc<[Arc<Part>]>,
    record: Arc<MaterialRecord>,
}

impl Imported {
    fn new(m: crate::generation::model_import::ImportedModel) -> Self {
        let mut buf = Vec::new();
        let layouts = m.write_parts(&mut buf);
        let mesh: Arc<[u8]> = buf.into();
        let f = |(offset, count): (usize, usize)| Field { offset, count };
        let materials: Vec<_> = m.materials.into_iter().map(Arc::new).collect();
        let parts = m
            .parts
            .into_iter()
            .zip(layouts)
            .map(|(p, l)| {
                Arc::new(Part {
                    name: p.name,
                    render_layer: p.render_layer,
                    mesh: mesh.clone(),
                    positions: f(l.positions),
                    normals: f(l.normals),
                    indices: f(l.indices),
                    maps: Value::Object(p.material_maps.into_iter().map(|(k, v)| (k, Value::String(v))).collect()),
                    material_row: p.material_row,
                    material_binding: p.material_row.map(|_| p.group.0 as u32),
                    scalar_block: p.material_row.map(|r| materials[r].scalar_block),
                    raw_mesh: Some(p.raw_mesh),
                    original_maps: p.material_row.map(|r| Arc::clone(&materials[r])),
                })
            })
            .collect();
        let raw = m
            .raw
            .into_iter()
            .map(|r| RawMesh {
                name: r.name,
                vertices: r.vertices.map(|b| RawVertices { count: b.count, stride: b.stride as u64, bytes: b.bytes }),
            })
            .collect();
        Self {
            parts,
            record: Arc::new(MaterialRecord {
                materials: materials.iter().map(|x| (x.mesh.clone(), x.technique.clone())).collect(),
                raw_vertices: None,
                raw: Some(Arc::new(raw)),
            }),
        }
    }
}

fn read_json(p: &Path) -> Result<Value> {
    let b = std::fs::read(p).map_err(|e| super::WindowError(format!("{}: {e}", p.display())))?;
    let b = b.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&b);
    Ok(serde_json::from_slice(b)?)
}

fn field(p: &Value, key: &str, base: usize) -> Result<Field> {
    let v = &p[key];
    match (v["offset"].as_u64(), v["count"].as_u64()) {
        (Some(o), Some(c)) => Ok(Field { offset: base + o as usize, count: c as usize }),
        _ => err(format!("part field {key}")),
    }
}

/// The catalogue's lazy file caches (raw-vertex meshes, textures, imported models).
/// They only speed up production: every product copies the bytes it needs, so dropping an entry
/// never changes a byte; a later window that needs it reads and imports the file again.
#[derive(Default)]
struct SourceCaches {
    raw: Lru<Arc<Vec<RawMesh>>>,
    textures: Lru<Arc<TextureFile>>,
    /// bank_template: one loader per texture key at a time; concurrent producers wait for that
    /// load instead of each reading and parsing the same file (the cached bytes are the same).
    texture_loads: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    models: Lru<std::result::Result<Arc<Imported>, String>>,
    /// loadperf Report 78: one loader per model key at a time; concurrent seed-window and
    /// `window sources` threads wait for the active import instead of reading and decoding
    /// the same `.model` file redundantly from CASC.
    model_loads: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

/// One cache map with the last use and the heap bytes of every entry.
struct Lru<V> {
    map: Mutex<HashMap<String, (V, u64, i64)>>,
}

impl<V> Default for Lru<V> {
    fn default() -> Self {
        Self { map: Mutex::new(HashMap::new()) }
    }
}

impl<V: Clone> Lru<V> {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (V, u64, i64)>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// The cached value (its use stamped).
    fn get(&self, key: &str) -> Option<V> {
        self.lock().get_mut(key).map(|e| {
            e.1 = srccache::stamp();
            e.0.clone()
        })
    }
    /// Admits `v` (`bytes` heap bytes, load started at `t0`) unless another loader was first;
    /// returns the cached value.
    fn insert(&self, kind: usize, key: &str, v: V, bytes: i64, t0: std::time::Instant) -> V {
        let mut m = self.lock();
        if let Some(e) = m.get_mut(key) {
            e.1 = srccache::stamp();
            return e.0.clone();
        }
        srccache::admitted(kind, key, bytes, t0);
        m.insert(key.to_owned(), (v.clone(), srccache::stamp(), bytes));
        v
    }
    /// Every entry as (last use, kind, key, bytes).
    fn entries(&self, kind: usize, out: &mut Vec<(u64, usize, String, i64)>) {
        out.extend(self.lock().iter().map(|(k, e)| (e.1, kind, k.clone(), e.2)));
    }
    /// Removes `key` when it was not used after `used`; returns its bytes.
    fn evict(&self, key: &str, used: u64) -> Option<i64> {
        let mut m = self.lock();
        if m.get(key).is_some_and(|e| e.1 == used) { m.remove(key).map(|e| e.2) } else { None }
    }
    /// Empties the map; returns its keys and bytes, and moves the map into `sink` (its values are
    /// freed where the sink is dropped).
    fn take(&self, sink: &mut Vec<Box<dyn Send>>) -> (Vec<String>, i64)
    where
        V: Send + 'static,
    {
        let m = std::mem::take(&mut *self.lock());
        let b = m.values().map(|e| e.2).sum();
        let keys = m.keys().cloned().collect();
        sink.push(Box::new(m));
        (keys, b)
    }
    fn held(&mut self) -> (i64, i64) {
        let m = self.map.get_mut().unwrap_or_else(|e| e.into_inner());
        (m.values().map(|e| e.2).sum(), m.len() as i64)
    }
}

impl SourceCaches {
    fn registered() -> Arc<Self> {
        let c = Arc::new(Self::default());
        srccache::REGISTRY.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::downgrade(&c));
        c
    }
    /// Empties the caches; returns the released (bytes, entries) per kind [raw, textures, models].
    /// The emptied maps go into `sink`.
    fn release(&self, sink: &mut Vec<Box<dyn Send>>) -> [(i64, i64); 3] {
        let parts = [self.raw.take(sink), self.textures.take(sink), self.models.take(sink)];
        self.texture_loads.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.model_loads.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let mut out = [(0, 0); 3];
        for (kind, (keys, bytes)) in parts.into_iter().enumerate() {
            for k in &keys {
                srccache::released(kind, k);
            }
            out[kind] = (bytes, keys.len() as i64);
        }
        out
    }
    fn entries(&self, out: &mut Vec<(u64, usize, String, i64)>) {
        self.raw.entries(srccache::RAW, out);
        self.textures.entries(srccache::TEXTURES, out);
        self.models.entries(srccache::MODELS, out);
    }
    fn evict(&self, kind: usize, key: &str, used: u64) -> Option<i64> {
        match kind {
            srccache::RAW => self.raw.evict(key, used),
            srccache::TEXTURES => self.textures.evict(key, used),
            _ => self.models.evict(key, used),
        }
    }
}

impl Drop for SourceCaches {
    fn drop(&mut self) {
        for (k, (b, n)) in [self.raw.held(), self.textures.held(), self.models.held()].into_iter().enumerate() {
            srccache::count(k, -b, -n);
        }
    }
}

fn raw_bytes(v: &[RawMesh]) -> i64 {
    v.iter().map(|m| m.name.len() + m.vertices.as_ref().map_or(0, |x| x.bytes.capacity())).sum::<usize>() as i64
}

/// Heap bytes of one imported model: the shared part mesh buffer(s), the raw vertex blocks and the
/// per-material maps.
fn imported_bytes(i: &Imported) -> i64 {
    let mut meshes: Vec<*const u8> = Vec::new();
    let mut mats: Vec<*const crate::generation::model_import::ImportedMaterial> = Vec::new();
    let mut b = 0usize;
    for p in i.parts.iter() {
        if !meshes.contains(&p.mesh.as_ptr()) {
            meshes.push(p.mesh.as_ptr());
            b += p.mesh.len();
        }
        if let Some(m) = &p.original_maps {
            if !mats.contains(&Arc::as_ptr(m)) {
                mats.push(Arc::as_ptr(m));
                b += std::mem::size_of_val(&**m) + m.maps.iter().map(|(u, f)| u.len() + f.as_ref().map_or(0, |f| f.len())).sum::<usize>();
            }
        }
    }
    b as i64 + i.record.raw.as_deref().map_or(0, |r| raw_bytes(r))
}

/// The catalogue caches
/// (AUTHORED host policy):
/// - all of them are released once the caller says every wanted window is bound and no
///   production used them for `D2R_SRCCACHE_IDLE_S` (default 5) seconds, so nothing stays
///   parked while the world is static. While windows are still wanted they stay: one window
///   reads several hundred of these files and its neighbours share most of them (hold15: a
///   2 s release during the ramp re-read 2146 entries, about 9 ms each);
/// - `D2R_SRCCACHE_CAP_MIB` (default 0 = none): optional byte cap while producing, least
///   recently used first out. hold17: 384 MiB re-read 5198 entries and delayed the near set by
///   49 % at 1080p, so it is off.
/// `D2R_SRCCACHE_RELEASE=0`: the caches stay for the session (former).
mod srccache {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
    use std::sync::{Mutex, OnceLock, Weak};
    use std::time::Instant;

    pub(super) const RAW: usize = 0;
    pub(super) const TEXTURES: usize = 1;
    pub(super) const MODELS: usize = 2;
    pub(super) static REGISTRY: Mutex<Vec<Weak<super::SourceCaches>>> = Mutex::new(Vec::new());
    /// Live (bytes, entries) per kind over every catalogue.
    static LIVE: [AtomicI64; 6] = [const { AtomicI64::new(0) }; 6];
    /// Re-reads of released or evicted keys: (entries, microseconds of load); idle releases:
    /// (count, bytes); cap evictions: (entries, bytes).
    static READMIT: [AtomicI64; 2] = [const { AtomicI64::new(0) }; 2];
    static RELEASES: [AtomicI64; 2] = [const { AtomicI64::new(0) }; 2];
    static EVICTS: [AtomicI64; 2] = [const { AtomicI64::new(0) }; 2];
    static LAST_USE_MS: AtomicU64 = AtomicU64::new(0);
    static USE_EPOCH: AtomicU64 = AtomicU64::new(0);
    static SEQ: AtomicU64 = AtomicU64::new(1);
    static EVICTING: Mutex<()> = Mutex::new(());
    static RELEASED_KEYS: Mutex<Option<HashSet<(usize, String)>>> = Mutex::new(None);

    fn epoch() -> Instant {
        static E: OnceLock<Instant> = OnceLock::new();
        *E.get_or_init(Instant::now)
    }
    fn now_ms() -> u64 {
        epoch().elapsed().as_millis() as u64
    }
    pub(super) fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| {
            let on = std::env::var("D2R_SRCCACHE_RELEASE").map_or(true, |v| v.trim() != "0");
            eprintln!(
                "srccache: catalogue caches {} (D2R_SRCCACHE_RELEASE=0 = kept for the session)",
                if on { format!("released after {} s idle once every wanted window is bound (cap {} MiB, 0 = none)", idle_ms() as f64 / 1e3, cap() >> 20) } else { "kept".into() }
            );
            on
        })
    }
    fn idle_ms() -> u64 {
        static S: OnceLock<u64> = OnceLock::new();
        *S.get_or_init(|| std::env::var("D2R_SRCCACHE_IDLE_S").ok().and_then(|v| v.trim().parse::<f64>().ok()).map_or(5_000, |s| (s.max(0.0) * 1e3) as u64))
    }
    /// Cap in bytes (0 = none).
    fn cap() -> i64 {
        static C: OnceLock<i64> = OnceLock::new();
        *C.get_or_init(|| std::env::var("D2R_SRCCACHE_CAP_MIB").ok().and_then(|v| v.trim().parse::<i64>().ok()).map_or(0, |m| m.max(0)) << 20)
    }
    /// Use stamp of a cache hit or admission (also the idle clock).
    pub(super) fn stamp() -> u64 {
        touch();
        SEQ.fetch_add(1, Relaxed)
    }
    pub(super) fn touch() {
        LAST_USE_MS.store(now_ms(), Relaxed);
        USE_EPOCH.fetch_add(1, Relaxed);
    }
    pub(super) fn use_epoch() -> u64 {
        USE_EPOCH.load(Relaxed)
    }
    pub(super) fn count(kind: usize, bytes: i64, n: i64) {
        LIVE[2 * kind].fetch_add(bytes, Relaxed);
        LIVE[2 * kind + 1].fetch_add(n, Relaxed);
    }
    fn live_bytes() -> i64 {
        (0..3).map(|k| LIVE[2 * k].load(Relaxed)).sum()
    }
    /// A new cache entry (`t0`: when its load started).
    pub(super) fn admitted(kind: usize, key: &str, bytes: i64, t0: Instant) {
        count(kind, bytes, 1);
        let mut g = RELEASED_KEYS.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_mut().is_some_and(|s| s.remove(&(kind, key.to_owned()))) {
            READMIT[0].fetch_add(1, Relaxed);
            READMIT[1].fetch_add(t0.elapsed().as_micros() as i64, Relaxed);
        }
    }
    pub(super) fn released(kind: usize, key: &str) {
        RELEASED_KEYS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert((kind, key.to_owned()));
    }
    fn caches() -> Vec<std::sync::Arc<super::SourceCaches>> {
        let mut r = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
        r.retain(|w| w.strong_count() > 0);
        r.iter().filter_map(Weak::upgrade).collect()
    }
    /// Cap: when the live bytes pass the cap, the least recently used entries leave until 3/4 of
    /// the cap is left. Called after each admission, outside every map lock.
    pub(super) fn enforce_cap() {
        let cap = cap();
        if !on() || cap == 0 || live_bytes() <= cap {
            return;
        }
        let Ok(_one) = EVICTING.try_lock() else { return };
        let caches = caches();
        let mut all = Vec::new();
        for (i, c) in caches.iter().enumerate() {
            let n = all.len();
            c.entries(&mut all);
            for e in &mut all[n..] {
                e.1 += 3 * i; // catalogue index folded into the kind slot
            }
        }
        all.sort_unstable_by_key(|e| e.0);
        let mut live = live_bytes();
        for (used, slot, key, _) in all {
            if live <= cap / 4 * 3 {
                break;
            }
            let (c, kind) = (slot / 3, slot % 3);
            if let Some(b) = caches[c].evict(kind, &key, used) {
                count(kind, -b, -1);
                released(kind, &key);
                EVICTS[0].fetch_add(1, Relaxed);
                EVICTS[1].fetch_add(b, Relaxed);
                live -= b;
            }
        }
    }
    fn mib(b: i64) -> f64 {
        b as f64 / (1u64 << 20) as f64
    }
    /// "raw N = X MiB, textures N = X MiB, models N = X MiB; cap evictions N = X MiB; idle releases K = Y MiB; re-read N (Z ms)".
    pub fn census() -> String {
        let l = |i: usize| LIVE[i].load(Relaxed);
        format!(
            "raw {} = {:.1} MiB, textures {} = {:.1} MiB, models {} = {:.1} MiB; cap evictions {} = {:.1} MiB; idle releases {} = {:.1} MiB; re-read {} entries ({:.0} ms of load)",
            l(1),
            mib(l(0)),
            l(3),
            mib(l(2)),
            l(5),
            mib(l(4)),
            EVICTS[0].load(Relaxed),
            mib(EVICTS[1].load(Relaxed)),
            RELEASES[0].load(Relaxed),
            mib(RELEASES[1].load(Relaxed)),
            READMIT[0].load(Relaxed),
            READMIT[1].load(Relaxed) as f64 / 1e3
        )
    }
    /// Releases every catalogue cache once `settled` (the caller: every wanted window is bound)
    /// and no production used one for the idle time. Returns the console line when something was
    /// released. Cheap when there is nothing to do (atomics only).
    pub fn idle_tick(settled: bool) -> Option<String> {
        if !on() || !settled {
            return None;
        }
        let live: i64 = (0..3).map(|k| LIVE[2 * k + 1].load(Relaxed)).sum();
        let idle = now_ms().saturating_sub(LAST_USE_MS.load(Relaxed));
        if live == 0 || idle < idle_ms() {
            return None;
        }
        let t0 = Instant::now();
        let mut sum = [(0i64, 0i64); 3];
        // hold19: dropping 1.25 GiB of entries on the frame thread took 115-153 ms (one long
        // frame); the maps are emptied here and freed on a helper thread.
        let mut sink: Vec<Box<dyn Send>> = Vec::new();
        for c in &caches() {
            for (s, (b, n)) in sum.iter_mut().zip(c.release(&mut sink)) {
                s.0 += b;
                s.1 += n;
            }
        }
        let freed: i64 = sum.iter().map(|s| s.0).sum();
        for (k, (b, n)) in sum.iter().enumerate() {
            count(k, -b, -n);
        }
        RELEASES[0].fetch_add(1, Relaxed);
        RELEASES[1].fetch_add(freed, Relaxed);
        let frame_ms = t0.elapsed().as_secs_f64() * 1e3;
        let free = move || {
            let t = Instant::now();
            drop(sink);
            eprintln!("srccache: helper thread freed {:.1} MiB in {:.1} ms", mib(freed), t.elapsed().as_secs_f64() * 1e3);
        };
        if let Err(e) = std::thread::Builder::new().name("srccache-free".into()).spawn(free) {
            eprintln!("srccache: helper thread not started ({e}); the entries were freed on the frame thread");
        }
        Some(format!(
            "srccache: released after {:.1} s idle: raw {} = {:.1} MiB, textures {} = {:.1} MiB, models {} = {:.1} MiB ({:.1} ms on the frame thread, freed on a helper thread) | {}",
            idle as f64 / 1e3,
            sum[0].1,
            mib(sum[0].0),
            sum[1].1,
            mib(sum[1].0),
            sum[2].1,
            mib(sum[2].0),
            frame_ms,
            census()
        ))
    }
    /// Immediately release all live source-cache entries (raw, textures, models) synchronously.
    /// Used when cold startup caches are cleared after world load or on world close.
    pub fn release_now() -> usize {
        if !on() {
            return 0;
        }
        let live: i64 = (0..3).map(|k| LIVE[2 * k + 1].load(Relaxed)).sum();
        if live == 0 {
            return 0;
        }
        let mut sum = [(0i64, 0i64); 3];
        let mut sink: Vec<Box<dyn Send>> = Vec::new();
        for c in &caches() {
            for (s, (b, n)) in sum.iter_mut().zip(c.release(&mut sink)) {
                s.0 += b;
                s.1 += n;
            }
        }
        let freed: i64 = sum.iter().map(|s| s.0).sum();
        for (k, (b, n)) in sum.iter().enumerate() {
            count(k, -b, -n);
        }
        if freed > 0 {
            RELEASES[0].fetch_add(1, Relaxed);
            RELEASES[1].fetch_add(freed, Relaxed);
        }
        drop(sink);
        freed.max(0) as usize
    }
}

/// Call once per frame with `settled` = every wanted window is bound (see
/// `srccache`); returns the console line of a release.
pub fn source_cache_idle_tick(settled: bool) -> Option<String> {
    srccache::idle_tick(settled)
}
/// Immediately release all cached source textures/models/raw bytes (reloaded lazily on demand).
pub fn source_cache_release_now() -> usize {
    srccache::release_now()
}
/// Live catalogue cache bytes, evictions, releases and re-reads (one line, for status output).
pub fn source_cache_census() -> String {
    srccache::census()
}
/// Monotonic counter bumped whenever any catalogue cache is touched or admitted.
/// Deferred idle-trim helpers check this before releasing secondary caches so streaming that
/// resumed mid-delay never has its freshly populated caches dropped underneath it.
pub fn source_cache_use_epoch() -> u64 {
    srccache::use_epoch()
}

impl SourceCatalog {
    /// `texture_roots`: ordered `source` folders tried for each lower-case
    /// texture path. `anchor`: retained preset anchor proof (`anchor[:3]`).
    pub fn load(
        repo: &Path,
        folders: &[CatalogFolder],
        anchor_proof: &Path,
        texture_roots: Vec<PathBuf>,
    ) -> Result<Self> {
        let mut seen = HashSet::new();
        let mut parts: HashMap<String, Vec<Arc<Part>>> = HashMap::new();
        let mut records = HashMap::new();
        for f in folders {
            let asset = read_json(&f.assets)?;
            let mesh_path = f.assets.with_file_name("mesh.bin");
            let mesh: Arc<[u8]> = std::fs::read(&mesh_path)
                .map_err(|e| super::WindowError(format!("{}: {e}", mesh_path.display())))?
                .into();
            for p in asset["parts"].as_array().ok_or_else(|| super::WindowError("parts".into()))? {
                let source = p["source"].as_str().unwrap_or_default().to_owned();
                let name = p["name"].as_str().unwrap_or_default().to_owned();
                if !seen.insert((source.clone(), name.clone())) {
                    continue;
                }
                let part = Part {
                    render_layer: p["renderLayer"].as_u64().unwrap_or(0) as u32,
                    positions: field(p, "positions", 0)?,
                    normals: field(p, "normals", 0)?,
                    indices: field(p, "indices", 0)?,
                    maps: p.get("materialMaps").cloned().unwrap_or(Value::Null),
                    mesh: mesh.clone(),
                    name,
                    material_row: None,
                    material_binding: None,
                    scalar_block: None,
                    raw_mesh: None,
                    original_maps: None,
                };
                for fl in [part.positions, part.normals, part.indices] {
                    if fl.offset + fl.count * 4 > mesh.len() {
                        return err("part mesh range");
                    }
                }
                parts.entry(source).or_insert_with(Vec::new).push(Arc::new(part));
            }
            let inv = read_json(&f.materials)?;
            for row in inv["records"].as_array().ok_or_else(|| super::WindowError("records".into()))? {
                let source = row["source"].as_str().unwrap_or_default().to_owned();
                records.entry(source).or_insert_with(|| {
                    Arc::new(MaterialRecord {
                        materials: row["materials"]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .map(|m| {
                                        (
                                            m["mesh"].as_str().unwrap_or_default().to_owned(),
                                            m["technique"].as_str().map(str::to_owned),
                                        )
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                        raw_vertices: row["raw-vertices"]["path"].as_str().map(str::to_owned),
                        raw: None,
                    })
                });
            }
        }
        let a = read_json(anchor_proof)?;
        let a = a["anchor"].as_array().ok_or_else(|| super::WindowError("anchor".into()))?;
        let num = |i: usize| a.get(i).and_then(Value::as_f64).ok_or_else(|| super::WindowError("anchor".into()));
        Ok(Self {
            repo: repo.to_owned(),
            texture_roots,
            anchor: [num(0)?, num(1)?, num(2)?],
            parts: parts.into_iter().map(|(k, v)| (k, v.into())).collect(),
            records,
            caches: SourceCaches::registered(),
            import: None,
            first_part_per_name: false,
        })
    }

    /// arrow GameFiles: a catalogue with no pipeline folders. Every model is imported
    /// from its original `.model` file in `roots` (the 908 import, byte-equal to the
    /// from_window_sources folder entries) and every texture is read from `roots`.
    pub fn import_only(repo: &Path, anchor: [f64; 3], roots: ModelRoots) -> Self {
        Self {
            repo: repo.to_owned(),
            texture_roots: Vec::new(),
            anchor,
            parts: HashMap::new(),
            records: HashMap::new(),
            caches: SourceCaches::registered(),
            import: None,
            first_part_per_name: std::env::var("D2R_FOLDER_PART_RULE").is_ok_and(|v| v == "1"),
        }
        .with_model_import(roots)
    }

    /// Import models absent from every catalog folder from `roots` (original
    /// `.model` files) and read textures from `roots` after the existing texture
    /// roots (first hit wins, so folder-model textures resolve as before).
    pub fn with_model_import(mut self, roots: ModelRoots) -> Self {
        for r in &roots.0 {
            if !self.texture_roots.contains(r) {
                self.texture_roots.push(r.clone());
            }
        }
        let memo = TechniqueMemo::open(&roots);
        self.import = Some(ModelImport {
            roots,
            index: Mutex::new(HashMap::new()),
            technique_loads: Mutex::new(HashMap::new()),
            memo,
        });
        self
    }

    /// parts B1.1: `model` imported from its original file with this catalogue's import
    /// rules (rest bake included) and NOT cached: the renderer's GPU asset cache uploads it and
    /// drops it (memory DESIGN 3b). `None` for a catalog-folder model or without the import
    /// stage. [`Self::imported`] is this plus the shared cache.
    pub(super) fn import_uncached(&self, model: &str) -> Option<std::result::Result<crate::generation::model_import::ImportedModel, String>> {
        self.import_with_reader(model, None)
    }

    fn import_with_reader(&self, model: &str, indexed: Option<IndexedModel>) -> Option<std::result::Result<crate::generation::model_import::ImportedModel, String>> {
        if self.parts.contains_key(model) {
            return None;
        }
        let imp = self.import.as_ref()?;
        // Skinned (28-byte) meshes are re-encoded to raw20 (rest_bake: cloth entities
        // at the bind pose, keyed by `CLOTH_KEY`; other skinned meshes at the rest pose).
        let path = rest_bake::source_path(model);
        let source = match indexed {
            Some(opened) => opened.import(path),
            None => imp.roots.read(path).and_then(|bytes| {
                let m = crate::generation::model_import::import_model(path, &bytes)?;
                Ok((m, bytes))
            }),
        };
        Some(source.map(|(mut m, bytes)| {
            rest_bake::apply(model, &bytes, &mut m);
            m
        }).map_err(|e| format!("model import: {e}")))
    }
    /// parts B1.1 (agreed with bank_template): CASC content key of model key or texture path
    /// `path` when this catalogue reads from the active GameFiles mirror (storage index: no
    /// read, no second MD5). `None` for legacy folder roots (the caller hashes the bytes).
    pub fn content_key(&self, path: &str) -> Option<[u8; 16]> {
        let g = d2r_assets::gamefiles::active()?;
        let m = g.mirror();
        let ours = self.texture_roots.iter().any(|r| r == m) || self.import.as_ref().is_some_and(|i| i.roots.0.iter().any(|r| r == m));
        if !ours {
            return None;
        }
        g.content_key_bytes(rest_bake::source_path(path))
    }
    /// arrow comparison rule `D2R_FOLDER_PART_RULE=1` (first part per mesh name).
    pub(super) fn first_part_per_name(&self) -> bool {
        self.first_part_per_name
    }

    /// Imported entry of a model outside the catalog folders.
    fn imported(&self, model: &str) -> Option<Result<Arc<Imported>>> {
        self.imported_with_reader(model, None)
    }

    fn imported_with_reader(&self, model: &str, indexed: Option<IndexedModel>) -> Option<Result<Arc<Imported>>> {
        if self.parts.contains_key(model) {
            return None;
        }
        self.import.as_ref()?;
        srccache::touch();
        if let Some(v) = self.caches.models.get(model) {
            return Some(v.map_err(super::WindowError));
        }
        let sf_gate = if model_singleflight_on() && indexed.is_none() {
            Some(
                self.caches
                    .model_loads
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .entry(model.to_owned())
                    .or_default()
                    .clone(),
            )
        } else {
            None
        };
        let sf_loading = sf_gate.as_ref().map(|g| g.lock().unwrap_or_else(|e| e.into_inner()));
        if sf_loading.is_some() {
            if let Some(v) = self.caches.models.get(model) {
                return Some(v.map_err(super::WindowError));
            }
        }
        if d2r_assets::stop::requested() {
            // start: the viewer is leaving (stop file): no new import (not cached; a stop run
            // measured 10.8 s of seed-window model imports after the request)
            return Some(Err(super::WindowError(d2r_assets::stop::STOPPED.to_string())));
        }
        let first = self.first_part_per_name;
        let t0 = std::time::Instant::now();
        let v = self.import_with_reader(model, indexed)?.map(|m| {
            let mut i = Imported::new(m);
            if first {
                let mut names = HashSet::new();
                i.parts = i.parts.iter().filter(|p| names.insert(p.name.clone())).cloned().collect();
            }
            Arc::new(i)
        });
        let bytes = v.as_ref().map_or(0, |i| imported_bytes(i));
        let v = self.caches.models.insert(srccache::MODELS, model, v, bytes, t0);
        if sf_loading.is_some() {
            drop(sf_loading);
            self.caches.model_loads.lock().unwrap_or_else(|e| e.into_inner()).remove(model);
        }
        srccache::enforce_cap();
        Some(v.map_err(super::WindowError))
    }

    /// parts technique index: whether any mesh of `model` binds a material whose technique is
    /// TerrainMaterial. The terrain rule ([`WindowScene`]) makes a surface only from a group
    /// admitted to the terrain pass, so a model without such a binding has no
    /// terrain surface; the scene then skips its import. Folder models: their inventory record;
    /// imported models: the import if already made, else the model's `MaterialBindings` read
    /// without decoding meshes (`model_import::binding_techniques`, cached). `Err` when the file
    /// cannot be read or parsed. `D2R_TERRAIN_INDEX=0`: always true (every model imported, as
    /// before; comparison runs).
    pub(super) fn may_have_terrain(&self, model: &str) -> Result<bool> {
        self.terrain_lookup(model, None)
    }

    fn terrain_lookup(&self, model: &str, carry: Option<&mut Option<IndexedModel>>) -> Result<bool> {
        if std::env::var("D2R_TERRAIN_INDEX").is_ok_and(|v| v == "0") {
            return Ok(true);
        }
        self.technique_lookup(model, "TerrainMaterial", carry)
    }

    pub(super) fn may_bind_technique(&self, model: &str, technique: &str) -> Result<bool> {
        self.technique_lookup(model, technique, None)
    }

    fn technique_lookup(&self, model: &str, technique: &str, carry: Option<&mut Option<IndexedModel>>) -> Result<bool> {
        let matches = |name: Option<&str>| name == Some(technique);
        if let Some(r) = self.records.get(model) {
            return Ok(r.materials.iter().any(|(_, t)| matches(t.as_deref())));
        }
        if self.parts.contains_key(model) {
            return Ok(true); // folder parts without an inventory record: the import path reports it
        }
        let Some(imp) = self.import.as_ref() else { return Ok(true) };
        if let Some(Ok(i)) = self.caches.models.get(model) {
            return Ok(i.record.materials.iter().any(|(_, t)| matches(t.as_deref())));
        }
        if let Some(v) = imp.index.lock().unwrap().get(model) {
            return v.as_ref().map(|names| names.iter().any(|n| n == technique)).map_err(|e| super::WindowError(e.clone()));
        }
        // Names listed for this model's content key by an earlier run answer without a read.
        // A model that does bind the technique is then read once by its import, as before.
        let key = imp.memo.as_ref().and_then(|_| d2r_assets::gamefiles::active())
            .and_then(|g| g.content_key_bytes(rest_bake::source_path(model)));
        if let (Some(memo), Some(key)) = (imp.memo.as_ref(), key.as_ref()) {
            if let Some(names) = memo.known.get(key) {
                imp.index.lock().unwrap().entry(model.to_owned()).or_insert_with(|| Ok(names.clone()));
                return Ok(names.iter().any(|n| n == technique));
            }
        }
        let sf_gate = if model_singleflight_on() && carry.is_none() {
            Some(
                imp.technique_loads
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .entry(model.to_owned())
                    .or_default()
                    .clone(),
            )
        } else {
            None
        };
        let sf_loading = sf_gate.as_ref().map(|g| g.lock().unwrap_or_else(|e| e.into_inner()));
        if sf_loading.is_some() {
            if let Some(v) = imp.index.lock().unwrap().get(model) {
                return v.as_ref().map(|names| names.iter().any(|n| n == technique)).map_err(|e| super::WindowError(e.clone()));
            }
        }
        let names_from = |meshes: Vec<(String, Vec<Option<String>>)>| {
            let mut names: Vec<_> = meshes.into_iter().flat_map(|(_, names)| names.into_iter().flatten()).collect();
            names.sort_unstable();
            names.dedup();
            Arc::<[String]>::from(names)
        };
        let mut positive = None;
        let v = imp.roots.read(rest_bake::source_path(model)).and_then(|bytes| {
            if carry.is_none() {
                return crate::generation::model_import::binding_techniques(&bytes).map(names_from);
            }
            let mut indexed = IndexedModel::open(bytes)?;
            let names = names_from(indexed.bindings()?);
            if names.iter().any(|name| name == technique) {
                positive = Some(indexed);
            }
            Ok(names)
        }).map_err(|e| format!("model technique index: {e}"));
        let v = match imp.index.lock().unwrap().entry(model.to_owned()) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                if let Some(carry) = carry {
                    *carry = positive.take();
                }
                if let (Some(memo), Some(key), Ok(names)) = (imp.memo.as_ref(), key.as_ref(), v.as_ref()) {
                    memo.note(key, names);
                }
                slot.insert(v).clone()
            }
            std::collections::hash_map::Entry::Occupied(slot) => slot.get().clone(),
        };
        if sf_loading.is_some() {
            drop(sf_loading);
            imp.technique_loads.lock().unwrap_or_else(|e| e.into_inner()).remove(model);
        }
        v.map(|names| names.iter().any(|n| n == technique)).map_err(super::WindowError)
    }

    /// Parts of `model` (folder entry, else imported); `Err` when the import fails.
    pub(super) fn model_parts(&self, model: &str) -> Result<Option<Arc<[Arc<Part>]>>> {
        if let Some(p) = self.parts.get(model) {
            return Ok(Some(p.clone()));
        }
        match self.imported(model) {
            Some(i) => Ok(Some(i?.parts.clone())),
            None => Ok(None),
        }
    }
    pub(super) fn parts(&self, model: &str) -> Arc<[Arc<Part>]> {
        self.model_parts(model).ok().flatten().unwrap_or_else(|| Vec::new().into())
    }
    /// loadperf Report 87: fast cache-hit check for `warm_window` Phase 1.
    pub(super) fn has_model_warmed(&self, model: &str) -> bool {
        if let Some(rec) = self.records.get(model) {
            if rec.raw.is_some() {
                return true;
            }
            if let Some(rel) = rec.raw_vertices.as_deref() {
                return self.caches.raw.get(rel).is_some();
            }
            return true;
        }
        self.parts.contains_key(model) || self.caches.models.get(model).is_some()
    }
    /// loadperf Report 87: fast cache-hit lookup for `warm_window` Phase 2 (lower-case key).
    pub(super) fn cached_texture(&self, lower_key: &str) -> Option<Arc<TextureFile>> {
        self.caches.textures.get(lower_key)
    }
    pub(super) fn record(&self, model: &str) -> Option<Arc<MaterialRecord>> {
        if let Some(r) = self.records.get(model) {
            return Some(r.clone());
        }
        match self.imported(model) {
            Some(Ok(i)) => Some(i.record.clone()),
            _ => None,
        }
    }

    pub(super) fn raw_model(&self, rec: &MaterialRecord) -> Result<Arc<Vec<RawMesh>>> {
        if let Some(r) = &rec.raw {
            return Ok(r.clone());
        }
        let rel = rec.raw_vertices.as_deref().ok_or_else(|| super::WindowError("raw-vertices path".into()))?;
        srccache::touch();
        if let Some(v) = self.caches.raw.get(rel) {
            return Ok(v);
        }
        let t0 = std::time::Instant::now();
        let v = read_json(&self.repo.join(rel))?;
        let mut meshes = Vec::new();
        for m in v.as_array().ok_or_else(|| super::WindowError("raw-vertices list".into()))? {
            let vd = &m["PrimaryVertexData"]["Vertices"];
            let vertices = if vd.is_object() {
                let hex = vd["bytes"].as_str().ok_or_else(|| super::WindowError("raw bytes".into()))?;
                Some(RawVertices {
                    count: vd["count"].as_u64().unwrap_or(0) as u32,
                    stride: vd["stride"].as_u64().unwrap_or(0),
                    bytes: unhex(hex)?,
                })
            } else {
                None
            };
            meshes.push(RawMesh { name: m["Name"].as_str().unwrap_or_default().to_owned(), vertices });
        }
        let v = Arc::new(meshes);
        let bytes = raw_bytes(&v);
        let v = self.caches.raw.insert(srccache::RAW, rel, v, bytes, t0);
        srccache::enforce_cap();
        Ok(v)
    }

    pub(super) fn texture(&self, path: &str) -> Result<Arc<TextureFile>> {
        let key = path.to_lowercase();
        srccache::touch();
        if let Some(t) = self.caches.textures.get(&key) {
            return Ok(t);
        }
        let trace = crate::generation::window_producer::warm_trace::on();
        let tg = std::time::Instant::now();
        let gate = self.caches.texture_loads.lock().unwrap().entry(key.clone()).or_default().clone();
        let _loading = gate.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = self.caches.textures.get(&key) {
            if trace {
                crate::generation::window_producer::warm_trace::add(crate::generation::window_producer::warm_trace::TEX_GATE, tg);
            }
            return Ok(t);
        }
        let t0 = std::time::Instant::now();
        let t = Arc::new(if trace { self.read_texture_traced(&key)? } else { self.read_texture_uncached(&key, true)? });
        let bytes = t.bytes.capacity() as i64;
        let t = self.caches.textures.insert(srccache::TEXTURES, &key, t, bytes, t0);
        drop(_loading);
        self.caches.texture_loads.lock().unwrap().remove(&key);
        srccache::enforce_cap();
        // loadperf build 15 + Report 72: populate OWNER_MEMO for this texture file's contiguous
        // levels. When `D2R_TEX_SHA_CACHE` hits by immutable CASC content key + quality + range,
        // skip CPU SHA-256 completely; on miss, compute once and persist the 57-byte record.
        let ts = std::time::Instant::now();
        let _sha_trace = TraceOnDrop(trace.then_some(ts));
        if let (Some(&(start, _)), Some(&(last, n))) = (t.levels.first(), t.levels.last()) {
            let end = last + n;
            let back_to_back = t.levels.windows(2).all(|w| w[0].0 + w[0].1 == w[1].0);
            if back_to_back && (end - start) * 8 >= t.bytes.len() * 7 {
                let owner: Arc<dyn AsRef<[u8]> + Send + Sync> = t.clone();
                let cache_key = (|| -> Option<(&'static TextureShaMemo, TexShaKey)> {
                    let g = d2r_assets::gamefiles::active()?;
                    if self.texture_roots.len() != 1 || self.texture_roots[0] != g.mirror() {
                        return None;
                    }
                    let memo = TextureShaMemo::global()?;
                    let ck = parse_content_key16(&g.content_key(&key)?)?;
                    let q = tex_quality_tag(d2r_assets::texture::TextureQuality::startup());
                    Some((memo, (ck, q, u32::try_from(start).ok()?, u32::try_from(end).ok()?)))
                })();
                if let Some((memo, ck)) = cache_key {
                    if let Some(sha) = memo.get(&ck) {
                        crate::generation::stream_source::payload_sha_insert(&owner, start..end, sha);
                    } else if let Some(sha) = crate::generation::stream_source::payload_sha_ahead_get(&owner, start..end) {
                        memo.note(ck, sha);
                    }
                } else {
                    let _ = crate::generation::stream_source::payload_sha_ahead_get(&owner, start..end);
                }
            }
        }
        Ok(t)
    }

    /// loadperf Report 89 (timing only): [`Self::read_texture_uncached`] with the read and the parse timed.
    fn read_texture_traced(&self, key: &str) -> Result<TextureFile> {
        use crate::generation::window_producer::warm_trace as wt;
        let t = std::time::Instant::now();
        let bytes = d2r_assets::gamefiles::read_from_roots(&self.texture_roots, key).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                super::WindowError(format!("texture source missing: {key}"))
            } else {
                super::WindowError(e.to_string())
            }
        })?;
        wt::add(wt::TEX_READ, t);
        wt::bytes(bytes.len());
        let t = std::time::Instant::now();
        let out = TextureFile::parse(bytes)?.select_quality(key, d2r_assets::texture::TextureQuality::startup(), true);
        wt::add(wt::TEX_PARSE, t);
        out
    }

    /// parts B1.1: texture `key` (lower case) read and parsed from the texture roots, NOT
    /// cached ([`Self::texture`] is this plus the shared cache).
    pub(super) fn read_texture_uncached(&self, key: &str, compact: bool) -> Result<TextureFile> {
        let bytes = d2r_assets::gamefiles::read_from_roots(&self.texture_roots, key).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                super::WindowError(format!("texture source missing: {key}"))
            } else {
                super::WindowError(e.to_string())
            }
        })?;
        TextureFile::parse(bytes)?.select_quality(key, d2r_assets::texture::TextureQuality::startup(), compact)
    }
}

/// loadperf Report 89 (timing only): adds the texture SHA memo time when dropped.
struct TraceOnDrop(Option<std::time::Instant>);
impl Drop for TraceOnDrop {
    fn drop(&mut self) {
        if let Some(t) = self.0 {
            use crate::generation::window_producer::warm_trace as wt;
            wt::add(wt::TEX_SHA, t);
        }
    }
}

fn unhex(s: &str) -> Result<Vec<u8>> {
    let b = s.as_bytes();
    if b.len() % 2 != 0 {
        return err("odd hex");
    }
    let d = |c: u8| -> Result<u8> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            _ => err("hex digit"),
        }
    };
    b.chunks_exact(2).map(|p| Ok(d(p[0])? << 4 | d(p[1])?)).collect()
}

/// One source placement (assembly placement or room ground) in scene order: the
/// per-instance record of 933's
/// `WindowInstances` before the part split (928b). Each model part whose techniques
/// are all `StandardMaterial` is a bank instance, all `FoliageMaterial` a foliage
/// instance, `TerrainMaterial` a terrain surface (see `packet.rs`, `Self::terrain`);
/// a part is drawn only when `visible & part.renderLayer != 0`.
pub struct Place {
    /// Installed model game path (lower case); the asset key with the part name. parts: a
    /// placement of a cloth entity carries the suffix `rest_bake::CLOTH_KEY` (bind pose).
    pub model: Arc<str>,
    /// Model `visibleLayers` (room ground: all layers).
    pub visible: u32,
    /// World matrix (row-vector convention, translation in row 3), f64.
    pub world: Mat,
    /// Last transform-chain entity (draw receipts); empty for room ground.
    pub entity: Arc<str>,
    /// Placement `model.shadowMask` (draw receipts); `None` for room ground.
    pub shadow_mask: Option<u32>,
    /// Placement `model.lightMask` (draw receipts); `None` for room ground.
    pub light_mask: Option<u32>,
}

fn empty_arc_str() -> Arc<str> {
    static EMPTY: std::sync::OnceLock<Arc<str>> = std::sync::OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::from("")))
}

struct Surface {
    vertices: Vec<[f64; 7]>,
    indices: Vec<u32>,
    min: [f64; 2],
    max: [f64; 2],
}

/// Window terrain: clipped source terrain triangles (`[x,y,z,0,nx,ny,nz]`).
#[derive(Clone, Debug, Default)]
pub struct WindowTerrain {
    pub vertices: Vec<[f32; 7]>,
    pub indices: Vec<u32>,
}

/// Counts of [`WindowScene::check_window_sources`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SourceCheck {
    pub placements: usize,
    pub models: usize,
    /// Models outside the catalog folders (served by the model import stage).
    pub imported: usize,
    pub parts: usize,
    pub textures: usize,
}

/// Immutable placement scene over one or more assembly documents.
pub struct WindowScene {
    pub(super) catalog: Arc<SourceCatalog>,
    places: Vec<Place>,
    owners: HashMap<[i64; 2], Vec<usize>>,
    terrain: SceneTerrain,
    /// The placements whose entity has a `FadeTargetComponent` or
    /// `WallTransparencyComponent`, keyed by the draw receipt facts (last chain entity, world bits) ->
    /// `(targetId, ghostShadows, wallTransparency)`. `targetId` is empty for standalone `WallTransparencyComponent`
    /// walls without a preset `VisualDataBox` (e.g. burning hut `cott7.json`). Runtime only.
    fade: HashMap<(String, [u64; 16]), (Arc<str>, Option<bool>, bool)>,
    /// Batch 16A: placements whose `ModelDefinitionComponent` sets
    /// `floorModel: true` (List-2 floor models such as Act II curb stones and Cave stairs). Runtime only.
    floor_model: HashSet<(String, [u64; 16])>,
    /// Placements carrying `ChangeVisibilityOnDataEventComponent` with `popGroup > 0` or a
    /// supported named event (`(popGroup, eventName, visibleOnEvent)`). Runtime only.
    data_event: HashMap<(String, [u64; 16]), (i64, Option<Arc<str>>, bool)>,
    /// fade: `WallTransparencyComponent` placements with a `wallTileLocalCoord` link: preset tile origin + link
    /// (plan-local tiles; the original's preset-origin grid). Runtime only.
    wall_link: HashMap<(String, [u64; 16]), [i64; 2]>,
}

/// fade: the `wallTileLocalCoord` of a `WallTransparencyComponent` (`(-1, -1)` = no link).
fn wall_local(c: &Value) -> Option<[i64; 2]> {
    let l = &c["wallTileLocalCoord"];
    let v = [l["x"].as_i64()?, l["y"].as_i64()?];
    (v != [-1, -1]).then_some(v)
}

/// fade: the linked wall tile of a preset placement (`None` without a preset origin or link).
fn wall_link_of(local: Option<[i64; 2]>, preset: bool, placement: &Value) -> Option<[i64; 2]> {
    let l = local.filter(|_| preset)?;
    let o = crate::generation::layout::layout_tile_origin(placement)?;
    Some([o[0] + l[0], o[1] + l[1]])
}

/// The receipt key of a placement (entity, world matrix bits).
pub fn fade_key(entity: &str, world: &Mat) -> (String, [u64; 16]) {
    let mut bits = [0u64; 16];
    for (r, row) in world.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            bits[r * 4 + c] = v.to_bits();
        }
    }
    (entity.to_owned(), bits)
}

/// Extract a non-empty `targetId` from either a JSON string or integer (matching `environment.rs`).
fn target_id_str(c: &Value) -> Option<String> {
    c["targetId"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| c["targetId"].as_u64().map(|n| n.to_string()))
        .filter(|t| !t.is_empty())
}

/// World XZ AABB `[min_x, max_x, min_z, max_z]` of a preset `VisualDataBoxDefinitionComponent`.
fn visual_box_xz(c: &Value, chain: &[Arc<Value>], offset: &crate::generation::assembled::Offset, anchor: &[f64; 3]) -> Option<[f64; 4]> {
    let world = crate::terrain::chain_world_by(chain, |a, b| gemm(a, b), false).ok()?;
    let off = offset.f64s().unwrap_or([0.0; 3]);
    let lo_x = c["min"]["x"].as_f64()?;
    let lo_z = c["min"]["z"].as_f64()?;
    let hi_x = c["max"]["x"].as_f64()?;
    let hi_z = c["max"]["z"].as_f64()?;
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_z = f64::INFINITY;
    let mut max_z = f64::NEG_INFINITY;
    for (lx, lz) in [(lo_x, lo_z), (lo_x, hi_z), (hi_x, lo_z), (hi_x, hi_z)] {
        let wx = lx * world[0][0] + lz * world[2][0] + world[3][0] + off[0] + anchor[0];
        let wz = lx * world[0][2] + lz * world[2][2] + world[3][2] + off[2] + anchor[2];
        min_x = min_x.min(wx);
        max_x = max_x.max(wx);
        min_z = min_z.min(wz);
        max_z = max_z.max(wz);
    }
    (min_x.is_finite() && max_x.is_finite() && min_z.is_finite() && max_z.is_finite()).then_some([min_x, max_x, min_z, max_z])
}

/// Match a `WallTransparencyComponent` entity at world `(wx, wz)` to the nearest
/// `VisualDataBoxDefinitionComponent` in the same preset within a wall-thickness margin (`8.0` HD units).
/// Multi-building presets (`lutn`, `lutw`, `trav*`, `bridge`, `burbs*`, `slums*`, `townwest`) thus bind
/// each building's front walls to its own interior box and keep distant exterior props standalone.
fn match_wall_box_target(boxes: &[(Arc<str>, [f64; 4])], wx: f64, wz: f64) -> Option<Arc<str>> {
    const WALL_BOX_MARGIN: f64 = 8.0;
    let mut best: Option<(f64, &Arc<str>)> = None;
    for (tid, [min_x, max_x, min_z, max_z]) in boxes {
        let dx = (min_x - wx).max(0.0).max(wx - max_x);
        let dz = (min_z - wz).max(0.0).max(wz - max_z);
        let dist = dx.hypot(dz);
        if dist <= WALL_BOX_MARGIN && best.is_none_or(|(bd, _)| dist < bd) {
            best = Some((dist, tid));
        }
    }
    best.map(|(_, tid)| Arc::clone(tid))
}

/// Per preset instance
/// (`Arc::as_ptr(&placement)`) the legacy single `targetId` and every `VisualDataBoxDefinitionComponent` XZ box.
#[derive(Default)]
struct PresetWall {
    targets: HashMap<usize, Arc<str>>,
    boxes: HashMap<usize, Vec<(Arc<str>, [f64; 4])>>,
}

fn wall_box_match_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_WALL_BOX_MATCH").map_or(true, |v| v != "0"))
}

/// fade: `D2R_WALL2_FADE=0` restores the Batch 25 box matching for standalone walls.
fn wall2_on() -> bool {
    crate::generation::wall2_regions::wall2_fade_on()
}

fn wall_no_floor_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_WALL_NO_FLOOR").map_or(true, |v| v != "0"))
}

/// The fade target of a standalone `WallTransparencyComponent` at world `(wx, wz)`:
/// its own building's box (`D2R_WALL_BOX_MATCH`, default on) or the preset's single target; `""` = standalone.
fn wall_target(walls: Option<&PresetWall>, placement: usize, wx: f64, wz: f64) -> Arc<str> {
    let found = if wall_box_match_on() {
        walls.and_then(|w| w.boxes.get(&placement)).and_then(|boxes| match_wall_box_target(boxes, wx, wz))
    } else {
        walls.and_then(|w| w.targets.get(&placement)).cloned()
    };
    found.unwrap_or_else(|| Arc::from(""))
}

impl WindowScene {
    /// The `FadeTargetComponent.targetId`, `ModelDefinitionComponent.ghostShadows`,
    /// and whether the entity is a `WallTransparencyComponent` front wall (semi-transparent rather than hidden when
    /// faded) of the placement that made a draw (its receipt's entity and world).
    pub fn fade_target(&self, entity: &str, world: &Mat) -> Option<(&str, Option<bool>, bool)> {
        self.fade.get(&fade_key(entity, world)).map(|(t, g, w)| (&**t, *g, *w))
    }
    /// Batch 16A: whether the placement's `ModelDefinitionComponent` sets `floorModel: true`.
    pub fn floor_model(&self, entity: &str, world: &Mat) -> bool {
        self.floor_model.contains(&fade_key(entity, world))
    }
    /// `(popGroup, eventName, visibleOnEvent)` for `ChangeVisibilityOnDataEventComponent`.
    pub fn data_event(&self, entity: &str, world: &Mat) -> Option<(i64, Option<&str>, bool)> {
        self.data_event.get(&fade_key(entity, world)).map(|(pg, ev, vis)| (*pg, ev.as_deref(), *vis))
    }
    /// fade: the linked wall tile of a `WallTransparencyComponent` placement (preset origin + `wallTileLocalCoord`).
    pub fn wall_link(&self, entity: &str, world: &Mat) -> Option<[i64; 2]> {
        self.wall_link.get(&fade_key(entity, world)).copied()
    }
}

/// How [`WindowScene`] builds its terrain surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerrainMode {
    /// Every placement's model is imported at the scene build and every TerrainMaterial
    /// surface is made then (the scene order); a missing model fails the build.
    Eager,
    /// Surfaces are made per placement on the first window that may need them: the
    /// placements owned by windows within [`TERRAIN_MARGIN`] of the demanded window.
    /// A missing model fails that window ([`WindowScene::try_terrain`]), not the build.
    Lazy,
}

/// AUTHORED margin of the lazy terrain (units; 160 = one window):
/// 4 windows. Basis (CPU measurement, SCENE line of the seed 3101 camp + Blood Moor
/// plan): the widest TerrainMaterial surface reaches 497.4 units beyond its owner window.
/// A surface beyond the margin is detected when it is made (a `SCENE wide` line); it is
/// then added to every later window, and windows already built that it touches are
/// reported as `SCENE UNRESOLVED`.
pub const TERRAIN_MARGIN: f64 = 640.0;

struct SceneTerrain {
    mode: TerrainMode,
    owner_of: Vec<[i64; 2]>,
    cells: Vec<std::sync::OnceLock<std::result::Result<Vec<Surface>, String>>>,
    state: Mutex<TerrainState>,
    /// First room-ground placement (the SCENE line).
    ground_start: usize,
}

#[derive(Default)]
struct TerrainState {
    /// Placements with a surface beyond the margin (ascending).
    wide: Vec<usize>,
    /// Windows whose terrain was made, with their bounds.
    served: HashMap<[i32; 2], [f64; 4]>,
    /// Placements whose surfaces were made, surfaces, max reach (units).
    made: usize,
    surfaces: usize,
    reach: f64,
}

impl SceneTerrain {
    fn new(mode: TerrainMode, places: &[Place], owners: &HashMap<[i64; 2], Vec<usize>>, ground_start: usize) -> Self {
        let mut owner_of = vec![[0i64; 2]; places.len()];
        for (o, list) in owners {
            for &i in list {
                owner_of[i] = *o;
            }
        }
        Self {
            mode,
            owner_of,
            cells: (0..places.len()).map(|_| std::sync::OnceLock::new()).collect(),
            state: Mutex::new(TerrainState::default()),
            ground_start,
        }
    }
}

/// Whether a surface of a placement owned by window `owner` within the margin may reach bounds `b`.
fn near(owner: [i64; 2], b: &[f64; 4]) -> bool {
    let o = window_bounds(owner);
    !(o[1] + TERRAIN_MARGIN < b[0] || o[0] - TERRAIN_MARGIN > b[1] || o[3] + TERRAIN_MARGIN < b[2] || o[2] - TERRAIN_MARGIN > b[3])
}

/// Window bounds `[x0, x1, z0, z1]` (units) of window `key` (tiles).
fn window_bounds(key: [i64; 2]) -> [f64; 4] {
    [key[0] as f64 * 10.0, (key[0] as f64 + 16.0) * 10.0, key[1] as f64 * 10.0, (key[1] as f64 + 16.0) * 10.0]
}

/// How far surface `s` reaches beyond bounds `b` (units, 0 inside).
fn reach_beyond(s: &Surface, b: &[f64; 4]) -> f64 {
    (b[0] - s.min[0]).max(s.max[0] - b[1]).max(b[2] - s.min[1]).max(s.max[1] - b[3]).max(0.0)
}

fn overlaps(s: &Surface, b: &[f64; 4]) -> bool {
    !(s.max[0] < b[0] || s.min[0] > b[1] || s.max[1] < b[2] || s.min[1] > b[3])
}

/// Visible TerrainMaterial groups in placement order. Legacy folder entries carry only
/// mesh-level material inventories and retain the mesh-level classification.
fn place_surfaces(catalog: &SourceCatalog, place: &Place) -> Result<Vec<Surface>> {
    let normal = normal_matrix(&place.world)?;
    // parts technique index: no TerrainMaterial binding, no surface (import skipped).
    if !catalog.may_have_terrain(&place.model).map_err(|e| super::WindowError(format!("missing source model {}: {e}", place.model)))? {
        return Ok(Vec::new());
    }
    let parts = catalog
        .model_parts(&place.model)
        .map_err(|e| super::WindowError(format!("missing source model {}: {e}", place.model)))?
        .ok_or_else(|| super::WindowError(format!("missing source model {}", place.model)))?;
    let mut out = Vec::new();
    for part in parts.iter() {
        if place.visible & part.render_layer == 0 {
            continue;
        }
        let rec = catalog
            .record(&place.model)
            .ok_or_else(|| super::WindowError(format!("material inventory {}", place.model)))?;
        let mut tech = rec.part_techniques(part);
        tech.sort_by(|a, b| a.unwrap_or("None").cmp(b.unwrap_or("None")));
        tech.dedup();
        if tech != [Some("TerrainMaterial")] {
            continue;
        }
        out.push(surface(part, &place.world, &normal)?);
    }
    Ok(out)
}

/// Clip `s` to window bounds `b` (projected x - 1.224745 y) and append it to `out`.
fn clip_into(out: &mut WindowTerrain, s: &Surface, b: &[f64; 4]) {
    for tri in s.indices.chunks_exact(3) {
        let mut poly: Vec<[f64; 7]> = tri.iter().map(|i| s.vertices[*i as usize]).collect();
        for (axis, edge, sign) in [(0, b[0], 1.0), (0, b[1], -1.0), (2, b[2], 1.0), (2, b[3], -1.0)] {
            if poly.is_empty() {
                break;
            }
            let mut dest = Vec::with_capacity(poly.len() + 1);
            for j in 0..poly.len() {
                let a = poly[j];
                let z = poly[(j + 1) % poly.len()];
                let da: f64 = sign * (a[axis] - 1.224745 * a[1] - edge);
                let db: f64 = sign * (z[axis] - 1.224745 * z[1] - edge);
                if da >= -1e-7 {
                    dest.push(a);
                }
                if (da >= 0.0) != (db >= 0.0) {
                    let t = da / (da - db);
                    let mut v = [0.0; 7];
                    for k in 0..7 {
                        v[k] = a[k] + (z[k] - a[k]) * t;
                    }
                    dest.push(v);
                }
            }
            poly = dest;
        }
        if poly.len() >= 3 {
            let start = out.vertices.len() as u32;
            out.vertices.extend(poly.iter().map(|v| v.map(|x| x as f32)));
            for i in 1..poly.len() as u32 - 1 {
                out.indices.extend([start, start + i, start + i + 1]);
            }
        }
    }
}

/// Python `float // float`.
fn py_floordiv(a: f64, b: f64) -> f64 {
    let mut m = a % b;
    let mut div = (a - m) / b;
    if m != 0.0 && ((b < 0.0) != (m < 0.0)) {
        m += b;
        div -= 1.0;
    }
    let _ = m;
    if div != 0.0 {
        let f = div.floor();
        if div - f > 0.5 { f + 1.0 } else { f }
    } else {
        0.0f64.copysign(a / b)
    }
}

/// AUTHORED owner rule: `int(v // 160) * 16` (tiles) of `offsetWorld` x and z.
fn owner_axis(v: &Value) -> Result<i64> {
    if let Some(i) = v.as_i64() {
        return Ok(i.div_euclid(160) * 16);
    }
    let f = v.as_f64().ok_or_else(|| super::WindowError("offsetWorld".into()))?;
    Ok(py_floordiv(f, 160.0) as i64 * 16)
}

/// Owner window of an `offsetWorld` JSON vector (x, z).
fn json_owner(o: &Value) -> Result<[i64; 2]> {
    let o = o.as_array().filter(|a| a.len() == 3).ok_or_else(|| super::WindowError("offsetWorld".into()))?;
    Ok([owner_axis(&o[0])?, owner_axis(&o[2])?])
}
fn offset_owner(o: &Offset) -> Result<[i64; 2]> {
    match o {
        Offset::Int(v) => Ok([v[0].div_euclid(160) * 16, v[2].div_euclid(160) * 16]),
        Offset::Json(v) => json_owner(v),
    }
}

fn vec3(v: &Value) -> Result<[f64; 3]> {
    let a = v.as_array().filter(|a| a.len() == 3).ok_or_else(|| super::WindowError("vector3".into()))?;
    let n = |i: usize| a[i].as_f64().ok_or_else(|| super::WindowError("vector3 number".into()));
    Ok([n(0)?, n(1)?, n(2)?])
}

fn m3(m: &Mat) -> [[f64; 3]; 3] {
    [[m[0][0], m[0][1], m[0][2]], [m[1][0], m[1][1], m[1][2]], [m[2][0], m[2][1], m[2][2]]]
}

/// `np.linalg.inv(world[:3,:3]).T`.
pub(super) fn normal_matrix(world: &Mat) -> Result<[[f64; 3]; 3]> {
    Ok(transpose(&inv(&m3(world)).ok_or_else(|| super::WindowError("singular placement matrix".into()))?))
}
pub(super) fn world3(world: &Mat) -> [[f64; 3]; 3] {
    m3(world)
}

#[cfg(test)]
impl WindowScene {
    /// parts tests: a scene of the given placements, all owned by window `key`.
    pub(super) fn for_test(catalog: Arc<SourceCatalog>, places: Vec<Place>, key: [i64; 2]) -> Self {
        let owners = HashMap::from([(key, (0..places.len()).collect())]);
        // No terrain surfaces in test scenes (as before scene).
        let terrain = SceneTerrain::new(TerrainMode::Lazy, &places, &owners, places.len());
        terrain.cells.iter().for_each(|c| drop(c.set(Ok(Vec::new()))));
        Self { catalog, places, owners, terrain, fade: HashMap::new(), floor_model: HashSet::new(), data_event: HashMap::new(), wall_link: HashMap::new() }
    }
}

/// Parallelise `WindowScene::from_pieces_with`'s placement transform loop across CPU workers
/// when an assembly has >= 2,048 placements (e.g. Act III 168k-placement plans). Preserves exact preset-then-cluster
/// encounter order for `places` and `owners` (bit-identical output). `D2R_SCENE_PLACEMENTS_PAR=0`: serial.
pub fn scene_placements_par_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| scene_placements_par_for(std::env::var("D2R_SCENE_PLACEMENTS_PAR").ok().as_deref()))
}

fn scene_placements_par_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

/// Pre-warm lazy window terrain candidates on the `sources` thread beside `serialize + compute`
/// (`D2R_TERRAIN_WARM_BESIDE=0`: build lazy terrain only inside `try_terrain` after compute).
pub fn terrain_warm_beside_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| terrain_warm_beside_for(std::env::var("D2R_TERRAIN_WARM_BESIDE").ok().as_deref()))
}

fn terrain_warm_beside_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

/// Parallel workers hold one of these per placement until the ordered merge.
/// The final entity and world already encode the receipt key. Carry only the
/// metadata here to keep these temporary vectors compact.
struct BuiltPlacement {
    place: Place,
    owner: [i64; 2],
    is_floor: bool,
    data_event: Option<(i64, Option<Arc<str>>, bool)>,
    fade: Option<(Arc<str>, Option<bool>, bool)>,
    wall_link: Option<[i64; 2]>,
}

#[derive(Default)]
struct BuiltPlacements {
    places: Vec<Place>,
    owners: HashMap<[i64; 2], Vec<usize>>,
    fade: HashMap<(String, [u64; 16]), (Arc<str>, Option<bool>, bool)>,
    floor_model: HashSet<(String, [u64; 16])>,
    data_event: HashMap<(String, [u64; 16]), (i64, Option<Arc<str>>, bool)>,
    wall_link: HashMap<(String, [u64; 16]), [i64; 2]>,
}

impl BuiltPlacements {
    fn push(&mut self, built: BuiltPlacement) -> [i64; 2] {
        // A bare wall link does not qualify a placement for the receipt maps.
        // Construct one owned key per insertion, including duplicates in scene order.
        if built.is_floor || built.data_event.is_some() || built.fade.is_some() {
            let key = || fade_key(&built.place.entity, &built.place.world);
            if built.is_floor {
                self.floor_model.insert(key());
            }
            if let Some(v) = built.data_event {
                self.data_event.insert(key(), v);
            }
            if let Some(v) = built.fade {
                self.fade.insert(key(), v);
            }
            if let Some(v) = built.wall_link {
                self.wall_link.insert(key(), v);
            }
        }
        self.places.push(built.place);
        built.owner
    }
}

fn parse_data_event(ev: &Value) -> Option<(i64, Option<Arc<str>>, bool)> {
    let vis_on_ev = ev["visibleOnEvent"].as_bool()?;
    let pop_group = ev["popGroup"].as_i64().unwrap_or(-1);
    let event_name = ev["eventName"]
        .as_str()
        .filter(|name| *name == "TalRashaDoorCreated")
        .map(Arc::from);
    (pop_group > 0 || event_name.is_some()).then_some((pop_group, event_name, vis_on_ev))
}

fn build_placement(
    p: &Placement,
    preset: bool,
    anchor: [f64; 3],
    preset_targets: Option<&PresetWall>,
    wall_transparency_on: bool,
    data_event_on: bool,
) -> Result<BuiltPlacement> {
    let chain = &p.row.chain;
    // The product of the reversed chain with `gemm`, as before; an
    // inheritOnlyPosition link exact under a translating parent (`terrain::chain_world_by`).
    let mut world = crate::terrain::chain_world_by(&chain[..], |a, b| gemm(a, b), false).map_err(|e| super::WindowError(e.to_string()))?;
    let off = p.offset.f64s().ok_or_else(|| super::WindowError("vector3".into()))?;
    for k in 0..3 {
        world[3][k] += off[k];
    }
    if preset {
        for k in 0..3 {
            world[3][k] += anchor[k];
        }
    }
    let mut visible = p.row.visible_layers().ok_or_else(|| super::WindowError("visibleLayers".into()))? as u32;
    let entity: Arc<str> = match chain.last().and_then(|l| l["entity"].as_str()) {
        Some(s) if !s.is_empty() => Arc::from(s),
        _ => empty_arc_str(),
    };
    let shadow_mask = p.row.shadow_mask().and_then(|m| u32::try_from(m).ok());
    let light_mask = p.row.light_mask().and_then(|m| u32::try_from(m).ok());
    // A preset instance of several DRLG rooms (placement `sizeTiles`,
    // e.g. the 56x40-tile Rogue Encampment) is owned per room: the window of the
    // 8x8-tile room that holds the model (its position inside the instance, clamped
    // to the instance's rooms). Without `sizeTiles` (one-room presets, clusters,
    // region-5 manifests) the owner stays the window of `offsetWorld`.
    let rooms = p.placement.value["sizeTiles"].as_array().filter(|s| preset && s.len() == 2).map(|s| {
        [s[0].as_i64().unwrap_or(8), s[1].as_i64().unwrap_or(8)].map(|t| ((t + 7) / 8).max(1))
    });
    let owner = match rooms {
        Some(rooms) => {
            let room = |k: usize, r: i64| (((world[3][k] - anchor[k] - off[k]) / 80.0).floor() as i64).clamp(0, r - 1) as f64 * 80.0;
            let (x, z) = (off[0] + room(0, rooms[0]), off[2] + room(2, rooms[1]));
            [py_floordiv(x, 160.0) as i64 * 16, py_floordiv(z, 160.0) as i64 * 16]
        }
        None => offset_owner(&p.offset)?,
    };
    // A cloth entity's placement keys its model at the bind pose (rest_bake).
    let model = rest_bake::place_key_arc(&p.row.resolved_model, &p.row.components);
    // house-roof-hide HOOK + Batch 16A systemic wall transparency, floorModel & data events:
    let component = |t: &str| p.row.components.iter().find(|c| c["type"] == t);
    let model_comp = component("ModelDefinitionComponent");
    let is_floor = model_comp.and_then(|c| c["floorModel"].as_bool()) == Some(true);
    let ev_val = if data_event_on
        && let Some(ev) = component("ChangeVisibilityOnDataEventComponent")
        && let Some((pop_group, event_name, vis_on_ev)) = parse_data_event(ev)
    {
        if visible == 0 && vis_on_ev {
            visible = 1;
        }
        Some((pop_group, event_name, vis_on_ev))
    } else {
        None
    };
    let fade_val = if let Some(target) = component("FadeTargetComponent").and_then(target_id_str) {
        let ghost = model_comp.and_then(|c| c["ghostShadows"].as_bool());
        let is_wall = wall_transparency_on && component("WallTransparencyComponent").is_some();
        Some((Arc::from(target), ghost, is_wall))
    } else if wall_transparency_on && wall2_on() && component("WallTransparencyComponent").is_some() {
        // fade: every standalone `WallTransparencyComponent` follows the classic Wall2 occlusion of its tile.
        Some((empty_arc_str(), model_comp.and_then(|c| c["ghostShadows"].as_bool()), true))
    } else if wall_transparency_on && component("WallTransparencyComponent").is_some() && !(wall_no_floor_on() && is_floor) {
        // Multi-building box matching; `floorModel` ground props without their own target stay opaque.
        let ghost = model_comp.and_then(|c| c["ghostShadows"].as_bool());
        let target = wall_target(preset_targets, Arc::as_ptr(&p.placement) as usize, world[3][0], world[3][2]);
        Some((target, ghost, true))
    } else {
        None
    };
    let link = if wall_transparency_on {
        wall_link_of(component("WallTransparencyComponent").and_then(wall_local), preset, &p.placement.value)
    } else {
        None
    };
    Ok(BuiltPlacement {
        place: Place { model, visible, world, entity, shadow_mask, light_mask },
        owner,
        is_floor,
        data_event: ev_val,
        fade: fade_val,
        wall_link: link,
    })
}

/// loadperf Report 83: memoise `ModelRow`-invariant fields (`chain_world_by`, `visible_layers`,
/// `entity`, `shadow_mask`, `rest_bake::place_key`) per `Arc<ModelRow>` pointer and `sizeTiles`
/// per `Arc<Provenance>` pointer inside `build_all_placements`, plus run-coalesced `owners`
/// insertion. Eliminates redundant JSON chain parses/multiplies across shared `Arc<ModelRow>`s
/// (e.g. Act III 169k placements). `D2R_SCENE_ROW_CACHE=0`: uncached per-placement build.
pub const SCENE_ROW_CACHE_ENV: &str = "D2R_SCENE_ROW_CACHE";

pub fn scene_row_cache_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| scene_row_cache_for(std::env::var(SCENE_ROW_CACHE_ENV).ok().as_deref()))
}

fn scene_row_cache_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

struct CachedModelRow {
    base_world: Mat,
    visible: u32,
    entity: Arc<str>,
    shadow_mask: Option<u32>,
    light_mask: Option<u32>,
    model: Arc<str>,
    is_floor: bool,
    ev_val: Option<(i64, Option<Arc<str>>, bool)>,
    fade_target: Option<Arc<str>>,
    fade_ghost: Option<bool>,
    has_wall: bool,
    wall_local: Option<[i64; 2]>,
}

fn build_placement_cached(
    p: &Placement,
    preset: bool,
    anchor: [f64; 3],
    preset_targets: Option<&PresetWall>,
    wall_transparency_on: bool,
    data_event_on: bool,
    row_cache: &mut PtrHashMap<usize, CachedModelRow>,
    last_prov: &mut Option<(usize, bool, Option<[i64; 2]>)>,
) -> Result<BuiltPlacement> {
    let row_ptr = Arc::as_ptr(&p.row) as usize;
    let (mut world, off, visible, entity, shadow_mask, light_mask, model, is_floor, ev_val, fade_target, fade_ghost, has_wall, wall_local) = if let Some(c) = row_cache.get(&row_ptr) {
        let off = p.offset.f64s().ok_or_else(|| super::WindowError("vector3".into()))?;
        (
            c.base_world,
            off,
            c.visible,
            Arc::clone(&c.entity),
            c.shadow_mask,
            c.light_mask,
            Arc::clone(&c.model),
            c.is_floor,
            c.ev_val.clone(),
            c.fade_target.clone(),
            c.fade_ghost,
            c.has_wall,
            c.wall_local,
        )
    } else {
        let chain = &p.row.chain;
        let base_world = crate::terrain::chain_world_by(&chain[..], |a, b| gemm(a, b), false)
            .map_err(|e| super::WindowError(e.to_string()))?;
        let off = p.offset.f64s().ok_or_else(|| super::WindowError("vector3".into()))?;
        let mut visible = p.row.visible_layers().ok_or_else(|| super::WindowError("visibleLayers".into()))? as u32;
        let entity: Arc<str> = match chain.last().and_then(|l| l["entity"].as_str()) {
            Some(s) if !s.is_empty() => Arc::from(s),
            _ => empty_arc_str(),
        };
        let shadow_mask = p.row.shadow_mask().and_then(|m| u32::try_from(m).ok());
        let light_mask = p.row.light_mask().and_then(|m| u32::try_from(m).ok());
        let model = rest_bake::place_key_arc(&p.row.resolved_model, &p.row.components);
        let component = |t: &str| p.row.components.iter().find(|c| c["type"] == t);
        let model_comp = component("ModelDefinitionComponent");
        let is_floor = model_comp.and_then(|c| c["floorModel"].as_bool()) == Some(true);
        let ev_val = if data_event_on
            && let Some(ev) = component("ChangeVisibilityOnDataEventComponent")
            && let Some((pop_group, event_name, vis_on_ev)) = parse_data_event(ev)
        {
            if visible == 0 && vis_on_ev {
                visible = 1;
            }
            Some((pop_group, event_name, vis_on_ev))
        } else {
            None
        };
        let fade_target: Option<Arc<str>> = component("FadeTargetComponent").and_then(target_id_str).map(Arc::from);
        let has_wall = wall_transparency_on && component("WallTransparencyComponent").is_some();
        let wall_local = if has_wall { component("WallTransparencyComponent").and_then(wall_local) } else { None };
        let fade_ghost = if fade_target.is_some() || has_wall {
            model_comp.and_then(|c| c["ghostShadows"].as_bool())
        } else {
            None
        };
        row_cache.insert(
            row_ptr,
            CachedModelRow {
                base_world,
                visible,
                entity: Arc::clone(&entity),
                shadow_mask,
                light_mask,
                model: Arc::clone(&model),
                is_floor,
                ev_val: ev_val.clone(),
                fade_target: fade_target.clone(),
                fade_ghost,
                has_wall,
                wall_local,
            },
        );
        (base_world, off, visible, entity, shadow_mask, light_mask, model, is_floor, ev_val, fade_target, fade_ghost, has_wall, wall_local)
    };
    for k in 0..3 {
        world[3][k] += off[k];
    }
    if preset {
        for k in 0..3 {
            world[3][k] += anchor[k];
        }
    }
    let prov_ptr = Arc::as_ptr(&p.placement) as usize;
    let rooms = match *last_prov {
        Some((ptr, pr, r)) if ptr == prov_ptr && pr == preset => r,
        _ => {
            let r = p.placement.value["sizeTiles"].as_array().filter(|s| preset && s.len() == 2).map(|s| {
                [s[0].as_i64().unwrap_or(8), s[1].as_i64().unwrap_or(8)].map(|t| ((t + 7) / 8).max(1))
            });
            *last_prov = Some((prov_ptr, preset, r));
            r
        }
    };
    let owner = match rooms {
        Some(rooms) => {
            let room = |k: usize, r: i64| (((world[3][k] - anchor[k] - off[k]) / 80.0).floor() as i64).clamp(0, r - 1) as f64 * 80.0;
            let (x, z) = (off[0] + room(0, rooms[0]), off[2] + room(2, rooms[1]));
            [py_floordiv(x, 160.0) as i64 * 16, py_floordiv(z, 160.0) as i64 * 16]
        }
        None => offset_owner(&p.offset)?,
    };
    let fade_val = if let Some(target) = fade_target {
        Some((target, fade_ghost, has_wall))
    } else if has_wall && wall2_on() {
        // fade: every standalone `WallTransparencyComponent` follows the classic Wall2 occlusion of its tile.
        Some((empty_arc_str(), fade_ghost, true))
    } else if has_wall && !(wall_no_floor_on() && is_floor) {
        // Multi-building box matching; `floorModel` ground props without their own target stay opaque.
        let target = wall_target(preset_targets, Arc::as_ptr(&p.placement) as usize, world[3][0], world[3][2]);
        Some((target, fade_ghost, true))
    } else {
        None
    };
    let link = wall_link_of(wall_local, preset, &p.placement.value);
    Ok(BuiltPlacement {
        place: Place { model, visible, world, entity, shadow_mask, light_mask },
        owner,
        is_floor,
        data_event: ev_val,
        fade: fade_val,
        wall_link: link,
    })
}

fn build_all_placements(
    assemblies: &[&AssembledPiece],
    anchor: [f64; 3],
    parallel: bool,
) -> Result<BuiltPlacements> {
    build_all_placements_with(assemblies, anchor, parallel, scene_row_cache_on())
}

fn build_all_placements_with(
    assemblies: &[&AssembledPiece],
    anchor: [f64; 3],
    parallel: bool,
    row_cache: bool,
) -> Result<BuiltPlacements> {
    const PAR_MIN: usize = 2_048;
    let total_placements: usize = assemblies.iter().map(|d| d.placements.len()).sum();
    let total_ground: usize = assemblies.iter().map(|d| d.room_ground.len()).sum();
    let mut out = BuiltPlacements { places: Vec::with_capacity(total_placements + total_ground), ..Default::default() };
    let data_event_on = std::env::var("D2R_DATA_EVENT_VIS").map_or(true, |v| v.trim() != "0");
    let wall_transparency_on = std::env::var_os("D2R_WALL_TRANSPARENCY").map_or(true, |v| v != "0");
    // Map each preset instance (`Arc::as_ptr(placement)`)
    // that owns a VisualDataBoxDefinitionComponent (or FadeTargetComponent) targetId so its
    // WallTransparencyComponent front walls and front-wall props fade together with the roof when the focus
    // enters the building's interior box. Off: `D2R_WALL_TRANSPARENCY=0`.
    // Also every `VisualDataBoxDefinitionComponent` XZ AABB per preset placement so
    // multi-building presets (Lut Gholein `lutn`/`lutw`, Travincal `trav*`, Kurast `bridge`/`burbs*`/`slums*`,
    // Harrogath `townwest`) match each wall to its own building's box. Off: `D2R_WALL_BOX_MATCH=0`.
    let preset_targets_by_doc: Vec<PresetWall> = assemblies
        .iter()
        .map(|doc| {
            let mut walls = PresetWall::default();
            if wall_transparency_on {
                for e in &doc.entities {
                    if let Some(c) = e.row.component("VisualDataBoxDefinitionComponent")
                        && let Some(target) = target_id_str(c)
                    {
                        let tid: Arc<str> = Arc::from(target);
                        if wall_box_match_on()
                            && let Some(xz) = visual_box_xz(c, &e.row.chain, &e.offset, &anchor)
                        {
                            walls.boxes.entry(Arc::as_ptr(&e.placement) as usize).or_default().push((tid.clone(), xz));
                        }
                        walls.targets.entry(Arc::as_ptr(&e.placement) as usize).or_insert(tid);
                    }
                }
                if !wall_box_match_on() {
                    for p in &doc.placements {
                        if let Some(target) = p.row.components.iter()
                            .find(|c| c["type"] == "FadeTargetComponent")
                            .and_then(target_id_str)
                        {
                            walls.targets.entry(Arc::as_ptr(&p.placement) as usize).or_insert_with(|| Arc::from(target));
                        }
                    }
                }
            }
            walls
        })
        .collect();
    let mut run_owner: Option<[i64; 2]> = None;
    let mut run_start: usize = 0;
    let mut push_built = |built: BuiltPlacement| {
        let index = out.places.len();
        let owner = out.push(built);
        if row_cache {
            if run_owner != Some(owner) {
                if let Some(prev) = run_owner {
                    out.owners.entry(prev).or_default().extend(run_start..index);
                }
                run_owner = Some(owner);
                run_start = index;
            }
        } else {
            out.owners.entry(owner).or_default().push(index);
        }
    };
    // Placement order of a multi-piece scene = the joined region assembly's order:
    // the preset placements of every piece (piece order), then the others (clusters),
    // as in from_window_sources region-5 `assembly.json` (presets 0..4, then clusters 0..4).
    // A single document (the region itself or one piece) keeps its own order. The
    // order reaches the bank/foliage part order of windows that span a piece border.
    let preset_pass = [true, false];
    if parallel && total_placements >= PAR_MIN {
        let mut work: Vec<(usize, bool, &Placement)> = Vec::with_capacity(total_placements);
        for (pass, (doc_idx, doc)) in preset_pass.iter().flat_map(|pass| assemblies.iter().enumerate().map(move |d| (*pass, d))) {
            for p in &doc.placements {
                let preset = p.placement.is_preset();
                if preset == pass {
                    work.push((doc_idx, preset, p));
                }
            }
        }
        let workers = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .clamp(1, 8)
            .min((work.len() / 512).max(1));
        if workers >= 2 {
            let chunk_len = work.len().div_ceil(workers);
            let preset_targets_ref = &preset_targets_by_doc;
            let chunks: Vec<Result<Vec<BuiltPlacement>>> = std::thread::scope(|s| {
                let handles: Vec<_> = work
                    .chunks(chunk_len)
                    .map(|chunk| {
                        s.spawn(move || {
                            let mut out = Vec::with_capacity(chunk.len());
                            if row_cache {
                                let mut cache: PtrHashMap<usize, CachedModelRow> = PtrHashMap::default();
                                let mut last_prov: Option<(usize, bool, Option<[i64; 2]>)> = None;
                                for &(doc_idx, preset, p) in chunk {
                                    let pt = (preset && wall_transparency_on).then(|| &preset_targets_ref[doc_idx]);
                                    out.push(build_placement_cached(
                                        p,
                                        preset,
                                        anchor,
                                        pt,
                                        wall_transparency_on,
                                        data_event_on,
                                        &mut cache,
                                        &mut last_prov,
                                    )?);
                                }
                            } else {
                                for &(doc_idx, preset, p) in chunk {
                                    let pt = (preset && wall_transparency_on).then(|| &preset_targets_ref[doc_idx]);
                                    out.push(build_placement(p, preset, anchor, pt, wall_transparency_on, data_event_on)?);
                                }
                            }
                            Ok(out)
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().expect("scene placement worker panicked")).collect()
            });
            for chunk in chunks {
                for built in chunk? {
                    push_built(built);
                }
            }
            drop(push_built);
            if let Some(prev) = run_owner {
                out.owners.entry(prev).or_default().extend(run_start..out.places.len());
            }
            return Ok(out);
        }
    }
    let mut cache: PtrHashMap<usize, CachedModelRow> = PtrHashMap::default();
    let mut last_prov: Option<(usize, bool, Option<[i64; 2]>)> = None;
    for (pass, (doc_idx, doc)) in preset_pass.iter().flat_map(|pass| assemblies.iter().enumerate().map(move |d| (*pass, d))) {
        let pt = (pass && wall_transparency_on).then(|| &preset_targets_by_doc[doc_idx]);
        for p in &doc.placements {
            let preset = p.placement.is_preset();
            if preset != pass {
                continue;
            }
            let built = if row_cache {
                build_placement_cached(p, preset, anchor, pt, wall_transparency_on, data_event_on, &mut cache, &mut last_prov)?
            } else {
                build_placement(p, preset, anchor, pt, wall_transparency_on, data_event_on)?
            };
            push_built(built);
        }
    }
    drop(push_built);
    if let Some(prev) = run_owner {
        out.owners.entry(prev).or_default().extend(run_start..out.places.len());
    }
    Ok(out)
}

impl WindowScene {
    /// Scene order over JSON assembly manifests (region-5 `assembly.json`, legacy
    /// manifests): [`Self::from_pieces`] of their consumer views.
    pub fn new(catalog: Arc<SourceCatalog>, assemblies: &[&Value]) -> Result<Self> {
        let pieces = assemblies
            .iter()
            .map(|a| AssembledPiece::from_json(a).map_err(super::WindowError))
            .collect::<Result<Vec<_>>>()?;
        Self::from_pieces(catalog, &pieces.iter().collect::<Vec<_>>())
    }

    /// Scene order: all `placements` of every piece, then all `roomGround`. Eager terrain
    /// ([`TerrainMode::Eager`]: every model imported, a missing one fails the build).
    pub fn from_pieces(catalog: Arc<SourceCatalog>, assemblies: &[&AssembledPiece]) -> Result<Self> {
        Self::from_pieces_with(catalog, assemblies, TerrainMode::Eager)
    }

    /// [`Self::from_pieces`] with lazy terrain ([`TerrainMode::Lazy`]),
    /// unless `D2R_SCENE_EAGER=1` (comparison runs). A caller checks each window with
    /// [`Self::try_terrain`] before it builds the window's packets.
    pub fn from_pieces_lazy(catalog: Arc<SourceCatalog>, assemblies: &[&AssembledPiece]) -> Result<Self> {
        let eager = std::env::var("D2R_SCENE_EAGER").is_ok_and(|v| v == "1");
        Self::from_pieces_with(catalog, assemblies, if eager { TerrainMode::Eager } else { TerrainMode::Lazy })
    }

    fn from_pieces_with(catalog: Arc<SourceCatalog>, assemblies: &[&AssembledPiece], mode: TerrainMode) -> Result<Self> {
        let started = std::time::Instant::now();
        let BuiltPlacements {
            mut places,
            mut owners,
            fade,
            floor_model,
            data_event,
            wall_link,
        } = build_all_placements(assemblies, catalog.anchor, scene_placements_par_on())?;
        let mut push = |places: &mut Vec<Place>, place: Place, owner: [i64; 2]| {
            owners.entry(owner).or_default().push(places.len());
            places.push(place);
        };
        let ground_start = places.len();
        for doc in assemblies {
            for p in &doc.room_ground {
                let s = vec3(&p["scale"])?;
                let mut world = identity();
                for k in 0..3 {
                    world[k][k] = s[k];
                }
                world[3][..3].copy_from_slice(&vec3(&p["offsetWorld"])?);
                let model = p["model"].as_str().ok_or_else(|| super::WindowError("room model".into()))?;
                let owner = json_owner(&p["offsetWorld"])?;
                push(&mut places, Place { model: Arc::from(model), visible: u32::MAX, world, entity: empty_arc_str(), shadow_mask: None, light_mask: None }, owner);
            }
        }
        let terrain = SceneTerrain::new(mode, &places, &owners, ground_start);
        let scene = Self { catalog, places, owners, terrain, fade, floor_model, data_event, wall_link };
        match mode {
            TerrainMode::Eager => scene.make_all()?,
            TerrainMode::Lazy => eprintln!(
                "SCENE from_pieces lazy: {} placements ({} room ground), {} owner windows; terrain surfaces made per window (margin {} units); {:.1} ms",
                scene.places.len(),
                scene.places.len() - ground_start,
                scene.owners.len(),
                TERRAIN_MARGIN,
                started.elapsed().as_secs_f64() * 1e3
            ),
        }
        Ok(scene)
    }

    /// Eager build: import the distinct models in parallel (parts P6a: the import runs
    /// outside the catalogue lock; results and cache contents are the same as a sequential
    /// import), then make every placement's surfaces in placement order. The first error in
    /// placement order fails the build. One SCENE timed line (prep B12 row 1b).
    fn make_all(&self) -> Result<()> {
        let started = std::time::Instant::now();
        let mut seen = HashSet::new();
        let distinct: Vec<&str> = self.places.iter().map(|p| p.model.as_ref()).filter(|m| seen.insert(*m)).collect();
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8).min(distinct.len().max(1));
        let next = std::sync::atomic::AtomicUsize::new(0);
        let imported = std::sync::atomic::AtomicUsize::new(0);
        // Only a GameFiles-only source has a fixed installed source identity.
        let reuse_reader = self.catalog.import.as_ref().is_some_and(|imp|
            d2r_assets::gamefiles::active().is_some_and(|g| imp.roots.0.len() == 1 && imp.roots.0[0] == g.mirror()));
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(m) = distinct.get(i) else { break };
                    // Technique index first: models without a TerrainMaterial binding are not
                    // imported (errors surface in the placement-order loop below).
                    let mut indexed = None;
                    if self.catalog.terrain_lookup(m, reuse_reader.then_some(&mut indexed)).unwrap_or(true) {
                        imported.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if let Some(opened) = indexed {
                            let _ = self.catalog.imported_with_reader(m, Some(opened));
                        } else {
                            let _ = self.catalog.model_parts(m);
                        }
                    }
                });
            }
        });
        let imported = imported.into_inner();
        let prefetch_ms = started.elapsed().as_secs_f64() * 1e3;
        let (mut surface_models, mut from_ground, mut from_places, mut reach_far) = (HashSet::new(), 0usize, 0usize, 0usize);
        for pi in 0..self.places.len() {
            let list = self.surfaces_of(pi).as_ref().map_err(|e| super::WindowError(e.clone()))?;
            let b = window_bounds(self.terrain.owner_of[pi]);
            for s in list {
                reach_far += (reach_beyond(s, &b) > 160.0) as usize;
                if pi >= self.terrain.ground_start {
                    from_ground += 1;
                } else {
                    from_places += 1;
                }
                surface_models.insert(self.places[pi].model.as_ref());
            }
        }
        let st = self.terrain.state.lock().unwrap();
        eprintln!(
            "SCENE from_pieces: {} placements ({} room ground), {} distinct models, {} imported (technique index) for {} with TerrainMaterial parts; {} surfaces ({} room ground, {} other placements); max reach beyond the owner window {:.1} units ({} surfaces beyond one window); {:.1} ms (parallel index + model import {:.1} ms)",
            self.places.len(),
            self.places.len() - self.terrain.ground_start,
            distinct.len(),
            imported,
            surface_models.len(),
            st.surfaces,
            from_ground,
            from_places,
            st.reach,
            reach_far,
            started.elapsed().as_secs_f64() * 1e3,
            prefetch_ms
        );
        Ok(())
    }

    /// Surfaces of placement `pi`, made on first use (thread-safe, once per placement).
    fn surfaces_of(&self, pi: usize) -> &std::result::Result<Vec<Surface>, String> {
        self.terrain.cells[pi].get_or_init(|| {
            let made = place_surfaces(&self.catalog, &self.places[pi]).map_err(|e| e.to_string());
            if let Ok(list) = &made {
                let owner = self.terrain.owner_of[pi];
                let b = window_bounds(owner);
                let reach = list.iter().map(|s| reach_beyond(s, &b)).fold(0.0, f64::max);
                let mut st = self.terrain.state.lock().unwrap();
                st.made += 1;
                st.surfaces += list.len();
                st.reach = st.reach.max(reach);
                if self.terrain.mode == TerrainMode::Lazy && reach > TERRAIN_MARGIN {
                    let at = st.wide.partition_point(|&w| w < pi);
                    st.wide.insert(at, pi);
                    eprintln!(
                        "SCENE wide: placement {pi} ({}) reaches {reach:.1} units beyond its owner window {owner:?} (margin {TERRAIN_MARGIN}); added to every later window",
                        self.places[pi].model
                    );
                    let mut missed: Vec<[i32; 2]> = st
                        .served
                        .iter()
                        .filter(|(_, wb)| list.iter().any(|s| overlaps(s, wb)) && !near(owner, wb))
                        .map(|(k, _)| *k)
                        .collect();
                    missed.sort();
                    if !missed.is_empty() {
                        eprintln!(
                            "SCENE UNRESOLVED: windows {missed:?} were built without the terrain of placement {pi} ({}) beyond the margin",
                            self.places[pi].model
                        );
                    }
                }
            }
            made
        })
    }

    /// Placements whose surfaces may reach window bounds `b`, ascending (= scene order).
    /// Eager: every placement. Lazy: those owned by windows within the margin, plus the
    /// wide ones; `key` is recorded as served under the same lock.
    fn candidates(&self, key: [i32; 2], b: &[f64; 4]) -> Vec<usize> {
        if self.terrain.mode == TerrainMode::Eager {
            return (0..self.places.len()).collect();
        }
        let mut st = self.terrain.state.lock().unwrap();
        let mut out: Vec<usize> = self.owners.iter().filter(|(o, _)| near(**o, b)).flat_map(|(_, l)| l.iter().copied()).collect();
        out.extend(st.wide.iter().copied());
        out.sort_unstable();
        out.dedup();
        st.served.insert(key, *b);
        out
    }

    /// Lazy scene: make the surfaces of the candidates not made yet in parallel (up to `max_workers`
    /// threads; the placements' models import outside the catalogue lock as in the eager
    /// build). The window then reads them in scene order, so the result does not depend on
    /// the order in which they were made.
    fn make_candidates(&self, list: &[usize]) {
        self.make_candidates_with(list, 8, false);
    }

    fn make_candidates_with(&self, list: &[usize], max_workers: usize, finish_single: bool) {
        // First one placement per distinct model (each model imported once), then the rest
        // (catalogue hits).
        let todo: Vec<usize> = list.iter().copied().filter(|&pi| self.terrain.cells[pi].get().is_none()).collect();
        if todo.is_empty() {
            return;
        }
        let mut seen = HashSet::new();
        let (first, rest): (Vec<usize>, Vec<usize>) = todo.into_iter().partition(|&pi| seen.insert(self.places[pi].model.as_ref()));
        for phase in [first, rest] {
            let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, max_workers.max(1)).min(phase.len());
            if workers < 2 {
                if finish_single {
                    for pi in phase {
                        let _ = self.surfaces_of(pi);
                    }
                }
                continue;
            }
            let next = std::sync::atomic::AtomicUsize::new(0);
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    scope.spawn(|| loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(&pi) = phase.get(i) else { break };
                        let _ = self.surfaces_of(pi);
                    });
                }
            });
        }
    }

    /// loadperf Report 86: return the two uncached terrain prewarm phases (`[first_per_model, rest]`)
    /// so `window_producer` can dispatch them on the shared bounded `WarmPool` instead of spawning
    /// per-window thread scopes.
    pub(in crate::generation) fn prewarm_terrain_phases(&self, key: [i32; 2]) -> Option<[Vec<usize>; 2]> {
        if self.terrain.mode != TerrainMode::Lazy || !terrain_warm_beside_on() {
            return None;
        }
        let b = window_bounds([key[0] as i64, key[1] as i64]);
        let mut candidates: Vec<usize> = self.owners.iter().filter(|(o, _)| near(**o, &b)).flat_map(|(_, l)| l.iter().copied()).collect();
        {
            let st = self.terrain.state.lock().unwrap();
            candidates.extend(st.wide.iter().copied());
        }
        candidates.sort_unstable();
        candidates.dedup();
        let todo: Vec<usize> = candidates.into_iter().filter(|&pi| self.terrain.cells[pi].get().is_none()).collect();
        if todo.is_empty() {
            return None;
        }
        let mut seen = HashSet::new();
        let (first, rest): (Vec<usize>, Vec<usize>) = todo.into_iter().partition(|&pi| seen.insert(self.places[pi].model.as_ref()));
        Some([first, rest])
    }

    pub(in crate::generation) fn warm_terrain_surface(&self, pi: usize) {
        let _ = self.surfaces_of(pi);
    }

    /// Pre-warm lazy terrain surfaces for window `key` on the `sources` thread beside
    /// `serialize + compute`, without recording `key` in `st.served` (deferred to `try_terrain`).
    /// Caps worker count to 4 to avoid oversubscription across concurrent window builders.
    pub(in crate::generation) fn prewarm_terrain(&self, key: [i32; 2]) {
        if self.terrain.mode != TerrainMode::Lazy || !terrain_warm_beside_on() {
            return;
        }
        let b = window_bounds([key[0] as i64, key[1] as i64]);
        let mut candidates: Vec<usize> = self.owners.iter().filter(|(o, _)| near(**o, &b)).flat_map(|(_, l)| l.iter().copied()).collect();
        {
            let st = self.terrain.state.lock().unwrap();
            candidates.extend(st.wide.iter().copied());
        }
        candidates.sort_unstable();
        candidates.dedup();
        self.make_candidates_with(&candidates, 4, true);
    }

    /// Terrain counters `(placements made, surfaces, max reach units,
    /// wide placements, windows served)`.
    pub fn terrain_counts(&self) -> (usize, usize, f64, usize, usize) {
        let st = self.terrain.state.lock().unwrap();
        (st.made, st.surfaces, st.reach, st.wide.len(), st.served.len())
    }

    /// Placements owned by window `key` (tiles), in scene order.
    pub fn owned(&self, key: [i32; 2]) -> impl Iterator<Item = &Place> {
        self.owners
            .get(&[key[0] as i64, key[1] as i64])
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .map(|&i| &self.places[i])
    }

    /// `clipped_terrain` over window bounds `[x*10, (x+16)*10] x [z*10, (z+16)*10]`.
    ///
    /// Lazy scene: a placement whose model cannot be made is skipped with a
    /// `SCENE UNRESOLVED` line; callers that build packets check the window with
    /// [`Self::try_terrain`] first, so that no window is built without its terrain.
    pub fn terrain(&self, key: [i32; 2]) -> WindowTerrain {
        let b = window_bounds([key[0] as i64, key[1] as i64]);
        let mut out = WindowTerrain::default();
        let candidates = self.candidates(key, &b);
        self.make_candidates(&candidates);
        for pi in candidates {
            match self.surfaces_of(pi) {
                Ok(list) => list.iter().filter(|s| overlaps(s, &b)).for_each(|s| clip_into(&mut out, s, &b)),
                Err(e) => eprintln!("SCENE UNRESOLVED: window {key:?} terrain without placement {pi}: {e}"),
            }
        }
        out
    }

    /// [`Self::terrain`] that fails on the first placement (scene order)
    /// whose surfaces cannot be made (missing source model, material inventory, mesh).
    pub fn try_terrain(&self, key: [i32; 2]) -> Result<WindowTerrain> {
        let b = window_bounds([key[0] as i64, key[1] as i64]);
        let mut out = WindowTerrain::default();
        let candidates = self.candidates(key, &b);
        self.make_candidates(&candidates);
        for pi in candidates {
            let list = self.surfaces_of(pi).as_ref().map_err(|e| super::WindowError(e.clone()))?;
            list.iter().filter(|s| overlaps(s, &b)).for_each(|s| clip_into(&mut out, s, &b));
        }
        Ok(out)
    }

    /// Resolve every source the window data stage reads for window `key` without
    /// building packets: the owned placements' model parts (importing models outside
    /// the catalog folders), material records, raw vertices and the existence of
    /// every material-map texture. `Err` names the first unresolved source.
    pub fn check_window_sources(&self, key: [i32; 2]) -> Result<SourceCheck> {
        let mut c = SourceCheck::default();
        let mut models = HashSet::new();
        let mut textures = HashSet::new();
        for place in self.owned(key) {
            c.placements += 1;
            if !models.insert(place.model.as_ref()) {
                continue;
            }
            if !self.catalog.parts.contains_key(place.model.as_ref()) {
                c.imported += 1;
            }
            let parts = self
                .catalog
                .model_parts(&place.model)
                .map_err(|e| super::WindowError(format!("source model {}: {e}", place.model)))?
                .ok_or_else(|| super::WindowError(format!("missing source model {}", place.model)))?;
            let Some(rec) = self.catalog.record(&place.model) else { continue };
            self.catalog
                .raw_model(&rec)
                .map_err(|e| super::WindowError(format!("raw vertices {}: {e}", place.model)))?;
            for part in parts.iter() {
                c.parts += 1;
                for path in part.maps.as_object().into_iter().flat_map(|m| m.values()).filter_map(Value::as_str) {
                    let key = path.to_lowercase();
                    if textures.insert(key.clone()) && !self.catalog.texture_roots.iter().any(|r| r.join(&key).is_file()) {
                        return err(format!("texture source missing: {key} (model {})", place.model));
                    }
                }
            }
        }
        c.models = models.len();
        c.textures = textures.len();
        Ok(c)
    }

    pub fn placements(&self) -> usize {
        self.places.len()
    }
    /// Windows (tiles) that own at least one placement, sorted.
    pub fn owner_windows(&self) -> Vec<[i64; 2]> {
        let mut v: Vec<[i64; 2]> = self.owners.keys().copied().collect();
        v.sort();
        v
    }
    /// Terrain surfaces of the whole scene (a lazy scene makes every placement's surfaces).
    pub fn terrain_surfaces(&self) -> usize {
        (0..self.places.len()).filter_map(|pi| self.surfaces_of(pi).as_ref().ok()).map(Vec::len).sum()
    }
}

fn surface(part: &Part, world: &Mat, normal: &[[f64; 3]; 3]) -> Result<Surface> {
    let pp: Vec<f64> = part.words(part.positions).map(|w| f32::from_bits(w) as f64).collect();
    let nn: Vec<f64> = part.words(part.normals).map(|w| f32::from_bits(w) as f64).collect();
    let mut indices: Vec<u32> = part.words(part.indices).collect();
    if pp.len() % 3 != 0 || pp.len() != nn.len() || indices.len() % 3 != 0 || pp.len() < 6 {
        return err("terrain mesh counts");
    }
    if indices.iter().any(|i| *i as usize >= pp.len() / 3) {
        return err("terrain index range");
    }
    let w3 = m3(world);
    // A small terrain group can share the shoreline model's entire vertex buffer.
    // Retain only vertices referenced by this group's triangles in the per-placement surface.
    let mut remap = vec![u32::MAX; pp.len() / 3];
    let mut vertices = Vec::with_capacity(indices.len().min(remap.len()));
    let mut min = [f64::INFINITY; 2];
    let mut max = [f64::NEG_INFINITY; 2];
    let fix_zero_normals = std::env::var_os("D2R_TERRAIN_ZERO_NORMAL").is_none_or(|v| v != "0");
    let mut bad_normals = Vec::new();
    for index in &mut indices {
        let original = *index as usize;
        if remap[original] != u32::MAX {
            *index = remap[original];
            continue;
        }
        let offset = original * 3;
        let p = &pp[offset..offset + 3];
        let n = &nn[offset..offset + 3];
        let mut q = [0.0; 7];
        for j in 0..3 {
            q[j] = (0.0 + super::numerics::gemm_dot(3, |k| p[k], |k| w3[k][j])) + world[3][j];
            q[j + 4] = 0.0 + super::numerics::gemm_dot(3, |k| n[k], |k| normal[k][j]);
        }
        let length = ((q[4] * q[4] + q[5] * q[5]) + q[6] * q[6]).sqrt();
        if fix_zero_normals && (!length.is_finite() || length <= 1e-12) {
            // Act V Shenk black diagonal terrain triangles:
            // source GR2 terrain meshes like `stripseigebar/terrain_lod0.model` contain vertices with
            // zero-length normals `(0, 0, 0)` from degenerate adjacent Maya slivers; dividing `0 / 0`
            // wrote `NaN` normals into the GPU terrain VB, turning entire triangles pure `#000000` black.
            // Defer to incident geometric face normals (fallback `+Y`) below. Off: `D2R_TERRAIN_ZERO_NORMAL=0`.
            q[4] = 0.0;
            q[5] = 0.0;
            q[6] = 0.0;
            bad_normals.push(vertices.len());
        } else {
            for j in 4..7 {
                q[j] /= length;
            }
        }
        for (k, j) in [0usize, 2].into_iter().enumerate() {
            let v = q[j] - 1.224745 * q[1];
            min[k] = min[k].min(v);
            max[k] = max[k].max(v);
        }
        *index = vertices.len() as u32;
        remap[original] = *index;
        vertices.push(q);
    }
    if !bad_normals.is_empty() {
        let mut is_bad = vec![false; vertices.len()];
        for &vi in &bad_normals {
            is_bad[vi] = true;
        }
        let mut accum = vec![[0.0f64; 3]; vertices.len()];
        for tri in indices.chunks_exact(3) {
            let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            if !(is_bad[i0] || is_bad[i1] || is_bad[i2]) {
                continue;
            }
            let (a, b, c) = (vertices[i0], vertices[i1], vertices[i2]);
            let (e1x, e1y, e1z) = (b[0] - a[0], b[1] - a[1], b[2] - a[2]);
            let (e2x, e2y, e2z) = (c[0] - a[0], c[1] - a[1], c[2] - a[2]);
            let mut fnx = e1y * e2z - e1z * e2y;
            let mut fny = e1z * e2x - e1x * e2z;
            let mut fnz = e1x * e2y - e1y * e2x;
            let area2 = (fnx * fnx + fny * fny + fnz * fnz).sqrt();
            if area2.is_finite() && area2 > 1e-12 {
                // Terrain floor/slope triangles face upward (+Y).
                if fny < 0.0 {
                    fnx = -fnx;
                    fny = -fny;
                    fnz = -fnz;
                }
                for vi in [i0, i1, i2] {
                    if is_bad[vi] {
                        accum[vi][0] += fnx;
                        accum[vi][1] += fny;
                        accum[vi][2] += fnz;
                    }
                }
            }
        }
        for &vi in &bad_normals {
            let a = accum[vi];
            let len = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            if len.is_finite() && len > 1e-12 {
                vertices[vi][4] = a[0] / len;
                vertices[vi][5] = a[1] / len;
                vertices[vi][6] = a[2] / len;
            } else {
                vertices[vi][4] = 0.0;
                vertices[vi][5] = 1.0;
                vertices[vi][6] = 0.0;
            }
        }
    }
    Ok(Surface { vertices, indices, min, max })
}

#[cfg(test)]
mod gamefiles_parity {
    use super::*;

    #[test]
    #[ignore = "requires the installed Act IV models"]
    fn river_platform_terrain_groups() {
        let files = d2r_assets::gamefiles::require();
        let catalog = SourceCatalog::import_only(Path::new("."), [0.0; 3], ModelRoots(vec![files.mirror().to_path_buf()]));
        let cases: [(&str, &[usize]); 4] = [
            ("model/act4/lava/act4_lava_edge_straight/edge_small04_lod0", &[304]),
            ("model/act4/lava/act4_lava_edges_corners/edge_corner02_lod0", &[162]),
            ("preset/act4/lava/warpmesa/terrain_lod0", &[776]),
            ("model/act4/lava/act4_lava_river_flow/lava_warpmesa_lod0", &[]),
        ];
        for (asset, triangles) in cases {
            let place = Place {
                model: Arc::from(format!("data/hd/env/{asset}.model")), visible: 1, world: identity(),
                entity: empty_arc_str(), shadow_mask: None, light_mask: None,
            };
            let surfaces = place_surfaces(&catalog, &place).unwrap();
            let actual: Vec<_> = surfaces.iter().map(|s| s.indices.len() / 3).collect();
            assert_eq!(actual.as_slice(), triangles, "{asset}");
            for surface in surfaces {
                let referenced: std::collections::BTreeSet<_> = surface.indices.into_iter().collect();
                assert_eq!(surface.vertices.len(), referenced.len(), "{asset} retained unused vertices");
            }
        }
    }
    /// Folder catalogue entries vs the import of the same original file
    /// (`D2R_WINDOW_FIXTURE_ROOT` = repo; run with `--ignored --nocapture`).
    #[test]
    #[ignore = "reads the region-5 pipeline17 source folders outside git (D2R_WINDOW_FIXTURE_ROOT)"]
    fn folder_entries_vs_import() {
        let repo = std::env::var("D2R_WINDOW_FIXTURE_ROOT").expect("D2R_WINDOW_FIXTURE_ROOT");
        let repo = Path::new(&repo);
        let roots = ModelRoots::endless(repo);
        let folders = SourceCatalog::load(
            repo,
            &CatalogFolder::retained_region5(repo),
            &repo.join("artifacts/developer-update43/bank45/shore27/anchor-proof.json"),
            vec![repo.join("artifacts/blood-moor-map-worker/source"), repo.join("artifacts/blood-moor-endless151/pipeline17/region-5/source")],
        )
        .unwrap();
        let import = SourceCatalog::import_only(repo, [0.0; 3], roots);
        let mut models: Vec<&String> = folders.parts.keys().collect();
        models.sort();
        let (mut same, mut diff, mut extra) = (0, 0, 0);
        for m in models {
            let a = folders.parts(m);
            let all = import.parts(m);
            // The folder loader keeps the first part per (source, name): compare against the
            // import with the same rule, and count the extra topology groups separately.
            let mut names = std::collections::HashSet::new();
            let b: Vec<Arc<Part>> = all.iter().filter(|p| names.insert(p.name.clone())).cloned().collect();
            if b.len() != all.len() {
                extra += 1;
            }
            let ra = folders.record(m);
            let rb = import.record(m);
            let mut why = Vec::new();
            if a.len() != b.len() {
                let n = |v: &[Arc<Part>]| v.iter().map(|p| format!("{}#{}", p.name, p.indices.count)).collect::<Vec<_>>().join(",");
                why.push(format!("parts {} vs {}: [{}] vs [{}]", a.len(), b.len(), n(&a), n(&b)));
            } else {
                for (x, y) in a.iter().zip(b.iter()) {
                    let fb = |p: &Part, f: Field| p.mesh[f.offset..f.offset + f.count * 4].to_vec();
                    if x.name != y.name || x.render_layer != y.render_layer {
                        why.push(format!("part name/layer {}:{} vs {}:{}", x.name, x.render_layer, y.name, y.render_layer));
                    }
                    if fb(x, x.positions) != fb(y, y.positions) || fb(x, x.normals) != fb(y, y.normals) || fb(x, x.indices) != fb(y, y.indices) {
                        why.push(format!("part {} mesh", x.name));
                    }
                    if x.maps != y.maps {
                        why.push(format!("part {} maps {} vs {}", x.name, x.maps, y.maps));
                    }
                }
            }
            match (ra, rb) {
                (Some(ra), Some(rb)) => {
                    if ra.materials != rb.materials {
                        why.push(format!("techniques {:?} vs {:?}", ra.materials, rb.materials));
                    }
                    match (folders.raw_model(&ra), import.raw_model(&rb)) {
                        (Ok(x), Ok(y)) => {
                            let k = |v: &Vec<RawMesh>| v.iter().map(|r| (r.name.clone(), r.vertices.as_ref().map(|v| (v.count, v.stride, v.bytes.clone())))).collect::<Vec<_>>();
                            if k(&x) != k(&y) {
                                why.push("raw vertices".into());
                            }
                        }
                        (x, y) => why.push(format!("raw {:?} vs {:?}", x.is_ok(), y.is_ok())),
                    }
                }
                (x, y) => why.push(format!("record {} vs {}", x.is_some(), y.is_some())),
            }
            if why.is_empty() {
                same += 1;
            } else {
                diff += 1;
                if diff <= 40 {
                    eprintln!("DIFF {m}: {}", why.join("; ").chars().take(400).collect::<String>());
                }
            }
        }
        eprintln!("folder models: same {same} diff {diff}; models with extra topology groups dropped by the folder rule {extra}");
    }
}

/// srccache release test.
#[cfg(test)]
#[path = "srccache_tests.rs"]
mod srccache_tests;

#[cfg(test)]
mod texture_quality_tests {
    use super::TextureFile;
    use d2r_assets::texture::TextureQuality;

    #[test]
    fn alpha_gate_matches_the_original_palette_for_mixed_bc3_selectors() {
        for a in [0u8, 17, 254, 255] {
            for b in [0u8, 53, 254, 255] {
                let mut alpha = [0f64; 8];
                alpha[0] = f64::from(a);
                alpha[1] = f64::from(b);
                if a > b {
                    for i in 1..7 { alpha[i+1] = ((7-i) as f64 * f64::from(a) + i as f64 * f64::from(b)) / 7.; }
                } else {
                    for i in 1..5 { alpha[i+1] = ((5-i) as f64 * f64::from(a) + i as f64 * f64::from(b)) / 5.; }
                    alpha[7] = 255.;
                }
                for first in 0..8 {
                    for second in 0..8 {
                        let bits = (0..16).fold(0u64, |bits, i| bits | ((if i%2==0 {first} else {second}) as u64) << (3*i));
                        let mut block = [0u8; 16];
                        block[..2].copy_from_slice(&[a,b]);
                        block[2..8].copy_from_slice(&bits.to_le_bytes()[..6]);
                        assert_eq!(super::super::packet::bc3_alpha_opaque(&block), alpha[first]==255. && alpha[second]==255.);
                    }
                }
            }
        }
    }

    #[test]
    fn lower_tier_releases_skipped_and_padded_source_bytes() {
        // Out-of-order offsets with gaps, and a non-opaque original top mip.
        let mut bytes = vec![0u8; 16384];
        bytes[1000..1064].fill(0xa1);
        bytes[150..166].fill(0xb2);
        for offset in [1000, 1016, 1032, 1048, 150] { bytes[offset] = 255; }
        let original = || TextureFile { bytes: bytes.clone(), tag: 61, width: 32, height: 32,
            levels: vec![(1400,1024),(3000,256),(1000,64),(150,16)], omitted_bc3_opaque: true, bc3_opaque: std::sync::OnceLock::new() };
        let path = "data/hd/env/a.texture";
        let selected = original().select_quality(path, TextureQuality::Medium, true).unwrap();
        assert_eq!((selected.width, selected.height, selected.levels.as_slice()), (8,8,[(0,64),(64,16)].as_slice()));
        assert_eq!(selected.bytes.capacity(), 80);
        assert_eq!(selected.level(0), &bytes[1000..1064]);
        assert_eq!(selected.level(1), &bytes[150..166]);
        assert!(!selected.omitted_bc3_opaque);
        let full = original().select_quality(path, TextureQuality::VeryHigh, true).unwrap();
        assert_eq!(full.bytes, bytes);
        let uncached = original().select_quality(path, TextureQuality::Medium, false).unwrap();
        assert_eq!(uncached.bytes, bytes); // legacy source-content identity
        assert_eq!(uncached.level(0), selected.level(0));
    }

    #[test]
    fn texture_bc3_opaque_cache_matches_scan() {
        // Opaque BC3 block: alpha0=255, alpha1=255, 6 selector bytes=0, 8 colour bytes=0 -> 16 bytes.
        let mut opaque_bytes = vec![0u8; 32];
        opaque_bytes[0] = 255; opaque_bytes[1] = 255;
        opaque_bytes[16] = 255; opaque_bytes[17] = 255;
        let tex_opaque = TextureFile { bytes: opaque_bytes.clone(), tag: 61, width: 4, height: 4, levels: vec![(0, 16), (16, 16)], omitted_bc3_opaque: true, bc3_opaque: std::sync::OnceLock::new() };
        assert!(tex_opaque.bc3_opaque());
        assert!(tex_opaque.bc3_opaque(), "memoised second call matches");

        // Omitted top mip already non-opaque -> false even when retained mips are opaque.
        let tex_omitted = TextureFile { bytes: opaque_bytes.clone(), tag: 61, width: 4, height: 4, levels: vec![(0, 16), (16, 16)], omitted_bc3_opaque: false, bc3_opaque: std::sync::OnceLock::new() };
        assert!(!tex_omitted.bc3_opaque());

        // Non-opaque retained mip (alpha0=128, alpha1=128) -> false.
        let mut partial_bytes = opaque_bytes;
        partial_bytes[16] = 128; partial_bytes[17] = 128;
        let tex_partial = TextureFile { bytes: partial_bytes, tag: 61, width: 4, height: 4, levels: vec![(0, 16), (16, 16)], omitted_bc3_opaque: true, bc3_opaque: std::sync::OnceLock::new() };
        assert!(!tex_partial.bc3_opaque());
        assert!(!tex_partial.bc3_opaque());
    }

    #[test]
    fn terrain_zero_normal_sanitized_to_geometric_face_normal() {
        let files = d2r_assets::gamefiles::require();
        // Ensure `stripseigebar/terrain_lod0.model` is materialized into the gamefiles mirror.
        files.read("data/hd/env/preset/expansion/siege/stripseigebar/terrain_lod0.model").expect("the installed stripseigebar terrain");
        let catalog = super::SourceCatalog::import_only(
            std::path::Path::new("."),
            [0.0; 3],
            super::ModelRoots(vec![files.mirror().to_path_buf()]),
        );
        let place = super::Place {
            model: "data/hd/env/preset/expansion/siege/stripseigebar/terrain_lod0.model".into(),
            visible: 1,
            world: super::identity(),
            entity: super::empty_arc_str(),
            shadow_mask: None,
            light_mask: None,
        };
        let surfaces = super::place_surfaces(&catalog, &place).unwrap();
        assert!(!surfaces.is_empty(), "stripseigebar terrain_lod0 must produce terrain surfaces");
        let total_verts: usize = surfaces.iter().map(|s| s.vertices.len()).sum();
        assert!(total_verts > 0);
        for s in &surfaces {
            for (vi, q) in s.vertices.iter().enumerate() {
                assert!(q[4].is_finite() && q[5].is_finite() && q[6].is_finite(), "vertex {vi} normal must not be NaN: {q:?}");
                let len = (q[4] * q[4] + q[5] * q[5] + q[6] * q[6]).sqrt();
                assert!((len - 1.0).abs() < 1e-4, "vertex {vi} normal must be unit length (got {len}): {q:?}");
            }
        }
    }

    #[test]
    fn multi_building_wall_target_matching_and_numeric_tid() {
        use std::sync::Arc;
        // Numeric and string targetId both parse cleanly (matching environment.rs).
        assert_eq!(super::target_id_str(&serde_json::json!({"targetId": "1442079453"})).as_deref(), Some("1442079453"));
        assert_eq!(super::target_id_str(&serde_json::json!({"targetId": 1442079453u64})).as_deref(), Some("1442079453"));
        assert_eq!(super::target_id_str(&serde_json::json!({"targetId": ""})), None);

        // Act II Lut Gholein (`lutn.json`): Tavern (891859145) vs Palace (1442079453).
        let lutn_boxes = vec![
            (Arc::from("891859145"), [241.15, 312.76, 33.99, 99.35]),
            (Arc::from("1442079453"), [105.64, 150.07, 280.46, 331.13]),
        ];
        // Palace front walls (`wall01_41` at 130.7, 281.0; `door04` at 151.0, 331.0) must match Palace, NEVER Tavern!
        assert_eq!(super::match_wall_box_target(&lutn_boxes, 130.67, 280.99).as_deref(), Some("1442079453"));
        assert_eq!(super::match_wall_box_target(&lutn_boxes, 151.0, 331.0).as_deref(), Some("1442079453"));
        // Distant outdoor town wall far from both boxes stays standalone (None -> "").
        assert_eq!(super::match_wall_box_target(&lutn_boxes, 20.0, 20.0), None);

        // Act III Travincal (`travs.json`): West Temple (890915170) vs East Temple (1934680969).
        let trav_boxes = vec![
            (Arc::from("890915170"), [9.80, 103.14, 161.90, 222.96]),
            (Arc::from("1934680969"), [203.49, 304.17, 153.45, 223.98]),
        ];
        assert_eq!(super::match_wall_box_target(&trav_boxes, 291.5, 221.5).as_deref(), Some("1934680969"));
        assert_eq!(super::match_wall_box_target(&trav_boxes, 62.5, 202.5).as_deref(), Some("890915170"));

        // Act I `cott1a.json`: cottage front wall 1.3 HD outside visual box edge still binds to cottage box.
        let cott_boxes = vec![(Arc::from("1368167522"), [31.56, 61.33, 31.62, 60.88])];
        assert_eq!(super::match_wall_box_target(&cott_boxes, 62.0, 62.0).as_deref(), Some("1368167522"));

        // Act V Harrogath (`townwest.json`): Malah's house banner matches; spike chain 103 HD away does NOT.
        let harro_boxes = vec![(Arc::from("124612289"), [120.93, 190.53, 17.49, 70.74])];
        assert_eq!(super::match_wall_box_target(&harro_boxes, 168.02, 31.45).as_deref(), Some("124612289"));
        assert_eq!(super::match_wall_box_target(&harro_boxes, 294.00, 64.00), None);
    }
}

#[cfg(test)]
mod scene_placements_par_tests {
    use super::*;
    use serde_json::json;

    /// Isolate the placement transform and merge from file reads, assembly and GPU work.
    /// Reuse the same preset rows, chunk boundaries and owner insertion for both layouts.
    #[test]
    #[ignore = "CPU placement comparison with installed game data (D2R_GAME_FILES)"]
    fn installed_placement_prepare_and_merge() {
        use crate::generation::{
            assembly::{AssemblyInputs, DefinitionReader, InstalledCatalog, PresetFiles, Roots, assemble_typed},
            seed_pairing::UserSeed, seed_world::{PlanOptions, SeedGenerator}, window_packets::PRESET_ANCHOR, world::ORIGIN_TILE,
        };
        use std::{mem::size_of, time::Instant};

        // Independent pre-keyed reference. Each optional index entry carries its own key.
        type Key = (String, [u64; 16]);
        type Keyed = (
            Place, [i64; 2], Option<Key>, Option<(Key, (i64, Option<Arc<str>>, bool))>,
            Option<(Key, (Arc<str>, Option<bool>, bool))>, Option<(Key, [i64; 2])>,
        );
        fn keyed(b: BuiltPlacement) -> Keyed {
            if !b.is_floor && b.data_event.is_none() && b.fade.is_none() {
                return (b.place, b.owner, None, None, None, None);
            }
            let k = fade_key(&b.place.entity, &b.place.world);
            (b.place, b.owner, b.is_floor.then(|| k.clone()), b.data_event.map(|v| (k.clone(), v)),
                b.fade.map(|v| (k.clone(), v)), b.wall_link.map(|v| (k, v)))
        }
        fn insert(out: &mut BuiltPlacements, (place, owner, floor, event, fade, link): Keyed) -> [i64; 2] {
            if let Some(k) = floor { out.floor_model.insert(k); }
            if let Some((k, v)) = event { out.data_event.insert(k, v); }
            if let Some((k, v)) = fade { out.fade.insert(k, v); }
            if let Some((k, v)) = link { out.wall_link.insert(k, v); }
            out.places.push(place);
            owner
        }
        fn run<T: Send>(
            rows: &[Placement], expected: &BuiltPlacements, label: &str,
            pack: impl Fn(BuiltPlacement) -> T + Sync, push: impl Fn(&mut BuiltPlacements, T) -> [i64; 2],
        ) {
            let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
            let mut out = BuiltPlacements { places: Vec::with_capacity(rows.len()), ..Default::default() };
            let start = Instant::now();
            let chunks: Vec<Vec<T>> = std::thread::scope(|s| {
                let pack = &pack;
                let jobs: Vec<_> = rows.chunks(rows.len().div_ceil(workers)).map(|chunk| {
                    s.spawn(move || {
                        let (mut cache, mut last) = (PtrHashMap::default(), None);
                        chunk.iter().map(|p| {
                            pack(build_placement_cached(p, true, PRESET_ANCHOR, None, true, true, &mut cache, &mut last).unwrap())
                        }).collect::<Vec<_>>()
                    })
                }).collect();
                jobs.into_iter().map(|h| h.join().unwrap()).collect()
            });
            let ready = Instant::now();
            for (i, row) in chunks.into_iter().flatten().enumerate() {
                let owner = push(&mut out, row);
                out.owners.entry(owner).or_default().push(i);
            }
            let merged = Instant::now();
            assert_eq!(out.owners, expected.owners);
            assert_eq!(out.floor_model, expected.floor_model);
            assert_eq!(out.data_event, expected.data_event);
            assert_eq!(out.fade, expected.fade);
            assert_eq!(out.wall_link, expected.wall_link);
            assert_eq!(out.places.len(), expected.places.len());
            for (a, b) in out.places.iter().zip(&expected.places) {
                let facts = |p: &Place| (p.visible, p.shadow_mask, p.light_mask, p.world.map(|r| r.map(f64::to_bits)));
                assert_eq!((&a.entity, &a.model, facts(a)), (&b.entity, &b.model, facts(b)));
            }
            eprintln!("{label} workers={workers} rows={} scratch_bytes={} prepare_us={} merge_us={}",
                rows.len(), rows.len() * size_of::<T>(), (ready - start).as_micros(), (merged - ready).as_micros());
        }

        let files = d2r_assets::gamefiles::require();
        let mut generator = SeedGenerator::open(files.mirror()).unwrap();
        let plan = generator.level_plan(UserSeed::CommandLine(3), 0, 83, &PlanOptions::default()).unwrap().plan;
        let layout = serde_json::to_value(plan.to_layout(generator.tables()).unwrap()).unwrap();
        let inputs = AssemblyInputs {
            catalog: &InstalledCatalog::from_paths(files.paths().map(str::to_owned)),
            presets: &PresetFiles::from_lvlprest_txt(&String::from_utf8_lossy(&files.read("data/global/excel/lvlprest.txt").unwrap())).unwrap(),
        };
        let mut source = Roots::layout(files.mirror()).unwrap();
        let doc = assemble_typed(&layout, ORIGIN_TILE, &inputs, &mut DefinitionReader::new(&mut source)).unwrap();
        let serial = |p: &Placement| build_placement(p, true, PRESET_ANCHOR, None, true, true).unwrap();
        let presets: Vec<_> = doc.placements.into_iter().filter(|p| p.placement.is_preset()).collect();
        let (heavy, empty): (Vec<_>, Vec<_>) = presets.iter().cloned().partition(|p| {
            let b = serial(p);
            b.is_floor || b.fade.is_some() || b.data_event.is_some()
        });
        for (case, input) in [("mixed", presets), ("metadata", heavy), ("empty", empty)] {
            assert!(!input.is_empty(), "missing {case} preset rows");
            // Repeat smaller groups in order to exercise the parallel path with equal row counts.
            let rows: Vec<_> = input.iter().cycle().take(16_384).cloned().collect();
            let mut expected = BuiltPlacements::default();
            for (i, p) in rows.iter().enumerate() {
                let owner = insert(&mut expected, keyed(serial(p)));
                expected.owners.entry(owner).or_default().push(i);
            }
            eprintln!("Travincal {case} source_rows={} floor={} fade={} events={} links={} first pair warmup",
                input.len(), expected.floor_model.len(), expected.fade.len(), expected.data_event.len(), expected.wall_link.len());
            for round in 0..5 {
                let reference = || run(&rows, &expected, "keyed", keyed, insert);
                let compact = || run(&rows, &expected, "compact", std::convert::identity, BuiltPlacements::push);
                if round % 2 == 0 {
                    reference();
                    compact();
                } else {
                    compact();
                    reference();
                }
            }
        }
    }

    #[test]
    fn scene_placements_par_gate_and_terrain_warm_gate() {
        assert!(scene_placements_par_for(None));
        assert!(scene_placements_par_for(Some("1")));
        assert!(!scene_placements_par_for(Some("0")));
        assert!(!scene_placements_par_for(Some(" 0 ")));
        assert!(terrain_warm_beside_for(None));
        assert!(terrain_warm_beside_for(Some("1")));
        assert!(!terrain_warm_beside_for(Some("0")));
    }

    #[test]
    fn compact_placement_merge_uses_final_transform_and_last_matching_metadata() {
        use std::mem::size_of;

        // The entire scratch payload beyond Place fits in less than one extra world matrix.
        let scratch = size_of::<BuiltPlacement>();
        eprintln!("scene worker output: {scratch} bytes per placement, including {} bytes for Place", size_of::<Place>());
        assert!(scratch < size_of::<Place>() + size_of::<Mat>());

        let row = |target: &str, group: i64, x: i64| json!({
            "resolvedModel": "data/hd/env/model/door.model",
            "placement": {"kind": "preset", "originTiles": [10, 30]},
            "offsetWorld": [80, 0, 160],
            "model": {"visibleLayers": 1},
            "components": [
                {"type": "ModelDefinitionComponent", "floorModel": true, "ghostShadows": false},
                {"type": "ChangeVisibilityOnDataEventComponent", "popGroup": group, "visibleOnEvent": true},
                {"type": "FadeTargetComponent", "targetId": target},
                {"type": "WallTransparencyComponent", "wallTileLocalCoord": {"x": x, "y": 2}}
            ],
            "transformChain": [{"entity": "door", "transform": {
                "position": {"x": 1.5, "y": 2.0, "z": 4.0},
                "orientation": {"x": 0.0, "y": 0.0, "z": 0.0, "w": 1.0},
                "scale": {"x": 1.0, "y": 1.0, "z": 1.0}
            }}]
        });
        let mut plain = row("plain", 1, 0);
        plain["components"] = json!([]);
        plain["offsetWorld"] = json!([240, 0, 160]);
        let mut doc = AssembledPiece::from_json(&json!({
            "placements": [row("first", 3, 5), plain, row("last", 7, 9)], "roomGround": []
        })).unwrap();
        // Put the matching receipts in different worker chunks.
        let last = doc.placements.pop().unwrap();
        let filler = doc.placements[1].clone();
        doc.placements.resize(2047, filler);
        doc.placements.push(last);
        let walls = std::env::var_os("D2R_WALL_TRANSPARENCY").map_or(true, |v| v != "0");
        let events = std::env::var("D2R_DATA_EVENT_VIS").map_or(true, |v| v.trim() != "0");
        for (parallel, cached) in [(false, false), (true, false), (false, true), (true, true)] {
            let built = build_all_placements_with(&[&doc], [12.5, -3.25, 44.0], parallel, cached).unwrap();
            let key = fade_key("door", &built.places[0].world);
            assert_eq!(built.floor_model, HashSet::from([key.clone()]));
            assert_eq!(built.fade, HashMap::from([(key.clone(), (Arc::from("last"), Some(false), walls))]));
            assert_eq!(built.wall_link.get(&key).copied(), walls.then_some([19, 32]));
            assert_eq!(built.data_event.get(&key), events.then_some(&(7, None, true)));
        }
    }

    #[test]
    fn scene_placements_par_matches_serial_bit_for_bit() {
        let mut placements = Vec::with_capacity(2_600);
        for i in 0..2_600i64 {
            let is_preset = i % 3 != 0;
            let mut placement = json!({ "kind": if is_preset { "preset" } else { "cluster" } });
            if is_preset && i % 5 == 0 {
                placement["sizeTiles"] = json!([24, 16]);
            }
            let tx = ((i * 17) % 240) as f64;
            let tz = ((i * 29) % 160) as f64;
            let row = json!({
                "resolvedModel": format!("data/hd/env/model/m{}.model", i % 19),
                "offsetWorld": [(i % 7) * 80, 0, ((i / 7) % 5) * 80],
                "placement": placement,
                "model": {
                    "visibleLayers": ((i % 3) + 1) as u64,
                    "shadowMask": if i % 4 == 0 { Value::from((i % 8) as u64) } else { Value::Null }
                },
                "transformChain": [
                    {
                        "entity": format!("ent_{i}"),
                        "transform": {
                            "position": {"x": tx, "y": 1.5, "z": tz},
                            "orientation": {"x": 0.0, "y": 0.0, "z": 0.0, "w": 1.0},
                            "scale": {"x": 1.0, "y": 1.0, "z": 1.0}
                        }
                    }
                ]
            });
            placements.push(row);
        }
        let doc_a = AssembledPiece::from_json(&json!({ "placements": &placements[..1_300], "roomGround": [] })).unwrap();
        let doc_b = AssembledPiece::from_json(&json!({ "placements": &placements[1_300..], "roomGround": [] })).unwrap();
        let anchor = [12.5, -3.25, 44.0];
        let s = build_all_placements(&[&doc_a, &doc_b], anchor, false).unwrap();
        let p = build_all_placements(&[&doc_a, &doc_b], anchor, true).unwrap();
        let (sp, so) = (s.places, s.owners);
        let (pp, po) = (p.places, p.owners);
        assert_eq!(s.fade, p.fade, "fade map must match serial exactly");
        assert_eq!(s.floor_model, p.floor_model, "floor_model set must match serial exactly");
        assert_eq!(s.data_event, p.data_event, "data_event map must match serial exactly");
        assert_eq!(sp.len(), 2_600);
        assert_eq!(sp.len(), pp.len());
        assert_eq!(so, po, "owners map must match serial exactly");
        for (idx, (a, b)) in sp.iter().zip(pp.iter()).enumerate() {
            assert_eq!(a.model, b.model, "model mismatch at {idx}");
            assert_eq!(a.visible, b.visible, "visible mismatch at {idx}");
            assert_eq!(a.entity, b.entity, "entity mismatch at {idx}");
            assert_eq!(a.shadow_mask, b.shadow_mask, "shadow_mask mismatch at {idx}");
            for r in 0..4 {
                for c in 0..4 {
                    assert_eq!(a.world[r][c].to_bits(), b.world[r][c].to_bits(), "world[{r}][{c}] mismatch at {idx}");
                }
            }
        }
    }

    #[test]
    fn model_singleflight_gate() {
        assert!(super::model_singleflight_for(None));
        assert!(super::model_singleflight_for(Some("1")));
        assert!(!super::model_singleflight_for(Some("0")));
        assert!(!super::model_singleflight_for(Some(" 0 ")));
    }

    #[test]
    fn scene_row_cache_gate_and_bit_exact_parity() {
        assert!(scene_row_cache_for(None));
        assert!(scene_row_cache_for(Some("1")));
        assert!(!scene_row_cache_for(Some("0")));
        assert!(!scene_row_cache_for(Some(" 0 ")));

        // Build an AssembledPiece whose placements genuinely share Arc<ModelRow> and Arc<Provenance>
        // (matching runtime ExpansionCache sharing across preset rooms and clusters).
        let mut seed_rows = Vec::with_capacity(24);
        for r in 0..24usize {
            let prov = match r % 3 {
                0 => json!({"kind": "preset", "sizeTiles": [24, 16]}),
                1 => json!({"kind": "preset"}),
                _ => json!({"kind": "cluster"}),
            };
            let components = if r % 6 == 0 {
                json!([{"type": "ClothDefinitionComponent"}])
            } else {
                json!([])
            };
            seed_rows.push(json!({
                "resolvedModel": format!("data/hd/env/model/shared_{r}.model"),
                "offsetWorld": [0, 0, 0],
                "placement": prov,
                "model": {
                    "visibleLayers": ((r % 3) + 1) as u64,
                    "shadowMask": if r % 4 == 0 { Value::from((r % 8) as u64) } else { Value::Null }
                },
                "components": components,
                "transformChain": [{
                    "entity": format!("ent_{r}"),
                    "transform": {
                        "position": {"x": (r as f64) * 7.25, "y": 1.5, "z": (r as f64) * 5.5},
                        "orientation": {"x": 0.0, "y": 0.3826834323650898, "z": 0.0, "w": 0.9238795325112867},
                        "scale": {"x": 1.0, "y": 1.0, "z": 1.0}
                    }
                }]
            }));
        }
        let seed_doc = AssembledPiece::from_json(&json!({ "placements": seed_rows, "roomGround": [] })).unwrap();
        let mut doc = AssembledPiece::from_json(&json!({ "placements": [], "roomGround": [] })).unwrap();
        doc.placements.reserve(2_600);
        for i in 0..2_600usize {
            let src = &seed_doc.placements[i % seed_doc.placements.len()];
            let prov = &seed_doc.placements[(i / 4) % 3].placement;
            doc.placements.push(Placement {
                row: Arc::clone(&src.row),
                offset: Offset::Int([((i / 4) % 7) as i64 * 80, 0, ((i / 28) % 5) as i64 * 80]),
                placement: Arc::clone(prov),
            });
        }
        let anchor = [12.5, -3.25, 44.0];
        let uncached_s = build_all_placements_with(&[&doc], anchor, false, false).unwrap();
        let cached_s = build_all_placements_with(&[&doc], anchor, false, true).unwrap();
        let cached_p = build_all_placements_with(&[&doc], anchor, true, true).unwrap();
        assert_eq!(uncached_s.owners, cached_s.owners, "serial cached owners mismatch");
        assert_eq!(uncached_s.owners, cached_p.owners, "parallel cached owners mismatch");
        assert_eq!(uncached_s.fade, cached_s.fade, "serial cached fade mismatch");
        assert_eq!(uncached_s.fade, cached_p.fade, "parallel cached fade mismatch");
        assert_eq!(uncached_s.floor_model, cached_s.floor_model, "serial cached floor_model mismatch");
        assert_eq!(uncached_s.floor_model, cached_p.floor_model, "parallel cached floor_model mismatch");
        assert_eq!(uncached_s.data_event, cached_s.data_event, "serial cached data_event mismatch");
        assert_eq!(uncached_s.data_event, cached_p.data_event, "parallel cached data_event mismatch");
        for (label, got) in [("serial_cached", &cached_s.places), ("parallel_cached", &cached_p.places)] {
            assert_eq!(uncached_s.places.len(), got.len(), "{label} len");
            for (idx, (a, b)) in uncached_s.places.iter().zip(got.iter()).enumerate() {
                assert_eq!(a.model, b.model, "{label} model[{idx}]");
                assert_eq!(a.visible, b.visible, "{label} visible[{idx}]");
                assert_eq!(a.entity, b.entity, "{label} entity[{idx}]");
                assert_eq!(a.shadow_mask, b.shadow_mask, "{label} shadow_mask[{idx}]");
                for r in 0..4 {
                    for c in 0..4 {
                        assert_eq!(a.world[r][c].to_bits(), b.world[r][c].to_bits(), "{label} world[{idx}][{r}][{c}]");
                    }
                }
            }
        }
        // Verify zero-alloc Arc<str> sharing between placements sharing the same ModelRow.
        let mut by_model: HashMap<&str, &Place> = HashMap::new();
        let mut shared_hits = 0usize;
        for p in &cached_s.places {
            if let Some(prev) = by_model.get(p.model.as_ref()) {
                if prev.entity == p.entity {
                    assert!(Arc::ptr_eq(&prev.model, &p.model), "cached Place::model must share Arc<str>");
                    assert!(Arc::ptr_eq(&prev.entity, &p.entity), "cached Place::entity must share Arc<str>");
                    shared_hits += 1;
                }
            } else {
                by_model.insert(p.model.as_ref(), p);
            }
        }
        assert!(shared_hits > 2_000, "expected >2000 Arc<str> shared hits, got {shared_hits}");
    }
}
