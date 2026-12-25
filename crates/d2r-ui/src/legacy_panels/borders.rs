//! Classic `800x600` (and `640x480`) side-panel border chrome (`800borderframe.dc6`),
//! canonical left/right `320x432` content rectangles, close buttons, and shared
//! classic grid/item drawing helpers.

use crate::assets::Files;
use crate::draw::{DrawList, Rect};
use crate::legacy_assets::{
    draw_legacy_text, draw_solid_rect, draw_sprite_frame, draw_sprite_frame_in_rect, paths,
    ClassicFontId, ClassicTextColor, LegacySprite, LegacyTextAlign, LegacyUiAssets, LegacyUiRect,
    LegacyUiSpace,
};

/// Native classic `800x600` canvas dimensions.
pub const CLASSIC_W: f32 = 800.0;
pub const CLASSIC_H: f32 = 600.0;

/// Width and height of every classic side panel's inner content area (`320x432`).
pub const PANEL_W: f32 = 320.0;
pub const PANEL_H: f32 = 432.0;

/// Classic item cell dimensions (`_profilesd.json` `ItemCellSize: {29, 29}`).
pub const ITEM_CELL_SIZE: f32 = 29.0;

/// Top Y coordinate of the classic `800x600` bottom HUD bar (`800ctrlpnl7.dc6`, `55px` tall).
/// Every classic side panel (`y = 60..492`) and its interactive controls sit strictly above this line.
pub const HUD_BAR_TOP_Y: f32 = 545.0;

/// Top Y coordinate of the classic `800x600` life/mana orb housings (`104px` tall, `y = 496..600`).
pub const HUD_ORB_TOP_Y: f32 = 496.0;

/// Standard classic `buysellbtn.dc6` button dimensions (`32x32`).
pub const BUYSELL_BTN_SIZE: f32 = 32.0;

/// Standard `buysellbtn.dc6` frame pairs `(normal, pressed)`.
pub const BTN_BLANK: (usize, usize) = (0, 1);
pub const BTN_BUY: (usize, usize) = (2, 3);
pub const BTN_SELL: (usize, usize) = (4, 5);
pub const BTN_REPAIR: (usize, usize) = (6, 7);
pub const BTN_CLOSE: (usize, usize) = (10, 11);
pub const BTN_LEFT_ARROW: (usize, usize) = (12, 13);
pub const BTN_RIGHT_ARROW: (usize, usize) = (14, 15);
pub const BTN_ACCEPT: (usize, usize) = (16, 17);
pub const BTN_REPAIR_ALL: (usize, usize) = (18, 19);

/// Side of the classic `800x600` screen a panel occupies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelSide {
    Left,
    Right,
}

/// Classic `320x432` content rectangle for the left or right side panel.
///
/// Matches the installed SD layouts (`anchor: (0.5, 0.5)`, left `(-320, -240)`,
/// right `(0, -240)`):
/// - At `800x600`: left = `(80, 60, 320, 432)`, right = `(400, 60, 320, 432)`.
/// - At `640x480`: left = `(0, 0, 320, 432)`, right = `(320, 0, 320, 432)`.
#[inline]
pub fn panel_rect(space: &LegacyUiSpace, side: PanelSide) -> LegacyUiRect {
    let [cw, ch] = space.src_size();
    let (x, y) = if space.is_640() {
        let x = match side {
            PanelSide::Left => 0.0,
            PanelSide::Right => (cw - PANEL_W).max(0.0),
        };
        (x, 0.0)
    } else {
        let half_base = CLASSIC_W * 0.5;
        let x = match side {
            PanelSide::Left => (half_base - PANEL_W).min((cw - PANEL_W).max(0.0)),
            PanelSide::Right => (cw - half_base).max(half_base),
        };
        (x, ch * 0.5 - 240.0)
    };
    LegacyUiRect::new(x, y, PANEL_W, PANEL_H)
}

