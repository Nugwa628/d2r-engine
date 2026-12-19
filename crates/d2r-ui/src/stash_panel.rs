//! The personal stash panel (Classic and Expansion), drawn from the installed HD layouts with the inventory panel's
//! widgets. It shares the inventory panel's rule: nothing here changes an item or the gold. A click only reports a
//! request ([`StashEvent`]); the product validates it, sends the game commands and publishes the new state.
//!
//! SOURCE (installed `data/global/ui/layouts/`, frozen host 3.3.93847):
//! - `bankoriginallayouthd.json` (Classic): `BankPanel` "BankOriginalLayout", rect `$LeftPanelRect`, anchor
//!   `$LeftPanelAnchor`, priority 5. Children:
//!   - `click_catcher` (`$PanelClickCatcherRect`);
//!   - `background` (`PANEL\Stash\Classic_Stash_Panel`);
//!   - `LeftHinge` (`$LeftHingeRect`, `$LeftHingeSprite`);
//!   - `title` (`$InGamePanelTitleRect`, `$StyleTitleBlock`, `@stash`);
//!   - `gold_amount` (487, 1306, 249 x 48, `$StyleGoldAmount`, no text);
//!   - `gold_withdraw` (427, 1303, `PANEL\GoldButton`, hoveredFrame 3, `@strGoldWithdraw`,
//!     `BankPanelMessage:Withdraw`);
//!   - `close` (1075, 9, `PANEL\closebtn_4x`, hoveredFrame 3, `@strClose`, sound `cursor_close_window_hd`,
//!     `BankPanelMessage:Close`);
//!   - `grid` (`InventoryGridWidget` at 288, 749, cellCount 6 x 4, `$ItemCellSize`, `PANEL\gemsocket`).
//! - `bankexpansionlayouthd.json` (Expansion), `"basedOn": "BankOriginalLayoutHD.json"`:
//!   - `backgroundFile` [Personal, Shared, Gems, Consumables, Runes]; `background` = `PANEL\Stash\StashPanel_BG_Personal`;
//!   - `BankTabs` (`TabBarWidget` at 82, 146): tabCount 5, `PANEL\stash\MKB_Tabs_195_TGA`, inactiveFrames 0,
//!     activeFrames 1, disabledFrames [-1, 0, 0, 0, 0], textStrings [`@personal`, `@shared`, `@gems`, `@materials`,
//!     `@runes`], textStyle pointSize `$SmallPanelFontSize`, `$TabsActiveTextColor` / `$TabsInactiveTextColor`,
//!     tabSize 195 x 72, tabPadding 0, `BankPanelMessage:SelectTab`;
//!   - `basicstash_container`: `gold_amount` (474, 1356), `gold_withdraw` (424, 1356), `grid` (89, 219, cellCount
//!     10 x 10) and `SharedStashTabContainer` (the shared-page arrows);
//!   - `PreviousSeasonToggleDisplay`, `advancedstash_gems`, `advancedstash_materials`, `advancedstash_runes`,
//!     `advancedstash_horadriccube`: D2R's shared / additional stash tabs.
//! - The Expansion widgets are read inside `basicstash_container`. Under the inventory layout's `basedOn` merge
//!   ([`crate::inventory_layout::merge_widget`], a HYPOTHESIS) the base's `gold_amount` / `gold_withdraw` / `grid`
//!   (not listed at the derived root) would follow at the root, so a plain name search could pick the Classic 6 x 4
//!   grid. The background art (`StashPanel_BG_Personal`) belongs to the container's widgets.
//! - `_profilehd.json`: `$LeftPanelRect` {236, -651, 1162, 1507}, `$LeftPanelAnchor` {0, 0.397}, `$ItemCellSize` 98.
//! - The controller layouts (`controller/bank*layouthd.json`) are not read (mouse panel only).
//!
//! SOURCE (D2MOO 2eef3a65, MIT; third-party classic 1.14d source; D2R parity is a HYPOTHESIS), for the product:
//! - The server's stash grid is the `inventory.txt` row `UNITS_GetInventoryRecordId` names for `INVPAGE_STASH`: "Big
//!   Bank Page 1" in an Expansion game (`bLoD`, the game's flag) and "Bank Page 1" otherwise (`D2Common/src/Units/
//!   Units.cpp`).
//!
//! SOURCE (the 1.14d `inventory.txt` of `d2_patch.mpq`, public data dump blizzhackers/d2data `json/inventory.json`
//! at commit 9ad5a515, 2020-02-06, before the repository moved to D2R data): "Bank Page 1" gridX 6, gridY 4; "Big
//! Bank Page 1" gridX 6, gridY 8 ([`SERVER_GRID_CLASSIC`], [`SERVER_GRID_EXPANSION`]). The installed D2R table has 6 x 4
//! and 10 x 10 instead; those are not the 1.14d server's limits.
//!
//! Two grids stay apart:
//! - the ART grid: the installed layout's `cellCount` and cell rects ([`StashLayout::grid`], Classic 6 x 4 at
//!   (288, 749), Expansion 10 x 10 at (89, 219)); it places cells and items on the picture;
//! - the SERVER grid: the stash size the product publishes ([`StashFrame::stash`], normally [`server_grid`] of the
//!   game's variant); it decides which cells hold items and take clicks.
//! - The usable grid is both ([`usable_cells`]): a 1.14d Expansion stash is the top-left 6 x 8 cells of the 10 x 10
//!   art. A cell outside it takes no click and holds no item; the art is drawn unchanged.
//! - The stash gold is `STAT_GOLDBANK` (itemstatcost row 15). `PLRTRADE_HandleTradeButton` (`PlrTrade.cpp`):
//!   - withdraw (button 19) needs 0 < amount <= gold bank and gold + amount <= `UNITS_GetInventoryGoldLimit`
//!     (10000 x level); otherwise nothing moves (a refusal sound, id 19);
//!   - deposit (button 20) needs 0 < amount <= gold. Up to `UNITS_GetStashGoldLimit` it moves the whole amount;
//!     above it, only what fits. A full stash takes nothing.
//!   - The stash gold limit is a flat 2,500,000 ([`STASH_GOLD_LIMIT`]). Patch 1.13c removed the level-dependent
//!     limit of earlier versions (50000 x (level / 10 + 1) up to level 30, else 50000 x (level / 2 + 1)); the 1.14d
//!     server port checks the flat value for deposits, saves and loads.
//!   - [`max_withdraw`] and [`max_deposit`] follow these rules for the gold dialog's maximum.
//!
//! Behaviour:
//! - Items: the inventory panel's carry rule. A click on a stash item with nothing carried selects it; the picture
//!   follows the cursor; the next click on a free stash footprint (centred on the cursor, kept inside the grid) or on a
//!   free cell or empty slot of the open inventory panel reports [`StashEvent::Move`]. An item the inventory panel
//!   carries ([`StashFrame::carried`]) is placed into the stash the same way. Nothing is moved locally; a selection
//!   that no longer matches the published stash is dropped.
//! - While the stash carries an item the host blocks the inventory panel's input
//!   ([`crate::inventory::InventoryPanel::block_input`] with [`StashPanel::carrying`]): this panel then hit-tests the
//!   inventory bag and slots itself. While the inventory carries one, this panel picks nothing up.
//! - Server cursor item ([`StashPanel::set_server_cursor`], the inventory panel's rule; SOURCE D2MOO 2eef3a65: the
//!   server keeps one cursor item per player, D2R parity a HYPOTHESIS): while the server holds an item the stash drops
//!   its local carry, picks nothing and draws no picture at the pointer (the host draws the server's item once, last,
//!   with [`crate::inventory::cursor_item`]); [`StashPanel::carrying`] is then false, so the inventory panel keeps its
//!   input and places the item into the bag or a body location itself. A click on a stash cell asks the host to place
//!   the item on page 4 ([`StashPanel::take_cursor_place`], once): the footprint centred on the pointer when the size
//!   is known, else the clicked cell. The panel checks nothing else; the host's planner (open stash, known town,
//!   server grid, own stash items, known sizes) and the server decide. A free footprint places the item on page 4
//!   with 0x18. Exactly one overlapping item allows a 0x1F swap. The request is reported apart from [`StashEvent`].
//! - Placement feedback ([`StashPanel::placement_feedback`]): the inventory panel's [`crate::inventory::Verdict`]
//!   from the same rule the click uses, for the stash cell footprint under the pointer (any carry) and, while the
//!   stash carries an item, for the inventory bag footprint or body location under it. A server cursor footprint
//!   over one visible stash item shows [`crate::inventory::Verdict::Swap`]. The host checks the full item state.
//!   The desktop client loads the current act's original palette ([`StashPanel::follow_act_palette`]). Hover
//!   colours the stored item under its sprite, a swap colours the stored target, and free or refused placement
//!   colours the proposed footprint.
//! - The withdraw button reports [`StashEvent::Withdraw`]; the host opens its gold dialog with [`max_withdraw`].
//! - The close button closes the panel locally and reports [`StashEvent::Close`].
//! - The Expansion tab bar: Personal is active. The 1.14d server keeps one stash page per character and has no
//!   shared or additional stash, so the other tabs are drawn with their `disabledFrames` value and take no click.
//!
//! HYPOTHESIS:
//! - The tabs sit in one row, each `tabSize` plus `tabPadding` to the right of the previous one, with the label
//!   centred in the tab in `textStyle` and the active or inactive colour (disabled tabs use the inactive colour).
//! - A stash item fills its footprint from the top-left cell, like a bag item.
//! - The gold amount is the bare number in `gold_amount`, like the inventory panel's.
//! - Gold is deposited with the inventory panel's gold button while the stash is open (public play guides of the
//!   classic game; the installed strings `strGoldDeposit` / `strBankGoldDeposit` name the action). The dialog itself
//!   is the drop gold dialog ([`crate::inventory::gold_drop`]); [`GoldTransfer::title`] names the installed string
//!   for each direction (`strGoldDeposit` "Deposit" as in reference capture 18; panels).
//!
//! UNRESOLVED (not drawn):
//! - the previous-season toggle;
//! - a tooltip on the disabled tabs (`stashTabUnavailable` is installed, its binding is not known);
//! - the hover / placement cell highlight imagery (the verdict is computed, module note), socket pictures, the
//!   Chronicle flourish (as in the inventory panel);
//! - how the original presents a grid smaller than the art (the 1.14d 6 x 8 on the 10 x 10 picture): the top-left
//!   placement and the plain art outside it are this module's choice, not a source value.

