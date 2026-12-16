//! Step F: per-piece floor identities and floor mask records (908).
//!
//! Port of from_window_sources region-5 `prepare_floor_records.py` (which runs rewritten
//! copies of `blood-moor-map-worker/source_tiles26.py` and `floors26.py`, the latter
//! executing the `tile_control24.py` mask writer) and `prepare_preset_floors.py`.
//!
//! Original (read at run time from extracted roots, never embedded):
//! `lvltypes.txt` (Id 2 `File 1..32`), `lvlsub.txt` (`File`/`Dt1Mask`),
//! `lvlprest.txt` (`File1..6`), DS1 floor layers and tile file lists, DT1 7.6
//! tile headers (type/style/sequence), `data/hd/env/tilemasks/tile_masks.json`
//! `path_masks`, and `data/hd/env/biome/act1_outdoors.json` terrain layer
//! `TileMaskOptions`. The floor mask writer ([`write_room_masks`]) reimplements the
//! original game's room floor mask selection:
//! MT19937 seeded from the room seed, one draw per floor entry, first matching
//! path-mask rule, single-precision weighted variant choice, and the layer role
//! packer that maps `TileMaskOptions` bits 1/2 to the primary/secondary role.
//!
//! AUTHORED (from_window_sources adapter rules, retained unchanged):
//! * generated-room DT1 mask base `0x44103` OR the room's substitution `Dt1Mask`s
//!   (constant from `source_tiles26.py`; its original producer is unresolved);
//! * generated-room floor cells come from the generator's 9x9 `floor` array,
//!   8x8 used, row-major, cells with bit 1 (`value & 2`);
//! * the mask writer runs with the generator's initial room seed (`initSeed` /
//!   `presetRooms[].initSeed`), not a proven runtime room seed;
//! * every floor uses the Act I outdoor biome roles (per-tile biome overrides are
//!   not consulted); DT1 library identity stands in for the unresolved original
//!   string-hash key;
//! * the rule total weight is the double-precision sum of the variant weights
//!   rounded to f32 (the original JSON loader's computation is unresolved);
//! * preset DS1 path = `data/global/tiles/` + lowercased `lvlprest.txt`
//!   `File{fileIndex+1}` (the from_window_sources catalogue `source` field);
//! * preset tiles whose library or rule is ambiguous, rules with no variants,
//!   and preset sub-rooms without an initial seed are recorded as unresolved,
//!   never guessed;
//! * several floor layers: every layer's entry is a writer entry in build order
//!   (layer by layer, row-major); the cell keeps the last rule match (lut_gholein_cobble;
//!   `D2R_MULTI_FLOOR_LAYERS=0` drops such tiles as unresolved, as before);
//! * interior records first (sorted by tile x then z), then preset records in
//!   layout order; an overlapping tile must carry an identical record.
//!
//! Unresolved: a weighted choice where no cumulative weight reaches the target
//! (the original reads past the variant array) is reported as an error.
use super::assembly::join_piece;
use super::ds1::{Ds1, LayerKind};
use super::excel::{ExcelTable, field};
use super::layout::{LayoutTables, generate_piece};
use d2r_assets::source::AssetSource;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug)]
pub struct FloorError(pub String);
impl std::fmt::Display for FloorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for FloorError {}
pub type Result<T> = std::result::Result<T, FloorError>;
fn ferr(m: impl Into<String>) -> FloorError {
    FloorError(m.into())
}

/// AUTHORED: generated-room DT1 base mask (from_window_sources `source_tiles26.py`); the level type 2
/// value of [`out_room_dt1_mask`](super::outdoor_official::out_room_dt1_mask).
pub const GENERATED_ROOM_DT1_MASK: u32 = 0x44103;
/// Level type of a layout without `levelType` (Act I wilderness).
pub const DEFAULT_LEVEL_TYPE: i32 = 2;
/// Original biome whose terrain layers define the floor roles (from_window_sources harness).
pub const ACT1_OUTDOOR_BIOME: &str = "data/hd/env/biome/act1_outdoors.json";
pub const TILE_MASKS: &str = "data/hd/env/tilemasks/tile_masks.json";

/// One original `path_masks` rule (kept verbatim for identity output).
#[derive(Clone, Debug)]
pub struct MaskRule {
    pub raw: Value,
    pub primary: bool,
    pub sequence: i64,
    pub style: i64,
    /// (weight as f32, mask_type)
    pub variants: Vec<(f32, u32)>,
    pub total: f32,
}
impl MaskRule {
    fn matches(&self, style: i64, seq: i64) -> bool {
        (self.style == -1 || self.style == style) && (self.sequence == -1 || self.sequence == seq)
    }
}

/// Immutable original tables shared by every piece.
#[derive(Clone, Debug)]
pub struct FloorTables {
    /// lvltypes `Id` -> `File 1..32` as `data/global/tiles/<lower>`.
    wild_files: HashMap<i32, Vec<String>>,
    /// lvltypes `Id` -> `Act` (1-based).
    type_act: HashMap<i32, i32>,
    /// lvlsub `data/global/tiles/<File lower>` -> Dt1Mask (last row wins).
    submasks: HashMap<String, u32>,
    /// (primary, secondary, wall) role indices of [`ACT1_OUTDOOR_BIOME`] (the Act I
    /// wilderness rooms' biome; each room's own biome is read by [`FloorReader::biome`]).
    pub roles: [u32; 3],
    /// lvlprest Def -> File1..6.
    preset_files: HashMap<i64, Vec<String>>,
    /// The tables of the room tile build that gives the writer its seed and entry list
    /// ([`super::floor_writer_room`]); None when they do not load (the previous input is used).
    pick: Option<Arc<super::special_tiles::PickTables>>,
}

fn read(source: &mut dyn AssetSource, name: &str) -> Result<d2r_assets::source::AssetBytes> {
    source.read(name).map_err(|e| ferr(format!("{name}: {e}")))
}
fn read_json(source: &mut dyn AssetSource, name: &str) -> Result<Value> {
    serde_json::from_slice(read(source, name)?.bytes()).map_err(|e| ferr(format!("{name}: {e}")))
}
fn norm(p: &str) -> String {
    p.to_ascii_lowercase().replace('\\', "/")
}

/// Role packer: for bits 1, 2, 4 the index of the
/// first terrain layer whose `TileMaskOptions` has the bit, else 0.
pub fn layer_roles(options: &[u64]) -> [u32; 3] {
    let first = |b: u64| options.iter().position(|o| o & b != 0).unwrap_or(0) as u32;
    [first(1), first(2), first(4)]
}

fn parse_rules(v: &Value) -> Result<HashMap<String, Vec<MaskRule>>> {
    let pm = v["path_masks"].as_object().ok_or_else(|| ferr("tile_masks.json path_masks"))?;
    let mut out = HashMap::new();
    for (k, list) in pm {
        let mut rules = Vec::new();
        for r in list.as_array().ok_or_else(|| ferr("path_masks list"))? {
            let int = |n: &str| r[n].as_i64().ok_or_else(|| ferr(format!("rule {n}")));
            let mut variants = Vec::new();
            let mut total = 0f64;
            for x in r["variants"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
                let w = x["weight"].as_f64().ok_or_else(|| ferr("variant weight"))?;
                total += w;
                variants.push((w as f32, x["mask_type"].as_u64().ok_or_else(|| ferr("mask_type"))? as u32));
            }
            rules.push(MaskRule {
                raw: r.clone(),
                primary: r["isPrimary"].as_bool().unwrap_or(false),
                sequence: int("sequence")?,
                style: int("style")?,
                variants,
                total: total as f32,
            });
        }
        // Python dict comprehension over lowercased keys: last key wins.
        out.insert(norm(k), rules);
    }
    Ok(out)
}

impl FloorTables {
    pub fn load(source: &mut dyn AssetSource) -> Result<Self> {
        let excel = |source: &mut dyn AssetSource, n: &str| -> Result<ExcelTable> {
            ExcelTable::parse(read(source, &format!("data/global/excel/{n}"))?.bytes()).map_err(ferr)
        };
        let types = excel(source, "lvltypes.txt")?;
        let mut wild_files = HashMap::new();
        let mut type_act = HashMap::new();
        for row in &types.rows {
            let Ok(id) = field(row, "Id").trim().parse::<i32>() else { continue };
            if let Ok(a) = field(row, "Act").trim().parse::<i32>() {
                type_act.insert(id, a);
            }
            wild_files.insert(id, (1..=32).map(|i| format!("data/global/tiles/{}", norm(field(row, &format!("File {i}"))))).collect());
        }
        if !wild_files.contains_key(&DEFAULT_LEVEL_TYPE) {
            return Err(ferr("lvltypes Id 2"));
        }
        let mut submasks = HashMap::new();
        for r in &excel(source, "lvlsub.txt")?.rows {
            let f = field(r, "File");
            if f.is_empty() {
                continue;
            }
            let m = field(r, "Dt1Mask");
            let m: i64 = if m.is_empty() { 0 } else { m.trim().parse().map_err(|_| ferr(format!("lvlsub Dt1Mask {m}")))? };
            submasks.insert(format!("data/global/tiles/{}", norm(f)), m as u32);
        }
        let mut preset_files = HashMap::new();
        for r in &excel(source, "lvlprest.txt")?.rows {
            let d = field(r, "Def");
            if d.is_empty() || !d.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            preset_files.insert(d.parse::<i64>().unwrap(), (1..=6).map(|i| field(r, &format!("File{i}")).to_string()).collect());
        }
        let biome = read_json(source, ACT1_OUTDOOR_BIOME)?;
        let options: Vec<u64> = biome["terrainDataUltra"]["terrainLayers"]
            .as_array()
            .ok_or_else(|| ferr("biome terrainLayers"))?
            .iter()
            .map(|l| l["TileMaskOptions"].as_u64().unwrap_or(0))
            .collect();
        let pick = super::special_tiles::PickTables::load(source).ok().map(Arc::new);
        Ok(Self { wild_files, type_act, submasks, roles: layer_roles(&options), preset_files, pick })
    }

    /// AUTHORED: preset DS1 path from lvlprest `File{file_index+1}`.
    pub fn preset_ds1(&self, def: i64, file_index: i64) -> Option<String> {
        let f = self.preset_files.get(&def)?.get(usize::try_from(file_index).ok()?)?;
        if f.is_empty() || f == "0" {
            return None;
        }
        Some(format!("data/global/tiles/{}", norm(f)))
    }
}

/// DT1 7.6 tile header identities: (type, style, sequence, rarity) per tile.
pub fn parse_dt1_identities(b: &[u8]) -> Result<Vec<[i32; 4]>> {
    let u = |at: usize| -> Result<u32> {
        b.get(at..at + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| ferr("dt1 truncated"))
    };
    if (u(0)?, u(4)?) != (7, 6) {
        return Err(ferr("dt1 version is not 7.6"));
    }
    let (count, offset) = (u(268)? as usize, u(272)? as usize);
    if offset + count * 96 > b.len() {
        return Err(ferr("dt1 header extent"));
    }
    (0..count)
        .map(|i| {
            let at = offset + i * 96 + 20;
            Ok([u(at)? as i32, u(at + 4)? as i32, u(at + 8)? as i32, u(at + 12)? as i32])
        })
        .collect()
}

