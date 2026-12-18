//! Installed D2R 3.4 CASC verification tests for `d2r-legacy`.
//!
//! Run on the Windows host with `D2R_GAME_FILES` set (for example via
//! `d2.py host-test <job> --only d2r_legacy -- --ignored`).

use d2r_assets::gamefiles;
use d2r_legacy::cache::LegacyAssetCache;
use d2r_legacy::cof::{Component, CompositeActor};
use d2r_legacy::dt1::{parse_lvlprest_ds1_paths, parse_lvltypes_dt1_paths, Ds1Room, Dt1Library};
use d2r_legacy::renderer::{
    LegacyActor, LegacyActorSprite, LegacyBlendMode, LegacyLight, LegacyLightingQuality,
    LegacyMissile, LegacyMissileSprite, LegacyRenderConfig, LegacyRenderer, LegacyResolution,
    LegacyScene,
};
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const LEGACY_OUT_PNG_ENV: &str = "D2R_LEGACY_OUT_PNG";
static CWD_LOCK: Mutex<()> = Mutex::new(());

fn parse_optional_png_output_path(value: Option<OsString>) -> Result<Option<PathBuf>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    if raw.is_empty() {
        return Ok(None);
    }
    let raw_lossy = raw.to_string_lossy();
    if raw_lossy.trim().is_empty() {
        return Err(format!(
            "invalid PNG output path '{}': path is blank",
            raw_lossy
        ));
    }
    if raw_lossy.ends_with('/') || raw_lossy.ends_with('\\') {
        return Err(format!(
            "invalid PNG output path '{}': path ends with a directory separator",
            raw_lossy
        ));
    }
    let path = PathBuf::from(raw);
    if path.file_name().is_none() {
        return Err(format!(
            "invalid PNG output path '{}': missing file name",
            path.display()
        ));
    }
    if path.is_dir() {
        return Err(format!(
            "invalid PNG output path '{}': destination is an existing directory",
            path.display()
        ));
    }
    Ok(Some(path))
}

