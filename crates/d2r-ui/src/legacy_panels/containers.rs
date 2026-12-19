//! Classic `800x600` Container & Merchant Left Panels:
//! - Stash (`bankexpansionlayout.json` / `bankoriginallayout.json`)
//! - Horadric Cube (`horadriccubelayout.json`)
//! - Vendor Shop (`vendorpanellayout.json`)
//! - Player Trade (`tradelayout.json`)

use crate::assets::Files;
use crate::character_panel::grouped_thousands;
use crate::draw::DrawList;
use crate::legacy_assets::{
    draw_solid_rect, draw_sprite_frame_in_rect, paths, ClassicFontId, ClassicTextColor,
    LegacyTextAlign, LegacyUiAssets, LegacyUiRect, LegacyUiSpace,
};
use crate::vendor_panel::VendorMode;

use super::borders::{
    draw_buysell_button, draw_classic_item, draw_close_button, draw_dc6_button,
    draw_panel_backdrop, draw_text_in_box, grid_item_rect, hit_test_grid, local_rect, panel_rect,
    LegacyGridItem, PanelSide, BTN_ACCEPT, BTN_BUY, BTN_LEFT_ARROW, BTN_REPAIR, BTN_REPAIR_ALL,
    BTN_RIGHT_ARROW, BTN_SELL, BUYSELL_BTN_SIZE, ITEM_CELL_SIZE,
};
use super::{LegacyHoveredItem, LegacyPanelInput, LegacyPanelKind, LegacyPanelsHit};

/// Placed item inside a 2D container grid (`column`, `row`).
#[derive(Clone, Debug)]
pub struct LegacyContainerItem<'a> {
    pub item: LegacyGridItem<'a>,
    pub column: u8,
    pub row: u8,
}

fn container_item_at<'a>(
    items: &'a [LegacyContainerItem<'a>],
    col: u8,
    row: u8,
) -> Option<&'a LegacyContainerItem<'a>> {
    items.iter().find(|entry| {
        col >= entry.column
            && col < entry.column.saturating_add(entry.item.size[0].max(1))
            && row >= entry.row
            && row < entry.row.saturating_add(entry.item.size[1].max(1))
    })
}

#[allow(clippy::too_many_arguments)]
fn draw_grid_items(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    grid_origin: [f32; 2],
    cols: u8,
    rows: u8,
    items: &[LegacyContainerItem<'_>],
    cursor_legacy: Option<[f32; 2]>,
) -> (Option<(u8, u8)>, Option<LegacyHoveredItem>) {
    let hovered_cell = cursor_legacy.and_then(|p| hit_test_grid(grid_origin, cols, rows, p));
    let mut hovered_item = None;

    for entry in items {
        if entry.column >= cols || entry.row >= rows {
            continue;
        }
        let rect = grid_item_rect(grid_origin, entry.column, entry.row, entry.item.size);
        let is_hovered = hovered_cell.is_some_and(|(hc, hr)| {
            hc >= entry.column
                && hc < entry.column.saturating_add(entry.item.size[0].max(1))
                && hr >= entry.row
                && hr < entry.row.saturating_add(entry.item.size[1].max(1))
        });
        draw_classic_item(list, space, assets, files, &entry.item, rect, is_hovered);
        if is_hovered {
            hovered_item = Some(LegacyHoveredItem {
                item_id: entry.item.id,
                anchor_screen: space.rect_to_screen(rect),
            });
        }
    }

    (hovered_cell, hovered_item)
}

// ---------------------------------------------------------------- Stash (Bank)

/// Tab dimensions in `buyselltabs.dc6` (`79x31`).
pub const BUYSELL_TAB_W: f32 = 79.0;
pub const BUYSELL_TAB_H: f32 = 31.0;

/// Per-frame state for the classic Stash panel.
#[derive(Clone, Debug, Default)]
pub struct LegacyStashFrame<'a> {
    pub expansion: bool,
    /// Stash grid size (`[10, 10]` expanded, `[6, 8]` LoD classic, `[6, 4]` non-LoD classic).
    pub grid_size: [u8; 2],
    pub tab_labels: &'a [&'a str],
    pub active_tab: usize,
    pub show_page_nav: bool,
    pub page_label: &'a str,
    pub gold_bank: Option<u32>,
    pub gold_max_label: &'a str,
    pub items: &'a [LegacyContainerItem<'a>],
}

