//! The Horadric Cube panel, drawn from the installed HD layout with the inventory and stash panels' widgets. It
//! shares their rule: nothing here changes an item. A click only reports a request ([`CubeEvent`]); the product
//! validates it, sends the game commands and publishes the new state.
//!
//! SOURCE (installed `data/global/ui/layouts/horadriccubelayouthd.json`, frozen host 3.3.93847):
//! - root `HoradricCubePanel` "HoradricCubeLayout", priority 10, rect `$LeftPanelRect`, anchor `$LeftPanelAnchor`.
//! - children:
//!   - `click_catcher` (`$PanelClickCatcherRect`);
//!   - `background` (`PANEL\Horadric_Cube\HoradricCube_BG`);
//!   - `LeftHinge` (`$LeftHingeRect`, `$LeftHingeSprite`);
//!   - `title` (`$InGamePanelTitleRect`, `$StyleTitleBlock`, `@box`; the installed `item-names` string `box` is
//!     "Horadric Cube");
//!   - `convert` (`ButtonWidget` at 520, 969, `PANEL\Horadric_Cube\TransmuteButton`, hoveredFrame 2, tooltip
//!     `@strUiMenu2` "Transmute", `HoradricCubePanelMessage:Convert`);
//!   - `close` (1075, 9, `PANEL\closebtn_4x`, hoveredFrame 3, `@strClose`, sound `cursor_close_window_hd`,
//!     `HoradricCubePanelMessage:Close`);
//!   - `grid` (`InventoryGridWidget` at 431, 534, cellCount 3 x 4, `$ItemCellSize`, `PANEL\gemsocket`), with the
//!     child `chronicleFlourish` (`PANEL\Chronicle\RewardAnims\PANEL_ChronicleReward_1x1`, D2R's Chronicle);
//!   - `flourish` (`AnimatedImageWidget` at 180, 204, scale 2, `PANEL\Horadric_Cube\Flourish`, blendMode black,
//!     fps 14, playing false, loop false).
//! - `_profilehd.json`: `$LeftPanelRect` {236, -651, 1162, 1507}, `$LeftPanelAnchor` {0, 0.397}, `$ItemCellSize` 98.
//! - The Classic `horadriccubelayout.json` (grid at 118, 139, 3 x 4) and `controller/horadriccubelayouthd.json` are
//!   not read (HD mouse panel only).
//! - The server grid: the installed `data/global/excel/inventory.txt` row "Transmogrify Box Page 1" has gridX 3,
//!   gridY 4 ([`SERVER_GRID`], the same as the art grid). The 1.14d table holding the same is a HYPOTHESIS.
//!
//! SOURCE (classic 1.14d server, legacy code reconstruction: redivivus `D2Game` and D2MOO 2d43228; D2R parity is a
//! HYPOTHESIS), for the product (`d2_gs::cube_commands`):
//! - Using the cube item (item spell 7, `SKILLS/SkillItem.cpp`) sets the player's interaction to the cube item
//!   and sends 0x77 action 21; while the stash object holds the interaction it is cleared first with 0x77 17.
//! - Client 0x4F buttons 23 (close) and 24 (transmute) need an item interaction; with another interaction the
//!   handler returns its abort status (BAD_PARAMS), without one the server answers 0x77 12. Button 24 runs the
//!   recipe match (`CUBE_MatchAndExecuteRecipe`); button 23 clears the interaction.
//! - Items go into the cube page with the cursor item place on storage page 3 (`ITEMMODE_PlaceItemInCube`: the
//!   cube open and in the player's inventory, no trade).
//!
//! Behaviour:
//! - Items: the stash panel's carry rule over the 3 x 4 grid ([`crate::stash_panel::fits`],
//!   [`crate::stash_panel::footprint_at`], [`crate::inventory::draw_item`]). A click on a cube item with nothing
//!   carried selects it; the next click on a free footprint of the cube, or on a free bag footprint or empty body
//!   location of the open inventory panel, reports [`CubeEvent::Move`]. An item the inventory panel carries is placed
//!   into the cube the same way. Nothing moves locally; a selection that no longer matches the published cube is
//!   dropped.
//! - Server cursor item ([`CubePanel::set_server_cursor`], the stash panel's rule): no local carry, no pick; a cube
//!   cell click asks the host to place the item on page 3 ([`CubePanel::take_cursor_place`], once). The host's
//!   planner and the server decide.
//! - Transmute ([`CubePanel::set_transmute_ready`]): the button is drawn, but a click reports [`CubeEvent::Transmute`]
//!   only while the host says the confirmed game state allows it (the server opened the cube with 0x77 21, no close
//!   was sent since, no transmute or item command is waiting). Not ready by default: a panel opened any other way
//!   (fixture, preview) sends nothing. One report per arming: the host arms it again from its state.
//! - The close button closes the panel locally and reports [`CubeEvent::Close`] (the host sends button 23 once per
//!   server open).
//! - Placement feedback ([`CubePanel::placement_feedback`]): the verdict of the click rule under the pointer; drawn
//!   only with an approved [`FeedbackStyle`] (none by default, the imagery is UNRESOLVED as in the stash panel).
//!   Inventory-target feedback and the local carried item are foreground quads, above the destination panel.
//!
//! HYPOTHESIS:
//! - A cube item fills its footprint from the top-left cell, like a bag item.
//! - The Transmute button looks the same whether or not a transmute is possible (no disabled frame is named in the
//!   layout).
//!
//! UNRESOLVED (not drawn):
//! - the `flourish` animation and its trigger (recorded in [`CubeLayout::flourish`]; presumably a successful
//!   transmute, not evidenced), the grid's `chronicleFlourish`;
//! - the hover / placement highlight imagery, socket pictures beyond the stash panel's helper;
//! - what closes the cube when the cube item leaves the inventory (the host closes it).

