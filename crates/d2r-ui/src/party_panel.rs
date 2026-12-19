//! The multiplayer Party screen (the game's player roster) drawn from its installed HD layout, shared by every host.
//! Display only: it shows the roster the product supplies and never estimates a missing value. Its buttons report
//! what was clicked and change nothing themselves (no party request is sent by this module or its presenter yet).
//!
//! SOURCE (installed `data/global/ui/layouts/partypanelhd.json`, read through [`Assets::layout`] and
//! `_profilehd.json`; frozen 3.3.93847 host):
//! - root `PartyPanel`: `priority` 5, `rect` `$LeftPanelRect`, `anchor` `$LeftPanelAnchor` (the left panel's place),
//!   `hostileColor` `$FontColorRed`, `yourPartyColor` `$FontColorPartyGreen`, `inAnotherPartyColor`
//!   `$FontColorPartyOrange`, `unpartiedColor` `$FontColorWhite`, `nonHardcoreSquelchXPosition` 835,
//!   `hardcoreSquelchXPosition` 885, `partyFrameFilename` `PANEL\Party\PartyGroupBorder_%dSlots`.
//! - children in drawing order: `ClickCatcherWidget` (`$PanelClickCatcherRect`), `GridImageWidget`
//!   `PanelBackground` (`PANEL\Party\Party_BG`), `LeftHinge`, `Title` (`@PartyScreenTitle` "Party"), the game
//!   information block (`GameInformationBackground` `..._Bnet`, `GameNameHeadingText` `@strGameName`,
//!   `GameNameText` "?", `PasswordHeadingText` `@strPassword`, `PasswordText` "?", each value box with a
//!   `FocusableWidget` tooltip child, `ShowHidePasswordButton` `PANEL\Party\EyeBTN`
//!   `PartyPanelMessage:ShowPassword`), `LeavePartyButton` (`@PartyPanelLeaveButton` "Leave", tooltip `@strParty24`
//!   "Remove yourself from party.", `PartyPanelMessage:LeaveParty`), the vertical `ListWidget` `ListContainer`
//!   (81, 315, 1001 x 1078) with one `ListItemWidget` `FriendsListTemplate` (996 x 130), the `close` button
//!   (`PartyPanelMessage:Close`, sound `cursor_close_window_hd`) and the three empty `ImageWidget`s `PartyBorder0..2`
//!   (layout comment: "Party panel can have up to 3 party groupings ... we use them to look up the images").
//! - `FriendsListTemplate` children: `ListBackground` (`PANEL\Party\CharacterTile` at 0, 5), `PlayerName` (gold,
//!   left / center), `PlayerInfo` (gold, two lines, wrap), `PartyInfoText` (`@Inparty` "In a party", 255 168 0),
//!   the `ToggleButtonWidget`s `LootBodyButton` (x 785), `SquelchPlayerButton` (x 915) and `HostileButton` (x 15,
//!   `PANEL\Party\PVP`, untoggled frames 4 / 5 / 6, toggled 0 / 1 / 3, `disabledTint` red), and the `ButtonWidget`
//!   `InviteButton` (`@Invite` "INVITE", `PartyPanelMessage:ProcessInviteButton`).
//! - Every placement, sprite, frame, colour, style, string key, sound and click message comes from the layout.
//! - STATIC (installed sprites, CASC listing and headers of `data/hd/global/ui/panel/party/`): `party_bg` 1162 x 1507
//!   (one frame, the panel size), `charactertile` 996 x 130, `lootbody` / `squelch` / `pvp` 7 frames of about 75 x
//!   75, `invitebutton` and `leavepartybutton` 4 frames, `eyebtn` 4 frames, and the group borders
//!   `partygroupborder_1slot` (992 x 127), `_2slots` (992 x 258), `_3slots` (387) ... `_7slots`.
//! - STATIC (installed `ui.json`): `LevelAndClassDescription` "Level %d %s"; `partycharama`, `partycharsor`,
//!   `partycharnec`, `partycharpal`, `partycharbar`, `partychardru`, `partycharass`, `partycharwar` (the class names
//!   by the installed `playerclass.txt` `Code`); `strParty1..27` the classic party screen tooltips.
//! - Relation and party state values: `d2_gs::party_roster` (D2MOO, public legacy code reconstruction).
//!
//! HYPOTHESIS:
//! - The list holds the other players only: the borders go up to seven slots (eight players, the local one not
//!   listed) and a one-slot border exists, which only a party seen without the local player needs.
//! - Order: the local player's party first, then the other parties by party id, then players without a party; join
//!   order inside each. Entries follow each other at the template's height; entries past the list height are not
//!   drawn (scrolling UNRESOLVED).
//! - `PlayerName` is drawn in the root colour of the relation: `hostileColor` when either side is hostile, else
//!   `yourPartyColor` (same party), `inAnotherPartyColor` (another party) or `unpartiedColor` (no party); with the
//!   relation unknown, its own style colour.
//! - `PlayerInfo` is `LevelAndClassDescription` with the level and the `partychar<code>` class name; it is left out
//!   while either is unknown. The SD layout's separate `LocationText` has no HD box, so no area is shown.
//! - `InviteButton` with its label while the local player may invite (party state 0), and with `@PartyAccept` "ACCEPT"
//!   while the player invited the local player (state 2): the button's message is `ProcessInviteButton`, the server
//!   accepts from state 2 (`PARTYSCREEN_AcceptInvitation`). The installed `ui.json` has two "ACCEPT" keys: the classic
//!   `Accept` (4151, after `Inparty` 4149 and `Invite` 4150) and `PartyAccept` (27055, in the D2R-era range with
//!   `PartyPanelLeaveButton` 26596). No installed layout names either (STATIC); `PartyAccept` is used here as the
//!   Party-specific D2R key (HYPOTHESIS). `PartyInfoText`
//!   while the player is in another party (state 1). Nothing there for a member of the local player's party (its
//!   border marks it).
//! - clientwire HOOK: `InviteButton` with `@strCancel` "CANCEL" while the local player's own invitation is pending
//!   (state 4); the click is `PartyEvent::Invite` as in states 0 and 2, and the client maps it to the cancel (0x5E 7).
//!   Source: redivivus `UI/Party.cpp` `UI_DrawPartyButtonLabelText` (legacy code reconstruction of 1.14d): the button
//!   type is the party state, 0 -> 0x1036 `Invite`, 2 -> 0x1037 `Accept`, 4 -> 0x13EF, which is the installed
//!   `ui.json` id 5103 `strCancel` "CANCEL" (its tooltip lines 0x1008 / 0x1009 start with `strParty5` "Cancel your
//!   invitation"; the panel draws no button tooltips).
//! - Toggle states from the local player's relation flags: loot (bit 1), squelch (bit 4), hostile (bit 8, the PVP
//!   button's toggled frames). In a hardcore game the loot button shows and the squelch button moves to
//!   `hardcoreSquelchXPosition`; otherwise the loot button is hidden (the classic server toggles corpse looting only
//!   in hardcore, `PARTYSCREEN_ToggleLootability`) and squelch moves to `nonHardcoreSquelchXPosition`. With the game
//!   type unknown both stay at their layout places.
//! - `LeavePartyButton` is enabled when the local player shares a party with another roster member (installed
//!   classic client, wiki `Party panel`; D2R parity unverified).
//! - A party of n listed players gets `partyFrameFilename` with n, drawn at the first entry's `ListBackground`
//!   place, one per `PartyBorder` widget at most.
//! - `GridImageWidget` `PanelBackground` is drawn at the panel origin at its sprite size (one frame of the panel's
//!   size; no grid split is needed).
//!
//! UNRESOLVED, not drawn: `GameNameText` / `PasswordText` while the product has no game name or password (this
//! client joins by ticket; the "?" is a placeholder, not drawn), password masking and the eye button's state, the
//! `%d` border name for one slot (it gives `PartyGroupBorder_1Slots`, the installed file is `_1slot`, so no one-slot
//! border is drawn), the exact border offset, `truncateWithEllipsis`, the `FocusableWidget` tooltips, toggle
//! tooltips (`strParty7..22` are not named by the HD layout), the hostile button's disabled state (level 9 rule,
//! `StrParty26`), the Deafen / `Invite` / `selector` sprites the layout does not name, the controller layout, and
//! scrolling. Every button click is reported as a [`PartyEvent`] only.
use std::collections::BTreeMap;

