//! ui widget layer: an immediate-mode context ([`Ui`]) over the game's sprite sheets and fonts.
//! Every widget takes output-pixel rects (layout units x [`Ui::scale`]); the panels (`pause.rs`,
//! `options.rs`) read the rects, files, frames, colours and strings from the installed layouts.
//!
//! Frame conventions (SOURCE, layout fields): buttons `hoveredFrame` 3, `disabledFrame` 2, pressed 1
//! (`DropdownListWidget` `pressedFrame: 1`), normal 0; check box frames from `ToggleButtonWidget`.
//! Interaction rules not in data are HYPOTHESIS and named at each widget.
pub use crate::assets::UiMode;
use crate::assets::{Assets, SheetRef};
use crate::draw::{DrawList, Rect, Tex};
use crate::inventory_layout::{GridImageLayout, PanelTransform};
use crate::jsonc::{LRect, rect_of};
use crate::text::{Fonts, HAlign, Style, VAlign};
use std::collections::HashMap;

pub type Id = u64;

pub fn id(parts: &[&str]) -> Id {
    // FNV-1a over the parts (stable across frames and runs)
    let mut h: u64 = 0xcbf29ce484222325;
    for p in parts {
        for b in p.bytes().chain([0u8]) {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h
}

/// Per-frame input in output pixels.
#[derive(Clone, Debug, Default)]
pub struct Input {
    pub cursor: [f32; 2],
    /// left button held
    pub down: bool,
    /// left button went down this frame
    pub pressed: bool,
    /// left button went up this frame
    pub released: bool,
    /// wheel notches this frame (+ = away from the user = up)
    pub wheel: i32,
    /// seconds since the last frame
    pub dt: f32,
}

/// Retained widget state between frames.
#[derive(Default)]
pub struct UiState {
    /// widget holding the left button since its press
    pub active: Option<Id>,
    pub hovered: Option<Id>,
    pub scroll: HashMap<Id, f32>,
    /// Speech panel widgets whose auto-scroll stopped due to manual user scroll.
    pub speech_manual_scroll: std::collections::HashSet<Id>,
    pub open_dropdown: Option<Id>,
    /// auto-repeat timer of the held arrow (s)
    pub repeat: f32,
    /// drag offset of the grabbed thumb (px)
    pub grab: f32,
    /// Last pointer sample applied to a slider. A stationary hold must yield to a hotkey or runtime rollback.
    slider_sample: Option<(Id, f32)>,
    pub time: f64,
    /// tooltip: the hovered widget and the time its hover began
    pub tip: Option<(Id, f64)>,
}

impl UiState {
    /// Reset pointer/slider/tooltip/dropdown interaction state cleanly when closing or
    /// switching overlay screens (Options / Pause / Bestiary) so no slider drag or stale hover leaks.
    pub fn clear_overlay_interaction(&mut self) {
        self.active = None;
        self.hovered = None;
        self.open_dropdown = None;
        self.tip = None;
        self.grab = 0.;
        self.repeat = 0.;
        self.slider_sample = None;
    }

    #[cfg(test)]
    pub(crate) fn set_slider_sample_for_test(&mut self, sample: Option<(Id, f32)>) {
        self.slider_sample = sample;
    }

    #[cfg(test)]
    pub(crate) fn has_slider_sample_for_test(&self) -> bool {
        self.slider_sample.is_some()
    }
}

/// Button / widget look state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Normal,
    Hovered,
    Pressed,
    Disabled,
}

/// Frame numbers of a 4-frame button sheet (SOURCE layout fields; defaults 0/1/2/3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frames {
    pub normal: u32,
    pub pressed: u32,
    pub disabled: u32,
    pub hovered: u32,
}

impl Default for Frames {
    fn default() -> Self {
        Frames { normal: 0, pressed: 1, disabled: 2, hovered: 3 }
    }
}

impl Frames {
    pub fn of(&self, l: Look) -> u32 {
        match l {
            Look::Normal => self.normal,
            Look::Hovered => self.hovered,
            Look::Pressed => self.pressed,
            Look::Disabled => self.disabled,
        }
    }
}

/// Result of a clickable widget this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Resp {
    pub hovered: bool,
    pub clicked: bool,
    /// held (pressed and the cursor still inside)
    pub held: bool,
}

pub struct Ui<'a> {
    pub assets: &'a Assets,
    pub fonts: &'a mut Fonts,
    pub list: DrawList,
    /// drawn after `list` (open drop-down lists)
    pub top: DrawList,
    pub input: &'a Input,
    pub st: &'a mut UiState,
    pub mode: UiMode,
    /// output pixels per layout unit (output height / 2160 in HD, or viewport / ref_size in Classic)
    pub scale: f32,
    pub w: f32,
    pub h: f32,
    output_size: [f32; 2],
    /// UI sound names to play (SOURCE names from the layouts; played by the audio side later)
    pub sounds: Vec<String>,
    /// a click was taken by a widget this frame
    pub consumed: bool,
    /// modal blocks: widgets below the open drop-down ignore the cursor (bestiary HOOK: pub(crate) for its
    /// drop-down with dividers)
    pub(crate) blocked: bool,
}

pub const LAYOUT_HEIGHT: f32 = 2160.;
/// The options window background drawn by [`Ui::window`] (SOURCE: settingspanelhd.json).
pub const WINDOW_SHEET: &str = "PANEL\\Options\\FrontEndOptionsBG";

impl<'a> Ui<'a> {
    pub fn new(assets: &'a Assets, fonts: &'a mut Fonts, input: &'a Input, st: &'a mut UiState, w: u32, h: u32) -> Self {
        st.time += input.dt as f64;
        if !input.down && !input.released {
            st.active = None;
        }
        Ui {
            assets,
            fonts,
            list: DrawList::new(),
            top: DrawList::new(),
            input,
            st,
            mode: UiMode::Hd,
            scale: h as f32 / LAYOUT_HEIGHT,
            w: w as f32,
            h: h as f32,
            output_size: [w as f32, h as f32],
            sounds: Vec::new(),
            consumed: false,
            blocked: false,
        }
    }

    pub fn set_mode(&mut self, mode: UiMode) {
        self.mode = mode;
        match mode {
            UiMode::Hd => {
                self.w = self.output_size[0];
                self.h = self.output_size[1];
                self.scale = self.output_size[1] / LAYOUT_HEIGHT;
            }
            UiMode::Classic { viewport, .. } => {
                self.w = viewport.w;
                self.h = viewport.h;
                self.scale = mode.scale();
            }
        }
    }

    pub fn with_mode(mut self, mode: UiMode) -> Self {
        self.set_mode(mode);
        self
    }

    pub fn viewport(&self) -> Rect {
        let [ox, oy] = self.mode.origin();
        Rect::new(ox, oy, self.w, self.h)
    }

    pub fn profile(&self) -> &crate::jsonc::Profile {
        self.assets.profile_for(self.mode)
    }

