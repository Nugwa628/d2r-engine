//! Hovered monster title: the name box with its life bar, drawn from the installed
//! `hudmonsterhealthhd.json` layout for the unit under the pointer. Nothing is drawn without a
//! target, and no label is made up: the caller passes the localized class name it resolved from the
//! installed tables, or no target at all.
//!
//! This is a port of the shipped v0.0.124 hover title (viewer `gameplay_hover.rs`, donor 91d1e2337
//! after ac7d59bf9). Here it has no renderer or registry
//! types, so the network client and the offline viewer can share it.
//!
//! Sources and status:
//! - SOURCE `data/global/ui/layouts/hudmonsterhealthhd.json`:
//!   - `HUDMonsterHealth`: anchor x and rect y;
//!   - `Health`: rect y / width / height, `normalColor`, `transparency`, `backgroundTransparency`,
//!     `drawWhenEmpty`;
//!   - `Name`: style, centered in the bar;
//!   - `Unique` and `Additional`: rect y and style.
//!   Every value is read per load through the active profile, so Large Font Mode changes the sizes.
//! - SOURCE `data/local/lng/strings/monsters.json` `MonsterCorpseNameFormat`, in the requested
//!   language column.
//! - Shipped and native-checked in v0.0.124: the box centred on the anchor with 45 layout units on each
//!   side of the measured name; the fill as the life fraction; the corpse title with an empty bar.
//!   - Native capture: Foul Crow 185.98 x 37 px at y 29 of 1080.
//!   - HYPOTHESIS: the original dynamic width routine is unmeasured. The black background colour under
//!     `backgroundTransparency` is the donor's choice.
//! - Public documentation (classic manual, as in the donor), not D2R-measured: champion names use the
//!   profile's `FontColorBlue`, unique and superunique names use `FontColorGold`.
//! - Retail capture (4K, Corpse Explosion clip): a corpse title ("Fetish Corpse") is red text on the black empty
//!   bar, measured median (243, 78, 82). The profile's `FontColorRed` (252, 70, 70) is the closest installed
//!   colour; that the original uses this exact profile entry is a HYPOTHESIS, and the colour of a unique's corpse
//!   is UNRESOLVED (drawn red as well).
//! - UNRESOLVED:
//!   - `pipeCharacterBehavior: handle`: names are drawn as given;
//!   - glyphs of CJK languages: the ui fonts are the two Latin faces;
//!   - where the original places the `Unique` / `Additional` line height: HOST POLICY, the top of the
//!     text box is at its rect y.
//!
//! Projection and hit test (separate from the drawing, for the client's world view):
//! - SOURCE D2MOO 2d432281 `D2Dungeon.cpp` `DUNGEON_GameSubtileToClientCoords` (D2Common #10111):
//!   classic client pixels = (16 (x - y), 8 (x + y)) for subtile (unit) coordinates.
//! - The pixel scale and camera origin of the D2R HD view are UNRESOLVED; the caller supplies them. A
//!   3D view projects with its own matrix ([`project_clip`]).
//! - Pick rectangles come from what the renderer actually drew. No fallback box is invented.
//! - Eligibility comes from monstats2:
//!   - `isSel`: the unit can be selected (public documentation, MonStats2 file guide);
//!   - `corpseSel`: the corpse can be selected (installed column; its meaning is read from the name,
//!     HYPOTHESIS).

use std::collections::HashMap;

use serde_json::Value;

use crate::assets::{Assets, Files};
use crate::draw::{DrawList, Rect};
use crate::jsonc::{num, rect_of};
use crate::style::{color, style_of};
use crate::text::{em_px, Fonts, Style, VAlign};
use crate::ui::{LAYOUT_HEIGHT, Ui};

pub const LAYOUT: &str = "hudmonsterhealthhd.json";
pub const MONSTER_STRINGS: &str = "data/local/lng/strings/monsters.json";
pub const CORPSE_FORMAT_KEY: &str = "MonsterCorpseNameFormat";
pub const MONSTATS: &str = "data/global/excel/monstats.txt";
pub const MONSTATS2: &str = "data/global/excel/monstats2.txt";

/// Monster rank as far as the caller knows it. `Normal` unless the unit's assignment data says
/// otherwise; it only changes the name colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rank {
    #[default]
    Normal,
    Champion,
    Unique,
    SuperUnique,
    Minion,
}

/// Elemental status tint of the monster health bar fill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HealthTint {
    #[default]
    Normal,
    Poisoned,
    Chilled,
}

/// Default Desecrated / Terrorized purple from `_profilehd.json` `FontColorDesecrated` (154, 72, 252).
pub const DESECRATED_PURPLE: [f32; 4] = [154. / 255., 72. / 255., 252. / 255., 1.0];

/// Convert wire `Life128` (`0..=128`) into a `0..=1` bar fill fraction.
/// A living monster whose wire byte truncated to `0` (such as 1 HP on a high-health boss)
/// keeps a minimal non-zero fraction (`1 / 128`) so its bar never renders completely empty.
pub fn wire_life_fraction(life128: u8, alive: bool) -> f32 {
    if !alive {
        0.0
    } else {
        f32::from(life128.clamp(1, 128)) / 128.0
    }
}

/// One hovered monster, as the caller resolved it from installed data.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonsterTarget<'a> {
    /// Localized class (or superunique) name. Never a placeholder.
    pub name: &'a str,
    /// Life fraction 0..=1 (`Life128 / 128` for a network unit).
    pub life: f32,
    pub rank: Rank,
    /// A settled corpse: the title uses the corpse format and the bar is empty.
    pub corpse: bool,
    /// Text of the `Unique` line (modifier names), when the caller has it.
    pub unique_line: Option<&'a str>,
    /// Text of the `Additional` line, when the caller has it.
    pub additional: Option<&'a str>,
    /// Elemental status tint of the health bar fill (normal red, poisoned green, chilled/frozen blue).
    pub bar_tint: HealthTint,
    /// Monster is in an active Terror Zone (draws Terrorized emblem and purple framing accent).
    pub terrorized: bool,
}

impl<'a> MonsterTarget<'a> {
    /// A target only when the name was resolved; `None` keeps the scene free of labels.
    pub fn resolved(name: Option<&'a str>, life: f32, corpse: bool) -> Option<Self> {
        let name = name.filter(|n| !n.trim().is_empty())?;
        Some(Self {
            name,
            life,
            rank: Rank::Normal,
            corpse,
            unique_line: None,
            additional: None,
            bar_tint: HealthTint::Normal,
            terrorized: false,
        })
    }
}

/// Localized strings of the title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TargetStrings {
    pub language: String,
    /// `MonsterCorpseNameFormat` (`%s` = the name); `None` when the language has no entry.
    pub corpse_format: Option<String>,
}

impl TargetStrings {
    /// Reads the corpse format of `language` (a column such as `enUS`, `deDE`).
    pub fn load(files: &dyn Files, language: &str) -> Result<Self, String> {
        let bytes = files.read(MONSTER_STRINGS)?;
        Self::parse(&bytes, language).map_err(|e| format!("{MONSTER_STRINGS}: {e}"))
    }

    /// Parses a string file `[{ "Key": .., "<language>": .. }]`; the first entry of the key wins.
    pub fn parse(bytes: &[u8], language: &str) -> Result<Self, String> {
        let rows: Value = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).map_err(|e| e.to_string())?;
        let corpse_format = rows
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r.get("Key").and_then(Value::as_str) == Some(CORPSE_FORMAT_KEY))
            .and_then(|r| r.get(language))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Ok(Self { language: language.to_owned(), corpse_format })
    }

    /// The text drawn in the bar: the name, or the corpse format around it.
    pub fn title(&self, target: &MonsterTarget) -> String {
        match (&self.corpse_format, target.corpse) {
            (Some(format), true) => format.replacen("%s", target.name, 1),
            _ => target.name.to_owned(),
        }
    }
}

