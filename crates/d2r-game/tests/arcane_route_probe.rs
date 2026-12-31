//! The Arcane Sanctuary (level 74) plan collision of the b29 game (map seed
//! 0x28ee54ff, difficulty 0). The connected client's route from the Sanctuary centre toward the Summoner's tome
//! reached only the cells around the centre, and the cell the server's pad left the hero on had 15 route nodes.
//! Cause: the HOST POLICY global route allowed a diagonal step only past two pattern-free sides; the walkway joints
//! are one pattern-free cell wide on a diagonal staircase (the corner cells carry no collision bit). The source A*
//! tests the pattern only (`path::find_path_masked`), and so does the route now (`D2R_ROUTE_DIAGONAL_PATTERN`).
//! The test drives the route as the cast script does (a leg, the server's source player walk of it, plan again) from
//! each logged cell to the tome, and checks the two-free-sides component still excludes it (the b29 stall).
//! GameFiles test (`D2R_GAME_FILES`). CPU only.
use d2r_game::client_route::{self, client_route};
use d2r_game::objcol;
use d2r_game::path::{self, Cell, PathGrid};
use d2r_game::walkability::CollisionGrid;
use d2r_map::generation::seed_pairing::UserSeed;
use d2r_map::generation::seed_world::{PlanOptions, SeedGenerator};
use d2r_map::generation::window_packets::RingOutputs;
use d2r_map::generation::window_producer::{EngineConfig, ProducerInputs, TerrainCompute, WindowEngine, variation_factory};
use d2r_map::generation::world::WorldConfig;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

fn root() -> PathBuf {
    // Install the file provider before the plan opens any tables, even in an isolated run.
    d2r_assets::gamefiles::require();
    PathBuf::from(std::env::var("D2R_WINDOW_FIXTURE_ROOT").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../..").into()))
}

struct NoTerrain;
impl TerrainCompute for NoTerrain {
    fn compute(&self, _packet: &[u8]) -> d2r_map::generation::window_producer::Result<RingOutputs> {
        Err(d2r_map::generation::window_producer::ProducerError::Unresolved("arcane probe: no terrain compute".into()))
    }
    fn label(&self) -> String {
        "arcane probe: none".into()
    }
}

fn free(grid: &impl PathGrid, c: Cell) -> bool {
    !path::blocked(grid, c, path::PLAYER_SIZE, path::mask::PLAYER_PATH)
}

/// The route search's neighbourhood (8 neighbours, a diagonal only past two free sides) inside a box.
fn component(grid: &impl PathGrid, from: Cell, lo: Cell, hi: Cell) -> HashSet<Cell> {
    let inside = |c: Cell| c[0] >= lo[0] && c[1] >= lo[1] && c[0] <= hi[0] && c[1] <= hi[1];
    let open = |c: Cell| inside(c) && free(grid, c);
    let mut seen = HashSet::new();
    if !open(from) {
        return seen;
    }
    let mut q = VecDeque::from([from]);
    seen.insert(from);
    while let Some(c) = q.pop_front() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let n = [c[0] + dx, c[1] + dz];
            if !open(n) || seen.contains(&n) {
                continue;
            }
            if dx != 0 && dz != 0 && !(open([c[0] + dx, c[1]]) && open([c[0], c[1] + dz])) {
                continue;
            }
            seen.insert(n);
            q.push_back(n);
        }
    }
    seen
}

/// The server's walk of one run (source player path, step collision re-plans): the end cell.
fn server_walk(grid: &impl PathGrid, from: Cell, to: Cell) -> Cell {
    let mut w = path::PlayerWalk::plan_with(grid, path::centre_of(from), path::centre_of(to), false);
    let mut pos = path::centre_of(from);
    for _ in 0..100_000 {
        match w.step(grid, pos, 0.5) {
            Some(q) => pos = q,
            None if w.done() => break,
            None => {}
        }
    }
    path::cell_of(pos)
}

fn cheb(a: Cell, b: Cell) -> i32 {
    (a[0] - b[0]).abs().max((a[1] - b[1]).abs())
}

