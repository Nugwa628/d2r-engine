//! automap: original automap cells of a placement plan, grouped by DRLG room, and the
//! per-session room reveal (the in-game overlay map, revealed piece by piece while walking).
//!
//! Port of the accepted original-art work (wiki/Technical/Minimap overlay.md, commit dff1060a
//! `automap::build_piece`) onto the int12
//! [`MapPlan`] the viewer's tile loader runs. Data tables and evidence:
//!
//! - Rules: `data/global/excel/automap.txt`, D2MOO `DATATBLS_LoadAutomapTxt` /
//!   `DATATBLS_GetAutomapCellId` (MIT; Copyright (c) 2020-2025 The Phrozen Keep community. See NOTICE.md). SOURCE: the row's LevelName is
//!   the automap level type (`gszAutomapLevelNames`, index = LvlTypes id = levels.txt
//!   `LevelType`), TileName the orientation (`gszAutomapTileNames`: fl=0, wl=1 .. fi=19); the
//!   first row of that level type whose style (-1 = any) and sequence range (-1 = any) match
//!   wins; its candidate is `Cel[SEED_RollLimitedRandomNumber(automap seed, nCels)]`; the
//!   automap seed is one global D2SeedStrc initialised `InitSeed` + `InitLowSeed(0)` = (low 0,
//!   high 666) at table load.
//! - Cells: as automap (accepted): out-room floor (orientation 0) and wall (orientation =
//!   tile type) of the owned 8x8 tiles of each 9x9 array; preset DS1 floor layers and even wall
//!   layers with their odd orientation layer; type-2 units at their subtile position with the
//!   objects.txt `AutoMap` cel (0 = none). Packed tile: style `(v >> 20) & 63`, sequence
//!   `(v >> 8) & 255`.
//! - Object cells by class (drharro, avoid duplicate Act I chest icons, redivivus 44edd320
//!   `D2Client/UI/Automap.cpp` `AUTOMAP_RevealUnitsInRoom`, public legacy code reconstruction of the 1.14d client;
//!   D2R parity HYPOTHESIS): the Bank (objects record 267, 0x10b) adds its cell only in Act III and Act IV (in
//!   the other towns the DS1 tile `Stash_Box` draws the chest); record 402 (0x192) only in the Arcane Sanctuary.
//!   Record 366 (0x16e) needs live object mode 2. Leave its cel to the live overlay, since
//!   the plan has no object modes. [`object_cell_allowed`]; off switch `D2R_AUTOMAP_OBJECT_ACTS=0`.
//! - SOURCE (D2MOO `D2C_PackedTileInformation::bHidden` = BIT(31), DrlgRoomTile: `bHidden` ->
//!   tile flag `MAPTILE_HIDDEN`, commented "used by warps & others // aka skip automap").
//!   HYPOTHESIS: such a tile draws no automap cell (the skip itself is client code, not in the
//!   pinned source). `D2R_AUTOMAP_HIDDEN=show` keeps them (diagnostic).
//!
//! Reveal (see [`Reveal`]):
//! - SOURCE (D2MOO DrlgPreset level init): a preset level (levels.txt DrlgType 2) whose
//!   LvlPrest record has `AutoMap` set calls the client automap callback for EVERY room of the
//!   level at level init: the Rogue Encampment (lvlprest Def 1, AutoMap 1) is fully revealed
//!   when the act starts.
//!   The init loop walks the level's room list (`pFirstRoomEx`), so the rooms are revealed (and
//!   their cels rolled) in list order.
//! - SOURCE (D2MOO `DRLGROOM_AddRoomExToLevel`): every new room is PREPENDED to its level's
//!   list, so the list order is the reverse creation order. Creation order (generator README
//!   step 8, `OutdoorRoomsCreate`, rows outer): cells row-major, a preset's 8x8 rooms row-major at
//!   its origin cell; a preset level's rooms row-major.
//! - SOURCE (D2MOO `DRLGROOM_InitNearRooms`): a room's "rooms near" are the rooms of its level,
//!   in list order, whose tile rect gap is below 6 tiles on both axes (itself included), sorted
//!   by `DRLGROOM_SortRoomListByPosition` (bubble sort ported; no total order, so the list order
//!   matters). Except from level 133, each warp bit `0x10 << k` can link rooms of level
//!   `vis[k]`. An outdoor join (`warp[k] == -1`) takes all nearby rooms flagged for the first
//!   successful return slot, re-sorting after each addition. A real warp prefers the matching
//!   occurrence in the return slots, then tries them in order, taking just the first flagged
//!   room regardless of distance. Warp bits: preset rooms get the instance
//!   flags (`room_flags`) plus every vis slot whose warp is -1 (`DRLGPRESET_BuildPresetArea`);
//!   out rooms their grid0 seam bits (`wild.room_flags`). vis / warp arrays: the act link
//!   builder (`act_create`, the generator's port of `DRLG_ActCreate` .. `ActLinkInit`) for the
//!   plan's map seed. Not modelled: the DS1 exit-tile warp bits of presets with `Scan` (they
//!   name real warps to levels outside the viewer plans).
//! - Walk reveal, default ([`RevealRule::Screen`], [`Screen`]): STATIC (D2R 3.3): a tile is revealed once
//!   the classic 800 x 600 view around the player has drawn it, added on the automap after
//!   every 80 client pixels of movement, for the rooms near the player's room in the player's
//!   level; floors, then walls, then objects. The capture shows gradual reveal
//!   of the visible area.
//! - Room rule, `D2R_AUTOMAP_SCREEN_REVEAL=0` ([`RevealRule::Room`], HYPOTHESIS,
//!   inconsistent with the observation): entering a room reveals it and all nearby rooms in full.
//! - Tile candidates are rolled when added. Objects use a fixed cel without advancing the
//!   tile seed. Cells within a kind follow the build order
//!   below (out room: per tile floor then wall; preset: DS1 layer order; units last): the
//!   native tile array order is UNRESOLVED.
//!   The exact native visiting order stays UNRESOLVED (wiki: "native reveal policy and exact
//!   native chosen-variant order remain unverified").
use super::ds1::{Ds1, LayerKind};
use super::excel::{ExcelTable, field};
use super::seed::Seed;
use crate::placement::MapPlan;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "automap: {}", self.0)
    }
}
impl std::error::Error for Error {}
pub type AutomapResult<T> = Result<T, Error>;
fn err<T>(m: impl Into<String>) -> AutomapResult<T> {
    Err(Error(m.into()))
}

/// D2MOO `gszAutomapLevelNames` (index = automap level type = LvlTypes id).
pub const LEVEL_NAMES: [&str; 36] = [
    "None", "1 Town", "1 Wilderness", "1 Cave", "1 Crypt", "1 Monestary", "1 Courtyard", "1 Barracks", "1 Jail", "1 Cathedral", "1 Catacombs", "1 Tristram", "2 Town", "2 Sewer", "2 Harem", "2 Basement", "2 Desert",
    "2 Tomb", "2 Lair", "2 Arcane", "3 Town", "3 Jungle", "3 Kurast", "3 Spider", "3 Dungeon", "3 Sewer", "4 Town", "4 Mesa", "4 Lava", "5 Town", "5 Siege", "5 Barricade", "5 Temple", "5 Ice", "5 Baal", "5 Lava",
];
/// D2MOO `gszAutomapTileNames` (index = tile orientation).
pub const TILE_NAMES: [&str; 20] = ["fl", "wl", "wr", "wtlr", "wtll", "wtr", "wbl", "wbr", "wld", "wrd", "wle", "wre", "co", "sh", "tr", "rf", "ld", "rd", "fd", "fi"];
/// Map cells: `defaultNN/tiles.sprite` frames, cel = NN * 100 + frame (0..=1498).
pub const MAX_CEL: u16 = 1498;
/// Tile coordinates are plan tiles; HD units per tile.
pub const HD_PER_TILE: f32 = 10.;
/// D2MOO near-room gap (`nX < 6 && nY < 6`).
pub const NEAR_GAP: i32 = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    level_type: usize,
    kind: usize,
    style: i32,
    first: i32,
    last: i32,
    cels: Vec<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelRow {
    pub id: i32,
    /// levels.txt `LevelName` (what the joined plan names a level).
    pub name: String,
    pub level_type: i32,
    pub drlg_type: i32,
}

/// Original tables, read once per session.
pub struct AutomapTables {
    rules: Vec<Rule>,
    /// objects.txt `AutoMap` by record index (compiled order: the `Expansion` row is no record).
    objects: Vec<u16>,
    /// objpreset.txt `(Act, Index)` -> objects record (DS1 v6+ object ids below 150).
    objpreset: BTreeMap<(i32, i32), i32>,
    /// lvlprest Def -> (File1..File6 DS1 paths, SizeX/SizeY, AutoMap).
    presets: BTreeMap<i32, ([Option<String>; 6], [i32; 2], bool)>,
    levels: Vec<LevelRow>,
}

fn num(row: &std::collections::HashMap<String, String>, name: &str) -> AutomapResult<i32> {
    let v = field(row, name).trim();
    if v.is_empty() {
        return Ok(0);
    }
    v.parse::<i32>().map_err(|e| Error(format!("excel field {name}={v:?}: {e}")))
}

