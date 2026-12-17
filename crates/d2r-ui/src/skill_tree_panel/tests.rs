//! Skill tree joins, placement and installed layout checks.
use super::*;
use serde_json::json;

fn tables() -> (String, String) {
    let mut skills = String::from("*Id\tskilldesc\tskill\tcharclass\tmaxlvl\treqlevel\treqskill1\treqskill2\treqskill3\n");
    let mut places = String::from("IconCel\tSkillRow\tskilldesc\tSkillColumn\tSkillPage\n");
    for (id, class, level, parent, page, row, column, icon) in [
        (0, "", 1, None, 0, 0, 0, 0),
        (6, "one", 1, None, 1, 1, 2, 0),
        (10, "one", 1, None, 3, 1, 1, 8),
        (12, "one", 6, Some(6), 1, 2, 2, 12),
        (99, "two", 1, None, 3, 1, 1, 6),
        (109, "two", 12, Some(99), 3, 3, 1, 38),
    ] {
        let max = if class.is_empty() { 1 } else { 20 };
        let req = parent.map(|p| format!("node {p}")).unwrap_or_default();
        skills.push_str(&format!("{id}\tpos{id}\tnode {id}\t{class}\t{max}\t{level}\t{req}\t\t\n"));
        places.push_str(&format!("{icon}\t{row}\tpos{id}\t{column}\t{page}\n"));
    }
    (skills, places)
}

fn layout() -> SkillTreeLayout {
    let profile = Profile::from_value(json!({
        "pin": {"x": 1.0, "y": 0.397}, "box": {"x": -1394, "y": -651, "width": 1162, "height": 1507},
        "active": {"r": 255, "g": 0, "b": 0}
    }));
    let part = |name: &str, fields: Value| json!({"name": name, "fields": fields});
    let mut counter = part("SkillCounter", json!({}));
    counter["children"] = json!([part("Tooltip", json!({"tooltipString": "@help"}))]);
    let mut children = vec![
        counter, part("CounterTemplate", json!({"rect": {"x": 148, "y": 82}})),
        part("MainBackground", json!({"filename": "base"})),
        part("TreeBackground", json!({"filename": "overlay", "rect": {"x": 68, "y": 145}})),
        part("Cancel", json!({"filename": "exit", "sound": "tick", "hoveredFrame": 3, "rect": {"x": 1075, "y": 9}})),
    ];
    let mut fields = json!({
        "rect": "$box", "anchor": "$pin", "skillChoicesRemainingActiveFontColor": "$active",
        "skillRow": [296, 478, 654, 800, 900, 1000], "skillColumn": [253, 515, 700],
        "grantedColor": {"b": 255, "r": 102, "g": 102},
        "hoverButtonTint": {"a": 1.5, "b": 1.335, "g": 1.447, "r": 1.5}
    });
    for (i, x) in [130, 428, 724].into_iter().enumerate() {
        fields[format!("textTab{i}")] = json!(["a", "b", "c", format!("@sample{i}")]);
        let mut tab = part(&format!("Tab{i}"), json!({"activationRect": {"x": x}}));
        tab["children"] = json!([part("Background", json!({"frame": i, "rect": {"x": 132, "y": 160}}))]);
        children.push(tab);
    }
    let tree = json!({"name": "SkillsTreePanel", "fields": fields, "children": children});
    SkillTreeLayout::from_tree(&tree, &profile).unwrap()
}

#[test]
fn tabs_show_pages_in_reverse_order() {
    // STATIC: textTab0 labels name the page 3 trees (Am1 "Javelin and Spear" holds Jab, page 3).
    assert_eq!((0..4).map(page_of_tab).collect::<Vec<_>>(), [Some(3), Some(2), Some(1), None]);
    assert_eq!((0..5).map(tab_of_page).collect::<Vec<_>>(), [None, Some(2), Some(1), Some(0), None]);
}

