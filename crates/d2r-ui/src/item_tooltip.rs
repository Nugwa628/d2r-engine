//! The item hover description box of the live inventory, drawn from the installed tooltip layout and profile.
//! Presentation only: the presenter passes the lines it can map from server-known item data; nothing here
//! invents a name, a value or a property.
//!
//! - Panel: SOURCE `data/global/ui/layouts/tooltipspanelhd.json` (`TooltipsPanel`, `priority` 2147483644,
//!   `showDelayMilliseconds` 0): the box draws on the top layer with no hover delay.
//! - Look: SOURCE `_profilehd.json` `TooltipStyle` (read at run time, so Large Font Mode applies):
//!   - `fontStyle`: `$FontColorWhite`, `$TooltipFontSize` (36), centred;
//!   - `padding` [20, 12, 20, 12], `backgroundColor` [0, 0, 0, 0.75], `drawBorder` false, `centeredOnAnchor` true;
//!   - the quality colours `DefaultColor`, `QuestColor`, `RareColor`, `CraftedColor`, `TemperedColor`, `MagicColor`,
//!     `SetColor`, `UniqueColor`, `SocketedColor`, `EtherealColor`, `HealthPotionColor`, `ManaPotionColor`,
//!     `RejuvPotionColor`, `GoldColor`, `RuneColor`, `EventItemsColor`, `DesecratedColor` ([`Tint`]).
//!   HYPOTHESIS: the item description uses this generic `TooltipStyle` (the tooltips panel has no own style fields).
//! - Line height: [`crate::ui::Ui::line_h`], FreeType's grid-fitted face height at the integer output em (STATIC:
//!   Exocet at the 25 px em of a 1080-line output gives the 27 px pitch measured in the retail Sigon's Guard capture).
//! - `newlineHandling: "reversed"` (SOURCE option): a text with `\n` is split and its parts are drawn last part
//!   first (HYPOTHESIS: the classic client builds descriptions bottom-up, so its strings list lines in reverse).
//! - Placement: centred over the anchor (`centeredOnAnchor` SOURCE), the box above the anchor, kept inside the
//!   output (HYPOTHESIS, the rule of [`crate::ui::Ui::tooltip`]). For a bag item, normal hover uses its drawn screen footprint from
//!   [`crate::inventory::InventoryPanel::hovered_bag_tooltip_anchor`]. Stash cards sit below the footprint
//!   ([`draw_card_below`], retail 14 / 15). A host without an item rect uses [`cursor_anchor`].
//! - Strings: [`ItemFacts::lines`] formats only values the presenter knows, with the installed templates of
//!   `data/local/lng/strings/item-modifiers.json` (SOURCE keys: `ItemStats1b` Unidentified, `ItemStats1h` Defense,
//!   `ItemStats1l` / `ItemStats1m` One-/Two-Hand Damage, `strItemStatThrowDamageRange` Throw Damage, `ItemStats1r` Chance to Block,
//!   `ItemStats1i` Quantity, `ItemStats1d` Durability, `ItemStats1f` / `ItemStats1e` / `ItemStats1p` the
//!   requirements, `Socketable`, `strethereal`, `strItemModEtherealSocketed`). Those strings are not in
//!   [`crate::assets::Assets::strings`] (ui.json, keybinds.json, ui-controller.json), so the presenter passes a
//!   lookup; a key it cannot resolve is drawn as the key (visible, never invented).
//! - Line order (public reconstruction of the D2R description writer, D2ItemToolkit `ResurrectedAppendOrder`; each
//!   row still needs a retail capture): name, base name, rune letters, ear owner class / level, defense, block,
//!   smite / kick damage, throw / one-hand / two-hand damage, quantity, belt size, durability, class only,
//!   dexterity, strength, level, weapon class and attack speed, Unidentified, properties, ethereal / sockets.
//!   Unidentified and unmet requirements in red (`FontColorRed`), the ethereal / sockets line in `MagicColor`.
//! - Colour codes (`ÿc` + code) inside a text start a coloured run. HYPOTHESIS mapping to the profile colours
//!   ([`code_tint`]): 0 Default, 1 red, 2 Set, 3 Magic, 4 Unique, 5 Socketed, 8 Crafted, 9 Rare (orange 8 and
//!   yellow 9 = rare: public D2R colour text guide, vhpg.com/?p=18753; the others: classic modding community
//!   knowledge, citation pending). UNRESOLVED codes (6, 7, `:`, `;`, letters such as `U` in `ItemStats1hRange`)
//!   keep the current colour; they are listed in `assets.missing` once per draw.
//! - Item card ([`Card`], [`draw_card`]; retail screenshots of 2026-12-11, wiki `UI/Item tooltips`): a 1 px
//!   `borderColor` outline, the item rows, then a divider and the hint block (quick action prompts, compare prompt,
//!   "Currently Equipped") in `substringColor`, each block padded on its own. The durability line keeps the default
//!   colour (a broken item shows only a red title). Shift compare: [`draw_compare`] (side by side, else cycle mode).
//! - UNRESOLVED, not drawn: `pipeCharacterBehavior: "handle"` (a `|` is drawn as written), the repair price lines
//!   of vendor screens and the gem socket pictures.
use std::borrow::Cow;

use serde_json::Value;

use crate::assets::{Assets, UiMode};
use crate::draw::Rect;
use crate::jsonc::{color_of, num};
use crate::style::style_of;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::Ui;

/// The installed tooltips panel layout.
pub const TOOLTIPS_PANEL: &str = "tooltipspanelhd.json";

/// A `TooltipStyle` colour of `_profilehd.json` (the key of each is [`Tint::key`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tint {
    Default,
    Quest,
    Rare,
    Crafted,
    Tempered,
    Magic,
    Set,
    Unique,
    Socketed,
    Ethereal,
    HealthPotion,
    ManaPotion,
    RejuvPotion,
    Gold,
    Rune,
    EventItems,
    Desecrated,
    /// `substringColor`
    Substring,
    /// `$FontColorRed` (HYPOTHESIS: unmet requirements and Unidentified, the classic red)
    Red,
}

impl Tint {
    pub const ALL: [Tint; 19] = [
        Tint::Default, Tint::Quest, Tint::Rare, Tint::Crafted, Tint::Tempered, Tint::Magic, Tint::Set, Tint::Unique,
        Tint::Socketed, Tint::Ethereal, Tint::HealthPotion, Tint::ManaPotion, Tint::RejuvPotion, Tint::Gold, Tint::Rune,
        Tint::EventItems, Tint::Desecrated, Tint::Substring, Tint::Red,
    ];

    /// The member of `TooltipStyle` (or, for [`Tint::Red`], the profile colour) that holds the colour.
    pub fn key(self) -> &'static str {
        match self {
            Tint::Default => "DefaultColor",
            Tint::Quest => "QuestColor",
            Tint::Rare => "RareColor",
            Tint::Crafted => "CraftedColor",
            Tint::Tempered => "TemperedColor",
            Tint::Magic => "MagicColor",
            Tint::Set => "SetColor",
            Tint::Unique => "UniqueColor",
            Tint::Socketed => "SocketedColor",
            Tint::Ethereal => "EtherealColor",
            Tint::HealthPotion => "HealthPotionColor",
            Tint::ManaPotion => "ManaPotionColor",
            Tint::RejuvPotion => "RejuvPotionColor",
            Tint::Gold => "GoldColor",
            Tint::Rune => "RuneColor",
            Tint::EventItems => "EventItemsColor",
            Tint::Desecrated => "DesecratedColor",
            Tint::Substring => "substringColor",
            Tint::Red => "FontColorRed",
        }
    }
}

/// The colour a `ÿc` code switches to (HYPOTHESIS, see the module notes); `None` = UNRESOLVED code.
pub fn code_tint(code: char) -> Option<Tint> {
    Some(match code {
        '0' => Tint::Default,
        '1' => Tint::Red,
        '2' => Tint::Set,
        '3' => Tint::Magic,
        '4' => Tint::Unique,
        '5' => Tint::Socketed,
        '8' => Tint::Crafted,
        '9' => Tint::Rare,
        _ => return None,
    })
}

/// One description line, top to bottom order; `text` may hold `ÿc` codes and `\n` (reversed parts).
#[derive(Clone, Debug, PartialEq)]
pub struct Line<'a> {
    pub text: Cow<'a, str>,
    /// the colour the line starts with
    pub tint: Tint,
}

impl<'a> Line<'a> {
    pub fn new(text: impl Into<Cow<'a, str>>, tint: Tint) -> Self {
        Line { text: text.into(), tint }
    }
}

/// Extra inline chat colours from installed `globaldatahd.json` fields.baseColors. The installed Act I and V
/// pal.pl2 text palettes match all five entries. Classic community profile reports
/// (<https://forums.d2jsp.org/topic.php?f=337&t=75847283>, posts 4–5) describe similar colours but disagree
/// on the shade of gold. Slot 7 is labelled BNETGOLD and unused in the HD layout. Using these slots for
/// 1.14d chat and MOTD is a hypothesis. No alphabetic aliases established.
const CHAT_CODES: [(char, usize); 5] = [('6', 6), ('7', 7), (':', 10), (';', 11), ('<', 12)];

/// The resolved `TooltipStyle` of the active profile and extra colours used only by [`chat_runs`].
#[derive(Clone, Debug)]
pub struct Look {
    pub font: Style,
    /// left, top, right, bottom (layout units)
    pub padding: [f32; 4],
    pub background: [f32; 4],
    /// `borderColor` (`$TooltipBorderColor`): the 1 px outline and hint divider of an item card ([`draw_card`]);
    /// `None` when the profile lacks it (reported, nothing drawn).
    pub border: Option<[f32; 4]>,
    /// `showDelayMilliseconds` of the tooltips panel, seconds (0 installed; the presenter applies a non-zero delay)
    pub show_delay_s: f32,
    colors: [[f32; 4]; Tint::ALL.len()],
    chat_colors: [Option<[f32; 4]>; CHAT_CODES.len()],
}

