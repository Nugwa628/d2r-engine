//! Step K: per-piece static collision gate (`BMCOL`) (908).
//!
//! Port of from_window_sources region-5 `collision_audit.py`, which writes
//! `collision/source-candidates.json` (per-tile DT1 collision candidates) and
//! `collision/static-gate.bin` (consumer `d2r-game` `walkability.rs`). The gate is
//! 5x5 sub-tile cells per tile (2 HD units each), row-major `z * width + x`:
//! `u8` DT1 sub-tile collision flags, then `u8` `known` (0/1).
//!
//! Original (read at run time from extracted roots, never embedded): `lvltypes.txt`
//! (per-type `File 1..32`), `lvlprest.txt` (`File1..6`), DS1 floor/wall/orientation
//! layers and tile file lists, DT1 7.6 tile headers (type/style/sequence/rarity,
//! material flags at +6, 25 sub-tile flag bytes at +40 stored bottom row first).
//!
//! AUTHORED (from_window_sources adapter rules, retained unchanged):
//! * generated-room DT1 libraries = the layout level type's files selected by the step F
//!   `dt1Mask` ([`super::floors::InteriorRoom::dt1_mask`]); generated rooms use the
//!   generator's 9x9 `floor`/`wall`/`tileType` arrays, 8x8 used, floor type 0 and
//!   wall type = `tileType`;
//! * preset DS1 path = `data/global/tiles/` + lowercased lvlprest `File{fileIndex+1}`
//!   (the from_window_sources catalogue `source`); a missing path is a recorded gap; preset
//!   DS1 libraries are the room DT1 list (lvltypes by lvlprest `Dt1Mask`, then the fixed files,
//!   [`CollisionTables::preset_libs`]); the DS1 header's tile files are not read; floor
//!   layers (type 0) and even wall layers (type = following orientation layer),
//!   `(width-1) x (height-1)` tiles;
//! * a source cell with zero low byte is empty; style = `packed >> 20 & 63`,
//!   sequence = `packed >> 8 & 255`; candidates = the DT1 tiles of the allowed libraries with equal
//!   (type, style, sequence) in PickTile's buffer order (libraries in list order, tiles newest first, at most
//!   40); only the tiles PickTile can return count for the status (zero rarity sum: the first; else rarity > 0),
//!   no random variant is chosen;
//!   status `invariant` (one distinct flag set), `variant-dependent` or `unresolved`;
//! * gate: cells of every type-0 record start known; every record that is not
//!   invariant clears `known` on its 25 cells, every other record ORs its flags
//!   (host navigation gate, not native actor collision);
//! * bmcol, SOURCE classic `InitTileData` (D2MOO `D2DrlgRoomTile.h`, `D2Collision.cpp`):
//!   packed bit `0x10000` (`bFillLOS`, `MAPTILE_FILL_LOS`) ORs the missile barrier 0x4
//!   into the record's 25 cells, whatever its status (always on); packed bit `0x20000`
//!   (`bUnwalkable`, `MAPTILE_UNWALKABLE`) ORs the wall bit 0x1 into the 25 cells and no
//!   longer clears `known` by itself. That D2R keeps both is a HYPOTHESIS. Off switch for
//!   bit 17: `D2R_UNWALKABLE_WALL=0` restores the from_window_sources rule (bit-17 records
//!   clear `known`), which is the from_window_sources region-5 byte parity.
//!
//! Unresolved (from_window_sources limits): native evolved tile-variant RNG selection, DS1
//! override synthesis, orientation 18/19 fallback, dynamic objects/doors/units
//! and the player footprint. (The orientation 3 partner tile: [`wall3_partner_on`]; the blank floor of a
//! preset cell without a floor: [`blank_fill_on`].)
use super::assembly::join_piece;
use super::ds1::{Ds1, LayerKind};
use super::excel::{ExcelTable, field};
use super::floors::PieceFloors;
use super::special_tiles::PickTables;
use d2r_assets::source::AssetSource;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

pub const MAGIC: &[u8; 8] = b"BMCOL151";
pub const SUBTILES_PER_TILE: i64 = 5;
/// Packed source-cell bit that disqualified a record from the gate (from_window_sources). It is DS1 bit 17,
/// `bUnwalkable` (SOURCE classic, D2MOO `D2DrlgRoomTile.h`): `MAPTILE_UNWALKABLE`, which the room collision
/// builder turns into `COLLIDE_WALL` (0x1) on all 25 sub-tiles (`D2Collision.cpp`). bmcol: the gate ORs
/// [`UNWALKABLE_FLAGS`] instead of clearing `known` (off: [`UNWALKABLE_WALL_ENV`] = 0).
pub const GATE_REJECT_BIT: u32 = 0x20000;
/// The collision-mask bit that [`GATE_REJECT_BIT`] adds (`COLLIDE_WALL`). It closes the cell for the walk gate
/// (0x1|0x8) and does not stop missiles of CollideType 1-3 (only CollideType 8 tests WALL).
pub const UNWALKABLE_FLAGS: u8 = 0x1;
/// Packed DS1 tile bit 16, `bFillLOS` (SOURCE classic, D2MOO `D2DrlgRoomTile.h`): `InitTileData` sets
/// `MAPTILE_FILL_LOS`, and the room collision builder ORs `COLLIDE_MISSILE_BARRIER` (0x4) into all 25
/// sub-tiles of that tile (`D2Collision.cpp`). It is independent of the DT1 variant. bmcol, always on.
pub const FILL_LOS_BIT: u32 = 0x10000;
/// The collision-mask bit that [`FILL_LOS_BIT`] adds (`COLLIDE_MISSILE_BARRIER`). The player walk gate (0x1|0x8)
/// ignores it. Missiles of CollideType 1-3, 5, 6 and 8 stop on it.
pub const FILL_LOS_FLAGS: u8 = 0x4;
/// bmcol off switch: `D2R_UNWALKABLE_WALL=0` keeps the from_window_sources rule for bit 17 (the record's cells
/// unknown) instead of the classic wall bit.
pub const UNWALKABLE_WALL_ENV: &str = "D2R_UNWALKABLE_WALL";

/// Packed bit 17 gives the wall bit (`D2R_UNWALKABLE_WALL` not `0`).
pub fn unwalkable_wall_on() -> bool {
    std::env::var(UNWALKABLE_WALL_ENV).map_or(true, |v| v.trim() != "0")
}

/// The tile of `D2R_COLLISION_TILE_TRACE=x,y`.
fn tile_trace() -> Option<[i64; 2]> {
    static AT: std::sync::OnceLock<Option<[i64; 2]>> = std::sync::OnceLock::new();
    *AT.get_or_init(|| {
        let v = std::env::var("D2R_COLLISION_TILE_TRACE").ok()?;
        let mut i = v.split(',').map(|n| n.trim().parse::<i64>().ok());
        Some([i.next()??, i.next()??])
    })
}

/// off switch: `D2R_WALL3_PARTNER=0` leaves the type-4 partner of a type-3 wall out of the gate.
pub const WALL3_PARTNER_ENV: &str = "D2R_WALL3_PARTNER";

/// HOOK. SOURCE classic (legacy code reconstruction, `Drlg/RoomTile.cpp` wall tile creation): a wall tile of
/// type 3 gets a second wall tile of type 4 at the same tile, found by the same style and sequence, and the room
/// collision builder (`Collisn/Collisn.cpp`) adds the sub-tile flags of every wall tile. Without the partner the
/// corner tiles stay open locally, leaving a gap of three sub-tiles in the Rogue Encampment's west wall.
/// The 1.14d test server blocks them. The same rule on D2R's server remains a HYPOTHESIS.
pub fn wall3_partner_on() -> bool {
    std::env::var(WALL3_PARTNER_ENV).map_or(true, |v| v.trim() != "0")
}

/// off switch: `D2R_BLANK_FILL=0` leaves the blank floor of floor-less preset cells out of the gate.
pub const BLANK_FILL_ENV: &str = "D2R_BLANK_FILL";
/// The library the original adds to every room's tile list after the level type's own files (SOURCE classic,
/// legacy code reconstruction, `Drlg/RoomTile.cpp`, the level-type tile load).
pub const BLANK_DT1: &str = "data/global/tiles/act1/outdoors/blank.dt1";
/// Default hidden floor, orientation 0, style 30, sequence 0.
pub const BLANK_FILL_KEY: u32 = 0x01E0_0000;

fn blank_floor_key(level: i64) -> u32 {
    // The Arcane Sanctuary uses sequence 1. Its void stops walkers
    // but leaves the missile barrier bit clear in the tile data.
    match level {
        74 => BLANK_FILL_KEY | (1 << 8),
        _ => BLANK_FILL_KEY,
    }
}

/// Apply the installed hidden floor when FillBlanks is set and the first
/// floor layer lacks its floor bit. It still contributes collision flags
/// when another floor layer covers the cell, as in Harrogath.
pub fn blank_fill_on() -> bool {
    std::env::var(BLANK_FILL_ENV).map_or(true, |v| v.trim() != "0")
}