/// Outer `400x545` side-frame region (including the `800borderframe.dc6` stone border)
/// for `side`, clipped strictly above [`HUD_BAR_TOP_Y`] (`545`) so it never overlaps the
/// bottom HUD bar.
#[inline]
pub fn side_frame_rect(space: &LegacyUiSpace, side: PanelSide) -> LegacyUiRect {
    let [cw, ch] = space.src_size();
    let hud_top = if space.is_640() {
        (ch - 55.0).max(PANEL_H)
    } else {
        HUD_BAR_TOP_Y.min(ch)
    };
    let frame_w = if space.is_640() {
        PANEL_W.min(cw)
    } else {
        (CLASSIC_W * 0.5).min(cw * 0.5)
    };
    let x = match side {
        PanelSide::Left => 0.0,
        PanelSide::Right => (cw - frame_w).max(0.0),
    };
    LegacyUiRect::new(x, 0.0, frame_w, hud_top)
}

/// Translates a panel-local `(x, y, w, h)` rect into classic canvas coordinates.
#[inline]
pub fn local_rect(origin: [f32; 2], x: f32, y: f32, w: f32, h: f32) -> LegacyUiRect {
    LegacyUiRect::new(origin[0] + x, origin[1] + y, w, h)
}

/// Draws the `800x600` stone border chrome (`data/global/ui/panel/800borderframe.dc6`)
/// surrounding an open left and/or right side panel (`panelborderspanel.json`).
///
/// Exact verified frame placements in `800x600` coordinates:
/// - Left (`leftStartFrame = 0`):
///   - `f0` (`256x256`) at `(0, 0)`
///   - `f1` (`144x66`) at `(256, 0)`
///   - `f2` (`85x231`) at `(0, 256)`
///   - `f3` (`256x71`) at `(0, 487)`
///   - `f4` (`145x71`) at `(256, 487)`
/// - Right (`rightStartFrame = 5`):
///   - `f5` (`145x66`) at `(400, 0)`
///   - `f6` (`256x256`) at `(544, 0)`
///   - `f7` (`87x231`) at `(713, 256)`
///   - `f8` (`256x71`) at `(400, 487)`
///   - `f9` (`145x71`) at `(655, 487)`
///
/// Returns the swapchain-pixel click-catcher rects (`panelborderspanel.json`) to add to
/// world occlusion.
pub fn draw_border_frame(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    left_open: bool,
    right_open: bool,
) -> Vec<Rect> {
    let mut catchers = Vec::new();
    if !left_open && !right_open {
        return catchers;
    }

    if space.is_640() {
        if left_open {
            catchers.push(space.rect_to_screen(panel_rect(space, PanelSide::Left)));
        }
        if right_open {
            catchers.push(space.rect_to_screen(panel_rect(space, PanelSide::Right)));
        }
        return catchers;
    }

    let sprite = assets.sprite(files, paths::BORDER_FRAME_800);
    let white = [1.0, 1.0, 1.0, 1.0];

    if left_open {
        if let Some(ref sp) = sprite {
            draw_sprite_frame(list, space, sp, 0, [0.0, 0.0], white);
            draw_sprite_frame(list, space, sp, 1, [256.0, 0.0], white);
            draw_sprite_frame(list, space, sp, 2, [0.0, 256.0], white);
            draw_sprite_frame(list, space, sp, 3, [0.0, 487.0], white);
            draw_sprite_frame(list, space, sp, 4, [256.0, 487.0], white);
        } else {
            // Deterministic fallback border slabs when CASC is unavailable in pure CPU tests.
            let stone = [0.16, 0.14, 0.12, 0.96];
            draw_solid_rect(list, space, LegacyUiRect::new(0.0, 0.0, 400.0, 60.0), stone);
            draw_solid_rect(list, space, LegacyUiRect::new(0.0, 60.0, 80.0, 432.0), stone);
            draw_solid_rect(list, space, LegacyUiRect::new(0.0, 492.0, 400.0, 53.0), stone);
        }
        catchers.push(space.rect_to_screen(side_frame_rect(space, PanelSide::Left)));
    }

    if right_open {
        let dx = (space.src_size()[0] - CLASSIC_W).max(0.0);
        if let Some(ref sp) = sprite {
            draw_sprite_frame(list, space, sp, 5, [400.0 + dx, 0.0], white);
            draw_sprite_frame(list, space, sp, 6, [544.0 + dx, 0.0], white);
            draw_sprite_frame(list, space, sp, 7, [713.0 + dx, 256.0], white);
            draw_sprite_frame(list, space, sp, 8, [400.0 + dx, 487.0], white);
            draw_sprite_frame(list, space, sp, 9, [655.0 + dx, 487.0], white);
        } else {
            let stone = [0.16, 0.14, 0.12, 0.96];
            draw_solid_rect(list, space, LegacyUiRect::new(400.0 + dx, 0.0, 400.0, 60.0), stone);
            draw_solid_rect(list, space, LegacyUiRect::new(720.0 + dx, 60.0, 80.0, 432.0), stone);
            draw_solid_rect(list, space, LegacyUiRect::new(400.0 + dx, 492.0, 400.0, 53.0), stone);
        }
        catchers.push(space.rect_to_screen(side_frame_rect(space, PanelSide::Right)));
    }

    catchers
}

