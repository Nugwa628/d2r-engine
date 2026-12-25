//! Quest Log panel CPU tests.
//! - `installed_*`: the original layouts, profile and `quests.json` read from the local game (GameFiles or CASC,
//!   `D2R_GAME`); skipped with a note when no game files are found. Expected values: host 3.3.93847.
//! - the others: small authored fixtures for the pure logic (no game data).
use std::collections::HashMap;

use super::*;
use crate::assets::{Files, GameReader};
use crate::jsonc::parse;

// ---- installed data ----

fn installed() -> (Assets, GameReader) {
    let reader = || GameReader::new().unwrap_or_else(|e| panic!("the installed game files: {e}"));
    let assets = Assets::load(Box::new(reader())).unwrap_or_else(|e| panic!("installed UI assets: {e}"));
    (assets, reader())
}

#[test]
fn installed_layouts_place_tabs_quests_and_widgets() {
    let (assets, _) = installed();
    let o = QuestLogLayout::load(&assets, Variant::Original).unwrap();
    let x = QuestLogLayout::load(&assets, Variant::Expansion).unwrap();
    for l in [&o, &x] {
        assert_eq!((l.rect.x, l.rect.y, l.rect.w), (236., -651., 1162.));
        assert_eq!((l.grid_columns.as_slice(), l.grid_rows.as_slice()), ([190., 497., 805.].as_slice(), [312., 617.].as_slice()));
        assert_eq!(l.tabs.message.as_deref(), Some(SELECT_TAB_MESSAGE));
        // Quest3 = act I quest 4 (The Search for Cain) third in the first row, icon a1q3; Quest2 below it, icon a1q5
        let (page, b) = l.button(3).unwrap();
        assert_eq!((page, b.grid, b.at, b.icon.as_str()), (0, [2, 0], [805., 312.], "QuestIcons\\a1q3"));
        assert_eq!((b.quest.act, b.quest.number, b.quest.record), (1, 4, 4));
        assert_eq!(l.button(2).map(|(_, b)| (b.at, b.icon.as_str())), Some(([497., 617.], "QuestIcons\\a1q5")));
        // The Golden Bird first on the act III page
        assert_eq!(l.pages[2].buttons[0].quest, LogQuest { log_index: 15, act: 3, number: 4, record: 20 });
        let (_, b) = l.button(11).unwrap();
        assert_eq!(b.children.iter().map(|c| (c.name.as_deref(), c.at)).collect::<Vec<_>>(), vec![(Some("TalRashaSymbol"), [-322., 458.])]);
        // the unnamed act IV cover, once although both expansion and original list it
        assert_eq!(l.pages[3].images.iter().map(|i| (i.file.as_str(), i.at)).collect::<Vec<_>>(), vec![("PANEL\\Quest_Log\\QLPanelCover", [82., 528.])]);
        assert_eq!((l.short_description.rect.w, l.short_description.rect.h), (600., 0.));
        assert_eq!(l.cancel.as_ref().and_then(|c| c.message.as_deref()), Some(CLOSE_MESSAGE));
        let s = l.speech.as_ref().unwrap();
        assert_eq!((s.label.as_deref(), s.message.as_deref()), (Some("@playQuestDialogue"), Some(PLAY_DIALOGUE_MESSAGE)));
    }
    assert_eq!(o.pages.iter().map(|p| p.buttons.len()).collect::<Vec<_>>(), vec![6, 6, 6, 3]);
    assert_eq!((o.tabs.file.as_str(), o.tabs.rect(3)), ("PANEL\\Quest_Log\\QuestLogTab_Classic", LRect { x: 75. + 3. * 254., y: 148., w: 253., h: 70. }));
    assert_eq!(x.pages.iter().map(|p| p.buttons.len()).collect::<Vec<_>>(), vec![6, 6, 6, 3, 6]);
    assert_eq!((x.tabs.file.as_str(), x.tabs.rect(4)), ("PANEL\\Quest_Log\\QuestLogTab", LRect { x: 75. + 4. * 203., y: 148., w: 205., h: 70. }));
    let (page, b) = x.button(22).unwrap();
    assert_eq!((page, b.at, b.icon.as_str(), b.quest.record), (4, [497., 312.], "QuestIcons\\a5q2", 36));
    assert!(o.button(21).is_none());
}

