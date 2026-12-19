//! ui CPU tests on the installed game files (layouts, sprites, fonts): layout maths, hit testing,
//! slider / spinner steps, pause menu routing. Skipped (with a line) when no game files are reachable
//! (CascLib: `D2R_CASCLIB` or next to the test exe; game: `D2R_GAME` or the default install).
use d2r_ui::assets::{Assets, Face, GameReader};
use d2r_ui::draw::{Rect, Tex};
use d2r_ui::overlay::{Overlay, Screen, VK_DOWN, VK_ESCAPE, VK_RETURN};
use d2r_ui::text::{Fonts, Style};
use d2r_ui::ui::{Input, NumberParts, Ui, UiState};

fn assets() -> Assets {
    GameReader::new().and_then(|r| Assets::load(Box::new(r))).unwrap_or_else(|e| panic!("the installed game files: {e}"))
}

fn frame(cursor: [f32; 2], down: bool, pressed: bool, released: bool) -> Input {
    Input { cursor, down, pressed, released, wheel: 0, dt: 1. / 60. }
}

#[test]
fn scale_and_anchors_follow_the_output_height() {
    let a = assets();
    let mut fonts = Fonts::new(&a).expect("fonts");
    let mut st = UiState::default();
    let inp = Input::default();
    for (w, h) in [(1920u32, 1080u32), (3840, 2160), (2560, 1440)] {
        let ui = Ui::new(&a, &mut fonts, &inp, &mut st, w, h);
        assert_eq!(ui.scale, h as f32 / 2160.);
        assert_eq!(ui.px(2160.), h as f32);
        let p = ui.anchored([0.5, 0.5], [100., -200.]);
        assert_eq!(p, [w as f32 * 0.5 + 100. * ui.scale, h as f32 * 0.5 - 200. * ui.scale]);
    }
}

#[test]
fn slider_arrows_step_by_the_increment_and_drag_snaps_and_clamps() {
    let a = assets();
    let mut fonts = Fonts::new(&a).expect("fonts");
    let mut st = UiState::default();
    let r = Rect::new(800., 300., 309.5, 36.); // slider rect at 1080p (619 x 72 layout units)
    let mut v = 50;
    // right arrow: press, then release over it -> one step of `increment` 5
    let parts = {
        let inp = Input::default();
        let ui = Ui::new(&a, &mut fonts, &inp, &mut st, 1920, 1080);
        d2r_ui::options::slider_parts(&ui)
    };
    let right_at = [r.x + parts.right_off[0] * 0.5 + 4., r.y + parts.right_off[1] * 0.5 + 4.];
    for (down, pressed, released) in [(true, true, false), (false, false, true)] {
        let inp = frame(right_at, down, pressed, released);
        let mut ui = Ui::new(&a, &mut fonts, &inp, &mut st, 1920, 1080);
        ui.slider("t/s", &parts, r, &mut v, [0, 100], 5, true);
    }
    assert_eq!(v, 55, "one press of the right arrow = +increment");
    // drag the track far right -> clamps at 100; at 41 % of the span -> snaps to a multiple of 5
    for x in [r.right() + 500., r.x + 0.41 * r.w] {
        for (down, pressed, released) in [(true, true, false), (true, false, false), (false, false, true)] {
            let inp = frame([x, r.y + r.h * 0.5], down, pressed, released);
            let mut ui = Ui::new(&a, &mut fonts, &inp, &mut st, 1920, 1080);
            ui.slider("t/s", &parts, r, &mut v, [0, 100], 5, true);
        }
        assert!((0..=100).contains(&v) && v % 5 == 0, "v {v}");
    }
}

#[test]
fn number_field_steps_by_one_within_its_range() {
    let a = assets();
    let mut fonts = Fonts::new(&a).expect("fonts");
    let mut st = UiState::default();
    // NumericInputTextBoxWidget (onlinegameoptionspanelhd.json, SOURCE): slot 121 x 72, up (69,-5), down (69,22)
    let p = NumberParts {
        background: "Lobby\\CreateGame\\NumberCounterSlot".into(),
        background_off: [0., 0.],
        up: "FrontEnd\\HD\\Final\\FrontEnd_ScrollUpBtn".into(),
        up_off: [69., -5.],
        down: "FrontEnd\\HD\\Final\\FrontEnd_ScrollDownBtn".into(),
        down_off: [69., 22.],
        repeat_s: 0.1,
        style: Style::new(Face::Exocet, 26., [1.; 4]),
    };
    let r = Rect::new(400., 400., 60.5, 36.);
    let up = [r.x + 69. * 0.5 + 3., r.y - 5. * 0.5 + 3.];
    let mut v = 7;
    for _ in 0..3 {
        for (down, pressed, released) in [(true, true, false), (false, false, true)] {
            let inp = frame(up, down, pressed, released);
            let mut ui = Ui::new(&a, &mut fonts, &inp, &mut st, 1920, 1080);
            ui.number("t/n", &p, r, &mut v, [1, 8], true);
        }
    }
    assert_eq!(v, 8, "max player count stops at 8");
}

#[test]
fn pause_menu_esc_toggles_and_a_click_on_options_opens_the_window() {
    let a = assets();
    let mut ov = Overlay::from_assets(a, None).expect("overlay");
    assert!(!ov.paused());
    assert!(ov.key(VK_ESCAPE));
    assert_eq!(ov.screen, Screen::Pause);
    assert!(ov.paused(), "the game is frozen while the menu is open");
    // the first frame lays the menu out; the Options button is the first row (centre x 960 at 1080p)
    let mut opt = None;
    for y in (300..700).step_by(5) {
        let fo = ov.frame(&frame([960., y as f32], false, false, false), 1920, 1080);
        let _ = fo;
        // probe: press + release at y; the first y that opens the options window is the Options row
        ov.frame(&frame([960., y as f32], true, true, false), 1920, 1080);
        ov.frame(&frame([960., y as f32], false, false, true), 1920, 1080);
        if ov.screen == Screen::Options {
            opt = Some(y);
            break;
        }
        if ov.screen != Screen::Pause || ov.quit_requested() {
            panic!("y {y}: a row above Options answered first ({:?}, quit {})", ov.screen, ov.quit_requested());
        }
    }
    let y = opt.expect("Options row found");
    // pauselayouthd.json: table anchored at y 0.5 + rect y, rows 140 high (SOURCE); at 1080p the
    // Options row lies in the upper half of the screen, below the "Paused" title (y 628 / 2 = 314)
    assert!((314..540).contains(&y), "Options row at y {y}");
    // Esc in the options window returns to the pause menu, Esc again closes it
    ov.key(VK_ESCAPE);
    assert_eq!(ov.screen, Screen::Pause);
    ov.key(VK_ESCAPE);
    assert_eq!(ov.screen, Screen::Closed);
}

