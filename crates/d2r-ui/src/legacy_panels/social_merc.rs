//! Classic `800x600` Social & Mercenary Left Panels + Classic Drop Gold Modal:
//! - Mercenary Inventory (`hirelinginventorypanel.json`, `panel/npcinv.dc6`) &
//!   top-left classic Hireling portrait (`hireablespanel.json`, `hireables/*.dc6`)
//! - Party Panel (`partypanel.json`, `menu/party.dc6`, `partybuttons.dc6`, `partyboxes.dc6`)
//! - Drop Gold Modal (`dropgoldmodal.json`, `menu/dialogbackground.dc6`, `spinner.dc6`)

use crate::assets::Files;
use crate::character_panel::grouped_thousands;
use crate::draw::DrawList;
use crate::inventory::body_loc;
use crate::legacy_assets::{
    draw_solid_rect, draw_sprite_frame_in_rect, paths, ClassicFontId, ClassicTextColor,
    LegacyTextAlign, LegacyUiAssets, LegacyUiRect, LegacyUiSpace,
};

use super::borders::{
    draw_buysell_button, draw_classic_item, draw_close_button, draw_dc6_button,
    draw_panel_backdrop, draw_text_in_box, local_rect, panel_rect, LegacyGridItem, PanelSide,
    BTN_ACCEPT, BTN_CLOSE, BUYSELL_BTN_SIZE,
};
use super::{LegacyHoveredItem, LegacyPanelInput, LegacyPanelKind, LegacyPanelsHit};

// ---------------------------------------------------------------- Mercenary Inventory

/// 4 classic Mercenary equipment slots (`hirelinginventorypanel.json`).
#[derive(Clone, Copy, Debug)]
pub struct MercSlotDef {
    pub body_loc: u8,
    pub rect: [f32; 4],
    pub bg_path: &'static str,
    pub bg_frame: usize,
}

pub const MERC_SLOTS: [MercSlotDef; 4] = [
    MercSlotDef {
        body_loc: body_loc::HEAD,
        rect: [135.0, 5.0, 54.0, 51.0],
        bg_path: paths::INV_HELM_GLOVE,
        bg_frame: 1,
    },
    MercSlotDef {
        body_loc: body_loc::TORSO,
        rect: [133.0, 77.0, 56.0, 82.0],
        bg_path: paths::INV_ARMOR,
        bg_frame: 0,
    },
    MercSlotDef {
        body_loc: body_loc::RIGHT_ARM,
        rect: [20.0, 45.0, 55.0, 112.0],
        bg_path: paths::INV_WEAPONS,
        bg_frame: 0,
    },
    MercSlotDef {
        body_loc: body_loc::LEFT_ARM,
        rect: [250.0, 45.0, 55.0, 112.0],
        bg_path: paths::INV_WEAPONS,
        bg_frame: 0,
    },
];

pub const MERC_CLOSE_POS: [f32; 2] = [272.0, 385.0];

/// One equipped item on the mercenary.
#[derive(Clone, Debug)]
pub struct LegacyMercItem<'a> {
    pub body_loc: u8,
    pub item: LegacyGridItem<'a>,
}

/// Per-frame state for the classic Mercenary Inventory panel.
#[derive(Clone, Debug, Default)]
pub struct LegacyMercenaryFrame<'a> {
    pub name: &'a str,
    pub portrait_icon: Option<&'a str>,
    pub level: Option<u32>,
    pub experience: Option<u32>,
    pub next_level_xp: Option<u32>,
    pub life: [Option<u32>; 2],
    pub life_percent: Option<u16>,
    pub poisoned: bool,
    pub strength: Option<u32>,
    pub dexterity: Option<u32>,
    pub damage: Option<[u32; 2]>,
    pub defense: Option<i32>,
    pub resistances: [Option<i32>; 4],
    pub equipment: &'a [LegacyMercItem<'a>],
}

