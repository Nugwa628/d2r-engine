//! A single placement and indirect draw layout for a mixed terrain ring.
//! Rebuild only when the ordered domain set or its material draws change.

use super::{
    CB11_BYTES, ClutterTable, ENTRY_ROW, LAYERS_PER_BIOME, MAX_BIOMES, MAX_ENTRIES, MAX_TYPES,
    MAX_TYPES_PER_BIOME, RECORDS_PER_TYPE, Result,
};
use std::ops::Range;

/// Conservative host budget for one merged draw list. Each mesh part costs
/// one row even if it shares a type with another part or skips a pass.
pub const MAX_DRAWS: usize = 128;
const GRASS_START: usize = (ENTRY_ROW + MAX_BIOMES * LAYERS_PER_BIOME * MAX_ENTRIES * 3) * 16;
const _: () = assert!(GRASS_START == 2920 * 16);

/// Type counter and indexed indirect arguments, in mesh part order.
pub type ArgRow = (u32, [u32; 5]);

/// Both ranges index the combined dispatch. For a local type t the vertex
/// root `CB0[0].x` is `types.start + t`. Draw n uses byte `20 * (draws.start + n)`
/// in every pass, including passes that skip some of the parts.
#[derive(Debug, PartialEq, Eq)]
pub struct SlotRange {
    pub types: Range<u32>,
    pub draws: Range<usize>,
}

#[derive(Debug)]
pub struct ClutterFrame {
    table: ClutterTable,
    slots: [Option<SlotRange>; MAX_BIOMES],
    rows: Vec<ArgRow>,
}

