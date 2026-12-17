//! Generic mod HUD overlay: retained layers (layout-unit geometry x [`Ui::scale`]) and rising floats drawn through [`Ui`].
use crate::assets::{Face, SheetRef};
use crate::draw::Rect;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::Ui;
use d2_mod::ui_abi::{
    Anchor, AnchoredPos, FloatAnchor, FloatText, HudCommand, IconSlot, StripFill, TextAlign, UnitBarMode, UnitBarRule, MAX_FLOATS,
};
use std::collections::VecDeque;

/// Gap between icon strip cells (layout units).
pub const ICON_GAP: f32 = 4.;
/// Cell edge of an icon strip none of whose sprites resolves (layout units).
pub const ICON_DEFAULT: f32 = 48.;
/// Fraction of a float's lifetime at full opacity; the alpha then falls linearly to zero at the end.
pub const FLOAT_FADE_START: f32 = 0.5;
/// Highest unit rarity index that has a colour in [`UnitBarRule::colours`].
pub const MAX_RARITY: u8 = 5;

const HUD_FACE: Face = Face::BlizzardGlobal;
const COUNTDOWN_PT: f32 = 26.;
const VALUE_PT: f32 = 22.;
const SHADOW: ([f32; 4], [f32; 2]) = ([0., 0., 0., 200. / 255.], [3., 3.]);
const BAR_BACK: [f32; 4] = [0., 0., 0., 0.65];
const BAR_EDGE: [f32; 4] = [0., 0., 0., 0.9];

/// ABI colour `0xRRGGBBAA` as straight-alpha floats.
pub fn colour(rgba: u32) -> [f32; 4] {
    let [r, g, b, a] = rgba.to_be_bytes();
    [r, g, b, a].map(|c| f32::from(c) / 255.)
}

/// Screen bounds plus the panel rectangles (output pixels) the named anchors resolve against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnchorRects {
    pub screen: Rect,
    pub automap_info: Option<Rect>,
    pub inventory: Option<Rect>,
    pub stash: Option<Rect>,
    pub vendor: Option<Rect>,
    pub character: Option<Rect>,
    pub belt: Option<Rect>,
}

impl AnchorRects {
    pub fn new(screen: Rect) -> Self {
        Self { screen, automap_info: None, inventory: None, stash: None, vendor: None, character: None, belt: None }
    }

    /// The whole output of `ui` and no panel open.
    pub fn for_ui(ui: &Ui<'_>) -> Self {
        Self::new(Rect::new(0., 0., ui.w, ui.h))
    }

    /// Sets the rectangle of a named panel anchor; the nine screen anchors come from `screen` and ignore this call.
    pub fn with_panel(mut self, anchor: Anchor, rect: Rect) -> Self {
        match anchor {
            Anchor::AutomapInfo => self.automap_info = Some(rect),
            Anchor::Inventory => self.inventory = Some(rect),
            Anchor::Stash => self.stash = Some(rect),
            Anchor::Vendor => self.vendor = Some(rect),
            Anchor::Character => self.character = Some(rect),
            Anchor::Belt => self.belt = Some(rect),
            _ => {}
        }
        self
    }

    /// The anchor point in pixels: a screen point, or the top-left corner of a named panel; None while that panel is closed.
    pub fn point(&self, anchor: Anchor) -> Option<[f32; 2]> {
        let s = self.screen;
        let (cx, cy) = (s.x + s.w * 0.5, s.y + s.h * 0.5);
        let panel = |r: Option<Rect>| r.map(|r| [r.x, r.y]);
        Some(match anchor {
            Anchor::TopLeft => [s.x, s.y],
            Anchor::TopCenter => [cx, s.y],
            Anchor::TopRight => [s.right(), s.y],
            Anchor::MiddleLeft => [s.x, cy],
            Anchor::Center => [cx, cy],
            Anchor::MiddleRight => [s.right(), cy],
            Anchor::BottomLeft => [s.x, s.bottom()],
            Anchor::BottomCenter => [cx, s.bottom()],
            Anchor::BottomRight => [s.right(), s.bottom()],
            Anchor::AutomapInfo => return panel(self.automap_info),
            Anchor::Inventory => return panel(self.inventory),
            Anchor::Stash => return panel(self.stash),
            Anchor::Vendor => return panel(self.vendor),
            Anchor::Character => return panel(self.character),
            Anchor::Belt => return panel(self.belt),
        })
    }

    /// The anchor point plus the offset in layout units times `scale`; None while a named panel is closed.
    pub fn resolve(&self, pos: &AnchoredPos, scale: f32) -> Option<[f32; 2]> {
        self.point(pos.anchor).map(|p| [p[0] + pos.dx * scale, p[1] + pos.dy * scale])
    }
}

/// One unit as the caller projected it this frame: screen position in output pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitScreenInfo {
    pub unit_id: u32,
    pub x: f32,
    pub y: f32,
    pub life_frac: f32,
    /// Index into [`UnitBarRule::colours`] and bit of its `rarity_mask`.
    pub rarity: u8,
    pub hovered: bool,
}

/// One retained layer of one plugin; drawn in ascending `z`, ties by plugin id then layer id.
#[derive(Clone, Debug, PartialEq)]
pub struct HudLayer {
    pub plugin_id: String,
    pub layer_id: String,
    pub z: i32,
    pub commands: Vec<HudCommand>,
}

impl HudLayer {
    pub fn new(plugin_id: impl Into<String>, layer_id: impl Into<String>, z: i32, commands: Vec<HudCommand>) -> Self {
        Self { plugin_id: plugin_id.into(), layer_id: layer_id.into(), z, commands }
    }
}

/// Draws `layers` back to front; a command anchored to a closed panel is skipped, and floats are the pool's ([`FloatTextPool`]).
pub fn draw_layers(ui: &mut Ui<'_>, layers: &[HudLayer], anchors: &AnchorRects, units: &[UnitScreenInfo], now_ms: u64) {
    let mut order: Vec<&HudLayer> = layers.iter().collect();
    order.sort_by(|a, b| (a.z, &a.plugin_id, &a.layer_id).cmp(&(b.z, &b.plugin_id, &b.layer_id)));
    for layer in order {
        for command in &layer.commands {
            draw_command(ui, command, anchors, units, now_ms);
        }
    }
}