    /// The number of quads drawn so far (start / end index of a part, [`crate::draw::see_through`]).
    pub fn mark(&self) -> usize {
        self.list.quads.len()
    }

    /// Layout units -> pixels.
    pub fn px(&self, v: f32) -> f32 {
        v * self.scale
    }

    /// Runs `f` with the layout scale multiplied by a widget's `rect.scale`, then restores it.
    pub fn scaled<T>(&mut self, widget_scale: f32, f: impl FnOnce(&mut Self) -> T) -> T {
        let panel_scale = self.scale;
        self.scale *= widget_scale;
        let result = f(self);
        self.scale = panel_scale;
        result
    }

    /// Origin (pixels) of an anchor (0..1 of the active viewport) plus a layout offset.
    pub fn anchored(&self, anchor: [f32; 2], off: [f32; 2]) -> [f32; 2] {
        let [ox, oy] = self.mode.origin();
        [ox + anchor[0] * self.w + off[0] * self.scale, oy + anchor[1] * self.h + off[1] * self.scale]
    }

    pub fn sheet(&self, name: &str) -> Option<SheetRef> {
        self.assets.sheet_for(self.mode, name)
    }

    pub fn hd_sheet(&self, name: &str) -> Option<SheetRef> {
        self.assets.sheet(name)
    }

    pub fn item_icon(&self, path: &str) -> Option<SheetRef> {
        self.assets.item_icon_for(self.mode, path)
    }

    pub fn item_icon_or_sheet(&self, path: &str) -> Option<SheetRef> {
        self.assets.item_icon_or_sheet_for(self.mode, path)
    }

    /// Sheet frame 0 size in pixels.
    pub fn sheet_px(&self, name: &str) -> [f32; 2] {
        self.sheet_frame_px(name, 0)
    }

    pub fn sheet_frame_px(&self, name: &str, frame: u32) -> [f32; 2] {
        self.sheet(name)
            .map(|s| {
                let (w, h) = s.frame_size(frame);
                [self.px(w as f32), self.px(h as f32)]
            })
            .unwrap_or([0., 0.])
    }

    // ------------------------------------------------------------ drawing primitives

    pub fn image(&mut self, name: &str, frame: u32, at: [f32; 2], tint: [f32; 4]) -> Rect {
        let Some(s) = self.sheet(name) else { return Rect::new(at[0], at[1], 0., 0.) };
        let (fw, fh) = s.frame_size(frame);
        let r = Rect::new(at[0], at[1], self.px(fw as f32), self.px(fh as f32));
        self.image_in(&s, frame, r, tint);
        r
    }

    pub fn image_in(&mut self, s: &SheetRef, frame: u32, r: Rect, tint: [f32; 4]) {
        self.list.quad(Tex::Sheet(s.clone()), s.frame_uv(frame), r.arr(), tint);
    }

    /// Part of a frame (source rect relative to the frame, in sprite pixels) into `dst`.
    pub fn image_part(&mut self, s: &SheetRef, frame: u32, part: [f32; 4], dst: Rect, tint: [f32; 4]) {
        let f = s.frame_uv(frame);
        self.list.quad(Tex::Sheet(s.clone()), [f[0] + part[0], f[1] + part[1], part[2], part[3]], dst.arr(), tint);
    }

    pub fn grid_image(&mut self, layout: &GridImageLayout, transform: PanelTransform, tint: [f32; 4]) -> Rect {
        let origin = transform.point(layout.at);
        let Some(s) = self.sheet(&layout.sheet) else {
            return Rect::new(origin[0], origin[1], 0., 0.);
        };
        let rows = layout.rows.max(1);
        let frames = layout.frames.max(1);
        let cols = frames.div_ceil(rows).max(1);
        let mut cur_y = layout.at[1];
        let mut total_w = 0.0f32;
        for row in 0..rows {
            let mut cur_x = layout.at[0];
            let mut row_h = 0.0f32;
            for col in 0..cols {
                let idx = row * cols + col;
                if idx >= frames {
                    break;
                }
                let frame = layout.start_frame + idx;
                let (fw, fh) = s.frame_size(frame);
                let tile = LRect { x: cur_x, y: cur_y, w: fw as f32, h: fh as f32 };
                self.image_in(&s, frame, transform.rect(tile), tint);
                cur_x += fw as f32;
                row_h = row_h.max(fh as f32);
            }
            total_w = total_w.max(cur_x - layout.at[0]);
            cur_y += row_h;
        }
        let total_h = cur_y - layout.at[1];
        transform.rect(LRect { x: layout.at[0], y: layout.at[1], w: total_w, h: total_h })
    }

    /// `part` repeated along x (or y) to fill `dst`, the last copy cut (HYPOTHESIS for tiling).
    pub fn image_tiled(&mut self, s: &SheetRef, frame: u32, part: [f32; 4], dst: Rect, horizontal: bool) {
        if part[2] <= 0. || part[3] <= 0. {
            return;
        }
        let step = if horizontal { self.px(part[2]) } else { self.px(part[3]) };
        let total = if horizontal { dst.w } else { dst.h };
        if step <= 0.5 {
            self.image_part(s, frame, part, dst, [1.; 4]);
            return;
        }
        let mut o = 0.;
        while o < total - 0.01 {
            let len = step.min(total - o);
            let frac = len / step;
            let (src, d) = if horizontal {
                ([part[0], part[1], part[2] * frac, part[3]], Rect::new(dst.x + o, dst.y, len, dst.h))
            } else {
                ([part[0], part[1], part[2], part[3] * frac], Rect::new(dst.x, dst.y + o, dst.w, len))
            };
            self.image_part(s, frame, src, d, [1.; 4]);
            o += step;
        }
    }

    pub fn fill(&mut self, r: Rect, rgba: [f32; 4]) {
        self.list.rect(r, rgba);
    }

    /// Draws `text` in `area` with `style`; returns the drawn width (the widest line when wrapped). A style with
    /// `options.lineWrap` ([`Style::wrap`]) wraps a text wider than the area ([`Ui::wrap_lines`]).
    pub fn text(&mut self, text: &str, style: &Style, area: Rect) -> f32 {
        if let Some(lines) = self.wrap_lines(text, style, area.w) {
            return self.text_lines(&lines, style, area).0;
        }
        let s = self.scale;
        self.fonts.draw(&mut self.list, text, style, area, s)
    }

    /// [`Ui::text`], returning the pixel bounds of the glyphs it drew (`Fonts::draw_bounds`); None: no ink.
    pub fn text_bounds(&mut self, text: &str, style: &Style, area: Rect) -> Option<Rect> {
        if let Some(lines) = self.wrap_lines(text, style, area.w) {
            return self.text_lines(&lines, style, area).1;
        }
        let s = self.scale;
        self.fonts.draw_bounds(&mut self.list, text, style, area, s).1
    }

