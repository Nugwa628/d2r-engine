//! The installed skill selection panel over the lower HUD's left and right skill buttons, drawn with the shared Ui.
//!
//! PORT of the offline viewer's skillpick (d2r-es `map-viewer/skillpick.rs`, the right button only,
//! checked against the user's capture 2026-11-20 23:18, all 26 tiles): the same layout fields, rows, placement, border
//! and open / close rules, without its GPU pass. Its HYPOTHESIS labels carry over unchanged:
//! - category `classN` = skilldesc `SkillPage` 4-N ([`category`]); classless skills of a class avatar -> `common`,
//!   skills of another class and of a monster avatar -> `otherClass`; passives are not listed (the caller drops them).
//! - Columns: descending skill id inside a row; empty rows dropped; the lowest row ends at `rect.y` above the bottom.
//! - Right panel: rows left-aligned from the screen centre + `centerMirrorGapWidth` / 2, pitch icon + `skillPadding`.
//! - The gold border marks the hovered tile, else the selected skill.
//! - A click on the HUD button toggles the panel; a tile click selects and closes; any other click or Esc closes.
//!
//! SOURCE: installed `skillselecthd.json` (SkillSelectPanel `SkillSelect`): anchor (0.5, 1), rect.y -320,
//! `displayGroups`, `centerMirrorSkills` true, `centerMirrorGapWidth` 146, `skillPadding` (4, 4), `SelectionBorder`
//! (`PANEL/SkillSelect/Selected` frame 1, rect (-3, -4)), `ButtonTemplate` `HotkeyText` / `QuantityText` (profile
//! `$SkillHotkeyText*` / `$SkillQuantityText*`), `SkillBindText` (rect y 35, `@SkillSelectSkillBindingHelpText`
//! "Press ÿc4%s-%sÿc0 to bind a skill", centre aligned, highlight black alpha 175).
//!
//! NEW HYPOTHESIS (this port): the left panel is the right panel mirrored about the screen centre
//! (`centerMirrorSkills`): rows right-aligned to the centre - gap / 2, the first column nearest the centre.
//! The bind help draws its `ÿc` runs in the item text colours (`ÿc4` gold: retail video of 2026-12-10, "Press F1-F8 to
//! bind a skill" white with "F1-F8" gold).
//! UNRESOLVED (not drawn): row titles (`displayGroups[].name` / `classNames`, `titlePadding`), the help highlight's
//! exact padding, controller focus (`defaultWidget`).

use serde_json::Value;

use super::lower::Icon;
use crate::{
    assets::UiMode,
    draw::Rect,
    inventory::WeaponSet,
    jsonc,
    style::style_of,
    text::Style,
    ui::{Ui, id},
};

fn mode_ratio(mode: UiMode) -> f32 {
    if mode.is_classic() {
        mode.layout_height() / crate::ui::LAYOUT_HEIGHT
    } else {
        1.0
    }
}

fn resolve_choice_sheet(ui: &Ui<'_>, sheet_name: &str) -> Option<crate::assets::SheetRef> {
    if ui.mode.is_classic() {
        super::lower::resolve_classic_skill_sheet(ui, sheet_name, &Value::Null)
    } else {
        ui.sheet(super::lower::layout_name(sheet_name))
    }
}

fn tile_size(ui: &Ui<'_>, choices: &[Choice<'_>], ratio: f32) -> f32 {
    choices
        .iter()
        .find_map(|c| resolve_choice_sheet(ui, c.icon.sheet).map(|s| s.frame_size(c.icon.frame).0 as f32))
        .unwrap_or(130. * ratio)
}

fn classic_skill_button_edges(ui: &Ui<'_>) -> (f32, f32) {
    const CLASSIC_SKILL_BUTTON_W: f32 = 48.0;
    let vp = ui.viewport();
    let scale = ui.scale;
    let default_bar_w = if super::lower::classic_is_wide(ui.mode) { 800.0 } else { 640.0 };
    let hud = ui.assets.layout(super::lower::Panel::HUD_PANEL_CLASSIC);
    let profile = ui.assets.profile_for(ui.mode);
    let (bar_left, bar_w) = if let Some(panel) = super::lower::Panel::from_layout_for_mode(&hud, ui.mode) {
        (panel.origin_for_ui(ui)[0], panel.rect.w)
    } else {
        (vp.x + vp.w * 0.5 - default_bar_w * 0.5 * scale, default_bar_w)
    };
    let left_node = jsonc::find(&hud, "Left");
    let right_node = jsonc::find(&hud, "Right");
    let right_w = right_node
        .and_then(|n| n.get("fields"))
        .map(|f| jsonc::rect_of(profile.resolve(f).get("rect")).w)
        .filter(|w| *w > 0.)
        .unwrap_or(165.0);
    let left_btn_x = left_node
        .and_then(|c| jsonc::find(c, "LeftSkillButton"))
        .or_else(|| jsonc::find(&hud, "LeftSkillButton"))
        .and_then(|n| n.get("fields"))
        .map(|f| jsonc::rect_of(profile.resolve(f).get("rect")).x)
        .unwrap_or(117.0);
    let right_btn_off = right_node
        .and_then(|c| jsonc::find(c, "RightSkillButton"))
        .or_else(|| jsonc::find(&hud, "RightSkillButton"))
        .and_then(|n| n.get("fields"))
        .map(|f| jsonc::rect_of(profile.resolve(f).get("rect")).x)
        .unwrap_or(0.0);
    let right_btn_x = (bar_w - right_w) + right_btn_off;
    (bar_left + left_btn_x * scale, bar_left + (right_btn_x + CLASSIC_SKILL_BUTTON_W) * scale)
}

fn scale_template_fields(f: &Value, rect_ratio: f32, font_ratio: f32) -> Value {
    let mut out = f.clone();
    if let Some(rect) = out.get_mut("rect").and_then(Value::as_object_mut) {
        for k in ["x", "y", "width", "height"] {
            if let Some(v) = rect.get(k).and_then(Value::as_f64) {
                rect.insert(k.into(), Value::from(v * f64::from(rect_ratio)));
            }
        }
    }
    if let Some(style) = out.get_mut("style").and_then(Value::as_object_mut) {
        if let Some(v) = style.get("pointSize").and_then(Value::as_f64) {
            style.insert("pointSize".into(), Value::from(v * f64::from(font_ratio)));
        }
        if let Some(shadow) = style.get_mut("dropShadowOffset").and_then(Value::as_object_mut) {
            for k in ["x", "y"] {
                if let Some(v) = shadow.get(k).and_then(Value::as_f64) {
                    shadow.insert(k.into(), Value::from(v * f64::from(font_ratio)));
                }
            }
        }
    }
    out
}

