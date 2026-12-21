//! The maze generator (`DrlgType` 1) of every act: room growth, `Def`s, special rooms, the
//! Barracks and River of Flame placements and themes, then the conversion of the maze rooms
//! into preset instances (CPU).
//!
//! Follows the public specification `docs/specs/drlg/maze.md` § A–I and
//! `docs/specs/drlg/README.md` steps 9, 9a, 9b of diablo-2-recompilation (commit cac0f980).
//! Claim grades are the specification's: `[C]` corroborated by logged builds, `[I]` inferred.
//! Every list below is newest first, as the original's (`LevelRoomLink` prepends).
//!
//! Covered level types: every chain of maze.md § F (3, 4, 7, 8, 10, 13, 14, 15, 17, 18, 19,
//! 22, 23, 24, 25, 28, 32, 33, 34, 35). A level type outside the table is `unresolved` here
//! (no fallback).
//!
//! The behaviour is that of 1.14d. Whether D2R runs the same code
//! is unverified unless a D2R observation says so.

use std::collections::BTreeMap;

use d2r_assets::source::AssetSource;
use serde::Serialize;

use super::outdoor_official::{
    drop_roll_draws, level_rect, load_preset_ds1, preset_level_index, room_create, Act, GenError, LevelLayout, PieceOut, Rect, Rng,
    RoomOut, R,
};

fn fatal<T>(s: impl Into<String>) -> R<T> {
    Err(GenError::Fatal(s.into()))
}
fn unresolved<T>(s: impl Into<String>) -> R<T> {
    Err(GenError::Unresolved(s.into()))
}

/// `DefFromExits` base by level type (maze.md Constants, the based types). [C]
fn def_base(ltype: i32) -> Option<i32> {
    Some(match ltype {
        3 => 0x34,
        4 => 0x6C,
        7 => 0xA7,
        8 => 0xCD,
        10 => 0x101,
        13 => 0x12D,
        17 => 0x19D,
        18 => 0x1E1,
        19 => 0x1FD,
        22 => 0x2F1,
        24 => 0x298,
        25 => 0x2C0,
        28 => 0x344,
        34 => 0x422,
        _ => return None,
    })
}

/// `MAZE_DEF_BASE`, the `MazePresetFile` rotation base (README Constants, step 9b): the
/// `DefFromExits` bases without Arcane (19), plus 33 `0x3EA` and 35 `0x41C`. [C]
fn rotation_base(ltype: i32) -> Option<i32> {
    match ltype {
        19 => None,
        33 => Some(0x3EA),
        35 => Some(0x41C),
        t => def_base(t),
    }
}

/// `MazeThemes` base by level type (maze.md Constants). [C]
fn theme_base(ltype: i32) -> Option<i32> {
    match ltype {
        3 | 4 | 7 | 8 | 10 | 13 | 17 | 22 | 24 | 25 => def_base(ltype),
        _ => None,
    }
}

/// The table types of `DefFromExits` by exit mask (W 1, E 2, S 4, N 8; every other mask 0):
/// the corner tables of 14, 15, 23, 32 and the Act V lava table of 35 (maze.md Constants). [C]
fn table_def(ltype: i32, mask: u32) -> Option<i32> {
    let corner = |sw: i32, se: i32, nw: i32, ne: i32| match mask {
        5 => sw,
        6 => se,
        9 => nw,
        10 => ne,
        _ => 0,
    };
    Some(match ltype {
        14 => corner(356, 355, 357, 354),
        15 => corner(360, 359, 361, 358),
        23 => corner(659, 660, 661, 662),
        32 => corner(1045, 1044, 1043, 1042),
        35 => match mask {
            8 => 1053,
            4 => 1054,
            2 => 1055,
            1 => 1056,
            3 => 1057,
            12 => 1058,
            _ => 0,
        },
        _ => return None,
    })
}

/// A `MazeSpecial` entry `{matchDef, def, idx, dir}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Special {
    pub match_def: i32,
    pub def: i32,
    pub idx: i32,
    pub dir: i32,
}

/// Entry `r` of a special table by the layout rule that 47 of the 50 tables follow (every
/// Act I table): with `m` the block's `DefFromExits` base and `b` the special's first record,
/// the dead end whose only exit is N, E, S, W (`matchDef` = m + 8, 2, 4, 1) for r = 0..3,
/// attached in the opposite direction (3, 0, 1, 2), `def` = b + 3, 1, 2, 0, `idx` -1. [C]
pub fn special(m: i32, b: i32, r: u32) -> Special {
    let r = (r & 3) as usize;
    Special { match_def: m + [8, 2, 4, 1][r], def: b + [3, 1, 2, 0][r], idx: -1, dir: [3, 0, 1, 2][r] }
}

/// Entry `r` of one of the three tables outside the rule (Baal Next, Baal Waypoint, Ice
/// Waypoint): the rule's `matchDef`, `dir` and `idx`, `def` = b + 0, 2, 1, 3. [C]
pub fn special_x(m: i32, b: i32, r: u32) -> Special {
    Special { def: b + [0, 2, 1, 3][(r & 3) as usize], ..special(m, b, r) }
}

/// The Temple tables as `(matchDef, def, dir)`, `idx` -1 (maze.md § D *Temple tables*):
/// Down has three entries, Waypoint four. [C]
const TEMPLE_DOWN: [(i32, i32, i32); 3] = [(1042, 1046, 1), (1043, 1047, 0), (1045, 1048, 3)];
const TEMPLE_WAYPOINT: [(i32, i32, i32); 4] = [(1042, 1049, 1), (1043, 1050, 0), (1045, 1052, 3), (1044, 1051, 2)];
/// Lair 64's Tight Spot, the single entry at `0x006F00E8`. [C]
const LAIR_TIGHT_SPOT: Special = Special { match_def: 485, def: 509, idx: -1, dir: 1 };
/// `g_RiverForgeSpecials`: Forge W, Forge E (no rotation). [C]
const RIVER_FORGE: [Special; 2] = [Special { match_def: 837, def: 853, idx: -1, dir: 2 }, Special { match_def: 838, def: 854, idx: -1, dir: 0 }];
/// Tee Prev records by `r` (types 17, 34). [C]
const TEE_PREV_17: [i32; 4] = [447, 444, 446, 445];
const TEE_PREV_34: [i32; 4] = [1075, 1077, 1076, 1074];
/// Hell start entries `{def, dir, idx}` by `e`, two each (maze.md § E5). [C]
const HELL_START: [[(i32, i32, i32); 2]; 4] =
    [[(1054, 1, 0), (1053, 3, 1)], [(1054, 1, 1), (1053, 3, 0)], [(1055, 0, 1), (1056, 2, 0)], [(1055, 0, 0), (1056, 2, 1)]];