fn draw_command(ui: &mut Ui<'_>, command: &HudCommand, anchors: &AnchorRects, units: &[UnitScreenInfo], now_ms: u64) {
    let at = |ui: &Ui<'_>, pos: &AnchoredPos| anchors.resolve(pos, ui.scale);
    match command {
        HudCommand::Rect { pos, w, h, fill, border, border_width } => {
            if let Some(at) = at(ui, pos) {
                draw_rect(ui, at, [*w, *h], *fill, *border, *border_width);
            }
        }
        HudCommand::Text { pos, text, rgba, pt, align } => {
            if let Some(at) = at(ui, pos) {
                let h = match align {
                    TextAlign::Left => HAlign::Left,
                    TextAlign::Center => HAlign::Center,
                    TextAlign::Right => HAlign::Right,
                };
                draw_text(ui, text, hud_style(*pt, colour(*rgba), h, VAlign::Top), at);
            }
        }
        HudCommand::Sprite { pos, sheet, frame, tint, w, h } => {
            if let Some(at) = at(ui, pos) {
                draw_sprite(ui, sheet, *frame, colour(*tint), at, [*w, *h]);
            }
        }
        HudCommand::Bar { pos, w, h, fraction, fg, bg, border } => {
            if let Some(at) = at(ui, pos) {
                let r = Rect::new(at[0], at[1], ui.px(*w), ui.px(*h));
                draw_bar(ui, r, *fraction, [colour(*fg), colour(*bg), colour(*border)]);
            }
        }
        HudCommand::IconStrip { pos, cols, rows, fill, slots } => {
            if let Some(at) = at(ui, pos) {
                draw_icon_strip(ui, at, [*cols, *rows], *fill, slots, now_ms);
            }
        }
        HudCommand::UnitBarRule(rule) => draw_unit_bars(ui, rule, units),
        HudCommand::FloatText(_) => {}
    }
}

fn hud_style(pt: f32, colour: [f32; 4], h: HAlign, v: VAlign) -> Style {
    Style { shadow: Some(SHADOW), ..Style::new(HUD_FACE, pt, colour).align(h, v) }
}

/// Draws one line with its alignment point at `at` (the style's alignment picks which side of the point the text sits).
fn draw_text(ui: &mut Ui<'_>, text: &str, style: Style, at: [f32; 2]) {
    if !text.is_empty() && style.size > 0. && style.color[3] > 0. {
        ui.text(text, &style, Rect::new(at[0], at[1], 0., 0.));
    }
}

fn outline(ui: &mut Ui<'_>, r: Rect, thickness: f32, rgba: [f32; 4]) {
    let t = thickness.min(r.w * 0.5).min(r.h * 0.5);
    ui.fill(Rect::new(r.x, r.y, r.w, t), rgba);
    ui.fill(Rect::new(r.x, r.bottom() - t, r.w, t), rgba);
    ui.fill(Rect::new(r.x, r.y + t, t, r.h - 2. * t), rgba);
    ui.fill(Rect::new(r.right() - t, r.y + t, t, r.h - 2. * t), rgba);
}

fn draw_rect(ui: &mut Ui<'_>, at: [f32; 2], size: [f32; 2], fill: u32, border: u32, border_width: f32) {
    let r = Rect::new(at[0], at[1], ui.px(size[0]), ui.px(size[1]));
    if r.w <= 0. || r.h <= 0. {
        return;
    }
    ui.fill(r, colour(fill));
    if border_width > 0. && colour(border)[3] > 0. {
        let t = ui.px(border_width).max(1.);
        outline(ui, r, t, colour(border));
    }
}

fn draw_bar(ui: &mut Ui<'_>, r: Rect, fraction: f32, [fg, bg, border]: [[f32; 4]; 3]) {
    if r.w <= 0. || r.h <= 0. {
        return;
    }
    ui.fill(r, bg);
    let fraction = if fraction.is_finite() { fraction.clamp(0., 1.) } else { 0. };
    ui.fill(Rect::new(r.x, r.y, r.w * fraction, r.h), fg);
    if border[3] > 0. {
        let t = ui.px(1.).max(1.);
        outline(ui, r, t, border);
    }
}

/// A `w` or `h` of zero or less draws the frame at its native size.
fn draw_sprite(ui: &mut Ui<'_>, sheet: &str, frame: u32, tint: [f32; 4], at: [f32; 2], size: [f32; 2]) {
    let Some(s) = ui.sheet(sheet) else { return };
    let native = [ui.px(s.frame_w as f32), ui.px(s.h as f32)];
    let dst = Rect::new(at[0], at[1], if size[0] > 0. { ui.px(size[0]) } else { native[0] }, if size[1] > 0. { ui.px(size[1]) } else { native[1] });
    ui.image_in(&s, frame, dst, tint);
}

/// Column and row of slot `i` in a `cols` x `rows` strip.
pub fn strip_cell(i: usize, [cols, rows]: [u16; 2], fill: StripFill) -> [usize; 2] {
    let (cols, rows) = (usize::from(cols).max(1), usize::from(rows).max(1));
    match fill {
        StripFill::RowMajor => [i % cols, i / cols],
        StripFill::ColMajor => [i / rows, i % rows],
    }
}

/// `5s` below a minute, `m:ss` below an hour, `h:mm:ss` above; whole seconds rounded up so a running timer never shows `0s`.
pub fn format_countdown(remaining_ms: u64) -> String {
    let secs = remaining_ms.div_ceil(1000);
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}:{:02}", secs / 60, secs % 60),
        _ => format!("{}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60),
    }
}

/// Cells are as large as the biggest slot sprite (or [`ICON_DEFAULT`]); an expired slot leaves its cell empty.
fn draw_icon_strip(ui: &mut Ui<'_>, at: [f32; 2], grid: [u16; 2], fill: StripFill, slots: &[IconSlot], now_ms: u64) {
    if grid[0] == 0 || grid[1] == 0 {
        return;
    }
    let sheets: Vec<Option<SheetRef>> = slots.iter().map(|s| ui.sheet(&s.sprite)).collect();
    let native = |ui: &Ui<'_>, s: &SheetRef| [ui.px(s.frame_w as f32), ui.px(s.h as f32)];
    let cell = sheets.iter().flatten().map(|s| native(ui, s)).reduce(|a, b| [a[0].max(b[0]), a[1].max(b[1])]).unwrap_or([ui.px(ICON_DEFAULT); 2]);
    let gap = ui.px(ICON_GAP);
    let capacity = usize::from(grid[0]) * usize::from(grid[1]);
    for (i, (slot, sheet)) in slots.iter().zip(&sheets).enumerate().take(capacity) {
        let remaining = slot.expires_at_ms.map(|end| end.saturating_sub(now_ms));
        if remaining == Some(0) {
            continue;
        }
        let [col, row] = strip_cell(i, grid, fill);
        let r = Rect::new(at[0] + col as f32 * (cell[0] + gap), at[1] + row as f32 * (cell[1] + gap), cell[0], cell[1]);
        if let Some(s) = sheet {
            let n = native(ui, s);
            ui.image_in(s, 0, Rect::new(r.x + (r.w - n[0]) * 0.5, r.y + (r.h - n[1]) * 0.5, n[0], n[1]), [1.; 4]);
        }
        if let Some(ms) = remaining {
            draw_text(ui, &format_countdown(ms), hud_style(COUNTDOWN_PT, [1.; 4], HAlign::Center, VAlign::Bottom), [r.x + r.w * 0.5, r.bottom()]);
        }
        if let Some(value) = &slot.value {
            draw_text(ui, value, hud_style(VALUE_PT, [1.; 4], HAlign::Right, VAlign::Top), [r.right(), r.y]);
        }
    }
}

