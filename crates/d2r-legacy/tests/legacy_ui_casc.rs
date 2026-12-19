//! Installed D2R CASC integration tests for classic legacy 2D UI `.dc6`
//! sprites (including 3-byte padded frames), Act/`units` palettes, and all 12
//! classic Latin bitmap fonts (`.tbl` + `.dc6`).
//!
//! Run on the Windows host with installed game files via:
//! `d2.py host-test <job> --only legacy_ui_casc -- --ignored`

use d2r_assets::gamefiles;
use d2r_legacy::dc6::Dc6;
use d2r_legacy::palette::Palette;
use d2r_legacy::ui_font::{ClassicBitmapFont, ClassicFontId, ClassicTextColor};

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_decode_padded_classic_ui_dc6_zero_overruns() {
    let gf = gamefiles::require();
    let padded_cases: &[(&str, usize, bool)] = &[
        ("data/global/ui/panel/buysellbtn.dc6", 25, true),
        ("data/global/ui/panel/buyselltabs.dc6", 16, true),
        ("data/global/ui/panel/expandedstash.dc6", 4, true),
        ("data/global/ui/panel/additionalstash.dc6", 4, true),
        ("data/global/ui/panel/refreshbtn.dc6", 2, true),
        ("data/global/ui/menu/boxpieces.dc6", 22, true),
        // Skill tree overlay pages include legitimately transparent quadrants where no tree arrows sit.
        ("data/global/ui/spells/skltree_d_back.dc6", 16, false),
    ];

    for &(path, expected_frames, require_all_non_empty) in padded_cases {
        let bytes = gf
            .read(path)
            .unwrap_or_else(|e| panic!("read {path}: {}", e.0));
        let dc6 = Dc6::parse_strict(&bytes)
            .unwrap_or_else(|e| panic!("strict DC6 parse failed for {path}: {e}"));
        assert_eq!(
            dc6.frames.len(),
            expected_frames,
            "unexpected frame count for {path}"
        );
        let mut non_empty = 0usize;
        for (i, frame) in dc6.frames.iter().enumerate() {
            assert!(
                frame.width > 0 && frame.height > 0,
                "{path} frame {i} has empty dimensions {}x{}",
                frame.width,
                frame.height
            );
            if frame.pixels.iter().any(|&p| p != 0) {
                non_empty += 1;
            } else if require_all_non_empty {
                panic!("{path} frame {i} decoded entirely transparent");
            }
        }
        assert!(
            non_empty > 0,
            "{path} decoded with zero visible frames"
        );
    }
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_decode_all_classic_hud_panels_skills_and_cursors() {
    let gf = gamefiles::require();
    let required_dc6: &[(&str, usize)] = &[
        // HUD & Mini-Panel
        ("data/global/ui/panel/800ctrlpnl7.dc6", 7),
        ("data/global/ui/panel/ctrlpnl7.dc6", 6),
        ("data/global/ui/panel/hlthmana.dc6", 4),
        ("data/global/ui/panel/overlap.dc6", 2),
        ("data/global/ui/panel/runbutton.dc6", 4),
        ("data/global/ui/panel/menubutton.dc6", 4),
        ("data/global/ui/panel/ctrlpnl_popbelt.dc6", 1),
        ("data/global/ui/panel/minipanel.dc6", 1),
        ("data/global/ui/panel/minipanel_s.dc6", 1),
        ("data/global/ui/panel/minipanel_9.dc6", 1),
        ("data/global/ui/panel/minipanelbtn.dc6", 18),
        ("data/global/ui/panel/mp_greybtn.dc6", 18),
        ("data/global/ui/panel/level.dc6", 3),
        ("data/global/ui/panel/levelsocket.dc6", 1),
        ("data/global/ui/panel/duroicon.dc6", 33),
        // Skill Icons
        ("data/global/ui/spells/amskillicon.dc6", 60),
        ("data/global/ui/spells/soskillicon.dc6", 60),
        ("data/global/ui/spells/neskillicon.dc6", 60),
        ("data/global/ui/spells/paskillicon.dc6", 60),
        ("data/global/ui/spells/baskillicon.dc6", 156),
        ("data/global/ui/spells/drskillicon.dc6", 60),
        ("data/global/ui/spells/asskillicon.dc6", 60),
        ("data/global/ui/spells/waskillicon.dc6", 60),
        ("data/global/ui/spells/skillicon.dc6", 24),
        // Borders & Side Panels
        ("data/global/ui/panel/800borderframe.dc6", 10),
        ("data/global/ui/panel/invchar6.dc6", 8),
        ("data/global/ui/panel/invchar.dc6", 8),
        ("data/global/ui/panel/invchar6tab.dc6", 2),
        ("data/global/ui/panel/goldcoinbtn.dc6", 2),
        ("data/global/ui/panel/gemsocket.dc6", 1),
        ("data/global/ui/panel/skillpoints.dc6", 1),
        ("data/global/ui/panel/inv_armor.dc6", 1),
        ("data/global/ui/panel/inv_belt.dc6", 1),
        ("data/global/ui/panel/inv_boots.dc6", 1),
        ("data/global/ui/panel/inv_helm_glove.dc6", 2),
        ("data/global/ui/panel/inv_ring_amulet.dc6", 2),
        ("data/global/ui/panel/inv_weapons.dc6", 1),
        ("data/global/ui/spells/skltree_a_back.dc6", 16),
        ("data/global/ui/spells/skltree_s_back.dc6", 16),
        ("data/global/ui/spells/skltree_n_back.dc6", 16),
        ("data/global/ui/spells/skltree_p_back.dc6", 16),
        ("data/global/ui/spells/skltree_b_back.dc6", 16),
        ("data/global/ui/spells/skltree_d_back.dc6", 16),
        ("data/global/ui/spells/skltree_i_back.dc6", 16),
        ("data/global/ui/spells/skltree_w_back.dc6", 16),
        ("data/global/ui/menu/questbackground.dc6", 4),
        ("data/global/ui/menu/expquesttabs.dc6", 10),
        ("data/global/ui/menu/questtabs.dc6", 8),
        ("data/global/ui/menu/questdone.dc6", 1),
        ("data/global/ui/menu/questsockets.dc6", 1),
        ("data/global/ui/menu/questlast.dc6", 1),
        ("data/global/ui/menu/a1q1.dc6", 27),
        ("data/global/ui/menu/a5q6.dc6", 27),
        ("data/global/ui/menu/waygatebackground.dc6", 4),
        ("data/global/ui/menu/expwaygatetabs.dc6", 10),
        ("data/global/ui/menu/waygatetabs.dc6", 8),
        ("data/global/ui/menu/waygateicons.dc6", 5),
        ("data/global/ui/menu/party.dc6", 4),
        ("data/global/ui/menu/partybuttons.dc6", 2),
        ("data/global/ui/menu/partyboxes.dc6", 18),
        ("data/global/ui/menu/partybar.dc6", 2),
        ("data/global/ui/panel/tradestash.dc6", 4),
        ("data/global/ui/panel/bank.dc6", 4),
        ("data/global/ui/panel/buysell.dc6", 4),
        ("data/global/ui/panel/supertransmogrifier.dc6", 4),
        ("data/global/ui/panel/miniconvert.dc6", 2),
        ("data/global/ui/menu/horadric.dc6", 31),
        ("data/global/ui/panel/trade.dc6", 4),
        ("data/global/ui/panel/npcinv.dc6", 4),
        ("data/global/ui/menu/dialogbackground.dc6", 1),
        ("data/global/ui/menu/spinner.dc6", 4),
        // Pause, Options Widgets, Cursors, Classic Item Icons
        ("data/global/ui/cursor/pentspin.dc6", 8),
        ("data/global/ui/cursor/pentspn2.dc6", 8),
        ("data/global/ui/widgets/optbar.dc6", 2),
        ("data/global/ui/widgets/optbarc.dc6", 2),
        ("data/global/ui/widgets/optskull.dc6", 1),
        ("data/global/ui/cursor/protate.dc6", 8),
        ("data/global/ui/cursor/ohand.dc6", 8),
        ("data/global/ui/cursor/orotate.dc6", 8),
        ("data/global/ui/cursor/ppress.dc6", 8),
        ("data/global/ui/cursor/gaunt.dc6", 1),
        ("data/global/ui/cursor/buysell.dc6", 10),
        ("data/global/items/invcap.dc6", 1),
        ("data/global/items/invhp1.dc6", 1),
        ("data/global/items/invmp1.dc6", 1),
    ];

    for &(path, min_frames) in required_dc6 {
        let bytes = gf
            .read(path)
            .unwrap_or_else(|e| panic!("read {path}: {}", e.0));
        let dc6 = Dc6::parse_strict(&bytes)
            .unwrap_or_else(|e| panic!("strict DC6 parse failed for {path}: {e}"));
        assert!(
            dc6.frames.len() >= min_frames,
            "{path}: expected at least {min_frames} frames, got {}",
            dc6.frames.len()
        );
        assert!(
            dc6.frames.iter().any(|f| f.pixels.iter().any(|&p| p != 0)),
            "{path}: all frames decoded empty"
        );
    }
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_decode_all_classic_bitmap_fonts_and_tbl_metrics() {
    let gf = gamefiles::require();
    let pal_bytes = gf
        .read("data/global/palette/units/pal.dat")
        .expect("read units/pal.dat");
    let pal = Palette::parse_dat(&pal_bytes).expect("parse units/pal.dat");

    for id in ClassicFontId::ALL {
        let tbl_path = id.tbl_path();
        let dc6_path = id.dc6_path();
        let tbl_bytes = gf
            .read(&tbl_path)
            .unwrap_or_else(|e| panic!("read {tbl_path}: {}", e.0));
        let dc6_bytes = gf
            .read(&dc6_path)
            .unwrap_or_else(|e| panic!("read {dc6_path}: {}", e.0));

        // Verify strict DC6 decoding on every glyph frame as well as .tbl metrics.
        let _strict_dc6 = Dc6::parse_strict(&dc6_bytes)
            .unwrap_or_else(|e| panic!("strict DC6 parse failed for {dc6_path}: {e}"));
        let font = ClassicBitmapFont::parse(&tbl_bytes, &dc6_bytes)
            .unwrap_or_else(|e| panic!("font parse failed for {}: {e}", id.stem()));

        assert_eq!(font.table.glyphs.len(), 256, "{} tbl record count", id.stem());
        assert_eq!(font.dc6.frames.len(), 256, "{} dc6 frame count", id.stem());
        assert!(font.line_height() >= 6, "{} line height", id.stem());

        for ch in ['A', 'Z', '0', '9'] {
            let adv = font.glyph_advance(ch);
            assert!(adv > 0, "{} char '{ch}' has zero advance", id.stem());
            let (_m, _idx, frame) = font
                .glyph_frame(ch)
                .unwrap_or_else(|| panic!("{} missing glyph frame for '{ch}'", id.stem()));
            assert!(
                frame.width > 0 && frame.height > 0 && frame.pixels.iter().any(|&p| p != 0),
                "{} char '{ch}' frame is empty",
                id.stem()
            );
        }

        let (plain_w, plain_h) = font.measure_line("DIABLO II");
        let (colored_w, colored_h) = font.measure_line("\u{00ff}c4DIABLO \u{00ff}c0II");
        assert!(plain_w > 20 && plain_h > 0, "{} measure_line", id.stem());
        assert_eq!((plain_w, plain_h), (colored_w, colored_h));

        let peak = font.peak_luminance(&pal);
        assert!(peak > 0, "{} peak luminance is zero under units/pal.dat", id.stem());

        let mut rgba = vec![0u8; (plain_w as usize + 16) * (plain_h as usize + 8) * 4];
        font.draw_line_rgba(
            &pal,
            "\u{00ff}c4DIABLO",
            ClassicTextColor::White,
            &mut rgba,
            plain_w + 16,
            plain_h + 8,
            2,
            2,
        );
        let opaque_pixels = rgba.chunks_exact(4).filter(|px| px[3] > 0).count();
        assert!(
            opaque_pixels > 0,
            "{} draw_line_rgba produced no visible pixels",
            id.stem()
        );
    }
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_verify_act_palettes_match_units_on_ui_indices() {
    let gf = gamefiles::require();
    let units = Palette::parse_dat(
        &gf.read("data/global/palette/units/pal.dat")
            .expect("read units/pal.dat"),
    )
    .expect("parse units/pal.dat");

    for act in 1..=5u8 {
        let path = format!("data/global/palette/act{act}/pal.dat");
        let act_pal =
            Palette::parse_dat(&gf.read(&path).unwrap_or_else(|e| panic!("read {path}: {}", e.0)))
                .unwrap_or_else(|e| panic!("parse {path}: {e}"));
        assert_eq!(
            &units.colors[..=224],
            &act_pal.colors[..=224],
            "{path} differs from units/pal.dat in UI index range 0..=224"
        );
    }
}