impl Look {
    pub fn from_assets(a: &Assets) -> Self {
        let base = a.var("TooltipStyle");
        let font = style_of(base.get("fontStyle").unwrap_or(&Value::Null));
        let pad = |i: usize| num(base.get("padding").and_then(|p| p.get(i))).unwrap_or(if i % 2 == 0 { 20. } else { 12. });
        let panel = a.fields(TOOLTIPS_PANEL, "TooltipsPanel");
        let mut colors = [font.color; Tint::ALL.len()];
        for (i, t) in Tint::ALL.iter().enumerate() {
            let v = match t {
                Tint::Red => Some(a.var("FontColorRed")),
                _ => base.get(t.key()).cloned(),
            };
            match v.as_ref().and_then(|v| color_of(Some(v))) {
                // _profilelv stores substringColor as RGBA bytes. The other tooltip arrays use unit components.
                Some(c) if *t == Tint::Substring && v.as_ref().is_some_and(Value::is_array) && c.iter().any(|&channel| channel > 1.) => {
                    colors[i] = c.map(|channel| channel / 255.);
                }
                Some(c) => colors[i] = c,
                None => a.missing.borrow_mut().push(format!("item tooltip: TooltipStyle colour {} unresolved", t.key())),
            }
        }
        let border = color_of(base.get("borderColor"));
        if border.is_none() {
            a.missing.borrow_mut().push("item tooltip: TooltipStyle borderColor unresolved".into());
        }
        let global = a.layout("globaldatahd.json");
        let palette = global.get("fields").and_then(|f| f.get("baseColors"));
        let chat_colors = CHAT_CODES.map(|(_, index)| {
            let entry = palette?.get(index)?;
            if entry.is_string() { color_of(Some(&a.profile.resolve(entry))) } else { color_of(Some(entry)) }
        });
        Look {
            font,
            padding: [pad(0), pad(1), pad(2), pad(3)],
            background: color_of(base.get("backgroundColor")).unwrap_or([0., 0., 0., 0.75]),
            border,
            show_delay_s: num(panel.get("showDelayMilliseconds")).unwrap_or(0.) / 1000.,
            colors,
            chat_colors,
        }
    }

    pub fn color(&self, t: Tint) -> [f32; 4] {
        self.colors[Tint::ALL.iter().position(|x| *x == t).unwrap_or(0)]
    }
}

/// Coloured runs of a text: `ÿc` codes switch the colour (an UNRESOLVED code keeps it and is reported in
/// `unresolved`); the codes are not drawn.
pub fn runs(text: &str, start: [f32; 4], look: &Look, unresolved: &mut Vec<char>) -> Vec<(String, [f32; 4])> {
    runs_in(text, start, look, unresolved, false)
}

/// Coloured runs of a chat line or a realm message of the day: the `ÿc` codes of [`runs`], the extra classic
/// codes `6`, `7`, `:`, `;`, `<` and the colour codes PvPGN realms send.
///
/// - `|cAARRGGBB` sets the colour to the hex RGB. SOURCE: PvPGN's shipped `conf/i18n/w3motd.txt`, the MOTD
///   template that PvPGN 1.99.7.2.1-PRO sends in `SID_NEWS_INFO`, writes
///   `|c00FF0000Welcome |c00FF9933to ...` with alpha `00`. The form is WarCraft III's escape; the alpha is ignored
///   (HYPOTHESIS: an alpha of 00 would otherwise make the whole template invisible).
/// - `|r` returns to `start` (the WarCraft III reset; HYPOTHESIS for Diablo II 1.14d and D2R).
/// - A `|` not followed by a full code is drawn as text.
///
/// HYPOTHESIS: Diablo II 1.14d draws these codes in chat and in the message of the day; the user reports it does
/// (2026-12-11), no capture yet.
pub fn chat_runs(text: &str, start: [f32; 4], look: &Look, unresolved: &mut Vec<char>) -> Vec<(String, [f32; 4])> {
    runs_in(text, start, look, unresolved, true)
}

/// The RGB of a `|cAARRGGBB` code at the start of `s` (alpha ignored).
fn pipe_color(s: &str) -> Option<[f32; 4]> {
    let hex = s.strip_prefix("|c").or_else(|| s.strip_prefix("|C"))?.get(..8)?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    let ch = |shift: u32| ((v >> shift) & 0xFF) as f32 / 255.;
    Some([ch(16), ch(8), ch(0), 1.])
}

fn runs_in(text: &str, start: [f32; 4], look: &Look, unresolved: &mut Vec<char>, chat: bool) -> Vec<(String, [f32; 4])> {
    let mut out: Vec<(String, [f32; 4])> = Vec::new();
    let mut color = start;
    let mut cur = String::new();
    let mut rest = text;
    let switch = |out: &mut Vec<(String, [f32; 4])>, cur: &mut String, color: &mut [f32; 4], to: [f32; 4]| {
        if !cur.is_empty() {
            out.push((std::mem::take(cur), *color));
        }
        *color = to;
    };
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("ÿc") {
            let Some(code) = after.chars().next() else { break };
            rest = &after[code.len_utf8()..];
            let next = match code_tint(code) {
                Some(t) => Some(look.color(t)),
                None if chat => CHAT_CODES.iter().position(|&(c, _)| c == code).and_then(|i| look.chat_colors[i]),
                None => None,
            };
            match next {
                Some(rgb) => switch(&mut out, &mut cur, &mut color, rgb),
                None => unresolved.push(code),
            }
            continue;
        }
        if chat {
            if let Some(rgb) = pipe_color(rest) {
                switch(&mut out, &mut cur, &mut color, rgb);
                rest = &rest[10..];
                continue;
            }
            if rest.starts_with("|r") || rest.starts_with("|R") {
                switch(&mut out, &mut cur, &mut color, start);
                rest = &rest[2..];
                continue;
            }
        }
        cur.push(c);
        rest = &rest[c.len_utf8()..];
    }
    if !cur.is_empty() {
        out.push((cur, color));
    }
    out
}

/// The drawn rows of `lines`: each `\n` text split, its parts reversed (`newlineHandling: "reversed"`).
pub fn rows<'s>(lines: &'s [Line<'_>]) -> Vec<(&'s str, Tint)> {
    lines.iter().flat_map(|l| l.text.split('\n').rev().map(move |p| (p, l.tint))).collect()
}

/// A screen point anchor at the cursor (until the inventory reports the hovered item's rect).
pub fn cursor_anchor(ui: &Ui<'_>) -> Rect {
    Rect::new(ui.input.cursor[0], ui.input.cursor[1], 0., 0.)
}

/// Uniform shrink-to-viewport fit for extra-wide item tooltips (Normal + Large Font Mode).
/// `D2R_TOOLTIP_FIT=0` disables. A box taller than the output is not
/// shrunk: it is drawn from the top of the output and cut off at the bottom (user ruling of 2026-12-10, retail).
pub fn tooltip_fit_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_TOOLTIP_FIT").map_or(true, |v| v.trim() != "0"))
}

/// Uniform scale factor (`<= 1.0`) guaranteeing a tooltip of `(box_w, box_h)` fits strictly
/// inside `(out_w, out_h)` with zero top, bottom, left, or right screen-edge clipping.
pub fn fit_scale(box_w: f32, box_h: f32, out_w: f32, out_h: f32) -> f32 {
    if box_w <= out_w && box_h <= out_h {
        return 1.0;
    }
    let sx = if box_w > out_w && box_w > 0.0 { (out_w - 2.0).max(1.0) / box_w } else { 1.0 };
    let sy = if box_h > out_h && box_h > 0.0 { (out_h - 2.0).max(1.0) / box_h } else { 1.0 };
    sx.min(sy).clamp(0.35, 1.0)
}

/// The box rect for rows of the given pixel widths: centred over `anchor`, above it, inside the output.
pub fn place(anchor: Rect, text_w: f32, rows: usize, line_h: f32, pad_px: [f32; 4], out_w: f32, out_h: f32) -> Rect {
    let [pl, pt, pr, pb] = pad_px;
    let (bw, bh) = (text_w + pl + pr, line_h * rows as f32 + pt + pb);
    let x = (anchor.x + anchor.w * 0.5 - bw * 0.5).clamp(0., (out_w - bw).max(0.));
    let y = (anchor.y - bh).clamp(0., (out_h - bh).max(0.));
    Rect::new(x, y, bw, bh)
}

/// An item description card: the item rows and, under a divider, the hint block (quick action and compare
/// prompts, `substringColor`). Retail screenshots of 2026-12-11 (wiki UI/Item tooltips): each part is its own
/// padded block (`padding` top and bottom around its rows), the divider is a full-width `borderColor` line on the
/// top edge of the hint block, and the card has a 1 px `borderColor` outline although the profile says
/// `drawBorder: false` (MEASURED: RGB 69, 69, 69 = `TooltipBorderColor` 0.266).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card<'a> {
    pub body: Vec<Line<'a>>,
    pub hints: Vec<Line<'a>>,
}

impl<'a> Card<'a> {
    pub fn new(body: Vec<Line<'a>>, hints: Vec<Line<'a>>) -> Self {
        Card { body, hints }
    }
}

/// The measured text of a card at the drawn size.
struct Laid {
    runs: Vec<Vec<(String, [f32; 4])>>,
    widths: Vec<Vec<f32>>,
    text_w: f32,
    line_h: f32,
    pad: [f32; 4],
    left: Style,
    body: usize,
    hints: usize,
}

/// The pixel height of one padded block of `rows` rows (0 for no rows).
pub fn block_h(rows: usize, line_h: f32, pad_px: [f32; 4]) -> f32 {
    if rows == 0 { 0. } else { pad_px[1] + line_h * rows as f32 + pad_px[3] }
}

/// The pixel size of a card of `text_w` wide rows: the body block plus the hint block.
pub fn card_size(text_w: f32, body_rows: usize, hint_rows: usize, line_h: f32, pad_px: [f32; 4]) -> [f32; 2] {
    [text_w + pad_px[0] + pad_px[2], block_h(body_rows, line_h, pad_px) + block_h(hint_rows, line_h, pad_px)]
}

impl Laid {
    fn size(&self) -> [f32; 2] {
        card_size(self.text_w, self.body, self.hints, self.line_h, self.pad)
    }
}

fn mode_ratio(mode: UiMode) -> f32 {
    if mode.is_classic() {
        mode.layout_height() / crate::ui::LAYOUT_HEIGHT
    } else {
        1.0
    }
}

fn scaled_font(mut font: Style, ratio: f32) -> Style {
    if ratio != 1.0 {
        font.size *= ratio;
        if let Some((c, off)) = font.shadow {
            font.shadow = Some((c, [off[0] * ratio, off[1] * ratio]));
        }
    }
    font
}

fn to_local(r: Rect, vp: Rect) -> Rect {
    Rect::new(r.x - vp.x, r.y - vp.y, r.w, r.h)
}

fn from_local(r: Rect, vp: Rect) -> Rect {
    Rect::new(r.x + vp.x, r.y + vp.y, r.w, r.h)
}