/// Returns the classic grid origin `[x, y]` for the Stash panel.
#[inline]
pub fn stash_grid_origin(panel: LegacyUiRect, expansion: bool, grid_size: [u8; 2]) -> [f32; 2] {
    if !expansion && grid_size == [6, 4] {
        [panel.x + 74.0, panel.y + 273.0]
    } else if grid_size[0] <= 6 && grid_size[1] <= 8 {
        // Center 6x8 classic LoD stash inside the 10x10 frame area
        [panel.x + 73.0, panel.y + 92.0]
    } else {
        [panel.x + 15.0, panel.y + 63.0]
    }
}

/// Returns the classic close button rect for the Stash panel.
#[inline]
pub fn stash_close_rect(panel: LegacyUiRect, expansion: bool) -> LegacyUiRect {
    let (x, y) = if expansion {
        (272.0, 384.0)
    } else {
        (275.0, 383.0)
    };
    local_rect([panel.x, panel.y], x, y, BUYSELL_BTN_SIZE, BUYSELL_BTN_SIZE)
}

/// Draws the classic Stash panel on the left `320x432` half.
pub fn draw_stash_panel(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyStashFrame<'_>,
    input: &LegacyPanelInput,
) -> (LegacyUiRect, Option<LegacyPanelsHit>, Option<LegacyHoveredItem>) {
    let panel = panel_rect(space, PanelSide::Left);
    let o = [panel.x, panel.y];
    let mut hit = None;

    let grid = if frame.grid_size[0] == 0 || frame.grid_size[1] == 0 {
        if frame.expansion {
            [10, 10]
        } else {
            [6, 4]
        }
    } else {
        frame.grid_size
    };

    let bg_path = if !frame.expansion && grid == [6, 4] {
        paths::BANK
    } else if grid == [6, 8] {
        paths::TRADE_STASH
    } else {
        paths::EXPANDED_STASH
    };
    draw_panel_backdrop(list, space, assets, files, bg_path, 0, panel);

    // Optional stash tabs (`buyselltabs.dc6`)
    let tabs_sp = assets.sprite(files, paths::BUY_SELL_TABS);
    for (idx, &label) in frame.tab_labels.iter().take(4).enumerate() {
        let rect = local_rect(
            o,
            2.0 + (idx as f32) * BUYSELL_TAB_W,
            2.0,
            BUYSELL_TAB_W,
            BUYSELL_TAB_H,
        );
        let active = idx == frame.active_tab;
        let hovered = input.cursor_legacy.is_some_and(|p| rect.contains(p));
        let frame_idx = if active { idx } else { 4 + idx };
        if let Some(ref sp) = tabs_sp {
            draw_sprite_frame_in_rect(list, space, sp, frame_idx, rect, [1.0; 4]);
        } else {
            draw_solid_rect(
                list,
                space,
                rect,
                if active {
                    [0.32, 0.25, 0.16, 0.96]
                } else {
                    [0.16, 0.13, 0.10, 0.96]
                },
            );
        }
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            label,
            rect,
            if active {
                ClassicTextColor::Gold
            } else {
                ClassicTextColor::White
            },
            LegacyTextAlign::Center,
        );
        if hovered && input.clicked {
            hit = Some(LegacyPanelsHit::StashTab(idx));
        }
    }

    // Max gold header
    if !frame.gold_max_label.is_empty() {
        let max_y = if !frame.expansion && grid == [6, 4] {
            245.0
        } else {
            35.0
        };
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            frame.gold_max_label,
            local_rect(o, 78.0, max_y, 164.0, 18.0),
            ClassicTextColor::Gold,
            LegacyTextAlign::Center,
        );
    }

    // Stash item grid
    let origin = stash_grid_origin(panel, frame.expansion, grid);
    let (hovered_cell, hovered_item) = draw_grid_items(
        list,
        space,
        assets,
        files,
        origin,
        grid[0],
        grid[1],
        frame.items,
        input.cursor_legacy,
    );
    if let Some((col, row)) = hovered_cell {
        if input.clicked || input.secondary_clicked {
            let item_id = container_item_at(frame.items, col, row).map(|e| e.item.id);
            hit = Some(LegacyPanelsHit::StashCell {
                column: col,
                row,
                item_id,
                secondary: input.secondary_clicked && !input.clicked,
                shift: input.shift,
                ctrl: input.ctrl,
            });
        }
    }

    // Gold withdraw coin button & gold amount
    let (gold_btn_pos, gold_txt_pos) = if !frame.expansion && grid == [6, 4] {
        ([75.0, 218.0], [165.0, 220.0])
    } else {
        ([15.0, 357.0], [40.0, 358.0])
    };
    let gold_btn = local_rect(o, gold_btn_pos[0], gold_btn_pos[1], 20.0, 18.0);
    let (_, gold_clicked) = draw_dc6_button(
        list,
        space,
        assets,
        files,
        paths::GOLD_COIN_BTN,
        gold_btn,
        0,
        1,
        input.cursor_legacy,
        input.down,
        input.clicked,
        true,
    );
    if gold_clicked {
        hit = Some(LegacyPanelsHit::StashGoldWithdraw);
    }
    if let Some(gold) = frame.gold_bank {
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            &grouped_thousands(gold),
            local_rect(o, gold_txt_pos[0], gold_txt_pos[1], 140.0, 18.0),
            ClassicTextColor::White,
            LegacyTextAlign::Left,
        );
    }

    // Shared stash left/right page arrows
    if frame.show_page_nav {
        let prev_rect = local_rect(o, 15.0, 385.0, BUYSELL_BTN_SIZE, BUYSELL_BTN_SIZE);
        let (_, prev_click) = draw_buysell_button(
            list,
            space,
            assets,
            files,
            prev_rect,
            BTN_LEFT_ARROW,
            input.cursor_legacy,
            input.down,
            input.clicked,
            true,
        );
        if prev_click {
            hit = Some(LegacyPanelsHit::StashPagePrev);
        }

        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::FontFormal10,
            frame.page_label,
            local_rect(o, 57.0, 390.0, 105.0, 23.0),
            ClassicTextColor::Gold,
            LegacyTextAlign::Center,
        );

        let next_rect = local_rect(o, 168.0, 385.0, BUYSELL_BTN_SIZE, BUYSELL_BTN_SIZE);
        let (_, next_click) = draw_buysell_button(
            list,
            space,
            assets,
            files,
            next_rect,
            BTN_RIGHT_ARROW,
            input.cursor_legacy,
            input.down,
            input.clicked,
            true,
        );
        if next_click {
            hit = Some(LegacyPanelsHit::StashPageNext);
        }
    }

    // Close button
    if draw_close_button(
        list,
        space,
        assets,
        files,
        stash_close_rect(panel, frame.expansion),
        input.cursor_legacy,
        input.down,
        input.clicked,
    ) {
        hit = Some(LegacyPanelsHit::Close(LegacyPanelKind::Stash));
    }

    (panel, hit, hovered_item)
}