/// Returns the classic close button rect for the Mercenary panel.
#[inline]
pub fn merc_close_rect(panel: LegacyUiRect) -> LegacyUiRect {
    local_rect(
        [panel.x, panel.y],
        MERC_CLOSE_POS[0],
        MERC_CLOSE_POS[1],
        BUYSELL_BTN_SIZE,
        BUYSELL_BTN_SIZE,
    )
}

/// Draws the classic top-left hireling portrait (`hireablespanel.json`, `hireables/*.dc6`)
/// at `(15, 20)` whenever a living mercenary is active.
pub fn draw_classic_hireling_portrait(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyMercenaryFrame<'_>,
) -> LegacyUiRect {
    let rect = LegacyUiRect::new(15.0, 20.0, 46.0, 46.0);
    if let Some(icon) = frame.portrait_icon {
        let path = paths::hireable_dc6_path(icon);
        if let Some(sp) = assets.sprite(files, &path) {
            draw_sprite_frame_in_rect(list, space, &sp, 0, rect, [1.0; 4]);
        } else {
            draw_solid_rect(list, space, rect, [0.18, 0.15, 0.12, 0.92]);
        }
    } else {
        draw_solid_rect(list, space, rect, [0.18, 0.15, 0.12, 0.92]);
    }

    // Classic health bar right above the portrait (`x=0, y=-6, w=46, h=5`)
    let bar_bg = LegacyUiRect::new(rect.x, rect.y - 6.0, 46.0, 5.0);
    draw_solid_rect(list, space, bar_bg, [0.05, 0.05, 0.05, 0.85]);
    let frac = frame
        .life_percent
        .map(|p| (f32::from(p) / 100.0).clamp(0.0, 1.0))
        .unwrap_or(1.0);
    let bar_color = if frame.poisoned {
        [0.12, 0.72, 0.16, 1.0]
    } else if frac > 0.5 {
        [0.12, 0.72, 0.16, 1.0]
    } else if frac > 0.25 {
        [0.86, 0.76, 0.12, 1.0]
    } else {
        [0.82, 0.12, 0.12, 1.0]
    };
    draw_solid_rect(
        list,
        space,
        LegacyUiRect::new(bar_bg.x, bar_bg.y, bar_bg.w * frac, bar_bg.h),
        bar_color,
    );

    if !frame.name.is_empty() {
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            frame.name,
            LegacyUiRect::new(rect.x, rect.bottom() + 2.0, 110.0, 12.0),
            ClassicTextColor::Gold,
            LegacyTextAlign::Left,
        );
    }

    rect
}