/// loadperf Report 80: process-wide immutable cache of parsed floor biomes, tile mask rules,
/// preset metadata (shared with `DefinitionReader` and `PickReader::hd` so 113–126 HD preset JSONs
/// are parsed once instead of 3× serially), DS1 floor layers, and DT1 floor indices keyed by active
/// game-files mirror root. `D2R_FLOOR_CACHE=0`: per-call `FloorReader` only.
pub const FLOOR_CACHE_ENV: &str = "D2R_FLOOR_CACHE";
pub fn floor_cache_for(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}
pub(crate) fn floor_cache_on() -> bool {
    floor_cache_for(std::env::var(FLOOR_CACHE_ENV).ok().as_deref())
}

/// loadperf Report 80: parallel per-tile preset floor/stone processing (`D2R_FLOORS_PAR=0`: serial).
pub const FLOORS_PAR_ENV: &str = "D2R_FLOORS_PAR";
pub fn floors_par_for(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}
pub(crate) fn floors_par_on() -> bool {
    floors_par_for(std::env::var(FLOORS_PAR_ENV).ok().as_deref())
}

#[derive(Clone, Debug)]
pub(crate) struct PresetMeta {
    pub(crate) biome_filename: Option<String>,
    pub(crate) has_per_tile_overrides: bool,
    pub(crate) per_tile_overrides: Arc<Vec<TileOverride>>,
    pub(crate) special_tiles: Arc<Value>,
}

impl PresetMeta {
    pub(crate) fn from_value(v: &Value) -> Self {
        let biome_filename = v["biomeFilename"].as_str().map(norm).filter(|s| !s.is_empty());
        let has_per_tile_overrides = v["perTileBiomeOverrides"].as_array().is_some_and(|a| !a.is_empty());
        let per_tile_overrides = Arc::new(tile_overrides(&v["perTileBiomeOverrides"]));
        let special_tiles = match v.get("specialTiles") {
            Some(st) if st.as_object().is_some_and(|o| !o.is_empty()) => Arc::new(json!({"specialTiles": st})),
            _ => Arc::new(Value::Null),
        };
        Self { biome_filename, has_per_tile_overrides, per_tile_overrides, special_tiles }
    }
}

#[derive(Default)]
struct FloorGlobalCache {
    root: Option<std::path::PathBuf>,
    dt1: HashMap<String, Arc<Vec<[i32; 4]>>>,
    dt1_floor_idx: HashMap<String, Arc<HashMap<(i64, i64), (usize, bool)>>>,
    ds1: HashMap<String, Arc<PresetDs1>>,
    biomes: HashMap<String, Arc<RoomBiome>>,
    masks: HashMap<String, Arc<HashMap<String, Vec<MaskRule>>>>,
    preset_meta: HashMap<String, PresetMeta>,
}

fn floor_global_cache() -> Option<(&'static std::sync::Mutex<FloorGlobalCache>, std::path::PathBuf)> {
    if !floor_cache_on() {
        return None;
    }
    let root = d2r_assets::gamefiles::active()?.mirror().to_path_buf();
    static CACHE: std::sync::OnceLock<std::sync::Mutex<FloorGlobalCache>> = std::sync::OnceLock::new();
    Some((CACHE.get_or_init(|| std::sync::Mutex::new(FloorGlobalCache::default())), root))
}

pub(crate) fn note_preset_meta(path: &str, v: &Value) -> PresetMeta {
    let meta = PresetMeta::from_value(v);
    if let Some((mtx, root)) = floor_global_cache() {
        let key = norm(path);
        if let Ok(mut guard) = mtx.lock() {
            if guard.root.as_ref() != Some(&root) {
                *guard = FloorGlobalCache { root: Some(root), ..Default::default() };
            }
            if guard.preset_meta.len() >= 1024 {
                guard.preset_meta.clear();
            }
            guard.preset_meta.entry(key).or_insert_with(|| meta.clone());
        }
    }
    meta
}

pub(crate) fn get_preset_meta(path: &str) -> Option<PresetMeta> {
    let (mtx, root) = floor_global_cache()?;
    let key = norm(path);
    let guard = mtx.lock().ok()?;
    if guard.root.as_ref() != Some(&root) {
        return None;
    }
    guard.preset_meta.get(&key).cloned()
}

struct PresetDs1 {
    width: i64,
    height: i64,
    tile_files: Vec<String>,
    floor_layers: Vec<Vec<u32>>,
    sha256: String,
}

/// Per-thread reader with caches of parsed original DT1/DS1 files.
pub struct FloorReader<'a> {
    pub source: &'a mut dyn AssetSource,
    dt1: HashMap<String, Arc<Vec<[i32; 4]>>>,
    /// loadperf Report 79: per-DT1 O(1) floor index `(style, seq) -> (type0_count, any_positive_rarity)`.
    dt1_floor_idx: HashMap<String, Arc<HashMap<(i64, i64), (usize, bool)>>>,
    ds1: HashMap<String, Arc<PresetDs1>>,
    biomes: HashMap<String, Arc<RoomBiome>>,
    masks: HashMap<String, Arc<HashMap<String, Vec<MaskRule>>>>,
    preset_biomes: HashMap<String, (String, Arc<Vec<TileOverride>>)>,
    pick: super::special_tiles::PickReader,
}
impl<'a> FloorReader<'a> {
    pub fn new(source: &'a mut dyn AssetSource) -> Self {
        Self {
            source,
            dt1: HashMap::new(),
            dt1_floor_idx: HashMap::new(),
            ds1: HashMap::new(),
            biomes: HashMap::new(),
            masks: HashMap::new(),
            preset_biomes: HashMap::new(),
            pick: Default::default(),
        }
    }
    /// The biome JSON `path` as the floor writer uses it (see [`RoomBiome`]).
    pub fn biome(&mut self, path: &str) -> Result<Arc<RoomBiome>> {
        let path = norm(path);
        if let Some(b) = self.biomes.get(&path) {
            return Ok(b.clone());
        }
        if let Some((mtx, root)) = floor_global_cache() {
            if let Ok(guard) = mtx.lock() {
                if guard.root.as_ref() == Some(&root) {
                    if let Some(b) = guard.biomes.get(&path) {
                        self.biomes.insert(path, b.clone());
                        return Ok(b.clone());
                    }
                }
            }
        }
        let v = read_json(self.source, &path)?;
        let layers = v["terrainDataUltra"]["terrainLayers"].as_array().ok_or_else(|| ferr(format!("{path}: no terrainDataUltra.terrainLayers")))?;
        let options: Vec<u64> = layers.iter().map(|l| l["TileMaskOptions"].as_u64().unwrap_or(0)).collect();
        let tile_masks = v["tileMaskFilename"].as_str().map(norm).filter(|s| !s.is_empty());
        let rules = match &tile_masks {
            None => None,
            Some(m) => Some(match self.masks.get(m) {
                Some(r) => r.clone(),
                None => {
                    let cached = floor_global_cache().and_then(|(mtx, root)| {
                        let guard = mtx.lock().ok()?;
                        (guard.root.as_ref() == Some(&root)).then(|| guard.masks.get(m).cloned()).flatten()
                    });
                    let r = match cached {
                        Some(r) => r,
                        None => {
                            let r = Arc::new(parse_rules(&read_json(self.source, m)?)?);
                            if let Some((mtx, root)) = floor_global_cache() {
                                if let Ok(mut guard) = mtx.lock() {
                                    if guard.root.as_ref() != Some(&root) {
                                        *guard = FloorGlobalCache { root: Some(root), ..Default::default() };
                                    }
                                    guard.masks.insert(m.clone(), r.clone());
                                }
                            }
                            r
                        }
                    };
                    self.masks.insert(m.clone(), r.clone());
                    r
                }
            }),
        };
        let b = Arc::new(RoomBiome { path: path.clone(), roles: layer_roles(&options), tile_masks, rules });
        if let Some((mtx, root)) = floor_global_cache() {
            if let Ok(mut guard) = mtx.lock() {
                if guard.root.as_ref() != Some(&root) {
                    *guard = FloorGlobalCache { root: Some(root), ..Default::default() };
                }
                guard.biomes.insert(path.clone(), b.clone());
            }
        }
        self.biomes.insert(path, b.clone());
        Ok(b)
    }
    /// `biomeFilename` of the HD preset JSON of a preset DS1 (`data/global/tiles/<p>.ds1` ->
    /// `data/hd/env/preset/<p>.json`), and its `perTileBiomeOverrides` rows (file order).
    pub fn preset_biome(&mut self, ds1: &str) -> Result<(String, Arc<Vec<TileOverride>>)> {
        if let Some(b) = self.preset_biomes.get(ds1) {
            return Ok(b.clone());
        }
        let n = norm(ds1);
        let rel = n.strip_prefix("data/global/tiles/").ok_or_else(|| ferr(format!("preset DS1 path {ds1}")))?;
        let json = format!("data/hd/env/preset/{}.json", rel.strip_suffix(".ds1").unwrap_or(rel));
        if let Some(meta) = get_preset_meta(&json) {
            let b = meta.biome_filename.ok_or_else(|| ferr(format!("UNRESOLVED: {json} names no biome")))?;
            let pair = (b, meta.per_tile_overrides);
            self.preset_biomes.insert(ds1.to_string(), pair.clone());
            return Ok(pair);
        }
        let v = read_json(self.source, &json)?;
        let meta = note_preset_meta(&json, &v);
        let b = meta.biome_filename.ok_or_else(|| ferr(format!("UNRESOLVED: {json} names no biome")))?;
        let over = meta.per_tile_overrides;
        self.preset_biomes.insert(ds1.to_string(), (b.clone(), over.clone()));
        Ok((b, over))
    }
    fn dt1(&mut self, path: &str) -> Result<Arc<Vec<[i32; 4]>>> {
        if let Some(v) = self.dt1.get(path) {
            return Ok(v.clone());
        }
        if let Some((mtx, root)) = floor_global_cache() {
            if let Ok(guard) = mtx.lock() {
                if guard.root.as_ref() == Some(&root) {
                    if let Some(v) = guard.dt1.get(path) {
                        self.dt1.insert(path.to_string(), v.clone());
                        return Ok(v.clone());
                    }
                }
            }
        }
        let v = Arc::new(parse_dt1_identities(read(self.source, path)?.bytes()).map_err(|e| ferr(format!("{path}: {e}")))?);
        if let Some((mtx, root)) = floor_global_cache() {
            if let Ok(mut guard) = mtx.lock() {
                if guard.root.as_ref() != Some(&root) {
                    *guard = FloorGlobalCache { root: Some(root), ..Default::default() };
                }
                if guard.dt1.len() >= 512 {
                    guard.dt1.clear();
                }
                guard.dt1.insert(path.to_string(), v.clone());
            }
        }
        self.dt1.insert(path.to_string(), v.clone());
        Ok(v)
    }
    fn dt1_floor_index(&mut self, path: &str) -> Result<Arc<HashMap<(i64, i64), (usize, bool)>>> {
        if let Some(idx) = self.dt1_floor_idx.get(path) {
            return Ok(idx.clone());
        }
        if let Some((mtx, root)) = floor_global_cache() {
            if let Ok(guard) = mtx.lock() {
                if guard.root.as_ref() == Some(&root) {
                    if let Some(idx) = guard.dt1_floor_idx.get(path) {
                        self.dt1_floor_idx.insert(path.to_string(), idx.clone());
                        return Ok(idx.clone());
                    }
                }
            }
        }
        let tiles = self.dt1(path)?;
        let idx = Arc::new(build_dt1_floor_index(&tiles));
        if let Some((mtx, root)) = floor_global_cache() {
            if let Ok(mut guard) = mtx.lock() {
                if guard.root.as_ref() != Some(&root) {
                    *guard = FloorGlobalCache { root: Some(root), ..Default::default() };
                }
                if guard.dt1_floor_idx.len() >= 512 {
                    guard.dt1_floor_idx.clear();
                }
                guard.dt1_floor_idx.insert(path.to_string(), idx.clone());
            }
        }
        self.dt1_floor_idx.insert(path.to_string(), idx.clone());
        Ok(idx)
    }
    fn ds1(&mut self, path: &str) -> Result<Arc<PresetDs1>> {
        if let Some(v) = self.ds1.get(path) {
            return Ok(v.clone());
        }
        if let Some((mtx, root)) = floor_global_cache() {
            if let Ok(guard) = mtx.lock() {
                if guard.root.as_ref() == Some(&root) {
                    if let Some(v) = guard.ds1.get(path) {
                        self.ds1.insert(path.to_string(), v.clone());
                        return Ok(v.clone());
                    }
                }
            }
        }
        let a = read(self.source, path)?;
        let d = Ds1::parse(a.bytes()).map_err(|e| ferr(format!("{path}: {e}")))?;
        let floor_layers = d.layers.iter().filter(|l| l.kind == LayerKind::Floor).map(|l| l.values.clone()).collect();
        let v = Arc::new(PresetDs1 {
            width: d.width as i64,
            height: d.height as i64,
            tile_files: super::ds1::tile_files(a.bytes()).map_err(ferr)?,
            floor_layers,
            sha256: a.sha256_hex(),
        });
        if let Some((mtx, root)) = floor_global_cache() {
            if let Ok(mut guard) = mtx.lock() {
                if guard.root.as_ref() != Some(&root) {
                    *guard = FloorGlobalCache { root: Some(root), ..Default::default() };
                }
                if guard.ds1.len() >= 512 {
                    guard.ds1.clear();
                }
                guard.ds1.insert(path.to_string(), v.clone());
            }
        }
        self.ds1.insert(path.to_string(), v.clone());
        Ok(v)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MaskMatch {
    pub source: String,
    pub rule: Value,
}

/// `source-tile-identities.json` floor entry (generated rooms).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InteriorFloor {
    pub tile: [i64; 2],
    pub packed: u32,
    pub style: i64,
    pub sequence: i64,
    pub candidate_sources: Vec<String>,
    pub candidate_tile_count: usize,
    pub mask_rules: Vec<MaskMatch>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InteriorRoom {
    pub cell: [i64; 2],
    pub absolute_room: [i64; 2],
    pub init_seed: u64,
    #[serde(rename = "dt1Mask")]
    pub dt1_mask: u32,
    pub floors: Vec<InteriorFloor>,
}

/// `preset-identities.json` floor entry.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetFloor {
    pub tile: [i64; 2],
    pub packed: u32,
    pub style: i64,
    pub sequence: i64,
    pub candidate_sources: Vec<String>,
    pub mask_rules: Vec<MaskMatch>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PresetRoom {
    pub cell: [i64; 2],
    #[serde(rename = "absoluteRoom")]
    pub absolute_room: [i64; 2],
    #[serde(rename = "initSeed")]
    pub init_seed: u64,
    pub floors: Vec<PresetFloor>,
    #[serde(rename = "sourceDS1")]
    pub source_ds1: String,
    #[serde(rename = "sourceSHA256")]
    pub source_sha256: String,
}

/// Floor mask record `[kind, mask_type, role, 0]` at absolute tile `[x, z]`
/// (tiles in joined region coordinates, piece `i` covers x in 64i..64i+64).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct FloorRecord {
    pub tile: [i64; 2],
    pub record: [u32; 4],
}

/// All step-F products of one piece.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PieceFloors {
    pub interior_rooms: Vec<InteriorRoom>,
    pub ambiguous: Vec<Value>,
    pub missing: Vec<Value>,
    pub preset_rooms: Vec<PresetRoom>,
    pub unresolved: Vec<Value>,
    /// `map-floor-records.json` rows (sorted by tile).
    pub map_records: Vec<FloorRecord>,
    /// `preset-floor-records.json` rows (layout order).
    pub preset_records: Vec<FloorRecord>,
    /// `combined-floor-records.json` rows.
    pub combined: Vec<FloorRecord>,
    /// Region tile -> biome key (the biome JSON file stem, `act1_outdoors`, `act2_tomb`, ...):
    /// every tile of a generated room takes the act's generated-room biome, every tile of a
    /// preset instance its HD preset's `biomeFilename` (later rooms replace earlier ones). The
    /// stamp records test it against `TerrainStampDefinitionComponent.biomeName`.
    #[serde(skip)]
    pub tile_biomes: HashMap<[i64; 2], Arc<str>>,
}

