//! Classic `800x600` Inventory Panel (`playerinventoryexpansionlayout.json` /
//! `playerinventoryoriginallayout.json`, `invchar6.dc6` frames `4..8`, `10x4` `29x29` backpack grid,
//! paperdoll equipment slots, weapon-swap I/II tabs, gold drop button, and cursor-carried item).

use crate::assets::Files;
use crate::character_panel::grouped_thousands;
use crate::draw::{DrawList, Rect};
use crate::inventory::{body_loc, Location, WeaponSet};
use crate::legacy_assets::{
    draw_sprite_frame, draw_sprite_frame_in_rect, paths, ClassicFontId, ClassicTextColor,
    LegacyTextAlign, LegacyUiAssets, LegacyUiRect, LegacyUiSpace,
};

use super::borders::{
    draw_classic_item, draw_close_button, draw_dc6_button, draw_panel_backdrop, draw_text_in_box,
    grid_item_rect, hit_test_grid, local_rect, panel_rect, LegacyGridItem, PanelSide,
    BUYSELL_BTN_SIZE, ITEM_CELL_SIZE,
};
use super::{LegacyHoveredItem, LegacyPanelInput, LegacyPanelKind, LegacyPanelsHit};

/// Classic backpack grid origin inside the right `320x432` Inventory panel.
pub const BAG_GRID_ORIGIN: [f32; 2] = [19.0, 255.0];
/// Classic backpack dimensions (`10` columns × `4` rows).
pub const BAG_COLS: u8 = 10;
pub const BAG_ROWS: u8 = 4;

/// Close button (`playerinventoryoriginallayout.json` `close`).
pub const CLOSE_BTN_POS: [f32; 2] = [18.0, 384.0];
/// Drop gold coin button (`goldcoinbtn.dc6`, `20x18`).
pub const GOLD_BTN_RECT: [f32; 4] = [84.0, 391.0, 20.0, 18.0];
/// Gold text box.
pub const GOLD_TEXT_RECT: [f32; 4] = [108.0, 392.0, 140.0, 18.0];
/// Weapon Swap I / II clickable tabs (`playerinventoryexpansionlayout.json`).
pub const SWAP_RIGHT_ARM_RECT: [f32; 4] = [20.0, 23.0, 56.0, 24.0];
pub const SWAP_LEFT_ARM_RECT: [f32; 4] = [251.0, 23.0, 56.0, 24.0];

/// Classic paperdoll slot definition from `playerinventoryoriginallayout.json`.
#[derive(Clone, Copy, Debug)]
pub struct PaperdollSlotDef {
    pub body_loc: u8,
    pub rect: [f32; 4],
    pub bg_path: &'static str,
    pub bg_frame: usize,
}

/// All 10 classic paperdoll equipment slots with exact SD coordinates and silhouette assets.
pub const PAPERDOLL_SLOTS: [PaperdollSlotDef; 10] = [
    PaperdollSlotDef {
        body_loc: body_loc::HEAD,
        rect: [135.0, 8.0, 54.0, 51.0],
        bg_path: paths::INV_HELM_GLOVE,
        bg_frame: 1,
    },
    PaperdollSlotDef {
        body_loc: body_loc::NECK,
        rect: [209.0, 35.0, 23.0, 24.0],
        bg_path: paths::INV_RING_AMULET,
        bg_frame: 0,
    },
    PaperdollSlotDef {
        body_loc: body_loc::TORSO,
        rect: [133.0, 77.0, 56.0, 82.0],
        bg_path: paths::INV_ARMOR,
        bg_frame: 0,
    },
    PaperdollSlotDef {
        body_loc: body_loc::RIGHT_ARM,
        rect: [20.0, 47.0, 55.0, 112.0],
        bg_path: paths::INV_WEAPONS,
        bg_frame: 0,
    },
    PaperdollSlotDef {
        body_loc: body_loc::LEFT_ARM,
        rect: [251.0, 47.0, 55.0, 112.0],
        bg_path: paths::INV_WEAPONS,
        bg_frame: 0,
    },
    PaperdollSlotDef {
        body_loc: body_loc::RIGHT_RING,
        rect: [95.0, 180.0, 23.0, 24.0],
        bg_path: paths::INV_RING_AMULET,
        bg_frame: 1,
    },
    PaperdollSlotDef {
        body_loc: body_loc::LEFT_RING,
        rect: [209.0, 180.0, 23.0, 24.0],
        bg_path: paths::INV_RING_AMULET,
        bg_frame: 1,
    },
    PaperdollSlotDef {
        body_loc: body_loc::BELT,
        rect: [136.0, 179.0, 52.0, 25.0],
        bg_path: paths::INV_BELT,
        bg_frame: 0,
    },
    PaperdollSlotDef {
        body_loc: body_loc::FEET,
        rect: [252.0, 182.0, 54.0, 52.0],
        bg_path: paths::INV_BOOTS,
        bg_frame: 0,
    },
    PaperdollSlotDef {
        body_loc: body_loc::GLOVES,
        rect: [21.0, 181.0, 54.0, 53.0],
        bg_path: paths::INV_HELM_GLOVE,
        bg_frame: 0,
    },
];