#[test]
fn pause_divider_uses_the_garden_sprite_and_leaves_focus_and_clicks_on_the_buttons() {
    let a = assets();
    let mut ov = Overlay::from_assets(a, None).expect("overlay");
    ov.open(Screen::Pause);

    let out = ov.frame(&Input::default(), 1920, 1080);
    let pause_quads: Vec<_> = out.list.quads.iter().filter_map(|q| match &q.tex {
        Tex::Sheet(s) if s.name.ends_with("/pausebutton.sprite") || s.name.ends_with("/divider_medium.sprite") => {
            Some((s.name.as_str(), q.dst))
        }
        _ => None,
    }).collect();
    assert_eq!(pause_quads.len(), 5);
    assert!(pause_quads[3].0.ends_with("/divider_medium.sprite"));
    assert_eq!(pause_quads[3].1, [754.5, 584.5, 411., 8.]);
    assert_eq!(pause_quads[2].1, [795.5, 514.75, 329., 60.5]);
    assert_eq!(pause_quads[4].1, [795.5, 602.25, 329., 60.5]);

    // The original Return to Game focus survives a click on the divider.
    ov.frame(&frame([960., 588.5], true, true, false), 1920, 1080);
    ov.frame(&frame([960., 588.5], false, false, true), 1920, 1080);
    assert_eq!(ov.screen, Screen::Pause);
    ov.key(VK_RETURN);
    ov.frame(&Input::default(), 1920, 1080);
    assert_eq!(ov.screen, Screen::Closed);

    ov.open(Screen::Pause);
    ov.key(VK_DOWN);
    ov.key(VK_RETURN);
    ov.frame(&Input::default(), 1920, 1080);
    assert_eq!(ov.screen, Screen::Bestiary);

    ov.open(Screen::Pause);
    // Leaving the Bestiary drops the pointer state until a frame with the button up (Round 65 clean close).
    // The click comes after that frame, as real input does.
    ov.frame(&Input::default(), 1920, 1080);
    ov.frame(&frame([960., 632.5], true, true, false), 1920, 1080);
    ov.frame(&frame([960., 632.5], false, false, true), 1920, 1080);
    assert_eq!(ov.screen, Screen::Bestiary);
}

#[test]
fn options_window_frame_is_the_sprite_unchanged() {
    let a = assets();
    let mut fonts = Fonts::new(&a).expect("fonts");
    let mut st = UiState::default();
    let inp = Input::default();
    // at 2160 output lines one layout unit = one pixel: one quad of the whole frame, 1950 x 1635
    let mut ui = Ui::new(&a, &mut fonts, &inp, &mut st, 3840, 2160);
    let s = ui.sheet(d2r_ui::ui::WINDOW_SHEET).expect("options background sprite");
    let (sw, sh) = (s.frame_w, s.h);
    assert_eq!((sw, sh), (1950, 1635), "FrontEndOptionsBG size");
    let f0 = s.frame_rect(0);
    let (ox, oy) = (100u32, 50u32);
    let r = ui.window([ox as f32, oy as f32]);
    assert_eq!((r.w, r.h), (sw as f32, sh as f32));
    let (list, _, _) = ui.finish();
    assert_eq!(list.quads.len(), 1, "one quad");
    assert_eq!(list.quads[0].src, [f0[0] as f32, f0[1] as f32, f0[2] as f32, f0[3] as f32]);
    // rasterized onto an empty target: every pixel is the decoded sprite texel (alpha equal, colour
    // = texel colour x alpha, the CPU rasterizer's blend onto transparent black)
    let (w, h) = (3840u32, 2160u32);
    let mut px = vec![0u8; (w * h * 4) as usize];
    d2r_ui::draw::raster(&list, &fonts.atlas, &mut px, w, h);
    let mut bad = 0usize;
    for y in 0..sh {
        for x in 0..sw {
            let so = (((f0[1] + y) * s.strip_w + f0[0] + x) * 4) as usize;
            let t = &s.rgba[so..so + 4];
            let o = (((oy + y) * w + ox + x) * 4) as usize;
            let g = &px[o..o + 4];
            let want = [0, 1, 2].map(|c| (t[c] as f32 * t[3] as f32 / 255.).round() as u8);
            if g[3] != t[3] || (t[3] > 0 && (0..3).any(|c| g[c] != want[c])) {
                bad += 1;
            }
        }
    }
    assert_eq!(bad, 0, "pixels differing from the decoded sprite");
    // 1080 lines: the same single quad at half size (output scale only)
    let mut ui = Ui::new(&a, &mut fonts, &inp, &mut st, 1920, 1080);
    let r = ui.window([10., 10.]);
    assert_eq!((r.w, r.h), (975., 817.5));
    assert_eq!(ui.finish().0.quads.len(), 1);
}