use crate::assets::{Assets, UiMode};
use crate::draw::Rect;
use crate::inventory::{self, FeedbackStyle, Inventory, Item, Location, ServerCursor, Verdict};
use crate::inventory_layout::{GridDims, PanelBackground, PanelTransform, ScreenGrid};
use crate::inventory_layout::{self, ButtonLayout, GridLayout, ImageLayout, InventoryLayout, TextLayout};
use crate::jsonc::{self, LRect};
use crate::stash_panel::{fits, swap_target};
use crate::style::style_of;
use crate::ui::{id, Ui};
use serde_json::Value;

/// Rollback switch for Horadric Cube & Belt edge-case polish
/// (`D2R_CUBE_BELT_POLISH=0` disables).
pub fn cube_belt_polish_on() -> bool {
    std::env::var("D2R_CUBE_BELT_POLISH").map_or(true, |v| v.trim() != "0")
}

/// The installed HD mouse layout.
pub const LAYOUT_FILE: &str = "horadriccubelayouthd.json";
/// The installed Classic mouse layout.
pub const CLASSIC_LAYOUT_FILE: &str = "horadriccubelayout.json";
/// Vanilla `inventory.txt` cube grid (3 x 4); a server with a larger cube publishes its own in [`Inventory::size`].
pub const SERVER_GRID: [u8; 2] = GridDims::CUBE.cells();

pub fn layout_file_for(mode: UiMode) -> &'static str {
    match mode {
        UiMode::Hd => LAYOUT_FILE,
        UiMode::Classic { .. } => CLASSIC_LAYOUT_FILE,
    }
}

/// The `flourish` animated image (recorded, not drawn: module UNRESOLVED).
#[derive(Clone, Debug, PartialEq)]
pub struct FlourishLayout {
    pub at: [f32; 2],
    pub scale: f32,
    pub sheet: String,
    pub fps: f32,
    pub looped: bool,
    pub playing: bool,
}

/// The whole panel, in layout units relative to the panel origin (`anchor` x output size + `rect.x/y` x scale).
#[derive(Clone, Debug)]
pub struct CubeLayout {
    pub anchor: [f32; 2],
    pub rect: LRect,
    pub panel_scale: f32,
    pub click_catcher: LRect,
    pub background: Option<PanelBackground>,
    pub hinge: Option<ImageLayout>,
    pub title: Option<TextLayout>,
    /// `convert`: the Transmute button
    pub transmute: Option<ButtonLayout>,
    pub close: Option<ButtonLayout>,
    pub grid: GridLayout,
    pub flourish: Option<FlourishLayout>,
}

impl CubeLayout {
    /// Lists every sprite sheet referenced by the Horadric Cube layout so the host can prefetch
    /// them off the main thread (`Assets::prefetch_sheets`).
    pub fn sheet_files(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        if let Some(bg) = &self.background {
            out.push(bg.sheet());
        }
        if let Some(hinge) = &self.hinge {
            out.push(&hinge.sheet);
        }
        for btn in [&self.transmute, &self.close].into_iter().flatten() {
            out.push(&btn.sheet);
        }
        if let Some(gem) = &self.grid.gem_socket {
            out.push(gem);
        }
        if let Some(flourish) = &self.flourish {
            out.push(&flourish.sheet);
        }
        out.retain(|f| !f.is_empty());
        out.sort_unstable();
        out.dedup();
        out
    }

    pub fn transform(&self, extent: [f32; 2]) -> PanelTransform {
        PanelTransform::new(extent, self.anchor, self.rect, self.panel_scale)
    }

    pub fn transform_in_mode(&self, mode: UiMode, extent: [f32; 2]) -> PanelTransform {
        PanelTransform::new_in_mode(mode, extent, self.anchor, self.rect, self.panel_scale)
    }