    /// ui-critter (`options.lineWrap`, installed layouts, e.g. `imbueitemspanelhd.json` `TopText`): the lines of a
    /// wrapping style's text in an area `width` pixels wide, or None when the text is drawn as one line (the style
    /// does not wrap, the area has no width, the text fits and has no `\n`, or it is one word). `\n` breaks a line; the words of a
    /// line are joined greedily while the line fits (a word wider than the area keeps its own line).
    /// HYPOTHESIS: greedy breaking at spaces at the output size (the rule of `frontend::wrapped_label`).
    pub fn wrap_lines(&self, text: &str, style: &Style, width: f32) -> Option<Vec<String>> {
        if !style.wrap || width <= 0. || (!text.contains('\n') && self.text_width(text, style) <= width) {
            return None;
        }
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let mut line: Option<String> = None;
            for word in paragraph.split_whitespace() {
                match &mut line {
                    Some(l) if self.text_width(&format!("{l} {word}"), style) <= width => {
                        l.push(' ');
                        l.push_str(word);
                    }
                    Some(l) => lines.push(std::mem::replace(l, word.to_string())),
                    None => line = Some(word.to_string()),
                }
            }
            lines.push(line.unwrap_or_default());
        }
        // One line (a single word wider than the area): drawn as before, unwrapped.
        (lines.len() > 1).then_some(lines)
    }

    /// The wrapped lines as one block placed in `area` by the style's vertical alignment, each line aligned by its
    /// horizontal one. STATIC (wiki Technical/UI font point size rule, as `character_panel::draw_text`): lines
    /// advance by FreeType's face height at the output em times `spacing.leading`, truncated in 26.6.
    fn text_lines(&mut self, lines: &[String], style: &Style, area: Rect) -> (f32, Option<Rect>) {
        let line_h = (self.line_h(style) * style.leading * 64.).trunc() / 64.;
        let total = line_h * lines.len() as f32;
        let top = match style.v {
            VAlign::Top => area.y,
            VAlign::Center => area.y + (area.h - total) * 0.5,
            VAlign::Bottom => area.bottom() - total,
        };
        let one = style.align(style.h, VAlign::Center);
        let s = self.scale;
        let mut widest = 0f32;
        let mut ink: Option<Rect> = None;
        for (i, line) in lines.iter().enumerate() {
            let r = Rect::new(area.x, top + line_h * i as f32, area.w, line_h);
            let (w, b) = self.fonts.draw_bounds(&mut self.list, line, &one, r, s);
            widest = widest.max(w);
            ink = match (ink, b) {
                (Some(a), Some(b)) => {
                    let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
                    Some(Rect::new(x0, y0, a.right().max(b.right()) - x0, a.bottom().max(b.bottom()) - y0))
                }
                (a, b) => a.or(b),
            };
        }
        (widest, ink)
    }

    /// The line height of `style` in output pixels: FreeType's grid-fitted face height (`size->metrics.height`) at the
    /// integer output em ([`crate::text::em_px`]). STATIC (wiki Technical/UI font point size rule): the game's text
    /// layout sets the scaled FreeType size and advances lines by that height times the style's `spacing.leading`;
    /// the leading factor is not applied here (callers with an authored leading multiply it).
    pub fn line_h(&self, style: &Style) -> f32 {
        self.fonts.line_height(style.face, crate::text::em_px(style.size, self.scale))
    }

    pub fn text_width(&self, text: &str, style: &Style) -> f32 {
        self.fonts.measure(style.face, crate::text::em_px(style.size, self.scale), style.kerning, text)
    }

    pub fn push_clip(&mut self, r: Rect) {
        self.list.push_clip(r);
    }
    pub fn pop_clip(&mut self) {
        self.list.pop_clip();
    }

    // ------------------------------------------------------------ interaction

    /// Whether a parent layer has masked this UI's pointer input.
    pub fn pointer_blocked(&self) -> bool {
        self.blocked
    }

    /// Draw a covered layer with pointer interaction blocked, retaining the original cursor and caller's mask.
    pub fn with_pointer_blocked<R>(&mut self, block: bool, draw: impl FnOnce(&mut Self) -> R) -> R {
        let before = self.blocked;
        self.blocked |= block;
        let result = draw(self);
        self.blocked = before;
        result
    }

    fn over(&self, r: Rect) -> bool {
        !self.blocked && r.contains(self.input.cursor) && self.list.clip().is_none_or(|c| c.contains(self.input.cursor))
    }

    /// Press-and-release-inside button behaviour.
    pub fn interact(&mut self, wid: Id, r: Rect, enabled: bool) -> Resp {
        self.interact_with_release(wid, r, enabled, self.input.released)
    }

    pub(crate) fn interact_with_release(&mut self, wid: Id, r: Rect, enabled: bool, released: bool) -> Resp {
        let hovered = enabled && self.over(r);
        if hovered {
            self.st.hovered = Some(wid);
        }
        let mut resp = Resp { hovered, ..Default::default() };
        if hovered && self.input.pressed {
            self.st.active = Some(wid);
            self.consumed = true;
        }
        if self.st.active == Some(wid) {
            self.consumed = true;
            resp.held = hovered && self.input.down;
            if released {
                resp.clicked = hovered;
                self.st.active = None;
            }
        }
        resp
    }

    fn look(enabled: bool, r: Resp) -> Look {
        if !enabled {
            Look::Disabled
        } else if r.held {
            Look::Pressed
        } else if r.hovered {
            Look::Hovered
        } else {
            Look::Normal
        }
    }

    // ------------------------------------------------------------ widgets

    /// Sprite button with a centred label. `highlight` draws the hovered frame (keyboard focus).
    pub fn button(&mut self, wid: &str, sheet: &str, frames: Frames, at: [f32; 2], label: &str, style: &Style, enabled: bool, highlight: bool, sound: Option<&str>) -> Resp {
        let Some(s) = self.sheet(sheet) else { return Resp::default() };
        let (fw, fh) = s.frame_size(frames.normal);
        let r = Rect::new(at[0], at[1], self.px(fw as f32), self.px(fh as f32));
        let resp = self.interact(id(&[wid]), r, enabled);
        let mut look = Self::look(enabled, resp);
        if look == Look::Normal && highlight {
            look = Look::Hovered;
        }
        self.image_in(&s, frames.of(look), r, [1.; 4]);
        if !label.is_empty() {
            let st = style.align(HAlign::Center, VAlign::Center);
            self.text(label, &st, r);
        }
        if resp.clicked {
            if let Some(snd) = sound {
                self.sounds.push(snd.to_string());
            }
        }
        resp
    }

    /// Check box (`ToggleButtonWidget` frames: untoggled 0 / pressed 1 / disabled 2 / hovered 3,
    /// toggled 4 / pressed 5 / hovered 6; toggled-disabled is not in the data: frame 2 HYPOTHESIS).
    /// `sound`: the widget's own layout `sound` (ToggleButtonWidget), played on a click.
    pub fn checkbox(&mut self, wid: &str, sheet: &str, r: Rect, value: &mut bool, enabled: bool, sound: Option<&str>) -> bool {
        self.scaled_checkbox(wid, sheet, r, value, enabled, sound, 1.)
    }

    pub fn scaled_checkbox(&mut self, wid: &str, sheet: &str, r: Rect, value: &mut bool, enabled: bool, sound: Option<&str>, scale: f32) -> bool {
        let Some(s) = self.sheet(sheet) else { return false };
        let resp = self.interact(id(&[wid]), r, enabled);
        if resp.clicked {
            *value = !*value;
            if let Some(snd) = sound {
                self.sounds.push(snd.to_string());
            }
        }
        let look = Self::look(enabled, resp);
        let f = match (*value, look) {
            (false, Look::Normal) => 0,
            (false, Look::Pressed) => 1,
            (_, Look::Disabled) => 2,
            (false, Look::Hovered) => 3,
            (true, Look::Normal) => 4,
            (true, Look::Pressed) => 5,
            (true, Look::Hovered) => 6,
        };
        let (fw, fh) = s.frame_size(f);
        let sz = [self.px(fw as f32 * scale), self.px(fh as f32 * scale)];
        let c = r.center();
        self.image_in(&s, f, Rect::new(c[0] - sz[0] * 0.5, c[1] - sz[1] * 0.5, sz[0], sz[1]), [1.; 4]);
        resp.clicked
    }

    /// Gold section header with the divider line beneath (`StyleSettingsTitle` +
    /// `PauseMenu\Divider` at `OptionsDividerRect` from the row top).
    pub fn section(&mut self, label: &str, style: &Style, row: Rect, divider: &str, divider_off: [f32; 2]) {
        self.text(label, style, row);
        let at = [row.x + self.px(divider_off[0]), row.y + self.px(divider_off[1])];
        self.image(divider, 0, at, [1.; 4]);
    }

    /// Value slider (`SettingsSliderWidget`). `r` = slider rect (`OptionsSliderRect`), parts from
    /// the layout. Returns true when the value changed.
    /// HYPOTHESIS: the thumb runs over the slider rect width minus the thumb width; a press on the
    /// track moves the thumb there and drags; arrows step by `increment` with auto-repeat.
    pub fn slider(&mut self, wid: &str, p: &SliderParts, r: Rect, value: &mut i32, range: [i32; 2], increment: i32, enabled: bool) -> bool {
        self.slider_shown(wid, p, r, value, range, increment, enabled, |v| v.to_string())
    }

    /// [`Ui::slider`] whose value text is `shown(value)` (a slider over positions that shows another value, e.g. the
    /// original Framerate Cap table).
    #[allow(clippy::too_many_arguments)]
    pub fn slider_shown(&mut self, wid: &str, p: &SliderParts, r: Rect, value: &mut i32, range: [i32; 2], increment: i32, enabled: bool, shown: impl Fn(i32) -> String) -> bool {
        // background, anchored (0.5, 0.5) of the slider rect
        let c = r.center();
        let track = Rect::new(r.x, c[1] - r.h * p.height_scale * 0.5, r.w, r.h * p.height_scale);
        if let Some(bg) = self.sheet(&p.background) {
            let at = [c[0] + self.px(p.background_off[0]), c[1] + self.px(p.background_off[1]) * p.height_scale];
            let (bw, bh) = bg.frame_size(0);
            self.image_in(&bg, 0, Rect::new(at[0], at[1], self.px(bw as f32), self.px(bh as f32) * p.height_scale), [1.; 4]);
        }
        // arrows
        let la = [r.x + self.px(p.left_off[0]), track.y + self.px(p.left_off[1]) * p.height_scale];
        let ra = [r.x + self.px(p.right_off[0]), track.y + self.px(p.right_off[1]) * p.height_scale];
        let changed = self.slider_inputs(wid, p, track, [la, ra], value, range, increment, enabled, false);
        let vr = Rect::new(r.x + self.px(p.value_rect.x), r.y + self.px(p.value_rect.y), self.px(p.value_rect.w), self.px(p.value_rect.h));
        let vs = p.value_style.align(HAlign::Right, VAlign::Center);
        self.text(&shown(*value), &vs, vr);
        changed
    }

    pub(crate) fn slider_in_row(&mut self, wid: &str, p: &SliderParts, row: Rect, value: &mut i32, range: [i32; 2], enabled: bool, highlight_thumb: bool) -> bool {
        let Some(bg) = self.sheet(&p.background) else { return false };
        let Some([left, track, right]) = self.slider_row_parts(p, row) else { return false };
        let (bw, bh) = bg.frame_size(0);
        let width = bw as f32;
        let cap = (width / 5.).round();
        let cap_px = track.h * cap / bh as f32;
        let src = [0., cap, width - cap, width];
        // A shared edge inside a pixel blends its two partially covered quads separately.
        // Snap only the two interior edges so every track column is covered once.
        let dst = [row.x, (row.x + cap_px).round(), (row.right() - cap_px).round(), row.right()];
        for i in 0..3 {
            self.image_part(&bg, 0, [src[i], 0., src[i + 1] - src[i], bh as f32],
                Rect::new(dst[i], track.y, dst[i + 1] - dst[i], track.h), [1.; 4]);
        }
        self.slider_inputs(wid, p, track, [[left.x, left.y], [right.x, right.y]], value, range, 1, enabled, highlight_thumb)
    }

    /// Preserve the authored bevel and button compartments. Resize only the central track.
    pub(crate) fn slider_row_parts(&self, p: &SliderParts, row: Rect) -> Option<[Rect; 3]> {
        let bg = self.sheet(&p.background)?;
        let authored = rect_of(Some(&self.assets.var("OptionsSliderRect")));
        let origin = [authored.w * 0.5 + p.background_off[0], authored.h * 0.5 + p.background_off[1]];
        let px = |n| self.px(n) * p.height_scale;
        let (bw, bh) = bg.frame_size(0);
        let left_cap = px(-origin[0]);
        let right_cap = px(bw as f32 + origin[0] - authored.w);
        let h = px(bh as f32);
        let y = row.center()[1] - h * 0.5;
        let track = Rect::new(row.x + left_cap, y, row.w - left_cap - right_cap, h);
        let fixed_ends = 2. * px((bw as f32 / 5.).round());
        if left_cap <= 0. || right_cap <= 0. || row.w <= fixed_ends ||
            track.w <= self.sheet_px(&p.thumb)[0] * p.height_scale {
            return None;
        }
        let button = |name: &str, x, off_y| {
            let [w, h] = self.sheet_px(name);
            Rect::new(x, y + px(off_y - origin[1]), w * p.height_scale, h * p.height_scale)
        };
        let left = button(&p.left, track.x + px(p.left_off[0]), p.left_off[1]);
        let right = button(&p.right, track.right() + px(p.right_off[0] - authored.w), p.right_off[1]);
        Some([left, track, right])
    }

    fn slider_inputs(&mut self, wid: &str, p: &SliderParts, r: Rect, [la, ra]: [[f32; 2]; 2],
        value: &mut i32, range: [i32; 2], increment: i32, enabled: bool, highlight: bool) -> bool {
        let old = *value;
        let step = increment.max(1);
        for (k, at, sheet, dir) in [("l", la, &p.left, -1), ("r", ra, &p.right, 1)] {
            let wid_k = format!("{wid}/{k}");
            let Some(sprite) = self.sheet(sheet) else { continue };
            let (sw, sh) = sprite.frame_size(0);
            let rect = Rect::new(at[0], at[1], self.px(sw as f32) * p.height_scale, self.px(sh as f32) * p.height_scale);
            let resp = self.interact(id(&[&wid_k]), rect, enabled);
            self.image_in(&sprite, Frames::default().of(Self::look(enabled, resp)), rect, [1.; 4]);
            if resp.held && self.input.pressed {
                *value += dir * step;
                self.st.repeat = 0.;
            } else if resp.held {
                self.st.repeat += self.input.dt;
                // HYPOTHESIS: the numeric field's `repeatDelayMS` 100 after a 0.4 s hold
                if self.st.repeat > 0.4 {
                    self.st.repeat -= 0.1;
                    *value += dir * step;
                }
            }
        }
        // An arrow press takes precedence if the source settings layout overlaps the track.
        let arrow_held = ["l", "r"].iter().any(|k| self.st.active == Some(id(&[&format!("{wid}/{k}")])));
        if !self.slider_thumb(wid, p, r, value, range, step, enabled && !arrow_held, highlight) {
            return false;
        }
        // no sound: SettingsSliderWidget has no sound key in the game's layouts
        *value != old
    }

    fn slider_thumb(&mut self, wid: &str, p: &SliderParts, r: Rect, value: &mut i32, range: [i32; 2],
        step: i32, enabled: bool, highlight: bool) -> bool {
        let Some(th) = self.sheet(&p.thumb) else { return false };
        let (thw, th_h) = th.frame_size(0);
        let tw = (self.px(thw as f32) * p.height_scale).min(r.w);
        let thh = self.px(th_h as f32) * p.height_scale;
        let span = (r.w - tw).max(1.);
        let tid = id(&[wid, "track"]);
        let captured = self.st.active == Some(tid);
        let resp = self.interact(tid, r, enabled);
        if self.input.pressed && resp.hovered {
            let t = (*value - range[0]) as f32 / (range[1] - range[0]).max(1) as f32;
            let tx = r.x + t * span;
            self.st.grab = if self.input.cursor[0] >= tx && self.input.cursor[0] < tx + tw { self.input.cursor[0] - tx } else { tw * 0.5 };
        }
        let sample = (tid, self.input.cursor[0]);
        let dragging = self.st.active == Some(tid) && self.input.down;
        if enabled && (dragging || (captured && self.input.released)) && (self.input.pressed || self.st.slider_sample != Some(sample)) {
            let t = ((self.input.cursor[0] - self.st.grab - r.x) / span).clamp(0., 1.);
            let raw = range[0] as f32 + t * (range[1] - range[0]) as f32;
            *value = range[0] + (((raw - range[0] as f32) / step as f32).round() as i32) * step;
            self.st.slider_sample = Some(sample);
        }
        *value = (*value).clamp(range[0], range[1]);
        let t = (*value - range[0]) as f32 / (range[1] - range[0]).max(1) as f32;
        let tx = r.x + t * span;
        let ty = r.y + (r.h - thh) * 0.5;
        let tint = if highlight && (resp.hovered || dragging) { [1.25, 1.2, 1.1, 1.] } else { [1.; 4] };
        self.image_in(&th, 0, Rect::new(tx, ty, tw, thh), tint);
        true
    }

    /// Number field with up / down buttons (`NumericInputTextBoxWidget`).
    pub fn number(&mut self, wid: &str, p: &NumberParts, r: Rect, value: &mut i32, range: [i32; 2], enabled: bool) -> bool {
        let old = *value;
        if let Some(bg) = self.sheet(&p.background) {
            let at = [r.x + self.px(p.background_off[0]), r.y + self.px(p.background_off[1])];
            let (bw, bh) = bg.frame_size(0);
            self.image_in(&bg, 0, Rect::new(at[0], at[1], self.px(bw as f32), self.px(bh as f32)), [1.; 4]);
        }
        let ns = p.style.align(HAlign::Center, VAlign::Center);
        self.text(&value.to_string(), &ns, r);
        for (k, off, sheet, dir) in [("u", p.up_off, &p.up, 1), ("d", p.down_off, &p.down, -1)] {
            let at = [r.x + self.px(off[0]), r.y + self.px(off[1])];
            let can = enabled && if dir > 0 { *value < range[1] } else { *value > range[0] };
            let resp = self.button(&format!("{wid}/{k}"), sheet, Frames::default(), at, "", &ns, can, false, None);
            if resp.held && self.input.pressed {
                *value += dir;
                self.st.repeat = 0.;
            } else if resp.held {
                self.st.repeat += self.input.dt;
                // SOURCE: repeatDelayMS 100 (initial delay HYPOTHESIS 0.4 s)
                if self.st.repeat > 0.4 {
                    self.st.repeat -= p.repeat_s;
                    *value += dir;
                }
            }
        }
        // wheel over the field steps it (HYPOTHESIS)
        if enabled && self.over(r) && self.input.wheel != 0 {
            *value += self.input.wheel.signum();
        }
        *value = (*value).clamp(range[0], range[1]);
        *value != old
    }

    /// Left / right selector (`CarouselWidget`, `wrapAround`). Arrow art HYPOTHESIS (see options.rs).
    pub fn selector(&mut self, wid: &str, p: &SelectorParts, r: Rect, index: &mut usize, labels: &[String], wrap: bool, enabled: bool) -> bool {
        let old = *index;
        let n = labels.len().max(1);
        let ls = self.sheet_px(&p.left);
        let la = [r.x, r.y + (r.h - ls[1]) * 0.5];
        let ra = [r.right() - ls[0], la[1]];
        let st = p.style.align(HAlign::Center, VAlign::Center);
        if self.button(&format!("{wid}/l"), &p.left, Frames::default(), la, "", &st, enabled && (wrap || *index > 0), false, None).clicked {
            *index = if *index == 0 { if wrap { n - 1 } else { 0 } } else { *index - 1 };
        }
        if self.button(&format!("{wid}/r"), &p.right, Frames::default(), ra, "", &st, enabled && (wrap || *index + 1 < n), false, None).clicked {
            *index = if *index + 1 >= n { if wrap { 0 } else { n - 1 } } else { *index + 1 };
        }
        let col = if enabled { p.enabled_color } else { p.disabled_color };
        if let Some(l) = labels.get(*index) {
            self.text(l, &st.color(col), r);
        }
        *index != old
    }

    /// Carousel (`CarouselWidget`) whose entries may be disabled: the arrows step to the next allowed
    /// entry in their direction and are disabled when there is none, so a disabled entry can never be
    /// chosen. The current entry is drawn in `disabled_color` when the widget or the entry is disabled.
    /// Arrow sprites: HYPOTHESIS (the slider arrows `PauseMenu\LeftArrow` / `RightArrow`; the carousel
    /// fields name none).
    pub fn carousel(&mut self, wid: &str, p: &SelectorParts, r: Rect, index: &mut usize, labels: &[String], allowed: &[bool], wrap: bool, enabled: bool) -> bool {
        let old = *index;
        let ls = self.sheet_px(&p.left);
        let la = [r.x, r.y + (r.h - ls[1]) * 0.5];
        let ra = [r.right() - ls[0], la[1]];
        let st = p.style.align(HAlign::Center, VAlign::Center);
        let prev = step_allowed(*index, -1, allowed, wrap);
        let next = step_allowed(*index, 1, allowed, wrap);
        if self.button(&format!("{wid}/l"), &p.left, Frames::default(), la, "", &st, enabled && prev.is_some(), false, None).clicked {
            if let Some(i) = prev {
                *index = i;
            }
        }
        if self.button(&format!("{wid}/r"), &p.right, Frames::default(), ra, "", &st, enabled && next.is_some(), false, None).clicked {
            if let Some(i) = next {
                *index = i;
            }
        }
        // no sound: CarouselWidget has no sound key in the game's layouts
        let on = enabled && allowed.get(*index).copied().unwrap_or(true);
        if let Some(l) = labels.get(*index) {
            self.text(l, &st.color(if on { p.enabled_color } else { p.disabled_color }), r);
        }
        *index != old
    }

    /// Drop-down (`DropdownListWidget` + `DropdownListContentsPanel`): closed field from the
    /// growable `PANEL/DropdownTile_*` caps (HYPOTHESIS: the same art as the open list items, which
    /// the contents layout names), list below it on the top layer.
    pub fn dropdown(&mut self, wid: &str, p: &DropdownParts, r: Rect, index: &mut usize, labels: &[String], enabled: bool) -> bool {
        let old = *index;
        let did = id(&[wid]);
        let open = self.st.open_dropdown == Some(did);
        let resp = self.interact(did, r, enabled);
        let look = if open { Look::Pressed } else { Self::look(enabled, resp) };
        let f = p.frames.of(look);
        self.growable(&p.left, &p.center, &p.right, f, r, false);
        let st = p.style.align(HAlign::Center, VAlign::Center);
        if let Some(l) = labels.get(*index) {
            self.text(l, &st, r);
        }
        if resp.clicked {
            self.st.open_dropdown = if open { None } else { Some(did) };
        }
        if open {
            let ih = self.px(p.item_h);
            let list_r = Rect::new(r.x, r.bottom(), r.w, ih * labels.len() as f32);
            // the list is drawn on the top layer; it takes the cursor before the widgets below
            let mut chosen = None;
            for (i, l) in labels.iter().enumerate() {
                let ir = Rect::new(list_r.x, list_r.y + ih * i as f32, list_r.w, ih);
                let hov = ir.contains(self.input.cursor);
                std::mem::swap(&mut self.list, &mut self.top);
                self.growable(&p.left, &p.center, &p.right, if hov { p.frames.hovered } else { p.frames.normal }, ir, false);
                let c = if hov { p.hovered_color } else { p.base_color };
                self.text(l, &st.color(c), ir);
                std::mem::swap(&mut self.list, &mut self.top);
                if hov && self.input.pressed {
                    chosen = Some(i);
                }
            }
            if self.input.pressed {
                self.consumed = true;
                if let Some(i) = chosen {
                    *index = i;
                }
                if !r.contains(self.input.cursor) {
                    self.st.open_dropdown = None;
                }
            }
            if list_r.contains(self.input.cursor) {
                self.blocked = true;
            }
        }
        *index != old
    }

    /// Three-piece field with proportional caps and a horizontally stretched centre.
    pub fn growable(&mut self, left: &str, center: &str, right: &str, frame: u32, r: Rect, _tile: bool) {
        let (Some(l), Some(c), Some(rt)) = (self.sheet(left), self.sheet(center), self.sheet(right)) else { return };
        let (lw0, lh0) = l.frame_size(frame);
        let (rw0, _) = rt.frame_size(frame);
        let k = r.h / lh0 as f32;
        let lw = lw0 as f32 * k;
        let rw = rw0 as f32 * k;
        let left_join = r.x + lw;
        let right_join = r.right() - rw;
        for (sheet, dst) in [
            (l, Rect::new(r.x, r.y, lw, r.h)),
            (rt, Rect::new(right_join, r.y, rw, r.h)),
            (c, Rect::new(left_join, r.y, right_join - left_join, r.h)),
        ] {
            let (sw, sh) = sheet.frame_size(frame);
            let part = [0.5, 0., sw.saturating_sub(1) as f32, sh as f32];
            self.image_part(&sheet, frame, part, dst, [1.; 4]);
        }
    }

    /// Nine-tile image (`NineTileImageWidget`): a 9-frame sheet in reading order (corners kept,
    /// edges and centre stretched; HYPOTHESIS: frame order TL, T, TR, L, C, R, BL, B, BR).
    pub fn nine_tile(&mut self, sheet: &str, r: Rect, tile_scale: f32) {
        let Some(s) = self.sheet(sheet) else { return };
        if s.frames < 9 {
            return;
        }
        let (fw, fh) = s.frame_size(0);
        let t = self.px(fw as f32) * tile_scale;
        let th = self.px(fh as f32) * tile_scale;
        let xs = [r.x, r.x + t, r.right() - t, r.right()];
        let ys = [r.y, r.y + th, r.bottom() - th, r.bottom()];
        for j in 0..3 {
            for i in 0..3 {
                let d = Rect::new(xs[i], ys[j], (xs[i + 1] - xs[i]).max(0.), (ys[j + 1] - ys[j]).max(0.));
                self.image_in(&s, (j * 3 + i) as u32, d, [1.; 4]);
            }
        }
    }

    /// The options window frame (`WINDOW_SHEET`) at its fixed size, scaled only by the output scale,
    /// the sprite unchanged (user decision 2026-11-21 19:10: textured borders = fixed sizes only).
    /// Returns the frame rect in pixels.
    pub fn window(&mut self, at: [f32; 2]) -> Rect {
        let Some(s) = self.sheet(WINDOW_SHEET) else { return Rect::new(at[0], at[1], 0., 0.) };
        let (fw, fh) = s.frame_size(0);
        let r = Rect::new(at[0], at[1], self.px(fw as f32), self.px(fh as f32));
        self.image_in(&s, 0, r, [1.; 4]);
        r
    }

    /// Vertical scroll view: returns the content offset (pixels) to subtract from row positions.
    /// Wheel: `wheelScrollAmount` layout units per notch; arrows `buttonScrollAmount` every
    /// `buttonScrollDelayMS` (SOURCE); bar dragging and track clicks HYPOTHESIS.
    pub fn scroll(&mut self, wid: &str, p: &ScrollParts, view: Rect, content_h: f32, bar: Rect) -> f32 {
        let sid = id(&[wid]);
        let max = (content_h - view.h).max(0.);
        let mut off = *self.st.scroll.get(&sid).unwrap_or(&0.);
        if self.over(view) || self.over(bar) {
            off -= self.input.wheel as f32 * self.px(p.wheel_amount);
            if let (true, Some(snd)) = (self.input.wheel != 0 && max > 0., &p.wheel_sound) {
                self.sounds.push(snd.clone());
            }
        }
        let up = self.sheet_px(&p.up);
        let down = self.sheet_px(&p.down);
        let st = Style::new(crate::assets::Face::Exocet, 1., [0.; 4]);
        let ub = self.button(&format!("{wid}/u"), &p.up, Frames::default(), [bar.x, bar.y], "", &st, max > 0., false, None);
        let db = self.button(&format!("{wid}/d"), &p.down, Frames::default(), [bar.x, bar.bottom() - down[1]], "", &st, max > 0., false, None);
        for (held, dir) in [(ub.held, -1.), (db.held, 1.)] {
            if held && self.input.pressed {
                off += dir * self.px(p.button_amount);
                self.st.repeat = 0.;
                if let Some(snd) = &p.button_sound {
                    self.sounds.push(snd.clone());
                }
            } else if held {
                self.st.repeat += self.input.dt;
                if self.st.repeat > p.button_delay_s {
                    self.st.repeat -= p.button_delay_s;
                    off += dir * self.px(p.button_amount);
                }
            }
        }
        // thumb between the arrows
        let track = Rect::new(bar.x, bar.y + up[1], bar.w, (bar.h - up[1] - down[1]).max(0.));
        if let Some(th) = self.sheet(&p.thumb) {
            let (thw, th_h) = th.frame_size(0);
            let tw = self.px(thw as f32);
            let thh = self.px(th_h as f32);
            let span = (track.h - thh).max(1.);
            let tid = id(&[wid, "thumb"]);
            let resp = self.interact(tid, track, max > 0.);
            if self.input.pressed && resp.hovered {
                let ty = track.y + if max > 0. { off / max } else { 0. } * span;
                self.st.grab = if self.input.cursor[1] >= ty && self.input.cursor[1] < ty + thh { self.input.cursor[1] - ty } else { thh * 0.5 };
            }
            if self.st.active == Some(tid) && self.input.down {
                off = ((self.input.cursor[1] - self.st.grab - track.y) / span).clamp(0., 1.) * max;
            }
            off = off.clamp(0., max);
            let ty = track.y + if max > 0. { off / max } else { 0. } * span;
            self.image_in(&th, 0, Rect::new(bar.x + (bar.w - tw) * 0.5, ty, tw, thh), [1.; 4]);
        }
        off = off.clamp(0., max);
        self.st.scroll.insert(sid, off);
        off
    }

    /// Tooltip of a widget area: after `style.delay_s` of hover, a box centred above `area` (HYPOTHESIS:
    /// the anchor is the top centre of the widget; `centeredOnAnchor` SOURCE) with the padding and
    /// background of `TooltipStyle`, no border (`drawBorder` false SOURCE), drawn over everything.
    pub fn tooltip(&mut self, wid: Id, area: Rect, text: &str, style: &TipStyle) {
        self.tooltip_offset(wid, area, text, style, [0., 0.]);
    }

    /// ui: [`Self::tooltip`] with the box moved by `offset` output pixels (a layout `tooltipOffset`);
    /// the hover test still uses `area`.
    pub fn tooltip_offset(&mut self, wid: Id, area: Rect, text: &str, style: &TipStyle, offset: [f32; 2]) {
        if text.is_empty() || !self.over(area) {
            if self.st.tip.is_some_and(|(w, _)| w == wid) {
                self.st.tip = None;
            }
            return;
        }
        let start = match self.st.tip {
            Some((w, t)) if w == wid => t,
            _ => {
                self.st.tip = Some((wid, self.st.time));
                self.st.time
            }
        };
        if self.st.time - start < style.delay_s as f64 {
            return;
        }
        let [pl, pt, pr, pb] = style.padding.map(|p| self.px(p));
        let line_h = self.line_h(&style.font);
        let lines: Vec<&str> = text.split('\n').collect();
        let tw = lines.iter().map(|l| self.text_width(l, &style.font)).fold(0f32, f32::max);
        let (bw, bh) = (tw + pl + pr, line_h * lines.len() as f32 + pt + pb);
        let vp = self.viewport();
        let x = (area.x + offset[0] + area.w * 0.5 - bw * 0.5).clamp(vp.x, (vp.right() - bw).max(vp.x));
        let y = (area.y + offset[1] - bh).clamp(vp.y, (vp.bottom() - bh).max(vp.y));
        let b = Rect::new(x, y, bw, bh);
        self.top.rect(b, style.background);
        let st = style.font.align(crate::text::HAlign::Center, crate::text::VAlign::Center);
        for (i, l) in lines.iter().enumerate() {
            let r = Rect::new(b.x + pl, b.y + pt + line_h * i as f32, tw, line_h);
            let s = self.scale;
            self.fonts.draw(&mut self.top, l, &st, r, s);
        }
    }

    /// Moves the top layer onto the main list (end of frame).
    pub fn finish(mut self) -> (DrawList, Vec<String>, bool) {
        let top = std::mem::take(&mut self.top.quads);
        self.list.quads.extend(top);
        (self.list, self.sounds, self.consumed)
    }
}

