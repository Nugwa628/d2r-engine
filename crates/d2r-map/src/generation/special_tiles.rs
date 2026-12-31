//! The DT1 variant pick of preset
//! floor cells, written into the layout as `specialTilePicks` so the HD assembly (special preset) and the
//! static collision gate (the picked tile's own sub-tile flags) take the SAME pick.
//!
//! Rule (1.14d, diablo-2-recompilation `drlg/room-tiles.md` steps 3, 7b, 7c, 8 and 9, tagged [C] there). pick:
//! the current D2R preset-room tile build matches
//! it in the room re-seed (init seed, high 666), the room init seed (one level-seed roll, then one room roll), the
//! layer and row order (floor layers first, filler on layer 0, rows outer, columns inner, KillEdge), PickTile (key, 40
//! candidates, rarity sum, one draw, the walk, the (10, 0, 0) fallback) and the candidate order inside a key (newest
//! first). STATIC only, no in-game check. Still [C] 1.14d, not traced in D2R: the room's DT1 slot order and the bit-2
//! border path; the neighbour activation order that decides border draws is UNRESOLVED:
//! - Each preset room R re-seeds from its init seed (`Init(R.seed, R+0x04)`, the layout `presetRooms`
//!   `initSeed`). Only PickTile and Orient89Unit draw in the tile-build window of a type-2 room; the floor
//!   layers run first, so no Orient89Unit draw precedes a floor pick.
//! - PresetRoomTilesBuild: every floor layer f in DS1 order through RoomCellsBuild (filler on layer 0 when
//!   LvlPrest FillBlanks), rows outer `0..R.h + (ky ? 0 : 1)`, columns inner `0..R.w + (kx ? 0 : 1)`,
//!   KillEdge only on the instance's far edge. The room grid's border cells (row 0, row h, column 0,
//!   column w) are ORed with 0x84 (bit 2 and bit 7).
//! - RoomCellBuild for a floor cell: the blank floor (0, 30, 0/1) is hidden; bit 2 takes the bit-2 path
//!   (step 9); otherwise `cell & 0x2` picks `PickTile(R, 0, cell)`, and the filler picks key (0, 30, 0)
//!   for a cell inside R (exclusive) on layer 0.
//! - PickTile: the candidates of key (o, cell>>20 & 0x3F, cell>>8 & 0xFF) in R's DT1 list (LvlTypes files by
//!   the LvlPrest Dt1Mask, then Blank, InvisWal, Warp), files in slot order, newest index first, at most 40;
//!   total = wrapping sum of rarities; one `Range(total)` draw when total > 0 (even for one candidate); the
//!   walk `c = r + 1; while n > 1 && c > 0 { c -= rarity[i]; i += 1 }`, result `buf[i - 1]` (`buf[0]` for
//!   i = 0). No candidate: key (10, 0, 0) with no draw.
//! - The bit-2 path (STATIC): when no built neighbour room holds a matching entry at
//!   the cell, Bit2New runs PickTile on R (and the second face PickTile(4) after an orientation 3 wall; an
//!   orientation 10/11 wall outside R's rect is dropped with no draw). When a built neighbour holds one, the
//!   merge makes one unconditional seed step on R; a wall merge can add an orientation 3 entry on R (two more
//!   PickTiles) depending on the neighbour entry's orientation. Which neighbours are built first depends on the
//!   activation order, which is UNRESOLVED; [`BorderPolicy`] makes the choice explicit (default: no neighbour
//!   built).
//!
//! Only cells whose key has more than one candidate and a candidate listed in the HD preset's
//! `specialTiles` go to `specialTilePicks`: there the pick decides both what is drawn and what blocks.
//! pick: a preset variant cell without a special preset (`xrock.ds1`) gets a collision-only pick in
//! `variantTilePicks1150` (off: `D2R_VARIANT_PICKS=0`). genpick: generated (out) rooms get the same
//! collision-only picks from their own tile build ([`annotate_generated_rooms`]). Off switch: `D2R_SPECIAL_TILES=0` writes nothing (the tiles stay
//! closed and nothing is placed).
use super::assembly::{PresetFiles, special_tile_preset};
use super::collision::{Dt1Tile, parse_dt1_collision};
use super::ds1::{Ds1, LayerKind};
use super::excel::{ExcelTable, field};
use super::outdoor_official::Rng;
use d2r_assets::source::AssetSource;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;

/// The three files every room's DT1 list ends with (room-tiles step 2, [C]).
const FIXED_FILES: [&str; 3] = ["act1/outdoors/blank.dt1", "act1/barracks/inviswal.dt1", "act1/barracks/warp.dt1"];
/// The filler floor cell of RoomCellBuild (key (0, 30, 0); level 74 uses another, not Act I).
pub(crate) const FILLER_CELL: u32 = 0x01E0_0000;

#[derive(Debug)]
pub struct PickError(pub String);
impl std::fmt::Display for PickError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for PickError {}
type Result<T> = std::result::Result<T, PickError>;
fn perr(m: impl Into<String>) -> PickError {
    PickError(m.into())
}

/// `D2R_SPECIAL_TILES=0` turns the picks off.
pub fn enabled() -> bool {
    std::env::var("D2R_SPECIAL_TILES").map_or(true, |v| v.trim() != "0")
}

/// pick off switch: `D2R_VARIANT_PICKS=0` writes no collision-only picks (variant tiles without an HD
/// special preset, such as `xrock.ds1`, stay closed except their agreed sub-tiles).
pub const VARIANT_PICKS_ENV: &str = "D2R_VARIANT_PICKS";

/// pick: the collision-only picks are written (`D2R_VARIANT_PICKS` not `0`).
pub fn variant_picks_on() -> bool {
    std::env::var(VARIANT_PICKS_ENV).map_or(true, |v| v.trim() != "0")
}

/// Bit-2 path (room grid border cells) when no other rule is known. UNRESOLVED in D2R and order-dependent
/// in 1.14d (the neighbours already built).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BorderPolicy {
    /// HYPOTHESIS (default): no neighbour room holds an entry at the cell yet, so Bit2New picks on R.
    #[default]
    NoNeighbourBuilt,
    /// HYPOTHESIS: every neighbour is built and holds the entry, so the merge makes one seed step on R (static
    /// RE). A wall merge that can add an orientation 3 entry on R is UNRESOLVED (it depends on the neighbour
    /// entry's orientation).
    NeighbourBuilt,
    /// The caller resolved the merge against a known neighbour entry (STATIC),
    /// so the cell makes only the inline seed step on R here; a Bit2New on R that the merge adds is the caller's.
    Merged,
}

#[derive(Clone, Debug)]
struct PresetRow {
    dt1_mask: u32,
    kill_edge: bool,
    fill_blanks: bool,
    /// LvlPrest `AutoMap` (the preset level init builds every room at act load).
    automap: bool,
    /// LvlPrest `LevelId`.
    level: i64,
    /// audit_action: LvlPrest `Scan` (the map scan sets the rooms' warp-slot flags from the DS1).
    scan: bool,
    files: Vec<String>,
}

/// LvlTypes and LvlPrest columns the pick needs (installed tables).
#[derive(Clone, Debug)]
pub struct PickTables {
    /// LvlTypes Id -> `File 1..32` as given.
    lvltypes: HashMap<i64, Vec<String>>,
    presets: HashMap<i64, PresetRow>,
    /// Levels Id -> `Warp0..7` (LvlWarp ids, -1 none).
    level_warps: HashMap<i64, [i64; 8]>,
    /// Levels Id -> `LevelType` (`levels.txt`).
    level_types: HashMap<i64, i64>,
    /// LvlWarp Id -> `LitVersion` != 0.
    warp_lit: HashMap<i64, bool>,
}

impl PickTables {
    pub fn load(src: &mut dyn AssetSource) -> Result<Self> {
        let excel = |src: &mut dyn AssetSource, n: &str| -> Result<ExcelTable> {
            let a = src.read(&format!("data/global/excel/{n}")).map_err(|e| perr(format!("{n}: {e}")))?;
            ExcelTable::parse(a.bytes()).map_err(perr)
        };
        let num = |s: &str| s.trim().parse::<i64>().ok();
        let mut lvltypes = HashMap::new();
        for r in &excel(src, "lvltypes.txt")?.rows {
            if let Some(id) = num(field(r, "Id")) {
                lvltypes.insert(id, (1..=32).map(|i| field(r, &format!("File {i}")).to_string()).collect());
            }
        }
        let mut presets = HashMap::new();
        for r in &excel(src, "lvlprest.txt")?.rows {
            let Some(def) = num(field(r, "Def")) else { continue };
            presets.insert(
                def,
                PresetRow {
                    dt1_mask: num(field(r, "Dt1Mask")).unwrap_or(0) as u32,
                    kill_edge: num(field(r, "KillEdge")).unwrap_or(0) != 0,
                    fill_blanks: num(field(r, "FillBlanks")).unwrap_or(0) != 0,
                    automap: num(field(r, "AutoMap")).unwrap_or(0) != 0,
                    level: num(field(r, "LevelId")).unwrap_or(0),
                    scan: num(field(r, "Scan")).unwrap_or(0) != 0,
                    files: (1..=6).map(|i| field(r, &format!("File{i}")).to_string()).collect(),
                },
            );
        }
        let mut level_warps = HashMap::new();
        let mut level_types = HashMap::new();
        for r in &excel(src, "levels.txt")?.rows {
            if let Some(id) = num(field(r, "Id")) {
                let mut w = [-1i64; 8];
                for (i, v) in w.iter_mut().enumerate() {
                    *v = num(field(r, &format!("Warp{i}"))).unwrap_or(-1);
                }
                level_warps.insert(id, w);
                if id > 0 {
                    if let Some(lt) = num(field(r, "LevelType")) {
                        level_types.insert(id, lt);
                    }
                }
            }
        }
        let mut warp_lit = HashMap::new();
        for r in &excel(src, "lvlwarp.txt")?.rows {
            if let Some(id) = num(field(r, "Id")) {
                // Keep an unknown row distinct from a confirmed unlit warp.
                let Some(version) = num(field(r, "LitVersion")) else { continue };
                let lit = version != 0;
                *warp_lit.entry(id).or_insert(false) |= lit;
            }
        }
        Ok(Self { lvltypes, presets, level_warps, level_types, warp_lit })
    }

    /// room-tiles step 2 BuildDt1List for a preset room: the level type's files by the LvlPrest Dt1Mask,
    /// then the three fixed files, as `data/global/tiles/<lower>`.
    pub fn room_dt1_list(&self, level_type: i64, def: i64) -> Result<Vec<String>> {
        let mask = self.presets.get(&def).ok_or_else(|| perr(format!("LvlPrest has no Def {def}")))?.dt1_mask;
        self.mask_dt1_list(level_type, mask).map_err(|e| perr(format!("Def {def}: {}", e.0)))
    }

    /// LvlPrest `KillEdge`, `FillBlanks` and `File1..6` of a Def (the floor writer's room build).
    pub(crate) fn preset_flags(&self, def: i64) -> Option<(bool, bool, &[String])> {
        self.presets.get(&def).map(|r| (r.kill_edge, r.fill_blanks, r.files.as_slice()))
    }

