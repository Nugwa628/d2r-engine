//! tcpip-ui: the offline TCP/IP game of character select. Without a Battle.net gateway the client opens
//! character select on the Offline tab (the Online tab disabled) with a Play / Host button, the divider and a Join
//! button, a party icon that switches the hosted game between private and public, and the address entry of the
//! TCP/IP join.
//!
//! SOURCE (installed layouts and strings, 3.3.93847 frozen host):
//! - `characterselectpanelhd.json` `Tabs` `disabledFrames` [2, -1]: the Online tab has a disabled frame.
//! - `mainmenupanelhd.json`: `QuickPlayButton` (`@PlayTab`) at `onlinePlayButtonPosition`, the `Divider` and the
//!   `SecondaryContextButton` right of it, the cog under Play (`OnlinePlaySettingsButton`, `@GameCreationHD`).
//! - `hudpanelhd.json` `MiniMenuParty`: `PANEL/HUD_02/Messages`, 3 frames of 72 x 72 (frame 0 normal, frame 1 pressed
//!   in, frame 2 the lit hover frame).
//! - `joingamemodalhd.json` `JoinGameInputScreen`: the title `@strIPAddressPatch`, `PANEL\TCP_IP\TCP_IP_TextEntry`,
//!   the `InputText` field (light gold, `$LargeFontSize`), Ok and Cancel (`FrontEnd_ButtonMed`), over
//!   `PANEL\TCP_IP\TCP_IP_PanelBG` with the title `@strTCPIPOptions`; `WaitModal` (`@strBNPleaseWait`) and
//!   `CannotConnectModal` (`@strcantconnectserver`, OK).
//! - `tcpippanelhd.json` on the same panel frame: the close button `PANEL\closebtn_4x` (`hoveredFrame` 3) and
//!   `JoinServerLecture` (`@strJoinServerLecture`).
//! - Strings: `@strCreateServer` "HOST GAME", `@strbuttonjoingame` "Join".
//!
//! AUTHORED (user brief 2026-12-12, not in the game files; awaiting human approval):
//! - Private (the default) labels the left button Play, public labels it Host (`@strCreateServer`).
//! - The party icon sits left of the left button ([`TOGGLE_GAP`] layout units), vertically centred on it, at its
//!   native size. While clicked or held it shows the sprite's last frame.
//! - Private draws frame 0 greyed: the sprite has no grey frame and the UI draws no desaturation, so the grey is a
//!   multiply tint ([`PRIVATE_TINT`]). Public draws frame 0 untinted.
//! - The join panel is the join modal's address entry with the TCP/IP panel's close button and join lecture.
//! - The wait modal's Cancel stays hidden as in the realm join (`waiting`): the join has no client stop path.

use super::text_input::{TextEvent, TextInput, TextKey};
use super::tree::{self, Node, Tree};
use super::Layouts;
use crate::draw::Rect;
use crate::text::{HAlign, VAlign};
use crate::ui::Ui;
use serde_json::Value;

/// `tcpippanelhd.json`: the close button and the join lecture of the join panel.
pub const TCPIP_FILE: &str = "tcpippanelhd.json";
/// The HUD's party icon (`hudpanelhd.json` `MiniMenuParty`).
pub const TOGGLE_SPRITE: &str = "PANEL/HUD_02/Messages";
/// AUTHORED: layout units between the party icon and the left button.
pub const TOGGLE_GAP: f32 = 24.;
/// AUTHORED: the multiply tint of the private (greyed) icon.
pub const PRIVATE_TINT: [f32; 4] = [0.42, 0.42, 0.42, 1.];
/// The left button's text: private Play, public Host.
pub const PLAY_KEY: &str = "@PlayTab";
pub const HOST_KEY: &str = "@strCreateServer";
/// The right button's text.
pub const JOIN_KEY: &str = "@strbuttonjoingame";
/// Characters of the address entry (a host name or address and an optional `:port`).
pub const ADDRESS_MAX: usize = 63;