#[derive(Debug)]
pub struct CollisionError(pub String);
impl std::fmt::Display for CollisionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CollisionError {}
pub type Result<T> = std::result::Result<T, CollisionError>;
fn cerr(m: impl Into<String>) -> CollisionError {
    CollisionError(m.into())
}
fn read(source: &mut dyn AssetSource, name: &str) -> Result<d2r_assets::source::AssetBytes> {
    source.read(name).map_err(|e| cerr(format!("{name}: {e}")))
}
fn norm(p: &str) -> String {
    p.to_ascii_lowercase().replace('\\', "/")
}

/// One DT1 7.6 tile header, collision fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dt1Tile {
    pub index: u32,
    #[serde(rename = "type")]
    pub kind: i32,
    pub style: i32,
    pub sequence: i32,
    pub rarity: i32,
    pub material_flags: u16,
    /// Sub-tile flags, `z * 5 + x` with z = 0 the top row (header stores row 4 first).
    pub flags: [u8; 25],
}

/// Parse DT1 7.6 tile headers (checks as `collision_audit.parse_dt1`).
pub fn parse_dt1_collision(b: &[u8]) -> Result<Vec<Dt1Tile>> {
    let u = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
    if b.len() < 276 || (u(0), u(4)) != (7, 6) {
        return Err(cerr("DT1 7.6 header required"));
    }
    let (count, start) = (u(268) as usize, u(272) as usize);
    if start < 276 || count > 100_000 || start + count * 96 > b.len() {
        return Err(cerr("DT1 tile table outside file"));
    }
    Ok((0..count)
        .map(|i| {
            let h = start + i * 96;
            let mut flags = [0u8; 25];
            for z in 0..5 {
                for x in 0..5 {
                    flags[z * 5 + x] = b[h + 40 + (4 - z) * 5 + x];
                }
            }
            Dt1Tile {
                index: i as u32,
                kind: u(h + 20) as i32,
                style: u(h + 24) as i32,
                sequence: u(h + 28) as i32,
                rarity: u(h + 32) as i32,
                material_flags: u16::from_le_bytes([b[h + 6], b[h + 7]]),
                flags,
            }
        })
        .collect())
}

/// Parsed DT1 library with a (type, style, sequence) index in file order.
#[derive(Debug)]
pub struct Dt1Library {
    pub tiles: Vec<Dt1Tile>,
    /// Source identity ([`d2r_assets::source::AssetBytes::identity_hex`]): `ckey:<hex>` for game-storage bytes,
    /// else the SHA-256 hex. Receipts only; no cache keys on it.
    pub sha256: String,
    pub bytes: usize,
    by_identity: HashMap<(i32, i32, i32), Vec<u32>>,
}

/// PickTile's candidate buffer size.
const MAX_CANDIDATES: usize = 40;

/// The buffer entries (rarity, flags) PickTile can return: a zero rarity sum always returns the first entry
/// (no draw); a positive sum draws `1..=total`, which never lands on a zero-rarity entry.
/// Rejects negative rarities and signed `i32` sum overflow, matching the server picker.
fn reachable_candidates(buffer: &[(i32, [u8; 25])]) -> Result<impl Iterator<Item = [u8; 25]> + '_> {
    let total = buffer
        .iter()
        .try_fold(0_i32, |sum, &(rarity, _)| sum.checked_add(rarity).filter(|_| rarity >= 0))
        .ok_or_else(|| cerr("invalid DT1 rarity sum"))?;
    Ok(buffer
        .iter()
        .enumerate()
        .filter(move |&(i, &(rarity, _))| if total == 0 { i == 0 } else { rarity > 0 })
        .map(|(_, &(_, flags))| flags))
}

/// Immutable original tables shared by every piece.
#[derive(Clone, Debug)]
pub struct CollisionTables {
    /// lvltypes Id -> `File 1..32` as `data/global/tiles/<lower>`.
    wild_files: HashMap<i32, Vec<String>>,
    /// lvlprest Def -> File1..6.
    preset_files: HashMap<i64, Vec<String>>,
    /// The lvlprest Defs with `FillBlanks` ([`blank_fill_on`]).
    preset_fill_blanks: BTreeSet<i64>,
    /// The lvlprest Defs with `Logicals` != 0 (classic `DRLGLOGIC_BuildRoomCoordList` rooms).
    preset_logicals: BTreeSet<i64>,
    /// LvlTypes by LvlPrest `Dt1Mask` (the room DT1 list of a preset placement).
    pick: PickTables,
}

impl CollisionTables {
    pub fn load(source: &mut dyn AssetSource) -> Result<Self> {
        let excel = |source: &mut dyn AssetSource, n: &str| -> Result<ExcelTable> {
            ExcelTable::parse(read(source, &format!("data/global/excel/{n}"))?.bytes()).map_err(cerr)
        };
        let types = excel(source, "lvltypes.txt")?;
        let mut wild_files = HashMap::new();
        for row in &types.rows {
            let Ok(id) = field(row, "Id").trim().parse::<i32>() else { continue };
            let files = (1..=32).map(|i| format!("data/global/tiles/{}", norm(field(row, &format!("File {i}"))))).collect();
            wild_files.insert(id, files);
        }
        if !wild_files.contains_key(&super::floors::DEFAULT_LEVEL_TYPE) {
            return Err(cerr("lvltypes Id 2"));
        }
        let mut preset_files = HashMap::new();
        let mut preset_fill_blanks = BTreeSet::new();
        let mut preset_logicals = BTreeSet::new();
        for r in &excel(source, "lvlprest.txt")?.rows {
            let d = field(r, "Def");
            if d.is_empty() || !d.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let def = d.parse::<i64>().unwrap();
            preset_files.insert(def, (1..=6).map(|i| field(r, &format!("File{i}")).to_string()).collect());
            if field(r, "FillBlanks").trim().parse::<i64>().is_ok_and(|v| v != 0) {
                preset_fill_blanks.insert(def);
            }
            if field(r, "Logicals").trim().parse::<i64>().is_ok_and(|v| v != 0) {
                preset_logicals.insert(def);
            }
        }
        let pick = PickTables::load(source).map_err(|e| cerr(e.0))?;
        Ok(Self { wild_files, preset_files, preset_fill_blanks, preset_logicals, pick })
    }

    /// The room DT1 list of the placement: LvlTypes files by the LvlPrest `Dt1Mask`, then the fixed files (the DS1 header's tile files are not read).
    fn preset_libs(&self, placement: &Value, def: i64, level_id: i64, level_type: i64) -> Result<Vec<String>> {
        let (_, level_type) = self.pick.resolve_preset_level(placement, def, level_id, level_type);
        self.pick.room_dt1_list(level_type, def).map_err(|e| cerr(e.0))
    }

    /// AUTHORED: preset DS1 path from lvlprest `File{file_index+1}`.
    pub fn preset_ds1(&self, def: i64, file_index: i64) -> Option<String> {
        let f = self.preset_files.get(&def)?.get(usize::try_from(file_index).ok()?)?;
        if f.is_empty() || f == "0" {
            return None;
        }
        Some(format!("data/global/tiles/{}", norm(f)))
    }
    /// Lvlprest `Logicals` of `def` (SOURCE: lvlprest.txt column `Logicals`).
    pub fn preset_logicals(&self, def: i64) -> bool {
        self.preset_logicals.contains(&def)
    }
}

pub(super) struct PresetDs1 {
    pub(super) width: i64,
    pub(super) height: i64,
    /// (kind, index, values) in DS1 layer order.
    pub(super) layers: Vec<(LayerKind, usize, Vec<u32>)>,
    /// Source identity, as [`Dt1Library::sha256`].
    sha256: String,
}

