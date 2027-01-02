//! The NPC merchant shop panel (trade, trade with repair, gamble), drawn from the installed HD layout with the
//! inventory panel's widgets. Nothing here changes an item, a price or the gold: the panel reports typed requests
//! ([`VendorAction`]); the product validates them, sends the game commands and publishes the new state. It computes
//! no stock, no price, no purchase and no sell confirmation.
//!
//! SOURCE (installed `data/global/ui/layouts/`, frozen host 3.3.93847):
//! - `vendorpanellayouthd.json` is the only PC HD vendor layout. Classic and Expansion games use the same file:
//!   there is no `vendorpanel*expansion*` and no `basedOn` pair, unlike the stash and the inventory. The
//!   inventory drawn beside it keeps its own Classic / Expansion layout.
//! - Root: `VendorPanel` "VendorPanelLayout", priority 5, rect `$LeftPanelRect`, anchor `$LeftPanelAnchor`.
//! - Children, in file order:
//!   - `click_catcher` (`$PanelClickCatcherRect`);
//!   - `background` (`PANEL\Vendors\VendorShop_BG`) and `background_repair` (`PANEL\Vendors\VendorForge_BG`);
//!   - `LeftHinge`;
//!   - `title` (`$InGamePanelTitleRect`, `$StyleTitleBlock`). It has no text: the product fills it.
//!   - `tabs` (`TabBarWidget` at (82, 162)):
//!     - tabCount 4, `PANEL\stash\Stash_Tabs`, inactiveFrames 0, activeFrames 1;
//!     - textStrings [`@strBSArmor`, `@strBSWeapons`, `@strBSWeapons`, `@strBSMisc`];
//!     - pointSize `$SmallPanelFontSize`, `$TabsActiveTextColor` / `$TabsInactiveTextColor`;
//!     - tabSize 249 x 75, padding 0;
//!     - no switch message and no disabledFrames.
//!   - `button_repair` (169, 1277; `PANEL\Vendors\Repair_Button`, hoveredFrame 2, sound `pass`, `@NPCRepairItems`,
//!     `VendorPanelMessage:Repair`);
//!   - `button_repair_all` (877, 1277; `RepairAll_Button`, `@strThisShouldBeIn104` = "Repair all equipment: %d",
//!     `VendorPanelMessage:RepairAll`);
//!   - `button_refresh` (877, 1277: the same place as repair all; `Gambling_Refresh_Button`, sound
//!     `cursor_gamble_refresh_hd`, `@refresh`, `VendorPanelMessage:RefreshAll`);
//!   - `close` (1075, 9; `PANEL\closebtn_4x`, hoveredFrame 3, `@strClose`, `cursor_close_window_hd`,
//!     `VendorPanelMessage:Close`);
//!   - `grid` (`InventoryGridWidget` at (91, 233), cellCount 10 x 10, `$ItemCellSize`, `PANEL\gemsocket`);
//!   - `gold_icon` (427, 1304, `PANEL\Coins_Icon`) and `gold_amount` (487, 1309, 249 x 48, `$StyleGoldAmount`);
//!   - `StashWidget` (a `FocusableWidget` over the gold).
//! - The HD layout has no buy or sell button. The legacy (SD) `vendorpanellayout.json` had `button_buy` /
//!   `button_sell` (`VendorPanelMessage:Buy` / `:Sell`) and a `gold_label` `@stash` before the amount.
//! - Installed `ui` strings name the HD actions:
//!   - `InventoryItemTooltipAppenderBuy` = "Right Click to Buy";
//!   - `InventoryItemTooltipAppenderSell` = "Ctrl + Left Click to Sell";
//!   - `cost` = "Cost: %d", `Sell` = "Sell value: %d", `Repair` = "Repair Cost: %d".
//! - `storepage.txt` (`data/global/excel/`) has the rows Armor `armo`, Weapons `weap`, Magic `mag`, Misc `misc`
//!   (pages 0..3). `itemtypes.txt` `StorePage` names an item type's page.
//! - `inventory.txt` row "Monster" is 10 x 10, the size of the art grid.
//! - The controller file (`controller/vendorpanellayouthd.json`) adds `"unavailableTabsLeaveGaps": false`, focus
//!   parts and V2 art. It is not read for the PC panel.
//!
//! SOURCE (D2MOO 2d432281b95a, MIT; third-party classic source; D2R parity is a HYPOTHESIS):
//! - `ITEMS_GetStorePage` returns the item type's `StorePage` row. `SUnitNpc.cpp` places a store item on that
//!   page; when a weapon does not fit page 1, it is placed on page 2. So the four tabs are the four store pages:
//!   Armor, Weapons, Weapons (overflow; the layout labels it `@strBSWeapons`, not `@strBSMagic`), Misc.
//! - Static size checks (`D2PacketDef_staticchecks.cpp`):
//!   - `D2GSPacketClt32` buy, 0x11 bytes: npc, item, transaction type, item mode : 15 | multibuy : 1, cost;
//!   - `Clt33` sell, 0x11: npc, item, tab, ?, gold;
//!   - `Clt35` repair, 0x11; `Clt38` NPC action, 0x0D: action, npc, item;
//!   - `Clt2F` / `Clt30` NPC interaction start / end, 0x09; `Srv2A` transaction result, 0x0F.
//!   The product owns these ([`TableNeeds`]); this module sends nothing.
//!
//! SOURCE (legacy code reconstruction, local protocol study of the 1.13c client): the classic shop's gold box shows
//! `STAT_GOLDBANK` (the stash gold, the `@stash` label of the SD file), right-aligned, without a gold button.
//!
//! HYPOTHESIS:
//! - The mode decides the art and the buttons. They share places, so at most one set fits:
//!   - [`VendorMode::Trade`]: `background`, no button;
//!   - [`VendorMode::Repair`] (trade at a smith): `background_repair`, repair and repair all;
//!   - [`VendorMode::Gamble`]: `background`, refresh.
//! - A tab is available when the product says so. By default that is when its page holds a published item
//!   ([`default_available`]). An unavailable tab is not drawn and leaves its gap: the PC default, since only the
//!   controller file turns gaps off.
//! - Opening selects the Misc tab ([`MISC_TAB`]) when it is available, else the first available tab (user report
//!   2026-12-05, trade-initial-tab: the retail vendor window opens on Misc whenever the vendor has one). A click
//!   on another available tab selects it (local state only). When the selected tab's page empties, the first
//!   available tab is taken.
//! - The gold amount is the bare number in `gold_amount`, beside `gold_icon`.
//! - A right click on a store item asks to buy it ([`VendorAction::Buy`]).
//! - vendor: a left click on a store item asks for the classic verify dialog first ([`VendorAction::BuyAsk`]).
//!   SOURCE (redivivus `D2Client/UI/Inv.cpp` and `npcmenu.cpp` `ShopAction`, legacy code reconstruction of the 1.14d
//!   client): the store grid's right click calls `ShopAction` with its skip-confirm argument set and sends at once;
//!   the left click calls it without, which plays `SOUND_CURSOR_PASS` and opens `NPCMENU_ShowTransactionConfirmDialog`
//!   ("Buy", the item name, "Gold:" and the cost, "Yes" / "No"). HYPOTHESIS: D2R keeps the left click dialog.
//! - A Ctrl + left click on an inventory bag item, while the vendor panel is open, asks to sell it
//!   ([`VendorAction::Sell`]). Meanwhile the host blocks the inventory panel's input (as the stash does while it
//!   carries), so the click does not also pick the item up.
//! - The tooltip appenders ([`tooltip_appenders`]): the price line, then the action line.
//!
//! UNRESOLVED (not drawn, not reported):
//! - the title text: probably the NPC's name, which the product passes;
//! - what the repair button does after the click (classic repair cursor mode or a single item);
//! - multi-buy (`Clt32` multibuy bit), Shift-buy, drag-to-sell, item move into the store grid;
//! - the tabs in gamble mode (which store page the gamble grid uses);
//! - the hover cell highlight, socket pictures and unusable-item tint, as in the inventory panel;
//! - every price: the classic client computes it from `npc.txt` and the item tables, so the product must supply
//!   it, or it is not shown.

