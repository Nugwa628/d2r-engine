//! Waypoints panel CPU tests.
//! - `installed_*`: the layouts, profile, `levels.txt`, `levels.json` and `objects.json` read from the local game
//!   (GameFiles or CASC, `D2R_GAME`); skipped with a note when no game files are found. Expected values: host
//!   3.3.93847.
//! - the others: small authored fixtures for the pure logic (no game data).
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
fn installed_layouts_place_tabs_buttons_and_widgets() {
    let (assets, _) = installed();
    let o = WaypointsLayout::load(&assets, Variant::Original).unwrap();
    let x = WaypointsLayout::load(&assets, Variant::Expansion).unwrap();
    for l in [&o, &x] {
        assert_eq!((l.rect.x, l.rect.y, l.rect.w, l.rect.h), (236., -651., 1162., 1507.));
        assert_eq!(l.tabs.message.as_deref(), Some(SELECT_TAB_MESSAGE));
        assert_eq!((l.button_at, l.button_offset, l.label_rect.x), ([152., 264.], 123., 210.));
        assert_eq!(l.button_pos(8), [152., 264. + 8. * 123.]);
        assert_eq!(l.button_message.as_deref(), Some(SELECT_WAYPOINT_MESSAGE));
        assert_eq!(l.unselectable_file, "PANEL\\Waypoints\\Waypoints_Button_Disabled");
        assert_eq!(l.selectable_file.as_deref(), Some("PANEL\\Waypoints\\Waypoints_Button"));
        assert_eq!(l.current_file.as_deref(), Some("PANEL\\Waypoints\\Waypoints_Button_Active"));
        assert_eq!(l.selectable_frames, vec![0, 1]);
        assert_eq!(l.selectable_color, [199. / 255., 179. / 255., 119. / 255., 1.]);
        assert_eq!(l.current_color, [110. / 255., 110. / 255., 1., 1.]);
        assert_eq!(l.default_color, [105. / 255., 105. / 255., 105. / 255., 1.]);
        assert_eq!(l.terror_color, Some([135. / 255., 82. / 255., 161. / 255., 1.]));
        let t = l.terror_icon.as_ref().unwrap();
        assert_eq!((t.file.as_str(), t.at), ("PANEL\\Waypoints\\terror_zone_icon", [47., 28.]));
        assert_eq!(l.title.as_ref().and_then(|t| t.text.as_deref()), Some("@Waypoint"));
        assert_eq!(l.close.as_ref().and_then(|c| c.message.as_deref()), Some(CLOSE_MESSAGE));
    }
    let ov = o.overlay.as_ref().unwrap();
    assert_eq!((ov.file.as_str(), ov.at), ("PANEL\\Waypoints\\Waypoints_Overlay", [150., 201.]));
    assert!(x.overlay.is_none());
    assert_eq!((o.tabs.count(), o.tabs.file.as_str()), (4, "PANEL\\Waypoints\\Waypoints_Tab_Original"));
    assert_eq!(o.tabs.rect(3), LRect { x: 148. + 3. * 215., y: 201., w: 215., h: 70. });
    assert_eq!((x.tabs.count(), x.tabs.file.as_str()), (5, "PANEL\\Waypoints\\Waypoints_Tab"));
    assert_eq!(x.tabs.rect(4), LRect { x: 148. + 4. * 173., y: 201., w: 174., h: 70. });
    assert_eq!(x.tabs.labels, vec!["I", "II", "III", "IV", "V"]);
}

#[test]
fn installed_destinations_and_names() {
    let (_, reader) = installed();
    let d = Destinations::load(|p| reader.read(p)).unwrap();
    assert_eq!((0..d.acts()).map(|a| d.act(a).len()).collect::<Vec<_>>(), vec![9, 9, 9, 3, 9]);
    assert_eq!(d.waypoint_count(), 39);
    // act II in waypoint-number order (not level order): Lut Gholein, Sewers Level 2, Dry Hills, ...
    assert_eq!(d.act(1).iter().map(|x| (x.waypoint, x.level_id)).collect::<Vec<_>>(), vec![(9, 40), (10, 48), (11, 42), (12, 57), (13, 43), (14, 44), (15, 52), (16, 74), (17, 46)]);
    assert_eq!(d.by_level(129).map(|x| (x.waypoint, x.act)), Some((38, 4)));
    let names = WaypointNames::load(|p| reader.read(p), DEFAULT_LANGUAGE).unwrap();
    for x in d.iter() {
        assert!(names.name(x).is_some_and(|n| !n.is_empty()), "{}", x.name_key);
    }
    assert_eq!(names.name(d.by_waypoint(0).unwrap()), Some("Rogue Encampment"));
    assert_eq!(d.by_waypoint(35).map(|x| x.name_key.as_str()), Some("Halls of Death's Calling"));
    assert_eq!(names.name(d.by_waypoint(35).unwrap()), Some("Halls of Pain"));
    assert_eq!(names.name(d.by_waypoint(33).unwrap()), Some("Crystalline Passage"));
    assert_eq!(names.layout_text("@Waypoint"), Some("Waypoint"));
    let de = WaypointNames::load(|p| reader.read(p), "deDE").unwrap();
    assert_eq!(de.name(d.by_waypoint(0).unwrap()), Some("Lager der Jägerinnen"));
}