use crate::assets::{Assets, UiMode};
use crate::draw::Rect;
use crate::horadric_cube_panel::{CubeCursorPlace, CubeEvent, CubeMove, CubePlace};
use crate::inventory::{self, FeedbackStyle, Inventory, Item, Location, ServerCursor, Verdict};
use crate::inventory_layout::{PanelBackground, PanelTransform, ScreenGrid};
use crate::inventory_layout::{self, ButtonLayout, GridLayout, ImageLayout, InventoryLayout, TextLayout, Variant};
use crate::jsonc::{self, LRect};
use crate::stash_tabs::{AdvancedClick, EmbeddedCubeDrawCtx, EmbeddedCubeState, TabsEvent, NAMED_TAB_VIEW, PERSONAL, SHARED};
use crate::style::style_of;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{id, Ui};
use serde_json::Value;

pub const CLASSIC_FILE: &str = "bankoriginallayouthd.json";
pub const EXPANSION_FILE: &str = "bankexpansionlayouthd.json";
pub const CLASSIC_SD_FILE: &str = "bankoriginallayout.json";
pub const EXPANSION_SD_FILE: &str = "bankexpansionlayout.json";

/// 1.14d "Bank Page 1": the server's stash in a Classic game (module SOURCE).
pub const SERVER_GRID_CLASSIC: [u8; 2] = [6, 4];
/// 1.14d "Big Bank Page 1": the server's stash in an Expansion game (module SOURCE).
pub const SERVER_GRID_EXPANSION: [u8; 2] = [6, 8];
/// Native D2R Expansion / RotW personal and shared stash grid: 10 x 10.
pub const SERVER_GRID_EXTENDED: [u8; 2] = [10, 10];

/// The 1.14d server's stash grid for a game of `variant` (an Expansion character plays an Expansion game).
pub fn server_grid(variant: Variant) -> [u8; 2] {
    match variant {
        Variant::Classic => SERVER_GRID_CLASSIC,
        Variant::Expansion => SERVER_GRID_EXPANSION,
    }
}

/// Edition-aware stash grid: Classic always keeps the 6 x 4 grid even when extended stash capabilities are
/// negotiated; Expansion uses 10 x 10 when extended stash is active and 6 x 8 on legacy 1.14d servers.
pub fn edition_server_grid(variant: Variant, extended_stash: bool) -> [u8; 2] {
    match variant {
        Variant::Classic => SERVER_GRID_CLASSIC,
        Variant::Expansion if extended_stash => SERVER_GRID_EXTENDED,
        Variant::Expansion => SERVER_GRID_EXPANSION,
    }
}

/// The installed layout file of a variant.
pub fn layout_file(variant: Variant) -> &'static str {
    layout_file_for(variant, UiMode::Hd)
}

pub fn layout_file_for(variant: Variant, mode: UiMode) -> &'static str {
    match (variant, mode) {
        (Variant::Classic, UiMode::Hd) => CLASSIC_FILE,
        (Variant::Expansion, UiMode::Hd) => EXPANSION_FILE,
        (Variant::Classic, UiMode::Classic { .. }) => CLASSIC_SD_FILE,
        (Variant::Expansion, UiMode::Classic { .. }) => EXPANSION_SD_FILE,
    }
}

/// The Expansion `TabBarWidget` (`BankTabs`).
#[derive(Clone, Debug)]
pub struct TabBarLayout {
    pub at: [f32; 2],
    pub sheet: String,
    pub inactive_frames: Vec<i32>,
    pub active_frames: Vec<i32>,
    /// -1: the tab cannot be disabled
    pub disabled_frames: Vec<i32>,
    /// `textStrings` (`@Key`)
    pub labels: Vec<String>,
    pub text_style: Style,
    pub active_color: [f32; 4],
    pub inactive_color: [f32; 4],
    pub tab_size: [f32; 2],
    pub padding: [f32; 2],
    /// `onSwitchTabMessage`
    pub message: String,
}

impl TabBarLayout {
    /// Layout rect of tab `index` (module HYPOTHESIS: one row).
    pub fn tab_rect(&self, index: usize) -> LRect {
        let step = self.tab_size[0] + self.padding[0];
        LRect { x: self.at[0] + step * index as f32, y: self.at[1], w: self.tab_size[0], h: self.tab_size[1] }
    }

    /// The sprite frame of tab `index`; None draws no picture (frame -1 or a missing entry).
    pub fn frame(&self, index: usize, state: TabState) -> Option<u32> {
        let frames = match state {
            TabState::Active => &self.active_frames,
            TabState::Inactive => &self.inactive_frames,
            TabState::Disabled => &self.disabled_frames,
        };
        frames.get(index).and_then(|&f| u32::try_from(f).ok())
    }