// ---------------------------------------------------------------- Horadric Cube

/// Classic Horadric Cube `3x4` grid origin (`horadriccubelayout.json`).
pub const CUBE_GRID_ORIGIN: [f32; 2] = [118.0, 139.0];
pub const CUBE_COLS: u8 = 3;
pub const CUBE_ROWS: u8 = 4;
pub const CUBE_TRANSMUTE_POS: [f32; 2] = [144.0, 260.0];
pub const CUBE_CLOSE_POS: [f32; 2] = [275.0, 383.0];

/// Per-frame state for the classic Horadric Cube panel.
#[derive(Clone, Debug, Default)]
pub struct LegacyCubeFrame<'a> {
    pub items: &'a [LegacyContainerItem<'a>],
    pub transmute_ready: bool,
}

/// Returns the classic Transmute button rect (`miniconvert.dc6`, `32x32`).
#[inline]
pub fn cube_transmute_rect(panel: LegacyUiRect) -> LegacyUiRect {
    local_rect(
        [panel.x, panel.y],
        CUBE_TRANSMUTE_POS[0],
        CUBE_TRANSMUTE_POS[1],
        BUYSELL_BTN_SIZE,
        BUYSELL_BTN_SIZE,
    )
}

/// Returns the classic close button rect for the Horadric Cube.
#[inline]
pub fn cube_close_rect(panel: LegacyUiRect) -> LegacyUiRect {
    local_rect(
        [panel.x, panel.y],
        CUBE_CLOSE_POS[0],
        CUBE_CLOSE_POS[1],
        BUYSELL_BTN_SIZE,
        BUYSELL_BTN_SIZE,
    )
}