/// Per-thread reader caching parsed original DT1/DS1 files (Arc, immutable).
pub struct CollisionReader<'a> {
    pub source: &'a mut dyn AssetSource,
    dt1: HashMap<String, Arc<Dt1Library>>,
    ds1: HashMap<String, Arc<PresetDs1>>,
}
impl<'a> CollisionReader<'a> {
    pub fn new(source: &'a mut dyn AssetSource) -> Self {
        Self { source, dt1: HashMap::new(), ds1: HashMap::new() }
    }
    pub fn dt1(&mut self, path: &str) -> Result<Arc<Dt1Library>> {
        if let Some(v) = self.dt1.get(path) {
            return Ok(v.clone());
        }
        let a = read(self.source, path)?;
        let tiles = parse_dt1_collision(a.bytes()).map_err(|e| cerr(format!("{path}: {e}")))?;
        let mut by_identity: HashMap<(i32, i32, i32), Vec<u32>> = HashMap::new();
        for t in &tiles {
            by_identity.entry((t.kind, t.style, t.sequence)).or_default().push(t.index);
        }
        // deps 1209 lh-srcid: the source identity (game-storage CKey; SHA-256 only for loose files), not a hash
        // of the DT1 on every gate build.
        let v = Arc::new(Dt1Library { tiles, sha256: a.identity_hex(), bytes: a.bytes().len(), by_identity });
        self.dt1.insert(path.to_string(), v.clone());
        Ok(v)
    }
    pub(super) fn ds1(&mut self, path: &str) -> Result<Arc<PresetDs1>> {
        if let Some(v) = self.ds1.get(path) {
            return Ok(v.clone());
        }
        let a = read(self.source, path)?;
        let d = Ds1::parse(a.bytes()).map_err(|e| cerr(format!("{path}: {e}")))?;
        let v = Arc::new(PresetDs1 {
            width: d.width as i64,
            height: d.height as i64,
            layers: d.layers.into_iter().map(|l| (l.kind, l.index, l.values)).collect(),
            sha256: a.identity_hex(), // deps 1209 lh-srcid: source identity, see `dt1`
        });
        self.ds1.insert(path.to_string(), v.clone());
        Ok(v)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Invariant,
    VariantDependent,
    Unresolved,
}

/// Record origin (`provenance` in `source-candidates.json`).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Provenance {
    GeneratedRoom { cell: [i64; 2], layer: &'static str },
    /// `sha256`: the preset DS1's source identity, as [`Dt1Library::sha256`].
    Preset { source: String, sha256: String, layer: &'static str, index: usize },
}

/// One source tile with its DT1 candidates (`records[]` in `source-candidates.json`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CollisionRecord {
    /// Joined-region tile (piece cells shifted by 8 * index).
    pub tile: [i64; 2],
    #[serde(rename = "type")]
    pub kind: i64,
    pub packed: u32,
    pub style: i64,
    pub sequence: i64,
    pub status: Status,
    pub flags: Option<[u8; 25]>,
    /// (library, DT1 tile index); the tile headers are in the reader's libraries.
    pub candidates: Vec<(String, u32)>,
    pub provenance: Provenance,
    /// variant: per sub-tile, the flags every candidate of a variant-dependent record agrees on (None where
    /// they differ). Not part of `source-candidates.json`; read only by [`open_agreed_cells`].
    #[serde(skip)]
    pub agreed: Option<[Option<u8>; 25]>,
}

/// One piece's BMCOL slice: `width x height` sub-tile cells whose top-left is
/// region sub-tile `origin` (`[320 * index, 0]` for 8x8-cell pieces).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PieceGate {
    pub origin: [i64; 2],
    pub width: u32,
    pub height: u32,
    pub flags: Vec<u8>,
    pub known: Vec<u8>,
}
impl PieceGate {
    /// Encode as a stand-alone BMCOL file.
    pub fn to_bmcol(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(16 + 2 * self.flags.len());
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&self.width.to_le_bytes());
        b.extend_from_slice(&self.height.to_le_bytes());
        b.extend_from_slice(&self.flags);
        b.extend_from_slice(&self.known);
        b
    }
    pub fn known_count(&self) -> usize {
        self.known.iter().filter(|&&k| k != 0).count()
    }
    /// Known cells with a source wall/no-player bit (`flags & 9`), as the region summary.
    pub fn blocked_known(&self) -> usize {
        self.known.iter().zip(&self.flags).filter(|&(&k, &f)| k != 0 && f & 9 != 0).count()
    }
}

/// Join horizontally adjacent piece gates (left to right, equal height) into one
/// BMCOL file; pieces 0..4 reproduce region-5 `collision/static-gate.bin`.
pub fn join_bmcol(gates: &[PieceGate]) -> Result<Vec<u8>> {
    let first = gates.first().ok_or_else(|| cerr("no gates"))?;
    let h = first.height as usize;
    let mut x = first.origin[0];
    for g in gates {
        if g.height as usize != h || g.origin != [x, first.origin[1]] {
            return Err(cerr(format!("gate at {:?} is not adjacent / equal height", g.origin)));
        }
        x += g.width as i64;
    }
    let w: usize = gates.iter().map(|g| g.width as usize).sum();
    let mut b = Vec::with_capacity(16 + 2 * w * h);
    b.extend_from_slice(MAGIC);
    b.extend_from_slice(&(w as u32).to_le_bytes());
    b.extend_from_slice(&(h as u32).to_le_bytes());
    for plane in 0..2 {
        for z in 0..h {
            for g in gates {
                let gw = g.width as usize;
                let src = if plane == 0 { &g.flags } else { &g.known };
                b.extend_from_slice(&src[z * gw..(z + 1) * gw]);
            }
        }
    }
    Ok(b)
}

/// Step K output for one piece.
#[derive(Clone, Debug, Default)]
pub struct PieceCollision {
    pub records: Vec<CollisionRecord>,
    /// `{"reason": "DS1 not in catalogue", "placement": ...}`.
    pub gaps: Vec<Value>,
    /// DT1 libraries loaded for this piece (path -> (source identity as [`Dt1Library::sha256`], bytes)), the receipts.
    pub receipts: BTreeMap<String, (String, usize)>,
    pub gate: Option<PieceGate>,
    /// The type-4 partner records of the type-3 walls. Kept apart from
    /// `records` (`source-candidates.json` and the from_window_sources gate have none); read by the gate under the classic rules.
    pub wall3_partners: Vec<CollisionRecord>,
    /// The blank floor records of the floor-less cells of FillBlanks
    /// presets. Only the resolved, walk-blocking Arcane void can supply
    /// coverage on its own. All other fills only contribute flags.
    pub blank_fills: Vec<CollisionRecord>,
}
impl PieceCollision {
    pub fn statuses(&self) -> BTreeMap<Status, usize> {
        let mut m = BTreeMap::new();
        for r in &self.records {
            *m.entry(r.status).or_insert(0) += 1;
        }
        m
    }
}

fn int(v: &Value, what: &str) -> Result<i64> {
    v.as_i64().ok_or_else(|| cerr(format!("layout {what}")))
}

struct Builder<'r, 'a> {
    reader: &'r mut CollisionReader<'a>,
    out: PieceCollision,
}
impl Builder<'_, '_> {
    /// A wall record and, for a type-3 wall, its type-4 partner ([`wall3_partner_on`]). A
    /// partner without a DT1 tile of that key is a recorded gap (the original falls back to a type-10 tile there,
    /// UNRESOLVED here) and adds nothing.
    fn wall(&mut self, tile: [i64; 2], kind: i64, value: u32, libs: &[String], provenance: impl Fn() -> Provenance) -> Result<()> {
        self.tile(tile, kind, value, libs, &provenance)?;
        if kind != 3 || !wall3_partner_on() {
            return Ok(());
        }
        let before = self.out.records.len();
        self.tile(tile, 4, value, libs, &provenance)?;
        if self.out.records.len() > before {
            let r = self.out.records.pop().expect("the partner record");
            if r.status == Status::Unresolved {
                self.out.gaps.push(json!({"reason": "type-3 wall without a type-4 partner tile", "tile": tile, "style": r.style, "sequence": r.sequence}));
            } else {
                self.out.wall3_partners.push(r);
            }
        }
        Ok(())
    }
    /// The blank floor of a first-floor-layer cell `raw` without the floor
    /// bit. Its record carries the blank key, the cell's bits 16 and 17 (the original keeps the cell's flags for
    /// the tile data), bit 31 (hidden) and the floor bit. Candidates: the preset's libraries, then `Blank.dt1`.
    fn blank_fill(&mut self, tile: [i64; 2], level: i64, raw: u32, libs: &[String], provenance: impl FnOnce() -> Provenance) -> Result<()> {
        let mut with_blank = libs.to_vec();
        if !with_blank.iter().any(|l| l == BLANK_DT1) {
            with_blank.push(BLANK_DT1.to_string());
        }
        let before = self.out.records.len();
        self.tile(tile, 0, blank_floor_key(level) | raw & (GATE_REJECT_BIT | FILL_LOS_BIT) | 0x8000_0002, &with_blank, provenance)?;
        if self.out.records.len() > before {
            let r = self.out.records.pop().expect("the blank floor record");
            if r.status == Status::Unresolved {
                self.out.gaps.push(json!({"reason": "blank floor without a DT1 tile", "tile": tile}));
            } else {
                self.out.blank_fills.push(r);
            }
        }
        Ok(())
    }
    fn tile(&mut self, tile: [i64; 2], kind: i64, value: u32, libs: &[String], provenance: impl FnOnce() -> Provenance) -> Result<()> {
        if value & 255 == 0 {
            return Ok(());
        }
        let (style, sequence) = ((value >> 20 & 63) as i64, (value >> 8 & 255) as i64);
        let key = (kind as i32, style as i32, sequence as i32);
        // PickTile's candidate buffer: libraries in list order, tiles newest first, at most 40.
        let mut candidates: Vec<(String, u32)> = Vec::new();
        let mut buffer: Vec<(i32, [u8; 25])> = Vec::new();
        for name in libs {
            let lib = self.reader.dt1(name)?;
            self.out.receipts.entry(name.clone()).or_insert_with(|| (lib.sha256.clone(), lib.bytes));
            for &i in lib.by_identity.get(&key).map(|v| v.as_slice()).unwrap_or(&[]).iter().rev() {
                if candidates.len() == MAX_CANDIDATES {
                    break;
                }
                let t = &lib.tiles[i as usize];
                buffer.push((t.rarity, t.flags));
                candidates.push((name.clone(), i));
            }
        }
        let distinct: BTreeSet<[u8; 25]> = reachable_candidates(&buffer)?.collect();
        let status = match distinct.len() {
            0 => Status::Unresolved,
            1 => Status::Invariant,
            _ => Status::VariantDependent,
        };
        // `D2R_COLLISION_TILE_TRACE=x,y` (joined-region tile) prints the tile's records.
        if tile_trace() == Some(tile) {
            eprintln!("collision tile {tile:?}: type {kind} packed {value:#010x} style {style} sequence {sequence} {status:?}, {} candidates", candidates.len());
            for (name, i) in &candidates {
                let lib = self.reader.dt1(name)?;
                let t = &lib.tiles[*i as usize];
                eprintln!("  {name} #{i} rarity {} flags {:02x?}", t.rarity, t.flags);
            }
        }
        // variant: whichever candidate the room picks, a sub-tile on which all candidates agree has that value.
        let agreed = (distinct.len() > 1).then(|| {
            let first = *distinct.iter().next().expect("two or more candidates");
            std::array::from_fn(|k| distinct.iter().all(|f| f[k] == first[k]).then_some(first[k]))
        });
        self.out.records.push(CollisionRecord {
            tile,
            kind,
            packed: value,
            style,
            sequence,
            status,
            flags: if distinct.len() == 1 { distinct.first().copied() } else { None },
            candidates,
            provenance: provenance(),
            agreed,
        });
        Ok(())
    }
}