#[test]
fn class_order_follows_playerclass_without_the_expansion_marker() {
    let mut classes = String::from("Name\tCode\n");
    for (i, code) in ["a0", "a1", "a2", "a3", "a4", "", "a5", "a6", "a7"].into_iter().enumerate() {
        classes.push_str(&format!("entry{i}\t{code}\n"));
    }
    for i in 0..8 {
        assert_eq!(class_index(&classes, &format!("a{i}")), Some(i));
    }
    assert_eq!(class_index(&classes, "xyz"), None);
}

#[test]
fn installed_class_order_and_node_places() {
    use crate::character_panel::attack::{SKILLDESC, SKILLS};
    let files = d2r_assets::gamefiles::require();
    let read = |path: &str| String::from_utf8_lossy(&files.read(path).unwrap()).into_owned();
    let classes = read(crate::item_stat_lines::PLAYERCLASS);
    let idx = |c| class_index(&classes, c);
    assert_eq!(["ama", "sor", "nec", "pal", "bar", "dru", "ass", "war"].map(idx), [0, 1, 2, 3, 4, 5, 6, 7].map(Some));
    assert_eq!(idx("xyz"), None);
    let t = SkillTreeTable::parse(&read(SKILLS), &read(SKILLDESC)).unwrap();
    assert!(t.nodes.iter().all(|n| n.skill_id != 0));
    check_nodes(&t, "ama", "pal");
    let assets = Assets::load(Box::new(crate::assets::GameReader::new().unwrap())).unwrap();
    let l = SkillTreeLayout::load(&assets).unwrap();
    check_places(&l, &t);
    assert_eq!(l.skill_rows, [296., 478., 654., 834., 1014., 1190.]);
    assert_eq!(l.skill_columns, [253., 515., 775.]);
    assert_eq!(l.images[0].file, "PANEL\\PANEL_BG");
    assert_eq!(l.images[1].file, "Spells\\Skill_Trees\\PANEL_SkillTreeBG");
    assert_eq!(l.tab_label(3, 0), Some("@SkillCategoryPa1"));
    assert_eq!(l.tab_label(3, 2), Some("@SkillCategoryPa3"));
    assert_eq!(l.cancel.unwrap().sound.as_deref(), Some("cursor_close_window_hd"));
}

fn check_nodes(t: &SkillTreeTable, first: &str, second: &str) {
    let ms = t.nodes.iter().find(|n| n.skill_id == 12).unwrap();
    assert_eq!((ms.page, ms.row, ms.column, ms.icon_cel, ms.req_level, ms.max_level), (1, 2, 2, 12, 6, 20));
    assert_eq!(ms.req_skills, [6]);
    assert!(t.page(first, 3).any(|n| n.skill_id == 10));
    assert_eq!(t.page(second, 3).filter(|n| matches!(n.skill_id, 99 | 109)).map(|n| n.skill_id).collect::<Vec<_>>(), [99, 109]);
}

#[test]
fn nodes_come_from_skills_and_skilldesc() {
    let (skills, places) = tables();
    let t = SkillTreeTable::parse(&skills, &places).unwrap();
    assert_eq!(t.nodes.len(), 5, "a classless row has no tree place");
    check_nodes(&t, "one", "two");
    assert_eq!(t.page("one", 3).map(|n| n.skill_id).collect::<Vec<_>>(), [10]);
    assert_eq!(t.page("two", 3).map(|n| n.skill_id).collect::<Vec<_>>(), [99, 109]);
    assert!(SkillTreeTable::parse("skill\n", &places).is_err());
}

#[test]
fn layout_values_and_node_places() {
    let l = layout();
    let (skills, places) = tables();
    let t = SkillTreeTable::parse(&skills, &places).unwrap();
    check_places(&l, &t);
    assert_eq!(l.remaining_active_color, Some([1., 0., 0., 1.]));
    assert_eq!(l.images.iter().map(|i| i.file.as_str()).collect::<Vec<_>>(), ["base", "overlay"]);
    assert_eq!(l.tab_label(3, 0), Some("@sample0"));
    assert_eq!(l.tab_label(3, 2), Some("@sample2"));
    assert_eq!(l.cancel.unwrap().sound.as_deref(), Some("tick"));
}