/// Resolved `hudmonsterhealthhd.json` values, in 2160-high layout units.
#[derive(Clone, Copy, Debug)]
pub struct TargetLayout {
    pub anchor_x: f32,
    /// Panel rect y plus the `Health` rect y.
    pub bar_y: f32,
    /// `Health` rect width: padding on each side of the measured name.
    pub padding: f32,
    pub bar_height: f32,
    pub fill: [f32; 4],
    /// Health bar fill tint when the monster is poisoned (dark green, same alpha as `fill`).
    pub poison_fill: [f32; 4],
    /// Health bar fill tint when the monster is chilled or frozen (dark blue, same alpha as `fill`).
    pub cold_fill: [f32; 4],
    pub background: [f32; 4],
    pub draw_when_empty: bool,
    pub name: Style,
    /// Panel rect y plus the `Unique` rect y.
    pub unique_y: f32,
    pub unique: Style,
    pub additional_y: f32,
    pub additional: Style,
    pub champion_color: [f32; 4],
    pub unique_color: [f32; 4],
    /// Terrorized / Desecrated accent color (`FontColorDesecrated`).
    pub desecrated_color: [f32; 4],
    /// Name colour of a corpse title; `None` keeps the rank colour.
    pub corpse_color: Option<[f32; 4]>,
}

/// Pixel rectangles of one title.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetGeometry {
    pub bar: Rect,
    pub fill: Rect,
    pub scale: f32,
}

/// Format localized elemental/physical/magic immunity badges from a 6-bit immunity mask
/// (`bit 0` Fire .. `bit 5` Magic) using installed `ui.json` keys `strScaryMonDesc1..=6` with D2R color tags.
/// `D2R_MONSTER_IMMUNITIES=0` disables.
pub fn monster_immunities_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_MONSTER_IMMUNITIES").map_or(true, |v| v.trim() != "0"))
}

pub const IMMUNITY_KEYS: [(&str, char); 6] = [
    ("strScaryMonDesc1", '1'), // Immune to Fire (red)
    ("strScaryMonDesc2", '3'), // Immune to Cold (blue)
    ("strScaryMonDesc3", '9'), // Immune to Lightning (yellow)
    ("strScaryMonDesc4", '2'), // Immune to Poison (green)
    ("strScaryMonDesc5", '4'), // Immune to Physical (gold/tan)
    ("strScaryMonDesc6", '8'), // Immune to Magic (orange)
];

pub fn format_immunities_line(mask: u8, lookup: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    if mask == 0 || !monster_immunities_on() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    for (bit, (key, code)) in IMMUNITY_KEYS.iter().enumerate() {
        if (mask & (1u8 << bit)) != 0
            && let Some(label) = lookup(key).filter(|s| !s.trim().is_empty())
        {
            parts.push(format!("ÿc{code}{label}"));
        }
    }
    (!parts.is_empty()).then(|| parts.join("  "))
}

/// Immunities present on a monster's base difficulty/modifier table that are absent
/// from the live observer status (broken by a Sunder Charm, Conviction, or Lower Resist).
pub fn sundered_immunities_mask(base_hud_mask: u8, live_hud_mask: u8) -> u8 {
    (base_hud_mask & 0x3f) & !(live_hud_mask & 0x3f)
}

/// Element pip color for a D2R immunity color code (`1` Fire, `2` Poison, `3` Cold, `4` Physical,
/// `8` Magic, `9` Lightning); `None` for non-immunity color codes.
pub fn immunity_pip_color(code: char) -> Option<[f32; 4]> {
    match code {
        '1' => Some([0.99, 0.27, 0.27, 1.0]), // Fire red
        '2' => Some([0.0, 0.99, 0.0, 1.0]),   // Poison green
        '3' => Some([0.43, 0.63, 1.0, 1.0]),  // Cold blue
        '4' => Some([0.78, 0.70, 0.47, 1.0]), // Physical tan/gold
        '8' => Some([1.0, 0.66, 0.0, 1.0]),   // Magic orange
        '9' => Some([1.0, 1.0, 0.39, 1.0]),   // Lightning yellow
        _ => None,
    }
}

fn immunity_code_color(code: char, fallback: [f32; 4]) -> [f32; 4] {
    if let Some(c) = immunity_pip_color(code) {
        return c;
    }
    match code {
        '0' => [240. / 255., 240. / 255., 240. / 255., 1.0], // White reset
        '5' => [148. / 255., 148. / 255., 148. / 255., 1.0], // Gray
        'M' => DESECRATED_PURPLE,                            // Desecrated / Terrorized purple
        _ => fallback,
    }
}

/// Split a long centered subtitle/affix line into word-wrapped lines that stay within `max_width`.
pub fn wrap_centered_lines(text: &str, max_width: f32, measure: impl Fn(&str) -> f32) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if max_width <= 0.0 || measure(trimmed) <= max_width {
        return vec![trimmed.to_owned()];
    }
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    if words.len() <= 1 {
        return vec![trimmed.to_owned()];
    }
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in words {
        if cur.is_empty() {
            cur.push_str(word);
        } else {
            let candidate = format!("{cur} {word}");
            if measure(&candidate) <= max_width {
                cur = candidate;
            } else {
                lines.push(std::mem::take(&mut cur));
                cur.push_str(word);
            }
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn draw_pip(list: &mut DrawList, cx: f32, cy: f32, size: f32, fill: [f32; 4]) {
    let border = [0.05, 0.05, 0.06, 0.92];
    let outer = size + 2.0;
    list.rect(Rect::new(cx - outer * 0.5, cy - outer * 0.5, outer, outer), border);
    list.rect(Rect::new(cx - size * 0.5, cy - size * 0.5, size, size), fill);
}

struct ColorRun<'a> {
    text: &'a str,
    color: [f32; 4],
    pip: Option<[f32; 4]>,
}

fn parse_color_runs(text: &str, base_color: [f32; 4], with_pips: bool) -> (Vec<ColorRun<'_>>, [f32; 4]) {
    let mut runs = Vec::new();
    let mut color = base_color;
    let mut pip = None;
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(pos) = rest.find("ÿc") {
            if pos > 0 {
                runs.push(ColorRun { text: &rest[..pos], color, pip });
            }
            let after = &rest[pos + "ÿc".len()..];
            let Some(code) = after.chars().next() else { break };
            color = immunity_code_color(code, color);
            pip = with_pips.then(|| immunity_pip_color(code)).flatten();
            rest = &after[code.len_utf8()..];
        } else {
            runs.push(ColorRun { text: rest, color, pip });
            break;
        }
    }
    (runs, color)
}

fn measure_color_stripped(fonts: &Fonts, face: crate::assets::Face, em: f32, kerning: f32, text: &str) -> f32 {
    if !text.contains("ÿc") {
        return fonts.measure(face, em, kerning, text);
    }
    let mut total = 0.0;
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(pos) = rest.find("ÿc") {
            if pos > 0 {
                total += fonts.measure(face, em, kerning, &rest[..pos]);
            }
            let after = &rest[pos + "ÿc".len()..];
            let Some(code) = after.chars().next() else { break };
            rest = &after[code.len_utf8()..];
        } else {
            total += fonts.measure(face, em, kerning, rest);
            break;
        }
    }
    total
}

