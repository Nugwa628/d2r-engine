//! The gameplay Waypoints panel (the destination list a waypoint opens), drawn from its installed HD layouts and
//! shared by the offline host and the live client. It draws the act tabs, the localized destination names and the
//! per-destination state the product confirms in an explicit [`WaypointsView`]. It never travels: a click on an
//! unlocked destination is returned as [`WaypointsAction::Choose`] and nothing is sent.
//!
//! SOURCE (installed `data/global/ui/layouts`, host 3.3.93847, through [`Assets::layout`] and `_profilehd.json`):
//! - `waypointspaneloriginalhd.json`, root `WaypointsPanel` `WaypointsPanelOriginal`: `rect` `$LeftPanelRect`,
//!   `anchor` `$LeftPanelAnchor`, `buttonOffset` 123, `selectableFontColor` `$FontColorGoldYellow`,
//!   `selectableFrames` [0, 1], `currentFontColor` `$FontColorBlue`, `defaultFontColor` (105, 105, 105, 255),
//!   `terrorZoneFontColor` (135, 82, 161, 255).
//! - children in drawing order: `ClickCatcher` (`$PanelClickCatcherRect`), `Background`
//!   (`PANEL\Waypoints\Waypoints_Base`, frame 0), `LeftHinge`, `WaypointsTitle` (`@Waypoint`, `$StyleTitleBlock`,
//!   `$InGamePanelTitleRect`), the `TabBarWidget` `Tabs` ((148, 201), 4 tabs of 215 x 70, padding 0,
//!   `PANEL\Waypoints\Waypoints_Tab_Original`, inactive frame 1, active frame 0, labels I..IV of the listed I..V,
//!   `$MediumLargeFontSize`, `$TabsActiveTextColor` / `$TabsInactiveTextColor`, `Waypoints:SelectTab`), the
//!   `Templates` widget (`UnselectableButtonTemplate`: `ButtonWidget` at (152, 264),
//!   `PANEL\Waypoints\Waypoints_Button_Disabled`, `Waypoints:SelectWaypoint`, `$MediumPanelFontSize`,
//!   `$FontColorLightGray`, `text/rect` x 210, child `TerrorZone` (47, 28) `PANEL\Waypoints\terror_zone_icon`
//!   `visible` false; `SelectableButton` `PANEL\Waypoints\Waypoints_Button`; `CurrentButton`
//!   `PANEL\Waypoints\Waypoints_Button_Active`), `CloseButton` (`PANEL\closebtn_4x` at (1075, 9), hovered frame 3,
//!   `@strClose`, `cursor_close_window_hd`, `Waypoints:CloseWaypointPanel`) and `Overlay`
//!   (`PANEL\Waypoints\Waypoints_Overlay` at (150, 201)).
//! - `waypointspanelexpansionhd.json` is `basedOn` the original, omits `Overlay` and changes `Tabs`: `PANEL\Waypoints\Waypoints_Tab`,
//!   5 tabs of 174 x 70, padding -1, labels I..V.
//! - Sprites (installed headers): `Waypoints_Button` and `_Active` 3 frames of 858 x 129, `_Disabled` 2 frames of
//!   857 x 129, `Waypoints_Tab` 2 frames of 174 x 82, `_Tab_Original` 2 of 216 x 81, `terror_zone_icon` 3 frames of
//!   88 x 70, `Waypoints_Overlay` 857 x 1106, `Waypoints_Base` 1162 x 1507.
//! - Destinations: `data/global/excel/levels.txt` columns `Id`, `Act` (0-based), `Waypoint` (255 / empty = none) and
//!   `LevelName`. The installed table lists 39 waypoints, 0..38: act I 0..8, II 9..17, III 18..26, IV 27..29,
//!   V 30..38. The names are `data/local/lng/strings/levels.json` rows whose `Key` is the `LevelName` (`Key`
//!   `Halls of Death's Calling` is shown as "Halls of Pain"). `@Waypoint` is the `objects.json` row `Waypoint`, which
//!   the shared [`Assets`] string tables do not load.
//!
//! Legacy code reconstruction (D2MOO 2d432281b95a, MIT; D2R parity is a HYPOTHESIS):
//! - `D2WaypointDataStrc` ("history") is 8 u16 words. Waypoint `w` (< 112) is activated when bit `w & 15` of word
//!   `w / 16 + 1` is set (`WAYPOINTS_IsActivated`); word 0 holds a validity marker (`0x102` after allocation).
//! - Server message 0x63 `D2GSPacketSrv63`: unit id (u32, the waypoint object), then the 8 history words
//!   ([`WaypointMenuMessage`]); 0x15 = 21 bytes with the id (`D2PacketDef_staticchecks.cpp`).
//! - Client message 0x49 `D2GSPacketClt49` (9 bytes): waypoint unit id (i32), destination level id (i32). This
//!   module does not send it; the server's acceptance rules were not read.
//!
//! STATIC / HYPOTHESIS:
//! - Destination `i` of a tab is placed at the template rect + (0, `i * buttonOffset`), in waypoint-number order.
//!   The ninth button (`i` 8) ends at 1377, 70 units below the Classic overlay (201 + 1106 = 1307); this mismatch is
//!   UNRESOLVED.
//! - State mapping: [`WaypointState::Unlocked`] draws `SelectableButton` with `selectableFrames` [normal, hovered] and
//!   `selectableFontColor`; [`WaypointState::Current`] draws `CurrentButton` frame 0 (the blue icon) with
//!   `defaultFontColor`; [`WaypointState::Locked`] and [`WaypointState::Unknown`] draw the template's disabled sprite
//!   frame 0 with `defaultFontColor` (the panel field is taken over the template's own `textColor`). Only `Unlocked`
//!   is clickable.
//! - Retail draws the current name gray (`defaultFontColor`), not `currentFontColor`.
//! - The label is left-aligned at `text/rect` x inside the button and vertically centred.
//! - A destination the product marks as a terror zone shows the `TerrorZone` child (frame 0) and uses
//!   `terrorZoneFontColor` in every state.
//! - The original layout is used for a classic character, the expansion layout for an expansion character; the
//!   classic layout shows acts I..IV.
//! - Every tab can be selected. [`WaypointsPanel::open_at`] shows the act of the `Current` destination.
//!
//! Interaction (installed UI evidence; see also [`WaypointsPanel::dismiss`]):
//! - Mouse only on PC. The PC HD layouts carry no focus member; the controller layouts
//!   (`controller/waypointspanel{original,expansion}hd.json`, `basedOn` the PC pair) add the focus parts:
//!   `focusIndicatorFilename` `Controller/HoverImages/WaypointItem_Hover` on the button template, `focusOnMouseOver`
//!   and the left / right tab indicators on `Tabs`, `buttonOffset` 140, `$ConsoleCenterPanelRect`, and no `Overlay`
//!   or `CloseButton` of their own (STATIC: keyboard / pad focus belongs to the controller UI, which this module does
//!   not draw).
//! - Hover: an `Unlocked` button shows `selectableFrames[1]`; no hover sound or tooltip is listed for a destination
//!   button. The close button lists `@strClose` and `cursor_close_window_hd` (played by [`Ui::button`], as in the
//!   quest log and the stash).
//! - Keyboard dismissal: no key field is in the panel layout. Clear Screen (key file command 38, `CfgClearScreen`,
//!   default Space, MEASURED `asd.key`) closes the open panels in the public control guides, and Esc closes open
//!   panels before the game menu in the classic game (community knowledge). Both are HYPOTHESIS for this panel; the
//!   host maps them to [`WaypointsPanel::dismiss`], which closes locally and sends nothing.
//! - While the host's modal (the drop gold dialog) is up, [`WaypointsPanel::block_input`] keeps the panel drawn
//!   without clicks or hover, as [`crate::stash_panel::StashPanel::block_input`].
//!
//! UNRESOLVED: the Classic overlay / ninth-button overlap above; the meaning of the third frame of the button sprites, the
//! second of the disabled sprite and of the terror icon; whether the retail panel hides locked destinations or
//! shows `nowaypoints` ("No Other Waypoints Activated", ui.json, not referenced by the layout); the opening tab rule;
//! when the host may send the travel message (held); the controller layouts (not drawn).
use std::collections::HashMap;