    pub fn transform_for_ui(&self, ui: &Ui<'_>) -> PanelTransform {
        PanelTransform::for_ui(ui, self.anchor, self.rect, self.panel_scale)
    }

    /// The panel rect grown to cover a served cube of `dims` beyond the installed art grid.
    pub fn rect_for(&self, dims: GridDims) -> LRect {
        let [dx, dy] = self.grid.growth(dims);
        LRect { w: self.rect.w + dx, h: self.rect.h + dy, ..self.rect }
    }

    /// The click catcher grown to cover a served cube of `dims` beyond the installed art grid.
    pub fn catcher_for(&self, dims: GridDims) -> LRect {
        let [dx, dy] = self.grid.growth(dims);
        LRect { w: self.click_catcher.w + dx, h: self.click_catcher.h + dy, ..self.click_catcher }
    }

    pub fn bounds_for_in_mode(&self, mode: UiMode, extent: [f32; 2], dims: GridDims) -> Rect {
        self.transform_in_mode(mode, extent).bounds(self.rect_for(dims), self.catcher_for(dims))
    }

    /// Lists every sprite sheet referenced by the installed Horadric Cube layout.
    pub fn installed_sheet_files(assets: &Assets) -> Vec<String> {
        Self::load(assets)
            .map(|l| l.sheet_files().into_iter().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    /// Reads the installed layout through the HD profile.
    pub fn load(assets: &Assets) -> Result<Self, String> {
        Self::load_for(assets, UiMode::Hd)
    }

    pub fn load_for(assets: &Assets, mode: UiMode) -> Result<Self, String> {
        let tree = inventory_layout::merged(assets, layout_file_for(mode), 0);
        Self::from_tree_for(&tree, assets.profile_for(mode), mode)
    }

    /// Reads an already merged widget tree.
    pub fn from_tree(tree: &Value, profile: &jsonc::Profile) -> Result<Self, String> {
        Self::from_tree_for(tree, profile, UiMode::Hd)
    }

    pub fn from_tree_for(tree: &Value, profile: &jsonc::Profile, mode: UiMode) -> Result<Self, String> {
        if tree.get("type").and_then(Value::as_str) != Some("HoradricCubePanel") {
            return Err(format!("{}: no HoradricCubePanel", layout_file_for(mode)));
        }
        let root = profile.resolve(tree.get("fields").unwrap_or(&Value::Null));
        let widget = |name: &str| jsonc::fields(tree, profile, name);
        let string = |f: &Value, k: &str| f.get(k).and_then(Value::as_str).map(str::to_string);
        let xy = |f: &Value| jsonc::xy_of(f.get("rect"));
        let image = |f: Option<Value>| -> Option<ImageLayout> {
            let f = f?;
            Some(ImageLayout { at: xy(&f), sheet: string(&f, "filename")?, frame: jsonc::num(f.get("frame")).unwrap_or(0.) as u32 })
        };
        let text = |f: Option<Value>| -> Option<TextLayout> {
            let f = f?;
            Some(TextLayout {
                rect: jsonc::rect_of(f.get("rect")),
                style: style_of(f.get("style").unwrap_or(&Value::Null)),
                text: string(&f, "text").unwrap_or_default(),
            })
        };
        let button = |f: Option<Value>| -> Option<ButtonLayout> {
            let f = f?;
            Some(ButtonLayout {
                at: xy(&f),
                sheet: string(&f, "filename")?,
                hovered_frame: jsonc::num(f.get("hoveredFrame")).unwrap_or(3.) as u32,
                tooltip: string(&f, "tooltipString").unwrap_or_default(),
                sound: string(&f, "sound"),
                message: string(&f, "onClickMessage").unwrap_or_default(),
                fields: f.clone(),
            })
        };
        let g = widget("grid").ok_or("no grid widget")?;
        let grid = GridLayout::from_widget(xy(&g), &g);
        let flourish = widget("flourish").and_then(|f| {
            Some(FlourishLayout {
                at: xy(&f),
                scale: f.get("rect").and_then(|r| jsonc::num(r.get("scale"))).unwrap_or(1.),
                sheet: string(&f, "filename")?,
                fps: jsonc::num(f.get("fps")).unwrap_or(0.),
                looped: f.get("loop").and_then(Value::as_bool).unwrap_or(false),
                playing: f.get("playing").and_then(Value::as_bool).unwrap_or(false),
            })
        });
        let rect = jsonc::rect_of(root.get("rect"));
        Ok(CubeLayout {
            anchor: jsonc::xy_of(root.get("anchor")),
            rect,
            panel_scale: jsonc::rect_scale(root.get("rect")),
            click_catcher: widget("click_catcher").map(|f| jsonc::rect_of(f.get("rect"))).unwrap_or(LRect { x: 0., y: 0., w: rect.w, h: rect.h }),
            background: PanelBackground::find(tree, profile, "background"),
            hinge: image(widget("LeftHinge")),
            title: text(widget("title")),
            transmute: button(widget("convert")),
            close: button(widget("close")),
            grid,
            flourish,
        })
    }
}

/// Where an item is, for a cube request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CubePlace {
    /// A cube cell (the item's top-left cell).
    Cube { column: u8, row: u8 },
    /// A bag cell or a body location of the player inventory.
    Inventory(Location),
}

/// One item move the product validates and sends (pick up, then place into cube page 3 or the inventory).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CubeMove {
    /// the server's unit id
    pub item_id: u32,
    pub from: CubePlace,
    pub to: CubePlace,
}