use crate::assets::{Assets, UiMode};
use crate::draw::Rect;
use crate::inventory::{self, Inventory, Item, Location};
use crate::inventory_layout::{PanelBackground, PanelTransform, ScreenGrid};
use crate::inventory_layout::{self, ButtonLayout, GridLayout, ImageLayout, InventoryLayout, TextLayout};
use crate::jsonc::{self, LRect};
use crate::stash_panel::TabBarLayout;
use crate::style::style_of;
use crate::text::{HAlign, VAlign};
use crate::ui::{id, Ui};
use serde_json::Value;

pub const LAYOUT_FILE: &str = "vendorpanellayouthd.json";
pub const CLASSIC_LAYOUT_FILE: &str = "vendorpanellayout.json";
pub const STORE_PAGE_TABLE: &str = "data/global/excel/storepage.txt";

pub fn layout_file_for(mode: UiMode) -> &'static str {
    match mode {
        UiMode::Hd => LAYOUT_FILE,
        UiMode::Classic { .. } => CLASSIC_LAYOUT_FILE,
    }
}
/// The four store pages (`storepage.txt` rows) = the four tabs.
pub const TAB_COUNT: usize = 4;
/// The store page of the Misc tab: installed `storepage.txt` row 3 `misc`, tab label `@strBSMisc` (installed tests).
pub const MISC_TAB: usize = 3;
/// `inventory.txt` "Monster": the server's store page grid (module SOURCE).
pub const SERVER_GRID: [u8; 2] = [10, 10];

pub const CLOSE_MESSAGE: &str = "VendorPanelMessage:Close";
pub const BUY_MESSAGE: &str = "VendorPanelMessage:Buy";
pub const SELL_MESSAGE: &str = "VendorPanelMessage:Sell";
pub const REPAIR_MESSAGE: &str = "VendorPanelMessage:Repair";
pub const REPAIR_ALL_MESSAGE: &str = "VendorPanelMessage:RepairAll";
pub const REFRESH_MESSAGE: &str = "VendorPanelMessage:RefreshAll";

/// The installed strings of the tooltip lines (module SOURCE).
pub const BUY_APPENDER: &str = "@InventoryItemTooltipAppenderBuy";
pub const SELL_APPENDER: &str = "@InventoryItemTooltipAppenderSell";
pub const COST_LINE: &str = "@cost";
pub const SELL_VALUE_LINE: &str = "@Sell";

/// The `storepage.txt` codes in row order (row index = store page = tab).
pub fn store_page_codes(table: &str) -> Vec<String> {
    let mut lines = table.lines();
    let Some(header) = lines.next() else { return Vec::new() };
    let Some(code) = header.split('\t').position(|h| h.trim().eq_ignore_ascii_case("code")) else { return Vec::new() };
    lines.filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').nth(code).unwrap_or("").trim().to_string()).collect()
}

/// The tab of a store page (pages 0..3, the published item's page).
pub fn tab_of_page(page: u8) -> Option<usize> {
    (usize::from(page) < TAB_COUNT).then_some(usize::from(page))
}

/// How the product opened the shop (from the NPC menu entry it chose; module HYPOTHESIS for the art).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VendorMode {
    Trade,
    /// trade at a smith: the forge art and the repair buttons
    Repair,
    Gamble,
}

