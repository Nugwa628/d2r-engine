//! Side-docked stat book panel (`sidepanelhd.json` in HD and `sidepanel.json` in Classic 2D).
use serde_json::Value;

use crate::draw::Rect;
use crate::inventory_layout::{GridImageLayout, PanelTransform};
use crate::jsonc::{self, LRect};
use crate::stat_book::{
    ALL_STATS_TAB_LABEL, BodySnapshot, StatBookLayout, StatBookSnapshot, StatBookState, StatProvider,
};
use crate::style::layout_text;
use crate::ui::{Ui, id};

use super::book::{self, BookSlots};
use super::{
    BookArt, CharacterPanel, CharacterPanelLayout, PAGE_BODY, PanelPointer, PanelWidget,
    draw_text, draw_text_classic, fit_literal, selected_tab_overlay,
};

const SIDE_BODY: &str = "SbSideBody";
const SIDE_STONE: &str = "SbSideStone";
const SIDE_TITLE: &str = "SbSideTitle";
const SIDE_HEADING: &str = "SbSideHeading";
const TABS_TOGGLE: &str = "SbTabsToggle";
const TABS_TOGGLE_TIP: &str = "Tabs: Top / Side";

fn tab_button_index(name: &str) -> Option<usize> {
    let rest = name.strip_prefix("SbTab")?;
    (!rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        .then(|| rest.parse().ok())
        .flatten()
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(x0, y0, a.right().max(b.right()) - x0, a.bottom().max(b.bottom()) - y0)
}

fn image_rect(ui: &Ui<'_>, transform: PanelTransform, w: &PanelWidget) -> Option<Rect> {
    let sheet = ui.sheet(w.str("filename")?)?;
    let frame = w.num("frame").unwrap_or(0.).max(0.) as u32;
    let (fw, fh) = sheet.frame_size(frame);
    let at = transform.point([w.rect.x, w.rect.y]);
    let s = transform.scale() * jsonc::rect_scale(w.fields.get("rect"));
    Some(Rect::new(at[0], at[1], fw as f32 * s, fh as f32 * s))
}

fn tab_widget_rect(
    ui: &Ui<'_>,
    layout: &CharacterPanelLayout,
    transform: PanelTransform,
    i: usize,
) -> Option<Rect> {
    let s = transform.scale();
    let label = layout.widget(&format!("StatBookTabs/SbTab{i}SelectedLabel"));
    let selected = layout.widget(&format!("StatBookTabs/SbTab{i}Selected"));
    let button = layout.widget(&format!("StatBookTabs/SbTab{i}"));
    if label.is_none() && selected.is_none() && button.is_none() {
        return None;
    }
    if let Some(l) = label.filter(|w| w.rect.w > 0. && w.rect.h > 0.) {
        return Some(transform.rect(l.rect));
    }
    if let Some(sel) = selected
        && let Some(sh) = sel.str("filename").and_then(|f| ui.sheet(f))
    {
        let frame = sel.num("frame").unwrap_or(0.).max(0.) as u32;
        let (fw, fh) = sh.frame_size(frame);
        let at = transform.point([sel.rect.x, sel.rect.y]);
        return Some(Rect::new(at[0], at[1], fw as f32 * s, fh as f32 * s));
    }
    if let Some(btn) = button
        && let Some(sh) = btn.str("filename").and_then(|f| ui.sheet(f))
    {
        let frames = btn.frames_for(sh.frames);
        let (fw, fh) = sh.frame_size(frames.normal);
        let at = transform.point([btn.rect.x, btn.rect.y]);
        return Some(Rect::new(at[0], at[1], fw as f32 * s, fh as f32 * s));
    }
    button.filter(|w| w.rect.w > 0. && w.rect.h > 0.).map(|b| transform.rect(b.rect))
}

fn side_body_rect(
    ui: &Ui<'_>,
    layout: &CharacterPanelLayout,
    transform: PanelTransform,
    slots: Option<&BookSlots>,
    bounds: Rect,
) -> Rect {
    if let Some(stone) = layout
        .widget(&format!("{SIDE_BODY}/{SIDE_STONE}"))
        .or_else(|| layout.widget(SIDE_STONE))
    {
        let prefix = format!("{}/", stone.path);
        if let Some(tiles) = layout
            .widgets
            .iter()
            .filter(|w| w.kind == "ImageWidget" && w.path.starts_with(&prefix))
            .filter_map(|tile| image_rect(ui, transform, tile))
            .reduce(union_rect)
        {
            return tiles;
        }
        if stone.rect.w > 0. && stone.rect.h > 0. {
            return transform.rect(stone.rect);
        }
        if layout.rect.w > stone.rect.x && layout.rect.h > stone.rect.y {
            return transform.rect(LRect {
                x: stone.rect.x,
                y: stone.rect.y,
                w: layout.rect.w - stone.rect.x,
                h: layout.rect.h - stone.rect.y,
            });
        }
    }
    if let Some(body) = layout.widget(SIDE_BODY) {
        if let Some(r) = image_rect(ui, transform, body) {
            return r;
        }
        if body.rect.w > 0. && body.rect.h > 0. {
            return transform.rect(body.rect);
        }
        if bounds.w > 0. && bounds.h > 0. {
            return bounds;
        }
    }
    if let Some(slots) = slots
        && let Some(r) = slots.lines.iter().map(|l| l.rect).reduce(union_rect)
    {
        return r;
    }
    bounds
}

fn side_heading_text(state: &StatBookState, snapshot: &StatBookSnapshot) -> String {
    match &snapshot.body {
        BodySnapshot::Page(page) => page.title.clone(),
        BodySnapshot::AllStats(_) => state
            .tab_labels()
            .last()
            .cloned()
            .unwrap_or_else(|| ALL_STATS_TAB_LABEL.to_string()),
        BodySnapshot::Sheet => String::new(),
    }
}

const CLASSIC_HEADING_HEADER_H: f32 = 69.0;
const CLASSIC_HEADING_LEFT_DIVIDER: (f32, f32) = (54.0, 66.0);
const CLASSIC_HEADING_RIGHT_DIVIDER: (f32, f32) = (182.0, 194.0);
const CLASSIC_HEADING_BOX_PAD: f32 = 2.0;

fn classic_side_title_rect(rect: LRect) -> LRect {
    if rect.y < 19.0 {
        LRect { y: 19.0, ..rect }
    } else {
        rect
    }
}

// Classic side header band splits y=33..65 into three boxes; clamp divider-straddling headings into the middle box.
fn classic_side_heading_rect(rect: LRect) -> LRect {
    let right = rect.x + rect.w;
    let hits_left = rect.x < CLASSIC_HEADING_LEFT_DIVIDER.1 && right > CLASSIC_HEADING_LEFT_DIVIDER.0;
    let hits_right = rect.x < CLASSIC_HEADING_RIGHT_DIVIDER.1 && right > CLASSIC_HEADING_RIGHT_DIVIDER.0;
    if rect.y < CLASSIC_HEADING_HEADER_H && (hits_left || hits_right) {
        let x = CLASSIC_HEADING_LEFT_DIVIDER.1 + CLASSIC_HEADING_BOX_PAD;
        let w = (CLASSIC_HEADING_RIGHT_DIVIDER.0 - CLASSIC_HEADING_LEFT_DIVIDER.1) - 2.0 * CLASSIC_HEADING_BOX_PAD;
        LRect { x, w, ..rect }
    } else {
        rect
    }
}

/// Crisp vector fallback for `SbTabsToggle` when its sprite is absent (`to_side`: sheet -> side glyph, else side -> top glyph).
pub(crate) fn draw_tabs_toggle_fallback(ui: &mut Ui<'_>, r: Rect, hovered: bool, held: bool, to_side: bool) {
    if r.w <= 0. || r.h <= 0. {
        return;
    }
    let border = if held {
        [0.65, 0.55, 0.30, 1.]
    } else if hovered {
        [0.95, 0.84, 0.50, 1.]
    } else {
        [0.78, 0.67, 0.40, 1.]
    };
    let fill = if held {
        [0.08, 0.07, 0.06, 1.]
    } else if hovered {
        [0.18, 0.16, 0.14, 1.]
    } else {
        [0.12, 0.11, 0.10, 1.]
    };
    ui.fill(r, border);
    let b = (r.w.min(r.h) * 0.10).max(1.).round();
    let inner = Rect::new(r.x + b, r.y + b, (r.w - 2. * b).max(1.), (r.h - 2. * b).max(1.));
    ui.fill(inner, fill);

    let pad = (r.w.min(r.h) * 0.22).max(2.);
    let shift = if held { 1. } else { 0. };
    let g = Rect::new(r.x + pad + shift, r.y + pad + shift, (r.w - 2. * pad).max(2.), (r.h - 2. * pad).max(2.));
    let gap = (g.w.min(g.h) * 0.10).max(1.);
    if to_side {
        let strip_w = (g.w * 0.26).max(1.5);
        let tab_h = ((g.h - 2. * gap) / 3.).max(1.);
        for k in 0..3 {
            ui.fill(Rect::new(g.x, g.y + (tab_h + gap) * k as f32, strip_w, tab_h), border);
        }
        let body_x = g.x + strip_w + gap;
        ui.fill(Rect::new(body_x, g.y, (g.right() - body_x).max(1.), g.h), border);
    } else {
        let strip_h = (g.h * 0.26).max(1.5);
        let tab_w = ((g.w - 2. * gap) / 3.).max(1.);
        for k in 0..3 {
            ui.fill(Rect::new(g.x + (tab_w + gap) * k as f32, g.y, tab_w, strip_h), border);
        }
        let body_y = g.y + strip_h + gap;
        ui.fill(Rect::new(g.x, body_y, g.w, (g.bottom() - body_y).max(1.)), border);
    }
}

/// The side-docked stat book panel (`statbook/SbSidePanel`), supporting both HD and Classic 2D layouts.
#[derive(Default)]
pub struct StatBookSidePanel {
    pointer: PanelPointer,
}

impl StatBookSidePanel {
    pub fn cancel_pointer(&mut self) {
        self.pointer.invalidate();
    }

    pub fn transform(ui: &Ui<'_>, layout: &CharacterPanelLayout) -> PanelTransform {
        CharacterPanel::transform(ui, layout)
    }

    /// Output-pixel bounds of the side panel: uses `ClickCatcherWidget` (Classic `SbCatch`) when present, else root `layout.rect` (HD `1342x1507`).
    pub fn bounds(ui: &Ui<'_>, layout: &CharacterPanelLayout) -> Rect {
        let transform = Self::transform(ui, layout);
        if let Some(c) = layout
            .widgets
            .iter()
            .find(|w| w.kind == "ClickCatcherWidget" && w.rect.w > 0. && w.rect.h > 0.)
        {
            return transform.rect(c.rect);
        }
        if layout.rect.w > 0. && layout.rect.h > 0. {
            return transform.rect(LRect { x: 0., y: 0., w: layout.rect.w, h: layout.rect.h });
        }
        layout
            .widget(SIDE_BODY)
            .and_then(|w| image_rect(ui, transform, w))
            .unwrap_or_else(|| transform.rect(LRect { x: 0., y: 0., w: layout.rect.w, h: layout.rect.h }))
    }

    pub fn tabs_toggle_rect(ui: &Ui<'_>, layout: &CharacterPanelLayout) -> Option<Rect> {
        CharacterPanel::widget_button_rect(ui, layout, TABS_TOGGLE)
    }

    /// Side-panel tab rects (index `0` is zero; `1..=N` from `SbTab1..N`), body rect, and authored page/All Stats slots.
    pub fn book_art(ui: &Ui<'_>, layout: &CharacterPanelLayout) -> Option<BookArt> {
        let transform = Self::transform(ui, layout);
        let mut tabs = vec![Rect::new(0., 0., 0., 0.)];
        let mut i = 1usize;
        while let Some(rect) = tab_widget_rect(ui, layout, transform, i) {
            tabs.push(rect);
            i += 1;
        }
        let slots = BookSlots::read(ui, layout, transform.origin, transform.scale());
        let bounds = Self::bounds(ui, layout);
        let body = side_body_rect(ui, layout, transform, slots.as_ref(), bounds);
        (tabs.len() > 1).then(|| BookArt { tabs, body, slots })
    }

    /// Builds a `StatBookLayout` for the side panel with `tabs[0] = zero`, `tabs[1..]` from `SbTab1..`, body, slots, and active `tabs_toggle`.
    pub fn stat_book_layout(
        ui: &Ui<'_>,
        layout: &CharacterPanelLayout,
        book: &StatBookState,
    ) -> StatBookLayout {
        let transform = Self::transform(ui, layout);
        let s = transform.scale();
        let panel = Self::bounds(ui, layout);
        let toggle = Self::tabs_toggle_rect(ui, layout);
        if let Some(BookArt { tabs, body, slots }) = Self::book_art(ui, layout) {
            let line_h = slots
                .as_ref()
                .and_then(|sl| {
                    sl.lines
                        .get(1)
                        .map(|next| (next.rect.y - sl.lines[0].rect.y).max(1.))
                        .or_else(|| sl.lines.first().map(|first| first.rect.h.max(1.)))
                })
                .unwrap_or_else(|| (if layout.classic { 14. } else { 47. }) * s);
            let built = match slots {
                Some(slots) => StatBookLayout::authored(panel, tabs, body, line_h, slots),
                None => StatBookLayout::themed(panel, tabs, body, line_h),
            };
            return built.with_controls(None, toggle);
        }
        let line_h = (if layout.classic { 14. } else { 47. }) * s;
        let mut fallback = book.layout(panel, 0., line_h);
        if let Some(first) = fallback.tabs.first_mut() {
            *first = Rect::new(0., 0., 0., 0.);
        }
        fallback.with_controls(None, toggle)
    }

    /// Draws the side panel frame, title, dynamic heading, tabs, toggle button, and active page / All Stats body.
    pub fn draw<P: StatProvider + ?Sized>(
        &mut self,
        ui: &mut Ui<'_>,
        layout: &CharacterPanelLayout,
        state: &mut StatBookState,
        book: &StatBookLayout,
        stats: &P,
    ) {
        let snapshot = state.snapshot(book, stats);
        self.draw_snapshot(ui, layout, state, book, &snapshot);
    }

    /// Draws the side panel using a precomputed `StatBookSnapshot`.
    pub fn draw_snapshot(
        &mut self,
        ui: &mut Ui<'_>,
        layout: &CharacterPanelLayout,
        state: &StatBookState,
        book: &StatBookLayout,
        snapshot: &StatBookSnapshot,
    ) {
        let bounds = Self::bounds(ui, layout);
        let pointer_before = self.pointer.begin(ui, Some(bounds));
        let transform = Self::transform(ui, layout);
        let output_scale = ui.scale;
        ui.scale = transform.scale();
        let px = |r: LRect| transform.rect(r);
        let assets = ui.assets;
        let selected_tab = state.tabs().current.max(1) as usize;
        let heading = side_heading_text(state, snapshot);
        let mut tips: Vec<(String, Rect, String, Value)> = Vec::new();
        let mut toggle_widget: Option<&PanelWidget> = None;

        ui.interact(id(&["stat_book_side", "catcher"]), bounds, true);

        for w in &layout.widgets {
            let base = w.base_path();
            let top = base.split('/').next().unwrap_or_default();
            if matches!(top, PAGE_BODY | "StatBookPage" | "StatBookAll") {
                continue;
            }
            if base == TABS_TOGGLE {
                toggle_widget = Some(w);
                continue;
            }
            let r = px(w.rect);
            let name = base.rsplit('/').next().unwrap_or_default();
            let wid = id(&["stat_book_side", &w.path]);
            match w.kind.as_str() {
                "ClickCatcherWidget" => {
                    ui.interact(wid, r, true);
                }
                "GridImageWidget" if w.visible => {
                    if let Some(mut grid) = GridImageLayout::from_fields(&w.fields) {
                        grid.at = [w.rect.x, w.rect.y];
                        ui.grid_image(&grid, transform, [1.; 4]);
                    }
                }
                "ImageWidget" => {
                    let show = selected_tab_overlay(name).map_or(w.visible, |tab| tab == selected_tab);
                    if show && let Some(sheet_name) = w.str("filename") {
                        ui.image(sheet_name, w.num("frame").unwrap_or(0.) as u32, [r.x, r.y], [1.; 4]);
                    }
                }
                "TextBoxWidget" => {
                    let show = selected_tab_overlay(name).map_or(w.visible, |tab| tab == selected_tab);
                    if !show {
                        continue;
                    }
                    let Some(mut style) = w.style else { continue };
                    let shown = if base == SIDE_HEADING {
                        heading.clone()
                    } else if base == SIDE_TITLE {
                        let raw = w.str("text").filter(|t| !t.is_empty()).unwrap_or("Stat Book");
                        layout_text(ui, raw, &w.fields, &style, r.w)
                    } else {
                        let source = w.str("text");
                        let text = source.map(|s| layout_text(ui, s, &w.fields, &style, r.w));
                        let literal = source.is_some_and(|s| !s.trim_start().starts_with('@'));
                        let (text, fitted) = match text {
                            Some(t) if literal && t.contains('\n') && !layout.classic => {
                                fit_literal(ui, &t, style, w.leading[0], r)
                            }
                            other => (other.unwrap_or_default(), style),
                        };
                        style = fitted;
                        text
                    };
                    if layout.classic {
                        let rect = match base {
                            SIDE_TITLE => classic_side_title_rect(w.rect),
                            SIDE_HEADING => classic_side_heading_rect(w.rect),
                            _ => w.rect,
                        };
                        draw_text_classic(ui, &shown, style, w.leading[0], px(rect));
                    } else {
                        let alt = w.alt_style.map(|a| (a, w.leading[1]));
                        draw_text(ui, &shown, style, w.leading[0], alt, r);
                    }
                }
                "ButtonWidget" if w.visible => {
                    let tab_idx = tab_button_index(name);
                    let btn_rect = if let Some(sh) = w.str("filename").and_then(|f| ui.sheet(f)) {
                        let frames = w.frames_for(sh.frames);
                        let (fw, fh) = sh.frame_size(frames.normal);
                        let rect = Rect::new(r.x, r.y, ui.px(fw as f32), ui.px(fh as f32));
                        let resp = ui.interact(wid, rect, true);
                        let frame = if resp.held {
                            frames.pressed
                        } else if resp.hovered {
                            frames.hovered
                        } else {
                            frames.normal
                        };
                        ui.image_in(&sh, frame, rect, [1.; 4]);
                        Some(rect)
                    } else if let Some(idx) = tab_idx
                        && let Some(rect) = tab_widget_rect(ui, layout, transform, idx)
                    {
                        let resp = ui.interact(wid, rect, true);
                        let bg = if resp.held {
                            [0.10, 0.09, 0.08, 0.90]
                        } else if resp.hovered {
                            [0.20, 0.18, 0.15, 0.90]
                        } else {
                            [0.14, 0.13, 0.11, 0.90]
                        };
                        ui.fill(rect, bg);
                        Some(rect)
                    } else {
                        None
                    };
                    let Some(btn_rect) = btn_rect else { continue };
                    if let Some(label) = w.str("textString").filter(|t| !t.is_empty())
                        && tab_idx != Some(selected_tab)
                        && let Some(slot) = layout.widget(&format!("{}SelectedLabel", w.path))
                        && let Some(style) = slot.style
                    {
                        let style = jsonc::color_of(w.fields.get("textColor")).map_or(style, |c| style.color(c));
                        ui.text(&assets.text(label), &style, px(slot.rect));
                    }
                    if let Some(t) = w.str("tooltipString") {
                        tips.push((w.path.clone(), btn_rect, assets.text(t), w.fields.clone()));
                    }
                }
                _ => {}
            }
        }

        ui.scale = output_scale;
        book::paint(ui, layout, book, snapshot);

        if let Some(w) = toggle_widget {
            ui.scale = transform.scale();
            let r = px(w.rect);
            let wid = id(&["stat_book_side", &w.path]);
            let btn_rect = if let Some(sh) = w.str("filename").and_then(|f| ui.sheet(f)) {
                let frames = w.frames_for(sh.frames);
                let (fw, fh) = sh.frame_size(frames.normal);
                let rect = Rect::new(r.x, r.y, ui.px(fw as f32), ui.px(fh as f32));
                let resp = ui.interact(wid, rect, true);
                let frame = if resp.held {
                    frames.pressed
                } else if resp.hovered {
                    frames.hovered
                } else {
                    frames.normal
                };
                ui.image_in(&sh, frame, rect, [1.; 4]);
                rect
            } else {
                let [fw, fh] = if w.rect.w > 0. && w.rect.h > 0. {
                    [w.rect.w, w.rect.h]
                } else if layout.classic {
                    [14., 14.]
                } else {
                    [69., 69.]
                };
                let rect = Rect::new(r.x, r.y, ui.px(fw), ui.px(fh));
                let resp = ui.interact(wid, rect, true);
                draw_tabs_toggle_fallback(ui, rect, resp.hovered, resp.held, false);
                rect
            };
            let tip = w.str("tooltipString").unwrap_or(TABS_TOGGLE_TIP);
            tips.push((w.path.clone(), btn_rect, assets.text(tip), w.fields.clone()));
            ui.scale = output_scale;
        }

        for (path, r, t, fields) in tips {
            let style = crate::options::tip_style(ui, &fields);
            ui.tooltip(id(&["stat_book_side", &path, "tip"]), r, &t, &style);
        }
        self.pointer.finish(ui, pointer_before);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::{Assets, GameReader, Sheet, UiMode};
    use crate::dc6_sheet::{BgrPalette, decode_dc6_sheet, encode_dc6_for_test};
    use crate::draw::Tex;
    use crate::stat_book::{Book, StatMap, TabsPlacement};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};
    use serde_json::json;

    fn six_page_book() -> Book {
        Book::parse(
            "statbook\t1\n\
             page\toffense\tOffense\nsection\tDamage\nrow\tEnhanced Damage\t17\t%+d%%\tw\t-\t-\th\nrow\tIncreased Attack Speed\t93\t%d%%\tw\t-\t-\th\n\
             page\tspells\tSpells\nsection\tCasting\nrow\tFaster Cast Rate\t105\t%d%%\tw\t-\t-\th\n\
             page\tdefense\tDefense\nsection\tArmor\nrow\tFaster Hit Recovery\t99\t%d%%\tw\t-\t-\th\n\
             page\tresist\tResistances\nsection\tResists\nrow\tFire Resistance\t39\t%d%%\tr\t-\t-\tf\n\
             page\tskills\tSkills & Procs\nsection\tSkills\nrow\tAll Skills\t127\t%+d\tblue\t-\t-\th\n\
             page\tutility\tUtility\nsection\tFind\nrow\tMagic Find\t80\t%d%%\tw\t-\t-\th\n\
             group\tAdvOff\tOffense\nall\tstat\t17\t-\t-\n",
        )
    }

    fn hd_side_tree() -> Value {
        let labels = ["Offense", "Spells", "Defense", "Resist", "Skills", "Utility", "All Stats"];
        let tips = ["Offense", "Spells", "Defense", "Resistances", "Skills & Procs", "Utility", "All Stats"];
        let mut tab_children = Vec::new();
        for i in 1..=7 {
            let y = 230 + 126 * (i as i32 - 1);
            tab_children.push(json!({
                "type": "ButtonWidget",
                "name": format!("SbTab{i}"),
                "fields": {
                    "rect": {"x": 100, "y": y},
                    "filename": "PANEL\\StatBook\\SideTab",
                    "normalFrame": 0, "hoveredFrame": 1, "pressedFrame": 2, "disabledFrame": 3,
                    "textString": labels[i - 1],
                    "textColor": "$FontColorDarkGrayGold",
                    "pointSize": 18,
                    "tooltipString": tips[i - 1],
                    "visible": true
                }
            }));
            tab_children.push(json!({
                "type": "ImageWidget",
                "name": format!("SbTab{i}Selected"),
                "fields": {"rect": {"x": 100, "y": y}, "filename": "PANEL\\StatBook\\SideTabSelected", "frame": 0, "visible": false}
            }));
            tab_children.push(json!({
                "type": "TextBoxWidget",
                "name": format!("SbTab{i}SelectedLabel"),
                "fields": {
                    "rect": {"x": 100, "y": y, "width": 136, "height": 118},
                    "text": labels[i - 1],
                    "style": {"fontColor": "$TabsActiveTextColor", "pointSize": 18, "alignment": {"h": "center", "v": "center"}},
                    "visible": false
                }
            }));
        }
        let make_text = |name: &str, x: i32, y: i32, w: i32, h: i32, pt: i32, color: &str| {
            json!({
                "type": "TextBoxWidget", "name": name,
                "fields": {"rect": {"x": x, "y": y, "width": w, "height": h}, "text": "", "style": {"fontColor": color, "pointSize": pt, "alignment": {"h": "center", "v": "center"}}, "visible": false}
            })
        };
        let mut page_children = Vec::new();
        for n in 0..2 {
            let y = 230 + 47 * n;
            let nm = |g: &str, p: &str| format!("SbLine{n:02}{g}{p}");
            page_children.push(json!({
                "type": "Widget", "name": nm("Heading", ""), "fields": {"rect": {"x": 262, "y": y}, "visible": false},
                "children": [make_text(&nm("Heading", "Text"), 0, 0, 930, 43, 18, "$FontColorGoldYellow")]
            }));
            let tones = ["White", "Grey", "Red", "Blue", "Yellow", "Purple", "Magic", "Gold", "ItemBlue", "Green"];
            let mut full = vec![make_text(&nm("Full", "Label"), 8, -2, 546, 43, 18, "$FontColorWhite")];
            for t in tones {
                full.push(make_text(&nm("Full", &format!("Value{t}")), 566, 0, 358, 43, 19, "$FontColorWhite"));
            }
            page_children.push(json!({"type": "Widget", "name": nm("Full", ""), "fields": {"rect": {"x": 262, "y": y}, "visible": false}, "children": full}));
            for (g, gx) in [("Left", 262), ("Right", 734)] {
                let mut half = vec![make_text(&nm(g, "Label"), 8, -2, 300, 43, 18, "$FontColorWhite")];
                for t in tones {
                    half.push(make_text(&nm(g, &format!("Value{t}")), 320, 0, 130, 43, 19, "$FontColorWhite"));
                }
                page_children.push(json!({"type": "Widget", "name": nm(g, ""), "fields": {"rect": {"x": gx, "y": y}, "visible": false}, "children": half}));
            }
        }
        let all_children = vec![
            json!({"type": "TextBoxWidget", "name": "SbSearchLabel", "fields": {"rect": {"x": 262, "y": 228, "width": 150, "height": 70}, "text": "Search", "style": {"fontColor": "$FontColorGoldYellow", "pointSize": 18}, "visible": false}}),
            json!({"type": "InputTextBoxWidget", "name": "SbSearchInput", "fields": {"rect": {"x": 430, "y": 238, "width": 400, "height": 44}, "style": {"fontColor": "$FontColorWhite", "pointSize": 18}, "visible": false}}),
            json!({"type": "TextBoxWidget", "name": "SbSearchCount", "fields": {"rect": {"x": 850, "y": 228, "width": 200, "height": 70}, "text": "", "style": {"fontColor": "$FontColorWhite", "pointSize": 18}, "visible": false}}),
            json!({"type": "Widget", "name": "SbAll00Heading", "fields": {"rect": {"x": 262, "y": 306}, "visible": false}, "children": [make_text("SbAll00HeadingText", 0, 0, 880, 40, 18, "$FontColorGoldYellow")]}),
            json!({"type": "Widget", "name": "SbAll00Row", "fields": {"rect": {"x": 262, "y": 306}, "visible": false}, "children": [
                make_text("SbAll00Text", 12, 0, 824, 40, 18, "$FontColorWhite"),
                make_text("SbAll00Hit", 12, 0, 824, 40, 18, "$FontColorOrange"),
                make_text("SbAll00Pre", 12, 0, 824, 40, 18, "$FontColorWhite"),
            ]}),
            json!({"type": "Widget", "name": "SbAll01Heading", "fields": {"rect": {"x": 262, "y": 349}, "visible": false}, "children": [make_text("SbAll01HeadingText", 0, 0, 880, 40, 18, "$FontColorGoldYellow")]}),
            json!({"type": "Widget", "name": "SbAll01Row", "fields": {"rect": {"x": 262, "y": 349}, "visible": false}, "children": [
                make_text("SbAll01Text", 12, 0, 824, 40, 18, "$FontColorWhite"),
                make_text("SbAll01Hit", 12, 0, 824, 40, 18, "$FontColorOrange"),
                make_text("SbAll01Pre", 12, 0, 824, 40, 18, "$FontColorWhite"),
            ]}),
        ];
        json!({
            "type": "Panel",
            "name": "statbook/SbSidePanel",
            "fields": {"rect": {"x": 1398, "y": -651, "width": 1342, "height": 1507}, "anchor": {"x": 0.0, "y": 0.397}, "priority": 5},
            "children": [
                {"type": "ImageWidget", "name": "SbSideBody", "fields": {"rect": {"x": 0, "y": 0}, "filename": "PANEL\\StatBook\\SideBody", "frame": 0, "visible": true}},
                {"type": "TextBoxWidget", "name": "SbSideTitle", "fields": {"rect": {"x": 0, "y": 52, "width": 1342, "height": 81}, "text": "Stat Book", "style": {"fontColor": "$FontColorWhite", "pointSize": 24, "alignment": {"h": "center", "v": "center"}, "fontFace": "Formal"}, "visible": true}},
                {"type": "TextBoxWidget", "name": "SbSideHeading", "fields": {"rect": {"x": 262, "y": 158, "width": 849, "height": 69}, "text": "", "style": {"fontColor": "$FontColorGoldYellow", "pointSize": 20, "alignment": {"h": "left", "v": "center"}}, "visible": true}},
                {"type": "Widget", "name": "StatBookMarker", "fields": {"rect": {"x": 0, "y": 0}, "visible": true}},
                {"type": "Widget", "name": "StatBookTabs", "fields": {"rect": {"x": 0, "y": 0}}, "children": tab_children},
                {"type": "ImageWidget", "name": "SbPageBody", "fields": {"rect": {"x": 0, "y": 0}, "filename": "PANEL\\StatBook\\Empty", "frame": 0, "visible": false}},
                {"type": "Widget", "name": "StatBookPage", "fields": {"rect": {"x": 0, "y": 0}, "visible": false}, "children": page_children},
                {"type": "Widget", "name": "StatBookAll", "fields": {"rect": {"x": 0, "y": 0}, "visible": false}, "children": all_children},
                {"type": "ButtonWidget", "name": "SbTabsToggle", "fields": {"rect": {"x": 1123, "y": 158}, "filename": "PANEL\\StatBook\\TabsToggleTop", "normalFrame": 0, "hoveredFrame": 1, "pressedFrame": 2, "disabledFrame": 3, "tooltipString": "Tabs: Top / Side", "visible": true}}
            ]
        })
    }

    #[test]
    fn hd_side_panel_layout_geometry_tabs_toggle_and_bounds_for_16x9_and_4x3() {
        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let layout = CharacterPanelLayout::from_side_panel_tree_for(&hd_side_tree(), assets.profile_for(UiMode::Hd), UiMode::Hd).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = StatBookState::new(six_page_book());
        state.set_tabs_placement(TabsPlacement::Side);
        let near = |a: f32, b: f32| assert!((a - b).abs() < 0.05, "{a} vs {b}");

        for (w, h) in [(1920u32, 1080u32), (1200u32, 900u32)] {
            let (mut ui_state, input) = (UiState::default(), Input::default());
            let ui = Ui::new(&assets, &mut fonts, &input, &mut ui_state, w, h);
            let s = h as f32 / crate::ui::LAYOUT_HEIGHT;
            let bounds = StatBookSidePanel::bounds(&ui, &layout);
            near(bounds.x, 1398. * s);
            near(bounds.y, 0.397 * h as f32 - 651. * s);
            near(bounds.w, 1342. * s);
            near(bounds.h, 1507. * s);

            let sb = StatBookSidePanel::stat_book_layout(&ui, &layout, &state);
            assert_eq!(sb.tabs.len(), 8);
            assert_eq!(sb.tabs[0], Rect::new(0., 0., 0., 0.), "no SbTab0 on side panel");
            for i in 1..=7 {
                let y = 230. + 126. * (i as f32 - 1.);
                near(sb.tabs[i].x, bounds.x + 100. * s);
                near(sb.tabs[i].y, bounds.y + y * s);
                near(sb.tabs[i].w, 136. * s);
                near(sb.tabs[i].h, 118. * s);
            }
            let toggle = sb.tabs_toggle.expect("SbTabsToggle rect");
            near(toggle.x, bounds.x + 1123. * s);
            near(toggle.y, bounds.y + 158. * s);
            near(toggle.w, 69. * s);
            near(toggle.h, 69. * s);
        }

        // Draw on a themed page and on All Stats: fallback toggle icon + tooltip + dynamic SbSideHeading.
        let mut side = StatBookSidePanel::default();
        let stats = StatMap::new();
        let (mut ui_state, mut toggle_hover) = (UiState::default(), Input::default());
        let sb_layout = {
            let ui = Ui::new(&assets, &mut fonts, &toggle_hover, &mut ui_state, 1920, 1080);
            StatBookSidePanel::stat_book_layout(&ui, &layout, &state)
        };
        let toggle = sb_layout.tabs_toggle.unwrap();
        toggle_hover.cursor = toggle.center();
        let heading_rect = StatBookSidePanel::transform(&Ui::new(&assets, &mut fonts, &toggle_hover, &mut ui_state, 1920, 1080), &layout)
            .rect(layout.widget("SbSideHeading").unwrap().rect);

        let mut ui = Ui::new(&assets, &mut fonts, &toggle_hover, &mut ui_state, 1920, 1080);
        side.draw(&mut ui, &layout, &mut state, &sb_layout, &stats);
        let heading_glyphs = ui
            .list
            .quads
            .iter()
            .filter(|q| matches!(q.tex, Tex::Glyphs) && q.dst[0] >= heading_rect.x - 1. && q.dst[1] >= heading_rect.y - 1. && q.dst[1] <= heading_rect.bottom() + 1.)
            .count();
        assert!(heading_glyphs > 0, "dynamic SbSideHeading renders active page title");
        let fallback_quads = ui
            .list
            .quads
            .iter()
            .filter(|q| matches!(q.tex, Tex::White) && q.dst[0] >= toggle.x - 1. && q.dst[0] <= toggle.right() + 1. && q.dst[1] >= toggle.y - 1. && q.dst[1] <= toggle.bottom() + 1.)
            .count();
        assert!(fallback_quads >= 5, "crisp fallback toggle icon draws frame + glyph quads");
        assert!(ui.top.quads.iter().any(|q| matches!(q.tex, Tex::White)), "hovering SbTabsToggle draws its tooltip");

        state.select_tab(state.tabs().all_stats());
        let idle = Input::default();
        let mut all_ui = Ui::new(&assets, &mut fonts, &idle, &mut ui_state, 1920, 1080);
        side.draw(&mut all_ui, &layout, &mut state, &sb_layout, &stats);
        let all_heading_glyphs = all_ui
            .list
            .quads
            .iter()
            .filter(|q| matches!(q.tex, Tex::Glyphs) && q.dst[0] >= heading_rect.x - 1. && q.dst[1] >= heading_rect.y - 1. && q.dst[1] <= heading_rect.bottom() + 1.)
            .count();
        assert!(all_heading_glyphs > 0, "dynamic SbSideHeading renders All Stats title");
    }

    fn classic_side_tree(tab_widths: &[u32; 7]) -> Value {
        let mut tab_children = Vec::new();
        let mut x = 0i32;
        for (i, &w) in tab_widths.iter().enumerate() {
            let tab = i + 1;
            tab_children.push(json!({
                "type": "ButtonWidget",
                "name": format!("SbTab{tab}"),
                "fields": {"rect": {"x": x, "y": 0}, "filename": "PANEL\\StatBook\\SideTabs", "normalFrame": 2 * i, "hoveredFrame": 2 * i, "pressedFrame": 2 * i + 1, "disabledFrame": 2 * i, "tooltipString": format!("Tab {tab}"), "visible": true}
            }));
            tab_children.push(json!({
                "type": "ImageWidget",
                "name": format!("SbTab{tab}Selected"),
                "fields": {"rect": {"x": x, "y": 0}, "filename": "PANEL\\StatBook\\SideTabsSelected", "frame": i, "visible": false}
            }));
            tab_children.push(json!({
                "type": "Widget",
                "name": format!("SbTab{tab}SelectedLabel"),
                "fields": {"rect": {"x": x, "y": 0}, "visible": false}
            }));
            x += w as i32;
        }
        let rgb = |r: u8, g: u8, b: u8| json!({"r": r, "g": g, "b": b, "a": 255});
        let ctext = |name: &str, x: i32, y: i32, w: i32, h: i32, ft: &str| {
            json!({"type": "TextBoxWidget", "name": name, "fields": {"rect": {"x": x, "y": y, "width": w, "height": h}, "text": "", "fontType": ft, "style": {"fontColor": rgb(255, 255, 255), "alignment": {"h": "left", "v": "center"}}, "visible": false}})
        };
        let tones = ["White", "Grey", "Red", "Blue", "Yellow", "Purple", "Magic", "Gold", "ItemBlue", "Green"];
        let mut full = vec![ctext("SbLine00FullLabel", 3, 0, 186, 13, "6pt")];
        let mut left = vec![ctext("SbLine00LeftLabel", 3, 0, 100, 13, "6pt")];
        let mut right = vec![ctext("SbLine00RightLabel", 3, 0, 100, 13, "6pt")];
        for t in tones {
            full.push(ctext(&format!("SbLine00FullValue{t}"), 194, 0, 110, 13, "6pt"));
            left.push(ctext(&format!("SbLine00LeftValue{t}"), 108, 0, 42, 13, "6pt"));
            right.push(ctext(&format!("SbLine00RightValue{t}"), 108, 0, 42, 13, "6pt"));
        }
        json!({
            "type": "Panel",
            "name": "statbook/SbSidePanel",
            "fields": {"rect": {"x": 0, "y": -240, "width": 320, "height": 432}, "anchor": "$RightPanelAnchor", "priority": 5},
            "children": [
                {"type": "Widget", "name": "StatBookMarker", "fields": {"rect": {"x": 0, "y": 0}, "visible": true}},
                {"type": "Widget", "name": "SbLegacyMarker", "fields": {"rect": {"x": 0, "y": 0}, "visible": true}},
                {"type": "Widget", "name": "SbSideBody", "fields": {"rect": {"x": 0, "y": 0}}, "children": [
                    {"type": "ClickCatcherWidget", "name": "SbCatch", "fields": {"rect": {"x": 0, "y": 0, "width": 320, "height": 432}, "visible": true}},
                    {"type": "ImageWidget", "name": "SbSideBand0", "fields": {"rect": {"x": 0, "y": 0}, "filename": "PANEL\\StatBook\\Band", "frame": 0, "visible": true}},
                    {"type": "ImageWidget", "name": "SbSideBand1", "fields": {"rect": {"x": 256, "y": 0}, "filename": "PANEL\\StatBook\\Band", "frame": 1, "visible": true}},
                    {"type": "Widget", "name": "SbSideStone", "fields": {"rect": {"x": 0, "y": 69}}, "children": [
                        {"type": "ImageWidget", "name": "SbPageBody0", "fields": {"rect": {"x": 0, "y": 0}, "filename": "PANEL\\StatBook\\Body", "frame": 0, "visible": true}},
                        {"type": "ImageWidget", "name": "SbPageBody1", "fields": {"rect": {"x": 256, "y": 0}, "filename": "PANEL\\StatBook\\Body", "frame": 1, "visible": true}},
                        {"type": "ImageWidget", "name": "SbPageBody2", "fields": {"rect": {"x": 0, "y": 256}, "filename": "PANEL\\StatBook\\BodyLow", "frame": 0, "visible": true}},
                        {"type": "ImageWidget", "name": "SbPageBody3", "fields": {"rect": {"x": 256, "y": 256}, "filename": "PANEL\\StatBook\\BodyLow", "frame": 1, "visible": true}}
                    ]}
                ]},
                {"type": "TextBoxWidget", "name": "SbSideTitle", "fields": {"rect": {"x": 10, "y": 16, "width": 171, "height": 14}, "text": "Stat Book", "fontType": "8pt", "style": {"fontColor": rgb(255, 255, 255), "alignment": {"h": "center", "v": "center"}}, "visible": true}},
                {"type": "TextBoxWidget", "name": "SbSideHeading", "fields": {"rect": {"x": 10, "y": 36, "width": 300, "height": 30}, "text": "", "fontType": "8pt", "style": {"fontColor": rgb(199, 179, 119), "alignment": {"h": "center", "v": "center"}}, "visible": true}},
                {"type": "Widget", "name": "StatBookTabs", "fields": {"rect": {"x": 0, "y": 0}}, "children": tab_children},
                {"type": "Widget", "name": "SbPageBody", "fields": {"rect": {"x": 0, "y": 0}, "visible": false}},
                {"type": "Widget", "name": "StatBookPage", "fields": {"rect": {"x": 0, "y": 0}, "visible": false}, "children": [
                    {"type": "Widget", "name": "SbLine00Heading", "fields": {"rect": {"x": 6, "y": 77}, "visible": false}, "children": [ctext("SbLine00HeadingText", 0, -1, 308, 13, "8pt")]},
                    {"type": "Widget", "name": "SbLine00Full", "fields": {"rect": {"x": 6, "y": 77}, "visible": false}, "children": full},
                    {"type": "Widget", "name": "SbLine00Left", "fields": {"rect": {"x": 6, "y": 77}, "visible": false}, "children": left},
                    {"type": "Widget", "name": "SbLine00Right", "fields": {"rect": {"x": 160, "y": 77}, "visible": false}, "children": right}
                ]},
                {"type": "ButtonWidget", "name": "SbTabsToggle", "fields": {"rect": {"x": 296, "y": 19}, "filename": "PANEL\\StatBook\\TabsToggle", "normalFrame": 2, "hoveredFrame": 2, "pressedFrame": 3, "disabledFrame": 2, "tooltipString": "Tabs: Top / Side", "visible": true}}
            ]
        })
    }

    fn install_classic_side_sheets(assets: &Assets, modes: &[UiMode], tab_widths: &[u32; 7]) {
        let mut pal_bytes = vec![0u8; 768];
        pal_bytes[3..6].copy_from_slice(&[200, 180, 160]);
        let pal = BgrPalette::parse(&pal_bytes).unwrap();
        let make_dc6 = |name: &str, specs: &[(u32, u32)]| -> Sheet {
            let bufs: Vec<Vec<u8>> = specs.iter().map(|&(w, h)| vec![1u8; (w * h) as usize]).collect();
            let frames: Vec<(u32, u32, &[u8])> = specs.iter().zip(&bufs).map(|(&(w, h), b)| (w, h, b.as_slice())).collect();
            decode_dc6_sheet(name, &encode_dc6_for_test(&frames), &pal).unwrap()
        };
        let tabs_frames: Vec<(u32, u32)> = tab_widths.iter().flat_map(|&w| [(w, 18), (w, 18)]).collect();
        let sel_frames: Vec<(u32, u32)> = tab_widths.iter().map(|&w| (w, 18)).collect();
        for &mode in modes {
            assets.insert_sheet_for(mode, "PANEL\\StatBook\\Band", make_dc6("band", &[(256, 69), (64, 69)]));
            assets.insert_sheet_for(mode, "PANEL\\StatBook\\Body", make_dc6("body", &[(256, 256), (64, 256)]));
            assets.insert_sheet_for(mode, "PANEL\\StatBook\\BodyLow", make_dc6("bodylow", &[(256, 107), (64, 107)]));
            assets.insert_sheet_for(mode, "PANEL\\StatBook\\SideTabs", make_dc6("sidetabs", &tabs_frames));
            assets.insert_sheet_for(mode, "PANEL\\StatBook\\SideTabsSelected", make_dc6("sidetabssel", &sel_frames));
            assets.insert_sheet_for(mode, "PANEL\\StatBook\\TabsToggle", make_dc6("toggle", &[(14, 14); 4]));
        }
    }

    #[test]
    fn classic_side_heading_rect_clamps_divider_straddling_rects_into_middle_box() {
        let full = classic_side_heading_rect(LRect { x: 10., y: 36., w: 300., h: 30. });
        assert_eq!(full, LRect { x: 68., y: 36., w: 112., h: 30. });
        assert!(full.x >= CLASSIC_HEADING_LEFT_DIVIDER.1 + CLASSIC_HEADING_BOX_PAD);
        assert!(full.x + full.w <= CLASSIC_HEADING_RIGHT_DIVIDER.0 - CLASSIC_HEADING_BOX_PAD);

        let left_cross = classic_side_heading_rect(LRect { x: 10., y: 36., w: 170., h: 30. });
        assert_eq!(left_cross, LRect { x: 68., y: 36., w: 112., h: 30. });

        let right_cross = classic_side_heading_rect(LRect { x: 66., y: 36., w: 244., h: 30. });
        assert_eq!(right_cross, LRect { x: 68., y: 36., w: 112., h: 30. });

        let middle = LRect { x: 66., y: 36., w: 116., h: 30. };
        assert_eq!(classic_side_heading_rect(middle), middle);

        let right_box = LRect { x: 194., y: 36., w: 116., h: 30. };
        assert_eq!(classic_side_heading_rect(right_box), right_box);

        let below_header = LRect { x: 10., y: 77., w: 300., h: 14. };
        assert_eq!(classic_side_heading_rect(below_header), below_header);
    }

    #[test]
    fn classic_side_heading_subtitles_stay_clear_of_header_dividers_for_all_pages() {
        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let tab_widths: [u32; 7] = [55, 44, 55, 45, 43, 50, 28];
        let mode_4x3 = UiMode::classic(Rect::new(0., 0., 800., 600.), [800., 600.]);
        let mode_wide = UiMode::classic(Rect::new(0., 0., 1066., 600.), [1066., 600.]);
        let mode_wide_scaled = UiMode::classic(Rect::new(0., 0., 800., 450.), [1066., 600.]);
        install_classic_side_sheets(&assets, &[mode_4x3, mode_wide, mode_wide_scaled], &tab_widths);

        let layout = CharacterPanelLayout::from_side_panel_tree_for(
            &classic_side_tree(&tab_widths),
            assets.profile_for(mode_4x3),
            mode_4x3,
        )
        .unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = StatBookState::new(six_page_book());
        state.set_tabs_placement(TabsPlacement::Side);
        let stats = StatMap::new();
        let mut side = StatBookSidePanel::default();
        let middle_center = 0.5 * (CLASSIC_HEADING_LEFT_DIVIDER.1 + CLASSIC_HEADING_RIGHT_DIVIDER.0);

        for (label, mode, width, height) in [
            ("4:3 800x600", mode_4x3, 800u32, 600u32),
            ("16:9 1066x600", mode_wide, 1066u32, 600u32),
            ("16:9 800x450", mode_wide_scaled, 800u32, 450u32),
        ] {
            let scale = mode.scale();
            for tab in 1..=7i32 {
                state.select_tab(tab);
                let (mut ui_state, input) = (UiState::default(), Input::default());
                let sb_layout = {
                    let ui = Ui::new(&assets, &mut fonts, &input, &mut ui_state, width, height).with_mode(mode);
                    StatBookSidePanel::stat_book_layout(&ui, &layout, &state)
                };
                let snapshot = state.snapshot(&sb_layout, &stats);
                let subtitle = side_heading_text(&state, &snapshot);
                assert!(!subtitle.is_empty(), "tab {tab} must have a subtitle");

                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut ui_state, width, height).with_mode(mode);
                let bounds = StatBookSidePanel::bounds(&ui, &layout);
                side.draw_snapshot(&mut ui, &layout, &state, &sb_layout, &snapshot);

                let band_top = bounds.y + 36.0 * scale;
                let band_bottom = bounds.y + 66.0 * scale;
                let glyphs: Vec<[f32; 4]> = ui
                    .list
                    .quads
                    .iter()
                    .filter(|q| matches!(q.tex, Tex::Glyphs) && q.dst[1] >= band_top - 1. && q.dst[1] + q.dst[3] <= band_bottom + 1.)
                    .map(|q| q.dst)
                    .collect();
                assert!(!glyphs.is_empty(), "{label} tab {tab} ({subtitle}) must render heading glyphs");

                let min_x = glyphs.iter().map(|d| (d[0] - bounds.x) / scale).fold(f32::INFINITY, f32::min);
                let max_x = glyphs.iter().map(|d| (d[0] + d[2] - bounds.x) / scale).fold(f32::NEG_INFINITY, f32::max);
                let left_pad = min_x - CLASSIC_HEADING_LEFT_DIVIDER.1;
                let right_pad = CLASSIC_HEADING_RIGHT_DIVIDER.0 - max_x;
                let center_x = 0.5 * (min_x + max_x);
                assert!(
                    left_pad >= CLASSIC_HEADING_BOX_PAD && right_pad >= CLASSIC_HEADING_BOX_PAD,
                    "{label} tab {tab} ({subtitle}) bounds [{min_x:.2}..{max_x:.2}] must stay inside middle box [66..182] with >=2px padding (left_pad={left_pad:.2}, right_pad={right_pad:.2})"
                );
                assert!(
                    (center_x - middle_center).abs() <= 2.0,
                    "{label} tab {tab} ({subtitle}) center {center_x:.2} must align with middle box center {middle_center:.2}"
                );
            }
        }
    }

    #[test]
    fn classic_side_panel_layout_geometry_and_4tile_body_for_4x3_and_widescreen() {
        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let mode_4x3 = UiMode::classic(Rect::new(0., 0., 800., 600.), [800., 600.]);
        let mode_wide = UiMode::classic(Rect::new(0., 0., 1066., 600.), [1066., 600.]);

        let tab_widths: [u32; 7] = [55, 44, 55, 45, 43, 50, 28];
        assert_eq!(tab_widths.iter().sum::<u32>(), 320);
        install_classic_side_sheets(&assets, &[mode_4x3, mode_wide], &tab_widths);
        let tree = classic_side_tree(&tab_widths);

        let layout = CharacterPanelLayout::from_side_panel_tree_for(&tree, assets.profile_for(mode_4x3), mode_4x3).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = StatBookState::new(six_page_book());
        state.set_tabs_placement(TabsPlacement::Side);
        let near = |a: f32, b: f32| assert!((a - b).abs() < 0.05, "{a} vs {b}");

        for (mode, width, expected_x) in [(mode_4x3, 800u32, 400.0f32), (mode_wide, 1066u32, 666.0f32)] {
            let (mut ui_state, input) = (UiState::default(), Input::default());
            let ui = Ui::new(&assets, &mut fonts, &input, &mut ui_state, width, 600).with_mode(mode);
            let bounds = StatBookSidePanel::bounds(&ui, &layout);
            near(bounds.x, expected_x);
            near(bounds.right(), expected_x + 320.);
            near(bounds.y, 60.);
            near(bounds.h, 432.);

            let sb = StatBookSidePanel::stat_book_layout(&ui, &layout, &state);
            assert_eq!(sb.tabs.len(), 8);
            assert_eq!(sb.tabs[0], Rect::new(0., 0., 0., 0.));
            let mut cursor_x = expected_x;
            for (i, &w) in tab_widths.iter().enumerate() {
                near(sb.tabs[i + 1].x, cursor_x);
                near(sb.tabs[i + 1].y, 60.);
                near(sb.tabs[i + 1].w, w as f32);
                near(sb.tabs[i + 1].h, 18.);
                cursor_x += w as f32;
            }
            near(cursor_x, expected_x + 320.);
            near(sb.body.x, expected_x);
            near(sb.body.y, 60. + 69.);
            near(sb.body.w, 320.);
            near(sb.body.h, 363.);
            let toggle = sb.tabs_toggle.expect("classic SbTabsToggle");
            near(toggle.x, expected_x + 296.);
            near(toggle.y, 60. + 19.);
            near(toggle.w, 14.);
            near(toggle.h, 14.);
        }

        // Draw 4:3 classic side panel and verify 2-tile Band + 4-tile SbSideStone + 7 side tabs + 1 selected overlay + toggle.
        let mut side = StatBookSidePanel::default();
        let stats = StatMap::new();
        let (mut ui_state, input) = (UiState::default(), Input::default());
        let sb_layout = {
            let ui = Ui::new(&assets, &mut fonts, &input, &mut ui_state, 800, 600).with_mode(mode_4x3);
            StatBookSidePanel::stat_book_layout(&ui, &layout, &state)
        };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut ui_state, 800, 600).with_mode(mode_4x3);
        side.draw(&mut ui, &layout, &mut state, &sb_layout, &stats);
        let count_sheet = |name: &str| {
            ui.list.quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(sh) if sh.name == name)).count()
        };
        assert_eq!(count_sheet("band"), 2, "2-tile Band drawn");
        assert_eq!(count_sheet("body"), 2, "upper 2 stone body tiles drawn");
        assert_eq!(count_sheet("bodylow"), 2, "lower 2 stone body tiles drawn");
        assert_eq!(count_sheet("sidetabs"), 7, "all 7 side tab buttons drawn");
        assert_eq!(count_sheet("sidetabssel"), 1, "selected tab overlay drawn once");
        assert_eq!(count_sheet("toggle"), 1, "classic SbTabsToggle drawn");
        assert_eq!(book::classic_short_label("Increased Attack Speed"), "Attack Speed");
        assert_eq!(book::classic_short_label("Enhanced Damage"), "Enhanced Damage");
    }
}
