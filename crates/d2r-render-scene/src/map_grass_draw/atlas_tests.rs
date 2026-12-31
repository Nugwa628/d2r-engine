//! Check the material consumed by both grass pixel shaders against installed
//! data. The slot chooses an array and a constant block. Only the terrain
//! layer chooses a slice, even if several arrays use the same texture file.

use super::{check_slots, selector_bytes};
use d2r_assets::gamefiles::GameFiles;
use d2r_map::clutter_table::{CB11_BYTES, LAYERS_PER_BIOME};
use d2r_map::generation::window_packets::grass::{biome_grass_slices, build_direct_biome_parts};
use d2r_map::grass::biomes::{pack_rows, rows_from_biome};
use serde_json::Value;

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

// Check the source texels available to the two shaders before filtering.
// Classify by texel centre since an atlas cell need not span an integer
// number of pixels. A transparent cell or missing colour is observable here
// even if the other atlas slices are correct.
fn check_cells(rgba: &[u8], width: u32, height: u32, layer: &Value) {
    let [cols, rows] = ["x", "y"].map(|axis| layer["GrassAtlas"][axis].as_u64().unwrap() as usize);
    let threshold = layer["GrassAlphaThreshold"].as_f64().unwrap_or(0.5) as f32;
    let (w, h) = (width as usize, height as usize);
    assert!(cols > 0 && rows > 0 && cols <= w && rows <= h);
    let mut coverage = vec![[0usize; 2]; cols * rows];
    for (i, pixel) in rgba.chunks_exact(4).enumerate() {
        let x = (2 * (i % w) + 1) * cols / (2 * w);
        let y = (2 * (i / w) + 1) * rows / (2 * h);
        let cell = &mut coverage[y * cols + x];
        if f32::from(pixel[3]) / 255.0 < threshold {
            cell[0] += 1;
        } else if pixel[..3] != [0; 3] {
            cell[1] += 1;
        }
    }
    assert!(
        coverage.iter().all(|&[cut, lit]| cut > 0 && lit > 0),
        "{coverage:?}"
    );
}

/// Check the actual layer-major upload payload one biome at a time. Compare
/// active RGBA mips with the source texture and verify all other slices are
/// empty. Keep no decoded atlas between calls.
fn check_atlas(game: &GameFiles, stem: &str, biome: &Value, slices: &[(usize, String)]) {
    let (_, tail, _) = build_direct_biome_parts(game, stem).unwrap();
    let [width, height, mips, layers] = [0, 4, 8, 12].map(|at| word(&tail, at));
    assert_eq!(layers as usize, LAYERS_PER_BIOME);
    assert!(width > 0 && height > 0 && mips > 0);
    let mut at = 16;
    for layer in 0..LAYERS_PER_BIOME {
        let source = slices
            .iter()
            .find(|(i, _)| *i == layer)
            .map(|(_, path)| game.read(path).unwrap());
        for mip in 0..mips {
            let (w, h) = ((width >> mip).max(1), (height >> mip).max(1));
            let size = word(&tail, at) as usize;
            assert_eq!(size, (w * h * 4) as usize);
            at += 4;
            let rgba = &tail[at..at + size];
            at += size;
            if let Some(texture) = &source {
                let expected =
                    d2r_assets::texture::importer::decode(texture, w.max(h) as i32).unwrap();
                assert_eq!((expected.width, expected.height), (w, h));
                assert!(
                    rgba == expected.pixels.as_slice(),
                    "{stem} slice {layer}, mip {mip}"
                );
                if mip == 0 {
                    check_cells(
                        rgba,
                        w,
                        h,
                        &biome["terrainDataUltra"]["terrainLayers"][layer],
                    );
                }
            } else {
                assert!(
                    rgba.iter().all(|&b| b == 0),
                    "{stem} unused slice {layer}, mip {mip}"
                );
            }
        }
    }
    assert_eq!(at, tail.len());
}

