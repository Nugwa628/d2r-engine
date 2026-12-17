use super::*;
use crate::stash_panel::{StashLayout, TabState};

#[test]
fn pages_fill_the_installed_placeholders() {
    assert_eq!(format_pages("Page %u / %u", 2, 5), "Page 2 / 5");
    assert_eq!(format_pages("%u", 1, 9), "1");
    assert_eq!(format_pages("none", 1, 2), "none");
}

#[test]
fn capabilities_gate_the_tabs() {
    let none = StashCaps::default();
    assert!(none.tab_enabled(PERSONAL) && !none.tab_enabled(SHARED) && !(2..=4).any(|t| none.tab_enabled(t)));
    let mut tabs = StashTabs::default();
    tabs.set_caps(none.clone());
    assert!(!tabs.select(SHARED) && !tabs.select(2));
    assert_eq!(tabs.tab(), PERSONAL);
    tabs.set_caps(StashCaps { shared_pages: 5, advanced: Some(vec![]), shared_gold: Some(7), cube: false });
    assert_eq!(tabs.gold(), None, "Personal keeps the bank gold");
    assert!(tabs.select(SHARED));
    assert_eq!(tabs.gold(), Some(7));
    tabs.set_page(4);
    assert_eq!(tabs.page(), 4);
    tabs.set_page(5);
    assert_eq!(tabs.page(), 4, "past the last page is refused");
    assert!(tabs.select(4));
    // the capability goes away: back to Personal, page 0
    tabs.set_caps(none);
    assert_eq!((tabs.tab(), tabs.page()), (PERSONAL, 0));
}

/// Installed (skipped without game files): the SOURCE widgets and the 1.14d tab states.
#[test]
fn installed_extra_tabs() {
    use crate::assets::{Assets, GameReader};
    use crate::inventory_layout::{merged, Variant};
    let reader = GameReader::new().expect("the installed game files");
    let assets = Assets::load(Box::new(reader)).unwrap();
    let tree = merged(&assets, crate::stash_panel::layout_file(Variant::Expansion), 0);
    let l = StashTabsLayout::from_tree(&tree, &assets.profile).unwrap();
    assert_eq!(l.backgrounds.len(), 5);
    assert_eq!(l.backgrounds[1], "PANEL\\Stash\\StashPanel_BG_Shared");
    assert_eq!(l.nav_at, [369., 1211.]);
    let left = l.left.as_ref().unwrap();
    assert_eq!((left.rect, left.sheet.as_str()), (LRect { x: 29., y: 13., w: 64., h: 64. }, "PANEL\\Stash\\Stash_LeftArrow"));
    assert_eq!((left.frames.normal, left.frames.hovered, left.frames.pressed, left.frames.disabled), (0, 1, 2, 3));
    assert_eq!(l.page_text.as_ref().map(|(r, k, _)| (*r, k.as_str())), Some((LRect { x: 95., y: 13., w: 230., h: 64. }, "@SharedStashPage")));
    assert_eq!([l.slots[0].len(), l.slots[1].len(), l.slots[2].len()], [35, 23, 33]);
    assert_eq!(l.slots(2)[0], Slot { code: "gcw".into(), rect: LRect { x: 164., y: 232., w: 98., h: 98. } });
    assert_eq!(l.slots(4).last().map(|s| s.code.as_str()), Some("r33"));
    let cube_grid = l.cube_grid.as_ref().unwrap();
    assert_eq!((cube_grid.origin, cube_grid.cells, cube_grid.cell, cube_grid.scale), ([431., 784.], [3, 4], [98., 98.], 1.));
    let convert = l.convert.as_ref().unwrap();
    assert_eq!((convert.at, convert.hovered_frame, convert.message.as_str()), ([520., 1239.], 2, "BankPanelMessage:Convert"));

    // Automatic deposits from Personal must work even before the first confirmed count.
    let mut deposits = StashTabs::default();
    deposits.set_caps(StashCaps { advanced: Some(vec![]), ..Default::default() });
    let missing = deposits.clone();
    deposits.load(|| tree.clone(), &assets.profile);
    let mut unavailable = deposits.clone();
    unavailable.set_caps(StashCaps { shared_pages: 3, ..Default::default() });
    // Read the expected codes directly from the widgets so a dropped or substituted slot fails.
    for ((tab, name), expected) in ADVANCED.into_iter().zip([35, 23, 33]) {
        let children = jsonc::find(&tree, name).unwrap()["children"].as_array().unwrap();
        let mut seen = 0;
        for widget in children.iter().filter(|w| w["type"] == "AdvancedStashSlotWidget") {
            let fields = assets.profile.resolve(&widget["fields"]);
            let code = fields["itemCode"].as_str().unwrap();
            assert_eq!(l.slots(tab)[seen].code, code, "{name} slot {seen}");
            assert!(deposits.has_material_slot(code), "{name} first deposit {code:?}");
            assert!(deposits.has_material_slot(&format!(" {} ", code.to_ascii_uppercase())), "{name} normalized {code:?}");
            assert!(!missing.has_material_slot(code), "{name} without layout {code:?}");
            assert!(!unavailable.has_material_slot(code), "{name} without advanced capability {code:?}");
            seen += 1;
        }
        assert_eq!(seen, expected, "{name} installed slots");
    }
    for code in ["", "   ", "box", "cm1", "r3", "r34", "r33x"] {
        assert!(!deposits.has_material_slot(code), "unexpected deposit {code:?}");
    }
    deposits.set_caps(StashCaps {
        advanced: Some(vec![AdvancedCount { code: "box".into(), count: 1, icon: None }]),
        ..Default::default()
    });
    assert!(!deposits.has_material_slot("box"), "counts cannot create a slot");
    assert!(deposits.has_material_slot("r33"), "counts cannot hide an installed slot");
    deposits.reload_layout();
    assert!(!deposits.has_material_slot("r33"));
    deposits.load(|| Value::Null, &assets.profile);
    assert!(!deposits.has_material_slot("r33"), "failed layout load");
    for sheet in l.backgrounds.iter().chain([&left.sheet, &l.right.as_ref().unwrap().sheet]) {
        assert!(assets.sheet(sheet).is_some(), "installed sprite {sheet}");
    }
    assert_eq!(assets.text("@SharedStashPage"), "Page %u / %u");
    // 1.14d: Personal active, the others disabled (installed disabledFrames [-1, 0, 0, 0, 0])
    let stash = StashLayout::load(&assets, Variant::Expansion).unwrap();
    let bar = stash.tabs.as_ref().unwrap();
    let tabs = StashTabs::default();
    let states: Vec<TabState> = (0..5).map(|i| tabs.state(bar, i)).collect();
    assert_eq!(states, [TabState::Active, TabState::Disabled, TabState::Disabled, TabState::Disabled, TabState::Disabled]);
}

#[test]
fn shared_stash_pages_and_cube_unique_charm_rules() {
    let mut tabs = StashTabs::default();
    tabs.set_caps(StashCaps { shared_pages: 3, advanced: None, shared_gold: Some(250_000), cube: false });
    assert_eq!(tabs.tab(), PERSONAL);
    assert!(tabs.select(SHARED));
    for page in 0..3u8 {
        tabs.set_page(page);
        assert_eq!(tabs.page(), page);
        assert_eq!(tabs.gold(), Some(250_000));
    }
    tabs.set_page(3);
    assert_eq!(tabs.page(), 2, "Shared 1..3 clamps at page index 2");

    // Horadric Cube refused on Shared Stash; normal items & distinct unique charms allowed; duplicate unique charm refused.
    assert_eq!(shared_stash_item_allowed(Some("box"), false, &[]), Err(SharedStashItemRefusal::HoradricCube));
    assert_eq!(shared_stash_item_allowed(Some("cm1"), true, &[]), Ok(()));
    assert_eq!(shared_stash_item_allowed(Some("cm2"), true, &["cm1"]), Ok(()));
    assert_eq!(shared_stash_item_allowed(Some("cm3"), true, &["cm1", "cm2"]), Ok(()));
    assert_eq!(
        shared_stash_item_allowed(Some("cm1"), true, &["cm1"]),
        Err(SharedStashItemRefusal::DuplicateUniqueCharm),
    );
    assert_eq!(shared_stash_item_allowed(Some("cm1"), false, &["cm1"]), Ok(()), "non-unique small charms stack freely");
}

#[test]
fn stack_count_formatting_and_advanced_tab_filtering() {
    assert_eq!(format_stack_count(0), None);
    assert_eq!(format_stack_count(1), Some("1".into()));
    assert_eq!(format_stack_count(99), Some("99".into()));
    assert_eq!(format_stack_count(9_999), Some("9999".into()));
    assert_eq!(format_stack_count(10_000), Some("10k".into()));
    assert_eq!(format_stack_count(70_500), Some("70k".into()));
    assert_eq!(format_stack_count(1_500_000), Some("1M".into()));
    assert!(!is_advanced_tab(PERSONAL) && !is_advanced_tab(SHARED));
    assert!(is_advanced_tab(2) && is_advanced_tab(3) && is_advanced_tab(4) && !is_advanced_tab(5));

    let tree = serde_json::json!({
        "fields": { "backgroundFile": ["p", "s", "g", "m", "r"] },
        "children": [
            { "name": "advancedstash_gems", "children": [
                { "type": "AdvancedStashSlotWidget", "fields": { "itemCode": "gcv", "rect": { "x": 0, "y": 0, "width": 98, "height": 98 } } },
                { "type": "AdvancedStashSlotWidget", "fields": { "itemCode": "gcr", "rect": { "x": 98, "y": 0, "width": 98, "height": 98 } } }
            ] },
            { "name": "advancedstash_materials", "children": [
                { "type": "AdvancedStashSlotWidget", "fields": { "itemCode": "pk1", "rect": { "x": 0, "y": 0, "width": 98, "height": 98 } } }
            ] },
            { "name": "advancedstash_runes", "children": [
                { "type": "AdvancedStashSlotWidget", "fields": { "itemCode": "r01", "rect": { "x": 0, "y": 0, "width": 98, "height": 98 } } },
                { "type": "AdvancedStashSlotWidget", "fields": { "itemCode": "r33", "rect": { "x": 98, "y": 0, "width": 98, "height": 98 } } }
            ] }
        ]
    });
    let layout = StashTabsLayout::from_tree(&tree, &Profile::default()).unwrap();
    assert_eq!(layout.tab_for_code("GCV "), Some(2));
    assert_eq!(layout.tab_for_code("pk1"), Some(3));
    assert_eq!(layout.tab_for_code(" R33"), Some(4));
    assert_eq!(layout.tab_for_code("box"), None);
    assert_eq!(layout.tab_for_code("  "), None);

    let mut tabs = StashTabs::default();
    tabs.load(|| tree.clone(), &Profile::default());
    // Edition 2 (Shared only, no RotW stackables): advanced tabs remain disabled and return no filtered slots.
    tabs.set_caps(StashCaps { shared_pages: 3, advanced: None, shared_gold: Some(100), cube: true });
    assert!(tabs.select(SHARED));
    assert!(!tabs.select(2) && !tabs.select(3) && !tabs.select(4));
    assert!(tabs.filter_slots(2, "", false).is_empty());

    // Edition 3 (RotW stackables active): case-insensitive counts, code query and non-empty filtering.
    tabs.set_caps(StashCaps {
        shared_pages: 5,
        advanced: Some(vec![
            AdvancedCount { code: " GCV ".into(), count: 12, icon: None },
            AdvancedCount { code: "R33".into(), count: 3, icon: None },
        ]),
        shared_gold: Some(2_500_000),
        cube: true,
    });
    assert_eq!(tabs.slot_count("gcv"), 12);
    assert_eq!(tabs.slot_count("GCR"), 0);
    assert_eq!(tabs.slot_count("r33 "), 3);
    assert_eq!(tabs.filter_slots(2, "", false), vec![("gcv".into(), 12), ("gcr".into(), 0)]);
    assert_eq!(tabs.filter_slots(2, "", true), vec![("gcv".into(), 12)]);
    assert_eq!(tabs.filter_slots(4, "33", false), vec![("r33".into(), 3)]);
    assert_eq!(tabs.filter_slots(4, "01", true), vec![]);
    assert!(tabs.filter_slots(PERSONAL, "", false).is_empty());
    assert!(tabs.filter_slots(SHARED, "", false).is_empty());
}

fn named(name: &str, allow: &[&str], deny: &[&str]) -> NamedTab {
    let list = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
    NamedTab { tab: 7, page: 1, w: 10, h: 10, name: name.into(), allow: list(allow), deny: list(deny) }
}

fn three_named() -> Vec<NamedTab> {
    vec![named("Gems", &["gem", "rune"], &[]), named("Craft", &[], &["charm"]), named("Tab 1", &[], &[])]
}