/// Special tables: `(block base m, first record b)`. [C] (maze.md § D, the tables by block)
mod tables {
    pub const CAVE: i32 = 52;
    pub const CAVE_PREV: i32 = 83;
    pub const CAVE_DEN: i32 = 95;
    pub const CAVE_DOWN: i32 = 91;
    pub const CAVE_COLDCROW: i32 = 99;
    pub const CAVE_NEXT: i32 = 87;
    pub const CRYPT: i32 = 108;
    pub const CRYPT_PREV: i32 = 139;
    pub const CRYPT_BONEBREAK: i32 = 147;
    pub const CRYPT_CHEST: i32 = 151;
    pub const CRYPT_NEXT: i32 = 143;
    pub const BARRACKS: i32 = 167;
    pub const BARRACKS_NEXT: i32 = 198;
    pub const BARRACKS_FORGE: i32 = 202;
    pub const JAIL: i32 = 205;
    pub const JAIL_PREV: i32 = 236;
    pub const JAIL_CATH: i32 = 244;
    pub const JAIL_NEXT: i32 = 240;
    pub const JAIL_WAYPOINT: i32 = 248;
    pub const JAIL_PITSPAWN: i32 = 252;
    pub const CATA: i32 = 257;
    pub const CATA_NEXT: i32 = 291;
    pub const CATA_WAYPOINT: i32 = 295;
    pub const SEWER2: i32 = 301;
    pub const SEWER2_PREV: i32 = 332;
    pub const SEWER2_NEXT: i32 = 337;
    pub const SEWER2_WAYPOINT: i32 = 345;
    pub const SEWER2_RADAMENT: i32 = 341;
    pub const SEWER2_CHEST: i32 = 349;
    pub const TOMB: i32 = 413;
    pub const TOMB_NEXT: i32 = 448;
    pub const TOMB_WAYPOINT: i32 = 476;
    pub const TOMB_CHEST: i32 = 472;
    pub const TOMB_LEATHERARM: i32 = 464;
    pub const TOMB_CUBE: i32 = 456;
    pub const TOMB_TREASURE: i32 = 452;
    pub const TOMB_TALRASHA: i32 = 460;
    pub const TOMB_KAA: i32 = 468;
    pub const LAIR: i32 = 481;
    pub const LAIR_PREV: i32 = 497;
    pub const LAIR_NEXT: i32 = 501;
    pub const LAIR_TREASURE: i32 = 505;
    pub const ARCANE: i32 = 509;
    pub const ARCANE_SUMMONER: i32 = 525;
    pub const DUNGEON: i32 = 664;
    pub const DUNGEON_PREV: i32 = 695;
    pub const DUNGEON_NEXT: i32 = 699;
    pub const SEWER3: i32 = 704;
    pub const SEWER3_DRAIN: i32 = 739;
    pub const SEWER3_CHEST: i32 = 743;
    pub const DURANCE: i32 = 753;
    pub const DURANCE_PREV: i32 = 784;
    pub const DURANCE_WAYPOINT: i32 = 792;
    pub const DURANCE_NEXT: i32 = 788;
    pub const BAAL: i32 = 1058;
    pub const BAAL_NEXT: i32 = 1078;
    pub const BAAL_WAYPOINT: i32 = 1082;
    pub const ICE: i32 = 1002;
    pub const ICE_PREV: i32 = 1018;
    pub const ICE_NEXT: i32 = 1022;
    pub const ICE_DOWN: i32 = 1026;
    pub const ICE_THEME: i32 = 1030;
    pub const ICE_WAYPOINT: i32 = 1034;
}

#[derive(Clone, Debug)]
struct MRoom {
    rect: Rect,
    seed: Rng,
    def: i32,
    idx: i32,
    locked: bool,
    /// `{room, dir}`, prepended.
    adj: Vec<(usize, i32)>,
}

/// One maze room of the generator's output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MazeRoom {
    /// Absolute act tiles `(x, y, w, h)`, after the placement.
    pub rect: Rect,
    pub def: i32,
    /// Forced file index, -1 for none.
    pub idx: i32,
}

/// The window's result (maze.md Outputs).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MazeWindow {
    pub level: i32,
    /// The level rect; levels 28 and 107 set their own (the rooms' bounding box).
    pub rect: Rect,
    /// Newest first.
    pub rooms: Vec<MazeRoom>,
    /// R0's `+0x04` (the first room, created before the window).
    pub r0_init: u32,
    pub seed_window_in: Rng,
    pub seed_window_out: Rng,
    /// Level draws inside the window.
    pub window_draws: u64,
    /// Level 28: the adjacency node to level 27 `(level, dir)` (`LevelAdjAdd`, no draw).
    pub adj_add: Option<(i32, i32)>,
}

struct Maze<'a, 't> {
    act: &'a Act<'t>,
    lid: i32,
    ltype: i32,
    rooms_target: i32,
    size: [i32; 2],
    merge: i32,
    seed: Rng,
    rect: Rect,
    rooms: Vec<MRoom>,
    /// Room ids, newest first.
    list: Vec<usize>,
    r: u32,
    adj_add: Option<(i32, i32)>,
    /// Act `+0x094` (the true tomb) and `+0x484` (Kaa's tomb); 0 outside Act II.
    tombs: [i32; 2],
}

/// `RectGap` (maze.md B2): signed gaps on x and y; negative on both = overlap.
fn gap(a: &Rect, b: &Rect) -> (i32, i32) {
    let gx = if a[0] < b[0] { b[0] - a[2] - a[0] } else { a[0] - b[2] - b[0] };
    let gy = if a[1] < b[1] { b[1] - a[3] - a[1] } else { a[1] - b[3] - b[1] };
    (gx, gy)
}
fn overlap(a: &Rect, b: &Rect) -> bool {
    let (gx, gy) = gap(a, b);
    gx < 0 && gy < 0
}
/// `RectAdjDir(P, R)`: the side of P that R touches (0 W, 2 E, 1 N, 3 S) or -1. [C]
fn rect_adj_dir(p: &Rect, r: &Rect) -> i32 {
    if p[0] == r[0] + r[2] {
        0
    } else if r[0] == p[0] + p[2] {
        2
    } else if p[1] == r[1] + r[3] {
        1
    } else if r[1] == p[1] + p[3] {
        3
    } else {
        -1
    }
}