/// An entry this machine cannot open (here the third) can never be chosen with the arrows.
#[test]
fn carousel_arrows_never_choose_a_disabled_entry() {
    let a = assets();
    let mut fonts = Fonts::new(&a).expect("fonts");
    let mut st = UiState::default();
    let p = d2r_ui::ui::SelectorParts {
        left: "PauseMenu/LeftArrow".into(),
        right: "PauseMenu/RightArrow".into(),
        style: Style::new(Face::Exocet, 26., [1.; 4]),
        enabled_color: [1.; 4],
        disabled_color: [0.4, 0.4, 0.4, 1.],
    };
    let r = Rect::new(900., 300., 298., 36.); // OptionsCarouselRect 596 x 72 at 1080p
    let labels: Vec<String> = ["Auto", "CPU (x264 / x265)", "GPU (NVENC)"].iter().map(|s| s.to_string()).collect();
    let allowed = [true, true, false];
    let arrow = {
        let inp = Input::default();
        let ui = Ui::new(&a, &mut fonts, &inp, &mut st, 1920, 1080);
        ui.sheet_px(&p.left)
    };
    let left_at = [r.x + arrow[0] * 0.5, r.y + r.h * 0.5];
    let right_at = [r.right() - arrow[0] * 0.5, r.y + r.h * 0.5];
    let mut click = |at: [f32; 2], index: &mut usize| {
        for (down, pressed, released) in [(false, false, false), (true, true, false), (false, false, true)] {
            let inp = frame(at, down, pressed, released);
            let mut ui = Ui::new(&a, &mut fonts, &inp, &mut st, 1920, 1080);
            ui.carousel("t/c", &p, r, index, &labels, &allowed, false, true);
        }
    };
    let mut i = 1;
    click(right_at, &mut i);
    assert_eq!(i, 1, "GPU (NVENC) is disabled: the right arrow does nothing");
    click(left_at, &mut i);
    assert_eq!(i, 0);
    click(right_at, &mut i);
    assert_eq!(i, 1);
}

/// AO check: Video page, wheel 13 notches down at (1100, 600), then a
/// click on the AO carousel's left arrow at (1072, 398) at 1080p; the store value must step from the default.
#[test]
fn video_page_ao_arrow_click_steps_the_store() {
    use d2r_ui::options::store::video::ids::AMBIENT_OCCLUSION;
    let a = assets();
    let mut ov = Overlay::from_assets(a, None).expect("overlay");
    ov.open(Screen::Pause);
    ov.open(Screen::Options);
    ov.options.tab = 1;
    let before = ov.options.store.read().unwrap().get(AMBIENT_OCCLUSION);
    let target = video_row_decrement(&mut ov, "Row AmbientOcclusionQuality");
    ov.frame(&frame(target, true, true, false), 1920, 1080);
    ov.frame(&frame(target, false, false, true), 1920, 1080);
    let after = ov.options.store.read().unwrap().get(AMBIENT_OCCLUSION);
    assert_ne!(before, after, "AO stays {before}");
}

#[test]
fn quality_rows_change_the_saved_tiers() {
    use d2r_ui::options::store::video::ids;
    for (row, id, next_start, tiers) in [
        ("Row TextureQuality", ids::TEXTURE_QUALITY, true, &["high", "medium", "low", "low"][..]),
        ("Row TextureAnisotropy", ids::TEXTURE_ANISOTROPY, true, &["8x", "4x", "2x", "1x", "1x"][..]),
        ("Row CharacterDetail", ids::CHARACTER_DETAIL, true, &["high", "medium", "low", "low"][..]),
        ("Row EnvironmentDetail", ids::ENVIRONMENT_DETAIL, true, &["high", "medium", "low", "low"][..]),
        ("Row TransparencyQuality", ids::TRANSPARENCY_QUALITY, true, &["very-high", "high", "high"][..]),
        ("Row VfxQuality", ids::VFX_QUALITY, true, &["very-high", "high", "medium", "low", "low"][..]),
        ("Row VfxLightingQuality", ids::VFX_LIGHTING_QUALITY, false, &["high", "medium", "low", "low"][..]),
    ] {
        let assets = assets();
        let mut ov = Overlay::from_assets(assets, None).expect("overlay");
        ov.open(Screen::Pause);
        ov.open(Screen::Options);
        ov.options.tab = 1;
        let target = video_row_decrement(&mut ov, row);
        let expected_note = next_start.then_some("applies at the next start");
        assert!(
            ov.options.listed.iter().any(|(name, note)| name == row && note.as_deref() == expected_note),
            "{row}: expected note {expected_note:?}, listed {:?}",
            ov.options.listed
        );
        for &tier in tiers {
            ov.frame(&frame(target, true, true, false), 1920, 1080);
            ov.frame(&frame(target, false, false, true), 1920, 1080);
            assert_eq!(ov.options.store.read().unwrap().get(id).as_str(), Some(tier), "{row}");
        }
    }
}

fn video_row_decrement(ov: &mut Overlay, row_name: &str) -> [f32; 2] {
    use d2r_ui::{jsonc::{num, rect_of}, options::panel_rect};
    let neutral = frame([-1., -1.], false, false, false);
    ov.frame(&neutral, 1920, 1080);
    let row = ov.options.listed.iter().position(|(name, _)| name == row_name).unwrap();
    let (target, panel, ticks) = {
        let mut fonts = Fonts::new(&ov.assets).unwrap();
        let mut state = UiState::default();
        let ui = Ui::new(&ov.assets, &mut fonts, &neutral, &mut state, 1920, 1080);
        let panel = panel_rect(&ui);
        let col = |name, default| ui.px(num(ui.assets.var(name).get("width")).unwrap_or(default));
        let width = ui.px(rect_of(Some(&ui.assets.var("OptionsCarouselRect"))).w);
        let parts = d2r_ui::options::slider_parts(&ui);
        let arrow = ui.sheet_px(&parts.left)[0];
        let x = panel.x + col("OptionsTableColumn1", 1000.) + (col("OptionsTableColumn2", 700.) - width + arrow) * 0.5;
        let h = ui.px(num(Some(&ui.assets.var("OptionsTableRowHeight"))).unwrap_or(100.));
        let field = ui.assets.fields("videooptionspanel_hd.json", "ScrollController");
        let notch = ui.px(num(field.get("wheelScrollAmount")).unwrap_or(90.));
        let y = panel.y + (row as f32 + 0.5) * h;
        let ticks = ((y - panel.center()[1]) / notch).ceil().max(0.) as i32;
        let offset = (ticks as f32 * notch).min((h * ov.options.listed.len() as f32 - panel.h).max(0.));
        ([x, y - offset], panel, ticks)
    };
    assert!(panel.contains(target));
    ov.frame(&Input { cursor: panel.center(), wheel: -ticks, ..neutral }, 1920, 1080);
    target
}

