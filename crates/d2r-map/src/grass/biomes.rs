//! Grass portion of the shared grass and clutter constant buffer (CB11).
//! The caller assigns a frame-wide slot to each material and uses that same
//! slot for the terrain selector, atlas and draw. A window's primary biome or
//! its position in a list cannot determine this assignment.
use crate::clutter_table::{CB11_BYTES, LAYERS_PER_BIOME, MAX_BIOMES, TYPE_BASE_ROW};
use crate::generation::terrain_cache::{RING_TILES, TILE_COUNT};
use crate::inputs::Error;
use std::sync::Arc;

/// Logical (unrotated) terrain owners for one mixed window. Index zero is the
/// primary packet, including its roomless cells. Local indices are never frame
/// selectors. A single-biome window does not need this side table.
#[derive(Debug)]
pub struct WindowBiomes {
    stems: Vec<String>,
    owners: [u8; TILE_COUNT],
}

impl WindowBiomes {
    /// Extra provenance of an actual mixed composite. Do not change the
    /// catalogue row of a single-biome window.
    pub(crate) fn provenance<'a>(
        primary: Option<&str>,
        parts: impl IntoIterator<Item = (&'a str, &'a [usize])>,
    ) -> Option<serde_json::Value> {
        let parts: Vec<_> = parts
            .into_iter()
            .map(|(stem, indices)| serde_json::json!([stem, indices]))
            .collect();
        if parts.is_empty() {
            return None;
        }
        let mut value =
            serde_json::json!({"primary": primary.expect("mixed terrain has a primary")});
        value["parts"] = serde_json::Value::Array(parts);
        Some(value)
    }

    /// Decode the producer's sparse secondary lists from the catalogue row
    /// that accompanied this very packet, including its two-tile overlap.
    pub fn from_provenance(value: &serde_json::Value) -> Result<Box<Self>, Error> {
        let invalid = || Error::Invalid("mixed grass tile ownership");
        let primary = value["primary"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)?;
        let parts = value["parts"].as_array().ok_or_else(invalid)?;
        if parts.is_empty() || parts.len() > u8::MAX as usize {
            return Err(invalid());
        }
        let mut map = Box::new(Self {
            stems: Vec::with_capacity(parts.len() + 1),
            owners: [0; TILE_COUNT],
        });
        map.stems.push(primary.to_owned());
        for part in parts {
            let [name, indices] = part.as_array().ok_or_else(invalid)?.as_slice() else {
                return Err(invalid());
            };
            let stem = name.as_str().ok_or_else(invalid)?;
            let indices = indices.as_array().ok_or_else(invalid)?;
            if stem.is_empty() || map.stems.iter().any(|s| s == stem) || indices.is_empty() {
                return Err(invalid());
            }
            let index = map.stems.len() as u8;
            map.stems.push(stem.to_owned());
            for tile in indices {
                let k = tile
                    .as_u64()
                    .and_then(|i| usize::try_from(i).ok())
                    .ok_or_else(invalid)?;
                let owner = map.owners.get_mut(k).ok_or_else(invalid)?;
                if *owner != 0 {
                    return Err(invalid());
                }
                *owner = index;
            }
        }
        if !map.owners.contains(&0) {
            return Err(invalid());
        }
        Ok(map)
    }

    pub fn primary(&self) -> &str {
        &self.stems[0]
    }

    /// Offset from the source window key in logical plan tiles.
    pub fn stem(&self, [x, z]: [i32; 2]) -> Option<&str> {
        let axis = 0..RING_TILES as i32;
        if !axis.contains(&x) || !axis.contains(&z) {
            return None;
        }
        let k = z as usize * RING_TILES as usize + x as usize;
        Some(&self.stems[usize::from(self.owners[k])])
    }

    pub fn stems(&self) -> impl Iterator<Item = &str> {
        self.stems.iter().map(String::as_str)
    }
}

