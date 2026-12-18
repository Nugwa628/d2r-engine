//! The player inventory panel's installed HD layouts, read into typed widget data for [`crate::inventory`].
//!
//! SOURCE (installed `data/global/ui/layouts/`):
//! - `playerinventoryoriginallayouthd.json` (Classic): `PlayerInventoryPanel` "PlayerInventoryOriginalLayout", rect
//!   `$RightPanelRect`, anchor `$RightPanelAnchor`. Children: `click_catcher` (`$PanelClickCatcherRect`),
//!   `background` (`PANEL\Inventory\Classic_Background`), `RightHinge` (`$RightHingeRect`, `$RightHingeSprite`),
//!   `title` (`$InGamePanelTitleRect`, `$StyleTitleBlock`, `@strpanel4`), `gold_amount` (`$StyleGoldAmount`),
//!   `gold_button` (`PANEL\GoldButton`, hoveredFrame 3, `@strGoldDrop`, `PlayerInventoryPanelMessage:DropGold`),
//!   `close` (`PANEL\closebtn_4x`, hoveredFrame 3, `@strClose`, sound `cursor_close_window_hd`,
//!   `PlayerInventoryPanelMessage:Close`), `grid` (`InventoryGridWidget`, cellCount 10 x 4, `$ItemCellSize`,
//!   `PANEL\gemsocket`) and ten `InventorySlotWidget`s with `location` and `backgroundFilename`.
//! - `playerinventoryexpansionlayouthd.json` (Expansion): `"basedOn": "PlayerInventoryOriginalLayoutHD.json"`,
//!   background `PANEL\Inventory\Background`, fields `activeWeaponSwapFontColor` / `inactiveWeaponSwapFontColor`, and
//!   the weapon swap widgets: `background_{right,left}_arm_selected` (`PANEL\Inventory\Tab`, no frame field = 0),
//!   `background_{right,left}_arm` (frame 1), `text_i_*` / `text_ii_*` (`$StyleWeaponSwapTabs`) and the focus rects
//!   `weaponswap_{right,left}_arm`.
//! - `_profilehd.json` resolves every `$` value (the layouts are read through [`Assets::layout`] and the profile).
//! - HYPOTHESIS (`basedOn` merge): the derived file is merged over its base widget by widget, matched by `name`; a
//!   derived widget's `fields` override the base's per key, children keep the derived order and base children the
//!   derived file does not list follow in base order. The Expansion file lists every Classic child, so the order
//!   question does not arise for these two files.
//! - Unnamed children (no `name`) cannot be matched by name. STATIC: the installed
//!   `questlogpanelexpansionhd.json` restates `Tab3`'s unnamed `ImageWidget` (`QLPanelCover` at 82, 528) exactly as
//!   its base `questlogpaneloriginalhd.json` lists it, so appending the base's unnamed children drew it twice. Rule
//!   (HYPOTHESIS, no public source on `basedOn` found): a derived unnamed child takes the place of one identical
//!   unnamed base child (exact JSON equality, each base child at most once); every other unnamed child of either file
//!   is kept, so distinct unnamed children are never merged or dropped. UNRESOLVED: whether the original merges a
//!   derived unnamed child that differs from the base's (kept as two widgets here).
//! - STATIC (installed `tab.sprite`, 215 x 60, 2 frames): frame 0 is bright over its left half (`I`, mean
//!   premultiplied RGB 151 left / 61 right), frame 1 over its right half (`II`, 60 / 151). So the `*_selected` images
//!   (frame 0) show set I active and the plain ones (frame 1) set II active.
//! - The controller layouts (`controller/playerinventory*layouthd.json`) are not read (mouse panel only).
use crate::assets::{Assets, UiMode};
use crate::jsonc::{self, LRect};
use crate::style::style_of;
use crate::text::{Style, VAlign};
use serde_json::{Map, Value};

/// Classic (original game) or Expansion (Lord of Destruction) inventory panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Variant {
    Classic,
    Expansion,
}

impl Variant {
    /// The panel of a character: Expansion characters get the expansion layout.
    pub fn of_character(expansion: bool) -> Self {
        if expansion { Self::Expansion } else { Self::Classic }
    }
    pub fn layout_file(self) -> &'static str {
        self.layout_file_for(UiMode::Hd)
    }
    pub fn layout_file_for(self, mode: UiMode) -> &'static str {
        match (self, mode) {
            (Self::Classic, UiMode::Hd) => "playerinventoryoriginallayouthd.json",
            (Self::Expansion, UiMode::Hd) => "playerinventoryexpansionlayouthd.json",
            (Self::Classic, UiMode::Classic { .. }) => "playerinventoryoriginallayout.json",
            (Self::Expansion, UiMode::Classic { .. }) => "playerinventoryexpansionlayout.json",
        }
    }
}

/// `bodylocs.txt` row index of an equipment location (SOURCE row order: None, Head, Neck, Torso, Right Arm, Left Arm,
/// Right Ring, Left Ring, Belt, Feet, Gloves). This is the id carried by [`crate::inventory::Location::Equipment`].
pub mod body_loc {
    pub const HEAD: u8 = 1;
    pub const NECK: u8 = 2;
    pub const TORSO: u8 = 3;
    pub const RIGHT_ARM: u8 = 4;
    pub const LEFT_ARM: u8 = 5;
    pub const RIGHT_RING: u8 = 6;
    pub const LEFT_RING: u8 = 7;
    pub const BELT: u8 = 8;
    pub const FEET: u8 = 9;
    pub const GLOVES: u8 = 10;
}

/// `InventorySlotWidget` `location` value -> `bodylocs.txt` row (STATIC: the layout's names against the table's
/// rows; `right_hand` / `left_hand` are the ring slots `rrin` / `lrin`).
pub fn body_loc_of(location: &str) -> Option<u8> {
    use body_loc::*;
    Some(match location {
        "head" => HEAD,
        "neck" => NECK,
        "torso" => TORSO,
        "right_arm" => RIGHT_ARM,
        "left_arm" => LEFT_ARM,
        "right_hand" => RIGHT_RING,
        "left_hand" => LEFT_RING,
        "belt" => BELT,
        "feet" => FEET,
        "gloves" => GLOVES,
        _ => return None,
    })
}

/// A `ButtonWidget` (position from `rect`, size from the sprite).
#[derive(Clone, Debug, PartialEq)]
pub struct ButtonLayout {
    pub at: [f32; 2],
    pub sheet: String,
    pub hovered_frame: u32,
    /// `tooltipString` (`@Key`, resolved at draw time)
    pub tooltip: String,
    pub sound: Option<String>,
    /// `onClickMessage`
    pub message: String,
    /// the widget's resolved fields (tooltip style override)
    pub fields: Value,
}

impl ButtonLayout {
    /// Four button frames from `fields` (`normalFrame` / `pressedFrame` / `disabledFrame` / `hoveredFrame`).
    pub fn frames(&self) -> crate::ui::Frames {
        let num = |k: &str| jsonc::num(self.fields.get(k)).map(|v| v as u32);
        let explicit_normal = num("normalFrame");
        let normal = explicit_normal.unwrap_or(0);
        let hovered = num("hoveredFrame").unwrap_or_else(|| {
            if explicit_normal.is_some() && normal > 0 { normal } else { self.hovered_frame }
        });
        let pressed = num("pressedFrame").unwrap_or(if hovered == 1 { 2 } else { normal + 1 });
        let disabled = num("disabledFrame").unwrap_or_else(|| {
            if explicit_normal.is_some() && normal > 0 {
                normal
            } else if hovered == 1 && pressed == 2 {
                3
            } else {
                2
            }
        });
        crate::ui::Frames { normal, pressed, disabled, hovered }
    }
}

/// A `TextBoxWidget`.
#[derive(Clone, Debug)]
pub struct TextLayout {
    pub rect: LRect,
    pub style: Style,
    /// `text` as written (`@Key` or literal); empty when the panel fills it (gold amount)
    pub text: String,
}

