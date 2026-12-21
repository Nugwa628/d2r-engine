//! The Battle.net sign-in screen of the realm window (`d2r-client realm`), a plain black screen.
//!
//! D2R installs no layout for it. The widgets come from installed layouts and sit in a viewer-authored layout
//! (`layouts/loginhd.json`):
//! - the account and password boxes are the Bestiary search box: `FrontEnd_CharNameEntry` art with the text in its
//!   `InputText` box ([`crate::bestiary::trial::name_text`]) at the Bestiary's text size
//!   ([`crate::bestiary::trial::SEARCH_TEXT_EM`]). The text is [`TextInput`]: the caret rule, Latin-1 and the
//!   `*` mask of the password box come from there;
//! - Log In and Create Account are the confirmation modal's `ModalButton`;
//! - Save password is the create-game panel's `CreateGame_AdvancedCheckbox` with its label.
//!
//! Strings: `@strBattleNetLogin`, `@strEnterAccount`, `@strAccountName`, `@strPassword`.
//! "Log In", "Create Account", "Register in Browser" and "Save password" have no installed key (English).
//!
//! Keys: Enter logs in, Tab and Shift+Tab switch the boxes, Esc quits. A click on a box focuses it.
//!
//! An optional backdrop and logo ([`FrontendBrand`], [`Login::with_brand`]) draw under the widgets; the default has none.
//!
//! The password stays in this widget until the host takes it with [`Login::take_password`]. It is never part of a
//! `Debug` print ([`Login`] prints the mask).
//!
//! UNRESOLVED: the account name's length limit is the installed `strnomorethantwenty` text ("can't be more than 15
//! characters"); the password box's limit (63) has no source.

use super::brand::FrontendBrand;
use super::text_input::{TextEvent, TextInput, TextKey};
use super::tree::{self, Node, Tree};
use crate::assets::Assets;
use crate::bestiary::trial;
use crate::draw::Rect;
use crate::text::PX_PER_POINT;
use crate::ui::Ui;

pub const FILE: &str = "login_hd.json";
const TEXT: &str = include_str!("../../layouts/loginhd.json");

/// The viewer-authored layout (module note) with the installed profile's variables resolved.
pub fn layout(assets: &Assets) -> Result<Tree, String> {
    let v = crate::jsonc::parse(TEXT).map_err(|e| format!("{FILE}: {e}"))?;
    Ok(Tree::from_value(FILE, &v, &assets.profile))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Field {
    #[default]
    Account,
    Password,
}

/// What the screen asks the host to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginEvent {
    /// Log In (or Enter): sign in with the typed account and password
    LogIn,
    /// Create Account: open the Create Account form (Account Name, Password, mandatory Email)
    CreateAccount,
    /// Account Settings (`account`), the 1.14d login menu's button (Redivivus
    /// `MainMenus.cpp`, form 0x26 `gpCtlBNetPasswordChangeButton`)
    AccountSettings,
    /// Open the configured external HTTPS registration page in the system browser
    RegisterInBrowser,
    /// Esc
    Quit,
}

/// The line under the buttons: a status, an error or a success reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Info(String),
    Error(String),
}

#[derive(Clone)]
pub struct Login {
    pub account: TextInput,
    password: TextInput,
    pub focus: Field,
    pub save_password: bool,
    /// a request is under way: the buttons and Enter wait
    pub busy: bool,
    /// show the "Register in Browser" button beside Account Settings
    pub has_registration_url: bool,
    pub message: Option<Message>,
    /// the backdrop and logo under the widgets (none by default)
    pub brand: FrontendBrand,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login")
            .field("account", &self.account.text())
            .field("password", &self.password.shown())
            .field("focus", &self.focus)
            .field("save_password", &self.save_password)
            .field("busy", &self.busy)
            .field("has_registration_url", &self.has_registration_url)
            .field("message", &self.message)
            .finish()
    }
}

impl Default for Login {
    fn default() -> Self {
        Self {
            account: TextInput::new(15, false),
            password: TextInput::new(63, true),
            focus: Field::Account,
            save_password: false,
            busy: false,
            has_registration_url: false,
            message: None,
            brand: FrontendBrand::default(),
        }
    }
}

impl Login {
    /// A saved account (and password) fill the boxes; the focus goes to the first empty one.
    pub fn new(account: &str, password: Option<&str>) -> Self {
        let mut l = Self::default();
        l.account.set_text(account);
        if let Some(p) = password {
            l.password.set_text(p);
            l.save_password = true;
        }
        l.focus = if l.account.is_empty() { Field::Account } else { Field::Password };
        l
    }