fn check_places(l: &SkillTreeLayout, t: &SkillTreeTable) {
    assert_eq!((l.anchor, [l.rect.x, l.rect.y, l.rect.w, l.rect.h]), ([1.0, 0.397], [-1394., -651., 1162., 1507.]));
    assert_eq!(l.hover_tint, [1.5, 1.447, 1.335, 1.5]);
    assert_eq!([l.images[0].at, l.images[1].at], [[0., 0.], [68., 145.]]);
    assert_eq!(l.tabs.iter().map(|t| (t.activation.x, t.background_at, t.frame)).collect::<Vec<_>>(), [(130., [132., 160.], 0), (428., [132., 160.], 1), (724., [132., 160.], 2)]);
    assert_eq!(l.rank_template.as_ref().map(|t| [t.rect.x, t.rect.y]), Some([148., 82.]));
    assert_eq!(l.granted_color, Some([102. / 255., 102. / 255., 1., 1.]), "skillui: grantedColor");
    // Not in the installed layout: the constructor defaults (STATIC).
    assert_eq!((l.locked_color, l.disabled_tint, l.granted_tint), (LOCKED_COLOR, DISABLED_BUTTON_TINT, GRANTED_BUTTON_TINT));
    assert_eq!((LOCKED_COLOR, DISABLED_BUTTON_TINT, GRANTED_BUTTON_TINT), ([1., 0., 0., 1.], [0.5, 0.5, 0.5, 1.], [0.4, 0.4, 1., 1.]));
    assert_eq!(tint_of(Some(&serde_json::json!({"r": 0.25, "b": 2.0}))), Some([0.25, 1., 2., 1.]));
    let cancel = l.cancel.as_ref().unwrap();
    assert_eq!((cancel.at, cancel.hovered_frame), ([1075., 9.], 3));
    assert!(l.counter_tooltip.is_some());
    let at = |id| l.node_at(t.nodes.iter().find(|n| n.skill_id == id).unwrap());
    assert_eq!([at(6), at(10), at(109)], [Some([515., 296.]), Some([253., 296.]), Some([253., 654.])]);
    let mut off = t.nodes[0].clone();
    off.row = 7;
    assert_eq!(l.node_at(&off), None, "outside the layout's six rows");
}

#[test]
fn ranks_stay_unknown_unless_supplied() {
    let ranks = [(99u16, 3u8), (109, 0)];
    let s = SkillTreeState { class_code: "pal", class_index: 3, ranks: &ranks, effective: &[], remaining: None, requests: false, level: None, ranks_complete: false };
    assert_eq!([s.rank(99), s.rank(109), s.rank(6)], [Some(3), Some(0), None]);
    // The counter shows the total, in `grantedColor` above the hard rank and `lockedColor` below it
    // (STATIC). A skill the server lists at 0 with a bonus (an item-granted skill) shows it too (capture
    // shows Teleport 6 in blue); a skill missing from the list has no entry (capture shows empty boxes with +2 to all
    // skills). The blue icon needs points left (STATIC).
    use std::cmp::Ordering::{Equal, Greater, Less};
    let effective = [(99u16, 5u16), (109, 2), (6, 2)];
    let g = SkillTreeState { effective: &effective, remaining: Some(5), ..s };
    assert_eq!([g.counter(99), g.counter(109), g.counter(6)], [Some((5, Greater)), Some((2, Greater)), None]);
    assert_eq!([g.bonus_only(99), g.bonus_only(109), g.bonus_only(6)], [false, true, false]);
    assert!(!SkillTreeState { remaining: Some(0), ..g }.bonus_only(109), "no points left: drawn normally");
    assert!(!SkillTreeState { remaining: None, ..g }.bonus_only(109), "points unknown: no blue on a guess");
    let same = [(99u16, 3u16), (109, 0)];
    let n = SkillTreeState { effective: &same, ..g };
    assert_eq!([n.counter(99), n.counter(109)], [Some((3, Equal)), None]);
    assert!(!n.bonus_only(109));
    assert_eq!(SkillTreeState { effective: &[(99, 1)], ..s }.counter(99), Some((1, Less)), "a negative bonus: lockedColor");
    assert_eq!(SkillTreeState { effective: &[(99, 0)], ..s }.counter(99), Some((0, Less)), "hard 3, total 0: a red 0");
    assert_eq!(s.counter(99), Some((3, Equal)));
    let mut p = SkillTreePanel::default();
    assert_eq!((p.open, p.tab, p.hovered()), (false, 0, None));
    p.toggle();
    assert!(p.open);
}

