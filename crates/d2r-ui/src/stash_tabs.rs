//! panels: the Expansion stash's Shared / Gems / Materials / Runes tabs from the installed HD layout, gated by
//! a server capability. The stash panel (`stash_panel`) keeps the Personal grid; this module adds the tab choice,
//! the tab background, the shared-page navigation and the advanced stash slots.
//!
//! SOURCE (installed `bankexpansionlayouthd.json`, frozen host 3.3.93847, read locally from the CASC storage):
//! - root `backgroundFile` [`PANEL\Stash\StashPanel_BG_Personal`, `_Shared`, `AdditionalStash\PANEL_AdditionalStash_Gems`,
//!   `_Consumables`, `_Runes`], one per `BankTabs` tab (`textStrings` `@personal` `@shared` `@gems` `@materials`
//!   `@runes`, `onSwitchTabMessage` `BankPanelMessage:SelectTab`);
//! - `basicstash_container` / `SharedStashTabContainer` / `StashNavigation` (369, 1211) 420 x 93:
//!   - `StashLeftArrow` (29, 13) 64 x 64 `PANEL\Stash\Stash_LeftArrow`, frames normal 0 / hovered 1 / pressed 2 /
//!     disabled 3, `BankPanelMessage:SharedStashLeft`; `StashRightArrow` (327, 13) the same with `_RightArrow`;
//!   - `CurrentSharedStashText` (95, 13) 230 x 64, `@SharedStashPage` (enUS "Page %u / %u"), `$PanelTitleColor`,
//!     `$MediumFontSize`, centred, `$DefaultDropShadow`;
//! - `advancedstash_gems` (35), `advancedstash_materials` (23), `advancedstash_runes` (33): `AdvancedStashSlotWidget`
//!   children with a `rect` (98 x 98, some materials 98 x 196) and an `itemCode`;
//! - `advancedstash_horadriccube`: `horadriccube_grid` (431, 784) 3 x 4, `convert` (520, 1239,
//!   `PANEL\Horadric_Cube\TransmuteButton`), `horadriccube_cover` (432, 786), `withdraw_button` (398, 1381).
//!
//! HOST POLICY (the connected client's `server_caps` note): a legacy 1.14d server has none of these. The tabs
//! are drawn disabled (the installed `disabledFrames`) and cannot be chosen until the host passes a capability
//! ([`StashCaps`]); without it nothing here is drawn and the Personal grid stays as before.
//!
//! HYPOTHESIS (reference captures 20 to 23, not table values):
//! - a chosen tab replaces the panel background with its `backgroundFile` entry and hides the Personal grid;
//! - an advanced slot draws its item picture centred, dimmed when the count is 0, and the count at the bottom
//!   right in white (Exocet [`COUNT_POINTS`], placed by [`COUNT_INSET`]; size and placement measured on ref 21
//!   (approved): the layout names no count style);
//! - the Gems, Materials and Runes tabs show the Horadric Cube area with its transmute button (captures 21 to 23);
//!   `horadriccube_cover` covers the cube grid while the player has no Horadric Cube ([`StashCaps::cube`]; capture 21
//!   shows the open grid with a cube in the inventory, capture 18);
//! - the Shared tab's gold box shows the shared stash's own gold (capture 20, [`StashCaps::shared_gold`]).
//!
//! NAMED SERVER TABS: a caller-provided list ([`NamedTab`], mirroring the server's tab list) follows the fixed tabs in
//! the tab strip. The strip pages with two arrows once it holds more tabs than fit ([`StripGeometry`],
//! [`StashTabs::strip_hit`]); a named tab's allow / deny lists form its hover hint ([`NamedTab::hover_hint`]).
//!
//! UNRESOLVED (not drawn): `PreviousSeasonToggleDisplay`, the
//! tab notification (`tabNotificationDurationSeconds`), slot tooltips.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::assets::{Assets, UiMode};
use crate::draw::Rect;
use crate::horadric_cube_panel::{self, CubeCursorPlace, CubeEvent, CubeMove, CubePlace};
use crate::inventory::{button_enabled, draw_item_fitted, resolve_item_icon, CellFills, FeedbackStyle, Inventory, Item, Location, ServerCursor, Verdict};
use crate::inventory_layout::{ButtonLayout, GridImageLayout, GridLayout, ImageLayout, PanelBackground, PanelTransform, ScreenGrid};
use crate::jsonc::{self, LRect, Profile};
use crate::stash_panel::{fits, mode_text_style, swap_target, EmbeddedCubeFrame};
use crate::style::style_of;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{id, Frames, Ui};

/// The advanced slot count's point size: the installed profile's `$MediumFontSize` (26). The layout names no count
/// style; measured on ref 21 (approved): a "2" is 19 px tall in a 91 px slot interior, 20 units drawn at 26 points.
pub const COUNT_POINTS: f32 = 26.;
/// The count's right and bottom inset from the slot rect, in layout units. Measured on ref 21 (approved): the
/// digits end flush with the slot interior's right edge and 2 px above its bottom edge.
pub const COUNT_INSET: [f32; 2] = [0., -1.];
pub const CLASSIC_COUNT_POINTS: f32 = 7.5;
pub const CLASSIC_COUNT_INSET: [f32; 2] = [1., 0.];

pub const PERSONAL: usize = 0;
pub const SHARED: usize = 1;
/// Confirmed-view tab marker for an active named server tab.
pub const NAMED_TAB_VIEW: usize = usize::MAX;
/// The advanced tabs in `BankTabs` order and their widget names.
pub const ADVANCED: [(usize, &str); 3] = [(2, "advancedstash_gems"), (3, "advancedstash_materials"), (4, "advancedstash_runes")];

const ADVANCED_PREFIX: &str = "advancedstash_";
const OPEN_PANEL_PREFIX: &str = "PanelManager:OpenPanel:";

/// A `ButtonWidget` with its four frames.
#[derive(Clone, Debug)]
pub struct Arrow {
    pub rect: LRect,
    pub sheet: String,
    pub frames: Frames,
}

/// One `AdvancedStashSlotWidget`.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub code: String,
    pub rect: LRect,
}

/// One or more image tiles drawn as an advanced stash page's alternate backdrop.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OverlayBackdrop {
    pub tiles: Vec<ImageLayout>,
}

impl OverlayBackdrop {
    pub fn single(tile: ImageLayout) -> Self {
        Self { tiles: vec![tile] }
    }

    pub fn draw(&self, ui: &mut Ui<'_>, transform: PanelTransform, tint: [f32; 4]) {
        for tile in &self.tiles {
            let p = transform.point(tile.at);
            ui.image(&tile.sheet, tile.frame, p, tint);
        }
    }
}

/// One page of advanced stash slots with its optional overlay and cube plinth visibility.
#[derive(Clone, Debug)]
pub struct SlotPage {
    pub slots: Vec<Slot>,
    pub overlay: Option<OverlayBackdrop>,
    pub show_cube: bool,
}

/// A sub-page selector widget attached to a multi-page advanced stash tab.
#[derive(Clone, Debug)]
pub struct SubPageSelector {
    pub rect: LRect,
    pub sheet: String,
    pub label: Option<(LRect, String, Style)>,
    pub buttons: Vec<Arrow>,
}

/// Layout of one advanced stash tab, including any in-tab sub-pages and selectors.
#[derive(Clone, Debug)]
pub struct AdvancedTabLayout {
    pub tab: usize,
    pub widget: String,
    pub pages: Vec<SlotPage>,
    pub selectors: Vec<SubPageSelector>,
}

/// The installed extra tab widgets (module note), in the stash panel's layout units.
#[derive(Clone, Debug)]
pub struct StashTabsLayout {
    /// `backgroundFile`, one per tab
    pub backgrounds: Vec<String>,
    /// `StashNavigation` origin
    pub nav_at: [f32; 2],
    pub left: Option<Arrow>,
    pub right: Option<Arrow>,
    pub page_text: Option<(LRect, String, Style)>,
    /// All advanced tabs in `BankTabs` order with their pages, overlays and sub-page selectors.
    pub advanced_tabs: Vec<AdvancedTabLayout>,
    /// The advanced tabs in `BankTabs` order and their widget names ([`ADVANCED`] when the layout names none).
    pub advanced: Vec<(usize, String)>,
    /// slots of the advanced tabs, parallel to `advanced`
    pub slots: Vec<Vec<Slot>>,
    pub cube_cells: Option<ImageLayout>,
    pub cube_grid: Option<GridLayout>,
    pub cube_cover: Option<ImageLayout>,
    pub convert: Option<ButtonLayout>,
}

fn arrow(f: &Value) -> Option<Arrow> {
    let num = |k: &str| jsonc::num(f.get(k)).map(|v| v as u32);
    let explicit_normal = num("normalFrame");
    let normal = explicit_normal.unwrap_or(0);
    let classic_pair = explicit_normal.is_some() && normal > 0;
    let hovered = num("hoveredFrame").unwrap_or(if classic_pair { normal } else { 1 });
    let pressed = num("pressedFrame").unwrap_or(if classic_pair { normal + 1 } else { 2 });
    let disabled = num("disabledFrame").unwrap_or(if classic_pair { normal } else { 3 });
    Some(Arrow {
        rect: jsonc::rect_of(f.get("rect")),
        sheet: f.get("filename")?.as_str()?.to_string(),
        frames: Frames { normal, hovered, pressed, disabled },
    })
}