fn write_optional_rgba_png(
    env_value: Option<OsString>,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Option<PathBuf>, String> {
    let Some(out_path) = parse_optional_png_output_path(env_value)? else {
        return Ok(None);
    };
    if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create PNG output dir {}: {e}", parent.display()))?;
    }
    let file = std::fs::File::create(&out_path)
        .map_err(|e| format!("create PNG file {}: {e}", out_path.display()))?;
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| format!("write PNG header {}: {e}", out_path.display()))?;
    writer
        .write_image_data(rgba)
        .map_err(|e| format!("write PNG RGBA data {}: {e}", out_path.display()))?;
    writer
        .finish()
        .map_err(|e| format!("finish PNG {}: {e}", out_path.display()))?;
    Ok(Some(out_path))
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_decode_palettes_and_pl2() {
    let gf = gamefiles::require();
    let cache = LegacyAssetCache::new();

    let pal = cache
        .load_palette(gf, "data/global/palette/act1/pal.dat")
        .expect("decode act1 pal.dat");
    let pl2 = cache
        .load_pl2(gf, "data/global/palette/act1/pal.pl2")
        .expect("decode act1 pal.pl2");

    // `pal.dat` (BGR) and `pal.pl2` base palette (RGBX) must match across all 256 colors.
    assert_eq!(pal.colors, pl2.base_palette.colors);
    // Light level 31 is full brightness identity; light level 0 is darkened.
    for i in 0..=255u8 {
        assert_eq!(pl2.apply_light(i, 31), i);
    }
    assert_ne!(pl2.light_level_variations[0], pl2.light_level_variations[31]);

    // Verify Acts 2..=5 pal.pl2 decode cleanly too.
    for act in 2..=5 {
        let path = format!("data/global/palette/act{act}/pal.pl2");
        let act_pl2 = cache.load_pl2(gf, &path).expect("decode act pal.pl2");
        assert_eq!(act_pl2.apply_light(255, 31), 255);
    }

    // Verify Fallen palshift.dat decodes cleanly.
    let ps = cache
        .load_palshift(gf, "data/global/monsters/fa/cof/palshift.dat")
        .expect("decode fallen palshift.dat");
    assert!(!ps.tables.is_empty());

    // Cache hit returns the exact same immutable Arc.
    let pl2_again = cache
        .load_pl2(gf, "DATA\\GLOBAL\\PALETTE\\ACT1\\PAL.PL2")
        .expect("cached act1 pal.pl2");
    assert!(Arc::ptr_eq(&pl2, &pl2_again));
    assert!(cache.stats().hits >= 1);
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_decode_act1_town_dt1_and_ds1() {
    let gf = gamefiles::require();
    let cache = LegacyAssetCache::new();

    let lvltypes_bytes = gf
        .read("data/global/excel/lvltypes.txt")
        .expect("read lvltypes.txt");
    let act1_town_dt1s = parse_lvltypes_dt1_paths(&lvltypes_bytes, 1);
    assert!(
        act1_town_dt1s.len() >= 4,
        "expected Act 1 Town DT1 files in lvltypes.txt, got {act1_town_dt1s:?}"
    );

    let lvlprest_bytes = gf
        .read("data/global/excel/lvlprest.txt")
        .expect("read lvlprest.txt");
    let preset_ds1s = parse_lvlprest_ds1_paths(&lvlprest_bytes, 1);
    assert!(
        !preset_ds1s.is_empty(),
        "expected Act 1 Town preset DS1 in lvlprest.txt"
    );

    let mut lib = Dt1Library::new();
    let mut total_tiles = 0usize;
    for path in &act1_town_dt1s {
        if !gf.contains(path) {
            continue;
        }
        let dt1 = cache.load_dt1(gf, path).expect("decode DT1");
        assert!(!dt1.tiles.is_empty(), "DT1 {path} had 0 tiles");
        total_tiles += dt1.tiles.len();
        lib.add_dt1(dt1);
    }
    assert!(total_tiles > 200, "expected >200 Act 1 town tiles, got {total_tiles}");
    assert!(lib.key_count() > 50);

    let ds1_bytes = gf
        .read("data/global/tiles/act1/town/towne1.ds1")
        .expect("read towne1.ds1");
    let room = Ds1Room::parse(&ds1_bytes).expect("parse towne1.ds1");
    assert_eq!((room.width, room.height), (57, 41));
    assert!(!room.floor_layers.is_empty());
    assert!(!room.wall_layers.is_empty());
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_decode_sorceress_fallen_dcc_cof_and_dc6() {
    let gf = gamefiles::require();
    let cache = LegacyAssetCache::new();

    // Composite Sorceress (Town Neutral with Staff)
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
            (Component::S1, "lit"),
            (Component::S2, "lit"),
        ],
        None,
    )
    .expect("load composite Sorceress");
    assert!(
        sorc.attached_layer_count() >= 5,
        "expected >=5 Sorceress DCC layers, got {}",
        sorc.attached_layer_count()
    );
    let sorc_layers = sorc.ordered_layers(0, 0);
    assert!(!sorc_layers.is_empty());
    let sorc_opaque: usize = sorc_layers
        .iter()
        .map(|l| l.frame.pixels.iter().filter(|&&p| p != 0).count())
        .sum();
    assert!(sorc_opaque > 200, "Sorceress composite had only {sorc_opaque} opaque pixels");

    // Composite Fallen with palshift.dat
    let fallen = CompositeActor::load_from_gamefiles(
        &cache,
        gf,
        "monsters",
        "fa",
        "nu",
        "hth",
        &[
            (Component::Tr, "lit"),
            (Component::Rh, "axe"),
            (Component::Sh, "buc"),
            (Component::S1, "lit"),
        ],
        Some(1),
    )
    .expect("load composite Fallen");
    assert!(
        fallen.attached_layer_count() >= 3,
        "expected >=3 Fallen DCC layers, got {}",
        fallen.attached_layer_count()
    );
    let fallen_layers = fallen.ordered_layers(0, 0);
    let fallen_opaque: usize = fallen_layers
        .iter()
        .map(|l| l.frame.pixels.iter().filter(|&&p| p != 0).count())
        .sum();
    assert!(fallen_opaque > 150, "Fallen composite had only {fallen_opaque} opaque pixels");

    // UI DC6 + Item DC6
    let ui_dc6 = cache
        .load_dc6(gf, "data/global/ui/automap/act2map.dc6")
        .expect("decode UI DC6");
    assert!(ui_dc6.frames_per_direction > 0);
    assert!(ui_dc6.frame(0, 0).unwrap().pixels.iter().any(|&p| p != 0));

    let item_dc6 = cache
        .load_dc6(gf, "data/global/items/flpaxe.dc6")
        .expect("decode item DC6");
    assert!(item_dc6.frames_per_direction > 0);
    assert!(item_dc6.frame(0, 0).unwrap().pixels.iter().any(|&p| p != 0));

    // Missile DCC
    let fireball = cache
        .load_dcc(gf, "data/global/missiles/fireball.dcc")
        .expect("decode fireball DCC");
    assert!(fireball.direction_count() > 0);
    assert!(fireball.frame(0, 0).unwrap().pixels.iter().any(|&p| p != 0));
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_render_rogue_camp_legacy_800x600_png() {
    let gf = gamefiles::require();
    let cache = LegacyAssetCache::new();

    let pl2 = cache
        .load_pl2(gf, "data/global/palette/act1/pal.pl2")
        .expect("load act1 pal.pl2");

    // Load all Act 1 Town DT1 archives from lvltypes.txt (Id = 1) + towne1.ds1.
    let lvltypes_bytes = gf
        .read("data/global/excel/lvltypes.txt")
        .expect("read lvltypes.txt");
    let mut library = Dt1Library::new();
    for path in parse_lvltypes_dt1_paths(&lvltypes_bytes, 1) {
        if gf.contains(&path) {
            let dt1 = cache.load_dt1(gf, &path).expect("load Act 1 Town DT1");
            library.add_dt1(dt1);
        }
    }

    let ds1_bytes = gf
        .read("data/global/tiles/act1/town/towne1.ds1")
        .expect("read towne1.ds1");
    let room = Ds1Room::parse(&ds1_bytes).expect("parse towne1.ds1");

    // Rogue Encampment campfire center sits at subtile (157, 82) in towne1.ds1!
    let camp_x = 157.0f32;
    let camp_y = 82.0f32;

    let mut scene = LegacyScene {
        ambient_light: 16,
        hero_pos: Some((camp_x - 3.5, camp_y + 2.5)),
        roof_cutaway_radius_tiles: 3,
        ..LegacyScene::default()
    };
    scene.add_ds1_room(&room, &library, 0, 0, 0xD2A1_0001);

    // Warm campfire radial light + Sorceress player light radius.
    scene.lights.push(LegacyLight {
        world_x: camp_x,
        world_y: camp_y,
        radius_subtiles: 20.0,
        intensity: 1.0,
        tint_rgb: [1.18, 1.02, 0.85],
    });
    scene.lights.push(LegacyLight {
        world_x: camp_x - 3.5,
        world_y: camp_y + 2.5,
        radius_subtiles: 14.0,
        intensity: 0.75,
        tint_rgb: [1.02, 1.02, 1.04],
    });

    // Composite Sorceress standing southwest of the campfire facing northeast toward the fire.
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
            (Component::S1, "lit"),
            (Component::S2, "lit"),
        ],
        None,
    )
    .expect("load Sorceress");
    scene.actors.push(LegacyActor {
        world_x: camp_x - 3.5,
        world_y: camp_y + 2.5,
        sprite: LegacyActorSprite::Composite {
            actor: sorc,
            direction: 2,
            frame: 0,
        },
        cast_shadow: true,
        selected: false,
        draw_under: false,
        color_map: None,
    });

    // Composite Fallen (classic red) + a palshift-tinted Fallen Shaman/Champion variant nearby.
    let fallen_red = CompositeActor::load_from_gamefiles(
        &cache,
        gf,
        "monsters",
        "fa",
        "nu",
        "hth",
        &[
            (Component::Tr, "lit"),
            (Component::Rh, "axe"),
            (Component::Sh, "buc"),
            (Component::S1, "lit"),
        ],
        None,
    )
    .expect("load Fallen");
    scene.actors.push(LegacyActor {
        world_x: camp_x + 4.5,
        world_y: camp_y + 2.0,
        sprite: LegacyActorSprite::Composite {
            actor: fallen_red,
            direction: 0,
            frame: 0,
        },
        cast_shadow: true,
        selected: false,
        draw_under: false,
        color_map: None,
    });

    let fallen_tinted = CompositeActor::load_from_gamefiles(
        &cache,
        gf,
        "monsters",
        "fa",
        "nu",
        "hth",
        &[
            (Component::Tr, "lit"),
            (Component::Rh, "swd"),
            (Component::Sh, "wsh"),
            (Component::S1, "lit"),
        ],
        Some(2),
    )
    .expect("load palshifted Fallen");
    scene.actors.push(LegacyActor {
        world_x: camp_x + 7.5,
        world_y: camp_y - 1.5,
        sprite: LegacyActorSprite::Composite {
            actor: fallen_tinted,
            direction: 4,
            frame: 4,
        },
        cast_shadow: true,
        selected: false,
        draw_under: false,
        color_map: None,
    });

    // Additive-blended Rogue Campfire flame + a glowing Fireball spell!
    if gf.contains("data/global/objects/fl/tr/fltrlitnuhth.dcc") {
        let flame = cache
            .load_dcc(gf, "data/global/objects/fl/tr/fltrlitnuhth.dcc")
            .expect("load campfire flame DCC");
        scene.missiles.push(LegacyMissile {
            world_x: camp_x,
            world_y: camp_y,
            z_px: 0,
            sprite: LegacyMissileSprite::Dcc {
                sprite: flame,
                direction: 0,
                frame: 2,
            },
            blend: LegacyBlendMode::Additive,
            full_bright: true,
        });
    }
    if gf.contains("data/global/missiles/fireball.dcc") {
        let fireball = cache
            .load_dcc(gf, "data/global/missiles/fireball.dcc")
            .expect("load fireball DCC");
        scene.missiles.push(LegacyMissile {
            world_x: camp_x + 0.8,
            world_y: camp_y + 2.2,
            z_px: 26,
            sprite: LegacyMissileSprite::Dcc {
                sprite: fireball,
                direction: 3,
                frame: 1,
            },
            blend: LegacyBlendMode::Additive,
            full_bright: true,
        });
    }

    let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
        resolution: LegacyResolution::Res800x600,
        blended_shadows: true,
        lighting_quality: LegacyLightingQuality::High,
        gamma: 155,
        contrast: 100,
    });
    let frame = renderer.render(&scene, &pl2, camp_x, camp_y);
    assert_eq!((frame.width, frame.height), (800, 600));

    let non_black = frame
        .rgba
        .chunks_exact(4)
        .filter(|px| px[0] > 4 || px[1] > 4 || px[2] > 4)
        .count();
    let total = (frame.width * frame.height) as usize;
    assert!(
        non_black * 10 > total * 7,
        "expected >70% lit scene coverage, got {non_black}/{total}"
    );

    let unique_colors: HashSet<[u8; 3]> = frame
        .rgba
        .chunks_exact(4)
        .map(|px| [px[0], px[1], px[2]])
        .collect();
    assert!(
        unique_colors.len() > 64,
        "expected rich classic palette variety (>64 colors), got {}",
        unique_colors.len()
    );

    // Optionally save PNG evidence when D2R_LEGACY_OUT_PNG is set and nonempty.
    let out_path = {
        let _cwd_guard = CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        write_optional_rgba_png(
            std::env::var_os(LEGACY_OUT_PNG_ENV),
            frame.width,
            frame.height,
            &frame.rgba,
        )
        .unwrap_or_else(|e| panic!("{LEGACY_OUT_PNG_ENV}: {e}"))
    };
    if let Some(out_path) = out_path {
        eprintln!(
            "rendered Rogue Encampment legacy 800x600 PNG: {} ({non_black}/{total} lit pixels, {} unique RGBs)",
            out_path.display(),
            unique_colors.len()
        );
    }
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_hero_classes_npcs_and_all_act_palettes_resolve() {
    let gf = gamefiles::require();
    let cache = LegacyAssetCache::new();

    // All 5 acts load valid pal.pl2.
    for act in 1..=5 {
        let path = format!("data/global/palette/act{act}/pal.pl2");
        let pl2 = cache.load_pl2(gf, &path).expect("load act pal.pl2");
        assert_eq!(pl2.apply_light(100, 31), 100);
    }

    // All 7 classic hero classes load composite actors cleanly.
    for tok in ["am", "so", "ne", "pa", "ba", "dz", "ai"] {
        let hero = CompositeActor::load_from_gamefiles(
            &cache,
            gf,
            "chars",
            tok,
            "tn",
            "hth",
            &[
                (Component::Hd, "lit"),
                (Component::Tr, "lit"),
                (Component::Lg, "lit"),
                (Component::Ra, "lit"),
                (Component::La, "lit"),
            ],
            None,
        )
        .unwrap_or_else(|e| panic!("failed to load classic hero {tok}: {e}"));
        assert!(
            hero.attached_layer_count() >= 4,
            "hero {tok} attached only {} layers",
            hero.attached_layer_count()
        );
        assert!(hero.sprite_bounds(0, 0).is_some(), "hero {tok} had empty bounds");
    }
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_decode_animdata_and_pl2_item_transforms() {
    let gf = gamefiles::require();

    let animdata = d2r_legacy::anim_data::AnimDataTable::load_from_gamefiles(gf)
        .expect("load data/global/animdata.d2");
    assert!(!animdata.is_empty(), "animdata.d2 must contain records");
    assert!(
        animdata.len() > 100,
        "expected >100 animdata records, got {}",
        animdata.len()
    );

    for cof in ["sotnstf", "fanuhth", "ama1hth"] {
        let rec = animdata
            .get(cof)
            .unwrap_or_else(|| panic!("expected classic COF record {cof} in animdata.d2"));
        assert_eq!(animdata.get(&format!("{cof}.cof")), Some(rec));
        assert!(
            rec.frames_per_dir > 0 && rec.frames_per_dir <= 144,
            "{cof} had unexpected frames_per_dir={}",
            rec.frames_per_dir
        );
        let fps = rec.fps();
        assert!(
            fps > 0.0 && fps <= 100.0,
            "{cof} had unexpected fps={fps}"
        );
    }

    let cache = LegacyAssetCache::new();
    let pl2 = cache
        .load_pl2(gf, "data/global/palette/act1/pal.pl2")
        .expect("load act1 pal.pl2");
    let identity: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut non_identity_count = 0usize;
    for color_idx in 0..=20 {
        let map = pl2
            .item_transform_map(color_idx)
            .unwrap_or_else(|| panic!("colors.txt index {color_idx} must resolve on act1 pal.pl2"));
        if map != &identity {
            non_identity_count += 1;
        }
    }
    assert!(
        non_identity_count >= 10,
        "expected most item transform colormaps to remap colors, got {non_identity_count}/21"
    );
    assert!(pl2.item_transform_map(21).is_none());
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "d2r-legacy-png-test-{}-{}-{id}",
            label,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)
            .unwrap_or_else(|e| panic!("create temp test dir {}: {e}", path.display()));
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct CwdGuard(PathBuf);

impl CwdGuard {
    fn enter(dir: &Path) -> Self {
        let prev = std::env::current_dir().expect("read current working directory");
        std::env::set_current_dir(dir)
            .unwrap_or_else(|e| panic!("set current working directory {}: {e}", dir.display()));
        Self(prev)
    }
}

impl Drop for CwdGuard {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.0);
    }
}

