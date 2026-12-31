//! automap CPU tests: rule lookup, near rooms, the walk-path reveal (synthetic tables) and
//! the seed 3101 Rogue Encampment + Blood Moor plan (installed game files).
use super::*;

#[path = "automap/visitation.rs"]
mod visitation;
#[path = "automap/wagon.rs"]
mod wagon;

fn t(s: &str) -> ExcelTable {
    ExcelTable::parse(s.replace("|", "\t").as_bytes()).unwrap()
}

fn tables() -> AutomapTables {
    let automap = t("LevelName|TileName|Style|StartSequence|EndSequence|Cel1|Cel2|Cel3|Cel4\n\
                     1 Town|fl|-1|-1|-1|10|11|12|-1\n\
                     1 Wilderness|fl|0|-1|-1|20|-1|-1|-1\n\
                     1 Wilderness|fl|-1|-1|-1|21|22|-1|-1\n\
                     Expansion||||||||\n\
                     1 Wilderness|wl|3|2|5|30|31|-1|-1\n");
    let objects = t("Class|Name|AutoMap\nshrine|Shrine|310\nExpansion|||\nwell|Well|309\ntorch|Torch|0\n");
    let objpreset = t("Act|Index|ObjectClass\n1|5|well\n1|6|missing\n");
    let lvlprest = t("Name|Def|SizeX|SizeY|AutoMap|File1|File2|File3|File4|File5|File6\nAct 1 - Town 1|1|56|40|1|Act1\\Town\\townN1.ds1|0|0|0|0|0\n");
    let levels = t("Name|Id|LevelType|DrlgType|LevelName\nNull|0|0|0|\nAct 1 - Town|1|1|2|Rogue Encampment\nAct 1 - Wilderness 1|2|2|3|Blood Moor\n");
    AutomapTables::from_tables(&automap, &objects, &lvlprest, &levels, &objpreset).unwrap()
}

#[test]
fn rules_first_match_and_wildcards() {
    let tb = tables();
    assert_eq!(tb.candidates(1, 0, 7, 9), Some(&[10u16, 11, 12][..]));
    assert_eq!(tb.candidates(2, 0, 0, 200), Some(&[20u16][..]), "style 0 row first");
    assert_eq!(tb.candidates(2, 0, 5, 0), Some(&[21u16, 22][..]), "style wildcard row");
    assert_eq!(tb.candidates(2, 1, 3, 4), Some(&[30u16, 31][..]));
    assert_eq!(tb.candidates(2, 1, 3, 6), None, "sequence outside 2..=5");
    assert_eq!(tb.candidates(2, 1, 4, 4), None, "style mismatch");
    assert_eq!(tb.candidates(0, 0, 0, 0), None, "level type 0 has no cells");
    assert_eq!(tb.candidates(3, 0, 0, 0), None, "no rows for 1 Cave");
    let p = &tb.presets[&1];
    assert_eq!((p.0[0].as_deref(), p.0[1].as_deref(), p.1, p.2), (Some("data/global/tiles/act1/town/townn1.ds1"), None, [56, 40], true));
    assert_eq!(tb.level_by_name("Blood Moor").map(|l| (l.id, l.level_type, l.drlg_type)), Some((2, 2, 3)));
}

#[test]
fn object_records_skip_expansion() {
    let tb = tables();
    assert_eq!((tb.object_cel(0), tb.object_cel(1), tb.object_cel(2), tb.object_cel(3), tb.object_cel(-1)), (Some(310), Some(309), None, None, None));
    assert_eq!(tb.ds1_object_record(1, 5), Some(1), "objpreset -> well record");
    assert_eq!(tb.ds1_object_record(1, 6), None, "class without objects row");
    assert_eq!(tb.ds1_object_record(1, 151), Some(1), "id >= 150 -> id - 150");
}

fn room(x: i32, y: i32, at_init: bool, cells: std::ops::Range<u32>) -> Room {
    Room { rect: [x, y, 8, 8], level: 1, cells, at_init, warp: 0 }
}

/// Level lists of synthetic rooms created in index order (one row each).
fn lists(rooms: &[Room]) -> Vec<(i32, Vec<u32>)> {
    let create: Vec<(i32, i32, usize)> = (0..rooms.len()).map(|i| (0, i as i32, 0)).collect();
    level_lists(rooms, &create)
}

#[test]
fn near_rooms_gap_and_order() {
    // Row of three 8x8 rooms, a room below the first and a far one.
    let rooms = vec![room(16, 0, false, 0..0), room(0, 0, false, 0..0), room(8, 0, false, 0..0), room(0, 8, false, 0..0), room(40, 0, false, 0..0)];
    let ll = lists(&rooms);
    assert_eq!(ll, vec![(1, vec![4, 3, 2, 1, 0])], "AddRoomExToLevel prepends: reverse creation order");
    let near = near_lists(&rooms, &ll, &Links::new());
    // D2MOO gap: room at x 0 to room at x 16: 16 - 8 - 0 = 8 >= 6, not near.
    // The swap test is no total order: the result depends on the list order (D2MOO quirk).
    assert_eq!(near[1], vec![1, 3, 2], "self, the room below, the right neighbour");
    assert_eq!(near[2], vec![1, 3, 2, 0]);
    assert_eq!(near[0], vec![2, 0]);
    assert_eq!(near[4], vec![4]);
    let mut l = vec![0, 2, 1];
    sort_by_position(&mut l, &rooms);
    assert_eq!(l, vec![1, 2, 0]);
}

/// Four rooms in a row, one 2-candidate cell each; the first is revealed at level init.
fn row_map() -> AutomapGrid {
    let cells = (0..4).map(|i| Cell { tile: [i as f32 * 8. + 1., 1.], cands: [100 + i, 200 + i, 0, 0], n: 2, kind: KIND_FLOOR, lower: false }).collect();
    let rooms: Vec<Room> = (0..4).map(|i| room(i * 8, 0, i == 0, i as u32..i as u32 + 1)).collect();
    let level_rooms = lists(&rooms);
    let near = near_lists(&rooms, &level_rooms, &Links::new());
    AutomapGrid { cells, rooms, near, level_rooms, ..Default::default() }
}

#[test]
fn walk_path_reveals_rooms_near() {
    let map = row_map();
    let mut r = Reveal::new(&map);
    assert_eq!(r.order(), &[0], "level init (SOURCE preset AutoMap)");
    assert_eq!(r.visible_cells(&map).count(), 1);
    assert!(!r.update(&map, [-50., 5.]), "outside every room");
    assert!(r.update(&map, [45., 5.]), "tile 4 of room 0: rooms near 0 = 0, 1");
    assert_eq!(r.order(), &[0, 1]);
    assert!(!r.update(&map, [55., 25.]), "same room, other tile");
    assert!(r.update(&map, [85., 5.]), "room 1: rooms near 0, 1, 2 (gap 16 - 8 - 8 = 0)");
    assert_eq!(r.order(), &[0, 1, 2]);
    assert!(r.update(&map, [165., 5.]), "room 2: near 1, 2, 3");
    assert_eq!(r.order(), &[0, 1, 2, 3]);
    assert!(!r.update(&map, [5., 5.]), "walking back reveals nothing new");
    // Chosen cels: one automap-seed roll per cell in reveal order, seed (0, 666).
    let mut s = Seed::init_low(0);
    let want: Vec<u16> = (0..4u16).map(|i| if s.limited(2) == 0 { 100 + i } else { 200 + i }).collect();
    assert_eq!((0..4).map(|c| r.chosen(c)).collect::<Vec<_>>(), want);
    // Deterministic per session: a second session on the same path chooses the same cels.
    let mut r2 = Reveal::new(&map);
    for p in [[45., 5.], [85., 5.], [165., 5.]] {
        r2.update(&map, p);
    }
    assert_eq!((0..4).map(|c| r2.chosen(c)).collect::<Vec<_>>(), want);
    assert_eq!(r2.generation, 4);
}

/// Level init reveals in list order (reverse creation), so the first roll goes to the last room.
#[test]
fn init_reveal_in_list_order() {
    let mut map = row_map();
    map.rooms[1].at_init = true;
    let r = Reveal::new(&map);
    assert_eq!(r.order(), &[1, 0]);
    let mut s = Seed::init_low(0);
    assert_eq!(r.chosen(1), if s.limited(2) == 0 { 101 } else { 201 });
}

/// DRLGROOM_LinkNearRoomsByWarp: outdoor join (warp -1) = flagged rooms of the other level
/// within the gap; real warp = the first flagged room, no gap test.
#[test]
fn cross_level_warp_links() {
    let mk = |x: i32, y: i32, level: i32, warp: u32| Room { rect: [x, y, 8, 8], level, cells: 0..0, at_init: false, warp };
    let rooms = vec![
        mk(0, 0, 1, 0x10),       // 0: level 1, slot 0 -> level 2 (outdoor join)
        mk(8, 0, 1, 0),          // 1: level 1, no warp bit
        mk(0, 10, 2, 0x20),      // 2: level 2, slot 1 -> level 1, gap 2
        mk(8, 10, 2, 0),         // 3: level 2, no warp bit, gap 2
        mk(40, 10, 2, 0x20),     // 4: level 2, flagged but far
        mk(16, 0, 1, 0x40),      // 5: level 1, slot 2 -> level 3 (real warp 0)
        mk(200, 200, 3, 0x10),   // 6: level 3, slot 0 -> level 1
        mk(300, 300, 3, 0x10),   // 7: level 3, second flagged room
    ];
    let create: Vec<(i32, i32, usize)> = (0..rooms.len()).map(|i| (0, i as i32, 0)).collect();
    let ll = level_lists(&rooms, &create);
    let mut links = Links::new();
    links.insert(1, ([2, 0, 3, 0, 0, 0, 0, 0], [-1, -1, 0, -1, -1, -1, -1, -1]));
    links.insert(2, ([0, 1, 0, 0, 0, 0, 0, 0], [-1, -1, -1, -1, -1, -1, -1, -1]));
    links.insert(3, ([1, 0, 0, 0, 0, 0, 0, 0], [5, -1, -1, -1, -1, -1, -1, -1]));
    let near = near_lists(&rooms, &ll, &links);
    assert!(near[0].contains(&2) && !near[0].contains(&3) && !near[0].contains(&4), "{:?}", near[0]);
    assert!(near[2].contains(&0) && !near[2].contains(&1), "back link through slot 1: {:?}", near[2]);
    assert!(near[3].iter().all(|&j| rooms[j as usize].level == 2), "no warp bit: level 2 only {:?}", near[3]);
    assert!(near[1].iter().all(|&j| rooms[j as usize].level == 1));
    // Real warp: the first flagged room of level 3's list (reverse creation: room 7), no gap.
    assert_eq!(near[5].iter().filter(|&&j| rooms[j as usize].level == 3).copied().collect::<Vec<_>>(), vec![7]);
}

