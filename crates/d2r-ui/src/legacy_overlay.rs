//! Authentic Classic Diablo II `800x600` (and `640x480`) 2D overlays, menus,
//! dialogs, monster target health bar, hover tooltips, ground item labels,
//! modals, and top-left message log.
//!
//! All coordinates live in classic framebuffer space through [`LegacyUiSpace`]
//! and render strictly through [`crate::legacy_assets`] nearest-neighbor DC6
//! sprites and classic Latin bitmap fonts inside the shared [`DrawList`].

use crate::assets::Files;
use crate::draw::{DrawList, Rect};
use crate::item_tooltip::Tint;
use crate::legacy_assets::{
    draw_9slice_box, draw_legacy_text, draw_legacy_text_rgba, draw_solid_rect, draw_sprite_frame,
    draw_sprite_frame_anchored, draw_sprite_frame_in_rect, paths, ClassicFontId, ClassicTextColor,
    LegacyFontSheet, LegacyTextAlign, LegacyUiAssets, LegacyUiRect, LegacyUiSpace,
};
use crate::monster_target::{HealthTint, MonsterTarget, Rank};
use crate::pause;
use crate::ui::Input;

/// Installed classic SD layout filenames referenced by this module.
pub const PAUSE_LAYOUT_SD: &str = "pauselayout.json";
pub const SETTINGS_LAYOUT_SD: &str = "settingspanel.json";
pub const NPC_DIALOG_LAYOUT_SD: &str = "npcdialogpanel.json";
pub const SCROLL_SPEECH_LAYOUT_SD: &str = "scrollspeechpanel.json";
pub const MONSTER_HEALTH_LAYOUT_SD: &str = "hudmonsterhealth.json";
pub const TOOLTIPS_LAYOUT_SD: &str = "tooltipspanel.json";
pub const YOU_DIED_LAYOUT_SD: &str = "youdiedmodal.json";
pub const DROP_GOLD_LAYOUT_SD: &str = "dropgoldmodal.json";
pub const MESSAGE_PANEL_SD: &str = "hudmessagepanel.json";

/// Classic spinning pentagram animation cadence (`cursor/pentspin.dc6`, 8 frames).
pub const PENTAGRAM_FPS: f64 = 12.0;
/// Canonical frame count of `data/global/ui/cursor/pentspin.dc6`.
pub const PENTAGRAM_FRAMES: usize = 8;

/// Classic monster health bar minimum width and height in classic pixels.
pub const MONSTER_BAR_MIN_W: f32 = 120.0;
pub const MONSTER_BAR_H: f32 = 22.0;
pub const MONSTER_BAR_TOP_Y: f32 = 16.0;
pub const MONSTER_BAR_PAD_X: f32 = 14.0;

/// Classic translucent tooltip & ground label backdrop (`rgba(0, 0, 0, 0.82)`).
pub const TOOLTIP_BG_RGBA: [f32; 4] = [0.0, 0.0, 0.0, 0.82];
/// Classic crisp `1px` tooltip border color.
pub const TOOLTIP_BORDER_RGBA: [f32; 4] = [0.32, 0.27, 0.20, 0.88];
/// Classic hovered ground item label backdrop (`rgba(0, 0.25, 0.5, 0.92)`).
pub const GROUND_LABEL_HOVER_BG_RGBA: [f32; 4] = [0.0, 0.25, 0.50, 0.92];

/// Dark gothic translucent backdrop behind Pause & Options overlays.
pub const PAUSE_BACKDROP_RGBA: [f32; 4] = [0.0, 0.0, 0.0, 0.58];
/// Dark gothic interior fill inside `boxpieces.dc6` NPC dialog & speech boxes.
pub const NPC_DIALOG_BG_RGBA: [f32; 4] = [0.0, 0.0, 0.0, 0.72];
/// Crimson-tinted veil behind the `You Have Died` modal.
pub const YOU_DIED_BACKDROP_RGBA: [f32; 4] = [0.08, 0.0, 0.0, 0.52];

const BUYSELL_BTN_SIZE: f32 = 32.0;
const BTN_ACCEPT_NORMAL: usize = 16;
const BTN_ACCEPT_PRESSED: usize = 17;
const BTN_CLOSE_NORMAL: usize = 10;
const BTN_CLOSE_PRESSED: usize = 11;

/// Classic pointer, click, keyboard navigation, and animation clock input for overlays.
#[derive(Clone, Copy, Debug, Default)]
pub struct LegacyOverlayInput {
    /// Cursor position in classic framebuffer pixels (`None` inside pillarbox bars or blocked).
    pub cursor_legacy: Option<[f32; 2]>,
    /// Left mouse button held.
    pub down: bool,
    /// Left mouse button press edge.
    pub pressed: bool,
    /// Left mouse button release edge.
    pub clicked: bool,
    /// Right mouse button press edge.
    pub secondary_pressed: bool,
    /// Mouse wheel delta (positive scrolls up).
    pub wheel: i32,
    /// Frame delta time in seconds.
    pub dt: f32,
    /// Elapsed animation clock in seconds (drives `pentspin.dc6` rotation).
    pub time_sec: f64,
    /// Keyboard navigation edges for menus/modals.
    pub key_up: bool,
    pub key_down: bool,
    pub key_enter: bool,
    pub key_escape: bool,
}

impl LegacyOverlayInput {
    /// Converts swapchain [`Input`] into classic overlay coordinates through `space`.
    pub fn from_ui_input(
        space: &LegacyUiSpace,
        input: &Input,
        time_sec: f64,
        blocked: bool,
    ) -> Self {
        if blocked {
            return Self {
                dt: input.dt,
                time_sec,
                ..Self::default()
            };
        }
        Self {
            cursor_legacy: space.point_to_legacy(input.cursor),
            down: input.down,
            pressed: input.pressed,
            clicked: input.released,
            secondary_pressed: false,
            wheel: input.wheel,
            dt: input.dt,
            time_sec,
            key_up: false,
            key_down: false,
            key_enter: false,
            key_escape: false,
        }
    }
}

/// Complete hit-testing enum covering Pause menu items, Options controls, NPC dialog rows,
/// ground item labels, and modals.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LegacyOverlayHit {
    /// Clicked or Enter-activated Pause menu item.
    PauseItem {
        index: usize,
        action: LegacyPauseAction,
    },
    /// Dragged or clicked a slider in the Classic Options overlay (`value` clamped `0.0..=1.0`).
    OptionSlider {
        index: usize,
        id: u32,
        value: f32,
    },
    /// Clicked a toggle/cycle row in the Classic Options overlay.
    OptionToggle {
        index: usize,
        id: u32,
    },
    /// Clicked `PREVIOUS MENU` in Classic Options.
    OptionsPreviousMenu,
    /// Clicked `RETURN TO GAME` in Classic Options.
    OptionsReturnToGame,
    /// Clicked an enabled row in the Classic NPC Dialog box.
    NpcDialogRow {
        index: usize,
    },
    /// Clicked the Classic NPC Scrolling Speech box to dismiss/advance the line.
    NpcSpeechDismiss,
    /// Clicked a Classic Ground Item label.
    GroundLabel {
        index: usize,
        key: u64,
    },
    /// Clicked or confirmed the `You Have Died` modal.
    YouDiedContinue,
    /// Confirmed the Classic Drop/Deposit Gold modal.
    GoldModalConfirm,
    /// Cancelled the Classic Drop/Deposit Gold modal.
    GoldModalCancel,
    /// Incremented gold amount via spinner up arrow.
    GoldModalSpinUp,
    /// Decremented gold amount via spinner down arrow.
    GoldModalSpinDown,
}

// ============================================================================
// Classic Font & Drawing Helpers
// ============================================================================

/// Returns the deterministic spinning pentagram frame index (`0..frame_count`) at `time_sec`.
#[inline]
pub fn pentagram_frame(time_sec: f64, frame_count: usize) -> usize {
    let count = frame_count.max(1);
    if !time_sec.is_finite() || time_sec <= 0.0 {
        return 0;
    }
    ((time_sec * PENTAGRAM_FPS).floor() as u64 % count as u64) as usize
}

/// Maps an HD [`Tint`] directly to its classic [`ClassicTextColor`].
#[inline]
pub const fn tint_to_classic_color(tint: Tint) -> ClassicTextColor {
    match tint {
        Tint::Default | Tint::HealthPotion | Tint::ManaPotion | Tint::EventItems => {
            ClassicTextColor::White
        }
        Tint::Magic => ClassicTextColor::Blue,
        Tint::Rare => ClassicTextColor::Yellow,
        Tint::Set => ClassicTextColor::Green,
        Tint::Unique | Tint::Quest | Tint::Gold | Tint::Tempered => ClassicTextColor::Gold,
        Tint::Crafted | Tint::Rune => ClassicTextColor::Orange,
        Tint::Socketed | Tint::Ethereal | Tint::Substring => ClassicTextColor::Grey,
        Tint::RejuvPotion | Tint::Desecrated => ClassicTextColor::Purple,
        Tint::Red => ClassicTextColor::Red,
    }
}

/// Classic item rarity categories for tooltips and ground labels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LegacyTooltipRarity {
    #[default]
    Normal,
    EtherealOrSocketed,
    Magic,
    Rare,
    Set,
    Unique,
    Crafted,
    Rune,
    Quest,
    Red,
}

impl LegacyTooltipRarity {
    /// Returns the classic Diablo II [`ClassicTextColor`] for this rarity.
    #[inline]
    pub const fn color(self) -> ClassicTextColor {
        match self {
            Self::Normal => ClassicTextColor::White,
            Self::EtherealOrSocketed => ClassicTextColor::Grey,
            Self::Magic => ClassicTextColor::Blue,
            Self::Rare => ClassicTextColor::Yellow,
            Self::Set => ClassicTextColor::Green,
            Self::Unique | Self::Quest => ClassicTextColor::Gold,
            Self::Crafted | Self::Rune => ClassicTextColor::Orange,
            Self::Red => ClassicTextColor::Red,
        }
    }
}

/// Fallback character advance & line height when running pure-CPU unit tests without CASC font files.
fn fallback_font_metrics(font_id: ClassicFontId) -> (f32, f32) {
    match font_id {
        ClassicFontId::Font6 => (5.0, 9.0),
        ClassicFontId::Font8 | ClassicFontId::FontExocet8 => (6.0, 11.0),
        ClassicFontId::FontFormal10 | ClassicFontId::FontExocet10 => (6.5, 13.0),
        ClassicFontId::FontFormal11 => (7.0, 14.0),
        ClassicFontId::FontFormal12 => (7.5, 15.0),
        ClassicFontId::FontInGameChat => (7.0, 15.0),
        ClassicFontId::Font16 => (8.0, 16.0),
        ClassicFontId::Font24 => (12.0, 24.0),
        ClassicFontId::Font30 => (15.0, 30.0),
        ClassicFontId::Font42 => (20.0, 42.0),
    }
}

/// Strips inline `ÿc<code>` sequences for fallback character counting when no font sheet is loaded.
fn strip_color_codes_len(text: &str) -> usize {
    let mut count = 0usize;
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{00ff}' && it.peek() == Some(&'c') {
            it.next();
            let _ = it.next();
        } else {
            count += 1;
        }
    }
    count
}

/// Measures single-line classic text width & height, falling back cleanly when CASC fonts are absent.
pub fn measure_line_classic(
    assets: &LegacyUiAssets,
    files: &dyn Files,
    font_id: ClassicFontId,
    text: &str,
) -> [f32; 2] {
    if let Some(font) = assets.font(files, font_id) {
        let [w, h] = font.measure_line(text);
        [w, h.max(font.line_height())]
    } else {
        let (cw, lh) = fallback_font_metrics(font_id);
        [strip_color_codes_len(text) as f32 * cw, lh]
    }
}

/// Returns line height of `font_id` in classic pixels.
pub fn line_height_classic(
    assets: &LegacyUiAssets,
    files: &dyn Files,
    font_id: ClassicFontId,
) -> f32 {
    if let Some(font) = assets.font(files, font_id) {
        font.line_height().max(1.0)
    } else {
        fallback_font_metrics(font_id).1
    }
}

/// Word-wraps `text` into classic lines fitting within `max_width` classic pixels.
pub fn wrap_text_classic(
    assets: &LegacyUiAssets,
    files: &dyn Files,
    font_id: ClassicFontId,
    text: &str,
    max_width: f32,
) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    if let Some(font) = assets.font(files, font_id) {
        return font.wrap_text(text, max_width.max(16.0));
    }
    let (cw, _) = fallback_font_metrics(font_id);
    let max_chars = ((max_width / cw).floor() as usize).max(4);
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let cur_len = strip_color_codes_len(&line);
            let word_len = strip_color_codes_len(word);
            if !line.is_empty() && cur_len + 1 + word_len > max_chars {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        out.push(line);
    }
    out
}

/// Draws a crisp `1px` classic outline around `rect`.
pub fn draw_1px_border(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    rect: LegacyUiRect,
    rgba: [f32; 4],
) {
    if rect.w <= 0.0 || rect.h <= 0.0 || rgba[3] <= 0.0 {
        return;
    }
    let t = 1.0f32;
    draw_solid_rect(list, space, LegacyUiRect::new(rect.x, rect.y, rect.w, t), rgba);
    draw_solid_rect(
        list,
        space,
        LegacyUiRect::new(rect.x, (rect.bottom() - t).max(rect.y), rect.w, t),
        rgba,
    );
    draw_solid_rect(list, space, LegacyUiRect::new(rect.x, rect.y, t, rect.h), rgba);
    draw_solid_rect(
        list,
        space,
        LegacyUiRect::new((rect.right() - t).max(rect.x), rect.y, t, rect.h),
        rgba,
    );
}