/// Options pages list only supported settings.
/// No listed row on any options page carries a placeholder state; the pages keep their live rows.
#[test]
fn options_pages_list_no_placeholder_rows() {
    let a = assets();
    let mut ov = Overlay::from_assets(a, None).expect("overlay");
    ov.open(Screen::Pause);
    ov.open(Screen::Options);
    let mut pages = 0;
    for tab in 0..8 {
        ov.options.tab = tab;
        ov.options.listed.clear();
        for _ in 0..3 {
            ov.frame(&frame([-1., -1.], false, false, false), 1920, 1080);
        }
        if ov.options.tab != tab || ov.options.listed.is_empty() {
            continue;
        }
        pages += 1;
        for (name, note) in &ov.options.listed {
            let note = note.as_deref().unwrap_or("");
            assert!(!note.contains("not in the viewer yet") && !note.contains("not yet"), "tab {tab} {name}: {note}");
            assert!(!note.contains("read it yet") && !note.contains("reads it yet"), "tab {tab} {name}: {note}");
            // OP5: Quick Cast Skills / Display Active Skill Bindings are listed only once their owners read them (test below)
            assert!(name != "Row Difficulty", "tab {tab}: {name}");
            assert!(
                !matches!(name.as_str(), "Row NPCSpeech" | "Row Verb Disable"),
                "Audio rows require gameplay conversation or reverb DSP: {name}"
            );
        }
    }
    assert!(pages >= 4, "Audio, Video, Gameplay and Viewer list rows ({pages})");
    let keys = d2r_ui::bindings::key_rows();
    assert!(!keys.iter().any(|r| matches!(r, d2r_ui::bindings::KeyRow::Missing(_))), "Controls: no missing command");
}

#[test]
fn video_dlss5_and_stabilization_click_apply_reopen_and_reset_independently() {
    use d2r_ui::options::{self, store, Page};
    use store::video::{self, ids::{DLSS5_STABILIZATION, DLSS_NR, DLSS_SR}};
    let a = assets();
    let mut ov = Overlay::from_assets(a, None).expect("overlay");
    ov.open(Screen::Pause);
    ov.open(Screen::Options);
    ov.options.tab = 1;
    let size = [1920, 1080];
    let neutral = || frame([-1., -1.], false, false, false);
    let proof = |ov: &mut Overlay, name: &str| {
        let Some(path) = std::env::var_os("D2R_DLSS_VIDEO_PROOF") else { return };
        let draw = ov.frame(&neutral(), size[0], size[1]).list;
        let mut pixels = vec![0; (size[0] * size[1] * 4) as usize];
        d2r_ui::draw::raster(&draw, ov.glyphs(), &mut pixels, size[0], size[1]);
        let mut encoder = png::Encoder::new(std::fs::File::create(std::path::PathBuf::from(path).join(name)).unwrap(), size[0], size[1]);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
    };
    ov.frame(&neutral(), size[0], size[1]);
    let row_id = |row: &str| ov.options.listed.iter().position(|(name, _)| name == row).unwrap();
    let nr_row = row_id("Row DLSS 5.0");
    let stabilization_row = row_id("Row DLSS 5.0 stabilization");
    assert_eq!(nr_row, row_id("Row DLSS") + 1);
    assert_eq!(stabilization_row, nr_row + 1);
    assert_eq!(ov.options.listed[stabilization_row].1.as_deref(), Some("Requires DLSS 5.0"));
    proof(&mut ov, "dlss5-off-dependency.png");
    let (nr, stabilization) = {
        let mut fonts = Fonts::new(&ov.assets).unwrap();
        let mut st = UiState::default();
        let input = neutral();
        let ui = Ui::new(&ov.assets, &mut fonts, &input, &mut st, size[0], size[1]);
        let panel = options::panel_rect(&ui);
        let column = |key: &str, default| ui.px(d2r_ui::jsonc::num(ui.assets.var(key).get("width")).unwrap_or(default));
        let x = panel.x + column("OptionsTableColumn1", 1000.) + column("OptionsTableColumn2", 700.) * 0.5;
        let h = ui.px(d2r_ui::jsonc::num(Some(&ui.assets.var("OptionsTableRowHeight"))).unwrap_or(100.));
        let at = |i| [x, panel.y + (i as f32 + 0.5) * h];
        assert!(panel.contains(at(stabilization_row)));
        (at(nr_row), at(stabilization_row))
    };
    let click = |ov: &mut Overlay, cursor| {
        ov.frame(&frame(cursor, true, true, false), size[0], size[1]);
        ov.frame(&frame(cursor, false, false, true), size[0], size[1]);
        ov.frame(&neutral(), size[0], size[1]);
    };
    let state = |ov: &Overlay| {
        let s = ov.options.store.read().unwrap();
        (video::dlss_nr_preference(&s), s.get_bool(DLSS5_STABILIZATION), s.get(DLSS_SR))
    };
    click(&mut ov, stabilization);
    assert_eq!(state(&ov), (None, true, serde_json::json!("off")));
    click(&mut ov, nr);
    assert_eq!(state(&ov).0, Some(true));
    assert!(state(&ov).1);
    click(&mut ov, stabilization);
    assert_eq!(state(&ov).0, Some(true));
    assert!(!state(&ov).1);
    proof(&mut ov, "dlss5-on-stabilization-off.png");
    click(&mut ov, nr);
    assert_eq!(state(&ov), (Some(false), false, serde_json::json!("off")));
    ov.options.apply();
    ov.open(Screen::Pause);
    ov.open(Screen::Options);
    ov.options.tab = 1;
    let mut disk = store::MemBackend::default();
    let json = ov.options.store.read().unwrap().read_doc(store::DOC).unwrap().unwrap();
    disk.docs.insert(store::DOC.to_owned(), json);
    let restarted = store::Store::load(Box::new(disk), |_| None);
    assert_eq!(video::dlss_nr_preference(&restarted), Some(false));
    assert!(!restarted.get_bool(DLSS5_STABILIZATION));

    ov.open(Screen::Bestiary);
    store::viewer::save_bestiary_dlss_nr(&mut ov.options.store.write().unwrap(), true).unwrap();
    ov.open(Screen::Options);
    ov.options.tab = 1;
    assert!(!ov.options.dirty());
    ov.frame(&neutral(), size[0], size[1]);
    assert_eq!(ov.options.listed[stabilization_row].1.as_deref(), Some("Applies in Bestiary only"));
    click(&mut ov, stabilization);
    assert_eq!(state(&ov), (Some(false), true, serde_json::json!("off")));
    proof(&mut ov, "dlss5-bestiary-only.png");
    ov.options.defaults(Page::Video);
    assert_eq!(state(&ov).0, None);
    assert!(state(&ov).1);
    assert_eq!(store::viewer::bestiary_dlss_nr_preference(&ov.options.store.read().unwrap()), Some(true));
    assert!(!ov.options.store.read().unwrap().get_bool(DLSS_NR));
}

