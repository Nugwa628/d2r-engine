//! Extra inventory pages: toggle button, separate left-side auxiliary panel with summary band and grid, plus legacy inline tab strip.
use crate::assets::{Assets, Face, SheetRef, UiMode};
use crate::draw::Rect;
use crate::inventory::{draw_item_scaled, draw_item_styled, ethereal_icon_alpha, Item, ItemVisual, ItemVisuals, Location};
use crate::inventory_layout::{GridDims, GridImageLayout, GridLayout, InventoryLayout, PanelTransform, ScreenGrid};
use crate::jsonc::{self, LRect};
use crate::style::style_of;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{id, Frames, Ui};
use std::borrow::Cow;

/// Label of the base backpack tab until the caller sets [`InventoryTabs::backpack_label`].
pub const BACKPACK_LABEL: &str = "Backpack";
/// Straight-alpha tint over the cells of an extra page covered by its [`ExtraPageLayout::charm_rects`].
pub const CHARM_TINT: [f32; 4] = [0.25, 0.55, 0.95, 0.30];

/// Default inventory-panel coordinates of the single auxiliary-page toggle button (between Send-to-Stash and Gold).
pub const DEFAULT_TOGGLE_AT: [f32; 2] = [214., 1375.];
pub const DEFAULT_TOGGLE_SIZE: [f32; 2] = [56., 56.];
pub const DEFAULT_TOGGLE_SHEET: &str = "PANEL\\invtabs\\button";
pub const DEFAULT_GRID_BACKDROP_SHEET: &str = "PANEL\\invtabs\\stockgrid";
pub const DEFAULT_LIST_MODE_SHEET: &str = "PANEL\\invtabs\\listmode";
pub const SIDE_PANEL_BG_SHEET: &str = "PANEL\\panel_bg";
pub const SIDE_PANEL_CLOSE_SHEET: &str = "PANEL\\closebtn_4x";
pub const SIDE_PANEL_TABS_SHEET: &str = "PANEL\\stash\\MKB_Tabs_195_TGA";

pub const CLASSIC_TOGGLE_AT: [f32; 2] = [272., 386.];
pub const CLASSIC_TOGGLE_SIZE: [f32; 2] = [32., 32.];
pub const CLASSIC_TOGGLE_SHEET: &str = "PANEL\\invtabs_button";
pub const CLASSIC_GRID_BG_SHEET: &str = "PANEL\\invtabs_charms_grid";
pub const CLASSIC_STATS_BG_SHEET: &str = "PANEL\\invtabs_charms_stats";
pub const CLASSIC_PAGE_SHEET: &str = "PANEL\\invtabs_page";
pub const CLASSIC_LIST_MODE_SHEET: &str = "PANEL\\invtabs_listmode";
pub const CLASSIC_CLOSE_SHEET: &str = "PANEL\\buysellbtn";
pub const CLASSIC_CLOSE_NORMAL_FRAME: u32 = 10;
pub const CLASSIC_CLOSE_PRESSED_FRAME: u32 = 11;

const CLASSIC_LEFT_PANEL_RECT: LRect = LRect { x: -320., y: -240., w: 320., h: 432. };
const CLASSIC_LEFT_PANEL_ANCHOR: [f32; 2] = [0.5, 0.5];
const CLASSIC_TITLE_RECT: LRect = LRect { x: 75., y: 49., w: 172., h: 18. };
const CLASSIC_CELL: f32 = 29.;
const CLASSIC_MAX_COLS: usize = 10;
const CLASSIC_INNER_X0: f32 = 16.;
const CLASSIC_INNER_X1: f32 = 306.;
const CLASSIC_BODY_TOP: f32 = 83.;
const CLASSIC_GRID_BOTTOM: f32 = 372.;
const CLASSIC_LINE: f32 = 3.;
const CLASSIC_TAB_W: f32 = 24.;
const CLASSIC_TAB_H: f32 = 24.;
const CLASSIC_TAB_GAP: f32 = 4.;
const CLASSIC_SUMMARY_MARGIN: f32 = 4.;
const CLASSIC_SUMMARY_INSET: f32 = 5.;
const CLASSIC_LINE_H: f32 = 12.;
const CLASSIC_SUMMARY_POINTS: f32 = 8.;
const CLASSIC_PAGE_ROW_Y: f32 = CLASSIC_BODY_TOP + CLASSIC_SUMMARY_MARGIN;
const CLASSIC_LIST_MODE_X: f32 = CLASSIC_INNER_X1 - CLASSIC_TAB_W;
const CLASSIC_PAGE_GRID_X: f32 = CLASSIC_LIST_MODE_X - CLASSIC_TAB_GAP - 2. * CLASSIC_TAB_W;
const CLASSIC_PAGE_STATS_X: f32 = CLASSIC_PAGE_GRID_X + CLASSIC_TAB_W;
const CLASSIC_CLOSE_AT: [f32; 2] = [275., 383.];
const CLASSIC_CLOSE_SIZE: [f32; 2] = [32., 32.];

const DEFAULT_LEFT_PANEL_RECT: LRect = LRect { x: 236., y: -651., w: 1162., h: 1507. };
const DEFAULT_LEFT_PANEL_ANCHOR: [f32; 2] = [0., 0.397];
const DEFAULT_TITLE_RECT: LRect = LRect { x: 0., y: 44., w: 1162., h: 72. };
const SIDE_INNER_X: f32 = 89.;
const SIDE_INNER_W: f32 = 980.;
const SIDE_TAB_Y: f32 = 146.;
const SIDE_TAB_W: f32 = 195.;
const SIDE_TAB_H: f32 = 72.;
const SIDE_TABS_PER_ROW: usize = 5;
const SIDE_CONTENT_TOP: f32 = 160.;
const SIDE_GRID_BOTTOM: f32 = 1418.;
const SIDE_BAND_GAP: f32 = 26.;
const SIDE_SUMMARY_MIN: f32 = 240.;
const SIDE_STOCK_CELL: f32 = 98.;
const SIDE_STOCK_FRAME: f32 = 8.;
const SIDE_STOCK_CELLS: usize = 10;
const SIDE_TOGGLE_SIZE: f32 = 56.;
const SIDE_CLOSE_AT: [f32; 2] = [1075., 9.];
const SUMMARY_PAD: f32 = 16.;
const SUMMARY_LINE_H: f32 = 34.;
const SUMMARY_POINTS: f32 = 22.;
const SUMMARY_SCROLLBAR_W: f32 = 12.;

const SUMMARY_BG: [f32; 4] = [0.04, 0.04, 0.05, 0.84];
const SUMMARY_BORDER: [f32; 4] = [0.48, 0.40, 0.25, 0.90];
const SUMMARY_HEADER_COLOR: [f32; 4] = [0.78, 0.70, 0.46, 1.];
const SUMMARY_STAT_COLOR: [f32; 4] = [0.43, 0.43, 1.0, 1.];
const SUMMARY_MUTED_COLOR: [f32; 4] = [0.64, 0.62, 0.58, 1.];
const SUMMARY_TRACK_COLOR: [f32; 4] = [0.12, 0.11, 0.09, 0.85];
const SUMMARY_THUMB_COLOR: [f32; 4] = [0.58, 0.48, 0.30, 0.95];

/// Configurable sprite paths and coordinates for the inventory toggle button and auxiliary side panel.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtraPageUiConfig {
    pub toggle_at: [f32; 2],
    pub toggle_size: [f32; 2],
    pub toggle_sheet: Option<String>,
    pub toggle_frames: Frames,
    pub grid_backdrop_sheet: Option<String>,
    pub list_mode_sheet: Option<String>,
    pub empty_summary: String,
}

impl Default for ExtraPageUiConfig {
    fn default() -> Self {
        Self {
            toggle_at: DEFAULT_TOGGLE_AT,
            toggle_size: DEFAULT_TOGGLE_SIZE,
            toggle_sheet: Some(DEFAULT_TOGGLE_SHEET.to_owned()),
            toggle_frames: Frames::default(),
            grid_backdrop_sheet: Some(DEFAULT_GRID_BACKDROP_SHEET.to_owned()),
            list_mode_sheet: Some(DEFAULT_LIST_MODE_SHEET.to_owned()),
            empty_summary: "No active charms".to_owned(),
        }
    }
}

/// Configurable classic DC6 sprite paths and fallback coordinates for the auxiliary toggle button and two-page side panel.
#[derive(Clone, Debug, PartialEq)]
pub struct ClassicExtraPageUiConfig {
    pub toggle_at: [f32; 2],
    pub toggle_size: [f32; 2],
    pub toggle_sheet: Option<String>,
    pub toggle_frames: Frames,
    pub grid_bg_sheet: Option<String>,
    pub stats_bg_sheet: Option<String>,
    pub page_sheet: Option<String>,
    pub list_mode_sheet: Option<String>,
    pub close_sheet: Option<String>,
}

impl Default for ClassicExtraPageUiConfig {
    fn default() -> Self {
        Self {
            toggle_at: CLASSIC_TOGGLE_AT,
            toggle_size: CLASSIC_TOGGLE_SIZE,
            toggle_sheet: Some(CLASSIC_TOGGLE_SHEET.to_owned()),
            toggle_frames: Frames { normal: 0, pressed: 1, disabled: 0, hovered: 0 },
            grid_bg_sheet: Some(CLASSIC_GRID_BG_SHEET.to_owned()),
            stats_bg_sheet: Some(CLASSIC_STATS_BG_SHEET.to_owned()),
            page_sheet: Some(CLASSIC_PAGE_SHEET.to_owned()),
            list_mode_sheet: Some(CLASSIC_LIST_MODE_SHEET.to_owned()),
            close_sheet: Some(CLASSIC_CLOSE_SHEET.to_owned()),
        }
    }
}

/// Active sub-page of the classic two-page left-side auxiliary panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClassicSidePage {
    #[default]
    Grid,
    Stats,
}

/// Layout-space geometry of the classic 320 x 432 two-page auxiliary panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClassicSidePanelLayout {
    pub root: LRect,
    pub visible_root: LRect,
    pub anchor: [f32; 2],
    pub panel_scale: f32,
    pub page: ClassicSidePage,
    pub shift: f32,
    pub cell: f32,
    pub grid: LRect,
    pub page_grid_btn: LRect,
    pub page_stats_btn: LRect,
    pub list_mode_btn: LRect,
    pub close_btn: LRect,
    pub stats_box: LRect,
    pub stats_text: LRect,
    pub stats_lines: usize,
    pub tab_row_y: f32,
}

impl ClassicSidePanelLayout {
    pub fn compute(assets: &Assets, mode: UiMode, cols: u8, rows: u8, page: ClassicSidePage) -> Self {
        let anchor_val = assets.var_for(mode, "LeftPanelAnchor");
        let mut anchor = if anchor_val.is_object() { jsonc::xy_of(Some(&anchor_val)) } else { CLASSIC_LEFT_PANEL_ANCHOR };
        if (anchor[0] - 0.5).abs() < 1e-3 {
            anchor[0] = mode.classic_left_panel_anchor_x();
        }
        let root = CLASSIC_LEFT_PANEL_RECT;
        let cols_f = f32::from(cols.max(1));
        let rows_f = f32::from(rows.max(1));
        let inner_w = CLASSIC_INNER_X1 - CLASSIC_INNER_X0;
        let grid_top_limit = CLASSIC_PAGE_ROW_Y + CLASSIC_TAB_H + CLASSIC_TAB_GAP + CLASSIC_LINE - 1.;
        let max_grid_h = (CLASSIC_GRID_BOTTOM - grid_top_limit).max(CLASSIC_CELL);
        let cell = CLASSIC_CELL.min((inner_w / cols_f).floor()).min((max_grid_h / rows_f).floor()).max(8.);
        let grid_w = cols_f * cell;
        let grid_h = rows_f * cell;
        let base_grid_y = CLASSIC_GRID_BOTTOM - grid_h;
        // Shift the grid page up so no empty summary band sits above the cells and transparent bottom art stays click-through.
        let shift = match page {
            ClassicSidePage::Grid => (base_grid_y - grid_top_limit).max(0.),
            ClassicSidePage::Stats => 0.,
        };
        let grid_x = CLASSIC_INNER_X0 + ((CLASSIC_MAX_COLS as f32 * CLASSIC_CELL - grid_w) * 0.5).floor().max(0.);
        let grid = LRect { x: grid_x, y: base_grid_y - shift, w: grid_w, h: grid_h };
        let visible_root = LRect { x: 0., y: 0., w: root.w, h: (root.h - shift).max(1.) };
        let page_grid_btn = LRect { x: CLASSIC_PAGE_GRID_X, y: CLASSIC_PAGE_ROW_Y, w: CLASSIC_TAB_W, h: CLASSIC_TAB_H };
        let page_stats_btn = LRect { x: CLASSIC_PAGE_STATS_X, y: CLASSIC_PAGE_ROW_Y, w: CLASSIC_TAB_W, h: CLASSIC_TAB_H };
        let list_mode_btn = LRect { x: CLASSIC_LIST_MODE_X, y: CLASSIC_PAGE_ROW_Y, w: CLASSIC_TAB_W, h: CLASSIC_TAB_H };
        let close_btn = LRect { x: CLASSIC_CLOSE_AT[0], y: CLASSIC_CLOSE_AT[1] - shift, w: CLASSIC_CLOSE_SIZE[0], h: CLASSIC_CLOSE_SIZE[1] };
        let stats_y0 = CLASSIC_PAGE_ROW_Y + CLASSIC_TAB_H + CLASSIC_SUMMARY_MARGIN;
        let stats_y1 = CLASSIC_GRID_BOTTOM - CLASSIC_LINE + 1. - CLASSIC_SUMMARY_MARGIN;
        let stats_box = LRect {
            x: CLASSIC_INNER_X0 + CLASSIC_SUMMARY_MARGIN,
            y: stats_y0,
            w: (CLASSIC_INNER_X1 - CLASSIC_SUMMARY_MARGIN) - (CLASSIC_INNER_X0 + CLASSIC_SUMMARY_MARGIN),
            h: (stats_y1 - stats_y0).max(0.),
        };
        let stats_lines = ((stats_box.h - 2. * CLASSIC_SUMMARY_INSET) / CLASSIC_LINE_H).floor().max(1.) as usize;
        let stats_text = LRect {
            x: stats_box.x + CLASSIC_SUMMARY_INSET,
            y: stats_box.y + CLASSIC_SUMMARY_INSET,
            w: (stats_box.w - 2. * CLASSIC_SUMMARY_INSET).max(1.),
            h: stats_lines as f32 * CLASSIC_LINE_H,
        };
        Self {
            root,
            visible_root,
            anchor,
            panel_scale: 1.,
            page,
            shift,
            cell,
            grid,
            page_grid_btn,
            page_stats_btn,
            list_mode_btn,
            close_btn,
            stats_box,
            stats_text,
            stats_lines,
            tab_row_y: CLASSIC_PAGE_ROW_Y,
        }
    }

    pub fn transform(&self, mode: UiMode, extent: [f32; 2]) -> PanelTransform {
        PanelTransform::new_in_mode(mode, extent, self.anchor, self.root, self.panel_scale)
    }

    pub fn panel_bounds(&self, mode: UiMode, extent: [f32; 2]) -> Rect {
        self.transform(mode, extent).rect(self.visible_root)
    }

    pub fn grid_bounds(&self, mode: UiMode, extent: [f32; 2]) -> Option<Rect> {
        (self.page == ClassicSidePage::Grid).then(|| self.transform(mode, extent).rect(self.grid))
    }
}

/// Grouping mode for the side panel's top stat summary band.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SummaryMode {
    #[default]
    All,
    ByItem,
}

impl SummaryMode {
    pub fn toggled(self) -> Self {
        match self {
            Self::All => Self::ByItem,
            Self::ByItem => Self::All,
        }
    }
}

/// Visual role of one line in the side panel's summary band.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummaryLineKind {
    Header,
    Stat,
    Muted,
}

/// One display line in the side panel's summary band.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SummaryLine {
    pub text: String,
    pub kind: SummaryLineKind,
}

/// Events reported by [`InventoryTabs::draw_side_panel`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidePanelEvent {
    Close,
    PageSelected(u8),
    SummaryMode(SummaryMode),
    Cell(PageClick),
}

/// Layout-space geometry of the auxiliary left-side panel for one active extra page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SidePanelLayout {
    pub root: LRect,
    pub anchor: [f32; 2],
    pub panel_scale: f32,
    pub cell: f32,
    pub frame: f32,
    pub grid: LRect,
    pub summary_band: LRect,
    pub list_mode: LRect,
    pub tab_rows: usize,
}

impl SidePanelLayout {
    pub fn compute(assets: &Assets, cols: u8, rows: u8, page_count: usize) -> Self {
        let root_val = assets.var("LeftPanelRect");
        let root_raw = jsonc::rect_of(Some(&root_val));
        let root = if root_raw.w > 0. && root_raw.h > 0. { root_raw } else { DEFAULT_LEFT_PANEL_RECT };
        let anchor_val = assets.var("LeftPanelAnchor");
        let anchor = if anchor_val.is_object() { jsonc::xy_of(Some(&anchor_val)) } else { DEFAULT_LEFT_PANEL_ANCHOR };
        let panel_scale = jsonc::rect_scale(Some(&root_val));
        let tab_rows = if page_count > 1 { page_count.div_ceil(SIDE_TABS_PER_ROW) } else { 0 };
        let top = if tab_rows > 0 { SIDE_TAB_Y + tab_rows as f32 * SIDE_TAB_H + 14. } else { SIDE_CONTENT_TOP };
        let max_h = (SIDE_GRID_BOTTOM - top - (SIDE_SUMMARY_MIN + SIDE_BAND_GAP)).max(20.);
        let cols_f = f32::from(cols.max(1));
        let rows_f = f32::from(rows.max(1));
        let cell = SIDE_STOCK_CELL.min((SIDE_INNER_W / cols_f).floor()).min((max_h / rows_f).floor()).max(20.);
        let frame = if (cell - SIDE_STOCK_CELL).abs() < 0.01 { SIDE_STOCK_FRAME } else { (SIDE_STOCK_FRAME * cell / SIDE_STOCK_CELL).floor().max(1.) };
        let grid_w = cols_f * cell;
        let grid_h = rows_f * cell;
        let grid = LRect {
            x: SIDE_INNER_X + ((SIDE_INNER_W - grid_w) * 0.5).floor(),
            y: SIDE_GRID_BOTTOM - grid_h,
            w: grid_w,
            h: grid_h,
        };
        let summary_band = LRect {
            x: SIDE_INNER_X,
            y: top,
            w: SIDE_INNER_W,
            h: (grid.y - frame - SIDE_BAND_GAP - top).max(0.),
        };
        let list_mode = LRect {
            x: summary_band.x + summary_band.w - SIDE_TOGGLE_SIZE,
            y: summary_band.y,
            w: SIDE_TOGGLE_SIZE,
            h: SIDE_TOGGLE_SIZE,
        };
        Self { root, anchor, panel_scale, cell, frame, grid, summary_band, list_mode, tab_rows }
    }

