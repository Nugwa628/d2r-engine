//! Installed automap probes for first-visit order and movement cadence.
//! These exercise plan coordinates directly, independently of collision and UI.
use super::*;
use crate::generation::seed_pairing::UserSeed;
use crate::generation::seed_world::{PlanOptions, SeedGenerator};

fn joined(seed: u32, ids: &[i32]) -> AutomapGrid {
    let files = d2r_assets::gamefiles::require();
    let mut generator = SeedGenerator::open(files.mirror()).unwrap();
    let joined = generator
        .joined_plan(UserSeed::CommandLine(seed), 0, ids, &PlanOptions::default())
        .unwrap();
    let levels: Vec<_> = joined
        .levels
        .iter()
        .map(|l| {
            let [x, z] = l.offset_tiles;
            let [w, h] = l.size_tiles;
            (l.name.clone(), [x, z, w, h].map(i64::from))
        })
        .collect();
    let mut read = |p: &str| files.read(p).map_err(|e| e.to_string());
    let tables = AutomapTables::load(&mut read).unwrap();
    AutomapGrid::build(&tables, &joined.plan, &levels, &mut read).unwrap()
}

#[test]
#[ignore = "requires installed game files"]
fn installed_town_rules_with_two_eligible_cells() {
    let files = d2r_assets::gamefiles::require();
    let mut read = |p: &str| files.read(p).map_err(|e| e.to_string());
    let tables = AutomapTables::load(&mut read).unwrap();
    // Controlled room, actual installed lookup. Include one cell with no rule
    // and one hidden river tile before either eligible tile in storage order.
    let mut floor = vec![0u32; 81];
    let mut wall = vec![0u32; 81];
    let mut orientation = vec![0u32; 81];
    floor[0] = 1;
    floor[1] = (1 << 31) | (2 << 20) | (8 << 8) | 1;
    wall[2 * 9 + 3] = 1;
    orientation[2 * 9 + 3] = 2;
    floor[3 * 9 + 2] = (2 << 20) | (8 << 8) | 1;
    let p = plan(serde_json::json!({"level":1, "wild":{
        "cells":[], "substitutions":[], "pathStarts":[], "roomFlags":[], "units":[],
        "rooms":[{"x":0, "y":0, "initSeed":0, "postThemeSeed":[0,0],
            "themeMask":0, "shrineTheme":0, "floor":floor, "wall":wall, "tileType":orientation}]
    }}));
    let mut map = AutomapGrid::build(&tables, &p, &[], &mut read).unwrap();
    assert_eq!((map.hidden_skipped, map.cells.len()), (1, 2));
    let [wall, floor] = map.cells[..] else {
        unreachable!()
    };
    assert_eq!(
        (wall.kind, wall.n, wall.cands),
        (KIND_WALL, 2, [60, 70, 0, 0])
    );
    assert_eq!(
        (floor.kind, floor.n, floor.cands),
        (KIND_FLOOR, 3, [6, 7, 8, 0])
    );
    for init in [false, true] {
        map.rooms[0].at_init = init;
        let mut r = Reveal::with_rule(&map, RevealRule::Screen);
        assert_eq!(r.update(&map, [30., 30.]), !init);
        assert_eq!(r.cell_order(), [1, 0]);
        assert_eq!((r.chosen(1), r.chosen(0)), (6, 60));
        let mut expected = Seed::init_low(0);
        assert_eq!(expected.roll() as u32, 666);
        assert_eq!(expected.roll() as u32, 3_365_183_618);
        assert_eq!(floor.cands[(expected.low % 3) as usize], 8);
        assert!(!r.update(&map, [50., 30.]));
        assert_eq!(r.rng, expected);
    }
}

