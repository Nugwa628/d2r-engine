//! Character select without the 3D scene: `characterselectpanelhd.json` (the right panel, the character list, Create
//! New, Delete, Convert to Expansion, the Online / Offline tabs and the scroll bar), the Play and Lobby buttons and
//! the online game settings cog of `mainmenupanelhd.json`, and the left panel `mainmenubuttonribbonhd.json` (the
//! animated logo, Options, Cinematics, Credits and Exit).
//!
//! SOURCE (installed layouts): the ribbon buttons send `PanelManager:OpenPanel:SettingsPanel` (Options),
//! `FrontEndNavigation:ToCinematics`, `PanelManager:OpenPanel:CreditsModal` and `FrontEndNavigation:ToExit`; the
//! screen returns them as events and the host opens the windows.
//! SOURCE (installed `mainmenubuttonribbonhd.json`): the ribbon's `MotDSection` is a header tile (`@MessageOfTheDayTitle`)
//! over a body tile, both `PANEL/TooltipBorder/TooltipBorder` on black at 0.80, with a scroll view whose
//! `MotDBodyText` has an empty layout text (filled at run time; wrapped, centred, `leading` 0.9).
//! HYPOTHESIS (public documentation, BNETDocs SID_NEWS_INFO: the entry with timestamp 0 is the message of the day):
//! the section shows the realm's message of the day and stays hidden without one (the retail capture
//! `ingame-ui-refs` 01 shows none). The host fills [`CharacterSelect::motd`].
//! UNRESOLVED: scrolling a message longer than the view (the scroll controller is not interactive; the view clips).
//! SOURCE: `CharacterList` `selectionChangedSound` (`cursor_movement_hd`) is queued when the selection changes.
//! The cog (`OnlinePlaySettingsButton`, `PanelManager:OpenPanel:OnlineGameSettingsPanel`) is drawn in its disabled
//! frame: the Game Creation settings window (`onlinegamesettingspanelhd.json` over `SettingsPanelHD.json`) is not
//! built yet (UNRESOLVED). The circular-arrows button right of the list is Convert to Expansion (the retail capture
//! `ingame-ui-refs` 01 shows it disabled for its selected expansion character), not a list refresh.
//!
//! SOURCE (installed layouts): the list template `CharacterTemplate` (612 x 184) with `FrontEnd_CharacterTile`, the
//! Ladder, Hardcore and Classic / Expansion icons, Title, Name and Level&Class; `noTitleCharacterNamePosition`,
//! `noTitleCharacterLevelClassPosition`, `hardcoreCharacterNameColor`, `deadHardcoreTint`; the `Selection` image.
//! `SecondaryContextButton` (FrontEndNavigation:ToLobby) has no text in the layout; it shows `@LobbyButton`.
//!
//! HYPOTHESIS: the status icons pack to the right: the version icon stays at 545, Hardcore at 488, and Ladder takes
//! `shiftStatusIconPosition2` (490) when there is no Hardcore icon.
//! HYPOTHESIS: Play opens the lobby on the Create Game tab and Lobby on the Join Game tab (`defaultTab` 1); D2R's
//! online Play creates a game from its online settings panel, which this step does not draw.
//! The host supplies the roster for the current Online or Offline tab.
//! SOURCE (installed layout): the panel `MainMenuHDPanel` carries `onlinePlayButtonPosition` (-624, 1865) and
//! `offlinePlayButtonPosition` (-305, 1865) beside the button's own rect (-1010, 1865); the realm screens are the
//! online path, so Play and its cog stand at the online position ([`online_play`]): Play left of the divider,
//! Lobby right of it, the cog under Play, as in the retail capture 01. Which position the panel class picks when
//! is a HYPOTHESIS by the field names (capture 01 matches the online one).
//! tcpip-ui: [`CharacterSelect::tcpip`] is the offline TCP/IP mode without a gateway: the Online tab disabled
//! unless [`super::tcpip::TcpipMode::online`] is set, Play / Host with the party icon, the divider and Join at the
//! online positions, the cog enabled ([`super::tcpip`]).

use super::modal::Modal;
use super::tree::{self, Tree};
use super::{fitting_style, level_class, scroll_parts, walk, CharacterRow, Layouts, TextKey};
use crate::draw::Rect;
use crate::ui::Ui;
use serde_json::Value;

pub const FILE: &str = "characterselectpanelhd.json";

/// Moves `QuickPlayButton` and its children (the cog) to the panel's `onlinePlayButtonPosition` (SOURCE field of
/// `mainmenupanelhd.json`). A layout without the field keeps the button's own rect.
pub fn online_play(mut t: Tree) -> Tree {
    let Some(pos) = t.nodes.first().and_then(|r| r.fields.get("onlinePlayButtonPosition")).map(|v| crate::jsonc::xy_of(Some(v))) else { return t };
    let Some(i) = t.index("QuickPlayButton") else { return t };
    let own = crate::jsonc::xy_of(t.nodes[i].fields.get("rect"));
    let d = [pos[0] - own[0], pos[1] - own[1]];
    let depth = t.nodes[i].depth;
    for n in t.nodes[i..].iter_mut().enumerate().take_while(|(k, n)| *k == 0 || n.depth > depth).map(|(_, n)| n) {
        n.at = [n.at[0] + d[0], n.at[1] + d[1]];
    }
    t
}
pub const MENU_FILE: &str = "mainmenupanelhd.json";
pub const RIBBON_FILE: &str = "mainmenubuttonribbonhd.json";