/// Whether `rule` draws a bar over `unit`: alive, a rarity with a colour in the mask, and the mode's condition.
pub fn unit_bar_shows(rule: &UnitBarRule, unit: &UnitScreenInfo) -> bool {
    let alive = unit.life_frac > 0.;
    let rarity_on = unit.rarity <= MAX_RARITY && rule.rarity_mask & (1 << unit.rarity) != 0;
    alive
        && rarity_on
        && match rule.mode {
            UnitBarMode::Damaged => unit.life_frac < 1.,
            UnitBarMode::Hovered => unit.hovered,
            UnitBarMode::Always => true,
        }
}

/// The bar is centred on the unit's x and its bottom edge sits `up` above the unit's y.
fn draw_unit_bars(ui: &mut Ui<'_>, rule: &UnitBarRule, units: &[UnitScreenInfo]) {
    let (w, h, up) = (ui.px(rule.w), ui.px(rule.h), ui.px(rule.up));
    if w <= 0. || h <= 0. {
        return;
    }
    for unit in units.iter().filter(|u| unit_bar_shows(rule, u)) {
        let fg = colour(rule.colours[usize::from(unit.rarity)]);
        draw_bar(ui, Rect::new(unit.x - w * 0.5, unit.y - up - h, w, h), unit.life_frac, [fg, BAR_BACK, BAR_EDGE]);
    }
}

/// Rise fraction (0..1) and opacity factor of a float `age_ms` into its life; None once it has expired.
pub fn float_phase(age_ms: u64, ttl_ms: u32) -> Option<(f32, f32)> {
    if age_ms >= u64::from(ttl_ms) {
        return None;
    }
    let t = age_ms as f32 / ttl_ms as f32;
    let alpha = if t <= FLOAT_FADE_START { 1. } else { (1. - t) / (1. - FLOAT_FADE_START) };
    Some((t, alpha))
}

struct LiveFloat {
    float: FloatText,
    born_ms: u64,
}

/// Rising floats spawned by mods: at most [`MAX_FLOATS`] live at once, the oldest evicted first.
#[derive(Default)]
pub struct FloatTextPool {
    live: VecDeque<LiveFloat>,
}