    /// Per style 0..7 of an orientation 10/11 cell, whether its warp helpers make no draw: the
    /// level's `Warp<style>` is -1 (no warp tile list entry can match) or its LvlWarp row has `LitVersion` 0 (the
    /// helpers draw only for the lit tiles; STATIC). None for an unknown level.
    pub(crate) fn warp_quiet(&self, level_id: i64) -> Option<[bool; 8]> {
        // audit_action: level 0 (the Null row) means the layout gave no level (Act I joined layouts
        // carry no levelId): unknown, not the Null row's warps.
        if level_id <= 0 {
            return None;
        }
        let w = self.level_warps.get(&level_id)?;
        Some(w.map(|id| id < 0 || !self.warp_lit.get(&id).copied().unwrap_or(false)))
    }

    /// A known warp with no lit tiles. An absent slot or a missing row
    /// cannot establish that the marker has no collision contribution.
    pub(super) fn unlit_warp(&self, level: i64, slot: usize) -> Option<i64> {
        let id = *self.level_warps.get(&level)?.get(slot)?;
        (id >= 0 && self.warp_lit.get(&id) == Some(&false)).then_some(id)
    }

    /// audit_action: LvlPrest `Scan` of a Def (false for an unknown Def).
    pub(crate) fn preset_scan(&self, def: i64) -> bool {
        self.presets.get(&def).is_some_and(|r| r.scan)
    }

    /// LvlPrest `AutoMap` and `LevelId` of a Def.
    pub(crate) fn preset_automap(&self, def: i64) -> Option<(bool, i64)> {
        self.presets.get(&def).map(|r| (r.automap, r.level))
    }

    /// Resolve the `levels.txt` `(level_id, level_type)` that owns a preset tile's DT1 file list
    /// and warp tables. A joined multi-level plan carries one top-level `levelId`/`levelType` for
    /// its wilderness out-rooms while town and preset-level pieces belong to their own level.
    /// Precedence: explicit per-tile `levelId` / `levelType`, then `lvlprest.txt` `LevelId` (> 0)
    /// mapped through `levels.txt` `LevelType`, then the layout/region fallback.
    pub fn resolve_preset_level(
        &self,
        tile: &Value,
        def: i64,
        fallback_level_id: i64,
        fallback_level_type: i64,
    ) -> (i64, i64) {
        let explicit_lv = tile.get("levelId").and_then(Value::as_i64).filter(|&id| id > 0);
        let explicit_lt = tile.get("levelType").and_then(Value::as_i64);
        let preset_lv = self.presets.get(&def).map(|r| r.level).filter(|&id| id > 0);
        let lv = explicit_lv.or(preset_lv).unwrap_or(fallback_level_id);
        let lt = explicit_lt
            .or_else(|| (lv > 0).then(|| self.level_types.get(&lv).copied()).flatten())
            .unwrap_or(fallback_level_type);
        (lv, lt)
    }

    /// BuildDt1List for any room mask (a generated room's create-time mask).
    pub fn mask_dt1_list(&self, level_type: i64, mask: u32) -> Result<Vec<String>> {
        let files = self.lvltypes.get(&level_type).ok_or_else(|| perr(format!("LvlTypes has no Id {level_type}")))?;
        let mut out = Vec::new();
        for (i, f) in files.iter().enumerate() {
            if mask >> i & 1 != 0 {
                if f.is_empty() || f == "0" {
                    return Err(perr(format!("Dt1Mask bit {i} selects a \"0\" file (UNRESOLVED)")));
                }
                out.push(tiles_path(f));
            }
        }
        out.extend(FIXED_FILES.map(tiles_path));
        Ok(out)
    }
}

pub(crate) fn tiles_path(f: &str) -> String {
    format!("data/global/tiles/{}", f.replace('\\', "/").to_ascii_lowercase())
}

/// Parsed original files, shared by every piece of a reader.
#[derive(Default)]
pub struct PickReader {
    dt1: HashMap<String, Arc<Vec<Dt1Tile>>>,
    ds1: HashMap<String, Arc<Ds1>>,
    hd: HashMap<String, Arc<Value>>,
    dt1_indices: HashMap<Vec<String>, Arc<Dt1Index>>,
}

/// loadperf Report 73: O(1) indexed lookup for `pick_tile` (exact file order and reverse-tile
/// order capped at 40 entries per `(kind, style, sequence)` key). `D2R_PICK_TILE_INDEX=0`:
/// linear scan per cell, as before.
fn pick_tile_index_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PICK_TILE_INDEX").map_or(true, |v| v.trim() != "0"))
}

/// loadperf Report 79: zero-alloc indexed `pick_tile_indexed_raw` + hoisted `has_special`
/// check inside `annotate_layout` (`D2R_STONE_FAST=0`: legacy `Vec<Candidate>` per floor cell).
pub const STONE_FAST_ENV: &str = "D2R_STONE_FAST";
pub(crate) fn stone_fast_for(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}
pub(crate) fn stone_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| stone_fast_for(std::env::var(STONE_FAST_ENV).ok().as_deref()))
}

pub(crate) struct Dt1Index {
    by_key: HashMap<(i32, i32, i32), (Vec<(usize, usize)>, i32)>,
}

impl Dt1Index {
    fn build(list: &[(String, Arc<Vec<Dt1Tile>>)]) -> Self {
        let mut by_key: HashMap<(i32, i32, i32), (Vec<(usize, usize)>, i32)> = HashMap::new();
        for (fi, (_, tiles)) in list.iter().enumerate() {
            for (ti, t) in tiles.iter().enumerate().rev() {
                let entry = by_key.entry((t.kind, t.style, t.sequence)).or_insert_with(|| (Vec::new(), 0));
                if entry.0.len() < 40 {
                    entry.0.push((fi, ti));
                    entry.1 = entry.1.wrapping_add(t.rarity);
                }
            }
        }
        Self { by_key }
    }
}

/// loadperf Report 74: bounded process-wide immutable cache of parsed DT1 collision tiles,
/// DS1 floor records, and `Dt1Index` keyed by the active game-files mirror root, so cross-level
/// warps within an act (e.g. Harrogath 109 -> WSK 129, Act IV 103 -> 107) and `piece_gate` reuse
/// parsed immutable DT1/DS1 data in 0 ms. `D2R_PICK_CACHE=0`: per-call `PickReader` only.
pub const PICK_CACHE_ENV: &str = "D2R_PICK_CACHE";
fn pick_cache_on() -> bool {
    std::env::var(PICK_CACHE_ENV).map_or(true, |v| v.trim() != "0")
}
#[derive(Default)]
struct PickGlobalCache {
    root: Option<std::path::PathBuf>,
    dt1: HashMap<String, Arc<Vec<Dt1Tile>>>,
    ds1: HashMap<String, Arc<Ds1>>,
    indices: HashMap<Vec<String>, Arc<Dt1Index>>,
}
fn pick_global_cache() -> Option<(&'static std::sync::Mutex<PickGlobalCache>, std::path::PathBuf)> {
    if !pick_cache_on() {
        return None;
    }
    let root = d2r_assets::gamefiles::active()?.mirror().to_path_buf();
    static CACHE: std::sync::OnceLock<std::sync::Mutex<PickGlobalCache>> = std::sync::OnceLock::new();
    Some((CACHE.get_or_init(|| std::sync::Mutex::new(PickGlobalCache::default())), root))
}

