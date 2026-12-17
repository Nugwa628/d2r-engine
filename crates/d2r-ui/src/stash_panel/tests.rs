use super::*;
use crate::inventory::EquipmentSlot;
use crate::inventory_layout::body_loc;
use crate::jsonc::{parse, Profile};

/// Tiny synthetic profile: only the names the synthetic layouts use (not installed values).
fn profile() -> Profile {
    Profile::from_value(parse(r#"{
        "PanelRect": { "x": 10, "y": -20, "width": 300, "height": 400 },
        "PanelAnchor": { "x": 0.0, "y": 0.5 },
        "Cell": { "x": 10, "y": 10 },
        "Small": 12,
        "On": { "r": 255, "g": 0, "b": 0, "a": 255 },
        "Off": { "r": 0, "g": 0, "b": 255, "a": 255 },
    }"#).unwrap())
}

/// Synthetic base file: a 4 x 2 art grid and the root widgets of the Classic file's shape.
const BASE: &str = r#"{
    "type": "BankPanel", "name": "Base", "fields": { "rect": "$PanelRect", "anchor": "$PanelAnchor" },
    "children": [
        { "type": "ImageWidget", "name": "background", "fields": { "filename": "BaseArt" } },
        { "type": "ImageWidget", "name": "LeftHinge", "fields": { "rect": { "x": -5, "y": 7 }, "filename": "Hinge" } },
        { "type": "TextBoxWidget", "name": "gold_amount", "fields": { "rect": { "x": 1, "y": 2, "width": 3, "height": 4 } } },
        { "type": "ButtonWidget", "name": "gold_withdraw", "fields": { "rect": { "x": 5, "y": 6 }, "filename": "Gold", "onClickMessage": "W" } },
        { "type": "ButtonWidget", "name": "close", "fields": { "rect": { "x": 7, "y": 8 }, "filename": "X", "onClickMessage": "C" } },
        { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 20, "y": 30 }, "cellCount": { "x": 4, "y": 2 }, "cellSize": "$Cell" } },
    ]
}"#;

/// Synthetic derived file: new art, a 3-tab bar and the basic stash widgets inside `basicstash_container` (the
/// shape of the Expansion file; the base grid is not listed at the derived root, so the merge keeps it there).
const DERIVED: &str = r#"{
    "basedOn": "Base.json", "type": "BankPanel", "name": "Derived",
    "children": [
        { "type": "ImageWidget", "name": "background", "fields": { "filename": "DerivedArt" } },
        { "type": "TabBarWidget", "name": "BankTabs", "fields": {
            "rect": { "x": 2, "y": 3 }, "filename": "Tabs", "inactiveFrames": [0, 0, 0], "activeFrames": [1, 1, 1], "disabledFrames": [-1, 0, 2],
            "textStrings": ["@a", "@b", "@c"], "textStyle": { "pointSize": "$Small" },
            "activeTextColor": "$On", "inactiveTextColor": "$Off", "tabSize": { "x": 50, "y": 20 }, "tabPadding": { "x": 4, "y": 0 },
            "onSwitchTabMessage": "T" } },
        { "type": "Widget", "name": "basicstash_container", "children": [
            { "type": "TextBoxWidget", "name": "gold_amount", "fields": { "rect": { "x": 11, "y": 12, "width": 3, "height": 4 } } },
            { "type": "ButtonWidget", "name": "gold_withdraw", "fields": { "rect": { "x": 15, "y": 16 }, "filename": "Gold", "onClickMessage": "W" } },
            { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 40, "y": 50 }, "cellCount": { "x": 8, "y": 9 }, "cellSize": "$Cell" } },
        ] },
        { "type": "Widget", "name": "advancedstash_horadriccube", "children": [
            { "type": "InventoryGridWidget", "name": "horadriccube_grid", "fields": { "rect": { "x": 0, "y": 0 }, "cellCount": { "x": 3, "y": 4 } } },
        ] },
    ]
}"#;

/// The synthetic layouts through the product path (`StashLayout::load`, with the `basedOn` merge): `CLASSIC_FILE`
/// holds BASE, `EXPANSION_FILE` holds DERIVED.
fn layouts() -> (StashLayout, StashLayout) {
    let assets = Assets::synthetic(profile(), Vec::new(), Default::default());
    assets.insert_layout("base.json", parse(BASE).unwrap());
    assets.insert_layout(CLASSIC_FILE, parse(BASE).unwrap());
    assets.insert_layout(EXPANSION_FILE, parse(DERIVED).unwrap());
    (StashLayout::load(&assets, Variant::Classic).unwrap(), StashLayout::load(&assets, Variant::Expansion).unwrap())
}

