use super::*;
use crate::{
    assets::{Assets, GameReader},
    draw::{self, DrawList, Quad, Tex},
    text::Fonts,
    ui::{Input, UiState},
};
use std::{num::NonZeroU32, path::Path};

#[test]
fn liquid_rim_uses_mirrored_width_frames_and_clamps_the_poles() {
    let cases = [
        (0., 0), (0.001, 0), (0.01, 1), (0.056, 5), (0.1, 10), (0.115, 11),
        (0.25, 25), (0.45, 45), (0.49, 49), (0.5, 50), (0.55, 45),
        (0.75, 25), (0.9, 10), (0.99, 1), (0.999, 0), (1., 0),
    ];
    for (filled, frame) in cases {
        assert_eq!(liquid_rim_frame(filled, 51), frame, "fill {filled}");
    }
    assert_eq!(liquid_rim_frame(0.5, 1), 0);
    assert_eq!(liquid_rim_y(0.75, 350., 40., 3.), 70.);
    assert_eq!(liquid_rim_y(0.55, 350., 40., 3.), 140.);
    assert_eq!(liquid_rim_y(0.99, 350., 40., 3.), -13.);
}

#[test]
fn liquid_hsv_scales_saturation_and_value_and_keeps_sample_alpha() {
    // This sample has S=0.5 and V=160/255. Additive deltas give different results.
    let sample = [160, 80, 80, 113].map(|v| v as f32 / 255.);
    for (transform, expected) in [
        ([-0.3333, -0.05, -0.05], [80, 80, 152, 113]), // Mana liquid.
        ([-0.3333, -0.10, 0.0], [88, 88, 160, 113]), // Mana rim.
        ([0.3, 0.0, 0.0], [96, 160, 80, 113]), // Poisoned life.
        ([0., 0., -1.], [0, 0, 0, 113]),
        ([0., 0., 0.], [160, 80, 80, 113]),
    ] {
        let result = draw::hsv_sample(sample, transform);
        assert_eq!(result[3], sample[3]);
        assert_eq!(result.map(|v| (v * 255.).round() as u8), expected);
    }
    let body = serde_json::json!({"hsvTransform": [-0.3333, -0.1, 0.0, 0.0]});
    let rim = serde_json::json!({"hsvTransform": [-0.3333, -0.1, 0.0, 1.0]});
    assert_eq!(hsv_of(&body, "hsvTransform"), Some([-0.3333, -0.1, 0.]));
    assert_eq!(hsv_of(&body, "hsvTransform"), hsv_of(&rim, "hsvTransform"));
}

#[test]
fn liquid_hsv_recolors_filtered_edges_before_tint_and_blend() {
    let atlas = crate::text::Atlas::new();
    let mut source = Sheet::solid("orb-sampler", 2, 1, 1, [0; 4]);
    source.rgba.copy_from_slice(&[230, 51, 26, 255, 77, 179, 51, 255]);
    let mut list = DrawList::new();
    list.quad_with_hsv(
        Tex::Sheet(Arc::new(source)),
        [0., 0., 2., 1.],
        [0., 0., 1., 1.],
        [1.; 4],
        Some([-0.3333, -0.05, -0.05]),
    );
    let mut out = [0; 4];
    draw::raster_straight_rgba(&list, &atlas, &mut out, 1, 1);
    // The 50/50 sample is recolored once. Precolored, quantized texels give [114,45,148,255].
    assert_eq!(out, [111, 42, 146, 255]);

    let mut source = Sheet::solid("orb-edge", 2, 1, 1, [0; 4]);
    source.rgba[..4].copy_from_slice(&[255, 0, 0, 255]);
    list.quads[0].tex = Tex::Sheet(Arc::new(source));
    list.quads[0].hsv = Some([0.3, 0., 0.]);
    list.quads[0].tint[3] = 0.5;
    let mut edge = [0; 4];
    draw::raster_straight_rgba(&list, &atlas, &mut edge, 1, 1);
    // RGB is half-intensity before rotation. Sample alpha 0.5 times tint alpha 0.5 gives 0.25.
    assert_eq!(edge, [6, 32, 0, 64]);
}