const SCROLL_ID: &str = "frontend/select/scroll";
const HIDDEN_SELECT: &[&str] = &["LadderIconTooltip", "ClassicIconTooltip", "ExpansionIconTooltip", "HardcoreIconTooltip"];
const HIDDEN_MENU: &[&str] = &[
    "Act1Camera", "Act2Camera", "Act3Camera", "Act4Camera", "Act5Camera", "PreloadAmazon", "PreloadSorceress", "PreloadNecromancer",
    "PreloadPaladin", "PreloadBarbarian", "PreloadDruid", "PreloadAssassin", "PreloadWarlock", "Player", "Act1Player", "Act2Player",
    "Act3Player", "Act4Player", "Act5Player", "PlayerInfoContainer",
];
const HIDDEN_RIBBON: &[&str] = &["MotDSection"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RosterTab {
    #[default]
    Online,
    Offline,
}

/// Character Select & Lobby keyboard navigation polish (`Up`/`Down` immediate select + auto-scroll,
/// `Enter` direct Normal-only launch, Lobby `Tab` order `Game Name -> Password -> Difficulty`). `D2R_REALM_KEYNAV_POLISH=0` disables.
pub fn realm_keynav_polish_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_REALM_KEYNAV_POLISH").map_or(true, |v| v.trim() != "0"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectEvent {
    Roster(RosterTab),
    Select(usize),
    /// Play opens the difficulty picker for this character.
    Play(usize),
    /// Enter on Character Select: launches Normal directly when only Normal is unlocked,
    /// otherwise opens the difficulty picker cleanly.
    EnterPlay(usize),
    /// Lobby: the lobby's Join Game tab with this character
    Lobby(usize),
    Create,
    /// confirmed in the delete modal
    Delete(usize),
    /// confirmed in the convert modal
    Convert(usize),
    /// Escape without a modal: leave the realm
    Exit,
    /// the ribbon's Options button (`PanelManager:OpenPanel:SettingsPanel`)
    Options,
    /// the ribbon's Cinematics button (`FrontEndNavigation:ToCinematics`)
    Cinematics,
    /// the ribbon's Credits button (`PanelManager:OpenPanel:CreditsModal`)
    Credits,
    /// the ribbon's Exit button (`FrontEndNavigation:ToExit`: leave the game)
    ExitGame,
    /// tcpip-ui: Join (TCP/IP mode): the address entry for this character
    Join(usize),
    /// tcpip-ui: the party icon switched the hosted game to public (true) or private
    SetPublic(bool),
    /// tcpip-ui: the cog under Play (TCP/IP mode): the game creation settings
    GameSettings,
}

#[derive(Debug, Default)]
pub struct CharacterSelect {
    pub selected: Option<usize>,
    roster: RosterTab,
    roster_selection: [Option<usize>; 2],
    roster_selection_name: [Option<String>; 2],
    last_synced_selected: Option<usize>,
    last_roster_names: [Vec<String>; 2],
    scroll_to_selected: bool,
    modal: Option<(Modal, ModalFor)>,
    /// a message modal from the host (realm errors)
    pub message: Option<Modal>,
    /// the realm's message of the day (empty: the ribbon's MotD section stays hidden)
    pub motd: String,
    /// tcpip-ui: the offline TCP/IP mode (no Battle.net gateway): Offline roster only, Play / Host, Join, the party
    /// icon and the cog ([`super::tcpip`])
    pub tcpip: Option<super::tcpip::TcpipMode>,
    /// TCP/IP mode: enable the stock Create New button directly (used by 1.14d TCP/IP and 3.4 refresh fallback).
    pub tcpip_create: bool,
    /// TCP/IP mode: per-row flag indicating whether Convert is available for that offline character (e.g. v105 edition 2).
    pub tcpip_convertible: Vec<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModalFor {
    Delete(usize),
    Convert(usize),
}

impl CharacterSelect {
    pub fn roster(&self) -> RosterTab {
        self.roster
    }

    pub fn set_roster(&mut self, tab: RosterTab) {
        if self.roster == tab {
            return;
        }
        self.roster_selection[self.roster as usize] = self.selected;
        self.roster = tab;
        self.selected = self.roster_selection[tab as usize];
        self.last_synced_selected = self.selected;
        self.scroll_to_selected = true;
    }

    /// Name of the currently remembered character on the active roster tab, if any.
    pub fn selected_name(&self) -> Option<&str> {
        self.roster_selection_name[self.roster as usize].as_deref()
    }

    /// Selects the character matching `name` (case-insensitively) in `rows` and schedules a scroll-into-view.
    pub fn select_by_name(&mut self, name: &str, rows: &[CharacterRow]) -> bool {
        let Some(idx) = rows.iter().position(|r| r.name.eq_ignore_ascii_case(name)) else {
            return false;
        };
        let tab = self.roster as usize;
        self.selected = Some(idx);
        self.roster_selection[tab] = Some(idx);
        self.roster_selection_name[tab] = Some(rows[idx].name.clone());
        self.last_synced_selected = Some(idx);
        self.last_roster_names[tab] = rows.iter().map(|r| r.name.clone()).collect();
        self.scroll_to_selected = true;
        true
    }

    /// Reconciles `self.selected` against a potentially refreshed/reordered `rows` slice:
    /// preserves the remembered character by name when the server reorders or removes another row,
    /// honors explicit caller updates to `self.selected` (including newly created heroes),
    /// and clamps out-of-range indices to the nearest remaining row rather than jumping to index 0.
    pub fn reconcile_selection(&mut self, rows: &[CharacterRow]) {
        let tab = self.roster as usize;
        if rows.is_empty() {
            self.selected = None;
            self.last_synced_selected = None;
            self.last_roster_names[tab].clear();
            return;
        }
        let find_saved = |saved: &Option<String>| {
            saved.as_deref().and_then(|name| rows.iter().position(|r| r.name.eq_ignore_ascii_case(name)))
        };
        if self.selected != self.last_synced_selected {
            let next = match self.selected {
                Some(i) if i < rows.len() => i,
                Some(i) => i.min(rows.len() - 1),
                None => find_saved(&self.roster_selection_name[tab]).unwrap_or(0),
            };
            self.selected = Some(next);
            self.scroll_to_selected = true;
        } else {
            match self.selected {
                Some(i) if i >= rows.len() => {
                    let next = find_saved(&self.roster_selection_name[tab]).unwrap_or_else(|| i.min(rows.len() - 1));
                    self.selected = Some(next);
                    self.scroll_to_selected = true;
                }
                Some(i) => {
                    if let Some(saved) = self.roster_selection_name[tab].as_deref()
                        && !rows[i].name.eq_ignore_ascii_case(saved)
                        && self.last_roster_names[tab].iter().any(|n| n.eq_ignore_ascii_case(&rows[i].name))
                        && let Some(idx) = rows.iter().position(|r| r.name.eq_ignore_ascii_case(saved))
                    {
                        self.selected = Some(idx);
                        self.scroll_to_selected = true;
                    }
                }
                None => {
                    let next = find_saved(&self.roster_selection_name[tab]).unwrap_or(0);
                    self.selected = Some(next);
                    self.scroll_to_selected = true;
                }
            }
        }
        self.record_selection(rows);
        self.last_roster_names[tab] = rows.iter().map(|r| r.name.clone()).collect();
    }