pub const SKILL_SELECT: &str = "skillselecthd.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// One skill the panel may show (the caller filters: the side's usable skills, passives left out).
#[derive(Clone, Copy, Debug)]
pub struct Choice<'a> {
    pub id: u16,
    /// The GUID of the item granting this skill, when the tile is item-owned.
    pub source: Option<u32>,
    pub icon: Icon<'a>,
    /// A `displayGroups` category: `class1..3`, `common`, `otherClass`, `charged`, `scroll` ([`category`]).
    pub category: &'a str,
    pub hotkey: Option<&'a str>,
    /// charges or scrolls left (`QuantityText`)
    pub quantity: Option<u32>,
    /// Red-tinted when unusable (town rule, mana, weapon/ammo restriction).
    pub unusable: bool,
}

impl Choice<'_> {
    fn key(&self) -> (u16, Option<u32>) {
        (self.id, self.source)
    }
}

/// The panel category of a skill: `class` = the hero's skills.txt `charclass` (None for a monster avatar),
/// `charclass` / `page` = the skill's skills.txt `charclass` and skilldesc `SkillPage` (skillpick HYPOTHESIS).
pub fn category(class: Option<&str>, charclass: &str, page: u32) -> &'static str {
    match class {
        Some(c) if charclass == c && (1..=3).contains(&page) => ["class3", "class2", "class1"][page as usize - 1],
        Some(_) if charclass.is_empty() => "common",
        _ => "otherClass",
    }
}

/// The panel's layout fields (layout units).
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub anchor: [f32; 2],
    pub rect_y: f32,
    /// `displayGroups[..].skillCategories`, rows top -> bottom
    pub groups: Vec<Vec<String>>,
    pub mirror: bool,
    pub gap: f32,
    pub pad: [f32; 2],
    /// `SelectionBorder`: layout sprite name, frame, rect offset to the tile
    pub border: Option<(String, u32, [f32; 2])>,
    /// `SkillBindText` rect offset from the panel origin
    pub bind_text: Option<[f32; 2]>,
}