fn image(f: Option<Value>) -> Option<ImageLayout> {
    let f = f?;
    Some(ImageLayout { at: jsonc::xy_of(f.get("rect")), sheet: f.get("filename")?.as_str()?.to_string(), frame: jsonc::num(f.get("frame")).unwrap_or(0.) as u32 })
}

fn button(f: Option<Value>) -> Option<ButtonLayout> {
    let f = f?;
    let string = |k: &str| f.get(k).and_then(Value::as_str).map(str::to_string);
    Some(ButtonLayout {
        at: jsonc::xy_of(f.get("rect")),
        sheet: string("filename")?,
        hovered_frame: jsonc::num(f.get("hoveredFrame")).unwrap_or(3.) as u32,
        tooltip: string("tooltipString").unwrap_or_default(),
        sound: string("sound"),
        message: string("onClickMessage").unwrap_or_default(),
        fields: f,
    })
}

impl StashTabsLayout {
    /// Reads the merged Expansion bank tree (`stash_panel::StashLayout::load`'s tree).
    pub fn from_tree(tree: &Value, profile: &Profile) -> Result<Self, String> {
        let root = profile.resolve(tree.get("fields").unwrap_or(&Value::Null));
        let backgrounds: Vec<String> =
            root.get("backgroundFile").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
        if backgrounds.is_empty() {
            return Err("no backgroundFile list (not the Expansion bank layout)".into());
        }
        let f = |name: &str| jsonc::fields(tree, profile, name);
        let nav_at = f("StashNavigation").map(|n| jsonc::xy_of(n.get("rect"))).unwrap_or([0.; 2]);
        let page_text = f("CurrentSharedStashText").map(|t| {
            let style = style_of(t.get("style").unwrap_or(&Value::Null)).align(HAlign::Center, VAlign::Center);
            (jsonc::rect_of(t.get("rect")), t.get("text").and_then(Value::as_str).unwrap_or("").to_string(), style)
        });
        let (direct_tabs, trailing_tabs) = discover_advanced(tree, f("BankTabs").as_ref());
        let (overlays_by_widget, selector_groups) = scan_root_children(tree, profile);
        let cube_grid_fields = f("horadriccube_grid");
        let cube_cover_fields = f("horadriccube_cover");
        let cube_cells_fields = f("horadriccube_cells");
        let default_cell = profile_cell_size(profile);
        let cube_plinth = cube_plinth_rect(cube_grid_fields.as_ref(), cube_cover_fields.as_ref(), cube_cells_fields.as_ref(), default_cell);

        struct DiscoveredContainer {
            tab: usize,
            widget: String,
            groups: Vec<Vec<Slot>>,
            overlays: Vec<OverlayBackdrop>,
        }

        let containers: Vec<DiscoveredContainer> = direct_tabs
            .into_iter()
            .map(|(tab, name)| {
                let overlays = overlays_by_widget.get(&name).cloned().unwrap_or_default();
                let raw_slots = read_container_slots(tree, profile, &name);
                let groups = partition_slots(&raw_slots, overlays.len());
                DiscoveredContainer { tab, widget: name, groups, overlays }
            })
            .collect();

        let mut remaining_extra: usize = containers.iter().map(|c| c.groups.len().saturating_sub(1)).sum();
        let mut in_tab_selectors: HashMap<usize, Vec<SubPageSelector>> = HashMap::new();
        for group in selector_groups {
            let s = group.len();
            if s < 2 {
                continue;
            }
            if let Some(idx) = containers.iter().enumerate().position(|(i, c)| {
                !in_tab_selectors.contains_key(&i) && c.groups.len() == s && remaining_extra.saturating_sub(s - 1) >= trailing_tabs.len()
            }) {
                remaining_extra -= s - 1;
                in_tab_selectors.insert(idx, group);
            }
        }

        let make_page = |slots: Vec<Slot>, overlay: Option<OverlayBackdrop>| -> SlotPage {
            let show_cube = cube_plinth.is_none_or(|plinth| !slots.iter().any(|s| overlaps_positive(s.rect, plinth)));
            SlotPage { slots, overlay, show_cube }
        };

        let mut advanced_tabs: Vec<AdvancedTabLayout> = Vec::new();
        let mut trailing_iter = trailing_tabs.into_iter();
        for (i, container) in containers.into_iter().enumerate() {
            if let Some(selectors) = in_tab_selectors.remove(&i) {
                let pages = container
                    .groups
                    .into_iter()
                    .enumerate()
                    .map(|(k, group)| {
                        let overlay = if k == 0 { None } else { container.overlays.get(k - 1).cloned() };
                        make_page(group, overlay)
                    })
                    .collect();
                advanced_tabs.push(AdvancedTabLayout { tab: container.tab, widget: container.widget, pages, selectors });
            } else {
                let mut groups_iter = container.groups.into_iter();
                let first = groups_iter.next().unwrap_or_default();
                advanced_tabs.push(AdvancedTabLayout {
                    tab: container.tab,
                    widget: container.widget.clone(),
                    pages: vec![make_page(first, None)],
                    selectors: Vec::new(),
                });
                for (k, group) in groups_iter.enumerate() {
                    let Some(extra_tab) = trailing_iter.next() else { break };
                    let overlay = container.overlays.get(k).cloned();
                    advanced_tabs.push(AdvancedTabLayout {
                        tab: extra_tab,
                        widget: container.widget.clone(),
                        pages: vec![make_page(group, overlay)],
                        selectors: Vec::new(),
                    });
                }
            }
        }
        advanced_tabs.sort_by_key(|t| t.tab);
        let advanced: Vec<(usize, String)> = advanced_tabs.iter().map(|t| (t.tab, t.widget.clone())).collect();
        let slots: Vec<Vec<Slot>> = advanced_tabs.iter().map(|t| t.pages.iter().flat_map(|p| p.slots.iter().cloned()).collect()).collect();

        let cube_grid = cube_grid_fields.map(|g| {
            let mut grid = GridLayout::from_widget(jsonc::xy_of(g.get("rect")), &g);
            if grid.cell[0] <= 0. || grid.cell[1] <= 0. {
                grid.cell = [default_cell[0] * grid.scale, default_cell[1] * grid.scale];
            }
            grid
        });
        Ok(StashTabsLayout {
            backgrounds,
            nav_at,
            left: f("StashLeftArrow").as_ref().and_then(arrow),
            right: f("StashRightArrow").as_ref().and_then(arrow),
            page_text,
            advanced_tabs,
            advanced,
            slots,
            cube_cells: image(cube_cells_fields),
            cube_grid,
            cube_cover: image(cube_cover_fields),
            convert: button(f("convert")),
        })
    }

    pub fn slots(&self, tab: usize) -> &[Slot] {
        self.advanced.iter().position(|(t, _)| *t == tab).map_or(&[], |i| &self.slots[i])
    }

    /// Slots on a specific `sub_page` of `tab`.
    pub fn page_slots(&self, tab: usize, sub_page: usize) -> &[Slot] {
        self.advanced_tab(tab).and_then(|t| t.pages.get(sub_page)).map_or(&[], |p| p.slots.as_slice())
    }

    /// Iterates every slot across all advanced tabs and their sub-pages.
    pub fn all_slots(&self) -> impl Iterator<Item = &Slot> {
        self.advanced_tabs.iter().flat_map(|t| t.pages.iter().flat_map(|p| p.slots.iter()))
    }

    /// Number of sub-pages owned by `tab` (0 when `tab` is not an advanced tab).
    pub fn sub_page_count(&self, tab: usize) -> usize {
        self.advanced_tab(tab).map_or(0, |t| t.pages.len())
    }

    /// Full multi-page layout metadata for `tab`, if it is an advanced tab.
    pub fn advanced_tab(&self, tab: usize) -> Option<&AdvancedTabLayout> {
        self.advanced_tabs.iter().find(|t| t.tab == tab)
    }

    /// Replaces `_` with `@` in slot codes when the table holds the `@` code and not the `_` code.
    pub fn normalize_codes(&mut self, mut code_exists: impl FnMut(&str) -> bool) {
        let mut fix = |code: &mut String| {
            if !code_exists(code) && code.contains('_') {
                let alt = code.replace('_', "@");
                if code_exists(&alt) {
                    *code = alt;
                }
            }
        };
        for tab in &mut self.advanced_tabs {
            for page in &mut tab.pages {
                for slot in &mut page.slots {
                    fix(&mut slot.code);
                }
            }
        }
        for group in &mut self.slots {
            for slot in group {
                fix(&mut slot.code);
            }
        }
    }

    /// True when the layout installs `tab` as an advanced (stackable) tab.
    pub fn has_advanced_tab(&self, tab: usize) -> bool {
        self.advanced.iter().any(|(t, _)| *t == tab)
    }

    /// Returns the advanced tab index owning `code`, ignoring ASCII case and padding.
    pub fn tab_for_code(&self, code: &str) -> Option<usize> {
        let code = code.trim();
        if code.is_empty() {
            return None;
        }
        self.advanced_tabs.iter().find_map(|t| {
            t.pages
                .iter()
                .flat_map(|p| p.slots.iter())
                .any(|slot| slot.code.trim().eq_ignore_ascii_case(code))
                .then_some(t.tab)
        })
    }
}