/// The biome key of a biome JSON path: its file stem (`data/hd/env/biome/act2_tomb.json` ->
/// `act2_tomb`), equal to the stamps' `biomeName`.
pub fn biome_key(path: &str) -> Arc<str> {
    let n = norm(path);
    let stem = n.rsplit('/').next().unwrap_or(&n);
    Arc::from(stem.strip_suffix(".json").unwrap_or(stem))
}

/// One `perTileBiomeOverrides` row of an HD preset: the preset-local tile and the biome JSON path it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileOverride {
    pub tile: [i64; 2],
    pub biome: String,
}

/// The rows of a preset's `perTileBiomeOverrides` (`TileBiomeOverride`: `tileX`, `tileY`, `biomeFilename`), in file
/// order. A row without both coordinates or without a biome path is skipped (the original skips a row whose
/// filename predicate fails or whose lookup is null).
pub fn tile_overrides(rows: &Value) -> Vec<TileOverride> {
    rows.as_array().map_or_else(Vec::new, |rows| rows.iter().filter_map(|r| {
        let biome = r["biomeFilename"].as_str().map(norm).filter(|s| !s.is_empty())?;
        Some(TileOverride { tile: [r["tileX"].as_i64()?, r["tileY"].as_i64()?], biome })
    }).collect())
}

/// The preset's override rows are
/// applied to the region tile biomes after the room's base fill, the last write winning (STATIC: the original terrain
/// producer adds each row's tile to the placed preset's tile origin after the room's base fill; the row's biome
/// resource supplies the tile's terrain dispatch). Only
/// tiles inside the filled rectangle `[lo, lo + size)` are written. `D2R_TILE_BIOME_OVERRIDES=0`: not applied
/// (the preset's biome covers every tile, as before).
/// lut_gholein_cobble: preset rooms with more than one floor layer keep every layer's entry in build order and the
/// cell record of the last rule match (original writer order). `D2R_MULTI_FLOOR_LAYERS=0` restores the
/// old port behaviour (a tile with nonidentical layers is dropped and reported unresolved).
pub fn multi_floor_layers_on() -> bool {
    std::env::var("D2R_MULTI_FLOOR_LAYERS").map_or(true, |v| v.trim() != "0")
}

pub fn tile_overrides_on() -> bool {
    std::env::var("D2R_TILE_BIOME_OVERRIDES").map_or(true, |v| v.trim() != "0")
}

fn set_overrides(out: &mut PieceFloors, preset_origin: [i64; 2], lo: [i64; 2], size: [i64; 2], rows: &[TileOverride]) -> usize {
    let mut n = 0;
    for r in rows {
        let t = [preset_origin[0] + r.tile[0], preset_origin[1] + r.tile[1]];
        if t[0] >= lo[0] && t[1] >= lo[1] && t[0] < lo[0] + size[0] && t[1] < lo[1] + size[1] {
            out.tile_biomes.insert(t, biome_key(&r.biome));
            n += 1;
        }
    }
    n
}

fn set_biome(out: &mut PieceFloors, origin: [i64; 2], size: [i64; 2], key: &Arc<str>) {
    for z in 0..size[1] {
        for x in 0..size[0] {
            out.tile_biomes.insert([origin[0] + x, origin[1] + z], key.clone());
        }
    }
}

/// Standard MT19937.
struct Mt {
    s: [u32; 624],
    i: usize,
}
impl Mt {
    fn new(seed: u32) -> Self {
        let mut s = [0u32; 624];
        s[0] = seed;
        for i in 1..624 {
            s[i] = 0x6c07_8965u32.wrapping_mul(s[i - 1] ^ (s[i - 1] >> 30)).wrapping_add(i as u32);
        }
        Self { s, i: 624 }
    }
    fn next(&mut self) -> u32 {
        if self.i == 624 {
            for k in 0..624 {
                let y = (self.s[k] & 0x8000_0000) | (self.s[(k + 1) % 624] & 0x7fff_ffff);
                self.s[k] = self.s[(k + 397) % 624] ^ (y >> 1) ^ if y & 1 != 0 { 0x9908_b0df } else { 0 };
            }
            self.i = 0;
        }
        let mut y = self.s[self.i];
        self.i += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }
}

/// One floor entry handed to the mask writer.
pub struct WriterFloor<'r> {
    pub tile: [i64; 2],
    pub style: i64,
    pub sequence: i64,
    /// Rules of the tile's DT1 library (`path_masks` order); empty if none.
    pub rules: &'r [MaskRule],
}