/// The TCP/IP mode of character select.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TcpipMode {
    /// false: a private game (the default); true: a public host
    pub public: bool,
    /// true: the host allows the Online roster tab from this offline mode (for example, when a realm preset is
    /// available); false: the tab stays disabled (the default)
    pub online: bool,
}

impl TcpipMode {
    /// The left button's text key.
    pub fn left_key(self) -> &'static str {
        if self.public { HOST_KEY } else { PLAY_KEY }
    }
}

/// The party icon's frame and tint: the last frame while clicked or held, else frame 0 lit (public) or greyed.
pub fn toggle_look(public: bool, pressed: bool, frames: u32) -> (u32, [f32; 4]) {
    if pressed {
        (frames.max(1) - 1, [1.; 4])
    } else if public {
        (0, [1.; 4])
    } else {
        (0, PRIVATE_TINT)
    }
}

/// The party icon's position in layout units: left of the left button, centred on its height.
pub fn toggle_at(button: &Node, button_size: [f32; 2], icon: [f32; 2]) -> [f32; 2] {
    [button.at[0] - TOGGLE_GAP - icon[0], button.at[1] + (button_size[1] - icon[1]) * 0.5]
}

/// Draws the party icon beside `button` (the left button); true when clicked (the owner flips the mode).
pub fn draw_toggle(ui: &mut Ui<'_>, button: &Node, public: bool, enabled: bool) -> bool {
    let Some(sheet) = ui.sheet(TOGGLE_SPRITE) else { return false };
    let bsize = button.str("filename").and_then(|f| ui.sheet(f)).map_or([0., 0.], |s| [s.frame_w as f32, s.h as f32]);
    let at = toggle_at(button, bsize, [sheet.frame_w as f32, sheet.h as f32]);
    let p = ui.anchored(button.anchor, at);
    let r = Rect::new(p[0], p[1], ui.px(sheet.frame_w as f32), ui.px(sheet.h as f32));
    let resp = ui.interact(crate::ui::id(&["frontend/tcpip/toggle"]), r, enabled);
    let (frame, tint) = toggle_look(public, resp.held || resp.clicked, sheet.frames);
    ui.image_in(&sheet, frame, r, tint);
    resp.clicked
}

/// The join panel's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinState {
    /// the address entry
    Entry,
    /// the connection is under way
    Wait,
    /// the join failed: the message text (resolved by the host), shown in place of `@strcantconnectserver`
    Failed(String),
}

/// What the join panel asks the host to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinEvent {
    /// Ok or Enter with this address text
    Join(String),
    /// Cancel, the close button or Escape in the entry
    Cancel,
    /// OK on the failure message: back to the entry
    Dismissed,
}

/// The TCP/IP join panel.
#[derive(Clone, Debug)]
pub struct JoinPanel {
    pub input: TextInput,
    pub state: JoinState,
}

impl JoinPanel {
    pub fn new(address: &str) -> Self {
        let mut input = TextInput::new(ADDRESS_MAX, false);
        input.set_text(address);
        Self { input, state: JoinState::Entry }
    }