enum HiddenImage {
    Overlay(Option<(String, u32)>, ImageLayout),
    Selector(String, SubPageSelector),
}

fn tile_stem(name: &str) -> Option<(String, u32)> {
    let (stem, suffix) = name.rsplit_once('_')?;
    if stem.is_empty() || suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((stem.to_string(), suffix.parse().ok()?))
}

fn parse_hidden_image(widget: &Value, profile: &Profile) -> Option<HiddenImage> {
    if widget.get("type").and_then(Value::as_str) != Some("ImageWidget") {
        return None;
    }
    let fields = profile.resolve(widget.get("fields").unwrap_or(&Value::Null));
    if fields.get("visible").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let sheet = fields.get("filename").and_then(Value::as_str)?.to_string();
    let kids = widget.get("children").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let has_button = kids.iter().any(|k| k.get("type").and_then(Value::as_str) == Some("ButtonWidget"));
    if !has_button {
        let stem = widget.get("name").and_then(Value::as_str).and_then(tile_stem);
        return Some(HiddenImage::Overlay(
            stem,
            ImageLayout {
                at: jsonc::xy_of(fields.get("rect")),
                sheet,
                frame: jsonc::num(fields.get("frame")).unwrap_or(0.) as u32,
            },
        ));
    }
    if fields.get("rect").is_none() {
        return None;
    }
    let mut message: Option<String> = None;
    let mut label: Option<(LRect, String, Style)> = None;
    let mut buttons: Vec<Arrow> = Vec::new();
    for k in kids {
        let Some(kf) = k.get("fields").map(|f| profile.resolve(f)) else { continue };
        match k.get("type").and_then(Value::as_str) {
            Some("TextBoxWidget") if label.is_none() => {
                let style = style_of(kf.get("style").unwrap_or(&Value::Null));
                let text = kf.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                label = Some((jsonc::rect_of(kf.get("rect")), text, style));
            }
            Some("ButtonWidget") => {
                if message.is_none()
                    && let Some(msg) = kf.get("onClickMessage").and_then(Value::as_str)
                    && msg.starts_with(OPEN_PANEL_PREFIX)
                {
                    message = Some(msg.to_string());
                }
                if let Some(btn) = arrow(&kf) {
                    buttons.push(btn);
                }
            }
            _ => {}
        }
    }
    let message = message?;
    Some(HiddenImage::Selector(message, SubPageSelector { rect: jsonc::rect_of(fields.get("rect")), sheet, label, buttons }))
}

fn scan_root_children(tree: &Value, profile: &Profile) -> (HashMap<String, Vec<OverlayBackdrop>>, Vec<Vec<SubPageSelector>>) {
    let mut overlays_by_widget: HashMap<String, Vec<OverlayBackdrop>> = HashMap::new();
    let mut pending_overlays: Vec<(Option<(String, u32)>, OverlayBackdrop)> = Vec::new();
    let mut selector_keys: Vec<String> = Vec::new();
    let mut selector_groups: Vec<Vec<SubPageSelector>> = Vec::new();
    let children = tree.get("children").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    for child in children {
        if let Some(hidden) = parse_hidden_image(child, profile) {
            match hidden {
                HiddenImage::Overlay(stem_idx, tile) => {
                    let merged = match (pending_overlays.last_mut(), stem_idx.as_ref()) {
                        (Some((Some((prev_stem, prev_idx)), backdrop)), Some((stem, idx)))
                            if prev_stem == stem && *idx > *prev_idx =>
                        {
                            *prev_idx = *idx;
                            backdrop.tiles.push(tile.clone());
                            true
                        }
                        _ => false,
                    };
                    if !merged {
                        pending_overlays.push((stem_idx, OverlayBackdrop::single(tile)));
                    }
                    continue;
                }
                HiddenImage::Selector(msg, sel) => {
                    pending_overlays.clear();
                    if let Some(pos) = selector_keys.iter().position(|k| k == &msg) {
                        selector_groups[pos].push(sel);
                    } else {
                        selector_keys.push(msg);
                        selector_groups.push(vec![sel]);
                    }
                    continue;
                }
            }
        }
        if let Some(name) = child.get("name").and_then(Value::as_str)
            && name.starts_with(ADVANCED_PREFIX)
        {
            if !pending_overlays.is_empty() {
                let backdrops = std::mem::take(&mut pending_overlays).into_iter().map(|(_, b)| b).collect();
                overlays_by_widget.insert(name.to_string(), backdrops);
            }
        } else {
            pending_overlays.clear();
        }
    }
    (overlays_by_widget, selector_groups)
}

fn read_container_slots(tree: &Value, profile: &Profile, name: &str) -> Vec<Slot> {
    let mut out = Vec::new();
    if let Some(kids) = jsonc::find(tree, name).and_then(|w| w.get("children")).and_then(Value::as_array) {
        for k in kids {
            if k.get("type").and_then(Value::as_str) != Some("AdvancedStashSlotWidget") {
                continue;
            }
            let Some(kf) = k.get("fields").map(|f| profile.resolve(f)) else { continue };
            let Some(code) = kf.get("itemCode").and_then(Value::as_str) else { continue };
            out.push(Slot { code: code.to_string(), rect: jsonc::rect_of(kf.get("rect")) });
        }
    }
    out
}

fn partition_by_overlap(slots: &[Slot]) -> Vec<Vec<Slot>> {
    let mut groups: Vec<Vec<Slot>> = Vec::new();
    let mut current: Vec<Slot> = Vec::new();
    for slot in slots {
        if current.iter().any(|prev| overlaps_majority(prev.rect, slot.rect)) {
            groups.push(std::mem::take(&mut current));
        }
        current.push(slot.clone());
    }
    if !current.is_empty() || groups.is_empty() {
        groups.push(current);
    }
    groups
}

fn partition_by_origin_jump(slots: &[Slot]) -> Vec<Vec<Slot>> {
    let mut groups: Vec<Vec<Slot>> = Vec::new();
    let mut current: Vec<Slot> = Vec::new();
    for slot in slots {
        if current.last().is_some_and(|prev| slot.rect.y < prev.rect.y && slot.rect.x < prev.rect.x) {
            groups.push(std::mem::take(&mut current));
        }
        current.push(slot.clone());
    }
    if !current.is_empty() || groups.is_empty() {
        groups.push(current);
    }
    groups
}

fn partition_slots(slots: &[Slot], expected_extra: usize) -> Vec<Vec<Slot>> {
    let mut groups = partition_by_overlap(slots);
    if expected_extra == 0 {
        groups.truncate(1);
        return groups;
    }
    if groups.len() < expected_extra + 1 {
        return partition_by_origin_jump(slots);
    }
    groups
}

fn union_lrect(a: LRect, b: LRect) -> LRect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = (a.x + a.w).max(b.x + b.w);
    let bottom = (a.y + a.h).max(b.y + b.h);
    LRect { x, y, w: right - x, h: bottom - y }
}

fn profile_cell_size(profile: &Profile) -> [f32; 2] {
    let resolved = profile.resolve(&Value::String("$ItemCellSize".into()));
    let xy = jsonc::xy_of(Some(&resolved));
    if xy[0] > 0. && xy[1] > 0. { xy } else { [98., 98.] }
}

fn cube_plinth_rect(grid: Option<&Value>, cover: Option<&Value>, cells: Option<&Value>, default_cell: [f32; 2]) -> Option<LRect> {
    let mut plinth = grid.and_then(|g| {
        let origin = jsonc::xy_of(g.get("rect"));
        let scale = jsonc::rect_scale(g.get("rect"));
        let count = jsonc::xy_of(g.get("cellCount"));
        let raw_cell = jsonc::xy_of(g.get("cellSize"));
        let cell_w = if raw_cell[0] > 0. { raw_cell[0] } else { default_cell[0] };
        let cell_h = if raw_cell[1] > 0. { raw_cell[1] } else { default_cell[1] };
        let w = count[0] * cell_w * scale;
        let h = count[1] * cell_h * scale;
        (w > 0. && h > 0.).then_some(LRect { x: origin[0], y: origin[1], w, h })
    });
    for extra in [cover, cells].into_iter().flatten() {
        let r = jsonc::rect_of(extra.get("rect"));
        if r.w > 0. && r.h > 0. {
            plinth = Some(match plinth {
                Some(a) => union_lrect(a, r),
                None => r,
            });
        }
    }
    plinth
}

fn overlaps_positive(a: LRect, b: LRect) -> bool {
    if a.w <= 0. || a.h <= 0. || b.w <= 0. || b.h <= 0. {
        return false;
    }
    let ox = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let oy = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    ox > 0. && oy > 0.
}