    fn record_selection(&mut self, rows: &[CharacterRow]) {
        let tab = self.roster as usize;
        self.roster_selection[tab] = self.selected;
        self.roster_selection_name[tab] = self.selected.and_then(|i| rows.get(i)).map(|r| r.name.clone());
        self.last_synced_selected = self.selected;
    }

    pub fn show_message(&mut self, text: impl Into<String>) {
        self.message = Some(Modal::message(text));
    }

    pub fn modal_open(&self) -> bool {
        self.modal.is_some() || self.message.is_some()
    }

    /// Draws the screen. `busy` disables the buttons while the host waits for the realm.
    pub fn draw(&mut self, ui: &mut Ui<'_>, l: &Layouts, rows: &[CharacterRow], busy: bool, keys: &[TextKey]) -> Option<SelectEvent> {
        self.reconcile_selection(rows);
        let enter = keys.contains(&TextKey::Enter);
        let escape = keys.contains(&TextKey::Escape);
        let blocked = self.modal_open();
        let mut out = None;
        ui.with_pointer_blocked(blocked, |ui| {
            let motd = if self.roster == RosterTab::Online { self.motd.as_str() } else { "" };
            out = draw_ribbon(ui, &l.ribbon, busy, motd);
            out = self.draw_panel(ui, &l.select, rows, busy).or(out.take());
            out = self.draw_menu(ui, &l.menu, rows, busy).or(out.take());
        });
        if let Some(m) = &mut self.message {
            if m.draw(ui, &l.confirm, enter, escape).is_some() {
                self.message = None;
            }
            return None;
        }
        if let Some((m, what)) = &mut self.modal {
            let tree = if matches!(what, ModalFor::Delete(_)) { &l.delete } else { &l.confirm };
            match m.draw(ui, tree, enter, escape) {
                Some(true) => {
                    let ev = match *what {
                        ModalFor::Delete(i) if i < rows.len() => Some(SelectEvent::Delete(i)),
                        ModalFor::Convert(i) if i < rows.len() => Some(SelectEvent::Convert(i)),
                        _ => None,
                    };
                    self.modal = None;
                    return ev;
                }
                Some(false) => self.modal = None,
                None => {}
            }
            return None;
        }
        if !busy {
            if (self.roster == RosterTab::Online || self.tcpip.is_some()) && keys.contains(&TextKey::Enter)
                && let Some(i) = self.selected.filter(|&i| !rows[i].dead)
            {
                return Some(if realm_keynav_polish_on() {
                    SelectEvent::EnterPlay(i)
                } else {
                    SelectEvent::Play(i)
                });
            }
            let n = rows.len();
            let before = self.selected;
            if let (Some(i), true) = (self.selected, n > 0) {
                // Up/Down/Home/End move the selection
                if keys.contains(&TextKey::Up) && i > 0 {
                    self.selected = Some(i - 1);
                }
                if keys.contains(&TextKey::Down) && i + 1 < n {
                    self.selected = Some(i + 1);
                }
                if keys.contains(&TextKey::Home) && i > 0 {
                    self.selected = Some(0);
                }
                if keys.contains(&TextKey::End) && i + 1 < n {
                    self.selected = Some(n - 1);
                }
            }
            if self.selected != before {
                self.record_selection(rows);
                selection_sound(ui, &l.select);
                if realm_keynav_polish_on() && let Some(next_i) = self.selected {
                    if let Some(li) = l.select.index("CharacterList") {
                        let row_h = l.select.index_in(li, "CharacterTemplate").map_or(184., |i| l.select.nodes[i].size[1]);
                        let view = tree::rect(ui, &l.select.nodes[li], [0., 0.]);
                        let row_px = ui.px(row_h);
                        let top = row_px * next_i as f32;
                        let bot = top + row_px;
                        let key = crate::ui::id(&[SCROLL_ID]);
                        let cur = ui.st.scroll.get(&key).copied().unwrap_or(0.);
                        let max_scroll = (row_px * n as f32 - view.h).max(0.);
                        let next_scroll = if top < cur {
                            top
                        } else if bot > cur + view.h {
                            bot - view.h
                        } else {
                            cur
                        };
                        ui.st.scroll.insert(key, next_scroll.clamp(0., max_scroll));
                    }
                    return Some(SelectEvent::Select(next_i));
                }
            }
            if escape {
                return Some(SelectEvent::Exit);
            }
        }
        match out {
            Some(SelectEvent::Delete(i)) => {
                self.modal = Some((Modal::delete(&l.delete), ModalFor::Delete(i)));
                None
            }
            Some(SelectEvent::Convert(i)) => {
                let prompt = if self.tcpip.is_some() {
                    let row = rows.get(i);
                    let who = row.map_or("this character", |r| r.name.as_str());
                    if row.is_some_and(|r| !r.expansion) {
                        format!(
                            "Convert {who} from Classic (edition 1) to Lord of Destruction (edition 2)?\nA .edition1.bak backup will be saved first."
                        )
                    } else {
                        format!(
                            "Convert {who} from Lord of Destruction (edition 2) to Reign of the Warlock (edition 3)?\nA .edition2.bak backup will be saved first."
                        )
                    }
                } else {
                    format!("{} {}", ui.assets.text("@strexpansionconvert3"), ui.assets.text("@strexpansionconvert5"))
                };
                self.modal = Some((Modal::new(prompt, "@ok", Some("@UIBack")), ModalFor::Convert(i)));
                None
            }
            o => o,
        }
    }