    pub fn draws_label(&self, state: TabState, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let color = if state == TabState::Active { self.active_color } else { self.inactive_color };
        color[3] > 0.
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabState {
    Active,
    Inactive,
    Disabled,
}

/// Personal: the only tab the 1.14d server has data for (module note).
pub const PERSONAL_TAB: usize = 0;

/// The tab's state on a 1.14d server: Personal active, the rest disabled where the layout allows it.
pub fn tab_state(tabs: &TabBarLayout, index: usize) -> TabState {
    if index == PERSONAL_TAB {
        TabState::Active
    } else if tabs.disabled_frames.get(index).is_some_and(|&f| f >= 0) {
        TabState::Disabled
    } else {
        TabState::Inactive
    }
}

/// The whole panel, in layout units relative to the panel origin (`anchor` x output size + `rect.x/y` x scale).
#[derive(Clone, Debug)]
pub struct StashLayout {
    pub variant: Variant,
    pub anchor: [f32; 2],
    pub rect: LRect,
    pub panel_scale: f32,
    pub click_catcher: LRect,
    pub background: Option<PanelBackground>,
    pub hinge: Option<ImageLayout>,
    pub title: Option<TextLayout>,
    pub gold_amount: Option<TextLayout>,
    pub withdraw: Option<ButtonLayout>,
    pub close: Option<ButtonLayout>,
    pub grid: GridLayout,
    /// Expansion only
    pub tabs: Option<TabBarLayout>,
}

impl StashLayout {
    /// Lists every sprite sheet referenced by the stash panel layout so the host can prefetch
    /// them off the main thread (`Assets::prefetch_sheets`).
    pub fn sheet_files(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        if let Some(bg) = &self.background {
            out.push(bg.sheet());
        }
        if let Some(hinge) = &self.hinge {
            out.push(&hinge.sheet);
        }
        for btn in [&self.withdraw, &self.close].into_iter().flatten() {
            out.push(&btn.sheet);
        }
        if let Some(gem) = &self.grid.gem_socket {
            out.push(gem);
        }
        if let Some(tabs) = &self.tabs {
            out.push(&tabs.sheet);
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

    /// Reads the installed layout of `variant` (with its `basedOn` base) through the HD profile.
    pub fn load(assets: &Assets, variant: Variant) -> Result<Self, String> {
        Self::load_for(assets, variant, UiMode::Hd)
    }

    pub fn load_for(assets: &Assets, variant: Variant, mode: UiMode) -> Result<Self, String> {
        let tree = inventory_layout::merged(assets, layout_file_for(variant, mode), 0);
        Self::from_tree(&tree, assets.profile_for(mode), variant)
    }

    /// Reads an already merged widget tree.
    pub fn from_tree(tree: &Value, profile: &jsonc::Profile, variant: Variant) -> Result<Self, String> {
        if tree.get("type").and_then(Value::as_str) != Some("BankPanel") {
            return Err(format!("{}: no BankPanel", layout_file(variant)));
        }
        let root = profile.resolve(tree.get("fields").unwrap_or(&Value::Null));
        // The basic stash widgets of the Expansion file live in `basicstash_container` (module note).
        let basic = jsonc::find(tree, "basicstash_container").unwrap_or(tree);
        let at_root = |name: &str| jsonc::fields(tree, profile, name);
        let in_basic = |name: &str| jsonc::fields(basic, profile, name);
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

        let g = in_basic("grid").ok_or("no grid widget")?;
        let grid = GridLayout::from_widget(xy(&g), &g);
        let tabs = at_root("BankTabs").map(|f| {
            let frames = |k: &str| -> Vec<i32> {
                f.get(k).and_then(Value::as_array).map(|a| a.iter().map(|v| v.as_i64().unwrap_or(-1) as i32).collect()).unwrap_or_default()
            };
            let inactive_frames = frames("inactiveFrames");
            let active_frames = frames("activeFrames");
            let disabled_frames = frames("disabledFrames");
            let mut labels: Vec<String> = f
                .get("textStrings")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let count = jsonc::num(f.get("tabCount"))
                .map(|n| n.max(0.) as usize)
                .unwrap_or(0)
                .max(inactive_frames.len())
                .max(active_frames.len());
            if labels.len() < count {
                labels.resize(count, String::new());
            }
            let text_style = style_of(f.get("textStyle").unwrap_or(&Value::Null)).align(HAlign::Center, VAlign::Center);
            TabBarLayout {
                at: xy(&f),
                sheet: string(&f, "filename").unwrap_or_default(),
                inactive_frames,
                active_frames,
                disabled_frames,
                labels,
                text_style,
                active_color: jsonc::color_of(f.get("activeTextColor")).unwrap_or(crate::style::WHITE),
                inactive_color: jsonc::color_of(f.get("inactiveTextColor")).unwrap_or(crate::style::WHITE),
                tab_size: jsonc::xy_of(f.get("tabSize")),
                padding: jsonc::xy_of(f.get("tabPadding")),
                message: string(&f, "onSwitchTabMessage").unwrap_or_default(),
            }
        });
        let rect = jsonc::rect_of(root.get("rect"));
        Ok(StashLayout {
            variant,
            anchor: jsonc::xy_of(root.get("anchor")),
            rect,
            panel_scale: jsonc::rect_scale(root.get("rect")),
            click_catcher: at_root("click_catcher").map(|f| jsonc::rect_of(f.get("rect"))).unwrap_or(LRect { x: 0., y: 0., w: rect.w, h: rect.h }),
            background: PanelBackground::find(tree, profile, "background"),
            hinge: image(at_root("LeftHinge")),
            title: text(at_root("title")),
            gold_amount: text(in_basic("gold_amount")),
            withdraw: button(in_basic("gold_withdraw")),
            close: button(at_root("close")),
            grid,
            tabs,
        })
    }
}

/// Where an item is, for a stash request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StashPlace {
    /// A stash cell (the item's top-left cell).
    Stash { column: u8, row: u8 },
    /// A bag cell or a body location of the player inventory.
    Inventory(Location),
}

/// One item move the product validates and sends (pick up, then place into the stash page 4 or the inventory).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StashMove {
    /// the server's unit id
    pub item_id: u32,
    pub from: StashPlace,
    pub to: StashPlace,
}

/// A stash cell click that asks the host to place the server's cursor item on page 4
/// ([`StashPanel::take_cursor_place`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StashCursorPlace {
    /// the cursor item id the panel was given
    pub item_id: u32,
    /// the footprint's top-left stash cell
    pub column: u8,
    pub row: u8,
}

/// The carried item's target under the pointer in the last drawn frame ([`StashPanel::placement_feedback`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StashFeedback {
    /// the carried item (stash selection, inventory selection or server cursor item)
    pub item_id: u32,
    /// the stash footprint's top-left cell, or the inventory place a click there names
    pub to: StashPlace,
    /// screen rect of the highlight: the stored swap target, proposed footprint or slot
    pub area: Rect,
    pub verdict: Verdict,
}

/// What a panel frame asks the product to do. Nothing here has changed any item or the gold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StashEvent {
    Move(StashMove),
    /// `BankPanelMessage:Close` (the panel is already closed locally; the product ends the stash interaction).
    Close,
    /// `BankPanelMessage:Withdraw` (the product opens its gold dialog with [`max_withdraw`]).
    Withdraw,
}

/// One frame's published state.
pub struct StashFrame<'a> {
    /// The stash grid as the server publishes it: `size` = the server's stash grid, `items` at `Location::Bag` cells
    /// (stash cells), `equipment` empty.
    pub stash: &'a Inventory<'a>,
    /// `STAT_GOLDBANK`; None = not known, nothing is drawn
    pub gold_bank: Option<u32>,
    /// The item the inventory panel carries ([`crate::inventory::InventoryPanel::selected_item`]), with its published
    /// inventory place; None = nothing.
    pub carried: Option<Item<'a>>,
    /// The open inventory panel, for a stash item put into the inventory; None = the inventory takes no drop.
    pub inventory: Option<(&'a InventoryLayout, &'a Inventory<'a>)>,
}

/// Published Horadric Cube state for the embedded cube on advanced stash tabs.
pub struct EmbeddedCubeFrame<'a> {
    pub cube: &'a Inventory<'a>,
    pub carried: Option<Item<'a>>,
    pub transmute_ready: bool,
    pub red_items: &'a [u32],
    pub item_visuals: &'a inventory::ItemVisuals,
}

/// The direction of a gold dialog opened from the stash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoldTransfer {
    Withdraw,
    Deposit,
}

impl GoldTransfer {
    /// The dialog title's installed string. panels HOOK: reference capture 18 titles the deposit dialog "Deposit"
    /// (`strGoldDeposit`), not the classic question `strBankGoldDeposit`; Withdraw follows by symmetry (HYPOTHESIS).
    pub fn title(self) -> &'static str {
        match self {
            Self::Withdraw => "@strGoldWithdraw",
            Self::Deposit => "@strGoldDeposit",
        }
    }
}

/// `UNITS_GetInventoryGoldLimit`: 10000 x level.
pub fn inventory_gold_limit(level: u32) -> u64 {
    10_000 * u64::from(level)
}

/// The 1.14d stash gold limit (`STAT_GOLDBANK` maximum): 2,500,000 at every level since patch 1.13c.
pub const STASH_GOLD_LIMIT: u64 = 2_500_000;

/// `UNITS_GetStashGoldLimit` for the 1.14d game: [`STASH_GOLD_LIMIT`] at every level. The pre-1.13c level formula
/// (50000 x (level / 10 + 1) up to level 30, else 50000 x (level / 2 + 1)) capped a level 38 deposit at 1,000,000
/// while the server took gold up to 2,500,000.
pub fn stash_gold_limit(_level: u32) -> u64 {
    STASH_GOLD_LIMIT
}

/// The most gold a withdraw moves: min(gold bank, inventory limit - gold). None until all three are published.
pub fn max_withdraw(gold: Option<u32>, gold_bank: Option<u32>, level: Option<u32>) -> Option<u32> {
    let room = inventory_gold_limit(level?).saturating_sub(u64::from(gold?));
    Some(u64::from(gold_bank?).min(room) as u32)
}

/// The most gold a deposit moves: min(gold, stash limit - gold bank). The server takes a larger amount too and moves
/// only what fits; the dialog offers what will move. None until gold and gold bank are published; the level does not
/// change the 1.14d limit and is kept for the callers.
pub fn max_deposit(gold: Option<u32>, gold_bank: Option<u32>, level: Option<u32>) -> Option<u32> {
    let room = stash_gold_limit(level.unwrap_or(0)).saturating_sub(u64::from(gold_bank?));
    Some(u64::from(gold?).min(room) as u32)
}

/// Why a stash gold transfer cannot move any gold right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoldTransferRefusal {
    NoCarriedGold,
    StashFull,
    WithdrawOnly,
    NoStashGold,
    CarriedGoldFull,
}