#[test]
fn repeated_warp_destinations_distinguish_seams_from_ordinal_exits() {
    let dest = |x, y, warp| Room { level: 2, warp, ..room(x, y, false, 0..0) };
    let mut rooms = [
        Room { warp: 0x20, ..room(-10, -10, false, 0..0) },
        dest(-2, -10, 0x10),
        dest(-2, -2, 0x10),
        dest(3, -18, 0x20), // gap 5, diagonally opposite the source
        dest(4, -18, 0x10), // gap 6
    ];
    let near = |rooms: &[Room], warp, second_return| {
        let links = Links::from([
            (1, ([2, 2, 0, 0, 0, 0, 0, 0], [1, warp, -1, -1, -1, -1, -1, -1])),
            (2, ([1, second_return, 0, 0, 0, 0, 0, 0], [-1; 8])),
        ]);
        near_lists(rooms, &lists(rooms), &links).remove(0)
    };
    // Both destinations are named twice, but only the second source bit is set.
    // The seam re-sorts after each addition to the first successful group.
    assert_eq!(near(&rooms, -1, 1), [0, 1, 2]);
    assert_eq!(near(&rooms, 0, 1), [3, 0]);
    // With no matching ordinal, a real exit takes the first flagged room in
    // reverse creation order, even beyond the six-tile cut-off.
    assert_eq!(near(&rooms, 0, 0), [4, 0]);
    rooms[3].warp = 0;
    assert_eq!(near(&rooms, 0, 1), [4, 0]);
    rooms[3].warp = 0x20;
    rooms[1].warp = 0;
    rooms[2].warp = 0;
    assert_eq!(near(&rooms, -1, 1), [3, 0], "no near room in the first slot");
    rooms[3].rect[0] += 1;
    assert_eq!(near(&rooms, -1, 1), [0], "gap six is excluded");
}

#[test]
fn level_133_keeps_local_rooms_and_skips_outgoing_warp_links() {
    let rooms = [
        Room { level: 133, warp: 0x10, ..room(0, 0, false, 0..0) },
        Room { level: 133, ..room(8, 0, false, 0..0) },
        Room { level: 17, warp: 0x10, ..room(0, 8, false, 0..0) },
    ];
    // Supply a reciprocal link deliberately. The installed level 17 lacks one,
    // so using its actual row alone would miss the source-level exception.
    for warp in [-1, 8] {
        let links = Links::from([
            (133, ([17, 0, 0, 0, 0, 0, 0, 0], [warp, -1, -1, -1, -1, -1, -1, -1])),
            (17, ([133, 0, 0, 0, 0, 0, 0, 0], [-1; 8])),
        ]);
        let near = near_lists(&rooms, &lists(&rooms), &links);
        assert_eq!(near[0], [0, 1]);
        assert_eq!(near[2], [0, 2]);
    }
}

/// Check the actual installed slot arrays separately from the synthetic room
/// flags. A reciprocal table entry alone does not put both levels in a plan.
#[test]
#[ignore = "requires installed game files"]
fn installed_warp_ordinals_and_generated_seams() {
    use crate::generation::{acts::act_create, outdoor_official::Tables};
    let files = d2r_assets::gamefiles::require();
    let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
    let tables = Tables::load(&mut src).unwrap();
    let mut authored_seams = 0;
    let mut real_ordinals = 0;
    for (&level, row) in &tables.levels {
        if level <= 0 {
            continue;
        }
        for (slot, &dest) in row.vis.iter().enumerate() {
            if dest <= 0 {
                continue;
            }
            let back = &tables.levels[&dest];
            let ordinal = row.vis[..slot].iter().filter(|&&id| id == dest).count();
            if row.warp[slot] == -1 {
                authored_seams += 1;
                assert_eq!(ordinal, 0, "repeated seam {level} -> {dest}");
                continue;
            }
            if ordinal == 0 {
                continue;
            }
            let returns: Vec<_> = (0..8).filter(|&i| back.vis[i] == level).collect();
            let Some(&matching) = returns.get(ordinal) else { continue };
            real_ordinals += 1;
            // Both reciprocal rooms are available. Only the matching one
            // should be selected, even though list order puts the other first.
            let rooms = [
                Room { level, warp: 0x10 << slot, ..room(0, 0, false, 0..0) },
                Room { level: dest, warp: 0x10 << matching, ..room(80, 0, false, 0..0) },
                Room { level: dest, warp: 0x10 << returns[0], ..room(40, 0, false, 0..0) },
            ];
            let links = Links::from([(level, (row.vis, row.warp)), (dest, (back.vis, back.warp))]);
            assert_eq!(near_lists(&rooms, &lists(&rooms), &links)[0], [0, 1], "{level} slot {slot} -> {dest}");
        }
    }
    assert_eq!((authored_seams, real_ordinals), (8, 18));
    let special = &tables.levels[&133];
    assert_eq!((special.vis[0], special.warp[0]), (17, 8));
    assert_ne!(special.act, tables.levels[&17].act);
    assert!(!tables.levels[&17].vis.contains(&133));

    // The generator can override the authored slots. Check the same arrays
    // act_links uses, including added walkable links in all difficulties.
    let mut seams = 0;
    for seed in [1, 777, 3101, 3103, 12345] {
        for diff in 0..3 {
            for index in 0..5 {
                let act = act_create(&tables, seed, diff, index).unwrap();
                for (&level, row) in &tables.levels {
                    if level <= 0 || row.act != i32::from(index) {
                        continue;
                    }
                    let vis = act.vis(level);
                    let warp = act.warp(level);
                    for (slot, &dest) in vis.iter().enumerate() {
                        if dest > 0 && warp[slot] == -1 {
                            seams += 1;
                            assert!(!vis[..slot].contains(&dest), "seed {seed} diff {diff}: repeated seam {level} -> {dest}");
                        }
                    }
                    if level == 133 {
                        assert_eq!((vis, warp), (row.vis, row.warp));
                    }
                }
            }
        }
    }
    assert!(seams > 5 * 3 * authored_seams);
    eprintln!("{authored_seams} authored seams, {real_ordinals} real exits with a matching higher ordinal, {seams} seam slots over 75 act layouts");
}

/// A different walk order changes which cell takes which roll (rolled at reveal, HYPOTHESIS).
#[test]
fn rolls_follow_reveal_order() {
    let mut map = row_map();
    map.rooms[0].at_init = false;
    let mut r = Reveal::new(&map);
    assert!(r.order().is_empty());
    r.update(&map, [245., 5.]);
    assert_eq!(r.order(), &[2, 3]);
    assert_eq!(r.chosen(0), UNCHOSEN);
    let mut s = Seed::init_low(0);
    assert_eq!(r.chosen(2), if s.limited(2) == 0 { 102 } else { 202 });
}

fn plan(json: serde_json::Value) -> MapPlan {
    let mut v = serde_json::json!({"act": 0, "level": 2, "seed": 0, "sizeCells": [1, 1], "pieces": [], "presetUnits": [], "levelPoints": []});
    for (k, x) in json.as_object().unwrap() {
        v[k] = x.clone();
    }
    serde_json::from_value(v).unwrap()
}

#[test]
fn out_room_cells_hidden_and_objects() {
    let tb = tables();
    let packed = |style: u32, seq: u32| (style << 20) | (seq << 8) | 1;
    let mut floor = vec![0u32; 81];
    let mut wall = vec![0u32; 81];
    let mut tile_type = vec![0u32; 81];
    floor[0] = packed(0, 0);
    floor[1] = packed(5, 9);
    floor[2] = packed(5, 9) | 1 << 31; // MAPTILE_HIDDEN: skipped (HYPOTHESIS)
    floor[8] = packed(0, 0); // column 8 belongs to the next room
    wall[9] = packed(3, 4);
    tile_type[9] = 1;
    wall[10] = packed(3, 4);
    tile_type[10] = 25; // orientation >= 20: no automap name
    let p = plan(serde_json::json!({"wild": {"cells": [], "substitutions": [], "pathStarts": [], "roomFlags": [],
        "rooms": [{"x": 1, "y": 0, "initSeed": 0, "postThemeSeed": [0, 0], "themeMask": 0, "shrineTheme": 0, "floor": floor, "wall": wall, "tileType": tile_type}],
        "units": [{"room": [1032, 1024], "subtile": [12, 3], "type": 2, "id": 5}, {"room": [1032, 1024], "subtile": [1, 1], "type": 2, "id": 6}]}}));
    let mut read = |p: &str| Err(format!("{p}: not read"));
    let m = AutomapGrid::build(&tb, &p, &[], &mut read).unwrap();
    assert_eq!(m.rooms.len(), 1);
    assert_eq!(m.rooms[0].rect, [8, 0, 8, 8]);
    assert_eq!(m.hidden_skipped, 1);
    let cells: Vec<_> = m.cells.iter().map(|c| (c.tile, c.cands[..c.n as usize].to_vec())).collect();
    assert_eq!(cells, vec![([8., 0.], vec![20]), ([9., 0.], vec![21, 22]), ([8., 1.], vec![30, 31]), ([10.4, 0.6], vec![309])]);
    assert_eq!(m.cels, vec![20, 21, 22, 30, 31, 309]);
    assert_eq!(m.room_at(15, 7), Some(0));
    assert_eq!(m.room_at(16, 7), None);
}