impl<'a, 't> Maze<'a, 't> {
    /// B1 `RoomCreate`: one level draw; the room seed `Init(L.low)` stepped once.
    fn create(&mut self) -> usize {
        let seed = room_create(&mut self.seed);
        self.rooms.push(MRoom { rect: [0, 0, self.size[0], self.size[1]], seed, def: 0, idx: -1, locked: false, adj: Vec::new() });
        self.rooms.len() - 1
    }
    /// B3 `Place`: beside P in direction d; no overlap with P's neighbours or any listed room.
    fn place(&mut self, r: usize, p: usize, d: i32) -> R<bool> {
        let [px, py, pw, ph] = self.rooms[p].rect;
        let (x, y) = match d {
            0 => (px - pw, py),
            1 => (px, py - ph),
            2 => (px + pw, py),
            3 => (px, py + ph),
            4 => (px - pw, py - ph),
            5 => (px + pw, py - ph),
            6 => (px + pw, py + ph),
            7 => (px - pw, py + ph),
            _ => return fatal(format!("MazeRoomPlace: direction {d}")),
        };
        self.rooms[r].rect[0] = x;
        self.rooms[r].rect[1] = y;
        let rr = self.rooms[r].rect;
        if self.rooms[p].adj.iter().any(|&(q, _)| overlap(&rr, &self.rooms[q].rect)) {
            return Ok(false);
        }
        Ok(!self.list.iter().any(|&q| q != r && q != p && overlap(&rr, &self.rooms[q].rect)))
    }
    /// `RoomFree`: unlinked from the list and from every adjacency list.
    fn free(&mut self, r: usize) {
        self.list.retain(|&q| q != r);
        for m in &mut self.rooms {
            m.adj.retain(|&(q, _)| q != r);
        }
    }
    /// B4 `AdjLink`.
    fn adj_link(&mut self, a: usize, b: usize, d: i32) {
        if !self.rooms[a].adj.iter().any(|&(q, _)| q == b) {
            self.rooms[a].adj.insert(0, (b, d));
        }
        if !self.rooms[b].adj.iter().any(|&(q, _)| q == a) {
            self.rooms[b].adj.insert(0, (a, (d - 2) & 3));
        }
    }
    /// `LevelRoomLink`: prepend.
    fn link(&mut self, r: usize) {
        self.list.insert(0, r);
    }
    /// B5 `DefFromExits`: base + exit mask; clears the lock and the forced index. [C]
    fn def_from_exits(&mut self, r: usize) -> R<()> {
        let mask = self.rooms[r].adj.iter().fold(0, |m, &(_, d)| {
            m | match d {
                0 => 1,
                1 => 8,
                2 => 2,
                3 => 4,
                _ => 0,
            }
        });
        let mut idx = -1;
        let def = if let Some(base) = def_base(self.ltype) {
            base + mask
        } else if self.ltype == 33 {
            if self.rooms_target == 1 { mask } else { 0x3EA + mask }
        } else if let Some(mut v) = table_def(self.ltype, mask as u32) {
            match (self.ltype, self.lid, v) {
                (15, 52, 361) => idx = 2,
                (15, 54, 361 | 359) => idx = 3,
                (23, 84, 662) => v = 664,
                (23, 85, 661) => v = 663,
                _ => {}
            }
            v
        } else {
            return unresolved(format!("maze level type {} (DefFromExits)", self.ltype));
        };
        if def != 0 {
            let m = &mut self.rooms[r];
            m.def = def;
            m.idx = idx;
            m.locked = false;
        }
        Ok(())
    }
    /// B6 `Merge`: a room draw per edge-sharing unlocked candidate, whatever `Merge` is. [C]
    fn merge(&mut self, r: usize) -> R<()> {
        if self.rooms[r].locked {
            return Ok(());
        }
        for p in self.list.clone() {
            if self.rooms[p].locked {
                continue;
            }
            let (gx, gy) = gap(&self.rooms[r].rect, &self.rooms[p].rect);
            if gx < 1 && gy < 1 && gx != gy && !self.rooms[r].adj.iter().any(|&(q, _)| q == p) {
                let v = self.rooms[p].seed.step() % 1000;
                if (v as i32) < self.merge {
                    let d = rect_adj_dir(&self.rooms[p].rect, &self.rooms[r].rect);
                    if d != -1 {
                        self.adj_link(p, r, d);
                        self.def_from_exits(p)?;
                    }
                }
            }
        }
        Ok(())
    }
    /// B7 `Grow`.
    fn grow(&mut self, p: usize, d: i32, merge: bool) -> R<Option<usize>> {
        let r = self.create();
        if !self.place(r, p, d)? {
            self.free(r);
            return Ok(None);
        }
        self.adj_link(p, r, d);
        if merge {
            self.merge(r)?;
        }
        self.link(r);
        self.def_from_exits(p)?;
        self.def_from_exits(r)?;
        Ok(Some(r))
    }
    /// A grow whose failure would leave a null parent (the straight-line start shapes). [C]
    fn grow_chain(&mut self, p: usize, d: i32) -> R<usize> {
        match self.grow(p, d, true)? {
            Some(r) => Ok(r),
            None => fatal("maze start shape: a placement failed (null parent)"),
        }
    }
    /// B8 `AddFixed`.
    fn add_fixed(&mut self, p: usize, d: i32, def: i32, idx: i32, recalc: bool) -> R<Option<usize>> {
        let r = self.create();
        if !self.place(r, p, d)? {
            self.free(r);
            return Ok(None);
        }
        self.adj_link(p, r, d);
        self.link(r);
        if recalc {
            self.def_from_exits(p)?;
        }
        let m = &mut self.rooms[r];
        m.locked = true;
        m.def = def;
        m.idx = idx;
        Ok(Some(r))
    }
    /// B9 `Probe`: a real room, created and freed; one level draw past the cheap tests. [C]
    fn probe(&mut self, r: usize, d: i32) -> R<bool> {
        if self.rooms[r].locked || self.rooms[r].adj.iter().any(|&(_, e)| e == d) {
            return Ok(false);
        }
        let t = self.create();
        if !self.place(t, r, d)? {
            self.free(t);
            return Ok(false);
        }
        self.adj_link(r, t, d);
        self.link(t);
        self.def_from_exits(t)?;
        self.free(t);
        Ok(true)
    }
    /// B10 `Find`: the extreme room in direction d that can grow there; strictly better only.
    fn find(&mut self, d: i32) -> R<Option<usize>> {
        let key = |m: &MRoom| match d {
            0 => m.rect[0],
            1 => m.rect[1],
            2 => -m.rect[0],
            _ => -m.rect[1],
        };
        let mut best: Option<usize> = None;
        for r in self.list.clone() {
            if best.is_none_or(|b| key(&self.rooms[r]) < key(&self.rooms[b])) && self.probe(r, d)? {
                best = Some(r);
            }
        }
        Ok(best)
    }
    /// D1 `SpecialPlace` from entry `r` of the table `(m, b)`, then `r <- (r + 1) & 3`.
    fn special_place(&mut self, m: i32, b: i32) -> R<()> {
        let e = special(m, b, self.r);
        self.special_entry(e)?;
        self.r = (self.r + 1) & 3;
        Ok(())
    }
    fn special_entry(&mut self, e: Special) -> R<()> {
        if let Some(r) = self.list.iter().copied().find(|&q| !self.rooms[q].locked && self.rooms[q].def == e.match_def) {
            let m = &mut self.rooms[r];
            m.locked = true;
            m.def = e.def;
            m.idx = e.idx;
            return Ok(());
        }
        // D2 Attach: a level draw per candidate tried. [C]; no room able to take it: [I].
        for p in self.list.clone() {
            if self.rooms[p].locked {
                continue;
            }
            let r = self.create();
            if self.place(r, p, e.dir)? {
                self.adj_link(p, r, e.dir);
                self.link(r);
                self.def_from_exits(p)?;
                let m = &mut self.rooms[r];
                m.locked = true;
                m.def = e.def;
                m.idx = e.idx;
                return Ok(());
            }
            self.free(r);
        }
        Ok(())
    }
    /// D1 from the exception tables (Baal Next/Waypoint, Ice Waypoint), then rotate.
    fn special_place_x(&mut self, m: i32, b: i32) -> R<()> {
        let e = special_x(m, b, self.r);
        self.special_entry(e)?;
        self.r = (self.r + 1) & 3;
        Ok(())
    }
    /// D1 from an explicit entry, then rotate (`rotate` false: the River of Flame forge).
    fn special_fixed(&mut self, e: Special, rotate: bool) -> R<()> {
        self.special_entry(e)?;
        if rotate {
            self.r = (self.r + 1) & 3;
        }
        Ok(())
    }
    /// The Temple table entry `r` (maze.md § D *Temple tables*), then rotate. [C]
    fn special_temple(&mut self, table: &[(i32, i32, i32)]) -> R<()> {
        let Some(&(match_def, def, dir)) = table.get(self.r as usize) else {
            return fatal(format!("Temple special: entry {} of a {}-entry table", self.r, table.len()));
        };
        self.special_fixed(Special { match_def, def, idx: -1, dir }, true)
    }
    /// E2 `Tee` (types 17, 34): one level draw, three grows from R0, R0 locked as the Prev record.
    fn tee(&mut self, r0: usize, prev: &[i32; 4]) -> R<()> {
        let mut r = self.seed.step() & 3;
        for _ in 0..3 {
            self.grow(r0, r as i32, true)?;
            r = (r + 1) & 3;
        }
        let m = &mut self.rooms[r0];
        m.def = prev[r as usize];
        m.locked = true;
        m.idx = -1;
        Ok(())
    }
    /// E4 `Arcane` (level 74): one level draw, four arms of straight grows; the arm rooms take
    /// the forced index `(a + r) & 3`, R0 index 4. A failed placement of a recorded room leaves a
    /// null parent (fatal); the two dead ends per arm are not recorded.
    fn arcane(&mut self, r0: usize) -> R<()> {
        let r = self.seed.step() & 3;
        let mut arms = Vec::new();
        for a in 0..4i32 {
            let (a1, a2, a3) = ((a + 1) & 3, (a + 2) & 3, (a + 3) & 3);
            let mut s = Vec::new();
            let mut cur = r0;
            for dd in [a, a, a3, a, a, a, a, a1] {
                cur = self.grow_chain(cur, dd)?;
                s.push(cur);
            }
            self.grow(cur, a, true)?;
            cur = self.grow_chain(cur, a1)?;
            s.push(cur);
            for _ in 0..2 {
                cur = self.grow_chain(cur, a2)?;
                s.push(cur);
            }
            self.grow(cur, a3, true)?;
            for _ in 0..2 {
                cur = self.grow_chain(cur, a2)?;
                s.push(cur);
            }
            arms.push(s);
        }
        for (a, s) in arms.iter().enumerate() {
            for &q in s {
                self.rooms[q].idx = ((a as u32 + r) & 3) as i32;
            }
        }
        self.rooms[r0].idx = 4;
        Ok(())
    }
    /// E5 `HellStart` (type 35): a ROOM draw on R0's seed picks the entry pair; two fixed rooms
    /// with parent recalculation; then E6 `FillAround(836)` over every room.
    fn hell_start(&mut self, r0: usize) -> R<()> {
        let e = (self.rooms[r0].seed.step() & 3) as usize;
        for (def, dir, idx) in HELL_START[e] {
            self.add_fixed(r0, dir, def, idx, true)?;
        }
        self.fill_around(836, None)
    }
    /// E6 `FillAround(def, exclude)`: every room as the list is now, 8 directions each, a level
    /// draw per try; fillers are locked as `def`, no `DefFromExits`.
    fn fill_around(&mut self, def: i32, exclude: Option<usize>) -> R<()> {
        for p in self.list.clone() {
            if Some(p) == exclude {
                continue;
            }
            for d in 0..8 {
                let r = self.create();
                if self.place(r, p, d)? {
                    self.adj_link(p, r, d);
                    self.link(r);
                    let m = &mut self.rooms[r];
                    m.locked = true;
                    m.def = def;
                    m.idx = -1;
                } else {
                    self.free(r);
                }
            }
        }
        Ok(())
    }
    /// A `Find` whose empty result would be a null parent. [C]
    fn find_some(&mut self, d: i32, what: &str) -> R<usize> {
        match self.find(d)? {
            Some(p) => Ok(p),
            None => fatal(format!("{what}: no room found (null parent)")),
        }
    }
    /// An `AddFixed` whose failure would be a null parent. [C]
    fn add_fixed_some(&mut self, p: usize, d: i32, def: i32, idx: i32, what: &str) -> R<usize> {
        match self.add_fixed(p, d, def, idx, true)? {
            Some(r) => Ok(r),
            None => fatal(format!("{what}: placement failed (null parent)")),
        }
    }
    /// F2 Sewers A2 finisher (type 13): the `a` draw (unused but on level 47), `r`, then the
    /// dock path (47) or the specials of the level.
    fn sewer_a2(&mut self) -> R<()> {
        use tables::*;
        let a = ((self.seed.step() & 1) * 2 | 1) as i32;
        self.r = self.seed.step() & 3;
        match self.lid {
            47 => {
                let p = self.find_some(1, "Sewers A2 dock path")?;
                let r1 = self.grow_chain(p, 1)?;
                let r2 = self.grow_chain(r1, 1)?;
                self.add_fixed_some(r2, 0, 333, 0, "Sewers A2 Prev E")?;
                let p = self.find_some(2, "Sewers A2 dock path")?;
                let r1 = self.grow_chain(p, 2)?;
                let r2 = self.grow_chain(r1, 2)?;
                let dock = self.add_fixed_some(r2, a, 336, 0, "Sewers A2 dock")?;
                let r = self.create();
                if self.place(r, dock, a)? {
                    self.adj_link(dock, r, a);
                    self.link(r);
                    self.def_from_exits(r)?;
                } else {
                    self.free(r);
                }
                self.special_place(SEWER2, SEWER2_NEXT)
            }
            48 => {
                self.special_place(SEWER2, SEWER2_PREV)?;
                self.special_place(SEWER2, SEWER2_WAYPOINT)?;
                self.special_place(SEWER2, SEWER2_NEXT)
            }
            49 => {
                self.special_place(SEWER2, SEWER2_PREV)?;
                self.special_place(SEWER2, SEWER2_RADAMENT)
            }
            65 => {
                self.special_place(SEWER2, SEWER2_PREV)?;
                self.special_place(SEWER2, SEWER2_CHEST)
            }
            _ => Ok(()),
        }
    }
    /// F3 Tomb finisher (type 17): `r` from the tee's Prev record (no draw), then the
    /// specials of the level and of the act's tomb roles.
    fn tomb_finisher(&mut self) -> R<()> {
        use tables::*;
        let p = self.list.iter().copied().find(|&q| self.rooms[q].def > 428);
        self.r = match p.map(|q| self.rooms[q].def) {
            Some(444) => 3,
            Some(445) => 1,
            Some(446) => 0,
            Some(447) => 2,
            d => return fatal(format!("tomb finisher: first room with Def > 428 is {d:?}")),
        };
        let lid = self.lid;
        if (55..=58).contains(&lid) {
            self.special_place(TOMB, TOMB_NEXT)?;
        }
        if lid == 57 {
            self.special_place(TOMB, TOMB_WAYPOINT)?;
        }
        if lid == 59 || lid == 61 {
            self.special_place(TOMB, TOMB_CHEST)?;
        }
        if (66..=72).contains(&lid) && lid != self.tombs[0] {
            self.special_place(TOMB, TOMB_CHEST)?;
        }
        if lid == 59 {
            self.special_place(TOMB, TOMB_LEATHERARM)?;
        }
        if lid == 60 {
            self.special_place(TOMB, TOMB_CUBE)?;
        }
        if lid == 59 || lid == 61 {
            self.special_place(TOMB, TOMB_TREASURE)?;
        }
        if lid == self.tombs[0] {
            self.special_place(TOMB, TOMB_TALRASHA)?;
        }
        if lid == self.tombs[1] {
            self.special_place(TOMB, TOMB_KAA)?;
        }
        Ok(())
    }
    /// G3 `MazeRiverOfFlame` (level 107) against level 108: Lava Warp N, Bridge 1, two Bridge 2
    /// rooms, the forge, the lava fillers, then the shift beside level 108; the level rect
    /// becomes the rooms' bounding box. In act index 4 nothing is placed ([I]).
    fn river(&mut self) -> R<()> {
        if self.act.index == 4 {
            return Ok(());
        }
        let p = self.find_some(3, "MazeRiverOfFlame")?;
        self.add_fixed_some(p, 3, 852, -1, "MazeRiverOfFlame Lava Warp N")?;
        let p = self.find_some(1, "MazeRiverOfFlame")?;
        let mut b = self.add_fixed_some(p, 1, 855, -1, "MazeRiverOfFlame Bridge 1")?;
        for _ in 0..2 {
            let r = self.create();
            if !self.place(r, b, 1)? {
                return fatal("MazeRiverOfFlame: bridge placement failed (null parent)");
            }
            self.adj_link(b, r, 1);
            self.link(r);
            let m = &mut self.rooms[r];
            m.locked = true;
            m.def = 856;
            m.idx = -1;
            b = r;
        }
        self.adj_add = Some((108, 1));
        let r = (self.seed.step() & 1) as usize;
        self.special_fixed(RIVER_FORGE[r], false)?;
        self.fill_around(836, Some(b))?;
        let q = level_rect(self.act, 108)?;
        let [bx, by, bw, _] = self.rooms[b].rect;
        self.shift(q[0] + 2 * bw - bx, q[1] + q[3] - by);
        self.rect = self.bbox();
        Ok(())
    }
    /// E1 `Ring(n)`.
    fn ring(&mut self, r0: usize, n: i32) -> R<()> {
        let mut cur = r0;
        for (d, k) in [(1, n - 1), (0, n - 1), (3, n - 1), (2, n - 2)] {
            for _ in 0..k {
                cur = self.grow_chain(cur, d)?;
            }
        }
        self.adj_link(cur, r0, 2);
        self.def_from_exits(cur)?;
        self.def_from_exits(r0)
    }
    /// C1 `MazeGrow`.
    fn growth(&mut self) -> R<()> {
        // C1: the true tomb grows to 3x, Kaa's tomb to 2x (act +0x094, +0x484). [C]
        let mut target = self.rooms_target;
        if self.lid == self.tombs[0] {
            target *= 3;
        }
        if self.lid == self.tombs[1] {
            target *= 2;
        }
        while (self.list.len() as i32) < target {
            let k = self.seed.range(self.list.len() as i32) as usize;
            let p = self.list[k];
            let d = (self.rooms[p].seed.step() & 3) as i32;
            if !self.rooms[p].locked {
                self.grow(p, d, true)?;
            }
        }
        Ok(())
    }
    fn bbox(&self) -> Rect {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for &q in &self.list {
            let [x, y, w, h] = self.rooms[q].rect;
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + w);
            y1 = y1.max(y + h);
        }
        [x0, y0, x1 - x0, y1 - y0]
    }
    fn shift(&mut self, dx: i32, dy: i32) {
        for &q in &self.list {
            self.rooms[q].rect[0] += dx;
            self.rooms[q].rect[1] += dy;
        }
    }
    /// G1 `MazeLevelPlace`.
    fn level_place(&mut self) -> R<()> {
        let [x0, y0, w, h] = self.bbox();
        if self.rect[2] < w || self.rect[3] < h {
            return fatal(format!("MazeLevelPlace: rooms {w}x{h} exceed the level rect {:?}", self.rect));
        }
        self.shift(self.rect[0] - x0, self.rect[1] - y0);
        Ok(())
    }
    /// G2 `MazeBarracksPlace` (level 28) against level 27.
    fn barracks_place(&mut self) -> R<()> {
        use tables::*;
        let k = preset_level_index(self.act, 27)?;
        let d = match k {
            0 => 2,
            1 => 3,
            2 => 0,
            _ => return fatal(format!("MazeBarracksPlace: level 27 index {k}")),
        };
        let Some(p) = self.find(d)? else { return fatal("MazeBarracksPlace: no room found (null parent)") };
        let Some(c) = self.add_fixed(p, d, 167, k, true)? else {
            return fatal("MazeBarracksPlace: Court Connect placement failed (null parent)");
        };
        self.adj_add = Some((27, d));
        let [sx, sy] = self.size;
        let q = level_rect(self.act, 27)?;
        let [cx, cy, _, _] = self.rooms[c].rect;
        let (dx, dy) = match k {
            0 => (q[0] - cx - sx, q[1] + q[3] / 2 - cy),
            1 => (q[0] + q[2] / 2 - cx - 6, q[1] - cy - sy),
            _ => (q[0] + q[2] - cx, q[1] + q[3] / 2 - cy + 1),
        };
        self.r = k as u32;
        let b = self.seed.step();
        if b & 1 != 0 {
            self.special_place(BARRACKS, BARRACKS_NEXT)?;
            self.special_place(BARRACKS, BARRACKS_FORGE)?;
        } else {
            self.special_place(BARRACKS, BARRACKS_FORGE)?;
            self.special_place(BARRACKS, BARRACKS_NEXT)?;
        }
        self.shift(dx, dy);
        self.rect = self.bbox();
        Ok(())
    }
    /// H1 `MazeThemes`: 31 level draws on the theme types (not level 8). [C]
    fn themes(&mut self) -> R<()> {
        let Some(base) = theme_base(self.ltype) else { return Ok(()) };
        if self.lid == 8 {
            return Ok(());
        }
        let mut s = self.seed.step() % 15;
        let count = self.list.len() as i32;
        let mut want = (count / 5 + 1).max(2);
        let mut tries = 2 * count;
        let mut perm: [i32; 15] = std::array::from_fn(|i| i as i32);
        for _ in 0..15 {
            let a = (self.seed.step() % 15) as usize;
            let b = (self.seed.step() % 15) as usize;
            perm.swap(a, b);
        }
        while want > 0 && tries > 0 {
            let v = base + perm[s as usize];
            if let Some(r) = self.list.iter().copied().find(|&q| !self.rooms[q].locked && self.rooms[q].def == v) {
                let m = &mut self.rooms[r];
                m.locked = true;
                m.def = v + 15;
                m.idx = -1;
                want -= 1;
            }
            tries -= 1;
            s = (s + 1) % 15;
        }
        Ok(())
    }
}