/// Step K for one piece. `layout` is the piece-local generator JSON
/// (`PieceRecord::layout`), `index` the piece index and `floors` its step F output
/// (generated-room `dt1Mask`). Record tiles are joined-region tiles; the gate covers
/// the piece's `gridWidth*40 x gridHeight*40` sub-tile cells.
pub fn piece_collision(
    layout: &Value,
    index: i64,
    floors: &PieceFloors,
    tables: &CollisionTables,
    reader: &mut CollisionReader,
) -> Result<PieceCollision> {
    let joined = join_piece(layout, index);
    let masks: HashMap<[i64; 2], u32> = floors.interior_rooms.iter().map(|r| (r.cell, r.dt1_mask)).collect();
    let mut b = Builder { reader, out: PieceCollision::default() };
    let empty = Vec::new();
    let level_id = joined["levelId"].as_i64().unwrap_or(0);
    let level_type = super::floors::layout_level_type(&joined).map_err(|e| cerr(e.to_string()))?;
    for r in joined["interiorRooms"].as_array().unwrap_or(&empty) {
        let cell = [int(&r["x"], "room x")?, int(&r["y"], "room y")?];
        let mask = *masks.get(&cell).ok_or_else(|| cerr(format!("no step F dt1Mask for room {cell:?}")))?;
        // Step F mask bits index this level type's files. Presets resolve their own type below.
        let files = tables.wild_files.get(&level_type).ok_or_else(|| cerr(format!("lvltypes has no Id {level_type}")))?;
        let libs: Vec<String> = (0..32).filter(|i| mask >> i & 1 != 0).map(|i| files[i].clone()).collect();
        let arr = |n: &str| r[n].as_array().ok_or_else(|| cerr(format!("room {n}")));
        let (floor, wall, types) = (arr("floor")?, arr("wall")?, arr("tileType")?);
        let at = |a: &Vec<Value>, i: usize| a.get(i).and_then(Value::as_u64).ok_or_else(|| cerr("room array value"));
        for z in 0..8i64 {
            for x in 0..8i64 {
                let i = (z * 9 + x) as usize;
                let o = super::layout::cell_tile_origin(cell);
                let tile = [o[0] + x, o[1] + z];
                b.tile(tile, 0, at(floor, i)? as u32, &libs, || Provenance::GeneratedRoom { cell, layer: "floor" })?;
                b.wall(tile, at(types, i)? as i64, at(wall, i)? as u32, &libs, || Provenance::GeneratedRoom { cell, layer: "wall" })?;
            }
        }
        // The room's own tile build (`special_tiles::annotate_generated_rooms`, room-local
        // `variantTilePicks1150`) gives a variant floor record the picked tile's sub-tile flags, as for presets.
        let o = super::layout::cell_tile_origin(cell);
        for pk in r.get("variantTilePicks1150").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
            let tile = [o[0] + int(&pk["tile"][0], "pick x")?, o[1] + int(&pk["tile"][1], "pick y")?];
            apply_tile_pick(&mut b, tile, pk, &format!("generated room {cell:?}"), |p| {
                matches!(p, Provenance::GeneratedRoom { cell: c, layer: "floor" } if *c == cell)
            })?;
        }
    }
    for p in joined["tiles"].as_array().unwrap_or(&empty) {
        let (def, fi) = (int(&p["def"], "def")?, int(&p["fileIndex"], "fileIndex")?);
        let [px, py] = super::layout::layout_tile_origin(p).ok_or_else(|| cerr("tile origin"))?;
        let Some(path) = tables.preset_ds1(def, fi) else {
            b.out.gaps.push(json!({"reason": "DS1 not in catalogue", "placement": p}));
            continue;
        };
        let info = b.reader.ds1(&path)?;
        let libs = tables.preset_libs(p, def, level_id, i64::from(level_type))?;
        let (w, h) = (info.width, info.height);
        let owner = p["levelId"].as_i64().unwrap_or_else(|| layout["levelId"].as_i64().unwrap_or(0));
        let summit_exit = owner == 120 && def == 1089
            && path == "data/global/tiles/expansion/mountaintop/mtntop.ds1"
            && tables.pick.unlit_warp(owner, 0) == Some(79);
        let fill_blanks = tables.preset_fill_blanks.contains(&def) && blank_fill_on();
        let first_floor = info.layers.iter().find(|l| l.0 == LayerKind::Floor).map(|l| l.1);
        for (kind, idx, values) in &info.layers {
            let orientation = match kind {
                LayerKind::Floor => None,
                LayerKind::Wall if idx % 2 == 0 => Some(
                    info.layers
                        .iter()
                        .find(|l| l.0 == LayerKind::Wall && l.1 == idx + 1)
                        .map(|l| &l.2)
                        .ok_or_else(|| cerr(format!("{path}: wall {idx} lacks orientation")))?,
                ),
                _ => continue,
            };
            let layer = if orientation.is_some() { "wall" } else { "floor" };
            for z in 0..h - 1 {
                for x in 0..w - 1 {
                    let i = (z * w + x) as usize;
                    let ty = orientation.map_or(0, |o| o[i] as i64);
                    let provenance = || Provenance::Preset { source: path.clone(), sha256: info.sha256.clone(), layer, index: *idx };
                    if orientation.is_some() {
                        let before = b.out.records.len();
                        b.wall([px + x, py + z], ty, values[i], &libs, provenance)?;
                        // Arreat Summit's hidden exit creates a warp without a wall or lit floors.
                        // Keep any real DT1 match. Otherwise the entrance and floor alone contribute.
                        if summit_exit && *idx == 2 && ty == 10 && values[i] == 0x8000_1781
                            && matches!(&b.out.records[before..], [r] if r.status == Status::Unresolved && r.candidates.is_empty()) {
                            b.out.records.pop();
                        }
                    } else {
                        b.tile([px + x, py + z], ty, values[i], &libs, provenance)?;
                        // The blank floor of a first-floor-layer cell without the floor bit
                        if fill_blanks && first_floor == Some(*idx) && values[i] & 0x2 == 0 {
                            b.blank_fill([px + x, py + z], owner, values[i], &libs, provenance)?;
                        }
                    }
                }
            }
        }
        // The generator's pick of a preset floor cell (`specialTilePicks`, written by
        // `special_tiles`: preset-local tile, floor layer, DT1 library and tile index; the same
        // pick places the HD special preset in assembly) gives the floor record of that layer the
        // picked tile's own sub-tile flags. Both lookups use the masked room libraries. Without a pick
        // the record stays as it was (a variant-dependent tile keeps its 25 cells unknown, closed).
        // pick: `variantTilePicks1150` (collision-only picks of variant cells without an HD special preset,
        // xrock) the same way.
        let special = p.get("specialTilePicks").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]);
        let variant = p.get("variantTilePicks1150").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]);
        for pk in special.iter().chain(variant) {
            let summit = pk["via"] == super::special_tiles::SUMMIT_FALLBACK;
            if summit || pk["via"] == super::special_tiles::FARM_FALLBACK {
                let valid = if summit {
                    super::special_tiles::summit_source(owner, def, &path) && pk["layer"] == 2
                } else {
                    super::special_tiles::farm_source(owner, def, &path)
                };
                if !valid || pk["collisionOnly"] != true {
                    continue;
                }
            }
            let tile = [px + int(&pk["tile"][0], "pick x")?, py + int(&pk["tile"][1], "pick y")?];
            let layer = pk["layer"].as_u64().unwrap_or(0) as usize;
            let target = if summit { "wall" } else { "floor" };
            apply_tile_pick(&mut b, tile, pk, &path, |p| {
                matches!(p, Provenance::Preset { layer: kind, index, .. } if *kind == target && *index == layer)
            })?;
        }
    }
    let mut out = b.out;
    out.gate = Some(gate(&out.records, [&out.wall3_partners, &out.blank_fills], index, layout, false, unwalkable_wall_on())?);
    Ok(out)
}

