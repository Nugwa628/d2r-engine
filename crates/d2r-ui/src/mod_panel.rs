//! Renderer and input handler for the declarative `d2_mod::ui_abi` panel trees, emitting `PanelEvent`s.
use crate::assets::{Face, UiMode};
use crate::draw::Rect;
use crate::search_list::{Key, ListEvent, ListGeometry, ListTheme, RowCtx, SearchBox, SearchTheme, VirtualSearchList};
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{Frames, Input, Look, Ui, WINDOW_SHEET};
use d2_mod::ui_abi::{PanelEvent, PanelEventKind, PanelNode, PanelRow};
use std::collections::{BTreeMap, HashMap, VecDeque};

pub const CHROME_WINDOW_SHEET: &str = WINDOW_SHEET;
pub const CHROME_CLOSE_SHEET: &str = "PANEL\\closebtn_4x";
pub const CHROME_BUTTON_SHEET: &str = "PANEL\\Modals\\ModalButton";
pub const CLASSIC_CLOSE_SHEET: &str = "PANEL\\buysellbtn";
pub const CLASSIC_BUTTON_NARROW_SHEET: &str = "FrontEnd\\OkCancelButtonBlank";
pub const CLASSIC_BUTTON_MEDIUM_SHEET: &str = "FrontEnd\\MediumButtonBlank";
pub const CLASSIC_BUTTON_WIDE_SHEET: &str = "FrontEnd\\WideButtonBlank";
pub const CLASSIC_MAX_W: f32 = 760.;
pub const CLASSIC_MAX_H: f32 = 502.;
pub(crate) const CLASSIC_UNIT_SCALE: f32 = 0.40;

pub(crate) fn classic_px_per_unit(mode: UiMode) -> f32 {
    CLASSIC_UNIT_SCALE * mode.scale()
}

fn fill_border(ui: &mut Ui, rect: Rect, edge: f32, color: [f32; 4]) {
    let e = edge.max(1.).min(rect.w * 0.5).min(rect.h * 0.5);
    for b in [
        Rect::new(rect.x, rect.y, rect.w, e),
        Rect::new(rect.x, rect.bottom() - e, rect.w, e),
        Rect::new(rect.x, rect.y, e, rect.h),
        Rect::new(rect.right() - e, rect.y, e, rect.h),
    ] {
        ui.fill(b, color);
    }
}

pub(crate) fn paint_window_chrome(ui: &mut Ui, window: Rect, title_bar: Rect, theme: &PanelTheme, k: f32) -> bool {
    let edge = if ui.mode.is_classic() {
        (ui.mode.scale() * 2.).round().clamp(1., 3.)
    } else {
        (k * 3.).round().max(1.)
    };
    if let Some(sheet) = ui.sheet(CHROME_WINDOW_SHEET) {
        if sheet.frame_w >= 160 && sheet.h >= 160 {
            let (sw, sh) = (sheet.frame_w as f32, sheet.h as f32);
            let sb = 64.;
            let db = (k * 36.).round().clamp(6., (window.w * 0.25).min(window.h * 0.25));
            let sx = [0., sb, sw - sb, sw];
            let sy = [0., sb, sh - sb, sh];
            let dx = [window.x, window.x + db, window.right() - db, window.right()];
            let dy = [window.y, window.y + db, window.bottom() - db, window.bottom()];
            for j in 0..3 {
                for i in 0..3 {
                    let dst = Rect::new(dx[i], dy[j], (dx[i + 1] - dx[i]).max(0.), (dy[j + 1] - dy[j]).max(0.));
                    ui.image_part(&sheet, 0, [sx[i], sy[j], sx[i + 1] - sx[i], sy[j + 1] - sy[j]], dst, [1.; 4]);
                }
            }
        } else {
            ui.image_in(&sheet, 0, window, [1.; 4]);
        }
        ui.fill(title_bar, [0.04, 0.03, 0.02, 0.55]);
        ui.fill(Rect::new(window.x + edge, title_bar.bottom() - edge.min(2.), (window.w - 2. * edge).max(0.), edge.min(2.)), theme.border);
        return true;
    }
    ui.fill(window, theme.window);
    ui.fill(title_bar, theme.title_bar);
    fill_border(ui, window, edge, theme.border);
    if ui.mode.is_classic() {
        let sep = ui.mode.scale().round().max(1.);
        ui.fill(Rect::new(window.x + edge, title_bar.bottom() - sep, (window.w - 2. * edge).max(0.), sep), theme.border);
        let inner = Rect::new(window.x + edge, window.y + edge, (window.w - 2. * edge).max(0.), (window.h - 2. * edge).max(0.));
        if inner.w > 4. && inner.h > 4. {
            fill_border(ui, inner, sep, [theme.border[0] * 0.55, theme.border[1] * 0.55, theme.border[2] * 0.55, 0.85]);
        }
    }
    false
}

pub(crate) fn paint_close_chrome(ui: &mut Ui, rect: Rect, hovered: bool, pressed: bool, theme: &PanelTheme, style: &Style) -> bool {
    if let Some(sheet) = ui.sheet(CHROME_CLOSE_SHEET) {
        let look = if pressed { Look::Pressed } else if hovered { Look::Hovered } else { Look::Normal };
        ui.image_in(&sheet, Frames::default().of(look), rect, [1.; 4]);
        return true;
    }
    if ui.mode.is_classic()
        && let Some(sheet) = ui.sheet(CLASSIC_CLOSE_SHEET)
    {
        let frame = if pressed { 11 } else { 10 };
        ui.image_in(&sheet, frame, rect, [1.; 4]);
        return true;
    }
    let fill = if pressed { theme.button_pressed } else if hovered { theme.button_hover } else { theme.title_bar };
    ui.fill(rect, fill);
    if ui.mode.is_classic() {
        fill_border(ui, rect, ui.mode.scale().round().max(1.), theme.border);
    }
    ui.text("X", &style.align(HAlign::Center, VAlign::Center), rect);
    false
}

fn classic_button_candidates(w_ref: f32) -> [&'static str; 3] {
    if w_ref <= 112. {
        [CLASSIC_BUTTON_NARROW_SHEET, CLASSIC_BUTTON_MEDIUM_SHEET, CLASSIC_BUTTON_WIDE_SHEET]
    } else if w_ref <= 200. {
        [CLASSIC_BUTTON_MEDIUM_SHEET, CLASSIC_BUTTON_NARROW_SHEET, CLASSIC_BUTTON_WIDE_SHEET]
    } else {
        [CLASSIC_BUTTON_WIDE_SHEET, CLASSIC_BUTTON_MEDIUM_SHEET, CLASSIC_BUTTON_NARROW_SHEET]
    }
}

pub(crate) fn paint_button_chrome(
    ui: &mut Ui, rect: Rect, enabled: bool, hovered: bool, pressed: bool, selected: bool, fallback_fill: [f32; 4],
) -> bool {
    if ui.mode.is_classic() {
        if rect.w <= 0. || rect.h <= 0. {
            return false;
        }
        let w_ref = rect.w / ui.mode.scale().max(f32::EPSILON);
        for name in classic_button_candidates(w_ref) {
            let Some(sheet) = ui.sheet(name) else { continue };
            let tint = if !enabled {
                [0.65, 0.65, 0.65, 0.9]
            } else if selected {
                [1.15, 1.06, 0.85, 1.]
            } else if hovered {
                [1.08, 1.04, 0.96, 1.]
            } else {
                [1.; 4]
            };
            // WideButtonBlank DC6 stores left (256px) + right (16px) pieces in consecutive frame pairs.
            let two_piece = name == CLASSIC_BUTTON_WIDE_SHEET
                && sheet.frames >= 4
                && sheet.frame_size(1).0 < sheet.frame_size(0).0;
            if two_piece {
                let base = if pressed && enabled { 2 } else { 0 };
                if rect.w < 2. {
                    ui.image_in(&sheet, base, rect, tint);
                } else {
                    let (w0, _) = sheet.frame_size(base);
                    let (w1, _) = sheet.frame_size(base + 1);
                    let total = (w0 + w1).max(1) as f32;
                    let split = (rect.w * w0 as f32 / total).round().clamp(1., rect.w - 1.);
                    ui.image_in(&sheet, base, Rect::new(rect.x, rect.y, split, rect.h), tint);
                    ui.image_in(&sheet, base + 1, Rect::new(rect.x + split, rect.y, rect.w - split, rect.h), tint);
                }
            } else {
                let frame = if pressed && enabled && sheet.frames >= 2 { 1 } else { 0 };
                ui.image_in(&sheet, frame, rect, tint);
            }
            return true;
        }
        ui.fill(rect, fallback_fill);
        let border = if !enabled {
            [0.25, 0.23, 0.20, 0.85]
        } else if selected || hovered {
            [1., 215. / 255., 80. / 255., 1.]
        } else {
            [150. / 255., 130. / 255., 80. / 255., 1.]
        };
        fill_border(ui, rect, ui.mode.scale().round().max(1.), border);
        return false;
    }
    let Some(sheet) = ui.sheet(CHROME_BUTTON_SHEET) else {
        ui.fill(rect, fallback_fill);
        return false;
    };
    let look = if !enabled {
        Look::Disabled
    } else if pressed {
        Look::Pressed
    } else if hovered || selected {
        Look::Hovered
    } else {
        Look::Normal
    };
    let frame = Frames::default().of(look);
    let tint = if !enabled {
        [0.72, 0.72, 0.72, 0.9]
    } else if selected {
        [1.12, 1.04, 0.88, 1.]
    } else {
        [1.; 4]
    };
    if sheet.frame_w >= 96 {
        let (sw, sh) = (sheet.frame_w as f32, sheet.h as f32);
        let cap = (sw * 0.14).min(36.);
        let dcap = (cap * (rect.h / sh.max(1.))).min(rect.w * 0.3);
        let sx = [0.5, cap, sw - cap, sw - 0.5];
        let dx = [rect.x, rect.x + dcap, rect.right() - dcap, rect.right()];
        for i in 0..3 {
            let dst = Rect::new(dx[i], rect.y, (dx[i + 1] - dx[i]).max(0.), rect.h);
            ui.image_part(&sheet, frame, [sx[i], 0., (sx[i + 1] - sx[i]).max(1.), sh], dst, tint);
        }
    } else {
        ui.image_in(&sheet, frame, rect, tint);
    }
    true
}

/// Panel units of a window, a tab bar, a button and a text line (the tree's `w`, `h` and `row_height` use the same units).
mod units {
    pub const TITLE_H: f32 = 64.;
    pub const PAD: f32 = 20.;
    pub const GAP: f32 = 14.;
    pub const TAB_H: f32 = 56.;
    pub const TAB_PAD: f32 = 24.;
    pub const TAB_GAP: f32 = 6.;
    pub const BUTTON_H: f32 = 60.;
    pub const BUTTON_PAD: f32 = 32.;
    pub const INPUT_H: f32 = 60.;
    pub const INPUT_MIN_W: f32 = 240.;
    pub const LINE_H: f32 = 40.;
    pub const TEXT_PT: f32 = 26.;
    pub const TITLE_PT: f32 = 30.;
    pub const MIN_LIST_ROWS: f32 = 3.;
    pub const MIN_ROW_H: f32 = 16.;
    pub const MAX_ROW_H: f32 = 400.;
    pub const DEFAULT_ROW_H: f32 = 40.;
    pub const ROW_PAD: f32 = 12.;
    pub const MARGIN: f32 = 16.;
    pub const DEFAULT_W: f32 = 900.;
    pub const DEFAULT_H: f32 = 700.;
}

/// Rows per storage chunk of a list, and the chunks kept (the ones nearest the view survive).
pub const CHUNK_ROWS: u32 = 64;
pub const MAX_CHUNKS: usize = 512;

/// Which layout scale a panel is drawn at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelScale {
    /// The HD overlay scale: output height / 2160 pixels per panel unit.
    #[default]
    Hd,
    /// The classic overlay: the same panel units on a 480 line canvas scaled by whole factors, every rectangle on whole pixels.
    Classic,
}

impl PanelScale {
    pub fn px_per_unit(self, screen_h: f32) -> f32 {
        match self {
            PanelScale::Hd => screen_h / 2160.,
            PanelScale::Classic => (screen_h / 480.).floor().max(1.) * 480. / 2160.,
        }
    }
}

/// Colours and face of a panel.
#[derive(Clone, Copy, Debug)]
pub struct PanelTheme {
    pub face: Face,
    pub window: [f32; 4],
    pub border: [f32; 4],
    pub title_bar: [f32; 4],
    pub text: [f32; 4],
    pub button: [f32; 4],
    pub button_hover: [f32; 4],
    pub button_pressed: [f32; 4],
    pub button_disabled: [f32; 4],
    pub tab: [f32; 4],
    pub tab_selected: [f32; 4],
    pub list: ListTheme,
}

impl Default for PanelTheme {
    fn default() -> Self {
        PanelTheme {
            face: Face::Exocet,
            window: [0.05, 0.05, 0.07, 0.96],
            border: [0.45, 0.37, 0.22, 1.],
            title_bar: [0.12, 0.10, 0.07, 1.],
            text: [0.9, 0.87, 0.78, 1.],
            button: [0.2, 0.17, 0.12, 1.],
            button_hover: [0.32, 0.27, 0.17, 1.],
            button_pressed: [0.12, 0.10, 0.07, 1.],
            button_disabled: [0.1, 0.1, 0.1, 1.],
            tab: [0.1, 0.09, 0.07, 1.],
            tab_selected: [0.3, 0.25, 0.15, 1.],
            list: ListTheme::default(),
        }
    }
}

impl PanelTheme {
    /// The classic overlay draws with the Formal face and dark/gold chrome.
    pub fn classic() -> Self {
        let border = [150. / 255., 130. / 255., 80. / 255., 1.];
        let mut list = ListTheme::default();
        list.search = SearchTheme {
            fill: [0., 0., 0., 0.85],
            border,
            border_focused: [1., 215. / 255., 80. / 255., 1.],
            ..SearchTheme::default()
        };
        PanelTheme {
            face: Face::Formal,
            window: [0.03, 0.03, 0.04, 0.97],
            border,
            list,
            ..Default::default()
        }
    }
}

/// `0xRRGGBBAA` as a straight RGBA colour.
pub fn rgba_color(v: u32) -> [f32; 4] {
    [(v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, v as u8].map(|c| c as f32 / 255.)
}

// Layout

/// One drawn and clickable element of a laid-out panel (containers place their children and are not elements).
#[derive(Clone, Debug, PartialEq)]
pub enum Placed {
    Text { id: String, rect: Rect, lines: Vec<String>, rgba: u32 },
    Tabs { id: String, rect: Rect, labels: Vec<String>, rects: Vec<Rect> },
    List { id: String, geom: ListGeometry },
    Button { id: String, rect: Rect, label: String, enabled: bool },
    TextInput { id: String, rect: Rect, placeholder: String },
}

/// Which part of a list a point is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListPart {
    Search,
    /// view slot (0 = top row)
    Row(u32),
    Bar,
}

/// What lies under a point of a laid-out panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hit {
    Outside,
    /// the window background, title bar and text
    Window,
    Close,
    Tab { id: String, index: u16 },
    Button { id: String, enabled: bool },
    List { id: String, part: ListPart },
    TextInput { id: String },
}

/// A panel laid out for one screen size, in output pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelLayout {
    pub title: String,
    pub window: Rect,
    pub title_bar: Rect,
    pub close: Rect,
    pub body: Rect,
    pub items: Vec<Placed>,
    /// output pixels per panel unit
    pub k: f32,
}