/// Seed 3101 Rogue Encampment + Blood Moor (game data): the camp is revealed at level init,
/// the moor room by room while walking south out of the camp.
#[test]
fn seed3101_camp_and_moor() {
    use crate::generation::seed_pairing::UserSeed;
    use crate::generation::seed_world::{PlanOptions, SeedGenerator};
    let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    d2r_assets::gamefiles::require();
    let mut g = SeedGenerator::open(&root).unwrap();
    let j = g.joined_plan(UserSeed::CommandLine(3101), 0, &[1, 2], &PlanOptions::default()).unwrap();
    let levels: Vec<(String, [i64; 4])> = j.levels.iter().map(|l| (l.name.clone(), [l.offset_tiles[0] as i64, l.offset_tiles[1] as i64, l.size_tiles[0] as i64, l.size_tiles[1] as i64])).collect();
    let mut src = crate::generation::assembly::Roots::layout(&root).unwrap();
    let mut read = |p: &str| d2r_assets::source::AssetSource::read(&mut src, p).map(|b| b.bytes().to_vec()).map_err(|e| e.to_string());
    let tb = AutomapTables::load(&mut read).unwrap();
    let m = AutomapGrid::build(&tb, &j.plan, &levels, &mut read).unwrap();
    let camp: Vec<u32> = (0..m.rooms.len() as u32).filter(|&i| m.rooms[i as usize].level == 1).collect();
    let moor: Vec<u32> = (0..m.rooms.len() as u32).filter(|&i| m.rooms[i as usize].level == 2).collect();
    let cells = |rs: &[u32]| rs.iter().map(|&r| m.rooms[r as usize].cells.len()).sum::<usize>();
    eprintln!("seed 3101: {} rooms ({} camp, {} moor), {} cells ({} camp, {} moor), {} distinct cels, {} hidden skipped", m.rooms.len(), camp.len(), moor.len(), m.cells.len(), cells(&camp), cells(&moor), m.cels.len(), m.hidden_skipped);
    assert_eq!(camp.len(), 35, "56x40 camp = 7x5 rooms");
    assert_eq!(m.act, 0, "Act I plan: the Auto opacity takes the acts 1 / 3 branch");
    assert!(camp.iter().all(|&r| m.rooms[r as usize].at_init));
    assert!(moor.iter().all(|&r| !m.rooms[r as usize].at_init));
    assert!(cells(&camp) > 300 && cells(&moor) > 300);
    assert!(m.cels.iter().all(|&c| c <= MAX_CEL));
    let mut r = Reveal::new(&m);
    let camp_list: Vec<u32> = camp.iter().rev().copied().collect();
    assert_eq!(r.order(), camp_list.as_slice(), "camp revealed at init in list order (reverse creation)");
    eprintln!("cross level: {}", m.cross_level);
    let cross: Vec<(u32, u32)> = camp.iter().flat_map(|&a| m.near[a as usize].iter().filter(|&&b| m.rooms[b as usize].level == 2).map(move |&b| (a, b))).collect();
    let back: usize = moor.iter().filter(|&&a| m.near[a as usize].iter().any(|&b| m.rooms[b as usize].level == 1)).count();
    eprintln!("camp -> moor near links {}, moor rooms with camp rooms near {back}; moor rooms with warp bits {}", cross.len(), moor.iter().filter(|&&a| m.rooms[a as usize].warp != 0).count());
    assert!(!m.links.is_empty(), "act links: {}", m.cross_level);
    assert!(!cross.is_empty() && back > 0);
    for &(a, b) in &cross {
        assert!(near(m.rooms[a as usize].rect, m.rooms[b as usize].rect));
    }
    // Walk from the camp centre straight south into the moor.
    let c = j.level_centre_tiles(1).unwrap();
    let mut path = vec![];
    for k in 0..60 {
        let p = [c[0] * 10., (c[1] + k as f32) * 10.];
        r.update(&m, p);
        path.push((p, r.order().len()));
    }
    let revealed_moor: Vec<u32> = r.order().iter().copied().filter(|x| moor.contains(x)).collect();
    eprintln!("walk south 60 tiles: moor rooms revealed {:?} of {}", revealed_moor, moor.len());
    assert!(!revealed_moor.is_empty() && revealed_moor.len() < moor.len());
    for &x in &revealed_moor {
        let rr = m.rooms[x as usize].rect;
        assert!((rr[0] as f32 - c[0]).abs() < 8. + 6. + 8., "revealed moor room {rr:?} lies along the path x {}", c[0]);
    }
}

/// Seed 3101 Blood Moor + Rogue Encampment joined moor first (the viewer's `--level 2+1` starts at the
/// moor centre): the camp still revealed at init, the start room's rooms near revealed on the first update.
#[test]
fn seed3101_moor_first_start() {
    use crate::generation::seed_pairing::UserSeed;
    use crate::generation::seed_world::{PlanOptions, SeedGenerator};
    let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    d2r_assets::gamefiles::require();
    let mut g = SeedGenerator::open(&root).unwrap();
    let j = g.joined_plan(UserSeed::CommandLine(3101), 0, &[2, 1], &PlanOptions::default()).unwrap();
    let levels: Vec<(String, [i64; 4])> = j.levels.iter().map(|l| (l.name.clone(), [l.offset_tiles[0] as i64, l.offset_tiles[1] as i64, l.size_tiles[0] as i64, l.size_tiles[1] as i64])).collect();
    let mut src = crate::generation::assembly::Roots::layout(&root).unwrap();
    let mut read = |p: &str| d2r_assets::source::AssetSource::read(&mut src, p).map(|b| b.bytes().to_vec()).map_err(|e| e.to_string());
    let tb = AutomapTables::load(&mut read).unwrap();
    let m = AutomapGrid::build(&tb, &j.plan, &levels, &mut read).unwrap();
    let mut r = Reveal::new(&m);
    let at_init = r.order().len();
    let c = j.level_centre_tiles(2).unwrap();
    assert!(r.update(&m, [c[0] * 10., c[1] * 10.]));
    eprintln!("moor first: levels {:?}; {} rooms revealed at init, {} after the start at the moor centre {c:?}", levels, at_init, r.order().len());
    assert_eq!(at_init, 35);
    assert!(r.order().len() > at_init);
}

// ---- Screen-footprint reveal (STATIC rule) ----

/// 3 x 3 rooms of 24 x 24 tiles, one floor cell per tile (cell = tile top corner), one level.
fn grid_map() -> AutomapGrid {
    let (n, s) = (3i32, 24i32);
    let mut cells = Vec::new();
    let mut rooms = Vec::new();
    for ry in 0..n {
        for rx in 0..n {
            let a = cells.len() as u32;
            for y in 0..s {
                for x in 0..s {
                    cells.push(Cell { tile: [(rx * s + x) as f32, (ry * s + y) as f32], cands: [1, 2, 0, 0], n: 2, kind: KIND_FLOOR, lower: false });
                }
            }
            rooms.push(Room { rect: [rx * s, ry * s, s, s], level: 1, cells: a..cells.len() as u32, at_init: false, warp: 0 });
        }
    }
    let level_rooms = lists(&rooms);
    let near = near_lists(&rooms, &level_rooms, &Links::new());
    AutomapGrid { cells, rooms, near, level_rooms, ..Default::default() }
}

/// Independent footprint: tile top corner `(tx, ty)` in the classic 800 x 600 view (cull margin
/// 80, bottom 47, view rect height 560) around the player at fractional tile `(px, py)`.
fn in_view(t: [f32; 2], p: [f32; 2]) -> bool {
    let x = 80. * ((t[0] - t[1]) - (p[0] - p[1])) + 400.;
    let y = 40. * ((t[0] + t[1]) - (p[0] + p[1])) + 280.;
    (-80. ..880.).contains(&x) && (-80. ..553.).contains(&y)
}

fn revealed_set(r: &Reveal) -> std::collections::BTreeSet<u32> {
    r.cell_order().iter().copied().collect()
}

#[test]
fn screen_view_edges_and_step_metric() {
    let s = Screen::default();
    let p = Screen::client([30., 30.]);
    // Same tile sum, tile difference d: x = 80 d + 400; drawn for x in -80 .. 880.
    assert!(s.drawn([32.75, 27.25], p) && !s.drawn([33., 27.], p), "right edge x < 880");
    assert!(s.drawn([27., 33.], p) && !s.drawn([26.75, 33.25], p), "left edge x >= -80");
    // Tile sum: y = 40 (sum - 60) + 280; drawn for y in -80 .. 553.
    assert!(s.drawn([25.5, 25.5], p) && !s.drawn([25.25, 25.25], p), "top edge y >= -80");
    assert!(s.drawn([33.4, 33.4], p) && !s.drawn([33.5, 33.5], p), "bottom edge y < 553");
    assert!(!s.moved([0, 0], [79, 0]) && s.moved([0, 0], [80, 0]));
    assert!(!s.moved([0, 0], [0, 79]) && s.moved([0, 0], [0, 80]));
    // (2 max + min) / 2: 50 and 60 -> (120 + 50) / 2 = 85; 40 and 50 -> 70.
    assert!(s.moved([0, 0], [50, 60]) && !s.moved([0, 0], [40, 50]));
}

/// A straight walk (tile x axis = a screen diagonal) reveals exactly the band the view swept up
/// to the last update: no cell outside, none missing; growth monotone, per update bounded and
/// never room-sized.
#[test]
fn screen_walk_reveals_footprint_band() {
    let map = grid_map();
    let mut r = Reveal::with_rule(&map, RevealRule::Screen);
    assert!(r.cell_order().is_empty(), "no preset room");
    let y = 36.;
    let frames: Vec<[f32; 2]> = (0..=120).map(|i| [30. + i as f32 * 0.1, y]).collect();
    let mut at_update: Vec<usize> = Vec::new();
    let mut counts = vec![0usize];
    let mut prev = std::collections::BTreeSet::new();
    for (i, p) in frames.iter().enumerate() {
        let before = r.cell_order().len();
        let last = r.last_update;
        r.update(&map, [p[0] * HD_PER_TILE, p[1] * HD_PER_TILE]);
        let now = revealed_set(&r);
        assert!(prev.is_subset(&now), "monotone");
        if r.last_update != last {
            at_update.push(i);
            counts.push(r.cell_order().len());
        } else {
            assert_eq!(r.cell_order().len(), before, "no reveal between updates");
        }
        prev = now;
    }
    // Along tile x: |dx| 80, |dy| 40 client px per tile -> (160 + 40) / 2 = 100 per tile, one
    // update per 0.8 tile.
    assert!(at_update.len() >= 12, "updates {}", at_update.len());
    let upto = *at_update.last().unwrap();
    let want: std::collections::BTreeSet<u32> = (0..map.cells.len() as u32).filter(|&c| frames[..=upto].iter().any(|p| in_view(map.cells[c as usize].tile, *p))).collect();
    let got = revealed_set(&r);
    assert_eq!(got.difference(&want).count(), 0, "no cell outside the swept footprint");
    assert_eq!(want.difference(&got).count(), 0, "no cell of the swept footprint missing");
    // Band width: perpendicular to the walk (tile y) the band spans the view's extent only.
    let ys: Vec<f32> = got.iter().map(|&c| map.cells[c as usize].tile[1]).collect();
    let (lo, hi) = (ys.iter().cloned().fold(f32::MAX, f32::min), ys.iter().cloned().fold(f32::MIN, f32::max));
    assert!(lo >= y - 8. && hi <= y + 8., "band rows {lo}..{hi}");
    let one_view = (0..map.cells.len()).filter(|&c| in_view(map.cells[c].tile, frames[0])).count();
    assert_eq!(counts[1], one_view, "the first call reveals the view at once (HOST POLICY)");
    let steps: Vec<usize> = counts.windows(2).skip(1).map(|w| w[1] - w[0]).collect();
    let max = *steps.iter().max().unwrap();
    assert!(max * 4 < one_view && max < 24 * 24 / 10, "per update growth {steps:?}, one view {one_view}");
    // Cells sit on whole tiles: a 0.8-tile step that crosses no tile row adds nothing, never two in a row.
    assert!(steps.windows(2).all(|w| w[0] + w[1] > 0), "a straight walk adds a strip at least every second update: {steps:?}");
}