impl AutomapTables {
    /// `read(rel)` returns the bytes of a game file (`data/global/excel/...`).
    pub fn load(read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> AutomapResult<Self> {
        let mut table = |name: &str| -> AutomapResult<ExcelTable> {
            let path = format!("data/global/excel/{name}.txt");
            let b = read(&path).map_err(|e| Error(format!("{path}: {e}")))?;
            ExcelTable::parse(&b).map_err(|e| Error(format!("{path}: {e}")))
        };
        let automap = table("automap")?;
        let objects_t = table("objects")?;
        let lvlprest = table("lvlprest")?;
        let levels_t = table("levels")?;
        let objpreset_t = table("objpreset")?;
        Self::from_tables(&automap, &objects_t, &lvlprest, &levels_t, &objpreset_t)
    }

    fn from_tables(automap: &ExcelTable, objects_t: &ExcelTable, lvlprest: &ExcelTable, levels_t: &ExcelTable, objpreset_t: &ExcelTable) -> AutomapResult<Self> {
        let mut rules = Vec::new();
        for r in &automap.rows {
            let ln = field(r, "LevelName");
            // D2MOO asserts on an unknown name; the D2R table has an "Expansion" marker row.
            let Some(level_type) = LEVEL_NAMES.iter().position(|n| *n == ln) else { continue };
            let Some(kind) = TILE_NAMES.iter().position(|n| *n == field(r, "TileName")) else {
                return err(format!("automap.txt: unknown TileName {:?}", field(r, "TileName")));
            };
            let mut cels = Vec::new();
            for i in 1..=4 {
                let c = num(r, &format!("Cel{i}"))?;
                if c == -1 {
                    break;
                }
                if !(0..=MAX_CEL as i32).contains(&c) {
                    return err(format!("automap.txt: cel {c} outside the 15 original strips"));
                }
                cels.push(c as u16);
            }
            if cels.is_empty() {
                return err("automap.txt: row without a cel (D2MOO asserts nCels)");
            }
            rules.push(Rule { level_type, kind, style: num(r, "Style")?, first: num(r, "StartSequence")?, last: num(r, "EndSequence")?, cels });
        }
        let mut objects = Vec::new();
        let mut class_row: BTreeMap<String, i32> = BTreeMap::new();
        for r in objects_t.rows.iter().filter(|r| field(r, "Class").trim() != "Expansion") {
            let cel = num(r, "AutoMap")?;
            if cel != 0 && !(0..=MAX_CEL as i32).contains(&cel) {
                return err(format!("objects.txt record {}: AutoMap cel {cel} outside the strips", objects.len()));
            }
            class_row.entry(field(r, "Class").trim().to_ascii_lowercase()).or_insert(objects.len() as i32);
            objects.push(cel as u16);
        }
        let mut objpreset = BTreeMap::new();
        for r in &objpreset_t.rows {
            let (Ok(a), Ok(i)) = (field(r, "Act").trim().parse::<i32>(), field(r, "Index").trim().parse::<i32>()) else { continue };
            if let Some(&rec) = class_row.get(&field(r, "ObjectClass").trim().to_ascii_lowercase()) {
                objpreset.insert((a, i), rec);
            }
        }
        let mut presets = BTreeMap::new();
        for r in &lvlprest.rows {
            let d = field(r, "Def");
            if d.is_empty() || !d.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let def: i32 = d.parse().map_err(|_| Error(format!("lvlprest Def {d:?}")))?;
            let files = std::array::from_fn(|i| {
                let n = field(r, &format!("File{}", i + 1));
                (!n.is_empty() && n != "0").then(|| format!("data/global/tiles/{}", n.to_ascii_lowercase().replace('\\', "/")))
            });
            presets.insert(def, (files, [num(r, "SizeX")?, num(r, "SizeY")?], num(r, "AutoMap")? != 0));
        }
        let mut levels = Vec::new();
        for r in &levels_t.rows {
            let id = field(r, "Id").trim();
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            levels.push(LevelRow { id: id.parse().unwrap_or(0), name: field(r, "LevelName").to_owned(), level_type: num(r, "LevelType")?, drlg_type: num(r, "DrlgType")? });
        }
        if rules.is_empty() {
            return err("automap.txt: no rules");
        }
        Ok(Self { rules, objects, objpreset, presets, levels })
    }

    /// The candidates of `DATATBLS_GetAutomapCellId(level_type, kind, style, sequence)`
    /// before the roll (None = no matching row: no cell). Level type 0 has no cells (SOURCE).
    pub fn candidates(&self, level_type: usize, kind: usize, style: i32, seq: i32) -> Option<&[u16]> {
        if level_type == 0 {
            return None;
        }
        self.rules
            .iter()
            .find(|r| r.level_type == level_type && r.kind == kind && (r.style == -1 || r.style == style) && (r.first == -1 || (r.first <= seq && seq <= r.last)))
            .map(|r| r.cels.as_slice())
    }

    pub fn level_by_name(&self, name: &str) -> Option<&LevelRow> {
        self.levels.iter().find(|l| l.name == name)
    }
    pub fn level_by_id(&self, id: i32) -> Option<&LevelRow> {
        self.levels.iter().find(|l| l.id == id)
    }
    /// objects.txt `AutoMap` cel of an objects record (None: 0 = no automap cel).
    pub fn object_cel(&self, record: i32) -> Option<u16> {
        usize::try_from(record).ok().and_then(|r| self.objects.get(r)).copied().filter(|c| *c != 0)
    }
    /// Objects record of a raw DS1 object id of a version > 5 DS1 of act `act` (1-based):
    /// ids >= 150 are `id - 150`, smaller ids go through objpreset.txt (SOURCE,
    /// `DRLGPRESET_ParseDS1File`; same rule as objcol `ds1_object_record`).
    pub fn ds1_object_record(&self, act: i32, id: i32) -> Option<i32> {
        if id >= 150 { Some(id - 150) } else { self.objpreset.get(&(act, id)).copied() }
    }
}

/// One automap cell: plan tile position (an object's sub-tile position is fractional) and its
/// candidate cels (1..=4; the chosen one is rolled at reveal, [`Reveal`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub tile: [f32; 2],
    pub cands: [u16; 4],
    pub n: u8,
    /// [`KIND_FLOOR`], [`KIND_WALL`] or [`KIND_OBJECT`] in screen reveal order.
    pub kind: u8,
    /// A wall tile of type 0x10 or above (lower walls); its classic pixel key sits 0x18 lower
    /// ([`Cell::pixel`]).
    pub lower: bool,
}

/// The classic automap cell
/// priorities (`gnAutoMapCellPriority`, (cel, priority) pairs set in `AUTOMAP_Init`; every other cel -1). SOURCE:
/// redivivus `D2Client/UI/Automap.cpp` (public legacy code reconstruction of the 1.14d client); D2R parity HYPOTHESIS.
const CELL_PRIORITY: [(u16, i8); 49] = [
    (0x0, 0), (0x1, 0), (0x2, 0), (0x3, 0), (0x6, 1), (0x7, 1), (0x8, 1), (0xb, 2), (0xc, 2), (0xd, 3), (0xe, 3),
    (0x14, 4), (0x26, 4), (0x15, 5), (0x27, 5), (0x2e, 6), (0x2f, 6), (0x30, 6), (0x31, 6), (0x33, 7), (0x34, 7),
    (0x35, 7), (0x36, 7), (0x3c, 8), (0x46, 8), (0x3d, 9), (0x47, 9), (0x78, 10), (0xa9, 10), (0xab, 10), (0x79, 11),
    (0xaa, 11), (0xac, 11), (0x101, 12), (0x102, 12), (0x103, 12), (0x10a, 13), (0x10b, 13), (0x151, 14), (0x152, 14),
    (0x1d8, 15), (0x1d9, 15), (0x1da, 15), (0x1db, 15), (0x208, 16), (0x209, 16), (0x20a, 16), (0x215, 17), (0x216, 17),
];

fn cell_priority(cel: u16) -> i32 {
    CELL_PRIORITY.iter().find(|p| p.0 == cel).map_or(-1, |p| p.1 as i32)
}

/// `D2R_AUTOMAP_CLASSIC_ORDER=0`: draw the cells in reveal order.
pub fn classic_order_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_AUTOMAP_CLASSIC_ORDER").map_or(true, |v| v.trim() != "0"))
}

impl Cell {
    /// Only tile rules use the shared random sequence, even when a rule has just one choice.
    /// An object's AutoMap field already supplies the final cel.
    fn choose_cel(&self, rng: &mut Seed) -> u16 {
        if self.kind == KIND_OBJECT {
            return self.cands[0];
        }
        self.cands[rng.limited(self.n as i32) as usize]
    }

    /// The classic automap pixel key `[xPixel, yPixel]` (redivivus `AUTOMAP_RevealTile`: the tile through
    /// `CoordsMiniMapToScreen` ((x - y) * 80, (x + y) * 80 >> 1) / 10, +0x18 for tile type >= 0x10;
    /// `AUTOMAP_AddCellForUnit`: the object's subtile through `CoordsMapToScreen` ((x - y) * 16, (x + y) * 8) / 10,
    /// x + 1, y - 3). Plan tiles instead of world tiles: the constant origin keeps the order (the truncation of
    /// negative object keys may differ by one pixel).
    pub fn pixel(&self) -> [i32; 2] {
        if self.kind == KIND_OBJECT {
            let (x, y) = ((self.tile[0] * 5.).round() as i32, (self.tile[1] * 5.).round() as i32);
            [(x - y) * 16 / 10 + 1, (x + y) * 8 / 10 - 3]
        } else {
            let (x, y) = (self.tile[0] as i32, self.tile[1] as i32);
            [(x - y) * 80 / 10, ((x + y) * 80 >> 1) / 10 + if self.lower { 0x18 } else { 0 }]
        }
    }
}

pub const KIND_FLOOR: u8 = 0;
pub const KIND_WALL: u8 = 1;
pub const KIND_OBJECT: u8 = 2;

/// Classic `AUTOMAP_RevealUnitsInRoom` class rules for an object's cell (module note). `act`: 0-based act of the
/// room's level; `level`: levels.txt Id of the room's level. Off switch `D2R_AUTOMAP_OBJECT_ACTS=0`.
pub fn object_cell_allowed(record: i32, act: i32, level: i32) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var("D2R_AUTOMAP_OBJECT_ACTS").map_or(true, |v| v.trim() != "0")) {
        return true;
    }
    match record {
        0x10b => act == 2 || act == 3, // Bank: ACT_III / ACT_IV only
        0x16e => false,                // Sewer stairs: the live mode gates cel 223. Trapdoor 74 shares that art.
        0x192 => level == 74,          // LEVEL_ArcaneSanctuary only
        _ => true,
    }
}

/// One DRLG room: plan tile rect `[x, y, w, h]`, its level and its cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Room {
    pub rect: [i32; 4],
    /// levels.txt Id (0 = unknown).
    pub level: i32,
    pub cells: std::ops::Range<u32>,
    /// SOURCE: revealed at level init (preset level with LvlPrest AutoMap set).
    pub at_init: bool,
    /// Warp-slot bits `0x10 << k` (k = vis slot of the room's level).
    pub warp: u32,
}

/// Act link arrays per levels.txt Id: (vis, warp).
pub type Links = BTreeMap<i32, ([i32; 8], [i32; 8])>;

/// Immutable automap of one plan (shared by the reveal and the renderer).
#[derive(Clone, Debug, Default)]
pub struct AutomapGrid {
    pub cells: Vec<Cell>,
    /// Sorted cell IDs of fixed wall partners added for already revealed presets.
    /// These extra pictures have no independent tile roll.
    pub fixed_wall_cells: Vec<u32>,
    pub rooms: Vec<Room>,
    /// D2MOO rooms near (sorted by position), per room.
    pub near: Vec<Vec<u32>>,
    /// Every cel any candidate names (for the sprite atlas).
    pub cels: Vec<u16>,
    /// Tiles skipped by the MAPTILE_HIDDEN HYPOTHESIS.
    pub hidden_skipped: usize,
    /// Each level's room list (`pFirstRoomEx` order = reverse creation order), levels in plan order.
    pub level_rooms: Vec<(i32, Vec<u32>)>,
    /// The act links used for the cross-level rooms near (empty for one level).
    pub links: Links,
    /// Cross-level near rooms: how they were found (start line text).
    pub cross_level: String,
    /// The plan's act, 0-based (the Auto opacity mode, [`fade_alpha`]).
    pub act: u8,
    /// The town pictures of Lut Gholein, the Pandemonium Fortress and Harrogath ([`town_cels`]), shown from the
    /// level init on, drawn over the cells.
    pub towns: Vec<TownCel>,
    /// Town Bank (`objects.txt` record 267, `0x10B`) `(level_id, plan_tile)` from the town
    /// DS1 preset unit, so the automap's `"Stash"` label stays visible across large Acts I–V towns even when the
    /// server's `0x51` Bank unit is temporarily outside active room range.
    pub town_stash: Option<(i32, [f32; 2])>,
}

/// `AssetSource` over a plain reader (generator tables for the act link builder).
struct ReadSrc<'a>(&'a mut dyn FnMut(&str) -> Result<Vec<u8>, String>);
impl d2r_assets::source::AssetSource for ReadSrc<'_> {
    fn read(&mut self, p: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
        (self.0)(p).map(|b| d2r_assets::source::AssetBytes::new(p, b)).map_err(d2r_assets::Error)
    }
}

