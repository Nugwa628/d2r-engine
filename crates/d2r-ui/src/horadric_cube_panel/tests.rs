use super::*;
use crate::inventory::EquipmentSlot;
use crate::inventory_layout::body_loc;
use crate::jsonc::{parse, Profile};

/// Tiny synthetic profile: only the names the synthetic layout uses (not installed values).
fn profile() -> Profile {
    Profile::from_value(parse(r#"{
        "PanelRect": { "x": 10, "y": -20, "width": 300, "height": 400 },
        "PanelAnchor": { "x": 0.0, "y": 0.5 },
        "Cell": { "x": 10, "y": 10 },
    }"#).unwrap())
}

/// Synthetic layout of the installed file's shape (names and widget types; positions and sizes are authored).
const LAYOUT: &str = r#"{
    "type": "HoradricCubePanel", "name": "Cube", "fields": { "rect": "$PanelRect", "anchor": "$PanelAnchor" },
    "children": [
        { "type": "ClickCatcherWidget", "name": "click_catcher", "fields": { "rect": { "x": 1, "y": 2, "width": 30, "height": 40 } } },
        { "type": "ImageWidget", "name": "background", "fields": { "filename": "CubeArt" } },
        { "type": "ImageWidget", "name": "LeftHinge", "fields": { "rect": { "x": -5, "y": 7 }, "filename": "Hinge" } },
        { "type": "TextBoxWidget", "name": "title", "fields": { "rect": { "x": 3, "y": 4, "width": 50, "height": 6 }, "text": "@box" } },
        { "type": "ButtonWidget", "name": "convert", "fields": { "rect": { "x": 52, "y": 96 }, "filename": "Transmute", "hoveredFrame": 2,
            "tooltipString": "@strUiMenu2", "onClickMessage": "HoradricCubePanelMessage:Convert" } },
        { "type": "ButtonWidget", "name": "close", "fields": { "rect": { "x": 7, "y": 8 }, "filename": "X", "onClickMessage": "HoradricCubePanelMessage:Close" } },
        { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 43, "y": 53 }, "cellCount": { "x": 3, "y": 4 }, "cellSize": "$Cell",
            "gemSocketFilename": "Socket" },
            "children": [ { "type": "AnimatedImageWidget", "name": "chronicleFlourish", "fields": { "filename": "Chronicle" } } ] },
        { "type": "AnimatedImageWidget", "name": "flourish", "fields": { "rect": { "x": 18, "y": 20, "scale": 2 }, "filename": "Flourish",
            "blendMode": "black", "fps": 14, "playing": false, "loop": false } },
    ]
}"#;

/// The synthetic layout through the product path (`CubeLayout::load`).
fn layout() -> CubeLayout {
    let assets = Assets::synthetic(profile(), Vec::new(), Default::default());
    assets.insert_layout(LAYOUT_FILE, parse(LAYOUT).unwrap());
    CubeLayout::load(&assets).unwrap()
}

fn item(id: u32, size: [u8; 2], location: Location) -> Item<'static> {
    Item { id, label: "item", size, location, icon: None }
}

