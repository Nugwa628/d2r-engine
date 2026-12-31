//! Room picks and preset collision search the same masked libraries.
//! Only a verified fallback annotation may resolve a missing record.
use super::*;
use crate::generation::{
    collision::{self, CollisionReader, CollisionTables, PieceCollision, PieceGate, Status},
    floor_writer_room::{self as writer, PresetTilePickCtx},
    floors::PieceFloors,
};

fn source() -> impl AssetSource {
    let files = d2r_assets::gamefiles::require();
    d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap()
}

fn room(
    src: &mut dyn AssetSource,
    tables: &PickTables,
    def: i64,
    file: i64,
    level: i64,
) -> PresetTilePickCtx {
    let path = writer::preset_ds1_path(tables, def, file).unwrap();
    PresetTilePickCtx::load(
        tables,
        &mut PickReader::default(),
        src,
        tables.level_types[&level],
        level,
        def,
        &path,
    )
    .unwrap()
}

// Inspect the head directly. Asking the weighted picker for an ordinary
// (10,0,0) would select by rarity and could itself consume the room seed.
fn fallback(ctx: &PresetTilePickCtx) -> (&str, &Dt1Tile) {
    let index = Dt1Index::build(&ctx.list);
    let (file, tile) = index.by_key[&(10, 0, 0)].0[0];
    let (path, tiles) = &ctx.list[file];
    (path, &tiles[tile])
}

fn collision(src: &mut dyn AssetSource, def: i64, file: i64, level: i64) -> (Value, PieceCollision) {
    let layout = json!({
        "gridWidth": 3, "gridHeight": 4, "levelId": level,
        "tiles": [{"def": def, "fileIndex": file, "x": 0, "y": 0}],
    });
    let tables = CollisionTables::load(src).unwrap();
    let piece = collision::piece_collision(
        &layout,
        0,
        &PieceFloors::default(),
        &tables,
        &mut CollisionReader::new(src),
    )
    .unwrap();
    (layout, piece)
}

fn coverage(gate: &PieceGate, [x, y]: [usize; 2]) -> (usize, usize) {
    let mut known = 0;
    let mut blocked = 0;
    for z in 0..5 {
        let start = (5 * y + z) * gate.width as usize + 5 * x;
        for i in start..start + 5 {
            known += usize::from(gate.known[i] != 0);
            blocked += usize::from(gate.flags[i] & 9 != 0);
        }
    }
    (known, blocked)
}

#[test]
#[ignore = "requires installed game files"]
fn installed_fallback_head_depends_on_room_libraries() {
    let mut src = source();
    let tables = PickTables::load(&mut src).unwrap();
    // The Tower and Cathedral both precede the fixed Warp library. Even
    // when the material is zero, the sub-tile flags need not be zero.
    for (def, level, path, index, rarity, material, barriers) in [
        (164, 20, "act1/outdoors/towerb.dt1", 22, 0, 1, 5),
        (257, 33, "act1/cathedrl/stained.dt1", 15, 1, 0, 5),
        (1089, 120, FIXED_FILES[2], 80, 0, 0, 0),
    ] {
        let ctx = room(&mut src, &tables, def, 0, level);
        let (file, t) = fallback(&ctx);
        assert_eq!(file, tiles_path(path));
        assert_eq!(
            (t.index, t.rarity, t.material_flags),
            (index, rarity, material)
        );
        assert_eq!(t.flags.iter().filter(|&&b| b == 7).count(), barriers);
        assert!(t.flags.iter().all(|&b| b == 0 || b == 7));
    }
}

