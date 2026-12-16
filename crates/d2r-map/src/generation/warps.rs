//! Warp slots, warp points and warp pairing of a generated level (CPU).
//!
//! Follows the public specification `docs/specs/drlg/warps.md` § D1 (the room
//! flags from `DRLG_PresetMapScan`), § E1 (`LevelWarpPointsBuild`) and § F1
//! (`WarpPairLink`) of diablo-2-recompilation (commit cac0f980), and its reference model
//! `tools/drlg.py` (`warp_grid`, `points_for`) and `tools/ds1.py` (`_scan_cells`). Claim
//! grades are the specification's: `[C]` corroborated by logged builds, `[I]` inferred.
//!
//! The behaviour is that of 1.14d. Whether D2R runs the same code
//! is unverified unless a D2R observation says so.
//!
//! Input is a [`LevelLayout`] of `outdoor_official` (an Act I outdoor level or a preset level).
//! Maze levels (the single-room instance rule of § D1) are not generated yet.

use std::collections::HashMap;

use d2r_assets::source::AssetSource;
use serde::Serialize;

use super::outdoor_official::{load_preset_ds1, preset_object_id, Act, GenError, LevelLayout, PresetDs1, Tables, R};

/// Warp-slot bits `0x10 << m`, m in 0..8.
pub const WARP_SLOT_BITS: u32 = 0xFF0;
/// The waypoint bits a waypoint object sets.
pub const WAYPOINT_BITS: u32 = 0x30000;
/// The bits this module models (the reference compares `flags & 0x30FF0`).
pub const FLAG_MASK: u32 = WARP_SLOT_BITS | WAYPOINT_BITS;
/// Objects records at or above this index are not scanned for the waypoint bit.
const OBJECT_LIMIT: i32 = 0x23D;
/// The near-list distance: a gap below this many tiles on both axes. [I]
const NEAR_GAP: i32 = 6;

/// One DRLG room of the level with its warp-slot and waypoint flags.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WarpRoom {
    /// Index into [`LevelLayout::rooms`] (creation order).
    pub room: usize,
    /// Rect in act tiles `(x, y, w, h)`.
    pub rect: [i32; 4],
    /// Room flags (`+0x28`) masked to [`FLAG_MASK`].
    pub flags: u32,
}

/// A DS1 warp-slot cell (orientation 10 or 11, slot m < 8, sub 0 or 4 or bit 31).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WarpCell {
    /// Index into [`LevelLayout::pieces`].
    pub piece: usize,
    /// Act tile.
    pub tile: [i32; 2],
    pub slot: u32,
    /// 10 (`'l'`) or 11 (`'r'`): the LvlWarp `Direction` the record is fitted to (§ G).
    pub orientation: u32,
    /// `Vis[slot]` of the level.
    pub dest: i32,
    /// `LevelWarpId(L, slot)`: the LvlWarp `Id`, -1 for a walkable seam (no warp unit).
    pub warp_id: i32,
}

/// A level point (`L + 0x2C`): DS1 cells with slot 30..33.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelPoint {
    /// Act tile.
    pub tile: [i32; 2],
    /// `{30: sub, 31: sub + 5, 32: 10, 33: 11}[m]`.
    pub kind: i32,
}

/// A warp point (`L + 0x1E0` / `+0x204`): the centre of a room with a warp or waypoint bit.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WarpPoint {
    /// Index into [`LevelLayout::rooms`].
    pub room: usize,
    /// Act subtiles: `((x + w / 2) * 5, (y + h / 2) * 5)`.
    pub subtile: [i32; 2],
}

/// Everything § D1 and § E1 give for one built level.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelWarps {
    pub level: i32,
    pub vis: [i32; 8],
    pub warp: [i32; 8],
    /// Creation order (the level's room list is this order reversed).
    pub rooms: Vec<WarpRoom>,
    pub cells: Vec<WarpCell>,
    pub level_points: Vec<LevelPoint>,
    /// `LevelWarpPointsBuild` order (rooms newest first).
    pub points: Vec<WarpPoint>,
    /// DS1 cells with slot 8..29 (pop cells, drlg/preset).
    pub pop_cells: u32,
}