/// Draws the classic Horadric Cube panel on the left `320x432` half.
pub fn draw_cube_panel(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyCubeFrame<'_>,
    input: &LegacyPanelInput,
) -> (LegacyUiRect, Option<LegacyPanelsHit>, Option<LegacyHoveredItem>) {
    let panel = panel_rect(space, PanelSide::Left);
    let o = [panel.x, panel.y];
    let mut hit = None;

    draw_panel_backdrop(list, space, assets, files, paths::CUBE, 0, panel);

    let grid_origin = [o[0] + CUBE_GRID_ORIGIN[0], o[1] + CUBE_GRID_ORIGIN[1]];
    let (hovered_cell, hovered_item) = draw_grid_items(
        list,
        space,
        assets,
        files,
        grid_origin,
        CUBE_COLS,
        CUBE_ROWS,
        frame.items,
        input.cursor_legacy,
    );
    if let Some((col, row)) = hovered_cell {
        if input.clicked || input.secondary_clicked {
            let item_id = container_item_at(frame.items, col, row).map(|e| e.item.id);
            hit = Some(LegacyPanelsHit::CubeCell {
                column: col,
                row,
                item_id,
                secondary: input.secondary_clicked && !input.clicked,
            });
        }
    }

    // Transmute button (`miniconvert.dc6`)
    let (_, transmute_click) = draw_dc6_button(
        list,
        space,
        assets,
        files,
        paths::MINI_CONVERT,
        cube_transmute_rect(panel),
        0,
        1,
        input.cursor_legacy,
        input.down,
        input.clicked,
        frame.transmute_ready,
    );
    if transmute_click {
        hit = Some(LegacyPanelsHit::CubeTransmute);
    }

    if draw_close_button(
        list,
        space,
        assets,
        files,
        cube_close_rect(panel),
        input.cursor_legacy,
        input.down,
        input.clicked,
    ) {
        hit = Some(LegacyPanelsHit::Close(LegacyPanelKind::Cube));
    }

    (panel, hit, hovered_item)
}

// ---------------------------------------------------------------- Vendor Shop

/// Classic Vendor `10x10` grid origin (`vendorpanellayout.json`).
pub const VENDOR_GRID_ORIGIN: [f32; 2] = [16.0, 63.0];
pub const VENDOR_COLS: u8 = 10;
pub const VENDOR_ROWS: u8 = 10;

/// Vendor bottom button X coordinates (uniform 52px cadence at `y = 385`).
pub const VENDOR_BTN_Y: f32 = 385.0;
pub const VENDOR_REPAIR_ALL_X: f32 = 64.0;
pub const VENDOR_BUY_X: f32 = 116.0;
pub const VENDOR_SELL_X: f32 = 168.0;
pub const VENDOR_REPAIR_OR_REFRESH_X: f32 = 220.0;
pub const VENDOR_CLOSE_X: f32 = 272.0;

/// Per-frame state for the classic Vendor Shop panel.
#[derive(Clone, Debug)]
pub struct LegacyVendorFrame<'a> {
    pub mode: VendorMode,
    pub active_tab: usize,
    pub available_tabs: [bool; 4],
    pub tab_labels: [&'a str; 4],
    pub gold_bank: Option<u32>,
    pub items: &'a [LegacyContainerItem<'a>],
    pub refresh_enabled: bool,
}

impl Default for LegacyVendorFrame<'_> {
    fn default() -> Self {
        Self {
            mode: VendorMode::Trade,
            active_tab: 0,
            available_tabs: [true; 4],
            tab_labels: ["Armor", "Weapons", "Weapons", "Misc"],
            gold_bank: None,
            items: &[],
            refresh_enabled: true,
        }
    }
}

/// Returns the classic Vendor close button rect.
#[inline]
pub fn vendor_close_rect(panel: LegacyUiRect) -> LegacyUiRect {
    local_rect(
        [panel.x, panel.y],
        VENDOR_CLOSE_X,
        VENDOR_BTN_Y,
        BUYSELL_BTN_SIZE,
        BUYSELL_BTN_SIZE,
    )
}