#[test]
#[ignore = "requires installed game files"]
fn installed_barricade_farm_missing_floor_needs_a_collision_pick() {
    let mut src = source();
    let tables = PickTables::load(&mut src).unwrap();
    let rows = src.read("data/global/excel/lvlprest.txt").unwrap();
    let presets = PresetFiles::from_lvlprest_txt(&String::from_utf8_lossy(rows.bytes())).unwrap();
    let temp = tiles_path("expansion/siege/temptile.dt1");
    for file in [0, 2] {
        let mut ctx = room(&mut src, &tables, 939, file, 112);
        assert!(!ctx.list.iter().any(|(path, _)| path == &temp));
        let (path, t) = fallback(&ctx);
        assert_eq!(path, tiles_path(FIXED_FILES[2]));
        assert_eq!((t.index, t.material_flags, t.flags), (80, 0, [0; 25]));
        // Check the installed material rules separately from tile headers.
        // Neither the missing overlay nor its underlying floor paints a mask.
        let mut read =
            |p: &str| serde_json::from_slice::<Value>(src.read(p).unwrap().bytes()).unwrap();
        let hd = read(&presets.hd_preset(939, file).unwrap());
        assert!(hd["specialTiles"].as_object().unwrap().is_empty());
        let biome = read(hd["biomeFilename"].as_str().unwrap());
        let masks = read(biome["tileMaskFilename"].as_str().unwrap());
        let base = tiles_path("expansion/siege/building.dt1");
        for (lib, rules) in masks["path_masks"].as_object().unwrap() {
            let normalized = lib.replace('\\', "/").to_ascii_lowercase();
            if normalized == temp || normalized == path || normalized == base {
                assert!(rules.as_array().unwrap().is_empty(), "{lib}");
            }
        }
        let build = |c: &PresetTilePickCtx| {
            writer::preset_room_writer_with_ctx(
                c,
                112,
                [0, 0, 8, 8],
                3101,
                BorderPolicy::NoNeighbourBuilt,
            )
            .unwrap()
        };
        ctx.dt1_idx = Some(Arc::new(Dt1Index::build(&ctx.list)));
        let indexed = build(&ctx);
        assert!(
            indexed
                .entries
                .iter()
                .any(|e| e.tile == [1, 1] && e.dt1.as_ref() == Some(&base))
        );
        ctx.dt1_idx = None;
        assert_eq!(indexed, build(&ctx));
        let missing: Vec<_> = indexed
            .entries
            .iter()
            .filter(|e| e.dt1.is_none())
            .map(|e| e.tile)
            .collect();
        assert_eq!(
            missing,
            [[1, 1], [2, 1], [3, 1], [4, 1], [1, 2], [1, 3], [1, 4]]
        );
        // Remove just the hidden second floor in a private DS1 copy. These
        // entries still occupy writer positions but take no tile draws.
        let layer = Arc::make_mut(&mut ctx.ds1)
            .layers
            .iter_mut()
            .find(|l| l.kind == LayerKind::Floor && l.index == 1)
            .unwrap();
        assert_eq!(layer.values[10], 0x8300_27c2);
        layer.values.fill(0);
        let control = build(&ctx);
        assert_eq!(
            (indexed.draws, indexed.seed, indexed.high),
            (control.draws, control.seed, control.high)
        );
        assert_eq!(indexed.entries.len(), control.entries.len() + missing.len());

        let (_, piece) = collision(&mut src, 939, file, 112);
        for tile in missing {
            let record = piece
                .records
                .iter()
                .find(|r| r.tile == tile && r.kind == 0 && r.style == 48)
                .unwrap();
            assert_eq!(record.status, Status::Unresolved);
            assert!(record.candidates.is_empty() && record.flags.is_none());
        }
        assert_eq!(coverage(piece.gate.as_ref().unwrap(), [1, 1]), (0, 0));
    }
}