/// Measures the rows of `body` and `hints`, shrinking the font when the card is wider than `avail_w` (
/// Round 58 fit, `D2R_TOOLTIP_FIT`). `None` when every row is blank.
fn lay_out(ui: &mut Ui<'_>, look: &Look, body: &[Line<'_>], hints: &[Line<'_>], avail_w: f32) -> Option<Laid> {
    let body_rows = rows(body);
    let hint_rows = rows(hints);
    if body_rows.iter().chain(&hint_rows).all(|(t, _)| t.trim().is_empty()) {
        return None;
    }
    let mut unresolved = Vec::new();
    let runs: Vec<Vec<(String, [f32; 4])>> =
        body_rows.iter().chain(&hint_rows).map(|(t, tint)| runs(t, look.color(*tint), look, &mut unresolved)).collect();
    if !unresolved.is_empty() {
        unresolved.sort_unstable();
        unresolved.dedup();
        ui.assets.missing.borrow_mut().push(format!("item tooltip: colour codes {unresolved:?} unresolved, colour kept"));
    }
    let ratio = mode_ratio(ui.mode);
    let vp = ui.viewport();
    let mut font = scaled_font(look.font, ratio);
    let mut left = font.align(HAlign::Left, VAlign::Center);
    let measure = |ui: &mut Ui<'_>, left: &Style| -> (Vec<Vec<f32>>, f32) {
        let widths: Vec<Vec<f32>> = runs.iter().map(|r| r.iter().map(|(s, _)| ui.text_width(s, left)).collect()).collect();
        let text_w = widths.iter().map(|w| w.iter().sum::<f32>()).fold(0f32, f32::max);
        (widths, text_w)
    };
    let (mut widths, mut text_w) = measure(ui, &left);
    let mut line_h = ui.line_h(&font);
    let mut pad = look.padding.map(|p| ui.px(p * ratio));
    if tooltip_fit_on() {
        let fit = fit_scale(text_w + pad[0] + pad[2], 0.0, avail_w, vp.h);
        if fit < 0.999 {
            font.size = (font.size * fit).max(8.0 * ratio);
            left = font.align(HAlign::Left, VAlign::Center);
            (widths, text_w) = measure(ui, &left);
            line_h = ui.line_h(&font);
            pad = pad.map(|p| p * fit);
        }
    }
    Some(Laid { runs, widths, text_w, line_h, pad, left, body: body_rows.len(), hints: hint_rows.len() })
}

/// Draws a measured card at `b` on the top layer: background, rows, and with `border` the outline and divider.
fn paint(ui: &mut Ui<'_>, look: &Look, laid: &Laid, b: Rect, border: bool) {
    ui.top.rect(b, look.background);
    let s = ui.scale;
    let ratio = mode_ratio(ui.mode);
    let body_h = block_h(laid.body, laid.line_h, laid.pad);
    for (i, (row, w)) in laid.runs.iter().zip(&laid.widths).enumerate() {
        let total: f32 = w.iter().sum();
        let mut x = b.x + laid.pad[0] + (laid.text_w - total) * 0.5;
        let y = if i < laid.body {
            b.y + laid.pad[1] + laid.line_h * i as f32
        } else {
            b.y + body_h + laid.pad[1] + laid.line_h * (i - laid.body) as f32
        };
        for ((text, color), w) in row.iter().zip(w) {
            let st = Style { color: *color, ..laid.left };
            ui.fonts.draw(&mut ui.top, text, &st, Rect::new(x, y, *w + 1., laid.line_h), s);
            x += *w;
        }
    }
    if let (true, Some(c)) = (border, look.border) {
        // 1 px at 1080 lines (2 layout units), whole pixels.
        let t = ui.px(2. * ratio).round().max(1.);
        ui.top.rect(Rect::new(b.x, b.y, b.w, t), c);
        ui.top.rect(Rect::new(b.x, b.bottom() - t, b.w, t), c);
        ui.top.rect(Rect::new(b.x, b.y + t, t, (b.h - 2. * t).max(0.)), c);
        ui.top.rect(Rect::new(b.right() - t, b.y + t, t, (b.h - 2. * t).max(0.)), c);
        if laid.body > 0 && laid.hints > 0 {
            ui.top.rect(Rect::new(b.x, (b.y + body_h).round(), b.w, t), c);
        }
    }
}

/// A box of `size` centred over `anchor`, above it, inside the output (a box taller than the output starts at the
/// top and is cut at the bottom, user ruling of 2026-12-10).
pub fn place_box(anchor: Rect, size: [f32; 2], out_w: f32, out_h: f32) -> Rect {
    let [bw, bh] = size;
    let x = (anchor.x + anchor.w * 0.5 - bw * 0.5).clamp(0., (out_w - bw).max(0.));
    let y = (anchor.y - bh).clamp(0., (out_h - bh).max(0.));
    Rect::new(x, y, bw, bh)
}

/// Retail tooltip vertical placement (above -> below -> over, clamped inside screen bounds):
/// 1. Bottom edge sits right above the hovered item (`bh <= anchor.y`).
/// 2. If there is not enough room above, flip below the item (`anchor.bottom() + bh <= out_h`).
/// 3. If below would clip the bottom edge, draw over the item clamped inside screen bounds
///    (an over-height box starts at the top and is cut at the bottom).
pub fn place_box_avoiding(anchor: Rect, size: [f32; 2], out_w: f32, out_h: f32) -> Rect {
    let [bw, bh] = size;
    let x = (anchor.x + anchor.w * 0.5 - bw * 0.5).clamp(0., (out_w - bw).max(0.));
    let y = if bh <= anchor.y {
        anchor.y - bh
    } else if anchor.bottom() + bh <= out_h {
        anchor.bottom()
    } else if bh >= out_h {
        0.
    } else if out_h - anchor.bottom() > anchor.y {
        (out_h - bh).max(0.)
    } else {
        0.
    };
    Rect::new(x, y, bw, bh)
}

/// Retail 14 / 15: centred immediately below the stash item. Edge fallback (HYPOTHESIS):
/// flip above if it fits there, otherwise clamp on the side with more room.
fn place_box_below(anchor: Rect, size: [f32; 2], out_w: f32, out_h: f32) -> Rect {
    let mut b = place_box(anchor, size, out_w, out_h);
    let below = out_h - anchor.bottom();
    if b.h <= below || below >= anchor.y {
        b.y = anchor.bottom().clamp(0., (out_h - b.h).max(0.));
    }
    b
}

/// Retail gap between compare cards (MEASURED 10 px at 1080 lines in screenshots 07 / 08 / 09: 20 layout units).
pub const COMPARE_GAP: f32 = 20.;

/// Side-by-side Shift compare placement (retail screenshots 07, 08): the equipped cards stand in a row left of the
/// hovered card, item 1 adjacent and item 2 further out, all top-aligned with the hovered card, [`COMPARE_GAP`]
/// apart. HYPOTHESIS: when the left side is too narrow the row mirrors to the right. `None` when the row fits on
/// neither side (retail then shows one card at a time, [`place_cycle`]).
pub fn place_compare_row(primary: Rect, sizes: &[[f32; 2]], gap: f32, out_w: f32, out_h: f32) -> Option<Vec<Rect>> {
    let total: f32 = sizes.iter().map(|s| s[0] + gap).sum();
    let y = |h: f32| primary.y.clamp(0., (out_h - h).max(0.));
    if primary.x - total >= 0. {
        let mut x = primary.x;
        return Some(sizes.iter().map(|s| {
            x -= gap + s[0];
            Rect::new(x, y(s[1]), s[0], s[1])
        }).collect());
    }
    if primary.right() + total <= out_w {
        let mut x = primary.right() + gap;
        return Some(sizes.iter().map(|s| {
            let r = Rect::new(x, y(s[1]), s[0], s[1]);
            x += s[0] + gap;
            r
        }).collect());
    }
    None
}

/// The one compare card of cycle mode (retail screenshots 09, 10: left of the hovered card, top-aligned, the gap
/// apart). HYPOTHESIS: the right side when the left is too narrow, else the side with more room, inside the output.
pub fn place_cycle(primary: Rect, size: [f32; 2], gap: f32, out_w: f32, out_h: f32) -> Rect {
    let [w, h] = size;
    let left_x = primary.x - gap - w;
    let right_x = primary.right() + gap;
    let x = if left_x >= 0. {
        left_x
    } else if right_x + w <= out_w {
        right_x
    } else if primary.x >= out_w - primary.right() {
        0.
    } else {
        out_w - w
    };
    Rect::new(x.clamp(0., (out_w - w).max(0.)), primary.y.clamp(0., (out_h - h).max(0.)), w, h)
}

/// What [`draw_compare`] drew.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompareDrawn {
    pub rects: Vec<Rect>,
    /// `Some(shown index)`: cycle mode (one card, right click cycles); `None`: side by side.
    pub cycle: Option<usize>,
}

fn place_box_in(anchor: Rect, size: [f32; 2], vp: Rect) -> Rect {
    from_local(place_box(to_local(anchor, vp), size, vp.w, vp.h), vp)
}

fn place_box_avoiding_in(anchor: Rect, size: [f32; 2], vp: Rect) -> Rect {
    from_local(place_box_avoiding(to_local(anchor, vp), size, vp.w, vp.h), vp)
}

fn place_box_below_in(anchor: Rect, size: [f32; 2], vp: Rect) -> Rect {
    from_local(place_box_below(to_local(anchor, vp), size, vp.w, vp.h), vp)
}

fn place_compare_row_in(primary: Rect, sizes: &[[f32; 2]], gap: f32, vp: Rect) -> Option<Vec<Rect>> {
    place_compare_row(to_local(primary, vp), sizes, gap, vp.w, vp.h)
        .map(|rects| rects.into_iter().map(|r| from_local(r, vp)).collect())
}

fn place_cycle_in(primary: Rect, size: [f32; 2], gap: f32, vp: Rect) -> Rect {
    from_local(place_cycle(to_local(primary, vp), size, gap, vp.w, vp.h), vp)
}