    /// Enable or disable the "Register in Browser" button on this screen.
    pub fn with_registration_url(mut self, enabled: bool) -> Self {
        self.has_registration_url = enabled;
        self
    }

    /// Draws `brand` (backdrop and logo) under the widgets.
    pub fn with_brand(mut self, brand: FrontendBrand) -> Self {
        self.brand = brand;
        self
    }

    /// Horizontal offset applied to `AccountSettingsButton` so row 2 aligns with row 1 when
    /// `RegisterInBrowserButton` is shown beside it.
    pub fn account_settings_offset(&self) -> [f32; 2] {
        if self.has_registration_url { [-274., 0.] } else { [0., 0.] }
    }

    pub fn password_len(&self) -> usize {
        self.password.len()
    }

    /// What the password box shows (one `*` per character).
    pub fn password_shown(&self) -> String {
        self.password.shown()
    }

    /// Types into the password box (tests and the headless check type through the same keys).
    pub fn set_password(&mut self, password: &str) {
        self.password.set_text(password);
    }

    /// The typed password for the request; the box keeps it until [`Login::clear_password`].
    pub fn take_password(&self) -> String {
        self.password.text().to_string()
    }

    pub fn clear_password(&mut self) {
        self.password.clear();
    }

    /// Log In needs an account name and a password.
    pub fn can_submit(&self) -> bool {
        !self.busy && !self.account.is_empty() && !self.password.is_empty()
    }

    fn field(&mut self, f: Field) -> &mut TextInput {
        match f {
            Field::Account => &mut self.account,
            Field::Password => &mut self.password,
        }
    }

    /// One key in the window's order (module note).
    pub fn key(&mut self, k: TextKey) -> Option<LoginEvent> {
        if self.busy {
            return (k == TextKey::Escape).then_some(LoginEvent::Quit);
        }
        let focus = self.focus;
        match self.field(focus).apply(k, &[])? {
            TextEvent::Next | TextEvent::Previous => {
                self.focus = if focus == Field::Account { Field::Password } else { Field::Account };
                None
            }
            TextEvent::Submit if self.can_submit() => Some(LoginEvent::LogIn),
            // Enter in the account box with no password yet moves on (HYPOTHESIS, the classic sign-in's order)
            TextEvent::Submit if focus == Field::Account && !self.busy && !self.account.is_empty() => {
                self.focus = Field::Password;
                None
            }
            TextEvent::Submit => None,
            TextEvent::Escape => Some(LoginEvent::Quit),
        }
    }

    /// Draws the screen from [`layout`]; `keys` are this frame's text keys.
    pub fn draw(&mut self, ui: &mut Ui<'_>, t: &Tree, keys: &[TextKey]) -> Option<LoginEvent> {
        let mut out = None;
        for &k in keys {
            if let Some(e) = self.key(k) {
                out = out.or(Some(e));
            }
        }
        let press = ui.input.pressed.then_some(ui.input.cursor);
        self.brand.draw(ui);
        for n in &t.nodes {
            match n.name.as_str() {
                "AccountInput" | "PasswordInput" => {
                    let f = if n.name == "AccountInput" { Field::Account } else { Field::Password };
                    let entry = tree::rect(ui, n, [0., 0.]);
                    if let Some(s) = n.str("filename").and_then(|f| ui.sheet(f)) {
                        ui.image_in(&s, 0, entry, [1.; 4]);
                    }
                    if !self.busy && press.is_some_and(|p| entry.contains(p)) {
                        self.focus = f;
                    }
                    let style = n.style("style").size(trial::SEARCH_TEXT_EM / PX_PER_POINT);
                    let hint = n.fields.get("hintColor").and_then(|c| crate::jsonc::color_of(Some(c))).unwrap_or([0.6, 0.6, 0.6, 1.]);
                    let focused = !self.busy && self.focus == f;
                    self.field(f).draw(ui, trial::name_text(entry), &style, focused, hint, &[]);
                }
                "SavePasswordCheckbox" => {
                    if tree::toggle(ui, "frontend/login", n, [0., 0.], self.save_password, !self.busy) {
                        self.save_password = !self.save_password;
                    }
                }
                "LogInButton" => {
                    if tree::button(ui, "frontend/login", n, [0., 0.], self.can_submit()) {
                        out = Some(LoginEvent::LogIn);
                    }
                }
                "CreateAccountButton" => {
                    if tree::button(ui, "frontend/login", n, [0., 0.], !self.busy) {
                        out = Some(LoginEvent::CreateAccount);
                    }
                }
                // Account Settings
                "AccountSettingsButton" => {
                    if tree::button(ui, "frontend/login", n, self.account_settings_offset(), !self.busy) {
                        out = Some(LoginEvent::AccountSettings);
                    }
                }
                "RegisterInBrowserButton" => {
                    if self.has_registration_url && tree::button(ui, "frontend/login", n, [0., 0.], !self.busy) {
                        out = Some(LoginEvent::RegisterInBrowser);
                    }
                }
                "Title" => {
                    if let Some(title) = self.brand.title.as_deref() {
                        let text = ui.assets.text(title);
                        let r = tree::rect(ui, n, [0., 0.]);
                        ui.text(&text, &n.style("style"), r);
                    } else {
                        tree::draw_static(ui, n, [0., 0.]);
                    }
                }
                "Message" => self.draw_message(ui, n),
                // `$StyleModalDialogDescription` asks for `options.lineWrap` (installed _profilehd.json): the line
                // wraps at the rect width
                "Instructions" => {
                    if let Some(t) = self.brand.instructions.as_deref().or_else(|| n.str("text")) {
                        let text = ui.assets.text(t);
                        super::wrapped_label(ui, n, [0., 0.], &text);
                    }
                }
                _ => tree::draw_static(ui, n, [0., 0.]),
            }
        }
        out
    }