const SLOTS: [EquipmentSlot<'static>; 1] = [EquipmentSlot { id: body_loc::HEAD, label: "head" }];

#[test]
fn synthetic_layout_reads_the_cube_widgets() {
    let l = layout();
    assert_eq!((l.anchor, l.rect), ([0.0, 0.5], LRect { x: 10., y: -20., w: 300., h: 400. }));
    assert_eq!(l.click_catcher, LRect { x: 1., y: 2., w: 30., h: 40. });
    assert_eq!(l.grid, GridLayout { origin: [43., 53.], cells: [3, 4], cell: [10., 10.], scale: 1., gem_socket: Some("Socket".into()) });
    assert_eq!((l.background.as_ref().unwrap().sheet(), l.hinge.as_ref().unwrap().at), ("CubeArt", [-5., 7.]));
    assert_eq!(l.title.as_ref().unwrap().text, "@box");
    let t = l.transmute.as_ref().unwrap();
    assert_eq!((t.at, t.hovered_frame, t.tooltip.as_str(), t.message.as_str()), ([52., 96.], 2, "@strUiMenu2", "HoradricCubePanelMessage:Convert"));
    assert_eq!(l.close.as_ref().unwrap().message, "HoradricCubePanelMessage:Close");
    let f = l.flourish.as_ref().unwrap();
    assert_eq!(*f, FlourishLayout { at: [18., 20.], scale: 2., sheet: "Flourish".into(), fps: 14., looped: false, playing: false });
    // the art grid and the server grid agree (both 3 x 4)
    assert_eq!(usable_cells(&l, &Inventory { size: SERVER_GRID, equipment: &[], items: &[] }), [3, 4]);
    assert_eq!(usable_cells(&l, &Inventory { size: [2, 2], equipment: &[], items: &[] }), [2, 2], "capped at a smaller server grid");
    // not a cube panel
    let assets = Assets::synthetic(profile(), Vec::new(), Default::default());
    assets.insert_layout(LAYOUT_FILE, parse(r#"{ "type": "BankPanel" }"#).unwrap());
    assert!(CubeLayout::load(&assets).is_err());
}

/// Installed files (skipped without them): the HD cube layout through the product path, its sprites and strings.
/// Values: frozen host 3.3.93847.
#[test]
fn installed_cube_layout() {
    use crate::assets::GameReader;
    let reader = GameReader::new().expect("the installed game files");
    let assets = Assets::load(Box::new(reader)).unwrap();
    let l = CubeLayout::load(&assets).unwrap();
    assert_eq!((l.anchor, l.rect), ([0.0, 0.397], LRect { x: 236., y: -651., w: 1162., h: 1507. }));
    assert_eq!(l.background.as_ref().unwrap().sheet(), "PANEL\\Horadric_Cube\\HoradricCube_BG");
    assert_eq!(l.title.as_ref().unwrap().text, "@box");
    assert_eq!((l.grid.origin, l.grid.cells, l.grid.cell), ([431., 534.], [3, 4], [98., 98.]));
    assert_eq!(l.grid.gem_socket.as_deref(), Some("PANEL\\gemsocket"));
    let t = l.transmute.as_ref().unwrap();
    assert_eq!((t.at, t.sheet.as_str(), t.hovered_frame), ([520., 969.], "PANEL\\Horadric_Cube\\TransmuteButton", 2));
    assert_eq!((t.tooltip.as_str(), t.message.as_str()), ("@strUiMenu2", "HoradricCubePanelMessage:Convert"));
    let c = l.close.as_ref().unwrap();
    assert_eq!((c.at, c.message.as_str(), c.sound.as_deref()), ([1075., 9.], "HoradricCubePanelMessage:Close", Some("cursor_close_window_hd")));
    let f = l.flourish.as_ref().unwrap();
    assert_eq!((f.at, f.scale, f.sheet.as_str(), f.fps, f.looped, f.playing), ([180., 204.], 2., "PANEL\\Horadric_Cube\\Flourish", 14., false, false));
    assert_eq!(usable_cells(&l, &Inventory { size: SERVER_GRID, equipment: &[], items: &[] }), SERVER_GRID);
    let images = l.background.iter().map(|b| b.sheet()).chain(l.hinge.iter().map(|i| i.sheet.as_str()));
    let buttons = [&l.transmute, &l.close].into_iter().flatten().map(|b| b.sheet.as_str());
    for s in images.chain(buttons).chain([f.sheet.as_str()]) {
        assert!(assets.sheet(s).is_some(), "installed sprite {s}");
    }
    // `box` is an item name (installed `item-names.json`, "Horadric Cube"); `strUiMenu2` / `strClose` are in `ui.json`.
    for key in ["box", "strUiMenu2", "strClose"] {
        assert!(assets.strings.get(key).is_some_and(|t| !t.is_empty()), "installed string {key}");
    }
}

#[test]
fn cube_moves_are_requests_and_change_nothing() {
    // PLACEHOLDER state for this fixture only: a 1 x 2 item and a 1 x 1 item in the 3 x 4 cube.
    let cube_items = [item(10, [1, 2], Location::Bag { column: 0, row: 0 }), item(11, [1, 1], Location::Bag { column: 2, row: 3 })];
    let cube = Inventory { size: SERVER_GRID, equipment: &[], items: &cube_items };
    let mut panel = CubePanel::default();
    assert_eq!(panel.activate_cube(&cube, None, (0, 1)), None, "closed panel");
    assert_eq!(panel.selected_item(&cube), None);
    panel.set_open(true);
    assert_eq!(panel.activate_cube(&cube, None, (0, 1)), None, "a click on the item's lower cell picks it");
    assert_eq!((panel.selected_item(&cube), panel.carrying(&cube)), (Some(10), true));
    assert_eq!(panel.activate_cube(&cube, None, (2, 2)), None, "the footprint would cover item 11");
    assert_eq!(panel.activate_cube(&cube, None, (1, 3)), None, "the footprint would leave the grid");
    assert_eq!(panel.activate_cube(&cube, None, (3, 0)), None, "outside the server grid");
    assert_eq!(
        panel.activate_cube(&cube, None, (1, 1)),
        Some(CubeMove { item_id: 10, from: CubePlace::Cube { column: 0, row: 0 }, to: CubePlace::Cube { column: 1, row: 1 } })
    );
    assert_eq!(cube_items[0].location, Location::Bag { column: 0, row: 0 }, "nothing moved locally");
    assert_eq!(panel.activate_cube(&cube, None, (0, 0)), None, "back to its own place drops the selection");
    assert_eq!(panel.selected_item(&cube), None);
    // the published cube moved the item: the stale selection is dropped
    panel.activate_cube(&cube, None, (2, 3));
    let moved = [cube_items[0], item(11, [1, 1], Location::Bag { column: 1, row: 0 })];
    assert_eq!(panel.selected_item(&Inventory { size: SERVER_GRID, equipment: &[], items: &moved }), None);
    panel.set_open(false);
    assert!(!panel.carrying(&cube));
}

#[test]
fn items_cross_between_inventory_and_cube() {
    // PLACEHOLDER state for this fixture only.
    let cube_items = [item(10, [1, 1], Location::Bag { column: 0, row: 0 })];
    let cube = Inventory { size: SERVER_GRID, equipment: &[], items: &cube_items };
    let bag_items = [item(20, [2, 2], Location::Bag { column: 0, row: 0 }), item(21, [2, 2], Location::Equipment(body_loc::HEAD))];
    let bag = Inventory { size: [10, 4], equipment: &SLOTS, items: &bag_items };
    let mut panel = CubePanel::default();
    panel.set_open(true);
    // inventory -> cube: the inventory panel carries item 20 (2 x 2)
    let carried = bag_items[0];
    assert_eq!(panel.placement_cube(&cube, Some(&carried), (0, 0)), Some(Verdict::Rejected), "overlaps item 10");
    assert_eq!(panel.activate_cube(&cube, Some(&carried), (2, 0)), None, "leaves the 3-wide grid");
    assert_eq!(
        panel.activate_cube(&cube, Some(&carried), (1, 2)),
        Some(CubeMove { item_id: 20, from: CubePlace::Inventory(Location::Bag { column: 0, row: 0 }), to: CubePlace::Cube { column: 1, row: 2 } })
    );
    assert_eq!(panel.selected_item(&cube), None, "a carried inventory item never picks a cube item");
    // cube -> inventory: the cube carries item 10
    panel.activate_cube(&cube, None, (0, 0));
    assert_eq!(panel.activate_inventory(&cube, &bag, Location::Bag { column: 1, row: 1 }), None, "overlaps item 20");
    assert_eq!(panel.activate_inventory(&cube, &bag, Location::Equipment(body_loc::HEAD)), None, "occupied slot");
    assert_eq!(
        panel.activate_inventory(&cube, &bag, Location::Bag { column: 9, row: 3 }),
        Some(CubeMove { item_id: 10, from: CubePlace::Cube { column: 0, row: 0 }, to: CubePlace::Inventory(Location::Bag { column: 9, row: 3 }) })
    );
}

#[test]
fn a_server_cursor_item_asks_for_page_3_once() {
    // PLACEHOLDER state for this fixture only.
    let cube_items = [item(10, [1, 2], Location::Bag { column: 0, row: 0 }), item(11, [1, 1], Location::Bag { column: 2, row: 3 })];
    let cube = Inventory { size: SERVER_GRID, equipment: &[], items: &cube_items };
    let mut panel = CubePanel::default();
    panel.set_open(true);
    panel.activate_cube(&cube, None, (0, 0));
    assert!(panel.carrying(&cube));
    let cursor = ServerCursor { id: 50, size: Some([1, 1]) };
    panel.set_server_cursor(Some(cursor));
    assert_eq!((panel.selected_item(&cube), panel.carrying(&cube)), (None, false), "one cursor: the local carry is dropped");
    assert_eq!(panel.placement_cube(&cube, None, (1, 0)), Some(Verdict::Accepted));
    assert_eq!(panel.placement_cube(&cube, None, (2, 3)), Some(Verdict::Swap), "one cube item under it");
    assert_eq!(panel.activate_cube(&cube, None, (2, 3)), None);
    assert_eq!(panel.selected_item(&cube), None, "no pick while the server holds a cursor item");
    assert_eq!(panel.take_cursor_place(), Some(CubeCursorPlace { item_id: 50, column: 2, row: 3 }));
    assert_eq!(panel.take_cursor_place(), None);
    assert_eq!(panel.activate_cube(&cube, None, (3, 0)), None, "outside the server grid");
    assert_eq!(panel.take_cursor_place(), None);
    // a cleared server cursor or a close drops an untaken request
    panel.activate_cube(&cube, None, (1, 0));
    panel.set_server_cursor(None);
    assert_eq!(panel.take_cursor_place(), None);
    panel.set_server_cursor(Some(cursor));
    panel.activate_cube(&cube, None, (1, 0));
    panel.set_open(false);
    assert_eq!(panel.take_cursor_place(), None);
}

#[test]
fn a_display_only_cube_requests_nothing() {
    // PLACEHOLDER state for this fixture only.
    let cube_items = [item(10, [1, 1], Location::Bag { column: 0, row: 0 })];
    let cube = Inventory { size: SERVER_GRID, equipment: &[], items: &cube_items };
    let bag_items = [item(20, [1, 1], Location::Bag { column: 0, row: 0 })];
    let bag = Inventory { size: [10, 4], equipment: &SLOTS, items: &bag_items };
    let mut panel = CubePanel::default();
    assert!(panel.requests(), "on by default");
    panel.set_open(true);
    panel.activate_cube(&cube, None, (0, 0));
    panel.set_server_cursor(Some(ServerCursor { id: 50, size: Some([1, 1]) }));
    panel.activate_cube(&cube, None, (1, 0));
    panel.set_requests(false);
    assert_eq!(panel.take_cursor_place(), None, "turning requests off drops a waiting cursor place");
    panel.set_server_cursor(None);
    assert!(!panel.requests());
    assert_eq!(panel.activate_cube(&cube, None, (0, 0)), None);
    assert_eq!(panel.selected_item(&cube), None, "no pick");
    let carried = bag_items[0];
    assert_eq!(panel.placement_cube(&cube, Some(&carried), (1, 0)), None, "no verdict");
    assert_eq!(panel.activate_cube(&cube, Some(&carried), (1, 0)), None, "no inventory -> cube move");
    assert_eq!(panel.activate_inventory(&cube, &bag, Location::Bag { column: 9, row: 3 }), None);
    panel.set_server_cursor(Some(ServerCursor { id: 50, size: Some([1, 1]) }));
    panel.activate_cube(&cube, None, (1, 0));
    assert_eq!(panel.take_cursor_place(), None, "no page 3 place");
    panel.set_transmute_ready(true);
    assert_eq!(panel.activate_transmute(), Some(CubeEvent::Transmute), "the buttons are not gated by this switch");
    assert_eq!(panel.activate_close(), Some(CubeEvent::Close));
}

#[test]
fn transmute_is_reported_only_while_the_host_arms_it() {
    let mut panel = CubePanel::default();
    assert_eq!(panel.activate_transmute(), None, "closed");
    panel.set_transmute_ready(true);
    assert!(!panel.transmute_ready(), "arming a closed panel is ignored");
    panel.set_open(true);
    assert_eq!(panel.activate_transmute(), None, "open but not armed: a panel opened without a confirmed server open");
    panel.set_transmute_ready(true);
    panel.block_input(true);
    assert_eq!(panel.activate_transmute(), None, "a modal takes the input");
    panel.block_input(false);
    assert_eq!(panel.activate_transmute(), Some(CubeEvent::Transmute));
    assert_eq!(panel.activate_transmute(), None, "one report per arming");
    panel.set_transmute_ready(true);
    assert_eq!(panel.activate_close(), Some(CubeEvent::Close));
    assert!(!panel.is_open() && !panel.transmute_ready(), "the close disarms");
    assert_eq!(panel.activate_close(), None, "already closed");
    assert_eq!(panel.activate_transmute(), None);
}

/// Installed files (skipped without them): clicks on the real Transmute and close buttons report through `draw`
/// only as the module allows.
#[test]
fn installed_buttons_report_transmute_only_when_armed() {
    use crate::assets::GameReader;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState, LAYOUT_HEIGHT};
    let reader = GameReader::new().expect("the installed game files");
    let assets = Assets::load(Box::new(reader)).unwrap();
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let (w, h) = (1920, 1080);
    let scale = h as f32 / LAYOUT_HEIGHT;
    let layout = CubeLayout::load(&assets).unwrap();
    let cube = Inventory { size: SERVER_GRID, equipment: &[], items: &[] };
    let frame = CubeFrame { cube: &cube, carried: None, inventory: None };
    let origin = [layout.anchor[0] * w as f32 + layout.rect.x * scale, layout.anchor[1] * h as f32 + layout.rect.y * scale];
    // a point 10 layout units inside each button's top-left corner
    let inside = |at: [f32; 2]| [origin[0] + (at[0] + 10.) * scale, origin[1] + (at[1] + 10.) * scale];
    let mut click = |panel: &mut CubePanel, cursor: [f32; 2]| {
        let mut out = None;
        for input in [Input { cursor, down: true, pressed: true, ..Default::default() }, Input { cursor, released: true, ..Default::default() }] {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h);
            out = out.or(panel.draw(&mut ui, &layout, &frame));
        }
        out
    };
    let convert = inside(layout.transmute.as_ref().unwrap().at);
    let mut panel = CubePanel::default();
    panel.set_open(true);
    assert_eq!(click(&mut panel, convert), None, "not armed");
    panel.set_transmute_ready(true);
    assert_eq!(click(&mut panel, convert), Some(CubeEvent::Transmute));
    assert!(!panel.transmute_ready());
    assert_eq!(click(&mut panel, inside(layout.close.as_ref().unwrap().at)), Some(CubeEvent::Close));
    assert!(!panel.is_open());
}

#[test]
fn installed_cube_carry_and_feedback_stay_above_both_inventory_variants() {
    use crate::{assets::GameReader, draw::Tex, inventory::{InventoryPanel, PanelFrame},
        inventory_layout::Variant, text::Fonts, ui::{Input, UiState}};

    let reader = GameReader::new().expect("the installed game files");
    let assets = Assets::load(Box::new(reader)).unwrap();
    let layout = CubeLayout::load(&assets).unwrap();
    let mut fonts = Fonts::new(&assets).unwrap();
    let potion = "items/misc/potion/lesser_healing_potion";
    let potion_sheet = assets.sheet(potion).unwrap();
    let items = [Item { icon: Some(potion), ..item(10, [1, 1], Location::Bag { column: 0, row: 0 }) }];
    let cube = Inventory { size: SERVER_GRID, equipment: &[], items: &items };
    let style = FeedbackStyle { accepted: [0., 1., 0., 0.35], swap: [0., 0., 1., 0.35], rejected: [1., 0., 0., 0.35] };
    for variant in [Variant::Classic, Variant::Expansion] {
        let bag_layout = InventoryLayout::load(&assets, variant).unwrap();
        let backdrop = assets.sheet(bag_layout.background.as_ref().unwrap().sheet()).unwrap();
        let bag = Inventory { size: bag_layout.grid.cells, equipment: &[], items: &[] };
        let cube_frame = CubeFrame { cube: &cube, carried: None, inventory: Some((&bag_layout, &bag)) };
        let bag_frame = PanelFrame { inventory: &bag, gold: None, weapon_set: None };
        let mut panel = CubePanel::default();
        panel.set_open(true);
        panel.set_feedback_style(Some(style));
        assert_eq!(panel.activate_cube(&cube, None, (0, 0)), None);
        assert_eq!(panel.selected_item(&cube), Some(10));
        let mut inventory = InventoryPanel::default();
        inventory.set_open(true);
        inventory.block_input(true); // same gate as the client while a Cube item is carried
        let mut state = UiState::default();
        let scale = 0.5;
        let [width, height] = [1920, 1080];
        let cell = bag_layout.grid.footprint(1, 1, [1, 1]);
        let x = bag_layout.anchor[0] * width as f32 + bag_layout.rect.x * scale;
        let y = bag_layout.anchor[1] * height as f32 + bag_layout.rect.y * scale;
        let target = Rect::new(
            x + cell.x * scale, y + cell.y * scale, cell.w * scale, cell.h * scale,
        );
        let cursor = target.center();
        let mut draw = |panel: &mut CubePanel, input: Input| {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, width, height);
            let event = panel.draw(&mut ui, &layout, &cube_frame);
            assert_eq!(inventory.draw(&mut ui, &bag_layout, &bag_frame), None);
            (event, ui.finish().0)
        };
        let same_sheet = |q: &crate::draw::Quad, sheet: &crate::assets::SheetRef| {
            matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, sheet))
        };
        let (event, list) = draw(&mut panel, Input { cursor, ..Default::default() });
        assert_eq!(event, None);
        let bag_at = list.quads.iter().position(|q| same_sheet(q, &backdrop)).unwrap();
        let feedback_at = list.quads.iter().position(|q| matches!(q.tex, Tex::White)
            && q.tint == style.accepted && q.dst == target.arr()).unwrap();
        let cursor_at = list.quads.iter().position(|q| same_sheet(q, &potion_sheet)).unwrap();
        assert!(bag_at < feedback_at && feedback_at < cursor_at, "{variant:?}");
        assert!(list.quads[cursor_at].dst.into_iter().zip(target.arr()).all(|(actual, expected)| (actual - expected).abs() < 0.001));
        assert_eq!(list.quads.iter().filter(|q| same_sheet(q, &potion_sheet)).count(), 1);

        assert_eq!(draw(&mut panel, Input { cursor, pressed: true, down: true, ..Default::default() }).0, None);
        let event = draw(&mut panel, Input { cursor, released: true, ..Default::default() }).0;
        assert_eq!(event, Some(CubeEvent::Move(CubeMove {
            item_id: 10, from: CubePlace::Cube { column: 0, row: 0 },
            to: CubePlace::Inventory(Location::Bag { column: 1, row: 1 }),
        })));
        assert_eq!(items[0].location, Location::Bag { column: 0, row: 0 });

        panel.block_input(true);
        let (_, list) = draw(&mut panel, Input { cursor, ..Default::default() });
        assert!(panel.placement_feedback().is_none());
        let bag_at = list.quads.iter().position(|q| same_sheet(q, &backdrop)).unwrap();
        let cursor_at = list.quads.iter().position(|q| same_sheet(q, &potion_sheet)).unwrap();
        assert!(cursor_at < bag_at, "a blocked Cube retains the normal layer");

        panel.block_input(false);
        panel.set_server_cursor(Some(ServerCursor { id: 20, size: Some([1, 1]) }));
        let (_, list) = draw(&mut panel, Input { cursor, ..Default::default() });
        assert!(!panel.carrying(&cube));
        let item_quads: Vec<_> = list.quads.iter().filter(|q| same_sheet(q, &potion_sheet)).collect();
        assert_eq!(item_quads.len(), 1);
        assert!(item_quads[0].dst[0] < target.x, "only the Cube cell item remains");
    }
}