impl GoldTransferRefusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::NoCarriedGold => "No carried gold to deposit.",
            Self::StashFull => "Stash gold limit reached.",
            Self::WithdrawOnly => "This stash tab is withdraw-only.",
            Self::NoStashGold => "No gold in stash to withdraw.",
            Self::CarriedGoldFull => "Carried gold limit reached.",
        }
    }
}

/// Classifies why a stash deposit or withdraw is blocked (`None` when a positive amount can move or limits are unknown).
pub fn gold_transfer_refusal(
    direction: GoldTransfer,
    carried: Option<u32>,
    bank: Option<u32>,
    level: Option<u32>,
    withdraw_only: bool,
) -> Option<GoldTransferRefusal> {
    match direction {
        GoldTransfer::Deposit => {
            if withdraw_only {
                return Some(GoldTransferRefusal::WithdrawOnly);
            }
            if carried == Some(0) {
                return Some(GoldTransferRefusal::NoCarriedGold);
            }
            if max_deposit(carried, bank, level) == Some(0) {
                return Some(GoldTransferRefusal::StashFull);
            }
            None
        }
        GoldTransfer::Withdraw => {
            if bank == Some(0) {
                return Some(GoldTransferRefusal::NoStashGold);
            }
            if max_withdraw(carried, bank, level) == Some(0) {
                return Some(GoldTransferRefusal::CarriedGoldFull);
            }
            None
        }
    }
}

fn cells(column: u8, row: u8, size: [u8; 2]) -> Rect {
    Rect::new(column.into(), row.into(), size[0].into(), size[1].into())
}

/// The bag or stash item covering `cell` (an item placed outside the grid is ignored).
fn item_at<'a>(grid: &'a Inventory<'a>, cell: (u8, u8)) -> Option<&'a Item<'a>> {
    grid.items.iter().find(|item| match item.location {
        Location::Bag { column, row } => cells(column, row, item.size).contains([f32::from(cell.0), f32::from(cell.1)]),
        Location::Equipment(_) => false,
    })
}

/// True when `size` at `column`, `row` lies inside the grid and no other item (than `moving`) overlaps it.
pub fn fits(grid: &Inventory<'_>, moving: u32, size: [u8; 2], column: u8, row: u8) -> bool {
    if size.contains(&0) {
        return false;
    }
    let bounds = cells(column, row, size);
    if bounds.right() > f32::from(grid.size[0]) || bounds.bottom() > f32::from(grid.size[1]) {
        return false;
    }
    grid.items.iter().filter(|other| other.id != moving).all(|other| {
        let Location::Bag { column, row } = other.location else { return true };
        let overlap = bounds.intersect(&cells(column, row, other.size));
        overlap.w == 0. || overlap.h == 0.
    })
}

/// The one item of `grid` (other than `moving`) a `size` footprint at (`column`, `row`) inside the grid overlaps, if it
/// overlaps exactly one. Used by the placement widgets to identify a 0x1F swap partner.
pub fn swap_target(grid: &Inventory<'_>, moving: u32, size: [u8; 2], column: u8, row: u8) -> Option<u32> {
    if size.contains(&0) {
        return None;
    }
    let bounds = cells(column, row, size);
    if bounds.right() > f32::from(grid.size[0]) || bounds.bottom() > f32::from(grid.size[1]) {
        return None;
    }
    let mut under = grid.items.iter().filter(|other| other.id != moving).filter(|other| {
        let Location::Bag { column, row } = other.location else { return false };
        let overlap = bounds.intersect(&cells(column, row, other.size));
        overlap.w > 0. && overlap.h > 0.
    });
    match (under.next(), under.next()) {
        (Some(only), None) => Some(only.id),
        _ => None,
    }
}

/// The top-left cell of a `size` footprint centred on `cursor`, kept inside `count` cells (the inventory panel's
/// placement rule). `first` is the screen rect of cell (0, 0).
pub fn footprint_at(cursor: [f32; 2], first: Rect, size: [u8; 2], count: [u8; 2]) -> (u8, u8) {
    inventory::centred_footprint(cursor, first, size, count)
}