/// `TooltipStyle` of `_profilehd.json` with a widget's `tooltipStyle` override.
#[derive(Clone, Debug)]
pub struct TipStyle {
    pub font: Style,
    /// left, top, right, bottom (layout units)
    pub padding: [f32; 4],
    pub background: [f32; 4],
    /// hover time before the box shows (`showAfterDelay`)
    pub delay_s: f32,
}

/// Slider parts from the layout (`SettingsSliderBackground`, `...LeftButtonFields`, ...).
#[derive(Clone, Debug)]
pub struct SliderParts {
    /// Vertical scale for slider artwork and pointer targets, around the track center.
    pub height_scale: f32,
    pub background: String,
    pub background_off: [f32; 2],
    pub thumb: String,
    pub left: String,
    pub left_off: [f32; 2],
    pub right: String,
    pub right_off: [f32; 2],
    pub value_rect: crate::jsonc::LRect,
    pub value_style: Style,
}

#[derive(Clone, Debug)]
pub struct NumberParts {
    pub background: String,
    pub background_off: [f32; 2],
    pub up: String,
    pub up_off: [f32; 2],
    pub down: String,
    pub down_off: [f32; 2],
    pub repeat_s: f32,
    pub style: Style,
}

#[derive(Clone, Debug)]
pub struct SelectorParts {
    pub left: String,
    pub right: String,
    pub style: Style,
    pub enabled_color: [f32; 4],
    pub disabled_color: [f32; 4],
}