#[test]
fn clear_local_selection_and_transmute_guards_when_carrying() {
    let cube_items = [item(10, [1, 1], Location::Bag { column: 0, row: 0 })];
    let cube = Inventory { size: SERVER_GRID, equipment: &[], items: &cube_items };
    let mut panel = CubePanel::default();
    panel.set_open(true);
    panel.set_transmute_ready(true);
    assert_eq!(panel.activate_cube(&cube, None, (0, 0)), None);
    assert_eq!(panel.selected_item(&cube), Some(10));
    panel.clear_local_selection();
    assert_eq!(panel.selected_item(&cube), None);
    assert!(panel.is_open() && panel.transmute_ready(), "clearing selection keeps cube open and armed");
    panel.set_server_cursor(Some(ServerCursor { id: 50, size: Some([1, 1]) }));
    panel.activate_cube(&cube, None, (1, 1));
    panel.clear_local_selection();
    assert_eq!(panel.take_cursor_place(), None);
}

#[test]
fn the_vanilla_cube_default_is_3_by_4_and_extended_is_published_by_the_server() {
    assert_eq!((SERVER_GRID, GridDims::CUBE.cells()), ([3, 4], [3, 4]));
    let l = layout();
    let vanilla = Inventory { size: SERVER_GRID, equipment: &[], items: &[] };
    let extended = Inventory { size: GridDims::new(10, 8).cells(), equipment: &[], items: &[] };
    assert_eq!((vanilla.dims(), extended.dims()), (GridDims::CUBE, GridDims::new(10, 8)));
    assert_eq!(usable_cells(&l, &vanilla), [3, 4]);
    assert_eq!(usable_cells(&l, &extended), [10, 8], "the served grid is not capped at the 3 x 4 art grid");
}