fn sample_rgba_2x2() -> Vec<u8> {
    vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ]
}

fn decode_rgba_png(path: &Path) -> (u32, u32, Vec<u8>) {
    let file = std::fs::File::open(path)
        .unwrap_or_else(|e| panic!("open PNG {}: {e}", path.display()));
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = decoder
        .read_info()
        .unwrap_or_else(|e| panic!("read PNG info {}: {e}", path.display()));
    let mut buf = vec![0; reader.output_buffer_size().expect("PNG output buffer size")];
    let info = reader
        .next_frame(&mut buf)
        .unwrap_or_else(|e| panic!("decode PNG frame {}: {e}", path.display()));
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

#[test]
fn optional_png_output_default_writes_nothing() {
    let dir = TempDir::new("default");
    let _lock = CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd = CwdGuard::enter(dir.path());
    let rgba = sample_rgba_2x2();

    assert_eq!(
        write_optional_rgba_png(None, 2, 2, &rgba).expect("unset env var"),
        None
    );
    assert_eq!(
        write_optional_rgba_png(Some(OsString::new()), 2, 2, &rgba).expect("empty env var"),
        None
    );

    let entries: Vec<_> = std::fs::read_dir(dir.path())
        .expect("read temp dir")
        .collect();
    assert!(
        entries.is_empty(),
        "expected no PNG output when env var is unset or empty, found {entries:?}"
    );
}

#[test]
fn optional_png_output_plain_filename_writes_valid_png() {
    let dir = TempDir::new("plain");
    let _lock = CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd = CwdGuard::enter(dir.path());
    let rgba = sample_rgba_2x2();

    let written = write_optional_rgba_png(Some(OsString::from("rogue_camp.png")), 2, 2, &rgba)
        .expect("plain filename PNG write");
    assert_eq!(written, Some(PathBuf::from("rogue_camp.png")));

    let file_path = dir.path().join("rogue_camp.png");
    assert!(file_path.is_file(), "expected {}", file_path.display());
    let (w, h, pixels) = decode_rgba_png(&file_path);
    assert_eq!((w, h), (2, 2));
    assert_eq!(pixels, rgba);
}

#[test]
fn optional_png_output_nested_path_creates_parent_dirs() {
    let dir = TempDir::new("nested");
    let rgba = sample_rgba_2x2();
    let target = dir.path().join("nested").join("deep").join("rogue_camp.png");
    assert!(!target.parent().unwrap().exists());

    let written =
        write_optional_rgba_png(Some(target.as_os_str().to_os_string()), 2, 2, &rgba)
            .expect("nested path PNG write");
    assert_eq!(written, Some(target.clone()));

    assert!(target.is_file(), "expected {}", target.display());
    let (w, h, pixels) = decode_rgba_png(&target);
    assert_eq!((w, h), (2, 2));
    assert_eq!(pixels, rgba);
}

#[test]
fn optional_png_output_invalid_paths_return_clean_error() {
    let dir = TempDir::new("invalid");
    let rgba = sample_rgba_2x2();

    // Parent component collides with an existing regular file.
    let blocker = dir.path().join("blocker_file");
    std::fs::write(&blocker, b"not a directory").expect("create blocker file");
    let blocked_child = blocker.join("out.png");
    let err = write_optional_rgba_png(Some(blocked_child.as_os_str().to_os_string()), 2, 2, &rgba)
        .expect_err("file parent must fail cleanly");
    assert!(
        err.contains("create PNG output dir"),
        "unexpected error for file parent: {err}"
    );
    assert!(!blocked_child.exists());

    // Destination is an existing directory.
    let existing_dir = dir.path().join("existing_dir");
    std::fs::create_dir(&existing_dir).expect("create existing dir");
    let err = write_optional_rgba_png(Some(existing_dir.as_os_str().to_os_string()), 2, 2, &rgba)
        .expect_err("directory destination must fail cleanly");
    assert!(
        err.contains("existing directory"),
        "unexpected error for directory destination: {err}"
    );

    // Trailing directory separator must fail without creating directories.
    let trailing = format!("{}/", dir.path().join("should_not_exist").display());
    let err = write_optional_rgba_png(Some(OsString::from(trailing)), 2, 2, &rgba)
        .expect_err("trailing separator must fail cleanly");
    assert!(
        err.contains("directory separator"),
        "unexpected error for trailing separator: {err}"
    );
    assert!(!dir.path().join("should_not_exist").exists());

    // Missing file name and blank path must fail cleanly.
    let err = write_optional_rgba_png(Some(OsString::from(".")), 2, 2, &rgba)
        .expect_err("dot path must fail cleanly");
    assert!(
        err.contains("missing file name"),
        "unexpected error for dot path: {err}"
    );
    let err = write_optional_rgba_png(Some(OsString::from("   ")), 2, 2, &rgba)
        .expect_err("blank path must fail cleanly");
    assert!(
        err.contains("blank"),
        "unexpected error for blank path: {err}"
    );
}
