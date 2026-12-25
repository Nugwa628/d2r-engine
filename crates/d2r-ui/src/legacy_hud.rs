//! Authentic classic Diablo II `800x600` and `640x480` bottom HUD, globes,
//! skill bar & skill select speedbar, 4/16-slot belt, expandable mini-panel,
//! level-up badges, and top-right durability indicator.
//!
//! Geometry, offsets, and asset paths follow the installed classic SD layouts
//! (`data/global/ui/layouts/hudpanel.json`, `minimenupanel.json`, and
//! `skillselect.json`). All sprites and classic bitmap fonts emit
//! [`crate::draw::Tex::SheetNearest`] quads through [`LegacyUiSpace`].

use std::cell::OnceCell;
use std::collections::HashMap;

use serde_json::Value;

use crate::assets::Files;
use crate::draw::{DrawList, Rect};
use crate::hud::{durability_frame, DurabilityBand, DurabilityPart};
use crate::legacy_assets::{
    draw_legacy_text, draw_legacy_text_rgba, draw_solid_rect, draw_sprite_frame,
    draw_sprite_frame_clipped_bottom_up, draw_sprite_frame_in_rect, paths, ClassicFontId,
    ClassicTextColor, LegacyTextAlign, LegacyUiAssets, LegacyUiRect, LegacyUiSpace,
};
use crate::playtest_hud::{MiniMenu, Side, UNUSABLE_TINT};

/// Installed classic SD layout filenames.
pub const HUD_PANEL_SD: &str = "hudpanel.json";
pub const MINI_MENU_PANEL_SD: &str = "minimenupanel.json";
pub const SKILL_SELECT_SD: &str = "skillselect.json";

/// Native height of the classic HUD root container (`hudpanel.json` `rect.height`).
pub const HUD_HEIGHT: f32 = 104.0;
/// Solid bottom bar height (`hudpanel.json` `solidFillHeight` / `BGClickCatcher` y=55).
pub const HUD_BAR_TOP_OFFSET: f32 = 55.0;
/// Left & Right section width in `hudpanel.json`.
pub const SIDE_SECTION_W: f32 = 165.0;
/// Center section width in `hudpanel.json`.
pub const MIDDLE_SECTION_W: f32 = 310.0;
/// Classic orb diameter (`hlthmana.dc6` 80x80).
pub const GLOBE_SIZE: f32 = 80.0;
/// Classic skill icon button size (`*skillicon.dc6` 48x48).
pub const SKILL_BUTTON_SIZE: f32 = 48.0;
/// Classic item cell size (`_profilesd.json` `$ItemCellSize`).
pub const BELT_CELL_SIZE: f32 = 29.0;
/// Belt cell offset inside a row (`hudpanel.json` `Belt.cellOffsetInRow`).
pub const BELT_CELL_OFFSET: [f32; 2] = [1.0, 2.0];
/// Belt cell padding (`hudpanel.json` `Belt.cellPadding`).
pub const BELT_CELL_PADDING: [f32; 2] = [2.0, 3.0];
/// Belt row pitch (`cellSize.y + cellPadding.y` = 29 + 3 = 32, matching `ctrlpnl_popbelt.dc6`).
pub const BELT_ROW_PITCH: f32 = BELT_CELL_SIZE + BELT_CELL_PADDING[1];
/// Belt popped row strip dimensions (`ctrlpnl_popbelt.dc6` 125x32).
pub const BELT_ROW_SIZE: [f32; 2] = [125.0, 32.0];
/// Number of classic belt columns.
pub const BELT_COLUMNS: u8 = 4;
/// Maximum number of classic belt rows (16 slots).
pub const BELT_MAX_ROWS: u8 = 4;
/// Number of segments on the classic experience bar.
pub const EXP_SEGMENTS: usize = 10;

/// Verified `hudpanel.json` `background800Offsets` (`800ctrlpnl7.dc6` frames 0..=5).
pub const BG_800_OFFSETS: [f32; 6] = [0.0, 165.0, 293.0, 421.0, 549.0, 683.0];
/// Verified `hudpanel.json` `background640Offsets` (`ctrlpnl7.dc6` frames 0..=4).
pub const BG_640_OFFSETS: [f32; 5] = [0.0, 165.0, 293.0, 421.0, 523.0];

/// Classic `minimenupanel.json` dimensions & button spacing.
const MINI_PANEL_Y_OFFSET: f32 = -73.0;
const MINI_PANEL_MP_W: f32 = 176.0;
const MINI_PANEL_SP_W: f32 = 156.0;
const MINI_PANEL_H: f32 = 26.0;
const MINI_PANEL_SIDEWAYS_OFFSET: f32 = 130.0;
const MINI_BTN_ORIGIN: [f32; 2] = [3.0, 3.0];
const MINI_BTN_SIZE: f32 = 20.0;
const MINI_BTN_SPACING: f32 = 1.0;

/// Classic `skillselect.json` vertical anchor offset and horizontal tray margin.
const SKILL_SELECT_Y_OFFSET: f32 = -86.0;
const SKILL_SELECT_MARGIN_X: f32 = 80.0;

/// Classic `hudpanel.json` `displayGroups` category order (top -> bottom).
const SKILL_SELECT_GROUPS: &[&[&str]] = &[
    &["otherClass", "charged", "scroll"],
    &["class1"],
    &["class2"],
    &["class3"],
    &["common"],
];

/// Classic button entries in `minipanelbtn.dc6` (20x20, 2 frames per button: normal, pressed).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LegacyMiniMenuButton {
    Character,
    Inventory,
    SkillTree,
    Party,
    AutoMap,
    MessageLog,
    QuestLog,
    PauseMenu,
}

impl LegacyMiniMenuButton {
    /// Multiplayer 8-button order (`minipanel.dc6`, 176x26).
    pub const MULTIPLAYER: [Self; 8] = [
        Self::Character,
        Self::Inventory,
        Self::SkillTree,
        Self::Party,
        Self::AutoMap,
        Self::MessageLog,
        Self::QuestLog,
        Self::PauseMenu,
    ];

    /// Singleplayer 7-button order (`minipanel_s.dc6`, 156x26 — omits Party).
    pub const SINGLEPLAYER: [Self; 7] = [
        Self::Character,
        Self::Inventory,
        Self::SkillTree,
        Self::AutoMap,
        Self::MessageLog,
        Self::QuestLog,
        Self::PauseMenu,
    ];

    /// Base frame index inside `data/global/ui/panel/minipanelbtn.dc6` (`base` = normal, `base + 1` = pressed).
    #[inline]
    pub const fn frame_base(self) -> usize {
        match self {
            Self::Character => 0,
            Self::Inventory => 2,
            Self::SkillTree => 4,
            Self::Party => 6,
            Self::AutoMap => 8,
            Self::MessageLog => 10,
            Self::QuestLog => 12,
            Self::PauseMenu => 14,
        }
    }

    /// Maps to the shared [`MiniMenu`] enum (`None` only for classic `MessageLog`).
    #[inline]
    pub const fn to_mini_menu(self) -> Option<MiniMenu> {
        match self {
            Self::Character => Some(MiniMenu::Character),
            Self::Inventory => Some(MiniMenu::Inventory),
            Self::SkillTree => Some(MiniMenu::SkillTree),
            Self::Party => Some(MiniMenu::Party),
            Self::AutoMap => Some(MiniMenu::AutoMap),
            Self::MessageLog => None,
            Self::QuestLog => Some(MiniMenu::QuestLog),
            Self::PauseMenu => Some(MiniMenu::PauseMenu),
        }
    }

    /// Default English tooltip label when no localized string table override is supplied.
    #[inline]
    pub const fn default_label(self) -> &'static str {
        match self {
            Self::Character => "Character",
            Self::Inventory => "Inventory",
            Self::SkillTree => "Skill Tree",
            Self::Party => "Party Screen",
            Self::AutoMap => "Automap",
            Self::MessageLog => "Message Log",
            Self::QuestLog => "Quest Log",
            Self::PauseMenu => "Game Menu",
        }
    }
}

/// Interactive hit targets produced by [`LegacyHudLayout::hit_test_legacy`] and [`draw_legacy_hud`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyHudHit {
    LifeGlobe,
    ManaGlobe,
    LeftSkill,
    RightSkill,
    SkillSelectTile {
        side: Side,
        skill_id: u16,
        source: Option<u32>,
    },
    RunToggle,
    StaminaBar,
    ExpBar,
    MiniMenuToggle,
    MiniMenuButton(LegacyMiniMenuButton),
    MiniMenuBackground,
    BeltSlot {
        slot: u8,
        popped: bool,
    },
    StatUp,
    SkillUp,
    QuestAlert,
    BottomBarBackground,
}

/// Reference to one classic `48x48` skill icon inside a class or shared `*skillicon.dc6`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LegacySkillIconRef<'a> {
    /// Classic DC6 path (e.g. `paths::SKILL_ICON_PA` or `paths::SKILL_ICON_SHARED`)
    /// or an HD skill sprite path which is mapped automatically via [`legacy_skill_icon_path`].
    pub path: &'a str,
    /// Normal frame index (`skilldesc.txt` `IconCel`); pressed state draws `frame + 1`.
    pub frame: usize,
}

/// Maps an HD skill sprite path (e.g. `data/hd/global/ui/spells/paladin/paskillicon.sprite`)
/// or classic DC6 path directly to the installed classic `data/global/ui/spells/*skillicon.dc6` path.
pub fn legacy_skill_icon_path(sheet_path: &str) -> &'static str {
    let lower = sheet_path.trim().replace('\\', "/").to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(lower.as_str());
    let stem = file
        .trim_end_matches(".sprite")
        .trim_end_matches(".dc6");
    match stem {
        "amskillicon" => paths::SKILL_ICON_AM,
        "soskillicon" => paths::SKILL_ICON_SO,
        "neskillicon" => paths::SKILL_ICON_NE,
        "paskillicon" => paths::SKILL_ICON_PA,
        "baskillicon" => paths::SKILL_ICON_BA,
        "drskillicon" => paths::SKILL_ICON_DR,
        "asskillicon" => paths::SKILL_ICON_AS,
        "waskillicon" => paths::SKILL_ICON_WA,
        _ => paths::SKILL_ICON_SHARED,
    }
}

/// Returns the installed classic skill icon path for class id `0..=7`, or shared `skillicon.dc6` otherwise.
#[inline]
pub const fn legacy_skill_icon_for_class(class_id: u8) -> &'static str {
    paths::class_skill_icon_path(class_id)
}

/// Active left or right skill button inputs.
#[derive(Clone, Copy, Debug, Default)]
pub struct LegacySkillSlotInput<'a> {
    pub skill_id: Option<u16>,
    pub source: Option<u32>,
    pub icon: Option<LegacySkillIconRef<'a>>,
    pub hotkey: Option<&'a str>,
    pub quantity: Option<u32>,
    pub unusable: bool,
    pub pressed: bool,
}

