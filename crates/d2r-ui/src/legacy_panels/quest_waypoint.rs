//! Classic `800x600` Quest Log (`questlogpanelexpansion.json` / `questlogpaneloriginal.json`)
//! and Waypoint Menu (`waypointspanelexpansion.json` / `waypointspaneloriginal.json`).

use crate::assets::Files;
use crate::draw::DrawList;
use crate::legacy_assets::{
    draw_legacy_text, draw_solid_rect, draw_sprite_frame, draw_sprite_frame_in_rect, paths,
    ClassicFontId, ClassicTextColor, LegacyTextAlign, LegacyUiAssets, LegacyUiRect, LegacyUiSpace,
};
use crate::waypoints_panel::WaypointState;

use super::borders::{
    draw_close_button, draw_dc6_button, draw_panel_backdrop, draw_text_in_box, local_rect,
    panel_rect, PanelSide, BUYSELL_BTN_SIZE,
};
use super::{LegacyPanelInput, LegacyPanelKind, LegacyPanelsHit};

// ---------------------------------------------------------------- Quest Log

/// Act tab dimensions in `expquesttabs.dc6` (`63x31`) and `questtabs.dc6` (`78x31`).
pub const EXP_ACT_TAB_W: f32 = 63.0;
pub const ORIG_ACT_TAB_W: f32 = 78.0;
pub const ACT_TAB_H: f32 = 31.0;

/// Quest icon dimensions (`a{1..5}q{1..6}.dc6`, `72x86`) inside `questsockets.dc6` (`80x95`).
pub const QUEST_ICON_W: f32 = 72.0;
pub const QUEST_ICON_H: f32 = 86.0;
pub const QUEST_SOCKET_W: f32 = 80.0;
pub const QUEST_SOCKET_H: f32 = 95.0;

/// 3x2 grid positions for the 6 quest icons inside the `320x432` Quest Log panel.
pub const QUEST_COLS: [f32; 3] = [24.0, 124.0, 224.0];
pub const QUEST_ROWS: [f32; 2] = [44.0, 138.0];

/// Close button position (`questlogpaneloriginal.json` `Cancel` at `(-42, 150)` -> `(278, 390)`).
pub const QUEST_CLOSE_POS: [f32; 2] = [278.0, 390.0];
/// Speech replay button position (`questlast.dc6`, `30x30`, `(-94, 152)` -> `(226, 392)`).
pub const QUEST_SPEECH_POS: [f32; 2] = [226.0, 392.0];

/// One quest slot on the active act page.
#[derive(Clone, Debug)]
pub struct LegacyQuestSlot<'a> {
    /// Global log index (`0..27`).
    pub log_index: u8,
    /// 1-based Act (`1..=5`).
    pub act: u8,
    /// 1-based quest icon index in the act (`1..=6`).
    pub icon_number: u8,
    /// 0-based grid position (`0..6`, col = `slot % 3`, row = `slot / 3`).
    pub slot: u8,
    pub title: &'a str,
    /// Frame inside `a{act}q{icon_number}.dc6` (`0` = default, `24` = completed).
    pub frame: usize,
    pub completed: bool,
}

/// Per-frame state for the classic Quest Log.
#[derive(Clone, Debug, Default)]
pub struct LegacyQuestLogFrame<'a> {
    pub expansion: bool,
    pub active_tab: usize,
    pub selected_quest: Option<u8>,
    pub quests: &'a [LegacyQuestSlot<'a>],
    pub short_description: &'a str,
    pub long_description: &'a str,
    pub speech_available: bool,
}

/// Returns the classic rectangle of act tab `tab` (`0..tab_count`) on the Quest Log.
#[inline]
pub fn quest_tab_rect(panel: LegacyUiRect, tab: usize, expansion: bool) -> LegacyUiRect {
    let tab_w = if expansion {
        EXP_ACT_TAB_W
    } else {
        ORIG_ACT_TAB_W
    };
    local_rect(
        [panel.x, panel.y],
        5.0 + (tab as f32) * tab_w,
        2.0,
        tab_w,
        ACT_TAB_H,
    )
}

/// Returns the classic rectangle of quest icon slot `slot` (`0..6`).
#[inline]
pub fn quest_slot_rect(panel: LegacyUiRect, slot: u8) -> Option<LegacyUiRect> {
    let col = usize::from(slot % 3);
    let row = usize::from(slot / 3);
    let x = *QUEST_COLS.get(col)?;
    let y = *QUEST_ROWS.get(row)?;
    Some(local_rect([panel.x, panel.y], x, y, QUEST_ICON_W, QUEST_ICON_H))
}