/// OP2: the Video page lists the original Sharpening slider (live, no note) at the game's place after DLSS, and leaves
/// out the rows the viewer does not support (Resolution Scale, Dynamic Resolution Scaling,
/// Framerate Target).
#[test]
fn video_page_lists_sharpening_and_omits_unsupported_rows() {
    let a = assets();
    let mut ov = Overlay::from_assets(a, None).expect("overlay");
    ov.open(Screen::Pause);
    ov.open(Screen::Options);
    ov.options.tab = 1;
    for _ in 0..3 {
        ov.frame(&frame([-1., -1.], false, false, false), 1920, 1080);
    }
    let names: Vec<&str> = ov.options.listed.iter().map(|(n, _)| n.as_str()).collect();
    let at = |n: &str| names.iter().position(|x| *x == n);
    let sharpening = at("Row Sharpening").expect("Sharpening listed");
    assert!(at("Row DLSS").is_some_and(|d| d < sharpening), "after DLSS, the game's order: {names:?}");
    assert!(at("Row VSync").is_some_and(|v| sharpening < v), "before VSync, the game's order: {names:?}");
    assert_eq!(ov.options.listed[sharpening].1, None, "a live row: no note");
    let resolution_scale = at("Row ResolutionScale").expect("Resolution Scale listed");
    assert_eq!(ov.options.listed[resolution_scale].1, None, "Resolution Scale is live: no note");
    for n in ["Row DynamicResolutionScaling", "Row FramerateTarget"] {
        assert!(at(n).is_none(), "{n} is not supported and not listed");
    }
    let s = ov.options.store.read().unwrap();
    assert_eq!(s.get_i64(d2r_ui::options::store::video::ids::SHARPENING), 6, "default 6");
    assert_eq!(s.get_i64(d2r_ui::options::store::display::ids::RESOLUTION_SCALE), 100, "default 100%");
}

#[test]
fn video_page_resolution_scale_slider_binds_persists_and_resets() {
    use d2r_ui::options::{store, Page};
    use store::display::ids::RESOLUTION_SCALE;
    let a = assets();
    let mut ov = Overlay::from_assets(a, None).expect("overlay");
    ov.open(Screen::Pause);
    ov.open(Screen::Options);
    ov.options.tab = 1;
    let neutral = frame([-1., -1.], false, false, false);
    for _ in 0..3 {
        ov.frame(&neutral, 1920, 1080);
    }
    let names: Vec<&str> = ov.options.listed.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains(&"Row ResolutionScale"), "Resolution Scale row listed: {names:?}");
    assert!(names.contains(&"Row DLSS"), "DLSS row listed: {names:?}");
    // Verify DLSS row has its own label rather than colliding with ResolutionScaleText.
    let dlss_label = ov.assets.fields(d2r_ui::options::VIDEO, "DLSSText")
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    assert_eq!(dlss_label, "DLSS");
    assert_eq!(ov.options.store.read().unwrap().get_i64(RESOLUTION_SCALE), 100);

    // Step right (+5%) and left (-5%) via the slider arrows.
    let (right_btn, _, _) = row_arrow(&mut ov, "videooptionspanel_hd.json", "Row ResolutionScale", true);
    ov.frame(&frame(right_btn, true, true, false), 1920, 1080);
    ov.frame(&frame(right_btn, false, false, true), 1920, 1080);
    assert_eq!(ov.options.store.read().unwrap().get_i64(RESOLUTION_SCALE), 105);
    assert!(ov.options.dirty());

    // Apply persists to the options document and reloads cleanly.
    ov.options.apply();
    assert!(!ov.options.dirty());
    let mut disk = store::MemBackend::default();
    let json = ov.options.store.read().unwrap().read_doc(store::DOC).unwrap().unwrap();
    disk.docs.insert(store::DOC.to_owned(), json);
    let restarted = store::Store::load(Box::new(disk), |_| None);
    assert_eq!(restarted.get_i64(RESOLUTION_SCALE), 105);

    // Discard reverts an unapplied edit; Default on Video resets back to 100.
    ov.options.store.write().unwrap().set(RESOLUTION_SCALE, 75.into());
    ov.options.discard();
    assert_eq!(ov.options.store.read().unwrap().get_i64(RESOLUTION_SCALE), 105);
    ov.options.defaults(Page::Video);
    assert_eq!(ov.options.store.read().unwrap().get_i64(RESOLUTION_SCALE), 100);
}

/// OP2: the Framerate Cap row is the original 101-position table; opening the Video page never rewrites a saved
/// off-grid cap (31 stays 31); the slider's right end is no cap.
#[test]
fn opening_options_keeps_an_off_grid_framerate_cap() {
    use d2r_ui::options::store::video::{self, ids::FRAMERATE_CAP};
    for saved in [31, 0, 144, 5] {
        let a = assets();
        let mut ov = Overlay::from_assets(a, None).expect("overlay");
        ov.options.store.write().unwrap().set(FRAMERATE_CAP, saved.into());
        ov.open(Screen::Pause);
        ov.open(Screen::Options);
        ov.options.tab = 1;
        for _ in 0..10 {
            ov.frame(&frame([-1., -1.], false, false, false), 1920, 1080);
        }
        assert_eq!(ov.options.store.read().unwrap().get_i64(FRAMERATE_CAP), saved as i64, "opening Options changed the saved cap {saved}");
        assert!(ov.options.listed.iter().any(|(n, _)| n == "Row FramerateCap"));
    }
    assert_eq!(video::cap_position(31), video::cap_position(30));
}