#[test]
fn synthetic_layouts_read_the_widgets_and_scope_the_basic_stash() {
    let (base, derived) = layouts();
    assert_eq!((base.anchor, base.rect), ([0.0, 0.5], LRect { x: 10., y: -20., w: 300., h: 400. }));
    assert_eq!(base.click_catcher, LRect { x: 0., y: 0., w: 300., h: 400. }, "no catcher widget: the whole panel");
    assert_eq!(base.grid, GridLayout { origin: [20., 30.], cells: [4, 2], cell: [10., 10.], scale: 1., gem_socket: None });
    assert_eq!((base.withdraw.as_ref().unwrap().at, base.close.as_ref().unwrap().message.as_str()), ([5., 6.], "C"));
    assert!(base.tabs.is_none() && base.title.is_none());
    // derived: the container's grid, gold and withdraw win over the base's root widgets the merge keeps
    assert_eq!((derived.grid.origin, derived.grid.cells), ([40., 50.], [8, 9]));
    assert_eq!((derived.gold_amount.as_ref().unwrap().rect.x, derived.withdraw.as_ref().unwrap().at), (11., [15., 16.]));
    assert_eq!(derived.background.as_ref().unwrap().sheet(), "DerivedArt");
    assert_eq!(derived.hinge.as_ref().unwrap().at, [-5., 7.], "unlisted widgets come from the base");
    assert_eq!((derived.anchor, derived.rect), (base.anchor, base.rect), "fields come from the base");
    let tabs = derived.tabs.as_ref().unwrap();
    assert_eq!((tabs.labels.len(), tabs.tab_rect(2)), (3, LRect { x: 2. + 2. * 54., y: 3., w: 50., h: 20. }));
    assert_eq!((tabs.text_style.size, tabs.active_color, tabs.inactive_color), (12., [1., 0., 0., 1.], [0., 0., 1., 1.]));
    // not a bank panel
    let assets = Assets::synthetic(profile(), Vec::new(), Default::default());
    assets.insert_layout(CLASSIC_FILE, parse(r#"{ "type": "Panel" }"#).unwrap());
    assert!(StashLayout::load(&assets, Variant::Classic).is_err());
}

/// Installed files (skipped without them): both stash layouts through the product path, their sprites and strings.
/// Values: frozen host 3.3.93847.
#[test]
fn installed_classic_and_expansion_layouts() {
    use crate::assets::GameReader;
    let reader = GameReader::new().expect("the installed game files");
    let assets = Assets::load(Box::new(reader)).unwrap();
    let classic = StashLayout::load(&assets, Variant::Classic).unwrap();
    let expansion = StashLayout::load(&assets, Variant::Expansion).unwrap();
    assert_eq!((classic.anchor, classic.rect), ([0.0, 0.397], LRect { x: 236., y: -651., w: 1162., h: 1507. }));
    assert_eq!(classic.background.as_ref().unwrap().sheet(), "PANEL\\Stash\\Classic_Stash_Panel");
    assert_eq!(classic.title.as_ref().unwrap().text, "@stash");
    assert_eq!((classic.grid.origin, classic.grid.cells, classic.grid.cell), ([288., 749.], [6, 4], [98., 98.]));
    assert_eq!(classic.gold_amount.as_ref().unwrap().rect, LRect { x: 487., y: 1306., w: 249., h: 48. });
    let withdraw = classic.withdraw.as_ref().unwrap();
    assert_eq!((withdraw.at, withdraw.tooltip.as_str(), withdraw.message.as_str()), ([427., 1303.], "@strGoldWithdraw", "BankPanelMessage:Withdraw"));
    let close = classic.close.as_ref().unwrap();
    assert_eq!((close.at, close.message.as_str()), ([1075., 9.], "BankPanelMessage:Close"));
    assert!(classic.tabs.is_none());
    // Expansion: the basic stash widgets of `basicstash_container`
    assert_eq!(expansion.background.as_ref().unwrap().sheet(), "PANEL\\Stash\\StashPanel_BG_Personal");
    assert_eq!((expansion.grid.origin, expansion.grid.cells), ([89., 219.], [10, 10]));
    assert_eq!((expansion.gold_amount.as_ref().unwrap().rect.y, expansion.withdraw.as_ref().unwrap().at), (1356., [424., 1356.]));
    let tabs = expansion.tabs.as_ref().expect("Expansion tab bar");
    assert_eq!(tabs.labels, ["@personal", "@shared", "@gems", "@materials", "@runes"]);
    assert_eq!((tabs.at, tabs.tab_size, tabs.disabled_frames.as_slice()), ([82., 146.], [195., 72.], [-1, 0, 0, 0, 0].as_slice()));
    let states: Vec<TabState> = (0..5).map(|i| tab_state(tabs, i)).collect();
    assert_eq!(states, [TabState::Active, TabState::Disabled, TabState::Disabled, TabState::Disabled, TabState::Disabled]);
    // the art grids are D2R's; the 1.14d server grids are smaller or equal
    assert_eq!(usable_cells(&classic, &Inventory { size: server_grid(Variant::Classic), equipment: &[], items: &[] }), [6, 4]);
    assert_eq!(usable_cells(&expansion, &Inventory { size: server_grid(Variant::Expansion), equipment: &[], items: &[] }), [6, 8]);
    let images = [&classic.background, &expansion.background]
        .into_iter()
        .flatten()
        .map(PanelBackground::sheet)
        .chain(classic.hinge.as_ref().map(|i| i.sheet.as_str()));
    let buttons = [&classic.withdraw, &classic.close].into_iter().flatten().map(|b| b.sheet.as_str());
    for s in images.chain(buttons).chain([tabs.sheet.as_str()]) {
        assert!(assets.sheet(s).is_some(), "installed sprite {s}");
    }
    for key in ["strGoldWithdraw", "strGoldDeposit", "strBankGoldWithdraw", "strBankGoldDeposit", "personal", "shared"] {
        assert!(assets.strings.get(key).is_some_and(|t| !t.is_empty()), "installed string {key}");
    }
}

#[test]
fn only_the_personal_tab_is_live_on_the_classic_server() {
    let (_, derived) = layouts();
    let tabs = derived.tabs.unwrap();
    let states: Vec<TabState> = (0..3).map(|i| tab_state(&tabs, i)).collect();
    assert_eq!(states, [TabState::Active, TabState::Disabled, TabState::Disabled]);
    assert_eq!(tabs.frame(0, TabState::Active), Some(1));
    assert_eq!((tabs.frame(1, TabState::Disabled), tabs.frame(2, TabState::Disabled)), (Some(0), Some(2)));
    assert_eq!(tabs.frame(0, TabState::Disabled), None, "-1: Personal cannot be disabled");
    assert_eq!(tabs.frame(7, TabState::Inactive), None);
}

#[test]
fn gold_limits_follow_the_server() {
    // 1.14d (since 1.13c): a flat 2,500,000 at every level, as the server's deposit, save and load checks.
    assert_eq!((stash_gold_limit(1), stash_gold_limit(10), stash_gold_limit(38), stash_gold_limit(99)), (2_500_000, 2_500_000, 2_500_000, 2_500_000));
    assert_eq!(STASH_GOLD_LIMIT, 2_500_000);
    assert_eq!(inventory_gold_limit(12), 120_000);
    // withdraw: min(bank, 10000 x level - gold)
    assert_eq!(max_withdraw(Some(100_000), Some(500_000), Some(12)), Some(20_000));
    assert_eq!(max_withdraw(Some(0), Some(7_000), Some(12)), Some(7_000));
    assert_eq!(max_withdraw(Some(130_000), Some(7_000), Some(12)), Some(0), "gold above the limit leaves no room");
    // deposit: min(gold, stash limit - bank)
    assert_eq!(max_deposit(Some(80_000), Some(60_000), Some(12)), Some(80_000));
    assert_eq!(max_deposit(Some(5_000), Some(0), Some(12)), Some(5_000));
    assert_eq!(max_deposit(Some(5_000), Some(250_000), Some(12)), Some(5_000), "a level 12 stash holds more than the old 200,000");
    assert_eq!(max_deposit(Some(5_000), Some(2_500_000), Some(12)), Some(0), "a full stash takes nothing");
    assert_eq!(max_deposit(Some(20_000), Some(2_490_000), Some(99)), Some(10_000), "only what fits");
    // realm-live report: level 38, bank 989,991 left 10,009 under the old level cap; the server takes the full amount.
    assert_eq!(max_deposit(Some(380_000), Some(989_991), Some(38)), Some(380_000));
    assert_eq!(max_deposit(Some(1), Some(1), None), Some(1), "the deposit limit does not wait for the level");
    assert_eq!((max_withdraw(None, Some(1), Some(1)), max_deposit(Some(1), None, Some(1)), max_deposit(None, Some(1), Some(1))), (None, None, None));
    assert_eq!((GoldTransfer::Withdraw.title(), GoldTransfer::Deposit.title()), ("@strGoldWithdraw", "@strGoldDeposit")); // Capture 18
}

fn item(id: u32, size: [u8; 2], location: Location) -> Item<'static> {
    Item { id, label: "item", size, location, icon: None }
}

const SLOTS: [EquipmentSlot<'static>; 1] = [EquipmentSlot { id: body_loc::HEAD, label: "head" }];

#[test]
fn stash_moves_are_requests_and_change_nothing() {
    // PLACEHOLDER state for this fixture only: two items in a stash of the 1.14d Expansion size (no server data).
    let stash_items = [item(10, [2, 3], Location::Bag { column: 0, row: 0 }), item(11, [1, 1], Location::Bag { column: 4, row: 7 })];
    let stash = Inventory { size: SERVER_GRID_EXPANSION, equipment: &[], items: &stash_items };
    let mut panel = StashPanel::default();
    assert_eq!(panel.activate_stash(&stash, None, (1, 2)), None, "closed panel");
    assert_eq!(panel.selected_item(&stash), None);
    panel.set_open(true);
    assert_eq!(panel.activate_stash(&stash, None, (1, 2)), None, "a click on the item's lower cell picks it");
    assert_eq!((panel.selected_item(&stash), panel.carrying(&stash)), (Some(10), true));
    assert_eq!(panel.activate_stash(&stash, None, (4, 5)), None, "the footprint would cover item 11");
    assert_eq!(panel.activate_stash(&stash, None, (5, 0)), None, "the footprint would leave the grid");
    assert_eq!(panel.activate_stash(&stash, None, (6, 0)), None, "outside the published grid");
    assert_eq!(
        panel.activate_stash(&stash, None, (3, 4)),
        Some(StashMove { item_id: 10, from: StashPlace::Stash { column: 0, row: 0 }, to: StashPlace::Stash { column: 3, row: 4 } })
    );
    assert_eq!(stash_items[0].location, Location::Bag { column: 0, row: 0 }, "nothing moved locally");
    assert_eq!(panel.activate_stash(&stash, None, (1, 0)), Some(StashMove { item_id: 10, from: StashPlace::Stash { column: 0, row: 0 }, to: StashPlace::Stash { column: 1, row: 0 } }), "its own cells count as free");
    assert_eq!(panel.activate_stash(&stash, None, (0, 0)), None, "back to its own place drops the selection");
    assert_eq!(panel.selected_item(&stash), None);

    // The published stash moved the item: the stale selection is dropped.
    panel.activate_stash(&stash, None, (4, 7));
    let moved = [stash_items[0], item(11, [1, 1], Location::Bag { column: 2, row: 6 })];
    let published = Inventory { size: SERVER_GRID_EXPANSION, equipment: &[], items: &moved };
    assert_eq!(panel.selected_item(&published), None);
    panel.set_open(false);
    assert!(!panel.carrying(&stash));
}

#[test]
fn items_cross_between_inventory_and_stash() {
    // PLACEHOLDER state for this fixture only.
    let stash_items = [item(10, [1, 2], Location::Bag { column: 0, row: 0 })];
    let stash = Inventory { size: SERVER_GRID_EXPANSION, equipment: &[], items: &stash_items };
    let bag_items = [item(20, [2, 2], Location::Bag { column: 0, row: 0 }), item(21, [2, 2], Location::Equipment(body_loc::HEAD))];
    let bag = Inventory { size: [10, 4], equipment: &SLOTS, items: &bag_items };
    let mut panel = StashPanel::default();
    panel.set_open(true);

    // inventory -> stash: the inventory panel carries item 20
    let carried = bag_items[0];
    assert_eq!(panel.activate_stash(&stash, Some(&carried), (0, 1)), None, "overlaps item 10");
    assert_eq!(
        panel.activate_stash(&stash, Some(&carried), (1, 0)),
        Some(StashMove { item_id: 20, from: StashPlace::Inventory(Location::Bag { column: 0, row: 0 }), to: StashPlace::Stash { column: 1, row: 0 } })
    );
    assert_eq!(panel.activate_stash(&stash, Some(&carried), (0, 0)), None, "a carried inventory item never picks a stash item");
    assert_eq!(panel.selected_item(&stash), None);

    // stash -> inventory: the stash carries item 10
    panel.activate_stash(&stash, None, (0, 0));
    assert_eq!(panel.activate_inventory(&stash, &bag, Location::Bag { column: 1, row: 0 }), None, "overlaps item 20");
    assert_eq!(panel.activate_inventory(&stash, &bag, Location::Bag { column: 9, row: 3 }), None, "leaves the bag");
    assert_eq!(panel.activate_inventory(&stash, &bag, Location::Equipment(body_loc::HEAD)), None, "occupied slot");
    assert_eq!(panel.activate_inventory(&stash, &bag, Location::Equipment(body_loc::FEET)), None, "no such slot");
    assert_eq!(
        panel.activate_inventory(&stash, &bag, Location::Bag { column: 9, row: 2 }),
        Some(StashMove { item_id: 10, from: StashPlace::Stash { column: 0, row: 0 }, to: StashPlace::Inventory(Location::Bag { column: 9, row: 2 }) })
    );
    let empty_head: [Item<'static>; 0] = [];
    let naked = Inventory { size: [10, 4], equipment: &SLOTS, items: &empty_head };
    assert_eq!(
        panel.activate_inventory(&stash, &naked, Location::Equipment(body_loc::HEAD)),
        Some(StashMove { item_id: 10, from: StashPlace::Stash { column: 0, row: 0 }, to: StashPlace::Inventory(Location::Equipment(body_loc::HEAD)) })
    );
}

#[test]
fn placement_and_usable_grid() {
    let first = Rect::new(100., 200., 50., 50.);
    assert_eq!(footprint_at([126., 226.], first, [1, 1], [6, 8]), (0, 0));
    assert_eq!(footprint_at([100. + 50. * 3., 200. + 50. * 2.], first, [2, 2], [6, 8]), (2, 1), "centred on the cursor");
    assert_eq!(footprint_at([1000., 1000.], first, [2, 3], [6, 8]), (4, 5), "kept inside the grid");
    assert_eq!(footprint_at([0., 0.], first, [2, 3], [6, 8]), (0, 0));
    // the 1.14d server grids (module SOURCE) and the synthetic art grids (4 x 2 and 8 x 9)
    assert_eq!((server_grid(Variant::Classic), server_grid(Variant::Expansion)), ([6, 4], [6, 8]));
    let (base, derived) = layouts();
    let server = Inventory { size: SERVER_GRID_EXPANSION, equipment: &[], items: &[] };
    assert_eq!(usable_cells(&base, &server), [4, 2], "capped at the art grid");
    assert_eq!(usable_cells(&derived, &server), [6, 8], "capped at the server grid");
}

#[test]
fn a_server_cursor_item_drops_the_stash_carry_and_asks_for_page_4() {
    // PLACEHOLDER state for this fixture only: item 10 (2 x 3) and item 11 (1 x 1) in a 1.14d Expansion stash.
    let stash_items = [item(10, [2, 3], Location::Bag { column: 0, row: 0 }), item(11, [1, 1], Location::Bag { column: 4, row: 7 })];
    let stash = Inventory { size: SERVER_GRID_EXPANSION, equipment: &[], items: &stash_items };
    let bag_items: [Item<'static>; 0] = [];
    let bag = Inventory { size: [10, 4], equipment: &SLOTS, items: &bag_items };
    let mut panel = StashPanel::default();
    panel.set_open(true);
    panel.activate_stash(&stash, None, (0, 0));
    assert!(panel.carrying(&stash));
    // The server's cursor now holds item 50 (2 x 2): one cursor. The stash carry is dropped, so the stash draws no
    // picture and no longer blocks the inventory panel (which places the item into the bag or a body location).
    let cursor = ServerCursor { id: 50, size: Some([2, 2]) };
    panel.set_server_cursor(Some(cursor));
    assert_eq!((panel.selected_item(&stash), panel.carrying(&stash)), (None, false));
    assert_eq!(panel.placement_inventory(&stash, &bag, Location::Bag { column: 0, row: 0 }), None, "the inventory panel's");
    assert_eq!(panel.activate_inventory(&stash, &bag, Location::Bag { column: 0, row: 0 }), None);
    // A click on a stash item picks nothing; it asks to place the cursor item there (the host checks it), once.
    assert_eq!(panel.take_cursor_place(), None);
    assert_eq!(panel.activate_stash(&stash, None, (4, 7)), None);
    assert_eq!(panel.selected_item(&stash), None, "no pick while the server holds a cursor item");
    assert_eq!(panel.take_cursor_place(), Some(StashCursorPlace { item_id: 50, column: 4, row: 7 }));
    assert_eq!(panel.take_cursor_place(), None);
    assert_eq!(panel.activate_stash(&stash, None, (6, 0)), None, "outside the published grid");
    assert_eq!(panel.take_cursor_place(), None);
    // A cleared server cursor drops an untaken request; then picks work again.
    panel.activate_stash(&stash, None, (2, 0));
    panel.set_server_cursor(None);
    assert_eq!(panel.take_cursor_place(), None);
    panel.activate_stash(&stash, None, (4, 7));
    assert_eq!(panel.selected_item(&stash), Some(11));
    // A closed panel drops it too.
    panel.set_server_cursor(Some(cursor));
    panel.activate_stash(&stash, None, (2, 0));
    panel.set_open(false);
    assert_eq!(panel.take_cursor_place(), None);
    assert_eq!(stash_items[1].location, Location::Bag { column: 4, row: 7 }, "nothing moved locally");
}

#[test]
fn stash_verdicts_follow_the_click_rule_in_both_server_grids() {
    // PLACEHOLDER state for this fixture only.
    let stash_items = [item(10, [2, 3], Location::Bag { column: 0, row: 0 }), item(11, [1, 1], Location::Bag { column: 4, row: 2 })];
    let expansion = Inventory { size: SERVER_GRID_EXPANSION, equipment: &[], items: &stash_items };
    let classic = Inventory { size: SERVER_GRID_CLASSIC, equipment: &[], items: &stash_items };
    let mut panel = StashPanel::default();
    assert_eq!(panel.placement_stash(&expansion, None, (3, 0)), None, "closed panel");
    panel.set_open(true);
    assert_eq!(panel.placement_stash(&expansion, None, (3, 0)), None, "nothing carried");

    // The server cursor item (2 x 2) previews a swap for one overlapping stash item.
    panel.set_server_cursor(Some(ServerCursor { id: 50, size: Some([2, 2]) }));
    for (grid, cell, verdict, why) in [
        (&expansion, (2, 0), Verdict::Accepted, "free"),
        (&expansion, (1, 0), Verdict::Swap, "covers item 10 only"),
        (&expansion, (3, 1), Verdict::Swap, "covers item 11 only"),
        (&expansion, (5, 0), Verdict::Rejected, "right edge of 6"),
        (&expansion, (2, 6), Verdict::Accepted, "rows 6..8 of the Expansion 8"),
        (&classic, (1, 2), Verdict::Swap, "covers item 10 in Classic"),
        (&classic, (2, 2), Verdict::Accepted, "rows 2..4 of the Classic 4"),
        (&classic, (2, 3), Verdict::Rejected, "bottom edge of the Classic 4"),
    ] {
        assert_eq!(panel.placement_stash(grid, None, cell), Some(verdict), "{why}");
    }
    assert_eq!(panel.placement_stash(&classic, None, (2, 4)), None, "outside the Classic grid");
    assert_eq!(panel.placement_stash(&expansion, None, (2, 4)), Some(Verdict::Accepted), "inside the Expansion grid");
    panel.set_server_cursor(Some(ServerCursor { id: 50, size: Some([4, 2]) }));
    assert_eq!(panel.placement_stash(&expansion, None, (1, 1)), Some(Verdict::Rejected), "covers both items");
    assert_eq!(panel.placement_stash(&expansion, None, (2, 1)), Some(Verdict::Swap), "covers item 11 only");
    assert_eq!(panel.placement_stash(&expansion, None, (3, 1)), Some(Verdict::Rejected), "extends past the right edge");
    panel.set_server_cursor(Some(ServerCursor { id: 50, size: None }));
    assert_eq!(panel.placement_stash(&expansion, None, (2, 0)), Some(Verdict::Rejected), "unknown size: the host refuses page 4");
    panel.set_server_cursor(None);

    // The inventory's carry (1 x 2) and the stash's own carry: every verdict matches the click on a fresh panel.
    let carried = item(20, [1, 2], Location::Bag { column: 0, row: 0 });
    for (cell, verdict) in [((2, 0), Verdict::Accepted), ((4, 1), Verdict::Rejected), ((5, 7), Verdict::Rejected), ((5, 6), Verdict::Accepted)] {
        assert_eq!(panel.placement_stash(&expansion, Some(&carried), cell), Some(verdict), "{cell:?}");
        let mut probe = StashPanel::default();
        probe.set_open(true);
        assert_eq!(probe.activate_stash(&expansion, Some(&carried), cell).is_some(), verdict == Verdict::Accepted, "{cell:?}");
    }
    panel.activate_stash(&expansion, None, (0, 0));
    assert_eq!(panel.selected_item(&expansion), Some(10));
    assert_eq!(panel.placement_stash(&expansion, Some(&carried), (2, 0)), Some(Verdict::Rejected), "two carries: nothing requested");
    for (cell, verdict) in [((1, 0), Verdict::Accepted), ((3, 1), Verdict::Rejected), ((4, 3), Verdict::Accepted), ((4, 6), Verdict::Rejected)] {
        assert_eq!(panel.placement_stash(&expansion, None, cell), Some(verdict), "{cell:?}");
        let mut probe = StashPanel::default();
        probe.set_open(true);
        probe.activate_stash(&expansion, None, (0, 0));
        assert_eq!(probe.activate_stash(&expansion, None, cell).is_some(), verdict == Verdict::Accepted, "{cell:?}");
        assert_eq!(probe.selected_item(&expansion), Some(10), "no switch: {cell:?}");
    }
    // The stash's carry over the inventory: a free footprint or an empty body location, as `activate_inventory`.
    let bag_items = [item(30, [2, 2], Location::Bag { column: 0, row: 0 }), item(31, [2, 2], Location::Equipment(body_loc::HEAD))];
    let bag = Inventory { size: [10, 4], equipment: &SLOTS, items: &bag_items };
    for (target, verdict) in [
        (Location::Bag { column: 2, row: 0 }, Verdict::Accepted),
        (Location::Bag { column: 1, row: 0 }, Verdict::Rejected),
        (Location::Bag { column: 9, row: 0 }, Verdict::Rejected),
        (Location::Equipment(body_loc::HEAD), Verdict::Rejected),
        (Location::Equipment(body_loc::FEET), Verdict::Rejected),
    ] {
        assert_eq!(panel.placement_inventory(&expansion, &bag, target), Some(verdict), "{target:?}");
        assert_eq!(panel.activate_inventory(&expansion, &bag, target).is_some(), verdict == Verdict::Accepted, "{target:?}");
    }
    assert_eq!((panel.placement_feedback(), panel.feedback_style), (None, None), "no frame drawn, no style by default");
}

/// Installed files (skipped without them): a server cursor item over the real Classic and Expansion stash rects
/// records the clamped footprint and its verdict, asks for page 4 on a click, picks nothing and draws no stash carry.
#[test]
fn installed_stash_takes_the_server_cursor_item_in_both_grids() {
    use crate::assets::GameReader;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState, LAYOUT_HEIGHT};
    let reader = GameReader::new().expect("the installed game files");
    let assets = Assets::load(Box::new(reader)).unwrap();
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let (w, h) = (1920, 1080);
    let scale = h as f32 / LAYOUT_HEIGHT;
    // PLACEHOLDER state for this fixture only: one 1 x 1 item at stash cell (1, 1).
    let stash_items = [item(10, [1, 1], Location::Bag { column: 1, row: 1 })];
    for variant in [Variant::Classic, Variant::Expansion] {
        let layout = StashLayout::load(&assets, variant).unwrap();
        let stash = Inventory { size: server_grid(variant), equipment: &[], items: &stash_items };
        let frame = StashFrame { stash: &stash, gold_bank: None, carried: None, inventory: None };
        let origin = [layout.anchor[0] * w as f32 + layout.rect.x * scale, layout.anchor[1] * h as f32 + layout.rect.y * scale];
        let centre = |c: u8, r: u8| {
            let f = layout.grid.footprint(c, r, [1, 1]);
            [origin[0] + (f.x + f.w * 0.5) * scale, origin[1] + (f.y + f.h * 0.5) * scale]
        };
        let mut panel = StashPanel::default();
        panel.set_open(true);
        panel.set_server_cursor(Some(ServerCursor { id: 50, size: Some([2, 2]) }));
        let mut frame_at = |panel: &mut StashPanel, cursor: [f32; 2], click: bool| {
            let inputs = if click {
                vec![Input { cursor, down: true, pressed: true, ..Default::default() }, Input { cursor, released: true, ..Default::default() }]
            } else {
                vec![Input { cursor, ..Default::default() }]
            };
            for input in inputs {
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h);
                let _ = panel.draw(&mut ui, &layout, &frame);
            }
            panel.placement_feedback()
        };
        // The bottom-right usable cell: the 2 x 2 footprint is clamped to the server grid (Classic 6 x 4, Expansion 6 x 8).
        let [cols, rows] = usable_cells(&layout, &stash);
        assert_eq!([cols, rows], server_grid(variant), "{variant:?}");
        let corner = frame_at(&mut panel, centre(cols - 1, rows - 1), false).unwrap();
        let to = StashPlace::Stash { column: cols - 2, row: rows - 2 };
        assert_eq!((corner.item_id, corner.to, corner.verdict), (50, to, Verdict::Accepted), "{variant:?}");
        let f = layout.grid.footprint(cols - 2, rows - 2, [2, 2]);
        assert!((corner.area.x - (origin[0] + f.x * scale)).abs() < 0.5 && (corner.area.w - f.w * scale).abs() < 0.5, "{variant:?} {:?}", corner.area);
        // The footprint covers one item. The click sends the same cell to the host for validation.
        let mid = centre(1, 1);
        let over = frame_at(&mut panel, [mid[0] + 1., mid[1] + 1.], true).unwrap();
        assert_eq!((over.to, over.verdict), (StashPlace::Stash { column: 1, row: 1 }, Verdict::Swap), "{variant:?}");
        assert_eq!(panel.take_cursor_place(), Some(StashCursorPlace { item_id: 50, column: 1, row: 1 }), "{variant:?}");
        assert_eq!((panel.selected_item(&stash), panel.carrying(&stash)), (None, false), "{variant:?}: no stash carry, no second picture");
        panel.block_input(true);
        assert_eq!(frame_at(&mut panel, centre(1, 1), true), None, "{variant:?}: a modal clears feedback");
        assert_eq!(panel.take_cursor_place(), None, "{variant:?}: a modal blocks the request");
        panel.block_input(false);
        if variant == Variant::Expansion {
            // Art cells beyond the 1.14d 6 x 8 grid: no feedback, no click.
            assert_eq!(frame_at(&mut panel, centre(8, 0), true), None);
            assert_eq!(panel.take_cursor_place(), None);
        }
    }
}

#[test]
fn installed_stash_feedback_follows_the_personal_page_and_confirmed_cursor() {
    use crate::assets::GameReader;
    use crate::draw::Tex;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let reader = GameReader::new().expect("the installed game files");
    let assets = Assets::load(Box::new(reader)).unwrap();
    let mut fonts = Fonts::new(&assets).unwrap();
    let alpha = 63. / 255.;
    let rgba = |r: f32, g: f32, b: f32| [r / 255., g / 255., b / 255., alpha];
    let mut panel = StashPanel::default();
    for (act, (accepted, swap)) in [
        (rgba(24., 100., 8.), rgba(112., 132., 56.)),
        (rgba(24., 100., 8.), rgba(112., 132., 56.)),
        (rgba(24., 100., 8.), rgba(112., 132., 56.)),
        (rgba(0., 124., 0.), rgba(164., 104., 12.)),
        (rgba(0., 132., 0.), rgba(112., 132., 56.)),
    ].into_iter().enumerate() {
        panel.follow_act_palette(&assets, Some(act as u8));
        assert_eq!(panel.palette_style, Some(FeedbackStyle { accepted, swap, rejected: rgba(144., 0., 0.) }), "Act {}", act + 1);
    }
    panel.follow_act_palette(&assets, None);
    assert_eq!(panel.palette_style, None);

    let plate_icon = "items/armor/armor/breast_plate";
    let plate_sheet = assets.sheet(plate_icon).expect("installed breast plate");
    assert_eq!([plate_sheet.frame_w, plate_sheet.h], [196, 294]);
    let plate = Item { icon: Some(plate_icon), ..item(10, [2, 3], Location::Bag { column: 1, row: 0 }) };
    let second = item(11, [1, 1], Location::Bag { column: 3, row: 1 });
    let both = [plate, second];

    for variant in [Variant::Classic, Variant::Expansion] {
        let mut panel = StashPanel::default();
        let mut state = UiState::default();
        let layout = StashLayout::load(&assets, variant).unwrap();
        let stash = Inventory { size: server_grid(variant), equipment: &[], items: &both };
        let frame = StashFrame { stash: &stash, gold_bank: None, carried: None, inventory: None };
        let (width, height) = (1601, 1001);
        let input = Input::default();
        let ui = Ui::new(&assets, &mut fonts, &input, &mut state, width, height);
        let origin = ui.anchored(layout.anchor, [layout.rect.x, layout.rect.y]);
        let scale = ui.px(1.);
        drop(ui);
        let area = |c, r, size| inventory::grid_screen_rect(origin, scale, layout.grid.footprint(c, r, size));
        let point = |c, r| {
            let cell = area(c, r, [1, 1]);
            [cell.x + cell.w * 0.75, cell.y + cell.h * 0.75]
        };
        let press = |cursor| Input { cursor, down: true, pressed: true, ..Default::default() };
        let release = |cursor| Input { cursor, released: true, ..Default::default() };
        let hover = |cursor| Input { cursor, ..Default::default() };
        let mut draw_at = |panel: &mut StashPanel, input: Input| {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, width, height);
            assert_eq!(panel.draw(&mut ui, &layout, &frame), None);
            ui.finish().0.quads
        };
        panel.set_page(Some(4), false);
        panel.set_open(true);
        panel.follow_act_palette(&assets, Some(0));
        let style = panel.palette_style.unwrap();

        let plate_area = area(1, 0, [2, 3]);
        draw_at(&mut panel, hover(point(1, 0)));
        assert_eq!(panel.hovered_tooltip_anchor(10), Some(plate_area));
        assert_eq!(panel.hovered_tooltip_anchor(11), None);
        // Hover the lower-right cell at a fractional scale. The colour is behind the stored sprite.
        let quads = draw_at(&mut panel, hover(point(2, 2)));
        assert_eq!(panel.hovered_item(), Some(10), "{variant:?}");
        assert_eq!(panel.hovered_tooltip_anchor(10), Some(plate_area));
        assert_eq!(panel.placement_feedback(), None);
        let sprite = quads.iter().position(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &plate_sheet))).unwrap();
        assert!(matches!(quads[sprite - 1].tex, Tex::White));
        assert_eq!((quads[sprite - 1].dst, quads[sprite - 1].tint), (plate_area.arr(), style.accepted));

        let held = ServerCursor { id: 50, size: Some([2, 2]) };
        panel.set_server_cursor(Some(held));
        assert_eq!(panel.hovered_item(), None);
        assert_eq!(panel.hovered_tooltip_anchor(10), None);
        let [cols, rows] = stash.size;
        let free = point(cols - 1, rows - 1);
        let swap = point(1, 0);
        let refused = point(2, 1);
        for (pointer, cell, verdict, painted) in [
            (free, (cols - 2, rows - 2), Verdict::Accepted, area(cols - 2, rows - 2, [2, 2])),
            (swap, (1, 0), Verdict::Swap, plate_area),
            (refused, (2, 1), Verdict::Rejected, area(2, 1, [2, 2])),
        ] {
            let quads = draw_at(&mut panel, hover(pointer));
            assert_eq!(panel.hovered_item(), None);
            assert_eq!(panel.placement_feedback(), Some(StashFeedback {
                item_id: 50, to: StashPlace::Stash { column: cell.0, row: cell.1 }, area: painted, verdict,
            }), "{variant:?}, {verdict:?}");
            let painted_last = quads.last().unwrap();
            assert!(matches!(painted_last.tex, Tex::White));
            assert_eq!((painted_last.dst, painted_last.tint), (painted.arr(), style.color(verdict)));
        }

        draw_at(&mut panel, press(free));
        panel.set_server_cursor(Some(ServerCursor { id: 51, ..held }));
        assert_eq!(panel.placement_feedback(), None);
        draw_at(&mut panel, release(free));
        assert_eq!(panel.take_cursor_place(), None);
        assert_eq!(panel.placement_feedback().unwrap().item_id, 51);

        draw_at(&mut panel, press(free));
        panel.set_page(Some(5), false);
        assert_eq!(panel.placement_feedback(), None);
        draw_at(&mut panel, release(free));
        assert_eq!(panel.take_cursor_place(), None);

        draw_at(&mut panel, press(free));
        panel.set_open(false);
        panel.set_open(true);
        draw_at(&mut panel, release(free));
        assert_eq!(panel.take_cursor_place(), None);

        draw_at(&mut panel, press(free));
        panel.block_input(true);
        assert_eq!(panel.placement_feedback(), None);
        draw_at(&mut panel, hover(free));
        assert_eq!(panel.placement_feedback(), None);
        panel.block_input(false);
        draw_at(&mut panel, release(free));
        assert_eq!(panel.take_cursor_place(), None);

        panel.set_page(Some(5), true);
        draw_at(&mut panel, hover(free));
        assert_eq!(panel.placement_feedback().unwrap().verdict, Verdict::Rejected);
        panel.set_page(Some(5), false);
        draw_at(&mut panel, press(free));
        draw_at(&mut panel, release(free));
        assert_eq!(panel.take_cursor_place(), Some(StashCursorPlace { item_id: 51, column: cols - 2, row: rows - 2 }));
        draw_at(&mut panel, press(swap));
        draw_at(&mut panel, release(swap));
        assert_eq!(panel.take_cursor_place(), Some(StashCursorPlace { item_id: 51, column: 1, row: 0 }));

        if let Some(tabs) = &layout.tabs {
            let inactive = inventory::grid_screen_rect(origin, scale, tabs.tab_rect(1)).center();
            for outside in [point(8, 0), point(0, 9), inactive] {
                draw_at(&mut panel, press(outside));
                draw_at(&mut panel, release(outside));
                assert_eq!((panel.placement_feedback(), panel.take_cursor_place()), (None, None));
            }
        }

        draw_at(&mut panel, press(free));
        panel.set_server_cursor(None);
        assert_eq!(panel.placement_feedback(), None);
        draw_at(&mut panel, release(free));
        assert_eq!((panel.take_cursor_place(), panel.selected_item(&stash)), (None, None));
    }
}