fn arcane_grid() -> Result<(d2r_map::placement::MapPlan, CollisionGrid), Box<dyn std::error::Error>> {
    let root = root();
    // The level's preset tiles come from the install storage (an offline mirror without the Arcane DS1 files fails),
    // the producer tables from the repository (`D2R_WINDOW_FIXTURE_ROOT`).
    let built = (|| -> Result<_, Box<dyn std::error::Error>> {
        let inputs = ProducerInputs::from_window_sources(&root, WorldConfig::default(), Arc::new(NoTerrain))?;
        let mut g = SeedGenerator::open(&root)?;
        let opts = PlanOptions { variation: variation_factory(inputs.source.clone()) };
        let j = g.joined_plan(UserSeed::CommandLine(0x28ee_54ff), 0, &[74], &opts)?;
        let p = j.plan.clone();
        let engine = WindowEngine::new(inputs.with_plan(j.plan)?, EngineConfig::default());
        let gate = engine.piece_gate(0)?;
        Ok((p, CollisionGrid::from_bmcol(&gate.to_bmcol())?))
    })();
    let (p, grid) = built.map_err(|e| format!("the level 74 plan did not build on the installed game files: {e}"))?;
    let grid = with_objects(&p, grid)?;
    Ok((p, grid))
}

fn with_objects(p: &d2r_map::placement::MapPlan, mut grid: CollisionGrid) -> Result<CollisionGrid, Box<dyn std::error::Error>> {
    let files = d2r_assets::gamefiles::require();
    let read = |rel: &str| -> Result<Vec<u8>, String> { files.read(rel).map(|b| b.to_vec()).map_err(|e| format!("{rel}: {}", e.0)) };
    let presets: Vec<_> = p.preset_units.iter().filter(|u| u.unit_type == 2).filter_map(|u| u.objects_record.map(|r| (r, u.subtile))).collect();
    let o = d2r_map::generation::world::ORIGIN_TILE;
    let wild = p.wild.units.iter().filter(|u| u.unit_type == 2).map(|u| (u.id, [(u.room[0] as i64 - o[0]) * 5 + u.subtile[0] as i64, (u.room[1] as i64 - o[1]) * 5 + u.subtile[1] as i64]));
    let (pr, _) = objcol::stamp_plan_objects(&mut grid, &read("data/global/excel/objects.txt")?, &read("data/global/excel/objpreset.txt")?, p.act as u32, presets.iter().copied(), wild)?;
    let origin = p.origin_tiles.map(|v| v * 5);
    println!("plan origin {origin:?}, grid {}x{}, {} preset objects blocking", grid.width, grid.height, pr.blocked);
    Ok(grid)
}

#[test]
fn arcane_b29_route_reaches_the_tome() -> Result<(), Box<dyn std::error::Error>> {
    if !client_route::on() || !client_route::diagonal_pattern_on() {
        eprintln!("skipped: D2R_CLIENT_ROUTE=0 or D2R_ROUTE_DIAGONAL_PATTERN=0");
        return Ok(());
    }
    let (p, grid) = arcane_grid()?;
    let origin = [p.origin_tiles[0] as i32 * 5, p.origin_tiles[1] as i32 * 5];
    let plan = |a: [i32; 2]| [a[0] - origin[0], a[1] - origin[1]];
    let act = |c: Cell| [c[0] + origin[0], c[1] + origin[1]];
    // The Summoner's tome (objects.txt 357) as the b29 script aimed it.
    let tome = plan([25866, 5431]);
    let lo = [0, 0];
    let hi = [grid.width as i32 - 1, grid.height as i32 - 1];
    // (start, walks to the tome): the centre (the waypoint arrival) and the landing of the hovered pad's press (the
    // pad of record 192 at (25475, 5512)) walk to it; the hovered pad's own walkway (record 192 at (25421, 5517); the
    // b29 stall cells after the teleport hops back) ends at that pad over void, a walkway only the pad reaches.
    let starts = [([25448, 5448], true), ([25473, 5512], true), ([25427, 5517], false), ([25453, 5523], false), ([25441, 5526], false)];
    let mut lines = Vec::new();
    for (start, walks) in starts {
        let from = plan(start);
        let old = component(&grid, from, lo, hi);
        let mut here = from;
        let mut walked = vec![act(here)];
        for _ in 0..80 {
            if cheb(here, tome) <= 4 {
                break;
            }
            let Some((leg, _)) = client_route(&grid, here, tome).leg else { break };
            let next = server_walk(&grid, here, leg);
            if next == here {
                break;
            }
            here = next;
            walked.push(act(here));
        }
        let line = format!(
            "from {start:?}: two-free-sides component {} cells (tome inside {}); route walk {} legs, ends {:?} ({} from the tome)",
            old.len(), old.contains(&tome), walked.len() - 1, act(here), cheb(here, tome)
        );
        println!("{line}");
        lines.push((start, walks, old.contains(&tome), cheb(here, tome) <= 4, line));
    }
    for (start, walks, old_in, arrived, line) in &lines {
        assert!(!old_in, "{start:?}: the two-free-sides rule reaches the tome (the b29 stall is not reproduced): {line}");
        assert_eq!(arrived, walks, "{start:?}: the route walk to the tome: {line}");
    }
    Ok(())
}