impl LevelWarps {
    /// `FindRoom(D, j)`: the first room of the level (newest first) whose flags have `0x10 << j`.
    pub fn find_room(&self, j: usize) -> Option<&WarpRoom> {
        self.rooms.iter().rev().find(|r| r.flags & (0x10 << j) != 0)
    }
}

/// The seam bits `0x10 << k` of every slot `k` with `Vis[k]` set and `Warp[k]` = -1 (§ D1;
/// the `Vis` test is the reference model's, which predicted the logged flags). [C]
pub fn seam_bits(vis: &[i32; 8], warp: &[i32; 8]) -> u32 {
    (0..8).filter(|&k| vis[k] != 0 && warp[k] == -1).fold(0, |a, k| a | (0x10 << k))
}

/// The map scan of one preset DS1 (§ D1) as level-independent data.
#[derive(Clone, Debug, Default)]
pub struct Ds1Scan {
    /// Instance-local 8x8 room cell -> warp-slot and waypoint bits.
    pub grid: HashMap<(i32, i32), u32>,
    /// Instance-local tile, slot, orientation.
    pub slots: Vec<([i32; 2], u32, u32)>,
    /// Instance-local tile, point kind.
    pub points: Vec<([i32; 2], i32)>,
    pub pop_cells: u32,
}

/// `DRLG_PresetMapScan`'s flag part for one DS1 (run only when the record's `Scan` is set):
/// every wall layer over the DS1 tiles (`width - 1` x `height - 1`), cells of orientation 10
/// or 11; then the waypoint objects (records below `0x23D` with Objects `SubClass` bit 0x40). [C]
pub fn scan_ds1(t: &Tables, d: &PresetDs1) -> Ds1Scan {
    let mut s = Ds1Scan::default();
    let cols = d.width.max(0) as usize;
    let (sx, sy) = (d.width - 1, d.height - 1);
    for (walls, orients) in &d.walls {
        for y in 0..sy {
            for x in 0..sx {
                let k = y as usize * cols + x as usize;
                let (Some(&c), Some(&o)) = (walls.get(k), orients.get(k)) else { continue };
                let o = o & 0xFF;
                if o != 10 && o != 11 {
                    continue;
                }
                let m = (c >> 20) & 0x3F;
                let sub = ((c >> 8) & 0xFF) as i32;
                if m < 8 {
                    if sub == 0 || sub == 4 || c & 0x8000_0000 != 0 {
                        *s.grid.entry((x / 8, y / 8)).or_default() |= 0x10 << m;
                        s.slots.push(([x, y], m, o));
                    }
                } else if m < 30 {
                    s.pop_cells += 1;
                } else if m < 34 {
                    let kind = match m {
                        30 => sub,
                        31 => sub + 5,
                        32 => 10,
                        _ => 11,
                    };
                    s.points.push(([x, y], kind));
                }
            }
        }
    }
    for &(typ, id, x, y) in &d.objects {
        if typ != 2 {
            continue;
        }
        let Some(rec) = preset_object_id(t, d, id) else { continue };
        if (0..OBJECT_LIMIT).contains(&rec) && t.obj_subclass.get(rec as usize).is_some_and(|c| c & 0x40 != 0) {
            *s.grid.entry(((x / 5 / 8) as i32, (y / 5 / 8) as i32)).or_default() |= WAYPOINT_BITS;
        }
    }
    s
}