impl PickReader {
    pub(crate) fn dt1_index(&mut self, list: &[(String, Arc<Vec<Dt1Tile>>)]) -> Arc<Dt1Index> {
        let key: Vec<String> = list.iter().map(|(p, _)| p.clone()).collect();
        if let Some(idx) = self.dt1_indices.get(&key) {
            return idx.clone();
        }
        if let Some((mtx, root)) = pick_global_cache() {
            if let Ok(guard) = mtx.lock() {
                if guard.root.as_ref() == Some(&root) {
                    if let Some(idx) = guard.indices.get(&key) {
                        self.dt1_indices.insert(key, idx.clone());
                        return idx.clone();
                    }
                }
            }
        }
        let idx = Arc::new(Dt1Index::build(list));
        if let Some((mtx, root)) = pick_global_cache() {
            if let Ok(mut guard) = mtx.lock() {
                if guard.root.as_ref() != Some(&root) {
                    *guard = PickGlobalCache { root: Some(root), ..Default::default() };
                }
                if guard.indices.len() >= 128 {
                    guard.indices.clear();
                }
                guard.indices.insert(key.clone(), idx.clone());
            }
        }
        self.dt1_indices.insert(key, idx.clone());
        idx
    }
    pub(crate) fn dt1(&mut self, src: &mut dyn AssetSource, path: &str) -> Result<Arc<Vec<Dt1Tile>>> {
        if let Some(v) = self.dt1.get(path) {
            return Ok(v.clone());
        }
        if let Some((mtx, root)) = pick_global_cache() {
            if let Ok(guard) = mtx.lock() {
                if guard.root.as_ref() == Some(&root) {
                    if let Some(v) = guard.dt1.get(path) {
                        self.dt1.insert(path.to_string(), v.clone());
                        return Ok(v.clone());
                    }
                }
            }
        }
        let a = src.read(path).map_err(|e| perr(format!("{path}: {e}")))?;
        let v = Arc::new(parse_dt1_collision(a.bytes()).map_err(|e| perr(format!("{path}: {}", e.0)))?);
        if let Some((mtx, root)) = pick_global_cache() {
            if let Ok(mut guard) = mtx.lock() {
                if guard.root.as_ref() != Some(&root) {
                    *guard = PickGlobalCache { root: Some(root), ..Default::default() };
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
    pub(crate) fn ds1(&mut self, src: &mut dyn AssetSource, path: &str) -> Result<Arc<Ds1>> {
        if let Some(v) = self.ds1.get(path) {
            return Ok(v.clone());
        }
        if let Some((mtx, root)) = pick_global_cache() {
            if let Ok(guard) = mtx.lock() {
                if guard.root.as_ref() == Some(&root) {
                    if let Some(v) = guard.ds1.get(path) {
                        self.ds1.insert(path.to_string(), v.clone());
                        return Ok(v.clone());
                    }
                }
            }
        }
        let a = src.read(path).map_err(|e| perr(format!("{path}: {e}")))?;
        let v = Arc::new(Ds1::parse(a.bytes()).map_err(|e| perr(format!("{path}: {e}")))?);
        if let Some((mtx, root)) = pick_global_cache() {
            if let Ok(mut guard) = mtx.lock() {
                if guard.root.as_ref() != Some(&root) {
                    *guard = PickGlobalCache { root: Some(root), ..Default::default() };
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
    fn hd(&mut self, src: &mut dyn AssetSource, path: &str) -> Arc<Value> {
        if let Some(v) = self.hd.get(path) {
            return v.clone();
        }
        if let Some(meta) = super::floors::get_preset_meta(path) {
            self.hd.insert(path.to_string(), meta.special_tiles.clone());
            return meta.special_tiles;
        }
        let parsed: Option<Value> = src.read(path).ok().and_then(|a| serde_json::from_slice(a.bytes()).ok());
        let v = match parsed {
            Some(val) => {
                let meta = super::floors::note_preset_meta(path, &val);
                meta.special_tiles
            }
            None => Arc::new(Value::Null),
        };
        self.hd.insert(path.to_string(), v.clone());
        v
    }
}

/// One candidate of a pick: DT1 list slot, file path and tile.
#[derive(Clone, Debug)]
pub(crate) struct Candidate<'a> {
    pub(crate) file: &'a str,
    pub(crate) tile: &'a Dt1Tile,
}

/// PickTile (room-tiles step 3, [C] in 1.14d). Returns the picked candidate (None: no candidate, key
/// (10, 0, 0) without a draw) and the candidate list.
pub(crate) fn pick_tile<'a>(list: &'a [(String, Arc<Vec<Dt1Tile>>)], o: i32, cell: u32, rng: &mut Rng) -> (Option<Candidate<'a>>, Vec<Candidate<'a>>) {
    let key = (o, (cell >> 20 & 0x3F) as i32, (cell >> 8 & 0xFF) as i32);
    let mut buf = Vec::new();
    'files: for (file, tiles) in list {
        for t in tiles.iter().rev() {
            if (t.kind, t.style, t.sequence) == key {
                buf.push(Candidate { file, tile: t });
                if buf.len() == 40 {
                    break 'files;
                }
            }
        }
    }
    if buf.is_empty() {
        return (None, buf);
    }
    let total = buf.iter().fold(0i32, |s, c| s.wrapping_add(c.tile.rarity));
    let r = if total > 0 { rng.range(total) } else { 0 };
    let (mut i, mut c) = (0usize, (r as i32).wrapping_add(1));
    if total != 0 {
        while buf.len() > 1 && c > 0 && i < buf.len() {
            c = c.wrapping_sub(buf[i].tile.rarity);
            i += 1;
        }
    }
    (Some(buf[if i != 0 { i - 1 } else { 0 }].clone()), buf)
}

/// loadperf Report 73: O(1) indexed `pick_tile` producing the exact same chosen candidate,
/// candidate order (capped at 40), and `Rng` draws as [`pick_tile`] with zero per-call scan or
/// temporary `Vec` allocation.
pub(crate) fn pick_tile_indexed_raw<'a, 'b>(
    list: &'a [(String, Arc<Vec<Dt1Tile>>)],
    index: &'b Dt1Index,
    o: i32,
    cell: u32,
    rng: &mut Rng,
) -> (Option<Candidate<'a>>, &'b [(usize, usize)]) {
    let key = (o, (cell >> 20 & 0x3F) as i32, (cell >> 8 & 0xFF) as i32);
    let Some((refs, total)) = index.by_key.get(&key) else {
        return (None, &[]);
    };
    if refs.is_empty() {
        return (None, &[]);
    }
    let total = *total;
    let r = if total > 0 { rng.range(total) } else { 0 };
    let (mut i, mut c) = (0usize, (r as i32).wrapping_add(1));
    if total != 0 {
        while refs.len() > 1 && c > 0 && i < refs.len() {
            let (fi, ti) = refs[i];
            c = c.wrapping_sub(list[fi].1[ti].rarity);
            i += 1;
        }
    }
    let (fi, ti) = refs[if i != 0 { i - 1 } else { 0 }];
    (Some(Candidate { file: &list[fi].0, tile: &list[fi].1[ti] }), refs.as_slice())
}

fn pick_tile_indexed<'a>(
    list: &'a [(String, Arc<Vec<Dt1Tile>>)],
    index: &Dt1Index,
    o: i32,
    cell: u32,
    rng: &mut Rng,
    need_cands: bool,
) -> (Option<Candidate<'a>>, Vec<Candidate<'a>>) {
    let (chosen, refs) = pick_tile_indexed_raw(list, index, o, cell, rng);
    if !need_cands || refs.is_empty() {
        return (chosen, Vec::new());
    }
    let cands = refs
        .iter()
        .map(|&(fi, ti)| Candidate { file: &list[fi].0, tile: &list[fi].1[ti] })
        .collect();
    (chosen, cands)
}

/// What [`annotate_layout`] did (for logs and tests).
#[derive(Clone, Debug, Default)]
pub struct PickReport {
    /// Picks written (cells with a variant choice).
    pub picks: usize,
    /// Of them, picks whose DT1 tile has an HD special preset.
    pub special: usize,
    /// pick: collision-only picks (`variantTilePicks1150`: no candidate has an HD special preset).
    pub collision_only: usize,
    /// PickTile draws made on preset room seeds.
    pub draws: u64,
    /// Rooms skipped, with the reason (no seed, DT1 list error, ...).
    pub skipped: Vec<Value>,
    /// Generated rooms whose tile build ran (their draws are in `draws`).
    pub generated_rooms: usize,
}

/// The `rule` of a written pick.
pub const PICK_RULE: &str = "PickTile on the room seed: the D2R preset tile build matches 1.14d (original behaviour); DT1 list = mask files then Blank, InvisWal, Warp in slot order (original behaviour); bit-2 border path by BorderPolicy (room activation order UNRESOLVED)";

// The Barricade farm's second floor references TempTile in its DS1, but
// the room mask omits it. The legacy room stamps the first (10,0,0) tile
// on a miss, without a rarity draw. Only the walkable Building edge has
// been verified. Do not apply this to walls, border links or other levels.
pub(super) const FARM_FALLBACK: &str = "farm-floor-fallback";

pub(super) fn farm_source(level: i64, def: i64, path: &str) -> bool {
    level == 112
        && def == 939
        && matches!(
            path,
            "data/global/tiles/expansion/siege/farm1.ds1" | "data/global/tiles/expansion/siege/farm1a.ds1"
        )
}

pub(super) fn farm_overlay(raw: u32) -> bool {
    // Hidden style 48 floor. The corner, side and end of the edge.
    matches!(raw, 0x8300_27c2 | 0x8300_26c2 | 0x8300_31c2)
}

fn farm_floor_fallback<'a>(list: &'a [(String, Arc<Vec<Dt1Tile>>)], index: &Dt1Index, base: u32, raw: u32) -> Option<Candidate<'a>> {
    if !farm_overlay(raw) || base & !0xff00 != 0x1070_00c2 {
        return None;
    }
    let head = |key| {
        let &(fi, ti) = index.by_key.get(&key)?.0.first()?;
        Some(Candidate { file: &list[fi].0, tile: &list[fi].1[ti] })
    };
    if head((0, 48, ((raw >> 8) & 255) as i32)).is_some() {
        return None;
    }
    let floor = head((0, 7, ((base >> 8) & 255) as i32))?;
    let fallback = head((10, 0, 0))?;
    (floor.file == "data/global/tiles/expansion/siege/building.dt1"
        && floor.tile.flags == [0; 25]
        && fallback.file == "data/global/tiles/act1/barracks/warp.dt1"
        && fallback.tile.flags == [0; 25])
        .then_some(fallback)
}

// The Colossal Summit retains the hidden wall word of the Arreat Summit
// exit with orientation zero. Only its collision lookup can use the room
// fallback. It does not create a warp, a render tile or a random draw.
pub(super) const SUMMIT_FALLBACK: &str = "summit-wall-fallback";
pub(super) const SUMMIT_MARKER: u32 = 0x8010_1681;

pub(super) fn summit_source(level: i64, def: i64, path: &str) -> bool {
    level == 137 && def == 1091 && path == "data/global/tiles/garden/colossalsummit/colossalsummit.ds1"
}

fn summit_wall_fallback<'a>(
    d: &Ds1,
    list: &'a [(String, Arc<Vec<Dt1Tile>>)],
    index: &Dt1Index,
) -> Option<([i64; 2], Candidate<'a>)> {
    if (d.width, d.height) != (21, 29) || index.by_key.contains_key(&(0, 1, 22)) {
        return None;
    }
    let mut markers = d.layer(LayerKind::Wall, 2)?.values.iter().enumerate().filter(|(_, v)| **v == SUMMIT_MARKER);
    let (i, _) = markers.next()?;
    if markers.next().is_some()
        || *d.layer(LayerKind::Wall, 3)?.values.get(i)? != 0
        || *d.layer(LayerKind::Wall, 0)?.values.get(i)? != 0x0190_0181
        || *d.layer(LayerKind::Wall, 1)?.values.get(i)? != 3
        || *d.layer(LayerKind::Floor, 0)?.values.get(i)? != 0x0160_07c2 {
        return None;
    }
    let &(fi, ti) = index.by_key.get(&(10, 0, 0))?.0.first()?;
    let (file, tiles) = &list[fi];
    let tile = &tiles[ti];
    let w = d.width as usize;
    (file == "data/global/tiles/act1/barracks/warp.dt1" && tile.flags == [0; 25])
        .then_some(([(i % w) as i64, (i / w) as i64], Candidate { file, tile }))
}

struct TilePickOut {
    apply: bool,
    picks: Vec<Value>,
    collision_picks: Vec<Value>,
    special: usize,
    draws: u64,
    skipped: Vec<Value>,
}

#[allow(clippy::too_many_arguments)]
fn annotate_preset_tile(
    t: &Value,
    level_id: i64,
    level_type: i64,
    seeds: &HashMap<[i64; 2], u32>,
    tables: &PickTables,
    presets: &PresetFiles,
    reader: &mut PickReader,
    src: &mut dyn AssetSource,
    policy: BorderPolicy,
) -> Result<TilePickOut> {
    let mut out = TilePickOut {
        apply: false,
        picks: Vec::new(),
        collision_picks: Vec::new(),
        special: 0,
        draws: 0,
        skipped: Vec::new(),
    };
    let (Some(def), Some(fi)) = (t["def"].as_i64(), t["fileIndex"].as_i64()) else { return Ok(out) };
    let Some(row) = tables.presets.get(&def) else { return Ok(out) };
    let Some(f) = usize::try_from(fi).ok().and_then(|i| row.files.get(i)).filter(|f| !f.is_empty() && *f != "0") else { return Ok(out) };
    let Some(po) = super::layout::layout_tile_origin(t) else { return Ok(out) };
    let ds1_path = tiles_path(f);
    let d = reader.ds1(src, &ds1_path)?;
    let (gw, ps) = (d.width as i64, [d.width as i64 - 1, d.height as i64 - 1]);
    let single = t["singleRoom"].as_bool().unwrap_or(false);
    let hd = presets.hd_preset(def, fi).map(|p| reader.hd(src, &p)).unwrap_or_default();
    let mut rooms = Vec::new();
    if single {
        rooms.push([0, 0, ps[0], ps[1]]);
    } else {
        for y0 in (0..ps[1]).step_by(8) {
            for x0 in (0..ps[0]).step_by(8) {
                rooms.push([x0, y0, (ps[0] - x0).min(8), (ps[1] - y0).min(8)]);
            }
        }
    }
    let (tile_level, tile_level_type) = tables.resolve_preset_level(t, def, level_id, level_type);
    let list: Vec<(String, Arc<Vec<Dt1Tile>>)> = match tables.room_dt1_list(tile_level_type, def) {
        Ok(l) => l.into_iter().map(|p| reader.dt1(src, &p).map(|v| (p, v))).collect::<Result<_>>()?,
        Err(e) => {
            out.skipped.push(json!({"def": def, "source": ds1_path, "reason": e.0}));
            return Ok(out);
        }
    };
    let dt1_idx = pick_tile_index_on().then(|| reader.dt1_index(&list));
    let fast_stone = stone_fast_on() && dt1_idx.is_some();
    let has_special = hd["specialTiles"].as_object().is_some_and(|o| !o.is_empty());
    let farm_index = (tile_level_type == 31 && farm_source(tile_level, def, &ds1_path)
        && ps == [8, 8] && !has_special && variant_picks_on())
        .then(|| dt1_idx.clone().unwrap_or_else(|| reader.dt1_index(&list)));
    let pick_fn = |o: i32, cell: u32, rng: &mut Rng, need_cands: bool| -> (Option<Candidate<'_>>, Vec<Candidate<'_>>) {
        match &dt1_idx {
            Some(idx) => pick_tile_indexed(&list, idx, o, cell, rng, need_cands),
            None => pick_tile(&list, o, cell, rng),
        }
    };
    let floors: Vec<&Vec<u32>> = d.layers.iter().filter(|l| l.kind == LayerKind::Floor).map(|l| &l.values).collect();
    let summit = if tile_level_type == 31 && summit_source(tile_level, def, &ds1_path) && variant_picks_on() {
        let idx = dt1_idx.clone().unwrap_or_else(|| reader.dt1_index(&list));
        summit_wall_fallback(&d, &list, &idx)
    } else {
        None
    };
    for [rx, ry, w, h] in rooms {
        let Some(&seed) = seeds.get(&[po[0] + rx, po[1] + ry]) else {
            out.skipped.push(json!({"def": def, "source": ds1_path, "room": [rx, ry], "reason": "no preset room init seed"}));
            continue;
        };
        let mut rng = Rng::init(seed);
        if let Some(([x, z], chosen)) = &summit {
            if rx < *x && *x < rx + w && ry < *z && *z < ry + h {
                out.collision_picks.push(json!({
                    "tile": [x, z], "layer": 2, "dt1": chosen.file, "index": chosen.tile.index,
                    "room": [rx, ry], "drawsBefore": rng.draws, "via": SUMMIT_FALLBACK,
                    "candidates": 0, "collisionOnly": true,
                }));
            }
        }
        let kx = row.kill_edge && rx + w == ps[0];
        let ky = row.kill_edge && ry + h == ps[1];
        for (f, values) in floors.iter().enumerate() {
            let filler = f == 0 && row.fill_blanks;
            for j in 0..h + if ky { 0 } else { 1 } {
                for i in 0..w + if kx { 0 } else { 1 } {
                    let (x, z) = (rx + i, ry + j);
                    let Some(&raw) = values.get((z * gw + x) as usize) else { continue };
                    let border = i == 0 || i == w || j == 0 || j == h;
                    let inside = i < w && j < h;
                    if let Some(idx) = farm_index.as_deref().filter(|_| f == 1 && inside && !border) {
                        let base = floors[0].get((z * gw + x) as usize).copied().unwrap_or_default();
                        if let Some(chosen) = farm_floor_fallback(&list, idx, base, raw) {
                            out.collision_picks.push(json!({
                                "tile": [x, z], "layer": f, "dt1": chosen.file, "index": chosen.tile.index,
                                "room": [rx, ry], "drawsBefore": rng.draws, "via": FARM_FALLBACK,
                                "candidates": 0, "collisionOnly": true,
                            }));
                        }
                    }
                    let mut cell = if border { raw | 0x84 } else { raw };
                    let (m, s) = (cell >> 20 & 0x3F, cell >> 8 & 0xFF);
                    let hidden = m == 30 && s <= 1;
                    if hidden {
                        cell |= 0x8000_0000;
                    }
                    let before = rng.draws;
                    let mut via = "floor";
                    let bit2 = cell & 0x4 != 0 && (cell & 0x3 != 0 || (cell & 0x0800_0000 != 0 && !hidden));
                    if fast_stone {
                        let idx = dt1_idx.as_deref().unwrap();
                        let mut pick_raw: Option<(Option<Candidate<'_>>, &[(usize, usize)])> = None;
                        if bit2 {
                            via = "bit2-new";
                            if policy == BorderPolicy::NoNeighbourBuilt {
                                let o = if cell & 0x2 != 0 || cell & 0x1 != 0 { 0 } else { 13 };
                                let c = if cell & 0x2 != 0 && hidden { cell & !0x80 } else { cell };
                                let p = pick_tile_indexed_raw(&list, idx, o, c, &mut rng);
                                if cell & 0x2 != 0 {
                                    pick_raw = Some(p);
                                }
                            } else {
                                rng.step();
                            }
                        } else {
                            if cell & 0x2 != 0 {
                                pick_raw = Some(pick_tile_indexed_raw(&list, idx, 0, cell, &mut rng));
                            } else if filler && inside {
                                pick_tile_indexed_raw(&list, idx, 0, FILLER_CELL, &mut rng);
                            }
                            if cell & 0x1 != 0 {
                                pick_tile_indexed_raw(&list, idx, 0, cell, &mut rng);
                            }
                            if cell & 0x0800_0000 != 0 {
                                pick_tile_indexed_raw(&list, idx, 13, cell, &mut rng);
                            }
                        }
                        let Some((Some(chosen), refs)) = pick_raw else { continue };
                        if !inside || refs.len() < 2 {
                            continue;
                        }
                        let listed = has_special
                            && refs.iter().any(|&(fi, ti)| special_tile_preset(&hd, &list[fi].0, list[fi].1[ti].index as i64).is_some());
                        if !listed {
                            let first_flags = list[refs[0].0].1[refs[0].1].flags;
                            let differ = refs[1..].iter().any(|&(fi, ti)| list[fi].1[ti].flags != first_flags);
                            if differ && variant_picks_on() {
                                out.collision_picks.push(json!({
                                    "tile": [x, z], "layer": f, "dt1": chosen.file, "index": chosen.tile.index,
                                    "room": [rx, ry], "drawsBefore": before, "via": via,
                                    "candidates": refs.len(), "rule": PICK_RULE, "collisionOnly": true,
                                }));
                            }
                            continue;
                        }
                        let special = special_tile_preset(&hd, chosen.file, chosen.tile.index as i64);
                        out.special += usize::from(special.is_some());
                        out.picks.push(json!({
                            "tile": [x, z], "layer": f, "dt1": chosen.file, "index": chosen.tile.index,
                            "room": [rx, ry], "drawsBefore": before, "via": via,
                            "candidates": refs.len(), "rule": PICK_RULE,
                        }));
                        continue;
                    }
                    let mut pick = None;
                    if bit2 {
                        via = "bit2-new";
                        if policy == BorderPolicy::NoNeighbourBuilt {
                            let o = if cell & 0x2 != 0 || cell & 0x1 != 0 { 0 } else { 13 };
                            let c = if cell & 0x2 != 0 && hidden { cell & !0x80 } else { cell };
                            let want = cell & 0x2 != 0 && inside;
                            let p = pick_fn(o, c, &mut rng, want);
                            if cell & 0x2 != 0 {
                                pick = Some(p);
                            }
                        } else {
                            rng.step();
                        }
                    } else {
                        if cell & 0x2 != 0 {
                            pick = Some(pick_fn(0, cell, &mut rng, inside));
                        } else if filler && inside {
                            pick_fn(0, FILLER_CELL, &mut rng, false);
                        }
                        if cell & 0x1 != 0 {
                            pick_fn(0, cell, &mut rng, false);
                        }
                        if cell & 0x0800_0000 != 0 {
                            pick_fn(13, cell, &mut rng, false);
                        }
                    }
                    let Some((Some(chosen), cands)) = pick else { continue };
                    if !inside {
                        continue;
                    }
                    let listed = cands.iter().any(|c| special_tile_preset(&hd, c.file, c.tile.index as i64).is_some());
                    if cands.len() < 2 {
                        continue;
                    }
                    if !listed {
                        let differ = cands.iter().any(|c| c.tile.flags != cands[0].tile.flags);
                        if differ && variant_picks_on() {
                            out.collision_picks.push(json!({
                                "tile": [x, z], "layer": f, "dt1": chosen.file, "index": chosen.tile.index,
                                "room": [rx, ry], "drawsBefore": before, "via": via,
                                "candidates": cands.len(), "rule": PICK_RULE, "collisionOnly": true,
                            }));
                        }
                        continue;
                    }
                    let special = special_tile_preset(&hd, chosen.file, chosen.tile.index as i64);
                    out.special += usize::from(special.is_some());
                    out.picks.push(json!({
                        "tile": [x, z], "layer": f, "dt1": chosen.file, "index": chosen.tile.index,
                        "room": [rx, ry], "drawsBefore": before, "via": via,
                        "candidates": cands.len(), "rule": PICK_RULE,
                    }));
                }
            }
        }
        out.draws += rng.draws;
    }
    out.apply = true;
    Ok(out)
}

fn apply_tile_pick_out(t: &mut Value, out: TilePickOut, report: &mut PickReport) {
    report.skipped.extend(out.skipped);
    if !out.apply {
        return;
    }
    report.special += out.special;
    report.draws += out.draws;
    report.picks += out.picks.len() + out.collision_picks.len();
    report.collision_only += out.collision_picks.len();
    for (key, v) in [("specialTilePicks", out.picks), ("variantTilePicks1150", out.collision_picks)] {
        if v.is_empty() {
            if let Some(o) = t.as_object_mut() {
                o.remove(key);
            }
        } else {
            t[key] = Value::Array(v);
        }
    }
}

/// Writes `specialTilePicks` (and pick `variantTilePicks1150`, collision only) into every preset entry of `layout["tiles"]` (layout coordinates, any piece
/// index: the picks are preset-local). Existing picks are replaced. Does nothing when [`enabled`] is false.
pub fn annotate_layout(
    layout: &mut Value,
    tables: &PickTables,
    presets: &PresetFiles,
    reader: &mut PickReader,
    src: &mut dyn AssetSource,
    policy: BorderPolicy,
) -> Result<PickReport> {
    let mut report = PickReport::default();
    if !enabled() {
        return Ok(report);
    }
    let level_type = layout["levelType"].as_i64().unwrap_or(2);
    let level_id = layout["levelId"].as_i64().unwrap_or(0);
    annotate_generated_rooms(layout, tables, reader, src, policy, &mut report)?;
    let mut seeds: HashMap<[i64; 2], u32> = HashMap::new();
    for r in layout["presetRooms"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        if let (Some(o), Some(s)) = (super::layout::layout_preset_room_origin(r), r["initSeed"].as_u64()) {
            seeds.insert(o, s as u32);
        }
    }
    let Some(tiles) = layout.get_mut("tiles").and_then(Value::as_array_mut) else {
        return Ok(report);
    };
    for t in tiles.iter_mut() {
        let out = annotate_preset_tile(t, level_id, level_type, &seeds, tables, presets, reader, src, policy)?;
        apply_tile_pick_out(t, out, &mut report);
    }
    Ok(report)
}

/// loadperf Report 80: parallel per-tile variant of [`annotate_layout`] using a thread-safe
/// source factory. Applies each tile's picks and merges `PickReport` in exact tile order so output
/// is bit-for-bit identical to [`annotate_layout`]. `D2R_FLOORS_PAR=0`: serial.
pub fn annotate_layout_par<F>(
    layout: &mut Value,
    tables: &PickTables,
    presets: &PresetFiles,
    reader: &mut PickReader,
    src: &mut dyn AssetSource,
    make_source: &F,
    policy: BorderPolicy,
) -> Result<PickReport>
where
    F: Fn() -> Result<Box<dyn AssetSource + Send>> + Sync,
{
    let mut report = PickReport::default();
    if !enabled() {
        return Ok(report);
    }
    let level_type = layout["levelType"].as_i64().unwrap_or(2);
    let level_id = layout["levelId"].as_i64().unwrap_or(0);
    annotate_generated_rooms(layout, tables, reader, src, policy, &mut report)?;
    let mut seeds: HashMap<[i64; 2], u32> = HashMap::new();
    for r in layout["presetRooms"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        if let (Some(o), Some(s)) = (super::layout::layout_preset_room_origin(r), r["initSeed"].as_u64()) {
            seeds.insert(o, s as u32);
        }
    }
    let Some(tiles) = layout.get_mut("tiles").and_then(Value::as_array_mut) else {
        return Ok(report);
    };
    if !super::floors::floors_par_on() || tiles.len() < 8 {
        for t in tiles.iter_mut() {
            let out = annotate_preset_tile(t, level_id, level_type, &seeds, tables, presets, reader, src, policy)?;
            apply_tile_pick_out(t, out, &mut report);
        }
        return Ok(report);
    }
    let cpus = std::thread::available_parallelism().map(usize::from).unwrap_or(4);
    let threads = cpus.clamp(2, 4).min(tiles.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<std::sync::Mutex<Option<Result<TilePickOut>>>> =
        (0..tiles.len()).map(|_| std::sync::Mutex::new(None)).collect();
    {
        let tiles_ref: &[Value] = tiles;
        std::thread::scope(|scope| {
            let mut workers = Vec::with_capacity(threads - 1);
            for _ in 1..threads {
                let next = &next;
                let results = &results;
                let seeds = &seeds;
                let h = std::thread::Builder::new().name("stone par".into()).spawn_scoped(scope, move || {
                    let mut wsrc = match make_source() {
                        Ok(s) => s,
                        Err(e) => {
                            while let Some(slot) = results.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                                *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(Err(perr(e.0.clone())));
                            }
                            return;
                        }
                    };
                    let mut wreader = PickReader::default();
                    loop {
                        let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(t) = tiles_ref.get(idx) else { break };
                        let r = annotate_preset_tile(t, level_id, level_type, seeds, tables, presets, &mut wreader, &mut *wsrc, policy);
                        *results[idx].lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
                    }
                });
                if let Ok(h) = h {
                    workers.push(h);
                }
            }
            loop {
                let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(t) = tiles_ref.get(idx) else { break };
                let r = annotate_preset_tile(t, level_id, level_type, &seeds, tables, presets, reader, src, policy);
                *results[idx].lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
            }
            for w in workers {
                let _ = w.join();
            }
        });
    }
    for (t, slot) in tiles.iter_mut().zip(results) {
        let out = slot.into_inner().unwrap_or_else(|p| p.into_inner()).ok_or_else(|| perr("parallel tile pick missing"))??;
        apply_tile_pick_out(t, out, &mut report);
    }
    Ok(report)
}

/// Levels of the D2R orientation 8/9 unit table (generated-room build). In these levels a cell of
/// orientation 8 or 9 can draw on the room seed (a 1 in 3 unit roll); the table's entry match is not ported, so such a
/// room is skipped as UNRESOLVED. No Act I level is in it.
const ORIENT89_LEVELS: [i64; 36] = [
    26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 66, 67,
    68, 69, 70, 71, 72, 109, 111, 117,
];

/// A floor PickTile made by one cell: the pick, its candidates and the path (`floor` or `bit2-new`).
pub(crate) type FloorPick<'a> = (Option<Candidate<'a>>, Vec<Candidate<'a>>, &'static str);

/// The border merge's orientation row by cell orientation 0..19 (STATIC): -1 keeps the
/// cell's orientation, -2 ends the merge, a row index >= 0 takes the merged orientation from a row that can give 3
/// (an orientation 3 entry added on R) depending on the neighbour entry's orientation.
pub(crate) const BORDER_MERGE_ROW: [i8; 20] = [-1, 0, 1, 2, -1, 3, 4, 5, -2, -2, -1, -1, -1, -2, -1, -1, -1, -1, -1, -1];

/// Merged orientation table (int32, read as `[row * 7 + entry orientation]` for entry
/// orientation 0..=7, so index 42 is the dword after the 6 rows; STATIC).
pub(crate) const BORDER_MERGE_E: [i8; 43] = [
    1, 1, 3, 3, 4, 1, 3, //
    1, 1, 2, 3, 4, 3, 2, //
    2, 3, 3, 3, 4, 3, 3, //
    3, 1, 3, 3, 4, 5, 6, //
    1, 3, 2, 3, 4, 3, 6, //
    2, 1, 2, 3, 4, 1, 2, //
    7,
];

/// RoomCellBuild of one cell value `raw` with orientation `o` (STATIC, D2R; no in-game check). `inside`:
/// the cell lies in the room's rect (local x < w and y < h). Returns
/// the floor PickTile (Some when the cell made one) or the reason the draw sequence is not known. Draws:
/// PickTile for the floor bit (o 0), the wall bit (o, then o 4 after o 3) and the shadow bit 27 (o 13); a
/// border cell (bit 2) takes only the bit-2 path: Bit2New under [`BorderPolicy::NoNeighbourBuilt`] (the same
/// PickTiles; an o 10/11 wall outside the rect is dropped with no draw), one seed step under
/// [`BorderPolicy::NeighbourBuilt`] (a wall merge that can add an o 3 entry is UNRESOLVED); orientation 10/11 with
/// style >= 8 is skipped; the blank floor (o 0, style 30, sequence <= 1) is hidden.
#[cfg_attr(not(test), allow(dead_code))] // the unit tests' reference path
pub(crate) fn room_cell_build<'a>(
    list: &'a [(String, Arc<Vec<Dt1Tile>>)],
    o: i32,
    raw: u32,
    level_id: i64,
    inside: bool,
    policy: BorderPolicy,
    rng: &mut Rng,
) -> std::result::Result<Option<FloorPick<'a>>, String> {
    room_cell_build_with(list, None, o, raw, level_id, inside, policy, false, rng)
}