    pub fn transform(&self, extent: [f32; 2]) -> PanelTransform {
        PanelTransform::new(extent, self.anchor, self.root, self.panel_scale)
    }

    pub fn panel_bounds(&self, extent: [f32; 2]) -> Rect {
        self.transform(extent).rect(LRect { x: 0., y: 0., w: self.root.w, h: self.root.h })
    }
}

const PAGE_BACKDROP: [f32; 4] = [0., 0., 0., 0.72];
const GRID_LINE: [f32; 4] = [0.55, 0.50, 0.40, 0.55];
const CELL_HOVER: [f32; 4] = [1., 1., 1., 0.12];
const TAB_IDLE: [f32; 4] = [0.08, 0.07, 0.06, 0.85];
const TAB_HOVER: [f32; 4] = [0.18, 0.15, 0.11, 0.90];
const TAB_ACTIVE: [f32; 4] = [0.34, 0.27, 0.15, 0.95];
const TAB_BORDER: [f32; 4] = [0.60, 0.52, 0.36, 1.];
const LABEL_ACTIVE: [f32; 4] = [0.96, 0.92, 0.80, 1.];
const LABEL_IDLE: [f32; 4] = [0.62, 0.60, 0.55, 1.];
const LABEL_POINTS: f32 = 20.;

/// A rectangle of cells on a page: `col`, `row` of its top-left cell and its size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRect {
    pub col: u8,
    pub row: u8,
    pub cols: u8,
    pub rows: u8,
}

impl CellRect {
    pub const fn new(col: u8, row: u8, cols: u8, rows: u8) -> Self {
        Self { col, row, cols, rows }
    }

    /// Whether the cell `x`, `y` lies inside (the rect is not clamped to any page).
    pub fn contains(&self, x: u8, y: u8) -> bool {
        u16::from(x) >= u16::from(self.col)
            && u16::from(x) < u16::from(self.col) + u16::from(self.cols)
            && u16::from(y) >= u16::from(self.row)
            && u16::from(y) < u16::from(self.row) + u16::from(self.rows)
    }
}

/// One extra inventory page as the caller describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtraPageLayout {
    /// the caller's page id (reported in [`PageClick`]); unique among one [`InventoryTabs`]' pages
    pub page: u8,
    pub cols: u8,
    pub rows: u8,
    /// the tab label
    pub name: String,
    /// cell areas drawn with [`CHARM_TINT`]; parts outside the page grid are ignored
    pub charm_rects: Vec<CellRect>,
}

impl ExtraPageLayout {
    pub fn dims(&self) -> GridDims {
        GridDims::new(self.cols, self.rows)
    }

    /// The lease the tab shows: the bounding box of the charm rects clamped to the page, else the whole page.
    pub fn visible(&self) -> CellRect {
        let whole = CellRect::new(0, 0, self.cols, self.rows);
        let clamped = self.charm_rects.iter().filter_map(|r| {
            let (col, row) = (r.col.min(self.cols), r.row.min(self.rows));
            let (cols, rows) = (r.cols.min(self.cols - col), r.rows.min(self.rows - row));
            (cols > 0 && rows > 0).then_some((col, row, col + cols, row + rows))
        });
        let Some(bounds) = clamped.reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))) else { return whole };
        CellRect::new(bounds.0, bounds.1, bounds.2 - bounds.0, bounds.3 - bounds.1)
    }

    /// Whether the cell `x`, `y` of the page is inside a charm rect.
    pub fn is_charm_cell(&self, x: u8, y: u8) -> bool {
        x < self.cols && y < self.rows && self.charm_rects.iter().any(|r| r.contains(x, y))
    }
}

/// A click on a cell of an extra page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageClick {
    pub page: u8,
    /// column
    pub x: u8,
    /// row
    pub y: u8,
}

/// A tab of the strip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    /// the panel's own backpack grid
    #[default]
    Backpack,
    /// an extra page by [`ExtraPageLayout::page`]
    Page(u8),
}

/// What a frame of [`InventoryTabs::draw`] reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabsEvent {
    /// a tab was clicked and is now active (not reported when it already was)
    TabSelected(Tab),
    /// a cell of the active extra page was clicked
    Cell(PageClick),
}

/// Size of the tab strip in layout units (HYPOTHESIS: no installed art for these tabs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabStripMetrics {
    pub height: f32,
    /// space between the strip and the grid below it
    pub gap: f32,
    /// space between two tabs
    pub spacing: f32,
    /// widest a tab gets; more tabs than fit the grid width shrink all of them
    pub max_width: f32,
}

impl Default for TabStripMetrics {
    fn default() -> Self {
        Self { height: 32., gap: 2., spacing: 4., max_width: 196. }
    }
}

/// The items of one extra page for [`InventoryTabs::draw`]; non-bag locations and footprints outside the page are skipped.
#[derive(Clone, Copy)]
pub struct PageContents<'a> {
    pub page: u8,
    pub items: &'a [Item<'a>],
    pub visuals: Option<&'a ItemVisuals>,
    /// fill behind each stored item (the panel's stored-item blue); none draws no fill
    pub stored_fill: Option<[f32; 4]>,
}

impl<'a> PageContents<'a> {
    pub fn new(page: u8, items: &'a [Item<'a>]) -> Self {
        Self { page, items, visuals: None, stored_fill: None }
    }

    #[must_use]
    pub fn visuals(mut self, visuals: &'a ItemVisuals) -> Self {
        self.visuals = Some(visuals);
        self
    }

    #[must_use]
    pub fn stored_fill(mut self, fill: [f32; 4]) -> Self {
        self.stored_fill = Some(fill);
        self
    }

    fn visual(&self, item: u32) -> ItemVisual {
        self.visuals.and_then(|v| v.get(&item)).copied().unwrap_or_default()
    }
}

/// A page's lease at one output size, drawn at the backpack grid origin with storage cells offset by the lease origin.
struct PageGrid {
    grid: GridLayout,
    transform: PanelTransform,
    visible: CellRect,
}

impl PageGrid {
    /// None for a page without cells.
    fn new(layout: &InventoryLayout, extent: [f32; 2], page: &ExtraPageLayout) -> Option<Self> {
        if page.dims().is_empty() {
            return None;
        }
        let visible = page.visible();
        let dims = GridDims::new(visible.cols, visible.rows);
        Some(Self { grid: layout.grid.clone().with_dims(dims), transform: layout.transform(extent), visible })
    }

    fn screen(&self) -> ScreenGrid<'_> {
        ScreenGrid::new(&self.grid, self.transform, [self.visible.cols, self.visible.rows])
    }

    /// Whether the storage footprint of `size` at `x`, `y` lies inside the lease.
    fn fits(&self, x: u8, y: u8, size: [u8; 2]) -> bool {
        let v = self.visible;
        size[0] > 0
            && size[1] > 0
            && x >= v.col
            && y >= v.row
            && u16::from(x) + u16::from(size[0]) <= u16::from(v.col) + u16::from(v.cols)
            && u16::from(y) + u16::from(size[1]) <= u16::from(v.row) + u16::from(v.rows)
    }

    /// Screen rect of a storage footprint that [`Self::fits`].
    fn area(&self, x: u8, y: u8, size: [u8; 2]) -> Rect {
        self.screen().area(x - self.visible.col, y - self.visible.row, size)
    }

    /// The storage cell under `cursor`.
    fn hit(&self, cursor: [f32; 2]) -> Option<(u8, u8)> {
        let (x, y) = self.screen().hit(cursor)?;
        Some((x + self.visible.col, y + self.visible.row))
    }

    /// Whether the painted backpack art already covers every visible cell, so no procedural cells are drawn.
    fn painted(&self, layout: &InventoryLayout) -> bool {
        self.visible.cols <= layout.grid.cells[0] && self.visible.rows <= layout.grid.cells[1]
    }
}

/// The extra-page controller: single inventory toggle button, separate left-side panel with summary band and grid, plus legacy strip.
#[derive(Clone, Debug)]
pub struct InventoryTabs {
    pages: Vec<ExtraPageLayout>,
    active: Tab,
    side_open: bool,
    classic_page: ClassicSidePage,
    summary_mode: SummaryMode,
    summary_scroll: f32,
    hovered_side_item: Option<(u8, u32, Rect)>,
    pub metrics: TabStripMetrics,
    pub backpack_label: String,
    pub ui_config: ExtraPageUiConfig,
    pub classic_ui_config: ClassicExtraPageUiConfig,
}

impl Default for InventoryTabs {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl InventoryTabs {
    /// A strip with the backpack tab and one tab per page, in order; a later page with an id already taken is dropped.
    pub fn new(pages: Vec<ExtraPageLayout>) -> Self {
        let mut tabs = Self {
            pages: Vec::new(),
            active: Tab::Backpack,
            side_open: false,
            classic_page: ClassicSidePage::Grid,
            summary_mode: SummaryMode::All,
            summary_scroll: 0.,
            hovered_side_item: None,
            metrics: TabStripMetrics::default(),
            backpack_label: BACKPACK_LABEL.to_string(),
            ui_config: ExtraPageUiConfig::default(),
            classic_ui_config: ClassicExtraPageUiConfig::default(),
        };
        tabs.set_pages(pages);
        tabs
    }

    /// Replaces the pages; the active tab stays when its page is still there, else the backpack becomes active.
    pub fn set_pages(&mut self, pages: Vec<ExtraPageLayout>) {
        self.pages.clear();
        for page in pages {
            if !self.pages.iter().any(|p| p.page == page.page) {
                self.pages.push(page);
            }
        }
        if !self.has_tab(self.active) {
            self.active = Tab::Backpack;
        }
        if self.pages.is_empty() {
            self.side_open = false;
            self.hovered_side_item = None;
        } else if self.side_open && self.active == Tab::Backpack {
            self.active = Tab::Page(self.pages[0].page);
        }
    }

    /// Whether the separate left-side extra-page panel is currently open.
    pub fn is_side_panel_open(&self) -> bool {
        self.side_open && self.active_page().is_some()
    }

    /// Opens or closes the separate left-side extra-page panel; opening selects the first page if none is active.
    pub fn set_side_panel_open(&mut self, open: bool) {
        if open {
            if let Some(first) = self.pages.first() {
                self.side_open = true;
                if self.active == Tab::Backpack {
                    self.active = Tab::Page(first.page);
                }
            }
        } else {
            self.side_open = false;
            self.active = Tab::Backpack;
            self.classic_page = ClassicSidePage::Grid;
            self.hovered_side_item = None;
        }
    }

    pub fn classic_page(&self) -> ClassicSidePage {
        self.classic_page
    }

    pub fn set_classic_page(&mut self, page: ClassicSidePage) {
        self.classic_page = page;
    }

    /// Toggles the separate left-side extra-page panel and returns the new open state.
    pub fn toggle_side_panel(&mut self) -> bool {
        let next = !self.is_side_panel_open();
        self.set_side_panel_open(next);
        self.is_side_panel_open()
    }

    pub fn summary_mode(&self) -> SummaryMode {
        self.summary_mode
    }

    pub fn set_summary_mode(&mut self, mode: SummaryMode) {
        if self.summary_mode != mode {
            self.summary_mode = mode;
            self.summary_scroll = 0.;
        }
    }

    /// Item hovered in the side panel on the last drawn frame: `(page_id, item_id, screen_rect)`.
    pub fn hovered_side_item(&self) -> Option<(u8, u32, Rect)> {
        self.hovered_side_item
    }

    /// Screen rect of the single toggle button on the right-side Inventory panel (`None` when no extra pages exist).
    pub fn toggle_button_rect(&self, layout: &InventoryLayout, extent: [f32; 2]) -> Option<Rect> {
        if self.pages.is_empty() {
            return None;
        }
        let [x, y] = self.ui_config.toggle_at;
        let [w, h] = self.ui_config.toggle_size;
        Some(layout.transform(extent).rect(LRect { x, y, w, h }))
    }

    /// Mode-aware screen rect of the single toggle button on the right-side Inventory panel.
    pub fn toggle_button_rect_in_mode(&self, assets: &Assets, layout: &InventoryLayout, mode: UiMode, extent: [f32; 2]) -> Option<Rect> {
        if self.pages.is_empty() {
            return None;
        }
        if mode.is_hd() {
            return self.toggle_button_rect(layout, extent);
        }
        let toggle = self.resolve_classic_toggle(assets, layout);
        let transform = layout.transform_in_mode(mode, extent);
        Some(transform.rect(LRect { x: toggle.at[0], y: toggle.at[1], w: toggle.size[0], h: toggle.size[1] }))
    }

    /// Screen rect of the single toggle button for the current UI mode and viewport.
    pub fn toggle_button_rect_for_ui(&self, ui: &Ui<'_>, layout: &InventoryLayout) -> Option<Rect> {
        self.toggle_button_rect_in_mode(ui.assets, layout, ui.mode, [ui.w, ui.h])
    }

    fn resolve_classic_toggle(&self, assets: &Assets, layout: &InventoryLayout) -> ResolvedToggle {
        if let Some(authored) = layout_classic_toggle(assets, layout) {
            return authored;
        }
        let cfg = &self.classic_ui_config;
        ResolvedToggle {
            at: cfg.toggle_at,
            size: cfg.toggle_size,
            sheet: cfg.toggle_sheet.clone(),
            frames: cfg.toggle_frames,
            tooltip: None,
            tooltip_offset: [0., -3.],
        }
    }

    /// Draws the single auxiliary-page toggle button on the Inventory panel; returns true when clicked.
    pub fn draw_toggle_button(&mut self, ui: &mut Ui<'_>, layout: &InventoryLayout) -> bool {
        let Some(first) = self.pages.first() else { return false };
        let transform = layout.transform_for_ui(ui);
        let default_tip = if first.name.is_empty() { "Extra Page".to_owned() } else { first.name.clone() };
        let active = self.is_side_panel_open();
        let classic = ui.mode.is_classic();
        let toggle = if classic {
            self.resolve_classic_toggle(ui.assets, layout)
        } else {
            let cfg = &self.ui_config;
            ResolvedToggle {
                at: cfg.toggle_at,
                size: cfg.toggle_size,
                sheet: cfg.toggle_sheet.clone(),
                frames: cfg.toggle_frames,
                tooltip: None,
                tooltip_offset: [0., 0.],
            }
        };
        let tip_label = toggle.tooltip.unwrap_or(default_tip);
        transform.paint(ui, |ui| {
            let at = transform.point(toggle.at);
            let rect = transform.rect(LRect { x: toggle.at[0], y: toggle.at[1], w: toggle.size[0], h: toggle.size[1] });
            let clicked = if let Some(sheet) = toggle.sheet.as_deref().filter(|s| ui.sheet(s).is_some()) {
                let style = Style::new(Face::Exocet, if classic { 10. } else { 22. }, LABEL_ACTIVE);
                ui.button("inventory_tabs.toggle", sheet, toggle.frames, at, "", &style, true, active, Some("cursor_menu_select_hd")).clicked
            } else {
                let resp = ui.interact(id(&["inventory_tabs", "toggle"]), rect, true);
                let fill = if active { TAB_ACTIVE } else if resp.hovered { TAB_HOVER } else { TAB_IDLE };
                ui.fill(rect, fill);
                draw_border(ui, rect, TAB_BORDER);
                let glyph: String = tip_label.chars().take(1).collect();
                let pt = if classic { 12. } else { 24. };
                let style = Style::new(Face::Exocet, pt, if active { LABEL_ACTIVE } else { LABEL_IDLE }).align(HAlign::Center, VAlign::Center);
                ui.text(&glyph, &style, rect);
                resp.clicked
            };
            let tip_off = [toggle.tooltip_offset[0] * transform.scale(), toggle.tooltip_offset[1] * transform.scale()];
            draw_side_tooltip(ui, id(&["inventory_tabs", "toggle", "tooltip"]), rect, &tip_label, tip_off);
            clicked
        })
    }

    /// Layout-space geometry of the left-side panel for the currently open page.
    pub fn side_panel_layout(&self, assets: &Assets) -> Option<SidePanelLayout> {
        if !self.side_open {
            return None;
        }
        let page = self.active_page()?;
        let vis = page.visible();
        if vis.cols == 0 || vis.rows == 0 {
            return None;
        }
        Some(SidePanelLayout::compute(assets, vis.cols, vis.rows, self.pages.len()))
    }

    /// Classic two-page layout-space geometry for the currently open page.
    pub fn classic_side_panel_layout(&self, assets: &Assets, mode: UiMode) -> Option<ClassicSidePanelLayout> {
        if !self.side_open {
            return None;
        }
        let page = self.active_page()?;
        let vis = page.visible();
        if vis.cols == 0 || vis.rows == 0 {
            return None;
        }
        Some(ClassicSidePanelLayout::compute(assets, mode, vis.cols, vis.rows, self.classic_page))
    }

    /// Screen bounds of the open left-side extra-page panel.
    pub fn side_panel_bounds(&self, assets: &Assets, extent: [f32; 2]) -> Option<Rect> {
        Some(self.side_panel_layout(assets)?.panel_bounds(extent))
    }

    /// Mode-aware screen bounds of the open left-side extra-page panel.
    pub fn side_panel_bounds_in_mode(&self, assets: &Assets, mode: UiMode, extent: [f32; 2]) -> Option<Rect> {
        if mode.is_hd() {
            return self.side_panel_bounds(assets, extent);
        }
        Some(self.classic_side_panel_layout(assets, mode)?.panel_bounds(mode, extent))
    }

    /// Screen bounds of the open left-side extra-page panel for the current UI mode and viewport.
    pub fn side_panel_bounds_for_ui(&self, ui: &Ui<'_>) -> Option<Rect> {
        self.side_panel_bounds_in_mode(ui.assets, ui.mode, [ui.w, ui.h])
    }

    /// Screen bounds of the active grid inside the open left-side panel.
    pub fn side_panel_grid_bounds(&self, assets: &Assets, extent: [f32; 2]) -> Option<Rect> {
        let lay = self.side_panel_layout(assets)?;
        Some(lay.transform(extent).rect(lay.grid))
    }

    /// Mode-aware screen bounds of the active grid (`None` on the classic Stats page where the grid is hidden).
    pub fn side_panel_grid_bounds_in_mode(&self, assets: &Assets, mode: UiMode, extent: [f32; 2]) -> Option<Rect> {
        if mode.is_hd() {
            return self.side_panel_grid_bounds(assets, extent);
        }
        self.classic_side_panel_layout(assets, mode)?.grid_bounds(mode, extent)
    }

