//! teleport_rules: the Sorceress Teleport (skills.txt 54, `srvdofunc` 27) moves the caster.
//!
//! SOURCE (D2MOO 2eef3a65, MIT; pinned on wiki/Logic/SKILLS_SrvDo027_Teleport.md):
//! - `SKILLS_SrvDo027_Teleport` (SkillSor.cpp 898-917): the target is the target unit's position, else the
//!   path target (the click). The levels.txt row of the CASTER's level decides: `Teleport` 0 refuses; 2 refuses
//!   when `UNITS_TestCollisionByCoordinates(caster -> target, COLLIDE_MASK_PLAYER_FLYING)` hits; any other value
//!   (1 for every Act 1 level, installed levels.txt) runs no line test. Then `SUNIT_TeleportUnit(..., 0, 0)`.
//!   No range test (skills.txt 54 `range` none).
//! - `SUNIT_TeleportUnit` (SUnit.cpp 2356): no room at the target refuses; else
//!   `COLLISION_GetFreeCoordinates(room, target, UnitSizeX, 0x1C09, no neighbour rooms)`; no free cell refuses.
//! - `COLLISION_GetFreeCoordinatesImpl` (D2Collision.cpp 1599-1840, max distance 50, increment 1): the target is
//!   kept when its size-2 footprint (`CheckCollisionMaskWithAdjacentCells`: centre and 4 cardinal cells) is free.
//!   Otherwise square rings r = 1..=49: part A the columns x = sx - r, sx + r for y = sy - r ..= sy + r (y outer,
//!   ascending), part B the rows y = sy - r, sy + r for x = sx - r + 1 ..= sx + r - 1 (x outer, ascending); the
//!   lowest |dx| + |dy| wins (strict <, so the first found wins a tie); the search stops after the first ring
//!   that has any free cell. Cells without a room are skipped.
//!
//! Viewer mapping (HOST POLICY / HYPOTHESIS, wiki/Technical/Teleport movement.md):
//! - "room" = a cell of the plan collision grid with `known != 0`; the size-2 footprint test is
//!   [`CollisionGrid::player_walkable_cell`] (unknown neighbours count as blocked: HYPOTHESIS).
//! - The unit stands at the chosen sub-tile's centre (2 world units per sub-tile).
//! - The level line test (value 2) is a plain inclusive Bresenham cell walk vs mask 0x0804; the source's
//!   unit-size shift in `UNITS_TestCollision` is not ported (HYPOTHESIS; no Act 1 level uses value 2).
//! - The move runs at the cast's AnimationReleasePoint, the frame where cast runs every `srvdofunc`
//!   (PORT of the framework rule; StartUnitSkillStep 0.267 s vs release 0.333 s UNRESOLVED).
//! - `D2R_TELEPORT_MOVE=0` turns the move off (the cast then plays its overlay and sound only, as before).
use crate::walkability::{CollisionGrid, CELL_HD_UNITS, PLAYER_BLOCK_BITS};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

/// skills.txt id of Teleport.
pub const TELEPORT_SKILL: u32 = 54;
/// `COLLISION_GetFreeCoordinates` max distance (rings 1..MAX_DISTANCE-1), SOURCE.
pub const MAX_DISTANCE: i64 = 50;
/// Mask of the free-cell search: 0x1C09 (SOURCE, `SUNIT_TeleportUnit`); equal to the player path mask.
pub const FREE_MASK: u16 = 0x1C09;
/// `COLLIDE_MASK_PLAYER_FLYING` = DOOR (0x0800) | MISSILE_BARRIER (0x0004), SOURCE; the levels value 2 line test.
pub const FLYING_MASK: u16 = 0x0804;
/// Installed levels.txt path (read through the viewer's game-file reader).
pub const LEVELS_TXT: &str = "data/global/excel/levels.txt";

const _: () = assert!(FREE_MASK == PLAYER_BLOCK_BITS);