/// A wall-only floor stops walking without stopping a flying-mask line.
/// Check the short corner on the central platform and a longer ray through
/// the same tile. Neither endpoint may take the unknown-unit shortcut.
#[test]
#[ignore = "requires installed game files"]
fn installed_arcane_filled_void_has_no_missile_barrier() -> Result<(), Box<dyn std::error::Error>> {
    use d2r_game::click_path::WalkPlanner;
    use d2r_game::free_line::known;
    use d2r_map::generation::collision::{self, parse_dt1_collision};

    assert!(collision::blank_fill_on() && collision::unwalkable_wall_on());
    let files = d2r_assets::gamefiles::require();
    let data = files.read(collision::BLANK_DT1).map_err(|e| e.0)?;
    let dt1 = parse_dt1_collision(&data)?;
    let blank = |seq| {
        let mut tiles = dt1.iter().filter(|t| (t.kind, t.style, t.sequence) == (0, 30, seq));
        let flags = tiles.next().expect("blank floor").flags;
        assert!(tiles.next().is_none());
        assert!(flags.iter().all(|&b| b == flags[0]));
        u16::from(flags[0])
    };
    let (ordinary, arcane) = (blank(0), blank(1));
    assert_eq!(ordinary, path::mask::WALL | path::mask::MISSILE_BARRIER);
    assert_eq!(arcane, path::mask::WALL);

    let (p, grid) = arcane_grid()?;
    let mut rooms = p.pieces.iter().filter(|r| (r.def, r.file) == (524, 4));
    let [x, y] = rooms.next().expect("central platform").tile_origin().map(|n| n * 5);
    assert!(rooms.next().is_none());
    let local = |[u, v]: Cell| [x + u, y + v];
    let origin = p.origin_tiles.map(|v| i64::from(v) * 5);
    let at = |q| -> [u16; 2] { std::array::from_fn(|i| u16::try_from(origin[i] + i64::from(local(q)[i])).unwrap()) };
    let waypoint = [25448 - origin[0] as i32, 5448 - origin[1] as i32];
    let reached = component(&grid, waypoint, local([0, 0]), local([59, 59]));
    for point in [[28, 17], [32, 21], [28, 14], [35, 21], [28, 21]] {
        assert!(reached.contains(&local(point)), "unreachable {:?}", at(point));
    }

    let hit = |planner: &WalkPlanner, a, b| planner.units_line_hit(at(a), 2, at(b), 2, None);
    let mut planner = WalkPlanner { grid: Arc::new(grid), origin };
    let short = hit(&planner, [28, 17], [32, 21]);
    let long = hit(&planner, [28, 14], [35, 21]);
    assert_eq!(hit(&planner, [28, 21], [32, 21]), None);
    let cells = (15..20).flat_map(|v| (30..35).map(move |u| local([u, v])));
    let mut original = Vec::new();
    for q in cells {
        assert!(!free(&*planner.grid, q));
        let index = q[1] as usize * planner.grid.width as usize + q[0] as usize;
        original.push((index, known(&planner.grid, q), planner.grid.flags[index]));
    }
    use d2r_game::missile_collision::{BlockCause, UnknownPolicy, mask_with_size, move_test_mask};
    let middle = local([30, 19]).map(i64::from);
    let collision = |kind| mask_with_size(&planner.grid, middle, 1, move_test_mask(kind), UnknownPolicy::Block);
    assert_eq!(collision(3), (0, None));
    assert_eq!(collision(8), (path::mask::WALL, Some(BlockCause::Flags)));
    for (resident, flags, blocked) in [(0, arcane, true), (1, ordinary, true), (1, arcane, false)] {
        let grid = Arc::make_mut(&mut planner.grid);
        for &(i, _, _) in &original {
            grid.flags[i] = flags;
            grid.known[i] = resident;
        }
        assert!(!free(&*grid, local([30, 19])));
        assert_eq!(hit(&planner, [28, 17], [32, 21]), blocked.then(|| at([30, 19]).map(i64::from)));
        assert_eq!(hit(&planner, [28, 14], [35, 21]), blocked.then(|| at([30, 16]).map(i64::from)));
    }
    assert_eq!((short, long), (None, None), "actual filled void blocked the flying-mask test");
    assert!(original.iter().all(|&(_, present, flags)| present && flags == arcane));
    Ok(())
}

