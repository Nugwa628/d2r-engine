//! The lobby without its 3D captures: `lobbybackgroundpanelhd.json` (background, the Create Game / Join Game /
//! Ladder tabs, Exit Lobby, the character's name and level), `creategamepanelhd.json` and `joingamepanelhd.json`, and
//! the chat on the left ([`super::chat`]), the friends list ([`super::friends`]) and the Ladder tab ([`super::ladder`]).
//!
//! SOURCE (installed layouts): field lengths (`maxStringLength` 15 / 15 / 31 and 15 / 15 / 15), the difficulty buttons
//! (`CreateGame_DifficultyBTN`) with the `DifficultySelector` image, `MaxPlayersInput` 1..8 and
//! `MaxLevelDifferenceInput` 0..99 with their `scrollUpButton` / `scrollDownButton` fields, the
//! `CharacterDifferenceToggle`; the games list template (`JoinGame_Slats`, GameName, PlayerCount), the
//! `JoinGameSelector` border, the Settings / Players tabs, ElapsedTime, LevelRange, Description and the player list
//! entries; JoinButton and Refresh. MCP_CREATEGAME's level difference 0xff means unrestricted (BNETDocs, public
//! documentation; `mcp_client.rs`).
//!
//! HYPOTHESIS: a click on a game selects it, fills the name field and asks the host for its details; a click on the
//! selected game joins it (`itemSelectionMessage` JoinGame:JoinGame). The search field filters the list here
//! (case-insensitive substring). Switching to Join Game asks for a fresh list.
//! HYPOTHESIS: the level range reads "low - high" and the elapsed time H:MM:SS (no installed format).
//! HYPOTHESIS: the selector border is 2 layout units wide.
//! HYPOTHESIS: Escape leaves the lobby.
//!
//! Lane lobby (reference captures 08 to 17):
//! - The ChatGem (`Lobby\Final\ChatGem`, untoggled 0, toggled 1, `sound` `cursor_lobby_gem_hd`) toggles and puts
//!   `@Gem Activated` / `@Gem Deactivated` into the chat history ([`ChatLine::Gem`]). The Perfect Gem
//!   (`@Perfect Gem Activated`) and the gem's purpose (`@ChatGemMode`, `@OptionsMenuChatGemModeDescription`
//!   "Working as intended.") are UNRESOLVED.
//! - The channel members, their names and the right-click menu: [`members`].
//! - Join Game: the DifficultyDropdown (`difficultyLabels`, `JoinGame:FilterDifficulty`) is drawn with the ladder's
//!   dropdown art (HYPOTHESIS, the layout names none) and starts at the highest difficulty the character may enter
//!   (HYPOTHESIS, reference capture 08). It goes to MCP_GAMELIST's filter word; realmd ignores it and lists no
//!   difficulty, so the realm's game list is not filtered by it. The Settings tab shows `@LevelRestrictionAny` for an
//!   unrestricted game and `@LevelRestrictionRange` "%d to %d" otherwise, and the item spacing
//!   `@ItemDropSpacingLegacyHD` "Legacy" (HYPOTHESIS: every 1.14d game drops items the legacy way).
//! - Create Game: the Friends List Joining, Item Spacing and Terrorized check boxes are drawn and toggle; they are
//!   presentation only (MCP_CREATEGAME has no field for them). Their retail defaults are UNRESOLVED; they start
//!   checked as in reference capture 15.
//! - UNRESOLVED (hidden): the games list's DesecratedIndicator and PingIndicator and the DesecratedCheckbox (the
//!   1.14d game list carries no terror zone or latency data).

pub mod capture; // lobby: the 3D capture views and their images (ref 08)
pub mod members;

pub use super::RegionOption;
use super::chat::{channel_command, command_words, Chat, ChatAction, ChatLine, ChatView};
use members::{LobbyMember, MemberAction, Members};
use super::friends::{Friends, FriendsAction, FriendsView};
use super::ladder::{Ladder, LadderAction, LadderChoice, LadderView};
use super::modal::Modal;
use super::text_input::{TextEvent, TextInput, TextKey};
use super::tree::{self, Node, Tree};
use super::{draw_outline, fitting_style, hms, input_style, level_class, region_dropdown, region_dropdown_id, scroll_parts, selected_region_preference, update_region_list, walk, CharacterRow, Layouts};
use crate::assets::Face;
use crate::draw::Rect;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{id, NumberParts, Ui};
use serde_json::Value;

pub const FILE: &str = "lobbybackgroundpanelhd.json";
pub const CREATE_FILE: &str = "creategamepanelhd.json";
pub const JOIN_FILE: &str = "joingamepanelhd.json";

const HIDDEN_LOBBY: &[&str] = &[
    "FlatBackground", "MainCaptureCamera", "MainCharacterCapture", "MainFigurine", "CharacterCapture1", "CharacterCapture2", "CharacterCapture3",
    "CharacterCapture4", "CharacterCapture5", "CharacterCapture6", "CharacterCapture7", "CharacterCapture8", "Figurine1", "Figurine2", "Figurine3",
    "Figurine4", "Figurine5", "Figurine6", "Figurine7", "Figurine8", "NameTemplate", "MutedTemplate", "ClickAreaTemplate",
];
/// drawn by [`members::Members::draw`]
const MEMBER_ARROWS: [&str; 4] = ["LargeLeftArrow", "SmallLeftArrow", "LargeRightArrow", "SmallRightArrow"];
const CREATE_OPTIONS: [&str; 2] = ["AllowBnetFriendsJoinCheckbox", "ItemSpacingCheckbox"];
const HIDDEN_CREATE: &[&str] = &[];
const HIDDEN_CREATE_NO_TERROR_ZONES: &[&str] = &["DesecratedZonesCheckbox"];
const HIDDEN_JOIN: &[&str] = &["GameListRedirector", "DesecratedCheckbox", "PlayerListScrollBar"];
const GAMES_SCROLL: &str = "frontend/join/games";
const PLAYERS_SCROLL: &str = "frontend/join/players";
const CREATE_REGION_SCOPE: &str = "frontend/create-game";

pub const TAB_CREATE: usize = 0;
pub const TAB_JOIN: usize = 1;
pub const TAB_LADDER: usize = 2;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameRow {
    pub name: String,
    pub players: u8,
    pub region_label: String,
    pub ping_ms: Option<u16>,
    pub player_hosted: bool,
    pub host_name: String,
}

impl GameRow {
    pub fn community_badge(&self) -> Option<String> {
        self.player_hosted.then(|| {
            let host = if !self.host_name.is_empty() {
                self.host_name.as_str()
            } else if !self.region_label.is_empty() {
                self.region_label.as_str()
            } else {
                "Host"
            };
            format!("[Community: {host}]")
        })
    }

    pub fn display_title(&self) -> String {
        match self.community_badge() {
            Some(badge) => format!("{} {badge}", self.name),
            None => self.name.clone(),
        }
    }

    pub fn ping_color(ms: u16) -> [f32; 4] {
        if ms < 80 {
            [0.35, 0.85, 0.42, 1.0]
        } else if ms <= 180 {
            [0.95, 0.82, 0.28, 1.0]
        } else {
            [0.92, 0.32, 0.28, 1.0]
        }
    }

    pub fn format_ping(ms: Option<u16>) -> Option<String> {
        ms.map(|v| format!("{v} ms"))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameDetailsRow {
    pub name: String,
    pub elapsed_s: u32,
    pub level_range: Option<(u8, u8)>,
    pub description: String,
    /// name, MCP class, level
    pub players: Vec<(String, u8, u8)>,
}

/// What the host shows this frame.
pub struct LobbyFrame<'a> {
    pub character: &'a CharacterRow,
    pub games: &'a [GameRow],
    pub details: Option<&'a GameDetailsRow>,
    /// highest difficulty the character may create (0 Normal, 1 Nightmare, 2 Hell)
    pub max_difficulty: u8,
    pub busy: bool,
    pub chat: ChatView<'a>,
    pub friends: FriendsView<'a>,
    pub ladder: LadderView<'a>,
    /// the channel's other members (statstrings), in the server's order
    pub members: &'a [LobbyMember],
    /// this frame's right click, in pixels
    pub right_click: Option<[f32; 2]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewGameRequest {
    pub name: String,
    pub password: String,
    pub description: String,
    pub difficulty: u8,
    pub max_players: u8,
    /// MCP_CREATEGAME level difference; 0xff unrestricted
    pub level_difference: u8,
    pub preferred_region: Option<String>,
    pub allow_community: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LobbyEvent {
    Exit,
    Refresh,
    Details(String),
    Create(NewGameRequest),
    Join { name: String, password: String },
    /// a chat line or slash command
    Chat(String),
    JoinChannel(String),
    /// the friends list opened: read it again
    Friends,
    /// `/f a account`
    AddFriend(String),
    /// `/f r account`
    RemoveFriend(String),
    /// MCP_REQUESTLADDERDATA of the ladder from rank `start` (the host maps the choice to the MCP ladder type)
    Ladder { ladder: LadderChoice, start: u16 },
    /// a line the client adds to the history itself (the chat gem)
    Note(ChatLine),
    /// a member's rank: the overall or class ladder of its kind
    Rank { member: LobbyMember, by_class: bool },
    /// the Join Game list filter: MCP_GAMELIST difficulty (0 Normal .. 2 Hell) and search text
    Filter { difficulty: u8, search: String },
    /// lane lobby: chat commands sent in order (the own status: `friends::status_commands`)
    Commands(Vec<String>),
}

pub struct Lobby {
    pub tab: usize,
    pub game_name: TextInput,
    pub game_password: TextInput,
    pub description: TextInput,
    pub difficulty: u8,
    pub max_players: i32,
    pub limit_level: bool,
    pub level_difference: i32,
    pub join_name: TextInput,
    pub join_password: TextInput,
    pub search: TextInput,
    pub selected: Option<String>,
    pub details_tab: usize,
    /// focused field: index into the tab's field order
    pub focus: usize,
    pub message: Option<Modal>,
    pub chat: Chat,
    pub friends: Friends,
    pub ladder: Ladder,
    /// the chat gem's toggle
    pub gem: bool,
    pub members: Members,
    /// the Join Game difficulty filter; None: the character's highest
    pub filter_difficulty: Option<usize>,
    /// Create Game: Friends List Joining, Item Spacing (presentation only)
    pub create_options: [bool; 2],
    pub regions: Vec<RegionOption>,
    pub selected_region: usize,
    reset_games_scroll: bool,
    reset_players_scroll: bool,
}

impl std::fmt::Debug for Lobby {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lobby")
            .field("tab", &self.tab)
            .field("game_name", &self.game_name.text())
            .field("game_password", &self.game_password.shown())
            .field("description", &self.description.text())
            .field("difficulty", &self.difficulty)
            .field("max_players", &self.max_players)
            .field("limit_level", &self.limit_level)
            .field("level_difference", &self.level_difference)
            .field("join_name", &self.join_name.text())
            .field("join_password", &self.join_password.shown())
            .field("search", &self.search.text())
            .field("selected", &self.selected)
            .field("details_tab", &self.details_tab)
            .field("focus", &self.focus)
            .field("message", &self.message)
            .field("gem", &self.gem)
            .field("filter_difficulty", &self.filter_difficulty)
            .field("create_options", &self.create_options)
            .field("regions", &self.regions)
            .field("selected_region", &self.selected_region)
            .finish_non_exhaustive()
    }
}

/// The online game settings page's values (clientui `d2r_options::online`: the installed
/// `onlinegameoptionspanelhd.json` rows under `@GameCreationHD`), which seed the Create Game tab when the lobby opens:
/// `online.max_players`, `online.level_difference`, `online.max_level_difference`. A missing store or value keeps the
/// tab's own start (8 players, no level limit, 0).
pub fn online_create_settings() -> (i32, bool, i32) {
    let Some(s) = d2r_options::global().and_then(|s| s.read().ok().map(|s| [s.get("online.max_players"), s.get("online.level_difference"), s.get("online.max_level_difference")])) else {
        return (8, false, 0);
    };
    let players = s[0].as_i64().map_or(8, |v| v.clamp(1, 8) as i32);
    let limit = s[1].as_bool().unwrap_or(false);
    let diff = s[2].as_i64().map_or(0, |v| v.clamp(0, 99) as i32);
    (players, limit, diff)
}

impl Default for Lobby {
    fn default() -> Self {
        let (max_players, limit_level, level_difference) = online_create_settings();
        Self {
            tab: TAB_JOIN,
            game_name: TextInput::new(15, false),
            game_password: TextInput::new(15, true),
            description: TextInput::new(31, false),
            difficulty: 0,
            max_players,
            limit_level,
            level_difference,
            join_name: TextInput::new(15, false),
            join_password: TextInput::new(15, true),
            search: TextInput::new(15, false),
            selected: None,
            details_tab: 0,
            focus: 0,
            message: None,
            chat: Chat::default(),
            friends: Friends::default(),
            ladder: Ladder::default(),
            gem: false,
            members: Members::default(),
            filter_difficulty: None,
            create_options: [true; 2],
            regions: Vec::new(),
            selected_region: 0,
            reset_games_scroll: false,
            reset_players_scroll: false,
        }
    }
}

const CREATE_FIELDS: [&str; 3] = ["GameNameInput", "PasswordInput", "DescriptionInput"];
const JOIN_FIELDS: [&str; 3] = ["NameInput", "PasswordInput", "SearchInput"];
/// When `D2R_REALM_KEYNAV_POLISH` is on, focus slot 2 is Difficulty
/// (`Game Name -> Password -> Difficulty -> Description/Search`) on both Create and Join tabs.
const DIFFICULTY_FOCUS: usize = 2;

impl Lobby {
    /// Opens on `tab` (Play: Create Game; Lobby: Join Game, the layout's `defaultTab` 1).
    pub fn open(tab: usize) -> Self {
        Self { tab, ..Self::default() }
    }

    pub fn show_message(&mut self, text: impl Into<String>) {
        self.message = Some(Modal::message(text));
    }

    fn focus_count() -> usize {
        if super::character_select::realm_keynav_polish_on() { 4 } else { 3 }
    }

    fn field_focus_index(i: usize) -> usize {
        if super::character_select::realm_keynav_polish_on() && i == 2 { 3 } else { i }
    }

    fn field(&mut self, tab: usize, i: usize) -> &mut TextInput {
        let idx = if super::character_select::realm_keynav_polish_on() && i == 3 { 2 } else { i };
        match (tab, idx) {
            (TAB_CREATE, 0) => &mut self.game_name,
            (TAB_CREATE, 1) => &mut self.game_password,
            (TAB_CREATE, _) => &mut self.description,
            (_, 0) => &mut self.join_name,
            (_, 1) => &mut self.join_password,
            _ => &mut self.search,
        }
    }

    pub fn set_regions(&mut self, regions: Vec<RegionOption>) {
        update_region_list(&mut self.regions, &mut self.selected_region, regions);
    }

    pub fn selected_region_preference(&self) -> (Option<String>, bool) {
        selected_region_preference(&self.regions, self.selected_region)
    }

    pub fn create_request(&self) -> Option<NewGameRequest> {
        self.create_request_for(2)
    }

    /// Builds a create-game request validated against `max_difficulty` (0 Normal .. 2 Hell).
    pub fn create_request_for(&self, max_difficulty: u8) -> Option<NewGameRequest> {
        let name = self.game_name.text().trim();
        let (preferred_region, allow_community) = self.selected_region_preference();
        (!name.is_empty()).then(|| NewGameRequest {
            name: name.into(),
            password: self.game_password.text().into(),
            description: self.description.text().into(),
            difficulty: self.difficulty.min(max_difficulty.min(2)),
            max_players: self.max_players.clamp(1, 8) as u8,
            level_difference: if self.limit_level { self.level_difference.clamp(0, 99) as u8 } else { 0xff },
            preferred_region,
            allow_community,
        })
    }

    fn join_request(&self) -> Option<LobbyEvent> {
        let name = self.join_name.text().trim();
        (!name.is_empty()).then(|| LobbyEvent::Join { name: name.into(), password: self.join_password.text().into() })
    }

    fn clear_selection_for_filter(&mut self) {
        if let Some(prev) = self.selected.take() {
            if self.join_name.text().trim().eq_ignore_ascii_case(&prev) {
                self.join_name.clear();
                self.join_password.clear();
            }
        }
        self.reset_games_scroll = true;
        self.reset_players_scroll = true;
    }

    fn effective_filter_difficulty(&self, max_difficulty: u8) -> usize {
        let max_d = usize::from(max_difficulty.min(2));
        self.filter_difficulty.unwrap_or(max_d).min(max_d)
    }

    /// The games the search field lets through.
    pub fn shown_games<'g>(&self, games: &'g [GameRow]) -> Vec<&'g GameRow> {
        let q = self.search.text().trim().to_lowercase();
        games.iter().filter(|g| q.is_empty() || g.name.to_lowercase().contains(&q)).collect()
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, l: &Layouts, f: &LobbyFrame<'_>, keys: &[TextKey]) -> Option<LobbyEvent> {
        self.draw_with_zone_choice(ui, l, f, keys, None)
    }