    fn draw_panel(&mut self, ui: &mut Ui<'_>, t: &Tree, rows: &[CharacterRow], busy: bool) -> Option<SelectEvent> {
        let root = &t.nodes[0];
        let name_color = crate::jsonc::color_of(root.fields.get("hardcoreCharacterNameColor"));
        let dead_tint = crate::jsonc::color_of(root.fields.get("deadHardcoreTint")).unwrap_or([1., 0.3, 0.3, 1.]);
        let xy = |k: &str, d: [f32; 2]| root.fields.get(k).map_or(d, |v| crate::jsonc::xy_of(Some(v)));
        let no_title_name = xy("noTitleCharacterNamePosition", [25., 68.]);
        let no_title_level = xy("noTitleCharacterLevelClassPosition", [25., 120.]);
        let shift2 = xy("shiftStatusIconPosition2", [490., 0.]);
        let list_i = t.index("CharacterList");
        let row_h = list_i.and_then(|li| t.index_in(li, "CharacterTemplate")).map_or(184., |i| t.nodes[i].size[1]);
        let mut out = None;
        // rows use the controller's offset of the previous frame: the controller is drawn after the panel art
        let scroll = ui.st.scroll.get(&crate::ui::id(&[SCROLL_ID])).copied().unwrap_or(0.);
        let selected = self.selected;
        walk(ui, t, [0., 0.], HIDDEN_SELECT, |ui, i, n| match n.name.as_str() {
            "ScrollBar" => {
                if let Some(li) = list_i {
                    let view = tree::rect(ui, &t.nodes[li], [0., 0.]);
                    let bar = tree::rect(ui, n, [0., 0.]);
                    let content = ui.px(row_h) * rows.len() as f32;
                    ui.scroll(SCROLL_ID, &scroll_parts(n), view, content, bar);
                }
                true
            }
            "CharacterList" => {
                let view = tree::rect(ui, n, [0., 0.]);
                let row_px = ui.px(row_h);
                let max_scroll = (row_px * rows.len() as f32 - view.h).max(0.);
                let scroll_key = crate::ui::id(&[SCROLL_ID]);
                let mut scroll = scroll.clamp(0., max_scroll);
                if std::mem::take(&mut self.scroll_to_selected)
                    && let Some(sel) = self.selected
                {
                    let top = row_px * sel as f32;
                    let bot = top + row_px;
                    if top < scroll {
                        scroll = top;
                    } else if bot > scroll + view.h {
                        scroll = bot - view.h;
                    }
                    scroll = scroll.clamp(0., max_scroll);
                }
                ui.st.scroll.insert(scroll_key, scroll);
                ui.push_clip(view);
                for (r, row) in rows.iter().enumerate() {
                    let dy = row_h * r as f32 - scroll / ui.scale;
                    if (dy + row_h) * ui.scale < 0. || dy * ui.scale > view.h {
                        continue;
                    }
                    let off = [0., dy];
                    let row_rect = Rect::new(view.x, view.y + dy * ui.scale, view.w, ui.px(row_h));
                    let resp = ui.interact(crate::ui::id(&["frontend/select/row", &r.to_string()]), row_rect, !busy);
                    if resp.clicked {
                        if self.selected != Some(r) {
                            selection_sound(ui, t);
                        }
                        self.selected = Some(r);
                        self.record_selection(rows);
                        out = Some(SelectEvent::Select(r));
                    }
                    draw_row(ui, t, i, off, row, name_color, dead_tint, no_title_name, no_title_level, shift2);
                    if selected == Some(r) {
                        if let Some(si) = t.index_in(i, "Selection") {
                            tree::draw_static(ui, &t.nodes[si], off);
                        }
                    }
                }
                ui.pop_clip();
                true
            }
            "CreateCharacter" => {
                let enabled = !busy && (self.roster == RosterTab::Online || (self.tcpip.is_some() && self.tcpip_create));
                if tree::button(ui, "frontend/select", n, [0., 0.], enabled) {
                    out = Some(SelectEvent::Create);
                }
                true
            }
            "DeleteCharacter" => {
                if tree::button(ui, "frontend/select", n, [0., 0.], !busy && (self.roster == RosterTab::Online || self.tcpip.is_some()) && selected.is_some()) {
                    out = selected.map(SelectEvent::Delete);
                }
                true
            }
            "ConvertCharacter" => {
                let convertible = if self.tcpip.is_some() {
                    selected.and_then(|s| self.tcpip_convertible.get(s)).copied().unwrap_or(false)
                } else {
                    self.roster == RosterTab::Online && selected.and_then(|s| rows.get(s)).is_some_and(|r| !r.expansion)
                };
                if tree::button(ui, "frontend/select", n, [0., 0.], !busy && convertible) {
                    out = selected.map(SelectEvent::Convert);
                }
                true
            }
            "Tabs" => {
                // tcpip-ui: the Online tab is disabled (its `disabledFrames` entry) unless the host enables it
                let enabled = if let Some(tcpip) = self.tcpip { [tcpip.online && !busy, !busy] } else { [!busy; 2] };
                if let Some(index) = tree::tabs(ui, "frontend/select", n, [0., 0.], self.roster as usize, &enabled)
                    && let Some(&tab) = [RosterTab::Online, RosterTab::Offline].get(index)
                    && tab != self.roster
                {
                    out = Some(SelectEvent::Roster(tab));
                }
                true
            }
            _ => false,
        });
        out
    }