/// Why a teleport left the caster where it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// levels.txt `Teleport` 0 for the caster's level (SOURCE).
    LevelForbids { level: String },
    /// levels.txt `Teleport` 2 and the caster -> target line hits mask 0x0804 at `cell` (SOURCE rule, line walk HYPOTHESIS).
    LineBlocked { level: String, cell: [i64; 2] },
    /// No room at the target: the target cell is outside the grid or has no collision yet (known 0).
    NoRoom { cell: [i64; 2], why: &'static str },
    /// No cell with a free size-2 footprint within ring 49 (SOURCE).
    NoFreeCell { cell: [i64; 2] },
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LevelForbids { level } => write!(f, "levels.txt Teleport 0 for the caster's level {level} (SOURCE SrvDo027)"),
            Self::LineBlocked { level, cell } => write!(f, "levels.txt Teleport 2 for {level}: the caster-target line hits mask 0x0804 at sub-tile {cell:?} (SOURCE rule)"),
            Self::NoRoom { cell, why } => write!(f, "no room at target sub-tile {cell:?}: {why} (SOURCE SUNIT_TeleportUnit refuses)"),
            Self::NoFreeCell { cell } => write!(f, "no free size-2 cell within ring {} of sub-tile {cell:?} (SOURCE GetFreeCoordinates)", MAX_DISTANCE - 1),
        }
    }
}

/// Where the caster lands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// Requested target sub-tile.
    pub requested: [i64; 2],
    /// Chosen sub-tile.
    pub cell: [i64; 2],
    /// Search ring of the chosen cell (0 = the target itself was free).
    pub ring: i64,
    /// World (x, z) of the chosen sub-tile's centre.
    pub world: [f32; 2],
}

/// Sub-tile of a world (x, z) point.
pub fn cell_of_world(p: [f32; 2]) -> [i64; 2] {
    [(p[0] / CELL_HD_UNITS).floor() as i64, (p[1] / CELL_HD_UNITS).floor() as i64]
}

/// World (x, z) of a sub-tile's centre.
pub fn world_of_cell(c: [i64; 2]) -> [f32; 2] {
    [(c[0] as f32 + 0.5) * CELL_HD_UNITS, (c[1] as f32 + 0.5) * CELL_HD_UNITS]
}

fn has_room(grid: &CollisionGrid, c: [i64; 2]) -> bool {
    c[0] >= 0 && c[1] >= 0 && c[0] < grid.width as i64 && c[1] < grid.height as i64 && grid.known[c[1] as usize * grid.width as usize + c[0] as usize] != 0
}

/// `COLLISION_GetFreeCoordinates(room, target, size 2, 0x1C09, no neighbour rooms)` on the plan grid.
pub fn free_cell(grid: &CollisionGrid, target: [i64; 2]) -> Result<([i64; 2], i64), Refusal> {
    if target[0] < 0 || target[1] < 0 || target[0] >= grid.width as i64 || target[1] >= grid.height as i64 {
        return Err(Refusal::NoRoom { cell: target, why: "outside the plan collision grid" });
    }
    if !has_room(grid, target) {
        return Err(Refusal::NoRoom { cell: target, why: "the cell has no collision (known 0: outside the plan's levels or not prepared)" });
    }
    let free = |c: [i64; 2]| has_room(grid, c) && grid.player_walkable_cell(c[0], c[1]);
    if free(target) {
        return Ok((target, 0));
    }
    let [sx, sy] = target;
    for r in 1..MAX_DISTANCE {
        let mut best: Option<([i64; 2], i64)> = None;
        let mut consider = |c: [i64; 2]| {
            if free(c) {
                let d = (c[0] - sx).abs() + (c[1] - sy).abs();
                if best.map_or(true, |(_, b)| d < b) {
                    best = Some((c, d));
                }
            }
        };
        for y in sy - r..=sy + r {
            for x in [sx - r, sx + r] {
                consider([x, y]);
            }
        }
        for x in sx - r + 1..=sx + r - 1 {
            for y in [sy - r, sy + r] {
                consider([x, y]);
            }
        }
        if let Some((c, _)) = best {
            return Ok((c, r));
        }
    }
    Err(Refusal::NoFreeCell { cell: target })
}