/// Draws classic text vertically centered inside `rect`, optionally with a 1px dark drop shadow.
#[allow(clippy::too_many_arguments)]
fn draw_text_in_rect(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    font_id: ClassicFontId,
    text: &str,
    rect: LegacyUiRect,
    color: ClassicTextColor,
    align: LegacyTextAlign,
    shadow: bool,
) {
    if text.is_empty() {
        return;
    }
    let Some(font) = assets.font(files, font_id) else {
        return;
    };
    draw_text_with_font(list, space, &font, text, rect, color, 1.0, align, shadow);
}

#[allow(clippy::too_many_arguments)]
fn draw_text_with_font(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    font: &LegacyFontSheet,
    text: &str,
    rect: LegacyUiRect,
    color: ClassicTextColor,
    alpha: f32,
    align: LegacyTextAlign,
    shadow: bool,
) {
    let lh = font.line_height();
    let y = rect.y + ((rect.h - lh) * 0.5).max(0.0);
    let x = match align {
        LegacyTextAlign::Left => rect.x,
        LegacyTextAlign::Center => rect.x + rect.w * 0.5,
        LegacyTextAlign::Right => rect.right(),
    };
    if shadow {
        draw_legacy_text_rgba(
            list,
            space,
            font,
            text,
            [x + 1.0, y + 1.0],
            [0.0, 0.0, 0.0, 0.85 * alpha],
            align,
            0.0,
        );
    }
    if (alpha - 1.0).abs() < 1e-4 {
        draw_legacy_text(list, space, font, text, [x, y], color, align, 0.0);
    } else {
        let mut rgba = color.rgba_with_alpha(alpha);
        if text.contains("\u{00ff}c") {
            rgba = [1.0, 1.0, 1.0, alpha];
        }
        draw_legacy_text_rgba(list, space, font, text, [x, y], rgba, align, 0.0);
    }
}

/// Clamps `rect` cleanly inside `[margin .. canvas_w - margin, margin .. canvas_h - margin]`.
#[inline]
pub fn clamp_rect_in_space(
    space: &LegacyUiSpace,
    rect: LegacyUiRect,
    margin: f32,
) -> LegacyUiRect {
    let [cw, ch] = space.src_size();
    let max_x = (cw - rect.w - margin).max(margin);
    let max_y = (ch - rect.h - margin).max(margin);
    LegacyUiRect::new(
        rect.x.clamp(margin, max_x),
        rect.y.clamp(margin, max_y),
        rect.w.min((cw - margin * 2.0).max(1.0)),
        rect.h.min((ch - margin * 2.0).max(1.0)),
    )
}

/// Draws a pair of animated spinning classic pentagrams (`cursor/pentspin.dc6`) flanking `row_rect`.
fn draw_flanking_pentagrams(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    row_rect: LegacyUiRect,
    text_w: f32,
    time_sec: f64,
) -> usize {
    let sprite = assets.sprite(files, paths::PENT_SPIN);
    let frame_count = sprite
        .as_ref()
        .map_or(PENTAGRAM_FRAMES, |s| s.frame_count().max(1));
    let frame_idx = pentagram_frame(time_sec, frame_count);

    let center_x = row_rect.x + row_rect.w * 0.5;
    let center_y = row_rect.y + row_rect.h * 0.5;
    let half_span = (text_w * 0.5 + 34.0).max(105.0);
    let left_anchor = [center_x - half_span, center_y + 18.0];
    let right_anchor = [center_x + half_span, center_y + 18.0];

    if let Some(sp) = sprite {
        let Some(f) = sp.frame(frame_idx) else {
            return frame_idx;
        };
        // Center the rotating pentagram frame cleanly on the left/right flanking slots.
        let half_w = f.width as f32 * 0.5;
        let half_h = f.height as f32 * 0.5;
        let _ = draw_sprite_frame(
            list,
            space,
            &sp,
            frame_idx,
            [center_x - half_span - half_w, center_y - half_h],
            [1.0; 4],
        );
        let _ = draw_sprite_frame(
            list,
            space,
            &sp,
            frame_idx,
            [center_x + half_span - half_w, center_y - half_h],
            [1.0; 4],
        );
        let _ = (left_anchor, right_anchor);
    } else {
        // Pure-CPU fallback marker when `pentspin.dc6` is not installed.
        let r = 8.0;
        draw_solid_rect(
            list,
            space,
            LegacyUiRect::new(center_x - half_span - r, center_y - r, r * 2.0, r * 2.0),
            ClassicTextColor::Red.rgba_f32(),
        );
        draw_solid_rect(
            list,
            space,
            LegacyUiRect::new(center_x + half_span - r, center_y - r, r * 2.0, r * 2.0),
            ClassicTextColor::Red.rgba_f32(),
        );
    }
    frame_idx
}

// ============================================================================
// 1. Classic Esc Pause Menu (`pauselayout.json`)
// ============================================================================

/// Semantic action associated with a Classic Pause Menu row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LegacyPauseAction {
    Options,
    SaveAndExit,
    ReturnToGame,
    Bestiary,
    Mods,
    Chronicle,
    LootFilter,
    Custom(u32),
}

impl LegacyPauseAction {
    /// Converts into the shared engine [`pause::Action`] where applicable.
    #[inline]
    pub const fn to_pause_action(self) -> Option<pause::Action> {
        match self {
            Self::Options => Some(pause::Action::Options),
            Self::SaveAndExit => Some(pause::Action::Exit),
            Self::ReturnToGame => Some(pause::Action::Close),
            Self::Bestiary => Some(pause::Action::Bestiary),
            Self::Mods | Self::Chronicle | Self::LootFilter | Self::Custom(_) => None,
        }
    }
}

/// One row displayed in the Classic Pause Menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LegacyPauseMenuItem<'a> {
    pub label: &'a str,
    pub action: LegacyPauseAction,
    pub enabled: bool,
}

/// Canonical classic Diablo II Pause Menu items (`pauselayout.json`).
pub const STANDARD_PAUSE_ITEMS: [LegacyPauseMenuItem<'static>; 3] = [
    LegacyPauseMenuItem {
        label: "OPTIONS",
        action: LegacyPauseAction::Options,
        enabled: true,
    },
    LegacyPauseMenuItem {
        label: "SAVE AND EXIT GAME",
        action: LegacyPauseAction::SaveAndExit,
        enabled: true,
    },
    LegacyPauseMenuItem {
        label: "RETURN TO GAME",
        action: LegacyPauseAction::ReturnToGame,
        enabled: true,
    },
];

/// Frame state for the Classic Pause Menu (`pauselayout.json`).
#[derive(Clone, Copy, Debug)]
pub struct LegacyPauseMenuFrame<'a> {
    pub items: &'a [LegacyPauseMenuItem<'a>],
    /// Currently selected / keyboard-focused item index.
    pub focus: usize,
    /// Whether to draw the dark gothic translucent backdrop behind the menu.
    pub darken_backdrop: bool,
}

impl Default for LegacyPauseMenuFrame<'static> {
    fn default() -> Self {
        Self {
            items: &STANDARD_PAUSE_ITEMS,
            focus: 2, // Return to Game (defaultWidget)
            darken_backdrop: true,
        }
    }
}

/// Resolved geometry and draw result of the Classic Pause Menu.
#[derive(Clone, Debug, Default)]
pub struct LegacyPauseMenuResult {
    /// Updated focused row index (moves on mouse hover or Up/Down).
    pub focus: usize,
    /// Animated `pentspin.dc6` frame index drawn this frame.
    pub pentagram_frame: usize,
    /// Row rectangles in classic coordinates.
    pub row_rects: Vec<LegacyUiRect>,
    /// Activated menu item hit if clicked or confirmed with Enter/Esc.
    pub hit: Option<LegacyOverlayHit>,
}

/// Computes centered classic row rects for `item_count` Pause Menu items.
pub fn pause_menu_row_rects(space: &LegacyUiSpace, item_count: usize) -> Vec<LegacyUiRect> {
    let [cw, ch] = space.src_size();
    let row_h = if item_count > 4 { 38.0 } else { 46.0 };
    let row_w = (cw * 0.62).clamp(320.0, 500.0);
    let total_h = item_count as f32 * row_h;
    let start_y = (ch - total_h) * 0.5;
    let x = (cw - row_w) * 0.5;
    (0..item_count)
        .map(|i| LegacyUiRect::new(x, start_y + i as f32 * row_h, row_w, row_h))
        .collect()
}

/// Draws the authentic Classic Esc Pause Menu with dark gothic backdrop, Exocet
/// `Font30`/`Font24` gold/white rows, and animated `cursor/pentspin.dc6` spinning
/// pentagrams flanking the hovered/selected item.
pub fn draw_legacy_pause_menu(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyPauseMenuFrame<'_>,
    input: &LegacyOverlayInput,
) -> LegacyPauseMenuResult {
    let [cw, ch] = space.src_size();
    if frame.darken_backdrop {
        draw_solid_rect(list, space, LegacyUiRect::new(0.0, 0.0, cw, ch), PAUSE_BACKDROP_RGBA);
    }

    let count = frame.items.len();
    if count == 0 {
        return LegacyPauseMenuResult::default();
    }

    let font_id = if count > 4 || space.is_640() {
        ClassicFontId::Font24
    } else {
        ClassicFontId::Font30
    };
    let row_rects = pause_menu_row_rects(space, count);

    // Keyboard Up/Down navigation skipping disabled items.
    let mut focus = frame.focus.min(count - 1);
    if input.key_up {
        for step in 1..=count {
            let cand = (focus + count - step) % count;
            if frame.items[cand].enabled {
                focus = cand;
                break;
            }
        }
    } else if input.key_down {
        for step in 1..=count {
            let cand = (focus + step) % count;
            if frame.items[cand].enabled {
                focus = cand;
                break;
            }
        }
    }

    // Mouse hover updates focus.
    let mut hovered_idx = None;
    if let Some(cursor) = input.cursor_legacy {
        for (idx, rect) in row_rects.iter().enumerate() {
            if frame.items[idx].enabled && rect.contains(cursor) {
                hovered_idx = Some(idx);
                focus = idx;
                break;
            }
        }
    }

    let mut hit = None;
    if input.key_escape {
        let ret_idx = frame
            .items
            .iter()
            .position(|it| it.action == LegacyPauseAction::ReturnToGame)
            .unwrap_or(count - 1);
        hit = Some(LegacyOverlayHit::PauseItem {
            index: ret_idx,
            action: LegacyPauseAction::ReturnToGame,
        });
    } else if let Some(idx) = hovered_idx.filter(|_| input.clicked) {
        hit = Some(LegacyOverlayHit::PauseItem {
            index: idx,
            action: frame.items[idx].action,
        });
    } else if input.key_enter && frame.items[focus].enabled {
        hit = Some(LegacyOverlayHit::PauseItem {
            index: focus,
            action: frame.items[focus].action,
        });
    }

    // Draw each menu item and flank the focused item with spinning pentagrams.
    let mut drawn_pent_frame = pentagram_frame(input.time_sec, PENTAGRAM_FRAMES);
    for (idx, (item, &rect)) in frame.items.iter().zip(row_rects.iter()).enumerate() {
        let is_selected = idx == focus && item.enabled;
        let color = if !item.enabled {
            ClassicTextColor::Grey
        } else if is_selected {
            ClassicTextColor::Gold
        } else {
            ClassicTextColor::White
        };
        let [text_w, _] = measure_line_classic(assets, files, font_id, item.label);
        draw_text_in_rect(
            list,
            space,
            assets,
            files,
            font_id,
            item.label,
            rect,
            color,
            LegacyTextAlign::Center,
            true,
        );
        if is_selected {
            drawn_pent_frame =
                draw_flanking_pentagrams(list, space, assets, files, rect, text_w, input.time_sec);
        }
    }

    LegacyPauseMenuResult {
        focus,
        pentagram_frame: drawn_pent_frame,
        row_rects,
        hit,
    }
}

// ============================================================================
// 2. Classic Options Menu Overlay (`settingspanel.json`)
// ============================================================================

/// Control widget rendered on one Classic Options Menu row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LegacyOptionControl<'a> {
    /// Horizontal classic slider rail (`optbar.dc6` / `optbarc.dc6` + `optskull.dc6`), value `0.0..=1.0`.
    Slider { value: f32 },
    /// Clickable classic value label (e.g. `"ON"`, `"OFF"`, `"800x600"`, `"CLASSIC"`).
    Toggle { value_label: &'a str },
}

/// One row inside the Classic Options Menu overlay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacyOptionRow<'a> {
    pub id: u32,
    pub label: &'a str,
    pub control: LegacyOptionControl<'a>,
    pub enabled: bool,
}

/// Per-frame state for the Classic Options Menu overlay.
#[derive(Clone, Copy, Debug)]
pub struct LegacyOptionsFrame<'a> {
    pub title: &'a str,
    pub rows: &'a [LegacyOptionRow<'a>],
    /// Focused row index (`0..rows.len()` for rows, `rows.len()` = PREVIOUS MENU, `rows.len()+1` = RETURN TO GAME).
    pub focus: usize,
    pub darken_backdrop: bool,
}