/// Room floor mask writer. Returns one record per floor
/// entry, read back from the 18x18 room grid after all entries ran.
pub fn write_room_masks(seed: u32, floors: &[WriterFloor], roles: [u32; 3]) -> Result<Vec<[u32; 4]>> {
    let mut mt = Mt::new(if seed == 0 { 1 } else { seed });
    let mut grid = [[0u32; 4]; 18 * 18];
    let scale = f32::from_bits(0x3400_0000);
    let (lo, hi) = (0.0f32, 1.0f32);
    for f in floors {
        let r = mt.next();
        let u = ((r & 0x7f_ffff) as f32 * scale) * (hi - lo) + lo;
        let [dx, dz] = f.tile;
        if !(0..18).contains(&dx) || !(0..18).contains(&dz) {
            continue;
        }
        let Some(rule) = f.rules.iter().find(|x| x.matches(f.style, f.sequence)) else { continue };
        let mask = match rule.variants.len() {
            0 => continue,
            1 => rule.variants[0].1,
            _ => {
                let target = u * rule.total;
                let mut acc = 0f32;
                let mut pick = None;
                for &(w, m) in &rule.variants {
                    acc += w;
                    if acc >= target {
                        pick = Some(m);
                        break;
                    }
                }
                pick.ok_or_else(|| ferr(format!("UNRESOLVED weighted overrun at tile {:?} seed {seed}", f.tile)))?
            }
        };
        let role = if rule.primary { roles[0] } else { roles[1] };
        grid[(dx + dz * 18) as usize] = [1, mask, role, 0];
    }
    Ok(floors
        .iter()
        .map(|f| {
            let [dx, dz] = f.tile;
            if (0..18).contains(&dx) && (0..18).contains(&dz) { grid[(dx + dz * 18) as usize] } else { [0; 4] }
        })
        .collect())
}

fn int(v: &Value, what: &str) -> Result<i64> {
    v.as_i64().ok_or_else(|| ferr(format!("layout {what}")))
}

/// A room's biome as the floor writer reads it (the output cell's biome gives the rule table
/// and the role): the layer roles of its `terrainDataUltra.terrainLayers[*].TileMaskOptions` and the `path_masks` of
/// its `tileMaskFilename`. A biome without `tileMaskFilename` has no rule table, so its floors
/// get no mask record (the writer skips a null mapping).
#[derive(Debug)]
pub struct RoomBiome {
    pub path: String,
    pub roles: [u32; 3],
    pub tile_masks: Option<String>,
    rules: Option<Arc<HashMap<String, Vec<MaskRule>>>>,
}

impl RoomBiome {
    fn rules_for(&self, lib: &str) -> &[MaskRule] {
        self.rules.as_ref().and_then(|r| r.get(lib)).map(|v| v.as_slice()).unwrap_or(&[])
    }
    fn matches(&self, lib: &str, style: i64, seq: i64) -> Vec<MaskMatch> {
        self.rules_for(lib)
            .iter()
            .filter(|r| r.matches(style, seq))
            .map(|r| MaskMatch { source: lib.to_string(), rule: r.raw.clone() })
            .collect()
    }
}

/// Step F for one piece. `layout` is the piece-local generator JSON
/// (`PieceRecord::layout`), `index` the piece index, `origin` the assembly origin
/// tile (from_window_sources `[1024, 1024]`). Output tiles/cells are in joined region
/// coordinates, as region-5 `floors/*.json`.
///
/// `layout` must carry `presetRooms` (preset room initial seeds, PieceSeeds
/// output); see [`ensure_preset_rooms`].
pub fn piece_floors(
    layout: &Value,
    index: i64,
    origin: [i64; 2],
    tables: &FloorTables,
    reader: &mut FloorReader,
) -> Result<PieceFloors> {
    let joined = join_floor_layout(layout, index)?;
    floors_of_joined(&joined, origin, tables, reader, None)
}