use serde_json::Value;

use crate::assets::Assets;
use crate::draw::Rect;
use crate::jsonc::{self, LRect, Profile};
use crate::quest_log_panel::{Button, Image, TabBar, TextBox};
use crate::style::{button_text, style_of};
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{Frames, Ui, id};

pub const ORIGINAL: &str = "waypointspaneloriginalhd.json";
pub const EXPANSION: &str = "waypointspanelexpansionhd.json";
pub const LEVELS_TABLE: &str = "data/global/excel/levels.txt";
pub const LEVELS_STRINGS: &str = "data/local/lng/strings/levels.json";
pub const OBJECTS_STRINGS: &str = "data/local/lng/strings/objects.json";
/// The string column the shared assets use for every other table.
pub const DEFAULT_LANGUAGE: &str = "enUS";
pub const SELECT_TAB_MESSAGE: &str = "Waypoints:SelectTab";
pub const SELECT_WAYPOINT_MESSAGE: &str = "Waypoints:SelectWaypoint";
pub const CLOSE_MESSAGE: &str = "Waypoints:CloseWaypointPanel";
/// `levels.txt` `Waypoint` value of a level without a waypoint.
pub const NO_WAYPOINT: u8 = 255;
/// Waypoint bits of the history (`7 * 8 * sizeof(short)`, legacy code reconstruction).
pub const WAYPOINT_FLAG_BITS: u16 = 112;
/// Bytes of server message 0x63 after its id: unit id + 8 history words (legacy code reconstruction).
pub const WAYPOINT_MENU_PAYLOAD: usize = 20;

/// Which installed layout is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Original,
    Expansion,
}

impl Variant {
    pub fn file(self) -> &'static str {
        match self {
            Variant::Original => ORIGINAL,
            Variant::Expansion => EXPANSION,
        }
    }
}