/// Ordinary blanks and Arcane blanks both stop walking. Only a confirmed
/// Arcane void can supply coverage for a line crossing otherwise empty space.
#[test]
#[ignore = "requires installed game files"]
fn installed_arcane_void_coverage_preserves_walking() -> Result<(), Box<dyn std::error::Error>> {
    use d2r_map::generation::{
        collision::{self, CollisionReader, CollisionTables},
        floors::{FloorReader, piece_floors},
        special_tiles::{BorderPolicy, PickReader, PickTables, annotate_layout},
        window_producer::PieceProvider,
        world::ORIGIN_TILE,
    };
    assert!(collision::blank_fill_on() && collision::unwalkable_wall_on() && collision::agreed_cells_on());
    let root = root();
    let mut generator = SeedGenerator::open(&root)?;
    for seed in [3101, 3105, 518106277, 0x28ee_54ff, 0x5210_aa70] {
        for difficulty in 0..3 {
            let inputs = ProducerInputs::from_window_sources(&root, WorldConfig::default(), Arc::new(NoTerrain))?;
            let opts = PlanOptions { variation: variation_factory(inputs.source.clone()) };
            let joined = generator.joined_plan(UserSeed::CommandLine(seed), difficulty, &[74], &opts)?;
            let engine = WindowEngine::new(inputs.with_plan(joined.plan)?, EngineConfig::default());
            let actual = engine.piece_gate(0)?;
            let inputs = engine.inputs();
            let PieceProvider::Plan(plan) = &inputs.pieces else { unreachable!() };
            let mut src = (inputs.source)()?;
            let picks = PickTables::load(&mut *src)?;
            let mut layout = plan.layout.clone();
            let report = annotate_layout(&mut layout, &picks, &inputs.assembly.presets, &mut PickReader::default(), &mut *src, BorderPolicy::default())?;
            assert!(report.skipped.is_empty());
            let floors = piece_floors(&layout, 0, ORIGIN_TILE, &inputs.floors, &mut FloorReader::new(&mut *src))?;
            let tables = CollisionTables::load(&mut *src)?;
            let mut reader = CollisionReader::new(&mut *src);
            let mut current = collision::piece_collision(&layout, 0, &floors, &tables, &mut reader)?;
            collision::open_agreed_cells(&mut current, 0, &layout)?;
            assert!(current.gate.as_ref() == Some(&actual));

            // Keep the room libraries, layout, floor picks and object stamps fixed.
            // A neutral placement owner requests the ordinary blank floor.
            for tile in layout["tiles"].as_array_mut().unwrap() {
                let (owner, ty) = picks.resolve_preset_level(tile, tile["def"].as_i64().unwrap(), 74, 0);
                assert_eq!(owner, 74);
                tile["levelType"] = ty.into();
                tile["levelId"] = 0.into();
            }
            let mut control = collision::piece_collision(&layout, 0, &floors, &tables, &mut reader)?;
            collision::open_agreed_cells(&mut control, 0, &layout)?;
            assert!(current.records == control.records && current.wall3_partners == control.wall3_partners);
            assert_eq!(current.gaps, control.gaps);
            assert_eq!(current.blank_fills.len(), control.blank_fills.len());
            let mut footprint = HashSet::new();
            for (a, b) in current.blank_fills.iter().zip(&control.blank_fills) {
                assert_eq!(a.tile, b.tile);
                assert_eq!((a.packed ^ b.packed, a.sequence, b.sequence), (1 << 8, 1, 0));
                assert_eq!((a.flags, b.flags), (Some([1; 25]), Some([5; 25])));
                footprint.insert(a.tile);
            }

            let grid = with_objects(&plan.plan, CollisionGrid::from_bmcol(&actual.to_bmcol())?)?;
            let old = with_objects(&plan.plan, CollisionGrid::from_bmcol(&control.gate.unwrap().to_bmcol())?)?;
            assert_eq!((grid.width, grid.height), (old.width, old.height));
            let (mut gained, mut changed, mut retained, mut unresolved) = (0, 0, 0, 0);
            let width = grid.width as usize;
            for (i, (&a, &b)) in grid.flags.iter().zip(&old.flags).enumerate() {
                let (now, before) = (grid.known[i], old.known[i]);
                assert_eq!(now != 0 && a & path::mask::PLAYER_PATH == 0, before != 0 && b & path::mask::PLAYER_PATH == 0, "walk at {i}");
                if now != before || a != b {
                    assert!(footprint.contains(&[((i % width) / 5) as i64, ((i / width) / 5) as i64]));
                    assert_ne!(a & path::mask::WALL, 0);
                    assert_eq!(a | path::mask::MISSILE_BARRIER, b);
                }
                if now != before {
                    assert_eq!((now, before), (1, 0));
                    gained += 1;
                }
                if a != b {
                    changed += 1;
                    unresolved += usize::from(now == 0);
                } else if now != 0 && a & path::mask::MISSILE_BARRIER != 0 {
                    retained += 1;
                }
            }
            println!("seed={seed} difficulty={difficulty} gained={gained} changed={changed} retained={retained} unresolved={unresolved}");
            assert!(changed > 0 && gained > 0 && retained > 0);
        }
    }
    Ok(())
}