fn load_misc_codes(assets: &Assets) -> HashSet<String> {
    let Ok(bytes) = assets.read_game_file(crate::merchant_prices::MISC) else {
        return HashSet::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    let Some(header) = lines.next() else {
        return HashSet::new();
    };
    let Some(code_col) = header.split('\t').position(|c| c.trim().eq_ignore_ascii_case("code")) else {
        return HashSet::new();
    };
    let mut codes = HashSet::new();
    for line in lines {
        if let Some(code) = line.split('\t').nth(code_col) {
            let trimmed = code.trim();
            if !trimmed.is_empty() {
                codes.insert(trimmed.to_ascii_lowercase());
            }
        }
    }
    codes
}

/// Discovers direct `advancedstash_*` matches and unmapped trailing `BankTabs` indices (`> SHARED`).
fn discover_advanced(tree: &Value, bank_tabs: Option<&Value>) -> (Vec<(usize, String)>, Vec<usize>) {
    let labels = bank_tabs.and_then(|b| b.get("textStrings")).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let tab_count = bank_tabs
        .and_then(|b| jsonc::num(b.get("tabCount")).map(|n| n.max(0.) as usize))
        .unwrap_or(0)
        .max(labels.len())
        .max(bank_tabs.and_then(|b| b.get("inactiveFrames")).and_then(Value::as_array).map_or(0, Vec::len))
        .max(bank_tabs.and_then(|b| b.get("activeFrames")).and_then(Value::as_array).map_or(0, Vec::len));
    let mut found = Vec::new();
    let mut unmapped = Vec::new();
    for (tab, label) in labels.iter().enumerate().skip(SHARED + 1) {
        let matched = label
            .as_str()
            .map(|s| s.trim().trim_start_matches('@').to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .map(|s| format!("{ADVANCED_PREFIX}{s}"))
            .filter(|name| jsonc::find(tree, name).is_some());
        match matched {
            Some(name) => found.push((tab, name)),
            None => unmapped.push(tab),
        }
    }
    if found.is_empty() {
        let has_default_container = ADVANCED.iter().any(|&(_, name)| jsonc::find(tree, name).is_some());
        let base: Vec<(usize, String)> = if tab_count == 0 || has_default_container {
            ADVANCED.iter().map(|&(tab, name)| (tab, name.to_string())).collect()
        } else {
            Vec::new()
        };
        let next_tab = base.iter().map(|(t, _)| t + 1).max().unwrap_or(SHARED + 1);
        let trailing = (next_tab..tab_count).collect();
        (base, trailing)
    } else {
        for tab in labels.len().max(SHARED + 1)..tab_count {
            unmapped.push(tab);
        }
        (found, unmapped)
    }
}

fn overlaps_majority(a: LRect, b: LRect) -> bool {
    if (a.x == 0. && a.y == 0.) || (b.x == 0. && b.y == 0.) {
        return false;
    }
    let min_area = (a.w * a.h).min(b.w * b.h);
    if min_area <= 0. {
        return false;
    }
    let ox = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let oy = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    ox > 0. && oy > 0. && ox * oy * 2. >= min_area
}

/// True when `tab` is one of the stackable Gems / Materials / Runes tabs.
pub fn is_advanced_tab(tab: usize) -> bool {
    matches!(tab, 2..=4)
}

/// Compact stack count label for an advanced stash slot (`0` draws nothing; `1..=9_999` draws exact digits;
/// larger stacks abbreviate to `Nk` / `NM` so digits fit inside the 98-unit slot cell).
pub fn format_stack_count(count: u32) -> Option<String> {
    match count {
        0 => None,
        1..=9_999 => Some(count.to_string()),
        10_000..=999_999 => Some(format!("{}k", count / 1_000)),
        _ => Some(format!("{}M", count / 1_000_000)),
    }
}

/// One advanced stash entry the host confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdvancedCount {
    pub code: String,
    pub count: u32,
    /// The item picture's layout sprite (`items/...`), resolved by the host.
    pub icon: Option<String>,
}

/// What the host's server supports (module HOST POLICY); the default (1.14d) supports nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StashCaps {
    /// Shared pages; 0: no Shared tab.
    pub shared_pages: u8,
    /// Advanced stash counts; None: no Gems / Materials / Runes tabs.
    pub advanced: Option<Vec<AdvancedCount>>,
    /// The shared stash's gold as the server confirms it; None: not drawn.
    pub shared_gold: Option<u32>,
    /// The player has a Horadric Cube (the cube area shows its grid, not `horadriccube_cover`).
    pub cube: bool,
}

impl StashCaps {
    pub fn tab_enabled(&self, tab: usize) -> bool {
        match tab {
            PERSONAL => true,
            SHARED => self.shared_pages > 0,
            _ => self.advanced.is_some(),
        }
    }
}

/// A left click on an installed advanced slot. The host resolves the operation against confirmed state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdvancedClick {
    pub tab: usize,
    pub code: String,
    pub ctrl: bool,
    pub shift: bool,
}

/// A request from the extra tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabsEvent {
    SelectTab(usize),
    /// Shared page (0-based) chosen with the arrows.
    SharedPage(u8),
    /// A named server tab (index into [`StashTabs::named_tabs`]) chosen in the strip.
    NamedTab(usize),
}

/// A caller-provided named server tab, mirroring the server's tab list entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NamedTab {
    /// Server tab number.
    pub tab: u16,
    /// Server page of that tab.
    pub page: u16,
    /// Grid size in cells.
    pub w: u8,
    pub h: u8,
    pub name: String,
    /// Item classes the tab accepts; empty: no restriction.
    pub allow: Vec<String>,
    /// Item classes the tab refuses.
    pub deny: Vec<String>,
}

impl NamedTab {
    /// The hover hint with the default "Allow" / "Deny" labels; None when the tab has no restriction.
    pub fn hover_hint(&self) -> Option<String> {
        self.hover_hint_with("Allow", "Deny")
    }

    /// The hover hint: one `label: a, b` line for the allow list and one for the deny list (blank entries dropped).
    pub fn hover_hint_with(&self, allow_label: &str, deny_label: &str) -> Option<String> {
        let line = |label: &str, list: &[String]| {
            let items: Vec<&str> = list.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
            (!items.is_empty()).then(|| format!("{label}: {}", items.join(", ")))
        };
        let lines: Vec<String> = [line(allow_label, &self.allow), line(deny_label, &self.deny)].into_iter().flatten().collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

/// One entry of the tab strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripTab {
    /// Personal, Shared or an advanced tab (its `BankTabs` index).
    Fixed(usize),
    /// A named server tab (index into [`StashTabs::named_tabs`]).
    Named(usize),
}

/// What a point on the strip hits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripHit {
    Prev,
    Next,
    Tab(StripTab),
}

/// What a click on the strip did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripResponse {
    /// A tab was chosen.
    Event(TabsEvent),
    /// An arrow moved the visible window.
    Paged,
}

/// The strip tabs shown: `len` entries from `first` of `total`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StripWindow {
    pub first: usize,
    pub len: usize,
    pub total: usize,
}

impl StripWindow {
    /// More tabs than fit: the paging arrows are shown.
    pub fn overflow(&self) -> bool {
        self.len < self.total
    }

    pub fn can_prev(&self) -> bool {
        self.first > 0
    }

    pub fn can_next(&self) -> bool {
        self.first + self.len < self.total
    }
}

/// The strip's one-row geometry in layout units: tabs left to right, with an arrow at each end on overflow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripGeometry {
    pub at: [f32; 2],
    pub tab: [f32; 2],
    pub padding: f32,
    pub arrow: [f32; 2],
}

impl StripGeometry {
    /// The strip of a `BankTabs` bar with arrows of `arrow` size.
    pub fn from_bar(bar: &crate::stash_panel::TabBarLayout, arrow: [f32; 2]) -> Self {
        StripGeometry { at: bar.at, tab: bar.tab_size, padding: bar.padding[0], arrow }
    }

    fn step(&self) -> f32 {
        self.tab[0] + self.padding
    }

    fn arrow_step(&self) -> f32 {
        self.arrow[0] + self.padding
    }

    /// How many of `total` tabs fit in `width`; all of them unless the arrows are needed (never fewer than one).
    pub fn capacity(&self, width: f32, total: usize) -> usize {
        if total == 0 || self.step() <= 0. || total as f32 * self.step() - self.padding <= width {
            return total;
        }
        let usable = width - 2. * self.arrow_step() + self.padding;
        ((usable / self.step()).floor().max(1.) as usize).min(total)
    }

    /// Layout rect of the tab shown at window position `slot`.
    pub fn tab_rect(&self, slot: usize, overflow: bool) -> LRect {
        let lead = if overflow { self.arrow_step() } else { 0. };
        LRect { x: self.at[0] + lead + self.step() * slot as f32, y: self.at[1], w: self.tab[0], h: self.tab[1] }
    }

    pub fn prev_rect(&self) -> LRect {
        LRect { x: self.at[0], y: self.at[1], w: self.arrow[0], h: self.arrow[1] }
    }

    /// The next arrow after `len` visible tabs.
    pub fn next_rect(&self, len: usize) -> LRect {
        LRect { x: self.at[0] + self.arrow_step() + self.step() * len as f32, y: self.at[1], w: self.arrow[0], h: self.arrow[1] }
    }
}

fn contains(r: LRect, p: [f32; 2]) -> bool {
    p[0] >= r.x && p[0] < r.x + r.w && p[1] >= r.y && p[1] < r.y + r.h
}

#[derive(Default)]
pub(crate) struct EmbeddedCubeState {
    pub selected: Option<(u32, (u8, u8))>,
    pub hovered: Option<(u32, Rect)>,
    pub grid_pressed: bool,
    pub event: Option<CubeEvent>,
    pub cursor_place: Option<CubeCursorPlace>,
}