impl ClutterFrame {
    /// Input order assigns contiguous types and draws. Slot numbers select
    /// the layer blocks and base words in CB11 and may be sparse or unordered.
    /// Supply each domain once with its original single-biome table and rows.
    /// Types with zero density or missing meshes still reserve their indices.
    pub fn pack<'a>(
        domains: impl IntoIterator<Item = (u8, &'a ClutterTable, &'a [ArgRow])>,
    ) -> Result<Self> {
        let mut table = ClutterTable {
            layers: vec![Vec::new(); MAX_BIOMES * LAYERS_PER_BIOME],
            types: Vec::new(),
            base: [0; MAX_BIOMES],
        };
        let mut slots = [const { None }; MAX_BIOMES];
        let mut rows = Vec::new();
        for (slot, local, draws) in domains {
            let b = usize::from(slot);
            if b >= MAX_BIOMES || slots[b].is_some() {
                return Err(format!("invalid or repeated clutter slot {slot}"));
            }
            if local.layers.len() > LAYERS_PER_BIOME || local.base != [0; MAX_BIOMES] {
                return Err(format!("slot {slot}: expected a single clutter biome"));
            }
            if local.types.len() > MAX_TYPES_PER_BIOME
                || local.types.len() > MAX_TYPES - table.types.len()
            {
                return Err(format!("slot {slot}: clutter type capacity exceeded"));
            }
            if draws.len() > MAX_DRAWS - rows.len() {
                return Err(format!("slot {slot}: clutter draw capacity exceeded"));
            }

            let base = table.types.len() as u32;
            table.base[b] = base;
            table.types.extend_from_slice(&local.types);
            for (layer, entries) in local.layers.iter().enumerate() {
                if entries.len() > MAX_ENTRIES {
                    return Err(format!(
                        "slot {slot} layer {layer}: clutter entry capacity exceeded"
                    ));
                }
                let dst = &mut table.layers[b * LAYERS_PER_BIOME + layer];
                dst.reserve_exact(entries.len());
                for entry in entries {
                    if local.types.get(entry.ty as usize) != Some(&entry.model) {
                        return Err(format!(
                            "slot {slot} layer {layer}: invalid clutter type {}",
                            entry.ty
                        ));
                    }
                    let mut global = entry.clone();
                    // The CPU reference consumes global types. ClutterTable::write
                    // subtracts this same base, preserving the local entry bytes.
                    global.ty += base;
                    dst.push(global);
                }
            }
            let first = rows.len();
            for &(ty, args) in draws {
                // Instance count comes from placement. SV_InstanceID starts at
                // zero because the vertex shader already applies the type base.
                if ty as usize >= local.types.len() || args[1] != 0 || args[4] != 0 {
                    return Err(format!("slot {slot}: invalid clutter draw for type {ty}"));
                }
                rows.push((base + ty, args));
            }
            slots[b] = Some(SlotRange {
                types: base..table.types.len() as u32,
                draws: first..rows.len(),
            });
        }
        Ok(Self { table, slots, rows })
    }

    pub fn slot(&self, slot: u8) -> Option<&SlotRange> {
        self.slots.get(usize::from(slot))?.as_ref()
    }

    /// Copy the counter at byte 4 * type into byte 20 * row + 4 per draw.
    pub fn arg_rows(&self) -> &[ArgRow] {
        &self.rows
    }

    /// Storage elements for this dispatch, with the single-table minimum.
    pub fn record_elements(&self) -> u64 {
        self.table.types.len().max(1) as u64 * u64::from(RECORDS_PER_TYPE)
    }

    /// Replace the clutter blocks in a reused standalone CB11, preserving
    /// every grass byte. The table writer replaces all four base words.
    pub fn write(&self, cb11: &mut [u8]) -> Result<()> {
        if cb11.len() != CB11_BYTES {
            return Err("CB11 extent".into());
        }
        cb11[..GRASS_START].fill(0);
        self.table.write(cb11)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clutter_table::{TYPE_BASE_ROW, lod0_path, model_extent, place_cpu};
    use serde_json::{Value, json};

    fn table(count: usize) -> ClutterTable {
        let entries: Vec<_> = (0..count)
            .map(|i| {
                json!({
                    "ModelFilename": format!("m{i}.model"),
                    "Density": if i == 1 { 0.0 } else { 0.4 },
                    "Scale": {"x":0.625, "y":1.5},
                    "Sink": {"x":-0.125, "y":0.25},
                    "RotationMax":60
                })
            })
            .collect();
        let layers = json!([{}, {"ClutterDensity":0.7, "Clutter":entries}]);
        ClutterTable::new(&layers, &|_| [1.25, 2.5]).unwrap()
    }

    fn encoded(t: &ClutterTable) -> Vec<u8> {
        let mut bytes = vec![0; CB11_BYTES];
        t.write(&mut bytes).unwrap();
        bytes
    }

    fn draw(ty: u32, indices: u32) -> ArgRow {
        (ty, [indices, 0, 0, 0, 0])
    }

    #[test]
    fn sparse_slots_keep_type_counters_and_part_offsets_distinct() {
        let a = table(3);
        let b = table(1);
        let ra = [draw(0, 6), draw(0, 9), draw(2, 15)];
        let rb = [draw(0, 12), draw(0, 18)];
        let frame = ClutterFrame::pack([(3, &a, ra.as_slice()), (1, &b, rb.as_slice())]).unwrap();
        assert_eq!(
            frame.table.types,
            ["m0.model", "m1.model", "m2.model", "m0.model"]
        );
        assert_eq!(frame.table.base, [0, 3, 0, 0]);
        assert_eq!(frame.slot(3).unwrap().types, 0..3);
        assert_eq!(frame.slot(1).unwrap().draws, 3..5);
        assert!(frame.slot(0).is_none());
        assert_eq!(
            frame.arg_rows(),
            &[ra[0], ra[1], ra[2], draw(3, 12), draw(3, 18)]
        );
        assert_eq!(frame.record_elements(), 4 * 5184);

        let mut bytes = vec![0x5a; CB11_BYTES];
        frame.write(&mut bytes).unwrap();
        let mut expected = vec![0; CB11_BYTES];
        expected[GRASS_START..TYPE_BASE_ROW * 16].fill(0x5a);
        for (slot, domain) in [(3, &a), (1, &b)] {
            let local = encoded(domain);
            for (offset, stride) in [(0, 160), (640, 11520)] {
                let at = offset + slot * stride;
                expected[at..at + stride].copy_from_slice(&local[offset..offset + stride]);
            }
        }
        expected[3520 * 16 + 4..3520 * 16 + 8].copy_from_slice(&3u32.to_le_bytes());
        assert!(bytes == expected);

        // Sample both sides of a boundary over the same square. Per-type
        // record order and every authored transform must match the two
        // independent placements with the opposite half left empty.
        let run = |t: &ClutterTable, selector: &dyn Fn([f32; 2]) -> (usize, usize)| {
            place_cpu(t, [1000.0, 2000.0], 0.1, selector)
        };
        let mixed = run(&frame.table, &|q| (if q[0] < 1090.0 { 3 } else { 1 }, 1));
        let left = run(&a, &|q| (0, usize::from(q[0] < 1090.0)));
        let right = run(&b, &|q| (0, usize::from(q[0] >= 1090.0)));
        assert!(!left.is_empty() && !right.is_empty());
        assert!(mixed.iter().filter(|r| r.ty < 3).copied().eq(left));
        assert!(
            mixed
                .iter()
                .filter(|r| r.ty == 3)
                .copied()
                .eq(right.into_iter().map(|mut r| {
                    r.ty += 3;
                    r
                }))
        );

        let mut counts = [0u32; 4];
        for r in mixed {
            counts[r.ty as usize] += 1;
        }
        let mut args = [0u8; 100];
        for (i, (ty, _)) in frame.arg_rows().iter().enumerate() {
            let offset = 20 * i + 4;
            args[offset..offset + 4].copy_from_slice(&counts[*ty as usize].to_le_bytes());
        }
        let instances = |at: usize| u32::from_le_bytes(args[at..at + 4].try_into().unwrap());
        assert_eq!(
            [4, 24, 44, 64, 84].map(instances),
            [counts[0], counts[0], counts[2], counts[3], counts[3]]
        );
        assert_eq!(counts[1], 0);

        let lone = ClutterFrame::pack([(0, &b, rb.as_slice())]).unwrap();
        lone.write(&mut bytes).unwrap();
        let mut single = encoded(&b);
        single[GRASS_START..TYPE_BASE_ROW * 16].fill(0x5a);
        assert!(bytes == single);
        assert_eq!(lone.arg_rows(), &rb);
        frame.write(&mut bytes).unwrap();
        assert!(bytes == expected);
    }

    #[test]
    fn rejects_invalid_slots_types_draws_and_overflow_without_truncating() {
        let a = table(24);
        let b = table(15);
        let c = table(16);
        let rows = [draw(14, 6); MAX_DRAWS];
        let full = ClutterFrame::pack([(0, &a, &rows[..0]), (2, &b, &rows[..])]).unwrap();
        assert_eq!(full.record_elements(), 39 * 5184);
        assert_eq!(full.arg_rows()[127], draw(38, 6));
        let empty: &[ArgRow] = &[];
        assert!(ClutterFrame::pack([(0, &a, empty), (2, &c, empty)]).is_err());
        assert!(ClutterFrame::pack([(0, &a, &rows[..]), (1, &b, &rows[..1])]).is_err());
        assert!(ClutterFrame::pack([(1, &b, empty), (1, &b, empty)]).is_err());
        assert!(ClutterFrame::pack([(4, &a, empty)]).is_err());
        assert!(ClutterFrame::pack([(0, &full.table, empty)]).is_err());
        for bad in [draw(15, 6), (0, [6, 1, 0, 0, 0]), (0, [6, 0, 0, 0, 1])] {
            assert!(ClutterFrame::pack([(0, &b, &[bad][..])]).is_err());
        }
        let mut broken = b.clone();
        broken.layers[1][0].ty = 1;
        assert!(ClutterFrame::pack([(0, &broken, empty)]).is_err());
        let mut short = [1u8; 32];
        assert!(full.write(&mut short).is_err());
        assert_eq!(short, [1u8; 32]);
    }

    #[test]
    #[ignore = "requires installed D2R_GAME_FILES and default terrain layer cap"]
    fn installed_act_five_mixed_clutter_matches_authored_rows() {
        let game = d2r_assets::gamefiles::require();
        let biomes = [
            "expansion_town",
            "expansion_siege",
            "expansion_ruins",
            "expansion_ruins_snow",
        ]
        .map(|stem| {
            let bytes = game
                .read(&format!("data/hd/env/biome/{stem}.json"))
                .unwrap();
            serde_json::from_slice::<Value>(
                bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes),
            )
            .unwrap()
        });
        let mut meshes = std::collections::BTreeMap::new();
        let mut cb11 = vec![0; CB11_BYTES];
        let empty: &[ArgRow] = &[];
        for detail in 2..=5 {
            let layers = biomes.each_ref().map(|biome| {
                let (_, layers) = d2r_quality::terrain::layers(biome, detail).unwrap();
                crate::captured_inputs::capped_layers(layers).into_owned()
            });
            for layer in &layers {
                for name in ClutterTable::new(layer, &|_| [0.0; 2]).unwrap().types {
                    meshes.entry(name.clone()).or_insert_with(|| {
                        let path = lod0_path(&name.replace('\\', "/").to_ascii_lowercase());
                        let bytes = game
                            .read(&path)
                            .unwrap_or_else(|e| panic!("{path}: {}", e.0));
                        let model =
                            crate::generation::model_import::import_model(&path, &bytes).unwrap();
                        // Exercise the mesh part layout without loading textures or
                        // predicting which parts a given material pass will skip.
                        let parts: Vec<_> = model
                            .parts
                            .iter()
                            .map(|part| part.indices.len() as u32)
                            .collect();
                        (model_extent(&model), parts)
                    });
                }
            }
            let extent = |name: &str| meshes[name].0;
            let tables = layers
                .each_ref()
                .map(|l| ClutterTable::new(l, &extent).unwrap());
            let draws = tables.each_ref().map(|t| {
                let mut rows = vec![];
                for ty in t.placed_types() {
                    for &count in &meshes[&t.types[ty as usize]].1 {
                        rows.push(draw(ty, count));
                    }
                }
                rows
            });
            for (i, j, count) in [
                (0usize, 1usize, 35),
                (1, 0, 35),
                (1, 2, 39),
                (2, 1, 39),
                (2, 3, 38),
            ] {
                let mut combined = layers[i].as_array().unwrap().clone();
                combined.resize(LAYERS_PER_BIOME, json!({}));
                combined.extend_from_slice(layers[j].as_array().unwrap());
                let reference = ClutterTable::new(&Value::Array(combined), &extent).unwrap();
                let frame = ClutterFrame::pack([
                    (0, &tables[i], &draws[i][..]),
                    (1, &tables[j], &draws[j][..]),
                ])
                .unwrap();
                assert_eq!(frame.table.types.len(), count);
                assert_eq!(frame.table.types, reference.types);
                frame.write(&mut cb11).unwrap();
                assert!(cb11 == encoded(&reference), "detail {detail}, pair {i}/{j}");
                for (slot, source) in [(0, i), (1, j)] {
                    let range = frame.slot(slot).unwrap();
                    let actual = &frame.arg_rows()[range.draws.clone()];
                    assert!(!actual.is_empty());
                    assert_eq!(actual.len(), draws[source].len());
                    for (&(ty, args), &(local, source_args)) in actual.iter().zip(&draws[source]) {
                        assert_eq!(ty, reference.base[usize::from(slot)] + local);
                        assert_eq!(args, source_args);
                    }
                }
            }
            // Deliberately exceed the combined budget even though several
            // filenames are shared. They still belong to separate domains.
            assert!(ClutterFrame::pack([(0, &tables[1], empty), (1, &tables[3], empty)]).is_err());
        }
    }
}
