//! Generic text-entry search box and virtualized scrollable list; the list draws only the rows in view, O(visible) per frame.
use crate::draw::Rect;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{Input, Ui};
use std::ops::Range;

/// Rows one wheel notch scrolls.
pub const WHEEL_ROWS: u32 = 3;
/// Default text limit of a search box (characters).
pub const DEFAULT_MAX_CHARS: usize = 64;
/// Seconds within which a second press on a focused box selects all its text.
pub const DOUBLE_PRESS_S: f64 = 0.4;
const BLINK_PERIOD: f32 = 1.;

/// A keyboard input, already decoded by the host (text keys with their characters, navigation keys without).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Paste(String),
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    /// Ctrl+A
    SelectAll,
    Up,
    Down,
    PageUp,
    PageDown,
    Enter,
    Escape,
}

/// What a key did to a [`SearchBox`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyOutcome {
    /// The box took the key (the host must not act on it).
    pub consumed: bool,
    /// The text changed.
    pub changed: bool,
}

/// A single-line text entry: focus, caret, select-all, paste and clear. The caret is a character index.
#[derive(Clone, Debug)]
pub struct SearchBox {
    text: String,
    caret: usize,
    focused: bool,
    select_all: bool,
    blink: f32,
    max_chars: usize,
    last_press: Option<f64>,
    scroll_px: f32,
}

impl Default for SearchBox {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_CHARS)
    }
}

fn sanitized(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars().map(|c| if matches!(c, '\n' | '\r' | '\t') { ' ' } else { c }).filter(|c| !c.is_control())
}

impl SearchBox {
    pub fn new(max_chars: usize) -> Self {
        SearchBox { text: String::new(), caret: 0, focused: false, select_all: false, blink: 0., max_chars, last_press: None, scroll_px: 0. }
    }

    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
    pub fn is_focused(&self) -> bool {
        self.focused
    }
    pub fn is_select_all(&self) -> bool {
        self.select_all
    }
    /// Caret position in characters (0 = before the first).
    pub fn caret(&self) -> usize {
        self.caret
    }
    /// Horizontal text scroll of the last [`SearchBox::draw`] (pixels), the offset hit tests add to a press x.
    pub fn scroll_px(&self) -> f32 {
        self.scroll_px
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }
    fn byte_at(&self, char_index: usize) -> usize {
        self.text.char_indices().nth(char_index).map_or(self.text.len(), |(b, _)| b)
    }

    pub fn focus(&mut self) {
        self.focused = true;
        self.blink = 0.;
    }
    pub fn blur(&mut self) {
        self.focused = false;
        self.select_all = false;
    }

    /// Replaces the text (sanitized and cut to the limit), caret at the end. Returns whether the text changed.
    pub fn set_text(&mut self, text: &str) -> bool {
        let new: String = sanitized(text).take(self.max_chars).collect();
        self.select_all = false;
        let changed = new != self.text;
        self.text = new;
        self.caret = self.len();
        changed
    }

    /// Empties the text. Returns whether it was not empty.
    pub fn clear(&mut self) -> bool {
        let had = !self.text.is_empty();
        self.text.clear();
        self.caret = 0;
        self.select_all = false;
        self.scroll_px = 0.;
        had
    }

    fn take_selection(&mut self) -> bool {
        if self.select_all { self.clear() } else { false }
    }

    fn insert(&mut self, s: &str) -> bool {
        let mut changed = self.take_selection();
        let room = self.max_chars.saturating_sub(self.len());
        let ins: String = sanitized(s).take(room).collect();
        if !ins.is_empty() {
            let at = self.byte_at(self.caret);
            self.text.insert_str(at, &ins);
            self.caret += ins.chars().count();
            changed = true;
        }
        changed
    }

    /// Applies one key. A box without focus takes nothing.
    pub fn key(&mut self, key: &Key) -> KeyOutcome {
        if !self.focused {
            return KeyOutcome::default();
        }
        self.blink = 0.;
        let mut changed = false;
        let mut consumed = true;
        match key {
            Key::Char(c) => changed = self.insert(c.encode_utf8(&mut [0; 4])),
            Key::Paste(s) => changed = self.insert(s),
            Key::Backspace => {
                if self.select_all {
                    changed = self.take_selection();
                } else if self.caret > 0 {
                    let (from, to) = (self.byte_at(self.caret - 1), self.byte_at(self.caret));
                    self.text.replace_range(from..to, "");
                    self.caret -= 1;
                    changed = true;
                }
            }
            Key::Delete => {
                if self.select_all {
                    changed = self.take_selection();
                } else if self.caret < self.len() {
                    let (from, to) = (self.byte_at(self.caret), self.byte_at(self.caret + 1));
                    self.text.replace_range(from..to, "");
                    changed = true;
                }
            }
            Key::Left => {
                self.caret = if self.select_all { 0 } else { self.caret.saturating_sub(1) };
                self.select_all = false;
            }
            Key::Right => {
                self.caret = if self.select_all { self.len() } else { (self.caret + 1).min(self.len()) };
                self.select_all = false;
            }
            Key::Home => {
                self.caret = 0;
                self.select_all = false;
            }
            Key::End => {
                self.caret = self.len();
                self.select_all = false;
            }
            Key::SelectAll => self.select_all = !self.text.is_empty(),
            Key::Escape => {
                changed = self.clear();
                self.blur();
            }
            Key::Enter => self.blur(),
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => consumed = false,
        }
        KeyOutcome { consumed, changed }
    }

    /// A primary press at `now` seconds: inside focuses (a quick second press selects all, else the caret goes to `x_in_text`), outside blurs; returns `inside`.
    pub fn press(&mut self, inside: bool, now: f64, x_in_text: f32, width_of: impl Fn(&str) -> f32) -> bool {
        self.blink = 0.;
        if !inside {
            self.blur();
            return false;
        }
        let double = self.focused && !self.text.is_empty() && self.last_press.is_some_and(|t| now >= t && now - t <= DOUBLE_PRESS_S);
        self.focused = true;
        self.last_press = Some(now);
        self.select_all = double;
        if !double {
            self.caret = self.caret_at(x_in_text, width_of);
        }
        true
    }

    /// The caret position nearest to `x` pixels from the text start.
    pub fn caret_at(&self, x: f32, width_of: impl Fn(&str) -> f32) -> usize {
        let mut prev = 0.;
        for (i, (b, ch)) in self.text.char_indices().enumerate() {
            let end = width_of(&self.text[..b + ch.len_utf8()]);
            if x < (prev + end) * 0.5 {
                return i;
            }
            prev = end;
        }
        self.len()
    }

    /// The text area inside the field rectangle `r`.
    pub fn inner(r: Rect) -> Rect {
        let inset = (r.h * 0.25).round();
        Rect::new(r.x + inset, r.y, (r.w - 2. * inset).max(0.), r.h)
    }