/// The whole panel, in layout units relative to the panel origin.
#[derive(Clone, Debug)]
pub struct VendorLayout {
    pub anchor: [f32; 2],
    pub rect: LRect,
    pub panel_scale: f32,
    pub priority: Option<i64>,
    pub click_catcher: LRect,
    pub background: Option<PanelBackground>,
    pub background_repair: Option<PanelBackground>,
    pub hinge: Option<ImageLayout>,
    pub title: Option<TextLayout>,
    pub tabs: TabBarLayout,
    pub buy: Option<ButtonLayout>,
    pub sell: Option<ButtonLayout>,
    pub blank_button: Option<ImageLayout>,
    pub repair: Option<ButtonLayout>,
    pub repair_all: Option<ButtonLayout>,
    pub refresh: Option<ButtonLayout>,
    pub refresh_slot: Option<LRect>,
    pub close: Option<ButtonLayout>,
    pub grid: GridLayout,
    pub gold_icon: Option<ImageLayout>,
    pub gold_label: Option<TextLayout>,
    pub gold_amount: Option<TextLayout>,
}

fn widgets(node: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    for c in node.get("children").and_then(Value::as_array).into_iter().flatten() {
        out.push(c);
        out.extend(widgets(c));
    }
    out
}

impl VendorLayout {
    /// Lists every sprite sheet referenced by the vendor panel layout so the host can prefetch
    /// them off the main thread (`Assets::prefetch_sheets`).
    pub fn sheet_files(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for bg in [&self.background, &self.background_repair].into_iter().flatten() {
            out.push(bg.sheet());
        }
        for img in [&self.hinge, &self.blank_button, &self.gold_icon].into_iter().flatten() {
            out.push(&img.sheet);
        }
        out.push(&self.tabs.sheet);
        for btn in [&self.buy, &self.sell, &self.repair, &self.repair_all, &self.refresh, &self.close].into_iter().flatten() {
            out.push(&btn.sheet);
        }
        if let Some(gem) = &self.grid.gem_socket {
            out.push(gem);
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

    pub fn bounds_in_mode(&self, mode: UiMode, extent: [f32; 2]) -> Rect {
        self.transform_in_mode(mode, extent).bounds(self.rect, self.click_catcher)
    }

    /// Lists every sprite sheet referenced by the installed vendor panel layout.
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

    pub fn from_tree(tree: &Value, profile: &jsonc::Profile) -> Result<Self, String> {
        Self::from_tree_for(tree, profile, UiMode::Hd)
    }

    pub fn from_tree_for(tree: &Value, profile: &jsonc::Profile, mode: UiMode) -> Result<Self, String> {
        if tree.get("type").and_then(Value::as_str) != Some("VendorPanel") {
            return Err(format!("{}: no VendorPanel", layout_file_for(mode)));
        }
        let root = profile.resolve(tree.get("fields").unwrap_or(&Value::Null));
        let field = |name: &str| jsonc::fields(tree, profile, name);
        let string = |f: &Value, k: &str| f.get(k).and_then(Value::as_str).map(str::to_string);
        let xy = |f: &Value| jsonc::xy_of(f.get("rect"));
        let image = |f: Option<Value>| -> Option<ImageLayout> {
            let f = f?;
            Some(ImageLayout { at: xy(&f), sheet: string(&f, "filename")?, frame: jsonc::num(f.get("frame")).unwrap_or(0.) as u32 })
        };
        let text = |f: Option<Value>| -> Option<TextLayout> {
            let f = f?;
            let rect = jsonc::rect_of(f.get("rect"));
            let raw_style = f.get("style").unwrap_or(&Value::Null);
            let mut style = style_of(raw_style);
            if mode.is_classic() {
                if raw_style.get("pointSize").is_none() {
                    style.size = 9.;
                }
                if rect.h == 0. && raw_style.pointer("/alignment/v").is_none() {
                    style.v = VAlign::Top;
                }
            }
            Some(TextLayout {
                rect,
                style,
                text: string(&f, "text").unwrap_or_default(),
            })
        };
        let button = |f: Option<Value>| -> Option<ButtonLayout> {
            let f = f?;
            if f.get("visible").and_then(Value::as_bool) == Some(false) {
                return None;
            }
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
        let find_button_by_message = |msg: &str| -> Option<ButtonLayout> {
            widgets(tree).into_iter().find_map(|c| {
                if c.get("type").and_then(Value::as_str) != Some("ButtonWidget") {
                    return None;
                }
                let f = profile.resolve(c.get("fields").unwrap_or(&Value::Null));
                let m = f.get("onClickMessage").and_then(Value::as_str)?;
                m.eq_ignore_ascii_case(msg).then(|| button(Some(f))).flatten()
            })
        };

        let g = field("grid").ok_or("no grid widget")?;
        let grid = GridLayout::from_widget(xy(&g), &g);
        let t = field("tabs").ok_or("no tabs widget")?;
        let frames = |k: &str| -> Vec<i32> {
            t.get(k).and_then(Value::as_array).map(|a| a.iter().map(|v| v.as_i64().unwrap_or(-1) as i32).collect()).unwrap_or_default()
        };
        let raw_tab_style = t.get("textStyle").unwrap_or(&Value::Null);
        let mut tab_style = style_of(raw_tab_style).align(HAlign::Center, VAlign::Center);
        if mode.is_classic() && raw_tab_style.get("pointSize").is_none() {
            tab_style.size = 9.;
        }
        let tabs = TabBarLayout {
            at: xy(&t),
            sheet: string(&t, "filename").unwrap_or_default(),
            inactive_frames: frames("inactiveFrames"),
            active_frames: frames("activeFrames"),
            disabled_frames: frames("disabledFrames"),
            labels: t.get("textStrings").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
            text_style: tab_style,
            active_color: jsonc::color_of(t.get("activeTextColor")).unwrap_or(crate::style::WHITE),
            inactive_color: jsonc::color_of(t.get("inactiveTextColor")).unwrap_or(crate::style::WHITE),
            tab_size: jsonc::xy_of(t.get("tabSize")),
            padding: jsonc::xy_of(t.get("tabPadding")),
            message: string(&t, "onSwitchTabMessage").unwrap_or_default(),
        };
        let rect = jsonc::rect_of(root.get("rect"));
        let refresh = button(field("button_refresh")).or_else(|| find_button_by_message(REFRESH_MESSAGE));
        let close = button(field("close"))
            .or_else(|| button(field("button_close")))
            .or_else(|| find_button_by_message(CLOSE_MESSAGE));
        let refresh_slot = field("vendor_refresh_slot")
            .or_else(|| field("vendor_refresh_frame"))
            .map(|f| jsonc::rect_of(f.get("rect")))
            .filter(|r| r.w > 0. && r.h > 0.);
        Ok(VendorLayout {
            anchor: jsonc::xy_of(root.get("anchor")),
            rect,
            panel_scale: jsonc::rect_scale(root.get("rect")),
            priority: root.get("priority").and_then(Value::as_i64),
            click_catcher: field("click_catcher").map(|f| jsonc::rect_of(f.get("rect"))).unwrap_or(LRect { x: 0., y: 0., w: rect.w, h: rect.h }),
            background: PanelBackground::find(tree, profile, "background"),
            background_repair: PanelBackground::find(tree, profile, "background_repair"),
            hinge: image(field("LeftHinge")),
            title: text(field("title")),
            tabs,
            buy: button(field("button_buy")).or_else(|| find_button_by_message(BUY_MESSAGE)),
            sell: button(field("button_sell")).or_else(|| find_button_by_message(SELL_MESSAGE)),
            blank_button: image(field("button_blank")),
            repair: button(field("button_repair")).or_else(|| find_button_by_message(REPAIR_MESSAGE)),
            repair_all: button(field("button_repair_all")).or_else(|| find_button_by_message(REPAIR_ALL_MESSAGE)),
            refresh,
            refresh_slot,
            close,
            grid,
            gold_icon: image(field("gold_icon")),
            gold_label: text(field("gold_label")),
            gold_amount: text(field("gold_amount")),
        })
    }

    /// The art of a mode (module HYPOTHESIS).
    pub fn background(&self, mode: VendorMode) -> Option<&PanelBackground> {
        match mode {
            VendorMode::Repair => self.background_repair.as_ref().or(self.background.as_ref()),
            VendorMode::Trade | VendorMode::Gamble => self.background.as_ref(),
        }
    }

    /// The buttons a mode shows besides close (module HYPOTHESIS; they share places).
    pub fn buttons(&self, mode: VendorMode) -> Vec<(&ButtonLayout, VendorAction)> {
        let list: [(Option<&ButtonLayout>, VendorAction); 2] = match mode {
            VendorMode::Trade => [(None, VendorAction::Repair), (None, VendorAction::RepairAll)],
            VendorMode::Repair => [(self.repair.as_ref(), VendorAction::Repair), (self.repair_all.as_ref(), VendorAction::RepairAll)],
            VendorMode::Gamble => [(self.refresh.as_ref(), VendorAction::Refresh), (None, VendorAction::Refresh)],
        };
        list.into_iter().filter_map(|(b, a)| Some((b?, a))).collect()
    }

    /// Refresh button placement for `mode`: Gamble uses `refresh.at`; Trade/Repair reuse `refresh` in `refresh_slot` when authored.
    pub fn footer_refresh_button(&self, mode: VendorMode) -> Option<ButtonLayout> {
        let refresh = self.refresh.as_ref()?;
        match mode {
            VendorMode::Gamble => Some(refresh.clone()),
            VendorMode::Trade | VendorMode::Repair => {
                let slot = self.refresh_slot?;
                let mut placed = refresh.clone();
                placed.at = [slot.x, slot.y];
                Some(placed)
            }
        }
    }
}

/// One published store item: its tab (store page) and its cell on that page.
#[derive(Clone, Copy, Debug)]
pub struct StoreItem<'a> {
    /// store page 0..3 = tab ([`tab_of_page`])
    pub tab: u8,
    /// `location` is a `Location::Bag` cell of the store page grid
    pub item: Item<'a>,
}

/// One frame's published state. The product owns all of it.
pub struct VendorFrame<'a> {
    pub mode: VendorMode,
    /// the localized title (UNRESOLVED source: the NPC's name); None draws no title
    pub title: Option<&'a str>,
    pub store: &'a [StoreItem<'a>],
    /// the server's store page grid ([`SERVER_GRID`])
    pub grid: [u8; 2],
    /// `STAT_GOLDBANK`; None = not known, nothing is drawn
    pub gold_bank: Option<u32>,
    /// the product's tab availability; None = [`default_available`]
    pub available: Option<[bool; TAB_COUNT]>,
    /// the repair all cost for the `%d` of its tooltip; None = the tooltip is not shown
    pub repair_all_cost: Option<u32>,
    /// the open inventory panel, for Ctrl + left click selling; None = no sell click
    pub inventory: Option<(&'a InventoryLayout, &'a Inventory<'a>)>,
}

/// This frame's native input that the shared ui input does not carry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VendorInput {
    /// the right mouse button went down this frame
    pub secondary_pressed: bool,
    /// a Ctrl key is held
    pub ctrl: bool,
}