#[test]
fn the_cube_panel_and_click_catcher_grow_with_the_served_grid() {
    let l = layout();
    assert_eq!(l.rect_for(GridDims::CUBE), l.rect);
    assert_eq!(l.catcher_for(GridDims::CUBE), l.click_catcher);
    // art 3 x 4 at cell 10: 7 more columns and 4 more rows
    assert_eq!(l.catcher_for(GridDims::new(10, 8)), LRect { x: 1., y: 2., w: 30. + 70., h: 40. + 40. });
    assert_eq!(l.rect_for(GridDims::new(10, 8)), LRect { x: 10., y: -20., w: 300. + 70., h: 400. + 40. });
    assert_eq!(l.catcher_for(GridDims::new(2, 2)), l.click_catcher, "a smaller grid never shrinks it");
}

#[test]
fn extended_cube_places_and_rejects_by_the_served_10_by_8_grid() {
    // PLACEHOLDER state for this fixture only: items spread over the 10 x 8 cube.
    let cube_items = [
        item(10, [1, 2], Location::Bag { column: 0, row: 0 }),
        item(11, [2, 2], Location::Bag { column: 8, row: 6 }),
        item(12, [1, 1], Location::Bag { column: 5, row: 4 }),
    ];
    let cube = Inventory { size: [10, 8], equipment: &[], items: &cube_items };
    let mut panel = CubePanel::default();
    panel.set_open(true);
    // a click on a cell beyond the vanilla 3 x 4 picks the item there
    assert_eq!(panel.activate_cube(&cube, None, (9, 7)), None);
    assert_eq!((panel.selected_item(&cube), panel.carrying(&cube)), (Some(11), true));
    assert_eq!(panel.placement_cube(&cube, None, (6, 4)), Some(Verdict::Accepted), "free cells right of the old grid");
    assert_eq!(panel.placement_cube(&cube, None, (5, 3)), Some(Verdict::Rejected), "2 x 2 over item 12");
    assert_eq!(panel.placement_cube(&cube, None, (9, 6)), Some(Verdict::Rejected), "2 x 2 leaves column 10");
    assert_eq!(panel.placement_cube(&cube, None, (8, 7)), Some(Verdict::Rejected), "2 x 2 leaves row 8");
    assert_eq!(panel.activate_cube(&cube, None, (10, 0)), None, "outside the served grid");
    assert_eq!(panel.activate_cube(&cube, None, (0, 8)), None, "outside the served grid");
    assert_eq!(
        panel.activate_cube(&cube, None, (7, 2)),
        Some(CubeMove { item_id: 11, from: CubePlace::Cube { column: 8, row: 6 }, to: CubePlace::Cube { column: 7, row: 2 } })
    );
}

