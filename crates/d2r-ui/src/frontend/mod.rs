//! frontend: the realm screens of the connected client, drawn from the installed HD layouts
//! without the 3D scenes: character select, character create, the lobby with create game and join game, and the
//! confirmation modals. The host (`d2r-client realm`) owns the realm sessions and feeds these screens plain data;
//! the screens return events.
//!
//! SOURCE (installed layouts, 3.3.93847 frozen host; labels are `@` keys of the installed strings):
//! - `characterselectpanelhd.json`, `mainmenupanelhd.json` (Play and Lobby buttons), `deletecharactermodalhd.json`
//!   over `confirmationmodalhd.json`;
//! - `charactercreatepanelhd.json`;
//! - `lobbybackgroundpanelhd.json`, `creategamepanelhd.json`, `joingamepanelhd.json`;
//! - `gamequeuepanelhd.json` and `joingamemodalhd.json` (the create queue and the join waits, `waiting`).
//!
//! Hidden (D2R-only or out of this step): the 3D cameras, player loaders and figurines, the Warlock and the RotW
//! version, Toggle Legacy, the upsell, the loading logo, the online game settings cog, the chat gem and chat
//! arrows, Allow Battle.net Friends, Item Spacing, Desecrated (Terror) Zones, the ping and desecrated indicators,
//! the Ladder tab and the join list's difficulty filter (its background sprite is not named in the layout).
//! The sign-in screen has no installed layout (step 2 of the plan waits for the user's decision).

pub mod account; // The 1.14d account screens (no installed layout)
pub mod brand; // The optional backdrop and logo behind the sign-in and account screens
pub mod character_create;
pub mod character_select;
pub mod chat;
pub mod dropdown_list; // The open dropdown list measured on ref 11
pub mod game_chat; // The in-game chat window (refs 31 to 36)
pub mod friends;
pub mod ladder;
pub mod stage3d;
pub mod tcpip; // tcpip-ui: the offline TCP/IP host and join controls
pub mod lobby;
pub mod login; // The Battle.net sign-in screen (no installed layout)
pub mod modal;
pub mod play_difficulty;
pub mod text_input;
pub mod tree;
pub mod waiting;

use crate::assets::{Assets, Face};
use crate::draw::Rect;
use crate::jsonc;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{id, Id, ScrollParts, Ui};
use serde_json::Value;
use tree::{Node, Tree};

pub use text_input::{Charset, TextEvent, TextInput, TextKey};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RegionOption {
    /// None = Auto (Lowest Ping); Some(region_id) = explicit official or community region/host.
    pub id: Option<String>,
    pub label: String,
    pub rtt_ms: Option<u16>,
    pub player_hosted: bool,
    pub host_name: String,
    pub free_seats: u16,
}

impl RegionOption {
    pub fn auto() -> Self {
        Self {
            id: None,
            label: "Auto (Lowest Ping)".into(),
            rtt_ms: None,
            player_hosted: false,
            host_name: String::new(),
            free_seats: 0,
        }
    }

    pub fn display_label(&self) -> String {
        if self.id.is_none() {
            return if self.label.is_empty() { "Auto (Lowest Ping)".into() } else { self.label.clone() };
        }
        let base = if self.player_hosted {
            let host = if !self.host_name.is_empty() {
                self.host_name.as_str()
            } else if !self.label.is_empty() {
                self.label.as_str()
            } else {
                "Host"
            };
            format!("[Community: {host}]")
        } else if !self.label.is_empty() {
            self.label.clone()
        } else {
            self.id.clone().unwrap_or_default()
        };
        match self.rtt_ms {
            Some(ms) => format!("{base} · {ms} ms"),
            None => base,
        }
    }

    pub fn preference(&self) -> (Option<String>, bool) {
        // Auto never routes to community hosts; allow_community is true only on explicit community selection.
        match &self.id {
            None => (None, false),
            Some(id) => (Some(id.clone()), self.player_hosted),
        }
    }
}

pub(crate) fn update_region_list(current: &mut Vec<RegionOption>, selected: &mut usize, next: Vec<RegionOption>) {
    let prev_id = current.get(*selected).and_then(|r| r.id.clone());
    *current = next;
    *selected = prev_id
        .and_then(|id| current.iter().position(|r| r.id.as_deref() == Some(id.as_str())))
        .unwrap_or(0);
}

pub(crate) fn selected_region_preference(regions: &[RegionOption], selected: usize) -> (Option<String>, bool) {
    regions.get(selected).map_or((None, false), RegionOption::preference)
}

pub(crate) fn region_dropdown_id(scope: &str) -> Id {
    id(&[scope, "RegionDropdown"])
}

pub(crate) fn draw_outline(ui: &mut Ui<'_>, r: Rect, thickness: f32, color: [f32; 4]) {
    let t = thickness.max(1.);
    for edge in [
        Rect::new(r.x, r.y, r.w, t),
        Rect::new(r.x, r.bottom() - t, r.w, t),
        Rect::new(r.x, r.y, t, r.h),
        Rect::new(r.right() - t, r.y, t, r.h),
    ] {
        ui.fill(edge, color);
    }
}

fn fit_region_style(ui: &Ui<'_>, text: &str, max_w: f32, base: Style) -> Style {
    if max_w <= 0. || ui.text_width(text, &base) <= max_w {
        return base;
    }
    for size in [18., 16., 14.] {
        if size < base.size {
            let candidate = base.size(size);
            if ui.text_width(text, &candidate) <= max_w {
                return candidate;
            }
        }
    }
    base.size(14.)
}