    /// Draws the field into `r` (hint when empty, caret kept in view, selection, blinking caret); `style` gives face and colour.
    pub fn draw(&mut self, ui: &mut Ui, r: Rect, style: &Style, hint: &str, theme: &SearchTheme) {
        ui.fill(r, theme.fill);
        let edge = (r.h / 24.).round().max(1.);
        let border = if self.focused { theme.border_focused } else { theme.border };
        for b in [Rect::new(r.x, r.y, r.w, edge), Rect::new(r.x, r.bottom() - edge, r.w, edge), Rect::new(r.x, r.y, edge, r.h), Rect::new(r.right() - edge, r.y, edge, r.h)] {
            ui.fill(b, border);
        }
        let t = Self::inner(r);
        let style = style.align(HAlign::Left, VAlign::Center);
        let caret_w = (r.h / 12.).round().max(1.);
        let before = &self.text[..self.byte_at(self.caret)];
        let caret_x = ui.text_width(before, &style);
        self.scroll_px = (caret_x + caret_w - t.w).max(0.);
        ui.push_clip(t);
        if self.text.is_empty() {
            ui.text(hint, &style.color(theme.hint), t);
        } else {
            let origin = t.x - self.scroll_px;
            if self.focused && self.select_all {
                let (h, w) = (t.h * 0.6, ui.text_width(&self.text, &style));
                ui.fill(Rect::new(origin, t.y + (t.h - h) * 0.5, w, h), theme.select);
            }
            ui.text(&self.text, &style, Rect::new(origin, t.y, t.w + self.scroll_px, t.h));
        }
        if self.focused {
            if !self.select_all && self.blink < BLINK_PERIOD * 0.5 {
                let h = t.h * 0.6;
                ui.fill(Rect::new(t.x + caret_x - self.scroll_px, t.y + (t.h - h) * 0.5, caret_w, h), style.color);
            }
            self.blink = (self.blink + ui.input.dt).rem_euclid(BLINK_PERIOD);
        }
        ui.pop_clip();
    }
}

/// Colours of a [`SearchBox`].
#[derive(Clone, Copy, Debug)]
pub struct SearchTheme {
    pub fill: [f32; 4],
    pub border: [f32; 4],
    pub border_focused: [f32; 4],
    pub hint: [f32; 4],
    pub select: [f32; 4],
}

impl Default for SearchTheme {
    fn default() -> Self {
        SearchTheme {
            fill: [0.02, 0.02, 0.03, 0.9],
            border: [0.35, 0.3, 0.2, 1.],
            border_focused: [0.84, 0.73, 0.48, 1.],
            hint: [0.5, 0.5, 0.5, 1.],
            select: [0.84, 0.73, 0.48, 0.45],
        }
    }
}

/// Something that happened in a [`VirtualSearchList`], in the order it happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListEvent {
    /// The first visible row changed.
    Scroll { first_visible: u32 },
    /// A row was selected (a click always reports, a key only on a change).
    Select { index: u32 },
    /// The search text changed: the owner recomputes the rows and calls [`VirtualSearchList::set_count`].
    Filter { text: String },
}

/// Output-pixel geometry of one list: the search field, the row view and the scroll bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListGeometry {
    pub rect: Rect,
    pub search: Option<Rect>,
    pub view: Rect,
    pub bar: Rect,
    pub row_h: f32,
}

impl ListGeometry {
    pub fn new(rect: Rect, row_h: f32, search: bool) -> Self {
        let row_h = row_h.max(1.);
        let (search_h, gap) = if search { ((row_h * 1.3).round(), (row_h * 0.15).round()) } else { (0., 0.) };
        let top = rect.y + search_h + gap;
        let bar_w = (row_h * 0.4).round().max(6.).min(rect.w * 0.25);
        let body_h = (rect.bottom() - top).max(0.);
        ListGeometry {
            rect,
            search: search.then(|| Rect::new(rect.x, rect.y, rect.w, search_h)),
            view: Rect::new(rect.x, top, rect.w - bar_w, body_h),
            bar: Rect::new(rect.right() - bar_w, top, bar_w, body_h),
            row_h,
        }
    }

    /// Rows that fit the view whole (at least one).
    pub fn page_rows(&self) -> u32 {
        (((self.view.h + 1e-3) / self.row_h).floor() as u32).max(1)
    }

    /// Rows that touch the view, the last possibly cut.
    pub fn drawn_rows(&self) -> u32 {
        ((self.view.h - 1e-3).max(0.) / self.row_h).ceil() as u32
    }

    /// The rectangle of view slot `slot` (0 = top).
    pub fn slot_rect(&self, slot: u32) -> Rect {
        Rect::new(self.view.x, self.view.y + self.row_h * slot as f32, self.view.w, self.row_h)
    }

    /// The view slot under `p`.
    pub fn slot_at(&self, p: [f32; 2]) -> Option<u32> {
        self.view.contains(p).then(|| ((p[1] - self.view.y) / self.row_h) as u32)
    }
}

/// What the row callback of [`VirtualSearchList::draw`] is told.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowCtx {
    pub index: u32,
    pub rect: Rect,
    pub hovered: bool,
    pub selected: bool,
}

/// Colours of a [`VirtualSearchList`].
#[derive(Clone, Copy, Debug)]
pub struct ListTheme {
    pub bg: [f32; 4],
    pub row_hover: [f32; 4],
    pub row_selected: [f32; 4],
    pub bar_track: [f32; 4],
    pub bar_thumb: [f32; 4],
    pub search: SearchTheme,
}

impl Default for ListTheme {
    fn default() -> Self {
        ListTheme {
            bg: [0.03, 0.03, 0.04, 0.85],
            row_hover: [1., 1., 1., 0.10],
            row_selected: [0.84, 0.73, 0.48, 0.35],
            bar_track: [0., 0., 0., 0.5],
            bar_thumb: [0.55, 0.47, 0.3, 1.],
            search: SearchTheme::default(),
        }
    }
}

/// A scrollable list of `count` rows that never touches a row out of view; the caller owns the row data.
#[derive(Clone, Debug, Default)]
pub struct VirtualSearchList {
    search: Option<SearchBox>,
    count: u32,
    first: u32,
    page: u32,
    selected: Option<u32>,
    hovered: Option<u32>,
    drag_grab: Option<f32>,
    events: Vec<ListEvent>,
}

impl VirtualSearchList {
    pub fn new(count: u32, search: bool) -> Self {
        VirtualSearchList { search: search.then(SearchBox::default), count, page: 1, ..Default::default() }
    }

