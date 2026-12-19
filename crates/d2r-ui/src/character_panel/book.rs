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

const CLASSIC_SHORT_LABELS: [(&str, &str); 23] = [
    ("Prevent Monster Heal", "Prevent Heal"),
    ("Increased Attack Speed", "Attack Speed"),
    ("Fire Spell Damage", "Fire Spells"),
    ("Cold Spell Damage", "Cold Spells"),
    ("Lightning Spell Damage", "Lightning Spells"),
    ("Poison Spell Damage", "Poison Spells"),
    ("Enemy Fire Resistance", "Enemy Fire Res."),
    ("Enemy Cold Resistance", "Enemy Cold Res."),
    ("Chance to Avoid Damage", "Avoid Damage"),
    ("Chance to Dodge Melee", "Dodge Melee"),
    ("Faster Hit Recovery", "Hit Recovery"),
    ("Defense vs. Missile", "Missile Defense"),
    ("Defense vs. Melee", "Melee Defense"),
    ("Defense from Skills", "Skill Defense"),
    ("Half Freeze Duration", "Half Freeze"),
    ("Attacker Takes Damage", "Reflect Damage"),
    ("Minion Resistances", "Minion Res."),
    ("Minion Attack Rating", "Minion Att. Rating"),
    ("Life Stolen per Hit", "Life Leech"),
    ("Mana Stolen per Hit", "Mana Leech"),
    ("Life after each Kill", "Life per Kill"),
    ("Mana after each Kill", "Mana per Kill"),
    ("Reduced Vendor Prices", "Vendor Discount"),
];

pub fn classic_short_label(label: &str) -> &str {
    CLASSIC_SHORT_LABELS
        .iter()
        .find_map(|&(full, short)| (full == label).then_some(short))
        .unwrap_or(label)
}

/// A sprite frame at its output rectangle (its native size times the panel scale times the widget's `rect.scale`).
#[derive(Clone, Debug, PartialEq)]
pub struct BookImage {
    pub sheet: String,
    pub frame: u32,
    pub rect: Rect,
}

/// One or more sprite tiles forming an authored cell or heading rule graphic.
#[derive(Clone, Debug, PartialEq)]
pub struct BookTiles {
    pub tiles: Vec<BookImage>,
}

impl BookTiles {
    pub fn single(tile: BookImage) -> Self {
        Self { tiles: vec![tile] }
    }

    pub fn from_tiles(tiles: Vec<BookImage>) -> Option<Self> {
        (!tiles.is_empty()).then_some(Self { tiles })
    }

    pub fn rect(&self) -> Rect {
        self.tiles
            .iter()
            .map(|t| t.rect)
            .reduce(|a, b| {
                let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
                Rect::new(x0, y0, a.right().max(b.right()) - x0, a.bottom().max(b.bottom()) - y0)
            })
            .unwrap_or(Rect::new(0., 0., 0., 0.))
    }
}

/// One half or full cell of a page line: its art and the label and value boxes.
#[derive(Clone, Debug, PartialEq)]
pub struct BookCell {
    pub art: Option<BookTiles>,
    pub label: Rect,
    pub value: Rect,
}

/// One page line slot (`SbLine<nn>`).
#[derive(Clone, Debug, PartialEq)]
pub struct BookLine {
    /// the line's full width and height
    pub rect: Rect,
    pub rule: Option<BookTiles>,
    pub heading: Rect,
    pub full: BookCell,
    pub left: BookCell,
    pub right: BookCell,
}

/// One All Stats row slot (`SbAll<nn>`).
#[derive(Clone, Debug, PartialEq)]
pub struct BookAllRow {
    pub rule: Option<BookTiles>,
    pub heading: Rect,
    pub art: Option<BookTiles>,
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
    image_children: HashMap<&'a str, Vec<&'a PanelWidget>>,
    origin: [f32; 2],
    scale: f32,
}