/// Returns the classic rectangle of the Quest Log close `X` button.
#[inline]
pub fn quest_close_rect(panel: LegacyUiRect) -> LegacyUiRect {
    local_rect(
        [panel.x, panel.y],
        QUEST_CLOSE_POS[0],
        QUEST_CLOSE_POS[1],
        BUYSELL_BTN_SIZE,
        BUYSELL_BTN_SIZE,
    )
}

/// Draws the classic Quest Log panel on the left `320x432` half.
pub fn draw_quest_log_panel(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyQuestLogFrame<'_>,
    input: &LegacyPanelInput,
) -> (LegacyUiRect, Option<LegacyPanelsHit>) {
    let panel = panel_rect(space, PanelSide::Left);
    let o = [panel.x, panel.y];
    let mut hit = None;

    draw_panel_backdrop(list, space, assets, files, paths::QUEST_BACKGROUND, 0, panel);

    // Act I..V (or I..IV) tabs
    let tab_count = if frame.expansion { 5 } else { 4 };
    let tabs_path = if frame.expansion {
        paths::EXP_QUEST_TABS
    } else {
        paths::QUEST_TABS
    };
    let tabs_sprite = assets.sprite(files, tabs_path);
    const ROMAN: [&str; 5] = ["I", "II", "III", "IV", "V"];

    for tab in 0..tab_count {
        let rect = quest_tab_rect(panel, tab, frame.expansion);
        let active = tab == frame.active_tab;
        let hovered = input.cursor_legacy.is_some_and(|p| rect.contains(p));
        let frame_idx = if active { tab * 2 } else { tab * 2 + 1 };

        if let Some(ref sp) = tabs_sprite {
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
            draw_text_in_box(
                list,
                space,
                assets,
                files,
                ClassicFontId::Font16,
                ROMAN[tab],
                rect,
                if active {
                    ClassicTextColor::Gold
                } else {
                    ClassicTextColor::Grey
                },
                LegacyTextAlign::Center,
            );
        }

        if hovered && input.clicked {
            hit = Some(LegacyPanelsHit::QuestTab(tab));
        }
    }

    // Quest sockets & 6 quest icons
    let sockets_sp = assets.sprite(files, paths::QUEST_SOCKETS);
    let done_sp = assets.sprite(files, paths::QUEST_DONE);
    for q in frame.quests {
        let Some(icon_rect) = quest_slot_rect(panel, q.slot) else {
            continue;
        };
        let is_selected = frame.selected_quest == Some(q.log_index);
        let is_hovered = input.cursor_legacy.is_some_and(|p| icon_rect.contains(p));

        if let Some(ref sock) = sockets_sp {
            draw_sprite_frame(
                list,
                space,
                sock,
                0,
                [icon_rect.x - 4.0, icon_rect.y - 4.0],
                [1.0; 4],
            );
        }

        let qpath = paths::quest_icon_path(q.act, q.icon_number);
        if let Some(sp) = assets.sprite(files, &qpath) {
            draw_sprite_frame_in_rect(list, space, &sp, q.frame, icon_rect, [1.0; 4]);
        } else {
            draw_solid_rect(list, space, icon_rect, [0.18, 0.15, 0.12, 0.94]);
        }

        if q.completed {
            if let Some(ref done) = done_sp {
                draw_sprite_frame_in_rect(list, space, done, 0, icon_rect, [1.0, 1.0, 1.0, 0.85]);
            }
        }

        if is_selected {
            draw_solid_rect(list, space, icon_rect, [0.95, 0.82, 0.45, 0.22]);
        } else if is_hovered {
            draw_solid_rect(list, space, icon_rect, [1.0, 1.0, 1.0, 0.12]);
        }

        if is_hovered && input.clicked {
            hit = Some(LegacyPanelsHit::QuestSelect(q.log_index));
        }
    }

    // Short & Long description boxes (`ShortDescription` at (26, 231), `LongDescription` at (16, 255))
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        frame.short_description,
        local_rect(o, 26.0, 231.0, 270.0, 22.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Center,
    );

    if !frame.long_description.is_empty() {
        if let Some(font) = assets.font(files, ClassicFontId::FontFormal10) {
            let lines = font.wrap_text(frame.long_description, 270.0);
            let joined = lines.into_iter().take(7).collect::<Vec<_>>().join("\n");
            draw_legacy_text(
                list,
                space,
                &font,
                &joined,
                [o[0] + 16.0, o[1] + 255.0],
                ClassicTextColor::White,
                LegacyTextAlign::Left,
                1.0,
            );
        }
    }

    // Speech replay button (`questlast.dc6`)
    if frame.speech_available {
        let speech_rect = local_rect(o, QUEST_SPEECH_POS[0], QUEST_SPEECH_POS[1], 30.0, 30.0);
        let (_, clicked) = draw_dc6_button(
            list,
            space,
            assets,
            files,
            paths::QUEST_LAST,
            speech_rect,
            0,
            1,
            input.cursor_legacy,
            input.down,
            input.clicked,
            true,
        );
        if clicked {
            hit = Some(LegacyPanelsHit::QuestSpeech);
        }
    }

    // Close button
    if draw_close_button(
        list,
        space,
        assets,
        files,
        quest_close_rect(panel),
        input.cursor_legacy,
        input.down,
        input.clicked,
    ) {
        hit = Some(LegacyPanelsHit::Close(LegacyPanelKind::QuestLog));
    }

    (panel, hit)
}