    pub fn count(&self) -> u32 {
        self.count
    }
    pub fn first_visible(&self) -> u32 {
        self.first
    }
    pub fn selected(&self) -> Option<u32> {
        self.selected
    }
    pub fn hovered(&self) -> Option<u32> {
        self.hovered
    }
    /// Rows that fit the view whole, as of the last geometry.
    pub fn page_rows(&self) -> u32 {
        self.page
    }
    pub fn search(&self) -> Option<&SearchBox> {
        self.search.as_ref()
    }
    pub fn search_text(&self) -> &str {
        self.search.as_ref().map_or("", SearchBox::text)
    }
    pub fn search_focused(&self) -> bool {
        self.search.as_ref().is_some_and(SearchBox::is_focused)
    }
    /// The row indices in view (the last possibly cut).
    pub fn window(&self, geom: &ListGeometry) -> Range<u32> {
        self.first..self.first.saturating_add(geom.drawn_rows()).min(self.count)
    }

    /// Turns the search box on or off; an existing one keeps its text and focus.
    pub fn set_search_enabled(&mut self, on: bool) {
        match (on, self.search.is_some()) {
            (true, false) => self.search = Some(SearchBox::default()),
            (false, true) => self.search = None,
            _ => {}
        }
    }

    pub fn take_events(&mut self) -> Vec<ListEvent> {
        std::mem::take(&mut self.events)
    }

    fn max_first(&self) -> u32 {
        self.count.saturating_sub(self.page)
    }

    /// Changes the row count: the first row and the selection stay in range.
    pub fn set_count(&mut self, count: u32) {
        self.count = count;
        if self.selected.is_some_and(|s| s >= count) {
            self.selected = None;
        }
        self.set_first(self.first);
    }

    /// Takes the page size from `geom` and clamps the scroll to it.
    pub fn resolve(&mut self, geom: &ListGeometry) {
        self.page = geom.page_rows();
        self.set_first(self.first);
    }

    /// Scrolls so `first` is the first visible row, clamped.
    pub fn set_first(&mut self, first: u32) {
        let first = first.min(self.max_first());
        if first != self.first {
            self.first = first;
            self.events.push(ListEvent::Scroll { first_visible: first });
        }
    }

    pub fn scroll_by(&mut self, rows: i64) {
        self.set_first((self.first as i64 + rows).clamp(0, self.max_first() as i64) as u32);
    }

    /// Wheel notches (+ = up).
    pub fn wheel(&mut self, notches: i32) {
        self.scroll_by(-(notches as i64) * WHEEL_ROWS as i64);
    }

    /// Scrolls the least needed to show row `index`.
    pub fn ensure_visible(&mut self, index: u32) {
        if index < self.first {
            self.set_first(index);
        } else if index >= self.first.saturating_add(self.page) {
            self.set_first(index + 1 - self.page);
        }
    }

    /// Selects row `index` (ignored past the count); reports it when it changed or `always`.
    pub fn select(&mut self, index: u32, always: bool) {
        if index >= self.count {
            return;
        }
        if self.selected != Some(index) || always {
            self.events.push(ListEvent::Select { index });
        }
        self.selected = Some(index);
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
    }

    fn step_selection(&mut self, delta: i64) {
        if self.count == 0 {
            return;
        }
        let next = match self.selected {
            Some(s) => (s as i64 + delta).clamp(0, self.count as i64 - 1) as u32,
            None => self.first,
        };
        self.select(next, false);
        self.ensure_visible(next);
    }

    fn filter_changed(&mut self) {
        self.selected = None;
        self.hovered = None;
        self.set_first(0);
        let text = self.search_text().to_string();
        self.events.push(ListEvent::Filter { text });
    }

    /// Replaces the search text (a [`ListEvent::Filter`] when it changed) and returns whether it changed.
    pub fn set_search_text(&mut self, text: &str) -> bool {
        let changed = self.search.as_mut().is_some_and(|s| s.set_text(text));
        if changed {
            self.filter_changed();
        }
        changed
    }

    pub fn clear_search(&mut self) -> bool {
        let changed = self.search.as_mut().is_some_and(SearchBox::clear);
        if changed {
            self.filter_changed();
        }
        changed
    }

    pub fn blur_search(&mut self) {
        if let Some(s) = &mut self.search {
            s.blur();
        }
    }

    /// Routes a key to the focused search box, else to the selection; returns whether the list took it.
    pub fn key(&mut self, key: &Key) -> bool {
        if let Some(s) = &mut self.search {
            if s.is_focused() {
                let out = s.key(key);
                if out.changed {
                    self.filter_changed();
                }
                if out.consumed {
                    return true;
                }
            }
        }
        match key {
            Key::Up => self.step_selection(-1),
            Key::Down => self.step_selection(1),
            Key::PageUp => self.step_selection(-(self.page as i64)),
            Key::PageDown => self.step_selection(self.page as i64),
            Key::Home => self.step_selection(-(self.count as i64)),
            Key::End => self.step_selection(self.count as i64),
            _ => return false,
        }
        true
    }

    /// The scroll thumb inside `geom.bar`; None when everything fits.
    pub fn thumb(&self, geom: &ListGeometry) -> Option<Rect> {
        let page = geom.page_rows();
        if self.count <= page || geom.bar.h <= 0. {
            return None;
        }
        let h = (geom.bar.h * page as f32 / self.count as f32).max(geom.bar.w.min(geom.bar.h));
        let t = self.first as f64 / (self.count - page) as f64;
        Some(Rect::new(geom.bar.x, geom.bar.y + ((geom.bar.h - h) as f64 * t) as f32, geom.bar.w, h))
    }

    fn drag_to(&mut self, geom: &ListGeometry, y: f32, grab: f32) {
        let Some(thumb) = self.thumb(geom) else { return };
        let travel = (geom.bar.h - thumb.h).max(1.);
        let t = ((y - grab - geom.bar.y) / travel).clamp(0., 1.) as f64;
        self.set_first((t * self.max_first() as f64).round() as u32);
    }

    /// One frame of pointer input (hover, presses, wheel, bar drag); returns whether the list took it.
    pub fn update(&mut self, geom: &ListGeometry, input: &Input, now: f64, width_of: &dyn Fn(&str) -> f32) -> bool {
        self.resolve(geom);
        let cur = input.cursor;
        let inside = geom.rect.contains(cur);
        let mut taken = inside;
        if let Some(grab) = self.drag_grab {
            if input.down {
                self.drag_to(geom, cur[1], grab);
                taken = true;
            } else {
                self.drag_grab = None;
            }
        }
        if input.pressed {
            if let (Some(sr), Some(sb)) = (geom.search, self.search.as_mut()) {
                let inner = SearchBox::inner(sr);
                sb.press(sr.contains(cur), now, cur[0] - inner.x + sb.scroll_px(), width_of);
            }
            if let Some(slot) = geom.slot_at(cur) {
                let index = self.first.saturating_add(slot);
                self.select(index, true);
            } else if geom.bar.contains(cur) {
                if let Some(thumb) = self.thumb(geom) {
                    let grab = if thumb.contains(cur) { cur[1] - thumb.y } else { thumb.h * 0.5 };
                    self.drag_grab = Some(grab);
                    self.drag_to(geom, cur[1], grab);
                }
            }
        }
        if inside && input.wheel != 0 {
            self.wheel(input.wheel);
        }
        self.hovered = (self.drag_grab.is_none())
            .then(|| geom.slot_at(cur))
            .flatten()
            .map(|slot| self.first.saturating_add(slot))
            .filter(|&i| i < self.count);
        taken
    }