#[test]
fn screen_moves_under_step_do_not_update() {
    let map = grid_map();
    let mut r = Reveal::with_rule(&map, RevealRule::Screen);
    assert!(r.update(&map, [300., 360.]));
    let n = r.cell_order().len();
    // 0.7 tile along x: |dx| 56, |dy| 28 -> (112 + 28) / 2 = 70 < 80.
    assert!(!r.update(&map, [307., 360.]));
    assert_eq!(r.cell_order().len(), n);
    assert!(r.update(&map, [308., 360.]), "0.8 tile: (128 + 32) / 2 = 80");
    assert!(r.cell_order().len() > n);
    assert!(!r.update(&map, [f32::NAN, 0.]));
    assert!(!r.update(&map, [-500., -500.]), "outside every room");
}

/// Floors, then walls, then objects, and only the player's level.
#[test]
fn screen_kind_order_and_same_level() {
    let cells = vec![
        Cell { tile: [2., 2.], cands: [1, 0, 0, 0], n: 1, kind: KIND_FLOOR, lower: false },
        Cell { tile: [3., 2.], cands: [2, 0, 0, 0], n: 1, kind: KIND_OBJECT, lower: false },
        Cell { tile: [2., 3.], cands: [3, 0, 0, 0], n: 1, kind: KIND_WALL, lower: false },
        Cell { tile: [8., 4.], cands: [4, 0, 0, 0], n: 1, kind: KIND_FLOOR, lower: false },
    ];
    let rooms = vec![
        Room { rect: [0, 0, 8, 8], level: 1, cells: 0..3, at_init: false, warp: 0 },
        Room { rect: [8, 0, 8, 8], level: 2, cells: 3..4, at_init: false, warp: 0 },
    ];
    let near = vec![vec![0, 1], vec![0, 1]];
    let map = AutomapGrid { cells, rooms, near, level_rooms: vec![(1, vec![0]), (2, vec![1])], ..Default::default() };
    let mut r = Reveal::with_rule(&map, RevealRule::Screen);
    assert!(r.update(&map, [40., 40.]));
    assert_eq!(r.cell_order(), &[0, 2, 1], "floor, wall, object");
    assert!(r.is_drawn(3), "the other level's room is drawn");
    assert_eq!(r.chosen(3), UNCHOSEN, "but not added (same-level rooms only)");
    assert_eq!(r.order(), &[0]);
}

#[test]
fn screen_tile_rolls_match_at_init_and_on_first_visit() {
    // The first two low words, 666 and 3365183618, both pick the first of two
    // choices but pick different entries with three choices. Store the wall first.
    let cells = vec![
        Cell { tile: [2., 3.], cands: [60, 70, 0, 0], n: 2, kind: KIND_WALL, lower: false },
        Cell { tile: [3., 2.], cands: [6, 7, 8, 0], n: 3, kind: KIND_FLOOR, lower: false },
        Cell { tile: [3., 3.], cands: [310, 0, 0, 0], n: 1, kind: KIND_OBJECT, lower: false },
    ];
    for at_init in [false, true] {
        let map = AutomapGrid {
            cells: cells.clone(),
            rooms: vec![room(0, 0, at_init, 0..3)],
            near: vec![vec![0]],
            level_rooms: vec![(1, vec![0])],
            ..Default::default()
        };
        let mut r = Reveal::with_rule(&map, RevealRule::Screen);
        assert_eq!(r.cell_order().is_empty(), !at_init);
        assert_eq!(r.update(&map, [30., 30.]), !at_init);
        assert_eq!(r.cell_order(), &[1, 0, 2]);
        assert_eq!((r.chosen(1), r.chosen(0), r.chosen(2)), (6, 60, 310));
        let mut expected = Seed::init_low(0);
        expected.roll();
        expected.roll();
        assert_eq!(r.rng, expected, "the fixed object icon consumes no tile roll");
        assert!(!r.update(&map, [50., 30.]));
        assert_eq!(r.rng, expected, "revisiting drawn cells must not reroll");
    }
}

#[test]
fn single_choice_tile_advances_the_next_roll() {
    let mut map = row_map();
    map.cells[0].n = 1;
    map.cells[1].cands = [6, 7, 8, 0];
    map.cells[1].n = 3;
    let mut r = Reveal::with_rule(&map, RevealRule::Screen);
    assert_eq!(r.chosen(0), 100);
    assert!(r.update(&map, [90., 10.]));
    assert_eq!(r.chosen(1), 8);
}

/// OFF switch: the room rule is the zip -22 rule (`Reveal::new`), whole rooms.
#[test]
fn room_rule_unchanged_and_room_sized() {
    let map = grid_map();
    let mut a = Reveal::new(&map);
    let mut b = Reveal::with_rule(&map, RevealRule::Room);
    for p in [[300., 360.], [420., 360.], [520., 360.]] {
        assert_eq!(a.update(&map, p), b.update(&map, p));
    }
    assert_eq!(a.order(), b.order());
    assert_eq!(a.cell_order(), b.cell_order());
    assert_eq!(a.cell_order().len(), 9 * 24 * 24, "the centre room's rooms near: all nine, whole");
}

/// Seed 3101 Blood Moor: a diagonal walk from the moor centre grows the map by view strips.
#[test]
fn seed3101_screen_walk_strips() {
    use crate::generation::seed_pairing::UserSeed;
    use crate::generation::seed_world::{PlanOptions, SeedGenerator};
    let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    d2r_assets::gamefiles::require();
    let mut g = SeedGenerator::open(&root).unwrap();
    let j = g.joined_plan(UserSeed::CommandLine(3101), 0, &[2, 1], &PlanOptions::default()).unwrap();
    let levels: Vec<(String, [i64; 4])> = j.levels.iter().map(|l| (l.name.clone(), [l.offset_tiles[0] as i64, l.offset_tiles[1] as i64, l.size_tiles[0] as i64, l.size_tiles[1] as i64])).collect();
    let mut src = crate::generation::assembly::Roots::layout(&root).unwrap();
    let mut read = |p: &str| d2r_assets::source::AssetSource::read(&mut src, p).map(|b| b.bytes().to_vec()).map_err(|e| e.to_string());
    let tb = AutomapTables::load(&mut read).unwrap();
    let m = AutomapGrid::build(&tb, &j.plan, &levels, &mut read).unwrap();
    let mut r = Reveal::with_rule(&m, RevealRule::Screen);
    let at_init = r.cell_order().len();
    // Replay the actual camp rooms independently of the storage order of DS1 layers.
    let mut rng = Seed::init_low(0);
    let mut expected = Vec::new();
    let mut single = 0;
    let mut mixed = 0;
    for &room in &m.level_rooms.iter().find(|(level, _)| *level == 1).unwrap().1 {
        let mut ids: Vec<_> = m.rooms[room as usize].cells.clone().collect();
        ids.sort_by_key(|&id| m.cells[id as usize].kind);
        let mut floor = false;
        let mut wall = false;
        for id in ids {
            let cell = &m.cells[id as usize];
            floor |= cell.kind == KIND_FLOOR;
            wall |= cell.kind == KIND_WALL;
            let index = if cell.kind == KIND_OBJECT || m.fixed_wall_cells.contains(&id) {
                0
            } else {
                single += usize::from(cell.n == 1);
                (rng.roll() as u32 % u32::from(cell.n)) as usize
            };
            assert_eq!(r.chosen(id), cell.cands[index], "camp room {room} cell {id}");
            expected.push(id);
        }
        mixed += usize::from(floor && wall);
    }
    assert!(single > 0 && mixed > 0, "camp fixture needs single-choice tiles and mixed rooms");
    assert_eq!(r.cell_order(), expected);
    assert_eq!(r.rng, rng);
    eprintln!("camp init: {mixed} mixed rooms, {single} single-choice tiles, {at_init} cells");
    let c = j.level_centre_tiles(2).unwrap();
    let mut counts = vec![];
    for i in 0..=200 {
        let d = i as f32 * 0.1;
        let p = [c[0] + d, c[1] + d];
        let last = r.last_update;
        r.update(&m, [p[0] * 10., p[1] * 10.]);
        if r.last_update != last && r.current_room().is_some_and(|k| m.rooms[k as usize].level == 2) {
            counts.push(r.cell_order().len());
        }
    }
    assert!(!counts.is_empty());
    let steps: Vec<usize> = counts.windows(2).map(|w| w[1] - w[0]).collect();
    eprintln!("moor screen walk: {at_init} cells at init, first view {}, per update {steps:?}", counts.first().copied().unwrap_or(0) - at_init);
    assert!(steps.len() >= 15, "updates {}", steps.len());
    assert!(steps.iter().all(|&s| s <= 64), "strips, never a room: {steps:?}");
}

