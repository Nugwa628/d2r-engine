//! Vendor panel CPU tests.
//! - `installed_*`: the layout, profile, `ui` strings and `storepage.txt` read from the local game (GameFiles or CASC,
//!   `D2R_GAME`); skipped with a note when no game files are found. Expected values: host 3.3.93847.
//! - the others: small authored fixtures (no game data).
use super::*;
use crate::assets::{Files, GameReader};
use crate::inventory::EquipmentSlot;
use crate::jsonc::{parse, Profile};

/// Tiny synthetic profile: only the names the fixture uses (not installed values).
fn profile() -> Profile {
    Profile::from_value(
        parse(
            r#"{ "PanelRect": { "x": 10, "y": -20, "width": 300, "height": 400 }, "PanelAnchor": { "x": 0.0, "y": 0.5 },
                 "Cell": { "x": 10, "y": 10 }, "Small": 12 }"#,
        )
        .unwrap(),
    )
}

/// The installed file's shape with small numbers: two arts, a 4-tab bar, the three mode buttons, close, a 6 x 5 grid.
const FIXTURE: &str = r#"{
    "type": "VendorPanel", "name": "VendorPanelLayout", "fields": { "priority": 5, "rect": "$PanelRect", "anchor": "$PanelAnchor" },
    "children": [
        { "type": "ClickCatcherWidget", "name": "click_catcher", "fields": { "rect": { "x": 0, "y": 0, "width": 300, "height": 400 } } },
        { "type": "ImageWidget", "name": "background", "fields": { "filename": "Shop" } },
        { "type": "ImageWidget", "name": "background_repair", "fields": { "filename": "Forge" } },
        { "type": "TabBarWidget", "name": "tabs", "fields": { "rect": { "x": 8, "y": 16 }, "tabCount": 4, "filename": "Tabs",
            "inactiveFrames": [0, 0, 0, 0], "activeFrames": [1, 1, 1, 1], "textStrings": ["@A", "@W", "@W", "@M"],
            "textStyle": { "pointSize": "$Small" }, "tabSize": { "x": 25, "y": 7 }, "tabPadding": { "x": 0, "y": 0 } } },
        { "type": "ButtonWidget", "name": "button_repair", "fields": { "rect": { "x": 16, "y": 127 }, "filename": "R", "hoveredFrame": 2, "sound": "pass", "onClickMessage": "VendorPanelMessage:Repair" } },
        { "type": "ButtonWidget", "name": "button_repair_all", "fields": { "rect": { "x": 87, "y": 127 }, "filename": "RA", "tooltipString": "Repair all equipment: %d", "onClickMessage": "VendorPanelMessage:RepairAll" } },
        { "type": "ButtonWidget", "name": "button_refresh", "fields": { "rect": { "x": 87, "y": 127 }, "filename": "RF", "onClickMessage": "VendorPanelMessage:RefreshAll" } },
        { "type": "ButtonWidget", "name": "close", "fields": { "rect": { "x": 107, "y": 1 }, "filename": "X", "onClickMessage": "VendorPanelMessage:Close" } },
        { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 9, "y": 23 }, "cellCount": { "x": 6, "y": 5 }, "cellSize": "$Cell" } },
        { "type": "ImageWidget", "name": "gold_icon", "fields": { "rect": { "x": 42, "y": 130 }, "filename": "Coins" } },
        { "type": "TextBoxWidget", "name": "gold_amount", "fields": { "rect": { "x": 48, "y": 131, "width": 25, "height": 5 } } },
    ]
}"#;

fn layout() -> VendorLayout {
    VendorLayout::from_tree(&parse(FIXTURE).unwrap(), &profile()).unwrap()
}

fn item(id: u32, column: u8, row: u8, size: [u8; 2]) -> Item<'static> {
    Item { id, label: "x", size, location: Location::Bag { column, row }, icon: None }
}

const STORE: [StoreItem<'static>; 3] = [
    StoreItem { tab: 0, item: Item { id: 10, label: "cap", size: [2, 2], location: Location::Bag { column: 0, row: 0 }, icon: None } },
    StoreItem { tab: 3, item: Item { id: 30, label: "hp", size: [1, 1], location: Location::Bag { column: 4, row: 2 }, icon: None } },
    StoreItem { tab: 1, item: Item { id: 20, label: "sword", size: [1, 3], location: Location::Bag { column: 2, row: 1 }, icon: None } },
];