/// The usable stash grid: the published server grid capped at the layout's art grid (module note).
pub fn usable_cells(layout: &StashLayout, stash: &Inventory<'_>) -> [u8; 2] {
    [layout.grid.cells[0].min(stash.size[0]), layout.grid.cells[1].min(stash.size[1])]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ItemPressCarry {
    Empty,
    Server(ServerCursor),
    Inventory { id: u32, from: Location, size: [u8; 2] },
    Stash { id: u32, from: Location, size: [u8; 2] },
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum View {
    #[default]
    Legacy,
    Confirmed(Option<(usize, u8)>),
}

impl View {
    fn matches(self, target: (usize, u8)) -> bool {
        match self {
            Self::Legacy => target == (PERSONAL, 0),
            Self::Confirmed(page) => page == Some(target),
        }
    }
}

#[derive(Default)]
pub struct StashPanel {
    open: bool,
    view: View,
    active_widget: Option<crate::ui::Id>,
    target: (usize, u8),
    navigation: Option<TabsEvent>,
    advanced_click: Option<AdvancedClick>,
    advanced_drop_click: bool,
    /// The server's open identity for the visible Personal page.
    opened: Option<u32>,
    /// Some published own items could not be represented by the footprint view.
    incomplete_footprints: bool,
    item_press: Option<(ItemPressCarry, [u8; 2])>,
    /// the stash item on the cursor: id and its published cell
    selected: Option<(u32, (u8, u8))>,
    confirmed_pickup: bool,
    pickup: Option<u32>,
    /// Item id and its full painted screen footprint, cleared together on any hover reset.
    hovered: Option<(u32, Rect)>,
    /// a modal over the panel (the gold dialog) takes the input; the panel is still drawn
    blocked: bool,
    /// the server's confirmed cursor item (module note): no local carry while it exists
    server_cursor: Option<ServerCursor>,
    /// the stash cell click that asked to place the server cursor item, until the host takes it
    cursor_place: Option<StashCursorPlace>,
    /// the carried item's target under the pointer in the last drawn frame (module note)
    feedback: Option<StashFeedback>,
    feedback_style: Option<FeedbackStyle>,
    palette_act: Option<u8>,
    palette_style: Option<FeedbackStyle>,
    /// The stored-item fills of the same palette (retail 13..16: blue, red when unusable).
    palette_fills: Option<inventory::CellFills>,
    /// Stash items drawn with the unusable fill (unmet requirements or broken), set by the host each frame.
    red_items: Vec<u32>,
    /// Per-item ethereal translucency and quantity badges for drawn and carried stash items.
    item_visuals: inventory::ItemVisuals,
    embedded_cube: EmbeddedCubeState,
    /// The Shared / Gems / Materials / Runes tabs behind a server capability (`stash_tabs`).
    pub tabs: crate::stash_tabs::StashTabs,
}

impl StashPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The panel's screen rect (for the host's covered areas, like `inventory::panel_rect`).
    pub fn bounds(ui: &Ui<'_>, layout: &StashLayout) -> Rect {
        layout.transform_for_ui(ui).bounds(layout.rect, layout.click_catcher)
    }

    /// Opens or closes the panel locally (the product opens it on the server's stash answer, module note).
    pub fn set_open(&mut self, open: bool) {
        if self.open != open {
            self.open = open;
            self.selected = None;
            self.embedded_cube.clear_all();
            self.clear_grid_input();
        }
    }

    /// Bind the visible Personal page and its footprint view to the server open.
    pub fn set_page(&mut self, opened: Option<u32>, incomplete_footprints: bool) {
        if self.opened != opened {
            self.opened = opened;
            self.selected = None;
            self.embedded_cube.clear_all();
            self.clear_grid_input();
        }
        if self.incomplete_footprints != incomplete_footprints {
            self.incomplete_footprints = incomplete_footprints;
            self.feedback = None;
        }
    }

    fn clear_grid_input(&mut self) {
        self.navigation = None;
        self.advanced_click = None;
        self.advanced_drop_click = false;
        self.pickup = None;
        self.hovered = None;
        self.tabs.clear_hovered_slot();
        self.item_press = None;
        self.cursor_place = None;
        self.feedback = None;
        self.embedded_cube.clear_input();
    }

    /// The server's confirmed cursor item for the next drawn frames (`None` = an empty server cursor). While it is
    /// some, the local carry is dropped and nothing is picked; a stash cell click asks to place it (module note).
    pub fn set_server_cursor(&mut self, item: Option<ServerCursor>) {
        if self.server_cursor != item {
            // If 0x19 confirms the locally lifted inventory item onto the
            // server cursor while the user is mid-click on a stash cell, keep the press alive for that same item.
            let upgraded_press = match (self.item_press, item) {
                (Some((ItemPressCarry::Inventory { id, .. }, count)), Some(cursor)) if cursor.id == id => {
                    Some((ItemPressCarry::Server(cursor), count))
                }
                _ => None,
            };
            let keep_cube_press = self.embedded_cube.grid_pressed && item.is_some();
            self.clear_grid_input();
            self.item_press = upgraded_press;
            self.embedded_cube.grid_pressed = keep_cube_press;
            self.server_cursor = item;
        }
        if item.is_some() {
            self.selected = None;
            self.embedded_cube.selected = None;
        } else {
            self.embedded_cube.cursor_place = None;
        }
    }

    /// The stash cell click that asked to place the server cursor item on page 4 (module note), once.
    pub fn take_cursor_place(&mut self) -> Option<StashCursorPlace> {
        self.cursor_place.take().filter(|_| self.grid_active())
    }

    /// The carried item's target under the pointer in the last drawn frame and its verdict (module note).
    pub fn placement_feedback(&self) -> Option<StashFeedback> {
        self.feedback
    }

    /// Use the original palette for the confirmed zero-based act. The panel reads it once per act change.
    pub fn follow_act_palette(&mut self, assets: &Assets, act: Option<u8>) {
        let act = act.filter(|act| *act < 5);
        if self.palette_act != act {
            self.palette_act = act;
            self.palette_fills = act.and_then(|act| {
                let bytes = assets.read_game_file(&format!("data/global/palette/act{}/pal.pl2", act + 1)).ok()?;
                inventory::CellFills::from_palette(&bytes)
            });
            self.palette_style = self.palette_fills.map(|fills| fills.feedback());
        }
    }

    /// Stash items to draw with the unusable fill this frame (unmet requirements or broken).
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

    /// Override the grid colours. A panel without a palette or override draws no highlight.
    pub fn set_feedback_style(&mut self, style: Option<FeedbackStyle>) {
        self.feedback_style = style;
    }

    fn grid_active(&self) -> bool {
        self.open
            && self.target == self.tabs.target()
            && (self.target.0 <= SHARED || self.target.0 == NAMED_TAB_VIEW)
            && self.view.matches(self.target)
    }

    /// Preview placement at a stash footprint's top-left cell. For a server cursor item, exactly one visible
    /// overlap previews a swap. A local carry from stash or inventory requires a free footprint.
    /// Returns `None` with nothing carried, a closed panel, or a cell outside the published grid.
    pub fn placement_stash(&self, stash: &Inventory<'_>, carried: Option<&Item<'_>>, cell: (u8, u8)) -> Option<Verdict> {
        if !self.grid_active() || cell.0 >= stash.size[0] || cell.1 >= stash.size[1] {
            return None;
        }
        if self.incomplete_footprints && (self.server_cursor.is_some() || carried.is_some() || self.selection(stash).is_some()) {
            return Some(Verdict::Rejected);
        }
        let verdict = |ok: bool| if ok { Verdict::Accepted } else { Verdict::Rejected };
        if let Some(cursor) = self.server_cursor {
            // The host's planner: a free footprint is placed (0x18), one stash item under it is swapped (0x1F).
            return Some(match cursor.size {
                Some(size) if fits(stash, cursor.id, size, cell.0, cell.1) => Verdict::Accepted,
                Some(size) if swap_target(stash, cursor.id, size, cell.0, cell.1).is_some() => Verdict::Swap,
                _ => Verdict::Rejected,
            });
        }
        let (id, size) = match (carried, self.selection(stash)) {
            // An inventory carry while the stash carries one is never requested.
            (Some(_), Some(_)) => return Some(Verdict::Rejected),
            (Some(item), None) => (item.id, item.size),
            (None, Some(item)) => (item.id, item.size),
            (None, None) => return None,
        };
        Some(verdict(fits(stash, id, size, cell.0, cell.1)))
    }

    /// What a click on the open inventory panel's `target` would do with the stash's carried item: a free bag
    /// footprint or an empty body location of the inventory. `None` without a stash carry (the server cursor item
    /// over the inventory is the inventory panel's). Changes nothing.
    pub fn placement_inventory(&self, stash: &Inventory<'_>, inventory: &Inventory<'_>, target: Location) -> Option<Verdict> {
        if !self.open {
            return None;
        }
        let item = self.selection(stash)?;
        let free = match target {
            Location::Bag { column: c, row: r } => fits(inventory, item.id, item.size, c, r),
            Location::Equipment(slot) => {
                inventory.equipment.iter().any(|s| s.id == slot)
                    && !inventory.items.iter().any(|other| other.location == Location::Equipment(slot))
            }
        };
        Some(if free { Verdict::Accepted } else { Verdict::Rejected })
    }

    /// While `blocked` (the gold dialog is open) the panel draws but takes no clicks or hover.
    pub fn block_input(&mut self, blocked: bool) {
        self.blocked = blocked;
        if blocked {
            self.clear_grid_input();
        }
    }

    /// Drop any locally carried stash item and pending grid press (e.g. when a host shortcut claims the press).
    pub fn clear_local_selection(&mut self) {
        self.selected = None;
        self.embedded_cube.clear_all();
        self.clear_grid_input();
    }

    /// The item under the cursor in the last drawn frame (for the product's item description box).
    pub fn hovered_item(&self) -> Option<u32> {
        self.hovered.map(|(id, _)| id)
    }

    /// Embedded Horadric Cube item under the cursor in the last drawn frame.
    pub fn hovered_cube_item(&self) -> Option<u32> {
        self.embedded_cube.hovered.map(|(id, _)| id)
    }

    /// Screen footprint of the hovered embedded cube item from the last drawn frame.
    pub fn hovered_cube_tooltip_anchor(&self, item_id: u32) -> Option<Rect> {
        let (id, area) = self.embedded_cube.hovered?;
        (id == item_id).then_some(area)
    }

    /// Selected embedded cube item while it still matches the published cube.
    pub fn selected_cube_item(&self, cube: &Inventory<'_>) -> Option<u32> {
        self.embedded_cube.selection(cube).map(|item| item.id)
    }

    /// True while an embedded cube item is carried on the cursor.
    pub fn carrying_cube(&self, cube: &Inventory<'_>) -> bool {
        self.open && self.embedded_cube.selection(cube).is_some()
    }

    /// Embedded cube move or transmute emitted in the last drawn frame, once.
    pub fn take_cube_event(&mut self) -> Option<CubeEvent> {
        self.embedded_cube.event.take()
    }

    /// Embedded cube cell click that asked to place the server cursor item on page 3, once.
    pub fn take_cube_cursor_place(&mut self) -> Option<CubeCursorPlace> {
        self.embedded_cube.cursor_place.take()
    }

    /// Advanced stash slot code and screen rect hovered in the last drawn frame.
    pub fn hovered_slot(&self) -> Option<(&str, Rect)> {
        self.tabs.hovered_slot()
    }

    /// The same footprint whichever cell of the item is under the pointer.
    pub fn hovered_tooltip_anchor(&self, item_id: u32) -> Option<Rect> {
        let (id, area) = self.hovered?;
        (id == item_id).then_some(area)
    }

    /// The stash item on the cursor, while it still matches the published stash.
    pub fn selected_item(&self, stash: &Inventory<'_>) -> Option<u32> {
        self.selection(stash).map(|item| item.id)
    }

    /// loadperf Report 70: fast check whether the stash holds any local item selection.
    pub fn has_selection(&self) -> bool {
        self.selected.is_some()
    }

    /// True while a stash item is on the cursor: the host blocks the inventory panel's input (module note).
    pub fn carrying(&self, stash: &Inventory<'_>) -> bool {
        self.selection(stash).is_some()
    }

    /// The connected host waits for a server cursor instead of drawing a provisional stash carry.
    pub fn set_confirmed_pickup(&mut self, enabled: bool) {
        if self.confirmed_pickup != enabled {
            self.confirmed_pickup = enabled;
            self.selected = None;
            self.clear_grid_input();
        }
    }

    pub fn take_pickup(&mut self) -> Option<u32> {
        self.pickup.take().filter(|_| self.grid_active())
    }

    fn selection<'a>(&self, stash: &'a Inventory<'a>) -> Option<&'a Item<'a>> {
        if !self.grid_active() {
            return None;
        }
        let (id, (column, row)) = self.selected?;
        stash.items.iter().find(|item| item.id == id && item.location == Location::Bag { column, row })
    }

    /// A click on stash cell `cell` (for a carried item: the footprint's top-left cell). `carried` is the item the
    /// inventory panel carries. Changes no item.
    pub fn activate_stash(&mut self, stash: &Inventory<'_>, carried: Option<&Item<'_>>, cell: (u8, u8)) -> Option<StashMove> {
        if !self.grid_active() || cell.0 >= stash.size[0] || cell.1 >= stash.size[1] {
            return None;
        }
        if let Some(cursor) = self.server_cursor {
            // The host chooses page-4 place or swap from confirmed state.
            self.cursor_place = Some(StashCursorPlace { item_id: cursor.id, column: cell.0, row: cell.1 });
            return None;
        }
        let to = StashPlace::Stash { column: cell.0, row: cell.1 };
        // The feedback's rule (`placement_stash`): only an accepted footprint is requested.
        let accepted = self.placement_stash(stash, carried, cell) == Some(Verdict::Accepted);
        if let Some(item) = carried {
            if self.selection(stash).is_some() {
                return None;
            }
            return accepted.then_some(StashMove { item_id: item.id, from: StashPlace::Inventory(item.location), to });
        }
        if let Some(item) = self.selection(stash).copied() {
            let Location::Bag { column, row } = item.location else { return None };
            if (column, row) == cell {
                self.selected = None;
                return None;
            }
            return accepted.then_some(StashMove { item_id: item.id, from: StashPlace::Stash { column, row }, to });
        }
        if let Some(item) = item_at(stash, cell)
            && let Location::Bag { column, row } = item.location
        {
            if self.confirmed_pickup {
                self.pickup = Some(item.id);
            } else {
                self.selected = Some((item.id, (column, row)));
            }
        }
        None
    }

    /// A click on the open inventory panel while a stash item is carried: a free bag footprint (top-left `target`) or an
    /// empty body location. Changes no item.
    pub fn activate_inventory(&mut self, stash: &Inventory<'_>, inventory: &Inventory<'_>, target: Location) -> Option<StashMove> {
        if !self.open {
            return None;
        }
        let item = self.selection(stash).copied()?;
        let Location::Bag { column, row } = item.location else { return None };
        let free = self.placement_inventory(stash, inventory, target) == Some(Verdict::Accepted);
        free.then_some(StashMove { item_id: item.id, from: StashPlace::Stash { column, row }, to: StashPlace::Inventory(target) })
    }

    /// Draws the open panel of `layout` with this frame's published state and handles its clicks.
    pub fn draw(&mut self, ui: &mut Ui<'_>, layout: &StashLayout, frame: &StashFrame<'_>) -> Option<StashEvent> {
        self.draw_view(ui, layout, frame, None, View::Legacy, (false, false))
    }

    /// Like [`Self::draw`], also rendering and handling the embedded Horadric Cube on advanced tabs.
    pub fn draw_with_cube(
        &mut self, ui: &mut Ui<'_>, layout: &StashLayout, frame: &StashFrame<'_>, cube: Option<&EmbeddedCubeFrame<'_>>,
    ) -> Option<StashEvent> {
        self.draw_view(ui, layout, frame, cube, View::Legacy, (false, false))
    }

    /// Supply the inventory and gold for exactly the confirmed (tab, zero-based page).
    /// Use page zero outside Shared and None while pending. Consume requests immediately after drawing.
    pub fn draw_confirmed(
        &mut self, ui: &mut Ui<'_>, layout: &StashLayout, frame: &StashFrame<'_>,
        confirmed: Option<(usize, u8)>, ctrl: bool, shift: bool,
    ) -> Option<StashEvent> {
        self.draw_view(ui, layout, frame, None, View::Confirmed(confirmed), (ctrl, shift))
    }

    /// Like [`Self::draw_confirmed`], also rendering and handling the embedded Horadric Cube on advanced tabs.
    pub fn draw_confirmed_with_cube(
        &mut self, ui: &mut Ui<'_>, layout: &StashLayout, frame: &StashFrame<'_>, cube: Option<&EmbeddedCubeFrame<'_>>,
        confirmed: Option<(usize, u8)>, ctrl: bool, shift: bool,
    ) -> Option<StashEvent> {
        self.draw_view(ui, layout, frame, cube, View::Confirmed(confirmed), (ctrl, shift))
    }

    pub fn take_navigation(&mut self) -> Option<TabsEvent> {
        self.navigation.take().filter(|_| self.target == self.tabs.target())
    }

    pub fn take_advanced_click(&mut self) -> Option<AdvancedClick> {
        self.advanced_click.take().filter(|_| self.target == self.tabs.target())
    }

    /// True once when an active advanced stash tab received a click outside tab, close and selector controls.
    pub fn take_advanced_drop_click(&mut self) -> bool {
        std::mem::take(&mut self.advanced_drop_click) && self.target == self.tabs.target()
    }

    fn draw_view(
        &mut self,
        ui: &mut Ui<'_>,
        layout: &StashLayout,
        frame: &StashFrame<'_>,
        embedded_cube: Option<&EmbeddedCubeFrame<'_>>,
        view: View,
        modifiers: (bool, bool),
    ) -> Option<StashEvent> {
        self.navigation = None;
        self.advanced_click = None;
        self.advanced_drop_click = false;
        self.embedded_cube.event = None;
        self.embedded_cube.cursor_place = None;
        if self.view != view || self.target != self.tabs.target() {
            self.view = view;
            self.target = self.tabs.target();
            self.selected = None;
            self.embedded_cube.clear_all();
            self.clear_grid_input();
            if ui.st.active == self.active_widget {
                ui.st.active = None;
            }
        }
        let previous = ui.st.active;
        let was = ui.blocked;
        ui.blocked |= self.blocked;
        let transform = layout.transform_for_ui(ui);
        let event = transform.paint(ui, |ui| self.draw_panel(ui, layout, frame, embedded_cube, transform, modifiers));
        if ui.st.active != previous {
            self.active_widget = ui.st.active;
        }
        ui.blocked = was;
        if self.blocked {
            self.hovered = None;
            self.tabs.clear_hovered_slot();
            self.embedded_cube.hovered = None;
        }
        event
    }

    fn shown_gold(&self, frame: &StashFrame<'_>) -> Option<u32> {
        if self.grid_active() && self.target.0 <= SHARED {
            frame.gold_bank
        } else if self.view == View::Legacy {
            self.tabs.gold()
        } else {
            None
        }
    }

    /// Ensures the Expansion stash tab layout (including advanced material slots) is loaded even while closed.
    pub fn ensure_expansion_tabs_loaded(&mut self, assets: &Assets) {
        self.ensure_expansion_tabs_loaded_for(assets, UiMode::Hd);
    }

    pub fn ensure_expansion_tabs_loaded_for(&mut self, assets: &Assets, mode: UiMode) {
        self.tabs.load_from_assets_for(assets, layout_file_for(Variant::Expansion, mode), mode);
    }

    fn navigate(&mut self, ui: &mut Ui<'_>, event: TabsEvent) {
        self.selected = None;
        self.embedded_cube.clear_all();
        self.clear_grid_input();
        self.target = self.tabs.target();
        self.navigation = Some(event);
        ui.st.tip = None;
        ui.st.hovered = None;
        ui.st.active = None;
    }

    fn draw_panel(
        &mut self,
        ui: &mut Ui<'_>,
        layout: &StashLayout,
        frame: &StashFrame<'_>,
        embedded_cube: Option<&EmbeddedCubeFrame<'_>>,
        transform: PanelTransform,
        modifiers: (bool, bool),
    ) -> Option<StashEvent> {
        if !self.open {
            self.tabs.clear_hovered_slot();
            self.embedded_cube.hovered = None;
            return None;
        }
        let stash = frame.stash;
        let mut event = None;
        self.hovered = None;
        self.feedback = None;

        let catcher = transform.rect(layout.click_catcher);
        let catcher_clicked = ui.interact(id(&["stash", "click_catcher"]), catcher, true).clicked;

        // The extra tabs' widgets (Expansion) and the chosen tab's background.
        if layout.tabs.is_some() {
            self.tabs.load_from_assets_for(ui.assets, layout_file_for(layout.variant, ui.mode), ui.mode);
        }
        if let Some(bg) = self.tabs.background(layout.background.as_ref()) {
            bg.draw(ui, transform, [1.; 4]);
        }
        if let Some(hinge) = &layout.hinge {
            let p = transform.point(hinge.at);
            inventory::draw_image(ui, hinge, p);
        }
        if let Some(title) = &layout.title {
            let (text, area) = (ui.assets.text(&title.text), transform.rect(title.rect));
            if !text.is_empty() {
                let style = mode_text_style(ui, title.style);
                ui.text(&text, &style, area);
            }
        }
        let mut tab_clicked = false;
        let mut over_tab = false;
        if let Some(tabs) = &layout.tabs {
            let polish = std::env::var("D2R_STASH_TAB_POLISH").map_or(true, |v| v.trim() != "0");
            for (index, label) in tabs.labels.iter().enumerate() {
                let area = transform.rect(tabs.tab_rect(index));
                over_tab |= area.contains(ui.input.cursor);
                let text = ui.assets.text(label);
                if let Some(event) = self.tabs.click_slot(ui, tabs, index, &text, area) {
                    tab_clicked = true;
                    self.navigate(ui, event);
                }
                let state = self.tabs.slot_state(tabs, index, &text);
                if let Some(f) = tabs.frame(index, state) {
                    ui.image(&tabs.sheet, f, [area.x, area.y], [1.; 4]);
                }
                if tabs.draws_label(state, &text) {
                    let mut style = mode_text_style(ui, tabs.text_style);
                    style.color = if state == TabState::Active { tabs.active_color } else { tabs.inactive_color };
                    ui.text(&text, &style, area);
                }
                if polish {
                    let tip_text = if state == TabState::Disabled {
                        let unavailable = ui.assets.text("@stashTabUnavailable");
                        (!unavailable.is_empty() && unavailable != "@stashTabUnavailable").then_some(unavailable)
                    } else {
                        self.tabs.slot_named(tabs, index, &text).and_then(|named| self.tabs.named_hint(named))
                    };
                    if let Some(tip_text) = tip_text {
                        let tip = crate::options::tip_style(ui, &serde_json::Value::Null);
                        let scale = ui.mode.scale_for(ui.h);
                        let panel_scale = std::mem::replace(&mut ui.scale, scale);
                        ui.tooltip(id(&["stash", "tab_tip", &index.to_string()]), area, &tip_text, &tip);
                        ui.scale = panel_scale;
                    }
                }
            }
        }
        let modifiers = self.view.matches(self.target).then_some(modifiers);
        let cube_ctx = embedded_cube.map(|cube_frame| EmbeddedCubeDrawCtx {
            frame: cube_frame,
            state: &mut self.embedded_cube,
            server_cursor: self.server_cursor,
            fills: self.palette_fills,
            feedback_style: self.feedback_style.or(self.palette_style),
        });
        let slots_out = self.tabs.draw_slots(ui, transform, modifiers, cube_ctx);
        self.advanced_click = slots_out.click;
        if let Some(request) = slots_out.event {
            self.navigate(ui, request);
        }
        let shown_gold = self.shown_gold(frame);
        if let (Some(gold), Some(amount)) = (shown_gold, &layout.gold_amount) {
            let area = transform.rect(amount.rect);
            let mut style = mode_text_style(ui, amount.style);
            if ui.mode.is_classic() && amount.rect.h <= 0. {
                style.v = VAlign::Top;
            }
            ui.text(&gold.to_string(), &style, area);
        }
        if let (Some(b), true) = (&layout.withdraw, self.grid_active() && self.target.0 <= SHARED) {
            let p = transform.point(b.at);
            if inventory::button_enabled(ui, "stash.gold_withdraw", b, p, true) {
                event = Some(StashEvent::Withdraw);
            }
        }
        let mut over_close = false;
        if let Some(b) = &layout.close {
            let p = transform.point(b.at);
            if let Some(sheet) = ui.sheet(&b.sheet) {
                let (fw, fh) = sheet.frame_size(b.frames().normal);
                let close_rect = Rect::new(p[0], p[1], ui.px(fw as f32), ui.px(fh as f32));
                over_close = close_rect.contains(ui.input.cursor);
            }
            if inventory::button_enabled(ui, "stash.close", b, p, true) {
                self.set_open(false);
                return Some(StashEvent::Close);
            }
        }
        if !self.grid_active() {
            if let (Some(cube_frame), Some((inv_layout, inv))) = (embedded_cube, frame.inventory)
                && let Some(item) = self.embedded_cube.selection(cube_frame.cube).copied()
            {
                let inv_transform = inv_layout.transform_for_ui(ui);
                let bag = &inv_layout.grid;
                let bag_count = [bag.cells[0].min(inv.size[0]), bag.cells[1].min(inv.size[1])];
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
                    if let (Some((to, area)), Some(style)) = (hover, self.feedback_style.or(self.palette_style)) {
                        let free = match to {
                            Location::Bag { column, row } => fits(inv, item.id, item.size, column, row),
                            Location::Equipment(slot) => {
                                inv.equipment.iter().any(|s| s.id == slot)
                                    && !inv.items.iter().any(|other| other.location == Location::Equipment(slot))
                            }
                        };
                        let verdict = if free { Verdict::Accepted } else { Verdict::Rejected };
                        ui.top.rect(area, style.color(verdict));
                    }
                }
                let mut target = None;
                if ui.interact(id(&["stash", "cube", "to_inventory", "bag"]), bag.bounds(), true).clicked
                    && let Some(hit) = bag.hit(ui.input.cursor)
                {
                    let (c, r) = bag.centered(ui.input.cursor, hit, item.size);
                    target = Some(Location::Bag { column: c, row: r });
                }
                for slot in &inv_layout.slots {
                    if ui.interact(id(&["stash", "cube", "to_inventory", "slot"]) ^ u64::from(slot.body_loc), inv_transform.rect(slot.rect), true).clicked {
                        target = Some(Location::Equipment(slot.body_loc));
                    }
                }
                if let Some(to) = target
                    && let Location::Bag { column, row } = item.location
                {
                    let free = match to {
                        Location::Bag { column: c, row: r } => fits(inv, item.id, item.size, c, r),
                        Location::Equipment(slot) => {
                            inv.equipment.iter().any(|s| s.id == slot)
                                && !inv.items.iter().any(|other| other.location == Location::Equipment(slot))
                        }
                    };
                    if free {
                        self.embedded_cube.event = Some(CubeEvent::Move(CubeMove {
                            item_id: item.id,
                            from: CubePlace::Cube { column, row },
                            to: CubePlace::Inventory(to),
                        }));
                    }
                }
            }
            if let Some(cube_frame) = embedded_cube
                && let Some(item) = self.embedded_cube.selection(cube_frame.cube)
            {
                let area = inventory::cursor_item::area(ui, ui.input.cursor, item.size, layout.grid.cell);
                let visual = cube_frame.item_visuals.get(&item.id).copied().unwrap_or_default();
                let start = ui.mark();
                inventory::draw_item_scaled(ui, item, area, true, visual, 1.0);
                if !ui.blocked {
                    ui.top.quads.extend(ui.list.quads.drain(start..));
                }
            }
            if self.view.matches(self.target)
                && self.tabs.is_advanced(self.tabs.tab())
                && self.tabs.selected_named().is_none()
                && (slots_out.slot_clicked || catcher_clicked)
                && !tab_clicked
                && !slots_out.selector_clicked
                && !over_tab
                && !slots_out.over_selector
                && !over_close
                && !slots_out.over_cube
                && !slots_out.cube_clicked
                && self.embedded_cube.event.is_none()
                && self.embedded_cube.cursor_place.is_none()
            {
                self.advanced_drop_click = true;
            }
            return event;
        }

        // The cells that can receive input are also the source of the highlight and its release target.
        let grid = &layout.grid;
        let count = usable_cells(layout, stash);
        let selection = self.selection(stash).copied();
        if self.selected.is_some() && selection.is_none() {
            // The window can receive a completed move without ever seeing the intervening cursor item.
            self.selected = None;
            self.clear_grid_input();
        }
        let selected = selection.map(|item| item.id);
        let carry = match (self.server_cursor, frame.carried, selection) {
            (Some(item), _, _) => ItemPressCarry::Server(item),
            (None, Some(item), _) => ItemPressCarry::Inventory { id: item.id, from: item.location, size: item.size },
            (None, None, Some(item)) => ItemPressCarry::Stash { id: item.id, from: item.location, size: item.size },
            (None, None, None) => ItemPressCarry::Empty,
        };
        if ui.blocked {
            self.item_press = None;
        } else if ui.input.pressed {
            self.item_press = Some((carry, count));
        }
        let item_click = ui.input.released && self.item_press.take() == Some((carry, count));
        let (carried_id, carried_size) = match carry {
            ItemPressCarry::Empty => (None, None),
            ItemPressCarry::Server(item) => (Some(item.id), item.size),
            ItemPressCarry::Inventory { id, size, .. } | ItemPressCarry::Stash { id, size, .. } => (Some(id), Some(size)),
        };
        let screen_grid = ScreenGrid::new(grid, transform, count);
        let grid_style = self.feedback_style.or(self.palette_style);
        let mut hovered_cell = None;
        let mut clicked = false;
        let cell_id = id(&["stash", "grid"]);
        for row in 0..count[1] {
            for column in 0..count[0] {
                let area = screen_grid.area(column, row, [1, 1]);
                let hit = ui.interact(cell_id ^ u64::from(u16::from_le_bytes([column, row])), area, true);
                if hit.hovered {
                    hovered_cell = Some(((column, row), area));
                }
                clicked |= hit.clicked && item_click;
            }
        }
        for item in stash.items {
            let Location::Bag { column, row } = item.location else { continue };
            if Some(item.id) == selected || !screen_grid.fits(column, row, item.size)
                || !fits(stash, item.id, item.size, column, row)
            {
                continue;
            }
            let area = screen_grid.area(column, row, item.size);
            let under_pointer = hovered_cell.is_some_and(|(cell, _)| cells(column, row, item.size).contains([cell.0.into(), cell.1.into()]));
            if under_pointer && carried_id.is_none() {
                self.hovered = Some((item.id, area));
                if let Some(style) = grid_style {
                    ui.fill(area, style.accepted);
                }
            } else if let Some(fills) = self.palette_fills {
                ui.fill(area, if self.red_items.contains(&item.id) { fills.unusable } else { fills.stored });
            }
            inventory::draw_item_scaled(ui, item, area, false, self.item_visual(item.id), grid.scale);
        }
        if let Some((hit, area)) = hovered_cell {
            let (column, row) = carried_size.map_or(hit, |size| inventory::footprint_from_hit(ui.input.cursor, hit, area, size, count));
            let target = (column, row);
            let size = carried_size.filter(|size| !size.contains(&0)).unwrap_or([1, 1]);
            let inside = size[0] <= count[0] && size[1] <= count[1];
            if let Some(item_id) = carried_id
                && let Some(verdict) = self.placement_stash(stash, frame.carried.as_ref(), target)
            {
                let verdict = if inside { verdict } else { Verdict::Rejected };
                let draw_size = [size[0].min(count[0]), size[1].min(count[1])];
                let mut area = screen_grid.area(column, row, draw_size);
                if verdict == Verdict::Swap
                    && let Some(id) = swap_target(stash, item_id, size, column, row)
                    && let Some(item) = stash.items.iter().find(|item| item.id == id)
                    && let Location::Bag { column, row } = item.location
                {
                    let visible = [item.size[0].min(count[0].saturating_sub(column)), item.size[1].min(count[1].saturating_sub(row))];
                    area = screen_grid.area(column, row, visible);
                }
                self.feedback = Some(StashFeedback { item_id, to: StashPlace::Stash { column, row }, area, verdict });
                if let Some(style) = grid_style {
                    ui.fill(area, style.color(verdict));
                }
            }
            if clicked && inside
                && let Some(request) = self.activate_stash(stash, frame.carried.as_ref(), target)
            {
                event = Some(StashEvent::Move(request));
            }
        }

        // A carried stash item over the open inventory panel (its input is blocked by the host meanwhile).
        if let (Some(item), Some((inv_layout, inv))) = (self.selection(stash).copied(), frame.inventory) {
            let inv_transform = inv_layout.transform_for_ui(ui);
            let bag = &inv_layout.grid;
            let bag_count = [bag.cells[0].min(inv.size[0]), bag.cells[1].min(inv.size[1])];
            let bag = ScreenGrid::new(bag, inv_transform, bag_count);
            let bag_rect = bag.bounds();
            // Placement feedback over the inventory: the bag footprint or the body location under the pointer.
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
                    && let Some(verdict) = self.placement_inventory(stash, inv, to)
                {
                    self.feedback = Some(StashFeedback { item_id: item.id, to: StashPlace::Inventory(to), area, verdict });
                }
            }
            let mut target = None;
            if ui.interact(id(&["stash", "to_inventory", "bag"]), bag_rect, true).clicked
                && let Some(hit) = bag.hit(ui.input.cursor)
            {
                let (c, r) = bag.centered(ui.input.cursor, hit, item.size);
                target = Some(Location::Bag { column: c, row: r });
            }
            for slot in &inv_layout.slots {
                if ui.interact(id(&["stash", "to_inventory", "slot"]) ^ u64::from(slot.body_loc), inv_transform.rect(slot.rect), true).clicked {
                    target = Some(Location::Equipment(slot.body_loc));
                }
            }
            if item_click
                && let Some(request) = target.and_then(|t| self.activate_inventory(stash, inv, t))
            {
                event = Some(StashEvent::Move(request));
            }
            if let (Some(feedback), Some(style)) = (self.feedback, self.feedback_style)
                && matches!(feedback.to, StashPlace::Inventory(_))
            {
                ui.fill(feedback.area, style.color(feedback.verdict));
            }
        }

        // The selected stash item on the cursor (never while the server holds one: the host draws that, module note).
        if let Some(item) = self.selection(stash) {
            let area = inventory::cursor_item::area(ui, ui.input.cursor, item.size, grid.cell);
            // Inventory draws after Stash. Keep the held sprite above its art unless a modal blocks input.
            let start = ui.mark();
            inventory::draw_item_scaled(ui, item, area, true, self.item_visual(item.id), 1.0);
            if !ui.blocked {
                ui.top.quads.extend(ui.list.quads.drain(start..));
            }
        }
        event
    }
}