/// The gate of `c` (piece `index` of `layout`, the arguments of [`piece_collision`]) with the bit-17
/// rule given explicitly (`unwalkable_wall` false = the from_window_sources rule), without the variant agreed cells.
/// For tests that compare both rules in one process.
pub fn piece_gate(c: &PieceCollision, index: i64, layout: &Value, unwalkable_wall: bool) -> Result<PieceGate> {
    gate(&c.records, [&c.wall3_partners, &c.blank_fills], index, layout, false, unwalkable_wall)
}

/// stone / pick / genpick: a generator pick (`dt1` library, DT1 tile `index`) gives the newest type-0
/// record at `tile` whose provenance passes `is_record` the picked tile's own sub-tile flags. A pick that names no
/// DT1 tile, has another key or matches no record is a recorded gap.
fn apply_tile_pick(b: &mut Builder<'_, '_>, tile: [i64; 2], pk: &Value, source: &str, is_record: impl Fn(&Provenance) -> bool) -> Result<()> {
    let lib = norm(pk["dt1"].as_str().unwrap_or(""));
    let idx = int(&pk["index"], "pick index")?;
    let lib_tile = u32::try_from(idx).ok().and_then(|i| {
        let l = b.reader.dt1(&lib).ok()?;
        l.tiles.get(i as usize).filter(|t| t.index == i).map(|t| (t.kind, t.style, t.sequence, t.flags))
    });
    let Some((kind, style, sequence, flags)) = lib_tile else {
        b.out.gaps.push(json!({"reason": "special tile pick names no DT1 tile", "pick": pk, "source": source}));
        return Ok(());
    };
    let found = b.out.records.iter_mut().rev().find(|r| r.tile == tile && r.kind == 0 && is_record(&r.provenance));
    match found {
        Some(r) if pk["via"] == super::special_tiles::SUMMIT_FALLBACK => {
            // A real DS1 candidate always wins. The supporting wall, its partner
            // and the floor keep their own records and collision bits.
            if r.status == Status::Unresolved && r.candidates.is_empty()
                && r.packed == super::special_tiles::SUMMIT_MARKER
                && matches!(&r.provenance, Provenance::Preset { source: path, layer: "wall", index: 2, .. } if path == source)
                && (kind, style, sequence) == (10, 0, 0)
                && lib == "data/global/tiles/act1/barracks/warp.dt1" && flags == [0; 25] {
                r.flags = Some(flags);
                r.status = Status::Invariant;
                r.candidates = vec![(lib, idx as u32)];
            }
        }
        Some(r) if pk["via"] != super::special_tiles::FARM_FALLBACK
            && (i64::from(kind), i64::from(style), i64::from(sequence)) == (0, r.style, r.sequence) => {
            r.flags = Some(flags);
            r.status = Status::Invariant;
            r.candidates = vec![(lib, idx as u32)];
        }
        Some(r) if pk["via"] == super::special_tiles::FARM_FALLBACK
            && (kind, style, sequence) == (10, 0, 0)
            && lib == "data/global/tiles/act1/barracks/warp.dt1"
            && flags == [0; 25]
            && super::special_tiles::farm_overlay(r.packed)
            && r.status == Status::Unresolved && r.candidates.is_empty()
            && matches!(&r.provenance, Provenance::Preset { source: path, layer: "floor", index: 1, .. } if path == source) => {
            // The room mask omits the overlay. Only a verified collision pick can resolve it.
            r.status = Status::Invariant;
            r.flags = Some(flags);
            r.candidates = vec![(lib, idx as u32)];
        }
        Some(_) => b.out.gaps.push(json!({"reason": "special tile pick has another key than the floor record", "pick": pk, "source": source})),
        None => b.out.gaps.push(json!({"reason": "special tile pick matches no floor record", "pick": pk, "source": source})),
    }
    Ok(())
}

/// variant off switch: `D2R_AGREED_CELLS=0` keeps every variant-dependent tile closed (the from_window_sources gate).
pub const AGREED_CELLS_ENV: &str = "D2R_AGREED_CELLS";

/// variant: the agreed cells are opened (`D2R_AGREED_CELLS` not `0`).
pub fn agreed_cells_on() -> bool {
    std::env::var(AGREED_CELLS_ENV).map_or(true, |v| v.trim() != "0")
}

/// variant: rebuild the gate of `c` (piece `index` of `layout`, the arguments of [`piece_collision`]) so that a
/// variant-dependent record (no pick: generated rooms, presets without HD `specialTiles` such as `xrock.ds1`)
/// is known on the sub-tiles where all of its DT1 candidates carry the same flags, with those flags. The other
/// sub-tiles of the record stay unknown (closed). SOURCE-sound for any pick, since every candidate gives the same
/// value there; the pick itself stays UNRESOLVED. [`piece_collision`] keeps the from_window_sources gate (byte parity).
/// Returns the sub-tiles that became known.
pub fn open_agreed_cells(c: &mut PieceCollision, index: i64, layout: &Value) -> Result<usize> {
    let before = c.gate.as_ref().map_or(0, PieceGate::known_count);
    let g = gate(&c.records, [&c.wall3_partners, &c.blank_fills], index, layout, true, unwalkable_wall_on())?;
    let after = g.known_count();
    c.gate = Some(g);
    Ok(after.saturating_sub(before))
}

/// The from_window_sources host navigation gate over one piece's records (`agreed`: variant, see
/// [`open_agreed_cells`]; `unwalkable_wall`: bmcol bit-17 rule, false = from_window_sources).
fn gate(records: &[CollisionRecord], classic_extra: [&Vec<CollisionRecord>; 2], index: i64, layout: &Value, agreed: bool, unwalkable_wall: bool) -> Result<PieceGate> {
    let gw = int(&layout["gridWidth"], "gridWidth")?;
    let gh = int(&layout["gridHeight"], "gridHeight")?;
    let (tw, th) = (gw * 8, gh * 8);
    let (w, h) = (tw * SUBTILES_PER_TILE, th * SUBTILES_PER_TILE);
    let x0 = index * tw;
    let mut flags = vec![0u8; (w * h) as usize];
    let mut known = vec![0u8; (w * h) as usize];
    let base = |r: &CollisionRecord| -> Result<usize> {
        let (lx, lz) = (r.tile[0] - x0, r.tile[1]);
        if !(0..tw).contains(&lx) || !(0..th).contains(&lz) {
            // The region writer would touch a neighbouring piece; never seen in from_window_sources.
            return Err(cerr(format!("record tile {:?} outside piece {index}", r.tile)));
        }
        Ok((lz * SUBTILES_PER_TILE * w + lx * SUBTILES_PER_TILE) as usize)
    };
    // A resolved Arcane void is a real floor for line tests. Missing data
    // must still block a line. Seed coverage before merging records so any
    // unresolved layer at the same tile can still invalidate the cell.
    let [_, blank_fills] = classic_extra;
    let arcane_voids = blank_fills.iter().filter(|r| {
        unwalkable_wall && r.kind == 0 && r.style == 30 && r.sequence == 1
            && r.status == Status::Invariant
            && r.flags.is_some_and(|cells| cells.iter().all(|f| f & UNWALKABLE_FLAGS != 0))
    });
    for r in records.iter().filter(|r| r.kind == 0).chain(arcane_voids) {
        let o = base(r)?;
        for z in 0..5 {
            known[o + z * w as usize..][..5].fill(1);
        }
    }
    for r in records.iter().chain(classic_extra.into_iter().flatten().filter(|_| unwalkable_wall)) {
        let o = base(r)?;
        let unwalkable = r.packed & GATE_REJECT_BIT != 0;
        let rejected = unwalkable && !unwalkable_wall;
        let valid = r.status == Status::Invariant && !rejected;
        let agreed = if agreed && r.status == Status::VariantDependent && !rejected { r.agreed } else { None };
        // bmcol, SOURCE classic InitTileData: the packed bits add their mask bits to all 25 sub-tiles.
        let extra = if r.packed & FILL_LOS_BIT != 0 { FILL_LOS_FLAGS } else { 0 } | if unwalkable && unwalkable_wall { UNWALKABLE_FLAGS } else { 0 };
        for z in 0..5 {
            for x in 0..5 {
                let i = o + z * w as usize + x;
                match (valid, r.flags, agreed.and_then(|a| a[z * 5 + x])) {
                    (true, Some(f), _) => flags[i] |= f[z * 5 + x],
                    (false, _, Some(v)) => flags[i] |= v,
                    _ => known[i] = 0,
                }
                flags[i] |= extra;
            }
        }
    }
    Ok(PieceGate { origin: [x0 * SUBTILES_PER_TILE, 0], width: w as u32, height: h as u32, flags, known })
}

#[cfg(test)]
mod source_identity_tests {
    use super::*;
    use d2r_assets::source::{AssetBytes, IDENTITY_CKEY_PREFIX};