/// Seed 3101 Blood Moor floor census: every out-room floor value by (style, sequence, hidden bit)
/// and whether automap.txt has a cell rule for it (floor-cell coverage diagnosis, P8).
#[test]
fn seed3101_moor_floor_census() {
    use crate::generation::seed_pairing::UserSeed;
    use crate::generation::seed_world::{PlanOptions, SeedGenerator};
    let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    d2r_assets::gamefiles::require();
    let mut g = SeedGenerator::open(&root).unwrap();
    let j = g.joined_plan(UserSeed::CommandLine(3101), 0, &[2, 1], &PlanOptions::default()).unwrap();
    let mut src = crate::generation::assembly::Roots::layout(&root).unwrap();
    let mut read = |p: &str| d2r_assets::source::AssetSource::read(&mut src, p).map(|b| b.bytes().to_vec()).map_err(|e| e.to_string());
    let tb = AutomapTables::load(&mut read).unwrap();
    let moor = j.levels.iter().find(|l| l.name.contains("Blood")).map(|l| (l.offset_tiles, l.size_tiles));
    let mut hist: std::collections::BTreeMap<(u32, i32, i32, u32), usize> = Default::default();
    let mut wall: std::collections::BTreeMap<(u32, u32, i32, i32, u32), usize> = Default::default();
    for room in &j.plan.wild.rooms {
        let (ox, oy) = (room.x * 8, room.y * 8);
        if let Some((o, s)) = moor {
            if !((ox as f32) >= o[0] as f32 && (ox as f32) < (o[0] + s[0]) as f32 && (oy as f32) >= o[1] as f32 && (oy as f32) < (o[1] + s[1]) as f32) {
                continue;
            }
        }
        for z in 0..8 {
            for x in 0..8 {
                let v = room.floor[z * 9 + x];
                *hist.entry((v >> 31, ((v >> 20) & 63) as i32, ((v >> 8) & 255) as i32, (v == 0) as u32)).or_default() += 1;
                let w = room.wall[z * 9 + x];
                if w != 0 {
                    *wall.entry((room.tile_type[z * 9 + x], w >> 31, ((w >> 20) & 63) as i32, ((w >> 8) & 255) as i32, 0)).or_default() += 1;
                }
            }
        }
    }
    let lt = j.levels.iter().find(|l| l.name.contains("Blood")).and_then(|l| tb.level_by_name(&l.name)).map_or(2, |l| l.level_type as usize);
    // Built cells of the moor rooms by first candidate cel (river 4..=8, bridge 73..=79) with tile boxes.
    let levels: Vec<(String, [i64; 4])> = j.levels.iter().map(|l| (l.name.clone(), [l.offset_tiles[0] as i64, l.offset_tiles[1] as i64, l.size_tiles[0] as i64, l.size_tiles[1] as i64])).collect();
    eprintln!("levels {levels:?}; moor centre tile {:?}", j.level_centre_tiles(2));
    let census = |m: &AutomapGrid, tag: &str| {
        let mut by: std::collections::BTreeMap<(u8, u16), (usize, [f32; 4])> = Default::default();
        for r in m.rooms.iter().filter(|r| r.level == 2) {
            for c in &m.cells[r.cells.start as usize..r.cells.end as usize] {
                let e = by.entry((c.kind, c.cands[0])).or_insert((0, [f32::MAX, f32::MAX, f32::MIN, f32::MIN]));
                e.0 += 1;
                e.1 = [e.1[0].min(c.tile[0]), e.1[1].min(c.tile[1]), e.1[2].max(c.tile[0]), e.1[3].max(c.tile[1])];
            }
        }
        for ((k, cel), (n, b)) in &by {
            eprintln!("{tag} CELLS kind {k} cel {cel}: {n} cells, tiles x {}..{} y {}..{}", b[0], b[2], b[1], b[3]);
        }
    };
    let m = AutomapGrid::build(&tb, &j.plan, &levels, &mut read).unwrap();
    census(&m, "BUILT");
    // SOURCE (automap.txt, "1 Wilderness"): no fl row for plain grass (style 0 sequence 0) nor for
    // styles 17 / 18, so the open moor draws no floor cell; paths (style 0, 1..47) do.
    assert!(tb.candidates(lt, 0, 0, 0).is_none() && tb.candidates(lt, 0, 17, 1).is_none() && tb.candidates(lt, 0, 18, 1).is_none());
    assert_eq!(tb.candidates(lt, 0, 0, 22), Some(&[0u16, 1, 2, 3][..]));
    assert!(hist.iter().any(|(k, n)| k.0 == 0 && k.1 == 0 && k.2 == 0 && *n > 500), "most moor floor is plain grass");
    // The seed 3101 moor river (River T / B / M cels 4, 5, 6) comes from the preset floor layers,
    // a strip at tile x 85..=90 along the level's whole height.
    let river: Vec<&Cell> = m.rooms.iter().filter(|r| r.level == 2).flat_map(|r| &m.cells[r.cells.start as usize..r.cells.end as usize]).filter(|c| c.kind == KIND_FLOOR && (4..=8).contains(&c.cands[0])).collect();
    assert!(river.len() > 300 && river.iter().all(|c| (85.0..=90.0).contains(&c.tile[0])), "river cells {}", river.len());
    eprintln!("moor level type {lt}; floor (hidden, style, seq, empty): count, rule");
    for ((h, s, q, e), n) in &hist {
        eprintln!("FLOOR hidden {h} style {s} seq {q} empty {e}: {n} tiles, rule {:?}", tb.candidates(lt, 0, *s, *q));
    }
    for ((k, h, s, q, _), n) in &wall {
        eprintln!("WALL kind {k} hidden {h} style {s} seq {q}: {n} tiles, rule {:?}", tb.candidates(lt, *k as usize, *s, *q));
    }
}


#[test]
fn fade_modes_source_values() {
    let o = FadeOpacity::default();
    assert_eq!((o.max, o.high, o.low, o.min), (0.85, 0.65, 0.5, 0.25), "automaphd.json");
    let a = |m, mini, tiles, act, custom, d2| fade_alpha(m, &o, mini, tiles, act, custom, d2);
    // No: max on both layouts.
    assert_eq!(a(Fade::No, false, true, 0, 55., Some(0.)), 0.85);
    assert_eq!(a(Fade::No, true, true, 0, 55., None), 0.85);
    // Everything: custom / 100, clamped.
    assert!((a(Fade::Everything, false, true, 0, 55., None) - 0.55).abs() < 1e-6);
    assert_eq!(a(Fade::Everything, true, true, 3, 150., None), 1.0);
    assert_eq!(a(Fade::Everything, false, true, 0, -5., None), 0.0);
    // Auto: acts 1 and 3 high (minimap low), the other acts max.
    for act in 0..5u8 {
        let want = if act == 0 || act == 2 { (0.65, 0.5) } else { (0.85, 0.85) };
        assert_eq!((a(Fade::Auto, false, true, act, 55., None), a(Fade::Auto, true, true, act, 55., None)), want, "act {act}");
    }
    // Center: rings by squared distance (inclusive bounds), max beyond; not on the minimap or town tile sets.
    let rings = [(0., 0.25), (1225., 0.25), (1226., 0.5), (4900., 0.5), (4901., 0.65), (11025., 0.65), (11026., 0.85)];
    for (d2, want) in rings {
        assert_eq!(a(Fade::Center, false, true, 0, 55., Some(d2)), want, "d2 {d2}");
    }
    assert_eq!(a(Fade::Center, false, true, 0, 55., None), 0.85);
    assert_eq!(a(Fade::Center, true, true, 0, 55., Some(0.)), 0.85);
    assert_eq!(a(Fade::Center, false, false, 1, 55., Some(0.)), 0.85);
}

#[test]
fn fade_state_minimap_skips_center() {
    assert_eq!(Fade::default(), Fade::No, "setting default 0");
    assert_eq!([0, 1, 2, 3, 4, -1].map(Fade::from_value), [Fade::No, Fade::Center, Fade::Everything, Fade::Auto, Fade::No, Fade::Auto]);
    assert_eq!(["no", "Center", "everything", "auto", "2", "x"].map(Fade::parse), [Some(Fade::No), Some(Fade::Center), Some(Fade::Everything), Some(Fade::Auto), Some(Fade::Everything), None]);
    // Full screen: Center is kept.
    let mut s = FadeState::new(Fade::No);
    assert_eq!(s.set(Fade::Center, false), Fade::Center);
    assert_eq!(s.resolve(false), Fade::Center);
    // Then the minimap: the draw remaps Center (previous Center, not No) to No and keeps it.
    assert_eq!(s.resolve(true), Fade::No);
    assert_eq!(s.resolve(false), Fade::No);
    // Minimap option changes skip Center in both directions.
    let mut s = FadeState::new(Fade::No);
    assert_eq!(s.set(Fade::Center, true), Fade::Everything);
    assert_eq!(s.set(Fade::Center, true), Fade::No);
    // The Fade Automap key cycles 0 -> 1 -> 2 -> 3 -> 0 on full screen, skips Center on the minimap.
    let mut s = FadeState::new(Fade::No);
    let full: Vec<_> = (0..4).map(|_| s.cycle(false)).collect();
    assert_eq!(full, [Fade::Center, Fade::Everything, Fade::Auto, Fade::No]);
    let mini: Vec<_> = (0..3).map(|_| s.cycle(true)).collect();
    assert_eq!(mini, [Fade::Everything, Fade::Auto, Fade::No]);
}

#[test]
fn shift_arrows_and_center_when_cleared() {
    let mut s = Shift::default();
    assert!(s.key(0x25) && s.key(0x25) && s.key(0x26) && s.key(0x28) && s.key(0x28));
    assert_eq!(s, Shift { x: -32, y: 16 });
    assert!(s.key(0x27));
    assert_eq!(s, Shift { x: -16, y: 16 });
    assert!(!s.key(0x4D) && !s.key(0x24) && !s.key(0x29));
    s.open(false);
    assert_eq!(s, Shift { x: -16, y: 16 }, "Center When Cleared off keeps the shift");
    s.open(true);
    assert_eq!(s, Shift::default(), "Center When Cleared re-centres on open");
    s.key(0x27);
    s.layout_changed();
    assert_eq!(s, Shift::default(), "size mode change clears the shift");
}