/// One selectable skill tile in the classic Skill Speedbar / Skill Select flyout.
#[derive(Clone, Copy, Debug)]
pub struct LegacySkillChoice<'a> {
    pub id: u16,
    pub source: Option<u32>,
    pub icon: LegacySkillIconRef<'a>,
    /// Classic `skillselect.json` category: `"class1"`, `"class2"`, `"class3"`,
    /// `"common"`, `"otherClass"`, `"charged"`, or `"scroll"`.
    pub category: &'a str,
    pub hotkey: Option<&'a str>,
    pub quantity: Option<u32>,
    pub unusable: bool,
}

/// Identity of a placed tile inside [`LegacyHudLayout::skill_select_tiles`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacySkillTilePlacement {
    pub choice_index: usize,
    pub side: Side,
    pub skill_id: u16,
    pub source: Option<u32>,
    pub rect: LegacyUiRect,
}

/// One occupied belt slot (slots `0..16`, `slot = col + 4 * row`, row `0` = bottom bar).
#[derive(Clone, Copy, Debug)]
pub struct LegacyBeltSlotInput<'a> {
    pub slot: u8,
    pub item_id: u32,
    /// Classic `invfile` stem (e.g. `"invhp1"`) or `data/global/items/*.dc6` path.
    pub icon_invfile: Option<&'a str>,
    pub label: &'a str,
}

/// Complete frame input for [`LegacyHudLayout::compute`] and [`draw_legacy_hud`].
#[derive(Clone, Copy, Debug, Default)]
pub struct LegacyHudInput<'a> {
    pub life_cur: Option<u32>,
    pub life_max: Option<u32>,
    pub life_preview_frac: Option<f32>,
    pub poisoned: bool,
    pub always_show_life: bool,

    pub mana_cur: Option<u32>,
    pub mana_max: Option<u32>,
    pub mana_preview_frac: Option<f32>,
    pub mana_drained: bool,
    pub always_show_mana: bool,

    pub stamina_cur: Option<u32>,
    pub stamina_max: Option<u32>,
    /// High-precision stamina fill ratio (`0.0..=1.0`), falling back to `stamina_cur / stamina_max`.
    pub stamina_fill: Option<f32>,
    pub stamina_potion: bool,

    pub running: bool,
    pub run_pressed: bool,

    /// Progress within current level (`0.0..=1.0`).
    pub exp_frac: Option<f32>,
    /// `[current_xp, next_level_xp]` for hover tooltip.
    pub exp_points: Option<[u32; 2]>,

    pub stat_points: u32,
    pub skill_points: u32,
    pub new_quest: bool,

    pub left_panel_open: bool,
    pub right_panel_open: bool,

    pub left_skill: LegacySkillSlotInput<'a>,
    pub right_skill: LegacySkillSlotInput<'a>,

    pub skill_select_open: Option<Side>,
    pub skill_select_choices: &'a [LegacySkillChoice<'a>],
    pub skill_select_selected: Option<(u16, Option<u32>)>,

    /// Total rows available on the equipped belt (`1..=4`).
    pub belt_rows: u8,
    /// Whether the upper rows (`1..belt_rows`) are currently expanded.
    pub belt_open: bool,
    pub belt_items: &'a [LegacyBeltSlotInput<'a>],
    pub belt_hotkeys: [Option<&'a str>; 4],
    /// Column stack counts shown bottom-right on the closed belt row when `> 1`.
    pub belt_column_counts: [Option<u8>; 4],

    pub mini_panel_open: bool,
    pub multiplayer: bool,
    pub mini_panel_pressed: Option<LegacyMiniMenuButton>,

    pub durability_parts: &'a [(DurabilityPart, DurabilityBand)],
    pub top_right_lines: usize,

    pub cursor_screen: [f32; 2],
    pub mouse_down: bool,
    pub mouse_pressed: bool,
    pub mouse_released: bool,
    pub right_pressed: bool,
    pub time_sec: f64,
}

impl LegacyHudInput<'_> {
    /// Clamped life fill fraction in `0.0..=1.0`.
    pub fn life_frac(&self) -> f32 {
        resource_frac(self.life_cur, self.life_max)
    }

    /// Clamped mana fill fraction in `0.0..=1.0`.
    pub fn mana_frac(&self) -> f32 {
        resource_frac(self.mana_cur, self.mana_max)
    }

    /// Clamped stamina fill fraction in `0.0..=1.0`.
    pub fn stamina_frac(&self) -> f32 {
        if let Some(f) = self.stamina_fill.filter(|f| f.is_finite()) {
            return f.clamp(0.0, 1.0);
        }
        resource_frac(self.stamina_cur, self.stamina_max)
    }

    /// True when stamina is known and depleted (0 or <= 1%), flashing red in classic style.
    pub fn stamina_depleted(&self) -> bool {
        let known = self.stamina_fill.is_some()
            || (self.stamina_cur.is_some() && self.stamina_max.is_some_and(|m| m > 0));
        known && !self.stamina_potion && self.stamina_frac() <= 0.01
    }
}