#[test]
fn unavailable_follows_the_classic_tests() {
    // Maxed, level too low and prerequisite missing are the classic client's
    // one "cannot take a point" state (palette shift 5) while points are unspent, drawn with disabledButtonTint; with no
    // points the classic client dims only the skills the player does not own.
    let node = |skill_id, req_level, max_level, req_skills: Vec<u16>| TreeNode {
        skill_id,
        name: String::new(),
        class: "sor".into(),
        page: 1,
        row: 1,
        column: 1,
        icon_cel: 0,
        req_level,
        max_level,
        req_skills,
    };
    // Ice Bolt 20, Frost Nova 1, Glacial Spike 19; Ice Blast (45) unlisted = 0 in a complete list
    let ranks = [(39u16, 20u8), (44, 1), (55, 19)];
    let s = SkillTreeState {
        class_code: "sor",
        class_index: 1,
        ranks: &ranks,
        effective: &[(55, 21)],
        remaining: Some(1),
        requests: false,
        level: Some(30),
        ranks_complete: true,
    };
    use Unavailable as U;
    assert_eq!(s.unavailable(&node(39, 1, 0, vec![])), Some(U::Maxed), "maxlvl 0 = 20; the base rank decides");
    assert_eq!(s.unavailable(&node(55, 18, 20, vec![45])), Some(U::Prerequisite), "Ice Blast not learned");
    assert_eq!(s.unavailable(&node(55, 18, 20, vec![39])), Some(U::LevelTooLow), "18 + 19 > 30");
    assert_eq!(s.unavailable(&node(44, 6, 20, vec![])), None);
    assert_eq!(s.unavailable(&node(45, 6, 20, vec![39])), None, "unlisted = rank 0, Ice Bolt learned");
    // no points: owned skills (maxed or not, or with bonus ranks only) are normal, the others dimmed
    let none = SkillTreeState { remaining: Some(0), effective: &[(55, 21), (59, 2)], ..s };
    assert_eq!(none.unavailable(&node(39, 1, 0, vec![])), None, "maxed but owned");
    assert_eq!(none.unavailable(&node(55, 18, 20, vec![45])), None, "owned, prerequisite not checked");
    assert_eq!(none.unavailable(&node(59, 24, 20, vec![])), None, "bonus ranks only");
    assert_eq!(none.unavailable(&node(45, 6, 20, vec![39])), Some(U::NotOwned));
    // unknown inputs dim nothing
    let unknown = SkillTreeState { ranks_complete: false, level: None, ..s };
    assert_eq!(unknown.unavailable(&node(45, 6, 20, vec![])), None);
    assert_eq!(unknown.unavailable(&node(44, 6, 20, vec![45])), None);
    assert_eq!(unknown.unavailable(&node(39, 1, 0, vec![])), Some(U::Maxed));
    assert_eq!(SkillTreeState { remaining: None, ..s }.unavailable(&node(39, 1, 0, vec![])), None, "pass unknown");
    assert_eq!(SkillTreeState { ranks_complete: false, ..none }.unavailable(&node(45, 6, 20, vec![])), None);
    assert!(DISABLED_BUTTON_TINT[..3].iter().all(|&c| c > 0. && c < 1.));
}