    /// Draws search box, background, rows in view and bar; `row` is called once per visible row and for no other.
    pub fn draw(
        &mut self, ui: &mut Ui, geom: &ListGeometry, theme: &ListTheme, hint: &str, search_style: &Style,
        mut row: impl FnMut(&mut Ui, &RowCtx),
    ) {
        self.resolve(geom);
        if let (Some(sr), Some(sb)) = (geom.search, self.search.as_mut()) {
            sb.draw(ui, sr, search_style, hint, &theme.search);
        }
        ui.fill(geom.rect.intersect(&Rect::new(geom.rect.x, geom.view.y, geom.rect.w, geom.view.h)), theme.bg);
        ui.push_clip(geom.view);
        for index in self.window(geom) {
            let ctx = RowCtx {
                index,
                rect: geom.slot_rect(index - self.first),
                hovered: self.hovered == Some(index),
                selected: self.selected == Some(index),
            };
            if ctx.selected {
                ui.fill(ctx.rect, theme.row_selected);
            } else if ctx.hovered {
                ui.fill(ctx.rect, theme.row_hover);
            }
            row(ui, &ctx);
        }
        ui.pop_clip();
        if let Some(thumb) = self.thumb(geom) {
            ui.fill(geom.bar, theme.bar_track);
            ui.fill(thumb, theme.bar_thumb);
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use crate::assets::Assets;
    use crate::draw::{raster, DrawList};
    use crate::text::Fonts;
    use crate::ui::{Input, Ui, UiState};
    use std::collections::HashMap;

    /// A TrueType font with one square glyph for every printable ASCII character, so tests need no installed game files.
    pub fn box_font() -> Vec<u8> {
        fn be16(v: &mut Vec<u8>, x: u16) {
            v.extend(x.to_be_bytes());
        }
        fn be32(v: &mut Vec<u8>, x: u32) {
            v.extend(x.to_be_bytes());
        }
        let mut glyf = Vec::new();
        for x in [1u16, 100, 0, 600, 700, 3, 0] {
            be16(&mut glyf, x);
        }
        glyf.extend([1u8; 4]);
        for x in [100i16, 0, 500, 0, 0, 700, 0, -700] {
            be16(&mut glyf, x as u16);
        }
        let mut loca = Vec::new();
        for x in [0u16, 0, (glyf.len() / 2) as u16] {
            be16(&mut loca, x);
        }
        let mut head = Vec::new();
        for x in [0x0001_0000u32, 0, 0, 0x5F0F_3CF5] {
            be32(&mut head, x);
        }
        for x in [0u16, 1000] {
            be16(&mut head, x);
        }
        head.extend([0u8; 16]);
        for x in [100i16, 0, 600, 700] {
            be16(&mut head, x as u16);
        }
        for x in [0u16, 8, 2, 0, 0] {
            be16(&mut head, x);
        }
        let mut hhea = Vec::new();
        be32(&mut hhea, 0x0001_0000);
        for x in [800i16, -200, 0, 700, 0, 0, 600, 1, 0, 0, 0, 0, 0, 0, 0, 2] {
            be16(&mut hhea, x as u16);
        }
        let mut hmtx = Vec::new();
        for x in [700u16, 0, 700, 100] {
            be16(&mut hmtx, x);
        }
        let mut maxp = Vec::new();
        be32(&mut maxp, 0x0001_0000);
        for x in [2u16, 4, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0] {
            be16(&mut maxp, x);
        }
        let mut cmap = Vec::new();
        for x in [0u16, 1, 3, 1] {
            be16(&mut cmap, x);
        }
        be32(&mut cmap, 12);
        for x in [4u16, 222, 0, 4, 4, 1, 0, 0x7E, 0xFFFF, 0, 0x20, 0xFFFF, 0, 1, 4, 0] {
            be16(&mut cmap, x);
        }
        for _ in 0x20..=0x7E {
            be16(&mut cmap, 1);
        }
        let tables: [(&[u8; 4], Vec<u8>); 7] =
            [(b"cmap", cmap), (b"glyf", glyf), (b"head", head), (b"hhea", hhea), (b"hmtx", hmtx), (b"loca", loca), (b"maxp", maxp)];
        let mut out = Vec::new();
        be32(&mut out, 0x0001_0000);
        for x in [7u16, 64, 2, 48] {
            be16(&mut out, x);
        }
        let mut offset = 12 + 16 * tables.len();
        for (tag, data) in &tables {
            out.extend(*tag);
            be32(&mut out, 0);
            be32(&mut out, offset as u32);
            be32(&mut out, data.len() as u32);
            offset += data.len().next_multiple_of(4);
        }
        for (_, data) in &tables {
            out.extend(data);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        out
    }

    /// Synthetic assets with the box font, a font atlas and the frame helpers of the widget tests.
    pub struct Harness {
        pub assets: Assets,
        pub fonts: Fonts,
        pub state: UiState,
    }

    impl Harness {
        pub fn new() -> Self {
            let assets = Assets::synthetic(Default::default(), vec![box_font()], HashMap::new());
            let fonts = Fonts::new(&assets).expect("synthetic font");
            Harness { assets, fonts, state: UiState::default() }
        }

        /// One frame at `w` x `h`: `f` draws with the frame's `Ui`, the draw list comes back.
        pub fn frame(&mut self, input: &Input, w: u32, h: u32, f: impl FnOnce(&mut Ui<'_>)) -> DrawList {
            let mut ui = Ui::new(&self.assets, &mut self.fonts, input, &mut self.state, w, h);
            f(&mut ui);
            ui.finish().0
        }

        pub fn render(&self, list: &DrawList, w: u32, h: u32) -> Vec<u8> {
            let mut px = vec![0u8; (w * h * 4) as usize];
            raster(list, &self.fonts.atlas, &mut px, w, h);
            px
        }
    }

    pub fn pixel(px: &[u8], w: u32, x: f32, y: f32) -> [u8; 4] {
        let o = ((y as u32 * w + x as u32) * 4) as usize;
        [px[o], px[o + 1], px[o + 2], px[o + 3]]
    }

    pub fn idle() -> Input {
        Input { cursor: [-1., -1.], dt: 1. / 60., ..Default::default() }
    }

    pub fn press_at(p: [f32; 2]) -> Input {
        Input { cursor: p, down: true, pressed: true, dt: 1. / 60., ..Default::default() }
    }

    pub fn release_at(p: [f32; 2]) -> Input {
        Input { cursor: p, released: true, dt: 1. / 60., ..Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::assets::Face;
    use std::time::Instant;

    const W: &dyn Fn(&str) -> f32 = &|s| s.chars().count() as f32 * 10.;

    fn typed(b: &mut SearchBox, s: &str) {
        for c in s.chars() {
            b.key(&Key::Char(c));
        }
    }

    fn focused_box(text: &str) -> SearchBox {
        let mut b = SearchBox::default();
        b.focus();
        typed(&mut b, text);
        b
    }

    #[test]
    fn unfocused_box_takes_no_keys() {
        let mut b = SearchBox::default();
        assert_eq!(b.key(&Key::Char('a')), KeyOutcome::default());
        assert!(b.is_empty());
        b.focus();
        assert_eq!(b.key(&Key::Char('a')), KeyOutcome { consumed: true, changed: true });
        b.blur();
        assert!(!b.key(&Key::Backspace).consumed);
        assert_eq!(b.text(), "a");
    }

    #[test]
    fn typing_inserts_at_the_caret_and_moves_it() {
        let mut b = focused_box("abc");
        assert_eq!((b.text(), b.caret()), ("abc", 3));
        b.key(&Key::Left);
        b.key(&Key::Left);
        b.key(&Key::Char('X'));
        assert_eq!((b.text(), b.caret()), ("aXbc", 2));
        b.key(&Key::Home);
        assert_eq!(b.caret(), 0);
        b.key(&Key::Left);
        assert_eq!(b.caret(), 0, "left stops at the start");
        b.key(&Key::End);
        b.key(&Key::Right);
        assert_eq!(b.caret(), 4, "right stops at the end");
    }

    #[test]
    fn backspace_and_delete_work_around_the_caret() {
        let mut b = focused_box("abcd");
        b.key(&Key::Left);
        assert_eq!(b.key(&Key::Backspace), KeyOutcome { consumed: true, changed: true });
        assert_eq!((b.text(), b.caret()), ("abd", 2));
        assert!(b.key(&Key::Delete).changed);
        assert_eq!((b.text(), b.caret()), ("ab", 2));
        let out = b.key(&Key::Delete);
        assert_eq!((out.consumed, out.changed), (true, false), "delete at the end changes nothing");
        b.key(&Key::Home);
        assert!(!b.key(&Key::Backspace).changed, "backspace at the start changes nothing");
        assert_eq!(b.text(), "ab");
    }

    #[test]
    fn multibyte_text_edits_on_character_boundaries() {
        let mut b = focused_box("a\u{e9}\u{4e2d}");
        assert_eq!(b.caret(), 3);
        b.key(&Key::Left);
        b.key(&Key::Backspace);
        assert_eq!(b.text(), "a\u{4e2d}");
        b.key(&Key::Delete);
        assert_eq!(b.text(), "a");
    }

    #[test]
    fn limit_paste_and_control_characters() {
        let mut b = SearchBox::new(5);
        b.focus();
        typed(&mut b, "abcdefg");
        assert_eq!(b.text(), "abcde");
        b.clear();
        assert!(b.key(&Key::Paste("one\ntwo\tthree\u{7}".into())).changed);
        assert_eq!(b.text(), "one t", "newline and tab become spaces, controls drop, the limit cuts");
        assert!(!b.key(&Key::Char('\u{1b}')).changed);
        assert!(!b.key(&Key::Paste(String::new())).changed);
    }

    #[test]
    fn select_all_is_replaced_by_typing_and_cleared_by_backspace() {
        let mut b = focused_box("hello");
        assert!(b.key(&Key::SelectAll).consumed && b.is_select_all());
        b.key(&Key::Char('x'));
        assert_eq!((b.text(), b.is_select_all()), ("x", false));
        typed(&mut b, "yz");
        b.key(&Key::SelectAll);
        assert!(b.key(&Key::Backspace).changed);
        assert_eq!((b.text(), b.caret()), ("", 0));
        typed(&mut b, "abc");
        b.key(&Key::SelectAll);
        assert!(b.key(&Key::Paste("pasted".into())).changed);
        assert_eq!(b.text(), "pasted");
        b.key(&Key::SelectAll);
        assert!(b.key(&Key::Delete).changed && b.is_empty());
        b.key(&Key::SelectAll);
        assert!(!b.is_select_all(), "nothing to select in an empty box");
    }

    #[test]
    fn arrows_end_a_selection_at_its_edges() {
        let mut b = focused_box("abc");
        b.key(&Key::SelectAll);
        b.key(&Key::Left);
        assert_eq!((b.caret(), b.is_select_all()), (0, false));
        b.key(&Key::SelectAll);
        b.key(&Key::Right);
        assert_eq!((b.caret(), b.is_select_all()), (3, false));
    }

    #[test]
    fn escape_clears_and_blurs_and_enter_only_blurs() {
        let mut b = focused_box("abc");
        let out = b.key(&Key::Escape);
        assert_eq!((out.consumed, out.changed, b.is_focused(), b.text()), (true, true, false, ""));
        let mut b = focused_box("abc");
        let out = b.key(&Key::Enter);
        assert_eq!((out.consumed, out.changed, b.is_focused(), b.text()), (true, false, false, "abc"));
        let mut b = focused_box("abc");
        assert!(!b.key(&Key::Up).consumed && !b.key(&Key::PageDown).consumed, "the list keys pass through");
    }

    #[test]
    fn clear_and_set_text() {
        let mut b = focused_box("abc");
        assert!(b.clear());
        assert!(!b.clear());
        assert!(b.set_text("new\ntext"));
        assert_eq!((b.text(), b.caret()), ("new text", 8));
        assert!(!b.set_text("new text"));
    }

    #[test]
    fn press_focuses_places_the_caret_and_double_press_selects_all() {
        let mut b = SearchBox::default();
        b.set_text("abcdef");
        assert!(b.press(true, 1., 24., W), "inside");
        assert!(b.is_focused());
        assert_eq!(b.caret(), 2, "24 px is nearest the gap after 2 characters of 10 px");
        assert!(b.press(true, 1.2, 55., W));
        assert!(b.is_select_all(), "a quick second press on a focused box selects all");
        assert!(b.press(true, 2., 5., W));
        assert!(!b.is_select_all(), "a slow press only places the caret");
        assert_eq!(b.caret(), 1);
        assert!(!b.press(false, 2.1, 0., W));
        assert!(!b.is_focused(), "a press outside blurs");
        assert_eq!(b.text(), "abcdef");
        let mut empty = SearchBox::default();
        empty.press(true, 0., 0., W);
        empty.press(true, 0.1, 0., W);
        assert!(!empty.is_select_all(), "an empty box selects nothing");
    }

    #[test]
    fn caret_at_snaps_to_the_nearest_gap() {
        let b = focused_box("abc");
        for (x, caret) in [(-5., 0), (4., 0), (6., 1), (14., 1), (16., 2), (26., 3), (900., 3)] {
            assert_eq!(b.caret_at(x, W), caret, "x {x}");
        }
    }

    fn geom(rows: f32, search: bool) -> ListGeometry {
        ListGeometry::new(Rect::new(100., 50., 300., 20. * rows + if search { 29. } else { 0. }), 20., search)
    }

    fn list(count: u32, rows: f32) -> (VirtualSearchList, ListGeometry) {
        let g = geom(rows, false);
        let mut l = VirtualSearchList::new(count, false);
        l.resolve(&g);
        (l, g)
    }

    #[test]
    fn geometry_splits_search_view_and_bar() {
        let g = geom(5., true);
        let s = g.search.unwrap();
        assert_eq!((s.x, s.y, s.w, s.h), (100., 50., 300., 26.));
        assert_eq!(g.view.y, s.bottom() + 3.);
        assert_eq!(g.view.right(), g.bar.x);
        assert_eq!(g.bar.right(), 400.);
        assert_eq!((g.page_rows(), g.drawn_rows()), (5, 5));
        assert_eq!(g.slot_at([150., g.view.y + 41.]), Some(2));
        assert_eq!(g.slot_at([g.bar.x + 1., g.view.y + 5.]), None, "the bar is not a row");
        let cut = ListGeometry::new(Rect::new(0., 0., 100., 50.), 20., false);
        assert_eq!((cut.page_rows(), cut.drawn_rows()), (2, 3));
        assert_eq!(ListGeometry::new(Rect::new(0., 0., 100., 5.), 20., false).page_rows(), 1, "at least one row");
    }

    #[test]
    fn scroll_clamps_to_the_ends() {
        let (mut l, _) = list(10, 4.);
        assert_eq!(l.page_rows(), 4);
        l.set_first(100);
        assert_eq!(l.first_visible(), 6, "10 rows, 4 in view: the last first row is 6");
        l.scroll_by(-100);
        assert_eq!(l.first_visible(), 0);
        l.wheel(-1);
        assert_eq!(l.first_visible(), 3, "a notch down is three rows");
        l.wheel(-5);
        assert_eq!(l.first_visible(), 6);
        l.wheel(1);
        assert_eq!(l.first_visible(), 3);
        l.wheel(10);
        assert_eq!(l.first_visible(), 0);
        let scrolls = [6, 0, 3, 6, 3, 0].map(|n| ListEvent::Scroll { first_visible: n });
        assert_eq!(l.take_events(), scrolls, "only real changes report, in order");
    }

    #[test]
    fn a_list_shorter_than_its_view_never_scrolls() {
        let (mut l, g) = list(3, 8.);
        l.wheel(-4);
        l.set_first(2);
        assert_eq!(l.first_visible(), 0);
        assert!(l.thumb(&g).is_none());
        let empty = VirtualSearchList::new(0, false);
        assert_eq!(empty.window(&g), 0..0);
    }

    #[test]
    fn set_count_keeps_first_and_selection_in_range() {
        let (mut l, _) = list(100, 4.);
        l.set_first(90);
        l.select(95, false);
        l.set_count(50);
        assert_eq!((l.first_visible(), l.selected()), (46, None));
        l.select(10, false);
        l.set_count(50);
        assert_eq!(l.selected(), Some(10));
        l.set_count(0);
        assert_eq!((l.first_visible(), l.selected()), (0, None));
    }

    #[test]
    fn keyboard_moves_the_selection_and_scrolls_to_keep_it_in_view() {
        let (mut l, _) = list(20, 4.);
        assert!(l.key(&Key::Down));
        assert_eq!(l.selected(), Some(0), "the first step selects the first visible row");
        for _ in 0..5 {
            l.key(&Key::Down);
        }
        assert_eq!((l.selected(), l.first_visible()), (Some(5), 2), "row 5 is the last of rows 2..6");
        l.key(&Key::Up);
        assert_eq!((l.selected(), l.first_visible()), (Some(4), 2));
        l.key(&Key::PageDown);
        assert_eq!((l.selected(), l.first_visible()), (Some(8), 5));
        l.key(&Key::End);
        assert_eq!((l.selected(), l.first_visible()), (Some(19), 16));
        l.key(&Key::Down);
        assert_eq!(l.selected(), Some(19), "no step past the end");
        l.key(&Key::PageUp);
        assert_eq!(l.selected(), Some(15));
        l.key(&Key::Home);
        assert_eq!((l.selected(), l.first_visible()), (Some(0), 0));
        assert!(!l.key(&Key::Char('a')) && !l.key(&Key::Backspace), "text keys are not the list's without a focused search");
    }

    #[test]
    fn keyboard_select_reports_changes_and_a_click_always_reports() {
        let (mut l, g) = list(10, 4.);
        l.key(&Key::Down);
        l.key(&Key::Up);
        let events = l.take_events();
        assert_eq!(events, vec![ListEvent::Select { index: 0 }], "an unchanged selection is silent");
        let row2 = [g.view.x + 5., g.view.y + 50.];
        l.update(&g, &press_at(row2), 0., W);
        l.update(&g, &release_at(row2), 0.1, W);
        l.update(&g, &press_at(row2), 1., W);
        assert_eq!(l.take_events(), vec![ListEvent::Select { index: 2 }, ListEvent::Select { index: 2 }]);
        assert_eq!(l.selected(), Some(2));
    }

    #[test]
    fn pointer_hover_click_and_wheel_use_the_row_under_the_cursor() {
        let (mut l, g) = list(30, 4.);
        let over = |row: f32| Input { cursor: [g.view.x + 5., g.view.y + 20. * row + 5.], ..Default::default() };
        assert!(l.update(&g, &over(1.), 0., W));
        assert_eq!(l.hovered(), Some(1));
        let wheel = Input { wheel: -1, ..over(1.) };
        assert!(l.update(&g, &wheel, 0., W), "the wheel on the list is taken");
        assert_eq!((l.first_visible(), l.hovered()), (3, Some(4)), "after the scroll the hover is the row now under the cursor");
        let away = Input { cursor: [5., 5.], wheel: -1, ..Default::default() };
        assert!(!l.update(&g, &away, 0., W), "away from the list nothing is taken");
        assert_eq!((l.first_visible(), l.hovered()), (3, None));
        let below = Input { cursor: [g.view.x + 5., g.view.bottom() + 40.], ..Default::default() };
        l.update(&g, &below, 0., W);
        assert_eq!(l.hovered(), None);
    }

    #[test]
    fn hover_never_names_a_row_past_the_count() {
        let (mut l, g) = list(2, 4.);
        l.update(&g, &Input { cursor: [g.view.x + 5., g.view.y + 70.], ..Default::default() }, 0., W);
        assert_eq!(l.hovered(), None);
        l.update(&g, &press_at([g.view.x + 5., g.view.y + 70.]), 0., W);
        assert_eq!(l.selected(), None, "a click below the last row selects nothing");
    }

    #[test]
    fn scroll_bar_thumb_drags_and_track_press_jumps() {
        let (mut l, g) = list(100, 10.);
        let thumb = l.thumb(&g).unwrap();
        assert_eq!(thumb.y, g.bar.y);
        assert!((thumb.h - g.bar.h * 0.1).abs() < 1., "ten of 100 rows: a tenth of the track");
        let grab = [thumb.x + 2., thumb.y + 2.];
        l.update(&g, &press_at(grab), 0., W);
        let drag = Input { cursor: [grab[0], grab[1] + 40.], down: true, ..Default::default() };
        assert!(l.update(&g, &drag, 0., W), "a bar drag is taken");
        let first = l.first_visible();
        assert!(first > 0 && first < 90, "{first}");
        let far = Input { cursor: [grab[0], 10_000.], down: true, ..Default::default() };
        assert!(l.update(&g, &far, 0., W), "a drag out of the list is still taken");
        assert_eq!(l.first_visible(), 90, "the drag clamps to the last first row");
        l.update(&g, &release_at([0., 0.]), 0., W);
        l.update(&g, &Input { cursor: [0., 0.], down: true, ..Default::default() }, 0., W);
        assert_eq!(l.first_visible(), 90, "released: no more drag");
        l.set_first(0);
        let mid = [g.bar.x + 2., g.bar.y + g.bar.h * 0.5];
        l.update(&g, &release_at(mid), 0., W);
        l.update(&g, &press_at(mid), 0., W);
        assert!((l.first_visible() as i64 - 45).abs() <= 5, "a track press centres the thumb there: {}", l.first_visible());
    }

    #[test]
    fn search_filter_resets_the_view_and_reports_the_text() {
        let g = geom(4., true);
        let sr = g.search.unwrap();
        let mut l = VirtualSearchList::new(100, true);
        l.resolve(&g);
        l.set_first(40);
        l.select(42, false);
        l.take_events();
        assert!(!l.key(&Key::Char('a')), "unfocused: not the list's");
        l.update(&g, &press_at([sr.x + 20., sr.y + 5.]), 0., W);
        assert!(l.search_focused());
        assert!(l.key(&Key::Char('a')));
        assert_eq!(l.search_text(), "a");
        assert_eq!((l.first_visible(), l.selected()), (0, None), "the rows differ now: back to the top, nothing selected");
        assert_eq!(l.take_events(), vec![ListEvent::Scroll { first_visible: 0 }, ListEvent::Filter { text: "a".into() }]);
        l.set_count(7);
        assert_eq!(l.count(), 7);
        l.key(&Key::Down);
        assert_eq!(l.selected(), Some(0), "arrows still move the selection while typing");
        assert!(l.search_focused());
        l.take_events();
        l.key(&Key::SelectAll);
        l.key(&Key::Char('b'));
        assert_eq!(l.search_text(), "b");
        assert_eq!(l.take_events(), vec![ListEvent::Filter { text: "b".into() }]);
        assert!(l.key(&Key::Escape));
        assert_eq!((l.search_text(), l.search_focused()), ("", false));
        assert_eq!(l.take_events(), vec![ListEvent::Filter { text: String::new() }]);
    }

    #[test]
    fn programmatic_search_text_and_enable() {
        let mut l = VirtualSearchList::new(10, false);
        assert!(!l.set_search_text("x"), "no search box, nothing to set");
        l.set_search_enabled(true);
        assert!(l.set_search_text("abc"));
        assert!(!l.set_search_text("abc"));
        assert_eq!(l.take_events(), vec![ListEvent::Filter { text: "abc".into() }]);
        l.set_search_enabled(true);
        assert_eq!(l.search_text(), "abc", "enabling again keeps the text");
        assert!(l.clear_search());
        l.set_search_enabled(false);
        assert!(l.search().is_none());
    }

    #[test]
    fn a_press_away_from_the_search_box_blurs_it() {
        let g = geom(4., true);
        let mut l = VirtualSearchList::new(10, true);
        l.update(&g, &press_at([g.search.unwrap().x + 5., g.search.unwrap().y + 5.]), 0., W);
        assert!(l.search_focused());
        l.update(&g, &press_at([g.view.x + 5., g.view.y + 5.]), 1., W);
        assert!(!l.search_focused());
        assert_eq!(l.selected(), Some(0));
    }

    const BG: [f32; 4] = [0., 0., 1., 1.];
    const SEL: [f32; 4] = [1., 0., 0., 1.];
    const HOVER: [f32; 4] = [0., 1., 0., 1.];

    fn flat_theme() -> ListTheme {
        ListTheme { bg: BG, row_hover: HOVER, row_selected: SEL, bar_track: [0.; 4], bar_thumb: [1., 1., 0., 1.], search: SearchTheme::default() }
    }

    #[test]
    fn draw_calls_the_row_callback_for_the_visible_rows_only() {
        let mut h = Harness::new();
        let g = geom(5., false);
        let mut l = VirtualSearchList::new(90_000, false);
        l.set_first(1234);
        let style = Style::new(Face::Exocet, 20., [1.; 4]);
        let mut seen = Vec::new();
        let list = h.frame(&idle(), 800, 450, |ui| {
            l.draw(ui, &g, &flat_theme(), "", &style, |_, c| seen.push(c.index));
        });
        assert_eq!(seen, (1234..1239).collect::<Vec<u32>>());
        assert!(list.quads.len() < 10, "background and bar only, no per-row quads without a callback: {}", list.quads.len());
    }

    #[test]
    fn raster_shows_selection_hover_and_background_in_the_right_rows() {
        let mut h = Harness::new();
        let g = geom(5., false);
        let mut l = VirtualSearchList::new(50, false);
        l.update(&g, &press_at([g.view.x + 5., g.view.y + 45.]), 0., W);
        l.update(&g, &Input { cursor: [g.view.x + 5., g.view.y + 5.], ..Default::default() }, 0., W);
        let style = Style::new(Face::Exocet, 20., [1.; 4]);
        let list = h.frame(&idle(), 800, 450, |ui| l.draw(ui, &g, &flat_theme(), "", &style, |_, _| {}));
        let px = h.render(&list, 800, 450);
        let at = |slot: f32| pixel(&px, 800, g.view.x + 200., g.view.y + 20. * slot + 10.);
        assert_eq!(at(0.), [0, 255, 0, 255], "hovered row");
        assert_eq!(at(1.), [0, 0, 255, 255], "plain row");
        assert_eq!(at(2.), [255, 0, 0, 255], "selected row");
        assert_eq!(pixel(&px, 800, g.view.x + 200., g.view.bottom() + 5.)[3], 0, "nothing below the view");
        let thumb = l.thumb(&g).unwrap();
        assert_eq!(pixel(&px, 800, thumb.x + 1., thumb.y + 1.), [255, 255, 0, 255], "scroll thumb");
    }

    #[test]
    fn raster_clips_a_cut_last_row_to_the_view() {
        let mut h = Harness::new();
        let g = ListGeometry::new(Rect::new(100., 50., 300., 50.), 20., false);
        let mut l = VirtualSearchList::new(10, false);
        let style = Style::new(Face::Exocet, 20., [1.; 4]);
        let mut n = 0;
        let list = h.frame(&idle(), 800, 450, |ui| {
            l.draw(ui, &g, &flat_theme(), "", &style, |ui, c| {
                n += 1;
                ui.fill(c.rect, [1., 1., 1., 1.]);
            })
        });
        assert_eq!(n, 3, "two whole rows and the cut one");
        let px = h.render(&list, 800, 450);
        assert_eq!(pixel(&px, 800, 150., 98.)[3], 255, "the cut row shows");
        assert_eq!(pixel(&px, 800, 150., 101.)[3], 0, "but not below the view");
    }

    #[test]
    fn raster_search_box_shows_hint_text_caret_and_selection() {
        let mut h = Harness::new();
        let r = Rect::new(20., 20., 300., 40.);
        let style = Style::new(Face::Exocet, 24., [1.; 4]);
        let theme = SearchTheme { fill: [0., 0., 0., 1.], border: [0., 0., 1., 1.], border_focused: [1., 0., 0., 1.], hint: [0., 1., 0., 1.], select: [1., 0., 1., 1.] };
        let lit = |px: &[u8], pred: &dyn Fn([u8; 4]) -> bool| {
            let inner = SearchBox::inner(r);
            (inner.x as u32..inner.right() as u32).any(|x| (inner.y as u32..inner.bottom() as u32).any(|y| pred(pixel(px, 1280, x as f32, y as f32))))
        };
        let mut b = SearchBox::default();
        let list = h.frame(&idle(), 1280, 720, |ui| b.draw(ui, r, &style, "hint", &theme));
        let px = h.render(&list, 1280, 720);
        assert!(lit(&px, &|p| p[1] > 150 && p[0] < 100), "hint pixels are the hint colour");
        assert_eq!(pixel(&px, 1280, 20., 40.), [0, 0, 255, 255], "unfocused frame");
        b.focus();
        typed(&mut b, "ab");
        let list = h.frame(&idle(), 1280, 720, |ui| b.draw(ui, r, &style, "hint", &theme));
        let px = h.render(&list, 1280, 720);
        assert_eq!(pixel(&px, 1280, 20., 40.), [255, 0, 0, 255], "focused frame");
        assert!(!lit(&px, &|p| p[1] > 150 && p[0] < 100), "no hint once there is text");
        assert!(lit(&px, &|p| p[0] > 200 && p[1] > 200), "text and caret are white");
        b.key(&Key::SelectAll);
        let list = h.frame(&idle(), 1280, 720, |ui| b.draw(ui, r, &style, "hint", &theme));
        let px = h.render(&list, 1280, 720);
        assert!(lit(&px, &|p| p[0] > 150 && p[2] > 150 && p[1] < 100), "selection highlight");
    }

    #[test]
    fn search_text_scrolls_to_keep_the_caret_in_view() {
        let mut h = Harness::new();
        let r = Rect::new(0., 0., 120., 30.);
        let style = Style::new(Face::Exocet, 20., [1.; 4]);
        let mut b = focused_box(&"w".repeat(40));
        h.frame(&idle(), 1280, 720, |ui| b.draw(ui, r, &style, "", &SearchTheme::default()));
        assert!(b.scroll_px() > 100., "{}", b.scroll_px());
        b.key(&Key::Home);
        h.frame(&idle(), 1280, 720, |ui| b.draw(ui, r, &style, "", &SearchTheme::default()));
        assert_eq!(b.scroll_px(), 0.);
    }

    #[test]
    fn ninety_thousand_rows_cost_the_visible_rows_only() {
        let mut h = Harness::new();
        let g = ListGeometry::new(Rect::new(40., 40., 600., 420.), 28., true);
        let theme = flat_theme();
        let style = Style::new(Face::Exocet, 18., [1.; 4]);
        let mut small = VirtualSearchList::new(60, true);
        let mut big = VirtualSearchList::new(90_000, true);
        let mut calls = 0u32;
        let run = |h: &mut Harness, l: &mut VirtualSearchList, input: &Input, calls: &mut u32| {
            let t = Instant::now();
            let list = h.frame(input, 800, 600, |ui| {
                l.update(&g, input, 0., &|s| s.len() as f32 * 8.);
                l.draw(ui, &g, &theme, "", &style, |ui, c| {
                    *calls += 1;
                    ui.fill(Rect::new(c.rect.x + 4., c.rect.y + 4., 40., c.rect.h - 8.), [1., 1., 1., 1.]);
                    ui.text("Row", &style, c.rect);
                });
            });
            (t.elapsed(), list.quads.len())
        };
        let wheel = |n| Input { cursor: [200., 200.], wheel: n, dt: 1. / 60., ..Default::default() };
        // warm the glyph atlas and the allocator on both lists
        run(&mut h, &mut small, &wheel(0), &mut calls);
        run(&mut h, &mut big, &wheel(0), &mut calls);
        let mut best = std::time::Duration::MAX;
        let mut quads = 0;
        let mut checked = 0u32;
        for i in 0..400 {
            let n = if i % 2 == 0 { -3 } else { 2 };
            calls = 0;
            let (t, q) = run(&mut h, &mut big, &wheel(n), &mut calls);
            assert!(calls <= g.drawn_rows(), "frame {i}: {calls} row callbacks for {} visible rows", g.drawn_rows());
            checked += calls;
            best = best.min(t);
            quads = q;
        }
        assert!(checked >= 400 * g.drawn_rows() / 2);
        assert!(quads < 2000, "bounded quads: {quads}");
        assert!(big.first_visible() >= 600, "scrolled deep into the list: {}", big.first_visible());
        assert!(best.as_micros() < 1000, "a 90,000 row frame took {best:?} at best (limit 1 ms)");
        // jumping to the end and back touches no rows between
        for first in [89_999, 0, 45_000] {
            big.set_first(first);
            calls = 0;
            run(&mut h, &mut big, &wheel(0), &mut calls);
            assert!(calls <= g.drawn_rows());
        }
        assert_eq!(big.first_visible(), 45_000);
    }

    #[test]
    fn scrolling_work_does_not_grow_with_the_row_count() {
        let g = ListGeometry::new(Rect::new(0., 0., 400., 300.), 20., false);
        let wheel = |n| Input { cursor: [50., 50.], wheel: n, ..Default::default() };
        let cost = |count: u32| {
            let mut l = VirtualSearchList::new(count, false);
            let t = Instant::now();
            for i in 0..2000 {
                l.update(&g, &wheel(if i % 2 == 0 { -1 } else { 1 }), 0., W);
                l.take_events();
            }
            t.elapsed()
        };
        let (a, b) = (cost(100), cost(u32::MAX));
        assert!(b < a * 20 + std::time::Duration::from_millis(5), "scroll cost grew with the count: {a:?} -> {b:?}");
    }
}