#[test]
fn options_settings_modes_shift_reopen() {
    use serde_json::json;
    let o = FadeOpacity::default();
    // Settings: new profile, saved values kept, missing keys and out-of-range values.
    let new = Settings::NEW_PROFILE;
    assert_eq!(new, Settings { fade: Fade::No, custom_opacity: 50, center_when_cleared: true });
    assert_eq!(Settings::from_settings_json(&json!({})), new, "no saved keys -> new profile");
    let saved = Settings::from_settings_json(&json!({"AutoMapFade": 2, "AutoMapFadeAllCustomOpacity": 55, "AutoMap Centers": 0}));
    assert_eq!(saved, Settings { fade: Fade::Everything, custom_opacity: 55, center_when_cleared: false }, "saved values kept");
    let host = Settings::from_settings_json(&json!({"AutoMapFade": 3, "AutoMapFadeAllCustomOpacity": 85, "AutoMap Centers": 1}));
    assert_eq!(host, Settings { fade: Fade::Auto, custom_opacity: 85, center_when_cleared: true }, "an existing 85 stays 85");
    let wild = Settings::from_settings_json(&json!({"AutoMapFade": 9, "AutoMapFadeAllCustomOpacity": -4, "AutoMap Centers": 7}));
    assert_eq!(wild, Settings { fade: Fade::Auto, custom_opacity: 0, center_when_cleared: true }, "clamped to the ranges");
    let bad = Settings::from_settings_json(&json!({"AutoMapFade": "2", "AutoMapFadeAllCustomOpacity": 12.5}));
    assert_eq!(bad, new, "non-integer values keep the defaults");

    // Four modes x full screen / minimap, acts 1 (0) and 2 (1); Center rings on full screen only.
    for (mode, act, full, mini) in [
        (Fade::No, 0, o.max, o.max),
        (Fade::Everything, 0, 0.55, 0.55),
        (Fade::Auto, 0, o.high, o.low),
        (Fade::Auto, 2, o.high, o.low),
        (Fade::Auto, 1, o.max, o.max),
        (Fade::Auto, 4, o.max, o.max),
    ] {
        let s = Settings { fade: mode, custom_opacity: 55, center_when_cleared: true };
        let f = Options::new(s, false, true);
        assert_eq!(f.alpha(act), (full, false), "{mode:?} act {act} full screen");
        assert_eq!(f.cell_alpha(act, 100.), full, "{mode:?} has no rings");
        let m = Options::new(s, true, true);
        assert_eq!(m.alpha(act), (mini, false), "{mode:?} act {act} minimap");
    }
    let c = Options::new(Settings { fade: Fade::Center, ..new }, false, true);
    assert_eq!(c.alpha(0), (o.max, true), "Center: rings on, max outside");
    let rings: Vec<f32> = [0., 1225., 1226., 4900., 4901., 11025., 11026., 1e6].iter().map(|&d| c.cell_alpha(0, d)).collect();
    assert_eq!(rings, [o.min, o.min, o.low, o.low, o.high, o.high, o.max, o.max]);

    // Minimap remap through frame(): Center from a stored Center -> No, stored back in `fade`.
    let mut c = c;
    assert!(c.frame(true, true), "remap changes the drawn mode");
    assert_eq!((c.mode(), c.fade), (Fade::No, Fade::No));
    assert_eq!(c.alpha(0), (o.max, false));
    assert!(!c.frame(false, true), "back to full screen stays No");
    // Choosing Center on the minimap: from No -> Everything, from Everything -> No.
    let mut m = Options::new(new, true, true);
    m.fade = Fade::Center;
    assert!(m.frame(true, true));
    assert_eq!((m.mode(), m.fade), (Fade::Everything, Fade::Everything));
    assert_eq!(m.alpha(0), (0.5, false), "new-profile custom opacity 50");
    m.fade = Fade::Center;
    m.frame(true, true);
    assert_eq!(m.mode(), Fade::No);
    // Full screen keeps Center; a custom opacity change applies at once.
    let mut f = Options::new(new, false, true);
    f.fade = Fade::Center;
    assert!(f.frame(false, true));
    assert_eq!((f.mode(), f.fade), (Fade::Center, Fade::Center));
    f.fade = Fade::Everything;
    f.custom_opacity = 30.;
    f.frame(false, true);
    assert_eq!(f.alpha(0), (0.3, false));
    // Fade Automap cycle: full screen 2 -> 3 -> 0 -> 1, minimap skips Center.
    let full: Vec<_> = (0..4).map(|_| f.cycle_fade()).collect();
    assert_eq!(full, [Fade::Auto, Fade::No, Fade::Center, Fade::Everything]);
    assert_eq!(f.fade, Fade::Everything);
    let mut m = Options::new(new, true, true);
    let mini: Vec<_> = (0..3).map(|_| m.cycle_fade()).collect();
    assert_eq!(mini, [Fade::Everything, Fade::Auto, Fade::No]);

    // Shift: arrows only while shown; full screen <-> minimap clears it.
    let mut s = Options::new(new, false, true);
    assert!(s.key(0x25) && s.key(0x28) && !s.key(0x4D));
    assert_eq!(s.shift(), Shift { x: -16, y: 16 });
    s.frame(false, false);
    assert!(!s.key(0x27), "hidden map ignores arrows");
    assert_eq!(s.shift(), Shift { x: -16, y: 16 }, "closing keeps the shift");
    // Reopening with Center When Cleared on re-centres.
    s.frame(false, true);
    assert_eq!(s.shift(), Shift::default());
    s.key(0x27);
    s.frame(true, true);
    assert_eq!(s.shift(), Shift::default(), "size mode change clears");
    s.key(0x26);
    s.frame(true, true);
    assert_eq!(s.shift(), Shift { x: 0, y: -16 }, "same mode keeps the shift");
    // Center When Cleared off: reopening keeps the shift; switching the option on re-centres on the next open.
    let mut k = Options::new(saved, false, true);
    k.key(0x27);
    k.key(0x27);
    k.frame(false, false);
    k.frame(false, true);
    assert_eq!(k.shift(), Shift { x: 32, y: 0 }, "off keeps the shift on reopen");
    k.center_when_cleared = true;
    k.frame(false, true);
    assert_eq!(k.shift(), Shift { x: 32, y: 0 }, "no reopen, no clear");
    k.frame(false, false);
    k.frame(false, true);
    assert_eq!(k.shift(), Shift::default());
}

#[test]
fn terror_zones_schedule_names_and_info_text() {
    use serde_json::json;
    // Setting: AutoMap Desecrated Zone, default on, clamped.
    assert!(show_terror_zones_from_settings_json(&json!({})));
    assert!(!show_terror_zones_from_settings_json(&json!({"AutoMap Desecrated Zone": 0})));
    assert!(show_terror_zones_from_settings_json(&json!({"AutoMap Desecrated Zone": 5})));
    assert!(show_terror_zones_from_settings_json(&json!({"AutoMap Desecrated Zone": "0"})), "non-integer keeps the default");

    // Hash = standard SHA-1 of the 8 LE key bytes, first word LE (expected values: Python hashlib).
    assert_eq!(terror_hash(0), 1463877125);
    assert_eq!(terror_hash(1764892800 ^ 16665365343970128666), 2014540541);
    assert_eq!(utc_seconds("2025-12-05 00:00:00"), Some(1764892800));
    assert_eq!(utc_seconds("1970-01-01 00:00:00"), Some(0));
    assert_eq!(utc_seconds("2024-02-29 12:34:56"), Some(1709210096));
    assert_eq!(utc_seconds(""), None);

    // Installed schedule shape (start, seed, 30 min, no break, 34 zones), dummy zone ids; expected
    // picks from the scratch Python reference of the same STATIC rule.
    let zones: Vec<serde_json::Value> = (0..34).map(|i| json!({"id": format!("z{i}"), "levels": [{"level_id": 100 + i}]})).collect();
    let doc = json!({"desecrated_zones": [
        {"start_time_utc": "", "seed": 1, "zone_duration_minutes": 30, "zones": zones.clone()},
        {"start_time_utc": "2025-12-05 00:00:00", "end_time_utc": "", "seed": 16665365343970128666u64,
         "zone_duration_minutes": 30, "break_duration_minutes": 0,
         "zones": zones, "game_difficulties": {"type": "x", "expansion": {"type": "y",
            "normal": {"ladder_enabled": true, "non_ladder_enabled": true, "defaults": {"bound_incl_min": 3, "bound_incl_max": 45, "boost_level": 2, "boost_experience_percent": 25}}}}}
    ]});
    let tz = TerrorZones::parse(&doc.to_string()).unwrap();
    assert_eq!(tz.configs.len(), 1, "config without a start is skipped");
    let c = &tz.configs[0];
    assert_eq!((c.start, c.end, c.zones.len()), (1764892800, None, 34));
    assert_eq!(c.bounds, vec![TerrorBounds { version: "expansion".into(), difficulty: 0, ladder: true, non_ladder: true, min: 3, max: 45, boost_level: 2, boost_experience_percent: 25 }]);
    let first20: Vec<usize> = (0..20).map(|s| c.pick(s).unwrap()).collect();
    assert_eq!(first20, [15, 3, 8, 24, 27, 19, 28, 23, 2, 10, 31, 13, 11, 21, 32, 9, 6, 12, 29, 20]);
    assert_eq!(c.pick(336), Some(6));
    assert_eq!(c.pick(17114), Some(5));
    assert!(first20.windows(2).all(|w| w[0] != w[1]), "no immediate repeat");
    assert_eq!(c.slot(1764892799), None, "before the start");
    assert_eq!((c.slot(1764892800), c.slot(1764894599), c.slot(1764894600)), (Some(0), Some(0), Some(1)));
    let a = tz.active(1764894600 + 10).unwrap();
    assert_eq!((a.slot, a.zone, a.id.as_str(), a.levels.clone(), a.ends), (1, 3, "z3", vec![103], 1764896400));
    // Breaks: 20 min zone + 10 min break.
    let mut b = c.clone();
    b.zone_minutes = 20;
    b.break_minutes = 10;
    assert_eq!((b.slot(b.start + 1199), b.slot(b.start + 1200), b.slot(b.start + 1800)), (Some(0), None, Some(1)));
    b.end = Some(b.start + 3600);
    assert_eq!(b.slot(b.start + 3600), None, "after the end");

    // Names: levels.txt LevelGroup -> levelgroups.txt NameString, else LevelName.
    let groups = b"LevelGroupId\tParentLevelGroupId\tNameString\nNull\t\t\nAct 1\t\tact1\nAct 1 - Catacombs\tAct 1\tCatacombs\nAct 1 - Cathedral\tAct 1\tCathedral\n";
    let levels = b"Name\tId\tLevelName\tLevelGroup\nNull\t0\t\t\nCathedral\t33\tCathedral\tAct 1 - Cathedral\nCat 1\t34\tCatacombs Level 1\tAct 1 - Catacombs\nCat 2\t35\tCatacombs Level 2\tAct 1 - Catacombs\nLoose\t36\tLoose Level\t\nBad\t37\tBad Level\tNo Such Group\n";
    let names = TerrorNames::from_tables(levels, groups).unwrap();
    let e = names.entries(&[33, 34, 35, 36, 34, 37, 0]);
    assert_eq!(e, vec![TerrorEntry::Group(3), TerrorEntry::Group(2), TerrorEntry::Level(36), TerrorEntry::Level(37)]);
    let keys: Vec<&str> = e.iter().map(|&x| names.key(x)).collect();
    assert_eq!(keys, ["Cathedral", "Catacombs", "Loose Level", "Bad Level"]);

    // Info text.
    let (lf, rf) = ("Terrorized: %d", "+%d more");
    let act = [(34u32, 47i32), (35, 47)];
    let n2 = vec!["Catacombs".to_string(), "Cathedral".to_string()];
    assert_eq!(terror_info_lines(true, false, 35, &act, &n2, lf, rf), ["Terrorized: 47"], "in the zone: the setting is not checked");
    assert_eq!(terror_info_lines(true, true, 1, &act, &n2, lf, rf), n2, "elsewhere: the zone list");
    assert!(terror_info_lines(true, false, 1, &act, &n2, lf, rf).is_empty(), "setting off");
    assert!(terror_info_lines(false, true, 35, &act, &n2, lf, rf).is_empty(), "layout field off");
    assert!(terror_info_lines(true, true, 1, &[], &[], lf, rf).is_empty(), "no active zone (disabled game or none scheduled)");
    let n17: Vec<String> = (0..17).map(|i| format!("L{i}")).collect();
    let l = terror_info_lines(true, true, 1, &act, &n17, lf, rf);
    assert_eq!((l.len(), l[14].as_str(), l[15].as_str()), (16, "L14", "+2 more"));
}