impl EmbeddedCubeState {
    pub(crate) fn clear_input(&mut self) {
        self.hovered = None;
        self.grid_pressed = false;
        self.event = None;
        self.cursor_place = None;
    }

    pub(crate) fn clear_all(&mut self) {
        self.selected = None;
        self.clear_input();
    }

    pub(crate) fn selection<'a>(&self, cube: &'a Inventory<'a>) -> Option<&'a Item<'a>> {
        let (id, (column, row)) = self.selected?;
        cube.items.iter().find(|item| item.id == id && item.location == Location::Bag { column, row })
    }
}

pub(crate) struct EmbeddedCubeDrawCtx<'a, 'b> {
    pub frame: &'a EmbeddedCubeFrame<'a>,
    pub state: &'b mut EmbeddedCubeState,
    pub server_cursor: Option<ServerCursor>,
    pub fills: Option<CellFills>,
    pub feedback_style: Option<FeedbackStyle>,
}

fn cube_item_at<'a>(cube: &'a Inventory<'a>, cell: (u8, u8)) -> Option<&'a Item<'a>> {
    cube.items.iter().find(|item| match item.location {
        Location::Bag { column, row } => {
            Rect::new(column.into(), row.into(), item.size[0].into(), item.size[1].into()).contains([f32::from(cell.0), f32::from(cell.1)])
        }
        Location::Equipment(_) => false,
    })
}

fn embedded_cube_placement(
    cube: &Inventory<'_>,
    server_cursor: Option<ServerCursor>,
    carried: Option<&Item<'_>>,
    selected: Option<&Item<'_>>,
    cell: (u8, u8),
) -> Option<Verdict> {
    if cell.0 >= cube.size[0] || cell.1 >= cube.size[1] {
        return None;
    }
    if let Some(cursor) = server_cursor {
        return Some(match cursor.size {
            Some(size) if fits(cube, cursor.id, size, cell.0, cell.1) => Verdict::Accepted,
            Some(size) if swap_target(cube, cursor.id, size, cell.0, cell.1).is_some() => Verdict::Swap,
            _ => Verdict::Rejected,
        });
    }
    let (id, size) = match (carried, selected) {
        (Some(_), Some(_)) => return Some(Verdict::Rejected),
        (Some(item), None) => (item.id, item.size),
        (None, Some(item)) => (item.id, item.size),
        (None, None) => return None,
    };
    Some(if fits(cube, id, size, cell.0, cell.1) { Verdict::Accepted } else { Verdict::Rejected })
}

#[derive(Default)]
pub(crate) struct DrawSlotsResult {
    pub event: Option<TabsEvent>,
    pub click: Option<AdvancedClick>,
    pub slot_clicked: bool,
    pub selector_clicked: bool,
    pub over_selector: bool,
    pub over_cube: bool,
    pub cube_clicked: bool,
}

/// The stash panel's tab state (kept by `StashPanel`).
#[derive(Clone, Debug, Default)]
pub struct StashTabs {
    caps: StashCaps,
    tab: usize,
    page: u8,
    sub_pages: Vec<(usize, usize)>,
    hovered_slot: Option<(String, Rect)>,
    layout: Option<Result<StashTabsLayout, String>>,
    loaded_classic: Option<bool>,
    named: Vec<NamedTab>,
    named_selected: Option<usize>,
    strip_first: usize,
    reveal_active: bool,
}

impl StashTabs {
    /// The host's capabilities for this frame (a tab that lost its capability falls back to Personal).
    pub fn set_caps(&mut self, caps: StashCaps) {
        if caps.shared_pages == 0 || self.page >= caps.shared_pages {
            self.page = 0;
        }
        self.caps = caps;
        let keep = if self.layout.is_none() { self.caps.tab_enabled(self.tab) } else { self.tab_enabled(self.tab) };
        if !keep {
            self.tab = PERSONAL;
        }
    }

    fn installed_layout(&self) -> Option<&StashTabsLayout> {
        self.layout.as_ref().and_then(|l| l.as_ref().ok())
    }

    /// True when `tab` is an advanced tab of the installed layout ([`ADVANCED`] until the layout is read).
    pub fn is_advanced(&self, tab: usize) -> bool {
        self.installed_layout().map_or_else(|| is_advanced_tab(tab), |l| l.has_advanced_tab(tab))
    }

    /// Whether `tab` can be chosen: Personal always, Shared and the advanced tabs behind their capability.
    pub fn tab_enabled(&self, tab: usize) -> bool {
        match tab {
            PERSONAL | SHARED => self.caps.tab_enabled(tab),
            _ => self.caps.tab_enabled(tab) && self.is_advanced(tab),
        }
    }

    /// Active sub-page index for `tab` (0 by default, clamped to the loaded page count).
    pub fn sub_page(&self, tab: usize) -> usize {
        let raw = self.sub_pages.iter().find_map(|&(t, p)| (t == tab).then_some(p)).unwrap_or(0);
        match self.installed_layout().and_then(|l| l.advanced_tab(tab)) {
            Some(t) if !t.pages.is_empty() => raw.min(t.pages.len() - 1),
            _ => raw,
        }
    }

    /// Sets the active sub-page index for `tab` (clamped to the loaded page count).
    pub fn set_sub_page(&mut self, tab: usize, page: usize) {
        let clamped = match self.installed_layout().and_then(|l| l.advanced_tab(tab)) {
            Some(t) if !t.pages.is_empty() => page.min(t.pages.len() - 1),
            _ => page,
        };
        if let Some(entry) = self.sub_pages.iter_mut().find(|(t, _)| *t == tab) {
            entry.1 = clamped;
        } else {
            self.sub_pages.push((tab, clamped));
        }
    }

    /// Advanced slot code and screen rect hovered in the last drawn frame.
    pub fn hovered_slot(&self) -> Option<(&str, Rect)> {
        self.hovered_slot.as_ref().map(|(code, rect)| (code.as_str(), *rect))
    }

    pub(crate) fn clear_hovered_slot(&mut self) {
        self.hovered_slot = None;
    }

    /// Installed advanced slots include materials the player has never deposited.
    pub fn has_material_slot(&self, code: &str) -> bool {
        self.caps.advanced.is_some() && self.layout_has_material_slot(code)
    }

    /// True when `code` owns a primary slot in the loaded advanced stash layout, regardless of open-stash caps.
    pub fn layout_has_material_slot(&self, code: &str) -> bool {
        let code = code.trim();
        !code.is_empty() && matches!(&self.layout, Some(Ok(layout)) if layout.tab_for_code(code).is_some())
    }

    /// Confirmed count stored in an advanced stash slot for `code` (case-insensitive, trimmed).
    pub fn slot_count(&self, code: &str) -> u32 {
        let code = code.trim();
        if code.is_empty() {
            return 0;
        }
        self.caps
            .advanced
            .as_deref()
            .and_then(|counts| counts.iter().find(|c| c.code.trim().eq_ignore_ascii_case(code)))
            .map_or(0, |entry| entry.count)
    }

    /// Filters slots of an advanced tab by optional substring `query` and `non_empty_only`.
    /// Returns `(item_code, count)` pairs in layout order; empty outside enabled advanced tabs.
    pub fn filter_slots(&self, tab: usize, query: &str, non_empty_only: bool) -> Vec<(String, u32)> {
        if !self.tab_enabled(tab) || !self.is_advanced(tab) {
            return Vec::new();
        }
        let Some(layout) = self.installed_layout() else {
            return Vec::new();
        };
        let Some(tab_layout) = layout.advanced_tab(tab) else {
            return Vec::new();
        };
        let needle = query.trim().to_ascii_lowercase();
        tab_layout
            .pages
            .iter()
            .flat_map(|page| page.slots.iter())
            .filter_map(|slot| {
                let count = self.slot_count(&slot.code);
                if non_empty_only && count == 0 {
                    return None;
                }
                if !needle.is_empty() && !slot.code.to_ascii_lowercase().contains(&needle) {
                    return None;
                }
                Some((slot.code.clone(), count))
            })
            .collect()
    }

    pub fn tab(&self) -> usize {
        self.tab
    }

    /// The remembered Shared page only belongs to the Shared tab.
    pub(crate) fn target(&self) -> (usize, u8) {
        if let Some(named) = self.named_selected {
            (NAMED_TAB_VIEW, u8::try_from(named).unwrap_or(u8::MAX))
        } else {
            (self.tab, if self.tab == SHARED { self.page } else { 0 })
        }
    }

    pub fn page(&self) -> u8 {
        self.page
    }

    /// The gold box of the chosen extra tab: the shared stash's confirmed gold on Shared, none elsewhere.
    pub fn gold(&self) -> Option<u32> {
        (self.tab == SHARED).then_some(self.caps.shared_gold).flatten()
    }

    /// Choose a tab (refused without its capability); leaves any named tab.
    pub fn select(&mut self, tab: usize) -> bool {
        let ok = self.tab_enabled(tab);
        if ok {
            self.tab = tab;
            self.named_selected = None;
            self.reveal_active = true;
        }
        ok
    }

    /// The named server tabs, in strip order after the fixed tabs.
    pub fn named_tabs(&self) -> &[NamedTab] {
        &self.named
    }

    /// Replaces the named server tabs; a chosen tab that no longer exists is left.
    pub fn set_named_tabs(&mut self, named: Vec<NamedTab>) {
        self.named = named;
        if self.named_selected.is_some_and(|i| i >= self.named.len()) {
            self.named_selected = None;
        }
    }