/// Draws a classic `buysellbtn.dc6` button (or solid fallback) at `rect`, returning whether
/// the pointer hovers or clicks it.
#[allow(clippy::too_many_arguments)]
pub fn draw_buysell_button(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    rect: LegacyUiRect,
    frames: (usize, usize),
    cursor_legacy: Option<[f32; 2]>,
    down: bool,
    clicked: bool,
    enabled: bool,
) -> (bool, bool) {
    let hovered = enabled && cursor_legacy.is_some_and(|p| rect.contains(p));
    let frame = if hovered && down { frames.1 } else { frames.0 };
    let tint = if !enabled {
        [0.45, 0.45, 0.45, 1.0]
    } else if hovered {
        [1.1, 1.1, 1.1, 1.0]
    } else {
        [1.0, 1.0, 1.0, 1.0]
    };

    if let Some(sp) = assets.sprite(files, paths::BUY_SELL_BTN) {
        draw_sprite_frame_in_rect(list, space, &sp, frame, rect, tint);
    } else {
        let bg = if !enabled {
            [0.14, 0.12, 0.11, 0.95]
        } else if hovered && down {
            [0.36, 0.25, 0.16, 0.98]
        } else if hovered {
            [0.30, 0.23, 0.16, 0.98]
        } else {
            [0.22, 0.18, 0.14, 0.96]
        };
        draw_solid_rect(list, space, rect, bg);
    }

    (hovered, hovered && clicked)
}

/// Draws a classic close `X` button (`buysellbtn.dc6` frames 10..11) at `rect`.
#[allow(clippy::too_many_arguments)]
pub fn draw_close_button(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    rect: LegacyUiRect,
    cursor_legacy: Option<[f32; 2]>,
    down: bool,
    clicked: bool,
) -> bool {
    let (_, hit) = draw_buysell_button(
        list,
        space,
        assets,
        files,
        rect,
        BTN_CLOSE,
        cursor_legacy,
        down,
        clicked,
        true,
    );
    hit
}

