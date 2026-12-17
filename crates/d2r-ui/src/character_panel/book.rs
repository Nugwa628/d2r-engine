//! The stat book's authored page line and All Stats row slots in the installed character layout, and their painting.
use std::collections::HashMap;

use crate::draw::Rect;
use crate::jsonc;
use crate::stat_book::{AllRowSnapshot, BodySnapshot, Line, StatBookLayout, StatBookSnapshot, Tone};
use crate::text::Style;
use crate::ui::Ui;

use super::{CharacterPanelLayout, PanelWidget};

const PAGE: &str = "StatBookPage";
const ALL: &str = "StatBookAll";
/// The authored value box names, in [`Tone::ALL`] order.
const TONE_NAMES: [&str; 10] = ["White", "Grey", "Red", "Blue", "Yellow", "Purple", "Magic", "Gold", "ItemBlue", "Green"];
/// The smallest share of its authored size a label or value shrinks to before it is clipped.
const MIN_FIT: f32 = 0.5;

/// A sprite frame at its output rectangle (its native size times the panel scale times the widget's `rect.scale`).
#[derive(Clone, Debug, PartialEq)]
pub struct BookImage {
    pub sheet: String,
    pub frame: u32,
    pub rect: Rect,
}

/// One half or full cell of a page line: its art and the label and value boxes.
#[derive(Clone, Debug, PartialEq)]
pub struct BookCell {
    pub art: Option<BookImage>,
    pub label: Rect,
    pub value: Rect,
}

/// One page line slot (`SbLine<nn>`).
#[derive(Clone, Debug, PartialEq)]
pub struct BookLine {
    /// the line's full width and height
    pub rect: Rect,
    pub rule: Option<BookImage>,
    pub heading: Rect,
    pub full: BookCell,
    pub left: BookCell,
    pub right: BookCell,
}

/// One All Stats row slot (`SbAll<nn>`).
#[derive(Clone, Debug, PartialEq)]
pub struct BookAllRow {
    pub rule: Option<BookImage>,
    pub heading: Rect,
    pub art: Option<BookImage>,
    pub text: Rect,
    pub go: Option<BookImage>,
}

/// The All Stats widgets: search, the row slots and the scroll bar.
#[derive(Clone, Debug, PartialEq)]
pub struct BookAll {
    pub label: Option<Rect>,
    pub slot: Option<BookImage>,
    pub input: Rect,
    pub count: Rect,
    pub rows: Vec<BookAllRow>,
    pub track: Option<BookImage>,
    pub thumb: Option<BookImage>,
}

/// Every authored book slot in output pixels; `scale` is the pixels per layout unit of the character panel.
#[derive(Clone, Debug, PartialEq)]
pub struct BookSlots {
    pub scale: f32,
    pub lines: Vec<BookLine>,
    pub all: Option<BookAll>,
}

struct Reader<'a> {
    ui: &'a Ui<'a>,
    widgets: HashMap<&'a str, &'a PanelWidget>,
    origin: [f32; 2],
    scale: f32,
}