#[test]
#[ignore = "requires installed game files"]
fn installed_summit_hidden_walls_preserve_supporting_collision() {
    let mut src = source();
    let tables = PickTables::load(&mut src).unwrap();
    // Same room type and masked libraries. The first is a hidden warp
    // marker. The second is a hidden orientation-zero wall, not a warp.
    for (def, level, x, y, orientation, raw) in [
        (1089, 120, 11, 25, 10, 0x8000_1781),
        (1091, 137, 9, 5, 0, 0x8010_1681),
    ] {
        let ctx = room(&mut src, &tables, def, 0, level);
        let cell = y * ctx.ds1.width as usize + x;
        assert_eq!(ctx.ds1.layers[2].values[cell], raw);
        assert_eq!(ctx.ds1.layers[3].values[cell], orientation as u32);
        let index = Dt1Index::build(&ctx.list);
        let mut rng = Rng::init(3101);
        let before = rng.clone();
        let (picked, refs) = pick_tile_indexed_raw(&ctx.list, &index, orientation, raw, &mut rng);
        assert!(picked.is_none() && refs.is_empty());
        let quiet = tables.warp_quiet(level).unwrap()[(raw >> 20 & 63) as usize];
        assert!(
            room_cell_build_indexed_nocands(
                &ctx.list,
                &index,
                orientation,
                raw,
                level,
                true,
                BorderPolicy::NoNeighbourBuilt,
                quiet,
                &mut rng
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(rng, before);
        let (layout, mut piece) = collision(&mut src, def, 0, level);
        let record = piece
            .records
            .iter_mut()
            .find(|r| r.tile == [x as i64, y as i64] && r.packed == raw);
        if orientation == 10 {
            assert_eq!(tables.unlit_warp(level, 0), Some(79));
            assert!(record.is_none());
            assert_eq!(coverage(piece.gate.as_ref().unwrap(), [x, y]), (25, 12));
            continue;
        }
        let record = record.unwrap();
        assert!(record.candidates.is_empty());
        assert_eq!(record.status, Status::Unresolved);
        assert_eq!(coverage(piece.gate.as_ref().unwrap(), [x, y]), (0, 10));
        // This raw layout carries no room annotation. A generated room
        // may supply the fallback without changing the supporting wall.
        let (path, t) = fallback(&ctx);
        assert_eq!(path, tiles_path(FIXED_FILES[2]));
        record.status = Status::Invariant;
        record.flags = Some(t.flags);
        let alternate = collision::piece_gate(&piece, 0, &layout, true).unwrap();
        assert_eq!(coverage(&alternate, [x, y]), (25, 10));
    }
}

#[test]
fn farm_floor_fallback_requires_the_verified_missing_key_and_zero_head() {
    let path = "data/global/tiles/expansion/siege/farm1.ds1";
    assert!(farm_source(112, 939, path));
    assert!(!farm_source(111, 939, path));
    assert!(!farm_source(112, 938, path));
    assert!(!farm_source(112, 939, "data/global/tiles/expansion/siege/farm2.ds1"));
    let tile = |kind, style, sequence| Dt1Tile {
        index: 0,
        kind,
        style,
        sequence,
        rarity: 1,
        material_flags: 0,
        flags: [0; 25],
    };
    let mut list = vec![
        (
            tiles_path("expansion/siege/building.dt1"),
            Arc::new(vec![tile(0, 7, 0)]),
        ),
        (tiles_path(FIXED_FILES[2]), Arc::new(vec![tile(10, 0, 0)])),
    ];
    let (base, raw) = (0x1070_00c2, 0x8300_27c2);
    assert!(farm_floor_fallback(&list, &Dt1Index::build(&list), base, raw).is_some());
    for bad in [raw & 0x7fff_ffff, raw | 0x4, raw | 0x2_0000, raw ^ 3, 0x8300_23c2] {
        assert!(farm_floor_fallback(&list, &Dt1Index::build(&list), base, bad).is_none());
    }
    assert!(farm_floor_fallback(&list, &Dt1Index::build(&list), base | 0x2_0000, raw).is_none());
    Arc::make_mut(&mut list[1].1).push(Dt1Tile {
        flags: [1; 25],
        ..tile(10, 0, 0)
    });
    assert!(
        farm_floor_fallback(&list, &Dt1Index::build(&list), base, raw).is_none(),
        "last record is the first candidate"
    );
    Arc::make_mut(&mut list[1].1).pop();
    Arc::make_mut(&mut list[0].1).push(tile(0, 48, 39));
    assert!(farm_floor_fallback(&list, &Dt1Index::build(&list), base, raw).is_none(), "an exact key wins");
}

#[test]
#[ignore = "requires installed game files"]
fn installed_farm_floor_fallback_matches_legacy_walk_and_retains_the_wall() {
    use crate::generation::{
        floors::{FloorReader, FloorTables, piece_floors},
        seed_pairing::UserSeed,
        seed_world::{PlanOptions, SeedGenerator},
        world::ORIGIN_TILE,
    };
    let mut src = source();
    let tables = PickTables::load(&mut src).unwrap();
    let cols = CollisionTables::load(&mut src).unwrap();
    let floors = FloorTables::load(&mut src).unwrap();
    let rows = src.read("data/global/excel/lvlprest.txt").unwrap();
    let presets = PresetFiles::from_lvlprest_txt(&String::from_utf8_lossy(rows.bytes())).unwrap();
    let mut generator = SeedGenerator::open(d2r_assets::gamefiles::require().mirror()).unwrap();
    let mut reader = PickReader::default();
    assert!(enabled() && variant_picks_on() && collision::unwalkable_wall_on());
    for (seed, file, draws) in [(3101, 2, 5388), (3104, 0, 5541), (3102, 1, 5705)] {
        let plan = generator
            .level_plan(UserSeed::CommandLine(seed), 0, 112, &PlanOptions::default())
            .unwrap()
            .plan;
        let sites: Vec<_> = plan.pieces.iter().filter(|p| p.def == 939).collect();
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].file, file);
        let mut layout = serde_json::to_value(plan.to_layout(generator.tables()).unwrap()).unwrap();
        let stats = annotate_layout(
            &mut layout,
            &tables,
            &presets,
            &mut reader,
            &mut src,
            BorderPolicy::default(),
        )
        .unwrap();
        assert_eq!(stats.draws, draws, "seed {seed}");
        assert!(stats.skipped.is_empty());
        // Remove only the new collision picks. Every random choice, special
        // preset and underlying floor must still be identical.
        let mut control = layout.clone();
        let mut hits = 0;
        for t in control["tiles"].as_array_mut().unwrap() {
            if let Some(picks) = t.get_mut("variantTilePicks1150").and_then(Value::as_array_mut) {
                let n = picks.len();
                picks.retain(|p| p["via"] != FARM_FALLBACK);
                hits += n - picks.len();
            }
        }
        assert_eq!(hits, if file == 1 { 0 } else { 4 });
        let floor = piece_floors(&layout, 0, ORIGIN_TILE, &floors, &mut FloorReader::new(&mut src)).unwrap();
        let mut gate = |l: &Value| {
            let mut p = collision::piece_collision(l, 0, &floor, &cols, &mut CollisionReader::new(&mut src)).unwrap();
            collision::open_agreed_cells(&mut p, 0, l).unwrap();
            (p.gate.unwrap(), p.gaps)
        };
        let (old, gaps) = gate(&control);
        let (new, actual_gaps) = gate(&layout);
        assert_eq!(gaps, actual_gaps);
        assert!(new.flags == old.flags);
        if file == 1 {
            assert!(old == new);
            continue;
        }
        let mut stale = layout.clone();
        for t in stale["tiles"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .filter(|t| t["def"] == 939)
        {
            t["levelId"] = json!(111);
        }
        assert!(gate(&stale).0 == old, "a different owner cannot consume the fallback");
        // Four missing floor records receive a zero-mask pick. Every other
        // record, including the three hidden tiles on the blocked side, stays put.
        let [ox, oy] = sites[0].tile_origin().map(|n| n as usize * 5);
        let mut expected = old.known.clone();
        for y in 5..25 {
            let start = (oy + y) * old.width as usize + ox + 5;
            let row = &mut expected[start..start + 5];
            assert_eq!(row, [0; 5]);
            row.fill(1);
        }
        assert!(new.known == expected);
        let free = |g: &PieceGate, x: usize, y: usize| {
            let w = g.width as usize;
            let i = (oy + y) * w + ox + x;
            [i, i - 1, i + 1, i - w, i + w]
                .into_iter()
                .all(|j| g.known[j] != 0 && g.flags[j] & 9 == 0)
        };
        // The player occupies the center and its four cardinal neighbors.
        for (x, y) in [(8, 7), (8, 24)]
            .into_iter()
            .chain((8..=23).flat_map(|y| [(7, y), (8, y)]))
        {
            assert!(!free(&old, x, y) && free(&new, x, y), "file {file}, player at {x},{y}");
        }
        for y in [8, 12, 23, 24] {
            assert!(free(&old, 3, y) && free(&new, 3, y));
            assert!(!free(&old, 6, y) && free(&new, 6, y));
            assert!(!free(&old, 9, y) && !free(&new, 9, y));
        }
    }
}

#[test]
fn summit_wall_fallback_requires_the_unique_marker_and_absent_key() {
    use crate::generation::ds1::Layer;
    let path = "data/global/tiles/garden/colossalsummit/colossalsummit.ds1";
    assert!(summit_source(137, 1091, path));
    assert!(!summit_source(120, 1091, path));
    assert!(!summit_source(137, 1089, path));
    assert!(!summit_source(137, 1091, "other.ds1"));
    let layer = |kind, index, value| {
        let mut values = vec![0; 21 * 29];
        values[22] = value;
        Layer {
            kind,
            index,
            values,
        }
    };
    let mut d = Ds1 {
        version: 18,
        width: 21,
        height: 29,
        tag: 0,
        layers: vec![
            layer(LayerKind::Wall, 0, 0x0190_0181),
            layer(LayerKind::Wall, 1, 3),
            layer(LayerKind::Wall, 2, SUMMIT_MARKER),
            layer(LayerKind::Wall, 3, 0),
            layer(LayerKind::Floor, 0, 0x0160_07c2),
        ],
        objects: vec![],
        trailing_offset: 0,
    };
    let head = Dt1Tile {
        index: 0,
        kind: 10,
        style: 0,
        sequence: 0,
        rarity: 0,
        material_flags: 0,
        flags: [0; 25],
    };
    let mut list = vec![(tiles_path(FIXED_FILES[2]), Arc::new(vec![head.clone()]))];
    let select = |d: &Ds1, list: &[(String, Arc<Vec<Dt1Tile>>)]| {
        summit_wall_fallback(d, list, &Dt1Index::build(list)).map(|(xy, _)| xy)
    };
    assert_eq!(select(&d, &list), Some([1, 1]));
    for i in 0..5 {
        d.layers[i].values[22] ^= 1;
        assert!(select(&d, &list).is_none());
        d.layers[i].values[22] ^= 1;
    }
    d.layers[2].values[23] = SUMMIT_MARKER;
    assert!(select(&d, &list).is_none());
    d.layers[2].values[23] = 0;
    Arc::make_mut(&mut list[0].1).push(Dt1Tile {
        flags: [1; 25],
        ..head.clone()
    });
    assert!(select(&d, &list).is_none(), "nonzero head");
    Arc::make_mut(&mut list[0].1).pop();
    Arc::make_mut(&mut list[0].1).push(Dt1Tile {
        kind: 0,
        style: 1,
        sequence: 22,
        ..head
    });
    assert!(select(&d, &list).is_none(), "exact key");
}

#[test]
#[ignore = "requires installed game files"]
fn installed_summit_wall_fallback_matches_native_walk_without_opening_a_warp() {
    use crate::generation::{
        floors::{FloorReader, FloorTables, piece_floors},
        seed_pairing::UserSeed,
        seed_world::{PlanOptions, SeedGenerator},
        world::ORIGIN_TILE,
    };
    let mut src = source();
    let tables = PickTables::load(&mut src).unwrap();
    let cols = CollisionTables::load(&mut src).unwrap();
    let floors = FloorTables::load(&mut src).unwrap();
    let rows = src.read("data/global/excel/lvlprest.txt").unwrap();
    let presets = PresetFiles::from_lvlprest_txt(&String::from_utf8_lossy(rows.bytes())).unwrap();
    let mut generator = SeedGenerator::open(d2r_assets::gamefiles::require().mirror()).unwrap();
    let mut reader = PickReader::default();
    assert!(enabled() && variant_picks_on() && collision::unwalkable_wall_on());
    for seed in [3101, 3104] {
        for (level, draws) in [(137, 272), (120, 280)] {
            let plan = generator
                .level_plan(
                    UserSeed::CommandLine(seed),
                    0,
                    level,
                    &PlanOptions::default(),
                )
                .unwrap()
                .plan;
            let mut layout =
                serde_json::to_value(plan.to_layout(generator.tables()).unwrap()).unwrap();
            let stats = annotate_layout(
                &mut layout,
                &tables,
                &presets,
                &mut reader,
                &mut src,
                BorderPolicy::default(),
            )
            .unwrap();
            assert!(stats.skipped.is_empty());
            assert_eq!(stats.draws, draws);
            assert_eq!(
                (stats.picks, stats.collision_only),
                if level == 137 { (1, 1) } else { (0, 0) }
            );
            let floor = piece_floors(
                &layout,
                0,
                ORIGIN_TILE,
                &floors,
                &mut FloorReader::new(&mut src),
            )
            .unwrap();
            let mut gate = |layout: &Value| {
                let mut p = collision::piece_collision(
                    layout,
                    0,
                    &floor,
                    &cols,
                    &mut CollisionReader::new(&mut src),
                )
                .unwrap();
                collision::open_agreed_cells(&mut p, 0, layout).unwrap();
                assert!(p.gaps.is_empty());
                p.gate.unwrap()
            };
            let new = gate(&layout);
            assert_eq!(coverage(&new, [9, 5]), (25, 10));
            let free = |g: &PieceGate, x: usize, y: usize| {
                let w = g.width as usize;
                let i = y * w + x;
                [i, i - 1, i + 1, i - w, i + w]
                    .into_iter()
                    .all(|j| g.known[j] != 0 && g.flags[j] & 9 == 0)
            };
            // Both Summits admit the same player centers in the static chamber.
            // Live object occupancy, including the Arreat gate, is separate.
            for (x, y) in [(49, 27), (46, 27), (46, 30)] {
                assert!(!free(&new, x, y));
            }
            for (x, y) in [(47, 27), (48, 27), (50, 27)]
                .into_iter()
                .chain((28..=29).flat_map(|y| (47..=50).map(move |x| (x, y))))
                .chain((47..=49).map(|x| (x, 30)))
            {
                assert!(free(&new, x, y), "seed {seed}, level {level} at {x},{y}");
            }
            // The southern exit on Arreat Summit shares Snow floor geometry
            // with Colossal Summit. Only Arreat has the backing entrance wall.
            for y in 124..=130 {
                let left = if matches!(y, 125 | 126) { 59 } else { 58 };
                let right = if matches!(y, 124 | 130) { 59 } else { 60 };
                for x in left..=right {
                    assert!(free(&new, x, y), "seed {seed}, level {level} at {x},{y}");
                }
            }
            assert!(free(&new, 61, 128));
            assert!(!free(&new, 65, 128));
            for (x, y) in [(57, 128), (58, 125)] {
                assert_eq!(free(&new, x, y), level == 137);
            }
            if level == 120 {
                assert_eq!(coverage(&new, [11, 25]), (25, 12));
                continue;
            }
            let mut stale = layout.clone();
            let tile = stale["tiles"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|t| t["def"] == 1091)
                .unwrap();
            let pick = &tile["variantTilePicks1150"][0];
            assert_eq!(pick["via"], SUMMIT_FALLBACK);
            assert_eq!(pick["tile"], json!([9, 5]));
            assert_eq!(pick["index"], 80);
            tile["levelId"] = json!(120);
            let old = gate(&stale);
            assert_eq!(coverage(&old, [9, 5]), (0, 10));
            assert_eq!(old.flags, new.flags);
            assert_eq!(
                old.known
                    .iter()
                    .zip(&new.known)
                    .filter(|(a, b)| a != b)
                    .count(),
                25
            );
        }
    }
}