/// What a panel frame asks the product to do. Nothing here has bought, sold, repaired or paid anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VendorAction {
    /// `VendorPanelMessage:Close` (the panel is already closed locally; the product ends the NPC interaction)
    Close,
    /// a right click on a store item ("Right Click to Buy")
    Buy { item_id: u32, tab: u8 },
    /// A left click on a store item: the product asks with the verify dialog first (module note)
    BuyAsk { item_id: u32, tab: u8 },
    /// a Ctrl + left click on an inventory bag item ("Ctrl + Left Click to Sell")
    Sell { item_id: u32, from: Location },
    /// `VendorPanelMessage:Repair`
    Repair,
    /// `VendorPanelMessage:RepairAll`
    RepairAll,
    /// `VendorPanelMessage:RefreshAll` (gamble)
    Refresh,
}

impl VendorAction {
    /// The layout message of a button action.
    pub fn message(self) -> Option<&'static str> {
        match self {
            Self::Close => Some(CLOSE_MESSAGE),
            Self::Repair => Some(REPAIR_MESSAGE),
            Self::RepairAll => Some(REPAIR_ALL_MESSAGE),
            Self::Refresh => Some(REFRESH_MESSAGE),
            Self::Buy { .. } | Self::BuyAsk { .. } | Self::Sell { .. } => None,
        }
    }
}