/// Draws the classic Vendor Shop panel on the left `320x432` half.
pub fn draw_vendor_panel(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyVendorFrame<'_>,
    input: &LegacyPanelInput,
) -> (LegacyUiRect, Option<LegacyPanelsHit>, Option<LegacyHoveredItem>) {
    let panel = panel_rect(space, PanelSide::Left);
    let o = [panel.x, panel.y];
    let mut hit = None;

    draw_panel_backdrop(list, space, assets, files, paths::BUY_SELL, 0, panel);

    // Top tabs (`buyselltabs.dc6`)
    let tabs_sp = assets.sprite(files, paths::BUY_SELL_TABS);
    if frame.mode == VendorMode::Gamble {
        let rect = local_rect(o, 2.0, 2.0, BUYSELL_TAB_W, BUYSELL_TAB_H);
        if let Some(ref sp) = tabs_sp {
            draw_sprite_frame_in_rect(list, space, sp, 0, rect, [1.0; 4]);
        }
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            "Gamble",
            rect,
            ClassicTextColor::Gold,
            LegacyTextAlign::Center,
        );
    } else {
        for idx in 0..4usize {
            if !frame.available_tabs[idx] {
                continue;
            }
            let rect = local_rect(
                o,
                2.0 + (idx as f32) * BUYSELL_TAB_W,
                2.0,
                BUYSELL_TAB_W,
                BUYSELL_TAB_H,
            );
            let active = idx == frame.active_tab;
            let hovered = input.cursor_legacy.is_some_and(|p| rect.contains(p));
            let frame_idx = if active { idx } else { 4 + idx };
            if let Some(ref sp) = tabs_sp {
                draw_sprite_frame_in_rect(list, space, sp, frame_idx, rect, [1.0; 4]);
            } else {
                draw_solid_rect(
                    list,
                    space,
                    rect,
                    if active {
                        [0.32, 0.25, 0.16, 0.96]
                    } else {
                        [0.16, 0.13, 0.10, 0.96]
                    },
                );
            }
            draw_text_in_box(
                list,
                space,
                assets,
                files,
                ClassicFontId::Font8,
                frame.tab_labels[idx],
                rect,
                if active {
                    ClassicTextColor::Gold
                } else {
                    ClassicTextColor::White
                },
                LegacyTextAlign::Center,
            );
            if hovered && input.clicked {
                hit = Some(LegacyPanelsHit::VendorTab(idx));
            }
        }
    }

    // 10x10 store item grid
    let grid_origin = [o[0] + VENDOR_GRID_ORIGIN[0], o[1] + VENDOR_GRID_ORIGIN[1]];
    let (hovered_cell, hovered_item) = draw_grid_items(
        list,
        space,
        assets,
        files,
        grid_origin,
        VENDOR_COLS,
        VENDOR_ROWS,
        frame.items,
        input.cursor_legacy,
    );
    if let Some((col, row)) = hovered_cell {
        if input.clicked || input.secondary_clicked {
            let item_id = container_item_at(frame.items, col, row).map(|e| e.item.id);
            hit = Some(LegacyPanelsHit::VendorCell {
                tab: frame.active_tab as u8,
                column: col,
                row,
                item_id,
                secondary: input.secondary_clicked && !input.clicked,
                shift: input.shift,
            });
        }
    }

    // Gold readout (`gold_label` at (21, 358), `gold_amount` at (78, 358))
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font8,
        "Stash Gold",
        local_rect(o, 21.0, 358.0, 56.0, 18.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Left,
    );
    if let Some(gold) = frame.gold_bank {
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            &grouped_thousands(gold),
            local_rect(o, 78.0, 358.0, 120.0, 18.0),
            ClassicTextColor::White,
            LegacyTextAlign::Left,
        );
    }

    // Bottom buttons: Repair All (smith), Buy, Sell, Repair (smith) / Refresh (gamble), Close
    if frame.mode == VendorMode::Repair {
        let (_, click) = draw_buysell_button(
            list,
            space,
            assets,
            files,
            local_rect(
                o,
                VENDOR_REPAIR_ALL_X,
                VENDOR_BTN_Y,
                BUYSELL_BTN_SIZE,
                BUYSELL_BTN_SIZE,
            ),
            BTN_REPAIR_ALL,
            input.cursor_legacy,
            input.down,
            input.clicked,
            true,
        );
        if click {
            hit = Some(LegacyPanelsHit::VendorRepairAll);
        }
    }

    let (_, buy_click) = draw_buysell_button(
        list,
        space,
        assets,
        files,
        local_rect(o, VENDOR_BUY_X, VENDOR_BTN_Y, BUYSELL_BTN_SIZE, BUYSELL_BTN_SIZE),
        BTN_BUY,
        input.cursor_legacy,
        input.down,
        input.clicked,
        true,
    );
    if buy_click {
        hit = Some(LegacyPanelsHit::VendorBuyMode);
    }

    let (_, sell_click) = draw_buysell_button(
        list,
        space,
        assets,
        files,
        local_rect(o, VENDOR_SELL_X, VENDOR_BTN_Y, BUYSELL_BTN_SIZE, BUYSELL_BTN_SIZE),
        BTN_SELL,
        input.cursor_legacy,
        input.down,
        input.clicked,
        frame.mode != VendorMode::Gamble,
    );
    if sell_click {
        hit = Some(LegacyPanelsHit::VendorSellMode);
    }

    match frame.mode {
        VendorMode::Repair => {
            let (_, click) = draw_buysell_button(
                list,
                space,
                assets,
                files,
                local_rect(
                    o,
                    VENDOR_REPAIR_OR_REFRESH_X,
                    VENDOR_BTN_Y,
                    BUYSELL_BTN_SIZE,
                    BUYSELL_BTN_SIZE,
                ),
                BTN_REPAIR,
                input.cursor_legacy,
                input.down,
                input.clicked,
                true,
            );
            if click {
                hit = Some(LegacyPanelsHit::VendorRepair);
            }
        }
        VendorMode::Gamble => {
            let (_, click) = draw_dc6_button(
                list,
                space,
                assets,
                files,
                paths::REFRESH_BTN,
                local_rect(
                    o,
                    VENDOR_REPAIR_OR_REFRESH_X,
                    VENDOR_BTN_Y,
                    BUYSELL_BTN_SIZE,
                    BUYSELL_BTN_SIZE,
                ),
                0,
                1,
                input.cursor_legacy,
                input.down,
                input.clicked,
                frame.refresh_enabled,
            );
            if click {
                hit = Some(LegacyPanelsHit::VendorRefresh);
            }
        }
        VendorMode::Trade => {}
    }

    if draw_close_button(
        list,
        space,
        assets,
        files,
        vendor_close_rect(panel),
        input.cursor_legacy,
        input.down,
        input.clicked,
    ) {
        hit = Some(LegacyPanelsHit::Close(LegacyPanelKind::Vendor));
    }

    (panel, hit, hovered_item)
}

