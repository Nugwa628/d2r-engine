//! Character create without the 3D scene: `charactercreatepanelhd.json`.
//!
//! SOURCE (installed layout): the class areas are the `HDCharacterSelectorWidget` rects; Title `@strSelectHeroClass`;
//! InfoContainer `ClassTitle` and `ClassDescription`; InputContainer `NameLabel`, `InputBackground`
//! (`FrontEnd_CharNameEntry`), `InputText` (`maxStringLength` 15, `alwaysAcceptsKeyInput`), `HardcoreCheckbox` and
//! `LadderToggle` (`ToggleButtonWidget`); `ToMainMenu` `@UIBack`; `ToGame` `@UICreate`; the game version dropdown
//! (`gameVersionNames` `@Classic`, `@Expansion`, and `@RotWLong` when `rotw_enabled` is true) opening upwards (`expandUpwards`).
//! The class description keys are the classic ones (`strAmazonDesc` ... `strAssDesc`).
//!
//! Viewer-authored in place of the 3D figures (marked so on the wiki): each class area shows its installed class
//! name at its foot in the ClassTitle style, bright when hovered or chosen. A host that draws the 3D stage turns
//! them off (`class_labels`).
//! SOURCE: `ToggleLegacy` is drawn in its disabled frame (UNRESOLVED: there is no legacy renderer to switch to);
//! `GameVersionInfoButton` is drawn (its tooltip `@CharacterGameVersionTooltip` is not drawn yet). The Warlock area
//! is shown: the installed data has 8 classes (class 7 `war`); whether the realm creates one is the server's answer.
//! SOURCE: the toggles queue their layout sounds ([`tree::toggle`]).
//! HYPOTHESIS: choosing a class queues `cursor_<class>_select_hd`, leaving one `cursor_<class>_deselect_hd`
//! (sounds.txt rows; nothing in the installed layouts names them). The Necromancer's and Sorceress's
//! `CharSel_Selected` state loop (`audioId`, SOURCE state machines) belongs to the 3D stage host.
//! HYPOTHESIS: Create needs a class and a name of 2 or more characters (2..15: Arreat Summit realm FAQ https://classic.battle.net/diablo2exp/faq/realms.shtml;
//! PvPGN `d2char_check_charname` checks the same length).
//! HYPOTHESIS: Ladder and Hardcore start off and Expansion is the default version.

use super::text_input::{Charset, TextEvent, TextInput, TextKey};
use super::tree::{self, Tree};
use super::{walk, CLASS_DESCRIPTIONS, CLASS_KEYS, Layouts};
use crate::draw::Rect;
use crate::ui::{id, Ui};