    fn draw_menu(&mut self, ui: &mut Ui<'_>, t: &Tree, rows: &[CharacterRow], busy: bool) -> Option<SelectEvent> {
        let mut out = None;
        let sel = self.selected.filter(|&s| s < rows.len());
        let tcpip = self.tcpip;
        let online = self.roster == RosterTab::Online || tcpip.is_some();
        let alive = sel.is_some_and(|i| !rows[i].dead);
        walk(ui, t, [0., 0.], HIDDEN_MENU, |ui, _, n| match n.name.as_str() {
            "QuickPlayButton" if tcpip.is_some() => {
                // tcpip-ui: private Play or public Host, the party icon left of it
                let mode = tcpip.unwrap_or_default();
                if tree::button(ui, "frontend/menu", &super::tcpip::with_text(n, mode.left_key()), [0., 0.], !busy && alive) {
                    out = sel.map(SelectEvent::Play);
                }
                if super::tcpip::draw_toggle(ui, n, mode.public, !busy) {
                    out = Some(SelectEvent::SetPublic(!mode.public));
                }
                true
            }
            "QuickPlayButton" => {
                if tree::button(ui, "frontend/menu", n, [0., 0.], !busy && online && alive) {
                    out = sel.map(SelectEvent::Play);
                }
                true
            }
            "OnlinePlaySettingsButton" if !online => true,
            "OnlinePlaySettingsButton" => {
                // The child anchor (0.5, 1.0) is a fraction of the parent button's rect (retail capture 01: the cog
                // sits centred under Play), not of the screen.
                // UNRESOLVED: the Game Creation settings window is not built; the cog shows its disabled frame
                if let (Some(parent), Some(sheet)) = (n.parent.map(|p| &t.nodes[p]), n.str("filename")) {
                    let pr = tree::rect(ui, parent, [0., 0.]);
                    let rect = crate::jsonc::xy_of(n.fields.get("rect"));
                    let own = [n.anchor[0] - parent.anchor[0], n.anchor[1] - parent.anchor[1]];
                    let at = [pr.x + own[0] * pr.w + ui.px(rect[0]), pr.y + own[1] * pr.h + ui.px(rect[1])];
                    // tcpip-ui: in the TCP/IP mode the cog opens the game creation settings
                    if ui.button("frontend/menu/OnlinePlaySettingsButton", sheet, n.frames(), at, "", &n.style("style"), tcpip.is_some() && !busy, false, None).clicked {
                        out = Some(SelectEvent::GameSettings);
                    }
                }
                true
            }
            "Divider" | "SecondaryContextButton" if !online => true,
            "SecondaryContextButton" if tcpip.is_some() => {
                if tree::button(ui, "frontend/menu", &super::tcpip::with_text(n, super::tcpip::JOIN_KEY), [0., 0.], !busy && alive) {
                    out = sel.map(SelectEvent::Join);
                }
                true
            }
            "SecondaryContextButton" => {
                let mut n = n.clone();
                if n.str("textString").is_none() {
                    if let Value::Object(m) = &mut n.fields {
                        m.insert("textString".into(), Value::String("@LobbyButton".into()));
                    }
                }
                if tree::button(ui, "frontend/menu", &n, [0., 0.], !busy && sel.is_some()) {
                    out = sel.map(SelectEvent::Lobby);
                }
                true
            }
            _ => false,
        });
        out
    }
}

/// Queues the list's `selectionChangedSound`.
fn selection_sound(ui: &mut Ui<'_>, t: &Tree) {
    if let Some(s) = t.get("CharacterList").and_then(|n| n.str("selectionChangedSound")) {
        ui.sounds.push(s.to_string());
    }
}

/// The left panel: ribbon art, the animated logo, the four buttons and the message of the day.
fn draw_ribbon(ui: &mut Ui<'_>, t: &Tree, busy: bool, motd: &str) -> Option<SelectEvent> {
    let mut out = None;
    let motd = motd.trim();
    let hidden: &[&str] = if motd.is_empty() { HIDDEN_RIBBON } else { &[] };
    walk(ui, t, [0., 0.], hidden, |ui, _, n| {
        match (n.kind.as_str(), n.name.as_str()) {
            ("NineTileImageWidget", "MotDHeaderTile" | "MotDBodyTile") => {
                nine_tile(ui, n);
                return true;
            }
            (_, "MotDBodyText") => {
                motd_text(ui, t, n, motd);
                return true;
            }
            _ => {}
        }
        let ev = match n.name.as_str() {
            "Settings" => SelectEvent::Options,
            "Cinematics" => SelectEvent::Cinematics,
            "Credits" => SelectEvent::Credits,
            "Exit" => SelectEvent::ExitGame,
            _ => return false,
        };
        if tree::button(ui, "frontend/ribbon", n, [0., 0.], !busy) {
            out = Some(ev);
        }
        true
    });
    out
}

/// A `NineTileImageWidget`: its `backgroundColor` under the nine-tile sprite at `tileScale`.
fn nine_tile(ui: &mut Ui<'_>, n: &tree::Node) {
    let r = tree::rect(ui, n, [0., 0.]);
    if let Some(c) = n.fields.get("backgroundColor").and_then(serde_json::Value::as_array) {
        let c: Vec<f32> = c.iter().map(|v| v.as_f64().unwrap_or(0.) as f32).collect();
        if c.len() == 4 {
            ui.fill(r, [c[0], c[1], c[2], c[3]]);
        }
    }
    if let Some(f) = n.str("filename") {
        ui.nine_tile(f, r, n.num("tileScale").unwrap_or(1.));
    }
}

/// The message of the day in `MotDBodyText`, clipped to `MotDScrollView`: newlines start paragraphs, each wrapped
/// at the text box width (HYPOTHESIS: greedy word wrap; the line step is 1.2 x the font size times the style's
/// `spacing.leading`, the options window's wrap rule).
/// `ÿc` and PvPGN `|cAARRGGBB` / `|r` codes colour the text and are never drawn; a colour lasts across newlines
/// until the next code (realm-color-codes, [`crate::item_tooltip::chat_runs`]).
fn motd_text(ui: &mut Ui<'_>, t: &Tree, n: &tree::Node, text: &str) {
    let style = n.style("style");
    let r = tree::rect(ui, n, [0., 0.]);
    let leading = n.fields.get("style").and_then(|s| s.get("spacing")).and_then(|s| s.get("leading"))
        .and_then(serde_json::Value::as_f64).unwrap_or(1.) as f32;
    let rows = motd_rows(ui, text, &style, r.w);
    let view = t.get("MotDScrollView").map(|v| tree::rect(ui, v, [0., 0.]));
    if let Some(v) = view {
        ui.push_clip(v);
    }
    let line_h = ui.px(style.size * crate::text::PX_PER_POINT * 1.2 * leading);
    let one = style.clone().align(crate::text::HAlign::Left, crate::text::VAlign::Center);
    for (k, row) in rows.iter().enumerate() {
        let width = row_width(ui, row, &one);
        let mut x = match style.h {
            crate::text::HAlign::Center => r.x + (r.w - width) / 2.,
            crate::text::HAlign::Right => r.x + r.w - width,
            crate::text::HAlign::Left => r.x,
        };
        let y = r.y + line_h * k as f32;
        for (part, color) in row {
            let s = one.clone().color(*color);
            let w = ui.text_width(part, &s);
            ui.text(part, &s, Rect::new(x, y, w + ui.px(4.), line_h));
            x += w;
        }
    }
    if view.is_some() {
        ui.pop_clip();
    }
}

/// The wrapped coloured rows of a message of the day: one or more rows per paragraph, an empty row for an empty one.
pub(super) fn motd_rows(ui: &Ui<'_>, text: &str, style: &crate::text::Style, width: f32) -> Vec<super::chat::Row> {
    let all = if text.contains('\u{ff}') || text.contains('|') {
        let look = crate::item_tooltip::Look::from_assets(ui.assets);
        crate::item_tooltip::chat_runs(text, style.color, &look, &mut Vec::new())
    } else {
        vec![(text.to_string(), style.color)]
    };
    let mut paras: Vec<super::chat::Row> = vec![Vec::new()];
    for (run, color) in all {
        for (i, part) in run.split('\n').enumerate() {
            if i > 0 {
                paras.push(Vec::new());
            }
            let part = part.trim_end_matches('\r');
            if !part.is_empty() {
                paras.last_mut().expect("one paragraph").push((part.to_string(), color));
            }
        }
    }
    paras.iter().flat_map(|p| super::chat::wrap(ui, p, style, width)).collect()
}

/// The drawn width of a row without its trailing spaces.
fn row_width(ui: &Ui<'_>, row: &[(String, [f32; 4])], style: &crate::text::Style) -> f32 {
    let n = row.len();
    row.iter().enumerate().map(|(i, (t, _))| ui.text_width(if i + 1 == n { t.trim_end() } else { t }, style)).sum()
}

#[allow(clippy::too_many_arguments)]
fn draw_row(ui: &mut Ui<'_>, t: &Tree, list: usize, off: [f32; 2], row: &CharacterRow, hardcore_color: Option<[f32; 4]>, dead_tint: [f32; 4], no_title_name: [f32; 2], no_title_level: [f32; 2], shift2: [f32; 2]) {
    let Some(tpl) = t.index_in(list, "CharacterTemplate") else { return };
    let base = t.nodes[tpl].at;
    for i in tpl + 1..t.nodes.len() {
        let n = &t.nodes[i];
        if n.depth <= t.nodes[tpl].depth {
            break;
        }
        if n.kind == "FocusableWidget" {
            continue;
        }
        // a position relative to the template, as the layout writes it
        let at_template = |p: [f32; 2]| [base[0] + p[0] - n.at[0] + off[0], base[1] + p[1] - n.at[1] + off[1]];
        match n.name.as_str() {
            "Background" => {
                let tint = if row.hardcore && row.dead { dead_tint } else { [1.; 4] };
                if let Some(s) = n.str("filename").and_then(|f| ui.sheet(f)) {
                    let p = tree::origin(ui, n, off);
                    let r = Rect::new(p[0], p[1], ui.px(s.frame_w as f32), ui.px(s.h as f32));
                    ui.image_in(&s, 0, r, tint);
                }
            }
            "LadderIcon" if row.ladder => {
                let o = if row.hardcore { off } else { at_template(shift2) };
                tree::draw_static(ui, n, o);
            }
            "HardcoreIcon" if row.hardcore => tree::draw_static(ui, n, off),
            "ClassicIcon" if !row.expansion => tree::draw_static(ui, n, off),
            "ExpansionIcon" if row.expansion => tree::draw_static(ui, n, off),
            "Title" => {
                if let Some(title) = &row.title {
                    let text = super::title_text(ui.assets, title);
                    let mut style = n.style("style");
                    // HYPOTHESIS (retail capture 01): a hardcore title takes `hardcoreCharacterNameColor` too
                    if let (true, Some(c)) = (row.hardcore, hardcore_color) {
                        style.color = c;
                    }
                    let r = tree::rect(ui, n, off);
                    ui.text(&text, &style, r);
                }
            }
            "Name" => {
                let o = if row.title.is_some() { off } else { at_template(no_title_name) };
                let mut style = fitting_style(ui, n, &row.name);
                if row.hardcore {
                    if let Some(c) = hardcore_color {
                        style.color = c;
                    }
                }
                let r = tree::rect(ui, n, o);
                ui.text(&row.name, &style, r);
            }
            "Level&Class" => {
                let o = if row.title.is_some() { off } else { at_template(no_title_level) };
                let text = level_class(ui.assets, row.level, row.class);
                tree::label(ui, n, o, &text);
            }
            _ => {}
        }
    }
}

#[cfg(all(test, feature = "gpu"))]
mod realm_colors_gpu;

#[cfg(test)]
pub(crate) mod tests {
    use super::super::testing::{click, dump, frames, idle, installed};
    use super::*;
    use crate::ui::UiState;