impl Default for LegacyOptionsFrame<'static> {
    fn default() -> Self {
        Self {
            title: "OPTIONS",
            rows: &[],
            focus: 0,
            darken_backdrop: true,
        }
    }
}

/// Resolved geometry and interaction result of the Classic Options Menu overlay.
#[derive(Clone, Debug, Default)]
pub struct LegacyOptionsResult {
    pub focus: usize,
    pub row_rects: Vec<LegacyUiRect>,
    pub slider_rects: Vec<Option<LegacyUiRect>>,
    pub previous_menu_rect: Option<LegacyUiRect>,
    pub return_to_game_rect: Option<LegacyUiRect>,
    pub hit: Option<LegacyOverlayHit>,
}

const OPT_ROW_H: f32 = 34.0;
const OPT_SLIDER_W: f32 = 180.0;
const OPT_SLIDER_H: f32 = 24.0;
const OPT_SKULL_SIZE: f32 = 22.0;

/// Draws the Classic Options Menu overlay with `widgets/optbar.dc6` / `widgets/optbarc.dc6`
/// slider rails, `widgets/optskull.dc6` skull knobs, and `PREVIOUS MENU` / `RETURN TO GAME`.
pub fn draw_legacy_options_menu(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyOptionsFrame<'_>,
    input: &LegacyOverlayInput,
) -> LegacyOptionsResult {
    let [cw, ch] = space.src_size();
    if frame.darken_backdrop {
        draw_solid_rect(list, space, LegacyUiRect::new(0.0, 0.0, cw, ch), PAUSE_BACKDROP_RGBA);
    }

    let total_entries = frame.rows.len() + 2; // + PREVIOUS MENU + RETURN TO GAME
    let mut focus = frame.focus.min(total_entries.saturating_sub(1));
    if input.key_up && total_entries > 0 {
        focus = (focus + total_entries - 1) % total_entries;
    } else if input.key_down && total_entries > 0 {
        focus = (focus + 1) % total_entries;
    }

    let content_w = (cw - 140.0).clamp(440.0, 560.0);
    let content_x = (cw - content_w) * 0.5;
    let title_y = (ch * 0.10).clamp(32.0, 64.0);

    // Title header
    let title_rect = LegacyUiRect::new(content_x, title_y, content_w, 32.0);
    draw_text_in_rect(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font24,
        frame.title,
        title_rect,
        ClassicTextColor::Gold,
        LegacyTextAlign::Center,
        true,
    );

    let list_top = title_rect.bottom() + 18.0;
    let opt_bar = assets.sprite(files, paths::OPT_BAR);
    let opt_bar_c = assets.sprite(files, paths::OPT_BAR_C);
    let opt_skull = assets.sprite(files, paths::OPT_SKULL);

    let mut row_rects = Vec::with_capacity(frame.rows.len());
    let mut slider_rects = Vec::with_capacity(frame.rows.len());
    let mut hit = None;

    if input.key_escape {
        hit = Some(LegacyOverlayHit::OptionsPreviousMenu);
    }

    for (idx, row) in frame.rows.iter().enumerate() {
        let rr = LegacyUiRect::new(
            content_x,
            list_top + idx as f32 * OPT_ROW_H,
            content_w,
            OPT_ROW_H,
        );
        row_rects.push(rr);

        let hovered = row.enabled && input.cursor_legacy.is_some_and(|p| rr.contains(p));
        if hovered {
            focus = idx;
        }
        let is_focused = focus == idx && row.enabled;
        let label_color = if !row.enabled {
            ClassicTextColor::Grey
        } else if is_focused {
            ClassicTextColor::Gold
        } else {
            ClassicTextColor::White
        };

        let label_rect = LegacyUiRect::new(rr.x + 8.0, rr.y, content_w * 0.52, rr.h);
        draw_text_in_rect(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            row.label,
            label_rect,
            label_color,
            LegacyTextAlign::Left,
            true,
        );

        let control_x = rr.x + content_w * 0.56;
        let control_w = content_w * 0.42;

        match row.control {
            LegacyOptionControl::Slider { value } => {
                let clamped = value.clamp(0.0, 1.0);
                let rail_w = OPT_SLIDER_W.min(control_w);
                let rail_rect = LegacyUiRect::new(
                    control_x + (control_w - rail_w) * 0.5,
                    rr.y + (rr.h - OPT_SLIDER_H) * 0.5,
                    rail_w,
                    OPT_SLIDER_H,
                );
                slider_rects.push(Some(rail_rect));

                // Draw classic slider rail (`optbar.dc6` left/main rail + `optbarc.dc6` end cap).
                let cap_w = 24.0f32.min(rail_w * 0.2);
                let main_w = (rail_w - cap_w).max(1.0);
                if let Some(bar) = &opt_bar {
                    draw_sprite_frame_in_rect(
                        list,
                        space,
                        bar,
                        0,
                        LegacyUiRect::new(rail_rect.x, rail_rect.y, main_w, rail_rect.h),
                        [1.0; 4],
                    );
                    if let Some(cap) = &opt_bar_c {
                        draw_sprite_frame_in_rect(
                            list,
                            space,
                            cap,
                            0,
                            LegacyUiRect::new(
                                rail_rect.x + main_w,
                                rail_rect.y,
                                cap_w,
                                rail_rect.h,
                            ),
                            [1.0; 4],
                        );
                    }
                } else {
                    draw_solid_rect(list, space, rail_rect, [0.12, 0.10, 0.08, 0.90]);
                    draw_1px_border(list, space, rail_rect, TOOLTIP_BORDER_RGBA);
                }

                // Active fill bar inside the rail
                let inner_pad = 6.0;
                let track_x0 = rail_rect.x + inner_pad;
                let track_w = (rail_rect.w - inner_pad * 2.0).max(1.0);
                let fill_rect = LegacyUiRect::new(
                    track_x0,
                    rail_rect.y + rail_rect.h * 0.35,
                    track_w * clamped,
                    rail_rect.h * 0.30,
                );
                draw_solid_rect(list, space, fill_rect, [0.58, 0.44, 0.18, 0.85]);

                // Classic skull slider knob (`widgets/optskull.dc6`)
                let knob_cx = track_x0 + track_w * clamped;
                let knob_rect = LegacyUiRect::new(
                    knob_cx - OPT_SKULL_SIZE * 0.5,
                    rail_rect.y + (rail_rect.h - OPT_SKULL_SIZE) * 0.5,
                    OPT_SKULL_SIZE,
                    OPT_SKULL_SIZE,
                );
                if let Some(skull) = &opt_skull {
                    draw_sprite_frame_in_rect(list, space, skull, 0, knob_rect, [1.0; 4]);
                } else {
                    draw_solid_rect(list, space, knob_rect, ClassicTextColor::Gold.rgba_f32());
                }

                // Drag or click anywhere on the rail updates the value in 0.0..=1.0.
                if row.enabled
                    && (input.pressed || input.down || input.clicked)
                    && let Some(cursor) = input.cursor_legacy
                    && rail_rect.inset(-4.0, -4.0).contains(cursor)
                {
                    let new_val = ((cursor[0] - track_x0) / track_w).clamp(0.0, 1.0);
                    hit = Some(LegacyOverlayHit::OptionSlider {
                        index: idx,
                        id: row.id,
                        value: new_val,
                    });
                }
            }
            LegacyOptionControl::Toggle { value_label } => {
                slider_rects.push(None);
                let val_rect = LegacyUiRect::new(control_x, rr.y, control_w, rr.h);
                let val_color = if !row.enabled {
                    ClassicTextColor::Grey
                } else if is_focused {
                    ClassicTextColor::Gold
                } else {
                    ClassicTextColor::Tan
                };
                draw_text_in_rect(
                    list,
                    space,
                    assets,
                    files,
                    ClassicFontId::Font16,
                    value_label,
                    val_rect,
                    val_color,
                    LegacyTextAlign::Center,
                    true,
                );
                if (hovered && input.clicked) || (is_focused && input.key_enter && hit.is_none()) {
                    hit = Some(LegacyOverlayHit::OptionToggle {
                        index: idx,
                        id: row.id,
                    });
                }
            }
        }
    }

    // Footer buttons: PREVIOUS MENU & RETURN TO GAME
    let footer_top = (list_top + frame.rows.len() as f32 * OPT_ROW_H + 22.0).min(ch - 96.0);
    let prev_idx = frame.rows.len();
    let ret_idx = frame.rows.len() + 1;
    let prev_rect = LegacyUiRect::new(content_x, footer_top, content_w, 36.0);
    let ret_rect = LegacyUiRect::new(content_x, footer_top + 40.0, content_w, 36.0);

    for &(btn_idx, label, rect, hit_kind) in &[
        (
            prev_idx,
            "PREVIOUS MENU",
            prev_rect,
            LegacyOverlayHit::OptionsPreviousMenu,
        ),
        (
            ret_idx,
            "RETURN TO GAME",
            ret_rect,
            LegacyOverlayHit::OptionsReturnToGame,
        ),
    ] {
        let hovered = input.cursor_legacy.is_some_and(|p| rect.contains(p));
        if hovered {
            focus = btn_idx;
        }
        let selected = focus == btn_idx;
        let color = if selected {
            ClassicTextColor::Gold
        } else {
            ClassicTextColor::White
        };
        let [tw, _] = measure_line_classic(assets, files, ClassicFontId::Font24, label);
        draw_text_in_rect(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font24,
            label,
            rect,
            color,
            LegacyTextAlign::Center,
            true,
        );
        if selected {
            draw_flanking_pentagrams(list, space, assets, files, rect, tw, input.time_sec);
        }
        if hit.is_none() && ((hovered && input.clicked) || (selected && input.key_enter)) {
            hit = Some(hit_kind);
        }
    }

    LegacyOptionsResult {
        focus,
        row_rects,
        slider_rects,
        previous_menu_rect: Some(prev_rect),
        return_to_game_rect: Some(ret_rect),
        hit,
    }
}

// ============================================================================
// 3. Classic NPC Dialog Box (`npcdialogpanel.json`) & Scrolling Speech Box
// ============================================================================

/// One clickable row in the Classic NPC Dialog Box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LegacyNpcDialogRow<'a> {
    pub text: &'a str,
    pub enabled: bool,
}

/// Frame inputs for the Classic NPC Dialog Box (`npcdialogpanel.json`).
#[derive(Clone, Copy, Debug)]
pub struct LegacyNpcDialogFrame<'a> {
    pub title: Option<&'a str>,
    pub rows: &'a [LegacyNpcDialogRow<'a>],
    /// Optional anchor `(x, y)` in classic coordinates (box sits centered above this point);
    /// `None` centers the dialog cleanly in the classic viewport.
    pub anchor_legacy: Option<[f32; 2]>,
}

/// Drawn geometry and hit result of the Classic NPC Dialog Box.
#[derive(Clone, Debug, Default)]
pub struct LegacyNpcDialogResult {
    pub box_rect: Option<LegacyUiRect>,
    pub row_rects: Vec<LegacyUiRect>,
    pub hovered_row: Option<usize>,
    pub hit: Option<LegacyOverlayHit>,
}

/// Draws the Classic NPC Dialog Box using `menu/boxpieces.dc6` 9-slice gothic border
/// (with `dialogbackground.dc6` / dark gothic fallback), `Font16` gold title, and
/// `Font16` rows highlighted gold on hover / white normal / grey disabled.
pub fn draw_legacy_npc_dialog(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyNpcDialogFrame<'_>,
    input: &LegacyOverlayInput,
) -> LegacyNpcDialogResult {
    if frame.title.is_none() && frame.rows.is_empty() {
        return LegacyNpcDialogResult::default();
    }

    let font_id = ClassicFontId::Font16;
    let line_h = line_height_classic(assets, files, font_id).max(16.0);
    let row_gap = 4.0f32;
    let pad_x = 22.0f32;
    let pad_y = 16.0f32;

    let mut widest = frame
        .title
        .map_or(0.0f32, |t| measure_line_classic(assets, files, font_id, t)[0]);
    for row in frame.rows {
        widest = widest.max(measure_line_classic(assets, files, font_id, row.text)[0]);
    }

    let title_lines = usize::from(frame.title.is_some());
    let total_lines = title_lines + frame.rows.len();
    let title_sep = if frame.title.is_some() && !frame.rows.is_empty() {
        6.0
    } else {
        0.0
    };
    let box_w = (widest + pad_x * 2.0).max(136.0);
    let box_h = pad_y * 2.0
        + total_lines as f32 * line_h
        + total_lines.saturating_sub(1) as f32 * row_gap
        + title_sep;

    let [cw, ch] = space.src_size();
    let raw_rect = match frame.anchor_legacy {
        Some([ax, ay]) => LegacyUiRect::new(ax - box_w * 0.5, ay - box_h, box_w, box_h),
        None => LegacyUiRect::new((cw - box_w) * 0.5, (ch - box_h) * 0.46, box_w, box_h),
    };
    let box_rect = clamp_rect_in_space(space, raw_rect, 8.0);

    // 9-slice dark gothic box (`boxpieces.dc6`, fallback `dialogbackground.dc6` or solid+border).
    if let Some(boxpieces) = assets.sprite(files, paths::BOX_PIECES) {
        draw_9slice_box(list, space, &boxpieces, box_rect, NPC_DIALOG_BG_RGBA);
    } else if let Some(bg) = assets.sprite(files, paths::DIALOG_BACKGROUND) {
        draw_sprite_frame_in_rect(list, space, &bg, 0, box_rect, [1.0; 4]);
    } else {
        draw_solid_rect(list, space, box_rect, NPC_DIALOG_BG_RGBA);
        draw_1px_border(list, space, box_rect, TOOLTIP_BORDER_RGBA);
    }

    let mut y = box_rect.y + pad_y;
    if let Some(title) = frame.title {
        let title_rect = LegacyUiRect::new(box_rect.x + pad_x, y, box_rect.w - pad_x * 2.0, line_h);
        draw_text_in_rect(
            list,
            space,
            assets,
            files,
            font_id,
            title,
            title_rect,
            ClassicTextColor::Gold,
            LegacyTextAlign::Center,
            true,
        );
        y += line_h + row_gap + title_sep;
    }

    let mut row_rects = Vec::with_capacity(frame.rows.len());
    let mut hovered_row = None;
    let mut hit = None;

    for (idx, row) in frame.rows.iter().enumerate() {
        let rr = LegacyUiRect::new(
            box_rect.x + 12.0,
            y,
            (box_rect.w - 24.0).max(1.0),
            line_h + row_gap,
        );
        row_rects.push(rr);

        let is_hovered = row.enabled && input.cursor_legacy.is_some_and(|p| rr.contains(p));
        if is_hovered {
            hovered_row = Some(idx);
            // Subtle highlight wash under the hovered classic NPC row.
            draw_solid_rect(list, space, rr, [0.22, 0.17, 0.08, 0.35]);
        }

        let color = if !row.enabled {
            ClassicTextColor::Grey
        } else if is_hovered {
            ClassicTextColor::Gold
        } else {
            ClassicTextColor::White
        };

        draw_text_in_rect(
            list,
            space,
            assets,
            files,
            font_id,
            row.text,
            rr,
            color,
            LegacyTextAlign::Center,
            true,
        );

        if is_hovered && (input.pressed || input.clicked) && hit.is_none() {
            hit = Some(LegacyOverlayHit::NpcDialogRow { index: idx });
        }

        y += line_h + row_gap;
    }

    LegacyNpcDialogResult {
        box_rect: Some(box_rect),
        row_rects,
        hovered_row,
        hit,
    }
}