/// One row: tabs 100 x 40 with 10 padding (step 110), arrows 30 x 40 (arrow step 40).
fn geometry() -> StripGeometry {
    StripGeometry { at: [0., 0.], tab: [100., 40.], padding: 10., arrow: [30., 40.] }
}

fn strip_tabs_with_named() -> StashTabs {
    let mut tabs = StashTabs::default();
    tabs.set_caps(StashCaps { shared_pages: 2, advanced: Some(vec![]), ..Default::default() });
    tabs.set_named_tabs(three_named());
    tabs
}

fn discovery_tree() -> Value {
    let slot = |code: &str| serde_json::json!({ "type": "AdvancedStashSlotWidget", "fields": { "itemCode": code, "rect": { "x": 0, "y": 0, "width": 98, "height": 98 } } });
    serde_json::json!({
        "fields": { "backgroundFile": ["p", "s", "a", "b", "c", "d"] },
        "children": [
            { "name": "BankTabs", "fields": { "textStrings": ["@personal", "@shared", "@gems", "@potions", "@missing", "@runes"] } },
            { "name": "advancedstash_runes", "children": [slot("r01")] },
            { "name": "advancedstash_horadriccube", "children": [] },
            { "name": "advancedstash_potions", "children": [slot("hp1"), slot("hp2")] },
            { "name": "advancedstash_gems", "children": [slot("gcv")] }
        ]
    })
}

#[test]
fn named_tab_hover_hint_lists_allow_and_deny() {
    let tab = named("Gems", &["gem", " rune ", ""], &["charm"]);
    assert_eq!(tab.hover_hint().as_deref(), Some("Allow: gem, rune\nDeny: charm"));
    assert_eq!(named("Gems", &["gem"], &[]).hover_hint().as_deref(), Some("Allow: gem"));
    assert_eq!(named("Craft", &[], &["charm", "ring"]).hover_hint().as_deref(), Some("Deny: charm, ring"));
    assert_eq!(named("Tab 1", &[], &[]).hover_hint(), None);
    assert_eq!(named("Tab 1", &[" "], &[""]).hover_hint(), None, "blank entries are no restriction");
    assert_eq!(tab.hover_hint_with("Accepts", "Refuses").as_deref(), Some("Accepts: gem, rune\nRefuses: charm"));
}

#[test]
fn named_tabs_follow_the_shared_and_advanced_tabs() {
    let tabs = strip_tabs_with_named();
    assert_eq!(tabs.named_tabs().len(), 3);
    let order = tabs.strip_tabs();
    assert_eq!(
        order,
        [
            StripTab::Fixed(PERSONAL),
            StripTab::Fixed(SHARED),
            StripTab::Fixed(2),
            StripTab::Fixed(3),
            StripTab::Fixed(4),
            StripTab::Named(0),
            StripTab::Named(1),
            StripTab::Named(2),
        ]
    );
    assert_eq!(tabs.named_tabs()[1].name, "Craft");
    assert_eq!(StashTabs::default().strip_tabs().len(), 5, "no named tabs: only the fixed tabs");
}

#[test]
fn choosing_a_named_tab_replaces_the_fixed_selection() {
    let mut tabs = strip_tabs_with_named();
    assert!(tabs.select(SHARED));
    assert_eq!(tabs.strip_active(), StripTab::Fixed(SHARED));
    assert!(!tabs.select_named(3), "past the list is refused");
    assert!(tabs.select_named(1));
    assert_eq!(tabs.strip_active(), StripTab::Named(1));
    assert_eq!(tabs.selected_named().map(|t| t.name.as_str()), Some("Craft"));
    assert_eq!(tabs.tab(), PERSONAL, "the fixed selection reads Personal while a named tab is chosen");
    assert!(tabs.select(PERSONAL), "Personal can be chosen again from a named tab");
    assert!(tabs.selected_named().is_none());
    assert_eq!(tabs.strip_active(), StripTab::Fixed(PERSONAL));

    assert!(tabs.select_named(2));
    tabs.set_named_tabs(vec![named("Gems", &[], &[])]);
    assert!(tabs.selected_named().is_none(), "a vanished named tab is left");
    assert_eq!(tabs.strip_active(), StripTab::Fixed(PERSONAL));
}

#[test]
fn strip_capacity_and_window_without_overflow() {
    let geo = geometry();
    // 8 tabs need 8 * 110 - 10 = 870 units
    assert_eq!(geo.capacity(870., 8), 8);
    assert_eq!(geo.capacity(2000., 8), 8);
    assert_eq!(geo.capacity(100., 0), 0);
    let tabs = strip_tabs_with_named();
    let window = tabs.strip_window(8);
    assert_eq!(window, StripWindow { first: 0, len: 8, total: 8 });
    assert!(!window.overflow() && !window.can_prev() && !window.can_next());
    assert_eq!(geo.tab_rect(0, false), LRect { x: 0., y: 0., w: 100., h: 40. });
    assert_eq!(geo.tab_rect(2, false).x, 220.);
    // without overflow no arrow can be hit and a tab sits at its plain slot
    assert_eq!(tabs.strip_hit(&geo, 870., [5., 5.]), Some(StripHit::Tab(StripTab::Fixed(PERSONAL))));
    assert_eq!(tabs.strip_hit(&geo, 870., [5. + 7. * 110., 5.]), Some(StripHit::Tab(StripTab::Named(2))));
}

#[test]
fn strip_capacity_shrinks_with_the_arrows() {
    let geo = geometry();
    // arrows take 2 * 40; (500 - 80 + 10) / 110 = 3.9
    assert_eq!(geo.capacity(500., 8), 3);
    assert_eq!(geo.capacity(869., 8), 7, "just too narrow for all 8");
    assert_eq!(geo.capacity(100., 8), 1, "never fewer than one tab");
    assert_eq!(geo.capacity(0., 8), 1);
    assert_eq!(geo.prev_rect(), LRect { x: 0., y: 0., w: 30., h: 40. });
    assert_eq!(geo.tab_rect(0, true).x, 40.);
    assert_eq!(geo.tab_rect(2, true).x, 260.);
    assert_eq!(geo.next_rect(3), LRect { x: 370., y: 0., w: 30., h: 40. });
}

#[test]
fn strip_geometry_follows_the_tab_bar() {
    let bar = crate::stash_panel::TabBarLayout {
        at: [10., 20.],
        sheet: String::new(),
        inactive_frames: vec![],
        active_frames: vec![],
        disabled_frames: vec![],
        labels: vec![],
        text_style: Style::new(crate::assets::Face::Exocet, 1., [0.; 4]),
        active_color: [1.; 4],
        inactive_color: [1.; 4],
        tab_size: [100., 40.],
        padding: [10., 0.],
        message: String::new(),
    };
    let geo = StripGeometry::from_bar(&bar, [30., 40.]);
    assert_eq!(geo, StripGeometry { at: [10., 20.], tab: [100., 40.], padding: 10., arrow: [30., 40.] });
    assert_eq!(geo.tab_rect(1, false), bar.tab_rect(1), "the plain strip is the bar's own row");
}

#[test]
fn overflow_strip_hit_testing_and_bounds() {
    let geo = geometry();
    let tabs = strip_tabs_with_named();
    let width = 500.; // 3 of 8 tabs, arrows at both ends
    let window = tabs.strip_window(geo.capacity(width, 8));
    assert_eq!(window, StripWindow { first: 0, len: 3, total: 8 });
    assert!(window.overflow() && !window.can_prev() && window.can_next());

    let hit = |x: f32, y: f32| tabs.strip_hit(&geo, width, [x, y]);
    assert_eq!(hit(10., 10.), None, "the previous arrow cannot page at the first window");
    assert_eq!(hit(380., 10.), Some(StripHit::Next));
    assert_eq!(hit(370., 0.), Some(StripHit::Next), "the arrow rect's top left is inside");
    assert_eq!(hit(400., 10.), None, "right edge is outside");
    assert_eq!(hit(380., 40.), None, "bottom edge is outside");
    assert_eq!(hit(380., -1.), None);
    assert_eq!(hit(40., 0.), Some(StripHit::Tab(StripTab::Fixed(PERSONAL))));
    assert_eq!(hit(139.9, 39.9), Some(StripHit::Tab(StripTab::Fixed(PERSONAL))));
    assert_eq!(hit(140., 10.), None, "padding between tabs hits nothing");
    assert_eq!(hit(150., 10.), Some(StripHit::Tab(StripTab::Fixed(SHARED))));
    assert_eq!(hit(300., 10.), Some(StripHit::Tab(StripTab::Fixed(2))));
    assert_eq!(hit(450., 10.), None, "past the strip");
    assert_eq!(hit(-5., 10.), None);
}

#[test]
fn overflow_strip_pages_by_a_window_and_stops_at_the_ends() {
    let geo = geometry();
    let mut tabs = strip_tabs_with_named();
    let (width, capacity) = (500., 3);
    let first = |tabs: &StashTabs| tabs.strip_window(capacity).first;
    assert_eq!(first(&tabs), 0);
    assert!(!tabs.page_strip(false, capacity), "already at the start");
    assert!(tabs.page_strip(true, capacity));
    assert_eq!(first(&tabs), 3);
    assert!(tabs.page_strip(true, capacity));
    assert_eq!(first(&tabs), 5, "the last window is full, not padded");
    let window = tabs.strip_window(capacity);
    assert!(window.can_prev() && !window.can_next());
    assert!(!tabs.page_strip(true, capacity), "already at the end");
    assert_eq!(first(&tabs), 5);

    // at the end the next arrow stops hitting and the previous one starts
    assert_eq!(tabs.strip_hit(&geo, width, [380., 10.]), None);
    assert_eq!(tabs.strip_hit(&geo, width, [10., 10.]), Some(StripHit::Prev));
    assert_eq!(tabs.strip_hit(&geo, width, [50., 10.]), Some(StripHit::Tab(StripTab::Named(0))), "the window now starts at the sixth tab");
    assert_eq!(tabs.strip_hit(&geo, width, [270., 10.]), Some(StripHit::Tab(StripTab::Named(2))));

    assert!(tabs.page_strip(false, capacity));
    assert_eq!(first(&tabs), 2);
    assert!(tabs.page_strip(false, capacity));
    assert_eq!(first(&tabs), 0);
    assert!(!tabs.page_strip(false, capacity));
}

#[test]
fn strip_clicks_page_and_choose_tabs() {
    let geo = geometry();
    let mut tabs = strip_tabs_with_named();
    let width = 500.;
    assert_eq!(tabs.strip_click(&geo, width, [10., 10.]), None, "disabled previous arrow");
    assert_eq!(tabs.strip_click(&geo, width, [380., 10.]), Some(StripResponse::Paged));
    assert_eq!(tabs.strip_window(3).first, 3);
    assert_eq!(tabs.strip_click(&geo, width, [380., 10.]), Some(StripResponse::Paged));
    assert_eq!(tabs.strip_click(&geo, width, [380., 10.]), None, "end of the strip");

    // window 5..8: the three named tabs
    assert_eq!(tabs.strip_click(&geo, width, [160., 10.]), Some(StripResponse::Event(TabsEvent::NamedTab(1))));
    assert_eq!(tabs.strip_active(), StripTab::Named(1));
    assert_eq!(tabs.strip_click(&geo, width, [160., 10.]), None, "the chosen tab is not chosen again");
    assert_eq!(tabs.strip_window(3).first, 5, "choosing keeps the window");

    // back to the first window: Shared is enabled, a named tab leaves for it
    assert!(tabs.page_strip(false, 3) && tabs.page_strip(false, 3));
    assert_eq!(tabs.strip_click(&geo, width, [150., 10.]), Some(StripResponse::Event(TabsEvent::SelectTab(SHARED))));
    assert_eq!((tabs.tab(), tabs.selected_named()), (SHARED, None));
    assert_eq!(tabs.strip_click(&geo, width, [50., 10.]), Some(StripResponse::Event(TabsEvent::SelectTab(PERSONAL))));

    // a tab without its capability cannot be chosen from the strip
    let mut off = StashTabs::default();
    off.set_named_tabs(three_named());
    assert_eq!(off.strip_click(&geo, 2000., [150., 10.]), None, "Shared without capability");
    assert_eq!(off.strip_click(&geo, 2000., [5. + 5. * 110., 10.]), Some(StripResponse::Event(TabsEvent::NamedTab(0))), "named tabs need no capability");
}