#[test]
fn fixture_reads_the_widgets() {
    let l = layout();
    assert_eq!((l.anchor, l.rect.x, l.rect.w, l.priority), ([0., 0.5], 10., 300., Some(5)));
    assert_eq!(l.background(VendorMode::Trade).map(|i| i.sheet()), Some("Shop"));
    assert_eq!(l.background(VendorMode::Gamble).map(|i| i.sheet()), Some("Shop"));
    assert_eq!(l.background(VendorMode::Repair).map(|i| i.sheet()), Some("Forge"));
    assert_eq!((l.grid.origin, l.grid.cells, l.grid.cell), ([9., 23.], [6, 5], [10., 10.]));
    assert_eq!((l.tabs.labels.len(), l.tabs.tab_rect(2).x, l.tabs.frame(1, crate::stash_panel::TabState::Active)), (4, 58., Some(1)));
    assert!(l.tabs.disabled_frames.is_empty() && l.tabs.message.is_empty());
    assert_eq!(l.close.as_ref().map(|b| b.message.as_str()), Some(CLOSE_MESSAGE));
    assert_eq!(l.gold_icon.as_ref().map(|i| i.at), Some([42., 130.]));
    assert!(VendorLayout::from_tree(&parse(r#"{ "type": "BankPanel" }"#).unwrap(), &profile()).is_err());
}

#[test]
fn modes_choose_buttons_by_their_shared_places() {
    let l = layout();
    let kinds = |m| l.buttons(m).into_iter().map(|(b, a)| (b.message.clone(), a)).collect::<Vec<_>>();
    assert!(kinds(VendorMode::Trade).is_empty());
    assert_eq!(kinds(VendorMode::Repair), vec![(REPAIR_MESSAGE.to_string(), VendorAction::Repair), (REPAIR_ALL_MESSAGE.to_string(), VendorAction::RepairAll)]);
    assert_eq!(kinds(VendorMode::Gamble), vec![(REFRESH_MESSAGE.to_string(), VendorAction::Refresh)]);
    for a in [VendorAction::Close, VendorAction::Repair, VendorAction::RepairAll, VendorAction::Refresh] {
        assert!(a.message().is_some(), "{a:?}");
    }
    assert_eq!(VendorAction::Buy { item_id: 1, tab: 0 }.message(), None);
}

#[test]
fn tabs_follow_the_published_pages_and_stay_local() {
    assert_eq!(default_available(&STORE), [true, true, false, true]);
    assert_eq!(default_available(&[]), [false; 4]);
    assert_eq!((tab_of_page(3), tab_of_page(4)), (Some(3), None));
    let mut p = VendorPanel::default();
    assert!(!p.select_tab(0, [true; 4]), "closed");
    p.set_open(true);
    assert_eq!(p.settle_tab([false, true, false, true]), Some(MISC_TAB), "opens on Misc when the vendor has it");
    p.set_open(false);
    p.set_open(true);
    assert_eq!(p.settle_tab([false, true, true, false]), Some(1), "no Misc: first available");
    assert!(!p.select_tab(2, [false, true, false, true]), "unavailable");
    assert!(p.select_tab(3, [false, true, false, true]));
    assert_eq!(p.settle_tab([false, true, false, true]), Some(3), "kept");
    assert_eq!(p.settle_tab([true, false, false, false]), Some(0), "its page emptied");
    assert!(p.select_tab(1, [true, true, false, true]));
    assert_eq!(p.settle_tab([true, false, false, true]), Some(0), "an emptied page falls back to the first, not Misc");
    assert_eq!(p.settle_tab([false; 4]), None);
    p.set_open(false);
    p.set_open(true);
    assert_eq!(p.tab(), None, "reopening starts again");
    assert_eq!(p.settle_tab([true, true, false, true]), Some(MISC_TAB));
}

#[test]
fn right_click_buys_and_ctrl_click_sells_without_changing_anything() {
    let mut p = VendorPanel::default();
    p.set_open(true);
    assert_eq!(p.settle_tab(default_available(&STORE)), Some(MISC_TAB), "opens on Misc");
    p.select_tab(0, default_available(&STORE));
    assert_eq!(p.buy_at(&STORE, (1, 1)), Some(VendorAction::Buy { item_id: 10, tab: 0 }), "inside the 2 x 2 footprint");
    assert_eq!(p.buy_at(&STORE, (2, 2)), None, "the sword is on another tab");
    p.select_tab(1, default_available(&STORE));
    assert_eq!(p.buy_at(&STORE, (2, 3)), Some(VendorAction::Buy { item_id: 20, tab: 1 }));
    assert_eq!(item_at(&STORE, 3, (4, 2)).map(|s| s.item.id), Some(30));

    let bag = [item(7, 3, 1, [1, 2])];
    let inv = Inventory { size: [10, 4], equipment: &[] as &[EquipmentSlot<'_>], items: &bag };
    let ctrl = VendorInput { secondary_pressed: false, ctrl: true };
    assert!(p.takes_inventory_clicks(ctrl) && !p.takes_inventory_clicks(VendorInput::default()));
    assert_eq!(p.sell_at(&inv, (3, 2), ctrl), Some(VendorAction::Sell { item_id: 7, from: Location::Bag { column: 3, row: 1 } }));
    assert_eq!(p.sell_at(&inv, (3, 2), VendorInput::default()), None, "no Ctrl: the inventory panel's own click");
    assert_eq!(p.sell_at(&inv, (0, 0), ctrl), None, "empty cell");

    // a sent, unanswered request: no second request for that item, other items still answer
    p.set_pending(Some(7));
    assert_eq!((p.pending(), p.sell_at(&inv, (3, 2), ctrl)), (Some(7), None));
    assert_eq!(p.buy_at(&STORE, (2, 3)), Some(VendorAction::Buy { item_id: 20, tab: 1 }));
    p.set_pending(Some(20));
    assert_eq!(p.buy_at(&STORE, (2, 3)), None);
    p.set_pending(None);
    assert!(p.sell_at(&inv, (3, 2), ctrl).is_some() && p.buy_at(&STORE, (2, 3)).is_some());
    p.set_pending(Some(20));
    p.set_open(true);
    assert_eq!(p.pending(), None, "reopening clears it");
    p.select_tab(1, default_available(&STORE));

    // a modal over the panel takes the input
    p.block_input(true);
    assert_eq!((p.buy_at(&STORE, (2, 3)), p.sell_at(&inv, (3, 2), ctrl), p.dismiss()), (None, None, None));
    p.block_input(false);
    assert_eq!(p.dismiss(), Some(VendorAction::Close));
    assert!(!p.is_open() && p.dismiss().is_none());
    assert_eq!(p.buy_at(&STORE, (1, 1)), None, "closed");
}

#[test]
fn tooltip_lines_use_only_product_prices() {
    let store = VendorHover::Store { item_id: 1, tab: 0 };
    let inv = VendorHover::Inventory { item_id: 2 };
    assert_eq!(tooltip_appenders(store, Some(35)), vec![Appender { key: COST_LINE, number: Some(35) }, Appender { key: BUY_APPENDER, number: None }]);
    assert_eq!(tooltip_appenders(store, None), vec![Appender { key: BUY_APPENDER, number: None }], "no guessed price");
    assert_eq!(tooltip_appenders(inv, Some(1)), vec![Appender { key: SELL_VALUE_LINE, number: Some(1) }, Appender { key: SELL_APPENDER, number: None }]);
    assert_eq!(fill_number("Cost: %d", Some(120)), "Cost: 120");
    assert_eq!(fill_number("Repair all equipment: %d", None), "Repair all equipment: %d");
    assert_eq!(store_page_codes("Store Page\tCode\nArmor Page\tarmo\nWeapons Page\tweap\n\n"), vec!["armo", "weap"]);
    assert!(store_page_codes("").is_empty());
}

// ---- installed data ----

#[test]
fn installed_layout_strings_and_store_pages() {
    let reader = GameReader::new().unwrap_or_else(|e| panic!("the installed game files: {e}"));
    let pages = reader.read(STORE_PAGE_TABLE).map(|b| store_page_codes(&String::from_utf8_lossy(&b)));
    let assets = Assets::load(Box::new(reader)).unwrap_or_else(|e| panic!("installed UI assets: {e}"));
    assert_eq!(pages.unwrap(), vec!["armo", "weap", "mag", "misc"]);
    let l = VendorLayout::load(&assets).unwrap();
    assert_eq!((l.anchor, l.rect.x, l.rect.y, l.rect.w, l.priority), ([0., 0.397], 236., -651., 1162., Some(5)));
    assert_eq!(l.tabs.labels, ["@strBSArmor", "@strBSWeapons", "@strBSWeapons", "@strBSMisc"]);
    assert_eq!((l.tabs.at, l.tabs.tab_size, l.tabs.sheet.as_str()), ([82., 162.], [249., 75.], "PANEL\\stash\\Stash_Tabs"));
    assert_eq!((l.grid.origin, l.grid.cells, l.grid.cell), ([91., 233.], [10, 10], [98., 98.]));
    assert_eq!(l.grid.cells, SERVER_GRID);
    assert_eq!(l.background(VendorMode::Repair).map(|i| i.sheet()), Some("PANEL\\Vendors\\VendorForge_BG"));
    assert_eq!(l.background(VendorMode::Trade).map(|i| i.sheet()), Some("PANEL\\Vendors\\VendorShop_BG"));
    assert_eq!(l.repair_all.as_ref().map(|b| b.at), l.refresh.as_ref().map(|b| b.at), "shared place");
    assert_eq!(l.refresh.as_ref().and_then(|b| b.sound.as_deref()), Some("cursor_gamble_refresh_hd"));
    assert_eq!(l.close.as_ref().map(|b| b.message.as_str()), Some(CLOSE_MESSAGE));
    assert_eq!(l.gold_amount.as_ref().map(|t| (t.rect.x, t.rect.w)), Some((487., 249.)));
    assert_eq!(assets.text(BUY_APPENDER), "Right Click to Buy");
    assert_eq!(assets.text(SELL_APPENDER), "Ctrl + Left Click to Sell");
    assert_eq!(Appender { key: COST_LINE, number: Some(7) }.text(&assets), "Cost: 7");
    assert_eq!(fill_number(&assets.text("@strThisShouldBeIn104"), Some(90)), "Repair all equipment: 90");
    assert_eq!((assets.text("@strBSArmor"), assets.text("@strBSWeapons"), assets.text("@strBSMisc")), ("Armor".into(), "Weapons".into(), "Misc".into()));
}

#[test]
fn socket_pictures_sit_on_the_selected_tabs_store_items() {
    // The fixture grid (9, 23; 6 x 5 cells of 10) with the installed socket picture name added.
    let with_socket = FIXTURE.replace(r#""cellSize": "$Cell" }"#, r#""cellSize": "$Cell", "gemSocketFilename": "PANEL\\gemsocket" }"#);
    let l = VendorLayout::from_tree(&parse(&with_socket).unwrap(), &profile()).unwrap();
    let sheet = "PANEL\\gemsocket";
    let mut p = VendorPanel::default();
    assert_eq!(p.socket_area(&l, &STORE, SERVER_GRID, 10), None, "closed");
    p.set_open(true);
    assert_eq!(p.settle_tab(default_available(&STORE)), Some(MISC_TAB), "opens on Misc");
    p.select_tab(0, default_available(&STORE));
    assert_eq!(
        p.socket_area(&l, &STORE, SERVER_GRID, 10),
        Some(inventory::SocketArea { sheet, area: LRect { x: 9., y: 23., w: 20., h: 20. }, size: [2, 2] })
    );
    assert_eq!(p.socket_area(&l, &STORE, SERVER_GRID, 20), None, "the sword is on another tab");
    assert_eq!(p.socket_area(&layout(), &STORE, SERVER_GRID, 10), None, "a grid without gemSocketFilename");
    p.select_tab(1, default_available(&STORE));
    assert_eq!(
        p.socket_area(&l, &STORE, SERVER_GRID, 20),
        Some(inventory::SocketArea { sheet, area: LRect { x: 29., y: 33., w: 10., h: 30. }, size: [1, 3] })
    );
    assert_eq!(p.socket_area(&l, &STORE, [3, 3], 20), None, "outside the usable grid");
}

#[test]
fn gamble_refresh_pending_state_resets_on_reopen_or_close() {
    let mut p = VendorPanel::default();
    assert!(!p.refresh_pending());
    p.set_open(true);
    p.set_refresh_pending(true);
    assert!(p.refresh_pending());
    p.set_refresh_pending(false);
    assert!(!p.refresh_pending());
    p.set_refresh_pending(true);
    p.set_open(true);
    assert!(!p.refresh_pending(), "reopening clears refresh pending");
    p.set_refresh_pending(true);
    p.dismiss();
    assert!(!p.refresh_pending(), "dismissing clears refresh pending");
}

#[test]
fn classic_vendor_renders_grid_bg_tabs_dc6_icons_and_refresh_all_button() {
    use crate::assets::{Assets, Sheet, UiMode};
    use crate::draw::{Rect, Tex};
    use crate::inventory_layout::{GridImageLayout, PanelBackground};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let mut assets = Assets::synthetic(Profile::default(), vec![crate::search_list::test_support::box_font()], Default::default());
    assets.profile_sd = Profile::from_value(parse(r#"{
        "LeftPanelAnchor": { "x": 0.5, "y": 0.5 },
        "ItemCellSize": { "x": 29, "y": 29 }
    }"#).unwrap());
    let classic_json = r#"{
        "type": "VendorPanel",
        "name": "VendorPanelLayout",
        "fields": {
            "priority": 5,
            "rect": { "x": -320, "y": -240, "width": 320, "height": 432 },
            "anchor": "$LeftPanelAnchor"
        },
        "children": [
            { "type": "ClickCatcherWidget", "name": "click_catcher", "fields": { "rect": { "width": 320, "height": 432 } } },
            { "type": "GridImageWidget", "name": "background", "fields": { "filename": "PANEL\\buysell", "frames": 4, "rows": 2 } },
            { "type": "TabBarWidget", "name": "tabs", "fields": {
                "tabCount": 4, "filename": "PANEL\\buyselltabs",
                "inactiveFrames": [4, 5, 6, 7], "activeFrames": [0, 1, 2, 3],
                "textStrings": ["Armor", "Weapons", "Weapons", "Misc"],
                "tabSize": { "x": 79, "y": 24 }, "tabPadding": { "x": 1, "y": 0 }
            } },
            { "type": "ButtonWidget", "name": "button_buy", "fields": { "rect": { "x": 116, "y": 385 }, "filename": "PANEL\\buysellbtn", "normalFrame": 2, "pressedFrame": 3, "tooltipString": "Buy", "onClickMessage": "VendorPanelMessage:Buy" } },
            { "type": "ButtonWidget", "name": "button_sell", "fields": { "rect": { "x": 168, "y": 385 }, "filename": "PANEL\\buysellbtn", "sound": "pass", "normalFrame": 4, "pressedFrame": 5, "tooltipString": "Sell", "onClickMessage": "VendorPanelMessage:Sell" } },
            { "type": "ButtonWidget", "name": "button_repair", "fields": { "rect": { "x": 220, "y": 385 }, "filename": "PANEL\\buysellbtn", "normalFrame": 6, "pressedFrame": 7, "tooltipString": "Repair", "onClickMessage": "VendorPanelMessage:Repair" } },
            { "type": "ImageWidget", "name": "button_blank", "fields": { "rect": { "x": 220, "y": 385 }, "filename": "PANEL\\buysellbtn", "frame": 0 } },
            { "type": "ButtonWidget", "name": "custom_reroll_btn", "fields": { "rect": { "x": 218, "y": 383, "width": 36, "height": 36 }, "filename": "PANEL\\custom_refresh", "sound": "pass", "normalFrame": 0, "pressedFrame": 1, "tooltipString": "Refresh", "onClickMessage": "VendorPanelMessage:RefreshAll" } },
            { "type": "ButtonWidget", "name": "button_repair_all", "fields": { "rect": { "x": 272, "y": 385 }, "filename": "PANEL\\buysellbtn", "normalFrame": 18, "pressedFrame": 19, "tooltipString": "Repair all equipment: %d", "onClickMessage": "VendorPanelMessage:RepairAll" } },
            { "type": "ButtonWidget", "name": "button_close", "fields": { "rect": { "x": 272, "y": 385 }, "filename": "PANEL\\buysellbtn", "normalFrame": 10, "pressedFrame": 11, "tooltipString": "Close", "onClickMessage": "VendorPanelMessage:Close" } },
            { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 16, "y": 63 }, "cellCount": { "x": 10, "y": 10 }, "cellSize": "$ItemCellSize", "gemSocketFilename": "PANEL\\gemsocket" } },
            { "type": "TextBoxWidget", "name": "gold_label", "fields": { "rect": { "x": 21, "y": 358 }, "text": "Stash" } },
            { "type": "TextBoxWidget", "name": "gold_amount", "fields": { "rect": { "x": 78, "y": 358, "width": 120, "height": 14 } } },
            { "type": "Widget", "name": "vendor_refresh_slot", "fields": { "rect": { "x": 62, "y": 383, "width": 36, "height": 36 } } }
        ]
    }"#;
    assets.insert_layout(CLASSIC_LAYOUT_FILE, parse(classic_json).unwrap());

    let viewport = Rect::new(240., 0., 1440., 1080.);
    let mode = UiMode::classic(viewport, UiMode::CLASSIC_REF_SIZE);
    let scale = mode.scale();

    let mut bg = Sheet::solid("buysell", 256, 256, 4, [180, 170, 150, 255]);
    bg.frame_rects = vec![[0, 0, 256, 256], [256, 0, 64, 256], [0, 256, 256, 176], [256, 256, 64, 176]];
    assets.insert_sheet_for(mode, "PANEL\\buysell", bg);
    assets.insert_sheet_for(mode, "PANEL\\buyselltabs", Sheet::solid("buyselltabs", 79, 24, 8, [160, 150, 130, 255]));
    assets.insert_sheet_for(mode, "PANEL\\buysellbtn", Sheet::solid("buysellbtn", 32, 32, 20, [190, 140, 110, 255]));
    assets.insert_sheet_for(mode, "PANEL\\custom_refresh", Sheet::solid("custom_refresh", 36, 36, 2, [220, 210, 90, 255]));
    assets.insert_sheet_for(mode, "data/global/items/invhax", Sheet::solid("invhax", 28, 84, 1, [110, 190, 240, 255]));

    let layout = VendorLayout::load_for(&assets, mode).unwrap();
    assert_eq!(
        layout.background(VendorMode::Trade),
        Some(&PanelBackground::Grid(GridImageLayout {
            at: [0., 0.],
            sheet: "PANEL\\buysell".into(),
            start_frame: 0,
            frames: 4,
            rows: 2,
        }))
    );
    assert_eq!((layout.tabs.tab_size, layout.tabs.padding, layout.tabs.active_frames.as_slice()), ([79., 24.], [1., 0.], [0, 1, 2, 3].as_slice()));
    assert_eq!((layout.grid.origin, layout.grid.cells, layout.grid.cell), ([16., 63.], [10, 10], [29., 29.]));
    let refresh = layout.refresh.as_ref().expect("generic RefreshAll button parsed");
    assert_eq!((refresh.at, refresh.sheet.as_str(), refresh.message.as_str()), ([218., 383.], "PANEL\\custom_refresh", REFRESH_MESSAGE));
    assert_eq!(layout.close.as_ref().map(|b| b.frames().normal), Some(10));
    assert_eq!(layout.footer_refresh_button(VendorMode::Gamble).map(|b| b.at), Some([218., 383.]));
    assert_eq!(layout.footer_refresh_button(VendorMode::Trade).map(|b| b.at), Some([62., 383.]));

    let store = [StoreItem { tab: 3, item: Item { id: 51, label: "Axe", size: [1, 3], location: Location::Bag { column: 0, row: 0 }, icon: Some("data/global/items/invhax.dc6") } }];
    let mut panel = VendorPanel::default();
    panel.set_open(true);
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let transform = layout.transform_in_mode(mode, [1920., 1080.]);

    let gamble_refresh_pt = transform.point([218. + 18., 383. + 18.]);
    let trade_refresh_pt = transform.point([62. + 18., 383. + 18.]);
    let close_pt = transform.point([272. + 16., 385. + 16.]);
    let same_sheet = |q: &crate::draw::Quad, sheet: &crate::assets::SheetRef| {
        matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, sheet))
    };

    // Hover Gamble refresh button: 2-frame DC6 must stay on normal frame 0 and draw 4-tile background + classic icon.
    let gamble_frame = VendorFrame { mode: VendorMode::Gamble, title: None, store: &store, grid: SERVER_GRID, gold_bank: Some(12345), available: None, repair_all_cost: None, inventory: None };
    let hover = Input { cursor: gamble_refresh_pt, ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &hover, &mut state, 1920, 1080).with_mode(mode);
    let bounds = VendorPanel::bounds(&ui, &layout);
    assert!((bounds.x - (viewport.x + 80. * scale)).abs() < 1e-2 && (bounds.w - 320. * scale).abs() < 1e-2);
    assert_eq!(panel.draw(&mut ui, &layout, &gamble_frame, VendorInput::default()), None);
    let quads = ui.finish().0.quads;

    let bg_sheet = assets.sheet_for(mode, "PANEL\\buysell").unwrap();
    assert_eq!(quads.iter().filter(|q| same_sheet(q, &bg_sheet)).count(), 4);
    let refresh_sheet = assets.sheet_for(mode, "PANEL\\custom_refresh").unwrap();
    let refresh_quad = quads.iter().find(|q| same_sheet(q, &refresh_sheet)).expect("refresh button drawn");
    assert!(refresh_quad.src[0].abs() < 1e-4, "2-frame classic refresh hover keeps normal frame 0");
    let icon_sheet = assets.item_icon_for(mode, "data/global/items/invhax.dc6").unwrap();
    assert!(quads.iter().any(|q| same_sheet(q, &icon_sheet)), "classic store DC6 item drawn");

    // In Gamble mode, button_sell is disabled: pressing keeps normal frame 4 and release plays no sound.
    let trade_frame = VendorFrame { mode: VendorMode::Trade, ..gamble_frame };
    let sell_origin = transform.point([168., 385.]);
    let sell_pt = transform.point([168. + 16., 385. + 16.]);
    let btn_sheet = assets.sheet_for(mode, "PANEL\\buysellbtn").unwrap();
    let sell_uv = |quads: &[crate::draw::Quad]| {
        quads
            .iter()
            .find(|q| same_sheet(q, &btn_sheet) && (q.dst[0] - sell_origin[0]).abs() < 0.5 && (q.dst[1] - sell_origin[1]).abs() < 0.5)
            .expect("button_sell quad")
            .src
    };
    let press_sell = Input { cursor: sell_pt, down: true, pressed: true, ..Default::default() };
    let release_sell = Input { cursor: sell_pt, released: true, ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &press_sell, &mut state, 1920, 1080).with_mode(mode);
    let _ = panel.draw(&mut ui, &layout, &gamble_frame, VendorInput::default());
    let (g_press_list, g_press_sounds, _) = ui.finish();
    assert_eq!(sell_uv(&g_press_list.quads), btn_sheet.frame_uv(4), "Gamble sell button stays on normal frame 4");
    assert!(g_press_sounds.is_empty());
    let mut ui = Ui::new(&assets, &mut fonts, &release_sell, &mut state, 1920, 1080).with_mode(mode);
    let _ = panel.draw(&mut ui, &layout, &gamble_frame, VendorInput::default());
    let (_, g_rel_sounds, _) = ui.finish();
    assert!(g_rel_sounds.is_empty(), "Gamble sell button plays no sound");

    // In Trade mode, button_sell depresses to frame 5 and plays its sound on release.
    let mut ui = Ui::new(&assets, &mut fonts, &press_sell, &mut state, 1920, 1080).with_mode(mode);
    let _ = panel.draw(&mut ui, &layout, &trade_frame, VendorInput::default());
    let (t_press_list, _, _) = ui.finish();
    assert_eq!(sell_uv(&t_press_list.quads), btn_sheet.frame_uv(5), "Trade sell button depresses to frame 5");
    let mut ui = Ui::new(&assets, &mut fonts, &release_sell, &mut state, 1920, 1080).with_mode(mode);
    let _ = panel.draw(&mut ui, &layout, &trade_frame, VendorInput::default());
    let (_, t_rel_sounds, _) = ui.finish();
    assert_eq!(t_rel_sounds, vec!["pass".to_string()]);

    // Clicking Refresh in Gamble emits VendorAction::Refresh; pending disables it.
    let mut click = |panel: &mut VendorPanel, frame: &VendorFrame<'_>, cursor: [f32; 2]| {
        let mut out = None;
        for input in [Input { cursor, down: true, pressed: true, ..Default::default() }, Input { cursor, released: true, ..Default::default() }] {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
            out = out.or(panel.draw(&mut ui, &layout, frame, VendorInput::default()));
        }
        out
    };
    assert_eq!(click(&mut panel, &gamble_frame, gamble_refresh_pt), Some(VendorAction::Refresh));
    panel.set_refresh_pending(true);
    assert_eq!(click(&mut panel, &gamble_frame, gamble_refresh_pt), None, "pending refresh disables clicks");
    panel.set_refresh_pending(false);

    // Trade mode with authored vendor_refresh_slot places the refresh button at (62, 383) and emits Refresh.
    assert_eq!(click(&mut panel, &trade_frame, trade_refresh_pt), Some(VendorAction::Refresh));

    // Repair mode at (272, 385) emits RepairAll instead of being covered by Close.
    let repair_frame = VendorFrame { mode: VendorMode::Repair, repair_all_cost: Some(500), ..gamble_frame };
    assert_eq!(click(&mut panel, &repair_frame, close_pt), Some(VendorAction::RepairAll));

    // Trade mode at (272, 385) closes cleanly.
    assert_eq!(click(&mut panel, &trade_frame, close_pt), Some(VendorAction::Close));
    assert!(!panel.is_open());
}

#[test]
fn classic_vendor_three_modes_button_rects_and_actions_match_authored_layout() {
    use crate::assets::{Assets, Sheet, UiMode};
    use crate::draw::{Rect, Tex};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let mut assets = Assets::synthetic(Profile::default(), vec![crate::search_list::test_support::box_font()], Default::default());
    assets.profile_sd = Profile::from_value(parse(r#"{
        "LeftPanelAnchor": { "x": 0.5, "y": 0.5 },
        "ItemCellSize": { "x": 29, "y": 29 }
    }"#).unwrap());
    let classic_json = r#"{
        "type": "VendorPanel",
        "name": "VendorPanelLayout",
        "fields": {
            "priority": 5,
            "rect": { "x": -320, "y": -240, "width": 320, "height": 432 },
            "anchor": "$LeftPanelAnchor"
        },
        "children": [
            { "type": "ClickCatcherWidget", "name": "click_catcher", "fields": { "rect": { "width": 320, "height": 432 } } },
            { "type": "GridImageWidget", "name": "background", "fields": { "filename": "PANEL\\buysell", "frames": 4, "rows": 2 } },
            { "type": "TabBarWidget", "name": "tabs", "fields": {
                "tabCount": 4, "filename": "PANEL\\buyselltabs",
                "inactiveFrames": [4, 5, 6, 7], "activeFrames": [0, 1, 2, 3],
                "textStrings": ["Armor", "Weapons", "Weapons", "Misc"],
                "tabSize": { "x": 79, "y": 24 }, "tabPadding": { "x": 1, "y": 0 }
            } },
            { "type": "ButtonWidget", "name": "button_buy", "fields": { "rect": { "x": 116, "y": 385 }, "filename": "PANEL\\buysellbtn", "normalFrame": 2, "pressedFrame": 3, "tooltipString": "Buy", "onClickMessage": "VendorPanelMessage:Buy" } },
            { "type": "ButtonWidget", "name": "button_sell", "fields": { "rect": { "x": 168, "y": 385 }, "filename": "PANEL\\buysellbtn", "normalFrame": 4, "pressedFrame": 5, "tooltipString": "Sell", "onClickMessage": "VendorPanelMessage:Sell" } },
            { "type": "ButtonWidget", "name": "button_repair", "fields": { "rect": { "x": 220, "y": 385 }, "filename": "PANEL\\buysellbtn", "normalFrame": 6, "pressedFrame": 7, "tooltipString": "Repair", "onClickMessage": "VendorPanelMessage:Repair" } },
            { "type": "ImageWidget", "name": "button_blank", "fields": { "rect": { "x": 220, "y": 385 }, "filename": "PANEL\\buysellbtn", "frame": 0 } },
            { "type": "ButtonWidget", "name": "button_refresh", "fields": { "rect": { "x": 218, "y": 383, "width": 36, "height": 36 }, "filename": "PANEL\\custom_refresh_btn", "sound": "pass", "normalFrame": 0, "pressedFrame": 1, "tooltipString": "Refresh", "onClickMessage": "VendorPanelMessage:RefreshAll" } },
            { "type": "ButtonWidget", "name": "button_repair_all", "fields": { "rect": { "x": 272, "y": 385 }, "filename": "PANEL\\buysellbtn", "normalFrame": 18, "pressedFrame": 19, "tooltipString": "Repair all equipment: %d", "onClickMessage": "VendorPanelMessage:RepairAll" } },
            { "type": "ButtonWidget", "name": "button_close", "fields": { "rect": { "x": 272, "y": 385 }, "filename": "PANEL\\buysellbtn", "normalFrame": 10, "pressedFrame": 11, "tooltipString": "Close", "onClickMessage": "VendorPanelMessage:Close" } },
            { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 16, "y": 63 }, "cellCount": { "x": 10, "y": 10 }, "cellSize": "$ItemCellSize" } },
            { "type": "Widget", "name": "vendor_refresh_slot", "fields": { "rect": { "x": 62, "y": 383, "width": 36, "height": 36 } } }
        ]
    }"#;
    assets.insert_layout(CLASSIC_LAYOUT_FILE, parse(classic_json).unwrap());

    let viewport = Rect::new(240., 0., 1440., 1080.);
    let mode = UiMode::classic(viewport, UiMode::CLASSIC_REF_SIZE);
    let scale = mode.scale();
    let mut bg = Sheet::solid("buysell", 256, 256, 4, [180, 170, 150, 255]);
    bg.frame_rects = vec![[0, 0, 256, 256], [256, 0, 64, 256], [0, 256, 256, 176], [256, 256, 64, 176]];
    assets.insert_sheet_for(mode, "PANEL\\buysell", bg);
    assets.insert_sheet_for(mode, "PANEL\\buyselltabs", Sheet::solid("buyselltabs", 79, 24, 8, [160, 150, 130, 255]));
    assets.insert_sheet_for(mode, "PANEL\\buysellbtn", Sheet::solid("buysellbtn", 32, 32, 20, [190, 140, 110, 255]));
    assets.insert_sheet_for(mode, "PANEL\\custom_refresh_btn", Sheet::solid("custom_refresh_btn", 36, 36, 2, [220, 210, 90, 255]));

    let layout = VendorLayout::load_for(&assets, mode).unwrap();
    let transform = layout.transform_in_mode(mode, [1920., 1080.]);
    let btn_sheet = assets.sheet_for(mode, "PANEL\\buysellbtn").unwrap();
    let refresh_sheet = assets.sheet_for(mode, "PANEL\\custom_refresh_btn").unwrap();
    let has_quad = |quads: &[crate::draw::Quad], sheet: &crate::assets::SheetRef, frame: u32, at: [f32; 2], sz: f32| {
        let p = transform.point(at);
        let uv = sheet.frame_uv(frame);
        quads.iter().any(|q| {
            matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, sheet))
                && q.src == uv
                && (q.dst[0] - p[0]).abs() < 0.5
                && (q.dst[1] - p[1]).abs() < 0.5
                && (q.dst[2] - sz * scale).abs() < 0.5
                && (q.dst[3] - sz * scale).abs() < 0.5
        })
    };

    assert_eq!(layout.footer_refresh_button(VendorMode::Repair).map(|b| b.at), Some([62., 383.]));
    assert_eq!(layout.footer_refresh_button(VendorMode::Trade).map(|b| b.at), Some([62., 383.]));
    assert_eq!(layout.footer_refresh_button(VendorMode::Gamble).map(|b| b.at), Some([218., 383.]));

    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let store = [];
    let draw_mode = |vendor_mode: VendorMode, fonts: &mut Fonts, state: &mut UiState| {
        let mut panel = VendorPanel::default();
        panel.set_open(true);
        let frame = VendorFrame { mode: vendor_mode, title: None, store: &store, grid: SERVER_GRID, gold_bank: Some(100), available: None, repair_all_cost: Some(250), inventory: None };
        let idle = Input::default();
        let mut ui = Ui::new(&assets, fonts, &idle, state, 1920, 1080).with_mode(mode);
        let _ = panel.draw(&mut ui, &layout, &frame, VendorInput::default());
        ui.finish().0.quads
    };

    let repair_quads = draw_mode(VendorMode::Repair, &mut fonts, &mut state);
    assert!(has_quad(&repair_quads, &refresh_sheet, 0, [62., 383.], 36.));
    assert!(has_quad(&repair_quads, &btn_sheet, 2, [116., 385.], 32.));
    assert!(has_quad(&repair_quads, &btn_sheet, 4, [168., 385.], 32.));
    assert!(has_quad(&repair_quads, &btn_sheet, 6, [220., 385.], 32.));
    assert!(has_quad(&repair_quads, &btn_sheet, 18, [272., 385.], 32.));
    assert!(!has_quad(&repair_quads, &btn_sheet, 10, [272., 385.], 32.));
    assert!(!has_quad(&repair_quads, &refresh_sheet, 0, [218., 383.], 36.));

    let trade_quads = draw_mode(VendorMode::Trade, &mut fonts, &mut state);
    assert!(has_quad(&trade_quads, &refresh_sheet, 0, [62., 383.], 36.));
    assert!(has_quad(&trade_quads, &btn_sheet, 0, [220., 385.], 32.));
    assert!(has_quad(&trade_quads, &btn_sheet, 10, [272., 385.], 32.));
    assert!(!has_quad(&trade_quads, &btn_sheet, 18, [272., 385.], 32.));

    let gamble_quads = draw_mode(VendorMode::Gamble, &mut fonts, &mut state);
    assert!(has_quad(&gamble_quads, &refresh_sheet, 0, [218., 383.], 36.));
    assert!(has_quad(&gamble_quads, &btn_sheet, 10, [272., 385.], 32.));
    assert!(!has_quad(&gamble_quads, &refresh_sheet, 0, [62., 383.], 36.));

    for quads in [&repair_quads, &trade_quads, &gamble_quads] {
        for q in quads {
            assert!(q.dst[0] >= viewport.x - 0.5 && q.dst[0] + q.dst[2] <= viewport.right() + 0.5);
            assert!(q.dst[1] >= viewport.y - 0.5 && q.dst[1] + q.dst[3] <= viewport.bottom() + 0.5);
        }
    }

    let mut click = |vendor_mode: VendorMode, at: [f32; 2]| {
        let mut panel = VendorPanel::default();
        panel.set_open(true);
        let frame = VendorFrame { mode: vendor_mode, title: None, store: &store, grid: SERVER_GRID, gold_bank: Some(100), available: None, repair_all_cost: Some(250), inventory: None };
        let cursor = transform.point(at);
        let mut out = None;
        for input in [Input { cursor, down: true, pressed: true, ..Default::default() }, Input { cursor, released: true, ..Default::default() }] {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
            out = out.or(panel.draw(&mut ui, &layout, &frame, VendorInput::default()));
        }
        (out, panel.is_open())
    };
    assert_eq!(click(VendorMode::Repair, [62. + 18., 383. + 18.]), (Some(VendorAction::Refresh), true));
    assert_eq!(click(VendorMode::Repair, [220. + 16., 385. + 16.]), (Some(VendorAction::Repair), true));
    assert_eq!(click(VendorMode::Repair, [272. + 16., 385. + 16.]), (Some(VendorAction::RepairAll), true));
    assert_eq!(click(VendorMode::Trade, [62. + 18., 383. + 18.]), (Some(VendorAction::Refresh), true));
    assert_eq!(click(VendorMode::Trade, [272. + 16., 385. + 16.]), (Some(VendorAction::Close), false));
    assert_eq!(click(VendorMode::Gamble, [218. + 18., 383. + 18.]), (Some(VendorAction::Refresh), true));
    assert_eq!(click(VendorMode::Gamble, [272. + 16., 385. + 16.]), (Some(VendorAction::Close), false));
}