#[test]
fn first_frame_seed_from_stored_center_on_minimap() {
    // H39 R1: a stored Center with a minimap layout. The client's game-start init (`Options::new` with the
    // setting) gives prev = Center, so the draw's minimap remap gives No, and No is stored back (STATIC). Applying
    // the stored value later through the option callback from the start value No gives Everything instead.
    let stored = Settings { fade: Fade::Center, ..Settings::NEW_PROFILE };
    let mut seeded = Options::new(stored, true, false);
    seeded.frame(true, false);
    assert_eq!((seeded.mode(), seeded.fade), (Fade::No, Fade::No), "init from the stored setting");
    let mut late = Options::new(Settings::NEW_PROFILE, true, false);
    late.frame(true, false);
    late.fade = Fade::Center;
    late.frame(true, false);
    assert_eq!(late.fade, Fade::Everything, "the callback path the seed avoids");
    // Full screen: both paths keep Center.
    let mut full = Options::new(stored, false, false);
    full.frame(false, false);
    assert_eq!(full.fade, Fade::Center);
    // Drawing the first frame changed only the current mode. The first callback still
    // sees the stored Center, then records No as the previous value for the next callback.
    seeded.fade = Fade::Center;
    seeded.frame(true, false);
    assert_eq!(seeded.fade, Fade::No, "first manual Center after the stored Center");
    seeded.fade = Fade::Center;
    seeded.frame(true, false);
    assert_eq!(seeded.fade, Fade::Everything, "second manual Center after the callback recorded No");
}

