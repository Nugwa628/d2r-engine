//! Unit and installed-CASC verification tests for legacy 2D map effects:
//! connected indoor roof fading, animated DT1 water/lava/wall tiles,
//! colored dynamic radial lighting, back/front overlay z-ordering,
//! and single-pass actor ground shadows.

use d2r_legacy::dc6::Dc6;
use d2r_legacy::dt1::{dt1_anim_frame_index, Dt1, Dt1Library, Dt1Tile, DT1_ANIM_FPS};
use d2r_legacy::palette::{Palette, Pl2};
use d2r_legacy::renderer::{
    compute_covered_roof_cluster, iso_project, LegacyActor, LegacyActorSprite, LegacyBlendMode,
    LegacyLight, LegacyLightingQuality, LegacyMissile, LegacyMissileSprite, LegacyOverlaySprite,
    LegacyRenderConfig, LegacyRenderer, LegacyResolution, LegacyScene, LegacyTileMap,
    LegacyTileMapFrameParams, PlacedDt1Tile,
};
use std::collections::HashSet;
use std::sync::Arc;

fn build_grayscale_palette() -> Palette {
    Palette::grayscale()
}

/// Builds a synthetic solid-color DC6 (single direction, single frame, top-down).
fn build_solid_dc6(width: u32, height: u32, offset_x: i32, offset_y: i32, color: u8) -> Arc<Dc6> {
    let mut rle = Vec::new();
    for _ in 0..height {
        let mut rem = width as usize;
        while rem > 0 {
            let chunk = rem.min(127);
            rle.push(chunk as u8);
            for _ in 0..chunk {
                rle.push(color);
            }
            rem -= chunk;
        }
        rle.push(0x80);
    }

    let mut out = Vec::new();
    out.extend_from_slice(&6i32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0xEEEEEEEEu32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // directions
    out.extend_from_slice(&1u32.to_le_bytes()); // frames_per_direction
    let frame_ptr = (24 + 4) as u32;
    out.extend_from_slice(&frame_ptr.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // flip = top-down
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&offset_x.to_le_bytes());
    out.extend_from_slice(&offset_y.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(rle.len() as u32).to_le_bytes());
    out.extend_from_slice(&rle);
    Arc::new(Dc6::parse(&out).expect("parse synthetic solid DC6"))
}

/// Builds a solid DT1 tile directly for synthetic unit tests.
#[allow(clippy::too_many_arguments)]
fn build_solid_dt1_tile(
    orientation: i32,
    main_index: i32,
    sub_index: i32,
    direction: i32,
    animated: bool,
    rarity: i32,
    origin_x: i32,
    origin_y: i32,
    width: u32,
    height: u32,
    color: u8,
) -> Dt1Tile {
    let count = (width as usize) * (height as usize);
    let pixels = vec![color; count];
    let opaque_mask = vec![1; count];
    let opaque_spans = Dt1Tile::opaque_spans_from_mask(width, height, &pixels, &opaque_mask);
    Dt1Tile {
        direction,
        roof_height: 0,
        sound: 0,
        animated,
        height: -(height as i32),
        width: 160,
        orientation,
        main_index,
        sub_index,
        rarity,
        subtile_flags: [0; 25],
        blocks: Vec::new(),
        origin_x,
        origin_y,
        pixel_width: width,
        pixel_height: height,
        pixels,
        opaque_mask,
        opaque_spans,
    }
}

/// Encodes a valid binary DT1 7.6 buffer containing a list of tiles (each with one 32x16 iso block).
struct SyntheticDt1Spec {
    direction: i32,
    sound: u8,
    animated_byte: u8,
    orientation: i32,
    main_index: i32,
    sub_index: i32,
    rarity: i32,
    fill_color: u8,
}

fn encode_synthetic_dt1(specs: &[SyntheticDt1Spec]) -> Arc<Dt1> {
    let mut out = vec![0u8; 276];
    out[0..4].copy_from_slice(&7i32.to_le_bytes());
    out[4..8].copy_from_slice(&6i32.to_le_bytes());
    out[268..272].copy_from_slice(&(specs.len() as i32).to_le_bytes());
    out[272..276].copy_from_slice(&276i32.to_le_bytes());

    let headers_start = out.len();
    out.resize(headers_start + specs.len() * 96, 0);

    for (idx, spec) in specs.iter().enumerate() {
        let block_ptr = out.len();
        // 1 block header (20 bytes) + 256-byte isometric block payload at file_offset = 20.
        let mut blk_hdr = [0u8; 20];
        blk_hdr[0..2].copy_from_slice(&64i16.to_le_bytes()); // x = 64 -> centered around 80
        blk_hdr[2..4].copy_from_slice(&0i16.to_le_bytes()); // y = 0
        blk_hdr[8..10].copy_from_slice(&1u16.to_le_bytes()); // format = 1 (isometric)
        blk_hdr[10..14].copy_from_slice(&256i32.to_le_bytes());
        blk_hdr[16..20].copy_from_slice(&20i32.to_le_bytes());
        out.extend_from_slice(&blk_hdr);
        out.extend_from_slice(&vec![spec.fill_color; 256]);

        let h = headers_start + idx * 96;
        out[h..h + 4].copy_from_slice(&spec.direction.to_le_bytes());
        out[h + 4..h + 6].copy_from_slice(&0u16.to_le_bytes()); // roof_height
        out[h + 6] = spec.sound;
        out[h + 7] = spec.animated_byte;
        out[h + 8..h + 12].copy_from_slice(&(-80i32).to_le_bytes());
        out[h + 12..h + 16].copy_from_slice(&160i32.to_le_bytes());
        out[h + 20..h + 24].copy_from_slice(&spec.orientation.to_le_bytes());
        out[h + 24..h + 28].copy_from_slice(&spec.main_index.to_le_bytes());
        out[h + 28..h + 32].copy_from_slice(&spec.sub_index.to_le_bytes());
        out[h + 32..h + 36].copy_from_slice(&spec.rarity.to_le_bytes());
        out[h + 72..h + 76].copy_from_slice(&(block_ptr as i32).to_le_bytes());
        out[h + 76..h + 80].copy_from_slice(&(276i32).to_le_bytes());
        out[h + 80..h + 84].copy_from_slice(&1i32.to_le_bytes());
    }

    Arc::new(Dt1::parse(&out).expect("parse synthetic DT1"))
}

fn tile_center_screen_px(
    tile_x: i32,
    tile_y: i32,
    cam_x: f32,
    cam_y: f32,
    fb_w: i32,
    fb_h: i32,
) -> (usize, usize) {
    let (cam_ix, cam_iy) = iso_project(cam_x, cam_y);
    let (tx, ty) = iso_project((tile_x * 5) as f32, (tile_y * 5) as f32);
    let sx = fb_w / 2 + tx.round() as i32 - cam_ix.round() as i32;
    let sy = fb_h / 2 + ty.round() as i32 - cam_iy.round() as i32 + 8;
    (sx as usize, sy as usize)
}

#[test]
fn roof_connected_cluster_hides_and_fades_only_hero_building() {
    let pl2 = Pl2::synthetic_from_palette(build_grayscale_palette());
    let floor_tile = build_solid_dt1_tile(0, 0, 0, 3, false, 1, 64, 0, 32, 16, 40);
    let roof_a = build_solid_dt1_tile(15, 1, 0, 3, false, 1, 64, 0, 32, 16, 180);
    let roof_b = build_solid_dt1_tile(15, 2, 0, 3, false, 1, 64, 0, 32, 16, 220);

    // Building A: 3x3 connected roof at (0..=2, 0..=2).
    // Alley: x == 3 (no roof).
    // Building B: 2x2 connected roof at (4..=5, 0..=1).
    let mut coords = HashSet::new();
    let mut scene = LegacyScene {
        ambient_light: 31,
        ..LegacyScene::default()
    };
    for ty in 0..=2 {
        for tx in 0..=5 {
            scene.floors.push(PlacedDt1Tile {
                tile_x: tx,
                tile_y: ty,
                tile: floor_tile.clone(),
            });
        }
    }
    for ty in 0..=2 {
        for tx in 0..=2 {
            coords.insert((tx, ty));
            scene.roofs.push(PlacedDt1Tile {
                tile_x: tx,
                tile_y: ty,
                tile: roof_a.clone(),
            });
        }
    }
    for ty in 0..=1 {
        for tx in 4..=5 {
            coords.insert((tx, ty));
            scene.roofs.push(PlacedDt1Tile {
                tile_x: tx,
                tile_y: ty,
                tile: roof_b.clone(),
            });
        }
    }

    // Pure cluster BFS checks:
    let cluster_a = compute_covered_roof_cluster(&coords, (1.0, 1.0));
    assert_eq!(cluster_a.len(), 9);
    assert!(cluster_a.contains(&(2, 2)));
    assert!(!cluster_a.contains(&(4, 0)));

    let cluster_alley = compute_covered_roof_cluster(&coords, (16.0, 2.0));
    assert!(cluster_alley.is_empty());

    let cluster_b = compute_covered_roof_cluster(&coords, (21.0, 1.0));
    assert_eq!(cluster_b.len(), 4);
    assert!(cluster_b.contains(&(5, 1)));
    assert!(!cluster_b.contains(&(2, 0)));

    let cam_x = 12.5;
    let cam_y = 5.0;
    let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
        resolution: LegacyResolution::Res800x600,
        ..LegacyRenderConfig::default()
    });

    let (a0_x, a0_y) = tile_center_screen_px(0, 0, cam_x, cam_y, 800, 600);
    let (a2_x, a2_y) = tile_center_screen_px(2, 2, cam_x, cam_y, 800, 600);
    let (b0_x, b0_y) = tile_center_screen_px(4, 0, cam_x, cam_y, 800, 600);

    // Hero outside both buildings: both roofs are opaque.
    scene.hero_subtile = Some([16.0, 2.0]);
    let f_out = renderer.render(&scene, &pl2, cam_x, cam_y);
    assert_eq!(f_out.indexed[a0_y * 800 + a0_x], 180);
    assert_eq!(f_out.indexed[a2_y * 800 + a2_x], 180);
    assert_eq!(f_out.indexed[b0_y * 800 + b0_x], 220);

    // Hero steps into Building A (static anim_time_s = 0.0 -> instant hide of Building A only).
    scene.hero_subtile = Some([1.0, 1.0]);
    let f_in_a = renderer.render(&scene, &pl2, cam_x, cam_y);
    assert_eq!(f_in_a.indexed[a0_y * 800 + a0_x], 40, "hero roof tile must hide");
    assert_eq!(
        f_in_a.indexed[a2_y * 800 + a2_x],
        40,
        "far corner of same connected roof cluster must also hide"
    );
    assert_eq!(
        f_in_a.indexed[b0_y * 800 + b0_x],
        220,
        "separate neighboring building roof must remain fully visible"
    );

    // Smooth time-based fade out and fade back in across PL2 alpha steps.
    renderer.reset_roof_fade();
    scene.hero_subtile = Some([16.0, 2.0]);
    scene.anim_time_s = 0.0;
    let _ = renderer.render(&scene, &pl2, cam_x, cam_y);
    assert!((renderer.roof_fade_alpha() - 1.0).abs() < 1e-5);

    // Step under Building A and advance 0.125 s -> alpha = 0.50 (Alpha50 blend of 180 over 40 -> ~110).
    scene.hero_subtile = Some([1.0, 1.0]);
    scene.anim_time_s = 0.125;
    let f_mid = renderer.render(&scene, &pl2, cam_x, cam_y);
    let mid_px = f_mid.indexed[a0_y * 800 + a0_x];
    assert!(
        mid_px > 45 && mid_px < 175,
        "expected intermediate PL2 alpha blend between floor 40 and roof 180, got {mid_px}"
    );
    assert_eq!(
        f_mid.indexed[b0_y * 800 + b0_x],
        220,
        "neighboring building stays opaque while Building A fades"
    );

    // Advance to 0.30 s -> alpha = 0.0 (completely hidden).
    scene.anim_time_s = 0.30;
    let f_hidden = renderer.render(&scene, &pl2, cam_x, cam_y);
    assert_eq!(f_hidden.indexed[a0_y * 800 + a0_x], 40);
    assert!((renderer.roof_fade_alpha() - 0.0).abs() < 1e-5);

    // Step back outside into the alley and advance 0.125 s -> Building A smoothly fades back in!
    scene.hero_subtile = Some([16.0, 2.0]);
    scene.anim_time_s = 0.425;
    let f_reappear = renderer.render(&scene, &pl2, cam_x, cam_y);
    let reap_px = f_reappear.indexed[a0_y * 800 + a0_x];
    assert!(
        reap_px > 45 && reap_px < 175,
        "expected smooth fade-in on exit, got {reap_px}"
    );

    // Finish fade-in at 0.60 s -> fully opaque again.
    scene.anim_time_s = 0.60;
    let f_restored = renderer.render(&scene, &pl2, cam_x, cam_y);
    assert_eq!(f_restored.indexed[a0_y * 800 + a0_x], 180);
    assert!((renderer.roof_fade_alpha() - 1.0).abs() < 1e-5);
}