/// The act link builder's vis / warp arrays of `levels` for the plan's map seed.
pub fn act_links(plan: &MapPlan, levels: &[i32], read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> AutomapResult<Links> {
    let Some(map_seed) = plan.map_seed else { return err("plan without a map seed") };
    let t = super::outdoor_official::Tables::load(&mut ReadSrc(read)).map_err(|e| Error(format!("generator tables: {e:?}")))?;
    let act = super::acts::act_create(&t, map_seed, plan.difficulty.unwrap_or(0) as usize, plan.act).map_err(|e| Error(format!("act link builder: {e:?}")))?;
    Ok(levels.iter().map(|&l| (l, (act.vis(l), act.warp(l)))).collect())
}

/// `[name, [x, y, w, h]]` plan-tile rect of each level of a joined plan (viewer `plan_levels`).
pub type PlanLevels<'a> = &'a [(String, [i64; 4])];

/// A type-3 wall can also build a type-4 face (floor_writer_room::add_others).
/// Only supplement rooms revealed in full at init. Elsewhere the second face's
/// visibility is unknown. A hidden or merged wall cannot establish ownership.
fn fixed_partner(tables: &AutomapTables, level_type: usize, at_init: bool, d: &Ds1, i: usize, value: u32) -> Option<(u16, i32, i32)> {
    if !at_init || value & (0x8000_0000 | 4 | 1) != 1 {
        return None;
    }
    let style = ((value >> 20) & 63) as i32;
    let seq = ((value >> 8) & 255) as i32;
    if tables.candidates(level_type, 3, style, seq).is_some() {
        return None;
    }
    let &[cel] = tables.candidates(level_type, 4, style, seq)? else { return None };
    for wall in d.layers.iter().filter(|l| l.kind == LayerKind::Wall && l.index % 2 == 0) {
        if wall.values[i] != 0 && d.layer(LayerKind::Wall, wall.index + 1)?.values[i] == 4 {
            return None;
        }
    }
    Some((cel, style, seq))
}

impl AutomapGrid {
    fn choose_cell(&self, id: u32, rng: &mut Seed) -> u16 {
        let cell = &self.cells[id as usize];
        if self.fixed_wall_cells.binary_search(&id).is_ok() {
            cell.cands[0]
        } else {
            cell.choose_cel(rng)
        }
    }

    /// Build every room and cell of `plan`. `levels` names the joined plan's level rects (empty
    /// for a single-level plan: `plan.level` / `plan.level_type` then hold for every room).
    pub fn build(tables: &AutomapTables, plan: &MapPlan, levels: PlanLevels<'_>, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> AutomapResult<Self> {
        let show_hidden = std::env::var("D2R_AUTOMAP_HIDDEN").is_ok_and(|v| v == "show");
        let level_of = |x: i32, y: i32| -> Option<&LevelRow> {
            for (name, r) in levels {
                if (x as i64) >= r[0] && (x as i64) < r[0] + r[2] && (y as i64) >= r[1] && (y as i64) < r[1] + r[3] {
                    return tables.level_by_name(name);
                }
            }
            tables.level_by_id(plan.level as i32)
        };
        let wild_type = plan.level_type.unwrap_or(2);
        let mut out = AutomapGrid { act: plan.act, ..AutomapGrid::default() };
        let mut creates: Vec<(i32, i32, usize)> = Vec::new();
        // One room under construction: rect, level row, cells.
        struct Pending {
            rect: [i32; 4],
            level: i32,
            level_type: usize,
            at_init: bool,
            cells: Vec<Cell>,
            /// Instance / grid0 flags (warp bits added once the act links are known).
            flags: u32,
            preset: bool,
            /// Creation order: origin cell (row, column), room index inside the instance.
            create: (i32, i32, usize),
        }
        let mut rooms: Vec<Pending> = Vec::new();
        let mut hidden = 0usize;
        let push = |room: &mut Pending, x: f32, y: f32, kind: u32, value: u32, hidden: &mut usize| {
            if value == 0 || kind >= 20 {
                return;
            }
            if value >> 31 != 0 && !show_hidden {
                *hidden += 1;
                return;
            }
            let style = ((value >> 20) & 63) as i32;
            let seq = ((value >> 8) & 255) as i32;
            if let Some(c) = tables.candidates(room.level_type, kind as usize, style, seq) {
                let mut cands = [0u16; 4];
                cands[..c.len()].copy_from_slice(c);
                room.cells.push(Cell { tile: [x, y], cands, n: c.len() as u8, kind: if kind == 0 { KIND_FLOOR } else { KIND_WALL }, lower: kind >= 0x10 });
            }
        };
        // Preset pieces: their DRLG rooms (8x8 rooms over the instance, or one room).
        let mut ds1s: BTreeMap<String, Ds1> = BTreeMap::new();
        let mut partners: BTreeMap<usize, Vec<Cell>> = BTreeMap::new();
        let pick_tables = std::cell::OnceCell::new();
        let mut picker = super::special_tiles::PickReader::default();
        for piece in &plan.pieces {
            let def = piece.def as i32;
            let Some((files, size, automap)) = tables.presets.get(&def) else {
                return err(format!("lvlprest Def {def} missing"));
            };
            let Some(path) = files.get(piece.file as usize).cloned().flatten() else {
                return err(format!("lvlprest Def {def} has no File{}", piece.file + 1));
            };
            if !ds1s.contains_key(&path) {
                let b = read(&path).map_err(|e| Error(format!("{path}: {e}")))?;
                ds1s.insert(path.clone(), Ds1::parse(&b).map_err(|e| Error(format!("{path}: {e}")))?);
            }
            let d = &ds1s[&path];
            let size = piece.size_tiles.unwrap_or(*size);
            let [ox, oy] = piece.tile_origin();
            let lvl = level_of(ox, oy);
            let level = lvl.map_or(0, |l| l.id);
            let level_type = lvl.map_or(wild_type, |l| l.level_type).max(0) as usize;
            // SOURCE (D2MOO DrlgPreset level init): the three towns call the town automap callback instead of the
            // room callback (`pfTownAutomap(level, nPickedFile, nPosX + nWidth / 2, nPosY + nHeight / 2)`), so their
            // rooms are not revealed at the init; the walk reveals their cells as elsewhere.
            let preset_level = lvl.is_some_and(|l| l.drlg_type == 2);
            let town = lvl.filter(|_| preset_level).and_then(|l| town_grid(l.id));
            let at_init = *automap && preset_level && town.is_none();
            if *automap && town.is_some() {
                out.towns.extend(town_cels(level, piece.file, [ox + size[0] / 2, oy + size[1] / 2]));
            }
            let first = rooms.len();
            for (k, r) in piece.room_rects(size).into_iter().enumerate() {
                rooms.push(Pending { rect: r, level, level_type, at_init, cells: vec![], flags: piece.room_flags, preset: true, create: (oy.div_euclid(8), ox.div_euclid(8), k) });
            }
            let room_of = |rooms: &[Pending], x: i32, y: i32| (first..rooms.len()).find(|&i| {
                let r = rooms[i].rect;
                x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3]
            });
            // Retail minimap south fence comparison, seed 1583223201:
            // DS1 wall layers are (SizeX + 1) x (SizeY + 1); the +1 south row (z = d.height - 1) and east column
            // (x = d.width - 1) hold perimeter walls such as TownS1.ds1 row z = 40 (39 south fence + SW stone wall
            // tiles). Include that wall seam in the adjacent border room of the preset while preserving exact (tx, ty).
            // Off: D2R_AUTOMAP_WALL_SEAM=0.
            let wall_seam = std::env::var_os("D2R_AUTOMAP_WALL_SEAM").is_none_or(|v| v != "0");
            for layer in &d.layers {
                if layer.kind != LayerKind::Floor && !(layer.kind == LayerKind::Wall && layer.index % 2 == 0) {
                    continue;
                }
                let types = if layer.kind == LayerKind::Wall {
                    Some(d.layer(LayerKind::Wall, layer.index + 1).ok_or_else(|| Error(format!("{path}: wall layer {} without orientation", layer.index)))?)
                } else {
                    None
                };
                let z_end = if types.is_some() && wall_seam { d.height } else { d.height - 1 };
                let x_end = if types.is_some() && wall_seam { d.width } else { d.width - 1 };
                for z in 0..z_end {
                    for x in 0..x_end {
                        let i = (z * d.width + x) as usize;
                        let (tx, ty) = (ox + x, oy + z);
                        let rx = ox + x.min(size[0].saturating_sub(1));
                        let ry = oy + z.min(size[1].saturating_sub(1));
                        let Some(ri) = room_of(&rooms, rx, ry) else { continue };
                        let kind = types.map_or(0, |l| l.values[i]);
                        push(&mut rooms[ri], tx as f32, ty as f32, kind, layer.values[i], &mut hidden);
                        if kind != 3 || tx != rx || ty != ry {
                            continue;
                        }
                        let Some((cel, style, seq)) = fixed_partner(tables, level_type, at_init, d, i, layer.values[i]) else { continue };
                        // Validate against the room's masked libraries, not the DS1 file list.
                        // Missing data only withholds this optional picture.
                        let mut src = ReadSrc(read);
                        let Some(picks) = pick_tables.get_or_init(|| super::special_tiles::PickTables::load(&mut src).ok()) else { continue };
                        let Ok(paths) = picks.room_dt1_list(level_type as i64, def as i64) else { continue };
                        if paths.iter().any(|path| picker.dt1(&mut src, path).is_ok_and(|tiles| {
                            tiles.iter().any(|t| (t.kind, t.style, t.sequence) == (4, style, seq))
                        })) {
                            partners.entry(ri).or_default().push(Cell {
                                tile: [tx as f32, ty as f32], cands: [cel, 0, 0, 0], n: 1, kind: KIND_WALL, lower: false,
                            });
                        }
                    }
                }
            }
        }
        // Out rooms (8x8 owned tiles of each 9x9 array): per tile floor then wall.
        for (wi, room) in plan.wild.rooms.iter().enumerate() {
            if room.floor.len() != 81 || room.wall.len() != 81 || room.tile_type.len() != 81 {
                return err(format!("out room {},{}: expected 9x9 arrays", room.x, room.y));
            }
            let (ox, oy) = (room.x * 8, room.y * 8);
            let lvl = level_of(ox, oy);
            let mut p = Pending { rect: [ox, oy, 8, 8], level: lvl.map_or(plan.level as i32, |l| l.id), level_type: lvl.map_or(wild_type, |l| l.level_type).max(0) as usize, at_init: false, cells: vec![], flags: plan.wild.room_flags.get(wi).copied().unwrap_or(0), preset: false, create: (room.y, room.x, 0) };
            for z in 0..8 {
                for x in 0..8 {
                    let i = z * 9 + x;
                    let (tx, ty) = ((ox + x as i32) as f32, (oy + z as i32) as f32);
                    push(&mut p, tx, ty, 0, room.floor[i], &mut hidden);
                    push(&mut p, tx, ty, room.tile_type[i], room.wall[i], &mut hidden);
                }
            }
            rooms.push(p);
        }
        // Objects: preset units (plan subtiles) and out-room units (tiles + ORIGIN_TILE).
        let room_at = |rooms: &[Pending], x: f32, y: f32| {
            let (x, y) = (x.floor() as i32, y.floor() as i32);
            rooms.iter().position(|p| x >= p.rect[0] && x < p.rect[0] + p.rect[2] && y >= p.rect[1] && y < p.rect[1] + p.rect[3])
        };
        let mut objects: Vec<(i32, [f32; 2])> = Vec::new();
        for u in plan.preset_units.iter().filter(|u| u.unit_type == 2) {
            if let Some(rec) = u.objects_record {
                objects.push((rec, [u.subtile[0] as f32 / 5., u.subtile[1] as f32 / 5.]));
            }
        }
        let o = super::world::ORIGIN_TILE;
        for u in plan.wild.units.iter().filter(|u| u.unit_type == 2) {
            // Every Act I lvlsub file is a version > 5 DS1 (objcol GameFiles test).
            let Some(rec) = tables.ds1_object_record(plan.act as i32 + 1, u.id) else { continue };
            objects.push((rec, [(u.room[0] as i64 - o[0]) as f32 + u.subtile[0] as f32 / 5., (u.room[1] as i64 - o[1]) as f32 + u.subtile[1] as f32 / 5.]));
        }
        for (rec, t) in objects {
            let Some(ri) = room_at(&rooms, t[0], t[1]) else { continue };
            if rec == 0x10b && out.town_stash.is_none() {
                out.town_stash = Some((rooms[ri].level, t));
            }
            if let Some(cel) = tables.object_cel(rec) {
                if !object_cell_allowed(rec, plan.act as i32, rooms[ri].level) {
                    continue;
                }
                rooms[ri].cells.push(Cell { tile: t, cands: [cel, 0, 0, 0], n: 1, kind: KIND_OBJECT, lower: false });
            }
        }
        // Act links (vis / warp) for the cross-level rooms near of a joined plan.
        let mut level_ids: Vec<i32> = Vec::new();
        for p in &rooms {
            if !level_ids.contains(&p.level) {
                level_ids.push(p.level);
            }
        }
        if level_ids.len() > 1 {
            match act_links(plan, &level_ids, read) {
                Ok(l) => {
                    out.cross_level = format!("warp links of levels {level_ids:?} from the act link builder (map seed {})", plan.map_seed.unwrap_or(0));
                    out.links = l;
                }
                Err(e) => out.cross_level = format!("OFF ({e}): rooms near stay inside each level"),
            }
        } else {
            out.cross_level = "one level".into();
        }
        for (ri, p) in rooms.into_iter().enumerate() {
            let start = out.cells.len() as u32;
            out.cells.extend(p.cells);
            if let Some(extra) = partners.remove(&ri) {
                for cell in extra {
                    if !out.cells[start as usize..].iter().any(|c| c.kind == KIND_WALL && c.tile == cell.tile) {
                        out.fixed_wall_cells.push(out.cells.len() as u32);
                        out.cells.push(cell);
                    }
                }
            }
            let mut warp = p.flags & WARP_MASK;
            if p.preset {
                if let Some((vis, w)) = out.links.get(&p.level) {
                    for k in 0..8 {
                        if vis[k] != 0 && w[k] == -1 {
                            warp |= 0x10 << k;
                        }
                    }
                }
            }
            out.rooms.push(Room { rect: p.rect, level: p.level, cells: start..out.cells.len() as u32, at_init: p.at_init, warp });
            creates.push(p.create);
        }
        out.level_rooms = level_lists(&out.rooms, &creates);
        out.near = near_lists(&out.rooms, &out.level_rooms, &out.links);
        let mut cels: Vec<u16> = out.cells.iter().flat_map(|c| c.cands[..c.n as usize].iter().copied()).collect();
        cels.sort_unstable();
        cels.dedup();
        out.cels = cels;
        out.hidden_skipped = hidden;
        Ok(out)
    }

    /// Index of the room holding plan tile `(x, y)`.
    pub fn room_at(&self, x: i32, y: i32) -> Option<u32> {
        self.rooms.iter().position(|r| x >= r.rect[0] && x < r.rect[0] + r.rect[2] && y >= r.rect[1] && y < r.rect[1] + r.rect[3]).map(|i| i as u32)
    }
}