// ---- authored fixtures ----

fn profile() -> Profile {
    Profile::from_value(
        parse(
            r#"{
        "LeftPanelRect": { "x": 236, "y": -651, "width": 1162, "height": 1507 },
        "LeftPanelAnchor": { "x": 0.0, "y": 0.397 },
        "PanelClickCatcherRect": { "x": 0, "y": 0, "width": 1162, "height": 1507 },
        "FontColorGoldYellow": { "r": 199, "g": 179, "b": 119, "a": 255 },
        "FontColorBlue": { "r": 110, "g": 110, "b": 255, "a": 255 },
        "FontColorLightGray": { "r": 148, "g": 148, "b": 148, "a": 255 },
        "MediumFontSize": 30, "MediumPanelFontSize": "$MediumFontSize"
    }"#,
        )
        .unwrap(),
    )
}

fn waypoint_inputs() -> (Value, Value) {
    use serde_json::json;
    let node = |name: &str, fields: Value| json!({"name": name, "fields": fields});
    let image = |name: &str, file: &str| node(name, json!({"filename": file}));
    let tabs = |count: usize, width: i32, gap: i32| node("Tabs", json!({
        "filename": format!("TABS{count}"), "tabCount": count,
        "activeFrames": vec![0; count], "inactiveFrames": vec![1; count],
        "tabSize": {"x": width, "y": 7}, "tabPadding": {"x": gap, "y": 0}
    }));
    let mut original_tabs = tabs(2, 50, 0);
    original_tabs["fields"]["rect"] = json!({"x": 10, "y": 20});
    original_tabs["fields"]["textStrings"] = json!(["I", "II", "III"]);
    original_tabs["fields"]["onSwitchTabMessage"] = json!("Waypoints:SelectTab");

    let mut button = node("UnselectableButtonTemplate", json!({
        "filename": "OFF", "rect": {"x": 15, "y": 30}, "text/rect": {"x": 21},
        "textColor": "$FontColorLightGray", "pointSize": "$MediumPanelFontSize",
        "onClickMessage": "Waypoints:SelectWaypoint"
    }));
    button["children"] = json!([node("TerrorZone", json!({"filename": "TZ", "rect": {"x": 4, "y": 2}, "visible": false}))]);
    let templates = json!({"name": "Templates", "children": [
        image("CurrentButton", "HERE"), button, image("SelectableButton", "ON")
    ]});
    let close = node("CloseButton", json!({
        "onClickMessage": "Waypoints:CloseWaypointPanel", "filename": "CLOSE", "tooltipString": "@strClose",
        "rect": {"x": 100, "y": 1}, "hoveredFrame": 3
    }));
    let fields = json!({
        "buttonOffset": 100, "selectableFrames": [0, 1],
        "currentFontColor": "$FontColorBlue", "selectableFontColor": "$FontColorGoldYellow",
        "terrorZoneFontColor": {"r":135,"g":82,"b":161,"a":255}, "defaultFontColor": {"r":105,"g":105,"b":105,"a":255},
        "anchor": "$LeftPanelAnchor", "rect": "$LeftPanelRect"
    });
    let base = json!({
        "type": "WaypointsPanel", "fields": fields,
        "children": [
            templates, original_tabs, close, image("Background", "BG"),
            node("Overlay", json!({"filename": "OVER", "rect": {"x": 14, "y": 20}})),
            node("WaypointsTitle", json!({"text": "@Waypoint"})),
            node("ClickCatcher", json!({"rect": "$PanelClickCatcherRect"}))
        ]
    });
    // Override the tab geometry, inherit nested button fields by name and omit Overlay.
    let derived = json!({
        "basedOn": "WaypointsPanelOriginalHD.json",
        "children": [
            tabs(3, 40, -1), {"name": "CloseButton"}, {"name": "ClickCatcher"},
            {"name": "Templates", "children": [
                {"name": "SelectableButton"}, {"name": "CurrentButton"},
                {"name": "UnselectableButtonTemplate", "children": [{"name": "TerrorZone"}]}
            ]}
        ]
    });
    (parse(&base.to_string()).unwrap(), parse(&derived.to_string()).unwrap())
}