/// § D1 and § E1 for a built level: each room's flags, the warp-slot cells, the level points
/// and the warp points.
///
/// Preset rooms: the instance's `PresetRoomsCreate` flags (grid0 of the anchor cell; 0 for a
/// preset level) | the seam bits | the scanned bits of the room's cell. Out rooms: their
/// grid0 | 0x80000 from the outdoor model (outdoor.md § B). [C]
pub fn level_warps(src: &mut dyn AssetSource, act: &Act, lay: &LevelLayout) -> R<LevelWarps> {
    let t = act.t;
    let lid = lay.level;
    let vis = lay.vis;
    let warp = act.warp(lid);
    let seam = seam_bits(&vis, &warp);
    let [lx, ly, lw, lh] = lay.rect;
    let mut out = LevelWarps {
        level: lid,
        vis,
        warp,
        rooms: Vec::new(),
        cells: Vec::new(),
        level_points: Vec::new(),
        points: Vec::new(),
        pop_cells: 0,
    };
    // The map scan of each instance whose record has Scan set.
    let mut cache: HashMap<String, Ds1Scan> = HashMap::new();
    let mut scans: Vec<Option<Ds1Scan>> = Vec::new();
    for (k, p) in lay.pieces.iter().enumerate() {
        let rec = t.prest(p.def)?;
        if rec.scan == 0 {
            scans.push(None);
            continue;
        }
        if p.ds1.is_empty() || p.ds1 == "0" {
            return Err(GenError::Data(format!("level {lid} Def {} file {}: no DS1 for the map scan", p.def, p.file)));
        }
        let s = match cache.get(&p.ds1) {
            Some(s) => s.clone(),
            None => {
                let s = scan_ds1(t, &load_preset_ds1(src, &p.ds1)?);
                cache.insert(p.ds1.clone(), s.clone());
                s
            }
        };
        let [ox, oy] = p.origin.unwrap_or([p.cell[0] * 8, p.cell[1] * 8]);
        let (px, py) = (lx + ox, ly + oy);
        for &([x, y], m, o) in &s.slots {
            out.cells.push(WarpCell {
                piece: k,
                tile: [px + x, py + y],
                slot: m,
                orientation: o,
                dest: vis[m as usize],
                warp_id: warp[m as usize],
            });
        }
        for &([x, y], kind) in &s.points {
            out.level_points.push(LevelPoint { tile: [px + x, py + y], kind });
        }
        out.pop_cells += s.pop_cells;
        scans.push(Some(s));
    }
    for (i, r) in lay.rooms.iter().enumerate() {
        let (x, y) = (lx + r.cell[0] * 8, ly + r.cell[1] * 8);
        let (rect, flags) = match r.piece {
            // A maze instance's room (README step 9a): its own rect; its grid cell relative to the
            // instance origin, (0, 0) for a single-room instance (§ D1). [C]
            Some(k) if r.rect.is_some() => {
                let p = &lay.pieces[k];
                let rect = r.rect.unwrap_or_default();
                let [ox, oy] = p.origin.unwrap_or([p.cell[0] * 8, p.cell[1] * 8]);
                let cell = ((rect[0] - lx - ox) / 8, (rect[1] - ly - oy) / 8);
                let scanned = scanned_bits(scans[k].as_ref(), p.single_room, cell);
                (rect, (p.flags | seam | scanned) & FLAG_MASK)
            }
            Some(k) => {
                let p = &lay.pieces[k];
                let [iw, ih] = p.instance_size.unwrap_or(p.size_tiles);
                let (cx, cy) = (r.cell[0] - p.cell[0], r.cell[1] - p.cell[1]);
                let w = (iw - cx * 8).min(8);
                let h = (ih - cy * 8).min(8);
                let scanned = scans[k].as_ref().and_then(|s| s.grid.get(&(cx, cy)).copied()).unwrap_or(0);
                ([x, y, w, h], (p.flags | seam | scanned) & FLAG_MASK)
            }
            None => ([x, y, (lx + lw - x).min(8), (ly + lh - y).min(8)], r.flags & FLAG_MASK),
        };
        out.rooms.push(WarpRoom { room: i, rect, flags });
    }
    out.points = warp_points(&out.rooms, &warp);
    Ok(out)
}

/// The scanned flag bits of the room at instance cell `cell`; a single-room instance (one DRLG room over the
/// whole DS1) carries the bits of every cell of the scan.
fn scanned_bits(scan: Option<&Ds1Scan>, single_room: bool, cell: (i32, i32)) -> u32 {
    let Some(scan) = scan else { return 0 };
    if single_room {
        scan.grid.values().fold(0, |a, b| a | b)
    } else {
        scan.grid.get(&cell).copied().unwrap_or(0)
    }
}

