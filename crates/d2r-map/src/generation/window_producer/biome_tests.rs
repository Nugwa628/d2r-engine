//! Follow the installed map as far as the original terrain dispatch inputs.
//! A tile's physical ring coordinates and its grass material selector are independent.
use super::*;
use crate::generation::{
    game_ring,
    seed_pairing::UserSeed,
    seed_world::{JoinedLevel, PlanOptions, SeedGenerator},
    window_packets::RingOutputs,
};
use crate::grass::biomes::{FrameSlots, WindowBiomes};
use std::collections::{BTreeMap, BTreeSet};

struct StagingOnly;
impl TerrainCompute for StagingOnly {
    fn compute(&self, _: &[u8]) -> Result<RingOutputs> {
        panic!("this test stops before terrain compute")
    }

    fn label(&self) -> String {
        "staging only".into()
    }
}

fn contains(level: &JoinedLevel, tile: [i64; 2]) -> bool {
    (0..2).all(|axis| {
        let start = i64::from(level.offset_tiles[axis]);
        (start..start + i64::from(level.size_tiles[axis])).contains(&tile[axis])
    })
}

// Use the central pair of touching, occupied tiles. Derive the direction from the
// seed rather than assuming a particular orientation or window alignment.
fn crossing(piece: &PieceData, a: &JoinedLevel, b: &JoinedLevel) -> Vec<WindowKey> {
    let mut contacts = Vec::new();
    for &p in piece.biomes.keys().filter(|&&p| contains(a, p)) {
        for d in [[1, 0], [-1, 0], [0, 1], [0, -1]] {
            let q = [p[0] + d[0], p[1] + d[1]];
            if contains(b, q) && piece.biomes.contains_key(&q) {
                contacts.push((p, d));
            }
        }
    }
    assert!(
        !contacts.is_empty(),
        "no room tiles touching at {} / {}",
        a.level,
        b.level
    );
    contacts.sort_unstable();
    let (p, d) = contacts[contacts.len() / 2];
    let mut keys = Vec::new();
    for distance in [-15, 0, 1, 16] {
        let t = [p[0] + distance * d[0], p[1] + distance * d[1]];
        assert!(contains(a, t) || contains(b, t));
        let [x, z] = t.map(|c| c.div_euclid(16) * 16);
        keys.push(WindowKey::new(x, z).unwrap());
    }
    keys.dedup();
    eprintln!(
        "{} -> {} at {p:?} direction {d:?}, windows {keys:?}",
        a.level, b.level
    );
    keys
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn grass_rows(constants: &[u8], slot: u32) -> &[u8] {
    assert!(slot < 4, "grass biome outside CB11: {slot}");
    let start = 928 + 400 + (2920 + slot as usize * 150) * 16;
    &constants[start..start + 150 * 16]
}

#[test]
fn mixed_owners_survive_thin_admission_and_retire_with_the_row() -> crate::encoded::Result<()> {
    use crate::generation::{stream_source::GeneratedWorld, window_packets::packet::PacketSpans};
    let world = GeneratedWorld::new(&json!("mixed terrain ownership"))?;
    let admit = |stem: &str| {
        let input: Arc<[u8]> = vec![99].into();
        let label = content_label(&Sha256::digest(&input).into());
        let mut runtime = b"D2GRRUN1".to_vec();
        runtime.extend_from_slice(&(label.len() as u32).to_le_bytes());
        runtime.extend_from_slice(label.as_bytes());
        let packet = PacketSpans::resident_test_packet();
        let owners = WindowBiomes::provenance(Some("primary"), [(stem, &[31, 323][..])]).unwrap();
        world.add_stream_window_arc(GeneratedWindow {
            key: WindowKey { x: 16, z: 16 },
            bank: StreamPacket::Spans(packet.clone()),
            foliage: StreamPacket::Spans(packet),
            grass_runtime: Arc::<[u8]>::from(runtime).into(),
            grass_input: input,
            source_wind: vec![1].into(),
            grass_input_label: None,
            provenance: json!({"grassBiomes":owners}),
        })
    };
    let decode = |row: &serde_json::Value| {
        WindowBiomes::from_provenance(&row["provenance"]["grassBiomes"]).unwrap()
    };
    let (key, first) = admit("first")?;
    assert_eq!(decode(&first).stem([13, 1]), Some("first"));
    assert_eq!(world.release_payloads(&|_| false)?.0, 1);
    let (row, _) = world.row(&key)?.unwrap();
    assert_eq!(decode(&row).stem([17, 17]), Some("first"));
    assert!(world.remove_window(&key)?);
    let (_, second) = admit("second")?;
    assert_eq!(first["inputs"], second["inputs"]);
    assert_eq!(decode(&second).stem([17, 17]), Some("second"));
    assert_eq!(decode(&first).stem([17, 17]), Some("first"));
    Ok(())
}

#[test]
#[ignore = "requires installed D2R_GAME_FILES and default biome settings"]
fn installed_act_five_mixed_biome_ring() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let game = d2r_assets::gamefiles::require();
    let root = Path::new(".");
    let inputs =
        ProducerInputs::from_window_sources(root, WorldConfig::default(), Arc::new(StagingOnly))?;
    let opts = PlanOptions {
        variation: variation_factory(inputs.source.clone()),
    };
    // The Bloody Foothills separate Harrogath and the Frigid Highlands.
    let joined = SeedGenerator::open(root)?.joined_plan(
        UserSeed::CommandLine(3101),
        0,
        &[109, 110, 111],
        &opts,
    )?;
    let engine = WindowEngine::new(inputs.with_plan(joined.plan)?, EngineConfig::default());
    let piece = engine.piece(0)?;
    let path: Vec<_> = joined
        .levels
        .windows(2)
        .flat_map(|ab| crossing(&piece, &ab[0], &ab[1]))
        .collect();
    let mut seen = BTreeMap::new();
    let mut owners = BTreeMap::<u32, BTreeSet<Arc<str>>>::new();
    let mut mixed = false;
    let mut overlapping_tiles = 0;
    let mut mismatches = 0;
    let mut frame = FrameSlots::default();
    for key in path.iter().copied().chain(path.iter().copied().rev()) {
        let stage = engine.stage(key)?.expect("inside the joined map");
        let map = stage
            .grass_biomes
            .as_ref()
            .map(WindowBiomes::from_provenance)
            .transpose()?;
        assert_eq!(map.is_some(), !stage.mixed.is_empty());
        if let Some(map) = &map {
            let mask = frame.update(map.stems())?;
            assert_eq!(mask.count_ones() as usize, 1 + stage.mixed.len());
        }
        let mut secondary = vec![None; terrain_cache::TILE_COUNT];
        for part in &stage.mixed {
            assert!(!part.tiles.is_empty());
            for &k in &part.tiles {
                assert!(
                    secondary[k].replace(part).is_none(),
                    "{key}: duplicate owner at {k}"
                );
            }
        }
        mixed |= !stage.mixed.is_empty();
        let grass = &stage
            .inputs
            .as_ref()
            .unwrap_or(&stage.neighbourhood.window_inputs)
            .grass;
        let origin = [key.x as i32, key.z as i32];
        let constants = grass.constants_for(origin, true);
        let cb_origin = [56, 60].map(|at| f32::from_bits(word(&constants, at)));
        assert_eq!(
            cb_origin,
            game_ring::ring_base(origin).map(|c| c as f32 * 10.0)
        );
        assert_eq!(word(&constants, 13 * 16), terrain_cache::ring_texels());
        let mut slots = BTreeSet::new();
        let mut groups = BTreeMap::new();
        for (k, part) in secondary.into_iter().enumerate() {
            let tile = [key.x + (k % 18) as i64, key.z + (k / 18) as i64];
            let packet = part.map_or(&stage.packet, |m| &m.packet);
            let rec = packet.tile_record(k);
            let slot = [word(rec, 8) as i32, word(rec, 12) as i32];
            assert_eq!(slot, game_ring::ring_phase(tile.map(|p| p as i32)));
            assert!(
                slots.insert(slot),
                "{key}: duplicate physical slot {slot:?}"
            );
            assert_eq!(word(rec, 388), terrain_cache::tile_texels());
            let floors = [16, 20, 24, 28].map(|at| word(rec, at));
            assert_eq!(floors, piece.floors.get(&tile).copied().unwrap_or_default());
            let owner = piece.biomes.get(&tile);
            if let Some(map) = &map {
                let expected = owner.map_or(map.primary(), |s| s.as_ref());
                let actual = map.stem([(k % 18) as i32, (k / 18) as i32]).unwrap();
                assert_eq!(actual, expected, "window {key} tile {tile:?}");
                assert_eq!(actual, part.map_or(map.primary(), |m| m.stem.as_ref()));
                assert!(frame.slot(actual).is_some());
            }
            for rank in stamps::tile_ranks(&stage.stamp_block, k) {
                let stamp = &stage.neighbourhood.stamps.stamps[rank as usize];
                assert_eq!(Some(stamp.biome.as_str()), owner.map(AsRef::as_ref));
            }
            if let Some(m) = part {
                assert_eq!(Some(&m.stem), owner);
            }
            let Some(stem) = owner else { continue };
            let selector = word(rec, 384);
            let group = (stem.clone(), selector, part.is_none());
            let count = groups.entry(group).or_insert(0);
            if *count == 0 {
                let base = engine.inputs().terrain_bases.get(stem)?;
                assert!(
                    Arc::ptr_eq(&base, packet.base()),
                    "{key} tile {tile:?} expected {stem}"
                );
                let json = game.read(&format!("data/hd/env/biome/{stem}.json"))?;
                let expected = engine.inputs().window.grass.for_biome(stem, &json)?;
                let rows = expected.constants_for(origin, true);
                let same_rows = grass_rows(&constants, selector) == grass_rows(&rows, 0);
                let same_material = grass.same_grass(&expected);
                eprintln!(
                    "{key} tile {tile:?}, physical {slot:?}, floors {floors:?}, biome {stem}, CB7[24].x {selector}, matching CB11 rows {same_rows}, matching grass table and atlas {same_material}"
                );
                mismatches += usize::from(!same_rows);
                if part.is_none() {
                    assert!(same_rows, "{key}: primary grass rows differ for {stem}");
                }
            }
            *count += 1;
            owners.entry(selector).or_default().insert(stem.clone());
            let current = (key, slot, floors, selector);
            if let Some(previous) = seen.insert(tile, current) {
                overlapping_tiles += usize::from(previous.0 != key);
                assert_eq!(
                    (previous.1, previous.2, previous.3),
                    (slot, floors, selector),
                    "inconsistent tile {tile:?} between {} and {key}",
                    previous.0
                );
            }
        }
        eprintln!("{key}: (biome, selector, primary) tile counts {groups:?}");
    }
    assert!(
        mixed && overlapping_tiles > 0,
        "missing mixed or overlapping windows"
    );
    // A selector can currently alias multiple biomes. Keep this observable without
    // requiring the alias to persist when frame-wide biome slots are implemented.
    eprintln!(
        "Act V selector owners {owners:?}, mismatched CB11 groups {mismatches}, overlapping tile visits {overlapping_tiles}"
    );
    Ok(())
}