/// loadperf Report 80: parallel per-preset-tile variant of [`piece_floors`] using a thread-safe
/// asset source factory. Produces bit-for-bit identical [`PieceFloors`] by merging per-tile results
/// in exact layout tile order. `D2R_FLOORS_PAR=0`: delegates to serial [`piece_floors`].
pub fn piece_floors_par<F>(
    layout: &Value,
    index: i64,
    origin: [i64; 2],
    tables: &FloorTables,
    make_source: &F,
) -> Result<PieceFloors>
where
    F: Fn() -> Result<Box<dyn AssetSource + Send>> + Sync,
{
    let joined = join_floor_layout(layout, index)?;
    let tiles = joined["tiles"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if !floors_par_on() || tiles.len() < 8 {
        let mut src = make_source()?;
        let mut reader = FloorReader::new(&mut *src);
        return floors_of_joined(&joined, origin, tables, &mut reader, None);
    }
    let mut seeds: HashMap<[i64; 2], u64> = HashMap::new();
    for r in joined["presetRooms"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        seeds.insert(
            super::layout::layout_preset_room_origin(r).ok_or_else(|| ferr("preset room origin"))?,
            r["initSeed"].as_u64().ok_or_else(|| ferr("preset initSeed"))?,
        );
    }
    let level_type = layout_level_type(&joined)?;
    let level_id = joined.get("levelId").and_then(Value::as_i64).unwrap_or(0);
    let arrival_map = if super::floor_writer_room::fw_arrival().is_some() {
        let mut src = make_source()?;
        let mut reader = FloorReader::new(&mut *src);
        arrival_rooms(&joined, level_type, level_id, &seeds, tables, &mut reader)?
    } else {
        Arrival::default()
    };
    let arrival = &arrival_map;
    let tile_levels: Vec<i64> = tiles
        .iter()
        .map(|p| super::layout::layout_tile_origin(p).map_or(level_id, |o| level_at(&joined, level_id, o)))
        .collect();
    let tile_levels = &tile_levels;
    let cpus = std::thread::available_parallelism().map(usize::from).unwrap_or(4);
    let threads = cpus.clamp(2, 6).min(tiles.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<std::sync::Mutex<Option<Result<PresetTileOut>>>> =
        (0..tiles.len()).map(|_| std::sync::Mutex::new(None)).collect();

    let mut out = PieceFloors::default();
    let interior_res: Result<()> = std::thread::scope(|scope| {
        let mut workers = Vec::with_capacity(threads);
        for _ in 0..threads {
            let tiles = tiles;
            let seeds = &seeds;
            let next = &next;
            let results = &results;
            let h = std::thread::Builder::new().name("floors par".into()).spawn_scoped(scope, move || {
                let mut src = match make_source() {
                    Ok(s) => s,
                    Err(e) => {
                        while let Some(slot) = results.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                            *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(Err(ferr(e.0.clone())));
                        }
                        return;
                    }
                };
                let mut reader = FloorReader::new(&mut *src);
                loop {
                    let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(p) = tiles.get(idx) else { break };
                    let r = preset_tile_one(p, level_type, tile_levels[idx], origin, &seeds, tables, &mut reader, None, arrival);
                    *results[idx].lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
                }
            });
            if let Ok(h) = h {
                workers.push(h);
            }
        }
        let mut src = make_source()?;
        let mut reader = FloorReader::new(&mut *src);
        let ir = interior(&joined, origin, tables, &mut reader, &mut out, None);
        // Help drain any remaining tiles if we finished interior first.
        loop {
            let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(p) = tiles.get(idx) else { break };
            let r = preset_tile_one(p, level_type, tile_levels[idx], origin, &seeds, tables, &mut reader, None, arrival);
            *results[idx].lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
        }
        for w in workers {
            let _ = w.join();
        }
        ir
    });
    interior_res?;
    for slot in results {
        let part = slot.into_inner().unwrap_or_else(|p| p.into_inner()).ok_or_else(|| ferr("parallel preset tile missing"))??;
        for (o, sz, key) in part.biomes {
            set_biome(&mut out, o, sz, &key);
        }
        for (po, lo, size, overrides) in part.overrides {
            set_overrides(&mut out, po, lo, size, &overrides);
        }
        out.preset_records.extend(part.preset_records);
        out.preset_rooms.extend(part.preset_rooms);
        out.unresolved.extend(part.unresolved);
    }
    let mut merged: Vec<FloorRecord> = out.map_records.clone();
    let mut at: HashMap<[i64; 2], usize> = merged.iter().enumerate().map(|(i, r)| (r.tile, i)).collect();
    for r in &out.preset_records {
        match at.get(&r.tile) {
            Some(&i) if merged[i] != *r => return Err(ferr(format!("Preset/interior overlap must be resolved at {:?}", r.tile))),
            Some(_) => {}
            None => {
                at.insert(r.tile, merged.len());
                merged.push(*r);
            }
        }
    }
    out.combined = merged;
    Ok(out)
}

/// The piece layout in joined region coordinates, as [`piece_floors`] reads it (prepare once,
/// then call [`room_floors`] per room).
pub fn join_floor_layout(layout: &Value, index: i64) -> Result<Value> {
    if layout.get("presetRooms").is_none() {
        return Err(ferr("layout lacks presetRooms (generate with with_preset_rooms or ensure_preset_rooms)"));
    }
    let mut joined = join_piece(layout, index);
    // join_piece does not move presetRooms; LandWorld.joined_fixture shifts their cells by 8i.
    for r in joined["presetRooms"].as_array_mut().into_iter().flatten() {
        r["cell"][0] = json!(r["cell"][0].as_i64().unwrap_or(0) + index * 8);
        if let Some(q) = r.get_mut("rect") {
            q[0] = json!(q[0].as_i64().unwrap_or(0) + index * 64);
        }
    }
    Ok(joined)
}

/// Step F for the rooms of one cell (coldplains, memory B4): `joined` from
/// [`join_floor_layout`], `cell` in joined region cells (tile / 8). Returns the generated
/// room at `cell`, the preset rooms whose origin tile lies in `cell` (each preset room keeps
/// its own init seed, so the records do not depend on the other rooms) and the biome of the
/// tiles of `cell` (interior first, then presets in layout order, later replacing earlier as
/// in the whole piece). Diagnostics of a preset are reported in every cell its instance
/// covers. The union over every cell equals [`piece_floors`] (CPU test `room`).
pub fn room_floors(joined: &Value, origin: [i64; 2], tables: &FloorTables, reader: &mut FloorReader, cell: [i64; 2]) -> Result<PieceFloors> {
    floors_of_joined(joined, origin, tables, reader, Some(cell))
}

fn floors_of_joined(
    joined: &Value,
    origin: [i64; 2],
    tables: &FloorTables,
    reader: &mut FloorReader,
    cell: Option<[i64; 2]>,
) -> Result<PieceFloors> {
    let mut out = PieceFloors::default();
    interior(joined, origin, tables, reader, &mut out, cell)?;
    presets(joined, origin, tables, reader, &mut out, cell)?;
    let mut merged: Vec<FloorRecord> = out.map_records.clone();
    let mut at: HashMap<[i64; 2], usize> = merged.iter().enumerate().map(|(i, r)| (r.tile, i)).collect();
    for r in &out.preset_records {
        match at.get(&r.tile) {
            Some(&i) if merged[i] != *r => return Err(ferr(format!("Preset/interior overlap must be resolved at {:?}", r.tile))),
            Some(_) => {}
            None => {
                at.insert(r.tile, merged.len());
                merged.push(*r);
            }
        }
    }
    out.combined = merged;
    Ok(out)
}

/// Return `layout` with the PieceSeeds `presetRooms` field (the original
/// generator's initial preset room seeds), re-running the generator for
/// `layout.seed` when the field is absent. The regenerated layout must equal the
/// given one apart from that field.
pub fn ensure_preset_rooms(layout: &Value, layout_tables: &LayoutTables) -> Result<Value> {
    if layout.get("presetRooms").is_some() {
        return Ok(layout.clone());
    }
    let seed = layout["seed"].as_u64().ok_or_else(|| ferr("layout seed"))? as u32;
    let full = generate_piece(layout_tables, seed, true).map_err(|e| ferr(format!("regenerate seed {seed}: {e}")))?.to_value();
    let mut plain = full.clone();
    if let Some(o) = plain.as_object_mut() {
        o.remove("presetRooms");
    }
    if &plain != layout {
        return Err(ferr(format!("regenerated layout for seed {seed} differs from the given layout")));
    }
    Ok(full)
}

fn interior(
    layout: &Value,
    origin: [i64; 2],
    t: &FloorTables,
    reader: &mut FloorReader,
    out: &mut PieceFloors,
    only: Option<[i64; 2]>,
) -> Result<()> {
    let empty = Vec::new();
    let rooms = layout["interiorRooms"].as_array().unwrap_or(&empty);
    let subs = layout["substitutions"].as_array().unwrap_or(&empty);
    let level_type = layout_level_type(layout)?;
    let files = t.wild_files.get(&level_type).ok_or_else(|| ferr(format!("lvltypes has no Id {level_type}")))?;
    let base_mask = super::outdoor_official::out_room_dt1_mask(level_type);
    // Generated rooms: biome table by levels.txt Act (level 117 special-cased).
    let act = t.type_act.get(&level_type).copied().ok_or_else(|| ferr(format!("lvltypes Id {level_type} has no Act")))?;
    let level_id = layout.get("levelId").and_then(Value::as_u64).unwrap_or(0) as u32;
    let biome_path = crate::environment::generated_room_biome((act - 1).max(0) as u32, level_id).map_err(|e| ferr(e.to_string()))?;
    let biome = reader.biome(biome_path)?;
    let key = biome_key(biome_path);
    let mut cells: Vec<([i64; 2], [u32; 4])> = Vec::new();
    for room in rooms {
        let (rx, ry) = (int(&room["x"], "room x")?, int(&room["y"], "room y")?);
        if only.is_some_and(|c| c != [rx, ry]) {
            continue;
        }
        let rt = super::layout::cell_tile_origin([rx, ry]);
        set_biome(out, rt, [8, 8], &key);
        let pos = [origin[0] + rt[0], origin[1] + rt[1]];
        let mut mask = base_mask;
        for s in subs {
            if [int(&s["room"][0], "sub room")?, int(&s["room"][1], "sub room")?] == pos {
                let src = s["source"].as_str().unwrap_or("");
                mask |= *t.submasks.get(src).ok_or_else(|| ferr(format!("lvlsub Dt1Mask for {src}")))?;
            }
        }
        let mut allowed: Vec<&String> = (0..32).filter(|i| mask >> i & 1 != 0).map(|i| &files[i]).collect();
        // The room's DT1 list as BuildDt1List makes it, the mask files and then the
        // three fixed files (outdoor_official `Dt1Cache::list`).
        let pick = pick_on();
        if pick {
            allowed.extend(FIXED.iter());
        }
        let use_idx = super::floor_writer_room::floors_index_on();
        let allowed_idx: Vec<Arc<HashMap<(i64, i64), (usize, bool)>>> = if use_idx {
            allowed.iter().map(|p| reader.dt1_floor_index(p)).collect::<Result<_>>()?
        } else {
            Vec::new()
        };
        let floor = room["floor"].as_array().ok_or_else(|| ferr("room floor"))?;
        let mut floors = Vec::new();
        // pick: per floor, the libraries PickTile can choose (positive rarity), or the first candidate's library
        // when the rarity total is zero (no draw, slot 0 of the candidate list).
        let mut choosable: Vec<Vec<String>> = Vec::new();
        for z in 0..8i64 {
            for x in 0..8i64 {
                let value = floor.get((z * 9 + x) as usize).and_then(Value::as_u64).ok_or_else(|| ferr("floor value"))? as u32;
                if value & 2 == 0 {
                    continue;
                }
                let (style, seq) = ((value >> 20 & 63) as i64, (value >> 8 & 255) as i64);
                let mut sources = Vec::new();
                let mut count = 0;
                let mut positive = Vec::new();
                if use_idx {
                    for (p, idx) in allowed.iter().zip(&allowed_idx) {
                        if let Some(&(n, has_pos)) = idx.get(&(style, seq)) {
                            sources.push((*p).clone());
                            count += n;
                            if has_pos {
                                positive.push((*p).clone());
                            }
                        }
                    }
                } else {
                    for p in &allowed {
                        let d = reader.dt1(p)?;
                        let hit = |x: &&[i32; 4]| x[0] == 0 && x[1] as i64 == style && x[2] as i64 == seq;
                        let n = d.iter().filter(hit).count();
                        if n > 0 {
                            sources.push((*p).clone());
                            count += n;
                            if d.iter().filter(hit).any(|x| x[3] > 0) {
                                positive.push((*p).clone());
                            }
                        }
                    }
                }
                choosable.push(if positive.is_empty() { sources.iter().take(1).cloned().collect() } else { positive });
                let mask_rules: Vec<MaskMatch> = sources.iter().flat_map(|p| biome.matches(p, style, seq)).collect();
                let e = InteriorFloor {
                    tile: [x, z],
                    packed: value,
                    style,
                    sequence: seq,
                    candidate_sources: sources,
                    candidate_tile_count: count,
                    mask_rules,
                };
                let row = || {
                    let mut m = serde_json::Map::new();
                    m.insert("room".into(), json!([rx, ry]));
                    if let Value::Object(o) = serde_json::to_value(&e).unwrap() {
                        m.extend(o);
                    }
                    Value::Object(m)
                };
                if e.candidate_sources.is_empty() {
                    out.missing.push(row());
                }
                if e.candidate_sources.len() > 1 {
                    out.ambiguous.push(row());
                }
                floors.push(e);
            }
        }
        let init_seed = room["initSeed"].as_u64().ok_or_else(|| ferr("room initSeed"))?;
        let ir = InteriorRoom { cell: [rx, ry], absolute_room: pos, init_seed, dt1_mask: mask, floors };
        // floors26 / tile_control24 preconditions on generated rooms. clientload (pick): a floor with no
        // candidate or with candidates in several libraries is resolved below instead of refusing the room.
        if ir.floors.len() != 64 || (!pick && ir.floors.iter().any(|f| f.candidate_sources.len() != 1)) {
            let bad: Vec<String> = ir
                .floors
                .iter()
                .filter(|f| f.candidate_sources.len() != 1)
                .take(4)
                .map(|f| format!("tile {:?} style {} seq {} sources {:?}", f.tile, f.style, f.sequence, f.candidate_sources))
                .collect();
            return Err(ferr(format!(
                "generated room {:?}: writer requires 64 floors with one library each ({} floors, mask {:#x}; {})",
                ir.cell,
                ir.floors.len(),
                ir.dt1_mask,
                bad.join("; ")
            )));
        }
        let libs: Vec<&str> = if pick {
            ir.floors.iter().zip(&choosable).map(|(f, c)| pick_library(f, c, &biome, ir.cell, out)).collect()
        } else {
            ir.floors.iter().map(|f| f.candidate_sources[0].as_str()).collect()
        };
        let recs = select(
            &ir.floors.iter().zip(&libs).map(|(f, l)| (f.tile, f.style, f.sequence, *l)).collect::<Vec<_>>(),
            init_seed,
            &biome,
        )?;
        for ((f, r), l) in ir.floors.iter().zip(recs).zip(&libs) {
            let expected = if pick { biome.matches(l, f.style, f.sequence) } else { f.mask_rules.clone() };
            check_expected(&expected, r, biome.roles, ir.cell, f.tile)?;
            cells.push(([rt[0] + f.tile[0], rt[1] + f.tile[1]], r));
        }
        out.interior_rooms.push(ir);
    }
    cells.sort_by_key(|c| c.0);
    for w in cells.windows(2) {
        if w[0].0 == w[1].0 {
            return Err(ferr(format!("duplicate interior floor tile {:?}", w[0].0)));
        }
    }
    out.map_records = cells.into_iter().map(|(tile, record)| FloorRecord { tile, record }).collect();
    Ok(())
}

/// The three files BuildDt1List adds after the level type's mask files.
static FIXED: std::sync::LazyLock<[String; 3]> = std::sync::LazyLock::new(|| {
    ["Act1/Outdoors/Blank.dt1", "Act1/Barracks/InvisWal.dt1", "Act1/Barracks/Warp.dt1"].map(|f| format!("data/global/tiles/{}", norm(f)))
});

/// `D2R_FLOOR_PICK=0`: a generated room refuses unless each of its 64 floors has exactly one library (before).
pub fn pick_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_FLOOR_PICK").map_or(true, |v| v.trim() != "0"))
}

/// The library whose mask rules a generated-room floor's writer draw uses.
/// - One candidate library: that one.
/// - None: PickTile finds no candidate and takes the (10, 0, 0) fallback, which writes no record; the writer still
///   makes its draw (grassref rule, STATIC). Returned as "" (no rules).
/// - Several: PickTile (special_tiles `pick_tile`) chooses by rarity with the room's tile-build seed: with a
///   positive rarity total only a positive-rarity tile can be chosen, with a zero total the first candidate.
///   `choosable` holds those libraries. One library: exact. Several: this generated-room path does not run the
///   tile build (floor_writer_room: the out-room tile-build seed is open); when they all have the same rules
///   for the floor's style and sequence, the record does not depend on the choice and the first is exact.
///   Otherwise the floor is reported UNRESOLVED and writes no record (AUTHORED).
fn pick_library<'f>(f: &InteriorFloor, choosable: &'f [String], biome: &RoomBiome, cell: [i64; 2], out: &mut PieceFloors) -> &'f str {
    match choosable {
        [] => "",
        [one] => one,
        [first, rest @ ..] => {
            let rules = |l: &str| biome.matches(l, f.style, f.sequence).into_iter().map(|m| m.rule).collect::<Vec<_>>();
            let want = rules(first);
            if rest.iter().all(|l| rules(l) == want) {
                first
            } else {
                out.unresolved.push(json!({"cell": cell, "tile": f.tile, "style": f.style, "sequence": f.sequence,
                    "sources": choosable, "reason": "pick: floor tile in several libraries with different mask rules; the out-room PickTile (tile-build seed) is not run, so no record is written (AUTHORED)"}));
                ""
            }
        }
    }
}

/// The room tile-build tables when the post-build writer input is on.
fn tables_pick(t: &FloorTables) -> Option<&super::special_tiles::PickTables> {
    t.pick.as_deref().filter(|_| super::floor_writer_room::enabled())
}

/// tile_control24 consistency checks (writer vs source-side rule matching).
/// The layout's `levelType` (absent = [`DEFAULT_LEVEL_TYPE`]).
pub(super) fn layout_level_type(layout: &Value) -> Result<i32> {
    match layout.get("levelType") {
        None | Some(Value::Null) => Ok(DEFAULT_LEVEL_TYPE),
        Some(v) => v.as_i64().and_then(|x| i32::try_from(x).ok()).ok_or_else(|| ferr(format!("layout levelType {v}"))),
    }
}