#[test]
fn installed_tab_labels_wrap_like_ref_25() {
    // Tab names from the installed `@SkillCategory*` keys, sized by the
    // displayed text and font, wrapped by the game's rule (`game_wrap_lines`: hinted advances at the integer output
    // em against the truncated box width, equal fits). Retail capture (Sorceress, 3840 x 2160): "Cold Spells" and "Fire
    // Spells" on one line, "Lightning / Spells" on two. Second capture (2000 x 1125): "Lightning /
    // Spells" on two lines. At 1080 the hinted "Lightning Spells" is exactly the 130 px box, so one line.
    use crate::assets::{Assets, GameReader};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};
    let reader = GameReader::new().expect("the installed game files");
    let assets = Assets::load(Box::new(reader)).unwrap();
    let layout = SkillTreeLayout::load(&assets).unwrap();
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let input = Input::default();
    // FreeType 2.13.2 `FT_LOAD_RENDER` horiAdvance sums of the installed Exocet (CPU reference, skillui scratch
    // `tabwrap.py`), whole pixels: (text, em, width).
    let exocet = assets.font(crate::assets::Face::Exocet).unwrap();
    for (text, em, px) in [
        ("Lightning Spells", 15., 130),
        ("Lightning Spells", 16., 136),
        ("Lightning Spells", 31., 266),
        ("Poison and Bone", 15., 128),
        ("Offensive Auras", 15., 129),
        ("Defensive Auras", 16., 136),
        ("Shadow Disciplines", 31., 305),
    ] {
        assert_eq!(game_line_width_26_6(&exocet, em, 1., text), px << 6, "{text:?} at em {em}");
    }
    // (output size, expected lines per class and tab); None = not asserted.
    let expected: [([u32; 2], [[usize; 3]; 8]); 3] = [
        ([1920, 1080], [[2, 2, 2], [1, 1, 1], [1, 1, 1], [1, 1, 1], [1, 2, 1], [1, 1, 1], [1, 2, 1], [1, 1, 1]]),
        ([2000, 1125], [[2, 2, 2], [1, 2, 1], [1, 2, 1], [2, 2, 1], [1, 2, 1], [1, 1, 1], [1, 2, 1], [1, 1, 1]]),
        ([3840, 2160], [[2, 2, 2], [1, 2, 1], [1, 2, 1], [2, 2, 1], [1, 2, 1], [1, 1, 1], [1, 2, 1], [1, 1, 1]]),
    ];
    for ([w, h], want) in expected {
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h);
        ui.scale *= layout.panel_scale;
        for class in 0..8 {
            let mut lines = Vec::new();
            for (i, t) in layout.tab_texts.iter().enumerate() {
                let Some(key) = layout.tab_label(class, i as u8) else { continue };
                let text = ui.assets.text(key);
                let style = style_of(&t.style);
                let width = ui.text_width(&text, &style);
                let n = game_wrap_lines(&ui, &text, &style, t.rect.w * ui.scale).len();
                eprintln!("{w}x{h} class {class} tab {i} {text:?}: text {width:.1} rect {:.1} size {} -> {n} lines", t.rect.w * ui.scale, style.size);
                lines.push(n);
            }
            assert_eq!(lines, want[class], "{w}x{h} class {class}");
        }
    }
}