/// Draws a sprite button from an arbitrary classic `.dc6` path, returning `(hovered, clicked)`.
#[allow(clippy::too_many_arguments)]
pub fn draw_dc6_button(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    path: &str,
    rect: LegacyUiRect,
    normal_frame: usize,
    pressed_frame: usize,
    cursor_legacy: Option<[f32; 2]>,
    down: bool,
    clicked: bool,
    enabled: bool,
) -> (bool, bool) {
    let hovered = enabled && cursor_legacy.is_some_and(|p| rect.contains(p));
    let frame = if hovered && down {
        pressed_frame
    } else {
        normal_frame
    };
    let tint = if !enabled {
        [0.45, 0.45, 0.45, 1.0]
    } else {
        [1.0, 1.0, 1.0, 1.0]
    };

    if let Some(sp) = assets.sprite(files, path) {
        draw_sprite_frame_in_rect(list, space, &sp, frame, rect, tint);
    } else {
        let bg = if !enabled {
            [0.14, 0.12, 0.11, 0.95]
        } else if hovered {
            [0.32, 0.26, 0.18, 0.95]
        } else {
            [0.20, 0.16, 0.13, 0.95]
        };
        draw_solid_rect(list, space, rect, bg);
    }
    (hovered, hovered && clicked)
}

/// Draws a standard 2x2 tiled `320x432` classic panel backdrop, falling back to a dark stone
/// fill in pure CPU test fixtures without CASC.
pub fn draw_panel_backdrop(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    path: &str,
    first_frame: usize,
    panel: LegacyUiRect,
) {
    if let Some(sp) = assets.sprite(files, path) {
        if crate::legacy_assets::draw_2x2_panel_tiles(
            list,
            space,
            &sp,
            first_frame,
            [panel.x, panel.y],
            [1.0, 1.0, 1.0, 1.0],
        )
        .is_some()
        {
            return;
        }
    }
    draw_solid_rect(list, space, panel, [0.10, 0.09, 0.08, 0.96]);
}

/// Draws classic bitmap text centered vertically inside `rect`.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_in_box(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    font_id: ClassicFontId,
    text: &str,
    rect: LegacyUiRect,
    color: ClassicTextColor,
    align: LegacyTextAlign,
) {
    if text.is_empty() {
        return;
    }
    let Some(font) = assets.font(files, font_id) else {
        return;
    };
    let lh = font.line_height();
    let y = rect.y + ((rect.h - lh) * 0.5).max(0.0);
    let x = match align {
        LegacyTextAlign::Left => rect.x,
        LegacyTextAlign::Center => rect.x + rect.w * 0.5,
        LegacyTextAlign::Right => rect.right(),
    };
    draw_legacy_text(list, space, &font, text, [x, y], color, align, 1.0);
}

/// Classic item quality highlight color (translucent cell backdrop).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LegacyItemQuality {
    #[default]
    Normal,
    Magic,
    Rare,
    Unique,
    Set,
    Crafted,
    Unusable,
}

impl LegacyItemQuality {
    /// Translucent cell highlight RGBA behind a classic item sprite.
    pub const fn cell_tint(self) -> [f32; 4] {
        match self {
            Self::Normal => [0.06, 0.14, 0.30, 0.38],
            Self::Magic => [0.12, 0.20, 0.56, 0.44],
            Self::Rare => [0.48, 0.44, 0.10, 0.40],
            Self::Unique => [0.46, 0.36, 0.18, 0.44],
            Self::Set => [0.10, 0.44, 0.16, 0.42],
            Self::Crafted => [0.52, 0.28, 0.08, 0.42],
            Self::Unusable => [0.56, 0.08, 0.08, 0.52],
        }
    }
}

/// Classic item descriptor shared by Inventory, Stash, Horadric Cube, Vendor, Trade, and Mercenary panels.
#[derive(Clone, Debug)]
pub struct LegacyGridItem<'a> {
    pub id: u32,
    pub label: &'a str,
    /// Footprint in classic `29x29` cells `[cols, rows]`.
    pub size: [u8; 2],
    /// Classic `data/global/items/<invfile>.dc6` stem (or full CASC path).
    pub invfile: Option<&'a str>,
    pub quality: LegacyItemQuality,
    pub ethereal: bool,
    pub unusable: bool,
    pub socketed: bool,
    pub quantity: Option<u32>,
}