    /// The chosen named tab. While one is chosen [`StashTabs::tab`] reads Personal and the Personal grid is not drawn.
    pub fn selected_named(&self) -> Option<&NamedTab> {
        self.named_selected.and_then(|i| self.named.get(i))
    }

    /// The chosen named tab's index into [`StashTabs::named_tabs`].
    pub fn named_selected_index(&self) -> Option<usize> {
        self.named_selected
    }

    /// Choose the named tab `index` (refused past the list).
    pub fn select_named(&mut self, index: usize) -> bool {
        let ok = index < self.named.len();
        if ok {
            self.tab = PERSONAL;
            self.named_selected = Some(index);
            self.reveal_active = true;
        }
        ok
    }

    /// The hover hint of the named tab `index` (module NAMED SERVER TABS).
    pub fn named_hint(&self, index: usize) -> Option<String> {
        self.named.get(index).and_then(NamedTab::hover_hint)
    }

    /// The strip entries: Personal, Shared, the advanced tabs, then the named server tabs.
    pub fn strip_tabs(&self) -> Vec<StripTab> {
        let advanced: Vec<usize> = match self.installed_layout() {
            Some(l) => l.advanced.iter().map(|&(t, _)| t).collect(),
            None => ADVANCED.iter().map(|&(t, _)| t).collect(),
        };
        [PERSONAL, SHARED]
            .into_iter()
            .chain(advanced)
            .map(StripTab::Fixed)
            .chain((0..self.named.len()).map(StripTab::Named))
            .collect()
    }

    /// The chosen strip entry.
    pub fn strip_active(&self) -> StripTab {
        self.named_selected.map_or(StripTab::Fixed(self.tab), StripTab::Named)
    }

    /// The visible window of a strip showing `capacity` tabs at most (a chosen tab is revealed until paged away).
    pub fn strip_window(&self, capacity: usize) -> StripWindow {
        let tabs = self.strip_tabs();
        let total = tabs.len();
        let len = capacity.clamp(1, total);
        let mut first = self.strip_first.min(total - len);
        if self.reveal_active {
            if let Some(at) = tabs.iter().position(|t| *t == self.strip_active()) {
                first = first.clamp((at + 1).saturating_sub(len), at);
            }
        }
        StripWindow { first, len, total }
    }

    /// Pages the strip by one window; false when already at that end or nothing overflows.
    pub fn page_strip(&mut self, forward: bool, capacity: usize) -> bool {
        let window = self.strip_window(capacity);
        let first = if forward { (window.first + window.len).min(window.total - window.len) } else { window.first.saturating_sub(window.len) };
        let moved = first != window.first;
        self.strip_first = first;
        self.reveal_active = false;
        moved
    }

    /// What the point (layout units) hits on a strip `width` wide; an arrow that cannot page does not hit.
    pub fn strip_hit(&self, geo: &StripGeometry, width: f32, point: [f32; 2]) -> Option<StripHit> {
        let tabs = self.strip_tabs();
        let window = self.strip_window(geo.capacity(width, tabs.len()));
        if window.overflow() {
            if window.can_prev() && contains(geo.prev_rect(), point) {
                return Some(StripHit::Prev);
            }
            if window.can_next() && contains(geo.next_rect(window.len), point) {
                return Some(StripHit::Next);
            }
        }
        (0..window.len)
            .find(|&slot| contains(geo.tab_rect(slot, window.overflow()), point))
            .map(|slot| StripHit::Tab(tabs[window.first + slot]))
    }

    /// A click at `point` on the strip: arrows page, tabs are chosen (a disabled or already chosen tab does nothing).
    pub fn strip_click(&mut self, geo: &StripGeometry, width: f32, point: [f32; 2]) -> Option<StripResponse> {
        let capacity = geo.capacity(width, self.strip_tabs().len());
        match self.strip_hit(geo, width, point)? {
            StripHit::Prev => self.page_strip(false, capacity).then_some(StripResponse::Paged),
            StripHit::Next => self.page_strip(true, capacity).then_some(StripResponse::Paged),
            StripHit::Tab(tab) if tab == self.strip_active() => None,
            StripHit::Tab(StripTab::Fixed(t)) => self.select(t).then_some(StripResponse::Event(TabsEvent::SelectTab(t))),
            StripHit::Tab(StripTab::Named(i)) => self.select_named(i).then_some(StripResponse::Event(TabsEvent::NamedTab(i))),
        }
    }

    /// The hover hint of the named tab under `point`, if any.
    pub fn strip_hover_hint(&self, geo: &StripGeometry, width: f32, point: [f32; 2]) -> Option<String> {
        match self.strip_hit(geo, width, point)? {
            StripHit::Tab(StripTab::Named(i)) => self.named_hint(i),
            _ => None,
        }
    }

    pub fn set_page(&mut self, page: u8) {
        if page < self.caps.shared_pages {
            self.page = page;
        }
    }

    /// Resolves an extra authored `BankTabs` slot beyond the fixed tabs to its server-provided [`NamedTab`] index.
    pub fn slot_named(&self, tabs: &crate::stash_panel::TabBarLayout, index: usize, label_text: &str) -> Option<usize> {
        if index == PERSONAL || index == SHARED || self.is_advanced(index) || self.named.is_empty() {
            return None;
        }
        let wanted = label_text.trim();
        if !wanted.is_empty()
            && let Some(pos) = self.named.iter().position(|t| t.name.trim().eq_ignore_ascii_case(wanted))
        {
            return Some(pos);
        }
        let ordinal = (0..index.min(tabs.labels.len()))
            .filter(|&i| i != PERSONAL && i != SHARED && !self.is_advanced(i))
            .count();
        (ordinal < self.named.len()).then_some(ordinal)
    }

    /// Slot state including custom server-backed named tabs authored in `BankTabs`.
    pub fn slot_state(&self, tabs: &crate::stash_panel::TabBarLayout, index: usize, label_text: &str) -> crate::stash_panel::TabState {
        use crate::stash_panel::TabState;
        if let Some(named) = self.slot_named(tabs, index, label_text) {
            if self.named_selected == Some(named) { TabState::Active } else { TabState::Inactive }
        } else {
            self.state(tabs, index)
        }
    }

    /// Click handling for a `BankTabs` slot including custom server-backed named tabs.
    pub fn click_slot(
        &mut self,
        ui: &mut Ui<'_>,
        tabs: &crate::stash_panel::TabBarLayout,
        index: usize,
        label_text: &str,
        area: Rect,
    ) -> Option<TabsEvent> {
        if let Some(named) = self.slot_named(tabs, index, label_text) {
            let hit = ui.interact(id(&["stash", "tab", &index.to_string()]), area, true);
            let changes = self.named_selected != Some(named);
            (hit.clicked && changes && self.select_named(named)).then_some(TabsEvent::NamedTab(named))
        } else {
            self.click(ui, index, area)
        }
    }

    /// The tab's state: the chosen tab active; a tab without its capability disabled where the layout allows it.
    pub fn state(&self, tabs: &crate::stash_panel::TabBarLayout, index: usize) -> crate::stash_panel::TabState {
        use crate::stash_panel::TabState;
        if index == self.tab && self.named_selected.is_none() {
            TabState::Active
        } else if !self.tab_enabled(index) && tabs.disabled_frames.get(index).is_some_and(|&f| f >= 0) {
            TabState::Disabled
        } else {
            TabState::Inactive
        }
    }

    /// A tab click (`area` in output pixels).
    pub fn click(&mut self, ui: &mut Ui<'_>, index: usize, area: Rect) -> Option<TabsEvent> {
        let enabled = self.tab_enabled(index);
        let hit = ui.interact(id(&["stash", "tab", &index.to_string()]), area, enabled);
        let changes = index != self.tab || self.named_selected.is_some();
        (hit.clicked && enabled && changes && self.select(index)).then_some(TabsEvent::SelectTab(index))
    }

    /// The background of the chosen tab, at the panel background's place.
    pub fn background(&self, base: Option<&PanelBackground>) -> Option<PanelBackground> {
        let base = base?;
        if self.tab == PERSONAL {
            return Some(base.clone());
        }
        let file = self.installed_layout().and_then(|l| {
            l.backgrounds
                .get(self.tab)
                .or_else(|| self.is_advanced(self.tab).then(|| l.backgrounds.last()).flatten())
        });
        Some(match (base, file) {
            (PanelBackground::Image(img), Some(f)) => PanelBackground::Image(ImageLayout { sheet: f.clone(), ..img.clone() }),
            (PanelBackground::Grid(grid), Some(f)) => PanelBackground::Grid(GridImageLayout { sheet: f.clone(), ..grid.clone() }),
            (_, None) => base.clone(),
        })
    }

    /// Clear cached tab layout so live Large Font Mode reloads Shared Stash text styles.
    pub fn reload_layout(&mut self) {
        self.layout = None;
        self.loaded_classic = None;
    }