    /// Screen bounds of the active grid for the current UI mode and viewport.
    pub fn side_panel_grid_bounds_for_ui(&self, ui: &Ui<'_>) -> Option<Rect> {
        self.side_panel_grid_bounds_in_mode(ui.assets, ui.mode, [ui.w, ui.h])
    }

    /// Draws the separate left-side extra-page panel (frame, title, close button, summary band, grid and items).
    pub fn draw_side_panel(
        &mut self,
        ui: &mut Ui<'_>,
        contents: &[PageContents<'_>],
        summary: &[SummaryLine],
    ) -> Option<SidePanelEvent> {
        self.hovered_side_item = None;
        if !self.side_open {
            return None;
        }
        let Some(page) = self.active_page().cloned() else {
            self.side_open = false;
            return None;
        };
        let vis = page.visible();
        if vis.cols == 0 || vis.rows == 0 {
            return None;
        }
        let extent = [ui.w, ui.h];
        if ui.mode.is_classic() {
            let lay = ClassicSidePanelLayout::compute(ui.assets, ui.mode, vis.cols, vis.rows, self.classic_page);
            let transform = lay.transform(ui.mode, extent);
            return transform.paint(ui, |ui| self.draw_classic_side_panel_local(ui, &page, vis, &lay, transform, contents, summary));
        }
        let lay = SidePanelLayout::compute(ui.assets, vis.cols, vis.rows, self.pages.len());
        let transform = lay.transform(extent);
        transform.paint(ui, |ui| self.draw_side_panel_local(ui, &page, vis, &lay, transform, contents, summary))
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_classic_side_panel_local(
        &mut self,
        ui: &mut Ui<'_>,
        page: &ExtraPageLayout,
        vis: CellRect,
        lay: &ClassicSidePanelLayout,
        transform: PanelTransform,
        contents: &[PageContents<'_>],
        summary: &[SummaryLine],
    ) -> Option<SidePanelEvent> {
        let mut event = None;
        let catcher = transform.rect(lay.visible_root);
        ui.interact(id(&["inventory_tabs", "side_catcher"]), catcher, true);

        let bg_sheet = match lay.page {
            ClassicSidePage::Grid => self.classic_ui_config.grid_bg_sheet.as_deref(),
            ClassicSidePage::Stats => self.classic_ui_config.stats_bg_sheet.as_deref(),
        };
        let has_bg = if let Some(sheet_name) = bg_sheet.filter(|s| ui.sheet(s).is_some()) {
            let bg = GridImageLayout { at: [0., 0.], sheet: sheet_name.to_owned(), start_frame: 0, frames: 4, rows: 2 };
            ui.grid_image(&bg, transform, [1.; 4]);
            true
        } else {
            ui.fill(catcher, [0.06, 0.05, 0.04, 0.96]);
            draw_border(ui, catcher, TAB_BORDER);
            let title_rect = transform.rect(CLASSIC_TITLE_RECT);
            ui.fill(title_rect, [0.10, 0.08, 0.06, 0.92]);
            draw_border(ui, title_rect, SUMMARY_BORDER);
            let title_style = Style::new(Face::Exocet, 10., SUMMARY_HEADER_COLOR).align(HAlign::Center, VAlign::Center);
            ui.push_clip(title_rect);
            ui.text(&page.name, &title_style, title_rect);
            ui.pop_clip();
            false
        };

        let tip_off = [0., -3. * transform.scale()];
        let pages_snapshot: Vec<(u8, String)> = self.pages.iter().map(|p| (p.page, p.name.clone())).collect();
        let multi_page = pages_snapshot.len() > 1;
        for (i, (page_id, name)) in pages_snapshot.iter().enumerate() {
            let x = CLASSIC_INNER_X0 + 1. + i as f32 * CLASSIC_TAB_W;
            if x + CLASSIC_TAB_W + CLASSIC_TAB_GAP > CLASSIC_PAGE_GRID_X {
                break;
            }
            let r = transform.rect(LRect { x, y: lay.tab_row_y, w: CLASSIC_TAB_W, h: CLASSIC_TAB_H });
            let on = *page_id == page.page;
            let tab_sheet = classic_tab_icon_sheet(name).filter(|s| ui.sheet(s).is_some());
            if let Some(sheet) = tab_sheet.as_deref() {
                let frames = if on {
                    Frames { normal: 2, pressed: 2, disabled: 2, hovered: 2 }
                } else {
                    Frames { normal: 0, pressed: 1, disabled: 0, hovered: 0 }
                };
                let style = Style::new(Face::Exocet, 9., LABEL_ACTIVE);
                let wid = format!("inventory_tabs.classic_tab.{page_id}");
                let clicked = ui.button(&wid, sheet, frames, [r.x, r.y], "", &style, !on, false, Some("cursor_menu_select_hd")).clicked;
                draw_side_tooltip(ui, id(&["inventory_tabs", "classic_tab_tip", &page_id.to_string()]), r, name, tip_off);
                if clicked && !on && self.select_page(*page_id) {
                    self.summary_scroll = 0.;
                    event = Some(SidePanelEvent::PageSelected(*page_id));
                }
            } else if multi_page {
                let resp = ui.interact(id(&["inventory_tabs", "classic_tab", &page_id.to_string()]), r, true);
                ui.fill(r, if on { TAB_ACTIVE } else if resp.hovered { TAB_HOVER } else { TAB_IDLE });
                draw_border(ui, r, TAB_BORDER);
                let glyph: String = name.chars().take(1).collect();
                let style = Style::new(Face::Exocet, 9., if on { LABEL_ACTIVE } else { LABEL_IDLE }).align(HAlign::Center, VAlign::Center);
                ui.push_clip(r);
                ui.text(&glyph, &style, r);
                ui.pop_clip();
                draw_side_tooltip(ui, id(&["inventory_tabs", "classic_tab_tip", &page_id.to_string()]), r, name, tip_off);
                if resp.clicked && !on && self.select_page(*page_id) {
                    self.summary_scroll = 0.;
                    event = Some(SidePanelEvent::PageSelected(*page_id));
                }
            }
        }

        let page_sheet = self.classic_ui_config.page_sheet.as_deref().filter(|s| ui.sheet(s).is_some());
        let grid_shown = lay.page == ClassicSidePage::Grid;
        let grid_btn_rect = transform.rect(lay.page_grid_btn);
        let grid_clicked = if let Some(sheet) = page_sheet {
            let frames = if grid_shown {
                Frames { normal: 2, pressed: 2, disabled: 2, hovered: 2 }
            } else {
                Frames { normal: 0, pressed: 1, disabled: 0, hovered: 0 }
            };
            let style = Style::new(Face::Exocet, 9., LABEL_ACTIVE);
            ui.button("inventory_tabs.classic_page_grid", sheet, frames, [grid_btn_rect.x, grid_btn_rect.y], "", &style, !grid_shown, false, Some("cursor_menu_select_hd")).clicked
        } else {
            let resp = ui.interact(id(&["inventory_tabs", "classic_page_grid"]), grid_btn_rect, !grid_shown);
            ui.fill(grid_btn_rect, if grid_shown { TAB_ACTIVE } else if resp.hovered { TAB_HOVER } else { TAB_IDLE });
            draw_border(ui, grid_btn_rect, TAB_BORDER);
            let style = Style::new(Face::Exocet, 9., if grid_shown { LABEL_ACTIVE } else { LABEL_IDLE }).align(HAlign::Center, VAlign::Center);
            ui.text("G", &style, grid_btn_rect);
            resp.clicked
        };
        draw_side_tooltip(ui, id(&["inventory_tabs", "classic_page_grid", "tip"]), grid_btn_rect, "Charm grid", tip_off);

        let stats_shown = lay.page == ClassicSidePage::Stats;
        let stats_btn_rect = transform.rect(lay.page_stats_btn);
        let stats_clicked = if let Some(sheet) = page_sheet {
            let frames = if stats_shown {
                Frames { normal: 5, pressed: 5, disabled: 5, hovered: 5 }
            } else {
                Frames { normal: 3, pressed: 4, disabled: 3, hovered: 3 }
            };
            let style = Style::new(Face::Exocet, 9., LABEL_ACTIVE);
            ui.button("inventory_tabs.classic_page_stats", sheet, frames, [stats_btn_rect.x, stats_btn_rect.y], "", &style, !stats_shown, false, Some("cursor_menu_select_hd")).clicked
        } else {
            let resp = ui.interact(id(&["inventory_tabs", "classic_page_stats"]), stats_btn_rect, !stats_shown);
            ui.fill(stats_btn_rect, if stats_shown { TAB_ACTIVE } else if resp.hovered { TAB_HOVER } else { TAB_IDLE });
            draw_border(ui, stats_btn_rect, TAB_BORDER);
            let style = Style::new(Face::Exocet, 9., if stats_shown { LABEL_ACTIVE } else { LABEL_IDLE }).align(HAlign::Center, VAlign::Center);
            ui.text("S", &style, stats_btn_rect);
            resp.clicked
        };
        draw_side_tooltip(ui, id(&["inventory_tabs", "classic_page_stats", "tip"]), stats_btn_rect, "Charm stats", tip_off);

        if grid_clicked && !grid_shown {
            self.classic_page = ClassicSidePage::Grid;
        } else if stats_clicked && !stats_shown {
            self.classic_page = ClassicSidePage::Stats;
        }

        if stats_shown {
            let mode_rect = transform.rect(lay.list_mode_btn);
            let mode_tip = match self.summary_mode {
                SummaryMode::All => "Show bonuses by item",
                SummaryMode::ByItem => "Show all summed bonuses",
            };
            let mode_clicked = if let Some(sheet) = self.classic_ui_config.list_mode_sheet.as_deref().filter(|s| ui.sheet(s).is_some()) {
                let f0 = match self.summary_mode {
                    SummaryMode::All => 0,
                    SummaryMode::ByItem => 2,
                };
                let frames = Frames { normal: f0, pressed: f0 + 1, disabled: f0, hovered: f0 };
                let style = Style::new(Face::Exocet, 9., LABEL_ACTIVE);
                ui.button("inventory_tabs.classic_list_mode", sheet, frames, [mode_rect.x, mode_rect.y], "", &style, true, false, Some("cursor_menu_select_hd")).clicked
            } else {
                let resp = ui.interact(id(&["inventory_tabs", "classic_list_mode"]), mode_rect, true);
                ui.fill(mode_rect, if resp.hovered { TAB_HOVER } else { TAB_IDLE });
                draw_border(ui, mode_rect, TAB_BORDER);
                let label = match self.summary_mode {
                    SummaryMode::All => "A",
                    SummaryMode::ByItem => "I",
                };
                ui.text(label, &Style::new(Face::Exocet, 9., LABEL_ACTIVE).align(HAlign::Center, VAlign::Center), mode_rect);
                resp.clicked
            };
            draw_side_tooltip(ui, id(&["inventory_tabs", "classic_list_mode", "tip"]), mode_rect, mode_tip, tip_off);
            if mode_clicked {
                self.summary_mode = self.summary_mode.toggled();
                self.summary_scroll = 0.;
                event = Some(SidePanelEvent::SummaryMode(self.summary_mode));
            }
        }

        let close_rect = transform.rect(lay.close_btn);
        let close_clicked = if let Some(sheet) = self.classic_ui_config.close_sheet.as_deref().filter(|s| ui.sheet(s).is_some()) {
            let frames = Frames {
                normal: CLASSIC_CLOSE_NORMAL_FRAME,
                pressed: CLASSIC_CLOSE_PRESSED_FRAME,
                disabled: CLASSIC_CLOSE_NORMAL_FRAME,
                hovered: CLASSIC_CLOSE_NORMAL_FRAME,
            };
            let style = Style::new(Face::Exocet, 10., LABEL_ACTIVE);
            ui.button("inventory_tabs.side_close", sheet, frames, [close_rect.x, close_rect.y], "", &style, true, false, Some("cursor_close_window_hd")).clicked
        } else {
            let resp = ui.interact(id(&["inventory_tabs", "side_close"]), close_rect, true);
            ui.fill(close_rect, if resp.hovered { TAB_HOVER } else { TAB_IDLE });
            draw_border(ui, close_rect, TAB_BORDER);
            ui.text("X", &Style::new(Face::Exocet, 11., LABEL_ACTIVE).align(HAlign::Center, VAlign::Center), close_rect);
            resp.clicked
        };
        draw_side_tooltip(ui, id(&["inventory_tabs", "side_close", "tip"]), close_rect, "Close", tip_off);
        if close_clicked {
            self.set_side_panel_open(false);
            return Some(SidePanelEvent::Close);
        }

        match lay.page {
            ClassicSidePage::Grid => {
                let grid_layout = GridLayout {
                    origin: [lay.grid.x, lay.grid.y],
                    cells: [vis.cols, vis.rows],
                    cell: [lay.cell, lay.cell],
                    scale: lay.cell / CLASSIC_CELL,
                    gem_socket: None,
                };
                let screen = ScreenGrid::new(&grid_layout, transform, [vis.cols, vis.rows]);
                let bounds = screen.bounds();
                if !has_bg {
                    ui.fill(bounds, PAGE_BACKDROP);
                    draw_grid_lines(ui, &screen, bounds, [vis.cols, vis.rows]);
                }
                let grid_id = id(&["inventory_tabs", "side_grid", &page.page.to_string()]);
                let resp = ui.interact(grid_id, bounds, true);
                let hovered_cell = if resp.hovered { screen.hit(ui.input.cursor) } else { None };
                ui.push_clip(bounds);
                if let Some((x, y)) = hovered_cell {
                    ui.fill(screen.area(x, y, [1, 1]), CELL_HOVER);
                }
                if let Some(page_contents) = contents.iter().find(|c| c.page == page.page) {
                    for item in page_contents.items {
                        let Location::Bag { column, row } = item.location else { continue };
                        if column < vis.col || row < vis.row {
                            continue;
                        }
                        let (lx, ly) = (column - vis.col, row - vis.row);
                        if !screen.fits(lx, ly, item.size) {
                            continue;
                        }
                        let area = screen.area(lx, ly, item.size);
                        if let Some(fill) = page_contents.stored_fill {
                            ui.fill(area, fill);
                        }
                        draw_classic_side_item(ui, item, area, page_contents.visual(item.id));
                        if !ui.pointer_blocked() && area.contains(ui.input.cursor) {
                            self.hovered_side_item = Some((page.page, item.id, area));
                        }
                    }
                }
                ui.pop_clip();
                if resp.clicked
                    && let Some((lx, ly)) = screen.hit(ui.input.cursor)
                {
                    event = Some(SidePanelEvent::Cell(PageClick { page: page.page, x: lx + vis.col, y: ly + vis.row }));
                }
            }
            ClassicSidePage::Stats => {
                let box_rect = transform.rect(lay.stats_box);
                let mut text_area = transform.rect(lay.stats_text);
                if !has_bg {
                    ui.fill(box_rect, SUMMARY_BG);
                    draw_border(ui, box_rect, SUMMARY_BORDER);
                }
                let fallback_empty = [SummaryLine { text: self.ui_config.empty_summary.clone(), kind: SummaryLineKind::Muted }];
                let lines: &[SummaryLine] = if summary.is_empty() { &fallback_empty } else { summary };
                let line_h = ui.px(CLASSIC_LINE_H).max(1.);
                let visible_rows = lay.stats_lines as f32;
                let max_scroll = (lines.len() as f32 - visible_rows).max(0.);
                if !ui.pointer_blocked() && box_rect.contains(ui.input.cursor) && ui.input.wheel != 0 && max_scroll > 0. {
                    self.summary_scroll = (self.summary_scroll - ui.input.wheel as f32 * 2.).clamp(0., max_scroll);
                    ui.consumed = true;
                } else {
                    self.summary_scroll = self.summary_scroll.clamp(0., max_scroll);
                }
                let bar_w = ui.px(6.).max(4.);
                if max_scroll > 0. {
                    text_area.w = (text_area.w - bar_w - ui.px(3.)).max(1.);
                }
                let first_line = self.summary_scroll.floor() as usize;
                let show_count = lay.stats_lines.min(lines.len().saturating_sub(first_line));
                ui.push_clip(text_area);
                for (slot, line) in lines[first_line..first_line + show_count].iter().enumerate() {
                    let y = text_area.y + slot as f32 * line_h;
                    let color = match line.kind {
                        SummaryLineKind::Header => SUMMARY_HEADER_COLOR,
                        SummaryLineKind::Stat => SUMMARY_STAT_COLOR,
                        SummaryLineKind::Muted => SUMMARY_MUTED_COLOR,
                    };
                    let text: Cow<'_, str> = if line.text.starts_with('@') {
                        Cow::Owned(ui.assets.text(&line.text))
                    } else {
                        Cow::Borrowed(line.text.as_str())
                    };
                    let style = Style::new(Face::Formal, CLASSIC_SUMMARY_POINTS, color).align(HAlign::Left, VAlign::Center);
                    ui.text(&text, &style, Rect::new(text_area.x, y, text_area.w, line_h));
                }
                ui.pop_clip();
                if max_scroll > 0. {
                    let track = Rect::new(text_area.right() + ui.px(2.), text_area.y, bar_w, text_area.h);
                    ui.fill(track, SUMMARY_TRACK_COLOR);
                    let thumb_h = (track.h * (visible_rows / lines.len() as f32)).clamp(ui.px(12.), track.h);
                    let thumb_y = track.y + (track.h - thumb_h) * (self.summary_scroll / max_scroll);
                    ui.fill(Rect::new(track.x, thumb_y, track.w, thumb_h), SUMMARY_THUMB_COLOR);
                }
            }
        }
        event
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_side_panel_local(
        &mut self,
        ui: &mut Ui<'_>,
        page: &ExtraPageLayout,
        vis: CellRect,
        lay: &SidePanelLayout,
        transform: PanelTransform,
        contents: &[PageContents<'_>],
        summary: &[SummaryLine],
    ) -> Option<SidePanelEvent> {
        let mut event = None;
        let catcher = transform.rect(LRect { x: 0., y: 0., w: lay.root.w, h: lay.root.h });
        ui.interact(id(&["inventory_tabs", "side_catcher"]), catcher, true);

        if let Some(bg) = ui.sheet(SIDE_PANEL_BG_SHEET) {
            let p = transform.point([0., 0.]);
            ui.image_in(&bg, 0, Rect::new(p[0], p[1], ui.px(bg.frame_w as f32), ui.px(bg.h as f32)), [1.; 4]);
        } else {
            ui.fill(catcher, [0.06, 0.05, 0.04, 0.96]);
            draw_border(ui, catcher, TAB_BORDER);
        }
        let hinge_sheet_val = ui.assets.var("LeftHingeSprite");
        if let Some(hinge_sheet) = hinge_sheet_val.as_str() {
            let hinge_rect = jsonc::rect_of(Some(&ui.assets.var("LeftHingeRect")));
            let p = transform.point([hinge_rect.x, hinge_rect.y]);
            ui.image(hinge_sheet, 0, p, [1.; 4]);
        }
        let title_raw = jsonc::rect_of(Some(&ui.assets.var("InGamePanelTitleRect")));
        let title_lrect = if title_raw.w > 0. && title_raw.h > 0. { title_raw } else { DEFAULT_TITLE_RECT };
        let title_style_val = ui.assets.var("StyleTitleBlock");
        let title_style = if title_style_val.is_object() {
            style_of(&title_style_val)
        } else {
            Style::new(Face::Exocet, 36., SUMMARY_HEADER_COLOR).align(HAlign::Center, VAlign::Center)
        };
        ui.text(&page.name, &title_style, transform.rect(title_lrect));

        let close_at = transform.point(SIDE_CLOSE_AT);
        let close_clicked = if ui.sheet(SIDE_PANEL_CLOSE_SHEET).is_some() {
            let style = Style::new(Face::Exocet, 22., LABEL_ACTIVE);
            ui.button("inventory_tabs.side_close", SIDE_PANEL_CLOSE_SHEET, Frames::default(), close_at, "", &style, true, false, Some("cursor_close_window_hd")).clicked
        } else {
            let r = transform.rect(LRect { x: SIDE_CLOSE_AT[0], y: SIDE_CLOSE_AT[1], w: 64., h: 64. });
            let resp = ui.interact(id(&["inventory_tabs", "side_close"]), r, true);
            ui.fill(r, if resp.hovered { TAB_HOVER } else { TAB_IDLE });
            draw_border(ui, r, TAB_BORDER);
            ui.text("X", &Style::new(Face::Exocet, 24., LABEL_ACTIVE).align(HAlign::Center, VAlign::Center), r);
            resp.clicked
        };
        if close_clicked {
            self.set_side_panel_open(false);
            return Some(SidePanelEvent::Close);
        }

        // Multi-page tab bar only when more than one extra page is registered.
        if lay.tab_rows > 0 {
            let pages_snapshot: Vec<(u8, String)> = self.pages.iter().map(|p| (p.page, p.name.clone())).collect();
            for (i, (page_id, name)) in pages_snapshot.iter().enumerate() {
                let x = SIDE_INNER_X - 7. + (i % SIDE_TABS_PER_ROW) as f32 * SIDE_TAB_W;
                let y = SIDE_TAB_Y + (i / SIDE_TABS_PER_ROW) as f32 * SIDE_TAB_H;
                let r = transform.rect(LRect { x, y, w: SIDE_TAB_W, h: SIDE_TAB_H });
                let on = *page_id == page.page;
                let resp = ui.interact(id(&["inventory_tabs", "side_tab", &page_id.to_string()]), r, true);
                if let Some(sheet) = ui.sheet(SIDE_PANEL_TABS_SHEET) {
                    ui.image_in(&sheet, if on { 1 } else { 0 }, r, [1.; 4]);
                } else {
                    ui.fill(r, if on { TAB_ACTIVE } else if resp.hovered { TAB_HOVER } else { TAB_IDLE });
                    draw_border(ui, r, TAB_BORDER);
                }
                let style = Style::new(Face::Exocet, LABEL_POINTS, if on { LABEL_ACTIVE } else { LABEL_IDLE }).align(HAlign::Center, VAlign::Center);
                ui.push_clip(r);
                ui.text(name, &style, r);
                ui.pop_clip();
                if resp.clicked && !on && self.select_page(*page_id) {
                    self.summary_scroll = 0.;
                    event = Some(SidePanelEvent::PageSelected(*page_id));
                }
            }
        }

        // Top band: scrollable summary well + All / By Item toggle button.
        if lay.summary_band.h > 0. {
            let band = transform.rect(lay.summary_band);
            ui.fill(band, SUMMARY_BG);
            draw_border(ui, band, SUMMARY_BORDER);

            let mode_rect = transform.rect(lay.list_mode);
            let mode_tip = match self.summary_mode {
                SummaryMode::All => "Show bonuses by item",
                SummaryMode::ByItem => "Show all summed bonuses",
            };
            let mode_clicked = if let Some(sheet) = self.ui_config.list_mode_sheet.as_deref().filter(|s| ui.sheet(s).is_some()) {
                let f0 = match self.summary_mode {
                    SummaryMode::All => 0,
                    SummaryMode::ByItem => 4,
                };
                let frames = Frames { normal: f0, hovered: f0 + 1, pressed: f0 + 2, disabled: f0 + 3 };
                let style = Style::new(Face::Exocet, 18., LABEL_ACTIVE);
                ui.button("inventory_tabs.list_mode", sheet, frames, [mode_rect.x, mode_rect.y], "", &style, true, false, Some("cursor_menu_select_hd")).clicked
            } else {
                let resp = ui.interact(id(&["inventory_tabs", "list_mode"]), mode_rect, true);
                ui.fill(mode_rect, if resp.hovered { TAB_HOVER } else { TAB_IDLE });
                draw_border(ui, mode_rect, TAB_BORDER);
                let label = match self.summary_mode {
                    SummaryMode::All => "All",
                    SummaryMode::ByItem => "Item",
                };
                ui.text(label, &Style::new(Face::Exocet, 16., LABEL_ACTIVE).align(HAlign::Center, VAlign::Center), mode_rect);
                resp.clicked
            };
            let tip = crate::options::tip_style(ui, &serde_json::Value::Null);
            let scale = ui.mode.scale_for(ui.h);
            let panel_scale = std::mem::replace(&mut ui.scale, scale);
            ui.tooltip(id(&["inventory_tabs", "list_mode", "tooltip"]), mode_rect, mode_tip, &tip);
            ui.scale = panel_scale;
            if mode_clicked {
                self.summary_mode = self.summary_mode.toggled();
                self.summary_scroll = 0.;
                event = Some(SidePanelEvent::SummaryMode(self.summary_mode));
            }

            let pad = ui.px(SUMMARY_PAD);
            let line_h = ui.px(SUMMARY_LINE_H).max(1.);
            let bar_w = ui.px(SUMMARY_SCROLLBAR_W).max(4.);
            let toggle_reserve = (mode_rect.w + pad * 0.5).max(bar_w + pad);
            let text_area = Rect::new(band.x + pad, band.y + pad, (band.w - pad - toggle_reserve).max(1.), (band.h - 2. * pad).max(1.));
            let fallback_empty = [SummaryLine { text: self.ui_config.empty_summary.clone(), kind: SummaryLineKind::Muted }];
            let lines: &[SummaryLine] = if summary.is_empty() { &fallback_empty } else { summary };
            let visible_rows = (text_area.h / line_h).floor().max(1.);
            let max_scroll = (lines.len() as f32 - visible_rows).max(0.);
            if !ui.pointer_blocked() && band.contains(ui.input.cursor) && ui.input.wheel != 0 && max_scroll > 0. {
                self.summary_scroll = (self.summary_scroll - ui.input.wheel as f32 * 2.).clamp(0., max_scroll);
                ui.consumed = true;
            } else {
                self.summary_scroll = self.summary_scroll.clamp(0., max_scroll);
            }
            let first_line = self.summary_scroll.floor() as usize;
            let show_count = (visible_rows.ceil() as usize + 1).min(lines.len().saturating_sub(first_line));
            ui.push_clip(text_area);
            for (slot, line) in lines[first_line..first_line + show_count].iter().enumerate() {
                let y = text_area.y + slot as f32 * line_h;
                let color = match line.kind {
                    SummaryLineKind::Header => SUMMARY_HEADER_COLOR,
                    SummaryLineKind::Stat => SUMMARY_STAT_COLOR,
                    SummaryLineKind::Muted => SUMMARY_MUTED_COLOR,
                };
                let style = Style::new(Face::Formal, SUMMARY_POINTS, color).align(HAlign::Left, VAlign::Center);
                ui.text(&line.text, &style, Rect::new(text_area.x, y, text_area.w, line_h));
            }
            ui.pop_clip();
            if max_scroll > 0. {
                let track_top = mode_rect.bottom() + ui.px(8.);
                let track_h = (band.bottom() - pad - track_top).max(1.);
                let track = Rect::new(band.right() - pad * 0.5 - bar_w, track_top, bar_w, track_h);
                ui.fill(track, SUMMARY_TRACK_COLOR);
                let thumb_h = (track.h * (visible_rows / lines.len() as f32)).clamp(ui.px(20.), track.h);
                let thumb_y = track.y + (track.h - thumb_h) * (self.summary_scroll / max_scroll);
                ui.fill(Rect::new(track.x, thumb_y, track.w, thumb_h), SUMMARY_THUMB_COLOR);
            }
        }

        // Bottom band: extra-page grid (stockgrid backdrop if mounted, else dark cells + lines).
        let grid_layout = GridLayout {
            origin: [lay.grid.x, lay.grid.y],
            cells: [vis.cols, vis.rows],
            cell: [lay.cell, lay.cell],
            scale: lay.cell / SIDE_STOCK_CELL,
            gem_socket: None,
        };
        let screen = ScreenGrid::new(&grid_layout, transform, [vis.cols, vis.rows]);
        let bounds = screen.bounds();
        let frame_rect = transform.rect(LRect {
            x: lay.grid.x - lay.frame,
            y: lay.grid.y - lay.frame,
            w: lay.grid.w + 2. * lay.frame,
            h: lay.grid.h + 2. * lay.frame,
        });
        if let Some(sheet) = self.ui_config.grid_backdrop_sheet.as_deref().and_then(|s| ui.sheet(s)) {
            draw_stock_grid_backdrop(ui, &sheet, frame_rect, bounds, vis.cols, vis.rows);
        } else {
            ui.fill(frame_rect, PAGE_BACKDROP);
            draw_border(ui, frame_rect, TAB_BORDER);
            draw_grid_lines(ui, &screen, bounds, [vis.cols, vis.rows]);
        }

        let grid_id = id(&["inventory_tabs", "side_grid", &page.page.to_string()]);
        let resp = ui.interact(grid_id, bounds, true);
        let hovered_cell = if resp.hovered { screen.hit(ui.input.cursor) } else { None };
        ui.push_clip(bounds);
        if let Some((x, y)) = hovered_cell {
            ui.fill(screen.area(x, y, [1, 1]), CELL_HOVER);
        }
        if let Some(page_contents) = contents.iter().find(|c| c.page == page.page) {
            for item in page_contents.items {
                let Location::Bag { column, row } = item.location else { continue };
                if column < vis.col || row < vis.row {
                    continue;
                }
                let (lx, ly) = (column - vis.col, row - vis.row);
                if !screen.fits(lx, ly, item.size) {
                    continue;
                }
                let area = screen.area(lx, ly, item.size);
                if let Some(fill) = page_contents.stored_fill {
                    ui.fill(area, fill);
                }
                draw_item_scaled(ui, item, area, false, page_contents.visual(item.id), grid_layout.scale);
                if !ui.pointer_blocked() && area.contains(ui.input.cursor) {
                    self.hovered_side_item = Some((page.page, item.id, area));
                }
            }
        }
        ui.pop_clip();
        if resp.clicked
            && let Some((lx, ly)) = screen.hit(ui.input.cursor)
        {
            event = Some(SidePanelEvent::Cell(PageClick { page: page.page, x: lx + vis.col, y: ly + vis.row }));
        }
        event
    }

    pub fn pages(&self) -> &[ExtraPageLayout] {
        &self.pages
    }

    pub fn page(&self, page: u8) -> Option<&ExtraPageLayout> {
        self.pages.iter().find(|p| p.page == page)
    }

    /// The tabs in strip order: the backpack, then the pages.
    pub fn tabs(&self) -> impl Iterator<Item = Tab> + '_ {
        std::iter::once(Tab::Backpack).chain(self.pages.iter().map(|p| Tab::Page(p.page)))
    }

    pub fn has_tab(&self, tab: Tab) -> bool {
        match tab {
            Tab::Backpack => true,
            Tab::Page(page) => self.page(page).is_some(),
        }
    }

    pub fn active(&self) -> Tab {
        self.active
    }

    /// The active extra page; none while the backpack is active.
    pub fn active_page(&self) -> Option<&ExtraPageLayout> {
        match self.active {
            Tab::Backpack => None,
            Tab::Page(page) => self.page(page),
        }
    }

    /// Makes `tab` active; false (nothing changes) for a page that is not in the strip.
    pub fn select(&mut self, tab: Tab) -> bool {
        let known = self.has_tab(tab);
        if known {
            self.active = tab;
        }
        known
    }

    /// Makes extra page `page` active; false (nothing changes) for an unknown page.
    pub fn select_page(&mut self, page: u8) -> bool {
        self.select(Tab::Page(page))
    }

    pub fn select_backpack(&mut self) {
        self.active = Tab::Backpack;
    }

    fn label(&self, tab: Tab) -> &str {
        match tab {
            Tab::Backpack => &self.backpack_label,
            Tab::Page(page) => self.page(page).map_or("", |p| p.name.as_str()),
        }
    }

    /// Screen rect of every tab in strip order for an output of `extent` pixels (empty when the strip has no width).
    /// The strip sits in the gold row right-aligned to the grid, else below the grid or the tallest lease; the equipment frames stay uncovered.
    pub fn tab_rects(&self, layout: &InventoryLayout, extent: [f32; 2]) -> Vec<(Tab, Rect)> {
        let grid = &layout.grid;
        let count = self.pages.len() + 1;
        let m = &self.metrics;
        let right = grid.origin[0] + f32::from(grid.cells[0]) * grid.cell[0];
        let (left, y) = match &layout.gold_amount {
            Some(gold) => (gold.rect.x + gold.rect.w + m.spacing, gold.rect.y + (gold.rect.h - m.height) * 0.5),
            None => {
                let rows = self.pages.iter().map(|p| p.visible().rows).fold(grid.cells[1], u8::max);
                (grid.origin[0], grid.origin[1] + f32::from(rows) * grid.cell[1] + m.gap)
            }
        };
        let width = (((right - left) - m.spacing * (count - 1) as f32) / count as f32).min(m.max_width);
        if !(width > 0. && m.height > 0.) {
            return Vec::new();
        }
        let start = if layout.gold_amount.is_some() { right - (width * count as f32 + m.spacing * (count - 1) as f32) } else { left };
        let transform = layout.transform(extent);
        self.tabs()
            .enumerate()
            .map(|(i, tab)| {
                let x = start + i as f32 * (width + m.spacing);
                (tab, transform.rect(LRect { x, y, w: width, h: m.height }))
            })
            .collect()
    }

    /// The tab under `cursor` (output pixels).
    pub fn tab_at(&self, layout: &InventoryLayout, extent: [f32; 2], cursor: [f32; 2]) -> Option<Tab> {
        self.tab_rects(layout, extent).into_iter().find(|(_, rect)| rect.contains(cursor)).map(|(tab, _)| tab)
    }

    /// Activates the tab under `cursor` and returns it; none (nothing changes) when the cursor is on no tab.
    pub fn click_tab(&mut self, layout: &InventoryLayout, extent: [f32; 2], cursor: [f32; 2]) -> Option<Tab> {
        let tab = self.tab_at(layout, extent, cursor)?;
        self.select(tab).then_some(tab)
    }

    /// Screen rect of the active page's grid; none while the backpack is active or the page has no cells.
    pub fn page_bounds(&self, layout: &InventoryLayout, extent: [f32; 2]) -> Option<Rect> {
        Some(PageGrid::new(layout, extent, self.active_page()?)?.screen().bounds())
    }

    /// Screen rect of cell `x`, `y` of the active page; none outside the page.
    pub fn cell_rect(&self, layout: &InventoryLayout, extent: [f32; 2], x: u8, y: u8) -> Option<Rect> {
        let grid = PageGrid::new(layout, extent, self.active_page()?)?;
        grid.fits(x, y, [1, 1]).then(|| grid.area(x, y, [1, 1]))
    }

    /// The cell of the active page under `cursor`; none outside its grid and while the backpack is active.
    pub fn click_at(&self, layout: &InventoryLayout, extent: [f32; 2], cursor: [f32; 2]) -> Option<PageClick> {
        let page = self.active_page()?;
        let grid = PageGrid::new(layout, extent, page)?;
        let (x, y) = grid.hit(cursor)?;
        Some(PageClick { page: page.page, x, y })
    }

    /// Draws the strip and the active extra page (charm tint, items) and reports tab and cell clicks (press and release); the backpack is not drawn.
    pub fn draw(&mut self, ui: &mut Ui<'_>, layout: &InventoryLayout, contents: &[PageContents<'_>]) -> Option<TabsEvent> {
        let extent = [ui.w, ui.h];
        let transform = layout.transform(extent);
        transform.paint(ui, |ui| self.draw_local(ui, layout, extent, contents))
    }

    fn draw_local(&mut self, ui: &mut Ui<'_>, layout: &InventoryLayout, extent: [f32; 2], contents: &[PageContents<'_>]) -> Option<TabsEvent> {
        let mut event = None;
        let mut clicked = None;
        for (tab, rect) in self.tab_rects(layout, extent) {
            let key = match tab {
                Tab::Backpack => "backpack".to_string(),
                Tab::Page(page) => page.to_string(),
            };
            let resp = ui.interact(id(&["inventory_tabs", "tab", &key]), rect, true);
            draw_tab(ui, rect, self.label(tab), tab == self.active, resp.hovered);
            if resp.clicked {
                clicked = Some(tab);
            }
        }
        if let Some(tab) = clicked {
            if tab != self.active && self.select(tab) {
                event = Some(TabsEvent::TabSelected(tab));
            }
        }
        let page = self.active_page();
        let Some((page, grid)) = page.and_then(|p| Some((p, PageGrid::new(layout, extent, p)?))) else {
            return event;
        };
        let screen = grid.screen();
        let bounds = screen.bounds();
        let cells = [grid.visible.cols, grid.visible.rows];
        if !grid.painted(layout) {
            ui.fill(bounds, PAGE_BACKDROP);
            for charm in &page.charm_rects {
                let (col, row) = (charm.col.min(page.cols), charm.row.min(page.rows));
                let size = [charm.cols.min(page.cols - col), charm.rows.min(page.rows - row)];
                if size[0] > 0 && size[1] > 0 && grid.fits(col, row, size) {
                    ui.fill(grid.area(col, row, size), CHARM_TINT);
                }
            }
            draw_grid_lines(ui, &screen, bounds, cells);
        }
        ui.push_clip(bounds);
        let resp = ui.interact(id(&["inventory_tabs", "grid", &page.page.to_string()]), bounds, true);
        if resp.hovered {
            if let Some((x, y)) = grid.hit(ui.input.cursor) {
                ui.fill(grid.area(x, y, [1, 1]), CELL_HOVER);
            }
        }
        if let Some(page_contents) = contents.iter().find(|c| c.page == page.page) {
            for item in page_contents.items {
                let Location::Bag { column, row } = item.location else { continue };
                if !grid.fits(column, row, item.size) {
                    continue;
                }
                let area = grid.area(column, row, item.size);
                if let Some(fill) = page_contents.stored_fill {
                    ui.fill(area, fill);
                }
                ui.scaled(layout.grid.scale, |ui| draw_item_styled(ui, item, area, false, page_contents.visual(item.id)));
            }
        }
        ui.pop_clip();
        if resp.clicked {
            if let Some((x, y)) = grid.hit(ui.input.cursor) {
                event = Some(TabsEvent::Cell(PageClick { page: page.page, x, y }));
            }
        }
        event
    }
}

struct ResolvedToggle {
    at: [f32; 2],
    size: [f32; 2],
    sheet: Option<String>,
    frames: Frames,
    tooltip: Option<String>,
    tooltip_offset: [f32; 2],
}

fn classic_tab_icon_sheet(name: &str) -> Option<String> {
    let trimmed = name.trim();
    (!trimmed.is_empty()).then(|| format!("PANEL\\invtabs_tab_{}", trimmed.to_ascii_lowercase()))
}

fn layout_classic_toggle(assets: &Assets, layout: &InventoryLayout) -> Option<ResolvedToggle> {
    let btn = layout.inv_tabs_button.as_ref()?;
    let f = &btn.fields;
    let r = jsonc::rect_of(f.get("rect"));
    let at = if f.get("rect").is_some() { btn.at } else { CLASSIC_TOGGLE_AT };
    let size = if r.w > 0. && r.h > 0. { [r.w, r.h] } else { CLASSIC_TOGGLE_SIZE };
    let sheet = (!btn.sheet.is_empty()).then(|| btn.sheet.clone());
    let normal = jsonc::num(f.get("normalFrame")).unwrap_or(0.).max(0.) as u32;
    let pressed = jsonc::num(f.get("pressedFrame")).unwrap_or((normal + 1) as f32).max(0.) as u32;
    let hovered = jsonc::num(f.get("hoveredFrame")).map(|v| v.max(0.) as u32).unwrap_or(normal);
    let disabled = jsonc::num(f.get("disabledFrame")).map(|v| v.max(0.) as u32).unwrap_or(normal);
    let tooltip = (!btn.tooltip.is_empty()).then(|| assets.text(&btn.tooltip)).filter(|s| !s.is_empty());
    let tooltip_offset = f.get("tooltipOffset").map(|v| jsonc::xy_of(Some(v))).unwrap_or([0., -3.]);
    Some(ResolvedToggle {
        at,
        size,
        sheet,
        frames: Frames { normal, pressed, disabled, hovered },
        tooltip,
        tooltip_offset,
    })
}

fn draw_side_tooltip(ui: &mut Ui<'_>, wid: crate::ui::Id, rect: Rect, text: &str, offset_px: [f32; 2]) {
    let tip = crate::options::tip_style(ui, &serde_json::Value::Null);
    let scale = ui.mode.scale_for(ui.h);
    let panel_scale = std::mem::replace(&mut ui.scale, scale);
    ui.tooltip_offset(wid, rect, text, &tip, offset_px);
    ui.scale = panel_scale;
}

fn draw_classic_side_item(ui: &mut Ui<'_>, item: &Item<'_>, area: Rect, visual: ItemVisual) {
    let alpha = if visual.ethereal { ethereal_icon_alpha(ui.assets) } else { 1.0 };
    let tint = [1., 1., 1., alpha];
    if let Some(sheet) = item.icon.and_then(|path| crate::inventory::resolve_item_icon(ui, path)) {
        let (fw, fh) = sheet.frame_size(0);
        let (mut w, mut h) = (ui.px(fw as f32), ui.px(fh as f32));
        if w > 0. && h > 0. {
            let fit = (area.w / w).min(area.h / h).min(1.0);
            w *= fit;
            h *= fit;
        }
        let dst = Rect::new(area.x + (area.w - w) * 0.5, area.y + (area.h - h) * 0.5, w, h);
        ui.image_in(&sheet, 0, dst, tint);
    } else {
        let mut color = crate::style::WHITE;
        color[3] *= alpha;
        let style = Style::new(Face::Formal, 8., color).align(HAlign::Center, VAlign::Center);
        ui.push_clip(area);
        ui.text(item.label, &style, area);
        ui.pop_clip();
    }
    if let Some(quantity) = visual.quantity {
        let label = quantity.to_string();
        let mut style = Style::new(Face::Formal, 8., [1., 1., 1., 1.]).align(HAlign::Right, VAlign::Bottom);
        style.shadow = Some(([0., 0., 0., 220. / 255.], [1., 1.]));
        let inset = ui.px(1.);
        let badge = Rect::new(area.x, area.y, (area.w - inset).max(0.), (area.h - inset).max(0.));
        ui.push_clip(area);
        ui.text(&label, &style, badge);
        ui.pop_clip();
    }
}

fn draw_tab(ui: &mut Ui<'_>, rect: Rect, label: &str, active: bool, hovered: bool) {
    ui.fill(rect, if active { TAB_ACTIVE } else if hovered { TAB_HOVER } else { TAB_IDLE });
    draw_border(ui, rect, TAB_BORDER);
    let style = Style::new(Face::Exocet, LABEL_POINTS, if active { LABEL_ACTIVE } else { LABEL_IDLE }).align(HAlign::Center, VAlign::Center);
    ui.push_clip(rect);
    ui.text(label, &style, rect);
    ui.pop_clip();
}

fn draw_border(ui: &mut Ui<'_>, rect: Rect, color: [f32; 4]) {
    let t = ui.px(if ui.mode.is_classic() { 1. } else { 2. }).max(1.).min(rect.w * 0.5).min(rect.h * 0.5);
    ui.fill(Rect::new(rect.x, rect.y, rect.w, t), color);
    ui.fill(Rect::new(rect.x, rect.bottom() - t, rect.w, t), color);
    ui.fill(Rect::new(rect.x, rect.y + t, t, rect.h - 2. * t), color);
    ui.fill(Rect::new(rect.right() - t, rect.y + t, t, rect.h - 2. * t), color);
}

fn draw_stock_grid_backdrop(ui: &mut Ui<'_>, sheet: &SheetRef, frame_rect: Rect, grid_rect: Rect, cols: u8, rows: u8) {
    let stock_full = SIDE_STOCK_CELLS as u32 * SIDE_STOCK_CELL as u32 + 2 * SIDE_STOCK_FRAME as u32;
    if sheet.frame_w != stock_full || sheet.h != stock_full || cols == 0 || rows == 0 {
        ui.image_in(sheet, 0, frame_rect, [1.; 4]);
        return;
    }
    let f = SIDE_STOCK_FRAME;
    let c = SIDE_STOCK_CELL;
    let full = stock_full as f32;
    // Fast path for the common 10 x N grid (e.g. 10 x 6): preserves top and bottom stock borders in 1-2 quads.
    if usize::from(cols) == SIDE_STOCK_CELLS && usize::from(rows) <= SIDE_STOCK_CELLS {
        if usize::from(rows) == SIDE_STOCK_CELLS {
            ui.image_in(sheet, 0, frame_rect, [1.; 4]);
            return;
        }
        let split_y = grid_rect.y + grid_rect.h * (f32::from(rows - 1) / f32::from(rows));
        let top_src_h = f + f32::from(rows - 1) * c;
        ui.image_part(sheet, 0, [0., 0., full, top_src_h], Rect::new(frame_rect.x, frame_rect.y, frame_rect.w, split_y - frame_rect.y), [1.; 4]);
        let bot_src_y = f + (SIDE_STOCK_CELLS - 1) as f32 * c;
        ui.image_part(sheet, 0, [0., bot_src_y, full, c + f], Rect::new(frame_rect.x, split_y, frame_rect.w, frame_rect.bottom() - split_y), [1.; 4]);
        return;
    }
    // General re-tiling: map edges from stock edges and cells from matching first / inner / last stock cells.
    let cell_src = |index: u8, count: u8| -> f32 {
        let s = if index == 0 {
            0
        } else if index + 1 == count {
            SIDE_STOCK_CELLS - 1
        } else {
            1 + (usize::from(index) - 1) % (SIDE_STOCK_CELLS - 2)
        };
        f + s as f32 * c
    };
    let cw = grid_rect.w / f32::from(cols);
    let ch = grid_rect.h / f32::from(rows);
    let lf = grid_rect.x - frame_rect.x;
    let rf = frame_rect.right() - grid_rect.right();
    let tf = grid_rect.y - frame_rect.y;
    let bf = frame_rect.bottom() - grid_rect.bottom();
    // Corners
    ui.image_part(sheet, 0, [0., 0., f, f], Rect::new(frame_rect.x, frame_rect.y, lf, tf), [1.; 4]);
    ui.image_part(sheet, 0, [full - f, 0., f, f], Rect::new(grid_rect.right(), frame_rect.y, rf, tf), [1.; 4]);
    ui.image_part(sheet, 0, [0., full - f, f, f], Rect::new(frame_rect.x, grid_rect.bottom(), lf, bf), [1.; 4]);
    ui.image_part(sheet, 0, [full - f, full - f, f, f], Rect::new(grid_rect.right(), grid_rect.bottom(), rf, bf), [1.; 4]);
    // Top / bottom borders
    for col in 0..cols {
        let sx = cell_src(col, cols);
        let dx = grid_rect.x + f32::from(col) * cw;
        ui.image_part(sheet, 0, [sx, 0., c, f], Rect::new(dx, frame_rect.y, cw, tf), [1.; 4]);
        ui.image_part(sheet, 0, [sx, full - f, c, f], Rect::new(dx, grid_rect.bottom(), cw, bf), [1.; 4]);
    }
    // Left / right borders and interior cells
    for row in 0..rows {
        let sy = cell_src(row, rows);
        let dy = grid_rect.y + f32::from(row) * ch;
        ui.image_part(sheet, 0, [0., sy, f, c], Rect::new(frame_rect.x, dy, lf, ch), [1.; 4]);
        ui.image_part(sheet, 0, [full - f, sy, f, c], Rect::new(grid_rect.right(), dy, rf, ch), [1.; 4]);
        for col in 0..cols {
            let sx = cell_src(col, cols);
            let dx = grid_rect.x + f32::from(col) * cw;
            ui.image_part(sheet, 0, [sx, sy, c, c], Rect::new(dx, dy, cw, ch), [1.; 4]);
        }
    }
}

fn draw_grid_lines(ui: &mut Ui<'_>, screen: &ScreenGrid<'_>, bounds: Rect, cells: [u8; 2]) {
    let t = ui.px(1.).max(1.);
    for column in 0..cells[0] {
        let x = screen.area(column, 0, [1, 1]).x;
        ui.fill(Rect::new(x, bounds.y, t, bounds.h), GRID_LINE);
    }
    for row in 0..cells[1] {
        let y = screen.area(0, row, [1, 1]).y;
        ui.fill(Rect::new(bounds.x, y, bounds.w, t), GRID_LINE);
    }
    draw_border(ui, bounds, GRID_LINE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::{Assets, Sheet};
    use crate::draw::{raster, DrawList};
    use crate::inventory::Variant;
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};
    use std::collections::HashMap;

    // ---- authored fixtures ----

    /// A TrueType font with one square glyph for every printable ASCII character, so tests need no installed game files.
    fn box_font() -> Vec<u8> {
        fn be16(v: &mut Vec<u8>, x: u16) {
            v.extend(x.to_be_bytes());
        }
        fn be32(v: &mut Vec<u8>, x: u32) {
            v.extend(x.to_be_bytes());
        }
        let mut glyf = Vec::new();
        for x in [1u16, 100, 0, 600, 700, 3, 0] {
            be16(&mut glyf, x);
        }
        glyf.extend([1u8; 4]);
        for x in [100i16, 0, 500, 0, 0, 700, 0, -700] {
            be16(&mut glyf, x as u16);
        }
        let mut loca = Vec::new();
        for x in [0u16, 0, (glyf.len() / 2) as u16] {
            be16(&mut loca, x);
        }
        let mut head = Vec::new();
        for x in [0x0001_0000u32, 0, 0, 0x5F0F_3CF5] {
            be32(&mut head, x);
        }
        for x in [0u16, 1000] {
            be16(&mut head, x);
        }
        head.extend([0u8; 16]);
        for x in [100i16, 0, 600, 700] {
            be16(&mut head, x as u16);
        }
        for x in [0u16, 8, 2, 0, 0] {
            be16(&mut head, x);
        }
        let mut hhea = Vec::new();
        be32(&mut hhea, 0x0001_0000);
        for x in [800i16, -200, 0, 700, 0, 0, 600, 1, 0, 0, 0, 0, 0, 0, 0, 2] {
            be16(&mut hhea, x as u16);
        }
        let mut hmtx = Vec::new();
        for x in [700u16, 0, 700, 100] {
            be16(&mut hmtx, x);
        }
        let mut maxp = Vec::new();
        be32(&mut maxp, 0x0001_0000);
        for x in [2u16, 4, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0] {
            be16(&mut maxp, x);
        }
        let mut cmap = Vec::new();
        for x in [0u16, 1, 3, 1] {
            be16(&mut cmap, x);
        }
        be32(&mut cmap, 12);
        for x in [4u16, 222, 0, 4, 4, 1, 0, 0x7E, 0xFFFF, 0, 0x20, 0xFFFF, 0, 1, 4, 0] {
            be16(&mut cmap, x);
        }
        for _ in 0x20..=0x7E {
            be16(&mut cmap, 1);
        }
        let tables: [(&[u8; 4], Vec<u8>); 7] =
            [(b"cmap", cmap), (b"glyf", glyf), (b"head", head), (b"hhea", hhea), (b"hmtx", hmtx), (b"loca", loca), (b"maxp", maxp)];
        let mut out = Vec::new();
        be32(&mut out, 0x0001_0000);
        for x in [7u16, 64, 2, 48] {
            be16(&mut out, x);
        }
        let mut offset = 12 + 16 * tables.len();
        for (tag, data) in &tables {
            out.extend(*tag);
            be32(&mut out, 0);
            be32(&mut out, offset as u32);
            be32(&mut out, data.len() as u32);
            offset += data.len().next_multiple_of(4);
        }
        for (_, data) in &tables {
            out.extend(data);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        out
    }

    const ICON: &str = "items/test/icon";
    const SOCKET: &str = "items/test/wide";

    struct Harness {
        assets: Assets,
        fonts: Fonts,
    }

    impl Harness {
        fn new() -> Self {
            let assets = Assets::synthetic(Default::default(), vec![box_font()], HashMap::new());
            assets.insert_sheet(ICON, Sheet::solid(ICON, 98, 98, 1, [220, 30, 30, 255]));
            assets.insert_sheet(SOCKET, Sheet::solid(SOCKET, 196, 98, 1, [30, 220, 30, 255]));
            let fonts = Fonts::new(&assets).expect("synthetic font");
            Self { assets, fonts }
        }

        /// One frame at `w` x `h`; the shared `state` carries presses between frames.
        fn frame(
            &mut self, state: &mut UiState, input: &Input, size: [u32; 2], tabs: &mut InventoryTabs, layout: &InventoryLayout,
            contents: &[PageContents<'_>],
        ) -> (DrawList, Option<TabsEvent>) {
            let mut ui = Ui::new(&self.assets, &mut self.fonts, input, state, size[0], size[1]);
            let event = tabs.draw(&mut ui, layout, contents);
            (ui.finish().0, event)
        }

        fn render(&mut self, size: [u32; 2], tabs: &mut InventoryTabs, layout: &InventoryLayout, contents: &[PageContents<'_>]) -> Vec<u8> {
            let input = Input { cursor: [-1., -1.], ..Default::default() };
            let (list, _) = self.frame(&mut UiState::default(), &input, size, tabs, layout, contents);
            let mut px = [0u8, 0, 0, 255].repeat((size[0] * size[1]) as usize);
            raster(&list, &self.fonts.atlas, &mut px, size[0], size[1]);
            px
        }
    }

    fn layout(variant: Variant, panel_scale: f32) -> InventoryLayout {
        let panel = LRect { x: -580., y: -750., w: 1160., h: 1500. };
        InventoryLayout {
            variant,
            anchor: [0.5, 0.5],
            rect: panel,
            panel_scale,
            click_catcher: LRect { x: 0., y: 0., w: panel.w, h: panel.h },
            background: None,
            hinge: None,
            title: None,
            gold_amount: None,
            gold_button: None,
            send_stash_button: None,
            inv_tabs_button: None,
            close: None,
            grid: GridLayout { origin: [93., 897.], cells: [10, 4], cell: [98., 98.], scale: 1., gem_socket: None },
            slots: Vec::new(),
            swap: None,
        }
    }

    fn page(page: u8, cols: u8, rows: u8, name: &str, charm_rects: Vec<CellRect>) -> ExtraPageLayout {
        ExtraPageLayout { page, cols, rows, name: name.into(), charm_rects }
    }

    fn pages() -> Vec<ExtraPageLayout> {
        vec![page(7, 10, 6, "Charm Page", vec![CellRect::new(0, 0, 4, 2), CellRect::new(8, 5, 2, 1)]), page(9, 3, 3, "Bag 2", Vec::new())]
    }

    /// Screen top-left of the installed grid and one cell's size from the fixture numbers; the panel scale applies to grid-local units only.
    fn grid_origin(extent: [f32; 2], panel_scale: f32) -> ([f32; 2], f32) {
        let s = extent[1] / 2160.;
        ([0.5 * extent[0] - 580. * s + 93. * s * panel_scale, 0.5 * extent[1] - 750. * s + 897. * s * panel_scale], 98. * s * panel_scale)
    }

    fn pixel(px: &[u8], w: u32, x: f32, y: f32) -> [u8; 4] {
        let o = ((y as u32 * w + x as u32) * 4) as usize;
        [px[o], px[o + 1], px[o + 2], px[o + 3]]
    }

    fn cell_center(extent: [f32; 2], panel_scale: f32, x: u8, y: u8) -> [f32; 2] {
        let (origin, cell) = grid_origin(extent, panel_scale);
        [origin[0] + (f32::from(x) + 0.5) * cell, origin[1] + (f32::from(y) + 0.5) * cell]
    }

    // ---- state ----

    #[test]
    fn strip_is_the_backpack_plus_the_pages_in_order_and_drops_a_repeated_page_id() {
        let mut list = pages();
        list.push(page(7, 2, 2, "Duplicate", Vec::new()));
        let tabs = InventoryTabs::new(list);
        assert_eq!(tabs.tabs().collect::<Vec<_>>(), [Tab::Backpack, Tab::Page(7), Tab::Page(9)]);
        assert_eq!(tabs.page(7).unwrap().name, "Charm Page");
        assert_eq!((tabs.active(), tabs.active_page()), (Tab::Backpack, None));
        assert_eq!(tabs.backpack_label, BACKPACK_LABEL);
        assert_eq!(InventoryTabs::default().tabs().collect::<Vec<_>>(), [Tab::Backpack]);
    }

    #[test]
    fn selecting_by_api_switches_only_to_known_tabs_and_pages_changes_fall_back_to_the_backpack() {
        let mut tabs = InventoryTabs::new(pages());
        assert!(tabs.select_page(9));
        assert_eq!((tabs.active(), tabs.active_page().map(|p| p.name.as_str())), (Tab::Page(9), Some("Bag 2")));
        assert!(!tabs.select_page(8), "unknown page");
        assert!(!tabs.select(Tab::Page(200)));
        assert_eq!(tabs.active(), Tab::Page(9), "a refused selection changes nothing");
        assert!(tabs.select(Tab::Page(7)));
        tabs.select_backpack();
        assert_eq!(tabs.active(), Tab::Backpack);
        tabs.select_page(7);
        tabs.set_pages(vec![page(7, 2, 2, "Renamed", Vec::new())]);
        assert_eq!((tabs.active(), tabs.page(7).unwrap().name.as_str()), (Tab::Page(7), "Renamed"), "the active page survives");
        tabs.set_pages(vec![page(3, 1, 1, "Other", Vec::new())]);
        assert_eq!(tabs.active(), Tab::Backpack, "the active page is gone");
    }

    #[test]
    fn charm_cells_and_cell_rects_are_bounded_by_the_page() {
        let p = &pages()[0];
        assert!(p.is_charm_cell(0, 0) && p.is_charm_cell(3, 1) && p.is_charm_cell(9, 5));
        assert!(!p.is_charm_cell(4, 0) && !p.is_charm_cell(0, 2) && !p.is_charm_cell(7, 5));
        assert!(!page(1, 2, 2, "Small", vec![CellRect::new(0, 0, 9, 9)]).is_charm_cell(2, 0), "outside the page grid");
        assert!(CellRect::new(250, 250, 5, 5).contains(254, 254) && !CellRect::new(250, 250, 5, 5).contains(255, 255), "no u8 overflow");
        assert_eq!(p.dims(), GridDims::new(10, 6));
    }

    // ---- tab strip geometry and clicks ----

    #[test]
    fn tab_strip_sits_below_the_grid_and_is_laid_out_left_to_right_at_hd_scale() {
        let tabs = InventoryTabs::new(pages());
        let lay = layout(Variant::Expansion, 1.);
        let rects = tabs.tab_rects(&lay, [3840., 2160.]);
        // grid at (1433, 1227), six rows tall (the tallest page); strip 2 units below it, 196 wide with 4 between
        assert_eq!(
            rects,
            [
                (Tab::Backpack, Rect::new(1433., 1817., 196., 32.)),
                (Tab::Page(7), Rect::new(1633., 1817., 196., 32.)),
                (Tab::Page(9), Rect::new(1833., 1817., 196., 32.)),
            ]
        );
        let (origin, _) = grid_origin([3840., 2160.], 1.);
        assert_eq!(origin, [1433., 1227.]);
    }

    #[test]
    fn many_tabs_shrink_to_the_grid_width_and_never_overlap() {
        let many: Vec<_> = (0..11).map(|i| page(i, 2, 2, &format!("Extra {i}"), Vec::new())).collect();
        let tabs = InventoryTabs::new(many);
        for extent in [[3840., 2160.], [1920., 1080.], [800., 450.]] {
            let lay = layout(Variant::Expansion, 1.);
            let rects = tabs.tab_rects(&lay, extent);
            assert_eq!(rects.len(), 12);
            let (origin, cell) = grid_origin(extent, 1.);
            let near = |a: f32, b: f32| (a - b).abs() < 0.01;
            assert!(near(rects[0].1.x, origin[0]) && near(rects[11].1.right(), origin[0] + 10. * cell), "strip spans the grid width at {extent:?}");
            for pair in rects.windows(2) {
                assert!(pair[0].1.right() <= pair[1].1.x + 0.001, "tabs overlap at {extent:?}");
            }
        }
        let mut none = InventoryTabs::new(pages());
        none.metrics.height = 0.;
        assert!(none.tab_rects(&layout(Variant::Expansion, 1.), [1920., 1080.]).is_empty());
    }

    #[test]
    fn clicking_a_tab_switches_the_active_page_and_the_edges_are_half_open() {
        let mut tabs = InventoryTabs::new(pages());
        let lay = layout(Variant::Expansion, 1.);
        let hd = [3840., 2160.];
        assert_eq!(tabs.tab_at(&lay, hd, [1433., 1817.]), Some(Tab::Backpack), "top-left corner is inside");
        assert_eq!(tabs.tab_at(&lay, hd, [1628.9, 1848.9]), Some(Tab::Backpack));
        assert_eq!(tabs.tab_at(&lay, hd, [1629., 1830.]), None, "the right edge and the gap are outside");
        assert_eq!(tabs.tab_at(&lay, hd, [1632.9, 1830.]), None);
        assert_eq!(tabs.tab_at(&lay, hd, [1700., 1849.]), None, "below the strip");
        assert_eq!(tabs.tab_at(&lay, hd, [1700., 1816.9]), None, "above the strip");
        assert_eq!(tabs.tab_at(&lay, hd, [f32::NAN, 1830.]), None);
        assert_eq!(tabs.click_tab(&lay, hd, [1700., 1830.]), Some(Tab::Page(7)));
        assert_eq!(tabs.active(), Tab::Page(7));
        assert_eq!(tabs.click_tab(&lay, hd, [1900., 1830.]), Some(Tab::Page(9)));
        assert_eq!(tabs.click_tab(&lay, hd, [10., 10.]), None);
        assert_eq!(tabs.active(), Tab::Page(9), "a miss keeps the tab");
        assert_eq!(tabs.click_tab(&lay, hd, [1500., 1830.]), Some(Tab::Backpack));
        assert_eq!(tabs.active_page(), None);
        // half the output: the same tabs at half the pixels
        let half = [1920., 1080.];
        let (origin, _) = grid_origin(half, 1.);
        assert_eq!(tabs.click_tab(&lay, half, [origin[0] + 150., origin[1] + 6. * 49. + 8.]), Some(Tab::Page(7)));
    }

    // ---- grid hit-testing ----

    #[test]
    fn grid_cells_map_to_page_clicks_at_hd_and_classic_scales() {
        let mut tabs = InventoryTabs::new(pages());
        tabs.select_page(7);
        for (variant, panel_scale, extent) in [
            (Variant::Expansion, 1., [3840., 2160.]),
            (Variant::Expansion, 1., [1920., 1080.]),
            (Variant::Classic, 0.75, [1920., 1080.]),
            (Variant::Classic, 1., [800., 450.]),
            (Variant::Classic, 0.5, [1280., 720.]),
        ] {
            let lay = layout(variant, panel_scale);
            for (x, y) in [(0u8, 0u8), (1, 0), (9, 0), (0, 5), (9, 5), (4, 3), (7, 2)] {
                assert_eq!(
                    tabs.click_at(&lay, extent, cell_center(extent, panel_scale, x, y)),
                    Some(PageClick { page: 7, x, y }),
                    "{variant:?} x{panel_scale} {extent:?} cell {x},{y}"
                );
            }
            let (origin, cell) = grid_origin(extent, panel_scale);
            let bounds = tabs.page_bounds(&lay, extent).unwrap();
            let near = |a: f32, b: f32| (a - b).abs() < 0.01;
            assert!(near(bounds.x, origin[0]) && near(bounds.y, origin[1]) && near(bounds.w, 10. * cell) && near(bounds.h, 6. * cell), "{bounds:?}");
            let cell_rect = tabs.cell_rect(&lay, extent, 3, 2).unwrap();
            assert!(near(cell_rect.x, origin[0] + 3. * cell) && near(cell_rect.y, origin[1] + 2. * cell) && near(cell_rect.w, cell));
        }
    }

    #[test]
    fn arbitrary_page_sizes_grow_the_grid_from_the_installed_origin() {
        let lay = layout(Variant::Expansion, 1.);
        let hd = [3840., 2160.];
        for (cols, rows) in [(1u8, 1u8), (3, 3), (10, 4), (12, 9), (20, 2), (2, 20)] {
            let mut tabs = InventoryTabs::new(vec![page(1, cols, rows, "Sized", Vec::new())]);
            tabs.select_page(1);
            let bounds = tabs.page_bounds(&lay, hd).unwrap();
            assert_eq!((bounds.x, bounds.y, bounds.w, bounds.h), (1433., 1227., f32::from(cols) * 98., f32::from(rows) * 98.));
            let last = cell_center(hd, 1., cols - 1, rows - 1);
            assert_eq!(tabs.click_at(&lay, hd, last), Some(PageClick { page: 1, x: cols - 1, y: rows - 1 }));
            assert_eq!(tabs.click_at(&lay, hd, [last[0] + 98., last[1]]), None, "one cell right of the last column");
            assert_eq!(tabs.click_at(&lay, hd, [last[0], last[1] + 98.]), None, "one cell below the last row");
        }
    }

    #[test]
    fn clicks_outside_the_grid_on_the_backpack_or_on_an_empty_page_are_none() {
        let lay = layout(Variant::Expansion, 1.);
        let hd = [3840., 2160.];
        let mut tabs = InventoryTabs::new(pages());
        assert_eq!(tabs.click_at(&lay, hd, cell_center(hd, 1., 2, 2)), None, "the backpack is the panel's own grid");
        assert_eq!(tabs.page_bounds(&lay, hd), None);
        assert_eq!(tabs.cell_rect(&lay, hd, 0, 0), None);
        tabs.select_page(7);
        // exact page edges: left / top inclusive, right / bottom exclusive (10 x 6 cells of 98 from 1433, 1227)
        assert_eq!(tabs.click_at(&lay, hd, [1433., 1227.]), Some(PageClick { page: 7, x: 0, y: 0 }));
        assert_eq!(tabs.click_at(&lay, hd, [1432.9, 1227.]), None);
        assert_eq!(tabs.click_at(&lay, hd, [1433., 1226.9]), None);
        assert_eq!(tabs.click_at(&lay, hd, [1433. + 980. - 0.1, 1227. + 588. - 0.1]), Some(PageClick { page: 7, x: 9, y: 5 }));
        assert_eq!(tabs.click_at(&lay, hd, [1433. + 980., 1300.]), None);
        assert_eq!(tabs.click_at(&lay, hd, [1500., 1227. + 588.]), None);
        // the cell seam belongs to the next cell
        assert_eq!(tabs.click_at(&lay, hd, [1433. + 98., 1227.]), Some(PageClick { page: 7, x: 1, y: 0 }));
        for far in [[-5., -5.], [0., 0.], [1e9, 1e9], [f32::NAN, 1300.], [1500., f32::NAN], [f32::INFINITY, 1300.]] {
            assert_eq!(tabs.click_at(&lay, hd, far), None, "{far:?}");
        }
        tabs.set_pages(vec![page(2, 0, 4, "No columns", Vec::new()), page(3, 4, 0, "No rows", Vec::new())]);
        for p in [2, 3] {
            tabs.select_page(p);
            assert_eq!((tabs.click_at(&lay, hd, [1500., 1300.]), tabs.page_bounds(&lay, hd)), (None, None), "page {p} has no cells");
        }
    }

    // ---- raster ----

    #[test]
    fn the_charm_tint_changes_pixels_inside_the_charm_rects_only() {
        let mut h = Harness::new();
        let size = [1920u32, 1080];
        let extent = [1920., 1080.];
        let lay = layout(Variant::Expansion, 1.);
        let mut plain = InventoryTabs::new(vec![page(7, 10, 6, "Charm Page", Vec::new())]);
        plain.select_page(7);
        let mut tinted = InventoryTabs::new(pages());
        tinted.select_page(7);
        let without = h.render(size, &mut plain, &lay, &[]);
        let with = h.render(size, &mut tinted, &lay, &[]);
        let sample = |px: &[u8], x: u8, y: u8| {
            let [cx, cy] = cell_center(extent, 1., x, y);
            // off the cell centre so no grid line is hit
            pixel(px, size[0], cx + 5., cy + 5.)
        };
        for (x, y) in [(0u8, 0u8), (3, 1), (8, 5), (9, 5)] {
            let (a, b) = (sample(&without, x, y), sample(&with, x, y));
            assert!(b[2] > a[2] + 10 && b[2] > b[0], "charm cell {x},{y}: {a:?} -> {b:?}");
        }
        for (x, y) in [(4u8, 0u8), (0, 2), (5, 3), (7, 5), (9, 4)] {
            assert_eq!(sample(&without, x, y), sample(&with, x, y), "plain cell {x},{y}");
        }
        // the tint is the straight-alpha blend of CHARM_TINT over the backdrop (black stays black under the backdrop)
        let b = sample(&with, 0, 0);
        let want = [0, 1, 2].map(|c| CHARM_TINT[c] * CHARM_TINT[3] * 255.);
        assert!((0..3).all(|c| (f32::from(b[c]) - want[c]).abs() < 3.), "{b:?} vs {want:?}");
    }

    #[test]
    fn page_items_are_drawn_on_the_raster_in_their_cells() {
        let mut h = Harness::new();
        let size = [1920u32, 1080];
        let extent = [1920., 1080.];
        let lay = layout(Variant::Expansion, 1.);
        let mut tabs = InventoryTabs::new(pages());
        tabs.select_page(7);
        let at = |column, row| Location::Bag { column, row };
        let items = [
            Item { id: 1, label: "Small", size: [1, 1], location: at(2, 1), icon: Some(ICON) },
            Item { id: 2, label: "Wide", size: [2, 1], location: at(5, 3), icon: Some(SOCKET) },
            Item { id: 3, label: "Outside", size: [1, 1], location: at(10, 0), icon: Some(ICON) },
            Item { id: 4, label: "Too wide", size: [2, 1], location: at(9, 2), icon: Some(ICON) },
            Item { id: 5, label: "Equipped", size: [1, 1], location: Location::Equipment(1), icon: Some(ICON) },
        ];
        let blank = h.render(size, &mut tabs, &lay, &[]);
        let drawn = h.render(size, &mut tabs, &lay, &[PageContents::new(7, &items)]);
        let red = |p: [u8; 4]| p[0] > 200 && p[1] < 60 && p[2] < 60;
        let green = |p: [u8; 4]| p[1] > 200 && p[0] < 60 && p[2] < 60;
        let center = |x, y| {
            let [cx, cy] = cell_center(extent, 1., x, y);
            pixel(&drawn, size[0], cx, cy)
        };
        assert!(red(center(2, 1)), "{:?}", center(2, 1));
        assert!(green(center(5, 3)) && green(center(6, 3)), "the 2 x 1 item covers both cells");
        assert!(!red(center(3, 1)) && !green(center(7, 3)) && !green(center(5, 4)), "neighbours stay empty");
        let [cx, cy] = cell_center(extent, 1., 9, 2);
        assert_eq!(pixel(&drawn, size[0], cx, cy), pixel(&blank, size[0], cx, cy), "an item that does not fit the page is skipped");
        assert_eq!(drawn.len(), blank.len());
        // contents of another page, and an item stored fill
        let other = h.render(size, &mut tabs, &lay, &[PageContents::new(9, &items)]);
        assert_eq!(other, blank, "items of another page are not drawn here");
        let filled = h.render(size, &mut tabs, &lay, &[PageContents::new(7, &items[..0]).stored_fill([0., 0., 1., 1.])]);
        assert_eq!(filled, blank, "no items, no fill");
        let one = [items[0]];
        let filled = h.render(size, &mut tabs, &lay, &[PageContents::new(7, &one).stored_fill([0., 0., 1., 1.])]);
        let [cx, cy] = cell_center(extent, 1., 2, 1);
        assert!(red(pixel(&filled, size[0], cx, cy)), "the icon covers the fill");
        let mut ethereal = ItemVisuals::new();
        ethereal.insert(1, ItemVisual { ethereal: true, quantity: None });
        let faded = h.render(size, &mut tabs, &lay, &[PageContents::new(7, &one).visuals(&ethereal)]);
        assert!(pixel(&faded, size[0], cx, cy)[0] < pixel(&drawn, size[0], cx, cy)[0], "ethereal items are translucent");
    }

    /// A 16 x 16 backing page whose charm lease is `lease`, on a layout whose painted backpack is 10 x 6.
    fn lease_fixture(lease: CellRect) -> (InventoryLayout, InventoryTabs) {
        let mut lay = layout(Variant::Expansion, 1.);
        lay.grid = lay.grid.with_dims(GridDims::new(10, 6));
        let mut tabs = InventoryTabs::new(vec![page(5, 16, 16, "Charms", vec![lease])]);
        tabs.select_page(5);
        (lay, tabs)
    }

    #[test]
    fn the_visible_part_of_a_page_is_its_charm_lease_inside_the_backing_storage() {
        assert_eq!(page(5, 16, 16, "", vec![CellRect::new(0, 0, 10, 6)]).visible(), CellRect::new(0, 0, 10, 6));
        let several = page(5, 16, 16, "", vec![CellRect::new(2, 1, 2, 2), CellRect::new(6, 4, 3, 1)]);
        assert_eq!(several.visible(), CellRect::new(2, 1, 7, 4), "the bounding box of the rects");
        assert_eq!(page(5, 8, 8, "", vec![CellRect::new(6, 6, 9, 9)]).visible(), CellRect::new(6, 6, 2, 2), "clamped to the page");
        assert_eq!(page(5, 8, 8, "", vec![CellRect::new(9, 9, 2, 2)]).visible(), CellRect::new(0, 0, 8, 8), "no usable rect shows the whole page");
        assert_eq!(page(5, 8, 8, "", Vec::new()).visible(), CellRect::new(0, 0, 8, 8));
    }

    #[test]
    fn a_lease_page_shows_only_its_lease_at_the_backpack_origin_and_maps_clicks_back_to_storage() {
        let extent = [3840., 2160.];
        let (lay, tabs) = lease_fixture(CellRect::new(0, 0, 10, 6));
        let bounds = tabs.page_bounds(&lay, extent).unwrap();
        assert_eq!((bounds.x, bounds.y, bounds.w, bounds.h), (1433., 1227., 980., 588.), "10 x 6 cells, not the 16 x 16 backing page");
        assert_eq!(tabs.click_at(&lay, extent, [1433. + 980. - 0.1, 1227. + 588. - 0.1]), Some(PageClick { page: 5, x: 9, y: 5 }));
        assert_eq!(tabs.click_at(&lay, extent, [1433. + 980., 1300.]), None, "column 10 of the backing page is not visible");
        assert_eq!(tabs.click_at(&lay, extent, [1500., 1227. + 588.]), None, "row 6 of the backing page is not visible");
        // a lease that does not start at the page origin: the first visible cell is storage cell (3, 2)
        let (lay, tabs) = lease_fixture(CellRect::new(3, 2, 4, 3));
        let bounds = tabs.page_bounds(&lay, extent).unwrap();
        assert_eq!((bounds.x, bounds.y, bounds.w, bounds.h), (1433., 1227., 392., 294.));
        assert_eq!(tabs.click_at(&lay, extent, [1434., 1228.]), Some(PageClick { page: 5, x: 3, y: 2 }));
        assert_eq!(tabs.click_at(&lay, extent, [1433. + 391., 1227. + 293.]), Some(PageClick { page: 5, x: 6, y: 4 }));
        assert_eq!(tabs.cell_rect(&lay, extent, 3, 2), Some(Rect::new(1433., 1227., 98., 98.)));
        assert_eq!(tabs.cell_rect(&lay, extent, 2, 2), None, "outside the lease");
        assert_eq!(tabs.cell_rect(&lay, extent, 7, 2), None);
    }

    #[test]
    fn a_lease_page_draws_no_procedural_cells_over_the_painted_art_and_clips_items_to_the_lease() {
        let mut h = Harness::new();
        let size = [1920u32, 1080];
        let extent = [1920., 1080.];
        let (lay, mut tabs) = lease_fixture(CellRect::new(3, 2, 4, 3));
        let at = |column, row| Location::Bag { column, row };
        let items = [
            Item { id: 1, label: "Inside", size: [1, 1], location: at(4, 3), icon: Some(ICON) },
            Item { id: 2, label: "Left of lease", size: [1, 1], location: at(2, 2), icon: Some(ICON) },
            Item { id: 3, label: "Straddles", size: [2, 1], location: at(6, 2), icon: Some(SOCKET) },
        ];
        let blank = h.render(size, &mut tabs, &lay, &[]);
        let backpack = {
            tabs.select_backpack();
            let px = h.render(size, &mut tabs, &lay, &[]);
            tabs.select_page(5);
            px
        };
        let cells = |px: &[u8]| (0..4u8).flat_map(|c| (0..3u8).map(move |r| (c, r))).map(|(c, r)| {
            let [cx, cy] = cell_center(extent, 1., c, r);
            pixel(px, size[0], cx + 5., cy + 5.)
        }).collect::<Vec<_>>();
        assert_eq!(cells(&blank), cells(&backpack), "the painted backpack cells show through: no backdrop, wash or lines");
        let drawn = h.render(size, &mut tabs, &lay, &[PageContents::new(5, &items)]);
        let red = |p: [u8; 4]| p[0] > 200 && p[1] < 60 && p[2] < 60;
        let [cx, cy] = cell_center(extent, 1., 1, 1);
        assert!(red(pixel(&drawn, size[0], cx, cy)), "storage (4, 3) is screen cell (1, 1)");
        let [cx, cy] = cell_center(extent, 1., 0, 0);
        assert!(!red(pixel(&drawn, size[0], cx, cy)), "storage (2, 2) is left of the lease and not drawn");
        let [cx, cy] = cell_center(extent, 1., 3, 0);
        assert_eq!(pixel(&drawn, size[0], cx, cy), pixel(&blank, size[0], cx, cy), "a footprint leaving the lease is skipped");
    }

    #[test]
    fn the_tab_strip_raster_marks_the_active_tab_and_writes_each_name() {
        let mut h = Harness::new();
        let size = [1920u32, 1080];
        let extent = [1920., 1080.];
        let lay = layout(Variant::Expansion, 1.);
        let mut tabs = InventoryTabs::new(pages());
        let rects = tabs.tab_rects(&lay, extent);
        // below the baseline and inside the border: no label ink can reach it
        let inner = |r: Rect| [r.x + 3., r.bottom() - 2.5];
        for active in [Tab::Backpack, Tab::Page(7), Tab::Page(9)] {
            tabs.select(active);
            let px = h.render(size, &mut tabs, &lay, &[]);
            for (tab, rect) in &rects {
                let [x, y] = inner(*rect);
                let p = pixel(&px, size[0], x, y);
                let want = if *tab == active { TAB_ACTIVE } else { TAB_IDLE };
                let expect = [0, 1, 2].map(|c| want[c] * want[3] * 255.);
                assert!((0..3).all(|c| (f32::from(p[c]) - expect[c]).abs() < 3.), "{tab:?} while {active:?}: {p:?} vs {expect:?}");
                // label ink: bright pixels well inside the tab, away from the border
                let ink = (0..rect.h as u32)
                    .flat_map(|dy| (4..rect.w as u32 - 4).map(move |dx| (dx, dy)))
                    .filter(|(dx, dy)| {
                        let p = pixel(&px, size[0], rect.x + *dx as f32, rect.y + *dy as f32);
                        u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) > 300
                    })
                    .count();
                assert!(ink > 20, "{tab:?} label drew only {ink} bright pixels");
            }
        }
        tabs.set_pages(vec![page(7, 10, 6, "", Vec::new())]);
        tabs.select_page(7);
        let px = h.render(size, &mut tabs, &lay, &[]);
        let r = tabs.tab_rects(&lay, extent)[1].1;
        let bright = (4..r.w as u32 - 4).any(|dx| {
            let p = pixel(&px, size[0], r.x + dx as f32, r.y + r.h * 0.5);
            u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) > 300
        });
        assert!(!bright, "an empty name draws no label");
    }

    // ---- frames and clicks through the widget layer ----

    fn input(cursor: [f32; 2], pressed: bool, down: bool, released: bool) -> Input {
        Input { cursor, pressed, down, released, ..Default::default() }
    }

    #[test]
    fn a_tab_press_and_release_selects_it_through_the_draw_frames() {
        let mut h = Harness::new();
        let mut state = UiState::default();
        let size = [1920u32, 1080];
        let extent = [1920., 1080.];
        let lay = layout(Variant::Expansion, 1.);
        let mut tabs = InventoryTabs::new(pages());
        let rect = tabs.tab_rects(&lay, extent)[1].1;
        let on = rect.center();
        let (_, event) = h.frame(&mut state, &input(on, true, true, false), size, &mut tabs, &lay, &[]);
        assert_eq!((event, tabs.active()), (None, Tab::Backpack), "pressing alone does not switch");
        let (_, event) = h.frame(&mut state, &input(on, false, false, true), size, &mut tabs, &lay, &[]);
        assert_eq!((event, tabs.active()), (Some(TabsEvent::TabSelected(Tab::Page(7))), Tab::Page(7)));
        // releasing off the tab it was pressed on does nothing
        let off = [rect.x + 2000., rect.y];
        h.frame(&mut state, &input(on, true, true, false), size, &mut tabs, &lay, &[]);
        let (_, event) = h.frame(&mut state, &input(off, false, false, true), size, &mut tabs, &lay, &[]);
        assert_eq!(event, None);
        // clicking the active tab again reports nothing
        h.frame(&mut state, &input(on, true, true, false), size, &mut tabs, &lay, &[]);
        let (_, event) = h.frame(&mut state, &input(on, false, false, true), size, &mut tabs, &lay, &[]);
        assert_eq!((event, tabs.active()), (None, Tab::Page(7)));
        // back to the backpack
        let back = tabs.tab_rects(&lay, extent)[0].1.center();
        h.frame(&mut state, &input(back, true, true, false), size, &mut tabs, &lay, &[]);
        let (_, event) = h.frame(&mut state, &input(back, false, false, true), size, &mut tabs, &lay, &[]);
        assert_eq!((event, tabs.active()), (Some(TabsEvent::TabSelected(Tab::Backpack)), Tab::Backpack));
    }

    #[test]
    fn a_cell_press_and_release_reports_the_page_click_at_each_scale() {
        let mut h = Harness::new();
        for (variant, panel_scale, size) in [(Variant::Expansion, 1., [1920u32, 1080]), (Variant::Classic, 0.75, [1280, 720]), (Variant::Classic, 1., [800, 450])] {
            let mut state = UiState::default();
            let extent = [size[0] as f32, size[1] as f32];
            let lay = layout(variant, panel_scale);
            let mut tabs = InventoryTabs::new(pages());
            tabs.select_page(9);
            let at = cell_center(extent, panel_scale, 2, 1);
            h.frame(&mut state, &input(at, true, true, false), size, &mut tabs, &lay, &[]);
            let (_, event) = h.frame(&mut state, &input(at, false, false, true), size, &mut tabs, &lay, &[]);
            assert_eq!(event, Some(TabsEvent::Cell(PageClick { page: 9, x: 2, y: 1 })), "{variant:?} {size:?}");
            // outside the 3 x 3 page the same cell index is not a click
            let beyond = cell_center(extent, panel_scale, 3, 1);
            h.frame(&mut state, &input(beyond, true, true, false), size, &mut tabs, &lay, &[]);
            let (_, event) = h.frame(&mut state, &input(beyond, false, false, true), size, &mut tabs, &lay, &[]);
            assert_eq!(event, None, "{variant:?} {size:?}");
        }
    }

    #[test]
    fn the_backpack_tab_draws_only_the_strip_and_a_hovered_cell_is_highlighted() {
        let mut h = Harness::new();
        let mut state = UiState::default();
        let size = [1920u32, 1080];
        let extent = [1920., 1080.];
        let lay = layout(Variant::Expansion, 1.);
        let mut tabs = InventoryTabs::new(pages());
        let off = input([-1., -1.], false, false, false);
        let (strip_only, _) = h.frame(&mut state, &off, size, &mut tabs, &lay, &[]);
        let strip_quads = strip_only.quads.len();
        assert!(strip_quads > 0);
        // the backpack tab is drawn identically whatever pages follow (3 tabs: fills, borders and labels)
        tabs.select_page(7);
        let (paged, _) = h.frame(&mut state, &off, size, &mut tabs, &lay, &[]);
        assert!(paged.quads.len() > strip_quads, "the page grid adds quads");
        let hovered = input(cell_center(extent, 1., 5, 3), false, false, false);
        let (with_hover, _) = h.frame(&mut state, &hovered, size, &mut tabs, &lay, &[]);
        assert_eq!(with_hover.quads.len(), paged.quads.len() + 1, "one highlight quad under the pointer");
        assert!(with_hover.quads.iter().any(|q| q.tint == CELL_HOVER));
    }

    #[test]
    fn click_tab_matches_what_draw_reports_for_the_same_cursor() {
        let mut h = Harness::new();
        let size = [1920u32, 1080];
        let extent = [1920., 1080.];
        let lay = layout(Variant::Classic, 1.);
        for index in 0..3 {
            let mut state = UiState::default();
            let mut by_api = InventoryTabs::new(pages());
            let mut by_draw = InventoryTabs::new(pages());
            let cursor = by_api.tab_rects(&lay, extent)[index].1.center();
            by_api.click_tab(&lay, extent, cursor);
            h.frame(&mut state, &input(cursor, true, true, false), size, &mut by_draw, &lay, &[]);
            h.frame(&mut state, &input(cursor, false, false, true), size, &mut by_draw, &lay, &[]);
            assert_eq!(by_api.active(), by_draw.active());
        }
    }

    #[test]
    fn toggle_button_and_left_side_panel_open_close_scroll_and_report_clicks() {
        let mut h = Harness::new();
        h.assets.insert_sheet(DEFAULT_TOGGLE_SHEET, Sheet::solid("toggle", 56, 56, 4, [180, 140, 60, 255]));
        h.assets.insert_sheet(DEFAULT_GRID_BACKDROP_SHEET, Sheet::solid("stockgrid", 996, 996, 1, [40, 36, 32, 255]));
        h.assets.insert_sheet(DEFAULT_LIST_MODE_SHEET, Sheet::solid("listmode", 56, 56, 8, [110, 140, 200, 255]));
        let size = [1920u32, 1080];
        let extent = [1920., 1080.];
        let lay = layout(Variant::Expansion, 1.);
        let mut tabs = InventoryTabs::new(vec![page(6, 16, 16, "Charms", vec![CellRect::new(0, 0, 10, 6)])]);
        assert!(!tabs.is_side_panel_open());

        // Toggle button sits at default (214, 1375) and opens the side panel on click.
        let btn = tabs.toggle_button_rect(&lay, extent).expect("toggle button");
        let mut st = UiState::default();
        {
            let inp = input(btn.center(), true, true, false);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, size[0], size[1]);
            assert!(!tabs.draw_toggle_button(&mut ui, &lay));
        }
        {
            let inp = input(btn.center(), false, false, true);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, size[0], size[1]);
            assert!(tabs.draw_toggle_button(&mut ui, &lay));
        }
        assert!(tabs.toggle_side_panel());
        assert_eq!(tabs.active(), Tab::Page(6));

        // Side panel geometry matches 10 x 6 layout: cell 98, grid at (89, 830), summary band at (89, 160..796).
        let side = tabs.side_panel_layout(&h.assets).expect("side layout");
        assert_eq!((side.cell, side.frame, side.tab_rows), (98., 8., 0));
        assert_eq!(side.grid, LRect { x: 89., y: 830., w: 980., h: 588. });
        assert_eq!(side.summary_band, LRect { x: 89., y: 160., w: 980., h: 636. });

        // Clicking a cell in the side panel reports SidePanelEvent::Cell in storage coordinates.
        let grid_screen = tabs.side_panel_grid_bounds(&h.assets, extent).unwrap();
        let cell_2_1 = [grid_screen.x + grid_screen.w * 2.5 / 10., grid_screen.y + grid_screen.h * 1.5 / 6.];
        let summary = [SummaryLine { text: "+10 to Strength".into(), kind: SummaryLineKind::Stat }];
        let items = [Item { id: 42, label: "Charm", size: [1, 1], location: Location::Bag { column: 2, row: 1 }, icon: Some(ICON) }];
        let contents = [PageContents::new(6, &items)];
        {
            let inp = input(cell_2_1, true, true, false);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, size[0], size[1]);
            assert_eq!(tabs.draw_side_panel(&mut ui, &contents, &summary), None);
        }
        {
            let inp = input(cell_2_1, false, false, true);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, size[0], size[1]);
            assert_eq!(tabs.draw_side_panel(&mut ui, &contents, &summary), Some(SidePanelEvent::Cell(PageClick { page: 6, x: 2, y: 1 })));
            assert_eq!(tabs.hovered_side_item().map(|(p, id, _)| (p, id)), Some((6, 42)));
        }