/// Inclusive Bresenham cell walk from `a` to `b`; the first cell whose flags hit `mask` (unknown cells count as
/// hits: HYPOTHESIS), or None.
pub fn line_hit(grid: &CollisionGrid, a: [i64; 2], b: [i64; 2], mask: u16) -> Option<[i64; 2]> {
    let (dx, dy) = ((b[0] - a[0]).abs(), -(b[1] - a[1]).abs());
    let (stx, sty) = ((b[0] - a[0]).signum(), (b[1] - a[1]).signum());
    let (mut x, mut y, mut err) = (a[0], a[1], dx + dy);
    loop {
        let hit = match grid.bits(x, y) {
            Some(bits) => !has_room(grid, [x, y]) || bits & mask != 0,
            None => true,
        };
        if hit {
            return Some([x, y]);
        }
        if x == b[0] && y == b[1] {
            return None;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += stx;
        }
        if e2 <= dx {
            err += dx;
            y += sty;
        }
    }
}

/// The whole rule: levels.txt gate of the caster's level (`level_teleport`, `level` for the message), then the
/// free-cell search at the target. `from` / `target` are world (x, z).
pub fn teleport_rule(grid: &CollisionGrid, level: &str, level_teleport: u8, from: [f32; 2], target: [f32; 2]) -> Result<Placed, Refusal> {
    let requested = cell_of_world(target);
    match level_teleport {
        0 => return Err(Refusal::LevelForbids { level: level.to_string() }),
        2 => {
            if let Some(cell) = line_hit(grid, cell_of_world(from), requested, FLYING_MASK) {
                return Err(Refusal::LineBlocked { level: level.to_string(), cell });
            }
        }
        _ => {}
    }
    let (cell, ring) = free_cell(grid, requested)?;
    Ok(Placed { requested, cell, ring, world: world_of_cell(cell) })
}

/// The move is ON by default; `D2R_TELEPORT_MOVE=0` turns it off.
pub fn enabled() -> bool {
    std::env::var("D2R_TELEPORT_MOVE").map_or(true, |v| v.trim() != "0")
}

/// levels.txt `Teleport` column by level `Name`, `LevelName` and `Id` (all three as keys).
static LEVELS: OnceLock<BTreeMap<String, u8>> = OnceLock::new();

/// Parse the installed levels.txt (tab separated, header row) into `Teleport` values keyed by Name / LevelName / Id.
pub fn parse_levels_txt(text: &str) -> Result<BTreeMap<String, u8>, String> {
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().ok_or("levels.txt is empty")?.split('\t').collect();
    let col = |n: &str| head.iter().position(|h| h.trim() == n);
    let tp = col("Teleport").ok_or("levels.txt has no Teleport column")?;
    let keys: Vec<usize> = ["Name", "LevelName", "Id"].iter().filter_map(|n| col(n)).collect();
    let mut out = BTreeMap::new();
    for l in lines {
        let f: Vec<&str> = l.split('\t').collect();
        let Some(v) = f.get(tp).and_then(|v| v.trim().parse::<u8>().ok()) else { continue };
        for &k in &keys {
            if let Some(name) = f.get(k).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                out.entry(name.to_string()).or_insert(v);
            }
        }
    }
    Ok(out)
}

/// Viewer start (Teleport plan): keep the levels.txt Teleport column. Returns the number of keys.
pub fn set_levels_txt(text: &str) -> Result<usize, String> {
    let m = parse_levels_txt(text)?;
    let n = m.len();
    let _ = LEVELS.set(m);
    Ok(n)
}

/// levels.txt `Teleport` of a level (Name, LevelName or Id); None when levels.txt was not read or has no row.
pub fn level_teleport(level: &str) -> Option<u8> {
    LEVELS.get()?.get(level.trim()).copied()
}

/// Whether the installed `levels.txt` Teleport table has been populated.
pub fn is_prewarmed() -> bool {
    LEVELS.get().is_some()
}