impl StashPanel {
    /// Where the panel draws the socket pictures of stash item `item_id` now
    /// ([`inventory::SocketArea`], the grid's `gemSocketFilename`): only an item the panel draws (inside the art grid,
    /// fitting, not on the cursor), and none while any item is carried (HYPOTHESIS, `inventory` module note).
    pub fn socket_area<'l>(&self, layout: &'l StashLayout, frame: &StashFrame<'_>, item_id: u32) -> Option<inventory::SocketArea<'l>> {
        let stash = frame.stash;
        if !self.grid_active() || self.selection(stash).is_some() || self.server_cursor.is_some() || frame.carried.is_some() {
            return None;
        }
        let item = stash.items.iter().find(|item| item.id == item_id)?;
        let Location::Bag { column, row } = item.location else { return None };
        let count = usable_cells(layout, stash);
        let inside_art =
            u16::from(column) + u16::from(item.size[0]) <= u16::from(count[0]) && u16::from(row) + u16::from(item.size[1]) <= u16::from(count[1]);
        if !inside_art || !fits(stash, item.id, item.size, column, row) {
            return None;
        }
        let area = layout.grid.footprint(column, row, item.size);
        Some(inventory::SocketArea { sheet: layout.grid.gem_socket.as_deref()?, area, size: item.size })
    }