#[test]
fn choosing_a_tab_reveals_it_until_paged_away() {
    let geo = geometry();
    let mut tabs = strip_tabs_with_named();
    let capacity = 3;
    assert_eq!(tabs.strip_window(capacity).first, 0);
    assert!(tabs.select_named(2));
    assert_eq!(tabs.strip_window(capacity).first, 5, "the chosen named tab is the last visible tab");
    assert_eq!(tabs.strip_hit(&geo, 500., [270., 10.]), Some(StripHit::Tab(StripTab::Named(2))));
    assert!(tabs.page_strip(false, capacity));
    assert_eq!(tabs.strip_window(capacity).first, 2, "paging away is not undone");
    assert!(tabs.select(PERSONAL));
    assert_eq!(tabs.strip_window(capacity).first, 0, "choosing Personal reveals the start");
    assert!(tabs.select_named(0));
    assert_eq!(tabs.strip_window(capacity).first, 3, "the window scrolls only as far as the chosen tab needs");
    // a window as wide as the strip never scrolls
    assert_eq!(tabs.strip_window(8).first, 0);
    assert_eq!(tabs.strip_window(100), StripWindow { first: 0, len: 8, total: 8 }, "capacity clamps to the strip");
    assert_eq!(tabs.strip_window(0).len, 1, "capacity clamps to one tab");
}

#[test]
fn named_tab_hover_hint_follows_the_pointer() {
    let geo = geometry();
    let tabs = strip_tabs_with_named();
    let hint = |x: f32| tabs.strip_hover_hint(&geo, 2000., [x, 10.]);
    assert_eq!(hint(5. + 5. * 110.).as_deref(), Some("Allow: gem, rune"));
    assert_eq!(hint(5. + 6. * 110.).as_deref(), Some("Deny: charm"));
    assert_eq!(hint(5. + 7. * 110.), None, "no restriction, no hint");
    assert_eq!(hint(5.), None, "fixed tabs have no hint");
    assert_eq!(hint(105.), None, "the padding has no hint");
    assert_eq!(tabs.named_hint(0).as_deref(), Some("Allow: gem, rune"));
    assert_eq!(tabs.named_hint(9), None);

    // on an overflowing strip the hint belongs to the tab at the pointer, not the tab's overall position
    let mut paged = strip_tabs_with_named();
    assert!(paged.page_strip(true, 3) && paged.page_strip(true, 3));
    assert_eq!(paged.strip_hover_hint(&geo, 500., [50., 10.]).as_deref(), Some("Allow: gem, rune"));
    assert_eq!(paged.strip_hover_hint(&geo, 500., [160., 10.]).as_deref(), Some("Deny: charm"));
}

#[test]
fn advanced_widgets_are_discovered_in_bank_tabs_order() {
    let tree = discovery_tree();
    let layout = StashTabsLayout::from_tree(&tree, &Profile::default()).unwrap();
    assert_eq!(
        layout.advanced,
        [(2, "advancedstash_gems".to_string()), (3, "advancedstash_potions".to_string()), (5, "advancedstash_runes".to_string())],
        "BankTabs order and indices, not tree order; a tab without a widget and the cube widget are skipped"
    );
    assert_eq!(layout.slots.len(), 3);
    assert_eq!(layout.slots(3).iter().map(|s| s.code.as_str()).collect::<Vec<_>>(), ["hp1", "hp2"]);
    assert_eq!(layout.slots(5)[0].code, "r01");
    assert!(layout.slots(4).is_empty(), "the tab without a widget has no slots");
    assert!(layout.has_advanced_tab(5) && !layout.has_advanced_tab(4) && !layout.has_advanced_tab(SHARED));
    assert_eq!(layout.tab_for_code("HP2"), Some(3));
    assert_eq!(layout.tab_for_code("r01"), Some(5));
}

#[test]
fn discovered_advanced_tabs_are_selectable_and_filterable() {
    let tree = discovery_tree();
    let mut tabs = StashTabs::default();
    tabs.set_caps(StashCaps { advanced: Some(vec![AdvancedCount { code: "hp2".into(), count: 4, icon: None }]), ..Default::default() });
    assert!(tabs.is_advanced(3), "before the layout the installed set applies");
    assert!(!tabs.is_advanced(5), "tab 5 is unknown until the layout names it");
    assert!(!tabs.select(5));
    tabs.load(|| tree.clone(), &Profile::default());
    assert!(tabs.is_advanced(5) && !tabs.is_advanced(4));
    assert!(tabs.tab_enabled(5) && !tabs.tab_enabled(4) && !tabs.tab_enabled(6));
    assert_eq!(
        tabs.strip_tabs(),
        [StripTab::Fixed(PERSONAL), StripTab::Fixed(SHARED), StripTab::Fixed(2), StripTab::Fixed(3), StripTab::Fixed(5)]
    );
    assert_eq!(tabs.filter_slots(3, "", false), vec![("hp1".into(), 0), ("hp2".into(), 4)]);
    assert_eq!(tabs.filter_slots(3, "", true), vec![("hp2".into(), 4)]);
    assert_eq!(tabs.filter_slots(5, "r0", false), vec![("r01".into(), 0)]);
    assert!(tabs.filter_slots(4, "", false).is_empty());
    assert!(tabs.has_material_slot("hp1") && tabs.has_material_slot("R01"));
    assert!(tabs.select(5));
    assert_eq!(tabs.tab(), 5);
    // the capability goes away: back to Personal
    tabs.set_caps(StashCaps::default());
    assert_eq!(tabs.tab(), PERSONAL);
}

#[test]
fn advanced_discovery_falls_back_to_the_installed_set() {
    let expected: Vec<(usize, String)> = ADVANCED.iter().map(|&(t, n)| (t, n.to_string())).collect();
    let widget = |name: &str| serde_json::json!({ "name": name, "children": [
        { "type": "AdvancedStashSlotWidget", "fields": { "itemCode": "gcv", "rect": { "x": 0, "y": 0, "width": 98, "height": 98 } } }
    ] });

    // no BankTabs widget
    let no_bar = serde_json::json!({ "fields": { "backgroundFile": ["p"] }, "children": [widget("advancedstash_gems")] });
    let layout = StashTabsLayout::from_tree(&no_bar, &Profile::default()).unwrap();
    assert_eq!(layout.advanced, expected);
    assert_eq!(layout.slots.len(), 3);
    assert_eq!(layout.slots(2).len(), 1, "an installed widget is still read");
    assert!(layout.slots(3).is_empty() && layout.slots(4).is_empty(), "absent widgets have no slots");

    // BankTabs names no tab that has a widget
    let unmatched = serde_json::json!({ "fields": { "backgroundFile": ["p"] }, "children": [
        { "name": "BankTabs", "fields": { "textStrings": ["@personal", "@shared", "@nothing"] } },
        widget("advancedstash_gems")
    ] });
    assert_eq!(StashTabsLayout::from_tree(&unmatched, &Profile::default()).unwrap().advanced, expected);

    // BankTabs without textStrings
    let bare = serde_json::json!({ "fields": { "backgroundFile": ["p"] }, "children": [{ "name": "BankTabs", "fields": {} }] });
    assert_eq!(StashTabsLayout::from_tree(&bare, &Profile::default()).unwrap().advanced, expected);

    // the compatibility constant keeps its shape
    assert_eq!(ADVANCED, [(2, "advancedstash_gems"), (3, "advancedstash_materials"), (4, "advancedstash_runes")]);
    // before any layout is read the strip uses it, too
    assert_eq!(StashTabs::default().strip_tabs().len(), 2 + ADVANCED.len());
}

#[test]
fn advanced_slots_exclude_overlaid_subpage_widgets_and_keep_layout_queryable_when_closed() {
    let slot = |code: &str, x: i32, y: i32| {
        serde_json::json!({
            "type": "AdvancedStashSlotWidget",
            "name": code,
            "fields": { "itemCode": code, "rect": { "x": x, "y": y, "width": 98, "height": 98 } }
        })
    };
    let tree = serde_json::json!({
        "fields": { "backgroundFile": ["p", "s", "g", "m", "r"] },
        "children": [
            { "name": "advancedstash_materials", "children": [slot("rvs", 102, 596), slot("q_q", 114, 512)] },
            { "name": "advancedstash_runes", "children": [slot("r01", 114, 218), slot("r02", 218, 218), slot("o01", 89, 219), slot("o02", 187, 219)] }
        ]
    });
    let mut tabs = StashTabs::default();
    tabs.load(|| tree.clone(), &Profile::default());
    // Slight 14% vertical graze keeps both material slots; >=50% sub-page overlap stops collection.
    assert!(tabs.layout_has_material_slot("rvs"));
    assert!(tabs.layout_has_material_slot("q_q"));
    assert!(tabs.layout_has_material_slot("r01"));
    assert!(tabs.layout_has_material_slot("r02"));
    assert!(!tabs.layout_has_material_slot("o01"));
    assert!(!tabs.layout_has_material_slot("o02"));
    // Closed stash has caps.advanced = None: has_material_slot stays false while layout_has_material_slot stays true.
    assert!(!tabs.has_material_slot("r01"));
}

fn seven_tab_multipage_tree() -> Value {
    let slot = |code: &str, x: i32, y: i32, w: i32, h: i32| {
        serde_json::json!({
            "type": "AdvancedStashSlotWidget",
            "name": code,
            "fields": { "itemCode": code, "rect": { "x": x, "y": y, "width": w, "height": h } }
        })
    };
    let overlay = |name: &str, sheet: &str, x: i32, y: i32| {
        serde_json::json!({
            "type": "ImageWidget",
            "name": name,
            "fields": { "rect": { "x": x, "y": y }, "filename": sheet, "visible": false }
        })
    };
    let selector = |name: &str, label: &str| {
        serde_json::json!({
            "type": "ImageWidget",
            "name": name,
            "fields": { "rect": { "x": 98, "y": 1236, "width": 250, "height": 150 }, "filename": "extra_sel", "visible": false },
            "children": [
                {
                    "type": "TextBoxWidget",
                    "name": format!("{name}_text"),
                    "fields": {
                        "text": label,
                        "rect": { "x": 0, "y": 10, "width": 250, "height": 56 },
                        "style": { "alignment": { "h": "center", "v": "center" } }
                    }
                },
                {
                    "type": "ButtonWidget",
                    "name": format!("{name}_l"),
                    "fields": {
                        "rect": { "x": 45, "y": 74, "width": 64, "height": 64 },
                        "filename": "arrow_left",
                        "normalFrame": 0, "hoveredFrame": 1, "pressedFrame": 2, "disabledFrame": 3,
                        "onClickMessage": "PanelManager:OpenPanel:test/MaterialsSubPages"
                    }
                },
                {
                    "type": "ButtonWidget",
                    "name": format!("{name}_r"),
                    "fields": {
                        "rect": { "x": 141, "y": 74, "width": 64, "height": 64 },
                        "filename": "arrow_right",
                        "normalFrame": 0, "hoveredFrame": 1, "pressedFrame": 2, "disabledFrame": 3,
                        "onClickMessage": "PanelManager:OpenPanel:test/MaterialsSubPages"
                    }
                }
            ]
        })
    };
    serde_json::json!({
        "type": "BankPanel",
        "name": "BankExpansionLayout",
        "fields": {
            "rect": { "x": 0, "y": 0, "width": 1162, "height": 1507 },
            "anchor": { "x": 0.0, "y": 0.0 },
            "backgroundFile": ["bg_personal", "bg_shared", "bg_gems", "bg_materials", "bg_runes"]
        },
        "children": [
            { "type": "ClickCatcherWidget", "name": "click_catcher", "fields": { "rect": { "x": 0, "y": 0, "width": 1162, "height": 1507 } } },
            { "type": "ImageWidget", "name": "background", "fields": { "rect": { "x": 0, "y": 0 }, "filename": "bg_personal" } },
            { "type": "ButtonWidget", "name": "close", "fields": { "rect": { "x": 1075, "y": 9 }, "filename": "close_btn", "hoveredFrame": 3 } },
            {
                "type": "TabBarWidget",
                "name": "BankTabs",
                "fields": {
                    "rect": { "x": 82, "y": 146 },
                    "filename": "tabs_sheet",
                    "inactiveFrames": [0, 0, 0, 0, 0, 0, 0],
                    "activeFrames": [1, 1, 1, 1, 1, 1, 1],
                    "disabledFrames": [-1, 0, 0, 0, 0, 0, 0],
                    "textStrings": ["Personal", "Shared", "Gems", "Materials", "Runes", "Relics", "Orbs"],
                    "tabSize": { "x": 139, "y": 72 },
                    "tabPadding": { "x": 0, "y": 0 }
                }
            },
            {
                "type": "Widget",
                "name": "basicstash_container",
                "children": [
                    {
                        "type": "InventoryGridWidget",
                        "name": "grid",
                        "fields": { "rect": { "x": 89, "y": 219 }, "cellCount": { "x": 10, "y": 10 }, "cellSize": { "x": 98, "y": 98 } }
                    }
                ]
            },
            {
                "type": "Widget",
                "name": "advancedstash_gems",
                "children": [
                    slot("gcv", 164, 232, 98, 98),
                    slot("gcr", 262, 232, 98, 98),
                    slot("gcb", 360, 232, 98, 98),
                    slot("gcg", 458, 232, 98, 98)
                ]
            },
            overlay("mat_overlay", "ov_mat", 86, 216),
            {
                "type": "Widget",
                "name": "advancedstash_materials",
                "children": [
                    slot("rvs", 102, 596, 98, 98),
                    slot("rvl", 200, 596, 98, 98),
                    slot("tbk", 298, 596, 98, 98),
                    slot("m01", 114, 218, 98, 98),
                    slot("m02", 212, 218, 98, 98),
                    slot("m03", 310, 218, 98, 98),
                    slot("a_b", 408, 218, 98, 98),
                    slot("q_q", 114, 512, 98, 98)
                ]
            },
            overlay("relics_overlay", "ov_relics", 86, 212),
            overlay("orbs_overlay", "ov_orbs", 86, 212),
            {
                "type": "Widget",
                "name": "advancedstash_runes",
                "children": [
                    slot("r01", 114, 218, 98, 98),
                    slot("r02", 212, 218, 98, 98),
                    slot("r03", 310, 218, 98, 98),
                    slot("r04", 408, 218, 98, 98),
                    slot("A0+", 114, 218, 98, 98),
                    slot("!_b", 212, 218, 98, 196),
                    slot("rc1", 440, 880, 98, 98),
                    slot("rc2", 538, 880, 98, 196),
                    slot("o01", 114, 218, 98, 98),
                    slot("x_y", 212, 218, 98, 98),
                    slot("o03", 450, 900, 98, 98),
                    slot("o04", 548, 900, 98, 98)
                ]
            },
            selector("sel_standard", "Standard"),
            selector("sel_extended", "Extended"),
            {
                "type": "Widget",
                "name": "advancedstash_horadriccube",
                "children": [
                    { "type": "ImageWidget", "name": "horadriccube_cells", "fields": { "rect": { "x": 432, "y": 786 }, "filename": "cube_cells" } },
                    {
                        "type": "InventoryGridWidget",
                        "name": "horadriccube_grid",
                        "fields": { "rect": { "x": 438, "y": 869, "scale": 0.2869 }, "cellCount": { "x": 10, "y": 8 }, "cellSize": { "x": 98, "y": 98 }, "gemSocketFilename": "cube_socket" }
                    },
                    { "type": "ImageWidget", "name": "horadriccube_cover", "fields": { "rect": { "x": 432, "y": 786 }, "filename": "cube_cover" } },
                    { "type": "ButtonWidget", "name": "convert", "fields": { "rect": { "x": 520, "y": 1239 }, "filename": "cube_convert", "hoveredFrame": 2, "tooltipString": "Transmute", "onClickMessage": "BankPanelMessage:Convert" } }
                ]
            }
        ]
    })
}