    /// Hides the Terrorized Zones checkbox when `zones` is `None`; a bound preference survives locked difficulties.
    pub fn draw_with_zone_choice(
        &mut self, ui: &mut Ui<'_>, l: &Layouts, f: &LobbyFrame<'_>, keys: &[TextKey],
        zones: Option<([bool; 3], &mut bool)>,
    ) -> Option<LobbyEvent> {
        let enter = keys.contains(&TextKey::Enter);
        let escape = keys.contains(&TextKey::Escape);
        let mut out = None;
        let region_did = region_dropdown_id(CREATE_REGION_SCOPE);
        if (self.tab != TAB_CREATE || self.regions.is_empty() || f.busy) && ui.st.open_dropdown == Some(region_did) {
            ui.st.open_dropdown = None;
            ui.st.scroll.remove(&region_did);
        }
        let over_menu = self.members.menu_rect(ui, &l.context_menu).is_some_and(|r| r.contains(ui.input.cursor));
        let blocked = self.message.is_some() || over_menu || self.friends.covers(ui, &l.friends, &l.context_menu, ui.input.cursor);
        let region_open = !blocked
            && !ui.pointer_blocked()
            && self.tab == TAB_CREATE
            && !self.regions.is_empty()
            && !f.busy
            && ui.st.open_dropdown == Some(region_did);
        let words = command_words(ui.assets);
        self.friends.anchor = super::chat::friends_anchor(ui, &l.chat);
        ui.with_pointer_blocked(blocked || region_open, |ui| {
            out = self.draw_background(ui, &l.lobby, f);
            if let Some(a) = self.chat.draw_with(ui, &l.chat, &f.chat, !f.busy, &words) {
                out = self.chat_event(a);
            }
        });
        ui.with_pointer_blocked(blocked, |ui| {
            let sub = match self.tab {
                TAB_CREATE => self.draw_create(ui, &l.create_game, f, zones),
                TAB_JOIN => self.draw_join(ui, &l.join_game, f),
                _ => self.ladder.draw(ui, &l.ladder, &f.ladder, !f.busy).map(|LadderAction::Request { ladder, start }| LobbyEvent::Ladder { ladder, start }),
            };
            out = sub.or(out.take());
        });
        if let Some(a) = ui.with_pointer_blocked(self.message.is_some(), |ui| self.members.draw_menu(ui, &l.context_menu)) {
            out = self.member_event(a).or(out.take());
        }
        let friend_keys: &[TextKey] = if self.friends.adding.is_some() { keys } else { &[] };
        let action = ui.with_pointer_blocked(self.message.is_some(), |ui| self.friends.draw(ui, &l.friends, &l.add_friend, &l.context_menu, &f.friends, friend_keys));
        if let Some(a) = action {
            out = self.friends_event(a).or(out.take());
        }
        if let Some(m) = &mut self.message {
            if m.draw(ui, &l.confirm, enter, escape).is_some() {
                self.message = None;
            }
            return None;
        }
        if matches!(out, Some(LobbyEvent::Create(_))) {
            ui.st.open_dropdown = None;
        }
        if out.is_some() {
            return out;
        }
        if self.friends.adding.is_some() {
            return None;
        }
        if escape {
            if self.members.menu.take().is_some() {
                return None;
            }
            if self.friends.menu.take().is_some() {
                return None;
            }
            if self.friends.status_open {
                self.friends.status_open = false;
                return None;
            }
            if self.friends.open {
                self.friends.open = false;
                return None;
            }
            if self.chat.channels_open {
                self.chat.channels_open = false;
                return None;
            }
            if self.tab == TAB_CREATE && ui.st.open_dropdown == Some(region_did) {
                ui.st.open_dropdown = None;
                ui.st.scroll.remove(&region_did);
                return None;
            }
        }
        if self.tab == TAB_CREATE && ui.st.open_dropdown == Some(region_did) {
            return None;
        }
        if self.chat.focused {
            if f.busy {
                if escape {
                    self.chat.focused = false;
                }
                return None;
            }
            let a = self.chat.keys_with(keys, f.chat.users, &words)?;
            return self.chat_event(a);
        }
        let tab = self.tab;
        if tab == TAB_LADDER {
            return keys.contains(&TextKey::Escape).then_some(LobbyEvent::Exit);
        }
        let n_focus = Self::focus_count();
        let search_focus = Self::field_focus_index(2);
        let max_diff = f.max_difficulty.min(2);
        for &k in keys {
            let focus = self.focus % n_focus;
            if super::character_select::realm_keynav_polish_on() && focus == DIFFICULTY_FOCUS {
                match k {
                    TextKey::Tab => self.focus = (focus + 1) % n_focus,
                    TextKey::BackTab => self.focus = (focus + n_focus - 1) % n_focus,
                    TextKey::Left | TextKey::Up if !f.busy => {
                        if tab == TAB_CREATE {
                            self.difficulty = self.difficulty.min(max_diff).saturating_sub(1);
                        } else {
                            let cur = self.effective_filter_difficulty(max_diff);
                            let next = cur.saturating_sub(1);
                            if next != cur {
                                self.filter_difficulty = Some(next);
                                self.clear_selection_for_filter();
                                return Some(LobbyEvent::Filter { difficulty: next as u8, search: self.search.text().trim().into() });
                            }
                        }
                    }
                    TextKey::Right | TextKey::Down if !f.busy => {
                        if tab == TAB_CREATE {
                            self.difficulty = (self.difficulty.min(max_diff) + 1).min(max_diff);
                        } else {
                            let cur = self.effective_filter_difficulty(max_diff);
                            let next = (cur + 1).min(usize::from(max_diff));
                            if next != cur {
                                self.filter_difficulty = Some(next);
                                self.clear_selection_for_filter();
                                return Some(LobbyEvent::Filter { difficulty: next as u8, search: self.search.text().trim().into() });
                            }
                        }
                    }
                    TextKey::Enter if !f.busy => {
                        if tab == TAB_CREATE {
                            if let Some(req) = self.create_request_for(max_diff) {
                                ui.st.open_dropdown = None;
                                return Some(LobbyEvent::Create(req));
                            }
                            self.focus = 0;
                        } else if let Some(req) = self.join_request() {
                            return Some(req);
                        } else {
                            self.focus = 0;
                        }
                    }
                    TextKey::Escape => return Some(LobbyEvent::Exit),
                    _ => {}
                }
                continue;
            }
            let event = self.field(tab, focus).apply(k, &[]);
            if tab == TAB_JOIN && focus == 0 {
                if self.selected.as_deref().is_some_and(|s| !self.join_name.text().trim().eq_ignore_ascii_case(s)) {
                    self.selected = None;
                }
            }
            match event {
                Some(TextEvent::Next) => self.focus = (focus + 1) % n_focus,
                Some(TextEvent::Previous) => self.focus = (focus + n_focus - 1) % n_focus,
                Some(TextEvent::Submit) if !f.busy => {
                    if tab == TAB_CREATE {
                        if let Some(req) = self.create_request_for(max_diff) {
                            ui.st.open_dropdown = None;
                            return Some(LobbyEvent::Create(req));
                        }
                        self.focus = 0;
                    } else if focus == search_focus {
                        self.reset_games_scroll = true;
                        let diff = self.effective_filter_difficulty(max_diff) as u8;
                        return Some(LobbyEvent::Filter { difficulty: diff, search: self.search.text().trim().into() });
                    } else if let Some(req) = self.join_request() {
                        return Some(req);
                    } else {
                        self.focus = 0;
                    }
                }
                Some(TextEvent::Escape) => return Some(LobbyEvent::Exit),
                _ => {}
            }
        }
        None
    }

    fn draw_background(&mut self, ui: &mut Ui<'_>, t: &Tree, f: &LobbyFrame<'_>) -> Option<LobbyEvent> {
        let mut out = None;
        walk(ui, t, [0., 0.], HIDDEN_LOBBY, |ui, _, n| match n.name.as_str() {
            "LobbyTabs" => {
                if let Some(tab) = tree::tabs(ui, "frontend/lobby", n, [0., 0.], self.tab, &[!f.busy, !f.busy, !f.busy]) {
                    if tab != self.tab {
                        self.tab = tab;
                        self.focus = 0;
                        if ui.st.open_dropdown == Some(region_dropdown_id(CREATE_REGION_SCOPE)) {
                            ui.st.open_dropdown = None;
                        }
                        if super::character_create::realm_polish_on() {
                            self.chat.focused = false;
                        }
                        if tab == TAB_JOIN {
                            out = Some(LobbyEvent::Refresh);
                        }
                        if tab == TAB_LADDER {
                            // HYPOTHESIS: the ladder is read again each time the tab opens
                            // (`LadderLeaderboardRefreshMessage` "refreshed when selecting the tab")
                            self.ladder.reset_request();
                        }
                    }
                }
                true
            }
            "ExitLobby" => {
                if tree::button(ui, "frontend/lobby", n, [0., 0.], true) {
                    out = Some(LobbyEvent::Exit);
                }
                true
            }
            "Name" => {
                let style = fitting_style(ui, n, &f.character.name);
                ui.text(&f.character.name, &style, tree::rect(ui, n, [0., 0.]));
                true
            }
            "Level&Class" => {
                let text = level_class(ui.assets, f.character.level, f.character.class);
                tree::label(ui, n, [0., 0.], &text);
                true
            }
            "ChatGem" => {
                if tree::toggle(ui, "frontend/lobby", n, [0., 0.], self.gem, !f.busy) {
                    self.gem = !self.gem;
                    if let Some(s) = n.str("sound") {
                        ui.sounds.push(s.to_string());
                    }
                    out = Some(LobbyEvent::Note(ChatLine::Gem(self.gem)));
                }
                true
            }
            name if MEMBER_ARROWS.contains(&name) => true,
            _ if n.kind == "AnimatedImageWidget" => {
                animated(ui, n);
                true
            }
            _ => false,
        });
        self.members.draw(ui, t, f.members, f.right_click, !f.busy);
        out
    }