    /// Draws the panel over the screen; blocks the pointer below it.
    pub fn draw(&mut self, ui: &mut Ui<'_>, l: &Layouts, keys: &[TextKey]) -> Option<JoinEvent> {
        let mut out = None;
        match self.state.clone() {
            JoinState::Entry => {
                for &k in keys {
                    match self.input.apply(k, &[]) {
                        Some(TextEvent::Submit) => out = submit(&self.input),
                        Some(TextEvent::Escape) => out = Some(JoinEvent::Cancel),
                        _ => {}
                    }
                }
                let hidden: &[&str] = &["WaitModal", "CannotConnectModal"];
                let input = &mut self.input;
                super::walk(ui, &l.join_modal, [0., 0.], hidden, |ui, _, n| match (n.kind.as_str(), n.name.as_str()) {
                    ("GridImageWidget", _) => {
                        grid_image(ui, n);
                        true
                    }
                    ("InputTextBoxWidget", _) => {
                        let style = n.style("fontStyle");
                        let r = tree::rect(ui, n, [0., 0.]);
                        // the layout centres the field's text: a centred area as wide as the text
                        let w = ui.text_width(&input.shown(), &style).min(r.w);
                        let area = Rect::new(r.x + (r.w - w) * 0.5 - ui.px(4.), r.y, w + ui.px(8.), r.h);
                        let area = if style.h == HAlign::Center { area } else { r };
                        input.draw(ui, area, &style.align(HAlign::Left, VAlign::Center), true, [1.; 4], &[]);
                        true
                    }
                    ("ButtonWidget", "Ok") => {
                        if tree::button(ui, "frontend/tcpip/join", n, [0., 0.], !input.text().trim().is_empty()) {
                            out = submit(input);
                        }
                        true
                    }
                    ("ButtonWidget", "Cancel") => {
                        if tree::button(ui, "frontend/tcpip/join", n, [0., 0.], true) {
                            out = Some(JoinEvent::Cancel);
                        }
                        true
                    }
                    _ => false,
                });
            }
            JoinState::Wait => {
                let _ = super::waiting::draw_join(ui, &l.join_modal, super::waiting::JoinModal::Wait, false);
            }
            JoinState::Failed(message) => {
                let enter = keys.contains(&TextKey::Enter) || keys.contains(&TextKey::Escape);
                let mut ok = false;
                let hidden: &[&str] = &["JoinGameInputScreen", "WaitModal"];
                super::walk(ui, &l.join_modal, [0., 0.], hidden, |ui, _, n| match (n.kind.as_str(), n.name.as_str()) {
                    ("GridImageWidget", _) => {
                        grid_image(ui, n);
                        true
                    }
                    ("TextBoxWidget", "FailMessage") if !message.is_empty() => {
                        tree::label(ui, n, [0., 0.], &message);
                        true
                    }
                    ("ButtonWidget", "OkButton") => {
                        ok |= tree::button(ui, "frontend/tcpip/failed", n, [0., 0.], true);
                        true
                    }
                    _ => false,
                });
                if ok || enter {
                    self.state = JoinState::Entry;
                    out = Some(JoinEvent::Dismissed);
                }
            }
        }
        // the TCP/IP panel's lecture and close button stay in every state (the frame keeps the button's niche); the
        // close button is off while the join runs
        if let Some(t) = &l.tcpip {
            if let Some(n) = t.get("JoinServerLecture") {
                tree::draw_static(ui, n, [0., 0.]);
            }
            if let Some(n) = t.get("Cancel") {
                let enabled = self.state != JoinState::Wait;
                if tree::button(ui, "frontend/tcpip/close", n, [0., 0.], enabled) && enabled {
                    out = Some(JoinEvent::Cancel);
                }
            }
        }
        if ui.input.pressed {
            ui.consumed = true;
        }
        out
    }
}

fn submit(input: &TextInput) -> Option<JoinEvent> {
    let text = input.text().trim();
    (!text.is_empty()).then(|| JoinEvent::Join(text.to_string()))
}

fn grid_image(ui: &mut Ui<'_>, n: &Node) {
    if let Some(f) = n.str("filename") {
        let at = tree::origin(ui, n, [0., 0.]);
        ui.image(f, 0, at, [1.; 4]);
    }
}

/// Loads `tcpippanelhd.json` when installed (the join panel draws without its close button otherwise).
pub fn load(assets: &crate::assets::Assets) -> Option<Tree> {
    Tree::load(assets, TCPIP_FILE).ok()
}

/// The text a button node shows with `key` in place of its layout text.
pub fn with_text(n: &Node, key: &str) -> Node {
    let mut n = n.clone();
    if let Value::Object(m) = &mut n.fields {
        m.insert("textString".into(), Value::String(key.into()));
    }
    n
}