const REGION_DROPDOWN_MAX_VISIBLE_ROWS: usize = 8;

#[derive(Clone, Copy, Debug)]
pub(crate) struct RegionDropdownLayout {
    pub list_rect: Rect,
    pub rows_rect: Rect,
    pub pitch: f32,
    pub max_scroll: f32,
}

pub(crate) fn region_dropdown_layout(
    ui: &Ui<'_>,
    field_rect: Rect,
    row_count: usize,
    expand_upwards: bool,
) -> RegionDropdownLayout {
    let pitch = dropdown_list::row_rect(field_rect, 0, 1, expand_upwards).h;
    let gap = dropdown_list::list_rect(field_rect, 1, expand_upwards).h - pitch;
    let margin = ui.px(8.);
    let vp = ui.viewport();
    let avail_list_h = if expand_upwards {
        (field_rect.y - (vp.y + margin)).max(0.)
    } else {
        ((vp.bottom() - margin) - field_rect.bottom()).max(0.)
    };
    let avail_rows_h = (avail_list_h - gap).max(0.);
    let desired_rows = row_count.min(REGION_DROPDOWN_MAX_VISIBLE_ROWS);
    let fit_rows = if pitch > 0. { (avail_rows_h / pitch).floor() as usize } else { 0 };
    let rows_h = if fit_rows > 0 {
        desired_rows.min(fit_rows) as f32 * pitch
    } else {
        avail_rows_h.min(desired_rows as f32 * pitch)
    };
    let list_h = if rows_h > 0. { gap + rows_h } else { 0. };
    let list_rect = if expand_upwards {
        Rect::new(field_rect.x, field_rect.y - list_h, field_rect.w, list_h)
    } else {
        Rect::new(field_rect.x, field_rect.bottom(), field_rect.w, list_h)
    };
    let rows_rect = if expand_upwards {
        Rect::new(list_rect.x, list_rect.y, list_rect.w, rows_h)
    } else {
        Rect::new(list_rect.x, list_rect.y + gap, list_rect.w, rows_h)
    };
    let content_h = row_count as f32 * pitch;
    let max_scroll = (content_h - rows_h).max(0.);
    RegionDropdownLayout { list_rect, rows_rect, pitch, max_scroll }
}

