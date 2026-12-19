//! Classic `800x600` Skill Tree Panel (`skillstreepanel.json`,
//! `skltree_{a,s,n,p,b,d,i,w}_back.dc6`, class `*skillicon.dc6`, 3 clickable right-edge tabs,
//! skill rank counters, and remaining skill points banner).

use std::cmp::Ordering;

use crate::assets::Files;
use crate::draw::DrawList;
use crate::legacy_assets::{
    draw_2x2_panel_tiles, draw_solid_rect, draw_sprite_frame_in_rect, paths, ClassicFontId,
    ClassicTextColor, LegacyTextAlign, LegacyUiAssets, LegacyUiRect, LegacyUiSpace,
};
use crate::skill_tree_panel::{
    page_of_tab, SkillHover, SkillTreeState, SkillTreeTable, DISABLED_BUTTON_TINT,
    GRANTED_BUTTON_TINT,
};

use super::borders::{
    draw_close_button, draw_panel_backdrop, draw_text_in_box, local_rect, panel_rect, PanelSide,
    BUYSELL_BTN_SIZE,
};
use super::{LegacyPanelInput, LegacyPanelKind, LegacyPanelsHit};

/// Classic `48x48` skill icon size (`amskillicon.dc6`, `paskillicon.dc6`, etc.).
pub const SKILL_ICON_SIZE: f32 = 48.0;

/// Panel-local X coordinates for the 3 skill columns inside `skltree_*_back.dc6`.
pub const SKILL_COLUMNS: [f32; 3] = [15.0, 84.0, 153.0];
/// Panel-local Y coordinates for the 6 skill rows inside `skltree_*_back.dc6`.
pub const SKILL_ROWS: [f32; 6] = [14.0, 82.0, 150.0, 218.0, 286.0, 354.0];

/// Panel-local rectangles of the 3 right-edge class tree tabs (`skillstreepanel.json`
/// `TextTab0..2`, shifted from `(0, -240)` origin by `+240` on Y).
pub const TAB_RECTS: [[f32; 4]; 3] = [
    [227.0, 110.0, 94.0, 103.0],
    [227.0, 217.0, 94.0, 103.0],
    [227.0, 324.0, 94.0, 103.0],
];

/// Background tile start frame in `skltree_*_back.dc6` (`1x16`) for tabs `0, 1, 2`.
/// Matches `skillstreepanel.json` (`Tab0`: frame 12, `Tab1`: frame 8, `Tab2`: frame 4).
pub const TAB_BG_FRAMES: [usize; 3] = [12, 8, 4];

/// Close button position (`skillstreepanel.json` `Cancel` at `(15, 145)` -> panel-local `(15, 385)`).
pub const CLOSE_BTN_POS: [f32; 2] = [15.0, 385.0];

/// Returns the classic rectangle of right-edge tab `tab` (`0..3`).
#[inline]
pub fn tab_rect(panel: LegacyUiRect, tab: u8) -> Option<LegacyUiRect> {
    let r = TAB_RECTS.get(usize::from(tab))?;
    Some(local_rect([panel.x, panel.y], r[0], r[1], r[2], r[3]))
}

/// Returns the classic rectangle of a skill node at 1-based `(column, row)` (`1..=3`, `1..=6`).
#[inline]
pub fn skill_node_rect(panel: LegacyUiRect, column: u8, row: u8) -> Option<LegacyUiRect> {
    let x = *SKILL_COLUMNS.get(usize::from(column).checked_sub(1)?)?;
    let y = *SKILL_ROWS.get(usize::from(row).checked_sub(1)?)?;
    Some(local_rect(
        [panel.x, panel.y],
        x,
        y,
        SKILL_ICON_SIZE,
        SKILL_ICON_SIZE,
    ))
}

/// Returns the classic rectangle of the Skill Tree close `X` button.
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

/// Per-frame state for the classic Skill Tree panel.
#[derive(Clone, Copy, Debug)]
pub struct LegacySkillTreeFrame<'a> {
    pub active_tab: u8,
    pub tab_labels: [&'a str; 3],
    pub table: &'a SkillTreeTable,
    pub state: SkillTreeState<'a>,
}