/// Placed inventory item (either on the `10x4` bag grid or in a paperdoll body slot).
#[derive(Clone, Debug)]
pub struct LegacyInventoryItem<'a> {
    pub item: LegacyGridItem<'a>,
    pub location: Location,
}

/// Carried item rendered at the cursor when picking or moving items in classic mode.
#[derive(Clone, Debug)]
pub struct LegacyCarriedItem<'a> {
    pub id: u32,
    pub label: &'a str,
    pub size: [u8; 2],
    pub invfile: Option<&'a str>,
    pub ethereal: bool,
}

/// Per-frame state for the classic Inventory panel.
#[derive(Clone, Debug, Default)]
pub struct LegacyInventoryFrame<'a> {
    pub expansion: bool,
    pub bag_size: [u8; 2],
    pub items: &'a [LegacyInventoryItem<'a>],
    pub gold: Option<u32>,
    pub weapon_set: Option<WeaponSet>,
    pub carried: Option<LegacyCarriedItem<'a>>,
}

/// Returns the classic rectangle of backpack cell `(col, row)`.
#[inline]
pub fn bag_cell_rect(panel: LegacyUiRect, col: u8, row: u8) -> LegacyUiRect {
    grid_item_rect(
        [panel.x + BAG_GRID_ORIGIN[0], panel.y + BAG_GRID_ORIGIN[1]],
        col,
        row,
        [1, 1],
    )
}

/// Returns the classic rectangle of the entire `10x4` backpack grid.
#[inline]
pub fn bag_grid_rect(panel: LegacyUiRect, cols: u8, rows: u8) -> LegacyUiRect {
    LegacyUiRect::new(
        panel.x + BAG_GRID_ORIGIN[0],
        panel.y + BAG_GRID_ORIGIN[1],
        f32::from(cols) * ITEM_CELL_SIZE,
        f32::from(rows) * ITEM_CELL_SIZE,
    )
}

/// Returns the classic rectangle of a paperdoll equipment slot.
#[inline]
pub fn paperdoll_slot_rect(panel: LegacyUiRect, loc: u8) -> Option<LegacyUiRect> {
    PAPERDOLL_SLOTS
        .iter()
        .find(|s| s.body_loc == loc)
        .map(|s| local_rect([panel.x, panel.y], s.rect[0], s.rect[1], s.rect[2], s.rect[3]))
}

/// Returns the classic rectangle of the Inventory close `X` button.
#[inline]
pub fn close_button_rect(panel: LegacyUiRect) -> LegacyUiRect {
    local_rect(
        [panel.x, panel.y],
        CLOSE_BTN_POS[0],
        CLOSE_BTN_POS[1],
        BUYSELL_BTN_SIZE,
        BUYSELL_BTN_SIZE,
    )
}

/// Finds which bag item (if any) covers cell `(col, row)`.
pub fn bag_item_at<'a>(
    items: &'a [LegacyInventoryItem<'a>],
    col: u8,
    row: u8,
) -> Option<&'a LegacyInventoryItem<'a>> {
    items.iter().find(|entry| match entry.location {
        Location::Bag { column, row: r } => {
            col >= column
                && col < column.saturating_add(entry.item.size[0].max(1))
                && row >= r
                && row < r.saturating_add(entry.item.size[1].max(1))
        }
        Location::Equipment(_) => false,
    })
}