#[test]
fn socket_pictures_sit_on_drawn_stash_items_and_wait_while_carrying() {
    // The synthetic Classic grid (20, 30; 4 x 2 cells of 10) with the installed socket picture name added.
    let with_socket = BASE.replace(r#""cellSize": "$Cell" } }"#, r#""cellSize": "$Cell", "gemSocketFilename": "PANEL\\gemsocket" } }"#);
    let layout = StashLayout::from_tree(&parse(&with_socket).unwrap(), &profile(), Variant::Classic).unwrap();
    let plain = StashLayout::from_tree(&parse(BASE).unwrap(), &profile(), Variant::Classic).unwrap();
    let area = |x: f32, y: f32| LRect { x, y, w: 20., h: 20. };
    let sheet = "PANEL\\gemsocket";

    let before = [item(10, [2, 2], Location::Bag { column: 0, row: 0 }), item(11, [1, 1], Location::Bag { column: 3, row: 1 })];
    let stash = Inventory { size: [4, 2], equipment: &[], items: &before };
    let frame = StashFrame { stash: &stash, gold_bank: None, carried: None, inventory: None };
    let mut panel = StashPanel::default();
    assert_eq!(panel.socket_area(&layout, &frame, 10), None, "closed panel");
    panel.set_open(true);
    let at = panel.socket_area(&layout, &frame, 10);
    assert_eq!(at, Some(inventory::SocketArea { sheet, area: area(20., 30.), size: [2, 2] }));
    let rects = at.and_then(|a| inventory::socket_rects(a.area, a.size, 2, [10., 10.]));
    assert_eq!(rects, Some(vec![LRect { x: 25., y: 30., w: 10., h: 10. }, LRect { x: 25., y: 40., w: 10., h: 10. }]));
    assert_eq!(panel.socket_area(&plain, &frame, 10), None, "a grid without gemSocketFilename");

    // The published stash moved the item: its sockets follow it.
    let after = [item(10, [2, 2], Location::Bag { column: 2, row: 0 }), item(11, [1, 1], Location::Bag { column: 0, row: 1 })];
    let stash = Inventory { size: [4, 2], equipment: &[], items: &after };
    let frame = StashFrame { stash: &stash, gold_bank: None, carried: None, inventory: None };
    assert_eq!(panel.socket_area(&layout, &frame, 10), Some(inventory::SocketArea { sheet, area: area(40., 30.), size: [2, 2] }));
    assert_eq!(panel.socket_area(&layout, &frame, 12), None, "not in the stash");

    // An inventory item or a stash item on the cursor: no sockets.
    let carried = StashFrame { stash: &stash, gold_bank: None, carried: Some(item(5, [1, 1], Location::Bag { column: 0, row: 0 })), inventory: None };
    assert_eq!(panel.socket_area(&layout, &carried, 10), None, "inventory carry");
    assert_eq!(panel.activate_stash(&stash, None, (2, 0)), None);
    assert_eq!(panel.selected_item(&stash), Some(10));
    assert_eq!(panel.socket_area(&layout, &frame, 10), None, "stash carry");
}

#[test]
fn stash_carry_layers_over_inventory_but_below_a_blocking_modal() {
    use crate::assets::GameReader;
    use crate::draw::Tex;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let reader = GameReader::new().expect("the installed game files");
    let assets = Assets::load(Box::new(reader)).unwrap();
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let icon = "items/armor/armor/breast_plate";
    let sheet = assets.sheet(icon).expect("installed breast plate");
    let items = [Item {
        icon: Some(icon),
        ..item(10, [2, 3], Location::Bag { column: 0, row: 0 })
    }];
    let input = Input { cursor: [1450., 550.], ..Default::default() };
    let covering_panel = Rect::new(1100., 100., 700., 900.);
    let coating = [0.2, 0.3, 0.4, 1.0];

    for variant in [Variant::Classic, Variant::Expansion] {
        let layout = StashLayout::load(&assets, variant).unwrap();
        let stash = Inventory { size: server_grid(variant), equipment: &[], items: &items };
        let frame = StashFrame { stash: &stash, gold_bank: None, carried: None, inventory: None };
        let mut panel = StashPanel::default();
        panel.set_page(Some(4), false);
        panel.set_open(true);
        assert!(panel.activate_stash(&stash, None, (0, 0)).is_none());
        assert_eq!(panel.selected_item(&stash), Some(10));

        for blocked in [false, true] {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            ui.with_pointer_blocked(blocked, |ui| panel.draw(ui, &layout, &frame));
            ui.fill(covering_panel, coating);
            let quads = ui.finish().0.quads;
            let overlay = quads.iter().position(|q| q.dst == covering_panel.arr() && q.tint == coating).unwrap();
            let picture: Vec<_> = quads.iter().enumerate().filter_map(|(i, q)| {
                matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &sheet)).then_some(i)
            }).collect();
            assert_eq!(picture.len(), 1, "{variant:?}, blocked={blocked}");
            assert_eq!(picture[0] < overlay, blocked, "{variant:?}, blocked={blocked}");
        }
    }
}