use serde_json::Value;

use crate::assets::Assets;
use crate::character_panel::format_string;
use crate::draw::Rect;
use crate::jsonc::{self, LRect, Profile};
use crate::layout::WidgetNode;
use crate::style::{button_text, style_of};
use crate::text::{Style, VAlign};
use crate::ui::{Frames, Ui, id};

pub const LAYOUT: &str = "partypanelhd.json";
/// Click messages (SOURCE).
pub const CLOSE_MESSAGE: &str = "PartyPanelMessage:Close";
pub const SHOW_PASSWORD_MESSAGE: &str = "PartyPanelMessage:ShowPassword";
pub const LEAVE_MESSAGE: &str = "PartyPanelMessage:LeaveParty";
pub const INVITE_MESSAGE: &str = "PartyPanelMessage:ProcessInviteButton";
pub const LOOT_MESSAGE: &str = "PartyPanelMessage:ToggleLootBody";
pub const SQUELCH_MESSAGE: &str = "PartyPanelMessage:ToggleSquelchPlayer";
pub const HOSTILE_MESSAGE: &str = "PartyPanelMessage:ToggleHostile";
/// The installed level and class line (module HYPOTHESIS for its use in `PlayerInfo`).
pub const LEVEL_AND_CLASS: &str = "@LevelAndClassDescription";
/// The `InviteButton` label while the player invited the local player (module HYPOTHESIS).
pub const ACCEPT_LABEL: &str = "@PartyAccept";
/// The `InviteButton` label while the local player's invitation is pending (state 4; module note).
pub const CANCEL_LABEL: &str = "@strCancel";
/// The class name key prefix; the installed `playerclass.txt` `Code` follows.
pub const CLASS_KEY_PREFIX: &str = "@partychar";

/// The local player's party state toward a listed player (`d2_gs::party_roster::PartyState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invite {
    CanInvite,
    InParty,
    InvitedBy,
    Invited,
}