#[test]
fn installed_classic_vendor_layout_loads_grid_bg_tabs_buttons_and_dc6_sheets() {
    use crate::assets::UiMode;
    use crate::draw::Rect;
    use crate::inventory_layout::{GridImageLayout, PanelBackground};

    let reader = GameReader::new().unwrap_or_else(|e| panic!("the installed game files: {e}"));
    let assets = Assets::load(Box::new(reader)).unwrap_or_else(|e| panic!("installed UI assets: {e}"));
    let mode = UiMode::classic(Rect::new(0., 0., 800., 600.), UiMode::CLASSIC_REF_SIZE);
    let l = VendorLayout::load_for(&assets, mode).unwrap();
    assert_eq!((l.anchor, l.rect), ([0.5, 0.5], LRect { x: -320., y: -240., w: 320., h: 432. }));
    assert_eq!(
        l.background(VendorMode::Trade),
        Some(&PanelBackground::Grid(GridImageLayout {
            at: [0., 0.],
            sheet: "PANEL\\buysell".into(),
            start_frame: 0,
            frames: 4,
            rows: 2,
        }))
    );
    assert_eq!((l.tabs.sheet.as_str(), l.tabs.tab_size, l.tabs.padding), ("PANEL\\buyselltabs", [79., 24.], [1., 0.]));
    assert_eq!((l.grid.origin, l.grid.cells, l.grid.cell), ([16., 63.], [10, 10], [29., 29.]));
    assert_eq!(l.close.as_ref().map(|b| (b.at, b.frames().normal, b.frames().pressed)), Some(([272., 385.], 10, 11)));
    assert_eq!(l.refresh.as_ref().map(|b| b.message.as_str()), Some(REFRESH_MESSAGE));
    assert!(l.buy.is_some() && l.sell.is_some() && l.repair.is_some() && l.repair_all.is_some());
    for s in [
        l.background(VendorMode::Trade).unwrap().sheet(),
        l.tabs.sheet.as_str(),
        l.close.as_ref().unwrap().sheet.as_str(),
        l.refresh.as_ref().unwrap().sheet.as_str(),
    ] {
        assert!(assets.sheet_for(mode, s).is_some(), "installed classic DC6 {s}");
    }
}