    pub(super) const SYNTHETIC_MOTD: &str = concat!(
        "|c00FF0000Welcome |c00FF9933to |c0000CCFFthe |c00FF66FFMoonlit Market ",
        "|c0000CC00Preview |c009999FFBuild 3.14.2.6.5-TEST |c00FFFFFF\n\n",
        "There are 6 players taking part in 2 games in the Moonlit Market area. ",
        "Across all realms, 9 players share 3 games and 12 open chat channels.",
    );

    pub(crate) fn rows() -> Vec<CharacterRow> {
        vec![
            CharacterRow { name: "Vexamara".into(), class: 1, level: 24, expansion: true, title: super::super::title_key(1, true, false, 15).map(str::to_string), ..Default::default() },
            CharacterRow { name: "Orvalin".into(), class: 3, level: 61, expansion: true, ladder: true, hardcore: true, title: super::super::title_key(3, true, true, 10).map(str::to_string), ..Default::default() },
            CharacterRow { name: "Kestrel-Dawn".into(), class: 0, level: 1, ..Default::default() },
            CharacterRow { name: "Thornwick".into(), class: 4, level: 12, hardcore: true, dead: true, expansion: true, ..Default::default() },
        ]
    }

    /// Installed files (skipped without them): the screen draws, a click on the third row selects it, Convert asks
    /// first, Delete needs its hold, Lobby and Play return the selection. Writes `select.png` and `select-delete.png`.
    #[test]
    fn installed_character_select_draws_and_clicks() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let rows = rows();
        let (w, h) = (1920, 1080);
        let mut st = UiState::default();
        let mut screen = CharacterSelect::default();
        // locate the third row and the buttons from the tree
        let scale = h as f32 / 2160.;
        let list = l.select.get("CharacterList").unwrap();
        let p = |n: &tree::Node, dy: f32, size: [f32; 2]| [n.anchor[0] * w as f32 + (n.at[0] + size[0] * 0.5) * scale, n.anchor[1] * h as f32 + (n.at[1] + dy + size[1] * 0.5) * scale];
        let third = p(list, 184. * 2., [612., 184.]);
        let mut events = Vec::new();
        let mut sounds = Vec::new();
        let mut run = |screen: &mut CharacterSelect, st: &mut UiState, inputs: &[crate::ui::Input], keys: &[TextKey], fonts: &mut crate::text::Fonts| {
            frames(&assets, fonts, st, inputs, w, h, |ui, f| {
                if let Some(e) = screen.draw(ui, &l, &rows, false, if f == 0 { keys } else { &[] }) {
                    events.push(e);
                }
                sounds.append(&mut ui.sounds.clone());
            })
        };
        run(&mut screen, &mut st, &click(third), &[], &mut fonts);
        assert_eq!(screen.selected, Some(2));
        // the ribbon's Credits and Options buttons (left edge, anchor 0)
        let ribbon_at = |name: &str| {
            let n = l.ribbon.get(name).unwrap();
            let s = assets.sheet(n.str("filename").unwrap()).unwrap().size();
            p(n, 0., s)
        };
        run(&mut screen, &mut st, &click(ribbon_at("Credits")), &[], &mut fonts);
        run(&mut screen, &mut st, &click(ribbon_at("Settings")), &[], &mut fonts);
        let sheet = |name: &str| assets.sheet(l.select.get(name).unwrap().str("filename").unwrap()).unwrap().size();
        let convert = l.select.get("ConvertCharacter").unwrap();
        run(&mut screen, &mut st, &click(p(convert, 0., sheet("ConvertCharacter"))), &[], &mut fonts);
        assert!(screen.modal_open(), "convert asks first");
        run(&mut screen, &mut st, &[idle()], &[TextKey::Escape], &mut fonts);
        assert!(!screen.modal_open());
        let delete = l.select.get("DeleteCharacter").unwrap();
        run(&mut screen, &mut st, &click(p(delete, 0., sheet("DeleteCharacter"))), &[], &mut fonts);
        assert!(screen.modal_open(), "delete asks first");
        let list_out = run(&mut screen, &mut st, &[idle()], &[], &mut fonts);
        let delete_png = dump("select-delete.png", &list_out, &fonts, w, h);
        // Releasing Confirm before 5.0 s resets without deleting; holding Confirm for 5.0 s fires Delete.
        let confirm = l.delete.get("Confirm").unwrap();
        let csize = assets.sheet(confirm.str("filename").unwrap()).unwrap().size();
        let at = p(confirm, 0., csize);
        let mut short_hold = vec![crate::ui::Input { cursor: at, down: true, pressed: true, dt: 0.1, ..Default::default() }];
        short_hold.extend((0..15).map(|_| crate::ui::Input { cursor: at, down: true, dt: 0.1, ..Default::default() }));
        short_hold.push(crate::ui::Input { cursor: at, released: true, dt: 0.1, ..Default::default() });
        run(&mut screen, &mut st, &short_hold, &[], &mut fonts);
        assert!(screen.modal_open(), "releasing before 5 s cancels the countdown and keeps the modal open");
        let mut hold = vec![crate::ui::Input { cursor: at, down: true, pressed: true, dt: 0.1, ..Default::default() }];
        hold.extend((0..50).map(|_| crate::ui::Input { cursor: at, down: true, dt: 0.1, ..Default::default() }));
        run(&mut screen, &mut st, &hold, &[], &mut fonts);
        run(&mut screen, &mut st, &[crate::ui::Input { cursor: at, released: true, dt: 0.1, ..Default::default() }], &[], &mut fonts);
        // SOURCE onlinePlayButtonPosition: Play left of the divider and Lobby, the cog moved with it
        let (play, cog, divider) = (l.menu.get("QuickPlayButton").unwrap(), l.menu.get("OnlinePlaySettingsButton").unwrap(), l.menu.get("Divider").unwrap());
        assert_eq!(play.at, [-624., 1865.]);
        assert_eq!(cog.at, [-624. - 47., 1865. + 8.]);
        let psize = assets.sheet(play.str("filename").unwrap()).unwrap().size();
        assert!(play.at[0] + psize[0] as f32 <= divider.at[0] + 20., "Play ends at the divider");
        let lobby = l.menu.get("SecondaryContextButton").unwrap();
        let lsize = assets.sheet(lobby.str("filename").unwrap()).unwrap().size();
        let list_out = run(&mut screen, &mut st, &click(p(lobby, 0., lsize)), &[], &mut fonts);
        let png = dump("select.png", &list_out, &fonts, w, h);
        // the realm's message of the day shows the ribbon's MotD section (select-motd.png)
        screen.motd = "Welcome to the realm.
Ladder season rules are posted in the channel Diablo II.

This is a longer test line that wraps at the width of the message of the day text box.".into();
        let motd_out = run(&mut screen, &mut st, &[idle()], &[], &mut fonts);
        dump("select-motd.png", &motd_out, &fonts, w, h);
        // The PvPGN welcome and player counts render in colour without showing the codes.
        screen.motd = SYNTHETIC_MOTD.into();
        let motd_out = run(&mut screen, &mut st, &[idle()], &[], &mut fonts);
        let pvpgn_png = dump("select-motd-pvpgn.png", &motd_out, &fonts, w, h);
        let mut checked = false;
        frames(&assets, &mut fonts, &mut UiState::default(), &[idle()], w, h, |ui, _| {
            let style = crate::text::Style::new(crate::assets::Face::Formal, 30., [1.; 4]);
            let rows = motd_rows(ui, SYNTHETIC_MOTD, &style, ui.px(800.));
            let flat: Vec<&(String, [f32; 4])> = rows.iter().flatten().collect();
            assert!(flat.iter().all(|(t, _)| !t.contains('|')), "codes never show: {rows:?} ({})", pvpgn_png.display());
            assert_eq!(flat[0], &("Welcome ".to_string(), [1., 0., 0., 1.]));
            assert!(flat.iter().any(|(t, c)| t.starts_with("There") && *c == [1.; 4]), "the white code lasts across the newline: {rows:?}");
            assert!(rows.iter().any(Vec::is_empty), "the blank paragraph stays a blank row: {rows:?}");
            let rows = motd_rows(ui, "ÿc;first\r\nÿcUsecond|r", &style, ui.px(800.));
            let purple = [174. / 255., 0., 1., 1.];
            assert_eq!(rows, vec![vec![("first".to_string(), purple)], vec![("second".to_string(), purple)]]);
            checked = true;
        });
        assert!(checked);
        assert_eq!(events, vec![SelectEvent::Select(2), SelectEvent::Credits, SelectEvent::Options, SelectEvent::Delete(2), SelectEvent::Lobby(2)], "frames: {} {}", png.display(), delete_png.display());
        assert_eq!(sounds.first().map(String::as_str), Some("cursor_movement_hd"), "selection change sound: {sounds:?}");
        assert_eq!(assets.text("@MatriarchPlayerTitle").replace("%s", "").trim(), super::super::title_text(&assets, "@MatriarchPlayerTitle"));
        assert!(assets.missing.borrow().iter().all(|m| !m.contains("sprite")), "missing sprites: {:?}", assets.missing.borrow());
    }