#[test]
fn installed_quest_names_follow_the_widget_numbers() {
    let (assets, reader) = installed();
    let names = QuestNames::load(|p| reader.read(p), DEFAULT_LANGUAGE).unwrap();
    let x = QuestLogLayout::load(&assets, Variant::Expansion).unwrap();
    // every button of the log has an installed name
    for page in &x.pages {
        for b in &page.buttons {
            assert!(names.name(&b.quest).is_some_and(|n| !n.is_empty()), "{}", b.quest.name_key());
        }
    }
    assert_eq!(names.name(&LogQuest::from_log_index(3).unwrap()), Some("The Search for Cain"));
    assert_eq!(names.name(&LogQuest::from_log_index(2).unwrap()), Some("Tools of the Trade"));
    assert_eq!(names.name(&LogQuest::from_log_index(15).unwrap()), Some("The Golden Bird"));
    // another installed column of the same table
    let de = QuestNames::load(|p| reader.read(p), "deDE").unwrap();
    assert_eq!(de.name(&LogQuest::from_log_index(3).unwrap()), Some("Die Suche nach Cain"));
}

// ---- authored fixtures ----

/// A two-page base and a three-page `basedOn` layout with the merge cases the installed pair uses: a named child
/// overriding fields, a page added by the derived file, an unnamed image listed by both.
fn fixture_assets() -> Assets {
    let profile = Profile::from_value(parse(r#"{ "PanelRect": { "x": 10, "y": 20, "width": 400, "height": 300 } }"#).unwrap());
    let a = Assets::synthetic(profile, Vec::new(), HashMap::new());
    let cover = r#"{ "type": "ImageWidget", "fields": { "rect": { "x": 5, "y": 6 }, "filename": "Cover" } }"#;
    a.insert_layout(ORIGINAL, parse(&format!(r#"{{ "type": "QuestLogPanel", "name": "Base",
      "fields": {{ "anchor": {{ "x": 0, "y": 0.5 }}, "rect": "$PanelRect", "gridColumnPositions": [10, 50], "gridRowPositions": [100] }},
      "children": [
        {{ "type": "TabBarWidget", "name": "Tabs", "fields": {{ "rect": {{ "x": 1, "y": 2 }}, "tabCount": 2, "filename": "TabA",
            "activeFrames": [0, 0], "inactiveFrames": [1, 1], "textStrings": ["a", "b"], "tabSize": {{ "x": 30, "y": 10 }}, "tabPadding": {{ "x": 2, "y": 0 }},
            "onSwitchTabMessage": "QuestLogPanelMessage:SelectTab" }} }},
        {{ "type": "Widget", "name": "Tab0", "children": [
            {{ "type": "QuestLogButtonWidget", "name": "Quest1", "fields": {{ "gridPosition": {{ "x": 0, "y": 0 }}, "filename": "IconB" }} }},
            {{ "type": "QuestLogButtonWidget", "name": "Quest0", "fields": {{ "gridPosition": {{ "x": 1, "y": 0 }}, "filename": "IconA" }},
              "children": [ {{ "type": "ImageWidget", "name": "Mark", "fields": {{ "rect": {{ "x": -1, "y": 3 }}, "filename": "MarkFile" }} }} ] }} ] }},
        {{ "type": "Widget", "name": "Tab1", "children": [
            {{ "type": "QuestLogButtonWidget", "name": "Quest6", "fields": {{ "gridPosition": {{ "x": 0, "y": 0 }}, "filename": "IconC" }} }}, {cover} ] }},
        {{ "type": "TextBoxWidget", "name": "ShortDescription", "fields": {{ "rect": {{ "x": 7, "y": 8, "width": 90 }} }} }},
        {{ "type": "TextBoxWidget", "name": "LongDescription", "fields": {{ "rect": {{ "x": 7, "y": 30, "width": 90, "height": 40 }} }} }},
        {{ "type": "ButtonWidget", "name": "Cancel", "fields": {{ "rect": {{ "x": 99, "y": 1 }}, "filename": "Close", "hoveredFrame": 3,
            "onClickMessage": "QuestLogPanelMessage:Close" }} }} ] }}"#)).unwrap());
    a.insert_layout(EXPANSION, parse(&format!(r#"{{ "basedOn": "QuestLogPanelOriginalHD.json", "type": "QuestLogPanel", "name": "Derived",
      "children": [
        {{ "type": "TabBarWidget", "name": "Tabs", "fields": {{ "tabCount": 3, "filename": "TabB", "textStrings": ["a", "b", "c"], "tabPadding": {{ "x": -1, "y": 0 }} }} }},
        {{ "type": "Widget", "name": "Tab0", "children": [ {{ "type": "QuestLogButtonWidget", "name": "Quest1" }}, {{ "type": "QuestLogButtonWidget", "name": "Quest0" }} ] }},
        {{ "type": "Widget", "name": "Tab1", "children": [ {{ "type": "QuestLogButtonWidget", "name": "Quest6" }}, {cover} ] }},
        {{ "type": "Widget", "name": "Tab2", "children": [
            {{ "type": "QuestLogButtonWidget", "name": "Quest21", "fields": {{ "gridPosition": {{ "x": 1, "y": 0 }}, "filename": "IconD" }} }} ] }},
        {{ "type": "TextBoxWidget", "name": "ShortDescription" }},
        {{ "type": "TextBoxWidget", "name": "LongDescription" }},
        {{ "type": "ButtonWidget", "name": "Cancel" }} ] }}"#)).unwrap());
    a
}

#[test]
fn fixture_layouts_read_tabs_grid_children_and_merge() {
    let a = fixture_assets();
    let o = QuestLogLayout::load(&a, Variant::Original).unwrap();
    assert_eq!((o.anchor, o.rect.x, o.rect.w), ([0., 0.5], 10., 400.));
    assert_eq!((o.tabs.count(), o.tabs.file.as_str(), o.tabs.rect(1)), (2, "TabA", LRect { x: 1. + 32., y: 2., w: 30., h: 10. }));
    assert_eq!(o.pages.iter().map(|p| p.buttons.len()).collect::<Vec<_>>(), vec![2, 1]);
    // the widget number, not the list order, names the quest; the grid places it
    let (page, b) = o.button(0).unwrap();
    assert_eq!((page, b.grid, b.at, b.icon.as_str()), (0, [1, 0], [50., 100.], "IconA"));
    assert_eq!(b.children.iter().map(|c| (c.name.as_deref(), c.at)).collect::<Vec<_>>(), vec![(Some("Mark"), [-1., 3.])]);
    assert_eq!(o.pages[0].buttons[0].quest.log_index, 1);
    assert_eq!(o.short_description.rect.h, 0.);
    assert!(o.speech.is_none());
    assert_eq!(o.cancel.as_ref().map(|c| (c.at, c.frames.hovered)), Some(([99., 1.], 3)));
    let x = QuestLogLayout::load(&a, Variant::Expansion).unwrap();
    // fields the derived file leaves out come from the base
    assert_eq!((x.tabs.count(), x.tabs.file.as_str(), x.tabs.rect(2)), (3, "TabB", LRect { x: 1. + 2. * 29., y: 2., w: 30., h: 10. }));
    assert_eq!(x.tabs.message.as_deref(), Some(SELECT_TAB_MESSAGE));
    assert_eq!(x.pages.iter().map(|p| p.buttons.len()).collect::<Vec<_>>(), vec![2, 1, 1]);
    assert_eq!(x.button(0).map(|(_, b)| (b.at, b.children.len())), Some(([50., 100.], 1)));
    assert_eq!(x.button(21).map(|(p, b)| (p, b.at, b.quest.record)), Some((2, [50., 100.], 35)));
    // the unnamed image listed by both files is kept once
    assert_eq!(x.pages[1].images.iter().map(|i| (i.file.as_str(), i.at)).collect::<Vec<_>>(), vec![("Cover", [5., 6.])]);
    // ui (ZIP 47d bug D): every drawn sheet is listed once for the prefetch (tab bar, icons, children, covers)
    let files = x.sheet_files();
    for f in ["TabB", "IconA", "Cover", x.button(0).unwrap().1.children[0].file.as_str()] {
        assert!(files.contains(&f), "{f} in {files:?}");
    }
    assert!(files.windows(2).all(|w| w[0] < w[1]), "sorted and unique: {files:?}");
}

#[test]
fn fixture_layout_errors_are_reported() {
    let a = fixture_assets();
    let mut bad = (*a.layout(ORIGINAL)).clone();
    bad["children"][1]["children"][0]["fields"]["gridPosition"]["y"] = 1.into();
    assert!(QuestLogLayout::from_tree(&bad, &a.profile, Variant::Original).unwrap_err().contains("outside the grid"));
    bad["children"][1]["children"][0]["name"] = "Quest27".into();
    assert!(QuestLogLayout::from_tree(&bad, &a.profile, Variant::Original).unwrap_err().contains("unknown quest button"));
    assert!(QuestLogLayout::from_tree(&parse(r#"{ "type": "Widget" }"#).unwrap(), &a.profile, Variant::Original).is_err());
}

#[test]
fn log_quests_map_to_acts_names_records_and_quest_ids() {
    let all: Vec<LogQuest> = (0..LOG_QUESTS).map(|i| LogQuest::from_log_index(i).unwrap()).collect();
    assert_eq!(LogQuest::from_log_index(LOG_QUESTS), None);
    let records: Vec<u8> = all.iter().map(|q| q.record).collect();
    let expected: Vec<u8> = (1..=6).chain(9..=14).chain(17..=22).chain(25..=27).chain(35..=40).collect();
    assert_eq!(records, expected);
    assert_eq!((all[0].name_key(), all[20].name_key(), all[26].name_key()), ("qstsa1q1".into(), "qstsa4q3".into(), "qstsa5q6".into()));
    let ids: Vec<u8> = (1..=6).chain(8..=13).chain(15..=20).chain(22..=24).chain(31..=36).collect();
    assert_eq!(ids.iter().map(|&i| record_of_quest_id(i).unwrap()).collect::<Vec<_>>(), expected);
    for gossip_or_unused in [0, 7, 14, 21, 25, 30, 37] {
        assert_eq!(record_of_quest_id(gossip_or_unused), None);
    }
}

#[test]
fn quest_record_and_messages_decode() {
    let mut bytes = [0u8; QUEST_RECORD_BYTES];
    // record index 1: bits 16 + 2 (started) and 16 + 15 (completed before); index 40: bit 640 = byte 80 bit 0
    bytes[2] = 0b0000_0100;
    bytes[3] = 0b1000_0000;
    bytes[80] = 1;
    let r = QuestRecord::from_bytes(&bytes).unwrap();
    assert_eq!(r.word(1), Some(0x8004));
    assert_eq!((r.flag(1, QuestFlag::Started), r.flag(1, QuestFlag::CompletedBefore), r.flag(1, QuestFlag::RewardGranted)), (Some(true), Some(true), Some(false)));
    assert_eq!((r.flag(40, QuestFlag::RewardGranted), r.word(48)), (Some(true), None));
    assert_eq!(QuestRecord::from_bytes(&bytes[..95]), None);
    let mut payload = vec![PLAYER_RECORD_UNIT_TYPE, 0, 0, 0, 0, 0];
    payload.extend_from_slice(&bytes);
    let m = QuestInfoMessage::parse(&payload).unwrap();
    assert_eq!((m.unit_type, m.unit_guid, m.terminate_type, m.player_record()), (6, 0, 0, Some(&r)));
    payload[0] = 0;
    payload[1] = 7;
    let m = QuestInfoMessage::parse(&payload).unwrap();
    assert_eq!((m.unit_guid, m.player_record()), (7, None));
    assert_eq!(QuestInfoMessage::parse(&payload[..101]), None);
    // 0x52 and 0x5D
    let mut list = QuestStatusList::parse(&[0u8; QUEST_STATUS_COUNT]).unwrap();
    assert_eq!(QuestStatusList::parse(&[0u8; 40]), None);
    let u = QuestStatusUpdate::parse(&[32, 0x81, 5, 3, 1]).unwrap();
    assert_eq!((u.quest_id, u.flags, u.status, u.count, u.record()), (32, 0x81, 5, 0x0103, Some(36)));
    assert!(list.apply(&u));
    assert_eq!(list.get(36), Some(5));
    assert!(!list.apply(&QuestStatusUpdate { quest_id: 0, flags: 0, status: 9, count: 0 }));
    assert_eq!(QuestStatusUpdate::parse(&[1, 2, 3, 4]), None);
    // 0x50
    let msg = |id: u8, v: [u8; 12]| [&[id, 0][..], &v[..]].concat();
    assert_eq!(
        QuestProgressMessage::parse(&msg(1, [4, 0, 2, 0, 9, 0, 0, 0, 0, 0, 0, 0])),
        Some(QuestProgressMessage::Counts { monsters_left: 4, tomb_level_offset: 2, soldiers_left: 9 })
    );
    assert_eq!(QuestProgressMessage::parse(&msg(4, [3, 0, 1, 0, 4, 0, 0, 0, 2, 0, 0, 0])), Some(QuestProgressMessage::StoneOrder([3, 1, 4, 0, 2])));
    assert_eq!(QuestProgressMessage::parse(&msg(13, [6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])), Some(QuestProgressMessage::TombLevelOffset(6)));
    assert!(matches!(QuestProgressMessage::parse(&msg(9, [0; 12])), Some(QuestProgressMessage::Other { quest_id: 9, .. })));
    assert_eq!(QuestProgressMessage::parse(&[1, 0, 0]), None);
}

#[test]
fn quest_names_read_the_requested_column() {
    let json = "\u{feff}[{\"id\":1,\"Key\":\"qstsa1q4\",\"enUS\":\"Name four\",\"deDE\":\"Name vier\"},{\"id\":2,\"Key\":\"qstsa5q2\",\"enUS\":\"Name five two\"}]";
    let en = QuestNames::parse(json, DEFAULT_LANGUAGE).unwrap();
    let de = QuestNames::parse(json, "deDE").unwrap();
    let four = LogQuest::from_log_index(3).unwrap();
    assert_eq!((en.name(&four), de.name(&four)), (Some("Name four"), Some("Name vier")));
    assert_eq!(en.name(&LogQuest::from_log_index(22).unwrap()), Some("Name five two"));
    // a missing column or key gives no name
    assert_eq!((de.name(&LogQuest::from_log_index(22).unwrap()), en.name(&LogQuest::from_log_index(0).unwrap())), (None, None));
    let read = |p: &str| if p == QUESTS_STRINGS { Ok(json.as_bytes().to_vec()) } else { Err("missing".to_string()) };
    assert_eq!(QuestNames::load(read, DEFAULT_LANGUAGE).unwrap().len(), 2);
    assert!(QuestNames::load(|_| Err("missing".to_string()), DEFAULT_LANGUAGE).is_err());
}

#[test]
fn selection_follows_the_layout_pages() {
    let a = fixture_assets();
    let x = QuestLogLayout::load(&a, Variant::Expansion).unwrap();
    let o = QuestLogLayout::load(&a, Variant::Original).unwrap();
    let mut p = QuestLogPanel::default();
    assert!(!p.is_open());
    p.toggle();
    assert!(p.is_open());
    assert!(p.select(&x, 6));
    assert_eq!((p.tab(), p.selected().map(|q| q.record)), (1, Some(9)));
    // a quest the base layout does not show
    assert!(!p.select(&o, 21));
    p.set_tab(1);
    assert!(p.selected().is_some());
    p.set_tab(2);
    assert_eq!((p.tab(), p.selected()), (2, None));
}

#[test]
fn completed_quests_use_the_gray_end_of_the_fade() {
    // skillui, user observation 2026-11-28: completed quests are drawn gray (ref 30; frames 15..24 are gray).
    let mut bytes = [0u8; QUEST_RECORD_BYTES];
    bytes[2] = 1 << QuestFlag::RewardGranted as u8; // record 1 (Den of Evil) completed
    bytes[4] = 1 << QuestFlag::Started as u8; // record 2 started only
    let player = QuestRecord::from_bytes(&bytes).unwrap();
    let client = progress::QuestLogClient::default();
    let p = progress::QuestProgress { player: &player, game: None, client: &client, multiplayer: None, stale: &[] };
    assert_eq!(completed_icon_frame(Some(&p), 1), Some(COMPLETED_ICON_FRAME));
    assert_eq!(completed_icon_frame(Some(&p), 2), None);
    assert_eq!(completed_icon_frame(None, 1), None, "no confirmed record: the static frame");
    assert_eq!(completed_icon_frame(Some(&p), 200), None);
}

#[test]
fn installed_quest_log_switches_act_tabs_and_hovers_quest_title() {
    use crate::draw::Tex;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let (assets, reader) = installed();
    let layout = QuestLogLayout::load(&assets, Variant::Expansion).unwrap();
    let names = QuestNames::load(|p| reader.read(p), DEFAULT_LANGUAGE).unwrap();
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let mut panel = QuestLogPanel::default();
    panel.set_open(true);
    let view = QuestLogView::default();

    // Switch through Act I..V tabs by clicking each tab rect, verifying every Act tab opens and selects cleanly.
    let s = 1080. / 2160. * layout.panel_scale;
    let origin = {
        let input = Input::default();
        let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        QuestLogPanel::origin(&ui, &layout)
    };
    for tab in [1usize, 2, 3, 4, 0] {
        let r = layout.tabs.rect(tab);
        let center = [origin[0] + (r.x + r.w * 0.5) * s, origin[1] + (r.y + r.h * 0.5) * s];
        let press = Input { cursor: center, pressed: true, down: true, ..Input::default() };
        {
            let mut ui = Ui::new(&assets, &mut fonts, &press, &mut state, 1920, 1080);
            let _ = panel.draw(&mut ui, &layout, &names, &view);
        }
        let release = Input { cursor: center, released: true, ..Input::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &release, &mut state, 1920, 1080);
        assert_eq!(panel.draw(&mut ui, &layout, &names, &view), Some(QuestLogAction::SelectTab(tab)));
        assert_eq!(panel.tab(), tab);
    }

    // Hover Quest0 (Den of Evil) on Act I tab -> emits localized quest title tooltip.
    let q0 = &layout.pages[0].buttons[0];
    let sh = assets.sheet(&q0.icon).unwrap();
    let q0_center = [
        origin[0] + (q0.at[0] + sh.frame_w as f32 * 0.5) * s,
        origin[1] + (q0.at[1] + sh.h as f32 * 0.5) * s,
    ];
    let hover = Input { cursor: q0_center, ..Input::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &hover, &mut state, 1920, 1080);
    assert_eq!(panel.draw(&mut ui, &layout, &names, &view), None);
    assert!(
        ui.top.quads.iter().any(|q| matches!(q.tex, Tex::White)),
        "hovering Act I Quest0 icon should display localized quest title tooltip"
    );
}

#[test]
fn installed_tal_rasha_symbol_hides_during_quest_speech_replay_and_classic_hides_act_five() {
    use crate::draw::Tex;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let (assets, reader) = installed();
    let classic = QuestLogLayout::load(&assets, Variant::Original).unwrap();
    let expansion = QuestLogLayout::load(&assets, Variant::Expansion).unwrap();
    let names = QuestNames::load(|p| reader.read(p), DEFAULT_LANGUAGE).unwrap();

    // Classic edition exposes Acts I..IV only and hides the Act V tab.
    assert_eq!(classic.tabs.count(), 4);
    assert_eq!(classic.pages.len(), 4);
    assert!(classic.button(21).is_none());
    assert_eq!(expansion.tabs.count(), 5);
    assert_eq!(expansion.pages.len(), 5);

    // Selecting The Seven Tombs with the Horadric Staff placed draws the Tal Rasha symbol,
    // and hiding the description for scrolling NPC speech replay suppresses the symbol too.
    let mut bytes = [0u8; QUEST_RECORD_BYTES];
    bytes[usize::from(12u8) * 2] = 1 << QuestFlag::RewardGranted as u8;
    let player = QuestRecord::from_bytes(&bytes).unwrap();
    let mut client = progress::QuestLogClient::default();
    let mut status = [0u8; QUEST_STATUS_COUNT];
    status[usize::from(progress::TOMB_RECORD)] = 1;
    client.apply_52(&status);
    client.apply_50(1, [0, 3, 0, 0, 0, 0]);
    let prog = progress::QuestProgress {
        player: &player,
        game: None,
        client: &client,
        multiplayer: None,
        stale: &[],
    };
    let (_, tomb_btn) = expansion.button(11).unwrap();
    let sym_file = tomb_btn
        .children
        .iter()
        .find(|c| c.name.as_deref() == Some(TAL_RASHA_SYMBOL))
        .expect("TalRashaSymbol child")
        .file
        .clone();
    let sym_sheet = assets.sheet(&sym_file).expect("TalRashaSymbol sheet");

    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let mut panel = QuestLogPanel::default();
    panel.set_open(true);
    assert!(panel.select(&expansion, 11));

    let count_symbol = |hide_description: bool, fonts: &mut Fonts, state: &mut UiState, panel: &mut QuestLogPanel| {
        let input = Input::default();
        let mut ui = Ui::new(&assets, fonts, &input, state, 1920, 1080);
        let view = QuestLogView {
            progress: Some(prog),
            hide_description,
            dialogue_available: true,
            ..QuestLogView::default()
        };
        let _ = panel.draw(&mut ui, &expansion, &names, &view);
        ui.list
            .quads
            .iter()
            .filter(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &sym_sheet)))
            .count()
    };

    assert_eq!(count_symbol(false, &mut fonts, &mut state, &mut panel), 1);
    assert_eq!(count_symbol(true, &mut fonts, &mut state, &mut panel), 0);
}

#[test]
fn classic_4x3_and_widescreen_place_quest_log_inside_left_border_opening() {
    use crate::assets::UiMode;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let (assets, reader) = installed();
    let layout = QuestLogLayout::load(&assets, Variant::Expansion).unwrap();
    let names = QuestNames::load(|p| reader.read(p), DEFAULT_LANGUAGE).unwrap();
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let input = Input::default();

    let mode_4x3 = UiMode::classic(Rect::new(240.0, 0.0, 1440.0, 1080.0), [800.0, 600.0]);
    let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode_4x3);
    let bounds = QuestLogPanel::bounds(&ui, &layout);
    assert!((bounds.x - 384.0).abs() < 0.5 && (bounds.right() - 960.0).abs() < 0.5, "4:3 horizontal bounds: {bounds:?}");
    assert!((bounds.y - 108.0).abs() < 0.5 && (bounds.bottom() - 885.6).abs() < 0.5, "4:3 vertical bounds: {bounds:?}");

    let (origin, scale) = QuestLogPanel::placement(&ui, &layout);
    assert!(origin[0] >= bounds.x - 0.5 && origin[1] >= bounds.y - 0.5, "origin inside opening: {origin:?} vs {bounds:?}");
    assert!(origin[0] + layout.click_catcher.w * scale <= bounds.right() + 0.5);
    assert!(origin[1] + layout.click_catcher.h * scale <= bounds.bottom() + 0.5);

    let mut panel = QuestLogPanel::default();
    panel.set_open(true);
    let _ = panel.draw(&mut ui, &layout, &names, &QuestLogView::default());
    assert_eq!(ui.mode, mode_4x3, "draw restores Classic mode");
    let min_x = ui.list.quads.iter().map(|q| q.dst[0]).fold(f32::INFINITY, f32::min);
    let max_x = ui.list.quads.iter().map(|q| q.dst[0] + q.dst[2]).fold(f32::NEG_INFINITY, f32::max);
    assert!(min_x >= 383.5 && max_x <= 960.5, "no hinge or quad spills past 4:3 left opening: [{min_x}, {max_x}]");

    let mode_ws = UiMode::classic(Rect::new(0.0, 0.0, 1920.0, 1080.0), [1066.0, 600.0]);
    let ui_ws = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode_ws);
    let bounds_ws = QuestLogPanel::bounds(&ui_ws, &layout);
    assert!((bounds_ws.x - 144.0).abs() < 0.5 && (bounds_ws.right() - 720.0).abs() < 0.5, "widescreen left opening: {bounds_ws:?}");
}