/// Draws the Shift compare cards of the equipped items next to the hovered card `primary`: side by side when the row
/// fits ([`place_compare_row`]), else cycle mode with card `cycle % n` and the hint rows of `cycle_hints(i, n)`
/// appended (retail 10: "Currently Equipped", "Viewing 2/2", "Right Click to Cycle").
pub fn draw_compare(
    ui: &mut Ui<'_>,
    look: &Look,
    primary: Rect,
    cards: &[Card<'_>],
    cycle: usize,
    cycle_hints: &dyn Fn(usize, usize) -> Vec<Line<'static>>,
) -> CompareDrawn {
    let vp = ui.viewport();
    let ratio = mode_ratio(ui.mode);
    let (cards, laid): (Vec<&Card<'_>>, Vec<Laid>) =
        cards.iter().filter_map(|c| Some((c, lay_out(ui, look, &c.body, &c.hints, vp.w)?))).unzip();
    if laid.is_empty() {
        return CompareDrawn::default();
    }
    let gap = ui.px(COMPARE_GAP * ratio);
    let sizes: Vec<[f32; 2]> = laid.iter().map(Laid::size).collect();
    if let Some(rects) = place_compare_row_in(primary, &sizes, gap, vp) {
        for (l, r) in laid.iter().zip(&rects) {
            paint(ui, look, l, *r, true);
        }
        return CompareDrawn { rects, cycle: None };
    }
    let side_avail = (primary.x - vp.x - gap).max(vp.right() - primary.right() - gap);
    let fit_side = |ui: &mut Ui<'_>, card: &Card<'_>, hints: &[Line<'_>], fallback: Laid| -> Laid {
        if tooltip_fit_on()
            && fallback.size()[0] > side_avail
            && side_avail >= ui.px(320. * ratio)
            && let Some(shrunk) = lay_out(ui, look, &card.body, hints, side_avail)
        {
            return shrunk;
        }
        fallback
    };
    if laid.len() == 1 {
        let one = fit_side(ui, cards[0], &cards[0].hints, laid.into_iter().next().unwrap());
        let r = place_cycle_in(primary, one.size(), gap, vp);
        paint(ui, look, &one, r, true);
        return CompareDrawn { rects: vec![r], cycle: None };
    }
    let n = cards.len();
    let i = cycle % n;
    let mut hints = cards[i].hints.clone();
    hints.extend(cycle_hints(i, n));
    let Some(one) = lay_out(ui, look, &cards[i].body, &hints, vp.w) else { return CompareDrawn::default() };
    let one = fit_side(ui, cards[i], &hints, one);
    let r = place_cycle_in(primary, one.size(), gap, vp);
    paint(ui, look, &one, r, true);
    CompareDrawn { rects: vec![r], cycle: Some(i) }
}

/// Draws an item card over `anchor` on the top layer (outline, body, divider, hints). Flips below `anchor`
/// when the card does not fit above and there is more room below. Returns the card rect, or `None` when there
/// is nothing to draw.
pub fn draw_card(ui: &mut Ui<'_>, look: &Look, anchor: Rect, card: &Card<'_>) -> Option<Rect> {
    let vp = ui.viewport();
    let laid = lay_out(ui, look, &card.body, &card.hints, vp.w)?;
    let b = place_box_avoiding_in(anchor, laid.size(), vp);
    paint(ui, look, &laid, b, true);
    Some(b)
}

/// Like [`draw_card`], preferring the space below the item after measuring both blocks at the drawn font size.
pub fn draw_card_below(ui: &mut Ui<'_>, look: &Look, anchor: Rect, card: &Card<'_>) -> Option<Rect> {
    let vp = ui.viewport();
    let laid = lay_out(ui, look, &card.body, &card.hints, vp.w)?;
    let b = place_box_below_in(anchor, laid.size(), vp);
    paint(ui, look, &laid, b, true);
    Some(b)
}

/// Draws the description box of `lines` (top to bottom) over `anchor` on the top layer, without outline or hint
/// block (skill tooltips and other hosts of the shared style). Returns the box rect, or `None` when there is
/// nothing to draw.
pub fn draw(ui: &mut Ui<'_>, look: &Look, anchor: Rect, lines: &[Line<'_>]) -> Option<Rect> {
    let vp = ui.viewport();
    let laid = lay_out(ui, look, lines, &[], vp.w)?;
    let b = place_box_in(anchor, laid.size(), vp);
    paint(ui, look, &laid, b, false);
    Some(b)
}

/// Fills a classic string template: `%d`, `%i`, `%u` and `%+d` take the next value, `%%` is `%`.
pub fn fill(template: &str, values: &[i64]) -> String {
    let mut out = String::new();
    let mut values = values.iter();
    let mut it = template.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match it.peek() {
            Some('%') => {
                it.next();
                out.push('%');
            }
            Some('d' | 'i' | 'u') => {
                it.next();
                if let Some(v) = values.next() {
                    out.push_str(&v.to_string());
                }
            }
            Some('+') => {
                it.next();
                if matches!(it.peek(), Some('d' | 'i')) {
                    it.next();
                    if let Some(v) = values.next() {
                        out.push_str(&format!("{v:+}"));
                    }
                } else {
                    out.push_str("%+");
                }
            }
            _ => out.push('%'),
        }
    }
    out
}

/// Tint the formatted block value and an adjacent percent sign in the localized template.
fn highlight_block(template: &str, value: i64) -> String {
    highlight_values(template, [value], [true])
}

/// Keep the localized connector inside a fully enhanced range. For a single enhanced
/// endpoint the connector stays with the ordinary text. Never search for rendered digits.
fn highlight_values<const N: usize>(template: &str, values: [i64; N], enhanced: [bool; N]) -> String {
    let Some(first) = enhanced.iter().position(|&b| b) else { return fill(template, &values) };
    let last = enhanced.iter().rposition(|&b| b).unwrap();
    let mut field = 0;
    let mut begin = 0;
    let mut tokens = template.match_indices('%').peekable();
    while let Some((start, _)) = tokens.next() {
        let rest = &template[start + 1..];
        if rest.starts_with('%') {
            tokens.next();
            continue;
        }
        let Some(format) = ["+d", "+i", "d", "i", "u"].into_iter().find(|format| rest.starts_with(*format)) else {
            continue;
        };
        if field == first {
            begin = start;
        }
        if field != last {
            field += 1;
            continue;
        }
        let mut end = start + 1 + format.len();
        if N == 1 && template[end..].starts_with("%%") {
            end += 2;
        }
        return format!(
            "{}ÿc3{}ÿc0{}",
            fill(&template[..begin], &values[..first]),
            fill(&template[begin..end], &values[first..=last]),
            fill(&template[end..], &values[last + 1..]),
        );
    }
    fill(template, &values)
}

/// The item-modifiers.json template of the Assassin's boot kick damage row.
pub const KICK_DAMAGE: &str = "ModStre10k";

/// A requirement the server data gives: the value and whether the player meets it (`None` = not known, drawn in
/// the default colour).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Requirement {
    pub value: i64,
    pub met: Option<bool>,
}

/// The class restriction line of a class item: the item-modifiers.json key (`AmaOnly`.. `WarOnly`,
/// "(Sorceress Only)") and whether the player's class is that class (`None` = not known, drawn in the default colour).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClassOnly {
    pub key: &'static str,
    pub met: Option<bool>,
}

/// Server-known facts of one item; every `None` / empty member is left out. The presenter maps the names
/// (item-names.json / affix tables) and the property lines (itemstatcost descriptions) itself.
#[derive(Clone, Debug, Default)]
pub struct ItemFacts<'a> {
    /// the full display name (localized, may hold `ÿc` codes)
    pub name: &'a str,
    /// the colour of the name ([`Tint::Default`] for plain items)
    pub quality: Option<Tint>,
    /// the base type line under a set / unique / rare / crafted name (when the presenter shows it)
    pub base_name: Option<&'a str>,
    /// The colour of the base type line when it differs from the name's (a runeword's grey base,
    /// `crate::item_title`); `None`: the name's colour.
    pub base_quality: Option<Tint>,
    /// The localized socket rune row following the name and base.
    pub rune_letters: Option<&'a str>,
    /// `Some(false)`: the Unidentified line
    pub identified: Option<bool>,
    /// An ear's owner detail lines (class, then level), already localized by the presenter and drawn
    /// under the name; empty for other items and for an ear without decoded owner fields.
    pub owner_lines: Vec<Line<'a>>,
    pub defense: Option<i64>,
    /// The item enhances its own defense (ED%, +Defense, or per-level). Only the numeric value is blue.
    pub defense_enhanced: bool,
    pub one_hand_damage: Option<(i64, i64)>,
    /// Item-local modifiers to the displayed one-hand minimum and maximum, respectively.
    pub one_hand_enhanced: [bool; 2],
    pub two_hand_damage: Option<(i64, i64)>,
    pub throw_damage: Option<(i64, i64)>,
    pub block_percent: Option<i64>,
    /// The item adds to its base blocking chance. Only the localized numeric value is blue.
    pub block_enhanced: bool,
    /// The shield's installed Smite damage, when the viewer is a Paladin.
    pub smite_damage: Option<(i64, i64)>,
    /// The boots' installed kick damage, when the viewer is an Assassin.
    pub kick_damage: Option<(i64, i64)>,
    /// (current, maximum)
    pub quantity: Option<(i64, i64)>,
    /// The charm description and a loose gem or rune's socket effects, under the quantity.
    pub filler_lines: Vec<Line<'a>>,
    /// The belt's extra potion slots line, formatted by the presenter.
    pub belt_size: Option<Line<'a>>,
    /// (current, maximum)
    pub durability: Option<(i64, i64)>,
    pub required_dexterity: Option<Requirement>,
    pub required_strength: Option<Requirement>,
    pub required_level: Option<Requirement>,
    /// The class restriction line (red when `met == Some(false)`, like a requirement)
    pub class_only: Option<ClassOnly>,
    /// The weapon class and attack speed line, formatted by the presenter (may hold `ÿc` codes).
    pub attack_speed: Option<Line<'a>>,
    /// formatted property lines, top to bottom
    pub properties: Vec<Line<'a>>,
    pub ethereal: bool,
    /// socket count (`Some(0)` is not drawn)
    pub sockets: Option<u8>,
}