    /// Draws the socket pictures of stash item `item_id` over the panel drawn this frame
    /// ([`inventory::draw_socket_area`]); the host calls it after [`StashPanel::draw`] for [`StashPanel::hovered_item`].
    /// Returns the pictures drawn.
    pub fn draw_sockets(
        &self,
        ui: &mut Ui<'_>,
        layout: &StashLayout,
        frame: &StashFrame<'_>,
        item_id: u32,
        pictures: &[inventory::SocketPicture<'_>],
    ) -> usize {
        let Some(at) = self.socket_area(layout, frame, item_id) else { return 0 };
        let transform = layout.transform_for_ui(ui);
        transform.paint(ui, |ui| inventory::draw_socket_area(ui, transform.origin, at, layout.grid.scale, pictures))
    }

    /// Draws the socket pictures of a hovered item inside the embedded Stash Cube.
    pub fn draw_cube_sockets(
        &self,
        ui: &mut Ui<'_>,
        layout: &StashLayout,
        cube: &Inventory<'_>,
        item_id: u32,
        pictures: &[inventory::SocketPicture<'_>],
    ) -> usize {
        if !self.open || self.blocked || self.hovered_cube_item() != Some(item_id) || self.carrying_cube(cube) || self.server_cursor.is_some() {
            return 0;
        }
        let Some(grid) = self.tabs.active_cube_grid() else { return 0 };
        let Some(sheet) = grid.gem_socket.as_deref() else { return 0 };
        let Some(item) = cube.items.iter().find(|item| item.id == item_id) else { return 0 };
        let Location::Bag { column, row } = item.location else { return 0 };
        let area = grid.footprint(column, row, item.size);
        let sockets = inventory::SocketArea { sheet, area, size: item.size };
        let transform = layout.transform_for_ui(ui);
        transform.paint(ui, |ui| inventory::draw_socket_area(ui, transform.origin, sockets, grid.scale, pictures))
    }
}

pub(crate) fn mode_text_style(ui: &Ui<'_>, mut style: Style) -> Style {
    if ui.mode.is_classic() {
        let ratio = ui.mode.layout_height() / crate::ui::LAYOUT_HEIGHT;
        style.size *= ratio;
        if let Some((color, off)) = style.shadow {
            style.shadow = Some((color, [off[0] * ratio, off[1] * ratio]));
        }
    }
    style
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "stash_panel/confirmed_draw_commands_95032.rs"]
mod draw_95032;