/// The inventory variant of the same character (Classic -> Original).
impl From<crate::inventory_layout::Variant> for Variant {
    fn from(v: crate::inventory_layout::Variant) -> Self {
        match v {
            crate::inventory_layout::Variant::Classic => Variant::Original,
            crate::inventory_layout::Variant::Expansion => Variant::Expansion,
        }
    }
}

// ---------------------------------------------------------------- destinations

/// One waypoint destination of `levels.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    /// `Waypoint` column, the history bit
    pub waypoint: u8,
    /// `Id` column
    pub level_id: u16,
    /// `Act` column, 0-based (= tab)
    pub act: u8,
    /// `LevelName` column, the `levels.json` key
    pub name_key: String,
}

/// The installed destinations per act, in waypoint-number order.
#[derive(Clone, Debug, Default)]
pub struct Destinations {
    acts: Vec<Vec<Destination>>,
}

impl Destinations {
    /// `read` is any installed-file reader (`data/...` path -> bytes).
    pub fn load(read: impl Fn(&str) -> Result<Vec<u8>, String>) -> Result<Self, String> {
        let bytes = read(LEVELS_TABLE).map_err(|e| format!("{LEVELS_TABLE}: {e}"))?;
        Self::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| format!("{LEVELS_TABLE}: {e}"))
    }

    /// `tsv` = the tab-separated `levels.txt` with its header row.
    pub fn parse(tsv: &str) -> Result<Self, String> {
        let mut lines = tsv.lines();
        let header: Vec<&str> = lines.next().ok_or("empty table")?.split('\t').map(str::trim).collect();
        let col = |n: &str| header.iter().position(|h| *h == n).ok_or_else(|| format!("no {n} column"));
        let (id_col, act_col, wp_col, name_col) = (col("Id")?, col("Act")?, col("Waypoint")?, col("LevelName")?);
        let mut acts: Vec<Vec<Destination>> = Vec::new();
        for line in lines {
            let f: Vec<&str> = line.split('\t').map(str::trim).collect();
            let get = |i: usize| f.get(i).copied().unwrap_or("");
            let Ok(waypoint) = get(wp_col).parse::<u8>() else { continue };
            if waypoint == NO_WAYPOINT {
                continue;
            }
            let (Ok(level_id), Ok(act)) = (get(id_col).parse::<u16>(), get(act_col).parse::<u8>()) else {
                return Err(format!("waypoint {waypoint}: no numeric Id / Act"));
            };
            if acts.iter().flatten().any(|d| d.waypoint == waypoint) {
                // Keep the first row when a table reuses a waypoint index so the panel still loads.
                continue;
            }
            let a = usize::from(act);
            if acts.len() <= a {
                acts.resize(a + 1, Vec::new());
            }
            acts[a].push(Destination { waypoint, level_id, act, name_key: get(name_col).to_string() });
        }
        for a in &mut acts {
            a.sort_by_key(|d| d.waypoint);
        }
        Ok(Destinations { acts })
    }

    /// Acts with at least one row (0-based count).
    pub fn acts(&self) -> usize {
        self.acts.len()
    }

    /// The destinations of act `act` (0-based) in waypoint-number order.
    pub fn act(&self, act: usize) -> &[Destination] {
        self.acts.get(act).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn iter(&self) -> impl Iterator<Item = &Destination> {
        self.acts.iter().flatten()
    }

    pub fn by_waypoint(&self, waypoint: u8) -> Option<&Destination> {
        self.iter().find(|d| d.waypoint == waypoint)
    }

    pub fn by_level(&self, level_id: u16) -> Option<&Destination> {
        self.iter().find(|d| d.level_id == level_id)
    }

    /// One past the highest waypoint number (the length of a state list indexed by waypoint).
    pub fn waypoint_count(&self) -> usize {
        self.iter().map(|d| usize::from(d.waypoint) + 1).max().unwrap_or(0)
    }
}

// ---------------------------------------------------------------- strings

/// Destination names (`levels.json`) and the title (`objects.json`) of one language column.
#[derive(Clone, Debug, Default)]
pub struct WaypointNames {
    levels: HashMap<String, String>,
    objects: HashMap<String, String>,
}

fn string_table(json: &str, language: &str) -> Result<HashMap<String, String>, String> {
    let v: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    let rows = v.as_array().ok_or("strings table is not an array")?;
    Ok(rows
        .iter()
        .filter_map(|r| Some((r.get("Key")?.as_str()?.to_string(), r.get(language)?.as_str()?.to_string())))
        .collect())
}

impl WaypointNames {
    /// `read` is any installed-file reader; `language` a strings column (`enUS`, `deDE`, ...). `objects.json` is
    /// optional (only the title uses it).
    pub fn load(read: impl Fn(&str) -> Result<Vec<u8>, String>, language: &str) -> Result<Self, String> {
        let levels = read(LEVELS_STRINGS).map_err(|e| format!("{LEVELS_STRINGS}: {e}"))?;
        let objects = read(OBJECTS_STRINGS).ok();
        Self::parse(&String::from_utf8_lossy(&levels), objects.as_deref().map(String::from_utf8_lossy).as_deref(), language)
    }