        // Clicking the list mode button toggles All <-> ByItem.
        let mode_center = side.transform(extent).rect(side.list_mode).center();
        {
            let inp = input(mode_center, true, true, false);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, size[0], size[1]);
            tabs.draw_side_panel(&mut ui, &contents, &summary);
        }
        {
            let inp = input(mode_center, false, false, true);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, size[0], size[1]);
            assert_eq!(tabs.draw_side_panel(&mut ui, &contents, &summary), Some(SidePanelEvent::SummaryMode(SummaryMode::ByItem)));
        }
        assert_eq!(tabs.summary_mode(), SummaryMode::ByItem);
    }

    fn classic_inv_layout() -> InventoryLayout {
        let panel = LRect { x: 0., y: -240., w: 320., h: 432. };
        InventoryLayout {
            variant: Variant::Expansion,
            anchor: [0.5, 0.5],
            rect: panel,
            panel_scale: 1.,
            click_catcher: LRect { x: 0., y: 0., w: 320., h: 432. },
            background: None,
            hinge: None,
            title: None,
            gold_amount: None,
            gold_button: None,
            send_stash_button: None,
            inv_tabs_button: None,
            close: None,
            grid: GridLayout { origin: [19., 212.], cells: [10, 6], cell: [29., 29.], scale: 1., gem_socket: None },
            slots: Vec::new(),
            swap: None,
        }
    }

    fn four_tile_sheet(name: &str, rgba: [u8; 4]) -> Sheet {
        let rects = [[0, 0, 256, 256], [256, 0, 64, 256], [0, 256, 256, 176], [256, 256, 64, 176]];
        Sheet {
            name: name.into(),
            frame_w: 256,
            h: 432,
            frames: 4,
            stride: 256,
            strip_w: 320,
            rgba: rgba.repeat(320 * 432),
            frame_rects: rects.to_vec(),
        }
    }

    #[test]
    fn classic_toggle_button_uses_layout_authored_widget_or_classic_fallback() {
        let mut h = Harness::new();
        let classic = UiMode::classic(Rect::new(200., 0., 1200., 900.), UiMode::CLASSIC_REF_SIZE);
        let lay = classic_inv_layout();
        let mut tabs = InventoryTabs::new(vec![page(6, 16, 16, "Charms", vec![CellRect::new(0, 0, 10, 6)])]);

        // Fallback at (272, 386, 32x32) when InvTabsButton is not authored in layout JSON.
        let fallback_rect = tabs.toggle_button_rect_in_mode(&h.assets, &lay, classic, [1200., 900.]).unwrap();
        let tr = lay.transform_in_mode(classic, [1200., 900.]);
        assert_eq!(fallback_rect, tr.rect(LRect { x: 272., y: 386., w: 32., h: 32. }));
        assert!(fallback_rect.x >= 200. && fallback_rect.right() <= 1400.);

        // Absent sheet still draws fallback chrome and registers clicks.
        let mut st = UiState::default();
        {
            let inp = input(fallback_rect.center(), true, true, false);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            assert!(!tabs.draw_toggle_button(&mut ui, &lay));
        }
        {
            let inp = input(fallback_rect.center(), false, false, true);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            assert!(tabs.draw_toggle_button(&mut ui, &lay));
        }

        // Layout-authored InvTabsButton parsed once into InventoryLayout overrides position, size, and sheet.
        h.assets.insert_layout(
            "playerinventoryexpansionlayout.json",
            serde_json::json!({
                "type": "PlayerInventoryPanel",
                "name": "PlayerInventoryExpansionLayout",
                "fields": { "anchor": { "x": 0.5, "y": 0.5 }, "rect": { "x": 0, "y": -240, "width": 320, "height": 432 } },
                "children": [
                    { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 19, "y": 212 }, "cellCount": { "x": 10, "y": 6 }, "cellSize": { "x": 29, "y": 29 } } },
                    {
                        "type": "ButtonWidget",
                        "name": "InvTabsButton",
                        "fields": {
                            "rect": { "x": 260, "y": 384, "width": 32, "height": 32 },
                            "filename": "PANEL\\invtabs_button",
                            "normalFrame": 0,
                            "pressedFrame": 1,
                            "tooltipString": "Inventory Tabs"
                        }
                    }
                ]
            }),
        );
        let authored_lay = InventoryLayout::load_for(&h.assets, Variant::Expansion, classic).unwrap();
        assert!(authored_lay.inv_tabs_button.is_some());
        h.assets.insert_sheet_for(classic, CLASSIC_TOGGLE_SHEET, Sheet::solid("classic_toggle", 32, 32, 2, [200, 170, 90, 255]));
        let authored_rect = tabs.toggle_button_rect_in_mode(&h.assets, &authored_lay, classic, [1200., 900.]).unwrap();
        assert_eq!(authored_rect, tr.rect(LRect { x: 260., y: 384., w: 32., h: 32. }));
        let mut st = UiState::default();
        {
            let inp = input(authored_rect.center(), true, true, false);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            assert!(!tabs.draw_toggle_button(&mut ui, &authored_lay));
        }
        {
            let inp = input(authored_rect.center(), false, false, true);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            assert!(tabs.draw_toggle_button(&mut ui, &authored_lay));
            let (list, _, _) = ui.finish();
            assert!(list.quads.iter().any(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name == "classic_toggle")));
        }
    }

    #[test]
    fn classic_two_page_side_panel_switches_pages_toggles_list_mode_and_closes() {
        let mut h = Harness::new();
        let classic = UiMode::classic(Rect::new(200., 0., 1200., 900.), UiMode::CLASSIC_REF_SIZE);
        h.assets.insert_sheet_for(classic, CLASSIC_GRID_BG_SHEET, four_tile_sheet("classic_grid_bg", [50, 45, 40, 255]));
        h.assets.insert_sheet_for(classic, CLASSIC_STATS_BG_SHEET, four_tile_sheet("classic_stats_bg", [40, 45, 55, 255]));
        h.assets.insert_sheet_for(classic, CLASSIC_PAGE_SHEET, Sheet::solid("classic_page", 24, 24, 6, [180, 150, 80, 255]));
        h.assets.insert_sheet_for(classic, CLASSIC_LIST_MODE_SHEET, Sheet::solid("classic_listmode", 24, 24, 4, [100, 160, 210, 255]));
        h.assets.insert_sheet_for(classic, CLASSIC_CLOSE_SHEET, Sheet::solid("classic_close", 32, 32, 12, [190, 50, 50, 255]));
        h.assets.insert_sheet_for(classic, "data/global/items/invchm", Sheet::solid("classic_charm", 40, 20, 1, [220, 60, 60, 255]));

        let mut tabs = InventoryTabs::new(vec![page(6, 16, 16, "Charms", vec![CellRect::new(0, 0, 10, 6)])]);
        tabs.set_side_panel_open(true);
        assert_eq!(tabs.classic_page(), ClassicSidePage::Grid);

        let lay_grid = tabs.classic_side_panel_layout(&h.assets, classic).unwrap();
        assert_eq!(lay_grid.shift, 81.);
        assert_eq!(lay_grid.grid, LRect { x: 16., y: 117., w: 290., h: 174. });
        assert_eq!(lay_grid.page_grid_btn, LRect { x: 230., y: 87., w: 24., h: 24. });
        assert_eq!(lay_grid.page_stats_btn, LRect { x: 254., y: 87., w: 24., h: 24. });
        assert_eq!(lay_grid.list_mode_btn, LRect { x: 282., y: 87., w: 24., h: 24. });
        assert_eq!(lay_grid.close_btn, LRect { x: 275., y: 302., w: 32., h: 32. });
        assert_eq!(lay_grid.stats_lines, 20);
        let tr = lay_grid.transform(classic, [1200., 900.]);

        // Grid page draws 4-tile background, aspect-fits classic item .dc6 icon, and reports cell clicks.
        let items = [Item { id: 77, label: "Charm", size: [1, 1], location: Location::Bag { column: 3, row: 2 }, icon: Some("invchm") }];
        let contents = [PageContents::new(6, &items)];
        let grid_bounds = tabs.side_panel_grid_bounds_in_mode(&h.assets, classic, [1200., 900.]).unwrap();
        let cell_3_2 = [grid_bounds.x + grid_bounds.w * 3.5 / 10., grid_bounds.y + grid_bounds.h * 2.5 / 6.];
        let mut st = UiState::default();
        {
            let inp = input(cell_3_2, true, true, false);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            assert_eq!(tabs.draw_side_panel(&mut ui, &contents, &[]), None);
        }
        {
            let inp = input(cell_3_2, false, false, true);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            assert_eq!(tabs.draw_side_panel(&mut ui, &contents, &[]), Some(SidePanelEvent::Cell(PageClick { page: 6, x: 3, y: 2 })));
            let hovered = tabs.hovered_side_item().expect("hovered classic item");
            assert_eq!((hovered.0, hovered.1), (6, 77));
            let (list, _, _) = ui.finish();
            let bg_quads = list.quads.iter().filter(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name == "classic_grid_bg")).count();
            assert_eq!(bg_quads, 4, "4-tile classic grid background");
            let item_quad = list.quads.iter().find(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name == "classic_charm")).expect("classic item quad");
            let cell_area = hovered.2;
            assert!(item_quad.dst[2] <= cell_area.w + 0.01 && item_quad.dst[3] <= cell_area.h + 0.01, "aspect-fitted inside cell");
            assert!(((item_quad.dst[2] / item_quad.dst[3]) - 2.0).abs() < 0.05, "2:1 aspect preserved");
        }

        // Click PageStats -> switches to Stats page with shift=0, hidden grid, ListMode visible, Close at (275, 383).
        let stats_btn = tr.rect(lay_grid.page_stats_btn).center();
        {
            let inp = input(stats_btn, true, true, false);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            tabs.draw_side_panel(&mut ui, &contents, &[]);
        }
        {
            let inp = input(stats_btn, false, false, true);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            tabs.draw_side_panel(&mut ui, &contents, &[]);
        }
        assert_eq!(tabs.classic_page(), ClassicSidePage::Stats);
        assert!(tabs.side_panel_grid_bounds_in_mode(&h.assets, classic, [1200., 900.]).is_none());
        let lay_stats = tabs.classic_side_panel_layout(&h.assets, classic).unwrap();
        assert_eq!(lay_stats.shift, 0.);
        assert_eq!(lay_stats.close_btn, LRect { x: 275., y: 383., w: 32., h: 32. });

        // Click ListMode at x=282 on Stats page -> toggles SummaryMode::ByItem and draws 4-tile stats bg.
        let list_mode_c = tr.rect(lay_stats.list_mode_btn).center();
        {
            let inp = input(list_mode_c, true, true, false);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            tabs.draw_side_panel(&mut ui, &contents, &[]);
        }
        {
            let inp = input(list_mode_c, false, false, true);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            assert_eq!(tabs.draw_side_panel(&mut ui, &contents, &[]), Some(SidePanelEvent::SummaryMode(SummaryMode::ByItem)));
            let (list, _, _) = ui.finish();
            let bg_quads = list.quads.iter().filter(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name == "classic_stats_bg")).count();
            assert_eq!(bg_quads, 4, "4-tile classic stats background");
        }
        assert_eq!(tabs.summary_mode(), SummaryMode::ByItem);

        // Click PageGrid -> switches back to Grid page.
        let grid_btn = tr.rect(lay_stats.page_grid_btn).center();
        {
            let inp = input(grid_btn, true, true, false);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            tabs.draw_side_panel(&mut ui, &contents, &[]);
        }
        {
            let inp = input(grid_btn, false, false, true);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            tabs.draw_side_panel(&mut ui, &contents, &[]);
        }
        assert_eq!(tabs.classic_page(), ClassicSidePage::Grid);

        // Click Close on Grid page at (275, 302) -> closes panel and emits SidePanelEvent::Close.
        let close_c = tr.rect(lay_grid.close_btn).center();
        {
            let inp = input(close_c, true, true, false);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            tabs.draw_side_panel(&mut ui, &contents, &[]);
        }
        {
            let inp = input(close_c, false, false, true);
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 1600, 900).with_mode(classic);
            assert_eq!(tabs.draw_side_panel(&mut ui, &contents, &[]), Some(SidePanelEvent::Close));
        }
        assert!(!tabs.is_side_panel_open());
    }

    #[test]
    fn classic_stats_page_scrolls_20_line_localized_summary_and_draws_fallback_chrome() {
        let mut strings = HashMap::new();
        strings.insert("StatLine0".into(), "+25 to Vitality".into());
        let assets = Assets::synthetic(Default::default(), vec![box_font()], strings);
        let mut fonts = Fonts::new(&assets).expect("synthetic font");
        let classic = UiMode::classic(Rect::new(0., 0., 800., 600.), UiMode::CLASSIC_REF_SIZE);

        let mut tabs = InventoryTabs::new(vec![page(6, 16, 16, "Charms", vec![CellRect::new(0, 0, 10, 6)])]);
        tabs.set_side_panel_open(true);
        tabs.set_classic_page(ClassicSidePage::Stats);

        let mut summary = vec![SummaryLine { text: "@StatLine0".into(), kind: SummaryLineKind::Stat }];
        for i in 1..28 {
            summary.push(SummaryLine { text: format!("+{i} to All Attributes"), kind: SummaryLineKind::Stat });
        }

        let lay = tabs.classic_side_panel_layout(&assets, classic).unwrap();
        assert_eq!(lay.stats_lines, 20);
        let tr = lay.transform(classic, [800., 600.]);
        let box_center = tr.rect(lay.stats_box).center();

        // Draw without any DC6 sheets mounted -> clean fallback chrome + scrollbar for 28 > 20 lines.
        let mut st = UiState::default();
        let top_list = {
            let inp = Input { cursor: box_center, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &inp, &mut st, 800, 600).with_mode(classic);
            tabs.draw_side_panel(&mut ui, &[], &summary);
            ui.finish().0
        };
        assert!(top_list.quads.iter().any(|q| q.tint == SUMMARY_TRACK_COLOR), "scrollbar track drawn");
        assert!(top_list.quads.iter().any(|q| q.tint == SUMMARY_THUMB_COLOR), "scrollbar thumb drawn");

        // Scroll down with mouse wheel over stats box and verify scroll clamps at 8 (28 - 20).
        for _ in 0..10 {
            let inp = Input { cursor: box_center, wheel: -1, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &inp, &mut st, 800, 600).with_mode(classic);
            tabs.draw_side_panel(&mut ui, &[], &summary);
            assert!(ui.consumed);
        }
        assert!((tabs.summary_scroll - 8.).abs() < 0.01, "clamped at 28 - 20 = 8, got {}", tabs.summary_scroll);

        // Close button at (275, 383) on Stats page works in fallback chrome mode too.
        let close_c = tr.rect(lay.close_btn).center();
        {
            let inp = input(close_c, true, true, false);
            let mut ui = Ui::new(&assets, &mut fonts, &inp, &mut st, 800, 600).with_mode(classic);
            tabs.draw_side_panel(&mut ui, &[], &summary);
        }
        {
            let inp = input(close_c, false, false, true);
            let mut ui = Ui::new(&assets, &mut fonts, &inp, &mut st, 800, 600).with_mode(classic);
            assert_eq!(tabs.draw_side_panel(&mut ui, &[], &summary), Some(SidePanelEvent::Close));
        }
        assert!(!tabs.is_side_panel_open());
    }

    #[test]
    fn classic_single_page_tab_icon_dc6_item_sheet_fallback_and_tooltip_height() {
        let mut h = Harness::new();
        let classic = UiMode::classic(Rect::new(0., 0., 800., 600.), UiMode::CLASSIC_REF_SIZE);
        let tab_sheet = Sheet::solid("tab_charms", 24, 24, 3, [210, 180, 95, 255]);
        h.assets.insert_sheet_for(classic, "PANEL\\invtabs_tab_charms", tab_sheet);
        h.assets.insert_sheet_for(classic, "PANEL\\custom_charm_icon", Sheet::solid("custom_charm_icon", 28, 28, 1, [90, 200, 240, 255]));

        let mut tabs = InventoryTabs::new(vec![page(6, 16, 16, "Charms", vec![CellRect::new(0, 0, 10, 6)])]);
        tabs.set_side_panel_open(true);
        let lay = tabs.classic_side_panel_layout(&h.assets, classic).unwrap();
        let tr = lay.transform(classic, [800., 600.]);
        let tab_rect = tr.rect(LRect { x: CLASSIC_INNER_X0 + 1., y: lay.tab_row_y, w: CLASSIC_TAB_W, h: CLASSIC_TAB_H });

        // Single-page PANEL\invtabs_tab_charms renders at (17, 87) in frame 2 (selected); item falls back to ui.sheet().
        let items = [Item { id: 91, label: "Custom", size: [1, 1], location: Location::Bag { column: 0, row: 0 }, icon: Some("PANEL\\custom_charm_icon") }];
        let contents = [PageContents::new(6, &items)];
        let mut st = UiState::default();
        let inp = Input { cursor: tab_rect.center(), ..Default::default() };
        let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 800, 600).with_mode(classic);
        assert_eq!(tabs.draw_side_panel(&mut ui, &contents, &[]), None);
        let (list, _, _) = ui.finish();

        let loaded_tab = h.assets.sheet_for(classic, "PANEL\\invtabs_tab_charms").unwrap();
        let tab_quad = list
            .quads
            .iter()
            .find(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name == "tab_charms"))
            .expect("single-page invtabs_tab_charms DC6 drawn");
        assert!((tab_quad.dst[0] - tab_rect.x).abs() < 0.01 && (tab_quad.dst[1] - tab_rect.y).abs() < 0.01);
        assert_eq!(tab_quad.src, loaded_tab.frame_uv(2), "active single-page tab uses selected frame 2");
        assert!(
            list.quads.iter().any(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name == "custom_charm_icon")),
            "draw_classic_side_item resolves UI-rooted sheet via resolve_item_icon fallback"
        );

        // Tooltip drawn by draw_side_tooltip is not double-scaled in Classic mode.
        let tip_quad = list
            .quads
            .iter()
            .rev()
            .find(|q| matches!(q.tex, crate::draw::Tex::White) && q.tint == [0., 0., 0., 0.75])
            .expect("classic tab tooltip backdrop");
        assert!(tip_quad.dst[3] > 10. && tip_quad.dst[3] < 40., "classic tooltip height={} should not double-scale", tip_quad.dst[3]);

        // Second tab with DC6 sheet stays on frame 0 when idle or hovered, and uses frame 1 when pressed.
        h.assets.insert_sheet_for(classic, "PANEL\\invtabs_tab_bag2", Sheet::solid("tab_bag2", 24, 24, 3, [120, 180, 120, 255]));
        let mut multi = InventoryTabs::new(vec![
            page(6, 16, 16, "Charms", vec![CellRect::new(0, 0, 10, 6)]),
            page(7, 10, 6, "Bag2", Vec::new()),
        ]);
        multi.set_side_panel_open(true);
        let tab2_rect = tr.rect(LRect { x: CLASSIC_INNER_X0 + 1. + CLASSIC_TAB_W, y: lay.tab_row_y, w: CLASSIC_TAB_W, h: CLASSIC_TAB_H });
        let loaded_tab2 = h.assets.sheet_for(classic, "PANEL\\invtabs_tab_bag2").unwrap();
        let mut st = UiState::default();
        {
            let inp = Input { cursor: [-1., -1.], ..Default::default() };
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 800, 600).with_mode(classic);
            multi.draw_side_panel(&mut ui, &[], &[]);
            let q = ui.finish().0.quads.into_iter().find(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name == "tab_bag2")).unwrap();
            assert_eq!(q.src, loaded_tab2.frame_uv(0), "unselected idle tab uses frame 0");
        }
        {
            let inp = Input { cursor: tab2_rect.center(), ..Default::default() };
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 800, 600).with_mode(classic);
            multi.draw_side_panel(&mut ui, &[], &[]);
            let q = ui.finish().0.quads.into_iter().find(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name == "tab_bag2")).unwrap();
            assert_eq!(q.src, loaded_tab2.frame_uv(0), "unselected hovered tab stays on frame 0");
        }
        {
            let inp = Input { cursor: tab2_rect.center(), pressed: true, down: true, ..Default::default() };
            let mut ui = Ui::new(&h.assets, &mut h.fonts, &inp, &mut st, 800, 600).with_mode(classic);
            multi.draw_side_panel(&mut ui, &[], &[]);
            let q = ui.finish().0.quads.into_iter().find(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name == "tab_bag2")).unwrap();
            assert_eq!(q.src, loaded_tab2.frame_uv(1), "unselected pressed tab uses frame 1");
        }
    }

    #[test]
    fn classic_widescreen_anchors_charm_side_panel_left_and_toggle_button_right() {
        let h = Harness::new();
        let inv = classic_inv_layout();
        let mut tabs = InventoryTabs::new(vec![page(6, 16, 16, "Charms", vec![CellRect::new(0, 0, 10, 6)])]);
        tabs.set_side_panel_open(true);
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-2, "{a} vs {b}");

        let cases = [
            ([800., 600.], 80., 400.),
            ([1066., 600.], 80., 666.),
            ([960., 600.], 80., 560.),
            ([640., 480.], 0., 320.),
            ([853., 480.], 0., 533.),
        ];
        for (ref_size, want_left_x, want_right_x) in cases {
            let mode = UiMode::classic(Rect::new(0., 0., ref_size[0], ref_size[1]), ref_size);
            let side_lay = tabs.classic_side_panel_layout(&h.assets, mode).expect("classic side panel");
            near(side_lay.anchor[0], mode.classic_left_panel_anchor_x());
            let side_bounds = tabs.side_panel_bounds_in_mode(&h.assets, mode, ref_size).expect("side bounds");
            near(side_bounds.x, want_left_x);
            near(side_bounds.right(), want_left_x + 320.);

            let toggle = tabs.toggle_button_rect_in_mode(&h.assets, &inv, mode, ref_size).expect("toggle rect");
            near(toggle.x, want_right_x + CLASSIC_TOGGLE_AT[0]);
            near(toggle.w, CLASSIC_TOGGLE_SIZE[0]);
            assert!(toggle.x >= want_right_x && toggle.right() <= want_right_x + 320.);
        }
    }
}