/// An `ImageWidget`.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageLayout {
    pub at: [f32; 2],
    pub sheet: String,
    pub frame: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GridImageLayout {
    pub at: [f32; 2],
    pub sheet: String,
    pub start_frame: u32,
    pub frames: u32,
    pub rows: u32,
}

impl GridImageLayout {
    pub fn from_fields(fields: &Value) -> Option<Self> {
        Some(Self {
            at: jsonc::xy_of(fields.get("rect")),
            sheet: fields.get("filename")?.as_str()?.to_string(),
            start_frame: jsonc::num(fields.get("frame")).unwrap_or(0.).max(0.) as u32,
            frames: jsonc::num(fields.get("frames")).unwrap_or(1.).max(1.) as u32,
            rows: jsonc::num(fields.get("rows")).unwrap_or(1.).max(1.) as u32,
        })
    }

    pub fn from_widget(node: &Value, profile: &jsonc::Profile) -> Option<Self> {
        let fields = profile.resolve(node.get("fields").unwrap_or(&Value::Null));
        Self::from_fields(&fields)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PanelBackground {
    Image(ImageLayout),
    Grid(GridImageLayout),
}

impl PanelBackground {
    pub fn from_widget(node: &Value, profile: &jsonc::Profile) -> Option<Self> {
        let fields = profile.resolve(node.get("fields").unwrap_or(&Value::Null));
        if node.get("type").and_then(Value::as_str) == Some("GridImageWidget") {
            return Some(Self::Grid(GridImageLayout::from_fields(&fields)?));
        }
        Some(Self::Image(ImageLayout {
            at: jsonc::xy_of(fields.get("rect")),
            sheet: fields.get("filename")?.as_str()?.to_string(),
            frame: jsonc::num(fields.get("frame")).unwrap_or(0.).max(0.) as u32,
        }))
    }

    pub fn find(tree: &Value, profile: &jsonc::Profile, name: &str) -> Option<Self> {
        Self::from_widget(jsonc::find(tree, name)?, profile)
    }

    pub fn sheet(&self) -> &str {
        match self {
            Self::Image(img) => &img.sheet,
            Self::Grid(grid) => &grid.sheet,
        }
    }

    pub fn at(&self) -> [f32; 2] {
        match self {
            Self::Image(img) => img.at,
            Self::Grid(grid) => grid.at,
        }
    }

    pub fn draw(&self, ui: &mut crate::ui::Ui<'_>, transform: PanelTransform, tint: [f32; 4]) -> crate::draw::Rect {
        match self {
            Self::Image(img) => ui.image(&img.sheet, img.frame, transform.point(img.at), tint),
            Self::Grid(grid) => ui.grid_image(grid, transform, tint),
        }
    }
}

/// Columns and rows of an item grid, as the server's `inventory.txt` (`gridX`, `gridY`) publishes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GridDims {
    pub cols: u8,
    pub rows: u8,
}

impl GridDims {
    /// Vanilla player backpack.
    pub const BACKPACK: Self = Self::new(10, 4);
    /// Vanilla Horadric Cube page.
    pub const CUBE: Self = Self::new(3, 4);

    pub const fn new(cols: u8, rows: u8) -> Self {
        Self { cols, rows }
    }

    /// Columns and rows in the `[columns, rows]` form the panels' APIs take.
    pub const fn cells(self) -> [u8; 2] {
        [self.cols, self.rows]
    }

    pub const fn is_empty(self) -> bool {
        self.cols == 0 || self.rows == 0
    }
}

impl From<[u8; 2]> for GridDims {
    fn from([cols, rows]: [u8; 2]) -> Self {
        Self { cols, rows }
    }
}

impl From<GridDims> for [u8; 2] {
    fn from(dims: GridDims) -> Self {
        dims.cells()
    }
}

/// The `InventoryGridWidget`.
#[derive(Clone, Debug, PartialEq)]
pub struct GridLayout {
    pub origin: [f32; 2],
    pub cells: [u8; 2],
    /// the cell pitch in panel units: `cellSize` already multiplied by the widget's `rect.scale`
    pub cell: [f32; 2],
    /// the widget's `rect.scale` (1 when absent); item sprites inside the grid are drawn at this scale
    pub scale: f32,
    pub gem_socket: Option<String>,
}

impl GridLayout {
    /// Reads an `InventoryGridWidget`'s fields; `rect.scale` multiplies the cell pitch once and is kept for the sprites.
    pub(crate) fn from_widget(origin: [f32; 2], fields: &Value) -> Self {
        let count = jsonc::xy_of(fields.get("cellCount"));
        let scale = jsonc::rect_scale(fields.get("rect"));
        let cell = jsonc::xy_of(fields.get("cellSize"));
        Self {
            origin,
            cells: [count[0] as u8, count[1] as u8],
            cell: [cell[0] * scale, cell[1] * scale],
            scale,
            gem_socket: fields.get("gemSocketFilename").and_then(Value::as_str).map(str::to_string),
        }
    }

    pub fn dims(&self) -> GridDims {
        self.cells.into()
    }

    /// Layout width and height (panel space) that `dims` adds beyond the installed art grid; never negative.
    pub fn growth(&self, dims: GridDims) -> [f32; 2] {
        let extra = |want: u8, have: u8, cell: f32| (f32::from(want) - f32::from(have)).max(0.) * cell;
        [extra(dims.cols, self.cells[0], self.cell[0]), extra(dims.rows, self.cells[1], self.cell[1])]
    }

    /// The same grid with `dims` cells at the installed cell size, growing right and down from `origin`.
    #[must_use]
    pub fn with_dims(mut self, dims: GridDims) -> Self {
        self.cells = dims.cells();
        self
    }

    /// Layout rect (panel space) of the footprint of `size` cells at `column`, `row`.
    pub fn footprint(&self, column: u8, row: u8, size: [u8; 2]) -> LRect {
        LRect {
            x: self.origin[0] + f32::from(column) * self.cell[0],
            y: self.origin[1] + f32::from(row) * self.cell[1],
            w: f32::from(size[0]) * self.cell[0],
            h: f32::from(size[1]) * self.cell[1],
        }
    }
}

/// Output-space transform for an installed item panel. The anchor offset is in
/// output scale. The panel profile scale applies only to its local coordinates.
#[derive(Clone, Copy, Debug)]
pub struct PanelTransform {
    pub origin: [f32; 2],
    scale: f32,
}

impl PanelTransform {
    pub fn new([width, height]: [f32; 2], anchor: [f32; 2], root: LRect, panel_scale: f32) -> Self {
        let scale = height / crate::ui::LAYOUT_HEIGHT;
        Self {
            origin: [anchor[0] * width + root.x * scale, anchor[1] * height + root.y * scale],
            scale: scale * panel_scale,
        }
    }

    pub fn new_in_mode(mode: UiMode, extent: [f32; 2], anchor: [f32; 2], root: LRect, panel_scale: f32) -> Self {
        match mode {
            UiMode::Hd => Self::new(extent, anchor, root, panel_scale),
            UiMode::Classic { viewport, .. } => {
                let scale = mode.scale();
                // Re-anchor centered classic side panels to outer edges on widescreen viewports without moving bottom HUD or centered modals.
                let anchor_x = if (anchor[0] - 0.5).abs() < 1e-3 && (anchor[1] - 0.5).abs() < 1e-3 {
                    if root.x < 0.0 && root.x + root.w <= 1e-3 {
                        mode.classic_left_panel_anchor_x()
                    } else if root.x >= 0.0 && root.w <= 360.0 {
                        mode.classic_right_panel_anchor_x()
                    } else {
                        anchor[0]
                    }
                } else {
                    anchor[0]
                };
                Self {
                    origin: [
                        viewport.x + anchor_x * viewport.w + root.x * scale,
                        viewport.y + anchor[1] * viewport.h + root.y * scale,
                    ],
                    scale: scale * panel_scale,
                }
            }
        }
    }

