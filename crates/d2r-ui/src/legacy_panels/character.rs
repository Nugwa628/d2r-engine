//! Classic `800x600` Character Sheet (`characterstatspanel.json`, `invchar6.dc6` frames `0..4`).

use crate::assets::Files;
use crate::character_panel::{computed_value_tip, grouped_thousands, Attribute, CharacterSheet, Measured};
use crate::draw::DrawList;
use crate::legacy_overlay::{
    draw_legacy_tooltip, LegacyTooltipFrame, LegacyTooltipLine, LegacyTooltipPlacement,
};
use crate::legacy_assets::{
    draw_sprite_frame, paths, ClassicFontId, ClassicTextColor, LegacyTextAlign, LegacyUiAssets,
    LegacyUiRect, LegacyUiSpace,
};

use super::borders::{
    draw_close_button, draw_dc6_button, draw_panel_backdrop, draw_text_in_box, local_rect,
    panel_rect, PanelSide, BUYSELL_BTN_SIZE,
};
use super::{LegacyPanelInput, LegacyPanelKind, LegacyPanelsHit};

/// Classic `+` stat-spend button coordinates inside the `320x432` Character Sheet
/// (`characterstatspanel.json`: `StrengthPointButton`, `DexPointButton`, `VitalityPointButton`,
/// `EnergyPointButton`).
pub const STAT_BUTTON_POS: [(Attribute, [f32; 2], [f32; 2]); 4] = [
    (Attribute::Strength, [122.0, 74.0], [125.0, 76.0]),
    (Attribute::Dexterity, [122.0, 136.0], [125.0, 138.0]),
    (Attribute::Vitality, [122.0, 222.0], [125.0, 224.0]),
    (Attribute::Energy, [122.0, 284.0], [125.0, 286.0]),
];

/// Classic `level.dc6` stat-spend button size (`30x30`).
pub const STAT_BTN_SIZE: f32 = 30.0;

/// Close button position (`characterstatspanel.json` `CloseButton`).
pub const CLOSE_BTN_POS: [f32; 2] = [128.0, 388.0];

/// Returns the classic rectangle of the `+` spend button for `attr`.
#[inline]
pub fn stat_button_rect(panel: LegacyUiRect, attr: Attribute) -> LegacyUiRect {
    let pos = STAT_BUTTON_POS
        .iter()
        .find(|(a, _, _)| *a == attr)
        .map(|(_, _, p)| *p)
        .unwrap_or([125.0, 76.0]);
    local_rect([panel.x, panel.y], pos[0], pos[1], STAT_BTN_SIZE, STAT_BTN_SIZE)
}

/// Returns the classic rectangle of the Character Sheet close `X` button.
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

/// Per-frame state for the classic Character Sheet.
#[derive(Clone, Copy, Debug, Default)]
pub struct LegacyCharacterFrame<'a> {
    pub sheet: CharacterSheet<'a>,
    /// Which attributes currently accept a stat-point spend click (`[Str, Dex, Vit, Ene]`).
    pub can_spend: [bool; 4],
}

fn format_damage(m: Measured<[u32; 2]>) -> String {
    match m {
        Measured::Missing => "--".to_owned(),
        Measured::One([lo, hi]) => format!("{lo}-{hi}"),
        Measured::Two([a0, a1], [b0, b1]) => format!("{a0}-{a1}\n{b0}-{b1}"),
    }
}

fn format_rating(m: Measured<u32>) -> String {
    match m {
        Measured::Missing => "--".to_owned(),
        Measured::One(v) => v.to_string(),
        Measured::Two(a, b) => format!("{a}\n{b}"),
    }
}