/// Draws the classic Inventory panel on the right `320x432` half and returns
/// `(panel_rect, hit, hovered_item)`.
pub fn draw_inventory_panel(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyInventoryFrame<'_>,
    input: &LegacyPanelInput,
) -> (LegacyUiRect, Option<LegacyPanelsHit>, Option<LegacyHoveredItem>) {
    let panel = panel_rect(space, PanelSide::Right);
    let o = [panel.x, panel.y];
    let mut hit = None;
    let mut hovered_item = None;

    let bg_path = if frame.expansion {
        paths::INV_CHAR_6
    } else {
        paths::INV_CHAR
    };
    draw_panel_backdrop(list, space, assets, files, bg_path, 4, panel);

    // Expansion Weapon Swap I / II tabs (`invchar6tab.dc6`)
    if frame.expansion {
        if let Some(tabs) = assets.sprite(files, paths::INV_CHAR_6_TAB) {
            let active_alt = frame.weapon_set == Some(WeaponSet::Two);
            let right_f = if active_alt { 0 } else { 1 };
            let left_f = if active_alt { 1 } else { 0 };
            draw_sprite_frame(list, space, &tabs, right_f, [o[0] + 15.0, o[1] + 22.0], [1.0; 4]);
            draw_sprite_frame(list, space, &tabs, left_f, [o[0] + 246.0, o[1] + 22.0], [1.0; 4]);
        }
        let swap_r = local_rect(
            o,
            SWAP_RIGHT_ARM_RECT[0],
            SWAP_RIGHT_ARM_RECT[1],
            SWAP_RIGHT_ARM_RECT[2],
            SWAP_RIGHT_ARM_RECT[3],
        );
        let swap_l = local_rect(
            o,
            SWAP_LEFT_ARM_RECT[0],
            SWAP_LEFT_ARM_RECT[1],
            SWAP_LEFT_ARM_RECT[2],
            SWAP_LEFT_ARM_RECT[3],
        );
        let swap_label = if frame.weapon_set == Some(WeaponSet::Two) {
            "II"
        } else {
            "I"
        };
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            swap_label,
            swap_r,
            ClassicTextColor::Gold,
            LegacyTextAlign::Center,
        );
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            swap_label,
            swap_l,
            ClassicTextColor::Gold,
            LegacyTextAlign::Center,
        );
        if input.clicked
            && input
                .cursor_legacy
                .is_some_and(|p| swap_r.contains(p) || swap_l.contains(p))
        {
            hit = Some(LegacyPanelsHit::WeaponSwap);
        }
    }

    // 10 Paperdoll Equipment Slots
    for slot in &PAPERDOLL_SLOTS {
        let rect = local_rect(o, slot.rect[0], slot.rect[1], slot.rect[2], slot.rect[3]);
        let equipped = frame
            .items
            .iter()
            .find(|e| e.location == Location::Equipment(slot.body_loc));
        let is_hovered = input.cursor_legacy.is_some_and(|p| rect.contains(p));

        if let Some(entry) = equipped {
            draw_classic_item(list, space, assets, files, &entry.item, rect, is_hovered);
            if is_hovered {
                hovered_item = Some(LegacyHoveredItem {
                    item_id: entry.item.id,
                    anchor_screen: space.rect_to_screen(rect),
                });
            }
        } else if let Some(sil) = assets.sprite(files, slot.bg_path) {
            draw_sprite_frame_in_rect(
                list,
                space,
                &sil,
                slot.bg_frame,
                rect,
                [1.0, 1.0, 1.0, 0.85],
            );
        }

        if is_hovered && (input.clicked || input.secondary_clicked) {
            hit = Some(LegacyPanelsHit::EquipmentSlot {
                body_loc: slot.body_loc,
                item_id: equipped.map(|e| e.item.id),
                secondary: input.secondary_clicked && !input.clicked,
            });
        }
    }

    // 10x4 Classic Backpack Grid
    let cols = if frame.bag_size[0] == 0 {
        BAG_COLS
    } else {
        frame.bag_size[0]
    };
    let rows = if frame.bag_size[1] == 0 {
        BAG_ROWS
    } else {
        frame.bag_size[1]
    };
    let grid_origin = [o[0] + BAG_GRID_ORIGIN[0], o[1] + BAG_GRID_ORIGIN[1]];

    let hovered_cell = input
        .cursor_legacy
        .and_then(|p| hit_test_grid(grid_origin, cols, rows, p));

    for entry in frame.items {
        let Location::Bag { column, row } = entry.location else {
            continue;
        };
        if column >= cols || row >= rows {
            continue;
        }
        let rect = grid_item_rect(grid_origin, column, row, entry.item.size);
        let is_hovered = hovered_cell.is_some_and(|(hc, hr)| {
            hc >= column
                && hc < column.saturating_add(entry.item.size[0].max(1))
                && hr >= row
                && hr < row.saturating_add(entry.item.size[1].max(1))
        });
        draw_classic_item(list, space, assets, files, &entry.item, rect, is_hovered);
        if is_hovered {
            hovered_item = Some(LegacyHoveredItem {
                item_id: entry.item.id,
                anchor_screen: space.rect_to_screen(rect),
            });
        }
    }

    if let Some((col, row)) = hovered_cell {
        if input.clicked || input.secondary_clicked {
            let item_id = bag_item_at(frame.items, col, row).map(|e| e.item.id);
            hit = Some(LegacyPanelsHit::InventoryCell {
                column: col,
                row,
                item_id,
                secondary: input.secondary_clicked && !input.clicked,
                shift: input.shift,
                ctrl: input.ctrl,
            });
        }
    }

    // Gold coin drop button + carried gold readout
    let gold_btn = local_rect(
        o,
        GOLD_BTN_RECT[0],
        GOLD_BTN_RECT[1],
        GOLD_BTN_RECT[2],
        GOLD_BTN_RECT[3],
    );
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
        hit = Some(LegacyPanelsHit::DropGold);
    }

    if let Some(gold) = frame.gold {
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            &grouped_thousands(gold),
            local_rect(
                o,
                GOLD_TEXT_RECT[0],
                GOLD_TEXT_RECT[1],
                GOLD_TEXT_RECT[2],
                GOLD_TEXT_RECT[3],
            ),
            ClassicTextColor::White,
            LegacyTextAlign::Left,
        );
    }

    // Close button
    if draw_close_button(
        list,
        space,
        assets,
        files,
        close_button_rect(panel),
        input.cursor_legacy,
        input.down,
        input.clicked,
    ) {
        hit = Some(LegacyPanelsHit::Close(LegacyPanelKind::Inventory));
    }

    (panel, hit, hovered_item)
}