    pub fn parse(levels_json: &str, objects_json: Option<&str>, language: &str) -> Result<Self, String> {
        Ok(WaypointNames {
            levels: string_table(levels_json, language).map_err(|e| format!("{LEVELS_STRINGS}: {e}"))?,
            objects: match objects_json {
                Some(j) => string_table(j, language).map_err(|e| format!("{OBJECTS_STRINGS}: {e}"))?,
                None => HashMap::new(),
            },
        })
    }

    /// The installed name, or `None` (nothing is drawn).
    pub fn name(&self, d: &Destination) -> Option<&str> {
        self.levels.get(&d.name_key).map(String::as_str)
    }

    /// A layout `@Key` text resolved in `objects.json` then `levels.json`.
    pub fn layout_text(&self, text: &str) -> Option<&str> {
        let key = text.strip_prefix('@')?;
        self.objects.get(key).or_else(|| self.levels.get(key)).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.levels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.levels.is_empty()
    }
}

// ---------------------------------------------------------------- server data

/// Server message 0x63 after its id byte (legacy code reconstruction, `D2GSPacketSrv63`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaypointMenuMessage {
    /// the waypoint object
    pub unit_id: u32,
    /// `D2WaypointDataStrc::nFlags`
    pub history: [u16; 8],
}

impl WaypointMenuMessage {
    /// `payload` = the 20 bytes after the message id.
    pub fn parse(payload: &[u8]) -> Option<Self> {
        if payload.len() != WAYPOINT_MENU_PAYLOAD {
            return None;
        }
        let mut history = [0u16; 8];
        for (i, w) in history.iter_mut().enumerate() {
            *w = u16::from_le_bytes([payload[4 + 2 * i], payload[5 + 2 * i]]);
        }
        Some(WaypointMenuMessage { unit_id: u32::from_le_bytes(payload[0..4].try_into().ok()?), history })
    }

    /// `WAYPOINTS_IsActivated`; `None` past the history.
    pub fn is_activated(&self, waypoint: u8) -> Option<bool> {
        let w = u16::from(waypoint);
        (w < WAYPOINT_FLAG_BITS).then(|| self.history[usize::from(w / 16 + 1)] & (1 << (w & 15)) != 0)
    }
}

/// What the product confirms about one destination.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WaypointState {
    /// No confirmed data: drawn like `Locked`, never clickable.
    #[default]
    Unknown,
    Locked,
    Unlocked,
    /// The waypoint the player is using.
    Current,
}

impl WaypointState {
    pub fn clickable(self) -> bool {
        self == WaypointState::Unlocked
    }
}

/// States indexed by waypoint number from a received 0x63 history. `current_level` is the level of the waypoint
/// the product knows the player is using (HYPOTHESIS: the menu's own waypoint); an activated waypoint of that level
/// is `Current`. Numbers without a destination stay `Unknown`.
pub fn states_from_menu(destinations: &Destinations, menu: &WaypointMenuMessage, current_level: Option<u16>) -> Vec<WaypointState> {
    let mut out = vec![WaypointState::Unknown; destinations.waypoint_count()];
    for d in destinations.iter() {
        out[usize::from(d.waypoint)] = match menu.is_activated(d.waypoint) {
            Some(true) if current_level == Some(d.level_id) => WaypointState::Current,
            Some(true) => WaypointState::Unlocked,
            Some(false) => WaypointState::Locked,
            None => WaypointState::Unknown,
        };
    }
    out
}

/// States indexed by waypoint number from the product's own activation list (`unlocked[w]` = the confirmed bit of
/// waypoint `w`) and the confirmed current waypoint. A destination past the list is `Unknown`; `here` is `Current`
/// only when its bit is set.
pub fn states_from_bits(destinations: &Destinations, unlocked: &[bool], here: Option<u8>) -> Vec<WaypointState> {
    let mut out = vec![WaypointState::Unknown; destinations.waypoint_count()];
    for d in destinations.iter() {
        out[usize::from(d.waypoint)] = match unlocked.get(usize::from(d.waypoint)) {
            Some(true) if here == Some(d.waypoint) => WaypointState::Current,
            Some(true) => WaypointState::Unlocked,
            Some(false) => WaypointState::Locked,
            None => WaypointState::Unknown,
        };
    }
    out
}

/// What the product confirms for this frame. Missing entries are `Unknown` / not a terror zone.
#[derive(Clone, Copy, Debug, Default)]
pub struct WaypointsView<'a> {
    /// indexed by waypoint number
    pub states: &'a [WaypointState],
    /// indexed by waypoint number; `true` only for a confirmed terror zone
    pub terror: &'a [bool],
}