/// The classic value boxes with a computed tooltip, as `(layout path, panel-local x, y, w, h)`.
const VALUE_TIP_BOXES: [(&str, [f32; 4]); 14] = [
    ("StrengthStat", [75.0, 83.0, 40.0, 17.0]),
    ("DexStat", [75.0, 145.0, 40.0, 17.0]),
    ("VitalityStat", [75.0, 231.0, 40.0, 17.0]),
    ("EnergyStat", [75.0, 292.0, 40.0, 17.0]),
    ("LeftSkillStats/Rating/AttackRatingStat", [271.0, 145.0, 40.0, 20.0]),
    ("RightSkillStats/Rating/AttackRatingStat", [271.0, 167.0, 40.0, 20.0]),
    ("ArmorClass", [272.0, 191.0, 37.0, 20.0]),
    ("MaxStamina", [232.0, 229.0, 40.0, 20.0]),
    ("MaxHP", [232.0, 253.0, 40.0, 20.0]),
    ("MaxMana", [232.0, 290.0, 40.0, 20.0]),
    ("FireText", [271.0, 330.0, 42.0, 19.0]),
    ("ColdText", [271.0, 354.0, 42.0, 19.0]),
    ("LightningText", [271.0, 378.0, 42.0, 19.0]),
    ("PoisonText", [271.0, 402.0, 42.0, 19.0]),
];

/// The value box under the cursor and its tooltip text.
pub fn hovered_value_tip(
    panel: LegacyUiRect,
    sheet: &CharacterSheet<'_>,
    cursor: Option<[f32; 2]>,
) -> Option<(LegacyUiRect, String)> {
    let cursor = cursor?;
    let (path, rect) = VALUE_TIP_BOXES.iter().find_map(|&(path, [x, y, w, h])| {
        let rect = local_rect([panel.x, panel.y], x, y, w, h);
        rect.contains(cursor).then_some((path, rect))
    })?;
    let hidden = (path.starts_with("Left") && sheet.left.rating_row == Some(false))
        || (path.starts_with("Right") && sheet.right.rating_row == Some(false));
    if hidden {
        return None;
    }
    computed_value_tip(path, sheet, None).map(|text| (rect, text))
}

/// Draws the hovered value's tooltip; call after every side panel so none covers it.
pub fn draw_character_tooltip(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyCharacterFrame<'_>,
    input: &LegacyPanelInput,
) -> Option<LegacyUiRect> {
    let panel = panel_rect(space, PanelSide::Left);
    let (anchor_legacy, text) = hovered_value_tip(panel, &frame.sheet, input.cursor_legacy)?;
    let lines: Vec<_> = text
        .split('\n')
        .map(|line| LegacyTooltipLine::new(line, ClassicTextColor::White))
        .collect();
    let tooltip = LegacyTooltipFrame {
        lines: &lines,
        anchor_legacy,
        placement: LegacyTooltipPlacement::AboveAnchor,
        use_9slice_border: false,
        font: ClassicFontId::Font16,
    };
    draw_legacy_tooltip(list, space, assets, files, &tooltip)
}