/// Draws the classic Mercenary Inventory panel on the left `320x432` half (`panel/npcinv.dc6`).
pub fn draw_mercenary_panel(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyMercenaryFrame<'_>,
    input: &LegacyPanelInput,
) -> (LegacyUiRect, Option<LegacyPanelsHit>, Option<LegacyHoveredItem>) {
    let panel = panel_rect(space, PanelSide::Left);
    let o = [panel.x, panel.y];
    let mut hit = None;
    let mut hovered_item = None;

    draw_panel_backdrop(list, space, assets, files, paths::NPC_INV, 0, panel);

    // Optional mini hireling portrait inset in the upper-left corner of the paperdoll
    if let Some(icon) = frame.portrait_icon {
        let p_path = paths::hireable_dc6_path(icon);
        if let Some(sp) = assets.sprite(files, &p_path) {
            let p_rect = local_rect(o, 210.0, 8.0, 32.0, 32.0);
            draw_sprite_frame_in_rect(list, space, &sp, 0, p_rect, [1.0; 4]);
        }
    }

    // 4 Equipment Slots (Head, Torso, Right Arm, Left Arm)
    for slot in &MERC_SLOTS {
        let rect = local_rect(o, slot.rect[0], slot.rect[1], slot.rect[2], slot.rect[3]);
        let equipped = frame.equipment.iter().find(|e| e.body_loc == slot.body_loc);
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

        if is_hovered && input.clicked {
            hit = Some(LegacyPanelsHit::MercEquipmentSlot {
                body_loc: slot.body_loc,
                item_id: equipped.map(|e| e.item.id),
            });
        }
    }

    // Name, Life, XP, Level (`hirelinginventorypanel.json` coordinates)
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        frame.name,
        local_rect(o, 15.0, 196.0, 150.0, 18.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Left,
    );
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font8,
        "Life",
        local_rect(o, 180.0, 198.0, 50.0, 16.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Right,
    );
    let hp_str = match frame.life {
        [Some(c), Some(m)] => format!("{c}/{m}"),
        [Some(c), None] => c.to_string(),
        _ => "--".to_owned(),
    };
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::FontFormal10,
        &hp_str,
        local_rect(o, 238.0, 193.0, 80.0, 20.0),
        ClassicTextColor::White,
        LegacyTextAlign::Center,
    );

    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font8,
        "Experience",
        local_rect(o, 15.0, 218.0, 110.0, 12.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Center,
    );
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::FontFormal10,
        &frame
            .experience
            .map_or_else(|| "--".to_owned(), grouped_thousands),
        local_rect(o, 15.0, 230.0, 110.0, 16.0),
        ClassicTextColor::White,
        LegacyTextAlign::Center,
    );

    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font8,
        "Level",
        local_rect(o, 136.0, 218.0, 45.0, 12.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Center,
    );
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        &frame.level.map_or_else(|| "--".to_owned(), |v| v.to_string()),
        local_rect(o, 142.0, 230.0, 40.0, 16.0),
        ClassicTextColor::White,
        LegacyTextAlign::Center,
    );

    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font8,
        "Next Level",
        local_rect(o, 198.0, 218.0, 110.0, 12.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Center,
    );
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::FontFormal10,
        &frame
            .next_level_xp
            .map_or_else(|| "--".to_owned(), grouped_thousands),
        local_rect(o, 198.0, 230.0, 110.0, 16.0),
        ClassicTextColor::White,
        LegacyTextAlign::Center,
    );

    // Left column stats: Strength, Dexterity, Damage, Defense
    let left_stats: [(&str, String, f32, f32); 4] = [
        (
            "Strength",
            frame
                .strength
                .map_or_else(|| "--".to_owned(), |v| v.to_string()),
            267.0,
            260.0,
        ),
        (
            "Dexterity",
            frame
                .dexterity
                .map_or_else(|| "--".to_owned(), |v| v.to_string()),
            291.0,
            284.0,
        ),
        (
            "Damage",
            frame
                .damage
                .map_or_else(|| "--".to_owned(), |[a, b]| format!("{a}-{b}")),
            315.0,
            308.0,
        ),
        (
            "Defense",
            frame
                .defense
                .map_or_else(|| "--".to_owned(), |v| v.to_string()),
            339.0,
            333.0,
        ),
    ];
    for (label, val, ty, vy) in left_stats {
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            label,
            local_rect(o, 15.0, ty, 95.0, 18.0),
            ClassicTextColor::Gold,
            LegacyTextAlign::Left,
        );
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::FontFormal10,
            &val,
            local_rect(o, 109.0, vy, 45.0, 18.0),
            ClassicTextColor::White,
            LegacyTextAlign::Center,
        );
    }

    // Right column resistances
    let res_rows: [(&str, ClassicTextColor, f32, f32); 4] = [
        ("Fire Res.", ClassicTextColor::Red, 267.0, 260.0),
        ("Cold Res.", ClassicTextColor::Blue, 291.0, 284.0),
        ("Lightning", ClassicTextColor::Yellow, 315.0, 308.0),
        ("Poison", ClassicTextColor::Green, 339.0, 333.0),
    ];
    for (idx, &(label, color, ty, vy)) in res_rows.iter().enumerate() {
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            label,
            local_rect(o, 165.0, ty, 95.0, 18.0),
            ClassicTextColor::Gold,
            LegacyTextAlign::Left,
        );
        let text = frame.resistances[idx]
            .map_or_else(|| "--".to_owned(), |v| format!("{v}%"));
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::FontFormal10,
            &text,
            local_rect(o, 265.0, vy, 42.0, 18.0),
            color,
            LegacyTextAlign::Center,
        );
    }

    if draw_close_button(
        list,
        space,
        assets,
        files,
        merc_close_rect(panel),
        input.cursor_legacy,
        input.down,
        input.clicked,
    ) {
        hit = Some(LegacyPanelsHit::Close(LegacyPanelKind::Mercenary));
    }

    (panel, hit, hovered_item)
}