#[test]
fn installed_confirmed_stash_routes_only_the_visible_page() {
    use crate::assets::GameReader;
    use crate::stash_tabs::{StashCaps, StashTabsLayout};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let assets = Assets::load(Box::new(GameReader::new().expect("installed game files"))).unwrap();
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let layout = StashLayout::load(&assets, Variant::Expansion).unwrap();
    let tree = inventory_layout::merged(&assets, EXPANSION_FILE, 0);
    let extra = StashTabsLayout::from_tree(&tree, &assets.profile).unwrap();
    let transform = layout.transform([1920., 1080.]);
    let center = |r: LRect| transform.point([r.x + r.w * 0.5, r.y + r.h * 0.5]);
    let corner = center(layout.grid.footprint(9, 9, [1, 1]));
    let items = [item(71, [1, 1], Location::Bag { column: 9, row: 9 })];
    let stash = Inventory { size: [10, 10], equipment: &[], items: &items };
    let frame = StashFrame { stash: &stash, gold_bank: Some(456), carried: None, inventory: None };
    let mut panel = StashPanel::default();
    panel.set_open(true);
    panel.set_confirmed_pickup(true);
    panel.tabs.set_caps(StashCaps { shared_pages: 2, advanced: Some(vec![]), ..Default::default() });
    let mut draw = |panel: &mut StashPanel, confirmed, cursor, pressed: bool| {
        let input = Input { cursor, pressed, down: pressed, released: !pressed, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        assert!(panel.draw_confirmed(&mut ui, &layout, &frame, confirmed, true, false).is_none());
    };
    let tabs = layout.tabs.as_ref().unwrap();
    for pressed in [true, false] {
        draw(&mut panel, Some((PERSONAL, 0)), center(tabs.tab_rect(SHARED)), pressed);
    }
    assert_eq!(panel.take_navigation(), Some(TabsEvent::SelectTab(SHARED)));
    assert_eq!(panel.take_navigation(), None);
    for pressed in [true, false] {
        draw(&mut panel, Some((SHARED, 0)), corner, pressed);
    }
    assert_eq!(panel.shown_gold(&frame), Some(456));
    assert_eq!(panel.hovered_item(), Some(71));
    assert_eq!(panel.take_pickup(), Some(71));
    let right = extra.right.as_ref().unwrap().rect;
    let arrow = center(LRect { x: right.x + extra.nav_at[0], y: right.y + extra.nav_at[1], ..right });
    for pressed in [true, false] {
        draw(&mut panel, Some((SHARED, 0)), arrow, pressed);
    }
    assert_eq!(panel.take_navigation(), Some(TabsEvent::SharedPage(1)));
    panel.set_server_cursor(Some(ServerCursor { id: 82, size: Some([1, 1]) }));
    for pending in [None, Some((PERSONAL, 0)), Some((SHARED, 0))] {
        for pressed in [true, false] {
            draw(&mut panel, pending, corner, pressed);
        }
        assert_eq!(panel.shown_gold(&frame), None);
        assert_eq!(panel.placement_feedback(), None);
        assert_eq!(panel.take_cursor_place(), None);
    }
    draw(&mut panel, Some((SHARED, 1)), corner, true);
    panel.tabs.set_page(0);
    draw(&mut panel, Some((SHARED, 0)), corner, false);
    assert_eq!(panel.take_cursor_place(), None);
    for pressed in [true, false] {
        draw(&mut panel, Some((SHARED, 0)), corner, pressed);
    }
    assert_eq!(panel.take_cursor_place(), Some(StashCursorPlace { item_id: 82, column: 9, row: 9 }));
    panel.set_server_cursor(None);
    for tab in 2..=4 {
        assert!(panel.tabs.select(tab));
        let slot = &extra.slots(tab)[0];
        for pressed in [true, false] {
            draw(&mut panel, None, center(slot.rect), pressed);
        }
        assert_eq!(panel.take_advanced_click(), None);
        for pressed in [true, false] {
            draw(&mut panel, Some((tab, 0)), center(slot.rect), pressed);
        }
        assert_eq!(panel.take_advanced_click(), Some(AdvancedClick { tab, code: slot.code.clone(), ctrl: true, shift: false }));
        assert_eq!(panel.take_advanced_click(), None);
    }
    panel.tabs.set_caps(StashCaps::default());
    for pressed in [true, false] {
        draw(&mut panel, Some((4, 0)), corner, pressed);
    }
    assert_eq!(panel.tabs.tab(), PERSONAL);
    assert_eq!(panel.take_pickup(), None);
    assert_eq!(panel.hovered_item(), None);
}

#[test]
fn clear_local_selection_drops_stash_carry() {
    let stash_items = [item(10, [1, 1], Location::Bag { column: 0, row: 0 })];
    let stash = Inventory { size: [6, 8], equipment: &[], items: &stash_items };
    let mut panel = StashPanel::default();
    panel.set_open(true);
    assert_eq!(panel.activate_stash(&stash, None, (0, 0)), None);
    assert_eq!(panel.selected_item(&stash), Some(10));
    panel.clear_local_selection();
    assert_eq!(panel.selected_item(&stash), None);
    assert!(!panel.has_selection());
}

#[test]
fn edition_grid_bounds_and_gold_transfer_refusals() {
    // Edition 1 Classic stays 6x4 even if an extended flag is supplied; Edition 2 uses 6x8 or 10x10; Edition 3 uses 10x10.
    assert_eq!(edition_server_grid(Variant::Classic, false), [6, 4]);
    assert_eq!(edition_server_grid(Variant::Classic, true), [6, 4]);
    assert_eq!(edition_server_grid(Variant::Expansion, false), [6, 8]);
    assert_eq!(edition_server_grid(Variant::Expansion, true), [10, 10]);

    let classic_inv = Inventory { size: edition_server_grid(Variant::Classic, true), equipment: &[], items: &[] };
    let rotw_inv = Inventory { size: edition_server_grid(Variant::Expansion, true), equipment: &[], items: &[] };
    let mut panel = StashPanel::default();
    panel.set_open(true);
    let one = item(1, [1, 1], Location::Bag { column: 0, row: 0 });
    assert_eq!(panel.placement_stash(&classic_inv, Some(&one), (5, 3)), Some(Verdict::Accepted));
    assert_eq!(panel.placement_stash(&classic_inv, Some(&one), (6, 3)), None);
    assert_eq!(panel.placement_stash(&classic_inv, Some(&one), (5, 4)), None);
    assert_eq!(panel.placement_stash(&rotw_inv, Some(&one), (9, 9)), Some(Verdict::Accepted));
    assert_eq!(panel.placement_stash(&rotw_inv, Some(&one), (10, 9)), None);
    assert_eq!(panel.placement_stash(&rotw_inv, Some(&one), (9, 10)), None);

    // Gold transfer refusals across personal & shared stash caps, carried caps, zero gold, and withdraw-only tabs.
    assert_eq!(
        gold_transfer_refusal(GoldTransfer::Deposit, Some(1_000), Some(0), Some(10), true),
        Some(GoldTransferRefusal::WithdrawOnly)
    );
    assert_eq!(GoldTransferRefusal::WithdrawOnly.message(), "This stash tab is withdraw-only.");
    assert_eq!(
        gold_transfer_refusal(GoldTransfer::Deposit, Some(0), Some(0), Some(10), false),
        Some(GoldTransferRefusal::NoCarriedGold)
    );
    assert_eq!(
        gold_transfer_refusal(GoldTransfer::Deposit, Some(5_000), Some(2_500_000), Some(99), false),
        Some(GoldTransferRefusal::StashFull)
    );
    assert_eq!(
        gold_transfer_refusal(GoldTransfer::Deposit, Some(5_000), Some(2_499_999), Some(1), false),
        None
    );
    assert_eq!(
        gold_transfer_refusal(GoldTransfer::Withdraw, Some(0), Some(0), Some(10), false),
        Some(GoldTransferRefusal::NoStashGold)
    );
    assert_eq!(
        gold_transfer_refusal(GoldTransfer::Withdraw, Some(100_000), Some(50_000), Some(10), false),
        Some(GoldTransferRefusal::CarriedGoldFull)
    );
    assert_eq!(
        gold_transfer_refusal(GoldTransfer::Withdraw, Some(99_999), Some(50_000), Some(10), true),
        None
    );
    assert_eq!(
        gold_transfer_refusal(GoldTransfer::Deposit, None, Some(100), Some(10), false),
        None
    );
    assert_eq!(
        gold_transfer_refusal(GoldTransfer::Withdraw, Some(10), None, Some(10), false),
        None
    );
}

#[test]
fn custom_server_named_tabs_activate_cleanly_in_authored_tab_bar() {
    use crate::assets::Assets;
    use crate::stash_tabs::{NamedTab, StashCaps, NAMED_TAB_VIEW};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let assets = Assets::synthetic(Profile::default(), vec![crate::search_list::test_support::box_font()], Default::default());
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let tree = serde_json::json!({
        "type": "BankPanel",
        "name": "BankExpansionLayout",
        "fields": {
            "rect": { "x": 0, "y": 0, "width": 1162, "height": 1507 },
            "anchor": { "x": 0.0, "y": 0.0 },
            "backgroundFile": ["bg_personal", "bg_shared", "bg_gems", "bg_mat", "bg_runes"]
        },
        "children": [
            { "type": "ClickCatcherWidget", "name": "click_catcher", "fields": { "rect": { "x": 0, "y": 0, "width": 1162, "height": 1507 } } },
            { "type": "ImageWidget", "name": "background", "fields": { "rect": { "x": 0, "y": 0 }, "filename": "bg_personal" } },
            {
                "type": "TabBarWidget",
                "name": "BankTabs",
                "fields": {
                    "rect": { "x": 82, "y": 146 },
                    "filename": "tabs",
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
            }
        ]
    });
    assets.insert_layout(EXPANSION_FILE, tree.clone());
    let layout = StashLayout::from_tree(&tree, &assets.profile, Variant::Expansion).unwrap();
    let tabs = layout.tabs.as_ref().unwrap();
    let transform = layout.transform([1920., 1080.]);
    let center = |r: LRect| transform.point([r.x + r.w * 0.5, r.y + r.h * 0.5]);
    let items = [item(91, [1, 1], Location::Bag { column: 2, row: 3 })];
    let stash = Inventory { size: [10, 10], equipment: &[], items: &items };
    let frame = StashFrame { stash: &stash, gold_bank: Some(999), carried: None, inventory: None };
    let mut panel = StashPanel::default();
    panel.set_open(true);
    panel.tabs.set_caps(StashCaps { shared_pages: 5, advanced: Some(vec![]), ..Default::default() });
    assert_eq!(panel.tabs.slot_state(tabs, 5, "Relics"), TabState::Disabled);
    assert_eq!(panel.tabs.slot_state(tabs, 6, "Orbs"), TabState::Disabled);

    panel.tabs.set_named_tabs(vec![
        NamedTab { tab: 0, page: 3, w: 10, h: 10, name: "Relics".into(), allow: vec!["thng".into()], deny: vec![] },
        NamedTab { tab: 1, page: 4, w: 10, h: 10, name: "Orbs".into(), allow: vec!["asaa".into()], deny: vec![] },
    ]);
    assert_eq!(panel.tabs.slot_state(tabs, 5, "Relics"), TabState::Inactive);
    assert_eq!(panel.tabs.slot_state(tabs, 6, "Orbs"), TabState::Inactive);

    let mut step = |panel: &mut StashPanel, confirmed, cursor, press: Option<bool>| {
        let input = match press {
            Some(pressed) => Input { cursor, pressed, down: pressed, released: !pressed, ..Default::default() },
            None => Input { cursor, ..Default::default() },
        };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        panel.draw_confirmed(&mut ui, &layout, &frame, confirmed, false, false)
    };
    for pressed in [true, false] {
        assert!(step(&mut panel, Some((PERSONAL, 0)), center(tabs.tab_rect(5)), Some(pressed)).is_none());
    }
    assert_eq!(panel.take_navigation(), Some(TabsEvent::NamedTab(0)));
    assert_eq!(panel.tabs.named_selected_index(), Some(0));
    assert_eq!(panel.tabs.slot_state(tabs, 5, "Relics"), TabState::Active);
    assert_eq!(panel.tabs.slot_state(tabs, 0, "Personal"), TabState::Inactive);

    let cell = center(layout.grid.footprint(2, 3, [1, 1]));
    assert!(step(&mut panel, Some((NAMED_TAB_VIEW, 0)), cell, None).is_none());
    assert_eq!(panel.hovered_item(), Some(91));
    assert_eq!(panel.shown_gold(&frame), None);

    for pressed in [true, false] {
        assert!(step(&mut panel, Some((NAMED_TAB_VIEW, 0)), center(tabs.tab_rect(6)), Some(pressed)).is_none());
    }
    assert_eq!(panel.take_navigation(), Some(TabsEvent::NamedTab(1)));
    assert_eq!(panel.tabs.slot_state(tabs, 6, "Orbs"), TabState::Active);
    assert_eq!(panel.tabs.slot_state(tabs, 5, "Relics"), TabState::Inactive);
}

#[test]
fn classic_seven_tab_bar_suppresses_empty_and_zero_alpha_labels() {
    use crate::assets::{Assets, Sheet, UiMode};
    use crate::draw::{Rect, Tex};
    use crate::inventory_layout::{GridImageLayout, PanelBackground};
    use crate::stash_tabs::{StashCaps, TabsEvent};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let sd_profile = Profile::from_value(parse(r#"{
        "LeftPanelAnchor": { "x": 0.5, "y": 0.5 },
        "ItemCellSize": { "x": 29, "y": 29 }
    }"#).unwrap());
    let base = parse(r#"{
        "type": "BankPanel",
        "name": "BankOriginalLayout",
        "fields": { "rect": { "x": -320, "y": -240, "width": 320, "height": 432 }, "anchor": "$LeftPanelAnchor" },
        "children": [
            { "type": "ClickCatcherWidget", "name": "click_catcher", "fields": { "rect": { "width": 320, "height": 432 } } },
            { "type": "GridImageWidget", "name": "background", "fields": { "filename": "PANEL\\bank", "frames": 4, "rows": 2 } },
            { "type": "ButtonWidget", "name": "gold_withdraw", "fields": { "rect": { "x": 75, "y": 218 }, "filename": "PANEL\\goldcoinbtn", "onClickMessage": "BankPanelMessage:Withdraw" } },
            { "type": "ButtonWidget", "name": "close", "fields": { "rect": { "x": 275, "y": 383 }, "filename": "PANEL\\buysellbtn", "normalFrame": 10, "pressedFrame": 11, "onClickMessage": "BankPanelMessage:Close" } },
            { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 74, "y": 273 }, "cellCount": { "x": 6, "y": 4 }, "cellSize": "$ItemCellSize" } }
        ]
    }"#).unwrap();
    let exp = parse(r#"{
        "basedOn": "BankOriginalLayout.json",
        "type": "BankPanel",
        "name": "BankExpansionLayout",
        "fields": {
            "backgroundFile": ["PANEL\\expandedstash", "PANEL\\additionalstash", "PANEL\\stash_gems", "PANEL\\stash_materials", "PANEL\\stash_runes"]
        },
        "children": [
            { "type": "ClickCatcherWidget", "name": "click_catcher" },
            { "type": "GridImageWidget", "name": "background", "fields": { "filename": "PANEL\\expandedstash" } },
            { "type": "ButtonWidget", "name": "close", "fields": { "rect": { "x": 272, "y": 384 } } },
            {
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
            },
            {
                "type": "Widget",
                "name": "basicstash_container",
                "children": [
                    { "type": "TextBoxWidget", "name": "gold_amount", "fields": { "rect": { "x": 40, "y": 358 } } },
                    { "type": "ButtonWidget", "name": "gold_withdraw", "fields": { "rect": { "x": 15, "y": 357 }, "filename": "PANEL\\goldcoinbtn", "onClickMessage": "BankPanelMessage:Withdraw" } },
                    { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 15, "y": 63 }, "cellCount": { "x": 10, "y": 10 }, "cellSize": "$ItemCellSize" } }
                ]
            }
        ]
    }"#).unwrap();

    let mut assets = Assets::synthetic(Profile::default(), vec![crate::search_list::test_support::box_font()], Default::default());
    assets.profile_sd = sd_profile;
    assets.insert_layout(CLASSIC_SD_FILE, base);
    assets.insert_layout(EXPANSION_SD_FILE, exp.clone());

    let pillarbox = Rect::new(240., 0., 1440., 1080.);
    let mode = UiMode::classic(pillarbox, UiMode::CLASSIC_REF_SIZE);
    let classic = StashLayout::load_for(&assets, Variant::Classic, mode).unwrap();
    assert_eq!(classic.rect, LRect { x: -320., y: -240., w: 320., h: 432. });
    assert_eq!(
        classic.background,
        Some(PanelBackground::Grid(GridImageLayout { at: [0., 0.], sheet: "PANEL\\bank".into(), start_frame: 0, frames: 4, rows: 2 }))
    );

    let layout = StashLayout::load_for(&assets, Variant::Expansion, mode).unwrap();
    assert_eq!(
        layout.background,
        Some(PanelBackground::Grid(GridImageLayout { at: [0., 0.], sheet: "PANEL\\expandedstash".into(), start_frame: 0, frames: 4, rows: 2 }))
    );
    let bar = layout.tabs.as_ref().expect("classic 7-tab bar");
    assert_eq!(bar.labels.len(), 7);
    assert_eq!(bar.tab_rect(6), LRect { x: 6. * 45., y: 0., w: 44., h: 24. });
    assert!(!bar.draws_label(TabState::Active, ""));
    assert!(!bar.draws_label(TabState::Active, "Personal"), "alpha 0 suppresses non-empty labels too");
    assert!(!bar.draws_label(TabState::Inactive, "Shared"));

    let mut bg_sheet = Sheet::solid("expandedstash", 256, 256, 4, [255, 255, 255, 255]);
    bg_sheet.frame_rects = vec![[0, 0, 256, 256], [256, 0, 64, 256], [0, 0, 256, 176], [256, 0, 64, 176]];
    assets.insert_sheet_for(mode, "PANEL\\expandedstash", bg_sheet);
    assets.insert_sheet_for(mode, "PANEL\\additionalstash", Sheet::solid("additionalstash", 160, 216, 4, [255, 255, 255, 255]));
    assets.insert_sheet_for(mode, "PANEL\\stash_tabs", Sheet::solid("stash_tabs", 44, 24, 14, [255, 255, 255, 255]));
    assets.insert_sheet_for(mode, "PANEL\\goldcoinbtn", Sheet::solid("goldcoinbtn", 20, 18, 2, [255, 255, 255, 255]));
    assets.insert_sheet_for(mode, "PANEL\\buysellbtn", Sheet::solid("buysellbtn", 32, 32, 25, [255, 255, 255, 255]));

    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let stash = Inventory { size: [10, 10], equipment: &[], items: &[] };
    let frame = StashFrame { stash: &stash, gold_bank: None, carried: None, inventory: None };
    let mut panel = StashPanel::default();
    panel.set_open(true);
    panel.tabs.set_caps(StashCaps { shared_pages: 3, advanced: Some(vec![]), shared_gold: None, cube: false });

    let transform = layout.transform_in_mode(mode, [1920., 1080.]);
    let gold_center = transform.point([25., 366.]);
    let input = Input { cursor: gold_center, ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
    let bounds = StashPanel::bounds(&ui, &layout);
    assert!((bounds.x - (240. + 80. * 1.8)).abs() < 0.05 && (bounds.w - 320. * 1.8).abs() < 0.05);
    assert_eq!(panel.draw_confirmed(&mut ui, &layout, &frame, Some((PERSONAL, 0)), false, false), None);
    let quads = ui.finish().0.quads;

    let bg_ref = assets.sheet_for(mode, "PANEL\\expandedstash").unwrap();
    let bg_quads: Vec<_> = quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &bg_ref))).collect();
    assert_eq!(bg_quads.len(), 4, "4-tile GridImageWidget draws all 4 tiles");

    let tabs_ref = assets.sheet_for(mode, "PANEL\\stash_tabs").unwrap();
    let tab_quads: Vec<_> = quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &tabs_ref))).collect();
    assert_eq!(tab_quads.len(), 7, "all 7 classic tabs draw");
    assert_eq!(tab_quads[0].src, tabs_ref.frame_uv(7), "tab 0 draws active frame 7");
    assert_eq!(tab_quads[1].src, tabs_ref.frame_uv(1), "tab 1 draws inactive frame 1");

    let glyph_count = quads.iter().filter(|q| matches!(q.tex, Tex::Glyphs)).count();
    assert_eq!(glyph_count, 0, "empty/alpha-0 tab bar emits zero glyph quads");

    // Hovering the 2-frame classic gold button keeps frame 0 rather than clamping to pressed frame 1.
    let gold_ref = assets.sheet_for(mode, "PANEL\\goldcoinbtn").unwrap();
    let gold_quad = quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &gold_ref))).unwrap();
    assert_eq!(gold_quad.src, gold_ref.frame_uv(0));

    // Clicking tab 1 in classic viewport coordinates navigates to Shared.
    let tab1_center = transform.rect(bar.tab_rect(1)).center();
    for pressed in [true, false] {
        let input = Input { cursor: tab1_center, pressed, down: pressed, released: !pressed, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
        let _ = panel.draw_confirmed(&mut ui, &layout, &frame, Some((PERSONAL, 0)), false, false);
    }
    assert_eq!(panel.take_navigation(), Some(TabsEvent::SelectTab(SHARED)));
}

