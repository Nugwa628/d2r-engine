//! Check the two possible wall orientations of the camp wagon separately
//! from what the generated automap currently visits at that position.
use super::*;
use crate::generation::{
    ds1::Layer,
    seed_pairing::UserSeed,
    seed_world::{PlanOptions, SeedGenerator},
    special_tiles::{PickReader, PickTables},
};

#[test]
fn partner_requires_init_and_single_unclaimed_face() {
    let mut tb = tables();
    let rule = Rule {
        level_type: 1,
        kind: 4,
        style: 2,
        first: 7,
        last: 7,
        cels: vec![93],
    };
    tb.rules.push(rule.clone());
    let value = (2 << 20) | (7 << 8) | 1;
    let layer = |index, raw| Layer {
        kind: LayerKind::Wall,
        index,
        values: vec![raw],
    };
    let mut d = Ds1 {
        version: 18,
        width: 1,
        height: 1,
        tag: 0,
        layers: vec![layer(0, value), layer(1, 3)],
        objects: vec![],
        trailing_offset: 0,
    };
    assert_eq!(fixed_partner(&tb, 1, true, &d, 0, value), Some((93, 2, 7)));
    assert_eq!(fixed_partner(&tb, 1, false, &d, 0, value), None);
    for raw in [value | (1 << 31), value | 4, value & !1] {
        assert_eq!(fixed_partner(&tb, 1, true, &d, 0, raw), None);
    }
    d.layers.extend([layer(2, value), layer(3, 4)]);
    assert_eq!(fixed_partner(&tb, 1, true, &d, 0, value), None);
    d.layers.truncate(2);
    tb.rules.push(Rule { kind: 3, ..rule });
    assert_eq!(fixed_partner(&tb, 1, true, &d, 0, value), None);
    tb.rules.pop();
    tb.rules.last_mut().unwrap().cels.push(94);
    assert_eq!(fixed_partner(&tb, 1, true, &d, 0, value), None);
}

#[test]
#[ignore = "requires installed game files"]
fn installed_wagon_art_and_room_tiles() {
    let files = d2r_assets::gamefiles::require();
    let sheet = files
        .read("data/hd/global/ui/automap/default04/tiles.sprite")
        .unwrap();
    for frame in 7..=9 {
        let (h, pixels) = d2r_assets::sprite::frame_rgba(&sheet, frame).unwrap();
        let visible = pixels.chunks_exact(4).filter(|p| p[3] != 0).count();
        eprintln!(
            "wagon cel {} {}x{} nontransparent pixels {visible}",
            400 + frame, h.frame_width, h.height
        );
        assert_eq!([h.frame_width, h.height], [64, 128]);
        assert_ne!(visible, 0, "empty wagon frame {frame}");
    }

    // Check the room mask rather than inferring available orientations
    // from the DS1's own library list or the collision flags.
    let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
    let tables = PickTables::load(&mut src).unwrap();
    let mut reader = PickReader::default();
    let mut found = [false; 2];
    for path in tables.room_dt1_list(1, 1).unwrap() {
        let tiles = reader.dt1(&mut src, &path).unwrap();
        for tile in tiles.iter() {
            if matches!(tile.kind, 3 | 4) && (tile.style, tile.sequence) == (0, 3) {
                found[(tile.kind - 3) as usize] = true;
                eprintln!("wagon orientation {} {path} index {}", tile.kind, tile.index);
            }
        }
    }
    assert_eq!(found, [true; 2]);
}