/// A town picture set: the AutoMapPanel field of the installed layouts that names its files (SOURCE field names:
/// `automaphd.json` lists the HD sprites, `automap.json` the classic DC6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TownSet {
    /// `tilesAct2TownFilename`: HD `Act2TownW`, `Act2TownN` (20 frames each); classic `Act2Map` (40 cels).
    Act2,
    /// `tilesAct4TownFilename`: HD `Act4Town`; classic `Act4Map`.
    Act4,
    /// `tilesAct5TownFilename`: HD `Act5Town`; classic `ExTnMap`.
    Act5,
}

impl TownSet {
    /// The layout field.
    pub fn field(self) -> &'static str {
        match self {
            TownSet::Act2 => "tilesAct2TownFilename",
            TownSet::Act4 => "tilesAct4TownFilename",
            TownSet::Act5 => "tilesAct5TownFilename",
        }
    }
    /// Classic cels per HD file: the classic Act2Map's 40 cels are the two halves, one HD file each (HYPOTHESIS: HD
    /// file k holds classic cels 20k..20k+19, from the field order west, north and the 20 frames of each file).
    pub fn per_file(self) -> u16 {
        match self {
            TownSet::Act2 => 20,
            TownSet::Act4 => 4,
            TownSet::Act5 => 6,
        }
    }
}

/// The picture grid of a town (classic client `AUTOMAP_RevealTownCallback`; PUBLIC LEGACY CODE RECONSTRUCTION:
/// redivivus `Source/D2Client/UI/Automap.cpp` (legacy 1.14d reconstruction) and d2decomped PR #297 / issue #691, which
/// agree). No data file holds these values: the level ids, grids, steps and offsets are the client's code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TownGrid {
    /// levels.txt Id.
    pub level: i32,
    pub set: TownSet,
    /// Columns x rows of pictures.
    pub grid: [i32; 2],
    /// Picture step in classic automap pixels.
    pub step: [i32; 2],
    /// The callback's x origin and y offset.
    pub origin: [i32; 2],
    /// Classic cel numbers left out (Lut Gholein's empty pictures, `gaLuthGoleinTownCells`).
    pub skip: &'static [u16],
}

/// Lut Gholein (40), the Pandemonium Fortress (103) and Harrogath (109); D2R parity is a HYPOTHESIS.
pub const TOWN_GRIDS: [TownGrid; 3] = [
    TownGrid { level: 40, set: TownSet::Act2, grid: [5, 4], step: [160, 100], origin: [53, -81], skip: &[0, 10, 15, 16, 19, 20, 25, 30, 35, 36, 39] },
    TownGrid { level: 103, set: TownSet::Act4, grid: [2, 2], step: [136, 90], origin: [-3, -50], skip: &[] },
    TownGrid { level: 109, set: TownSet::Act5, grid: [3, 2], step: [180, 170], origin: [-20, -155], skip: &[] },
];

/// The town grid of level `level`, if it has a town picture.
pub fn town_grid(level: i32) -> Option<&'static TownGrid> {
    TOWN_GRIDS.iter().find(|g| g.level == level)
}

/// One town picture: drawn after the floors, walls and objects of the layer (the classic `AUTOMAP_DrawMap` draws the
/// layer's extras tree last, with the town DC6).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TownCel {
    /// The level centre, plan tiles (the callback's point).
    pub centre: [f32; 2],
    pub set: TownSet,
    /// Classic cel number (Act2Map 0..39, Act4Map 0..3, ExTnMap 0..5).
    pub cel: u16,
    /// The cel's draw point minus the centre's point, classic automap pixels.
    pub px: [i32; 2],
}

impl TownCel {
    /// (HD file index in the layout field's list, frame in that file).
    pub fn file_frame(&self) -> (usize, u16) {
        let n = self.set.per_file();
        (usize::from(self.cel / n), self.cel % n)
    }
}

/// The classic tile-to-automap transform (`CoordsMiniMapToScreen` then / 10; redivivus
/// `Source/D2Common/Drlg/Transform.cpp`: x' = (x - y) * 80, y' = (x + y) * 40), classic automap pixels.
pub fn tile_px(t: [i32; 2]) -> [i32; 2] {
    [(t[0] - t[1]) * 80 / 10, (t[0] + t[1]) * 40 / 10]
}

/// The town callback's pictures (source above): `picked_file` = the preset's picked DS1 (`nPickedFile`, index into
/// File1..File6; Lut Gholein starts at cel 0 when it is 1 = File2 `LutW.ds1`, else at cel 20), `centre` = level
/// rect origin + size / 2 in tiles. Empty for other levels.
///
/// Callback, per row and column: x = cx - (stepX * columns / 2 + originX) + column * stepX,
/// y = cy - stepY * rows / 2 - offsetY + row * stepY, with (cx, cy) = [`tile_px`] of the centre; the cel number
/// counts through the grid row by row, skipped cels included.
pub fn town_cels(level: i32, picked_file: u8, centre: [i32; 2]) -> Vec<TownCel> {
    let Some(g) = town_grid(level) else { return Vec::new() };
    let mut cel: u16 = match g.set {
        TownSet::Act2 if picked_file != 1 => 20,
        _ => 0,
    };
    let x0 = -(g.step[0] * g.grid[0] / 2 + g.origin[0]);
    let y0 = -(g.step[1] * g.grid[1]) / 2 - g.origin[1];
    let mut out = Vec::new();
    for row in 0..g.grid[1] {
        for col in 0..g.grid[0] {
            if !g.skip.contains(&cel) {
                out.push(TownCel { centre: [centre[0] as f32, centre[1] as f32], set: g.set, cel, px: [x0 + col * g.step[0], y0 + row * g.step[1]] });
            }
            cel += 1;
        }
    }
    out
}

/// The layout's file names of a town set (`automaphd.json` / `automap.json` field: one name or a list), in field
/// order. `fields` = the AutoMapPanel `fields` object.
pub fn town_files(fields: &serde_json::Value, set: TownSet) -> Vec<String> {
    match &fields[set.field()] {
        serde_json::Value::String(s) => vec![s.clone()],
        serde_json::Value::Array(a) => a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    }
}

/// A DC6 frame header (classic `Act2Map.dc6` etc.): (width, height, offset x, offset y). PUBLIC DOCUMENTATION (the
/// DC6 format: a 24-byte header with the direction and frame counts at bytes 16 and 20, a frame pointer table, then
/// per frame flip, width, height, offset x, offset y).
pub fn dc6_frame(b: &[u8], frame: usize) -> Option<(u32, u32, i32, i32)> {
    let u = |o: usize| b.get(o..o + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]));
    let frames = (u(16)? as usize).checked_mul(u(20)? as usize)?;
    if frame >= frames {
        return None;
    }
    let p = u(24 + frame * 4)? as usize;
    Some((u(p + 4)?, u(p + 8)?, u(p + 12)? as i32, u(p + 16)? as i32))
}

/// D2MOO gap of two tile rects on one axis (`a.x - b.w - b.x` when a is right of b).
fn gap(a: [i32; 4], b: [i32; 4], axis: usize) -> i32 {
    let (ap, aw, bp, bw) = (a[axis], a[axis + 2], b[axis], b[axis + 2]);
    if ap >= bp { ap - bw - bp } else { bp - aw - ap }
}