/// OP8: the Gameplay page lists Offline Difficulty Scaling (with the game's Offline header and note) only once its
/// owner reads the value; then at the game's place, 1..8, default 1.
#[test]
fn offline_difficulty_scaling_is_listed_once_its_owner_reads_it() {
    use d2r_ui::options::store::gameplay;
    let names = |ov: &Overlay| ov.options.listed.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    let open = || {
        let a = assets();
        let mut ov = Overlay::from_assets(a, None).expect("overlay");
        ov.open(Screen::Pause);
        ov.open(Screen::Options);
        ov.options.tab = 2;
        for _ in 0..3 {
            ov.frame(&frame([-1., -1.], false, false, false), 1920, 1080);
        }
        ov
    };
    let ov = open();
    if !gameplay::read_by_owner(gameplay::ids::OFFLINE_DIFFICULTY_SCALING) {
        let n = names(&ov);
        for r in ["Row Offline", "Row OfflineDifficultyScaling", "Row OfflineSettingsEffectNote"] {
            assert!(!n.iter().any(|x| x == r), "{r} listed before the owner reads it: {n:?}");
        }
    }
    gameplay::publish(&ov.options.store.read().unwrap());
    assert_eq!(gameplay::players(), 1, "default 1");
    let mut ov = open();
    let n = names(&ov);
    let at = |r: &str| n.iter().position(|x| x == r).unwrap_or_else(|| panic!("{r} not listed: {n:?}"));
    assert!(at("Row Offline") < at("Row OfflineDifficultyScaling") && at("Row OfflineDifficultyScaling") < at("Row OfflineSettingsEffectNote"), "the game's order");
    assert_eq!(ov.options.store.read().unwrap().get_i64(gameplay::ids::OFFLINE_DIFFICULTY_SCALING), 1);
    // the right arrow steps 1 -> 2 (the click the native check replays; printed for its script)
    let (target, centre, ticks) = row_arrow(&mut ov, "gameplayoptionspanel_hd.json", "Row OfflineDifficultyScaling", true);
    ov.frame(&frame(target, true, true, false), 1920, 1080);
    ov.frame(&frame(target, false, false, true), 1920, 1080);
    assert_eq!(ov.options.store.read().unwrap().get_i64(gameplay::ids::OFFLINE_DIFFICULTY_SCALING), 2, "right arrow at {target:?}");
    println!("OP8 NATIVE script: cursor={}/{} wheel={} then cursor={}/{} click", centre[0].round(), centre[1].round(), -ticks, target[0].round(), target[1].round());
}

/// OP5: Quick Cast Skills and Display Active Skill Bindings are listed only once their owners read the getters
/// (`gameplay::quick_cast` for the skill keys, `gameplay::skill_bindings` / `skill_key` for the skill bar), then in the
/// game's order (Quick Cast before Display Active Skill Bindings); a stored value survives Discard of a later edit.
#[test]
fn quick_cast_and_skill_bindings_are_listed_once_their_owners_read_them() {
    use d2r_ui::options::store::gameplay;
    let names = |ov: &Overlay| ov.options.listed.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    let open = || {
        let a = assets();
        let mut ov = Overlay::from_assets(a, None).expect("overlay");
        ov.open(Screen::Pause);
        ov.open(Screen::Options);
        ov.options.tab = 2;
        for _ in 0..3 {
            ov.frame(&frame([-1., -1.], false, false, false), 1920, 1080);
        }
        ov
    };
    let ov = open();
    let (q, b) = ("Row KeyboardQuickCastEnabled", "Row DisplayActiveSkillBindings");
    let n = names(&ov);
    if !gameplay::read_by_owner(gameplay::ids::QUICK_CAST) {
        assert!(!n.iter().any(|x| x == q), "{q} listed before the cast owner reads it: {n:?}");
    }
    if !gameplay::read_by_owner(gameplay::ids::SKILL_BINDINGS) {
        assert!(!n.iter().any(|x| x == b), "{b} listed before the skill bar owner reads it: {n:?}");
    }
    gameplay::publish(&ov.options.store.read().unwrap());
    assert!(!gameplay::quick_cast() && gameplay::skill_bindings(), "defaults: Quick Cast off, bindings shown");
    let mut ov = open();
    let n = names(&ov);
    let at = |r: &str| n.iter().position(|x| x == r).unwrap_or_else(|| panic!("{r} not listed: {n:?}"));
    assert!(at(q) < at(b), "the game's order: {n:?}");
    // Apply keeps Quick Cast on; a later edit is undone by Discard; the published value follows the store
    ov.options.begin_edit();
    ov.options.store.write().unwrap().set(gameplay::ids::QUICK_CAST, true.into());
    ov.options.apply();
    ov.options.begin_edit();
    ov.options.store.write().unwrap().set(gameplay::ids::QUICK_CAST, false.into());
    ov.options.discard();
    gameplay::publish(&ov.options.store.read().unwrap());
    assert!(gameplay::quick_cast(), "Discard returns to the applied value");
}