impl WaypointsView<'_> {
    pub fn state(&self, waypoint: u8) -> WaypointState {
        self.states.get(usize::from(waypoint)).copied().unwrap_or_default()
    }

    pub fn terror(&self, waypoint: u8) -> bool {
        self.terror.get(usize::from(waypoint)).copied().unwrap_or(false)
    }

    /// The `Current` destination, if the product confirms one.
    pub fn current(&self) -> Option<u8> {
        self.states.iter().position(|s| *s == WaypointState::Current).and_then(|i| u8::try_from(i).ok())
    }
}

// ---------------------------------------------------------------- layout

/// How one destination button is drawn (see the module note).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntryLook<'a> {
    pub file: &'a str,
    pub frame: u32,
    pub hovered_frame: u32,
    pub color: [f32; 4],
    pub clickable: bool,
    pub terror_icon: bool,
}

/// The installed panel of one variant.
#[derive(Clone, Debug)]
pub struct WaypointsLayout {
    pub variant: Variant,
    pub anchor: [f32; 2],
    pub rect: LRect,
    /// The root rect scale in the active installed profile.
    pub panel_scale: f32,
    pub click_catcher: LRect,
    pub background: Option<Image>,
    pub left_hinge: Option<Image>,
    pub title: Option<TextBox>,
    pub tabs: TabBar,
    /// `UnselectableButtonTemplate` top-left relative to the panel
    pub button_at: [f32; 2],
    pub button_offset: f32,
    pub button_message: Option<String>,
    /// `text/rect` relative to the button
    pub label_rect: LRect,
    pub label_style: Style,
    pub unselectable_file: String,
    pub selectable_file: Option<String>,
    pub current_file: Option<String>,
    pub selectable_frames: Vec<u32>,
    pub selectable_color: [f32; 4],
    /// `currentFontColor`; loaded but not drawn.
    pub current_color: [f32; 4],
    pub default_color: [f32; 4],
    pub terror_color: Option<[f32; 4]>,
    /// `TerrorZone`, relative to the button
    pub terror_icon: Option<Image>,
    pub close: Option<Button>,
    pub overlay: Option<Image>,
}

fn image(name: Option<&str>, f: &Value) -> Option<Image> {
    let file = f.get("filename").and_then(Value::as_str).filter(|s| !s.is_empty())?;
    let r = jsonc::rect_of(f.get("rect"));
    Some(Image { name: name.map(str::to_string), file: file.to_string(), at: [r.x, r.y], frame: jsonc::num(f.get("frame")).unwrap_or(0.) as u32 })
}

fn text_box(f: &Value) -> TextBox {
    TextBox {
        rect: jsonc::rect_of(f.get("rect")),
        text: f.get("text").and_then(Value::as_str).map(str::to_string),
        style: style_of(f.get("style").filter(|s| s.is_object()).unwrap_or(&Value::Null)),
    }
}

fn button(f: &Value) -> Option<Button> {
    let file = f.get("filename").and_then(Value::as_str)?.to_string();
    let r = jsonc::rect_of(f.get("rect"));
    let d = Frames::default();
    let frame = |k: &str, v: u32| jsonc::num(f.get(k)).map_or(v, |n| n as u32);
    let s = |k: &str| f.get(k).and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "none").map(str::to_string);
    Some(Button {
        at: [r.x, r.y],
        file,
        frames: Frames { normal: frame("frame", d.normal), pressed: frame("pressedFrame", d.pressed), disabled: frame("disabledFrame", d.disabled), hovered: frame("hoveredFrame", d.hovered) },
        label: s("textString"),
        label_style: button_text(f),
        tooltip: s("tooltipString"),
        sound: s("sound"),
        message: s("onClickMessage"),
        fields: f.clone(),
    })
}

fn frames_of(v: Option<&Value>) -> Vec<u32> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(|x| jsonc::num(Some(x))).map(|x| x as u32).collect()).unwrap_or_default()
}