impl FloatTextPool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.live.len()
    }

    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    pub fn clear(&mut self) {
        self.live.clear();
    }

    pub fn spawn(&mut self, float: FloatText, now_ms: u64) {
        while self.live.len() >= MAX_FLOATS {
            self.live.pop_front();
        }
        self.live.push_back(LiveFloat { float, born_ms: now_ms });
    }

    pub fn spawn_batch(&mut self, floats: impl IntoIterator<Item = FloatText>, now_ms: u64) {
        for float in floats {
            self.spawn(float, now_ms);
        }
    }

    /// Drops the floats whose lifetime has ended.
    pub fn prune(&mut self, now_ms: u64) {
        self.live.retain(|l| float_phase(now_ms.saturating_sub(l.born_ms), l.float.ttl_ms).is_some());
    }

    /// Prunes, then draws each float rising from its anchor; `project` maps a world position to output pixels.
    /// A float whose unit is not in `units` (or whose world point is off screen) is skipped but keeps ageing.
    pub fn draw(&mut self, ui: &mut Ui<'_>, units: &[UnitScreenInfo], project: &dyn Fn(f32, f32) -> Option<[f32; 2]>, now_ms: u64) {
        self.prune(now_ms);
        for live in &self.live {
            let f = &live.float;
            let Some((rise, alpha)) = float_phase(now_ms.saturating_sub(live.born_ms), f.ttl_ms) else { continue };
            let base = match f.anchor {
                FloatAnchor::Unit { unit_id } => units.iter().find(|u| u.unit_id == unit_id).map(|u| [u.x, u.y]),
                FloatAnchor::World { x, y } => project(x, y),
            };
            let Some(base) = base else { continue };
            let mut rgba = colour(f.rgba);
            rgba[3] *= alpha;
            draw_text(ui, &f.text, hud_style(f.pt, rgba, HAlign::Center, VAlign::Center), [base[0], base[1] - ui.px(f.rise) * rise]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::{Assets, Sheet};
    use crate::draw::{raster, DrawList, Tex};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};
    use std::collections::HashMap;

    /// A TrueType font with one square glyph for every printable ASCII character, so tests need no installed game files.
    fn box_font() -> Vec<u8> {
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

    /// 960 x 1080 output: scale 0.5, so layout units are half pixels.
    const W: u32 = 960;
    const H: u32 = 1080;
    const SCALE: f32 = 0.5;
    const ICON: &str = "hud/test/icon";
    const WIDE: &str = "hud/test/wide";
    const PAIR: &str = "hud/test/pair";
    const RED: u32 = 0xFF0000FF;
    const GREEN: u32 = 0x00FF00FF;
    const BLUE: u32 = 0x0000FFFF;
    const WHITE: u32 = 0xFFFFFFFF;
    const GREY: u32 = 0x808080FF;
    const BACKDROP: [u8; 4] = [40, 40, 40, 255];

    struct Harness {
        assets: Assets,
        fonts: Fonts,
    }

    impl Harness {
        fn new() -> Self {
            let assets = Assets::synthetic(Default::default(), vec![box_font()], HashMap::new());
            assets.insert_sheet(ICON, Sheet::solid(ICON, 40, 40, 1, [200, 0, 0, 255]));
            assets.insert_sheet(WIDE, Sheet::solid(WIDE, 60, 20, 1, [0, 0, 200, 255]));
            let mut pair = Sheet::solid(PAIR, 16, 16, 2, [255, 0, 0, 255]);
            for y in 0..16usize {
                for x in 16..32usize {
                    let o = (y * 32 + x) * 4;
                    pair.rgba[o..o + 4].copy_from_slice(&[0, 255, 0, 255]);
                }
            }
            assets.insert_sheet(PAIR, pair);
            let fonts = Fonts::new(&assets).expect("synthetic font");
            Self { assets, fonts }
        }

        fn frame(&mut self, f: impl FnOnce(&mut Ui<'_>)) -> DrawList {
            let input = Input::default();
            let mut st = UiState::default();
            let mut ui = Ui::new(&self.assets, &mut self.fonts, &input, &mut st, W, H);
            assert_eq!(ui.scale, SCALE);
            f(&mut ui);
            ui.finish().0
        }

        fn draw(&mut self, layers: &[HudLayer], anchors: Option<AnchorRects>, units: &[UnitScreenInfo], now_ms: u64) -> DrawList {
            self.frame(|ui| {
                let anchors = anchors.unwrap_or_else(|| AnchorRects::for_ui(ui));
                draw_layers(ui, layers, &anchors, units, now_ms);
            })
        }

        fn pixels(&self, list: &DrawList) -> Vec<u8> {
            let mut px = BACKDROP.repeat((W * H) as usize);
            raster(list, &self.fonts.atlas, &mut px, W, H);
            px
        }
    }

    fn at(px: &[u8], x: u32, y: u32) -> [u8; 4] {
        let o = ((y * W + x) * 4) as usize;
        [px[o], px[o + 1], px[o + 2], px[o + 3]]
    }

    fn pos(anchor: Anchor, dx: f32, dy: f32) -> AnchoredPos {
        AnchoredPos::new(anchor, dx, dy)
    }

    fn layer(z: i32, commands: Vec<HudCommand>) -> HudLayer {
        HudLayer::new("p", "l", z, commands)
    }

    fn rect(anchor: Anchor, dx: f32, dy: f32, w: f32, h: f32, fill: u32) -> HudCommand {
        HudCommand::Rect { pos: pos(anchor, dx, dy), w, h, fill, border: 0, border_width: 0. }
    }

    fn text(anchor: Anchor, dx: f32, dy: f32, s: &str, rgba: u32, align: TextAlign) -> HudCommand {
        HudCommand::Text { pos: pos(anchor, dx, dy), text: s.into(), rgba, pt: 40., align }
    }

    fn slot(sprite: &str, expires_at_ms: Option<u64>, value: Option<&str>) -> IconSlot {
        IconSlot { sprite: sprite.into(), label: String::new(), expires_at_ms, value: value.map(str::to_owned) }
    }

    fn strip(cols: u16, rows: u16, fill: StripFill, slots: Vec<IconSlot>) -> HudCommand {
        HudCommand::IconStrip { pos: pos(Anchor::TopLeft, 0., 0.), cols, rows, fill, slots }
    }

    fn unit(unit_id: u32, x: f32, y: f32, life_frac: f32, rarity: u8, hovered: bool) -> UnitScreenInfo {
        UnitScreenInfo { unit_id, x, y, life_frac, rarity, hovered }
    }

    fn rule(mode: UnitBarMode, rarity_mask: u8) -> UnitBarRule {
        UnitBarRule {
            mode,
            rarity_mask,
            w: 60.,
            h: 12.,
            up: 40.,
            colours: [0xFF0000FF, 0x00FF00FF, 0x0000FFFF, 0xFFFF00FF, 0xFF00FFFF, 0x00FFFFFF],
        }
    }

    fn float(anchor: FloatAnchor, text: &str, ttl_ms: u32, rise: f32) -> FloatText {
        FloatText { anchor, text: text.into(), rgba: RED, pt: 40., ttl_ms, rise }
    }

    fn no_projection(_: f32, _: f32) -> Option<[f32; 2]> {
        None
    }

    fn sheet_quads(list: &DrawList) -> Vec<[f32; 4]> {
        list.quads.iter().filter(|q| matches!(q.tex, Tex::Sheet(_))).map(|q| q.dst).collect()
    }

    fn white_quads(list: &DrawList) -> Vec<[f32; 4]> {
        list.quads.iter().filter(|q| matches!(q.tex, Tex::White)).map(|q| q.dst).collect()
    }

    /// Glyph quads drawn in `rgba` (the drop shadow is black).
    fn glyph_quads(list: &DrawList, rgba: u32) -> Vec<&crate::draw::Quad> {
        let c = colour(rgba);
        list.quads.iter().filter(|q| matches!(q.tex, Tex::Glyphs) && q.tint[..3] == c[..3]).collect()
    }

    fn close(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    // ---- anchors ----

    #[test]
    fn screen_anchors_resolve_to_the_nine_points() {
        let a = AnchorRects::new(Rect::new(0., 0., 960., 1080.));
        let expect = [
            (Anchor::TopLeft, [0., 0.]),
            (Anchor::TopCenter, [480., 0.]),
            (Anchor::TopRight, [960., 0.]),
            (Anchor::MiddleLeft, [0., 540.]),
            (Anchor::Center, [480., 540.]),
            (Anchor::MiddleRight, [960., 540.]),
            (Anchor::BottomLeft, [0., 1080.]),
            (Anchor::BottomCenter, [480., 1080.]),
            (Anchor::BottomRight, [960., 1080.]),
        ];
        for (anchor, p) in expect {
            assert_eq!(a.point(anchor), Some(p), "{anchor:?}");
        }
        let shifted = AnchorRects::new(Rect::new(100., 50., 200., 100.));
        assert_eq!(shifted.point(Anchor::Center), Some([200., 100.]));
        assert_eq!(shifted.point(Anchor::BottomRight), Some([300., 150.]));
    }

    #[test]
    fn offsets_are_layout_units_times_the_scale() {
        let a = AnchorRects::new(Rect::new(0., 0., 960., 1080.));
        assert_eq!(a.resolve(&pos(Anchor::Center, 20., -10.), SCALE), Some([490., 535.]));
        assert_eq!(a.resolve(&pos(Anchor::BottomRight, -100., -40.), 1.), Some([860., 1040.]));
    }

    #[test]
    fn named_anchors_resolve_to_the_panel_corner_and_only_while_it_is_open() {
        let screen = Rect::new(0., 0., 960., 1080.);
        let named = [Anchor::AutomapInfo, Anchor::Inventory, Anchor::Stash, Anchor::Vendor, Anchor::Character, Anchor::Belt];
        let closed = AnchorRects::new(screen);
        for anchor in Anchor::ALL {
            assert_eq!(closed.point(anchor).is_some(), !named.contains(&anchor), "{anchor:?}");
        }
        let mut open = closed;
        for (i, anchor) in named.into_iter().enumerate() {
            let r = Rect::new(10. * (i + 1) as f32, 20. * (i + 1) as f32, 300., 400.);
            open = open.with_panel(anchor, r);
            assert_eq!(open.point(anchor), Some([r.x, r.y]), "{anchor:?}");
            assert_eq!(open.resolve(&pos(anchor, 8., 6.), SCALE), Some([r.x + 4., r.y + 3.]), "{anchor:?}");
        }
        assert!(Anchor::ALL.into_iter().all(|a| open.point(a).is_some()));
        // a screen anchor cannot be overridden
        assert_eq!(open.with_panel(Anchor::Center, Rect::new(0., 0., 1., 1.)).point(Anchor::Center), Some([480., 540.]));
    }

    // ---- commands ----

    #[test]
    fn rect_fills_and_borders_in_pixels() {
        let mut h = Harness::new();
        let cmd = HudCommand::Rect { pos: pos(Anchor::TopLeft, 20., 20.), w: 100., h: 60., fill: RED, border: BLUE, border_width: 8. };
        let list = h.draw(&[layer(0, vec![cmd])], None, &[], 0);
        let px = h.pixels(&list);
        assert_eq!(at(&px, 30, 25), [255, 0, 0, 255]);
        assert_eq!(at(&px, 11, 20), [0, 0, 255, 255]);
        assert_eq!(at(&px, 30, 11), [0, 0, 255, 255]);
        assert_eq!(at(&px, 58, 38), [0, 0, 255, 255]);
        for outside in [(9, 20), (30, 9), (60, 20), (30, 40)] {
            assert_eq!(at(&px, outside.0, outside.1), BACKDROP, "{outside:?}");
        }
    }

    #[test]
    fn rect_without_size_or_alpha_draws_nothing() {
        let mut h = Harness::new();
        let cmds = vec![rect(Anchor::TopLeft, 0., 0., 0., 50., RED), rect(Anchor::TopLeft, 0., 0., 50., -1., RED), rect(Anchor::TopLeft, 0., 0., 50., 50., 0xFF000000)];
        assert!(h.draw(&[layer(0, cmds)], None, &[], 0).quads.is_empty());
    }

    #[test]
    fn text_alignment_places_the_line_around_the_point() {
        let mut h = Harness::new();
        let style = hud_style(40., [1.; 4], HAlign::Left, VAlign::Top);
        let em = crate::text::em_px(40., SCALE);
        let (px, py) = (480., 200.);
        for (align, side) in [(TextAlign::Left, 0.), (TextAlign::Center, 0.5), (TextAlign::Right, 1.)] {
            let mut width = 0.;
            let list = h.frame(|ui| {
                width = ui.text_width("ABC", &style);
                let anchors = AnchorRects::for_ui(ui);
                let cmd = text(Anchor::TopLeft, px / SCALE, py / SCALE, "ABC", WHITE, align);
                draw_layers(ui, &[layer(0, vec![cmd])], &anchors, &[], 0);
            });
            let glyphs = glyph_quads(&list, WHITE);
            assert_eq!(glyphs.len(), 3, "{align:?}");
            let pen = px - width * side;
            assert!(close(glyphs[0].dst[0], pen + 0.1 * em, 1.5), "{align:?}: {} vs {}", glyphs[0].dst[0], pen + 0.1 * em);
            assert!(close(glyphs[2].dst[0], pen + 2. * 0.7 * em + 0.1 * em, 2.5), "{align:?}");
            let top = glyphs[0].dst[1];
            assert!(top >= py && top <= py + em, "{align:?}: top {top}");
            assert_eq!(list.quads.iter().filter(|q| matches!(q.tex, Tex::Glyphs)).count(), 6, "text and shadow");
        }
    }

    #[test]
    fn text_rasterizes_in_its_colour_with_a_shadow() {
        let mut h = Harness::new();
        let list = h.draw(&[layer(0, vec![text(Anchor::TopLeft, 100., 100., "W", GREEN, TextAlign::Left)])], None, &[], 0);
        let px = h.pixels(&list);
        let g = glyph_quads(&list, GREEN)[0].dst;
        assert_eq!(at(&px, (g[0] + g[2] * 0.5) as u32, (g[1] + g[3] * 0.5) as u32), [0, 255, 0, 255]);
        let shadow = list.quads.iter().find(|q| matches!(q.tex, Tex::Glyphs) && q.tint[1] == 0.).expect("shadow quad");
        assert!(close(shadow.dst[0] - g[0], 3. * SCALE, 1.01) && close(shadow.dst[1] - g[1], 3. * SCALE, 1.01));
    }

    #[test]
    fn empty_or_invisible_text_draws_nothing() {
        let mut h = Harness::new();
        let mut zero_pt = text(Anchor::Center, 0., 0., "A", WHITE, TextAlign::Left);
        if let HudCommand::Text { pt, .. } = &mut zero_pt {
            *pt = 0.;
        }
        let cmds = vec![text(Anchor::Center, 0., 0., "", WHITE, TextAlign::Left), text(Anchor::Center, 0., 0., "A", 0xFFFFFF00, TextAlign::Left), zero_pt];
        assert!(h.draw(&[layer(0, cmds)], None, &[], 0).quads.is_empty());
    }

    #[test]
    fn sprite_uses_the_frame_tint_and_native_or_explicit_size() {
        let mut h = Harness::new();
        let sprite = |frame, tint, w, hh| HudCommand::Sprite { pos: pos(Anchor::TopLeft, 0., 0.), sheet: PAIR.into(), frame, tint, w, h: hh };
        let list = h.draw(&[layer(0, vec![sprite(1, WHITE, 0., 0.)])], None, &[], 0);
        assert_eq!(sheet_quads(&list), vec![[0., 0., 8., 8.]]);
        assert_eq!(at(&h.pixels(&list), 4, 4), [0, 255, 0, 255]);
        let list = h.draw(&[layer(0, vec![sprite(0, WHITE, 64., 32.)])], None, &[], 0);
        assert_eq!(sheet_quads(&list), vec![[0., 0., 32., 16.]]);
        assert_eq!(at(&h.pixels(&list), 20, 10), [255, 0, 0, 255]);
        let list = h.draw(&[layer(0, vec![sprite(0, GREY, 32., 32.)])], None, &[], 0);
        assert_eq!(at(&h.pixels(&list), 8, 8), [128, 0, 0, 255], "the tint multiplies the frame's channels");
    }

    #[test]
    fn sprite_tint_alpha_and_missing_sheets() {
        let mut h = Harness::new();
        let sprite = |sheet: &str, tint| HudCommand::Sprite { pos: pos(Anchor::TopLeft, 0., 0.), sheet: sheet.into(), frame: 0, tint, w: 32., h: 32. };
        assert!(h.draw(&[layer(0, vec![sprite("hud/test/none", WHITE)])], None, &[], 0).quads.is_empty());
        assert!(h.draw(&[layer(0, vec![sprite(PAIR, 0xFFFFFF00)])], None, &[], 0).quads.is_empty());
        let list = h.draw(&[layer(0, vec![sprite(PAIR, 0xFFFFFF80)])], None, &[], 0);
        let c = at(&h.pixels(&list), 8, 8);
        assert!(c[0] > BACKDROP[0] && c[0] < 255, "half-transparent over the backdrop: {c:?}");
    }

    #[test]
    fn bar_fills_the_fraction_over_its_background() {
        let mut h = Harness::new();
        let bar = |fraction| HudCommand::Bar { pos: pos(Anchor::TopLeft, 0., 0.), w: 200., h: 40., fraction, fg: GREEN, bg: GREY, border: WHITE };
        let list = h.draw(&[layer(0, vec![bar(0.25)])], None, &[], 0);
        let px = h.pixels(&list);
        assert_eq!(at(&px, 10, 10), [0, 255, 0, 255]);
        assert_eq!(at(&px, 60, 10), [128, 128, 128, 255]);
        assert_eq!(at(&px, 0, 10), [255, 255, 255, 255]);
        assert_eq!(at(&px, 99, 10), [255, 255, 255, 255]);
        let green = colour(GREEN);
        let mut fg_width = |f| {
            let list = h.draw(&[layer(0, vec![bar(f)])], None, &[], 0);
            list.quads.iter().find(|q| q.tint == green).map_or(0., |q| q.dst[2])
        };
        assert_eq!((fg_width(2.), fg_width(-1.), fg_width(f32::NAN), fg_width(0.5)), (100., 0., 0., 50.));
    }

    #[test]
    fn bar_without_border_alpha_has_no_outline() {
        let mut h = Harness::new();
        let cmd = HudCommand::Bar { pos: pos(Anchor::TopLeft, 0., 0.), w: 100., h: 20., fraction: 0.5, fg: GREEN, bg: GREY, border: 0 };
        assert_eq!(h.draw(&[layer(0, vec![cmd])], None, &[], 0).quads.len(), 2);
    }

    #[test]
    fn layers_draw_by_z_then_plugin_then_layer_without_reordering_the_input() {
        let mut h = Harness::new();
        let layers = vec![
            HudLayer::new("b", "x", 1, vec![rect(Anchor::TopLeft, 0., 0., 10., 10., 0x00000001)]),
            HudLayer::new("z", "x", -5, vec![rect(Anchor::TopLeft, 0., 0., 20., 10., 0x00000002)]),
            HudLayer::new("a", "y", 1, vec![rect(Anchor::TopLeft, 0., 0., 30., 10., 0x00000003)]),
            HudLayer::new("a", "x", 1, vec![rect(Anchor::TopLeft, 0., 0., 40., 10., 0x00000004)]),
            HudLayer::new("a", "x", 9, vec![rect(Anchor::TopLeft, 0., 0., 50., 10., 0x00000005), rect(Anchor::TopLeft, 0., 0., 60., 10., 0x00000006)]),
        ];
        let before = layers.clone();
        let list = h.draw(&layers, None, &[], 0);
        let widths: Vec<f32> = white_quads(&list).iter().map(|d| d[2]).collect();
        assert_eq!(widths, vec![10., 20., 15., 5., 25., 30.]);
        assert_eq!(layers, before);
    }

    #[test]
    fn a_command_anchored_to_a_closed_panel_is_skipped_until_it_opens() {
        let mut h = Harness::new();
        let layers = [layer(0, vec![rect(Anchor::Inventory, 20., 40., 100., 100., RED), rect(Anchor::TopLeft, 0., 0., 20., 20., GREEN)])];
        let closed = h.draw(&layers, None, &[], 0);
        assert_eq!(white_quads(&closed), vec![[0., 0., 10., 10.]]);
        let open = AnchorRects::new(Rect::new(0., 0., W as f32, H as f32)).with_panel(Anchor::Inventory, Rect::new(300., 200., 400., 500.));
        let list = h.draw(&layers, Some(open), &[], 0);
        assert_eq!(white_quads(&list), vec![[310., 220., 50., 50.], [0., 0., 10., 10.]]);
    }

    #[test]
    fn a_float_command_inside_a_layer_is_left_to_the_pool() {
        let mut h = Harness::new();
        let cmd = HudCommand::FloatText(float(FloatAnchor::World { x: 1., y: 2. }, "99", 1000, 50.));
        assert!(h.draw(&[layer(0, vec![cmd])], None, &[], 0).quads.is_empty());
    }

    // ---- icon strips ----

    #[test]
    fn countdown_formats_seconds_then_minutes_then_hours() {
        let table = [
            (0, "0s"),
            (1, "1s"),
            (999, "1s"),
            (1_000, "1s"),
            (1_001, "2s"),
            (59_000, "59s"),
            (59_001, "1:00"),
            (60_000, "1:00"),
            (61_000, "1:01"),
            (125_000, "2:05"),
            (3_599_000, "59:59"),
            (3_599_001, "1:00:00"),
            (3_600_000, "1:00:00"),
            (3_661_000, "1:01:01"),
        ];
        for (ms, text) in table {
            assert_eq!(format_countdown(ms), text, "{ms} ms");
        }
        assert_eq!(format_countdown(u64::MAX), "5124095576030:25:52");
    }

    #[test]
    fn strip_cells_fill_row_major_or_column_major() {
        let order = |fill| (0..6).map(|i| strip_cell(i, [3, 2], fill)).collect::<Vec<_>>();
        assert_eq!(order(StripFill::RowMajor), vec![[0, 0], [1, 0], [2, 0], [0, 1], [1, 1], [2, 1]]);
        assert_eq!(order(StripFill::ColMajor), vec![[0, 0], [0, 1], [1, 0], [1, 1], [2, 0], [2, 1]]);
    }

    #[test]
    fn icon_strip_lays_slots_out_row_major_with_a_gap() {
        let mut h = Harness::new();
        let slots = (0..4).map(|_| slot(ICON, None, None)).collect();
        let list = h.draw(&[layer(0, vec![strip(3, 2, StripFill::RowMajor, slots)])], None, &[], 0);
        // 40 layout units = 20 px icons, 4 layout units = 2 px gaps
        assert_eq!(sheet_quads(&list), vec![[0., 0., 20., 20.], [22., 0., 20., 20.], [44., 0., 20., 20.], [0., 22., 20., 20.]]);
        assert_eq!(at(&h.pixels(&list), 10, 10), [200, 0, 0, 255]);
    }

    #[test]
    fn icon_strip_lays_slots_out_column_major() {
        let mut h = Harness::new();
        let slots = (0..4).map(|_| slot(ICON, None, None)).collect();
        let list = h.draw(&[layer(0, vec![strip(2, 2, StripFill::ColMajor, slots)])], None, &[], 0);
        assert_eq!(sheet_quads(&list), vec![[0., 0., 20., 20.], [0., 22., 20., 20.], [22., 0., 20., 20.], [22., 22., 20., 20.]]);
    }

    #[test]
    fn icon_strip_drops_slots_past_its_grid_and_ignores_an_empty_grid() {
        let mut h = Harness::new();
        let slots: Vec<IconSlot> = (0..5).map(|_| slot(ICON, None, None)).collect();
        let list = h.draw(&[layer(0, vec![strip(2, 2, StripFill::RowMajor, slots.clone())])], None, &[], 0);
        assert_eq!(sheet_quads(&list).len(), 4);
        for (cols, rows) in [(0, 2), (2, 0)] {
            assert!(h.draw(&[layer(0, vec![strip(cols, rows, StripFill::RowMajor, slots.clone())])], None, &[], 0).quads.is_empty());
        }
    }

    #[test]
    fn icon_strip_cells_fit_the_largest_sprite_and_centre_smaller_ones() {
        let mut h = Harness::new();
        let slots = vec![slot(ICON, None, None), slot(WIDE, None, None)];
        let list = h.draw(&[layer(0, vec![strip(2, 1, StripFill::RowMajor, slots)])], None, &[], 0);
        // cell 30 x 20 px: the 20 x 20 icon is centred in x, the 30 x 10 sprite in y
        assert_eq!(sheet_quads(&list), vec![[5., 0., 20., 20.], [32., 5., 30., 10.]]);
        let bare = h.draw(&[layer(0, vec![strip(2, 1, StripFill::RowMajor, vec![slot("hud/test/none", Some(5_000), None), slot("hud/test/none", Some(5_000), None)])])], None, &[], 0);
        let first = bare.quads.iter().filter(|q| matches!(q.tex, Tex::Glyphs) && q.tint[0] == 1.).map(|q| q.dst[0]).fold(f32::MAX, f32::min);
        assert!(first < 24., "the default 24 px cell holds the first label, got x {first}");
    }

    #[test]
    fn icon_strip_draws_countdown_and_value_text_and_skips_expired_slots() {
        let mut h = Harness::new();
        let slots = vec![
            slot(ICON, Some(15_000), None),
            slot(ICON, Some(70_000), Some("x2")),
            slot(ICON, None, None),
            slot(ICON, Some(10_000), Some("gone")),
            slot(ICON, Some(9_000), None),
        ];
        let list = h.draw(&[layer(0, vec![strip(5, 1, StripFill::RowMajor, slots)])], None, &[], 10_000);
        // "5s" + "1:00" + "x2": expired slots (equal or past the clock) leave an empty cell
        assert_eq!(glyph_quads(&list, WHITE).len(), 2 + 4 + 2);
        assert_eq!(sheet_quads(&list).len(), 3);
        let icons = sheet_quads(&list);
        assert_eq!(icons.iter().map(|d| d[0]).collect::<Vec<_>>(), vec![0., 22., 44.]);
        let label = glyph_quads(&list, WHITE)[0].dst;
        let descent = 0.2 * crate::text::em_px(COUNTDOWN_PT, SCALE);
        assert!(close(label[1] + label[3], 20. - descent, 1.5), "the countdown rests on the cell's bottom edge: {label:?}");
    }

    #[test]
    fn icon_strip_keeps_the_text_of_a_slot_whose_sprite_is_missing() {
        let mut h = Harness::new();
        let list = h.draw(&[layer(0, vec![strip(1, 1, StripFill::RowMajor, vec![slot("hud/test/none", Some(7_000), None)])])], None, &[], 0);
        assert!(sheet_quads(&list).is_empty());
        assert_eq!(glyph_quads(&list, WHITE).len(), 2);
    }

    // ---- unit bars ----

    #[test]
    fn unit_bar_modes_and_rarity_mask_filter_units() {
        let u = |life, rarity, hovered| unit(1, 0., 0., life, rarity, hovered);
        let all = 0b11_1111;
        let cases = [
            (UnitBarMode::Damaged, all, u(0.5, 0, false), true),
            (UnitBarMode::Damaged, all, u(1., 0, false), false),
            (UnitBarMode::Damaged, all, u(1., 0, true), false),
            (UnitBarMode::Hovered, all, u(1., 0, true), true),
            (UnitBarMode::Hovered, all, u(0.5, 0, false), false),
            (UnitBarMode::Always, all, u(1., 3, false), true),
            (UnitBarMode::Always, all, u(0., 3, true), false),
            (UnitBarMode::Always, all, u(f32::NAN, 3, true), false),
            (UnitBarMode::Always, 0b00_0100, u(1., 2, false), true),
            (UnitBarMode::Always, 0b00_0100, u(1., 1, false), false),
            (UnitBarMode::Always, 0b00_0100, u(1., 3, false), false),
            (UnitBarMode::Always, 0, u(1., 0, false), false),
            (UnitBarMode::Always, 0xFF, u(1., 5, false), true),
            (UnitBarMode::Always, 0xFF, u(1., 6, false), false),
            (UnitBarMode::Always, 0xFF, u(1., 255, false), false),
        ];
        for (mode, mask, unit, shows) in cases {
            assert_eq!(unit_bar_shows(&rule(mode, mask), &unit), shows, "{mode:?} mask {mask:#b} {unit:?}");
        }
    }

    #[test]
    fn unit_bar_geometry_and_rarity_colours() {
        let mut h = Harness::new();
        let units: Vec<UnitScreenInfo> = (0..6).map(|r| unit(u32::from(r), 100. + 100. * f32::from(r), 300., 0.5, r, false)).collect();
        let list = h.draw(&[layer(0, vec![HudCommand::UnitBarRule(rule(UnitBarMode::Always, 0xFF))])], None, &units, 0);
        let rule = rule(UnitBarMode::Always, 0xFF);
        for r in 0..6 {
            let c = colour(rule.colours[r]);
            let fg: Vec<_> = list.quads.iter().filter(|q| matches!(q.tex, Tex::White) && q.tint == c).collect();
            assert_eq!(fg.len(), 1, "rarity {r}");
            // 60 x 12 layout = 30 x 6 px, centred on x, bottom edge 20 px above y; half full
            let x = 100. + 100. * r as f32;
            assert_eq!(fg[0].dst, [x - 15., 274., 15., 6.], "rarity {r}");
        }
        let px = h.pixels(&list);
        assert_eq!(at(&px, 90, 277), [255, 0, 0, 255]);
        let back = at(&px, 110, 277);
        assert!(back[0] < BACKDROP[0] && back[0] > 0, "the empty half is the dark backing: {back:?}");
    }

    #[test]
    fn unit_bar_rules_draw_only_matching_units_and_ignore_degenerate_sizes() {
        let mut h = Harness::new();
        let units = [unit(1, 100., 300., 0.4, 2, false), unit(2, 200., 300., 1., 2, true), unit(3, 300., 300., 0.9, 4, false), unit(4, 400., 300., 0., 2, true)];
        let drawn = |h: &mut Harness, rule: UnitBarRule| {
            let list = h.draw(&[layer(0, vec![HudCommand::UnitBarRule(rule)])], None, &units, 0);
            list.quads.iter().filter(|q| matches!(q.tex, Tex::White) && q.tint[3] == 1. && q.tint[..3] != [0., 0., 0.]).count()
        };
        assert_eq!(drawn(&mut h, rule(UnitBarMode::Damaged, 0xFF)), 2);
        assert_eq!(drawn(&mut h, rule(UnitBarMode::Damaged, 0b00_0100)), 1);
        assert_eq!(drawn(&mut h, rule(UnitBarMode::Hovered, 0xFF)), 1);
        assert_eq!(drawn(&mut h, rule(UnitBarMode::Always, 0xFF)), 3);
        assert_eq!(drawn(&mut h, UnitBarRule { w: 0., ..rule(UnitBarMode::Always, 0xFF) }), 0);
        assert_eq!(drawn(&mut h, UnitBarRule { h: -1., ..rule(UnitBarMode::Always, 0xFF) }), 0);
    }

    // ---- floats ----

    #[test]
    fn float_phase_rises_linearly_and_fades_in_the_second_half() {
        assert_eq!(float_phase(0, 1000), Some((0., 1.)));
        assert_eq!(float_phase(500, 1000), Some((0.5, 1.)));
        assert_eq!(float_phase(750, 1000), Some((0.75, 0.5)));
        let (rise, alpha) = float_phase(999, 1000).unwrap();
        assert!(rise > 0.99 && alpha < 0.01);
        assert_eq!(float_phase(1000, 1000), None);
        assert_eq!(float_phase(0, 0), None);
        assert_eq!(float_phase(5, 0), None);
    }

    #[test]
    fn pool_caps_at_the_abi_maximum_and_evicts_the_oldest() {
        let mut pool = FloatTextPool::new();
        assert!(pool.is_empty());
        pool.spawn_batch((0..300).map(|i| float(FloatAnchor::Unit { unit_id: i }, &i.to_string(), 60_000, 10.)), 0);
        assert_eq!(pool.len(), MAX_FLOATS);
        assert_eq!(MAX_FLOATS, 256);
        assert_eq!(pool.live.front().unwrap().float.text, "44");
        assert_eq!(pool.live.back().unwrap().float.text, "299");
        pool.spawn(float(FloatAnchor::Unit { unit_id: 300 }, "300", 60_000, 10.), 5);
        assert_eq!(pool.len(), MAX_FLOATS);
        assert_eq!(pool.live.front().unwrap().float.text, "45");
        pool.clear();
        assert!(pool.is_empty());
    }

    #[test]
    fn pool_prunes_expired_floats_and_survives_a_clock_before_the_spawn() {
        let mut pool = FloatTextPool::new();
        pool.spawn(float(FloatAnchor::Unit { unit_id: 1 }, "a", 1000, 10.), 1_000);
        pool.spawn(float(FloatAnchor::Unit { unit_id: 1 }, "b", 3000, 10.), 1_000);
        pool.spawn(float(FloatAnchor::Unit { unit_id: 1 }, "c", 0, 10.), 1_000);
        pool.prune(900);
        assert_eq!(pool.len(), 2, "a zero lifetime never lives; an earlier clock counts as age zero");
        pool.prune(1_999);
        assert_eq!(pool.len(), 2);
        pool.prune(2_000);
        assert_eq!(pool.len(), 1);
        pool.prune(4_000);
        assert!(pool.is_empty());
    }

    fn pool_frame(h: &mut Harness, pool: &mut FloatTextPool, units: &[UnitScreenInfo], now_ms: u64) -> DrawList {
        h.frame(|ui| pool.draw(ui, units, &no_projection, now_ms))
    }

    #[test]
    fn unit_float_rises_over_its_lifetime_and_fades_out() {
        let mut h = Harness::new();
        let mut pool = FloatTextPool::new();
        let units = [unit(7, 200., 300., 1., 0, false)];
        pool.spawn(float(FloatAnchor::Unit { unit_id: 7 }, "12", 1000, 100.), 5_000);
        let top = |list: &DrawList| glyph_quads(list, RED).iter().map(|q| q.dst[1]).fold(f32::MAX, f32::min);
        let start = pool_frame(&mut h, &mut pool, &units, 5_000);
        let (y0, x0) = (top(&start), glyph_quads(&start, RED)[0].dst[0]);
        assert_eq!(glyph_quads(&start, RED).len(), 2);
        assert!(glyph_quads(&start, RED).iter().all(|q| q.tint[3] == 1.));
        let mid = pool_frame(&mut h, &mut pool, &units, 5_500);
        assert!(close(y0 - top(&mid), 25., 1.01), "rise 100 layout = 50 px, half way: {} -> {}", y0, top(&mid));
        assert_eq!(glyph_quads(&mid, RED)[0].dst[0], x0);
        assert!(glyph_quads(&mid, RED).iter().all(|q| q.tint[3] == 1.));
        let fading = pool_frame(&mut h, &mut pool, &units, 5_750);
        assert!(close(y0 - top(&fading), 37.5, 1.01));
        assert!(glyph_quads(&fading, RED).iter().all(|q| close(q.tint[3], 0.5, 1e-4)));
        let gone = pool_frame(&mut h, &mut pool, &units, 6_000);
        assert!(gone.quads.is_empty());
        assert!(pool.is_empty());
    }

    #[test]
    fn float_is_centred_on_its_anchor() {
        let mut h = Harness::new();
        let mut pool = FloatTextPool::new();
        let units = [unit(7, 480., 540., 1., 0, false)];
        pool.spawn(float(FloatAnchor::Unit { unit_id: 7 }, "ABCD", 1000, 0.), 0);
        let list = pool_frame(&mut h, &mut pool, &units, 0);
        let g = glyph_quads(&list, RED);
        let (left, right) = (g[0].dst[0], g[3].dst[0] + g[3].dst[2]);
        assert!(close((left + right) * 0.5, 480., 2.5), "ink {left}..{right}");
        let (y0, y1) = (g[0].dst[1], g[0].dst[1] + g[0].dst[3]);
        assert!(close((y0 + y1) * 0.5, 540., 4.), "ink {y0}..{y1}");
    }

    #[test]
    fn float_without_its_unit_or_projection_is_hidden_but_keeps_ageing() {
        let mut h = Harness::new();
        let mut pool = FloatTextPool::new();
        pool.spawn(float(FloatAnchor::Unit { unit_id: 9 }, "x", 1000, 10.), 0);
        pool.spawn(float(FloatAnchor::World { x: 1., y: 1. }, "y", 1000, 10.), 0);
        assert!(pool_frame(&mut h, &mut pool, &[unit(1, 0., 0., 1., 0, false)], 100).quads.is_empty());
        assert_eq!(pool.len(), 2);
        let reappeared = pool_frame(&mut h, &mut pool, &[unit(9, 50., 60., 1., 0, false)], 200);
        assert_eq!(glyph_quads(&reappeared, RED).len(), 1);
        assert!(pool_frame(&mut h, &mut pool, &[], 1_000).quads.is_empty());
        assert!(pool.is_empty());
    }

    #[test]
    fn world_float_uses_the_projection() {
        let mut h = Harness::new();
        let mut pool = FloatTextPool::new();
        pool.spawn(float(FloatAnchor::World { x: 100., y: 150. }, "A", 1000, 40.), 0);
        let project = |x: f32, y: f32| Some([x * 2., y * 2.]);
        let top = |list: &DrawList| glyph_quads(list, RED)[0].dst;
        let start = h.frame(|ui| pool.draw(ui, &[], &project, 0));
        let later = h.frame(|ui| pool.draw(ui, &[], &project, 500));
        assert!(close(top(&start)[0] + top(&start)[2] * 0.5, 200., 8.));
        assert!(close(top(&start)[1] - top(&later)[1], 10., 1.01), "rise 40 layout = 20 px, half way");
        let off_screen = h.frame(|ui| pool.draw(ui, &[], &|_, _| None, 600));
        assert!(off_screen.quads.is_empty());
        assert_eq!(pool.len(), 1);
    }
}