/// The material slots of a single frame ring, shared by every source window.
/// Scope this to the scene and clear it with the ring on teardown.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct FrameSlots([Option<Arc<str>>; MAX_BIOMES]);

impl FrameSlots {
    pub fn iter(&self) -> impl Iterator<Item = (u8, &str)> {
        self.0
            .iter()
            .enumerate()
            .filter_map(|(i, name)| name.as_deref().map(|name| (i as u8, name)))
    }

    pub fn slot(&self, name: &str) -> Option<u8> {
        self.0
            .iter()
            .position(|s| s.as_deref() == Some(name))
            .map(|i| i as u8)
    }

    /// Supply owners of the cells actually selected for the frame. Repeated
    /// owners cost no allocations. Keep surviving slots and assign newcomers
    /// in lexical order, independent of host, tile counts and source order.
    /// A lone material returns to slot zero. On error retain the previous map.
    pub fn update<'a>(&mut self, owners: impl IntoIterator<Item = &'a str>) -> Result<u8, Error> {
        let mut active = [""; MAX_BIOMES];
        let mut count = 0;
        for name in owners {
            if name.is_empty() {
                return Err(Error::Invalid("empty frame biome"));
            }
            if active[..count].contains(&name) {
                continue;
            }
            if count == active.len() {
                return Err(Error::Invalid("frame biome capacity"));
            }
            active[count] = name;
            count += 1;
        }
        let names = &mut active[..count];
        names.sort_unstable();
        for slot in &mut self.0 {
            if slot.as_deref().is_some_and(|s| !names.contains(&s)) {
                *slot = None;
            }
        }
        if count == 1
            && let Some(i) = self.slot(names[0])
        {
            self.0.swap(0, usize::from(i));
        }
        for &name in names.iter() {
            if self.slot(name).is_none() {
                let free = self
                    .0
                    .iter_mut()
                    .find(|s| s.is_none())
                    .expect("validated frame capacity");
                *free = Some(Arc::from(name));
            }
        }
        Ok(self.iter().fold(0, |mask, (slot, _)| mask | (1 << slot)))
    }
}

const START: usize = 2920 * 16;
const END: usize = TYPE_BASE_ROW * 16;
const STRIDE: usize = LAYERS_PER_BIOME * 15 * 16;
const _: () = assert!(START + MAX_BIOMES * STRIDE == END && END + 16 == CB11_BYTES);

/// One material's ten authored layers, including padding for absent layers.
pub type BiomeRows = [u8; STRIDE];

/// Borrow the compact grass block of a single-biome window. Pass the standalone
/// CB11 (`constants[2]`), without the preceding CB10 and CB3. Reject an already
/// packed table or a layer spilling into the next slot rather than losing rows.
pub fn single_biome_rows(cb11: &[u8]) -> Result<&BiomeRows, Error> {
    if cb11.len() != CB11_BYTES {
        return Err(Error::Invalid("grass source CB11 extent"));
    }
    if cb11[START + STRIDE..END].iter().any(|&b| b != 0) {
        return Err(Error::Invalid("expected a single grass biome"));
    }
    Ok(cb11[START..START + STRIDE].try_into().unwrap())
}

/// Prepare a secondary biome from its parsed material definition without
/// decoding an atlas. Use the same quality selection and layer cap as CB4 and
/// the window grass template. Keep the compact result outside the frame loop.
pub fn rows_from_biome(biome: &serde_json::Value, detail: u8) -> Result<BiomeRows, Error> {
    let (_, layers) = d2r_quality::terrain::layers(biome, detail)
        .ok_or(Error::Invalid("missing grass terrain layers"))?;
    let layers = crate::captured_inputs::capped_layers(layers);
    let tables = super::tables(&layers, [0, 0])?;
    // The packet writer concatenates CB10, CB3, CB11 and CB2.
    let offset = 928 + 400;
    Ok(*single_biome_rows(&tables[offset..offset + CB11_BYTES])?)
}