    pub fn for_ui(ui: &crate::ui::Ui<'_>, anchor: [f32; 2], root: LRect, panel_scale: f32) -> Self {
        Self::new_in_mode(ui.mode, [ui.w, ui.h], anchor, root, panel_scale)
    }

    pub fn scale(self) -> f32 {
        self.scale
    }

    pub fn point(self, [x, y]: [f32; 2]) -> [f32; 2] {
        [self.origin[0] + x * self.scale, self.origin[1] + y * self.scale]
    }

    /// Project both edges so adjacent cells share the same boundary.
    pub fn rect(self, area: LRect) -> crate::draw::Rect {
        let [x, y] = self.point([area.x, area.y]);
        let [right, bottom] = self.point([area.x + area.w, area.y + area.h]);
        crate::draw::Rect::new(x, y, right - x, bottom - y)
    }

    pub(crate) fn bounds(self, root: LRect, catcher: LRect) -> crate::draw::Rect {
        let area = if catcher.w > 0. && catcher.h > 0. {
            catcher
        } else {
            LRect { x: 0., y: 0., w: root.w, h: root.h }
        };
        self.rect(area)
    }

    /// Sprite sizes and text inside the panel use its local scale. Restore the
    /// output transform even when the panel renderer returns a close event.
    pub fn paint<T>(self, ui: &mut crate::ui::Ui<'_>, f: impl FnOnce(&mut crate::ui::Ui<'_>) -> T) -> T {
        let output_scale = std::mem::replace(&mut ui.scale, self.scale);
        let result = f(ui);
        ui.scale = output_scale;
        result
    }
}

pub(crate) struct ScreenGrid<'a> {
    grid: &'a GridLayout,
    transform: PanelTransform,
    cells: [u8; 2],
}

impl<'a> ScreenGrid<'a> {
    pub(crate) fn new(grid: &'a GridLayout, transform: PanelTransform, cells: [u8; 2]) -> Self {
        Self { grid, transform, cells }
    }

    pub(crate) fn area(&self, column: u8, row: u8, size: [u8; 2]) -> crate::draw::Rect {
        self.transform.rect(self.grid.footprint(column, row, size))
    }

    pub(crate) fn fits(&self, column: u8, row: u8, size: [u8; 2]) -> bool {
        size[0] > 0 && size[1] > 0
            && u16::from(column) + u16::from(size[0]) <= u16::from(self.cells[0])
            && u16::from(row) + u16::from(size[1]) <= u16::from(self.cells[1])
    }

    pub(crate) fn bounds(&self) -> crate::draw::Rect {
        self.area(0, 0, self.cells)
    }

    pub(crate) fn hit(&self, cursor: [f32; 2]) -> Option<(u8, u8)> {
        if !self.bounds().contains(cursor) {
            return None;
        }
        let column = (0..self.cells[0]).find(|&column| cursor[0] < self.area(column, 0, [1, 1]).right())?;
        let row = (0..self.cells[1]).find(|&row| cursor[1] < self.area(0, row, [1, 1]).bottom())?;
        Some((column, row))
    }

    pub(crate) fn centered(&self, cursor: [f32; 2], hit: (u8, u8), size: [u8; 2]) -> (u8, u8) {
        crate::inventory::footprint_from_hit(cursor, hit, self.area(hit.0, hit.1, [1, 1]), size, self.cells)
    }
}

/// One `InventorySlotWidget`.
#[derive(Clone, Debug, PartialEq)]
pub struct SlotLayout {
    pub name: String,
    /// `bodylocs.txt` row ([`body_loc`])
    pub body_loc: u8,
    /// the slot box in panel units: origin as authored, width and height already multiplied by `scale`
    pub rect: LRect,
    /// one item cell inside this slot (`cellSize` x `scale`), independent of the backpack pitch
    pub cell: [f32; 2],
    /// the widget's `rect.scale` (1 when absent); the slot's item, ghost and background are drawn at this scale
    pub scale: f32,
    pub background: Option<String>,
    pub background_frame: u32,
    pub background_offset: [f32; 2],
    pub item_offset: [f32; 2],
    pub gem_socket: Option<String>,
}

/// One arm's weapon swap tab (Expansion).
#[derive(Clone, Debug)]
pub struct SwapTabLayout {
    /// `background_*_arm_selected`: shown while set I is active (absent in Classic where set I is baked into the panel)
    pub set_one: Option<ImageLayout>,
    /// `background_*_arm`: shown while set II is active
    pub set_two: ImageLayout,
    /// `text_i_*`, `text_ii_*` (absent in Classic)
    pub labels: Option<[TextLayout; 2]>,
    /// `weaponswap_*_arm`
    pub focus: LRect,
}

/// The weapon swap tabs (Expansion only).
#[derive(Clone, Debug)]
pub struct SwapLayout {
    /// right arm (screen left), left arm (screen right)
    pub tabs: [SwapTabLayout; 2],
    pub active_color: [f32; 4],
    pub inactive_color: [f32; 4],
}

/// The whole panel, in layout units relative to the panel origin (`anchor` x output size + `rect.x/y` x scale).
#[derive(Clone, Debug)]
pub struct InventoryLayout {
    pub variant: Variant,
    pub anchor: [f32; 2],
    pub rect: LRect,
    pub panel_scale: f32,
    pub click_catcher: LRect,
    pub background: Option<PanelBackground>,
    pub hinge: Option<ImageLayout>,
    pub title: Option<TextLayout>,
    pub gold_amount: Option<TextLayout>,
    pub gold_button: Option<ButtonLayout>,
    pub send_stash_button: Option<ButtonLayout>,
    pub inv_tabs_button: Option<ButtonLayout>,
    pub close: Option<ButtonLayout>,
    pub grid: GridLayout,
    pub slots: Vec<SlotLayout>,
    pub swap: Option<SwapLayout>,
}

impl InventoryLayout {
    pub fn transform(&self, extent: [f32; 2]) -> PanelTransform {
        PanelTransform::new(extent, self.anchor, self.rect, self.panel_scale)
    }

    pub fn transform_in_mode(&self, mode: UiMode, extent: [f32; 2]) -> PanelTransform {
        PanelTransform::new_in_mode(mode, extent, self.anchor, self.rect, self.panel_scale)
    }

    pub fn transform_for_ui(&self, ui: &crate::ui::Ui<'_>) -> PanelTransform {
        PanelTransform::for_ui(ui, self.anchor, self.rect, self.panel_scale)
    }

    /// The click catcher grown to cover a served bag of `dims`.
    pub fn catcher_for(&self, dims: GridDims) -> LRect {
        let [dx, dy] = self.grid.growth(dims);
        LRect { w: self.click_catcher.w + dx, h: self.click_catcher.h + dy, ..self.click_catcher }
    }

    /// Screen rect of the panel for a served bag of `dims` (world click routing; [`Self::catcher_for`]).
    pub fn bounds_for(&self, extent: [f32; 2], dims: GridDims) -> crate::draw::Rect {
        self.bounds_for_in_mode(UiMode::Hd, extent, dims)
    }

    pub fn bounds_for_in_mode(&self, mode: UiMode, extent: [f32; 2], dims: GridDims) -> crate::draw::Rect {
        let [dx, dy] = self.grid.growth(dims);
        let root = LRect { w: self.rect.w + dx, h: self.rect.h + dy, ..self.rect };
        self.transform_in_mode(mode, extent).bounds(root, self.catcher_for(dims))
    }

    /// Bag cell for a carried footprint at an independent pointer sample, in frame pixels (the connected client's
    /// physical button-up position; the same grid transform and footprint rule as the panel's own hover). `bag` is
    /// the served grid and is authoritative: it can be larger than the installed art grid.
    pub fn bag_target_at(&self, extent: [f32; 2], bag: [u8; 2], cursor: [f32; 2], size: [u8; 2]) -> Option<(u8, u8)> {
        self.bag_target_at_in_mode(UiMode::Hd, extent, bag, cursor, size)
    }

