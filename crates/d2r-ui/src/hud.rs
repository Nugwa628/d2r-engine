//! ui HUD parts drawn while no panel is open (and under an open one).
//!
//! Show Clock (Gameplay page, root 2026-11-22 09:40): the local system time in the game's HUD warnings panel.
//! - SOURCE `hudwarningshd.json`: `HUDWarningsPanel` anchor {1, 0}, rect {-40, 12}; first child
//!   `BatteryInfoTextWrapper` (LayoutItemWidget, marginRight 12, marginTop 12, minHeight 50) holding the TextBoxWidget
//!   `BatteryInfoText` (style pointSize `$MediumFontSize`, `$FontColorGoldYellow`, top / right, kerning 0.9).
//! - SOURCE ui.json `HUDWarningsShowClockFormat` = "%I:%M %p" (a strftime format, read at run time).
//! - Second child `InfoTextWrapper` (marginRight 12, marginTop -12, marginBottom 12, minHeight 50) holding `InfoText`
//!   (the same style; the automap game, difficulty and area lines).
//! - HYPOTHESIS: the wrappers stack top-down (marginTop + minHeight + marginBottom, an empty box keeps its minHeight),
//!   `BatteryInfoText` stays empty on PC and the clock is the first line of `InfoText`: the box top is then 74 layout
//!   units (37 px at 1080), and the retail captures of 2026-12-10 show the clock glyphs at 40..51 px, right edge
//!   1891 px. Drawn in `BatteryInfoText` (24 units) the clock stood about 25 px too high. Which box the game fills is
//!   not traced.
//! - Lines below the clock (the automap info) step by the wrapper's minHeight (HYPOTHESIS, no retail capture).
//! - The text follows the active profile, so Large Font Mode changes its size like the game's `$MediumFontSize`.
use crate::assets::{Assets, Face, UiMode};
use crate::draw::Rect;
use crate::jsonc;
use crate::style::{self, style_of};
use crate::text::{HAlign, Style, VAlign};
use crate::ui::Ui;
use serde_json::Value;

pub const HUD_WARNINGS: &str = "hudwarningshd.json";
pub const HUD_WARNINGS_CLASSIC: &str = "hudwarnings.json";
pub const HUD_PANEL_CLASSIC: &str = "hudpanel.json";
pub const CLOCK_FORMAT_KEY: &str = "HUDWarningsShowClockFormat";

pub fn warnings_layout_for(mode: UiMode) -> &'static str {
    match mode {
        UiMode::Hd => HUD_WARNINGS,
        UiMode::Classic { .. } => HUD_WARNINGS_CLASSIC,
    }
}

pub fn hud_panel_for(mode: UiMode) -> &'static str {
    match mode {
        UiMode::Hd => crate::playtest_hud::HUD_PANEL,
        UiMode::Classic { .. } => HUD_PANEL_CLASSIC,
    }
}

pub fn classic_skill_icon_sheet(assets: &Assets, mode: UiMode, class_index: usize) -> Option<String> {
    let list = assets.var_for(mode, "SkillIconFilenames");
    list.as_array()?.get(class_index)?.as_str().map(str::to_string)
}

pub(crate) fn classic_font_points(font_type: Option<&str>) -> f32 {
    match font_type.map(str::trim) {
        Some("6pt") => 5.0,
        Some("8pt") => 6.0,
        Some("10pt") | Some("10ptF") => 7.5,
        Some("12pt") | Some("12ptF") => 9.0,
        Some("16pt") | Some("16ptF") => 11.5,
        Some("24pt") => 17.0,
        Some("30pt") => 21.0,
        Some("42pt") => 29.0,
        _ => 8.5,
    }
}

pub(crate) fn text_style_in_mode(style_val: &Value, font_type: Option<&str>, mode: UiMode) -> Style {
    let mut style = style_of(style_val);
    if mode.is_classic() {
        let font_type = font_type.map(str::trim).filter(|s| !s.is_empty());
        if style_val.get("pointSize").is_none() {
            style.size = classic_font_points(font_type);
        } else if font_type.is_none() {
            style.size *= mode.layout_height() / crate::ui::LAYOUT_HEIGHT;
        }
    }
    style
}

pub(crate) fn widget_text_style(fields: &Value, mode: UiMode) -> Style {
    let style_val = fields.get("style").unwrap_or(&Value::Null);
    text_style_in_mode(style_val, fields.get("fontType").and_then(Value::as_str), mode)
}