/// Draws the authentic classic Character Sheet on the left `320x432` panel (`invchar6.dc6` f0..3)
/// and returns any click hit.
pub fn draw_character_panel(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyCharacterFrame<'_>,
    input: &LegacyPanelInput,
) -> (LegacyUiRect, Option<LegacyPanelsHit>) {
    let panel = panel_rect(space, PanelSide::Left);
    let o = [panel.x, panel.y];
    let mut hit = None;

    draw_panel_backdrop(list, space, assets, files, paths::INV_CHAR_6, 0, panel);

    let s = &frame.sheet;

    // Header: Name & Class
    if let Some(name) = s.name {
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            name,
            local_rect(o, 10.0, 9.0, 171.0, 15.0),
            ClassicTextColor::Gold,
            LegacyTextAlign::Center,
        );
    }
    if let Some(class_name) = s.class_name {
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            class_name,
            local_rect(o, 194.0, 9.0, 116.0, 15.0),
            ClassicTextColor::White,
            LegacyTextAlign::Center,
        );
    }

    // Level / Experience / Next Level
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font8,
        "Level",
        local_rect(o, 9.0, 33.0, 45.0, 12.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Center,
    );
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        &s.level.map_or_else(|| "--".to_owned(), |v| v.to_string()),
        local_rect(o, 11.0, 45.0, 45.0, 18.0),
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
        local_rect(o, 65.0, 33.0, 116.0, 12.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Center,
    );
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::FontFormal10,
        &s.experience.map_or_else(|| "--".to_owned(), grouped_thousands),
        local_rect(o, 66.0, 45.0, 116.0, 18.0),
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
        local_rect(o, 193.0, 33.0, 116.0, 12.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Center,
    );
    let next_xp = if s.max_level {
        "0".to_owned()
    } else {
        s.level_bounds
            .map_or_else(|| "--".to_owned(), |[_, next]| grouped_thousands(next))
    };
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::FontFormal10,
        &next_xp,
        local_rect(o, 194.0, 45.0, 116.0, 18.0),
        ClassicTextColor::White,
        LegacyTextAlign::Center,
    );

    // Primary attributes: Str / Dex / Vit / Ene
    let attr_rows: [(&str, f32, f32); 4] = [
        ("Strength", 83.0, 83.0),
        ("Dexterity", 146.0, 145.0),
        ("Vitality", 231.0, 231.0),
        ("Energy", 293.0, 292.0),
    ];
    for (idx, &(label, ty, vy)) in attr_rows.iter().enumerate() {
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::FontFormal10,
            label,
            local_rect(o, 10.0, ty, 65.0, 17.0),
            ClassicTextColor::Gold,
            LegacyTextAlign::Left,
        );
        let base = s.attributes[idx];
        let total = s.attribute_totals[idx];
        let shown = total.or(base);
        let color = match (base, total) {
            (Some(b), Some(t)) if t > b => ClassicTextColor::Blue,
            _ => ClassicTextColor::White,
        };
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            &shown.map_or_else(|| "--".to_owned(), |v| v.to_string()),
            local_rect(o, 75.0, vy, 40.0, 17.0),
            color,
            LegacyTextAlign::Center,
        );
    }

    // Stat spend `+` buttons (shown while unspent stat points > 0)
    let points_remaining = s.stat_points.unwrap_or(0);
    if points_remaining > 0 {
        for (idx, &(attr, bg_pos, _)) in STAT_BUTTON_POS.iter().enumerate() {
            let enabled = frame.can_spend[idx];
            if let Some(socket) = assets.sprite(files, paths::LEVEL_SOCKET) {
                draw_sprite_frame(
                    list,
                    space,
                    &socket,
                    0,
                    [o[0] + bg_pos[0], o[1] + bg_pos[1]],
                    [1.0; 4],
                );
            }
            let btn_rect = stat_button_rect(panel, attr);
            let (_, clicked) = draw_dc6_button(
                list,
                space,
                assets,
                files,
                paths::LEVEL_UP,
                btn_rect,
                0,
                1,
                input.cursor_legacy,
                input.down,
                input.clicked,
                enabled,
            );
            if clicked {
                hit = Some(LegacyPanelsHit::StatSpend {
                    attr,
                    shift: input.shift,
                    ctrl: input.ctrl,
                });
            }
        }

        // Unused stat points banner (`skillpoints.dc6`)
        if let Some(banner) = assets.sprite(files, paths::SKILL_POINTS) {
            draw_sprite_frame(list, space, &banner, 0, [o[0] + 3.0, o[1] + 341.0], [1.0; 4]);
        }
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            "Stat Points",
            local_rect(o, 10.0, 345.0, 80.0, 20.0),
            ClassicTextColor::Red,
            LegacyTextAlign::Left,
        );
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            &points_remaining.to_string(),
            local_rect(o, 91.0, 343.0, 40.0, 20.0),
            ClassicTextColor::Red,
            LegacyTextAlign::Center,
        );
    }

    // Left & Right Skill Damage / Attack Rating (`LeftSkillStats` at (161, 81), `RightSkillStats` at (161, 105))
    let skill_blocks = [(&s.left, 81.0, 145.0), (&s.right, 105.0, 167.0)];
    for (sk, dmg_y, ar_y) in skill_blocks {
        let name = sk.skill.unwrap_or("Attack");
        if sk.damage_row != Some(false) {
            draw_text_in_box(
                list,
                space,
                assets,
                files,
                ClassicFontId::Font8,
                name,
                local_rect(o, 161.0, dmg_y + 2.0, 100.0, 18.0),
                ClassicTextColor::Gold,
                LegacyTextAlign::Left,
            );
            draw_text_in_box(
                list,
                space,
                assets,
                files,
                ClassicFontId::FontFormal10,
                &format_damage(sk.damage),
                local_rect(o, 261.0, dmg_y, 50.0, 20.0),
                ClassicTextColor::White,
                LegacyTextAlign::Center,
            );
        }
        if sk.rating_row != Some(false) {
            draw_text_in_box(
                list,
                space,
                assets,
                files,
                ClassicFontId::Font8,
                "Attack Rating",
                local_rect(o, 161.0, ar_y, 110.0, 18.0),
                ClassicTextColor::Gold,
                LegacyTextAlign::Left,
            );
            draw_text_in_box(
                list,
                space,
                assets,
                files,
                ClassicFontId::FontFormal10,
                &format_rating(sk.rating),
                local_rect(o, 271.0, ar_y, 40.0, 20.0),
                ClassicTextColor::White,
                LegacyTextAlign::Center,
            );
        }
    }

    // Defense
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::FontFormal10,
        "Defense",
        local_rect(o, 162.0, 192.0, 110.0, 20.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Left,
    );
    let (def_text, def_color) = if s.defense_zero_running {
        ("- -".to_owned(), ClassicTextColor::Red)
    } else {
        (
            s.defense.map_or_else(|| "--".to_owned(), |d| d.to_string()),
            ClassicTextColor::White,
        )
    };
    draw_text_in_box(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        &def_text,
        local_rect(o, 272.0, 191.0, 37.0, 20.0),
        def_color,
        LegacyTextAlign::Center,
    );

    // Stamina / Life / Mana (`Max` at x=232, `Current` at x=272)
    let vitals: [(&str, [Option<u32>; 2], f32, f32); 3] = [
        ("Stamina", s.stamina, 231.0, 229.0),
        ("Life", s.life, 255.0, 253.0),
        ("Mana", s.mana, 293.0, 290.0),
    ];
    for (label, [cur, max], ty, vy) in vitals {
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::FontFormal10,
            label,
            local_rect(o, 162.0, ty, 68.0, 20.0),
            ClassicTextColor::Gold,
            LegacyTextAlign::Left,
        );
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::FontFormal10,
            &max.map_or_else(|| "--".to_owned(), |v| v.to_string()),
            local_rect(o, 232.0, vy, 40.0, 20.0),
            ClassicTextColor::White,
            LegacyTextAlign::Center,
        );
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::FontFormal10,
            &cur.map_or_else(|| "--".to_owned(), |v| v.to_string()),
            local_rect(o, 272.0, vy, 40.0, 20.0),
            ClassicTextColor::White,
            LegacyTextAlign::Center,
        );
    }

    // Resistances (Fire=Red, Cold=Blue, Lightning=Yellow, Poison=Green — classic element colors)
    let resists: [(&str, ClassicTextColor, f32, f32); 4] = [
        ("Fire Resistance", ClassicTextColor::Red, 333.0, 330.0),
        ("Cold Resistance", ClassicTextColor::Blue, 357.0, 354.0),
        ("Lightning Res.", ClassicTextColor::Yellow, 381.0, 378.0),
        ("Poison Res.", ClassicTextColor::Green, 405.0, 402.0),
    ];
    for (idx, &(label, elem_color, ty, vy)) in resists.iter().enumerate() {
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font8,
            label,
            local_rect(o, 175.0, ty, 95.0, 19.0),
            ClassicTextColor::Gold,
            LegacyTextAlign::Left,
        );
        let (val_str, val_color) = match s.resistances[idx] {
            Some(v) => {
                let capped = s.resistance_caps[idx].is_some_and(|cap| v >= cap);
                let color = if v < 0 {
                    ClassicTextColor::Red
                } else if capped {
                    ClassicTextColor::Gold
                } else {
                    elem_color
                };
                (format!("{v}%"), color)
            }
            None => ("--".to_owned(), ClassicTextColor::White),
        };
        draw_text_in_box(
            list,
            space,
            assets,
            files,
            ClassicFontId::FontFormal10,
            &val_str,
            local_rect(o, 271.0, vy, 42.0, 19.0),
            val_color,
            LegacyTextAlign::Center,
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
        hit = Some(LegacyPanelsHit::Close(LegacyPanelKind::Character));
    }

    (panel, hit)
}
