//! The official outdoor level generator for Act I (map seed -> level layout).
//!
//! Follows the public specification of the classic LoD 1.14d generator in
//! diablo-2-recompilation (commit cac0f980): `docs/specs/rng/seeds.md`,
//! `docs/specs/drlg/warps.md` § A–C (the act link builder), `docs/specs/drlg/outdoor.md`
//! § A–H (the outdoor window and the Act I generator) and `docs/specs/drlg/README.md`
//! steps 4–8 (room creation). The structure mirrors the reference model
//! `tools/drlg.py` (`link_build`, `Outdoor`), which reproduces the real executable's
//! windows bit for bit. Claim grades are the reference's: `[C]` corroborated, `[I]`
//! inferred, `[L]` lead. Every `[I]`/`[L]` step is marked `unresolved` below.
//!
//! Game data (Levels, LvlPrest, LvlSub, the LvlSub border DS1s) is read at run time through
//! [`AssetSource`]. Only code-constant tables, which the specification writes out in full,
//! are compiled in, each with its specification section.
//!
//! The behaviour is that of 1.14d. Whether D2R runs the same code
//! is unverified unless a D2R observation says so.

use std::collections::{BTreeMap, HashMap};

use d2r_assets::source::AssetSource;
use serde::Serialize;

use super::ds1::{u32_at, Ds1, LayerKind};
use super::excel::{field, ExcelTable};

// ------------------------------------------------------------------------------------ errors

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenError {
    /// Missing or malformed game data.
    Data(String),
    /// The original code would raise a fatal error here.
    Fatal(String),
    /// The specification leaves this path open (no stock case observed).
    Unresolved(String),
}

impl std::fmt::Display for GenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GenError::Data(s) => write!(f, "data: {s}"),
            GenError::Fatal(s) => write!(f, "fatal (as the original): {s}"),
            GenError::Unresolved(s) => write!(f, "unresolved: {s}"),
        }
    }
}
impl std::error::Error for GenError {}

pub type R<T> = Result<T, GenError>;

fn fatal<T>(s: impl Into<String>) -> R<T> {
    Err(GenError::Fatal(s.into()))
}
fn unresolved<T>(s: impl Into<String>) -> R<T> {
    Err(GenError::Unresolved(s.into()))
}

/// C signed division (truncation toward zero); Rust `/` on i32 already truncates.
fn tdiv(a: i32, b: i32) -> i32 {
    a / b
}
/// C signed remainder.
fn tmod(a: i32, b: i32) -> i32 {
    a % b
}

// ------------------------------------------------------------------------------------ rng

/// The LCG seed (rng/README step 1) with a draw counter. [C]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Rng {
    pub low: u32,
    pub high: u32,
    #[serde(skip)]
    pub draws: u64,
    #[serde(skip)]
    pub log: Option<Vec<u32>>,
}

impl Rng {
    /// `Init(v)`: low = v, high = 666.
    pub fn init(v: u32) -> Self {
        Self { low: v, high: 666, draws: 0, log: None }
    }
    /// `Step`: `t = low * 0x6AC690C5 + high` (64 bit); returns the new low word.
    pub fn step(&mut self) -> u32 {
        let t = (self.low as u64) * 0x6AC6_90C5 + self.high as u64;
        self.low = t as u32;
        self.high = (t >> 32) as u32;
        self.draws += 1;
        if let Some(l) = &mut self.log {
            l.push(self.low);
        }
        self.low
    }
    /// `Range(n)` / `RangeB(n)`: n < 1 gives 0 with no draw; power of two masks, else unsigned mod.
    pub fn range(&mut self, n: i32) -> u32 {
        if n < 1 {
            return 0;
        }
        let lo = self.step();
        let n = n as u32;
        if n & (n - 1) == 0 {
            lo & (n - 1)
        } else {
            lo % n
        }
    }
    pub fn fmt(&self) -> String {
        format!("{:08X}:{:08X}", self.low, self.high)
    }
}

// ------------------------------------------------------------------------------------ tables

#[derive(Clone, Debug)]
pub struct LevelRow {
    pub id: i32,
    pub name: String,
    pub act: i32,
    pub sx: [i32; 3],
    pub sy: [i32; 3],
    pub ox: i32,
    pub oy: i32,
    pub dep: i32,
    pub drlg: i32,
    pub ltype: i32,
    pub vis: [i32; 8],
    pub warp: [i32; 8],
    pub sub_type: i32,
    pub sub_theme: i32,
    pub sub_waypoint: i32,
    pub sub_shrine: i32,
}

#[derive(Clone, Debug)]
pub struct PrestRow {
    pub def: i32,
    pub name: String,
    /// `LevelId` (0 = none): `LvlPrestByLevel` takes the first record with the level's id.
    pub level_id: i32,
    pub files: i32,
    pub sx: i32,
    pub sy: i32,
    pub scan: i32,
    pub pops: i32,
    pub populate: i32,
    pub outdoors: i32,
    pub dt1_mask: u32,
    /// `File1..File6` (empty or "0" = none).
    pub file: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct SubRow {
    pub typ: i32,
    pub name: String,
    pub file: String,
    pub bord: i32,
    pub gs: i32,
    pub prob: [i32; 5],
    pub check_all: i32,
    pub dt1_mask: u32,
    pub trials: [i32; 5],
    pub max: [i32; 5],
}

/// A LvlSub record's DS1: wall layer 0, floor layer 0, groups `(x, y, w, h, variants)`.
#[derive(Clone, Debug)]
pub struct SubDs1 {
    pub cols: usize,
    pub wall: Vec<u32>,
    pub floor: Vec<u32>,
    /// Orientation layer 0 (wall stream index 1).
    pub orient: Vec<u32>,
    pub shadow: Vec<u32>,
    pub has_floor: bool,
    pub has_wall: bool,
    /// DS1 tag (substitution method).
    pub tag: u32,
    pub groups: Vec<[i32; 5]>,
    /// Preset units `(type, id, x, y)` in subtiles, file order.
    pub units: Vec<(u32, u32, u32, u32)>,
}

/// Piece sizes for `MapPlan::validate` from the loaded LvlPrest rows.
impl crate::placement::PieceSizes for Tables {
    fn size_tiles(&self, def: u16) -> Option<[i32; 2]> {
        self.prest.get(&(def as i32)).map(|p| [p.sx, p.sy])
    }
}

pub struct Tables {
    pub levels: HashMap<i32, LevelRow>,
    pub prest: HashMap<i32, PrestRow>,
    /// `LvlPrestByLevel`: level id -> Def of the first record (file order) with that `LevelId`.
    pub prest_by_level: HashMap<i32, i32>,
    /// LvlSub records in compiled order (rows with an empty `Type` are skipped, as the
    /// table compiler skips the `Expansion` separator).
    pub lvlsub: Vec<SubRow>,
    pub sub_ds1: HashMap<usize, SubDs1>,
    /// MonPreset.txt `Place` names per act (index 0 = Act I), in row order.
    pub monpreset: Vec<Vec<String>>,
    /// ObjPreset.txt `(Act, Index)` -> objects record index (via `ObjectClass` = `Class`).
    pub objpreset: HashMap<(i32, i32), i32>,
    /// Objects `SubClass` per record index (bit 0x40: a waypoint, warps.md § D1).
    pub obj_subclass: Vec<i32>,
    /// Objects `Name` and `Class` per record index.
    pub obj_name: Vec<(String, String)>,
    /// MonPlace.txt row of each code.
    pub monplace: HashMap<String, i32>,
    /// LvlTypes.txt `File 1..32` by `Id`.
    pub lvltypes: HashMap<i32, Vec<String>>,
    /// LvlMaze.txt by `Level` (`LvlMazeByLevel`: the first row with the id).
    pub lvlmaze: HashMap<i32, MazeRow>,
}

/// A LvlMaze.txt row.
#[derive(Clone, Debug)]
pub struct MazeRow {
    pub name: String,
    /// `Rooms`, `Rooms(N)`, `Rooms(H)`.
    pub rooms: [i32; 3],
    pub sx: i32,
    pub sy: i32,
    pub merge: i32,
}

fn read(src: &mut dyn AssetSource, path: &str) -> R<Vec<u8>> {
    src.read(&path.to_ascii_lowercase())
        .map(|a| a.bytes().to_vec())
        .map_err(|e| GenError::Data(format!("{path}: {e}")))
}

fn int_or(row: &HashMap<String, String>, name: &str, empty: i32) -> R<i32> {
    let v = field(row, name).trim();
    if v.is_empty() {
        return Ok(empty);
    }
    v.parse::<i32>().map_err(|e| GenError::Data(format!("{name}={v:?}: {e}")))
}

impl Tables {
    pub fn load(src: &mut dyn AssetSource) -> R<Self> {
        let lv = ExcelTable::parse(&read(src, "data/global/excel/levels.txt")?).map_err(GenError::Data)?;
        let mut levels = HashMap::new();
        for r in &lv.rows {
            let id = field(r, "Id").trim();
            let Ok(id) = id.parse::<i32>() else { continue };
            let i = |n: &str| int_or(r, n, 0);
            let mut vis = [0; 8];
            let mut warp = [-1; 8];
            for k in 0..8 {
                vis[k] = i(&format!("Vis{k}"))?;
                warp[k] = int_or(r, &format!("Warp{k}"), -1)?;
            }
            levels.insert(
                id,
                LevelRow {
                    id,
                    name: field(r, "LevelName").to_owned(),
                    act: i("Act")?,
                    sx: [i("SizeX")?, i("SizeX(N)")?, i("SizeX(H)")?],
                    sy: [i("SizeY")?, i("SizeY(N)")?, i("SizeY(H)")?],
                    ox: i("OffsetX")?,
                    oy: i("OffsetY")?,
                    dep: i("Depend")?,
                    drlg: i("DrlgType")?,
                    ltype: i("LevelType")?,
                    vis,
                    warp,
                    sub_type: int_or(r, "SubType", -1)?,
                    sub_theme: int_or(r, "SubTheme", -1)?,
                    sub_waypoint: int_or(r, "SubWaypoint", -1)?,
                    sub_shrine: int_or(r, "SubShrine", -1)?,
                },
            );
        }
        let lp = ExcelTable::parse(&read(src, "data/global/excel/lvlprest.txt")?).map_err(GenError::Data)?;
        let mut prest = HashMap::new();
        let mut prest_by_level = HashMap::new();
        for r in &lp.rows {
            let Ok(def) = field(r, "Def").trim().parse::<i32>() else { continue };
            let i = |n: &str| int_or(r, n, 0);
            let level_id = i("LevelId")?;
            if level_id != 0 {
                prest_by_level.entry(level_id).or_insert(def);
            }
            prest.insert(
                def,
                PrestRow {
                    def,
                    name: field(r, "Name").to_owned(),
                    level_id,
                    files: i("Files")?,
                    sx: i("SizeX")?,
                    sy: i("SizeY")?,
                    scan: i("Scan")?,
                    pops: i("Pops")?,
                    populate: i("Populate")?,
                    outdoors: i("Outdoors")?,
                    dt1_mask: i("Dt1Mask")? as u32,
                    file: (1..=6).map(|k| field(r, &format!("File{k}")).trim().to_owned()).collect(),
                },
            );
        }
        let ls = ExcelTable::parse(&read(src, "data/global/excel/lvlsub.txt")?).map_err(GenError::Data)?;
        let mut lvlsub = Vec::new();
        for r in &ls.rows {
            if field(r, "Type").trim().is_empty() {
                continue;
            }
            let i = |n: &str| int_or(r, n, 0);
            lvlsub.push(SubRow {
                typ: i("Type")?,
                name: field(r, "Name").to_owned(),
                file: field(r, "File").trim().to_owned(),
                bord: i("BordType")?,
                gs: i("GridSize")?,
                prob: [i("Prob0")?, i("Prob1")?, i("Prob2")?, i("Prob3")?, i("Prob4")?],
                check_all: i("CheckAll")?,
                dt1_mask: i("Dt1Mask")? as u32,
                trials: [i("Trials0")?, i("Trials1")?, i("Trials2")?, i("Trials3")?, i("Trials4")?],
                max: [i("Max0")?, i("Max1")?, i("Max2")?, i("Max3")?, i("Max4")?],
            });
        }
        // Unit tables for the preset map-scan drop rolls (preset.md steps 1a, 3a).
        let mp = ExcelTable::parse(&read(src, "data/global/excel/monpreset.txt")?).map_err(GenError::Data)?;
        let mut monpreset: Vec<Vec<String>> = vec![Vec::new(); 5];
        for r in &mp.rows {
            let Ok(a) = field(r, "Act").trim().parse::<usize>() else { continue };
            if (1..=5).contains(&a) {
                monpreset[a - 1].push(field(r, "Place").trim().to_owned());
            }
        }
        let ob = ExcelTable::parse(&read(src, "data/global/excel/objects.txt")?).map_err(GenError::Data)?;
        // Record index = position in the compiled table: the `Expansion` separator row is not a
        // record (objects.bin holds one record fewer than objects.txt has rows).
        let mut class_row = HashMap::new();
        let mut obj_subclass = Vec::new();
        let mut obj_name = Vec::new();
        for r in ob.rows.iter().filter(|r| field(r, "Class").trim() != "Expansion") {
            class_row.entry(field(r, "Class").trim().to_ascii_lowercase()).or_insert(obj_subclass.len() as i32);
            obj_subclass.push(int_or(r, "SubClass", 0)?);
            obj_name.push((field(r, "Name").trim().to_owned(), field(r, "Class").trim().to_owned()));
        }
        let op = ExcelTable::parse(&read(src, "data/global/excel/objpreset.txt")?).map_err(GenError::Data)?;
        let mut objpreset = HashMap::new();
        for r in &op.rows {
            let (Ok(a), Ok(ix)) = (field(r, "Act").trim().parse::<i32>(), field(r, "Index").trim().parse::<i32>()) else {
                continue;
            };
            if let Some(&row) = class_row.get(&field(r, "ObjectClass").trim().to_ascii_lowercase()) {
                objpreset.insert((a, ix), row);
            }
        }
        let pl = ExcelTable::parse(&read(src, "data/global/excel/monplace.txt")?).map_err(GenError::Data)?;
        let monplace = pl.rows.iter().enumerate().map(|(k, r)| (field(r, "code").trim().to_owned(), k as i32)).collect();
        let lt = ExcelTable::parse(&read(src, "data/global/excel/lvltypes.txt")?).map_err(GenError::Data)?;
        let mut lvltypes = HashMap::new();
        for r in &lt.rows {
            let Ok(id) = field(r, "Id").trim().parse::<i32>() else { continue };
            lvltypes.insert(id, (1..=32).map(|k| field(r, &format!("File {k}")).trim().to_owned()).collect());
        }
        let lm = ExcelTable::parse(&read(src, "data/global/excel/lvlmaze.txt")?).map_err(GenError::Data)?;
        let mut lvlmaze = HashMap::new();
        for r in &lm.rows {
            let Ok(id) = field(r, "Level").trim().parse::<i32>() else { continue };
            let i = |n: &str| int_or(r, n, 0);
            let row = MazeRow {
                name: field(r, "Name").to_owned(),
                rooms: [i("Rooms")?, i("Rooms(N)")?, i("Rooms(H)")?],
                sx: i("SizeX")?,
                sy: i("SizeY")?,
                merge: i("Merge")?,
            };
            lvlmaze.entry(id).or_insert(row);
        }
        let mut t = Tables {
            levels,
            prest,
            prest_by_level,
            lvlsub,
            sub_ds1: HashMap::new(),
            monpreset,
            objpreset,
            obj_subclass,
            obj_name,
            monplace,
            lvltypes,
            lvlmaze,
        };
        // LvlSub records: border stamps (types 0..3 and 12, read by the window) and the out-room
        // passes (4 waypoint, 5 shrines, 6 Stone and the other acts' types; read by the room
        // prepare). A record of types 0..6 that cannot be read is an error here; any other is an
        // error where it is used.
        for k in 0..t.lvlsub.len() {
            let path = format!("data/global/tiles/{}", t.lvlsub[k].file.replace('\\', "/"));
            match read(src, &path).and_then(|b| parse_sub_ds1(&b).map_err(|e| GenError::Data(format!("{path}: {e}")))) {
                Ok(s) => {
                    t.sub_ds1.insert(k, s);
                }
                Err(e) if (0..=6).contains(&t.lvlsub[k].typ) => return Err(e),
                Err(_) => {}
            }
        }
        Ok(t)
    }

    pub fn level(&self, id: i32) -> R<&LevelRow> {
        self.levels.get(&id).ok_or_else(|| GenError::Data(format!("Levels.txt has no Id {id}")))
    }
    pub fn prest(&self, def: i32) -> R<&PrestRow> {
        self.prest.get(&def).ok_or_else(|| GenError::Data(format!("LvlPrest.txt has no Def {def}")))
    }
    /// `LvlPrestByLevel`: the first record (file order) whose `LevelId` is `lid`. [C]
    pub fn prest_by_level(&self, lid: i32) -> R<&PrestRow> {
        let def = self.prest_by_level.get(&lid).ok_or_else(|| GenError::Data(format!("LvlPrest.txt has no record with LevelId {lid}")))?;
        self.prest(*def)
    }
}

/// DS1 groups (fmt:ds1): for version >= 12 and tag 1/2, an extra dword first if version
/// >= 18, then the count, then `x, y, w, h` and (version >= 13) the variant count.
fn parse_sub_ds1(b: &[u8]) -> Result<SubDs1, String> {
    let d = Ds1::parse(b)?;
    let wall = d.layer(LayerKind::Wall, 0).map(|l| l.values.clone()).unwrap_or_default();
    let floor = d.layer(LayerKind::Floor, 0).map(|l| l.values.clone()).unwrap_or_default();
    let mut groups = Vec::new();
    if d.version >= 12 && (d.tag == 1 || d.tag == 2) {
        let mut at = d.trailing_offset + if d.version >= 18 { 4 } else { 0 };
        let n = u32_at(b, at).ok_or("no group count")?;
        at += 4;
        if n >= 1000 {
            return Err(format!("group count {n}"));
        }
        for _ in 0..n {
            let mut g = [0i32; 5];
            let k = if d.version >= 13 { 5 } else { 4 };
            for v in g.iter_mut().take(k) {
                // Act1/Outdoors/Trees.ds1 declares 14 groups with data for 13: the game reads the
                // missing dwords past the buffer; read them as zeros (room-tiles.md notes, [C] on
                // every observed draw; the heap content itself is [I]).
                *v = u32_at(b, at).unwrap_or(0) as i32;
                at += 4;
            }
            groups.push(g);
        }
    }
    let orient = d.layer(LayerKind::Wall, 1).map(|l| l.values.clone()).unwrap_or_default();
    let shadow = d.layer(LayerKind::Shadow, 0).map(|l| l.values.clone()).unwrap_or_default();
    Ok(SubDs1 {
        cols: d.width as usize,
        has_floor: d.layer(LayerKind::Floor, 0).is_some(),
        has_wall: d.layer(LayerKind::Wall, 0).is_some(),
        wall,
        floor,
        orient,
        shadow,
        tag: d.tag,
        groups,
        units: d.objects.iter().map(|o| (o.kind, o.id, o.x, o.y)).collect(),
    })
}

// ------------------------------------------------------------------------------------ act link builder (warps.md § A–C)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    Anchor,
    /// Cycle-4 pick (warps.md § B): cycle 4, side placement with a 16-tile shift.
    Cyc4,
    /// Rogue Encampment pick (warps.md § B): direction + flip.
    Rogue,
    /// Blood Moor pick (warps.md § B2): direction + flip, size 96x56 / 56x96.
    BloodMoor,
    /// Fixed pick (warps.md § B): below the anchor.
    Fixed,
    /// `0x00676280`: cycle 8, half-size side offsets (Act II chain). [C]
    Cyc8,
    /// `0x006769A0` Rocky Waste: `(lo & 1) + 1`, then the other of 1, 2. [C]
    Rocky,
    /// `0x00676AE0` Valley of Snakes: cycle 8, side `d / 2`. [C]
    Valley,
    /// `0x00676C00` Outer Steppes: `d` 3, a draw on every call, sets the Act IV pick flag. [C]
    Steppes,
    /// `0x0067D830` Rigid Highlands: `b = lo & 1` on every call, size by `b`. [C]
    Rigid,
    /// `0x0067D980` Arreat Plateau: first `b = lo & 1`, then the other; offset table. [C]
    Arreat,
    /// `0x0067D8E0` Tundra Wastelands: `b = lo & 1` on every call, Levels offsets. [C]
    Tundra,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    pub(crate) pick: Pick,
    pub(crate) lv: i32,
    pub(crate) anchor: i32,
}

/// Act I link table 0. [C] (warps.md § B table list)
const T0: [Entry; 5] = [
    Entry { pick: Pick::Anchor, lv: 4, anchor: -1 },
    Entry { pick: Pick::Cyc4, lv: 3, anchor: 0 },
    Entry { pick: Pick::BloodMoor, lv: 2, anchor: 1 },
    Entry { pick: Pick::Rogue, lv: 1, anchor: 2 },
    Entry { pick: Pick::Cyc4, lv: 17, anchor: 1 },
];
/// Act I link table 1. (warps.md § B table list) [C]
const T1: [Entry; 5] = [
    Entry { pick: Pick::Anchor, lv: 39, anchor: -1 },
    Entry { pick: Pick::Anchor, lv: 26, anchor: -1 },
    Entry { pick: Pick::Fixed, lv: 7, anchor: 1 },
    Entry { pick: Pick::Cyc4, lv: 6, anchor: 2 },
    Entry { pick: Pick::Cyc4, lv: 5, anchor: 3 },
];

/// Act II link table `0x006F0930`. [C] (warps.md § B4)
pub(crate) const T2: [Entry; 6] = [
    Entry { pick: Pick::Anchor, lv: 40, anchor: -1 },
    Entry { pick: Pick::Rocky, lv: 41, anchor: 0 },
    Entry { pick: Pick::Cyc8, lv: 42, anchor: 1 },
    Entry { pick: Pick::Cyc8, lv: 43, anchor: 2 },
    Entry { pick: Pick::Cyc8, lv: 44, anchor: 3 },
    Entry { pick: Pick::Valley, lv: 45, anchor: 4 },
];
/// Act II link table `0x006F0A20`. [C]
pub(crate) const T3: [Entry; 1] = [Entry { pick: Pick::Anchor, lv: 46, anchor: -1 }];
/// Act V link table `0x006F0B10` (built last in Act V, check Act5C). [C]
pub(crate) const T4: [Entry; 2] = [Entry { pick: Pick::Anchor, lv: 134, anchor: -1 }, Entry { pick: Pick::Anchor, lv: 136, anchor: -1 }];
/// Act IV link table `0x006F0C00`. [C]
pub(crate) const T5: [Entry; 4] = [
    Entry { pick: Pick::Anchor, lv: 103, anchor: -1 },
    Entry { pick: Pick::Steppes, lv: 104, anchor: 0 },
    Entry { pick: Pick::Cyc4, lv: 105, anchor: 1 },
    Entry { pick: Pick::Cyc4, lv: 106, anchor: 2 },
];
/// Act IV link table `0x006F0CF0`. [C]
pub(crate) const T6: [Entry; 1] = [Entry { pick: Pick::Anchor, lv: 108, anchor: -1 }];
/// Act V link table `0x006F0DE0`; Bloody Foothills takes the anchor pick (Levels offsets) with anchor 0. [C]
pub(crate) const T7: [Entry; 4] = [
    Entry { pick: Pick::Anchor, lv: 109, anchor: -1 },
    Entry { pick: Pick::Anchor, lv: 110, anchor: 0 },
    Entry { pick: Pick::Rigid, lv: 111, anchor: 1 },
    Entry { pick: Pick::Arreat, lv: 112, anchor: 2 },
];
/// Act V link table `0x006F0ED0`. [C]
pub(crate) const T8: [Entry; 1] = [Entry { pick: Pick::Tundra, lv: 117, anchor: -1 }];
/// `g_LinkArreatOffsets`, `k = b + 2 dir[a]`. [C] (warps.md Constants)
const ARREAT: [(i32, i32); 4] = [(0, -160), (-96, -64), (-64, -96), (-160, 0)];