/// The visibility VS reads the record's slot at byte 92 and layer at 12.
/// Visibility and lighting use the same atlas cell index (byte 136) and
/// grid from PS CB4. Visibility additionally tests alpha against component z.
fn check_material(cb11: &[u8], slot: u32, layer: usize, authored: &Value) {
    let selector = word(&selector_bytes(slot), 0);
    assert_eq!(selector, slot);
    let at = (2934 + 15 * (10 * selector as usize + layer)) * 16;
    // The four Act V materials can share grid dimensions and threshold.
    // Check density too, including layers disabled at a lower quality tier.
    let density = authored["GrassDensity"].as_f64().unwrap() as f32;
    assert_eq!(word(cb11, at - 14 * 16), density.to_bits());
    if density <= 0.0 {
        return;
    }
    let grid = [word(cb11, at), word(cb11, at + 4)];
    let expected = ["x", "y"].map(|axis| authored["GrassAtlas"][axis].as_f64().unwrap() as u32);
    assert_eq!(grid, expected);
    assert!(grid[0] > 0 && grid[1] > 0);
    let alpha = authored["GrassAlphaThreshold"].as_f64().unwrap_or(0.5) as f32;
    assert_eq!(word(cb11, at + 8), alpha.to_bits());
}

#[test]
#[ignore = "requires installed D2R_GAME_FILES and default terrain layer cap"]
fn installed_act_five_grass_atlas_slices_match_visibility_and_lighting_rows() {
    let game = d2r_assets::gamefiles::require();
    let snow = d2r_map::environment::generated_room_biome(4, 117).unwrap();
    assert_eq!(snow, "data/hd/env/biome/expansion_ruins_snow.json");
    let materials = [
        ("expansion_town", &[5usize][..]),
        ("expansion_siege", &[5][..]),
        ("expansion_ruins", &[6][..]),
        ("expansion_ruins_snow", &[0, 7][..]),
    ]
    .map(|(stem, expected)| {
        let json = game
            .read(&format!("data/hd/env/biome/{stem}.json"))
            .unwrap();
        let biome: Value =
            serde_json::from_slice(json.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&json))
                .unwrap();
        let slices = biome_grass_slices(&biome).unwrap();
        assert!(
            slices.iter().map(|(i, _)| *i).eq(expected.iter().copied()),
            "{stem}"
        );
        check_atlas(game, stem, &biome, &slices);
        (biome, slices)
    });

    let mut cb11 = vec![0; CB11_BYTES];
    for detail in 2..=5 {
        let rows = materials
            .each_ref()
            .map(|(biome, _)| rows_from_biome(biome, detail).unwrap());
        for (i, j) in [(0usize, 1usize), (1, 2), (2, 3)] {
            // Sparse identifiers exercise selector != draw index. Follow
            // immediately with a single-host bind using the same CB11.
            for draws in [&[(1u32, i), (3, j)][..], &[(0, j)][..], &[(0, i)][..]] {
                check_slots(draws).unwrap();
                let mut blocks = [None; 4];
                for &(slot, k) in draws {
                    blocks[slot as usize] = Some(&rows[k]);
                }
                pack_rows(&mut cb11, blocks).unwrap();
                for &(slot, k) in draws {
                    let (biome, slices) = &materials[k];
                    let (_, layers) = d2r_quality::terrain::layers(biome, detail).unwrap();
                    let mut dense = vec![];
                    for (layer, value) in layers.as_array().unwrap().iter().take(10).enumerate() {
                        check_material(&cb11, slot, layer, value);
                        if value["GrassDensity"].as_f64().unwrap_or_default() <= 0.0 {
                            continue;
                        }
                        dense.push(layer);
                        let path = value["GrassTexture"].as_str().unwrap().to_ascii_lowercase();
                        assert!(slices.contains(&(layer, path)));
                    }
                    match (k, detail) {
                        (2, 2) => assert!(dense.is_empty()),
                        (3, 2) => assert_eq!(dense, [0]),
                        _ => assert!(dense.iter().copied().eq(slices.iter().map(|(l, _)| *l))),
                    }
                }
            }
        }
    }
}