/// Local wall-clock time (hour 0-23, minute).
pub fn local_hm() -> (u32, u32) {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct SystemTime {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            ms: u16,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetLocalTime(st: *mut SystemTime);
        }
        let mut st = SystemTime::default();
        // SAFETY: GetLocalTime fills the caller's SYSTEMTIME and has no other effect.
        unsafe { GetLocalTime(&mut st) };
        (st.hour as u32, st.minute as u32)
    }
    #[cfg(not(windows))]
    {
        // HOST POLICY: UTC where no local time call is wired
        let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        (((s / 3600) % 24) as u32, ((s / 60) % 60) as u32)
    }
}

/// The strftime subset the game's format uses: %I (12-hour, 01-12), %H, %M, %p (AM / PM), %%. Other codes are copied.
pub fn format_time(fmt: &str, hour: u32, minute: u32) -> String {
    let mut out = String::new();
    let mut it = fmt.chars();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('I') => out.push_str(&format!("{:02}", (hour + 11) % 12 + 1)),
            Some('H') => out.push_str(&format!("{hour:02}")),
            Some('M') => out.push_str(&format!("{minute:02}")),
            Some('p') => out.push_str(if hour < 12 { "AM" } else { "PM" }),
            Some('%') => out.push('%'),
            Some(o) => {
                out.push('%');
                out.push(o);
            }
            None => out.push('%'),
        }
    }
    out
}

/// The top-right text stack of `hudwarningshd.json` (layout units): the panel anchor, the right edge, the top of
/// `InfoText` and the line pitch (module notes).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InfoStack {
    pub anchor: [f32; 2],
    pub right: f32,
    pub top: f32,
    pub pitch: f32,
}

pub fn info_stack(ui: &Ui) -> InfoStack {
    let lay = ui.assets.layout(warnings_layout_for(ui.mode));
    let profile = ui.assets.profile_for(ui.mode);
    let field = |name: &str| jsonc::fields(&lay, profile, name).unwrap_or(Value::Null);
    let (panel, battery, info) = (field("HUDWarnings"), field("BatteryInfoTextWrapper"), field("InfoTextWrapper"));
    let n = |v: &Value, k: &str| jsonc::num(v.get(k)).unwrap_or(0.);
    let anchor = panel.get("anchor").map_or([1., 0.], |a| [n(a, "x"), n(a, "y")]);
    let rect = panel.get("rect").map_or([0., 0.], |r| [n(r, "x"), n(r, "y")]);
    let battery_height = n(&battery, "marginTop") + n(&battery, "minHeight") + n(&battery, "marginBottom");
    let pitch = if ui.mode.is_classic() {
        n(&battery, "minHeight").max(14.)
    } else {
        n(&info, "minHeight").max(40.)
    };
    InfoStack {
        anchor,
        right: rect[0] - n(&info, "marginRight"),
        top: rect[1] + battery_height + n(&info, "marginTop"),
        pitch,
    }
}

/// Draws one right-aligned top-right HUD info line (`line_index = 0` for the clock, `1` for the automap area name
/// below the clock, etc.) in the installed `InfoText` place and style (module notes).
pub fn top_right_line(ui: &mut Ui, line_index: usize, text: &str) {
    let stack = info_stack(ui);
    let lay = ui.assets.layout(warnings_layout_for(ui.mode));
    let boxf = jsonc::fields(&lay, ui.assets.profile_for(ui.mode), "InfoText").unwrap_or(Value::Null);
    let o = ui.anchored(stack.anchor, [stack.right, stack.top + (line_index as f32) * stack.pitch]);
    let style = widget_text_style(&boxf, ui.mode);
    let h = ui.px(stack.pitch);
    let vp = ui.viewport();
    ui.text(text, &style, Rect::new(vp.x, o[1], (o[0] - vp.x).max(0.), h));
}

/// The place of top-right info line `line_index` for HUD layers anchored to the automap info block: the top-left corner is
/// the right end of the lines (right-aligned text ends there) and the height one line pitch.
pub fn top_right_line_rect(ui: &Ui, line_index: usize) -> Rect {
    let stack = info_stack(ui);
    let o = ui.anchored(stack.anchor, [stack.right, stack.top + (line_index as f32) * stack.pitch]);
    Rect::new(o[0], o[1], 0., ui.px(stack.pitch))
}

/// Draws the clock text at the game's place (see the module notes).
pub fn clock(ui: &mut Ui, text: &str) {
    top_right_line(ui, 0, text);
}