fn check_expected(rules: &[MaskMatch], r: [u32; 4], roles: [u32; 3], cell: [i64; 2], tile: [i64; 2]) -> Result<()> {
    let expected = match rules {
        [] => [0; 4],
        [m] => {
            let vars = m.rule["variants"].as_array().map(|a| a.as_slice()).unwrap_or(&[]);
            if !vars.iter().any(|v| v["mask_type"].as_u64() == Some(r[1] as u64)) {
                return Err(ferr(format!("room {cell:?} tile {tile:?}: mask {} not among rule variants", r[1])));
            }
            let primary = m.rule["isPrimary"].as_bool().unwrap_or(false);
            [1, r[1], if primary { roles[0] } else { roles[1] }, 0]
        }
        _ => return Err(ferr(format!("room {cell:?} tile {tile:?}: more than one matching rule"))),
    };
    if expected != r {
        return Err(ferr(format!("room {cell:?} tile {tile:?}: record {r:?} != expected {expected:?}")));
    }
    Ok(())
}

/// Run the writer for one room's floor list (tile, style, sequence, library).
fn select(floors: &[([i64; 2], i64, i64, &str)], seed: u64, biome: &RoomBiome) -> Result<Vec<[u32; 4]>> {
    let w: Vec<WriterFloor> = floors
        .iter()
        .map(|&(tile, style, sequence, lib)| WriterFloor { tile, style, sequence, rules: biome.rules_for(lib) })
        .collect();
    write_room_masks(seed as u32, &w, biome.roles)
}

#[derive(Default)]
struct PresetTileOut {
    biomes: Vec<([i64; 2], [i64; 2], Arc<str>)>,
    overrides: Vec<([i64; 2], [i64; 2], [i64; 2], Arc<Vec<TileOverride>>)>,
    preset_records: Vec<FloorRecord>,
    preset_rooms: Vec<PresetRoom>,
    unresolved: Vec<Value>,
}

#[allow(clippy::too_many_arguments)]
/// Room tile origin -> the ordered build of a preset room in the arrival window.
#[derive(Default)]
struct Arrival {
    /// Preset room tile origin -> its ordered build.
    rooms: HashMap<[i64; 2], std::result::Result<super::floor_writer_room::WriterRoom, String>>,
    /// Interior rooms built in the arrival order: (tile origin, writer input).
    interior: Vec<([i64; 2], super::floor_writer_room::WriterRoom)>,
}

/// Every room of
/// the joined layout (preset rooms of every instance, interior rooms) in creation order (tile row, then column:
/// HYPOTHESIS), the arrival build order of [`super::floor_writer_room::arrival_order`], and the ordered
/// build of the window and second-ring rooms with border merges across instances: preset rooms from their DS1,
/// generated (interior) rooms from their layout grids and seed. Init-built presets are built first, at act load in
/// level-list order (their own results stay the instance build). A room whose build stops keeps the instance build
/// input with the reason. Rooms beyond the second ring keep the instance build input.
/// audit_action: the level of a joined-layout tile. A joined layout of several levels (Act I) carries no
/// `levelId`; an optional `levelRects1209` list `[[level, x, y, w, h], ...]` in layout tiles gives each
/// level's rect. The first rect holding `tile` wins, otherwise the layout `levelId` (0 = unknown).
fn level_at(layout: &Value, level_id: i64, tile: [i64; 2]) -> i64 {
    for r in layout.get("levelRects1209").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
        let v: Vec<i64> = r.as_array().map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
        if let [l, x, y, w, h] = v[..] {
            if tile[0] >= x && tile[0] < x + w && tile[1] >= y && tile[1] < y + h {
                return l;
            }
        }
    }
    level_id
}

fn arrival_rooms(
    joined: &Value,
    level_type: i32,
    level_id: i64,
    seeds: &HashMap<[i64; 2], u64>,
    t: &FloorTables,
    reader: &mut FloorReader,
) -> Result<Arrival> {
    use super::floor_writer_room as fw;
    let mut out = Arrival::default();
    let (Some(arrival), true) = (fw::fw_arrival(), fw::fw_order().order) else { return Ok(out) };
    let Some(pt) = tables_pick(t) else { return Ok(out) };
    let empty = Vec::new();
    enum Src {
        /// (tile index, def, DS1 path, rect inside the instance)
        Preset(usize, i64, String, [i64; 4]),
        /// index into `interiorRooms`
        Interior(usize),
    }
    // (rect in joined tiles, room key, source, init seed)
    let mut rooms: Vec<([i64; 4], [i64; 2], Src, u32)> = Vec::new();
    let tiles = joined["tiles"].as_array().unwrap_or(&empty);
    for (ti, p) in tiles.iter().enumerate() {
        let (def, fi) = (int(&p["def"], "def")?, int(&p["fileIndex"], "fileIndex")?);
        let po = super::layout::layout_tile_origin(p).ok_or_else(|| ferr("tile origin"))?;
        let single = p["singleRoom"].as_bool().unwrap_or(false);
        let Some(path) = t.preset_ds1(def, fi) else { continue };
        let info = reader.ds1(&path)?;
        let (w, h) = (info.width, info.height);
        let (sx, sz) = if single { (w - 1, h - 1) } else { (8, 8) };
        let mut dz = 0;
        while dz < h - 1 {
            let mut dx = 0;
            while dx < w - 1 {
                let rt = [po[0] + dx, po[1] + dz];
                if let Some(&seed) = seeds.get(&rt) {
                    let local = [dx, dz, (w - 1 - dx).min(sx), (h - 1 - dz).min(sz)];
                    rooms.push(([rt[0], rt[1], local[2], local[3]], rt, Src::Preset(ti, def, path.clone(), local), seed as u32));
                }
                dx += sx;
            }
            dz += sz;
        }
    }
    let interiors = joined["interiorRooms"].as_array().unwrap_or(&empty);
    for (k, r) in interiors.iter().enumerate() {
        let rt = super::layout::cell_tile_origin([int(&r["x"], "room x")?, int(&r["y"], "room y")?]);
        rooms.push(([rt[0], rt[1], 8, 8], rt, Src::Interior(k), r["initSeed"].as_u64().unwrap_or(0) as u32));
    }
    rooms.sort_by_key(|r| (r.0[1], r.0[0]));
    let rects: Vec<[i64; 4]> = rooms.iter().map(|r| r.0).collect();
    let Some((arrival_order, _window)) = fw::arrival_order(&rects, arrival) else { return Ok(out) };
    // Init-built presets are built at act load in level-list order (reverse creation order), before the arrival.
    let init_built = |src: &Src| matches!(src, Src::Preset(_, def, _, _) if pt.preset_automap(*def).is_some_and(|(a, l)| fw::init_built(l, a)));
    let mut order: Vec<usize> = (0..rooms.len()).rev().filter(|&i| init_built(&rooms[i].2)).collect();
    order.extend(arrival_order.into_iter().filter(|&i| !init_built(&rooms[i].2)));
    // Pick contexts of the preset instances and the generated-room inputs in the order (one load each).
    let mut ctxs: HashMap<usize, std::result::Result<fw::PresetTilePickCtx, String>> = HashMap::new();
    let mut gens: HashMap<usize, std::result::Result<fw::GeneratedRoom, String>> = HashMap::new();
    for &i in &order {
        match &rooms[i].2 {
            Src::Preset(ti, def, path, _) => {
                if !ctxs.contains_key(ti) {
                    let fallback_lv = level_at(joined, level_id, [rooms[i].0[0], rooms[i].0[1]]);
                    let (tile_lv, tile_lt) = pt.resolve_preset_level(&tiles[*ti], *def, fallback_lv, level_type as i64);
                    let c = fw::PresetTilePickCtx::load(pt, &mut reader.pick, &mut *reader.source, tile_lt, tile_lv, *def, path);
                    ctxs.insert(*ti, c);
                }
            }
            Src::Interior(k) => {
                let r = &interiors[*k];
                let grid = |n: &str| -> Option<Vec<u32>> {
                    let a = r[n].as_array()?;
                    (a.len() == 81).then(|| a.iter().map(|v| v.as_u64().unwrap_or(0) as u32).collect())
                };
                let seed = r["tileBuildSeed"].as_array().and_then(|a| Some([a.first()?.as_u64()? as u32, a.get(1)?.as_u64()? as u32]));
                let g = match (seed, r["dt1Mask"].as_u64(), grid("floor"), grid("wall"), grid("tileType")) {
                    (Some(seed), Some(mask), Some(floor), Some(wall), Some(types)) => match pt.mask_dt1_list(level_type as i64, mask as u32) {
                        Ok(paths) => {
                            let mut list = Vec::new();
                            let mut bad = None;
                            for p in paths {
                                match reader.pick.dt1(&mut *reader.source, &p) {
                                    Ok(v) => list.push((p, v)),
                                    Err(e) => {
                                        bad = Some(e.0);
                                        break;
                                    }
                                }
                            }
                            match bad {
                                Some(e) => Err(format!("generated-room DT1 list: {e}")),
                                None => {
                                    let dt1_idx = fw::floors_index_on().then(|| reader.pick.dt1_index(&list));
                                    Ok(fw::GeneratedRoom { list, dt1_idx, floor, wall, types, seed, warps: pt.warp_quiet(level_at(joined, level_id, [rooms[i].0[0], rooms[i].0[1]])) })
                                }
                            }
                        }
                        Err(e) => Err(format!("generated-room DT1 list: {}", e.0)),
                    },
                    _ => Err("generated room without tileBuildSeed, dt1Mask or 9 x 9 grids".to_string()),
                };
                gens.insert(*k, g);
            }
        }
    }
    let ordered: Vec<fw::OrderedRoom<'_>> = rooms
        .iter()
        .map(|(rect, _, src, seed)| {
            let room_fallback_lv = level_at(joined, level_id, [rect[0], rect[1]]);
            let opaque = |why: String, lv: i64| fw::OrderedRoom { src: fw::RoomSrc::Opaque(why), local: [0, 0, rect[2], rect[3]], offset: [rect[0], rect[1]], seed: *seed, level_id: lv };
            match src {
                Src::Preset(ti, def, _, local) => {
                    let (tile_lv, _) = pt.resolve_preset_level(&tiles[*ti], *def, room_fallback_lv, level_type as i64);
                    match ctxs.get(ti) {
                        Some(Ok(c)) => fw::OrderedRoom { src: fw::RoomSrc::Preset(c), local: *local, offset: [rect[0] - local[0], rect[1] - local[1]], seed: *seed, level_id: tile_lv },
                        Some(Err(e)) => opaque(format!("preset pick context: {e}"), tile_lv),
                        None => opaque("not loaded".into(), tile_lv),
                    }
                }
                Src::Interior(k) => match gens.get(k) {
                    Some(Ok(g)) => fw::OrderedRoom { src: fw::RoomSrc::Generated(g), local: [0, 0, 8, 8], offset: [rect[0], rect[1]], seed: *seed, level_id: room_fallback_lv },
                    Some(Err(e)) => opaque(e.clone(), room_fallback_lv),
                    None => opaque("not loaded".into(), room_fallback_lv),
                },
            }
        })
        .collect();
    let res = fw::build_ordered(&ordered, &order, true, fw::fw_order().roll);
    for (i, r) in res.into_iter().enumerate() {
        if init_built(&rooms[i].2) {
            continue;
        }
        match (&rooms[i].2, r) {
            (Src::Interior(_), Some(Ok(w))) => out.interior.push((rooms[i].1, w)),
            (Src::Interior(_), _) => {}
            (_, Some(r)) => {
                out.rooms.insert(rooms[i].1, r.map_err(|e| format!("{e} ({})", fw::FW_ARRIVAL_RULE)));
            }
            (_, None) => {}
        }
    }
    Ok(out)
}