fn filename(f: Option<Value>) -> Option<String> {
    f?.get("filename").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

impl WaypointsLayout {
    /// Reads the installed layout of `variant` with its `basedOn` chain.
    pub fn load(assets: &Assets, variant: Variant) -> Result<Self, String> {
        let tree = crate::inventory_layout::merged(assets, variant.file(), 0);
        let mut layout = Self::from_tree(&tree, &assets.profile, variant)?;
        // The five-tab layout omits the Classic overlay. Drawing the inherited sprite
        // puts its lower edge across the ninth destination in the Expansion panel.
        if jsonc::find(&assets.layout(variant.file()), "Overlay").is_none() {
            layout.overlay = None;
        }
        Ok(layout)
    }

    /// `tree` = the merged layout.
    pub fn from_tree(tree: &Value, profile: &Profile, variant: Variant) -> Result<Self, String> {
        let file = variant.file();
        if tree.get("type").and_then(Value::as_str) != Some("WaypointsPanel") {
            return Err(format!("{file}: no WaypointsPanel"));
        }
        let root = tree.get("fields").map(|f| profile.resolve(f)).unwrap_or(Value::Null);
        let get = |name: &str| jsonc::fields(tree, profile, name);
        let need = |name: &str| get(name).ok_or_else(|| format!("{file}: no {name}"));
        let color = |k: &str| jsonc::color_of(root.get(k)).ok_or_else(|| format!("{file}: no {k}"));
        let tf = need("Tabs")?;
        let count = jsonc::num(tf.get("tabCount")).ok_or_else(|| format!("{file}: Tabs has no tabCount"))? as usize;
        let labels = (0..count)
            .map(|i| tf.get("textStrings").and_then(|a| a.get(i)).and_then(Value::as_str).unwrap_or("").to_string())
            .collect();
        let tab_at = jsonc::rect_of(tf.get("rect"));
        let tabs = TabBar {
            at: [tab_at.x, tab_at.y],
            file: tf.get("filename").and_then(Value::as_str).ok_or_else(|| format!("{file}: Tabs has no filename"))?.to_string(),
            size: jsonc::xy_of(tf.get("tabSize")),
            padding: jsonc::xy_of(tf.get("tabPadding")),
            active_frames: frames_of(tf.get("activeFrames")),
            inactive_frames: frames_of(tf.get("inactiveFrames")),
            labels,
            style: style_of(tf.get("textStyle").filter(|s| s.is_object()).unwrap_or(&Value::Null)).align(HAlign::Center, VAlign::Center),
            active_color: jsonc::color_of(tf.get("activeTextColor")).unwrap_or(crate::style::WHITE),
            inactive_color: jsonc::color_of(tf.get("inactiveTextColor")).unwrap_or(crate::style::WHITE),
            message: tf.get("onSwitchTabMessage").and_then(Value::as_str).map(str::to_string),
        };
        let tpl = need("UnselectableButtonTemplate")?;
        let tr = jsonc::rect_of(tpl.get("rect"));
        Ok(WaypointsLayout {
            variant,
            anchor: jsonc::xy_of(root.get("anchor")),
            rect: jsonc::rect_of(root.get("rect")),
            panel_scale: jsonc::num(root.get("rect").and_then(|r| r.get("scale")))
                .filter(|scale| scale.is_finite() && *scale > 0.)
                .unwrap_or(1.),
            click_catcher: get("ClickCatcher").map(|f| jsonc::rect_of(f.get("rect"))).unwrap_or_default(),
            background: get("Background").and_then(|f| image(Some("Background"), &f)),
            left_hinge: get("LeftHinge").and_then(|f| image(Some("LeftHinge"), &f)),
            title: get("WaypointsTitle").as_ref().map(text_box),
            tabs,
            button_at: [tr.x, tr.y],
            button_offset: jsonc::num(root.get("buttonOffset")).ok_or_else(|| format!("{file}: no buttonOffset"))?,
            button_message: tpl.get("onClickMessage").and_then(Value::as_str).map(str::to_string),
            label_rect: jsonc::rect_of(tpl.get("text/rect")),
            label_style: button_text(&tpl).align(HAlign::Left, VAlign::Center),
            unselectable_file: tpl
                .get("filename")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{file}: UnselectableButtonTemplate has no filename"))?
                .to_string(),
            selectable_file: filename(get("SelectableButton")),
            current_file: filename(get("CurrentButton")),
            selectable_frames: frames_of(root.get("selectableFrames")),
            selectable_color: color("selectableFontColor")?,
            current_color: color("currentFontColor")?,
            default_color: color("defaultFontColor")?,
            terror_color: jsonc::color_of(root.get("terrorZoneFontColor")),
            terror_icon: get("TerrorZone").and_then(|f| image(Some("TerrorZone"), &f)),
            close: get("CloseButton").as_ref().and_then(button),
            overlay: get("Overlay").and_then(|f| image(Some("Overlay"), &f)),
        })
    }

    /// Top-left of destination `i` of a tab, relative to the panel (HYPOTHESIS, module note).
    pub fn button_pos(&self, i: usize) -> [f32; 2] {
        [self.button_at[0], self.button_at[1] + i as f32 * self.button_offset]
    }

    /// The sprite, frames and colour of a destination (HYPOTHESIS mapping, module note).
    pub fn look(&self, state: WaypointState, terror: bool) -> EntryLook<'_> {
        let disabled = EntryLook {
            file: &self.unselectable_file,
            frame: 0,
            hovered_frame: 0,
            color: self.default_color,
            clickable: false,
            terror_icon: false,
        };
        let mut look = match state {
            WaypointState::Unlocked => {
                let normal = self.selectable_frames.first().copied().unwrap_or(0);
                EntryLook {
                    file: self.selectable_file.as_deref().unwrap_or(&self.unselectable_file),
                    frame: normal,
                    hovered_frame: self.selectable_frames.get(1).copied().unwrap_or(normal),
                    color: self.selectable_color,
                    clickable: true,
                    terror_icon: false,
                }
            }
            WaypointState::Current => EntryLook {
                file: self.current_file.as_deref().unwrap_or(&self.unselectable_file),
                // Retail draws the current name gray, not `currentFontColor`.
                color: self.default_color,
                ..disabled
            },
            WaypointState::Locked | WaypointState::Unknown => disabled,
        };
        if terror {
            look.terror_icon = self.terror_icon.is_some();
            if let Some(c) = self.terror_color {
                look.color = c;
            }
        }
        look
    }
}