pub(crate) fn region_dropdown(
    ui: &mut Ui<'_>,
    scope: &str,
    field_rect: Rect,
    selected: &mut usize,
    regions: &[RegionOption],
    enabled: bool,
    expand_upwards: bool,
) -> bool {
    let did = region_dropdown_id(scope);
    if regions.is_empty() {
        *selected = 0;
        if ui.st.open_dropdown == Some(did) {
            ui.st.open_dropdown = None;
            ui.st.scroll.remove(&did);
        }
        return false;
    }
    if *selected >= regions.len() {
        *selected = 0;
    }
    let can_open = enabled && !ui.pointer_blocked();
    if !can_open && ui.st.open_dropdown == Some(did) {
        ui.st.open_dropdown = None;
        ui.st.scroll.remove(&did);
    }
    let open = can_open && ui.st.open_dropdown == Some(did);
    let resp = ui.interact(did, field_rect, enabled);
    let frame = if !enabled { 2 } else if open || resp.held { 1 } else if resp.hovered { 3 } else { 0 };
    let has_art = ui.sheet("PANEL/DropdownButton_Large_Center").is_some()
        && ui.sheet("PANEL/DropdownButton_Large_Left").is_some()
        && ui.sheet("PANEL/DropdownButton_Large_Right").is_some();
    if has_art {
        ui.growable(
            "PANEL/DropdownButton_Large_Left",
            "PANEL/DropdownButton_Large_Center",
            "PANEL/DropdownButton_Large_Right",
            frame,
            field_rect,
            false,
        );
    } else {
        let bg = if !enabled {
            [0.08, 0.08, 0.08, 0.85]
        } else if open || resp.held {
            [0.16, 0.14, 0.12, 0.95]
        } else if resp.hovered {
            [0.14, 0.13, 0.12, 0.95]
        } else {
            [0.09, 0.08, 0.08, 0.92]
        };
        ui.fill(field_rect, bg);
        draw_outline(ui, field_rect, ui.px(2.), [0.52, 0.44, 0.28, 0.9]);
    }
    let text_color = jsonc::color_of(Some(&ui.assets.var("FontColorLightGold"))).unwrap_or([1., 0.96, 0.89, 1.]);
    let base_style = Style::new(Face::BlizzardGlobal, 20., text_color).align(HAlign::Center, VAlign::Center);
    let (ml, mr) = if has_art { (ui.px(16.), ui.px(54.)) } else { (ui.px(12.), ui.px(28.)) };
    let text_r = Rect::new(field_rect.x + ml, field_rect.y, (field_rect.w - ml - mr).max(0.), field_rect.h);
    let labels: Vec<String> = regions.iter().map(RegionOption::display_label).collect();
    if let Some(current) = labels.get(*selected) {
        let st = fit_region_style(ui, current, text_r.w, base_style);
        ui.push_clip(text_r);
        ui.text(current, &st, text_r);
        ui.pop_clip();
    }
    if resp.clicked && can_open {
        if open {
            ui.st.open_dropdown = None;
            ui.st.scroll.remove(&did);
        } else {
            ui.st.open_dropdown = Some(did);
            ui.st.scroll.insert(did, 0.);
        }
    }
    let old = *selected;
    if open && enabled && !ui.pointer_blocked() {
        let layout = region_dropdown_layout(ui, field_rect, labels.len(), expand_upwards);
        let list_r = layout.list_rect;
        let rows_r = layout.rows_rect;
        let pitch = layout.pitch;
        let max_scroll = layout.max_scroll;
        let mut scroll = ui.st.scroll.get(&did).copied().unwrap_or(0.).clamp(0., max_scroll);
        if max_scroll > 0. && list_r.contains(ui.input.cursor) && ui.input.wheel != 0 {
            scroll = (scroll - ui.input.wheel as f32 * pitch).clamp(0., max_scroll);
        }
        ui.st.scroll.insert(did, scroll);
        let scrollbar_w = if max_scroll > 0. { ui.px(8.).max(4.) } else { 0. };
        let scrollbar_pad = if max_scroll > 0. { ui.px(3.).max(2.) } else { 0. };
        let track_r = Rect::new(
            rows_r.right() - scrollbar_w - scrollbar_pad,
            rows_r.y + scrollbar_pad,
            scrollbar_w,
            (rows_r.h - scrollbar_pad * 2.).max(0.),
        );
        let over_track = max_scroll > 0. && track_r.contains(ui.input.cursor);
        let text_right_pad = ui.px(10.) + if max_scroll > 0. { scrollbar_w + scrollbar_pad * 2. } else { 0. };
        let mut chosen = None;
        std::mem::swap(&mut ui.list, &mut ui.top);
        ui.push_clip(rows_r);
        for (i, label) in labels.iter().enumerate() {
            let ir = Rect::new(rows_r.x, rows_r.y + pitch * i as f32 - scroll, rows_r.w, pitch);
            if ir.bottom() <= rows_r.y || ir.y >= rows_r.bottom() {
                continue;
            }
            let vis_ir = ir.intersect(&rows_r);
            let hov = !over_track && vis_ir.contains(ui.input.cursor);
            let row_text_r = Rect::new(ir.x + ui.px(10.), ir.y, (ir.w - ui.px(10.) - text_right_pad).max(0.), ir.h);
            let row_color = dropdown_list::text_color(ui, hov);
            let st = fit_region_style(ui, label, row_text_r.w, base_style.color(row_color));
            dropdown_list::draw_row(ui, ir, hov);
            ui.push_clip(row_text_r);
            ui.text(label, &st, row_text_r);
            ui.pop_clip();
            if hov && ui.input.pressed {
                chosen = Some(i);
            }
        }
        if max_scroll > 0. && track_r.h > 0. {
            let content_h = labels.len() as f32 * pitch;
            ui.fill(track_r, [0.05, 0.05, 0.05, 0.85]);
            let thumb_h = (track_r.h * (rows_r.h / content_h)).clamp(ui.px(20.).min(track_r.h), track_r.h);
            let frac = (scroll / max_scroll).clamp(0., 1.);
            let thumb_y = track_r.y + (track_r.h - thumb_h) * frac;
            let thumb_r = Rect::new(track_r.x + 1., thumb_y, (track_r.w - 2.).max(1.), thumb_h);
            ui.fill(thumb_r, [0.68, 0.58, 0.36, 0.92]);
        }
        ui.pop_clip();
        std::mem::swap(&mut ui.list, &mut ui.top);
        if ui.input.pressed {
            ui.consumed = true;
            if over_track {
                let frac = ((ui.input.cursor[1] - track_r.y) / track_r.h.max(1.)).clamp(0., 1.);
                ui.st.scroll.insert(did, (frac * max_scroll).clamp(0., max_scroll));
            } else {
                if let Some(i) = chosen {
                    *selected = i;
                }
                if !field_rect.contains(ui.input.cursor) {
                    ui.st.open_dropdown = None;
                    ui.st.scroll.remove(&did);
                }
            }
        }
        if list_r.contains(ui.input.cursor) {
            ui.blocked = true;
        }
    }
    *selected != old
}

/// MCP class order (Amazon = 0) and the installed class name keys.
pub const CLASS_KEYS: [&str; 8] = ["Amazon", "Sorceress", "Necromancer", "Paladin", "Barbarian", "Druid", "Assassin", "Warlock"];
/// Class description keys in the same order (installed strings).
pub const CLASS_DESCRIPTIONS: [&str; 8] = ["strAmazonDesc", "strSorcDesc", "strNecroDesc", "strPalDesc", "strBarbDesc", "strDruDesc", "strAssDesc", "strWarlockDesc"];
/// The create-game difficulty labels (`creategamepanelhd.json`, `joingamepanelhd.json` `difficultyLabels`).
pub const DIFFICULTY_KEYS: [&str; 3] = ["@strCreateGameNormalText", "@strCreateGameNightmareText", "@strCreateGameHellText"];

/// Every installed layout the realm screens read.
pub struct Layouts {
    pub select: Tree,
    pub menu: Tree,
    /// `mainmenubuttonribbonhd.json`: the left panel of character select (logo, Options, Cinematics, Credits, Exit)
    pub ribbon: Tree,
    pub delete: Tree,
    pub confirm: Tree,
    pub play_difficulty: Tree,
    pub create: Tree,
    pub lobby: Tree,
    pub create_game: Tree,
    pub join_game: Tree,
    pub queue: Tree,
    pub join_modal: Tree,
    pub chat: Tree,
    pub friends: Tree,
    pub add_friend: Tree,
    pub context_menu: Tree,
    pub ladder: Tree,
    /// tcpip-ui: `tcpippanelhd.json` (the join panel's close button and lecture), when installed
    pub tcpip: Option<Tree>,
}