pub const FILE: &str = "charactercreatepanelhd.json";
const HIDDEN: &[&str] = &[
    "Camera", "UpsellDescription", "UpsellButton", "LoadingScreen",
];
const HIDDEN_OFFLINE: &[&str] = &[
    "Camera", "UpsellDescription", "UpsellButton", "LoadingScreen", "LadderToggle",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreateEvent {
    Back,
    Create(NewCharacter),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCharacter {
    pub name: String,
    /// MCP class, Amazon = 0
    pub class: u8,
    pub hardcore: bool,
    pub ladder: bool,
    pub expansion: bool,
    pub rotw: bool,
}

/// Rollback switch for Character Create/Delete & Lobby Join-Game polish
/// (`D2R_REALM_POLISH=0` disables).
pub fn realm_polish_on() -> bool {
    std::env::var("D2R_REALM_POLISH").map_or(true, |v| v.trim() != "0")
}

/// Validates a Battle.net / PvPGN character name (2..=15 chars, ASCII letters with at most
/// one non-leading, non-trailing separator `-`, `_`, or `.`). Arreat Summit realm FAQ https://classic.battle.net/diablo2exp/faq/realms.shtml:
/// 2..15 letters with one `-` or `_`, not first or last; the `.` is PvPGN's (`d2char_check_charname`).
pub fn validate_character_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("Enter a character name (2-15 letters).");
    }
    let chars: Vec<char> = name.chars().collect();
    if chars.len() < 2 {
        return Err("Character name must be at least 2 characters.");
    }
    if chars.len() > 15 {
        return Err("Character name cannot exceed 15 characters.");
    }
    if !chars[0].is_ascii_alphabetic() {
        return Err("Character name must start with a letter.");
    }
    if !chars[chars.len() - 1].is_ascii_alphabetic() {
        return Err("Character name must end with a letter.");
    }
    let mut seps = 0usize;
    let mut prev_sep = false;
    for &c in &chars {
        if c.is_ascii_alphabetic() {
            prev_sep = false;
        } else if matches!(c, '-' | '_' | '.') {
            if prev_sep {
                return Err("Separators cannot be adjacent.");
            }
            seps += 1;
            if seps > 1 {
                return Err("Character name may contain at most one separator.");
            }
            prev_sep = true;
        } else {
            return Err("Only letters, '-', '_', and '.' are allowed.");
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct CharacterCreate {
    pub class: Option<u8>,
    pub name: TextInput,
    pub hardcore: bool,
    pub ladder: bool,
    /// 0 Classic, 1 Expansion, 2 Reign of the Warlock (when `rotw_enabled` is true)
    pub version: usize,
    /// the viewer-authored class names at the area feet (off when the host draws the 3D heroes)
    pub class_labels: bool,
    /// Inline validation feedback shown after a rejected Enter or invalid name entry.
    pub validation_error: Option<String>,
    /// Offline TCP/IP creation: hides Ladder (offline characters are never Ladder).
    pub offline: bool,
    /// Native 3.4 Reign of the Warlock creation: offers `@RotWLong` as version 2 and gates classes by version.
    pub rotw_enabled: bool,
    pub classic_enabled: bool,
}

impl CharacterCreate {
    /// The looping sound of the chosen class while it stays chosen.
    /// SOURCE (installed state machines): the Necromancer's and Sorceress's `CharSel_Selected` states carry `audioId`
    /// `cursor_necro_selected_loop_hd` / `cursor_sorceress_selected_loop_hd` (sounds.txt Loop 1, Fade In 50); the other
    /// classes' select states have none, and sounds.txt has no other `_selected_loop` row.
    /// HYPOTHESIS: it starts when the class is chosen (the state follows the intro clip; its fade in covers the start).
    pub fn selected_loop(&self) -> Option<&'static str> {
        match CLASS_KEYS.get(usize::from(self.class?)).copied()? {
            "Necromancer" => Some("cursor_necro_selected_loop_hd"),
            "Sorceress" => Some("cursor_sorceress_selected_loop_hd"),
            _ => None,
        }
    }
}

impl Default for CharacterCreate {
    fn default() -> Self {
        Self {
            class: None,
            name: TextInput::new(15, false).with_charset(Charset::CharacterName),
            hardcore: false,
            ladder: false,
            version: 1,
            class_labels: true,
            validation_error: None,
            offline: false,
            rotw_enabled: false,
            classic_enabled: true,
        }
    }
}

impl CharacterCreate {
    pub fn version_keys(&self) -> &'static [&'static str] {
        match (self.classic_enabled, self.rotw_enabled) {
            (true, true) => &["@Classic", "@Expansion", "@RotWLong"],
            (true, false) => &["@Classic", "@Expansion"],
            (false, true) => &["@Expansion", "@RotWLong"],
            (false, false) => &["@Expansion"],
        }
    }

    /// Maximum selectable class ID for a game version index when `rotw_enabled` is true:
    /// `0` Classic -> `0..=4` (Amazon..Barbarian),
    /// `1` Expansion -> `0..=6` (Amazon..Assassin),
    /// `2` Reign of the Warlock -> `0..=7` (Amazon..Warlock).
    pub fn max_class_for_version(version: usize) -> u8 {
        match version {
            0 => 4,
            1 => 6,
            _ => 7,
        }
    }

    /// Whether `class` is selectable for the current `rotw_enabled` flag and `version`.
    pub fn class_allowed(&self, class: u8) -> bool {
        if self.rotw_enabled {
            class <= Self::max_class_for_version(self.version.min(2))
        } else {
            !(self.version >= 2 && class == 7)
        }
    }

    pub fn clamp_version_and_class(&mut self) {
        if !self.classic_enabled && self.version == 0 {
            self.version = 1;
        }
        if !self.rotw_enabled {
            if self.version >= 2 {
                self.version = 1;
                if self.class == Some(7) {
                    self.class = None;
                }
            }
        } else {
            if self.version > 2 {
                self.version = 2;
            }
            let max = Self::max_class_for_version(self.version);
            if self.class.is_some_and(|c| c > max) {
                self.class = None;
            }
        }
    }

    pub fn can_create(&self) -> bool {
        let class_ok = self.class.is_some_and(|c| self.class_allowed(c));
        if realm_polish_on() {
            class_ok && validate_character_name(self.name.text()).is_ok()
        } else {
            class_ok && self.name.len() >= 2
        }
    }

    /// Exact human-readable reason why Create is currently disabled, if any.
    pub fn validation_hint(&self) -> Option<&'static str> {
        if !self.class.is_some_and(|c| self.class_allowed(c)) {
            return Some("Select a hero class first.");
        }
        validate_character_name(self.name.text()).err()
    }

    // Warlock eligibility belongs to the host's separate ruleset gate.
    fn expansion_only(&self) -> bool {
        matches!(self.class, Some(5 | 6))
    }

    fn request(&self) -> Option<CreateEvent> {
        let class = self.class?;
        let min_version = usize::from(!self.classic_enabled);
        let max_version = if self.rotw_enabled { 2 } else { 1 };
        let version = self.version.clamp(min_version, max_version);
        let ladder = if self.offline { false } else { self.ladder };
        self.can_create().then(|| {
            CreateEvent::Create(NewCharacter {
                name: self.name.text().to_string(),
                class,
                hardcore: self.hardcore,
                ladder,
                expansion: version >= 1,
                rotw: self.rotw_enabled && version == 2,
            })
        })
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, l: &Layouts, busy: bool, keys: &[TextKey]) -> Option<CreateEvent> {
        let t: &Tree = &l.create;
        let mut out = None;
        let polish = realm_polish_on();
        self.clamp_version_and_class();
        if self.offline {
            self.ladder = false;
        }
        if self.expansion_only() {
            self.version = 1;
        }
        // keys: the name field always takes them (alwaysAcceptsKeyInput)
        for &k in keys {
            let before = self.name.text().to_string();
            match self.name.apply(k, &[]) {
                Some(TextEvent::Submit) if !busy => {
                    if let Some(req) = self.request() {
                        self.validation_error = None;
                        out = Some(req).or(out);
                    } else if polish {
                        self.validation_error = self.validation_hint().map(str::to_string);
                    }
                }
                Some(TextEvent::Escape) => out = Some(CreateEvent::Back),
                _ => {
                    if polish && self.name.text() != before {
                        self.validation_error = if self.name.is_empty() {
                            None
                        } else {
                            validate_character_name(self.name.text()).err().map(str::to_string)
                        };
                    }
                }
            }
        }
        let max_len = t.get("InputText").and_then(|n| n.num("maxStringLength")).unwrap_or(15.) as usize;
        self.name.max_chars = max_len;
        let versions: Vec<String> = self.version_keys().iter().map(|k| ui.assets.text(k)).collect();
        let over_version = t.get("GameVersionDropdown").is_some_and(|n| {
            let field = tree::rect(ui, n, [0., 0.]);
            let up = n.fields.get("expandUpwards").and_then(|v| v.as_bool()) == Some(true);
            field.contains(ui.input.cursor)
                || (ui.st.open_dropdown == Some(id(&["frontend/create", &n.name]))
                    && super::dropdown_list::list_rect(field, versions.len(), up).contains(ui.input.cursor))
        });
        let class_title_style = t.get("ClassTitle").map(|n| n.style("style"));
        let hidden = if self.offline { HIDDEN_OFFLINE } else { HIDDEN };
        let version_id = id(&["frontend/create", "GameVersionDropdown"]);
        let version_enabled = !busy && versions.len() > 1 && t.get("GameVersionDropdown").is_some();
        if !version_enabled && ui.st.open_dropdown == Some(version_id) {
            ui.st.open_dropdown = None;
        }
        let version_dropdown_open = !ui.pointer_blocked() && ui.st.open_dropdown == Some(version_id);
        let mut widget = |ui: &mut Ui<'_>, n: &tree::Node| {
            if n.kind == "HDCharacterSelectorWidget" {
                let Some(class) = CLASS_KEYS.iter().position(|k| *k == n.name) else { return true };
                let class_allowed = self.class_allowed(class as u8);
                let r = tree::rect(ui, n, [0., 0.]);
                let resp = ui.interact(id(&["frontend/create/class", &n.name]), r, !busy && class_allowed && !over_version);
                if resp.clicked && self.class != Some(class as u8) {
                    // HYPOTHESIS (sounds.txt rows `cursor_<class>_select` / `_deselect`, classic index 17 to 26 and
                    // 4707 to 4710, redirected to the `_hd` rows; no layout names them): the chosen class's select
                    // cue, the left one's deselect cue
                    if let Some(prev) = self.class {
                        ui.sounds.push(format!("cursor_{}_deselect_hd", CLASS_KEYS[prev as usize].to_ascii_lowercase()));
                    }
                    ui.sounds.push(format!("cursor_{}_select_hd", CLASS_KEYS[class].to_ascii_lowercase()));
                    self.class = Some(class as u8);
                    if self.expansion_only() {
                        self.version = 1;
                    }
                    if polish && self.validation_error.as_deref() == Some("Select a hero class first.") {
                        self.validation_error = None;
                    }
                }
                if let (Some(mut st), true) = (class_title_style, self.class_labels) {
                    let chosen = self.class == Some(class as u8);
                    st.h = crate::text::HAlign::Center;
                    if !class_allowed {
                        st.color = [st.color[0] * 0.30, st.color[1] * 0.30, st.color[2] * 0.30, st.color[3] * 0.6];
                    } else if !(chosen || resp.hovered) {
                        st.color = [st.color[0] * 0.55, st.color[1] * 0.55, st.color[2] * 0.55, st.color[3]];
                    }
                    let label = ui.assets.text(&format!("@{}", CLASS_KEYS[class]));
                    // fit the label to the area's width (the areas are 330 to 400 units wide)
                    let width = ui.text_width(&label, &st);
                    if width > r.w * 0.9 {
                        st.size *= r.w * 0.9 / width;
                    }
                    ui.text(&label, &st, Rect::new(r.x, r.y + r.h - ui.px(160.), r.w, ui.px(60.)));
                }
                return true;
            }
            match n.name.as_str() {
                "ClassTitle" => {
                    if let Some(c) = self.class {
                        let text = ui.assets.text(&format!("@{}", CLASS_KEYS[c as usize]));
                        tree::label(ui, n, [0., 0.], &text);
                    }
                    true
                }
                "ClassDescription" => {
                    if let Some(c) = self.class {
                        let text = ui.assets.text(&format!("@{}", CLASS_DESCRIPTIONS[c as usize]));
                        super::wrapped_label(ui, n, [0., 0.], &text);
                    }
                    true
                }
                "InputText" => {
                    let r = tree::rect(ui, n, [0., 0.]);
                    let st = super::input_style(n);
                    let hint = [st.color[0], st.color[1], st.color[2], 0.5];
                    self.name.draw(ui, r, &st, true, hint, &[]);
                    if polish && let Some(err) = &self.validation_error {
                        let mut err_st = st.clone();
                        err_st.size = (st.size * 0.72).max(18.);
                        err_st.color = [1.0, 0.32, 0.28, 1.0];
                        err_st.h = crate::text::HAlign::Center;
                        let err_r = Rect::new(r.x - ui.px(120.), r.bottom() + ui.px(8.), r.w + ui.px(240.), ui.px(36.));
                        ui.text(err, &err_st, err_r);
                    }
                    true
                }
                "HardcoreCheckbox" => {
                    if tree::toggle(ui, "frontend/create", n, [0., 0.], self.hardcore, !busy) {
                        self.hardcore = !self.hardcore;
                    }
                    true
                }
                "LadderToggle" => {
                    if !self.offline && tree::toggle(ui, "frontend/create", n, [0., 0.], self.ladder, !busy) {
                        self.ladder = !self.ladder;
                    }
                    true
                }
                "ToggleLegacy" => {
                    // UNRESOLVED: no legacy renderer; the button shows its disabled frame
                    let _ = tree::button(ui, "frontend/create", n, [0., 0.], false);
                    true
                }
                "GameVersionInfoButton" => {
                    let mut img = n.clone();
                    img.kind = "ImageWidget".into();
                    tree::draw_static(ui, &img, [0., 0.]);
                    true
                }
                "GameVersionDropdown" => {
                    if !version_enabled && ui.st.open_dropdown == Some(id(&["frontend/create", &n.name])) {
                        ui.st.open_dropdown = None;
                    }
                    let min_version = usize::from(!self.classic_enabled);
                    let mut idx = self.version.saturating_sub(min_version).min(versions.len().saturating_sub(1));
                    if tree::dropdown(ui, "frontend/create", n, [0., 0.], &mut idx, &versions, version_enabled) {
                        self.version = idx + min_version;
                        self.clamp_version_and_class();
                    }
                    true
                }
                "ToMainMenu" => {
                    if tree::button(ui, "frontend/create", n, [0., 0.], !busy) {
                        out = Some(CreateEvent::Back);
                    }
                    true
                }
                "ToGame" => {
                    if tree::button(ui, "frontend/create", n, [0., 0.], !busy && self.can_create()) {
                        out = self.request();
                    }
                    true
                }
                _ => false,
            }
        };
        walk(ui, t, [0., 0.], hidden, |ui, _, n| {
            // the open list is drawn over widgets walked before it; the dropdown itself must not be wrapped
            if version_dropdown_open && n.name != "GameVersionDropdown" {
                ui.with_pointer_blocked(true, |ui| widget(ui, n))
            } else {
                widget(ui, n)
            }
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{click, dump, frames, idle, installed};
    use super::*;
    use crate::ui::UiState;

    /// Only the Necromancer and the Sorceress loop while chosen (their state machines' `audioId`).
    #[test]
    fn chosen_class_loops() {
        let mut c = CharacterCreate::default();
        assert_eq!(c.selected_loop(), None);
        let at = |k: &str| CLASS_KEYS.iter().position(|c| *c == k).unwrap() as u8;
        c.class = Some(at("Necromancer"));
        assert_eq!(c.selected_loop(), Some("cursor_necro_selected_loop_hd"));
        c.class = Some(at("Sorceress"));
        assert_eq!(c.selected_loop(), Some("cursor_sorceress_selected_loop_hd"));
        for k in CLASS_KEYS.iter().filter(|k| !matches!(**k, "Necromancer" | "Sorceress")) {
            c.class = Some(at(k));
            assert_eq!(c.selected_loop(), None, "{k}");
        }
    }

    #[test]
    fn classic_create_requests_respect_class_and_offline_ladder() {
        for offline in [false, true] {
            for class in 0..=7 {
                let mut screen = CharacterCreate { class: Some(class), version: 0, offline, ladder: true, hardcore: true, ..Default::default() };
                screen.name.set_text("Willow");
                // Even a stale Classic draft must submit Expansion for Druid and Assassin.
                // The host handles Warlock availability separately.
                for version in [0, 1] {
                    screen.version = version;
                    assert_eq!(screen.request(), Some(CreateEvent::Create(NewCharacter {
                        name: "Willow".into(), class, ladder: !offline, hardcore: true,
                        expansion: version == 1 || matches!(class, 5 | 6 | 7),
                        rotw: false,
                    })));
                }
            }
        }
    }

    #[test]
    fn installed_classic_create_locks_and_releases_the_version() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).unwrap();
        let mut st = UiState::default();
        let mut rect = |name: &str| {
            let input = idle();
            let ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
            tree::rect(&ui, l.create.get(name).unwrap(), [0., 0.])
        };
        let field = rect("GameVersionDropdown");
        let up = l.create.get("GameVersionDropdown").unwrap().fields.get("expandUpwards").and_then(|v| v.as_bool()) == Some(true);
        let classic = super::super::dropdown_list::row_rect(field, 0, 2, up).center();
        let submit = rect("ToGame").center();
        let base = rect("Sorceress").center();
        let classes = [(5, rect("Druid").center()), (6, rect("Assassin").center())];
        let mut run = |screen: &mut CharacterCreate, st: &mut UiState, inputs: &[crate::ui::Input], busy, keys: &[TextKey]| {
            let mut events = Vec::new();
            frames(&assets, &mut fonts, st, inputs, 1920, 1080, |ui, _| {
                events.extend(screen.draw(ui, &l, busy, keys));
            });
            events
        };
        for (class, area) in classes {
            let mut screen = CharacterCreate::default();
            screen.name.set_text("Willow");
            run(&mut screen, &mut st, &click(field.center()), false, &[]);
            assert!(st.open_dropdown.is_some());
            run(&mut screen, &mut st, &click(classic), true, &[]);
            assert_eq!(screen.version, 1);
            assert!(st.open_dropdown.is_none());
            run(&mut screen, &mut st, &click(field.center()), false, &[]);
            run(&mut screen, &mut st, &click(classic), false, &[]);
            // The Classic row overlaps the Druid hit area at this resolution.
            assert_eq!((screen.class, screen.version), (None, 0));
            run(&mut screen, &mut st, &click(area), true, &[]);
            assert_eq!((screen.class, screen.version), (None, 0));
            run(&mut screen, &mut st, &click(area), false, &[]);
            assert_eq!((screen.class, screen.version), (Some(class), 1));
            run(&mut screen, &mut st, &click(field.center()), false, &[]);
            assert!(st.open_dropdown.is_none());
            let clicked = run(&mut screen, &mut st, &click(submit), false, &[]);
            screen.version = 0;
            let events = run(&mut screen, &mut st, &[idle()], false, &[TextKey::Enter]);
            assert_eq!(screen.version, 1);
            assert_eq!(clicked, events);
            assert_eq!(events, vec![CreateEvent::Create(NewCharacter {
                name: "Willow".into(), class, expansion: true, hardcore: false, ladder: false, rotw: false,
            })]);
            run(&mut screen, &mut st, &click(base), false, &[]);
            assert_eq!((screen.class, screen.version), (Some(1), 1));
            run(&mut screen, &mut st, &click(field.center()), false, &[]);
            run(&mut screen, &mut st, &click(classic), false, &[]);
            assert_eq!((screen.class, screen.version), (Some(1), 0));
        }
    }

    #[test]
    fn create_needs_class_and_name() {
        let mut c = CharacterCreate::default();
        assert!(!c.can_create());
        c.name.set_text("A");
        c.class = Some(1);
        assert!(!c.can_create());
        c.name.set_text("Ab");
        assert_eq!(c.request(), Some(CreateEvent::Create(NewCharacter { name: "Ab".into(), class: 1, hardcore: false, ladder: false, expansion: true, rotw: false })));
    }

    #[test]
    fn disabling_classic_hides_classic_version_and_clamps_request_to_expansion() {
        let mut c = CharacterCreate {
            classic_enabled: false,
            rotw_enabled: false,
            version: 0,
            class: Some(1),
            ..CharacterCreate::default()
        };
        c.name.set_text("Hero");
        assert_eq!(c.version_keys(), &["@Expansion"]);
        c.clamp_version_and_class();
        assert_eq!(c.version, 1);
        assert_eq!(
            c.request(),
            Some(CreateEvent::Create(NewCharacter {
                name: "Hero".into(),
                class: 1,
                hardcore: false,
                ladder: false,
                expansion: true,
                rotw: false,
            }))
        );
        c.version = 0;
        assert!(matches!(c.request(), Some(CreateEvent::Create(n)) if n.expansion && !n.rotw));

        c.rotw_enabled = true;
        assert_eq!(c.version_keys(), &["@Expansion", "@RotWLong"]);
        c.version = 2;
        assert!(matches!(c.request(), Some(CreateEvent::Create(n)) if n.expansion && n.rotw));
    }

    #[test]
    fn character_name_validation_edge_cases() {
        assert!(validate_character_name("Ab").is_ok());
        assert!(validate_character_name("Zephyra_x").is_ok());
        assert!(validate_character_name("Sorc-Two").is_ok());
        assert!(validate_character_name("").is_err());
        assert!(validate_character_name("A").is_err());
        assert!(validate_character_name("Ab-").is_err());
        assert!(validate_character_name("-Ab").is_err());
        assert!(validate_character_name("A--B").is_err());
        assert!(validate_character_name("A-B-C").is_err());
        assert!(validate_character_name("ABCDEFGHIJKLMNOP").is_err());
        let mut c = CharacterCreate::default();
        assert_eq!(c.validation_hint(), Some("Select a hero class first."));
        c.class = Some(3);
        c.name.set_text("Pal-");
        assert!(!c.can_create());
        assert_eq!(c.validation_hint(), Some("Character name must end with a letter."));
        c.name.set_text("Pal-One");
        assert!(c.can_create());
        assert_eq!(c.validation_hint(), None);
    }

    /// Installed files (skipped without them): a click on the Sorceress area chooses her, typed keys fill the name,
    /// Hardcore toggles, Create returns the request. Writes `create.png`.
    #[test]
    fn installed_character_create_draws_and_clicks() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let (w, h) = (1920, 1080);
        let scale = h as f32 / 2160.;
        let mut st = UiState::default();
        let mut screen = CharacterCreate::default();
        let centre = |n: &tree::Node, size: [f32; 2]| [n.anchor[0] * w as f32 + (n.at[0] + size[0] * 0.5) * scale, n.anchor[1] * h as f32 + (n.at[1] + size[1] * 0.5) * scale];
        let sorc = l.create.get("Sorceress").unwrap();
        let mut events = Vec::new();
        let mut sounds = Vec::new();
        let mut run = |screen: &mut CharacterCreate, st: &mut UiState, inputs: &[crate::ui::Input], keys: &[TextKey], fonts: &mut crate::text::Fonts| {
            frames(&assets, fonts, st, inputs, w, h, |ui, f| {
                if let Some(e) = screen.draw(ui, &l, false, if f == 0 { keys } else { &[] }) {
                    events.push(e);
                }
                sounds.extend(ui.sounds.iter().cloned());
            })
        };
        run(&mut screen, &mut st, &click(centre(sorc, sorc.size)), &[], &mut fonts);
        assert_eq!(screen.class, Some(1));
        let keys: Vec<TextKey> = "1Zephyra_x".chars().map(TextKey::Char).collect();
        run(&mut screen, &mut st, &[idle()], &keys, &mut fonts);
        assert_eq!(screen.name.text(), "Zephyra_x");
        let hc = l.create.get("HardcoreCheckbox").unwrap();
        let hsize = assets.sheet(hc.str("filename").unwrap()).unwrap().size();
        run(&mut screen, &mut st, &click(centre(hc, hsize)), &[], &mut fonts);
        assert!(screen.hardcore);
        let ladder = l.create.get("LadderToggle").unwrap();
        let lsize = assets.sheet(ladder.str("filename").unwrap()).unwrap().size();
        run(&mut screen, &mut st, &click(centre(ladder, lsize)), &[], &mut fonts);
        run(&mut screen, &mut st, &click(centre(ladder, lsize)), &[], &mut fonts);
        assert!(!screen.ladder);
        let list = run(&mut screen, &mut st, &[idle()], &[], &mut fonts);
        let png = dump("create.png", &list, &fonts, w, h);
        let to_game = l.create.get("ToGame").unwrap();
        let gsize = assets.sheet(to_game.str("filename").unwrap()).unwrap().size();
        run(&mut screen, &mut st, &click(centre(to_game, gsize)), &[], &mut fonts);
        screen.class_labels = false;
        let list = run(&mut screen, &mut st, &[idle()], &[], &mut fonts);
        dump("create-nolabels.png", &list, &fonts, w, h);
        // one frame per chosen class (title and description), to lay over the stage's `create-<class>` shots
        for (i, class) in super::super::stage3d::CLASSES.iter().enumerate() {
            screen.class = Some(i as u8);
            let list = run(&mut screen, &mut st, &[idle()], &[], &mut fonts);
            dump(&format!("create-{}.png", class.to_ascii_lowercase()), &list, &fonts, w, h);
        }
        assert_eq!(events, vec![CreateEvent::Create(NewCharacter { name: "Zephyra_x".into(), class: 1, hardcore: true, ladder: false, expansion: true, rotw: false })], "frame {}", png.display());
        // the Sorceress's select cue, Hardcore on, Ladder on and off (its single `sound`), then Create (ToGame has no
        // sound)
        assert_eq!(sounds, vec!["cursor_sorceress_select_hd", "cursor_hardcore_flag_hd", "cursor_character_flag_hd", "cursor_character_flag_hd"]);
    }

    /// Installed files: the open version list lies over the Druid area; no pointer input on it reaches the form below.
    #[test]
    fn installed_open_version_list_does_not_click_through() {
        use super::super::dropdown_list::{list_rect, row_rect};
        use crate::ui::Input;
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let (w, h) = (1280, 720);
        let mut st = UiState::default();
        let (field, druid) = {
            let mut measure = UiState::default();
            let input = idle();
            let ui = Ui::new(&assets, &mut fonts, &input, &mut measure, w, h);
            (tree::rect(&ui, l.create.get("GameVersionDropdown").unwrap(), [0.; 2]), tree::rect(&ui, l.create.get("Druid").unwrap(), [0.; 2]))
        };
        let expansion = row_rect(field, 1, 3, true).center();
        assert!(druid.contains(expansion), "the Expansion row {expansion:?} lies over Druid {druid:?}");
        let did = id(&["frontend/create", "GameVersionDropdown"]);
        let mut run = |screen: &mut CharacterCreate, st: &mut UiState, busy: bool, inputs: &[Input]| {
            let mut sounds = Vec::new();
            frames(&assets, &mut fonts, st, inputs, w, h, |ui, _| {
                screen.draw(ui, &l, busy, &[]);
                sounds.extend(ui.sounds.iter().cloned());
            });
            sounds
        };
        let mut screen = CharacterCreate { class: Some(4), version: 2, rotw_enabled: true, ..CharacterCreate::default() };

        run(&mut screen, &mut st, false, &click(field.center()));
        assert_eq!(st.open_dropdown, Some(did));
        let sounds = run(&mut screen, &mut st, false, &click(expansion));
        assert_eq!((screen.version, screen.class, sounds), (1, Some(4), Vec::<String>::new()));
        assert_eq!(st.open_dropdown, None);

        run(&mut screen, &mut st, false, &click(field.center()));
        run(&mut screen, &mut st, false, &[Input { cursor: expansion, ..idle() }]);
        assert_ne!(st.hovered, Some(id(&["frontend/create/class", "Druid"])), "a row must not hover the area below");
        run(&mut screen, &mut st, false, &click(field.center()));
        run(&mut screen, &mut st, false, &click(field.center()));
        run(&mut screen, &mut st, false, &click(field.center()));
        assert_eq!((screen.version, screen.class, st.open_dropdown), (1, Some(4), None));

        let list = list_rect(field, 3, true);
        let outside = [[0.1, 0.1], [0.9, 0.1], [0.1, 0.5], [0.9, 0.5], [0.5, 0.1]]
            .map(|[fx, fy]| [druid.x + druid.w * fx, druid.y + druid.h * fy])
            .into_iter()
            .find(|&p| !list.contains(p) && !field.contains(p))
            .expect("a Druid point outside the list");
        run(&mut screen, &mut st, false, &click(field.center()));
        let sounds = run(&mut screen, &mut st, false, &click(outside));
        assert_eq!((screen.class, st.open_dropdown, sounds), (Some(4), None, Vec::<String>::new()));

        let sounds = run(&mut screen, &mut st, false, &click(outside));
        assert_eq!(screen.class, Some(5));
        assert_eq!(sounds, vec!["cursor_barbarian_deselect_hd", "cursor_druid_select_hd"]);

        st.open_dropdown = Some(did);
        run(&mut screen, &mut st, true, &[idle()]);
        assert_eq!(st.open_dropdown, None, "a disabled dropdown keeps no open list");

        (screen.classic_enabled, screen.rotw_enabled) = (false, false);
        screen.class = Some(4);
        st.open_dropdown = Some(did);
        run(&mut screen, &mut st, false, &click(outside));
        assert_eq!((screen.class, st.open_dropdown), (Some(5), None), "a one-version dropdown blocks nothing");
    }

    #[test]
    fn offline_create_never_requests_ladder() {
        let mut c = CharacterCreate { offline: true, ladder: true, hardcore: true, ..CharacterCreate::default() };
        c.class = Some(3);
        c.name.set_text("OfflinePal");
        assert_eq!(
            c.request(),
            Some(CreateEvent::Create(NewCharacter {
                name: "OfflinePal".into(),
                class: 3,
                hardcore: true,
                ladder: false,
                expansion: true,
                rotw: false,
            }))
        );
    }

    #[test]
    fn rotw_disabled_offers_two_versions_and_clamps_when_turned_off() {
        let mut c = CharacterCreate::default();
        assert!(!c.rotw_enabled);
        assert_eq!(c.version, 1);
        assert_eq!(c.version_keys(), &["@Classic", "@Expansion"]);

        // Switching off rotw_enabled while on version 2 clamps to Expansion (1) and clears Warlock (7).
        c.rotw_enabled = true;
        c.version = 2;
        c.class = Some(7);
        c.name.set_text("Ashveil");
        c.rotw_enabled = false;
        assert!(!c.can_create());
        assert_eq!(c.request(), None);
        c.clamp_version_and_class();
        assert_eq!((c.version, c.class), (1, None));

        // Non-Warlock class survives the clamp from version 2 -> 1 and emits expansion without rotw.
        c.rotw_enabled = true;
        c.version = 2;
        c.class = Some(1);
        c.rotw_enabled = false;
        c.clamp_version_and_class();
        assert_eq!((c.version, c.class), (1, Some(1)));
        assert_eq!(
            c.request(),
            Some(CreateEvent::Create(NewCharacter {
                name: "Ashveil".into(),
                class: 1,
                hardcore: false,
                ladder: false,
                expansion: true,
                rotw: false,
            }))
        );
    }

    #[test]
    fn rotw_enabled_offers_three_versions_gates_classes_and_emits_edition_flags() {
        let mut c = CharacterCreate { rotw_enabled: true, version: 2, ..CharacterCreate::default() };
        assert_eq!(c.version_keys(), &["@Classic", "@Expansion", "@RotWLong"]);
        c.name.set_text("HeroName");

        // Version 2 (Reign of the Warlock): classes 0..=7 allowed; emits expansion=true, rotw=true.
        for class in 0..=7u8 {
            assert!(c.class_allowed(class), "version 2 should allow class {class}");
        }
        c.class = Some(7);
        assert_eq!(
            c.request(),
            Some(CreateEvent::Create(NewCharacter {
                name: "HeroName".into(),
                class: 7,
                hardcore: false,
                ladder: false,
                expansion: true,
                rotw: true,
            }))
        );
        c.class = Some(1);
        assert_eq!(
            c.request(),
            Some(CreateEvent::Create(NewCharacter {
                name: "HeroName".into(),
                class: 1,
                hardcore: false,
                ladder: false,
                expansion: true,
                rotw: true,
            }))
        );

        // Switching 2 -> 1 (Expansion): clears Warlock (7), allows 0..=6, emits expansion=true, rotw=false.
        c.class = Some(7);
        c.version = 1;
        assert!(!c.class_allowed(7));
        assert!(!c.can_create());
        c.clamp_version_and_class();
        assert_eq!(c.class, None);
        for class in 0..=6u8 {
            assert!(c.class_allowed(class), "version 1 should allow class {class}");
        }
        c.class = Some(6);
        assert_eq!(
            c.request(),
            Some(CreateEvent::Create(NewCharacter {
                name: "HeroName".into(),
                class: 6,
                hardcore: false,
                ladder: false,
                expansion: true,
                rotw: false,
            }))
        );

        // Switching 1 -> 0 (Classic): clears Druid/Assassin/Warlock (>4), keeps 0..=4, emits expansion=false, rotw=false.
        for dropped in [5u8, 6, 7] {
            c.version = 2;
            c.class = Some(dropped);
            c.version = 0;
            assert!(!c.class_allowed(dropped), "version 0 must block class {dropped}");
            assert!(!c.can_create());
            c.clamp_version_and_class();
            assert_eq!(c.class, None);
        }
        c.version = 1;
        c.class = Some(4);
        c.version = 0;
        c.clamp_version_and_class();
        assert_eq!(c.class, Some(4));
        assert_eq!(
            c.request(),
            Some(CreateEvent::Create(NewCharacter {
                name: "HeroName".into(),
                class: 4,
                hardcore: false,
                ladder: false,
                expansion: false,
                rotw: false,
            }))
        );
    }
}