#[test]
fn animated_dt1_water_lava_and_wall_sequences_step_with_anim_time() {
    // Out-of-order animated water/lava floor frames (ori=0, dir=0, rarity = frame_index 0..4),
    // animated torch wall frames (ori=1, animated=1, rarity = 0..3),
    // and static snow floor variants (ori=0, dir=3, animated_byte=2 (snow flag), rarity weights 5 & 1).
    let dt1 = encode_synthetic_dt1(&[
        SyntheticDt1Spec {
            direction: 0,
            sound: 0x02, // water
            animated_byte: 0,
            orientation: 0,
            main_index: 5,
            sub_index: 0,
            rarity: 2,
            fill_color: 130,
        },
        SyntheticDt1Spec {
            direction: 0,
            sound: 0x02,
            animated_byte: 0,
            orientation: 0,
            main_index: 5,
            sub_index: 0,
            rarity: 0,
            fill_color: 110,
        },
        SyntheticDt1Spec {
            direction: 0,
            sound: 0x02,
            animated_byte: 0,
            orientation: 0,
            main_index: 5,
            sub_index: 0,
            rarity: 3,
            fill_color: 140,
        },
        SyntheticDt1Spec {
            direction: 0,
            sound: 0x02,
            animated_byte: 0,
            orientation: 0,
            main_index: 5,
            sub_index: 0,
            rarity: 1,
            fill_color: 120,
        },
        // Animated wall/torch sequence (ori=1, main=2, sub=1)
        SyntheticDt1Spec {
            direction: 1,
            sound: 0,
            animated_byte: 1,
            orientation: 1,
            main_index: 2,
            sub_index: 1,
            rarity: 0,
            fill_color: 201,
        },
        SyntheticDt1Spec {
            direction: 1,
            sound: 0,
            animated_byte: 1,
            orientation: 1,
            main_index: 2,
            sub_index: 1,
            rarity: 1,
            fill_color: 202,
        },
        SyntheticDt1Spec {
            direction: 1,
            sound: 0,
            animated_byte: 1,
            orientation: 1,
            main_index: 2,
            sub_index: 1,
            rarity: 2,
            fill_color: 203,
        },
        // Static snow floor (ori=0, dir=3, bytes[7]=0x02 snow material flag, weights 5 & 1)
        SyntheticDt1Spec {
            direction: 3,
            sound: 0,
            animated_byte: 2,
            orientation: 0,
            main_index: 9,
            sub_index: 0,
            rarity: 5,
            fill_color: 240,
        },
        SyntheticDt1Spec {
            direction: 3,
            sound: 0,
            animated_byte: 2,
            orientation: 0,
            main_index: 9,
            sub_index: 0,
            rarity: 1,
            fill_color: 245,
        },
    ]);

    let mut lib = Dt1Library::new();
    lib.add_dt1(dt1);

    assert!(lib.is_animated_key(0, 5, 0));
    assert_eq!(lib.animation_frame_count(0, 5, 0), 4);
    assert!(lib.is_animated_key(1, 2, 1));
    assert_eq!(lib.animation_frame_count(1, 2, 1), 3);
    assert!(
        !lib.is_animated_key(0, 9, 0),
        "static snow floor with material flag byte 0x02 must not be classified as animated"
    );

    assert_eq!(dt1_anim_frame_index(0.0, DT1_ANIM_FPS, 4), 0);
    assert_eq!(dt1_anim_frame_index(0.1, DT1_ANIM_FPS, 4), 1);
    assert_eq!(dt1_anim_frame_index(0.2, DT1_ANIM_FPS, 4), 2);
    assert_eq!(dt1_anim_frame_index(0.3, DT1_ANIM_FPS, 4), 3);
    assert_eq!(dt1_anim_frame_index(0.4, DT1_ANIM_FPS, 4), 0);

    // Check sorted frame order via select_at_time.
    let expected_floor = [110u8, 120, 130, 140];
    for (step, &want) in expected_floor.iter().enumerate() {
        let t = lib
            .select_at_time(0, 5, 0, 0, 0, 0, step as f32 / DT1_ANIM_FPS)
            .expect("animated floor frame");
        assert_eq!(t.rarity_or_frame_index(), step as i32);
        assert!(t.pixels.contains(&want));
    }

    // Render through LegacyScene and verify the rendered framebuffer pixel steps cleanly.
    let pl2 = Pl2::synthetic_from_palette(build_grayscale_palette());
    let mut scene = LegacyScene {
        ambient_light: 31,
        ..LegacyScene::default()
    };
    scene.register_dt1_animations(&lib);
    scene.floors.push(PlacedDt1Tile {
        tile_x: 0,
        tile_y: 0,
        tile: lib.select(0, 5, 0, 0, 0, 0).unwrap().clone(),
    });

    let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
        resolution: LegacyResolution::Res640x480,
        ..LegacyRenderConfig::default()
    });
    let (px, py) = tile_center_screen_px(0, 0, 0.0, 0.0, 640, 480);
    for (step, &want) in [110u8, 120, 130, 140, 110].iter().enumerate() {
        scene.anim_time_s = step as f32 / DT1_ANIM_FPS;
        let frame = renderer.render(&scene, &pl2, 0.0, 0.0);
        assert_eq!(
            frame.indexed[py * 640 + px],
            want,
            "LegacyScene animated floor step {step}"
        );
    }

    // Render through LegacyTileMap::render_tile_map and verify zero-copy animation stepping too.
    let mut tile_map = LegacyTileMap::new();
    let packed_water = (5u32 << 20) | 0x02;
    tile_map.add_packed_tile(0, 0, 0, packed_water, &lib, 0);
    for (step, &want) in [110u8, 120, 130, 140, 110].iter().enumerate() {
        let params = LegacyTileMapFrameParams {
            ambient_light: 31,
            anim_time_s: step as f32 / DT1_ANIM_FPS,
            ..LegacyTileMapFrameParams::default()
        };
        let frame = renderer.render_tile_map(&tile_map, &params, &pl2, 0.0, 0.0);
        assert_eq!(
            frame.indexed[py * 640 + px],
            want,
            "LegacyTileMap animated floor step {step}"
        );
    }
}