/// Pre-populates the `levels.txt` Teleport table from `load_levels_txt` if not already loaded.
/// Idempotent and safe when data files are unavailable (`load_levels_txt` returns `None`).
pub fn prewarm(load_levels_txt: impl FnOnce() -> Option<String>) -> bool {
    if LEVELS.get().is_some() {
        return true;
    }
    let Some(text) = load_levels_txt() else {
        return false;
    };
    set_levels_txt(&text).is_ok()
}

/// One Teleport cast waiting for its release frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Request {
    /// Caster position at the cast start (world).
    pub origin: [f32; 3],
    /// Target point (world): the target unit or the click.
    pub target: [f32; 3],
    /// Cast clock time (s) of the release.
    pub at: f64,
}

static PENDING: Mutex<Vec<Request>> = Mutex::new(Vec::new());
static LAST: Mutex<Option<[f32; 3]>> = Mutex::new(None);

/// Cast side (Teleport spawn at the cast start): queue the move for the release time `at` (cast clock).
/// Does nothing when the move is off.
pub fn request(origin: [f32; 3], target: [f32; 3], at: f64) {
    if !enabled() {
        return;
    }
    if let Ok(mut q) = PENDING.lock() {
        if q.len() >= 64 {
            q.remove(0); // AUTHORED bound
        }
        q.push(Request { origin, target, at });
    }
}

/// Viewer side (play input, before anything reads the player): the requests whose release time is `<= now`,
/// oldest first.
pub fn take_due(now: f64) -> Vec<Request> {
    let Ok(mut q) = PENDING.lock() else { return Vec::new() };
    let (due, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut *q).into_iter().partition(|r| r.at <= now);
    *q = keep;
    due
}

/// Record the position the caster was moved to (for followers that read it after the release frame).
pub fn set_last_move(at: [f32; 3]) {
    if let Ok(mut l) = LAST.lock() {
        *l = Some(at);
    }
}

/// The last position a Teleport moved the caster to.
pub fn last_move() -> Option<[f32; 3]> {
    LAST.lock().ok().and_then(|l| *l)
}

/// The particle manager teleport byte (`_pksi_vvHasTeleported_SI`): manager-wide, set by a unit event (HYPOTHESIS: the
/// unit warp) and cleared by the next manager frame step (STATIC). The viewer sets it when a Teleport places the caster
/// and clears it at the start of the next frame, so every particle tick of the warp frame reads it (order against the
/// particle update in the original: UNRESOLVED). The same flag drives the owner's `effect.isTeleporting` bit 04 of the
/// effects attached to the warped player (the owner transform update sets bit 04 when the force bit 08 is set; the
/// producer of bit 08 is UNRESOLVED, HYPOTHESIS the warp). Both stop the path-interpolated spawning of the attached
/// overlays across the jump (CPU only, example particle_warp; wiki/Technical/Teleport movement.md).
static TELEPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The warp sets the teleport byte and bit 04 (ON by default); `D2R_TELEPORT_BREAK=0` = former (both stay 0).
pub fn break_enabled() -> bool {
    std::env::var("D2R_TELEPORT_BREAK").map_or(true, |v| v.trim() != "0")
}