    fn input(&mut self, ui: &mut Ui<'_>, n: &Node, tab: usize, order: &[&str], enabled: bool) {
        let Some(raw_i) = order.iter().position(|x| *x == n.name) else { return };
        let i = Self::field_focus_index(raw_i);
        let r = tree::rect(ui, n, [0., 0.]);
        if ui.interact(id(&["frontend/field", &tab.to_string(), &n.name]), r, enabled).clicked {
            self.focus = i;
            self.chat.focused = false;
        }
        let focused = self.focus == i && !self.chat.focused;
        let st = input_style(n);
        let max = n.num("maxStringLength").map(|m| m as usize);
        let field = self.field(tab, i);
        if let Some(m) = max {
            field.max_chars = m;
        }
        field.draw(ui, r, &st, focused, [st.color[0], st.color[1], st.color[2], 0.5], &[]);
    }

    fn draw_create(
        &mut self, ui: &mut Ui<'_>, t: &Tree, f: &LobbyFrame<'_>,
        mut zones: Option<([bool; 3], &mut bool)>,
    ) -> Option<LobbyEvent> {
        let mut out = None;
        let max_diff = f.max_difficulty.min(2);
        self.difficulty = self.difficulty.min(max_diff);
        let normal_at = t.get("DifficultyNormal").map(|n| n.at);
        let chosen_at = t.get(["DifficultyNormal", "DifficultyNightmare", "DifficultyHell"][self.difficulty as usize]).map(|n| n.at);
        let can_create = !f.busy && !self.game_name.text().trim().is_empty();
        let has_regions = !self.regions.is_empty();
        let region_did = region_dropdown_id(CREATE_REGION_SCOPE);
        let region_open = has_regions && !f.busy && !ui.pointer_blocked() && ui.st.open_dropdown == Some(region_did);
        let hidden = if zones.is_some() { HIDDEN_CREATE } else { HIDDEN_CREATE_NO_TERROR_ZONES };
        ui.with_pointer_blocked(region_open, |ui| {
            walk(ui, t, [0., 0.], hidden, |ui, _, n| match n.name.as_str() {
                "GameNameInput" | "PasswordInput" | "DescriptionInput" => {
                    self.input(ui, n, TAB_CREATE, &CREATE_FIELDS, !f.busy);
                    true
                }
                name @ ("DifficultyNormal" | "DifficultyNightmare" | "DifficultyHell") => {
                    let d = ["DifficultyNormal", "DifficultyNightmare", "DifficultyHell"].iter().position(|x| *x == name).unwrap_or(0) as u8;
                    if tree::button(ui, "frontend/create-game", n, [0., 0.], !f.busy && d <= max_diff) {
                        self.difficulty = d;
                        self.chat.focused = false;
                        if super::character_select::realm_keynav_polish_on() {
                            self.focus = DIFFICULTY_FOCUS;
                        }
                    }
                    // The keyboard focus mark on the Difficulty slot is unresolved: no retail layout node or sprite for it
                    // has been found, so no invented frame is drawn (the selected radio state still shows the choice).
                    true
                }
                "DifficultySelector" => {
                    if let (Some(a), Some(b)) = (normal_at, chosen_at) {
                        tree::draw_static(ui, n, [b[0] - a[0], b[1] - a[1]]);
                    }
                    true
                }
                // the counter images are the number fields' backgrounds (drawn by them)
                "MaxPlayerCounter" | "MaxLevelCounter" => true,
                "MaxPlayersInput" => {
                    let mut v = self.max_players.clamp(1, 8);
                    numeric(ui, "frontend/create-game/players", n, t.get("MaxPlayerCounter"), &mut v, !f.busy);
                    self.max_players = v.clamp(1, 8);
                    true
                }
                "CharacterDifferenceToggle" => {
                    if tree::toggle(ui, "frontend/create-game", n, [0., 0.], self.limit_level, !f.busy) {
                        self.limit_level = !self.limit_level;
                        self.chat.focused = false;
                    }
                    true
                }
                "MaxLevelDifferenceInput" => {
                    let mut v = self.level_difference.clamp(0, 99);
                    numeric(ui, "frontend/create-game/level", n, t.get("MaxLevelCounter"), &mut v, !f.busy && self.limit_level);
                    self.level_difference = v.clamp(0, 99);
                    true
                }
                "DesecratedZonesCheckbox" => {
                    if let Some((mask, preference)) = zones.as_mut() {
                        let allowed = mask.get(usize::from(self.difficulty)) == Some(&true);
                        if tree::toggle(ui, "frontend/create-game", n, [0., 0.], allowed && **preference, allowed && !f.busy) {
                            **preference = !**preference;
                            self.chat.focused = false;
                        }
                    }
                    true
                }
                name if CREATE_OPTIONS.contains(&name) => {
                    let k = CREATE_OPTIONS.iter().position(|x| *x == name).unwrap_or(0);
                    if tree::toggle(ui, "frontend/create-game", n, [0., 0.], self.create_options[k], !f.busy) {
                        self.create_options[k] = !self.create_options[k];
                        self.chat.focused = false;
                    }
                    true
                }
                "CreateGameButton" => {
                    if tree::button(ui, "frontend/create-game", n, [0., 0.], can_create) {
                        self.chat.focused = false;
                        out = self.create_request_for(max_diff).map(LobbyEvent::Create);
                        if out.is_some() {
                            ui.st.open_dropdown = None;
                        }
                    }
                    true
                }
                _ => false,
            });
        });
        if has_regions {
            let (label_rect, field_rect) = create_region_rects(ui, t);
            let gold = crate::jsonc::color_of(Some(&ui.assets.var("FontColorGoldYellow"))).unwrap_or([0.78, 0.70, 0.47, 1.]);
            let label_st = Style::new(Face::Exocet, 22., gold).align(HAlign::Left, VAlign::Center);
            ui.text("Region", &label_st, label_rect);
            if region_dropdown(ui, CREATE_REGION_SCOPE, field_rect, &mut self.selected_region, &self.regions, !f.busy, true)
                || ui.st.open_dropdown == Some(region_did)
            {
                self.chat.focused = false;
            }
        }
        out
    }

    fn draw_join(&mut self, ui: &mut Ui<'_>, t: &Tree, f: &LobbyFrame<'_>) -> Option<LobbyEvent> {
        let mut out = None;
        let games = self.shown_games(f.games);
        let list_i = t.index("GamesList");
        let tpl = list_i.and_then(|li| t.index_in(li, "Template"));
        let row_h = tpl.map_or(54., |i| t.nodes[i].size[1]);
        if std::mem::take(&mut self.reset_games_scroll) {
            ui.st.scroll.insert(id(&[GAMES_SCROLL]), 0.);
        }
        if std::mem::take(&mut self.reset_players_scroll) {
            ui.st.scroll.insert(id(&[PLAYERS_SCROLL]), 0.);
        }
        let hidden: Vec<&str> = HIDDEN_JOIN.iter().copied().chain([if self.details_tab == 0 { "PlayerListContainer" } else { "GameDescriptionContainer" }]).collect();
        let details = f.details.filter(|d| self.selected.as_deref().is_some_and(|s| d.name.eq_ignore_ascii_case(s)));
        let can_join = !f.busy && !self.join_name.text().trim().is_empty();
        let labels: Vec<String> = t
            .nodes
            .first()
            .and_then(|r| r.fields.get("difficultyLabels"))
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(|k| ui.assets.text(k)).collect())
            .unwrap_or_default();
        let max_diff = usize::from(f.max_difficulty.min(2));
        let allowed_len = (max_diff + 1).min(labels.len());
        let allowed_labels = &labels[..allowed_len];
        let mut difficulty = self.effective_filter_difficulty(f.max_difficulty).min(allowed_labels.len().saturating_sub(1));
        walk(ui, t, [0., 0.], &hidden, |ui, i, n| match n.name.as_str() {
            "DifficultyDropdown" => {
                let field = super::ladder::with_art(n);
                if tree::dropdown(ui, "frontend/join", &field, [0., 0.], &mut difficulty, allowed_labels, !f.busy) {
                    self.chat.focused = false;
                    self.filter_difficulty = Some(difficulty);
                    self.clear_selection_for_filter();
                    out = Some(LobbyEvent::Filter { difficulty: difficulty as u8, search: self.search.text().trim().into() });
                }
                true
            }
            "NameInput" | "PasswordInput" | "SearchInput" => {
                self.input(ui, n, TAB_JOIN, &JOIN_FIELDS, !f.busy);
                true
            }
            "GamesList" => {
                let view = tree::rect(ui, n, [0., 0.]);
                let content = ui.px(row_h) * games.len() as f32;
                let max_scroll = (content - view.h).max(0.);
                let scroll_key = id(&[GAMES_SCROLL]);
                let scroll = ui.st.scroll.get(&scroll_key).copied().unwrap_or(0.).clamp(0., max_scroll);
                ui.st.scroll.insert(scroll_key, scroll);
                ui.push_clip(view);
                for (r, g) in games.iter().enumerate() {
                    let dy = row_h * r as f32 - scroll / ui.scale;
                    if (dy + row_h) * ui.scale < 0. || dy * ui.scale > view.h {
                        continue;
                    }
                    let row_rect = Rect::new(view.x, view.y + dy * ui.scale, view.w, ui.px(row_h));
                    if ui.interact(id(&["frontend/join/row", &g.name]), row_rect, !f.busy).clicked {
                        if super::character_create::realm_polish_on() {
                            self.chat.focused = false;
                        }
                        let already_selected = self.selected.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(&g.name))
                            && self.join_name.text().trim().eq_ignore_ascii_case(&g.name);
                        if already_selected {
                            out = self.join_request();
                        } else {
                            self.selected = Some(g.name.clone());
                            self.join_name.set_text(&g.name);
                            self.join_password.clear();
                            self.reset_players_scroll = true;
                            if super::character_create::realm_polish_on() {
                                self.focus = 1; // Focus PasswordInput so typing password never leaks into chat
                            }
                            out = Some(LobbyEvent::Details(g.name.clone()));
                        }
                    }
                    game_row(ui, t, tpl, [0., dy], g);
                    if self.selected.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(&g.name)) {
                        if let Some(si) = t.index_in(i, "JoinGameSelector") {
                            border(ui, &t.nodes[si], [0., dy]);
                        }
                    }
                }
                ui.pop_clip();
                true
            }
            "GamesListScrollBar" => {
                if let Some(li) = list_i {
                    let view = tree::rect(ui, &t.nodes[li], [0., 0.]);
                    let content = ui.px(row_h) * games.len() as f32;
                    ui.scroll(GAMES_SCROLL, &scroll_parts(n), view, content, tree::rect(ui, n, [0., 0.]));
                }
                true
            }
            "DetailsTabs" => {
                if let Some(tab) = tree::tabs(ui, "frontend/join", n, [0., 0.], self.details_tab, &[true, true]) {
                    self.details_tab = tab;
                    self.chat.focused = false;
                }
                true
            }
            "PlayersList" => {
                if let Some(d) = details {
                    players(ui, t, i, d);
                }
                true
            }
            "ElapsedTime" => {
                if let Some(d) = details {
                    tree::label(ui, n, [0., 0.], &hms(d.elapsed_s));
                }
                true
            }
            "LevelRange" => {
                if let Some(d) = details {
                    let text = match d.level_range {
                        Some((lo, hi)) => ui.assets.text("@LevelRestrictionRange").replacen("%d", &lo.to_string(), 1).replacen("%d", &hi.to_string(), 1),
                        None => ui.assets.text("@LevelRestrictionAny"),
                    };
                    tree::label(ui, n, [0., 0.], &text);
                }
                true
            }
            "ItemSpacing" => {
                if details.is_some() {
                    let text = ui.assets.text("@ItemDropSpacingLegacyHD");
                    tree::label(ui, n, [0., 0.], &text);
                }
                true
            }
            "Description" => {
                if let Some(d) = details {
                    let st = n.style("style");
                    let r = tree::rect(ui, n, [0., 0.]);
                    ui.push_clip(r);
                    super::wrapped_text(ui, &d.description, &st, r);
                    ui.pop_clip();
                }
                true
            }
            "JoinButton" => {
                if tree::button(ui, "frontend/join", n, [0., 0.], can_join) {
                    self.chat.focused = false;
                    out = self.join_request();
                }
                true
            }
            "Refresh" => {
                if tree::button(ui, "frontend/join", n, [0., 0.], !f.busy) {
                    self.chat.focused = false;
                    out = Some(LobbyEvent::Refresh);
                }
                true
            }
            _ => false,
        });
        out
    }
}