/// Frame state for the Classic NPC Scrolling Speech Box (`scrollspeechpanel.json`).
#[derive(Clone, Copy, Debug)]
pub struct LegacyNpcSpeechFrame<'a> {
    pub speaker: Option<&'a str>,
    pub text: &'a str,
    /// Upward scroll offset in classic pixels (`0.0` starts near bottom/top lead-in).
    pub scroll_px: f32,
}

/// Drawn geometry and completion status of the Classic NPC Scrolling Speech Box.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LegacyNpcSpeechResult {
    pub box_rect: Option<LegacyUiRect>,
    pub total_content_h: f32,
    pub view_h: f32,
    pub finished: bool,
    pub hit: Option<LegacyOverlayHit>,
}

/// Draws the Classic NPC Scrolling Speech Box at top-center using `menu/boxpieces.dc6`.
pub fn draw_legacy_npc_speech(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyNpcSpeechFrame<'_>,
    input: &LegacyOverlayInput,
) -> LegacyNpcSpeechResult {
    if frame.text.trim().is_empty() {
        return LegacyNpcSpeechResult::default();
    }

    let [cw, ch] = space.src_size();
    let box_w = (cw - 180.0).clamp(360.0, 520.0);
    let box_h = (ch * 0.28).clamp(132.0, 172.0);
    let box_rect = LegacyUiRect::new((cw - box_w) * 0.5, 22.0, box_w, box_h);

    if let Some(boxpieces) = assets.sprite(files, paths::BOX_PIECES) {
        draw_9slice_box(list, space, &boxpieces, box_rect, NPC_DIALOG_BG_RGBA);
    } else {
        draw_solid_rect(list, space, box_rect, NPC_DIALOG_BG_RGBA);
        draw_1px_border(list, space, box_rect, TOOLTIP_BORDER_RGBA);
    }

    let pad_x = 20.0f32;
    let mut text_top = box_rect.y + 14.0;
    if let Some(speaker) = frame.speaker.filter(|s| !s.trim().is_empty()) {
        let speaker_rect = LegacyUiRect::new(box_rect.x + pad_x, text_top, box_w - pad_x * 2.0, 18.0);
        draw_text_in_rect(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            speaker,
            speaker_rect,
            ClassicTextColor::Gold,
            LegacyTextAlign::Center,
            true,
        );
        text_top += 20.0;
    }

    let view_rect = LegacyUiRect::new(
        box_rect.x + pad_x,
        text_top,
        (box_w - pad_x * 2.0).max(32.0),
        (box_rect.bottom() - 14.0 - text_top).max(24.0),
    );

    let font_id = ClassicFontId::FontFormal10;
    let line_h = line_height_classic(assets, files, font_id).max(13.0) + 2.0;
    let lines = wrap_text_classic(assets, files, font_id, frame.text, view_rect.w);
    let lead_in = view_rect.h * 0.35;
    let total_content_h = lead_in + lines.len() as f32 * line_h;

    list.push_clip(space.rect_to_screen(view_rect));
    let base_y = view_rect.y + lead_in - frame.scroll_px.max(0.0);
    for (i, line) in lines.iter().enumerate() {
        let ly = base_y + i as f32 * line_h;
        if ly + line_h >= view_rect.y && ly <= view_rect.bottom() {
            draw_text_in_rect(
                list,
                space,
                assets,
                files,
                font_id,
                line,
                LegacyUiRect::new(view_rect.x, ly, view_rect.w, line_h),
                ClassicTextColor::White,
                LegacyTextAlign::Left,
                true,
            );
        }
    }
    list.pop_clip();

    let finished = frame.scroll_px >= total_content_h;
    let clicked_box = input.cursor_legacy.is_some_and(|p| box_rect.contains(p)) && input.pressed;
    let hit = (clicked_box || input.key_escape).then_some(LegacyOverlayHit::NpcSpeechDismiss);

    LegacyNpcSpeechResult {
        box_rect: Some(box_rect),
        total_content_h,
        view_h: view_rect.h,
        finished,
        hit,
    }
}

// ============================================================================
// 4. Classic Monster Target Health Bar (`hudmonsterhealth.json`)
// ============================================================================

/// Classic immunity badge definition matching Diablo II's 6-bit immunity mask.
const CLASSIC_IMMUNITIES: [(&str, ClassicTextColor); 6] = [
    ("Immune to Fire", ClassicTextColor::Red),
    ("Immune to Cold", ClassicTextColor::Blue),
    ("Immune to Lightning", ClassicTextColor::Yellow),
    ("Immune to Poison", ClassicTextColor::Green),
    ("Immune to Physical", ClassicTextColor::Tan),
    ("Immune to Magic", ClassicTextColor::Orange),
];

/// Frame state for the Classic Monster Target Health Bar (`hudmonsterhealth.json`).
#[derive(Clone, Copy, Debug)]
pub struct LegacyMonsterBarFrame<'a> {
    pub target: MonsterTarget<'a>,
    /// Optional 6-bit immunity mask (Fire, Cold, Lightning, Poison, Physical, Magic) used when
    /// `target.additional` is not already preformatted with localized immunity strings.
    pub immunity_mask: u8,
}

/// Geometry returned by [`draw_legacy_monster_health_bar`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacyMonsterBarResult {
    pub bar_rect: LegacyUiRect,
    pub fill_rect: LegacyUiRect,
    pub name_color: ClassicTextColor,
}

/// Maps a monster [`Rank`] and `corpse` flag to its authentic classic name color.
#[inline]
pub const fn monster_name_color(rank: Rank, corpse: bool) -> ClassicTextColor {
    if corpse {
        return ClassicTextColor::Red;
    }
    match rank {
        Rank::Normal | Rank::Minion => ClassicTextColor::White,
        Rank::Champion => ClassicTextColor::Blue,
        Rank::Unique | Rank::SuperUnique => ClassicTextColor::Gold,
    }
}

/// Computes the classic top-center `>= 120x22` monster health bar geometry with clamping.
pub fn monster_bar_geometry(
    space: &LegacyUiSpace,
    text_w: f32,
    life: f32,
    corpse: bool,
) -> (LegacyUiRect, LegacyUiRect) {
    let [cw, _] = space.src_size();
    let max_w = (cw - 24.0).max(MONSTER_BAR_MIN_W);
    let width = (text_w + MONSTER_BAR_PAD_X * 2.0).clamp(MONSTER_BAR_MIN_W, max_w);
    let bar_rect = LegacyUiRect::new((cw - width) * 0.5, MONSTER_BAR_TOP_Y, width, MONSTER_BAR_H);

    let fill_w = if corpse || !life.is_finite() || life <= 0.0 {
        0.0
    } else {
        let inner_w = (bar_rect.w - 2.0).max(0.0);
        (inner_w * life.clamp(0.0, 1.0)).max(1.0).min(inner_w)
    };
    let fill_rect = LegacyUiRect::new(
        bar_rect.x + 1.0,
        bar_rect.y + 1.0,
        fill_w,
        (bar_rect.h - 2.0).max(0.0),
    );
    (bar_rect, fill_rect)
}

/// Formats classic colored immunity tags from a 6-bit immunity mask (`ÿc<code>Label`).
pub fn format_classic_immunities(mask: u8) -> Option<String> {
    if mask == 0 {
        return None;
    }
    const CODES: [char; 6] = ['1', '3', '9', '2', '4', '8'];
    let mut parts = Vec::new();
    for (bit, ((label, _), code)) in CLASSIC_IMMUNITIES.iter().zip(CODES.iter()).enumerate() {
        if (mask & (1u8 << bit)) != 0 {
            parts.push(format!("\u{00ff}c{code}{label}"));
        }
    }
    (!parts.is_empty()).then(|| parts.join("  "))
}

/// Draws the Classic Monster Target Health Bar (`120x22` min, dark-red fill, crisp `1px` border,
/// `Font16` name, affix/type line, and classic colored immunity tags).
pub fn draw_legacy_monster_health_bar(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyMonsterBarFrame<'_>,
) -> Option<LegacyMonsterBarResult> {
    let target = &frame.target;
    if target.name.trim().is_empty() {
        return None;
    }

    let title_owned;
    let title: &str = if target.corpse && !target.name.contains("Corpse") {
        title_owned = format!("{} Corpse", target.name);
        title_owned.as_str()
    } else {
        target.name
    };

    let name_color = monster_name_color(target.rank, target.corpse);
    let [text_w, _] = measure_line_classic(assets, files, ClassicFontId::Font16, title);
    let (bar_rect, fill_rect) = monster_bar_geometry(space, text_w, target.life, target.corpse);

    // Translucent dark background, status-tinted life fill, crisp 1px border.
    draw_solid_rect(list, space, bar_rect, [0.0, 0.0, 0.0, 0.78]);
    if fill_rect.w > 0.0 {
        let fill_rgba = match target.bar_tint {
            HealthTint::Normal => [0.40, 0.04, 0.04, 0.90],
            HealthTint::Poisoned => [0.07, 0.36, 0.09, 0.90],
            HealthTint::Chilled => [0.08, 0.22, 0.44, 0.90],
        };
        draw_solid_rect(list, space, fill_rect, fill_rgba);
    }
    let border_rgba = if target.terrorized && !target.corpse {
        [0.62, 0.28, 0.98, 0.95]
    } else {
        [0.34, 0.28, 0.20, 0.92]
    };
    draw_1px_border(list, space, bar_rect, border_rgba);

    // Monster name in crisp Font16 centered inside the bar.
    draw_text_in_rect(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        title,
        bar_rect,
        name_color,
        LegacyTextAlign::Center,
        true,
    );

    // Affixes / monster type line beneath the bar.
    let [cw, _] = space.src_size();
    let sub_font = ClassicFontId::FontFormal10;
    let sub_h = line_height_classic(assets, files, sub_font).max(12.0) + 1.0;
    let mut next_y = bar_rect.bottom() + 3.0;

    if let Some(unique_line) = target.unique_line.filter(|s| !s.trim().is_empty()) {
        let wrapped = wrap_text_classic(assets, files, sub_font, unique_line, (cw - 140.0).max(200.0));
        for line in &wrapped {
            let line_rect = LegacyUiRect::new(0.0, next_y, cw, sub_h);
            draw_text_in_rect(
                list,
                space,
                assets,
                files,
                sub_font,
                line,
                line_rect,
                ClassicTextColor::White,
                LegacyTextAlign::Center,
                true,
            );
            next_y += sub_h;
        }
    }

    // Classic colored immunity tags (either preformatted `target.additional` or built from `immunity_mask`).
    let mask_line = if target.additional.is_none() && !target.corpse {
        format_classic_immunities(frame.immunity_mask)
    } else {
        None
    };
    let imm_text = target
        .additional
        .filter(|s| !s.trim().is_empty())
        .or(mask_line.as_deref());
    if let Some(imm) = imm_text {
        let imm_rect = LegacyUiRect::new(0.0, next_y, cw, sub_h);
        draw_text_in_rect(
            list,
            space,
            assets,
            files,
            sub_font,
            imm,
            imm_rect,
            ClassicTextColor::White,
            LegacyTextAlign::Center,
            true,
        );
    }

    Some(LegacyMonsterBarResult {
        bar_rect,
        fill_rect,
        name_color,
    })
}

// ============================================================================
// 5. Classic Hover Tooltips & Ground Item Labels (`tooltipspanel.json`)
// ============================================================================