/// Warp-slot bits of the room flags (`DRLGROOMFLAG_HAS_WARP_0..7`).
pub const WARP_MASK: u32 = 0xFF0;

/// Each level's room list in `pFirstRoomEx` order: `DRLGROOM_AddRoomExToLevel` prepends, so
/// the reverse of the creation order `create` (row, column, index), levels in room order.
pub fn level_lists(rooms: &[Room], create: &[(i32, i32, usize)]) -> Vec<(i32, Vec<u32>)> {
    let mut out: Vec<(i32, Vec<u32>)> = Vec::new();
    for (i, r) in rooms.iter().enumerate() {
        match out.iter_mut().find(|(l, _)| *l == r.level) {
            Some((_, v)) => v.push(i as u32),
            None => out.push((r.level, vec![i as u32])),
        }
    }
    for (_, v) in &mut out {
        v.sort_by_key(|&i| std::cmp::Reverse((create[i as usize], i)));
    }
    out
}

fn near(a: [i32; 4], b: [i32; 4]) -> bool {
    gap(a, b, 0) < NEAR_GAP && gap(a, b, 1) < NEAR_GAP
}

/// D2MOO `DRLGROOM_InitNearRooms`: the rooms of the room's level in list order within the gap
/// (itself included), sorted; then the warp-linked rooms of other levels
/// (`DRLGROOM_LinkNearRoomsByWarp`, each addition followed by a full re-sort).
pub fn near_lists(rooms: &[Room], level_rooms: &[(i32, Vec<u32>)], links: &Links) -> Vec<Vec<u32>> {
    let list = |l: i32| level_rooms.iter().find(|(x, _)| *x == l).map(|(_, v)| v.as_slice());
    (0..rooms.len())
        .map(|ai| {
            let a = &rooms[ai];
            let mut v: Vec<u32> = list(a.level).unwrap_or(&[]).iter().copied().filter(|&j| near(a.rect, rooms[j as usize].rect)).collect();
            sort_by_position(&mut v, rooms);
            if a.level != 133 && a.warp & WARP_MASK != 0 {
                if let Some((vis, warp)) = links.get(&a.level) {
                    for k in 0..8 {
                        if a.warp & (0x10 << k) == 0 || vis[k] == 0 {
                            continue;
                        }
                        let (target, dir) = (vis[k], warp[k]);
                        let (Some(dest), Some((dvis, _))) = (list(target), links.get(&target)) else { continue };
                        // DRLGROOM_LinkNearRoomsByWarp over the target level's list.
                        let link = |v: &mut Vec<u32>, slot: usize| -> bool {
                            let mut res = false;
                            for &b in dest {
                                if rooms[b as usize].warp & (0x10 << slot) == 0 {
                                    continue;
                                }
                                if dir == -1 {
                                    if near(a.rect, rooms[b as usize].rect) {
                                        v.push(b);
                                        sort_by_position(v, rooms);
                                        res = true;
                                    }
                                } else {
                                    v.push(b);
                                    sort_by_position(v, rooms);
                                    return true;
                                }
                            }
                            res
                        };
                        let returns = || (0..8).filter(|&i| dvis[i] == a.level);
                        if dir != -1 {
                            let ordinal = vis[..k].iter().filter(|&&id| id == target).count();
                            if returns().nth(ordinal).is_some_and(|slot| link(&mut v, slot)) {
                                continue;
                            }
                        }
                        for slot in returns() {
                            if link(&mut v, slot) {
                                break;
                            }
                        }
                    }
                }
            }
            v
        })
        .collect()
}

/// D2MOO `DRLGROOM_SortRoomListByPosition` (bubble sort, its exact swap test).
pub fn sort_by_position(list: &mut [u32], rooms: &[Room]) {
    let n = list.len();
    for _ in (1..n).rev() {
        for i in 0..n.saturating_sub(1) {
            let r1 = rooms[list[i + 1] as usize].rect;
            let r2 = rooms[list[i] as usize].rect;
            if r2[0] >= r1[0] + r1[2] || r2[1] >= r1[1] + r1[3] {
                list.swap(i, i + 1);
            }
        }
    }
}

/// Which walk reveal rule a session uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevealRule {
    /// STATIC (D2R 3.3): tiles the classic view has drawn, added while walking; see [`Screen`].
    Screen,
    /// The room rule (HYPOTHESIS): on a room change, the room and its rooms near, whole.
    Room,
}

impl RevealRule {
    /// `D2R_AUTOMAP_SCREEN_REVEAL=0` selects [`RevealRule::Room`]; default [`RevealRule::Screen`].
    pub fn from_env() -> Self {
        match std::env::var("D2R_AUTOMAP_SCREEN_REVEAL") {
            Ok(v) if v.trim() == "0" => Self::Room,
            _ => Self::Screen,
        }
    }
}

/// The classic view the D2R client's walk reveal measures, in classic client pixels (one tile =
/// a 160 x 80 diamond; tile `(x, y)` top corner at `(80 (x - y), 40 (x + y))`, the player at
/// `(80 (px - py), 40 (px + py))` for its fractional tile position).
///
/// STATIC (D2R 3.3.93847):
/// - the classic tile pass draws a tile when its top corner, relative to the view origin, lies in
///   `x in [-80, w + 80)`, `y in [-80, h - bottom)`, and then sets a "drawn" bit on the tile; the
///   origin is the player minus half the view rect (`w / 2`, `(h - 40) / 2`); the client's
///   classic screen is 800 x 600 (its other set mode is 640 x 480);
///   `bottom` is a client global whose static value is 47 (a UI function can change it: the
///   runtime value is UNRESOLVED);
/// - the automap update runs when the player has moved `(2 max + min) / 2 >= 80` client pixels
///   (`|dx|`, `|dy|`) since the last update; it then visits the rooms near the player's room
///   that lie in the player's level and adds a cell for every tile of those rooms whose drawn
///   bit is set (floors, then walls, then the room's objects); a tile with the hidden bit
///   (`MAPTILE_HIDDEN`) adds none;
/// - objects: the classic unit draw sets a "drawn" flag on the unit; the update adds the
///   object's cell once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub w: i32,
    pub h: i32,
    pub bottom: i32,
    pub step: i32,
}

impl Default for Screen {
    fn default() -> Self {
        Self { w: 800, h: 600, bottom: 47, step: 80 }
    }
}

impl Screen {
    /// Classic client pixels of a fractional plan tile position.
    pub fn client(t: [f32; 2]) -> [f32; 2] {
        [80. * (t[0] - t[1]), 40. * (t[0] + t[1])]
    }
    /// The view origin for the player at client pixels `p`.
    pub fn origin(&self, p: [f32; 2]) -> [f32; 2] {
        [p[0] - (self.w / 2) as f32, p[1] - ((self.h - 40) / 2) as f32]
    }
    /// Whether the classic pass draws the tile (or object) at plan tile position `t` for the
    /// player at client pixels `p`. HYPOTHESIS for objects: the unit draw's own culling is not
    /// traced; the object's position is tested like a tile's top corner. The tile's DT1 roof
    /// height term is not applied (HYPOTHESIS: 0 for floor and wall tiles).
    pub fn drawn(&self, t: [f32; 2], p: [f32; 2]) -> bool {
        let o = self.origin(p);
        let c = Self::client(t);
        let (x, y) = (c[0] - o[0], c[1] - o[1]);
        x >= -80. && x < (self.w + 80) as f32 && y >= -80. && y < (self.h - self.bottom) as f32
    }
    /// Whether a move from client pixels `a` to `b` triggers an automap update.
    pub fn moved(&self, a: [i32; 2], b: [i32; 2]) -> bool {
        let (dx, dy) = ((b[0] - a[0]).abs(), (b[1] - a[1]).abs());
        (if dx > dy { dy + 2 * dx } else { dx + 2 * dy }) / 2 >= self.step
    }
}

/// Per-session reveal state and the chosen cel of every revealed cell (deterministic: the
/// automap seed starts at (0, 666) per session and rolls in reveal order).
#[derive(Clone, Debug)]
pub struct Reveal {
    pub rule: RevealRule,
    pub screen: Screen,
    revealed: Vec<bool>,
    chosen: Vec<u16>,
    order: Vec<u32>,
    /// Revealed cells in reveal order (both rules).
    cell_order: Vec<u32>,
    /// Screen rule: drawn bit per cell (kept, as the tile's bit).
    drawn: Vec<bool>,
    /// Screen rule: client pixels of the last automap update.
    last_update: Option<[i32; 2]>,
    rng: Seed,
    current: Option<u32>,
    last_tile: Option<[i32; 2]>,
    /// Bumped on every change (renderer rebuild key).
    pub generation: u64,
}

pub const UNCHOSEN: u16 = u16::MAX;

impl Reveal {
    /// New session with the room rule (see [`Reveal::with_rule`]).
    pub fn new(map: &AutomapGrid) -> Self {
        Self::with_rule(map, RevealRule::Room)
    }

    /// New session: the automap seed (D2MOO InitSeed + InitLowSeed(0)) and the rooms revealed
    /// at level init (SOURCE, preset level with AutoMap), in the level's list order. With the
    /// screen rule each such room adds its floors, walls, objects (STATIC: the client's room
    /// routine, called with its reveal-all argument set).
    pub fn with_rule(map: &AutomapGrid, rule: RevealRule) -> Self {
        let mut s = Self {
            rule,
            screen: Screen::default(),
            revealed: vec![false; map.rooms.len()],
            chosen: vec![UNCHOSEN; map.cells.len()],
            order: vec![],
            cell_order: vec![],
            drawn: vec![false; map.cells.len()],
            last_update: None,
            rng: Seed::init_low(0),
            current: None,
            last_tile: None,
            generation: 0,
        };
        // DrlgPreset level init: pfAutomap per room of the level's list (pFirstRoomEx order).
        for (_, list) in &map.level_rooms {
            for &i in list {
                if map.rooms[i as usize].at_init {
                    s.reveal_room(map, i);
                }
            }
        }
        s
    }

    fn add_cell(&mut self, map: &AutomapGrid, c: u32) -> bool {
        if self.chosen[c as usize] != UNCHOSEN {
            return false;
        }
        self.chosen[c as usize] = map.choose_cell(c, &mut self.rng);
        self.cell_order.push(c);
        true
    }