#[test]
fn liquid_rim_straight_rgba_filters_rgb_and_coverage_independently() {
    // The 1x1 quad takes a quarter of each source texel. Transparent red and green
    // carry RGB, and the two opaque texels carry blue. Both samplers produce alpha 0.5.
    let mut sprite = Sheet::solid("orb-sampler", 2, 2, 1, [0; 4]);
    sprite.rgba = [
        255, 0, 0, 0,   0, 0, 255, 255,
        0, 255, 0, 0,   0, 0, 255, 255,
    ].to_vec();
    let atlas = crate::text::Atlas::new();
    let mut list = DrawList::new();
    list.quad(Tex::Sheet(Arc::new(sprite)), [0., 0., 2., 2.], [0., 0., 1., 1.], [1.; 4]);

    let mut play = [0; 4];
    draw::raster_straight_rgba(&list, &atlas, &mut play, 1, 1);
    assert_eq!(play, [32, 32, 64, 128]);
    let mut legacy = [0; 4];
    draw::raster(&list, &atlas, &mut legacy, 1, 1);
    assert_eq!(legacy, [0, 0, 128, 128]);

    list.quads[0].tint[3] = 0.5;
    let mut tinted = [0; 4];
    draw::raster_straight_rgba(&list, &atlas, &mut tinted, 1, 1);
    assert_eq!(tinted, [16, 16, 32, 64]);
}