/// Draws the cursor-carried item preview centered at `cursor_legacy` (drawn last above all panels).
pub fn draw_carried_item_preview(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    carried: &LegacyCarriedItem<'_>,
    cursor_legacy: [f32; 2],
) -> Rect {
    let w = f32::from(carried.size[0].max(1)) * ITEM_CELL_SIZE;
    let h = f32::from(carried.size[1].max(1)) * ITEM_CELL_SIZE;
    let rect = LegacyUiRect::new(
        (cursor_legacy[0] - w * 0.5).floor(),
        (cursor_legacy[1] - h * 0.5).floor(),
        w,
        h,
    );
    let tint = if carried.ethereal {
        [1.0, 1.0, 1.0, 0.58]
    } else {
        [1.0, 1.0, 1.0, 1.0]
    };

    let drawn = carried.invfile.and_then(|stem| {
        let sp = assets.item_sprite(files, stem)?;
        let f = sp.frame(0)?;
        let px = (cursor_legacy[0] - f.width as f32 * 0.5).floor();
        let py = (cursor_legacy[1] - f.height as f32 * 0.5).floor();
        draw_sprite_frame(list, space, &sp, 0, [px, py], tint)
    });
    if drawn.is_none() {
        crate::legacy_assets::draw_solid_rect(list, space, rect, [0.16, 0.24, 0.44, 0.72]);
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            carried.label,
            rect,
            ClassicTextColor::White,
            LegacyTextAlign::Center,
        );
    }
    space.rect_to_screen(rect)
}