/// loadperf Report 79: indexed zero-allocation variant of `room_cell_build` for callers
/// (`floor_writer_room::preset_room_writer`) that only need the chosen candidate and `via`
/// tag without allocating `Vec<Candidate>` per floor tile.
#[allow(clippy::too_many_arguments)]
pub(crate) fn room_cell_build_indexed_nocands<'a>(
    list: &'a [(String, Arc<Vec<Dt1Tile>>)],
    index: &Dt1Index,
    o: i32,
    raw: u32,
    level_id: i64,
    inside: bool,
    policy: BorderPolicy,
    warp_quiet: bool,
    rng: &mut Rng,
) -> std::result::Result<Option<(Option<Candidate<'a>>, &'static str)>, String> {
    let (m, s) = (raw >> 20 & 0x3F, raw >> 8 & 0xFF);
    if (o == 10 || o == 11) && m >= 8 {
        return Ok(None);
    }
    let mut cell = raw;
    let blank = o == 0 && m == 30 && s <= 1;
    if blank {
        cell |= 0x8000_0000;
    }
    let orient89 = |o: i32| (o == 8 || o == 9) && ORIENT89_LEVELS.contains(&level_id);
    if cell & 0x8000_0000 != 0 {
        match o {
            8 | 9 if orient89(o) && !matches!(level_id, 111 | 112 | 116) => {
                return Err(format!("hidden orientation {o} cell in level {level_id} (orientation 8/9 unit roll not ported)"));
            }
            8 | 9 => return Ok(None),
            // (warp tile unit, no draw) and: draws only for a lit warp held by the room
            // (the caller does those picks and passes `warp_quiet`).
            10 | 11 if warp_quiet => return Ok(None),
            10 | 11 => return Err(format!("hidden orientation {o} cell (its helpers are not traced for draws)")),
            _ => {}
        }
    }
    if cell & 0x4 != 0 {
        let shadow = cell & 0x8800_0000 == 0x0800_0000;
        if cell & 0x3 == 0 && !shadow {
            return Ok(None);
        }
        let (po, c) = if cell & 0x2 != 0 {
            (0, if blank { cell & !0x80 } else { cell })
        } else if cell & 0x1 != 0 {
            (o, cell)
        } else {
            (13, cell)
        };
        let wall = cell & 0x2 == 0 && cell & 0x1 != 0;
        if wall && orient89(o) {
            return Err(format!("border orientation {o} wall in level {level_id} (orientation 8/9 unit roll not ported)"));
        }
        if policy == BorderPolicy::Merged {
            rng.step();
            return Ok(None);
        }
        if policy == BorderPolicy::NeighbourBuilt {
            let row = usize::try_from(po).ok().and_then(|i| BORDER_MERGE_ROW.get(i)).copied().unwrap_or(-1);
            if wall && (po == 3 || (c & 0x80 == 0 && row >= 0)) {
                return Err(format!("border merge of an orientation {po} wall (an orientation 3 entry on the room depends on the neighbour entry's orientation)"));
            }
            rng.step();
            return Ok(None);
        }
        if wall && (po == 10 || po == 11) {
            if !inside {
                return Ok(None);
            }
            if !warp_quiet {
                return Err(format!("border orientation {po} wall (its helper is not traced for draws)"));
            }
        }
        let (p, _) = pick_tile_indexed_raw(list, index, po, c, rng);
        if wall && po == 3 {
            pick_tile_indexed_raw(list, index, 4, c, rng);
        }
        return Ok((cell & 0x2 != 0).then_some((p, "bit2-new")));
    }
    let mut floor = None;
    if cell & 0x2 != 0 {
        let (p, _) = pick_tile_indexed_raw(list, index, 0, cell, rng);
        floor = Some((p, "floor"));
    }
    if cell & 0x1 != 0 {
        if orient89(o) {
            return Err(format!("orientation {o} wall in level {level_id} (orientation 8/9 unit roll not ported)"));
        }
        // after the pick: the warp tile unit (no draw), and a second pick only for a lit warp.
        if (o == 10 || o == 11) && !warp_quiet {
            return Err(format!("orientation {o} wall (its helper is not traced for draws)"));
        }
        pick_tile_indexed_raw(list, index, o, cell, rng);
        if o == 3 {
            pick_tile_indexed_raw(list, index, 4, cell, rng);
        }
    }
    if cell & 0x0800_0000 != 0 {
        pick_tile_indexed_raw(list, index, 13, cell, rng);
    }
    Ok(floor)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn room_cell_build_with<'a>(
    list: &'a [(String, Arc<Vec<Dt1Tile>>)],
    index: Option<&Dt1Index>,
    o: i32,
    raw: u32,
    level_id: i64,
    inside: bool,
    policy: BorderPolicy,
    warp_quiet: bool,
    rng: &mut Rng,
) -> std::result::Result<Option<FloorPick<'a>>, String> {
    let pick_fn = |o: i32, cell: u32, rng: &mut Rng, need_cands: bool| -> (Option<Candidate<'a>>, Vec<Candidate<'a>>) {
        match index {
            Some(idx) => pick_tile_indexed(list, idx, o, cell, rng, need_cands),
            None => pick_tile(list, o, cell, rng),
        }
    };
    let (m, s) = (raw >> 20 & 0x3F, raw >> 8 & 0xFF);
    if (o == 10 || o == 11) && m >= 8 {
        return Ok(None);
    }
    let mut cell = raw;
    let blank = o == 0 && m == 30 && s <= 1;
    if blank {
        cell |= 0x8000_0000;
    }
    let orient89 = |o: i32| (o == 8 || o == 9) && ORIENT89_LEVELS.contains(&level_id);
    if cell & 0x8000_0000 != 0 {
        match o {
            8 | 9 if orient89(o) && !matches!(level_id, 111 | 112 | 116) => {
                return Err(format!("hidden orientation {o} cell in level {level_id} (orientation 8/9 unit roll not ported)"));
            }
            8 | 9 => return Ok(None),
            // (warp tile unit, no draw) and: draws only for a lit warp held by the room
            // (the caller does those picks and passes `warp_quiet`).
            10 | 11 if warp_quiet => return Ok(None),
            10 | 11 => return Err(format!("hidden orientation {o} cell (its helpers are not traced for draws)")),
            _ => {}
        }
    }
    if cell & 0x4 != 0 {
        let shadow = cell & 0x8800_0000 == 0x0800_0000;
        if cell & 0x3 == 0 && !shadow {
            return Ok(None);
        }
        let (po, c) = if cell & 0x2 != 0 {
            (0, if blank { cell & !0x80 } else { cell })
        } else if cell & 0x1 != 0 {
            (o, cell)
        } else {
            (13, cell)
        };
        let wall = cell & 0x2 == 0 && cell & 0x1 != 0;
        if wall && orient89(o) {
            return Err(format!("border orientation {o} wall in level {level_id} (orientation 8/9 unit roll not ported)"));
        }
        if policy == BorderPolicy::Merged {
            rng.step();
            return Ok(None);
        }
        if policy == BorderPolicy::NeighbourBuilt {
            let row = usize::try_from(po).ok().and_then(|i| BORDER_MERGE_ROW.get(i)).copied().unwrap_or(-1);
            if wall && (po == 3 || (c & 0x80 == 0 && row >= 0)) {
                return Err(format!("border merge of an orientation {po} wall (an orientation 3 entry on the room depends on the neighbour entry's orientation)"));
            }
            rng.step();
            return Ok(None);
        }
        if wall && (po == 10 || po == 11) {
            if !inside {
                return Ok(None);
            }
            if !warp_quiet {
                return Err(format!("border orientation {po} wall (its helper is not traced for draws)"));
            }
        }
        let (p, cands) = pick_fn(po, c, rng, cell & 0x2 != 0 && inside);
        if wall && po == 3 {
            pick_fn(4, c, rng, false);
        }
        return Ok((cell & 0x2 != 0).then_some((p, cands, "bit2-new")));
    }
    let mut floor = None;
    if cell & 0x2 != 0 {
        let (p, cands) = pick_fn(0, cell, rng, inside);
        floor = Some((p, cands, "floor"));
    }
    if cell & 0x1 != 0 {
        if orient89(o) {
            return Err(format!("orientation {o} wall in level {level_id} (orientation 8/9 unit roll not ported)"));
        }
        // after the pick: the warp tile unit (no draw), and a second pick only for a lit warp.
        if (o == 10 || o == 11) && !warp_quiet {
            return Err(format!("orientation {o} wall (its helper is not traced for draws)"));
        }
        pick_fn(o, cell, rng, false);
        if o == 3 {
            pick_fn(4, cell, rng, false);
        }
    }
    if cell & 0x0800_0000 != 0 {
        pick_fn(13, cell, rng, false);
    }
    Ok(floor)
}