    /// Visit floors before walls within each room. This determines who consumes each tile
    /// roll, independently of the layer and pixel order used later for drawing.
    fn room_cells(map: &AutomapGrid, room: u32) -> impl Iterator<Item = u32> + '_ {
        let r = map.rooms[room as usize].cells.clone();
        [KIND_FLOOR, KIND_WALL, KIND_OBJECT].into_iter().flat_map(move |k| r.clone().filter(move |&c| map.cells[c as usize].kind == k))
    }

    fn reveal_room(&mut self, map: &AutomapGrid, room: u32) -> bool {
        if std::mem::replace(&mut self.revealed[room as usize], true) {
            return false;
        }
        match self.rule {
            RevealRule::Room => {
                for c in map.rooms[room as usize].cells.clone() {
                    self.add_cell(map, c);
                }
            }
            RevealRule::Screen => {
                for c in Self::room_cells(map, room) {
                    self.add_cell(map, c);
                }
            }
        }
        self.order.push(room);
        self.generation += 1;
        true
    }

    /// Per frame: the player is at plan HD `(x, z)`. Returns whether anything new was revealed.
    pub fn update(&mut self, map: &AutomapGrid, hd: [f32; 2]) -> bool {
        if !hd.iter().all(|v| v.is_finite()) {
            return false;
        }
        match self.rule {
            RevealRule::Room => self.update_room(map, hd),
            RevealRule::Screen => self.update_screen(map, hd),
        }
    }

    /// Room rule (HYPOTHESIS): on a room change reveal its rooms near.
    fn update_room(&mut self, map: &AutomapGrid, hd: [f32; 2]) -> bool {
        let t = [(hd[0] / HD_PER_TILE).floor() as i32, (hd[1] / HD_PER_TILE).floor() as i32];
        if self.last_tile == Some(t) {
            return false;
        }
        self.last_tile = Some(t);
        let Some(room) = map.room_at(t[0], t[1]) else { return false };
        if self.current == Some(room) {
            return false;
        }
        self.current = Some(room);
        let mut any = false;
        for &n in &map.near[room as usize] {
            any |= self.reveal_room(map, n);
        }
        any
    }

    /// Screen rule ([`Screen`], STATIC): mark the cells the classic view draws this frame,
    /// then, after every 80 client pixels of movement, add the drawn cells of the rooms near the
    /// player's room in the player's level.
    /// HYPOTHESIS: the classic pass draws (and so marks) the rooms near the player's room (the
    /// draw list builder is not traced). HOST POLICY: the first call updates at once (the
    /// client's last-update position starts at 0, far from any player position); the two
    /// updates the client skips after its load step are not modelled. The footprint follows
    /// the player, never the viewer's camera, zoom or free-fly view.
    fn update_screen(&mut self, map: &AutomapGrid, hd: [f32; 2]) -> bool {
        let t = [hd[0] / HD_PER_TILE, hd[1] / HD_PER_TILE];
        let Some(room) = map.room_at(t[0].floor() as i32, t[1].floor() as i32) else { return false };
        let prev_level = self.current.map(|r| map.rooms[r as usize].level);
        self.current = Some(room);
        let level = map.rooms[room as usize].level;
        let level_changed = prev_level != Some(level);
        let p = Screen::client(t);
        for &n in &map.near[room as usize] {
            for c in map.rooms[n as usize].cells.clone() {
                if !self.drawn[c as usize] && self.screen.drawn(map.cells[c as usize].tile, p) {
                    self.drawn[c as usize] = true;
                }
            }
        }
        let pi = [p[0].round() as i32, p[1].round() as i32];
        if !level_changed && self.last_update.is_some_and(|a| !self.screen.moved(a, pi)) {
            return false;
        }
        self.last_update = Some(pi);
        let mut any = false;
        for &n in &map.near[room as usize] {
            if map.rooms[n as usize].level != level {
                continue;
            }
            let mut added = false;
            for c in Self::room_cells(map, n) {
                if self.drawn[c as usize] {
                    added |= self.add_cell(map, c);
                }
            }
            if added && !self.revealed[n as usize] {
                self.revealed[n as usize] = true;
                self.order.push(n);
            }
            any |= added;
        }
        if any {
            self.generation += 1;
        }
        any
    }

    /// Room rule: whether the room is revealed. Screen rule: whether it has a revealed cell.
    pub fn is_revealed(&self, room: u32) -> bool {
        self.revealed.get(room as usize).copied().unwrap_or(false)
    }
    /// Rooms in reveal order (screen rule: in the order their first cell was added).
    pub fn order(&self) -> &[u32] {
        &self.order
    }
    /// Revealed cells in reveal order.
    pub fn cell_order(&self) -> &[u32] {
        &self.cell_order
    }
    /// Whether the classic view has drawn cell `c` (screen rule).
    pub fn is_drawn(&self, c: u32) -> bool {
        self.drawn.get(c as usize).copied().unwrap_or(false)
    }
    /// The chosen cel of cell `c` (UNCHOSEN until revealed).
    pub fn chosen(&self, c: u32) -> u16 {
        self.chosen.get(c as usize).copied().unwrap_or(UNCHOSEN)
    }
    pub fn current_room(&self) -> Option<u32> {
        self.current
    }
    /// Revealed cells as (tile, cel), in reveal order.
    pub fn visible_cells<'a>(&'a self, map: &'a AutomapGrid) -> impl Iterator<Item = ([f32; 2], u16)> + 'a {
        self.cell_order.iter().map(move |&c| (map.cells[c as usize].tile, self.chosen[c as usize]))
    }

    /// The revealed cells (tile, cel) in the classic draw order. SOURCE (redivivus
    /// `D2Client/UI/Automap.cpp`, public legacy code reconstruction of the 1.14d client; D2R parity HYPOTHESIS):
    /// - `AUTOMAP_RevealRoom` puts floor tiles in the layer's `pFloors` tree, wall tiles in `pWalls`, unit cells in
    ///   `pObjects`; `AUTOMAP_DrawMap` draws `pFloors`, then `pWalls`, then `pObjects` (the town pictures, `pExtras`,
    ///   after them), so every wall and object draws over every floor cell of the map, whatever room revealed it.
    /// - `AUTOMAP_InsertCellIntoTree`: each tree is ordered by `yPixel`, then `xPixel` ([`Cell::pixel`]); at an
    ///   equal position a cel with a priority (`gnAutoMapCellPriority`) other than the present cel's sorts by cel
    ///   number, any other is rejected (the first one revealed stays). `AUTOMAP_DrawCellTree` draws in order.
    ///
    /// Off (`D2R_AUTOMAP_CLASSIC_ORDER=0`): [`Reveal::visible_cells`] (reveal order).
    pub fn drawn_cells(&self, map: &AutomapGrid) -> Vec<([f32; 2], u16)> {
        if !classic_order_on() {
            return self.visible_cells(map).collect();
        }
        // (layer, yPixel, xPixel) -> cels at that position in tree order.
        let mut trees: BTreeMap<(u8, i32, i32), Vec<(u16, [f32; 2])>> = BTreeMap::new();
        for &c in &self.cell_order {
            let (cell, cel) = (&map.cells[c as usize], self.chosen[c as usize]);
            let layer = match cell.kind {
                KIND_FLOOR => 0,
                KIND_WALL => 1,
                _ => 2,
            };
            let [x, y] = cell.pixel();
            let at = trees.entry((layer, y, x)).or_default();
            let p = cell_priority(cel);
            if !at.is_empty() && (p == -1 || at.iter().any(|&(o, _)| cell_priority(o) == p)) {
                continue; // equal key: rejected
            }
            let i = at.partition_point(|&(o, _)| o < cel);
            at.insert(i, (cel, cell.tile));
        }
        trees.into_values().flatten().map(|(cel, tile)| (tile, cel)).collect()
    }

    /// Returns revealed cells, optionally augmented non-destructively with every unrevealed cell
    /// of `full_reveal_level` (or every room in `map` when `full_reveal_all` is true).
    ///
    /// Does not mutate `self.revealed` or `self.cell_order`, so turning full reveal off cleanly
    /// restores the player's genuinely explored automap state.
    pub fn drawn_cells_with_full_reveal(
        &self,
        map: &AutomapGrid,
        full_reveal_level: Option<i32>,
        full_reveal_all: bool,
    ) -> Vec<([f32; 2], u16)> {
        if !full_reveal_all && full_reveal_level.is_none() {
            return self.drawn_cells(map);
        }
        let mut extra: Vec<(u32, u16)> = Vec::new();
        let mut preview_rng = Seed::init_low(0);
        for (room_idx, room) in map.rooms.iter().enumerate() {
            let include = full_reveal_all || full_reveal_level == Some(room.level);
            if !include {
                continue;
            }
            let _ = room_idx;
            for c in room.cells.clone() {
                if self.chosen[c as usize] != UNCHOSEN {
                    continue;
                }
                let cell = &map.cells[c as usize];
                if cell.n == 0 {
                    continue;
                }
                extra.push((c, map.choose_cell(c, &mut preview_rng)));
            }
        }
        if extra.is_empty() {
            return self.drawn_cells(map);
        }
        if !classic_order_on() {
            let mut out: Vec<([f32; 2], u16)> = self.visible_cells(map).collect();
            out.extend(extra.into_iter().map(|(c, cel)| (map.cells[c as usize].tile, cel)));
            return out;
        }
        let mut trees: BTreeMap<(u8, i32, i32), Vec<(u16, [f32; 2])>> = BTreeMap::new();
        let mut insert_cell = |c: u32, cel: u16| {
            let cell = &map.cells[c as usize];
            let layer = match cell.kind {
                KIND_FLOOR => 0,
                KIND_WALL => 1,
                _ => 2,
            };
            let [x, y] = cell.pixel();
            let at = trees.entry((layer, y, x)).or_default();
            let p = cell_priority(cel);
            if !at.is_empty() && (p == -1 || at.iter().any(|&(o, _)| cell_priority(o) == p)) {
                return;
            }
            let i = at.partition_point(|&(o, _)| o < cel);
            at.insert(i, (cel, cell.tile));
        };
        for &c in &self.cell_order {
            insert_cell(c, self.chosen[c as usize]);
        }
        for (c, cel) in extra {
            insert_cell(c, cel);
        }
        trees.into_values().flatten().map(|(cel, tile)| (tile, cel)).collect()
    }
}

/// The gameplay option "Automap Opacity" (settings key `AutoMapFade`, carousel states
/// No / Center / Everything / Auto = values 0..3).
///
/// SOURCE (installed `data/global/ui/layouts/automaphd.json`, AutoMapPanel fields and comments):
/// None uses maxOpacity 0.85, all uses the user's custom opacity, auto uses highOpacity 0.65 on
/// acts 1 and 3 (lowOpacity 0.5 on the minimap) and maxOpacity otherwise, center uses minOpacity
/// 0.25, lowOpacity and highOpacity as it gets farther from the player.
/// STATIC (D2R 3.3.93847): the setting default is 0 (No), range 0..3; the per-cell draw switch, the rings and
/// the minimap remap are ported in [`FadeState`] and [`fade_alpha`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Fade {
    #[default]
    No = 0,
    Center = 1,
    Everything = 2,
    Auto = 3,
}

impl Fade {
    pub fn from_value(v: i32) -> Self {
        match v.rem_euclid(4) {
            1 => Self::Center,
            2 => Self::Everything,
            3 => Self::Auto,
            _ => Self::No,
        }
    }
    /// `no | center | everything | yes | auto` or the settings value `0..3`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "no" | "0" => Some(Self::No),
            "center" | "centre" | "1" => Some(Self::Center),
            "everything" | "custom" | "yes" | "2" => Some(Self::Everything),
            "auto" | "3" => Some(Self::Auto),
            _ => None,
        }
    }
}

/// automaphd.json opacity fields (SOURCE, HD graphics). The classic layout automap.json has
/// 1.0 / 0.75 / 0.5 / 0.25 and "Fade all uses lowOpacity" (legacy graphics, not ported).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FadeOpacity {
    pub max: f32,
    pub high: f32,
    pub low: f32,
    pub min: f32,
}

impl Default for FadeOpacity {
    fn default() -> Self {
        Self { max: 0.85, high: 0.65, low: 0.5, min: 0.25 }
    }
}