#[test]
fn installed_classic_sd_bank_layouts_and_dc6_sheets() {
    use crate::assets::{GameReader, UiMode};
    use crate::draw::{Rect, Tex};
    use crate::inventory_layout::{GridImageLayout, PanelBackground};
    use crate::stash_tabs::StashTabsLayout;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    let reader = GameReader::new().expect("the installed game files");
    let assets = Assets::load(Box::new(reader)).unwrap();
    let mode = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);

    let classic = StashLayout::load_for(&assets, Variant::Classic, mode).expect("classic bankoriginallayout.json");
    assert_eq!((classic.anchor, classic.rect), ([0.5, 0.5], LRect { x: -320., y: -240., w: 320., h: 432. }));
    assert_eq!(
        classic.background,
        Some(PanelBackground::Grid(GridImageLayout { at: [0., 0.], sheet: "PANEL\\bank".into(), start_frame: 0, frames: 4, rows: 2 }))
    );
    assert_eq!((classic.grid.origin, classic.grid.cells, classic.grid.cell), ([74., 273.], [6, 4], [29., 29.]));
    assert_eq!(classic.grid.gem_socket.as_deref(), Some("PANEL\\gemsocket"));
    assert_eq!(classic.close.as_ref().unwrap().frames(), crate::ui::Frames { normal: 10, pressed: 11, disabled: 10, hovered: 10 });
    assert!(classic.tabs.is_none());

    let exp = StashLayout::load_for(&assets, Variant::Expansion, mode).expect("classic bankexpansionlayout.json");
    assert_eq!((exp.anchor, exp.rect), ([0.5, 0.5], LRect { x: -320., y: -240., w: 320., h: 432. }));
    assert_eq!(
        exp.background,
        Some(PanelBackground::Grid(GridImageLayout { at: [0., 0.], sheet: "PANEL\\expandedstash".into(), start_frame: 0, frames: 4, rows: 2 }))
    );
    assert_eq!((exp.grid.origin, exp.grid.cells, exp.grid.cell), ([15., 63.], [10, 10], [29., 29.]));
    let bar = exp.tabs.as_ref().expect("classic expansion tab bar");
    assert_eq!((bar.sheet.as_str(), bar.tab_size, bar.padding), ("PANEL\\buyselltabs", [79., 24.], [1., 0.]));
    assert_eq!((bar.inactive_frames.as_slice(), bar.active_frames.as_slice()), ([4, 5].as_slice(), [0, 1].as_slice()));

    let tree = inventory_layout::merged(&assets, layout_file_for(Variant::Expansion, mode), 0);
    let extra = StashTabsLayout::from_tree(&tree, assets.profile_for(mode)).expect("classic extra tabs");
    assert_eq!(extra.backgrounds, ["PANEL\\expandedstash", "PANEL\\additionalstash"]);
    assert_eq!(extra.nav_at, [15., 385.]);
    let left = extra.left.as_ref().expect("classic left arrow");
    let right = extra.right.as_ref().expect("classic right arrow");
    assert_eq!(left.frames, crate::ui::Frames { normal: 12, hovered: 12, pressed: 13, disabled: 12 });
    assert_eq!(right.frames, crate::ui::Frames { normal: 14, hovered: 14, pressed: 15, disabled: 14 });
    assert!(extra.advanced_tabs.is_empty(), "retail classic bankexpansionlayout has only Personal & Shared");

    for name in ["PANEL\\bank", "PANEL\\expandedstash", "PANEL\\additionalstash", "PANEL\\goldcoinbtn", "PANEL\\buysellbtn", "PANEL\\buyselltabs"] {
        assert!(assets.sheet_for(mode, name).is_some(), "installed classic DC6 {name}");
    }

    // Draw & hit-test an item using a real classic DC6 item icon in pillarbox Classic mode.
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let axe_icon = "data/global/items/invhax.dc6";
    let axe_sheet = assets.item_icon_for(mode, axe_icon).expect("installed classic invhax.dc6");
    let items = [Item { id: 77, label: "Hand Axe", size: [1, 3], location: Location::Bag { column: 2, row: 1 }, icon: Some(axe_icon) }];
    let stash = Inventory { size: [10, 10], equipment: &[], items: &items };
    let frame = StashFrame { stash: &stash, gold_bank: Some(12345), carried: None, inventory: None };
    let mut panel = StashPanel::default();
    panel.set_open(true);
    let transform = exp.transform_in_mode(mode, [1920., 1080.]);
    let item_center = transform.rect(exp.grid.footprint(2, 1, [1, 3])).center();
    let input = Input { cursor: item_center, ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
    assert_eq!(panel.draw(&mut ui, &exp, &frame), None);
    let quads = ui.finish().0.quads;
    assert_eq!(panel.hovered_item(), Some(77));
    assert!(quads.iter().any(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &axe_sheet))));
    let bg_sheet = assets.sheet_for(mode, "PANEL\\expandedstash").unwrap();
    assert_eq!(quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &bg_sheet))).count(), 4);
}