/// The tile build of each generated (out) room in `layout["interiorRooms"]`,
/// writing collision-only picks (`variantTilePicks1150`, room-local tile) for the room's floor cells whose DT1
/// candidates differ in their sub-tile flags. Order (STATIC, D2R): the
/// build continues on the room seed after the out-room prepare (`tileBuildSeed`); the wall pass over the 9 x 9
/// wall grid (rows outer, columns inner, orientation from `tileType`), then the floor pass over the 9 x 9 floor
/// grid, no filler. The DT1 list is the level type's files by the room's create-time `dt1Mask`, then the three
/// fixed files. A room without `tileBuildSeed` and `dt1Mask` (generator hook not applied) is skipped. What HD
/// draws is not changed.
pub fn annotate_generated_rooms(
    layout: &mut Value,
    tables: &PickTables,
    reader: &mut PickReader,
    src: &mut dyn AssetSource,
    policy: BorderPolicy,
    report: &mut PickReport,
) -> Result<()> {
    let level_type = layout["levelType"].as_i64().unwrap_or(2);
    let level_id = layout["levelId"].as_i64().unwrap_or(0);
    let Some(rooms) = layout.get_mut("interiorRooms").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for room in rooms.iter_mut() {
        if let Some(o) = room.as_object_mut() {
            o.remove("variantTilePicks1150");
        }
        let cell = [room["x"].as_i64().unwrap_or(0), room["y"].as_i64().unwrap_or(0)];
        let seed = room["tileBuildSeed"].as_array().and_then(|a| Some([a.first()?.as_u64()? as u32, a.get(1)?.as_u64()? as u32]));
        let (Some([low, high]), Some(mask)) = (seed, room["dt1Mask"].as_u64()) else {
            report.skipped.push(json!({"room": cell, "reason": "generated room without tileBuildSeed/dt1Mask (generator hook not applied)"}));
            continue;
        };
        let list: Vec<(String, Arc<Vec<Dt1Tile>>)> = match tables.mask_dt1_list(level_type, mask as u32) {
            Ok(l) => l.into_iter().map(|p| reader.dt1(src, &p).map(|v| (p, v))).collect::<Result<_>>()?,
            Err(e) => {
                report.skipped.push(json!({"room": cell, "reason": e.0}));
                continue;
            }
        };
        let dt1_idx = pick_tile_index_on().then(|| reader.dt1_index(&list));
        let grid = |n: &str| -> Option<Vec<u32>> {
            let a = room[n].as_array()?;
            (a.len() == 81).then(|| a.iter().map(|v| v.as_u64().unwrap_or(0) as u32).collect())
        };
        let (Some(floor), Some(wall), Some(types)) = (grid("floor"), grid("wall"), grid("tileType")) else {
            report.skipped.push(json!({"room": cell, "reason": "generated room grids are not 9 x 9"}));
            continue;
        };
        let mut rng = Rng { low, high, draws: 0, log: None };
        let mut picks = Vec::new();
        let mut failed = None;
        'build: for (pass, values) in [("wall", &wall), ("floor", &floor)] {
            for y in 0..9usize {
                for x in 0..9usize {
                    let i = y * 9 + x;
                    let o = if pass == "wall" { types[i] as i32 } else { 0 };
                    let before = rng.draws;
                    let out = match room_cell_build_with(&list, dt1_idx.as_deref(), o, values[i], level_id, x < 8 && y < 8, policy, false, &mut rng) {
                        Ok(v) => v,
                        Err(e) => {
                            failed = Some(format!("{pass} cell [{x}, {y}]: {e}"));
                            break 'build;
                        }
                    };
                    let Some((Some(chosen), cands, via)) = out else { continue };
                    let differ = cands.iter().any(|c| c.tile.flags != cands[0].tile.flags);
                    if pass != "floor" || x >= 8 || y >= 8 || cands.len() < 2 || !differ {
                        continue;
                    }
                    picks.push(json!({
                        "tile": [x, y], "layer": "floor", "dt1": chosen.file, "index": chosen.tile.index,
                        "drawsBefore": before, "via": via, "candidates": cands.len(), "rule": GENERATED_PICK_RULE,
                        "collisionOnly": true,
                    }));
                }
            }
        }
        if let Some(reason) = failed {
            report.skipped.push(json!({"room": cell, "reason": reason}));
            continue;
        }
        report.generated_rooms += 1;
        report.draws += rng.draws;
        if !variant_picks_on() || picks.is_empty() {
            continue;
        }
        report.picks += picks.len();
        report.collision_only += picks.len();
        room["variantTilePicks1150"] = Value::Array(picks);
    }
    Ok(())
}