impl Layout {
    pub fn from_layout(v: &Value) -> Option<Self> {
        let f = jsonc::find(v, "SkillSelect")?.get("fields")?;
        let n = |x: Option<&Value>| jsonc::num(x).unwrap_or(0.);
        let groups = f.get("displayGroups")?.as_array()?.iter().map(|g| match g.get("skillCategories") {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(a)) => a.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect(),
            _ => vec![],
        }).collect();
        let border = jsonc::find(v, "SelectionBorder").and_then(|b| b.get("fields")).and_then(|b| {
            Some((b.get("filename")?.as_str()?.to_owned(), b.get("frame").and_then(Value::as_u64).unwrap_or(0) as u32, jsonc::xy_of(b.get("rect"))))
        });
        let bind_text = jsonc::find(v, "SkillBindText").and_then(|t| t.get("fields")).map(|t| jsonc::xy_of(t.get("rect")));
        Some(Layout {
            anchor: [n(f.get("anchor").and_then(|a| a.get("x"))), n(f.get("anchor").and_then(|a| a.get("y")))],
            rect_y: n(f.get("rect").and_then(|r| r.get("y"))),
            groups,
            mirror: f.get("centerMirrorSkills").and_then(Value::as_bool).unwrap_or(false),
            gap: n(f.get("centerMirrorGapWidth")),
            pad: jsonc::xy_of(f.get("skillPadding")),
            border,
            bind_text,
        })
    }

    /// Rows top -> bottom of `choices` (indices): grouped by the display groups, descending id in a row, empty rows
    /// dropped; a choice whose category is in no group is not shown.
    pub fn rows(&self, choices: &[Choice<'_>]) -> Vec<Vec<usize>> {
        let mut out: Vec<Vec<usize>> = vec![vec![]; self.groups.len()];
        for (i, c) in choices.iter().enumerate() {
            if let Some(g) = self.groups.iter().position(|g| g.iter().any(|x| x == c.category)) {
                out[g].push(i);
            }
        }
        for r in &mut out {
            r.sort_by(|a, b| choices[*b].id.cmp(&choices[*a].id));
        }
        out.retain(|r| !r.is_empty());
        out
    }

    /// Tile rectangles (output px, square of `tile` layout units) for `rows` on the `side` of a `w x h` output.
    #[cfg(test)]
    pub fn place(&self, side: Side, rows: &[Vec<usize>], w: f32, h: f32, scale: f32, tile: f32) -> Vec<(usize, Rect)> {
        let (size, px, py) = (tile * scale, (tile + self.pad[0]) * scale, (tile + self.pad[1]) * scale);
        let centre = self.anchor[0] * w;
        let half_gap = if self.mirror { self.gap * 0.5 * scale } else { 0. };
        let bottom = self.anchor[1] * h + self.rect_y * scale;
        let n = rows.len();
        let mut out = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            let y = bottom - size - (n - 1 - r) as f32 * py;
            for (c, &i) in row.iter().enumerate() {
                let x = match side {
                    Side::Right => centre + half_gap + c as f32 * px,
                    Side::Left => centre - half_gap - size - c as f32 * px,
                };
                out.push((i, Rect::new(x, y, size, size)));
            }
        }
        out
    }

    /// Mode-aware tile placement clamped strictly inside `vp` (prevents pillarbox overflow in Classic mode).
    pub fn place_in_viewport(&self, side: Side, rows: &[Vec<usize>], vp: Rect, scale: f32, tile: f32, hd_ratio: f32) -> Vec<(usize, Rect)> {
        let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
        let n = rows.len();
        if max_cols == 0 || n == 0 || vp.w <= 0. || vp.h <= 0. {
            return Vec::new();
        }
        let mut size = tile * scale;
        let mut px = (tile + self.pad[0] * hd_ratio) * scale;
        let mut py = (tile + self.pad[1] * hd_ratio) * scale;
        let grid_w = size + (max_cols - 1) as f32 * px;
        let grid_h = size + (n - 1) as f32 * py;
        if grid_w > vp.w || grid_h > vp.h {
            let sx = if grid_w > vp.w && grid_w > 0. { vp.w / grid_w } else { 1. };
            let sy = if grid_h > vp.h && grid_h > 0. { vp.h / grid_h } else { 1. };
            let shrink = sx.min(sy);
            size *= shrink;
            px *= shrink;
            py *= shrink;
        }
        let centre = vp.x + self.anchor[0] * vp.w;
        let half_gap = if self.mirror { self.gap * hd_ratio * 0.5 * scale } else { 0. };
        let bottom = vp.y + self.anchor[1] * vp.h + self.rect_y * hd_ratio * scale;
        let mut out = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            let y = bottom - size - (n - 1 - r) as f32 * py;
            for (c, &i) in row.iter().enumerate() {
                let x = match side {
                    Side::Right => centre + half_gap + c as f32 * px,
                    Side::Left => centre - half_gap - size - c as f32 * px,
                };
                out.push((i, Rect::new(x, y, size, size)));
            }
        }
        let (min_x, max_x, min_y, max_y) = out.iter().fold(
            (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY),
            |(lx, rx, ty, by), (_, r)| (lx.min(r.x), rx.max(r.right()), ty.min(r.y), by.max(r.bottom())),
        );
        let dx = if max_x > vp.right() {
            vp.right() - max_x
        } else if min_x < vp.x {
            vp.x - min_x
        } else {
            0.
        };
        let dy = if min_y < vp.y {
            vp.y - min_y
        } else if max_y > vp.bottom() {
            vp.bottom() - max_y
        } else {
            0.
        };
        if dx != 0. || dy != 0. {
            for (_, r) in &mut out {
                r.x += dx;
                r.y += dy;
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn place_in_classic(
        &self,
        side: Side,
        rows: &[Vec<usize>],
        vp: Rect,
        scale: f32,
        tile: f32,
        hd_ratio: f32,
        button_edges: [f32; 2],
    ) -> Vec<(usize, Rect)> {
        let [left_btn_left, right_btn_right] = button_edges;
        let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
        let n = rows.len();
        if max_cols == 0 || n == 0 || vp.w <= 0. || vp.h <= 0. {
            return Vec::new();
        }
        let mut size = tile * scale;
        let mut px = (tile + self.pad[0] * hd_ratio) * scale;
        let mut py = (tile + self.pad[1] * hd_ratio) * scale;
        let grid_w = size + (max_cols - 1) as f32 * px;
        let grid_h = size + (n - 1) as f32 * py;
        if grid_w > vp.w || grid_h > vp.h {
            let sx = if grid_w > vp.w && grid_w > 0. { vp.w / grid_w } else { 1. };
            let sy = if grid_h > vp.h && grid_h > 0. { vp.h / grid_h } else { 1. };
            let shrink = sx.min(sy);
            size *= shrink;
            px *= shrink;
            py *= shrink;
        }
        let bottom = vp.y + self.anchor[1] * vp.h + self.rect_y * hd_ratio * scale;
        let mut out = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            let y = bottom - size - (n - 1 - r) as f32 * py;
            for (c, &i) in row.iter().enumerate() {
                let x = match side {
                    Side::Left => left_btn_left + c as f32 * px,
                    Side::Right => right_btn_right - size - c as f32 * px,
                };
                out.push((i, Rect::new(x, y, size, size)));
            }
        }
        let (min_x, max_x, min_y, max_y) = out.iter().fold(
            (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY),
            |(lx, rx, ty, by), (_, r)| (lx.min(r.x), rx.max(r.right()), ty.min(r.y), by.max(r.bottom())),
        );
        let dx = if max_x > vp.right() {
            vp.right() - max_x
        } else if min_x < vp.x {
            vp.x - min_x
        } else {
            0.
        };
        let dy = if min_y < vp.y {
            vp.y - min_y
        } else if max_y > vp.bottom() {
            vp.bottom() - max_y
        } else {
            0.
        };
        if dx != 0. || dy != 0. {
            for (_, r) in &mut out {
                r.x += dx;
                r.y += dy;
            }
        }
        out
    }

    fn place_for_ui(&self, ui: &Ui<'_>, side: Side, rows: &[Vec<usize>], tile: f32, ratio: f32) -> Vec<(usize, Rect)> {
        if ui.mode.is_classic() {
            let (left_btn_left, right_btn_right) = classic_skill_button_edges(ui);
            self.place_in_classic(side, rows, ui.viewport(), ui.scale, tile, ratio, [left_btn_left, right_btn_right])
        } else {
            self.place_in_viewport(side, rows, ui.viewport(), ui.scale, tile, ratio)
        }
    }
}

/// What the panel did this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PickResult {
    /// A tile was clicked: side, skill id and exact item owner (if present).
    pub selected: Option<(Side, u16, Option<u32>)>,
    /// the panel closed without a choice (click elsewhere)
    pub closed: bool,
    /// Skill id and owner under the cursor.
    pub hovered: Option<(u16, Option<u32>)>,
    /// The hovered tile's screen rect (the host's skill tooltip anchor).
    pub hovered_tile: Option<Rect>,
    /// the panel took this frame's click: the world must not get it
    pub took_click: bool,
}

/// Open state, kept by the host between frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkillSelect {
    pub open: Option<Side>,
}

impl SkillSelect {
    /// The HUD button of `side` was clicked ([`super::HudEvents::left_skill`] / `right_skill`).
    pub fn toggle(&mut self, side: Side) {
        self.open = if self.open == Some(side) { None } else { Some(side) };
    }

    /// Esc: true when it closed the panel (the key is then the panel's).
    pub fn esc(&mut self) -> bool {
        self.open.take().is_some()
    }