#[test]
fn potion_preview_draws_upper_band_before_solid_and_rim_with_retail_transparency_and_poison_hsv() {
    use crate::{assets::{Files, FONT_EXOCET, FONT_FORMAL}, jsonc::Profile};
    use serde_json::json;

    let layout = json!({
        "type": "HUDPanelHD", "name": "HUDPanel",
        "fields": { "anchor": { "x": 0.5, "y": 1.0 }, "rect": { "x": -1454, "y": -412, "width": 2952, "height": 764 } },
        "children": [
            {
                "type": "AttributeBallWidget", "name": "HealthBall",
                "fields": {
                    "rect": { "x": 294, "y": 65, "width": 348, "height": 350 },
                    "minLiquidHeight": 2,
                    "potionPreviewTransparency": 0.35,
                    "poisonHsvTransform": [0.3, 0.0, 0.0, 0.0]
                },
                "children": [
                    { "type": "AnimatedImageWidget", "name": "BallImage", "fields": { "filename": "ball", "fps": 24 } },
                    { "type": "ImageWidget", "name": "EdgeImage", "fields": { "rect": { "y": 3, "scale": 2.0 }, "filename": "edge" } }
                ]
            },
            {
                "type": "AttributeBallWidget", "name": "ManaBall",
                "fields": {
                    "rect": { "x": 2268, "y": 65, "width": 348, "height": 350 },
                    "potionPreviewTransparency": 0.5
                },
                "children": [
                    { "type": "AnimatedImageWidget", "name": "BallImage", "fields": { "filename": "ball", "fps": 20, "hsvTransform": [-0.3333, -0.05, -0.05, 0.0] } },
                    { "type": "ImageWidget", "name": "EdgeImage", "fields": { "rect": { "y": 3, "scale": 2.0 }, "filename": "edge", "hsvTransform": [-0.3333, -0.1, 0.0, 1.0] } }
                ]
            },
            { "type": "ImageWidget", "name": "Overlay", "fields": { "filename": "front_panel", "rect": { "x": 34 } } }
        ]
    });
    let reader = GameReader::new().expect("installed game files");
    let font_bytes = [FONT_EXOCET, FONT_FORMAL].map(|path| reader.read(path).unwrap()).to_vec();
    let assets = Assets::synthetic(Profile::default(), font_bytes, Default::default());
    assets.insert_layout(HUD_PANEL, layout.clone());
    assets.insert_sheet("ball", Sheet::solid("ball", 348, 350, 2, [220, 20, 20, 255]));
    assets.insert_sheet("edge", Sheet::solid("edge", 174, 20, 51, [255, 60, 60, 255]));
    assets.insert_sheet("front_panel", Sheet::solid("front_panel", 100, 100, 1, [0, 0, 0, 255]));
    let mut fonts = Fonts::new(&assets).unwrap();
    let input = Input::default();

    let mut render = |hud: &LowerHud<'_>| -> (DrawList, DrawList) {
        let mut st_c = UiState::default();
        let mut ui_c = Ui::new(&assets, &mut fonts, &input, &mut st_c, 1920, 1080);
        draw_lower_cached(&mut ui_c, hud);
        let (cached, _, _) = ui_c.finish();

        let mut st_u = UiState::default();
        let mut ui_u = Ui::new(&assets, &mut fonts, &input, &mut st_u, 1920, 1080);
        let panel = Panel::from_layout(&layout).unwrap();
        let o = panel.origin(ui_u.w, ui_u.h, ui_u.scale);
        draw_globe_liquids(&mut ui_u, &layout, o, hud.life, hud.mana, [hud.life_preview, hud.mana_preview], hud.poisoned);
        if let Some((s, r)) = front_panel(&ui_u, &layout, o) {
            ui_u.image_in(&s, 0, r, [1.; 4]);
        }
        let (uncached, _, _) = ui_u.finish();
        (cached, uncached)
    };

    // 1. Active healing + mana potions: preview draws before solid, rim, and front panel overlay.
    let hud_one = LowerHud {
        life: resource(40),
        mana: resource(25),
        life_preview: Some(0.80),
        mana_preview: Some(0.75),
        ..Default::default()
    };
    let (cached, uncached) = render(&hud_one);
    assert_eq!(cached.quads.len(), uncached.quads.len(), "cached and uncached emit identical quad counts");
    for (c, u) in cached.quads.iter().zip(&uncached.quads) {
        assert_eq!((c.src, c.dst, c.tint, c.hsv), (u.src, u.dst, u.tint, u.hsv));
    }
    // Health: [0]=preview (alpha 0.35), [1]=solid (alpha 1.0), [2]=rim; Mana: [3]=preview (0.5), [4]=solid, [5]=rim; [6]=overlay.
    assert_eq!(cached.quads.len(), 7);
    let hp_prev = &cached.quads[0];
    let hp_solid = &cached.quads[1];
    let hp_rim = &cached.quads[2];
    let mp_prev = &cached.quads[3];
    let mp_solid = &cached.quads[4];
    assert!((hp_prev.tint[3] - 0.35).abs() < 1e-6);
    assert_eq!(hp_solid.tint[3], 1.0);
    assert!((mp_prev.tint[3] - 0.5).abs() < 1e-6);
    assert_eq!(mp_solid.tint[3], 1.0);
    assert!(named(hp_prev, "ball") && named(hp_solid, "ball") && named(hp_rim, "edge"));
    // Preview sits directly above solid liquid with no gap or overlap.
    assert!(((hp_prev.dst[1] + hp_prev.dst[3]) - hp_solid.dst[1]).abs() < 1e-3);
    assert!((hp_prev.src[3] - 140.).abs() < 1e-3, "80% - 40% = 140 of 350 rows");
    assert!(((mp_prev.dst[1] + mp_prev.dst[3]) - mp_solid.dst[1]).abs() < 1e-3);
    assert!((mp_prev.src[3] - 175.).abs() < 1e-3, "75% - 25% = 175 of 350 rows");

    // 2. Second potion stacks and raises preview cap higher (e.g. 100%).
    let hud_two = LowerHud { life_preview: Some(1.0), ..hud_one };
    let (stacked, _) = render(&hud_two);
    assert!(stacked.quads[0].dst[1] < hp_prev.dst[1], "second potion raises top of pending band");
    assert!((stacked.quads[0].src[3] - 210.).abs() < 1e-3, "100% - 40% = 210 of 350 rows");

    // 3. Poisoned health orb applies poison HSV [0.3, 0, 0] to preview band, solid liquid, and rim.
    let hud_poison = LowerHud { poisoned: true, ..hud_one };
    let (poisoned, _) = render(&hud_poison);
    assert_eq!(poisoned.quads[0].hsv, Some([0.3, 0., 0.]));
    assert_eq!(poisoned.quads[1].hsv, Some([0.3, 0., 0.]));
    assert_eq!(poisoned.quads[2].hsv, Some([0.3, 0., 0.]));
    // Mana keeps its own blue HSV untouched.
    assert_eq!(poisoned.quads[3].hsv, Some([-0.3333, -0.05, -0.05]));
    assert_eq!(poisoned.quads[4].hsv, Some([-0.3333, -0.05, -0.05]));
    // Verify poisoned green liquid renders bright green (G >> R and G >> B).
    let sample_green = draw::hsv_sample([220. / 255., 20. / 255., 20. / 255., 1.0], [0.3, 0., 0.]);
    assert!(sample_green[1] > 0.8 && sample_green[1] > sample_green[0] * 2. && sample_green[2] < 0.15);

    // 4. Reconciliation: caught-up / lower preview emits no preview quad.
    let hud_caught_up = LowerHud { life: resource(80), mana: resource(100), life_preview: Some(0.80), mana_preview: Some(0.90), ..Default::default() };
    let (reconciled, _) = render(&hud_caught_up);
    assert_eq!(reconciled.quads.len(), 5, "only solid + rim per orb + overlay");

    // 5. Dead life orb (0%) suppresses health preview, while empty mana orb (0%) still shows mana potion preview.
    let hud_zero = LowerHud { life: resource(0), mana: resource(0), life_preview: Some(0.50), mana_preview: Some(0.60), ..Default::default() };
    let (zero, _) = render(&hud_zero);
    // Health emits rim only (frame 0 transparent); Mana emits preview (0..60%) + rim; plus overlay = 4 quads.
    assert_eq!(zero.quads.len(), 4);
    assert!(named(&zero.quads[0], "edge"));
    assert!(named(&zero.quads[1], "ball") && (zero.quads[1].tint[3] - 0.5).abs() < 1e-6);
    assert!((zero.quads[1].src[3] - 210.).abs() < 1e-3, "60% of 350 rows from bottom");
}