#[test]
#[ignore = "requires installed D2R game files"]
fn installed_grid_release_belongs_to_the_pressed_gesture() {
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
    let mut fonts = Fonts::new(&assets).unwrap();
    let layout = VendorLayout::load(&assets).unwrap();
    let grid = ScreenGrid::new(&layout.grid, layout.transform([3840., 2160.]), SERVER_GRID);
    let cell = grid.area(0, 0, [1, 1]);
    let inside = [cell.x + cell.w / 2., cell.y + cell.h / 2.];
    let outside = [3800., 2000.];
    let frame = VendorFrame {
        mode: VendorMode::Trade, title: None, store: &STORE[..1], grid: SERVER_GRID,
        gold_bank: None, available: None, repair_all_cost: None, inventory: None,
    };
    let mut panel = VendorPanel::default();
    panel.set_open(true);
    let mut state = UiState::default();
    let capture = Some(id(&["vendor", "grid"]));
    let ask = Some(VendorAction::BuyAsk { item_id: 10, tab: 0 });
    let buy = Some(VendorAction::Buy { item_id: 10, tab: 0 });
    let press = Input { cursor: inside, pressed: true, down: true, ..Input::default() };
    let overlap = Input { released: true, ..press.clone() };
    let release = Input { cursor: inside, released: true, ..Input::default() };
    let idle = Input { cursor: inside, ..Input::default() };
    let held_outside = Input { cursor: outside, down: true, ..Input::default() };
    let mut draw = |input: &Input, stale, right, blocked| {
        let mut ui = Ui::new(&assets, &mut fonts, input, &mut state, 3840, 2160);
        panel.block_input(blocked);
        let buttons = VendorInput { secondary_pressed: right, ctrl: false };
        let action = if stale {
            panel.draw_with_grid_release_guard(&mut ui, &layout, &frame, buttons, true)
        } else {
            panel.draw(&mut ui, &layout, &frame, buttons)
        };
        assert_eq!(ui.input.released, input.released);
        (action, ui.st.active)
    };
    for end in [outside, inside] {
        assert_eq!(draw(&press, false, false, false), (None, capture));
        assert_eq!(draw(&overlap, true, false, false), (None, capture));
        assert_eq!(draw(&held_outside, false, false, false), (None, capture));
        assert_eq!(draw(&Input { cursor: end, ..release.clone() }, false, false, false), (if end == inside { ask } else { None }, None));
        assert_eq!(draw(&idle, false, false, false), (None, None));
    }
    assert_eq!(draw(&press, false, false, false), (None, capture));
    assert_eq!(draw(&Input { cursor: outside, ..overlap.clone() }, true, false, false), (None, None));
    assert_eq!(draw(&release, false, false, false), (None, None));
    assert_eq!(draw(&overlap, true, false, true), (None, None));
    // Focus can leave and return without an idle draw. The old release is
    // discarded and this outside press must not inherit the grid capture.
    assert_eq!(draw(&overlap, true, false, false), (None, capture));
    assert_eq!(draw(&Input { cursor: outside, ..press.clone() }, false, false, false), (None, None));
    assert_eq!(draw(&release, false, false, false), (None, None));
    assert_eq!(draw(&press, false, false, false), (None, capture));
    assert_eq!(draw(&release, false, false, false), (ask, None));

    // Same button flags, but an older queued tap really did finish.
    assert_eq!(draw(&overlap, false, false, false), (ask, None));
    assert_eq!(draw(&Input { down: false, ..overlap.clone() }, false, false, false), (ask, None));
    assert_eq!(draw(&press, false, false, false), (None, capture));
    assert_eq!(draw(&release, false, true, false), (buy, None));
    assert_eq!(draw(&idle, false, true, false), (buy, None));

    // An unrelated widget still sees the raw release and keeps its capture
    // until it processes the frame itself.
    let other = id(&["other"]);
    state.active = Some(other);
    let miss = Input { cursor: outside, ..overlap };
    let mut ui = Ui::new(&assets, &mut fonts, &miss, &mut state, 3840, 2160);
    assert_eq!(panel.draw_with_grid_release_guard(&mut ui, &layout, &frame, VendorInput::default(), true), None);
    assert_eq!(ui.st.active, Some(other));
    assert!(ui.interact(other, crate::draw::Rect::new(3790., 1990., 20., 20.), true).clicked);
    assert_eq!(ui.st.active, None);
}