#[test]
fn seven_tab_multipage_discovery_cube_visibility_and_normalization() {
    use crate::inventory_layout::Variant;
    let tree = seven_tab_multipage_tree();
    let mut layout = StashTabsLayout::from_tree(&tree, &Profile::default()).unwrap();

    assert_eq!(layout.advanced.iter().map(|&(t, _)| t).collect::<Vec<_>>(), [2, 3, 4, 5, 6]);
    assert_eq!(layout.sub_page_count(2), 1);
    assert_eq!(layout.sub_page_count(3), 2);
    assert_eq!(layout.sub_page_count(4), 1);
    assert_eq!(layout.sub_page_count(5), 1);
    assert_eq!(layout.sub_page_count(6), 1);
    assert_eq!(layout.sub_page_count(7), 0);

    assert_eq!(layout.page_slots(2, 0).len(), 4);
    assert_eq!(layout.page_slots(3, 0).len(), 3);
    assert_eq!(layout.page_slots(3, 1).len(), 5);
    assert_eq!(layout.slots(3).len(), 8);
    assert_eq!(layout.page_slots(4, 0).len(), 4);
    assert_eq!(layout.page_slots(5, 0).len(), 4);
    assert_eq!(layout.page_slots(6, 0).len(), 4);
    assert_eq!(layout.all_slots().count(), 24);

    assert!(layout.advanced_tab(2).unwrap().pages[0].overlay.is_none());
    assert!(layout.advanced_tab(3).unwrap().pages[0].overlay.is_none());
    assert_eq!(layout.advanced_tab(3).unwrap().pages[1].overlay.as_ref().map(|o| o.tiles[0].sheet.as_str()), Some("ov_mat"));
    assert_eq!(layout.advanced_tab(3).unwrap().selectors.len(), 2);
    assert_eq!(layout.advanced_tab(3).unwrap().selectors[0].label.as_ref().map(|(_, t, _)| t.as_str()), Some("Standard"));
    assert_eq!(layout.advanced_tab(3).unwrap().selectors[1].label.as_ref().map(|(_, t, _)| t.as_str()), Some("Extended"));
    assert!(layout.advanced_tab(4).unwrap().pages[0].overlay.is_none());
    assert_eq!(layout.advanced_tab(5).unwrap().pages[0].overlay.as_ref().map(|o| o.tiles[0].sheet.as_str()), Some("ov_relics"));
    assert_eq!(layout.advanced_tab(6).unwrap().pages[0].overlay.as_ref().map(|o| o.tiles[0].sheet.as_str()), Some("ov_orbs"));

    assert!(layout.advanced_tab(2).unwrap().pages[0].show_cube);
    assert!(layout.advanced_tab(3).unwrap().pages[0].show_cube);
    assert!(layout.advanced_tab(3).unwrap().pages[1].show_cube);
    assert!(layout.advanced_tab(4).unwrap().pages[0].show_cube);
    assert!(!layout.advanced_tab(5).unwrap().pages[0].show_cube);
    assert!(!layout.advanced_tab(6).unwrap().pages[0].show_cube);

    let table: HashSet<&str> = ["gcv", "a_b", "q@q", "!@b", "a0+", "r01", "o01"].into_iter().collect();
    layout.normalize_codes(|c| table.contains(c.to_ascii_lowercase().as_str()));
    assert_eq!(layout.page_slots(3, 1)[3].code, "a_b");
    assert_eq!(layout.page_slots(3, 1)[4].code, "q@q");
    assert_eq!(layout.page_slots(5, 0)[1].code, "!@b");
    assert_eq!(layout.page_slots(6, 0)[1].code, "x_y");
    assert!(layout.slots(3).iter().any(|s| s.code == "q@q"));
    assert!(layout.slots(5).iter().any(|s| s.code == "!@b"));

    assert_eq!(layout.tab_for_code("gcv"), Some(2));
    assert_eq!(layout.tab_for_code("RVS"), Some(3));
    assert_eq!(layout.tab_for_code("Q@Q"), Some(3));
    assert_eq!(layout.tab_for_code("r04"), Some(4));
    assert_eq!(layout.tab_for_code("a0+"), Some(5));
    assert_eq!(layout.tab_for_code(" !@B "), Some(5));
    assert_eq!(layout.tab_for_code("o04"), Some(6));
    assert_eq!(layout.tab_for_code("missing"), None);

    let stash_layout = StashLayout::from_tree(&tree, &Profile::default(), Variant::Expansion).unwrap();
    let bar = stash_layout.tabs.as_ref().unwrap();
    let mut tabs = StashTabs::default();
    tabs.load(|| tree.clone(), &Profile::default());
    tabs.normalize_codes(|c| table.contains(c.to_ascii_lowercase().as_str()));
    tabs.set_caps(StashCaps { shared_pages: 3, advanced: Some(vec![]), ..Default::default() });
    tabs.set_named_tabs(vec![named("Relics", &[], &[]), named("Orbs", &[], &[])]);
    for t in 2..=6 {
        assert!(tabs.tab_enabled(t), "tab {t} should be enabled");
        assert!(tabs.select(t), "tab {t} should be selectable");
    }
    assert!(!tabs.tab_enabled(7) && !tabs.select(7));
    assert_eq!(tabs.slot_named(bar, 5, "Relics"), None);
    assert_eq!(tabs.slot_named(bar, 6, "Orbs"), None);

    let base_bg = stash_layout.background.as_ref();
    tabs.select(PERSONAL);
    assert_eq!(tabs.background(base_bg).unwrap().sheet(), "bg_personal");
    tabs.select(4);
    assert_eq!(tabs.background(base_bg).unwrap().sheet(), "bg_runes");
    tabs.select(5);
    assert_eq!(tabs.background(base_bg).unwrap().sheet(), "bg_runes");
    tabs.select(6);
    assert_eq!(tabs.background(base_bg).unwrap().sheet(), "bg_runes");
}

#[test]
fn multipage_subpage_arrows_hover_scaling_cube_hiding_and_drop_clicks() {
    use crate::assets::{Assets, Files, Sheet, FONT_EXOCET, LAYOUTS, PROFILE_HD};
    use crate::draw::Tex;
    use crate::inventory::Inventory;
    use crate::inventory_layout::Variant;
    use crate::stash_panel::{StashFrame, StashPanel, EXPANSION_FILE};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    struct MemFiles(HashMap<String, Vec<u8>>);
    impl Files for MemFiles {
        fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
            self.0.get(rel).cloned().ok_or_else(|| format!("missing {rel}"))
        }
    }

    let tree = seven_tab_multipage_tree();
    let misc_tsv = "name\tcode\nAlpha\ta_b\nBeta\tq@q\nGamma\t!@b\nDelta\tA0+\n";
    let mut files = HashMap::new();
    files.insert(PROFILE_HD.into(), b"{}".to_vec());
    files.insert(FONT_EXOCET.into(), crate::search_list::test_support::box_font());
    files.insert(format!("{LAYOUTS}{EXPANSION_FILE}"), serde_json::to_vec(&tree).unwrap());
    files.insert(crate::merchant_prices::MISC.into(), misc_tsv.as_bytes().to_vec());

    let assets = Assets::load(Box::new(MemFiles(files))).unwrap();
    for (name, w, h, frames) in [
        ("bg_personal", 1162, 1507, 1),
        ("bg_gems", 1162, 1507, 1),
        ("bg_materials", 1162, 1507, 1),
        ("bg_runes", 1162, 1507, 1),
        ("ov_mat", 900, 900, 1),
        ("ov_relics", 900, 900, 1),
        ("ov_orbs", 900, 900, 1),
        ("extra_sel", 250, 150, 1),
        ("arrow_left", 64, 64, 4),
        ("arrow_right", 64, 64, 4),
        ("tabs_sheet", 139, 72, 2),
        ("close_btn", 64, 64, 4),
        ("cube_cover", 280, 220, 1),
        ("cube_convert", 64, 64, 4),
        ("tall_icon", 98, 196, 1),
    ] {
        assets.insert_sheet(name, Sheet::solid(name, w, h, frames, [255, 255, 255, 255]));
    }

    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let stash_layout = StashLayout::load(&assets, Variant::Expansion).unwrap();
    let transform = stash_layout.transform([1920., 1080.]);
    let pt = |r: LRect| transform.point([r.x + r.w * 0.5, r.y + r.h * 0.5]);
    let inv = Inventory { size: [10, 10], equipment: &[], items: &[] };
    let frame = StashFrame { stash: &inv, gold_bank: Some(100), carried: None, inventory: None };

    let mut panel = StashPanel::default();
    panel.ensure_expansion_tabs_loaded(&assets);
    assert!(panel.tabs.layout_has_material_slot("q@q"));
    assert!(panel.tabs.layout_has_material_slot("!@b"));
    assert!(panel.tabs.layout_has_material_slot("a_b"));

    panel.set_open(true);
    panel.tabs.set_caps(StashCaps {
        shared_pages: 2,
        advanced: Some(vec![
            AdvancedCount { code: "A0+".into(), count: 3, icon: Some("tall_icon".into()) },
            AdvancedCount { code: "rvs".into(), count: 2, icon: None },
            AdvancedCount { code: "m01".into(), count: 5, icon: None },
        ]),
        shared_gold: None,
        cube: false,
    });

    let mut step = |panel: &mut StashPanel, confirmed, cursor, press: Option<bool>| -> Vec<crate::draw::Quad> {
        let input = match press {
            Some(pressed) => Input { cursor, pressed, down: pressed, released: !pressed, ..Default::default() },
            None => Input { cursor, ..Default::default() },
        };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        let _ = panel.draw_confirmed(&mut ui, &stash_layout, &frame, confirmed, false, false);
        ui.finish().0.quads
    };
    let has_sheet = |quads: &[crate::draw::Quad], name: &str| {
        let target = assets.sheet(name).unwrap();
        quads.iter().any(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &target)))
    };

    // Tab 3 sub-page 0: cube shown, no page-1 overlay, hovering page-0 slot works even when pending.
    assert!(panel.tabs.select(3));
    let p0_slot = LRect { x: 102., y: 596., w: 98., h: 98. };
    let p1_slot = LRect { x: 114., y: 218., w: 98., h: 98. };
    let quads = step(&mut panel, None, pt(p0_slot), None);
    assert!(has_sheet(&quads, "cube_cover") && has_sheet(&quads, "cube_convert"));
    assert!(!has_sheet(&quads, "ov_mat"));
    assert_eq!(panel.hovered_slot().map(|(c, _)| c), Some("rvs"));
    assert_eq!(panel.tabs.hovered_slot().map(|(c, _)| c), Some("rvs"));

    // Clicking selector right arrow switches sub-page 0 -> 1 without firing drop click.
    let right_arrow = LRect { x: 98. + 141., y: 1236. + 74., w: 64., h: 64. };
    let left_arrow = LRect { x: 98. + 45., y: 1236. + 74., w: 64., h: 64. };
    for pressed in [true, false] {
        step(&mut panel, Some((3, 0)), pt(right_arrow), Some(pressed));
    }
    assert_eq!(panel.tabs.sub_page(3), 1);
    assert!(!panel.take_advanced_drop_click());

    // Sub-page 1 renders its overlay and page-1 slots instead of page-0 slots.
    let quads = step(&mut panel, Some((3, 0)), pt(p1_slot), None);
    assert!(has_sheet(&quads, "ov_mat"));
    assert!(has_sheet(&quads, "cube_cover"));
    assert_eq!(panel.hovered_slot().map(|(c, _)| c), Some("m01"));

    // Clicking selector left arrow wraps sub-page 1 -> 0 cleanly.
    for pressed in [true, false] {
        step(&mut panel, Some((3, 0)), pt(left_arrow), Some(pressed));
    }
    assert_eq!(panel.tabs.sub_page(3), 0);
    assert!(!panel.take_advanced_drop_click());

    // Clicking a slot or empty advanced background sets advanced_drop_click; clicking tab or close does not.
    for pressed in [true, false] {
        step(&mut panel, Some((3, 0)), pt(p0_slot), Some(pressed));
    }
    assert!(panel.take_advanced_drop_click());
    assert!(!panel.take_advanced_drop_click());

    let empty_bg = transform.point([800., 500.]);
    for pressed in [true, false] {
        step(&mut panel, Some((3, 0)), empty_bg, Some(pressed));
    }
    assert!(panel.take_advanced_drop_click());

    let bar = stash_layout.tabs.as_ref().unwrap();
    for pressed in [true, false] {
        step(&mut panel, Some((3, 0)), pt(bar.tab_rect(5)), Some(pressed));
    }
    assert_eq!(panel.tabs.tab(), 5);
    assert!(!panel.take_advanced_drop_click());

    // Tab 5 hides cube cover & convert and aspect-fits a 1x2 tall icon inside a 1x1 slot.
    let a0_slot = LRect { x: 114., y: 218., w: 98., h: 98. };
    let quads = step(&mut panel, Some((5, 0)), pt(a0_slot), None);
    assert!(has_sheet(&quads, "ov_relics"));
    assert!(!has_sheet(&quads, "cube_cover") && !has_sheet(&quads, "cube_convert"));
    let tall = assets.sheet("tall_icon").unwrap();
    let icon_quad = quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &tall))).unwrap();
    let slot_area = transform.rect(a0_slot);
    assert!(icon_quad.dst[2] <= slot_area.w + 0.01 && icon_quad.dst[3] <= slot_area.h + 0.01);
    assert!((icon_quad.dst[3] - slot_area.h).abs() < 0.01 && (icon_quad.dst[2] - slot_area.w * 0.5).abs() < 0.01);

    // Clicking close button closes the panel without firing advanced_drop_click.
    let close_rect = LRect { x: 1075., y: 9., w: 64., h: 64. };
    for pressed in [true, false] {
        step(&mut panel, Some((5, 0)), pt(close_rect), Some(pressed));
    }
    assert!(!panel.is_open());
    assert!(!panel.take_advanced_drop_click());
}