/// Walk the southern Summit entrance with the generated collision and
/// object footprints. The neighboring rock extends farther on Arreat.
#[test]
#[ignore = "requires installed game files"]
fn installed_summit_southern_entrance_walk() -> Result<(), Box<dyn std::error::Error>> {
    assert!(client_route::on() && client_route::diagonal_pattern_on());
    let root = root();
    for (level, origin) in [(120, [10000, 12540]), (137, [25000, 10000])] {
        let inputs = ProducerInputs::from_window_sources(&root, WorldConfig::default(), Arc::new(NoTerrain))?;
        let opts = PlanOptions { variation: variation_factory(inputs.source.clone()) };
        let mut generator = SeedGenerator::open(&root)?;
        let plan = generator.joined_plan(UserSeed::CommandLine(3101), 0, &[level], &opts)?.plan;
        assert_eq!(plan.origin_tiles.map(|n| n as i32 * 5), origin);
        let engine = WindowEngine::new(inputs.with_plan(plan.clone())?, EngineConfig::default());
        let gate = engine.piece_gate(0)?;
        let grid = with_objects(&plan, CollisionGrid::from_bmcol(&gate.to_bmcol())?)?;
        let mut at = [61, 128];
        assert!(free(&grid, at));
        for goal in [
            [60, 128], [59, 128], [58, 128], [58, 129], [58, 130], [59, 130], [59, 129],
            [60, 129], [60, 128], [60, 127], [60, 126], [60, 125], [59, 125], [59, 124],
            [58, 124], [59, 124], [59, 125], [59, 126], [59, 127], [58, 127], [58, 128],
            [59, 128], [60, 128], [61, 128],
        ] {
            assert!(free(&grid, goal), "level {level} blocked at {goal:?}");
            let route = client_route(&grid, at, goal);
            for leg in client_route::route_legs(&grid, &route) {
                at = server_walk(&grid, at, leg);
            }
            assert_eq!(at, goal, "level {level}");
        }
        assert!(!free(&grid, [65, 128]));
        for q in [[57, 128], [58, 125]] {
            assert_eq!(free(&grid, q), level == 137, "level {level} at {q:?}");
        }
    }
    Ok(())
}