// ---------------------------------------------------------------- Waypoints

/// Classic Waypoint row geometry (`waypointspaneloriginal.json`):
/// first row at `(17, 61)`, `280x30`, vertical step `36px` (9 rows end at `y = 379`).
pub const WAYPOINT_ROW_X: f32 = 17.0;
pub const WAYPOINT_ROW_Y0: f32 = 61.0;
pub const WAYPOINT_ROW_W: f32 = 280.0;
pub const WAYPOINT_ROW_H: f32 = 30.0;
pub const WAYPOINT_ROW_STEP: f32 = 36.0;
pub const WAYPOINT_ICON_SIZE: f32 = 30.0;
pub const WAYPOINT_CLOSE_POS: [f32; 2] = [272.0, 386.0];

/// One destination row on the active Act tab of the classic Waypoint menu.
#[derive(Clone, Debug)]
pub struct LegacyWaypointRow<'a> {
    pub waypoint: u8,
    pub level_id: u16,
    pub name: &'a str,
    pub state: WaypointState,
    pub terrorized: bool,
}

/// Per-frame state for the classic Waypoint menu.
#[derive(Clone, Debug, Default)]
pub struct LegacyWaypointsFrame<'a> {
    pub expansion: bool,
    pub active_tab: usize,
    pub title: &'a str,
    pub rows: &'a [LegacyWaypointRow<'a>],
}

/// Returns the classic rectangle of Act tab `tab` on the Waypoint menu.
#[inline]
pub fn waypoint_tab_rect(panel: LegacyUiRect, tab: usize, expansion: bool) -> LegacyUiRect {
    let tab_w = if expansion {
        EXP_ACT_TAB_W
    } else {
        ORIG_ACT_TAB_W
    };
    local_rect(
        [panel.x, panel.y],
        5.0 + (tab as f32) * tab_w,
        3.0,
        tab_w,
        ACT_TAB_H,
    )
}

/// Returns the classic rectangle of destination row `row_index` (`0..9`).
#[inline]
pub fn waypoint_row_rect(panel: LegacyUiRect, row_index: usize) -> LegacyUiRect {
    local_rect(
        [panel.x, panel.y],
        WAYPOINT_ROW_X,
        WAYPOINT_ROW_Y0 + (row_index as f32) * WAYPOINT_ROW_STEP,
        WAYPOINT_ROW_W,
        WAYPOINT_ROW_H,
    )
}

/// Returns the classic rectangle of the Waypoint menu close `X` button.
#[inline]
pub fn waypoint_close_rect(panel: LegacyUiRect) -> LegacyUiRect {
    local_rect(
        [panel.x, panel.y],
        WAYPOINT_CLOSE_POS[0],
        WAYPOINT_CLOSE_POS[1],
        BUYSELL_BTN_SIZE,
        BUYSELL_BTN_SIZE,
    )
}