/// One line inside a classic hover tooltip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyTooltipLine {
    pub text: String,
    pub color: ClassicTextColor,
}

impl LegacyTooltipLine {
    pub fn new(text: impl Into<String>, color: ClassicTextColor) -> Self {
        Self {
            text: text.into(),
            color,
        }
    }

    pub fn from_rarity(text: impl Into<String>, rarity: LegacyTooltipRarity) -> Self {
        Self {
            text: text.into(),
            color: rarity.color(),
        }
    }

    pub fn from_tint(text: impl Into<String>, tint: Tint) -> Self {
        Self {
            text: text.into(),
            color: tint_to_classic_color(tint),
        }
    }
}

/// Anchor placement preference for a classic hover tooltip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LegacyTooltipPlacement {
    /// Centered above the anchor rect (classic default for inventory/belt/skill tooltips).
    #[default]
    AboveAnchor,
    /// Centered below the anchor rect (e.g. stash/top-edge items).
    BelowAnchor,
    /// Positioned directly above the cursor point.
    AtCursor,
}

/// Frame inputs for drawing a classic hover tooltip box (`tooltipspanel.json`).
#[derive(Clone, Copy, Debug)]
pub struct LegacyTooltipFrame<'a> {
    pub lines: &'a [LegacyTooltipLine],
    /// Anchor rect in classic coordinates.
    pub anchor_legacy: LegacyUiRect,
    pub placement: LegacyTooltipPlacement,
    /// When `true`, renders a `boxpieces.dc6` 9-slice border instead of a crisp `1px` border.
    pub use_9slice_border: bool,
    pub font: ClassicFontId,
}

/// Computes the clamped classic rectangle of a hover tooltip inside `space`.
pub fn compute_tooltip_rect(
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyTooltipFrame<'_>,
) -> Option<LegacyUiRect> {
    if frame.lines.is_empty() {
        return None;
    }
    let line_h = line_height_classic(assets, files, frame.font).max(14.0);
    let line_gap = 2.0f32;
    let pad_x = if frame.use_9slice_border { 14.0 } else { 8.0 };
    let pad_y = if frame.use_9slice_border { 10.0 } else { 6.0 };

    let mut max_w = 0.0f32;
    for line in frame.lines {
        let [w, _] = measure_line_classic(assets, files, frame.font, &line.text);
        max_w = max_w.max(w);
    }

    let box_w = (max_w + pad_x * 2.0).max(40.0);
    let box_h = pad_y * 2.0
        + frame.lines.len() as f32 * line_h
        + frame.lines.len().saturating_sub(1) as f32 * line_gap;

    let anchor_cx = frame.anchor_legacy.x + frame.anchor_legacy.w * 0.5;
    let raw = match frame.placement {
        LegacyTooltipPlacement::AboveAnchor => {
            let mut y = frame.anchor_legacy.y - box_h - 4.0;
            if y < 4.0 {
                y = frame.anchor_legacy.bottom() + 4.0;
            }
            LegacyUiRect::new(anchor_cx - box_w * 0.5, y, box_w, box_h)
        }
        LegacyTooltipPlacement::BelowAnchor => {
            let [_, ch] = space.src_size();
            let mut y = frame.anchor_legacy.bottom() + 4.0;
            if y + box_h > ch - 4.0 {
                y = frame.anchor_legacy.y - box_h - 4.0;
            }
            LegacyUiRect::new(anchor_cx - box_w * 0.5, y, box_w, box_h)
        }
        LegacyTooltipPlacement::AtCursor => {
            LegacyUiRect::new(anchor_cx - box_w * 0.5, frame.anchor_legacy.y - box_h - 10.0, box_w, box_h)
        }
    };

    Some(clamp_rect_in_space(space, raw, 4.0))
}

/// Draws a classic translucent black (`rgba(0,0,0,0.82)`) hover tooltip with crisp `1px`
/// or `boxpieces.dc6` border and `ClassicFontId::Font16` + `ÿc` rarity colors, clamped cleanly
/// inside `LegacyUiSpace`.
pub fn draw_legacy_tooltip(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyTooltipFrame<'_>,
) -> Option<LegacyUiRect> {
    let rect = compute_tooltip_rect(space, assets, files, frame)?;

    if frame.use_9slice_border
        && let Some(boxpieces) = assets.sprite(files, paths::BOX_PIECES)
    {
        draw_9slice_box(list, space, &boxpieces, rect, TOOLTIP_BG_RGBA);
    } else {
        draw_solid_rect(list, space, rect, TOOLTIP_BG_RGBA);
        draw_1px_border(list, space, rect, TOOLTIP_BORDER_RGBA);
    }

    let line_h = line_height_classic(assets, files, frame.font).max(14.0);
    let line_gap = 2.0f32;
    let pad_y = if frame.use_9slice_border { 10.0 } else { 6.0 };

    let mut y = rect.y + pad_y;
    for line in frame.lines {
        draw_text_in_rect(
            list,
            space,
            assets,
            files,
            frame.font,
            &line.text,
            LegacyUiRect::new(rect.x, y, rect.w, line_h),
            line.color,
            LegacyTextAlign::Center,
            false,
        );
        y += line_h + line_gap;
    }

    Some(rect)
}

/// One ground item label input for classic `Alt` / hover ground label drawing.
#[derive(Clone, Copy, Debug)]
pub struct LegacyGroundLabelInput<'a> {
    pub key: u64,
    pub text: &'a str,
    pub color: ClassicTextColor,
    /// Anchor point `(x, y)` in classic coordinates (label centers above this point).
    pub anchor_legacy: [f32; 2],
}

/// Result of laying out and drawing classic ground item labels.
#[derive(Clone, Debug, Default)]
pub struct LegacyGroundLabelsResult {
    pub rects: Vec<LegacyUiRect>,
    pub hovered: Option<usize>,
    pub hit: Option<LegacyOverlayHit>,
}

/// Draws classic ground item labels (translucent dark `0.82` boxes, deep-blue hover fill,
/// `Font16` rarity text, vertical de-overlap stacking, and clean viewport clamping).
pub fn draw_legacy_ground_labels(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    labels: &[LegacyGroundLabelInput<'_>],
    input: &LegacyOverlayInput,
) -> LegacyGroundLabelsResult {
    if labels.is_empty() {
        return LegacyGroundLabelsResult::default();
    }

    let font_id = ClassicFontId::Font16;
    let line_h = line_height_classic(assets, files, font_id).max(15.0);
    let pad_x = 6.0f32;
    let pad_y = 2.0f32;
    let box_h = line_h + pad_y * 2.0;

    // Layout and de-overlap labels upward so stacked drops remain clickable.
    let mut rects: Vec<LegacyUiRect> = Vec::with_capacity(labels.len());
    for label in labels {
        let [tw, _] = measure_line_classic(assets, files, font_id, label.text);
        let bw = (tw + pad_x * 2.0).max(28.0);
        let mut r = clamp_rect_in_space(
            space,
            LegacyUiRect::new(
                label.anchor_legacy[0] - bw * 0.5,
                label.anchor_legacy[1] - box_h,
                bw,
                box_h,
            ),
            2.0,
        );
        for _ in 0..8 {
            let collides = rects.iter().any(|prev| {
                let inter = prev.intersect(&r);
                inter.w > 0.0 && inter.h > 0.0
            });
            if !collides {
                break;
            }
            r = clamp_rect_in_space(space, r.offset(0.0, -(box_h + 1.0)), 2.0);
        }
        rects.push(r);
    }

    // Frontmost (last-drawn) label under cursor wins hover & click.
    let mut hovered = None;
    if let Some(cursor) = input.cursor_legacy {
        for (idx, rect) in rects.iter().enumerate().rev() {
            if rect.contains(cursor) {
                hovered = Some(idx);
                break;
            }
        }
    }

    for (idx, (label, &rect)) in labels.iter().zip(rects.iter()).enumerate() {
        let is_hovered = hovered == Some(idx);
        let bg = if is_hovered {
            GROUND_LABEL_HOVER_BG_RGBA
        } else {
            TOOLTIP_BG_RGBA
        };
        draw_solid_rect(list, space, rect, bg);
        draw_1px_border(list, space, rect, TOOLTIP_BORDER_RGBA);
        draw_text_in_rect(
            list,
            space,
            assets,
            files,
            font_id,
            label.text,
            rect,
            label.color,
            LegacyTextAlign::Center,
            false,
        );
    }

    let hit = hovered
        .filter(|_| input.pressed || input.clicked)
        .map(|index| LegacyOverlayHit::GroundLabel {
            index,
            key: labels[index].key,
        });

    LegacyGroundLabelsResult {
        rects,
        hovered,
        hit,
    }
}

// ============================================================================
// 6. Classic Modals (`youdiedmodal.json`, `dropgoldmodal.json`) & Message Log
// ============================================================================

/// Frame state for the Classic `You Have Died` modal (`youdiedmodal.json`).
#[derive(Clone, Copy, Debug)]
pub struct LegacyYouDiedFrame<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    /// Optional clickable button label (`"CONTINUE"` / `"SAVE AND EXIT"`).
    pub button_label: Option<&'a str>,
}

impl Default for LegacyYouDiedFrame<'static> {
    fn default() -> Self {
        Self {
            title: "YOU HAVE DIED",
            subtitle: "PRESS ESC TO CONTINUE",
            button_label: Some("CONTINUE"),
        }
    }
}

/// Geometry and hit result of the Classic `You Have Died` modal.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LegacyYouDiedResult {
    pub button_rect: Option<LegacyUiRect>,
    pub hit: Option<LegacyOverlayHit>,
}

/// Draws the Classic `You Have Died` overlay (`youdiedmodal.json`): crimson `Font30` title,
/// `PRESS ESC TO CONTINUE` subtitle, and optional interactive continue row.
pub fn draw_legacy_you_died_modal(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyYouDiedFrame<'_>,
    input: &LegacyOverlayInput,
) -> LegacyYouDiedResult {
    let [cw, ch] = space.src_size();
    draw_solid_rect(
        list,
        space,
        LegacyUiRect::new(0.0, 0.0, cw, ch),
        YOU_DIED_BACKDROP_RGBA,
    );

    let title_y = ch * 0.34;
    draw_text_in_rect(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font30,
        frame.title,
        LegacyUiRect::new(0.0, title_y, cw, 38.0),
        ClassicTextColor::Red,
        LegacyTextAlign::Center,
        true,
    );

    if !frame.subtitle.is_empty() {
        draw_text_in_rect(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            frame.subtitle,
            LegacyUiRect::new(0.0, title_y + 48.0, cw, 22.0),
            ClassicTextColor::Red,
            LegacyTextAlign::Center,
            true,
        );
    }

    let mut hit = if input.key_escape || input.key_enter {
        Some(LegacyOverlayHit::YouDiedContinue)
    } else {
        None
    };

    let button_rect = frame.button_label.map(|label| {
        let bw = 200.0;
        let bh = 32.0;
        let rect = LegacyUiRect::new((cw - bw) * 0.5, title_y + 92.0, bw, bh);
        let hovered = input.cursor_legacy.is_some_and(|p| rect.contains(p));
        let bg = if hovered {
            [0.24, 0.08, 0.06, 0.90]
        } else {
            [0.10, 0.04, 0.04, 0.85]
        };
        draw_solid_rect(list, space, rect, bg);
        draw_1px_border(
            list,
            space,
            rect,
            if hovered {
                ClassicTextColor::Gold.rgba_f32()
            } else {
                TOOLTIP_BORDER_RGBA
            },
        );
        draw_text_in_rect(
            list,
            space,
            assets,
            files,
            ClassicFontId::Font16,
            label,
            rect,
            if hovered {
                ClassicTextColor::Gold
            } else {
                ClassicTextColor::White
            },
            LegacyTextAlign::Center,
            true,
        );
        if hovered && (input.clicked || input.pressed) && hit.is_none() {
            hit = Some(LegacyOverlayHit::YouDiedContinue);
        }
        rect
    });

    LegacyYouDiedResult { button_rect, hit }
}

/// Frame state for the Classic Drop / Deposit Gold modal (`dropgoldmodal.json`).
#[derive(Clone, Copy, Debug)]
pub struct LegacyDropGoldFrame<'a> {
    pub title: &'a str,
    pub amount_text: &'a str,
    pub confirm_enabled: bool,
}

impl Default for LegacyDropGoldFrame<'static> {
    fn default() -> Self {
        Self {
            title: "Drop Gold",
            amount_text: "0",
            confirm_enabled: false,
        }
    }
}

/// Drawn geometry and hit result of the Classic Drop / Deposit Gold modal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacyDropGoldResult {
    pub modal_rect: LegacyUiRect,
    pub ok_rect: LegacyUiRect,
    pub cancel_rect: LegacyUiRect,
    pub spin_up_rect: LegacyUiRect,
    pub spin_down_rect: LegacyUiRect,
    pub hit: Option<LegacyOverlayHit>,
}

/// Returns the centered classic rectangle of the Drop Gold modal (`210x160` at `anchor (0.5, 0.5)`).
#[inline]
pub fn drop_gold_modal_rect(space: &LegacyUiSpace) -> LegacyUiRect {
    space.anchored_rect([0.5, 0.5], -105.0, -80.0, 210.0, 160.0)
}