    fn draw_message(&self, ui: &mut Ui<'_>, n: &Node) {
        let Some(m) = &self.message else { return };
        let (text, error) = match m {
            Message::Info(s) => (s, false),
            Message::Error(s) => (s, true),
        };
        let text = ui.assets.text(text);
        let mut style = n.style("style");
        if error {
            if let Some(c) = n.fields.get("errorColor").and_then(|c| crate::jsonc::color_of(Some(c))) {
                style = style.color(c);
            }
        }
        let r: Rect = tree::rect(ui, n, [0., 0.]);
        // the same wrapping description style as the instructions
        super::wrapped_text(ui, &text, &style, r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The user's order of 2026-11-29 ("the widest possible" account and password boxes): the boxes take the widest
    /// installed framed text-entry art. SOURCE (installed sprites, the layouts that use them): FrontEnd_CharNameEntry
    /// 882 x 143 (character create), CreateGame_TextBoxes 769 x 375 (create game), Modals InputSlot 742 x 113 (add
    /// friend), TCP_IP_TextEntry 612 x 131 (join by address).
    /// The instructions wrap inside their rect at 1920 x 1080 (installed text and fonts).
    #[test]
    fn the_instructions_wrap_inside_their_rect() {
        use crate::frontend::testing::{frames, idle, installed};
        let (assets, mut fonts) = installed();
        let t = layout(&assets).expect("layout");
        let n = t.get("Instructions").expect("Instructions");
        let mut st = crate::ui::UiState::default();
        let (mut r, mut one_line) = (Rect::new(0., 0., 0., 0.), 0.);
        let list = frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
            r = tree::rect(ui, n, [0., 0.]);
            let text = ui.assets.text(n.str("text").expect("text"));
            one_line = ui.text_width(&text, &n.style("style"));
            super::super::wrapped_label(ui, n, [0., 0.], &text);
        });
        assert!(one_line > r.w, "the installed text is wider than its rect on one line ({one_line} > {})", r.w);
        assert!(!list.quads.is_empty());
        let (x0, x1) = list.quads.iter().fold((f32::MAX, f32::MIN), |(a, b), q| (a.min(q.dst[0]), b.max(q.dst[0] + q.dst[2])));
        assert!(x0 >= r.x - 2. && x1 <= r.x + r.w + 2., "ink {x0}..{x1} outside {r:?}");
    }

    #[test]
    fn the_boxes_take_the_widest_installed_entry_art() {
        let (assets, _) = crate::frontend::testing::installed();
        let art = ["FrontEnd/HD/Final/FrontEnd_CharNameEntry", "Lobby/CreateGame/CreateGame_TextBoxes", "PANEL/Modals/InputSlot", "PANEL/TCP_IP/TCP_IP_TextEntry"];
        let widths: Vec<f32> = art.iter().map(|n| assets.sheet(n).map_or(0., |s| s.size()[0])).collect();
        println!("TEXTENTRY {art:?}: {widths:?}");
        assert!(widths[1..].iter().all(|w| *w < widths[0]), "{widths:?}");
        let t = layout(&assets).expect("layout");
        for box_name in ["AccountInput", "PasswordInput"] {
            let n = t.get(box_name).expect(box_name);
            assert_eq!(n.str("filename"), Some(r"FrontEnd\HD\Final\FrontEnd_CharNameEntry"), "{box_name}");
        }
    }