// ---------------------------------------------------------------- Party Panel

/// Classic Party Panel row container (`partypanel.json`).
pub const PARTY_LIST_ORIGIN: [f32; 2] = [10.0, 69.0];
pub const PARTY_ROW_W: f32 = 300.0;
pub const PARTY_ROW_H: f32 = 38.0;
pub const PARTY_CLOSE_POS: [f32; 2] = [278.0, 389.0];

/// One player row inside the classic Party Panel.
#[derive(Clone, Debug)]
pub struct LegacyPartyRow<'a> {
    pub name: &'a str,
    pub class_name: &'a str,
    pub level: Option<u32>,
    pub area: &'a str,
    pub is_local: bool,
    pub in_party: bool,
    pub invite_label: Option<&'a str>,
    pub can_invite_or_accept: bool,
    pub loot_allowed: bool,
    pub hardcore: bool,
    pub hostile: bool,
    pub squelched: bool,
}

/// Per-frame state for the classic Party Panel.
#[derive(Clone, Debug, Default)]
pub struct LegacyPartyFrame<'a> {
    pub local_name: &'a str,
    pub in_party: bool,
    pub rows: &'a [LegacyPartyRow<'a>],
}

/// Returns the classic Party close button rect.
#[inline]
pub fn party_close_rect(panel: LegacyUiRect) -> LegacyUiRect {
    local_rect(
        [panel.x, panel.y],
        PARTY_CLOSE_POS[0],
        PARTY_CLOSE_POS[1],
        BUYSELL_BTN_SIZE,
        BUYSELL_BTN_SIZE,
    )
}

/// Returns the classic rectangle of Party row `index` (`0..8`).
#[inline]
pub fn party_row_rect(panel: LegacyUiRect, index: usize) -> LegacyUiRect {
    local_rect(
        [panel.x, panel.y],
        PARTY_LIST_ORIGIN[0],
        PARTY_LIST_ORIGIN[1] + (index as f32) * PARTY_ROW_H,
        PARTY_ROW_W,
        PARTY_ROW_H,
    )
}