// ---------------------------------------------------------------- Player Trade

/// Classic Trade offer grids (`tradelayout.json`, two `10x4` grids).
pub const TRADE_THEM_ORIGIN: [f32; 2] = [18.0, 39.0];
pub const TRADE_US_ORIGIN: [f32; 2] = [18.0, 255.0];
pub const TRADE_COLS: u8 = 10;
pub const TRADE_ROWS: u8 = 4;
pub const TRADE_READY_THEM_POS: [f32; 2] = [275.0, 170.0];
pub const TRADE_READY_US_POS: [f32; 2] = [223.0, 384.0];
pub const TRADE_CLOSE_POS: [f32; 2] = [275.0, 384.0];

/// Per-frame state for the classic Player Trade panel.
#[derive(Clone, Debug, Default)]
pub struct LegacyTradeFrame<'a> {
    pub partner_name: &'a str,
    pub local_name: &'a str,
    pub partner_gold: u32,
    pub local_gold: u32,
    pub partner_accepted: bool,
    pub local_accepted: bool,
    pub accept_locked: bool,
    pub their_items: &'a [LegacyContainerItem<'a>],
    pub our_items: &'a [LegacyContainerItem<'a>],
}

/// Returns the classic Trade close button rect.
#[inline]
pub fn trade_close_rect(panel: LegacyUiRect) -> LegacyUiRect {
    local_rect(
        [panel.x, panel.y],
        TRADE_CLOSE_POS[0],
        TRADE_CLOSE_POS[1],
        BUYSELL_BTN_SIZE,
        BUYSELL_BTN_SIZE,
    )
}