/// Native-check replay (ui join): persisted Sharpening 20 / Framerate Cap 31 / Offline Difficulty Scaling 3; the Video
/// page's Sharpening right arrow steps 20 -> 21, the Game Settings row's right arrow 3 -> 4, the off-grid cap stays 31.
/// Each page scrolls back to the top first (wheel up at the panel centre). Prints the D2R_UI_WIDGET_SCRIPT for the native run.
#[test]
fn native_options_replay_sharpening_cap_and_players() {
    use d2r_ui::options::store::{gameplay, video};
    let a = assets();
    let mut ov = Overlay::from_assets(a, None).expect("overlay");
    {
        let mut s = ov.options.store.write().unwrap();
        s.set(video::ids::SHARPENING, 20.into());
        s.set(video::ids::FRAMERATE_CAP, 31.into());
        s.set(gameplay::ids::OFFLINE_DIFFICULTY_SCALING, 3.into());
    }
    let _ = gameplay::players(); // the owner's read (monster) lists the row
    ov.open(Screen::Pause);
    ov.open(Screen::Options);
    let mut script = vec!["20:pause".to_string(), "30:options".into()];
    let mut f = 31;
    let mut step = |ov: &mut Overlay, tab: usize, file: &str, row: &str, script: &mut Vec<String>| {
        ov.options.tab = tab;
        script.push(format!("{f}:tab={tab}"));
        let neutral = frame([-1., -1.], false, false, false);
        for _ in 0..3 {
            ov.frame(&neutral, 1920, 1080);
        }
        let centre = d2r_ui::options::panel_rect(&Ui::new(&ov.assets, &mut Fonts::new(&ov.assets).unwrap(), &neutral, &mut UiState::default(), 1920, 1080)).center();
        ov.frame(&Input { cursor: centre, wheel: 50, ..neutral }, 1920, 1080);
        let (target, c, ticks) = row_arrow(ov, file, row, true);
        ov.frame(&frame(target, true, true, false), 1920, 1080);
        ov.frame(&frame(target, false, false, true), 1920, 1080);
        script.push(format!("{}:cursor={}/{}", f + 4, c[0].round(), c[1].round()));
        script.push(format!("{}:wheel=50", f + 5));
        script.push(format!("{}:wheel={}", f + 8, -ticks));
        script.push(format!("{}:cursor={}/{}", f + 12, target[0].round(), target[1].round()));
        script.push(format!("{}:click", f + 14));
        f += 30;
    };
    step(&mut ov, 1, "videooptionspanel_hd.json", "Row Sharpening", &mut script);
    step(&mut ov, 2, "gameplayoptionspanel_hd.json", "Row OfflineDifficultyScaling", &mut script);
    script.push(format!("{}:close", f + 10));
    let s = ov.options.store.read().unwrap();
    assert_eq!(s.get_i64(video::ids::SHARPENING), 21, "Sharpening right arrow");
    assert_eq!(s.get_i64(gameplay::ids::OFFLINE_DIFFICULTY_SCALING), 4, "Offline Difficulty Scaling right arrow");
    assert_eq!(s.get_i64(video::ids::FRAMERATE_CAP), 31, "the saved off-grid cap stays");
    println!("JOIN NATIVE D2R_UI_WIDGET_SCRIPT={}", script.join(","));
}

/// Native-check replay for an ordinary Play run (OP8, windowed, no --script, so `early_store` publishes the persisted
/// options at start): persisted Offline Difficulty Scaling 3; the Game Settings row's right arrow steps 3 -> 4, then Apply
/// (ActionButtonsTable column 0: anchor x 0.5, rect x -940, columns of 470, rows of 120 at y 1800 on the 3840 x 2160
/// layout = centre (607.5, 930) at 1920 x 1080) keeps 4 and leaves nothing to apply. Prints the D2R_UI_WIDGET_SCRIPT.
#[test]
fn native_ordinary_play_players_slider_and_apply() {
    use d2r_ui::options::store::gameplay;
    let a = assets();
    let mut ov = Overlay::from_assets(a, None).expect("overlay");
    ov.options.store.write().unwrap().set(gameplay::ids::OFFLINE_DIFFICULTY_SCALING, 3.into());
    let _ = gameplay::players(); // the owner's read (monster) lists the row
    ov.open(Screen::Pause);
    ov.open(Screen::Options);
    ov.options.tab = 2;
    let neutral = frame([-1., -1.], false, false, false);
    for _ in 0..3 {
        ov.frame(&neutral, 1920, 1080);
    }
    assert!(!ov.options.dirty(), "opening Options changes nothing");
    let centre = d2r_ui::options::panel_rect(&Ui::new(&ov.assets, &mut Fonts::new(&ov.assets).unwrap(), &neutral, &mut UiState::default(), 1920, 1080)).center();
    ov.frame(&Input { cursor: centre, wheel: 50, ..neutral }, 1920, 1080);
    let (target, c, ticks) = row_arrow(&mut ov, "gameplayoptionspanel_hd.json", "Row OfflineDifficultyScaling", true);
    ov.frame(&frame(target, true, true, false), 1920, 1080);
    ov.frame(&frame(target, false, false, true), 1920, 1080);
    let value = |ov: &Overlay| ov.options.store.read().unwrap().get_i64(gameplay::ids::OFFLINE_DIFFICULTY_SCALING);
    assert_eq!(value(&ov), 4, "right arrow at {target:?}");
    assert!(ov.options.dirty(), "the change waits for Apply");
    let apply = [607.5f32, 930.];
    for _ in 0..3 {
        ov.frame(&frame(apply, false, false, false), 1920, 1080);
    }
    ov.frame(&frame(apply, true, true, false), 1920, 1080);
    ov.frame(&frame(apply, false, false, true), 1920, 1080);
    // only Apply keeps 4 and clears the pending state (Discard would return to 3, Default to 1)
    assert_eq!(value(&ov), 4, "Apply keeps the value");
    assert!(!ov.options.dirty(), "Apply at {apply:?} applied");
    assert!(ov.options.last_error.is_none(), "{:?}", ov.options.last_error);
    let script = [
        "20:pause".to_string(), "30:options".into(), "31:tab=2".into(),
        format!("35:cursor={}/{}", c[0].round(), c[1].round()), "36:wheel=50".into(), format!("39:wheel={}", -ticks),
        format!("43:cursor={}/{}", target[0].round(), target[1].round()), "45:click".into(),
        format!("55:cursor={}/{}", apply[0].round(), apply[1].round()), "57:click".into(), "70:close".into(),
    ];
    println!("ORDINARY NATIVE D2R_UI_WIDGET_SCRIPT={}", script.join(","));
}
/// The centre of a listed row's slider arrow (`right` = increment) after scrolling it into the panel; returns the
/// target, the wheel cursor (panel centre) and the wheel notches scrolled down.
/// OP9 (automap contract): the Gameplay page lists the game's automap rows in the game's order (Automap Size,
/// Automap Opacity, Custom Opacity, Auto Open, Center When Cleared) with the new-profile values (No / 50 / on); the
/// Automap Opacity right arrow steps No -> Center in the store, Discard returns to No.
#[test]
fn gameplay_automap_rows_follow_the_game_order_and_step() {
    use d2r_ui::options::store::gameplay::ids;
    let a = assets();
    let mut ov = Overlay::from_assets(a, None).expect("overlay");
    {
        let s = ov.options.store.read().unwrap();
        assert_eq!((s.get(ids::AUTOMAP_FADE), s.get_i64(ids::AUTOMAP_OPACITY), s.get_bool(ids::AUTOMAP_CENTER_WHEN_CLEARED)), (serde_json::json!("no"), 50, true));
    }
    ov.open(Screen::Pause);
    ov.open(Screen::Options);
    ov.options.tab = 2;
    let neutral = frame([-1., -1.], false, false, false);
    for _ in 0..3 {
        ov.frame(&neutral, 1920, 1080);
    }
    let names: Vec<&str> = ov.options.listed.iter().map(|(n, _)| n.as_str()).collect();
    let want = ["Row AutomapSize", "Row AutomapFade", "Row AutomapFadeAllOpacity", "Row AutomapAutoOpen", "Row CenterWhenCleared"];
    let at: Vec<usize> = want.iter().map(|w| names.iter().position(|n| n == w).unwrap_or_else(|| panic!("{w} not listed: {names:?}"))).collect();
    assert!(at.windows(2).all(|p| p[0] < p[1]), "game order: {names:?}");
    assert!(!ov.options.dirty());
    let centre = d2r_ui::options::panel_rect(&Ui::new(&ov.assets, &mut Fonts::new(&ov.assets).unwrap(), &neutral, &mut UiState::default(), 1920, 1080)).center();
    ov.frame(&Input { cursor: centre, wheel: 50, ..neutral }, 1920, 1080);
    let (target, _, _) = row_arrow(&mut ov, "gameplayoptionspanel_hd.json", "Row AutomapFade", true);
    ov.frame(&frame(target, true, true, false), 1920, 1080);
    ov.frame(&frame(target, false, false, true), 1920, 1080);
    let fade = |ov: &Overlay| ov.options.store.read().unwrap().get(ids::AUTOMAP_FADE);
    assert_eq!(fade(&ov), serde_json::json!("center"), "right arrow at {target:?}");
    assert!(ov.options.dirty());
    ov.options.discard();
    assert_eq!(fade(&ov), serde_json::json!("no"));
    assert!(!ov.options.dirty());
}