    pub fn bag_target_at_in_mode(&self, mode: UiMode, extent: [f32; 2], bag: [u8; 2], cursor: [f32; 2], size: [u8; 2]) -> Option<(u8, u8)> {
        let grid = ScreenGrid::new(&self.grid, self.transform_in_mode(mode, extent), bag);
        if !grid.fits(0, 0, size) {
            return None;
        }
        Some(grid.centered(cursor, grid.hit(cursor)?, size))
    }

    /// Reads the installed layout of `variant` (with its `basedOn` base) through the HD profile.
    pub fn load(assets: &Assets, variant: Variant) -> Result<Self, String> {
        Self::load_for(assets, variant, UiMode::Hd)
    }

    pub fn load_for(assets: &Assets, variant: Variant, mode: UiMode) -> Result<Self, String> {
        let tree = merged(assets, variant.layout_file_for(mode), 0);
        Self::from_tree_for(&tree, assets.profile_for(mode), variant, mode)
    }

    /// Reads an already merged widget tree (tests use the installed text).
    pub fn from_tree(tree: &Value, profile: &jsonc::Profile, variant: Variant) -> Result<Self, String> {
        Self::from_tree_for(tree, profile, variant, UiMode::Hd)
    }

    pub fn from_tree_for(tree: &Value, profile: &jsonc::Profile, variant: Variant, mode: UiMode) -> Result<Self, String> {
        if tree.get("type").and_then(Value::as_str) != Some("PlayerInventoryPanel") {
            return Err(format!("{}: no PlayerInventoryPanel", variant.layout_file_for(mode)));
        }
        let fields = |name: &str| -> Option<Value> { jsonc::fields(tree, profile, name) };
        let root = profile.resolve(tree.get("fields").unwrap_or(&Value::Null));
        let rect = jsonc::rect_of(root.get("rect"));
        let anchor = jsonc::xy_of(root.get("anchor"));
        let xy = |f: &Value| jsonc::xy_of(f.get("rect"));
        let image = |name: &str| -> Option<ImageLayout> {
            let f = fields(name)?;
            Some(ImageLayout { at: xy(&f), sheet: f.get("filename")?.as_str()?.to_string(), frame: jsonc::num(f.get("frame")).unwrap_or(0.) as u32 })
        };
        let text = |name: &str| -> Option<TextLayout> {
            let f = fields(name)?;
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
                text: f.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
            })
        };
        let button_from = |f: Value| -> Option<ButtonLayout> {
            Some(ButtonLayout {
                at: xy(&f),
                sheet: f.get("filename")?.as_str()?.to_string(),
                hovered_frame: jsonc::num(f.get("hoveredFrame")).unwrap_or(3.) as u32,
                tooltip: f.get("tooltipString").and_then(Value::as_str).unwrap_or("").to_string(),
                sound: f.get("sound").and_then(Value::as_str).map(str::to_string),
                message: f.get("onClickMessage").and_then(Value::as_str).unwrap_or("").to_string(),
                fields: f,
            })
        };
        let button = |name: &str| -> Option<ButtonLayout> { button_from(fields(name)?) };
        let send_stash_button = widgets(tree).into_iter().find_map(|c| {
            if c.get("type").and_then(Value::as_str) != Some("ButtonWidget") {
                return None;
            }
            let f = profile.resolve(c.get("fields").unwrap_or(&Value::Null));
            if f.get("visible").and_then(Value::as_bool) == Some(false) {
                return None;
            }
            let msg = f.get("onClickMessage").and_then(Value::as_str)?;
            let tail = msg.rsplit(['/', ':']).next()?;
            (tail.eq_ignore_ascii_case("SendStash") || tail.eq_ignore_ascii_case("SendToStash"))
                .then(|| button_from(f))
                .flatten()
        });
        let inv_tabs_button = fields("InvTabsButton")
            .filter(|f| f.get("visible").and_then(Value::as_bool) != Some(false))
            .map(|f| ButtonLayout {
                at: xy(&f),
                sheet: f.get("filename").and_then(Value::as_str).unwrap_or("").to_string(),
                hovered_frame: jsonc::num(f.get("hoveredFrame")).unwrap_or(0.) as u32,
                tooltip: f.get("tooltipString").and_then(Value::as_str).unwrap_or("").to_string(),
                sound: f.get("sound").and_then(Value::as_str).map(str::to_string),
                message: f.get("onClickMessage").and_then(Value::as_str).unwrap_or("").to_string(),
                fields: f,
            });
        let string = |f: &Value, k: &str| f.get(k).and_then(Value::as_str).map(str::to_string);

        let g = fields("grid").ok_or("no grid widget")?;
        let grid = GridLayout::from_widget(xy(&g), &g);
        let mut slots = Vec::new();
        for c in widgets(tree) {
            if c.get("type").and_then(Value::as_str) != Some("InventorySlotWidget") {
                continue;
            }
            let f = profile.resolve(c.get("fields").unwrap_or(&Value::Null));
            let Some(loc) = f.get("location").and_then(Value::as_str).and_then(body_loc_of) else { continue };
            let scale = jsonc::rect_scale(f.get("rect"));
            let rect = jsonc::rect_of(f.get("rect"));
            let cell = jsonc::xy_of(f.get("cellSize"));
            slots.push(SlotLayout {
                name: c.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                body_loc: loc,
                rect: LRect { w: rect.w * scale, h: rect.h * scale, ..rect },
                cell: [cell[0] * scale, cell[1] * scale],
                scale,
                background: string(&f, "backgroundFilename"),
                background_frame: jsonc::num(f.get("backgroundFrame")).unwrap_or(0.).max(0.) as u32,
                background_offset: jsonc::xy_of(f.get("backgroundOffset")),
                item_offset: jsonc::xy_of(f.get("itemOffset")),
                gem_socket: string(&f, "gemSocketFilename"),
            });
        }
        let swap = (|| {
            let arm = |side: &str| -> Option<SwapTabLayout> {
                let set_one = image(&format!("background_{side}_arm_selected"));
                let set_two = image(&format!("background_{side}_arm"))?;
                let labels = (|| {
                    Some([
                        text(&format!("text_i_{}", screen_side(side)))?,
                        text(&format!("text_ii_{}", screen_side(side)))?,
                    ])
                })();
                let focus = jsonc::rect_of(fields(&format!("weaponswap_{side}_arm"))?.get("rect"));
                Some(SwapTabLayout { set_one, set_two, labels, focus })
            };
            let tabs = [arm("right")?, arm("left")?];
            let has_labels = tabs.iter().all(|t| t.labels.is_some());
            let active_color = match jsonc::color_of(root.get("activeWeaponSwapFontColor")) {
                Some(c) => c,
                None if has_labels => return None,
                None => crate::style::WHITE,
            };
            let inactive_color = match jsonc::color_of(root.get("inactiveWeaponSwapFontColor")) {
                Some(c) => c,
                None if has_labels => return None,
                None => crate::style::WHITE,
            };
            Some(SwapLayout { tabs, active_color, inactive_color })
        })();
        Ok(InventoryLayout {
            variant,
            anchor,
            rect,
            panel_scale: jsonc::rect_scale(root.get("rect")),
            click_catcher: fields("click_catcher").map(|f| jsonc::rect_of(f.get("rect"))).unwrap_or(LRect { x: 0., y: 0., w: rect.w, h: rect.h }),
            background: PanelBackground::find(tree, profile, "background"),
            hinge: image("RightHinge"),
            title: text("title"),
            gold_amount: text("gold_amount"),
            gold_button: button("gold_button"),
            send_stash_button,
            inv_tabs_button,
            close: button("close"),
            grid,
            slots,
            swap,
        })
    }

    pub fn slot(&self, body_loc: u8) -> Option<&SlotLayout> {
        self.slots.iter().find(|s| s.body_loc == body_loc)
    }
}

/// SOURCE naming: the `text_*` labels name the screen side (`left` above the right arm, which is drawn on the left).
fn screen_side(arm: &str) -> &'static str {
    if arm == "right" { "left" } else { "right" }
}