impl Reader<'_> {
    fn rect(&self, path: &str) -> Option<Rect> {
        let r = self.widgets.get(path)?.rect;
        Some(Rect::new(self.origin[0] + r.x * self.scale, self.origin[1] + r.y * self.scale, r.w * self.scale, r.h * self.scale))
    }

    fn tile_image(&self, w: &PanelWidget) -> Option<BookImage> {
        let sheet_name = w.str("filename")?;
        let sheet = self.ui.sheet(sheet_name)?;
        let frame = w.num("normalFrame").or_else(|| w.num("frame")).unwrap_or(0.).max(0.) as u32;
        let (fw, fh) = sheet.frame_size(frame);
        let at = Rect::new(
            self.origin[0] + w.rect.x * self.scale,
            self.origin[1] + w.rect.y * self.scale,
            w.rect.w * self.scale,
            w.rect.h * self.scale,
        );
        let k = self.scale * jsonc::rect_scale(w.fields.get("rect"));
        Some(BookImage {
            sheet: sheet_name.to_string(),
            frame,
            rect: Rect::new(at.x, at.y, fw as f32 * k, fh as f32 * k),
        })
    }

    fn image(&self, path: &str) -> Option<BookImage> {
        let w = self.widgets.get(path)?;
        self.tile_image(w)
    }

    fn tiles(&self, path: &str) -> Option<BookTiles> {
        let w = self.widgets.get(path)?;
        if let Some(single) = self.tile_image(w) {
            return Some(BookTiles::single(single));
        }
        let children = self.image_children.get(path)?;
        let tiles: Vec<BookImage> = children.iter().filter_map(|c| self.tile_image(c)).collect();
        BookTiles::from_tiles(tiles)
    }

    fn cell(&self, group: &str, n: usize) -> Option<BookCell> {
        let base = format!("{PAGE}/SbLine{n:02}{group}");
        let name = |part: &str| format!("{base}/SbLine{n:02}{group}{part}");
        Some(BookCell {
            art: self.tiles(&name("Cell")),
            label: self.rect(&name("Label"))?,
            value: self.rect(&name("ValueWhite"))?,
        })
    }

    fn line(&self, n: usize) -> Option<BookLine> {
        let heading_group = format!("{PAGE}/SbLine{n:02}Heading");
        let heading = self.rect(&format!("{heading_group}/SbLine{n:02}HeadingText"))?;
        Some(BookLine {
            rect: heading,
            rule: self.tiles(&format!("{heading_group}/SbLine{n:02}HeadingRule")),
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
            rule: self.tiles(&format!("{heading}/SbAll{n:02}HeadingRule")),
            heading: self.rect(&format!("{heading}/SbAll{n:02}HeadingText"))?,
            art: self.tiles(&format!("{row}/SbAll{n:02}Cell")),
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
        let mut image_children: HashMap<&str, Vec<&PanelWidget>> = HashMap::new();
        for w in &layout.widgets {
            if w.kind != "ImageWidget" {
                continue;
            }
            let mut ancestor = w.path.as_str();
            while let Some((parent, _)) = ancestor.rsplit_once('/') {
                image_children.entry(parent).or_default().push(w);
                ancestor = parent;
            }
        }
        let reader = Reader {
            ui,
            widgets: layout.widgets.iter().map(|w| (w.path.as_str(), w)).collect(),
            image_children,
            origin,
            scale,
        };
        let lines: Vec<BookLine> = (0..).map_while(|n| reader.line(n)).collect();
        (!lines.is_empty()).then(|| Self { scale, lines, all: reader.all() })
    }
}

fn all_row_y(row: &BookAllRow) -> f32 {
    row.art
        .as_ref()
        .map(|a| a.rect().y)
        .unwrap_or_else(|| if row.text.h > 0. { row.text.y } else { row.heading.y })
}

fn all_list_clip(view: Rect, rows: &[BookAllRow]) -> Rect {
    let top = rows.first().map_or(view.y, |first| {
        let mut t = view.y.min(first.heading.y);
        if let Some(rule) = &first.rule {
            t = t.min(rule.rect().y);
        }
        t
    });
    let bottom = rows.last().map_or(view.bottom(), |last| {
        let mut b = view.bottom().max(last.heading.bottom());
        if let Some(rule) = &last.rule {
            b = b.max(rule.rect().bottom());
        }
        b
    });
    Rect::new(view.x, top, view.w, (bottom - top).max(0.))
}

impl StatBookLayout {
    /// The themed layout over the panel's own folder `tabs`, page `stone` and authored line / row `slots`.
    pub fn authored(panel: Rect, tabs: Vec<Rect>, stone: Rect, line_h: f32, slots: BookSlots) -> Self {
        let mut layout = Self::themed(panel, tabs, stone, line_h);
        layout.body = stone;
        if let Some(all) = &slots.all
            && let (Some(first), Some(last)) = (all.rows.first(), all.rows.last())
        {
            let first_y = all_row_y(first);
            let last_y = all_row_y(last);
            let row_h = all.rows.get(1).map_or_else(
                || first.art.as_ref().map_or(if first.text.h > 0. { first.text.h } else { first.heading.h }, |a| a.rect().h),
                |next| all_row_y(next) - first_y,
            );
            let view = Rect::new(first.heading.x, first_y, first.heading.w, last_y + row_h - first_y);
            let bar = all.track.as_ref().map_or(Rect::new(view.right(), view.y, 0., view.h), |t| Rect::new(t.rect.x, view.y, t.rect.w, view.h));
            let search = all
                .slot
                .as_ref()
                .map(|s| s.rect)
                .or_else(|| (all.input.w > 0. && all.input.h > 0.).then_some(all.input));
            let top = search.map_or(stone.y, |s| s.y);
            layout.list = crate::search_list::ListGeometry {
                rect: Rect::new(stone.x, top, stone.w, (view.bottom() - top).max(0.)),
                search,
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

fn fitted_scale(ui: &Ui<'_>, text: &str, style: &Style, width: f32) -> f32 {
    if text.is_empty() || width <= 0. {
        return 1.;
    }
    let measured = ui.text_width(text, style);
    if measured > width { (width / measured).max(MIN_FIT) } else { 1. }
}

/// `text` in `rect` at its authored size, shrunk to fit the width (not below [`MIN_FIT`]) and clipped to the box.
fn draw_fitted(ui: &mut Ui<'_>, text: &str, style: Style, rect: Rect) {
    if text.is_empty() || rect.w <= 0. || rect.h <= 0. {
        return;
    }
    let factor = fitted_scale(ui, text, &style, rect.w);
    let style = if factor < 1. { Style { size: style.size * factor, ..style } } else { style };
    ui.push_clip(rect);
    ui.text(text, &style, rect);
    ui.pop_clip();
}

fn draw_image(ui: &mut Ui<'_>, image: &BookImage, tint: [f32; 4]) {
    if let Some(sheet) = ui.sheet(&image.sheet) {
        ui.image_in(&sheet, image.frame, image.rect, tint);
    }
}

fn draw_tiles(ui: &mut Ui<'_>, art: &BookTiles, tint: [f32; 4]) {
    for tile in &art.tiles {
        draw_image(ui, tile, tint);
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
        let white = at("Full", "ValueWhite")?;
        let mut values = [white; 10];
        for ((value, name), tone) in values.iter_mut().zip(TONE_NAMES).zip(Tone::ALL) {
            *value = at("Full", &format!("Value{name}")).unwrap_or_else(|| white.color(tone.rgba()));
        }
        Some(Self { heading: at("Heading", "Text")?, label: at("Full", "Label")?, values })
    }
}

fn cell(ui: &mut Ui<'_>, styles: &PageStyles, slot: &BookCell, content: &crate::stat_book::Cell, short_label: bool) {
    if let Some(art) = &slot.art {
        draw_tiles(ui, art, [1.; 4]);
    }
    let tone = Tone::ALL.iter().position(|t| *t == content.tone).unwrap_or(0);
    let label = if short_label { classic_short_label(&content.label) } else { &content.label };
    draw_fitted(ui, label, styles.label, slot.label);
    draw_fitted(ui, &content.value, styles.values[tone], slot.value);
}

fn paint_page(ui: &mut Ui<'_>, layout: &CharacterPanelLayout, slots: &BookSlots, lines: &[crate::stat_book::LineSnapshot]) {
    let Some(styles) = PageStyles::read(layout) else { return };
    for (slot, line) in slots.lines.iter().zip(lines) {
        match &line.line {
            Line::Empty => {}
            Line::Heading(text) => {
                if let Some(rule) = &slot.rule {
                    draw_tiles(ui, rule, [1.; 4]);
                }
                draw_fitted(ui, text, styles.heading, slot.heading);
            }
            Line::Full(content) => cell(ui, &styles, &slot.full, content, false),
            Line::Pair { left, right } => {
                cell(ui, &styles, &slot.left, left, layout.classic);
                if let Some(right) = right {
                    cell(ui, &styles, &slot.right, right, layout.classic);
                }
            }
        }
    }
}

struct AllRowStyles {
    heading: Option<Style>,
    row: Option<(Style, Style, Style)>,
}

impl AllRowStyles {
    fn read(layout: &CharacterPanelLayout) -> Self {
        let at = |part: &str| style_at(layout, &format!("{ALL}/SbAll00Row/SbAll00{part}"));
        Self {
            heading: style_at(layout, &format!("{ALL}/SbAll00Heading/SbAll00HeadingText")),
            row: match (at("Text"), at("Hit"), at("Pre")) {
                (Some(t), Some(h), Some(p)) => Some((t, h, p)),
                _ => None,
            },
        }
    }
}

fn paint_all_row(ui: &mut Ui<'_>, styles: &AllRowStyles, slot: &BookAllRow, row: &AllRowSnapshot) {
    if row.heading {
        if let Some(rule) = &slot.rule {
            draw_tiles(ui, rule, [1.; 4]);
        }
        if let Some(style) = styles.heading {
            draw_fitted(ui, &row.text, style, slot.heading);
        }
        return;
    }
    let area = slot.art.as_ref().map_or(row.rect, BookTiles::rect);
    if let Some(art) = &slot.art {
        draw_tiles(ui, art, [1.; 4]);
    }
    if row.selected {
        ui.fill(area, [0.84, 0.73, 0.48, 0.35]);
    } else if row.hovered {
        ui.fill(area, [1., 1., 1., 0.10]);
    }
    let Some((text, hit, pre)) = styles.row else { return };
    let factor = fitted_scale(ui, &row.text, &text, slot.text.w);
    let scaled = |s: Style| if factor < 1. { Style { size: s.size * factor, ..s } } else { s };
    if !row.text.is_empty() && slot.text.w > 0. && slot.text.h > 0. {
        ui.push_clip(slot.text);
        ui.text(&row.text, &scaled(text), slot.text);
        if row.match_range.is_some() {
            ui.text(row.hit(), &scaled(hit), slot.text);
            ui.text(row.pre(), &scaled(pre), slot.text);
        }
        ui.pop_clip();
    }
    if let Some(go) = &slot.go
        && let Some(sheet) = ui.sheet(&go.sheet)
    {
        let pressed = ui.input.down && go.rect.contains(ui.input.cursor);
        let frame = if pressed && go.frame + 1 < sheet.frames { go.frame + 1 } else { go.frame };
        ui.image_in(&sheet, frame, go.rect, [1.; 4]);
    }
}

fn paint_all(
    ui: &mut Ui<'_>,
    layout: &CharacterPanelLayout,
    book: &StatBookLayout,
    all_slots: &BookAll,
    all: &crate::stat_book::AllStatsSnapshot,
) {
    if let (Some(rect), Some(label)) = (all_slots.label, layout.widget(&format!("{ALL}/SbSearchLabel"))) {
        if let Some(style) = label.style {
            draw_fitted(ui, &ui.assets.text(label.str("text").unwrap_or_default()), style, rect);
        }
    }
    if let Some(slot) = &all_slots.slot {
        draw_image(ui, slot, [1.; 4]);
    }
    let query_style = style_at(layout, &format!("{ALL}/SbPreviewQuery"))
        .or_else(|| style_at(layout, &format!("{ALL}/SbSearchInput")))
        .or_else(|| style_at(layout, &format!("{ALL}/SbAll00Row/SbAll00Text")));
    if let Some(style) = query_style {
        draw_fitted(ui, &all.query, style, all_slots.input);
        if all.search_focused && all_slots.input.w > 0. && all_slots.input.h > 0. {
            let factor = fitted_scale(ui, &all.query, &style, all_slots.input.w);
            let fitted = Style { size: style.size * factor, ..style };
            let caret_x = (all_slots.input.x + ui.text_width(&all.query, &fitted) + 1.)
                .min(all_slots.input.right() - 1.);
            let caret_w = (all_slots.input.h / 12.).round().max(1.);
            let inset = (all_slots.input.h * 0.15).round();
            let caret = Rect::new(caret_x, all_slots.input.y + inset, caret_w, (all_slots.input.h - 2. * inset).max(1.));
            ui.fill(caret, fitted.color);
        }
    }
    if let Some(style) = style_at(layout, &format!("{ALL}/SbSearchCount")) {
        draw_fitted(ui, &all.count_text(), style, all_slots.count);
    }
    let row_styles = AllRowStyles::read(layout);
    ui.push_clip(all_list_clip(book.list.view, &all_slots.rows));
    for row in &all.rows {
        let idx = row.slot as usize;
        if let Some(slot) = all_slots.rows.get(idx) {
            paint_all_row(ui, &row_styles, slot, row);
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
            let values = |g: &str, x: i32, w: i32| -> Vec<Value> {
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

    #[test]
    fn classic_multitile_cells_variable_dc6_rgb_tones_and_all_stats_paint_cleanly() {
        use crate::assets::{Sheet, UiMode};
        use crate::dc6_sheet::{BgrPalette, decode_dc6_sheet, encode_dc6_for_test};
        use crate::draw::Tex;
        use crate::stat_book::{AllRowSnapshot, AllStatsSnapshot};

        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let classic = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);
        let mut pal_bytes = vec![0u8; 768];
        pal_bytes[3..6].copy_from_slice(&[200, 180, 160]);
        let pal = BgrPalette::parse(&pal_bytes).unwrap();
        let make_dc6 = |name: &str, specs: &[(u32, u32)]| -> Sheet {
            let bufs: Vec<Vec<u8>> = specs.iter().map(|&(w, h)| vec![1u8; (w * h) as usize]).collect();
            let frames: Vec<(u32, u32, &[u8])> = specs.iter().zip(&bufs).map(|(&(w, h), b)| (w, h, b.as_slice())).collect();
            decode_dc6_sheet(name, &encode_dc6_for_test(&frames), &pal).unwrap()
        };
        assets.insert_sheet_for(
            classic,
            "PANEL\\StatBook\\Cells",
            make_dc6("cells", &[(190, 13), (118, 13), (104, 13), (50, 13), (256, 13), (52, 13), (164, 13), (154, 13)]),
        );
        assets.insert_sheet_for(classic, "PANEL\\StatBook\\Go", make_dc6("go", &[(13, 13), (13, 13)]));

        let rgb = |r: u8, g: u8, b: u8| json!({"r": r, "g": g, "b": b, "a": 255});
        let tone_rgbs: [(&str, [u8; 3]); 10] = [
            ("White", [255, 255, 255]),
            ("Grey", [215, 215, 215]),
            ("Red", [255, 80, 80]),
            ("Blue", [130, 140, 255]),
            ("Yellow", [255, 255, 100]),
            ("Purple", [60, 220, 60]),
            ("Magic", [255, 168, 0]),
            ("Gold", [199, 179, 119]),
            ("ItemBlue", [120, 120, 255]),
            ("Green", [0, 252, 0]),
        ];
        let ctext = |name: &str, r: Value, ft: &str, col: Value, align: &str| {
            json!({"type": "TextBoxWidget", "name": name, "fields": {"rect": r, "text": "", "fontType": ft, "style": {"fontColor": col, "alignment": {"h": align, "v": "center"}}}})
        };
        let cimg = |name: &str, x: i32, y: i32, sheet: &str, frame: i32| {
            json!({"type": "ImageWidget", "name": name, "fields": {"rect": {"x": x, "y": y}, "filename": sheet, "frame": frame, "visible": false}})
        };

        let mut lines = Vec::new();
        for n in 0..2 {
            let y = 77 + 14 * n;
            let name = |g: &str, p: &str| format!("SbLine{n:02}{g}{p}");
            let make_values = |g: &str, x: i32, w: i32| -> Vec<Value> {
                tone_rgbs
                    .iter()
                    .map(|(t, [r, gv, b])| ctext(&name(g, &format!("Value{t}")), rect(x, 0, w, 13), "6pt", rgb(*r, *gv, *b), "right"))
                    .collect()
            };
            lines.push(group(&name("Heading", ""), [6, y], vec![
                group(&name("Heading", "Rule"), [0, 1], vec![
                    cimg(&name("Heading", "RuleA"), 0, 0, "PANEL\\StatBook\\Cells", 7),
                    cimg(&name("Heading", "RuleB"), 154, 0, "PANEL\\StatBook\\Cells", 7),
                ]),
                ctext(&name("Heading", "Text"), rect(0, -1, 308, 13), "8pt", rgb(199, 179, 119), "center"),
            ]));
            let mut full = vec![
                group(&name("Full", "Cell"), [0, 0], vec![
                    cimg(&name("Full", "CellL"), 0, 0, "PANEL\\StatBook\\Cells", 0),
                    cimg(&name("Full", "CellV"), 190, 0, "PANEL\\StatBook\\Cells", 1),
                ]),
                ctext(&name("Full", "Label"), rect(3, 0, 186, 13), "6pt", rgb(255, 255, 255), "left"),
            ];
            full.extend(make_values("Full", 194, 110));
            lines.push(group(&name("Full", ""), [6, y], full));
            for (g, gx) in [("Left", 6), ("Right", 160)] {
                let mut half = vec![
                    group(&name(g, "Cell"), [0, 0], vec![
                        cimg(&name(g, "CellL"), 0, 0, "PANEL\\StatBook\\Cells", 2),
                        cimg(&name(g, "CellV"), 104, 0, "PANEL\\StatBook\\Cells", 3),
                    ]),
                    ctext(&name(g, "Label"), rect(3, 0, 100, 13), "6pt", rgb(255, 255, 255), "left"),
                ];
                half.extend(make_values(g, 108, 42));
                lines.push(group(&name(g, ""), [gx, y], half));
            }
        }
        let mut all = vec![
            json!({"type": "TextBoxWidget", "name": "SbSearchLabel", "fields": {"rect": rect(102, 77, 44, 13), "text": "SEARCH", "fontType": "6pt", "style": {"fontColor": rgb(199, 179, 119), "alignment": {"h": "right", "v": "center"}}}}),
            cimg("SbSearchSlot", 150, 77, "PANEL\\StatBook\\Cells", 6),
            json!({"type": "InputTextBoxWidget", "name": "SbSearchInput", "fields": {"rect": rect(153, 78, 158, 11), "fontType": "6pt"}}),
            ctext("SbSearchCount", rect(8, 77, 92, 13), "6pt", rgb(173, 168, 148), "left"),
            ctext("SbPreviewQuery", rect(154, 77, 156, 13), "6pt", rgb(255, 255, 255), "left"),
        ];
        for n in 0..2 {
            let y = 93 + 14 * n;
            let name = |p: &str| format!("SbAll{n:02}{p}");
            all.push(group(&name("Heading"), [6, y], vec![
                group(&name("HeadingRule"), [0, 1], vec![
                    cimg(&name("HeadingRuleA"), 0, 0, "PANEL\\StatBook\\Cells", 7),
                    cimg(&name("HeadingRuleB"), 154, 0, "PANEL\\StatBook\\Cells", 7),
                ]),
                ctext(&name("HeadingText"), rect(0, -1, 308, 13), "8pt", rgb(199, 179, 119), "center"),
            ]));
            all.push(group(&name("Row"), [6, y], vec![
                group(&name("Cell"), [0, 0], vec![
                    cimg(&name("CellA"), 0, 0, "PANEL\\StatBook\\Cells", 4),
                    cimg(&name("CellB"), 256, 0, "PANEL\\StatBook\\Cells", 5),
                ]),
                ctext(&name("Text"), rect(4, 0, 285, 13), "6pt", rgb(255, 255, 255), "left"),
                ctext(&name("Hit"), rect(4, 0, 285, 13), "6pt", rgb(255, 168, 0), "left"),
                ctext(&name("Pre"), rect(4, 0, 285, 13), "6pt", rgb(255, 255, 255), "left"),
                json!({"type": "ButtonWidget", "name": name("Go"), "fields": {"rect": {"x": 293, "y": 0}, "filename": "PANEL\\StatBook\\Go", "normalFrame": 0, "pressedFrame": 1, "visible": false}}),
            ]));
        }
        let tree = json!({
            "type": "CharacterStatsPanel",
            "fields": {"anchor": {"x": 0.5, "y": 0.5}, "rect": rect(-320, -240, 320, 432)},
            "children": [group("StatBookPage", [0, 0], lines), group("StatBookAll", [0, 0], all)]
        });
        let l = CharacterPanelLayout::from_tree_for(&tree, assets.profile_for(classic), classic).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let (mut state, input) = (UiState::default(), Input::default());
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(classic);
        let transform = super::super::CharacterPanel::transform(&ui, &l);
        let s = transform.scale();
        let slots = BookSlots::read(&ui, &l, transform.origin, s).expect("classic book slots");
        let near = |a: f32, b: f32| assert!((a - b).abs() < 0.05, "{a} vs {b}");
        near(slots.lines[0].rule.as_ref().unwrap().rect().w, 308. * s);
        assert_eq!(slots.lines[0].rule.as_ref().unwrap().tiles.len(), 2);
        near(slots.lines[0].full.art.as_ref().unwrap().rect().w, 308. * s);
        assert_eq!(slots.lines[0].full.art.as_ref().unwrap().tiles.len(), 2);
        near(slots.lines[0].left.art.as_ref().unwrap().rect().w, 154. * s);
        let all_slots = slots.all.as_ref().unwrap();
        near(all_slots.slot.as_ref().unwrap().rect.w, 164. * s);
        near(all_slots.rows[0].art.as_ref().unwrap().rect().w, 308. * s);
        assert_eq!(all_slots.rows[0].art.as_ref().unwrap().tiles.len(), 2);
        near(all_slots.rows[0].go.as_ref().unwrap().rect.w, 13. * s);

        let stone = transform.rect(crate::jsonc::LRect { x: 0., y: 69., w: 320., h: 363. });
        let panel = transform.rect(crate::jsonc::LRect { x: 0., y: 0., w: 320., h: 432. });
        let book = StatBookLayout::authored(panel, vec![Rect::new(0., 0., 10., 10.)], stone, 14. * s, slots.clone());
        assert_eq!(book.list.search, Some(all_slots.slot.as_ref().unwrap().rect));
        near(book.list.rect.bottom(), book.list.view.bottom());

        let page = PageSnapshot {
            id: "offense".into(),
            title: "Offense".into(),
            lines: vec![
                LineSnapshot { rect: slots.lines[0].rect, line: Line::Heading("Damage".into()) },
                LineSnapshot { rect: slots.lines[1].rect, line: Line::Full(Cell { label: "Fire".into(), value: "+25%".into(), tone: Tone::Magic }) },
            ],
            first: 0,
            total: 2,
            more_below: false,
        };
        assert!(paint(&mut ui, &l, &book, &StatBookSnapshot { tabs: vec![], body: BodySnapshot::Page(page) }));
        let cell_quads = ui.list.quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(sh) if sh.name == "cells")).count();
        assert_eq!(cell_quads, 4, "2 rule tiles + 2 full cell tiles drawn");
        let magic_rgb = [1., 168. / 255., 0., 1.];
        assert!(
            ui.list.quads.iter().any(|q| matches!(q.tex, Tex::Glyphs) && (q.tint[1] - magic_rgb[1]).abs() < 0.01 && q.tint[2] == 0.),
            "explicit RGB tone color applied to value glyphs"
        );

        let mut all_ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(classic);
        let all_snap = AllStatsSnapshot {
            query: "fire".into(),
            search_rect: book.list.search,
            search_focused: true,
            rows: vec![
                AllRowSnapshot { index: 0, slot: 0, rect: book.list.slot_rect(0), heading: true, text: "Offense".into(), stat: 0, match_range: None, hovered: false, selected: false },
                AllRowSnapshot { index: 1, slot: 1, rect: book.list.slot_rect(1), heading: false, text: "Adds 1-5 Fire Damage".into(), stat: 48, match_range: Some((9, 4)), hovered: false, selected: true },
            ],
            shown_rows: 1,
            total_rows: 4,
            first_visible: 0,
            scroll_thumb: None,
        };
        assert!(paint(&mut all_ui, &l, &book, &StatBookSnapshot { tabs: vec![], body: BodySnapshot::AllStats(all_snap) }));
        let all_cell_quads = all_ui.list.quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(sh) if sh.name == "cells")).count();
        let go_quads = all_ui.list.quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(sh) if sh.name == "go")).count();
        assert_eq!(all_cell_quads, 5, "search slot (1) + heading rule (2) + row cell (2)");
        assert_eq!(go_quads, 1, "All Stats Go arrow drawn");
    }

    #[test]
    fn classic_all_stats_view_aligns_with_row_cells_and_unclips_last_heading_rule() {
        use crate::assets::{Sheet, UiMode};
        use crate::dc6_sheet::{BgrPalette, decode_dc6_sheet, encode_dc6_for_test};
        use crate::draw::Tex;
        use crate::stat_book::{AllRowSnapshot, AllStatsSnapshot};

        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let classic = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);
        let mut pal_bytes = vec![0u8; 768];
        pal_bytes[3..6].copy_from_slice(&[200, 180, 160]);
        let pal = BgrPalette::parse(&pal_bytes).unwrap();
        let make_dc6 = |name: &str, specs: &[(u32, u32)]| -> Sheet {
            let bufs: Vec<Vec<u8>> = specs.iter().map(|&(w, h)| vec![1u8; (w * h) as usize]).collect();
            let frames: Vec<(u32, u32, &[u8])> = specs.iter().zip(&bufs).map(|(&(w, h), b)| (w, h, b.as_slice())).collect();
            decode_dc6_sheet(name, &encode_dc6_for_test(&frames), &pal).unwrap()
        };
        assets.insert_sheet_for(
            classic,
            "PANEL\\StatBook\\Cells",
            make_dc6("cells21", &[(190, 13), (118, 13), (104, 13), (50, 13), (256, 13), (52, 13), (164, 13), (154, 13)]),
        );
        assets.insert_sheet_for(classic, "PANEL\\StatBook\\Go", make_dc6("go21", &[(13, 13), (13, 13)]));

        let rgb = |r: u8, g: u8, b: u8| json!({"r": r, "g": g, "b": b, "a": 255});
        let ctext = |name: &str, r: Value, ft: &str, col: Value, align: &str| {
            json!({"type": "TextBoxWidget", "name": name, "fields": {"rect": r, "text": "", "fontType": ft, "style": {"fontColor": col, "alignment": {"h": align, "v": "center"}}}})
        };
        let cimg = |name: &str, x: i32, y: i32, sheet: &str, frame: i32| {
            json!({"type": "ImageWidget", "name": name, "fields": {"rect": {"x": x, "y": y}, "filename": sheet, "frame": frame, "visible": false}})
        };

        let make_values = |g: &str, x: i32, w: i32| -> Vec<Value> {
            TONE_NAMES.iter().map(|t| ctext(&format!("SbLine00{g}Value{t}"), rect(x, 0, w, 13), "6pt", rgb(255, 255, 255), "right")).collect()
        };
        let mut full0 = vec![ctext("SbLine00FullLabel", rect(3, 0, 186, 13), "6pt", rgb(255, 255, 255), "left")];
        full0.extend(make_values("Full", 194, 110));
        let mut left0 = vec![ctext("SbLine00LeftLabel", rect(3, 0, 100, 13), "6pt", rgb(255, 255, 255), "left")];
        left0.extend(make_values("Left", 108, 42));
        let mut right0 = vec![ctext("SbLine00RightLabel", rect(3, 0, 100, 13), "6pt", rgb(255, 255, 255), "left")];
        right0.extend(make_values("Right", 108, 42));
        let lines = vec![
            group("SbLine00Heading", [6, 77], vec![ctext("SbLine00HeadingText", rect(0, -1, 308, 13), "8pt", rgb(199, 179, 119), "center")]),
            group("SbLine00Full", [6, 77], full0),
            group("SbLine00Left", [6, 77], left0),
            group("SbLine00Right", [160, 77], right0),
        ];

        let mut all = vec![
            cimg("SbSearchSlot", 150, 77, "PANEL\\StatBook\\Cells", 6),
            json!({"type": "InputTextBoxWidget", "name": "SbSearchInput", "fields": {"rect": rect(153, 78, 158, 11), "fontType": "6pt"}}),
            ctext("SbSearchCount", rect(8, 77, 92, 13), "6pt", rgb(173, 168, 148), "left"),
        ];
        for n in 0..21 {
            let y = 93 + 14 * n;
            let name = |p: &str| format!("SbAll{n:02}{p}");
            all.push(group(&name("Heading"), [6, y], vec![
                group(&name("HeadingRule"), [0, 1], vec![
                    cimg(&name("HeadingRuleA"), 0, 0, "PANEL\\StatBook\\Cells", 7),
                    cimg(&name("HeadingRuleB"), 154, 0, "PANEL\\StatBook\\Cells", 7),
                ]),
                ctext(&name("HeadingText"), rect(0, -1, 308, 13), "8pt", rgb(199, 179, 119), "center"),
            ]));
            all.push(group(&name("Row"), [6, y], vec![
                group(&name("Cell"), [0, 0], vec![
                    cimg(&name("CellA"), 0, 0, "PANEL\\StatBook\\Cells", 4),
                    cimg(&name("CellB"), 256, 0, "PANEL\\StatBook\\Cells", 5),
                ]),
                ctext(&name("Text"), rect(4, 0, 285, 13), "6pt", rgb(255, 255, 255), "left"),
                ctext(&name("Hit"), rect(4, 0, 285, 13), "6pt", rgb(255, 168, 0), "left"),
                ctext(&name("Pre"), rect(4, 0, 285, 13), "6pt", rgb(255, 255, 255), "left"),
                json!({"type": "ButtonWidget", "name": name("Go"), "fields": {"rect": {"x": 293, "y": 0}, "filename": "PANEL\\StatBook\\Go", "normalFrame": 0, "pressedFrame": 1, "visible": false}}),
            ]));
        }
        let tree = json!({
            "type": "CharacterStatsPanel",
            "fields": {"anchor": {"x": 0.5, "y": 0.5}, "rect": rect(-320, -240, 320, 432)},
            "children": [group("StatBookPage", [0, 0], lines), group("StatBookAll", [0, 0], all)]
        });
        let full_layout = CharacterPanelLayout::from_tree_for(&tree, assets.profile_for(classic), classic).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let (mut state, input) = (UiState::default(), Input::default());
        let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(classic);
        let transform = super::super::CharacterPanel::transform(&ui, &full_layout);
        let s = transform.scale();
        let slots = BookSlots::read(&ui, &full_layout, transform.origin, s).expect("21 classic all rows");
        let all_slots = slots.all.as_ref().unwrap();
        assert_eq!(all_slots.rows.len(), 21);

        let stone = transform.rect(crate::jsonc::LRect { x: 0., y: 69., w: 320., h: 363. });
        let panel = transform.rect(crate::jsonc::LRect { x: 0., y: 0., w: 320., h: 432. });
        let book = StatBookLayout::authored(panel, vec![Rect::new(0., 0., 10., 10.)], stone, 14. * s, slots.clone());

        let row0_cell = all_slots.rows[0].art.as_ref().unwrap().rect();
        assert!((book.list.view.y - row0_cell.y).abs() < 0.01, "view.y aligns with SbAll00Cell, not SbAll00HeadingText");
        assert!(all_slots.rows[0].heading.y < book.list.view.y);

        let x_mid = row0_cell.x + row0_cell.w * 0.5;
        assert_eq!(book.list.slot_at([x_mid, row0_cell.bottom() - 0.1]), Some(0), "bottom pixel of row 0 hits slot 0");
        let row20_cell = all_slots.rows[20].art.as_ref().unwrap().rect();
        assert_eq!(book.list.slot_at([x_mid, row20_cell.bottom() - 0.1]), Some(20), "bottom pixel of row 20 hits slot 20");

        let row20_rule = all_slots.rows[20].rule.as_ref().unwrap().rect();
        let clip = all_list_clip(book.list.view, &all_slots.rows);
        assert!(clip.y <= all_slots.rows[0].heading.y + 0.01 && clip.bottom() >= row20_rule.bottom() - 0.01);

        // Strip ImageWidgets from a clone to prove paint draws multi-tile art purely from BookSlots without rescanning.
        let mut style_only = full_layout.clone();
        style_only.widgets.retain(|w| w.kind != "ImageWidget");
        let mut all_ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(classic);
        let all_snap = AllStatsSnapshot {
            query: String::new(),
            search_rect: book.list.search,
            search_focused: false,
            rows: vec![
                AllRowSnapshot { index: 0, slot: 0, rect: book.list.slot_rect(0), heading: false, text: "Row 0".into(), stat: 1, match_range: None, hovered: false, selected: false },
                AllRowSnapshot { index: 20, slot: 20, rect: book.list.slot_rect(20), heading: true, text: "Bottom Heading".into(), stat: 0, match_range: None, hovered: false, selected: false },
            ],
            shown_rows: 1,
            total_rows: 21,
            first_visible: 0,
            scroll_thumb: None,
        };
        assert!(paint(&mut all_ui, &style_only, &book, &StatBookSnapshot { tabs: vec![], body: BodySnapshot::AllStats(all_snap) }));
        let rule_quads: Vec<_> = all_ui
            .list
            .quads
            .iter()
            .filter(|q| matches!(&q.tex, Tex::Sheet(sh) if sh.name == "cells21") && (q.dst[1] - row20_rule.y).abs() < 0.05)
            .collect();
        assert_eq!(rule_quads.len(), 2, "both SbAll20HeadingRule tiles draw directly from BookSlots");
        for q in rule_quads {
            assert!((q.dst[1] + q.dst[3] - row20_rule.bottom()).abs() < 0.05, "SbAll20 heading rule bottom is not clipped");
        }
    }
}