impl Layouts {
    pub fn load(assets: &Assets) -> Result<Self, String> {
        Ok(Self {
            select: Tree::load(assets, character_select::FILE)?,
            menu: character_select::online_play(Tree::load(assets, character_select::MENU_FILE)?),
            ribbon: Tree::load(assets, character_select::RIBBON_FILE)?,
            delete: Tree::load(assets, modal::DELETE_FILE)?,
            confirm: Tree::load(assets, modal::CONFIRM_FILE)?,
            play_difficulty: play_difficulty::load(assets)?,
            create: Tree::load(assets, character_create::FILE)?,
            lobby: Tree::load(assets, lobby::FILE)?,
            create_game: Tree::load(assets, lobby::CREATE_FILE)?,
            join_game: Tree::load(assets, lobby::JOIN_FILE)?,
            queue: Tree::load(assets, waiting::QUEUE_FILE)?,
            join_modal: Tree::load(assets, waiting::JOIN_MODAL_FILE)?,
            chat: Tree::load(assets, chat::FILE)?,
            friends: Tree::load(assets, friends::FILE)?,
            add_friend: Tree::load(assets, friends::ADD_FILE)?,
            context_menu: Tree::load(assets, friends::MENU_FILE)?,
            ladder: Tree::load(assets, ladder::FILE)?,
            tcpip: tcpip::load(assets),
        })
    }
}

/// The installed `PlayerTitle` key of a character (ui.json), or None before its first title.
///
/// SOURCE (public documentation, The Arreat Summit, and the installed keys): the title follows the finished
/// difficulties: classic Sir / Lord / Baron (female Dame / Lady / Baroness), hardcore Count / Duke / King (Countess /
/// Duchess / Queen); expansion Slayer / Champion / Patriarch (Matriarch), hardcore Destroyer / Conqueror / Guardian.
/// SOURCE (legacy code reconstruction, the statstring progression byte): one difficulty is 5 acts in the expansion
/// and 4 in classic, so the title index is `progression / 5` (or `/ 4`), at most 3.
/// The female classes are the Amazon, the Sorceress and the Assassin (MCP classes 0, 1 and 6).
pub fn title_key(class: u8, expansion: bool, hardcore: bool, progression: u8) -> Option<&'static str> {
    let index = (progression / if expansion { 5 } else { 4 }).min(3) as usize;
    if index == 0 {
        return None;
    }
    let female = matches!(class, 0 | 1 | 6);
    let keys: [&str; 3] = match (expansion, hardcore, female) {
        (true, false, false) => ["@MaleSlayerPlayerTitle", "@MaleChampionPlayerTitle", "@PatriarchPlayerTitle"],
        (true, false, true) => ["@FemaleSlayerPlayerTitle", "@FemaleChampionPlayerTitle", "@MatriarchPlayerTitle"],
        (true, true, false) => ["@MaleDestroyerPlayerTitle", "@MaleConquerorPlayerTitle", "@MaleGuardianPlayerTitle"],
        (true, true, true) => ["@FemaleDestroyerPlayerTitle", "@FemaleConquerorPlayerTitle", "@FemaleGuardianPlayerTitle"],
        (false, false, false) => ["@SirPlayerTitle", "@LordPlayerTitle", "@BaronPlayerTitle"],
        (false, false, true) => ["@DamePlayerTitle", "@LadyPlayerTitle", "@BaronessPlayerTitle"],
        (false, true, false) => ["@CountPlayerTitle", "@DukePlayerTitle", "@KingPlayerTitle"],
        (false, true, true) => ["@CountessPlayerTitle", "@DuchessPlayerTitle", "@QueenPlayerTitle"],
    };
    Some(keys[index - 1])
}

/// The text of a row title: an `@` key resolves through the installed strings without its `%s` name slot.
/// HYPOTHESIS (retail capture `ingame-ui-refs` 01): the Title box shows the title word alone ("Matriarch") above
/// the Name box, so the `%s` of the installed format is dropped there.
pub fn title_text(assets: &Assets, title: &str) -> String {
    if !title.starts_with('@') {
        return title.to_string();
    }
    assets.text(title).replace("%s", "").trim().to_string()
}

/// One character of the realm account (MCP_CHARLIST2 and its statstring).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CharacterRow {
    pub name: String,
    /// MCP class, Amazon = 0
    pub class: u8,
    pub level: u8,
    pub hardcore: bool,
    pub dead: bool,
    pub expansion: bool,
    pub ladder: bool,
    /// the title the host derives from progress (an `@` key of [`title_key`] or plain text); `None` puts the name
    /// at `noTitleCharacterNamePosition`
    pub title: Option<String>,
}

/// The installed name of an MCP class (the key itself when out of range).
pub fn class_name(assets: &Assets, class: u8) -> String {
    CLASS_KEYS.get(class as usize).map_or_else(|| format!("class {class}"), |k| assets.text(&format!("@{k}")))
}

/// `LevelAndClassDescription` ("Level %d %s").
pub fn level_class(assets: &Assets, level: u8, class: u8) -> String {
    let fmt = assets.text("@LevelAndClassDescription");
    fmt.replacen("%d", &level.to_string(), 1).replacen("%s", &class_name(assets, class), 1)
}