/// Computes the classic pixel rectangle of a grid cell footprint `[col..col+w, row..row+h]`.
#[inline]
pub fn grid_item_rect(
    grid_origin: [f32; 2],
    col: u8,
    row: u8,
    size: [u8; 2],
) -> LegacyUiRect {
    LegacyUiRect::new(
        grid_origin[0] + f32::from(col) * ITEM_CELL_SIZE,
        grid_origin[1] + f32::from(row) * ITEM_CELL_SIZE,
        f32::from(size[0].max(1)) * ITEM_CELL_SIZE,
        f32::from(size[1].max(1)) * ITEM_CELL_SIZE,
    )
}

/// Hit-tests a classic pixel point against an item grid of `cols x rows` cells (`29x29` each).
#[inline]
pub fn hit_test_grid(
    grid_origin: [f32; 2],
    cols: u8,
    rows: u8,
    point_legacy: [f32; 2],
) -> Option<(u8, u8)> {
    if cols == 0 || rows == 0 {
        return None;
    }
    let rx = point_legacy[0] - grid_origin[0];
    let ry = point_legacy[1] - grid_origin[1];
    let total_w = f32::from(cols) * ITEM_CELL_SIZE;
    let total_h = f32::from(rows) * ITEM_CELL_SIZE;
    if rx < 0.0 || ry < 0.0 || rx >= total_w || ry >= total_h {
        return None;
    }
    let col = ((rx / ITEM_CELL_SIZE).floor() as u8).min(cols - 1);
    let row = ((ry / ITEM_CELL_SIZE).floor() as u8).min(rows - 1);
    Some((col, row))
}

/// Draws a classic item cell backdrop, authentic `data/global/items/*.dc6` sprite, socket gem
/// indicator, and optional stack quantity badge inside `rect`.
#[allow(clippy::too_many_arguments)]
pub fn draw_classic_item(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    item: &LegacyGridItem<'_>,
    rect: LegacyUiRect,
    hovered: bool,
) {
    let backdrop = if item.unusable {
        LegacyItemQuality::Unusable.cell_tint()
    } else if hovered {
        [0.14, 0.44, 0.16, 0.46]
    } else {
        item.quality.cell_tint()
    };
    draw_solid_rect(list, space, rect, backdrop);

    let tint = if item.ethereal {
        [1.0, 1.0, 1.0, 0.58]
    } else {
        [1.0, 1.0, 1.0, 1.0]
    };

    let drawn_sprite = item.invfile.and_then(|stem| {
        let sp: std::sync::Arc<LegacySprite> = assets.item_sprite(files, stem)?;
        let f = sp.frame(0)?;
        let fw = f.width as f32;
        let fh = f.height as f32;
        let px = rect.x + ((rect.w - fw) * 0.5).floor();
        let py = rect.y + ((rect.h - fh) * 0.5).floor();
        draw_sprite_frame(list, space, &sp, 0, [px, py], tint)
    });

    if drawn_sprite.is_none() {
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            item.label,
            rect,
            ClassicTextColor::White,
            LegacyTextAlign::Center,
        );
    }

    if item.socketed && hovered {
        if let Some(gem) = assets.sprite(files, paths::GEM_SOCKET) {
            let gx = rect.x + ((rect.w - 28.0) * 0.5).max(0.0);
            let gy = rect.y + ((rect.h - 28.0) * 0.5).max(0.0);
            draw_sprite_frame(list, space, &gem, 0, [gx, gy], [1.0, 1.0, 1.0, 0.65]);
        }
    }

    if let Some(qty) = item.quantity {
        let q = qty.to_string();
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            &q,
            LegacyUiRect::new(rect.x + 2.0, rect.bottom() - 12.0, rect.w - 4.0, 11.0),
            ClassicTextColor::White,
            LegacyTextAlign::Left,
        );
    }
}