#[test]
fn classic_grid_icon_centering_4frame_button_hover_and_tab_tooltip_scale() {
    use crate::assets::{GameReader, Sheet, UiMode};
    use crate::draw::{Rect, Tex};
    use crate::stash_tabs::StashCaps;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    d2r_assets::gamefiles::require();
    let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
    let mode = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);
    let exp = StashLayout::load_for(&assets, Variant::Expansion, mode).expect("classic bankexpansionlayout.json");
    let transform = exp.transform_in_mode(mode, [1920., 1080.]);
    let s = transform.scale();

    assets.insert_sheet_for(mode, "PANEL\\goldcoinbtn", Sheet::solid("goldcoinbtn4", 20, 18, 4, [255, 255, 255, 255]));
    assets.insert_sheet_for(mode, "test_28x28", Sheet::solid("test_28x28", 28, 28, 1, [255, 255, 255, 255]));
    assets.insert_sheet_for(mode, "test_28x56", Sheet::solid("test_28x56", 28, 56, 1, [255, 255, 255, 255]));

    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let items = [
        Item { id: 1, label: "Gem", size: [1, 1], location: Location::Bag { column: 0, row: 0 }, icon: Some("test_28x28") },
        Item { id: 2, label: "Tall", size: [1, 1], location: Location::Bag { column: 1, row: 0 }, icon: Some("test_28x56") },
    ];
    let stash = Inventory { size: [10, 10], equipment: &[], items: &items };
    let frame = StashFrame { stash: &stash, gold_bank: Some(100), carried: None, inventory: None };
    let mut panel = StashPanel::default();
    panel.set_open(true);
    panel.tabs.set_caps(StashCaps::default());

    let withdraw = exp.withdraw.as_ref().expect("classic withdraw button");
    let gold_center = transform.point([withdraw.at[0] + 10., withdraw.at[1] + 9.]);
    let hover_gold = Input { cursor: gold_center, ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &hover_gold, &mut state, 1920, 1080).with_mode(mode);
    assert_eq!(panel.draw(&mut ui, &exp, &frame), None);
    let quads = ui.finish().0.quads;

    let gold_sheet = assets.sheet_for(mode, "PANEL\\goldcoinbtn").unwrap();
    let gold_quad = quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(sh) if std::sync::Arc::ptr_eq(sh, &gold_sheet))).unwrap();
    assert_eq!(gold_quad.src, gold_sheet.frame_uv(0), "4-frame classic button without hoveredFrame stays on normalFrame");

    let cell0 = transform.rect(exp.grid.footprint(0, 0, [1, 1]));
    let gem_sheet = assets.sheet_for(mode, "test_28x28").unwrap();
    let gem_quad = quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(sh) if std::sync::Arc::ptr_eq(sh, &gem_sheet))).unwrap();
    assert!((gem_quad.dst[0] - (cell0.x + 0.5 * s)).abs() < 0.05 && (gem_quad.dst[1] - (cell0.y + 0.5 * s)).abs() < 0.05);
    assert!((gem_quad.dst[2] - 28. * s).abs() < 0.05 && (gem_quad.dst[3] - 28. * s).abs() < 0.05);

    let cell1 = transform.rect(exp.grid.footprint(1, 0, [1, 1]));
    let tall_sheet = assets.sheet_for(mode, "test_28x56").unwrap();
    let tall_quad = quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(sh) if std::sync::Arc::ptr_eq(sh, &tall_sheet))).unwrap();
    assert!((tall_quad.dst[3] - cell1.h).abs() < 0.05 && (tall_quad.dst[2] - cell1.h * 0.5).abs() < 0.05);
    assert!((tall_quad.dst[0] - (cell1.x + (cell1.w - tall_quad.dst[2]) * 0.5)).abs() < 0.05);

    let bar = exp.tabs.as_ref().expect("classic tab bar");
    let tab1_center = transform.rect(bar.tab_rect(1)).center();
    let hover_tab = Input { cursor: tab1_center, ..Default::default() };
    let mut tip_state = UiState::default();
    let mut tip_ui = Ui::new(&assets, &mut fonts, &hover_tab, &mut tip_state, 1920, 1080).with_mode(mode);
    assert_eq!(panel.draw(&mut tip_ui, &exp, &frame), None);
    let tip_box = tip_ui.top.quads.iter().find(|q| matches!(q.tex, Tex::White)).expect("classic disabled-tab tooltip");
    assert!(tip_box.dst[3] > 10. && tip_box.dst[3] < 60., "classic tab tooltip height {} stays scaled to classic proportions", tip_box.dst[3]);
}