#[test]
fn classic_orbs_clip_hlthmana_vertically_use_poison_frame_and_draw_overlap_on_top() {
    use crate::assets::UiMode;
    let assets = Assets::load(Box::new(GameReader::new().expect("installed game files"))).unwrap();
    let mut fonts = Fonts::new(&assets).unwrap();
    let mode = UiMode::classic(Rect::new(0., 0., 800., 600.), UiMode::CLASSIC_REF_SIZE);
    let hlthmana = assets.sheet_for(mode, "PANEL/hlthmana").expect("hlthmana.dc6");
    let overlap = assets.sheet_for(mode, "PANEL/overlap").expect("overlap.dc6");
    let input = Input { cursor: [-1., -1.], ..Default::default() };

    let mut render = |poisoned: bool| -> DrawList {
        let mut st = UiState::default();
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 800, 600).with_mode(mode);
        let hud = LowerHud {
            life: resource(50),
            mana: resource(25),
            life_preview: Some(0.75),
            poisoned,
            ..Default::default()
        };
        let _ = draw_lower(&mut ui, &hud);
        ui.finish().0
    };

    let normal = render(false);
    let f0 = hlthmana.frame_rect(0);
    let f1 = hlthmana.frame_rect(1);
    let f2 = hlthmana.frame_rect(2);
    let ov0 = overlap.frame_uv(0);
    let ov1 = overlap.frame_uv(1);

    let orb_quads: Vec<_> = normal
        .quads
        .iter()
        .enumerate()
        .filter(|(_, q)| named(q, "hlthmana"))
        .collect();
    let ov_quads: Vec<_> = normal
        .quads
        .iter()
        .enumerate()
        .filter(|(_, q)| named(q, "overlap"))
        .collect();
    // Health preview + Health solid + Mana solid = 3 hlthmana quads; Left + Right = 2 overlap quads.
    assert_eq!((orb_quads.len(), ov_quads.len()), (3, 2));
    // Preview band: 50%..75% = 20 rows of 80 at frame 0.
    assert_eq!(orb_quads[0].1.src[0], f0[0] as f32);
    assert!((orb_quads[0].1.src[3] - 20.).abs() < 1e-3);
    assert!((orb_quads[0].1.tint[3] - 0.35).abs() < 1e-6);
    // Health solid: 50% = 40 rows of 80 at frame 0, drawn before overlap frame 0.
    assert_eq!(orb_quads[1].1.src, [f0[0] as f32, (f0[1] + 40) as f32, 80., 40.]);
    assert!(orb_quads[1].0 < ov_quads[0].0);
    assert_eq!(ov_quads[0].1.src, ov0);
    // Mana solid: 25% = 20 rows of 80 at frame 1, drawn before overlap frame 1.
    assert_eq!(orb_quads[2].1.src, [f1[0] as f32, (f1[1] + 60) as f32, 80., 20.]);
    assert!(orb_quads[2].0 < ov_quads[1].0);
    assert_eq!(ov_quads[1].1.src, ov1);

    // Poisoned health uses frame 2 (green) of PANEL/hlthmana while mana stays frame 1.
    let poisoned = render(true);
    let p_orbs: Vec<_> = poisoned.quads.iter().filter(|q| named(q, "hlthmana")).collect();
    assert_eq!(p_orbs[0].src[0], f2[0] as f32);
    assert_eq!(p_orbs[1].src[0], f2[0] as f32);
    assert_eq!(p_orbs[2].src[0], f1[0] as f32);
}