    #[test]
    fn keynav_up_down_enter_and_modal_esc() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let rows = vec![
            CharacterRow { name: "Alpha".into(), class: 1, level: 10, expansion: true, ..Default::default() },
            CharacterRow { name: "Bravo".into(), class: 3, level: 25, expansion: true, ..Default::default() },
            CharacterRow { name: "DeadHC".into(), class: 4, level: 50, expansion: true, hardcore: true, dead: true, ..Default::default() },
        ];
        let mut screen = CharacterSelect::default();
        let mut st = UiState::default();
        let mut step = |screen: &mut CharacterSelect, keys: &[TextKey]| {
            let mut got = None;
            frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, f| {
                if f == 0 {
                    got = screen.draw(ui, &l, &rows, false, keys);
                }
            });
            got
        };
        assert_eq!(step(&mut screen, &[]), None);
        assert_eq!(screen.selected, Some(0));
        // Down emits immediate Select(1) so 3D hero stage updates on the same frame.
        assert_eq!(step(&mut screen, &[TextKey::Down]), Some(SelectEvent::Select(1)));
        assert_eq!(screen.selected, Some(1));
        // Enter emits EnterPlay(1) for living Online character.
        assert_eq!(step(&mut screen, &[TextKey::Enter]), Some(SelectEvent::EnterPlay(1)));
        // Up returns to Select(0).
        assert_eq!(step(&mut screen, &[TextKey::Up]), Some(SelectEvent::Select(0)));
        assert_eq!(screen.selected, Some(0));
        // Message modal dismisses cleanly on Esc or Enter without emitting Exit or Play.
        screen.show_message("Server notice");
        assert!(screen.modal_open());
        assert_eq!(step(&mut screen, &[TextKey::Escape]), None);
        assert!(!screen.modal_open());
        screen.show_message("Server notice 2");
        assert_eq!(step(&mut screen, &[TextKey::Enter]), None);
        assert!(!screen.modal_open());
        // Dead hardcore hero cannot launch on Enter.
        screen.selected = Some(2);
        assert_eq!(step(&mut screen, &[TextKey::Enter]), None);
        // Esc with no modal emits Exit.
        assert_eq!(step(&mut screen, &[TextKey::Escape]), Some(SelectEvent::Exit));
    }

    #[test]
    fn selection_persists_across_reorders_deletes_new_heroes_and_roster_tabs() {
        let row = |name: &str| CharacterRow { name: name.into(), class: 1, level: 10, expansion: true, ..Default::default() };
        let mut screen = CharacterSelect::default();
        let initial = vec![row("Alpha"), row("Bravo"), row("Charlie")];

        screen.reconcile_selection(&initial);
        assert_eq!((screen.selected, screen.selected_name()), (Some(0), Some("Alpha")));

        // Select Charlie by name.
        assert!(screen.select_by_name("charlie", &initial));
        assert_eq!((screen.selected, screen.selected_name()), (Some(2), Some("Charlie")));

        // Server reorders roster after playing Charlie (moves Charlie to index 0).
        let reordered = vec![row("Charlie"), row("Alpha"), row("Bravo")];
        screen.reconcile_selection(&reordered);
        assert_eq!((screen.selected, screen.selected_name()), (Some(0), Some("Charlie")));

        // Select Bravo at index 2, then delete Alpha above it -> Bravo shifts to index 1 and stays selected.
        assert!(screen.select_by_name("Bravo", &reordered));
        let alpha_deleted = vec![row("Charlie"), row("Bravo")];
        screen.reconcile_selection(&alpha_deleted);
        assert_eq!((screen.selected, screen.selected_name()), (Some(1), Some("Bravo")));

        // Delete Bravo itself (the last row) -> clamps cleanly to index 0 instead of panicking or losing selection.
        let bravo_deleted = vec![row("Charlie")];
        screen.reconcile_selection(&bravo_deleted);
        assert_eq!((screen.selected, screen.selected_name()), (Some(0), Some("Charlie")));

        // Brand-new character created at slot 0: host keeps selected = Some(0) and reconcile honors the new hero.
        let with_new = vec![row("NewHero"), row("Charlie")];
        screen.reconcile_selection(&with_new);
        assert_eq!((screen.selected, screen.selected_name()), (Some(0), Some("NewHero")));

        // Separate selection persists across Online <-> Offline tab switches even if Online reorders while away.
        let offline = vec![row("LocalOne"), row("LocalTwo")];
        screen.set_roster(RosterTab::Offline);
        screen.reconcile_selection(&offline);
        assert!(screen.select_by_name("LocalTwo", &offline));
        assert_eq!((screen.selected, screen.selected_name()), (Some(1), Some("LocalTwo")));

        screen.set_roster(RosterTab::Online);
        let online_reordered = vec![row("Charlie"), row("NewHero")];
        screen.reconcile_selection(&online_reordered);
        assert_eq!((screen.selected, screen.selected_name()), (Some(1), Some("NewHero")));

        screen.set_roster(RosterTab::Offline);
        screen.reconcile_selection(&offline);
        assert_eq!((screen.selected, screen.selected_name()), (Some(1), Some("LocalTwo")));
    }

    #[test]
    fn tcpip_online_tab_is_off_by_default() {
        assert!(!super::super::tcpip::TcpipMode::default().online);
    }

    /// Installed files: a click on the Online tab in the TCP/IP mode emits the roster switch only when the mode
    /// enables it and the screen is not busy.
    #[test]
    fn installed_tcpip_online_tab_follows_mode_and_busy() {
        use super::super::tcpip::TcpipMode;
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let rows = rows();
        let (w, h) = (1920, 1080);
        let scale = h as f32 / 2160.;
        let tabs = l.select.get("Tabs").unwrap();
        let tab = crate::jsonc::xy_of(tabs.fields.get("tabSize"));
        let online = [tabs.anchor[0] * w as f32 + (tabs.at[0] + tab[0] * 0.5) * scale, tabs.anchor[1] * h as f32 + (tabs.at[1] + tab[1] * 0.5) * scale];
        let mut click_online = |mode: TcpipMode, busy: bool| {
            let mut st = UiState::default();
            let mut screen = CharacterSelect { tcpip: Some(mode), ..Default::default() };
            screen.set_roster(RosterTab::Offline);
            let mut events = Vec::new();
            frames(&assets, &mut fonts, &mut st, &click(online), w, h, |ui, _| events.extend(screen.draw(ui, &l, &rows, busy, &[])));
            events
        };
        assert!(!click_online(TcpipMode::default(), false).contains(&SelectEvent::Roster(RosterTab::Online)), "disabled by default");
        assert!(click_online(TcpipMode { online: true, ..Default::default() }, false).contains(&SelectEvent::Roster(RosterTab::Online)), "enabled by the host");
        assert!(!click_online(TcpipMode { online: true, ..Default::default() }, true).contains(&SelectEvent::Roster(RosterTab::Online)), "busy disables it");
    }
}