#[test]
fn embedded_stash_cube_cells_scaled_grid_items_and_transmute_button() {
    use crate::assets::{Assets, Files, Sheet, FONT_EXOCET, LAYOUTS, PROFILE_HD};
    use crate::draw::Tex;
    use crate::horadric_cube_panel::{CubeCursorPlace, CubeEvent, CubeMove, CubePlace};
    use crate::inventory::{Inventory, Item, ItemVisuals, Location, ServerCursor};
    use crate::inventory_layout::Variant;
    use crate::stash_panel::{EmbeddedCubeFrame, StashFrame, StashPanel, EXPANSION_FILE};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    struct MemFiles(HashMap<String, Vec<u8>>);
    impl Files for MemFiles {
        fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
            self.0.get(rel).cloned().ok_or_else(|| format!("missing {rel}"))
        }
    }

    let tree = seven_tab_multipage_tree();
    let parsed = StashTabsLayout::from_tree(&tree, &Profile::default()).unwrap();
    let cells_img = parsed.cube_cells.as_ref().expect("horadriccube_cells parsed");
    assert_eq!((cells_img.at, cells_img.sheet.as_str(), cells_img.frame), ([432., 786.], "cube_cells", 0));
    let cube_grid = parsed.cube_grid.as_ref().expect("horadriccube_grid parsed");
    assert_eq!((cube_grid.origin, cube_grid.cells), ([438., 869.], [10, 8]));
    assert!((cube_grid.scale - 0.2869).abs() < 1e-6);
    assert!((cube_grid.cell[0] - 98. * 0.2869).abs() < 1e-4);
    assert!((cube_grid.cell[1] - 98. * 0.2869).abs() < 1e-4);
    assert_eq!(cube_grid.gem_socket.as_deref(), Some("cube_socket"));
    let convert_btn = parsed.convert.as_ref().expect("convert button parsed");
    assert_eq!(
        (convert_btn.at, convert_btn.sheet.as_str(), convert_btn.hovered_frame, convert_btn.tooltip.as_str(), convert_btn.message.as_str()),
        ([520., 1239.], "cube_convert", 2, "Transmute", "BankPanelMessage:Convert")
    );

    let mut files = HashMap::new();
    files.insert(PROFILE_HD.into(), b"{}".to_vec());
    files.insert(FONT_EXOCET.into(), crate::search_list::test_support::box_font());
    files.insert(format!("{LAYOUTS}{EXPANSION_FILE}"), serde_json::to_vec(&tree).unwrap());
    let assets = Assets::load(Box::new(MemFiles(files))).unwrap();
    for (name, w, h, frames) in [
        ("bg_personal", 1162, 1507, 1),
        ("bg_gems", 1162, 1507, 1),
        ("bg_materials", 1162, 1507, 1),
        ("bg_runes", 1162, 1507, 1),
        ("ov_mat", 900, 900, 1),
        ("ov_relics", 900, 900, 1),
        ("ov_orbs", 900, 900, 1),
        ("extra_sel", 250, 150, 1),
        ("arrow_left", 64, 64, 4),
        ("arrow_right", 64, 64, 4),
        ("tabs_sheet", 139, 72, 2),
        ("close_btn", 64, 64, 4),
        ("cube_cells", 293, 391, 1),
        ("cube_cover", 293, 391, 1),
        ("cube_convert", 116, 116, 3),
        ("gem_item", 98, 98, 1),
        ("tall_item", 98, 196, 1),
    ] {
        assets.insert_sheet(name, Sheet::solid(name, w, h, frames, [255, 255, 255, 255]));
    }

    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let stash_layout = StashLayout::load(&assets, Variant::Expansion).unwrap();
    let transform = stash_layout.transform([1920., 1080.]);
    let inv = Inventory { size: [10, 10], equipment: &[], items: &[] };
    let frame = StashFrame { stash: &inv, gold_bank: None, carried: None, inventory: None };
    let cube_items = [
        Item { id: 101, label: "Gem", size: [1, 1], location: Location::Bag { column: 0, row: 0 }, icon: Some("gem_item") },
        Item { id: 102, label: "Staff", size: [1, 1], location: Location::Bag { column: 9, row: 7 }, icon: Some("tall_item") },
    ];
    let cube_inv = Inventory { size: [10, 8], equipment: &[], items: &cube_items };
    let visuals = ItemVisuals::default();

    let mut panel = StashPanel::default();
    panel.set_open(true);
    panel.tabs.set_caps(StashCaps { shared_pages: 2, advanced: Some(vec![]), shared_gold: None, cube: true });
    assert!(panel.tabs.select(2));

    let same_sheet = |q: &crate::draw::Quad, name: &str| {
        let target = assets.sheet(name).unwrap();
        matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &target))
    };

    let cell_center = |col: u8, row: u8| {
        let r = transform.rect(cube_grid.footprint(col, row, [1, 1]));
        r.center()
    };
    let convert_center = {
        let p = transform.point(convert_btn.at);
        let scale = 1080. / crate::ui::LAYOUT_HEIGHT;
        [p[0] + 58. * scale, p[1] + 58. * scale]
    };

    // With caps.cube = true, cube_cells draws BEFORE cube items, cover is hidden, and items fit their scaled cells.
    let cube_frame = EmbeddedCubeFrame { cube: &cube_inv, carried: None, transmute_ready: false, red_items: &[], item_visuals: &visuals };
    let hover_input = Input { cursor: cell_center(9, 7), ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &hover_input, &mut state, 1920, 1080);
    let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&cube_frame), Some((2, 0)), false, false);
    let quads = ui.finish().0.quads;
    let cells_pos = quads.iter().position(|q| same_sheet(q, "cube_cells")).expect("cube_cells drawn");
    let gem_pos = quads.iter().position(|q| same_sheet(q, "gem_item")).expect("gem_item drawn");
    let tall_pos = quads.iter().position(|q| same_sheet(q, "tall_item")).expect("tall_item drawn");
    assert!(cells_pos < gem_pos && cells_pos < tall_pos, "cube_cells must draw before cube items");
    assert!(!quads.iter().any(|q| same_sheet(q, "cube_cover")), "cover hidden when player owns cube");
    let tall_cell = transform.rect(cube_grid.footprint(9, 7, [1, 1]));
    let tall_quad = &quads[tall_pos];
    assert!(tall_quad.dst[2] <= tall_cell.w + 0.01 && tall_quad.dst[3] <= tall_cell.h + 0.01);
    assert!((tall_quad.dst[3] - tall_cell.h).abs() < 0.01 && (tall_quad.dst[2] - tall_cell.w * 0.5).abs() < 0.01);
    assert_eq!(panel.hovered_cube_item(), Some(102));
    assert_eq!(panel.hovered_cube_tooltip_anchor(102), Some(tall_cell));
    // Disabled 3-frame Transmute button draws frame 0 (normal), not frame 2 (hovered).
    let conv_quad = quads.iter().find(|q| same_sheet(q, "cube_convert")).expect("convert drawn");
    assert!(conv_quad.src[0].abs() < 1e-4, "disabled convert uses normal frame 0, src={:?}", conv_quad.src);

    // Clicking convert when transmute_ready = true emits CubeEvent::Transmute and does not trigger advanced_drop_click.
    let armed_cube = EmbeddedCubeFrame { cube: &cube_inv, carried: None, transmute_ready: true, red_items: &[], item_visuals: &visuals };
    for pressed in [true, false] {
        let input = Input { cursor: convert_center, pressed, down: pressed, released: !pressed, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&armed_cube), Some((2, 0)), false, false);
    }
    assert_eq!(panel.take_cube_event(), Some(CubeEvent::Transmute));
    assert!(!panel.take_advanced_drop_click());

    // Picking item 101 at (0, 0) and placing it at (4, 3) emits CubeEvent::Move.
    for pressed in [true, false] {
        let input = Input { cursor: cell_center(0, 0), pressed, down: pressed, released: !pressed, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&armed_cube), Some((2, 0)), false, false);
    }
    assert!(panel.carrying_cube(&cube_inv) && panel.selected_cube_item(&cube_inv) == Some(101));
    assert!(!panel.take_advanced_drop_click());

    for pressed in [true, false] {
        let input = Input { cursor: cell_center(4, 3), pressed, down: pressed, released: !pressed, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&armed_cube), Some((2, 0)), false, false);
    }
    assert_eq!(
        panel.take_cube_event(),
        Some(CubeEvent::Move(CubeMove {
            item_id: 101,
            from: CubePlace::Cube { column: 0, row: 0 },
            to: CubePlace::Cube { column: 4, row: 3 },
        }))
    );
    assert!(!panel.take_advanced_drop_click());

    // Placing an Inventory-carried item into embedded cube emits Inventory -> Cube move without drop click.
    panel.clear_local_selection();
    let carried = Item { id: 205, label: "Rune", size: [1, 1], location: Location::Bag { column: 2, row: 1 }, icon: Some("gem_item") };
    let carry_cube = EmbeddedCubeFrame { cube: &cube_inv, carried: Some(carried), transmute_ready: true, red_items: &[], item_visuals: &visuals };
    for pressed in [true, false] {
        let input = Input { cursor: cell_center(5, 2), pressed, down: pressed, released: !pressed, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&carry_cube), Some((2, 0)), false, false);
    }
    assert_eq!(
        panel.take_cube_event(),
        Some(CubeEvent::Move(CubeMove {
            item_id: 205,
            from: CubePlace::Inventory(Location::Bag { column: 2, row: 1 }),
            to: CubePlace::Cube { column: 5, row: 2 },
        }))
    );
    assert!(!panel.take_advanced_drop_click());

    // Placing a server-cursor item into embedded cube records CubeCursorPlace without drop click.
    panel.set_server_cursor(Some(ServerCursor { id: 309, size: Some([1, 1]) }));
    for pressed in [true, false] {
        let input = Input { cursor: cell_center(6, 5), pressed, down: pressed, released: !pressed, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&armed_cube), Some((2, 0)), false, false);
    }
    assert_eq!(panel.take_cube_cursor_place(), Some(CubeCursorPlace { item_id: 309, column: 6, row: 5 }));
    assert!(!panel.take_advanced_drop_click());

    // Without caps.cube, cube_cover is drawn and cube_cells + cube items are hidden.
    panel.set_server_cursor(None);
    panel.tabs.set_caps(StashCaps { shared_pages: 2, advanced: Some(vec![]), shared_gold: None, cube: false });
    let idle = Input::default();
    let mut ui = Ui::new(&assets, &mut fonts, &idle, &mut state, 1920, 1080);
    let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&armed_cube), Some((2, 0)), false, false);
    let quads = ui.finish().0.quads;
    assert!(quads.iter().any(|q| same_sheet(q, "cube_cover")));
    assert!(!quads.iter().any(|q| same_sheet(q, "cube_cells")));
    assert!(!quads.iter().any(|q| same_sheet(q, "gem_item")));
}