fn preset_tile_one(
    p: &Value,
    level_type: i32,
    level_id: i64,
    origin: [i64; 2],
    seeds: &HashMap<[i64; 2], u64>,
    t: &FloorTables,
    reader: &mut FloorReader,
    only: Option<[i64; 2]>,
    arrival: &Arrival,
) -> Result<PresetTileOut> {
    let mut part = PresetTileOut::default();
    let (def, fi) = (int(&p["def"], "def")?, int(&p["fileIndex"], "fileIndex")?);
    let (px, py) = (int(&p["x"], "x")?, int(&p["y"], "y")?);
    let po = super::layout::layout_tile_origin(p).ok_or_else(|| ferr("tile origin"))?;
    let single = p["singleRoom"].as_bool().unwrap_or(false);
    // One cell only: skip instances that start past it (no DS1 read) or do not cover it.
    if let Some(c) = only {
        if po[0] >= (c[0] + 1) * 8 || po[1] >= (c[1] + 1) * 8 {
            return Ok(part);
        }
    }
    let Some(path) = t.preset_ds1(def, fi) else {
        if only.is_none_or(|c| c == [px, py]) {
            part.unresolved.push(json!({"cell": [px, py], "reason": "DS1 catalogue coverage missing"}));
        }
        return Ok(part);
    };
    let info = reader.ds1(&path)?;
    if let Some(c) = only {
        if po[0] + info.width - 1 <= c[0] * 8 || po[1] + info.height - 1 <= c[1] * 8 {
            return Ok(part);
        }
    }
    // Preset rooms: the HD preset's `biomeFilename`, then its per-tile override rows (drharro,
    // [`set_overrides`]). The floor records below keep the room biome's rules (HYPOTHESIS for override tiles).
    let (biome_path, overrides) = reader.preset_biome(&path)?;
    let apply = tile_overrides_on();
    let multi = multi_floor_layers_on();
    if !overrides.is_empty() && !apply {
        part.unresolved.push(json!({"cell": [px, py], "source": path, "biome": biome_path,
            "reason": "perTileBiomeOverrides: not applied (D2R_TILE_BIOME_OVERRIDES=0); the preset's biomeFilename is used for every tile"}));
    }
    let (lo, size) = match only {
        None => (po, [info.width - 1, info.height - 1]),
        Some(c) => {
            let lo = [po[0].max(c[0] * 8), po[1].max(c[1] * 8)];
            let hi = [(po[0] + info.width - 1).min(c[0] * 8 + 8), (po[1] + info.height - 1).min(c[1] * 8 + 8)];
            (lo, [hi[0] - lo[0], hi[1] - lo[1]])
        }
    };
    part.biomes.push((lo, size, biome_key(&biome_path)));
    if apply && !overrides.is_empty() {
        part.overrides.push((po, lo, size, overrides));
    }
    let biome = reader.biome(&biome_path)?;
    let mut libs = Vec::new();
    for name in &info.tile_files {
        let n = norm(name);
        let i = n.find("data/").ok_or_else(|| ferr(format!("tile file {name}")))?;
        libs.push(n[i..].replace(".tg1", ".dt1"));
    }
    let use_idx = super::floor_writer_room::floors_index_on();
    let mut lib_tiles = Vec::new();
    let mut lib_idx = Vec::new();
    for l in &libs {
        if use_idx {
            lib_idx.push(reader.dt1_floor_index(l)?);
        } else {
            lib_tiles.push(reader.dt1(l)?);
        }
    }
    let (w, h) = (info.width, info.height);
    // Room step: 8x8 rooms, or one room over the instance (`singleRoom`).
    let (sx, sz) = if single { (w - 1, h - 1) } else { (8, 8) };
    if single && (sx > 8 || sz > 8) {
        part.unresolved.push(json!({"cell": [px, py], "originTiles": po, "source": path,
            "reason": "Single preset room larger than 8x8: floor writer order unresolved"}));
        return Ok(part);
    }
    // Resolve this preset tile's own level id and level type so town/preset-level pieces inside
    // a joined multi-level plan load their own lvltypes.txt DT1 list (e.g. Lut Gholein LevelType 12
    // with Shop.dt1 inside the joined Act II desert plan whose wilderness out-rooms are LevelType 16).
    let (tile_level_id, tile_level_type) = tables_pick(t)
        .map(|pt| pt.resolve_preset_level(p, def, level_id, level_type as i64))
        .unwrap_or((level_id, level_type as i64));
    let pick_ctx: Option<std::result::Result<super::floor_writer_room::PresetTilePickCtx, String>> =
        tables_pick(t).map(|pt| {
            super::floor_writer_room::PresetTilePickCtx::load(
                pt,
                &mut reader.pick,
                &mut *reader.source,
                tile_level_type,
                tile_level_id,
                def,
                &path,
            )
        });
    // RollSeed for every preset room; init-built town presets
    // (Rogue Encampment, Kurast Docks) built in level-list order before the writer.
    let fw = super::floor_writer_room::fw_order();
    let mut ordered: HashMap<[i64; 2], std::result::Result<super::floor_writer_room::WriterRoom, String>> =
        HashMap::new();
    if fw != super::floor_writer_room::FwOrder::default() {
        if let Some(Ok(ctx)) = &pick_ctx {
            let mut keys = Vec::new();
            let mut rooms = Vec::new();
            let mut dz = 0;
            while dz < h - 1 {
                let mut dx = 0;
                while dx < w - 1 {
                    let rt = [po[0] + dx, po[1] + dz];
                    if let Some(&seed) = seeds.get(&rt) {
                        keys.push(rt);
                        rooms.push(([dx, dz, (w - 1 - dx).min(sx), (h - 1 - dz).min(sz)], seed as u32));
                    }
                    dx += sx;
                }
                dz += sz;
            }
            let res = super::floor_writer_room::preset_tile_writer_ordered(ctx, tile_level_id, &rooms, fw);
            ordered = keys.into_iter().zip(res).collect();
        }
    }
    let mut dz = 0;
    while dz < h - 1 {
        let mut dx = 0;
        while dx < w - 1 {
            let rt = [po[0] + dx, po[1] + dz];
            let cell = [rt[0].div_euclid(8), rt[1].div_euclid(8)];
            if only.is_some_and(|c| c != cell) {
                dx += sx;
                continue;
            }
            let Some(&seed) = seeds.get(&rt) else {
                part.unresolved.push(json!({"cell": cell, "source": path, "reason": "No original preset init seed"}));
                dx += sx;
                continue;
            };
            let mut floors: Vec<PresetFloor> = Vec::new();
            // lut_gholein_cobble: every accepted floor entry in build order (all floor layers), for the fallback writer.
            let mut entries: Vec<([i64; 2], i64, i64, String)> = Vec::new();
            for layer in &info.floor_layers {
                for z in 0..(h - 1 - dz).min(sz) {
                    for x in 0..(w - 1 - dx).min(sx) {
                        let value = layer[((dz + z) * w + dx + x) as usize];
                        if value & 2 == 0 {
                            continue;
                        }
                        let (style, seq) = ((value >> 20 & 63) as i64, (value >> 8 & 255) as i64);
                        let allowed: Vec<String> = if use_idx {
                            libs.iter()
                                .zip(&lib_idx)
                                .filter(|(_, idx)| idx.contains_key(&(style, seq)))
                                .map(|(l, _)| l.clone())
                                .collect()
                        } else {
                            libs.iter()
                                .zip(&lib_tiles)
                                .filter(|(_, tiles)| {
                                    tiles.iter().any(|q| q[0] == 0 && q[1] as i64 == style && q[2] as i64 == seq)
                                })
                                .map(|(l, _)| l.clone())
                                .collect()
                        };
                        let matches: Vec<MaskMatch> = allowed.iter().flat_map(|k| biome.matches(k, style, seq)).collect();
                        let no_variants = matches.iter().any(|m| m.rule["variants"].as_array().is_none_or(|a| a.is_empty()));
                        if allowed.len() != 1 || matches.len() > 1 || no_variants {
                            part.unresolved.push(json!({"cell": cell, "tile": [x, z], "source": path,
                                "reason": "Source library/rule ambiguity", "libraries": allowed, "rules": matches}));
                            continue;
                        }
                        let v = PresetFloor {
                            tile: [x, z],
                            packed: value,
                            style,
                            sequence: seq,
                            candidate_sources: allowed,
                            mask_rules: matches,
                        };
                        if multi {
                            // lut_gholein_cobble: the writer walks every floor-layer entry in build order (layer by
                            // layer, row-major) and each rule match overwrites the cell record; an entry
                            // without a rule leaves it.
                            entries.push(([x, z], style, seq, v.candidate_sources[0].clone()));
                            match floors.iter().position(|f| f.tile == [x, z]) {
                                Some(i) => {
                                    if !v.mask_rules.is_empty() {
                                        floors[i] = v;
                                    }
                                }
                                None => floors.push(v),
                            }
                            continue;
                        }
                        if let Some(i) = floors.iter().position(|f| f.tile == [x, z]) {
                            if floors[i] != v {
                                part.unresolved.push(json!({"cell": cell, "tile": [x, z], "source": path,
                                    "reason": "Multiple nonidentical floor layers"}));
                                floors.remove(i);
                                continue;
                            }
                            floors[i] = v;
                        } else {
                            floors.push(v);
                        }
                    }
                }
            }
            let room = PresetRoom {
                cell,
                absolute_room: [origin[0] + rt[0], origin[1] + rt[1]],
                init_seed: seed,
                floors,
                source_ds1: path.clone(),
                source_sha256: info.sha256.clone(),
            };
            let rect = [dx, dz, (w - 1 - dx).min(sx), (h - 1 - dz).min(sz)];
            let listed: Vec<[i64; 2]> = room.floors.iter().map(|f| f.tile).collect();
            let mut fallback: Option<String> = None;
            // A room of the arrival window takes the level-wide ordered build; when that build stops
            // at an unported branch the room keeps the instance build (with RollSeed) and reports it.
            let arrival_rt = match arrival.rooms.get(&rt) {
                Some(r @ Ok(_)) => Some(r),
                Some(Err(e)) => {
                    part.unresolved.push(json!({"cell": cell, "source": path,
                        "reason": format!("fwarrival arrival build order UNRESOLVED ({e}); instance build input used")}));
                    None
                }
                None => None,
            };
            let ordered_rt = arrival_rt.or_else(|| ordered.get(&rt));
            let ordered_used = matches!((&pick_ctx, ordered_rt), (Some(Ok(_)), Some(Ok(_))));
            let writer_res = match (&pick_ctx, ordered_rt) {
                (Some(Ok(_)), Some(Ok(wr))) => Some(
                    super::floor_writer_room::room_records(wr, &|lib: &str| biome.rules_for(lib), biome.roles, &listed)
                        .map_err(|e| format!("{e} ({})", super::floor_writer_room::FW_ORDER_RULE)),
                ),
                // The ordered build of this room failed: keep the previous per-room writer input and report it.
                (Some(Ok(ctx)), Some(Err(e))) => {
                    fallback = Some(e.clone());
                    Some(super::floor_writer_room::preset_room_records_with_ctx(
                        ctx,
                        tile_level_id,
                        rect,
                        seed as u32,
                        &|lib: &str| biome.rules_for(lib),
                        biome.roles,
                        &listed,
                    ))
                }
                (Some(Ok(ctx)), None) => Some(super::floor_writer_room::preset_room_records_with_ctx(
                    ctx,
                    tile_level_id,
                    rect,
                    seed as u32,
                    &|lib: &str| biome.rules_for(lib),
                    biome.roles,
                    &room.floors.iter().map(|f| f.tile).collect::<Vec<_>>(),
                )),
                (Some(Err(e)), _) => Some(Err(e.clone())),
                (None, _) => None,
            };
            match writer_res {
                Some(Ok(recs)) => {
                    if let Some(e) = fallback {
                        part.unresolved.push(json!({"cell": cell, "source": path,
                            "reason": format!("fworder build order UNRESOLVED ({e}); previous per-room writer input used")}));
                    }
                    // A listed tile whose cell merged into an entry of an already-built neighbour has no entry in
                    // this room. The writer's 18 x 18 grid then holds only the neighbour's write of its border-row
                    // entry: an interior neighbour of the arrival build gives that record; otherwise UNRESOLVED.
                    let mut recs = recs;
                    for t in listed.iter().filter(|t| ordered_used && !recs.iter().any(|(rt1, _)| rt1 == *t)).copied().collect::<Vec<_>>() {
                        let abs = [rt[0] + t[0], rt[1] + t[1]];
                        let holders: Vec<&([i64; 2], super::floor_writer_room::WriterRoom)> = arrival
                            .interior
                            .iter()
                            .filter(|(k, w)| w.entries.iter().any(|e| [k[0] + e.tile[0], k[1] + e.tile[1]] == abs))
                            .collect();
                        // Several holders: the writer call sorts its rooms by room-structure address (a sort
                        // with a pointer compare, then unique) and the last write wins; which address order the rooms
                        // have is UNRESOLVED, so only holders that all give the same record resolve the tile.
                        let each: Vec<Option<[u32; 4]>> = holders
                            .iter()
                            .map(|(k, w)| {
                                super::floor_writer_room::entry_record(w, [abs[0] - k[0], abs[1] - k[1]], &|lib: &str| biome.rules_for(lib), biome.roles)
                                    .ok()
                                    .flatten()
                            })
                            .collect();
                        let got = match each.first() {
                            Some(Some(r)) if each.iter().all(|e| e.as_ref() == Some(r)) => Some(*r),
                            _ => None,
                        };
                        match got {
                            Some(r) => recs.push((t, r)),
                            None => part.unresolved.push(json!({"cell": cell, "source": path, "tile": abs,
                                "reason": format!("fworder tile merged into a neighbour's entry; {} interior holder(s) in the arrival build, record owner UNRESOLVED (no record; several holders with different records: the writer's room order is by room address)", holders.len())})),
                        }
                    }
                    for (tile, r) in recs {
                        part.preset_records.push(FloorRecord { tile: [rt[0] + tile[0], rt[1] + tile[1]], record: r });
                    }
                    part.preset_rooms.push(room);
                    dx += sx;
                    continue;
                }
                Some(Err(reason)) => part.unresolved.push(json!({"cell": cell, "source": path,
                    "reason": format!("floor writer input UNRESOLVED ({reason}); initial seed, 8x8 row-major list used")})),
                None => {}
            }
            if !room.floors.is_empty() {
                if room.floors.len() > 64 {
                    return Err(ferr(format!("preset room {cell:?}: more than 64 floors")));
                }
                if multi {
                    // One writer step per floor entry of every layer; the cell keeps the last rule match.
                    let list: Vec<_> = entries.iter().map(|(t, s, q, l)| (*t, *s, *q, l.as_str())).collect();
                    let recs = select(&list, seed, &biome)?;
                    let fin: HashMap<[i64; 2], [u32; 4]> = list.iter().map(|e| e.0).zip(recs).collect();
                    for f in &room.floors {
                        let r = fin.get(&f.tile).copied().unwrap_or([0; 4]);
                        check_expected(&f.mask_rules, r, biome.roles, cell, f.tile)?;
                        part.preset_records
                            .push(FloorRecord { tile: [rt[0] + f.tile[0], rt[1] + f.tile[1]], record: r });
                    }
                    part.preset_rooms.push(room);
                    dx += sx;
                    continue;
                }
                let recs = select(
                    &room
                        .floors
                        .iter()
                        .map(|f| (f.tile, f.style, f.sequence, f.candidate_sources[0].as_str()))
                        .collect::<Vec<_>>(),
                    seed,
                    &biome,
                )?;
                for (f, r) in room.floors.iter().zip(recs) {
                    check_expected(&f.mask_rules, r, biome.roles, cell, f.tile)?;
                    part.preset_records
                        .push(FloorRecord { tile: [rt[0] + f.tile[0], rt[1] + f.tile[1]], record: r });
                }
            }
            part.preset_rooms.push(room);
            dx += sx;
        }
        dz += sz;
    }
    Ok(part)
}