    /// The screen rect of each tile of the open panel, by skill id and owner (the same placement as
    /// [`Self::draw`]); empty while closed.
    pub fn tile_rects(&self, ui: &mut Ui<'_>, choices: &[Choice<'_>]) -> Vec<((u16, Option<u32>), Rect)> {
        let Some(side) = self.open else { return Vec::new() };
        let lay = ui.assets.layout(SKILL_SELECT);
        let Some(layout) = Layout::from_layout(&lay) else { return Vec::new() };
        let rows = layout.rows(choices);
        let ratio = mode_ratio(ui.mode);
        let tile = tile_size(ui, choices, ratio);
        layout
            .place_for_ui(ui, side, &rows, tile, ratio)
            .into_iter()
            .map(|(i, r)| (choices[i].key(), r))
            .collect()
    }

    /// Draw the open panel. `choices` are the open side's skills, `selected` its current skill, `bind_keys` the first
    /// and last skill hotkey for the help line (None: no help line).
    pub fn draw(&mut self, ui: &mut Ui<'_>, choices: &[Choice<'_>], selected: Option<(u16, Option<u32>)>, weapon_set: WeaponSet, bind_keys: Option<(&str, &str)>) -> PickResult {
        let mut out = PickResult::default();
        let Some(side) = self.open else { return out };
        let set_key = match weapon_set {
            WeaponSet::One => "1",
            WeaponSet::Two => "2",
        };
        let lay = ui.assets.layout(SKILL_SELECT);
        let Some(layout) = Layout::from_layout(&lay) else { return out };
        let rows = layout.rows(choices);
        let ratio = mode_ratio(ui.mode);
        let vp = ui.viewport();
        let tile = tile_size(ui, choices, ratio);
        let tiles = layout.place_for_ui(ui, side, &rows, tile, ratio);
        let profile = &ui.assets.profile;
        let template = |name: &str| jsonc::find(&lay, "ButtonTemplate").and_then(|b| jsonc::find(b, name))
            .and_then(|t| t.get("fields")).map_or(Value::Null, |f| profile.resolve(f));
        let (raw_hotkey_f, raw_quantity_f) = (template("HotkeyText"), template("QuantityText"));
        let (hotkey_f, quantity_f) = if ui.mode.is_classic() {
            let rect_ratio = tiles.first().map_or(ratio, |(_, r)| (r.w / ui.scale) / 130.);
            (scale_template_fields(&raw_hotkey_f, rect_ratio, ratio), scale_template_fields(&raw_quantity_f, rect_ratio, ratio))
        } else {
            (raw_hotkey_f, raw_quantity_f)
        };
        for &(i, r) in &tiles {
            let c = &choices[i];
            if let Some(s) = resolve_choice_sheet(ui, c.icon.sheet) {
                let tint = if c.unusable { super::lower::UNUSABLE_TINT } else { [1.; 4] };
                ui.image_in(&s, c.icon.frame, r, tint);
            }
            if let Some(key) = c.hotkey.filter(|k| !k.trim().is_empty()) {
                super::lower::text_at(ui, key, &hotkey_f, r);
            }
            if let Some(q) = c.quantity {
                super::lower::quantity_at(ui, &q.to_string(), &quantity_f, r); // ref 28: lower left
            }
            let owner_key = c.source.map_or_else(String::new, |owner| owner.to_string());
            let resp = ui.interact(id(&["skill_select", set_key, &c.id.to_string(), &owner_key]), r, true);
            if resp.hovered {
                out.hovered = Some(c.key());
                out.hovered_tile = Some(r);
            }
            if resp.clicked {
                out.selected = Some((side, c.id, c.source));
            }
        }
        let border_on = out.hovered.or(selected);
        if let (Some((file, frame, off)), Some(on)) = (&layout.border, border_on)
            && let Some(&(_, r)) = tiles.iter().find(|(i, _)| choices[*i].key() == on)
            && let Some(s) = ui.sheet(file)
        {
            let tile_px = (tile * ui.scale).max(1.);
            let shrink = (r.w / tile_px).clamp(0.1, 1.);
            let br = Rect::new(
                r.x + ui.px(off[0] * ratio) * shrink,
                r.y + ui.px(off[1] * ratio) * shrink,
                ui.px(s.frame_w as f32) * shrink,
                ui.px(s.h as f32) * shrink,
            );
            ui.push_clip(vp);
            ui.image_in(&s, *frame, br, [1.; 4]);
            ui.pop_clip();
        }
        if let (Some((first, last)), Some(off)) = (bind_keys, layout.bind_text)
            && let Some(fmt) = ui.assets.strings.get("SkillSelectSkillBindingHelpText").cloned()
        {
            let raw = super::lower::printf(&fmt, &[first.to_owned(), last.to_owned()]);
            let f = jsonc::find(&lay, "SkillBindText").and_then(|t| t.get("fields")).map_or(Value::Null, |f| profile.resolve(f));
            let mut style = style_of(f.get("style").unwrap_or(&Value::Null));
            let bg = jsonc::color_of(f.get("style").and_then(|s| s.get("highlight")).and_then(|h| h.get("backgroundColor")))
                .unwrap_or([0., 0., 0., 175. / 255.]);
            let look = crate::item_tooltip::Look::from_assets(ui.assets);
            if !ui.mode.is_classic() {
                let text = strip_color_codes(&raw);
                let x = layout.anchor[0] * ui.w + ui.px(off[0]);
                let y = layout.anchor[1] * ui.h + ui.px(layout.rect_y + off[1]);
                let tw = ui.text_width(&text, &style);
                let th = crate::text::em_px(style.size, ui.scale);
                ui.fill(Rect::new(x - tw * 0.5, y, tw, th), bg);
                // The `ÿc` runs in their item text colours (retail 2026-12-10: "F1-F8" gold in the white line).
                style.h = crate::text::HAlign::Left;
                style.v = crate::text::VAlign::Top;
                let mut at = x - tw * 0.5;
                for (part, color) in bind_runs(&raw, style.color, &look) {
                    let w = ui.text_width(&part, &style);
                    ui.text(&part, &Style { color, ..style }, Rect::new(at, y, w + ui.px(4.), th));
                    at += w;
                }
            } else {
                style.size *= ratio;
                if let Some((c, sh)) = style.shadow {
                    style.shadow = Some((c, [sh[0] * ratio, sh[1] * ratio]));
                }
                style.h = crate::text::HAlign::Left;
                style.v = crate::text::VAlign::Center;
                let raw_runs = bind_runs(&raw, style.color, &look);
                let measure = |ui: &Ui<'_>, style: &Style| -> (Vec<(String, [f32; 4], f32)>, f32) {
                    let mut total = 0f32;
                    let measured = raw_runs
                        .iter()
                        .map(|(part, color)| {
                            let w = ui.text_width(part, style);
                            total += w;
                            (part.clone(), *color, w)
                        })
                        .collect();
                    (measured, total)
                };
                let mut pad_x = ui.px(8. * ratio).max(4.);
                let mut pad_y = ui.px(4. * ratio).max(2.);
                let (mut runs, mut text_w) = measure(ui, &style);
                let mut line_h = ui.line_h(&style).max(crate::text::em_px(style.size, ui.scale));
                let mut bw = text_w + pad_x * 2.;
                if bw > vp.w && bw > 0. {
                    let shrink = ((vp.w - 2.).max(1.) / bw).clamp(0.25, 1.);
                    style.size = (style.size * shrink).max(8. * ratio);
                    pad_x *= shrink;
                    pad_y *= shrink;
                    (runs, text_w) = measure(ui, &style);
                    line_h = ui.line_h(&style).max(crate::text::em_px(style.size, ui.scale));
                    bw = (text_w + pad_x * 2.).min(vp.w);
                }
                let bh = (line_h + pad_y * 2.).min(vp.h);
                let cx = vp.x + layout.anchor[0] * vp.w + ui.px(off[0] * ratio);
                let tiles_bottom = tiles.iter().map(|(_, r)| r.bottom()).fold(f32::NEG_INFINITY, f32::max);
                let base_y = if tiles_bottom.is_finite() {
                    tiles_bottom + ui.px(off[1] * ratio)
                } else {
                    vp.y + layout.anchor[1] * vp.h + ui.px((layout.rect_y + off[1]) * ratio)
                };
                let bx = (cx - bw * 0.5).clamp(vp.x, (vp.right() - bw).max(vp.x));
                let by = base_y.clamp(vp.y, (vp.bottom() - bh).max(vp.y));
                let bg_rect = Rect::new(bx, by, bw, bh);
                ui.fill(bg_rect, bg);
                ui.push_clip(bg_rect);
                let mut at = bg_rect.x + pad_x;
                let text_y = bg_rect.y + (bg_rect.h - line_h) * 0.5;
                for (part, color, w) in runs {
                    ui.text(&part, &Style { color, ..style }, Rect::new(at, text_y, w + ui.px(4. * ratio), line_h));
                    at += w;
                }
                ui.pop_clip();
            }
        }
        if out.selected.is_some() {
            self.open = None;
            out.took_click = true;
        } else if ui.input.released && !ui.consumed {
            // a click outside the tiles (and not on the HUD button, which took it to toggle) closes the panel
            self.open = None;
            out.closed = true;
            out.took_click = true;
        }
        out
    }
}