/// The item under the cursor in the last drawn frame, for the item tooltip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VendorHover {
    Store { item_id: u32, tab: u8 },
    /// an inventory bag item while the shop is open (selling)
    Inventory { item_id: u32 },
}

/// One extra tooltip line: an installed string, with its `%d` filled when `number` is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Appender {
    pub key: &'static str,
    pub number: Option<u32>,
}

impl Appender {
    pub fn text(&self, assets: &Assets) -> String {
        fill_number(&assets.text(self.key), self.number)
    }
}

/// Replaces the first `%d` of an installed string.
pub fn fill_number(template: &str, number: Option<u32>) -> String {
    match number {
        Some(n) => template.replacen("%d", &n.to_string(), 1),
        None => template.to_string(),
    }
}

/// The lines the item tooltip appends while the shop is open. `price` comes from the product; without it there is
/// no price line, never a guessed one (module HYPOTHESIS for the order).
pub fn tooltip_appenders(hover: VendorHover, price: Option<u32>) -> Vec<Appender> {
    let (line, action) = match hover {
        VendorHover::Store { .. } => (COST_LINE, BUY_APPENDER),
        VendorHover::Inventory { .. } => (SELL_VALUE_LINE, SELL_APPENDER),
    };
    let mut out = Vec::with_capacity(2);
    if price.is_some() {
        out.push(Appender { key: line, number: price });
    }
    out.push(Appender { key: action, number: None });
    out
}

/// A tab is available when its page holds a published item (module HYPOTHESIS).
pub fn default_available(store: &[StoreItem<'_>]) -> [bool; TAB_COUNT] {
    let mut out = [false; TAB_COUNT];
    for s in store {
        if let Some(t) = tab_of_page(s.tab) {
            out[t] = true;
        }
    }
    out
}

/// The store item of `tab` covering `cell`.
pub fn item_at<'a>(store: &'a [StoreItem<'a>], tab: usize, cell: (u8, u8)) -> Option<&'a StoreItem<'a>> {
    store.iter().find(|s| {
        usize::from(s.tab) == tab
            && match s.item.location {
                Location::Bag { column, row } => {
                    (column..column.saturating_add(s.item.size[0])).contains(&cell.0) && (row..row.saturating_add(s.item.size[1])).contains(&cell.1)
                }
                Location::Equipment(_) => false,
            }
    })
}

/// The inventory bag item covering `cell`.
fn bag_item_at<'a>(inventory: &'a Inventory<'a>, cell: (u8, u8)) -> Option<&'a Item<'a>> {
    inventory.items.iter().find(|item| match item.location {
        Location::Bag { column, row } => {
            (column..column.saturating_add(item.size[0])).contains(&cell.0) && (row..row.saturating_add(item.size[1])).contains(&cell.1)
        }
        Location::Equipment(_) => false,
    })
}

#[derive(Default)]
pub struct VendorPanel {
    open: bool,
    tab: Option<usize>,
    hovered: Option<VendorHover>,
    hovered_anchor: Option<(u32, Rect)>,
    /// a modal over the panel takes the input; the panel is still drawn
    blocked: bool,
    /// the item whose request the product sent and has not answered yet ([`transaction`] module HYPOTHESIS)
    pending: Option<u32>,
    palette_act: Option<Option<u8>>,
    fills: Option<inventory::CellFills>,
    red_items: Vec<u32>,
    item_visuals: inventory::ItemVisuals,
    /// a Gamble refresh is in flight; disables the Refresh button until the reopened stock arrives or cooldown clears
    refresh_pending: bool,
}