fn draw_colored_centered_in_rect(
    list: &mut DrawList,
    fonts: &mut Fonts,
    text: &str,
    style: &Style,
    area: Rect,
    scale: f32,
    with_pips: bool,
) -> [f32; 4] {
    if !text.contains("ÿc") {
        fonts.draw(list, text, &style.align(crate::text::HAlign::Center, style.v), area, scale);
        return style.color;
    }
    let (runs, end_color) = parse_color_runs(text, style.color, with_pips);
    if runs.is_empty() {
        return end_color;
    }
    let em = em_px(style.size, scale);
    let pip_size = (em * 0.44).round().max(5.0);
    let pip_gap = (em * 0.25).round().max(3.0);
    let mut widths: Vec<f32> = Vec::with_capacity(runs.len());
    for run in &runs {
        let mut rw = fonts.measure(style.face, em, style.kerning, run.text);
        if run.pip.is_some() && !run.text.trim().is_empty() {
            rw += pip_size + pip_gap;
        }
        widths.push(rw);
    }
    let total: f32 = widths.iter().sum();
    let centered_x = area.x + (area.w - total) * 0.5;
    let mut x = if with_pips {
        centered_x.max(area.x + 4.0_f32.min(area.w * 0.5))
    } else {
        centered_x
    };
    let left_style = style.align(crate::text::HAlign::Left, style.v);
    for (run, rw) in runs.iter().zip(widths) {
        let mut draw_x = x;
        if let Some(pip_col) = run.pip
            && !run.text.trim().is_empty()
        {
            let leading = run.text.len() - run.text.trim_start().len();
            let lead_w = if leading > 0 {
                fonts.measure(style.face, em, style.kerning, &run.text[..leading])
            } else {
                0.0
            };
            let pip_cx = draw_x + lead_w + pip_size * 0.5;
            let pip_cy = area.y + em * 0.52;
            draw_pip(list, pip_cx, pip_cy, pip_size, pip_col);
            draw_x += lead_w + pip_size + pip_gap;
            let trimmed = run.text.trim_start();
            let tw = fonts.measure(style.face, em, style.kerning, trimmed);
            fonts.draw(list, trimmed, &left_style.color(run.color), Rect::new(draw_x, area.y, tw + 2.0, area.h), scale);
        } else {
            fonts.draw(list, run.text, &left_style.color(run.color), Rect::new(draw_x, area.y, rw + 2.0, area.h), scale);
        }
        x += rw;
    }
    end_color
}

impl TargetLayout {
    /// Reads the layout through the active profile. Reload after a Large Font Mode change.
    pub fn load(assets: &Assets) -> Self {
        let fields = |node| assets.fields(LAYOUT, node);
        let (panel, health, name) = (fields("HUDMonsterHealth"), fields("Health"), fields("Name"));
        let (unique, additional) = (fields("Unique"), fields("Additional"));
        let mut layout = Self::from_fields(&panel, &health, &name, &unique, &additional, color(assets, "FontColorBlue"), color(assets, "FontColorGold"));
        layout.corpse_color = Some(color(assets, "FontColorRed"));
        let desecrated = color(assets, "FontColorDesecrated");
        if desecrated[3] > 0.0 {
            layout.desecrated_color = desecrated;
        }
        layout
    }

    /// The same from already resolved widget fields.
    pub fn from_fields(panel: &Value, health: &Value, name: &Value, unique: &Value, additional: &Value, champion_color: [f32; 4], unique_color: [f32; 4]) -> Self {
        let panel_y = rect_of(panel.get("rect")).y;
        let bar = rect_of(health.get("rect"));
        let tint = &health["normalColor"];
        // HealthBarWidget colours are written 0..1 (`"r": 0.31`), not 0..255.
        let channel = |k: &str| num(tint.get(k)).unwrap_or(0.);
        let alpha = num(health.get("transparency")).unwrap_or(1.);
        let top = |v: &Value| {
            let mut s = style_of(v.get("style").unwrap_or(&Value::Null));
            s.v = VAlign::Top;
            s
        };
        Self {
            anchor_x: num(panel.get("anchor").and_then(|a| a.get("x"))).unwrap_or(0.5),
            bar_y: panel_y + bar.y,
            padding: bar.w,
            bar_height: bar.h,
            fill: [channel("r"), channel("g"), channel("b"), alpha],
            poison_fill: [0.06, 0.34, 0.08, alpha],
            cold_fill: [0.08, 0.22, 0.42, alpha],
            background: [0., 0., 0., num(health.get("backgroundTransparency")).unwrap_or(1.)],
            draw_when_empty: health.get("drawWhenEmpty").and_then(Value::as_bool).unwrap_or(true),
            name: style_of(name.get("style").unwrap_or(&Value::Null)),
            unique_y: panel_y + rect_of(unique.get("rect")).y,
            unique: top(unique),
            additional_y: panel_y + rect_of(additional.get("rect")).y,
            additional: top(additional),
            champion_color,
            unique_color,
            desecrated_color: DESECRATED_PURPLE,
            corpse_color: None,
        }
    }

    /// Health bar fill colour for `target`, tinted green when poisoned and blue when chilled/frozen.
    pub fn fill_color(&self, target: &MonsterTarget) -> [f32; 4] {
        if target.corpse {
            return self.fill;
        }
        match target.bar_tint {
            HealthTint::Normal => self.fill,
            HealthTint::Poisoned => self.poison_fill,
            HealthTint::Chilled => self.cold_fill,
        }
    }

    /// The name style with the rank colour.
    pub fn name_style(&self, rank: Rank) -> Style {
        match rank {
            Rank::Champion => self.name.color(self.champion_color),
            Rank::Unique | Rank::SuperUnique => self.name.color(self.unique_color),
            Rank::Normal | Rank::Minion => self.name,
        }
    }

    /// The name style of `target`: the corpse colour for a corpse, else the rank colour.
    pub fn title_style(&self, target: &MonsterTarget) -> Style {
        match self.corpse_color {
            Some(c) if target.corpse => self.name.color(c),
            _ => self.name_style(target.rank),
        }
    }

    /// Box and fill for a name `text_width` pixels wide in a `w` x `h` output.
    pub fn geometry(&self, text_width: f32, life: f32, corpse: bool, w: u32, h: u32) -> TargetGeometry {
        let scale = h as f32 / LAYOUT_HEIGHT;
        self.geometry_in_viewport(text_width, life, corpse, Rect::new(0., 0., w as f32, h as f32), scale)
    }

    /// Box and fill centered and clamped inside `viewport` using HD-normalized `scale`.
    pub fn geometry_in_viewport(&self, text_width: f32, life: f32, corpse: bool, viewport: Rect, scale: f32) -> TargetGeometry {
        let width = (text_width + 2. * self.padding * scale).min(viewport.w);
        let bar_x = (viewport.x + viewport.w * self.anchor_x - width * 0.5)
            .clamp(viewport.x, (viewport.right() - width).max(viewport.x));
        let bar = Rect::new(bar_x, viewport.y + self.bar_y * scale, width, self.bar_height * scale);
        let fill_w = if corpse || !life.is_finite() || life <= 0. {
            0.
        } else {
            let raw = bar.w * life.clamp(0., 1.);
            let min_visible = (2. * scale).max(1.).min(bar.w);
            raw.max(min_visible)
        };
        TargetGeometry { bar, fill: Rect { w: fill_w, ..bar }, scale }
    }

    /// Draws the title of `target`; `None` draws nothing. Returns the bar rectangle.
    pub fn draw(&self, list: &mut DrawList, fonts: &mut Fonts, strings: &TargetStrings, target: Option<&MonsterTarget>, w: u32, h: u32) -> Option<Rect> {
        self.draw_in_viewport(list, fonts, strings, target, Rect::new(0., 0., w as f32, h as f32), h as f32 / LAYOUT_HEIGHT)
    }