    /// Read the extra widgets once (Expansion only; called by the stash panel with its merged tree).
    pub fn load(&mut self, tree: impl FnOnce() -> Value, profile: &Profile) {
        if self.layout.is_none() {
            let l = StashTabsLayout::from_tree(&tree(), profile);
            if let Err(e) = &l {
                eprintln!("stash tabs: {e}; the extra tabs stay disabled");
            }
            self.layout = Some(l);
            self.loaded_classic = None;
            if !self.tab_enabled(self.tab) {
                self.tab = PERSONAL;
            }
        }
    }

    /// Read the extra widgets once from `assets` and normalize slot codes against `misc.txt` when present.
    pub fn load_from_assets(&mut self, assets: &Assets, file: &str) {
        self.load_from_assets_for(assets, file, UiMode::Hd);
    }

    pub fn load_from_assets_for(&mut self, assets: &Assets, file: &str, mode: UiMode) {
        let want_classic = mode.is_classic();
        let mode_changed = self.loaded_classic.is_some_and(|was| was != want_classic);
        if self.layout.is_none() || mode_changed {
            let tree = crate::inventory_layout::merged(assets, file, 0);
            let mut l = StashTabsLayout::from_tree(&tree, assets.profile_for(mode));
            if let Ok(layout) = &mut l {
                let codes = load_misc_codes(assets);
                if !codes.is_empty() {
                    layout.normalize_codes(|c| codes.contains(&c.to_ascii_lowercase()));
                }
            } else if let Err(e) = &l {
                eprintln!("stash tabs: {e}; the extra tabs stay disabled");
            }
            self.layout = Some(l);
            self.loaded_classic = Some(want_classic);
            if !self.tab_enabled(self.tab) {
                self.tab = PERSONAL;
            }
        }
    }

    /// Normalizes slot codes in the loaded layout (replacing `_` with `@` when the table holds the `@` code).
    pub fn normalize_codes(&mut self, code_exists: impl FnMut(&str) -> bool) {
        if let Some(Ok(layout)) = &mut self.layout {
            layout.normalize_codes(code_exists);
        }
    }

    /// Active embedded cube grid on the current advanced tab/sub-page when the player owns a Horadric Cube.
    pub(crate) fn active_cube_grid(&self) -> Option<GridLayout> {
        if !self.caps.cube || self.tab == PERSONAL || self.tab == SHARED || self.named_selected.is_some() {
            return None;
        }
        let layout = self.installed_layout()?;
        let tab = layout.advanced_tab(self.tab)?;
        let sub_page = self.sub_page(self.tab).min(tab.pages.len().saturating_sub(1));
        tab.pages.get(sub_page).filter(|p| p.show_cube)?;
        layout.cube_grid.clone()
    }

    /// Draws the chosen extra tab (nothing on Personal). Returns true when the Personal grid must not be drawn.
    pub fn draw(&mut self, ui: &mut Ui<'_>, transform: PanelTransform) -> (bool, Option<TabsEvent>) {
        (self.tab != PERSONAL || self.named_selected.is_some(), self.draw_slots(ui, transform, None, None).event)
    }