impl VendorPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens or closes the panel locally (the product opens it when the server answers the trade request).
    /// Opening clears the tab; the next frame takes Misc or the first available tab ([`Self::settle_tab`]).
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        self.tab = None;
        self.hovered = None;
        self.hovered_anchor = None;
        self.pending = None;
        self.refresh_pending = false;
    }

    /// Marks an in-flight Gamble refresh so the Refresh button stays disabled against double-clicks.
    pub fn set_refresh_pending(&mut self, pending: bool) {
        self.refresh_pending = pending;
    }

    pub fn refresh_pending(&self) -> bool {
        self.refresh_pending
    }

    /// The product marks the item of a sent buy / sell request; None clears it (0x2A answer, item update, timeout).
    /// While an item is pending the panel reports no second request for it.
    pub fn set_pending(&mut self, item_id: Option<u32>) {
        self.pending = item_id;
    }

    /// Follow the confirmed act palette for stored/unusable/hover vendor cell fills.
    pub fn follow_act_palette(&mut self, assets: &Assets, act: Option<u8>) {
        let act = act.filter(|act| *act < 5);
        if self.palette_act != Some(act) {
            self.palette_act = Some(act);
            self.fills = inventory::CellFills::of_act(assets, act.unwrap_or(0));
        }
    }

    /// Store items drawn with the unusable crimson backdrop this frame.
    pub fn set_red_items(&mut self, ids: Vec<u32>) {
        self.red_items = ids;
    }

    /// Per-item ethereal alpha and quantity badges for store items this frame.
    pub fn set_item_visuals(&mut self, visuals: inventory::ItemVisuals) {
        self.item_visuals = visuals;
    }

    fn item_visual(&self, id: u32) -> inventory::ItemVisual {
        self.item_visuals.get(&id).copied().unwrap_or_default()
    }

    pub fn pending(&self) -> Option<u32> {
        self.pending
    }

    pub fn block_input(&mut self, blocked: bool) {
        self.blocked = blocked;
    }

    pub fn is_blocked(&self) -> bool {
        self.blocked
    }

    /// The selected tab, once a frame chose it.
    pub fn tab(&self) -> Option<usize> {
        self.tab
    }

    /// Selects an available tab (local state only). False when `tab` is unavailable.
    pub fn select_tab(&mut self, tab: usize, available: [bool; TAB_COUNT]) -> bool {
        let ok = self.open && available.get(tab).copied().unwrap_or(false);
        if ok {
            self.tab = Some(tab);
        }
        ok
    }

    /// Keeps the selection on an available tab: the current one; with none chosen since opening, Misc when available;
    /// else the first available one, else none (module note).
    pub fn settle_tab(&mut self, available: [bool; TAB_COUNT]) -> Option<usize> {
        if self.tab.is_none() && available[MISC_TAB] {
            self.tab = Some(MISC_TAB);
        } else if !self.tab.is_some_and(|t| available[t]) {
            self.tab = available.iter().position(|&a| a);
        }
        self.tab
    }

    /// The item under the cursor in the last drawn frame.
    pub fn hovered(&self) -> Option<VendorHover> {
        self.hovered
    }

    /// Screen footprint of the hovered store or bag item from the last drawn frame.
    pub fn hovered_tooltip_anchor(&self, item_id: u32) -> Option<Rect> {
        let (id, area) = self.hovered_anchor?;
        (id == item_id).then_some(area)
    }

    /// True while the host must block the inventory panel's input: the shop is open, not blocked, and Ctrl is held
    /// (module HYPOTHESIS: the sell click belongs to this panel).
    pub fn takes_inventory_clicks(&self, input: VendorInput) -> bool {
        self.open && !self.blocked && input.ctrl
    }

    /// A right click on store cell `cell` of the selected tab.
    pub fn buy_at(&self, store: &[StoreItem<'_>], cell: (u8, u8)) -> Option<VendorAction> {
        let tab = self.tab.filter(|_| self.open && !self.blocked)?;
        item_at(store, tab, cell).filter(|s| self.pending != Some(s.item.id)).map(|s| VendorAction::Buy { item_id: s.item.id, tab: s.tab })
    }

    /// A Ctrl + left click on inventory bag cell `cell`.
    pub fn sell_at(&self, inventory: &Inventory<'_>, cell: (u8, u8), input: VendorInput) -> Option<VendorAction> {
        if !self.takes_inventory_clicks(input) {
            return None;
        }
        bag_item_at(inventory, cell).filter(|item| self.pending != Some(item.id)).map(|item| VendorAction::Sell { item_id: item.id, from: item.location })
    }

    /// Esc / Clear Screen: closes an open, unblocked panel locally and reports [`VendorAction::Close`].
    pub fn dismiss(&mut self) -> Option<VendorAction> {
        if !self.open || self.blocked {
            return None;
        }
        self.set_open(false);
        Some(VendorAction::Close)
    }

    /// The panel's screen rect.
    pub fn bounds(ui: &Ui<'_>, layout: &VendorLayout) -> Rect {
        layout.transform_for_ui(ui).bounds(layout.rect, layout.click_catcher)
    }

    /// Draws the open panel of `layout` with this frame's published state and handles its clicks.
    pub fn draw(&mut self, ui: &mut Ui<'_>, layout: &VendorLayout, frame: &VendorFrame<'_>, input: VendorInput) -> Option<VendorAction> {
        self.draw_with_grid_release_guard(ui, layout, frame, input, false)
    }

    /// Set `stale_release` only when the queued left press is still physically held
    /// and the frame's release therefore belongs to a preceding gesture.
    pub fn draw_with_grid_release_guard(
        &mut self, ui: &mut Ui<'_>, layout: &VendorLayout, frame: &VendorFrame<'_>,
        input: VendorInput, stale_release: bool,
    ) -> Option<VendorAction> {
        let was = ui.blocked;
        ui.blocked |= self.blocked;
        let transform = layout.transform_for_ui(ui);
        let action = transform.paint(ui, |ui| self.draw_panel(ui, layout, frame, input, transform, stale_release));
        ui.blocked = was;
        if self.blocked {
            self.hovered = None;
            self.hovered_anchor = None;
        }
        action
    }

    fn draw_panel(&mut self, ui: &mut Ui<'_>, layout: &VendorLayout, frame: &VendorFrame<'_>, input: VendorInput, transform: PanelTransform, stale_release: bool) -> Option<VendorAction> {
        if !self.open {
            return None;
        }
        let mut action = None;
        self.hovered = None;
        self.hovered_anchor = None;
        let live = !self.blocked;

        // Stock and Ctrl-sale presses can both arrive with an earlier gesture's release.
        let released = ui.input.released && !stale_release;
        let grid_id = id(&["vendor", "grid"]);
        // Every new press starts its own hit test. Focus loss can discard
        // the previous release without an intervening idle frame.
        if ui.input.pressed && ui.st.active == Some(grid_id) {
            ui.st.active = None;
        }
        ui.interact(id(&["vendor", "click_catcher"]), transform.rect(layout.click_catcher), true);
        if let Some(bg) = layout.background(frame.mode) {
            bg.draw(ui, transform, [1.; 4]);
        }
        if let Some(hinge) = &layout.hinge {
            let p = transform.point(hinge.at);
            inventory::draw_image(ui, hinge, p);
        }
        if let (Some(title), Some(text)) = (&layout.title, frame.title) {
            let area = transform.rect(title.rect);
            inventory::draw_text(ui, title, text, area);
        }

        // tabs: an unavailable tab is not drawn and leaves its gap (module HYPOTHESIS)
        let available = frame.available.unwrap_or_else(|| default_available(frame.store));
        self.settle_tab(available);
        let tabs = &layout.tabs;
        for (index, label) in tabs.labels.iter().enumerate().take(TAB_COUNT) {
            if !available[index] {
                continue;
            }
            let area = transform.rect(tabs.tab_rect(index));
            if ui.interact(id(&["vendor", "tab", &index.to_string()]), area, true).clicked && live {
                self.select_tab(index, available);
            }
            let active = self.tab == Some(index);
            let state = if active { crate::stash_panel::TabState::Active } else { crate::stash_panel::TabState::Inactive };
            if let Some(f) = tabs.frame(index, state) {
                ui.image(&tabs.sheet, f, [area.x, area.y], [1.; 4]);
            }
            let mut style = tabs.text_style;
            style.color = if active { tabs.active_color } else { tabs.inactive_color };
            let text = ui.assets.text(label);
            ui.text(&text, &style, area);
        }

        // gold: the stash gold (module SOURCE), the bare number
        if let Some(icon) = &layout.gold_icon {
            let p = transform.point(icon.at);
            inventory::draw_image(ui, icon, p);
        }
        if let Some(label) = &layout.gold_label {
            let text = ui.assets.text(&label.text);
            let area = transform.rect(label.rect);
            inventory::draw_text(ui, label, &text, area);
        }
        if let (Some(gold), Some(amount)) = (frame.gold_bank, &layout.gold_amount) {
            let area = transform.rect(amount.rect);
            inventory::draw_text(ui, amount, &gold.to_string(), area);
        }

        let can_sell = frame.mode != VendorMode::Gamble || std::env::var("D2R_GAMBLE_UX").is_ok_and(|v| v.trim() == "0");
        // classic footer buttons (buy/sell icons and blank placeholder in trade mode)
        if let Some(b) = &layout.buy {
            let p = transform.point(b.at);
            let _ = inventory::button(ui, "vendor.buy", b, p);
        }
        if let Some(b) = &layout.sell {
            let p = transform.point(b.at);
            let _ = inventory::button_enabled(ui, "vendor.sell", b, p, can_sell);
        }
        let footer_refresh = layout.footer_refresh_button(frame.mode);
        if frame.mode == VendorMode::Trade
            && let Some(blank) = &layout.blank_button
            && !footer_refresh
                .as_ref()
                .is_some_and(|r| (r.at[0] - blank.at[0]).abs() < 4. && (r.at[1] - blank.at[1]).abs() < 4.)
        {
            let p = transform.point(blank.at);
            inventory::draw_image(ui, blank, p);
        }

        // mode buttons and close
        let repair_polish = std::env::var("D2R_VENDOR_REPAIR_POLISH").map_or(true, |v| v.trim() != "0");
        let mut drew_repair_all_at: Option<[f32; 2]> = None;
        for (b, kind) in layout.buttons(frame.mode) {
            if kind == VendorAction::Refresh {
                continue;
            }
            let mut shown = b.clone();
            let mut enabled = true;
            if kind == VendorAction::RepairAll {
                // the tooltip's %d is the product's cost; without it no tooltip (no guessed number)
                shown.tooltip = frame.repair_all_cost.map(|c| fill_number(&ui.assets.text(&b.tooltip), Some(c))).unwrap_or_default();
                if repair_polish && frame.repair_all_cost == Some(0) {
                    enabled = false;
                }
                drew_repair_all_at = Some(b.at);
            }
            let p = transform.point(b.at);
            let wid = match kind {
                VendorAction::Repair => "vendor.repair",
                VendorAction::RepairAll => "vendor.repair_all",
                _ => "vendor.refresh",
            };
            if inventory::button_enabled(ui, wid, &shown, p, enabled) && live && enabled {
                action = Some(kind);
            }
        }
        if let Some(b) = &footer_refresh {
            let enabled = !self.refresh_pending;
            let p = transform.point(b.at);
            if inventory::button_enabled(ui, "vendor.refresh", b, p, enabled) && live && enabled {
                action = Some(VendorAction::Refresh);
            }
        }
        let close_overlaps_repair_all = layout.close.as_ref().zip(drew_repair_all_at).is_some_and(|(c, ra)| {
            (c.at[0] - ra[0]).abs() < 1. && (c.at[1] - ra[1]).abs() < 1.
        });
        if !close_overlaps_repair_all && let Some(b) = &layout.close {
            let p = transform.point(b.at);
            if inventory::button(ui, "vendor.close", b, p) && live {
                self.set_open(false);
                return Some(VendorAction::Close);
            }
        }

        // the selected page: the published items by footprint, inside the usable grid
        let grid = &layout.grid;
        let count = [grid.cells[0].min(frame.grid[0]), grid.cells[1].min(frame.grid[1])];
        let screen_grid = ScreenGrid::new(grid, transform, count);
        if let Some(tab) = self.tab {
            for s in frame.store.iter().filter(|s| usize::from(s.tab) == tab) {
                let Location::Bag { column, row } = s.item.location else { continue };
                if !screen_grid.fits(column, row, s.item.size) {
                    continue;
                }
                let area = screen_grid.area(column, row, s.item.size);
                let pointed = live && area.contains(ui.input.cursor);
                if let Some(fills) = self.fills {
                    let fill = if pointed {
                        fills.hover
                    } else if self.red_items.contains(&s.item.id) {
                        fills.unusable
                    } else {
                        fills.stored
                    };
                    ui.fill(area, fill);
                }
                inventory::draw_item_scaled(ui, &s.item, area, false, self.item_visual(s.item.id), grid.scale);
                if pointed {
                    self.hovered = Some(VendorHover::Store { item_id: s.item.id, tab: s.tab });
                    self.hovered_anchor = Some((s.item.id, area));
                }
            }
            let grid_click = ui.interact_with_release(grid_id, screen_grid.bounds(), true, released).clicked;
            // The left click asks first (module note)
            if live && grid_click
                && let Some(cell) = screen_grid.hit(ui.input.cursor)
                && let Some(VendorHover::Store { item_id, tab }) = self.hovered
                && self.buy_at(frame.store, cell) == Some(VendorAction::Buy { item_id, tab })
            {
                action = Some(VendorAction::BuyAsk { item_id, tab });
            }
            if live && input.secondary_pressed
                && let Some(cell) = screen_grid.hit(ui.input.cursor)
                && let Some(VendorHover::Store { item_id, tab }) = self.hovered
                && self.buy_at(frame.store, cell) == Some(VendorAction::Buy { item_id, tab })
            {
                action = Some(VendorAction::Buy { item_id, tab });
            }
        }

        // the open inventory: hover for the sell lines; Ctrl + left click sells (its own input is blocked meanwhile).
        if can_sell && let Some((inv_layout, inv)) = frame.inventory {
            let inv_transform = inv_layout.transform_for_ui(ui);
            let bag = &inv_layout.grid;
            let bag_count = [bag.cells[0].min(inv.size[0]), bag.cells[1].min(inv.size[1])];
            let bag = ScreenGrid::new(bag, inv_transform, bag_count);
            if live && let Some(cell) = bag.hit(ui.input.cursor) {
                let item = bag_item_at(inv, cell).filter(|item| {
                    matches!(item.location, Location::Bag { column, row } if bag.fits(column, row, item.size))
                });
                if let Some(item) = item {
                    self.hovered = Some(VendorHover::Inventory { item_id: item.id });
                    if let Location::Bag { column, row } = item.location {
                        let item_rect = bag.area(column, row, item.size);
                        self.hovered_anchor = Some((item.id, item_rect));
                        if self.takes_inventory_clicks(input)
                            && ui.interact_with_release(id(&["vendor", "sell", "item"]) ^ u64::from(item.id), item_rect, true, released).clicked
                            && let Some(a) = self.sell_at(inv, cell, input)
                        {
                            action = Some(a);
                        }
                    }
                }
            }
        }
        action
    }
}