/// Draws the classic Party Panel on the left `320x432` half (`menu/party.dc6`).
pub fn draw_party_panel(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyPartyFrame<'_>,
    input: &LegacyPanelInput,
) -> (LegacyUiRect, Option<LegacyPanelsHit>) {
    let panel = panel_rect(space, PanelSide::Left);
    let o = [panel.x, panel.y];
    let mut hit = None;

    draw_panel_backdrop(list, space, assets, files, paths::PARTY, 0, panel);

    // Local player name & Leave Party button
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        frame.local_name,
        local_rect(o, 21.0, 14.0, 170.0, 19.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Left,
    );

    if frame.in_party {
        let leave_rect = local_rect(o, 227.0, 15.0, 53.0, 20.0);
        let (_, leave_click) = draw_dc6_button(
            list,
            space,
            assets,
            files,
            paths::PARTY_BUTTONS,
            leave_rect,
            0,
            1,
            input.cursor_legacy,
            input.down,
            input.clicked,
            true,
        );
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            "Leave",
            leave_rect,
            ClassicTextColor::White,
            LegacyTextAlign::Center,
        );
        if leave_click {
            hit = Some(LegacyPanelsHit::PartyLeave);
        }
    }

    // Player roster rows (up to 8 fit inside height 315)
    for (idx, row) in frame.rows.iter().take(8).enumerate() {
        let rr = party_row_rect(panel, idx);
        let ro = [rr.x, rr.y];

        // Hostile toggle (`partyboxes.dc6`: untoggled 6/7, toggled 4/5)
        if !row.is_local {
            let hostile_rect = local_rect(ro, 4.0, 9.0, 19.0, 19.0);
            let (nf, pf) = if row.hostile { (4, 5) } else { (6, 7) };
            let (_, click) = draw_dc6_button(
                list,
                space,
                assets,
                files,
                paths::PARTY_BOXES,
                hostile_rect,
                nf,
                pf,
                input.cursor_legacy,
                input.down,
                input.clicked,
                true,
            );
            if click {
                hit = Some(LegacyPanelsHit::PartyHostile { member: idx });
            }
        }

        // Name / Class / Level
        let name_color = if row.hostile {
            ClassicTextColor::Red
        } else if row.in_party {
            ClassicTextColor::Green
        } else {
            ClassicTextColor::White
        };
        let sub = match row.level {
            Some(lvl) => format!("{} L{lvl}", row.class_name),
            None => row.class_name.to_owned(),
        };
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::FontFormal10,
            row.name,
            local_rect(ro, 26.0, 2.0, 90.0, 15.0),
            name_color,
            LegacyTextAlign::Left,
        );
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            &sub,
            local_rect(ro, 26.0, 18.0, 90.0, 14.0),
            ClassicTextColor::Gold,
            LegacyTextAlign::Left,
        );

        // Current area
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            row.area,
            local_rect(ro, 116.0, 11.0, 62.0, 22.0),
            ClassicTextColor::White,
            LegacyTextAlign::Left,
        );

        // Invite / Accept / Cancel button (`partybuttons.dc6`, `53x20`)
        if !row.is_local {
            if let Some(label) = row.invite_label {
                let inv_rect = local_rect(ro, 180.0, 1.0, 53.0, 20.0);
                let (_, click) = draw_dc6_button(
                    list,
                    space,
                    assets,
                    files,
                    paths::PARTY_BUTTONS,
                    inv_rect,
                    0,
                    1,
                    input.cursor_legacy,
                    input.down,
                    input.clicked,
                    row.can_invite_or_accept,
                );
                draw_text_in_box(
                    list,
                    space,
                    assets,
                    files,
                    ClassicFontId::Font8,
                    label,
                    inv_rect,
                    if row.can_invite_or_accept {
                        ClassicTextColor::White
                    } else {
                        ClassicTextColor::Grey
                    },
                    LegacyTextAlign::Center,
                );
                if click {
                    hit = Some(LegacyPanelsHit::PartyInvite { member: idx });
                }
            }

            // Hardcore Loot Corpse toggle (`partyboxes.dc6`: untoggled 12/13, toggled 14/15)
            if row.hardcore {
                let loot_rect = local_rect(ro, 235.0, 2.0, 19.0, 19.0);
                let (nf, pf) = if row.loot_allowed { (14, 15) } else { (12, 13) };
                let (_, click) = draw_dc6_button(
                    list,
                    space,
                    assets,
                    files,
                    paths::PARTY_BOXES,
                    loot_rect,
                    nf,
                    pf,
                    input.cursor_legacy,
                    input.down,
                    input.clicked,
                    true,
                );
                if click {
                    hit = Some(LegacyPanelsHit::PartyLoot { member: idx });
                }
            }

            // Squelch toggle (`partyboxes.dc6`: untoggled 8/9, toggled 10/11)
            let squelch_rect = local_rect(ro, 277.0, 2.0, 19.0, 19.0);
            let (nf, pf) = if row.squelched { (10, 11) } else { (8, 9) };
            let (_, click) = draw_dc6_button(
                list,
                space,
                assets,
                files,
                paths::PARTY_BOXES,
                squelch_rect,
                nf,
                pf,
                input.cursor_legacy,
                input.down,
                input.clicked,
                true,
            );
            if click {
                hit = Some(LegacyPanelsHit::PartySquelch { member: idx });
            }
        }
    }

    if draw_close_button(
        list,
        space,
        assets,
        files,
        party_close_rect(panel),
        input.cursor_legacy,
        input.down,
        input.clicked,
    ) {
        hit = Some(LegacyPanelsHit::Close(LegacyPanelKind::Party));
    }

    (panel, hit)
}