    fn typed(l: &mut Login, s: &str) -> Option<LoginEvent> {
        s.chars().filter_map(|c| l.key(TextKey::Char(c))).last()
    }

    #[test]
    fn password_box_shows_stars_and_debug_hides_it() {
        let mut l = Login::default();
        typed(&mut l, "account");
        assert_eq!(l.key(TextKey::Tab), None);
        assert_eq!(l.focus, Field::Password);
        typed(&mut l, "s3cret!");
        assert_eq!(l.account.text(), "account");
        assert_eq!(l.password_shown(), "*******");
        assert_eq!(l.take_password(), "s3cret!");
        let dbg = format!("{l:?}");
        assert!(!dbg.contains("s3cret"), "{dbg}");
        assert!(dbg.contains("*******"), "{dbg}");
    }

    #[test]
    fn keys_switch_submit_and_quit() {
        let mut l = Login::default();
        // Enter with nothing typed does nothing; with an account it moves to the password box
        assert_eq!(l.key(TextKey::Enter), None);
        typed(&mut l, "acc");
        assert_eq!(l.key(TextKey::Enter), None);
        assert_eq!(l.focus, Field::Password);
        typed(&mut l, "pw");
        assert_eq!(l.key(TextKey::Enter), Some(LoginEvent::LogIn));
        assert_eq!(l.key(TextKey::BackTab), None);
        assert_eq!(l.focus, Field::Account);
        assert_eq!(l.key(TextKey::Tab), None);
        assert_eq!(l.focus, Field::Password);
        // a request under way: Enter and text edits wait, Escape still quits
        l.busy = true;
        assert_eq!(l.key(TextKey::Char('z')), None);
        assert_eq!(l.key(TextKey::Backspace), None);
        assert_eq!(l.take_password(), "pw", "busy login must not mutate in-flight password");
        assert_eq!(l.key(TextKey::Enter), None);
        assert_eq!(l.key(TextKey::Escape), Some(LoginEvent::Quit));
        // the account box takes at most 15 characters (strnomorethantwenty)
        let mut l = Login::default();
        typed(&mut l, "abcdefghijklmnopqrst");
        assert_eq!(l.account.len(), 15);
    }

    /// The authored layout names installed sprites and keys; a click focuses a box and Log In fires once both are
    /// typed.
    #[test]
    fn installed_widgets_and_clicks() {
        use crate::frontend::testing;
        use crate::ui::UiState;
        let (assets, mut fonts) = testing::installed();
        let t = layout(&assets).expect("login layout");
        for n in &t.nodes {
            if let Some(f) = n.str("filename") {
                let s = assets.sheet(f).unwrap_or_else(|| panic!("{}: sprite {f} is not installed", n.name));
                eprintln!("PROBE {} {f}: frame {}x{} frames {}", n.name, s.frame_w, s.h, s.frames);
            }
            for key in ["text", "textString"] {
                if let Some(k) = n.str(key).and_then(|s| s.strip_prefix('@')) {
                    assert_ne!(assets.text(&format!("@{k}")), k, "{}: key {k} is not installed", n.name);
                }
            }
        }
        let (w, h) = (1920, 1080);
        let mut st = UiState::default();
        let mut l = Login::new("acc", None);
        let mut at = |name: &str| {
            let mut c = [0.; 2];
            testing::frames(&assets, &mut fonts, &mut st, &[testing::idle()], w, h, |ui, _| {
                let r = tree::rect(ui, t.get(name).expect(name), [0., 0.]);
                c = [r.x + r.w * 0.5, r.y + r.h * 0.5];
            });
            c
        };
        let (account, login) = (at("AccountInput"), at("LogInButton"));
        let mut events = Vec::new();
        testing::frames(&assets, &mut fonts, &mut st, &testing::click(account), w, h, |ui, _| events.extend(l.draw(ui, &t, &[])));
        assert_eq!(l.focus, Field::Account);
        // no password yet: Log In is disabled
        testing::frames(&assets, &mut fonts, &mut st, &testing::click(login), w, h, |ui, _| events.extend(l.draw(ui, &t, &[])));
        assert!(events.is_empty(), "{events:?}");
        l.set_password("pw");
        testing::frames(&assets, &mut fonts, &mut st, &testing::click(login), w, h, |ui, _| events.extend(l.draw(ui, &t, &[])));
        assert_eq!(events, [LoginEvent::LogIn]);
        l.message = Some(Message::Error("@strwrongpassword".into()));
        let list = testing::frames(&assets, &mut fonts, &mut st, &[testing::idle()], w, h, |ui, _| {
            l.draw(ui, &t, &[]);
        });
        let _ = testing::dump("login.png", &list, &fonts, w, h);
    }