/// `MazeLevelBuild`'s window (maze.md § A) for a maze level of any act: R0 (one level draw before
/// the window), the chain of the level type (§ E, C, F), the placement (§ G) and the themes
/// (§ H). The level seed is `Init(base + id)` (`LevelInit`).
pub fn maze_window(act: &Act, lid: i32) -> R<(MazeWindow, Rng)> {
    use tables::*;
    let t = act.t;
    let row = t.level(lid)?;
    if row.drlg != 1 {
        return Err(GenError::Data(format!("level {lid} ({}) has DrlgType {}, not a maze", row.name, row.drlg)));
    }
    let mz = t.lvlmaze.get(&lid).ok_or_else(|| GenError::Fatal(format!("LvlMazeByLevel: no row for level {lid}")))?;
    let rect = level_rect(act, lid)?;
    let mut m = Maze {
        act,
        lid,
        ltype: row.ltype,
        rooms_target: mz.rooms[act.diff],
        size: [mz.sx, mz.sy],
        merge: mz.merge,
        seed: act.level_seed(lid),
        rect,
        rooms: Vec::new(),
        list: Vec::new(),
        r: 0,
        adj_add: None,
        tombs: act.tombs.unwrap_or([0, 0]),
    };
    // A1: R0, centred, linked; the window starts after its draw.
    let r0 = m.create();
    m.rooms[r0].rect[0] = rect[0] + (rect[2] - mz.sx) / 2;
    m.rooms[r0].rect[1] = rect[1] + (rect[3] - mz.sy) / 2;
    m.link(r0);
    let r0_init = m.rooms[r0].seed.low;
    let seed_window_in = m.seed.clone();
    let draws0 = m.seed.draws;
    match row.ltype {
        3 => {
            m.growth()?;
            m.r = m.seed.step() & 3;
            m.special_place(CAVE, CAVE_PREV)?;
            if lid == 8 {
                m.special_place(CAVE, CAVE_DEN)?;
            } else {
                m.special_place(CAVE, CAVE_DOWN)?;
            }
            if lid == 9 {
                m.special_place(CAVE, CAVE_COLDCROW)?;
            }
            if lid == 10 {
                m.special_place(CAVE, CAVE_NEXT)?;
            }
        }
        4 => {
            m.growth()?;
            m.r = m.seed.step() & 3;
            m.special_place(CRYPT, CRYPT_PREV)?;
            match lid {
                18 => m.special_place(CRYPT, CRYPT_BONEBREAK)?,
                19 | 133 => m.special_place(CRYPT, CRYPT_CHEST)?,
                21..=24 => m.special_place(CRYPT, CRYPT_NEXT)?,
                _ => {}
            }
        }
        7 => {
            m.ring(r0, 2)?;
            m.growth()?;
        }
        8 => {
            m.ring(r0, 2)?;
            m.growth()?;
            m.r = m.seed.step() & 3;
            m.special_place(JAIL, JAIL_PREV)?;
            match lid {
                29 => m.special_place(JAIL, JAIL_WAYPOINT)?,
                30 => m.special_place(JAIL, JAIL_PITSPAWN)?,
                _ => {}
            }
            if lid == 31 {
                m.special_place(JAIL, JAIL_CATH)?;
            } else {
                m.special_place(JAIL, JAIL_NEXT)?;
            }
        }
        10 => {
            // E3: the catacombs start; R0 relocked after its growth.
            if lid == 34 {
                for d in [1, 2, 3, 0] {
                    m.grow_chain(r0, d)?;
                }
                m.rooms[r0].def = 290;
            } else {
                let b = m.seed.step() & 1;
                if b == 0 {
                    m.grow_chain(r0, 1)?;
                    m.grow_chain(r0, 3)?;
                    m.rooms[r0].def = 289;
                } else {
                    m.grow_chain(r0, 0)?;
                    m.grow_chain(r0, 2)?;
                    m.rooms[r0].def = 288;
                }
            }
            m.rooms[r0].locked = true;
            m.rooms[r0].idx = -1;
            m.growth()?;
            m.r = m.seed.step() & 3;
            m.special_place(CATA, CATA_NEXT)?;
            if lid == 35 {
                m.special_place(CATA, CATA_WAYPOINT)?;
            }
        }
        13 => {
            m.ring(r0, 2)?;
            m.growth()?;
            m.sewer_a2()?;
        }
        14 | 15 | 23 => m.ring(r0, 2)?,
        17 => {
            if lid == 61 {
                // Level 61: R0 locked as 480 `Tomb Tainted Sun X`; no tee, growth or finisher.
                let r = &mut m.rooms[r0];
                r.locked = true;
                r.def = 480;
                r.idx = -1;
            } else {
                m.tee(r0, &TEE_PREV_17)?;
                m.growth()?;
                m.tomb_finisher()?;
            }
        }
        18 => {
            m.ring(r0, 2)?;
            m.growth()?;
            m.r = m.seed.step() & 3;
            if lid == 64 {
                m.special_fixed(LAIR_TIGHT_SPOT, true)?;
                m.r = 3;
                m.special_place(LAIR, LAIR_TREASURE)?;
            } else {
                m.special_place(LAIR, LAIR_NEXT)?;
            }
            m.special_place(LAIR, LAIR_PREV)?;
        }
        19 => {
            m.arcane(r0)?;
            m.r = m.seed.step() & 3;
            m.special_place(ARCANE, ARCANE_SUMMONER)?;
        }
        22 => {
            m.ring(r0, 2)?;
            m.growth()?;
            m.r = m.seed.step() & 3;
            m.special_place(DURANCE, DURANCE_PREV)?;
            if lid == 101 {
                m.special_place(DURANCE, DURANCE_WAYPOINT)?;
                m.special_place(DURANCE, DURANCE_NEXT)?;
            }
            if lid == 100 {
                m.special_place(DURANCE, DURANCE_NEXT)?;
            }
        }
        24 => {
            m.ring(r0, 2)?;
            m.growth()?;
            m.r = m.seed.step() & 3;
            m.special_place(DUNGEON, DUNGEON_PREV)?;
            m.special_place(DUNGEON, DUNGEON_NEXT)?;
        }
        25 => {
            if lid == 92 {
                // F4: Ring(5), then the four corners relocked.
                m.ring(r0, 5)?;
                for (want, new) in [(0x2C5, 735), (0x2C6, 736), (0x2C9, 737), (0x2CA, 738)] {
                    let Some(q) = m.list.iter().copied().find(|&q| !m.rooms[q].locked && m.rooms[q].def == want) else {
                        return fatal(format!("level 92: no ring room with Def {want}"));
                    };
                    let r = &mut m.rooms[q];
                    r.locked = true;
                    r.def = new;
                    r.idx = -1;
                }
            } else {
                m.ring(r0, 2)?;
            }
            m.growth()?;
            m.r = m.seed.step() & 3;
            m.special_place(SEWER3, SEWER3_DRAIN)?;
            m.special_place(SEWER3, SEWER3_CHEST)?;
        }
        28 => m.growth()?,
        32 => {
            m.ring(r0, 2)?;
            m.r = m.seed.step() % 3;
            if lid != 124 {
                m.special_temple(&TEMPLE_DOWN)?;
            }
            if lid == 123 {
                m.special_temple(&TEMPLE_WAYPOINT)?;
            }
        }
        33 => {
            if matches!(lid, 114 | 116 | 119) {
                // Single-room Ice levels: R0 locked, no growth, no finisher.
                let def = match lid {
                    114 => {
                        if m.seed.range(2) == 1 {
                            1038
                        } else {
                            1039
                        }
                    }
                    116 => 1040,
                    _ => 1041,
                };
                let r = &mut m.rooms[r0];
                r.locked = true;
                r.def = def;
                r.idx = -1;
            } else {
                m.ring(r0, 2)?;
                m.growth()?;
                m.r = m.seed.step() & 3;
                m.special_place(ICE, ICE_PREV)?;
                m.special_place(ICE, ICE_NEXT)?;
                m.special_place(ICE, ICE_DOWN)?;
                if lid == 115 {
                    m.special_place(ICE, ICE_THEME)?;
                }
                if matches!(lid, 113 | 115 | 118) {
                    m.special_place_x(ICE, ICE_WAYPOINT)?;
                }
            }
        }
        34 => {
            m.tee(r0, &TEE_PREV_34)?;
            m.growth()?;
            m.r = m.seed.step() & 3;
            m.special_place_x(BAAL, BAAL_NEXT)?;
            if lid == 129 {
                m.special_place_x(BAAL, BAAL_WAYPOINT)?;
            }
        }
        35 => m.hell_start(r0)?,
        lt => return unresolved(format!("maze level type {lt} (level {lid}) is not modelled")),
    }
    if lid == 28 {
        m.barracks_place()?;
    } else if lid == 107 {
        m.river()?;
    } else {
        m.level_place()?;
    }
    m.themes()?;
    let rooms = m.list.iter().map(|&q| MazeRoom { rect: m.rooms[q].rect, def: m.rooms[q].def, idx: m.rooms[q].idx }).collect();
    let window = MazeWindow {
        level: lid,
        rect: m.rect,
        rooms,
        r0_init,
        seed_window_in,
        seed_window_out: m.seed.clone(),
        window_draws: m.seed.draws - draws0,
        adj_add: m.adj_add,
    };
    Ok((window, m.seed))
}