/// `LevelWarpPointsBuild` (§ E1) over rooms in creation order: rooms newest first; a room
/// makes a point when it has the waypoint bits (tested per room) or a warp-slot bit whose
/// `Warp` is not -1 (seam bits make no point). [C]
pub fn warp_points(rooms: &[WarpRoom], warp: &[i32; 8]) -> Vec<WarpPoint> {
    rooms
        .iter()
        .rev()
        .filter(|r| r.flags & WAYPOINT_BITS != 0 || (0..8).any(|m| r.flags & (0x10 << m) != 0 && warp[m] != -1))
        .map(|r| {
            let [x, y, w, h] = r.rect;
            WarpPoint { room: r.room, subtile: [(x + w / 2) * 5, (y + h / 2) * 5] }
        })
        .collect()
}

/// How a warp found its room in the destination level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PairKind {
    /// The k-th slot of the destination naming the source, k = earlier source slots naming
    /// the destination. [C]
    Rank,
    /// The first destination slot naming the source whose room exists. [C]
    Fallback,
    /// `Warp` -1: destination rooms near the source room join its near list; no warp node. [I]
    Seam,
    /// No destination room carries a slot naming the source.
    None,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WarpPair {
    pub source: i32,
    pub slot: usize,
    pub dest: i32,
    pub kind: PairKind,
    /// The destination slot whose room was taken.
    pub dest_slot: Option<usize>,
    /// The paired destination room ([`LevelLayout::rooms`] index of the destination).
    pub room: Option<usize>,
    /// Seam: the destination rooms with the slot bit within the near distance of the source room.
    pub near: Vec<usize>,
}

/// `WarpPairLink(srcRoom, m)` (§ F1) on two built levels: `s` the source, `d` its `Vis[m]`.
/// `src_room` (a room index of `s`) is needed for a seam (`Warp[m]` = -1) only.
pub fn warp_pair(s: &LevelWarps, m: usize, d: &LevelWarps, src_room: Option<usize>) -> R<WarpPair> {
    if m > 7 {
        return Err(GenError::Fatal(format!("WarpPairLink: slot {m}")));
    }
    let dest = s.vis[m];
    if d.level != dest {
        return Err(GenError::Data(format!("level {} slot {m} names {dest}, not {}", s.level, d.level)));
    }
    let mut pair = WarpPair { source: s.level, slot: m, dest, kind: PairKind::None, dest_slot: None, room: None, near: Vec::new() };
    let back: Vec<usize> = (0..8).filter(|&j| d.vis[j] == s.level).collect();
    if s.warp[m] == -1 {
        // [I] FindRoom with Warp -1: every destination room with the bit and a gap below 6
        // tiles joins the near list. That the walk stops at the first slot with such a room
        // is an assumption (the return value of this path is not traced).
        let Some(src) = src_room.and_then(|i| s.rooms.iter().find(|r| r.room == i)) else {
            return Err(GenError::Data(format!("level {} slot {m}: a seam pairing needs the source room", s.level)));
        };
        for &j in &back {
            let near: Vec<usize> =
                d.rooms.iter().rev().filter(|r| r.flags & (0x10 << j) != 0 && near_gap(&src.rect, &r.rect)).map(|r| r.room).collect();
            if !near.is_empty() {
                pair.kind = PairKind::Seam;
                pair.dest_slot = Some(j);
                pair.near = near;
                return Ok(pair);
            }
        }
        return Ok(pair);
    }
    let k = (0..m).filter(|&j| s.vis[j] == dest).count();
    if let Some(&j) = back.get(k) {
        if let Some(r) = d.find_room(j) {
            pair.kind = PairKind::Rank;
            pair.dest_slot = Some(j);
            pair.room = Some(r.room);
            return Ok(pair);
        }
    }
    for &j in &back {
        if let Some(r) = d.find_room(j) {
            pair.kind = PairKind::Fallback;
            pair.dest_slot = Some(j);
            pair.room = Some(r.room);
            return Ok(pair);
        }
    }
    Ok(pair)
}