/// Center rings: squared distances 35^2, 70^2, 105^2 (STATIC `cmp` constants 0x4c9, 0x1324,
/// 0x2b11) between the cell sprite centre and the player point, in the draw's screen space
/// (HYPOTHESIS: output pixels; the port applies them in output pixels).
pub const CENTER_RINGS: [f32; 3] = [1225., 4900., 11025.];

/// The client's two fade values: the current one (read by the draw) and the previous one.
///
/// STATIC: Center is not available on the minimap. The option change callback maps a new value
/// Center to Everything when the previous value was No, else to No (the carousel skips it in
/// both directions) and stores it as both values. The draw does the same remap when the current
/// value is Center on the minimap (layout switched after choosing Center) and keeps the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FadeState {
    pub cur: Fade,
    pub prev: Fade,
}

impl FadeState {
    /// Game start: both values = the stored setting.
    pub fn new(setting: Fade) -> Self {
        Self { cur: setting, prev: setting }
    }
    fn skip_center(&self) -> Fade {
        if self.prev == Fade::No { Fade::Everything } else { Fade::No }
    }
    /// The option change callback.
    pub fn set(&mut self, v: Fade, minimap: bool) -> Fade {
        let v = if minimap && v == Fade::Center { self.skip_center() } else { v };
        self.prev = v;
        self.cur = v;
        v
    }
    /// The draw's value for this frame.
    pub fn resolve(&mut self, minimap: bool) -> Fade {
        if minimap && self.cur == Fade::Center {
            self.cur = self.skip_center();
        }
        self.cur
    }
    /// The "Fade Automap" key (keybinds.json CfgAutoMapFade; STATIC): the draw remap, then the next
    /// value (wrapping after Auto), through the option change callback.
    pub fn cycle(&mut self, minimap: bool) -> Fade {
        let v = Fade::from_value(self.resolve(minimap) as i32 + 1);
        self.set(v, minimap)
    }
}

/// One automap cell's opacity (STATIC per-cell draw switch, HD graphics):
/// - No: `max`.
/// - Center: full-screen map and the default tile set only (minimap: see [`FadeState`]; the
///   act 2 / 4 / 5 town tile sets take `max`): `min` within ring 0, `low` within ring 1, `high`
///   within ring 2, `max` beyond. `d2` = squared distance (`None` = beyond).
/// - Everything: `custom / 100` clamped to 0..1 (the custom opacity slider, 0..100).
/// - Auto: acts 1 and 3 (0-based act 0 or 2) `high`, on the minimap `low`; other acts `max`.
pub fn fade_alpha(mode: Fade, o: &FadeOpacity, minimap: bool, default_tiles: bool, act: u8, custom: f32, d2: Option<f32>) -> f32 {
    match mode {
        Fade::No => o.max,
        Fade::Center if minimap || !default_tiles => o.max,
        Fade::Center => match d2 {
            Some(d) if d <= CENTER_RINGS[0] => o.min,
            Some(d) if d <= CENTER_RINGS[1] => o.low,
            Some(d) if d <= CENTER_RINGS[2] => o.high,
            _ => o.max,
        },
        Fade::Everything => (custom / 100.).clamp(0., 1.),
        Fade::Auto if act & !2 == 0 => {
            if minimap { o.low } else { o.high }
        }
        Fade::Auto => o.max,
    }
}

/// The automap shift (STATIC): the map centre is the player's client position / 10 plus this
/// offset, in automap units. The automap panel's key-down handler adds -16 / +16 for the arrow
/// keys (VK 0x25 left: x - 16, 0x26 up: y - 16, 0x27 right: x + 16, 0x28 down: y + 16). The offset
/// is cleared when the map opens with Center When Cleared on (settings key `AutoMap Centers`,
/// default 1), when the automap size mode changes, and at the automap init when the mode differs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shift {
    pub x: i32,
    pub y: i32,
}

impl Shift {
    pub const STEP: i32 = 16;
    /// An arrow key; false for other keys.
    pub fn key(&mut self, vk: usize) -> bool {
        match vk {
            0x25 => self.x -= Self::STEP,
            0x26 => self.y -= Self::STEP,
            0x27 => self.x += Self::STEP,
            0x28 => self.y += Self::STEP,
            _ => return false,
        }
        true
    }
    /// The map opens: Center When Cleared re-centres it on the player.
    pub fn open(&mut self, center_when_cleared: bool) {
        if center_when_cleared {
            *self = Self::default();
        }
    }
    /// The automap size mode changed.
    pub fn layout_changed(&mut self) {
        *self = Self::default();
    }
}

/// The automap options a profile stores: client `Settings.json` keys `AutoMapFade` (0..3),
/// `AutoMapFadeAllCustomOpacity` (0..100) and `AutoMap Centers` (0 / 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub fade: Fade,
    pub custom_opacity: i32,
    pub center_when_cleared: bool,
}

impl Settings {
    /// A new profile: the client's setting defaults (STATIC): No, 50, on.
    pub const NEW_PROFILE: Self = Self { fade: Fade::No, custom_opacity: 50, center_when_cleared: true };

    /// Saved values from a client `Settings.json` object. A missing or non-integer key keeps the
    /// new-profile default; values are clamped to the setting ranges (STATIC min / max).
    pub fn from_settings_json(v: &serde_json::Value) -> Self {
        let int = |k: &str| v.get(k).and_then(|x| x.as_i64());
        let d = Self::NEW_PROFILE;
        Self {
            fade: int("AutoMapFade").map_or(d.fade, |x| Fade::from_value(x.clamp(0, 3) as i32)),
            custom_opacity: int("AutoMapFadeAllCustomOpacity").map_or(d.custom_opacity, |x| x.clamp(0, 100) as i32),
            center_when_cleared: int("AutoMap Centers").map_or(d.center_when_cleared, |x| x.clamp(0, 1) == 1),
        }
    }
}

/// The run-time automap options: what the client keeps between the settings and the draw.
/// The host writes the public fields (Options rows) and calls [`Options::frame`] once per frame
/// with the current size mode and visibility, before drawing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// The Automap Opacity setting.
    pub fade: Fade,
    /// Custom Opacity (0..100).
    pub custom_opacity: f32,
    pub center_when_cleared: bool,
    state: FadeState,
    applied: Fade,
    now: Fade,
    shift: Shift,
    minimap: bool,
    visible: bool,
}

impl Options {
    /// Game start (automap init): both fade values from the setting, no shift.
    pub fn new(s: Settings, minimap: bool, visible: bool) -> Self {
        let mut o = Self {
            fade: s.fade,
            custom_opacity: s.custom_opacity as f32,
            center_when_cleared: s.center_when_cleared,
            state: FadeState::new(s.fade),
            applied: s.fade,
            now: s.fade,
            shift: Shift::default(),
            minimap,
            visible,
        };
        o.now = o.state.resolve(minimap);
        o
    }

    /// One frame: a full screen / minimap change clears the shift (STATIC size mode change; the
    /// minimap side is HYPOTHESIS: no clear); opening re-centres with Center When Cleared; a new
    /// Automap Opacity value goes through the option callback; then the draw's minimap remap.
    /// `fade` then holds the stored setting (a minimap remap changes it; the host persists it).
    /// Returns whether the drawn mode changed.
    pub fn frame(&mut self, minimap: bool, visible: bool) -> bool {
        if minimap != self.minimap {
            self.shift.layout_changed();
            self.minimap = minimap;
        }
        if visible && !self.visible {
            self.shift.open(self.center_when_cleared);
        }
        self.visible = visible;
        if self.fade != self.applied {
            self.state.set(self.fade, minimap);
            self.applied = self.fade;
        }
        let now = self.state.resolve(minimap);
        // The client stores both the callback's and the draw's result in the setting (STATIC).
        self.fade = now;
        self.applied = now;
        let changed = now != self.now;
        self.now = now;
        changed
    }

    /// An arrow key while the map is shown (STATIC panel handler); false otherwise.
    pub fn key(&mut self, vk: usize) -> bool {
        self.visible && self.shift.key(vk)
    }

    /// The "Fade Automap" key (HYPOTHESIS: this command runs the client's fade cycle): next mode,
    /// written to the setting.
    pub fn cycle_fade(&mut self) -> Fade {
        let v = self.state.cycle(self.minimap);
        self.fade = v;
        self.applied = v;
        self.now = v;
        v
    }

    /// The mode the draw uses.
    pub fn mode(&self) -> Fade {
        self.now
    }

    pub fn shift(&self) -> Shift {
        self.shift
    }

    /// The draw's alpha outside the Center rings (and for the player marker), and whether the
    /// Center rings apply.
    pub fn alpha(&self, act: u8) -> (f32, bool) {
        let o = FadeOpacity::default();
        (fade_alpha(self.now, &o, self.minimap, true, act, self.custom_opacity, None), self.now == Fade::Center && !self.minimap)
    }

    /// One cell's alpha at squared screen distance `d2` from the player point.
    pub fn cell_alpha(&self, act: u8, d2: f32) -> f32 {
        fade_alpha(self.now, &FadeOpacity::default(), self.minimap, true, act, self.custom_opacity, Some(d2))
    }
}

// ---------------------------------------------------------------------------------------------
// Show Terror Zones (Gameplay option, automap info text). Evidence: STATIC, installed
// data/hd/global/excel/desecratedzones.json, hudwarningshd.json, levels.txt, levelgroups.txt and
// the ui.json strings (SOURCE).

/// The stored "Show Terror Zones" setting: client `Settings.json` key `AutoMap Desecrated Zone`
/// (STATIC setting object: default 1, range 0..1). A missing or non-integer value keeps the default.
pub fn show_terror_zones_from_settings_json(v: &serde_json::Value) -> bool {
    v.get("AutoMap Desecrated Zone").and_then(|x| x.as_i64()).map_or(true, |x| x.clamp(0, 1) == 1)
}

/// SHA-1 of the 8 little-endian bytes of `key`; the first digest word read little-endian
/// (STATIC: the schedule's hash, standard SHA-1 constants).
pub fn terror_hash(key: u64) -> u32 {
    let mut block = [0u8; 64];
    block[..8].copy_from_slice(&key.to_le_bytes());
    block[8] = 0x80;
    block[56..].copy_from_slice(&64u64.to_be_bytes());
    let mut w = [0u32; 80];
    for (i, c) in block.chunks_exact(4).enumerate() {
        w[i] = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
    }
    for i in 16..80 {
        w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
    }
    let h0 = 0x67452301u32;
    let (mut a, mut b, mut c, mut d, mut e) = (h0, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32, 0xc3d2e1f0u32);
    for (i, wi) in w.iter().enumerate() {
        let (f, k) = match i {
            0..=19 => ((b & c) | (!b & d), 0x5a827999u32),
            20..=39 => (b ^ c ^ d, 0x6ed9eba1),
            40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
            _ => (b ^ c ^ d, 0xca62c1d6),
        };
        let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = t;
    }
    h0.wrapping_add(a).swap_bytes()
}

/// "YYYY-MM-DD HH:MM:SS" as Unix seconds (the config's `start_time_utc` / `end_time_utc`;
/// HYPOTHESIS: read as UTC, as the key names say).
pub fn utc_seconds(s: &str) -> Option<i64> {
    let (date, time) = s.trim().split_once(' ')?;
    let d: Vec<i64> = date.split('-').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let t: Vec<i64> = time.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    if d.len() != 3 || t.len() != 3 {
        return None;
    }
    // Days from civil date (proleptic Gregorian).
    let (y, m, day) = (d[0] - i64::from(d[1] <= 2), d[1], d[2]);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + t[0] * 3600 + t[1] * 60 + t[2])
}