#[test]
#[ignore = "requires installed game files"]
fn installed_river_marks_survive_reversing_before_the_next_update() {
    let map = joined(3101, &[2, 1]);
    // Two diagonally adjacent river tiles on the excluded right edge at
    // (84,66). A one-subtile excursion brings them inside for just one frame.
    let river = [[86., 62.], [87., 63.]].map(|tile| {
        let room = map.room_at(tile[0] as i32, tile[1] as i32).unwrap();
        map.rooms[room as usize]
            .cells
            .clone()
            .find(|&id| {
                let c = map.cells[id as usize];
                c.tile == tile && c.kind == KIND_FLOOR && c.cands == [6, 7, 8, 0] && c.n == 3
            })
            .expect("installed middle river floor")
    });
    let mut r = Reveal::with_rule(&map, RevealRule::Screen);
    assert!(r.update(&map, [840., 660.]));
    assert!(river.iter().all(|&id| !r.is_drawn(id)));
    let mut direct = r.clone();
    let before = (r.cell_order().len(), r.generation, r.rng);
    assert!(!r.update(&map, [842., 660.]));
    assert!(
        river
            .iter()
            .all(|&id| r.is_drawn(id) && r.chosen(id) == UNCHOSEN)
    );
    assert_eq!((r.cell_order().len(), r.generation, r.rng), before);
    // Moving west from the initial position reaches the 80-pixel metric.
    // On the direct route the same end position never saw either cell.
    direct.update(&map, [832., 660.]);
    assert!(
        river
            .iter()
            .all(|&id| !direct.is_drawn(id) && direct.chosen(id) == UNCHOSEN)
    );
    assert!(r.update(&map, [832., 660.]));
    let new = &r.cell_order()[before.0..];
    let mut rng = before.2;
    let mut visits = Vec::new();
    for &id in new {
        let c = map.cells[id as usize];
        if c.kind == KIND_OBJECT {
            continue;
        }
        let low = rng.roll() as u32;
        assert_eq!(r.chosen(id), c.cands[(low % u32::from(c.n)) as usize]);
        if river.contains(&id) {
            visits.push((id, c.tile, low, r.chosen(id)));
        }
    }
    eprintln!(
        "river visits (cell, tile, roll, cel) {visits:?}, seed before {:?}, after {:?}",
        before.2, rng
    );
    assert_eq!(visits.iter().map(|v| v.0).collect::<Vec<_>>(), river);
    assert_eq!(r.rng, rng);
    assert!(!r.update(&map, [832., 660.]));
    assert_eq!(r.rng, rng);
}

#[test]
#[ignore = "requires installed game files"]
fn installed_monastery_border_distinguishes_marks_from_discovery() {
    let map = joined(2_025_993_473, &[26, 27]);
    let files = d2r_assets::gamefiles::require();
    let levels = ExcelTable::parse(&files.read("data/global/excel/levels.txt").unwrap()).unwrap();
    for level in ["26", "27"] {
        let row = levels
            .rows
            .iter()
            .find(|r| field(r, "Id") == level)
            .unwrap();
        assert_eq!(
            (num(row, "Act").unwrap(), num(row, "Layer").unwrap()),
            (0, 0)
        );
    }

    // Sample the joined plan where the Gate touches the Outer Cloister.
    // Sharing a layer is independent of which destination cells are drawn
    // and how many of those cells our current per-level policy defers.
    let mut positions = 0;
    let mut best = None;
    for gate in map.rooms.iter().filter(|r| r.level == 26) {
        let [x, y, w, _] = gate.rect;
        for column in x..x + w {
            let Some(dest) = map.room_at(column, y - 1) else {
                continue;
            };
            if map.rooms[dest as usize].level != 27 {
                continue;
            }
            positions += 1;
            let start = [(column * 10 + 5) as f32, (y * 10 + 1) as f32];
            let end = [start[0], start[1] - 2.];
            let mut r = Reveal::with_rule(&map, RevealRule::Screen);
            r.update(&map, start);
            let pending: Vec<_> = map
                .rooms
                .iter()
                .filter(|room| room.level == 27)
                .flat_map(|room| room.cells.clone())
                .filter(|&id| r.is_drawn(id) && r.chosen(id) == UNCHOSEN)
                .collect();
            if pending.is_empty() {
                continue;
            }
            let previous = r.last_update.unwrap();
            r.update(&map, end);
            assert_eq!(r.current_room(), Some(dest));
            let current = r.last_update.unwrap();
            assert_ne!(previous, current);
            assert!(!r.screen.moved(previous, current));
            let discovered = pending
                .iter()
                .filter(|&&id| r.chosen(id) != UNCHOSEN)
                .count();
            if best.is_none_or(|(count, _, _, _)| discovered > count) {
                best = Some((discovered, pending.len(), start, end));
            }
        }
    }
    eprintln!(
        "monastery border positions {positions}, largest (discovered, marked, start, end) {best:?}"
    );
    assert!(positions > 0);
    assert!(best.is_some_and(|(discovered, _, _, _)| discovered > 0));
}