// ---------------------------------------------------------------- Drop Gold Modal

/// Per-frame state for the classic Drop / Stash / Trade Gold modal (`dropgoldmodal.json`).
#[derive(Clone, Debug, Default)]
pub struct LegacyGoldModalFrame<'a> {
    pub title: &'a str,
    pub amount_text: &'a str,
    pub confirm_enabled: bool,
}

/// Returns the classic centered rectangle of the Drop Gold modal (`210x160` at `anchor (0.5, 0.5)`).
#[inline]
pub fn gold_modal_rect(space: &LegacyUiSpace) -> LegacyUiRect {
    space.anchored_rect([0.5, 0.5], -105.0, -80.0, 210.0, 160.0)
}

/// Draws the classic Drop Gold modal (`dialogbackground.dc6`, `spinner.dc6`, `buysellbtn.dc6`).
pub fn draw_gold_modal(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyGoldModalFrame<'_>,
    input: &LegacyPanelInput,
) -> (LegacyUiRect, Option<LegacyPanelsHit>) {
    let rect = gold_modal_rect(space);
    let o = [rect.x, rect.y];
    let mut hit = None;

    if let Some(bg) = assets.sprite(files, paths::DIALOG_BACKGROUND) {
        draw_sprite_frame_in_rect(list, space, &bg, 0, rect, [1.0; 4]);
    } else {
        draw_solid_rect(list, space, rect, [0.09, 0.08, 0.07, 0.96]);
    }

    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        frame.title,
        local_rect(o, 8.0, 8.0, 194.0, 52.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Center,
    );

    // Numeric input box + spinner up/down (`spinner.dc6`, `15x12`)
    let input_rect = local_rect(o, 35.0, 70.0, 128.0, 26.0);
    draw_solid_rect(list, space, input_rect, [0.02, 0.02, 0.02, 0.92]);
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        frame.amount_text,
        input_rect,
        ClassicTextColor::White,
        LegacyTextAlign::Center,
    );

    let up_rect = local_rect(o, 168.0, 70.0, 15.0, 12.0);
    let (_, up_click) = draw_dc6_button(
        list,
        space,
        assets,
        files,
        paths::SPINNER,
        up_rect,
        0,
        1,
        input.cursor_legacy,
        input.down,
        input.clicked,
        true,
    );
    if up_click {
        hit = Some(LegacyPanelsHit::GoldModalSpinUp);
    }

    let down_rect = local_rect(o, 168.0, 84.0, 15.0, 12.0);
    let (_, down_click) = draw_dc6_button(
        list,
        space,
        assets,
        files,
        paths::SPINNER,
        down_rect,
        2,
        3,
        input.cursor_legacy,
        input.down,
        input.clicked,
        true,
    );
    if down_click {
        hit = Some(LegacyPanelsHit::GoldModalSpinDown);
    }

    // Confirm (`buysellbtn.dc6` f16/17) and Cancel (`buysellbtn.dc6` f10/11)
    let (_, ok_click) = draw_buysell_button(
        list,
        space,
        assets,
        files,
        local_rect(o, 35.0, 115.0, BUYSELL_BTN_SIZE, BUYSELL_BTN_SIZE),
        BTN_ACCEPT,
        input.cursor_legacy,
        input.down,
        input.clicked,
        frame.confirm_enabled,
    );
    if ok_click {
        hit = Some(LegacyPanelsHit::GoldModalConfirm);
    }

    let (_, cancel_click) = draw_buysell_button(
        list,
        space,
        assets,
        files,
        local_rect(o, 140.0, 115.0, BUYSELL_BTN_SIZE, BUYSELL_BTN_SIZE),
        BTN_CLOSE,
        input.cursor_legacy,
        input.down,
        input.clicked,
        true,
    );
    if cancel_click {
        hit = Some(LegacyPanelsHit::GoldModalCancel);
    }

    (rect, hit)
}