    /// Serves one held handle (clones share its memoised SHA-256, so the test sees any hash).
    struct One(AssetBytes);
    impl AssetSource for One {
        fn read(&mut self, _: &str) -> d2r_assets::Result<AssetBytes> {
            Ok(self.0.clone())
        }
    }

    /// Smallest DT1 7.6 file: header only, no tiles.
    fn empty_dt1() -> Vec<u8> {
        let mut b = vec![0u8; 276];
        b[0..4].copy_from_slice(&7u32.to_le_bytes());
        b[4..8].copy_from_slice(&6u32.to_le_bytes());
        b[272..276].copy_from_slice(&276u32.to_le_bytes());
        b
    }

    /// deps 1209 lh-srcid (CPU test): a DT1 served by the game storage (with its CKey) is identified by
    /// the key in the receipts and is not hashed; a loose file keeps the SHA-256 hex.
    #[test]
    fn dt1_identity_is_the_ckey_without_hashing() {
        let key = [0x5au8; 16];
        let held = AssetBytes::new("data/global/tiles/t.dt1", empty_dt1()).with_content_key(key);
        let mut src = One(held.clone());
        let lib = CollisionReader::new(&mut src).dt1("data/global/tiles/t.dt1").unwrap();
        assert_eq!(lib.sha256, format!("{IDENTITY_CKEY_PREFIX}{}", "5a".repeat(16)));
        assert_eq!(lib.bytes, 276);
        assert_eq!(held.sha256_if_computed(), None, "gate build did not hash the DT1");

        let loose = AssetBytes::new("data/global/tiles/t.dt1", empty_dt1());
        let mut src = One(loose.clone());
        let lib = CollisionReader::new(&mut src).dt1("data/global/tiles/t.dt1").unwrap();
        assert_eq!(lib.sha256, loose.sha256_hex());
        assert_eq!(lib.sha256.len(), 64);
    }

    /// Serves files by path (no game storage).
    struct Files(HashMap<String, Vec<u8>>);
    impl AssetSource for Files {
        fn read(&mut self, name: &str) -> d2r_assets::Result<AssetBytes> {
            match self.0.get(name) {
                Some(b) => Ok(AssetBytes::new(name, b.clone())),
                None => Err(d2r_assets::Error(format!("no file {name}"))),
            }
        }
    }

    /// A DT1 7.6 file with one tile per `(kind, style, sequence, rarity, flag)`, all 25 sub-tiles carrying `flag`.
    fn dt1_with_tiles(tiles: &[(u32, u32, u32, i32, u8)]) -> Vec<u8> {
        let mut b = empty_dt1();
        b[268..272].copy_from_slice(&(tiles.len() as u32).to_le_bytes());
        for &(kind, style, sequence, rarity, flag) in tiles {
            let mut tile = vec![0u8; 96];
            tile[20..24].copy_from_slice(&kind.to_le_bytes());
            tile[24..28].copy_from_slice(&style.to_le_bytes());
            tile[28..32].copy_from_slice(&sequence.to_le_bytes());
            tile[32..36].copy_from_slice(&rarity.to_le_bytes());
            tile[40..65].fill(flag);
            b.extend(tile);
        }
        b
    }

    /// A v18 DS1 of 2x2 tiles whose single floor layer holds `cell` at (0, 0).
    fn ds1_floor_cell(files: &[&str], cell: u32) -> Vec<u8> {
        let mut b = Vec::new();
        for w in [18u32, 1, 1, 0, 0, files.len() as u32] {
            b.extend_from_slice(&w.to_le_bytes());
        }
        for f in files {
            b.extend_from_slice(f.as_bytes());
            b.push(0);
        }
        for w in [0u32, 1, cell, 0, 0, 0, 0, 0, 0, 0, 0] {
            b.extend_from_slice(&w.to_le_bytes());
        }
        b
    }

    const CAVE_A: &str = "data/global/tiles/cave/a.dt1";
    const CAVE_B: &str = "data/global/tiles/cave/b.dt1";
    const CAVE_C: &str = "data/global/tiles/cave/c.dt1";

    /// Collision of a 1x1 preset (Def 9, Dt1Mask 6 = LvlTypes 7 files 2 and 3, DS1 header listing `header`) whose floor cell has
    /// key (0, 3, 5); `cave/b.dt1` and `cave/c.dt1` hold `b` and `c`.
    fn try_preset_collision(header: &str, b: &[u8], c: &[u8]) -> Result<PieceCollision> {
        let table = |s: &str| s.as_bytes().to_vec();
        let mut files = HashMap::new();
        files.insert(
            "data/global/excel/lvltypes.txt".to_string(),
            table("Id\tFile 1\tFile 2\tFile 3\n2\twild1.dt1\twild2.dt1\twild3.dt1\n7\tcave\\a.dt1\tcave\\b.dt1\tcave\\c.dt1\n"),
        );
        files.insert("data/global/excel/lvlprest.txt".to_string(), table("Def\tDt1Mask\tFile1\n9\t6\tp.ds1\n"));
        files.insert("data/global/excel/levels.txt".to_string(), table("Id\tLevelType\n0\t0\n40\t7\n"));
        files.insert("data/global/excel/lvlwarp.txt".to_string(), table("Id\tLitVersion\n"));
        // style 3 sequence 5 floor: packed style << 20 | sequence << 8 | low byte
        files.insert("data/global/tiles/p.ds1".to_string(), ds1_floor_cell(&[header], 3 << 20 | 5 << 8 | 1));
        files.insert(CAVE_A.to_string(), empty_dt1());
        files.insert(CAVE_B.to_string(), b.to_vec());
        files.insert(CAVE_C.to_string(), c.to_vec());
        for fixed in ["act1/outdoors/blank.dt1", "act1/barracks/inviswal.dt1", "act1/barracks/warp.dt1"] {
            files.insert(format!("data/global/tiles/{fixed}"), empty_dt1());
        }
        let mut src = Files(files);
        let tables = CollisionTables::load(&mut src).unwrap();
        let layout = json!({"gridWidth": 1, "gridHeight": 1, "levelId": 40, "tiles": [{"def": 9, "fileIndex": 0, "x": 0, "y": 0}]});
        piece_collision(&layout, 0, &PieceFloors::default(), &tables, &mut CollisionReader::new(&mut src))
    }

    #[test]
    #[ignore = "requires installed game files, default picks and stock 95032 tables, run alone"]
    fn installed_generated_room_floor_sources_and_walk_cells() {
        use crate::generation::{
            assembly::PresetFiles,
            floors::{FloorReader, FloorTables, piece_floors},
            seed_pairing::UserSeed,
            seed_world::{PlanOptions, SeedGenerator},
            special_tiles,
            world::ORIGIN_TILE,
        };
        let files = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
        let mut generator = SeedGenerator::open(files.mirror()).unwrap();
        let tables = CollisionTables::load(&mut src).unwrap();
        let floors = FloorTables::load(&mut src).unwrap();
        let rows = src.read("data/global/excel/lvlprest.txt").unwrap();
        let presets = PresetFiles::from_lvlprest_txt(&String::from_utf8_lossy(rows.bytes())).unwrap();
        assert!(special_tiles::enabled() && special_tiles::variant_picks_on());
        for (level, ty, mask, style, path, count) in [
            (2, 2, 0x44103, 0, "data/global/tiles/act1/town/floor.dt1", 12),
            (117, 31, 0x380433, 6, "data/global/tiles/expansion/siege/snow.dt1", 19),
        ] {
            let plan = generator.level_plan(UserSeed::CommandLine(3101), 0, level, &PlanOptions::default()).unwrap().plan;
            let mut layout = serde_json::to_value(plan.to_layout(generator.tables()).unwrap()).unwrap();
            assert_eq!(crate::generation::floors::layout_level_type(&layout).unwrap(), ty);
            let report = special_tiles::annotate_layout_from(&mut layout, &presets, &mut src).unwrap();
            assert!(report.generated_rooms > 0, "{:?}", report.skipped);
            let step = piece_floors(&layout, 0, ORIGIN_TILE, &floors, &mut FloorReader::new(&mut src)).unwrap();
            assert!(step.interior_rooms.len() > 1);
            let piece = piece_collision(&layout, 0, &step, &tables, &mut CollisionReader::new(&mut src)).unwrap();
            let gate = piece.gate.as_ref().unwrap();
            let mut witnesses = 0;
            for r in &piece.records {
                let Provenance::GeneratedRoom { cell, layer: "floor" } = &r.provenance else { continue };
                if (r.style, r.sequence) != (style, 0) || r.packed & GATE_REJECT_BIT != 0 {
                    continue;
                }
                let room = step.interior_rooms.iter().find(|room| room.cell == *cell).unwrap();
                if room.dt1_mask != mask {
                    continue;
                }
                // A variant pick replaces candidates with a singleton. Check the original list.
                assert_eq!(r.candidates.len(), count, "level {level}, tile {:?}", r.tile);
                assert!(r.candidates.iter().all(|(name, _)| name == path));
                assert_eq!(r.flags, Some([0; 25]));
                let [x, z] = r.tile.map(|v| v as usize * 5);
                if (z..z + 5).all(|row| (x..x + 5).all(|col| {
                    let i = row * gate.width as usize + col;
                    gate.known[i] == 1 && gate.flags[i] & 9 == 0
                })) {
                    witnesses += 1;
                }
            }
            assert!(witnesses > 0, "no fully open base-mask floor for level {level}");
        }
    }