/// One difficulty's terrorized level bounds (desecratedzones.json `game_difficulties`).
#[derive(Clone, Debug, PartialEq)]
pub struct TerrorBounds {
    /// `expansion` or `rotw`.
    pub version: String,
    /// 0 normal, 1 nightmare, 2 hell.
    pub difficulty: u8,
    pub ladder: bool,
    pub non_ladder: bool,
    pub min: i32,
    pub max: i32,
    pub boost_level: i32,
    pub boost_experience_percent: i32,
}

/// One scheduled zone: its id and level ids, in file order.
#[derive(Clone, Debug, PartialEq)]
pub struct TerrorZone {
    pub id: String,
    pub levels: Vec<u32>,
}

/// One schedule (`desecrated_zones[i]`).
#[derive(Clone, Debug, PartialEq)]
pub struct TerrorConfig {
    pub start: i64,
    /// None = open-ended (`end_time_utc` empty).
    pub end: Option<i64>,
    pub seed: u64,
    pub zone_minutes: i64,
    pub break_minutes: i64,
    pub zones: Vec<TerrorZone>,
    pub bounds: Vec<TerrorBounds>,
}

impl TerrorConfig {
    fn period(&self) -> i64 {
        (self.zone_minutes + self.break_minutes) * 60
    }

    /// The schedule slot at `now` (STATIC): `(now - start) / ((zone + break) * 60)`; None before the
    /// start, after the end, or inside a break.
    pub fn slot(&self, now: i64) -> Option<i64> {
        let p = self.period();
        if p <= 0 || now < self.start || self.end.is_some_and(|e| now >= e) {
            return None;
        }
        let slot = (now - self.start).div_euclid(p);
        if self.break_minutes > 0 && now >= self.start + slot * p + self.zone_minutes * 60 {
            return None;
        }
        Some(slot)
    }

    /// The zone index of a slot (STATIC): a seeded weighted draw without immediate repeats.
    /// Slot -1 seeds a uniform pick; every slot then draws with the hash of
    /// `(start + period * slot) ^ seed` over the weights, spreads the drawn weight evenly over all
    /// zones and zeroes the drawn zone.
    pub fn pick(&self, slot: i64) -> Option<usize> {
        let n = self.zones.len();
        if n < 2 || slot < 0 {
            return (n == 1 && slot >= 0).then_some(0);
        }
        let unit = 2.3283064365386963e-10; // 2^-32
        let p = self.period();
        let key = |s: i64| (self.start.wrapping_add(p.wrapping_mul(s)) as u64) ^ self.seed;
        let first = (f64::from(terror_hash(key(-1))) * unit * n as f64) as usize;
        let mut w = vec![1.0 / (n as f64 - 1.0); n];
        w[first.min(n - 1)] = 0.0;
        let mut zone = first;
        for s in 0..=slot {
            let x = f64::from(terror_hash(key(s))) * unit;
            let (mut cum, mut pick, mut add) = (0.0, n - 1, 0.0);
            for (i, v) in w.iter().enumerate() {
                cum += v;
                if cum > x {
                    pick = i;
                    add = v / (n as f64 - 1.0);
                    break;
                }
            }
            for v in &mut w {
                *v += add;
            }
            w[pick] = 0.0;
            zone = pick;
        }
        Some(zone)
    }
}

/// The active zone of a schedule.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveTerror {
    pub config: usize,
    pub slot: i64,
    pub zone: usize,
    pub id: String,
    pub levels: Vec<u32>,
    /// Unix seconds when this slot's zone ends.
    pub ends: i64,
}

/// The installed terror zone schedules (data/hd/global/excel/desecratedzones.json).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerrorZones {
    pub configs: Vec<TerrorConfig>,
}

impl TerrorZones {
    pub fn parse(json: &str) -> Result<Self, String> {
        let v: serde_json::Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).map_err(|e| format!("desecratedzones.json: {e}"))?;
        let list = v.get("desecrated_zones").and_then(|x| x.as_array()).ok_or("desecratedzones.json: no desecrated_zones")?;
        let int = |o: &serde_json::Value, k: &str| o.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
        let mut configs = Vec::new();
        for c in list {
            // STATIC: a config without a start time is skipped.
            let Some(start) = c.get("start_time_utc").and_then(|x| x.as_str()).and_then(utc_seconds) else { continue };
            let end = c.get("end_time_utc").and_then(|x| x.as_str()).and_then(utc_seconds);
            let mut zones: Vec<TerrorZone> = Vec::new();
            for z in c.get("zones").and_then(|x| x.as_array()).into_iter().flatten() {
                let id = z.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                // STATIC: an empty or duplicate id is skipped.
                if id.is_empty() || zones.iter().any(|o| o.id == id) {
                    continue;
                }
                let levels = z.get("levels").and_then(|x| x.as_array()).into_iter().flatten().filter_map(|l| l.get("level_id").and_then(|x| x.as_u64())).map(|x| x as u32).collect();
                zones.push(TerrorZone { id, levels });
            }
            let mut bounds = Vec::new();
            if let Some(g) = c.get("game_difficulties").and_then(|x| x.as_object()) {
                for (version, per) in g.iter().filter(|(_, x)| x.is_object()) {
                    for (difficulty, key) in ["normal", "nightmare", "hell"].iter().enumerate() {
                        let Some(d) = per.get(*key) else { continue };
                        let def = d.get("defaults").cloned().unwrap_or_default();
                        bounds.push(TerrorBounds {
                            version: version.clone(),
                            difficulty: difficulty as u8,
                            ladder: d.get("ladder_enabled").and_then(|x| x.as_bool()).unwrap_or(false),
                            non_ladder: d.get("non_ladder_enabled").and_then(|x| x.as_bool()).unwrap_or(false),
                            min: int(&def, "bound_incl_min") as i32,
                            max: int(&def, "bound_incl_max") as i32,
                            boost_level: int(&def, "boost_level") as i32,
                            boost_experience_percent: int(&def, "boost_experience_percent") as i32,
                        });
                    }
                }
            }
            configs.push(TerrorConfig {
                start,
                end,
                seed: c.get("seed").and_then(|x| x.as_u64()).unwrap_or(0),
                zone_minutes: int(c, "zone_duration_minutes"),
                break_minutes: int(c, "break_duration_minutes"),
                zones,
                bounds,
            });
        }
        Ok(Self { configs })
    }

    /// The offline active zone at Unix time `now` (STATIC schedule; HYPOTHESIS: the first config
    /// whose time range holds `now`).
    pub fn active(&self, now: i64) -> Option<ActiveTerror> {
        self.configs.iter().enumerate().find_map(|(ci, c)| {
            let slot = c.slot(now)?;
            let zone = c.pick(slot)?;
            let z = &c.zones[zone];
            Some(ActiveTerror { config: ci, slot, zone, id: z.id.clone(), levels: z.levels.clone(), ends: c.start + slot * c.period() + c.zone_minutes * 60 })
        })
    }
}

/// One automap list entry: a level group (levelgroups.txt row) or a level without a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerrorEntry {
    Group(u32),
    Level(u32),
}

/// Level names for the automap list: levels.txt `LevelGroup` -> levelgroups.txt row
/// (`NameString` string key), else the level's `LevelName` string key (STATIC grouping; the host
/// looks the keys up in the string tables).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerrorNames {
    /// By level id: levelgroups.txt row index (0 = none).
    pub group_of: Vec<u32>,
    /// By levelgroups.txt row: `NameString`.
    pub group_key: Vec<String>,
    /// By level id: `LevelName`.
    pub level_key: Vec<String>,
}

impl TerrorNames {
    pub fn from_tables(levels_txt: &[u8], levelgroups_txt: &[u8]) -> Result<Self, String> {
        let groups = ExcelTable::parse(levelgroups_txt)?;
        let group_key: Vec<String> = groups.rows.iter().map(|r| field(r, "NameString").to_string()).collect();
        let group_index: std::collections::HashMap<&str, u32> = groups.rows.iter().enumerate().map(|(i, r)| (field(r, "LevelGroupId"), i as u32)).collect();
        let levels = ExcelTable::parse(levels_txt)?;
        let (mut group_of, mut level_key) = (Vec::new(), Vec::new());
        for r in &levels.rows {
            let Ok(id) = field(r, "Id").trim().parse::<usize>() else { continue };
            if group_of.len() <= id {
                group_of.resize(id + 1, 0);
                level_key.resize(id + 1, String::new());
            }
            let g = field(r, "LevelGroup");
            group_of[id] = if g.is_empty() { 0 } else { group_index.get(g).copied().unwrap_or(0) };
            level_key[id] = field(r, "LevelName").to_string();
        }
        Ok(Self { group_of, group_key, level_key })
    }

    /// The list entries of a zone's levels: a level with a valid group (row 1..count) adds its group
    /// once, others add themselves; first-appearance order (HYPOTHESIS: the dedupe keeps it).
    pub fn entries(&self, levels: &[u32]) -> Vec<TerrorEntry> {
        let mut out: Vec<TerrorEntry> = Vec::new();
        for &l in levels.iter().filter(|&&l| l > 0) {
            let g = self.group_of.get(l as usize).copied().unwrap_or(0);
            let e = if g > 0 && (g as usize) < self.group_key.len() { TerrorEntry::Group(g) } else { TerrorEntry::Level(l) };
            if !out.contains(&e) {
                out.push(e);
            }
        }
        out
    }

    /// The string key of an entry (levels.json lookup by the host).
    pub fn key(&self, e: TerrorEntry) -> &str {
        match e {
            TerrorEntry::Group(g) => self.group_key.get(g as usize),
            TerrorEntry::Level(l) => self.level_key.get(l as usize),
        }
        .map_or("", String::as_str)
    }
}

/// The automap's TerrorZoneInfoText lines (STATIC, HUDWarnings panel):
/// - `show_field`: the layout field `showAutomapDesecratedLevel` (hudwarningshd.json: true);
///   false draws nothing.
/// - In a terrorized level (`current_level` in `active`): one line `level_format` (ui.json
///   `DesecratedAutomapLevel` "Terrorized: %d") with that entry's value; the setting is not checked.
/// - Elsewhere, with a non-empty list and the Show Terror Zones setting on: one line per name, at
///   most 15, then `remainder_format` (ui.json `DesecratedHUDRemainder` "+%d more") with the rest.
pub fn terror_info_lines(show_field: bool, show_setting: bool, current_level: u32, active: &[(u32, i32)], names: &[String], level_format: &str, remainder_format: &str) -> Vec<String> {
    if !show_field {
        return Vec::new();
    }
    if let Some((_, value)) = active.iter().find(|(l, _)| *l == current_level) {
        return vec![level_format.replacen("%d", &value.to_string(), 1)];
    }
    if active.is_empty() || !show_setting {
        return Vec::new();
    }
    let mut lines: Vec<String> = names.iter().take(15).cloned().collect();
    if names.len() > 15 {
        lines.push(remainder_format.replacen("%d", &(names.len() - 15).to_string(), 1));
    }
    lines
}

#[cfg(test)]
#[path = "automap_tests.rs"]
mod tests;