/// Draws the Classic Drop / Deposit Gold modal (`dropgoldmodal.json`: `dialogbackground.dc6`,
/// `spinner.dc6`, `buysellbtn.dc6` accept/cancel) with keyboard Enter/Esc and mouse hit-testing.
pub fn draw_legacy_drop_gold_modal(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyDropGoldFrame<'_>,
    input: &LegacyOverlayInput,
) -> LegacyDropGoldResult {
    let modal_rect = drop_gold_modal_rect(space);
    let ox = modal_rect.x;
    let oy = modal_rect.y;

    if let Some(bg) = assets.sprite(files, paths::DIALOG_BACKGROUND) {
        draw_sprite_frame_in_rect(list, space, &bg, 0, modal_rect, [1.0; 4]);
    } else if let Some(boxpieces) = assets.sprite(files, paths::BOX_PIECES) {
        draw_9slice_box(list, space, &boxpieces, modal_rect, [0.08, 0.07, 0.06, 0.94]);
    } else {
        draw_solid_rect(list, space, modal_rect, [0.09, 0.08, 0.07, 0.96]);
        draw_1px_border(list, space, modal_rect, TOOLTIP_BORDER_RGBA);
    }

    draw_text_in_rect(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        frame.title,
        LegacyUiRect::new(ox + 8.0, oy + 10.0, 194.0, 48.0),
        ClassicTextColor::Gold,
        LegacyTextAlign::Center,
        true,
    );

    // Numeric amount field
    let input_rect = LegacyUiRect::new(ox + 35.0, oy + 70.0, 128.0, 26.0);
    draw_solid_rect(list, space, input_rect, [0.02, 0.02, 0.02, 0.92]);
    draw_1px_border(list, space, input_rect, TOOLTIP_BORDER_RGBA);
    draw_text_in_rect(
        list,
        space,
        assets,
        files,
        ClassicFontId::Font16,
        frame.amount_text,
        input_rect,
        ClassicTextColor::White,
        LegacyTextAlign::Center,
        false,
    );

    let spin_up_rect = LegacyUiRect::new(ox + 168.0, oy + 70.0, 15.0, 12.0);
    let spin_down_rect = LegacyUiRect::new(ox + 168.0, oy + 84.0, 15.0, 12.0);
    let ok_rect = LegacyUiRect::new(ox + 35.0, oy + 115.0, BUYSELL_BTN_SIZE, BUYSELL_BTN_SIZE);
    let cancel_rect = LegacyUiRect::new(ox + 140.0, oy + 115.0, BUYSELL_BTN_SIZE, BUYSELL_BTN_SIZE);

    let mut hit = None;
    if input.key_escape {
        hit = Some(LegacyOverlayHit::GoldModalCancel);
    } else if input.key_enter && frame.confirm_enabled {
        hit = Some(LegacyOverlayHit::GoldModalConfirm);
    }

    // Spinner arrows (`spinner.dc6`)
    let spinner = assets.sprite(files, paths::SPINNER);
    for &(rect, nf, pf, ev) in &[
        (spin_up_rect, 0usize, 1usize, LegacyOverlayHit::GoldModalSpinUp),
        (spin_down_rect, 2usize, 3usize, LegacyOverlayHit::GoldModalSpinDown),
    ] {
        let hovered = input.cursor_legacy.is_some_and(|p| rect.contains(p));
        let f_idx = if hovered && input.down { pf } else { nf };
        if let Some(sp) = &spinner {
            draw_sprite_frame_in_rect(list, space, sp, f_idx, rect, [1.0; 4]);
        } else {
            draw_solid_rect(list, space, rect, [0.22, 0.19, 0.14, 0.92]);
        }
        if hovered && input.clicked && hit.is_none() {
            hit = Some(ev);
        }
    }

    // Confirm & Cancel buttons (`buysellbtn.dc6`)
    let btns = assets.sprite(files, paths::BUY_SELL_BTN);
    for &(rect, nf, pf, enabled, ev) in &[
        (
            ok_rect,
            BTN_ACCEPT_NORMAL,
            BTN_ACCEPT_PRESSED,
            frame.confirm_enabled,
            LegacyOverlayHit::GoldModalConfirm,
        ),
        (
            cancel_rect,
            BTN_CLOSE_NORMAL,
            BTN_CLOSE_PRESSED,
            true,
            LegacyOverlayHit::GoldModalCancel,
        ),
    ] {
        let hovered = enabled && input.cursor_legacy.is_some_and(|p| rect.contains(p));
        let f_idx = if hovered && input.down { pf } else { nf };
        let tint = if enabled {
            [1.0; 4]
        } else {
            [0.45, 0.45, 0.45, 0.85]
        };
        if let Some(sp) = &btns {
            draw_sprite_frame_in_rect(list, space, sp, f_idx, rect, tint);
        } else {
            draw_solid_rect(
                list,
                space,
                rect,
                if enabled {
                    [0.24, 0.18, 0.10, 0.92]
                } else {
                    [0.12, 0.12, 0.12, 0.70]
                },
            );
            draw_1px_border(list, space, rect, TOOLTIP_BORDER_RGBA);
        }
        if hovered && input.clicked && hit.is_none() {
            hit = Some(ev);
        }
    }

    LegacyDropGoldResult {
        modal_rect,
        ok_rect,
        cancel_rect,
        spin_up_rect,
        spin_down_rect,
        hit,
    }
}

/// One classic top-left message / chat log line.
#[derive(Clone, Debug, PartialEq)]
pub struct LegacyMessageLine {
    pub text: String,
    pub color: ClassicTextColor,
    /// Opacity in `0.0..=1.0` (supports smooth fade-out tail).
    pub alpha: f32,
}

impl LegacyMessageLine {
    pub fn new(text: impl Into<String>, color: ClassicTextColor) -> Self {
        Self {
            text: text.into(),
            color,
            alpha: 1.0,
        }
    }
}

/// Frame state for the top-left Classic Message Log (`hudmessagepanel.json`).
#[derive(Clone, Copy, Debug, Default)]
pub struct LegacyMessageLogFrame<'a> {
    pub lines: &'a [LegacyMessageLine],
    /// When `true` (`M` key expanded log), draws a dark translucent panel behind up to 16 lines.
    pub expanded: bool,
    /// Maximum visible lines when collapsed (classic default: 6..8).
    pub max_collapsed_lines: usize,
}

/// Draws the top-left Classic Message Log using `ClassicFontId::FontInGameChat`
/// (falling back to `ClassicFontId::Font16`), honoring inline `ÿc<code>` escapes and fade alpha.
/// Returns the bounding classic rectangle when anything was drawn.
pub fn draw_legacy_message_log(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyMessageLogFrame<'_>,
) -> Option<LegacyUiRect> {
    if frame.lines.is_empty() {
        return None;
    }

    let font = assets
        .font(files, ClassicFontId::FontInGameChat)
        .or_else(|| assets.font(files, ClassicFontId::Font16));
    let font_id = font
        .as_ref()
        .map_or(ClassicFontId::FontInGameChat, |f| f.id);
    let line_h = font
        .as_ref()
        .map_or_else(|| fallback_font_metrics(font_id).1, |f| f.line_height().max(13.0));
    let pitch = line_h + 2.0;

    let [cw, _] = space.src_size();
    let max_w = (cw * 0.68).clamp(360.0, 560.0);
    let cap = if frame.expanded {
        16
    } else {
        frame.max_collapsed_lines.clamp(1, 12)
    };

    let visible: Vec<&LegacyMessageLine> = frame
        .lines
        .iter()
        .filter(|l| l.alpha > 0.01 && !l.text.is_empty())
        .rev()
        .take(cap)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if visible.is_empty() {
        return None;
    }

    let origin_x = 8.0f32;
    let origin_y = 6.0f32;
    let total_h = visible.len() as f32 * pitch + 6.0;
    let bounds = LegacyUiRect::new(origin_x - 4.0, origin_y - 2.0, max_w + 8.0, total_h);

    if frame.expanded {
        draw_solid_rect(list, space, bounds, [0.0, 0.0, 0.0, 0.72]);
        draw_1px_border(list, space, bounds, TOOLTIP_BORDER_RGBA);
    }

    for (idx, line) in visible.iter().enumerate() {
        let y = origin_y + idx as f32 * pitch;
        let row_rect = LegacyUiRect::new(origin_x, y, max_w, line_h);
        if let Some(f) = &font {
            draw_text_with_font(
                list,
                space,
                f,
                &line.text,
                row_rect,
                line.color,
                line.alpha.clamp(0.0, 1.0),
                LegacyTextAlign::Left,
                true,
            );
        } else {
            // Pure-CPU headless fallback quad so unit tests verify message log geometry.
            draw_solid_rect(
                list,
                space,
                LegacyUiRect::new(row_rect.x, row_rect.y, 40.0, line_h),
                line.color.rgba_with_alpha(line.alpha.clamp(0.0, 1.0)),
            );
        }
    }

    Some(bounds)
}

/// Optional classic top-right info lines (area name, difficulty, clock, FPS) matching classic SD HUD.
pub fn draw_legacy_top_right_info(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    lines: &[&str],
) -> Option<LegacyUiRect> {
    if lines.is_empty() {
        return None;
    }
    let [cw, _] = space.src_size();
    let font_id = ClassicFontId::Font16;
    let line_h = line_height_classic(assets, files, font_id).max(15.0);
    let pitch = line_h + 1.0;
    let right_x = cw - 10.0;
    let top_y = 8.0;
    let mut widest = 0.0f32;

    for (idx, &text) in lines.iter().enumerate() {
        if text.is_empty() {
            continue;
        }
        let [w, _] = measure_line_classic(assets, files, font_id, text);
        widest = widest.max(w);
        draw_text_in_rect(
            list,
            space,
            assets,
            files,
            font_id,
            text,
            LegacyUiRect::new(right_x - w - 4.0, top_y + idx as f32 * pitch, w + 4.0, line_h),
            ClassicTextColor::Tan,
            LegacyTextAlign::Right,
            true,
        );
    }

    (widest > 0.0).then(|| {
        LegacyUiRect::new(
            right_x - widest - 4.0,
            top_y,
            widest + 4.0,
            lines.len() as f32 * pitch,
        )
    })
}

/// Draws a single anchored spinning pentagram (`cursor/pentspin.dc6`) at `anchor_legacy`.
pub fn draw_legacy_pentagram_at(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    anchor_legacy: [f32; 2],
    time_sec: f64,
) -> Option<LegacyUiRect> {
    let sprite = assets.sprite(files, paths::PENT_SPIN)?;
    let frame_idx = pentagram_frame(time_sec, sprite.frame_count());
    draw_sprite_frame_anchored(list, space, &sprite, frame_idx, anchor_legacy, [1.0; 4])
}

// ============================================================================
// Unified Overlay Frame Composition
// ============================================================================

/// Which full-screen menu overlay (if any) is open above gameplay.
#[derive(Clone, Copy, Debug)]
pub enum LegacyMenuOverlay<'a> {
    Pause(LegacyPauseMenuFrame<'a>),
    Options(LegacyOptionsFrame<'a>),
}

/// Composite per-frame overlay payload rendered in canonical classic Z-order:
/// Message Log -> Ground Labels -> Monster Health Bar -> NPC Dialog / Speech ->
/// Hover Tooltip -> Drop Gold / You Died Modals -> Pause / Options Menu.
#[derive(Clone, Copy, Debug, Default)]
pub struct LegacyOverlayFrame<'a> {
    pub message_log: Option<LegacyMessageLogFrame<'a>>,
    pub top_right_info: &'a [&'a str],
    pub ground_labels: &'a [LegacyGroundLabelInput<'a>],
    pub monster_bar: Option<LegacyMonsterBarFrame<'a>>,
    pub npc_dialog: Option<LegacyNpcDialogFrame<'a>>,
    pub npc_speech: Option<LegacyNpcSpeechFrame<'a>>,
    pub tooltip: Option<LegacyTooltipFrame<'a>>,
    pub drop_gold: Option<LegacyDropGoldFrame<'a>>,
    pub you_died: Option<LegacyYouDiedFrame<'a>>,
    pub menu: Option<LegacyMenuOverlay<'a>>,
}

/// Combined hits, occlusion rects, and focus outputs from [`draw_legacy_overlay`].
#[derive(Clone, Debug, Default)]
pub struct LegacyOverlayOutput {
    /// Interactive hits emitted this frame (highest-priority modal/menu layers first).
    pub hits: Vec<LegacyOverlayHit>,
    /// Swapchain occlusion rects covering blocking overlays (dialogs, modals, menus).
    pub covered: Vec<Rect>,
    /// Updated Pause/Options menu focus row index.
    pub menu_focus: Option<usize>,
    /// Active hovered NPC dialog row index.
    pub npc_hovered_row: Option<usize>,
    /// Active hovered ground label index.
    pub ground_label_hovered: Option<usize>,
    /// True when the active NPC speech box finished auto-scrolling.
    pub npc_speech_finished: bool,
}