impl WaypointsLayout {
    /// Lists every sprite sheet referenced by the waypoints panel so the host can prefetch them
    /// off the main thread (`Assets::prefetch_sheets`).
    pub fn sheet_files(&self) -> Vec<&str> {
        let mut out: Vec<&str> = [&self.background, &self.left_hinge, &self.terror_icon, &self.overlay]
            .into_iter()
            .flatten()
            .map(|i| i.file.as_str())
            .collect();
        out.push(&self.tabs.file);
        out.push(&self.unselectable_file);
        if let Some(f) = &self.selectable_file {
            out.push(f);
        }
        if let Some(f) = &self.current_file {
            out.push(f);
        }
        if let Some(c) = &self.close {
            out.push(&c.file);
        }
        out.retain(|f| !f.is_empty());
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Lists every sprite sheet referenced by the installed waypoints layout for `variant`.
pub fn sheet_files(assets: &Assets, variant: Variant) -> Vec<String> {
    WaypointsLayout::load(assets, variant)
        .map(|l| l.sheet_files().into_iter().map(str::to_owned).collect())
        .unwrap_or_default()
}

// ---------------------------------------------------------------- panel

/// A request from the panel. Nothing is sent: the product decides what a choice does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaypointsAction {
    /// The panel has already closed itself.
    Close,
    SelectTab(usize),
    /// An `Unlocked` destination was clicked (`Waypoints:SelectWaypoint`).
    Choose { waypoint: u8, level_id: u16 },
}

/// Open state, tab and the last chosen destination.
#[derive(Default)]
pub struct WaypointsPanel {
    open: bool,
    tab: usize,
    chosen: Option<u8>,
    blocked: bool,
}

impl WaypointsPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }
    pub fn tab(&self) -> usize {
        self.tab
    }
    /// Selects a tab (clamped to the layout when drawn).
    pub fn set_tab(&mut self, tab: usize) {
        self.tab = tab;
    }
    /// The last destination returned as `Choose`.
    pub fn chosen(&self) -> Option<u8> {
        self.chosen
    }
    /// While `blocked` (the host's modal is up) the panel draws but takes no clicks or hover.
    pub fn block_input(&mut self, blocked: bool) {
        self.blocked = blocked;
    }
    pub fn is_blocked(&self) -> bool {
        self.blocked
    }
    /// The host's keyboard dismissal (Esc / Clear Screen, HYPOTHESIS, module note): closes an open, unblocked panel
    /// and returns `Close`; `None` when there was nothing to close or the modal has the input.
    pub fn dismiss(&mut self) -> Option<WaypointsAction> {
        (self.open && !self.blocked).then(|| {
            self.open = false;
            WaypointsAction::Close
        })
    }

    /// Opens the panel on the act of the `Current` destination when the view confirms one (HYPOTHESIS), else on the
    /// last tab.
    pub fn open_at(&mut self, destinations: &Destinations, view: &WaypointsView<'_>) {
        if let Some(d) = view.current().and_then(|w| destinations.by_waypoint(w)) {
            self.tab = usize::from(d.act);
        }
        self.chosen = None;
        self.open = true;
    }

    pub fn origin(ui: &Ui<'_>, layout: &WaypointsLayout) -> [f32; 2] {
        ui.anchored(layout.anchor, [layout.rect.x, layout.rect.y])
    }

    /// The panel's mouse area (its `ClickCatcher`) in output pixels.
    pub fn bounds(ui: &Ui<'_>, layout: &WaypointsLayout) -> Rect {
        let o = Self::origin(ui, layout);
        let c = layout.click_catcher;
        let s = ui.scale * layout.panel_scale;
        Rect::new(o[0] + c.x * s, o[1] + c.y * s, c.w * s, c.h * s)
    }

    /// Draws the open panel and returns the clicked request.
    pub fn draw(&mut self, ui: &mut Ui<'_>, layout: &WaypointsLayout, destinations: &Destinations, names: &WaypointNames, view: &WaypointsView<'_>) -> Option<WaypointsAction> {
        if !self.open {
            return None;
        }
        let was = ui.blocked;
        ui.blocked |= self.blocked;
        let action = self.draw_panel(ui, layout, destinations, names, view);
        ui.blocked = was;
        action
    }

    fn draw_panel(&mut self, ui: &mut Ui<'_>, layout: &WaypointsLayout, destinations: &Destinations, names: &WaypointNames, view: &WaypointsView<'_>) -> Option<WaypointsAction> {
        let o = Self::origin(ui, layout);
        let output_scale = ui.scale;
        let s = output_scale * layout.panel_scale;
        ui.scale = s;
        let px = |r: LRect| Rect::new(o[0] + r.x * s, o[1] + r.y * s, r.w * s, r.h * s);
        let at = |p: [f32; 2]| [o[0] + p[0] * s, o[1] + p[1] * s];
        let assets = ui.assets;
        let mut action = None;
        let tab_count = layout.tabs.count();
        if self.tab >= tab_count {
            self.tab = 0;
        }
        ui.interact(id(&["waypoints", "click_catcher"]), px(layout.click_catcher), true);
        if let Some(bg) = &layout.background {
            ui.image(&bg.file, bg.frame, at(bg.at), [1.; 4]);
        }
        if let Some(h) = &layout.left_hinge {
            ui.image(&h.file, h.frame, at(h.at), [1.; 4]);
        }
        if let Some(t) = &layout.title {
            let shown = t.text.as_deref().map(|k| names.layout_text(k).map_or_else(|| assets.text(k), str::to_string)).unwrap_or_default();
            ui.text(&shown, &t.style, px(t.rect));
        }
        // tabs
        let bar = &layout.tabs;
        let sheet = ui.sheet(&bar.file);
        for i in 0..tab_count {
            let r = px(bar.rect(i));
            let resp = ui.interact(id(&["waypoints", "tab", &i.to_string()]), r, true);
            if resp.clicked && i != self.tab {
                self.tab = i;
                action = Some(WaypointsAction::SelectTab(i));
            }
            let active = i == self.tab;
            if let Some(sh) = &sheet {
                let frames = if active { &bar.active_frames } else { &bar.inactive_frames };
                // The tab art (Waypoints_Tab 174 x 82)
                // is drawn at its own frame size from the tab's top-left; `tabSize` (174 x 70) is the click and label
                // area only. Fitting the art into the 70-unit rect squashed it and left a 12-unit band above the list
                // frame (measured in a retail capture: the tab art reaches the list frame line).
                // `D2R_WAYPOINT_TAB_FIT=1`: fitted as before.
                let art = if tab_fit() { r } else { Rect::new(r.x, r.y, ui.px(sh.frame_w as f32), ui.px(sh.h as f32)) };
                ui.image_in(sh, frames.get(i).copied().unwrap_or(if active { 0 } else { 1 }), art, [1.; 4]);
            }
            let label = assets.text(&bar.labels[i]);
            ui.text(&label, &bar.style.color(if active { bar.active_color } else { bar.inactive_color }), r);
        }
        // the destinations of the tab
        for (i, d) in destinations.act(self.tab).iter().enumerate() {
            let look = layout.look(view.state(d.waypoint), view.terror(d.waypoint));
            let Some(sh) = ui.sheet(look.file) else { continue };
            let p = at(layout.button_pos(i));
            let r = Rect::new(p[0], p[1], ui.px(sh.frame_w as f32), ui.px(sh.h as f32));
            let resp = ui.interact(id(&["waypoints", "destination", &d.waypoint.to_string()]), r, look.clickable);
            let frame = if resp.hovered { look.hovered_frame } else { look.frame };
            ui.image_in(&sh, frame.min(sh.frames.saturating_sub(1)), r, [1.; 4]);
            if look.terror_icon
                && let Some(icon) = &layout.terror_icon
            {
                ui.image(&icon.file, icon.frame, [p[0] + icon.at[0] * s, p[1] + icon.at[1] * s], [1.; 4]);
            }
            if let Some(name) = names.name(d) {
                let lr = layout.label_rect;
                let area = Rect::new(r.x + lr.x * s, r.y + lr.y * s, (r.w - lr.x * s).max(0.), if lr.h > 0. { lr.h * s } else { r.h });
                ui.text(name, &layout.label_style.color(look.color), area);
            }
            if resp.clicked && look.clickable {
                self.chosen = Some(d.waypoint);
                action = Some(WaypointsAction::Choose { waypoint: d.waypoint, level_id: d.level_id });
            }
        }
        let mut close_tip = None;
        if let Some(c) = &layout.close
            && let Some(sh) = ui.sheet(&c.file)
        {
            let p = at(c.at);
            let r = Rect::new(p[0], p[1], ui.px(sh.frame_w as f32), ui.px(sh.h as f32));
            if ui.button("waypoints/close", &c.file, c.frames, p, "", &c.label_style, true, false, c.sound.as_deref()).clicked {
                action = Some(WaypointsAction::Close);
            }
            close_tip = c.tooltip.as_deref().map(|text| (r, text, &c.fields));
        }
        if let Some(ov) = &layout.overlay {
            ui.image(&ov.file, ov.frame, at(ov.at), [1.; 4]);
        }
        ui.scale = output_scale;
        if let Some((area, text, fields)) = close_tip {
            let style = crate::options::tip_style(ui, fields);
            ui.tooltip(id(&["waypoints", "close", "tip"]), area, &assets.text(text), &style);
        }
        if action == Some(WaypointsAction::Close) {
            self.open = false;
        }
        action
    }
}

/// `D2R_WAYPOINT_TAB_FIT=1` fits the tab art into `tabSize` as before (the thin bar).
fn tab_fit() -> bool {
    std::env::var("D2R_WAYPOINT_TAB_FIT").is_ok_and(|v| v.trim() == "1")
}

#[cfg(test)]
mod tests;