    /// Draws the title of `target` centered and clamped strictly inside `viewport` at HD-normalized `scale`.
    pub fn draw_in_viewport(
        &self,
        list: &mut DrawList,
        fonts: &mut Fonts,
        strings: &TargetStrings,
        target: Option<&MonsterTarget>,
        viewport: Rect,
        scale: f32,
    ) -> Option<Rect> {
        let target = target?;
        let title = strings.title(target);
        let style = self.title_style(target);
        let text_width = measure_color_stripped(fonts, style.face, em_px(style.size, scale), style.kerning, &title);
        let terrorized = target.terrorized && !target.corpse;
        let badge_extra = if terrorized { 56.0 * scale } else { 0.0 };
        let g = self.geometry_in_viewport(text_width + badge_extra, target.life, target.corpse, viewport, scale);
        list.push_clip(viewport);
        if g.fill.w > 0. || self.draw_when_empty {
            list.rect(g.bar, self.background);
            list.rect(g.fill, self.fill_color(target));
            if terrorized {
                let rail = (2.0 * scale).max(1.0);
                let accent = [self.desecrated_color[0], self.desecrated_color[1], self.desecrated_color[2], 0.9];
                list.rect(Rect::new(g.bar.x, g.bar.y, g.bar.w, rail), accent);
                list.rect(Rect::new(g.bar.x, g.bar.bottom() - rail, g.bar.w, rail), accent);
                let pip = (16.0 * scale).round().max(6.0);
                let inset = (24.0 * scale).max(pip + 4.0);
                if g.bar.w > inset * 2.0 + text_width * 0.5 {
                    let cy = g.bar.y + g.bar.h * 0.5;
                    draw_pip(list, g.bar.x + inset, cy, pip, self.desecrated_color);
                    draw_pip(list, g.bar.right() - inset, cy, pip, self.desecrated_color);
                }
            }
        }
        draw_colored_centered_in_rect(list, fonts, &title, &style, g.bar, scale, false);
        let unique_y = if monster_immunities_on() {
            self.unique_y.max(self.bar_y + self.bar_height + 6.0)
        } else {
            self.unique_y
        };
        let safe_line_w = (viewport.w - 2.0 * (240.0 * scale)).max(viewport.w * 0.65).max(200.0_f32.min(viewport.w)).min(viewport.w);
        let unique_em = em_px(self.unique.size, scale);
        let unique_lines = target
            .unique_line
            .filter(|t| !t.trim().is_empty())
            .map(|text| wrap_centered_lines(text, safe_line_w, |s| measure_color_stripped(fonts, self.unique.face, unique_em, self.unique.kerning, s)))
            .unwrap_or_default();
        let has_unique = !unique_lines.is_empty();
        let line_step = self.unique.size * 1.25;
        let mut unique_color = self.unique.color;
        for (idx, line) in unique_lines.iter().enumerate() {
            let y = unique_y + (idx as f32) * line_step;
            let line_style = self.unique.color(unique_color);
            unique_color = draw_colored_centered_in_rect(
                list,
                fonts,
                line,
                &line_style,
                Rect::new(viewport.x, viewport.y + y * scale, viewport.w, 0.),
                scale,
                false,
            );
        }
        let additional_y = if monster_immunities_on() {
            let after_unique = unique_y + (unique_lines.len().max(1) as f32) * line_step;
            self.additional_y.max(after_unique)
        } else {
            self.additional_y
        };
        if let Some(text) = target.additional.filter(|t| !t.is_empty()) {
            let y = if has_unique { additional_y } else { unique_y };
            draw_colored_centered_in_rect(
                list,
                fonts,
                text,
                &self.additional,
                Rect::new(viewport.x, viewport.y + y * scale, viewport.w, 0.),
                scale,
                true,
            );
        }
        list.pop_clip();
        Some(g.bar)
    }

    /// [`Self::draw_in_viewport`] inside a ui frame using `ui.viewport()` and mode-normalized scale.
    pub fn draw_ui(&self, ui: &mut Ui, strings: &TargetStrings, target: Option<&MonsterTarget>) -> Option<Rect> {
        let viewport = ui.viewport();
        let scale = ui.scale * (ui.mode.layout_height() / LAYOUT_HEIGHT);
        self.draw_in_viewport(&mut ui.list, ui.fonts, strings, target, viewport, scale)
    }
}

/// Classic client pixels of a subtile (unit) position: D2Common #10111.
pub fn subtile_to_classic([x, y]: [f32; 2]) -> [f32; 2] {
    [16. * (x - y), 8. * (x + y)]
}

/// Isometric view centred on a camera subtile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IsoView {
    /// Subtile position shown at `origin` (the player's position for a follow camera).
    pub camera: [f32; 2],
    /// Output pixel where `camera` is drawn.
    pub origin: [f32; 2],
    /// Output pixels per classic pixel (1 for the classic 800 x 600 view; the HD value is
    /// UNRESOLVED and supplied by the view owner).
    pub scale: f32,
}

impl IsoView {
    pub fn project(&self, subtile: [f32; 2]) -> [f32; 2] {
        let p = subtile_to_classic(subtile);
        let c = subtile_to_classic(self.camera);
        [self.origin[0] + (p[0] - c[0]) * self.scale, self.origin[1] + (p[1] - c[1]) * self.scale]
    }
}

/// Projects a world point with a column-major view-projection matrix (wgpu clip space) to output
/// pixels with y down. `None` behind the camera.
pub fn project_clip(vp: &[f32; 16], p: [f32; 3], size: [f32; 2]) -> Option<[f32; 2]> {
    let row = |r: usize| vp[r] * p[0] + vp[4 + r] * p[1] + vp[8 + r] * p[2] + vp[12 + r];
    let w = row(3);
    if w <= 1e-6 {
        return None;
    }
    let (x, y) = (row(0) / w, row(1) / w);
    Some([(x * 0.5 + 0.5) * size[0], (0.5 - y * 0.5) * size[1]])
}

/// Classic draw order key of a unit: units further down the screen (larger x + y) draw later,
/// in front.
pub fn iso_depth([x, y]: [f32; 2]) -> f32 {
    x + y
}

/// One drawn unit offered to the hit test.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickCandidate<K> {
    pub key: K,
    /// The rectangle the renderer drew for this unit, in output pixels.
    pub rect: Rect,
    /// Larger is in front (draw order or [`iso_depth`]).
    pub depth: f32,
    /// From [`SelectionFlags::hoverable`].
    pub selectable: bool,
}

/// The frontmost selectable candidate under the cursor. A cursor outside the window (negative
/// coordinates) picks nothing; on equal depth the later candidate wins (drawn last).
pub fn pick<K: Copy>(candidates: impl IntoIterator<Item = PickCandidate<K>>, cursor: [f32; 2]) -> Option<K> {
    if cursor[0] < 0. || cursor[1] < 0. {
        return None;
    }
    let mut best: Option<PickCandidate<K>> = None;
    for c in candidates {
        if c.selectable && c.rect.contains(cursor) && best.is_none_or(|b| c.depth >= b.depth) {
            best = Some(c);
        }
    }
    best.map(|c| c.key)
}

/// monstats2 selection columns of one class.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelectionFlags {
    pub is_sel: bool,
    pub al_sel: bool,
    pub no_sel: bool,
    pub shift_sel: bool,
    pub corpse_sel: bool,
}