#[test]
fn vanilla_cube_keeps_rejecting_cells_outside_3_by_4() {
    let cube_items = [item(10, [1, 1], Location::Bag { column: 2, row: 3 })];
    let cube = Inventory { size: SERVER_GRID, equipment: &[], items: &cube_items };
    let mut panel = CubePanel::default();
    panel.set_open(true);
    assert_eq!(panel.activate_cube(&cube, None, (2, 3)), None);
    assert_eq!(panel.placement_cube(&cube, None, (2, 3)), Some(Verdict::Accepted), "its own cell");
    assert_eq!(panel.placement_cube(&cube, None, (3, 0)), None, "column 3 is outside 3 x 4");
    assert_eq!(panel.placement_cube(&cube, None, (0, 4)), None, "row 4 is outside 3 x 4");
    assert_eq!(panel.placement_cube(&cube, None, (2, 3)), Some(Verdict::Accepted));
    assert_eq!(panel.placement_cube(&cube, None, (0, 0)), Some(Verdict::Accepted));
}

#[test]
fn a_carried_cube_item_lands_in_the_extended_backpack_rows() {
    // PLACEHOLDER state for this fixture only.
    let cube_items = [item(10, [1, 1], Location::Bag { column: 9, row: 7 })];
    let cube = Inventory { size: [10, 8], equipment: &[], items: &cube_items };
    let bag_items = [item(20, [2, 2], Location::Bag { column: 0, row: 4 })];
    let bag = Inventory { size: [10, 6], equipment: &SLOTS, items: &bag_items };
    let mut panel = CubePanel::default();
    panel.set_open(true);
    panel.activate_cube(&cube, None, (9, 7));
    assert_eq!(panel.activate_inventory(&cube, &bag, Location::Bag { column: 1, row: 5 }), None, "overlaps item 20");
    assert_eq!(
        panel.activate_inventory(&cube, &bag, Location::Bag { column: 9, row: 5 }),
        Some(CubeMove { item_id: 10, from: CubePlace::Cube { column: 9, row: 7 }, to: CubePlace::Inventory(Location::Bag { column: 9, row: 5 }) })
    );
}