fn presets(
    layout: &Value,
    origin: [i64; 2],
    t: &FloorTables,
    reader: &mut FloorReader,
    out: &mut PieceFloors,
    only: Option<[i64; 2]>,
) -> Result<()> {
    let empty = Vec::new();
    let mut seeds: HashMap<[i64; 2], u64> = HashMap::new();
    for r in layout["presetRooms"].as_array().unwrap_or(&empty) {
        seeds.insert(
            super::layout::layout_preset_room_origin(r).ok_or_else(|| ferr("preset room origin"))?,
            r["initSeed"].as_u64().ok_or_else(|| ferr("preset initSeed"))?,
        );
    }
    let level_type = layout_level_type(layout)?;
    let level_id = layout.get("levelId").and_then(Value::as_i64).unwrap_or(0);
    let arrival = arrival_rooms(layout, level_type, level_id, &seeds, t, reader)?;
    for p in layout["tiles"].as_array().unwrap_or(&empty) {
        let lv = super::layout::layout_tile_origin(p).map_or(level_id, |o| level_at(layout, level_id, o));
        let part = preset_tile_one(p, level_type, lv, origin, &seeds, t, reader, only, &arrival)?;
        for (o, sz, key) in part.biomes {
            set_biome(out, o, sz, &key);
        }
        for (po, lo, size, overrides) in part.overrides {
            set_overrides(out, po, lo, size, &overrides);
        }
        out.preset_records.extend(part.preset_records);
        out.preset_rooms.extend(part.preset_rooms);
        out.unresolved.extend(part.unresolved);
    }
    Ok(())
}

fn build_dt1_floor_index(tiles: &[[i32; 4]]) -> HashMap<(i64, i64), (usize, bool)> {
    let mut idx: HashMap<(i64, i64), (usize, bool)> = HashMap::new();
    for q in tiles {
        if q[0] == 0 {
            let e = idx.entry((q[1] as i64, q[2] as i64)).or_insert((0, false));
            e.0 += 1;
            if q[3] > 0 {
                e.1 = true;
            }
        }
    }
    idx
}

#[cfg(test)]
mod floors_index_tests {
    use super::*;

    #[test]
    fn floors_dt1_index_matches_linear_exact() {
        assert!(crate::generation::floor_writer_room::floors_index_for(None));
        assert!(crate::generation::floor_writer_room::floors_index_for(Some("1")));
        assert!(!crate::generation::floor_writer_room::floors_index_for(Some("0")));
        let tiles = vec![
            [0, 3, 7, 0],
            [0, 3, 7, 2],
            [1, 3, 7, 5],
            [0, 4, 1, 0],
            [0, 9, 2, 1],
        ];
        let idx = build_dt1_floor_index(&tiles);
        for style in 0..10i64 {
            for seq in 0..10i64 {
                let hit = |x: &&[i32; 4]| x[0] == 0 && x[1] as i64 == style && x[2] as i64 == seq;
                let lin_n = tiles.iter().filter(hit).count();
                let lin_pos = tiles.iter().filter(hit).any(|x| x[3] > 0);
                let got = idx.get(&(style, seq)).copied();
                if lin_n == 0 {
                    assert_eq!(got, None);
                } else {
                    assert_eq!(got, Some((lin_n, lin_pos)));
                }
            }
        }
    }

    #[test]
    fn floor_cache_and_par_gates_and_preset_meta() {
        assert!(floor_cache_for(None));
        assert!(floor_cache_for(Some("1")));
        assert!(!floor_cache_for(Some("0")));
        assert!(!floor_cache_for(Some(" 0 ")));
        assert!(floors_par_for(None));
        assert!(floors_par_for(Some("1")));
        assert!(!floors_par_for(Some("0")));

        let full = json!({
            "biomeFilename": "data\\hd\\env\\biome\\expansion_town.json",
            "perTileBiomeOverrides": [{"tile": [0, 0]}],
            "specialTiles": {
                "data/global/tiles/act1/outdoors/stones.dt1": [{"name": "stones_29", "presetFilename": "data/hd/env/preset/act1/outdoors/cairn.json"}]
            },
            "entities": [{"name": "big_unused_tree"}]
        });
        let meta = PresetMeta::from_value(&full);
        assert_eq!(meta.biome_filename.as_deref(), Some("data/hd/env/biome/expansion_town.json"));
        assert!(meta.has_per_tile_overrides);
        assert_eq!(
            crate::generation::assembly::special_tile_preset(&meta.special_tiles, "data/global/tiles/act1/outdoors/stones.dt1", 29),
            crate::generation::assembly::special_tile_preset(&full, "data/global/tiles/act1/outdoors/stones.dt1", 29),
        );
        let empty = json!({"biomeFilename": "data/hd/env/biome/baal.json", "perTileBiomeOverrides": []});
        let meta2 = PresetMeta::from_value(&empty);
        assert_eq!(meta2.biome_filename.as_deref(), Some("data/hd/env/biome/baal.json"));
        assert!(!meta2.has_per_tile_overrides);
        assert!(meta2.special_tiles.is_null());
    }
}