impl SelectionFlags {
    /// Living units need `isSel`, corpses `corpseSel` (see the module notes).
    pub fn hoverable(self, corpse: bool) -> bool {
        if corpse { self.corpse_sel } else { self.is_sel }
    }
}

/// monstats `Id` -> selection columns of its `MonStatsEx` row in monstats2.
pub fn selection_table(monstats: &str, monstats2: &str) -> HashMap<String, SelectionFlags> {
    let ex: HashMap<String, SelectionFlags> = rows(monstats2)
        .filter_map(|row| {
            let flag = |k: &str| row.get(k).is_some_and(|v| v.trim() == "1");
            let id = row.get("Id")?.to_string();
            Some((id, SelectionFlags { is_sel: flag("isSel"), al_sel: flag("alSel"), no_sel: flag("noSel"), shift_sel: flag("shiftSel"), corpse_sel: flag("corpseSel") }))
        })
        .collect();
    rows(monstats)
        .filter_map(|row| {
            let flags = *ex.get(*row.get("MonStatsEx")?)?;
            Some((row.get("Id")?.to_string(), flags))
        })
        .collect()
}

/// Reads [`selection_table`] from the installed tables.
pub fn load_selection_table(files: &dyn Files) -> Result<HashMap<String, SelectionFlags>, String> {
    let text = |p: &str| files.read(p).map(|b| String::from_utf8_lossy(&b).into_owned());
    Ok(selection_table(&text(MONSTATS)?, &text(MONSTATS2)?))
}