/// A `ScrollControllerWidget`'s parts (the amounts as the other ui lists read them).
pub fn scroll_parts(n: &Node) -> ScrollParts {
    let s = |k: &str| n.str(k).unwrap_or("").to_string();
    ScrollParts {
        background: String::new(),
        up: s("upArrowFilepath"),
        down: s("downArrowFilepath"),
        thumb: s("barFilepath"),
        // HYPOTHESIS: the realm layouts name no amounts; one row per notch reads naturally, the arrows half a row
        wheel_amount: n.num("wheelScrollAmount").unwrap_or(90.),
        button_amount: n.num("buttonScrollAmount").unwrap_or(60.),
        button_delay_s: n.num("buttonScrollDelayMS").unwrap_or(100.) / 1000.,
        wheel_sound: n.str("wheelScrollSound").map(str::to_string),
        button_sound: n.str("buttonScrollSound").map(str::to_string),
    }
}

/// The `fontStyle` of an input field (falls back to `style`).
pub fn input_style(n: &Node) -> Style {
    let f = n.fields.get("fontStyle").filter(|v| v.is_object()).or_else(|| n.fields.get("style")).unwrap_or(&Value::Null);
    crate::style::style_of(f)
}

/// A `TextBoxWidget`'s `style`, or its `altStyle` when `useAltStyleIfDoesntFit` and the text is wider than the rect.
pub fn fitting_style(ui: &Ui<'_>, n: &Node, text: &str) -> Style {
    let style = n.style("style");
    if n.fields.get("useAltStyleIfDoesntFit").and_then(Value::as_bool) == Some(true) && n.size[0] > 0. && ui.text_width(text, &style) > ui.px(n.size[0]) {
        if let Some(alt) = n.fields.get("altStyle") {
            return crate::style::style_of(alt);
        }
    }
    style
}

/// A `TextBoxWidget` text in its rect, wrapped at the rect width when its style asks for `options.lineWrap`, the
/// lines from the rect top (the layouts' default vertical alignment).
/// HYPOTHESIS: greedy word wrap, lines 1.2 x the font size apart (the options window's wrap rule).
pub fn wrapped_label(ui: &mut Ui<'_>, n: &Node, offset: [f32; 2], text: &str) {
    let wrap = n.fields.get("style").and_then(|s| s.get("options")).and_then(|o| o.get("lineWrap")).and_then(Value::as_bool) == Some(true);
    let style = n.style("style");
    let r = tree::rect(ui, n, offset);
    if !wrap || r.w <= 0. || ui.text_width(text, &style) <= r.w {
        ui.text(text, &style, r);
        return;
    }
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(l) if ui.text_width(&format!("{l} {word}"), &style) <= r.w => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    let line_h = ui.px(style.size * crate::text::PX_PER_POINT * 1.2);
    let one = style.align(style.h, crate::text::VAlign::Center);
    for (k, l) in lines.iter().enumerate() {
        ui.text(l, &one, crate::draw::Rect::new(r.x, r.y + line_h * k as f32, r.w, line_h));
    }
}

/// `text` in `r`, greedy-wrapped at the rect width when it does not fit on one line (the
/// [`wrapped_label`] rule, without its `lineWrap` switch: for texts whose layout is not installed). The block is
/// centred vertically for a centred style, else it starts at the rect top.
pub fn wrapped_text(ui: &mut Ui<'_>, text: &str, style: &crate::text::Style, r: crate::draw::Rect) {
    if r.w <= 0. || ui.text_width(text, style) <= r.w {
        ui.text(text, style, r);
        return;
    }
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(l) if ui.text_width(&format!("{l} {word}"), style) <= r.w => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    let line_h = ui.px(style.size * crate::text::PX_PER_POINT * 1.2);
    let top = match style.v {
        crate::text::VAlign::Center => r.y + (r.h - line_h * lines.len() as f32) * 0.5,
        _ => r.y,
    };
    let one = style.align(style.h, crate::text::VAlign::Center);
    for (k, l) in lines.iter().enumerate() {
        ui.text(l, &one, crate::draw::Rect::new(r.x, top + line_h * k as f32, r.w, line_h));
    }
}

/// Draws the static widgets of `tree` in order (images and labelled text boxes) except the hidden ones, list
/// templates and the ones `own` draws itself (it returns true for those).
pub fn walk(ui: &mut Ui<'_>, tree: &Tree, offset: [f32; 2], hidden: &[&str], mut own: impl FnMut(&mut Ui<'_>, usize, &Node) -> bool) {
    let mut skip_below: Option<usize> = None;
    for (i, n) in tree.nodes.iter().enumerate() {
        if let Some(d) = skip_below {
            if n.depth > d {
                continue;
            }
            skip_below = None;
        }
        if hidden.contains(&n.name.as_str()) || tree.in_list(i) {
            skip_below = Some(n.depth);
            continue;
        }
        if own(ui, i, n) {
            continue;
        }
        tree::draw_static(ui, n, offset);
    }
}