#[test]
fn installed_all_eight_classes_and_warlock_trees_match_layout() {
    use crate::character_panel::attack::{SKILLDESC, SKILLS};

    let files = d2r_assets::gamefiles::require();
    let read = |path: &str| String::from_utf8_lossy(&files.read(path).unwrap()).into_owned();
    let table = SkillTreeTable::parse(&read(SKILLS), &read(SKILLDESC)).unwrap();
    let assets = Assets::load(Box::new(crate::assets::GameReader::new().unwrap())).unwrap();
    let layout = SkillTreeLayout::load(&assets).unwrap();

    assert_eq!(layout.button_files.len(), 8);
    assert_eq!(layout.background_files.len(), 8);
    for (class_idx, code) in ["ama", "sor", "nec", "pal", "bar", "dru", "ass", "war"].into_iter().enumerate() {
        let mut total = 0usize;
        for tab in 0..TABS {
            let page = page_of_tab(tab).unwrap();
            let count = table.page(code, page).count();
            assert_eq!(count, 10, "{code} tab {tab} (page {page}) should have 10 skills");
            for node in table.page(code, page) {
                assert!(layout.node_at(node).is_some(), "{code} skill {} out of layout grid", node.skill_id);
            }
            let key = layout.tab_label(class_idx, tab).unwrap_or_else(|| panic!("{code} missing tab {tab} label"));
            let label = assets.text(key);
            assert!(!label.is_empty() && !label.starts_with('@'), "{code} tab {tab} unresolved key {key}");
            total += count;
        }
        assert_eq!(total, 30, "{code} should have 30 tree skills");
    }

    // Warlock (class 7): Tab 0 = Chaos (page 3), Tab 1 = Eldritch (page 2), Tab 2 = Demon (page 1).
    assert_eq!(layout.tab_label(7, 0).map(|k| assets.text(k)).as_deref(), Some("Chaos"));
    assert_eq!(layout.tab_label(7, 1).map(|k| assets.text(k)).as_deref(), Some("Eldritch"));
    assert_eq!(layout.tab_label(7, 2).map(|k| assets.text(k)).as_deref(), Some("Demon"));
    assert!(table.page("war", 3).any(|n| n.skill_id == 395 && n.name == "Miasma Bolt"));
    assert!(table.page("war", 3).any(|n| n.skill_id == 402 && n.name == "Abyss"));
    assert!(table.page("war", 2).any(|n| n.skill_id == 383 && n.name == "Levitate"));
    assert!(table.page("war", 1).any(|n| n.skill_id == 373 && n.name == "Summon Goatman"));
}