#[derive(Clone, Debug)]
pub struct DropdownParts {
    pub left: String,
    pub center: String,
    pub right: String,
    pub frames: Frames,
    pub style: Style,
    pub item_h: f32,
    pub base_color: [f32; 4],
    pub hovered_color: [f32; 4],
}

#[derive(Clone, Debug)]
pub struct ScrollParts {
    pub background: String,
    pub up: String,
    pub down: String,
    pub thumb: String,
    pub wheel_amount: f32,
    pub button_amount: f32,
    pub button_delay_s: f32,
    /// `wheelScrollSound` / `buttonScrollSound` of the ScrollControllerWidget (SOURCE; None = silent)
    pub wheel_sound: Option<String>,
    pub button_sound: Option<String>,
}

/// The next allowed entry from `i` in direction `dir` (-1 / +1), wrapping when `wrap`; None when
/// there is none (a carousel never lands on a disabled entry). Entries past `allowed` are allowed.
pub fn step_allowed(i: usize, dir: i32, allowed: &[bool], wrap: bool) -> Option<usize> {
    let n = allowed.len();
    if n == 0 {
        return None;
    }
    let mut j = i.min(n - 1) as i64;
    for _ in 0..n {
        j += dir.signum() as i64;
        if j < 0 || j >= n as i64 {
            if !wrap {
                return None;
            }
            j = j.rem_euclid(n as i64);
        }
        if j as usize == i {
            return None;
        }
        if allowed[j as usize] {
            return Some(j as usize);
        }
    }
    None
}