#[test]
#[ignore = "requires installed game files"]
fn installed_wagon_visitation_in_all_camp_layouts() {
    let files = d2r_assets::gamefiles::require();
    let mut generator = SeedGenerator::open(files.mirror()).unwrap();
    let mut read = |p: &str| files.read(p).map_err(|e| e.to_string());
    let tables = AutomapTables::load(&mut read).unwrap();
    assert_eq!(tables.candidates(1, 3, 0, 3), None);
    assert_eq!(tables.candidates(1, 4, 0, 3), Some(&[407][..]));
    let mut without = AutomapTables::load(&mut read).unwrap();
    without.rules.retain(|r| !(r.level_type == 1 && r.kind == 4 && r.cels == [407]));

    let mut seen = [false; 4];
    for seed in std::iter::once(431_143_601).chain(1..=64) {
        let file = generator.act1(UserSeed::CommandLine(seed), 0).unwrap().0.town_idx as usize;
        if seen[file] {
            continue;
        }
        let joined = generator
            .joined_plan(UserSeed::CommandLine(seed), 0, &[1, 2], &PlanOptions::default())
            .unwrap();
        let camp = joined.plan.pieces.iter().find(|p| p.def == 1).unwrap();
        assert_eq!(camp.file as usize, file);
        let path = tables.presets[&1].0[file].as_deref().unwrap();
        let ds1 = Ds1::parse(&read(path).unwrap()).unwrap();
        let [x, y] = [[17, 18], [21, 24], [17, 35], [3, 29]][file];
        let index = (y * ds1.width + x) as usize;
        let walls: Vec<_> = ds1
            .layers
            .iter()
            .filter(|l| l.kind == LayerKind::Wall && l.index % 2 == 0 && l.values[index] != 0)
            .map(|l| {
                let types = ds1.layer(LayerKind::Wall, l.index + 1).unwrap();
                (types.values[index], l.values[index])
            })
            .collect();
        assert_eq!(walls, [(3, 0x381)], "{path}");

        let levels: Vec<_> = joined
            .levels
            .iter()
            .map(|l| {
                let [x, z] = l.offset_tiles;
                let [w, h] = l.size_tiles;
                (l.name.clone(), [x, z, w, h].map(i64::from))
            })
            .collect();
        let map = AutomapGrid::build(&tables, &joined.plan, &levels, &mut read).unwrap();
        let reveal = Reveal::with_rule(&map, RevealRule::Screen);
        let [ox, oy] = camp.tile_origin();
        let mut counts = [0; 3];
        for &id in reveal.cell_order() {
            let cel = reveal.chosen(id);
            if (407..=409).contains(&cel) {
                let cell = &map.cells[id as usize];
                let offset = i32::from(cel - 407);
                assert_eq!(cell.kind, KIND_WALL);
                assert_eq!(cell.tile, [(ox + x + offset) as f32, (oy + y - offset) as f32]);
                counts[offset as usize] += 1;
            }
        }
        eprintln!("wagon seed {seed} {path} local [{x},{y}] init visits 407..409 {counts:?}");
        assert_eq!(counts, [1, 1, 1]);
        assert_eq!(map.fixed_wall_cells.len(), 1);
        assert_eq!(reveal.chosen(map.fixed_wall_cells[0]), 407);
        assert!(map.cels.contains(&407));

        // Same input with the partner rule withheld. The added picture
        // must leave every earlier tile and all subsequent rolls intact.
        let base = AutomapGrid::build(&without, &joined.plan, &levels, &mut read).unwrap();
        assert!(base.fixed_wall_cells.is_empty());
        for rule in [RevealRule::Screen, RevealRule::Room] {
            let mut r = Reveal::with_rule(&map, rule);
            let mut old = Reveal::with_rule(&base, rule);
            let at = [(ox + x) as f32 * HD_PER_TILE, (oy + y) as f32 * HD_PER_TILE];
            for _ in 0..2 {
                assert_eq!(r.update(&map, at), old.update(&base, at));
                assert_eq!(r.rng, old.rng);
                assert_eq!(r.order(), old.order());
                assert!(r.visible_cells(&map).filter(|&(_, c)| c != 407).eq(old.visible_cells(&base)));
            }
            for all in [false, true] {
                let drawn = r.drawn_cells_with_full_reveal(&map, None, all);
                let previous = old.drawn_cells_with_full_reveal(&base, None, all);
                assert_eq!(drawn.len(), previous.len() + 1);
                assert!(drawn.iter().filter(|&&(_, c)| c != 407).eq(previous.iter()));
                for cel in 407..=409 {
                    assert_eq!(drawn.iter().filter(|&&(_, c)| c == cel).count(), 1);
                }
            }
            assert_eq!(r.rng, old.rng);
        }
        seen[file] = true;
        if seen == [true; 4] {
            break;
        }
    }
    assert_eq!(seen, [true; 4]);
}