#[test]
fn classic_skill_tree_loads_retail_layout_4tile_grids_and_all_8_cancel_codes() {
    use crate::assets::{Assets, GameReader, UiMode};
    use crate::character_panel::attack::{SKILLDESC, SKILLS};
    use crate::draw::Tex;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let files = d2r_assets::gamefiles::require();
    let read = |path: &str| String::from_utf8_lossy(&files.read(path).unwrap()).into_owned();
    let table = SkillTreeTable::parse(&read(SKILLS), &read(SKILLDESC)).unwrap();
    let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
    let mode = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);

    assert_eq!(layout_file_for(UiMode::Hd), LAYOUT);
    assert_eq!(layout_file_for(mode), LAYOUT_CLASSIC);

    let layout = SkillTreeLayout::load_for(&assets, mode).unwrap();
    assert_eq!(layout.anchor, [0.5, 0.5]);
    assert_eq!(layout.skill_rows, [-226., -158., -90., -22., 47., 115.]);
    assert_eq!(layout.skill_columns, [15., 84., 153.]);
    assert_eq!(layout.button_files.len(), 8);
    assert_eq!(layout.background_files.len(), 8);
    assert_eq!(layout.cancel_position_x, [15., 100., 171.]);
    assert_eq!(layout.cancel_position_code, [321, 113, 131, 121, 313, 333, 231]);
    let base = layout.base_background.as_ref().expect("classic 4-tile base GridImageWidget");
    assert_eq!((base.at, base.start_frame, base.frames, base.rows), ([0., -240.], 0, 4, 2));
    assert_eq!(
        layout.tabs.iter().map(|t| (t.frame, t.background_grid)).collect::<Vec<_>>(),
        [(12, Some((4, 2))), (8, Some((4, 2))), (4, Some((4, 2)))]
    );
    let cancel = layout.cancel.as_ref().expect("classic Cancel button");
    assert_eq!(cancel.frames, Frames { normal: 10, pressed: 11, disabled: 10, hovered: 10 });

    // Every classic class's cancel button stays clear of row-6 skills across all 3 tabs.
    let mut eight_class = layout.clone();
    eight_class.cancel_position_code.push(212);
    for (class_idx, code) in ["ama", "sor", "nec", "pal", "bar", "dru", "ass", "war"].into_iter().enumerate() {
        for tab in 0..TABS {
            let cx = eight_class.cancel_at(class_idx, tab).unwrap()[0];
            let page = page_of_tab(tab).unwrap();
            for node in table.page(code, page).filter(|n| n.row == 6) {
                let nx = eight_class.node_at(node).unwrap()[0];
                assert!(cx + 32. <= nx || nx + 48. <= cx, "{code} tab {tab}: cancel x={cx} overlaps skill x={nx}");
            }
        }
    }
    // Check exact expected x per tab for Amazon (321), Sorceress (113), Warlock (212), and retail 7-entry fallback.
    assert_eq!((0..3).map(|t| eight_class.cancel_at(0, t).unwrap()[0]).collect::<Vec<_>>(), [15., 100., 171.]);
    assert_eq!((0..3).map(|t| eight_class.cancel_at(1, t).unwrap()[0]).collect::<Vec<_>>(), [171., 15., 15.]);
    assert_eq!((0..3).map(|t| eight_class.cancel_at(7, t).unwrap()[0]).collect::<Vec<_>>(), [100., 15., 100.]);
    assert_eq!(layout.cancel_at(7, 0).unwrap()[0], 15., "7-entry retail array falls back to Cancel rect.x");

    // Draw classic panel for each tab and verify 8 heterogeneous DC6 background tiles (4 base + 4 active tab).
    let mut fonts = Fonts::new(&assets).unwrap();
    let input = Input { cursor: [-1., -1.], ..Default::default() };
    let mut st = UiState::default();
    let bg_sheet = assets.sheet_for(mode, &layout.background_files[0]).expect("skltree_a_back.dc6");
    let state = SkillTreeState {
        class_code: "ama",
        class_index: 0,
        ranks: &[(10, 1)],
        effective: &[],
        remaining: Some(3),
        requests: true,
        level: Some(12),
        ranks_complete: true,
    };
    let scale = 1.8f32;
    for (tab, expected_start) in [(0u8, 12u32), (1, 8), (2, 4)] {
        let mut panel = SkillTreePanel { open: true, tab, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080).with_mode(mode);
        let b = SkillTreePanel::bounds(&ui, &layout);
        assert!((b.x - 960.).abs() < 1e-2 && (b.w - 400. * scale).abs() < 1e-2 && (b.h - 550. * scale).abs() < 1e-2, "{b:?}");
        let _ = panel.draw(&mut ui, &layout, &table, &state);
        let (list, _, _) = ui.finish();

        let bg_quads: Vec<_> = list
            .quads
            .iter()
            .filter(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/skltree_a_back.dc6")))
            .collect();
        assert_eq!(bg_quads.len(), 8, "tab {tab}: 4 base tiles + 4 tab tiles");
        for i in 0..4u32 {
            assert_eq!(bg_quads[i as usize].src, bg_sheet.frame_uv(i));
            assert_eq!(bg_quads[(4 + i) as usize].src, bg_sheet.frame_uv(expected_start + i));
        }
        // Skill icons draw at native 48x48 classic size.
        let icon_quad = list
            .quads
            .iter()
            .find(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/amskillicon.dc6")))
            .expect("classic 48x48 skill icon");
        assert!((icon_quad.dst[2] - 48. * scale).abs() < 1e-2 && (icon_quad.dst[3] - 48. * scale).abs() < 1e-2);
        // Cancel button draws frame 10 of buysellbtn.dc6 at the class/tab cancelPositionX.
        let cancel_quad = list
            .quads
            .iter()
            .find(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/buysellbtn.dc6")))
            .expect("classic buysellbtn cancel");
        let buysell = assets.sheet_for(mode, "PANEL\\buysellbtn").unwrap();
        assert_eq!(cancel_quad.src, buysell.frame_uv(10));
        let want_cx = 960. + layout.cancel_at(0, tab).unwrap()[0] * scale;
        assert!((cancel_quad.dst[0] - want_cx).abs() < 1e-2, "tab {tab}: cancel x {} vs {want_cx}", cancel_quad.dst[0]);
    }

    // Empty textTab0..2 strings suppress all tab title text draws.
    let mut no_tab_text = layout.clone();
    no_tab_text.tab_labels = vec![vec!["".into(); 8]; 3];
    no_tab_text.remaining_label = None;
    no_tab_text.counter = None;
    no_tab_text.rank_template = None;
    let mut panel = SkillTreePanel { open: true, tab: 0, ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080).with_mode(mode);
    let _ = panel.draw(&mut ui, &no_tab_text, &table, &state);
    let (list, _, _) = ui.finish();
    assert!(!list.quads.iter().any(|q| matches!(q.tex, Tex::Glyphs)), "empty textTab0..2 must draw zero glyphs");

    // Clicking the classic Cancel button at its dynamic cancelPositionX closes the panel.
    let cx = 960. + (layout.cancel_at(0, 1).unwrap()[0] + 16.) * scale;
    let cy = 540. + (145. + 16.) * scale;
    let mut panel = SkillTreePanel { open: true, tab: 1, ..Default::default() };
    let mut click_st = UiState::default();
    let press = Input { cursor: [cx, cy], down: true, pressed: true, ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &press, &mut click_st, 1920, 1080).with_mode(mode);
    assert_eq!(panel.draw(&mut ui, &layout, &table, &state), None);
    let release = Input { cursor: [cx, cy], released: true, ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &release, &mut click_st, 1920, 1080).with_mode(mode);
    assert_eq!(panel.draw(&mut ui, &layout, &table, &state), Some(SkillTreeEvent::Close));
    assert!(!panel.open);
}

#[test]
fn classic_skill_counter_and_tooltips_scale_to_classic_units() {
    use crate::assets::{Assets, GameReader, UiMode};
    use crate::character_panel::attack::{SKILLDESC, SKILLS};
    use crate::draw::Tex;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let files = d2r_assets::gamefiles::require();
    let read = |path: &str| String::from_utf8_lossy(&files.read(path).unwrap()).into_owned();
    let table = SkillTreeTable::parse(&read(SKILLS), &read(SKILLDESC)).unwrap();
    let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
    let mode = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);
    let scale = 1.8f32;

    let layout = SkillTreeLayout::load_for(&assets, mode).unwrap();
    let counter = layout.counter.as_ref().expect("classic SkillCounter");
    let hd_style = text_box_style(counter, UiMode::Hd);
    let classic_style = text_box_style(counter, mode);
    let expected = hd_style.size * (mode.layout_height() / crate::ui::LAYOUT_HEIGHT);
    assert_eq!(hd_style.size, 28.0);
    assert!((classic_style.size - expected).abs() < 1e-3, "got {} expected {expected}", classic_style.size);
    assert!(classic_style.size < 14.0, "scaled SkillCounter font {} must fit inside 28-unit box", classic_style.size);

    let mut fonts = Fonts::new(&assets).unwrap();
    let state = SkillTreeState {
        class_code: "ama",
        class_index: 0,
        ranks: &[(10, 1)],
        effective: &[],
        remaining: Some(3),
        requests: true,
        level: Some(12),
        ranks_complete: true,
    };
    let cx = 960. + (layout.cancel_at(0, 0).unwrap()[0] + 16.) * scale;
    let cy = 540. + (145. + 16.) * scale;
    let mut panel = SkillTreePanel { open: true, tab: 0, ..Default::default() };
    let mut st = UiState::default();
    let hover = Input { cursor: [cx, cy], ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &hover, &mut st, 1920, 1080).with_mode(mode);
    let _ = panel.draw(&mut ui, &layout, &table, &state);
    let (list, _, _) = ui.finish();
    let tip_bg = list.quads.iter().rev().find(|q| matches!(q.tex, Tex::White)).expect("classic cancel tooltip background");
    let tip_h_layout = tip_bg.dst[3] / scale;
    assert!(tip_h_layout > 8. && tip_h_layout < 32., "classic tooltip height should be compact in layout units, got {tip_h_layout}");
}