#[cfg(test)]
mod carousel_tests {
    use super::step_allowed;

    #[test]
    fn a_disabled_entry_is_never_the_next_step() {
        // Auto / CPU / GPU with GPU disabled
        let a = [true, true, false];
        assert_eq!(step_allowed(0, 1, &a, false), Some(1));
        assert_eq!(step_allowed(1, 1, &a, false), None, "GPU disabled: no step right");
        assert_eq!(step_allowed(1, -1, &a, false), Some(0));
        assert_eq!(step_allowed(1, 1, &a, true), Some(0), "wrap skips the disabled entry");
        // H.264 / H.265 / AV1 with H.265 disabled: from H.264 straight to AV1
        assert_eq!(step_allowed(0, 1, &[true, false, true], false), Some(2));
        assert_eq!(step_allowed(2, -1, &[true, false, true], false), Some(0));
        // nothing else allowed
        assert_eq!(step_allowed(0, 1, &[true, false, false], true), None);
        assert_eq!(step_allowed(0, 1, &[], true), None);
    }

    #[test]
    fn grid_image_tiles_heterogeneous_frames_with_start_frame_offset() {
        use crate::assets::{Assets, UiMode};
        use crate::dc6_sheet::{BgrPalette, decode_dc6_sheet, encode_dc6_for_test};
        use crate::draw::Rect;
        use crate::inventory_layout::{GridImageLayout, PanelTransform};
        use crate::jsonc::{LRect, Profile};
        use crate::text::Fonts;
        use crate::ui::{Input, Ui, UiState};
        use std::collections::HashMap;

        let pal = BgrPalette::fallback();
        let pad = vec![1u8; 8 * 8];
        let f4 = vec![10u8; 256 * 256];
        let f5 = vec![20u8; 64 * 256];
        let f6 = vec![30u8; 256 * 176];
        let f7 = vec![40u8; 64 * 176];
        let dc6 = encode_dc6_for_test(&[
            (8, 8, &pad),
            (8, 8, &pad),
            (8, 8, &pad),
            (8, 8, &pad),
            (256, 256, &f4),
            (64, 256, &f5),
            (256, 176, &f6),
            (64, 176, &f7),
        ]);
        let sheet = decode_dc6_sheet("panel/invchar6.dc6", &dc6, &pal).unwrap();
        let expected_uvs = [4u32, 5, 6, 7].map(|f| sheet.frame_uv(f));

        let assets = Assets::synthetic(Profile::default(), Vec::new(), HashMap::new());
        let mode = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);
        assets.insert_sheet_for(mode, "PANEL\\invchar6", sheet);