#[test]
fn colored_dynamic_radial_lighting_preserves_rgb_tints_across_quality_levels() {
    let pl2 = Pl2::synthetic_from_palette(build_grayscale_palette());
    // Cover the viewport with uniform mid-gray floor tiles (palette index 140 = [140, 140, 140]).
    let floor = build_solid_dt1_tile(0, 0, 0, 3, false, 1, 0, 0, 160, 80, 140);
    let mut scene = LegacyScene {
        ambient_light: 6,
        ..LegacyScene::default()
    };
    for ty in -4..=4 {
        for tx in -4..=4 {
            scene.floors.push(PlacedDt1Tile {
                tile_x: tx,
                tile_y: ty,
                tile: floor.clone(),
            });
        }
    }

    // Left warm fire torch at (-4, 4) -> screen X < center; right cold blue light at (4, -4) -> screen X > center.
    let fire = LegacyLight::colored(-4.0, 4.0, 6.0, 1.0, [1.0, 0.45, 0.1]);
    let frost = LegacyLight::from_rgb8(4.0, -4.0, 6.0, 1.0, [60, 135, 255]);
    assert_eq!(fire.rgb(), [1.0, 0.45, 0.1]);
    scene.lights.push(fire);
    scene.lights.push(frost);

    // Add a full-bright neutral missile directly over the fire light to verify full-bright stays untinted.
    let missile_sprite = build_solid_dc6(6, 6, -3, -3, 180);
    scene.missiles.push(LegacyMissile {
        world_x: -4.0,
        world_y: 4.0,
        z_px: 0,
        sprite: LegacyMissileSprite::Dc6 {
            sprite: missile_sprite,
            direction: 0,
            frame: 0,
        },
        blend: LegacyBlendMode::Opaque,
        full_bright: true,
    });

    let sample_rgb = |rgba: &[u8], x: usize, y: usize| -> [u8; 3] {
        let off = (y * 640 + x) * 4;
        [rgba[off], rgba[off + 1], rgba[off + 2]]
    };
    let (fx, fy) = {
        let (ix, iy) = iso_project(-4.0, 4.0);
        ((320.0 + ix).round() as usize, (240.0 + iy).round() as usize)
    };
    let (bx, by) = {
        let (ix, iy) = iso_project(4.0, -4.0);
        ((320.0 + ix).round() as usize, (240.0 + iy).round() as usize)
    };

    // High quality: per-pixel colored tint on floor around fire & frost lights.
    let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
        resolution: LegacyResolution::Res640x480,
        lighting_quality: LegacyLightingQuality::High,
        gamma: 100,
        contrast: 50,
        ..LegacyRenderConfig::default()
    });
    let frame_high = renderer.render(&scene, &pl2, 0.0, 0.0);
    let fire_floor = sample_rgb(&frame_high.rgba, fx + 10, fy);
    let frost_floor = sample_rgb(&frame_high.rgba, bx, by);
    let far_ambient = sample_rgb(&frame_high.rgba, 320, 40);
    let missile_px = sample_rgb(&frame_high.rgba, fx, fy);

    assert!(
        fire_floor[0] > fire_floor[1] && fire_floor[1] > fire_floor[2] && fire_floor[0] - fire_floor[2] >= 30,
        "expected warm orange tint near fire light, got {fire_floor:?}"
    );
    assert!(
        frost_floor[2] > frost_floor[0] && frost_floor[2] - frost_floor[0] >= 30,
        "expected cool blue tint near frost light, got {frost_floor:?}"
    );
    assert!(
        far_ambient[0] == far_ambient[1] && far_ambient[1] == far_ambient[2],
        "expected neutral ambient outside light radii, got {far_ambient:?}"
    );
    assert!(
        missile_px[0] == missile_px[1] && missile_px[1] == missile_px[2],
        "expected full_bright missile to bypass light tinting, got {missile_px:?}"
    );

    // Medium quality: 4x4 colored lighting preserves RGB hue shifts.
    renderer.set_config(LegacyRenderConfig {
        resolution: LegacyResolution::Res640x480,
        lighting_quality: LegacyLightingQuality::Medium,
        gamma: 100,
        contrast: 50,
        ..LegacyRenderConfig::default()
    });
    let frame_med = renderer.render(&scene, &pl2, 0.0, 0.0);
    let med_fire = sample_rgb(&frame_med.rgba, fx + 10, fy);
    let med_frost = sample_rgb(&frame_med.rgba, bx, by);
    assert!(
        med_fire[0] > med_fire[2] + 20 && med_frost[2] > med_frost[0] + 20,
        "expected Medium quality to preserve colored tinting: fire={med_fire:?}, frost={med_frost:?}"
    );

    // Low quality: monochrome PL2 lighting only (no RGB tinting).
    renderer.set_config(LegacyRenderConfig {
        resolution: LegacyResolution::Res640x480,
        lighting_quality: LegacyLightingQuality::Low,
        gamma: 100,
        contrast: 50,
        ..LegacyRenderConfig::default()
    });
    let frame_low = renderer.render(&scene, &pl2, 0.0, 0.0);
    let low_fire = sample_rgb(&frame_low.rgba, fx + 10, fy);
    let low_frost = sample_rgb(&frame_low.rgba, bx, by);
    assert!(
        low_fire[0] == low_fire[1] && low_fire[1] == low_fire[2],
        "expected Low quality to remain monochrome, got {low_fire:?}"
    );
    assert!(
        low_frost[0] == low_frost[1] && low_frost[1] == low_frost[2],
        "expected Low quality to remain monochrome, got {low_frost:?}"
    );
}