fn classic_sd_profile() -> Profile {
    Profile::from_value(serde_json::json!({
        "LeftPanelAnchor": { "x": 0.5, "y": 0.5 },
        "ItemCellSize": { "x": 29, "y": 29 }
    }))
}

fn classic_base_tree() -> Value {
    serde_json::json!({
        "type": "BankPanel",
        "name": "BankOriginalLayout",
        "fields": { "rect": { "x": -320, "y": -240, "width": 320, "height": 432 }, "anchor": "$LeftPanelAnchor" },
        "children": [
            { "type": "ClickCatcherWidget", "name": "click_catcher", "fields": { "rect": { "width": 320, "height": 432 } } },
            { "type": "GridImageWidget", "name": "background", "fields": { "filename": "PANEL\\bank", "frames": 4, "rows": 2 } },
            { "type": "TextBoxWidget", "name": "gold_amount", "fields": { "rect": { "x": 165, "y": 220 } } },
            { "type": "ButtonWidget", "name": "gold_withdraw", "fields": { "rect": { "x": 75, "y": 218 }, "filename": "PANEL\\goldcoinbtn", "onClickMessage": "BankPanelMessage:Withdraw" } },
            { "type": "ButtonWidget", "name": "close", "fields": { "rect": { "x": 275, "y": 383 }, "filename": "PANEL\\buysellbtn", "normalFrame": 10, "pressedFrame": 11, "onClickMessage": "BankPanelMessage:Close" } },
            { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 74, "y": 273 }, "cellCount": { "x": 6, "y": 4 }, "cellSize": "$ItemCellSize", "gemSocketFilename": "PANEL\\gemsocket" } }
        ]
    })
}

fn classic_seven_tab_tree() -> Value {
    let slot = |code: &str, x: i32, y: i32, w: i32, h: i32| {
        serde_json::json!({
            "type": "AdvancedStashSlotWidget",
            "name": code,
            "fields": { "itemCode": code, "rect": { "x": x, "y": y, "width": w, "height": h } }
        })
    };
    let tile = |name: &str, sheet: &str, x: i32, y: i32| {
        serde_json::json!({
            "type": "ImageWidget",
            "name": name,
            "fields": { "rect": { "x": x, "y": y }, "filename": sheet, "visible": false }
        })
    };
    let selector = |name: &str, label: &str| {
        serde_json::json!({
            "type": "ImageWidget",
            "name": name,
            "fields": { "rect": { "x": 25, "y": 350, "width": 72, "height": 56 }, "filename": "PANEL\\extra_sel", "visible": false },
            "children": [
                {
                    "type": "TextBoxWidget",
                    "name": format!("{name}_text"),
                    "fields": {
                        "text": label,
                        "rect": { "x": 0, "y": 2, "width": 72, "height": 18 },
                        "style": { "fontColor": "$PanelTitleColor", "pointSize": "$MediumFontSize", "alignment": { "h": "center", "v": "center" }, "dropShadow": "$DefaultDropShadow" }
                    }
                },
                {
                    "type": "ButtonWidget",
                    "name": format!("{name}_l"),
                    "fields": {
                        "rect": { "x": 4, "y": 22, "width": 32, "height": 32 },
                        "filename": "PANEL\\buysellbtn",
                        "normalFrame": 12,
                        "pressedFrame": 13,
                        "onClickMessage": "PanelManager:OpenPanel:test/MaterialsSubPages"
                    }
                },
                {
                    "type": "ButtonWidget",
                    "name": format!("{name}_r"),
                    "fields": {
                        "rect": { "x": 36, "y": 22, "width": 32, "height": 32 },
                        "filename": "PANEL\\buysellbtn",
                        "normalFrame": 14,
                        "pressedFrame": 15,
                        "onClickMessage": "PanelManager:OpenPanel:test/MaterialsSubPages"
                    }
                }
            ]
        })
    };
    let basic = serde_json::json!({
        "type": "Widget",
        "name": "basicstash_container",
        "children": [
            { "type": "TextBoxWidget", "name": "gold_amount", "fields": { "rect": { "x": 40, "y": 358 } } },
            { "type": "ButtonWidget", "name": "gold_withdraw", "fields": { "rect": { "x": 15, "y": 357 }, "filename": "PANEL\\goldcoinbtn", "onClickMessage": "BankPanelMessage:Withdraw" } },
            { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 15, "y": 63 }, "cellCount": { "x": 10, "y": 10 }, "cellSize": "$ItemCellSize", "gemSocketFilename": "PANEL\\gemsocket" } },
            {
                "type": "Widget",
                "name": "SharedStashTabContainer",
                "children": [
                    {
                        "type": "Widget",
                        "name": "StashNavigation",
                        "fields": { "rect": { "x": 15, "y": 385, "width": 164, "height": 32 } },
                        "children": [
                            { "type": "ButtonWidget", "name": "StashLeftArrow", "fields": { "rect": { "x": 0, "y": 0, "width": 32, "height": 32 }, "filename": "PANEL\\buysellbtn", "normalFrame": 12, "pressedFrame": 13, "onClickMessage": "BankPanelMessage:SharedStashLeft" } },
                            { "type": "TextBoxWidget", "name": "CurrentSharedStashText", "fields": { "text": "Page %u / %u", "rect": { "x": 42, "y": 5, "width": 105, "height": 23 }, "style": { "alignment": { "h": "center", "v": "center" } } } },
                            { "type": "ButtonWidget", "name": "StashRightArrow", "fields": { "rect": { "x": 153, "y": 0, "width": 32, "height": 32 }, "filename": "PANEL\\buysellbtn", "normalFrame": 14, "pressedFrame": 15, "onClickMessage": "BankPanelMessage:SharedStashRight" } }
                        ]
                    }
                ]
            }
        ]
    });
    let cube = serde_json::json!({
        "type": "Widget",
        "name": "advancedstash_horadriccube",
        "children": [
            { "type": "ImageWidget", "name": "horadriccube_cells", "fields": { "rect": { "x": 116, "y": 223 }, "filename": "PANEL\\stash_cubecells" } },
            { "type": "InventoryGridWidget", "name": "horadriccube_grid", "fields": { "rect": { "x": 119, "y": 249, "scale": 0.2759 }, "cellCount": { "x": 10, "y": 8 }, "cellSize": "$ItemCellSize", "gemSocketFilename": "PANEL\\gemsocket" } },
            { "type": "ButtonWidget", "name": "convert", "fields": { "rect": { "x": 143, "y": 355 }, "filename": "PANEL\\miniconvert", "tooltipString": "Transmute", "onClickMessage": "BankPanelMessage:Convert" } },
            { "type": "ImageWidget", "name": "horadriccube_cover", "fields": { "rect": { "x": 116, "y": 223 }, "filename": "PANEL\\stash_cubecover" } }
        ]
    });
    let bank_tabs = serde_json::json!({
        "type": "TabBarWidget",
        "name": "BankTabs",
        "fields": {
            "tabCount": 7,
            "filename": "PANEL\\stash_tabs",
            "inactiveFrames": [0, 1, 2, 3, 4, 5, 6],
            "activeFrames": [7, 8, 9, 10, 11, 12, 13],
            "disabledFrames": [-1, 1, 2, 3, 4, 5, 6],
            "textStrings": ["", "", "", "", "", "", ""],
            "activeTextColor": { "r": 0, "g": 0, "b": 0, "a": 0 },
            "inactiveTextColor": { "r": 0, "g": 0, "b": 0, "a": 0 },
            "tabSize": { "x": 44, "y": 24 },
            "tabPadding": { "x": 1, "y": 0 },
            "onSwitchTabMessage": "BankPanelMessage:SelectTab"
        }
    });
    let children = vec![
        serde_json::json!({ "type": "ClickCatcherWidget", "name": "click_catcher" }),
        serde_json::json!({ "type": "GridImageWidget", "name": "background", "fields": { "filename": "PANEL\\expandedstash" } }),
        serde_json::json!({ "type": "ButtonWidget", "name": "close", "fields": { "rect": { "x": 272, "y": 384 } } }),
        bank_tabs,
        basic,
        serde_json::json!({
            "type": "Widget",
            "name": "advancedstash_gems",
            "children": [slot("gcw", 31, 63, 28, 28), slot("gfw", 31, 91, 28, 28), slot("gcr", 89, 63, 28, 28)]
        }),
        tile("extra_mat_bg_0", "PANEL\\extra_mat_bg_0", 24, 62),
        tile("extra_mat_bg_1", "PANEL\\extra_mat_bg_1", 280, 62),
        serde_json::json!({
            "type": "Widget",
            "name": "advancedstash_materials",
            "children": [
                slot("rvs", 28, 171, 28, 28),
                slot("rvl", 56, 171, 28, 28),
                slot("toa", 148, 171, 28, 28),
                slot("o01", 31, 63, 28, 28),
                slot("q_q", 60, 63, 28, 28)
            ]
        }),
        tile("extra_tab5_bg_0", "PANEL\\extra_tab5_bg_0", 24, 61),
        tile("extra_tab5_bg_1", "PANEL\\extra_tab5_bg_1", 280, 61),
        tile("extra_tab5_bg_2", "PANEL\\extra_tab5_bg_2", 24, 317),
        tile("extra_tab5_bg_3", "PANEL\\extra_tab5_bg_3", 280, 317),
        tile("extra_tab6_bg_0", "PANEL\\extra_tab6_bg_0", 24, 61),
        tile("extra_tab6_bg_1", "PANEL\\extra_tab6_bg_1", 280, 61),
        tile("extra_tab6_bg_2", "PANEL\\extra_tab6_bg_2", 24, 317),
        tile("extra_tab6_bg_3", "PANEL\\extra_tab6_bg_3", 280, 317),
        serde_json::json!({
            "type": "Widget",
            "name": "advancedstash_runes",
            "children": [
                slot("r01", 31, 63, 28, 28),
                slot("r02", 60, 63, 28, 28),
                slot("e01", 24, 63, 28, 28),
                slot("!_b", 51, 63, 28, 57),
                slot("s01", 125, 255, 28, 57),
                slot("c01", 24, 63, 28, 28),
                slot("x_y", 51, 63, 28, 28),
                slot("c02", 125, 255, 28, 28)
            ]
        }),
        selector("extra_sel_primary", "STANDARD"),
        selector("extra_sel_secondary", "EXTENDED"),
        cube,
    ];
    serde_json::json!({
        "basedOn": "BankOriginalLayout.json",
        "type": "BankPanel",
        "name": "BankExpansionLayout",
        "fields": {
            "backgroundFile": [
                "PANEL\\expandedstash",
                "PANEL\\additionalstash",
                "PANEL\\stash_gems",
                "PANEL\\stash_materials",
                "PANEL\\stash_runes"
            ]
        },
        "children": children
    })
}