fn resource_frac(cur: Option<u32>, max: Option<u32>) -> f32 {
    match (cur, max) {
        (Some(c), Some(m)) if m > 0 => (c as f32 / m as f32).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// Resolved classic-space geometry for every HUD widget and interactive region.
#[derive(Clone, Debug)]
pub struct LegacyHudLayout {
    pub is_640: bool,
    pub src_size: [f32; 2],
    pub panel: LegacyUiRect,
    /// Bottom solid control bar click-catcher (`y = src_h - 49..src_h`).
    pub bottom_bar_cover: LegacyUiRect,
    /// Background frame tiles `(frame_idx, [x, bottom_y])` for `800ctrlpnl7.dc6` or `ctrlpnl7.dc6`.
    pub bg_tiles: Vec<(usize, [f32; 2])>,
    pub life_globe: LegacyUiRect,
    pub life_overlay_pos: [f32; 2],
    pub life_value_pos: [f32; 2],
    pub mana_globe: LegacyUiRect,
    pub mana_overlay_pos: [f32; 2],
    pub mana_value_pos: [f32; 2],
    pub left_skill: LegacyUiRect,
    pub right_skill: LegacyUiRect,
    pub exp_bar: LegacyUiRect,
    pub exp_hit: LegacyUiRect,
    pub run_button: LegacyUiRect,
    pub stamina_bar: LegacyUiRect,
    pub mini_menu_toggle: LegacyUiRect,
    pub belt_origin: [f32; 2],
    /// All 16 classic belt slot rects (`slot = col + 4 * row`, `29x29`).
    pub belt_cells: [LegacyUiRect; 16],
    /// Popped row strip rects (`ctrlpnl_popbelt.dc6`, `125x32`) for rows 1..=3.
    pub belt_popped_rows: [LegacyUiRect; 3],
    /// Active belt rows currently visible (`1` closed, `1..=4` popped).
    pub belt_visible_rows: u8,
    pub stat_up: Option<LegacyUiRect>,
    pub skill_up: Option<LegacyUiRect>,
    pub quest_alert: Option<LegacyUiRect>,
    pub mini_panel_tray: Option<LegacyUiRect>,
    pub mini_panel_buttons: Vec<(LegacyMiniMenuButton, LegacyUiRect)>,
    pub skill_select_tiles: Vec<LegacySkillTilePlacement>,
    pub durability_rect: Option<LegacyUiRect>,
}

impl LegacyHudLayout {
    /// Computes exact classic `800x600` or `640x480` HUD layout coordinates matching
    /// `hudpanel.json`, `minimenupanel.json`, and `skillselect.json`.
    pub fn compute(space: &LegacyUiSpace, input: &LegacyHudInput<'_>) -> Self {
        let [src_w, src_h] = space.src_size();
        let is_640 = space.is_640();
        let base_w: f32 = if is_640 { 640.0 } else { 800.0 };
        let bar_w = base_w.min(src_w);
        let bar_x = ((src_w - bar_w) * 0.5).max(0.0);
        let panel_y = src_h - HUD_HEIGHT;
        let panel = LegacyUiRect::new(bar_x, panel_y, bar_w, HUD_HEIGHT);
        let bottom_bar_cover =
            LegacyUiRect::new(bar_x, panel_y + HUD_BAR_TOP_OFFSET, bar_w, HUD_HEIGHT - HUD_BAR_TOP_OFFSET);

        let bg_tiles: Vec<(usize, [f32; 2])> = if is_640 {
            BG_640_OFFSETS
                .iter()
                .enumerate()
                .map(|(i, &x)| (i, [bar_x + x, src_h]))
                .collect()
        } else {
            BG_800_OFFSETS
                .iter()
                .enumerate()
                .map(|(i, &x)| (i, [bar_x + x, src_h]))
                .collect()
        };

        // Left section (width 165, anchored to left edge of centered HUD bar)
        let left_x = bar_x;
        let life_globe = LegacyUiRect::new(left_x + 29.0, panel_y + 11.0, GLOBE_SIZE, GLOBE_SIZE);
        let life_overlay_pos = [life_globe.x - 1.0, life_globe.y];
        let life_value_pos = [life_globe.x + 36.0, life_globe.y - 2.0];
        let left_skill = LegacyUiRect::new(
            left_x + 117.0,
            panel_y + 56.0,
            SKILL_BUTTON_SIZE,
            SKILL_BUTTON_SIZE,
        );

        // Right section (width 165, anchored to right edge of centered HUD bar)
        let right_x = bar_x + bar_w - SIDE_SECTION_W;
        let mana_globe = LegacyUiRect::new(right_x + 54.0, panel_y + 11.0, GLOBE_SIZE, GLOBE_SIZE);
        let mana_overlay_pos = [mana_globe.x + 1.0, mana_globe.y - 4.0];
        let mana_value_pos = [mana_globe.x + 31.0, mana_globe.y - 2.0];
        let right_skill = LegacyUiRect::new(
            right_x,
            panel_y + 56.0,
            SKILL_BUTTON_SIZE,
            SKILL_BUTTON_SIZE,
        );

        // Middle section (width 310, horizontally centered inside the HUD bar)
        let mid_x = bar_x + (bar_w - MIDDLE_SECTION_W) * 0.5;
        let exp_bar = LegacyUiRect::new(mid_x + 11.0, panel_y + 65.0, 119.0, 2.0);
        let exp_hit = LegacyUiRect::new(exp_bar.x - 2.0, exp_bar.y - 4.0, exp_bar.w + 4.0, exp_bar.h + 6.0);
        let run_button = LegacyUiRect::new(mid_x + 10.0, panel_y + 74.0, 16.0, 20.0);
        let stamina_bar = LegacyUiRect::new(mid_x + 28.0, panel_y + 77.0, 102.0, 18.0);
        let mini_menu_toggle = LegacyUiRect::new(mid_x + 147.0, panel_y + 64.0, 15.0, 24.0);

        // Belt (4x4 classic 29x29 cells, row 0 in bottom bar, rows 1..3 popped upward)
        let belt_origin = [mid_x + 176.0, panel_y + 63.0];
        let col_pitch = BELT_CELL_SIZE + BELT_CELL_PADDING[0];
        let belt_cells = std::array::from_fn(|slot| {
            let col = (slot % usize::from(BELT_COLUMNS)) as f32;
            let row = (slot / usize::from(BELT_COLUMNS)) as f32;
            let x = belt_origin[0] + BELT_CELL_OFFSET[0] + col * col_pitch;
            let y = belt_origin[1] - row * BELT_ROW_PITCH + BELT_CELL_OFFSET[1];
            LegacyUiRect::new(x, y, BELT_CELL_SIZE, BELT_CELL_SIZE)
        });
        let belt_popped_rows = std::array::from_fn(|idx| {
            let row = (idx + 1) as f32;
            LegacyUiRect::new(
                belt_origin[0],
                belt_origin[1] - row * BELT_ROW_PITCH,
                BELT_ROW_SIZE[0],
                BELT_ROW_SIZE[1],
            )
        });
        let max_rows = input.belt_rows.clamp(1, BELT_MAX_ROWS);
        let belt_visible_rows = if input.belt_open { max_rows } else { 1 };

        // Level-up StatUp, SkillUp, QuestAlert buttons (`level.dc6` 30x30)
        let stat_up = (input.stat_points > 0).then(|| {
            let (mut x, y) = if is_640 {
                (bar_x + 43.0, panel_y - 40.0)
            } else {
                (bar_x + 206.0, panel_y + 66.0)
            };
            if input.left_panel_open {
                x += 320.0;
            }
            LegacyUiRect::new(x, y, 30.0, 30.0)
        });
        let skill_up = (input.skill_points > 0).then(|| {
            let (mut x, y) = if is_640 {
                (bar_x + 570.0, panel_y - 40.0)
            } else {
                (bar_x + 563.0, panel_y + 66.0)
            };
            if input.right_panel_open {
                x -= 320.0;
            }
            LegacyUiRect::new(x, y, 30.0, 30.0)
        });
        let quest_alert = input.new_quest.then(|| {
            let mut x = bar_x + 43.0;
            let y = if is_640 {
                panel_y - 95.0
            } else {
                panel_y - 95.0 + 55.0
            };
            if input.left_panel_open {
                x += if is_640 { 320.0 } else { 400.0 };
            }
            LegacyUiRect::new(x, y, 30.0, 30.0)
        });

        // Expandable Mini-Panel (`minimenupanel.json`)
        let (mini_panel_tray, mini_panel_buttons) = if input.mini_panel_open {
            let tray_w = if input.multiplayer {
                MINI_PANEL_MP_W
            } else {
                MINI_PANEL_SP_W
            };
            let sideways = match (input.left_panel_open, input.right_panel_open) {
                (true, false) => MINI_PANEL_SIDEWAYS_OFFSET,
                (false, true) => -MINI_PANEL_SIDEWAYS_OFFSET,
                _ => 0.0,
            };
            let tray_x = (src_w * 0.5 + sideways - tray_w * 0.5).clamp(0.0, (src_w - tray_w).max(0.0));
            let tray_y = src_h + MINI_PANEL_Y_OFFSET;
            let tray = LegacyUiRect::new(tray_x, tray_y, tray_w, MINI_PANEL_H);
            let buttons_slice: &[LegacyMiniMenuButton] = if input.multiplayer {
                &LegacyMiniMenuButton::MULTIPLAYER
            } else {
                &LegacyMiniMenuButton::SINGLEPLAYER
            };
            let pitch = MINI_BTN_SIZE + MINI_BTN_SPACING;
            let btns = buttons_slice
                .iter()
                .enumerate()
                .map(|(i, &kind)| {
                    let r = LegacyUiRect::new(
                        tray.x + MINI_BTN_ORIGIN[0] + (i as f32) * pitch,
                        tray.y + MINI_BTN_ORIGIN[1],
                        MINI_BTN_SIZE,
                        MINI_BTN_SIZE,
                    );
                    (kind, r)
                })
                .collect();
            (Some(tray), btns)
        } else {
            (None, Vec::new())
        };

        // Classic Skill Speedbar / Skill Select flyout (`skillselect.json`)
        let skill_select_tiles = match input.skill_select_open {
            Some(side) => place_skill_select_tiles_in(side, input.skill_select_choices, bar_x, bar_w, src_h),
            None => Vec::new(),
        };

        // Top-right durability warning (`duroicon.dc6` 48x64)
        let has_durability_warn = input
            .durability_parts
            .iter()
            .any(|&(_, band)| matches!(band, DurabilityBand::Damaged | DurabilityBand::Broken));
        let durability_rect = has_durability_warn.then(|| {
            let y = 12.0 + (input.top_right_lines as f32) * 14.0;
            LegacyUiRect::new((src_w - 60.0).max(0.0), y, 48.0, 64.0)
        });

        Self {
            is_640,
            src_size: [src_w, src_h],
            panel,
            bottom_bar_cover,
            bg_tiles,
            life_globe,
            life_overlay_pos,
            life_value_pos,
            mana_globe,
            mana_overlay_pos,
            mana_value_pos,
            left_skill,
            right_skill,
            exp_bar,
            exp_hit,
            run_button,
            stamina_bar,
            mini_menu_toggle,
            belt_origin,
            belt_cells,
            belt_popped_rows,
            belt_visible_rows,
            stat_up,
            skill_up,
            quest_alert,
            mini_panel_tray,
            mini_panel_buttons,
            skill_select_tiles,
            durability_rect,
        }
    }

    /// Bounding rectangle covering the bottom belt row (row 0) plus its frame margins,
    /// used for classic belt hover-open tracking.
    pub fn belt_bottom_row_rect(&self) -> LegacyUiRect {
        LegacyUiRect::new(
            self.belt_origin[0],
            self.belt_origin[1],
            BELT_ROW_SIZE[0],
            BELT_ROW_SIZE[1],
        )
    }

    /// Bounding rectangle covering all currently visible belt rows (`1..=belt_visible_rows`).
    pub fn belt_visible_bounds(&self) -> LegacyUiRect {
        let rows = self.belt_visible_rows.clamp(1, BELT_MAX_ROWS) as f32;
        let top = self.belt_origin[1] - (rows - 1.0) * BELT_ROW_PITCH;
        LegacyUiRect::new(
            self.belt_origin[0],
            top,
            BELT_ROW_SIZE[0],
            rows * BELT_ROW_PITCH,
        )
    }

    /// Exact circular hit test for a classic 80x80 life or mana globe.
    #[inline]
    pub fn globe_contains(globe: LegacyUiRect, pos_legacy: [f32; 2]) -> bool {
        let c = globe.center();
        let dx = pos_legacy[0] - c[0];
        let dy = pos_legacy[1] - c[1];
        let r = globe.w * 0.5;
        dx * dx + dy * dy <= r * r
    }

    /// Hit-tests classic framebuffer coordinates `pos_legacy` against every active HUD element
    /// in top-to-bottom interactive priority order.
    pub fn hit_test_legacy(&self, pos_legacy: [f32; 2]) -> Option<LegacyHudHit> {
        // 1. Open skill select flyout tiles
        for tile in &self.skill_select_tiles {
            if tile.rect.contains(pos_legacy) {
                return Some(LegacyHudHit::SkillSelectTile {
                    side: tile.side,
                    skill_id: tile.skill_id,
                    source: tile.source,
                });
            }
        }

        // 2. Open mini-panel buttons and tray
        if let Some(tray) = self.mini_panel_tray {
            for &(btn, rect) in &self.mini_panel_buttons {
                if rect.contains(pos_legacy) {
                    return Some(LegacyHudHit::MiniMenuButton(btn));
                }
            }
            if tray.contains(pos_legacy) {
                return Some(LegacyHudHit::MiniMenuBackground);
            }
        }

        // 3. Popped belt rows (slots 4..visible_rows*4)
        let visible_slots = usize::from(self.belt_visible_rows.clamp(1, BELT_MAX_ROWS)) * usize::from(BELT_COLUMNS);
        for slot in usize::from(BELT_COLUMNS)..visible_slots {
            if self.belt_cells[slot].contains(pos_legacy) {
                return Some(LegacyHudHit::BeltSlot {
                    slot: slot as u8,
                    popped: true,
                });
            }
        }
        // Popped row strip background (between cells)
        for row_idx in 0..usize::from(self.belt_visible_rows.saturating_sub(1)) {
            if self.belt_popped_rows[row_idx].contains(pos_legacy) {
                return Some(LegacyHudHit::BottomBarBackground);
            }
        }

        // 4. Floating / wing level-up and quest buttons
        if self.stat_up.is_some_and(|r| r.contains(pos_legacy)) {
            return Some(LegacyHudHit::StatUp);
        }
        if self.skill_up.is_some_and(|r| r.contains(pos_legacy)) {
            return Some(LegacyHudHit::SkillUp);
        }
        if self.quest_alert.is_some_and(|r| r.contains(pos_legacy)) {
            return Some(LegacyHudHit::QuestAlert);
        }

        // 5. Left & Right active skill buttons
        if self.left_skill.contains(pos_legacy) {
            return Some(LegacyHudHit::LeftSkill);
        }
        if self.right_skill.contains(pos_legacy) {
            return Some(LegacyHudHit::RightSkill);
        }

        // 6. Bottom belt row cells (slots 0..4)
        for slot in 0..usize::from(BELT_COLUMNS) {
            if self.belt_cells[slot].contains(pos_legacy) {
                return Some(LegacyHudHit::BeltSlot {
                    slot: slot as u8,
                    popped: false,
                });
            }
        }

        // 7. Center bar interactive controls
        if self.mini_menu_toggle.contains(pos_legacy) {
            return Some(LegacyHudHit::MiniMenuToggle);
        }
        if self.run_button.contains(pos_legacy) {
            return Some(LegacyHudHit::RunToggle);
        }
        if self.stamina_bar.contains(pos_legacy) {
            return Some(LegacyHudHit::StaminaBar);
        }
        if self.exp_hit.contains(pos_legacy) {
            return Some(LegacyHudHit::ExpBar);
        }

        // 8. Circular Life & Mana globes
        if Self::globe_contains(self.life_globe, pos_legacy) {
            return Some(LegacyHudHit::LifeGlobe);
        }
        if Self::globe_contains(self.mana_globe, pos_legacy) {
            return Some(LegacyHudHit::ManaGlobe);
        }

        // 9. Solid bottom bar click catcher
        if self.bottom_bar_cover.contains(pos_legacy) {
            return Some(LegacyHudHit::BottomBarBackground);
        }

        None
    }

    /// Hit-tests swapchain coordinates `cursor_screen` through `space`.
    /// Returns `None` when the pointer is inside pillarbox bars or over the open world viewport.
    pub fn hit_test_screen(
        &self,
        space: &LegacyUiSpace,
        cursor_screen: [f32; 2],
    ) -> Option<LegacyHudHit> {
        let p = space.point_to_legacy(cursor_screen)?;
        self.hit_test_legacy(p)
    }

    /// Returns `true` when `pos_legacy` falls over any opaque HUD element (never over the open world).
    #[inline]
    pub fn covers_legacy(&self, pos_legacy: [f32; 2]) -> bool {
        self.hit_test_legacy(pos_legacy).is_some()
    }

    /// Returns `true` when `cursor_screen` falls over any active classic HUD element.
    #[inline]
    pub fn covers_screen(&self, space: &LegacyUiSpace, cursor_screen: [f32; 2]) -> bool {
        self.hit_test_screen(space, cursor_screen).is_some()
    }

    /// Returns output-pixel rectangles covering the active classic HUD regions for client occlusion.
    pub fn screen_occlusion_rects(&self, space: &LegacyUiSpace) -> Vec<Rect> {
        let mut out = Vec::with_capacity(8);
        out.push(space.rect_to_screen(self.bottom_bar_cover));
        out.push(space.rect_to_screen(self.life_globe));
        out.push(space.rect_to_screen(self.mana_globe));
        if self.belt_visible_rows > 1 {
            out.push(space.rect_to_screen(self.belt_visible_bounds()));
        }
        if let Some(tray) = self.mini_panel_tray {
            out.push(space.rect_to_screen(tray));
        }
        if let Some(r) = self.stat_up {
            out.push(space.rect_to_screen(r));
        }
        if let Some(r) = self.skill_up {
            out.push(space.rect_to_screen(r));
        }
        if let Some(r) = self.quest_alert {
            out.push(space.rect_to_screen(r));
        }
        for tile in &self.skill_select_tiles {
            out.push(space.rect_to_screen(tile.rect));
        }
        out
    }
}

/// Computes classic `skillselect.json` tile placements bottom-up from `src_h - 86`.
pub fn place_skill_select_tiles(
    side: Side,
    choices: &[LegacySkillChoice<'_>],
    src_w: f32,
    src_h: f32,
) -> Vec<LegacySkillTilePlacement> {
    place_skill_select_tiles_in(side, choices, 0.0, src_w, src_h)
}

fn place_skill_select_tiles_in(
    side: Side,
    choices: &[LegacySkillChoice<'_>],
    bar_x: f32,
    bar_w: f32,
    src_h: f32,
) -> Vec<LegacySkillTilePlacement> {
    let mut rows: Vec<Vec<usize>> = vec![Vec::new(); SKILL_SELECT_GROUPS.len()];
    for (idx, c) in choices.iter().enumerate() {
        if let Some(group) = SKILL_SELECT_GROUPS
            .iter()
            .position(|cats| cats.iter().any(|&cat| cat == c.category))
        {
            rows[group].push(idx);
        }
    }
    for row in &mut rows {
        // Descending skill id inside each row matches classic & D2R SkillSelect order.
        row.sort_by(|&a, &b| choices[b].id.cmp(&choices[a].id));
    }
    rows.retain(|r| !r.is_empty());

    let bottom_y = src_h + SKILL_SELECT_Y_OFFSET;
    let tile = SKILL_BUTTON_SIZE;
    let margin = SKILL_SELECT_MARGIN_X.min((bar_w - tile).max(0.0));
    let n_rows = rows.len();
    let mut out = Vec::new();

    for (r_idx, row) in rows.iter().enumerate() {
        let y = (bottom_y - tile - ((n_rows - 1 - r_idx) as f32) * tile).max(0.0);
        let row_w = (row.len() as f32) * tile;
        for (c_idx, &choice_idx) in row.iter().enumerate() {
            let x = match side {
                Side::Left => {
                    let start_x = if margin + row_w <= bar_w {
                        bar_x + margin
                    } else {
                        bar_x + (bar_w - row_w).max(0.0)
                    };
                    start_x + (c_idx as f32) * tile
                }
                Side::Right => {
                    let end_x = if bar_w - margin - row_w >= 0.0 {
                        bar_x + bar_w - margin
                    } else {
                        bar_x + row_w.min(bar_w)
                    };
                    end_x - ((c_idx + 1) as f32) * tile
                }
            };
            let choice = &choices[choice_idx];
            out.push(LegacySkillTilePlacement {
                choice_index: choice_idx,
                side,
                skill_id: choice.id,
                source: choice.source,
                rect: LegacyUiRect::new(x, y, tile, tile),
            });
        }
    }
    out
}

/// Result returned by [`draw_legacy_hud`] for one frame.
#[derive(Clone, Debug)]
pub struct LegacyHudFrame {
    pub layout: LegacyHudLayout,
    pub hovered: Option<LegacyHudHit>,
    /// Left-click target (fired on `mouse_released` over a HUD hit target).
    pub clicked: Option<LegacyHudHit>,
    /// Left-press target (fired on `mouse_pressed` over a HUD hit target).
    pub pressed: Option<LegacyHudHit>,
    /// Right-click target (fired on `right_pressed` over a HUD hit target, e.g. belt potion use).
    pub right_clicked: Option<LegacyHudHit>,
    /// True when the pointer lies over any classic HUD widget or bottom control bar.
    pub covers_cursor: bool,
}

/// Lazily maps HD item sprite paths (e.g. `data/hd/global/ui/items/misc/potion/healing_potion.sprite`
/// or `items/misc/potion/healing_potion`) to authentic classic `invfile` stems (`invhp3`) using the
/// installed `data/hd/items/items.json` and `data/global/excel/{misc,armor,weapons}.txt`.
#[derive(Default)]
pub struct LegacyItemIconMap {
    hd_to_invfile: OnceCell<HashMap<String, String>>,
}

impl LegacyItemIconMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves either an already-classic `invfile` / `data/global/items/*.dc6` or an HD
    /// item sprite path (`items/...` / `data/hd/global/ui/items/...sprite`) into a classic `invfile` stem.
    pub fn resolve_invfile(&self, files: &dyn Files, art: &str) -> Option<String> {
        let trimmed = art.trim();
        if trimmed.is_empty() {
            return None;
        }
        let lower = trimmed.replace('\\', "/").to_ascii_lowercase();
        // Already a classic DC6 path or bare classic invfile stem (no '/' and no '.sprite').
        if lower.starts_with("data/global/items/") || lower.ends_with(".dc6") {
            let stem = lower
                .trim_start_matches('/')
                .trim_start_matches("data/global/items/")
                .trim_end_matches(".dc6");
            return (!stem.is_empty()).then(|| stem.to_owned());
        }
        if !lower.contains('/') && !lower.ends_with(".sprite") {
            return Some(lower);
        }

        let map = self.hd_to_invfile.get_or_init(|| build_hd_to_invfile_map(files));
        let norm = normalize_hd_item_key(&lower);
        if let Some(inv) = map.get(&norm) {
            return Some(inv.clone());
        }
        // Fallback: try stripping leading folder (`misc/`, `armor/`, `weapon/`).
        if let Some((_, rest)) = norm.split_once('/') {
            if let Some(inv) = map.get(rest) {
                return Some(inv.clone());
            }
        }
        None
    }

    /// Inserts a test mapping from normalized HD asset key to classic `invfile` stem.
    #[cfg(test)]
    pub fn with_entries(entries: &[(&str, &str)]) -> Self {
        let cell = OnceCell::new();
        let mut map = HashMap::new();
        for &(k, v) in entries {
            map.insert(normalize_hd_item_key(k), v.to_ascii_lowercase());
        }
        let _ = cell.set(map);
        Self { hd_to_invfile: cell }
    }
}

fn normalize_hd_item_key(raw: &str) -> String {
    let lower = raw.trim().replace('\\', "/").to_ascii_lowercase();
    let stripped = lower
        .trim_start_matches('/')
        .trim_start_matches("data/hd/global/ui/items/")
        .trim_start_matches("items/")
        .trim_end_matches(".lowend.sprite")
        .trim_end_matches(".sprite");
    stripped.to_owned()
}

fn build_hd_to_invfile_map(files: &dyn Files) -> HashMap<String, String> {
    let mut code_to_inv: HashMap<String, (&'static str, String)> = HashMap::new();
    for (table_path, folder) in [
        ("data/global/excel/misc.txt", "misc"),
        ("data/global/excel/armor.txt", "armor"),
        ("data/global/excel/weapons.txt", "weapon"),
    ] {
        let Ok(bytes) = files.read(table_path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut lines = text.lines();
        let Some(head) = lines.next() else {
            continue;
        };
        let cols: Vec<&str> = head.trim_start_matches('\u{feff}').split('\t').collect();
        let Some(code_col) = cols.iter().position(|c| c.trim().eq_ignore_ascii_case("code")) else {
            continue;
        };
        let Some(inv_col) = cols.iter().position(|c| c.trim().eq_ignore_ascii_case("invfile")) else {
            continue;
        };
        for line in lines {
            let fields: Vec<&str> = line.split('\t').collect();
            let code = fields.get(code_col).map_or("", |s| s.trim());
            let inv = fields.get(inv_col).map_or("", |s| s.trim());
            if !code.is_empty() && !inv.is_empty() {
                code_to_inv
                    .entry(code.to_ascii_lowercase())
                    .or_insert((folder, inv.to_ascii_lowercase()));
            }
        }
    }

    let mut out = HashMap::new();
    let Ok(items_bytes) = files.read("data/hd/items/items.json") else {
        return out;
    };
    let text = String::from_utf8_lossy(&items_bytes);
    let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}'))
    else {
        return out;
    };
    for entry in entries {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        for (code, val) in obj {
            let Some(asset) = val.get("asset").and_then(Value::as_str) else {
                continue;
            };
            let Some((folder, invfile)) = code_to_inv.get(&code.to_ascii_lowercase()) else {
                continue;
            };
            let norm_asset = normalize_hd_item_key(asset);
            if !norm_asset.is_empty() {
                out.entry(format!("{folder}/{norm_asset}"))
                    .or_insert_with(|| invfile.clone());
                out.entry(norm_asset).or_insert_with(|| invfile.clone());
            }
        }
    }
    out
}

/// Draws the entire authentic classic Diablo II bottom HUD into `list` via `Tex::SheetNearest`
/// and returns full hit-test and occlusion verdicts in [`LegacyHudFrame`].
pub fn draw_legacy_hud(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    input: &LegacyHudInput<'_>,
) -> LegacyHudFrame {
    let layout = LegacyHudLayout::compute(space, input);
    let hovered = layout.hit_test_screen(space, input.cursor_screen);
    let pressed = input.mouse_pressed.then_some(hovered).flatten();
    let clicked = input.mouse_released.then_some(hovered).flatten();
    let right_clicked = input.right_pressed.then_some(hovered).flatten();
    let covers_cursor = hovered.is_some();

    let white = [1.0, 1.0, 1.0, 1.0];

    // 1. Bottom panel frame (`800ctrlpnl7.dc6` or `ctrlpnl7.dc6`)
    let bg_path = if layout.is_640 {
        paths::HUD_640
    } else {
        paths::HUD_800
    };
    if let Some(bg) = assets.sprite(files, bg_path) {
        for &(frame_idx, [x, bottom_y]) in &layout.bg_tiles {
            if let Some(frame) = bg.frame(frame_idx) {
                let y = bottom_y - frame.height as f32;
                draw_sprite_frame(list, space, &bg, frame_idx, [x, y], white);
            }
        }
    }

    // 2. Life & Mana globes (`hlthmana.dc6` + `overlap.dc6`)
    if let Some(hlthmana) = assets.sprite(files, paths::HLTH_MANA) {
        let life_frame = if input.poisoned { 2 } else { 0 };
        let life_frac = input.life_frac();
        if let Some(preview) = input
            .life_preview_frac
            .filter(|&p| p.is_finite() && p > life_frac + 1e-4)
        {
            draw_sprite_frame_clipped_bottom_up(
                list,
                space,
                &hlthmana,
                life_frame,
                [layout.life_globe.x, layout.life_globe.y],
                preview.clamp(0.0, 1.0),
                [1.0, 1.0, 1.0, 0.35],
            );
        }
        draw_sprite_frame_clipped_bottom_up(
            list,
            space,
            &hlthmana,
            life_frame,
            [layout.life_globe.x, layout.life_globe.y],
            life_frac,
            white,
        );

        let mana_frac = input.mana_frac();
        let mana_tint = if input.mana_drained {
            [0.65, 0.55, 1.0, 1.0]
        } else {
            white
        };
        if let Some(preview) = input
            .mana_preview_frac
            .filter(|&p| p.is_finite() && p > mana_frac + 1e-4)
        {
            draw_sprite_frame_clipped_bottom_up(
                list,
                space,
                &hlthmana,
                1,
                [layout.mana_globe.x, layout.mana_globe.y],
                preview.clamp(0.0, 1.0),
                [mana_tint[0], mana_tint[1], mana_tint[2], 0.5],
            );
        }
        draw_sprite_frame_clipped_bottom_up(
            list,
            space,
            &hlthmana,
            1,
            [layout.mana_globe.x, layout.mana_globe.y],
            mana_frac,
            mana_tint,
        );
    }

    if let Some(overlap) = assets.sprite(files, paths::OVERLAP) {
        draw_sprite_frame(list, space, &overlap, 0, layout.life_overlay_pos, white);
        draw_sprite_frame(list, space, &overlap, 1, layout.mana_overlay_pos, white);
    }

    // 3. Active Left & Right skill buttons (`48x48`)
    let font_small = assets
        .font(files, ClassicFontId::FontExocet10)
        .or_else(|| assets.font(files, ClassicFontId::Font16));
    let font16 = assets
        .font(files, ClassicFontId::Font16)
        .or_else(|| font_small.clone());

    draw_skill_button(
        list,
        space,
        assets,
        files,
        layout.left_skill,
        &input.left_skill,
        input.left_skill.pressed || (input.mouse_down && hovered == Some(LegacyHudHit::LeftSkill)),
        font_small.as_deref(),
    );
    draw_skill_button(
        list,
        space,
        assets,
        files,
        layout.right_skill,
        &input.right_skill,
        input.right_skill.pressed || (input.mouse_down && hovered == Some(LegacyHudHit::RightSkill)),
        font_small.as_deref(),
    );

    // 4. Experience bar (10 segmented notches)
    draw_exp_bar(list, space, layout.exp_bar, input.exp_frac);

    // 5. Run/Walk toggle button (`runbutton.dc6` frames 0..3)
    if let Some(run_spr) = assets.sprite(files, paths::RUN_BUTTON) {
        let is_pressed =
            input.run_pressed || (input.mouse_down && hovered == Some(LegacyHudHit::RunToggle));
        let frame_idx = match (input.running, is_pressed) {
            (false, false) => 0,
            (false, true) => 1,
            (true, false) => 2,
            (true, true) => 3,
        };
        draw_sprite_frame(
            list,
            space,
            &run_spr,
            frame_idx,
            [layout.run_button.x, layout.run_button.y],
            white,
        );
    }

    // 6. Stamina bar (solid golden/brown, blue during stamina potion, flashing red when depleted)
    draw_stamina_bar(list, space, layout.stamina_bar, input);

    // 7. Mini-menu toggle button (`menubutton.dc6` frames 0..3)
    if let Some(menu_btn) = assets.sprite(files, paths::MENU_BUTTON) {
        let is_pressed = input.mouse_down && hovered == Some(LegacyHudHit::MiniMenuToggle);
        let frame_idx = match (input.mini_panel_open, is_pressed) {
            (false, false) => 0,
            (false, true) => 1,
            (true, false) => 2,
            (true, true) => 3,
        };
        draw_sprite_frame(
            list,
            space,
            &menu_btn,
            frame_idx,
            [layout.mini_menu_toggle.x, layout.mini_menu_toggle.y],
            white,
        );
    }

    // 8. Classic Belt (bottom row + popped rows 1..belt_visible_rows)
    draw_belt(
        list,
        space,
        assets,
        files,
        &layout,
        input,
        font_small.as_deref(),
    );

    // 9. Expandable Mini-Panel (`minipanel.dc6` / `minipanel_s.dc6` + `minipanelbtn.dc6`)
    if let Some(tray) = layout.mini_panel_tray {
        let bg_path = if input.multiplayer {
            paths::MINI_PANEL
        } else {
            paths::MINI_PANEL_SP
        };
        if let Some(bg) = assets.sprite(files, bg_path) {
            draw_sprite_frame(list, space, &bg, 0, [tray.x, tray.y], white);
        }
        if let Some(btns) = assets.sprite(files, paths::MINI_PANEL_BTN) {
            for &(kind, rect) in &layout.mini_panel_buttons {
                let is_pressed = input.mini_panel_pressed == Some(kind)
                    || (input.mouse_down && hovered == Some(LegacyHudHit::MiniMenuButton(kind)));
                let frame_idx = kind.frame_base() + usize::from(is_pressed);
                draw_sprite_frame(list, space, &btns, frame_idx, [rect.x, rect.y], white);
            }
        }
    }

    // 10. Level-Up `+` badges (`levelsocket.dc6` + `level.dc6`)
    if let Some(r) = layout.stat_up {
        let down = input.mouse_down && hovered == Some(LegacyHudHit::StatUp);
        draw_level_up_badge(
            list,
            space,
            assets,
            files,
            r,
            down,
            "New Stats",
            font_small.as_deref(),
        );
    }
    if let Some(r) = layout.skill_up {
        let down = input.mouse_down && hovered == Some(LegacyHudHit::SkillUp);
        draw_level_up_badge(
            list,
            space,
            assets,
            files,
            r,
            down,
            "New Skills",
            font_small.as_deref(),
        );
    }
    if let Some(r) = layout.quest_alert {
        let down = input.mouse_down && hovered == Some(LegacyHudHit::QuestAlert);
        draw_level_up_badge(
            list,
            space,
            assets,
            files,
            r,
            down,
            "Quests",
            font_small.as_deref(),
        );
    }

    // 11. Top-right durability warning (`duroicon.dc6`)
    if let Some(duro_rect) = layout.durability_rect {
        if let Some(duro_spr) = assets.sprite(files, paths::DURO_ICON) {
            for &(part, band) in input.durability_parts {
                let frame_idx = durability_frame(part, band) as usize;
                draw_sprite_frame(
                    list,
                    space,
                    &duro_spr,
                    frame_idx,
                    [duro_rect.x, duro_rect.y],
                    white,
                );
            }
        }
    }

    // 12. Classic Skill Speedbar / Skill Select flyout (`skillselect.json`)
    for tile in &layout.skill_select_tiles {
        let choice = &input.skill_select_choices[tile.choice_index];
        let is_hovered = hovered
            == Some(LegacyHudHit::SkillSelectTile {
                side: tile.side,
                skill_id: tile.skill_id,
                source: tile.source,
            });
        let is_selected = input.skill_select_selected == Some((choice.id, choice.source));
        let slot_in = LegacySkillSlotInput {
            skill_id: Some(choice.id),
            source: choice.source,
            icon: Some(choice.icon),
            hotkey: choice.hotkey,
            quantity: choice.quantity,
            unusable: choice.unusable,
            pressed: input.mouse_down && is_hovered,
        };
        draw_skill_button(
            list,
            space,
            assets,
            files,
            tile.rect,
            &slot_in,
            slot_in.pressed,
            font_small.as_deref(),
        );
        if is_hovered || is_selected {
            let border_color = if is_hovered {
                [0.95, 0.84, 0.45, 0.95]
            } else {
                [0.78, 0.68, 0.42, 0.85]
            };
            draw_rect_outline(list, space, tile.rect, 1.0, border_color);
        }
    }

    // 13. Classic bitmap hover readouts & tooltips
    if let Some(font) = font16.as_deref() {
        // Life orb value readout
        if (input.always_show_life || hovered == Some(LegacyHudHit::LifeGlobe))
            && let (Some(cur), Some(max)) = (input.life_cur, input.life_max)
        {
            let text = format!("Life: {cur} / {max}");
            let [_, lh] = font.measure_line(&text);
            draw_legacy_text(
                list,
                space,
                font,
                &text,
                [layout.life_value_pos[0], layout.life_value_pos[1] - lh],
                ClassicTextColor::White,
                LegacyTextAlign::Center,
                0.0,
            );
        }

        // Mana orb value readout
        if (input.always_show_mana || hovered == Some(LegacyHudHit::ManaGlobe))
            && let (Some(cur), Some(max)) = (input.mana_cur, input.mana_max)
        {
            let text = format!("Mana: {cur} / {max}");
            let [_, lh] = font.measure_line(&text);
            draw_legacy_text(
                list,
                space,
                font,
                &text,
                [layout.mana_value_pos[0], layout.mana_value_pos[1] - lh],
                ClassicTextColor::White,
                LegacyTextAlign::Center,
                0.0,
            );
        }

        // Hover tooltips for Exp bar, Stamina bar, Run toggle, Mini-panel toggle & buttons
        match hovered {
            Some(LegacyHudHit::ExpBar) => {
                if let Some([cur, next]) = input.exp_points {
                    let text = format!("Experience: {} / {}", format_grouped(cur), format_grouped(next));
                    draw_classic_tooltip(
                        list,
                        space,
                        font,
                        &text,
                        [layout.exp_bar.center()[0], layout.exp_bar.y - 6.0],
                        layout.src_size,
                    );
                }
            }
            Some(LegacyHudHit::StaminaBar) => {
                if let (Some(cur), Some(max)) = (input.stamina_cur, input.stamina_max) {
                    let text = format!("Stamina: {cur} / {max}");
                    draw_classic_tooltip(
                        list,
                        space,
                        font,
                        &text,
                        [layout.stamina_bar.center()[0], layout.stamina_bar.y - 6.0],
                        layout.src_size,
                    );
                }
            }
            Some(LegacyHudHit::RunToggle) => {
                let text = if input.running { "Run" } else { "Walk" };
                draw_classic_tooltip(
                    list,
                    space,
                    font,
                    text,
                    [layout.run_button.center()[0], layout.run_button.y - 6.0],
                    layout.src_size,
                );
            }
            Some(LegacyHudHit::MiniMenuToggle) => {
                let text = if input.mini_panel_open {
                    "Close Mini Panel"
                } else {
                    "Mini Panel"
                };
                draw_classic_tooltip(
                    list,
                    space,
                    font,
                    text,
                    [
                        layout.mini_menu_toggle.center()[0],
                        layout.mini_menu_toggle.y - 6.0,
                    ],
                    layout.src_size,
                );
            }
            Some(LegacyHudHit::MiniMenuButton(btn)) => {
                if let Some((_, rect)) = layout
                    .mini_panel_buttons
                    .iter()
                    .find(|&&(b, _)| b == btn)
                {
                    draw_classic_tooltip(
                        list,
                        space,
                        font,
                        btn.default_label(),
                        [rect.center()[0], rect.y - 5.0],
                        layout.src_size,
                    );
                }
            }
            _ => {}
        }
    }

    LegacyHudFrame {
        layout,
        hovered,
        clicked,
        pressed,
        right_clicked,
        covers_cursor,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_skill_button(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    rect: LegacyUiRect,
    slot: &LegacySkillSlotInput<'_>,
    pressed: bool,
    font: Option<&crate::legacy_assets::LegacyFontSheet>,
) {
    let Some(icon) = slot.icon else {
        return;
    };
    let dc6_path = if icon.path.to_ascii_lowercase().ends_with(".dc6") {
        icon.path
    } else {
        legacy_skill_icon_path(icon.path)
    };
    if let Some(spr) = assets.sprite(files, dc6_path) {
        let frame_idx = if pressed && icon.frame + 1 < spr.frame_count() {
            icon.frame + 1
        } else {
            icon.frame.min(spr.frame_count().saturating_sub(1))
        };
        let tint = if slot.unusable {
            UNUSABLE_TINT
        } else {
            [1.0, 1.0, 1.0, 1.0]
        };
        draw_sprite_frame_in_rect(list, space, &spr, frame_idx, rect, tint);
    }

    if let Some(font) = font {
        if let Some(hk) = slot.hotkey.filter(|k| !k.trim().is_empty()) {
            draw_legacy_text(
                list,
                space,
                font,
                hk,
                [rect.right() - 2.0, rect.y + 1.0],
                ClassicTextColor::White,
                LegacyTextAlign::Right,
                0.0,
            );
        }
        if let Some(qty) = slot.quantity {
            let text = qty.to_string();
            let [_, lh] = font.measure_line(&text);
            draw_legacy_text(
                list,
                space,
                font,
                &text,
                [rect.x + 3.0, rect.bottom() - lh - 1.0],
                ClassicTextColor::White,
                LegacyTextAlign::Left,
                0.0,
            );
        }
    }
}

fn draw_exp_bar(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    bar: LegacyUiRect,
    exp_frac: Option<f32>,
) {
    // Subtle dark groove behind the 10-segment bar
    draw_solid_rect(list, space, bar, [0.05, 0.04, 0.03, 0.85]);

    if let Some(frac) = exp_frac.filter(|f| f.is_finite() && *f > 0.0) {
        let clamped = frac.clamp(0.0, 1.0);
        let fill_w = (bar.w * clamped).round().clamp(0.0, bar.w);
        if fill_w > 0.0 {
            draw_solid_rect(
                list,
                space,
                LegacyUiRect::new(bar.x, bar.y, fill_w, bar.h),
                [0.92, 0.90, 0.78, 1.0],
            );
        }
    }

    // 9 dark 1px vertical notches dividing the experience bar into 10 classic segments
    let seg_step = bar.w / (EXP_SEGMENTS as f32);
    for i in 1..EXP_SEGMENTS {
        let nx = (bar.x + (i as f32) * seg_step).round();
        draw_solid_rect(
            list,
            space,
            LegacyUiRect::new(nx, bar.y, 1.0, bar.h),
            [0.08, 0.06, 0.04, 0.95],
        );
    }
}

fn draw_stamina_bar(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    bar: LegacyUiRect,
    input: &LegacyHudInput<'_>,
) {
    let frac = input.stamina_frac();
    if input.stamina_depleted() {
        // Flashing crimson warning when stamina is depleted
        let pulse = ((input.time_sec * 4.0).sin() * 0.5 + 0.5) as f32;
        let alpha = 0.25 + 0.50 * pulse;
        draw_solid_rect(list, space, bar, [0.85, 0.12, 0.10, alpha]);
        return;
    }
    if frac <= 0.0 {
        return;
    }
    let fill_w = (bar.w * frac).round().clamp(0.0, bar.w);
    if fill_w <= 0.0 {
        return;
    }
    let color = if input.stamina_potion {
        [0.42, 0.52, 0.90, 0.75]
    } else if frac < 0.20 {
        [0.86, 0.22, 0.16, 0.75]
    } else {
        [0.84, 0.65, 0.24, 0.75]
    };
    draw_solid_rect(
        list,
        space,
        LegacyUiRect::new(bar.x, bar.y, fill_w, bar.h),
        color,
    );
}

fn draw_belt(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    layout: &LegacyHudLayout,
    input: &LegacyHudInput<'_>,
    font: Option<&crate::legacy_assets::LegacyFontSheet>,
) {
    let white = [1.0, 1.0, 1.0, 1.0];
    let visible_rows = layout.belt_visible_rows.clamp(1, BELT_MAX_ROWS);

    // Popped belt row backgrounds (`ctrlpnl_popbelt.dc6` 125x32) for rows 1..visible_rows
    if visible_rows > 1 {
        if let Some(pop_spr) = assets.sprite(files, paths::POP_BELT) {
            for row_idx in 0..usize::from(visible_rows - 1) {
                let r = layout.belt_popped_rows[row_idx];
                draw_sprite_frame(list, space, &pop_spr, 0, [r.x, r.y], white);
            }
        }
    }

    // Draw items in all visible belt cells
    let visible_slots = visible_rows * BELT_COLUMNS;
    for item in input.belt_items {
        if item.slot >= visible_slots {
            continue;
        }
        let cell = layout.belt_cells[usize::from(item.slot)];
        if let Some(invfile) = item.icon_invfile {
            if let Some(spr) = assets.item_sprite(files, invfile) {
                if let Some([fw, fh]) = spr.size_of(0) {
                    let ix = cell.x + ((cell.w - fw) * 0.5).floor();
                    let iy = cell.y + ((cell.h - fh) * 0.5).floor();
                    draw_sprite_frame(list, space, &spr, 0, [ix, iy], white);
                }
            }
        }
    }

    // Classic gold hotkey labels and closed column stack counts on row 0
    if let Some(font) = font {
        let gold_rgba = [199.0 / 255.0, 179.0 / 255.0, 119.0 / 255.0, 1.0];
        let [_, lh] = font.measure_line("1");
        for col in 0..usize::from(BELT_COLUMNS) {
            let cell = layout.belt_cells[col];
            if let Some(label) = input.belt_hotkeys[col].filter(|k| !k.trim().is_empty()) {
                draw_legacy_text_rgba(
                    list,
                    space,
                    font,
                    label,
                    [cell.x + 2.0, cell.bottom() - lh - 1.0],
                    gold_rgba,
                    LegacyTextAlign::Left,
                    0.0,
                );
            }
            if !input.belt_open
                && let Some(count) = input.belt_column_counts[col]
                && count > 1
            {
                let count_text = count.to_string();
                draw_legacy_text(
                    list,
                    space,
                    font,
                    &count_text,
                    [cell.right() - 2.0, cell.bottom() - lh - 1.0],
                    ClassicTextColor::White,
                    LegacyTextAlign::Right,
                    0.0,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_level_up_badge(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    rect: LegacyUiRect,
    pressed: bool,
    label: &str,
    font: Option<&crate::legacy_assets::LegacyFontSheet>,
) {
    let white = [1.0, 1.0, 1.0, 1.0];
    if let Some(socket) = assets.sprite(files, paths::LEVEL_SOCKET) {
        draw_sprite_frame(list, space, &socket, 0, [rect.x - 3.0, rect.y - 2.0], white);
    }
    if let Some(btn) = assets.sprite(files, paths::LEVEL_UP) {
        let frame_idx = usize::from(pressed);
        draw_sprite_frame(list, space, &btn, frame_idx, [rect.x, rect.y], white);
    }
    if let Some(font) = font {
        draw_legacy_text(
            list,
            space,
            font,
            label,
            [rect.x + 15.0, rect.y - 19.0],
            ClassicTextColor::Gold,
            LegacyTextAlign::Center,
            0.0,
        );
    }
}

fn draw_rect_outline(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    r: LegacyUiRect,
    thickness: f32,
    rgba: [f32; 4],
) {
    draw_solid_rect(list, space, LegacyUiRect::new(r.x, r.y, r.w, thickness), rgba);
    draw_solid_rect(
        list,
        space,
        LegacyUiRect::new(r.x, r.bottom() - thickness, r.w, thickness),
        rgba,
    );
    draw_solid_rect(list, space, LegacyUiRect::new(r.x, r.y, thickness, r.h), rgba);
    draw_solid_rect(
        list,
        space,
        LegacyUiRect::new(r.right() - thickness, r.y, thickness, r.h),
        rgba,
    );
}

fn draw_classic_tooltip(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    font: &crate::legacy_assets::LegacyFontSheet,
    text: &str,
    anchor_bottom_center: [f32; 2],
    canvas: [f32; 2],
) {
    let [tw, th] = font.measure_line(text);
    let pad_x = 5.0;
    let pad_y = 3.0;
    let bw = tw + pad_x * 2.0;
    let bh = th + pad_y * 2.0;
    let bx = (anchor_bottom_center[0] - bw * 0.5).clamp(2.0, (canvas[0] - bw - 2.0).max(2.0));
    let by = (anchor_bottom_center[1] - bh).clamp(2.0, (canvas[1] - bh - 2.0).max(2.0));
    draw_solid_rect(list, space, LegacyUiRect::new(bx, by, bw, bh), [0.0, 0.0, 0.0, 0.72]);
    draw_legacy_text(
        list,
        space,
        font,
        text,
        [bx + bw * 0.5, by + pad_y],
        ClassicTextColor::White,
        LegacyTextAlign::Center,
        0.0,
    );
}

fn format_grouped(value: u32) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::legacy_assets::{LegacyAspectMode, LegacySprite};
    use d2r_legacy::dc6::{Dc6, Dc6Frame};
    use d2r_legacy::palette::Palette;

    struct EmptyFiles;
    impl Files for EmptyFiles {
        fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
            Err(format!("missing {rel}"))
        }
    }

    fn synthetic_sprite(path: &str, sizes: &[(u32, u32)], color: u8) -> LegacySprite {
        let frames: Vec<Dc6Frame> = sizes
            .iter()
            .map(|&(w, h)| Dc6Frame {
                flip: false,
                width: w,
                height: h,
                offset_x: 0,
                offset_y: h as i32,
                pixels: vec![color; (w * h) as usize],
            })
            .collect();
        let dc6 = Dc6 {
            version: 6,
            flags: 1,
            encoding: 0,
            termination: [0xEE; 4],
            directions: 1,
            frames_per_direction: frames.len() as u32,
            frames,
        };
        let mut pal = Palette::grayscale();
        pal.colors[color as usize] = [200, 50, 50];
        LegacySprite::from_dc6(path, &dc6, &pal)
    }

    #[test]
    fn classic_800x600_layout_geometry_matches_hudpanel_and_clears_world_viewport() {
        let space = LegacyUiSpace::from_sizes((800, 600), (1920, 1080), LegacyAspectMode::Pillarbox4x3);
        let input = LegacyHudInput {
            belt_rows: 4,
            ..Default::default()
        };
        let layout = LegacyHudLayout::compute(&space, &input);

        assert!(!layout.is_640);
        assert_eq!(layout.panel, LegacyUiRect::new(0.0, 496.0, 800.0, 104.0));
        assert_eq!(layout.bottom_bar_cover, LegacyUiRect::new(0.0, 551.0, 800.0, 49.0));
        assert_eq!(layout.life_globe, LegacyUiRect::new(29.0, 507.0, 80.0, 80.0));
        assert_eq!(layout.mana_globe, LegacyUiRect::new(689.0, 507.0, 80.0, 80.0));
        assert_eq!(layout.left_skill, LegacyUiRect::new(117.0, 552.0, 48.0, 48.0));
        assert_eq!(layout.right_skill, LegacyUiRect::new(635.0, 552.0, 48.0, 48.0));
        assert_eq!(layout.exp_bar, LegacyUiRect::new(256.0, 561.0, 119.0, 2.0));
        assert_eq!(layout.run_button, LegacyUiRect::new(255.0, 570.0, 16.0, 20.0));
        assert_eq!(layout.stamina_bar, LegacyUiRect::new(273.0, 573.0, 102.0, 18.0));
        assert_eq!(layout.mini_menu_toggle, LegacyUiRect::new(392.0, 560.0, 15.0, 24.0));

        // Zero overlap with the open world viewport above the bottom bar and outside the globes!
        for x in [50.0, 200.0, 400.0, 600.0, 750.0] {
            for y in [10.0, 150.0, 300.0, 490.0] {
                assert_eq!(
                    layout.hit_test_legacy([x, y]),
                    None,
                    "world point ({x}, {y}) must never hit closed HUD"
                );
                assert!(!layout.covers_legacy([x, y]));
            }
        }
        // Points between the two globes at y = 520 (above the 49px center bar) must stay open world!
        for x in [120.0, 250.0, 400.0, 550.0, 660.0] {
            assert_eq!(layout.hit_test_legacy([x, 520.0]), None);
            assert!(!layout.covers_legacy([x, 520.0]));
        }

        // Pillarbox bars on 1920x1080 never hit-test positive.
        assert_eq!(layout.hit_test_screen(&space, [100.0, 1000.0]), None);
        assert_eq!(layout.hit_test_screen(&space, [1800.0, 1000.0]), None);
    }

    #[test]
    fn classic_640x480_layout_geometry_uses_ctrlpnl7_and_floating_level_up_positions() {
        let space = LegacyUiSpace::from_sizes((640, 480), (1280, 960), LegacyAspectMode::Pillarbox4x3);
        let input = LegacyHudInput {
            stat_points: 5,
            skill_points: 1,
            new_quest: true,
            ..Default::default()
        };
        let layout = LegacyHudLayout::compute(&space, &input);

        assert!(layout.is_640);
        assert_eq!(layout.bg_tiles.len(), 5);
        assert_eq!(layout.life_globe, LegacyUiRect::new(29.0, 387.0, 80.0, 80.0));
        assert_eq!(layout.mana_globe, LegacyUiRect::new(529.0, 387.0, 80.0, 80.0));
        assert_eq!(layout.left_skill, LegacyUiRect::new(117.0, 432.0, 48.0, 48.0));
        assert_eq!(layout.right_skill, LegacyUiRect::new(475.0, 432.0, 48.0, 48.0));
        assert_eq!(layout.stat_up, Some(LegacyUiRect::new(43.0, 336.0, 30.0, 30.0)));
        assert_eq!(layout.skill_up, Some(LegacyUiRect::new(570.0, 336.0, 30.0, 30.0)));
        assert_eq!(layout.quest_alert, Some(LegacyUiRect::new(43.0, 281.0, 30.0, 30.0)));
    }

    #[test]
    fn belt_4_slot_closed_and_16_slot_popped_hitboxes_are_exact() {
        let space = LegacyUiSpace::from_sizes((800, 600), (800, 600), LegacyAspectMode::Pillarbox4x3);

        // Closed 4-slot belt: slots 0..4 hit, slots 4..16 do not hit.
        let closed_in = LegacyHudInput {
            belt_rows: 4,
            belt_open: false,
            ..Default::default()
        };
        let closed = LegacyHudLayout::compute(&space, &closed_in);
        assert_eq!(closed.belt_visible_rows, 1);
        for slot in 0..4u8 {
            assert_eq!(
                closed.hit_test_legacy(closed.belt_cells[usize::from(slot)].center()),
                Some(LegacyHudHit::BeltSlot { slot, popped: false })
            );
        }
        for slot in 4..16u8 {
            assert_eq!(
                closed.hit_test_legacy(closed.belt_cells[usize::from(slot)].center()),
                None,
                "closed belt must not intercept popped slot {slot}"
            );
        }

        // Open 16-slot belt: all 16 slots hit accurately with correct popped flag.
        let open_in = LegacyHudInput {
            belt_rows: 4,
            belt_open: true,
            ..Default::default()
        };
        let open = LegacyHudLayout::compute(&space, &open_in);
        assert_eq!(open.belt_visible_rows, 4);
        for slot in 0..16u8 {
            let expected_popped = slot >= 4;
            assert_eq!(
                open.hit_test_legacy(open.belt_cells[usize::from(slot)].center()),
                Some(LegacyHudHit::BeltSlot {
                    slot,
                    popped: expected_popped
                })
            );
        }
    }

    #[test]
    fn skill_speedbar_places_category_rows_and_hit_tests_left_and_right() {
        let space = LegacyUiSpace::from_sizes((800, 600), (800, 600), LegacyAspectMode::Pillarbox4x3);
        let choices = [
            LegacySkillChoice {
                id: 0,
                source: None,
                icon: LegacySkillIconRef { path: paths::SKILL_ICON_SHARED, frame: 0 },
                category: "common",
                hotkey: None,
                quantity: None,
                unusable: false,
            },
            LegacySkillChoice {
                id: 97,
                source: None,
                icon: LegacySkillIconRef { path: paths::SKILL_ICON_PA, frame: 2 },
                category: "class1",
                hotkey: Some("F1"),
                quantity: None,
                unusable: false,
            },
            LegacySkillChoice {
                id: 106,
                source: None,
                icon: LegacySkillIconRef { path: paths::SKILL_ICON_PA, frame: 10 },
                category: "class1",
                hotkey: Some("F2"),
                quantity: None,
                unusable: false,
            },
            LegacySkillChoice {
                id: 220,
                source: Some(99),
                icon: LegacySkillIconRef { path: paths::SKILL_ICON_SHARED, frame: 4 },
                category: "charged",
                hotkey: Some("F8"),
                quantity: Some(12),
                unusable: false,
            },
        ];

        for side in [Side::Left, Side::Right] {
            let input = LegacyHudInput {
                skill_select_open: Some(side),
                skill_select_choices: &choices,
                ..Default::default()
            };
            let layout = LegacyHudLayout::compute(&space, &input);
            assert_eq!(layout.skill_select_tiles.len(), 4);
            for tile in &layout.skill_select_tiles {
                assert!(tile.rect.bottom() <= 514.0 + 1e-3, "tiles stay above HUD bar");
                assert!(tile.rect.x >= 0.0 && tile.rect.right() <= 800.0);
                assert_eq!(
                    layout.hit_test_legacy(tile.rect.center()),
                    Some(LegacyHudHit::SkillSelectTile {
                        side,
                        skill_id: tile.skill_id,
                        source: tile.source,
                    })
                );
            }
        }
    }

    #[test]
    fn mini_panel_toggle_and_buttons_hit_test_and_shift_with_side_panels() {
        let space = LegacyUiSpace::from_sizes((800, 600), (800, 600), LegacyAspectMode::Pillarbox4x3);

        let closed = LegacyHudLayout::compute(&space, &LegacyHudInput::default());
        assert!(closed.mini_panel_tray.is_none());
        assert_eq!(
            closed.hit_test_legacy(closed.mini_menu_toggle.center()),
            Some(LegacyHudHit::MiniMenuToggle)
        );

        let mp_open = LegacyHudLayout::compute(
            &space,
            &LegacyHudInput {
                mini_panel_open: true,
                multiplayer: true,
                ..Default::default()
            },
        );
        assert_eq!(mp_open.mini_panel_buttons.len(), 8);
        for &(btn, rect) in &mp_open.mini_panel_buttons {
            assert_eq!(
                mp_open.hit_test_legacy(rect.center()),
                Some(LegacyHudHit::MiniMenuButton(btn))
            );
        }

        let sp_open = LegacyHudLayout::compute(
            &space,
            &LegacyHudInput {
                mini_panel_open: true,
                multiplayer: false,
                left_panel_open: true,
                ..Default::default()
            },
        );
        assert_eq!(sp_open.mini_panel_buttons.len(), 7);
        assert!(
            sp_open.mini_panel_tray.unwrap().x > mp_open.mini_panel_tray.unwrap().x + 100.0,
            "opening left panel shifts mini-panel rightward by sidewaysOffset"
        );
    }

    #[test]
    fn draw_legacy_hud_clips_globes_bottom_up_and_emits_nearest_quads() {
        let space = LegacyUiSpace::from_sizes((800, 600), (1920, 1080), LegacyAspectMode::Pillarbox4x3);
        let assets = LegacyUiAssets::new();
        assets.insert_sprite(
            paths::HUD_800,
            synthetic_sprite(
                paths::HUD_800,
                &[(117, 104), (128, 55), (128, 55), (128, 55), (86, 55), (117, 104), (128, 55)],
                10,
            ),
        );
        assets.insert_sprite(paths::HLTH_MANA, synthetic_sprite(paths::HLTH_MANA, &[(80, 80); 4], 20));
        assets.insert_sprite(paths::OVERLAP, synthetic_sprite(paths::OVERLAP, &[(82, 88); 2], 30));
        assets.insert_sprite(paths::RUN_BUTTON, synthetic_sprite(paths::RUN_BUTTON, &[(16, 20); 4], 40));
        assets.insert_sprite(paths::MENU_BUTTON, synthetic_sprite(paths::MENU_BUTTON, &[(15, 24); 4], 50));
        assets.insert_sprite(paths::POP_BELT, synthetic_sprite(paths::POP_BELT, &[(125, 32)], 60));
        assets.insert_sprite(paths::LEVEL_UP, synthetic_sprite(paths::LEVEL_UP, &[(30, 30); 3], 70));
        assets.insert_sprite(paths::LEVEL_SOCKET, synthetic_sprite(paths::LEVEL_SOCKET, &[(35, 36)], 80));

        let input = LegacyHudInput {
            life_cur: Some(50),
            life_max: Some(100),
            mana_cur: Some(25),
            mana_max: Some(100),
            stamina_cur: Some(0),
            stamina_max: Some(100),
            exp_frac: Some(0.55),
            stat_points: 5,
            skill_points: 1,
            belt_rows: 4,
            belt_open: true,
            time_sec: 1.0,
            ..Default::default()
        };

        let mut list = DrawList::new();
        let frame = draw_legacy_hud(&mut list, &space, &assets, &EmptyFiles, &input);
        assert!(!list.quads.is_empty());

        // Every textured quad in the classic HUD must use nearest-neighbor filtering!
        for q in &list.quads {
            if q.tex.sheet().is_some() {
                assert!(q.tex.is_nearest(), "classic HUD must never use bilinear sheet sampling");
            }
        }

        // Verify half-filled life globe quad height (40px * 1.8 = 72px) and 25% mana globe (20px * 1.8 = 36px).
        let hlth_quads: Vec<_> = list
            .quads
            .iter()
            .filter(|q| q.tex.sheet().is_some_and(|s| s.name == paths::HLTH_MANA))
            .collect();
        assert_eq!(hlth_quads.len(), 2);
        assert!((hlth_quads[0].src[3] - 40.0).abs() < 1e-3, "50% life clips to 40px");
        assert!((hlth_quads[1].src[3] - 20.0).abs() < 1e-3, "25% mana clips to 20px");
        assert!(frame.layout.stat_up.is_some());
        assert!(frame.layout.skill_up.is_some());
    }

    fn synthetic_belt_font() -> crate::legacy_assets::LegacyFontSheet {
        use std::sync::Arc;
        use d2r_legacy::ui_font::{ClassicBitmapFont, FontTable, FONT_TBL_HEADER_SIZE, FONT_TBL_MAGIC, FONT_TBL_RECORD_SIZE};

        let mut tbl = Vec::with_capacity(FONT_TBL_HEADER_SIZE + 256 * FONT_TBL_RECORD_SIZE);
        tbl.extend_from_slice(FONT_TBL_MAGIC);
        tbl.extend_from_slice(&1u16.to_le_bytes());
        tbl.extend_from_slice(&0u16.to_le_bytes());
        tbl.push(10);
        tbl.push(8);
        tbl.extend_from_slice(&0u16.to_le_bytes());
        for code in 0..256u16 {
            let (w, h, g): (u8, u8, u16) = match code as u8 {
                b' ' => (4, 10, 0),
                b'1' => (5, 8, 1),
                b'Q' => (7, 8, 2),
                _ => (0, 0, 0),
            };
            tbl.extend_from_slice(&code.to_le_bytes());
            tbl.extend_from_slice(&[0, w, h, 1, 0, 0]);
            tbl.extend_from_slice(&g.to_le_bytes());
            tbl.extend_from_slice(&0u32.to_le_bytes());
        }
        let table = FontTable::parse(&tbl).unwrap();
        let dc6 = Dc6 {
            version: 6,
            flags: 1,
            encoding: 0,
            termination: [0xEE; 4],
            directions: 1,
            frames_per_direction: 3,
            frames: vec![
                Dc6Frame { flip: false, width: 1, height: 1, offset_x: 0, offset_y: 0, pixels: vec![0] },
                Dc6Frame { flip: false, width: 4, height: 8, offset_x: 0, offset_y: 8, pixels: vec![31; 32] },
                Dc6Frame { flip: false, width: 6, height: 8, offset_x: 0, offset_y: 8, pixels: vec![31; 48] },
            ],
        };
        let font = Arc::new(ClassicBitmapFont::from_parts(table, dc6));
        let mut pal = Palette::grayscale();
        pal.colors[31] = [255, 255, 255];
        crate::legacy_assets::LegacyFontSheet::from_font(ClassicFontId::Font16, font, &pal)
    }

    #[test]
    fn draw_belt_omits_unbound_hotkeys_and_renders_rebound_labels() {
        let space = LegacyUiSpace::from_sizes((800, 600), (800, 600), LegacyAspectMode::Pillarbox4x3);
        let assets = LegacyUiAssets::new();
        assets.insert_font(ClassicFontId::Font16, synthetic_belt_font());

        let unbound_input = LegacyHudInput {
            belt_rows: 4,
            belt_hotkeys: [None, Some("   "), Some(""), None],
            ..Default::default()
        };
        let mut unbound_list = DrawList::new();
        draw_legacy_hud(&mut unbound_list, &space, &assets, &EmptyFiles, &unbound_input);
        let unbound_glyphs: Vec<_> = unbound_list.quads.iter().filter(|q| q.tex.sheet().is_some()).collect();
        assert!(unbound_glyphs.is_empty(), "unbound and blank belt slots render no labels");

        let rebound_input = LegacyHudInput {
            belt_rows: 4,
            belt_hotkeys: [Some("Q"), None, Some("1"), Some(" ")],
            ..Default::default()
        };
        let mut rebound_list = DrawList::new();
        let frame = draw_legacy_hud(&mut rebound_list, &space, &assets, &EmptyFiles, &rebound_input);
        let rebound_glyphs: Vec<_> = rebound_list.quads.iter().filter(|q| q.tex.sheet().is_some()).collect();
        assert_eq!(rebound_glyphs.len(), 2, "only non-empty bound belt columns emit glyph quads");
        assert!((rebound_glyphs[0].dst[0] - (frame.layout.belt_cells[0].x + 2.0)).abs() < 1e-3);
        assert!((rebound_glyphs[0].dst[2] - 6.0).abs() < 1e-3, "column 0 draws Q glyph");
        assert!((rebound_glyphs[1].dst[0] - (frame.layout.belt_cells[2].x + 2.0)).abs() < 1e-3);
        assert!((rebound_glyphs[1].dst[2] - 4.0).abs() < 1e-3, "column 2 draws 1 glyph");
    }

    #[test]
    fn widescreen_hud_centers_800_and_640_bars_with_orbs_and_tiles_aligned() {
        let space_600 = LegacyUiSpace::from_sizes((1066, 600), (1920, 1080), LegacyAspectMode::WidescreenFit);
        let lay_600 = LegacyHudLayout::compute(&space_600, &LegacyHudInput::default());
        assert!(!lay_600.is_640);
        assert_eq!(lay_600.panel.x, 133.0);
        assert_eq!(lay_600.panel.w, 800.0);
        assert_eq!(lay_600.bottom_bar_cover.x, 133.0);
        assert_eq!(lay_600.bottom_bar_cover.w, 800.0);
        assert_eq!(lay_600.bg_tiles[0], (0, [133.0, 600.0]));
        assert_eq!(lay_600.bg_tiles[5], (5, [133.0 + 683.0, 600.0]));
        assert_eq!(lay_600.life_globe.x, 133.0 + 29.0);
        assert_eq!(lay_600.right_skill.x, 133.0 + 800.0 - SIDE_SECTION_W);
        assert_eq!(lay_600.mana_globe.x, lay_600.right_skill.x + 54.0);
        assert!(!lay_600.covers_legacy([40.0, 580.0]));
        assert!(!lay_600.covers_legacy([1020.0, 580.0]));

        let space_480 = LegacyUiSpace::from_sizes((853, 480), (1920, 1080), LegacyAspectMode::WidescreenFit);
        let lay_480 = LegacyHudLayout::compute(&space_480, &LegacyHudInput::default());
        assert!(lay_480.is_640);
        assert_eq!(lay_480.panel.x, 106.5);
        assert_eq!(lay_480.panel.w, 640.0);
        assert_eq!(lay_480.bg_tiles.len(), 5);
        assert_eq!(lay_480.bg_tiles[0], (0, [106.5, 480.0]));
    }

    #[test]
    fn skill_and_item_icon_mappers_resolve_hd_and_classic_paths() {
        assert_eq!(
            legacy_skill_icon_path("data/hd/global/ui/spells/paladin/paskillicon.sprite"),
            paths::SKILL_ICON_PA
        );
        assert_eq!(
            legacy_skill_icon_path("spells/sorceress/soskillicon"),
            paths::SKILL_ICON_SO
        );
        assert_eq!(
            legacy_skill_icon_path("data/hd/global/ui/spells/skillicon.sprite"),
            paths::SKILL_ICON_SHARED
        );
        assert_eq!(legacy_skill_icon_for_class(3), paths::SKILL_ICON_PA);

        let items = LegacyItemIconMap::with_entries(&[
            ("misc/potion/healing_potion", "invhp3"),
            ("potion/healing_potion", "invhp3"),
        ]);
        assert_eq!(
            items.resolve_invfile(&EmptyFiles, "data/hd/global/ui/items/misc/potion/healing_potion.sprite"),
            Some("invhp3".to_string())
        );
        assert_eq!(
            items.resolve_invfile(&EmptyFiles, "items/misc/potion/healing_potion"),
            Some("invhp3".to_string())
        );
        assert_eq!(
            items.resolve_invfile(&EmptyFiles, "data/global/items/invhp1.dc6"),
            Some("invhp1".to_string())
        );
        assert_eq!(
            items.resolve_invfile(&EmptyFiles, "invmp2"),
            Some("invmp2".to_string())
        );
    }

    #[test]
    #[ignore = "requires installed D2R game files"]
    fn casc_render_classic_800x600_hud_with_real_dc6_sprites_and_item_map() {
        use crate::assets::GameReader;

        let files = GameReader::new().expect("installed D2R game files");
        let assets = LegacyUiAssets::new();
        let item_map = LegacyItemIconMap::new();
        let hp_inv = item_map
            .resolve_invfile(&files, "data/hd/global/ui/items/misc/potion/lesser_healing_potion.sprite")
            .expect("resolve classic lesser healing potion invfile");
        assert_eq!(hp_inv, "invhp1");
        let hp3_inv = item_map
            .resolve_invfile(&files, "items/misc/potion/healing_potion2")
            .expect("resolve classic healing potion invfile");
        assert_eq!(hp3_inv, "invhp3");

        let space = LegacyUiSpace::from_sizes((800, 600), (1920, 1080), LegacyAspectMode::Pillarbox4x3);
        let belt_items = [LegacyBeltSlotInput {
            slot: 0,
            item_id: 1,
            icon_invfile: Some(&hp_inv),
            label: "Healing Potion",
        }];
        let choices = [LegacySkillChoice {
            id: 97,
            source: None,
            icon: LegacySkillIconRef { path: paths::SKILL_ICON_PA, frame: 2 },
            category: "class1",
            hotkey: Some("F1"),
            quantity: None,
            unusable: false,
        }];
        let duro = [(DurabilityPart::Torso, DurabilityBand::Damaged)];
        let input = LegacyHudInput {
            life_cur: Some(75),
            life_max: Some(100),
            mana_cur: Some(40),
            mana_max: Some(100),
            stamina_cur: Some(80),
            stamina_max: Some(100),
            running: true,
            exp_frac: Some(0.6),
            exp_points: Some([1200, 2000]),
            stat_points: 5,
            skill_points: 1,
            left_skill: LegacySkillSlotInput {
                skill_id: Some(0),
                icon: Some(LegacySkillIconRef { path: paths::SKILL_ICON_SHARED, frame: 0 }),
                ..Default::default()
            },
            right_skill: LegacySkillSlotInput {
                skill_id: Some(97),
                icon: Some(LegacySkillIconRef { path: paths::SKILL_ICON_PA, frame: 2 }),
                hotkey: Some("F1"),
                ..Default::default()
            },
            skill_select_open: Some(Side::Right),
            skill_select_choices: &choices,
            belt_rows: 4,
            belt_open: true,
            belt_items: &belt_items,
            mini_panel_open: true,
            multiplayer: true,
            durability_parts: &duro,
            always_show_life: true,
            always_show_mana: true,
            ..Default::default()
        };
        let mut list = DrawList::new();
        let frame = draw_legacy_hud(&mut list, &space, &assets, &files, &input);
        assert!(assets.missing().is_empty(), "missing classic HUD assets: {:?}", assets.missing());
        assert!(list.quads.len() >= 30, "expected full classic HUD quad set, got {}", list.quads.len());
        assert!(frame.layout.mini_panel_tray.is_some());
        assert!(frame.layout.durability_rect.is_some());
        for q in &list.quads {
            if q.tex.sheet().is_some() {
                assert!(q.tex.is_nearest());
            }
        }
    }
}