/// Pack standalone window CB11s by material slot, returning a mask of occupied
/// slots. Windows sharing a slot must agree on every grass row. Identical rows
/// alone do not prove that their atlas bindings are interchangeable.
/// On error the destination is unchanged.
pub fn pack_cb11<'a>(
    dst: &mut [u8],
    windows: impl IntoIterator<Item = (u8, &'a [u8])>,
) -> Result<u8, Error> {
    let mut slots = [None; MAX_BIOMES];
    for (slot, cb11) in windows {
        let entry = slots
            .get_mut(usize::from(slot))
            .ok_or(Error::Invalid("grass biome slot"))?;
        let block = single_biome_rows(cb11)?;
        if entry.replace(block).is_some_and(|prev| prev != block) {
            return Err(Error::Invalid("conflicting grass rows for biome slot"));
        }
    }
    pack_rows(dst, slots)
}

/// As [`pack_cb11`], for callers retaining only the 2,400 bytes per biome.
/// Clear empty slots on every reuse. Leave the clutter entries and the trailing
/// four clutter type bases intact, irrespective of the order of the two writers.
pub fn pack_rows(dst: &mut [u8], slots: [Option<&BiomeRows>; MAX_BIOMES]) -> Result<u8, Error> {
    if dst.len() != CB11_BYTES {
        return Err(Error::Invalid("grass destination CB11 extent"));
    }
    let mut mask = 0;
    for (slot, rows) in slots.into_iter().enumerate() {
        let begin = START + slot * STRIDE;
        let out = &mut dst[begin..begin + STRIDE];
        if let Some(rows) = rows {
            out.copy_from_slice(rows);
            mask |= 1 << slot;
        } else {
            out.fill(0);
        }
    }
    Ok(mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clutter_table::ClutterTable;
    use serde_json::{Value, json};

    fn constants(layers: &Value) -> Vec<u8> {
        crate::grass::tables(layers, [32, 16]).unwrap()
    }

    fn cb11(constants: &[u8]) -> &[u8] {
        &constants[928 + 400..constants.len() - 64]
    }

    #[test]
    fn logical_owners_include_overlap_and_preserve_primary_independent_of_order() {
        assert!(WindowBiomes::provenance(None, []).is_none());
        assert!(WindowBiomes::provenance(Some("one"), []).is_none());
        let data = WindowBiomes::provenance(
            Some("primary"),
            [("z", &[17, 323][..]), ("a", &[0, 18][..])],
        )
        .unwrap();
        let map = WindowBiomes::from_provenance(&data).unwrap();
        assert_eq!(map.primary(), "primary");
        assert_eq!(map.stems().collect::<Vec<_>>(), ["primary", "z", "a"]);
        for i in 0..TILE_COUNT {
            let expected = match i {
                17 | 323 => "z",
                0 | 18 => "a",
                _ => "primary",
            };
            assert_eq!(map.stem([(i % 18) as i32, (i / 18) as i32]), Some(expected));
        }
        for offset in [[-1, 0], [18, 0], [0, -1], [0, 18]] {
            assert!(map.stem(offset).is_none());
        }
    }

    #[test]
    fn invalid_or_multiply_owned_cells_do_not_alias_other_materials() {
        for parts in [
            json!([]),
            json!([["b", []]]),
            json!([["a", [0]]]),
            json!([["b", [2, 2]]]),
            json!([["b", [2]], ["c", [2]]]),
            json!([["b", [2]], ["b", [3]]]),
            json!([["b", [-1]]]),
            json!([["b", [324]]]),
            json!([["b", (0..TILE_COUNT).collect::<Vec<_>>()]]),
        ] {
            let value = json!({"primary":"a", "parts":parts});
            assert!(WindowBiomes::from_provenance(&value).is_err(), "{value}");
        }
    }

    #[test]
    fn frame_slots_ignore_votes_and_preserve_sparse_survivors_until_a_single_owner() {
        let mut frame = FrameSlots::default();
        assert_eq!(frame.update(["d", "b", "a", "c", "d"]).unwrap(), 15);
        assert_eq!(
            frame.iter().collect::<Vec<_>>(),
            [(0, "a"), (1, "b"), (2, "c"), (3, "d")]
        );
        assert_eq!(frame.update(["d", "b", "b"]).unwrap(), 0b1010);
        assert_eq!(frame.update(["b", "d", "d"]).unwrap(), 0b1010);
        assert_eq!(frame.slot("d"), Some(3));
        assert_eq!(frame.slot("b"), Some(1));
        assert_eq!(frame.slot("c"), None);
        let before = frame.clone();
        assert!(frame.update(["a", "b", "c", "d", "e"]).is_err());
        assert!(frame.update(["b", ""]).is_err());
        assert_eq!(frame, before);
        assert_eq!(frame.update(["b", "e", "d"]).unwrap(), 0b1011);
        assert_eq!(frame.slot("e"), Some(0));
        assert_eq!(frame.slot("d"), Some(3));
        assert_eq!(frame.update(["d"]).unwrap(), 1);
        assert_eq!(frame.slot("d"), Some(0));
        assert_eq!(frame.update([]).unwrap(), 0);
        assert_eq!(frame, FrameSlots::default());
    }

    #[test]
    fn sparse_slots_preserve_authored_rows_and_clutter_in_either_order() {
        let layer = json!({
            "GrassDensity": 0.75, "GrassHeightScale": {"x": 0.25, "y": 2.0},
            "GrassAtlas": {"x": 3, "y": 2}, "GrassAlphaThreshold": 0.625,
            "ClutterDensity": 0.5,
            "Clutter": [{"ModelFilename":"shared.model", "Density":0.5,
                "Scale":{"x":1,"y":2}, "Sink":{"x":0,"y":0}, "RotationMax":90}]
        });
        let mut layers = vec![json!({}); 40];
        layers[10] = layer.clone();
        layers[39] = layer;
        layers[39]["GrassDensity"] = json!(0.125);
        let one = constants(&json!(&layers[10..20]));
        let three = constants(&json!(&layers[30..40]));
        let combined = Value::Array(layers);
        let expected = constants(&combined);
        let clutter = ClutterTable::new(&combined, &|_| [1.0, 2.0]).unwrap();
        let mut frame = vec![0; CB11_BYTES];
        clutter.write(&mut frame).unwrap();
        let sources = [(3, cb11(&three)), (1, cb11(&one)), (3, cb11(&three))];
        assert_eq!(pack_cb11(&mut frame, sources).unwrap(), 0b1010);
        let mut reference = vec![0; CB11_BYTES];
        for rows in [3070..3220, 3370..3520] {
            let bytes = rows.start * 16..rows.end * 16;
            reference[bytes.clone()].copy_from_slice(&cb11(&expected)[bytes]);
        }
        clutter.write(&mut reference).unwrap();
        assert_eq!(frame, reference);
        assert_eq!(
            pack_cb11(&mut frame, sources.into_iter().rev()).unwrap(),
            0b1010
        );
        assert_eq!(frame, reference);
    }

    #[test]
    fn removing_replacing_and_reloading_biomes_does_not_leave_stale_layers() {
        let long = constants(&Value::Array(vec![json!({"GrassDensity": 1.0}); 10]));
        let short = constants(&json!([{"GrassDensity":0.25}]));
        let empty = constants(&json!([]));
        let mut frame = vec![0xaa; CB11_BYTES];
        let full = single_biome_rows(cb11(&long)).unwrap();
        assert_eq!(pack_rows(&mut frame, [Some(full); 4]).unwrap(), 15);
        assert_eq!(
            pack_cb11(&mut frame, [(1, cb11(&short)), (3, cb11(&empty))]).unwrap(),
            10
        );
        assert_eq!(
            &frame[START + STRIDE..START + 2 * STRIDE],
            single_biome_rows(cb11(&short)).unwrap()
        );
        assert!(frame[START..START + STRIDE].iter().all(|&b| b == 0));
        assert!(frame[START + STRIDE + 15 * 16..END].iter().all(|&b| b == 0));
        assert_eq!(pack_cb11(&mut frame, []).unwrap(), 0);
        assert!(frame[START..END].iter().all(|&b| b == 0));
        assert_eq!(pack_cb11(&mut frame, [(3, cb11(&long))]).unwrap(), 8);
        assert_eq!(&frame[END - STRIDE..END], full);
        assert!(
            frame[..START]
                .iter()
                .chain(&frame[END..])
                .all(|&b| b == 0xaa)
        );
    }

    #[test]
    fn invalid_sources_and_conflicting_owners_are_atomic() {
        let a = constants(&json!([{"GrassDensity":0.125}]));
        let b = constants(&json!([{"GrassDensity":0.5}]));
        let overflow = constants(&Value::Array(vec![json!({}); 11]));
        let mut frame = vec![0xab; CB11_BYTES];
        for bad in [
            (4, cb11(&b)),
            (255, cb11(&a)),
            (2, &a[..]),
            (1, &cb11(&a)[1..]),
            (0, cb11(&overflow)),
            (3, cb11(&b)),
        ] {
            assert!(pack_cb11(&mut frame, [(3, cb11(&a)), bad]).is_err());
            assert!(frame.iter().all(|&b| b == 0xab));
        }
        assert!(pack_cb11(&mut frame[1..], [(0, cb11(&a))]).is_err());
        assert!(frame.iter().all(|&b| b == 0xab));
    }

    #[test]
    fn secondary_rows_use_material_quality_and_ultra_fallback() {
        let biome = json!({
            "terrainDataMed": {"terrainLayers": [{"GrassDensity": 0.125}]},
            "terrainDataHigh": {"terrainLayers": []},
            "terrainDataUltra": {"terrainLayers": [{"GrassDensity": 0.75}]}
        });
        for (detail, density) in [(2, 0.75f32), (3, 0.125), (4, 0.75), (5, 0.75)] {
            let rows = rows_from_biome(&biome, detail).unwrap();
            assert_eq!(rows[..4], density.to_le_bytes());
            assert!(rows[15 * 16..].iter().all(|&b| b == 0));
        }
        assert!(rows_from_biome(&json!({}), 5).is_err());
    }

    #[test]
    #[ignore = "requires installed D2R_GAME_FILES and default terrain layer cap"]
    fn installed_act_five_grass_slots_match_authored_layers() {
        let game = d2r_assets::gamefiles::require();
        let mut frame = vec![0; CB11_BYTES];
        for stem in [
            "expansion_town",
            "expansion_siege",
            "expansion_ruins",
            "expansion_ruins_snow",
        ] {
            let bytes = game
                .read(&format!("data/hd/env/biome/{stem}.json"))
                .unwrap();
            let biome = serde_json::from_slice::<Value>(
                bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes),
            )
            .unwrap();
            for detail in 2..=5 {
                let rows = rows_from_biome(&biome, detail).unwrap();
                let (_, layers) = d2r_quality::terrain::layers(&biome, detail).unwrap();
                let authored = layers
                    .as_array()
                    .unwrap()
                    .iter()
                    .take(10)
                    .cloned()
                    .collect();
                let expected = constants(&Value::Array(authored));
                pack_rows(&mut frame, [None, None, None, Some(&rows)]).unwrap();
                assert_eq!(
                    &frame[3370 * 16..3520 * 16],
                    &cb11(&expected)[2920 * 16..3070 * 16],
                    "{stem} detail {detail}"
                );
            }
        }
    }
}