/// Draws every active classic overlay in canonical Z-order into `list` and returns
/// unified hits and swapchain occlusion rectangles.
pub fn draw_legacy_overlay(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyOverlayFrame<'_>,
    input: &LegacyOverlayInput,
) -> LegacyOverlayOutput {
    let mut out = LegacyOverlayOutput::default();
    let modal_blocks_world =
        frame.menu.is_some() || frame.you_died.is_some() || frame.drop_gold.is_some();
    let world_input = if modal_blocks_world {
        LegacyOverlayInput {
            dt: input.dt,
            time_sec: input.time_sec,
            ..LegacyOverlayInput::default()
        }
    } else {
        *input
    };

    // 1. Top-left classic message log & top-right info lines
    if let Some(log) = &frame.message_log {
        let _ = draw_legacy_message_log(list, space, assets, files, log);
    }
    if !frame.top_right_info.is_empty() {
        let _ = draw_legacy_top_right_info(list, space, assets, files, frame.top_right_info);
    }

    // 2. Classic ground item labels
    if !frame.ground_labels.is_empty() {
        let gl = draw_legacy_ground_labels(
            list,
            space,
            assets,
            files,
            frame.ground_labels,
            &world_input,
        );
        out.ground_label_hovered = gl.hovered;
        if let Some(hit) = gl.hit {
            out.hits.push(hit);
        }
    }

    // 3. Classic top-center monster target health bar
    if let Some(monster) = &frame.monster_bar {
        let _ = draw_legacy_monster_health_bar(list, space, assets, files, monster);
    }

    // 4. Classic NPC dialog box or scrolling speech box
    if let Some(speech) = &frame.npc_speech {
        let res = draw_legacy_npc_speech(list, space, assets, files, speech, &world_input);
        out.npc_speech_finished = res.finished;
        if let Some(rect) = res.box_rect {
            out.covered.push(space.rect_to_screen(rect));
        }
        if let Some(hit) = res.hit {
            out.hits.push(hit);
        }
    } else if let Some(dialog) = &frame.npc_dialog {
        let res = draw_legacy_npc_dialog(list, space, assets, files, dialog, &world_input);
        out.npc_hovered_row = res.hovered_row;
        if let Some(rect) = res.box_rect {
            out.covered.push(space.rect_to_screen(rect));
        }
        if let Some(hit) = res.hit {
            out.hits.push(hit);
        }
    }

    // 5. Classic hover tooltip (item or skill)
    if let Some(tip) = &frame.tooltip {
        let _ = draw_legacy_tooltip(list, space, assets, files, tip);
    }

    // 6. Classic Drop / Deposit Gold modal
    if let Some(gold) = &frame.drop_gold {
        let modal_input = if frame.menu.is_some() || frame.you_died.is_some() {
            LegacyOverlayInput {
                dt: input.dt,
                time_sec: input.time_sec,
                ..LegacyOverlayInput::default()
            }
        } else {
            *input
        };
        let res = draw_legacy_drop_gold_modal(list, space, assets, files, gold, &modal_input);
        out.covered.push(space.rect_to_screen(res.modal_rect));
        if let Some(hit) = res.hit {
            out.hits.push(hit);
        }
    }

    // 7. Classic You Have Died modal
    if let Some(died) = &frame.you_died {
        let died_input = if frame.menu.is_some() {
            LegacyOverlayInput {
                dt: input.dt,
                time_sec: input.time_sec,
                ..LegacyOverlayInput::default()
            }
        } else {
            *input
        };
        let res = draw_legacy_you_died_modal(list, space, assets, files, died, &died_input);
        out.covered.push(space.viewport_screen_rect());
        if let Some(hit) = res.hit {
            out.hits.push(hit);
        }
    }

    // 8. Topmost Pause or Options overlay
    if let Some(menu) = &frame.menu {
        out.covered.push(space.viewport_screen_rect());
        match menu {
            LegacyMenuOverlay::Pause(pause_frame) => {
                let res = draw_legacy_pause_menu(list, space, assets, files, pause_frame, input);
                out.menu_focus = Some(res.focus);
                if let Some(hit) = res.hit {
                    out.hits.push(hit);
                }
            }
            LegacyMenuOverlay::Options(opt_frame) => {
                let res = draw_legacy_options_menu(list, space, assets, files, opt_frame, input);
                out.menu_focus = Some(res.focus);
                if let Some(hit) = res.hit {
                    out.hits.push(hit);
                }
            }
        }
    }

    out
}