/// A cube cell click that asks the host to place the server's cursor item on page 3
/// ([`CubePanel::take_cursor_place`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CubeCursorPlace {
    pub item_id: u32,
    /// the footprint's top-left cube cell
    pub column: u8,
    pub row: u8,
}

/// The carried item's target under the pointer in the last drawn frame ([`CubePanel::placement_feedback`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CubeFeedback {
    pub item_id: u32,
    pub to: CubePlace,
    /// screen rect of that footprint or slot
    pub area: Rect,
    pub verdict: Verdict,
}

/// What a panel frame asks the product to do. Nothing here has changed any item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CubeEvent {
    Move(CubeMove),
    /// `HoradricCubePanelMessage:Close` (the panel is already closed locally; the product ends the cube interaction).
    Close,
    /// `HoradricCubePanelMessage:Convert`, only while armed ([`CubePanel::set_transmute_ready`]).
    Transmute,
}

/// One frame's published state.
pub struct CubeFrame<'a> {
    /// The cube page as the server publishes it: `size` = the server grid ([`SERVER_GRID`]), `items` at
    /// `Location::Bag` cells (cube cells), `equipment` empty.
    pub cube: &'a Inventory<'a>,
    /// The item the inventory panel carries, with its published inventory place; None = nothing.
    pub carried: Option<Item<'a>>,
    /// The open inventory panel, for a cube item put into the inventory; None = the inventory takes no drop.
    pub inventory: Option<(&'a InventoryLayout, &'a Inventory<'a>)>,
}

fn cells(column: u8, row: u8, size: [u8; 2]) -> Rect {
    Rect::new(column.into(), row.into(), size[0].into(), size[1].into())
}

/// The cube item covering `cell`.
fn item_at<'a>(grid: &'a Inventory<'a>, cell: (u8, u8)) -> Option<&'a Item<'a>> {
    grid.items.iter().find(|item| match item.location {
        Location::Bag { column, row } => cells(column, row, item.size).contains([f32::from(cell.0), f32::from(cell.1)]),
        Location::Equipment(_) => false,
    })
}

/// The usable cube grid: the published server grid, authoritative over the art grid.
pub fn usable_cells(_layout: &CubeLayout, cube: &Inventory<'_>) -> [u8; 2] {
    cube.size
}

#[derive(Default)]
pub struct CubePanel {
    open: bool,
    /// the host's confirmed game state allows one transmute request (module note)
    transmute_ready: bool,
    /// the host published a display-only cube (no move planner yet): cells pick, carry and place nothing
    display_only: bool,
    /// the cube item on the cursor: id and its published cell
    selected: Option<(u32, (u8, u8))>,
    hovered: Option<(u32, Rect)>,
    /// a modal over the panel takes the input; the panel is still drawn
    blocked: bool,
    /// Ui owns the active widget, but the host may consume a grid press after drawing it.
    grid_pressed: bool,
    /// A press and release in the same draw can already have made a local selection.
    picked_on_press: bool,
    server_cursor: Option<ServerCursor>,
    cursor_place: Option<CubeCursorPlace>,
    feedback: Option<CubeFeedback>,
    feedback_style: Option<FeedbackStyle>,
    palette_act: Option<Option<u8>>,
    fills: Option<inventory::CellFills>,
    red_items: Vec<u32>,
    item_visuals: inventory::ItemVisuals,
}