impl VendorPanel {
    /// Where the panel draws the socket pictures of store item `item_id` now
    /// ([`inventory::SocketArea`], the grid's `gemSocketFilename`): an item of the selected tab inside the usable grid
    /// (`grid` = the server's store page grid). A bag item under the shop is the inventory panel's.
    pub fn socket_area<'l>(
        &self,
        layout: &'l VendorLayout,
        store: &[StoreItem<'_>],
        grid: [u8; 2],
        item_id: u32,
    ) -> Option<inventory::SocketArea<'l>> {
        let tab = self.tab.filter(|_| self.open)?;
        let s = store.iter().find(|s| s.item.id == item_id && usize::from(s.tab) == tab)?;
        let Location::Bag { column, row } = s.item.location else { return None };
        let g = &layout.grid;
        let count = [g.cells[0].min(grid[0]), g.cells[1].min(grid[1])];
        if u16::from(column) + u16::from(s.item.size[0]) > u16::from(count[0]) || u16::from(row) + u16::from(s.item.size[1]) > u16::from(count[1]) {
            return None;
        }
        Some(inventory::SocketArea { sheet: g.gem_socket.as_deref()?, area: g.footprint(column, row, s.item.size), size: s.item.size })
    }

    /// Draws the socket pictures of store item `item_id` over the panel drawn this frame
    /// ([`inventory::draw_socket_area`]); the host calls it after [`VendorPanel::draw`] for a
    /// [`VendorHover::Store`] item. Returns the pictures drawn.
    pub fn draw_sockets(
        &self,
        ui: &mut Ui<'_>,
        layout: &VendorLayout,
        store: &[StoreItem<'_>],
        grid: [u8; 2],
        item_id: u32,
        pictures: &[inventory::SocketPicture<'_>],
    ) -> usize {
        let Some(at) = self.socket_area(layout, store, grid, item_id) else { return 0 };
        let transform = layout.transform_for_ui(ui);
        transform.paint(ui, |ui| inventory::draw_socket_area(ui, transform.origin, at, layout.grid.scale, pictures))
    }
}

/// What the product needs from the original tables and protocol to run the shop. Listed for the game-client owner;
/// nothing here reads or sends them.
pub struct TableNeeds;

impl TableNeeds {
    /// `data/global/excel/` tables and columns.
    pub const TABLES: [&'static str; 6] = [
        "storepage.txt: Code (row = store page = tab)",
        "itemtypes.txt: StorePage (an item type's page)",
        "inventory.txt: Monster gridX / gridY (the store page grid, 10 x 10)",
        "npc.txt: buy mult, sell mult, rep mult, questflag A-C with their mults, max buy / max buy (N) / (H)",
        "armor.txt / weapons.txt / misc.txt: cost, gamble cost, durability, invwidth / invheight",
        "monstats.txt: NameStr (the vendor's name for the title)",
    ];
}

pub mod transaction;

#[cfg(test)]
mod tests;