impl<'a> ItemFacts<'a> {
    /// The description lines, top to bottom (order and colours: HYPOTHESIS, see the module notes). `lookup`
    /// resolves an item-modifiers.json key to its localized template; an unknown key is drawn as the key.
    pub fn lines(&self, lookup: &dyn Fn(&str) -> Option<String>) -> Vec<Line<'a>> {
        let t = |key: &str| lookup(key).unwrap_or_else(|| key.to_string());
        let mut out: Vec<Line<'a>> = Vec::new();
        if !self.name.is_empty() {
            out.push(Line::new(self.name, self.quality.unwrap_or(Tint::Default)));
        }
        if let Some(base) = self.base_name.filter(|b| !b.is_empty()) {
            out.push(Line::new(base, self.base_quality.or(self.quality).unwrap_or(Tint::Default)));
        }
        if let Some(letters) = self.rune_letters.filter(|text| !text.is_empty()) {
            out.push(Line::new(letters, Tint::Unique));
        }
        // The ear owner's class and level under the name.
        out.extend(self.owner_lines.iter().cloned());
        if let Some(d) = self.defense {
            let template = t("ItemStats1h");
            let text = if self.defense_enhanced {
                highlight_block(&template, d)
            } else {
                fill(&template, &[d])
            };
            out.push(Line::new(text, Tint::Default));
        }
        if let Some(b) = self.block_percent {
            let template = t("ItemStats1r");
            let text = if self.block_enhanced {
                highlight_block(&template, b)
            } else {
                fill(&template, &[b])
            };
            out.push(Line::new(text, Tint::Default));
        }
        if let Some((a, b)) = self.smite_damage {
            out.push(Line::new(fill(&t("ItemStats1o"), &[a, b]), Tint::Default));
        }
        if let Some((a, b)) = self.kick_damage {
            out.push(Line::new(fill(&t(KICK_DAMAGE), &[a, b]), Tint::Default));
        }
        if let Some((a, b)) = self.throw_damage
            && let Some(template) = lookup("strItemStatThrowDamageRange")
        {
            out.push(Line::new(fill(&template, &[a, b]), Tint::Default));
        }
        if let Some((a, b)) = self.one_hand_damage {
            out.push(Line::new(highlight_values(&t("ItemStats1l"), [a, b], self.one_hand_enhanced), Tint::Default));
        }
        if let Some((a, b)) = self.two_hand_damage {
            out.push(Line::new(fill(&t("ItemStats1m"), &[a, b]), Tint::Default));
        }
        if let Some((a, b)) = self.quantity {
            out.push(Line::new(fill(&t("ItemStats1i"), &[a, b]), Tint::Default));
        }
        out.extend(self.filler_lines.iter().cloned());
        out.extend(self.belt_size.iter().cloned());
        // Retail screenshots 02 (0 of 3) and 08 (18 of 54): the durability line keeps the default colour at any
        // value; a broken item shows only its title in red (the presenter's title colour).
        if let Some((a, b)) = self.durability {
            out.push(Line::new(fill(&t("ItemStats1d"), &[a, b]), Tint::Default));
        }
        if let Some(c) = self.class_only {
            out.push(Line::new(t(c.key), if c.met == Some(false) { Tint::Red } else { Tint::Default }));
        }
        for (key, req) in [("ItemStats1f", self.required_dexterity), ("ItemStats1e", self.required_strength), ("ItemStats1p", self.required_level)] {
            if let Some(r) = req {
                let tint = if r.met == Some(false) { Tint::Red } else { Tint::Default };
                out.push(Line::new(fill(&t(key), &[r.value]), tint));
            }
        }
        out.extend(self.attack_speed.iter().cloned());
        if self.identified == Some(false) {
            out.push(Line::new(t("ItemStats1b"), Tint::Red));
        }
        out.extend(self.properties.iter().cloned());
        let sockets = self.sockets.filter(|n| *n > 0).map(i64::from);
        match (self.ethereal, sockets) {
            (true, Some(n)) => out.push(Line::new(fill(&t("strItemModEtherealSocketed"), &[n]), Tint::Magic)),
            (true, None) => out.push(Line::new(t("strethereal"), Tint::Magic)),
            (false, Some(n)) => out.push(Line::new(fill(&t("Socketable"), &[n]), Tint::Magic)),
            (false, None) => {}
        }
        out
    }
}