#[test]
fn scaled_10x8_standalone_cube_aligns_buttons_fits_items_and_uses_normal_disabled_frame() {
    use crate::assets::{Assets, Files, Sheet, FONT_EXOCET, LAYOUTS, PROFILE_HD};
    use crate::draw::Tex;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};
    use std::collections::HashMap;

    struct MemFiles(HashMap<String, Vec<u8>>);
    impl Files for MemFiles {
        fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
            self.0.get(rel).cloned().ok_or_else(|| format!("missing {rel}"))
        }
    }

    let layout_json = r#"{
        "type": "HoradricCubePanel",
        "name": "HoradricCubeLayout",
        "fields": {
            "rect": { "x": 236, "y": -651, "width": 1162, "height": 1507 },
            "anchor": { "x": 0.0, "y": 0.397 }
        },
        "children": [
            { "type": "ClickCatcherWidget", "name": "click_catcher", "fields": { "rect": { "x": 0, "y": 0, "width": 1162, "height": 1507 } } },
            { "type": "ImageWidget", "name": "background", "fields": { "filename": "cube_bg" } },
            { "type": "ButtonWidget", "name": "convert", "fields": { "rect": { "x": 526, "y": 904 }, "filename": "cube_convert", "tooltipString": "Transmute", "hoveredFrame": 2, "onClickMessage": "HoradricCubePanelMessage:Convert" } },
            { "type": "ButtonWidget", "name": "close", "fields": { "rect": { "x": 1015, "y": 1350 }, "filename": "cube_close", "hoveredFrame": 3, "tooltipString": "Close", "onClickMessage": "HoradricCubePanelMessage:Close" } },
            { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 58, "y": 52, "scale": 1.0746 }, "cellCount": { "x": 10, "y": 8 }, "cellSize": { "x": 98, "y": 94 }, "gemSocketFilename": "cube_socket" } }
        ]
    }"#;

    let mut files = HashMap::new();
    files.insert(PROFILE_HD.into(), b"{}".to_vec());
    files.insert(FONT_EXOCET.into(), crate::search_list::test_support::box_font());
    files.insert(format!("{LAYOUTS}{LAYOUT_FILE}"), layout_json.as_bytes().to_vec());
    let assets = Assets::load(Box::new(MemFiles(files))).unwrap();
    for (name, w, h, frames) in [
        ("cube_bg", 1162, 1507, 1),
        ("cube_convert", 116, 116, 3),
        ("cube_close", 64, 64, 4),
        ("tall_weapon", 196, 392, 1),
    ] {
        assets.insert_sheet(name, Sheet::solid(name, w, h, frames, [255, 255, 255, 255]));
    }

    let l = CubeLayout::load(&assets).unwrap();
    assert_eq!((l.grid.origin, l.grid.cells), ([58., 52.], [10, 8]));
    assert!((l.grid.scale - 1.0746).abs() < 1e-6);
    assert!((l.grid.cell[0] - 98. * 1.0746).abs() < 1e-4);
    assert!((l.grid.cell[1] - 94. * 1.0746).abs() < 1e-4);
    assert_eq!(l.transmute.as_ref().unwrap().at, [526., 904.]);
    assert_eq!(l.close.as_ref().unwrap().at, [1015., 1350.]);

    let items = [Item { id: 1, label: "Polearm", size: [2, 4], location: Location::Bag { column: 8, row: 4 }, icon: Some("tall_weapon") }];
    let cube = Inventory { size: [10, 8], equipment: &[], items: &items };
    let frame = CubeFrame { cube: &cube, carried: None, inventory: None };
    let mut panel = CubePanel::default();
    panel.set_open(true);
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();
    let idle = Input::default();
    let mut ui = Ui::new(&assets, &mut fonts, &idle, &mut state, 1920, 1080);
    let _ = panel.draw(&mut ui, &l, &frame);
    let quads = ui.finish().0.quads;

    let same_sheet = |q: &crate::draw::Quad, name: &str| {
        let target = assets.sheet(name).unwrap();
        matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &target))
    };
    let transform = l.transform([1920., 1080.]);
    let item_area = transform.rect(l.grid.footprint(8, 4, [2, 4]));
    let item_quad = quads.iter().find(|q| same_sheet(q, "tall_weapon")).expect("item drawn");
    assert!(item_quad.dst[2] <= item_area.w + 0.01 && item_quad.dst[3] <= item_area.h + 0.01);
    let conv_quad = quads.iter().find(|q| same_sheet(q, "cube_convert")).expect("convert drawn");
    assert!(conv_quad.src[0].abs() < 1e-4, "disabled convert uses normal frame 0, src={:?}", conv_quad.src);
}