/// Draws the classic Player Trade panel on the left `320x432` half.
pub fn draw_trade_panel(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyTradeFrame<'_>,
    input: &LegacyPanelInput,
) -> (LegacyUiRect, Option<LegacyPanelsHit>, Option<LegacyHoveredItem>) {
    let panel = panel_rect(space, PanelSide::Left);
    let o = [panel.x, panel.y];
    let mut hit = None;

    draw_panel_backdrop(list, space, assets, files, paths::TRADE, 0, panel);

    // Partner header
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        frame.partner_name,
        local_rect(o, 24.0, 9.0, 112.0, 16.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Left,
    );
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font8,
        "Gold",
        local_rect(o, 158.0, 9.0, 56.0, 16.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Right,
    );
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::FontFormal10,
        &grouped_thousands(frame.partner_gold),
        local_rect(o, 220.0, 9.0, 84.0, 16.0),
        ClassicTextColor::White,
        LegacyTextAlign::Left,
    );

    // Partner offer grid (`10x4`, display + hover only)
    let them_origin = [o[0] + TRADE_THEM_ORIGIN[0], o[1] + TRADE_THEM_ORIGIN[1]];
    let (_, hovered_them) = draw_grid_items(
        list,
        space,
        assets,
        files,
        them_origin,
        TRADE_COLS,
        TRADE_ROWS,
        frame.their_items,
        input.cursor_legacy,
    );

    // Partner accept checkmark indicator
    let ready_them_rect = local_rect(
        o,
        TRADE_READY_THEM_POS[0],
        TRADE_READY_THEM_POS[1],
        BUYSELL_BTN_SIZE,
        BUYSELL_BTN_SIZE,
    );
    draw_buysell_button(
        list,
        space,
        assets,
        files,
        ready_them_rect,
        if frame.partner_accepted {
            (BTN_ACCEPT.1, BTN_ACCEPT.1)
        } else {
            (BTN_ACCEPT.0, BTN_ACCEPT.0)
        },
        None,
        false,
        false,
        true,
    );
    if frame.partner_accepted {
        draw_solid_rect(list, space, ready_them_rect, [0.10, 0.72, 0.18, 0.28]);
    }

    // Local player header & clickable gold box
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        frame.local_name,
        local_rect(o, 24.0, 225.0, 112.0, 16.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Left,
    );
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font8,
        "Gold",
        local_rect(o, 158.0, 225.0, 56.0, 16.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Right,
    );
    let gold_us_rect = local_rect(o, 220.0, 225.0, 84.0, 16.0);
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::FontFormal10,
        &grouped_thousands(frame.local_gold),
        gold_us_rect,
        ClassicTextColor::White,
        LegacyTextAlign::Left,
    );
    if input.clicked && input.cursor_legacy.is_some_and(|p| gold_us_rect.contains(p)) {
        hit = Some(LegacyPanelsHit::TradeGoldClick);
    }

    // Local offer grid (`10x4`, interactive)
    let us_origin = [o[0] + TRADE_US_ORIGIN[0], o[1] + TRADE_US_ORIGIN[1]];
    let (hovered_cell_us, hovered_us) = draw_grid_items(
        list,
        space,
        assets,
        files,
        us_origin,
        TRADE_COLS,
        TRADE_ROWS,
        frame.our_items,
        input.cursor_legacy,
    );
    if let Some((col, row)) = hovered_cell_us {
        if input.clicked {
            let item_id = container_item_at(frame.our_items, col, row).map(|e| e.item.id);
            hit = Some(LegacyPanelsHit::TradeOfferCell {
                column: col,
                row,
                item_id,
            });
        }
    }

    // Local Accept button (`ready_us`)
    let ready_us_rect = local_rect(
        o,
        TRADE_READY_US_POS[0],
        TRADE_READY_US_POS[1],
        BUYSELL_BTN_SIZE,
        BUYSELL_BTN_SIZE,
    );
    let (_, accept_click) = draw_buysell_button(
        list,
        space,
        assets,
        files,
        ready_us_rect,
        if frame.local_accepted {
            (BTN_ACCEPT.1, BTN_ACCEPT.1)
        } else {
            BTN_ACCEPT
        },
        input.cursor_legacy,
        input.down,
        input.clicked,
        !frame.accept_locked,
    );
    if frame.accept_locked {
        draw_solid_rect(list, space, ready_us_rect, [0.85, 0.15, 0.15, 0.34]);
    } else if frame.local_accepted {
        draw_solid_rect(list, space, ready_us_rect, [0.10, 0.72, 0.18, 0.28]);
    }
    if accept_click {
        hit = Some(LegacyPanelsHit::TradeAccept);
    }

    if draw_close_button(
        list,
        space,
        assets,
        files,
        trade_close_rect(panel),
        input.cursor_legacy,
        input.down,
        input.clicked,
    ) {
        hit = Some(LegacyPanelsHit::Close(LegacyPanelKind::Trade));
    }

    let _ = ITEM_CELL_SIZE;
    (panel, hit, hovered_us.or(hovered_them))
}