/// Draws the authentic classic Skill Tree on the right `320x432` half and returns
/// `(panel_rect, hit, hovered_skill)`.
pub fn draw_skill_tree_panel(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacySkillTreeFrame<'_>,
    input: &LegacyPanelInput,
) -> (LegacyUiRect, Option<LegacyPanelsHit>, Option<SkillHover>) {
    let panel = panel_rect(space, PanelSide::Right);
    let o = [panel.x, panel.y];
    let tab = frame.active_tab.min(2);
    let class_id = u8::try_from(frame.state.class_index).unwrap_or(3);
    let mut hit = None;
    let mut hovered_skill = None;

    // Base frame (frames 0..4) + active tab page overlay (frames 12/8/4..+4)
    let back_path = paths::class_skill_tree_back_path(class_id);
    draw_panel_backdrop(list, space, assets, files, back_path, 0, panel);
    if let Some(back) = assets.skill_tree_back(files, class_id) {
        let _ = draw_2x2_panel_tiles(
            list,
            space,
            &back,
            TAB_BG_FRAMES[usize::from(tab)],
            o,
            [1.0; 4],
        );
    }

    // Remaining skill points banner at top-right (`SkillChoicesRemaining` & `SkillCounter`)
    let remaining = frame.state.remaining.unwrap_or(0);
    if let Some(banner) = assets.sprite(files, paths::SKILL_POINTS) {
        let banner_rect = local_rect(o, 228.0, 8.0, 90.0, 23.0);
        draw_sprite_frame_in_rect(list, space, &banner, 0, banner_rect, [1.0; 4]);
    }
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font8,
        "Skill\nChoices",
        local_rect(o, 235.0, 8.0, 85.0, 52.0),
        if remaining > 0 {
            ClassicTextColor::Gold
        } else {
            ClassicTextColor::Grey
        },
        LegacyTextAlign::Center,
    );
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        &remaining.to_string(),
        local_rect(o, 260.0, 64.0, 28.0, 20.0),
        if remaining > 0 {
            ClassicTextColor::White
        } else {
            ClassicTextColor::Grey
        },
        LegacyTextAlign::Center,
    );

    // 3 clickable right-edge tree tabs
    for tab_idx in 0..3u8 {
        let rect = tab_rect(panel, tab_idx).expect("tab 0..3");
        let is_active = tab_idx == tab;
        let is_hovered = input.cursor_legacy.is_some_and(|p| rect.contains(p));
        if is_hovered && !is_active {
            draw_solid_rect(list, space, rect, [1.0, 0.9, 0.6, 0.12]);
        }
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::FontFormal10,
            frame.tab_labels[usize::from(tab_idx)],
            rect.inset(4.0, 4.0),
            if is_active {
                ClassicTextColor::Gold
            } else {
                ClassicTextColor::White
            },
            LegacyTextAlign::Center,
        );
        if is_hovered && input.clicked {
            hit = Some(LegacyPanelsHit::SkillTreeTab(tab_idx));
        }
    }

    // Skill icons and rank badges for the active page
    let active_page = page_of_tab(tab).unwrap_or(3);
    let icons = assets.skill_icons(files, class_id);

    for node in frame
        .table
        .nodes
        .iter()
        .filter(|n| n.class == frame.state.class_code && n.page == active_page)
    {
        let Some(rect) = skill_node_rect(panel, node.column, node.row) else {
            continue;
        };
        let is_hovered = input.cursor_legacy.is_some_and(|p| rect.contains(p));
        let can_spend = frame.state.requests && frame.state.can_spend(node);
        let unavailable = frame.state.unavailable(node).is_some();
        let bonus_only = frame.state.bonus_only(node.skill_id);

        let tint = if bonus_only {
            GRANTED_BUTTON_TINT
        } else if unavailable {
            DISABLED_BUTTON_TINT
        } else if is_hovered {
            [1.12, 1.12, 1.12, 1.0]
        } else {
            [1.0; 4]
        };

        let icon_frame = if is_hovered && input.down && can_spend {
            node.icon_cel as usize + 1
        } else {
            node.icon_cel as usize
        };

        if let Some(ref sheet) = icons {
            draw_sprite_frame_in_rect(list, space, sheet, icon_frame, rect, tint);
        } else {
            draw_solid_rect(list, space, rect, [0.22, 0.18, 0.14, 0.95]);
        }

        // Skill rank badge (`CounterTemplate` offset `(41, 35, 23, 14)`)
        if let Some((rank, cmp)) = frame.state.counter(node.skill_id) {
            let badge_rect = LegacyUiRect::new(rect.x + 41.0, rect.y + 35.0, 23.0, 14.0);
            let color = match cmp {
                Ordering::Greater => ClassicTextColor::Blue,
                Ordering::Less => ClassicTextColor::Red,
                Ordering::Equal => ClassicTextColor::White,
            };
            draw_text_in_box(
                list,
                space,
                assets,
                files,
                ClassicFontId::Font8,
                &rank.to_string(),
                badge_rect,
                color,
                LegacyTextAlign::Center,
            );
        }

        if is_hovered {
            hovered_skill = Some(SkillHover {
                skill_id: node.skill_id,
                icon: space.rect_to_screen(rect),
            });
            if input.clicked && can_spend {
                hit = Some(LegacyPanelsHit::SkillTreeNode {
                    skill_id: node.skill_id,
                });
            }
        }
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
        hit = Some(LegacyPanelsHit::Close(LegacyPanelKind::SkillTree));
    }

    (panel, hit, hovered_skill)
}