/// Seconds as H:MM:SS (HYPOTHESIS: the installed strings have no elapsed-time format; the logon queue's
/// `LogonQueueEstimatedQueueTimeHMS` uses `%d:%02d:%02d`).
pub fn hms(seconds: u32) -> String {
    format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

pub(crate) fn num_or(v: Option<&Value>, d: f32) -> f32 {
    jsonc::num(v).unwrap_or(d)
}

/// Rasterizes a realm screen's draw list over the dark backdrop and writes it as an RGBA PNG (headless checks).
pub fn write_png(path: &std::path::Path, list: &crate::draw::DrawList, atlas: &crate::text::Atlas, w: u32, h: u32) -> std::io::Result<()> {
    write_png_over(path, list, atlas, w, h, false)
}

/// [`write_png`]; `layer`: no backdrop, the RGB premultiplied by the coverage in alpha (to lay over a 3D frame:
/// out = rgb + frame x (1 - alpha)).
pub fn write_png_over(path: &std::path::Path, list: &crate::draw::DrawList, atlas: &crate::text::Atlas, w: u32, h: u32, layer: bool) -> std::io::Result<()> {
    let mut px = vec![0u8; (w * h * 4) as usize];
    if !layer {
        for p in px.chunks_mut(4) {
            p.copy_from_slice(&[16, 14, 12, 255]);
        }
    }
    crate::draw::raster(list, atlas, &mut px, w, h);
    if !layer {
        for p in px.chunks_mut(4) {
            p[3] = 255;
        }
    }
    let file = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut wr| wr.write_image_data(&px)).map_err(std::io::Error::other)
}

#[cfg(test)]
pub(crate) mod testing {
    use crate::assets::{Assets, GameReader};
    use crate::text::Fonts;
    use crate::ui::{Input, Ui, UiState};

    /// The installed assets and fonts; a test that calls this fails without the installed game files.
    pub fn installed() -> (Assets, Fonts) {
        let reader = GameReader::new().unwrap_or_else(|e| panic!("the installed game files: {e}"));
        let assets = Assets::load(Box::new(reader)).unwrap_or_else(|e| panic!("installed UI assets: {e}"));
        let fonts = Fonts::new(&assets).unwrap_or_else(|e| panic!("installed fonts: {e}"));
        (assets, fonts)
    }