/// The caster was warped this frame: set the teleport byte (nothing when the break is off).
pub fn set_teleported() {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let on = std::env::var("D2R_TELEPORT_BREAK_AT").ok().and_then(|l| proof_break(&l, n)).unwrap_or_else(break_enabled);
    if on {
        TELEPORTED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Headless proofs only (AUTHORED): `D2R_TELEPORT_BREAK_AT=0,0,1,1` = the break of the n-th Teleport (before /
/// after in one run); past the list or unset: [`break_enabled`].
fn proof_break(list: &str, n: usize) -> Option<bool> {
    list.split(',').nth(n).map(|v| v.trim() != "0")
}

/// Manager frame step (start of the viewer frame, before any warp of that frame): clear the teleport byte.
pub fn frame_step() {
    TELEPORTED.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// The teleport byte now (every particle instance reads the same manager byte).
pub fn teleported() -> bool {
    TELEPORTED.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `w` x `h` grid, all known and open, with `blocked` cells set to wall (0x1).
    fn grid(w: u32, h: u32, blocked: &[[i64; 2]]) -> CollisionGrid {
        let mut flags = vec![0u16; (w * h) as usize];
        for b in blocked {
            flags[b[1] as usize * w as usize + b[0] as usize] = 0x1;
        }
        CollisionGrid { width: w, height: h, flags, known: vec![1; (w * h) as usize], sha256: String::new() }
    }

    #[test]
    fn proof_break_list_per_teleport() {
        assert_eq!((0..5).map(|n| proof_break("0,0,1, 1", n)).collect::<Vec<_>>(), vec![Some(false), Some(false), Some(true), Some(true), None]);
    }

    #[test]
    fn teleport_byte_is_set_by_the_warp_and_cleared_by_the_next_frame_step() {
        frame_step();
        assert!(!teleported());
        set_teleported();
        assert_eq!(teleported(), break_enabled());
        assert_eq!(teleported(), break_enabled(), "every tick of the warp frame reads it");
        frame_step();
        assert!(!teleported());
    }

    #[test]
    fn walkable_target_is_kept_at_its_cell_centre() {
        let g = grid(40, 40, &[]);
        let p = teleport_rule(&g, "Blood Moor", 1, [10.0, 10.0], [41.3, 57.9]).unwrap();
        assert_eq!(p.cell, [20, 28]);
        assert_eq!(p.ring, 0);
        assert_eq!(p.world, [41.0, 57.0]);
    }

    #[test]
    fn blocked_target_takes_the_nearest_free_cell_first_found_wins_ties() {
        // Wall block 3x3 around (20, 20): ring 1 lies inside the block; the footprint needs the 4 cardinal
        // neighbours open too, so on ring 2 only the 4 corners (|d| = 4) are free.
        let mut b = Vec::new();
        for y in 19..=21 {
            for x in 19..=21 {
                b.push([x, y]);
            }
        }
        let g = grid(40, 40, &b);
        let p = teleport_rule(&g, "Blood Moor", 1, [0.0, 0.0], world_of_cell([20, 20])).unwrap();
        // Ring 2, part A first (y ascending, x = sx - 2 then sx + 2): the first |d| = 4 corner is (18, 18);
        // (22, 18), (18, 22), (22, 22) tie and lose (strict <).
        assert_eq!(p.ring, 2);
        assert_eq!(p.cell, [18, 18]);
        assert_eq!(p.requested, [20, 20]);
    }

    #[test]
    fn single_wall_cell_moves_to_a_ring_one_diagonal() {
        // One wall cell: the ring-1 axis cells have the wall as a cardinal neighbour; the diagonals are free.
        let g = grid(40, 40, &[[20, 20]]);
        let (c, r) = free_cell(&g, [20, 20]).unwrap();
        // Ring 1, part A, y = 19: x = 19 (diagonal, its neighbours (20,19) and (19,20) are open) -> free, d = 2.
        assert_eq!((c, r), ([19, 19], 1));
    }

    #[test]
    fn unknown_or_outside_target_refuses() {
        let mut g = grid(40, 40, &[]);
        g.known[5 * 40 + 5] = 0;
        assert!(matches!(teleport_rule(&g, "x", 1, [0.0; 2], world_of_cell([5, 5])), Err(Refusal::NoRoom { .. })));
        assert!(matches!(teleport_rule(&g, "x", 1, [0.0; 2], [-3.0, 10.0]), Err(Refusal::NoRoom { .. })));
        assert!(matches!(teleport_rule(&g, "x", 1, [0.0; 2], [1000.0, 10.0]), Err(Refusal::NoRoom { .. })));
    }

    #[test]
    fn no_range_limit() {
        let g = grid(400, 20, &[]);
        let p = teleport_rule(&g, "x", 1, [1.0, 1.0], world_of_cell([390, 10])).unwrap();
        assert_eq!(p.cell, [390, 10]);
    }

    #[test]
    fn no_free_cell_within_ring_49_refuses() {
        let mut g = grid(120, 120, &[]);
        g.flags.iter_mut().for_each(|f| *f = 0x1);
        assert!(matches!(free_cell(&g, [60, 60]), Err(Refusal::NoFreeCell { .. })));
        // A free cell at ring 49 is found, one at ring 50 is not.
        let mut g49 = g.clone();
        for (x, y) in [(109, 60), (108, 60), (110, 60), (109, 59), (109, 61)] {
            g49.flags[y * 120 + x] = 0;
        }
        assert_eq!(free_cell(&g49, [60, 60]).unwrap(), ([109, 60], 49));
        let mut g50 = g.clone();
        for (x, y) in [(110, 60), (109, 60), (111, 60), (110, 59), (110, 61)] {
            g50.flags[y * 120 + x] = 0;
        }
        assert!(free_cell(&g50, [60, 60]).is_err());
    }

    #[test]
    fn levels_value_0_refuses() {
        let g = grid(40, 40, &[]);
        assert!(matches!(teleport_rule(&g, "Arcane", 0, [3.0, 3.0], [30.0, 30.0]), Err(Refusal::LevelForbids { .. })));
    }

    #[test]
    fn levels_value_1_has_no_line_test() {
        let mut g = grid(40, 40, &[]);
        for y in 0..40 {
            g.flags[y * 40 + 10] = 0x0800; // a door column between caster and target
        }
        assert!(teleport_rule(&g, "Blood Moor", 1, [3.0, 3.0], [41.0, 3.0]).is_ok());
    }

    #[test]
    fn levels_value_2_line_test() {
        let mut g = grid(40, 40, &[]);
        for y in 0..40 {
            g.flags[y * 40 + 10] = 0x0800; // door column (in the flying mask)
        }
        let e = teleport_rule(&g, "Durance", 2, world_of_cell([2, 2]), world_of_cell([20, 2])).unwrap_err();
        assert_eq!(e, Refusal::LineBlocked { level: "Durance".into(), cell: [10, 2] });
        // A wall (0x1) is not in the flying mask: the line passes, the free-cell search still runs at the target.
        let mut w = grid(40, 40, &[]);
        for y in 0..40 {
            w.flags[y * 40 + 10] = 0x1;
        }
        assert!(teleport_rule(&w, "Durance", 2, world_of_cell([2, 2]), world_of_cell([20, 2])).is_ok());
    }

    #[test]
    fn levels_txt_parse() {
        let t = "Name\tId\tTeleport\tLevelName\nAct 1 - Town\t1\t1\tRogue Encampment\nArcane\t74\t0\tArcane Sanctuary\nDurance 3\t102\t2\tDurance of Hate Level 3\n";
        let m = parse_levels_txt(t).unwrap();
        assert_eq!(m.get("Rogue Encampment"), Some(&1));
        assert_eq!(m.get("Act 1 - Town"), Some(&1));
        assert_eq!(m.get("74"), Some(&0));
        assert_eq!(m.get("Durance of Hate Level 3"), Some(&2));
    }

    #[test]
    fn queue_releases_at_the_release_time_only() {
        // One test owns the queue (process-wide static).
        let _ = take_due(f64::INFINITY);
        request([0.0; 3], [10.0, 0.0, 10.0], 5.0);
        assert!(take_due(4.99).is_empty());
        let due = take_due(5.0);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].target, [10.0, 0.0, 10.0]);
        assert!(take_due(10.0).is_empty());
    }

    #[test]
    fn prewarm_is_idempotent_and_safe_without_data() {
        let mut calls = 0usize;
        if !is_prewarmed() {
            assert!(!prewarm(|| {
                calls += 1;
                None
            }));
            assert_eq!(calls, 1);
            assert!(!is_prewarmed());
        }
        let sample = "Name\tId\tTeleport\tLevelName\nAct 1 - Town\t1\t1\tRogue Encampment\n";
        assert!(prewarm(|| Some(sample.to_string())));
        assert!(is_prewarmed());
        // Calling again must not invoke the loader once populated.
        let mut second_calls = 0usize;
        assert!(prewarm(|| {
            second_calls += 1;
            None
        }));
        assert_eq!(second_calls, 0);
    }
}