#[test]
fn classic_standalone_10x8_cube_renders_grid_bg_buttons_and_dc6_icons() {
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
        "type": "HoradricCubePanel",
        "name": "HoradricCubeLayout",
        "fields": {
            "priority": 10,
            "rect": { "x": -320, "y": -240, "width": 320, "height": 432 },
            "anchor": "$LeftPanelAnchor"
        },
        "children": [
            { "type": "ClickCatcherWidget", "name": "click_catcher", "fields": { "rect": { "width": 320, "height": 432 } } },
            { "type": "GridImageWidget", "name": "background", "fields": { "filename": "PANEL\\supertransmogrifier", "frames": 4, "rows": 2 } },
            { "type": "ButtonWidget", "name": "convert", "fields": { "rect": { "x": 144, "y": 260 }, "filename": "PANEL\\miniconvert", "tooltipString": "Transmute", "onClickMessage": "HoradricCubePanelMessage:Convert" } },
            { "type": "ButtonWidget", "name": "close", "fields": { "rect": { "x": 275, "y": 383 }, "filename": "PANEL\\buysellbtn", "normalFrame": 10, "pressedFrame": 11, "tooltipString": "Close", "onClickMessage": "HoradricCubePanelMessage:Close" } },
            { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 16, "y": 15 }, "cellCount": { "x": 10, "y": 8 }, "cellSize": "$ItemCellSize", "gemSocketFilename": "PANEL\\gemsocket" } }
        ]
    }"#;
    assets.insert_layout(CLASSIC_LAYOUT_FILE, parse(classic_json).unwrap());

    let viewport = Rect::new(240., 0., 1440., 1080.);
    let mode = UiMode::classic(viewport, UiMode::CLASSIC_REF_SIZE);
    let scale = mode.scale();

    let mut bg = Sheet::solid("supertransmogrifier", 256, 256, 4, [200, 180, 160, 255]);
    bg.frame_rects = vec![[0, 0, 256, 256], [256, 0, 64, 256], [0, 256, 256, 176], [256, 256, 64, 176]];
    assets.insert_sheet_for(mode, "PANEL\\supertransmogrifier", bg);
    assets.insert_sheet_for(mode, "PANEL\\miniconvert", Sheet::solid("miniconvert", 32, 32, 2, [220, 200, 120, 255]));
    assets.insert_sheet_for(mode, "PANEL\\buysellbtn", Sheet::solid("buysellbtn", 32, 32, 20, [180, 90, 90, 255]));
    assets.insert_sheet_for(mode, "data/global/items/invswd", Sheet::solid("invswd", 28, 84, 1, [120, 180, 255, 255]));

    let layout = CubeLayout::load_for(&assets, mode).unwrap();
    assert_eq!(layout.anchor, [0.5, 0.5]);
    assert_eq!(layout.rect, LRect { x: -320., y: -240., w: 320., h: 432. });
    assert_eq!(layout.grid.origin, [16., 15.]);
    assert_eq!(layout.grid.cells, [10, 8]);
    assert_eq!(layout.grid.cell, [29., 29.]);
    assert_eq!(
        layout.background,
        Some(PanelBackground::Grid(GridImageLayout {
            at: [0., 0.],
            sheet: "PANEL\\supertransmogrifier".into(),
            start_frame: 0,
            frames: 4,
            rows: 2,
        }))
    );

    let items = [Item { id: 7, label: "Sword", size: [1, 3], location: Location::Bag { column: 9, row: 5 }, icon: Some("data/global/items/invswd.dc6") }];
    let cube = Inventory { size: [10, 8], equipment: &[], items: &items };
    let frame = CubeFrame { cube: &cube, carried: None, inventory: None };
    let mut panel = CubePanel::default();
    panel.set_open(true);
    panel.set_transmute_ready(true);
    let mut fonts = Fonts::new(&assets).unwrap();
    let mut state = UiState::default();

    let transform = layout.transform_in_mode(mode, [1920., 1080.]);
    let convert_center = transform.point([144. + 16., 260. + 16.]);
    let close_center = transform.point([275. + 16., 383. + 16.]);

    // Hover convert: 2-frame DC6 must stay on normal frame 0 instead of clamping hover onto pressed frame 1.
    let hover = Input { cursor: convert_center, ..Default::default() };
    let mut ui = Ui::new(&assets, &mut fonts, &hover, &mut state, 1920, 1080).with_mode(mode);
    let bounds = CubePanel::bounds(&ui, &layout);
    assert!((bounds.x - (viewport.x + 80. * scale)).abs() < 1e-2 && (bounds.w - 320. * scale).abs() < 1e-2);
    assert_eq!(panel.draw(&mut ui, &layout, &frame), None);
    let quads = ui.finish().0.quads;

    let same_sheet = |q: &crate::draw::Quad, sheet: &crate::assets::SheetRef| {
        matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, sheet))
    };
    let bg_sheet = assets.sheet_for(mode, "PANEL\\supertransmogrifier").unwrap();
    let bg_quads: Vec<_> = quads.iter().filter(|q| same_sheet(q, &bg_sheet)).collect();
    assert_eq!(bg_quads.len(), 4, "4 GridImageWidget tiles");
    let total_w = bg_quads[0].dst[2] + bg_quads[1].dst[2];
    let total_h = bg_quads[0].dst[3] + bg_quads[2].dst[3];
    assert!((total_w - 320. * scale).abs() < 0.05 && (total_h - 432. * scale).abs() < 0.05);

    let conv_sheet = assets.sheet_for(mode, "PANEL\\miniconvert").unwrap();
    let conv_quad = quads.iter().find(|q| same_sheet(q, &conv_sheet)).expect("convert drawn");
    assert!(conv_quad.src[0].abs() < 1e-4, "2-frame classic convert hover uses normal frame 0, src={:?}", conv_quad.src);

    let item_sheet = assets.item_icon_for(mode, "data/global/items/invswd.dc6").unwrap();
    let item_quad = quads.iter().find(|q| same_sheet(q, &item_sheet)).expect("classic DC6 item icon drawn");
    let item_area = transform.rect(layout.grid.footprint(9, 5, [1, 3]));
    assert!(item_quad.dst[0] >= item_area.x - 0.01 && item_quad.dst[0] + item_quad.dst[2] <= item_area.right() + 0.01);
    assert!(item_quad.dst[1] >= item_area.y - 0.01 && item_quad.dst[1] + item_quad.dst[3] <= item_area.bottom() + 0.01);

    // Click convert then close.
    let mut click = |cursor: [f32; 2]| {
        let mut out = None;
        for input in [Input { cursor, down: true, pressed: true, ..Default::default() }, Input { cursor, released: true, ..Default::default() }] {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
            out = out.or(panel.draw(&mut ui, &layout, &frame));
        }
        out
    };
    assert_eq!(click(convert_center), Some(CubeEvent::Transmute));
    assert_eq!(click(close_center), Some(CubeEvent::Close));
    assert!(!panel.is_open());
}