#[cfg(test)]
mod tests {
    use super::super::testing::{click, dump, frames, idle, installed};
    use super::*;
    use crate::ui::UiState;

    #[test]
    fn toggle_frames_follow_the_mode_and_the_press() {
        assert_eq!(toggle_look(false, false, 3), (0, PRIVATE_TINT));
        assert_eq!(toggle_look(true, false, 3), (0, [1.; 4]));
        assert_eq!(toggle_look(false, true, 3), (2, [1.; 4]));
        assert_eq!(toggle_look(true, true, 3), (2, [1.; 4]));
        assert_eq!(TcpipMode::default().left_key(), PLAY_KEY, "private is the default");
        assert_eq!(TcpipMode { public: true, ..Default::default() }.left_key(), HOST_KEY);
    }

    /// Installed files: the join panel's entry, wait and failure states draw; typing and Ok return the address;
    /// the close button cancels. Writes `tcpip-join*.png`.
    #[test]
    fn installed_join_panel_types_and_submits() {
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        assert!(l.tcpip.is_some(), "tcpippanelhd.json");
        let (w, h) = (1920, 1080);
        let mut st = UiState::default();
        let mut panel = JoinPanel::new("");
        let keys: Vec<TextKey> = "192.0.2.5:4000".chars().map(TextKey::Char).collect();
        let mut got = Vec::new();
        let list = frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| got.extend(panel.draw(ui, &l, &keys)));
        assert_eq!(panel.input.text(), "192.0.2.5:4000");
        dump("tcpip-join.png", &list, &fonts, w, h);
        let list = frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| got.extend(panel.draw(ui, &l, &[TextKey::Enter])));
        assert_eq!(got, vec![JoinEvent::Join("192.0.2.5:4000".into())]);
        drop(list);
        // the close button (tcpippanelhd Cancel) cancels
        let scale = h as f32 / 2160.;
        let close = l.tcpip.as_ref().unwrap().get("Cancel").unwrap();
        let s = assets.sheet(close.str("filename").unwrap()).unwrap().size();
        let at = [close.anchor[0] * w as f32 + (close.at[0] + s[0] * 0.5) * scale, close.anchor[1] * h as f32 + (close.at[1] + s[1] * 0.5) * scale];
        got.clear();
        frames(&assets, &mut fonts, &mut st, &click(at), w, h, |ui, _| got.extend(panel.draw(ui, &l, &[])));
        assert_eq!(got, vec![JoinEvent::Cancel]);
        panel.state = JoinState::Wait;
        let list = frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| got.extend(panel.draw(ui, &l, &[])));
        dump("tcpip-join-wait.png", &list, &fonts, w, h);
        panel.state = JoinState::Failed("Unable to enter game. Invalid character".into());
        let list = frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| got.extend(panel.draw(ui, &l, &[])));
        dump("tcpip-join-failed.png", &list, &fonts, w, h);
        got.clear();
        frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| got.extend(panel.draw(ui, &l, &[TextKey::Enter])));
        assert_eq!((got, panel.state.clone()), (vec![JoinEvent::Dismissed], JoinState::Entry));
    }

    /// Installed files: character select in the TCP/IP mode. The Online tab is disabled, the left button reads Play
    /// (private) or HOST GAME (public), the party icon flips the mode and shows its last frame while held, Join and
    /// the cog return their events. Writes `tcpip-select-private.png`, `-public.png` and `-pressed.png`.
    #[test]
    fn installed_character_select_tcpip_mode() {
        use super::super::character_select::{CharacterSelect, RosterTab, SelectEvent};
        let (assets, mut fonts) = installed();
        let l = Layouts::load(&assets).expect("installed realm layouts");
        let rows = super::super::character_select::tests::rows();
        let (w, h) = (1920, 1080);
        let scale = h as f32 / 2160.;
        let mut st = UiState::default();
        let mut screen = CharacterSelect::default();
        screen.tcpip = Some(TcpipMode::default());
        screen.set_roster(RosterTab::Offline);
        let play = l.menu.get("QuickPlayButton").unwrap();
        let bs = assets.sheet(play.str("filename").unwrap()).unwrap().size();
        let is = assets.sheet(TOGGLE_SPRITE).unwrap().size();
        let ti = toggle_at(play, bs, is);
        let toggle = [play.anchor[0] * w as f32 + (ti[0] + is[0] * 0.5) * scale, play.anchor[1] * h as f32 + (ti[1] + is[1] * 0.5) * scale];
        assert!(ti[0] + is[0] < play.at[0], "the icon sits left of the left button");
        let mut events = Vec::new();
        let mut run = |screen: &mut CharacterSelect, st: &mut UiState, inputs: &[crate::ui::Input], fonts: &mut crate::text::Fonts| {
            frames(&assets, fonts, st, inputs, w, h, |ui, _| events.extend(screen.draw(ui, &l, &rows, false, &[])))
        };
        let list = run(&mut screen, &mut st, &[idle()], &mut fonts);
        dump("tcpip-select-private.png", &list, &fonts, w, h);
        // held: the last frame
        let held = [crate::ui::Input { cursor: toggle, down: true, pressed: true, dt: 1. / 60., ..Default::default() }];
        let list = run(&mut screen, &mut st, &held, &mut fonts);
        dump("tcpip-select-pressed.png", &list, &fonts, w, h);
        run(&mut screen, &mut st, &[crate::ui::Input { cursor: toggle, released: true, dt: 1. / 60., ..Default::default() }], &mut fonts);
        screen.tcpip = Some(TcpipMode { public: true, ..Default::default() });
        let list = run(&mut screen, &mut st, &[idle()], &mut fonts);
        dump("tcpip-select-public.png", &list, &fonts, w, h);
        // the Online tab does not switch
        let tabs = l.select.get("Tabs").unwrap();
        let tab = crate::jsonc::xy_of(tabs.fields.get("tabSize"));
        let online = [tabs.anchor[0] * w as f32 + (tabs.at[0] + tab[0] * 0.5) * scale, tabs.anchor[1] * h as f32 + (tabs.at[1] + tab[1] * 0.5) * scale];
        run(&mut screen, &mut st, &click(online), &mut fonts);
        // Join on the right button
        let join = l.menu.get("SecondaryContextButton").unwrap();
        let js = assets.sheet(join.str("filename").unwrap()).unwrap().size();
        run(&mut screen, &mut st, &click([join.anchor[0] * w as f32 + (join.at[0] + js[0] * 0.5) * scale, (join.at[1] + js[1] * 0.5) * scale]), &mut fonts);
        // the cog under the left button
        let cog = l.menu.get("OnlinePlaySettingsButton").unwrap();
        let cs = assets.sheet(cog.str("filename").unwrap()).unwrap().size();
        let rect = crate::jsonc::xy_of(cog.fields.get("rect"));
        let own = [cog.anchor[0] - play.anchor[0], cog.anchor[1] - play.anchor[1]];
        let px = [play.anchor[0] * w as f32 + play.at[0] * scale, play.anchor[1] * h as f32 + play.at[1] * scale];
        let cog_at = [px[0] + own[0] * bs[0] * scale + (rect[0] + cs[0] * 0.5) * scale, px[1] + own[1] * bs[1] * scale + (rect[1] + cs[1] * 0.5) * scale];
        run(&mut screen, &mut st, &click(cog_at), &mut fonts);
        assert_eq!(events, vec![SelectEvent::SetPublic(true), SelectEvent::Join(0), SelectEvent::GameSettings]);
        assert_eq!(screen.roster(), RosterTab::Offline);
        assert_eq!(assets.text(HOST_KEY), "HOST GAME");
        assert_eq!(assets.text(JOIN_KEY), "Join");
    }
}