/// Formats the `/fps` top-left readout lines (`FPS: <N>` and `Ping: <N>`).
pub fn fps_ping_lines(fps: f32, ping_ms: Option<u32>) -> [String; 2] {
    let fps_int = if fps.is_finite() && fps > 0.0 { fps.round() as u32 } else { 0 };
    let ping = match ping_ms {
        Some(ms) => format!("Ping: {ms}"),
        None => "Ping: --".to_string(),
    };
    [format!("FPS: {fps_int}"), ping]
}

/// Draws the `/fps` clean top-left corner overlay (`FPS: <N>` over `Ping: <N>`).
pub fn fps_ping_overlay(ui: &mut Ui<'_>, fps: f32, ping_ms: Option<u32>) {
    let (pt, pad, pitch_u, shadow_off) = if ui.mode.is_classic() {
        (9.0, 8.0, 14.0, [1., 1.])
    } else {
        (26.0, 24.0, 44.0, [2., 2.])
    };
    let mut style = Style::new(Face::BlizzardGlobal, pt, style::WHITE);
    style.h = HAlign::Left;
    style.v = VAlign::Top;
    style.shadow = Some(([0., 0., 0., 200. / 255.], shadow_off));
    let vp = ui.viewport();
    let x = vp.x + ui.px(pad);
    let y0 = vp.y + ui.px(pad);
    let pitch = ui.px(pitch_u);
    let w = (vp.right() - x).max(0.);
    let h = pitch;
    for (idx, line) in fps_ping_lines(fps, ping_ms).iter().enumerate() {
        ui.text(line, &style, Rect::new(x, y0 + (idx as f32) * pitch, w, h));
    }
}

/// How far below `BatteryInfoText` the stack starts: the installed `BatteryInfoTextWrapper` minHeight 50 plus its
/// marginBottom 12 and the `InfoTextWrapper` marginTop -12 (`info_stack`, checked against the installed layout).
pub const INFO_TEXT_SHIFT: f32 = 50.;

/// Dynamic vertical layout offset (under `HUDWarningsPanel`) for `duroicon.sprite` beneath `top_right_lines`
/// active top-right HUD info lines (0 = clear top-right, 1 = clock OR automap level name, 2+ = stacked lines).
pub fn durability_top_offset(top_right_lines: usize) -> f32 {
    let shift = if top_right_lines == 0 { 0. } else { INFO_TEXT_SHIFT };
    24.0 + shift + (top_right_lines as f32) * 56.0
}

/// When `Automap Size = Mini Map Right` (`Layout::Right`, occupying `y = 78..798` in 2160p
/// layout units at the upper-right corner), offset `duroicon.sprite` cleanly below the minimap box so it never
/// overlaps the corner map.
pub fn durability_top_offset_with_minimap(top_right_lines: usize, right_minimap_open: bool) -> f32 {
    let base = durability_top_offset(top_right_lines);
    if right_minimap_open {
        base.max(820.0)
    } else {
        base
    }
}

pub fn durability_top_offset_in_mode(mode: UiMode, top_right_lines: usize, right_minimap_open: bool) -> f32 {
    let hd = durability_top_offset_with_minimap(top_right_lines, right_minimap_open);
    if mode.is_classic() {
        hd * (mode.layout_height() / crate::ui::LAYOUT_HEIGHT)
    } else {
        hd
    }
}

/// Original D2R paperdoll durability warning sprite (`data/hd/global/ui/panel/duroicon.sprite`, 33 frames = 3 bands x 11 parts).
pub const DURABILITY_SPRITE: &str = "panel/duroicon";

/// Damage band of one worn equipment piece in `panel/duroicon.sprite` (11 frames per band).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DurabilityBand {
    /// Grey (undamaged / above warning threshold).
    Undamaged = 0,
    /// Yellow/gold (low durability, `>= mediumDamageFraction` damaged).
    Damaged = 1,
    /// Red (0 durability / broken).
    Broken = 2,
}

/// Body-part frame offset (0..=10) inside each band of `panel/duroicon.sprite` (measured on installed `duroicon.sprite`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DurabilityPart {
    Gloves = 0,
    Head = 1,
    Belt = 2,
    Feet = 3,
    Torso = 4,
    LeftArmShield = 5,
    RightArmWeapon = 6,
    RightArmShield = 7,
    LeftArmWeapon = 8,
    LeftArmQuiver = 9,
    RightArmQuiver = 10,
}