/// `g_LinkRogueSideOk` (64 i32): nonzero indices. [C] (warps.md Constants)
const ROGUE_SIDE_OK: [usize; 16] = [0, 1, 9, 19, 21, 24, 30, 31, 33, 39, 41, 53, 54, 56, 62, 63];

/// `g_LinkOutdoorFlags` rows `{level, not1, not2, dirI, dirNext, flag}`. [C] (outdoor.md § H0)
const LINK_OUTDOOR_FLAGS: [[i32; 6]; 15] = [
    [0, 2, 3, 1, 0, 0x4],
    [0, 2, 3, 2, 3, 0x4],
    [0, 3, 17, 2, 1, 0x8],
    [0, 3, 17, 3, 0, 0x8],
    [0, 3, 17, 1, 1, 0x10],
    [0, 3, 17, 3, 3, 0x10],
    [2, 0, 0, 0, 0, 0x8],
    [2, 0, 0, 2, 2, 0x8],
    [2, 0, 0, 3, 0, 0x8],
    [2, 0, 0, 3, 2, 0x8],
    [2, 0, 0, 0, 1, 0x400],
    [2, 0, 0, 1, 1, 0x400],
    [2, 0, 0, 2, 1, 0x200],
    [2, 0, 0, 2, 2, 0x80],
    [2, 0, 0, 3, 2, 0x100],
];

pub type Rect = [i32; 4];

pub(crate) struct Builder {
    seed: Rng,
    rect: [Rect; 15],
    dir: [i32; 15],
    dir0: [i32; 15],
    flip: [i32; 15],
    flip0: [i32; 15],
    /// `g_LinkPickOutdoorFlag` as the Outer Steppes pick last wrote it (0: not written here).
    pick_flag: u32,
}

/// One node of a level's border adjacency list (`LevelBorderAdj`).
#[derive(Clone, Copy, Debug, Serialize)]
pub struct AdjNode {
    pub nbr: i32,
    /// 0 W, 1 N, 2 E, 3 S (`RectAdjDir`), -1 not touching.
    pub side: i32,
    /// The neighbour is a preset level (DrlgType 2).
    pub preset: bool,
    pub rect: Rect,
}

/// The act state after `DRLG_ActCreate` and `ActLinkInit` (Act I).
pub struct Act<'t> {
    pub t: &'t Tables,
    pub map_seed: u32,
    pub diff: usize,
    pub seed: Rng,
    pub level_seed_base: u32,
    pub rect: BTreeMap<i32, Rect>,
    links: BTreeMap<i32, ([i32; 8], [i32; 8])>,
    pub oflags: BTreeMap<i32, u32>,
    pub adj: BTreeMap<i32, Vec<AdjNode>>,
    /// Level 27's preset index from the level-6 act-seed draw (None: create-time index).
    pub idx27: Option<u32>,
    /// Rogue Encampment orientation (`dir` of its entry).
    pub town_idx: i32,
    /// The chosen `(dir, flip)` per level, for the report.
    pub sides: BTreeMap<i32, (i32, i32)>,
    /// Act index, 0-based (Act I = 0).
    pub index: u8,
    /// Act II: `[act+0x094, act+0x484]`, two distinct Tal Rasha tomb ids (66..72): the true tomb
    /// and Kaa's tomb (rng/seeds step 3c; maze.md C1, F3: growth x3 / x2, Tal Rasha / Kaa).
    pub tombs: Option<[i32; 2]>,
    /// Act III: `act+0x474 = low & 1` (the Kurast ring gate side, outdoor.md § J5a).
    pub act3_bit: Option<u32>,
    /// Lut Gholein's preset index: Rocky Waste's `dir` (warps.md § C1), -1 outside Act II.
    pub lut_idx: i32,
    /// Act III jungle levels 76..78: the layout's `Def` array (rows outer) and clearing count
    /// (`L[+0x1BC]`, `L[+0x1B8]`, outdoor.md § J2e).
    pub jungle: BTreeMap<i32, (Vec<i32>, i32)>,
    /// Act seed draws made after rng/seeds step 3c (link builder level-27 draw, the jungle layout).
    pub act_steps_after_3c: u64,
}

impl<'t> Act<'t> {
    pub fn vis(&self, lid: i32) -> [i32; 8] {
        self.links.get(&lid).map(|l| l.0).unwrap_or_else(|| self.t.levels.get(&lid).map(|r| r.vis).unwrap_or([0; 8]))
    }
    pub fn warp(&self, lid: i32) -> [i32; 8] {
        self.links.get(&lid).map(|l| l.1).unwrap_or_else(|| self.t.levels.get(&lid).map(|r| r.warp).unwrap_or([-1; 8]))
    }
    /// `LevelLinkNodeEnsure`: the level's link node, copied from its `Levels` row. [C]
    pub(crate) fn ensure_link_node(&mut self, lid: i32) {
        let (v, w) = (self.vis(lid), self.warp(lid));
        self.links.entry(lid).or_insert((v, w));
    }
    /// `LevelLinkSet(node, dest, warp -1)`. [C]
    pub(crate) fn link_set(&mut self, lid: i32, dest: i32) -> R<()> {
        let (v, w) = (self.vis(lid), self.warp(lid));
        let n = self.links.entry(lid).or_insert((v, w));
        for k in 0..8 {
            if n.0[k] == dest {
                n.1[k] = -1;
                return Ok(());
            }
        }
        for k in 0..8 {
            if n.0[k] == 0 && n.1[k] == -1 {
                n.0[k] = dest;
                n.1[k] = -1;
                return Ok(());
            }
        }
        fatal("LevelLinkSet: no free slot")
    }
    /// Level seed: `Init(levelSeedBase + id)` (rng/seeds step 4). [C]
    pub fn level_seed(&self, lid: i32) -> Rng {
        Rng::init(self.level_seed_base.wrapping_add(lid as u32))
    }
}

fn gap_overlap(a: &Rect, b: &Rect) -> bool {
    let gx = if a[0] < b[0] { b[0] - a[2] - a[0] } else { a[0] - b[2] - b[0] };
    let gy = if a[1] < b[1] { b[1] - a[3] - a[1] } else { a[1] - b[3] - b[1] };
    gx < 0 && gy < 0
}

fn cyc(b: &mut Builder, i: usize, m: i32) -> bool {
    if b.dir0[i] == -1 {
        b.dir0[i] = (b.seed.step() & (m as u32 - 1)) as i32;
        b.dir[i] = b.dir0[i];
        return true;
    }
    let u = (b.dir[i] + 1) % m;
    if u == b.dir0[i] {
        return false;
    }
    b.dir[i] = u;
    true
}

fn cyc_flip(b: &mut Builder, i: usize) -> bool {
    if b.dir0[i] == -1 {
        b.dir0[i] = (b.seed.step() & 3) as i32;
        b.dir[i] = b.dir0[i];
        b.flip0[i] = (b.seed.step() & 1) as i32;
        b.flip[i] = b.flip0[i];
        return true;
    }
    let u = (b.dir[i] + b.flip[i]) % 4;
    let f = (b.flip[i] + 1) % 2;
    if u == b.dir0[i] && f == b.flip0[i] {
        return false;
    }
    b.dir[i] = u;
    b.flip[i] = f;
    true
}

/// The pick functions of warps.md § B2. [C]
fn pick(t: &Tables, b: &mut Builder, tab: &[Entry], i: usize) -> R<bool> {
    let e = tab[i];
    let p = if e.anchor >= 0 { b.rect[e.anchor as usize] } else { [0; 4] };
    match e.pick {
        Pick::Anchor => {
            let l = t.level(e.lv)?;
            b.rect[i][0] = l.ox;
            b.rect[i][1] = l.oy;
        }
        Pick::Cyc4 => {
            if !cyc(b, i, 4) {
                return Ok(false);
            }
            let r = &mut b.rect[i];
            match b.dir[i] {
                0 => (r[0], r[1]) = (p[0] - 16, p[3] + p[1]),
                1 => (r[0], r[1]) = (p[0] - r[2], p[1] - 16),
                2 => (r[0], r[1]) = (p[2] - r[2] + p[0] + 16, p[1] - r[3]),
                _ => (r[0], r[1]) = (p[2] + p[0], p[3] - r[3] + 16 + p[1]),
            }
        }
        Pick::Rogue => {
            if !cyc_flip(b, i) {
                return Ok(false);
            }
            let (d, f) = (b.dir[i], b.flip[i]);
            let r = &mut b.rect[i];
            if f == 1 {
                match d {
                    0 => (r[0], r[1]) = (p[0], p[3] + p[1]),
                    1 => (r[0], r[1]) = (p[0] - r[2], p[1] + 8),
                    2 => (r[0], r[1]) = (p[2] - r[2] + p[0], p[1] - r[3]),
                    _ => (r[0], r[1]) = (p[2] + p[0], p[3] - r[3] - 8 + p[1]),
                }
            } else {
                match d {
                    0 => (r[0], r[1]) = (p[2] - r[2] + p[0], p[3] + p[1]),
                    1 => (r[0], r[1]) = (p[0] - r[2], p[3] - r[3] - 8 + p[1]),
                    2 => (r[0], r[1]) = (p[0], p[1] - r[3]),
                    _ => (r[0], r[1]) = (p[2] + p[0], p[1] + 8),
                }
            }
        }
        Pick::BloodMoor => {
            if !cyc_flip(b, i) {
                return Ok(false);
            }
            let (d, f) = (b.dir[i], b.flip[i]);
            let r = &mut b.rect[i];
            r[2] = if d % 2 != 0 { 0x60 } else { 0x38 };
            r[3] = if d % 2 != 0 { 0x38 } else { 0x60 };
            if f == 1 {
                match d {
                    0 => (r[0], r[1]) = (p[0] - 16, p[3] + p[1]),
                    1 => (r[0], r[1]) = (p[0] - r[2], p[1] - 16),
                    2 => (r[0], r[1]) = (p[2] - r[2] + p[0] + 16, p[1] - r[3]),
                    _ => (r[0], r[1]) = (p[2] + p[0], p[3] - r[3] + 16 + p[1]),
                }
            } else {
                match d {
                    0 => (r[0], r[1]) = (p[2] - r[2] + p[0] + 16, p[3] + p[1]),
                    1 => (r[0], r[1]) = (p[0] - r[2], p[3] - r[3] + 16 + p[1]),
                    2 => (r[0], r[1]) = (p[0] - 16, p[1] - r[3]),
                    _ => (r[0], r[1]) = (p[2] + p[0], p[1] - 16),
                }
            }
        }
        Pick::Fixed => {
            b.dir0[i] = 0;
            b.dir[i] = 0;
            b.rect[i][0] = p[0];
            b.rect[i][1] = p[3] + p[1];
        }
        Pick::Cyc8 => {
            if !cyc(b, i, 8) {
                return Ok(false);
            }
            let r = &mut b.rect[i];
            let (w2, h2) = (tdiv(r[2], 2), tdiv(r[3], 2));
            (r[0], r[1]) = match b.dir[i] {
                0 => (p[0] - 8 - w2, p[1] + p[3]),
                1 => (p[0] + w2 + 8, p[1] + p[3]),
                2 => (p[0] - r[2], p[1] - h2 - 8),
                3 => (p[0] - r[2], p[1] + h2 + 8),
                4 => (p[0] - 8 - w2, p[1] - r[3]),
                5 => (p[0] + w2 + 8, p[1] - r[3]),
                6 => (p[0] + p[2], p[1] - h2 - 8),
                _ => (p[0] + p[2], p[1] + h2 + 8),
            };
        }
        Pick::Rocky => {
            if b.dir0[i] == -1 {
                b.dir0[i] = (b.seed.step() & 1) as i32 + 1;
                b.dir[i] = b.dir0[i];
            } else {
                let u = 3 - b.dir[i];
                if u == b.dir0[i] {
                    return Ok(false);
                }
                b.dir[i] = u;
            }
            let r = &mut b.rect[i];
            (r[0], r[1]) = if b.dir[i] == 1 { (p[0] - r[2], p[1]) } else { (p[0], p[1] - r[3]) };
        }
        Pick::Valley => {
            if !cyc(b, i, 8) {
                return Ok(false);
            }
            let r = &mut b.rect[i];
            (r[0], r[1]) = match b.dir[i] / 2 {
                0 => (p[0], p[1] + p[3]),
                1 => (p[0] - r[2], p[1]),
                2 => (p[0], p[1] - r[3]),
                _ => (p[0] + p[2], p[1]),
            };
        }
        Pick::Steppes => {
            let lo = b.seed.step();
            b.dir0[i] = 3;
            b.dir[i] = 3;
            let r = &mut b.rect[i];
            if lo & 1 == 1 {
                (r[0], r[1]) = (p[0] + p[2], p[1] + p[3] - r[3] + 8);
                b.pick_flag = 0x80_0000;
            } else {
                (r[0], r[1]) = (p[0] + p[2], p[1] - 8);
                b.pick_flag = 0x40_0000;
            }
        }
        Pick::Rigid => {
            let v = (b.seed.step() & 1) as i32;
            b.dir0[i] = v;
            b.dir[i] = v;
            let r = &mut b.rect[i];
            (r[2], r[3]) = if v == 0 { (64, 160) } else { (160, 64) };
            (r[0], r[1]) = (p[0] - r[2], p[1] + p[3] - r[3] - 16);
        }
        Pick::Arreat => {
            if b.dir0[i] == -1 {
                b.dir0[i] = (b.seed.step() & 1) as i32;
                b.dir[i] = b.dir0[i];
            } else {
                let u = 1 - b.dir[i];
                if u == b.dir0[i] {
                    return Ok(false);
                }
                b.dir[i] = u;
            }
            let a = e.anchor as usize;
            let v = b.dir[i];
            let k = (v + 2 * b.dir[a]) as usize;
            let off = *ARREAT.get(k).ok_or_else(|| GenError::Unresolved(format!("Arreat offset index {k}")))?;
            let r = &mut b.rect[i];
            (r[2], r[3]) = if v == 0 { (64, 160) } else { (160, 64) };
            (r[0], r[1]) = (p[0] + off.0, p[1] + off.1);
        }
        Pick::Tundra => {
            let v = (b.seed.step() & 1) as i32;
            b.dir0[i] = v;
            b.dir[i] = v;
            let l = t.level(e.lv)?;
            let r = &mut b.rect[i];
            (r[2], r[3]) = if v == 0 { (64, 160) } else { (160, 64) };
            (r[0], r[1]) = (l.ox, l.oy);
        }
    }
    Ok(true)
}

pub(crate) fn chk_plain(b: &Builder, tab: &[Entry], i: usize) -> bool {
    let a = tab[i].anchor;
    (0..i).all(|j| j as i32 == a || !gap_overlap(&b.rect[i], &b.rect[j]))
}

/// `LinkCheckAct1A`. [C]
pub(crate) fn chk1a(b: &Builder, tab: &[Entry], i: usize) -> bool {
    if !chk_plain(b, tab, i) {
        return false;
    }
    let a = tab[i].anchor;
    match tab[i].lv {
        1 => {
            let a = a as usize;
            let k = b.dir[i] + 4 * b.flip[i] + 8 * b.dir[a] + 32 * b.flip[a];
            k >= 0 && ROGUE_SIDE_OK.contains(&(k as usize))
        }
        17 => {
            // The check walks the 15-entry bound; past the table slot 5 holds anchor -1 and
            // slots 6..14 anchor 0, all with dir -1, so only table entries can match. [C]
            for j in 0..tab.len() {
                if j != i && tab[j].anchor == a && b.dir[i] == b.dir[j] {
                    return false;
                }
            }
            true
        }
        _ => true,
    }
}

/// `LinkCheckAct1B`: the y-200 widening is [I] (decides no stock check).
pub(crate) fn chk1b(b: &Builder, tab: &[Entry], i: usize) -> bool {
    if !chk_plain(b, tab, i) {
        return false;
    }
    if i != 0 {
        let r = b.rect[0];
        let r2 = [r[0], r[1] - 200, r[2], r[3] + 200];
        return !gap_overlap(&r2, &b.rect[i]);
    }
    true
}

/// The checker of a table (`None`: no check, Act V tables 7 and 8).
pub(crate) type Check = Option<fn(&Builder, &[Entry], usize) -> bool>;

/// `LevelLinkBuild` (warps.md § B1, C1). Returns the Outer Steppes pick flag (0 when no such
/// pick ran). [C]
pub(crate) fn link_build(act: &mut Act, tab: &[Entry], check: Check) -> R<u32> {
    let t = act.t;
    let mut b = Builder {
        seed: act.seed.clone(),
        rect: [[0; 4]; 15],
        dir: [-1; 15],
        dir0: [-1; 15],
        flip: [-1; 15],
        flip0: [-1; 15],
        pick_flag: 0,
    };
    for (i, e) in tab.iter().enumerate() {
        let l = t.level(e.lv)?;
        b.rect[i][2] = l.sx[act.diff];
        b.rect[i][3] = l.sy[act.diff];
    }
    let mut i: i32 = 0;
    let mut guard = 0;
    while (i as usize) < tab.len() {
        guard += 1;
        if guard > 100_000 {
            return fatal("link builder loop");
        }
        let iu = i as usize;
        if !pick(t, &mut b, tab, iu)? {
            b.dir[iu] = -1;
            b.dir0[iu] = -1;
            b.flip[iu] = -1;
            b.flip0[iu] = -1;
            i -= 1;
            if i < 0 {
                return fatal("link builder backtracked past entry 0");
            }
            continue;
        }
        if check.is_none_or(|c| c(&b, tab, iu)) {
            i += 1;
        }
    }
    for (i, e) in tab.iter().enumerate() {
        act.rect.insert(e.lv, b.rect[i]);
        act.sides.insert(e.lv, (b.dir[i], b.flip[i]));
        if e.lv == 6 {
            // Level 27's index: one act-seed draw. [C]
            match b.dir[i] {
                1 => {
                    act.idx27 = Some(2 - (act.seed.step() & 1));
                    act.act_steps_after_3c += 1;
                }
                3 => {
                    act.idx27 = Some((!act.seed.step()) & 1);
                    act.act_steps_after_3c += 1;
                }
                _ => {}
            }
        }
        // Lut Gholein takes the next entry's (Rocky Waste's) side. [C]
        if e.lv == 40 {
            act.lut_idx = if i + 1 < 15 { b.dir[i + 1] } else { -1 };
        }
        // LinkOutdoorFlags (outdoor.md § H0): Act I's `after` callback only. [C]
        if act.index == 0 && t.level(e.lv)?.drlg == 3 {
            let d0 = b.dir[i];
            let d1 = if i + 1 < 15 { b.dir[i + 1] } else { -1 };
            for row in LINK_OUTDOOR_FLAGS {
                if (e.lv == row[0] || row[0] == 0) && e.lv != row[1] && e.lv != row[2] && d0 == row[3] && d1 == row[4] {
                    *act.oflags.entry(e.lv).or_insert(0) |= row[5] as u32;
                }
            }
        }
        // Act V writes no seams in the builder. [C]
        if act.index != 4 && e.anchor != -1 {
            let al = tab[e.anchor as usize].lv;
            act.link_set(e.lv, al)?;
            act.link_set(al, e.lv)?;
        }
    }
    for (i, e) in tab.iter().enumerate() {
        if e.lv == 1 {
            act.town_idx = b.dir[i];
        }
    }
    Ok(b.pick_flag)
}

fn rect_adj_dir(a: &Rect, b: &Rect) -> i32 {
    if a[0] > b[0] {
        if a[0] == b[0] + b[2] {
            return 0;
        }
    } else if b[0] == a[0] + a[2] {
        return 2;
    }
    if a[1] > b[1] {
        if a[1] == b[1] + b[3] {
            return 1;
        }
    } else if b[1] == a[1] + a[3] {
        return 3;
    }
    -1
}

fn adj_less(n: &AdjNode, m: &AdjNode) -> bool {
    if m.side > n.side {
        return true;
    }
    if m.side != n.side {
        return false;
    }
    match n.side {
        0 => m.rect[1] > n.rect[1],
        1 => m.rect[0] < n.rect[0],
        2 => m.rect[1] < n.rect[1],
        3 => m.rect[0] > n.rect[0],
        _ => false,
    }
}

/// `LevelAdjInsert` with its quirk: the head is compared only while it is alone. [C] on stock
/// data (the reference marks the general quirk's reach [I]).
fn adj_insert(l: &mut Vec<AdjNode>, n: AdjNode) {
    if l.is_empty() {
        l.push(n);
        return;
    }
    if l.len() == 1 {
        if adj_less(&n, &l[0]) {
            l.insert(0, n);
        } else {
            l.push(n);
        }
        return;
    }
    for k in 1..l.len() {
        if adj_less(&n, &l[k]) {
            l.insert(k, n);
            return;
        }
    }
    l.push(n);
}

/// `DRLG_ActCreate` (Act I) + `ActLinkInit` + `LevelBorderAdj(1..17)`. [C]
pub fn act1_create(t: &Tables, map_seed: u32, diff: usize) -> R<Act<'_>> {
    super::acts::act_create(t, map_seed, diff, 0)
}

/// rng/seeds steps 3a-3b: `Init(act.seed, mapSeed)`, one step, `levelSeedBase` = its low word.
pub(crate) fn act_new(t: &Tables, map_seed: u32, diff: usize, index: u8) -> Act<'_> {
    let mut seed = Rng::init(map_seed);
    let base = seed.step();
    Act {
        t,
        map_seed,
        diff,
        seed,
        level_seed_base: base,
        rect: BTreeMap::new(),
        links: BTreeMap::new(),
        oflags: BTreeMap::new(),
        adj: BTreeMap::new(),
        idx27: None,
        town_idx: -1,
        sides: BTreeMap::new(),
        index,
        tombs: None,
        act3_bit: None,
        lut_idx: -1,
        jungle: BTreeMap::new(),
        act_steps_after_3c: 0,
    }
}

/// Act I's link setup (warps.md § A1). [C]
pub(crate) fn act1_links(act: &mut Act) -> R<()> {
    link_build(act, &T0, Some(chk1a))?;
    link_build(act, &T1, Some(chk1b))?;
    level_border_adj(act, 1, 17);
    Ok(())
}

/// `LevelBorderAdj(lo .. hi)`: one sorted adjacency node per `Vis` slot with no warp, for each
/// outdoor level (`DrlgType` 3) in the range (warps.md § A1). [C]
pub(crate) fn level_border_adj(act: &mut Act, lo: i32, hi: i32) {
    let t = act.t;
    for lv in lo..=hi {
        let Some(row) = t.levels.get(&lv) else { continue };
        if row.drlg != 3 {
            continue;
        }
        let (vis, warp) = (act.vis(lv), act.warp(lv));
        let me = act.rect.get(&lv).copied().unwrap_or([0; 4]);
        let mut lst = Vec::new();
        for k in 0..8 {
            if vis[k] != 0 && warp[k] == -1 {
                let nb = vis[k];
                let nr = act.rect.get(&nb).copied().unwrap_or([0; 4]);
                let preset = t.levels.get(&nb).map(|r| r.drlg == 2).unwrap_or(false);
                adj_insert(&mut lst, AdjNode { nbr: nb, side: rect_adj_dir(&me, &nr), preset, rect: nr });
            }
        }
        act.adj.insert(lv, lst);
    }
}

// ------------------------------------------------------------------------------------ outdoor window constants (outdoor.md)