/// The gap between two rects is below [`NEAR_GAP`] tiles on both axes (signed; overlap is
/// negative). [I]
fn near_gap(a: &[i32; 4], b: &[i32; 4]) -> bool {
    let gx = if a[0] < b[0] { b[0] - a[2] - a[0] } else { a[0] - b[2] - b[0] };
    let gy = if a[1] < b[1] { b[1] - a[3] - a[1] } else { a[1] - b[3] - b[1] };
    gx < NEAR_GAP && gy < NEAR_GAP
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(room: usize, rect: [i32; 4], flags: u32) -> WarpRoom {
        WarpRoom { room, rect, flags }
    }

    fn level(level: i32, vis: [i32; 8], warp: [i32; 8], rooms: Vec<WarpRoom>) -> LevelWarps {
        LevelWarps { level, vis, warp, rooms, cells: Vec::new(), level_points: Vec::new(), points: Vec::new(), pop_cells: 0 }
    }

    #[test]
    fn a_single_room_instance_takes_the_scanned_bits_of_every_cell() {
        let mut scan = Ds1Scan::default();
        scan.grid.insert((0, 0), 0x10);
        scan.grid.insert((1, 0), 0x20);
        assert_eq!(scanned_bits(Some(&scan), true, (0, 0)), 0x30);
        assert_eq!(scanned_bits(Some(&scan), false, (1, 0)), 0x20);
        assert_eq!(scanned_bits(Some(&scan), false, (0, 1)), 0);
        assert_eq!(scanned_bits(None, true, (0, 0)), 0);
    }

    /// warps.md worked example 2 (seed 2027, normal): level 3 slot 6 <-> level 9 slot 0.
    /// Level 9's room list from the log; level 3's cave-mouth room (slot 6) as input. [C]
    #[test]
    fn worked_example_cold_plains_cave_pairing() {
        let l3 = level(
            3,
            [4, 2, 17, 9, 9, 9, 9, 0],
            [-1, -1, -1, 0, 1, 2, 3, -1],
            vec![room(0, [1016, 920, 8, 8], 0), room(1, [1072, 952, 8, 8], 0x400), room(2, [1080, 952, 8, 8], 0)],
        );
        // Creation order: #38 (Down) was created before #35 (Prev), so #35 is newer.
        let l9 = level(
            9,
            [3, 0, 0, 0, 13, 0, 0, 0],
            [4, -1, -1, -1, 5, -1, -1, -1],
            vec![room(38, [1524, 1364, 8, 8], 0x100), room(35, [1572, 1300, 8, 8], 0x10)],
        );
        let a = warp_pair(&l3, 6, &l9, None).unwrap();
        assert_eq!((a.kind, a.dest_slot, a.room), (PairKind::Fallback, Some(0), Some(35)));
        let b = warp_pair(&l9, 0, &l3, None).unwrap();
        assert_eq!((b.kind, b.dest_slot, b.room), (PairKind::Fallback, Some(6), Some(1)));
        // A repeated destination pairs by rank when the k-th back slot has a room.
        let l9b = level(9, [3, 3, 3, 3, 0, 0, 0, 0], [4, 4, 4, 4, -1, -1, -1, -1], vec![room(7, [0, 0, 8, 8], 0x80)]);
        let c = warp_pair(&l3, 6, &l9b, None).unwrap();
        assert_eq!((c.kind, c.dest_slot, c.room), (PairKind::Rank, Some(3), Some(7)));
        // Slot 8 is fatal; a wrong destination is a data error.
        assert!(matches!(warp_pair(&l3, 8, &l9, None), Err(GenError::Fatal(_))));
        assert!(matches!(warp_pair(&l3, 0, &l9, None), Err(GenError::Data(_))));
    }

    /// E1 on the worked example's rooms: centres in subtiles, newest first; seam bits make no
    /// point; the waypoint bits do.
    #[test]
    fn worked_example_level9_points() {
        let warp = [4, -1, -1, -1, 5, -1, -1, -1];
        let rooms = [
            room(38, [1524, 1364, 8, 8], 0x100),
            room(35, [1572, 1300, 8, 8], 0x10),
            room(40, [0, 0, 8, 8], 0x20),
            room(41, [16, 0, 3, 5], 0x30000),
        ];
        let pts: Vec<_> = warp_points(&rooms, &warp).into_iter().map(|p| (p.room, p.subtile)).collect();
        assert_eq!(pts, vec![(41, [85, 10]), (35, [7880, 6520]), (38, [7640, 6840])]);
        assert_eq!(seam_bits(&[3, 0, 0, 0, 13, 0, 0, 0], &warp), 0);
        assert_eq!(seam_bits(&[4, 2, 17, 9, 9, 9, 9, 0], &[-1, -1, -1, 0, 1, 2, 3, -1]), 0x70);
    }

    fn data() -> (crate::generation::assembly::Roots, Tables) {
        let root = std::env::var("D2R_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        d2r_assets::gamefiles::require();
        let mut src = crate::generation::assembly::Roots::layout(&root).expect("roots");
        let t = Tables::load(&mut src).expect("tables");
        (src, t)
    }

    /// warps.md worked example 1 (map seed 2027, normal): Act I's link build, and the Cold
    /// Plains cave mouth that worked example 2 takes from the log (slot 6, `0x400`, the out
    /// room at act (1072, 952)), here from the outdoor model's grid0. [C] vectors.
    #[test]
    fn map_seed_2027_links_and_cave_mouth() {
        use crate::generation::outdoor_official::{act1_create, generate_level};
        let (mut src, t) = data();
        let act = act1_create(&t, 2027, 0).unwrap();
        for (lid, rect) in [
            (4, [1000, 1000, 80, 80]),
            (3, [1016, 920, 80, 80]),
            (2, [920, 904, 96, 56]),
            (1, [864, 912, 56, 40]),
            (17, [1072, 872, 40, 48]),
            (39, [5000, 1148, 80, 80]),
            (26, [3000, 1000, 64, 18]),
            (7, [3000, 1018, 80, 80]),
            (6, [3080, 1034, 80, 80]),
            (5, [3064, 1114, 80, 80]),
        ] {
            assert_eq!(act.rect[&lid], rect, "level {lid} rect");
        }
        assert_eq!(act.town_idx, 1);
        assert_eq!(act.idx27, Some(1));
        assert_eq!((act.seed.low, act.seed.high), (0x2FAA_DC42, 0x2FA5_920E));
        assert_eq!(act.vis(3), [4, 2, 17, 9, 9, 9, 9, 0]);
        assert_eq!(act.warp(3), [-1, -1, -1, 0, 1, 2, 3, -1]);

        let lay = generate_level(&mut src, &act, 3).unwrap();
        let w = level_warps(&mut src, &act, &lay).unwrap();
        let mouth: Vec<_> = w.rooms.iter().filter(|r| r.flags & 0x780 != 0).collect();
        assert_eq!(mouth.len(), 1, "one cave-mouth room: {mouth:?}");
        assert_eq!(mouth[0].rect, [1072, 952, 8, 8]);
        assert_eq!(mouth[0].flags & 0x780, 0x400);
        // It makes a warp point (Warp6 = 3); seam rooms (slots 0..2) make none.
        assert!(w.points.iter().any(|p| p.room == mouth[0].room && p.subtile == [1076 * 5, 956 * 5]));
        for p in &w.points {
            let f = w.rooms[p.room].flags;
            assert!(f & WAYPOINT_BITS != 0 || f & 0x780 != 0, "point room {} flags {f:#x}", p.room);
        }
    }

    /// Preset levels: every room carries the seam bits of the level; scanned bits stay inside
    /// the instance; the town's waypoint (Objects SubClass 0x40) gives one point.
    #[test]
    fn preset_level_flags() {
        use crate::generation::outdoor_official::{act1_create, generate_preset_level};
        let (mut src, t) = data();
        let act = act1_create(&t, 3101, 0).unwrap();
        let lay = generate_preset_level(&mut src, &act, 1).unwrap();
        let w = level_warps(&mut src, &act, &lay).unwrap();
        let seam = seam_bits(&w.vis, &w.warp);
        assert_ne!(seam, 0, "the town has a seam to Blood Moor");
        assert_eq!(w.rooms.len(), 35);
        assert!(w.rooms.iter().all(|r| r.flags & seam == seam));
        let wp: Vec<_> = w.rooms.iter().filter(|r| r.flags & WAYPOINT_BITS != 0).map(|r| r.room).collect();
        eprintln!("town 3101: seam {seam:#x} waypoint rooms {wp:?} points {:?} cells {} level points {:?}", w.points, w.cells.len(), w.level_points);
        assert_eq!(wp.len(), 1, "one waypoint room");
        assert!(w.points.iter().any(|p| p.room == wp[0]));
    }

    /// Invariant over seeds and difficulties: the warp points of each Act I level are its
    /// stairs/cave entrances and its waypoint (the levels' known exits), one point each; every
    /// point pairs with a room of its destination by rank or fallback when the destination is
    /// a level this generator builds.
    #[test]
    fn act1_warp_point_counts() {
        use crate::generation::outdoor_official::{act1_create, generate_level, generate_preset_level};
        let (mut src, t) = data();
        // (level, preset?, points): exits with a warp unit + the waypoint.
        let want = [
            (2, false, 1),  // Den of Evil
            (3, false, 2),  // Cave + waypoint
            (4, false, 2),  // Underground Passage + waypoint
            (5, false, 2),  // Underground Passage + waypoint
            (6, false, 3),  // Hole + Forgotten Tower + waypoint
            (7, false, 1),  // Pit
            (17, false, 2), // Crypt + Mausoleum
            (1, true, 1),   // waypoint
            (20, true, 1),  // one room: stairs up (slot 0 -> 6) and down (slot 1 -> 21)
            (26, true, 0),
            (27, true, 1), // waypoint
            (38, true, 0),
        ];
        for (seed, diff) in [(2027, 0), (3101, 0), (12345, 2), (21, 1), (777, 0)] {
            let act = act1_create(&t, seed, diff).unwrap();
            let mut built = HashMap::new();
            for &(lid, preset, n) in &want {
                let lay = if preset { generate_preset_level(&mut src, &act, lid) } else { generate_level(&mut src, &act, lid) }.unwrap();
                let w = level_warps(&mut src, &act, &lay).unwrap();
                assert_eq!(w.points.len(), n, "seed {seed}/{diff} level {lid}: points {:?}", w.points);
                let wp = w.rooms.iter().filter(|r| r.flags & WAYPOINT_BITS != 0).count();
                assert!(wp <= 1, "seed {seed}/{diff} level {lid}: {wp} waypoint rooms");
                built.insert(lid, w);
            }
            // Pairing between built levels: every warp-bit room of a slot with Warp != -1 whose
            // destination was built finds a destination room naming it back (Black Marsh slot 2
            // <-> Forgotten Tower slot 0, both by rank).
            let mut pairs = 0;
            for (lid, w) in &built {
                for m in 0..8 {
                    if w.warp[m] == -1 || w.find_room(m).is_none() {
                        continue;
                    }
                    if let Some(d) = built.get(&w.vis[m]) {
                        let p = warp_pair(w, m, d, None).unwrap();
                        assert_eq!(p.kind, PairKind::Rank, "seed {seed}/{diff}: {lid} slot {m} -> {}", w.vis[m]);
                        pairs += 1;
                    }
                }
            }
            assert_eq!(pairs, 2, "seed {seed}/{diff}: 6 <-> 20");
        }
    }

    #[test]
    fn seam_pairing_takes_near_rooms() {
        let a = level(2, [3, 0, 0, 0, 0, 0, 0, 0], [-1; 8], vec![room(0, [100, 100, 8, 8], 0x10)]);
        let b = level(
            3,
            [2, 0, 0, 0, 0, 0, 0, 0],
            [-1; 8],
            vec![room(0, [108, 100, 8, 8], 0x10), room(1, [113, 100, 8, 8], 0x10), room(2, [114, 100, 8, 8], 0x10)],
        );
        let p = warp_pair(&a, 0, &b, Some(0)).unwrap();
        assert_eq!((p.kind, p.dest_slot, p.room), (PairKind::Seam, Some(0), None));
        assert_eq!(p.near, vec![1, 0]);
        assert!(warp_pair(&a, 0, &b, None).is_err());
    }
}