/// Depth-first widgets below `node` (not `node` itself).
fn widgets(node: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    for c in node.get("children").and_then(Value::as_array).into_iter().flatten() {
        out.push(c);
        out.extend(widgets(c));
    }
    out
}

/// Layout `file` with its `basedOn` chain merged (see the module note; depth-limited).
pub fn merged(assets: &Assets, file: &str, depth: u32) -> Value {
    let v = assets.layout(file);
    match v.get("basedOn").and_then(Value::as_str) {
        Some(base) if depth < 4 => merge_widget(&merged(assets, &base.to_ascii_lowercase(), depth + 1), &v),
        _ => (*v).clone(),
    }
}

/// `derived` over `base` (HYPOTHESIS, module note). `basedOn` itself is dropped.
pub fn merge_widget(base: &Value, derived: &Value) -> Value {
    let (Some(b), Some(d)) = (base.as_object(), derived.as_object()) else { return derived.clone() };
    let mut out = Map::new();
    for (k, v) in b.iter().chain(d.iter()) {
        if k == "basedOn" || k == "fields" || k == "children" {
            continue;
        }
        out.insert(k.clone(), v.clone());
    }
    let mut fields = b.get("fields").and_then(Value::as_object).cloned().unwrap_or_default();
    for (k, v) in d.get("fields").and_then(Value::as_object).into_iter().flatten() {
        fields.insert(k.clone(), v.clone());
    }
    if !fields.is_empty() || b.contains_key("fields") || d.contains_key("fields") {
        out.insert("fields".into(), Value::Object(fields));
    }
    let empty = Vec::new();
    let bc = b.get("children").and_then(Value::as_array).unwrap_or(&empty);
    let dc = d.get("children").and_then(Value::as_array).unwrap_or(&empty);
    let name = |v: &Value| v.get("name").and_then(Value::as_str).map(str::to_string);
    let mut children: Vec<Value> = dc
        .iter()
        .map(|c| match name(c).and_then(|n| bc.iter().find(|x| name(*x).as_deref() == Some(n.as_str()))) {
            Some(base_child) => merge_widget(base_child, c),
            None => c.clone(),
        })
        .collect();
    // Unnamed: a derived child restating a base child exactly takes its place, one to one (module note).
    let mut restated = vec![false; bc.len()];
    for c in dc.iter().filter(|c| name(*c).is_none()) {
        if let Some(i) = (0..bc.len()).find(|&i| !restated[i] && name(&bc[i]).is_none() && bc[i] == *c) {
            restated[i] = true;
        }
    }
    for (c, restated) in bc.iter().zip(restated) {
        let listed = match name(c) {
            Some(n) => dc.iter().any(|x| name(x).as_deref() == Some(n.as_str())),
            None => restated,
        };
        if !listed {
            children.push(c.clone());
        }
    }
    if !children.is_empty() {
        out.insert("children".into(), Value::Array(children));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jsonc::{parse, Profile};
    use serde_json::json;

    fn profile() -> Profile {
        Profile::from_value(parse(r#"{
            "panel": {"width":1162,"height":1507,"x":-1394,"y":-651},
            "pivot": {"x":1.0,"y":0.397}, "catch": {"width":1162,"height":1507},
            "hinge": {"x":1076,"y":630}, "pin": "pin", "cell": {"x":98,"y":98},
            /* Resolve both tab colors through aliases. */
            "on": "$light", "off": "$dark",
            "light": {"r":200,"g":200,"b":200,"a":255}, "dark": {"r":80,"g":90,"b":110,"a":255},
            "label": {"alignment":{"h":"center","v":"center"},"pointSize":30},
        }"#).unwrap())
    }

    fn child(name: &str, fields: Value) -> Value {
        json!({"name": name, "fields": fields})
    }

    fn classic_input() -> Value {
        let slot = |location: &str, x: i32, y: i32, w: i32, h: i32, art: &str| json!({
            "name": location, "type": "InventorySlotWidget",
            "fields": {"location": location, "backgroundFilename": art,
                       "rect": {"width": w, "height": h, "x": x, "y": y}}
        });
        let grid = child("grid", json!({
            "cellSize": "$cell", "cellCount": {"x":10,"y":4},
            "gemSocketFilename": r"PANEL\gemsocket", "rect": {"x":93,"y":897}
        }));
        let close = child("close", json!({
            "tooltipString": "@strClose", "sound": "cursor_close_window_hd", "filename": "exit",
            "onClickMessage": "PlayerInventoryPanelMessage:Close", "hoveredFrame": 3, "rect": {"x":1075,"y":9}
        }));
        let tree = json!({
            "type": "PlayerInventoryPanel", "fields": {"anchor": "$pivot", "rect": "$panel"},
            "children": [
                grid, close, child("RightHinge", json!({"filename":"$pin", "rect":"$hinge"})),
                child("click_catcher", json!({"rect":"$catch"})),
                child("background", json!({"filename": r"PANEL\Inventory\Classic_Background"})),
                slot("head", 0, 0, 196, 196, r"PANEL\Inventory\Inventory_Paperdoll_HeadArmor"),
                slot("right_hand", 344, 770, 98, 98, "ring"),
                slot("right_arm", 0, 220, 196, 392, "arm"), slot("left_arm", 500, 220, 196, 392, "arm")
            ]
        });
        parse(&tree.to_string()).unwrap()
    }

    fn expansion_input() -> Value {
        let mut children = vec![child("background", json!({"filename": r"PANEL\Inventory\Background"}))];
        // Restate the inherited slots in a different order to exercise matching by name.
        for name in ["right_hand", "head", "right_arm", "left_arm", "grid", "close", "click_catcher", "RightHinge"] {
            children.push(json!({"name": name}));
        }
        for (arm, screen, x) in [("right", "left", 99), ("left", "right", 850)] {
            let at = json!({"x": x, "y": 179});
            children.push(child(&format!("background_{arm}_arm_selected"), json!({"filename":"tab", "rect":at})));
            children.push(child(&format!("background_{arm}_arm"), json!({"filename":"tab", "rect":at, "frame":1})));
            children.push(child(&format!("weaponswap_{arm}_arm"), json!({"rect":{"x":x,"y":179,"width":215,"height":48}})));
            for (id, text, dx) in [("i", "I", 0), ("ii", "II", 106)] {
                children.push(child(&format!("text_{id}_{screen}"), json!({
                    "style": "$label", "text": text, "rect": {"x": x + dx, "y": 180, "width": 107, "height": 48}
                })));
            }
        }
        let tree = json!({
            "basedOn": "base.json", "children": children,
            "fields": {"inactiveWeaponSwapFontColor": "$off", "activeWeaponSwapFontColor": "$on"}
        });
        parse(&tree.to_string()).unwrap()
    }

    #[test]
    fn classic_and_expansion_panels_from_the_installed_layouts() {
        let p = profile();
        let classic_tree = classic_input();
        let classic = InventoryLayout::from_tree(&classic_tree, &p, Variant::Classic).unwrap();
        assert_eq!((classic.anchor, classic.rect), ([1.0, 0.397], LRect { x: -1394., y: -651., w: 1162., h: 1507. }));
        assert_eq!(classic.background.as_ref().unwrap().sheet(), "PANEL\\Inventory\\Classic_Background");
        assert_eq!(classic.hinge.as_ref().unwrap().at, [1076., 630.]);
        assert_eq!(classic.grid, GridLayout { origin: [93., 897.], cells: [10, 4], cell: [98., 98.], scale: 1., gem_socket: Some("PANEL\\gemsocket".into()) });
        assert_eq!(classic.grid.footprint(9, 3, [1, 1]), LRect { x: 93. + 9. * 98., y: 897. + 3. * 98., w: 98., h: 98. });
        let close = classic.close.as_ref().unwrap();
        assert_eq!((close.at, close.hovered_frame, close.sound.as_deref(), close.message.as_str()), ([1075., 9.], 3, Some("cursor_close_window_hd"), "PlayerInventoryPanelMessage:Close"));
        assert_eq!(classic.slot(body_loc::RIGHT_RING).unwrap().rect, LRect { x: 344., y: 770., w: 98., h: 98. });
        assert_eq!(classic.slot(body_loc::HEAD).unwrap().background.as_deref(), Some("PANEL\\Inventory\\Inventory_Paperdoll_HeadArmor"));
        assert!(classic.swap.is_none(), "no weapon swap in Classic");
        assert!(classic.send_stash_button.is_none());
        assert!(classic.inv_tabs_button.is_none());

        // Layout-authored Send-to-Stash and InvTabsButton parse once and skip visible=false variants.
        let mut with_send = classic_tree.clone();
        with_send["children"].as_array_mut().unwrap().extend([
            json!({
                "type": "ButtonWidget", "name": "SendHidden",
                "fields": {"rect": {"x": 70, "y": 1350}, "filename": "PANEL\\custom\\send", "normalFrame": 3, "pressedFrame": 3, "hoveredFrame": 3, "onClickMessage": "PanelManager:OpenPanel:pkg/SendStash", "visible": false}
            }),
            json!({
                "type": "ButtonWidget", "name": "SendActive",
                "fields": {"rect": {"x": 70, "y": 1350}, "filename": "PANEL\\custom\\send", "normalFrame": 0, "hoveredFrame": 1, "pressedFrame": 2, "tooltipString": "Send items", "onClickMessage": "PanelManager:OpenPanel:pkg/SendStash"}
            }),
            json!({
                "type": "ButtonWidget", "name": "InvTabsButton",
                "fields": {"rect": {"x": 260, "y": 384, "width": 32, "height": 32}, "filename": "PANEL\\invtabs_button", "normalFrame": 0, "pressedFrame": 1, "tooltipString": "Inventory Tabs"}
            }),
        ]);
        let parsed_send = InventoryLayout::from_tree(&with_send, &p, Variant::Classic).unwrap();
        let btn = parsed_send.send_stash_button.expect("visible send button");
        assert_eq!((btn.at, btn.sheet.as_str(), btn.tooltip.as_str()), ([70., 1350.], "PANEL\\custom\\send", "Send items"));
        let frames = btn.frames();
        assert_eq!((frames.normal, frames.hovered, frames.pressed, frames.disabled), (0, 1, 2, 3));
        let tabs_btn = parsed_send.inv_tabs_button.expect("visible InvTabsButton");
        assert_eq!((tabs_btn.at, tabs_btn.sheet.as_str(), tabs_btn.tooltip.as_str()), ([260., 384.], "PANEL\\invtabs_button", "Inventory Tabs"));

        // Expansion = the Classic file with the derived widgets merged over it by name.
        let expansion_tree = merge_widget(&classic_tree, &expansion_input());
        assert!(expansion_tree.get("basedOn").is_none());
        let expansion = InventoryLayout::from_tree(&expansion_tree, &p, Variant::Expansion).unwrap();
        assert_eq!(expansion.background.as_ref().unwrap().sheet(), "PANEL\\Inventory\\Background");
        assert_eq!((expansion.rect, expansion.grid.clone(), expansion.close.clone()), (classic.rect, classic.grid.clone(), classic.close.clone()), "unlisted fields come from the base");
        assert_eq!(expansion.click_catcher, classic.click_catcher);
        assert_eq!(expansion.slots.len(), classic.slots.len());
        let swap = expansion.swap.expect("Expansion weapon swap tabs");
        let set_one = swap.tabs[0].set_one.as_ref().expect("HD set_one overlay");
        let labels0 = swap.tabs[0].labels.as_ref().expect("HD labels");
        let labels1 = swap.tabs[1].labels.as_ref().expect("HD labels");
        assert_eq!((set_one.frame, swap.tabs[0].set_two.frame, set_one.at), (0, 1, [99., 179.]));
        assert_eq!(swap.tabs[1].focus, LRect { x: 850., y: 179., w: 215., h: 48. });
        assert_eq!((labels0[0].text.as_str(), labels0[1].rect.x, labels1[1].rect.x), ("I", 205., 956.));
        assert_eq!((swap.active_color, swap.inactive_color), ([200. / 255., 200. / 255., 200. / 255., 1.], [80. / 255., 90. / 255., 110. / 255., 1.]));
    }

    #[test]
    fn widget_rect_scale_multiplies_the_cell_pitch_and_slot_sizes_once() {
        let p = profile();
        let mut tree = classic_input();
        let children = tree["children"].as_array_mut().unwrap();
        for c in children.iter_mut() {
            let name = c["name"].as_str().map(str::to_owned);
            let fields = &mut c["fields"];
            match name.as_deref() {
                Some("grid") => {
                    fields["cellSize"] = json!({"x": 98, "y": 94});
                    fields["cellCount"] = json!({"x": 10, "y": 6});
                    fields["rect"] = json!({"x": 69, "y": 740, "scale": 1.0746});
                }
                Some("head") => {
                    fields["rect"] = json!({"x": 499, "y": 28, "width": 196, "height": 196, "scale": 0.9077});
                    fields["cellSize"] = json!({"x": 98, "y": 98});
                }
                _ => {}
            }
        }
        let layout = InventoryLayout::from_tree(&tree, &p, Variant::Classic).unwrap();
        let near = |a: f32, b: f32| assert!((a - b).abs() < 0.02, "{a} vs {b}");
        let grid = &layout.grid;
        assert_eq!((grid.origin, grid.cells, grid.scale), ([69., 740.], [10, 6], 1.0746));
        near(grid.cell[0], 98. * 1.0746);
        near(grid.cell[1], 94. * 1.0746);
        let last = grid.footprint(9, 5, [1, 1]);
        near(last.x + last.w, 69. + 10. * 98. * 1.0746);
        near(last.y + last.h, 740. + 6. * 94. * 1.0746);
        let centre = |r: LRect, s: f32| [(r.x + r.w * 0.5) * s, (r.y + r.h * 0.5) * s];
        let s = 900. / crate::ui::LAYOUT_HEIGHT;
        let unscaled = LRect { x: 69. + 9. * 98., y: 740. + 5. * 94., w: 98., h: 94. };
        near(centre(last, s)[0] - centre(unscaled, s)[0], 28.94);
        near(centre(last, s)[1] - centre(unscaled, s)[1], 16.07);
        let head = layout.slot(body_loc::HEAD).unwrap();
        assert_eq!((head.rect.x, head.rect.y, head.scale), (499., 28., 0.9077));
        near(head.rect.w, 196. * 0.9077);
        near(head.rect.h, 196. * 0.9077);
        near(head.cell[0], 98. * 0.9077);
        let unscaled = layout.slot(body_loc::RIGHT_RING).unwrap();
        assert_eq!((unscaled.rect, unscaled.scale, unscaled.cell), (LRect { x: 344., y: 770., w: 98., h: 98. }, 1., [0., 0.]));
    }

    /// AUTHORED cases for unnamed children: an exact restatement counts once, distinct or extra copies are kept.
    #[test]
    fn unnamed_children_merge_only_exact_restatements_one_to_one() {
        let kids = |m: &Value| -> Vec<String> {
            m["children"].as_array().unwrap().iter().map(|c| c["fields"]["filename"].as_str().or(c["name"].as_str()).unwrap_or("?").to_owned()).collect()
        };
        let cover = r#"{ "type": "ImageWidget", "fields": { "rect": { "x": 82, "y": 528 }, "filename": "Cover" } }"#;
        let other = r#"{ "type": "ImageWidget", "fields": { "rect": { "x": 10, "y": 20 }, "filename": "Other" } }"#;
        let moved = r#"{ "type": "ImageWidget", "fields": { "rect": { "x": 83, "y": 528 }, "filename": "Cover" } }"#;
        let named = r#"{ "type": "ImageWidget", "name": "Named", "fields": { "filename": "N" } }"#;
        let tree = |kids: &[&str]| parse(&format!(r#"{{ "type": "Widget", "name": "Tab3", "children": [{}] }}"#, kids.join(","))).unwrap();
        // The installed quest log case: both files list the same unnamed cover (key order does not matter).
        let restated = r#"{ "fields": { "filename": "Cover", "rect": { "y": 528, "x": 82 } }, "type": "ImageWidget" }"#;
        assert_eq!(kids(&merge_widget(&tree(&[named, cover]), &tree(&[named, restated]))), ["N", "Cover"]);
        // A distinct unnamed child in either file is kept, also a near copy (UNRESOLVED whether the original merges it).
        assert_eq!(kids(&merge_widget(&tree(&[cover]), &tree(&[other]))), ["Other", "Cover"]);
        assert_eq!(kids(&merge_widget(&tree(&[cover]), &tree(&[moved]))), ["Cover", "Cover"]);
        // One to one: two base copies and one restatement stay two; one base copy and two derived copies stay two.
        assert_eq!(kids(&merge_widget(&tree(&[cover, cover]), &tree(&[cover]))), ["Cover", "Cover"]);
        assert_eq!(kids(&merge_widget(&tree(&[cover]), &tree(&[cover, cover]))), ["Cover", "Cover"]);
        // Base-only unnamed children follow the derived ones in base order; a derived file without children keeps them.
        assert_eq!(kids(&merge_widget(&tree(&[other, cover]), &tree(&[named, cover]))), ["N", "Cover", "Other"]);
        assert_eq!(kids(&merge_widget(&tree(&[other, cover]), &parse(r#"{ "type": "Widget", "name": "Tab3" }"#).unwrap())), ["Other", "Cover"]);
    }

    fn bag_layout(cells: [u8; 2]) -> InventoryLayout {
        InventoryLayout {
            variant: Variant::Expansion,
            anchor: [0., 0.],
            rect: LRect { x: 0., y: 0., w: 400., h: 500. },
            panel_scale: 1.,
            click_catcher: LRect { x: 0., y: 0., w: 400., h: 500. },
            background: None,
            hinge: None,
            title: None,
            gold_amount: None,
            gold_button: None,
            send_stash_button: None,
            inv_tabs_button: None,
            close: None,
            grid: GridLayout { origin: [100., 100.], cells, cell: [10., 10.], scale: 1., gem_socket: None },
            slots: Vec::new(),
            swap: None,
        }
    }

    #[test]
    fn grid_dims_keep_the_vanilla_defaults_and_convert_both_ways() {
        assert_eq!((GridDims::BACKPACK, GridDims::CUBE), (GridDims::new(10, 4), GridDims::new(3, 4)));
        assert_eq!(GridDims::from([10, 6]), GridDims { cols: 10, rows: 6 });
        assert_eq!(<[u8; 2]>::from(GridDims::new(10, 8)), [10, 8]);
        assert_eq!(GridDims::new(3, 4).cells(), [3, 4]);
        assert!(GridDims::new(0, 4).is_empty() && GridDims::new(10, 0).is_empty() && !GridDims::BACKPACK.is_empty());
        assert_eq!(bag_layout([10, 4]).grid.dims(), GridDims::BACKPACK);
    }

    #[test]
    fn grid_growth_counts_only_the_cells_beyond_the_art() {
        let art = bag_layout([10, 4]).grid;
        assert_eq!(art.growth(GridDims::BACKPACK), [0., 0.]);
        assert_eq!(art.growth(GridDims::new(10, 6)), [0., 20.]);
        assert_eq!(art.growth(GridDims::new(12, 6)), [20., 20.]);
        assert_eq!(art.growth(GridDims::new(6, 2)), [0., 0.], "a smaller served grid never shrinks the panel");
        let cube = bag_layout([3, 4]).grid;
        assert_eq!(cube.growth(GridDims::new(10, 8)), [70., 40.]);
        assert_eq!(art.clone().with_dims(GridDims::new(10, 6)).cells, [10, 6]);
        assert_eq!(art.footprint(0, 5, [1, 1]), LRect { x: 100., y: 150., w: 10., h: 10. }, "row 5 continues the art pitch");
    }

    #[test]
    fn the_panel_rect_covers_a_taller_served_backpack() {
        let layout = bag_layout([10, 4]);
        let extent = [1920., 2160.];
        let vanilla = layout.bounds_for(extent, GridDims::BACKPACK);
        assert_eq!(vanilla, layout.transform(extent).bounds(layout.rect, layout.click_catcher));
        assert_eq!(layout.catcher_for(GridDims::BACKPACK), layout.click_catcher);
        let tall = layout.bounds_for(extent, GridDims::new(10, 6));
        assert_eq!((tall.x, tall.y, tall.w, tall.h), (vanilla.x, vanilla.y, vanilla.w, vanilla.h + 20.));
        assert_eq!(layout.catcher_for(GridDims::new(10, 6)), LRect { x: 0., y: 0., w: 400., h: 520. });
    }

    #[test]
    fn bag_target_at_hit_tests_vanilla_and_extended_backpacks() {
        let layout = bag_layout([10, 4]);
        let extent = [1920., 2160.];
        let one = [1, 1];
        // Row 3 is the last vanilla row; row 5 exists only in the served 10 x 6 grid.
        assert_eq!(layout.bag_target_at(extent, [10, 4], [105., 135.], one), Some((0, 3)));
        assert_eq!(layout.bag_target_at(extent, [10, 4], [105., 155.], one), None, "row 5 is outside a 10 x 4 bag");
        assert_eq!(layout.bag_target_at(extent, [10, 6], [105., 155.], one), Some((0, 5)));
        assert_eq!(layout.bag_target_at(extent, [10, 6], [195., 155.], one), Some((9, 5)));
        assert_eq!(layout.bag_target_at(extent, [10, 6], [205., 155.], one), None, "right of column 9");
        // A 2 x 2 item over the bottom-right cell is pulled back inside the served grid.
        assert_eq!(layout.bag_target_at(extent, [10, 6], [195., 155.], [2, 2]), Some((8, 4)));
        assert_eq!(layout.bag_target_at(extent, [10, 4], [195., 135.], [2, 2]), Some((8, 2)));
        // A footprint taller than the grid never fits.
        assert_eq!(layout.bag_target_at(extent, [10, 4], [105., 135.], [1, 5]), None);
        assert_eq!(layout.bag_target_at(extent, [10, 6], [105., 135.], [1, 5]), Some((0, 1)));
    }

    #[test]
    fn screen_grid_places_footprints_row_by_row_in_the_extended_backpack() {
        let layout = bag_layout([10, 4]);
        let transform = layout.transform([1920., 2160.]);
        let grid = ScreenGrid::new(&layout.grid, transform, [10, 6]);
        assert!(grid.fits(0, 4, [10, 2]) && grid.fits(9, 5, [1, 1]));
        assert!(!grid.fits(0, 5, [1, 2]) && !grid.fits(9, 0, [2, 1]) && !grid.fits(0, 0, [0, 1]));
        assert_eq!((grid.bounds().w, grid.bounds().h), (100., 60.));
        assert_eq!(grid.hit([105., 105.]), Some((0, 0)));
        assert_eq!(grid.hit([199., 159.]), Some((9, 5)));
        assert_eq!(grid.hit([100., 160.]), None);
        let vanilla = ScreenGrid::new(&layout.grid, transform, [10, 4]);
        assert_eq!(vanilla.hit([199., 159.]), None);
        assert_eq!(vanilla.hit([199., 139.]), Some((9, 3)));
    }

    #[test]
    fn layout_slot_names_map_to_body_locations() {
        let all = ["head", "neck", "torso", "right_arm", "left_arm", "right_hand", "left_hand", "belt", "feet", "gloves"];
        let ids: Vec<u8> = all.iter().map(|n| body_loc_of(n).unwrap()).collect();
        assert_eq!(ids, (1..=10).collect::<Vec<u8>>());
        assert_eq!(body_loc_of("rrin"), None);
    }

    #[test]
    fn classic_panel_transform_anchors_inside_4x3_pillarbox_and_16x9_viewports() {
        use crate::draw::Rect;

        let left_rect = LRect { x: -320., y: -240., w: 320., h: 432. };
        let right_rect = LRect { x: 0., y: -240., w: 320., h: 432. };
        let anchor = [0.5, 0.5];
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-3, "{a} vs {b}");

        let native = UiMode::classic(Rect::new(0., 0., 800., 600.), UiMode::CLASSIC_REF_SIZE);
        let l0 = PanelTransform::new_in_mode(native, [800., 600.], anchor, left_rect, 1.);
        let r0 = PanelTransform::new_in_mode(native, [800., 600.], anchor, right_rect, 1.);
        assert_eq!(l0.origin, [80., 60.]);
        assert_eq!(r0.origin, [400., 60.]);
        assert_eq!(l0.rect(LRect { x: 0., y: 0., w: 320., h: 432. }), Rect::new(80., 60., 320., 432.));
        assert_eq!(r0.rect(LRect { x: 0., y: 0., w: 320., h: 432. }), Rect::new(400., 60., 320., 432.));

        let pillarbox = Rect::new(240., 0., 1440., 1080.);
        let pb_mode = UiMode::classic(pillarbox, UiMode::CLASSIC_REF_SIZE);
        assert!(pb_mode.is_classic() && !pb_mode.is_hd());
        assert_eq!(pb_mode.layout_height(), 600.);
        assert_eq!(pb_mode.origin(), [240., 0.]);
        near(pb_mode.scale(), 1.8);

        let lp = PanelTransform::new_in_mode(pb_mode, [1920., 1080.], anchor, left_rect, 1.);
        let rp = PanelTransform::new_in_mode(pb_mode, [1920., 1080.], anchor, right_rect, 1.);
        let lb = lp.rect(LRect { x: 0., y: 0., w: 320., h: 432. });
        let rb = rp.rect(LRect { x: 0., y: 0., w: 320., h: 432. });
        assert!(lb.x >= pillarbox.x && lb.right() <= pillarbox.right(), "left panel spilled: {lb:?}");
        assert!(rb.x >= pillarbox.x && rb.right() <= pillarbox.right(), "right panel spilled: {rb:?}");
        near(lb.right(), rb.x);
        near(lb.x, 240. + 80. * 1.8);
        near(rb.x, 240. + 400. * 1.8);

        let wide = Rect::new(0., 0., 1920., 1080.);
        let wide_mode = UiMode::classic(wide, UiMode::CLASSIC_REF_SIZE);
        near(wide_mode.scale(), 1.8);
        let lw = PanelTransform::new_in_mode(wide_mode, [1920., 1080.], anchor, left_rect, 1.)
            .rect(LRect { x: 0., y: 0., w: 320., h: 432. });
        let rw = PanelTransform::new_in_mode(wide_mode, [1920., 1080.], anchor, right_rect, 1.)
            .rect(LRect { x: 0., y: 0., w: 320., h: 432. });
        assert!(lw.x >= wide.x && rw.right() <= wide.right());
        near(lw.right(), 960.);
        near(rw.x, 960.);
    }

    #[test]
    fn installed_classic_inventory_layout_parses_grid_background_and_sd_profile() {
        use crate::assets::GameReader;
        use crate::draw::Rect;

        let reader = GameReader::new().expect("installed game files");
        let assets = Assets::load(Box::new(reader)).expect("load UI assets");
        let mode = UiMode::classic(Rect::new(0., 0., 800., 600.), UiMode::CLASSIC_REF_SIZE);

        let exp = InventoryLayout::load_for(&assets, Variant::Expansion, mode).expect("classic expansion inventory layout");
        assert_eq!(exp.anchor, [0.5, 0.5]);
        assert_eq!(exp.rect, LRect { x: 0., y: -240., w: 320., h: 432. });
        assert_eq!(exp.grid.cells, [10, 4]);
        assert_eq!(exp.grid.cell, [29., 29.]);
        assert_eq!(
            exp.background,
            Some(PanelBackground::Grid(GridImageLayout {
                at: [0., 0.],
                sheet: "PANEL\\invchar6".into(),
                start_frame: 4,
                frames: 4,
                rows: 2,
            }))
        );
        let close = exp.close.as_ref().expect("classic close button");
        assert_eq!(close.frames(), crate::ui::Frames { normal: 10, pressed: 11, disabled: 10, hovered: 10 });
        let swap = exp.swap.as_ref().expect("classic expansion weapon swap overlays");
        assert!(swap.tabs[0].set_one.is_none() && swap.tabs[0].labels.is_none());
        assert_eq!((swap.tabs[0].set_two.sheet.as_str(), swap.tabs[0].set_two.frame), ("PANEL\\invchar6Tab", 1));
        assert_eq!((swap.tabs[1].set_two.sheet.as_str(), swap.tabs[1].set_two.frame), ("PANEL\\invchar6Tab", 0));
        assert!(swap.tabs[0].focus.w > 0. && swap.tabs[1].focus.w > 0.);
        assert_eq!(exp.slots.len(), 10);
        let head = exp.slot(body_loc::HEAD).expect("head slot");
        assert_eq!((head.background.as_deref(), head.background_frame), (Some("PANEL\\inv_helm_glove"), 1));
        let gloves = exp.slot(body_loc::GLOVES).expect("gloves slot");
        assert_eq!((gloves.background.as_deref(), gloves.background_frame), (Some("PANEL\\inv_helm_glove"), 0));
        let orig = InventoryLayout::load_for(&assets, Variant::Classic, mode).expect("classic original inventory layout");
        assert!(orig.swap.is_none(), "original layout has no weapon swap overlays");
    }

    #[test]
    fn classic_widescreen_anchors_side_panels_to_edges_and_keeps_hud_and_modals_centered() {
        use crate::draw::Rect;

        let left_rect = LRect { x: -320., y: -240., w: 320., h: 432. };
        let right_rect = LRect { x: 0., y: -240., w: 320., h: 432. };
        let skill_tree_rect = LRect { x: 0., y: 0., w: 0., h: 0. };
        let hud_rect = LRect { x: -400., y: -104., w: 800., h: 104. };
        let modal_rect = LRect { x: -200., y: -150., w: 400., h: 300. };
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-2, "{a} vs {b}");

        let cases = [
            ([800., 600.], 80., 400., 0.),
            ([1066., 600.], 80., 666., 266.),
            ([960., 600.], 80., 560., 160.),
            ([640., 480.], 0., 320., 0.),
            ([853., 480.], 0., 533., 213.),
        ];
        for (ref_size, want_left_x, want_right_x, want_gap) in cases {
            let vp = Rect::new(0., 0., ref_size[0], ref_size[1]);
            let mode = UiMode::classic(vp, ref_size);

            let left = PanelTransform::new_in_mode(mode, ref_size, [0.5, 0.5], left_rect, 1.)
                .rect(LRect { x: 0., y: 0., w: 320., h: 432. });
            let right = PanelTransform::new_in_mode(mode, ref_size, [0.5, 0.5], right_rect, 1.)
                .rect(LRect { x: 0., y: 0., w: 320., h: 432. });
            let skill = PanelTransform::new_in_mode(mode, ref_size, [0.5, 0.5], skill_tree_rect, 1.)
                .rect(LRect { x: 0., y: -240., w: 320., h: 432. });
            near(left.x, want_left_x);
            near(left.right(), want_left_x + 320.);
            near(right.x, want_right_x);
            near(right.right(), want_right_x + 320.);
            near(skill.x, want_right_x);
            near(skill.y, right.y);
            near(right.x - left.right(), want_gap);

            let hud = PanelTransform::new_in_mode(mode, ref_size, [0.5, 1.0], hud_rect, 1.)
                .rect(LRect { x: 0., y: 0., w: 800., h: 104. });
            near(hud.x, ref_size[0] * 0.5 - 400.);

            let modal = PanelTransform::new_in_mode(mode, ref_size, [0.5, 0.5], modal_rect, 1.)
                .rect(LRect { x: 0., y: 0., w: 400., h: 300. });
            near(modal.x, ref_size[0] * 0.5 - 200.);
        }
    }
}