/// Frame index `0..33` in `panel/duroicon.sprite` for `(part, band)`.
pub fn durability_frame(part: DurabilityPart, band: DurabilityBand) -> u32 {
    (band as u32) * 11 + (part as u32)
}

/// Classifies one equipped item's durability state into a [`DurabilityBand`].
///
/// Indestructible items always stay `Undamaged`. Otherwise:
/// - `Broken` (red) when `broken_flag` is set, `current <= 0`, or damaged fraction `>= high_frac`.
/// - `Damaged` (yellow) when remaining durability is at or below 25% (`damaged >= medium_frac.min(0.75)`).
/// - `Undamaged` (grey) otherwise, or when `max <= 0`.
pub fn durability_band(
    current: i64,
    max: i64,
    broken_flag: bool,
    indestructible: bool,
    medium_frac: f32,
    high_frac: f32,
) -> DurabilityBand {
    if indestructible {
        return DurabilityBand::Undamaged;
    }
    if broken_flag {
        return DurabilityBand::Broken;
    }
    if max <= 0 {
        return DurabilityBand::Undamaged;
    }
    let warn_frac = f64::from(medium_frac.min(0.75));
    let high_frac = f64::from(high_frac);
    let damaged = (max - current).max(0) as f64 / max as f64;
    if current <= 0 || damaged >= high_frac {
        DurabilityBand::Broken
    } else if damaged >= warn_frac {
        DurabilityBand::Damaged
    } else {
        DurabilityBand::Undamaged
    }
}

/// Clean horizontal sub-rect `[x0, x1]` (in sprite pixels) inside a `frame_w`-wide frame of `panel/duroicon.sprite`.
///
/// The installed `duroicon.sprite` (`236x268`, 33 frames, stride `236`, zero gutter) has slight neighbor-frame bleed
/// at two borders: `RightArmWeapon` (`f6/f17/f28`, sword at `x=0..63`) carries a 7 px right-edge sliver of the
/// adjacent `RightArmShield` (`x=229..235`), and `LeftArmQuiver` (`f9/f20/f31`, quiver at `x=190..233`) carries a
/// 6 px left-edge shadow of `LeftArmWeapon` (`x=0..5`). Clipping to the part's own horizontal span keeps every
/// pixel of the part intact while eliminating neighbor bleed.
pub fn durability_part_x_clip(part: DurabilityPart, frame_w: f32) -> [f32; 2] {
    match part {
        DurabilityPart::RightArmWeapon => [0.0, 220.0_f32.min(frame_w)],
        DurabilityPart::LeftArmQuiver => [10.0_f32.min(frame_w), frame_w],
        _ => [0.0, frame_w],
    }
}

/// Reads `(mediumDamageFraction, highDamageFraction)` from `hudwarningshd.json` `DurabilityWarning` (defaults `0.75`, `1.0`).
pub fn durability_thresholds(ui: &Ui<'_>) -> (f32, f32) {
    let lay = ui.assets.layout(warnings_layout_for(ui.mode));
    let warn = jsonc::fields(&lay, ui.assets.profile_for(ui.mode), "DurabilityWarning").unwrap_or(Value::Null);
    let med = jsonc::num(warn.get("mediumDamageFraction")).unwrap_or(0.75);
    let high = jsonc::num(warn.get("highDamageFraction")).unwrap_or(1.0);
    (med, high)
}