/// Draws the classic Waypoint menu on the left `320x432` half.
pub fn draw_waypoints_panel(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyWaypointsFrame<'_>,
    input: &LegacyPanelInput,
) -> (LegacyUiRect, Option<LegacyPanelsHit>) {
    let panel = panel_rect(space, PanelSide::Left);
    let o = [panel.x, panel.y];
    let mut hit = None;

    draw_panel_backdrop(
        list,
        space,
        assets,
        files,
        paths::WAYGATE_BACKGROUND,
        0,
        panel,
    );

    // Act tabs (`expwaygatetabs.dc6` / `waygatetabs.dc6`)
    let tab_count = if frame.expansion { 5 } else { 4 };
    let tabs_path = if frame.expansion {
        paths::EXP_WAYGATE_TABS
    } else {
        paths::WAYGATE_TABS
    };
    let tabs_sprite = assets.sprite(files, tabs_path);
    const ROMAN: [&str; 5] = ["I", "II", "III", "IV", "V"];

    for tab in 0..tab_count {
        let rect = waypoint_tab_rect(panel, tab, frame.expansion);
        let active = tab == frame.active_tab;
        let hovered = input.cursor_legacy.is_some_and(|p| rect.contains(p));
        let frame_idx = if active { tab * 2 } else { tab * 2 + 1 };

        if let Some(ref sp) = tabs_sprite {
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
            draw_text_in_box(
                list,
                space,
                assets,
                files,
                ClassicFontId::Font16,
                ROMAN[tab],
                rect,
                if active {
                    ClassicTextColor::Gold
                } else {
                    ClassicTextColor::Grey
                },
                LegacyTextAlign::Center,
            );
        }

        if hovered && input.clicked {
            hit = Some(LegacyPanelsHit::WaypointTab(tab));
        }
    }

    // Header title
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        if frame.title.is_empty() {
            "Waypoints"
        } else {
            frame.title
        },
        local_rect(o, 61.0, 34.0, 198.0, 22.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Center,
    );

    // Up to 9 waypoint destination rows with lit/unlit `waygateicons.dc6` gems
    let icons_sp = assets.sprite(files, paths::WAYGATE_ICONS);
    for (idx, row) in frame.rows.iter().take(9).enumerate() {
        let rect = waypoint_row_rect(panel, idx);
        let clickable = row.state == WaypointState::Unlocked;
        let hovered = input.cursor_legacy.is_some_and(|p| rect.contains(p));

        if hovered && clickable {
            draw_solid_rect(list, space, rect, [0.42, 0.34, 0.16, 0.28]);
        }

        let icon_rect = LegacyUiRect::new(rect.x, rect.y, WAYPOINT_ICON_SIZE, WAYPOINT_ICON_SIZE);
        let icon_frame = match row.state {
            WaypointState::Current => 0,
            WaypointState::Unlocked => {
                if hovered {
                    2
                } else {
                    1
                }
            }
            WaypointState::Locked | WaypointState::Unknown => 4,
        };
        if let Some(ref sp) = icons_sp {
            draw_sprite_frame_in_rect(list, space, sp, icon_frame, icon_rect, [1.0; 4]);
        } else {
            let dot = match row.state {
                WaypointState::Current => [0.22, 0.56, 0.96, 1.0],
                WaypointState::Unlocked => [0.85, 0.72, 0.32, 1.0],
                WaypointState::Locked | WaypointState::Unknown => [0.25, 0.25, 0.25, 0.9],
            };
            draw_solid_rect(list, space, icon_rect.inset(6.0, 6.0), dot);
        }

        let text_color = if row.terrorized {
            ClassicTextColor::Purple
        } else {
            match row.state {
                WaypointState::Unlocked => {
                    if hovered {
                        ClassicTextColor::Gold
                    } else {
                        ClassicTextColor::White
                    }
                }
                WaypointState::Current => ClassicTextColor::Blue,
                WaypointState::Locked | WaypointState::Unknown => ClassicTextColor::Grey,
            }
        };
        let label_rect = LegacyUiRect::new(rect.x + 36.0, rect.y, rect.w - 38.0, rect.h);
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            row.name,
            label_rect,
            text_color,
            LegacyTextAlign::Left,
        );

        if hovered && clickable && input.clicked {
            hit = Some(LegacyPanelsHit::WaypointSelect {
                waypoint: row.waypoint,
                level_id: row.level_id,
            });
        }
    }

    // Close button
    if draw_close_button(
        list,
        space,
        assets,
        files,
        waypoint_close_rect(panel),
        input.cursor_legacy,
        input.down,
        input.clicked,
    ) {
        hit = Some(LegacyPanelsHit::Close(LegacyPanelKind::Waypoints));
    }

    (panel, hit)
}