    fn preset_collision(header: &str, b: &[u8], c: &[u8]) -> PieceCollision {
        try_preset_collision(header, b, c).unwrap()
    }

    fn lib_tile(lib: &str, index: u32) -> (String, u32) {
        (lib.to_string(), index)
    }

    fn generated_files() -> Files {
        Files(HashMap::from([
            ("data/global/excel/lvltypes.txt".into(), concat!(
                "Id\tFile 1\tFile 32\n",
                "2\tAct1/Grass.dt1\tunused.dt1\n",
                "bad\tmissing.dt1\tunused.dt1\n",
                "31\told.dt1\tunused.dt1\n",
                " 31 \tExpansion\\Snow.dt1\tIce.dt1\n",
            ).as_bytes().to_vec()),
            ("data/global/excel/lvlprest.txt".into(), b"Def\tDt1Mask\tFile1\n".to_vec()),
            ("data/global/excel/levels.txt".into(), b"Id\tLevelType\n40\t2\n".to_vec()),
            ("data/global/excel/lvlwarp.txt".into(), b"Id\tLitVersion\n".to_vec()),
            ("data/global/tiles/act1/grass.dt1".into(), dt1_with_tiles(&[(0, 0, 0, 1, 0)])),
            ("data/global/tiles/expansion/snow.dt1".into(), dt1_with_tiles(&[
                (0, 6, 0, 1, 0), (0, 0, 0, 1, 1), (1, 6, 0, 1, 8),
            ])),
            ("data/global/tiles/ice.dt1".into(), dt1_with_tiles(&[(0, 6, 0, 1, 8)])),
        ]))
    }

    fn generated_piece(
        tables: &CollisionTables,
        reader: &mut CollisionReader,
        level_type: Option<Value>,
        mask: u32,
        floor: u32,
        wall: u32,
    ) -> Result<PieceCollision> {
        // Piece one starts eight cells to the right. Step F already uses joined cells.
        let mut layout = json!({
            "gridWidth": 8, "gridHeight": 1, "levelId": 40,
            "interiorRooms": [{
                "x": 0, "y": 0, "floor": vec![floor; 81],
                "wall": vec![wall; 81], "tileType": vec![1; 81],
            }],
        });
        if let Some(t) = level_type {
            layout["levelType"] = t;
        }
        let floors = PieceFloors {
            interior_rooms: vec![super::super::floors::InteriorRoom {
                cell: [8, 0], absolute_room: [8, 0], init_seed: 0, dt1_mask: mask, floors: Vec::new(),
            }],
            ..Default::default()
        };
        piece_collision(&layout, 1, &floors, tables, reader)
    }

    #[test]
    fn generated_room_uses_its_level_type_for_floors_and_walls() {
        let mut src = generated_files();
        let tables = CollisionTables::load(&mut src).unwrap();
        let mut reader = CollisionReader::new(&mut src);
        let mut sample = |ty, mask, floor, wall| {
            let piece = generated_piece(&tables, &mut reader, ty, mask, floor, wall).unwrap();
            let gate = piece.gate.unwrap();
            assert_eq!(gate.origin, [320, 0]);
            (gate.known_count(), gate.blocked_known())
        };
        let snow = 0x60_00c2;
        let grass = 0xc2;
        let cells = 40 * 40;
        assert_eq!(sample(Some(json!(31)), 1, snow, 0), (cells, 0));
        assert_eq!(sample(Some(json!(2)), 1, snow, 0), (0, 0));
        assert_eq!(sample(None, 1, grass, 0), (cells, 0));
        assert_eq!(sample(Some(Value::Null), 1, grass, 0), (cells, 0));
        assert_eq!(sample(Some(json!(31)), 1, grass, 0), (cells, cells));
        assert_eq!(sample(Some(json!(31)), 1, snow, snow), (cells, cells));
        assert_eq!(sample(Some(json!(31)), 1 << 31, snow, 0), (cells, cells));
        assert_eq!(sample(Some(json!(31)), 0, snow, 0), (0, 0));
        let both = generated_piece(&tables, &mut reader, Some(json!(31)), 0x8000_0001, snow, 0).unwrap();
        assert_eq!(both.records[0].candidates, [
            lib_tile("data/global/tiles/expansion/snow.dt1", 0),
            lib_tile("data/global/tiles/ice.dt1", 0),
        ]);
    }

    #[test]
    fn generated_room_rejects_bad_types_without_substituting_grass() {
        let mut src = generated_files();
        let tables = CollisionTables::load(&mut src).unwrap();
        let mut reader = CollisionReader::new(&mut src);
        for ty in [json!("31"), json!(1.5), json!(2147483648_i64), json!(-2147483649_i64)] {
            let err = generated_piece(&tables, &mut reader, Some(ty), 1, 0xc2, 0).unwrap_err();
            assert!(err.0.contains("layout levelType"));
        }
        let err = generated_piece(&tables, &mut reader, Some(json!(99)), 1, 0xc2, 0).unwrap_err();
        assert_eq!(err.0, "lvltypes has no Id 99");
    }

    #[test]
    fn generated_tables_require_the_default_type() {
        let mut src = generated_files();
        src.0.insert("data/global/excel/lvltypes.txt".into(), b"Id\tFile 1\n31\tsnow.dt1\n".to_vec());
        assert_eq!(CollisionTables::load(&mut src).unwrap_err().0, "lvltypes Id 2");
    }

    #[test]
    fn preset_only_piece_resolves_its_own_type_without_a_generated_row() {
        let mut src = generated_files();
        src.0.insert("data/global/excel/lvlprest.txt".into(), b"Def\tDt1Mask\tFile1\n9\t1\tp.ds1\n".to_vec());
        src.0.insert("data/global/tiles/p.ds1".into(), ds1_floor_cell(&[], 1));
        for file in ["act1/outdoors/blank", "act1/barracks/inviswal", "act1/barracks/warp"] {
            src.0.insert(format!("data/global/tiles/{file}.dt1"), empty_dt1());
        }
        let tables = CollisionTables::load(&mut src).unwrap();
        let layout = json!({
            "gridWidth": 1, "gridHeight": 1, "levelType": 99,
            "tiles": [{"def": 9, "fileIndex": 0, "x": 0, "y": 0, "levelId": 40}],
        });
        let p = piece_collision(&layout, 0, &PieceFloors::default(), &tables, &mut CollisionReader::new(&mut src)).unwrap();
        assert_eq!(p.records[0].candidates, [lib_tile("data/global/tiles/act1/grass.dt1", 0)]);
    }

    #[test]
    fn farm_fallback_cannot_substitute_an_excluded_floor_with_the_same_key() {
        let path = "data/global/tiles/expansion/siege/farm1.ds1";
        let lib = "data/global/tiles/expansion/siege/temptile.dt1";
        let mut files = Files(HashMap::from([(lib.to_string(), dt1_with_tiles(&[(0, 48, 39, 1, 1)]))]));
        let mut reader = CollisionReader::new(&mut files);
        let mut b = Builder { reader: &mut reader, out: PieceCollision::default() };
        b.tile([1, 1], 0, 0x8300_27c2, &[], || Provenance::Preset {
            source: path.into(), sha256: String::new(), layer: "floor", index: 1,
        }).unwrap();
        let mut pk = json!({"via": super::super::special_tiles::FARM_FALLBACK, "dt1": lib, "index": 0});
        apply_tile_pick(&mut b, [1, 1], &pk, path, |_| true).unwrap();
        assert_eq!(b.out.records[0].status, Status::Unresolved);
        assert!(b.out.records[0].flags.is_none());
        assert_eq!(b.out.gaps.len(), 1);
        // An ordinary pick still resolves the same record.
        pk["via"] = Value::Null;
        apply_tile_pick(&mut b, [1, 1], &pk, path, |_| true).unwrap();
        assert_eq!(b.out.records[0].flags, Some([1; 25]));
    }