/// `g_OutSideProbe` by side W, N, E, S. [C] § E1
const PROBE: [(i32, i32); 4] = [(-4, 4), (4, -4), (12, 4), (4, 12)];
/// `g_BorderDefs` rows 0..12 x styles 0..3 (row 0 is never read as a Def). [C] § E2a
/// Columns 4 and 5 are `g_BorderDefsA5` (Barricade dirt and snow), its row r at row r + 1. [C] § E2a
const BDEFS: [[i32; 6]; 13] = [
    [0x2000, 0x4000, 0x8000, 0, 0, 0],
    [0, 4, 364, 799, 881, 957],
    [16, 5, 365, 800, 882, 958],
    [17, 6, 366, 801, 883, 959],
    [0, 7, 367, 802, 884, 960],
    [18, 8, 368, 803, 885, 961],
    [19, 9, 369, 804, 886, 962],
    [22, 10, 370, 805, 887, 963],
    [0, 11, 371, 806, 888, 964],
    [0, 12, 372, 807, 889, 965],
    [23, 13, 373, 808, 890, 966],
    [0, 14, 374, 809, 891, 967],
    [0, 15, 375, 810, 892, 968],
];
/// `g_A2SeamPairDefs[k = dx + 2 dy + 2]`. [C] § E2a
const A2_SEAM_PAIR: [[i32; 2]; 5] = [[373, 372], [372, 375], [0, 0], [373, 374], [374, 375]];
/// `g_A2CliffLayouts[k][j] = {def, file, x, y}`. [C] § I3
const A2_CLIFF: [[[i32; 4]; 5]; 8] = [
    [[376, 1, 0, 4], [378, -1, 2, 4], [377, -1, 4, 4], [377, -1, 6, 4], [376, 2, 8, 4]],
    [[376, 1, 0, 4], [377, -1, 2, 4], [378, -1, 4, 4], [377, -1, 6, 4], [376, 2, 8, 4]],
    [[376, 1, 0, 4], [377, -1, 2, 4], [377, -1, 4, 4], [378, -1, 6, 4], [376, 2, 8, 4]],
    [[376, 2, 8, 4], [377, -1, 6, 4], [382, -1, 4, 4], [381, -1, 4, 6], [379, 2, 4, 8]],
    [[376, 2, 8, 4], [378, -1, 6, 4], [382, -1, 4, 4], [380, -1, 4, 6], [379, 2, 4, 8]],
    [[379, 1, 4, 0], [381, -1, 4, 2], [380, -1, 4, 4], [380, -1, 4, 6], [379, 2, 4, 8]],
    [[379, 1, 4, 0], [380, -1, 4, 2], [381, -1, 4, 4], [380, -1, 4, 6], [379, 2, 4, 8]],
    [[379, 1, 4, 0], [380, -1, 4, 2], [380, -1, 4, 4], [381, -1, 4, 6], [379, 2, 4, 8]],
];
/// `g_A2KingTombCliff` (level 46) `{def, file, x, y}`. [C] § I3
const A2_KING_TOMB: [[i32; 4]; 9] = [
    [384, 0, 8, 0],
    [383, 2, 6, 0],
    [383, 1, 4, 0],
    [383, 0, 2, 0],
    [387, 0, 0, 0],
    [385, 0, 0, 2],
    [385, 1, 0, 4],
    [385, 2, 0, 6],
    [386, 0, 0, 8],
];
/// `g_JungleClearingPerm[r][k]`. [C] § J4
const JUNGLE_PERM: [[i32; 3]; 6] = [[0, 1, 2], [1, 0, 2], [0, 2, 1], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
/// `g_A4DiabloGrid[5 row + column]`. [C] § K2
const A4_DIABLO: [i32; 25] = [
    836, 836, 836, 836, 836, //
    836, 836, 861, 836, 836, //
    836, 858, 862, 859, 836, //
    836, 836, 860, 836, 836, //
    836, 836, 857, 836, 836,
];
/// `g_A5RavineStep[k] = (dx, dy)`. [C] § L3
const A5_RAVINE_STEP: [(i32, i32); 12] =
    [(-1, 0), (0, -1), (1, 0), (0, 1), (0, -1), (1, 0), (0, 1), (-1, 0), (-1, 0), (0, -1), (1, 0), (0, 1)];
/// `g_A5CaveEntries {level, file, far, defTall, defWide}`. [C] § L4
const A5_CAVES: [[i32; 5]; 3] = [[112, 0, 0, 913, 914], [117, 0, 1, 983, 984], [117, 0, 0, 985, 986]];
/// `g_A5SubDefMap {main, subLo, subHi, defDirt, defSnow}`. [C] § L5
const A5_SUB_MAP: [[i32; 5]; 10] = [
    [49, 1, 16, 915, 987],
    [49, 31, 46, 915, 987],
    [48, 1, 1, 883, 959],
    [48, 2, 3, 881, 957],
    [48, 4, 4, 884, 960],
    [48, 5, 5, 895, 971],
    [48, 6, 7, 893, 969],
    [48, 8, 8, 896, 972],
    [48, 30, 30, 0, 0],
    [48, 31, 31, -5, -5],
];
/// `g_A5PlaceTable {level, defTall, defWide, file, count, required}` (the unused column dropped). [C] § L7
const A5_PLACE: [(i32, i32, i32, i32, i32, bool); 15] = [
    (111, 955, 956, 0, 1, true),
    (112, 955, 956, 0, 1, true),
    (117, 955, 956, 1, 1, true),
    (112, 953, 953, -1, 1, true),
    (117, 954, 954, -1, 1, true),
    (111, 944, 947, -1, 1, false),
    (111, 942, 945, -1, 4, false),
    (111, 943, 946, -1, 4, false),
    (112, 941, 941, -1, 1, false),
    (112, 939, 939, -1, 1, false),
    (112, 940, 940, -1, 5, false),
    (117, 948, 948, -1, 4, false),
    (117, 949, 949, -1, 4, false),
    (117, 950, 950, -1, 4, false),
    (117, 951, 951, -1, 3, false),
];
/// `g_BorderCornerIdx[out][in]`, codes -4..4, -1 = none. [C] § E3
const CORNER: [[i32; 9]; 9] = [
    [1, 9, 9, -1, -1, 1, 8, -1, -1],
    [12, -1, -1, -1, -1, 12, 4, -1, -1],
    [5, 2, 2, 10, -1, -1, -1, -1, 10],
    [1, 9, 9, -1, -1, -1, -1, -1, -1],
    [-1; 9],
    [-1, -1, -1, -1, -1, -1, 11, 11, 3],
    [12, -1, -1, -1, -1, 12, 4, 4, 7],
    [-1, -1, 2, 10, -1, -1, -1, -1, 10],
    [-1, -1, 6, 3, -1, -1, 11, 11, 3],
];
/// `g_OutNbrDx/Dy` (W, N, S, E, NW, SE, NE, SW). [C] § D6
const NBR_DX: [i32; 8] = [-1, 0, 0, 1, -1, 1, 1, -1];
const NBR_DY: [i32; 8] = [0, -1, 1, 0, -1, 1, -1, 1];
/// `g_A1RiverIdx[p][k]` for border Def p 4..15. [C] § H3
const RIVER_T: [[i32; 2]; 12] = [
    [2, 2],
    [0, 3],
    [1, 1],
    [3, 0],
    [0, 2],
    [0, 1],
    [1, 0],
    [2, 0],
    [2, 3],
    [1, 3],
    [3, 1],
    [3, 2],
];
/// `g_A1HubDx/Dy`. [C] § H6c
const HUB_DX: [i32; 4] = [-1, 0, 0, 1];
const HUB_DY: [i32; 4] = [0, 1, -1, 0];
/// `g_A1SearchDx/Dy`, `g_A1SearchTurns` (read flat). [C] § H6d
const DX4: [i32; 4] = [1, 0, -1, 0];
const DY4: [i32; 4] = [0, 1, 0, -1];
const TURNS: [i32; 16] = [0, 1, 2, 3, 0, 1, 1, 1, 3, 2, 1, 2, 0, 3, 2, 1];
/// `g_DirOctant` column 0 by [dx + 2][dy + 2]. [C] § H6d
const OCTANT: [[i32; 5]; 5] = [[5, 4, 4, 4, 3], [6, 5, 4, 3, 2], [6, 6, 6, 2, 2], [6, 7, 0, 1, 2], [7, 0, 0, 0, 1]];
/// `g_A1JitterDx/Dy`. [C] § H6e
const JIT_DX: [i32; 4] = [1, 0, -1, 0];
const JIT_DY: [i32; 4] = [0, 1, 0, -1];
/// Cell bits (outdoor.md § B).
pub const OCCUPIED: u32 = 0x1B81;

fn sgn(z: i32) -> i32 {
    z.signum()
}
fn e2(z: i32) -> i32 {
    if z < 0 {
        z - 2
    } else if z > 0 {
        z + 2
    } else {
        0
    }
}

/// `DirFromDelta` + `DirOctantIndex`, then `/ 2`. [C] § H6d
fn dir4(x: i32, y: i32, tx: i32, ty: i32) -> i32 {
    let (mut dx, mut dy) = (tx - x, ty - y);
    let (ax, ay) = (dx.abs(), dy.abs());
    if ax >= 2 * ay {
        dy = if dy < 0 { -1 } else { dy & 1 };
    } else if ay >= 2 * ax {
        dx = if dx < 0 { -1 } else { dx & 1 };
    }
    dx = dx.clamp(-2, 2);
    dy = dy.clamp(-2, 2);
    (OCTANT[(dx + 2) as usize][(dy + 2) as usize] / 2) & 3
}

#[derive(Clone, Copy, Debug)]
struct V {
    x: i32,
    y: i32,
    typ: i32,
    flags: u32,
    next: usize,
}

#[derive(Clone, Copy)]
struct SNode {
    g: i32,
    x: i32,
    y: i32,
    tried: i32,
    row: i32,
    ptr: i32,
    dir: i32,
    parent: Option<usize>,
    child: Option<usize>,
}

// ------------------------------------------------------------------------------------ the window

/// One item of `OutdoorRoomsCreate`, in creation order (rows outer).
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Item {
    /// An embedded preset at its anchor cell: Def, file index (cell bits 16..19), grid0.
    #[serde(rename_all = "camelCase")]
    Preset { cell: [i32; 2], def: i32, file: u32, flags: u32 },
    /// An 8x8 out room; flags = grid0 | 0x80000.
    #[serde(rename_all = "camelCase")]
    OutRoom { cell: [i32; 2], flags: u32 },
}

pub struct Outdoor<'a, 't> {
    pub act: &'a Act<'t>,
    pub t: &'t Tables,
    pub lid: i32,
    pub seed: Rng,
    pub rect: Rect,
    pub cw: i32,
    pub ch: i32,
    pub cell: Vec<u32>,
    pub defg: Vec<i32>,
    pub g0: Vec<u32>,
    rot: HashMap<i32, (i32, i32)>,
    pub flags: u32,
    pub flags_in: u32,
    pub adj: Vec<AdjNode>,
    ltype: i32,
    ring: Vec<V>,
    head: usize,
    /// Road polylines in act tiles.
    pub polys: Vec<Vec<[i32; 2]>>,
    /// Counters of the paths taken (for the report).
    pub hits: BTreeMap<&'static str, u32>,
    /// The LvlSub pass runs with the Act V match callback and `Def` map (§ L5).
    sub_a5: bool,
}

impl<'a, 't> Outdoor<'a, 't> {
    pub fn new(act: &'a Act<'t>, lid: i32) -> R<Self> {
        let t = act.t;
        let rect = *act.rect.get(&lid).ok_or_else(|| GenError::Data(format!("level {lid} has no link-builder rect")))?;
        let (cw, ch) = (tdiv(rect[2], 8), tdiv(rect[3], 8));
        let n = (cw * ch).max(0) as usize;
        let flags = act.oflags.get(&lid).copied().unwrap_or(0);
        Ok(Self {
            act,
            t,
            lid,
            seed: act.level_seed(lid),
            rect,
            cw,
            ch,
            cell: vec![0; n],
            defg: vec![0; n],
            g0: vec![0; n],
            rot: HashMap::new(),
            flags,
            flags_in: flags,
            adj: act.adj.get(&lid).cloned().unwrap_or_default(),
            ltype: t.level(lid)?.ltype,
            ring: Vec::new(),
            head: 0,
            polys: Vec::new(),
            hits: BTreeMap::new(),
            sub_a5: false,
        })
    }

    fn hit(&mut self, what: &'static str) {
        *self.hits.entry(what).or_insert(0) += 1;
    }
    fn inb(&self, x: i32, y: i32) -> bool {
        x >= 0 && x < self.cw && y >= 0 && y < self.ch
    }
    fn ix(&self, x: i32, y: i32) -> R<usize> {
        if self.inb(x, y) {
            Ok((y * self.cw + x) as usize)
        } else {
            unresolved(format!("cell ({x}, {y}) outside the {}x{} grid", self.cw, self.ch))
        }
    }
    pub fn cell_at(&self, x: i32, y: i32) -> u32 {
        self.cell[(y * self.cw + x) as usize]
    }
    pub fn def_at(&self, x: i32, y: i32) -> i32 {
        self.defg[(y * self.cw + x) as usize]
    }

    fn prest_cells(&self, d: i32) -> R<(i32, i32)> {
        let p = self.t.prest(d)?;
        Ok((tdiv(p.sx, 8), tdiv(p.sy, 8)))
    }

    /// § D2: `[Files, RangeB(Files)]` on first use, then `c = (c + 1) % Files`. [C]
    fn rotation(&mut self, d: i32) -> R<i32> {
        if !self.rot.contains_key(&d) {
            let n = self.t.prest(d)?.files;
            let c = self.seed.range(n) as i32;
            self.rot.insert(d, (n, c));
        }
        let r = self.rot.get_mut(&d).unwrap();
        if r.0 == 0 {
            return fatal(format!("rotation of Def {d} with Files 0 (division by zero)"));
        }
        r.1 = tmod(r.1 + 1, r.0);
        Ok(r.1)
    }

    /// `OutPresetPlace`. [C] § D1
    fn place(&mut self, x: i32, y: i32, d: i32, idx: i32, flag: bool) -> R<()> {
        let (w, h) = self.prest_cells(d)?;
        let idx = if idx == -1 { self.rotation(d)? } else { idx };
        for yy in y..y + h {
            for xx in x..x + w {
                let i = self.ix(xx, yy)?;
                let mut c = (self.cell[i] & !0xF0000) | ((idx as u32) << 16) | 0x200;
                if flag && ((4..=15).contains(&d) || (364..=375).contains(&d)) {
                    c |= 1;
                }
                self.cell[i] = c;
                self.defg[i] = 0;
            }
        }
        let i = self.ix(x, y)?;
        self.defg[i] = d;
        Ok(())
    }

    /// `OutPresetFits`. [C] § D3
    fn fits(&self, mut x: i32, mut y: i32, d: i32, pad: i32, sides: u32) -> R<bool> {
        let (mut w, mut h) = if d == 0 { (1, 1) } else { self.prest_cells(d)? };
        if pad != 0 {
            if sides & 1 != 0 {
                y -= pad;
                h += pad;
            }
            if sides & 2 != 0 {
                w += pad;
            }
            if sides & 4 != 0 {
                h += pad;
            }
            if sides & 8 != 0 {
                x -= pad;
                w += pad;
            }
        }
        for yy in y..y + h {
            for xx in x..x + w {
                if !self.inb(xx, yy) || self.cell_at(xx, yy) & OCCUPIED != 0 {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn free(&self, x: i32, y: i32) -> R<bool> {
        let i = self.ix(x, y)?;
        Ok(self.cell[i] & OCCUPIED == 0)
    }

    /// `OutShuffle`: n = w*h, n swaps of two Range(n) draws. [C] § D4
    fn shuffle(&mut self, w: i32, h: i32) -> Vec<(i32, i32)> {
        let n = w * h;
        let mut a: Vec<(i32, i32)> = (0..n.max(0)).map(|i| (i % w, i / w)).collect();
        for _ in 0..n.max(0) {
            let u = self.seed.range(n) as usize;
            let v = self.seed.range(n) as usize;
            a.swap(u, v);
        }
        a
    }

    /// `OutPlaceRandom`. [C] § D5
    fn place_random(&mut self, d: i32, idx: i32, pad: i32, sides: u32) -> R<bool> {
        if (self.cw - 2) * (self.ch - 2) <= 0 {
            return Ok(false);
        }
        for (x, y) in self.shuffle(self.cw - 2, self.ch - 2) {
            if self.fits(x + 1, y + 1, d, pad, sides)? {
                self.place(x + 1, y + 1, d, idx, false)?;
                self.hit("PlaceRandom placed");
                return Ok(true);
            }
        }
        self.hit("PlaceRandom failed");
        Ok(false)
    }

    /// `OutPlaceNear`. [C] § D6
    fn place_near(&mut self, d: i32) -> R<bool> {
        if (self.cw - 2) * (self.ch - 2) <= 0 {
            return Ok(false);
        }
        for (x, y) in self.shuffle(self.cw - 2, self.ch - 2) {
            if self.cell_at(x + 1, y + 1) & 0x80 != 0 {
                for k in 0..8 {
                    let (px, py) = (x + 1 + NBR_DX[k], y + 1 + NBR_DY[k]);
                    if self.fits(px, py, d, 0, 0xF)? {
                        self.place(px, py, d, -1, false)?;
                        self.hit("PlaceNear placed");
                        return Ok(true);
                    }
                }
            }
        }
        self.hit("PlaceNear fallback");
        self.place_random(d, -1, 0, 0xF)
    }

    /// `OutPlaceFar`. [C] § D7
    fn place_far(&mut self, rect: Rect, d: i32, idx: i32, pad: i32, sides: u32) -> R<bool> {
        let (w, h) = (self.cw - 2, self.ch - 2);
        if w <= 0 || h <= 0 {
            return unresolved("PlaceFar on a grid without interior");
        }
        let ox = self.seed.range(w) as i32;
        let oy = self.seed.range(h) as i32;
        let (tx, ty) = (rect[0] + tdiv(rect[2], 2), rect[1] + tdiv(rect[3], 2));
        let (mut best, mut bx, mut by) = (0, -1, -1);
        for r in 0..=h {
            let y = tmod(r + oy, h) + 1;
            for c in 0..=w {
                let x = tmod(c + ox, w) + 1;
                if self.fits(x, y, d, pad, sides)? {
                    let a = (8 * x + self.rect[0] + 4 - tx).abs();
                    let b = (8 * y + self.rect[1] + 4 - ty).abs();
                    let dd = tdiv(if a > b { b + 2 * a } else { a + 2 * b }, 2);
                    if dd > best {
                        (best, bx, by) = (dd, x, y);
                    }
                }
            }
        }
        if bx != -1 && by != -1 {
            self.place(bx, by, d, idx, false)?;
            return Ok(true);
        }
        Ok(false)
    }

    // ---- § C: vertex ring

    /// `VertexRingBuild` + `OutVertsToCells`. [C]; the vertex merge (C5) has no Act I stock case [I].
    fn ring_build(&mut self) -> R<()> {
        let r = self.rect;
        let (x, y, w, h) = (r[0], r[1], r[2] - 1, r[3] - 1);
        let mut vs = vec![
            V { x, y: y + h, typ: 0, flags: 0, next: 1 },
            V { x, y, typ: 0, flags: 0, next: 2 },
            V { x: x + w, y, typ: 0, flags: 0, next: 3 },
            V { x: x + w, y: y + h, typ: 0, flags: 0, next: 0 },
        ];
        for n in self.adj.clone() {
            let q = [n.rect[0], n.rect[1], n.rect[2] - 1, n.rect[3] - 1];
            let (mut p, vert, c, a, b, s, e) = match n.side {
                0 => (0usize, true, -1, q[1] + q[3], q[1], vs[0].y, vs[1].y),
                1 => (1, false, 1, q[0], q[0] + q[2], vs[1].x, vs[2].x),
                2 => (2, true, 1, q[1], q[1] + q[3], vs[2].y, vs[3].y),
                3 => (3, false, -1, q[0] + q[2], q[0], vs[3].x, vs[0].x),
                s => return fatal(format!("adjacency side {s} (level {} to {})", self.lid, n.nbr)),
            };
            let ins = |vs: &mut Vec<V>, p: usize, coord: i32| -> usize {
                let (px, py) = (vs[p].x, vs[p].y);
                let q = V {
                    x: if vert { px } else { coord },
                    y: if vert { coord } else { py },
                    typ: 0,
                    flags: 0,
                    next: vs[p].next,
                };
                vs.push(q);
                let k = vs.len() - 1;
                vs[p].next = k;
                k
            };
            if a * c <= s * c {
                if s * c > b * c {
                    continue;
                }
            } else {
                if a * c > e * c {
                    continue;
                }
                p = ins(&mut vs, p, a);
            }
            vs[p].flags |= 1;
            if n.preset {
                vs[p].flags |= 2;
            }
            if b * c < e * c {
                ins(&mut vs, p, b);
            }
            self.hit("ring seam");
        }
        // To cells.
        let mut v = 0;
        loop {
            vs[v].x = tdiv(vs[v].x - self.rect[0], 8);
            vs[v].y = tdiv(vs[v].y - self.rect[1], 8);
            v = vs[v].next;
            if v == 0 {
                break;
            }
        }
        // Merge equal consecutive vertices.
        let mut head = 0;
        let mut v = head;
        loop {
            let n = vs[v].next;
            if vs[v].x == vs[n].x && vs[v].y == vs[n].y {
                if n == head {
                    head = v;
                }
                vs[v].next = vs[n].next;
                vs[v].flags |= vs[n].flags;
                vs[v].typ = vs[n].typ;
                self.hit("ring merge");
            }
            v = vs[v].next;
            if v == head {
                break;
            }
        }
        self.ring = vs;
        self.head = head;
        Ok(())
    }

    fn ring_list(&self) -> Vec<usize> {
        let mut out = Vec::new();
        let mut v = self.head;
        loop {
            out.push(v);
            v = self.ring[v].next;
            if v == self.head {
                return out;
            }
        }
    }

    /// `SeamWarpFlag`. [C] § E1
    fn seam_warp_flag(&self, v: &V) -> u32 {
        let (x, y, cw, ch) = (v.x, v.y, self.cw, self.ch);
        let side = if x == 0 {
            if y == 0 {
                1
            } else {
                0
            }
        } else if y == 0 {
            1 + (x == cw - 1) as i32
        } else if x == cw - 1 {
            2 + (y == ch - 1) as i32
        } else if y == ch - 1 {
            3
        } else {
            return 0;
        };
        let (dx, dy) = PROBE[side as usize];
        let (px, py) = (dx + 8 * x + self.rect[0], dy + 8 * y + self.rect[1]);
        for n in &self.adj {
            let r = n.rect;
            if n.side == side && r[0] <= px && px < r[0] + r[2] && r[1] <= py && py < r[1] + r[3] {
                let vis = self.act.vis(self.lid);
                for (k, &vk) in vis.iter().enumerate() {
                    if vk == n.nbr {
                        return 0x10 << k;
                    }
                }
                return 0;
            }
        }
        0
    }

    fn seg_cells(&self, v: usize) -> Vec<(i32, i32)> {
        let a = self.ring[v];
        let n = self.ring[a.next];
        if a.x == n.x {
            let (lo, hi) = (a.y.min(n.y), a.y.max(n.y));
            (lo..=hi).map(|y| (a.x, y)).collect()
        } else {
            let (lo, hi) = (a.x.min(n.x), a.x.max(n.x));
            (lo..=hi).map(|x| (x, a.y)).collect()
        }
    }

    /// `OutSeamMark`. [C] § E1
    fn seam_mark(&mut self) -> R<()> {
        for v in self.ring_list() {
            let vv = self.ring[v];
            if vv.flags & 1 != 0 {
                let f = self.seam_warp_flag(&vv);
                let cv = if vv.typ != 0 { 3 } else { 1 };
                for (x, y) in self.seg_cells(v) {
                    if !self.inb(x, y) {
                        return fatal("seam cell out of grid");
                    }
                    let i = self.ix(x, y)?;
                    self.g0[i] |= f;
                    self.cell[i] |= cv;
                }
            }
        }
        Ok(())
    }

    /// Border style. [C] § E2
    fn style(&self, t: i32) -> R<usize> {
        match self.ltype {
            2 => Ok(if t != 0 { 0 } else { 1 }),
            16 => Ok(2),
            27 => Ok(3),
            31 => Ok(4 + (self.lid == 117) as usize),
            _ => unresolved(format!("border style of level type {}", self.ltype)),
        }
    }

    /// `OutBorderBuild` + `OutCornerFlood`. [C] § E2–E4
    fn border_build(&mut self, act_idx: i32) -> R<()> {
        for v in self.ring_list() {
            let vv = self.ring[v];
            let n = self.ring[vv.next];
            let nn = self.ring[n.next];
            let (dx, dy) = (sgn(n.x - vv.x), sgn(n.y - vv.y));
            let (dx2, dy2) = (sgn(nn.x - n.x), sgn(nn.y - n.y));
            let (ax, ay) = (dx.abs(), dy.abs());
            let ln = if ax != 0 { (vv.x - n.x).abs() } else { (vv.y - n.y).abs() };
            let mut cv: u32 = if vv.typ != 0 { 3 } else { 1 };
            let s = self.style(vv.typ)?;
            let di = match (dx, dy) {
                (-1, 0) => 0,
                (0, -1) => 1,
                (1, 0) => 2,
                (0, 1) => 3,
                _ => return unresolved("zero-length ring segment (g_BorderDirIdx centre)"),
            };
            let d = BDEFS[1 + di][s];
            if vv.flags & 2 == 0 {
                let (mut x, mut y) = (vv.x, vv.y);
                while (x, y) != (n.x, n.y) {
                    y += dy;
                    x += dx;
                    self.place(x, y, d, -1, false)?;
                    let i = self.ix(x, y)?;
                    self.cell[i] |= cv;
                }
            }
            if vv.flags & 1 != 0 && vv.flags & 2 == 0 {
                let mx = vv.x.min(n.x) + tdiv(ln * ax, 2);
                let my = vv.y.min(n.y) + tdiv(ln * ay, 2);
                if matches!(act_idx, 0 | 3 | 4) {
                    let val = if self.lid == 17 && matches!(act_idx, 0 | 4) { 0x40400 } else { 0x30400 };
                    let i = self.ix(mx, my)?;
                    self.cell[i] = (self.cell[i] & !0xF0000) | val;
                    self.hit("seam opening");
                } else if act_idx == 1 {
                    let k = (dx + 2 * dy + 2) as usize;
                    self.place(mx, my, A2_SEAM_PAIR[k][0], -1, false)?;
                    self.place(mx + ax, my + ay, A2_SEAM_PAIR[k][1], -1, false)?;
                    self.hit("seam opening (Act II pair)");
                }
            }
            let t = if vv.typ != 0 { vv.typ } else { n.typ };
            if t != 0 {
                cv |= 2;
            }
            let s = self.style(t)?;
            let a = if vv.flags & 2 != 0 { e2(dx) } else { e2(2 * dx) };
            let b = if n.flags & 2 != 0 { e2(dx2) + dy2 } else { e2(2 * dx2) + 2 * dy2 };
            let c = if vv.flags & 2 != 0 { dy } else { 2 * dy };
            let inc = a + c;
            if !(-4..=4).contains(&inc) || !(-4..=4).contains(&b) {
                return unresolved("corner code outside -4..4");
            }
            let k = CORNER[(b + 4) as usize][(inc + 4) as usize];
            if k == -1 {
                continue;
            }
            let mut cd = BDEFS[k as usize][s];
            if cd == 0x13 {
                cd = if vv.typ == 1 { 0x13 + (n.typ != 1) as i32 } else { 0x15 };
            } else if cd == 0 {
                continue;
            }
            self.place(n.x, n.y, cd, -1, false)?;
            let i = self.ix(n.x, n.y)?;
            self.cell[i] |= cv;
        }
        // § E4 corner flood.
        for (xf, yf, dx, dy) in [(0, 0, 1, 1), (1, 0, -1, 1), (0, 1, 1, -1), (1, 1, -1, -1)] {
            let x0 = if xf != 0 { self.cw - 1 } else { 0 };
            let mut y = if yf != 0 { self.ch - 1 } else { 0 };
            while self.cell[self.ix(x0, y)?] & 1 == 0 {
                let mut x = x0;
                loop {
                    let i = self.ix(x, y)?;
                    if self.cell[i] & 1 != 0 {
                        break;
                    }
                    self.cell[i] |= 0x100;
                    x += dx;
                }
                y += dy;
            }
        }
        Ok(())
    }

    // ---- § G: LvlSub border stamps

    /// `OutBorderSubApply(type, base)`. [C] for the draws; G3/G4 details marked below.
    fn border_sub(&mut self, typ: i32, base: i32) -> R<()> {
        let Some(first) = self.t.lvlsub.iter().position(|s| s.typ == typ) else {
            return Err(GenError::Data(format!("LvlSub has no Type {typ}")));
        };
        let mut i = first;
        let mut wild = -1;
        while i < self.t.lvlsub.len() && self.t.lvlsub[i].typ == typ {
            self.bsub_record(i, typ, base, &mut wild)?;
            i += 1;
        }
        Ok(())
    }

    fn bsub_record(&mut self, ri: usize, typ: i32, base: i32, wild: &mut i32) -> R<()> {
        let t = self.t;
        let rec = &t.lvlsub[ri];
        let s = t.sub_ds1.get(&ri).ok_or_else(|| GenError::Data(format!("LvlSub record {ri} DS1 not loaded")))?;
        let g = &s.groups;
        if g.is_empty() {
            return Ok(());
        }
        if *wild == -1 {
            *wild = 62;
        }
        let st = if rec.bord == 0 { self.seed.range(g.len() as i32) as usize } else { 0 };
        for k in 0..g.len() {
            let ok = self.bsub_group(typ, base, *wild, rec, s, &g[(st + k) % g.len()])?;
            if ok && rec.bord == 0 {
                return Ok(());
            }
        }
        Ok(())
    }

    fn bsub_group(&mut self, typ: i32, base: i32, wild: i32, rec: &SubRow, s: &SubDs1, g: &[i32; 5]) -> R<bool> {
        let gs = rec.gs;
        let off = if typ == 1 && self.flags & 0xC != 0 { -1 } else { 1 };
        let nx = self.cw - g[2] * gs + off;
        let ny = self.ch - g[3] * gs + 1;
        let n = nx * ny;
        if n == 0 {
            return Ok(false);
        }
        if n < 0 {
            // unresolved: G3 N < 0 (reference backlog); the reference model returns 0.
            self.hit("border sub N < 0 (unresolved G3)");
            return Ok(false);
        }
        let skip22 = typ == 1 && (2..=7).contains(&self.lid) && nx < 6 && ny < 6;
        let mut lst: Vec<(i32, i32)> = (0..n).map(|i| (i % nx, i / nx)).collect();
        for _ in 0..n {
            let a = self.seed.range(n) as usize;
            let b = self.seed.range(n) as usize;
            lst.swap(a, b);
        }
        let mut ret = false;
        for (px, py) in lst {
            if skip22 && px == 2 && py == 2 {
                continue;
            }
            if self.bsub_fits(base, wild, s, g, gs, px, py)? {
                let v = self.seed.range(g[4]) as i32;
                self.bsub_stamp(base, wild, s, g, gs, px, py, (g[2] + 1) * (v + 1))?;
                self.hit("border sub stamp");
                ret = true;
                if rec.bord == 0 || rec.bord == 1 {
                    return Ok(true);
                }
            }
        }
        Ok(ret)
    }

    fn bsub_cells(s: &SubDs1, g: &[i32; 5], gs: i32, px: i32, py: i32, srcx: i32) -> R<Vec<(i32, i32, u32, u32)>> {
        let (px, py) = (px - tmod(px, gs), py - tmod(py, gs));
        let mut out = Vec::new();
        for gy in 0..g[3] {
            for gx in 0..g[2] {
                let si = ((g[1] + gy) as usize) * s.cols + (g[0] + gx + srcx) as usize;
                let w = if s.wall.is_empty() { 0 } else { *s.wall.get(si).ok_or_else(|| GenError::Data("border DS1 index".into()))? };
                let f = if s.floor.is_empty() { 0 } else { *s.floor.get(si).ok_or_else(|| GenError::Data("border DS1 index".into()))? };
                out.push((px + gs * gx, py + gs * gy, w, f));
            }
        }
        Ok(out)
    }

    /// G4 match. unresolved (the reference grades the layer choice and the "others" [I]):
    /// wall layer 0 bit 0 = a border-Def cell (sub-index - 1 + base, 62 = wild),
    /// floor bit 1 = must be free, other cells unconstrained.
    fn bsub_fits(&self, base: i32, wild: i32, s: &SubDs1, g: &[i32; 5], gs: i32, px: i32, py: i32) -> R<bool> {
        for (x, y, w, f) in Self::bsub_cells(s, g, gs, px, py, 0)? {
            if !self.inb(x, y) {
                return unresolved("border sub cell outside the grid");
            }
            let d = self.def_at(x, y);
            if self.sub_a5 {
                if !self.a5_match(x, y, d, w)? {
                    return Ok(false);
                }
            } else if w & 1 != 0 {
                let o = ((w >> 8) & 0xFF) as i32 - 1;
                if o != wild && base + o != d {
                    return Ok(false);
                }
                if self.cell_at(x, y) & 0x400 != 0 {
                    return Ok(false);
                }
            } else if f & 2 != 0 && !self.fits(x, y, 0, 0, 0)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    fn bsub_stamp(&mut self, base: i32, wild: i32, s: &SubDs1, g: &[i32; 5], gs: i32, px: i32, py: i32, srcx: i32) -> R<()> {
        for (x, y, w, f) in Self::bsub_cells(s, g, gs, px, py, srcx)? {
            let i = self.ix(x, y)?;
            if w & 1 != 0 {
                let o = ((w >> 8) & 0xFF) as i32 - 1;
                let d = if self.sub_a5 { self.a5_map((w >> 20) & 0x3F, (w >> 8) & 0xFF)? } else { base + o };
                if d != -5 && o != wild {
                    self.place(x, y, d, 0, true)?;
                }
            } else if f & 2 != 0 {
                self.defg[i] = 0;
                self.cell[i] = 0;
            } else {
                self.defg[i] = 0;
                self.cell[i] = 0x100;
            }
        }
        Ok(())
    }

    // ---- § H: Act I

    /// `A1CliffMark`, the reference model's rule. [C]
    fn a1_cliff_mark(&mut self) {
        let ring = self.head;
        let mut p = ring;
        while self.ring[p].next != ring {
            p = self.ring[p].next;
        }
        let mut v = ring;
        let mut first = ring;
        let mut done = false;
        loop {
            let mut w = v;
            let (vv, n0, pp) = (self.ring[v], self.ring[self.ring[v].next], self.ring[p]);
            let start = (vv.x < n0.x && vv.y < pp.y && vv.flags & 1 == 0 && pp.flags & 1 == 0)
                || (n0.y < vv.y && vv.x < pp.x && vv.flags & 1 == 0 && pp.flags & 1 == 0);
            if start {
                let mut last = None;
                loop {
                    if w == first {
                        done = true;
                    }
                    let n = self.ring[w].next;
                    let (ww, nv) = (self.ring[w], self.ring[n]);
                    if ww.y < nv.y || nv.x < ww.x || ww.flags & 1 != 0 || nv.flags & 1 != 0 {
                        break;
                    }
                    let nn = self.ring[nv.next];
                    if (ww.x < nv.x && nv.y < nn.y && nv.flags & 1 == 0) || (nv.y < ww.y && nv.x < nn.x && nv.flags & 1 == 0) {
                        last = Some(w);
                    }
                    w = n;
                    if n == v {
                        break;
                    }
                }
                if let Some(last) = last {
                    let mut q = v;
                    while q != last {
                        self.ring[q].typ = 1;
                        q = self.ring[q].next;
                    }
                    self.ring[q].typ = 1;
                    self.flags |= 0x20;
                    self.hit("A1 cliff run");
                }
            }
            v = self.ring[w].next;
            if done {
                return;
            }
            p = w;
            first = ring;
            if v == ring {
                return;
            }
        }
    }

    fn a1_river_clear(&self, x: i32) -> R<bool> {
        for y in 0..self.ch {
            if self.cell[self.ix(x, y)?] & 2 != 0 || self.cell[self.ix(x + 1, y)?] & 2 != 0 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// `A1RiverPlace`. [C] § H3
    fn a1_river(&mut self, x: i32) -> R<()> {
        for y in 0..self.ch {
            for (col, d, k) in [(x, 26, 0usize), (x + 1, 27, 1usize)] {
                let i = self.ix(col, y)?;
                let (c, pd) = (self.cell[i], self.defg[i]);
                let idx = if pd == 0 {
                    if c & 0x100 != 0 {
                        0
                    } else {
                        3
                    }
                } else if pd == 7 && c & 0xF0000 == 0x30000 {
                    3
                } else if (4..=15).contains(&pd) {
                    RIVER_T[(pd - 4) as usize][k]
                } else {
                    // [I] a Def above 15 would read past the table; no logged window had one.
                    return unresolved(format!("river over Def {pd}"));
                };
                self.place(col, y, d, idx, false)?;
            }
        }
        self.hit("A1 river");
        if self.flags & 0x14 != 0 {
            self.a1_bridge(x)?;
        }
        Ok(())
    }

    /// `A1BridgePlace`. unresolved: which cells are "the free cells beside"
    /// is [L]; this is the reference model's reading (flags & 4: x - 1 only, else x - 1 and x + 2).
    fn a1_bridge(&mut self, x: i32) -> R<()> {
        let n = self.ch - 2;
        let s0 = self.seed.range(n) as i32;
        for k in 0..n.max(0) {
            let y = tmod(k + s0, n) + 1;
            if self.flags & 4 == 0 {
                if !self.free(x - 1, y)? || !self.free(x + 2, y)? {
                    continue;
                }
            } else if !self.free(x - 1, y)? {
                continue;
            }
            if self.cell_at(x, y) & 0xF0000 != 0x30000 || self.cell_at(x + 1, y) & 0xF0000 != 0x30000 {
                continue;
            }
            self.place(x, y, 28, 1, false)?;
            self.place(x + 1, y, 28, 2 + (self.flags & 4 != 0) as i32, false)?;
            self.hit("A1 bridge");
            return Ok(());
        }
        Ok(())
    }

    fn a1_cave_try(&mut self, x: i32, y: i32) -> R<bool> {
        match self.def_at(x, y) {
            16 => self.place(x, y, 25, -1, false)?,
            17 => self.place(x, y, 24, -1, false)?,
            _ => return Ok(false),
        }
        self.flags |= 0x40;
        Ok(true)
    }

    /// `A1RiverEastAndCave`. [C] § H2
    fn a1_river_east_cave(&mut self) -> R<()> {
        if self.flags & 0xC != 0 && self.a1_river_clear(self.cw - 2)? {
            self.a1_river(self.cw - 2)?;
        }
        if self.flags & 0x20 != 0 && self.flags & 0x40 == 0 {
            let r = self.seed.step();
            let mut hit = false;
            if r & 1 == 0 {
                'a: for y in 0..self.ch {
                    for x in 0..self.cw {
                        if self.a1_cave_try(x, y)? {
                            hit = true;
                            break 'a;
                        }
                    }
                }
            } else {
                // Columns outer with the bounds swapped, as the code. [C]
                'b: for x in 0..self.ch {
                    for y in 0..self.cw {
                        if !self.inb(x, y) {
                            return unresolved("cliff cave scan past the grid (swapped bounds)");
                        }
                        if self.a1_cave_try(x, y)? {
                            hit = true;
                            break 'b;
                        }
                    }
                }
            }
            if !hit {
                return fatal("cliff cave not placed");
            }
            self.hit("A1 cliff cave");
        }
        if self.flags & 0x1C != 0 && self.flags & 0x40 == 0 {
            let x0 = self.cw - if self.flags & 0x10 != 0 { 4 } else { 5 };
            let r = self.seed.step() & 3;
            let x = if r & 1 != 0 { 3 } else { x0 };
            let y = if r >> 1 != 0 { 3 } else { self.ch - 4 };
            self.place(x, y, 51 + (self.lid == 2) as i32, -1, false)?;
            self.flags |= 0x40;
            self.hit("A1 corner cave");
        }
        Ok(())
    }

    /// `A1RiverMidTransCave`. [C] § H4
    fn a1_mid_trans_cave(&mut self) -> R<()> {
        let xm = tdiv(self.cw, 2) - 1;
        if self.flags & 0x10 != 0 && self.a1_river_clear(xm)? {
            self.a1_river(xm)?;
        }
        if self.flags & 0x80 != 0 {
            self.place(0, 0, 3, 1, false)?;
        }
        if self.flags & 0x100 != 0 {
            self.place(self.cw - 7, 0, 3, 2, false)?;
        }
        if self.flags & 0x200 != 0 {
            self.place(0, 1, 2, 1, false)?;
        }
        if self.flags & 0x400 != 0 {
            self.place(0, self.ch - 6, 2, 1, false)?;
        }
        if self.flags & 0x40 == 0 {
            let ok = if self.lid == 2 {
                let town = *self.act.rect.get(&1).ok_or_else(|| GenError::Data("no Rogue Encampment rect".into()))?;
                self.place_far(town, 52, -1, 1, 0xF)?
            } else {
                self.place_random(51, -1, 1, 0xF)?
            };
            if !ok {
                return fatal("cave not placed");
            }
            self.flags |= 0x40;
        }
        Ok(())
    }

    fn snap(&self, pt: [i32; 3]) -> [i32; 3] {
        let (mut x, mut y, d) = (pt[0] - self.rect[0], pt[1] - self.rect[1], pt[2]);
        match d {
            0 => x = tdiv(x, 8) * 8 + 11,
            1 => y = tdiv(y, 8) * 8 + 11,
            2 => x = tdiv(x, 8) * 8 - 5,
            3 => y = tdiv(y, 8) * 8 - 5,
            _ => {}
        }
        [x + self.rect[0], y + self.rect[1], d]
    }

    /// `A1Paths`: endpoints, hub, search, jitter. [C] § H6
    fn a1_paths(&mut self) -> R<()> {
        let (lx, ly) = (self.rect[0], self.rect[1]);
        let mut a: Vec<[i32; 3]> = Vec::new();
        for n in &self.adj {
            if n.nbr == 1 {
                let r = n.rect;
                let off = match n.side {
                    0 => (59, 19),
                    1 => (29, 35),
                    2 => (4, 22),
                    3 => (29, 3),
                    s => return unresolved(format!("town node side {s}")),
                };
                a.push([r[0] + off.0, r[1] + off.1, n.side]);
            } else if n.nbr == 26 {
                a.push([n.rect[0] + 27, n.rect[1] + 13, 1]);
            }
        }
        for x in 0..self.cw {
            for y in 0..self.ch {
                let d = self.def_at(x, y);
                let idx = (self.cell_at(x, y) >> 16) & 0xF;
                let dr = match (d, idx) {
                    (4, 3) => 3,
                    (5, 3) => 0,
                    (6, 3) => 1,
                    (7, 3) => 2,
                    (24, _) => 1,
                    (25, _) => 0,
                    (28, 1) if x == self.cw - 2 => 2,
                    (51 | 52, i) => (i != 0) as i32,
                    _ => 4,
                };
                if dr != 4 {
                    a.push([lx + 3 + 8 * x, ly + 3 + 8 * y, dr]);
                }
            }
        }
        if a.len() > 6 {
            return unresolved("more than 6 road endpoints");
        }
        let bp: Vec<[i32; 3]> = a.iter().map(|p| self.snap(*p)).collect();
        let cnt = a.len() as i32;
        // Hub (§ H6c).
        let mut d: Vec<[i32; 3]> = Vec::new();
        let (mut bx, mut by) = (-1, -1);
        if self.flags & 0x10 != 0 {
            let xc = tdiv(self.cw, 2) - 1;
            for yy in 1..self.cw - 1 {
                if yy >= self.ch {
                    return unresolved("BridgeFind reads past the grid (row bound cw - 1)");
                }
                if self.def_at(xc, yy) == 28 && (self.cell_at(xc, yy) >> 16) & 0xF == 1 {
                    (bx, by) = (xc, yy);
                    break;
                }
            }
        }
        if bx != -1 {
            let xx = lx + 3 + bx * 8;
            for p in &a {
                d.push(if xx < p[0] { [xx + 8, ly + 3 + by * 8, 0] } else { [xx, ly + 3 + by * 8, 2] });
            }
            self.hit("A1 road hub at the bridge");
        } else if cnt > 0 {
            let (cx, cy) = if cnt == 1 {
                (tdiv(self.cw, 2), tdiv(self.ch, 2))
            } else {
                (tdiv(a.iter().map(|p| p[0] - lx).sum(), cnt * 8), tdiv(a.iter().map(|p| p[1] - ly).sum(), cnt * 8))
            };
            let (mut hx, mut hy) = (0, 0);
            'h: for r in 0..8 {
                for j in 0..4 {
                    hx = HUB_DX[j] * r + cx;
                    hy = HUB_DY[j] * r + cy;
                    if self.inb(hx, hy) && self.free(hx, hy)? {
                        break 'h;
                    }
                }
            }
            d = vec![[lx + 3 + hx * 8, ly + 3 + hy * 8, 4]; a.len()];
        }
        let c: Vec<[i32; 3]> = d.iter().map(|p| self.snap(*p)).collect();
        for i in 0..a.len() {
            match self.a1_search(bp[i], c[i]) {
                Some(path) => {
                    for &(x, y) in &path {
                        if self.inb(x, y) {
                            let k = self.ix(x, y)?;
                            self.cell[k] |= 0x80;
                        }
                    }
                    // § H6e jitter: r = step & 3, two draws per interior vertex (target -> start).
                    let mut r = (self.seed.step() & 3) as usize;
                    let mut pts: Vec<[i32; 2]> = path.iter().map(|&(x, y)| [x, y]).collect();
                    let m = pts.len();
                    for q in pts.iter_mut().take(m.saturating_sub(1)).skip(1) {
                        let s1 = self.seed.step();
                        let s2 = self.seed.step();
                        q[0] = self.rect[0] + 8 * q[0] + 3 + ((s1 & 1) as i32 + 2) * JIT_DX[r];
                        q[1] = self.rect[1] + 8 * q[1] + 3 + ((s2 & 1) as i32 + 2) * JIT_DY[r];
                        r = (r + 1) & 3;
                    }
                    pts[0] = [c[i][0], c[i][1]];
                    pts[m - 1] = [bp[i][0], bp[i][1]];
                    if d[i][2] != 4 {
                        pts.insert(0, [d[i][0], d[i][1]]);
                    }
                    pts.push([a[i][0], a[i][1]]);
                    self.polys.push(pts);
                    self.hit("A1 road path found");
                }
                None => self.hit("A1 road path not found"),
            }
        }
        Ok(())
    }

    /// `A1PathSearch`: iterative deepening on cells. [C] § H6d
    fn a1_search(&mut self, bw: [i32; 3], cw_: [i32; 3]) -> Option<Vec<(i32, i32)>> {
        let (sx, sy) = (tdiv(bw[0] - self.rect[0], 8), tdiv(bw[1] - self.rect[1], 8));
        let (tx, ty) = (tdiv(cw_[0] - self.rect[0], 8), tdiv(cw_[1] - self.rect[1], 8));
        if (sx - tx).abs() + (sy - ty).abs() <= 1 {
            return Some(vec![(sx, sy), (tx, ty)]);
        }
        let h = |x: i32, y: i32| {
            let (a, b) = ((x - tx).abs(), (y - ty).abs());
            a.min(b) + 2 * a.max(b)
        };
        let h0 = h(sx, sy);
        let d0 = dir4(sx, sy, tx, ty);
        let mut bound = h0 + tdiv(h0, 2);
        let top = bound + 35;
        loop {
            let (res, cnt) = self.a1_ida(sx, sy, tx, ty, d0, bound);
            bound += 5;
            if cnt > 899 {
                self.hit("A1 road search pool exhausted");
                return None;
            }
            if res.is_some() {
                return res;
            }
            if bound >= top {
                return None;
            }
        }
    }

    fn a1_ida(&self, sx: i32, sy: i32, tx: i32, ty: i32, d0: i32, bound: i32) -> (Option<Vec<(i32, i32)>>, usize) {
        let mut pool = vec![SNode { g: 0, x: sx, y: sy, tried: -1, row: 0, ptr: 0, dir: d0 & 3, parent: None, child: None }];
        let mut node = 0usize;
        loop {
            let nd = pool[node];
            if nd.x == tx && nd.y == ty {
                let mut path = Vec::new();
                let mut q = Some(node);
                while let Some(k) = q {
                    path.push((pool[k].x, pool[k].y));
                    q = pool[k].parent;
                }
                return (Some(path), pool.len());
            }
            let (nx, ny) = (nd.x + DX4[nd.dir as usize], nd.y + DY4[nd.dir as usize]);
            let mut ok = false;
            if nx == tx && ny == ty {
                ok = true;
            } else if self.inb(nx, ny) && self.cell_at(nx, ny) & 0x200 == 0 {
                ok = true;
                let mut q = Some(node);
                while let Some(k) = q {
                    if pool[k].x == nx && pool[k].y == ny {
                        ok = false;
                        break;
                    }
                    q = pool[k].parent;
                }
            }
            if ok {
                let cost = if nd.x == nx || nd.y == ny { 2 } else { 3 };
                let (a, b) = ((nx - tx).abs(), (ny - ty).abs());
                let hh = a.min(b) + 2 * a.max(b);
                let f = hh + nd.g + cost;
                if f <= bound {
                    let c = match nd.child {
                        Some(c) => c,
                        None => {
                            if pool.len() == 900 {
                                return (None, pool.len());
                            }
                            pool.push(SNode { g: 0, x: 0, y: 0, tried: 0, row: 0, ptr: 0, dir: 0, parent: Some(node), child: None });
                            let c = pool.len() - 1;
                            pool[node].child = Some(c);
                            c
                        }
                    };
                    let td = dir4(nx, ny, tx, ty);
                    let row = (nd.dir - td) & 3;
                    pool[c] = SNode {
                        g: nd.g + cost,
                        x: nx,
                        y: ny,
                        tried: 0,
                        row,
                        ptr: 0,
                        dir: (TURNS[(4 * row) as usize] + td) & 3,
                        parent: pool[c].parent,
                        child: pool[c].child,
                    };
                    node = c;
                    continue;
                }
            }
            // § H6d backtrack.
            let mut n = node;
            let turn = |p: &mut SNode| {
                p.ptr += 1;
                p.dir = (TURNS[((4 * p.row + p.ptr) % 16) as usize] + p.dir) & 3;
            };
            if pool[n].tried < 4 {
                turn(&mut pool[n]);
            }
            pool[n].tried += 1;
            if pool[n].tried == 3 {
                loop {
                    if n == 0 {
                        return (None, pool.len());
                    }
                    n = pool[n].parent.expect("non-root has a parent");
                    turn(&mut pool[n]);
                    pool[n].tried += 1;
                    if pool[n].tried != 3 {
                        break;
                    }
                }
            }
            node = n;
        }
    }

    /// `OutWaypointPlace`. [C]; the level-3 fallback has no stock case [I].
    fn waypoint(&mut self) -> R<()> {
        if self.lid == 3 {
            let vis = self.act.vis(3);
            let k = vis.iter().position(|&v| v == 2).unwrap_or(8);
            let f = if k < 8 { 0x10u32 << k } else { 0 };
            for y in 0..self.ch {
                for x in 0..self.cw {
                    if self.g0[self.ix(x, y)?] & f != 0 && self.cell_at(x, y) & 0x400 != 0 {
                        let mut x = if x == 0 { 1 } else { x };
                        let mut y = if y == 0 { 1 } else { y };
                        if x == self.cw - 1 {
                            x -= 1;
                        }
                        if y == self.ch - 1 {
                            y -= 1;
                        }
                        let i = self.ix(x, y)?;
                        self.g0[i] |= 0x20000;
                        self.cell[i] |= 0x800;
                        self.hit("waypoint by the Blood Moor seam");
                        return Ok(());
                    }
                }
            }
            // unresolved: F1 fallback on level 3 (no stock case); continues as the other levels.
            self.hit("waypoint level-3 fallback (unresolved F1)");
        }
        if (self.cw - 2) * (self.ch - 2) <= 0 {
            return Ok(());
        }
        for (x, y) in self.shuffle(self.cw - 2, self.ch - 2) {
            if self.cell_at(x + 1, y + 1) & OCCUPIED == 0 {
                let i = self.ix(x + 1, y + 1)?;
                self.g0[i] |= 0x10000;
                self.cell[i] |= 0x800;
                self.hit("waypoint placed");
                return Ok(());
            }
        }
        self.hit("waypoint not placed");
        Ok(())
    }

    /// `OutShrinesPlace`. [C] § F2
    fn shrines(&mut self, mut count: i32) -> R<()> {
        let mut r = self.seed.step() & 3;
        if (self.cw - 2) * (self.ch - 2) <= 0 {
            return Ok(());
        }
        for (x, y) in self.shuffle(self.cw - 2, self.ch - 2) {
            if count <= 0 {
                break;
            }
            if self.cell_at(x + 1, y + 1) & OCCUPIED == 0 {
                let i = self.ix(x + 1, y + 1)?;
                self.g0[i] |= 0x1000 << r;
                self.cell[i] |= 0x1000;
                r = (r + 1) & 3;
                count -= 1;
                self.hit("shrine placed");
            }
        }
        Ok(())
    }

    fn one_or_two(&mut self, d: i32, s: bool) -> R<()> {
        let r = self.seed.step();
        if r & 3 == 0 {
            self.place_near(d)?;
            self.place_near(d)?;
        } else {
            self.place_near(d)?;
            if s && self.seed.step() & 1 != 0 {
                self.place_near(49)?;
            }
        }
        Ok(())
    }

    fn rand(&mut self, d: i32) -> R<()> {
        self.place_random(d, -1, 0, 0xF).map(|_| ())
    }

    /// `OutdoorAct1`. [C] § H1
    fn act1(&mut self) -> R<()> {
        let lid = self.lid;
        if ![2, 3, 17].contains(&lid) {
            self.a1_cliff_mark();
        }
        self.seam_mark()?;
        self.border_build(0)?;
        if (2..=7).contains(&lid) {
            self.border_sub(0, 4)?;
            self.a1_river_east_cave()?;
            self.border_sub(1, 4)?;
            self.border_sub(2, 4)?;
            self.a1_mid_trans_cave()?;
            self.border_sub(3, 4)?;
            self.a1_paths()?;
        }
        if lid == 39 {
            for t in 0..4 {
                self.border_sub(t, 4)?;
            }
        }
        if (3..=6).contains(&lid) {
            self.waypoint()?;
        }
        if (2..=7).contains(&lid) {
            self.shrines(5)?;
        }
        match lid {
            2 => {
                self.place_near(46)?;
                self.one_or_two(47, false)?;
                self.rand(29)?;
                self.rand(30)?;
            }
            3 => {
                self.one_or_two(48, true)?;
                self.rand(44)?;
                self.rand(29)?;
                self.rand(30)?;
            }
            4 => {
                self.place_near(160)?;
                self.place_near(45)?;
                self.rand(162)?;
                self.one_or_two(47, true)?;
                self.one_or_two(42, false)?;
                self.rand(31)?;
            }
            5 => {
                self.rand(161)?;
                self.rand(41)?;
                self.rand(40)?;
                self.one_or_two(48, true)?;
                self.one_or_two(43, false)?;
                self.rand(29)?;
                self.rand(30)?;
            }
            6 => {
                self.rand(163)?;
                self.rand(38)?;
                self.rand(39)?;
                self.one_or_two(47, true)?;
                self.one_or_two(42, false)?;
                self.rand(29)?;
                self.rand(30)?;
            }
            7 => {
                self.one_or_two(48, true)?;
                self.one_or_two(43, false)?;
                self.rand(31)?;
            }
            17 => self.place(1, 1, 108, -1, false)?,
            39 => {
                for d in [50, 46, 31, 38, 39, 29, 30] {
                    self.rand(d)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `OutdoorLevelBuild` window: ring, then the act's generator (level 134 takes Act II's).
    pub fn run(&mut self) -> R<()> {
        let row = self.t.level(self.lid)?;
        if row.drlg != 3 {
            return unresolved(format!("level {} is not an outdoor level (DrlgType {})", self.lid, row.drlg));
        }
        let act_idx = if self.lid == 134 { 1 } else { row.act };
        self.ring_build()?;
        match act_idx {
            0 => self.act1(),
            1 => self.act2(),
            2 => self.act3(),
            3 => self.act4(),
            4 => self.act5(),
            a => unresolved(format!("level {}: act {a}", self.lid)),
        }
    }

    // ---- § I: Act II

    /// `OutA2PlaceList`. [C] § I4
    fn place_list(&mut self, defs: &[i32], per_file: bool) -> R<()> {
        let n = defs.len() as i32;
        let mut k = self.seed.range(n) as i32;
        for _ in 0..n {
            let d = defs[k as usize];
            if per_file {
                for i in 0..self.t.prest(d)?.files {
                    self.place_random(d, i, 0, 0xF)?;
                }
            } else {
                self.place_random(d, -1, 0, 0xF)?;
            }
            k = tmod(k + 1, n);
        }
        Ok(())
    }

    /// `OutA2BorderSubs`. [C] § I2
    fn a2_subs(&mut self) -> R<()> {
        for t in [2, 1, 3] {
            self.border_sub(t, 364)?;
        }
        Ok(())
    }

    /// `OutA2SpecialArea`: a failure is fatal. [C] § I5
    fn a2_special(&mut self) -> R<()> {
        let d = match self.lid {
            41 | 42 => 388,
            43 => 390,
            44 => 412,
            45 => 389,
            _ => return fatal(format!("Act II special area on level {}", self.lid)),
        };
        if !self.place_random(d, -1, 0, 0xF)? {
            return fatal(format!("Act II special area {d} does not fit (string 0xAA)"));
        }
        Ok(())
    }

    /// `OutA2Cliff`: one `Step & 7`, then the layout's five pieces, no fit test. [C] § I3
    fn a2_cliff(&mut self) -> R<()> {
        let k = (self.seed.step() & 7) as usize;
        self.hit("Act II cliff layout");
        for e in A2_CLIFF[k] {
            self.place(e[2], e[3], e[0], e[1], false)?;
        }
        Ok(())
    }

    /// `OutdoorAct2`. [C] § I1 (level 134 [I]).
    fn act2(&mut self) -> R<()> {
        self.seam_mark()?;
        self.border_build(1)?;
        match self.lid {
            41 => {
                // OutA2TownTransition (I6): the first adjacency node to Lut Gholein.
                if let Some(side) = self.adj.iter().find(|n| n.nbr == 40).map(|n| n.side) {
                    if side == 3 {
                        self.place(0, self.ch - 1, 363, -1, false)?;
                    } else {
                        self.place(self.cw - 1, 0, 362, -1, false)?;
                    }
                }
                self.a2_subs()?;
                self.a2_special()?;
                self.shrines(5)?;
                self.place_list(&[395, 411, 401, 402, 399, 398, 403], false)?;
            }
            42 => {
                self.a2_cliff()?;
                self.a2_subs()?;
                self.a2_special()?;
                self.waypoint()?;
                self.shrines(5)?;
                self.place_list(&[395, 411, 400, 398], false)?;
                self.place_list(&[404, 405, 406, 407], true)?;
            }
            43 => {
                self.a2_cliff()?;
                self.a2_subs()?;
                self.a2_special()?;
                self.place_list(&[396, 397], false)?;
                self.waypoint()?;
                self.shrines(5)?;
                self.place_list(&[411, 399, 398, 403], false)?;
                self.place_list(&[395], true)?;
                self.place_list(&[395], true)?;
            }
            44 => {
                self.a2_cliff()?;
                self.a2_subs()?;
                self.a2_special()?;
                self.place_list(&[413, 408, 409, 410], false)?;
                self.waypoint()?;
                self.shrines(5)?;
                self.place_list(&[395, 400, 398, 404, 405], false)?;
                self.place_list(&[411], true)?;
                self.place_list(&[411], true)?;
            }
            45 => self.a2_special()?,
            46 => {
                for e in A2_KING_TOMB {
                    self.place(e[2], e[3], e[0], e[1], false)?;
                }
                self.place(4, 4, 394, -1, false)?;
                self.a2_subs()?;
                self.shrines(5)?;
                self.place_list(&[401, 402, 406, 407, 403], false)?;
                self.place_list(&[392, 393], true)?;
            }
            134 => {
                // [I]: no stock case; fills before shrines.
                self.hit("level 134 (unresolved, no stock case)");
                self.place(4, 4, 394, -1, false)?;
                self.a2_subs()?;
                self.place_list(&[401, 402, 406, 407, 403], false)?;
                self.place_list(&[392, 393], true)?;
                self.shrines(5)?;
            }
            _ => {}
        }
        Ok(())
    }

    // ---- § J: Act III

    /// `OutFillRandom(lo, hi, max)`: the full-grid shuffle, then one `Range` per cell visited. [C] § J5
    fn fill(&mut self, lo: i32, hi: i32, maxn: i32) -> R<()> {
        let mut n = 0;
        for (x, y) in self.shuffle(self.cw, self.ch) {
            let d = lo + self.seed.range(hi - lo + 1) as i32;
            if self.fits(x, y, d, 0, 0)? {
                self.place(x, y, d, -1, false)?;
                n += 1;
                if maxn > 0 && n >= maxn {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// `OutdoorAct3`: seam mark, jungle cells, Kurast level, Travincal. [C] § J4-J6
    fn act3(&mut self) -> R<()> {
        self.seam_mark()?;
        let (lid, cw, ch) = (self.lid, self.cw, self.ch);
        if (76..=78).contains(&lid) {
            let (defs, clr) = self.act.jungle.get(&lid).cloned().ok_or_else(|| GenError::Data(format!("jungle {lid}: no layout")))?;
            let l76 = self.t.level(76)?;
            let (nx, ny) = (l76.sx[self.act.diff] / 32, l76.sy[self.act.diff] / 32);
            let r = self.seed.range(if clr == 3 { 6 } else { 2 }) as usize;
            let (mut e, mut kk) = (0usize, 0usize);
            for j in 0..ny {
                if lid == 76 && j == ny - 1 {
                    let f = if defs[(ny * nx - 1) as usize] == 0 { 1 } else { 0 };
                    self.place(0, j * 4, 573, f, false)?;
                    e += 2;
                } else if lid == 78 && j == 0 {
                    let f = if defs[1] == 0 { 1 } else { 0 };
                    self.place(0, 0, 574, f, false)?;
                    e += 2;
                } else {
                    for i in 0..nx {
                        let mut d = *defs.get(e).ok_or_else(|| GenError::Data(format!("jungle {lid}: Def {e} missing")))?;
                        e += 1;
                        let mut idx = -1;
                        if d > 574 {
                            if kk > 2 {
                                return fatal("jungle cells: more than 3 clearings (0x47)");
                            }
                            d += 10 * (lid - 76);
                            idx = JUNGLE_PERM[r][kk];
                            kk += 1;
                        }
                        if d != 0 {
                            self.place(i * 4, j * 4, d, idx, false)?;
                        }
                    }
                }
            }
        }
        if (79..=81).contains(&lid) {
            // J5a: the Kurast rings, every piece file -1.
            let (s, n, e, w, ne, nw, se, sw) = match lid {
                79 => (606, 605, 607, 608, 609, 610, 611, 612),
                80 => (620, 619, 621, 622, 623, 624, 625, 626),
                _ => (637, 636, 638, 639, 640, 641, 642, 643),
            };
            let mid = tdiv(cw - 1, 2);
            let bit = self.act.act3_bit.ok_or_else(|| GenError::Data("Act III gate bit missing (act not created as Act III)".into()))? != 0;
            if lid == 79 {
                let gate = if bit { 1 } else { cw - 2 };
                for x in 1..cw - 1 {
                    self.place(x, 0, n + 8 * (x == gate) as i32, -1, false)?;
                }
                let mut x = 1;
                while x < cw - 1 {
                    self.place(x, ch - 1, s + 8 * (x == mid) as i32, -1, false)?;
                    x += 1 + (x == mid) as i32;
                }
            } else if lid == 80 {
                let (sg, ng) = if bit { (1, cw - 2) } else { (cw - 2, 1) };
                for x in 1..cw - 1 {
                    self.place(x, 0, n + 8 * (x == ng) as i32, -1, false)?;
                    self.place(x, ch - 1, s + 8 * (x == sg) as i32, -1, false)?;
                }
            } else {
                let sg = if bit { cw - 2 } else { 1 };
                let mut x = 1;
                while x < cw - 1 {
                    self.place(x, 0, n + 8 * (x == mid) as i32, -1, false)?;
                    x += 1 + (x == mid) as i32;
                }
                for x in 1..cw - 1 {
                    self.place(x, ch - 1, s + 8 * (x == sg) as i32, -1, false)?;
                }
            }
            for y in 1..ch - 1 {
                self.place(cw - 1, y, e, -1, false)?;
                self.place(0, y, w, -1, false)?;
            }
            self.place(0, 0, nw, -1, false)?;
            self.place(cw - 1, 0, ne, -1, false)?;
            self.place(0, ch - 1, sw, -1, false)?;
            self.place(cw - 1, ch - 1, se, -1, false)?;
            self.hit("Act III Kurast ring");
            // J5: PlaceRandom(631, 0)'s pad and sides are an open question; the reference
            // model's (0, 0xF) are used. [I]
            match lid {
                79 => {
                    self.place_random(631, 0, 0, 0xF)?;
                    self.fill(618, 618, 4)?;
                    self.fill(616, 617, 0)?;
                    self.fill(615, 615, 0)?;
                }
                80 => {
                    self.place(3, 3, 629, 0, false)?;
                    self.place(cw - 4, 3, 629, 1, false)?;
                    self.place_random(630, 0, 0, 0xF)?;
                    self.place_random(630, 1, 0, 0xF)?;
                    self.place_random(631, 0, 0, 0xF)?;
                    self.fill(635, 635, 4)?;
                    self.fill(633, 634, 0)?;
                    self.fill(632, 632, 0)?;
                }
                _ => {
                    self.place(3, ch - 4, 646, 0, false)?;
                    self.place(cw - 4, ch - 4, 646, 1, false)?;
                    self.place_random(647, 0, 0, 0xF)?;
                    self.place_random(647, 1, 0, 0xF)?;
                    self.place_random(631, 0, 0, 0xF)?;
                    self.fill(651, 651, 4)?;
                    self.fill(649, 650, 0)?;
                    self.fill(648, 648, 0)?;
                }
            }
        } else if lid == 82 {
            self.place(0, 0, 652, 0, false)?;
        } else if lid == 83 {
            for (x, y, d) in [(0, 0, 653), (2, 0, 654), (6, 0, 655), (0, 4, 656), (2, 4, 657), (6, 4, 658)] {
                self.place(x, y, d, -1, false)?;
            }
        }
        Ok(())
    }

    // ---- § K: Act IV

    /// `OutdoorAct4`. [C] § K1-K2
    fn act4(&mut self) -> R<()> {
        self.seam_mark()?;
        if self.lid == 108 {
            for (i, &d) in A4_DIABLO.iter().enumerate() {
                let i = i as i32;
                self.place((i % 5) * 3, (i / 5) * 3, d, -1, false)?;
            }
            return Ok(());
        }
        self.border_build(3)?;
        if (104..=106).contains(&self.lid) {
            if self.flags & 0x40_0000 != 0 {
                self.place(0, 1, 798, -1, false)?;
            }
            if self.flags & 0x80_0000 != 0 {
                self.place(0, 4, 798, -1, false)?;
            }
            for t in [1, 2, 3] {
                self.border_sub(t, 799)?;
            }
            if self.lid == 106 {
                self.rand(811)?;
            }
            let (a, p) = match self.lid {
                104 => (812, 828),
                105 => (817, 832),
                _ => (823, 832),
            };
            for (d, k) in [(a, 1), (a + 1, 2), (a + 2, 2), (a + 3, 2)] {
                for _ in 0..k {
                    self.rand(d)?;
                }
            }
            if self.lid == 105 {
                self.rand(822)?;
            }
            for _ in 0..4 {
                self.rand(a + 4)?;
            }
            for (d, k) in [(p, 1), (p + 1, 2), (p + 2, 2), (p + 3, 4)] {
                for _ in 0..k {
                    self.rand(d)?;
                }
            }
        }
        Ok(())
    }

    // ---- § L: Act V

    /// `BarricadeSubDefMap(main, sub)`. [C] § L5
    fn a5_map(&self, main: u32, sub: u32) -> R<i32> {
        let (main, sub) = (main as i32, sub as i32);
        if main == 48 || main == 49 {
            for e in A5_SUB_MAP {
                if main == e[0] && (e[1]..=e[2]).contains(&sub) {
                    let base = if self.lid == 117 { e[4] } else { e[3] };
                    return Ok(base - e[1] + sub);
                }
            }
        }
        fatal(format!("BarricadeSubDefMap main {main} sub {sub}"))
    }

    /// `BarricadeSubMatch`. [C] § L5; whether it also refuses a seam opening is open [I]: the
    /// reference model's 0x400 test is used.
    fn a5_match(&self, x: i32, y: i32, d: i32, w: u32) -> R<bool> {
        let m = self.a5_map((w >> 20) & 0x3F, (w >> 8) & 0xFF)?;
        if m == -5 {
            return Ok(true);
        }
        Ok(m == d && self.cell_at(x, y) & 0x400 == 0)
    }

    /// The Def at an anchor cell of a preset footprint, else 0. [C]
    fn def_placed(&self, x: i32, y: i32) -> i32 {
        if self.cell_at(x, y) & 0x200 != 0 {
            self.def_at(x, y)
        } else {
            0
        }
    }

    /// `OutdoorAct5`. [C] § L1-L7
    fn act5(&mut self) -> R<()> {
        let (cw, ch, lid) = (self.cw, self.ch, self.lid);
        if lid == 110 {
            // SiegeStrips: 865 + k from the east end, index 0, no draw.
            let sw = self.prest_cells(865)?.0;
            if sw <= 0 {
                return fatal("Siege strip width 0");
            }
            let (mut x, mut k) = (cw - sw, 0);
            while x >= 0 {
                self.place(x, 0, 865 + k, 0, false)?;
                k += 1;
                x -= sw;
                if k > 14 {
                    return Ok(());
                }
            }
            return fatal("Siege strips do not fit");
        }
        self.seam_mark()?;
        let fam = 4 + (lid == 117) as usize;
        // L2 BarricadeBorderRing.
        for v in self.ring_list() {
            let vv = self.ring[v];
            let n = self.ring[vv.next];
            let nn = self.ring[n.next];
            let (dx, dy) = (sgn(n.x - vv.x), sgn(n.y - vv.y));
            let (dx2, dy2) = (sgn(nn.x - n.x), sgn(nn.y - n.y));
            let (ax, ay) = (dx.abs(), dy.abs());
            let (tx, ty) = (n.x & !1, n.y & !1);
            let (mut x, mut y) = (vv.x & !1, vv.y & !1);
            let di = match (dx, dy) {
                (-1, 0) => 0,
                (0, -1) => 1,
                (1, 0) => 2,
                (0, 1) => 3,
                _ => return unresolved("zero-length ring segment (g_BorderDirIdx centre)"),
            };
            let side = BDEFS[1 + di][fam];
            if vv.flags & 2 == 0 {
                let mut guard = 0;
                while (x, y) != (tx, ty) {
                    guard += 1;
                    if guard > 10_000 {
                        return unresolved("Barricade ring walk does not reach the next vertex");
                    }
                    y += 2 * dy;
                    x += 2 * dx;
                    self.place(x, y, side, -1, false)?;
                    let i = self.ix(x, y)?;
                    self.cell[i] |= 1;
                }
            }
            if vv.flags & 1 != 0 {
                let gx = (vv.x.max(n.x) - 4 * ax) & !1;
                let gy = (vv.y.max(n.y) - 4 * ay) & !1;
                let i = self.ix(gx, gy)?;
                self.cell[i] |= 0x400;
                let i = self.ix(gx + 2 * ax, gy + 2 * ay)?;
                self.cell[i] |= 0x400;
                self.hit("Act V seam gate marks");
            }
            let inc = e2(2 * dx) + 2 * dy;
            let out = e2(2 * dx2) + 2 * dy2;
            if !(-4..=4).contains(&inc) || !(-4..=4).contains(&out) {
                return unresolved("corner code outside -4..4");
            }
            let k = CORNER[(out + 4) as usize][(inc + 4) as usize];
            if k != -1 {
                let cd = BDEFS[k as usize][fam];
                if cd != 0 {
                    self.place(tx, ty, cd, -1, false)?;
                    let i = self.ix(tx, ty)?;
                    self.cell[i] |= 1;
                }
            }
        }
        if lid == 111 {
            for y in [ch - 4, ch - 3] {
                let i = self.ix(cw - 2, y)?;
                self.cell[i] |= 0x400;
            }
        }
        // L3 BarricadeRavine.
        let snow = if lid == 117 { 76 } else { 0 };
        let (mut x, mut y) = (cw - 2, 0);
        let mut guard = 0;
        while x != 0 || y != ch - 2 {
            guard += 1;
            if guard > 10_000 {
                return unresolved("Barricade ravine walk does not end");
            }
            let k = self.def_at(x, y) - (881 + snow);
            if !(0..12).contains(&k) {
                return fatal(format!("ravine walk on Def {}", self.def_at(x, y)));
            }
            self.place(x, y, 893 + snow + k, -1, false)?;
            x += 2 * A5_RAVINE_STEP[k as usize].0;
            y += 2 * A5_RAVINE_STEP[k as usize].1;
        }
        self.place(cw - 2, 0, 906 + snow, -1, false)?;
        self.place(0, ch - 2, 905 + snow, -1, false)?;
        // L4 BarricadeGates: the first 0x400 cell of each edge. Which row or column and the
        // scan direction are open questions [I]: the reference model's (row 0, row ch - 2,
        // column 0, column cw - 2, ascending) are used.
        self.hit("Act V gate scan order (unresolved L4)");
        if let Some(x) = (0..cw).find(|&x| self.cell_at(x, 0) & 0x400 != 0) {
            self.place(x, 0, 909, -1, false)?;
        }
        if let Some(x) = (0..cw).find(|&x| self.cell_at(x, ch - 2) & 0x400 != 0) {
            self.place(x, ch - 2, 908, -1, false)?;
        }
        if let Some(y) = (0..ch).find(|&y| self.cell_at(0, y) & 0x400 != 0) {
            self.place(0, y, 910, -1, false)?;
        }
        if let Some(y) = (0..ch).find(|&y| self.cell_at(cw - 2, y) & 0x400 != 0) {
            self.place(cw - 2, y, 907, -1, false)?;
        }
        // L4 BarricadeCaveEntries: no fit test, no draw.
        for e in A5_CAVES {
            if e[0] == lid {
                if self.rect[3] < self.rect[2] {
                    self.place(if e[2] != 0 { cw - 2 } else { 0 }, 2, e[4], e[1], false)?;
                } else {
                    self.place(2, if e[2] != 0 { ch - 2 } else { 0 }, e[3], e[1], false)?;
                }
            }
        }
        if lid == 111 {
            // BarricadeToSiege.
            let y = ch - self.prest_cells(880)?.1;
            self.place(cw - 2, y, 880, -1, false)?;
            self.place(cw - 2, y - 2, 896, -1, false)?;
        }
        // L5 BarricadeLvlSub: Type 12, base 0, the Act V callbacks.
        self.sub_a5 = true;
        let r = self.border_sub(12, 0);
        self.sub_a5 = false;
        r?;
        if lid == 111 {
            // L6 BarricadePrisons. The fallback scan's order is open [I]: the reference model's.
            let mut n = 0;
            for _ in 0..90 {
                if n > 2 {
                    break;
                }
                let x = 2 * self.seed.range(tdiv(cw, 2)) as i32;
                let y = 2 * self.seed.range(tdiv(ch, 2)) as i32;
                let d = self.def_placed(x, y);
                if (915..=922).contains(&d) {
                    self.place(x, y, d + 16, -1, false)?;
                    n += 1;
                }
            }
            let ox = self.seed.range(tdiv(cw, 2)) as i32;
            let oy = self.seed.range(tdiv(ch, 2)) as i32;
            'scan: for r in 0..ch {
                for c in 0..cw {
                    if n > 2 {
                        break 'scan;
                    }
                    let y = tmod(r + 2 * oy, ch);
                    let x = tmod(c + 2 * ox, cw);
                    let d = self.def_placed(x, y);
                    if (915..=922).contains(&d) {
                        self.place(x, y, d + 16, -1, false)?;
                        n += 1;
                        self.hit("Act V prison by the scan (unresolved L6 order)");
                    }
                }
            }
            if n < 3 {
                return fatal("fewer than 3 prisons");
            }
        }
        // L7 BarricadeTablePlace.
        for (lv, tall, wide, file, count, required) in A5_PLACE {
            if lv != lid {
                continue;
            }
            let d = if self.rect[2] < self.rect[3] { tall } else { wide };
            let mut res = false;
            for _ in 0..count {
                res = self.place_random(d, file, 0, 0xF)?;
            }
            if (count <= 0 || !res) && required {
                return fatal(format!("required Act V table row {d} failed (0x219)"));
            }
        }
        Ok(())
    }

    /// What `OutdoorRoomsCreate` makes, rows outer. [C] README step 8
    pub fn items(&self) -> Vec<Item> {
        let mut out = Vec::new();
        for cy in 0..self.ch {
            for cx in 0..self.cw {
                let i = (cy * self.cw + cx) as usize;
                let c = self.cell[i];
                if c & 0x200 != 0 {
                    if self.defg[i] != 0 {
                        out.push(Item::Preset { cell: [cx, cy], def: self.defg[i], file: (c >> 16) & 0xF, flags: self.g0[i] });
                    }
                } else if c & 0x100 == 0 {
                    out.push(Item::OutRoom { cell: [cx, cy], flags: self.g0[i] | 0x80000 });
                }
            }
        }
        out
    }
}

// ------------------------------------------------------------------------------------ room creation (README steps 4, 5, 8)

/// One DRLG room made by `OutdoorRoomsCreate`, in creation order.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomOut {
    /// Level-local cell (8x8 tiles).
    pub cell: [i32; 2],
    /// `R +0x04`: the room's init seed (`Init(L.seed.low)` stepped once; high is 666 at Init).
    pub init_seed: u32,
    /// Index into [`LevelLayout::pieces`], or None for an out room.
    pub piece: Option<usize>,
    /// Out room: the `LvlSubRoll` pass mask (bit i = i-th record of the level's SubType).
    pub sub_pass: u32,
    /// Out room: the room seed after `LvlSubRoll` `(low, high)`.
    pub post_seed: [u32; 2],
    /// Out room: grid0 | 0x80000; preset room: the instance's grid0.
    pub flags: u32,
    /// `R +0x50`: preset rooms LvlPrest.Dt1Mask; out rooms the level type's mask OR the picked records'.
    pub dt1_mask: u32,
    /// Out room: its grids after the room prepare (room-tiles step 5).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grids: Option<OutRoomGrids>,
    /// The room rect in act tiles when it is not the 8x8 cell (maze rooms: single-room
    /// instances and the partial rooms of an instance at any tile offset).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rect: Option<Rect>,
}

/// One embedded preset instance.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PieceOut {
    pub def: i32,
    pub name: String,
    /// 0-based file index (DS1 = `File(file + 1)`).
    pub file: u32,
    pub ds1: String,
    pub cell: [i32; 2],
    pub size_tiles: [i32; 2],
    /// grid0 of the anchor cell (`PresetRoomsCreate` flags).
    pub flags: u32,
    /// Level draws of the map-scan drop rolls (Scan or Pops non-zero).
    pub drop_draws: u32,
    /// Init seed of each 8x8 room, rows outer.
    pub room_seeds: Vec<u32>,
    /// A preset level's instance size (the level rect when SizeX/SizeY are 0); None for an
    /// outdoor embedded preset (its record size).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_size: Option<[i32; 2]>,
    /// Level-local tile origin when it is not `cell * 8` (maze instances).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<[i32; 2]>,
    /// One DRLG room over the whole instance (maze instances of at most 12 x 12 tiles).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub single_room: bool,
}

/// The full result for one level.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelLayout {
    pub map_seed: u32,
    pub difficulty: usize,
    /// Act index (0 = Act I) of the act the level was generated in.
    pub act: u8,
    pub level: i32,
    /// Levels.txt `LevelType`.
    pub level_type: i32,
    pub name: String,
    /// Level rect in act tiles `(x, y, w, h)`.
    pub rect: Rect,
    pub cells: [i32; 2],
    pub vis: [i32; 8],
    pub adj: Vec<AdjNode>,
    pub flags_in: u32,
    pub flags_out: u32,
    pub seed_in: Rng,
    pub seed_window_out: Rng,
    pub window_draws: u64,
    pub seed_rooms_out: Rng,
    pub room_draws: u64,
    pub pieces: Vec<PieceOut>,
    pub rooms: Vec<RoomOut>,
    /// Road polylines, level-local tiles.
    pub roads: Vec<Vec<[i32; 2]>>,
    /// Final window grids (row-major `cw x ch`), for overviews and checks; empty for a preset
    /// level (no outdoor window).
    pub grid_cell: Vec<u32>,
    pub grid_def: Vec<i32>,
    pub grid0: Vec<u32>,
    pub hits: BTreeMap<String, u32>,
    /// LvlSub `File` per record index (for the substitution sources).
    #[serde(skip)]
    pub sub_files: Vec<String>,
}

/// A preset DS1 reduced to what an overview or the drop rolls need.
#[derive(Clone, Debug)]
pub struct PresetDs1 {
    pub version: u32,
    pub act: u32,
    /// DS1 cell grid (`size + 1` each way).
    pub width: i32,
    pub height: i32,
    pub floor0: Vec<u32>,
    pub wall0: Vec<u32>,
    pub orient0: Vec<u32>,
    /// `(type, id, x, y)` in file order, subtile coordinates.
    pub objects: Vec<(u32, u32, u32, u32)>,
    /// Every wall layer as (wall, orientation) cell grids, in file order.
    pub walls: Vec<(Vec<u32>, Vec<u32>)>,
}

pub fn load_preset_ds1(src: &mut dyn AssetSource, file: &str) -> R<PresetDs1> {
    let path = format!("data/global/tiles/{}", file.replace('\\', "/"));
    let b = read(src, &path)?;
    let d = Ds1::parse(&b).map_err(|e| GenError::Data(format!("{path}: {e}")))?;
    let act = if d.version >= 8 { u32_at(&b, 12).unwrap_or(0) } else { 0 };
    let layer = |k: LayerKind, i: usize| d.layer(k, i).map(|l| l.values.clone()).unwrap_or_default();
    Ok(PresetDs1 {
        version: d.version,
        act,
        width: d.width,
        height: d.height,
        floor0: layer(LayerKind::Floor, 0),
        wall0: layer(LayerKind::Wall, 0),
        orient0: layer(LayerKind::Wall, 1),
        objects: d.objects.iter().map(|o| (o.kind, o.id, o.x, o.y)).collect(),
        walls: (0..).map_while(|i| d.layer(LayerKind::Wall, 2 * i).map(|w| (w.values.clone(), layer(LayerKind::Wall, 2 * i + 1)))).collect(),
    })
}

/// Number of level draws `DRLG_PresetUnitDropRolls` makes for a DS1 (preset.md steps 1, 3):
/// one per drawing unit; which units are kept does not change the count. [C]
pub fn drop_roll_draws(t: &Tables, d: &PresetDs1) -> R<u32> {
    let act = d.act.min(4) as i32;
    let mut n = 0;
    for &(typ, id, _, _) in &d.objects {
        match typ {
            1 => {
                if d.version < 5 {
                    continue; // [I] no stock case
                }
                let Some(name) = t.monpreset[act as usize].get(id as usize) else {
                    continue; // MapId -1: skipped. [I] no stock case
                };
                if matches!(name.as_str(), "act2vendor1" | "act2vendor2" | "lightningspire" | "firetower") {
                    n += 1;
                } else if let Some(&row) = t.monplace.get(name) {
                    if (33..=35).contains(&row) {
                        n += 1;
                    }
                }
            }
            2 => {
                if matches!(preset_object_id(t, d, id), Some(196 | 261 | 581)) {
                    n += 1;
                }
            }
            _ => {}
        }
    }
    Ok(n)
}

/// Classic DS1 type-2 resolution. The native Summit plan also has four high ObjPreset indices.
pub fn preset_object_id(t: &Tables, d: &PresetDs1, id: u32) -> Option<i32> {
    if d.version >= 6 && id < 150 {
        t.objpreset.get(&(d.act.min(4) as i32 + 1, id as i32)).copied()
    } else if d.version >= 6 {
        Some(id as i32 - 150)
    } else {
        Some(id as i32)
    }
}

/// A DS1 unit belongs to the room of its preset map that holds its sub-tile; `size` is the piece's
/// size in tiles (the DS1 cell grid less one each way; the LvlPrest size is 0 for a town row).
///
/// SOURCE (redivivus `D2Common/Drlg/Preset.cpp` `DRLGPRESET_AddAndSetPresetUnits` and `DrlgRoom.cpp`
/// `AreXYInsideCoordinates`, legacy code reconstruction of 1.14d): each room of a preset map takes the map's units
/// with `room <= unit < room + size` on both axes (sub-tiles), and only a room's units are spawned. The rooms cover
/// the map's `SizeX` x `SizeY` tiles, so a unit on the far edge (`x == SizeX * 5` or `y == SizeY * 5`; the DS1 cell
/// grid is one cell larger each way) is in no room. MEASURED by a server probe (seed 1204293135): a torch
/// on the far edge of a Blood Moor piece, on the Cold Plains border, is not in the server's collision. D2R parity
/// is a HYPOTHESIS. `D2R_PRESET_ROOM_BOUNDS=0` keeps such units.
pub fn preset_unit_in_rooms(size: [i32; 2], subtile: [u32; 2]) -> bool {
    i64::from(subtile[0]) < i64::from(size[0]) * 5 && i64::from(subtile[1]) < i64::from(size[1]) * 5
}

/// The switch of [`preset_unit_in_rooms`] (ON by default; `D2R_PRESET_ROOM_BOUNDS=0` turns it off).
pub fn preset_room_bounds_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PRESET_ROOM_BOUNDS").map_or(true, |v| v.trim() != "0"))
}

/// The DS1 object layer of every preset piece of `plan` as [`crate::placement::PresetUnit`]s,
/// in piece order then DS1 order: the DS1 `File` of the piece's lvlprest row, each object's
/// subtile moved by the piece's tile origin, type 2 resolved through ObjPreset to its objects
/// record ([`preset_object_id`]) and type 1 to the act's MonPreset place.
pub fn plan_preset_units(src: &mut dyn AssetSource, t: &Tables, plan: &crate::placement::MapPlan) -> R<Vec<crate::placement::PresetUnit>> {
    let mut out = Vec::new();
    let mut cache: HashMap<String, PresetDs1> = HashMap::new();
    for (k, p) in plan.pieces.iter().enumerate() {
        let row = t.prest(p.def as i32)?;
        let Some(file) = row.file.get(p.file as usize).filter(|f| !f.is_empty() && f.as_str() != "0") else { continue };
        let key = file.replace(char::from(92), "/").to_ascii_lowercase();
        let key = key.strip_prefix("data/global/tiles/").unwrap_or(&key).to_owned();
        if !cache.contains_key(&key) {
            let d = load_preset_ds1(src, &key)?;
            cache.insert(key.clone(), d);
        }
        let d = &cache[&key];
        let o = p.tile_origin();
        for &(typ, id, x, y) in &d.objects {
            // A unit outside the piece's rooms is never spawned
            if preset_room_bounds_on() && !preset_unit_in_rooms([d.width - 1, d.height - 1], [x, y]) {
                if std::env::var_os("D2R_PRESET_ROOM_BOUNDS_LOG").is_some() {
                    eprintln!("preset units: piece {k} ({}) drops type {typ} id {id} at DS1 sub-tile [{x}, {y}], outside its {}x{} tiles", row.name, d.width - 1, d.height - 1);
                }
                continue;
            }
            let sub = [o[0] * 5 + x as i32, o[1] * 5 + y as i32];
            let (rec, name, class) = match typ {
                2 => {
                    // In the installed Colossal Summit DS1 these are Act V ObjPreset indices.
                    // Keep the classic direct-record rule everywhere else.
                    let record = if plan.level == 137 && d.act == 4 && d.version >= 6 && (150..=153).contains(&id) {
                        t.objpreset.get(&(5, id as i32)).copied()
                    } else {
                        preset_object_id(t, d, id)
                    };
                    let row = record.and_then(|r| t.obj_name.get(r as usize));
                    (record, row.map(|n| n.0.clone()), row.map(|n| n.1.clone()))
                }
                1 => (None, t.monpreset.get(plan.act as usize).and_then(|m| m.get(id as usize)).cloned(), None),
                _ => (None, None, None),
            };
            out.push(crate::placement::PresetUnit {
                piece: k as u32,
                unit_type: typ as i32,
                id: id as i32,
                ds1_subtile: [x as i32, y as i32],
                subtile: sub,
                hd: [sub[0] * 2, sub[1] * 2],
                objects_record: rec,
                name,
                class,
            });
        }
    }
    Ok(out)
}

/// The level points of a plan's preset pieces (`DRLG_PresetMapScan`, warps.md § D1 [C]): for
/// each piece whose LvlPrest record has `Scan` set, every wall cell of orientation 10 or 11 with
/// style 30..33 ([`super::warps::scan_ds1`]), at the piece's tile origin.
pub fn plan_level_points(src: &mut dyn AssetSource, t: &Tables, plan: &crate::placement::MapPlan) -> R<Vec<crate::placement::PlanLevelPoint>> {
    let mut out = Vec::new();
    let mut cache: HashMap<String, PresetDs1> = HashMap::new();
    for (k, p) in plan.pieces.iter().enumerate() {
        let row = t.prest(p.def as i32)?;
        if row.scan == 0 {
            continue;
        }
        let Some(file) = row.file.get(p.file as usize).filter(|f| !f.is_empty() && f.as_str() != "0") else { continue };
        let key = file.replace(char::from(92), "/").to_ascii_lowercase();
        let key = key.strip_prefix("data/global/tiles/").unwrap_or(&key).to_owned();
        if !cache.contains_key(&key) {
            let d = load_preset_ds1(src, &key)?;
            cache.insert(key.clone(), d);
        }
        let d = &cache[&key];
        let o = p.tile_origin();
        let cols = d.width.max(0) as usize;
        for (walls, orients) in &d.walls {
            for y in 0..d.height - 1 {
                for x in 0..d.width - 1 {
                    let i = y as usize * cols + x as usize;
                    let (Some(&c), Some(&or)) = (walls.get(i), orients.get(i)) else { continue };
                    let m = (c >> 20) & 0x3F;
                    if (or & 0xFF != 10 && or & 0xFF != 11) || !(30..34).contains(&m) {
                        continue;
                    }
                    let sub = (c >> 8) & 0xFF;
                    let kind = match m {
                        30 => sub as i32,
                        31 => sub as i32 + 5,
                        32 => 10,
                        _ => 11,
                    };
                    let tile = [o[0] + x, o[1] + y];
                    out.push(crate::placement::PlanLevelPoint {
                        piece: k as u32,
                        kind,
                        main: m,
                        sub,
                        ds1_tile: [x, y],
                        tile,
                        hd: [tile[0] * 10 + 5, tile[1] * 10 + 5],
                    });
                }
            }
        }
    }
    Ok(out)
}

/// `DRLG_RoomCreate`'s seed: `Step(L.seed); R = Init(L.seed.low); Step(R)`. [C]
pub(crate) fn room_create(seed: &mut Rng) -> Rng {
    seed.step();
    let mut r = Rng::init(seed.low);
    r.step();
    r
}

/// Window + `OutdoorRoomsCreate` for one Act I outdoor level.
pub fn generate_level(src: &mut dyn AssetSource, act: &Act, lid: i32) -> R<LevelLayout> {
    let t = act.t;
    let mut o = Outdoor::new(act, lid)?;
    let seed_in = o.seed.clone();
    o.run()?;
    let seed_window_out = o.seed.clone();
    let window_draws = o.seed.draws;
    let row = t.level(lid)?;
    let mut seed = o.seed.clone();
    seed.draws = 0;
    let mut pieces = Vec::new();
    let mut rooms = Vec::new();
    let mut ds1_cache: HashMap<String, u32> = HashMap::new();
    let mut dt1 = Dt1Cache::default();
    for item in o.items() {
        match item {
            Item::Preset { cell, def, file, flags } => {
                let p = t.prest(def)?;
                // PresetInstanceCreate: Range(L.seed, Files), overwritten by the cell's index. [C]
                seed.range(p.files);
                let ds1 = p.file.get(file as usize).cloned().unwrap_or_default();
                let mut drop_draws = 0;
                if p.scan != 0 || p.pops != 0 {
                    if ds1.is_empty() || ds1 == "0" {
                        return Err(GenError::Data(format!("Def {def} file {file}: no DS1 for the map scan")));
                    }
                    drop_draws = match ds1_cache.get(&ds1) {
                        Some(&n) => n,
                        None => {
                            let d = load_preset_ds1(src, &ds1)?;
                            let n = drop_roll_draws(t, &d)?;
                            ds1_cache.insert(ds1.clone(), n);
                            n
                        }
                    };
                    for _ in 0..drop_draws {
                        seed.step();
                    }
                }
                // ps.w, ps.h: SizeX/SizeY when both non-zero, else the rect (0 x 0 here). [C]
                let (w, h) = if p.sx != 0 && p.sy != 0 { (p.sx, p.sy) } else { (0, 0) };
                let k = pieces.len();
                let mut room_seeds = Vec::new();
                for y0 in (0..h).step_by(8) {
                    for x0 in (0..w).step_by(8) {
                        let r = room_create(&mut seed);
                        room_seeds.push(r.low);
                        rooms.push(RoomOut {
                            cell: [cell[0] + x0 / 8, cell[1] + y0 / 8],
                            init_seed: r.low,
                            piece: Some(k),
                            sub_pass: 0,
                            post_seed: [r.low, r.high],
                            flags,
                            dt1_mask: p.dt1_mask,
                            grids: None,
                            rect: None,
                        });
                    }
                }
                pieces.push(PieceOut {
                    def,
                    name: p.name.clone(),
                    file,
                    ds1,
                    cell,
                    size_tiles: [p.sx, p.sy],
                    instance_size: None,
                    flags,
                    drop_draws,
                    room_seeds,
                    origin: None,
                    single_room: false,
                });
            }
            Item::OutRoom { cell, flags } => {
                let mut r = room_create(&mut seed);
                let init = r.low;
                // LvlSubRoll on the new room's seed. [C]; one -1 only: [I] (same return).
                let mut pass = 0u32;
                let mut mask = out_room_dt1_mask(row.ltype);
                if row.sub_type != -1 && row.sub_theme != -1 {
                    if let Some(first) = t.lvlsub.iter().position(|s| s.typ == row.sub_type) {
                        let th = row.sub_theme as usize;
                        if th >= 5 {
                            return unresolved("SubTheme above 4 (theme index not bounds-checked)");
                        }
                        let mut i = 0;
                        while first + i < t.lvlsub.len() && t.lvlsub[first + i].typ == row.sub_type {
                            r.step();
                            let v = r.low % 100;
                            if (v as i32) < t.lvlsub[first + i].prob[th] {
                                pass |= 1 << i;
                                mask |= t.lvlsub[first + i].dt1_mask;
                            }
                            i += 1;
                        }
                    }
                }
                let mut ro = RoomOut { cell, init_seed: init, piece: None, sub_pass: pass, post_seed: [r.low, r.high], flags, dt1_mask: mask, grids: None, rect: None };
                let tile = [o.rect[0] + 8 * cell[0], o.rect[1] + 8 * cell[1]];
                ro.grids = Some(out_room_prepare(t, &mut *src, &mut dt1, row, &ro, tile, &o.polys)?);
                rooms.push(ro);
            }
        }
    }
    let (lx, ly) = (o.rect[0], o.rect[1]);
    Ok(LevelLayout {
        map_seed: act.map_seed,
        difficulty: act.diff,
        act: act.index,
        level: lid,
        level_type: row.ltype,
        name: row.name.clone(),
        rect: o.rect,
        cells: [o.cw, o.ch],
        vis: act.vis(lid),
        adj: o.adj.clone(),
        flags_in: o.flags_in,
        flags_out: o.flags,
        seed_in,
        seed_window_out,
        window_draws,
        room_draws: seed.draws,
        seed_rooms_out: seed,
        pieces,
        rooms,
        roads: o.polys.iter().map(|p| p.iter().map(|q| [q[0] - lx, q[1] - ly]).collect()).collect(),
        grid_cell: o.cell.clone(),
        grid_def: o.defg.clone(),
        grid0: o.g0.clone(),
        hits: o.hits.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        sub_files: t.lvlsub.iter().map(|s| s.file.clone()).collect(),
    })
}

// ------------------------------------------------------------------------------------ preset levels (README steps 3-6, warps.md § C4)

/// A level's rect in act tiles: the link builder's when it placed the level, else
/// `LevelSetPosition` (warps.md § C4): `(OffsetX + bx, OffsetY + by, SizeX[diff], SizeY[diff])`
/// with `(bx, by)` the position of the `Depend` level (0 when none). [C]
pub fn level_rect(act: &Act, lid: i32) -> R<Rect> {
    let mut lv = lid;
    let mut chain = Vec::new();
    // Walk the Depend chain to a placed level or one without Depend.
    let (mut bx, mut by) = loop {
        if let Some(r) = act.rect.get(&lv) {
            if lv == lid {
                return Ok(*r);
            }
            break (r[0], r[1]);
        }
        let row = act.t.level(lv)?;
        chain.push(lv);
        if chain.len() > 16 {
            return Err(GenError::Data(format!("level {lid}: Depend chain too long")));
        }
        if row.dep == 0 {
            break (0, 0);
        }
        lv = row.dep;
    };
    let mut rect = [0; 4];
    for &l in chain.iter().rev() {
        let row = act.t.level(l)?;
        rect = [row.ox + bx, row.oy + by, row.sx[act.diff], row.sy[act.diff]];
        bx = rect[0];
        by = rect[1];
    }
    Ok(rect)
}

/// A preset level's `L.data.idx`: the create-time `RangeB(Files)` on `Init(base + id)` (-1
/// when `Files` is 0), or the link builder's override (README step note 6, warps.md § C1: the
/// town orientation for level 1, Rocky Waste's side for level 40, the level-6 act-seed draw for
/// level 27). [C]
pub fn preset_level_index(act: &Act, lid: i32) -> R<i32> {
    let p = act.t.prest_by_level(lid)?;
    let create_idx = if p.files != 0 { act.level_seed(lid).range(p.files) as i32 } else { -1 };
    Ok(match lid {
        1 => act.town_idx,
        40 => act.lut_idx,
        27 => act.idx27.map_or(create_idx, |v| v as i32),
        _ => create_idx,
    })
}

/// `LevelInit` + `PresetLevelBuild` (README steps 2-6) of a DrlgType-2 level of any act:
/// one instance of `LvlPrestByLevel(L.id)` over the level rect, its file index (the act's
/// override for levels 1, 27 and 40, else the create-time `RangeB`, equal to the build draw),
/// the map-scan drop rolls when `Scan` or `Pops` is set, then the 8x8 rooms rows outer.
/// `flags` 0 (step 6). The map-scan room-flag grid (seam, warp-slot and waypoint bits,
/// warps.md § D1) is not part of the plan's `room_flags` (the PresetRoomsCreate argument). [C]
pub fn generate_preset_level(src: &mut dyn AssetSource, act: &Act, lid: i32) -> R<LevelLayout> {
    let t = act.t;
    let row = t.level(lid)?;
    if row.drlg != 2 {
        return Err(GenError::Data(format!("level {lid} ({}) has DrlgType {}, not a preset level", row.name, row.drlg)));
    }
    // The town callback act[+0x488] of levels 40, 103 and 109 drives the client automap and
    // makes no level draw (README step 6, step note 6; preset.md `AutoMap`). [C]
    let rect = level_rect(act, lid)?;
    let p = t.prest_by_level(lid)?;
    let data_idx = preset_level_index(act, lid)?;
    // Steps 2, 4, 6: Init(base + id) again; the instance draw Range(Files); the level index wins.
    let seed_in = act.level_seed(lid);
    let mut seed = seed_in.clone();
    let drawn = seed.range(p.files) as i32;
    let idx = if data_idx == -1 { drawn } else { data_idx };
    if idx < 0 {
        return Err(GenError::Data(format!("level {lid}: preset index {idx}")));
    }
    let ds1 = p.file.get(idx as usize).cloned().unwrap_or_default();
    let (w, h) = if p.sx != 0 && p.sy != 0 { (p.sx, p.sy) } else { (rect[2], rect[3]) };
    // Step 5a: the map scan's drop rolls on the level seed.
    let mut drop_draws = 0;
    if p.scan != 0 || p.pops != 0 {
        if ds1.is_empty() || ds1 == "0" {
            return Err(GenError::Data(format!("level {lid} Def {} file {idx}: no DS1 for the map scan", p.def)));
        }
        drop_draws = drop_roll_draws(t, &load_preset_ds1(src, &ds1)?)?;
        for _ in 0..drop_draws {
            seed.step();
        }
    }
    // Step 5b: rooms rows outer, columns inner; partial last row/column.
    let mut room_seeds = Vec::new();
    let mut rooms = Vec::new();
    for y0 in (0..h).step_by(8) {
        for x0 in (0..w).step_by(8) {
            let r = room_create(&mut seed);
            room_seeds.push(r.low);
            rooms.push(RoomOut {
                cell: [x0 / 8, y0 / 8],
                init_seed: r.low,
                piece: Some(0),
                sub_pass: 0,
                post_seed: [r.low, r.high],
                flags: 0,
                dt1_mask: p.dt1_mask,
                grids: None,
                rect: None,
            });
        }
    }
    let piece = PieceOut {
        def: p.def,
        name: p.name.clone(),
        file: idx as u32,
        ds1,
        cell: [0, 0],
        size_tiles: [p.sx, p.sy],
        flags: 0,
        drop_draws,
        room_seeds,
        instance_size: Some([w, h]),
        origin: None,
        single_room: false,
    };
    Ok(LevelLayout {
        map_seed: act.map_seed,
        difficulty: act.diff,
        act: act.index,
        level: lid,
        level_type: row.ltype,
        name: row.name.clone(),
        rect,
        cells: [(rect[2] + 7) / 8, (rect[3] + 7) / 8],
        vis: act.vis(lid),
        adj: act.adj.get(&lid).cloned().unwrap_or_default(),
        flags_in: 0,
        flags_out: 0,
        seed_window_out: seed_in.clone(),
        seed_in,
        window_draws: 0,
        room_draws: seed.draws,
        seed_rooms_out: seed,
        pieces: vec![piece],
        rooms,
        roads: Vec::new(),
        grid_cell: Vec::new(),
        grid_def: Vec::new(),
        grid0: Vec::new(),
        hits: BTreeMap::new(),
        sub_files: Vec::new(),
    })
}

// ------------------------------------------------------------------------------------ out-room grids (outdoor.md § M, room-tiles.md step 5)

/// `g_RoadCodes`, by the 3x3 neighbour mask. [C] outdoor.md § M2
const ROAD_CODES: [u8; 256] = {
    const R0: [u8; 16] = [0, 0, 16, 16, 0, 0, 16, 16, 14, 14, 6, 19, 14, 14, 6, 19];
    const R1: [u8; 16] = [15, 15, 5, 5, 15, 15, 21, 21, 8, 8, 10, 38, 8, 8, 40, 20];
    const R4: [u8; 16] = [13, 13, 7, 7, 13, 13, 13, 7, 4, 4, 11, 37, 4, 4, 11, 43];
    const R5: [u8; 16] = [3, 3, 12, 12, 3, 3, 39, 39, 9, 9, 2, 43, 9, 9, 44, 26];
    const R6: [u8; 16] = [13, 13, 7, 7, 13, 13, 13, 7, 23, 23, 41, 17, 23, 23, 41, 17];
    const R7: [u8; 16] = [3, 3, 12, 12, 3, 3, 39, 39, 42, 42, 46, 42, 42, 42, 33, 31];
    const R9: [u8; 16] = [15, 15, 5, 5, 15, 15, 21, 21, 8, 8, 10, 38, 8, 8, 35, 20];
    const R12: [u8; 16] = [13, 13, 7, 7, 13, 13, 13, 7, 4, 4, 11, 37, 4, 4, 11, 37];
    const R13: [u8; 16] = [18, 18, 35, 35, 18, 18, 22, 22, 36, 36, 45, 34, 36, 36, 28, 29];
    const R15: [u8; 16] = [18, 18, 35, 35, 18, 18, 22, 22, 24, 24, 25, 32, 24, 24, 30, 1];
    const ROWS: [[u8; 16]; 16] = [R0, R1, R0, R1, R4, R5, R6, R7, R0, R9, R0, R1, R12, R13, R6, R15];
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = ROWS[i / 16][i % 16];
        i += 1;
    }
    t
};

/// Theme fill value by level type (room-tiles.md Constants). [C]
fn theme_fill(level_type: i32, level: i32) -> u32 {
    match level_type {
        16 => 0x100,
        21 => 0x12_0000,
        22 => 0x10_0000,
        27 => 0xA0_0000,
        28 => 0x160_0000,
        31 if level == 117 => 0x60_0000,
        _ => 0,
    }
}

/// Outdoor room DT1 mask by level type (README Constants): 2, 16, 21, 31 [C]; 22, 27, 28, 30 [I].
pub fn out_room_dt1_mask(level_type: i32) -> u32 {
    match level_type {
        2 => 0x44103,
        16 | 22 | 27 | 28 => 0x1,
        21 => 0x4,
        30 | 31 => 0x11,
        _ => 0,
    }
}

/// DT1 tile identities `(orientation, main, sub, rarity)` per file, cached.
#[derive(Default)]
pub struct Dt1Cache {
    files: HashMap<String, std::sync::Arc<Vec<[i32; 4]>>>,
}

impl Dt1Cache {
    fn file(&mut self, src: &mut dyn AssetSource, name: &str) -> R<std::sync::Arc<Vec<[i32; 4]>>> {
        if let Some(v) = self.files.get(name) {
            return Ok(v.clone());
        }
        let path = format!("data/global/tiles/{}", name.replace(char::from(92), "/"));
        let b = read(src, &path)?;
        let v = std::sync::Arc::new(crate::generation::floors::parse_dt1_identities(&b).map_err(|e| GenError::Data(format!("{path}: {e}")))?);
        self.files.insert(name.to_owned(), v.clone());
        Ok(v)
    }

    /// room-tiles step 2 `BuildDt1List`: the level type's files by mask bit, then the three fixed files. [C]
    pub fn list(t: &Tables, level_type: i32, mask: u32) -> R<Vec<String>> {
        let files = t.lvltypes.get(&level_type).ok_or_else(|| GenError::Data(format!("LvlTypes has no Id {level_type}")))?;
        let mut out = Vec::new();
        for i in 0..32 {
            if mask >> i & 1 != 0 {
                let f = &files[i];
                if f.is_empty() || f == "0" {
                    return unresolved(format!("DT1 mask bit {i} selects a \"0\" file (heap content, [I])"));
                }
                out.push(f.clone());
            }
        }
        out.extend(["Act1/Outdoors/Blank.dt1", "Act1/Barracks/InvisWal.dt1", "Act1/Barracks/Warp.dt1"].map(String::from));
        Ok(out)
    }

    /// room-tiles step 3 `PickTile`, its draw only: one `Range(total)` when the rarity sum of
    /// the key's candidates (at most 40, list order) is positive; `n = 0` falls back to
    /// key (10, 0, 0) with no draw. [C] (the 40 cap is [I] and never binds on stock data.)
    pub fn pick_draw(&mut self, src: &mut dyn AssetSource, list: &[String], o: i32, cell: u32, seed: &mut Rng) -> R<()> {
        let key = [o, ((cell >> 20) & 0x3F) as i32, ((cell >> 8) & 0xFF) as i32];
        let (mut n, mut total) = (0usize, 0i32);
        let mut fallback = false;
        for f in list {
            let tiles = self.file(src, f)?;
            for e in tiles.iter().rev() {
                if [e[0], e[1], e[2]] == key && n < 40 {
                    n += 1;
                    total = total.wrapping_add(e[3]);
                }
                if [e[0], e[1], e[2]] == [10, 0, 0] {
                    fallback = true;
                }
            }
        }
        if n == 0 {
            return if fallback { Ok(()) } else { unresolved("PickTile with no candidate and no (10, 0, 0) tile (fatal in the original)") };
        }
        if total > 0 {
            seed.range(total);
        }
        Ok(())
    }
}

/// An out room's grids at the end of its prepare (before the tile build), with the stamps
/// and units it received.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutRoomGrids {
    /// 9 x 9 row-major (`(w+1) x (h+1)`).
    pub floor: Vec<u32>,
    pub wall: Vec<u32>,
    pub orient: Vec<u32>,
    /// `(LvlSub record, group, x, y)` per stamp, in order.
    pub stamps: Vec<[i32; 4]>,
    /// `(type, id, subtile x, subtile y)` room-relative, from stamped groups.
    pub units: Vec<[i32; 4]>,
    /// The room seed after the prepare's draws (k_sub of room-tiles.md).
    pub seed_after: [u32; 2],
    pub draws: u64,
}

struct OutPrep<'t, 'c> {
    t: &'t Tables,
    seed: Rng,
    g: OutRoomGrids,
    dt1: &'c mut Dt1Cache,
    src: &'c mut dyn AssetSource,
    list: Vec<String>,
}

const RW: i32 = 8;
const GW: i32 = RW + 1;

impl OutPrep<'_, '_> {
    fn at(x: i32, y: i32) -> usize {
        (y * GW + x) as usize
    }

    /// 5a `LvlSubApply(type, theme, mask)`. [C] (5c, `CheckAll`, is [I] with no shipped record.)
    fn apply(&mut self, typ: i32, theme: i32, mask: u32) -> R<()> {
        if typ == -1 || mask == 0 {
            return Ok(());
        }
        let Some(first) = self.t.lvlsub.iter().position(|s| s.typ == typ) else {
            return Err(GenError::Data(format!("LvlSub has no Type {typ}")));
        };
        if !(0..5).contains(&theme) {
            return unresolved(format!("LvlSub theme {theme} outside 0..4"));
        }
        for i in 0..32 {
            if mask >> i & 1 == 0 {
                continue;
            }
            let k = first + i;
            let Some(rec) = self.t.lvlsub.get(k) else {
                return Err(GenError::Data(format!("LvlSub record {k} (Type {typ} bit {i}) missing")));
            };
            if rec.check_all != 0 {
                return unresolved("LvlSubApplyAll (CheckAll != 0): [I], no shipped record");
            }
            self.apply_pick(k, theme as usize)?;
        }
        Ok(())
    }

    /// 5b `ApplyPick`. [C]
    fn apply_pick(&mut self, k: usize, theme: usize) -> R<()> {
        let t = self.t;
        let rec = &t.lvlsub[k];
        let d = t.sub_ds1.get(&k).ok_or_else(|| GenError::Data(format!("LvlSub record {k} DS1 not loaded")))?;
        let ng = d.groups.len() as i32;
        if ng == 0 || rec.max[theme] <= 0 {
            return Ok(());
        }
        for _ in 0..rec.max[theme] {
            let gi = self.seed.range(ng) as usize;
            let g = d.groups[gi];
            let (dx, dy) = (RW - g[2], RW - g[3]);
            if dx < 1 || dy < 1 {
                continue;
            }
            if rec.trials[theme] == -1 {
                let nn = dx * dy;
                let mut list: Vec<(i32, i32)> = (0..nn).map(|i| (i % dx, i / dx)).collect();
                for _ in 0..nn {
                    let a = self.seed.range(nn) as usize;
                    let b = self.seed.range(nn) as usize;
                    list.swap(a, b);
                }
                for &(x, y) in &list {
                    if self.fits(d, &g, x + 1, y + 1) {
                        self.stamp(k, d, gi, &g, x + 1, y + 1)?;
                        break;
                    }
                }
            } else {
                for _ in 0..rec.trials[theme].max(0) {
                    let x = self.seed.range(dx) as i32 + 1;
                    let y = self.seed.range(dy) as i32 + 1;
                    if self.fits(d, &g, x, y) {
                        self.stamp(k, d, gi, &g, x, y)?;
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    fn sub_cell(d: &SubDs1, v: &[u32], g: &[i32; 5], i: i32, j: i32) -> u32 {
        v.get((g[1] + j) as usize * d.cols + (g[0] + i) as usize).copied().unwrap_or(0)
    }

    /// 5d `Fits`. [C]
    fn fits(&self, d: &SubDs1, g: &[i32; 5], x: i32, y: i32) -> bool {
        for j in 0..g[3] {
            for i in 0..g[2] {
                let f = Self::sub_cell(d, &d.floor, g, i, j);
                let w = Self::sub_cell(d, &d.wall, g, i, j);
                if f & 2 != 0 || (d.has_wall && w & 1 != 0) {
                    let c = Self::at(x + i, y + j);
                    let rf = self.g.floor[c];
                    if rf & 0x3F0_FF00 != 0 || rf & 2 == 0 || self.g.wall[c] & 1 != 0 {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// 5d `Stamp`, then the group's preset units. [C] for the grids; the unit copy follows
    /// D2MOO (`LvlSubPresetUnits` is [I] in the reference): unresolved.
    fn stamp(&mut self, k: usize, d: &SubDs1, gi: usize, g: &[i32; 5], x: i32, y: i32) -> R<()> {
        for j in 0..g[3] {
            for i in 0..g[2] {
                let c = Self::at(x + i, y + j);
                let f = if d.has_floor { Self::sub_cell(d, &d.floor, g, i, j) } else { 0 };
                if f & 2 != 0 {
                    self.g.floor[c] = f | 0x80;
                }
                if d.has_wall {
                    let w = Self::sub_cell(d, &d.wall, g, i, j);
                    if w & 1 != 0 {
                        self.g.wall[c] = w;
                    }
                    let q = Self::sub_cell(d, &d.orient, g, i, j);
                    if q != 0 {
                        self.g.orient[c] = q;
                    }
                }
                let sh = Self::sub_cell(d, &d.shadow, g, i, j);
                if sh & 0x800_0000 != 0 {
                    // PickTile(R, 13, sh) on the room's own seed and DT1 list (room-tiles.md step 5d). [C]
                    let list = std::mem::take(&mut self.list);
                    let r = self.dt1.pick_draw(&mut *self.src, &list, 13, sh, &mut self.seed);
                    self.list = list;
                    r?;
                }
            }
        }
        self.g.stamps.push([k as i32, gi as i32, x, y]);
        let (mx, my, sw, sh) = (g[0] * 5, g[1] * 5, g[2] * 5, g[3] * 5);
        for &(typ, id, ux, uy) in &d.units {
            let (ux, uy) = (ux as i32, uy as i32);
            if ux > mx && ux < mx + sw && uy > my && uy < my + sh {
                self.g.units.push([typ as i32, id as i32, x * 5 + ux - mx, y * 5 + uy - my]);
            }
        }
        Ok(())
    }
}

/// M3 `GridLineOp` (width `n`, op or). [C]
fn grid_line_or(g: &mut [u32], rect: [i32; 4], a: [i32; 2], b: [i32; 2], n: i32) {
    let mut put = |px: i32, py: i32| {
        if rect[0] <= px && px < rect[0] + rect[2] && rect[1] <= py && py < rect[1] + rect[3] {
            g[((py - rect[1]) * rect[2] + (px - rect[0])) as usize] |= 1;
        }
    };
    let (mut x, mut y) = (a[0], a[1]);
    let (dx, dy) = (b[0] - x, b[1] - y);
    let (sx, sy) = (if dx < 0 { -1 } else { 1 }, if dy < 0 { -1 } else { 1 });
    let (ax, ay) = (dx.abs(), dy.abs());
    let mut err = 0;
    if ax < ay {
        for k in 0..n {
            put(x + k, y);
        }
        for _ in 0..ay {
            y += sy;
            err += ax;
            if err > ay {
                x += sx;
                err -= ay;
            }
            for k in 0..n {
                put(x + k, y);
            }
        }
    } else {
        for k in 0..n {
            put(x, y + k);
        }
        for _ in 0..ax {
            x += sx;
            err += ay;
            if err > ax {
                y += sy;
                err -= ax;
            }
            for k in 0..n {
                put(x, y + k);
            }
        }
    }
}

/// `OutRoomGridPrepare` + `OutRoomPrepare` for one out room (outdoor.md § M, room-tiles.md
/// step 5): re-seed from `init_seed`, base floor, Act I road tiles, SubWaypoint, SubShrine and
/// SubType passes, theme fill, border bits. `room_tile` is the room's act tile position and
/// `polys` the level's road polylines in act tiles.
pub fn out_room_prepare(
    t: &Tables,
    src: &mut dyn AssetSource,
    dt1: &mut Dt1Cache,
    row: &LevelRow,
    room: &RoomOut,
    room_tile: [i32; 2],
    polys: &[Vec<[i32; 2]>],
) -> R<OutRoomGrids> {
    let n = (GW * GW) as usize;
    let list = Dt1Cache::list(t, row.ltype, room.dt1_mask)?;
    let mut p = OutPrep {
        t,
        seed: Rng::init(room.init_seed),
        g: OutRoomGrids { floor: vec![0; n], wall: vec![0; n], orient: vec![0; n], ..Default::default() },
        dt1,
        src,
        list,
    };
    // M1
    for y in 0..RW {
        for x in 0..RW {
            p.g.floor[OutPrep::at(x, y)] = 0x40002;
        }
    }
    // M2 (Act I only)
    if row.act == 0 {
        let gw = RW + 3;
        let rect = [room_tile[0] - 1, room_tile[1] - 1, gw, gw];
        let mut g = vec![0u32; (gw * gw) as usize];
        for poly in polys {
            for s in poly.windows(2) {
                grid_line_or(&mut g, rect, s[0], s[1], 2);
            }
        }
        let on = |x: i32, y: i32| (g[(y * gw + x) as usize] != 0) as u32;
        for x in 1..=RW + 1 {
            for y in (1..=RW + 1).rev() {
                if on(x, y) == 0 {
                    continue;
                }
                let m = on(x + 1, y - 1) << 7
                    | on(x + 1, y) << 6
                    | on(x + 1, y + 1) << 5
                    | on(x, y - 1) << 4
                    | on(x, y + 1) << 3
                    | on(x - 1, y - 1) << 2
                    | on(x - 1, y) << 1
                    | on(x - 1, y + 1);
                if m != 0 {
                    let b = ROAD_CODES[m as usize] as u32;
                    if b != 0 {
                        p.g.floor[OutPrep::at(x - 1, y - 1)] = b << 8 | 0x82;
                    }
                }
            }
        }
    }
    // Step 5: the three passes in order.
    p.apply(row.sub_waypoint, 0, (room.flags >> 16) & 3)?;
    p.apply(row.sub_shrine, 0, (room.flags >> 12) & 0xF)?;
    p.apply(row.sub_type, row.sub_theme, room.sub_pass)?;
    let v = theme_fill(row.ltype, row.id);
    for f in p.g.floor.iter_mut() {
        if *f & 0x3F0_FF80 == 0 {
            *f |= v;
        }
    }
    for y in 0..GW {
        for x in 0..GW {
            if x == 0 || y == 0 || x == RW || y == RW {
                let c = OutPrep::at(x, y);
                p.g.wall[c] |= 4;
                p.g.floor[c] |= 4;
            }
        }
    }
    p.g.seed_after = [p.seed.low, p.seed.high];
    p.g.draws = p.seed.draws;
    Ok(p.g)
}

impl LevelLayout {
    /// The tile loader's plan (`crate::placement::MapPlan`, arrow's interface).
    /// Out rooms: `wild.rooms` carries position, seeds and the grids of the room prepare
    /// (room-tiles step 5, before the tile build); `wild.substitutions`/`wild.units` the stamps.
    pub fn to_map_plan(&self) -> crate::placement::MapPlan {
        use crate::generation::layout::InteriorRoom;
        use crate::placement::{MapPlan, PiecePlacement, WildRooms};
        let pieces = self
            .pieces
            .iter()
            .map(|p| PiecePlacement {
                def: p.def as u16,
                file: p.file as u8,
                flags: 0,
                cell: p.cell,
                room_seeds: p.room_seeds.clone(),
                room_flags: p.flags,
                size_tiles: p.instance_size,
                origin_tiles: p.origin,
                single_room: p.single_room,
                level_id: None,
                level_type: None,
            })
            .collect();
        let mut wild = WildRooms::default();
        let src_key = |f: &str| format!("data/global/tiles/{}", f.to_ascii_lowercase().replace(char::from(92), "/"));
        for r in self.rooms.iter().filter(|r| r.piece.is_none()) {
            let g = r.grids.clone().unwrap_or_default();
            // Loader frame: the level's origin sits at tile `world::ORIGIN_TILE` (the frame of
            // the D2MOO-based generator, `room.tile_x = pos_x + 8 * gx` with pos (1024, 1024);
            // `assemble` subtracts the same origin). The act position travels in `origin_tiles`.
            let o = crate::generation::world::ORIGIN_TILE;
            let room_abs = [o[0] as i32 + 8 * r.cell[0], o[1] as i32 + 8 * r.cell[1]];
            for st in &g.stamps {
                wild.substitutions.push(crate::generation::layout::Substitution {
                    room: room_abs,
                    tile: [st[2], st[3]],
                    group: st[1],
                    offset: 0,
                    source: src_key(&self.sub_files[st[0] as usize]),
                });
            }
            for u in &g.units {
                wild.units.push(crate::generation::layout::Unit { room: room_abs, subtile: [u[2], u[3]], unit_type: u[0], id: u[1] });
            }
            wild.rooms.push(InteriorRoom {
                x: r.cell[0],
                y: r.cell[1],
                init_seed: r.init_seed,
                post_theme_seed: r.post_seed,
                theme_mask: r.sub_pass as i32,
                shrine_theme: (r.flags & 0xF000) >> 12,
                floor: g.floor,
                wall: g.wall,
                tile_type: g.orient,
                tile_build_seed: r.grids.as_ref().map(|g| g.seed_after),
                dt1_mask: Some(r.dt1_mask),
            });
            wild.room_flags.push(r.flags);
        }
        wild.path_starts = self.roads.clone();
        MapPlan {
            act: self.act,
            level: self.level as u16,
            // Absent = 2: Act I wilderness plans keep their bytes.
            level_type: (self.level_type != 2).then_some(self.level_type),
            seed: self.seed_in.low,
            size_cells: self.cells,
            pieces,
            wild,
            map_seed: Some(self.map_seed),
            difficulty: Some(self.difficulty as u8),
            origin_tiles: [self.rect[0], self.rect[1]],
            vis: self.vis,
            preset_units: Vec::new(),
            level_points: Vec::new(),
        }
    }
}

// ------------------------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn tables() -> Tables {
        let root = std::env::var("D2R_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        d2r_assets::gamefiles::require();
        let mut src = crate::generation::assembly::Roots::layout(&root).expect("roots");
        Tables::load(&mut src).expect("tables")
    }

    #[test]
    fn rng_worked_example() {
        let mut s = Rng::init(12345);
        assert_eq!(s.range(100), 87);
        assert_eq!((s.low, s.high), (0x015B_2E77, 0x0000_141D));
    }

    /// Spec worked example 5 (map seed 3101, normal): rects, flags, seeds, draw counts.
    #[test]
    fn map_seed_3101_vectors() {
        let t = tables();
        let act = act1_create(&t, 3101, 0).unwrap();
        assert_eq!(act.level_seed(2).low, 0x6747_A4ED);
        assert_eq!(act.level_seed(17).low, 0x6747_A4FC);
        for (lid, rect, flags, out, draws) in [
            (2, [1064, 1120, 96, 56], 0x148u32, (0xD450_AAF1u32, 0x2607_E4A5u32), 3724u64),
            (3, [984, 1080, 80, 80], 0x40, (0x2573_39BC, 0x15E4_6021), 5127),
            (17, [968, 1160, 40, 48], 0, (0x8705_C99A, 0x0822_B921), 9),
        ] {
            assert_eq!(act.rect[&lid], rect, "level {lid} rect");
            let mut o = Outdoor::new(&act, lid).unwrap();
            o.run().unwrap();
            assert_eq!(o.flags, flags, "level {lid} flags");
            assert_eq!((o.seed.low, o.seed.high), out, "level {lid} seed out {}", o.seed.fmt());
            assert_eq!(o.seed.draws, draws, "level {lid} draws");
        }
    }

    /// Spec worked example 1 (map seed 3103, level 17), draw by draw.
    #[test]
    fn map_seed_3103_level17_draws() {
        let t = tables();
        let act = act1_create(&t, 3103, 0).unwrap();
        assert_eq!(act.rect[&17], [1136, 968, 40, 48]);
        let mut o = Outdoor::new(&act, 17).unwrap();
        assert_eq!((o.seed.low, o.seed.high), (0x3CD4_C686, 0x0000_029A));
        o.seed.log = Some(Vec::new());
        o.run().unwrap();
        assert_eq!(
            o.seed.log.clone().unwrap(),
            vec![0x870C27B8, 0xC46159C3, 0x448D8B46, 0x65502E62, 0xA12E9953, 0x5D8E7562, 0xC1ADC517, 0xE6652864, 0x28B0827C]
        );
        assert_eq!((o.seed.low, o.seed.high), (0x28B0_827C, 0x6018_9741));
        assert_eq!(o.cell_at(1, 5), 0x40601);
    }

    /// drlg/README worked example (Den of Evil, map seed 12345): nine 8x8 rooms of def 98, the
    /// `Range(2)` file draw of def 83, then its first room. Checks `room_create`'s draw and re-seed.
    #[test]
    fn den_of_evil_room_seeds() {
        let mut l = Rng { low: 0x12CE_5ECE, high: 0x1564_B05F, draws: 0, log: None };
        let first = room_create(&mut l);
        assert_eq!((l.low, l.high), (0x42DB_84E5, 0x07D8_0981));
        assert_eq!(first.low, 0x88CC_16D3);
        for _ in 1..9 {
            room_create(&mut l);
        }
        assert_eq!((l.low, l.high), (0xF38B_E870, 0x3FC9_280D));
        assert_eq!(l.range(2), 1);
        assert_eq!((l.low, l.high), (0x83D2_063D, 0x6594_D62E));
        let r = room_create(&mut l);
        assert_eq!((l.low, l.high), (0x0EE3_F31F, 0x36FB_3592));
        assert_eq!(r.low, 0x8E25_8975);
    }

    /// Objects record index = position in the compiled table, the `Expansion` row skipped
    /// (objects.bin holds one record fewer than objects.txt has rows). The pseudo-object rows
    /// then keep the classic ids: ObjPreset Act 1 index 105 `PlaceRandomTreasureChest` is
    /// record 581, the drop-roll unit of preset.md ("keep iff r & 3 != 0"), and index 38
    /// `PlaceUniqueChest` is 580. Waypoints carry Objects `SubClass` bit 0x40.
    #[test]
    fn objects_record_index_skips_expansion() {
        let t = tables();
        assert_eq!(t.objpreset.get(&(1, 105)), Some(&581));
        assert_eq!(t.objpreset.get(&(1, 38)), Some(&580));
        assert_eq!(t.obj_subclass[119] & 0x40, 0x40, "WaypointOutsideAct1");
        assert_eq!(t.obj_subclass[581] & 0x40, 0);
    }

    /// drlg/preset worked example (Lut Gholein, def 301): LutW and LutN each hold two drawing
    /// units (act2vendor1/2), so the drop rolls take two level draws.
    #[test]
    fn lut_gholein_drop_rolls() {
        let t = tables();
        let root = std::env::var("D2R_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let mut src = crate::generation::assembly::Roots::layout(&root).expect("roots");
        for (file, seed_in, out) in [
            ("Act2/Town/LutW.ds1", 0x015B_2E9Fu32, (0x954E_7521u32, 0x1858_544Fu32)),
            ("Act2/Town/LutN.ds1", 0xD58D_244C, (0x3385_BAE3, 0x1CB3_5EE0)),
        ] {
            let d = load_preset_ds1(&mut src, file).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert_eq!(d.act, 1, "{file} act");
            let n = drop_roll_draws(&t, &d).unwrap();
            assert_eq!(n, 2, "{file} drawing units");
            let mut l = Rng::init(seed_in);
            for _ in 0..n {
                l.step();
            }
            assert_eq!((l.low, l.high), out, "{file} seed after the rolls");
        }
    }

    /// Invariants over Act I outdoor levels (no reference vectors): Levels.txt size, one
    /// opening per seam neighbour lining up with the neighbour's opening, waypoint count,
    /// shrine count, no failure hits. Prints a per-level summary.
    #[test]
    fn act1_invariants() {
        let t = tables();
        let levels = [2, 3, 4, 5, 6, 7, 17];
        let seeds: Vec<u32> = (0..40u32).map(|i| i.wrapping_mul(2_654_435_761).wrapping_add(3101)).collect();
        let mut fails: Vec<String> = Vec::new();
        let mut sum: BTreeMap<i32, BTreeMap<String, u32>> = BTreeMap::new();
        let open_cells = |o: &Outdoor, f: u32| -> (usize, Vec<(i32, i32)>) {
            let mut seam = 0;
            let mut open = Vec::new();
            for y in 0..o.ch {
                for x in 0..o.cw {
                    if o.g0[(y * o.cw + x) as usize] & f != 0 {
                        seam += 1;
                        if o.cell_at(x, y) & 0x400 != 0 {
                            open.push((x, y));
                        }
                    }
                }
            }
            (seam, open)
        };
        for diff in 0..3 {
            for &ms in &seeds {
                let act = act1_create(&t, ms, diff).unwrap();
                let mut built = BTreeMap::new();
                for &lid in &levels {
                    let mut o = Outdoor::new(&act, lid).unwrap();
                    o.run().unwrap();
                    built.insert(lid, o);
                }
                for &lid in &levels {
                    let o = &built[&lid];
                    let tag = format!("map seed {ms} diff {diff} level {lid}");
                    let s = sum.entry(lid).or_default();
                    *s.entry("windows".into()).or_default() += 1;
                    let row = &t.levels[&lid];
                    let r = act.rect[&lid];
                    // warps.md B2 [C]: the Blood Moor pick overwrites the Levels size (96x56 / 56x96).
                    let ok = if lid == 2 { matches!((r[2], r[3]), (96, 56) | (56, 96)) } else { (r[2], r[3]) == (row.sx[diff], row.sy[diff]) };
                    let (w, h) = (row.sx[diff], row.sy[diff]);
                    if !ok {
                        fails.push(format!("{tag}: size {}x{} vs Levels.txt {w}x{h}", r[2], r[3]));
                    }
                    let vis = act.vis(lid);
                    for (k, &nb) in vis.iter().enumerate() {
                        if nb <= 0 {
                            continue;
                        }
                        let (seam, open) = open_cells(o, 0x10 << k);
                        if seam == 0 {
                            continue; // a warp (cave/tower) entry, not a seam
                        }
                        *s.entry("seams".into()).or_default() += 1;
                        // outdoor.md (A1Paths notes) [C]: a node to level 1 or 26 (a preset) gets no opening.
                        if nb == 1 || nb == 26 {
                            if !open.is_empty() {
                                fails.push(format!("{tag}: {} openings towards preset {nb}", open.len()));
                            }
                            *s.entry("seams to a preset (no opening)".into()).or_default() += 1;
                            continue;
                        }
                        if open.len() != 1 {
                            fails.push(format!("{tag}: {} openings towards {nb}", open.len()));
                            continue;
                        }
                        let Some(ob) = built.get(&nb) else {
                            *s.entry("seams to a non-window level (one side checked)".into()).or_default() += 1;
                            continue;
                        };
                        let kb = act.vis(nb).iter().position(|&v| v == lid);
                        let Some(kb) = kb else {
                            fails.push(format!("{tag}: {nb} has no vis slot back"));
                            continue;
                        };
                        let (_, open_b) = open_cells(ob, 0x10 << kb);
                        if open_b.len() != 1 {
                            continue; // reported from the other side
                        }
                        let rb = act.rect[&nb];
                        let a = (r[0] + 8 * open[0].0, r[1] + 8 * open[0].1);
                        let b = (rb[0] + 8 * open_b[0].0, rb[1] + 8 * open_b[0].1);
                        let touch = ((a.0 - b.0).abs() == 8 && a.1 == b.1) || ((a.1 - b.1).abs() == 8 && a.0 == b.0);
                        if touch {
                            *s.entry("seam openings facing".into()).or_default() += 1;
                        } else {
                            *s.entry("seam openings offset".into()).or_default() += 1;
                            fails.push(format!("{tag}: opening towards {nb} at act tile {a:?}, {nb}'s at {b:?}"));
                        }
                    }
                    let (mut wp, mut sh) = (0, 0);
                    for y in 0..o.ch {
                        for x in 0..o.cw {
                            wp += (o.cell_at(x, y) & 0x800 != 0) as u32;
                            sh += (o.cell_at(x, y) & 0x1000 != 0) as u32;
                        }
                    }
                    let mut present = std::collections::BTreeSet::new();
                    for &d in &o.defg {
                        if (29..=52).contains(&d) || (160..=163).contains(&d) {
                            present.insert(d);
                        }
                    }
                    for d in present {
                        *s.entry(format!("def {d:03} present")).or_default() += 1;
                    }
                    // Cave entrances: cliff caves (defs 24/25), A1 cave entrance 51, DOE entrance 52.
                    let caves = o.defg.iter().filter(|d| matches!(d, 24 | 25 | 51 | 52)).count();
                    let want_caves = match lid {
                        17 => 0,
                        _ => 1,
                    };
                    *s.entry(format!("cave entrances {caves}")).or_default() += 1;
                    if caves != want_caves {
                        fails.push(format!("{tag}: {caves} cave entrances"));
                    }
                    let want_wp = (3..=6).contains(&lid) as u32;
                    if wp != want_wp {
                        fails.push(format!("{tag}: {wp} waypoints"));
                    }
                    let want_sh = if (2..=7).contains(&lid) { 5 } else { 0 };
                    if sh != want_sh {
                        *s.entry(format!("shrines {sh}")).or_default() += 1;
                    }
                    for (k, v) in &o.hits {
                        if k.contains("unresolved") || k.contains("fail") || k.contains("not ") || k.contains("exhausted") || k.contains("fallback") {
                            *s.entry(format!("hit: {k}")).or_default() += v;
                        }
                    }
                }
            }
        }
        for (lid, s) in &sum {
            eprintln!("level {lid}: {s:?}");
        }
        for f in fails.iter().take(40) {
            eprintln!("FAIL {f}");
        }
        assert!(fails.is_empty(), "{} invariant failures", fails.len());
    }

    /// Out-room prepare (room-tiles step 5) over levels 2-7, 17 x 20 map seeds x 3 difficulties:
    /// every out room gets 9x9 grids without an unresolved branch, the MapPlan validates, a room
    /// flagged for the waypoint (grid0 bits 16-17) / a shrine (bits 12-15) carries a stamp of
    /// LvlSub type 4 / 5, road codes appear only where the level has roads, border bits 0x4 sit on
    /// rows/columns 0 and 8 only.
    #[test]
    fn out_room_grids_coverage() {
        let t = tables();
        let root = std::env::var("D2R_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let mut src = crate::generation::assembly::Roots::layout(&root).expect("roots");
        let seeds: Vec<u32> = (0..20u32).map(|i| i.wrapping_mul(2_654_435_761).wrapping_add(3101)).collect();
        let mut sum: BTreeMap<i32, BTreeMap<&str, u32>> = BTreeMap::new();
        let mut fails = Vec::new();
        for diff in 0..3 {
            for &ms in &seeds {
                let act = act1_create(&t, ms, diff).unwrap();
                for lid in [2, 3, 4, 5, 6, 7, 17] {
                    let tag = format!("map seed {ms} diff {diff} level {lid}");
                    let lay = match generate_level(&mut src, &act, lid) {
                        Ok(l) => l,
                        Err(e) => {
                            fails.push(format!("{tag}: {e}"));
                            continue;
                        }
                    };
                    let plan = lay.to_map_plan();
                    if let Err(e) = plan.validate(&t) {
                        fails.push(format!("{tag}: validate {e}"));
                    }
                    // Substitution/unit rooms are in the loader frame: ORIGIN_TILE + 8 * out-room cell.
                    let o = crate::generation::world::ORIGIN_TILE;
                    let frame: std::collections::HashSet<[i32; 2]> =
                        plan.wild.rooms.iter().map(|r| [o[0] as i32 + 8 * r.x, o[1] as i32 + 8 * r.y]).collect();
                    if plan.wild.substitutions.iter().map(|s| s.room).chain(plan.wild.units.iter().map(|u| u.room)).any(|r| !frame.contains(&r)) {
                        fails.push(format!("{tag}: substitution/unit room outside the loader frame"));
                    }
                    let s = sum.entry(lid).or_default();
                    for r in lay.rooms.iter().filter(|r| r.piece.is_none()) {
                        *s.entry("out rooms").or_default() += 1;
                        let Some(g) = &r.grids else {
                            fails.push(format!("{tag}: out room {:?} without grids", r.cell));
                            continue;
                        };
                        if g.floor.len() != 81 || g.wall.len() != 81 || g.orient.len() != 81 {
                            fails.push(format!("{tag}: room {:?} grid size", r.cell));
                        }
                        for (k, (&f, &w)) in g.floor.iter().zip(&g.wall).enumerate() {
                            let edge = k % 9 == 0 || k % 9 == 8 || k / 9 == 0 || k / 9 == 8;
                            if (f & 4 != 0 || w & 4 != 0) != edge {
                                fails.push(format!("{tag}: room {:?} border bit at {k}", r.cell));
                                break;
                            }
                        }
                        let roads = g.floor.iter().filter(|&&f| f & 0xFF == 0x82).count() as u32;
                        *s.entry("road cells").or_default() += roads;
                        if roads > 0 && lay.roads.is_empty() {
                            fails.push(format!("{tag}: road codes without roads"));
                        }
                        let typ = |want: i32| g.stamps.iter().filter(|st| t.lvlsub[st[0] as usize].typ == want).count() as u32;
                        if (r.flags >> 16) & 3 != 0 {
                            *s.entry("waypoint rooms").or_default() += 1;
                            *s.entry("waypoint stamped").or_default() += (typ(4) > 0) as u32;
                        }
                        if (r.flags >> 12) & 0xF != 0 {
                            *s.entry("shrine rooms").or_default() += 1;
                            *s.entry("shrine stamped").or_default() += (typ(5) > 0) as u32;
                        }
                        *s.entry("type-6 stamps").or_default() += typ(6);
                        *s.entry("units").or_default() += g.units.len() as u32;
                    }
                }
            }
        }
        for (lid, s) in &sum {
            eprintln!("level {lid}: {s:?}");
            let n = |k: &str| s.get(k).copied().unwrap_or(0);
            if n("waypoint stamped") != n("waypoint rooms") || n("shrine stamped") != n("shrine rooms") {
                fails.push(format!("level {lid}: flagged rooms without their stamp: {s:?}"));
            }
        }
        assert!(fails.is_empty(), "{} failures, first: {:?}", fails.len(), &fails[..fails.len().min(10)]);
    }

    /// Survey (ignored): LvlSub DS1 shadow cells with bit 0x8000000 inside a group (room-tiles 5d
    /// Stamp draws a PickTile for each), and the Levels SubType/SubWaypoint/SubShrine of Act I.
    #[test]
    #[ignore]
    fn survey_lvlsub_shadows() {
        let t = tables();
        let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap();
        let mut src = crate::generation::assembly::Roots::layout(&root).expect("roots");
        let lv = ExcelTable::parse(&read(&mut src, "data/global/excel/levels.txt").unwrap()).unwrap();
        for row in &lv.rows {
            let id: i32 = row.get("Id").and_then(|v| v.parse().ok()).unwrap_or(-1);
            if (2..=7).contains(&id) || id == 17 {
                eprintln!("level {id}: SubType {:?} SubTheme {:?} SubWaypoint {:?} SubShrine {:?}", row.get("SubType"), row.get("SubTheme"), row.get("SubWaypoint"), row.get("SubShrine"));
            }
        }
        for (i, r) in t.lvlsub.iter().enumerate() {
            let path = format!("data/global/tiles/{}", r.file.replace(char::from(92), "/"));
            let Ok(b) = read(&mut src, &path) else {
                eprintln!("rec {i} type {} {}: missing", r.typ, r.file);
                continue;
            };
            let d = Ds1::parse(&b).unwrap();
            let sub = parse_sub_ds1(&b).unwrap();
            let sh = d.layer(LayerKind::Shadow, 0).map(|l| l.values.clone()).unwrap_or_default();
            let cols = (d.width + 1) as usize;
            let mut n = 0;
            for g in &sub.groups {
                for y in g[1]..g[1] + g[3] {
                    for x in g[0]..g[0] + g[2] {
                        if sh.get(y as usize * cols + x as usize).copied().unwrap_or(0) & 0x800_0000 != 0 {
                            n += 1;
                        }
                    }
                }
            }
            eprintln!("rec {i} type {} {} groups {} shadow-pick cells {n}", r.typ, r.file, sub.groups.len());
        }
    }
}