/// The `rule` of a generated-room pick.
pub const GENERATED_PICK_RULE: &str = "generated-room tile build: room seed after the out-room prepare, wall pass then floor pass, PickTile (original behaviour); DT1 list = mask files then Blank, InvisWal, Warp in slot order (original behaviour); bit-2 border path by BorderPolicy (room activation order UNRESOLVED)";

/// [`annotate_layout`] with the installed tables, a fresh reader and the default policy.
pub fn annotate_layout_from(layout: &mut Value, presets: &PresetFiles, src: &mut dyn AssetSource) -> Result<PickReport> {
    if !enabled() {
        return Ok(PickReport::default());
    }
    let tables = PickTables::load(src)?;
    annotate_layout(layout, &tables, presets, &mut PickReader::default(), src, BorderPolicy::default())
}

#[cfg(test)]
mod fallback_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(index: u32, rarity: i32) -> Dt1Tile {
        Dt1Tile { index, kind: 0, style: 24, sequence: 0, rarity, material_flags: 0, flags: [index as u8; 25] }
    }

    /// The walk: newest index first, `c = r + 1` minus rarities while c > 0, result `buf[i - 1]`.
    #[test]
    fn pick_walk_follows_the_spec() {
        let lib = vec![tile(29, 2), tile(30, 2), tile(31, 0), tile(32, 2)];
        let list = vec![("a.dt1".to_string(), Arc::new(lib))];
        // Candidate order: 32, 31, 30, 29 (rarities 2, 0, 2, 2), total 6.
        for (r, want) in [(0u32, 32u32), (1, 32), (2, 30), (3, 30), (4, 29), (5, 29)] {
            // Find a seed whose first Range(6) gives r.
            let seed = (1u32..).find(|&s| Rng::init(s).range(6) == r).unwrap();
            let mut rng = Rng::init(seed);
            let (p, c) = pick_tile(&list, 0, 0x0180_0002, &mut rng);
            assert_eq!(c.len(), 4);
            assert_eq!(p.unwrap().tile.index, want, "r = {r}");
            assert_eq!(rng.draws, 1);
        }
        // One candidate still draws once; no candidate draws nothing.
        let one = vec![("a.dt1".to_string(), Arc::new(vec![tile(5, 3)]))];
        let mut rng = Rng::init(7);
        assert_eq!(pick_tile(&one, 0, 0x0180_0002, &mut rng).0.unwrap().tile.index, 5);
        assert_eq!(rng.draws, 1);
        let mut rng = Rng::init(7);
        assert!(pick_tile(&one, 0, 0x0190_0002, &mut rng).0.is_none());
        assert_eq!(rng.draws, 0);
        // Total 0: no draw, buf[0].
        let zero = vec![("a.dt1".to_string(), Arc::new(vec![tile(1, 0), tile(2, 0)]))];
        let mut rng = Rng::init(7);
        assert_eq!(pick_tile(&zero, 0, 0x0180_0002, &mut rng).0.unwrap().tile.index, 2);
        assert_eq!(rng.draws, 0);
    }

    fn keyed(index: u32, kind: i32, style: i32, rarity: i32) -> Dt1Tile {
        Dt1Tile { index, kind, style, sequence: 0, rarity, material_flags: 0, flags: [index as u8; 25] }
    }

    #[test]
    fn dt1_candidate_budget_is_shared_across_files_before_the_rarity_draw() {
        let cell = 0xFD8F_F0FF; // style 24, sequence 240, with unrelated cell flags set
        let floor = |index, rarity| Dt1Tile { sequence: 240, ..tile(index, rarity) };
        for weight in [0, 1] {
            let first = (0..39).map(|i| floor(i, 0)).collect::<Vec<_>>();
            // Reverse insertion makes index 1 the last admitted tile. Index 0 must
            // affect neither the zero-total case nor the positive total.
            let second = vec![floor(0, i32::MAX), floor(1, weight), keyed(2, 10, 0, 9)];
            let list = vec![("a".to_owned(), Arc::new(first)), ("b".to_owned(), Arc::new(second))];
            let idx = Dt1Index::build(&list);
            for indexed in [true, false] {
                let mut rng = Rng::init(3101);
                let mut expected = rng.clone();
                let pick = |cell, rng: &mut Rng| {
                    if indexed { pick_tile_indexed(&list, &idx, 0, cell, rng, true) } else { pick_tile(&list, 0, cell, rng) }
                };
                let (chosen, candidates) = pick(cell, &mut rng);
                assert_eq!(candidates.len(), 40);
                assert_eq!((candidates[0].file, candidates[0].tile.index), ("a", 38));
                assert_eq!((candidates[38].file, candidates[38].tile.index), ("a", 0));
                assert_eq!((candidates[39].file, candidates[39].tile.index), ("b", 1));
                let chosen = chosen.unwrap();
                let want = if weight == 0 {
                    ("a", 38)
                } else {
                    expected.step();
                    ("b", 1)
                };
                assert_eq!((chosen.file, chosen.tile.index), want);
                assert_eq!(rng, expected);
                // A missing floor uses a sentinel even when a weighted (10,0,0)
                // fallback exists. It must leave the following pick's seed intact.
                let (missing, candidates) = pick(cell ^ 0x100, &mut rng);
                assert!(missing.is_none() && candidates.is_empty());
                assert_eq!(rng, expected);
            }
        }
    }

    // Classic tile animation is separate from the HD river model. Keep the
    // ordinal and phase probes here until the update time unit is established.
    fn frame_indices(candidates: &[Candidate<'_>]) -> Vec<u32> {
        (0..candidates.len()).map(|i| {
            let frame = candidates.iter().find(|c| c.tile.rarity == i as i32).unwrap_or(&candidates[0]);
            frame.tile.index
        }).collect()
    }

    fn advance_visible_frame(phase: u32, speed: u32, delta: f32, visible: bool, flags: &mut [u32]) -> u32 {
        if !visible || flags.is_empty() {
            return phase;
        }
        let step = if speed == 0 { 80 } else { speed };
        let next = (phase + (delta * step as f32).trunc() as u32) % (flags.len() as u32 * 256);
        flags[(phase >> 8) as usize] |= 8;
        flags[(next >> 8) as usize] &= !8;
        next
    }

    #[test]
    fn animated_floor_ordinals_preserve_the_weighted_seed_and_visibility_phase() {
        for (ordinals, expected) in [
            ([2, 0, 1], [1u32, 2, 0]),
            ([2, 1, 1], [0, 1, 0]), // missing 0, repeated 1
            ([1, 0, 0], [1, 0, 0]), // first matching 0, missing 2
        ] {
            let tiles = ordinals.iter().enumerate().rev().map(|(i, &rarity)| {
                Dt1Tile { material_flags: 0x100, ..tile(i as u32, rarity) }
            }).collect::<Vec<_>>();
            let list = vec![("floor".into(), Arc::new(tiles))];
            let idx = Dt1Index::build(&list);
            let mut rng = Rng::init(3101);
            let mut control = rng.clone();
            let (_, candidates) = pick_tile_indexed(&list, &idx, 0, 0x0180_0002, &mut rng, true);
            control.step();
            assert_eq!(frame_indices(&candidates), expected);
            assert_eq!(rng, control);
            assert_eq!(rng.step(), control.step());
        }
        let mut flags = [0x4001, 0x4009, 0x4009];
        let mut phase = advance_visible_frame(0, 0, 3.0, true, &mut flags);
        assert_eq!(phase, 240);
        assert_eq!(flags, [0x4001, 0x4009, 0x4009]);
        phase = advance_visible_frame(phase, 0, 8.0, false, &mut flags);
        assert_eq!(phase, 240);
        assert_eq!(flags, [0x4001, 0x4009, 0x4009]);
        phase = advance_visible_frame(phase, 11, 1.5, true, &mut flags);
        assert_eq!(phase, 256);
        assert_eq!(flags, [0x4009, 0x4001, 0x4009]);
        phase = advance_visible_frame(phase, 256, 5.0, true, &mut flags);
        assert_eq!(phase, 0);
        assert_eq!(flags, [0x4001, 0x4009, 0x4009]);
    }

    /// Inspect authored lava keys before any room border, substitution or animation
    /// processing. The sorted key walk is a reproducible probe, not the room draw order.
    #[test]
    #[ignore = "requires installed game files"]
    fn installed_animated_preset_tile_candidates_and_seed() {
        use std::collections::BTreeSet;
        let files = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
        let tables = PickTables::load(&mut src).unwrap();
        let lvlprest = src.read("data/global/excel/lvlprest.txt").unwrap();
        let rows = ExcelTable::parse(lvlprest.bytes()).unwrap();
        let presets = PresetFiles::from_lvlprest_txt(&String::from_utf8_lossy(lvlprest.bytes())).unwrap();
        let map = crate::generation::automap::AutomapTables::load(&mut |path| {
            src.read(path).map(|a| a.bytes().to_vec()).map_err(|e| e.to_string())
        }).unwrap();
        let mut hd_presets = 0;
        let mut biomes = BTreeSet::new();
        let mut reader = PickReader::default();
        let mut seen = BTreeSet::new();
        let mut traced = BTreeSet::new();
        for row in &rows.rows {
            if field(row, "Animate").trim() != "1" {
                continue;
            }
            let def = field(row, "Def").trim().parse::<i64>().unwrap();
            let level = match def {
                836..=855 => 107,
                856..=862 => 108,
                1053..=1058 => 125,
                _ => continue, // no established level type for other animated presets
            };
            let lt = tables.level_types[&level];
            let list = tables.room_dt1_list(lt, def).unwrap().into_iter().map(|p| {
                let tiles = reader.dt1(&mut src, &p).unwrap();
                (p, tiles)
            }).collect::<Vec<_>>();
            let idx = reader.dt1_index(&list);
            let mut keys = BTreeSet::new();
            for (file, path) in tables.presets[&def].files.iter().enumerate() {
                if path.is_empty() || path == "0" {
                    continue;
                }
                let hd_path = presets.hd_preset(def, file as i64).unwrap();
                let hd: Value = serde_json::from_slice(src.read(&hd_path).unwrap().bytes()).unwrap();
                biomes.insert(hd["biomeFilename"].as_str().unwrap().to_owned());
                assert!(hd["specialTiles"].as_object().unwrap().is_empty(), "{hd_path}");
                assert!(hd["entities"].as_array().unwrap().iter().any(|e| {
                    e["components"].as_array().is_some_and(|components| components.iter().any(|c| {
                        c["type"] == "ModelDefinitionComponent"
                            && c["filename"].as_str().is_some_and(|f| f.to_ascii_lowercase().contains("act4_lava_river_flow"))
                    }))
                }), "{hd_path} lacks the HD river model");
                hd_presets += 1;
                let d = reader.ds1(&mut src, &tiles_path(path)).unwrap();
                for (i, layer) in d.layers.iter().enumerate() {
                    if layer.kind == LayerKind::Tag || (layer.kind == LayerKind::Wall && layer.index % 2 == 1) {
                        continue;
                    }
                    for (n, &cell) in layer.values.iter().enumerate() {
                        let key = cell & 0x03F0_FF00;
                        if cell & 2 != 0 {
                            keys.insert((0, key));
                        }
                        if layer.kind == LayerKind::Wall && cell & 1 != 0 {
                            keys.insert((d.layers[i + 1].values[n] as i32, key));
                        }
                        if cell & 0x0800_0000 != 0 {
                            keys.insert((13, key));
                        }
                    }
                }
            }
            assert!(!keys.is_empty(), "Def {def} has no authored tile keys");
            let mut rng = Rng::init(3101);
            let mut expected = rng.clone();
            let mut animated = 0;
            let mut misses = 0;
            for &(o, key) in &keys {
                let (chosen, refs) = pick_tile_indexed_raw(&list, &idx, o, key, &mut rng);
                let (linear, candidates) = pick_tile(&list, o, key, &mut expected);
                assert_eq!(chosen.map(|c| (c.file, c.tile.index)), linear.map(|c| (c.file, c.tile.index)));
                assert_eq!(rng, expected, "Def {def}, orientation {o}, cell {key:#x}");
                assert_eq!(refs.len(), candidates.len());
                misses += usize::from(refs.is_empty());
                if candidates.iter().any(|c| c.tile.material_flags & 0x100 != 0) {
                    animated += 1;
                    let sequence = ((key >> 8) & 255) as i32;
                    assert_eq!((o, key >> 20), (0, 20));
                    assert!(sequence < 8);
                    assert!(map.candidates(lt as usize, 0, 20, sequence).is_none());
                    assert_eq!(candidates.len(), 10);
                    let indices = frame_indices(&candidates);
                    for (ordinal, c) in candidates.iter().enumerate() {
                        assert_eq!(c.file, "data/global/tiles/act4/lava/floor.dt1");
                        assert_eq!(c.tile.material_flags, 0x100);
                        assert_eq!(c.tile.rarity, ordinal as i32);
                        assert_eq!(indices[ordinal], c.tile.index);
                        assert_eq!(c.tile.flags, [0; 25]);
                    }
                    let frames = candidates.iter().map(|c| (c.file.to_owned(), c.tile.index, c.tile.rarity)).collect::<Vec<_>>();
                    if traced.insert((o, key, frames.clone())) {
                        eprintln!("Def {def}, orientation {o}, cell {key:#x}, candidate file/index/rarity {frames:?}");
                    }
                }
            }
            eprintln!("Def {def} type {lt}: {} keys, {misses} misses, {animated} material 0x100, {} draws, seed {}", keys.len(), rng.draws, rng.fmt());
            assert_eq!((misses, animated), (0, 8), "Def {def}");
            seen.insert(def);
        }
        assert_eq!(seen, (836..=862).chain(1053..=1058).collect::<BTreeSet<_>>());
        assert_eq!(hd_presets, 62);
        // All animation entries append after the regular floor picks. They
        // share a library and cannot overwrite a mask without a matching rule.
        for path in biomes {
            let biome: Value = serde_json::from_slice(src.read(&path).unwrap().bytes()).unwrap();
            let Some(name) = biome["tileMaskFilename"].as_str().filter(|s| !s.is_empty()) else { continue };
            let masks: Value = serde_json::from_slice(src.read(name).unwrap().bytes()).unwrap();
            for (file, rules) in masks["path_masks"].as_object().unwrap() {
                if file.replace('\\', "/").eq_ignore_ascii_case("data/global/tiles/act4/lava/floor.dt1") {
                    assert!(rules.as_array().unwrap().is_empty(), "{path} defines lava floor masks");
                }
            }
        }
    }

    /// The draws of RoomCellBuild in the generated-room build (STATIC, D2R).
    #[test]
    fn generated_cell_build_draws() {
        // Keys: floor (0, 24, 0) two candidates, wall o 3 / o 4 (style 2), shadow o 13 (style 2), o 10 style 9, o 8 style 2.
        let lib = vec![keyed(1, 0, 24, 2), keyed(2, 0, 24, 2), keyed(3, 3, 2, 1), keyed(4, 4, 2, 1), keyed(5, 13, 2, 1), keyed(6, 10, 9, 1), keyed(7, 8, 2, 1)];
        let list = vec![("a.dt1".to_string(), Arc::new(lib))];
        let floor = 0x0180_0002u32; // style 24, sequence 0, floor bit
        let draws_at = |o: i32, cell: u32, level: i64, inside: bool, policy: BorderPolicy| {
            let mut rng = Rng::init(11);
            let out = room_cell_build(&list, o, cell, level, inside, policy, &mut rng).map(|v| v.map(|(p, c, via)| (p.map(|p| p.tile.index), c.len(), via)));
            (out, rng.draws)
        };
        let draws = |o: i32, cell: u32, level: i64, policy: BorderPolicy| draws_at(o, cell, level, true, policy);
        // Interior floor: one PickTile, two candidates.
        assert_eq!(draws(0, floor, 3, BorderPolicy::NoNeighbourBuilt).1, 1);
        assert_eq!(draws(0, floor, 3, BorderPolicy::NoNeighbourBuilt).0.unwrap().unwrap().1, 2);
        // Wall of orientation 3: PickTile(3) then PickTile(4); orientation 4 alone: one.
        let wall = 0x0020_0001u32; // style 2, wall bit
        assert_eq!(draws(3, wall, 3, BorderPolicy::NoNeighbourBuilt), (Ok(None), 2));
        assert_eq!(draws(4, wall, 3, BorderPolicy::NoNeighbourBuilt), (Ok(None), 1));
        // Shadow bit 27: PickTile(13).
        assert_eq!(draws(0, 0x0820_0000, 3, BorderPolicy::NoNeighbourBuilt), (Ok(None), 1));
        // Border (bit 2): only the bit-2 path. Bit2New: the PickTiles of the cell (o 3 wall: PickTile(3), PickTile(4));
        // merge into a built neighbour: one seed step.
        assert_eq!(draws(0, floor | 4, 3, BorderPolicy::NoNeighbourBuilt).1, 1);
        assert_eq!(draws(0, floor | 4, 3, BorderPolicy::NoNeighbourBuilt).0.unwrap().unwrap().2, "bit2-new");
        assert_eq!(draws(0, floor | 4, 3, BorderPolicy::NeighbourBuilt), (Ok(None), 1));
        assert_eq!(draws(0, 0x0820_0004, 3, BorderPolicy::NeighbourBuilt), (Ok(None), 1));
        assert_eq!(draws(3, wall | 4, 3, BorderPolicy::NoNeighbourBuilt), (Ok(None), 2));
        // Wall merge: o 3, or bit 7 clear with a merge row, is UNRESOLVED; bit 7 set keeps o (no o 3 entry).
        assert!(draws(3, wall | 0x84, 3, BorderPolicy::NeighbourBuilt).0.is_err());
        assert!(draws(1, wall | 4, 3, BorderPolicy::NeighbourBuilt).0.is_err());
        assert_eq!(draws(1, wall | 0x84, 3, BorderPolicy::NeighbourBuilt), (Ok(None), 1));
        assert_eq!(draws(4, wall | 4, 3, BorderPolicy::NeighbourBuilt), (Ok(None), 1));
        // Bit2New o 10/11 wall (style < 8): dropped outside the room rect, helper untraced inside.
        assert_eq!(draws_at(10, 0x0020_0005, 3, false, BorderPolicy::NoNeighbourBuilt), (Ok(None), 0));
        assert!(draws_at(10, 0x0020_0005, 3, true, BorderPolicy::NoNeighbourBuilt).0.is_err());
        // A border cell with no floor, wall or shadow bit draws nothing.
        assert_eq!(draws(0, 4, 3, BorderPolicy::NoNeighbourBuilt), (Ok(None), 0));
        // Orientation 10/11 with style >= 8 is skipped; with style < 8 the helper is not traced (UNRESOLVED).
        assert_eq!(draws(10, 0x0090_0001, 3, BorderPolicy::NoNeighbourBuilt), (Ok(None), 0));
        assert!(draws(10, 0x0020_0001, 3, BorderPolicy::NoNeighbourBuilt).0.is_err());
        // Orientation 8/9: no draw outside the unit table's levels (Act I), UNRESOLVED inside (level 28).
        assert_eq!(draws(8, wall, 3, BorderPolicy::NoNeighbourBuilt), (Ok(None), 1));
        assert!(draws(8, wall, 28, BorderPolicy::NoNeighbourBuilt).0.is_err());
        // An empty cell draws nothing.
        assert_eq!(draws(0, 0, 3, BorderPolicy::NoNeighbourBuilt), (Ok(None), 0));
    }

    /// loadperf Report 73: O(1) indexed `pick_tile_indexed` matches linear `pick_tile`
    /// identically across rarities, multi-file order, reverse-tile order, and the 40-candidate cap.
    #[test]
    fn pick_tile_indexed_matches_linear_exact() {
        let mk = |index: u32, kind: i32, style: i32, seq: i32, rarity: i32| Dt1Tile {
            index,
            kind,
            style,
            sequence: seq,
            rarity,
            material_flags: 0,
            flags: [(index & 0xFF) as u8; 25],
        };
        let mut f1 = Vec::new();
        for i in 0..30 {
            f1.push(mk(i, 0, 5, 2, (i as i32 % 4) + 1));
        }
        f1.push(mk(30, 1, 3, 1, 0));
        let mut f2 = Vec::new();
        for i in 0..25 {
            f2.push(mk(100 + i, 0, 5, 2, (i as i32 % 3) + 1));
        }
        f2.push(mk(125, 13, 2, 0, 5));
        let list = vec![("a.dt1".to_owned(), Arc::new(f1)), ("b.dt1".to_owned(), Arc::new(f2))];
        let idx = Dt1Index::build(&list);

        let cases = [
            (0, (5u32 << 20) | (2u32 << 8) | 0x2), // >40 matches -> tests exact 40-entry cap & reverse order
            (1, (3u32 << 20) | (1u32 << 8) | 0x1), // total rarity == 0
            (13, (2u32 << 20) | 0x0800_0000),      // single candidate in file 2
            (0, (9u32 << 20) | (9u32 << 8) | 0x2), // miss
        ];
        for seed in [1u32, 42, 999_983, 0xDEAD_BEEF] {
            for (o, cell) in cases {
                let mut r_lin = Rng::init(seed);
                let mut r_idx = Rng::init(seed);
                let (c_lin, v_lin) = pick_tile(&list, o, cell, &mut r_lin);
                let (c_idx, v_idx) = pick_tile_indexed(&list, &idx, o, cell, &mut r_idx, true);
                assert_eq!((r_lin.low, r_lin.high, r_lin.draws), (r_idx.low, r_idx.high, r_idx.draws));
                assert_eq!(
                    c_lin.map(|c| (c.file, c.tile.index)),
                    c_idx.map(|c| (c.file, c.tile.index))
                );
                assert_eq!(
                    v_lin.iter().map(|c| (c.file, c.tile.index)).collect::<Vec<_>>(),
                    v_idx.iter().map(|c| (c.file, c.tile.index)).collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn room_cell_build_indexed_nocands_matches_legacy_exact() {
        assert!(stone_fast_for(None));
        assert!(stone_fast_for(Some("1")));
        assert!(!stone_fast_for(Some("0")));
        let mk = |index: u32, kind: i32, style: i32, seq: i32, rarity: i32| Dt1Tile {
            index,
            kind,
            style,
            sequence: seq,
            rarity,
            material_flags: 0,
            flags: [(index & 0xFF) as u8; 25],
        };
        let list = vec![
            ("a.dt1".to_owned(), Arc::new(vec![mk(0, 0, 5, 2, 3), mk(1, 0, 5, 2, 2), mk(2, 3, 1, 0, 4), mk(3, 4, 1, 0, 1), mk(4, 13, 2, 0, 2)])),
            ("b.dt1".to_owned(), Arc::new(vec![mk(10, 0, 5, 2, 5), mk(11, 1, 4, 1, 2)])),
        ];
        let idx = Dt1Index::build(&list);
        let cases = [
            (0, (5u32 << 20) | (2u32 << 8) | 0x2, true),
            (0, (5u32 << 20) | (2u32 << 8) | 0x86, true),
            (3, (1u32 << 20) | 0x1, false),
            (3, (1u32 << 20) | 0x85, true),
            (0, (2u32 << 20) | 0x0800_0000, true),
            (0, (30u32 << 20) | 0x2, true),
            (0, 0u32, true),
        ];
        for policy in [BorderPolicy::NoNeighbourBuilt, BorderPolicy::NeighbourBuilt] {
            for (o, raw, inside) in cases {
                let mut r_leg = Rng::init(0x1234_5678);
                let mut r_fast = Rng::init(0x1234_5678);
                let leg = room_cell_build(&list, o, raw, 75, inside, policy, &mut r_leg);
                let fast = room_cell_build_indexed_nocands(&list, &idx, o, raw, 75, inside, policy, false, &mut r_fast);
                assert_eq!((r_leg.low, r_leg.high, r_leg.draws), (r_fast.low, r_fast.high, r_fast.draws));
                assert_eq!(
                    leg.map(|opt| opt.map(|(c, _, via)| (c.map(|x| (x.file, x.tile.index)), via))),
                    fast.map(|opt| opt.map(|(c, via)| (c.map(|x| (x.file, x.tile.index)), via))),
                );
            }
        }
    }

    #[test]
    fn resolve_preset_level_precedence() {
        let mut presets = HashMap::new();
        presets.insert(
            301,
            PresetRow {
                dt1_mask: 0x1fff,
                kill_edge: false,
                fill_blanks: false,
                automap: true,
                level: 40,
                scan: true,
                files: Vec::new(),
            },
        );
        presets.insert(
            5,
            PresetRow {
                dt1_mask: 0x1,
                kill_edge: false,
                fill_blanks: false,
                automap: false,
                level: 0,
                scan: false,
                files: Vec::new(),
            },
        );
        let mut level_types = HashMap::new();
        level_types.insert(40, 12);
        level_types.insert(41, 16);
        let tables = PickTables {
            lvltypes: HashMap::new(),
            presets,
            level_warps: HashMap::new(),
            level_types,
            warp_lit: HashMap::new(),
        };

        // Explicit tile levelId/levelType wins over everything.
        let explicit = json!({"def": 5, "levelId": 40, "levelType": 12});
        assert_eq!(tables.resolve_preset_level(&explicit, 5, 41, 16), (40, 12));

        // Explicit levelId alone resolves LevelType from levels.txt.
        let explicit_lv = json!({"def": 5, "levelId": 40});
        assert_eq!(tables.resolve_preset_level(&explicit_lv, 5, 41, 16), (40, 12));

        // Without per-tile overrides, lvlprest.txt LevelId (> 0) resolves via levels.txt LevelType.
        let legacy_town = json!({"def": 301});
        assert_eq!(tables.resolve_preset_level(&legacy_town, 301, 41, 16), (40, 12));

        // Regular wilderness preset (lvlprest LevelId == 0) keeps the layout fallback.
        let wild_piece = json!({"def": 5});
        assert_eq!(tables.resolve_preset_level(&wild_piece, 5, 0, 2), (0, 2));
        assert_eq!(tables.resolve_preset_level(&wild_piece, 5, 41, 16), (41, 16));
    }
}