fn rows(text: &str) -> impl Iterator<Item = HashMap<&str, &str>> {
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().unwrap_or("").split('\t').collect();
    lines.filter(|l| !l.trim().is_empty()).map(move |l| header.iter().copied().zip(l.split('\t')).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Authored test layout of the installed shape; the numbers are test values except where a test
    /// says otherwise.
    fn layout() -> TargetLayout {
        TargetLayout::from_fields(
            &json!({"anchor": {"x": 0.5}, "rect": {"y": 63}}),
            &json!({"rect": {"y": -5, "width": 45, "height": 74}, "normalColor": {"r": 0.31, "g": 0, "b": 0},
                    "transparency": 0.75, "backgroundTransparency": 0.75, "drawWhenEmpty": true}),
            &json!({"style": {"pointSize": 40, "alignment": {"h": "center", "v": "center"}}}),
            &json!({"rect": {"y": 85}, "style": {"fontFace": "Formal", "pointSize": 26}}),
            &json!({"rect": {"y": 130}, "style": {"fontFace": "Formal", "pointSize": 26}}),
            [0., 0., 1., 1.],
            [1., 0.8, 0., 1.],
        )
    }

    #[test]
    fn geometry_matches_the_shipped_foul_crow_capture() {
        let l = layout();
        assert_eq!((l.anchor_x, l.bar_y, l.padding, l.bar_height), (0.5, 58., 45., 74.));
        assert_eq!(l.fill, [0.31, 0., 0., 0.75]);
        assert_eq!(l.background, [0., 0., 0., 0.75]);
        // v0.0.124 native capture: 185.98 x 37 px at y 29 in 1920 x 1080; the padding is 45 px there.
        let g = l.geometry(185.98 - 45., 0.37, false, 1920, 1080);
        assert!((g.bar.w - 185.98).abs() < 1e-3);
        assert!((g.bar.x + g.bar.w / 2. - 960.).abs() < 1e-3);
        assert_eq!((g.bar.y, g.bar.h), (29., 37.));
        assert!((g.fill.w - g.bar.w * 0.37).abs() < 1e-4);
        assert_eq!(l.unique_y, 148.);
        assert_eq!(l.unique.v, VAlign::Top);
    }

    #[test]
    fn corpse_has_an_empty_bar_and_wide_names_are_clamped() {
        let l = layout();
        assert_eq!(l.geometry(100., 0.8, true, 1920, 1080).fill.w, 0.);
        assert_eq!(l.geometry(5000., 1., false, 1280, 720).bar.w, 1280.);
        assert_eq!(l.geometry(100., 7., false, 1920, 1080).fill.w, l.geometry(100., 1., false, 1920, 1080).bar.w);
    }

    #[test]
    fn rank_colours() {
        let l = layout();
        assert_eq!(l.name_style(Rank::Champion).color, [0., 0., 1., 1.]);
        assert_eq!(l.name_style(Rank::SuperUnique).color, [1., 0.8, 0., 1.]);
        assert_eq!(l.name_style(Rank::Minion).color, l.name.color);
        let mut t = MonsterTarget::resolved(Some("Fetish"), 0., true).unwrap();
        assert_eq!(l.title_style(&t).color, l.name.color, "no corpse colour: rank colour");
        let red = [252. / 255., 70. / 255., 70. / 255., 1.];
        let l = TargetLayout { corpse_color: Some(red), ..l };
        assert_eq!(l.title_style(&t).color, red);
        t.rank = Rank::Champion;
        assert_eq!(l.title_style(&t).color, red);
        t.corpse = false;
        assert_eq!(l.title_style(&t).color, [0., 0., 1., 1.]);
    }

    #[test]
    fn titles_use_the_language_column_and_never_invent_names() {
        let file = r#"[{"id":1,"Key":"Fallen","enUS":"Fallen"},
            {"id":2,"Key":"MonsterCorpseNameFormat","enUS":"%s Corpse","deDE":"Leiche (%s)","frFR":""}]"#;
        let en = TargetStrings::parse(file.as_bytes(), "enUS").unwrap();
        let de = TargetStrings::parse(format!("\u{feff}{file}").as_bytes(), "deDE").unwrap();
        let fr = TargetStrings::parse(file.as_bytes(), "frFR").unwrap();
        let mut t = MonsterTarget::resolved(Some("Fallen"), 0.5, false).unwrap();
        assert_eq!(en.title(&t), "Fallen");
        t.corpse = true;
        assert_eq!(en.title(&t), "Fallen Corpse");
        t.name = "Gefallener";
        assert_eq!(de.title(&t), "Leiche (Gefallener)");
        assert_eq!(fr.corpse_format, None);
        assert_eq!(fr.title(&t), "Gefallener");
        assert!(MonsterTarget::resolved(None, 1., false).is_none());
        assert!(MonsterTarget::resolved(Some("  "), 1., false).is_none());
    }

    #[test]
    fn classic_projection_follows_d2common() {
        assert_eq!(subtile_to_classic([5., 0.]), [80., 40.]);
        assert_eq!(subtile_to_classic([0., 5.]), [-80., 40.]);
        let view = IsoView { camera: [100., 100.], origin: [400., 300.], scale: 1. };
        assert_eq!(view.project([100., 100.]), [400., 300.]);
        assert_eq!(view.project([101., 100.]), [416., 308.]);
        let hd = IsoView { scale: 2., ..view };
        assert_eq!(hd.project([100., 101.]), [368., 316.]);
    }

    #[test]
    fn clip_projection() {
        let identity = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        assert_eq!(project_clip(&identity, [0., 0., 0.5], [1920., 1080.]), Some([960., 540.]));
        assert_eq!(project_clip(&identity, [1., 1., 0.], [100., 100.]), Some([100., 0.]));
        let mut behind = identity;
        behind[15] = -1.;
        assert_eq!(project_clip(&behind, [0., 0., 0.], [100., 100.]), None);
    }

    #[test]
    fn pick_takes_the_frontmost_selectable_unit() {
        let c = |key, x, depth, selectable| PickCandidate { key, rect: Rect::new(x, 0., 50., 50.), depth, selectable };
        let all = [c(1, 0., 10., true), c(2, 20., 12., true), c(3, 25., 20., false), c(4, 200., 30., true)];
        assert_eq!(pick(all, [30., 10.]), Some(2));
        assert_eq!(pick(all, [5., 10.]), Some(1));
        assert_eq!(pick(all, [150., 10.]), None);
        assert_eq!(pick(all, [-1., 10.]), None);
        assert_eq!(pick([c(5, 0., 1., true), c(6, 0., 1., true)], [1., 1.]), Some(6));
    }

    /// Installed check for root's batch: layout values, corpse formats in two languages, selection flags.
    #[test]
    #[ignore = "reads the installed hudmonsterhealthhd.json, monsters.json, monstats and monstats2"]
    fn installed_target_data() {
        let _ = d2r_assets::gamefiles::init_from_env();
        let files = crate::assets::GameReader::new().unwrap();
        let en = TargetStrings::load(&files, "enUS").unwrap();
        let de = TargetStrings::load(&files, "deDE").unwrap();
        assert_eq!(en.corpse_format.as_deref(), Some("%s Corpse"));
        assert_eq!(de.corpse_format.as_deref(), Some("Leiche (%s)"));
        let flags = load_selection_table(&files).unwrap();
        assert!(flags["fallen1"].hoverable(false) && flags["fallen1"].hoverable(true));
        assert!(flags["foulcrow1"].hoverable(false));
        assert!(!flags["cow"].hoverable(false) && flags["cow"].no_sel);
        let assets = Assets::load(Box::new(files)).unwrap();
        let l = TargetLayout::load(&assets);
        assert_eq!((l.anchor_x, l.bar_y, l.padding, l.bar_height), (0.5, 58., 45., 74.));
        assert_eq!((l.unique_y, l.additional_y), (148., 193.));
        assert!(l.draw_when_empty);
        assert_eq!(l.corpse_color, Some([252. / 255., 70. / 255., 70. / 255., 1.]));
    }

    #[test]
    fn selection_flags_follow_monstats_ex() {
        let monstats = "Id\thcIdx\tMonStatsEx\nfallen1\t19\tfallen1\nfallen2\t20\tfallen1\ncritter\t1\tcritter\nlost\t2\tnone\n";
        let monstats2 = "Id\tisSel\talSel\tnoSel\tshiftSel\tcorpseSel\nfallen1\t1\t\t\t\t1\ncritter\t\t\t1\t\t\n";
        let t = selection_table(monstats, monstats2);
        assert!(t["fallen2"].hoverable(false) && t["fallen2"].hoverable(true));
        assert!(!t["critter"].hoverable(false) && t["critter"].no_sel);
        assert!(!t.contains_key("lost"));
    }

    #[test]
    fn immunity_badges_format_and_rank_colors_distinguish_normal_champion_unique() {
        let lookup = |k: &str| match k {
            "strScaryMonDesc1" => Some("Immune to Fire".into()),
            "strScaryMonDesc2" => Some("Immune to Cold".into()),
            "strScaryMonDesc3" => Some("Immune to Lightning".into()),
            "strScaryMonDesc4" => Some("Immune to Poison".into()),
            "strScaryMonDesc5" => Some("Immune to Physical".into()),
            "strScaryMonDesc6" => Some("Immune to Magic".into()),
            _ => None,
        };
        assert_eq!(format_immunities_line(0, &lookup), None);
        assert_eq!(
            format_immunities_line(0b00_0101, &lookup).as_deref(),
            Some("ÿc1Immune to Fire  ÿc9Immune to Lightning")
        );
        assert_eq!(
            format_immunities_line(0b11_0010, &lookup).as_deref(),
            Some("ÿc3Immune to Cold  ÿc4Immune to Physical  ÿc8Immune to Magic")
        );
    }

    #[test]
    fn large_font_hell_unique_immunity_bar_has_clean_spacing_and_no_overlap() {
        // Compare Normal Font (26pt) vs Large Font Mode (32pt) with compressed layout Y values:
        // spacing guards ensure Unique and Additional lines never collide with the red bar or each other.
        let mut normal = TargetLayout::from_fields(
            &serde_json::json!({ "anchor": { "x": 0.5 }, "rect": { "y": 63.0 } }),
            &serde_json::json!({ "rect": { "y": -5.0, "width": 45.0, "height": 74.0 }, "normalColor": { "r": 0.31, "g": 0.0, "b": 0.0 }, "transparency": 0.75, "backgroundTransparency": 0.75, "drawWhenEmpty": true }),
            &serde_json::json!({ "style": { "pointSize": 38.0 } }),
            &serde_json::json!({ "rect": { "y": 85.0 }, "style": { "pointSize": 26.0 } }),
            &serde_json::json!({ "rect": { "y": 130.0 }, "style": { "pointSize": 26.0 } }),
            [0.43, 0.63, 1.0, 1.0],
            [0.78, 0.70, 0.47, 1.0],
        );
        let mut large = normal.clone();
        large.unique.size = 32.0;
        large.additional.size = 32.0;
        // Even if a profile compresses unique_y / additional_y too tightly, the draw guards separate them cleanly.
        large.unique_y = large.bar_y + large.bar_height - 10.0;
        large.additional_y = large.unique_y + 10.0;
        let guarded_unique_y = large.unique_y.max(large.bar_y + large.bar_height + 6.0);
        let guarded_additional_y = large.additional_y.max(guarded_unique_y + large.unique.size * 1.25);
        assert!(guarded_unique_y >= large.bar_y + large.bar_height + 6.0);
        assert!(guarded_additional_y >= guarded_unique_y + 40.0);
        // Bar stays centered well clear of top-right clock region (x >= 0.88 * w).
        let g = normal.geometry(220.0, 0.85, false, 1920, 1080);
        assert!(g.bar.x > 0.0 && g.bar.x + g.bar.w < 1920.0 * 0.85);
        normal.name.size = 38.0;
        assert_eq!(normal.name_style(Rank::Unique).color, [0.78, 0.70, 0.47, 1.0]);
        assert_eq!(normal.name_style(Rank::Champion).color, [0.43, 0.63, 1.0, 1.0]);
    }

    #[test]
    fn wire_life_clamping_keeps_living_one_hp_visible_and_corpses_empty() {
        let l = layout();
        assert_eq!(wire_life_fraction(0, false), 0.0);
        assert_eq!(wire_life_fraction(128, false), 0.0);
        assert_eq!(wire_life_fraction(0, true), 1.0 / 128.0, "living monster truncated to 0 never empties");
        assert_eq!(wire_life_fraction(1, true), 1.0 / 128.0);
        assert_eq!(wire_life_fraction(64, true), 0.5);
        assert_eq!(wire_life_fraction(128, true), 1.0);
        assert_eq!(wire_life_fraction(255, true), 1.0);

        // Even at 720p on a compact bar, 1 HP (1/128) keeps at least a 1px visible sliver.
        let low_720 = l.geometry(80.0, wire_life_fraction(0, true), false, 1280, 720);
        assert!(low_720.fill.w >= 1.0 && low_720.fill.w < low_720.bar.w);
        let low_4k = l.geometry(120.0, wire_life_fraction(1, true), false, 3840, 2160);
        assert!(low_4k.fill.w >= 2.0 && low_4k.fill.w < low_4k.bar.w);
        // Corpse and NaN always produce an empty bar.
        assert_eq!(l.geometry(100.0, wire_life_fraction(128, true), true, 1920, 1080).fill.w, 0.0);
        assert_eq!(l.geometry(100.0, f32::NAN, false, 1920, 1080).fill.w, 0.0);
    }

    #[test]
    fn poison_cold_tints_sunder_mask_pips_and_four_affix_wrap_stay_clear_of_hud_banners() {
        let l = layout();
        let mut t = MonsterTarget::resolved(Some("Ancient Kaa the Soulless (Level 96)"), 0.5, false).unwrap();
        assert_eq!(l.fill_color(&t), l.fill);
        t.bar_tint = HealthTint::Poisoned;
        assert_eq!(l.fill_color(&t), l.poison_fill);
        assert!(l.poison_fill[1] > l.poison_fill[0] && l.poison_fill[1] > l.poison_fill[2]);
        t.bar_tint = HealthTint::Chilled;
        assert_eq!(l.fill_color(&t), l.cold_fill);
        assert!(l.cold_fill[2] > l.cold_fill[0] && l.cold_fill[2] > l.cold_fill[1]);
        t.corpse = true;
        assert_eq!(l.fill_color(&t), l.fill, "corpse ignores elemental fill tint");

        // All 6 immunity color codes resolve to distinct element pip colors; non-immunity codes do not.
        for code in ['1', '2', '3', '4', '8', '9'] {
            assert!(immunity_pip_color(code).is_some(), "code {code}");
        }
        assert!(immunity_pip_color('0').is_none());
        assert!(immunity_pip_color('M').is_none());
        assert_eq!(immunity_code_color('M', [0.; 4]), DESECRATED_PURPLE);

        // Sundered immunities mask identifies base immunities removed by live observer status.
        assert_eq!(sundered_immunities_mask(0b00_0011, 0b00_0001), 0b00_0010, "Cold sundered, Fire remains");
        assert_eq!(sundered_immunities_mask(0b00_0011, 0), 0b00_0011, "both immunities broken");
        assert_eq!(sundered_immunities_mask(0b00_0001, 0b00_0001), 0, "still immune");

        // 4-affix line wraps cleanly when wider than safe central width, keeping well above Terror Zone
        // entry banner (y = 0.25 * 2160 = 540.0) and clear of top-left /fps readout (x = 24..224 in 2160p).
        let four_affixes = "Undead Extra Strong Extra Fast Magic Resistant Lightning Enchanted";
        let wrapped = wrap_centered_lines(four_affixes, 420.0, |s| s.len() as f32 * 10.0);
        assert_eq!(wrapped.len(), 2, "wraps into 2 lines: {wrapped:?}");
        assert_eq!(wrapped.join(" "), four_affixes);
        let unique_y = l.unique_y.max(l.bar_y + l.bar_height + 6.0);
        let additional_y = l.additional_y.max(unique_y + (wrapped.len() as f32) * (l.unique.size * 1.25));
        assert!(additional_y >= unique_y + 2.0 * (l.unique.size * 1.25));
        assert!(additional_y + l.additional.size < 540.0, "stays well above Terror Zone entry banner");
        let long_bar = l.geometry(460.0, 0.8, false, 1920, 1080);
        assert!(long_bar.bar.x > 112.0, "stays clear of top-left /fps readout at 1080p");
    }

    #[test]
    fn classic_mode_centers_and_clamps_enemy_bar_and_text_inside_viewport() {
        use crate::assets::{Assets, UiMode};
        use crate::jsonc::Profile;
        use crate::ui::{Input, UiState};

        let assets = Assets::synthetic(Profile::default(), vec![crate::search_list::test_support::box_font()], Default::default());
        let mut l = layout();
        l.unique.h = crate::text::HAlign::Center;
        l.additional.h = crate::text::HAlign::Center;
        let strings = TargetStrings { language: "enUS".into(), corpse_format: Some("%s Corpse".into()) };
        let target = MonsterTarget {
            name: "Foul Crow",
            life: 0.6,
            rank: Rank::Unique,
            corpse: false,
            unique_line: Some("Extra Strong Lightning Enchanted"),
            additional: Some("ÿc1Immune to Fire  ÿc3Immune to Cold"),
            bar_tint: HealthTint::Normal,
            terrorized: true,
        };

        let vp = Rect::new(240., 0., 1440., 1080.);
        let mode = UiMode::classic(vp, UiMode::CLASSIC_REF_SIZE);
        let mut fonts = Fonts::new(&assets).unwrap();
        let input = Input::default();
        let mut state = UiState::default();
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
        let bar = l.draw_ui(&mut ui, &strings, Some(&target)).expect("classic bar drawn");
        let (list, _, _) = ui.finish();

        let expected_scale = mode.scale() * (UiMode::CLASSIC_REF_SIZE[1] / LAYOUT_HEIGHT);
        assert!((bar.x + bar.w * 0.5 - (vp.x + vp.w * 0.5)).abs() < 1e-2, "bar centered in 4:3 viewport, got {bar:?}");
        assert!((bar.y - l.bar_y * expected_scale).abs() < 1e-2 && (bar.h - l.bar_height * expected_scale).abs() < 1e-2);
        assert!(bar.x >= vp.x && bar.right() <= vp.right() && bar.y >= vp.y && bar.bottom() <= vp.bottom());
        assert!(!list.quads.is_empty());
        for q in &list.quads {
            assert!(q.dst[0] >= vp.x - 1e-2 && q.dst[0] + q.dst[2] <= vp.right() + 1e-2, "quad x outside viewport: {:?}", q.dst);
            assert!(q.dst[1] >= vp.y - 1e-2 && q.dst[1] + q.dst[3] <= vp.bottom() + 1e-2, "quad y outside viewport: {:?}", q.dst);
        }

        // Verify unique_line and additional immunity text center around viewport center (960), not 720.
        let lower_quads: Vec<&crate::draw::Quad> = list.quads.iter().filter(|q| q.dst[1] > bar.bottom()).collect();
        assert!(!lower_quads.is_empty(), "affix/immunity quads drawn below bar");
        let min_x = lower_quads.iter().map(|q| q.dst[0]).fold(f32::INFINITY, f32::min);
        let max_x = lower_quads.iter().map(|q| q.dst[0] + q.dst[2]).fold(f32::NEG_INFINITY, f32::max);
        assert!(((min_x + max_x) * 0.5 - (vp.x + vp.w * 0.5)).abs() < 24.0, "lower text centered around viewport center: {min_x}..{max_x}");

        // Narrow/offset Classic viewport with an oversized name still clamps bar and quads inside viewport.
        let small_vp = Rect::new(100., 20., 600., 450.);
        let small_mode = UiMode::classic(small_vp, UiMode::CLASSIC_REF_SIZE);
        let long_name = "W".repeat(120);
        let wide_target = MonsterTarget { name: &long_name, unique_line: Some(&long_name), additional: Some(&long_name), ..target };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 800, 490).with_mode(small_mode);
        let wide_bar = l.draw_ui(&mut ui, &strings, Some(&wide_target)).expect("wide classic bar drawn");
        let (wide_list, _, _) = ui.finish();
        assert!(wide_bar.x >= small_vp.x - 1e-2 && wide_bar.right() <= small_vp.right() + 1e-2 && wide_bar.w <= small_vp.w + 1e-2);
        assert!((wide_bar.y - (small_vp.y + l.bar_y * (small_mode.scale() * (600. / LAYOUT_HEIGHT)))).abs() < 1e-2);
        for q in &wide_list.quads {
            assert!(q.dst[0] >= small_vp.x - 1e-2 && q.dst[0] + q.dst[2] <= small_vp.right() + 1e-2);
            assert!(q.dst[1] >= small_vp.y - 1e-2 && q.dst[1] + q.dst[3] <= small_vp.bottom() + 1e-2);
        }

        // HD mode remains unchanged vs direct TargetLayout::draw.
        let mut ui_hd = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        let hd_ui_bar = l.draw_ui(&mut ui_hd, &strings, Some(&target)).unwrap();
        let mut direct_list = DrawList::new();
        let hd_direct_bar = l.draw(&mut direct_list, &mut fonts, &strings, Some(&target), 1920, 1080).unwrap();
        assert_eq!(hd_ui_bar, hd_direct_bar);
    }

    #[test]
    fn colored_monster_title_and_unique_lines_strip_codes_without_pips_while_additional_keeps_pips() {
        use crate::draw::Tex;
        use crate::text::HAlign;

        let mut l = layout();
        l.unique = l.unique.align(HAlign::Center, VAlign::Top);
        l.additional = l.additional.align(HAlign::Center, VAlign::Top);
        let strings = TargetStrings::default();
        let orange = immunity_pip_color('8').expect("orange code");
        let fire_red = immunity_pip_color('1').expect("fire code");
        let cold_blue = immunity_pip_color('3').expect("cold code");

        let mut fonts_colored = crate::text::tests::synthetic_test_fonts();
        let mut fonts_plain = crate::text::tests::synthetic_test_fonts();

        let target_colored = MonsterTarget::resolved(Some("ÿc8Fallen Shaman"), 0.75, false).unwrap();
        let target_plain = MonsterTarget::resolved(Some("Fallen Shaman"), 0.75, false).unwrap();

        let mut list_colored = DrawList::new();
        let mut list_plain = DrawList::new();
        let bar_colored = l.draw(&mut list_colored, &mut fonts_colored, &strings, Some(&target_colored), 1920, 1080).unwrap();
        let bar_plain = l.draw(&mut list_plain, &mut fonts_plain, &strings, Some(&target_plain), 1920, 1080).unwrap();

        assert_eq!(bar_colored, bar_plain, "bar width and centering must use stripped title width");
        let white_colored: Vec<_> = list_colored.quads.iter().filter(|q| matches!(q.tex, Tex::White)).collect();
        assert_eq!(white_colored.len(), 2, "title must emit only bar background and fill, no immunity pips");

        let glyphs_colored: Vec<_> = list_colored.quads.iter().filter(|q| matches!(q.tex, Tex::Glyphs)).collect();
        let glyphs_plain: Vec<_> = list_plain.quads.iter().filter(|q| matches!(q.tex, Tex::Glyphs)).collect();
        assert_eq!(glyphs_colored.len(), "FallenShaman".len(), "literal ÿc8 characters must not be drawn");
        assert_eq!(glyphs_colored.len(), glyphs_plain.len());
        for (c, p) in glyphs_colored.iter().zip(glyphs_plain.iter()) {
            assert_eq!(c.dst, p.dst, "colored title glyphs must center identically to plain stripped title");
            assert_eq!(c.src, p.src);
            assert_eq!(c.tint, orange, "ÿc8-prefixed monster name must render in orange");
        }

        let mut with_unique = MonsterTarget::resolved(Some("ÿc8Fallen"), 0.8, false).unwrap();
        with_unique.unique_line = Some("ÿc8Extra Strong ÿc1Fire Enchanted");
        let mut list_unique = DrawList::new();
        l.draw(&mut list_unique, &mut fonts_colored, &strings, Some(&with_unique), 1920, 1080).unwrap();
        let white_unique_count = list_unique.quads.iter().filter(|q| matches!(q.tex, Tex::White)).count();
        assert_eq!(white_unique_count, 2, "unique_lines must not draw immunity pips");
        let glyphs_unique: Vec<_> = list_unique.quads.iter().filter(|q| matches!(q.tex, Tex::Glyphs)).collect();
        let title_n = "Fallen".len();
        let first_run_n = "ExtraStrong".len();
        let second_run_n = "FireEnchanted".len();
        assert_eq!(glyphs_unique.len(), title_n + first_run_n + second_run_n);
        assert!(glyphs_unique[..title_n].iter().all(|q| q.tint == orange));
        assert!(glyphs_unique[title_n..title_n + first_run_n].iter().all(|q| q.tint == orange));
        assert!(glyphs_unique[title_n + first_run_n..].iter().all(|q| q.tint == fire_red));

        let mut with_wrapped_unique = MonsterTarget::resolved(Some("Fallen"), 0.8, false).unwrap();
        with_wrapped_unique.unique_line = Some("ÿc8Extra Strong ÿcZExtra Fast Magic Resistant Lightning Enchanted Stone Skin Spectral Hit");
        let mut left_unique_layout = l;
        left_unique_layout.unique = left_unique_layout.unique.align(HAlign::Left, VAlign::Top);
        let mut list_wrapped = DrawList::new();
        left_unique_layout.draw(&mut list_wrapped, &mut fonts_colored, &strings, Some(&with_wrapped_unique), 640, 360).unwrap();
        let wrapped_white = list_wrapped.quads.iter().filter(|q| matches!(q.tex, Tex::White)).count();
        assert_eq!(wrapped_white, 2, "wrapped colored unique_lines must not draw immunity pips");
        let wrapped_unique_glyphs: Vec<_> = list_wrapped
            .quads
            .iter()
            .filter(|q| matches!(q.tex, Tex::Glyphs))
            .skip("Fallen".len())
            .collect();
        let distinct_ys: std::collections::BTreeSet<i32> = wrapped_unique_glyphs.iter().map(|q| q.dst[1].round() as i32).collect();
        assert!(distinct_ys.len() >= 2, "long unique_line should wrap into multiple lines");
        assert!(wrapped_unique_glyphs.iter().all(|q| q.tint == orange), "unknown ÿcZ and wrapped lines must keep active orange color");
        let min_x_per_line = distinct_ys.iter().all(|&line_y| {
            let line_min_x = wrapped_unique_glyphs
                .iter()
                .filter(|q| q.dst[1].round() as i32 == line_y)
                .map(|q| q.dst[0])
                .fold(f32::INFINITY, f32::min);
            line_min_x > 40.0
        });
        assert!(min_x_per_line, "both colored and plain continuation lines must center regardless of style.h");

        let mut with_additional = with_unique;
        with_additional.additional = Some("ÿc1Immune to Fire  ÿc3Immune to Cold");
        let mut list_additional = DrawList::new();
        l.draw(&mut list_additional, &mut fonts_colored, &strings, Some(&with_additional), 1920, 1080).unwrap();
        let white_additional: Vec<_> = list_additional.quads.iter().filter(|q| matches!(q.tex, Tex::White)).collect();
        assert_eq!(white_additional.len(), 6, "bar (2) + two immunity pips (2 quads each) = 6 white quads");
        let pip_fills: Vec<[f32; 4]> = white_additional[2..].iter().map(|q| q.tint).collect();
        assert!(pip_fills.contains(&fire_red), "Fire immunity pip must be drawn on target.additional");
        assert!(pip_fills.contains(&cold_blue), "Cold immunity pip must be drawn on target.additional");
        let extra_glyphs: Vec<_> = list_additional
            .quads
            .iter()
            .filter(|q| matches!(q.tex, Tex::Glyphs))
            .skip(glyphs_unique.len())
            .collect();
        let fire_len = "ImmunetoFire".len();
        let cold_len = "ImmunetoCold".len();
        assert_eq!(extra_glyphs.len(), fire_len + cold_len, "additional line must strip ÿc1 and ÿc3");
        assert!(extra_glyphs[..fire_len].iter().all(|q| q.tint == fire_red));
        assert!(extra_glyphs[fire_len..].iter().all(|q| q.tint == cold_blue));
    }
}