/// The bind help's coloured runs: `ÿc` codes in the item text colours of `look`, the rest in `base`.
pub fn bind_runs(raw: &str, base: [f32; 4], look: &crate::item_tooltip::Look) -> Vec<(String, [f32; 4])> {
    let mut unresolved = Vec::new();
    crate::item_tooltip::runs(raw, base, look, &mut unresolved)
}

/// `ÿcN` colour codes removed.
pub fn strip_color_codes(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == 'ÿ' && it.peek() == Some(&'c') {
            it.next();
            it.next();
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SELECT: &str = r#"{
        "type": "SkillSelectPanel", "name": "SkillSelect",
        "fields": { "anchor": { "x": 0.5, "y": 1 }, "rect": { "y": -320 },
            "displayGroups": [ { "skillCategories": [ "otherClass", "charged", "scroll" ] }, { "skillCategories": "class1" },
                { "skillCategories": "class2" }, { "skillCategories": "class3" }, { "skillCategories": "common" } ],
            "centerMirrorSkills": true, "centerMirrorGapWidth": 146, "skillPadding": { "x": 4, "y": 4 } },
        "children": [ { "type": "Widget", "name": "SelectionTray", "children": [ { "type": "Widget", "name": "SelectionHighlight", "children": [
            { "type": "ImageWidget", "name": "SelectionBorder", "fields": { "rect": { "x": -3, "y": -4 }, "filename": "PANEL/SkillSelect/Selected", "frame": 1 } } ] } ] },
            { "type": "TextBoxWidget", "name": "SkillBindText", "fields": { "rect": { "x": 0, "y": 35 } } } ]
    }"#;

    fn choice(id: u16, category: &'static str) -> Choice<'static> {
        Choice { id, source: None, icon: Icon { sheet: "Spells/Sorceress/SoSkillicon", frame: 0 }, category, hotkey: None, quantity: None, unusable: false }
    }

    #[test]
    fn layout_rows_and_both_sides_follow_the_installed_panel() {
        let l = Layout::from_layout(&jsonc::parse(SELECT).unwrap()).unwrap();
        assert_eq!((l.anchor, l.rect_y, l.mirror, l.gap, l.pad), ([0.5, 1.], -320., true, 146., [4., 4.]));
        assert_eq!(l.border, Some(("PANEL/SkillSelect/Selected".into(), 1, [-3., -4.])));
        assert_eq!(l.bind_text, Some([0., 35.]));
        let choices = [choice(36, "class3"), choice(0, "common"), choice(42, "class3"), choice(54, "class1"), choice(9, "unknown")];
        let rows = l.rows(&choices);
        // class1 row first, then class3 (descending id), then common; the unknown category is not shown
        assert_eq!(rows, vec![vec![3], vec![2, 0], vec![1]]);
        // 4K: one pixel per unit
        let right = l.place(Side::Right, &rows, 3840., 2160., 1., 130.);
        assert_eq!(right[0].1, Rect::new(1920. + 73., 2160. - 320. - 130. - 2. * 134., 130., 130.));
        let common = right.iter().find(|(i, _)| *i == 1).unwrap().1;
        assert_eq!((common.x, common.bottom()), (1993., 2160. - 320.), "the lowest row ends at rect.y");
        let second = right.iter().find(|(i, _)| *i == 0).unwrap().1;
        assert_eq!(second.x - 1993., 134., "pitch = icon + skillPadding");
        // the left panel mirrors the right one about the centre (HYPOTHESIS)
        let left = l.place(Side::Left, &rows, 3840., 2160., 1., 130.);
        for ((li, lr), (ri, rr)) in left.iter().zip(&right) {
            assert_eq!(li, ri);
            assert_eq!((lr.y, lr.right()), (rr.y, 3840. - rr.x));
        }
    }

    #[test]
    fn categories_follow_the_viewer_port() {
        assert_eq!(category(Some("sor"), "sor", 3), "class1");
        assert_eq!(category(Some("sor"), "sor", 1), "class3");
        assert_eq!(category(Some("sor"), "", 0), "common");
        assert_eq!(category(Some("sor"), "pal", 2), "otherClass");
        assert_eq!(category(None, "", 0), "otherClass");
    }

    #[test]
    fn toggle_and_escape() {
        let mut s = SkillSelect::default();
        s.toggle(Side::Right);
        assert_eq!(s.open, Some(Side::Right));
        s.toggle(Side::Left);
        assert_eq!(s.open, Some(Side::Left), "the other button switches sides");
        s.toggle(Side::Left);
        assert_eq!(s.open, None);
        s.toggle(Side::Right);
        assert!(s.esc());
        assert!(!s.esc());
        assert_eq!(strip_color_codes("Press ÿc41-8ÿc0 to bind a skill"), "Press 1-8 to bind a skill");
    }

    /// Installed panel: a release on a tile selects it and closes; a release elsewhere closes; a frame with the HUD's
    /// own click (consumed) keeps it open.
    #[test]
    fn installed_panel_selects_and_closes() {
        use crate::{assets::{Assets, GameReader}, text::Fonts, ui::{Input, UiState}};
        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut st = UiState::default();
        let icon = Icon { sheet: "data/hd/global/ui/spells/sorceress/soskillicon.sprite", frame: 0 };
        let choices = [
            Choice { id: 36, source: None, icon, category: "class3", hotkey: Some("1"), quantity: None, unusable: false },
            Choice { id: 0, source: None, icon: Icon { sheet: "data/hd/global/ui/spells/submenu/skillicon.sprite", frame: 0 }, category: "common", hotkey: None, quantity: None, unusable: false },
            Choice { id: 36, source: Some(0x1234), icon, category: "charged", hotkey: None, quantity: Some(2), unusable: false },
            Choice { id: 36, source: Some(0x1235), icon, category: "charged", hotkey: None, quantity: Some(8), unusable: false },
        ];
        let layout = Layout::from_layout(&assets.layout(SKILL_SELECT)).expect("installed skillselecthd.json");
        let tiles = layout.place(Side::Left, &layout.rows(&choices), 1920., 1080., 0.5, 130.);
        let mut sel = SkillSelect { open: Some(Side::Left) };
        let mut frame = |sel: &mut SkillSelect, input: Input, set: WeaponSet| {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
            let r = sel.draw(&mut ui, &choices, Some((0, None)), set, Some(("1", "8")));
            (r, ui.finish().0)
        };
        let tile = |index| tiles.iter().find(|(i, _)| *i == index).unwrap().1.center();
        let at = tile(3);
        let (hover, list) = frame(&mut sel, Input { cursor: at, ..Default::default() }, WeaponSet::One);
        assert_eq!((hover.hovered, hover.selected, sel.open), (Some((36, Some(0x1235))), None, Some(Side::Left)));
        assert!(list.quads.len() >= 4, "skill tiles, border and help line");
        // Pressing one item and releasing over another with the same skill id must never select it.
        frame(&mut sel, Input { cursor: tile(2), pressed: true, down: true, ..Default::default() }, WeaponSet::One);
        let (crossed, _) = frame(&mut sel, Input { cursor: at, released: true, ..Default::default() }, WeaponSet::One);
        assert_eq!(crossed.selected, None);
        sel.open = Some(Side::Left);
        frame(&mut sel, Input { cursor: at, pressed: true, down: true, ..Default::default() }, WeaponSet::One);
        let (pick, _) = frame(&mut sel, Input { cursor: at, released: true, ..Default::default() }, WeaponSet::One);
        assert_eq!((pick.selected, pick.took_click, sel.open), (Some((Side::Left, 36, Some(0x1235))), true, None));
        sel.toggle(Side::Left);
        let (away, _) = frame(&mut sel, Input { cursor: [5., 5.], released: true, ..Default::default() }, WeaponSet::One);
        assert_eq!((away.closed, away.took_click, sel.open), (true, true, None));
        let missing = assets.missing.borrow().clone();
        assert!(missing.iter().all(|m| !m.contains("skillselect") && !m.contains("SkillSelect")), "{missing:?}");
        sel.open = Some(Side::Left);
        frame(&mut sel, Input { cursor: at, pressed: true, down: true, ..Default::default() }, WeaponSet::One);
        let (after_swap, _) = frame(&mut sel, Input { cursor: at, released: true, ..Default::default() }, WeaponSet::Two);
        assert_eq!(after_swap.selected, None, "a press on set I cannot select in set II");
        // D2R_SKILL_SELECT_DUMP=<file.png>: the lower HUD with the left panel open, cursor on the first tile (evidence)
        if let Ok(out) = std::env::var("D2R_SKILL_SELECT_DUMP") {
            let input = Input { cursor: at, ..Default::default() };
            let mut sel = SkillSelect { open: Some(Side::Left) };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
            let left = super::super::SkillSlot { icon: Some(choices[1].icon), hotkey: None, quantity: None, unusable: false };
            super::super::draw_lower(&mut ui, &super::super::LowerHud { left_skill: left, ..Default::default() });
            sel.draw(&mut ui, &choices, Some((0, None)), WeaponSet::One, Some(("1", "8")));
            let list = ui.finish().0;
            let mut px = [64u8, 64, 64, 255].repeat(1920 * 1080);
            crate::draw::raster(&list, &fonts.atlas, &mut px, 1920, 1080);
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&out).unwrap()), 1920, 1080);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&px).unwrap();
        }
    }

    fn classic_test_assets() -> crate::assets::Assets {
        use std::collections::HashMap;
        let profile = jsonc::Profile::from_value(
            jsonc::parse(
                r#"{ "FontColorWhite": { "r": 240, "g": 240, "b": 240, "a": 255 },
                "FontColorGold": { "r": 199, "g": 179, "b": 119, "a": 255 },
                "TooltipStyle": { "fontStyle": { "fontColor": "$FontColorWhite", "pointSize": 36 },
                    "padding": [ 20, 12, 20, 12 ], "backgroundColor": [ 0, 0, 0, 0.75 ],
                    "DefaultColor": "$FontColorWhite", "UniqueColor": "$FontColorGold" } }"#,
            )
            .unwrap(),
        );
        let mut strings = HashMap::new();
        strings.insert("SkillSelectSkillBindingHelpText".into(), "Press ÿc4%s-%sÿc0 to bind a skill".into());
        let assets = crate::assets::Assets::synthetic(profile, vec![crate::search_list::test_support::box_font()], strings);
        let layout = jsonc::parse(
            r#"{
                "type": "SkillSelectPanel", "name": "SkillSelect",
                "fields": { "anchor": { "x": 0.5, "y": 1 }, "rect": { "y": -320 },
                    "displayGroups": [ { "skillCategories": [ "otherClass", "charged", "scroll" ] }, { "skillCategories": "class1" },
                        { "skillCategories": "class2" }, { "skillCategories": "class3" }, { "skillCategories": "common" } ],
                    "centerMirrorSkills": true, "centerMirrorGapWidth": 146, "skillPadding": { "x": 4, "y": 4 } },
                "children": [
                    { "type": "TextBoxWidget", "name": "SkillBindText", "fields": {
                        "rect": { "x": 0, "y": 35 },
                        "style": { "fontColor": "$FontColorWhite", "pointSize": 36,
                            "highlight": { "backgroundColor": [ 0, 0, 0, 0.686 ] } } } }
                ]
            }"#,
        )
        .unwrap();
        assets.put_layout(SKILL_SELECT, layout);
        assets
    }

    #[test]
    fn classic_mode_clamps_tiles_and_bind_hint_inside_viewport() {
        use crate::{text::Fonts, ui::{Input, UiState}};
        let assets = classic_test_assets();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut st = UiState::default();
        let input = Input::default();
        let vp = Rect::new(100., 0., 600., 450.);
        let mode = UiMode::classic(vp, UiMode::CLASSIC_REF_SIZE);
        let choices: Vec<Choice<'static>> = (0..8).map(|i| choice(i, "common")).chain([choice(20, "class1")]).collect();

        for side in [Side::Left, Side::Right] {
            let mut sel = SkillSelect { open: Some(side) };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 800, 450).with_mode(mode);
            let rects = sel.tile_rects(&mut ui, &choices);
            assert_eq!(rects.len(), choices.len());
            for (_, r) in &rects {
                assert!(r.x >= vp.x - 0.01 && r.right() <= vp.right() + 0.01, "{side:?} tile leaked x: {r:?} vs {vp:?}");
                assert!(r.y >= vp.y - 0.01 && r.bottom() <= vp.bottom() + 0.01, "{side:?} tile leaked y: {r:?} vs {vp:?}");
            }
            // Scaled rect_y keeps tiles in the lower half above the HUD bar instead of floating mid-screen.
            let max_bottom = rects.iter().map(|(_, r)| r.bottom()).fold(0f32, f32::max);
            assert!(max_bottom > 340. && max_bottom < 410., "{side:?} tiles bottom unexpected: {max_bottom}");

            sel.draw(&mut ui, &choices, Some((0, None)), WeaponSet::One, Some(("D", "6")));
            let list = ui.finish().0;
            for q in &list.quads {
                let r = Rect::new(q.dst[0], q.dst[1], q.dst[2], q.dst[3]);
                assert!(r.x >= vp.x - 0.01 && r.right() <= vp.right() + 0.01, "{side:?} quad leaked x: {r:?} vs {vp:?}");
                assert!(r.y >= vp.y - 0.01 && r.bottom() <= vp.bottom() + 0.01, "{side:?} quad leaked y: {r:?} vs {vp:?}");
            }
        }
    }

    #[test]
    fn classic_bind_hint_backdrop_encloses_text_without_overlap() {
        use crate::{draw::Tex, text::Fonts, ui::{Input, UiState}};
        let assets = classic_test_assets();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut st = UiState::default();
        let input = Input::default();
        let vp = Rect::new(100., 0., 600., 450.);
        let mode = UiMode::classic(vp, UiMode::CLASSIC_REF_SIZE);
        let choices = [choice(0, "common"), choice(1, "common"), choice(20, "class1")];
        let mut sel = SkillSelect { open: Some(Side::Right) };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 800, 450).with_mode(mode);
        let tile_rects = sel.tile_rects(&mut ui, &choices);
        let max_tile_bottom = tile_rects.iter().map(|(_, r)| r.bottom()).fold(0f32, f32::max);
        sel.draw(&mut ui, &choices, Some((0, None)), WeaponSet::One, Some(("D", "6")));
        let list = ui.finish().0;

        let (bg_idx, bg_quad) = list
            .quads
            .iter()
            .enumerate()
            .find(|(_, q)| matches!(q.tex, Tex::White) && (q.tint[3] - 0.686).abs() < 0.01)
            .expect("bind-hint highlight backdrop quad");
        let bg = Rect::new(bg_quad.dst[0], bg_quad.dst[1], bg_quad.dst[2], bg_quad.dst[3]);
        assert!(bg.x >= vp.x - 0.01 && bg.right() <= vp.right() + 0.01, "backdrop leaked x: {bg:?}");
        assert!(bg.y >= vp.y - 0.01 && bg.bottom() <= vp.bottom() + 0.01, "backdrop leaked y: {bg:?}");
        assert!(bg.y >= max_tile_bottom - 0.01, "backdrop must sit below skill tiles: {bg:?} vs {max_tile_bottom}");

        let glyph_quads: Vec<(usize, Rect)> = list
            .quads
            .iter()
            .enumerate()
            .filter(|(_, q)| matches!(q.tex, Tex::Glyphs))
            .map(|(i, q)| (i, Rect::new(q.dst[0], q.dst[1], q.dst[2], q.dst[3])))
            .collect();
        assert!(!glyph_quads.is_empty(), "bind-hint glyphs must be drawn");
        for &(idx, gr) in &glyph_quads {
            assert!(idx > bg_idx, "backdrop drawn at {bg_idx} must precede glyph at {idx}");
            assert!(gr.x >= bg.x - 0.01 && gr.right() <= bg.right() + 0.01, "glyph {gr:?} exceeded backdrop x {bg:?}");
            assert!(gr.y >= bg.y - 0.01 && gr.bottom() <= bg.bottom() + 0.01, "glyph {gr:?} exceeded backdrop y {bg:?}");
        }
    }

    #[test]
    fn classic_skill_select_anchors_above_centered_hud_buttons_in_800_1066_and_853() {
        use crate::{
            assets::Sheet,
            playtest_hud::Panel,
            text::Fonts,
            ui::{Input, UiState},
        };

        let assets = classic_test_assets();
        assets.insert_layout(
            Panel::HUD_PANEL_CLASSIC,
            serde_json::json!({
                "type": "SDHeadsUpPanel",
                "name": "HUDPanel",
                "fields": { "anchor": { "x": 0.5, "y": 1 }, "rect": { "y": -104, "height": 104 } },
                "children": [
                    {
                        "type": "Widget", "name": "Left", "fields": { "rect": { "width": 165, "height": 104 } },
                        "children": [{ "type": "SkillSelectButtonWidget", "name": "LeftSkillButton", "fields": { "rect": { "x": 117, "y": 56 } } }]
                    },
                    {
                        "type": "Widget", "name": "Right", "fields": { "rect": { "width": 165, "height": 104 } },
                        "children": [{ "type": "SkillSelectButtonWidget", "name": "RightSkillButton", "fields": { "rect": { "x": 0, "y": 56 } } }]
                    }
                ]
            }),
        );
        let mode_800 = UiMode::classic(Rect::new(0., 0., 800., 600.), [800., 600.]);
        let mode_1066 = UiMode::classic(Rect::new(0., 0., 1066., 600.), [1066., 600.]);
        let mode_853 = UiMode::classic(Rect::new(0., 0., 853., 480.), [853., 480.]);
        assets.insert_sheet_for(mode_800, "Spells/Sorceress/SoSkillicon", Sheet::solid("soskillicon", 48, 48, 1, [80, 140, 220, 255]));

        let mut fonts = Fonts::new(&assets).unwrap();
        let choices = [choice(10, "common"), choice(5, "common"), choice(20, "class1")];
        let input = Input::default();

        for (mode, w, h, left_btn_x, right_btn_x) in [
            (mode_800, 800u32, 600u32, 117.0f32, 635.0f32),
            (mode_1066, 1066, 600, 133. + 117., 133. + 635.),
            (mode_853, 853, 480, 106.5 + 117., 106.5 + 475.),
        ] {
            let vp = Rect::new(0., 0., w as f32, h as f32);
            let mut st = UiState::default();
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h).with_mode(mode);

            let sel_left = SkillSelect { open: Some(Side::Left) };
            let left_rects = sel_left.tile_rects(&mut ui, &choices);
            let left_first = left_rects.iter().find(|((id, _), _)| *id == 10).unwrap().1;
            let left_second = left_rects.iter().find(|((id, _), _)| *id == 5).unwrap().1;
            assert!((left_first.x - left_btn_x).abs() < 0.01, "{w}x{h} left col 0: {:?} vs {left_btn_x}", left_first);
            assert!(left_second.x > left_first.x, "{w}x{h} left popup extends right from LeftSkillButton");
            assert!(left_first.bottom() < h as f32 - 48., "{w}x{h} left popup sits above skill button");

            let sel_right = SkillSelect { open: Some(Side::Right) };
            let right_rects = sel_right.tile_rects(&mut ui, &choices);
            let right_first = right_rects.iter().find(|((id, _), _)| *id == 10).unwrap().1;
            let right_second = right_rects.iter().find(|((id, _), _)| *id == 5).unwrap().1;
            assert!((right_first.x - right_btn_x).abs() < 0.01, "{w}x{h} right col 0: {:?} vs {right_btn_x}", right_first);
            assert!(right_second.x < right_first.x, "{w}x{h} right popup extends left from RightSkillButton");
            assert!(((left_first.x + right_first.right()) - w as f32).abs() < 0.01, "{w}x{h} mirrored about center");

            // Wide row clamps cleanly within the viewport.
            let wide_choices: Vec<Choice<'static>> = (0..18).map(|i| choice(i, "common")).collect();
            let wide_rects = SkillSelect { open: Some(Side::Right) }.tile_rects(&mut ui, &wide_choices);
            for (_, r) in &wide_rects {
                assert!(r.x >= vp.x - 0.01 && r.right() <= vp.right() + 0.01, "{w}x{h} wide clamp x: {r:?}");
                assert!(r.y >= vp.y - 0.01 && r.bottom() <= vp.bottom() + 0.01, "{w}x{h} wide clamp y: {r:?}");
            }
            drop(ui);

            // Clicking a placed tile selects it and closes the popup.
            let target = right_first.center();
            let mut sel = SkillSelect { open: Some(Side::Right) };
            let mut cs = UiState::default();
            let press = Input { cursor: target, down: true, pressed: true, ..Default::default() };
            let mut ui_p = Ui::new(&assets, &mut fonts, &press, &mut cs, w, h).with_mode(mode);
            let _ = sel.draw(&mut ui_p, &choices, None, WeaponSet::One, None);
            drop(ui_p);
            let release = Input { cursor: target, released: true, ..Default::default() };
            let mut ui_r = Ui::new(&assets, &mut fonts, &release, &mut cs, w, h).with_mode(mode);
            let res = sel.draw(&mut ui_r, &choices, None, WeaponSet::One, None);
            drop(ui_r);
            assert_eq!(res.selected, Some((Side::Right, 10, None)), "{w}x{h}");
            assert_eq!(sel.open, None);
        }
    }
}