impl Lobby {
    fn chat_event(&mut self, a: ChatAction) -> Option<LobbyEvent> {
        match a {
            ChatAction::Send(text) => Some(match channel_command(&text) {
                Some(channel) => LobbyEvent::JoinChannel(channel.to_string()),
                None => LobbyEvent::Chat(text),
            }),
            ChatAction::JoinChannel(name) => Some(LobbyEvent::JoinChannel(name)),
            ChatAction::ToggleFriends => {
                self.friends.open = !self.friends.open;
                self.friends.menu = None;
                self.friends.adding = None;
                self.friends.open.then_some(LobbyEvent::Friends)
            }
        }
    }

    fn member_event(&mut self, a: MemberAction) -> Option<LobbyEvent> {
        match a {
            MemberAction::Whisper(account) => {
                self.chat.input.set_text(&format!("/w *{account} "));
                self.chat.focused = true;
                None
            }
            MemberAction::AddFriend(account) => Some(LobbyEvent::AddFriend(account)),
            MemberAction::Rank { member, by_class } => Some(LobbyEvent::Rank { member, by_class }),
            MemberAction::Block(user) => Some(LobbyEvent::Chat(format!("/ignore {user}"))),
            MemberAction::Unblock(user) => Some(LobbyEvent::Chat(format!("/unignore {user}"))),
        }
    }

    fn friends_event(&mut self, a: FriendsAction) -> Option<LobbyEvent> {
        match a {
            FriendsAction::Close => None,
            FriendsAction::Add(name) => Some(LobbyEvent::AddFriend(name)),
            FriendsAction::Remove(name) => Some(LobbyEvent::RemoveFriend(name)),
            FriendsAction::Whisper(account) => {
                self.chat.input.set_text(&format!("/w *{account} "));
                self.chat.focused = true;
                None
            }
            FriendsAction::Status(commands) => Some(LobbyEvent::Commands(commands)),
        }
    }
}

/// A NumericInputTextBoxWidget: the value in `fontStyle` (disabled: `disabledFontColor`) and the up / down buttons of
/// `scrollUpButton` / `scrollDownButton` placed by their `.../rect` overrides; `minValue` / `maxValue`; `background`:
/// the counter ImageWidget behind the field (`MaxPlayerCounter`, `MaxLevelCounter`), at its own layout place.
fn numeric(ui: &mut Ui<'_>, wid: &str, n: &Node, background: Option<&Node>, value: &mut i32, enabled: bool) {
    let button = |k: &str| -> (String, [f32; 2], f32) {
        let b = n.fields.get(k).cloned().unwrap_or(Value::Null);
        let file = b.get("filename").and_then(Value::as_str).unwrap_or("").to_string();
        let at = n.fields.get(&format!("{k}/rect")).or_else(|| b.get("rect")).map_or([0., 0.], |r| crate::jsonc::xy_of(Some(r)));
        (file, at, super::num_or(b.get("repeatDelayMS"), 100.) / 1000.)
    };
    let (up, up_off, repeat) = button("scrollUpButton");
    let (down, down_off, _) = button("scrollDownButton");
    let mut style = input_style(n);
    if !enabled {
        if let Some(c) = crate::jsonc::color_of(n.fields.get("disabledFontColor")) {
            style.color = c;
        }
    }
    let (bg, bg_off) = background.and_then(|b| Some((b.str("filename")?.to_string(), [b.at[0] - n.at[0], b.at[1] - n.at[1]]))).unwrap_or_default();
    let parts = NumberParts { background: bg, background_off: bg_off, up, up_off, down, down_off, repeat_s: repeat, style };
    let lo = n.num("minValue").unwrap_or(0.) as i32;
    let hi = n.num("maxValue").unwrap_or(99.) as i32;
    let r = tree::rect(ui, n, [0., 0.]);
    ui.number(wid, &parts, r, value, [lo, hi], enabled);
}

fn create_region_rects(ui: &Ui<'_>, t: &Tree) -> (Rect, Rect) {
    let (anchor, at) = t.nodes.first().map_or(([0.5, 0.], [452., 210.]), |r| (r.anchor, r.at));
    let label_origin = ui.anchored(anchor, [at[0] + 565., at[1] + 882.]);
    let field_origin = ui.anchored(anchor, [at[0] + 565., at[1] + 924.]);
    (
        Rect::new(label_origin[0], label_origin[1], ui.px(365.), ui.px(38.)),
        Rect::new(field_origin[0], field_origin[1], ui.px(365.), ui.px(66.)),
    )
}

fn draw_ping_indicator(ui: &mut Ui<'_>, row_rect: Rect, ms: u16) {
    let Some(text) = GameRow::format_ping(Some(ms)) else { return };
    let color = GameRow::ping_color(ms);
    let st = Style::new(Face::BlizzardGlobal, 15., color).align(HAlign::Right, VAlign::Center);
    let pad_r = ui.px(6.);
    let dot_sz = ui.px(8.).max(4.);
    let gap = ui.px(5.);
    let text_w = ui.text_width(&text, &st);
    let text_r = Rect::new((row_rect.right() - pad_r - text_w).max(row_rect.x), row_rect.y, text_w, row_rect.h);
    let dot_x = (text_r.x - gap - dot_sz).max(row_rect.x);
    let dot_y = row_rect.y + (row_rect.h - dot_sz) * 0.5;
    ui.fill(Rect::new(dot_x, dot_y, dot_sz, dot_sz), color);
    ui.text(&text, &st, text_r);
}

fn game_row(ui: &mut Ui<'_>, t: &Tree, tpl: Option<usize>, off: [f32; 2], g: &GameRow) {
    let Some(tpl) = tpl else { return };
    let row_rect = tree::rect(ui, &t.nodes[tpl], off);
    let mut drew_ping = false;
    for i in tpl + 1..t.nodes.len() {
        let n = &t.nodes[i];
        if n.depth <= t.nodes[tpl].depth {
            break;
        }
        match n.name.as_str() {
            "Image" => tree::draw_static(ui, n, off),
            "GameName" => {
                let st = fitting_style(ui, n, &g.name);
                let mut r = tree::rect(ui, n, off);
                if g.ping_ms.is_some() {
                    r.w = (r.w - ui.px(68.)).max(0.);
                }
                if let Some(badge) = g.community_badge() {
                    let badge_st = Style::new(Face::BlizzardGlobal, (st.size * 0.80).max(15.), [0.55, 0.88, 1.0, 1.0])
                        .align(HAlign::Center, VAlign::Center);
                    let pad_x = ui.px(8.);
                    let gap = ui.px(10.);
                    let badge_w = (ui.text_width(&badge, &badge_st) + pad_x * 2.).min((r.w - gap).max(0.) * 0.58);
                    let max_name_w = (r.w - badge_w - gap).max(0.);
                    let name_r = Rect::new(r.x, r.y, max_name_w, r.h);
                    ui.push_clip(name_r);
                    ui.text(&g.name, &st, name_r);
                    ui.pop_clip();
                    let badge_h = (r.h - ui.px(12.)).max(ui.px(22.));
                    let badge_x = r.x + ui.text_width(&g.name, &st).min(max_name_w) + gap;
                    let badge_r = Rect::new(badge_x, r.y + (r.h - badge_h) * 0.5, badge_w, badge_h);
                    ui.fill(badge_r, [0.07, 0.16, 0.22, 0.90]);
                    draw_outline(ui, badge_r, ui.px(1.), [0.35, 0.72, 0.88, 0.85]);
                    ui.push_clip(badge_r);
                    ui.text(&badge, &badge_st, badge_r);
                    ui.pop_clip();
                } else if !g.region_label.is_empty() {
                    let tag = format!("[{}]", g.region_label);
                    let tag_st = Style::new(Face::BlizzardGlobal, (st.size * 0.78).max(14.), [0.72, 0.68, 0.56, 0.90])
                        .align(HAlign::Left, VAlign::Center);
                    let gap = ui.px(10.);
                    let tag_w = ui.text_width(&tag, &tag_st).min((r.w - gap).max(0.) * 0.40);
                    let max_name_w = (r.w - tag_w - gap).max(0.);
                    let name_r = Rect::new(r.x, r.y, max_name_w, r.h);
                    ui.push_clip(name_r);
                    ui.text(&g.name, &st, name_r);
                    ui.pop_clip();
                    let tag_x = r.x + ui.text_width(&g.name, &st).min(max_name_w) + gap;
                    let tag_r = Rect::new(tag_x, r.y, tag_w, r.h);
                    ui.push_clip(tag_r);
                    ui.text(&tag, &tag_st, tag_r);
                    ui.pop_clip();
                } else {
                    ui.push_clip(r);
                    ui.text(&g.name, &st, r);
                    ui.pop_clip();
                }
            }
            "PlayerCount" => {
                let st = n.style("style");
                let count_off = if g.ping_ms.is_some() { [off[0] - 64., off[1]] } else { off };
                ui.text(&g.players.to_string(), &st, tree::rect(ui, n, count_off));
            }
            "PingIndicator" => {
                if let Some(ms) = g.ping_ms {
                    draw_ping_indicator(ui, row_rect, ms);
                    drew_ping = true;
                }
            }
            _ => {}
        }
    }
    if !drew_ping {
        if let Some(ms) = g.ping_ms {
            draw_ping_indicator(ui, row_rect, ms);
        }
    }
}

/// A RectangleWidget's `borderColor` outline (HYPOTHESIS: 2 layout units).
fn border(ui: &mut Ui<'_>, n: &Node, off: [f32; 2]) {
    let Some(c) = crate::jsonc::color_of(n.fields.get("borderColor")) else { return };
    let r = tree::rect(ui, n, off);
    let w = ui.px(2.).max(1.);
    for e in [Rect::new(r.x, r.y, r.w, w), Rect::new(r.x, r.bottom() - w, r.w, w), Rect::new(r.x, r.y, w, r.h), Rect::new(r.right() - w, r.y, w, r.h)] {
        ui.fill(e, c);
    }
}

/// The Players tab: `PlayerEntry` rows (PlayerName, PlayerDescription "Level %d %s").
fn players(ui: &mut Ui<'_>, t: &Tree, list: usize, d: &GameDetailsRow) {
    let Some(tpl) = t.index_in(list, "PlayerEntry") else { return };
    let row_h = t.nodes[tpl].size[1];
    let view = tree::rect(ui, &t.nodes[list], [0., 0.]);
    let content = ui.px(row_h) * d.players.len() as f32;
    let max_scroll = (content - view.h).max(0.);
    let key = id(&[PLAYERS_SCROLL]);
    let mut scroll = ui.st.scroll.get(&key).copied().unwrap_or(0.).clamp(0., max_scroll);
    if super::character_create::realm_polish_on()
        && max_scroll > 0.
        && !ui.pointer_blocked()
        && view.contains(ui.input.cursor)
        && ui.input.wheel != 0
    {
        scroll = (scroll - ui.input.wheel as f32 * ui.px(row_h)).clamp(0., max_scroll);
    }
    ui.st.scroll.insert(key, scroll);
    ui.push_clip(view);
    for (r, (name, class, level)) in d.players.iter().enumerate() {
        let off = [0., row_h * r as f32 - scroll / ui.scale];
        if let Some(i) = t.index_in(tpl, "PlayerName") {
            tree::label(ui, &t.nodes[i], off, name);
        }
        if let Some(i) = t.index_in(tpl, "PlayerDescription") {
            let text = level_class(ui.assets, *level, *class);
            tree::label(ui, &t.nodes[i], off, &text);
        }
    }
    ui.pop_clip();
}

/// An AnimatedImageWidget: the sheet's frames at `fps` (frame from the UI clock), placed and scaled like an image.
fn animated(ui: &mut Ui<'_>, n: &Node) {
    animated_at(ui, n, [0., 0.]);
}

/// [`animated`] shifted by `off` layout units.
fn animated_at(ui: &mut Ui<'_>, n: &Node, off: [f32; 2]) {
    let Some(s) = n.str("filename").and_then(|f| ui.sheet(f)) else { return };
    let fps = n.num("fps").unwrap_or(20.).max(0.);
    let frame = if s.frames > 1 { ((ui.st.time * fps as f64) as u64 % s.frames as u64) as u32 } else { 0 };
    let scale = n.fields.get("rect").and_then(|r| crate::jsonc::num(r.get("scale"))).unwrap_or(1.);
    let p = tree::origin(ui, n, off);
    let r = Rect::new(p[0], p[1], ui.px(s.frame_w as f32) * scale, ui.px(s.h as f32) * scale);
    ui.image_in(&s, frame, r, [1.; 4]);
}

#[cfg(test)]
mod tests {
    use super::super::testing::{click, dump, frames, idle, installed};
    use super::*;
    use crate::ui::UiState;