/// `MazeLevelBuild` (README step 9): the window, then `MazeLevelRooms` per maze room, newest
/// first (9a): the instance draw `Range(Files)`, `MazePresetFile` (9b: the forced index, else
/// the per-build rotation of the defs strictly between the type base and base + 16), the
/// map-scan drop rolls when `Scan` or `Pops` is set, then the preset rooms: one room over the
/// instance when it is at most 12 x 12 (`single`), else 8 x 8 rooms rows outer. [C]
///
/// Pieces are in conversion order and rooms in creation order (the level's room list is that
/// order reversed). A piece's level-local tile origin is `origin`; its `cell` is that origin
/// / 8 and is exact only when the origin is a multiple of 8.
pub fn generate_maze_level(src: &mut dyn AssetSource, act: &Act, lid: i32) -> R<(LevelLayout, MazeWindow)> {
    let t = act.t;
    let row = t.level(lid)?;
    let (window, mut seed) = maze_window(act, lid)?;
    let rect = window.rect;
    let base = rotation_base(row.ltype);
    let mut rotations: BTreeMap<i32, (i32, i32)> = BTreeMap::new();
    let mut pieces = Vec::new();
    let mut rooms = Vec::new();
    let draws0 = seed.draws;
    for mr in &window.rooms {
        let p = t.prest(mr.def)?;
        // 9a / step 4: the instance draw.
        let mut idx = seed.range(p.files) as i32;
        // 9b MazePresetFile.
        if mr.idx != -1 {
            idx = mr.idx;
        } else if let Some(b) = base {
            if b < mr.def && mr.def < b + 16 {
                let node = rotations.entry(mr.def).or_insert_with(|| (p.files, seed.range(p.files) as i32));
                if node.0 == 0 {
                    return fatal(format!("MazePresetFile: Def {} has Files 0 (division by zero)", mr.def));
                }
                node.1 = (node.1 + 1) % node.0;
                idx = node.1;
            }
        }
        let ds1 = p.file.get(idx as usize).cloned().unwrap_or_default();
        let (w, h) = if p.sx != 0 && p.sy != 0 { (p.sx, p.sy) } else { (mr.rect[2], mr.rect[3]) };
        // 5a: the map-scan drop rolls.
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
        let k = pieces.len();
        let origin = [mr.rect[0] - rect[0], mr.rect[1] - rect[1]];
        let single = mr.rect[2] <= 12 && mr.rect[3] <= 12;
        let mut room_seeds = Vec::new();
        let mut add_room = |seed: &mut Rng, x0: i32, y0: i32, rw: i32, rh: i32| {
            let r = room_create(seed);
            room_seeds.push(r.low);
            rooms.push(RoomOut {
                cell: [(origin[0] + x0) / 8, (origin[1] + y0) / 8],
                init_seed: r.low,
                piece: Some(k),
                sub_pass: 0,
                post_seed: [r.low, r.high],
                flags: 0,
                dt1_mask: p.dt1_mask,
                grids: None,
                rect: Some([mr.rect[0] + x0, mr.rect[1] + y0, rw, rh]),
            });
        };
        if single {
            add_room(&mut seed, 0, 0, w, h);
        } else {
            for y0 in (0..h).step_by(8) {
                for x0 in (0..w).step_by(8) {
                    add_room(&mut seed, x0, y0, (w - x0).min(8), (h - y0).min(8));
                }
            }
        }
        pieces.push(PieceOut {
            def: p.def,
            name: p.name.clone(),
            file: idx as u32,
            ds1,
            cell: [origin[0] / 8, origin[1] / 8],
            size_tiles: [p.sx, p.sy],
            flags: 0,
            drop_draws,
            room_seeds,
            instance_size: Some([w, h]),
            origin: Some(origin),
            single_room: single,
        });
    }
    let layout = LevelLayout {
        map_seed: act.map_seed,
        difficulty: act.diff,
        act: act.index,
        level: lid,
        level_type: row.ltype,
        name: row.name.clone(),
        rect,
        cells: [(rect[2] + 7) / 8, (rect[3] + 7) / 8],
        vis: act.vis(lid),
        adj: Vec::new(),
        flags_in: 0,
        flags_out: 0,
        seed_in: act.level_seed(lid),
        seed_window_out: window.seed_window_out.clone(),
        window_draws: window.window_draws,
        room_draws: seed.draws - draws0,
        seed_rooms_out: seed,
        pieces,
        rooms,
        roads: Vec::new(),
        grid_cell: Vec::new(),
        grid_def: Vec::new(),
        grid0: Vec::new(),
        hits: BTreeMap::new(),
        sub_files: Vec::new(),
    };
    Ok((layout, window))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generation::outdoor_official::{act1_create, generate_level, Tables};
    use crate::generation::warps::{level_warps, warp_pair, PairKind};

    fn data() -> (crate::generation::assembly::Roots, Tables) {
        let root = std::env::var("D2R_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        d2r_assets::gamefiles::require();
        let mut src = crate::generation::assembly::Roots::layout(&root).expect("roots");
        let t = Tables::load(&mut src).expect("tables");
        (src, t)
    }

    fn list(w: &MazeWindow) -> Vec<(i32, [i32; 2])> {
        w.rooms.iter().map(|r| (r.def, [r.rect[0], r.rect[1]])).collect()
    }

    #[test]
    fn special_table_rule() {
        // maze.md § D: Cave Prev (m 52, b 83), entry 3 = {53 -> 83, dir 2}; Den entry 0 = {60 -> 98, dir 3}.
        assert_eq!(special(52, 83, 3), Special { match_def: 53, def: 83, idx: -1, dir: 2 });
        assert_eq!(special(52, 95, 0), Special { match_def: 60, def: 98, idx: -1, dir: 3 });
        assert_eq!(special(52, 99, 1), Special { match_def: 54, def: 100, idx: -1, dir: 0 });
    }

    /// maze.md worked example 1 and the README worked example: Den of Evil, map seed 12345, normal.
    #[test]
    fn worked_example_den_of_evil() {
        let (mut src, t) = data();
        let act = act1_create(&t, 12345, 0).unwrap();
        let (w, _) = maze_window(&act, 8).unwrap();
        assert_eq!(w.rect, [1500, 1000, 200, 200]);
        assert_eq!(w.seed_window_in.fmt(), "E18C3A55:0090CE8A");
        assert_eq!(w.r0_init, 0xC176B603);
        assert_eq!(list(&w), vec![(98, [1500, 1024]), (83, [1524, 1000]), (58, [1500, 1000])]);
        assert!(w.rooms.iter().all(|r| r.idx == -1 && r.rect[2] == 24 && r.rect[3] == 24));
        assert_eq!(w.seed_window_out.fmt(), "334AA35A:02E00A8C");
        assert_eq!(w.window_draws, 3);
        // Conversion (README steps 9a, 9b, 5).
        let (lay, _) = generate_maze_level(&mut src, &act, 8).unwrap();
        let p: Vec<_> = lay.pieces.iter().map(|p| (p.def, p.file, p.ds1.to_ascii_lowercase().replace('\\', "/"), p.room_seeds.len())).collect();
        assert_eq!(
            p,
            vec![
                (98, 0, "act1/caves/cavenspec.ds1".to_owned(), 9),
                (83, 1, "act1/caves/cavewpre2.ds1".to_owned(), 9),
                (58, 0, "act1/caves/cavese.ds1".to_owned(), 9),
            ]
        );
        assert_eq!(lay.pieces[0].room_seeds[0], 0x88CC16D3);
        assert_eq!(lay.pieces[1].room_seeds[0], 0x8E258975);
        assert_eq!(lay.pieces[1].origin, Some([24, 0]));
        assert_eq!(lay.rooms[9].rect, Some([1524, 1000, 8, 8]));
        assert!(lay.pieces.iter().all(|p| p.drop_draws == 0 && !p.single_room));
        assert_eq!(lay.rooms.len(), 27);
    }

    /// maze.md worked example 2 (Cave Level 1, map seed 2027, normal) and the warps.md worked
    /// example on the same level: points from rooms #35 and #38 (newest-first numbering), and
    /// the pairing with the Cold Plains cave mouth from our own outdoor model.
    #[test]
    fn worked_example_cave_level_1() {
        let (mut src, t) = data();
        let act = act1_create(&t, 2027, 0).unwrap();
        let (w, _) = maze_window(&act, 9).unwrap();
        assert_eq!(w.rect, [1500, 1300, 200, 200]);
        assert_eq!(w.seed_window_in.fmt(), "F0A5F27C:2FA59211");
        assert_eq!(w.window_draws, 44);
        assert_eq!(
            list(&w),
            vec![(100, [1500, 1324]), (94, [1524, 1348]), (83, [1572, 1300]), (74, [1524, 1324]), (73, [1548, 1300]), (61, [1548, 1324])]
        );
        assert_eq!(w.seed_window_out.fmt(), "DA8E82CF:13CC9FB4");
        let (lay, _) = generate_maze_level(&mut src, &act, 9).unwrap();
        assert!(lay.pieces[0].ds1.to_ascii_lowercase().ends_with("caveecrow.ds1"), "{}", lay.pieces[0].ds1);
        assert_eq!(lay.rooms.len(), 54);
        let w9 = level_warps(&mut src, &act, &lay).unwrap();
        let pts: Vec<_> = w9.points.iter().map(|p| p.subtile).collect();
        assert_eq!(pts, vec![[7880, 6520], [7640, 6840]]);
        let flagged: Vec<_> = w9.rooms.iter().filter(|r| r.flags != 0).map(|r| (53 - r.room, r.rect, r.flags)).collect();
        assert_eq!(flagged, vec![(38, [1524, 1364, 8, 8], 0x100), (35, [1572, 1300, 8, 8], 0x10)]);
        // Pairing with Cold Plains (warps.md worked example).
        let l3 = generate_level(&mut src, &act, 3).unwrap();
        let w3 = level_warps(&mut src, &act, &l3).unwrap();
        let a = warp_pair(&w3, 6, &w9, None).unwrap();
        assert_eq!((a.kind, a.dest_slot), (PairKind::Fallback, Some(0)));
        assert_eq!(w9.rooms[a.room.unwrap()].rect, [1572, 1300, 8, 8]);
        let b = warp_pair(&w9, 0, &w3, None).unwrap();
        assert_eq!((b.kind, b.dest_slot), (PairKind::Fallback, Some(6)));
        assert_eq!(w3.rooms[b.room.unwrap()].rect[..2], [1072, 952]);
    }

    /// Every Act I maze level builds on several seeds and difficulties. Invariants: the rooms
    /// do not overlap and lie in the level rect; the Barracks Court Connect touches level 27.
    #[test]
    fn act1_maze_levels_build() {
        let (mut src, t) = data();
        let levels = [8, 9, 10, 11, 12, 18, 19, 20, 21, 22, 23, 24, 25, 28, 29, 30, 31, 34, 35, 36];
        let mut built = 0;
        let mut barracks_k = std::collections::BTreeSet::new();
        for (seed, diff) in [(2027, 0), (12345, 0), (58, 0), (2, 0), (52, 0), (3101, 1), (777, 2)] {
            let act = act1_create(&t, seed, diff).unwrap();
            for lid in levels {
                if t.level(lid).unwrap().drlg != 1 {
                    continue;
                }
                let (lay, w) =
                    generate_maze_level(&mut src, &act, lid).unwrap_or_else(|e| panic!("seed {seed}/{diff} level {lid}: {e}"));
                let r = w.rect;
                for (i, a) in w.rooms.iter().enumerate() {
                    for b in &w.rooms[i + 1..] {
                        assert!(!overlap(&a.rect, &b.rect), "seed {seed} level {lid}: overlap");
                    }
                    assert!(
                        a.rect[0] >= r[0] && a.rect[1] >= r[1] && a.rect[0] + a.rect[2] <= r[0] + r[2] && a.rect[1] + a.rect[3] <= r[1] + r[3],
                        "seed {seed} level {lid}: room {:?} outside {:?}",
                        a.rect,
                        r
                    );
                }
                assert_eq!(lay.rooms.len(), lay.pieces.iter().map(|p| p.room_seeds.len()).sum::<usize>());
                if lid == 28 {
                    let q = level_rect(&act, 27).unwrap();
                    let c = w.rooms.iter().find(|m| m.def == 167).expect("Court Connect");
                    let (gx, gy) = gap(&c.rect, &q);
                    assert!(gx <= 0 && gy <= 0 && !(gx < 0 && gy < 0), "seed {seed}: Barracks {:?} vs 27 {:?}", c.rect, q);
                    assert_eq!(w.adj_add.map(|a| a.0), Some(27));
                    barracks_k.insert(c.idx);
                }
                built += 1;
            }
        }
        // 18 maze levels (20 and 25 are preset levels) x 7 seeds; seeds 2, 58 give level 27 index 0, 2 (maze.md G2).
        assert_eq!(built, 18 * 7);
        assert_eq!(barracks_k.into_iter().collect::<Vec<_>>(), vec![0, 1, 2]);
    }

    /// The Acts II-V maze levels (DrlgType 1, Levels.txt Act 1..4).
    const ACTS2TO5: [i32; 52] = [
        47, 48, 49, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 74, 84, 85, 86, 87,
        88, 89, 92, 100, 101, 107, 113, 114, 115, 116, 118, 119, 122, 123, 125, 126, 127, 128, 129, 130, 133, 135,
    ];

    /// Level 133 (Pandemonium 1, a type 4 crypt maze) places the chest room like the Crypt level 19.
    #[test]
    fn pandemonium_1_places_the_crypt_chest() {
        let (_, t) = data();
        let row = t.level(133).unwrap();
        for (seed, diff) in [(3101u32, 0usize), (12345, 1), (1557, 2), (2027, 0)] {
            let act = crate::generation::acts::act_create(&t, seed, diff, row.act as u8).unwrap();
            let (w, _) = maze_window(&act, 133).unwrap_or_else(|e| panic!("seed {seed}/{diff}: {e}"));
            assert!(w.rooms.iter().any(|r| (151..=154).contains(&r.def)), "seed {seed}/{diff}: no crypt chest room in {:?}", list(&w));
        }
    }

    /// The windows of every Acts II-V maze level on several map seeds and all difficulties
    /// (no IO). Invariants: the rooms do not overlap; outside the River of Flame they lie in
    /// the level rect; every room has a `Def`. [CPU, spec-derived]
    #[test]
    fn acts_2_to_5_maze_windows() {
        let (_, t) = data();
        let mut built = 0;
        for seed in [3101u32, 12345, 1557, 2027] {
            for diff in 0..3 {
                for lid in ACTS2TO5 {
                    let row = t.level(lid).unwrap();
                    assert_eq!(row.drlg, 1, "level {lid}");
                    let act = crate::generation::acts::act_create(&t, seed, diff, row.act as u8).unwrap();
                    let (w, _) = maze_window(&act, lid).unwrap_or_else(|e| panic!("seed {seed}/{diff} level {lid}: {e}"));
                    let r = w.rect;
                    for (i, a) in w.rooms.iter().enumerate() {
                        for b in &w.rooms[i + 1..] {
                            assert!(!overlap(&a.rect, &b.rect), "seed {seed}/{diff} level {lid}: overlap {:?} {:?}", a.rect, b.rect);
                        }
                        assert!(
                            a.rect[0] >= r[0] && a.rect[1] >= r[1] && a.rect[0] + a.rect[2] <= r[0] + r[2] && a.rect[1] + a.rect[3] <= r[1] + r[3],
                            "seed {seed}/{diff} level {lid}: room {:?} outside {:?}",
                            a.rect,
                            r
                        );
                        assert!(a.def > 0, "seed {seed}/{diff} level {lid}: room {:?} without Def", a.rect);
                    }
                    if lid == 107 && act.index == 3 {
                        // G3: Bridge 2 x2, the forge and the lava warp are placed.
                        assert_eq!(w.rooms.iter().filter(|m| m.def == 856).count(), 2, "seed {seed}/{diff}");
                        assert!(w.rooms.iter().any(|m| m.def == 852 || m.def == 853 || m.def == 854));
                        assert_eq!(w.adj_add.map(|a| a.0), Some(108));
                    }
                    built += 1;
                }
            }
        }
        assert_eq!(built, ACTS2TO5.len() * 12);
    }

    /// maze.md C1: map seed 1557 draws level 70 as the true tomb and 71 as Kaa's; `Rooms` is 6
    /// for every tomb, 70 grows to 18 rooms, 71 to 12, the plain tombs 66 and 68 end at 6 and
    /// 67 at 7 (its special attach adds one). [C]
    #[test]
    fn tomb_multipliers_map_seed_1557() {
        let (_, t) = data();
        let act = crate::generation::acts::act_create(&t, 1557, 0, 1).unwrap();
        assert_eq!(act.tombs, Some([70, 71]));
        let n = |lid| maze_window(&act, lid).unwrap().0.rooms.len();
        assert_eq!([n(66), n(67), n(68), n(70), n(71)], [6, 7, 6, 18, 12]);
    }
}