fn layouts() -> (WaypointsLayout, WaypointsLayout) {
    let assets = Assets::synthetic(profile(), Vec::new(), HashMap::new());
    let (base, derived) = waypoint_inputs();
    assets.insert_layout(ORIGINAL, base);
    assets.insert_layout(EXPANSION, derived);
    let o = WaypointsLayout::load(&assets, Variant::Original).unwrap();
    let x = WaypointsLayout::load(&assets, Variant::Expansion).unwrap();
    (o, x)
}

#[test]
fn layout_fields_and_based_on_merge() {
    let (o, x) = layouts();
    for l in [&o, &x] {
        assert_eq!((l.rect.x, l.rect.w), (236., 1162.));
        assert_eq!((l.button_at, l.button_offset, l.label_rect.x), ([15., 30.], 100., 21.));
        assert_eq!((l.button_pos(0), l.button_pos(2)), ([15., 30.], [15., 230.]));
        assert_eq!(l.label_style.size, 30.);
        assert_eq!((l.unselectable_file.as_str(), l.selectable_file.as_deref(), l.current_file.as_deref()), ("OFF", Some("ON"), Some("HERE")));
        assert_eq!(l.terror_icon.as_ref().map(|t| (t.file.as_str(), t.at)), Some(("TZ", [4., 2.])));
        assert_eq!(l.close.as_ref().and_then(|c| c.message.as_deref()), Some(CLOSE_MESSAGE));
        assert_eq!(l.click_catcher.w, 1162.);
    }
    assert_eq!(o.overlay.as_ref().map(|i| i.file.as_str()), Some("OVER"));
    assert!(x.overlay.is_none());
    assert_eq!((o.tabs.count(), o.tabs.labels.clone(), o.tabs.file.as_str()), (2, vec!["I".to_string(), "II".to_string()], "TABS2"));
    assert_eq!((x.tabs.count(), x.tabs.file.as_str()), (3, "TABS3"));
    assert_eq!(x.tabs.rect(2), LRect { x: 10. + 2. * 39., y: 20., w: 40., h: 7. });
    let p = profile();
    assert!(WaypointsLayout::from_tree(&parse(r#"{ "type": "QuestLogPanel" }"#).unwrap(), &p, Variant::Original).is_err());
}

#[test]
fn only_unlocked_destinations_are_clickable() {
    let (l, _) = layouts();
    let off = l.look(WaypointState::Unknown, false);
    assert_eq!((off.file, off.frame, off.hovered_frame, off.color, off.clickable, off.terror_icon), ("OFF", 0, 0, l.default_color, false, false));
    assert_eq!(l.look(WaypointState::Locked, false), off);
    let on = l.look(WaypointState::Unlocked, false);
    assert_eq!((on.file, on.frame, on.hovered_frame, on.color, on.clickable), ("ON", 0, 1, l.selectable_color, true));
    let here = l.look(WaypointState::Current, false);
    // Retail draws the current name gray (defaultFontColor), not currentFontColor.
    assert_eq!((here.file, here.frame, here.color, here.clickable), ("HERE", 0, l.default_color, false));
    assert_ne!(here.color, l.current_color);
    let here_tz = l.look(WaypointState::Current, true);
    assert_eq!((here_tz.file, here_tz.color, here_tz.terror_icon), ("HERE", l.terror_color.unwrap(), true));
    let tz = l.look(WaypointState::Unlocked, true);
    assert_eq!((tz.color, tz.terror_icon, tz.clickable), (l.terror_color.unwrap(), true, true));
    assert!(!l.look(WaypointState::Unknown, true).clickable);
    assert!(WaypointState::Unlocked.clickable() && !WaypointState::Unknown.clickable() && !WaypointState::Current.clickable());
}

const LEVELS: &str = "Name\tId\tPal\tAct\tWaypoint\tLevelName\r\n\
    Null\t0\t0\t0\t\t\r\n\
    Act 1 - Town\t1\t0\t0\t0\tRogue Encampment\r\n\
    Act 1 - Wilderness 1\t2\t0\t0\t255\tBlood Moor\r\n\
    Act 1 - Catacombs 2\t35\t0\t0\t8\tCatacombs Level 2\r\n\
    Act 1 - Wilderness 2\t3\t0\t0\t1\tCold Plains\r\n\
    Act 2 - Town\t40\t1\t1\t9\tLut Gholein\r\n\
    Expansion\r\n\
    Act 5 - Temple 2\t123\t4\t4\t35\tHalls of Death's Calling\r\n";

#[test]
fn destinations_group_by_act_in_waypoint_order() {
    let d = Destinations::parse(LEVELS).unwrap();
    assert_eq!(d.acts(), 5);
    assert_eq!(d.act(0).iter().map(|x| (x.waypoint, x.level_id)).collect::<Vec<_>>(), vec![(0, 1), (1, 3), (8, 35)]);
    assert_eq!(d.act(1)[0].name_key, "Lut Gholein");
    assert!(d.act(2).is_empty() && d.act(9).is_empty());
    assert_eq!(d.by_waypoint(35).map(|x| (x.act, x.name_key.as_str())), Some((4, "Halls of Death's Calling")));
    assert_eq!(d.by_level(2), None);
    assert_eq!(d.waypoint_count(), 36);
    assert!(Destinations::parse("Name\tId\tAct\tLevelName\n").is_err());
    let dup = Destinations::parse("Id\tAct\tWaypoint\tLevelName\n1\t0\t0\tA\n2\t0\t0\tB\n").unwrap();
    assert_eq!(dup.act(0), &[Destination { waypoint: 0, level_id: 1, act: 0, name_key: "A".to_string() }]);
}

#[test]
fn duplicate_waypoint_keeps_first_row_and_preserves_other_destinations() {
    let table = "Name\tId\tAct\tWaypoint\tLevelName\n\
        Act 1 - Town\t1\t0\t0\tTown One\n\
        Act 2 - Town\t40\t1\t9\tTown Two\n\
        Act 2 - Final\t46\t1\t17\tCanyon Destination\n\
        Act 5 - Town\t109\t4\t30\tTown Five\n\
        Act 5 - Extra\t134\t4\t17\tExtra Destination\n\
        Act 5 - Keep\t129\t4\t38\tFinal Keep\n";
    let d = Destinations::parse(table).unwrap();
    assert_eq!(d.acts(), 5);
    assert_eq!(d.by_waypoint(17), Some(&Destination { waypoint: 17, level_id: 46, act: 1, name_key: "Canyon Destination".to_string() }));
    assert_eq!(d.by_level(134), None);
    assert_eq!(d.act(0).iter().map(|x| (x.waypoint, x.level_id)).collect::<Vec<_>>(), vec![(0, 1)]);
    assert_eq!(d.act(1).iter().map(|x| (x.waypoint, x.level_id)).collect::<Vec<_>>(), vec![(9, 40), (17, 46)]);
    assert_eq!(d.act(4).iter().map(|x| (x.waypoint, x.level_id)).collect::<Vec<_>>(), vec![(30, 109), (38, 129)]);
    assert_eq!(d.iter().count(), 5);
}

#[test]
fn names_come_from_the_level_and_object_tables() {
    let levels = "\u{feff}[{\"id\":1,\"Key\":\"Halls of Death's Calling\",\"enUS\":\"Halls of Pain\",\"deDE\":\"Hallen der Qual\"}]";
    let objects = r#"[{"id":2,"Key":"Waypoint","enUS":"Waypoint","deDE":"Wegpunkt"}]"#;
    let d = Destinations::parse(LEVELS).unwrap();
    let en = WaypointNames::parse(levels, Some(objects), "enUS").unwrap();
    assert_eq!(en.name(d.by_waypoint(35).unwrap()), Some("Halls of Pain"));
    assert_eq!(en.name(d.by_waypoint(0).unwrap()), None);
    assert_eq!((en.layout_text("@Waypoint"), en.layout_text("Waypoint"), en.layout_text("@nope")), (Some("Waypoint"), None, None));
    let de = WaypointNames::parse(levels, Some(objects), "deDE").unwrap();
    assert_eq!((de.name(d.by_waypoint(35).unwrap()), de.layout_text("@Waypoint")), (Some("Hallen der Qual"), Some("Wegpunkt")));
    assert_eq!(WaypointNames::parse(levels, None, "enUS").unwrap().layout_text("@Waypoint"), None);
    assert!(WaypointNames::parse("{}", None, "enUS").is_err());
}

fn menu_payload(unit: u32, history: [u16; 8]) -> Vec<u8> {
    let mut p = unit.to_le_bytes().to_vec();
    for w in history {
        p.extend_from_slice(&w.to_le_bytes());
    }
    p
}

#[test]
fn waypoint_menu_history_bits() {
    // word 0 = marker; waypoint 0 and 1 in word 1 bits 0/1, 35 in word 3 bit 3, 111 in word 7 bit 15
    let p = menu_payload(0x1234_5678, [0x102, 0b11, 0, 1 << 3, 0, 0, 0, 0x8000]);
    let m = WaypointMenuMessage::parse(&p).unwrap();
    assert_eq!((m.unit_id, m.history[0]), (0x1234_5678, 0x102));
    assert_eq!([0, 1, 2, 35, 36, 111].map(|w| m.is_activated(w)), [Some(true), Some(true), Some(false), Some(true), Some(false), Some(true)]);
    assert_eq!(m.is_activated(112), None);
    assert!(WaypointMenuMessage::parse(&p[..19]).is_none());
}

#[test]
fn states_never_unlock_without_a_confirmed_bit() {
    let d = Destinations::parse(LEVELS).unwrap();
    // waypoints 0, 1 and 35 activated; 8 and 9 not
    let m = WaypointMenuMessage::parse(&menu_payload(7, [0x102, 0b11, 0, 1 << 3, 0, 0, 0, 0])).unwrap();
    let s = states_from_menu(&d, &m, Some(1));
    assert_eq!(s.len(), 36);
    assert_eq!((s[0], s[1], s[8], s[9], s[35]), (WaypointState::Current, WaypointState::Unlocked, WaypointState::Locked, WaypointState::Locked, WaypointState::Unlocked));
    // numbers without a destination stay unknown
    assert_eq!((s[2], s[20]), (WaypointState::Unknown, WaypointState::Unknown));
    // an empty view confirms nothing
    let empty = WaypointsView::default();
    assert!(d.iter().all(|x| empty.state(x.waypoint) == WaypointState::Unknown && !empty.terror(x.waypoint)));
    assert_eq!(empty.current(), None);
    let v = WaypointsView { states: &s, terror: &[] };
    assert_eq!((v.current(), v.state(200)), (Some(0), WaypointState::Unknown));
}

#[test]
fn panel_opens_on_the_current_act() {
    let d = Destinations::parse(LEVELS).unwrap();
    let mut states = vec![WaypointState::Unknown; 36];
    states[35] = WaypointState::Current;
    let mut p = WaypointsPanel::default();
    assert!(!p.is_open());
    p.open_at(&d, &WaypointsView { states: &states, terror: &[] });
    assert_eq!((p.is_open(), p.tab(), p.chosen()), (true, 4, None));
    p.set_open(false);
    p.set_tab(1);
    p.open_at(&d, &WaypointsView::default());
    assert_eq!((p.is_open(), p.tab()), (true, 1));
    p.toggle();
    assert!(!p.is_open());
}

#[test]
fn host_bit_lists_and_inventory_variant() {
    let d = Destinations::parse(LEVELS).unwrap();
    // bits for 0..=9 only: 35 is past the list and stays unknown; `here` without its bit is not current
    let bits = [true, true, false, false, false, false, false, false, false, true];
    let s = states_from_bits(&d, &bits, Some(9));
    assert_eq!((s[0], s[1], s[8], s[9], s[35]), (WaypointState::Unlocked, WaypointState::Unlocked, WaypointState::Locked, WaypointState::Current, WaypointState::Unknown));
    let s = states_from_bits(&d, &bits, Some(8));
    assert_eq!((s[8], s[9]), (WaypointState::Locked, WaypointState::Unlocked));
    assert!(states_from_bits(&d, &[], None).iter().all(|x| *x == WaypointState::Unknown));
    use crate::inventory_layout::Variant as Inv;
    assert_eq!((Variant::from(Inv::Classic), Variant::from(Inv::Expansion)), (Variant::Original, Variant::Expansion));
}

#[test]
fn keyboard_dismissal_respects_the_modal() {
    let mut p = WaypointsPanel::default();
    assert_eq!(p.dismiss(), None, "closed: nothing to dismiss");
    p.set_open(true);
    p.block_input(true);
    assert_eq!((p.dismiss(), p.is_open(), p.is_blocked()), (None, true, true), "the modal keeps the input");
    p.block_input(false);
    assert_eq!((p.dismiss(), p.is_open()), (Some(WaypointsAction::Close), false));
}