    pub(crate) fn draw_slots(
        &mut self,
        ui: &mut Ui<'_>,
        transform: PanelTransform,
        modifiers: Option<(bool, bool)>,
        mut cube_ctx: Option<EmbeddedCubeDrawCtx<'_, '_>>,
    ) -> DrawSlotsResult {
        self.hovered_slot = None;
        if let Some(ctx) = cube_ctx.as_mut() {
            ctx.state.hovered = None;
        }
        let mut out = DrawSlotsResult::default();
        if self.tab == PERSONAL || self.named_selected.is_some() {
            return out;
        }
        let Some(Ok(l)) = self.layout.as_ref() else { return out };
        let l = l.clone();
        if self.tab == SHARED {
            let n = self.caps.shared_pages;
            let at = |r: LRect| transform.rect(LRect { x: l.nav_at[0] + r.x, y: l.nav_at[1] + r.y, ..r });
            for (arrow, dir) in [(&l.left, -1i16), (&l.right, 1)] {
                let Some(a) = arrow else { continue };
                let next = i16::from(self.page) + dir;
                let enabled = next >= 0 && next < i16::from(n);
                let r = at(a.rect);
                let label_style = Style::new(crate::assets::Face::Exocet, 1., [0.; 4]);
                if ui.button(&format!("stash/shared/{dir}"), &a.sheet, a.frames, [r.x, r.y], "", &label_style, enabled, false, None).clicked && enabled {
                    self.page = next as u8;
                    out.event = Some(TabsEvent::SharedPage(self.page));
                }
            }
            if let Some((r, key, style)) = &l.page_text {
                let shown = format_pages(&ui.assets.text(key), u32::from(self.page) + 1, u32::from(n));
                let draw_style = mode_text_style(ui, *style);
                ui.text(&shown, &draw_style, at(*r));
            }
            return out;
        }
        let Some(tab_layout) = l.advanced_tab(self.tab) else { return out };
        let sub_page = self.sub_page(self.tab).min(tab_layout.pages.len().saturating_sub(1));
        let Some(page) = tab_layout.pages.get(sub_page) else { return out };
        if let Some(ov) = &page.overlay {
            ov.draw(ui, transform, [1.; 4]);
        }
        let counts = self.caps.advanced.clone().unwrap_or_default();
        let (count_style, count_inset) = if ui.mode.is_classic() {
            let mut st = Style::new(crate::assets::Face::Exocet, CLASSIC_COUNT_POINTS, crate::style::WHITE)
                .align(HAlign::Right, VAlign::Bottom);
            st.shadow = Some(([0., 0., 0., 220. / 255.], [0.75, 0.75]));
            (st, CLASSIC_COUNT_INSET)
        } else {
            (
                Style::new(crate::assets::Face::Exocet, COUNT_POINTS, crate::style::WHITE).align(HAlign::Right, VAlign::Bottom),
                COUNT_INSET,
            )
        };
        for slot in &page.slots {
            let area = transform.rect(slot.rect);
            let widget = id(&["stash", "advanced", &self.tab.to_string(), &sub_page.to_string(), &slot.code]);
            let hit = ui.interact(widget, area, true);
            if hit.hovered {
                self.hovered_slot = Some((slot.code.clone(), area));
            }
            if hit.clicked {
                out.slot_clicked = true;
                if let Some((ctrl, shift)) = modifiers {
                    out.click = Some(AdvancedClick { tab: self.tab, code: slot.code.clone(), ctrl, shift });
                }
            }
            let entry = counts.iter().find(|c| c.code.trim().eq_ignore_ascii_case(slot.code.trim()));
            let count = entry.map_or(0, |e| e.count);
            if let Some(sheet) = entry.and_then(|e| e.icon.as_deref()).and_then(|name| resolve_item_icon(ui, name)) {
                let (fw, fh) = sheet.frame_size(0);
                let mut size = [ui.px(fw as f32), ui.px(fh as f32)];
                if size[0] > 0. && size[1] > 0. {
                    let fit = (area.w / size[0]).min(area.h / size[1]).min(1.0);
                    size = [size[0] * fit, size[1] * fit];
                }
                let at = [area.x + (area.w - size[0]) * 0.5, area.y + (area.h - size[1]) * 0.5];
                let tint = if count == 0 { [0.35, 0.35, 0.35, 0.6] } else { [1.; 4] };
                ui.image_in(&sheet, 0, Rect::new(at[0], at[1], size[0], size[1]), tint);
            }
            if let Some(label) = format_stack_count(count) {
                let inset = [ui.px(count_inset[0]), ui.px(count_inset[1])];
                ui.text(&label, &count_style, Rect::new(area.x, area.y, area.w - inset[0], area.h - inset[1]));
            }
        }
        if page.show_cube {
            if self.caps.cube {
                if let Some(cells) = &l.cube_cells {
                    let p = transform.point(cells.at);
                    if let Some(sheet) = ui.sheet(&cells.sheet) {
                        let (fw, fh) = sheet.frame_size(cells.frame);
                        let r = Rect::new(p[0], p[1], ui.px(fw as f32), ui.px(fh as f32));
                        out.over_cube |= r.contains(ui.input.cursor);
                    }
                    ui.image(&cells.sheet, cells.frame, p, [1.; 4]);
                }
                if let (Some(grid), Some(ctx)) = (&l.cube_grid, cube_ctx.as_mut()) {
                    let cube = ctx.frame.cube;
                    let count = [grid.cells[0].min(cube.size[0]), grid.cells[1].min(cube.size[1])];
                    let screen_grid = ScreenGrid::new(grid, transform, count);
                    out.over_cube |= screen_grid.bounds().contains(ui.input.cursor);
                    if ctx.state.selected.is_some() && ctx.state.selection(cube).is_none() {
                        ctx.state.selected = None;
                    }
                    let selected = ctx.state.selection(cube).map(|item| item.id);
                    if ui.blocked || ui.input.pressed {
                        ctx.state.grid_pressed = false;
                    }
                    let mut clicked = None;
                    let cell_id = id(&["stash", "cube", "grid"]);
                    for row in 0..count[1] {
                        for column in 0..count[0] {
                            let cell = screen_grid.area(column, row, [1, 1]);
                            let hit = ui.interact(cell_id ^ u64::from(u16::from_le_bytes([column, row])), cell, true);
                            if ui.input.pressed && hit.hovered {
                                ctx.state.grid_pressed = true;
                            }
                            if hit.clicked && ctx.state.grid_pressed {
                                clicked = Some((column, row));
                            }
                        }
                    }
                    if ui.input.released {
                        ctx.state.grid_pressed = false;
                    }
                    let carrying_any = selected.is_some() || ctx.server_cursor.is_some() || ctx.frame.carried.is_some();
                    for item in cube.items {
                        let Location::Bag { column, row } = item.location else { continue };
                        if Some(item.id) == selected || !screen_grid.fits(column, row, item.size) || !fits(cube, item.id, item.size, column, row) {
                            continue;
                        }
                        let area = screen_grid.area(column, row, item.size);
                        let pointed = area.contains(ui.input.cursor);
                        if let Some(fills) = ctx.fills {
                            let fill = if pointed && !carrying_any && !ui.blocked {
                                fills.hover
                            } else if ctx.frame.red_items.contains(&item.id) {
                                fills.unusable
                            } else {
                                fills.stored
                            };
                            ui.fill(area, fill);
                        }
                        let visual = ctx.frame.item_visuals.get(&item.id).copied().unwrap_or_default();
                        draw_item_fitted(ui, item, area, visual, grid.scale);
                        if pointed && !carrying_any && !ui.blocked {
                            ctx.state.hovered = Some((item.id, area));
                        }
                    }
                    let local = ctx.frame.carried.as_ref().or(ctx.state.selection(cube));
                    let carried_size = match ctx.server_cursor {
                        Some(cursor) => cursor.size,
                        None => local.map(|item| item.size),
                    };
                    let carried_id = ctx.server_cursor.map(|c| c.id).or(local.map(|item| item.id));
                    if carried_id.is_some()
                        && !ui.blocked
                        && let Some(under) = screen_grid.hit(ui.input.cursor)
                    {
                        let (cell, size) = match carried_size {
                            Some(size) => (screen_grid.centered(ui.input.cursor, under, size), size),
                            None => (under, [1, 1]),
                        };
                        let inside = size[0] <= count[0] && size[1] <= count[1];
                        let verdict = if !inside {
                            Some(Verdict::Rejected)
                        } else {
                            embedded_cube_placement(cube, ctx.server_cursor, ctx.frame.carried.as_ref(), ctx.state.selection(cube), cell)
                        };
                        if let (Some(verdict), Some(style)) = (verdict, ctx.feedback_style) {
                            let draw_size = [size[0].min(count[0]), size[1].min(count[1])];
                            let area = screen_grid.area(cell.0, cell.1, draw_size);
                            ui.fill(area, style.color(verdict));
                        }
                    }
                    if let Some(cell) = clicked {
                        out.cube_clicked = true;
                        let target = match carried_size {
                            Some(size) => screen_grid.centered(ui.input.cursor, cell, size),
                            None => cell,
                        };
                        if let Some(cursor) = ctx.server_cursor {
                            ctx.state.cursor_place = Some(CubeCursorPlace { item_id: cursor.id, column: target.0, row: target.1 });
                        } else if let Some(item) = ctx.frame.carried {
                            if ctx.state.selection(cube).is_none() && fits(cube, item.id, item.size, target.0, target.1) {
                                ctx.state.event = Some(CubeEvent::Move(CubeMove {
                                    item_id: item.id,
                                    from: CubePlace::Inventory(item.location),
                                    to: CubePlace::Cube { column: target.0, row: target.1 },
                                }));
                            }
                        } else if let Some(item) = ctx.state.selection(cube).copied() {
                            if let Location::Bag { column, row } = item.location {
                                if (column, row) == target {
                                    ctx.state.selected = None;
                                } else if fits(cube, item.id, item.size, target.0, target.1) {
                                    ctx.state.event = Some(CubeEvent::Move(CubeMove {
                                        item_id: item.id,
                                        from: CubePlace::Cube { column, row },
                                        to: CubePlace::Cube { column: target.0, row: target.1 },
                                    }));
                                }
                            }
                        } else if let Some(item) = cube_item_at(cube, cell)
                            && let Location::Bag { column, row } = item.location
                        {
                            ctx.state.selected = Some((item.id, (column, row)));
                        }
                    }
                }
            } else {
                if let Some(ctx) = cube_ctx.as_mut() {
                    ctx.state.selected = None;
                    ctx.state.hovered = None;
                }
                if let Some(c) = &l.cube_cover {
                    let p = transform.point(c.at);
                    if let Some(sheet) = ui.sheet(&c.sheet) {
                        let (fw, fh) = sheet.frame_size(c.frame);
                        let r = Rect::new(p[0], p[1], ui.px(fw as f32), ui.px(fh as f32));
                        out.over_cube |= r.contains(ui.input.cursor);
                    }
                    ui.image(&c.sheet, c.frame, p, [1.; 4]);
                }
            }
            if let Some(b) = &l.convert {
                let p = transform.point(b.at);
                if let Some(sheet) = ui.sheet(&b.sheet) {
                    let (fw, fh) = sheet.frame_size(b.frames().normal);
                    let r = Rect::new(p[0], p[1], ui.px(fw as f32), ui.px(fh as f32));
                    out.over_cube |= r.contains(ui.input.cursor);
                }
                let (transmute_ready, carrying_any) = match cube_ctx.as_ref() {
                    Some(ctx) => (
                        ctx.frame.transmute_ready,
                        ctx.server_cursor.is_some() || ctx.frame.carried.is_some() || ctx.state.selection(ctx.frame.cube).is_some(),
                    ),
                    None => (false, false),
                };
                let enabled = self.caps.cube
                    && cube_ctx.is_some()
                    && (!horadric_cube_panel::cube_belt_polish_on() || transmute_ready)
                    && !carrying_any;
                if button_enabled(ui, "stash.cube.convert", b, p, enabled) {
                    out.cube_clicked = true;
                    if let Some(ctx) = cube_ctx.as_mut()
                        && transmute_ready
                    {
                        ctx.state.event = Some(CubeEvent::Transmute);
                    }
                }
            }
        } else if let Some(ctx) = cube_ctx.as_mut() {
            ctx.state.selected = None;
            ctx.state.hovered = None;
        }
        if tab_layout.pages.len() > 1
            && let Some(sel) = tab_layout.selectors.get(sub_page)
        {
            let sel_area = transform.rect(sel.rect);
            out.over_selector = sel_area.contains(ui.input.cursor);
            ui.image(&sel.sheet, 0, [sel_area.x, sel_area.y], [1.; 4]);
            if let Some((r, text, style)) = &sel.label {
                let label_area = transform.rect(LRect { x: sel.rect.x + r.x, y: sel.rect.y + r.y, ..*r });
                let shown = ui.assets.text(text);
                let draw_style = mode_text_style(ui, *style);
                ui.text(&shown, &draw_style, label_area);
            }
            let page_count = tab_layout.pages.len();
            let label_style = Style::new(crate::assets::Face::Exocet, 1., [0.; 4]);
            for (idx, btn) in sel.buttons.iter().enumerate() {
                let btn_area = transform.rect(LRect { x: sel.rect.x + btn.rect.x, y: sel.rect.y + btn.rect.y, ..btn.rect });
                out.over_selector |= btn_area.contains(ui.input.cursor);
                let wid = format!("stash/subpage/{}/{idx}", self.tab);
                let resp = if ui.sheet(&btn.sheet).is_some() {
                    ui.button(&wid, &btn.sheet, btn.frames, [btn_area.x, btn_area.y], "", &label_style, true, false, None)
                } else {
                    ui.interact(id(&[&wid]), btn_area, true)
                };
                if resp.clicked {
                    let next = if idx == 0 { (sub_page + page_count - 1) % page_count } else { (sub_page + 1) % page_count };
                    self.set_sub_page(self.tab, next);
                    out.selector_clicked = true;
                }
            }
        }
        out
    }
}

/// Reasons an item cannot be placed into a Shared Stash tab
/// (D2R rules: Horadric Cube stays Personal-only; at most one of each unique charm per Shared tab).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharedStashItemRefusal {
    HoradricCube,
    DuplicateUniqueCharm,
}

/// Checks whether an item (`base_code`, `is_unique`) may be placed into a
/// Shared Stash tab already containing `existing_unique_charm_codes`.
pub fn shared_stash_item_allowed(
    base_code: Option<&str>,
    is_unique: bool,
    existing_unique_charm_codes: &[&str],
) -> Result<(), SharedStashItemRefusal> {
    let Some(code) = base_code.map(str::trim) else { return Ok(()) };
    if code.eq_ignore_ascii_case("box") {
        return Err(SharedStashItemRefusal::HoradricCube);
    }
    if is_unique
        && matches!(code.to_ascii_lowercase().as_str(), "cm1" | "cm2" | "cm3")
        && existing_unique_charm_codes.iter().any(|c| c.trim().eq_ignore_ascii_case(code))
    {
        return Err(SharedStashItemRefusal::DuplicateUniqueCharm);
    }
    Ok(())
}

/// `%u` placeholders filled in order (the installed `SharedStashPage` "Page %u / %u").
pub fn format_pages(template: &str, page: u32, pages: u32) -> String {
    let mut out = String::new();
    let mut values = [page, pages].into_iter();
    let mut rest = template;
    while let Some(i) = rest.find("%u") {
        out.push_str(&rest[..i]);
        out.push_str(&values.next().map(|v| v.to_string()).unwrap_or_default());
        rest = &rest[i + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests;