// ============================================================================
// Unit & Installed-CASC Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::legacy_assets::LegacyAspectMode;

    struct EmptyFiles;
    impl Files for EmptyFiles {
        fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
            Err(format!("missing {rel}"))
        }
    }

    fn space_800() -> LegacyUiSpace {
        LegacyUiSpace::from_sizes((800, 600), (1920, 1080), LegacyAspectMode::Pillarbox4x3)
    }

    #[test]
    fn pause_menu_hit_testing_and_pentagram_frame_cycling() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;
        let frame = LegacyPauseMenuFrame::default();

        // Pentagram cycles deterministically across all 8 frames at 12 fps.
        let frames: Vec<usize> = (0..8)
            .map(|i| pentagram_frame((i as f64 + 0.1) / PENTAGRAM_FPS, PENTAGRAM_FRAMES))
            .collect();
        assert_eq!(frames, vec![0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(pentagram_frame(8.1 / PENTAGRAM_FPS, PENTAGRAM_FRAMES), 0);
        assert_eq!(pentagram_frame(-1.0, PENTAGRAM_FRAMES), 0);

        // Compute row geometry and click row 0 ("OPTIONS").
        let rects = pause_menu_row_rects(&space, frame.items.len());
        assert_eq!(rects.len(), 3);
        let mut list = DrawList::new();
        let click_opt = LegacyOverlayInput {
            cursor_legacy: Some(rects[0].center()),
            clicked: true,
            time_sec: 0.25,
            ..Default::default()
        };
        let res = draw_legacy_pause_menu(&mut list, &space, &assets, &files, &frame, &click_opt);
        assert_eq!(res.focus, 0);
        assert_eq!(
            res.hit,
            Some(LegacyOverlayHit::PauseItem {
                index: 0,
                action: LegacyPauseAction::Options,
            })
        );
        assert_eq!(
            LegacyPauseAction::Options.to_pause_action(),
            Some(pause::Action::Options)
        );
        assert_eq!(res.pentagram_frame, pentagram_frame(0.25, PENTAGRAM_FRAMES));

        // Keyboard Down wraps from row 2 (ReturnToGame) -> row 0 (Options) and Enter activates.
        let mut list2 = DrawList::new();
        let nav = LegacyOverlayInput {
            key_down: true,
            key_enter: true,
            ..Default::default()
        };
        let res2 = draw_legacy_pause_menu(&mut list2, &space, &assets, &files, &frame, &nav);
        assert_eq!(res2.focus, 0);
        assert_eq!(
            res2.hit,
            Some(LegacyOverlayHit::PauseItem {
                index: 0,
                action: LegacyPauseAction::Options,
            })
        );

        // Escape always activates ReturnToGame.
        let mut list3 = DrawList::new();
        let esc = LegacyOverlayInput {
            key_escape: true,
            ..Default::default()
        };
        let res3 = draw_legacy_pause_menu(&mut list3, &space, &assets, &files, &frame, &esc);
        assert_eq!(
            res3.hit,
            Some(LegacyOverlayHit::PauseItem {
                index: 2,
                action: LegacyPauseAction::ReturnToGame,
            })
        );
    }

    #[test]
    fn options_menu_slider_drag_and_footer_buttons() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;
        let rows = [
            LegacyOptionRow {
                id: 1,
                label: "Sound Volume",
                control: LegacyOptionControl::Slider { value: 0.5 },
                enabled: true,
            },
            LegacyOptionRow {
                id: 2,
                label: "Legacy Mode",
                control: LegacyOptionControl::Toggle {
                    value_label: "CLASSIC",
                },
                enabled: true,
            },
        ];
        let frame = LegacyOptionsFrame {
            title: "OPTIONS",
            rows: &rows,
            focus: 0,
            darken_backdrop: true,
        };

        // First pass to inspect slider rail geometry.
        let mut list = DrawList::new();
        let probe = draw_legacy_options_menu(
            &mut list,
            &space,
            &assets,
            &files,
            &frame,
            &LegacyOverlayInput::default(),
        );
        let rail = probe.slider_rects[0].expect("slider rail rect");
        let prev_rect = probe.previous_menu_rect.expect("previous menu rect");

        // Click near right edge of slider rail -> value close to 1.0.
        let mut list2 = DrawList::new();
        let drag = LegacyOverlayInput {
            cursor_legacy: Some([rail.right() - 4.0, rail.center()[1]]),
            down: true,
            ..Default::default()
        };
        let res_drag = draw_legacy_options_menu(&mut list2, &space, &assets, &files, &frame, &drag);
        match res_drag.hit {
            Some(LegacyOverlayHit::OptionSlider { index: 0, id: 1, value }) => {
                assert!(value >= 0.95 && value <= 1.0, "expected ~1.0, got {value}");
            }
            other => panic!("expected OptionSlider hit, got {other:?}"),
        }

        // Click PREVIOUS MENU button.
        let mut list3 = DrawList::new();
        let click_prev = LegacyOverlayInput {
            cursor_legacy: Some(prev_rect.center()),
            clicked: true,
            ..Default::default()
        };
        let res_prev =
            draw_legacy_options_menu(&mut list3, &space, &assets, &files, &frame, &click_prev);
        assert_eq!(res_prev.hit, Some(LegacyOverlayHit::OptionsPreviousMenu));
    }

    #[test]
    fn npc_dialog_rows_hover_click_and_disabled_gating() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;
        let rows = [
            LegacyNpcDialogRow {
                text: "talk",
                enabled: true,
            },
            LegacyNpcDialogRow {
                text: "trade / repair",
                enabled: true,
            },
            LegacyNpcDialogRow {
                text: "gamble",
                enabled: false,
            },
            LegacyNpcDialogRow {
                text: "cancel",
                enabled: true,
            },
        ];
        let frame = LegacyNpcDialogFrame {
            title: Some("Charsi"),
            rows: &rows,
            anchor_legacy: Some([400.0, 320.0]),
        };

        let mut list = DrawList::new();
        let probe = draw_legacy_npc_dialog(
            &mut list,
            &space,
            &assets,
            &files,
            &frame,
            &LegacyOverlayInput::default(),
        );
        assert_eq!(probe.row_rects.len(), 4);
        assert!(probe.box_rect.is_some());

        // Click enabled row 1 ("trade / repair").
        let mut list2 = DrawList::new();
        let click_trade = LegacyOverlayInput {
            cursor_legacy: Some(probe.row_rects[1].center()),
            pressed: true,
            ..Default::default()
        };
        let res_trade =
            draw_legacy_npc_dialog(&mut list2, &space, &assets, &files, &frame, &click_trade);
        assert_eq!(res_trade.hovered_row, Some(1));
        assert_eq!(res_trade.hit, Some(LegacyOverlayHit::NpcDialogRow { index: 1 }));

        // Click disabled row 2 ("gamble") -> no hover and no hit.
        let mut list3 = DrawList::new();
        let click_disabled = LegacyOverlayInput {
            cursor_legacy: Some(probe.row_rects[2].center()),
            pressed: true,
            ..Default::default()
        };
        let res_dis =
            draw_legacy_npc_dialog(&mut list3, &space, &assets, &files, &frame, &click_disabled);
        assert_eq!(res_dis.hovered_row, None);
        assert_eq!(res_dis.hit, None);
    }

    #[test]
    fn monster_health_bar_clamping_rank_colors_and_immunities() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;

        // Short name stays at least MONSTER_BAR_MIN_W (120) x MONSTER_BAR_H (22).
        let (bar, fill) = monster_bar_geometry(&space, 40.0, 0.5, false);
        assert_eq!(bar.w, MONSTER_BAR_MIN_W);
        assert_eq!(bar.h, MONSTER_BAR_H);
        assert!((fill.w - (bar.w - 2.0) * 0.5).abs() < 1e-3);

        // Over-long name clamps within classic viewport width.
        let (wide_bar, wide_fill) = monster_bar_geometry(&space, 2500.0, 4.0, false);
        assert!(wide_bar.w <= 800.0 - 24.0 + 1e-3);
        assert!((wide_fill.w - (wide_bar.w - 2.0)).abs() < 1e-3);

        // Tiny positive life retains >= 1px visible sliver; corpses have 0 fill.
        let (_, sliver) = monster_bar_geometry(&space, 100.0, 0.001, false);
        assert!(sliver.w >= 1.0);
        let (_, corpse_fill) = monster_bar_geometry(&space, 100.0, 0.8, true);
        assert_eq!(corpse_fill.w, 0.0);

        // Rank colors
        assert_eq!(monster_name_color(Rank::Normal, false), ClassicTextColor::White);
        assert_eq!(monster_name_color(Rank::Champion, false), ClassicTextColor::Blue);
        assert_eq!(monster_name_color(Rank::Unique, false), ClassicTextColor::Gold);
        assert_eq!(monster_name_color(Rank::SuperUnique, false), ClassicTextColor::Gold);
        assert_eq!(monster_name_color(Rank::Unique, true), ClassicTextColor::Red);

        // Immunity tags from 6-bit mask (Fire + Lightning = bits 0 & 2)
        let imm = format_classic_immunities(0b000101).expect("immunity line");
        assert!(imm.contains("Immune to Fire"));
        assert!(imm.contains("Immune to Lightning"));
        assert!(!imm.contains("Immune to Cold"));

        let mut list = DrawList::new();
        let target = MonsterTarget {
            name: "Rakanishu",
            life: 0.65,
            rank: Rank::SuperUnique,
            corpse: false,
            unique_line: Some("Lightning Enchanted  Extra Fast"),
            additional: None,
            bar_tint: HealthTint::Normal,
            terrorized: false,
        };
        let drawn = draw_legacy_monster_health_bar(
            &mut list,
            &space,
            &assets,
            &files,
            &LegacyMonsterBarFrame {
                target,
                immunity_mask: 0b000100,
            },
        )
        .expect("monster bar drawn");
        assert_eq!(drawn.name_color, ClassicTextColor::Gold);
        assert!(!list.quads.is_empty());
    }

    #[test]
    fn tooltip_screen_clamping_and_classic_rarity_colors() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;

        assert_eq!(LegacyTooltipRarity::Normal.color(), ClassicTextColor::White);
        assert_eq!(
            LegacyTooltipRarity::EtherealOrSocketed.color(),
            ClassicTextColor::Grey
        );
        assert_eq!(LegacyTooltipRarity::Magic.color(), ClassicTextColor::Blue);
        assert_eq!(LegacyTooltipRarity::Rare.color(), ClassicTextColor::Yellow);
        assert_eq!(LegacyTooltipRarity::Set.color(), ClassicTextColor::Green);
        assert_eq!(LegacyTooltipRarity::Unique.color(), ClassicTextColor::Gold);
        assert_eq!(LegacyTooltipRarity::Crafted.color(), ClassicTextColor::Orange);

        let lines = vec![
            LegacyTooltipLine::from_rarity("Harlequin Crest", LegacyTooltipRarity::Unique),
            LegacyTooltipLine::from_rarity("Shako", LegacyTooltipRarity::Unique),
            LegacyTooltipLine::from_rarity("Defense: 141", LegacyTooltipRarity::Normal),
            LegacyTooltipLine::from_rarity("+2 to All Skills", LegacyTooltipRarity::Magic),
        ];

        // Anchor far off the top-right corner -> tooltip clamps cleanly inside 800x600.
        let mut list = DrawList::new();
        let rect = draw_legacy_tooltip(
            &mut list,
            &space,
            &assets,
            &files,
            &LegacyTooltipFrame {
                lines: &lines,
                anchor_legacy: LegacyUiRect::new(790.0, 2.0, 29.0, 29.0),
                placement: LegacyTooltipPlacement::AboveAnchor,
                use_9slice_border: false,
                font: ClassicFontId::Font16,
            },
        )
        .expect("tooltip drawn");
        assert!(rect.x >= 4.0);
        assert!(rect.y >= 4.0);
        assert!(rect.right() <= 800.0 - 4.0 + 1e-3);
        assert!(rect.bottom() <= 600.0 - 4.0 + 1e-3);
        assert!(!list.quads.is_empty());
    }

    #[test]
    fn you_died_and_drop_gold_modals_hit_testing() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;

        // You Have Died: Esc confirms continue.
        let mut list = DrawList::new();
        let died_esc = draw_legacy_you_died_modal(
            &mut list,
            &space,
            &assets,
            &files,
            &LegacyYouDiedFrame::default(),
            &LegacyOverlayInput {
                key_escape: true,
                ..Default::default()
            },
        );
        assert_eq!(died_esc.hit, Some(LegacyOverlayHit::YouDiedContinue));
        let btn = died_esc.button_rect.expect("continue button rect");

        // Clicking the CONTINUE button also emits YouDiedContinue.
        let mut list2 = DrawList::new();
        let died_click = draw_legacy_you_died_modal(
            &mut list2,
            &space,
            &assets,
            &files,
            &LegacyYouDiedFrame::default(),
            &LegacyOverlayInput {
                cursor_legacy: Some(btn.center()),
                clicked: true,
                ..Default::default()
            },
        );
        assert_eq!(died_click.hit, Some(LegacyOverlayHit::YouDiedContinue));

        // Drop Gold modal: disabled OK ignores click; enabled OK accepts click & spinner hits.
        let gold_disabled = LegacyDropGoldFrame {
            title: "Drop Gold",
            amount_text: "0",
            confirm_enabled: false,
        };
        let probe = draw_legacy_drop_gold_modal(
            &mut DrawList::new(),
            &space,
            &assets,
            &files,
            &gold_disabled,
            &LegacyOverlayInput::default(),
        );
        let click_disabled_ok = draw_legacy_drop_gold_modal(
            &mut DrawList::new(),
            &space,
            &assets,
            &files,
            &gold_disabled,
            &LegacyOverlayInput {
                cursor_legacy: Some(probe.ok_rect.center()),
                clicked: true,
                ..Default::default()
            },
        );
        assert_eq!(click_disabled_ok.hit, None);

        let gold_enabled = LegacyDropGoldFrame {
            title: "Drop Gold",
            amount_text: "5000",
            confirm_enabled: true,
        };
        let click_ok = draw_legacy_drop_gold_modal(
            &mut DrawList::new(),
            &space,
            &assets,
            &files,
            &gold_enabled,
            &LegacyOverlayInput {
                cursor_legacy: Some(probe.ok_rect.center()),
                clicked: true,
                ..Default::default()
            },
        );
        assert_eq!(click_ok.hit, Some(LegacyOverlayHit::GoldModalConfirm));

        let click_cancel = draw_legacy_drop_gold_modal(
            &mut DrawList::new(),
            &space,
            &assets,
            &files,
            &gold_enabled,
            &LegacyOverlayInput {
                cursor_legacy: Some(probe.cancel_rect.center()),
                clicked: true,
                ..Default::default()
            },
        );
        assert_eq!(click_cancel.hit, Some(LegacyOverlayHit::GoldModalCancel));

        let click_up = draw_legacy_drop_gold_modal(
            &mut DrawList::new(),
            &space,
            &assets,
            &files,
            &gold_enabled,
            &LegacyOverlayInput {
                cursor_legacy: Some(probe.spin_up_rect.center()),
                clicked: true,
                ..Default::default()
            },
        );
        assert_eq!(click_up.hit, Some(LegacyOverlayHit::GoldModalSpinUp));
    }

    #[test]
    fn ground_labels_deoverlap_and_message_log_renders() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;

        let labels = [
            LegacyGroundLabelInput {
                key: 101,
                text: "Super Healing Potion",
                color: ClassicTextColor::White,
                anchor_legacy: [400.0, 300.0],
            },
            LegacyGroundLabelInput {
                key: 102,
                text: "Ber Rune",
                color: ClassicTextColor::Orange,
                anchor_legacy: [400.0, 300.0],
            },
        ];
        let mut list = DrawList::new();
        let res = draw_legacy_ground_labels(
            &mut list,
            &space,
            &assets,
            &files,
            &labels,
            &LegacyOverlayInput::default(),
        );
        assert_eq!(res.rects.len(), 2);
        // Stacked labels at the same anchor must not overlap vertically.
        assert_eq!(res.rects[0].intersect(&res.rects[1]).h, 0.0);

        let click_ber = draw_legacy_ground_labels(
            &mut DrawList::new(),
            &space,
            &assets,
            &files,
            &labels,
            &LegacyOverlayInput {
                cursor_legacy: Some(res.rects[1].center()),
                pressed: true,
                ..Default::default()
            },
        );
        assert_eq!(
            click_ber.hit,
            Some(LegacyOverlayHit::GroundLabel {
                index: 1,
                key: 102,
            })
        );

        let log_lines = [
            LegacyMessageLine::new("Diablo walks the Earth.", ClassicTextColor::Gold),
            LegacyMessageLine::new("Welcome to Sanctuary.", ClassicTextColor::White),
        ];
        let mut log_list = DrawList::new();
        let bounds = draw_legacy_message_log(
            &mut log_list,
            &space,
            &assets,
            &files,
            &LegacyMessageLogFrame {
                lines: &log_lines,
                expanded: true,
                max_collapsed_lines: 6,
            },
        )
        .expect("message log bounds");
        assert!(bounds.x >= 0.0 && bounds.y >= 0.0);
        assert!(!log_list.quads.is_empty());
    }

    #[test]
    fn npc_speech_scrolls_and_pause_menu_blocks_underlying_dialog() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;

        let speech = LegacyNpcSpeechFrame {
            speaker: Some("Deckard Cain"),
            text: "Stay awhile and listen. The dark wanderer passed through this camp not long ago.",
            scroll_px: 0.0,
        };
        let mut list = DrawList::new();
        let start = draw_legacy_npc_speech(
            &mut list,
            &space,
            &assets,
            &files,
            &speech,
            &LegacyOverlayInput::default(),
        );
        let speech_rect = start.box_rect.expect("speech box drawn");
        assert!(!start.finished);
        assert!(start.total_content_h > 0.0);

        // Clicking inside speech box emits NpcSpeechDismiss.
        let clicked = draw_legacy_npc_speech(
            &mut DrawList::new(),
            &space,
            &assets,
            &files,
            &speech,
            &LegacyOverlayInput {
                cursor_legacy: Some(speech_rect.center()),
                pressed: true,
                ..Default::default()
            },
        );
        assert_eq!(clicked.hit, Some(LegacyOverlayHit::NpcSpeechDismiss));

        // Scrolling past total_content_h marks speech finished.
        let done = draw_legacy_npc_speech(
            &mut DrawList::new(),
            &space,
            &assets,
            &files,
            &LegacyNpcSpeechFrame {
                scroll_px: start.total_content_h + 10.0,
                ..speech
            },
            &LegacyOverlayInput::default(),
        );
        assert!(done.finished);

        // Unified draw_legacy_overlay: open Pause menu blocks NPC dialog clicks underneath.
        let npc_rows = [LegacyNpcDialogRow {
            text: "talk",
            enabled: true,
        }];
        let npc_probe = draw_legacy_npc_dialog(
            &mut DrawList::new(),
            &space,
            &assets,
            &files,
            &LegacyNpcDialogFrame {
                title: Some("Akara"),
                rows: &npc_rows,
                anchor_legacy: Some([400.0, 200.0]),
            },
            &LegacyOverlayInput::default(),
        );
        let row_center = npc_probe.row_rects[0].center();
        let out = draw_legacy_overlay(
            &mut DrawList::new(),
            &space,
            &assets,
            &files,
            &LegacyOverlayFrame {
                npc_dialog: Some(LegacyNpcDialogFrame {
                    title: Some("Akara"),
                    rows: &npc_rows,
                    anchor_legacy: Some([400.0, 200.0]),
                }),
                menu: Some(LegacyMenuOverlay::Pause(LegacyPauseMenuFrame::default())),
                ..Default::default()
            },
            &LegacyOverlayInput {
                cursor_legacy: Some(row_center),
                pressed: true,
                clicked: true,
                ..Default::default()
            },
        );
        assert!(
            !out.hits
                .iter()
                .any(|h| matches!(h, LegacyOverlayHit::NpcDialogRow { .. })),
            "pause menu must block clicks on underlying NPC dialog"
        );
    }

    #[test]
    #[ignore = "reads installed D2R CASC assets (boxpieces.dc6, pentspin.dc6, optbar/optskull, classic fonts)"]
    fn installed_casc_overlay_sprites_and_fonts_load_cleanly() {
        let _ = d2r_assets::gamefiles::init_from_env();
        let files = crate::assets::GameReader::new().expect("installed CASC reader");
        let assets = LegacyUiAssets::new();

        let boxpieces = assets
            .sprite(&files, paths::BOX_PIECES)
            .expect("boxpieces.dc6 loads from CASC");
        assert_eq!(boxpieces.frame_count(), 22);

        let pentspin = assets
            .sprite(&files, paths::PENT_SPIN)
            .expect("pentspin.dc6 loads from CASC");
        assert_eq!(pentspin.frame_count(), PENTAGRAM_FRAMES);

        let optbar = assets
            .sprite(&files, paths::OPT_BAR)
            .expect("optbar.dc6 loads from CASC");
        assert!(optbar.frame_count() >= 1);

        let optbarc = assets
            .sprite(&files, paths::OPT_BAR_C)
            .expect("optbarc.dc6 loads from CASC");
        assert!(optbarc.frame_count() >= 1);

        let optskull = assets
            .sprite(&files, paths::OPT_SKULL)
            .expect("optskull.dc6 loads from CASC");
        assert!(optskull.frame_count() >= 1);

        let dialog_bg = assets
            .sprite(&files, paths::DIALOG_BACKGROUND)
            .expect("dialogbackground.dc6 loads from CASC");
        assert!(dialog_bg.frame_count() >= 1);

        assert!(assets.font(&files, ClassicFontId::Font16).is_some());
        assert!(assets.font(&files, ClassicFontId::Font24).is_some());
        assert!(assets.font(&files, ClassicFontId::Font30).is_some());
        assert!(assets.font(&files, ClassicFontId::FontInGameChat).is_some());

        // Exercise full draw pipeline against live CASC assets and verify nearest-neighbor quads.
        let space = space_800();
        let mut list = DrawList::new();
        let npc_rows = [
            LegacyNpcDialogRow {
                text: "talk",
                enabled: true,
            },
            LegacyNpcDialogRow {
                text: "trade",
                enabled: true,
            },
            LegacyNpcDialogRow {
                text: "cancel",
                enabled: true,
            },
        ];
        let out = draw_legacy_overlay(
            &mut list,
            &space,
            &assets,
            &files,
            &LegacyOverlayFrame {
                npc_dialog: Some(LegacyNpcDialogFrame {
                    title: Some("Akara"),
                    rows: &npc_rows,
                    anchor_legacy: Some([400.0, 300.0]),
                }),
                menu: Some(LegacyMenuOverlay::Pause(LegacyPauseMenuFrame::default())),
                ..Default::default()
            },
            &LegacyOverlayInput {
                time_sec: 0.35,
                ..Default::default()
            },
        );
        assert!(out.menu_focus.is_some());
        assert!(
            list.quads.iter().any(|q| q.tex.is_nearest()),
            "classic overlay must emit Tex::SheetNearest quads"
        );
    }
}