    #[test]
    fn only_the_unlit_summit_exit_can_omit_its_missing_wall() {
        let sample = |owner: i64, warp: i64, rows: &str, marker: u32, kind: u32, floor: u32, exact: bool| {
            let mut files = HashMap::new();
            files.insert("data/global/excel/lvltypes.txt".into(), b"Id\tFile 1\n2\twild.dt1\n31\tsummit.dt1\n".to_vec());
            files.insert("data/global/excel/lvlprest.txt".into(), b"Def\tDt1Mask\tFile1\n1089\t1\texpansion/mountaintop/mtntop.ds1\n".to_vec());
            files.insert("data/global/excel/levels.txt".into(), format!("Id\tLevelType\tWarp0\n120\t31\t{warp}\n137\t31\t79\n").into_bytes());
            files.insert("data/global/excel/lvlwarp.txt".into(), format!("Id\tLitVersion\n{rows}").into_bytes());
            // A single interior cell with a supporting wall, exit marker and floor.
            let mut words = vec![18u32, 1, 1, 4, 0, 0, 2, 1];
            for v in [0x0170_0081, 5, marker, kind, floor, 0] {
                words.extend([v, 0, 0, 0]);
            }
            words.push(0);
            files.insert("data/global/tiles/expansion/mountaintop/mtntop.ds1".into(), words.into_iter().flat_map(u32::to_le_bytes).collect());
            let mut tiles = vec![(5, 23, 0, 1, 4), (0, 6, 0, 1, 0)];
            if exact {
                tiles.push((10, 0, 23, 1, 1));
            }
            files.insert("data/global/tiles/summit.dt1".into(), dt1_with_tiles(&tiles));
            for file in ["act1/outdoors/blank", "act1/barracks/inviswal", "act1/barracks/warp"] {
                files.insert(format!("data/global/tiles/{file}.dt1"), empty_dt1());
            }
            let mut src = Files(files);
            let tables = CollisionTables::load(&mut src).unwrap();
            let layout = json!({"gridWidth": 1, "gridHeight": 1, "levelId": owner, "tiles": [{"def": 1089, "fileIndex": 0, "x": 0, "y": 0}]});
            let p = piece_collision(&layout, 0, &PieceFloors::default(), &tables, &mut CollisionReader::new(&mut src)).unwrap();
            let gate = p.gate.unwrap();
            (gate.known[0], gate.flags[0])
        };
        let (raw, floor, unlit) = (0x8000_1781, 0x0060_00c2, "79\t0\n");
        assert_eq!(sample(120, 79, unlit, raw, 10, floor, false), (1, 4));
        assert_eq!(sample(120, 79, unlit, raw, 10, floor, true), (1, 5));
        assert_eq!(sample(120, 79, unlit, raw, 10, 0, false), (0, 4));
        assert_eq!(sample(137, 79, unlit, raw, 10, floor, false), (0, 4));
        assert_eq!(sample(120, -1, unlit, raw, 10, floor, false), (0, 4));
        assert_eq!(sample(120, 79, "", raw, 10, floor, false), (0, 4));
        assert_eq!(sample(120, 79, "79\tinvalid\n", raw, 10, floor, false), (0, 4));
        assert_eq!(sample(120, 79, "79\t1\n", raw, 10, floor, false), (0, 4));
        assert_eq!(sample(120, 79, unlit, raw, 11, floor, false), (0, 4));
        assert_eq!(sample(120, 79, unlit, raw & 0x7fff_ffff, 10, floor, false), (0, 4));
    }

    #[test]
    fn preset_collision_takes_the_dt1_list_of_lvltypes_by_dt1_mask() {
        let c = preset_collision("c:\\d2\\data\\global\\tiles\\cave\\a.tg1", &dt1_with_tiles(&[(0, 3, 5, 1, 0x01)]), &empty_dt1());
        assert_eq!(c.records.len(), 1);
        assert_eq!(c.records[0].status, Status::Invariant, "the tile lives in a mask library the DS1 header does not list");
        assert_eq!(c.records[0].candidates, [lib_tile(CAVE_B, 0)]);
        assert!(c.gate.as_ref().unwrap().known[0] != 0 && c.gate.as_ref().unwrap().flags[0] == 0x01);
    }

    #[test]
    fn zero_rarity_sum_takes_the_first_candidate_of_the_list_in_reverse_tile_order() {
        // The DS1 header lists c first; the room list is b then c, and b's tiles are taken newest first.
        let b = dt1_with_tiles(&[(0, 3, 5, 0, 0x01), (0, 3, 5, 0, 0x02)]);
        let c = dt1_with_tiles(&[(0, 3, 5, 0, 0x04)]);
        let r = &preset_collision("c:\\d2\\data\\global\\tiles\\cave\\c.tg1", &b, &c).records[0];
        assert_eq!(r.candidates, [lib_tile(CAVE_B, 1), lib_tile(CAVE_B, 0), lib_tile(CAVE_C, 0)]);
        assert_eq!((r.status, r.flags, r.agreed), (Status::Invariant, Some([0x02; 25]), None));
    }

    #[test]
    fn positive_rarity_sum_ignores_unreachable_zero_rarity_candidates() {
        let header = "c:\\d2\\data\\global\\tiles\\cave\\b.tg1";
        // Newest first: b#1 (rarity 0, blocking), b#0 and c#0 (rarity > 0, walkable).
        let b = dt1_with_tiles(&[(0, 3, 5, 2, 0x00), (0, 3, 5, 0, 0x01)]);
        let c = dt1_with_tiles(&[(0, 3, 5, 3, 0x00)]);
        let r = &preset_collision(header, &b, &c).records[0];
        assert_eq!(r.candidates.len(), 3);
        assert_eq!((r.status, r.flags, r.agreed), (Status::Invariant, Some([0x00; 25]), None));
        // Two reachable candidates with different flags stay variant-dependent.
        let c = dt1_with_tiles(&[(0, 3, 5, 3, 0x04)]);
        let r = &preset_collision(header, &b, &c).records[0];
        assert_eq!((r.status, r.flags), (Status::VariantDependent, None));
        assert_eq!(r.agreed, Some([None; 25]));
    }

    #[test]
    fn candidate_list_is_capped_at_forty_newest_first() {
        // b#5..b#44 are the 40 newest; the five oldest tiles (blocking) never enter the buffer.
        let tiles: Vec<_> = (0..45u32).map(|i| (0, 3, 5, 1, if i < 5 { 0x01 } else { 0x00 })).collect();
        let r = &preset_collision("", &dt1_with_tiles(&tiles), &dt1_with_tiles(&[(0, 3, 5, 1, 0x01)])).records[0];
        assert_eq!(r.candidates.len(), MAX_CANDIDATES);
        assert_eq!((r.candidates[0].clone(), r.candidates[39].clone()), (lib_tile(CAVE_B, 44), lib_tile(CAVE_B, 5)));
        assert_eq!((r.status, r.flags), (Status::Invariant, Some([0x00; 25])));
    }

    #[test]
    fn negative_rarity_is_rejected() {
        let b = dt1_with_tiles(&[(0, 3, 5, 1, 0x00), (0, 3, 5, -1, 0x01)]);
        let err = try_preset_collision("", &b, &empty_dt1()).unwrap_err();
        assert!(err.to_string().contains("invalid DT1 rarity sum"), "unexpected error: {err}");
    }

    #[test]
    fn rarity_sum_overflow_is_rejected() {
        let b = dt1_with_tiles(&[(0, 3, 5, i32::MAX, 0x00), (0, 3, 5, 1, 0x01)]);
        let err = try_preset_collision("", &b, &empty_dt1()).unwrap_err();
        assert!(err.to_string().contains("invalid DT1 rarity sum"), "unexpected error: {err}");
    }
}

#[cfg(test)]
mod blank_floor_tests {
    use super::*;

    #[test]
    fn arcane_void_stops_walking_without_blocking_a_line() {
        for level in [0, 73, 75, 109, 112] {
            assert_eq!(blank_floor_key(level), BLANK_FILL_KEY);
        }
        let packed = blank_floor_key(74) | 0x8000_0002;
        assert_eq!(packed, 0x81e0_0102);
        let mut fill = CollisionRecord {
            tile: [0, 0],
            kind: 0,
            packed,
            style: 30,
            sequence: 1,
            status: Status::Invariant,
            flags: Some([1; 25]),
            candidates: vec![],
            provenance: Provenance::Preset { source: String::new(), sha256: String::new(), layer: "floor", index: 1 },
            agreed: None,
        };
        let layout = json!({"gridWidth": 1, "gridHeight": 1});
        let sample = |fill: &CollisionRecord, other: &[CollisionRecord], classic| {
            let g = gate(other, [&vec![], &vec![fill.clone()]], 0, &layout, false, classic).unwrap();
            assert_eq!(g.known[5], 0);
            (g.known[0], g.flags[0])
        };
        assert_eq!(sample(&fill, &[], true), (1, 1));
        assert_eq!(sample(&fill, &[], false), (0, 0));
        let mut wall = fill.clone();
        wall.kind = 1;
        wall.flags = Some([4; 25]);
        assert_eq!(sample(&fill, &[wall.clone()], true), (1, 5));
        wall.status = Status::Unresolved;
        wall.flags = None;
        assert_eq!(sample(&fill, &[wall], true), (0, 1));
        // A missing or changed void tile must not open a walking shortcut.
        fill.flags = None;
        assert_eq!(sample(&fill, &[], true), (0, 0));
        fill.flags = Some([0; 25]);
        assert_eq!(sample(&fill, &[], true), (0, 0));
        fill.sequence = 0;
        fill.packed = BLANK_FILL_KEY | 0x8000_0002;
        fill.flags = Some([5; 25]);
        assert_eq!(sample(&fill, &[], true), (0, 5));
    }
}