impl Reader<'_> {
    fn rect(&self, path: &str) -> Option<Rect> {
        let r = self.widgets.get(path)?.rect;
        Some(Rect::new(self.origin[0] + r.x * self.scale, self.origin[1] + r.y * self.scale, r.w * self.scale, r.h * self.scale))
    }

    fn image(&self, path: &str) -> Option<BookImage> {
        let w = self.widgets.get(path)?;
        let sheet = self.ui.sheet(w.str("filename")?)?;
        let at = self.rect(path)?;
        let k = self.scale * jsonc::rect_scale(w.fields.get("rect"));
        Some(BookImage {
            sheet: w.str("filename")?.to_string(),
            frame: w.num("frame").unwrap_or(0.) as u32,
            rect: Rect::new(at.x, at.y, sheet.frame_w as f32 * k, sheet.h as f32 * k),
        })
    }

    fn cell(&self, group: &str, n: usize) -> Option<BookCell> {
        let base = format!("{PAGE}/SbLine{n:02}{group}");
        let name = |part: &str| format!("{base}/SbLine{n:02}{group}{part}");
        Some(BookCell {
            art: self.image(&name("Cell")),
            label: self.rect(&name("Label"))?,
            value: self.rect(&name("ValueWhite"))?,
        })
    }

    fn line(&self, n: usize) -> Option<BookLine> {
        let heading_group = format!("{PAGE}/SbLine{n:02}Heading");
        let heading = self.rect(&format!("{heading_group}/SbLine{n:02}HeadingText"))?;
        Some(BookLine {
            rect: heading,
            rule: self.image(&format!("{heading_group}/SbLine{n:02}HeadingRule")),
            heading,
            full: self.cell("Full", n)?,
            left: self.cell("Left", n)?,
            right: self.cell("Right", n)?,
        })
    }

    fn all_row(&self, n: usize) -> Option<BookAllRow> {
        let heading = format!("{ALL}/SbAll{n:02}Heading");
        let row = format!("{ALL}/SbAll{n:02}Row");
        Some(BookAllRow {
            rule: self.image(&format!("{heading}/SbAll{n:02}HeadingRule")),
            heading: self.rect(&format!("{heading}/SbAll{n:02}HeadingText"))?,
            art: self.image(&format!("{row}/SbAll{n:02}Cell")),
            text: self.rect(&format!("{row}/SbAll{n:02}Text"))?,
            go: self.image(&format!("{row}/SbAll{n:02}Go")),
        })
    }

    fn all(&self) -> Option<BookAll> {
        let rows: Vec<BookAllRow> = (0..).map_while(|n| self.all_row(n)).collect();
        (!rows.is_empty()).then(|| BookAll {
            label: self.rect(&format!("{ALL}/SbSearchLabel")),
            slot: self.image(&format!("{ALL}/SbSearchSlot")),
            input: self.rect(&format!("{ALL}/SbSearchInput")).unwrap_or(Rect::new(0., 0., 0., 0.)),
            count: self.rect(&format!("{ALL}/SbSearchCount")).unwrap_or(Rect::new(0., 0., 0., 0.)),
            rows,
            track: self.image(&format!("{ALL}/SbAllScrollTrack")),
            thumb: self.image(&format!("{ALL}/SbAllScrollThumb")),
        })
    }
}

impl BookSlots {
    /// The slots of the layout at `origin` (output pixels) and `scale` pixels per layout unit; `None` without `StatBookPage` lines.
    pub fn read(ui: &Ui<'_>, layout: &CharacterPanelLayout, origin: [f32; 2], scale: f32) -> Option<Self> {
        let reader = Reader { ui, widgets: layout.widgets.iter().map(|w| (w.path.as_str(), w)).collect(), origin, scale };
        let lines: Vec<BookLine> = (0..).map_while(|n| reader.line(n)).collect();
        (!lines.is_empty()).then(|| Self { scale, lines, all: reader.all() })
    }
}

impl StatBookLayout {
    /// The themed layout over the panel's own folder `tabs`, page `stone` and authored line / row `slots`.
    pub fn authored(panel: Rect, tabs: Vec<Rect>, stone: Rect, line_h: f32, slots: BookSlots) -> Self {
        let mut layout = Self::themed(panel, tabs, stone, line_h);
        layout.body = stone;
        if let Some(all) = &slots.all
            && let (Some(first), Some(last)) = (all.rows.first(), all.rows.last())
        {
            let row_h = all.rows.get(1).map_or(first.heading.h, |next| next.heading.y - first.heading.y);
            let view = Rect::new(first.heading.x, first.heading.y, first.heading.w, last.heading.y + row_h - first.heading.y);
            let bar = all.track.as_ref().map_or(Rect::new(view.right(), view.y, 0., view.h), |t| Rect::new(t.rect.x, view.y, t.rect.w, view.h));
            layout.list = crate::search_list::ListGeometry {
                rect: Rect::new(stone.x, all.slot.as_ref().map_or(stone.y, |s| s.rect.y), stone.w, view.bottom() - stone.y),
                search: all.slot.as_ref().map(|s| s.rect),
                view,
                bar,
                row_h,
            };
        }
        layout.slots = Some(slots);
        layout
    }
}