fn row_arrow(ov: &mut Overlay, file: &str, row_name: &str, right: bool) -> ([f32; 2], [f32; 2], i32) {
    use d2r_ui::{jsonc::{num, rect_of}, options::panel_rect};
    let neutral = frame([-1., -1.], false, false, false);
    ov.frame(&neutral, 1920, 1080);
    let row = ov.options.listed.iter().position(|(name, _)| name == row_name).unwrap();
    let (target, panel, ticks) = {
        let mut fonts = Fonts::new(&ov.assets).unwrap();
        let mut state = UiState::default();
        let ui = Ui::new(&ov.assets, &mut fonts, &neutral, &mut state, 1920, 1080);
        let panel = panel_rect(&ui);
        let col = |name, default| ui.px(num(ui.assets.var(name).get("width")).unwrap_or(default));
        let width = ui.px(rect_of(Some(&ui.assets.var("OptionsCarouselRect"))).w);
        let parts = d2r_ui::options::slider_parts(&ui);
        let arrow = ui.sheet_px(&parts.left)[0];
        let c1 = col("OptionsTableColumn1", 1000.);
        let c2 = col("OptionsTableColumn2", 700.);
        let x = if right { panel.x + c1 + (c2 + width - arrow) * 0.5 } else { panel.x + c1 + (c2 - width + arrow) * 0.5 };
        let h = ui.px(num(Some(&ui.assets.var("OptionsTableRowHeight"))).unwrap_or(100.));
        let field = ui.assets.fields(file, "ScrollController");
        let notch = ui.px(num(field.get("wheelScrollAmount")).unwrap_or(90.));
        let y = panel.y + (row as f32 + 0.5) * h;
        let ticks = ((y - panel.center()[1]) / notch).ceil().max(0.) as i32;
        let offset = (ticks as f32 * notch).min((h * ov.options.listed.len() as f32 - panel.h).max(0.));
        ([x, y - offset], panel, ticks)
    };
    assert!(panel.contains(target));
    ov.frame(&Input { cursor: panel.center(), wheel: -ticks, ..neutral }, 1920, 1080);
    (target, panel.center(), ticks)
}

/// A Video value change and the switch to another tab never show the see-through preview
/// (the change hold used to carry into the next tab); key P no longer toggles it; only the Preview checkbox does.
#[test]
fn video_change_then_tab_switch_shows_no_preview() {
    let a = assets();
    let mut ov = Overlay::from_assets(a, None).expect("overlay");
    ov.open(Screen::Pause);
    ov.open(Screen::Options);
    ov.options.tab = 1;
    let run = |ov: &mut Overlay, cursor: [f32; 2], down: bool, pressed: bool, released: bool, wheel: i32| {
        ov.frame(&Input { cursor, down, pressed, released, wheel, dt: 1. / 60. }, 1920, 1080);
        assert!(!ov.options.seeing(), "preview shown without the checkbox");
    };
    for _ in 0..30 {
        run(&mut ov, [-1., -1.], false, false, false, 0);
    }
    // Same AO arrow as the direct control test, measured after the Video rows are merged.
    let before = ov.options.store.read().unwrap().snapshot();
    let target = video_row_decrement(&mut ov, "Row AmbientOcclusionQuality");
    run(&mut ov, target, true, true, false, 0);
    run(&mut ov, target, false, false, true, 0);
    assert_ne!(before, ov.options.store.read().unwrap().snapshot(), "the AO click changed a value");
    // then a click on the Gameplay tab (tab bar at y 160-200)
    run(&mut ov, [900., 180.], false, false, false, 0);
    run(&mut ov, [900., 180.], true, true, false, 0);
    run(&mut ov, [900., 180.], false, false, true, 0);
    assert_eq!(ov.options.tab, 2, "the tab click landed");
    for _ in 0..30 {
        run(&mut ov, [900., 400.], false, false, false, 0);
    }
    assert!(ov.key(0x50), "P inside the options window is still swallowed");
    run(&mut ov, [900., 400.], false, false, false, 0);
    assert!(!ov.options.preview, "key P no longer toggles the preview");
}