    #[test]
    fn create_request_rules() {
        let mut l = Lobby::open(TAB_CREATE);
        assert_eq!(l.create_request(), None);
        l.game_name.set_text("cow run");
        l.max_players = 12;
        let r = l.create_request().unwrap();
        assert_eq!((r.max_players, r.level_difference), (8, 0xff));
        l.limit_level = true;
        l.level_difference = 10;
        assert_eq!(l.create_request().unwrap().level_difference, 10);
        l.search.set_text("RUN");
        let games = [
            GameRow { name: "cow run".into(), players: 2, ..Default::default() },
            GameRow { name: "baal".into(), players: 1, ..Default::default() },
        ];
        assert_eq!(l.shown_games(&games).len(), 1);
    }

    /// Installed files (skipped without them): the Join Game tab lists games, a click selects one and asks for its
    /// details, a second click joins; the Create Game tab takes a typed name, Nightmare and the Create button. Writes
    /// `lobby-join.png` and `lobby-create.png`.
    #[test]
    fn installed_lobby_draws_and_clicks() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let (w, h) = (1920, 1080);
        let scale = h as f32 / 2160.;
        let me = CharacterRow { name: "Vexamara".into(), class: 1, level: 24, expansion: true, ..Default::default() };
        let games = vec![
            GameRow { name: "cows-4".into(), players: 3, ..Default::default() },
            GameRow { name: "baal run 12".into(), players: 7, ..Default::default() },
            GameRow { name: "trade".into(), players: 1, ..Default::default() },
        ];
        let details = GameDetailsRow { name: "baal run 12".into(), elapsed_s: 754, level_range: Some((14, 34)), description: "fast runs".into(), players: vec![("Orvalin".into(), 3, 61), ("Mirelle".into(), 0, 40)] };
        let mut st = UiState::default();
        let mut lobby = Lobby::open(TAB_JOIN);
        let centre = |n: &tree::Node, dy: f32, size: [f32; 2]| [n.anchor[0] * w as f32 + (n.at[0] + size[0] * 0.5) * scale, n.anchor[1] * h as f32 + (n.at[1] + dy + size[1] * 0.5) * scale];
        let mut events = Vec::new();
        let mut run = |lobby: &mut Lobby, st: &mut UiState, inputs: &[crate::ui::Input], keys: &[TextKey], with_details: bool, fonts: &mut crate::text::Fonts| {
            let frame = LobbyFrame { character: &me, games: &games, details: with_details.then_some(&details), max_difficulty: 1, busy: false, chat: ChatView::default(), friends: FriendsView::default(), ladder: LadderView::default(), members: &[], right_click: None };
            frames(&assets, fonts, st, inputs, w, h, |ui, i| {
                if let Some(e) = lobby.draw(ui, &l, &frame, if i == 0 { keys } else { &[] }) {
                    events.push(e);
                }
            })
        };
        let list = l.join_game.get("GamesList").unwrap();
        let second = centre(list, 54., [597., 54.]);
        // clicking a game row while chat is focused must unfocus chat & focus PasswordInput so passwords never leak into chat.
        lobby.chat.focused = true;
        run(&mut lobby, &mut st, &click(second), &[], false, &mut fonts);
        assert_eq!(lobby.join_name.text(), "baal run 12");
        assert!(!lobby.chat.focused, "clicking a game row must unfocus chat");
        assert_eq!(lobby.focus, 1, "selecting a game row must focus PasswordInput");
        let shot = run(&mut lobby, &mut st, &[idle()], &[], true, &mut fonts);
        let join_png = dump("lobby-join.png", &shot, &fonts, w, h);
        run(&mut lobby, &mut st, &click(second), &[], true, &mut fonts);
        // the Create Game tab
        let tabs = l.lobby.get("LobbyTabs").unwrap();
        let tab_size = crate::jsonc::xy_of(tabs.fields.get("tabSize"));
        run(&mut lobby, &mut st, &click(centre(tabs, 0., tab_size)), &[], false, &mut fonts);
        assert_eq!(lobby.tab, TAB_CREATE);
        let keys: Vec<TextKey> = "cows-5".chars().map(TextKey::Char).chain([TextKey::Tab]).chain("pw".chars().map(TextKey::Char)).collect();
        run(&mut lobby, &mut st, &[idle()], &keys, false, &mut fonts);
        let nm = l.create_game.get("DifficultyNightmare").unwrap();
        let bsize = assets.sheet(nm.str("filename").unwrap()).unwrap().size();
        run(&mut lobby, &mut st, &click(centre(nm, 0., bsize)), &[], false, &mut fonts);
        let hell = l.create_game.get("DifficultyHell").unwrap();
        run(&mut lobby, &mut st, &click(centre(hell, 0., bsize)), &[], false, &mut fonts);
        assert_eq!(lobby.difficulty, 1, "Hell is above the character's limit");
        let shot = run(&mut lobby, &mut st, &[idle()], &[], false, &mut fonts);
        let create_png = dump("lobby-create.png", &shot, &fonts, w, h);
        let cb = l.create_game.get("CreateGameButton").unwrap();
        let csize = assets.sheet(cb.str("filename").unwrap()).unwrap().size();
        run(&mut lobby, &mut st, &click(centre(cb, 0., csize)), &[], false, &mut fonts);
        let want = vec![
            LobbyEvent::Details("baal run 12".into()),
            LobbyEvent::Join { name: "baal run 12".into(), password: String::new() },
            LobbyEvent::Create(NewGameRequest {
                name: "cows-5".into(),
                password: "pw".into(),
                description: String::new(),
                difficulty: 1,
                max_players: 8,
                level_difference: 0xff,
                preferred_region: None,
                allow_community: false,
            }),
        ];
        assert_eq!(events, want, "frames {} {}", join_png.display(), create_png.display());
        assert!(assets.missing.borrow().iter().all(|m| !m.contains("sprite")), "missing sprites: {:?}", assets.missing.borrow());
    }

    /// Installed files (lane lobby): the strip names a member with its title in the hardcore colour; a right click
    /// on its click area opens the member menu, its Show Global Rank row asks for the rank; the chat gem toggles with
    /// its layout sound and a Gem line; a Create tab option toggles. Writes `lobby-members.png`.
    #[test]
    fn installed_members_gem_and_options() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let (w, h) = (1920, 1080);
        let me = CharacterRow { name: "Vexamara".into(), class: 1, level: 24, expansion: true, ..Default::default() };
        let pal = LobbyMember { user: "Orvalin*acct".into(), character: "Orvalin".into(), account: "acct".into(), class: Some(3), level: 99, flags: 0x20 | 0x04 | (15 << 8), user_flags: 0, statstring: Vec::new() };
        let members = vec![pal.clone()];
        let mut st = UiState::default();
        let mut lobby = Lobby::open(TAB_JOIN);
        let mut events = Vec::new();
        let mut sounds = Vec::new();
        // pixel centres measured in a frame: the first slot's click area and the chat gem
        let (area, gem) = (std::cell::Cell::new([0f32; 2]), std::cell::Cell::new([0f32; 2]));
        let mut run = |lobby: &mut Lobby, st: &mut UiState, inputs: &[crate::ui::Input], right: Option<[f32; 2]>, fonts: &mut crate::text::Fonts| {
            let frame = LobbyFrame { character: &me, games: &[], details: None, max_difficulty: 1, busy: false, chat: ChatView::default(), friends: FriendsView::default(), ladder: LadderView::default(), members: &members, right_click: right };
            frames(&assets, fonts, st, inputs, w, h, |ui, i| {
                if let (Some(fig), Some(ca)) = (l.lobby.get("Figurine1"), l.lobby.get("ClickAreaTemplate")) {
                    let r = tree::rect(ui, ca, fig.at);
                    area.set([r.x + r.w * 0.5, r.y + r.h * 0.5]);
                }
                if let Some(n) = l.lobby.get("ChatGem") {
                    let r = tree::rect(ui, n, [0., 0.]);
                    gem.set([r.x + r.w * 0.5, r.y + r.h * 0.5]);
                }
                if let Some(e) = lobby.draw(ui, &l, &frame, &[]) {
                    events.push(e);
                }
                sounds.extend(ui.sounds.iter().cloned());
                let _ = i;
            })
        };
        let shot = run(&mut lobby, &mut st, &[idle()], None, &mut fonts);
        let title = shot.quads.len();
        assert!(title > 0);
        // the capture places: the main figure (780 x 880 units) and the member's slot 1
        let views: Vec<(usize, Option<&str>)> = lobby.members.figures.iter().map(|f| (f.view, f.user.as_deref())).collect();
        assert_eq!(views, [(0, None), (1, Some("Orvalin*acct"))]);
        let main = lobby.members.figures[0].rect;
        assert!((main.w - 390.).abs() < 1. && (main.h - 440.).abs() < 1., "MainFigurine at 1080p: {main:?}");
        let (a, g) = (area.get(), gem.get());
        run(&mut lobby, &mut st, &[idle()], Some(a), &mut fonts);
        let (_, at) = lobby.members.menu.clone().expect("a right click on the member opens its menu");
        let shot = run(&mut lobby, &mut st, &[idle()], None, &mut fonts);
        let png = dump("lobby-members.png", &shot, &fonts, w, h);
        // the menu: TitleImage, then one 54-unit template row per item; row 2 is Show Global Rank
        let menu = &l.context_menu;
        let (title_h, row_h) = (menu.get("TitleImage").map_or(54., |n| n.size[1]), menu.get("template").map_or(54., |n| n.size[1]));
        let scale = h as f32 / 2160.;
        let row2 = [(at[0] + 380.) * scale, (at[1] + title_h + row_h * 2.5) * scale];
        run(&mut lobby, &mut st, &click(row2), None, &mut fonts);
        assert!(lobby.members.menu.is_none(), "a chosen row closes the menu");
        run(&mut lobby, &mut st, &click(g), None, &mut fonts);
        assert!(lobby.gem);
        assert!(sounds.iter().any(|s| s == "cursor_lobby_gem_hd"), "the gem's layout sound: {sounds:?} ({})", png.display());
        assert_eq!(events, vec![LobbyEvent::Rank { member: pal.clone(), by_class: false }, LobbyEvent::Note(ChatLine::Gem(true))], "{}", png.display());
        // the Create tab's first option
        let mut lobby = Lobby::open(TAB_CREATE);
        let opt = l.create_game.get(CREATE_OPTIONS[0]).unwrap();
        let mut at = [0.; 2];
        let frame = LobbyFrame { character: &me, games: &[], details: None, max_difficulty: 1, busy: false, chat: ChatView::default(), friends: FriendsView::default(), ladder: LadderView::default(), members: &[], right_click: None };
        frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            let r = tree::rect(ui, opt, [0., 0.]);
            at = [r.x + r.w * 0.5, r.y + r.h * 0.5];
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        frames(&assets, &mut fonts, &mut st, &click(at), w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        assert_eq!(lobby.create_options, [false, true]);
    }

    #[test]
    fn lobby_tab_order_difficulty_and_notice_dismiss() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let me = CharacterRow { name: "Vexamara".into(), class: 1, level: 24, expansion: true, ..Default::default() };
        let mut st = UiState::default();
        let mut lobby = Lobby::open(TAB_CREATE);
        let mut step = |lobby: &mut Lobby, max_diff: u8, keys: &[TextKey]| {
            let frame = LobbyFrame {
                character: &me,
                games: &[],
                details: None,
                max_difficulty: max_diff,
                busy: false,
                chat: ChatView::default(),
                friends: FriendsView::default(),
                ladder: LadderView::default(),
                members: &[],
                right_click: None,
            };
            let mut got = None;
            frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, i| {
                if i == 0 {
                    got = lobby.draw(ui, &l, &frame, keys);
                }
            });
            got
        };
        // Create tab: Game Name (0) -> Tab -> Password (1) -> Tab -> Difficulty (2) -> Right -> Nightmare -> Enter!
        assert_eq!(lobby.focus, 0);
        assert_eq!(step(&mut lobby, 1, &[TextKey::Char('a'), TextKey::Tab]), None);
        assert_eq!(lobby.game_name.text(), "a");
        assert_eq!(lobby.focus, 1);
        assert_eq!(step(&mut lobby, 1, &[TextKey::Char('p'), TextKey::Tab]), None);
        assert_eq!(lobby.game_password.text(), "p");
        assert_eq!(lobby.focus, DIFFICULTY_FOCUS);
        // Right increments Normal -> Nightmare, clamped at max_difficulty=1.
        assert_eq!(step(&mut lobby, 1, &[TextKey::Right, TextKey::Right]), None);
        assert_eq!(lobby.difficulty, 1);
        // Tab moves to Description (3), BackTab returns cleanly to Difficulty (2).
        assert_eq!(step(&mut lobby, 1, &[TextKey::Tab]), None);
        assert_eq!(lobby.focus, 3);
        assert_eq!(step(&mut lobby, 1, &[TextKey::BackTab]), None);
        assert_eq!(lobby.focus, DIFFICULTY_FOCUS);
        // Notice modal dismisses cleanly on Esc and Enter without submitting or exiting.
        lobby.show_message("Failed to join game");
        assert_eq!(step(&mut lobby, 1, &[TextKey::Escape]), None);
        assert!(lobby.message.is_none());
        lobby.show_message("Game name already exists");
        assert_eq!(step(&mut lobby, 1, &[TextKey::Enter]), None);
        assert!(lobby.message.is_none());
        // Enter from Difficulty submits Create with selected difficulty.
        let ev = step(&mut lobby, 1, &[TextKey::Enter]);
        assert_eq!(
            ev,
            Some(LobbyEvent::Create(NewGameRequest {
                name: "a".into(),
                password: "p".into(),
                description: String::new(),
                difficulty: 1,
                max_players: 8,
                level_difference: 0xff,
                preferred_region: None,
                allow_community: false,
            }))
        );
        // Join tab: Name (0) -> Tab -> Password (1) -> Tab -> Difficulty (2) -> Left filters difficulty!
        let mut join_lobby = Lobby::open(TAB_JOIN);
        assert_eq!(step(&mut join_lobby, 2, &[TextKey::Tab, TextKey::Tab]), None);
        assert_eq!(join_lobby.focus, DIFFICULTY_FOCUS);
        let filter_ev = step(&mut join_lobby, 2, &[TextKey::Left]);
        assert_eq!(filter_ev, Some(LobbyEvent::Filter { difficulty: 1, search: String::new() }));
    }

    #[test]
    fn create_validation_difficulty_gating_search_and_masked_debug() {
        let mut l = Lobby::open(TAB_CREATE);
        l.game_name.set_text("   ");
        assert_eq!(l.create_request(), None, "whitespace-only game names must be rejected");
        assert_eq!(l.create_request_for(0), None);

        l.game_name.set_text("  baal-01  ");
        l.game_password.set_text("s3cretPW");
        l.join_password.set_text("j0inPW");
        l.description.set_text("fast run");
        l.difficulty = 2;
        l.max_players = 0;
        l.limit_level = true;
        l.level_difference = 150;

        let normal_only = l.create_request_for(0).unwrap();
        assert_eq!(normal_only.name, "baal-01");
        assert_eq!(normal_only.password, "s3cretPW");
        assert_eq!(normal_only.difficulty, 0, "Normal-only character cannot create Hell game");
        assert_eq!(normal_only.max_players, 1, "max_players clamps to 1..=8");
        assert_eq!(normal_only.level_difference, 99, "level_difference clamps to 0..=99");

        let nm = l.create_request_for(1).unwrap();
        assert_eq!(nm.difficulty, 1);

        l.difficulty = 7;
        assert_eq!(l.create_request_for(2).unwrap().difficulty, 2);

        let dbg = format!("{l:?}");
        assert!(!dbg.contains("s3cretPW") && !dbg.contains("j0inPW"), "passwords must be masked in Debug: {dbg}");
        assert!(dbg.contains("********") && dbg.contains("******"), "masked stars expected: {dbg}");

        // Search filter trims whitespace and matches case-insensitively.
        let games = [
            GameRow { name: "Cow Run".into(), players: 2, ..Default::default() },
            GameRow { name: "Baal-99".into(), players: 8, ..Default::default() },
        ];
        l.search.set_text("   ");
        assert_eq!(l.shown_games(&games).len(), 2, "whitespace-only search shows all games");
        l.search.set_text("  BAAL ");
        let shown = l.shown_games(&games);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].name, "Baal-99");

        // Join request trims game name and rejects blank names.
        l.join_name.set_text("   ");
        assert_eq!(l.join_request(), None);
        l.join_name.set_text("  Baal-99 ");
        assert_eq!(l.join_request(), Some(LobbyEvent::Join { name: "Baal-99".into(), password: "j0inPW".into() }));

        // Filter switch clears stale selection and matching join fields, but keeps a manually typed other game name.
        l.selected = Some("Baal-99".into());
        l.clear_selection_for_filter();
        assert_eq!(l.selected, None);
        assert!(l.join_name.is_empty());
        assert!(l.join_password.is_empty());

        l.selected = Some("Baal-99".into());
        l.join_name.set_text("manual-game");
        l.join_password.set_text("pw");
        l.clear_selection_for_filter();
        assert_eq!(l.selected, None);
        assert_eq!(l.join_name.text(), "manual-game");
        assert_eq!(l.join_password.text(), "pw");
    }

    #[test]
    fn installed_lobby_escape_hierarchy_search_enter_and_password_clear() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let (w, h) = (1920, 1080);
        let scale = h as f32 / 2160.;
        let me = CharacterRow { name: "Vexamara".into(), class: 1, level: 24, expansion: true, ..Default::default() };
        let bob = LobbyMember { user: "Bob*acc".into(), ..Default::default() };
        let members = [bob.clone()];
        let games = vec![
            GameRow { name: "cows-4".into(), players: 3, ..Default::default() },
            GameRow { name: "baal-12".into(), players: 7, ..Default::default() },
        ];
        let mut st = UiState::default();
        let mut lobby = Lobby::open(TAB_JOIN);
        let mut step = |lobby: &mut Lobby, inputs: &[crate::ui::Input], keys: &[TextKey], busy: bool| {
            let frame = LobbyFrame {
                character: &me,
                games: &games,
                details: None,
                max_difficulty: 1,
                busy,
                chat: ChatView::default(),
                friends: FriendsView::default(),
                ladder: LadderView::default(),
                members: &members,
                right_click: None,
            };
            let mut got = None;
            frames(&assets, &mut fonts, &mut st, inputs, w, h, |ui, i| {
                if let Some(e) = lobby.draw(ui, &l, &frame, if i == 0 { keys } else { &[] }) {
                    got = Some(e);
                }
            });
            got
        };

        // Escape dismisses member menu -> friends menu -> friends panel -> chat dropdown before exiting.
        lobby.members.menu = Some((bob, [100., 100.]));
        lobby.friends.open = true;
        lobby.friends.menu = Some(("Alice".into(), [100., 100.]));
        lobby.chat.channels_open = true;

        assert_eq!(step(&mut lobby, &[idle()], &[TextKey::Escape], false), None);
        assert!(lobby.members.menu.is_none() && lobby.friends.menu.is_some());
        assert_eq!(step(&mut lobby, &[idle()], &[TextKey::Escape], false), None);
        assert!(lobby.friends.menu.is_none() && lobby.friends.open);
        assert_eq!(step(&mut lobby, &[idle()], &[TextKey::Escape], false), None);
        assert!(!lobby.friends.open && lobby.chat.channels_open);
        assert_eq!(step(&mut lobby, &[idle()], &[TextKey::Escape], false), None);
        assert!(!lobby.chat.channels_open);
        assert_eq!(step(&mut lobby, &[idle()], &[TextKey::Escape], false), Some(LobbyEvent::Exit));

        // While busy, chat Enter does not emit Chat, while Escape still unfocuses chat.
        lobby.chat.focused = true;
        lobby.chat.input.set_text("hello");
        assert_eq!(step(&mut lobby, &[idle()], &[TextKey::Enter], true), None);
        assert_eq!(lobby.chat.input.text(), "hello");
        assert_eq!(step(&mut lobby, &[idle()], &[TextKey::Escape], true), None);
        assert!(!lobby.chat.focused);

        // Selecting row 0, typing a password, then selecting row 1 clears stale join_password.
        let list = l.join_game.get("GamesList").unwrap();
        let row_pt = |r: usize| [
            list.anchor[0] * w as f32 + (list.at[0] + 200.) * scale,
            list.anchor[1] * h as f32 + (list.at[1] + 54. * r as f32 + 27.) * scale,
        ];
        assert_eq!(step(&mut lobby, &click(row_pt(0)), &[], false), Some(LobbyEvent::Details("cows-4".into())));
        lobby.join_password.set_text("oldpw");
        assert_eq!(step(&mut lobby, &click(row_pt(1)), &[], false), Some(LobbyEvent::Details("baal-12".into())));
        assert_eq!(lobby.join_name.text(), "baal-12");
        assert!(lobby.join_password.is_empty(), "selecting a different game clears stale password");

        // Pressing Enter in SearchInput emits Filter rather than joining the previously selected game.
        lobby.focus = Lobby::field_focus_index(2);
        lobby.search.set_text("baal");
        assert_eq!(
            step(&mut lobby, &[idle()], &[TextKey::Enter], false),
            Some(LobbyEvent::Filter { difficulty: 1, search: "baal".into() }),
        );

        // Difficulty Left clears stale selection & matching join_name.
        lobby.focus = DIFFICULTY_FOCUS;
        assert_eq!(
            step(&mut lobby, &[idle()], &[TextKey::Left], false),
            Some(LobbyEvent::Filter { difficulty: 0, search: "baal".into() }),
        );
        assert_eq!(lobby.selected, None);
        assert!(lobby.join_name.is_empty());

        // Enter on Create tab with blank name redirects focus to GameNameInput (0).
        let mut create_lobby = Lobby::open(TAB_CREATE);
        create_lobby.focus = 1;
        assert_eq!(step(&mut create_lobby, &[idle()], &[TextKey::Enter], false), None);
        assert_eq!(create_lobby.focus, 0);
    }

    #[test]
    fn lobby_regions_preferences_refresh_and_game_row_helpers() {
        let mut lobby = Lobby::open(TAB_CREATE);
        lobby.game_name.set_text("baal-1");
        assert_eq!(lobby.selected_region_preference(), (None, false));
        let req = lobby.create_request().unwrap();
        assert_eq!((req.preferred_region, req.allow_community), (None, false));

        let us = RegionOption { id: Some("us-east".into()), label: "US East".into(), rtt_ms: Some(32), player_hosted: false, host_name: String::new(), free_seats: 40 };
        let eu = RegionOption { id: Some("eu-west".into()), label: "EU West".into(), rtt_ms: Some(115), player_hosted: false, host_name: String::new(), free_seats: 30 };
        let comm = RegionOption { id: Some("comm-1".into()), label: "EU Host".into(), rtt_ms: Some(64), player_hosted: true, host_name: "Deckard".into(), free_seats: 8 };

        lobby.set_regions(vec![RegionOption::auto(), us.clone(), comm.clone()]);
        assert_eq!(lobby.selected_region, 0);
        assert_eq!(lobby.selected_region_preference(), (None, false));

        lobby.selected_region = 1;
        assert_eq!(lobby.selected_region_preference(), (Some("us-east".into()), false));
        let req = lobby.create_request().unwrap();
        assert_eq!((req.preferred_region, req.allow_community), (Some("us-east".into()), false));

        lobby.selected_region = 2;
        assert_eq!(lobby.selected_region_preference(), (Some("comm-1".into()), true));
        let req = lobby.create_request().unwrap();
        assert_eq!((req.preferred_region, req.allow_community), (Some("comm-1".into()), true));

        // Catalog refresh reorders regions while preserving the selected id.
        lobby.set_regions(vec![RegionOption::auto(), us.clone(), eu.clone(), comm.clone()]);
        assert_eq!(lobby.selected_region, 3);
        assert_eq!(lobby.selected_region_preference(), (Some("comm-1".into()), true));

        // Removing the selected community node resets selection to 0 (Auto).
        lobby.set_regions(vec![RegionOption::auto(), us, eu]);
        assert_eq!(lobby.selected_region, 0);
        assert_eq!(lobby.selected_region_preference(), (None, false));

        // Out-of-bounds selected_region safely resolves to Auto.
        lobby.selected_region = 99;
        assert_eq!(lobby.selected_region_preference(), (None, false));

        // GameRow community badge & PingIndicator helpers.
        let official = GameRow { name: "cows-1".into(), players: 3, region_label: "US East".into(), ping_ms: Some(45), player_hosted: false, host_name: String::new() };
        assert_eq!(official.community_badge(), None);
        assert_eq!(official.display_title(), "cows-1");

        let community = GameRow { name: "chaos-9".into(), players: 5, region_label: "EU".into(), ping_ms: Some(120), player_hosted: true, host_name: "Cain".into() };
        assert_eq!(community.community_badge(), Some("[Community: Cain]".into()));
        assert_eq!(community.display_title(), "chaos-9 [Community: Cain]");

        let community_fallback = GameRow { name: "uber-1".into(), players: 2, region_label: "Asia".into(), ping_ms: None, player_hosted: true, host_name: String::new() };
        assert_eq!(community_fallback.community_badge(), Some("[Community: Asia]".into()));

        let community_default_host = GameRow { name: "test".into(), players: 1, player_hosted: true, ..Default::default() };
        assert_eq!(community_default_host.community_badge(), Some("[Community: Host]".into()));

        assert_eq!(GameRow::format_ping(None), None);
        assert_eq!(GameRow::format_ping(Some(0)), Some("0 ms".into()));
        assert_eq!(GameRow::format_ping(Some(142)), Some("142 ms".into()));

        let green = GameRow::ping_color(79);
        let yellow_lo = GameRow::ping_color(80);
        let yellow_hi = GameRow::ping_color(180);
        let red = GameRow::ping_color(181);
        assert!(green[1] > green[0] && green[1] > green[2], "ping < 80 should be green: {green:?}");
        assert_eq!(yellow_lo, yellow_hi);
        assert!(yellow_lo[0] > 0.8 && yellow_lo[1] > 0.7 && yellow_lo[2] < 0.5, "ping 80..=180 should be yellow: {yellow_lo:?}");
        assert!(red[0] > red[1] && red[0] > red[2], "ping > 180 should be red: {red:?}");
    }

    #[test]
    fn installed_lobby_region_selector_and_join_badges() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let (w, h) = (1920, 1080);
        let me = CharacterRow { name: "Vexamara".into(), class: 1, level: 24, expansion: true, ..Default::default() };
        let games = vec![
            GameRow { name: "cows-4".into(), players: 3, region_label: "US East".into(), ping_ms: Some(38), player_hosted: false, host_name: String::new() },
            GameRow { name: "baal run 12".into(), players: 7, region_label: "EU West".into(), ping_ms: Some(125), player_hosted: true, host_name: "Deckard".into() },
            GameRow { name: "trade".into(), players: 1, region_label: String::new(), ping_ms: Some(240), player_hosted: false, host_name: String::new() },
        ];
        let mut st = UiState::default();
        let mut lobby = Lobby::open(TAB_JOIN);
        lobby.set_regions(vec![
            RegionOption::auto(),
            RegionOption { id: Some("us-east".into()), label: "US East".into(), rtt_ms: Some(38), player_hosted: false, host_name: String::new(), free_seats: 50 },
            RegionOption { id: Some("comm-deckard".into()), label: "EU".into(), rtt_ms: Some(92), player_hosted: true, host_name: "Deckard".into(), free_seats: 8 },
        ]);

        let frame = LobbyFrame {
            character: &me,
            games: &games,
            details: None,
            max_difficulty: 2,
            busy: false,
            chat: ChatView::default(),
            friends: FriendsView::default(),
            ladder: LadderView::default(),
            members: &[],
            right_click: None,
        };
        let join_shot = frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        let _ = dump("lobby-join-regions.png", &join_shot, &fonts, w, h);

        lobby.tab = TAB_CREATE;
        lobby.game_name.set_text("baal-run");
        let mut field_rect = Rect::new(0., 0., 0., 0.);
        let closed_shot = frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            field_rect = create_region_rects(ui, &l.create_game).1;
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        let _ = dump("lobby-create-regions-closed.png", &closed_shot, &fonts, w, h);

        // Clicking the Region dropdown opens it without altering checkboxes.
        let before_options = lobby.create_options;
        frames(&assets, &mut fonts, &mut st, &click(field_rect.center()), w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        assert_eq!(st.open_dropdown, Some(region_dropdown_id(CREATE_REGION_SCOPE)));
        let open_shot = frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        let _ = dump("lobby-create-regions-open.png", &open_shot, &fonts, w, h);

        // Clicking row 2 (community host) selects it, closes dropdown, and does not toggle checkboxes underneath.
        let row2 = super::super::dropdown_list::row_rect(field_rect, 2, lobby.regions.len(), true);
        frames(&assets, &mut fonts, &mut st, &click(row2.center()), w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        assert_eq!(st.open_dropdown, None);
        assert_eq!(lobby.selected_region, 2);
        assert_eq!(lobby.create_options, before_options);

        let cb = l.create_game.get("CreateGameButton").unwrap();
        let mut cb_center = [0.; 2];
        frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            cb_center = tree::rect(ui, cb, [0., 0.]).center();
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        let mut created = None;
        frames(&assets, &mut fonts, &mut st, &click(cb_center), w, h, |ui, _| {
            if let Some(ev) = lobby.draw(ui, &l, &frame, &[]) {
                created = Some(ev);
            }
        });
        assert_eq!(
            created,
            Some(LobbyEvent::Create(NewGameRequest {
                name: "baal-run".into(),
                password: String::new(),
                description: String::new(),
                difficulty: 0,
                max_players: 8,
                level_difference: 0xff,
                preferred_region: Some("comm-deckard".into()),
                allow_community: true,
            }))
        );
    }

    #[test]
    fn installed_lobby_create_region_dropdown_suppresses_keys_and_blocks_lobby_tabs() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let (w, h) = (1920, 1080);
        let me = CharacterRow { name: "Vexamara".into(), class: 1, level: 24, expansion: true, ..Default::default() };
        let frame = LobbyFrame {
            character: &me,
            games: &[],
            details: None,
            max_difficulty: 2,
            busy: false,
            chat: ChatView::default(),
            friends: FriendsView::default(),
            ladder: LadderView::default(),
            members: &[],
            right_click: None,
        };
        let mut regions = vec![RegionOption::auto()];
        for i in 1..=32 {
            regions.push(RegionOption {
                id: Some(format!("region-{i:02}")),
                label: format!("Region {i:02}"),
                rtt_ms: Some(30 + i as u16),
                player_hosted: false,
                host_name: String::new(),
                free_seats: 20,
            });
        }
        let mut st = UiState::default();
        let mut lobby = Lobby::open(TAB_CREATE);
        lobby.set_regions(regions);
        lobby.game_name.set_text("baal-1");
        let region_did = region_dropdown_id(CREATE_REGION_SCOPE);

        let mut field_rect = Rect::new(0., 0., 0., 0.);
        let mut join_tab_center = [0.; 2];
        let mut tabs_bottom = 0f32;
        frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            field_rect = create_region_rects(ui, &l.create_game).1;
            let tabs = l.lobby.get("LobbyTabs").unwrap();
            let tab_size = crate::jsonc::xy_of(tabs.fields.get("tabSize"));
            let tab_pad = crate::jsonc::xy_of(tabs.fields.get("tabPadding"));
            let join_origin = tree::origin(ui, tabs, [tab_size[0] + tab_pad[0], tab_pad[1]]);
            let join_rect = Rect::new(join_origin[0], join_origin[1], ui.px(tab_size[0]), ui.px(tab_size[1]));
            join_tab_center = join_rect.center();
            tabs_bottom = join_rect.bottom();
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });

        frames(&assets, &mut fonts, &mut st, &click(field_rect.center()), w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        assert_eq!(st.open_dropdown, Some(region_did));

        // Capped list stays strictly inside the viewport and below LobbyTabs.
        let (layout, leaked_ev) = {
            let input = idle();
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
            let layout = super::super::region_dropdown_layout(&ui, field_rect, lobby.regions.len(), true);
            assert!(layout.list_rect.y >= ui.px(8.) - 0.01);
            assert!(layout.list_rect.y >= tabs_bottom, "open dropdown must not overlap LobbyTabs");
            let ev = lobby.draw(&mut ui, &l, &frame, &[TextKey::Char('x'), TextKey::Tab, TextKey::Enter]);
            for q in &ui.top.quads {
                assert!(q.dst[1] >= -0.01 && q.dst[1] + q.dst[3] <= h as f32 + 0.01);
            }
            (layout, ev)
        };
        assert_eq!(leaked_ev, None, "Enter/Tab/typing must not submit or edit while region dropdown is open");
        assert_eq!(lobby.game_name.text(), "baal-1");
        assert_eq!(lobby.focus, 0);
        assert_eq!(st.open_dropdown, Some(region_did));

        // Escape closes the open region dropdown without exiting the lobby.
        let mut esc_ev = None;
        frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            esc_ev = lobby.draw(ui, &l, &frame, &[TextKey::Escape]);
        });
        assert_eq!(esc_ev, None);
        assert_eq!(st.open_dropdown, None);

        // Clicking LobbyTabs (Join Game tab) while open closes dropdown without switching tabs.
        frames(&assets, &mut fonts, &mut st, &click(field_rect.center()), w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        assert_eq!(st.open_dropdown, Some(region_did));
        let mut tab_ev = None;
        frames(&assets, &mut fonts, &mut st, &click(join_tab_center), w, h, |ui, _| {
            if let Some(e) = lobby.draw(ui, &l, &frame, &[]) {
                tab_ev = Some(e);
            }
        });
        assert_eq!(tab_ev, None);
        assert_eq!(lobby.tab, TAB_CREATE, "clicking over LobbyTabs while region dropdown is open must not switch tabs");
        assert_eq!(st.open_dropdown, None);

        // Re-open, wheel-scroll to row 32, and select it.
        frames(&assets, &mut fonts, &mut st, &click(field_rect.center()), w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        let wheel_down = crate::ui::Input { cursor: layout.list_rect.center(), wheel: -40, dt: 1. / 60., ..Default::default() };
        frames(&assets, &mut fonts, &mut st, &[wheel_down], w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        let last_row = [layout.rows_rect.x + 30., layout.rows_rect.bottom() - layout.pitch * 0.5];
        frames(&assets, &mut fonts, &mut st, &click(last_row), w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        assert_eq!(lobby.selected_region, 32);
        assert_eq!(st.open_dropdown, None);
        assert_eq!(lobby.tab, TAB_CREATE);

        // Modal opening while region dropdown is open clears dropdown and emits zero top quads.
        frames(&assets, &mut fonts, &mut st, &click(field_rect.center()), w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        assert_eq!(st.open_dropdown, Some(region_did));
        lobby.show_message("Notice");
        {
            let input = idle();
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
            let _ = lobby.draw(&mut ui, &l, &frame, &[]);
            assert!(ui.top.quads.is_empty(), "modal must suppress region dropdown top-layer rendering");
        }
        assert_eq!(st.open_dropdown, None);
        frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[TextKey::Escape]);
        });
        assert!(lobby.message.is_none());

        // Enter once dropdown is closed emits Create with the scrolled selection and leaves dropdown closed.
        let mut created = None;
        frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            created = lobby.draw(ui, &l, &frame, &[TextKey::Enter]);
        });
        assert_eq!(st.open_dropdown, None);
        assert_eq!(
            created,
            Some(LobbyEvent::Create(NewGameRequest {
                name: "baal-1".into(),
                password: String::new(),
                description: String::new(),
                difficulty: 0,
                max_players: 8,
                level_difference: 0xff,
                preferred_region: Some("region-32".into()),
                allow_community: false,
            }))
        );
    }

    #[test]
    fn installed_join_game_row_4digit_ping_and_community_badge_do_not_collide() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let (w, h) = (1920, 1080);
        let list_i = l.join_game.index("GamesList").unwrap();
        let tpl = l.join_game.index_in(list_i, "Template").unwrap();
        let name_node = &l.join_game.nodes[l.join_game.index_in(tpl, "GameName").unwrap()];
        let count_node = &l.join_game.nodes[l.join_game.index_in(tpl, "PlayerCount").unwrap()];
        let g = GameRow {
            name: "WWWWWWWWWWWWWWW".into(),
            players: 8,
            region_label: "US East".into(),
            ping_ms: Some(9999),
            player_hosted: true,
            host_name: "LongHostName123".into(),
        };
        let mut st = UiState::default();
        let input = idle();
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
        let row_rect = tree::rect(&ui, &l.join_game.nodes[tpl], [0., 0.]);
        let name_r = {
            let mut r = tree::rect(&ui, name_node, [0., 0.]);
            r.w = (r.w - ui.px(68.)).max(0.);
            r
        };
        let count_r = tree::rect(&ui, count_node, [-64., 0.]);
        let count_w = ui.text_width("8", &count_node.style("style"));
        let ping_st = Style::new(Face::BlizzardGlobal, 15., GameRow::ping_color(9999)).align(HAlign::Right, VAlign::Center);
        let ping_w = ui.text_width("9999 ms", &ping_st);
        let dot_x = row_rect.right() - ui.px(6.) - ping_w - ui.px(5.) - ui.px(8.).max(4.);
        assert!(name_r.right() < count_r.x, "GameName/badge right {} must clear PlayerCount left {}", name_r.right(), count_r.x);
        assert!(count_r.x + count_w < dot_x, "PlayerCount right {} must clear 4-digit ping dot {}", count_r.x + count_w, dot_x);
        game_row(&mut ui, &l.join_game, Some(tpl), [0., 0.], &g);
        for q in &ui.list.quads {
            assert!(q.dst[0] >= row_rect.x - 1. && q.dst[0] + q.dst[2] <= row_rect.right() + 1., "row quad overflows row_rect: {:?}", q.dst);
        }
    }

    fn rects_overlap(a: Rect, b: Rect) -> bool {
        let i = a.intersect(&b);
        i.w > 0.5 && i.h > 0.5
    }

    fn label_screen_rect(ui: &Ui<'_>, n: &tree::Node, off: [f32; 2]) -> Rect {
        let text = n.str("text").map(|t| ui.assets.text(t)).unwrap_or_default();
        let style = n.style("style");
        let mut r = tree::rect(ui, n, off);
        if r.w == 0. {
            r.w = ui.text_width(&text, &style).max(ui.px(10.));
            r.x -= match style.h {
                HAlign::Center => r.w * 0.5,
                HAlign::Right => r.w,
                HAlign::Left => 0.,
            };
        }
        if r.h == 0. {
            r.h = ui.px(style.size * 1.6);
        }
        r
    }

    fn quad_label(tex: &crate::draw::Tex) -> &str {
        match tex {
            crate::draw::Tex::White => "White",
            crate::draw::Tex::Glyphs => "Glyphs",
            crate::draw::Tex::Sheet(s) | crate::draw::Tex::SheetNearest(s) => s.name.as_str(),
        }
    }

    #[test]
    fn installed_lobby_create_hides_terror_zones_when_unbound() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let (w, h) = (1920, 1080);
        let me = CharacterRow { name: "Vexamara".into(), class: 1, level: 24, expansion: true, ..Default::default() };
        let frame = LobbyFrame {
            character: &me,
            games: &[],
            details: None,
            max_difficulty: 2,
            busy: false,
            chat: ChatView::default(),
            friends: FriendsView::default(),
            ladder: LadderView::default(),
            members: &[],
            right_click: None,
        };
        let mut st = UiState::default();
        let mut lobby = Lobby::open(TAB_CREATE);
        lobby.game_name.set_text("tz-check");

        let bg_sheet = l.create_game.get("Background").and_then(|n| n.str("filename")).and_then(|f| assets.sheet(f));
        let is_bg = |q: &crate::draw::Quad| {
            matches!((bg_sheet.as_ref(), q.tex.sheet()), (Some(bg), Some(s)) if std::sync::Arc::ptr_eq(bg, s))
        };
        let tz_idx = l.create_game.index("DesecratedZonesCheckbox").expect("DesecratedZonesCheckbox");
        let tz_node = &l.create_game.nodes[tz_idx];
        let tz_label_idx = l.create_game.index_in(tz_idx, "ToggleDescriptionText").expect("ToggleDescriptionText child");
        let tz_label_node = &l.create_game.nodes[tz_label_idx];
        let friends_node = l.create_game.get("AllowBnetFriendsJoinCheckbox").expect("AllowBnetFriendsJoinCheckbox");
        let spacing_node = l.create_game.get("ItemSpacingCheckbox").expect("ItemSpacingCheckbox");
        let create_btn = l.create_game.get("CreateGameButton").expect("CreateGameButton");

        // Without regions, no panel widget quad or glyph intersects DesecratedZonesCheckbox or ToggleDescriptionText.
        let (tz_rect, tz_label_rect, friends_rect, spacing_rect, region_label_rect, region_field_rect, create_btn_rect) = {
            let input = idle();
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
            let tz_rect = tree::rect(&ui, tz_node, [0., 0.]);
            let tz_label_rect = label_screen_rect(&ui, tz_label_node, [0., 0.]);
            let friends_rect = tree::rect(&ui, friends_node, [0., 0.]);
            let spacing_rect = tree::rect(&ui, spacing_node, [0., 0.]);
            let (region_label_rect, region_field_rect) = create_region_rects(&ui, &l.create_game);
            let create_btn_rect = tree::rect(&ui, create_btn, [0., 0.]);
            let ev = lobby.draw_create(&mut ui, &l.create_game, &frame, None);
            assert_eq!(ev, None);
            for q in ui.list.quads.iter().filter(|q| !is_bg(q)) {
                let qr = Rect::new(q.dst[0], q.dst[1], q.dst[2], q.dst[3]);
                assert!(
                    !rects_overlap(qr, tz_rect),
                    "quad {qr:?} ({}) unexpectedly intersects hidden DesecratedZonesCheckbox {tz_rect:?}",
                    quad_label(&q.tex),
                );
                assert!(
                    !rects_overlap(qr, tz_label_rect),
                    "quad {qr:?} ({}) unexpectedly intersects hidden ToggleDescriptionText {tz_label_rect:?}",
                    quad_label(&q.tex),
                );
            }
            (tz_rect, tz_label_rect, friends_rect, spacing_rect, region_label_rect, region_field_rect, create_btn_rect)
        };

        // With regions populated, DesecratedZonesCheckbox stays hidden and zero glyphs intersect its checkbox or label.
        lobby.set_regions(vec![
            RegionOption { id: Some("us-east".into()), label: "US East".into(), rtt_ms: Some(30), player_hosted: false, host_name: String::new(), free_seats: 20 },
            RegionOption { id: Some("eu".into()), label: "Europe".into(), rtt_ms: Some(90), player_hosted: false, host_name: String::new(), free_seats: 20 },
        ]);
        {
            let input = idle();
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
            let ev = lobby.draw_create(&mut ui, &l.create_game, &frame, None);
            assert_eq!(ev, None);
            for q in ui.list.quads.iter().filter(|q| !is_bg(q)) {
                let qr = Rect::new(q.dst[0], q.dst[1], q.dst[2], q.dst[3]);
                assert!(
                    !rects_overlap(qr, tz_rect),
                    "quad {qr:?} ({}) unexpectedly intersects hidden DesecratedZonesCheckbox {tz_rect:?}",
                    quad_label(&q.tex),
                );
                let inside_region_field = qr.x >= region_field_rect.x - 0.5
                    && qr.y >= region_field_rect.y - 0.5
                    && qr.right() <= region_field_rect.right() + 0.5
                    && qr.bottom() <= region_field_rect.bottom() + 0.5;
                if matches!(q.tex, crate::draw::Tex::Glyphs) || !inside_region_field {
                    assert!(
                        !rects_overlap(qr, tz_label_rect),
                        "quad {qr:?} ({}) unexpectedly intersects hidden ToggleDescriptionText {tz_label_rect:?}",
                        quad_label(&q.tex),
                    );
                }
            }
        }

        // Clicking DesecratedZonesCheckbox while unbound emits no event and leaves create_options untouched.
        let before_options = lobby.create_options;
        let mut click_ev = None;
        frames(&assets, &mut fonts, &mut st, &click(tz_rect.center()), w, h, |ui, _| {
            if let Some(ev) = lobby.draw(ui, &l, &frame, &[]) {
                click_ev = Some(ev);
            }
        });
        assert_eq!(click_ev, None);
        assert_eq!(lobby.create_options, before_options);

        // Remaining Create Game controls have non-overlapping rects and stay interactive.
        let controls = [
            ("AllowBnetFriendsJoinCheckbox", friends_rect),
            ("ItemSpacingCheckbox", spacing_rect),
            ("RegionLabel", region_label_rect),
            ("RegionField", region_field_rect),
            ("CreateGameButton", create_btn_rect),
        ];
        for i in 0..controls.len() {
            for j in (i + 1)..controls.len() {
                assert!(
                    !rects_overlap(controls[i].1, controls[j].1),
                    "{} ({:?}) overlaps {} ({:?})",
                    controls[i].0,
                    controls[i].1,
                    controls[j].0,
                    controls[j].1,
                );
            }
        }
        frames(&assets, &mut fonts, &mut st, &click(friends_rect.center()), w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        frames(&assets, &mut fonts, &mut st, &click(spacing_rect.center()), w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        assert_eq!(lobby.create_options, [false, false]);

        frames(&assets, &mut fonts, &mut st, &click(region_field_rect.center()), w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        assert_eq!(st.open_dropdown, Some(region_dropdown_id(CREATE_REGION_SCOPE)));
        let row1 = super::super::dropdown_list::row_rect(region_field_rect, 1, lobby.regions.len(), true);
        frames(&assets, &mut fonts, &mut st, &click(row1.center()), w, h, |ui, _| {
            let _ = lobby.draw(ui, &l, &frame, &[]);
        });
        assert_eq!(lobby.selected_region, 1);

        let mut created = None;
        frames(&assets, &mut fonts, &mut st, &click(create_btn_rect.center()), w, h, |ui, _| {
            if let Some(ev) = lobby.draw(ui, &l, &frame, &[]) {
                created = Some(ev);
            }
        });
        assert!(matches!(created, Some(LobbyEvent::Create(_))));

        // Bound zones: draws checkbox + label and toggles on eligible difficulty (Normal), disabled on Nightmare.
        let mut pref = true;
        let mask = [true, false, true];
        lobby.difficulty = 0;
        {
            let input = idle();
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
            let _ = lobby.draw_create(&mut ui, &l.create_game, &frame, Some((mask, &mut pref)));
            let has_box = ui.list.quads.iter().any(|q| !is_bg(q) && !matches!(q.tex, crate::draw::Tex::Glyphs) && rects_overlap(Rect::new(q.dst[0], q.dst[1], q.dst[2], q.dst[3]), tz_rect));
            let has_label = ui.list.quads.iter().any(|q| matches!(q.tex, crate::draw::Tex::Glyphs) && rects_overlap(Rect::new(q.dst[0], q.dst[1], q.dst[2], q.dst[3]), tz_label_rect));
            assert!(has_box, "bound zones must draw DesecratedZonesCheckbox");
            assert!(has_label, "bound zones must draw ToggleDescriptionText");
        }
        frames(&assets, &mut fonts, &mut st, &click(tz_rect.center()), w, h, |ui, _| {
            let _ = lobby.draw_with_zone_choice(ui, &l, &frame, &[], Some((mask, &mut pref)));
        });
        assert!(!pref, "clicking bound DesecratedZonesCheckbox on eligible Normal toggles preference");

        lobby.difficulty = 1;
        frames(&assets, &mut fonts, &mut st, &click(tz_rect.center()), w, h, |ui, _| {
            let _ = lobby.draw_with_zone_choice(ui, &l, &frame, &[], Some((mask, &mut pref)));
        });
        assert!(!pref, "ineligible Nightmare keeps DesecratedZonesCheckbox disabled");
    }

    #[test]
    fn installed_lobby_join_hides_terror_zone_filter_and_indicator() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let (w, h) = (1920, 1080);
        let me = CharacterRow { name: "Vexamara".into(), class: 1, level: 24, expansion: true, ..Default::default() };
        let games = vec![
            GameRow { name: "cows-4".into(), players: 3, ..Default::default() },
            GameRow { name: "baal-12".into(), players: 7, ..Default::default() },
        ];
        let details = GameDetailsRow {
            name: "cows-4".into(),
            elapsed_s: 120,
            level_range: Some((10, 40)),
            description: "normal cows".into(),
            players: vec![("Vexamara".into(), 1, 24)],
        };
        let frame = LobbyFrame {
            character: &me,
            games: &games,
            details: Some(&details),
            max_difficulty: 2,
            busy: false,
            chat: ChatView::default(),
            friends: FriendsView::default(),
            ladder: LadderView::default(),
            members: &[],
            right_click: None,
        };
        let mut st = UiState::default();
        let mut lobby = Lobby::open(TAB_JOIN);
        lobby.selected = Some("cows-4".into());

        let bg_sheet = l.join_game.get("Background").and_then(|n| n.str("filename")).and_then(|f| assets.sheet(f));
        let is_bg = |q: &crate::draw::Quad| {
            matches!((bg_sheet.as_ref(), q.tex.sheet()), (Some(bg), Some(s)) if std::sync::Arc::ptr_eq(bg, s))
        };
        let filter_idx = l.join_game.index("DesecratedCheckbox").expect("DesecratedCheckbox");
        let filter_node = &l.join_game.nodes[filter_idx];
        let filter_children: Vec<&tree::Node> = l.join_game.nodes[filter_idx + 1..]
            .iter()
            .take_while(|n| n.depth > filter_node.depth)
            .collect();
        let list_idx = l.join_game.index("GamesList").expect("GamesList");
        let tpl_idx = l.join_game.index_in(list_idx, "Template").expect("Template");
        let ind_idx = l.join_game.index_in(tpl_idx, "DesecratedIndicator").expect("DesecratedIndicator");
        let ind_node = &l.join_game.nodes[ind_idx];
        let ind_sheet = ind_node.str("filename").and_then(|f| assets.sheet(f));

        let filter_rect = {
            let input = idle();
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h);
            let filter_rect = tree::rect(&ui, filter_node, [0., 0.]);
            let child_rects: Vec<Rect> = filter_children.iter().map(|c| label_screen_rect(&ui, c, [0., 0.])).collect();
            let ev = lobby.draw_join(&mut ui, &l.join_game, &frame);
            assert_eq!(ev, None);
            for q in ui.list.quads.iter().filter(|q| !is_bg(q)) {
                let qr = Rect::new(q.dst[0], q.dst[1], q.dst[2], q.dst[3]);
                assert!(
                    !rects_overlap(qr, filter_rect),
                    "quad {qr:?} ({}) unexpectedly intersects hidden DesecratedCheckbox {filter_rect:?}",
                    quad_label(&q.tex),
                );
                for cr in &child_rects {
                    assert!(
                        !rects_overlap(qr, *cr),
                        "quad {qr:?} ({}) unexpectedly intersects hidden DesecratedCheckbox child {cr:?}",
                        quad_label(&q.tex),
                    );
                }
                if let (Some(sheet), Some(qsheet)) = (ind_sheet.as_ref(), q.tex.sheet()) {
                    assert!(
                        !std::sync::Arc::ptr_eq(sheet, qsheet),
                        "DesecratedIndicator sprite must not be drawn in Join Game rows",
                    );
                }
            }
            filter_rect
        };

        let mut click_ev = None;
        frames(&assets, &mut fonts, &mut st, &click(filter_rect.center()), w, h, |ui, _| {
            if let Some(ev) = lobby.draw(ui, &l, &frame, &[]) {
                click_ev = Some(ev);
            }
        });
        assert_eq!(click_ev, None);
    }
}