/// The presenter's per-frame call: draws the box of `facts` over the hovered item. `anchor` = the item's screen
/// rect ([`cursor_anchor`] when unknown).
pub fn draw_item(ui: &mut Ui<'_>, anchor: Rect, facts: &ItemFacts<'_>, lookup: &dyn Fn(&str) -> Option<String>) -> Option<Rect> {
    let look = Look::from_assets(ui.assets);
    draw(ui, &look, anchor, &facts.lines(lookup))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jsonc::{parse, Profile};
    use std::collections::HashMap;

    fn synthetic_look() -> (Assets, Look) {
        let profile = Profile::from_value(
            parse(
                r#"{ "FontColorWhite": { "r": 240, "g": 240, "b": 240, "a": 255 }, "FontColorRed": { "r": 252, "g": 70, "b": 70, "a": 255 },
                "FontColorBlue": { "r": 110, "g": 110, "b": 255, "a": 255 }, "FontColorYellow": { "r": 255, "g": 255, "b": 100, "a": 255 },
                "TooltipFontSize": 36,
                "TooltipStyle": { "fontStyle": { "fontColor": "$FontColorWhite", "pointSize": "$TooltipFontSize", "alignment": { "h": "center", "v": "center" } },
                    "padding": [ 20, 12, 20, 12 ], "backgroundColor": [ 0, 0, 0, 0.75 ],
                    "DefaultColor": "$FontColorWhite", "MagicColor": "$FontColorBlue", "RareColor": "$FontColorYellow" } }"#,
            )
            .unwrap(),
        );
        let a = Assets::synthetic(profile, Vec::new(), HashMap::new());
        let look = Look::from_assets(&a);
        (a, look)
    }

    #[test]
    fn look_reads_tooltip_style_and_reports_missing_colours() {
        let (a, look) = synthetic_look();
        assert_eq!(look.padding, [20., 12., 20., 12.]);
        assert_eq!(look.background, [0., 0., 0., 0.75]);
        assert_eq!(look.font.size, 36.);
        assert_eq!(look.show_delay_s, 0.);
        assert!((look.color(Tint::Magic)[0] - 110. / 255.).abs() < 1e-6);
        assert!((look.color(Tint::Red)[1] - 70. / 255.).abs() < 1e-6);
        // a colour the profile lacks keeps the font colour and is reported, not invented
        assert_eq!(look.color(Tint::Unique), look.font.color);
        assert!(a.missing.borrow().iter().any(|m| m.contains("UniqueColor")));
    }

    #[test]
    fn colour_codes_split_runs_and_keep_unresolved_codes() {
        let (_, look) = synthetic_look();
        let mut bad = Vec::new();
        let r = runs("Defense: ÿc3123ÿc0 x", look.color(Tint::Default), &look, &mut bad);
        assert_eq!(r.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(), ["Defense: ", "123", " x"]);
        assert_eq!(r[1].1, look.color(Tint::Magic));
        assert_eq!(r[2].1, look.color(Tint::Default));
        let r = runs("Defense: ÿcU(1-2)ÿc3", look.color(Tint::Default), &look, &mut bad);
        assert_eq!(r, vec![("Defense: (1-2)".to_string(), look.color(Tint::Default))]);
        assert_eq!(bad, ['U']);
    }

    #[test]
    fn chat_palette_switches_only_known_codes_with_available_colours() {
        let (assets, _) = synthetic_look();
        // A partial palette with a profile reference. Missing slots and unknown codes keep the last colour.
        assets.put_layout("globaldatahd.json", serde_json::json!({
            "fields": { "baseColors": [null, null, null, null, null, null, null, "$FontColorYellow"] }
        }));
        let look = Look::from_assets(&assets);
        let base = look.color(Tint::Magic);
        let mut bad = Vec::new();
        assert_eq!(
            chat_runs("|c00FF0000aÿc7bÿc6cÿcAdÿcUeÿc=fÿc<g|rh", base, &look, &mut bad),
            vec![("a".to_string(), [1., 0., 0., 1.]), ("bcdefg".to_string(), look.color(Tint::Rare)), ("h".to_string(), base)]
        );
        assert_eq!(bad, ['6', 'A', 'U', '=', '<']);
        bad.clear();
        assert_eq!(runs("ÿc6aÿc7bÿc:cÿc;dÿc<e", base, &look, &mut bad), vec![("abcde".to_string(), base)]);
        assert_eq!(bad, ['6', '7', ':', ';', '<']);
    }

    /// A sample PvPGN MOTD line (PvPGN `w3motd.txt` with `%s`/`%v` filled in).
    #[test]
    fn pvpgn_pipe_codes_colour_the_motd_and_never_show() {
        let (_, look) = synthetic_look();
        let white = [1.; 4];
        let mut bad = Vec::new();
        let motd = "|c00FF0000Welcome |c00FF9933to |c0000CCFFthe |c00FF66FFPvPGN Custom |c0000CC00Version |c009999FFPvPGN 1.99.7.2.1-PRO |c00FFFFFF";
        let r = chat_runs(motd, white, &look, &mut bad);
        let rgb = |v: u32| [((v >> 16) & 0xFF) as f32 / 255., ((v >> 8) & 0xFF) as f32 / 255., (v & 0xFF) as f32 / 255., 1.];
        assert_eq!(
            r,
            vec![
                ("Welcome ".to_string(), rgb(0xFF0000)),
                ("to ".to_string(), rgb(0xFF9933)),
                ("the ".to_string(), rgb(0x00CCFF)),
                ("PvPGN Custom ".to_string(), rgb(0xFF66FF)),
                ("Version ".to_string(), rgb(0x00CC00)),
                ("PvPGN 1.99.7.2.1-PRO ".to_string(), rgb(0x9999FF)),
            ]
        );
        assert!(bad.is_empty());
        // |r returns to the start colour; ÿc codes still work; a bare or short | code is text
        let r = chat_runs("a|cFF00FF00b|rc ÿc1d |cZZ |c00FF", white, &look, &mut bad);
        assert_eq!(
            r,
            vec![
                ("a".to_string(), white),
                ("b".to_string(), rgb(0x00FF00)),
                ("c ".to_string(), white),
                ("d |cZZ |c00FF".to_string(), look.color(Tint::Red)),
            ]
        );
        // the item tooltip keeps reading | as text
        assert_eq!(runs("|c00FF0000x", white, &look, &mut bad), vec![("|c00FF0000x".to_string(), white)]);
    }

    #[test]
    fn broken_durability_keeps_the_default_colour_and_ethereal_line_is_magic() {
        let lookup = |k: &str| match k {
            "ItemStats1d" => Some("Durability: %d of %d".to_string()),
            "strethereal" => Some("Ethereal (Cannot be Repaired)".to_string()),
            "strItemModEtherealSocketed" => Some("Ethereal (Cannot be Repaired), Socketed (%d)".to_string()),
            "ItemStats1e" => Some("Required Strength: %d".to_string()),
            _ => None,
        };
        let broken = ItemFacts {
            name: "War Pike",
            durability: Some((0, 13)),
            ethereal: true,
            required_strength: Some(Requirement { value: 155, met: Some(false) }),
            ..Default::default()
        };
        let lines = broken.lines(&lookup);
        // Retail screenshot 02: "Durability: 0 of 3" is white; only the title of a broken item is red.
        assert!(lines.iter().any(|l| l.text == "Durability: 0 of 13" && l.tint == Tint::Default), "broken durability stays default: {lines:?}");
        assert!(lines.iter().any(|l| l.text == "Required Strength: 155" && l.tint == Tint::Red), "unmet str must be red: {lines:?}");
        assert!(lines.iter().any(|l| l.text == "Ethereal (Cannot be Repaired)" && l.tint == Tint::Magic), "ethereal line must be blue: {lines:?}");

        let ok = ItemFacts {
            name: "War Pike",
            durability: Some((5, 13)),
            ethereal: true,
            sockets: Some(6),
            ..Default::default()
        };
        let ok_lines = ok.lines(&lookup);
        assert!(ok_lines.iter().any(|l| l.text == "Durability: 5 of 13" && l.tint == Tint::Default));
        assert!(ok_lines.iter().any(|l| l.text == "Ethereal (Cannot be Repaired), Socketed (6)" && l.tint == Tint::Magic));
    }

    #[test]
    fn newline_parts_are_reversed() {
        let lines = [Line::new("Grand Charm", Tint::Magic), Line::new("bottom\ntop", Tint::Default)];
        assert_eq!(rows(&lines), [("Grand Charm", Tint::Magic), ("top", Tint::Default), ("bottom", Tint::Default)]);
    }

    #[test]
    fn templates_fill_like_the_game_strings() {
        assert_eq!(fill("Durability: %i of %i", &[12, 20]), "Durability: 12 of 20");
        assert_eq!(fill("Chance to Block: %d%%", &[45]), "Chance to Block: 45%");
        assert_eq!(fill("Defense: %+d%%", &[15]), "Defense: +15%");
        assert_eq!(fill("100%", &[]), "100%");
    }

    #[test]
    fn enhanced_one_hand_damage_tints_only_the_localized_value_span() {
        let (_, look) = synthetic_look();
        let white = look.color(Tint::Default);
        let blue = look.color(Tint::Magic);
        let row = |one_hand_enhanced| {
            let facts = ItemFacts { one_hand_damage: Some((31, 97)), one_hand_enhanced, ..Default::default() };
            let lines = facts.lines(&|key| (key == "ItemStats1l").then(|| "31%% : %i à %u (97)".to_owned()));
            assert_eq!(lines[0].tint, Tint::Default);
            runs(&lines[0].text, white, &look, &mut Vec::new())
        };
        assert_eq!(row([true, true]), [("31% : ".to_owned(), white), ("31 à 97".to_owned(), blue), (" (97)".to_owned(), white)]);
        assert_eq!(row([true, false]), [("31% : ".to_owned(), white), ("31".to_owned(), blue), (" à 97 (97)".to_owned(), white)]);
        assert_eq!(row([false, true]), [("31% : 31 à ".to_owned(), white), ("97".to_owned(), blue), (" (97)".to_owned(), white)]);
        assert_eq!(row([false, false]), [("31% : 31 à 97 (97)".to_owned(), white)]);
        assert_eq!(highlight_values("ItemStats1l", [31, 97], [true; 2]), "ItemStats1l");
    }

    #[test]
    fn enhanced_block_tints_only_the_localized_number_and_percent() {
        let (_, look) = synthetic_look();
        let facts = ItemFacts { block_percent: Some(74), block_enhanced: true, smite_damage: Some((1, 5)), ..Default::default() };
        let lines = facts.lines(&|key| match key {
            "ItemStats1r" => Some("Chance to Block: %d%% (shield)".into()),
            "ItemStats1o" => Some("Smite Damage: %d to %d".into()),
            _ => None,
        });
        let white = look.color(Tint::Default);
        let blue = look.color(Tint::Magic);
        assert_eq!(
            runs(&lines[0].text, white, &look, &mut Vec::new()),
            [("Chance to Block: ".to_owned(), white), ("74%".to_owned(), blue), (" (shield)".to_owned(), white)]
        );
        assert_eq!(lines[1], Line::new("Smite Damage: 1 to 5", Tint::Default));
        assert_eq!(highlight_block("%i%% de blocage", 74), "ÿc374%ÿc0 de blocage");
        assert_eq!(highlight_block("%% %d", 74), "% ÿc374ÿc0");
        assert_eq!(highlight_block("localization missing", 74), "localization missing");
        let ordinary = ItemFacts { block_enhanced: false, ..facts };
        assert_eq!(ordinary.lines(&|_| Some("%d%%".into()))[0], Line::new("74%", Tint::Default));
    }

    #[test]
    fn facts_draw_only_known_values() {
        let strings: HashMap<&str, &str> = [("ItemStats1b", "Unidentified"), ("ItemStats1h", "Defense: %d"), ("ItemStats1d", "Durability: %i of %i"),
            ("ItemStats1p", "Required Level: %d"), ("strItemModEtherealSocketed", "Ethereal (Cannot be Repaired), Socketed (%i)")]
            .into_iter().collect();
        let lookup = |k: &str| strings.get(k).map(|s| s.to_string());
        let facts = ItemFacts {
            name: "Cap",
            quality: Some(Tint::Default),
            defense: Some(4),
            durability: Some((10, 12)),
            required_level: Some(Requirement { value: 5, met: Some(false) }),
            required_strength: Some(Requirement { value: 20, met: None }),
            ethereal: true,
            sockets: Some(2),
            identified: Some(false),
            ..Default::default()
        };
        let l = facts.lines(&lookup);
        let texts: Vec<&str> = l.iter().map(|l| l.text.as_ref()).collect();
        assert_eq!(texts, ["Cap", "Defense: 4", "Durability: 10 of 12", "ItemStats1e", "Required Level: 5", "Unidentified",
            "Ethereal (Cannot be Repaired), Socketed (2)"]);
        assert_eq!(l[5].tint, Tint::Red);
        assert_eq!(l[3].tint, Tint::Default, "unknown key drawn as the key, met unknown = default colour");
        assert_eq!(l[4].tint, Tint::Red);
        assert_eq!(l[6].tint, Tint::Magic);
        assert!(ItemFacts::default().lines(&lookup).is_empty(), "nothing known, nothing drawn");
    }

    #[test]
    fn rows_follow_the_retail_writer_order() {
        let facts = ItemFacts {
            name: "Name",
            base_name: Some("Base"),
            rune_letters: Some("'Runes'"),
            identified: Some(false),
            defense: Some(1),
            block_percent: Some(2),
            smite_damage: Some((3, 4)),
            kick_damage: Some((5, 6)),
            throw_damage: Some((7, 8)),
            one_hand_damage: Some((9, 10)),
            two_hand_damage: Some((11, 12)),
            quantity: Some((13, 14)),
            filler_lines: vec![Line::new("Filler", Tint::Default)],
            belt_size: Some(Line::new("Belt", Tint::Default)),
            durability: Some((15, 16)),
            class_only: Some(ClassOnly { key: "AssOnly", met: Some(true) }),
            required_dexterity: Some(Requirement { value: 17, met: None }),
            required_strength: Some(Requirement { value: 18, met: None }),
            required_level: Some(Requirement { value: 19, met: None }),
            attack_speed: Some(Line::new("Speed", Tint::Default)),
            properties: vec![Line::new("Property", Tint::Magic)],
            ethereal: true,
            sockets: Some(2),
            ..Default::default()
        };
        let texts: Vec<String> = facts.lines(&|key| Some(key.to_owned())).iter().map(|l| l.text.to_string()).collect();
        assert_eq!(texts, [
            "Name", "Base", "'Runes'", "ItemStats1h", "ItemStats1r", "ItemStats1o", KICK_DAMAGE, "strItemStatThrowDamageRange",
            "ItemStats1l", "ItemStats1m", "ItemStats1i", "Filler", "Belt", "ItemStats1d", "AssOnly", "ItemStats1f",
            "ItemStats1e", "ItemStats1p", "Speed", "ItemStats1b", "Property", "strItemModEtherealSocketed",
        ]);
    }

    #[test]
    fn ear_owner_lines_follow_the_name() {
        let facts = ItemFacts {
            name: "Rival's Ear",
            owner_lines: vec![Line::new("Sorceress", Tint::Default), Line::new("Level 30", Tint::Default)],
            ..Default::default()
        };
        let texts: Vec<String> = facts.lines(&|_| None).iter().map(|l| l.text.to_string()).collect();
        assert_eq!(texts, ["Rival's Ear", "Sorceress", "Level 30"]);
    }

    #[test]
    fn box_is_centred_above_the_anchor_and_kept_on_screen() {
        let pad = [20., 12., 20., 12.];
        let b = place(Rect::new(900., 600., 100., 200.), 300., 3, 36., pad, 1920., 1080.);
        assert_eq!((b.x, b.y, b.w, b.h), (780., 468., 340., 132.));
        let edge = place(Rect::new(1900., 50., 20., 20.), 300., 3, 36., pad, 1920., 1080.);
        assert_eq!((edge.x, edge.y), (1920. - 340., 0.));
    }

    /// The installed profile: every quality colour resolves; a box draws on the top layer over the anchor.
    #[test]
    fn installed_tooltip_style_resolves_and_draws() {
        use crate::{assets::GameReader, text::Fonts, ui::{Input, UiState}};
        let reader = GameReader::new().expect("the installed game files");
        let mut assets = Assets::load(Box::new(reader)).unwrap();
        let look = Look::from_assets(&assets);
        let rgba8 = |rgb: [u8; 3]| [rgb[0], rgb[1], rgb[2], 255].map(|channel| f32::from(channel) / 255.);
        let palette = [
            (Tint::Default, [240, 240, 240]),
            (Tint::Quest, [199, 179, 119]),
            (Tint::Rare, [255, 255, 100]),
            (Tint::Crafted, [255, 168, 0]),
            (Tint::Tempered, [0, 128, 0]),
            (Tint::Magic, [110, 110, 255]),
            (Tint::Set, [0, 252, 0]),
            (Tint::Unique, [199, 179, 119]),
            (Tint::Socketed, [99, 99, 99]),
            (Tint::Ethereal, [99, 99, 99]),
            (Tint::HealthPotion, [240, 240, 240]),
            (Tint::ManaPotion, [240, 240, 240]),
            (Tint::RejuvPotion, [240, 240, 240]),
            (Tint::Gold, [240, 240, 240]),
            (Tint::Rune, [255, 168, 0]),
            (Tint::EventItems, [255, 168, 0]),
            (Tint::Desecrated, [154, 72, 252]),
            (Tint::Red, [252, 70, 70]),
        ];
        // Original HD and Large Font profiles, host 3.3.93847.
        for (tint, rgb) in palette {
            assert_eq!(look.color(tint), rgba8(rgb), "HD {}", tint.key());
        }
        assert_eq!(look.color(Tint::Substring), rgba8([148, 148, 148]));
        assets.set_large_font(true);
        assert!(assets.large_font(), "installed _profilelv loads");
        let large = Look::from_assets(&assets);
        for (tint, rgb) in palette {
            assert_eq!(large.color(tint), rgba8(rgb), "Large Font {}", tint.key());
        }
        assert_eq!(large.color(Tint::Substring), rgba8([150, 128, 77]));
        assets.set_large_font(false);

        let mut fonts = Fonts::new(&assets).unwrap();
        let mut st = UiState::default();
        let input = Input { cursor: [960., 700.], ..Default::default() };
        assert_eq!((look.padding, look.background, look.font.size, look.show_delay_s), ([20., 12., 20., 12.], [0., 0., 0., 0.75], 36., 0.));
        let missing = assets.missing.borrow().clone();
        assert!(missing.iter().all(|m| !m.contains("item tooltip")), "{missing:?}");
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
        let anchor = Rect::new(911., 651., 98., 98.);
        let facts = ItemFacts { name: "Short Sword", quality: Some(Tint::Magic), one_hand_damage: Some((2, 7)), ..Default::default() };
        let lookup = |k: &str| (k == "ItemStats1l").then(|| "One-Hand Damage: %d to %d".to_string());
        let b = draw_item(&mut ui, anchor, &facts, &lookup).expect("two lines");
        assert!(b.bottom() <= anchor.y + 0.01 && (b.x + b.w * 0.5 - anchor.center()[0]).abs() < 0.5, "{b:?}");
        let list = ui.finish().0;
        assert!(list.quads.iter().any(|q| matches!(q.tex, crate::draw::Tex::White) && q.tint == [0., 0., 0., 0.75]));
        let glyphs = list.quads.iter().filter(|q| matches!(q.tex, crate::draw::Tex::Glyphs));
        assert!(glyphs.clone().any(|q| q.tint == look.color(Tint::Magic)), "title uses the installed quality tint");
        assert!(glyphs.count() >= "Short Sword".len());

        // The item card: outline and divider in the installed TooltipBorderColor, the hint rows under the divider.
        assert_eq!(look.border, Some([0.266, 0.266, 0.266, 1.0]));
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
        let card = Card::new(
            vec![Line::new("Leather Armor", Tint::Default), Line::new("Defense: 14", Tint::Default)],
            vec![Line::new("Shift + Left Click to Equip", Tint::Substring), Line::new("Ctrl + Left Click to Drop", Tint::Substring)],
        );
        let b = draw_card(&mut ui, &look, anchor, &card).expect("card");
        let line_h = ui.line_h(&look.font);
        let pad = look.padding.map(|p| ui.px(p));
        assert!((b.h - (block_h(2, line_h, pad) + block_h(2, line_h, pad))).abs() < 0.01, "{b:?}");
        let list = ui.finish().0;
        let edges: Vec<_> = list.quads.iter().filter(|q| matches!(q.tex, crate::draw::Tex::White) && q.tint == [0.266, 0.266, 0.266, 1.0]).collect();
        assert_eq!(edges.len(), 5, "four outline edges and the divider");
        let hint_glyphs = list.quads.iter().filter(|q| matches!(q.tex, crate::draw::Tex::Glyphs) && q.tint == look.color(Tint::Substring));
        assert!(hint_glyphs.count() >= "Shift+LeftClicktoEquip".len());

        // Exactly enough space below for the normal card, including the hint block. Large Font must flip above.
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
        let item = Rect::new(280., ui.h - b.h - 98., 98., 98.);
        let normal = draw_card_below(&mut ui, &look, item, &card).unwrap();
        assert_eq!((normal.y, normal.bottom()), (item.bottom(), ui.h));
        let enlarged = draw_card_below(&mut ui, &large, item, &card).unwrap();
        assert!(enlarged.h > normal.h);
        assert_eq!(enlarged.bottom(), item.y);
    }

    #[test]
    fn tall_tooltip_fits_viewport_and_low_durability_tints() {
        let lookup = |k: &str| match k {
            "ItemStats1d" => Some("Durability: %d of %d".to_string()),
            "ItemStats1e" => Some("Required Strength: %d".to_string()),
            "ItemStats1f" => Some("Required Dexterity: %d".to_string()),
            "ItemStats1p" => Some("Required Level: %d".to_string()),
            "SorOnly" => Some("(Sorceress Only)".to_string()),
            "strItemModEtherealSocketed" => Some("Ethereal (Cannot be Repaired), Socketed (%d)".to_string()),
            _ => None,
        };
        let facts = ItemFacts {
            name: "Heart of the Oak",
            quality: Some(Tint::Unique),
            base_name: Some("Flail"),
            base_quality: Some(Tint::Socketed),
            rune_letters: Some("'KoVexPulThul'"),
            durability: Some((3, 30)), // 10%: no low-durability tint (no retail evidence)
            class_only: Some(ClassOnly { key: "SorOnly", met: Some(false) }),
            required_dexterity: Some(Requirement { value: 35, met: Some(false) }),
            required_strength: Some(Requirement { value: 41, met: Some(true) }),
            required_level: Some(Requirement { value: 55, met: Some(false) }),
            properties: vec![
                Line::new("Level 4 Oak Sage (25/25 Charges)", Tint::Magic),
                Line::new("+3 to All Skills", Tint::Magic),
            ],
            ethereal: true,
            sockets: Some(4),
            ..Default::default()
        };
        let lines = facts.lines(&lookup);
        assert_eq!(lines[0], Line::new("Heart of the Oak", Tint::Unique));
        assert_eq!(lines[1], Line::new("Flail", Tint::Socketed));
        assert_eq!(lines[2], Line::new("'KoVexPulThul'", Tint::Unique));
        assert!(lines.iter().any(|l| l.text == "Durability: 3 of 30" && l.tint == Tint::Default));
        assert!(lines.iter().any(|l| l.text == "(Sorceress Only)" && l.tint == Tint::Red));
        assert!(lines.iter().any(|l| l.text == "Required Dexterity: 35" && l.tint == Tint::Red));
        assert!(lines.iter().any(|l| l.text == "Required Strength: 41" && l.tint == Tint::Default));
        assert!(lines.iter().any(|l| l.text == "Required Level: 55" && l.tint == Tint::Red));
        assert!(lines.iter().any(|l| l.text == "Level 4 Oak Sage (25/25 Charges)" && l.tint == Tint::Magic));
        assert!(lines.iter().any(|l| l.text == "Ethereal (Cannot be Repaired), Socketed (4)" && l.tint == Tint::Magic));

        // Tall Large Font tooltip (32 rows * 42 px + pad = 1368 px > 945 px viewport), retail ruling of 2026-12-10:
        // no shrink for the height; the box starts at the top of the output and its bottom is cut off.
        let fit = fit_scale(560.0, 0.0, 1680.0, 945.0);
        assert_eq!(fit, 1.0, "the height alone never shrinks the text");
        let b = place(Rect::new(1600.0, 40.0, 48.0, 48.0), 560.0, 32, 42.0, [20.0, 12.0, 20.0, 12.0], 1680.0, 945.0);
        assert!(b.x >= 0.0 && b.right() <= 1680.0, "inside the width: {b:?}");
        assert_eq!((b.y, b.h), (0.0, 1368.0), "drawn from the top, cut at the bottom");
        assert!(fit_scale(2000.0, 0.0, 1680.0, 945.0) < 1.0, "a too-wide box still shrinks");
    }

    #[test]
    fn card_blocks_match_the_retail_geometry() {
        // Retail screenshot 06 (Large Font, 1080 lines): 6 px padding, 30 px rows; 4 item rows and 2 hint rows.
        // Top border y 19, divider y 151 (19 + 132), bottom border y 223 (151 + 72, rounding of one pixel).
        let pad = [10., 6., 10., 6.];
        assert_eq!(block_h(4, 30., pad), 132.);
        assert_eq!(block_h(2, 30., pad), 72.);
        assert_eq!(block_h(0, 30., pad), 0., "no hints, no hint block");
        assert_eq!(card_size(300., 4, 2, 30., pad), [320., 204.]);
        assert_eq!(card_size(300., 4, 0, 30., pad), [320., 132.]);
        let b = place_box(Rect::new(900., 600., 100., 200.), [320., 204.], 1920., 1080.);
        assert_eq!((b.x, b.y), (790., 396.));
    }

    #[test]
    fn stash_card_follows_the_footprint_and_clamps_at_screen_edges() {
        // Retail 14 / 15: the extra Move hint changes card size, not the centre or top edge.
        let item = Rect::new(280., 185., 114., 171.);
        for size in [[534., 594.], [614., 624.]] {
            let b = place_box_below(item, size, 1920., 1080.);
            assert_eq!((b.center()[0], b.y), (item.center()[0], item.bottom()));
        }
        let left = place_box_below(Rect::new(52., 128., 114., 171.), [614., 624.], 1920., 1080.);
        assert_eq!((left.x, left.y), (0., 299.));
        let right = place_box_below(Rect::new(1820., 900., 60., 60.), [300., 200.], 1920., 1080.);
        assert_eq!((right.right(), right.bottom()), (1920., 900.));

        // Neither side fits. Minimise overlap and preserve the top of an over-height card.
        let tall = |y, h| place_box_below(Rect::new(100., y, 100., 100.), [260., h], 1280., 720.);
        assert_eq!(tall(250., 500.).bottom(), 720.);
        assert_eq!(tall(400., 500.).y, 0.);
        assert_eq!(tall(100., 800.).y, 0.);
    }

    #[test]
    fn compare_cards_stand_left_top_aligned_or_cycle() {
        let gap = 10.;
        // Retail 08: Bloodletter (hovered) at x 1118, Beryl [1/2] adjacent, Thin [2/2] further left, tops equal.
        let primary = Rect::new(1118., 84., 586., 596.);
        let row = place_compare_row(primary, &[[515., 282.], [515., 312.]], gap, 1920., 1080.).expect("fits left");
        assert_eq!((row[0].x, row[0].y, row[0].right()), (593., 84., 1108.));
        assert_eq!((row[1].x, row[1].y, row[1].right()), (68., 84., 583.));
        // Near the left edge the row mirrors to the right (HYPOTHESIS).
        let left = Rect::new(20., 100., 400., 300.);
        let row = place_compare_row(left, &[[300., 200.]], gap, 1920., 1080.).expect("fits right");
        assert_eq!(row[0].x, 430.);
        // Retail 09: Blade of Ali Baba at x 533 is too wide for two 515 px cards on the left: cycle mode, one card
        // left of the hovered card.
        let wide = Rect::new(533., 10., 1066., 595.);
        assert!(place_compare_row(wide, &[[515., 352.], [515., 382.]], gap, 1920., 1080.).is_none());
        let one = place_cycle(wide, [515., 352.], gap, 1920., 1080.);
        assert_eq!((one.x, one.y, one.right()), (8., 10., 523.));
        // No room on either side: the side with more room, inside the output.
        let full = Rect::new(100., 0., 1700., 400.);
        let r = place_cycle(full, [500., 300.], gap, 1920., 1080.);
        assert_eq!(r.x, 1420.);
    }

    #[test]
    fn top_anchor_flips_below_without_overlapping_the_hovered_item() {
        // Upper-screen item (e.g. Hireling helm, top-row Vendor/Cube): card does not fit above, fits cleanly below.
        let helm = Rect::new(220., 120., 98., 98.);
        let b = place_box_avoiding(helm, [420., 320.], 1920., 1080.);
        assert_eq!(b.y, helm.bottom());
        assert!(b.bottom() <= 1080.);
        assert!(b.y >= helm.bottom());

        // Bag item in the lower half keeps the classic above-item placement identical to `place_box`.
        let bag = Rect::new(1200., 680., 98., 98.);
        assert_eq!(
            place_box_avoiding(bag, [420., 320.], 1920., 1080.),
            place_box(bag, [420., 320.], 1920., 1080.),
        );
        // Tall bag item where neither side fits keeps top clamping (more room above than below).
        assert_eq!(
            place_box_avoiding(bag, [420., 760.], 1920., 1080.),
            place_box(bag, [420., 760.], 1920., 1080.),
        );
        // Neither above nor below fits (mid-screen item, tall card): draws over the item clamped inside bounds.
        let mid = Rect::new(220., 360., 98., 150.);
        let over = place_box_avoiding(mid, [420., 620.], 1920., 1080.);
        assert!(over.y >= 0. && over.bottom() <= 1080.);
        assert_eq!(over.bottom(), 1080.);

        // Over-height card always starts at y = 0.
        assert_eq!(place_box_avoiding(helm, [420., 1200.], 1920., 1080.).y, 0.);
    }

    fn synthetic_font_assets() -> (Assets, Look) {
        let profile = Profile::from_value(
            parse(
                r#"{ "FontColorWhite": { "r": 240, "g": 240, "b": 240, "a": 255 }, "FontColorRed": { "r": 252, "g": 70, "b": 70, "a": 255 },
                "FontColorBlue": { "r": 110, "g": 110, "b": 255, "a": 255 }, "FontColorYellow": { "r": 255, "g": 255, "b": 100, "a": 255 },
                "TooltipFontSize": 36,
                "TooltipStyle": { "fontStyle": { "fontColor": "$FontColorWhite", "pointSize": "$TooltipFontSize", "alignment": { "h": "center", "v": "center" } },
                    "padding": [ 20, 12, 20, 12 ], "backgroundColor": [ 0, 0, 0, 0.75 ],
                    "borderColor": [ 0.266, 0.266, 0.266, 1.0 ],
                    "DefaultColor": "$FontColorWhite", "MagicColor": "$FontColorBlue", "RareColor": "$FontColorYellow",
                    "substringColor": [ 0.58, 0.58, 0.58, 1.0 ] } }"#,
            )
            .unwrap(),
        );
        let a = Assets::synthetic(profile, vec![crate::search_list::test_support::box_font()], HashMap::new());
        let look = Look::from_assets(&a);
        (a, look)
    }

    #[test]
    fn classic_mode_scales_tooltips_and_borders_by_layout_height_ratio() {
        use crate::{text::Fonts, ui::{Input, UiState}};
        let (assets, look) = synthetic_font_assets();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut st = UiState::default();
        let input = Input::default();
        let card = Card::new(
            vec![Line::new("Ancient Statue", Tint::Default), Line::new("Item Level: 1", Tint::Default)],
            vec![Line::new("Ctrl + Left Click to Drop", Tint::Substring)],
        );
        let skill_lines = [
            Line::new("Attack", Tint::Default),
            Line::new("Normal Attack", Tint::Default),
            Line::new("Current Skill Level: 1", Tint::Default),
        ];

        // At 1080p height, Classic (600/2160 ratio * 1.8 scale) matches HD (1.0 ratio * 0.5 scale).
        let mut hd_ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
        let hd_card = draw_card(&mut hd_ui, &look, Rect::new(900., 700., 60., 60.), &card).unwrap();
        let hd_skill = draw(&mut hd_ui, &look, Rect::new(900., 700., 60., 60.), &skill_lines).unwrap();
        let vp_1080 = Rect::new(240., 0., 1440., 1080.);
        let mut classic_ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080)
            .with_mode(UiMode::classic(vp_1080, UiMode::CLASSIC_REF_SIZE));
        let classic_card = draw_card(&mut classic_ui, &look, Rect::new(900., 700., 60., 60.), &card).unwrap();
        let classic_skill = draw(&mut classic_ui, &look, Rect::new(900., 700., 60., 60.), &skill_lines).unwrap();
        assert!((classic_card.w - hd_card.w).abs() < 1.0 && (classic_card.h - hd_card.h).abs() < 1.0, "{classic_card:?} vs {hd_card:?}");
        assert!((classic_skill.w - hd_skill.w).abs() < 1.0 && (classic_skill.h - hd_skill.h).abs() < 1.0, "{classic_skill:?} vs {hd_skill:?}");

        // Border thickness scales with layout ratio (1 px at 1080p, not 4 px).
        let list = classic_ui.finish().0;
        let borders: Vec<_> = list.quads.iter().filter(|q| matches!(q.tex, crate::draw::Tex::White) && q.tint == [0.266, 0.266, 0.266, 1.0]).collect();
        assert_eq!(borders.len(), 5);
        assert_eq!(borders[0].dst[3], 1.0, "top border must be 1 px in 1080p Classic");

        // At unit scale (scale = 1.0), Classic 800x600 is ~600/2160 of HD 3840x2160 height.
        let mut hd_4k = Ui::new(&assets, &mut fonts, &input, &mut st, 3840, 2160);
        let hd_4k_box = draw(&mut hd_4k, &look, Rect::new(1800., 1200., 60., 60.), &skill_lines).unwrap();
        let mut classic_800 = Ui::new(&assets, &mut fonts, &input, &mut st, 800, 600)
            .with_mode(UiMode::classic(Rect::new(0., 0., 800., 600.), UiMode::CLASSIC_REF_SIZE));
        let classic_800_box = draw(&mut classic_800, &look, Rect::new(400., 400., 40., 40.), &skill_lines).unwrap();
        let ratio = classic_800_box.h / hd_4k_box.h;
        let expected = 600. / 2160.;
        assert!((ratio - expected).abs() < 0.04, "expected height ratio ~{expected:.3}, got {ratio:.3}");
    }

    #[test]
    fn classic_mode_clamps_cards_compare_and_draw_lines_inside_viewport() {
        use crate::{text::Fonts, ui::{Input, UiState}};
        let (assets, look) = synthetic_font_assets();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut st = UiState::default();
        let input = Input::default();
        let vp = Rect::new(100., 0., 600., 450.);
        let mode = UiMode::classic(vp, UiMode::CLASSIC_REF_SIZE);
        let card = Card::new(
            vec![Line::new("Ancient Ceremonial Relic", Tint::Unique), Line::new("Item Level: 1", Tint::Default)],
            vec![Line::new("Ctrl + Left Click to Drop", Tint::Substring)],
        );
        let skill_lines = [
            Line::new("Attack", Tint::Default),
            Line::new("Normal Attack Description", Tint::Default),
            Line::new("Current Skill Level: 1", Tint::Default),
        ];

        for anchor in [
            Rect::new(vp.x + 4., 300., 28., 28.),
            Rect::new(vp.right() - 32., 300., 28., 28.),
            Rect::new(vp.x + 4., 8., 28., 28.),
            Rect::new(vp.right() - 32., vp.bottom() - 32., 28., 28.),
        ] {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 800, 450).with_mode(mode);
            let c = draw_card(&mut ui, &look, anchor, &card).unwrap();
            assert!(c.x >= vp.x - 0.01 && c.right() <= vp.right() + 0.01, "card x leaked outside viewport: {c:?} vs {vp:?}");
            assert!(c.y >= vp.y - 0.01 && c.bottom() <= vp.bottom() + 0.01, "card y leaked outside viewport: {c:?} vs {vp:?}");

            let below = draw_card_below(&mut ui, &look, anchor, &card).unwrap();
            assert!(below.x >= vp.x - 0.01 && below.right() <= vp.right() + 0.01, "below card leaked x: {below:?}");
            assert!(below.y >= vp.y - 0.01 && below.bottom() <= vp.bottom() + 0.01, "below card leaked y: {below:?}");

            let tip = draw(&mut ui, &look, anchor, &skill_lines).unwrap();
            assert!(tip.x >= vp.x - 0.01 && tip.right() <= vp.right() + 0.01, "draw_lines leaked x: {tip:?} vs {vp:?}");
            assert!(tip.y >= vp.y - 0.01 && tip.bottom() <= vp.bottom() + 0.01, "draw_lines leaked y: {tip:?} vs {vp:?}");

            let compared = draw_compare(&mut ui, &look, c, std::slice::from_ref(&card), 0, &|_, _| Vec::new());
            for cr in compared.rects {
                assert!(cr.x >= vp.x - 0.01 && cr.right() <= vp.right() + 0.01, "compare card leaked x: {cr:?} vs {vp:?}");
                assert!(cr.y >= vp.y - 0.01 && cr.bottom() <= vp.bottom() + 0.01, "compare card leaked y: {cr:?} vs {vp:?}");
            }
        }
    }
}