impl CubePanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The panel's screen rect (for the host's covered areas).
    pub fn bounds(ui: &Ui<'_>, layout: &CubeLayout) -> Rect {
        layout.transform_for_ui(ui).bounds(layout.rect, layout.click_catcher)
    }

    /// [`Self::bounds`] for a served cube of `dims`: the rect also covers the cells beyond the installed art grid.
    pub fn bounds_for(ui: &Ui<'_>, layout: &CubeLayout, dims: GridDims) -> Rect {
        layout.transform_for_ui(ui).bounds(layout.rect_for(dims), layout.catcher_for(dims))
    }

    /// Opens or closes the panel locally (the product opens it on the server's 0x77 21). Closing disarms Transmute.
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        if !open {
            self.grid_pressed = false;
            self.picked_on_press = false;
            self.selected = None;
            self.hovered = None;
            self.cursor_place = None;
            self.feedback = None;
            self.transmute_ready = false;
        }
    }

    /// The host's word that one transmute may be requested now (module note). Ignored while the panel is closed.
    pub fn set_transmute_ready(&mut self, ready: bool) {
        self.transmute_ready = ready && self.open;
    }

    pub fn transmute_ready(&self) -> bool {
        self.transmute_ready
    }

    /// Whether cube cells may produce requests ([`CubeMove`], [`CubeCursorPlace`]); on by default. The live host
    /// turns them off while it has no page 3 move planner: the panel then only shows the published cube, and turning
    /// them off drops a carried item and a waiting cursor place. The close and Transmute buttons are not affected.
    pub fn set_requests(&mut self, on: bool) {
        self.display_only = !on;
        if !on {
            self.grid_pressed = false;
            self.picked_on_press = false;
            self.selected = None;
            self.cursor_place = None;
            self.feedback = None;
        }
    }

    pub fn requests(&self) -> bool {
        !self.display_only
    }

    /// The server's confirmed cursor item (`None` = empty). While it is some, the local carry is dropped and
    /// nothing is picked; a cube cell click asks to place it (module note).
    pub fn set_server_cursor(&mut self, item: Option<ServerCursor>) {
        self.server_cursor = item;
        if item.is_some() {
            self.selected = None;
        } else {
            self.cursor_place = None;
        }
    }

    /// The cube cell click that asked to place the server cursor item on page 3, once.
    pub fn take_cursor_place(&mut self) -> Option<CubeCursorPlace> {
        self.cursor_place.take()
    }

    pub fn placement_feedback(&self) -> Option<CubeFeedback> {
        self.feedback
    }

    /// Colours for drawing the placement feedback; `None` (the default) draws nothing.
    pub fn set_feedback_style(&mut self, style: Option<FeedbackStyle>) {
        self.feedback_style = style;
    }

    /// Follow the confirmed act palette for stored/unusable/hover cube cell fills.
    pub fn follow_act_palette(&mut self, assets: &Assets, act: Option<u8>) {
        let act = act.filter(|act| *act < 5);
        if self.palette_act != Some(act) {
            self.palette_act = Some(act);
            self.fills = inventory::CellFills::of_act(assets, act.unwrap_or(0));
        }
    }

    /// Cube items drawn with the unusable crimson backdrop this frame.
    pub fn set_red_items(&mut self, ids: Vec<u32>) {
        self.red_items = ids;
    }

    /// Per-item ethereal alpha and quantity badges for this frame.
    pub fn set_item_visuals(&mut self, visuals: inventory::ItemVisuals) {
        self.item_visuals = visuals;
    }

    fn item_visual(&self, id: u32) -> inventory::ItemVisual {
        self.item_visuals.get(&id).copied().unwrap_or_default()
    }

    /// Blocks clicks and hover. A grid press stays cancelled even if the host unblocks before the next draw.
    pub fn block_input(&mut self, blocked: bool) {
        if blocked {
            self.grid_pressed = false;
        } else if self.blocked && self.picked_on_press {
            // The host claimed both edges after draw. A modal drawn between calls, or
            // a selection from an earlier click, must keep its existing carry.
            self.selected = None;
            self.picked_on_press = false;
        }
        self.blocked = blocked;
    }

    /// Drop any locally carried cube item and pending grid press without closing the panel.
    pub fn clear_local_selection(&mut self) {
        self.grid_pressed = false;
        self.picked_on_press = false;
        self.selected = None;
        self.cursor_place = None;
        self.feedback = None;
    }

    pub fn hovered_item(&self) -> Option<u32> {
        self.hovered.map(|(id, _)| id)
    }

    /// Screen footprint of the hovered cube item from the last drawn frame.
    pub fn hovered_tooltip_anchor(&self, item_id: u32) -> Option<Rect> {
        let (id, area) = self.hovered?;
        (id == item_id).then_some(area)
    }

    /// Draw confirmed sockets of the item hit by this frame's Cube draw.
    pub fn draw_sockets(
        &self, ui: &mut Ui<'_>, layout: &CubeLayout, cube: &Inventory<'_>,
        item_id: u32, pictures: &[inventory::SocketPicture<'_>],
    ) -> usize {
        if !self.open || self.blocked || self.hovered_item() != Some(item_id) || self.carrying(cube) || self.server_cursor.is_some() {
            return 0;
        }
        let Some(item) = cube.items.iter().find(|item| item.id == item_id) else { return 0 };
        let Location::Bag { column, row } = item.location else { return 0 };
        let Some(sheet) = layout.grid.gem_socket.as_deref() else { return 0 };
        let area = layout.grid.footprint(column, row, item.size);
        let sockets = inventory::SocketArea { sheet, area, size: item.size };
        let transform = layout.transform_for_ui(ui);
        transform.paint(ui, |ui| inventory::draw_socket_area(ui, transform.origin, sockets, layout.grid.scale, pictures))
    }

    /// The cube item on the cursor, while it still matches the published cube.
    pub fn selected_item(&self, cube: &Inventory<'_>) -> Option<u32> {
        self.selection(cube).map(|item| item.id)
    }

    /// True while a cube item is on the cursor: the host blocks the inventory panel's input.
    pub fn carrying(&self, cube: &Inventory<'_>) -> bool {
        self.selection(cube).is_some()
    }

    fn selection<'a>(&self, cube: &'a Inventory<'a>) -> Option<&'a Item<'a>> {
        let (id, (column, row)) = self.selected?;
        cube.items.iter().find(|item| item.id == id && item.location == Location::Bag { column, row })
    }

    /// What a click on cube cell `cell` would do with the carried item (the stash panel's rule). Changes nothing.
    pub fn placement_cube(&self, cube: &Inventory<'_>, carried: Option<&Item<'_>>, cell: (u8, u8)) -> Option<Verdict> {
        if !self.open || self.display_only || cell.0 >= cube.size[0] || cell.1 >= cube.size[1] {
            return None;
        }
        if let Some(cursor) = self.server_cursor {
            return Some(match cursor.size {
                Some(size) if fits(cube, cursor.id, size, cell.0, cell.1) => Verdict::Accepted,
                Some(size) if swap_target(cube, cursor.id, size, cell.0, cell.1).is_some() => Verdict::Swap,
                _ => Verdict::Rejected,
            });
        }
        let (id, size) = match (carried, self.selection(cube)) {
            (Some(_), Some(_)) => return Some(Verdict::Rejected),
            (Some(item), None) => (item.id, item.size),
            (None, Some(item)) => (item.id, item.size),
            (None, None) => return None,
        };
        Some(if fits(cube, id, size, cell.0, cell.1) { Verdict::Accepted } else { Verdict::Rejected })
    }

    /// What a click on the open inventory panel's `target` would do with the cube's carried item. Changes nothing.
    pub fn placement_inventory(&self, cube: &Inventory<'_>, inventory: &Inventory<'_>, target: Location) -> Option<Verdict> {
        if !self.open {
            return None;
        }
        let item = self.selection(cube)?;
        let free = match target {
            Location::Bag { column: c, row: r } => fits(inventory, item.id, item.size, c, r),
            Location::Equipment(slot) => {
                inventory.equipment.iter().any(|s| s.id == slot)
                    && !inventory.items.iter().any(|other| other.location == Location::Equipment(slot))
            }
        };
        Some(if free { Verdict::Accepted } else { Verdict::Rejected })
    }

    /// A click on cube cell `cell` (for a carried item: the footprint's top-left cell). Changes no item.
    pub fn activate_cube(&mut self, cube: &Inventory<'_>, carried: Option<&Item<'_>>, cell: (u8, u8)) -> Option<CubeMove> {
        if !self.open || self.blocked || self.display_only || cell.0 >= cube.size[0] || cell.1 >= cube.size[1] {
            return None;
        }
        if let Some(cursor) = self.server_cursor {
            self.cursor_place = Some(CubeCursorPlace { item_id: cursor.id, column: cell.0, row: cell.1 });
            return None;
        }
        let to = CubePlace::Cube { column: cell.0, row: cell.1 };
        let accepted = self.placement_cube(cube, carried, cell) == Some(Verdict::Accepted);
        if let Some(item) = carried {
            if self.selection(cube).is_some() {
                return None;
            }
            return accepted.then_some(CubeMove { item_id: item.id, from: CubePlace::Inventory(item.location), to });
        }
        if let Some(item) = self.selection(cube).copied() {
            let Location::Bag { column, row } = item.location else { return None };
            if (column, row) == cell {
                self.selected = None;
                return None;
            }
            return accepted.then_some(CubeMove { item_id: item.id, from: CubePlace::Cube { column, row }, to });
        }
        if let Some(item) = item_at(cube, cell)
            && let Location::Bag { column, row } = item.location
        {
            self.selected = Some((item.id, (column, row)));
        }
        None
    }

    /// A click on the open inventory panel while a cube item is carried. Changes no item.
    pub fn activate_inventory(&mut self, cube: &Inventory<'_>, inventory: &Inventory<'_>, target: Location) -> Option<CubeMove> {
        if !self.open || self.blocked || self.display_only {
            return None;
        }
        let item = self.selection(cube).copied()?;
        let Location::Bag { column, row } = item.location else { return None };
        let free = self.placement_inventory(cube, inventory, target) == Some(Verdict::Accepted);
        free.then_some(CubeMove { item_id: item.id, from: CubePlace::Cube { column, row }, to: CubePlace::Inventory(target) })
    }

    /// The Transmute button: [`CubeEvent::Transmute`] only while open, unblocked and armed; the arming is used up.
    pub fn activate_transmute(&mut self) -> Option<CubeEvent> {
        if !self.open || self.blocked || !self.transmute_ready {
            return None;
        }
        self.transmute_ready = false;
        Some(CubeEvent::Transmute)
    }

    /// The close button: closes locally and reports [`CubeEvent::Close`].
    pub fn activate_close(&mut self) -> Option<CubeEvent> {
        if !self.open || self.blocked {
            return None;
        }
        self.set_open(false);
        Some(CubeEvent::Close)
    }

    /// Draws the open panel of `layout` with this frame's published state and handles its clicks.
    pub fn draw(&mut self, ui: &mut Ui<'_>, layout: &CubeLayout, frame: &CubeFrame<'_>) -> Option<CubeEvent> {
        let was = ui.blocked;
        ui.blocked |= self.blocked;
        let transform = layout.transform_for_ui(ui);
        let event = transform.paint(ui, |ui| self.draw_panel(ui, layout, frame, transform));
        ui.blocked = was;
        if self.blocked {
            self.hovered = None;
        }
        event
    }

    fn draw_panel(&mut self, ui: &mut Ui<'_>, layout: &CubeLayout, frame: &CubeFrame<'_>, transform: PanelTransform) -> Option<CubeEvent> {
        if !self.open {
            return None;
        }
        let cube = frame.cube;
        let mut event = None;
        self.hovered = None;
        self.feedback = None;

        let catcher = transform.rect(layout.catcher_for(cube.dims()));
        ui.interact(id(&["cube", "click_catcher"]), catcher, true);
        if let Some(bg) = &layout.background {
            bg.draw(ui, transform, [1.; 4]);
        }
        if let Some(hinge) = &layout.hinge {
            let p = transform.point(hinge.at);
            inventory::draw_image(ui, hinge, p);
        }
        if let Some(title) = &layout.title {
            let (text, area) = (ui.assets.text(&title.text), transform.rect(title.rect));
            inventory::draw_text(ui, title, &text, area);
        }
        if let Some(b) = &layout.transmute {
            let p = transform.point(b.at);
            let carry_active = self.server_cursor.is_some() || frame.carried.is_some() || self.carrying(cube);
            let enabled = (!cube_belt_polish_on() || self.transmute_ready) && !carry_active;
            if inventory::button_enabled(ui, "cube.convert", b, p, enabled) {
                event = self.activate_transmute();
            }
        }
        if let Some(b) = &layout.close {
            let p = transform.point(b.at);
            if inventory::button(ui, "cube.close", b, p) {
                return self.activate_close();
            }
        }

        // Cube grid: one hit cell per usable cell; items over them by footprint.
        let grid = &layout.grid;
        let count = usable_cells(layout, cube);
        let screen_grid = ScreenGrid::new(grid, transform, count);
        let selected = self.selection(cube).map(|item| item.id);
        self.picked_on_press = false;
        if ui.blocked || ui.input.pressed {
            self.grid_pressed = false;
        }
        let mut clicked = None;
        let cell_id = id(&["cube", "grid"]);
        for row in 0..count[1] {
            for column in 0..count[0] {
                let cell = screen_grid.area(column, row, [1, 1]);
                let hit = ui.interact(cell_id ^ u64::from(u16::from_le_bytes([column, row])), cell, true);
                if ui.input.pressed && hit.hovered && !self.display_only {
                    self.grid_pressed = true;
                }
                if hit.clicked && self.grid_pressed {
                    clicked = Some((column, row));
                }
            }
        }
        if ui.input.released {
            self.grid_pressed = false;
        }
        let carrying_any = selected.is_some() || self.server_cursor.is_some() || frame.carried.is_some();
        for item in cube.items {
            let Location::Bag { column, row } = item.location else { continue };
            if Some(item.id) == selected || !screen_grid.fits(column, row, item.size)
                || !fits(cube, item.id, item.size, column, row)
            {
                continue;
            }
            let area = screen_grid.area(column, row, item.size);
            let pointed = area.contains(ui.input.cursor);
            if let Some(fills) = self.fills {
                let fill = if pointed && !carrying_any && !ui.blocked {
                    fills.hover
                } else if self.red_items.contains(&item.id) {
                    fills.unusable
                } else {
                    fills.stored
                };
                ui.fill(area, fill);
            }
            inventory::draw_item_fitted(ui, item, area, self.item_visual(item.id), grid.scale);
            if pointed {
                self.hovered = Some((item.id, area));
            }
        }
        let local = frame.carried.as_ref().or(self.selection(cube));
        let carried_size = match self.server_cursor {
            Some(cursor) => cursor.size,
            None => local.map(|item| item.size),
        };
        let carried_id = self.server_cursor.map(|c| c.id).or(local.map(|item| item.id));
        if let Some(item_id) = carried_id
            && !ui.blocked
            && let Some(under) = screen_grid.hit(ui.input.cursor)
        {
            let (cell, size) = match carried_size {
                Some(size) => (screen_grid.centered(ui.input.cursor, under, size), size),
                None => (under, [1, 1]),
            };
            if let Some(verdict) = self.placement_cube(cube, frame.carried.as_ref(), cell) {
                let area = screen_grid.area(cell.0, cell.1, size);
                self.feedback = Some(CubeFeedback { item_id, to: CubePlace::Cube { column: cell.0, row: cell.1 }, area, verdict });
            }
        }
        if let Some(cell) = clicked {
            let target = match carried_size {
                Some(size) => screen_grid.centered(ui.input.cursor, cell, size),
                None => cell,
            };
            if let Some(request) = self.activate_cube(cube, frame.carried.as_ref(), target) {
                event = Some(CubeEvent::Move(request));
            }
            self.picked_on_press = ui.input.pressed && selected.is_none() && self.selection(cube).is_some();
        }

        // A carried cube item over the open inventory panel (its input is blocked by the host meanwhile).
        if let (Some(item), Some((inv_layout, inv))) = (self.selection(cube).copied(), frame.inventory) {
            let inv_transform = inv_layout.transform_for_ui(ui);
            let bag = &inv_layout.grid;
            let bag_count = inv.size;
            let bag = ScreenGrid::new(bag, inv_transform, bag_count);
            if !ui.blocked {
                let c = ui.input.cursor;
                let hover = match bag.hit(c) {
                    Some(hit) => {
                        let (column, row) = bag.centered(c, hit, item.size);
                        Some((Location::Bag { column, row }, bag.area(column, row, item.size)))
                    }
                    None => inv_layout.slots.iter().map(|slot| (Location::Equipment(slot.body_loc), inv_transform.rect(slot.rect))).find(|(_, a)| a.contains(c)),
                };
                if let Some((to, area)) = hover
                    && let Some(verdict) = self.placement_inventory(cube, inv, to)
                {
                    self.feedback = Some(CubeFeedback { item_id: item.id, to: CubePlace::Inventory(to), area, verdict });
                }
            }
            let mut target = None;
            if ui.interact(id(&["cube", "to_inventory", "bag"]), bag.bounds(), true).clicked
                && let Some(hit) = bag.hit(ui.input.cursor)
            {
                let (c, r) = bag.centered(ui.input.cursor, hit, item.size);
                target = Some(Location::Bag { column: c, row: r });
            }
            for slot in &inv_layout.slots {
                if ui.interact(id(&["cube", "to_inventory", "slot"]) ^ u64::from(slot.body_loc), inv_transform.rect(slot.rect), true).clicked {
                    target = Some(Location::Equipment(slot.body_loc));
                }
            }
            if let Some(request) = target.and_then(|t| self.activate_inventory(cube, inv, t)) {
                event = Some(CubeEvent::Move(request));
            }
        }

        if let (Some(feedback), Some(style)) = (self.feedback, self.feedback_style) {
            let layer = match feedback.to {
                CubePlace::Inventory(_) => &mut ui.top,
                CubePlace::Cube { .. } => &mut ui.list,
            };
            layer.rect(feedback.area, style.color(feedback.verdict));
        }
        // The host draws Inventory after Cube. Keep the local cursor picture over that backdrop and its verdict.
        // Keep the ordinary layer while a modal holds the frame. The host draws the confirmed server cursor.
        if let Some(item) = self.selection(cube) {
            let area = inventory::cursor_item::area(ui, ui.input.cursor, item.size, grid.cell);
            let start = ui.mark();
            inventory::draw_item_styled(ui, item, area, true, self.item_visual(item.id));
            if !ui.blocked {
                ui.top.quads.extend(ui.list.quads.drain(start..));
            }
        }
        event
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod layout_error_tests {
    use super::*;

    #[test]
    fn from_tree_for_reports_mode_specific_layout_filename() {
        let profile = jsonc::Profile::default();
        let classic = UiMode::classic(Rect::new(0., 0., 800., 600.), UiMode::CLASSIC_REF_SIZE);
        let hd_err = CubeLayout::from_tree(&Value::Null, &profile).unwrap_err();
        let cl_err = CubeLayout::from_tree_for(&Value::Null, &profile, classic).unwrap_err();
        assert!(hd_err.contains(LAYOUT_FILE), "unexpected HD error: {hd_err}");
        assert!(cl_err.contains(CLASSIC_LAYOUT_FILE), "unexpected classic error: {cl_err}");
        assert!(!cl_err.contains(LAYOUT_FILE), "classic error must not name HD file: {cl_err}");
    }
}