    #[test]
    fn saved_login_fills_the_boxes() {
        let l = Login::new("acc", Some("pw"));
        assert!(l.save_password && l.can_submit());
        assert_eq!(l.password_shown(), "**");
        let l = Login::new("acc", None);
        assert_eq!((l.focus, l.save_password), (Field::Password, false));
        let l = Login::new("", None);
        assert_eq!(l.focus, Field::Account);
    }

    #[test]
    fn register_in_browser_button_renders_without_overlap_and_emits_event() {
        use crate::draw::Tex;
        use crate::frontend::testing;
        use crate::ui::UiState;

        fn overlaps(a: Rect, b: Rect) -> bool {
            a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
        }

        let (assets, mut fonts) = testing::installed();
        let t = layout(&assets).expect("login layout");

        for (w, h) in [(1920, 1080), (1280, 720)] {
            let mut st = UiState::default();
            let mut disabled = Login::default();
            assert!(!disabled.has_registration_url);
            assert_eq!(disabled.account_settings_offset(), [0., 0.]);

            let mut enabled = Login::default().with_registration_url(true);
            assert!(enabled.has_registration_url);

            let rect_of = |name: &str, offset: [f32; 2], st: &mut UiState, fonts: &mut crate::text::Fonts| {
                let mut r = Rect::new(0., 0., 0., 0.);
                testing::frames(&assets, fonts, st, &[testing::idle()], w, h, |ui, _| {
                    r = tree::rect(ui, t.get(name).expect(name), offset);
                });
                r
            };

            let login_r = rect_of("LogInButton", [0., 0.], &mut st, &mut fonts);
            let create_r = rect_of("CreateAccountButton", [0., 0.], &mut st, &mut fonts);
            let settings_default_r = rect_of("AccountSettingsButton", [0., 0.], &mut st, &mut fonts);
            let settings_shifted_r = rect_of("AccountSettingsButton", enabled.account_settings_offset(), &mut st, &mut fonts);
            let reg_r = rect_of("RegisterInBrowserButton", [0., 0.], &mut st, &mut fonts);
            let msg_r = rect_of("Message", [0., 0.], &mut st, &mut fonts);

            // Row 2 aligns symmetrically with Row 1 and never overlaps other widgets.
            assert!((settings_shifted_r.x - login_r.x).abs() < 1.0, "{settings_shifted_r:?} vs {login_r:?}");
            assert!((reg_r.x - create_r.x).abs() < 1.0, "{reg_r:?} vs {create_r:?}");
            assert!((settings_shifted_r.x - settings_default_r.x).abs() > 10.0);
            for other in [login_r, create_r, settings_shifted_r, msg_r] {
                assert!(!overlaps(reg_r, other), "RegisterInBrowserButton {reg_r:?} overlaps {other:?} at {w}x{h}");
            }
            assert!(!overlaps(settings_shifted_r, msg_r));

            let reg_center = [reg_r.x + reg_r.w * 0.5, reg_r.y + reg_r.h * 0.5];
            let settings_center = [settings_shifted_r.x + settings_shifted_r.w * 0.5, settings_shifted_r.y + settings_shifted_r.h * 0.5];

            // Disabled omits the button and ignores clicks on its rect.
            let mut events = Vec::new();
            testing::frames(&assets, &mut fonts, &mut st, &testing::click(reg_center), w, h, |ui, _| {
                events.extend(disabled.draw(ui, &t, &[]));
            });
            assert!(events.is_empty(), "disabled must omit RegisterInBrowserButton: {events:?}");

            // Enabled emits RegisterInBrowser even when credentials are empty, and AccountSettings at its shifted rect.
            testing::frames(&assets, &mut fonts, &mut st, &testing::click(reg_center), w, h, |ui, _| {
                events.extend(enabled.draw(ui, &t, &[]));
            });
            assert_eq!(events, [LoginEvent::RegisterInBrowser]);
            events.clear();

            testing::frames(&assets, &mut fonts, &mut st, &testing::click(settings_center), w, h, |ui, _| {
                events.extend(enabled.draw(ui, &t, &[]));
            });
            assert_eq!(events, [LoginEvent::AccountSettings]);
            events.clear();

            // While busy, clicks are ignored.
            enabled.busy = true;
            testing::frames(&assets, &mut fonts, &mut st, &testing::click(reg_center), w, h, |ui, _| {
                events.extend(enabled.draw(ui, &t, &[]));
            });
            assert!(events.is_empty(), "busy must ignore RegisterInBrowserButton: {events:?}");
            enabled.busy = false;

            // Verify rendered glyphs inside all four sign-in buttons stay well inside each stone frame's
            // side rivets (at least 10% horizontal inset from left and right sprite edges).
            let list = testing::frames(&assets, &mut fonts, &mut st, &[testing::idle()], w, h, |ui, _| {
                enabled.draw(ui, &t, &[]);
            });
            for (btn_name, btn_r, min_glyphs) in [
                ("LogInButton", login_r, 5usize),
                ("CreateAccountButton", create_r, 12usize),
                ("AccountSettingsButton", settings_shifted_r, 14usize),
                ("RegisterInBrowserButton", reg_r, 15usize),
            ] {
                let inset = btn_r.w * 0.08;
                let mut glyph_count = 0usize;
                for q in &list.quads {
                    if !matches!(q.tex, Tex::Glyphs) {
                        continue;
                    }
                    let [qx, qy, qw, qh] = q.dst;
                    let cy = qy + qh * 0.5;
                    let cx = qx + qw * 0.5;
                    if cy >= btn_r.y && cy <= btn_r.y + btn_r.h && cx >= btn_r.x - 20.0 && cx <= btn_r.x + btn_r.w + 20.0 {
                        glyph_count += 1;
                        assert!(
                            qx >= btn_r.x + inset && qx + qw <= btn_r.x + btn_r.w - inset,
                            "{btn_name} glyph [{qx}, {}] encroaches on button rivets [{}, {}] ({btn_r:?}) at {w}x{h}",
                            qx + qw,
                            btn_r.x + inset,
                            btn_r.x + btn_r.w - inset,
                        );
                    }
                }
                assert!(glyph_count >= min_glyphs, "expected at least {min_glyphs} glyphs inside {btn_name}, got {glyph_count}");
            }

            // CreateAccountButton is clickable even when credentials are empty, and disabled while busy.
            let create_center = [create_r.x + create_r.w * 0.5, create_r.y + create_r.h * 0.5];
            testing::frames(&assets, &mut fonts, &mut st, &testing::click(create_center), w, h, |ui, _| {
                events.extend(enabled.draw(ui, &t, &[]));
            });
            assert_eq!(events, [LoginEvent::CreateAccount]);
            events.clear();

            enabled.busy = true;
            testing::frames(&assets, &mut fonts, &mut st, &testing::click(create_center), w, h, |ui, _| {
                events.extend(enabled.draw(ui, &t, &[]));
            });
            assert!(events.is_empty(), "busy must ignore CreateAccountButton: {events:?}");
            enabled.busy = false;

            if (w, h) == (1920, 1080) {
                let _ = testing::dump("login-register-in-browser.png", &list, &fonts, w, h);
            }
        }
    }

    #[test]
    fn brand_title_and_instructions_override_login_copy_cleanly() {
        use crate::frontend::testing::{frames, idle, installed};
        use crate::ui::UiState;
        let (assets, mut fonts) = installed();
        let t = layout(&assets).expect("login layout");
        let mut st = UiState::default();
        let mut plain = Login::default();
        let mut branded = Login::default().with_brand(
            FrontendBrand::default()
                .with_title("Realm Online")
                .with_instructions("To use an existing Realm Online account, enter the information below and click 'Log In'. Otherwise, click 'Create Account'."),
        );
        let q_plain = frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
            plain.draw(ui, &t, &[]);
        }).quads;
        let q_branded = frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
            branded.draw(ui, &t, &[]);
        }).quads;
        assert!(!q_branded.is_empty());
        assert_ne!(q_plain.len(), q_branded.len(), "overridden title and instructions must change rendered glyph count");
    }
}