        let mut fonts = Fonts::empty_for_test();
        let input = Input::default();
        let mut st = UiState::default();
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080).with_mode(mode);

        let transform = PanelTransform::for_ui(
            &ui,
            [0.5, 0.5],
            LRect { x: 0., y: -240., w: 320., h: 432. },
            1.0,
        );
        let grid = GridImageLayout {
            at: [0., 0.],
            sheet: "PANEL\\invchar6".into(),
            start_frame: 4,
            frames: 4,
            rows: 2,
        };
        let bounds = ui.grid_image(&grid, transform, [1.; 4]);
        let scale = 1.8f32;
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-3, "{a} vs {b}");
        near(bounds.x, 960.);
        near(bounds.y, 108.);
        near(bounds.w, 320. * scale);
        near(bounds.h, 432. * scale);

        assert_eq!(ui.list.quads.len(), 4);
        let expected_dsts = [
            [960., 108., 256. * scale, 256. * scale],
            [960. + 256. * scale, 108., 64. * scale, 256. * scale],
            [960., 108. + 256. * scale, 256. * scale, 176. * scale],
            [960. + 256. * scale, 108. + 256. * scale, 64. * scale, 176. * scale],
        ];
        for (i, q) in ui.list.quads.iter().enumerate() {
            assert_eq!(q.src, expected_uvs[i], "quad {i} uv");
            for k in 0..4 {
                near(q.dst[k], expected_dsts[i][k]);
            }
        }

        // Verify CPU rasterization samples each tile's exact palette color at 1:1 native 800x600.
        let native_mode = UiMode::classic(Rect::new(0., 0., 800., 600.), UiMode::CLASSIC_REF_SIZE);
        let mut ui_native = Ui::new(&assets, &mut fonts, &input, &mut st, 800, 600).with_mode(native_mode);
        let t_native = PanelTransform::for_ui(
            &ui_native,
            [0.5, 0.5],
            LRect { x: 0., y: -240., w: 320., h: 432. },
            1.0,
        );
        let b_native = ui_native.grid_image(&grid, t_native, [1.; 4]);
        assert_eq!(b_native, Rect::new(400., 60., 320., 432.));
        let (list, _, _) = ui_native.finish();
        let mut fb = vec![0u8; 800 * 600 * 4];
        crate::draw::raster(&list, &fonts.atlas, &mut fb, 800, 600);
        let px = |x: usize, y: usize| -> [u8; 4] {
            let o = (y * 800 + x) * 4;
            [fb[o], fb[o + 1], fb[o + 2], fb[o + 3]]
        };
        assert_eq!(px(410, 70), [10, 10, 10, 255]);
        assert_eq!(px(670, 70), [20, 20, 20, 255]);
        assert_eq!(px(410, 330), [30, 30, 30, 255]);
        assert_eq!(px(670, 330), [40, 40, 40, 255]);
        assert_eq!(px(399, 70), [0, 0, 0, 0]);
        assert_eq!(px(720, 70), [0, 0, 0, 0]);
    }
}