    /// Runs `f` for one frame per input and returns the last frame's draw list.
    pub fn frames(assets: &Assets, fonts: &mut Fonts, st: &mut UiState, inputs: &[Input], w: u32, h: u32, mut f: impl FnMut(&mut Ui<'_>, usize)) -> crate::draw::DrawList {
        let mut last = None;
        for (i, input) in inputs.iter().enumerate() {
            let mut ui = Ui::new(assets, fonts, input, st, w, h);
            f(&mut ui, i);
            last = Some(ui.finish().0);
        }
        last.expect("one input at least")
    }

    /// A left click at `p`: the press frame and the release frame.
    pub fn click(p: [f32; 2]) -> [Input; 2] {
        [Input { cursor: p, down: true, pressed: true, dt: 1. / 60., ..Default::default() }, Input { cursor: p, released: true, dt: 1. / 60., ..Default::default() }]
    }

    pub fn idle() -> Input {
        Input { cursor: [-1., -1.], dt: 1. / 60., ..Default::default() }
    }

    /// Writes a 1920x1080 frame dump next to the test binary's target dir (`D2R_UI_DUMP_DIR` overrides).
    pub fn dump(name: &str, list: &crate::draw::DrawList, fonts: &Fonts, w: u32, h: u32) -> std::path::PathBuf {
        let dir = std::env::var_os("D2R_UI_DUMP_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("frontend"));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(name);
        super::write_png(&path, list, &fonts.atlas, w, h).expect("png");
        // `D2R_UI_DUMP_LAYER=1`: also `<name>-layer.png` (no backdrop) to lay over a 3D frame
        if std::env::var("D2R_UI_DUMP_LAYER").is_ok_and(|v| v == "1") {
            let layer = dir.join(name.replace(".png", "-layer.png"));
            super::write_png_over(&layer, list, &fonts.atlas, w, h, true).expect("png");
        }
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_follow_difficulty_mode_and_sex() {
        assert_eq!(title_key(1, true, false, 4), None);
        assert_eq!(title_key(1, true, false, 5), Some("@FemaleSlayerPlayerTitle"));
        assert_eq!(title_key(3, true, false, 15), Some("@PatriarchPlayerTitle"));
        assert_eq!(title_key(6, true, false, 15), Some("@MatriarchPlayerTitle"));
        assert_eq!(title_key(4, true, true, 10), Some("@MaleConquerorPlayerTitle"));
        assert_eq!(title_key(4, true, true, 13), Some("@MaleConquerorPlayerTitle"));
        assert_eq!(title_key(2, false, false, 4), Some("@SirPlayerTitle"));
        assert_eq!(title_key(0, false, true, 12), Some("@QueenPlayerTitle"));
        assert_eq!(title_key(5, true, true, 255), Some("@MaleGuardianPlayerTitle"));
    }

    #[test]
    fn hms_formats() {
        assert_eq!(hms(0), "0:00:00");
        assert_eq!(hms(3725), "1:02:05");
    }

    #[test]
    fn region_option_labels_and_preferences() {
        let auto = RegionOption::auto();
        assert_eq!(auto.display_label(), "Auto (Lowest Ping)");
        assert_eq!(auto.preference(), (None, false));

        // Even if player_hosted or rtt_ms are set on an Auto entry (id: None), Auto never opts into community hosts.
        let spoofed_auto = RegionOption {
            id: None,
            label: String::new(),
            rtt_ms: Some(12),
            player_hosted: true,
            host_name: "Sneaky".into(),
            free_seats: 8,
        };
        assert_eq!(spoofed_auto.display_label(), "Auto (Lowest Ping)");
        assert_eq!(spoofed_auto.preference(), (None, false));

        let custom_auto = RegionOption { id: None, label: "Auto".into(), ..Default::default() };
        assert_eq!(custom_auto.display_label(), "Auto");
        assert_eq!(custom_auto.preference(), (None, false));

        let official_no_rtt = RegionOption {
            id: Some("us-east".into()),
            label: "US East".into(),
            rtt_ms: None,
            player_hosted: false,
            host_name: String::new(),
            free_seats: 64,
        };
        assert_eq!(official_no_rtt.display_label(), "US East");
        assert_eq!(official_no_rtt.preference(), (Some("us-east".into()), false));

        let official_with_rtt = RegionOption { rtt_ms: Some(38), ..official_no_rtt };
        assert_eq!(official_with_rtt.display_label(), "US East · 38 ms");
        assert_eq!(official_with_rtt.preference(), (Some("us-east".into()), false));

        let community_no_rtt = RegionOption {
            id: Some("node-7".into()),
            label: "FallbackLabel".into(),
            rtt_ms: None,
            player_hosted: true,
            host_name: "Alice".into(),
            free_seats: 12,
        };
        assert_eq!(community_no_rtt.display_label(), "[Community: Alice]");
        assert_eq!(community_no_rtt.preference(), (Some("node-7".into()), true));

        let community_with_rtt = RegionOption { rtt_ms: Some(94), ..community_no_rtt };
        assert_eq!(community_with_rtt.display_label(), "[Community: Alice] · 94 ms");
        assert_eq!(community_with_rtt.preference(), (Some("node-7".into()), true));

        let community_label_fallback = RegionOption {
            id: Some("node-8".into()),
            label: "BobNode".into(),
            rtt_ms: Some(55),
            player_hosted: true,
            host_name: String::new(),
            free_seats: 4,
        };
        assert_eq!(community_label_fallback.display_label(), "[Community: BobNode] · 55 ms");
        assert_eq!(community_label_fallback.preference(), (Some("node-8".into()), true));
    }

    #[test]
    fn region_dropdown_clears_and_emits_no_top_rows_when_disabled_blocked_or_empty() {
        let (assets, mut fonts) = testing::installed();
        let (w, h) = (1920, 1080);
        let field = Rect::new(300., 500., 220., 36.);
        let scope = "test/region-guard";
        let did = region_dropdown_id(scope);
        let regions = vec![
            RegionOption::auto(),
            RegionOption { id: Some("us-east".into()), label: "US East".into(), rtt_ms: Some(32), player_hosted: false, host_name: String::new(), free_seats: 10 },
            RegionOption { id: Some("eu-west".into()), label: "EU West".into(), rtt_ms: Some(90), player_hosted: false, host_name: String::new(), free_seats: 10 },
        ];
        let row1_center = dropdown_list::row_rect(field, 1, regions.len(), false).center();
        let press_row1 = crate::ui::Input { cursor: row1_center, down: true, pressed: true, dt: 1. / 60., ..Default::default() };

        // Disabled dropdown clears open_dropdown, ignores clicks, and emits zero top quads.
        let mut st = crate::ui::UiState::default();
        st.open_dropdown = Some(did);
        st.scroll.insert(did, 12.);
        let mut selected = 0usize;
        let mut ui = Ui::new(&assets, &mut fonts, &press_row1, &mut st, w, h);
        let changed = region_dropdown(&mut ui, scope, field, &mut selected, &regions, false, false);
        assert!(!changed);
        assert_eq!(selected, 0);
        assert!(ui.top.quads.is_empty(), "disabled dropdown must emit zero top-layer quads");
        assert_eq!(ui.st.open_dropdown, None);

        // Pointer-blocked dropdown clears open_dropdown, ignores clicks, and emits zero top quads.
        st.open_dropdown = Some(did);
        let mut ui = Ui::new(&assets, &mut fonts, &press_row1, &mut st, w, h);
        let changed = ui.with_pointer_blocked(true, |ui| region_dropdown(ui, scope, field, &mut selected, &regions, true, false));
        assert!(!changed);
        assert_eq!(selected, 0);
        assert!(ui.top.quads.is_empty(), "pointer-blocked dropdown must emit zero top-layer quads");
        assert_eq!(ui.st.open_dropdown, None);

        // Empty regions catalog clears open_dropdown and emits zero top quads.
        st.open_dropdown = Some(did);
        let mut ui = Ui::new(&assets, &mut fonts, &press_row1, &mut st, w, h);
        let changed = region_dropdown(&mut ui, scope, field, &mut selected, &[], true, false);
        assert!(!changed);
        assert_eq!(selected, 0);
        assert!(ui.top.quads.is_empty(), "empty catalog must emit zero top-layer quads");
        assert_eq!(ui.st.open_dropdown, None);
    }

    #[test]
    fn region_dropdown_33_rows_stays_in_viewport_and_scrolls_to_last_row() {
        let (assets, mut fonts) = testing::installed();
        let (w, h) = (1920, 1080);
        let mut regions = vec![RegionOption::auto()];
        for i in 1..=32 {
            regions.push(RegionOption {
                id: Some(format!("region-{i:02}")),
                label: format!("Region {i:02}"),
                rtt_ms: Some(20 + i as u16 * 3),
                player_hosted: i % 5 == 0,
                host_name: if i % 5 == 0 { format!("Host{i:02}") } else { String::new() },
                free_seats: 16,
            });
        }
        assert_eq!(regions.len(), 33);

        let cases = [
            ("test/lobby-up", Rect::new(600., 567., 182.5, 33.), true),
            ("test/near-top-up", Rect::new(600., 120., 182.5, 33.), true),
            ("test/play-down", Rect::new(820., 704., 248., 31.), false),
            ("test/near-bottom-down", Rect::new(820., 920., 248., 31.), false),
        ];

        for (scope, field, up) in cases {
            let did = region_dropdown_id(scope);
            let mut st = crate::ui::UiState::default();
            let mut selected = 5usize;

            for input in testing::click(field.center()) {
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
                region_dropdown(&mut ui, scope, field, &mut selected, &regions, true, up);
            }
            assert_eq!(st.open_dropdown, Some(did), "{scope}: clicking field opens dropdown");
            assert_eq!(st.scroll.get(&did).copied(), Some(0.), "{scope}: opening resets scroll to 0");

            let idle_in = testing::idle();
            let layout = {
                let mut ui = Ui::new(&assets, &mut fonts, &idle_in, &mut st, w, h);
                let l = region_dropdown_layout(&ui, field, regions.len(), up);
                region_dropdown(&mut ui, scope, field, &mut selected, &regions, true, up);
                let margin = ui.px(8.);
                if up {
                    assert!(l.list_rect.y >= margin - 0.01, "{scope}: list top {} < margin {margin}", l.list_rect.y);
                } else {
                    assert!(l.list_rect.bottom() <= h as f32 - margin + 0.01, "{scope}: list bottom {} > {}", l.list_rect.bottom(), h as f32 - margin);
                }
                assert!(l.list_rect.y >= 0. && l.list_rect.bottom() <= h as f32, "{scope}: list out of viewport {:?}", l.list_rect);
                let visible_rows = (l.rows_rect.h / l.pitch).round() as usize;
                assert!(visible_rows <= REGION_DROPDOWN_MAX_VISIBLE_ROWS && l.max_scroll > 0., "{scope}: expected capped scrollable layout {l:?}");
                assert!(!ui.top.quads.is_empty(), "{scope}: open dropdown should draw rows");
                for q in &ui.top.quads {
                    assert!(q.dst[1] >= -0.01 && q.dst[1] + q.dst[3] <= h as f32 + 0.01, "{scope}: quad out of viewport {:?}", q.dst);
                }
                l
            };

            // Row 0 (Auto) is at the top on open and selectable.
            let row0_pt = [layout.rows_rect.x + 30., layout.rows_rect.y + layout.pitch * 0.5];
            for input in testing::click(row0_pt) {
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
                region_dropdown(&mut ui, scope, field, &mut selected, &regions, true, up);
            }
            assert_eq!(selected, 0, "{scope}: top row on open must select Auto (index 0)");
            assert_eq!(st.open_dropdown, None);

            // Re-open, wheel-scroll to the bottom, and select row 32.
            for input in testing::click(field.center()) {
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
                region_dropdown(&mut ui, scope, field, &mut selected, &regions, true, up);
            }
            let wheel_down = crate::ui::Input { cursor: layout.list_rect.center(), wheel: -40, dt: 1. / 60., ..Default::default() };
            {
                let mut ui = Ui::new(&assets, &mut fonts, &wheel_down, &mut st, w, h);
                region_dropdown(&mut ui, scope, field, &mut selected, &regions, true, up);
                for q in &ui.top.quads {
                    assert!(q.dst[1] >= -0.01 && q.dst[1] + q.dst[3] <= h as f32 + 0.01, "{scope}: scrolled quad out of viewport {:?}", q.dst);
                }
            }
            assert!((st.scroll.get(&did).copied().unwrap_or(0.) - layout.max_scroll).abs() < 0.01, "{scope}: wheel should scroll to max_scroll");
            let last_row_pt = [layout.rows_rect.x + 30., layout.rows_rect.bottom() - layout.pitch * 0.5];
            for input in testing::click(last_row_pt) {
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
                region_dropdown(&mut ui, scope, field, &mut selected, &regions, true, up);
            }
            assert_eq!(selected, 32, "{scope}: scrolling down must reach row 32");
            assert_eq!(st.open_dropdown, None);

            // Re-opening resets scroll back to 0 so Auto is visible at top again.
            for input in testing::click(field.center()) {
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
                region_dropdown(&mut ui, scope, field, &mut selected, &regions, true, up);
            }
            assert_eq!(st.scroll.get(&did).copied(), Some(0.), "{scope}: reopen must reset scroll to 0");
        }
    }

    /// Local research aid: writes installed layouts to `D2R_REALM_LAYOUT_DUMP` (a local directory, never
    /// committed) so the screens they describe can be read. Prints each file's size or its read error.
    #[test]
    #[ignore = "writes installed layouts to a local directory (D2R_REALM_LAYOUT_DUMP)"]
    fn dump_installed_layouts() {
        let Some(dir) = std::env::var_os("D2R_REALM_LAYOUT_DUMP") else { return };
        use crate::assets::{Files, GameReader};
        let reader = GameReader::new().expect("the installed game files");
        let names = std::env::var("D2R_REALM_LAYOUT_NAMES").unwrap_or_default();
        std::fs::create_dir_all(&dir).unwrap();
        for name in names.split(',').filter(|n| !n.is_empty()) {
            match reader.read(&format!("data/global/ui/layouts/{name}")) {
                Ok(bytes) => {
                    std::fs::write(std::path::Path::new(&dir).join(name), &bytes).unwrap();
                    println!("layout {name}: {} bytes", bytes.len());
                }
                Err(e) => println!("layout {name}: {e}"),
            }
        }
    }
}