/// Resolve installed 1-slot party group border (`PartyGroupBorder_1Slot`) and draw a party
/// member's confirmed current area on line 2 of `PlayerInfo` (`D2R_PARTY_PANEL_POLISH=0` restores prior behavior).
pub fn party_panel_polish_on() -> bool {
    std::env::var("D2R_PARTY_PANEL_POLISH").map_or(true, |v| v.trim() != "0")
}

/// One other player as the product knows it. `None` leaves its part out.
#[derive(Clone, Copy, Debug, Default)]
pub struct PartyMember<'a> {
    pub name: &'a str,
    /// The installed `playerclass.txt` `Code` of the player's class (`ama` .. `war`).
    pub class_code: Option<&'a str>,
    pub level: Option<u32>,
    /// Confirmed localized area name (from S2C 0x7F `nLevelId` + installed `levels.txt`/`levels.json`).
    pub area: Option<&'a str>,
    /// The player's party id; None: no party.
    pub party: Option<u16>,
    /// None: no party state published yet.
    pub invite: Option<Invite>,
    /// The local player's relation flags toward this player; None: not published.
    pub loot: Option<bool>,
    pub squelch: Option<bool>,
    pub hostile: Option<bool>,
    /// This player's hostile flag toward the local player; None: not published.
    pub hostile_to_you: Option<bool>,
    /// True for the local player's own roster entry (hides self-action buttons, excludes self
    /// from `can_leave`, and keeps remote members' indices unchanged when appended at the end).
    pub is_local: bool,
}

/// What the screen shows.
#[derive(Clone, Copy, Debug, Default)]
pub struct PartyFrame<'a> {
    /// The other players, in any order (the panel orders them, module note).
    pub members: &'a [PartyMember<'a>],
    /// The local player's party id; None: no party.
    pub local_party: Option<u16>,
    /// None: the game type is not known.
    pub hardcore: Option<bool>,
    pub game_name: Option<&'a str>,
    pub password: Option<&'a str>,
}

impl PartyFrame<'_> {
    fn can_leave(&self) -> bool {
        self.local_party.is_some_and(|party| self.members.iter().any(|m| !m.is_local && m.party == Some(party)))
    }
}

/// A report from the panel; nothing else happens (module note). `member` indexes [`PartyFrame::members`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartyEvent {
    /// The close button: the panel closed itself.
    Close,
    ShowPassword,
    LeaveParty,
    /// `InviteButton` (`ProcessInviteButton`): an invitation in state 0, an acceptance in state 2 (the member's
    /// [`PartyMember::invite`] tells which).
    Invite { member: usize },
    ToggleLoot { member: usize },
    ToggleSquelch { member: usize },
    ToggleHostile { member: usize },
}

/// One widget of the installed layout, in layout units: panel widgets relative to the panel, template widgets
/// relative to the list entry.
#[derive(Clone, Debug)]
pub struct PartyWidget {
    /// Names from the panel (or the template) down, joined by `/`; an unnamed widget uses its type.
    pub path: String,
    pub kind: String,
    pub rect: LRect,
    pub fields: Value,
    pub style: Option<Style>,
}

impl PartyWidget {
    fn str(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(Value::as_str)
    }
    fn frame(&self, key: &str) -> Option<u32> {
        jsonc::num(self.fields.get(key)).filter(|v| *v >= 0.).map(|v| v as u32)
    }
}

/// The root's relation colours (SOURCE).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RosterColors {
    pub hostile: Option<[f32; 4]>,
    pub your_party: Option<[f32; 4]>,
    pub other_party: Option<[f32; 4]>,
    pub unpartied: Option<[f32; 4]>,
}

/// The list and its entry template.
#[derive(Clone, Debug)]
pub struct ListLayout {
    /// Relative to the panel.
    pub rect: LRect,
    /// The `ListItemWidget` rect (its height is the entry step).
    pub item: LRect,
    pub template: Vec<PartyWidget>,
}

/// The installed panel.
#[derive(Clone, Debug)]
pub struct PartyLayout {
    pub anchor: [f32; 2],
    pub rect: LRect,
    pub panel_scale: f32,
    pub colors: RosterColors,
    /// `nonHardcoreSquelchXPosition`, `hardcoreSquelchXPosition`
    pub squelch_x: [Option<f32>; 2],
    pub frame_filename: Option<String>,
    /// Panel widgets in file (drawing) order, without the list.
    pub widgets: Vec<PartyWidget>,
    pub list: Option<ListLayout>,
    /// Names of the `PartyBorder` widgets (one group border each).
    pub borders: Vec<String>,
    /// Structural problems met while reading (the readable widgets are still kept).
    pub errors: Vec<String>,
}

impl PartyLayout {
    pub fn load(assets: &Assets) -> Result<Self, String> {
        Self::from_tree(&assets.layout(LAYOUT), &assets.profile)
    }