/// Draws the retail `DurabilityWidget` paperdoll from `panel/duroicon.sprite` under `HUDWarningsPanel` (top-right)
/// whenever at least one worn piece is `Damaged` (yellow) or `Broken` (red). Returns the drawn rect or `None`.
pub fn durability_warning(ui: &mut Ui<'_>, parts: &[(DurabilityPart, DurabilityBand)], top_offset_layout: f32) -> Option<Rect> {
    if !parts.iter().any(|&(_, band)| matches!(band, DurabilityBand::Damaged | DurabilityBand::Broken)) {
        return None;
    }
    let sheet = ui.sheet(DURABILITY_SPRITE)?;
    let lay = ui.assets.layout(warnings_layout_for(ui.mode));
    let profile = ui.assets.profile_for(ui.mode);
    let panel = jsonc::fields(&lay, profile, "HUDWarnings").unwrap_or(Value::Null);
    let warn = jsonc::fields(&lay, profile, "DurabilityWarning").unwrap_or(Value::Null);
    let n = |v: &Value, k: &str| jsonc::num(v.get(k)).unwrap_or(0.);
    let anchor = panel.get("anchor").map_or([1., 0.], |a| [n(a, "x"), n(a, "y")]);
    let default_rect = if ui.mode.is_classic() { [-12., 4.] } else { [-40., 12.] };
    let rect = panel.get("rect").map_or(default_rect, |r| [n(r, "x"), n(r, "y")]);
    let alpha_undamaged = jsonc::num(warn.get("undamagedAlpha")).unwrap_or(1.0);
    let alpha_damaged = jsonc::num(warn.get("damagedAlpha")).unwrap_or(1.0);
    let (fw_u, fh_u) = sheet.frame_size(0);
    let fw = fw_u as f32;
    let fh = fh_u as f32;
    let w_px = ui.px(fw);
    let h_px = ui.px(fh);
    let vp = ui.viewport();
    let o = ui.anchored(anchor, [rect[0] - fw, rect[1] + top_offset_layout]);
    let dst = Rect::new(
        o[0].clamp(vp.x, (vp.right() - w_px).max(vp.x)),
        o[1].clamp(vp.y, (vp.bottom() - h_px).max(vp.y)),
        w_px,
        h_px,
    );
    for &(part, band) in parts {
        let frame = durability_frame(part, band);
        if frame < sheet.frames {
            let alpha = match band {
                DurabilityBand::Undamaged => alpha_undamaged,
                DurabilityBand::Damaged | DurabilityBand::Broken => alpha_damaged,
            };
            let (pfw, pfh) = sheet.frame_size(frame);
            let [x0, x1] = if ui.mode.is_classic() {
                [0.0, pfw as f32]
            } else {
                durability_part_x_clip(part, pfw as f32)
            };
            let sw = (x1 - x0).max(0.0);
            if sw > 0.0 {
                let scale_x = if pfw > 0 { dst.w / pfw as f32 } else { 1.0 };
                let sub_dst = Rect::new(dst.x + x0 * scale_x, dst.y, sw * scale_x, dst.h);
                ui.image_part(&sheet, frame, [x0, 0.0, sw, pfh as f32], sub_dst, [1., 1., 1., alpha]);
            }
        }
    }
    Some(dst)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_games_format_gives_twelve_hour_time() {
        let f = "%I:%M %p";
        assert_eq!(format_time(f, 0, 5), "12:05 AM");
        assert_eq!(format_time(f, 9, 30), "09:30 AM");
        assert_eq!(format_time(f, 12, 0), "12:00 PM");
        assert_eq!(format_time(f, 23, 59), "11:59 PM");
        assert_eq!(format_time("%H:%M %%", 7, 3), "07:03 %");
    }

    /// The clock at 1920 x 1080 on the CPU raster against the retail captures of 2026-12-10 (2000 x 1125, scaled to
    /// 1080 lines): glyphs of "10:37 PM" at x 1820..1891, y 40..51 (module notes).
    #[test]
    fn installed_clock_sits_in_the_info_text_box_like_the_retail_capture() {
        use crate::{assets::{Assets, GameReader}, text::Fonts, ui::{Input, UiState}};
        let reader = GameReader::new().expect("installed game files (D2R_GAME_FILES)");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut st = UiState::default();
        let input = Input { cursor: [-1., -1.], ..Default::default() };
        let (w, h) = (1920u32, 1080u32);
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
        let stack = info_stack(&ui);
        assert_eq!(stack, InfoStack { anchor: [1., 0.], right: -52., top: 74., pitch: 50. });
        let lay = ui.assets.layout(HUD_WARNINGS);
        let battery = jsonc::fields(&lay, &ui.assets.profile, "BatteryInfoTextWrapper").unwrap();
        let battery_top = 12. + jsonc::num(battery.get("marginTop")).unwrap();
        assert_eq!(stack.top - battery_top, INFO_TEXT_SHIFT);
        clock(&mut ui, &format_time("%I:%M %p", 22, 37));
        let (list, _, _) = ui.finish();
        let mut px = [0u8, 0, 0, 255].repeat((w * h) as usize);
        crate::draw::raster(&list, &fonts.atlas, &mut px, w, h);
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for y in 0..120 {
            for x in 1600..w {
                let p = &px[((y * w + x) * 4) as usize..][..3];
                if u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) > 300 {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                }
            }
        }
        let near = |got: u32, want: f32, tol: f32| (got as f32 - want).abs() <= tol;
        assert!(near(x1, 1891., 2.) && near(y0, 40., 2.) && near(y1, 51., 2.) && near(x0, 1820., 3.), "clock glyphs {:?}", (x0, y0, x1, y1));
    }

    #[test]
    fn the_info_line_place_sits_at_the_right_end_of_the_clock_line_and_steps_by_the_pitch() {
        use crate::{assets::{Assets, GameReader}, text::Fonts, ui::{Input, UiState}};
        let reader = GameReader::new().expect("installed game files (D2R_GAME_FILES)");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut st = UiState::default();
        let input = Input { cursor: [-1., -1.], ..Default::default() };
        let ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
        let (clock_line, next) = (top_right_line_rect(&ui, 0), top_right_line_rect(&ui, 2));
        assert_eq!(clock_line.w, 0., "the corner is a point: right-aligned text ends at it");
        assert!((1840.0..1920.).contains(&clock_line.x), "the clock text ends inside the info text's right margin: {clock_line:?}");
        assert!(clock_line.y > 0. && clock_line.h > 0.);
        assert_eq!((next.x, next.y - clock_line.y), (clock_line.x, 2. * clock_line.h), "later lines step down by one pitch");
    }

    #[test]
    fn fps_ping_lines_format_integer_fps_and_ping() {
        assert_eq!(fps_ping_lines(120.6, Some(94)), ["FPS: 121", "Ping: 94"]);
        assert_eq!(fps_ping_lines(0.0, None), ["FPS: 0", "Ping: --"]);
        assert_eq!(fps_ping_lines(f32::NAN, Some(0)), ["FPS: 0", "Ping: 0"]);
    }

    #[test]
    fn durability_sprite_frame_mapping_matches_duroicon() {
        assert_eq!(durability_frame(DurabilityPart::Gloves, DurabilityBand::Undamaged), 0);
        assert_eq!(durability_frame(DurabilityPart::Head, DurabilityBand::Damaged), 12);
        assert_eq!(durability_frame(DurabilityPart::Torso, DurabilityBand::Broken), 26);
        assert_eq!(durability_frame(DurabilityPart::RightArmWeapon, DurabilityBand::Broken), 28);
        assert_eq!(durability_frame(DurabilityPart::LeftArmShield, DurabilityBand::Damaged), 16);
        assert_eq!(durability_frame(DurabilityPart::RightArmQuiver, DurabilityBand::Broken), 32);
        assert_eq!(durability_part_x_clip(DurabilityPart::RightArmWeapon, 236.0), [0.0, 220.0]);
        assert_eq!(durability_part_x_clip(DurabilityPart::LeftArmQuiver, 236.0), [10.0, 236.0]);
        assert_eq!(durability_part_x_clip(DurabilityPart::Torso, 236.0), [0.0, 236.0]);
        assert_eq!(durability_top_offset(0), 24.0);
        assert_eq!(durability_top_offset(1), 130.0);
        assert_eq!(durability_top_offset(2), 186.0);
        assert_eq!(durability_top_offset_with_minimap(2, false), 186.0);
        assert_eq!(durability_top_offset_with_minimap(2, true), 820.0);
    }

    #[test]
    fn durability_band_thresholds_exclude_indestructible_and_flag_low_and_broken() {
        // <= 25% remaining triggers yellow (Damaged), > 25% stays grey (Undamaged), 0 triggers red (Broken).
        assert_eq!(durability_band(20, 20, false, false, 0.8, 1.0), DurabilityBand::Undamaged);
        assert_eq!(durability_band(6, 20, false, false, 0.8, 1.0), DurabilityBand::Undamaged);
        assert_eq!(durability_band(5, 20, false, false, 0.8, 1.0), DurabilityBand::Damaged);
        assert_eq!(durability_band(1, 20, false, false, 0.8, 1.0), DurabilityBand::Damaged);
        assert_eq!(durability_band(0, 20, false, false, 0.8, 1.0), DurabilityBand::Broken);
        assert_eq!(durability_band(10, 20, true, false, 0.8, 1.0), DurabilityBand::Broken);
        // Exact 25% boundary across common maxima.
        assert_eq!(durability_band(25, 100, false, false, 0.8, 1.0), DurabilityBand::Damaged);
        assert_eq!(durability_band(26, 100, false, false, 0.8, 1.0), DurabilityBand::Undamaged);
        assert_eq!(durability_band(1, 4, false, false, 0.8, 1.0), DurabilityBand::Damaged);
        assert_eq!(durability_band(2, 4, false, false, 0.8, 1.0), DurabilityBand::Undamaged);
        // Indestructible items never trigger yellow or red warnings, even with 0 durability or broken bit set.
        assert_eq!(durability_band(0, 20, false, true, 0.8, 1.0), DurabilityBand::Undamaged);
        assert_eq!(durability_band(0, 20, true, true, 0.8, 1.0), DurabilityBand::Undamaged);
        assert_eq!(durability_band(1, 20, false, true, 0.8, 1.0), DurabilityBand::Undamaged);
        // Items without durability (max == 0) stay Undamaged.
        assert_eq!(durability_band(0, 0, false, false, 0.8, 1.0), DurabilityBand::Undamaged);
    }

    #[test]
    fn durability_top_offset_clears_info_lines_and_right_minimap() {
        // InfoText starts at y=74 (12 + 50 + 12) with 50 layout-unit pitch; duroicon top is 12 + offset.
        for lines in 0..=6 {
            let offset = durability_top_offset(lines);
            let icon_top = 12.0 + offset;
            let info_bottom = if lines == 0 { 0.0 } else { 74.0 + (lines as f32) * 50.0 };
            assert!(icon_top > info_bottom, "lines={lines}: icon_top={icon_top} must clear info_bottom={info_bottom}");
            // Right minimap occupies y = 78..798 in 2160p layout units.
            let with_map = durability_top_offset_with_minimap(lines, true);
            assert!(12.0 + with_map > 798.0, "lines={lines}: icon must clear right minimap bottom 798");
            assert!(12.0 + with_map > info_bottom, "lines={lines}: icon must clear info_bottom with minimap open");
        }
    }

    #[test]
    fn duroicon_sprite_all_33_frames_nonempty_and_band_symmetric() {
        let mut casc = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let bytes = casc.read_raw("data/hd/global/ui/panel/duroicon.sprite").expect("duroicon.sprite");
        let (hdr, rgba) = d2r_assets::sprite::strip_rgba(&bytes).expect("decode duroicon.sprite");
        assert_eq!((hdr.frame_width, hdr.height, hdr.frames, hdr.stride()), (236, 268, 33, 236));
        let all_parts = [
            DurabilityPart::Gloves,
            DurabilityPart::Head,
            DurabilityPart::Belt,
            DurabilityPart::Feet,
            DurabilityPart::Torso,
            DurabilityPart::LeftArmShield,
            DurabilityPart::RightArmWeapon,
            DurabilityPart::RightArmShield,
            DurabilityPart::LeftArmWeapon,
            DurabilityPart::LeftArmQuiver,
            DurabilityPart::RightArmQuiver,
        ];
        let count_opaque = |frame: u32, x0: u32, x1: u32| -> usize {
            let sw = hdr.strip_width as usize;
            let fx = (frame * hdr.stride()) as usize;
            let mut n = 0usize;
            for y in 0..hdr.height as usize {
                for x in x0 as usize..x1 as usize {
                    if rgba[(y * sw + fx + x) * 4 + 3] > 0 {
                        n += 1;
                    }
                }
            }
            n
        };
        for part in all_parts {
            let [cx0, cx1] = durability_part_x_clip(part, hdr.frame_width as f32);
            let c0 = count_opaque(durability_frame(part, DurabilityBand::Undamaged), cx0 as u32, cx1 as u32);
            let c1 = count_opaque(durability_frame(part, DurabilityBand::Damaged), cx0 as u32, cx1 as u32);
            let c2 = count_opaque(durability_frame(part, DurabilityBand::Broken), cx0 as u32, cx1 as u32);
            assert!(c0 > 1000, "{part:?} frame must be non-empty (got {c0})");
            assert_eq!((c0, c1, c2), (c0, c0, c0), "{part:?} pixel footprint must match across all 3 color bands");
        }
    }

    #[test]
    fn classic_hud_warnings_and_skill_icons_resolve_in_classic_viewport() {
        use crate::{
            assets::{Assets, GameReader, UiMode},
            text::Fonts,
            ui::{Input, UiState},
        };
        let reader = GameReader::new().expect("installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let classic = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);

        assert_eq!(hud_panel_for(UiMode::Hd), crate::playtest_hud::HUD_PANEL);
        assert_eq!(hud_panel_for(classic), HUD_PANEL_CLASSIC);
        assert_eq!(warnings_layout_for(UiMode::Hd), HUD_WARNINGS);
        assert_eq!(warnings_layout_for(classic), HUD_WARNINGS_CLASSIC);
        assert_eq!(classic_skill_icon_sheet(&assets, classic, 0).as_deref(), Some("SPELLS/AmSkillicon"));
        assert_eq!(classic_skill_icon_sheet(&assets, classic, 7).as_deref(), Some("SPELLS/WaSkillicon"));
        assert_eq!(classic_skill_icon_sheet(&assets, classic, 8).as_deref(), Some("SPELLS/Skillicon"));

        let mut fonts = Fonts::new(&assets).unwrap();
        let mut st = UiState::default();
        let input = Input { cursor: [-1., -1.], ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080).with_mode(classic);
        let stack = info_stack(&ui);
        assert_eq!(stack, InfoStack { anchor: [1., 0.], right: -16., top: 24., pitch: 16. });

        let line0 = top_right_line_rect(&ui, 0);
        let scale = 1.8f32;
        assert!((line0.x - (240. + 1440. - 16. * scale)).abs() < 1e-3, "{line0:?}");
        assert!((line0.y - 24. * scale).abs() < 1e-3, "{line0:?}");

        clock(&mut ui, "10:37 PM");
        let duro = durability_warning(
            &mut ui,
            &[(DurabilityPart::Head, DurabilityBand::Damaged), (DurabilityPart::Torso, DurabilityBand::Broken)],
            24.,
        )
        .expect("classic durability paperdoll");
        assert!((duro.w - 48. * scale).abs() < 1e-3 && (duro.h - 64. * scale).abs() < 1e-3, "{duro:?}");
        assert!(duro.x >= 240. && duro.right() <= 1680., "{duro:?}");
        let (list, _, _) = ui.finish();
        assert!(list.quads.iter().any(|q| matches!(q.tex, crate::draw::Tex::Glyphs)));
        let duro_quads: Vec<_> = list
            .quads
            .iter()
            .filter(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name.ends_with("/duroicon.dc6")))
            .collect();
        assert_eq!(duro_quads.len(), 2);
        assert_eq!((duro_quads[0].src[2], duro_quads[0].src[3]), (48., 64.));
    }

    #[test]
    fn durability_top_offset_in_mode_scales_classic_and_preserves_hd() {
        let mode_800 = UiMode::classic(Rect::new(240., 0., 1440., 1080.), [800., 600.]);
        let mode_640 = UiMode::classic(Rect::new(0., 0., 640., 480.), [640., 480.]);
        let r800 = 600.0 / crate::ui::LAYOUT_HEIGHT;
        let r640 = 480.0 / crate::ui::LAYOUT_HEIGHT;
        for (lines, minimap) in [(0, false), (1, false), (2, false), (0, true), (2, true)] {
            let hd = durability_top_offset_with_minimap(lines, minimap);
            assert_eq!(durability_top_offset_in_mode(UiMode::Hd, lines, minimap), hd);
            assert!((durability_top_offset_in_mode(mode_800, lines, minimap) - hd * r800).abs() < 1e-3);
            assert!((durability_top_offset_in_mode(mode_640, lines, minimap) - hd * r640).abs() < 1e-3);
        }
    }

    #[test]
    fn widget_text_style_scales_classic_point_size_without_font_type() {
        use serde_json::json;
        let mode_800 = UiMode::classic(Rect::new(0., 0., 800., 600.), [800., 600.]);
        let mode_640 = UiMode::classic(Rect::new(0., 0., 640., 480.), [640., 480.]);
        let hd_counter = json!({ "style": { "pointSize": 28 } });
        assert_eq!(widget_text_style(&hd_counter, UiMode::Hd).size, 28.0);
        assert!((widget_text_style(&hd_counter, mode_800).size - 28.0 * 600.0 / crate::ui::LAYOUT_HEIGHT).abs() < 1e-3);
        assert!((widget_text_style(&hd_counter, mode_640).size - 28.0 * 480.0 / crate::ui::LAYOUT_HEIGHT).abs() < 1e-3);
        let typed = json!({ "fontType": "16pt" });
        assert_eq!(widget_text_style(&typed, mode_800).size, 11.5);
        let typed_explicit = json!({ "fontType": "16pt", "style": { "pointSize": 12 } });
        assert_eq!(widget_text_style(&typed_explicit, mode_800).size, 12.0);
    }
}