fn resource(current: u32) -> Resource {
    Resource { current: Some(current), maximum: NonZeroU32::new(100) }
}

fn named(quad: &Quad, name: &str) -> bool {
    matches!(&quad.tex, Tex::Sheet(sheet) if sheet.name.contains(name))
}

fn pixels(list: &DrawList, fonts: &Fonts) -> Vec<u8> {
    let mut px = [64, 64, 64, 255].repeat(1920 * 1080);
    draw::raster_straight_rgba(list, &fonts.atlas, &mut px, 1920, 1080);
    px
}

fn save(path: &Path, px: &[u8]) {
    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path).unwrap()), 1920, 1080);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(px).unwrap();
}

#[test]
#[ignore = "requires installed HUD layout, fonts and sprites"]
fn installed_liquid_rim_matches_width_alignment_and_glass_order() {
    let assets = Assets::load(Box::new(GameReader::new().expect("installed HUD assets"))).unwrap();
    let layout = assets.layout(HUD_PANEL);
    let [life_body, life_rim] = ["BallImage", "EdgeImage"].map(|child| {
        let node = widget(&layout, &["HealthBall", child]).unwrap();
        let resolved = assets.profile.resolve(&node["fields"]);
        assets.sheet(resolved["filename"].as_str().unwrap()).unwrap()
    });
    let mut fonts = Fonts::new(&assets).unwrap();
    let input = Input::default();
    let out = std::env::var_os("D2R_HUD_LIQUID_DUMP").map(std::path::PathBuf::from);
    if let Some(out) = &out {
        std::fs::create_dir_all(out).unwrap();
    }

    let cases = [
        ("reference", [75, 55], false, [(25, 70.), (45, 140.)]),
        ("mirrored", [25, 45], false, [(25, 245.), (45, 175.)]),
        ("equator", [50, 50], false, [(50, 158.), (50, 158.)]),
        ("near-poles", [1, 99], false, [(1, 329.), (1, -13.)]),
        ("empty-full", [0, 100], false, [(0, 333.), (0, -17.)]),
        ("overfull-empty", [125, 0], false, [(0, -17.), (0, 333.)]),
        ("poisoned", [75, 55], true, [(25, 70.), (45, 140.)]),
    ];
    let rim_name = "globe_hot_point";
    for (status, life_hsv) in [
        (None, None),
        (Some(false), None),
        (Some(true), Some([0.3, 0., 0.])),
        (Some(false), None),
    ] {
        let mut st = UiState::default();
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
        draw_orbs_with_poison(&mut ui, resource(75), resource(55), status);
        let (list, _, _) = ui.finish();
        assert_eq!(list.quads.iter().map(|q| q.hsv).collect::<Vec<_>>(), [
            life_hsv, life_hsv, Some([-0.3333, -0.05, -0.05]),
            Some([-0.3333, -0.10, 0.]), None, None,
        ], "ordinary Play poison {status:?}");
    }
    for (name, fills, poisoned, expected) in cases {
        let mut st = UiState::default();
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
        draw_lower(&mut ui, &LowerHud {
            life: resource(fills[0]), mana: resource(fills[1]), poisoned, ..Default::default()
        });
        let (mut list, _, _) = ui.finish();
        let overlay = list.quads.iter().position(|q| named(q, "front_panel")).unwrap();
        assert_eq!(list.quads[overlay].hsv, None);
        for (side, (frame, edge_y)) in expected.into_iter().enumerate() {
            let [left, top] = [380. + side as f32 * 987., 906.5];
            let on_side = |q: &Quad| (q.dst[0] - left).abs() < 0.01;
            let ball = list.quads.iter().find(|q| named(q, "globe_health_man_idle") && on_side(q));
            let (index, q) = list.quads.iter().enumerate().find(|(_, q)| named(q, rim_name) && on_side(q)).unwrap();
            assert_eq!(ball.is_some(), fills[side] > 0, "{name} ball {side}");
            let [body_hsv, rim_hsv] = match (side, poisoned) {
                (0, false) => [None, None],
                (0, true) => [Some([0.3, 0., 0.]); 2],
                _ => [Some([-0.3333, -0.05, -0.05]), Some([-0.3333, -0.10, 0.])],
            };
            for (quad, source, hsv) in [(ball, &life_body, body_hsv), (Some(q), &life_rim, rim_hsv)] {
                if let Some(quad) = quad {
                    let Tex::Sheet(sprite) = &quad.tex else { unreachable!() };
                    assert!(Arc::ptr_eq(sprite, source), "{name} side {side}");
                    assert_eq!(quad.hsv, hsv, "{name} side {side}");
                }
            }
            let Tex::Sheet(sheet) = &q.tex else { unreachable!() };
            assert_eq!((sheet.frame_w, sheet.h, sheet.frames), (174, 20, 51));
            assert_eq!(q.src, [(frame * sheet.stride) as f32, 0., 174., 20.], "{name} side {side}");
            assert_eq!(q.dst, [left, top + 0.5 * edge_y, 174., 20.], "{name} side {side}");
            assert!(index < overlay);
            if side == 0 && name == "reference" {
                let alpha = |frame: usize, col: usize, row: usize| {
                    sheet.rgba[(row * sheet.strip_w as usize + frame * sheet.stride as usize + col) * 4 + 3]
                };
                let width = |frame| (0..174).filter(|&col| alpha(frame, col, 9) > 12).count();
                assert!((0..20).all(|y| (0..174).all(|x| alpha(0, x, y) == 0)));
                assert!(width(1) < width(25) && width(25) < width(45) && width(45) < width(50));
                assert!(alpha(25, 20, 9) < alpha(25, 87, 9));
            }
        }
        let rgba = pixels(&list, &fonts);
        if let Some(out) = &out {
            save(&out.join(format!("{name}-1920x1080.png")), &rgba);
        }
        if matches!(name, "reference" | "poisoned") {
            // Frame zero is transparent, so dropping only those quads reproduces the old raster.
            list.quads.retain(|q| !named(q, rim_name));
            let old = pixels(&list, &fonts);
            let channel = |px: &[u8], x: usize, y: usize, c: usize| px[(y * 1920 + x) * 4 + c] as i32;
            let life_channel = usize::from(poisoned);
            assert!(channel(&rgba, 467, 951, life_channel) > channel(&old, 467, 951, life_channel) + 10);
            assert!(channel(&rgba, 1454, 986, 2) > channel(&old, 1454, 986, 2) + 10);
            // Outside the chord and at the glass highlights, the original output is preserved.
            for (x, y) in [(380, 951), (496, 965), (1480, 957)] {
                let i = (y * 1920 + x) * 4;
                assert_eq!(rgba[i..i + 4], old[i..i + 4], "{name} at {x},{y}");
            }
            if name == "reference" {
                let mut st = UiState::default();
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
                crate::playtest_hud::draw_orbs(&mut ui, resource(fills[0]), resource(fills[1]));
                let (orbs, _, _) = ui.finish();
                assert_eq!(orbs.quads.len(), 6);
                assert_eq!((orbs.quads[4].dst, orbs.quads[5].dst),
                           ([250., 874., 330., 207.5], [1344., 874., 317., 207.5]));
                let orb_rgba = pixels(&orbs, &fonts);
                for (left, right) in [(250, 580), (1344, 1661)] {
                    for y in 874..1080 {
                        let row = (y * 1920 + left) * 4..(y * 1920 + right) * 4;
                        assert!(orb_rgba[row.clone()].iter().zip(&rgba[row]).all(|(a, b)| a.abs_diff(*b) <= 1), "orb-only wing at {left},{y}");
                    }
                }
                let center = (1030 * 1920 + 1000) * 4;
                assert_eq!(&orb_rgba[center..center + 4], &[64, 64, 64, 255]);
                if let Some(out) = &out {
                    save(&out.join("baseline-frame0-1920x1080.png"), &old);
                    save(&out.join("orbs-only-1920x1080.png"), &orb_rgba);
                }
            }
        }
    }
}