fn classic_test_assets(mode: UiMode, misc_tsv: Option<&str>) -> Assets {
    use crate::assets::{Files, Sheet, FONT_EXOCET, LAYOUTS, PROFILE_HD, PROFILE_SD};
    use crate::stash_panel::{CLASSIC_SD_FILE, EXPANSION_SD_FILE};

    struct MemFiles(HashMap<String, Vec<u8>>);
    impl Files for MemFiles {
        fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
            self.0.get(rel).cloned().ok_or_else(|| format!("missing {rel}"))
        }
    }

    let mut files = HashMap::new();
    files.insert(PROFILE_HD.into(), b"{}".to_vec());
    files.insert(
        PROFILE_SD.into(),
        serde_json::to_vec(&serde_json::json!({
            "LeftPanelAnchor": { "x": 0.5, "y": 0.5 },
            "ItemCellSize": { "x": 29, "y": 29 }
        }))
        .unwrap(),
    );
    files.insert(FONT_EXOCET.into(), crate::search_list::test_support::box_font());
    files.insert(format!("{LAYOUTS}{CLASSIC_SD_FILE}"), serde_json::to_vec(&classic_base_tree()).unwrap());
    files.insert(format!("{LAYOUTS}{EXPANSION_SD_FILE}"), serde_json::to_vec(&classic_seven_tab_tree()).unwrap());
    if let Some(tsv) = misc_tsv {
        files.insert(crate::merchant_prices::MISC.into(), tsv.as_bytes().to_vec());
    }
    let assets = Assets::load(Box::new(MemFiles(files))).unwrap();
    let grid_bg = |name: &str| {
        let mut s = Sheet::solid(name, 256, 256, 4, [255, 255, 255, 255]);
        s.frame_rects = vec![[0, 0, 256, 256], [256, 0, 64, 256], [0, 0, 256, 176], [256, 0, 64, 176]];
        s
    };
    for name in ["PANEL\\expandedstash", "PANEL\\additionalstash", "PANEL\\stash_gems", "PANEL\\stash_materials", "PANEL\\stash_runes"] {
        assets.insert_sheet_for(mode, name, grid_bg(name));
    }
    for (name, w, h, frames) in [
        ("PANEL\\stash_tabs", 44, 24, 14),
        ("PANEL\\goldcoinbtn", 20, 18, 2),
        ("PANEL\\buysellbtn", 32, 32, 25),
        ("PANEL\\extra_sel", 72, 56, 1),
        ("PANEL\\extra_mat_bg_0", 256, 143, 1),
        ("PANEL\\extra_mat_bg_1", 17, 143, 1),
        ("PANEL\\extra_tab5_bg_0", 256, 256, 1),
        ("PANEL\\extra_tab5_bg_1", 17, 256, 1),
        ("PANEL\\extra_tab5_bg_2", 256, 93, 1),
        ("PANEL\\extra_tab5_bg_3", 17, 93, 1),
        ("PANEL\\extra_tab6_bg_0", 256, 256, 1),
        ("PANEL\\extra_tab6_bg_1", 17, 256, 1),
        ("PANEL\\extra_tab6_bg_2", 256, 93, 1),
        ("PANEL\\extra_tab6_bg_3", 17, 93, 1),
        ("PANEL\\stash_cubecells", 87, 116, 1),
        ("PANEL\\stash_cubecover", 87, 116, 1),
        ("PANEL\\miniconvert", 32, 32, 2),
        ("data/global/items/invgem.dc6", 28, 28, 1),
        ("data/global/items/invshrine.dc6", 28, 56, 1),
    ] {
        assets.insert_sheet_for(mode, name, Sheet::solid(name, w, h, frames, [255, 255, 255, 255]));
    }
    assets
}

#[test]
fn overlay_backdrop_groups_single_hd_and_multi_tile_classic_siblings() {
    use crate::inventory_layout::{merge_widget, PanelBackground, Variant};

    let hd_layout = StashTabsLayout::from_tree(&seven_tab_multipage_tree(), &Profile::default()).unwrap();
    let hd_mat_ov = hd_layout.advanced_tab(3).unwrap().pages[1].overlay.as_ref().unwrap();
    assert_eq!(hd_mat_ov.tiles.len(), 1);
    assert_eq!(hd_mat_ov.tiles[0].sheet, "ov_mat");

    let merged = merge_widget(&classic_base_tree(), &classic_seven_tab_tree());
    let profile = classic_sd_profile();
    let mut layout = StashTabsLayout::from_tree(&merged, &profile).unwrap();

    // All 5 advanced tabs (2..=6) + Personal (0) + Shared (1) + Materials sub-page 1 = 8 classic views.
    assert_eq!(layout.advanced.iter().map(|&(t, _)| t).collect::<Vec<_>>(), [2, 3, 4, 5, 6]);
    assert_eq!(layout.sub_page_count(2), 1);
    assert_eq!(layout.sub_page_count(3), 2);
    assert_eq!(layout.sub_page_count(4), 1);
    assert_eq!(layout.sub_page_count(5), 1);
    assert_eq!(layout.sub_page_count(6), 1);

    let mat_ov = layout.advanced_tab(3).unwrap().pages[1].overlay.as_ref().expect("2-tile materials overlay");
    assert_eq!(mat_ov.tiles.len(), 2);
    assert_eq!((mat_ov.tiles[0].at, mat_ov.tiles[0].sheet.as_str()), ([24., 62.], "PANEL\\extra_mat_bg_0"));
    assert_eq!((mat_ov.tiles[1].at, mat_ov.tiles[1].sheet.as_str()), ([280., 62.], "PANEL\\extra_mat_bg_1"));

    let tab5_ov = layout.advanced_tab(5).unwrap().pages[0].overlay.as_ref().expect("4-tile tab 5 overlay");
    assert_eq!(tab5_ov.tiles.len(), 4);
    assert_eq!(
        tab5_ov.tiles.iter().map(|t| (t.at, t.sheet.as_str())).collect::<Vec<_>>(),
        vec![
            ([24., 61.], "PANEL\\extra_tab5_bg_0"),
            ([280., 61.], "PANEL\\extra_tab5_bg_1"),
            ([24., 317.], "PANEL\\extra_tab5_bg_2"),
            ([280., 317.], "PANEL\\extra_tab5_bg_3"),
        ]
    );
    let tab6_ov = layout.advanced_tab(6).unwrap().pages[0].overlay.as_ref().expect("4-tile tab 6 overlay");
    assert_eq!(tab6_ov.tiles.len(), 4);
    assert_eq!(tab6_ov.tiles[3].sheet, "PANEL\\extra_tab6_bg_3");

    // 1x2 vertical slot dimensions preserved and `_` -> `@` code normalization works on classic slots.
    let tall_slot = layout.page_slots(5, 0).iter().find(|s| s.code == "!_b").expect("1x2 slot");
    assert_eq!((tall_slot.rect.w, tall_slot.rect.h), (28., 57.));
    let table: HashSet<&str> = ["q@q", "!@b", "x_y"].into_iter().collect();
    layout.normalize_codes(|c| table.contains(c.to_ascii_lowercase().as_str()));
    assert_eq!(layout.tab_for_code("q@q"), Some(3));
    assert_eq!(layout.tab_for_code("!@B"), Some(5));
    assert_eq!(layout.tab_for_code("x_y"), Some(6));

    // Cube plinth visibility on classic 10x8 cube at scale 0.2759.
    assert!(layout.advanced_tab(2).unwrap().pages[0].show_cube);
    assert!(layout.advanced_tab(3).unwrap().pages[0].show_cube);
    assert!(layout.advanced_tab(3).unwrap().pages[1].show_cube);
    assert!(layout.advanced_tab(4).unwrap().pages[0].show_cube);
    assert!(!layout.advanced_tab(5).unwrap().pages[0].show_cube);
    assert!(!layout.advanced_tab(6).unwrap().pages[0].show_cube);

    // Classic sub-page selector arrows keep their buysellbtn frames 12/13 & 14/15.
    let sels = &layout.advanced_tab(3).unwrap().selectors;
    assert_eq!(sels.len(), 2);
    assert_eq!(sels[0].rect, LRect { x: 25., y: 350., w: 72., h: 56. });
    assert_eq!(sels[0].buttons[0].frames, Frames { normal: 12, hovered: 12, pressed: 13, disabled: 12 });
    assert_eq!(sels[0].buttons[1].frames, Frames { normal: 14, hovered: 14, pressed: 15, disabled: 14 });

    // Classic GridImageWidget background swaps sheets across tabs while preserving 4-tile grid metadata.
    let stash_layout = StashLayout::from_tree(&merged, &profile, Variant::Expansion).unwrap();
    let mut tabs = StashTabs::default();
    tabs.load(|| merged.clone(), &profile);
    tabs.set_caps(StashCaps { shared_pages: 3, advanced: Some(vec![]), shared_gold: None, cube: true });
    for (tab, want) in [
        (PERSONAL, "PANEL\\expandedstash"),
        (SHARED, "PANEL\\additionalstash"),
        (2, "PANEL\\stash_gems"),
        (3, "PANEL\\stash_materials"),
        (4, "PANEL\\stash_runes"),
        (5, "PANEL\\stash_runes"),
        (6, "PANEL\\stash_runes"),
    ] {
        assert!(tabs.select(tab));
        assert!(matches!(
            tabs.background(stash_layout.background.as_ref()),
            Some(PanelBackground::Grid(ref g)) if g.sheet == want && g.frames == 4 && g.rows == 2
        ));
    }
}