impl PanelLayout {
    pub fn item(&self, id: &str) -> Option<&Placed> {
        self.items.iter().find(|p| match p {
            Placed::Text { id: i, .. }
            | Placed::Tabs { id: i, .. }
            | Placed::List { id: i, .. }
            | Placed::Button { id: i, .. }
            | Placed::TextInput { id: i, .. } => i == id,
        })
    }

    pub fn hit(&self, p: [f32; 2]) -> Hit {
        if !self.window.contains(p) {
            return Hit::Outside;
        }
        if self.close.contains(p) {
            return Hit::Close;
        }
        for item in &self.items {
            match item {
                Placed::Tabs { id, rects, .. } => {
                    if let Some(i) = rects.iter().position(|r| r.contains(p)) {
                        return Hit::Tab { id: id.clone(), index: i as u16 };
                    }
                }
                Placed::Button { id, rect, enabled, .. } if rect.contains(p) => return Hit::Button { id: id.clone(), enabled: *enabled },
                Placed::TextInput { id, rect, .. } if rect.contains(p) => return Hit::TextInput { id: id.clone() },
                Placed::List { id, geom } if geom.rect.contains(p) => {
                    let part = if geom.search.is_some_and(|s| s.contains(p)) {
                        ListPart::Search
                    } else if let Some(slot) = geom.slot_at(p) {
                        ListPart::Row(slot)
                    } else if geom.bar.contains(p) {
                        ListPart::Bar
                    } else {
                        return Hit::Window;
                    };
                    return Hit::List { id: id.clone(), part };
                }
                _ => {}
            }
        }
        Hit::Window
    }
}

#[derive(Clone, Copy)]
struct Size {
    w: f32,
    h: f32,
    flex_w: bool,
    flex_h: bool,
}

struct Lay<'a> {
    k: f32,
    snap: bool,
    measure: &'a dyn Fn(&str) -> f32,
}

fn row_height_units(h: f32) -> f32 {
    if h.is_finite() { h.clamp(units::MIN_ROW_H, units::MAX_ROW_H) } else { units::DEFAULT_ROW_H }
}

impl Lay<'_> {
    fn u(&self, v: f32) -> f32 {
        v * self.k
    }

    fn sn(&self, r: Rect) -> Rect {
        if self.snap { Rect::new(r.x.round(), r.y.round(), r.w.round().max(0.), r.h.round().max(0.)) } else { r }
    }

    fn row_px(&self, units_h: f32) -> f32 {
        let h = self.u(row_height_units(units_h));
        if self.snap { h.round().max(1.) } else { h }
    }

    fn wrap(&self, text: &str, width: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let mut line = String::new();
            for word in paragraph.split_whitespace() {
                if line.is_empty() {
                    line.push_str(word);
                } else if (self.measure)(&format!("{line} {word}")) <= width {
                    line.push(' ');
                    line.push_str(word);
                } else {
                    lines.push(std::mem::replace(&mut line, word.to_string()));
                }
            }
            lines.push(line);
        }
        lines
    }

    fn list_min_h(&self, row_h: f32, search: bool) -> f32 {
        let row = self.row_px(row_h);
        row * units::MIN_LIST_ROWS + if search { (row * 1.3).round() + (row * 0.15).round() } else { 0. }
    }

    fn size(&self, node: &PanelNode, avail_w: f32) -> Size {
        let gap = self.u(units::GAP);
        match node {
            PanelNode::Window { children, .. } => self.column_size(children, avail_w),
            PanelNode::Row { children, .. } => {
                let sizes: Vec<Size> = children.iter().map(|c| self.size(c, avail_w)).collect();
                let w = sizes.iter().map(|s| s.w).sum::<f32>() + gap * sizes.len().saturating_sub(1) as f32;
                Size {
                    w,
                    h: sizes.iter().map(|s| s.h).fold(0., f32::max),
                    flex_w: sizes.iter().any(|s| s.flex_w),
                    flex_h: sizes.iter().any(|s| s.flex_h),
                }
            }
            PanelNode::TextBlock { text, .. } => {
                let lines = self.wrap(text, avail_w);
                let w = lines.iter().map(|l| (self.measure)(l)).fold(0., f32::max).min(avail_w);
                Size { w, h: self.u(units::LINE_H) * lines.len() as f32, flex_w: false, flex_h: false }
            }
            PanelNode::Button { label, .. } => {
                Size { w: (self.measure)(label) + 2. * self.u(units::BUTTON_PAD), h: self.u(units::BUTTON_H), flex_w: false, flex_h: false }
            }
            PanelNode::TabBar { tabs, .. } => {
                let w = self.tab_widths(tabs, avail_w).iter().sum::<f32>();
                Size { w, h: self.u(units::TAB_H), flex_w: false, flex_h: false }
            }
            PanelNode::List { row_height, search, .. } => {
                Size { w: avail_w, h: self.list_min_h(*row_height, *search), flex_w: true, flex_h: true }
            }
            PanelNode::TextInput { .. } => {
                Size { w: self.u(units::INPUT_MIN_W).min(avail_w), h: self.u(units::INPUT_H), flex_w: true, flex_h: false }
            }
        }
    }

    fn column_size(&self, children: &[PanelNode], avail_w: f32) -> Size {
        let sizes: Vec<Size> = children.iter().map(|c| self.size(c, avail_w)).collect();
        let gap = self.u(units::GAP) * sizes.len().saturating_sub(1) as f32;
        Size {
            w: sizes.iter().map(|s| s.w).fold(0., f32::max),
            h: sizes.iter().map(|s| s.h).sum::<f32>() + gap,
            flex_w: sizes.iter().any(|s| s.flex_w),
            flex_h: sizes.iter().any(|s| s.flex_h),
        }
    }

    fn tab_widths(&self, tabs: &[String], avail_w: f32) -> Vec<f32> {
        let gaps = self.u(units::TAB_GAP) * tabs.len().saturating_sub(1) as f32;
        let mut w: Vec<f32> = tabs.iter().map(|t| (self.measure)(t) + 2. * self.u(units::TAB_PAD)).collect();
        let total: f32 = w.iter().sum::<f32>() + gaps;
        if total > avail_w && total > gaps {
            let f = ((avail_w - gaps) / (total - gaps)).max(0.);
            w.iter_mut().for_each(|v| *v *= f);
        }
        w
    }

    fn place_column(&self, children: &[PanelNode], rect: Rect, out: &mut Vec<Placed>) {
        let gap = self.u(units::GAP);
        let sizes: Vec<Size> = children.iter().map(|c| self.size(c, rect.w)).collect();
        let fixed = sizes.iter().filter(|s| !s.flex_h).map(|s| s.h).sum::<f32>() + gap * sizes.len().saturating_sub(1) as f32;
        let flex_n = sizes.iter().filter(|s| s.flex_h).count().max(1) as f32;
        let share = ((rect.h - fixed) / flex_n).max(0.);
        let mut y = rect.y;
        for (child, s) in children.iter().zip(&sizes) {
            let h = if s.flex_h { share } else { s.h };
            self.place(child, Rect::new(rect.x, y, rect.w, h), out);
            y += h + gap;
        }
    }

    fn place_row(&self, children: &[PanelNode], rect: Rect, out: &mut Vec<Placed>) {
        let gap = self.u(units::GAP);
        let sizes: Vec<Size> = children.iter().map(|c| self.size(c, rect.w)).collect();
        let gaps = gap * sizes.len().saturating_sub(1) as f32;
        let fixed_w: f32 = sizes.iter().filter(|s| !s.flex_w).map(|s| s.w).sum();
        let flex_w_n = sizes.iter().filter(|s| s.flex_w).count();
        let shrink = if fixed_w + gaps > rect.w && fixed_w > 0. {
            ((rect.w - gaps) / fixed_w).max(0.)
        } else {
            1.
        };
        let share = if flex_w_n > 0 { ((rect.w - fixed_w * shrink - gaps) / flex_w_n as f32).max(0.) } else { 0. };
        let any_flex_h = sizes.iter().any(|s| s.flex_h);
        let mut x = rect.x;
        for (child, s) in children.iter().zip(&sizes) {
            let x0 = x.min(rect.right());
            let max_w = (rect.right() - x0).max(0.);
            let w = (if s.flex_w { share } else { s.w * shrink }).min(max_w);
            let h = (if s.flex_h { rect.h } else { s.h }).min(rect.h);
            let y = if any_flex_h { rect.y } else { rect.y + ((rect.h - h) * 0.5).max(0.) };
            let child_rect = if self.snap {
                let sx = x0.round().min(rect.right().round());
                let sy = y.round().min(rect.bottom().round());
                let sr = (x0 + w).round().min(rect.right().round());
                let sb = (y + h).round().min(rect.bottom().round());
                Rect::new(sx, sy, (sr - sx).max(0.), (sb - sy).max(0.))
            } else {
                Rect::new(x0, y, w, h)
            };
            self.place(child, child_rect, out);
            x += w + gap;
        }
    }

    fn place(&self, node: &PanelNode, rect: Rect, out: &mut Vec<Placed>) {
        match node {
            PanelNode::Window { children, .. } => self.place_column(children, rect, out),
            PanelNode::Row { children, .. } => self.place_row(children, rect, out),
            PanelNode::TextBlock { id, text, rgba } => {
                let lines = self.wrap(text, rect.w);
                let h = (self.u(units::LINE_H) * lines.len() as f32).min(rect.h);
                out.push(Placed::Text { id: id.clone(), rect: self.sn(Rect::new(rect.x, rect.y, rect.w, h)), lines, rgba: *rgba });
            }
            PanelNode::Button { id, label, enabled } => {
                let w = ((self.measure)(label) + 2. * self.u(units::BUTTON_PAD)).min(rect.w);
                let r = self.sn(Rect::new(rect.x, rect.y, w, self.u(units::BUTTON_H).min(rect.h)));
                out.push(Placed::Button { id: id.clone(), rect: r, label: label.clone(), enabled: *enabled });
            }
            PanelNode::TabBar { id, tabs, .. } => {
                let mut x = rect.x;
                let mut rects = Vec::with_capacity(tabs.len());
                let tab_h = self.u(units::TAB_H).min(rect.h);
                for w in self.tab_widths(tabs, rect.w) {
                    rects.push(self.sn(Rect::new(x, rect.y, w, tab_h)));
                    x += w + self.u(units::TAB_GAP);
                }
                let r = self.sn(Rect::new(rect.x, rect.y, (x - rect.x - self.u(units::TAB_GAP)).max(0.), tab_h));
                out.push(Placed::Tabs { id: id.clone(), rect: r, labels: tabs.clone(), rects });
            }
            PanelNode::List { id, row_height, search, .. } => {
                let mut geom = ListGeometry::new(self.sn(rect), self.row_px(*row_height), *search);
                // Keep view and scrollbar snapped to whole rows so the last visible row never clips above status text.
                let whole_rows = (geom.view.h / geom.row_h).floor();
                if whole_rows >= 1. {
                    let snapped_h = whole_rows * geom.row_h;
                    geom.view.h = snapped_h;
                    geom.bar.h = snapped_h;
                }
                out.push(Placed::List { id: id.clone(), geom });
            }
            PanelNode::TextInput { id, placeholder, .. } => {
                let r = self.sn(Rect::new(rect.x, rect.y, rect.w, self.u(units::INPUT_H).min(rect.h)));
                out.push(Placed::TextInput { id: id.clone(), rect: r, placeholder: placeholder.clone() });
            }
        }
    }
}

/// Lays `root` out for `screen` pixels (a non-window root gets a default window); `measure` is the pixel width of a text.
pub fn layout_tree(root: &PanelNode, screen: [f32; 2], scale: PanelScale, measure: &dyn Fn(&str) -> f32) -> PanelLayout {
    let k = scale.px_per_unit(screen[1]);
    let lay = Lay { k, snap: scale == PanelScale::Classic, measure };
    let (title, w, h, children): (&str, f32, f32, &[PanelNode]) = match root {
        PanelNode::Window { title, w, h, children, .. } => (title, *w, *h, children),
        other => ("", units::DEFAULT_W, units::DEFAULT_H, std::slice::from_ref(other)),
    };
    let finite = |v: f32, d: f32| if v.is_finite() && v > 0. { v } else { d };
    let margin = lay.u(units::MARGIN);
    let ww = lay.u(finite(w, units::DEFAULT_W)).min((screen[0] - 2. * margin).max(1.));
    let wh = lay.u(finite(h, units::DEFAULT_H)).min((screen[1] - 2. * margin).max(1.));
    let window = lay.sn(Rect::new((screen[0] - ww) * 0.5, (screen[1] - wh) * 0.5, ww, wh));
    finish_layout(title, window, children, &lay)
}

/// Mode-aware tree layout: in [`UiMode::Classic`], scales for classic proportions and clamps cleanly inside the classic viewport.
pub fn layout_tree_in_mode(root: &PanelNode, mode: UiMode, screen: [f32; 2], scale: PanelScale, measure: &dyn Fn(&str) -> f32) -> PanelLayout {
    let UiMode::Classic { viewport, .. } = mode else {
        return layout_tree(root, screen, scale, measure);
    };
    let k = classic_px_per_unit(mode);
    let lay = Lay { k, snap: true, measure };
    let (title, w, h, children): (&str, f32, f32, &[PanelNode]) = match root {
        PanelNode::Window { title, w, h, children, .. } => (title, *w, *h, children),
        other => ("", units::DEFAULT_W, units::DEFAULT_H, std::slice::from_ref(other)),
    };
    let finite = |v: f32, d: f32| if v.is_finite() && v > 0. { v } else { d };
    let vp_scale = mode.scale();
    let margin = lay.u(units::MARGIN).round().max(4.);
    let max_w = (CLASSIC_MAX_W * vp_scale).min((viewport.w - 2. * margin).max(1.));
    let max_h = (CLASSIC_MAX_H * vp_scale).min((viewport.h - 2. * margin).max(1.));
    let ww = lay.u(finite(w, units::DEFAULT_W)).min(max_w).round().max(1.);
    let wh = lay.u(finite(h, units::DEFAULT_H)).min(max_h).round().max(1.);
    let x = (viewport.x + (viewport.w - ww) * 0.5).round().clamp(viewport.x, (viewport.right() - ww).max(viewport.x));
    let play_h = (CLASSIC_MAX_H * vp_scale).min(viewport.h);
    let y = (viewport.y + ((play_h - wh) * 0.5).max(margin * 0.5)).round().clamp(viewport.y, (viewport.bottom() - wh).max(viewport.y));
    let window = lay.sn(Rect::new(x, y, ww, wh));
    finish_layout(title, window, children, &lay)
}

fn finish_layout(title: &str, window: Rect, children: &[PanelNode], lay: &Lay<'_>) -> PanelLayout {
    let title_h = lay.u(units::TITLE_H);
    let pad = lay.u(units::PAD);
    let title_bar = lay.sn(Rect::new(window.x, window.y, window.w, title_h));
    let close = lay.sn(Rect::new(window.right() - title_h, window.y, title_h, title_h));
    let body = lay.sn(Rect::new(window.x + pad, window.y + title_h + pad, (window.w - 2. * pad).max(0.), (window.h - title_h - 2. * pad).max(0.)));
    let mut items = Vec::new();
    lay.place_column(children, body, &mut items);
    PanelLayout { title: title.to_string(), window, title_bar, close, body, items, k: lay.k }
}

// Row storage

/// The loaded rows of one virtual list in chunks; at most `MAX_CHUNKS` are kept, the farthest from the view go first.
#[derive(Clone, Debug, Default)]
pub struct RowStore {
    chunks: BTreeMap<u32, Vec<Option<PanelRow>>>,
}

impl RowStore {
    pub fn get(&self, index: u32) -> Option<&PanelRow> {
        self.chunks.get(&(index / CHUNK_ROWS))?.get((index % CHUNK_ROWS) as usize)?.as_ref()
    }