/// Town pictures: the classic `AUTOMAP_RevealTownCallback` grids (redivivus / d2decomped),
/// pure values.
#[test]
fn town_pictures_grid_values() {
    assert_eq!(tile_px([10, 4]), [48, 56], "8 (x - y), 4 (x + y)");
    assert!(town_grid(1).is_none() && town_cels(1, 0, [0, 0]).is_empty(), "the Rogue Encampment has no picture");
    // Lut Gholein, File2 (index 1): cels from 0, the empty ones skipped.
    let w = town_cels(40, 1, [0, 0]);
    assert_eq!(w.iter().map(|c| c.cel).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 13, 14, 17, 18]);
    assert_eq!((w[0].px, w.last().unwrap().px), ([-293, -119], [27, 181]), "x0 = -(160 * 5 / 2 + 53), y0 = -400 / 2 + 81");
    assert!(w.iter().all(|c| c.set == TownSet::Act2 && c.file_frame().0 == 0));
    // Any other file: cels from 20 (the second HD file).
    let n = town_cels(40, 2, [0, 0]);
    assert_eq!(n.iter().map(|c| c.cel).collect::<Vec<_>>(), vec![21, 22, 23, 24, 26, 27, 28, 29, 31, 32, 33, 34, 37, 38]);
    assert_eq!(n[2].file_frame(), (1, 3));
    let a4 = town_cels(103, 0, [10, 4]);
    assert_eq!(a4.iter().map(|c| (c.cel, c.px)).collect::<Vec<_>>(), vec![(0, [-133, -40]), (1, [3, -40]), (2, [-133, 50]), (3, [3, 50])]);
    assert_eq!(a4[0].centre, [10., 4.]);
    let a5 = town_cels(109, 3, [0, 0]);
    assert_eq!(a5.iter().map(|c| (c.cel, c.px)).collect::<Vec<_>>(), vec![(0, [-250, -15]), (1, [-70, -15]), (2, [110, -15]), (3, [-250, 155]), (4, [-70, 155]), (5, [110, 155])]);
    assert_eq!(a5[5].file_frame(), (0, 5));
    let fields = serde_json::json!({"tilesAct2TownFilename": ["AUTOMAP/Act2TownW/Tiles", "AUTOMAP/Act2TownN/Tiles"], "tilesAct4TownFilename": "AUTOMAP/Act4Town/Tiles"});
    assert_eq!(town_files(&fields, TownSet::Act2), vec!["AUTOMAP/Act2TownW/Tiles", "AUTOMAP/Act2TownN/Tiles"]);
    assert_eq!(town_files(&fields, TownSet::Act4), vec!["AUTOMAP/Act4Town/Tiles"]);
    assert!(town_files(&fields, TownSet::Act5).is_empty());
    // DC6: 24-byte header (directions 1, frames 2), pointers, frame headers.
    let mut b = vec![0u8; 24];
    b[16] = 1;
    b[20] = 2;
    let (p0, p1) = (32u32, 64u32);
    b.extend_from_slice(&p0.to_le_bytes());
    b.extend_from_slice(&p1.to_le_bytes());
    for (w, h, ox, oy) in [(160u32, 100u32, -3i32, 7i32), (16, 32, -8, 4)] {
        for v in [0u32, w, h, ox as u32, oy as u32, 0, 0, 0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    assert_eq!(dc6_frame(&b, 0), Some((160, 100, -3, 7)));
    assert_eq!(dc6_frame(&b, 1), Some((16, 32, -8, 4)));
    assert_eq!(dc6_frame(&b, 2), None);
    assert_eq!(dc6_frame(&b[..20], 0), None);
}

/// Town pictures on the installed data (game files, skipped when absent): the town plans of Lut Gholein, the
/// Pandemonium Fortress and Harrogath give their pictures and no init reveal; the classic DC6 and HD frame counts and
/// sizes; the MaxiMap frame 0 anchor against the viewer's cell quad (-32, -112) / 4 (the DC6 anchor HYPOTHESIS).
#[test]
fn town_plans_and_installed_frames() {
    use crate::generation::seed_pairing::UserSeed;
    use crate::generation::seed_world::{PlanOptions, SeedGenerator};
    let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    d2r_assets::gamefiles::require();
    let mut src = crate::generation::assembly::Roots::layout(&root).unwrap();
    let mut read = |p: &str| d2r_assets::source::AssetSource::read(&mut src, p).map(|b| b.bytes().to_vec()).map_err(|e| e.to_string());
    let tb = AutomapTables::load(&mut read).unwrap();
    let mut g = SeedGenerator::open(&root).unwrap();
    for (level, set, want) in [(40, TownSet::Act2, None), (103, TownSet::Act4, Some(4)), (109, TownSet::Act5, Some(6))] {
        let sp = g.level_plan(UserSeed::CommandLine(3101), 0, level, &PlanOptions::default()).unwrap();
        let m = AutomapGrid::build(&tb, &sp.plan, &[], &mut read).unwrap();
        let files: Vec<_> = sp.plan.pieces.iter().map(|p| (p.def, p.file)).collect();
        eprintln!("town {level}: pieces (lvlprest Def, file) {files:?}, {} rooms ({} at init), {} cells, {} pictures, cels {:?}, centre {:?}", m.rooms.len(), m.rooms.iter().filter(|r| r.at_init).count(), m.cells.len(), m.towns.len(), m.towns.iter().map(|c| c.cel).collect::<Vec<_>>(), m.towns.first().map(|c| c.centre));
        assert!(m.towns.iter().all(|c| c.set == set));
        assert!(m.rooms.iter().all(|r| !r.at_init), "the town callback replaces the room reveal at level init");
        match want {
            Some(n) => assert_eq!(m.towns.len(), n),
            None => {
                let f = sp.plan.pieces[0].file;
                assert_eq!(m.towns.len(), if f == 1 { 15 } else { 14 }, "Lut Gholein file {f}");
            }
        }
    }
    // The installed frames.
    let gf = d2r_assets::gamefiles::active().unwrap();
    let dc6 = |name: &str| gf.read(&format!("data/global/ui/automap/{name}.dc6")).ok();
    for name in ["act2map", "act4map", "extnmap", "maximap", "act2maps"] {
        let Some(b) = dc6(name) else {
            eprintln!("classic {name}.dc6: not installed");
            continue;
        };
        let frames = u32::from_le_bytes(b[16..20].try_into().unwrap()) * u32::from_le_bytes(b[20..24].try_into().unwrap());
        let f: Vec<_> = (0..frames.min(3) as usize).filter_map(|i| dc6_frame(&b, i)).collect();
        eprintln!("classic {name}.dc6: {frames} frames, first (w, h, ox, oy) {f:?}");
        if name == "maximap" {
            if let Some((w, h, ox, oy)) = f.first().copied() {
                let quad = [4 * ox, 4 * (oy - h as i32), 4 * w as i32, 4 * h as i32];
                eprintln!("MaxiMap frame 0 bottom-left anchor x 4 = {quad:?} vs the viewer cell quad [-32, -112, 64, 128]: {}", if quad == [-32, -112, 64, 128] { "MATCH" } else { "differs" });
            }
        }
    }
    for name in ["act2townw", "act2townn", "act4town", "act5town"] {
        match gf.read(&format!("data/hd/global/ui/automap/{name}/tiles.sprite")).map(|b| d2r_assets::sprite::header(&b)) {
            Ok(Ok(h)) => eprintln!("HD {name}/tiles.sprite: {} frames, {}x{}", h.frames, h.frame_width, h.height),
            e => eprintln!("HD {name}/tiles.sprite: {:?}", e.err()),
        }
    }
}

/// `NET.client-waypoints.minimap-two-chests`, user ZIP 6: "minimap now shows two chests in act 1":
/// the Rogue Encampment automap has one Bank marker (objects.txt 267, `AutoMap` cel 319) and no `chest` cel (318)
/// for each seed. Game data from `D2R_ROOT` (`.local/extracted`); skipped without it.
#[test]
fn act1_camp_has_one_bank_marker() {
    use crate::generation::seed_pairing::UserSeed;
    use crate::generation::seed_world::{PlanOptions, SeedGenerator};
    let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    d2r_assets::gamefiles::require();
    let mut g = SeedGenerator::open(&root).unwrap();
    let mut src = crate::generation::assembly::Roots::layout(&root).unwrap();
    let mut read = |p: &str| d2r_assets::source::AssetSource::read(&mut src, p).map(|b| b.bytes().to_vec()).map_err(|e| e.to_string());
    let tb = AutomapTables::load(&mut read).unwrap();
    let mut bad = Vec::new();
    for seed in [3101u32, 678_073_851, 1_014_991_838, 1, 2, 3, 7, 12345, 99_999, 4_000_000_000, 225_247_006] {
        let j = g.joined_plan(UserSeed::CommandLine(seed), 0, &[1, 2], &PlanOptions::default()).unwrap();
        let levels: Vec<(String, [i64; 4])> = j.levels.iter().map(|l| (l.name.clone(), [l.offset_tiles[0] as i64, l.offset_tiles[1] as i64, l.size_tiles[0] as i64, l.size_tiles[1] as i64])).collect();
        let m = AutomapGrid::build(&tb, &j.plan, &levels, &mut read).unwrap();
        let camp_objects: Vec<([f32; 2], u16)> = m.rooms.iter().filter(|r| r.level == 1).flat_map(|r| r.cells.clone())
            .map(|c| &m.cells[c as usize]).filter(|c| c.kind == KIND_OBJECT).map(|c| (c.tile, c.cands[0])).collect();
        let presets: Vec<_> = j.plan.preset_units.iter().filter(|u| u.unit_type == 2 && u.objects_record == Some(267)).map(|u| u.subtile).collect();
        let wild: Vec<_> = j.plan.wild.units.iter().filter(|u| u.unit_type == 2 && tb.ds1_object_record(j.plan.act as i32 + 1, u.id) == Some(267)).map(|u| (u.room, u.subtile)).collect();
        let banks = camp_objects.iter().filter(|o| o.1 == 319).count();
        // ZIP 6 bug 5: the drawn chest pictures of the camp, any kind (the Stash_Box tile and an object marker)
        let pictures: Vec<_> = m.rooms.iter().filter(|r| r.level == 1).flat_map(|r| r.cells.clone()).map(|c| &m.cells[c as usize])
            .filter(|c| c.cands[..c.n as usize].contains(&319)).map(|c| (c.tile, c.kind)).collect();
        let chests = camp_objects.iter().filter(|o| o.1 == 318).count();
        eprintln!("seed {seed}: camp object markers {camp_objects:?}; Bank presets {presets:?} wild {wild:?}");
        // ZIP 6 bug 5: every cell (any kind) within 2 tiles of the Bank marker, with all its candidate cels
        if let Some(bank) = camp_objects.iter().find(|o| o.1 == 319).map(|o| o.0) {
            let near: Vec<_> = m.cells.iter().filter(|c| (c.tile[0] - bank[0]).abs() <= 2. && (c.tile[1] - bank[1]).abs() <= 2.).map(|c| (c.tile, c.kind, &c.cands[..c.n as usize])).collect();
            eprintln!("seed {seed}: cells near the Bank marker {near:?}");
        }
        eprintln!("seed {seed}: cel 319 cells in the camp {pictures:?}");
        // classic AUTOMAP_RevealUnitsInRoom: no Bank object cell outside Acts III / IV; the DS1 tile draws the chest
        if banks != 0 || chests != 0 || pictures.len() != 1 {
            bad.push((seed, banks, chests, pictures.len()));
        }
    }
    assert!(bad.is_empty(), "(seed, Bank markers, chest markers, cel 319 pictures): {bad:?}");
}

/// The classic class rules of the object cells (`object_cell_allowed`, redivivus `AUTOMAP_RevealUnitsInRoom`).
#[test]
fn object_cells_follow_the_classic_class_rules() {
    for act in 0..5 {
        assert_eq!(object_cell_allowed(267, act, 1), act == 2 || act == 3, "Bank in act index {act}");
    }
    assert!(object_cell_allowed(402, 1, 74));
    assert!(!object_cell_allowed(402, 1, 50));
    assert!(!object_cell_allowed(366, 2, 92), "the static plan cannot establish open sewer stairs");
    assert!(object_cell_allowed(74, 1, 40), "the ordinary trapdoor uses the same art without a mode gate");
    assert!(object_cell_allowed(100, 0, 1));
}

#[test]
fn installed_sewer_stairs_leave_the_shared_cel_to_the_live_mode() {
    use crate::generation::seed_pairing::UserSeed;
    use crate::generation::seed_world::{PlanOptions, SeedGenerator};

    let files = d2r_assets::gamefiles::require();
    let mut read = |path: &str| files.read(path).map_err(|e| e.to_string());
    let tables = AutomapTables::load(&mut read).unwrap();
    assert_eq!(tables.object_cel(366), Some(223));
    assert_eq!(tables.object_cel(74), Some(223));
    let mut generator = SeedGenerator::open(files.mirror()).unwrap();
    let mut plan = generator.level_plan(UserSeed::CommandLine(3), 0, 92, &PlanOptions::default()).unwrap().plan;
    let stairs = plan.preset_units.iter().position(|u| u.unit_type == 2 && u.objects_record == Some(366))
        .expect("Kurast sewer drain stairs");
    let tile = plan.preset_units[stairs].subtile.map(|n| n as f32 / 5.);
    let mut count = |plan: &MapPlan| {
        let map = AutomapGrid::build(&tables, plan, &[], &mut read).unwrap();
        map.cells.iter().filter(|c| c.kind == KIND_OBJECT && c.tile == tile && c.cands[0] == 223).count()
    };
    assert_eq!(count(&plan), 0, "a static stair icon would also survive a reset or full reveal");
    // Same location and original art, changing only the object class.
    plan.preset_units[stairs].objects_record = Some(74);
    assert_eq!(count(&plan), 1);
}

/// The
/// classic draw order puts every floor cell before every wall and object cell, whatever room revealed it; inside a
/// layer by (yPixel, xPixel); a second cel at the same position without a distinct priority is rejected.
#[test]
fn classic_draw_order_floors_walls_objects() {
    let cell = |tile: [f32; 2], cel: u16, kind: u8, lower: bool| Cell { tile, cands: [cel, 0, 0, 0], n: 1, kind, lower };
    let cells = vec![
        // room 0 (revealed first): a wall and an object
        cell([2., 2.], 900, KIND_WALL, false),
        cell([3., 2.2], 901, KIND_OBJECT, false),
        // room 1 (revealed later): floors, one of them a duplicate position without priority
        cell([9., 1.], 902, KIND_FLOOR, false),
        cell([9., 1.], 903, KIND_FLOOR, false),
        cell([8., 0.], 904, KIND_FLOOR, false),
        cell([9., 2.], 905, KIND_WALL, true),
    ];
    let rooms = vec![
        Room { rect: [0, 0, 8, 8], level: 1, cells: 0..2, at_init: true, warp: 0 },
        Room { rect: [8, 0, 8, 8], level: 1, cells: 2..6, at_init: true, warp: 0 },
    ];
    let map = AutomapGrid { cells, rooms, near: vec![vec![0, 1], vec![0, 1]], level_rooms: vec![(1, vec![0, 1])], ..Default::default() };
    let r = Reveal::with_rule(&map, RevealRule::Screen);
    assert_eq!(r.cell_order().len(), 6, "both rooms at level init");
    let cels: Vec<u16> = r.drawn_cells(&map).into_iter().map(|(_, c)| c).collect();
    // floors by yPixel: (8,0) y 32, (9,1) y 40 (903 rejected); walls: (2,2) y 16, lower (9,2) y 44 + 24; object last.
    assert_eq!(cels, vec![904, 902, 900, 905, 901]);
    assert_eq!(cell([9., 2.], 1, KIND_WALL, true).pixel(), [56, 68]);
    assert_eq!(cell([3., 2.2], 1, KIND_OBJECT, false).pixel(), [7, 17]);
}

#[test]
fn screen_reveal_updates_immediately_on_level_crossing_under_80_px() {
    let cell = |tile: [f32; 2], cel: u16, kind: u8| Cell { tile, cands: [cel, 0, 0, 0], n: 1, kind, lower: false };
    let cells = vec![
        cell([7., 4.], 100, KIND_FLOOR),
        cell([8., 4.], 200, KIND_FLOOR),
        cell([9., 4.], 307, KIND_OBJECT),
    ];
    let rooms = vec![
        Room { rect: [0, 0, 8, 8], level: 2, cells: 0..1, at_init: false, warp: 0 },
        Room { rect: [8, 0, 8, 8], level: 3, cells: 1..3, at_init: false, warp: 0 },
    ];
    let map = AutomapGrid {
        cells,
        rooms,
        near: vec![vec![0, 1], vec![0, 1]],
        level_rooms: vec![(2, vec![0]), (3, vec![1])],
        ..Default::default()
    };
    let mut r = Reveal::with_rule(&map, RevealRule::Screen);
    // Stand just west of the level border in level 2 (x = 7.9 tiles -> 79 HD).
    assert!(r.update(&map, [79.0, 40.0]));
    assert!(r.is_revealed(0) && !r.is_revealed(1), "only current level 2 reveals before crossing");
    // Step 0.2 tiles (16 classic px < 80 px step) east across the seam into level 3 (x = 8.1 tiles -> 81 HD).
    assert!(r.update(&map, [81.0, 40.0]), "crossing into level 3 reveals immediately without waiting 80 px");
    assert!(r.is_revealed(1));
    assert_eq!(r.cell_order().len(), 3);
}

#[test]
fn full_reveal_overlay_is_non_destructive_and_fade_parses_yes_alias() {
    assert_eq!(Fade::parse("yes"), Some(Fade::Everything));
    assert_eq!(Fade::parse("YES"), Some(Fade::Everything));

    let cell = |tile: [f32; 2], cel: u16, kind: u8| Cell { tile, cands: [cel, 0, 0, 0], n: 1, kind, lower: false };
    let cells = vec![
        cell([1., 1.], 100, KIND_FLOOR),
        cell([9., 1.], 101, KIND_WALL),
        cell([17., 1.], 102, KIND_OBJECT),
        cell([25., 1.], 103, KIND_FLOOR),
    ];
    let rooms = vec![
        Room { rect: [0, 0, 8, 8], level: 2, cells: 0..1, at_init: true, warp: 0 },
        Room { rect: [8, 0, 8, 8], level: 2, cells: 1..2, at_init: false, warp: 0 },
        Room { rect: [16, 0, 8, 8], level: 2, cells: 2..3, at_init: false, warp: 0 },
        Room { rect: [24, 0, 8, 8], level: 3, cells: 3..4, at_init: false, warp: 0 },
    ];
    let map = AutomapGrid {
        cells,
        rooms,
        near: vec![vec![0], vec![1], vec![2], vec![3]],
        level_rooms: vec![(2, vec![0, 1, 2]), (3, vec![3])],
        ..Default::default()
    };
    let r = Reveal::with_rule(&map, RevealRule::Screen);
    // Normally only room 0 (at_init) is revealed.
    assert_eq!(r.drawn_cells(&map).len(), 1);
    assert_eq!(r.drawn_cells_with_full_reveal(&map, None, false).len(), 1);

    // Level-scoped full reveal shows all 3 cells of level 2 in classic floor->wall->object order.
    let lvl2: Vec<u16> = r
        .drawn_cells_with_full_reveal(&map, Some(2), false)
        .into_iter()
        .map(|(_, c)| c)
        .collect();
    assert_eq!(lvl2, vec![100, 101, 102]);

    // Full-plan reveal shows all 4 cells across both levels.
    let all: Vec<u16> = r
        .drawn_cells_with_full_reveal(&map, None, true)
        .into_iter()
        .map(|(_, c)| c)
        .collect();
    assert_eq!(all.len(), 4);
    assert!(all.contains(&103));

    // Underlying player reveal state was never mutated, so turning full reveal off restores 1 cell.
    assert_eq!(r.cell_order().len(), 1);
    assert_eq!(r.drawn_cells(&map).len(), 1);
}