#[test]
fn classic_slotted_tabs_icons_counts_subpage_selector_and_hit_testing() {
    use crate::draw::{Rect, Tex};
    use crate::inventory::Inventory;
    use crate::inventory_layout::Variant;
    use crate::stash_panel::{StashFrame, StashPanel};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let mode = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);
    let misc_tsv = "name\tcode\nSigil\tq@q\nSignet\t!@b\n";
    let assets = classic_test_assets(mode, Some(misc_tsv));
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let stash_layout = StashLayout::load_for(&assets, Variant::Expansion, mode).unwrap();
    let transform = stash_layout.transform_in_mode(mode, [1920., 1080.]);
    let pt = |r: LRect| transform.rect(r).center();
    let inv = Inventory { size: [10, 10], equipment: &[], items: &[] };
    let frame = StashFrame { stash: &inv, gold_bank: None, carried: None, inventory: None };

    let mut panel = StashPanel::default();
    panel.ensure_expansion_tabs_loaded_for(&assets, mode);
    assert!(panel.tabs.layout_has_material_slot("q@q"));
    assert!(panel.tabs.layout_has_material_slot("!@b"));

    panel.set_open(true);
    panel.tabs.set_caps(StashCaps {
        shared_pages: 3,
        advanced: Some(vec![
            AdvancedCount { code: "rvs".into(), count: 0, icon: Some("invgem".into()) },
            AdvancedCount { code: "rvl".into(), count: 14, icon: Some("invgem".into()) },
            AdvancedCount { code: "q@q".into(), count: 7, icon: Some("items/invgem".into()) },
            AdvancedCount { code: "e01".into(), count: 3, icon: Some("invshrine".into()) },
            AdvancedCount { code: "!@b".into(), count: 5, icon: Some("data/global/items/invshrine.dc6".into()) },
        ]),
        shared_gold: None,
        cube: false,
    });

    let mut step = |panel: &mut StashPanel, confirmed, cursor, press: Option<bool>, ctrl: bool| -> Vec<crate::draw::Quad> {
        let input = match press {
            Some(pressed) => Input { cursor, pressed, down: pressed, released: !pressed, ..Default::default() },
            None => Input { cursor, ..Default::default() },
        };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
        let _ = panel.draw_confirmed(&mut ui, &stash_layout, &frame, confirmed, ctrl, false);
        ui.finish().0.quads
    };
    let has_dc6 = |quads: &[crate::draw::Quad], name: &str| {
        let target = assets.sheet_for(mode, name).unwrap();
        quads.iter().any(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &target)))
    };

    // Materials sub-page 0: count 0 dimmed, count 14 bright + glyphs, hover + Ctrl+click works in Classic coordinates.
    assert!(panel.tabs.select(3));
    let rvs_rect = LRect { x: 28., y: 171., w: 28., h: 28. };
    let rvl_rect = LRect { x: 56., y: 171., w: 28., h: 28. };
    let quads = step(&mut panel, Some((3, 0)), pt(rvl_rect), None, false);
    assert_eq!(panel.hovered_slot(), Some(("rvl", transform.rect(rvl_rect))));
    let gem_sheet = assets.item_icon_for(mode, "invgem").unwrap();
    let gem_quads: Vec<_> = quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &gem_sheet))).collect();
    assert_eq!(gem_quads.len(), 2);
    assert_eq!(gem_quads[0].tint, [0.35, 0.35, 0.35, 0.6], "count 0 draws dimmed");
    assert_eq!(gem_quads[1].tint, [1., 1., 1., 1.], "count >= 1 draws bright");
    assert!(quads.iter().any(|q| matches!(q.tex, Tex::Glyphs)), "classic stack count + selector label emit glyphs");
    assert!(!has_dc6(&quads, "PANEL\\extra_mat_bg_0") && !has_dc6(&quads, "PANEL\\extra_mat_bg_1"));
    assert!(has_dc6(&quads, "PANEL\\extra_sel"));

    for pressed in [true, false] {
        step(&mut panel, Some((3, 0)), pt(rvs_rect), Some(pressed), true);
    }
    assert_eq!(panel.take_advanced_click(), Some(AdvancedClick { tab: 3, code: "rvs".into(), ctrl: true, shift: false }));
    assert!(panel.take_advanced_drop_click());

    // Selector right arrow at (25+36, 350+22) switches Materials sub-page 0 -> 1 without firing drop click.
    let right_arrow = LRect { x: 25. + 36., y: 350. + 22., w: 32., h: 32. };
    let left_arrow = LRect { x: 25. + 4., y: 350. + 22., w: 32., h: 32. };
    for pressed in [true, false] {
        step(&mut panel, Some((3, 0)), pt(right_arrow), Some(pressed), false);
    }
    assert_eq!(panel.tabs.sub_page(3), 1);
    assert!(!panel.take_advanced_drop_click());

    // Sub-page 1 draws both tiles of the 2-tile overlay and hit-tests normalized `q@q` slot.
    let qq_rect = LRect { x: 60., y: 63., w: 28., h: 28. };
    let quads = step(&mut panel, Some((3, 0)), pt(qq_rect), None, false);
    assert!(has_dc6(&quads, "PANEL\\extra_mat_bg_0") && has_dc6(&quads, "PANEL\\extra_mat_bg_1"));
    assert_eq!(panel.hovered_slot(), Some(("q@q", transform.rect(qq_rect))));

    // Selector left arrow wraps sub-page 1 -> 0.
    for pressed in [true, false] {
        step(&mut panel, Some((3, 0)), pt(left_arrow), Some(pressed), false);
    }
    assert_eq!(panel.tabs.sub_page(3), 0);

    // Tab 5 draws all 4 tiles of its 2x2 overlay, hides cube, and fits 1x2 classic DC6 into both 1x1 and 1x2 slots.
    assert!(panel.tabs.select(5));
    let tall_slot = LRect { x: 51., y: 63., w: 28., h: 57. };
    let sq_slot = LRect { x: 24., y: 63., w: 28., h: 28. };
    let quads = step(&mut panel, Some((5, 0)), pt(tall_slot), None, false);
    for tile_name in ["PANEL\\extra_tab5_bg_0", "PANEL\\extra_tab5_bg_1", "PANEL\\extra_tab5_bg_2", "PANEL\\extra_tab5_bg_3"] {
        assert!(has_dc6(&quads, tile_name), "missing 4-tile overlay piece {tile_name}");
    }
    assert!(!has_dc6(&quads, "PANEL\\stash_cubecover") && !has_dc6(&quads, "PANEL\\miniconvert"));
    assert_eq!(panel.hovered_slot(), Some(("!@b", transform.rect(tall_slot))));

    let shrine_sheet = assets.item_icon_for(mode, "invshrine").unwrap();
    let shrine_quads: Vec<_> = quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &shrine_sheet))).collect();
    assert_eq!(shrine_quads.len(), 2);
    let sq_screen = transform.rect(sq_slot);
    let tall_screen = transform.rect(tall_slot);
    assert!((shrine_quads[0].dst[3] - sq_screen.h).abs() < 0.05 && (shrine_quads[0].dst[2] - sq_screen.w * 0.5).abs() < 0.05);
    assert!(shrine_quads[1].dst[2] <= tall_screen.w + 0.05 && shrine_quads[1].dst[3] <= tall_screen.h + 0.05);
}

#[test]
fn classic_embedded_10x8_horadric_cube_scaled_grid_icons_and_convert() {
    use crate::draw::{Rect, Tex};
    use crate::horadric_cube_panel::{CubeCursorPlace, CubeEvent, CubeMove, CubePlace};
    use crate::inventory::{Inventory, Item, ItemVisuals, Location, ServerCursor};
    use crate::inventory_layout::Variant;
    use crate::stash_panel::{EmbeddedCubeFrame, StashFrame, StashPanel};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let mode = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);
    let assets = classic_test_assets(mode, None);
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let stash_layout = StashLayout::load_for(&assets, Variant::Expansion, mode).unwrap();
    let transform = stash_layout.transform_in_mode(mode, [1920., 1080.]);

    let mut panel = StashPanel::default();
    panel.ensure_expansion_tabs_loaded_for(&assets, mode);
    panel.set_open(true);
    panel.tabs.set_caps(StashCaps { shared_pages: 3, advanced: Some(vec![]), shared_gold: None, cube: true });
    assert!(panel.tabs.select(2));

    let cube_grid = panel.tabs.active_cube_grid().expect("classic 10x8 embedded cube grid");
    assert_eq!((cube_grid.origin, cube_grid.cells), ([119., 249.], [10, 8]));
    assert!((cube_grid.scale - 0.2759).abs() < 1e-6);
    assert!((cube_grid.cell[0] - 29. * 0.2759).abs() < 1e-4 && (cube_grid.cell[1] - 29. * 0.2759).abs() < 1e-4);

    let inv = Inventory { size: [10, 10], equipment: &[], items: &[] };
    let frame = StashFrame { stash: &inv, gold_bank: None, carried: None, inventory: None };
    let cube_items = [
        Item { id: 401, label: "Gem", size: [1, 1], location: Location::Bag { column: 0, row: 0 }, icon: Some("invgem") },
        Item { id: 402, label: "Shrine", size: [1, 1], location: Location::Bag { column: 9, row: 7 }, icon: Some("invshrine") },
    ];
    let cube_inv = Inventory { size: [10, 8], equipment: &[], items: &cube_items };
    let visuals = ItemVisuals::default();

    let cell_center = |col: u8, row: u8| transform.rect(cube_grid.footprint(col, row, [1, 1])).center();
    let convert_center = transform.rect(LRect { x: 143., y: 355., w: 32., h: 32. }).center();
    let same_dc6 = |q: &crate::draw::Quad, name: &str| {
        let target = assets.sheet_for(mode, name).unwrap();
        matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &target))
    };

    // Hovering (9, 7) draws cube_cells before aspect-fitted classic DC6 icons, hides cover, and keeps disabled 2-frame miniconvert on frame 0.
    let cube_frame = EmbeddedCubeFrame { cube: &cube_inv, carried: None, transmute_ready: false, red_items: &[], item_visuals: &visuals };
    let hover_input = Input { cursor: cell_center(9, 7), ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &hover_input, &mut state, 1920, 1080).with_mode(mode);
    let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&cube_frame), Some((2, 0)), false, false);
    let quads = ui.finish().0.quads;

    let cells_pos = quads.iter().position(|q| same_dc6(q, "PANEL\\stash_cubecells")).expect("classic cube_cells drawn");
    let gem_sheet = assets.item_icon_for(mode, "invgem").unwrap();
    let shrine_sheet = assets.item_icon_for(mode, "invshrine").unwrap();
    let gem_pos = quads.iter().position(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &gem_sheet))).expect("classic gem drawn");
    let shrine_pos = quads.iter().position(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &shrine_sheet))).expect("classic tall item drawn");
    assert!(cells_pos < gem_pos && cells_pos < shrine_pos);
    assert!(!quads.iter().any(|q| same_dc6(q, "PANEL\\stash_cubecover")));

    let cell_9_7 = transform.rect(cube_grid.footprint(9, 7, [1, 1]));
    let shrine_quad = &quads[shrine_pos];
    assert!(shrine_quad.dst[2] <= cell_9_7.w + 0.05 && shrine_quad.dst[3] <= cell_9_7.h + 0.05);
    assert!((shrine_quad.dst[3] - cell_9_7.h).abs() < 0.05 && (shrine_quad.dst[2] - cell_9_7.w * 0.5).abs() < 0.05);
    assert_eq!(panel.hovered_cube_item(), Some(402));
    assert_eq!(panel.hovered_cube_tooltip_anchor(402), Some(cell_9_7));

    let convert_sheet = assets.sheet_for(mode, "PANEL\\miniconvert").unwrap();
    let conv_quad = quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &convert_sheet))).expect("miniconvert drawn");
    assert_eq!(conv_quad.src, convert_sheet.frame_uv(0), "disabled 2-frame miniconvert draws frame 0");

    // Hovering enabled miniconvert also stays on frame 0; clicking emits CubeEvent::Transmute without advanced_drop_click.
    let armed = EmbeddedCubeFrame { cube: &cube_inv, carried: None, transmute_ready: true, red_items: &[], item_visuals: &visuals };
    let hover_conv = Input { cursor: convert_center, ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &hover_conv, &mut state, 1920, 1080).with_mode(mode);
    let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&armed), Some((2, 0)), false, false);
    let quads = ui.finish().0.quads;
    let conv_quad = quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &convert_sheet))).unwrap();
    assert_eq!(conv_quad.src, convert_sheet.frame_uv(0), "hovered 2-frame miniconvert draws frame 0");

    for pressed in [true, false] {
        let input = Input { cursor: convert_center, pressed, down: pressed, released: !pressed, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
        let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&armed), Some((2, 0)), false, false);
    }
    assert_eq!(panel.take_cube_event(), Some(CubeEvent::Transmute));
    assert!(!panel.take_advanced_drop_click());

    // Pick item 401 at (0, 0) and move to (5, 4); then test server-cursor placement at (7, 6).
    for pressed in [true, false] {
        let input = Input { cursor: cell_center(0, 0), pressed, down: pressed, released: !pressed, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
        let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&armed), Some((2, 0)), false, false);
    }
    assert_eq!(panel.selected_cube_item(&cube_inv), Some(401));
    for pressed in [true, false] {
        let input = Input { cursor: cell_center(5, 4), pressed, down: pressed, released: !pressed, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
        let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&armed), Some((2, 0)), false, false);
    }
    assert_eq!(
        panel.take_cube_event(),
        Some(CubeEvent::Move(CubeMove { item_id: 401, from: CubePlace::Cube { column: 0, row: 0 }, to: CubePlace::Cube { column: 5, row: 4 } }))
    );

    panel.set_server_cursor(Some(ServerCursor { id: 505, size: Some([1, 1]) }));
    for pressed in [true, false] {
        let input = Input { cursor: cell_center(7, 6), pressed, down: pressed, released: !pressed, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
        let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&armed), Some((2, 0)), false, false);
    }
    assert_eq!(panel.take_cube_cursor_place(), Some(CubeCursorPlace { item_id: 505, column: 7, row: 6 }));
    assert!(!panel.take_advanced_drop_click());

    // Without caps.cube, classic cover draws and cube_cells + items stay hidden.
    panel.set_server_cursor(None);
    panel.tabs.set_caps(StashCaps { shared_pages: 3, advanced: Some(vec![]), shared_gold: None, cube: false });
    let idle = Input::default();
    let mut ui = Ui::new(&assets, &mut fonts, &idle, &mut state, 1920, 1080).with_mode(mode);
    let _ = panel.draw_confirmed_with_cube(&mut ui, &stash_layout, &frame, Some(&armed), Some((2, 0)), false, false);
    let quads = ui.finish().0.quads;
    assert!(quads.iter().any(|q| same_dc6(q, "PANEL\\stash_cubecover")));
    assert!(!quads.iter().any(|q| same_dc6(q, "PANEL\\stash_cubecells")));
}

#[test]
fn tab_count_three_without_advanced_containers_does_not_fabricate_default_tabs() {
    let tree = serde_json::json!({
        "type": "BankPanel",
        "name": "BankExpansionLayout",
        "fields": { "backgroundFile": ["bg_personal", "bg_shared", "bg_extra"] },
        "children": [
            {
                "type": "TabBarWidget",
                "name": "BankTabs",
                "fields": {
                    "tabCount": 3,
                    "filename": "tabs",
                    "inactiveFrames": [0, 1, 2],
                    "activeFrames": [3, 4, 5],
                    "textStrings": ["Personal", "Shared", "Custom"]
                }
            }
        ]
    });
    let layout = StashTabsLayout::from_tree(&tree, &Profile::default()).unwrap();
    assert!(layout.advanced_tabs.is_empty(), "expected no fabricated advanced tabs, got {:?}", layout.advanced);
    assert!(layout.advanced.is_empty());
}