#[test]
#[ignore = "requires installed D2R UI assets"]
fn installed_ctrl_sale_waits_for_its_own_release() {
    use crate::inventory::Variant;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
    let mut fonts = Fonts::new(&assets).unwrap();
    let layout = VendorLayout::load(&assets).unwrap();
    let bag = InventoryLayout::load(&assets, Variant::Expansion).unwrap();
    let grid = ScreenGrid::new(&bag.grid, bag.transform([3840., 2160.]), [10, 4]);
    let center = |col, row| {
        let r = grid.area(col, row, [1, 1]);
        [r.x + r.w * 0.5, r.y + r.h * 0.5]
    };
    let (a, b, tail, empty) = (center(3, 1), center(4, 1), center(4, 2), center(2, 1));
    let items = [item(7, 3, 1, [1, 1]), item(8, 4, 1, [1, 2])];
    let inv = Inventory { size: [10, 4], equipment: &[], items: &items };
    let sell = Some(VendorAction::Sell { item_id: 8, from: Location::Bag { column: 4, row: 1 } });
    for mode in [VendorMode::Trade, VendorMode::Repair] {
        let frame = VendorFrame {
            mode, title: None, store: &[], grid: SERVER_GRID,
            gold_bank: None, available: None, repair_all_cost: None, inventory: Some((&bag, &inv)),
        };
        let mut panel = VendorPanel::default();
        panel.set_open(true);
        let mut state = UiState::default();
        let mut draw = |cursor, pressed, released, down, stale| {
            let input = Input { cursor, pressed, released, down, ..Input::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 3840, 2160);
            let buttons = VendorInput { ctrl: true, secondary_pressed: false };
            let action = panel.draw_with_grid_release_guard(&mut ui, &layout, &frame, buttons, stale);
            assert_eq!(ui.input.released, released);
            action
        };

        // A completed queued tap owns its release even if another button press is held.
        assert_eq!(draw(b, true, true, true, false), sell);
        assert_eq!(draw(a, true, false, true, false), None);
        assert_eq!(draw(b, false, true, false, false), None);
        for (end, expected) in [(empty, None), (a, None), (tail, sell)] {
            assert_eq!(draw(a, true, false, true, false), None);
            // A went up and B went down between draws. B is still held.
            assert_eq!(draw(b, true, true, true, true), None);
            assert_eq!(draw(b, false, false, true, false), None);
            assert_eq!(draw(end, false, true, false, false), expected);
            assert_eq!(draw(end, false, false, false, false), None);
        }
    }
}