#[test]
fn compositor_overlays_z_order_and_single_pass_actor_shadows() {
    let pl2 = Pl2::synthetic_from_palette(build_grayscale_palette());
    let floor = build_solid_dt1_tile(0, 0, 0, 3, false, 1, 0, 0, 160, 80, 160);

    // 10x20 actor standing on (0,0) with feet at y=0 (offset_x=-5, offset_y=-20).
    let actor_dc6 = build_solid_dc6(10, 20, -5, -20, 80);
    // Back overlay: 20x10 wide aura behind the actor at (0,0), color 120.
    let back_dc6 = build_solid_dc6(20, 10, -10, -10, 120);
    // Front overlay: 4x4 badge over the actor center at (0,0), color 210.
    let front_dc6 = build_solid_dc6(4, 4, -2, -12, 210);
    // Elevated curse overlay with pixel_offset [0, -24] above actor head, color 230.
    let curse_dc6 = build_solid_dc6(4, 4, -2, -2, 230);

    let mut scene = LegacyScene {
        ambient_light: 31,
        ..LegacyScene::default()
    };
    for ty in -2..=2 {
        for tx in -2..=2 {
            scene.floors.push(PlacedDt1Tile {
                tile_x: tx,
                tile_y: ty,
                tile: floor.clone(),
            });
        }
    }

    scene.actors.push(LegacyActor {
        world_x: 0.0,
        world_y: 0.0,
        sprite: LegacyActorSprite::Dc6 {
            sprite: Arc::clone(&actor_dc6),
            direction: 0,
            frame: 0,
            palshift: None,
            blend: LegacyBlendMode::Opaque,
        },
        cast_shadow: true,
        selected: false,
        draw_under: false,
        color_map: None,
    });
    scene.overlays.push(LegacyOverlaySprite {
        pre_draw: true,
        subtile: [0.0, 0.0],
        pixel_offset: [0, 0],
        sprite: LegacyActorSprite::Dc6 {
            sprite: Arc::clone(&back_dc6),
            direction: 0,
            frame: 0,
            palshift: None,
            blend: LegacyBlendMode::Opaque,
        },
        blend: LegacyBlendMode::Opaque,
    });
    scene.overlays.push(LegacyOverlaySprite {
        pre_draw: false,
        subtile: [0.0, 0.0],
        pixel_offset: [0, 0],
        sprite: LegacyActorSprite::Dc6 {
            sprite: Arc::clone(&front_dc6),
            direction: 0,
            frame: 0,
            palshift: None,
            blend: LegacyBlendMode::Opaque,
        },
        blend: LegacyBlendMode::Opaque,
    });
    scene.overlays.push(LegacyOverlaySprite {
        pre_draw: false,
        subtile: [0.0, 0.0],
        pixel_offset: [0, -26],
        sprite: LegacyActorSprite::Dc6 {
            sprite: Arc::clone(&curse_dc6),
            direction: 0,
            frame: 0,
            palshift: None,
            blend: LegacyBlendMode::Opaque,
        },
        blend: LegacyBlendMode::Opaque,
    });

    let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
        resolution: LegacyResolution::Res640x480,
        blended_shadows: true,
        ..LegacyRenderConfig::default()
    });
    let frame = renderer.render(&scene, &pl2, 0.0, 0.0);

    // Center is (320, 240).
    // 1. Front overlay (210) draws OVER actor (80) at (320, 230).
    assert_eq!(frame.indexed[230 * 640 + 320], 210);
    // 2. Actor (80) draws OVER back overlay (120) at (320, 235).
    assert_eq!(frame.indexed[235 * 640 + 320], 80);
    // 3. Back overlay (120) extends beyond actor left edge at (312, 235).
    assert_eq!(frame.indexed[235 * 640 + 312], 120);
    // 4. Pixel-offset front overlay (230) draws at (320, 240 - 26 = 214).
    assert_eq!(frame.indexed[214 * 640 + 320], 230);

    // 5. Projected actor shadow shears to top-right:
    //    Source pixel rel_y = -18, sx = 8 (offset_x=-5 -> +3), shear_x = +9 => px = 320 + 12 = 332, py = 240 - 9 = 231.
    //    Verify single-pass darken (pl2.darken(160) == 80, NOT double-darkened 40!).
    let expected_shadow = pl2.darken(160);
    let double_dark = pl2.darken(expected_shadow);
    assert_ne!(expected_shadow, double_dark);
    assert_eq!(
        frame.indexed[231 * 640 + 332],
        expected_shadow,
        "projected actor shadow must apply single-pass pl2.darken without double-darkening"
    );

    // 6. Disabling cast_shadow leaves the floor at (332, 231) completely unshadowed (160).
    scene.actors[0].cast_shadow = false;
    let frame_no_shadow = renderer.render(&scene, &pl2, 0.0, 0.0);
    assert_eq!(frame_no_shadow.indexed[231 * 640 + 332], 160);

    // 7. A closer (south) actor draws IN FRONT OF a farther (north) actor's front overlay.
    let south_actor_dc6 = build_solid_dc6(10, 30, -5, -30, 50);
    scene.actors.push(LegacyActor {
        world_x: 1.0,
        world_y: 1.0, // iso(1, 1) = (0, +16) -> deeper south on screen
        sprite: LegacyActorSprite::Dc6 {
            sprite: south_actor_dc6,
            direction: 0,
            frame: 0,
            palshift: None,
            blend: LegacyBlendMode::Opaque,
        },
        cast_shadow: false,
        selected: false,
        draw_under: false,
        color_map: None,
    });
    let frame_depth = renderer.render(&scene, &pl2, 0.0, 0.0);
    // South actor spans y = 256 - 30 = 226..256, covering (320, 230) in front of north front overlay!
    assert_eq!(frame_depth.indexed[230 * 640 + 320], 50);
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_dt1_animated_water_and_lava_tiles_advance_frames() {
    use d2r_assets::gamefiles;
    use d2r_legacy::cache::LegacyAssetCache;
    use d2r_legacy::dt1::parse_lvltypes_dt1_paths;

    let gf = gamefiles::require();
    let cache = LegacyAssetCache::new();
    let lvltypes = gf
        .read("data/global/excel/lvltypes.txt")
        .expect("read lvltypes.txt");

    // 1. Act 4 Lava (lvltype 28 = Act 4 - Lava: River of Flame / Chaos Sanctuary)
    //    contains 8 multi-frame (10-frame) animated lava floor sequences in Act4/Lava/Floor.dt1.
    let mut lava_lib = Dt1Library::new();
    let lava_paths = parse_lvltypes_dt1_paths(&lvltypes, 28);
    for path in &lava_paths {
        if gf.contains(path) {
            lava_lib.add_dt1(cache.load_dt1(gf, path).expect("load act4 lava dt1"));
        }
    }
    assert!(
        lava_lib.animated_key_count() >= 8,
        "expected >=8 animated lava sequences in Act 4 Lava DT1s ({lava_paths:?}), got {}",
        lava_lib.animated_key_count()
    );

    // 2. Verify frame ordering (rarity_or_frame_index == 0..N) and rendered RGBA stepping
    //    through both LegacyScene and LegacyTileMap.
    let (&lava_key, lava_seq) = lava_lib
        .animated_sequences()
        .iter()
        .find(|(_, seq)| seq.len() >= 10 && seq[0].tile().pixels != seq[1].tile().pixels)
        .expect("at least one 10-frame animated lava sequence with distinct frames");
    for (idx, frame_ref) in lava_seq.iter().enumerate() {
        assert_eq!(frame_ref.tile().rarity_or_frame_index(), idx as i32);
    }

    let act4_pl2 = cache
        .load_pl2(gf, "data/global/palette/act4/pal.pl2")
        .expect("load act4 pal.pl2");
    let mut scene = LegacyScene {
        ambient_light: 31,
        ..LegacyScene::default()
    };
    scene.register_dt1_animations(&lava_lib);
    scene.floors.push(PlacedDt1Tile {
        tile_x: 0,
        tile_y: 0,
        tile: lava_lib
            .select(
                lava_key.orientation,
                lava_key.main_index,
                lava_key.sub_index,
                0,
                0,
                0,
            )
            .unwrap()
            .clone(),
    });

    let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
        resolution: LegacyResolution::Res640x480,
        ..LegacyRenderConfig::default()
    });
    scene.anim_time_s = 0.0;
    let f0 = renderer.render(&scene, &act4_pl2, 2.5, 2.5).rgba.clone();
    scene.anim_time_s = 1.0 / DT1_ANIM_FPS;
    let f1 = renderer.render(&scene, &act4_pl2, 2.5, 2.5).rgba.clone();
    scene.anim_time_s = 5.0 / DT1_ANIM_FPS;
    let f5 = renderer.render(&scene, &act4_pl2, 2.5, 2.5).rgba.clone();
    assert_ne!(
        f0, f1,
        "expected animated Act 4 lava floor to advance frames between t=0.0 and t=0.1s"
    );
    assert_ne!(
        f1, f5,
        "expected animated Act 4 lava floor to advance frames between t=0.1s and t=0.5s"
    );

    // Same animated lava tile via zero-copy LegacyTileMap::render_tile_map.
    let mut tile_map = LegacyTileMap::new();
    let packed = ((lava_key.main_index as u32) << 20) | ((lava_key.sub_index as u32) << 8) | 0x02;
    tile_map.add_packed_tile(0, 0, lava_key.orientation, packed, &lava_lib, 0);
    let tm_f0 = renderer
        .render_tile_map(
            &tile_map,
            &LegacyTileMapFrameParams {
                ambient_light: 31,
                anim_time_s: 0.0,
                ..LegacyTileMapFrameParams::default()
            },
            &act4_pl2,
            2.5,
            2.5,
        )
        .rgba
        .clone();
    let tm_f1 = renderer
        .render_tile_map(
            &tile_map,
            &LegacyTileMapFrameParams {
                ambient_light: 31,
                anim_time_s: 1.0 / DT1_ANIM_FPS,
                ..LegacyTileMapFrameParams::default()
            },
            &act4_pl2,
            2.5,
            2.5,
        )
        .rgba
        .clone();
    assert_eq!(tm_f0, f0, "LegacyTileMap frame 0 must match LegacyScene frame 0");
    assert_eq!(tm_f1, f1, "LegacyTileMap frame 1 must match LegacyScene frame 1");

    // 3. Verify Act 5 Barricade (lvltype 31, containing snow.dt1 & cliff.dt1 with non-zero
    //    material flag byte 0x04) does NOT misclassify static snow tiles as animated.
    let mut act5_lib = Dt1Library::new();
    for path in parse_lvltypes_dt1_paths(&lvltypes, 31) {
        if gf.contains(&path) {
            act5_lib.add_dt1(cache.load_dt1(gf, &path).expect("load act5 barricade dt1"));
        }
    }
    assert!(act5_lib.key_count() > 50);
    assert_eq!(
        act5_lib.animated_key_count(),
        0,
        "Act 5 snow/barricade DT1s must not misclassify static snow material flags as animated"
    );
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_connected_roof_fade_on_real_town_ds1() {
    use d2r_assets::gamefiles;
    use d2r_legacy::cache::LegacyAssetCache;
    use d2r_legacy::dt1::{parse_lvltypes_dt1_paths, Ds1Room};

    let gf = gamefiles::require();
    let cache = LegacyAssetCache::new();
    let lvltypes = gf
        .read("data/global/excel/lvltypes.txt")
        .expect("read lvltypes.txt");

    // Load Lut Gholein (Act 2 Town, lvltype 7) or Rogue Encampment (Act 1 Town, lvltype 1)
    // and verify connected roof clusters hide independently.
    let mut lib = Dt1Library::new();
    for path in parse_lvltypes_dt1_paths(&lvltypes, 1) {
        if gf.contains(&path) {
            lib.add_dt1(cache.load_dt1(gf, &path).expect("load act1 town dt1"));
        }
    }
    let ds1_bytes = gf
        .read("data/global/tiles/act1/town/towne1.ds1")
        .expect("read towne1.ds1");
    let room = Ds1Room::parse(&ds1_bytes).expect("parse towne1.ds1");
    let pl2 = cache
        .load_pl2(gf, "data/global/palette/act1/pal.pl2")
        .expect("load act1 pal.pl2");

    let mut tile_map = LegacyTileMap::new();
    tile_map.add_ds1_room(&room, &lib, 0, 0, 0xA101);

    // Find all distinct roof coordinates in towne1.ds1 and partition into connected components.
    let mut roof_coords = HashSet::new();
    for ty in 0..room.height as i32 {
        for tx in 0..room.width as i32 {
            if tile_map.has_roof_at(tx, ty) {
                roof_coords.insert((tx, ty));
            }
        }
    }
    assert!(
        !roof_coords.is_empty(),
        "expected roof tiles (orientation 15) in Rogue Encampment towne1.ds1"
    );

    let &(seed_tx, seed_ty) = roof_coords.iter().next().unwrap();
    let focus = ((seed_tx * 5) as f32 + 2.5, (seed_ty * 5) as f32 + 2.5);
    let cluster = tile_map.covered_roof_cluster(focus);
    assert!(cluster.contains(&(seed_tx, seed_ty)));

    let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
        resolution: LegacyResolution::Res800x600,
        ..LegacyRenderConfig::default()
    });
    let frame_roof_shown = renderer
        .render_tile_map(
            &tile_map,
            &LegacyTileMapFrameParams {
                ambient_light: 28,
                hero_pos: None,
                ..LegacyTileMapFrameParams::default()
            },
            &pl2,
            focus.0,
            focus.1,
        )
        .rgba
        .clone();
    let frame_roof_faded = renderer
        .render_tile_map(
            &tile_map,
            &LegacyTileMapFrameParams {
                ambient_light: 28,
                hero_pos: Some(focus),
                roof_fade_alpha: Some(0.5),
                ..LegacyTileMapFrameParams::default()
            },
            &pl2,
            focus.0,
            focus.1,
        )
        .rgba
        .clone();
    let frame_roof_hidden = renderer
        .render_tile_map(
            &tile_map,
            &LegacyTileMapFrameParams {
                ambient_light: 28,
                hero_pos: Some(focus),
                roof_fade_alpha: Some(0.0),
                ..LegacyTileMapFrameParams::default()
            },
            &pl2,
            focus.0,
            focus.1,
        )
        .rgba
        .clone();

    assert_ne!(frame_roof_shown, frame_roof_hidden, "roof must hide when hero is inside");
    assert_ne!(frame_roof_shown, frame_roof_faded, "50% fade must differ from opaque roof");
    assert_ne!(frame_roof_faded, frame_roof_hidden, "50% fade must differ from hidden roof");
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_colored_lights_overlays_and_shadows_in_rogue_camp() {
    use d2r_assets::gamefiles;
    use d2r_legacy::cache::LegacyAssetCache;
    use d2r_legacy::cof::{Component, CompositeActor};
    use d2r_legacy::dt1::{parse_lvltypes_dt1_paths, Ds1Room};

    let gf = gamefiles::require();
    let cache = LegacyAssetCache::new();
    let pl2 = cache
        .load_pl2(gf, "data/global/palette/act1/pal.pl2")
        .expect("load act1 pal.pl2");
    let lvltypes = gf
        .read("data/global/excel/lvltypes.txt")
        .expect("read lvltypes.txt");
    let mut lib = Dt1Library::new();
    for path in parse_lvltypes_dt1_paths(&lvltypes, 1) {
        if gf.contains(&path) {
            lib.add_dt1(cache.load_dt1(gf, &path).expect("load act1 town dt1"));
        }
    }
    let room = Ds1Room::parse(
        &gf.read("data/global/tiles/act1/town/towne1.ds1")
            .expect("read towne1.ds1"),
    )
    .expect("parse towne1.ds1");

    let camp_x = 157.0f32;
    let camp_y = 82.0f32;
    let mut scene = LegacyScene {
        ambient_light: 10,
        ..LegacyScene::default()
    };
    scene.add_ds1_room(&room, &lib, 0, 0, 0xD2A1_0002);

    // Warm orange campfire + cool blue shrine light nearby.
    scene.lights.push(LegacyLight::colored(
        camp_x - 3.0,
        camp_y + 3.0,
        10.0,
        1.0,
        [1.0, 0.42, 0.10],
    ));
    scene.lights.push(LegacyLight::colored(
        camp_x + 4.0,
        camp_y - 4.0,
        10.0,
        1.0,
        [0.20, 0.55, 1.0],
    ));

    let sorc = CompositeActor::load_from_gamefiles(
        &cache,
        gf,
        "chars",
        "so",
        "tn",
        "stf",
        &[
            (Component::Hd, "lit"),
            (Component::Tr, "lit"),
            (Component::Lg, "lit"),
            (Component::Ra, "lit"),
            (Component::La, "lit"),
            (Component::Rh, "sst"),
        ],
        None,
    )
    .expect("load composite Sorceress");
    scene.actors.push(LegacyActor {
        world_x: camp_x,
        world_y: camp_y,
        sprite: LegacyActorSprite::Composite {
            actor: sorc,
            direction: 0,
            frame: 0,
        },
        cast_shadow: true,
        selected: false,
        draw_under: false,
        color_map: None,
    });

    if gf.contains("data/global/objects/fl/tr/fltrlitnuhth.dcc") {
        let flame = cache
            .load_dcc(gf, "data/global/objects/fl/tr/fltrlitnuhth.dcc")
            .expect("load flame DCC");
        scene.overlays.push(LegacyOverlaySprite {
            pre_draw: true,
            subtile: [camp_x, camp_y],
            pixel_offset: [0, 0],
            sprite: LegacyActorSprite::Dcc {
                sprite: Arc::clone(&flame),
                direction: 0,
                frame: 0,
                palshift: None,
                blend: LegacyBlendMode::Additive,
            },
            blend: LegacyBlendMode::Additive,
        });
        scene.overlays.push(LegacyOverlaySprite {
            pre_draw: false,
            subtile: [camp_x, camp_y],
            pixel_offset: [0, -18],
            sprite: LegacyActorSprite::Dcc {
                sprite: flame,
                direction: 0,
                frame: 2,
                palshift: None,
                blend: LegacyBlendMode::Additive,
            },
            blend: LegacyBlendMode::Additive,
        });
    }

    let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
        resolution: LegacyResolution::Res800x600,
        lighting_quality: LegacyLightingQuality::High,
        blended_shadows: true,
        ..LegacyRenderConfig::default()
    });
    let frame_high = renderer.render(&scene, &pl2, camp_x, camp_y).rgba.clone();

    renderer.set_config(LegacyRenderConfig {
        resolution: LegacyResolution::Res800x600,
        lighting_quality: LegacyLightingQuality::Low,
        blended_shadows: true,
        ..LegacyRenderConfig::default()
    });
    let frame_low = renderer.render(&scene, &pl2, camp_x, camp_y).rgba.clone();

    assert_ne!(
        frame_high, frame_low,
        "High colored lighting must visually differ from Low monochrome lighting on Rogue Camp"
    );
}