    pub fn set(&mut self, row: PanelRow) {
        let chunk = self.chunks.entry(row.index / CHUNK_ROWS).or_insert_with(|| vec![None; CHUNK_ROWS as usize]);
        let slot = (row.index % CHUNK_ROWS) as usize;
        chunk[slot] = Some(row);
    }

    pub fn len(&self) -> usize {
        self.chunks.values().map(|c| c.iter().flatten().count()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    pub fn clear(&mut self) {
        self.chunks.clear();
    }

    /// Drops every row at or past `count`.
    pub fn retain_below(&mut self, count: u32) {
        let first_gone = count.div_ceil(CHUNK_ROWS);
        self.chunks.retain(|&c, _| c < first_gone);
        if let Some(chunk) = self.chunks.get_mut(&(count / CHUNK_ROWS)) {
            chunk.iter_mut().skip((count % CHUNK_ROWS) as usize).for_each(|s| *s = None);
        }
    }

    /// Keeps at most [`MAX_CHUNKS`] chunks, dropping the ones farthest from the chunk of `center`.
    pub fn evict_far(&mut self, center: u32) {
        let c = center / CHUNK_ROWS;
        while self.chunks.len() > MAX_CHUNKS {
            let (Some(&lo), Some(&hi)) = (self.chunks.keys().next(), self.chunks.keys().next_back()) else { return };
            self.chunks.remove(if c.abs_diff(lo) >= c.abs_diff(hi) { &lo } else { &hi });
        }
    }
}

// Retained state and input

#[derive(Clone, Debug)]
struct ListSlot {
    list: VirtualSearchList,
    rows: RowStore,
}

const MAX_PENDING_EMITTED: usize = 32;

#[derive(Clone, Debug)]
struct TextInputSlot {
    box_state: SearchBox,
    from_tree: String,
    pending_emitted: VecDeque<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TabState {
    selected: u16,
    from_tree: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Press {
    Close,
    Button(String),
    Tab(String, u16),
}

/// What one drawn frame of a panel did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PanelFrame {
    /// The open panel took this frame's pointer input (the host must not act on it).
    pub consumed: bool,
    /// The window rectangle drawn.
    pub window: Option<Rect>,
}

/// The retained state of one mod panel: tree, tabs, lists with their rows, and the events the user caused.
#[derive(Clone, Debug)]
pub struct ModPanelState {
    panel_id: String,
    open: bool,
    scale: PanelScale,
    theme: PanelTheme,
    tree: Option<PanelNode>,
    tabs: HashMap<String, TabState>,
    lists: HashMap<String, ListSlot>,
    list_order: Vec<String>,
    text_inputs: HashMap<String, TextInputSlot>,
    text_input_order: Vec<String>,
    hover_list: Option<String>,
    press: Option<Press>,
    captured: bool,
    events: Vec<PanelEvent>,
}

fn collect(node: &PanelNode, out: &mut Vec<PanelNode>) {
    match node {
        PanelNode::Window { children, .. } | PanelNode::Row { children, .. } => children.iter().for_each(|c| collect(c, out)),
        leaf => out.push(leaf.clone()),
    }
}

impl ModPanelState {
    pub fn new(panel_id: impl Into<String>) -> Self {
        ModPanelState {
            panel_id: panel_id.into(),
            open: false,
            scale: PanelScale::Hd,
            theme: PanelTheme::default(),
            tree: None,
            tabs: HashMap::new(),
            lists: HashMap::new(),
            list_order: Vec::new(),
            text_inputs: HashMap::new(),
            text_input_order: Vec::new(),
            hover_list: None,
            press: None,
            captured: false,
            events: Vec::new(),
        }
    }

    pub fn panel_id(&self) -> &str {
        &self.panel_id
    }
    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn tree(&self) -> Option<&PanelNode> {
        self.tree.as_ref()
    }
    pub fn scale(&self) -> PanelScale {
        self.scale
    }
    pub fn set_scale(&mut self, scale: PanelScale) {
        self.scale = scale;
    }
    pub fn set_theme(&mut self, theme: PanelTheme) {
        self.theme = theme;
    }

    pub fn open(&mut self) {
        self.open = true;
        self.press = None;
        self.captured = false;
    }

    /// Closes the panel (host or mod request: no [`PanelEventKind::Close`]); a focused search box loses focus.
    pub fn close(&mut self) {
        self.open = false;
        self.press = None;
        self.captured = false;
        self.hover_list = None;
        self.lists.values_mut().for_each(|s| s.list.blur_search());
        self.text_inputs.values_mut().for_each(|s| s.box_state.blur());
    }

    /// The user events since the last call, in order.
    pub fn take_events(&mut self) -> Vec<PanelEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn active_tab(&self, tab_bar_id: &str) -> Option<u16> {
        self.tabs.get(tab_bar_id).map(|t| t.selected)
    }
    pub fn list(&self, list_id: &str) -> Option<&VirtualSearchList> {
        self.lists.get(list_id).map(|s| &s.list)
    }
    pub fn rows(&self, list_id: &str) -> Option<&RowStore> {
        self.lists.get(list_id).map(|s| &s.rows)
    }
    pub fn text_input(&self, node_id: &str) -> Option<&SearchBox> {
        self.text_inputs.get(node_id).map(|s| &s.box_state)
    }

    /// Replaces the tree, keeping the state of lists, text inputs and tab bars that keep their id.
    pub fn set_tree(&mut self, root: PanelNode) {
        let mut leaves = Vec::new();
        collect(&root, &mut leaves);
        let mut tabs = HashMap::new();
        let mut lists = HashMap::new();
        let mut order = Vec::new();
        let mut text_inputs = HashMap::new();
        let mut text_input_order = Vec::new();
        for leaf in leaves {
            match leaf {
                PanelNode::TabBar { id, tabs: labels, selected } => {
                    let last = labels.len().saturating_sub(1) as u16;
                    let state = match self.tabs.get(&id) {
                        Some(old) if old.from_tree == selected => TabState { selected: old.selected.min(last), from_tree: selected },
                        _ => TabState { selected: selected.min(last), from_tree: selected },
                    };
                    tabs.insert(id, state);
                }
                PanelNode::List { id, virtual_count, search, .. } => {
                    let mut slot = self.lists.remove(&id).unwrap_or_else(|| ListSlot { list: VirtualSearchList::new(virtual_count, search), rows: RowStore::default() });
                    slot.list.set_search_enabled(search);
                    slot.list.set_count(virtual_count);
                    slot.list.take_events();
                    slot.rows.retain_below(virtual_count);
                    order.push(id.clone());
                    lists.insert(id, slot);
                }
                PanelNode::TextInput { id, value, .. } => {
                    let slot = match self.text_inputs.remove(&id) {
                        Some(mut old) => {
                            if let Some(pos) = old.pending_emitted.iter().position(|v| v == &value) {
                                old.pending_emitted.drain(..=pos);
                                old.from_tree = value;
                            } else if old.from_tree != value {
                                old.pending_emitted.clear();
                                old.from_tree = value.clone();
                                if old.box_state.text() != value {
                                    old.box_state.set_text(&value);
                                }
                            }
                            old
                        }
                        None => {
                            let mut box_state = SearchBox::default();
                            box_state.set_text(&value);
                            TextInputSlot { box_state, from_tree: value, pending_emitted: VecDeque::new() }
                        }
                    };
                    text_input_order.push(id.clone());
                    text_inputs.insert(id, slot);
                }
                _ => {}
            }
        }
        self.tabs = tabs;
        self.lists = lists;
        self.list_order = order;
        self.text_inputs = text_inputs;
        self.text_input_order = text_input_order;
        if self.hover_list.as_ref().is_some_and(|h| !self.lists.contains_key(h)) {
            self.hover_list = None;
        }
        self.tree = Some(root);
    }

    /// Stores rows of list `list_id` (rows at or past its count are dropped). Returns false for a list the tree does not have.
    pub fn set_rows(&mut self, list_id: &str, rows: Vec<PanelRow>) -> bool {
        let Some(slot) = self.lists.get_mut(list_id) else { return false };
        let count = slot.list.count();
        rows.into_iter().filter(|r| r.index < count).for_each(|r| slot.rows.set(r));
        slot.rows.evict_far(slot.list.first_visible());
        true
    }

    fn drain(&mut self, id: &str) {
        let Some(slot) = self.lists.get_mut(id) else { return };
        for ev in slot.list.take_events() {
            let kind = match ev {
                ListEvent::Scroll { first_visible } => PanelEventKind::ListScroll { node_id: id.to_string(), first_visible },
                ListEvent::Select { index } => PanelEventKind::ListSelect { node_id: id.to_string(), index },
                ListEvent::Filter { text } => {
                    slot.rows.clear();
                    PanelEventKind::SearchChange { node_id: id.to_string(), text }
                }
            };
            self.events.push(PanelEvent { panel_id: self.panel_id.clone(), kind });
        }
    }

    fn emit(&mut self, kind: PanelEventKind) {
        self.events.push(PanelEvent { panel_id: self.panel_id.clone(), kind });
    }

    /// The layout of the current tree for `screen` (None without a tree).
    pub fn layout(&self, screen: [f32; 2], measure: &dyn Fn(&str) -> f32) -> Option<PanelLayout> {
        self.tree.as_ref().map(|t| layout_tree(t, screen, self.scale, measure))
    }

    /// Mode-aware layout of the current tree (clamps inside the classic viewport in [`UiMode::Classic`]).
    pub fn layout_in_mode(&self, mode: UiMode, screen: [f32; 2], measure: &dyn Fn(&str) -> f32) -> Option<PanelLayout> {
        self.tree.as_ref().map(|t| layout_tree_in_mode(t, mode, screen, self.scale, measure))
    }

    /// Whether the keyboard belongs to the panel: it is open and a search box or text input has focus.
    pub fn captures_keyboard(&self) -> bool {
        self.open
            && (self.lists.values().any(|s| s.list.search_focused())
                || self.text_inputs.values().any(|s| s.box_state.is_focused()))
    }

    /// One frame of pointer input; returns whether an open panel took it (cursor over the window, a press that began there, a bar drag).
    pub fn pointer(&mut self, layout: &PanelLayout, input: &Input, now: f64, width_of: &dyn Fn(&str) -> f32) -> bool {
        if !self.open {
            return false;
        }
        let cur = input.cursor;
        let inside = layout.window.contains(cur);
        let hit = layout.hit(cur);
        if input.pressed {
            self.captured = inside;
            self.press = match &hit {
                Hit::Close => Some(Press::Close),
                Hit::Button { id, enabled: true } => Some(Press::Button(id.clone())),
                Hit::Tab { id, index } => Some(Press::Tab(id.clone(), *index)),
                _ => None,
            };
            let mut seen_inputs = Vec::new();
            for item in &layout.items {
                if let Placed::TextInput { id, rect, .. } = item {
                    seen_inputs.push(id.as_str());
                    if let Some(slot) = self.text_inputs.get_mut(id) {
                        let inner = SearchBox::inner(*rect);
                        slot.box_state.press(rect.contains(cur), now, cur[0] - inner.x + slot.box_state.scroll_px(), width_of);
                    }
                }
            }
            for (id, slot) in &mut self.text_inputs {
                if !seen_inputs.contains(&id.as_str()) {
                    slot.box_state.blur();
                }
            }
        }
        let mut list_taken = false;
        self.hover_list = None;
        for item in &layout.items {
            let Placed::List { id, geom } = item else { continue };
            let Some(slot) = self.lists.get_mut(id) else { continue };
            list_taken |= slot.list.update(geom, input, now, width_of);
            if inside && geom.rect.contains(cur) {
                self.hover_list = Some(id.clone());
            }
            self.drain(id);
        }
        if input.released {
            match (self.press.take(), hit) {
                (Some(Press::Close), Hit::Close) => {
                    self.close();
                    self.emit(PanelEventKind::Close);
                }
                (Some(Press::Button(a)), Hit::Button { id, enabled: true }) if a == id => self.emit(PanelEventKind::ButtonClick { node_id: id }),
                (Some(Press::Tab(a, i)), Hit::Tab { id, index }) if a == id && i == index => {
                    if let Some(t) = self.tabs.get_mut(&id) {
                        t.selected = index;
                    }
                    self.emit(PanelEventKind::TabSelect { node_id: id, index });
                }
                _ => {}
            }
        }
        let taken = inside || self.captured || list_taken;
        if input.released || !(input.down || input.pressed) {
            self.captured = false;
        }
        taken
    }

    /// Routes a key: a focused text input or search box takes all, else Escape closes and list keys move the selection.
    pub fn key(&mut self, key: &Key) -> bool {
        if !self.open {
            return false;
        }
        if let Some(id) = self.text_input_order.iter().find(|id| self.text_inputs.get(*id).is_some_and(|s| s.box_state.is_focused())).cloned() {
            let (consumed, changed) = match self.text_inputs.get_mut(&id) {
                Some(slot) => {
                    let out = slot.box_state.key(key);
                    (out.consumed, out.changed.then(|| slot.box_state.text().to_string()))
                }
                None => (false, None),
            };
            if let Some(text) = changed {
                if let Some(slot) = self.text_inputs.get_mut(&id) {
                    if slot.pending_emitted.len() >= MAX_PENDING_EMITTED {
                        slot.pending_emitted.pop_front();
                    }
                    slot.pending_emitted.push_back(text.clone());
                }
                self.emit(PanelEventKind::TextChange { node_id: id, text });
            }
            if !consumed {
                if let Some(list_id) = self.hover_list.clone().or_else(|| self.list_order.first().cloned()) {
                    if let Some(slot) = self.lists.get_mut(&list_id) {
                        slot.list.key(key);
                    }
                    self.drain(&list_id);
                }
            }
            return true;
        }
        let focused = self.list_order.iter().find(|id| self.lists.get(*id).is_some_and(|s| s.list.search_focused())).cloned();
        if let Some(id) = focused {
            if let Some(slot) = self.lists.get_mut(&id) {
                slot.list.key(key);
            }
            self.drain(&id);
            return true;
        }
        if *key == Key::Escape {
            self.close();
            self.emit(PanelEventKind::Close);
            return true;
        }
        let Some(id) = self.hover_list.clone().or_else(|| self.list_order.first().cloned()) else { return false };
        let taken = self.lists.get_mut(&id).is_some_and(|s| s.list.key(key));
        self.drain(&id);
        taken
    }

    /// Lays out, takes pointer input and draws the panel; sets `ui.consumed` when it took the pointer.
    pub fn draw(&mut self, ui: &mut Ui) -> PanelFrame {
        if !self.open {
            return PanelFrame::default();
        }
        let theme = self.theme;
        let k = if ui.mode.is_classic() { classic_px_per_unit(ui.mode) } else { self.scale.px_per_unit(ui.h) };
        let face = if ui.mode.is_classic() { Face::Formal } else { theme.face };
        let style = Style::new(face, units::TEXT_PT * k / ui.scale.max(f32::EPSILON), theme.text);
        let measure = |s: &str| ui.text_width(s, &style);
        let Some(layout) = self.layout_in_mode(ui.mode, [ui.w, ui.h], &measure) else { return PanelFrame::default() };
        let input = ui.input;
        let now = ui.st.time;
        let consumed = self.pointer(&layout, input, now, &|s| ui.text_width(s, &style));
        self.paint(ui, &layout, &style, input);
        ui.consumed |= consumed;
        PanelFrame { consumed, window: Some(layout.window) }
    }

    fn paint(&mut self, ui: &mut Ui, layout: &PanelLayout, style: &Style, input: &Input) {
        let theme = self.theme;
        let cur = input.cursor;
        paint_window_chrome(ui, layout.window, layout.title_bar, &theme, layout.k);
        let title_style = Style { size: style.size * units::TITLE_PT / units::TEXT_PT, ..*style }.align(HAlign::Left, VAlign::Center);
        let pad = layout.k * units::PAD;
        let title_rect = Rect::new(layout.title_bar.x + pad, layout.title_bar.y, (layout.title_bar.w - layout.close.w - pad).max(0.), layout.title_bar.h);
        ui.push_clip(title_rect);
        ui.text(&layout.title, &title_style, title_rect);
        ui.pop_clip();
        let close_hot = layout.close.contains(cur);
        let close_pressed = self.press == Some(Press::Close) && close_hot && input.down;
        paint_close_chrome(ui, layout.close, close_hot, close_pressed, &theme, style);
        for item in &layout.items {
            match item {
                Placed::Text { rect, lines, rgba, .. } => {
                    let color = if *rgba == 0 { theme.text } else { rgba_color(*rgba) };
                    let line_h = layout.k * units::LINE_H;
                    ui.push_clip(*rect);
                    for (i, line) in lines.iter().enumerate() {
                        ui.text(line, &style.color(color).align(HAlign::Left, VAlign::Center), Rect::new(rect.x, rect.y + line_h * i as f32, rect.w, line_h));
                    }
                    ui.pop_clip();
                }
                Placed::Tabs { id, labels, rects, .. } => {
                    let selected = self.tabs.get(id).map_or(0, |t| t.selected);
                    for (i, (label, r)) in labels.iter().zip(rects).enumerate() {
                        let is_selected = i as u16 == selected;
                        let hovered = r.contains(cur);
                        let pressed = self.press == Some(Press::Tab(id.clone(), i as u16)) && hovered && input.down;
                        let fill = if is_selected {
                            theme.tab_selected
                        } else if hovered {
                            theme.button_hover
                        } else {
                            theme.tab
                        };
                        paint_button_chrome(ui, *r, true, hovered, pressed, is_selected, fill);
                        let room = (r.w - 2. * layout.k * units::TAB_PAD).max(1.);
                        let width = ui.text_width(label, style);
                        let fitted = if width > room { Style { size: style.size * (room / width).max(0.5), ..*style } } else { *style };
                        ui.push_clip(*r);
                        ui.text(label, &fitted.align(HAlign::Center, VAlign::Center), *r);
                        ui.pop_clip();
                    }
                }
                Placed::Button { id, rect, label, enabled } => {
                    let hovered = rect.contains(cur);
                    let pressed = self.press == Some(Press::Button(id.clone())) && hovered && input.down;
                    let fill = if !enabled {
                        theme.button_disabled
                    } else if pressed {
                        theme.button_pressed
                    } else if hovered {
                        theme.button_hover
                    } else {
                        theme.button
                    };
                    paint_button_chrome(ui, *rect, *enabled, hovered, pressed, false, fill);
                    let color = if *enabled { theme.text } else { [theme.text[0], theme.text[1], theme.text[2], 0.4] };
                    let room = (rect.w - 8.).max(1.);
                    let width = ui.text_width(label, style);
                    let fitted = if width > room { Style { size: style.size * (room / width).max(0.5), ..*style } } else { *style };
                    ui.push_clip(*rect);
                    ui.text(label, &fitted.color(color).align(HAlign::Center, VAlign::Center), *rect);
                    ui.pop_clip();
                }
                Placed::TextInput { id, rect, placeholder } => {
                    if let Some(slot) = self.text_inputs.get_mut(id) {
                        slot.box_state.draw(ui, *rect, style, placeholder, &theme.list.search);
                    }
                }
                Placed::List { id, geom } => {
                    let Some(ListSlot { list, rows }) = self.lists.get_mut(id) else { continue };
                    let row_pad = layout.k * units::ROW_PAD;
                    list.draw(ui, geom, &theme.list, "Search", style, |ui, ctx: &RowCtx| paint_row(ui, ctx, rows.get(ctx.index), style, &theme, row_pad));
                }
            }
        }
    }
}

fn paint_row(ui: &mut Ui, ctx: &RowCtx, row: Option<&PanelRow>, style: &Style, theme: &PanelTheme, pad: f32) {
    let r = ctx.rect;
    let Some(row) = row else {
        ui.fill(Rect::new(r.x + pad, r.y + r.h * 0.4, r.w * 0.3, r.h * 0.2), [1., 1., 1., 0.06]);
        return;
    };
    let mut x = r.x + pad;
    if let Some(sheet) = row.sprite.as_deref().and_then(|n| ui.sheet(n).or_else(|| ui.item_icon(n))) {
        let side = (r.h - 2. * (r.h * 0.1).max(1.)).max(1.);
        ui.image_in(&sheet, 0, Rect::new(x, r.y + (r.h - side) * 0.5, side, side), [1.; 4]);
        x += side + pad * 0.5;
    }
    let color = if row.rgba == 0 { theme.text } else { rgba_color(row.rgba) };
    let style = style.color(color).align(HAlign::Left, VAlign::Center);
    let area = Rect::new(x, r.y, (r.right() - x).max(0.), r.h);
    let text = ellipsized(&row.text, area.w, &|s| ui.text_width(s, &style));
    ui.push_clip(area);
    ui.text(&text, &style, area);
    ui.pop_clip();
}

/// `text` cut to the longest prefix that, with "...", fits `room`; text that fits is returned whole.
pub(crate) fn ellipsized(text: &str, room: f32, width: &dyn Fn(&str) -> f32) -> String {
    if width(text) <= room {
        return text.to_string();
    }
    let ends: Vec<usize> = text.char_indices().map(|(at, c)| at + c.len_utf8()).collect();
    let (mut fit, mut over) = (0, ends.len());
    while fit < over {
        let mid = (fit + over).div_ceil(2);
        if width(&format!("{}...", &text[..ends[mid - 1]])) <= room { fit = mid } else { over = mid - 1 }
    }
    match fit {
        0 => String::new(),
        n => format!("{}...", &text[..ends[n - 1]]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::Sheet;
    use crate::draw::DrawList;
    use crate::search_list::test_support::*;
    use d2_mod::ui_abi::UiAbiCodec;
    use std::time::Instant;

    const M: &dyn Fn(&str) -> f32 = &|s| s.chars().count() as f32 * 10.;
    const SCREEN: [f32; 2] = [1920., 1080.];

    fn button(id: &str, label: &str, enabled: bool) -> PanelNode {
        PanelNode::Button { id: id.into(), label: label.into(), enabled }
    }

    fn tree_with(count: u32, selected_tab: u16) -> PanelNode {
        PanelNode::Window {
            id: "w".into(),
            title: "Test".into(),
            w: 1600.,
            h: 1200.,
            children: vec![
                PanelNode::TabBar { id: "tabs".into(), tabs: vec!["One".into(), "Two".into(), "Three".into()], selected: selected_tab },
                PanelNode::Row { id: "bar".into(), children: vec![button("ok", "OK", true), button("no", "No", false)] },
                PanelNode::TextBlock { id: "info".into(), text: "Hello world".into(), rgba: 0xFF0000FF },
                PanelNode::List { id: "items".into(), virtual_count: count, search: true, row_height: 50. },
            ],
        }
    }

    fn panel() -> ModPanelState {
        let mut p = ModPanelState::new("p");
        p.set_tree(tree_with(500, 0));
        p.open();
        p
    }

    fn lay(p: &ModPanelState) -> PanelLayout {
        p.layout(SCREEN, M).unwrap()
    }

    fn rect_of(l: &PanelLayout, id: &str) -> Rect {
        match l.item(id).unwrap() {
            Placed::Text { rect, .. } | Placed::Tabs { rect, .. } | Placed::Button { rect, .. } | Placed::TextInput { rect, .. } => *rect,
            Placed::List { geom, .. } => geom.rect,
        }
    }

    fn geom_of(l: &PanelLayout) -> ListGeometry {
        match l.item("items").unwrap() {
            Placed::List { geom, .. } => *geom,
            _ => unreachable!(),
        }
    }

    fn tab_rect(l: &PanelLayout, i: usize) -> Rect {
        match l.item("tabs").unwrap() {
            Placed::Tabs { rects, .. } => rects[i],
            _ => unreachable!(),
        }
    }

    /// Press and release at `at`: what the pointer took on each frame.
    fn click(p: &mut ModPanelState, l: &PanelLayout, at: [f32; 2], t: f64) -> (bool, bool) {
        (p.pointer(l, &press_at(at), t, M), p.pointer(l, &release_at(at), t + 0.05, M))
    }

    fn hover(at: [f32; 2]) -> Input {
        Input { cursor: at, dt: 1. / 60., ..Default::default() }
    }

    fn kinds(p: &mut ModPanelState) -> Vec<PanelEventKind> {
        p.take_events().into_iter().map(|e| e.kind).collect()
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    fn rows(range: std::ops::Range<u32>) -> Vec<PanelRow> {
        range.map(|i| PanelRow { index: i, text: format!("row {i}"), sprite: None, rgba: 0 }).collect()
    }

    fn select(node_id: &str, index: u32) -> PanelEventKind {
        PanelEventKind::ListSelect { node_id: node_id.into(), index }
    }

    fn search(node_id: &str, text: &str) -> PanelEventKind {
        PanelEventKind::SearchChange { node_id: node_id.into(), text: text.into() }
    }

    // ---- layout ----

    #[test]
    fn hd_layout_centres_the_window_and_pads_the_body() {
        let l = lay(&panel());
        assert_eq!(l.k, 0.5);
        assert_eq!(l.window, Rect::new(560., 240., 800., 600.));
        assert_eq!(l.title_bar, Rect::new(560., 240., 800., 32.));
        assert_eq!(l.close, Rect::new(1328., 240., 32., 32.));
        assert_eq!(l.body, Rect::new(570., 282., 780., 548.));
        assert_eq!(l.title, "Test");
    }

    #[test]
    fn children_stack_in_order_and_the_list_takes_the_rest() {
        let l = lay(&panel());
        let (tabs, ok, info, list) = (rect_of(&l, "tabs"), rect_of(&l, "ok"), rect_of(&l, "info"), rect_of(&l, "items"));
        assert_eq!(tabs.y, l.body.y);
        assert!(ok.y >= tabs.bottom() && info.y >= ok.bottom() && list.y >= info.bottom(), "{tabs:?} {ok:?} {info:?} {list:?}");
        assert!(near(list.bottom(), l.body.bottom()), "the list fills the body: {} vs {}", list.bottom(), l.body.bottom());
        for r in [tabs, ok, info, list] {
            assert!(r.x >= l.body.x && r.right() <= l.body.right() + 0.01 && r.bottom() <= l.body.bottom() + 0.01, "{r:?} inside {:?}", l.body);
        }
    }

    #[test]
    fn a_row_places_its_children_side_by_side_at_natural_width() {
        let l = lay(&panel());
        let (ok, no) = (rect_of(&l, "ok"), rect_of(&l, "no"));
        assert_eq!((ok.w, ok.h), (20. + 32., 30.), "two 10 px characters and 16 px of padding either side");
        assert_eq!(no.x, ok.right() + 7., "a gap of 14 units");
        assert_eq!(ok.y, no.y);
    }

    #[test]
    fn two_lists_in_a_row_share_the_width_and_a_column_shares_the_height() {
        let list = |id: &str| PanelNode::List { id: id.into(), virtual_count: 10, search: false, row_height: 40. };
        let root = PanelNode::Window {
            id: "w".into(),
            title: String::new(),
            w: 1600.,
            h: 1200.,
            children: vec![PanelNode::Row { id: "r".into(), children: vec![list("a"), list("b")] }, list("c")],
        };
        let l = layout_tree(&root, SCREEN, PanelScale::Hd, M);
        let g = |id: &str| rect_of(&l, id);
        assert!(near(g("a").w, g("b").w) && near(g("a").w + g("b").w + 7., l.body.w));
        assert!(near(g("a").h, g("c").h), "equal flex shares of the column: {} {}", g("a").h, g("c").h);
        assert!(near(g("c").bottom(), l.body.bottom()));
    }

    #[test]
    fn text_blocks_wrap_at_the_body_width_and_break_at_newlines() {
        let text = |t: &str, w: f32| PanelNode::Window {
            id: "w".into(),
            title: String::new(),
            w,
            h: 1000.,
            children: vec![PanelNode::TextBlock { id: "t".into(), text: t.into(), rgba: 0 }],
        };
        let lines = |t: &str, w: f32| match layout_tree(&text(t, w), SCREEN, PanelScale::Hd, M).item("t").unwrap() {
            Placed::Text { lines, rect, .. } => (lines.clone(), *rect),
            _ => unreachable!(),
        };
        let (l, r) = lines("aaaa bbbb cccc dddd", 200.);
        assert_eq!(l, ["aaaa", "bbbb", "cccc", "dddd"], "the 80 px body holds one 40 px word and not two");
        assert_eq!(r.h, 4. * 20.);
        assert_eq!(lines("one two", 1000.).0, ["one two"]);
        assert_eq!(lines("a\nb", 1000.).0, ["a", "b"]);
        assert_eq!(lines("unbreakableword", 200.).0, ["unbreakableword"], "a long word keeps its line");
    }

    #[test]
    fn tabs_shrink_to_fit_a_narrow_window() {
        let root = PanelNode::Window {
            id: "w".into(),
            title: String::new(),
            w: 300.,
            h: 600.,
            children: vec![PanelNode::TabBar { id: "t".into(), tabs: vec!["Alpha".into(), "Beta".into(), "Gamma".into()], selected: 0 }],
        };
        let l = layout_tree(&root, SCREEN, PanelScale::Hd, M);
        let Placed::Tabs { rects, rect, .. } = l.item("t").unwrap() else { unreachable!() };
        assert!(rect.right() <= l.body.right() + 0.01, "{rect:?} in {:?}", l.body);
        assert!(rects[0].right() <= rects[1].x && rects[1].right() <= rects[2].x);
        assert!(rects[2].w < 2. * 12. + 50., "squeezed below its natural width");
    }

    fn assert_whole(r: Rect, what: &str) {
        for v in [r.x, r.y, r.w, r.h] {
            assert_eq!(v, v.round(), "{what}: {r:?}");
        }
    }

    #[test]
    fn classic_layout_uses_whole_scale_factors_and_whole_pixels() {
        for (screen, k) in [([640., 480.], 1. / 4.5), ([1280., 960.], 2. / 4.5), ([1000., 700.], 1. / 4.5)] {
            let l = layout_tree(&tree_with(30, 0), screen, PanelScale::Classic, M);
            assert!(near(l.k, k), "{screen:?}: {}", l.k);
            for (r, what) in [(l.window, "window"), (l.title_bar, "title"), (l.close, "close"), (l.body, "body")] {
                assert_whole(r, what);
            }
            for item in &l.items {
                match item {
                    Placed::Text { rect, .. } | Placed::Button { rect, .. } | Placed::TextInput { rect, .. } => assert_whole(*rect, "item"),
                    Placed::Tabs { rects, .. } => rects.iter().for_each(|r| assert_whole(*r, "tab")),
                    Placed::List { geom, .. } => {
                        [geom.rect, geom.view, geom.bar].into_iter().chain(geom.search).for_each(|r| assert_whole(r, "list"));
                        assert_eq!(geom.row_h, geom.row_h.round());
                    }
                }
            }
            assert!(l.window.x >= 0. && l.window.right() <= screen[0] && l.window.y >= 0. && l.window.bottom() <= screen[1], "{screen:?} {:?}", l.window);
        }
        assert_eq!(PanelScale::Hd.px_per_unit(1080.), 0.5);
    }

    #[test]
    fn a_window_larger_than_the_screen_is_cut_to_it() {
        let mut root = tree_with(10, 0);
        if let PanelNode::Window { w, h, .. } = &mut root {
            (*w, *h) = (50_000., f32::NAN);
        }
        let l = layout_tree(&root, [640., 360.], PanelScale::Hd, M);
        assert!(l.window.x >= 0. && l.window.right() <= 640. && l.window.y >= 0. && l.window.bottom() <= 360., "{:?}", l.window);
        assert!(l.window.w > 600., "almost the whole width");
    }

    #[test]
    fn a_root_that_is_not_a_window_gets_a_default_window() {
        let l = layout_tree(&button("b", "Hi", true), SCREEN, PanelScale::Hd, M);
        assert_eq!((l.window.w, l.window.h, l.title.as_str()), (450., 350., ""));
        assert!(l.item("b").is_some());
    }

    // ---- hit testing ----

    #[test]
    fn hit_testing_names_what_is_under_a_point() {
        let l = lay(&panel());
        let c = |r: Rect| r.center();
        let g = geom_of(&l);
        assert_eq!(l.hit(c(l.close)), Hit::Close);
        assert_eq!(l.hit(c(tab_rect(&l, 1))), Hit::Tab { id: "tabs".into(), index: 1 });
        assert_eq!(l.hit(c(tab_rect(&l, 2))), Hit::Tab { id: "tabs".into(), index: 2 });
        assert_eq!(l.hit(c(rect_of(&l, "ok"))), Hit::Button { id: "ok".into(), enabled: true });
        assert_eq!(l.hit(c(rect_of(&l, "no"))), Hit::Button { id: "no".into(), enabled: false });
        assert_eq!(l.hit(c(g.search.unwrap())), Hit::List { id: "items".into(), part: ListPart::Search });
        assert_eq!(l.hit(c(g.slot_rect(1))), Hit::List { id: "items".into(), part: ListPart::Row(1) });
        assert_eq!(l.hit(c(g.bar)), Hit::List { id: "items".into(), part: ListPart::Bar });
        assert_eq!(l.hit(c(rect_of(&l, "info"))), Hit::Window, "text is background");
        assert_eq!(l.hit(c(l.title_bar)), Hit::Window);
        assert_eq!(l.hit([l.window.x + 1., l.window.bottom() - 1.]), Hit::Window);
        assert_eq!(l.hit([l.window.x - 1., l.window.y + 5.]), Hit::Outside);
        assert_eq!(l.hit([l.window.right(), l.window.y + 5.]), Hit::Outside);
        assert_eq!(l.hit([0., 0.]), Hit::Outside);
    }

    // ---- input ----

    #[test]
    fn a_button_clicks_on_release_inside_and_only_when_enabled() {
        let mut p = panel();
        let l = lay(&p);
        let ok = rect_of(&l, "ok").center();
        assert_eq!(click(&mut p, &l, ok, 0.), (true, true));
        assert_eq!(kinds(&mut p), [PanelEventKind::ButtonClick { node_id: "ok".into() }]);
        let blank = [l.window.x + 3., l.window.bottom() - 3.];
        assert_eq!(l.hit(blank), Hit::Window);
        p.pointer(&l, &press_at(ok), 1., M);
        p.pointer(&l, &release_at(blank), 1.1, M);
        assert!(p.take_events().is_empty(), "press on the button, release elsewhere");
        p.pointer(&l, &press_at(blank), 2., M);
        p.pointer(&l, &release_at(ok), 2.1, M);
        assert!(p.take_events().is_empty(), "press elsewhere, release on the button");
        assert_eq!(click(&mut p, &l, rect_of(&l, "no").center(), 3.), (true, true), "a disabled button still takes the click");
        assert!(p.take_events().is_empty());
    }

    #[test]
    fn a_tab_click_selects_the_tab_and_reports_it() {
        let mut p = panel();
        let l = lay(&p);
        assert_eq!(p.active_tab("tabs"), Some(0));
        click(&mut p, &l, tab_rect(&l, 2).center(), 0.);
        assert_eq!(p.active_tab("tabs"), Some(2));
        assert_eq!(kinds(&mut p), [PanelEventKind::TabSelect { node_id: "tabs".into(), index: 2 }]);
        click(&mut p, &l, tab_rect(&l, 2).center(), 1.);
        assert_eq!(kinds(&mut p), [PanelEventKind::TabSelect { node_id: "tabs".into(), index: 2 }], "the mod hears every click");
        assert_eq!(p.active_tab("missing"), None);
    }

    #[test]
    fn the_close_button_and_escape_close_the_panel_with_a_close_event() {
        let mut p = panel();
        let l = lay(&p);
        click(&mut p, &l, l.close.center(), 0.);
        assert!(!p.is_open());
        assert_eq!(kinds(&mut p), [PanelEventKind::Close]);
        assert!(!p.key(&Key::Escape), "a closed panel takes no keys");
        assert!(!p.pointer(&l, &press_at(l.close.center()), 1., M), "nor pointer input");
        p.open();
        assert!(p.key(&Key::Escape));
        assert!(!p.is_open());
        assert_eq!(kinds(&mut p), [PanelEventKind::Close]);
        p.open();
        p.close();
        assert!(p.take_events().is_empty(), "a host close is not a user event");
    }

    #[test]
    fn a_click_outside_the_window_is_not_taken_and_changes_nothing() {
        let mut p = panel();
        let l = lay(&p);
        assert_eq!(click(&mut p, &l, [5., 5.], 0.), (false, false));
        assert_eq!(click(&mut p, &l, [l.window.right() + 3., l.window.center()[1]], 1.), (false, false));
        assert!(p.is_open() && p.take_events().is_empty());
        assert!(!p.pointer(&l, &hover([5., 5.]), 2., M));
        let wheel = Input { cursor: [5., 5.], wheel: -1, ..Default::default() };
        assert!(!p.pointer(&l, &wheel, 2., M));
    }

    #[test]
    fn the_pointer_over_the_window_is_taken_and_a_press_stays_captured_until_release() {
        let mut p = panel();
        let l = lay(&p);
        let inside = [l.window.x + 3., l.window.bottom() - 3.];
        assert!(p.pointer(&l, &hover(inside), 0., M));
        assert!(!p.pointer(&l, &hover([5., 5.]), 0., M));
        p.pointer(&l, &press_at(inside), 1., M);
        let drag_out = Input { cursor: [5., 5.], down: true, ..Default::default() };
        assert!(p.pointer(&l, &drag_out, 1., M), "the drag that began inside is still the panel's");
        assert!(p.pointer(&l, &release_at([5., 5.]), 1.1, M), "so is its release");
        assert!(!p.pointer(&l, &hover([5., 5.]), 1.2, M), "then the pointer is free again");
        p.pointer(&l, &press_at([5., 5.]), 2., M);
        let drag_in = Input { cursor: inside, down: true, ..Default::default() };
        assert!(p.pointer(&l, &drag_in, 2., M), "over the window it is taken");
    }

    #[test]
    fn list_rows_click_select_and_the_wheel_scrolls_with_clamping() {
        let mut p = panel();
        let l = lay(&p);
        let g = geom_of(&l);
        click(&mut p, &l, g.slot_rect(1).center(), 0.);
        assert_eq!(kinds(&mut p), [select("items", 1)]);
        let page = p.list("items").unwrap().page_rows();
        assert_eq!(page, g.page_rows());
        let over = g.slot_rect(0).center();
        let wheel = |n| Input { cursor: over, wheel: n, ..Default::default() };
        assert!(p.pointer(&l, &wheel(-1), 1., M));
        assert_eq!(kinds(&mut p), [PanelEventKind::ListScroll { node_id: "items".into(), first_visible: 3 }]);
        click(&mut p, &l, g.slot_rect(0).center(), 2.);
        assert_eq!(kinds(&mut p), [select("items", 3)], "slot 0 is row 3 now");
        for i in 0..400 {
            p.pointer(&l, &wheel(-2), 3. + i as f64, M);
        }
        assert_eq!(p.list("items").unwrap().first_visible(), 500 - page, "clamped at the end");
        let scrolls = p.take_events();
        assert!(scrolls.iter().all(|e| matches!(e.kind, PanelEventKind::ListScroll { .. })));
        assert!(scrolls.len() < 400, "only real changes report");
        for i in 0..400 {
            p.pointer(&l, &wheel(3), 500. + i as f64, M);
        }
        assert_eq!(p.list("items").unwrap().first_visible(), 0, "clamped at the start");
        p.take_events();
        p.pointer(&l, &wheel(1), 900., M);
        assert!(p.take_events().is_empty(), "no scroll past the start, no event");
    }

    #[test]
    fn the_wheel_over_the_window_but_off_the_list_is_taken_and_scrolls_nothing() {
        let mut p = panel();
        let l = lay(&p);
        let wheel = Input { cursor: rect_of(&l, "info").center(), wheel: -1, ..Default::default() };
        assert!(p.pointer(&l, &wheel, 0., M));
        assert_eq!(p.list("items").unwrap().first_visible(), 0);
        assert!(p.take_events().is_empty());
    }

    #[test]
    fn keys_move_the_list_selection_while_no_search_is_focused() {
        let mut p = panel();
        let l = lay(&p);
        p.pointer(&l, &hover(geom_of(&l).slot_rect(0).center()), 0., M);
        assert!(p.key(&Key::Down));
        assert!(p.key(&Key::Down));
        assert!(p.key(&Key::PageDown));
        let page = p.list("items").unwrap().page_rows();
        assert_eq!(p.list("items").unwrap().selected(), Some(1 + page));
        assert!(p.key(&Key::End));
        assert_eq!(p.list("items").unwrap().selected(), Some(499));
        assert!(p.key(&Key::Home));
        assert_eq!(p.list("items").unwrap().selected(), Some(0));
        assert_eq!(p.list("items").unwrap().first_visible(), 0);
        let ks = kinds(&mut p);
        assert_eq!(ks[0], select("items", 0));
        assert!(ks.iter().any(|k| matches!(k, PanelEventKind::ListScroll { .. })), "keyboard scrolling reports too: {ks:?}");
        assert!(!p.key(&Key::Char('x')) && !p.key(&Key::Backspace) && !p.key(&Key::Enter), "text keys are not taken without a focused search");
        assert!(!p.captures_keyboard());
    }

    #[test]
    fn the_search_box_edits_report_and_capture_the_keyboard() {
        let mut p = panel();
        let l = lay(&p);
        let g = geom_of(&l);
        p.set_rows("items", rows(0..10));
        click(&mut p, &l, g.search.unwrap().center(), 0.);
        assert!(p.captures_keyboard());
        assert!(p.take_events().is_empty(), "focusing is silent");
        assert!(p.key(&Key::Char('a')) && p.key(&Key::Char('b')));
        assert_eq!(kinds(&mut p), [search("items", "a"), search("items", "ab")]);
        assert!(p.rows("items").unwrap().is_empty(), "a new filter drops the rows of the old one");
        assert!(p.key(&Key::Left) && p.key(&Key::Char('X')));
        assert_eq!(p.list("items").unwrap().search_text(), "aXb");
        assert_eq!(p.list("items").unwrap().search().unwrap().caret(), 2);
        p.take_events();
        assert!(p.key(&Key::SelectAll) && p.key(&Key::Char('z')));
        assert_eq!(p.list("items").unwrap().search_text(), "z", "typing replaces a selection");
        assert!(p.key(&Key::Backspace));
        assert_eq!(kinds(&mut p).last(), Some(&search("items", "")));
        assert!(p.key(&Key::Char('q')) && p.key(&Key::Up), "a focused search takes every key");
        p.take_events();
        assert!(p.key(&Key::Escape));
        assert!(p.is_open(), "the first Escape clears and leaves the search");
        assert_eq!(kinds(&mut p), [search("items", "")]);
        assert!(!p.captures_keyboard());
        assert!(p.key(&Key::Escape) && !p.is_open(), "the second closes the panel");
    }

    #[test]
    fn a_press_outside_the_search_box_blurs_it_even_outside_the_window() {
        let mut p = panel();
        let l = lay(&p);
        click(&mut p, &l, geom_of(&l).search.unwrap().center(), 0.);
        assert!(p.captures_keyboard());
        assert_eq!(click(&mut p, &l, [5., 5.], 1.), (false, false));
        assert!(!p.captures_keyboard());
    }

    // ---- retained state ----

    #[test]
    fn set_tree_keeps_the_state_of_widgets_that_keep_their_id() {
        let mut p = panel();
        let l = lay(&p);
        let g = geom_of(&l);
        click(&mut p, &l, tab_rect(&l, 1).center(), 0.);
        click(&mut p, &l, g.search.unwrap().center(), 1.);
        p.key(&Key::Char('q'));
        p.set_rows("items", rows(400..401));
        p.lists.get_mut("items").unwrap().list.select(400, false);
        p.set_tree(tree_with(500, 0));
        assert_eq!(p.active_tab("tabs"), Some(1), "the user's tab survives a tree with the same selected");
        assert_eq!(p.list("items").unwrap().search_text(), "q");
        assert_eq!(p.list("items").unwrap().selected(), Some(400));
        assert!(p.rows("items").unwrap().get(400).is_some());
        assert!(p.captures_keyboard(), "focus survives too");
        p.set_tree(tree_with(500, 2));
        assert_eq!(p.active_tab("tabs"), Some(2), "the mod moved the tab bar");
        p.set_tree(tree_with(10, 7));
        assert_eq!(p.active_tab("tabs"), Some(2), "selected is clamped to the tabs there are");
        assert_eq!(p.list("items").unwrap().selected(), None, "the selection fell off the shorter list");
        assert!(p.rows("items").unwrap().get(400).is_none());
        p.take_events();
        p.set_tree(button("only", "Only", true));
        assert!(p.list("items").is_none() && p.active_tab("tabs").is_none(), "widgets that left the tree are forgotten");
        assert!(!p.captures_keyboard());
        assert!(!p.set_rows("items", vec![]));
        assert!(p.take_events().is_empty(), "tree changes are not user events");
    }

    #[test]
    fn the_search_box_follows_the_trees_search_flag() {
        let mut p = panel();
        let with = |search| PanelNode::Window {
            id: "w".into(),
            title: String::new(),
            w: 1600.,
            h: 1200.,
            children: vec![PanelNode::List { id: "items".into(), virtual_count: 5, search, row_height: 40. }],
        };
        p.set_tree(with(false));
        assert!(p.list("items").unwrap().search().is_none());
        assert!(geom_of(&lay(&p)).search.is_none());
        p.set_tree(with(true));
        assert!(p.list("items").unwrap().search().is_some());
        assert!(geom_of(&lay(&p)).search.is_some());
    }

    #[test]
    fn rows_are_stored_in_chunks_and_a_sparse_index_space_stays_small() {
        let mut p = ModPanelState::new("p");
        p.set_tree(tree_with(90_000, 0));
        assert!(p.set_rows("items", rows(0..100)));
        assert!(p.set_rows("items", rows(89_000..89_050)));
        assert!(p.set_rows("items", rows(89_990..90_010)), "rows past the count are dropped");
        let store = p.rows("items").unwrap();
        assert_eq!(store.len(), 100 + 50 + 10);
        assert_eq!(store.chunk_count(), 5, "0..100 spans chunks 0-1, 89_000..89_050 chunks 1390-1391, 89_990..90_000 chunk 1406");
        assert_eq!(store.get(99).unwrap().text, "row 99");
        assert_eq!(store.get(89_049).unwrap().text, "row 89049");
        assert!(store.get(100).is_none() && store.get(50_000).is_none() && store.get(90_000).is_none());
        let mut again = rows(5..6);
        again[0].text = "changed".into();
        p.set_rows("items", again);
        assert_eq!(p.rows("items").unwrap().get(5).unwrap().text, "changed");
        assert_eq!(p.rows("items").unwrap().len(), 160, "a row is replaced, not added");
    }

    #[test]
    fn row_store_evicts_the_chunks_farthest_from_the_view() {
        let row = |index| PanelRow { index, text: String::new(), sprite: None, rgba: 0 };
        let mut s = RowStore::default();
        for c in 0..(MAX_CHUNKS as u32 + 40) {
            s.set(row(c * CHUNK_ROWS));
        }
        assert_eq!(s.chunk_count(), MAX_CHUNKS + 40);
        s.evict_far(0);
        assert_eq!(s.chunk_count(), MAX_CHUNKS);
        assert!(s.get(0).is_some() && s.get((MAX_CHUNKS as u32 - 1) * CHUNK_ROWS).is_some());
        assert!(s.get((MAX_CHUNKS as u32 + 39) * CHUNK_ROWS).is_none(), "the far end went");
        let mid = 300 * CHUNK_ROWS;
        for c in 0..40 {
            s.set(row((MAX_CHUNKS as u32 + 100 + c) * CHUNK_ROWS));
        }
        s.evict_far(mid);
        assert_eq!(s.chunk_count(), MAX_CHUNKS);
        assert!(s.get(mid).is_some(), "the rows near the view stay");
        s.retain_below(70);
        assert_eq!((s.chunk_count(), s.len()), (2, 2), "chunk 0 keeps row 0, chunk 1 keeps row 64");
        s.clear();
        assert!(s.is_empty());
    }

    // ---- events on the wire ----

    #[test]
    fn every_event_kind_a_panel_emits_round_trips_through_the_wire_format() {
        let mut p = ModPanelState::new("p");
        let mut root = tree_with(500, 0);
        if let PanelNode::Window { children, .. } = &mut root {
            children.insert(
                1,
                PanelNode::TextInput { id: "query".into(), value: String::new(), placeholder: "Type...".into() },
            );
        }
        p.set_tree(root);
        p.open();
        let l = lay(&p);
        let g = geom_of(&l);
        click(&mut p, &l, rect_of(&l, "ok").center(), 0.);
        click(&mut p, &l, tab_rect(&l, 1).center(), 1.);
        p.pointer(&l, &Input { cursor: g.slot_rect(0).center(), wheel: -1, ..Default::default() }, 2., M);
        click(&mut p, &l, g.slot_rect(2).center(), 3.);
        click(&mut p, &l, g.search.unwrap().center(), 4.);
        p.key(&Key::Char('k'));
        click(&mut p, &l, rect_of(&l, "query").center(), 5.);
        p.key(&Key::Char('9'));
        p.key(&Key::Escape);
        p.key(&Key::Escape);
        let events = p.take_events();
        let mut seen = [false; 7];
        for ev in &events {
            assert_eq!(ev.panel_id, "p");
            let back = PanelEvent::decode(&ev.encode().unwrap()).unwrap();
            assert_eq!(&back, ev);
            seen[match ev.kind {
                PanelEventKind::ButtonClick { .. } => 0,
                PanelEventKind::TabSelect { .. } => 1,
                PanelEventKind::ListScroll { .. } => 2,
                PanelEventKind::ListSelect { .. } => 3,
                PanelEventKind::SearchChange { .. } => 4,
                PanelEventKind::Close => 5,
                PanelEventKind::TextChange { .. } => 6,
            }] = true;
        }
        assert_eq!(seen, [true; 7], "{events:?}");
        assert_eq!(events[0].kind, PanelEventKind::ButtonClick { node_id: "ok".into() });
        assert_eq!(events[1].kind, PanelEventKind::TabSelect { node_id: "tabs".into(), index: 1 });
        assert_eq!(events.last().unwrap().kind, PanelEventKind::Close);
    }

    // ---- drawing ----

    fn flat_theme() -> PanelTheme {
        let c = |r: f32, g: f32, b: f32| [r, g, b, 1.];
        PanelTheme {
            window: c(0., 0., 1.),
            border: c(1., 1., 1.),
            title_bar: c(0., 1., 1.),
            button: c(0., 1., 0.),
            button_hover: c(1., 1., 0.),
            button_pressed: c(0.5, 0., 0.),
            button_disabled: c(0.5, 0.5, 0.5),
            tab: c(0.2, 0.2, 0.2),
            tab_selected: c(1., 0., 1.),
            list: ListTheme { bg: c(0.1, 0.1, 0.1), row_hover: c(0.9, 0.9, 0.2), row_selected: c(1., 0., 0.), bar_track: c(0., 0., 0.), bar_thumb: c(0.8, 0.8, 0.8), search: Default::default() },
            ..Default::default()
        }
    }

    /// One frame at `w` x `h`: the draw list, what the panel reported, the layout it drew and `ui.consumed`.
    fn frame(h: &mut Harness, p: &mut ModPanelState, input: &Input, w: u32, hh: u32) -> (DrawList, PanelFrame, PanelLayout, bool) {
        let mut out = None;
        let mut consumed = false;
        let list = h.frame(input, w, hh, |ui| {
            let k = p.scale().px_per_unit(ui.h);
            let style = Style::new(p.theme.face, units::TEXT_PT * k / ui.scale, p.theme.text);
            let layout = p.layout([ui.w, ui.h], &|s| ui.text_width(s, &style));
            let f = p.draw(ui);
            consumed = ui.consumed;
            out = Some((f, layout));
        });
        let (f, layout) = out.unwrap();
        (list, f, layout.expect("a tree"), consumed)
    }

    fn rgb(p: [u8; 4]) -> [u8; 3] {
        [p[0], p[1], p[2]]
    }

    #[test]
    fn raster_draws_the_window_chrome_tabs_buttons_and_list() {
        let mut h = Harness::new();
        let mut p = panel();
        p.set_theme(flat_theme());
        p.set_rows("items", rows(0..40));
        let (w, hh) = (1920u32, 1080u32);
        let (_, _, l, _) = frame(&mut h, &mut p, &idle(), w, hh);
        let g = geom_of(&l);
        click(&mut p, &l, g.slot_rect(1).center(), 0.);
        let cursor = hover(rect_of(&l, "ok").center());
        let (list, f, l, consumed) = frame(&mut h, &mut p, &cursor, w, hh);
        assert!(f.consumed && consumed, "the cursor is over the window");
        assert_eq!(f.window, Some(l.window));
        let px = h.render(&list, w, hh);
        let at = |x: f32, y: f32| rgb(pixel(&px, w, x, y));
        let g = geom_of(&l);
        assert_eq!(pixel(&px, w, 3., 3.)[3], 0, "nothing outside the window");
        assert_eq!(at(l.window.x + 6., l.window.bottom() - 6.), [0, 0, 255], "window background");
        assert_eq!(at(l.window.x + 1., l.window.y + 40.), [255, 255, 255], "border");
        assert_eq!(at(l.title_bar.right() - l.close.w - 4., l.title_bar.y + 3.), [0, 255, 255], "title bar");
        let (tab0, tab1) = (tab_rect(&l, 0), tab_rect(&l, 1));
        assert_eq!(at(tab0.x + 1., tab0.y + 1.), [255, 0, 255], "the selected tab");
        assert_eq!(at(tab1.x + 1., tab1.y + 1.), [51, 51, 51], "another tab");
        let (ok, no) = (rect_of(&l, "ok"), rect_of(&l, "no"));
        assert_eq!(at(ok.x + 1., ok.y + 1.), [255, 255, 0], "the hovered button");
        assert_eq!(at(no.x + 1., no.y + 1.), [128, 128, 128], "the disabled button");
        assert_eq!(at(g.slot_rect(1).right() - 3., g.slot_rect(1).y + 2.), [255, 0, 0], "the selected row");
        assert_eq!(at(g.slot_rect(0).right() - 3., g.slot_rect(0).y + 2.), [26, 26, 26], "a plain row");
        let info = rect_of(&l, "info");
        let red_text = (info.x as u32..info.right() as u32).any(|x| (info.y as u32..info.bottom() as u32).any(|y| at(x as f32, y as f32) == [255, 0, 0]));
        assert!(red_text, "the text block is drawn in its own colour");
        let thumb = (g.bar.y as u32..g.bar.bottom() as u32).any(|y| at(g.bar.x + 1., y as f32) == [204, 204, 204]);
        assert!(thumb, "the scroll thumb");
    }

    #[test]
    fn a_tab_label_wider_than_its_squeezed_tab_is_fitted_and_never_reaches_the_next_tab() {
        let mut h = Harness::new();
        let mut p = ModPanelState::new("p");
        p.set_tree(PanelNode::Window {
            id: "w".into(),
            title: String::new(),
            w: 420.,
            h: 600.,
            children: vec![PanelNode::TabBar { id: "tabs".into(), tabs: vec!["Runewords".into(), "Gems and Jewels".into(), "Sockets".into()], selected: 0 }],
        });
        p.open();
        let mut theme = flat_theme();
        theme.text = [1., 0., 0., 1.];
        p.set_theme(theme);
        let (w, hh) = (1920u32, 1080u32);
        let (list, _, l, _) = frame(&mut h, &mut p, &idle(), w, hh);
        let px = h.render(&list, w, hh);
        let rects: Vec<Rect> = (0..3).map(|i| tab_rect(&l, i)).collect();
        let red = |x: u32, y: u32| {
            let p = pixel(&px, w, x as f32, y as f32);
            p[0] > 200 && p[1] < 60 && p[2] < 60
        };
        let ink_in = |r: Rect| (r.x as u32..r.right() as u32).any(|x| (r.y as u32..r.bottom() as u32).any(|y| red(x, y)));
        for r in &rects {
            assert!(ink_in(*r), "each tab writes its label inside its own rect: {r:?}");
        }
        for pair in rects.windows(2) {
            let gap = Rect::new(pair[0].right(), pair[0].y, pair[1].x - pair[0].right(), pair[0].h);
            assert!(gap.w >= 1. && !ink_in(gap), "no label ink between {:?} and {:?}", pair[0], pair[1]);
        }
        let (first, last) = (rects[0], rects[2]);
        assert!(!ink_in(Rect::new(first.x - 20., first.y, 19., first.h)) && !ink_in(Rect::new(last.right() + 1., last.y, 20., last.h)), "nor outside the strip");
    }

    #[test]
    fn a_row_text_wider_than_its_room_is_cut_with_dots_to_fit() {
        let ten = &|s: &str| s.chars().count() as f32 * 10.;
        assert_eq!(ellipsized("Short", 100., ten), "Short");
        assert_eq!(ellipsized("exactly ten", 110., ten), "exactly ten");
        assert_eq!(ellipsized("A very long item name", 100., ten), "A very ...");
        assert_eq!(ellipsized("A very long item name", 40., ten), "A...");
        assert_eq!(ellipsized("A very long item name", 30., ten), "", "no room for one letter and the dots");
        assert_eq!(ellipsized("Ünïcode name", 80., ten), "Ünïco...");
        assert_eq!(ellipsized("", 0., ten), "");
    }

    #[test]
    fn a_pressed_button_shows_its_pressed_look() {
        let mut h = Harness::new();
        let mut p = panel();
        p.set_theme(flat_theme());
        let (w, hh) = (1280u32, 720u32);
        let (_, _, l, _) = frame(&mut h, &mut p, &idle(), w, hh);
        let ok = rect_of(&l, "ok");
        let (list, ..) = frame(&mut h, &mut p, &press_at(ok.center()), w, hh);
        let px = h.render(&list, w, hh);
        assert_eq!(rgb(pixel(&px, w, ok.x + 1., ok.y + 1.)), [128, 0, 0]);
    }

    #[test]
    fn rows_draw_their_text_colour_and_sprite_and_a_missing_row_no_text() {
        let mut h = Harness::new();
        h.assets.insert_sheet("icons/test", Sheet::solid("icons/test", 16, 16, 1, [255, 128, 0, 255]));
        let mut p = panel();
        p.set_theme(flat_theme());
        p.set_rows(
            "items",
            vec![
                PanelRow { index: 0, text: "green row".into(), sprite: None, rgba: 0x00FF00FF },
                PanelRow { index: 1, text: "icon row".into(), sprite: Some("icons/test".into()), rgba: 0 },
            ],
        );
        let (w, hh) = (1280u32, 720u32);
        let (list, _, l, _) = frame(&mut h, &mut p, &idle(), w, hh);
        let px = h.render(&list, w, hh);
        let g = geom_of(&l);
        let any = |r: Rect, color: [u8; 3]| (r.x as u32..r.right() as u32).any(|x| (r.y as u32..r.bottom() as u32).any(|y| rgb(pixel(&px, w, x as f32, y as f32)) == color));
        assert!(any(g.slot_rect(0), [0, 255, 0]), "row colour");
        assert!(any(g.slot_rect(1), [255, 128, 0]), "row sprite");
        assert!(!any(g.slot_rect(0), [255, 128, 0]));
        assert!(!any(g.slot_rect(2), [255, 255, 255]), "a row not loaded yet has no text");
    }

    #[test]
    fn a_closed_panel_or_one_without_a_tree_draws_nothing_and_takes_nothing() {
        let mut h = Harness::new();
        let mut p = ModPanelState::new("p");
        let (w, hh) = (1280u32, 720u32);
        let list = h.frame(&hover([640., 360.]), w, hh, |ui| assert_eq!(p.draw(ui), PanelFrame::default()));
        assert!(list.quads.is_empty());
        p.open();
        let list = h.frame(&hover([640., 360.]), w, hh, |ui| assert_eq!(p.draw(ui), PanelFrame::default()));
        assert!(list.quads.is_empty(), "open without a tree");
        p.set_tree(tree_with(5, 0));
        p.close();
        let list = h.frame(&hover([640., 360.]), w, hh, |ui| assert!(!p.draw(ui).consumed));
        assert!(list.quads.is_empty());
    }

    #[test]
    fn a_whole_click_through_draw_reaches_the_mod_and_marks_the_ui_consumed() {
        let mut h = Harness::new();
        let mut p = panel();
        let (w, hh) = (1280u32, 720u32);
        let (_, _, l, _) = frame(&mut h, &mut p, &idle(), w, hh);
        let ok = rect_of(&l, "ok").center();
        let (_, f1, _, c1) = frame(&mut h, &mut p, &press_at(ok), w, hh);
        let (_, f2, _, c2) = frame(&mut h, &mut p, &release_at(ok), w, hh);
        assert!(f1.consumed && f2.consumed && c1 && c2);
        assert_eq!(kinds(&mut p), [PanelEventKind::ButtonClick { node_id: "ok".into() }]);
        let (_, f3, _, c3) = frame(&mut h, &mut p, &hover([2., 2.]), w, hh);
        assert!(!f3.consumed && !c3, "the pointer off the window is the game's");
    }

    #[test]
    fn classic_scale_draws_on_a_480_line_screen() {
        let mut h = Harness::new();
        let mut p = panel();
        p.set_scale(PanelScale::Classic);
        p.set_theme(PanelTheme { face: Face::Exocet, ..flat_theme() });
        p.set_rows("items", rows(0..30));
        let (w, hh) = (640u32, 480u32);
        let (list, f, l, _) = frame(&mut h, &mut p, &idle(), w, hh);
        let win = f.window.unwrap();
        assert_eq!(win, l.window);
        assert!(win.x >= 0. && win.right() <= 640. && win.y >= 0. && win.bottom() <= 480.);
        assert_whole(win, "classic window");
        assert!(list.quads.len() > 20);
        let px = h.render(&list, w, hh);
        assert_eq!(rgb(pixel(&px, w, win.x + 4., win.bottom() - 4.)), [0, 0, 255]);
        assert_eq!(PanelTheme::classic().face, Face::Formal);
    }

    #[test]
    fn rgba_colours_are_red_green_blue_alpha() {
        assert_eq!(rgba_color(0xFF0000FF), [1., 0., 0., 1.]);
        assert_eq!(rgba_color(0x00FF0080), [0., 1., 0., 128. / 255.]);
    }

    // ---- scale ----

    #[test]
    fn ninety_thousand_row_panel_frames_stay_under_a_millisecond() {
        let mut h = Harness::new();
        let mut p = ModPanelState::new("big");
        p.set_tree(tree_with(90_000, 0));
        p.open();
        for chunk in (0..90_000).step_by(1024) {
            p.set_rows("items", rows(chunk..(chunk + 1024).min(90_000)));
        }
        let store = p.rows("items").unwrap();
        assert!(store.chunk_count() <= MAX_CHUNKS && store.len() <= MAX_CHUNKS * CHUNK_ROWS as usize, "bounded storage: {} chunks", store.chunk_count());
        let (w, hh) = (1920u32, 1080u32);
        let (_, _, l, _) = frame(&mut h, &mut p, &idle(), w, hh);
        let over = geom_of(&l).slot_rect(1).center();
        let wheel = |n| Input { cursor: over, wheel: n, dt: 1. / 60., ..Default::default() };
        for _ in 0..3 {
            frame(&mut h, &mut p, &wheel(-2), w, hh);
        }
        let mut best = std::time::Duration::MAX;
        let mut quads = 0;
        for i in 0..400 {
            let input = wheel(if i % 2 == 0 { -3 } else { 2 });
            let t = Instant::now();
            let list = h.frame(&input, w, hh, |ui| {
                p.draw(ui);
            });
            best = best.min(t.elapsed());
            quads = list.quads.len();
        }
        assert!(quads < 3000, "bounded quads: {quads}");
        let first = p.list("items").unwrap().first_visible();
        assert!(first >= 600, "scrolled into the list: {first}");
        assert!(best.as_micros() < 1000, "a 90,000 row panel frame took {best:?} at best (limit 1 ms)");
        p.take_events();
        p.pointer(&l, &Input { cursor: over, wheel: -1_000_000, ..Default::default() }, 0., M);
        let last = 90_000 - p.list("items").unwrap().page_rows();
        assert_eq!(p.list("items").unwrap().first_visible(), last);
        assert_eq!(p.take_events().last().map(|e| e.kind.clone()), Some(PanelEventKind::ListScroll { node_id: "items".into(), first_visible: last }));
    }

    #[test]
    fn stone_chrome_sprites_draw_when_mounted_and_fall_back_when_absent() {
        let (w, hh) = (1280u32, 720u32);
        let sheet_quads = |list: &DrawList, needle: &str| {
            list.quads.iter().filter(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name.eq_ignore_ascii_case(needle))).count()
        };
        let mut h = Harness::new();
        let mut p = panel();
        let (fallback_list, _, _, _) = frame(&mut h, &mut p, &idle(), w, hh);
        assert_eq!(sheet_quads(&fallback_list, "chrome_window"), 0);
        assert_eq!(sheet_quads(&fallback_list, "chrome_close"), 0);
        assert_eq!(sheet_quads(&fallback_list, "chrome_button"), 0);

        h.assets.insert_sheet(CHROME_WINDOW_SHEET, Sheet::solid("chrome_window", 256, 256, 1, [60, 52, 44, 255]));
        h.assets.insert_sheet(CHROME_CLOSE_SHEET, Sheet::solid("chrome_close", 64, 64, 4, [180, 40, 40, 255]));
        h.assets.insert_sheet(CHROME_BUTTON_SHEET, Sheet::solid("chrome_button", 256, 64, 4, [120, 96, 64, 255]));
        let (skinned_list, _, l, _) = frame(&mut h, &mut p, &idle(), w, hh);
        assert_eq!(sheet_quads(&skinned_list, "chrome_window"), 9, "9-sliced stone window");
        assert_eq!(sheet_quads(&skinned_list, "chrome_close"), 1, "sprite close button");
        assert!(sheet_quads(&skinned_list, "chrome_button") >= 15, "3-sliced tabs and buttons");
        let px = h.render(&skinned_list, w, hh);
        let close_c = l.close.center();
        assert_eq!(rgb(pixel(&px, w, close_c[0], close_c[1])), [180, 40, 40]);
    }

    #[test]
    fn classic_ui_mode_clamps_inside_viewport_for_800x600_and_pillarboxed_1600x900() {
        let mut oversized = tree_with(50, 0);
        if let PanelNode::Window { w, h, .. } = &mut oversized {
            (*w, *h) = (2400., 1800.);
        }
        for (output, vp, expect_max) in [
            ([800., 600.], Rect::new(0., 0., 800., 600.), [CLASSIC_MAX_W, CLASSIC_MAX_H]),
            ([1600., 900.], Rect::new(200., 0., 1200., 900.), [CLASSIC_MAX_W * 1.5, CLASSIC_MAX_H * 1.5]),
        ] {
            let mode = UiMode::classic(vp, UiMode::CLASSIC_REF_SIZE);
            let l = layout_tree_in_mode(&oversized, mode, output, PanelScale::Hd, M);
            assert!(l.window.x >= vp.x && l.window.right() <= vp.right(), "{output:?}: {:?} outside {vp:?}", l.window);
            assert!(l.window.y >= vp.y && l.window.bottom() <= vp.bottom(), "{output:?}: {:?} outside {vp:?}", l.window);
            assert_eq!((l.window.w, l.window.h), (expect_max[0], expect_max[1]));
            assert_whole(l.window, "classic mode window");
            let em = crate::text::em_px(units::TEXT_PT * l.k / mode.scale(), mode.scale());
            assert!(em >= 12., "legible classic em {em} at {output:?}");
            for item in &l.items {
                let r = match item {
                    Placed::Text { rect, .. } | Placed::Tabs { rect, .. } | Placed::Button { rect, .. } | Placed::TextInput { rect, .. } => *rect,
                    Placed::List { geom, .. } => geom.rect,
                };
                assert!(r.x >= l.window.x && r.right() <= l.window.right() + 0.01 && r.y >= l.window.y && r.bottom() <= l.window.bottom() + 0.01, "{r:?} outside {:?}", l.window);
            }
        }
    }

    #[test]
    fn classic_ui_mode_draws_vector_chrome_and_handles_clicks_inside_pillarboxed_viewport() {
        let mut h = Harness::new();
        // Mount HD sprites only; UiMode::Classic looks up DC6 sheets so HD FrontEndOptionsBG stays absent and vector chrome draws.
        h.assets.insert_sheet(CHROME_WINDOW_SHEET, Sheet::solid("hd_window", 256, 256, 1, [90, 80, 70, 255]));
        h.assets.insert_sheet(CHROME_BUTTON_SHEET, Sheet::solid("hd_button", 256, 64, 4, [120, 100, 70, 255]));
        let vp = Rect::new(200., 0., 1200., 900.);
        let classic = UiMode::classic(vp, UiMode::CLASSIC_REF_SIZE);
        let mut p = panel();
        p.set_rows("items", rows(0..40));

        let draw_classic = |h: &mut Harness, p: &mut ModPanelState, inp: &Input| -> (DrawList, PanelFrame, PanelLayout, bool) {
            let mut out = None;
            let mut consumed = false;
            let list = h.frame(inp, 1600, 900, |ui| {
                ui.set_mode(classic);
                let k = classic_px_per_unit(ui.mode);
                let style = Style::new(Face::Formal, units::TEXT_PT * k / ui.scale, p.theme.text);
                let layout = p.layout_in_mode(ui.mode, [ui.w, ui.h], &|s| ui.text_width(s, &style)).unwrap();
                let f = p.draw(ui);
                consumed = ui.consumed;
                out = Some((f, layout));
            });
            let (f, layout) = out.unwrap();
            (list, f, layout, consumed)
        };

        let (list, f, l, _) = draw_classic(&mut h, &mut p, &idle());
        let win = f.window.expect("classic window");
        assert!(win.x >= vp.x && win.right() <= vp.right() && win.y >= vp.y && win.bottom() <= vp.bottom());
        assert!(
            list.quads.iter().all(|q| !matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name == "hd_window" || s.name == "hd_button")),
            "HD sprites are not used in classic mode"
        );
        // Clickable button and list row inside the pillarboxed classic viewport.
        let ok = rect_of(&l, "ok").center();
        let (_, f1, _, c1) = draw_classic(&mut h, &mut p, &press_at(ok));
        let (_, f2, _, c2) = draw_classic(&mut h, &mut p, &release_at(ok));
        assert!(f1.consumed && f2.consumed && c1 && c2);
        assert_eq!(kinds(&mut p), [PanelEventKind::ButtonClick { node_id: "ok".into() }]);

        let row0 = geom_of(&l).slot_rect(0).center();
        draw_classic(&mut h, &mut p, &press_at(row0));
        draw_classic(&mut h, &mut p, &release_at(row0));
        assert_eq!(kinds(&mut p), [select("items", 0)]);

        // Click outside the classic viewport in the left pillarbox bar is not consumed.
        let (_, f_out, _, c_out) = draw_classic(&mut h, &mut p, &hover([50., 450.]));
        assert!(!f_out.consumed && !c_out);

        // Classic buysellbtn close sprite renders when mounted in classic mode.
        h.assets.insert_sheet_for(classic, CLASSIC_CLOSE_SHEET, Sheet::solid("classic_buysell", 32, 32, 12, [210, 60, 60, 255]));
        let (list_close, _, l, _) = draw_classic(&mut h, &mut p, &idle());
        assert!(list_close.quads.iter().any(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name == "classic_buysell")));
        draw_classic(&mut h, &mut p, &press_at(l.close.center()));
        draw_classic(&mut h, &mut p, &release_at(l.close.center()));
        assert!(!p.is_open());
        assert_eq!(kinds(&mut p), [PanelEventKind::Close]);
    }

    fn text_change(node_id: &str, text: &str) -> PanelEventKind {
        PanelEventKind::TextChange { node_id: node_id.into(), text: text.into() }
    }

    #[test]
    fn text_input_layout_focus_typing_events_and_keyboard_capture() {
        let build = |val: &str| PanelNode::Window {
            id: "w".into(),
            title: "Inputs".into(),
            w: 1600.,
            h: 1200.,
            children: vec![
                PanelNode::Row {
                    id: "row".into(),
                    children: vec![
                        PanelNode::TextBlock { id: "lbl".into(), text: "Filter".into(), rgba: 0 },
                        PanelNode::TextInput { id: "filter".into(), value: val.into(), placeholder: "Search...".into() },
                        button("go", "Go", true),
                    ],
                },
                PanelNode::TextInput { id: "standalone".into(), value: String::new(), placeholder: "Number".into() },
                PanelNode::List { id: "items".into(), virtual_count: 20, search: true, row_height: 50. },
            ],
        };

        let mut p = ModPanelState::new("p");
        p.set_tree(build("hi"));
        p.open();
        let l = lay(&p);

        let (lbl, filter, go, standalone, list) = (
            rect_of(&l, "lbl"),
            rect_of(&l, "filter"),
            rect_of(&l, "go"),
            rect_of(&l, "standalone"),
            rect_of(&l, "items"),
        );
        assert!(filter.x >= lbl.right() && go.x >= filter.right());
        assert!(near(go.right(), l.body.right()), "Row fills width cleanly: {} vs {}", go.right(), l.body.right());
        assert!(near(standalone.w, l.body.w), "Column TextInput spans body width");
        assert!(list.h > 200., "TextInput does not steal vertical flex height from List");
        assert_eq!(l.hit(filter.center()), Hit::TextInput { id: "filter".into() });
        assert_eq!(p.text_input("filter").unwrap().text(), "hi");
        assert!(!p.captures_keyboard());

        click(&mut p, &l, filter.center(), 0.);
        assert!(p.captures_keyboard());
        assert!(p.text_input("filter").unwrap().is_focused());
        assert!(p.key(&Key::Char('!')) && p.key(&Key::Left) && p.key(&Key::Char('X')));
        assert_eq!(p.text_input("filter").unwrap().text(), "hiX!");
        assert_eq!(p.text_input("filter").unwrap().caret(), 3);
        assert_eq!(kinds(&mut p), [text_change("filter", "hi!"), text_change("filter", "hiX!")]);

        // Re-sending the tree with the unchanged initial value preserves live edits and caret.
        p.set_tree(build("hi"));
        assert_eq!(p.text_input("filter").unwrap().text(), "hiX!");
        assert_eq!(p.text_input("filter").unwrap().caret(), 3);
        assert!(p.captures_keyboard());

        // Echoing back the current value also preserves caret position.
        p.set_tree(build("hiX!"));
        assert_eq!(p.text_input("filter").unwrap().caret(), 3);

        // A genuinely new value from the mod updates the input text.
        p.set_tree(build("reset"));
        assert_eq!(p.text_input("filter").unwrap().text(), "reset");

        // Paste, Backspace, Delete, and SelectAll all emit TextChange.
        assert!(p.key(&Key::SelectAll) && p.key(&Key::Paste("123".into())));
        assert!(p.key(&Key::Backspace) && p.key(&Key::Home) && p.key(&Key::Delete));
        assert_eq!(p.text_input("filter").unwrap().text(), "2");
        assert_eq!(
            kinds(&mut p),
            [text_change("filter", "123"), text_change("filter", "12"), text_change("filter", "2")]
        );

        // Clicking another TextInput blurs the first; clicking List search blurs TextInput.
        click(&mut p, &l, standalone.center(), 1.);
        assert!(!p.text_input("filter").unwrap().is_focused());
        assert!(p.text_input("standalone").unwrap().is_focused());
        assert!(p.captures_keyboard());
        let g = geom_of(&l);
        click(&mut p, &l, g.search.unwrap().center(), 2.);
        assert!(!p.text_input("standalone").unwrap().is_focused());
        assert!(p.list("items").unwrap().search_focused());
        assert!(p.captures_keyboard());

        // Escape clears & blurs TextInput first, then closes panel on second Escape.
        click(&mut p, &l, filter.center(), 3.);
        p.take_events();
        assert!(p.key(&Key::Escape));
        assert!(p.is_open() && !p.captures_keyboard());
        assert_eq!(kinds(&mut p), [text_change("filter", "")]);
        assert!(p.key(&Key::Escape) && !p.is_open());
        assert_eq!(kinds(&mut p), [PanelEventKind::Close]);

        // Raster draw paints the focused gold border and placeholder without panicking.
        p.open();
        let mut h = Harness::new();
        let (list, _, l, _) = frame(&mut h, &mut p, &press_at(rect_of(&l, "standalone").center()), 1920, 1080);
        let px = h.render(&list, 1920, 1080);
        let sr = rect_of(&l, "standalone");
        let focused_px = rgb(pixel(&px, 1920, sr.x, sr.y));
        let expect = SearchTheme::default().border_focused;
        assert_eq!(focused_px, [(expect[0] * 255.).round() as u8, (expect[1] * 255.).round() as u8, (expect[2] * 255.).round() as u8]);
    }

    fn rects_overlap(a: Rect, b: Rect) -> bool {
        a.x < b.right() - 0.01 && a.right() > b.x + 0.01 && a.y < b.bottom() - 0.01 && a.bottom() > b.y + 0.01
    }

    fn dev_menu_tree() -> PanelNode {
        PanelNode::Window {
            id: "dev".into(),
            title: "Developer Menu".into(),
            w: 1794.,
            h: 1504.,
            children: vec![
                PanelNode::TabBar {
                    id: "tabs".into(),
                    tabs: vec!["Items".into(), "Travel".into(), "Character".into(), "Unlocks".into(), "Quests".into()],
                    selected: 0,
                },
                PanelNode::Row {
                    id: "input_row".into(),
                    children: vec![
                        PanelNode::TextBlock { id: "input_lbl".into(), text: "Search / level".into(), rgba: 0 },
                        PanelNode::TextInput { id: "input".into(), value: String::new(), placeholder: "Type to filter...".into() },
                    ],
                },
                PanelNode::TabBar {
                    id: "cats".into(),
                    tabs: vec![
                        "All".into(),
                        "Uniques".into(),
                        "Sets".into(),
                        "Charms".into(),
                        "Quest / misc".into(),
                        "Bases".into(),
                        "Runewords".into(),
                    ],
                    selected: 0,
                },
                PanelNode::List { id: "rows".into(), virtual_count: 500, search: false, row_height: 64. },
                PanelNode::TextBlock { id: "header".into(), text: "Page 1 of 42 (500 matches)".into(), rgba: 0xC7B377FF },
                PanelNode::TextBlock { id: "status".into(), text: "Ready.\nCtrl+F12 closes this menu.".into(), rgba: 0xC7B377FF },
            ],
        }
    }

    fn assert_items_contained_and_disjoint(l: &PanelLayout) {
        let rects: Vec<Rect> = l
            .items
            .iter()
            .map(|item| match item {
                Placed::Text { rect, .. } | Placed::Tabs { rect, .. } | Placed::Button { rect, .. } | Placed::TextInput { rect, .. } => *rect,
                Placed::List { geom, .. } => geom.rect,
            })
            .collect();
        for &r in &rects {
            assert!(
                r.x >= l.window.x - 0.01 && r.right() <= l.window.right() + 0.01 && r.y >= l.window.y - 0.01 && r.bottom() <= l.window.bottom() + 0.01,
                "{r:?} outside {:?}",
                l.window
            );
        }
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                assert!(!rects_overlap(rects[i], rects[j]), "item {i} {:?} overlaps item {j} {:?}", rects[i], rects[j]);
            }
        }
    }

    #[test]
    fn dev_panel_hd_and_classic_2d_sizing_and_row_counts() {
        let root = dev_menu_tree();
        for (screen, expect_w, expect_h) in [([3840., 2160.], 1794., 1504.), ([1920., 1080.], 897., 752.)] {
            let l = layout_tree_in_mode(&root, UiMode::Hd, screen, PanelScale::Hd, M);
            assert!(near(l.window.w, expect_w) && near(l.window.h, expect_h), "{screen:?}: {:?}", l.window);
            let Placed::List { geom, .. } = l.item("rows").unwrap() else { unreachable!() };
            assert!(geom.page_rows() >= 12, "HD {screen:?} page_rows {} < 12", geom.page_rows());
            assert_items_contained_and_disjoint(&l);
        }

        for (output, vp, ref_sz) in [
            ([800., 600.], Rect::new(0., 0., 800., 600.), [800., 600.]),
            ([1066., 600.], Rect::new(0., 0., 1066., 600.), [1066., 600.]),
            ([1600., 900.], Rect::new(200., 0., 1200., 900.), [800., 600.]),
        ] {
            let mode = UiMode::classic(vp, ref_sz);
            let s = mode.scale();
            let l = layout_tree_in_mode(&root, mode, output, PanelScale::Hd, M);
            assert!(l.window.w <= CLASSIC_MAX_W * s + 0.01 && l.window.h <= CLASSIC_MAX_H * s + 0.01, "{output:?}: {:?}", l.window);
            assert!(l.window.x >= vp.x && l.window.right() <= vp.right() && l.window.y >= vp.y && l.window.bottom() <= vp.bottom());
            let center_err = ((l.window.x + l.window.w * 0.5) - (vp.x + vp.w * 0.5)).abs();
            assert!(center_err <= 1.0, "centered in {vp:?}: {:?}", l.window);
            assert_whole(l.window, "classic dev window");
            let em = crate::text::em_px(units::TEXT_PT * l.k / s, s);
            assert!(em >= 12., "readable classic em {em} at {output:?}");
            let Placed::List { geom, .. } = l.item("rows").unwrap() else { unreachable!() };
            assert!(geom.page_rows() >= 8, "Classic {output:?} page_rows {} < 8", geom.page_rows());
            assert_items_contained_and_disjoint(&l);
        }
    }

    #[test]
    fn classic_button_chrome_selects_dc6_by_width_and_falls_back_cleanly() {
        let theme = PanelTheme::classic();
        assert_eq!(theme.face, Face::Formal);
        assert_eq!(theme.window, [0.03, 0.03, 0.04, 0.97]);
        assert_eq!(theme.border, [150. / 255., 130. / 255., 80. / 255., 1.]);

        let vp = Rect::new(0., 0., 800., 600.);
        let classic = UiMode::classic(vp, [800., 600.]);
        let mut h = Harness::new();

        // Without DC6 button sheets mounted, paint_button_chrome falls back to vector chrome.
        let mut used_sprite = true;
        let list = h.frame(&idle(), 800, 600, |ui| {
            ui.set_mode(classic);
            used_sprite = paint_button_chrome(ui, Rect::new(20., 20., 96., 28.), true, false, false, false, theme.button);
        });
        assert!(!used_sprite);
        assert!(list.quads.len() >= 5, "fill + 4 gold border edges");

        // Mount narrow, medium, and 2-piece wide DC6 sheets and verify selection by logical width.
        h.assets.insert_sheet_for(classic, CLASSIC_BUTTON_NARROW_SHEET, Sheet::solid("dc6_narrow", 96, 32, 2, [100, 90, 70, 255]));
        h.assets.insert_sheet_for(classic, CLASSIC_BUTTON_MEDIUM_SHEET, Sheet::solid("dc6_medium", 128, 32, 2, [110, 95, 75, 255]));
        let mut wide = Sheet::solid("dc6_wide", 256, 32, 4, [120, 100, 80, 255]);
        wide.frame_rects = vec![[0, 0, 256, 32], [256, 0, 16, 32], [512, 0, 256, 32], [768, 0, 16, 32]];
        h.assets.insert_sheet_for(classic, CLASSIC_BUTTON_WIDE_SHEET, wide);

        let sheet_names = |list: &DrawList| -> Vec<String> {
            list.quads
                .iter()
                .filter_map(|q| match &q.tex {
                    crate::draw::Tex::Sheet(s) => Some(s.name.clone()),
                    _ => None,
                })
                .collect()
        };

        let narrow_list = h.frame(&idle(), 800, 600, |ui| {
            ui.set_mode(classic);
            assert!(paint_button_chrome(ui, Rect::new(20., 20., 96., 28.), true, false, false, false, theme.button));
        });
        assert_eq!(sheet_names(&narrow_list), vec!["dc6_narrow"]);

        let medium_list = h.frame(&idle(), 800, 600, |ui| {
            ui.set_mode(classic);
            assert!(paint_button_chrome(ui, Rect::new(20., 20., 140., 28.), true, false, false, false, theme.button));
        });
        assert_eq!(sheet_names(&medium_list), vec!["dc6_medium"]);

        let wide_list = h.frame(&idle(), 800, 600, |ui| {
            ui.set_mode(classic);
            assert!(paint_button_chrome(ui, Rect::new(20., 20., 260., 28.), true, false, true, false, theme.button));
        });
        assert_eq!(sheet_names(&wide_list), vec!["dc6_wide", "dc6_wide"], "2-piece wide DC6 draws left and right halves");

        // Tiny widths (< 2px) on a 2-piece WideButtonBlank must never panic in clamp().
        let mut tiny_h = Harness::new();
        let mut tiny_wide = Sheet::solid("dc6_wide_only", 256, 32, 4, [120, 100, 80, 255]);
        tiny_wide.frame_rects = vec![[0, 0, 256, 32], [256, 0, 16, 32], [512, 0, 256, 32], [768, 0, 16, 32]];
        tiny_h.assets.insert_sheet_for(classic, CLASSIC_BUTTON_WIDE_SHEET, tiny_wide);
        for w in [1.0f32, 0.5] {
            let tiny_list = tiny_h.frame(&idle(), 800, 600, |ui| {
                ui.set_mode(classic);
                assert!(paint_button_chrome(ui, Rect::new(20., 20., w, 28.), true, false, false, false, theme.button));
            });
            assert_eq!(sheet_names(&tiny_list), vec!["dc6_wide_only"], "single-frame fallback at width {w}");
        }
        let zero_list = tiny_h.frame(&idle(), 800, 600, |ui| {
            ui.set_mode(classic);
            assert!(!paint_button_chrome(ui, Rect::new(20., 20., 0., 28.), true, false, false, false, theme.button));
        });
        assert!(zero_list.quads.is_empty());
    }

    #[test]
    fn overflowing_row_with_text_input_and_wide_fixed_children_stays_contained_without_overlap() {
        let root = PanelNode::Window {
            id: "w".into(),
            title: "Narrow".into(),
            w: 500.,
            h: 600.,
            children: vec![
                PanelNode::Row {
                    id: "crowded".into(),
                    children: vec![
                        PanelNode::TextBlock { id: "lbl".into(), text: "Very wide descriptive label text".into(), rgba: 0 },
                        PanelNode::TextInput { id: "inp".into(), value: String::new(), placeholder: "Type".into() },
                        button("btn", "Wide Action Button Label", true),
                    ],
                },
                PanelNode::TextBlock { id: "below".into(), text: "Next row must not be overlapped".into(), rgba: 0 },
            ],
        };
        for (mode, screen) in [
            (UiMode::Hd, [1920., 1080.]),
            (UiMode::classic(Rect::new(0., 0., 800., 600.), [800., 600.]), [800., 600.]),
        ] {
            let l = layout_tree_in_mode(&root, mode, screen, PanelScale::Hd, M);
            assert_items_contained_and_disjoint(&l);
            let lbl = rect_of(&l, "lbl");
            let below = rect_of(&l, "below");
            assert!(lbl.bottom() <= below.y + 0.01, "shrunk TextBlock {lbl:?} must not overlap {below:?}");
        }
    }

    #[test]
    fn controlled_text_input_preserves_live_text_and_caret_across_multi_key_frame_echoes() {
        let build = |val: &str| PanelNode::Window {
            id: "w".into(),
            title: "Controlled".into(),
            w: 1200.,
            h: 800.,
            children: vec![PanelNode::TextInput { id: "q".into(), value: val.into(), placeholder: String::new() }],
        };
        let mut p = ModPanelState::new("p");
        p.set_tree(build("ab"));
        p.open();
        let l = lay(&p);
        click(&mut p, &l, rect_of(&l, "q").center(), 0.);
        assert!(p.key(&Key::Home) && p.key(&Key::Right));
        assert_eq!(p.text_input("q").unwrap().caret(), 1);

        // Type two characters mid-string in the same frame before the mod processes events.
        assert!(p.key(&Key::Char('X')) && p.key(&Key::Char('Y')));
        assert_eq!(p.text_input("q").unwrap().text(), "aXYb");
        assert_eq!(p.text_input("q").unwrap().caret(), 3);
        assert_eq!(kinds(&mut p), [text_change("q", "aXb"), text_change("q", "aXYb")]);

        // Controlled mod echoes the 1st intermediate value, then the 2nd final value.
        p.set_tree(build("aXb"));
        assert_eq!(p.text_input("q").unwrap().text(), "aXYb", "intermediate echo must not clobber live text");
        assert_eq!(p.text_input("q").unwrap().caret(), 3, "intermediate echo must not move caret");
        p.set_tree(build("aXYb"));
        assert_eq!(p.text_input("q").unwrap().text(), "aXYb");
        assert_eq!(p.text_input("q").unwrap().caret(), 3);

        // An external programmatic update still replaces the text.
        p.set_tree(build("cleared"));
        assert_eq!(p.text_input("q").unwrap().text(), "cleared");
    }

    #[test]
    fn classic_760x502_dev_panel_travel_list_fits_whole_rows_strictly_above_status() {
        let travel_tree = PanelNode::Window {
            id: "dev".into(),
            title: "Developer menu".into(),
            w: 1794.,
            h: 1504.,
            children: vec![
                PanelNode::TabBar {
                    id: "tabs".into(),
                    tabs: vec!["Items".into(), "Travel".into(), "Character".into(), "Unlocks".into(), "Quests".into()],
                    selected: 1,
                },
                PanelNode::List { id: "travel".into(), virtual_count: 100, search: true, row_height: 64. },
                PanelNode::TextBlock { id: "status".into(), text: "Spawn: done.".into(), rgba: 0x7FD97FFF },
                PanelNode::Row {
                    id: "actions".into(),
                    children: vec![button("run", "Travel", false), button("close", "Close", true)],
                },
            ],
        };

        for (output, vp, ref_sz) in [
            ([800., 600.], Rect::new(0., 0., 800., 600.), [800., 600.]),
            ([1066., 600.], Rect::new(0., 0., 1066., 600.), [1066., 600.]),
            ([1280., 720.], Rect::new(0., 0., 1280., 720.), [1066., 600.]),
            ([1600., 900.], Rect::new(200., 0., 1200., 900.), [800., 600.]),
            ([1920., 1080.], Rect::new(0., 0., 1920., 1080.), [1066., 600.]),
        ] {
            let mode = UiMode::classic(vp, ref_sz);
            let l = layout_tree_in_mode(&travel_tree, mode, output, PanelScale::Hd, M);
            let Placed::List { geom, .. } = l.item("travel").unwrap() else { unreachable!() };
            let status = rect_of(&l, "status");

            assert_eq!(geom.drawn_rows(), geom.page_rows(), "{output:?}: partial row drawn");
            assert_eq!(geom.view.h, geom.page_rows() as f32 * geom.row_h, "{output:?}: view height not exact whole rows");
            assert_eq!(geom.bar.h, geom.view.h, "{output:?}: scrollbar height matches view");
            assert_whole(geom.view, "classic travel list view");
            assert!(geom.view.bottom() <= geom.rect.bottom() + 0.01, "{output:?}: view overflows list rect");
            assert!(geom.view.bottom() < status.y, "{output:?}: list view {:?} must stay strictly above status {:?}", geom.view, status);

            let last_slot = geom.slot_rect(geom.drawn_rows() - 1);
            assert!(last_slot.bottom() <= geom.view.bottom() + 0.01, "{output:?}: last slot {last_slot:?} overflows view {:?}", geom.view);
            assert!(last_slot.bottom() < status.y, "{output:?}: last slot {last_slot:?} must clear status {status:?}");
        }

        let mut h = Harness::new();
        let mut p = ModPanelState::new("dev");
        p.set_tree(travel_tree);
        p.set_rows("travel", rows(0..40));
        p.open();
        let classic = UiMode::classic(Rect::new(0., 0., 800., 600.), [800., 600.]);
        let mut status_rect = None;
        let mut view_rect = None;
        let list = h.frame(&idle(), 800, 600, |ui| {
            ui.set_mode(classic);
            let k = classic_px_per_unit(ui.mode);
            let style = Style::new(Face::Formal, units::TEXT_PT * k / ui.scale, p.theme.text);
            let l = p.layout_in_mode(ui.mode, [ui.w, ui.h], &|s| ui.text_width(s, &style)).unwrap();
            let Placed::List { geom, .. } = l.item("travel").unwrap() else { unreachable!() };
            view_rect = Some(geom.view);
            status_rect = Some(rect_of(&l, "status"));
            p.draw(ui);
        });
        let (view, status) = (view_rect.unwrap(), status_rect.unwrap());
        let gap_top = view.bottom();
        let gap_bottom = status.y;
        assert!(gap_bottom > gap_top, "positive padding between list view and status");
        for q in &list.quads {
            if matches!(q.tex, crate::draw::Tex::Glyphs) {
                let (qy0, qy1) = (q.dst[1], q.dst[1] + q.dst[3]);
                let crosses_view_bottom = qy0 < gap_top && qy1 > gap_top + 0.01;
                assert!(!crosses_view_bottom, "glyph quad {:?} crosses list bottom {gap_top}", q.dst);
            }
        }
    }
}