fn style_at(layout: &CharacterPanelLayout, path: &str) -> Option<Style> {
    layout.widget(path).and_then(|w| w.style)
}

/// `text` in `rect` at its authored size, shrunk to fit the width (not below [`MIN_FIT`]) and clipped to the box.
fn draw_fitted(ui: &mut Ui<'_>, text: &str, style: Style, rect: Rect) {
    if text.is_empty() || rect.w <= 0. || rect.h <= 0. {
        return;
    }
    let width = ui.text_width(text, &style);
    let style = if width > rect.w { Style { size: style.size * (rect.w / width).max(MIN_FIT), ..style } } else { style };
    ui.push_clip(rect);
    ui.text(text, &style, rect);
    ui.pop_clip();
}

fn draw_image(ui: &mut Ui<'_>, image: &BookImage, tint: [f32; 4]) {
    if let Some(sheet) = ui.sheet(&image.sheet) {
        ui.image_in(&sheet, image.frame, image.rect, tint);
    }
}

struct PageStyles {
    heading: Style,
    label: Style,
    values: [Style; 10],
}

impl PageStyles {
    fn read(layout: &CharacterPanelLayout) -> Option<Self> {
        let at = |group: &str, part: &str| style_at(layout, &format!("{PAGE}/SbLine00{group}/SbLine00{group}{part}"));
        let mut values = [at("Full", "ValueWhite")?; 10];
        for (value, name) in values.iter_mut().zip(TONE_NAMES) {
            *value = at("Full", &format!("Value{name}"))?;
        }
        Some(Self { heading: at("Heading", "Text")?, label: at("Full", "Label")?, values })
    }
}

fn cell(ui: &mut Ui<'_>, styles: &PageStyles, slot: &BookCell, content: &crate::stat_book::Cell) {
    if let Some(art) = &slot.art {
        draw_image(ui, art, [1.; 4]);
    }
    let tone = Tone::ALL.iter().position(|t| *t == content.tone).unwrap_or(0);
    draw_fitted(ui, &content.label, styles.label, slot.label);
    draw_fitted(ui, &content.value, styles.values[tone], slot.value);
}

fn paint_page(ui: &mut Ui<'_>, layout: &CharacterPanelLayout, slots: &BookSlots, lines: &[crate::stat_book::LineSnapshot]) {
    let Some(styles) = PageStyles::read(layout) else { return };
    for (slot, line) in slots.lines.iter().zip(lines) {
        match &line.line {
            Line::Empty => {}
            Line::Heading(text) => {
                if let Some(rule) = &slot.rule {
                    draw_image(ui, rule, [1.; 4]);
                }
                draw_fitted(ui, text, styles.heading, slot.heading);
            }
            Line::Full(content) => cell(ui, &styles, &slot.full, content),
            Line::Pair { left, right } => {
                cell(ui, &styles, &slot.left, left);
                if let Some(right) = right {
                    cell(ui, &styles, &slot.right, right);
                }
            }
        }
    }
}

fn paint_all_row(ui: &mut Ui<'_>, layout: &CharacterPanelLayout, slot: &BookAllRow, row: &AllRowSnapshot) {
    let at = |part: &str| style_at(layout, &format!("{ALL}/SbAll00Row/SbAll00{part}"));
    if row.heading {
        if let Some(rule) = &slot.rule {
            draw_image(ui, rule, [1.; 4]);
        }
        if let Some(style) = style_at(layout, &format!("{ALL}/SbAll00Heading/SbAll00HeadingText")) {
            draw_fitted(ui, &row.text, style, slot.heading);
        }
        return;
    }
    let area = slot.art.as_ref().map_or(row.rect, |art| art.rect);
    if let Some(art) = &slot.art {
        draw_image(ui, art, [1.; 4]);
    }
    if row.selected {
        ui.fill(area, [0.84, 0.73, 0.48, 0.35]);
    } else if row.hovered {
        ui.fill(area, [1., 1., 1., 0.10]);
    }
    let (Some(text), Some(hit), Some(pre)) = (at("Text"), at("Hit"), at("Pre")) else { return };
    draw_fitted(ui, &row.text, text, slot.text);
    if row.match_range.is_some() {
        draw_fitted(ui, row.hit(), hit, slot.text);
        draw_fitted(ui, row.pre(), pre, slot.text);
    }
    if let Some(go) = &slot.go {
        draw_image(ui, go, [1.; 4]);
    }
}