    pub fn from_tree(tree: &Value, profile: &Profile) -> Result<Self, String> {
        let root = WidgetNode::from_value(tree).map_err(|e| format!("{LAYOUT}: {e}"))?;
        if root.kind() != "PartyPanel" {
            return Err(format!("{LAYOUT}: no PartyPanel"));
        }
        let f = root.resolved_fields(profile).unwrap_or(Value::Null);
        let color = |k: &str| jsonc::color_of(f.get(k));
        let mut out = PartyLayout {
            anchor: jsonc::xy_of(f.get("anchor")),
            rect: jsonc::rect_of(f.get("rect")),
            panel_scale: jsonc::rect_scale(f.get("rect")),
            colors: RosterColors {
                hostile: color("hostileColor"),
                your_party: color("yourPartyColor"),
                other_party: color("inAnotherPartyColor"),
                unpartied: color("unpartiedColor"),
            },
            squelch_x: [jsonc::num(f.get("nonHardcoreSquelchXPosition")), jsonc::num(f.get("hardcoreSquelchXPosition"))],
            frame_filename: f.get("partyFrameFilename").and_then(Value::as_str).map(str::to_string),
            widgets: Vec::new(),
            list: None,
            borders: Vec::new(),
            errors: Vec::new(),
        };
        let mut seen = BTreeMap::new();
        let mut widgets = Vec::new();
        let panel = LRect { x: 0., y: 0., w: out.rect.w, h: out.rect.h };
        out.collect(root, "", panel, profile, &mut seen, &mut widgets, true);
        out.widgets = widgets;
        if out.list.is_none() {
            out.errors.push(format!("{LAYOUT}: no ListWidget with a ListItemWidget template"));
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn collect(
        &mut self,
        node: WidgetNode<'_>,
        prefix: &str,
        parent: LRect,
        profile: &Profile,
        seen: &mut BTreeMap<String, usize>,
        out: &mut Vec<PartyWidget>,
        panel: bool,
    ) {
        for child in node.children() {
            let child = match child {
                Ok(c) => c,
                Err(e) => {
                    self.errors.push(format!("{prefix}: {e}"));
                    continue;
                }
            };
            let fields = child.resolved_fields(profile).unwrap_or(Value::Null);
            let rect = if fields.get("fitToParent").and_then(Value::as_bool) == Some(true) {
                parent
            } else {
                let r = jsonc::rect_of(fields.get("rect"));
                LRect { x: parent.x + r.x, y: parent.y + r.y, ..r }
            };
            let name = child.name().unwrap_or(child.kind());
            let base = if prefix.is_empty() { name.to_string() } else { format!("{prefix}/{name}") };
            let n = seen.entry(base.clone()).or_insert(0);
            let path = if *n == 0 { base.clone() } else { format!("{base}#{n}") };
            *n += 1;
            if panel && child.kind() == "ListWidget" {
                if self.list.is_some() {
                    self.errors.push(format!("{path}: a second ListWidget is not drawn"));
                    continue;
                }
                let item = child.children().filter_map(Result::ok).find(|c| c.kind() == "ListItemWidget");
                let Some(item) = item else {
                    self.errors.push(format!("{path}: no ListItemWidget"));
                    continue;
                };
                let item_fields = item.resolved_fields(profile).unwrap_or(Value::Null);
                let item_rect = jsonc::rect_of(item_fields.get("rect"));
                let mut template = Vec::new();
                let mut tseen = BTreeMap::new();
                self.collect(item, "", LRect { x: 0., y: 0., ..item_rect }, profile, &mut tseen, &mut template, false);
                self.list = Some(ListLayout { rect, item: item_rect, template });
                continue;
            }
            if panel && child.kind() == "ImageWidget" && name.starts_with("PartyBorder") && fields.get("filename").is_none() {
                self.borders.push(name.to_string());
                continue;
            }
            let style_value = fields.get("style").filter(|v| v.is_object());
            out.push(PartyWidget {
                path: path.clone(),
                kind: child.kind().to_string(),
                rect,
                style: style_value.map(style_of).or_else(|| (child.kind() == "TextBoxWidget").then(|| style_of(&Value::Null))),
                fields,
            });
            self.collect(child, &path, rect, profile, seen, out, panel);
        }
    }

    pub fn widget(&self, path: &str) -> Option<&PartyWidget> {
        self.widgets.iter().find(|w| w.path == path)
    }

    pub fn template(&self, path: &str) -> Option<&PartyWidget> {
        self.list.as_ref()?.template.iter().find(|w| w.path == path)
    }

    /// The `PlayerName` colour of a member (module HYPOTHESIS); None: the style's own colour.
    pub fn name_color(&self, m: &PartyMember<'_>, local_party: Option<u16>) -> Option<[f32; 4]> {
        let c = self.colors;
        if m.is_local {
            return if local_party.is_some() { c.your_party } else { c.unpartied };
        }
        if m.hostile == Some(true) || m.hostile_to_you == Some(true) {
            return c.hostile;
        }
        match (m.party, local_party) {
            (Some(p), Some(l)) if p == l => c.your_party,
            (Some(_), _) => c.other_party,
            (None, _) => c.unpartied,
        }
    }

    /// The squelch button's x in the template (module HYPOTHESIS); None: the layout's own place.
    pub fn squelch_x(&self, hardcore: Option<bool>) -> Option<f32> {
        hardcore.and_then(|hc| self.squelch_x[usize::from(hc)])
    }

    /// The group border sheet for `slots` listed players (module HYPOTHESIS; `%d` UNRESOLVED for one slot).
    pub fn border_sheet(&self, slots: usize) -> Option<String> {
        self.frame_filename.as_deref().map(|f| f.replacen("%d", &slots.to_string(), 1))
    }

    /// Resolves the installed group border sprite for `slots` listed members.
    /// `partypanelhd.json` specifies `PartyGroupBorder_%dSlots`, while the installed 1-slot sprite is singular
    /// (`PartyGroupBorder_1Slot`).
    pub fn resolved_border_sheet(&self, slots: usize) -> Option<String> {
        let name = self.border_sheet(slots)?;
        if party_panel_polish_on() && slots == 1 {
            if let Some(stem) = name.strip_suffix("1Slots") {
                return Some(format!("{stem}1Slot"));
            }
        }
        Some(name)
    }

    /// Lists every sprite sheet referenced by the party panel (panel widgets, list template
    /// widgets, and 1..=7-slot group borders) so the host can prefetch them off the main thread.
    pub fn sheet_files(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .widgets
            .iter()
            .filter_map(|w| w.str("filename"))
            .map(str::to_owned)
            .collect();
        if let Some(list) = &self.list {
            out.extend(list.template.iter().filter_map(|w| w.str("filename")).map(str::to_owned));
        }
        for slots in 1..=7 {
            if let Some(border) = self.resolved_border_sheet(slots) {
                out.push(border);
            }
        }
        out.retain(|f| !f.is_empty());
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Lists every sprite sheet referenced by the installed party panel layout (`Assets::prefetch_sheets`).
pub fn sheet_files(assets: &Assets) -> Vec<String> {
    PartyLayout::load(assets).map(|l| l.sheet_files()).unwrap_or_default()
}

/// The listed members in the panel's order (module HYPOTHESIS): indices into `frame.members`.
pub fn ordered(frame: &PartyFrame<'_>) -> Vec<usize> {
    let mut order: Vec<usize> = (0..frame.members.len()).collect();
    // A stable sort keeps the product's (join) order inside each group; local hero leads its group.
    order.sort_by_key(|&i| {
        let m = &frame.members[i];
        let local_rank = u8::from(!m.is_local);
        match (m.party, frame.local_party) {
            (Some(p), Some(l)) if p == l => (0u8, local_rank, 0u32),
            (Some(p), _) => (1, local_rank, u32::from(p)),
            (None, _) => (if m.is_local { 0 } else { 2 }, local_rank, 0),
        }
    });
    order
}

/// Runs of consecutive listed members in one party: (first row, rows).
pub fn party_groups(frame: &PartyFrame<'_>, order: &[usize]) -> Vec<(usize, usize)> {
    let mut groups: Vec<(usize, usize)> = Vec::new();
    let mut last: Option<u16> = None;
    for (row, &i) in order.iter().enumerate() {
        let party = frame.members[i].party;
        if party.is_some() {
            // The previous row in the same party belongs to the last group.
            if let Some(g) = groups.last_mut().filter(|_| last == party) {
                g.1 += 1;
            } else {
                groups.push((row, 1));
            }
        }
        last = party;
    }
    groups
}

/// What one template text box shows for a member (module HYPOTHESIS).
fn entry_text(w: &PartyWidget, m: &PartyMember<'_>, local_party: Option<u16>, text: &dyn Fn(&str) -> String) -> Option<String> {
    match w.path.as_str() {
        "PlayerName" => Some(m.name.to_string()),
        "PlayerInfo" => {
            let (level, code) = (m.level?, m.class_code?);
            let class = text(&format!("{CLASS_KEY_PREFIX}{code}"));
            let line1 = format_string(&text(LEVEL_AND_CLASS), &[level.to_string(), class]);
            if party_panel_polish_on() {
                if let Some(area) = m.area.filter(|a| !a.is_empty()) {
                    return Some(format!("{line1}\n{area}"));
                }
            }
            Some(line1)
        }
        "PartyInfoText" => {
            let other_party = m.party.is_some() && m.party != local_party;
            (m.invite == Some(Invite::InParty) && other_party).then(|| w.str("text").map(text).unwrap_or_default())
        }
        _ => w.str("text").map(text),
    }
}

/// Open state of the panel.
#[derive(Default)]
pub struct PartyPanel {
    open: bool,
    /// a modal over the panel takes the input; the panel is still drawn
    blocked: bool,
    /// whether the game password is shown unmasked when supplied
    show_password: bool,
}

impl PartyPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }
    pub fn block_input(&mut self, blocked: bool) {
        self.blocked = blocked;
    }
    pub fn show_password(&self) -> bool {
        self.show_password
    }

    /// Panel origin in output pixels: the layout anchor plus the rect offset.
    pub fn origin(ui: &Ui<'_>, layout: &PartyLayout) -> [f32; 2] {
        ui.anchored(layout.anchor, [layout.rect.x, layout.rect.y])
    }

    /// The panel's screen rect (for world click routing; the click catcher covers it).
    pub fn bounds(ui: &Ui<'_>, layout: &PartyLayout) -> Rect {
        let o = Self::origin(ui, layout);
        let scale = ui.scale * layout.panel_scale;
        Rect::new(o[0], o[1], layout.rect.w * scale, layout.rect.h * scale)
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, layout: &PartyLayout, frame: &PartyFrame<'_>) -> Option<PartyEvent> {
        if !self.open {
            return None;
        }
        let was = ui.blocked;
        ui.blocked |= self.blocked;
        let event = draw_panel(ui, layout, frame, self.show_password);
        ui.blocked = was;
        match event {
            Some(PartyEvent::Close) => self.open = false,
            Some(PartyEvent::ShowPassword) => self.show_password = !self.show_password,
            _ => {}
        }
        event
    }
}

/// A button's frame from its layout keys and its look (SOURCE key names): `frame`, `pressedFrame`, `disabledFrame`,
/// `hoveredFrame` for a `ButtonWidget` (`prefix` ""), `untoggledFrame`, `toggledPressedFrame` ... for a
/// `ToggleButtonWidget` (`prefix` "untoggled" / "toggled").
fn button_frame(w: &PartyWidget, prefix: &str, enabled: bool, held: bool, hovered: bool, defaults: Frames) -> u32 {
    let pick = |s: &str, d: u32| {
        let key = if prefix.is_empty() { s.to_string() } else { format!("{prefix}{}", capital(s)) };
        w.frame(&key).unwrap_or(d)
    };
    if !enabled {
        pick("disabledFrame", defaults.disabled)
    } else if held {
        pick("pressedFrame", defaults.pressed)
    } else if hovered {
        pick("hoveredFrame", defaults.hovered)
    } else {
        pick("frame", defaults.normal)
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
}

fn draw_panel(ui: &mut Ui<'_>, layout: &PartyLayout, frame: &PartyFrame<'_>, show_password: bool) -> Option<PartyEvent> {
    let o = PartyPanel::origin(ui, layout);
    let output_scale = ui.scale;
    let s = output_scale * layout.panel_scale;
    ui.scale = s;
    let px = |r: LRect, at: [f32; 2]| Rect::new(at[0] + r.x * s, at[1] + r.y * s, r.w * s, r.h * s);
    let assets = ui.assets;
    let text = |k: &str| assets.text(k);
    let mut event = None;
    let mut tips: Vec<(String, Rect, String, Value)> = Vec::new();
    let can_leave = frame.can_leave();
    let has_password = frame.password.is_some_and(|p| !p.is_empty());
    let local_level = frame.members.iter().find(|m| m.is_local).and_then(|m| m.level);
    for w in &layout.widgets {
        let r = px(w.rect, o);
        let wid = id(&["party_panel", &w.path]);
        match w.kind.as_str() {
            "ClickCatcherWidget" => {
                let _ = ui.interact(wid, r, true);
            }
            "ImageWidget" | "GridImageWidget" => {
                if let Some(name) = w.str("filename") {
                    ui.image(name, w.frame("frame").unwrap_or(0), [r.x, r.y], [1.; 4]);
                }
            }
            "TextBoxWidget" => {
                let shown = match w.path.as_str() {
                    "GameNameText" => frame.game_name.map(str::to_string),
                    "PasswordText" => frame.password.map(|p| if show_password { p.to_string() } else { "*".repeat(p.chars().count()) }),
                    _ => w.str("text").map(text),
                };
                if let (Some(t), Some(style)) = (shown, w.style) {
                    let clip = r.w > 0. && r.h > 0. && matches!(w.path.as_str(), "GameNameText" | "PasswordText");
                    if clip {
                        ui.push_clip(r);
                    }
                    crate::character_panel::draw_text(ui, &t, style, 1., None, r);
                    if clip {
                        ui.pop_clip();
                    }
                }
            }
            "ButtonWidget" => {
                let enabled = match w.str("onClickMessage") {
                    Some(LEAVE_MESSAGE) => can_leave,
                    Some(SHOW_PASSWORD_MESSAGE) => has_password,
                    _ => true,
                };
                if let Some((resp, rect)) = draw_button(ui, w, "", r, enabled, wid, Frames::default(), None) {
                    if let Some(t) = w.str("tooltipString") {
                        tips.push((w.path.clone(), rect, assets.text(t), w.fields.clone()));
                    }
                    if resp.clicked {
                        event = match w.str("onClickMessage") {
                            Some(CLOSE_MESSAGE) => Some(PartyEvent::Close),
                            Some(SHOW_PASSWORD_MESSAGE) => Some(PartyEvent::ShowPassword),
                            Some(LEAVE_MESSAGE) => Some(PartyEvent::LeaveParty),
                            _ => event,
                        };
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(list) = &layout.list {
        let order = ordered(frame);
        let base = px(list.rect, o);
        let step = list.item.h.max(1.);
        let rows = ((list.rect.h / step).floor() as usize).min(order.len());
        for (row, &i) in order.iter().take(rows).enumerate() {
            let m = &frame.members[i];
            let at = [base.x, base.y + row as f32 * step * s];
            if let Some(e) = draw_entry(ui, layout, list, m, i, row, at, frame, local_level, &mut tips) {
                event = Some(e);
            }
        }
        // Group borders over the tiles (the `PartyBorder` widgets come last in the file).
        // Installed sprites exist for 1..=7 slots; an 8-member party (including the local row)
        // stretches the 7-slot border cleanly across all 8 rows if no 8-slot sprite is installed.
        let tile = layout.template("ListBackground").map_or(LRect::default(), |t| t.rect);
        for (first, n) in party_groups(frame, &order[..rows]).into_iter().take(layout.borders.len()) {
            let at = [base.x + tile.x * s, base.y + (first as f32 * step + tile.y) * s];
            if let Some(name) = layout.resolved_border_sheet(n) {
                if ui.sheet(&name).is_some() {
                    ui.image(&name, 0, at, [1.; 4]);
                } else if n > 7
                    && let Some(fallback) = layout.resolved_border_sheet(7)
                    && let Some(sh) = ui.sheet(&fallback)
                {
                    let h_units = (sh.h as f32 / 7.0) * n as f32;
                    let dst = Rect::new(at[0], at[1], ui.px(sh.frame_w as f32), ui.px(h_units));
                    ui.image_in(&sh, 0, dst, [1.; 4]);
                }
            }
        }
    }
    ui.scale = output_scale;
    for (path, r, t, fields) in tips {
        let style = crate::options::tip_style(ui, &fields);
        ui.tooltip(id(&["party_panel", &path, "tip"]), r, &t, &style);
    }
    event
}

/// A layout button at `r`'s corner at its sprite size, with its label (`label`, else `textString`); None: no sprite.
#[allow(clippy::too_many_arguments)]
fn draw_button(
    ui: &mut Ui<'_>,
    w: &PartyWidget,
    prefix: &str,
    r: Rect,
    enabled: bool,
    wid: crate::ui::Id,
    defaults: Frames,
    label: Option<&str>,
) -> Option<(crate::ui::Resp, Rect)> {
    let sh = w.str("filename").and_then(|f| ui.sheet(f))?;
    let rect = Rect::new(r.x, r.y, ui.px(sh.frame_w as f32), ui.px(sh.h as f32));
    let resp = ui.interact(wid, rect, enabled);
    let f = button_frame(w, prefix, enabled, resp.held, resp.hovered, defaults);
    ui.image_in(&sh, f, rect, [1.; 4]);
    if let Some(label) = label.or_else(|| w.str("textString")) {
        let label = ui.assets.text(label);
        let style = button_text(&w.fields).align(crate::text::HAlign::Center, VAlign::Center);
        ui.text(&label, &style, rect);
    }
    if resp.clicked && enabled {
        if let Some(snd) = w.str("sound").filter(|s| *s != "none") {
            ui.sounds.push(snd.to_string());
        }
    }
    Some((resp, rect))
}

/// Joins an installed one- or two-line `@strParty*` tooltip pair into a clean tooltip string.
fn party_tooltip(assets: &Assets, keys: (&str, Option<&str>)) -> Option<String> {
    let first = assets.text(keys.0);
    if first.is_empty() || first == keys.0 || first.starts_with('@') {
        return None;
    }
    let Some(second_key) = keys.1 else {
        return Some(first.trim().to_string());
    };
    let second = assets.text(second_key);
    if second.is_empty() || second == second_key || second.starts_with('@') {
        return Some(first.trim().to_string());
    }
    Some(format!("{}\n{}", first.trim(), second.trim()))
}

/// Minimum character level required on both players to declare hostility (`PARTYSCREEN_ToggleHostile`).
pub const HOSTILE_MIN_LEVEL: u32 = 9;

/// True when declaring hostility against `m` is blocked by the classic level-9 rule.
pub fn hostile_level_locked(m: &PartyMember<'_>, local_level: Option<u32>) -> bool {
    m.hostile == Some(false)
        && (m.level.is_some_and(|l| l < HOSTILE_MIN_LEVEL) || local_level.is_some_and(|l| l < HOSTILE_MIN_LEVEL))
}

/// True when a member cannot receive or accept a party invitation because either side is hostile.
pub fn invite_blocked_by_hostility(m: &PartyMember<'_>) -> bool {
    m.hostile == Some(true) || m.hostile_to_you == Some(true)
}

#[allow(clippy::too_many_arguments)]
fn draw_entry(
    ui: &mut Ui<'_>,
    layout: &PartyLayout,
    list: &ListLayout,
    m: &PartyMember<'_>,
    index: usize,
    row: usize,
    at: [f32; 2],
    frame: &PartyFrame<'_>,
    local_level: Option<u32>,
    tips: &mut Vec<(String, Rect, String, Value)>,
) -> Option<PartyEvent> {
    let s = ui.scale;
    let assets = ui.assets;
    let text = |k: &str| assets.text(k);
    let row_key = row.to_string();
    let polish_on = party_panel_polish_on();
    let mut event = None;
    for w in &list.template {
        let mut rect = w.rect;
        let r = |rect: LRect| Rect::new(at[0] + rect.x * s, at[1] + rect.y * s, rect.w * s, rect.h * s);
        let wid = id(&["party_panel", "row", &row_key, &w.path]);
        match w.kind.as_str() {
            "ImageWidget" => {
                if let Some(name) = w.str("filename") {
                    let p = r(rect);
                    ui.image(name, w.frame("frame").unwrap_or(0), [p.x, p.y], [1.; 4]);
                }
            }
            "TextBoxWidget" => {
                let (Some(t), Some(mut style)) = (entry_text(w, m, frame.local_party, &text), w.style) else { continue };
                if w.path == "PlayerName" {
                    if let Some(c) = layout.name_color(m, frame.local_party) {
                        style.color = c;
                    }
                }
                let leading = jsonc::num(w.fields.get("style").and_then(|v| v.get("spacing")).and_then(|v| v.get("leading"))).unwrap_or(1.);
                let box_rect = r(rect);
                let clip = box_rect.w > 0. && box_rect.h > 0.;
                if clip {
                    ui.push_clip(box_rect);
                }
                crate::character_panel::draw_text(ui, &t, style, leading, None, box_rect);
                if clip {
                    ui.pop_clip();
                }
            }
            "ToggleButtonWidget" => {
                if m.is_local {
                    continue;
                }
                let (toggled, message) = match w.str("onClickMessage") {
                    Some(LOOT_MESSAGE) => {
                        if frame.hardcore == Some(false) {
                            continue;
                        }
                        (m.loot, LOOT_MESSAGE)
                    }
                    Some(SQUELCH_MESSAGE) => {
                        if let Some(x) = layout.squelch_x(frame.hardcore) {
                            rect.x = x;
                        }
                        (m.squelch, SQUELCH_MESSAGE)
                    }
                    Some(HOSTILE_MESSAGE) => (m.hostile, HOSTILE_MESSAGE),
                    _ => continue,
                };
                let prefix = if toggled == Some(true) { "toggled" } else { "untoggled" };
                let defaults = if toggled == Some(true) {
                    Frames { normal: 4, pressed: 5, disabled: 2, hovered: 6 }
                } else {
                    Frames::default()
                };
                let level_locked = message == HOSTILE_MESSAGE && hostile_level_locked(m, local_level);
                let enabled = match message {
                    LOOT_MESSAGE => frame.hardcore == Some(true) && toggled.is_some(),
                    HOSTILE_MESSAGE => toggled.is_some() && !level_locked,
                    _ => toggled.is_some(),
                };
                if let Some((resp, btn_rect)) = draw_button(ui, w, prefix, r(rect), enabled, wid, defaults, None) {
                    if polish_on {
                        let tip = if level_locked {
                            party_tooltip(assets, ("@StrParty26", None))
                                .or_else(|| Some("You must be at least level 9 to go hostile.".to_string()))
                        } else {
                            let tip_keys = match (message, toggled == Some(true)) {
                                (HOSTILE_MESSAGE, false) => Some(("@strParty7", Some("@strParty8"))),
                                (HOSTILE_MESSAGE, true) => Some(("@strParty9", Some("@strParty10"))),
                                (LOOT_MESSAGE, false) => Some(("@strParty11", Some("@strParty12"))),
                                (LOOT_MESSAGE, true) => Some(("@strParty13", Some("@strParty14"))),
                                (SQUELCH_MESSAGE, false) => Some(("@strParty19", None)),
                                (SQUELCH_MESSAGE, true) => Some(("@strParty22", None)),
                                _ => None,
                            };
                            tip_keys.and_then(|keys| party_tooltip(assets, keys))
                        };
                        if let Some(text) = tip {
                            tips.push((format!("row_{row_key}_{}", w.path), btn_rect, text, w.fields.clone()));
                        }
                    }
                    if resp.clicked {
                        event = Some(match message {
                            LOOT_MESSAGE => PartyEvent::ToggleLoot { member: index },
                            SQUELCH_MESSAGE => PartyEvent::ToggleSquelch { member: index },
                            _ => PartyEvent::ToggleHostile { member: index },
                        });
                    }
                }
            }
            "ButtonWidget" if w.str("onClickMessage") == Some(INVITE_MESSAGE) => {
                if m.is_local || invite_blocked_by_hostility(m) {
                    continue;
                }
                let (label, tip_keys) = match m.invite {
                    Some(Invite::CanInvite) => (None, Some(("@strParty1", Some("@strParty2")))),
                    Some(Invite::InvitedBy) => (Some(ACCEPT_LABEL), Some(("@strParty3", Some("@strParty4")))),
                    Some(Invite::Invited) => (Some(CANCEL_LABEL), Some(("@strParty5", Some("@strParty6")))), // The cancel (module note)
                    _ => continue,
                };
                if let Some((resp, btn_rect)) = draw_button(ui, w, "", r(rect), true, wid, Frames::default(), label) {
                    if polish_on && let Some(text) = tip_keys.and_then(|keys| party_tooltip(assets, keys)) {
                        tips.push((format!("row_{row_key}_{}", w.path), btn_rect, text, w.fields.clone()));
                    }
                    if resp.clicked {
                        event = Some(PartyEvent::Invite { member: index });
                    }
                }
            }
            _ => {}
        }
    }
    event
}

#[cfg(test)]
mod tests;