#[test]
fn installed_classic_cube_layout_loads_grid_background_and_dc6_sheets() {
    use crate::assets::{GameReader, UiMode};
    use crate::draw::Rect;
    use crate::inventory_layout::{GridImageLayout, PanelBackground};

    let reader = GameReader::new().expect("the installed game files");
    let assets = Assets::load(Box::new(reader)).unwrap();
    let mode = UiMode::classic(Rect::new(0., 0., 800., 600.), UiMode::CLASSIC_REF_SIZE);
    let l = CubeLayout::load_for(&assets, mode).unwrap();
    assert_eq!(l.anchor, [0.5, 0.5]);
    assert_eq!(l.rect, LRect { x: -320., y: -240., w: 320., h: 432. });
    assert_eq!(l.grid.cell, [29., 29.]);
    assert_eq!(
        l.background,
        Some(PanelBackground::Grid(GridImageLayout {
            at: [0., 0.],
            sheet: "PANEL\\supertransmogrifier".into(),
            start_frame: 0,
            frames: 4,
            rows: 2,
        }))
    );
    let close = l.close.as_ref().expect("classic close button");
    assert_eq!(close.frames(), crate::ui::Frames { normal: 10, pressed: 11, disabled: 10, hovered: 10 });
    for s in [
        l.background.as_ref().unwrap().sheet(),
        l.transmute.as_ref().unwrap().sheet.as_str(),
        close.sheet.as_str(),
    ] {
        assert!(assets.sheet_for(mode, s).is_some(), "installed classic DC6 {s}");
    }
}