fn paint_all(ui: &mut Ui<'_>, layout: &CharacterPanelLayout, book: &StatBookLayout, all_slots: &BookAll, all: &crate::stat_book::AllStatsSnapshot) {
    if let (Some(rect), Some(label)) = (all_slots.label, layout.widget(&format!("{ALL}/SbSearchLabel"))) {
        if let Some(style) = label.style {
            draw_fitted(ui, &ui.assets.text(label.str("text").unwrap_or_default()), style, rect);
        }
    }
    if let Some(slot) = &all_slots.slot {
        draw_image(ui, slot, [1.; 4]);
    }
    if let Some(style) = style_at(layout, &format!("{ALL}/SbPreviewQuery")) {
        draw_fitted(ui, &all.query, style, all_slots.input);
    }
    if let Some(style) = style_at(layout, &format!("{ALL}/SbSearchCount")) {
        draw_fitted(ui, &all.count_text(), style, all_slots.count);
    }
    ui.push_clip(book.list.view);
    for row in &all.rows {
        if let Some(slot) = all_slots.rows.get(row.slot as usize) {
            paint_all_row(ui, layout, slot, row);
        }
    }
    ui.pop_clip();
    if let Some(track) = &all_slots.track {
        draw_image(ui, track, [1.; 4]);
    }
    if let (Some(thumb), Some(rect)) = (&all_slots.thumb, all.scroll_thumb) {
        let inset = all_slots.track.as_ref().map_or(0., |t| thumb.rect.x - t.rect.x);
        let area = Rect::new(rect.x + inset, rect.y, thumb.rect.w, rect.h);
        if let Some(sheet) = ui.sheet(&thumb.sheet) {
            ui.image_in(&sheet, thumb.frame, area, [1.; 4]);
        }
    }
}

/// Draws the authored page lines or All Stats rows of `snapshot`; `false` (nothing drawn) when `book` has no authored slots.
pub fn paint(ui: &mut Ui<'_>, layout: &CharacterPanelLayout, book: &StatBookLayout, snapshot: &StatBookSnapshot) -> bool {
    let Some(slots) = &book.slots else { return false };
    let output_scale = std::mem::replace(&mut ui.scale, slots.scale);
    match &snapshot.body {
        BodySnapshot::Sheet => {}
        BodySnapshot::Page(page) => {
            ui.push_clip(book.body);
            paint_page(ui, layout, slots, &page.lines);
            ui.pop_clip();
        }
        BodySnapshot::AllStats(all) => {
            if let Some(all_slots) = &slots.all {
                paint_all(ui, layout, book, all_slots, all);
            }
        }
    }
    ui.scale = output_scale;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::{Assets, GameReader};
    use crate::jsonc::Profile;
    use crate::stat_book::{Cell, LineSnapshot, PageSnapshot};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};
    use serde_json::{json, Value};

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Value {
        json!({"x": x, "y": y, "width": w, "height": h})
    }

    fn text(name: &str, r: Value, point: i32, color: &str) -> Value {
        json!({"type": "TextBoxWidget", "name": name, "fields": {"rect": r, "text": "", "style": {"fontColor": color, "pointSize": point, "alignment": {"h": "center", "v": "center"}}}})
    }

    fn group(name: &str, at: [i32; 2], children: Vec<Value>) -> Value {
        json!({"type": "Widget", "name": name, "fields": {"rect": {"x": at[0], "y": at[1]}, "visible": false}, "children": children})
    }

    /// Two authored page line slots and two All Stats row slots with the installed offsets (sheet names do not resolve).
    fn tree() -> Value {
        let mut lines = Vec::new();
        for n in 0..2 {
            let y = 318 + 47 * n;
            let name = |g: &str, p: &str| format!("SbLine{n:02}{g}{p}");
            let mut values = |g: &str, x: i32, w: i32| -> Vec<Value> {
                ["White", "Grey", "Red", "Blue", "Yellow", "Purple", "Magic", "Gold", "ItemBlue", "Green"]
                    .iter()
                    .map(|t| text(&name(g, &format!("Value{t}")), rect(x, 0, w, 43), 22, "$white"))
                    .collect()
            };
            lines.push(group(&name("Heading", ""), [63, y], vec![text(&name("Heading", "Text"), rect(0, 0, 1035, 43), 18, "$gold")]));
            let mut full = vec![text(&name("Full", "Label"), rect(8, -2, 586, 43), 20, "$white")];
            full.extend(values("Full", 606, 423));
            lines.push(group(&name("Full", ""), [63, y], full));
            for (g, x) in [("Left", 63), ("Right", 586)] {
                let mut half = vec![text(&name(g, "Label"), rect(8, -2, 336, 43), 20, "$white")];
                half.extend(values(g, 356, 150));
                lines.push(group(&name(g, ""), [x, y], half));
            }
        }
        let mut all = vec![
            text("SbSearchLabel", rect(63, 316, 150, 70), 18, "$gold"),
            text("SbSearchInput", rect(245, 325, 422, 46), 20, "$white"),
            text("SbSearchCount", rect(693, 316, 336, 70), 20, "$white"),
            text("SbPreviewQuery", rect(251, 316, 422, 70), 20, "$white"),
        ];
        for n in 0..2 {
            let y = 398 + 43 * n;
            let name = |p: &str| format!("SbAll{n:02}{p}");
            all.push(group(&name("Heading"), [63, y], vec![text(&name("HeadingText"), rect(0, 0, 990, 40), 18, "$gold")]));
            all.push(group(&name("Row"), [63, y], vec![
                text(&name("Text"), rect(16, 0, 924, 40), 20, "$white"),
                text(&name("Hit"), rect(16, 0, 924, 40), 20, "$gold"),
                text(&name("Pre"), rect(16, 0, 924, 40), 20, "$white"),
            ]));
        }
        json!({
            "type": "CharacterStatsPanel",
            "fields": {"anchor": {"x": 0, "y": 0}, "rect": rect(0, 0, 1162, 1507)},
            "children": [group("StatBookPage", [0, 0], lines), group("StatBookAll", [0, 0], all)]
        })
    }

    fn layout() -> CharacterPanelLayout {
        let profile = Profile::from_value(json!({"white": {"r": 255, "g": 255, "b": 255, "a": 255}, "gold": {"r": 200, "g": 180, "b": 120, "a": 255}}));
        CharacterPanelLayout::from_tree(&tree(), &profile).unwrap()
    }

    #[test]
    fn slots_are_read_at_their_authored_places_and_scale() {
        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let (mut state, input) = (UiState::default(), Input::default());
        let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1600, 900);
        let l = layout();
        let s = 900. / crate::ui::LAYOUT_HEIGHT;
        let slots = BookSlots::read(&ui, &l, [10., 20.], s).unwrap();
        assert_eq!((slots.lines.len(), slots.all.as_ref().map(|a| a.rows.len())), (2, Some(2)));
        let near = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{a} vs {b}");
        let line = &slots.lines[1];
        near(line.rect.x, 10. + 63. * s);
        near(line.rect.y, 20. + (318. + 47.) * s);
        near(line.rect.w, 1035. * s);
        near(line.full.label.x, 10. + (63. + 8.) * s);
        near(line.full.label.w, 586. * s);
        near(line.full.value.x, 10. + (63. + 606.) * s);
        near(line.full.value.w, 423. * s);
        near(line.left.value.x, 10. + (63. + 356.) * s);
        near(line.left.value.w, 150. * s);
        near(line.right.label.x, 10. + (586. + 8.) * s);
        near(line.right.label.w, 336. * s);
        let all = slots.all.as_ref().unwrap();
        near(all.rows[1].heading.y, 20. + (398. + 43.) * s);
        near(all.rows[1].text.w, 924. * s);
        // the authored rows feed the list geometry the pointer uses
        let stone = Rect::new(10. + 51. * s, 20. + 306. * s, 1100. * s, 1100. * s);
        let book = StatBookLayout::authored(Rect::new(10., 20., 1162. * s, 1507. * s), vec![Rect::new(0., 0., 10., 10.)], stone, 20., slots.clone());
        assert_eq!(book.line_capacity(), 2);
        assert_eq!(book.line_rect(1), line.rect);
        near(book.list.row_h, 43. * s);
        near(book.list.view.y, 20. + 398. * s);
        near(book.list.view.w, 990. * s);
        assert_eq!(book.list.page_rows(), 2);
        assert_eq!(book.list.slot_at([book.list.view.x + 1., book.list.view.y + 43. * s + 1.]), Some(1));
        assert!(BookSlots::read(&ui, &CharacterPanelLayout::from_tree(&json!({"type": "CharacterStatsPanel", "fields": {}, "children": []}), &Profile::from_value(json!({}))).unwrap(), [0., 0.], s).is_none());
    }

    #[test]
    fn a_page_line_draws_one_group_with_each_label_and_value_fitted_in_its_own_box() {
        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let (mut state, input) = (UiState::default(), Input::default());
        let l = layout();
        let s = 900. / crate::ui::LAYOUT_HEIGHT;
        let cell = |label: &str, value: &str| Cell { label: label.into(), value: value.into(), tone: Tone::Red };
        let draw = |lines: Vec<crate::stat_book::Line>, fonts: &mut Fonts, state: &mut UiState| {
            let mut ui = Ui::new(&assets, fonts, &input, state, 1600, 900);
            let slots = BookSlots::read(&ui, &l, [0., 0.], s).unwrap();
            let stone = Rect::new(0., 0., 1600., 900.);
            let book = StatBookLayout::authored(stone, vec![], stone, 20., slots.clone());
            let page = PageSnapshot {
                id: "p".into(),
                title: "P".into(),
                lines: lines.into_iter().enumerate().map(|(i, line)| LineSnapshot { rect: slots.lines[i].rect, line }).collect(),
                first: 0,
                total: 2,
                more_below: false,
            };
            let before = ui.mark();
            let drawn = paint(&mut ui, &l, &book, &StatBookSnapshot { tabs: vec![], body: BodySnapshot::Page(page) });
            (drawn, ui.mark() - before)
        };
        let (drawn, none) = draw(vec![crate::stat_book::Line::Empty, crate::stat_book::Line::Empty], &mut fonts, &mut state);
        assert!(drawn);
        assert_eq!(none, 0, "empty lines draw nothing");
        let (_, full) = draw(vec![crate::stat_book::Line::Full(cell("Enhanced Damage", "+120%")), crate::stat_book::Line::Empty], &mut fonts, &mut state);
        let (_, pair) = draw(vec![crate::stat_book::Line::Pair { left: cell("Fire", "1"), right: Some(cell("Cold", "2")) }, crate::stat_book::Line::Empty], &mut fonts, &mut state);
        let (_, half) = draw(vec![crate::stat_book::Line::Pair { left: cell("Fire", "1"), right: None }, crate::stat_book::Line::Empty], &mut fonts, &mut state);
        assert!(full > 0 && half > 0 && pair > half, "{full} {half} {pair}: a pair draws two cells, an unpaired half one");
        let (_, long) = draw(vec![crate::stat_book::Line::Full(cell(&"Enhanced Damage ".repeat(12), "+120%")), crate::stat_book::Line::Empty], &mut fonts, &mut state);
        assert!(long >= full, "a long label still draws, fitted into its box");
    }

    #[test]
    fn a_book_without_slots_paints_nothing_here() {
        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let (mut state, input) = (UiState::default(), Input::default());
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1600, 900);
        let stone = Rect::new(0., 0., 400., 400.);
        let book = StatBookLayout::themed(stone, vec![], stone, 20.);
        assert!(!paint(&mut ui, &layout(), &book, &StatBookSnapshot { tabs: vec![], body: BodySnapshot::Sheet }));
    }
}
