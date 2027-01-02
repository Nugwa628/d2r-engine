//! The viewer's options window uses the authored `layouts/settingspanelhd.json` with the game's
//! layout syntax and widgets from `settingspanelhd.json`. It opens on Audio. The other tabs are Video,
//! Gameplay, Controls, Viewer and About. Each tab's `tabMessages` entry selects its [`page`].
//! The `listed` filter hides placeholder rows while preserving settings that apply at the next start.
//! - Frame: `\PANEL\Options\FrontEndOptionsBG` at `SettingsPanelAnchorRect` (fixed size, unchanged
//!   sprite), title `@ControllerPauseMenuTitle` in `StyleTitleBlock`, close button
//!   `PANEL\closebtn_4x`, inner `Panel_Options_BG`, tab bar `StashTabs` (`fixedCenter`), bottom
//!   buttons Apply / Default / Discard (`ActionButtonsTable`) SOURCE, and Reload Config (AUTHORED).
//! - Audio (`soundoptionspanelhd.json`): the section header and the Sound / Music sliders of the
//!   `OptionsTable` (rows 100, columns 1000 + 700), values 0-100. Sound is the master volume of every
//!   sound including music (SOURCE: `OptionsPanelMessage:SetMasterVolume`, tooltip "Control the volume of
//!   all sounds in the game."). Hovering a slider shows its `tooltipString` in `TooltipStyle` SOURCE
//!   after [`TIP_DELAY_S`] (HYPOTHESIS: `showAfterDelay` names no time). Live through the viewer's
//!   music seam. The Audio Accessibility block: the Preset carousel (three stored sets) and the eight Advanced
//!   sliders of the selected set (`store::audio`), live through sound gains in the viewer glue.
//! - Controls (`keybindingmenuhd.json`): header Command / Key 1 / Key 2, list rows 50, the colours
//!   selected Blue / bound Gold / unbound Gray / all-unbound Red, blink 0.3 / 0.2 s SOURCE.
//!   Interaction HYPOTHESIS: a click on a key cell waits for the next key, mouse button or wheel;
//!   Esc cancels; a right click on a key cell that is not waiting clears it.
//! - The in-memory options store (`d2r_options`) receives each slider change immediately (every
//!   reader sees it next frame); Apply writes the options document and the key bindings document; Discard
//!   and the close button return to the values of the last Apply (HOST POLICY: the game asks in a modal;
//!   the viewer discards); Default resets the open tab; Reload Config reads both documents again into RAM
//!   (the only path from the documents to RAM after start).
//! - Video (`videooptionspanelhd.json`, the viewer's authored page) includes the
//!   Recording section with the recording key, Encoder / Codec / Preset carousels, Quality and Audio Bitrate
//!   sliders, Record Audio toggle, and read-only rows for the extra ffmpeg arguments (no text entry
//!   widget: NOT WIRED for editing), the next recording's command and the recorder state. Values live in
//!   the options store (`record.*`, [`store::record`]); the recorder reads them at the next recording
//!   start. Entries this machine cannot open are skipped by the arrows and listed with the reason; rows
//!   fixed by the environment or the command line for this run are disabled with the reason.
//! - Gameplay: the game's automap rows (size, Automap Opacity mode, Custom Opacity, Center When Cleared), live through
//!   automap (`d2r_options::gameplay`); Auto Open applies at the next start.
use crate::bindings::mod_keys::{self, Combo, Holder, ModCommand, ModKeys, Slot};
use crate::bindings::{self, Bindings, Input, KeyRow, COMMANDS};
use crate::draw::Rect;
use crate::jsonc::{self, num, rect_of, xy_of};
use crate::style;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{Frames, ScrollParts, SelectorParts, SliderParts, Ui};
use serde_json::Value;

/// The options window layout: the viewer's own file ([`crate::assets::OWN_LAYOUTS`]).
pub const SETTINGS: &str = "settingspanel_hd.json";
pub const SOUND: &str = "soundoptionspanelhd.json";
pub const KEYS: &str = "keybindingmenuhd.json";
/// The game's Video and Gameplay pages supply the row order for [`merge_rows`].
/// The `listed` filter removes the remaining placeholders.
pub const GAME_VIDEO: &str = "videooptionspanelhd.json";
pub const GAME_GAMEPLAY: &str = "gameplayoptionspanelhd.json";
/// The Video page: the viewer's own file ([`crate::assets::OWN_LAYOUTS`]).
pub const VIDEO: &str = "videooptionspanel_hd.json";
/// The Gameplay page: the viewer's own file ([`crate::assets::OWN_LAYOUTS`]).
pub const GAMEPLAY: &str = "gameplayoptionspanel_hd.json";
/// The Viewer tab: the viewer's own file ([`crate::assets::OWN_LAYOUTS`]).
pub const VIEWER: &str = "vieweroptionspanel_hd.json";
/// The online game settings window of character select's cog (SOURCE, the game's own file:
/// `basedOn` `SettingsPanelHD.json`, one tab `@GameCreationHD` naming [`ONLINE`]); opened by
/// [`Options::show_panel`].
pub const ONLINE_SETTINGS: &str = "onlinegamesettingspanelhd.json";
/// The online game settings page (SOURCE, the game's own file; option ids by widget name:
/// `d2r_options::online`).
pub const ONLINE: &str = "onlinegameoptionspanelhd.json";
pub use d2r_options as store;
use store::{ids, Shared, Snapshot};

const VIDEO_DISPLAY_IDS: &[&str] = &[
    store::display::ids::RESOLUTION_SCALE,
    store::display::ids::LEGACY_ACTIVE,
    store::display::ids::LEGACY_WIDESCREEN,
    store::display::ids::LEGACY_RESOLUTION,
];

/// Live tooltip preference. Without an installed store, use the Gameplay default.
pub fn show_item_level() -> bool {
    store::get_bool(store::gameplay::ids::SHOW_ITEM_LEVEL).unwrap_or(true)
}

/// Live continuous melee attack preference. Without an installed store, use the Gameplay default.
pub fn continuous_melee_attack() -> bool {
    store::get_bool(store::gameplay::ids::CONTINUOUS_MELEE_ATTACK).unwrap_or(true)
}

/// Hover time before a `showAfterDelay` tooltip shows (HYPOTHESIS: the layouts name no time).
pub const TIP_DELAY_S: f32 = 0.5;
/// Label of the Reload Config button when the layout names a plain text (AUTHORED).
pub const RELOAD_MESSAGE: &str = "ui:ReloadConfig";

/// A page of the options window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Video,
    Sound,
    Gameplay,
    KeyBindings,
    /// Viewer-only options (authored tab, `d2r_options::viewer`)
    Viewer,
    /// Third-party credits (authored text, [`crate::credits`])
    About,
    /// The online game settings ([`ONLINE`])
    OnlineGame,
    /// a tab whose message names no viewer page: drawn without rows
    Empty,
}

/// The page tab `tab` opens: its `tabMessages` entry in [`SETTINGS`] (`ui:Page:<name>`; the game's own
/// `SettingsPanelMessage:CheckChanges:<Panel>` names are read too).
pub fn page(assets: &crate::assets::Assets, tab: usize) -> Page {
    page_in(assets, SETTINGS, tab)
}

/// [`page`] of the window `panel` ([`Options::panel`]).
pub fn page_in(assets: &crate::assets::Assets, panel: &str, tab: usize) -> Page {
    let f = assets.fields(panel, "OptionsTabs");
    let m = f.get("tabMessages").and_then(|a| a.get(tab)).and_then(Value::as_str).unwrap_or("");
    match m.rsplit(':').next().unwrap_or("") {
        "Video" | "VideoOptionsPanel" => Page::Video,
        "Sound" | "SoundOptionsPanel" => Page::Sound,
        "Gameplay" | "GameplayOptionsPanel" => Page::Gameplay,
        "KeyBindings" | "KeyBindingMenu" => Page::KeyBindings,
        "Viewer" => Page::Viewer,
        "About" => Page::About,
        "OnlineGameOptionsPanel" => Page::OnlineGame,
        _ => Page::Empty,
    }
}

/// The count of tabs [`SETTINGS`] names (headless checks, frame dumps).
pub fn tab_count(assets: &crate::assets::Assets) -> usize {
    assets.fields(SETTINGS, "OptionsTabs").get("tabMessages").and_then(Value::as_array).map_or(0, Vec::len)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Close,
}

/// How a host such as d2r-client handles each option or Controls command. The window retains
/// the viewer's controls because the store is shared. A note identifies settings the host cannot use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// the host applies the value while it runs
    Applies,
    /// the host reads the value once at its start
    NextStart,
    /// the host has no reader yet (the reason)
    NotYet(&'static str),
    /// the host never uses it (the reason)
    NotApplicable(&'static str),
}

/// A host profile ([`Options::set_host`]).
#[derive(Clone, Copy, Debug)]
pub struct Host {
    /// the host's name in notes ("the client")
    pub name: &'static str,
    /// by option id
    pub option: fn(&str) -> Support,
    /// by viewer command id ([`crate::bindings::COMMANDS`])
    pub command: fn(&str) -> Support,
    /// The host's own key bindings document and defaults (None: the viewer's `keybindings.json`)
    pub keys: Option<HostKeys>,
}

/// A host's own Controls page document ([`Host::keys`]).
#[derive(Clone, Copy, Debug)]
pub struct HostKeys {
    /// document name in the settings folder
    pub doc: &'static str,
    /// the host's defaults (missing file, missing rows, the page's reset)
    pub defaults: fn() -> Bindings,
    /// the defaults revision ([`bindings::DEFAULTS_REVISION`]); 0 = a full-dump document of the viewer format
    pub revision: u32,
    /// the host's defaults of an older revision, for upgrading documents written then (None: unknown)
    pub previous: fn(u32) -> Option<Bindings>,
    /// Inputs the host uses with these bindings although no row shows them, each with its command's string key.
    pub hidden: fn(&Bindings) -> Vec<(Input, String)>,
}

/// [`HostKeys::previous`] of a host that has no older defaults.
pub fn no_previous(_: u32) -> Option<Bindings> {
    None
}

impl Host {
    /// The row note for `s` (None when the host applies it like the viewer).
    pub fn note(&self, s: Support) -> Option<String> {
        match s {
            Support::Applies => None,
            Support::NextStart => Some(format!("applies at the next start of {}", self.name)),
            Support::NotYet(why) => Some(format!("not in {} yet: {why}", self.name)),
            Support::NotApplicable(why) => Some(format!("not used by {}: {why}", self.name)),
        }
    }
}

pub struct Options {
    /// the one options store (shared with every reader of the viewer)
    pub store: Shared,
    /// Restricted to the NPC Speech option when opened by the gameplay client.
    pub(crate) npc_speech_only: bool,
    /// The window's layout ([`SETTINGS`] or [`ONLINE_SETTINGS`], [`Self::show_panel`])
    pub panel: &'static str,
    /// The host profile of a host other than the viewer (None: the viewer)
    pub host: Option<Host>,
    pub tab: usize,
    /// store state at the last Apply / Reload (Discard returns to it)
    applied: Snapshot,
    /// edited bindings (shown in the list)
    pub edit: Bindings,
    /// applied bindings (used by the viewer)
    saved: Bindings,
    /// The commands of mods that are switched on, and the revision of that list
    mod_commands: std::sync::Arc<Vec<ModCommand>>,
    mod_revision: u64,
    /// Edited and applied keys of mods' commands
    pub mod_edit: ModKeys,
    mod_saved: ModKeys,
    /// An applied document whose backend write failed. The store already holds it in RAM.
    pending_mod_keys: Option<String>,
    /// Ctrl, Shift and Alt held now, for a mod command's new key
    held: [bool; 3],
    /// (command, slot) selected in the list. Mods' commands count on after [`COMMANDS`].
    pub selected: Option<(usize, usize)>,
    /// waiting for the next input for `selected`
    capture: bool,
    /// KeyBindingPanel sound keys raised outside the draw (capture end, clear), played by the next [`draw`]
    sound_keys: Vec<&'static str>,
    /// Pending chord modifier held during capture: next key binds as chord, releasing alone binds the modifier.
    capture_mod: Option<CaptureMod>,
    blink: f32,
    /// one line under the buttons: the last save / reload problem or result
    pub last_error: Option<String>,
    /// what this exe contains, for the About page (the viewer sets it from its build features)
    pub build: crate::credits::Build,
    /// Only the Preview checkbox in the title bar enables the see-through preview.
    pub preview: bool,
    /// with the toggle on: the row whose value changed last and the UI time of that change (or of its last held frame)
    see: Option<(String, f64)>,
    /// this frame: quad ranges drawn at full opacity during the preview, and the darkening quad
    keep: Vec<(usize, usize)>,
    bg_quad: Option<usize>,
    /// Video page VRAM Usage bar: (usage, budget) in bytes, set by the viewer every frame (perfb
    /// `Scene::vram_usage`, vram_tracking: this process's local-segment use / the OS budget); None = not available
    pub vram: Option<VramBar>,
    /// Row names and notes for the current page, updated on each draw. Excludes placeholder rows.
    pub listed: Vec<(String, Option<String>)>,
    /// Hides Terrorized Zones rows in Online Game settings and Controls when true.
    hide_terror_zones: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureMod {
    Shift,
    Ctrl,
}

/// The viewer's Preview checkbox removes the dark backdrop and draws the window at [`SEE_ALPHA`]
/// except for the checkbox and the active row (label, control and value). The former shortcut P and
/// changes to sliders, selectors or checkboxes cannot activate preview. A recent change on another
/// tab must not enable it either.
pub const SEE_ALPHA: f32 = 0.10;
/// AUTHORED: with the toggle on, the row whose value changed stays visible this long even when the cursor leaves it
/// (a held slider keeps it while held); on and off are instant (no fade).
pub const SEE_HOLD_S: f64 = 1.5;

impl Options {
    /// Options over `store`; the key bindings are the store's held document ([`store::Store::held_doc`]).
    pub fn new(store: Shared) -> Self {
        let (saved, applied, err) = {
            let mut s = store.write().unwrap_or_else(|e| e.into_inner());
            let (b, e) = read_bindings(&mut s);
            (b, s.snapshot(), e.or_else(|| s.last_error.clone()))
        };
        let mut o = Options { store, npc_speech_only: false, panel: SETTINGS, host: None, tab: 0, applied, edit: saved.clone(), saved, mod_commands: Default::default(), mod_revision: 0, mod_edit: ModKeys::default(), mod_saved: ModKeys::default(), pending_mod_keys: None, held: [false; 3], selected: None, capture: false, sound_keys: Vec::new(), capture_mod: None, blink: 0., last_error: err, build: crate::credits::Build { ngx: false, ffmpeg: false, steam: false }, preview: false, see: None, keep: Vec::new(), bg_quad: None, vram: None, listed: Vec::new(), hide_terror_zones: false };
        o.tab = o.first_tab();
        o.read_mods(true);
        o
    }

    /// Limit this host to the installed NPC Speech control and its edit actions.
    pub fn restrict_to_npc_speech(&mut self) {
        self.npc_speech_only = true;
        self.tab = self.first_tab();
    }

    pub fn set_hide_terror_zones(&mut self, hide: bool) {
        self.hide_terror_zones = hide;
        if hide && self.selected.is_some_and(|(ci, _)| COMMANDS.get(ci).is_some_and(|c| c.id == "terror")) {
            self.selected = None;
            self.cancel_capture();
        }
    }

    pub fn hide_terror_zones(&self) -> bool {
        self.hide_terror_zones
    }

    /// The window draws `panel` ([`SETTINGS`]: the options; [`ONLINE_SETTINGS`]: the online game
    /// settings of character select's cog), on its first tab. The NPC Speech restriction covers [`SETTINGS`] only.
    pub fn show_panel(&mut self, panel: &'static str) {
        if self.panel != panel {
            self.panel = panel;
            self.tab = self.first_tab();
            self.selected = None;
            self.cancel_capture();
        }
    }

    /// The NPC Speech restriction is in force (the options window of a restricted host).
    fn restricted(&self) -> bool {
        self.npc_speech_only && self.panel == SETTINGS
    }

    /// Every page as in the viewer, with the notes of `host` ([`Support`]); lifts
    /// [`Self::restrict_to_npc_speech`].
    pub fn set_host(&mut self, host: Host) {
        self.npc_speech_only = false;
        let own_keys = host.keys.is_some();
        self.host = Some(host);
        self.tab = self.first_tab();
        if own_keys {
            let keys = self.host_keys();
            if let Ok(mut s) = self.store.write() {
                let (b, e) = read_bindings_of(&mut s, keys);
                self.saved = b;
                self.last_error = self.last_error.take().or(e);
            }
            self.edit = self.saved.clone();
        }
        self.read_mods(true);
    }

    /// The applied key bindings from the store's held document (the last Apply or Reload of any window
    /// over this store). An unreadable document keeps the bindings in use.
    pub fn sync_bindings(&mut self) {
        if self.restricted() {
            return;
        }
        let keys = self.host_keys();
        if let Ok(mut s) = self.store.write() {
            let (b, e) = read_bindings_of(&mut s, keys);
            match e {
                None => self.saved = b,
                Some(e) => self.last_error = Some(e),
            }
        }
        self.read_mods(true);
    }

    /// Takes over the mods' commands that are on offer now, and with `applied` the applied keys too. Keys the player is
    /// still editing stay unless `applied` is set.
    fn read_mods(&mut self, applied: bool) {
        if mod_keys::revision() != self.mod_revision {
            let (revision, commands) = mod_keys::active();
            (self.mod_revision, self.mod_commands) = (revision, commands);
            // The rows are others now.
            if self.selected.is_some_and(|(c, _)| c >= COMMANDS.len()) {
                self.selected = None;
                self.cancel_capture();
            }
        } else if !applied {
            return;
        }
        let untouched = self.mod_edit == self.mod_saved;
        let text = self.store.write().ok().and_then(|mut s| s.held_doc(mod_keys::DOC).ok()).flatten();
        // An unreadable document leaves the defaults. Switching a mod keeps a copy of it.
        self.mod_saved = text.and_then(|t| ModKeys::from_text(&t).ok()).unwrap_or_default();
        self.mod_saved.settle(&self.mod_commands);
        if applied || untouched {
            self.mod_edit = self.mod_saved.clone();
        } else {
            self.mod_edit.settle(&self.mod_commands);
        }
    }

    /// The commands of mods and what their applied keys do.
    pub fn mod_keys(&mut self) -> (std::sync::Arc<Vec<ModCommand>>, Vec<[Slot; 2]>) {
        self.read_mods(false);
        let slots = self.mod_saved.resolve(&self.mod_commands, &inputs_of(&self.game_inputs(&self.saved)));
        (self.mod_commands.clone(), slots)
    }

    /// Every input the game uses with the bindings `b`, each with its command's string key or name.
    pub fn game_inputs(&self, b: &Bindings) -> Vec<(Input, String)> {
        let used = |id: &str| self.host.is_none_or(|h| (h.command)(id) == Support::Applies);
        let mut out: Vec<(Input, String)> = Vec::new();
        for (c, slots) in COMMANDS.iter().zip(&b.slots).filter(|(c, _)| used(c.id)) {
            out.extend(slots.iter().flatten().map(|i| (*i, c.game_name.unwrap_or(c.name).to_string())));
        }
        for (input, name) in self.host_keys().map_or_else(Vec::new, |k| (k.hidden)(b)) {
            if !out.iter().any(|(i, _)| *i == input) {
                out.push((input, name));
            }
        }
        out
    }

    /// The host's own key bindings document ([`Host::keys`]).
    fn host_keys(&self) -> Option<HostKeys> {
        self.host.as_ref().and_then(|h| h.keys)
    }

    /// The gameplay client hosts this window (restricted or with a host profile): the client's own HUD frames keep
    /// their own widget state ([`crate::overlay::Overlay::custom`]).
    pub fn client_hosted(&self) -> bool {
        self.npc_speech_only || self.host.is_some()
    }

    /// A store over memory only (tests, previews: nothing is read or written).
    pub fn in_memory() -> Self {
        Options::new(std::sync::Arc::new(std::sync::RwLock::new(store::Store::memory())))
    }

    /// Whether the Preview checkbox enables the see-through preview this frame.
    pub fn seeing(&self) -> bool {
        self.preview
    }

    /// The window opens on Audio, tab 0 in the viewer layout.
    pub fn first_tab(&self) -> usize {
        0
    }

    pub fn bindings(&self) -> &Bindings {
        &self.saved
    }

    /// Effective volume (0-100) of `id` from the store.
    pub fn volume(&self, id: &str) -> i32 {
        self.store.read().map(|s| s.get_i64(id) as i32).unwrap_or(100)
    }

    /// Opening the window: the Audio page, the values of the last Apply / Reload as the Discard point.
    ///
    /// The key bindings are read again from the store's held document, so the window shows (and its next
    /// Apply writes) what another window over the same store applied since this one opened: the realm lobby's window
    /// lives across games, each game opens its own.
    pub fn begin_edit(&mut self) {
        self.tab = self.first_tab();
        self.sync_bindings();
        self.edit = self.saved.clone();
        if let Ok(s) = self.store.read() {
            self.applied = s.snapshot();
        }
        self.selected = None;
        self.capture = false;
        self.capture_mod = None;
        self.see = None;
    }

    pub fn discard(&mut self) {
        if let Ok(mut s) = self.store.write() {
            s.restore(&self.applied);
        }
        self.sync_bindings();
        self.edit = self.saved.clone();
        self.selected = None;
        self.capture = false;
        self.capture_mod = None;
        self.see = None;
        self.preview = false;
    }

    pub fn dirty(&self) -> bool {
        self.edit != self.saved || self.mod_edit != self.mod_saved || self.store.read().is_ok_and(|s| s.snapshot() != self.applied)
    }

    fn can_apply(&self) -> bool {
        self.dirty() || (!self.restricted() && self.pending_mod_keys.is_some())
    }

    /// Apply: writes the options document and the key bindings document. A failed write keeps the
    /// values in RAM and shows one line.
    pub fn apply(&mut self) {
        if self.restricted() {
            let result = match self.store.write() {
                Ok(mut s) => {
                    let mode = store::audio::npc_speech(&s);
                    store::audio::save_npc_speech(&mut s, mode).map(|()| {
                        self.applied = s.snapshot();
                    })
                }
                Err(_) => Err("options store unavailable".into()),
            };
            self.last_error = result.err();
            return;
        }
        self.saved = self.edit.clone();
        self.cancel_capture();
        self.read_mods(false);
        let mod_keys_changed = self.mod_edit != self.mod_saved;
        self.mod_saved = self.mod_edit.clone();
        let r = match self.store.write() {
            Ok(mut s) => {
                self.applied = s.snapshot();
                // The bindings reach the store's RAM copy even when the options document is not written, so
                // every window over the store keeps applying what this window shows
                let options = s.save();
                let keys = s.write_doc(self.host_keys().map_or(bindings::DOC, |k| k.doc), &self.bindings_text());
                let mod_keys = if mod_keys_changed {
                    let text = self.mod_saved.to_text();
                    let result = s.write_doc(mod_keys::DOC, &text);
                    self.pending_mod_keys = result.is_err().then_some(text);
                    result
                } else if let Some(text) = &self.pending_mod_keys {
                    let result = s.held_doc(mod_keys::DOC).and_then(|held| {
                        if held.as_ref() == Some(text) { s.write_doc(mod_keys::DOC, text) } else { Ok(()) }
                    });
                    if result.is_ok() {
                        self.pending_mod_keys = None;
                    }
                    result
                } else {
                    Ok(())
                };
                options.and(keys).and(mod_keys)
            }
            Err(_) => Err("options store unavailable".into()),
        };
        if let Err(e) = &r {
            eprintln!("906 ui WARNING settings not saved: {e}");
        }
        self.last_error = r.err();
    }

    /// The key bindings document text of the saved bindings: sparse over the host's defaults for a revisioned host.
    fn bindings_text(&self) -> String {
        match self.host_keys().filter(|k| k.revision > 0) {
            Some(k) => bindings::host_document_text(&self.saved, &bindings::ModBindings::default(), &(k.defaults)(), k.revision),
            None => self.saved.to_text(),
        }
    }

    /// Reload Config: reads the options document and the key bindings document again into RAM. An
    /// unreadable options document keeps the values in use and shows one line.
    pub fn reload(&mut self) {
        if self.restricted() {
            let result = match self.store.write() {
                Ok(mut s) => s.reload().map(|()| self.applied = s.snapshot()),
                Err(_) => Err("options store unavailable".into()),
            };
            self.last_error = result.err();
            return;
        }
        let r = match self.store.write() {
            Ok(mut s) => {
                let r = s.reload();
                let (b, e) = reload_bindings_of(&mut s, self.host_keys());
                let e = e.or(s.reload_doc(mod_keys::DOC).and_then(|t| {
                    self.pending_mod_keys = None;
                    t.map_or(Ok(()), |t| ModKeys::from_text(&t).map(drop))
                }).err());
                self.saved = b;
                self.applied = s.snapshot();
                let d = s.describe();
                r.and(e.map_or(Ok(()), Err)).map(|_| d)
            }
            Err(_) => Err("options store unavailable".into()),
        };
        self.edit = self.saved.clone();
        self.read_mods(true);
        self.selected = None;
        self.cancel_capture();
        match r {
            Ok(d) => {
                println!("906 ui options reloaded from {d}");
                self.last_error = None;
            }
            Err(e) => {
                eprintln!("906 ui WARNING {e}");
                self.last_error = Some(e);
            }
        }
    }

    /// Default: the open page's values (Audio: volumes, Controls: every binding).
    pub fn defaults(&mut self, page: Page) {
        if self.restricted() {
            if let Ok(mut s) = self.store.write() {
                s.set_default(store::audio::ids::NPC_SPEECH);
            }
            return;
        }
        match page {
            Page::Sound => {
                if let Ok(mut s) = self.store.write() {
                    s.set_default(ids::SOUND);
                    s.set_default(ids::MUSIC);
                    // the Advanced block: the selected preset and all three sets
                    for d in store::audio::defs() {
                        if d.id != store::audio::ids::NPC_SPEECH {
                            s.set_default(d.id);
                        }
                    }
                }
            }
            Page::KeyBindings => {
                self.edit = self.host_keys().map_or_else(Bindings::default, |k| (k.defaults)());
                self.mod_edit.reset(&self.mod_commands);
            }
            Page::OnlineGame => {
                if let Ok(mut s) = self.store.write() {
                    for d in store::online::defs() {
                        s.set_default(d.id);
                    }
                    if s.source(store::gameplay::ids::OFFLINE_DIFFICULTY_SCALING) != store::Source::Env {
                        s.set_default(store::gameplay::ids::OFFLINE_DIFFICULTY_SCALING);
                    }
                    s.set_default(store::gameplay::ids::DIFFICULTY_SCALING_AUTO);
                }
            }
            Page::Video | Page::Gameplay | Page::Viewer => {
                let defs = match page {
                    Page::Video => store::record::defs()
                        .into_iter()
                        .chain(store::video::defs())
                        .chain(store::display::defs().into_iter().filter(|d| VIDEO_DISPLAY_IDS.contains(&d.id)))
                        .collect(),
                    Page::Gameplay => store::gameplay::defs(),
                    _ => store::viewer::defs(),
                };
                if let Ok(mut s) = self.store.write() {
                    // a value this run's environment fixes stays (the row is disabled)
                    for d in defs {
                        if s.source(d.id) != store::Source::Env {
                            s.set_default(d.id);
                        }
                    }
                }
            }
            _ => {}
        }
        self.cancel_capture();
    }

    pub fn capturing(&self) -> bool {
        self.capture
    }

    /// Cancels an active key capture without modifying bindings or queueing a sound
    /// (used on focus loss, tab switches, Apply/Reload/Default).
    pub fn cancel_capture(&mut self) {
        self.capture = false;
        self.capture_mod = None;
    }

    /// Next input while waiting: Esc cancels, Shift/Ctrl wait for a chorded key, mouse/wheel bind plainly.
    pub fn capture_key(&mut self, i: Input) {
        if !self.capture {
            return;
        }
        if let Some((c, slot)) = self.selected.and_then(|(c, slot)| Some((c.checked_sub(COMMANDS.len())?, slot))) {
            if matches!(i, Input::Key(vk) if mod_keys::is_modifier(vk)) {
                return;
            }
            self.capture = false;
            let [ctrl, shift, alt] = self.held;
            let on_item = self.mod_commands.get(c).is_some_and(|c| c.on_item);
            let Some(combo) = Combo::new(ctrl, shift, alt, i).filter(|c| c.fits(on_item)) else {
                self.sound_keys.push("cancelBindingSound");
                return;
            };
            self.sound_keys.push("changeBindingSound");
            let game = inputs_of(&self.game_inputs(&self.edit));
            self.mod_edit.assign(&self.mod_commands, c, slot, combo, &game);
            return;
        }
        if let Input::Key(vk) = i {
            if bindings::VK_SHIFTS.contains(&vk) {
                self.capture_mod = Some(CaptureMod::Shift);
                return;
            }
            if bindings::VK_CTRLS.contains(&vk) {
                self.capture_mod = Some(CaptureMod::Ctrl);
                return;
            }
        }
        self.capture = false;
        let modifier = self.capture_mod.take();
        if i == Input::Key(0x1B) {
            self.sound_keys.push("cancelBindingSound");
            return;
        }
        self.sound_keys.push("changeBindingSound");
        let i = match (i, modifier) {
            (Input::Key(vk), Some(CaptureMod::Shift)) => Input::ShiftKey(vk),
            (Input::Key(vk), Some(CaptureMod::Ctrl)) => Input::CtrlKey(vk),
            (other, _) => other,
        };
        if let Some((c, s)) = self.selected {
            self.edit.assign(c, s, i);
            self.mod_edit.given_to_game(i);
        }
    }

    fn finish_bare_modifier(&mut self, vk: u16) {
        self.capture_mod = None;
        self.capture = false;
        self.sound_keys.push("changeBindingSound");
        if let Some((c, s)) = self.selected {
            self.edit.assign(c, s, Input::Key(vk));
            self.mod_edit.given_to_game(Input::Key(vk));
        }
    }

    /// The modifiers held now. Call it whenever they change.
    pub fn capture_modifiers(&mut self, ctrl: bool, shift: bool, alt: bool) {
        self.held = [ctrl, shift, alt];
        self.capture_modifiers_held(shift, ctrl);
    }

    /// Every frame while the window is open: releasing Shift alone while capturing binds Shift itself.
    pub fn capture_shift_held(&mut self, held: bool) {
        if self.capture && self.capture_mod == Some(CaptureMod::Shift) && !held {
            self.finish_bare_modifier(0x10);
        }
    }

    /// Every frame while the window is open: releasing Ctrl alone while capturing binds Ctrl itself.
    pub fn capture_ctrl_held(&mut self, held: bool) {
        if self.capture && self.capture_mod == Some(CaptureMod::Ctrl) && !held {
            self.finish_bare_modifier(0x11);
        }
    }

    /// Convenience per-frame modifier hold update for both Shift and Ctrl chord capture.
    pub fn capture_modifiers_held(&mut self, shift: bool, ctrl: bool) {
        self.capture_shift_held(shift);
        self.capture_ctrl_held(ctrl);
    }

    /// Starts waiting for an input for (command, slot).
    pub fn start_capture(&mut self, cmd: usize, slot: usize) {
        self.selected = Some((cmd, slot));
        self.capture = true;
        self.capture_mod = None;
        self.blink = 0.;
    }

    /// Takes the key away from (command, slot).
    fn clear_key(&mut self, cmd: usize, slot: usize) {
        match cmd.checked_sub(COMMANDS.len()) {
            Some(c) => self.mod_edit.clear(&self.mod_commands, c, slot),
            None => self.edit.clear(cmd, slot),
        }
        self.sound_keys.push("clearBindingSound");
        self.selected = Some((cmd, slot));
    }

    fn key_rows(&self) -> Vec<KeyRow> {
        let mut rows = bindings::key_rows_for(self.host.is_some());
        if self.hide_terror_zones {
            rows.retain(|row| !matches!(*row, KeyRow::Cmd(ci) if COMMANDS.get(ci).is_some_and(|c| c.id == "terror")));
        }
        rows.extend(bindings::mod_rows(&self.mod_commands));
        rows
    }
}

fn inputs_of(game: &[(Input, String)]) -> Vec<Input> {
    game.iter().map(|(i, _)| *i).collect()
}

/// The key bindings document the store holds (missing = defaults; [`store::Store::held_doc`]).
fn read_bindings(s: &mut store::Store) -> (Bindings, Option<String>) {
    read_bindings_of(s, None)
}

/// [`read_bindings`] of a host's own document over its defaults ([`Host::keys`]).
fn read_bindings_of(s: &mut store::Store, keys: Option<HostKeys>) -> (Bindings, Option<String>) {
    let doc = keys.map_or(bindings::DOC, |k| k.doc);
    bindings_of(s.held_doc(doc), keys)
}

/// Reload Config: [`read_bindings_of`] from the storage again ([`store::Store::reload_doc`]).
fn reload_bindings_of(s: &mut store::Store, keys: Option<HostKeys>) -> (Bindings, Option<String>) {
    let doc = keys.map_or(bindings::DOC, |k| k.doc);
    bindings_of(s.reload_doc(doc), keys)
}

fn bindings_of(text: Result<Option<String>, String>, keys: Option<HostKeys>) -> (Bindings, Option<String>) {
    let base = keys.map_or_else(Bindings::default, |k| (k.defaults)());
    match text {
        Ok(Some(t)) => {
            let b = match keys.filter(|k| k.revision > 0) {
                Some(k) => Bindings::from_text_host(&t, &base, k.revision, k.previous),
                None => Bindings::from_text_over(&t, base),
            };
            (b, None)
        }
        Ok(None) => (base, None),
        Err(e) => (base, Some(e)),
    }
}

// ---------------------------------------------------------------- layout helpers

fn file_rect(ui: &Ui, file: &str, widget: &str) -> (jsonc::LRect, [f32; 2]) {
    let f = ui.assets.fields(file, widget);
    (rect_of(f.get("rect")), xy_of(f.get("anchor")))
}

/// Origin and size (pixels) of the options panel area (`OptionsPanelRect`, anchor x 0.5).
pub fn panel_rect(ui: &Ui) -> Rect {
    let r = rect_of(Some(&ui.assets.var("OptionsPanelRect")));
    let o = ui.anchored([0.5, 0.], [r.x, r.y]);
    Rect::new(o[0], o[1], ui.px(r.w), ui.px(r.h))
}

pub fn slider_parts(ui: &Ui) -> SliderParts {
    let a = ui.assets;
    let bg = a.var("SettingsSliderBackground");
    let l = a.var("SettingsSliderLeftButtonFields");
    let r = a.var("SettingsSliderRightButtonFields");
    let v = a.var("SettingsSliderValueFields");
    let s = |x: &Value| x.get("filename").and_then(Value::as_str).unwrap_or("").to_string();
    let lr = rect_of(l.get("rect"));
    let rr = rect_of(r.get("rect"));
    let br = rect_of(bg.get("rect"));
    SliderParts {
        height_scale: 1.,
        background: s(&bg),
        background_off: [br.x, br.y],
        thumb: "PauseMenu\\HorizontalIndicator".into(),
        left: s(&l),
        left_off: [lr.x, lr.y],
        right: s(&r),
        right_off: [rr.x, rr.y],
        value_rect: rect_of(v.get("rect")),
        value_style: style::style_of(v.get("style").unwrap_or(&Value::Null)),
    }
}

fn scroll_parts(f: &Value) -> ScrollParts {
    let s = |k: &str, d: &str| f.get(k).and_then(Value::as_str).unwrap_or(d).to_string();
    ScrollParts {
        background: String::new(),
        up: s("upArrowFilepath", "FrontEnd\\HD\\Final\\FrontEnd_ScrollUpBtn"),
        down: s("downArrowFilepath", "FrontEnd\\HD\\Final\\FrontEnd_ScrollDownBtn"),
        thumb: s("barFilepath", "PauseMenu\\VerticalIndicator"),
        // SOURCE in keybindingmenuhd.json; the sound panel names none (same values: HYPOTHESIS)
        wheel_amount: num(f.get("wheelScrollAmount")).unwrap_or(90.),
        button_amount: num(f.get("buttonScrollAmount")).unwrap_or(60.),
        button_delay_s: num(f.get("buttonScrollDelayMS")).unwrap_or(100.) / 1000.,
        wheel_sound: f.get("wheelScrollSound").and_then(Value::as_str).map(str::to_string),
        button_sound: f.get("buttonScrollSound").and_then(Value::as_str).map(str::to_string),
    }
}

/// Scroll bar background + controller of a panel (anchor x 1 = the panel's right edge).
fn scroll_bar(ui: &mut Ui, file: &str, panel: Rect, bg_name: &str, ctl_name: &str) -> (Rect, ScrollParts) {
    let bgf = ui.assets.fields(file, bg_name);
    let br = rect_of(bgf.get("rect"));
    let ba = xy_of(bgf.get("anchor"));
    let bg_at = [panel.x + ba[0] * panel.w + ui.px(br.x), panel.y + ba[1] * panel.h + ui.px(br.y)];
    let mut bg_r = Rect::new(bg_at[0], bg_at[1], 0., 0.);
    if let Some(n) = bgf.get("filename").and_then(Value::as_str).map(str::to_string) {
        bg_r = ui.image(&n, 0, bg_at, [1.; 4]);
    }
    let cf = ui.assets.fields(file, ctl_name);
    let cr = rect_of(cf.get("rect"));
    let ca = xy_of(cf.get("anchor"));
    let bar = Rect::new(bg_r.x + ca[0] * bg_r.w + ui.px(cr.x), bg_r.y + ca[1] * bg_r.h + ui.px(cr.y), ui.px(cr.w), ui.px(cr.h));
    (bar, scroll_parts(&cf))
}

// ---------------------------------------------------------------- frame

/// Window, title, close button, tabs and the bottom buttons. Returns the tab clicked / closing.
fn frame(ui: &mut Ui, o: &mut Options) -> Action {
    let mut action = Action::None;
    // The window's layout; a game panel is read with its `basedOn` chain merged
    let panel = o.panel;
    if ui.assets.layout(panel).get("basedOn").is_some() {
        let merged = crate::inventory_layout::merged(ui.assets, panel, 0);
        ui.assets.put_layout(panel, merged);
    }
    // full-screen black 0.7
    let bgc = jsonc::color_of(ui.assets.fields(panel, "Background").get("color")).unwrap_or([0., 0., 0., 0.7]);
    let (w, h) = (ui.w, ui.h);
    let m = ui.mark();
    ui.fill(Rect::new(0., 0., w, h), bgc);
    o.bg_quad = (ui.mark() > m).then_some(m);
    let (mut win, mut title): (Option<Rect>, Option<Rect>) = (None, None);
    let anchor_r = rect_of(Some(&ui.assets.var("SettingsPanelAnchorRect")));
    let origin = ui.anchored([0.5, 0.5], [anchor_r.x, anchor_r.y]);
    let layout = ui.assets.layout(panel);
    // the "Anchor" widget's children: Background image, Title, CloseButton
    let anchor = jsonc::find(&layout, "Anchor").cloned().unwrap_or(Value::Null);
    for c in anchor.get("children").and_then(Value::as_array).into_iter().flatten() {
        let f = ui.assets.profile.resolve(c.get("fields").unwrap_or(&Value::Null));
        let r = rect_of(f.get("rect"));
        let at = [origin[0] + ui.px(r.x), origin[1] + ui.px(r.y)];
        match c.get("type").and_then(Value::as_str) {
            Some("ImageWidget") => {
                if let Some(n) = f.get("filename").and_then(Value::as_str) {
                    let drawn = ui.image(n, 0, at, [1.; 4]);
                    win.get_or_insert(drawn);
                }
            }
            Some("TextBoxWidget") => {
                let st = style::style_of(f.get("style").unwrap_or(&Value::Null));
                let t = ui.assets.text(f.get("text").and_then(Value::as_str).unwrap_or(""));
                let area = Rect::new(at[0], at[1], ui.px(r.w), ui.px(r.h));
                ui.text(&t, &st, area);
                title.get_or_insert(area);
            }
            Some("ButtonWidget") => {
                let n = f.get("filename").and_then(Value::as_str).unwrap_or("PANEL\\closebtn_4x").to_string();
                let frames = Frames { hovered: num(f.get("hoveredFrame")).map(|x| x as u32).unwrap_or(3), ..Default::default() };
                let snd = f.get("sound").and_then(Value::as_str).map(str::to_string);
                let st = style::WHITE;
                let resp = ui.button("options/close", &n, frames, at, "", &Style::new(crate::assets::Face::Exocet, 1., st), true, false, snd.as_deref());
                if resp.clicked {
                    action = Action::Close;
                }
            }
            _ => {}
        }
    }
    if !o.restricted() && let (Some(win), Some(title)) = (win, title) {
        preview_toggle(ui, o, win, title);
    }
    // inner background
    let (sr, sa) = file_rect(ui, panel, "SettingsBackground");
    if let Some(n) = ui.assets.fields(panel, "SettingsBackground").get("filename").and_then(Value::as_str).map(str::to_string) {
        let at = ui.anchored([sa[0], sa[1]], [sr.x, sr.y]);
        ui.image(&n, 0, at, [1.; 4]);
    }
    // tabs
    let tf = ui.assets.fields(panel, "OptionsTabs");
    let tr = rect_of(tf.get("rect"));
    let ta = xy_of(tf.get("anchor"));
    let tabs_at = ui.anchored(ta, [tr.x, tr.y]);
    let n = if o.restricted() { 1 } else { num(tf.get("tabCount")).unwrap_or(4.) as usize };
    let size = xy_of(tf.get("tabSize"));
    let pad = xy_of(tf.get("tabPadding"));
    let total = n as f32 * size[0] + (n.saturating_sub(1)) as f32 * pad[0];
    // fixedCenter: tabs of fixed size centred in the bar rect (HYPOTHESIS for the name's meaning)
    let x0 = tabs_at[0] + ui.px((tr.w - total) * 0.5);
    let sheet = tf.get("filename").and_then(Value::as_str).unwrap_or("Controller/Panel/Stash/V2/StashTabs").to_string();
    let mut ts = style::style_of(tf.get("textStyle").unwrap_or(&Value::Null));
    ts = ts.align(HAlign::Center, VAlign::Center);
    let active_c = jsonc::color_of(tf.get("activeTextColor")).unwrap_or(style::WHITE);
    let inactive_c = jsonc::color_of(tf.get("inactiveTextColor")).unwrap_or(style::WHITE);
    let off = xy_of(tf.get("tabTextOffset"));
    let frame_of = |k: &str, i: usize, d: u32| tf.get(k).and_then(|a| a.get(i)).and_then(Value::as_u64).map(|x| x as u32).unwrap_or(d);
    let labels: Vec<String> = (0..n).map(|i| ui.assets.text(tf.get("textStrings").and_then(|a| a.get(i)).and_then(Value::as_str).unwrap_or(""))).collect();
    for i in 0..n {
        let r = Rect::new(x0 + ui.px(i as f32 * (size[0] + pad[0])), tabs_at[1], ui.px(size[0]), ui.px(size[1]));
        let active = o.tab == i;
        let resp = ui.interact(crate::ui::id(&["options/tab", &i.to_string()]), r, true);
        if resp.clicked && !active {
            o.tab = i;
            o.selected = None;
            o.cancel_capture();
            // no sound: the TabBarWidget has no sound key in the game's layouts
        }
        if let Some(s) = ui.sheet(&sheet) {
            let f = if active { frame_of("activeFrames", i, 0) } else { frame_of("inactiveFrames", i, 1) };
            ui.image_in(&s, f, r, [1.; 4]);
        }
        let tr2 = Rect::new(r.x + ui.px(off[0]), r.y + ui.px(off[1]), r.w, r.h);
        ui.text(&labels[i], &ts.color(if active { active_c } else { inactive_c }), tr2);
    }
    // bottom buttons
    let bt = ui.assets.fields(panel, "ActionButtonsTable");
    let br = rect_of(bt.get("rect"));
    let borig = ui.anchored(xy_of(bt.get("anchor")), [br.x, br.y]);
    let row_h = ui.px(num(bt.get("rowHeight")).unwrap_or(120.));
    let mut x = borig[0];
    let rows = crate::pause::rows(ui, panel, "ActionButtonsTable");
    for (i, row) in rows.into_iter().enumerate() {
        let cw = ui.px(bt.get("columns").and_then(|c| c.get(i)).and_then(|c| num(c.get("width"))).unwrap_or(500.));
        let sh = row.fields.get("filename").and_then(Value::as_str).unwrap_or("FrontEnd\\HD\\Final\\FrontEnd_ButtonMed").to_string();
        let sz = ui.sheet_px(&sh);
        let at = [x + (cw - sz[0]) * 0.5, borig[1] + (row_h - sz[1]) * 0.5];
        let label = ui.assets.text(row.fields.get("textString").and_then(Value::as_str).unwrap_or(""));
        let st = style::button_text(&row.fields);
        let frames = Frames { hovered: 3, disabled: num(row.fields.get("disabledFrame")).map(|x| x as u32).unwrap_or(2), ..Default::default() };
        let enabled = match row.message.as_str() {
            "OptionsPanelMessage:AcceptChanges" => o.can_apply(),
            "OptionsPanelMessage:CancelChanges" => o.dirty(),
            _ => true,
        };
        let snd = row.fields.get("sound").and_then(Value::as_str).map(str::to_string);
        if ui.button(&format!("options/{}", row.name), &sh, frames, at, &label, &st, enabled, false, snd.as_deref()).clicked {
            match row.message.as_str() {
                "OptionsPanelMessage:AcceptChanges" => o.apply(),
                "OptionsPanelMessage:ResetToDefaults" => o.defaults(page_in(ui.assets, panel, o.tab)),
                "OptionsPanelMessage:CancelChanges" => o.discard(),
                RELOAD_MESSAGE => o.reload(),
                _ => {}
            }
        }
        x += cw;
    }
    // one line: the last save / reload problem (HOST POLICY placement: under the buttons)
    if let Some(e) = o.last_error.clone() {
        let st = Style::new(crate::assets::Face::Formal, 26., [1., 0.35, 0.35, 1.]).align(HAlign::Center, VAlign::Center);
        let (w, h) = (ui.w, ui.h);
        let y = (borig[1] + row_h).min(h - ui.px(60.));
        ui.text(&e, &st, Rect::new(0., y, w, ui.px(60.)));
    }
    action
}

/// The Preview toggle (AUTHORED placement: the title bar's left end, mirroring the close button; the game's checkbox
/// sprite and `$StyleSettingsText`). Drawn at full opacity during the preview.
fn preview_toggle(ui: &mut Ui, o: &mut Options, win: Rect, title: Rect) {
    let m = ui.mark();
    let tr = rect_of(Some(&ui.assets.var("OptionsToggleRect")));
    let (tw, th) = (ui.px(tr.w), ui.px(tr.h));
    let cy = title.y + title.h * 0.5;
    let r = Rect::new(win.x + ui.px(70.), cy - th * 0.5, tw, th);
    let mut on = o.preview;
    if ui.checkbox("options/preview", "Lobby\\CreateGame\\CreateGame_AdvancedCheckbox", r, &mut on, true, None) {
        o.preview = on;
    }
    let st = style::named(ui.assets, "StyleSettingsText").align(HAlign::Left, VAlign::Center);
    let label = Rect::new(r.right() + ui.px(16.), cy - th * 0.5, ui.px(420.), th);
    ui.text("Preview", &st, label);
    let tip = "See the scene through the options window while you change a value.\nOn: only the row under the cursor stays visible.";
    let ts = tip_style(ui, &Value::Null);
    ui.tooltip(crate::ui::id(&["options/tip", "preview"]), Rect::new(r.x, r.y, label.right() - r.x, th), tip, &ts);
    o.keep.push((m, ui.mark()));
}

/// One table row drawn from quad `m0`: `changed` = one of its controls changed the value this frame. With the toggle
/// on: marks the row under the cursor, and the row being changed (a held control keeps it). With the toggle off a
/// change marks nothing.
fn see_row(ui: &Ui, o: &mut Options, key: String, m0: usize, row: Rect, changed: bool) {
    let now = ui.st.time;
    if !o.preview {
        o.see = None;
        return;
    }
    if changed {
        o.see = Some((key.clone(), now));
    } else if let Some((k, t)) = o.see.as_mut() {
        if *k == key && ui.input.down && ui.st.active.is_some() {
            *t = now;
        }
    }
    let mine = o.see.as_ref().is_some_and(|(k, t)| *k == key && now - *t < SEE_HOLD_S);
    let hovered = o.preview && !o.see.as_ref().is_some_and(|(_, t)| now - *t < SEE_HOLD_S) && row.contains(ui.input.cursor);
    if mine || hovered {
        o.keep.push((m0, ui.mark()));
    }
}

// ---------------------------------------------------------------- audio tab

/// Rows of the `OptionsTable`: (row name, widgets as (type, name, resolved fields)).
type Rows = Vec<(String, Vec<(String, String, Value)>)>;

/// Layout extension `"positionTable": "framerate-cap"` (AUTHORED key): the slider runs over the original 101 positions
/// of the Framerate Cap table (`store::video::cap_value` / `cap_position`, STATIC) and stores the value.
const CAP_TABLE: &str = "framerate-cap";

/// Rows of the game's panels that another platform shows (handheld, PlayStation, battery) and the layout spacer:
/// left out (HOST POLICY).
const PLATFORM_ROWS: &[&str] = &["Row Handheld Options", "Row DesktopMode", "Row ShowBatteryLevel", "Row SonyOnlyLeaderboards", "Row Spacer"];

/// Preserve the game's section headers and row order, excluding platform-specific rows.
/// Substitute matching viewer rows (live or next start), mark unmatched game controls with
/// `"applies": "not yet"` for [`listed`], then append viewer-only rows such as Recording in layout order.
fn merge_rows(game: Rows, own: Rows) -> Rows {
    let mut own: Vec<Option<(String, Vec<(String, String, Value)>)>> = own.into_iter().map(Some).collect();
    let mut out = Vec::new();
    for (name, ws) in game {
        if PLATFORM_ROWS.contains(&name.as_str()) {
            continue;
        }
        if let Some(r) = own.iter_mut().find(|r| r.as_ref().is_some_and(|(n, _)| *n == name)).and_then(Option::take) {
            out.push(r);
            continue;
        }
        let header = ws.iter().any(|(_, _, f)| f.get("$divider").is_some());
        let ws = ws
            .into_iter()
            .map(|(ty, n, mut f)| {
                if !header && ty != "TextBoxWidget" {
                    if let Value::Object(m) = &mut f {
                        m.insert("applies".into(), Value::from("not yet"));
                    }
                }
                (ty, n, f)
            })
            .collect();
        out.push((name, ws));
    }
    out.extend(own.into_iter().flatten());
    out
}

/// The rows a page lists: [`all_rows`] without the placeholders ([`listed`]).
fn page_rows(ui: &Ui, o: &Options, file: &str) -> Rows {
    let mut rows = listed(all_rows(ui, o, file));
    if o.restricted() {
        rows.retain(|(_, widgets)| widgets.iter().any(|(_, _, fields)| {
            fields.get("optionId").and_then(Value::as_str) == Some(store::audio::ids::NPC_SPEECH)
        }));
    }
    rows
}

/// Hide placeholders on options pages. Controls uses the same policy in [`bindings::key_rows`].
/// A row is not listed when it has no live control and carries a placeholder state: a game row without a viewer
/// counterpart (`"applies": "not yet"`, [`merge_rows`]) or our own row whose value no owner reads yet (`"pending"`,
/// viewer extension, the reason as its value). A section header left without rows is not listed either. The
/// definitions stay (the game's pages, our layouts); a row comes back when its feature exists (its "pending" removed).
fn listed(rows: Rows) -> Rows {
    let header = |ws: &[(String, String, Value)]| ws.iter().any(|(_, _, f)| f.get("$divider").is_some());
    let placeholder = |f: &Value| {
        f.get("applies").and_then(Value::as_str) == Some("not yet")
            || f.get("pending").is_some()
            || (f.get("pendingReader").is_some() && !f.get("optionId").and_then(Value::as_str).is_some_and(store::gameplay::read_by_owner))
    };
    let live = |f: &Value| (f.get("optionId").is_some() || f.get("valueOf").is_some()) && !placeholder(f);
    let kept: Vec<_> = rows.into_iter().filter(|(_, ws)| ws.iter().any(|(_, _, f)| live(f)) || !ws.iter().any(|(_, _, f)| placeholder(f))).collect();
    // a section (a header and the rows up to the next header) is listed only with a control row: a section left with
    // only text rows (e.g. the game's Offline note) is not listed either
    let control = |ws: &[(String, String, Value)]| ws.iter().any(|(ty, _, _)| ty != "TextBoxWidget");
    let heads: Vec<bool> = kept.iter().map(|(_, ws)| header(ws)).collect();
    let mut keep = vec![true; kept.len()];
    let mut i = 0;
    while i < kept.len() {
        if !heads[i] {
            i += 1;
            continue;
        }
        let end = (i + 1..kept.len()).find(|j| heads[*j]).unwrap_or(kept.len());
        if !kept[i + 1..end].iter().any(|(_, ws)| control(ws)) {
            keep[i..end].iter_mut().for_each(|k| *k = false);
        }
        i = end;
    }
    kept.into_iter().zip(keep).filter(|(_, k)| *k).map(|(r, _)| r).collect()
}

/// The rows of a page before [`listed`]: Video / Gameplay merged with the game's page ([`merge_rows`]); Audio = the
/// game's page with the viewer's option ids on its live widgets (Sound, Music, the Advanced block of the selected
/// preset) and every other row "not yet"; the Viewer tab = our own file.
fn all_rows(ui: &Ui, o: &Options, file: &str) -> Rows {
    match file {
        VIDEO => {
            let (nr_rows, other): (Rows, Rows) = table_rows(ui, VIDEO).into_iter().partition(|(name, _)| {
                matches!(name.as_str(), "Row DLSS 5.0" | "Row DLSS 5.0 stabilization")
            });
            let (legacy_rows, other): (Rows, Rows) = other.into_iter().partition(|(name, _)| {
                matches!(
                    name.as_str(),
                    "Row LegacyVideoOptions" | "Row LegacyActive" | "Row LegacyWidescreen" | "Row LegacyResolution"
                )
            });
            let mut rows = merge_rows(table_rows(ui, GAME_VIDEO), other);
            let after_dlss = rows.iter().position(|(name, _)| name == "Row DLSS").map_or(rows.len(), |i| i + 1);
            rows.splice(after_dlss..after_dlss, nr_rows);
            let before_recording = rows.iter().position(|(name, _)| name == "Row Recording").unwrap_or(rows.len());
            rows.splice(before_recording..before_recording, legacy_rows);
            // the game's VRAM Usage row is drawn (vram_bar): its FocusableWidget is no "not yet" row
            for (_, ws) in &mut rows {
                for (ty, name, f) in ws.iter_mut() {
                    if let (true, Value::Object(m)) = (ty == "FocusableWidget" && name == VRAM_WIDGET, f) {
                        m.remove("applies");
                        m.insert("valueOf".into(), Value::from(VRAM_VALUE));
                    }
                }
            }
            rows
        }
        GAMEPLAY => {
            // The Color Blind Strength row (no game row of that name) follows the game's
            // Color Blind row, as the two controls sit together on the game's calibration panel
            let (strength, other): (Rows, Rows) = table_rows(ui, GAMEPLAY).into_iter().partition(|(name, _)| name == "Row ColorBlindStrength");
            let (item_level, other): (Rows, Rows) = other.into_iter().partition(|(name, _)| name == "Row ShowItemLevel");
            let (continuous_melee, other): (Rows, Rows) = other.into_iter().partition(|(name, _)| name == "Row ContinuousMeleeAttack");
            let (scaling_auto, mut other): (Rows, Rows) = other.into_iter().partition(|(name, _)| name == "Row DifficultyScalingAuto");
            // Only the client has a separate unfiltered reveal action.
            if !o.client_hosted() {
                other.retain(|(name, _)| name != "Row UnfilteredItemNameDisplayMode");
            }
            let mut rows = merge_rows(table_rows(ui, GAME_GAMEPLAY), other);
            if o.client_hosted() {
                let after = rows.iter().position(|(name, _)| name == "Row ItemNameDisplayMode").map_or(rows.len(), |i| i + 1);
                rows.splice(after..after, item_level);
                let after_skills = rows
                    .iter()
                    .position(|(name, _)| name == "Row DisplayActiveSkillBindings")
                    .or_else(|| rows.iter().position(|(name, _)| name == "Row AutoGold"))
                    .map_or(rows.len(), |i| i + 1);
                rows.splice(after_skills..after_skills, continuous_melee);
                if store::gameplay::read_by_owner(store::gameplay::ids::OFFLINE_DIFFICULTY_SCALING) {
                    let before_scaling = rows.iter().position(|(name, _)| name == "Row OfflineDifficultyScaling").unwrap_or(rows.len());
                    rows.splice(before_scaling..before_scaling, scaling_auto);
                }
            }
            let after = rows.iter().position(|(name, _)| name == "Row ColorBlindCalibration").map_or(rows.len(), |i| i + 1);
            rows.splice(after..after, strength);
            rows
        }
        SOUND => {
            let s = o.store.read().unwrap_or_else(|e| e.into_inner());
            let mut rows = merge_rows(table_rows(ui, SOUND), Vec::new());
            for (_, ws) in &mut rows {
                for (_, name, f) in ws.iter_mut() {
                    let Value::Object(m) = f else { continue };
                    let id = if name == "AdvancedAudioPreset" {
                        m.insert("values".into(), Value::from(store::audio::PRESETS.to_vec()));
                        Some(store::audio::ids::ADVANCED_PRESET)
                    } else if (o.npc_speech_only || o.host.is_some()) && name == "NPCSpeech" {
                        // A host with conversations (d2r-client) lists the row
                        m.insert("values".into(), Value::from(store::audio::NPC_SPEECH.to_vec()));
                        // SOURCE soundoptionspanelhd.json lists the states as bare string keys
                        // (`OptionsMenuNPCSpeechAudioOnly`, ...): resolve them as keys, not as written text
                        if let Some(Value::Array(states)) = m.get_mut("states") {
                            for v in states.iter_mut() {
                                if let Some(k) = v.as_str().filter(|k| !k.starts_with('@')) {
                                    *v = Value::from(format!("@{k}"));
                                }
                            }
                        }
                        Some(store::audio::ids::NPC_SPEECH)
                    } else {
                        // NPC Speech has a mixer gate, but the offline viewer has no conversation input.
                        // Leave the row a placeholder until a gameplay conversation can use the setting.
                        live_id(SOUND, name).or_else(|| store::audio::slider_id(&s, name))
                    };
                    if let Some(id) = id {
                        m.remove("applies");
                        m.insert("optionId".into(), Value::from(id));
                    }
                }
            }
            rows
        }
        ONLINE => {
            // The game's page; a widget with an option id (`online::WIDGETS`) is live, any other
            // control a placeholder. SOURCE onlinegameoptionspanelhd.json: a number field sits in a `Widget`
            // container (`$OptionsNumericContainerRect`) with an `ImageWidget Background` beside it; the carousels
            // list their states as bare string keys; the slider names no range (the store's range is used).
            let lay = ui.assets.layout(ONLINE);
            let defs = store::viewer_defs();
            let mut rows = merge_rows(table_rows(ui, ONLINE), Vec::new());
            for (_, ws) in &mut rows {
                for (ty, name, f) in ws.iter_mut() {
                    if ty == "Widget" {
                        let kids = jsonc::find(&lay, name).and_then(|c| c.get("children")).and_then(Value::as_array).cloned().unwrap_or_default();
                        let field = jsonc::find(&lay, name).and_then(|c| c.get("fields")).map(|v| ui.assets.profile.resolve(v)).unwrap_or(Value::Null);
                        let child = |t: &str| kids.iter().find(|k| k.get("type").and_then(Value::as_str) == Some(t));
                        if let Some(n) = child("NumericInputTextBoxWidget") {
                            let mut nf = ui.assets.profile.resolve(n.get("fields").unwrap_or(&Value::Null));
                            if let Value::Object(m) = &mut nf {
                                m.insert("$container".into(), field.get("rect").cloned().unwrap_or(Value::Null));
                                if let Some(b) = child("ImageWidget") {
                                    m.insert("$background".into(), ui.assets.profile.resolve(b.get("fields").unwrap_or(&Value::Null)));
                                }
                            }
                            *ty = "NumericInputTextBoxWidget".into();
                            *name = n.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                            *f = nf;
                        }
                    }
                    let Value::Object(m) = f else { continue };
                    if let Some(Value::Array(states)) = m.get_mut("states") {
                        for v in states.iter_mut() {
                            if let Some(k) = v.as_str().filter(|k| !k.starts_with('@')) {
                                *v = Value::from(format!("@{k}"));
                            }
                        }
                    }
                    if let Some(id) = store::online::id_of(name) {
                        m.remove("applies");
                        m.insert("optionId".into(), Value::from(id));
                        if let (None, Some(store::Kind::Int { min, max })) = (m.get("range"), defs.iter().find(|d| d.id == id).map(|d| &d.kind)) {
                            m.insert("range".into(), serde_json::json!([min, max]));
                        }
                    } else if ty != "TextBoxWidget" && m.get("$divider").is_none() {
                        m.insert("applies".into(), Value::from("not yet"));
                    }
                }
            }
            if o.client_hosted() {
                if let Some(auto_row) = difficulty_scaling_auto_row(&rows) {
                    let before_scaling = rows
                        .iter()
                        .position(|(name, _)| name == "Row OfflineDifficultyScaling")
                        .unwrap_or(rows.len());
                    rows.splice(before_scaling..before_scaling, [auto_row]);
                }
            }
            let tcpip = tcpip_rows(&rows);
            rows.extend(tcpip);
            if o.hide_terror_zones {
                rows.retain(|(name, _)| !matches!(
                    name.as_str(),
                    "Row DesecratedZonesEnabled"
                        | "Row OfflineDesecratedZonesEnabled"
                        | "Row OfflineNewGameSettingsEffectNote"
                ));
            }
            rows
        }
        _ => table_rows(ui, file),
    }
}

/// tcpip-ui: the TCP/IP section of the online game settings, built from the page's own rows (AUTHORED: the
/// game's page has no TCP/IP rows). A header as `Row Online` with `@strTCPIPOptions`; the public toggle as
/// `Row AllowBnetFriendsJoin` labelled `@GameCreatorDetails` ("Create a Public Game"); the port as `Row MaxPlayers`
/// labelled "Port" (no installed key), 1..65535. The ids are `d2r_options::online` `TCPIP_PUBLIC` and
/// `TCPIP_PORT`. UNRESOLVED: typing a port (the number field has only its arrows and the wheel).
fn tcpip_rows(rows: &Rows) -> Rows {
    let find = |name: &str| rows.iter().find(|(n, _)| n == name).cloned();
    let relabel = |row: Option<(String, Vec<(String, String, Value)>)>, name: &str, text: &str, widget: &str, id: Option<&str>, range: Option<[i64; 2]>| {
        let (_, mut ws) = row?;
        for (ty, wname, f) in ws.iter_mut() {
            let Value::Object(m) = f else { continue };
            if ty == "TextBoxWidget" {
                m.insert("text".into(), Value::from(text));
                *wname = format!("{widget}Text");
            } else if let Some(id) = id {
                *wname = widget.to_string();
                m.remove("applies");
                m.remove("tooltipString");
                m.insert("optionId".into(), Value::from(id));
                if let Some([lo, hi]) = range {
                    m.insert("minValue".into(), Value::from(lo));
                    m.insert("maxValue".into(), Value::from(hi));
                    m.insert("range".into(), serde_json::json!([lo, hi]));
                }
            }
        }
        Some((name.to_string(), ws))
    };
    [
        relabel(find("Row Online"), "Row Tcpip", "@strTCPIPOptions", "Tcpip", None, None),
        relabel(find("Row AllowBnetFriendsJoin"), "Row TcpipPublic", "@GameCreatorDetails", "TcpipPublic", Some(store::online::ids::TCPIP_PUBLIC), None),
        relabel(find("Row MaxPlayers"), "Row TcpipPort", "Port", "TcpipPort", Some(store::online::ids::TCPIP_PORT), Some([1, 65535])),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Authored Automatic Difficulty Scaling toggle row for Online Game Settings, cloned from an installed toggle row.
fn difficulty_scaling_auto_row(rows: &Rows) -> Option<(String, Vec<(String, String, Value)>)> {
    let (_, mut ws) = rows
        .iter()
        .find(|(n, _)| n == "Row AllowBnetFriendsJoin" || n == "Row OfflineDesecratedZonesEnabled")
        .cloned()?;
    for (ty, wname, f) in ws.iter_mut() {
        let Value::Object(m) = f else { continue };
        if ty == "TextBoxWidget" {
            m.insert("text".into(), Value::from("Automatic Difficulty Scaling"));
            *wname = "DifficultyScalingAutoText".to_string();
        } else if ty == "ToggleButtonWidget" {
            *wname = "DifficultyScalingAuto".to_string();
            m.remove("applies");
            m.insert("optionId".into(), Value::from(store::gameplay::ids::DIFFICULTY_SCALING_AUTO));
            m.insert(
                "tooltipString".into(),
                Value::from("Automatically match actual player count. Uncheck or adjust the Difficulty Scaling slider below to set a custom /players 1-8 value."),
            );
        }
    }
    Some(("Row DifficultyScalingAuto".to_string(), ws))
}

fn table_rows(ui: &Ui, file: &str) -> Rows {
    let lay = ui.assets.layout(file);
    let Some(t) = jsonc::find(&lay, "OptionsTable") else { return Vec::new() };
    let mut out = Vec::new();
    for r in t.get("children").and_then(Value::as_array).into_iter().flatten() {
        let mut ws = Vec::new();
        for w in r.get("children").and_then(Value::as_array).into_iter().flatten() {
            let ty = w.get("type").and_then(Value::as_str).unwrap_or("").to_string();
            let name = w.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            let mut f = ui.assets.profile.resolve(w.get("fields").unwrap_or(&Value::Null));
            // Authored labels can supply English copy when the installed table lacks their key.
            if let (Some(key), Some(english)) = (f["text"].as_str().and_then(|s| s.strip_prefix('@')), f["enUS"].as_str()) {
                if !ui.assets.strings.contains_key(key) {
                    f["text"] = Value::from(english.to_owned());
                }
            }
            // a text box with a Divider child = section header
            if let Some(d) = w.get("children").and_then(Value::as_array).and_then(|c| c.iter().find(|c| c.get("name").and_then(Value::as_str) == Some("Divider"))) {
                if let Value::Object(m) = &mut f {
                    m.insert("$divider".into(), ui.assets.profile.resolve(d.get("fields").unwrap_or(&Value::Null)));
                }
            }
            ws.push((ty, name, f));
        }
        out.push((r.get("name").and_then(Value::as_str).unwrap_or("").to_string(), ws));
    }
    out
}

/// The game's VRAM Usage row (SOURCE videooptionspanelhd.json `Row VRAMUsage`): FocusableWidget `VRAMUsage` (rect
/// 0, 20, 510, 80) -> ImageWidget `VRAMUsageImage` (`MENU\\Options_vRAM_bar`, useAdvancedColoring) -> ImageWidget
/// `VRAMUsageRectangle` (`MENU\\Options_vRAM_bar_Fill_gray`); panel fields `vramUsageBarOffset` {10, 9},
/// `vramUsageBarTintColor` [0.98, 0.27, 0.27, 1], `vramUsageBarDefaultTintColor` [1, 1, 1, 0]. No text: a bar
/// (STATIC observation).
pub const VRAM_WIDGET: &str = "VRAMUsage";
const VRAM_VALUE: &str = "video:vram";

/// VRAM Usage bar inputs in bytes, based on a static reading of the game's bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VramBar {
    /// The numerator. The game: an estimate from the selected settings (its render targets at the selected resolution
    /// and Resolution Scale plus a texture-pool constant per Texture Quality; the render-target table is UNRESOLVED).
    /// The viewer: the measured process local usage (HOST POLICY).
    pub used: u64,
    /// 100 % of the bar: the adapter's dedicated video memory, or its shared system memory on a unified-memory
    /// adapter (STATIC; the viewer resolves that flag on its D3D12 device only).
    pub total: u64,
    /// The red threshold: the OS budget of the local segment group, or 9/10 of `total` when 0 (STATIC).
    pub budget: u64,
}

/// Fill fraction and over-budget state of the VRAM bar (STATIC rule): numerator = min(used, total); fill =
/// numerator / total in whole MiB, clamped to [0, 1]; over when the numerator exceeds the budget in bytes.
pub fn vram_fill(v: Option<VramBar>) -> (f32, bool) {
    match v {
        Some(b) if b.total >> 20 > 0 => {
            let used = b.used.min(b.total);
            (((used >> 20) as f32 / (b.total >> 20) as f32).clamp(0., 1.), used > b.budget)
        }
        _ => (0., false),
    }
}

/// The game's colour for the bar's fill rectangle (`VRAMUsageRectangle`; STATIC rule): `red` over the budget;
/// otherwise, in whole MiB, t = (budget - used) / budget clamped to [0, 1] while used + 150 <= budget, else 0;
/// `default` when t > 0.15, below that red faded by t towards (1, 1, 1, 0).
pub fn vram_tint(v: Option<VramBar>, red: [f32; 4], default: [f32; 4]) -> [f32; 4] {
    let Some(b) = v else { return default };
    let used = b.used.min(b.total);
    if used > b.budget {
        return red;
    }
    let (n, budget) = ((used >> 20) as i64, (b.budget >> 20) as i64);
    let t = if n + 150 <= budget { ((budget - n) as f32 / budget as f32).clamp(0., 1.) } else { 0. };
    if t > 0.15 {
        return default;
    }
    [(1. - t) * red[0] + t, (1. - t) * red[1] + t, (1. - t) * red[2] + t, (1. - t) * red[3]]
}

/// HYPOTHESIS (the widget's advanced-colour blend is UNRESOLVED): a tint's alpha says how far its colour multiplies
/// the image, so [1, 1, 1, 0] leaves it unchanged and an opaque tint multiplies fully.
fn vram_tint_multiply(c: [f32; 4]) -> [f32; 4] {
    [1. + (c[0] - 1.) * c[3], 1. + (c[1] - 1.) * c[3], 1. + (c[2] - 1.) * c[3], 1.]
}

/// The line under the VRAM Usage label (AUTHORED; the game shows none): the bar's percentage and what it measures.
fn vram_note(v: Option<VramBar>) -> String {
    match v {
        Some(b) if b.total >> 20 > 0 => format!("{:.0}% of the VRAM, measured (the game estimates from its settings)", vram_fill(v).0 * 100.),
        _ => "VRAM figures not available on this device".into(),
    }
}

fn vram_bar(ui: &mut Ui, o: &Options, f: &Value, cell: Rect) {
    let lay = ui.assets.layout(GAME_VIDEO);
    let profile = &ui.assets.profile;
    let panel = jsonc::fields(&lay, profile, "VideoOptionsPanel").unwrap_or(Value::Null);
    let bar = jsonc::fields(&lay, profile, "VRAMUsageImage").unwrap_or(Value::Null);
    let fill = jsonc::fields(&lay, profile, "VRAMUsageRectangle").unwrap_or(Value::Null);
    let r = rect_of(f.get("rect"));
    let (w, h) = (ui.px(r.w), ui.px(r.h));
    // centred in the value column like the other controls (AUTHORED placement)
    let at = [cell.x + (cell.w - w) * 0.5, cell.y + (cell.h - h) * 0.5];
    let (frac, _) = vram_fill(o.vram);
    // STATIC: the game applies vram_tint to the fill rectangle and leaves the bar image unchanged.
    let color = |k: &str, or: [f32; 4]| crate::jsonc::color_of(panel.get(k)).unwrap_or(or);
    let tint = vram_tint_multiply(vram_tint(o.vram, color("vramUsageBarTintColor", [1.; 4]), color("vramUsageBarDefaultTintColor", [1., 1., 1., 0.])));
    if let Some(n) = bar.get("filename").and_then(Value::as_str) {
        ui.image(n, 0, at, [1.; 4]);
    }
    let off = crate::jsonc::xy_of(panel.get("vramUsageBarOffset"));
    if let Some(s) = fill.get("filename").and_then(Value::as_str).and_then(|n| ui.sheet(n)) {
        let (fw, fh) = (s.frame_w as f32, s.h as f32);
        let dst = Rect::new(at[0] + ui.px(off[0]), at[1] + ui.px(off[1]), ui.px(fw * frac), ui.px(fh));
        if frac > 0. {
            ui.image_part(&s, 0, [0., 0., fw * frac, fh], dst, tint);
        }
    }
}

/// Live viewer settings of a tab's table: widget name -> option id in the store.
fn live_id(file: &str, widget: &str) -> Option<&'static str> {
    match (file, widget) {
        (SOUND, "Sound") => Some(ids::SOUND),
        (SOUND, "Music") => Some(ids::MUSIC),
        _ => None,
    }
}

/// `TooltipStyle` (`_profilehd.json`) with the widget's `tooltipStyle` override (`showAfterDelay`).
/// A widget's `tooltipString`: one string key, or (viewer extension) a list of keys shown one after the other, each
/// from a new line.
fn tip_text(ui: &Ui, f: &Value) -> String {
    match f.get("tooltipString") {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(|k| ui.assets.text(k)).collect::<Vec<_>>().join("
"),
        v => ui.assets.text(v.and_then(Value::as_str).unwrap_or("")),
    }
}

pub fn tip_style(ui: &Ui, f: &Value) -> crate::ui::TipStyle {
    let base = ui.assets.var("TooltipStyle");
    let mut font = style::style_of(base.get("fontStyle").unwrap_or(&Value::Null));
    let pad = |i: usize| base.get("padding").and_then(|p| p.get(i)).and_then(|v| num(Some(v))).unwrap_or(if i % 2 == 0 { 20. } else { 12. });
    let mut padding = [pad(0), pad(1), pad(2), pad(3)];
    if ui.mode.is_classic() {
        let ratio = ui.mode.layout_height() / crate::ui::LAYOUT_HEIGHT;
        font.size *= ratio;
        padding = padding.map(|p| p * ratio);
    }
    let delayed = f.get("tooltipStyle").and_then(|s| s.get("showAfterDelay")).and_then(Value::as_bool).unwrap_or(false);
    crate::ui::TipStyle {
        font,
        padding,
        background: jsonc::color_of(base.get("backgroundColor")).unwrap_or([0., 0., 0., 0.75]),
        delay_s: if delayed { TIP_DELAY_S } else { 0. },
    }
}

// ---------------------------------------------------------------- video tab: recording

/// Carousel parts: the field style and colours; arrows HYPOTHESIS (the slider arrows).
fn carousel_parts(ui: &Ui, f: &Value) -> SelectorParts {
    let a = ui.assets;
    let arrow = |k: &str, d: &str| a.var(k).get("filename").and_then(Value::as_str).unwrap_or(d).to_string();
    SelectorParts {
        left: arrow("SettingsSliderLeftButtonFields", "PauseMenu\\LeftArrow"),
        right: arrow("SettingsSliderRightButtonFields", "PauseMenu\\RightArrow"),
        style: style::style_of(f.get("style").unwrap_or(&Value::Null)),
        enabled_color: jsonc::color_of(f.get("enabledColor")).unwrap_or_else(|| style::color(a, "FontColorLightGold")),
        disabled_color: jsonc::color_of(f.get("disabledColor")).unwrap_or_else(|| style::color(a, "FontColorGray")),
    }
}

/// Greedy word wrap of `text` into `area` (lines of the face's line height, `Ui::line_h`, centred as a block); a text
/// longer than the area ends with "...".
pub(crate) fn wrapped(ui: &mut Ui, text: &str, st: &Style, area: Rect) {
    let line_h = ui.line_h(st);
    let max = ((area.h / line_h).floor() as usize).max(1);
    let mut lines = wrap_lines(ui, text, st, area.w);
    if lines.len() > max {
        lines.truncate(max);
        if let Some(l) = lines.last_mut() {
            l.push_str(" ...");
        }
    }
    let top = area.y + (area.h - line_h * lines.len() as f32) * 0.5;
    // The lines are wrapped here (the last one may carry " ..."): `Ui::text` must not wrap them again.
    let one = Style { wrap: false, ..st.align(st.h, VAlign::Center) };
    for (k, l) in lines.iter().enumerate() {
        ui.text(l, &one, Rect::new(area.x, top + line_h * k as f32, area.w, line_h));
    }
}

/// Greedy word wrap of `text` into lines no wider than `w` (a longer word stays on its own line).
pub(crate) fn wrap_lines(ui: &Ui, text: &str, st: &Style, w: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(l) if ui.text_width(&format!("{l} {word}"), st) <= w => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

/// What the encoder setting means for the preset labels: NVENC (or `auto` while NVENC can open).
fn nvenc_in_use(encoder: &str, codec: &str, st: &store::record::Status) -> bool {
    match encoder {
        "nvenc" => true,
        "auto" => store::record::allowed(store::record::ids::ENCODER, "nvenc", codec, encoder, st).is_ok(),
        _ => false,
    }
}

/// The recording key(s) as the Controls page names them.
fn binding_text(ui: &Ui, o: &Options, command: &str) -> String {
    let Some(ci) = COMMANDS.iter().position(|c| c.id == command) else { return String::new() };
    let keys: Vec<String> = (0..2).filter_map(|s| o.saved.get(ci, s)).map(|i| key_name(ui, Some(i))).collect();
    if keys.is_empty() {
        key_name(ui, None)
    } else {
        keys.join(" / ")
    }
}

/// One read-only value cell (`valueOf`): (text, colour override).
fn value_text(ui: &Ui, o: &Options, of: &str, st: &store::record::Status) -> (String, Option<[f32; 4]>) {
    use store::record::{ids as rid, switch};
    let red = Some([1., 0.35, 0.35, 1.]);
    let gray = Some(style::color(ui.assets, "FontColorGray"));
    let s = o.store.read().unwrap_or_else(|e| e.into_inner());
    match of {
        "binding:record" => (binding_text(ui, o, "record"), None),
        rid::FFMPEG_ARGS => {
            let (v, from) = match st.cli.iter().find(|(i, _)| i == rid::FFMPEG_ARGS) {
                Some((_, v)) => (v.clone(), "--record-ffmpeg-args".to_string()),
                None => {
                    let v = s.get(rid::FFMPEG_ARGS).as_str().unwrap_or("").to_string();
                    let from = match s.source(rid::FFMPEG_ARGS) {
                        store::Source::Env => switch(rid::FFMPEG_ARGS).and_then(|w| w.env).unwrap_or("env").to_string(),
                        _ => "options file".into(),
                    };
                    (v, from)
                }
            };
            if v.trim().is_empty() {
                ("None. NOT WIRED for editing: no text entry in this window; set with --record-ffmpeg-args or D2R_RECORD_FFMPEG_ARGS".into(), gray)
            } else {
                (format!("{v}  ({from}; replaces the encoder arguments)"), None)
            }
        }
        "record:next" => match (&st.wired, &st.next) {
            (false, _) => ("NOT WIRED: the recorder does not read these options yet; it uses the command line, D2R_RECORD_* and its defaults".into(), red),
            (true, Some(Ok(c))) => (c.clone(), None),
            (true, Some(Err(e))) => (format!("K is refused: {e}"), red),
            (true, None) => ("Checking...".into(), gray),
        },
        "record:status" => {
            let mut parts: Vec<String> = Vec::new();
            if st.live {
                parts.push("REC is live: changes apply to the next recording".into());
            }
            let codec = s.get(rid::CODEC).as_str().unwrap_or("h264").to_string();
            let encoder = s.get(rid::ENCODER).as_str().unwrap_or("auto").to_string();
            if let Err(e) = store::record::allowed(rid::CODEC, &codec, &codec, &encoder, st) {
                parts.push(format!("{} with {} is not available: {e}", codec.to_uppercase(), encoder));
            }
            if !st.wired {
                parts.push("No report from the recorder yet (NOT WIRED)".into());
            } else {
                parts.push(match &st.ffmpeg {
                    Some(f) => format!("ffmpeg {f}"),
                    None => "ffmpeg not found: K records nothing".into(),
                });
                match &st.probe {
                    store::record::Probe::Running => parts.push("checking the encoders".into()),
                    store::record::Probe::Done(l) => {
                        let ok: Vec<&str> = l.iter().filter(|(_, r)| r.is_ok()).map(|(n, _)| n.as_str()).collect();
                        parts.push(format!("encoders that open: {}", if ok.is_empty() { "none".into() } else { ok.join(", ") }));
                    }
                    store::record::Probe::Unknown => {}
                }
            }
            if !st.live && parts.is_empty() {
                parts.push("Ready".into());
            }
            let c = if st.live { red } else { None };
            (parts.join(". "), c)
        }
        _ => (String::new(), None),
    }
}

/// Why a control row cannot be changed, or which of its entries cannot be chosen (the small line
/// under the label).
fn row_note(o: &Options, f: &Value, st: &store::record::Status) -> Option<String> {
    if f.get("applies").and_then(Value::as_str) == Some("not yet") {
        // A game row with no viewer counterpart yet.
        return Some("not in the viewer yet".into());
    }
    // The host's own note first (a host-only row is drawn as in the viewer below)
    if let (Some(h), Some(id)) = (o.host, f.get("optionId").and_then(Value::as_str).or_else(|| f.get("valueOf").and_then(Value::as_str))) {
        if let Some(n) = h.note((h.option)(id)) {
            return Some(n);
        }
    }
    if f.get("valueOf").and_then(Value::as_str) == Some(VRAM_VALUE) {
        return Some(vram_note(o.vram));
    }
    let id = f.get("optionId").and_then(Value::as_str)?;
    let s = o.store.read().unwrap_or_else(|e| e.into_inner());
    if let Some(l) = store::record::locked(&s, st, id) {
        return Some(l);
    }
    if let Some(n) = store::video::busy_note(id) {
        // The scene is applying a live Video change (live::busy).
        return Some(n);
    }
    if f.get("applies").is_none() {
        if let Some(n) = store::video::note(&s, id) {
            return Some(n);
        }
        if o.client_hosted() {
            if let Some(n) = store::gameplay::note(&s, id) {
                return Some(n);
            }
        }
        if let Some(n) = f.get("note").and_then(Value::as_str) {
            // viewer extension (AUTHORED): e.g. a stored value whose owner does not read it yet
            return Some(n.to_string());
        }
    }
    if f.get("applies").and_then(Value::as_str) == Some("next start") {
        // AUTHORED: the owner reads the value once at start-up (d2r_options::video); a layout "note" (viewer
        // extension) adds the row's own line, e.g. a value no owner reads yet
        let mut parts = vec!["applies at the next start".to_string()];
        parts.extend(store::video::note(&s, id));
        parts.extend(f.get("note").and_then(Value::as_str).map(str::to_string));
        return Some(parts.join("; "));
    }
    let codec = s.get(store::record::ids::CODEC).as_str().unwrap_or("h264").to_string();
    let encoder = s.get(store::record::ids::ENCODER).as_str().unwrap_or("auto").to_string();
    let states = f.get("states").and_then(Value::as_array)?;
    let values = f.get("values").and_then(Value::as_array)?;
    let off: Vec<String> = states
        .iter()
        .zip(values)
        .filter_map(|(l, v)| store::record::allowed(id, v.as_str()?, &codec, &encoder, st).err().map(|e| format!("{} ({e})", l.as_str().unwrap_or(""))))
        .collect();
    (!off.is_empty()).then(|| format!("Not available: {}", off.join("; ")))
}

/// The Video page: the Recording block of [`VIDEO`] (every row is live).
fn recording_page(ui: &mut Ui, o: &mut Options, file: &str) {
    use store::record::ids as rid;
    let st = store::record::status();
    let panel = panel_rect(ui);
    let rows = page_rows(ui, o, file);
    o.listed = rows.iter().map(|(n, ws)| (n.clone(), ws.iter().find_map(|(_, _, f)| row_note(o, f, &st)))).collect();
    let row_h = ui.px(num(Some(&ui.assets.var("OptionsTableRowHeight"))).unwrap_or(100.));
    let c1 = ui.px(num(ui.assets.var("OptionsTableColumn1").get("width")).unwrap_or(1000.));
    let c2 = ui.px(num(ui.assets.var("OptionsTableColumn2").get("width")).unwrap_or(700.));
    let (bar, sp) = scroll_bar(ui, file, panel, "ScrollBarBackground", "ScrollController");
    let off = ui.scroll(&format!("options/{file}/scroll"), &sp, panel, row_h * rows.len() as f32, bar);
    ui.push_clip(panel);
    let sparts = slider_parts(ui);
    let slider_r = rect_of(Some(&ui.assets.var("OptionsSliderRect")));
    let toggle_r = rect_of(Some(&ui.assets.var("OptionsToggleRect")));
    let gray = style::color(ui.assets, "FontColorGray");
    for (k, (_, ws)) in rows.iter().enumerate() {
        let y = panel.y + row_h * k as f32 - off;
        if y + row_h < panel.y || y > panel.bottom() {
            continue;
        }
        let cell1 = Rect::new(panel.x, y, c1, row_h);
        let cell2 = Rect::new(panel.x + c1, y, c2, row_h);
        let row = Rect::new(cell1.x, y, c1 + c2, row_h);
        let note = ws.iter().find_map(|(_, _, f)| row_note(o, f, &st));
        let tip_of = |ui: &Ui, f: &Value| tip_text(ui, f);
        let m0 = ui.mark();
        let mut changed = false;
        for (ty, name, f) in ws {
            let oid = f.get("optionId").and_then(Value::as_str);
            let locked = oid.is_some_and(|id| {
                let s = o.store.read().unwrap_or_else(|e| e.into_inner());
                store::record::locked(&s, &st, id).is_some()
                    || store::video::dlss_nr_locked(&s, id)
            });
            let wid = format!("options/{name}");
            match ty.as_str() {
                _ if f.get("applies").and_then(Value::as_str) == Some("not yet") => {
                    // a game row the viewer cannot act on yet: no control, the game's tooltip and the note
                    let mut tip = tip_of(ui, f);
                    if let Some(n) = &note {
                        tip = if tip.is_empty() { n.clone() } else { format!("{tip}\n{n}") };
                    }
                    let ts = tip_style(ui, f);
                    ui.tooltip(crate::ui::id(&["options/tip", name]), row, &tip, &ts);
                }
                "TextBoxWidget" if f.get("$divider").is_some() => {
                    let stl = style::style_of(f.get("style").unwrap_or(&Value::Null));
                    let t = ui.assets.text(f.get("text").and_then(Value::as_str).unwrap_or(""));
                    let d = &f["$divider"];
                    let dn = d.get("filename").and_then(Value::as_str).unwrap_or("PauseMenu\\Divider").to_string();
                    let dr = rect_of(d.get("rect"));
                    ui.section(&t, &stl, cell1, &dn, [dr.x, dr.y]);
                }
                "TextBoxWidget" if f.get("valueOf").is_some() => {
                    let r = rect_of(f.get("rect"));
                    let area = Rect::new(row.x + ui.px(r.x), y + ui.px(r.y), ui.px(r.w), if r.h > 0. { ui.px(r.h) } else { row_h });
                    let (text, col) = value_text(ui, o, f["valueOf"].as_str().unwrap_or(""), &st);
                    let mut stl = style::style_of(f.get("style").unwrap_or(&Value::Null));
                    if let Some(c) = col {
                        stl = stl.color(c);
                    }
                    wrapped(ui, &text, &stl, area);
                    let tip = tip_of(ui, f);
                    if !tip.is_empty() {
                        let ts = tip_style(ui, f);
                        ui.tooltip(crate::ui::id(&["options/tip", name]), row, &tip, &ts);
                    }
                }
                "TextBoxWidget" => {
                    let stl = style::style_of(f.get("style").unwrap_or(&Value::Null));
                    let t = ui.assets.text(f.get("text").and_then(Value::as_str).unwrap_or(""));
                    match &note {
                        Some(n) => {
                            let h = row_h * 0.58;
                            ui.text(&t, &stl, Rect::new(cell1.x, y, c1, h));
                            let ns = Style::new(crate::assets::Face::Formal, 20., gray).align(HAlign::Left, VAlign::Center);
                            wrapped(ui, n, &ns, Rect::new(cell1.x, y + h, c1, row_h - h));
                        }
                        None => {
                            ui.text(&t, &stl, cell1);
                        }
                    }
                }
                "CarouselWidget" => {
                    let Some(id) = oid else { continue };
                    let states: Vec<String> = f.get("states").and_then(Value::as_array).into_iter().flatten().map(|v| ui.assets.text(v.as_str().unwrap_or(""))).collect();
                    let values: Vec<String> = f.get("values").and_then(Value::as_array).into_iter().flatten().map(|v| v.as_str().unwrap_or("").to_string()).collect();
                    let (cur, codec, encoder) = {
                        let s = o.store.read().unwrap_or_else(|e| e.into_inner());
                        let w = |i: &str| s.get(i).as_str().unwrap_or("").to_string();
                        (w(id), w(rid::CODEC), w(rid::ENCODER))
                    };
                    let mut labels = states.clone();
                    if id == rid::PRESET && nvenc_in_use(&encoder, &codec, &st) {
                        for (l, v) in labels.iter_mut().zip(&values) {
                            l.push_str(&format!(" ({})", store::record::nvenc_preset(v)));
                        }
                    }
                    // A carousel without "values" edits an integer option (state index = value,
                    // e.g. Chat Font Size 0..3, the setting's own numbers)
                    let numbered = values.is_empty();
                    let allowed: Vec<bool> = if numbered { vec![true; states.len()] } else { values.iter().map(|v| store::record::allowed(id, v, &codec, &encoder, &st).is_ok()).collect() };
                    let mut index = if numbered {
                        let s = o.store.read().unwrap_or_else(|e| e.into_inner());
                        (s.get_i64(id).max(0) as usize).min(states.len().saturating_sub(1))
                    } else {
                        values.iter().position(|v| *v == cur).unwrap_or(0)
                    };
                    let cr = rect_of(f.get("rect"));
                    let (cw, ch) = (ui.px(cr.w), ui.px(cr.h));
                    let r = Rect::new(cell2.x + (cell2.w - cw) * 0.5, cell2.y + (cell2.h - ch) * 0.5, cw, ch);
                    let p = carousel_parts(ui, f);
                    let wrap = f.get("wrapAround").and_then(Value::as_bool).unwrap_or(false);
                    if ui.carousel(&wid, &p, r, &mut index, &labels, &allowed, wrap, !locked) {
                        changed = true;
                        if numbered {
                            if let Ok(mut s) = o.store.write() {
                                s.set(id, Value::from(index as i64));
                            }
                        } else if let (Some(v), Ok(mut s)) = (values.get(index), o.store.write()) {
                            s.set(id, Value::from(v.as_str()));
                        }
                    }
                    let mut tip = tip_of(ui, f);
                    if let Some(n) = &note {
                        tip = format!("{tip}\n{n}");
                    }
                    let ts = tip_style(ui, f);
                    ui.tooltip(crate::ui::id(&["options/tip", name]), row, &tip, &ts);
                }
                "SettingsSliderWidget" => {
                    let Some(id) = oid else { continue };
                    let range = f.get("range").and_then(Value::as_array).map(|a| [num(a.first()).unwrap_or(0.) as i32, num(a.get(1)).unwrap_or(100.) as i32]).unwrap_or([0, 100]);
                    let inc = num(f.get("increment")).unwrap_or(1.) as i32;
                    let (sw, sh) = (ui.px(slider_r.w), ui.px(slider_r.h));
                    let r = Rect::new(cell2.x + (cell2.w - sw) * 0.5, cell2.y + (cell2.h - sh) * 0.5, sw, sh);
                    let mut p = sparts.clone();
                    if let Some(t) = f.get("indicatorFilepath").and_then(Value::as_str) {
                        p.thumb = t.to_string();
                    }
                    let stored = o.store.read().map(|s| s.get_i64(id) as i32).unwrap_or(range[0]);
                    if f.get("positionTable").and_then(Value::as_str) == Some(CAP_TABLE) {
                        // STATIC: the slider uses the original positions. Only moving it writes to the store,
                        // so opening the page preserves a saved off-grid cap.
                        let was = store::video::cap_position(stored);
                        let mut pos = was;
                        let shown = |q: i32| if q == was { stored } else { store::video::cap_value(q) }.to_string();
                        if ui.slider_shown(&wid, &p, r, &mut pos, range, inc, !locked, shown) && pos != was {
                            changed = true;
                            if let Ok(mut s) = o.store.write() {
                                s.set(id, Value::from(store::video::cap_value(pos)));
                            }
                        }
                    } else if id == store::display::ids::RESOLUTION_SCALE {
                        let mut v = stored.clamp(range[0], range[1]);
                        if ui.slider_shown(&wid, &p, r, &mut v, range, inc, !locked, |q| format!("{q}%")) {
                            changed = true;
                            if let Ok(mut s) = o.store.write() {
                                s.set(id, Value::from(v));
                            }
                        }
                    } else {
                        let mut v = stored;
                        if ui.slider(&wid, &p, r, &mut v, range, inc, !locked) {
                            changed = true;
                            if let Ok(mut s) = o.store.write() {
                                if id == store::gameplay::ids::OFFLINE_DIFFICULTY_SCALING && o.client_hosted() {
                                    store::gameplay::set_difficulty_scaling(
                                        &mut s,
                                        store::gameplay::DifficultyScaling::Custom(v as u8),
                                    );
                                } else {
                                    s.set(id, Value::from(v));
                                }
                            }
                        }
                    }
                    let mut tip = tip_of(ui, f);
                    if let Some(n) = &note {
                        tip = format!("{tip}\n{n}");
                    }
                    let ts = tip_style(ui, f);
                    ui.tooltip(crate::ui::id(&["options/tip", name]), row, &tip, &ts);
                }
                "NumericInputTextBoxWidget" => {
                    // The online game settings' number fields (`MaxPlayers` 1..8,
                    // `MaxLevelDifference` 0..99): the value between the widget's own up / down buttons, as the
                    // lobby's Create Game fields (`frontend::lobby::numeric`)
                    let Some(id) = oid else { continue };
                    let lo = num(f.get("minValue")).unwrap_or(0.) as i32;
                    let hi = num(f.get("maxValue")).unwrap_or(99.) as i32;
                    let button = |k: &str| -> (String, [f32; 2], f32) {
                        let b = f.get(k).cloned().unwrap_or(Value::Null);
                        let file = b.get("filename").and_then(Value::as_str).unwrap_or("").to_string();
                        let at = f.get(format!("{k}/rect")).or_else(|| b.get("rect")).map_or([0., 0.], |r| xy_of(Some(r)));
                        (file, at, num(b.get("repeatDelayMS")).unwrap_or(100.) / 1000.)
                    };
                    let (up, up_off, repeat_s) = button("scrollUpButton");
                    let (down, down_off, _) = button("scrollDownButton");
                    let style = style::style_of(f.get("fontStyle").or_else(|| f.get("style")).unwrap_or(&Value::Null));
                    // the container holds the background image and the field at their own rects. HYPOTHESIS: the
                    // size-less container (`$OptionsNumericContainerRect` {-5, -22}) sits at the control cell's
                    // centre, as the other controls are centred (its field, 44 high at y -22, is then centred too)
                    let nr = rect_of(f.get("rect"));
                    let (at, inner) = match f.get("$container").map(|c| rect_of(Some(c))) {
                        Some(c) => ([cell2.x + cell2.w * 0.5 + ui.px(c.x), cell2.y + cell2.h * 0.5 + ui.px(c.y)], [nr.x, nr.y]),
                        None => ([cell2.x + (cell2.w - ui.px(nr.w)) * 0.5, cell2.y + (cell2.h - ui.px(nr.h)) * 0.5], [0., 0.]),
                    };
                    let r = Rect::new(at[0] + ui.px(inner[0]), at[1] + ui.px(inner[1]), ui.px(nr.w), ui.px(nr.h));
                    let bg = f.get("$background");
                    let background = bg.and_then(|b| b.get("filename")).and_then(Value::as_str).unwrap_or("").to_string();
                    let br = rect_of(bg.and_then(|b| b.get("rect")));
                    let parts = crate::ui::NumberParts { background, background_off: [br.x - inner[0], br.y - inner[1]], up, up_off, down, down_off, repeat_s, style };
                    let mut v = o.store.read().map(|s| s.get_i64(id) as i32).unwrap_or(lo);
                    if ui.number(&wid, &parts, r, &mut v, [lo, hi], !locked) {
                        changed = true;
                        if let Ok(mut s) = o.store.write() {
                            s.set(id, Value::from(v));
                        }
                    }
                    let mut tip = tip_of(ui, f);
                    if let Some(n) = &note {
                        tip = format!("{tip}
{n}");
                    }
                    let ts = tip_style(ui, f);
                    ui.tooltip(crate::ui::id(&["options/tip", name]), row, &tip, &ts);
                }
                "FocusableWidget" if f.get("valueOf").and_then(Value::as_str) == Some(VRAM_VALUE) => {
                    vram_bar(ui, o, f, cell2);
                    let mut tip = tip_of(ui, f);
                    if let Some(n) = &note {
                        tip = format!("{tip}\n{n}");
                    }
                    let ts = tip_style(ui, f);
                    ui.tooltip(crate::ui::id(&["options/tip", name]), row, &tip, &ts);
                }
                "ToggleButtonWidget" => {
                    let Some(id) = oid else { continue };
                    let sheet = f.get("filename").and_then(Value::as_str).unwrap_or("Lobby\\CreateGame\\CreateGame_AdvancedCheckbox").to_string();
                    let (tw, th) = (ui.px(toggle_r.w), ui.px(toggle_r.h));
                    let r = Rect::new(cell2.x + (cell2.w - tw) * 0.5, cell2.y + (cell2.h - th) * 0.5, tw, th);
                    let mut b = o.store.read().map(|s| s.get_bool(id)).unwrap_or(true);
                    if ui.checkbox(&wid, &sheet, r, &mut b, !locked, f.get("sound").and_then(Value::as_str)) {
                        changed = true;
                        if let Ok(mut s) = o.store.write() {
                            s.set(id, Value::from(b));
                        }
                    }
                    let mut tip = tip_of(ui, f);
                    if let Some(n) = &note {
                        tip = format!("{tip}\n{n}");
                    }
                    let ts = tip_style(ui, f);
                    ui.tooltip(crate::ui::id(&["options/tip", name]), row, &tip, &ts);
                }
                _ => {}
            }
        }
        see_row(ui, o, format!("{file}/{k}"), m0, row, changed);
    }
    ui.pop_clip();
}

// ---------------------------------------------------------------- about tab

/// The authored About page displays host-specific credits (`crate::credits::sections_for_host`) with headers as
/// on the other pages (`$StyleSettingsTitle` + `PauseMenu\Divider`), paragraphs in the Formal face at
/// `$MediumFontSize` (AUTHORED), list items indented; scrolls with the panel's scroll bar.
fn about_page(ui: &mut Ui, o: &mut Options) {
    let panel = panel_rect(ui);
    let row_h = ui.px(num(Some(&ui.assets.var("OptionsTableRowHeight"))).unwrap_or(100.));
    let (bar, sp) = scroll_bar(ui, VIDEO, panel, "ScrollBarBackground", "ScrollController");
    let title = style::named(ui.assets, "StyleSettingsTitle");
    let size = num(Some(&ui.assets.var("MediumFontSize"))).unwrap_or(26.);
    let body = Style::new(crate::assets::Face::Formal, size, style::color(ui.assets, "FontColorWhite")).align(HAlign::Left, VAlign::Center);
    let divider_off = rect_of(Some(&ui.assets.var("OptionsDividerRect")));
    let line_h = ui.line_h(&body);
    let gap = ui.px(18.);
    let indent = ui.px(40.);
    let width = panel.w - ui.px(80.);
    // layout first (content height for the scroll bar)
    enum Item {
        Head(&'static str),
        Line(String, f32),
        Gap,
    }
    let mut items = Vec::new();
    for s in crate::credits::sections_for_host(o.build, o.client_hosted()) {
        items.push(Item::Head(s.title));
        for p in &s.body {
            let (text, x) = match p.strip_prefix("- ") {
                Some(t) => (format!("\u{2022} {t}"), indent),
                None => (p.clone(), 0.),
            };
            for l in wrap_lines(ui, &text, &body, width - x) {
                items.push(Item::Line(l, x));
            }
            items.push(Item::Gap);
        }
    }
    let height = |i: &Item| match i {
        Item::Head(_) => row_h,
        Item::Line(..) => line_h,
        Item::Gap => gap,
    };
    let content_h: f32 = items.iter().map(height).sum();
    let off = ui.scroll("options/about/scroll", &sp, panel, content_h, bar);
    ui.push_clip(panel);
    let mut y = panel.y - off;
    for i in &items {
        let h = height(i);
        if y + h >= panel.y && y <= panel.bottom() {
            match i {
                Item::Head(t) => ui.section(t, &title, Rect::new(panel.x, y, width, row_h), "PauseMenu\\Divider", [divider_off.x, divider_off.y]),
                Item::Line(l, x) => {
                    ui.text(l, &body, Rect::new(panel.x + x, y, width - x, line_h));
                }
                Item::Gap => {}
            }
        }
        y += h;
    }
    ui.pop_clip();
}

// ---------------------------------------------------------------- controls tab

fn key_name(ui: &Ui, i: Option<Input>) -> String {
    match i {
        None => ui.assets.text("@KeyNone"),
        Some(i) => i.name_key().resolve(&|k| ui.assets.strings.get(k).cloned()),
    }
}

pub fn command_name(ui: &Ui, ci: usize) -> String {
    let c = &COMMANDS[ci];
    c.game_name.and_then(|k| ui.assets.strings.get(k).cloned()).unwrap_or_else(|| c.name.to_string())
}

fn taken_key_text(template: Option<&str>, holder: &str) -> String {
    use crate::item_stat_lines::{Arg, sprintf};
    template.and_then(|s| sprintf(s, &[Arg::Str(holder)]))
        .unwrap_or_else(|| format!("This key is used by {holder}."))
}

fn mod_label_style(ui: &Ui, label: &str, mut st: Style, width: f32) -> Style {
    st.wrap = false;
    let measured = ui.text_width(label, &st);
    if measured > width && measured > 0. {
        st.size *= (width / measured).clamp(0.75, 1.);
    }
    st
}

fn draw_mod_label(ui: &mut Ui, label: &str, st: Style, area: Rect) -> bool {
    let st = mod_label_style(ui, label, st, area.w);
    ui.push_clip(area);
    ui.text(label, &st, area);
    ui.pop_clip();
    ui.text_width(label, &st) > area.w
}

fn fit_mod_tip(text: &str, rows: usize, fits: impl Fn(&str) -> bool) -> String {
    if rows == 0 {
        return String::new();
    }
    let mut lines = Vec::<String>::new();
    for mut rest in text.split('\n') {
        loop {
            if lines.len() == rows {
                let last = lines.last_mut().unwrap();
                while !fits(&format!("{last}...")) {
                    if last.pop().is_none() {
                        return lines.join("\n");
                    }
                }
                last.push_str("...");
                return lines.join("\n");
            }
            if fits(rest) {
                lines.push(rest.to_owned());
                break;
            }
            let ends: Vec<_> = rest.char_indices().map(|(i, _)| i).collect();
            let count = ends.partition_point(|&end| fits(&rest[..end]));
            if count <= 1 {
                return lines.join("\n");
            }
            let prefix = &rest[..ends[count - 1]];
            let cut = if rest[prefix.len()..].starts_with(char::is_whitespace) {
                prefix.len()
            } else {
                prefix.rfind(char::is_whitespace).filter(|&i| i > 0).unwrap_or(prefix.len())
            };
            lines.push(rest[..cut].trim_end().to_owned());
            rest = rest[cut..].trim_start();
            if rest.is_empty() {
                break;
            }
        }
    }
    lines.join("\n")
}

fn mod_tooltip(ui: &mut Ui, id: crate::ui::Id, area: Rect, text: &str, style: &crate::ui::TipStyle) {
    if text.is_empty() || !area.contains(ui.input.cursor) || ui.pointer_blocked() {
        ui.tooltip(id, area, "", style);
        return;
    }
    let [left, top, right, bottom] = style.padding.map(|p| ui.px(p));
    let line = ui.line_h(&style.font);
    let rows = if line > 0. { ((ui.h - top - bottom) / line).floor() as usize } else { 0 };
    let fitted = fit_mod_tip(text, rows, |s| ui.text_width(s, &style.font) + left + right <= ui.w);
    ui.tooltip(id, area, &fitted, style);
}

fn controls(ui: &mut Ui, o: &mut Options) {
    let panel = panel_rect(ui);
    let at = |ui: &Ui, r: &jsonc::LRect| [panel.x + ui.px(r.x), panel.y + ui.px(r.y)];
    // header
    let hf = ui.assets.fields(KEYS, "HeaderTable");
    let hr = rect_of(hf.get("rect"));
    let h_at = at(ui, &hr);
    let hrow = ui.px(num(hf.get("rowHeight")).unwrap_or(50.));
    let pad_l = num(hf.get("cellPadding").and_then(|p| p.get("left"))).unwrap_or(40.);
    let mut x = h_at[0];
    for (i, n) in ["BindingNameTitle", "PrimaryKeyTitle", "SecondaryKeyTitle"].iter().enumerate() {
        let f = ui.assets.fields(KEYS, n);
        let st = style::style_of(f.get("style").unwrap_or(&Value::Null));
        let t = ui.assets.text(f.get("text").and_then(Value::as_str).unwrap_or(""));
        let cw = ui.px(hf.get("columns").and_then(|c| c.get(i)).and_then(|c| num(c.get("width"))).unwrap_or(500.));
        ui.text(&t, &st, Rect::new(x + ui.px(pad_l), h_at[1], cw - ui.px(pad_l), hrow));
        x += cw;
    }
    // list
    let lf = ui.assets.fields(KEYS, "BindingsList");
    let lr = rect_of(lf.get("rect"));
    let l_at = at(ui, &lr);
    let view = Rect::new(l_at[0], l_at[1], ui.px(lr.w), ui.px(lr.h));
    let item_h = ui.px(rect_of(ui.assets.fields(KEYS, "Template").get("rect")).h.max(1.));
    let bf = ui.assets.fields(KEYS, "Binding");
    let col = |k: &str, d: [f32; 4]| jsonc::color_of(bf.get(k)).unwrap_or(d);
    let selected_c = col("selectedColor", [110. / 255., 110. / 255., 1., 1.]);
    let bound_c = col("boundColor", [199. / 255., 179. / 255., 119. / 255., 1.]);
    let unbound_c = col("unboundColor", [99. / 255., 99. / 255., 99. / 255., 1.]);
    let allunbound_c = col("allUnboundColor", [252. / 255., 70. / 255., 70. / 255., 1.]);
    let blink_on = num(bf.get("blinkOnSeconds")).unwrap_or(0.3);
    let blink_off = num(bf.get("blinkOffSeconds")).unwrap_or(0.2);
    let name_f = ui.assets.fields(KEYS, "BindingName");
    let name_st = style::style_of(name_f.get("style").unwrap_or(&Value::Null));
    let name_r = rect_of(name_f.get("rect"));
    let wrap_r = rect_of(ui.assets.fields(KEYS, "BindingNameWrapper").get("rect"));
    let key_st = style::style_of(ui.assets.fields(KEYS, "PrimaryKeyName").get("style").unwrap_or(&Value::Null));
    let cells = [rect_of(ui.assets.fields(KEYS, "PrimaryKeyButton").get("rect")), rect_of(ui.assets.fields(KEYS, "SecondaryKeyButton").get("rect"))];
    let key_text_x = [rect_of(ui.assets.fields(KEYS, "PrimaryKeyName").get("rect")).x, rect_of(ui.assets.fields(KEYS, "SecondaryKeyName").get("rect")).x];
    let (bar, sp) = scroll_bar(ui, KEYS, panel, "ScrollBarBackground", "ScrollBar");
    o.read_mods(false);
    let rows = o.key_rows();
    let game = if o.mod_commands.is_empty() { Vec::new() } else { o.game_inputs(&o.edit) };
    let mod_commands = o.mod_commands.clone();
    let mod_slots = o.mod_edit.resolve(&mod_commands, &inputs_of(&game));
    let content_h = item_h * rows.len() as f32;
    // while capturing, the overlay hands the wheel to the capture (its `Input.wheel` is 0 here)
    let off = ui.scroll("options/keys/scroll", &sp, view, content_h, bar);
    o.blink += ui.input.dt;
    let blink_visible = (o.blink % (blink_on + blink_off)) < blink_on;
    ui.push_clip(view);
    let item_hh = ui.px(cells[0].h.max(1.));
    let title_st = style::style_of(ui.assets.fields(KEYS, "BindingNameTitle").get("style").unwrap_or(&Value::Null));
    for (ri, row) in rows.iter().enumerate() {
        let y = view.y + item_h * ri as f32 - off;
        if y + item_h < view.y || y > view.bottom() {
            continue;
        }
        let wr = Rect::new(view.x + ui.px(wrap_r.x), y, ui.px(wrap_r.w), item_hh);
        let (ci, mod_command) = match *row {
            KeyRow::Cmd(ci) => (ci, None),
            KeyRow::Mod(i) => (COMMANDS.len() + i, Some((&mod_commands[i], &mod_slots[i]))),
            KeyRow::ModName(i) => {
                let nr = Rect::new(wr.x + ui.px(name_r.x), y, ui.px(name_r.w), item_hh);
                let m = &mod_commands[i];
                if draw_mod_label(ui, &m.mod_name, title_st.align(HAlign::Left, VAlign::Center), nr) {
                    let ts = tip_style(ui, &Value::Null);
                    mod_tooltip(ui, crate::ui::id(&["options/keys/mod", &m.mod_id]), nr, &m.mod_name, &ts);
                }
                continue;
            }
            // STATIC: the game's spacer id advances one row height and draws nothing.
            KeyRow::Spacer => continue,
            KeyRow::Viewer => {
                let nr = Rect::new(wr.x + ui.px(name_r.x), y, ui.px(name_r.w), item_hh);
                ui.text("Viewer", &title_st.align(HAlign::Left, VAlign::Center), nr);
                continue;
            }
            KeyRow::Missing(g) => {
                // If a list includes a command without a viewer action, draw only its label.
                // `bindings::key_rows` normally excludes these commands.
                let nr = Rect::new(wr.x + ui.px(name_r.x), y, ui.px(name_r.w), item_hh);
                let name = ui.assets.strings.get(g).cloned().unwrap_or_else(|| g.to_string());
                ui.text(&name, &name_st.color(unbound_c).align(HAlign::Left, VAlign::Center), nr);
                let cr = Rect::new(view.x + ui.px(cells[0].x), y, ui.px(cells[0].w + cells[1].w), item_hh);
                let tr = Rect::new(cr.x + ui.px(key_text_x[0]), y, cr.w, item_hh);
                ui.text("not in the viewer yet", &key_st.color(unbound_c).align(HAlign::Left, VAlign::Center), tr);
                continue;
            }
        };
        let wid = mod_command.map_or_else(|| COMMANDS[ci].id.to_string(), |(c, _)| format!("{}/{}", c.mod_id, c.id));
        let resp = ui.interact(crate::ui::id(&["options/keys/name", &wid]), wr, true);
        if resp.clicked {
            if o.selected != Some((ci, 0)) {
                if let Some(s) = lf.get("selectionChangedSound").and_then(Value::as_str) {
                    ui.sounds.push(s.to_string());
                }
            }
            o.selected = Some((ci, 0));
            o.cancel_capture();
        }
        let nr = Rect::new(wr.x + ui.px(name_r.x), y, ui.px(name_r.w), item_hh);
        let name = mod_command.map_or_else(|| command_name(ui, ci), |(c, _)| c.title.clone());
        let host_note = |h: Host| h.note((h.command)(COMMANDS[ci].id)).map(|n| (h, n));
        match o.host.filter(|_| mod_command.is_none()).and_then(host_note) {
            Some((h, n)) => {
                let tag = match (h.command)(COMMANDS[ci].id) {
                    Support::NotApplicable(_) => "n/a",
                    _ => "not yet",
                };
                ui.text(&format!("{name} ({tag})"), &name_st.color(unbound_c).align(HAlign::Left, VAlign::Center), nr);
                let ts = tip_style(ui, &Value::Null);
                let _ = ui.tooltip(crate::ui::id(&["options/keys/tip", &wid]), wr, &n, &ts);
            }
            None => {
                let st = name_st.align(HAlign::Left, VAlign::Center);
                if let Some((c, _)) = mod_command {
                    let clipped = draw_mod_label(ui, &name, st, nr);
                    let ts = tip_style(ui, &Value::Null);
                    let help = if clipped { format!("{name}\n{}", c.help) } else { c.help.clone() };
                    mod_tooltip(ui, crate::ui::id(&["options/keys/tip", &wid]), nr, help.trim_end(), &ts);
                } else {
                    ui.text(&name, &st, nr);
                }
            }
        }
        let all_unbound = mod_command.is_none() && o.edit.unbound(ci);
        for slot in 0..2 {
            let cr = Rect::new(view.x + ui.px(cells[slot].x), y, ui.px(cells[slot].w), item_hh);
            let kid = crate::ui::id(&["options/keys/cell", &wid, if slot == 0 { "1" } else { "2" }]);
            let resp = ui.interact(kid, cr, !o.capture);
            if resp.clicked {
                o.start_capture(ci, slot);
                o.sound_keys.push("startBindingKeySound");
            }
            // right click (not capturing): clear, see [`right_click`]
            let is_sel = o.selected == Some((ci, slot));
            let b = o.edit.get(ci, slot);
            let mod_slot = mod_command.map(|(_, slots)| slots[slot]);
            let taken_by = match mod_slot {
                Some(s) => s.waits_for.map(|holder| match holder {
                    Holder::Mod(i) => mod_command_name(&mod_commands[i]),
                    Holder::Game(input) => game.iter().find(|(i, _)| *i == input).map_or_else(String::new, |(_, n)| ui.assets.strings.get(n).unwrap_or(n).clone()),
                }),
                None => b.and_then(|b| mod_slots.iter().position(|pair| pair.iter().any(|s| s.covers == Some(b)))).map(|i| mod_command_name(&mod_commands[i])),
            };
            let c = if is_sel {
                selected_c
            } else if all_unbound || taken_by.is_some() {
                allunbound_c
            } else if mod_slot.map_or(b.is_some(), |s| s.key.is_some()) {
                bound_c
            } else {
                unbound_c
            };
            if is_sel && o.capture && !blink_visible {
                continue;
            }
            let t = match mod_slot.and_then(|s| s.key) {
                Some(combo) => combo.label(&|k| ui.assets.strings.get(k).cloned()),
                None => key_name(ui, b),
            };
            let st = key_st.color(c).align(HAlign::Left, VAlign::Center);
            let x = cr.x + ui.px(key_text_x[slot]);
            let clipped = if mod_slot.is_some() {
                let left = x.max(cr.x);
                draw_mod_label(ui, &t, st, Rect::new(left, y, (cr.right() - left).max(0.), item_hh))
            } else {
                ui.text(&t, &st, Rect::new(x, y, cr.w, item_hh));
                false
            };
            if !o.capture && (clipped || taken_by.is_some()) {
                // Keep calling tooltip on leave so it clears the hover delay.
                let hovered = cr.contains(ui.input.cursor);
                let mut tip = if clipped { t } else { String::new() };
                if hovered && let Some(name) = taken_by {
                    let key = "D2RClientModKeyTaken";
                    let base = ui.assets.strings.get(key).map(String::as_str);
                    let template = crate::assets::resolve_localized(key, "enUS", base);
                    if !tip.is_empty() { tip.push('\n'); }
                    tip.push_str(&taken_key_text(template.as_deref(), &name));
                }
                let ts = tip_style(ui, &Value::Null);
                mod_tooltip(ui, crate::ui::id(&["options/keys/taken", &wid, if slot == 0 { "1" } else { "2" }]), cr, &tip, &ts);
            }
        }
    }
    ui.pop_clip();
}

fn mod_command_name(c: &ModCommand) -> String {
    format!("{}: {}", c.mod_name, c.title)
}

/// Right click on a key cell (not capturing): clears that binding. Called by the overlay with the
/// cursor position of a right press.
pub fn right_click(ui_scale: f32, w: f32, o: &mut Options, cursor: [f32; 2], off: f32, assets: &crate::assets::Assets) -> bool {
    if page_in(assets, o.panel, o.tab) != Page::KeyBindings || o.capture {
        return false;
    }
    let r = rect_of(Some(&assets.var("OptionsPanelRect")));
    let panel = [w * 0.5 + r.x * ui_scale, r.y * ui_scale];
    let lr = rect_of(assets.fields(KEYS, "BindingsList").get("rect"));
    let view = Rect::new(panel[0] + lr.x * ui_scale, panel[1] + lr.y * ui_scale, lr.w * ui_scale, lr.h * ui_scale);
    if !view.contains(cursor) {
        return false;
    }
    let item_h = rect_of(assets.fields(KEYS, "Template").get("rect")).h.max(1.) * ui_scale;
    let ri = ((cursor[1] - view.y + off) / item_h).floor();
    let rows = o.key_rows();
    if ri < 0. || ri as usize >= rows.len() {
        return false;
    }
    let ci = match rows[ri as usize] {
        KeyRow::Cmd(ci) => ci,
        KeyRow::Mod(i) => COMMANDS.len() + i,
        _ => return false,
    };
    for slot in 0..2 {
        let c = rect_of(assets.fields(KEYS, if slot == 0 { "PrimaryKeyButton" } else { "SecondaryKeyButton" }).get("rect"));
        let x0 = view.x + c.x * ui_scale;
        if cursor[0] >= x0 && cursor[0] < x0 + c.w * ui_scale {
            o.clear_key(ci, slot);
            return true;
        }
    }
    false
}

/// Scroll offset of the key list (pixels), for [`right_click`].
pub fn keys_scroll(st: &crate::ui::UiState) -> f32 {
    *st.scroll.get(&crate::ui::id(&["options/keys/scroll"])).unwrap_or(&0.)
}

pub fn draw(ui: &mut Ui, o: &mut Options, _keys: &[usize]) -> Action {
    // Only the checkbox controls preview. Key presses leave it unchanged.
    o.keep.clear();
    // Use the KeyBindingPanel's sound names (`startBindingKeySound`, `changeBindingSound`, ...).
    let panel = ui.assets.fields(KEYS, "KeyBindingMenu");
    for k in std::mem::take(&mut o.sound_keys) {
        if let Some(s) = panel.get(k).and_then(Value::as_str) {
            ui.sounds.push(s.to_string());
        }
    }
    let a = frame(ui, o);
    match page_in(ui.assets, o.panel, o.tab) {
        _ if o.restricted() => recording_page(ui, o, SOUND),
        Page::OnlineGame => recording_page(ui, o, ONLINE),
        Page::Sound => recording_page(ui, o, SOUND),
        Page::Video => recording_page(ui, o, VIDEO),
        Page::Gameplay => recording_page(ui, o, GAMEPLAY),
        Page::Viewer => recording_page(ui, o, VIEWER),
        Page::KeyBindings => controls(ui, o),
        Page::About => about_page(ui, o),
        _ => {}
    }
    if o.seeing() {
        crate::draw::see_through(&mut ui.list, o.bg_quad, &o.keep, SEE_ALPHA);
        if ui.st.open_dropdown.is_none() {
            ui.top.quads.clear(); // no tooltips over the preview
        }
    }
    a
}

/// Lists every sprite sheet referenced by the options window frame, controls, and VRAM bar
/// so the host can prefetch them off the main thread (`Assets::prefetch_sheets`).
pub fn sheet_files(assets: &crate::assets::Assets) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: Option<&str>| {
        if let Some(name) = s.filter(|n| !n.is_empty()) {
            out.push(name.to_string());
        }
    };
    let panel = SETTINGS;
    let lay = assets.layout(panel);
    if let Some(win) = jsonc::find(&lay, "Background") {
        for ch in win.get("children").and_then(Value::as_array).into_iter().flatten() {
            let f = assets.profile.resolve(ch.get("fields").unwrap_or(&Value::Null));
            push(f.get("filename").and_then(Value::as_str));
        }
    }
    push(assets.fields(panel, "SettingsBackground").get("filename").and_then(Value::as_str));
    push(Some(
        assets
            .fields(panel, "OptionsTabs")
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or("Controller/Panel/Stash/V2/StashTabs"),
    ));
    push(Some("PANEL\\closebtn_4x"));
    push(Some("FrontEnd\\HD\\Final\\FrontEnd_ButtonMed"));
    push(Some("PauseMenu\\HorizontalIndicator"));
    push(Some("PauseMenu\\VerticalIndicator"));
    push(Some("PauseMenu\\Divider"));
    push(Some("FrontEnd\\HD\\Final\\FrontEnd_ScrollUpBtn"));
    push(Some("FrontEnd\\HD\\Final\\FrontEnd_ScrollDownBtn"));
    push(Some("Lobby\\CreateGame\\CreateGame_AdvancedCheckbox"));
    for var in [
        "SettingsSliderBackground",
        "SettingsSliderLeftButtonFields",
        "SettingsSliderRightButtonFields",
    ] {
        push(assets.var(var).get("filename").and_then(Value::as_str));
    }
    let video = assets.layout(GAME_VIDEO);
    for widget in ["VRAMUsageImage", "VRAMUsageRectangle"] {
        if let Some(f) = jsonc::fields(&video, &assets.profile, widget) {
            push(f.get("filename").and_then(Value::as_str));
        }
    }
    out.retain(|f| !f.is_empty());
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mod_tips_preserve_lines_and_split_long_names() {
        // Character budgets exercise the splitting rules independently of installed fonts.
        let fit = |s: &str, rows| fit_mod_tip(s, rows, |line| line.chars().count() <= 5);
        assert_eq!(fit("A  B\n\nC", 3), "A  B\n\nC");
        assert_eq!(fit("one two", 2), "one\ntwo");
        assert_eq!(fit("hello world", 2), "hello\nworld");
        assert_eq!(fit("???????", 2), "?????\n??");
        assert_eq!(fit("Owner\nabcdefg", 2), "Owner\nab...");
        assert_eq!(fit("Owner", 0), "");
        assert_eq!(fit_mod_tip("W", 1, |_| false), "");
    }

    #[test]
    #[ignore = "installed tooltip style and fonts"]
    fn installed_mod_tips_keep_the_heading_and_help_on_screen() {
        use crate::assets::{Assets, GameReader};
        use crate::draw::Tex;
        use crate::ui::{Input as FrameInput, UiState};
        let mut assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        for large in [false, true] {
            assets.set_large_font(large);
            assert_eq!(assets.large_font(), large);
            let mut fonts = crate::text::Fonts::new(&assets).unwrap();
            for (w, h) in [(1280, 720), (1920, 1080), (3840, 2160)] {
                let input = FrameInput { cursor: [w as f32 / 2., h as f32 / 2.], ..Default::default() };
                let mut state = UiState::default();
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h);
                let ts = tip_style(&ui, &Value::Null);
                let area = Rect::new(0., 0., ui.w, ui.h);
                let id = crate::ui::id(&["controls/mod-tip"]);
                let heading = "Owner";
                let body = "W".repeat(1_000);
                assert!(ui.text_width(&body, &ts.font) > ui.w);
                let text = format!("{heading}\n{body}");
                // Control: an unwrapped line pushes the original background past the right edge.
                ui.tooltip(id, area, &text, &ts);
                assert!(ui.top.quads.iter().any(|q| q.dst[0] + q.dst[2] > ui.w));
                ui.top.quads.clear();
                mod_tooltip(&mut ui, id, area, &text, &ts);
                let bg = ui.top.quads.iter().find(|q| matches!(q.tex, Tex::White)).unwrap().dst;
                assert!(bg[0] >= 0. && bg[1] >= 0. && bg[0] + bg[2] <= ui.w && bg[1] + bg[3] <= ui.h);
                let start = bg[1] + ui.px(ts.padding[1]);
                let line = ui.line_h(&ts.font);
                let mut seen = [false; 2];
                for q in &ui.top.quads {
                    if matches!(q.tex, Tex::Glyphs) {
                        let [x, y, width, height] = q.dst;
                        assert!(x >= 0. && y >= 0. && x + width <= ui.w && y + height <= ui.h);
                        seen[(y + height * 0.5 >= start + line) as usize] = true;
                    }
                }
                assert_eq!(seen, [true, true], "missing heading or help at {w}x{h}, large={large}");
            }
        }
    }

    #[test]
    fn conflict_format_keeps_the_owner_literal() {
        for template in [None, Some(""), Some("D2RClientModKeyTaken"), Some("%d"), Some("%s %s")] {
            assert_eq!(taken_key_text(template, "A%s"), "This key is used by A%s.");
        }
        assert_eq!(taken_key_text(Some("Bound to %s"), "A%s"), "Bound to A%s");
    }

    #[test]
    #[ignore = "installed controls layouts and fonts"]
    fn installed_mod_chords_use_the_available_column_width() {
        use crate::assets::{Assets, GameReader};
        use crate::ui::{Input as FrameInput, UiState};
        let mut assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let combo = Combo::parse("Ctrl+Shift+Alt+Mouse4").unwrap();
        let text = combo.label(&|k| assets.strings.get(k).cloned());
        for large in [false, true] {
            assets.set_large_font(large);
            assert_eq!(assets.large_font(), large);
            let mut fonts = crate::text::Fonts::new(&assets).unwrap();
            let input = FrameInput::default();
            let mut state = UiState::default();
            for (w, h) in [(1280, 720), (1920, 1080), (3840, 2160)] {
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h);
                let st = style::style_of(assets.fields(KEYS, "PrimaryKeyName").get("style").unwrap_or(&Value::Null));
                for (button, label) in [("PrimaryKeyButton", "PrimaryKeyName"), ("SecondaryKeyButton", "SecondaryKeyName")] {
                    let cell = rect_of(assets.fields(KEYS, button).get("rect"));
                    let inset = rect_of(assets.fields(KEYS, label).get("rect")).x.max(0.);
                    let width = ui.px(cell.w - inset);
                    assert!(width > 0. && ui.text_width(&text, &st) > 0.);
                    let area = Rect::new(0., 0., width, ui.px(cell.h));
                    ui.push_clip(area);
                    let parent = ui.list.clip();
                    let fit = mod_label_style(&ui, &text, st, width);
                    assert_eq!(draw_mod_label(&mut ui, &text, st, area), ui.text_width(&text, &fit) > width);
                    let long = text.repeat(16);
                    assert!(mod_label_style(&ui, &long, st, width).size < st.size);
                    assert!(draw_mod_label(&mut ui, &long, st, area));
                    assert_eq!(ui.list.clip(), parent);
                    ui.pop_clip();
                    assert_eq!(mod_label_style(&ui, "F1", st, ui.text_width("F1", &st)).size, st.size);
                }
            }
        }
    }

    fn mem_options() -> (Options, store::Shared) {
        let o = Options::in_memory();
        let s = o.store.clone();
        (o, s)
    }

    #[test]
    #[ignore = "installed Controls layout and fonts"]
    fn installed_controls_keep_long_mod_glyphs_inside_their_columns() {
        use crate::assets::{Assets, GameReader};
        use crate::draw::Tex;
        use crate::ui::{Input as FrameInput, UiState};

        assert!(!d2_mod::has_global_hooks());
        let mut assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let mut leaks = Vec::new();
        for large in [false, true] {
            assets.set_large_font(large);
            assert_eq!(assets.large_font(), large);
            let mut fonts = crate::text::Fonts::new(&assets).unwrap();
            for (w, h) in [(1280, 720), (1920, 1080), (3840, 2160)] {
                let input = FrameInput::default();
                let mut state = UiState::default();
                let ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h);
                let rect = |name| rect_of(assets.fields(KEYS, name).get("rect"));
                let list = rect("BindingsList");
                let x = panel_rect(&ui).x + ui.px(list.x);
                let right = x + ui.px(list.w);
                let name_x = x + ui.px(rect("BindingNameWrapper").x) + ui.px(rect("BindingName").x);
                let name = (name_x, name_x + ui.px(rect("BindingName").w));
                let cell = |button, label| {
                    let r = rect(button);
                    let left = x + ui.px(r.x);
                    (left + ui.px(rect(label).x).max(0.), left + ui.px(r.w))
                };
                let primary = cell("PrimaryKeyButton", "PrimaryKeyName");
                let secondary = cell("SecondaryKeyButton", "SecondaryKeyName");
                assert!(name.1 < right && primary.1 < right, "list clip alone must allow a leak");
                // Stress input only. Derive its length from the installed faces at this scale.
                let mut long = String::from("W");
                for field in ["BindingNameTitle", "BindingName", "PrimaryKeyName"] {
                    let st = style::style_of(assets.fields(KEYS, field).get("style").unwrap_or(&Value::Null));
                    assert!(ui.text_width("W", &st) > 0.);
                    while ui.text_width(&long, &st) <= ui.px(list.w) {
                        let before = ui.text_width(&long, &st);
                        long = long.repeat(2);
                        assert!(ui.text_width(&long, &st) > before);
                    }
                }
                drop(ui);

                // Keep all other rows identical. The last two rows emit no glyphs in the
                // baseline and only the selected label in each probe.
                assets.strings.insert("KeyNone".into(), String::new());
                assets.strings.insert("KeyControl".into(), long.clone());
                let mut baseline = Vec::new();
                for (probe, (left, edge)) in [
                    ("blank", name), ("heading", name), ("title", name),
                    ("primary", primary), ("secondary", secondary),
                ] {
                    let (mut o, _) = mem_options();
                    o.mod_revision = mod_keys::revision();
                    o.mod_commands = std::sync::Arc::new(vec![ModCommand {
                        mod_id: "layout".into(), id: "probe".into(),
                        mod_name: if probe == "heading" { long.clone() } else { String::new() },
                        title: if probe == "title" { long.clone() } else { String::new() },
                        help: String::new(), default: None, on_item: false,
                    }]);
                    o.begin_edit();
                    if matches!(probe, "primary" | "secondary") {
                        let slot = if probe == "primary" { 0 } else { 1 };
                        let combo = Combo::parse("Ctrl+F9").unwrap();
                        o.mod_edit.assign(&o.mod_commands, 0, slot, combo, &[]);
                        assert_eq!(o.mod_edit.resolve(&o.mod_commands, &[])[0][slot].key, Some(combo));
                    }
                    let mut state = UiState::default();
                    state.scroll.insert(crate::ui::id(&["options/keys/scroll"]), f32::MAX);
                    let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h);
                    assert!(key_name(&ui, None).is_empty());
                    controls(&mut ui, &mut o);
                    let glyphs: Vec<_> = ui.list.quads.iter()
                        .filter(|q| matches!(q.tex, Tex::Glyphs)).map(|q| q.dst).collect();
                    if probe == "blank" {
                        assert!(!glyphs.is_empty());
                        baseline = glyphs;
                        continue;
                    }
                    assert!(glyphs.starts_with(&baseline), "unrelated geometry changed");
                    let added = &glyphs[baseline.len()..];
                    assert!(!added.is_empty() && left < edge, "missing {probe} at {w}x{h} large={large}");
                    let min = added.iter().map(|q| q[0]).fold(f32::INFINITY, f32::min);
                    let max = added.iter().map(|q| q[0] + q[2]).fold(f32::NEG_INFINITY, f32::max);
                    eprintln!("{probe} {w}x{h} large={large} glyphs={min}..{max} column={left}..{edge}");
                    if min < left || max > edge {
                        leaks.push((probe, w, h, large, min, max, left, edge));
                    }
                }
            }
        }
        assert!(leaks.is_empty(), "mod glyphs escaped their columns: {leaks:?}");
    }

    #[test]
    fn npc_speech_options_apply_discard_and_defaults_are_scoped() {
        let (mut options, store) = mem_options();
        options.restrict_to_npc_speech();
        let id = store::audio::ids::NPC_SPEECH;
        options.begin_edit();
        store.write().unwrap().set(id, Value::from("audio_only"));
        options.apply();
        assert!(!options.dirty());
        assert!(options.last_error.is_none());
        assert!(store.read().unwrap().read_doc(bindings::DOC).unwrap().is_none());
        store.write().unwrap().set(id, Value::from("text_only"));
        options.discard();
        assert_eq!(store.read().unwrap().get(id), Value::from("audio_only"));
        options.defaults(Page::Sound);
        assert_eq!(store.read().unwrap().get(id), Value::from("audio_and_text"));
        options.reload();
        assert_eq!(store.read().unwrap().get(id), Value::from("audio_only"));
    }

    #[test]
    fn controls_persist_extended_skill_remaps_and_restore_the_saved_labels() {
        let path = std::env::temp_dir().join(format!("d2res-ui5-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let open = || {
            let backend = store::file::FileBackend::new(&path);
            let shared = std::sync::Arc::new(std::sync::RwLock::new(store::Store::load(Box::new(backend), |_| None)));
            Options::new(shared)
        };
        let cmd = |id| bindings::COMMANDS.iter().position(|c| c.id == id).unwrap();
        let rows = bindings::key_rows();
        {
            d2r_assets::gamefiles::require();
            let reader = crate::assets::GameReader::new().expect("the installed game files");
            let assets = crate::assets::Assets::load(Box::new(reader)).unwrap();
            for n in 9..=16 {
                let label = format!("CfgSkill{n}");
                assert!(assets.strings.get(&label).is_some(), "installed Controls string {label}");
            }
        }
        let (nine, sixteen) = (cmd("skill9"), cmd("skill16"));
        assert!(rows.contains(&bindings::KeyRow::Cmd(nine)));
        assert!(rows.contains(&bindings::KeyRow::Cmd(sixteen)));

        let mut options = open();
        assert!(options.bindings().unbound(nine) && options.bindings().unbound(sixteen));
        options.start_capture(nine, 1);
        options.capture_key(Input::Mouse(5));
        options.start_capture(sixteen, 0);
        options.capture_key(Input::Key(0x10));
        options.capture_key(Input::Key(0x55));
        assert!(options.bindings().unbound(nine) && options.bindings().unbound(sixteen));
        options.apply();
        assert!(options.last_error.is_none());
        let disk = std::fs::read_to_string(path.join(bindings::DOC)).unwrap();
        assert_eq!(Bindings::from_text(&disk), *options.bindings());

        options.start_capture(sixteen, 0);
        options.capture_key(Input::Key(0x59));
        options.discard();
        let options = open();
        let labels = options.bindings().skill_key_labels(|key| match key {
            "Key5Button" => Some("Mouse 5".into()),
            "KeyShift" => Some("Shift".into()),
            _ => None,
        });
        assert_eq!(labels[8].as_deref(), Some("MOUSE 5"));
        assert_eq!(labels[15].as_deref(), Some("SHIFT + U"));

        let mut input = bindings::Phys::default();
        input.keys[0x10] = true;
        input.keys[0x55] = true;
        input.pressed = vec![0x55];
        input.mouse_held[5] = true;
        input.mouse_pressed = vec![5];
        let result = options.bindings().remap_gameplay(&input, false);
        let slots: Vec<_> = result.pressed.into_iter().filter_map(bindings::extended_skill_slot).collect();
        assert_eq!(slots, [9, 16]);
        assert!(result.keys[0x88] && result.keys[0x8f] && result.mouse_pressed.is_empty());
        assert!(options.bindings().claims_mouse(5));
        assert!(!options.bindings().claims_mouse(1) && !options.bindings().claims_mouse(2));

        for entry in std::fs::read_dir(&path).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        std::fs::remove_dir(path).unwrap();
    }

    #[test]
    fn store_edit_cycle_apply_discard_reload() {
        let (mut o, s) = mem_options();
        assert_eq!((o.volume(ids::SOUND), o.volume(ids::MUSIC)), (100, 100));
        o.begin_edit();
        s.write().unwrap().set(ids::SOUND, Value::from(24));
        assert!(o.dirty());
        // live: every reader of the store sees the edit before Apply
        assert_eq!(s.read().unwrap().get_i64(ids::SOUND), 24);
        o.discard();
        assert_eq!(o.volume(ids::SOUND), 100);
        assert!(!o.dirty());
        s.write().unwrap().set(ids::SOUND, Value::from(24));
        s.write().unwrap().set(ids::MUSIC, Value::from(42));
        o.start_capture(0, 1);
        assert!(o.capturing());
        o.capture_key(Input::Mouse(4));
        assert!(!o.capturing());
        assert_eq!(o.edit.get(0, 1), Some(Input::Mouse(4)));
        // the viewer keeps the applied table until Apply
        assert_eq!(o.bindings().get(0, 1), None);
        o.apply();
        assert!(o.last_error.is_none());
        assert!(!o.dirty());
        assert_eq!(o.bindings().get(0, 1), Some(Input::Mouse(4)));
        // both documents are in the storage now; a second window over the same store reads them
        let o2 = Options::new(s.clone());
        assert_eq!(o2.volume(ids::SOUND), 24);
        assert_eq!(o2.bindings().get(0, 1), Some(Input::Mouse(4)));
        // Reload Config: the documents into RAM again (here unchanged), RAM edits since Apply dropped
        s.write().unwrap().set(ids::MUSIC, Value::from(7));
        o.reload();
        assert!(o.last_error.is_none(), "{:?}", o.last_error);
        assert_eq!(o.volume(ids::MUSIC), 42);
        // Default on the Audio page
        o.defaults(Page::Sound);
        assert_eq!((o.volume(ids::SOUND), o.volume(ids::MUSIC)), (100, 100));
        // Esc cancels a capture
        let mut o3 = Options::in_memory();
        o3.start_capture(2, 0);
        o3.capture_key(Input::Key(0x1B));
        assert_eq!(o3.edit.get(2, 0), Bindings::default().get(2, 0));
    }

    /// The see-through preview: hidden darkening, kept ranges at full opacity, the rest at SEE_ALPHA; the change
    /// hold and the toggle.
    #[test]
    fn see_through_keeps_the_changed_row() {
        use crate::draw::{see_through, DrawList};
        let mut l = DrawList::new();
        for _ in 0..5 {
            l.rect(Rect::new(0., 0., 10., 10.), [1., 1., 1., 0.8]);
        }
        see_through(&mut l, Some(0), &[(2, 4)], SEE_ALPHA);
        let a: Vec<f32> = l.quads.iter().map(|q| q.tint[3]).collect();
        assert_eq!(a.len(), 4, "the darkening quad is dropped");
        assert!((a[0] - 0.08).abs() < 1e-6 && (a[3] - 0.08).abs() < 1e-6);
        assert_eq!((a[1], a[2]), (0.8, 0.8));
        let mut o = Options::in_memory();
        // Changing a value cannot enable preview.
        assert!(!o.seeing());
        o.see = Some(("v/3".into(), 10.));
        assert!(!o.seeing(), "a value change alone never enters the preview");
        o.preview = true;
        assert!(o.seeing());
    }

    /// Host policy binds Shift followed by a key as a chord and Shift released alone as Shift.
    #[test]
    fn capture_takes_shift_chords() {
        let ci = |id: &str| COMMANDS.iter().position(|c| c.id == id).unwrap();
        let mut o = Options::in_memory();
        o.start_capture(ci("automap_layout"), 1);
        o.capture_key(Input::Key(0x10));
        assert!(o.capturing(), "Shift waits for the next key");
        o.capture_shift_held(true);
        o.capture_key(Input::Key(0x4A));
        assert_eq!(o.edit.get(ci("automap_layout"), 1), Some(Input::ShiftKey(0x4A)));
        // Shift tapped alone: Shift
        o.start_capture(ci("fly_fast"), 1);
        o.capture_key(Input::Key(0xA0));
        o.capture_shift_held(true);
        assert!(o.capturing());
        o.capture_shift_held(false);
        assert!(!o.capturing());
        assert_eq!(o.edit.get(ci("fly_fast"), 1), Some(Input::Key(0x10)));
        // a mouse button after Shift binds plainly; Esc after Shift cancels
        o.start_capture(ci("record"), 1);
        o.capture_key(Input::Key(0x10));
        o.capture_key(Input::Mouse(4));
        assert_eq!(o.edit.get(ci("record"), 1), Some(Input::Mouse(4)));
        o.start_capture(ci("hud"), 1);
        o.capture_key(Input::Key(0x10));
        o.capture_key(Input::Key(0x1B));
        assert_eq!(o.edit.get(ci("hud"), 1), None);
    }

    #[test]
    fn a_mods_key_is_edited_like_the_games_and_conflicts_go_both_ways() {
        let command = |id: &str, key: &str| ModCommand {
            mod_id: "m".into(), mod_name: "M".into(), id: id.into(), title: id.into(), help: String::new(), default: Combo::parse(key), on_item: id == "edit",
        };
        let (mut o, store) = mem_options();
        o.mod_commands = std::sync::Arc::new(vec![command("open", "Ctrl+Shift+E"), command("map", "M")]);
        o.mod_revision = mod_keys::revision();
        o.begin_edit();
        let (open, map) = (COMMANDS.len(), COMMANDS.len() + 1);
        let automap = COMMANDS.iter().position(|c| c.id == "automap").unwrap();
        assert_eq!(o.key_rows().iter().rev().take(4).collect::<Vec<_>>(), [&KeyRow::Mod(1), &KeyRow::Mod(0), &KeyRow::ModName(0), &KeyRow::Spacer]);
        let works = |o: &mut Options| o.mod_keys().1.iter().map(|p| p.iter().any(Slot::works)).collect::<Vec<_>>();
        assert_eq!(works(&mut o), [true, false], "M opens the automap");
        o.capture_modifiers(true, false, false);
        o.start_capture(open, 1);
        o.capture_key(Input::Key(0x11));
        assert!(o.capturing());
        o.capture_key(Input::Key(0x78));
        assert!(!o.capturing() && o.dirty());
        assert_eq!(o.mod_edit.resolve(&o.mod_commands, &[])[0][1].key, Combo::parse("Ctrl+F9"));
        o.discard();
        assert!(!o.dirty());
        o.capture_modifiers(false, false, false);
        o.start_capture(map, 0);
        o.capture_key(Input::Key(0x4D));
        o.apply();
        assert_eq!((works(&mut o), o.bindings().get(automap, 0)), (vec![true, true], Some(Input::Key(0x4D))));
        let text = store.write().unwrap().held_doc(mod_keys::DOC).unwrap().unwrap();
        assert!(text.contains("over_game"), "{text}");
        o.reload();
        assert_eq!(works(&mut o), [true, true]);
        o.start_capture(automap, 0);
        o.capture_key(Input::Key(0x4D));
        o.apply();
        assert_eq!(works(&mut o), [true, false]);
        o.clear_key(open, 0);
        o.apply();
        assert_eq!(works(&mut o), [false, false]);
        o.defaults(Page::KeyBindings);
        o.apply();
        assert_eq!(works(&mut o), [true, false]);
        for refused in [Input::Key(0x1B), Input::Mouse(1), Input::Mouse(2), Input::WheelUp] {
            o.start_capture(open, 0);
            o.capture_key(refused);
            assert!(!o.capturing() && !o.dirty(), "{refused:?}");
        }
        o.mod_commands = std::sync::Arc::new(vec![command("edit", "Mouse2")]);
        o.capture_modifiers(true, false, false);
        o.start_capture(open, 0);
        o.capture_key(Input::Mouse(2));
        assert_eq!(o.mod_edit.resolve(&o.mod_commands, &[])[0][0].key, Combo::parse("Ctrl+Mouse2"));
    }

    /// Two windows over one store (the realm lobby's, which lives across games, and a game's). A binding
    /// applied in the game shows in the lobby window when it opens again, and the lobby's Apply of another option
    /// keeps it in the bindings document instead of writing back the copy the lobby read at its start. Audio, video
    /// and chat options of the game survive the same Apply (one store, tip). The lobby's own rebinding reaches a
    /// game window opened afterwards and to the game window when it opens again, where Discard returns to it.
    #[test]
    fn a_second_window_applies_over_the_bindings_another_window_applied() {
        use store::gameplay::ids::CHAT_FONT_SIZE;
        use store::video::ids::VSYNC;
        use store::Backend as _;
        #[derive(Clone, Default)]
        struct Disk(std::sync::Arc<std::sync::Mutex<store::MemBackend>>);
        impl store::Backend for Disk {
            fn read(&self, name: &str) -> Result<Option<String>, String> {
                self.0.lock().unwrap().read(name)
            }
            fn write(&mut self, name: &str, text: &str) -> Result<(), String> {
                self.0.lock().unwrap().write(name, text)
            }
            fn describe(&self) -> String {
                "test disk".into()
            }
        }
        let disk = Disk::default();
        let on_disk = |d: &Disk| d.0.lock().unwrap().docs.get(bindings::DOC).map(|t| Bindings::from_text(t));
        let shared: Shared = std::sync::Arc::new(std::sync::RwLock::new(store::Store::load(Box::new(disk.clone()), |_| None)));
        let ci = |id: &str| COMMANDS.iter().position(|c| c.id == id).unwrap();
        let (automap, hud) = (ci("automap"), ci("hud"));
        let (f9, mouse4) = (Input::Key(0x78), Input::Mouse(4));

        let mut lobby = Options::new(shared.clone());
        let mut game = Options::new(shared.clone());
        game.begin_edit();
        game.start_capture(automap, 1);
        game.capture_key(f9);
        let vsync = !shared.read().unwrap().get_bool(VSYNC);
        {
            let mut s = shared.write().unwrap();
            s.set(ids::SOUND, Value::from(37));
            s.set(VSYNC, vsync.into());
        }
        game.apply();
        assert!(game.last_error.is_none());
        assert_eq!(on_disk(&disk).unwrap().get(automap, 1), Some(f9));

        lobby.begin_edit();
        assert_eq!(lobby.bindings().get(automap, 1), Some(f9), "the lobby window shows the game's binding");
        assert_eq!(lobby.edit.get(automap, 1), Some(f9));
        assert!(!lobby.dirty());
        shared.write().unwrap().set(CHAT_FONT_SIZE, Value::from(3));
        lobby.apply();
        assert!(lobby.last_error.is_none());
        let saved = on_disk(&disk).expect("the bindings document");
        assert_eq!(saved.get(automap, 1), Some(f9), "the lobby Apply keeps the game's binding");
        let reread = store::Store::load(Box::new(disk.clone()), |_| None);
        assert_eq!((reread.get_i64(ids::SOUND), reread.get_bool(VSYNC), reread.get_i64(CHAT_FONT_SIZE)), (37, vsync, 3));

        // the lobby rebinds: a later game window reads it; a lobby Discard returns to the applied binding
        lobby.begin_edit();
        lobby.start_capture(hud, 1);
        lobby.capture_key(mouse4);
        lobby.apply();
        let next = Options::new(shared.clone());
        assert_eq!((next.bindings().get(automap, 1), next.bindings().get(hud, 1)), (Some(f9), Some(mouse4)));
        game.begin_edit();
        assert_eq!(game.edit.get(hud, 1), Some(mouse4), "an open-again game window shows the lobby's binding");
        game.start_capture(hud, 1);
        game.capture_key(Input::Key(0x79));
        game.discard();
        assert_eq!(game.edit.get(hud, 1), Some(mouse4));
        assert_eq!(on_disk(&disk).unwrap().get(hud, 1), Some(mouse4));
    }

    #[test]
    fn apply_retries_only_the_failed_mod_binding_document_while_it_is_current() {
        use std::sync::{Arc, Mutex, RwLock};
        use store::Backend as _;

        #[derive(Clone, Default)]
        struct Disk(Arc<Mutex<(store::MemBackend, usize)>>);
        impl store::Backend for Disk {
            fn read(&self, name: &str) -> Result<Option<String>, String> {
                self.0.lock().unwrap().0.read(name)
            }
            fn write(&mut self, name: &str, text: &str) -> Result<(), String> {
                let mut disk = self.0.lock().unwrap();
                if name == mod_keys::DOC {
                    disk.1 += 1;
                    if disk.1 == 1 {
                        return Err("mod keys refused".into());
                    }
                }
                disk.0.write(name, text)
            }
            fn describe(&self) -> String {
                "test disk".into()
            }
        }

        for superseded in [false, true] {
            let disk = Disk::default();
            let open = || Arc::new(RwLock::new(store::Store::load(Box::new(disk.clone()), |_| None)));
            let shared = open();
            let commands = Arc::new(vec![ModCommand {
                mod_id: "m".into(), mod_name: "M".into(), id: "edit".into(), title: "Edit".into(),
                help: String::new(), default: Combo::parse("Mouse2"), on_item: true,
            }]);
            let window = |store| {
                let mut o = Options::new(store);
                o.mod_commands = commands.clone();
                o.mod_revision = mod_keys::revision();
                o.begin_edit();
                o
            };
            let mut game = window(shared.clone());
            game.start_capture(COMMANDS.len(), 0);
            game.capture_modifiers(true, false, false);
            game.capture_key(Input::Mouse(2));
            game.apply();
            assert_eq!(game.last_error.as_deref(), Some("mod keys refused"));
            assert!(disk.read(mod_keys::DOC).unwrap().is_none());
            let mut lobby = window(shared);
            assert_eq!(lobby.mod_keys().1[0][0].key, Combo::parse("Ctrl+Mouse2"));
            if superseded {
                lobby.clear_key(COMMANDS.len(), 0);
                lobby.apply();
                assert!(lobby.last_error.is_none());
            }
            let enabled = game.can_apply();
            game.apply();
            assert!(game.last_error.is_none());
            assert_eq!(disk.0.lock().unwrap().1, 2, "one failed write and one successful write");
            let expected = if superseded { None } else { Combo::parse("Ctrl+Mouse2") };
            assert_eq!(window(open()).mod_keys().1[0][0].key, expected);
            assert!(enabled && !game.can_apply());
            game.apply();
            assert_eq!(disk.0.lock().unwrap().1, 2, "no further mod write");
        }
    }

    /// An Apply whose bindings write fails keeps the new bindings in RAM for every window over the store,
    /// like the options values; Reload Config reads the storage again.
    #[test]
    fn a_failed_bindings_write_is_kept_in_ram_for_the_other_window() {
        let backend = store::MemBackend { refuse: true, ..Default::default() };
        let shared: Shared = std::sync::Arc::new(std::sync::RwLock::new(store::Store::load(Box::new(backend), |_| None)));
        let mut game = Options::new(shared.clone());
        let mut lobby = Options::new(shared.clone());
        game.start_capture(0, 1);
        game.capture_key(Input::Mouse(5));
        game.apply();
        assert!(game.last_error.is_some(), "the refused write shows one line");
        lobby.begin_edit();
        assert_eq!(lobby.edit.get(0, 1), Some(Input::Mouse(5)));
        lobby.reload();
        assert_eq!(lobby.bindings().get(0, 1), Bindings::default().get(0, 1), "Reload Config reads the storage");
        game.begin_edit();
        assert_eq!(game.edit.get(0, 1), Bindings::default().get(0, 1));
    }

    #[test]
    fn reload_with_a_broken_document_keeps_ram_and_shows_one_line() {
        let (mut o, s) = mem_options();
        s.write().unwrap().set(ids::SOUND, Value::from(30));
        o.apply();
        s.write().unwrap().write_doc(store::DOC, "{ broken").unwrap();
        o.reload();
        let e = o.last_error.clone().expect("one line");
        assert!(!e.contains('\n'), "{e}");
        assert_eq!(o.volume(ids::SOUND), 30);
    }

    #[test]
    fn window_opens_on_the_audio_page() {
        let o = Options::in_memory();
        let (_, text) = crate::assets::OWN_LAYOUTS.iter().find(|(n, _)| *n == SETTINGS).expect("own layout");
        let v = jsonc::parse(text).expect("parses");
        let msgs = jsonc::find(&v, "OptionsTabs").unwrap()["fields"]["tabMessages"].clone();
        assert_eq!(msgs[o.tab].as_str(), Some("ui:Page:Sound"));
    }

    #[test]
    fn own_video_layout_rows_match_the_store_options() {
        let defs: Vec<store::Def> = store::record::defs()
            .into_iter()
            .chain(store::video::defs())
            .chain(store::display::defs().into_iter().filter(|d| VIDEO_DISPLAY_IDS.contains(&d.id)))
            .collect();
        let seen = own_layout_rows(VIDEO, &defs);
        for of in ["binding:record", "record:next", "record:status"] {
            assert!(seen.iter().any(|s| s == of), "{of}");
        }
    }

    #[test]
    fn own_gameplay_layout_rows_match_the_store_options() {
        own_layout_rows(GAMEPLAY, &store::gameplay::defs());
    }

    #[test]
    fn loot_host_legacy_keys_and_gameplay_resets_stay_independent() {
        use store::gameplay::ids::{ITEM_LABEL_DISPLAY as NORMAL, SHOW_ITEM_LEVEL as LEVEL, UNFILTERED_ITEM_LABEL_DISPLAY as REVEAL};

        const DOC: &str = "host-keys.json";
        fn row(id: &str) -> usize {
            COMMANDS.iter().position(|c| c.id == id).unwrap()
        }
        fn defaults() -> Bindings {
            let mut keys = Bindings::default();
            keys.assign(row("skill4"), 0, Input::Key(0x55));
            keys
        }
        let (mut o, shared) = mem_options();
        let host = Host {
            name: "test",
            option: |_| Support::Applies,
            command: |_| Support::Applies,
            keys: Some(HostKeys { doc: DOC, defaults, revision: 0, previous: no_previous, hidden: |_| Vec::new() }),
        };
        let open = row("loot_filter");
        let reveal = row("show_items_unfiltered");
        let skill = row("skill4");
        let record = row("record");
        let u = Input::Key(0x55);
        let slash = Input::Key(0xdc);
        {
            let mut s = shared.write().unwrap();
            s.write_doc(DOC, r#"{"bindings":{"record":[null,"key:0xdc"]}}"#).unwrap();
            s.set(NORMAL, "toggle".into());
            s.save().unwrap();
        }
        o.set_host(host);
        o.begin_edit();
        assert!(o.bindings().unbound(open) && o.bindings().unbound(reveal));
        assert_eq!(o.bindings().get(skill, 0), Some(u));
        assert_eq!(o.bindings().get(record, 1), Some(slash));
        let modes = || {
            let s = shared.read().unwrap();
            (s.get(NORMAL), s.get(REVEAL), s.get_bool(LEVEL))
        };
        assert_eq!(modes(), ("toggle".into(), "hold".into(), true));
        o.start_capture(open, 1);
        o.capture_key(u);
        o.start_capture(reveal, 0);
        o.capture_key(slash);
        assert!(o.edit.unbound(skill) && o.edit.unbound(record));
        o.discard();
        assert_eq!(o.edit.get(skill, 0), Some(u));
        assert_eq!(o.edit.get(record, 1), Some(slash));
        o.start_capture(reveal, 1);
        o.capture_key(slash);
        {
            let mut s = shared.write().unwrap();
            s.set(REVEAL, "timed".into());
            s.set(LEVEL, false.into());
        }
        o.apply();
        assert!(o.last_error.is_none());
        assert!(shared.read().unwrap().read_doc(bindings::DOC).unwrap().is_none());
        let mut reopened = Options::new(shared.clone());
        reopened.set_host(host);
        reopened.reload();
        assert!(reopened.last_error.is_none());
        assert!(reopened.bindings().unbound(record));
        assert_eq!(reopened.bindings().get(reveal, 1), Some(slash));
        assert_eq!(reopened.bindings().get(skill, 0), Some(u));
        reopened.defaults(Page::KeyBindings);
        assert!(reopened.edit.unbound(reveal));
        assert_eq!(modes(), ("toggle".into(), "timed".into(), false));
        reopened.discard();
        reopened.defaults(Page::Gameplay);
        assert_eq!(modes(), ("hold".into(), "hold".into(), true));
        assert_eq!(reopened.edit.get(reveal, 1), Some(slash));
        reopened.discard();
        assert_eq!(modes(), ("toggle".into(), "timed".into(), false));
        assert!(!reopened.dirty());
    }

    mod revisioned_host {
        use super::*;

        const DOC: &str = "revisioned-host-keys.json";

        fn row(id: &str) -> usize {
            COMMANDS.iter().position(|c| c.id == id).unwrap()
        }
        fn defaults_r0() -> Bindings {
            let mut keys = Bindings::default();
            keys.assign(row("skill4"), 0, Input::Key(0x59));
            keys
        }
        fn defaults_r1() -> Bindings {
            let mut keys = Bindings::default();
            keys.assign(row("skill4"), 0, Input::Key(0x55));
            keys
        }
        fn previous(revision: u32) -> Option<Bindings> {
            (revision == 0).then(defaults_r0)
        }
        fn host(revision: u32) -> Host {
            Host {
                name: "test",
                option: |_| Support::Applies,
                command: |_| Support::Applies,
                keys: Some(HostKeys { doc: DOC, defaults: defaults_r1, revision, previous, hidden: |_| Vec::new() }),
            }
        }
        fn doc(shared: &store::Shared) -> serde_json::Value {
            serde_json::from_str(&shared.read().unwrap().read_doc(DOC).unwrap().unwrap()).unwrap()
        }

        #[test]
        fn a_revisioned_host_writes_a_sparse_document_and_round_trips() {
            let (mut o, shared) = mem_options();
            let slash = Input::Key(0xdc);
            let record = row("record");
            let skill = row("skill4");
            o.set_host(host(1));
            o.begin_edit();
            o.start_capture(record, 1);
            o.capture_key(slash);
            o.apply();
            assert!(o.last_error.is_none());
            let v = doc(&shared);
            assert_eq!(v[bindings::DEFAULTS_REVISION], 1);
            let rows = v["bindings"].as_object().unwrap();
            assert_eq!(rows.keys().collect::<Vec<_>>(), ["record"], "only the changed row is written");

            o.reload();
            assert!(o.last_error.is_none());
            assert_eq!((o.bindings().get(record, 1), o.bindings().get(skill, 0)), (Some(slash), Some(Input::Key(0x55))));
            assert!(!o.dirty());

            o.start_capture(record, 1);
            o.capture_key(Input::Key(0x70));
            o.discard();
            assert_eq!(o.edit.get(record, 1), Some(slash));
            assert!(!o.dirty());

            o.defaults(Page::KeyBindings);
            assert_eq!(o.edit.get(skill, 0), Some(Input::Key(0x55)));
            o.apply();
            let v = doc(&shared);
            assert_eq!(v[bindings::DEFAULTS_REVISION], 1);
            assert!(v["bindings"].as_object().unwrap().is_empty(), "a reset writes no rows");
            o.reload();
            assert_eq!(o.bindings().get(record, 1), Bindings::default().get(record, 1));
        }

        #[test]
        fn a_revision_zero_host_still_writes_the_full_dump() {
            let (mut o, shared) = mem_options();
            o.set_host(host(0));
            o.begin_edit();
            o.start_capture(row("record"), 1);
            o.capture_key(Input::Key(0xdc));
            o.apply();
            let v = doc(&shared);
            assert!(v.get(bindings::DEFAULTS_REVISION).is_none());
            assert_eq!(v["bindings"].as_object().unwrap().len(), COMMANDS.len());
        }

        #[test]
        fn an_unstamped_full_dump_migrates_on_set_host_and_on_reload() {
            let slash = Input::Key(0xdc);
            let (record, skill) = (row("record"), row("skill4"));
            let mut old = defaults_r0();
            old.assign(record, 1, slash);
            let text = old.to_text();
            assert!(serde_json::from_str::<serde_json::Value>(&text).unwrap().get(bindings::DEFAULTS_REVISION).is_none());

            let (mut o, shared) = mem_options();
            shared.write().unwrap().write_doc(DOC, &text).unwrap();
            o.set_host(host(1));
            assert!(o.last_error.is_none());
            assert_eq!(o.bindings().get(skill, 0), Some(Input::Key(0x55)), "an untouched old default takes the new default");
            assert_eq!(o.bindings().get(record, 1), Some(slash), "a changed row stays explicit");

            let (mut p, shared) = mem_options();
            p.set_host(host(1));
            shared.write().unwrap().write_doc(DOC, &text).unwrap();
            p.reload();
            assert!(p.last_error.is_none());
            assert_eq!(p.bindings().get(skill, 0), Some(Input::Key(0x55)));
            assert_eq!(p.bindings().get(record, 1), Some(slash));
            assert_eq!(p.edit.get(skill, 0), Some(Input::Key(0x55)));
        }
    }

    #[test]
    fn loot_localization_resolves_controls_and_cached_gameplay_rows() {
        use crate::assets::{Assets, GameReader};
        use crate::ui::{Input as FrameInput, UiState};

        let mut assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let mut fonts = crate::text::Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let input = FrameInput::default();
        let mut o = Options::in_memory();
        o.set_host(Host { name: "test", option: |_| Support::Applies, command: |_| Support::Applies, keys: None });
        for localized in [false, true] {
            if localized {
                assets.strings.insert("ShowItemLevelSetting".into(), "Display item level".into());
                assets.strings.insert("CfgShowItemsUnfiltered".into(), "Reveal all items".into());
                assets.strings.insert("LootFilterOpenHotkey".into(), "Open loot filter".into());
            } else {
                assets.strings.remove("ShowItemLevelSetting");
            }
            let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            let rows = page_rows(&ui, &o, GAMEPLAY);
            let widgets = |name: &str| &rows.iter().find(|r| r.0 == name).unwrap().1;
            let label = |name: &str| assets.text(widgets(name)[0].2["text"].as_str().unwrap());
            let command = |id: &str| command_name(&ui, COMMANDS.iter().position(|c| c.id == id).unwrap());
            assert_eq!(label("Row ShowItemLevel"), if localized { "Display item level" } else { "Show Item Level" });
            assert_eq!(command("loot_filter"), assets.strings["LootFilterOpenHotkey"]);
            assert_eq!(command("show_items_unfiltered"), assets.strings["CfgShowItemsUnfiltered"]);
            assert_eq!(label("Row UnfilteredItemNameDisplayMode"), command("show_items_unfiltered"));
            assert_ne!(label("Row ItemNameDisplayMode"), command("show_items_unfiltered"));
            let carousel = &widgets("Row UnfilteredItemNameDisplayMode")[1].2;
            let tip = tip_text(&ui, carousel);
            assert!(!tip.trim().is_empty());
            assert_eq!(tip, assets.strings["UnfilteredItemNameDisplayModeTooltip"]);
            for (i, key) in ["ItemDisplayHold", "ItemDisplayToggle", "ItemDisplayTimed"].iter().enumerate() {
                let text = assets.text(carousel["states"][i].as_str().unwrap());
                assert_eq!(text, assets.strings[*key]);
                assert!(!text.trim().is_empty());
            }
        }
    }

    #[test]
    fn installed_unfiltered_carousel_changes_only_the_client_reveal_mode() {
        use crate::assets::{Assets, GameReader};
        use crate::ground_labels::{LabelMode, unfiltered_mode_from};
        use crate::ui::{Input as FrameInput, UiState};
        use store::gameplay::ids::ITEM_LABEL_DISPLAY;

        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let mut fonts = crate::text::Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let (mut options, shared) = mem_options();
        let name = "Row UnfilteredItemNameDisplayMode";
        let (cursor, offset) = {
            let input = FrameInput::default();
            let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            assert!(table_rows(&ui, GAME_GAMEPLAY).iter().any(|r| r.0 == name));
            assert!(!page_rows(&ui, &options, GAMEPLAY).iter().any(|r| r.0 == name));
            options.set_host(Host { name: "test", option: |_| Support::Applies, command: |_| Support::Applies, keys: None });
            options.begin_edit();
            let rows = page_rows(&ui, &options, GAMEPLAY);
            assert_eq!(rows.iter().filter(|r| r.0 == name).count(), 1);
            let index = rows.iter().position(|r| r.0 == name).unwrap();
            let widgets = &rows[index].1;
            assert_eq!(widgets[0].2["text"], "@CfgShowItemsUnfiltered");
            let f = &widgets[1].2;
            assert_eq!(f["tooltipString"], "@UnfilteredItemNameDisplayModeTooltip");
            assert_eq!(f["states"], serde_json::json!(["@ItemDisplayHold", "@ItemDisplayToggle", "@ItemDisplayTimed"]));
            let panel = panel_rect(&ui);
            let h = ui.px(num(Some(&assets.var("OptionsTableRowHeight"))).unwrap());
            let column = |key: &str| ui.px(num(assets.var(key).get("width")).unwrap());
            let width = ui.px(rect_of(f.get("rect")).w);
            let arrow = ui.sheet_px(&carousel_parts(&ui, f).left)[0];
            let x = panel.x + column("OptionsTableColumn1") + (column("OptionsTableColumn2") + width - arrow) * 0.5;
            let offset = (index as f32 * h).min((rows.len() as f32 * h - panel.h).max(0.));
            ([x, panel.y + (index as f32 + 0.5) * h - offset], offset)
        };
        state.scroll.insert(crate::ui::id(&[&format!("options/{GAMEPLAY}/scroll")]), offset);
        for expected in [LabelMode::Toggle, LabelMode::Timed] {
            for down in [true, false] {
                let input = FrameInput { cursor, down, pressed: down, released: !down, dt: 1. / 60., wheel: 0 };
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
                recording_page(&mut ui, &mut options, GAMEPLAY);
                let _ = ui.finish();
            }
            assert_eq!(unfiltered_mode_from(&shared), expected);
            assert_eq!(shared.read().unwrap().get(ITEM_LABEL_DISPLAY), "hold");
        }
        options.apply();
        options.defaults(Page::Gameplay);
        assert_eq!(unfiltered_mode_from(&shared), LabelMode::Hold);
        options.discard();
        assert_eq!(unfiltered_mode_from(&shared), LabelMode::Timed);
        options.reload();
        assert_eq!(unfiltered_mode_from(&shared), LabelMode::Timed);
    }

    #[test]
    fn show_item_level_checkbox_click_changes_the_live_store() {
        use crate::assets::{Assets, GameReader};
        use crate::ui::{Input as FrameInput, UiState};

        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let mut fonts = crate::text::Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let (mut options, shared) = mem_options();
        options.set_host(Host { name: "test", option: |_| Support::Applies, command: |_| Support::Applies, keys: None });
        options.begin_edit();
        let (cursor, offset) = {
            let input = FrameInput::default();
            let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            let rows = page_rows(&ui, &options, GAMEPLAY);
            let index = rows.iter().position(|(name, _)| name == "Row ShowItemLevel").unwrap();
            assert_eq!(rows[index - 1].0, "Row ItemNameDisplayMode");
            let label = rows[index].1[0].2["text"].as_str().unwrap();
            assert_eq!(assets.text(label), "Show Item Level");
            let panel = panel_rect(&ui);
            let h = ui.px(num(Some(&assets.var("OptionsTableRowHeight"))).unwrap());
            let column = |key: &str| ui.px(num(assets.var(key).get("width")).unwrap());
            let x = panel.x + column("OptionsTableColumn1") + column("OptionsTableColumn2") * 0.5;
            let offset = (index as f32 * h).min((rows.len() as f32 * h - panel.h).max(0.));
            ([x, panel.y + (index as f32 + 0.5) * h - offset], offset)
        };
        state.scroll.insert(crate::ui::id(&[&format!("options/{GAMEPLAY}/scroll")]), offset);
        for down in [true, false] {
            let input = FrameInput { cursor, down, pressed: down, released: !down, dt: 1. / 60., wheel: 0 };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            recording_page(&mut ui, &mut options, GAMEPLAY);
            let _ = ui.finish();
        }
        assert!(!shared.read().unwrap().get_bool(store::gameplay::ids::SHOW_ITEM_LEVEL));
    }

    #[test]
    fn show_item_level_defaults_on_and_persists_with_gameplay() {
        let (mut options, shared) = mem_options();
        let id = store::gameplay::ids::SHOW_ITEM_LEVEL;
        let enabled = || shared.read().unwrap().get_bool(id);
        assert!(enabled());
        options.begin_edit();
        shared.write().unwrap().set(id, false.into());
        assert!(options.dirty());
        options.apply();
        assert!(options.last_error.is_none());
        options.defaults(Page::Gameplay);
        assert!(enabled());
        options.discard();
        assert!(!enabled());
        options.defaults(Page::Gameplay);
        options.reload();
        assert!(options.last_error.is_none());
        assert!(!enabled());
    }

    #[test]
    fn continuous_melee_attack_row_and_gameplay_lifecycle() {
        let (_, text) = crate::assets::OWN_LAYOUTS.iter().find(|(n, _)| *n == GAMEPLAY).expect("gameplay layout");
        let layout = jsonc::parse(text).expect("parses");
        let row = jsonc::find(&layout, "Row ContinuousMeleeAttack").expect("Row ContinuousMeleeAttack");
        let label = jsonc::find(row, "ContinuousMeleeAttackText").expect("ContinuousMeleeAttackText");
        assert_eq!(label["fields"]["text"], "Continuous Melee Attack");
        let toggle = jsonc::find(row, "ContinuousMeleeAttack").expect("ContinuousMeleeAttack toggle");
        assert_eq!(toggle["type"], "ToggleButtonWidget");
        assert_eq!(toggle["fields"]["optionId"], store::gameplay::ids::CONTINUOUS_MELEE_ATTACK);
        assert!(toggle["fields"]["tooltipString"].as_str().is_some_and(|s| s.contains("Shift")));
        assert!(continuous_melee_attack());

        let (mut options, shared) = mem_options();
        let id = store::gameplay::ids::CONTINUOUS_MELEE_ATTACK;
        let enabled = || shared.read().unwrap().get_bool(id);
        assert!(enabled());
        options.begin_edit();

        shared.write().unwrap().set(id, false.into());
        assert!(options.dirty());
        assert!(!enabled());
        options.discard();
        assert!(!options.dirty());
        assert!(enabled());

        shared.write().unwrap().set(id, false.into());
        options.apply();
        assert!(options.last_error.is_none());
        assert!(!options.dirty());
        assert!(!enabled());

        options.defaults(Page::Gameplay);
        assert!(options.dirty());
        assert!(enabled());
        options.discard();
        assert!(!enabled());

        options.defaults(Page::Gameplay);
        options.reload();
        assert!(options.last_error.is_none());
        assert!(!enabled());
    }

    #[test]
    fn continuous_melee_attack_checkbox_click_toggles_the_live_store() {
        use crate::assets::{Assets, GameReader};
        use crate::ui::{Input as FrameInput, UiState};

        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let mut fonts = crate::text::Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let (mut options, shared) = mem_options();
        let id = store::gameplay::ids::CONTINUOUS_MELEE_ATTACK;
        let (cursor, offset) = {
            let input = FrameInput::default();
            let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            assert!(!page_rows(&ui, &options, GAMEPLAY).iter().any(|(name, _)| name == "Row ContinuousMeleeAttack"));
            options.set_host(Host { name: "test", option: |_| Support::Applies, command: |_| Support::Applies, keys: None });
            options.begin_edit();
            let rows = page_rows(&ui, &options, GAMEPLAY);
            let index = rows.iter().position(|(name, _)| name == "Row ContinuousMeleeAttack").expect("listed row");
            let widgets = &rows[index].1;
            assert_eq!(assets.text(widgets[0].2["text"].as_str().unwrap()), "Continuous Melee Attack");
            assert_eq!(widgets[1].2["optionId"], id);
            assert!(!tip_text(&ui, &widgets[1].2).trim().is_empty());
            let panel = panel_rect(&ui);
            let h = ui.px(num(Some(&assets.var("OptionsTableRowHeight"))).unwrap());
            let column = |key: &str| ui.px(num(assets.var(key).get("width")).unwrap());
            let x = panel.x + column("OptionsTableColumn1") + column("OptionsTableColumn2") * 0.5;
            let offset = (index as f32 * h).min((rows.len() as f32 * h - panel.h).max(0.));
            ([x, panel.y + (index as f32 + 0.5) * h - offset], offset)
        };
        state.scroll.insert(crate::ui::id(&[&format!("options/{GAMEPLAY}/scroll")]), offset);
        for expected in [false, true] {
            for down in [true, false] {
                let input = FrameInput { cursor, down, pressed: down, released: !down, dt: 1. / 60., wheel: 0 };
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
                recording_page(&mut ui, &mut options, GAMEPLAY);
                let _ = ui.finish();
            }
            assert_eq!(shared.read().unwrap().get_bool(id), expected);
        }
    }

    #[test]
    fn attack_miss_row_waits_for_the_combat_and_effect_owners() {
        let (_, text) = crate::assets::OWN_LAYOUTS.iter().find(|(name, _)| *name == GAMEPLAY).unwrap();
        let layout = jsonc::parse(text).unwrap();
        let row = jsonc::find(&layout, "Row CombatFeedback").unwrap();
        let text = jsonc::find(row, "CombatFeedbackText").unwrap();
        assert_eq!(text["fields"]["text"], "@CombatFeedbackTextSetting");
        let toggle = jsonc::find(row, "CombatFeedback").unwrap();
        assert_eq!(toggle["type"], "ToggleButtonWidget");
        let fields = &toggle["fields"];
        assert_eq!(fields["optionId"], store::gameplay::ids::ATTACK_MISS_INDICATOR);
        assert_eq!(fields["onClickMessage"], "OptionsPanelMessage:SetCombatFeedback");
        assert_eq!(fields["tooltipString"], "@OptionsMenuCombatFeedbackTooltip");
        let rows = vec![("Row CombatFeedback".into(), vec![("ToggleButtonWidget".into(), "CombatFeedback".into(), fields.clone())])];
        assert!(listed(rows).is_empty());
    }

    #[test]
    fn own_viewer_layout_rows_match_the_store_options() {
        own_layout_rows(VIEWER, &store::viewer::defs());
    }

    /// Every widget with an optionId edits a store option of a matching kind; every option is on the page.
    fn own_layout_rows(file: &str, defs: &[store::Def]) -> Vec<String> {
        let (_, text) = crate::assets::OWN_LAYOUTS.iter().find(|(n, _)| *n == file).expect("own layout");
        let v = jsonc::parse(text).expect("parses");
        let table = jsonc::find(&v, "OptionsTable").expect("table");
        let mut seen = Vec::new();
        for row in table["children"].as_array().unwrap() {
            for w in row["children"].as_array().unwrap() {
                let f = &w["fields"];
                let ty = w["type"].as_str().unwrap();
                if let Some(of) = f.get("valueOf").and_then(Value::as_str) {
                    seen.push(of.to_string());
                }
                let Some(id) = f.get("optionId").and_then(Value::as_str) else { continue };
                seen.push(id.to_string());
                let d = defs.iter().find(|d| d.id == id).unwrap_or_else(|| panic!("{id}: no store option"));
                match (ty, d.kind) {
                    ("CarouselWidget", store::Kind::Word(words)) => {
                        let values: Vec<&str> = f["values"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
                        assert_eq!(values, words, "{id}: one state per stored word, in order");
                        assert_eq!(f["states"].as_array().unwrap().len(), words.len(), "{id}");
                    }
                    ("SettingsSliderWidget", store::Kind::Int { .. }) if f.get("positionTable").and_then(Value::as_str) == Some(CAP_TABLE) => {
                        let r = f["range"].as_array().unwrap();
                        assert_eq!((r[0].as_i64(), r[1].as_i64()), (Some(0), Some(store::video::RATE_POSITIONS as i64)), "{id}: positions");
                        assert_eq!(store::video::cap_position(d.default.as_i64().unwrap() as i32), store::video::RATE_POSITIONS, "{id}: default = right end");
                    }
                    ("SettingsSliderWidget", store::Kind::Int { min, max })
                        if id == store::display::ids::RESOLUTION_SCALE =>
                    {
                        // The stored option accepts 50..=200 while the live renderer and Video slider clamp to 50..=150.
                        let r = f["range"].as_array().unwrap();
                        let (lo, hi) = (r[0].as_i64().unwrap(), r[1].as_i64().unwrap());
                        assert!(lo >= min && hi <= max && lo < hi, "{id}: slider range [{lo}, {hi}] inside store [{min}, {max}]");
                        let inc = f["increment"].as_i64().unwrap();
                        let def = d.default.as_i64().unwrap();
                        assert!((lo..=hi).contains(&def) && (def - lo) % inc == 0, "{id}: the default is a step");
                    }
                    ("SettingsSliderWidget", store::Kind::Int { min, max }) => {
                        let r = f["range"].as_array().unwrap();
                        assert_eq!((r[0].as_i64(), r[1].as_i64()), (Some(min), Some(max)), "{id}");
                        let inc = f["increment"].as_i64().unwrap();
                        assert_eq!((d.default.as_i64().unwrap() - min) % inc, 0, "{id}: the default is a step");
                    }
                    ("CarouselWidget", store::Kind::Int { min: 0, max }) if f.get("values").is_none() => {
                        assert_eq!(f["states"].as_array().unwrap().len() as i64, max + 1, "{id}: one state per value 0..max");
                    }
                    ("ToggleButtonWidget", store::Kind::Bool | store::Kind::OptionalBool) => {}
                    other => panic!("{id}: widget / kind {other:?}"),
                }
            }
        }
        for d in defs {
            assert!(seen.iter().any(|s| s == d.id), "{} not on the page", d.id);
        }
        seen
    }

    /// The VRAM bar measures use against total memory and turns red above the budget.
    #[test]
    fn vram_bar_fills_by_use_over_budget_and_turns_red_above_it() {
        const G: u64 = 1 << 30;
        let bar = |used, total, budget| Some(VramBar { used, total, budget });
        assert_eq!(vram_fill(None), (0., false));
        assert_eq!(vram_fill(bar(G, 0, 0)), (0., false));
        // Dedicated memory is the denominator. The budget sets only the red threshold.
        assert_eq!(vram_fill(bar(4 * G, 16 * G, 15 * G)), (0.25, false));
        assert_eq!(vram_fill(bar(15 * G + 1, 16 * G, 15 * G)), (((15 * 1024) as f32 / (16 * 1024) as f32), true));
        assert_eq!(vram_fill(bar(17 * G, 16 * G, 15 * G)), (1., true));
        assert!(vram_note(bar(4 * G, 16 * G, 15 * G)).starts_with("25% "));
        assert!(!vram_note(bar(4 * G, 16 * G, 15 * G)).contains("GB"), "GB stays in the viewer's console line");
    }

    /// CPU check of the game's fill tint. Red over the budget, the default tint
    /// above 15 % headroom, red faded by the headroom below it, full red inside the 150 MiB margin.
    #[test]
    fn vram_tint_follows_the_game_rule() {
        const M: u64 = 1 << 20;
        let (red, def) = ([0.98, 0.27, 0.27, 1.], [1., 1., 1., 0.]);
        let bar = |used: u64, budget: u64| Some(VramBar { used: used * M, total: 16_384 * M, budget: budget * M });
        assert_eq!(vram_tint(bar(10_001, 10_000), red, def), red);
        assert_eq!(vram_tint(bar(8_000, 10_000), red, def), def);
        assert_eq!(vram_tint(bar(9_900, 10_000), red, def), red, "inside the 150 MiB margin");
        let c = vram_tint(bar(9_000, 10_000), red, def);
        let t = 0.1f32;
        assert_eq!(c, [(1. - t) * 0.98 + t, (1. - t) * 0.27 + t, (1. - t) * 0.27 + t, (1. - t)]);
        assert_eq!(vram_tint(None, red, def), def);
        assert_eq!(vram_tint_multiply(def), [1.; 4]);
        assert!(vram_tint_multiply(red).iter().zip(red).all(|(a, b)| (a - b).abs() < 1e-6));
    }

    /// Keep the game's row order, replace matches, append extra rows and skip platform rows.
    #[test]
    fn merged_pages_follow_the_game_order() {
        let w = |ty: &str, n: &str, f: Value| (ty.to_string(), n.to_string(), f);
        let row = |n: &str, ws: Vec<(String, String, Value)>| (n.to_string(), ws);
        let header = serde_json::json!({ "text": "Display", "$divider": {} });
        let game = vec![
            row("Row Handheld Options", vec![w("TextBoxWidget", "H", serde_json::json!({}))]),
            row("Row Video Options", vec![w("TextBoxWidget", "Video Options", header.clone())]),
            row("Row WindowMode", vec![w("TextBoxWidget", "T", serde_json::json!({})), w("DropdownListWidget", "WindowMode", serde_json::json!({}))]),
            row("Row ScreenResolution", vec![w("TextBoxWidget", "T", serde_json::json!({})), w("DropdownListWidget", "ScreenResolution", serde_json::json!({}))]),
            row("Row Spacer", vec![]),
        ];
        let own = vec![
            row("Row Recording", vec![w("TextBoxWidget", "Recording", header.clone())]),
            row("Row WindowMode", vec![w("TextBoxWidget", "T", serde_json::json!({})), w("CarouselWidget", "WindowMode", serde_json::json!({ "optionId": "video.window_mode" }))]),
        ];
        let m = merge_rows(game, own);
        let names: Vec<&str> = m.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Row Video Options", "Row WindowMode", "Row ScreenResolution", "Row Recording"]);
        assert_eq!(m[1].1[1].2["optionId"], "video.window_mode", "our row where the names match");
        assert_eq!(m[2].1[1].2["applies"], "not yet");
        assert!(m[2].1[0].2.get("applies").is_none(), "the label stays a label");
        assert!(m[0].1[0].2.get("applies").is_none(), "headers stay headers");
    }

    /// Hide placeholder game rows, unread viewer settings and empty headers. Keep live rows and the VRAM bar.
    #[test]
    fn placeholder_rows_are_not_listed() {
        let w = |ty: &str, n: &str, f: Value| (ty.to_string(), n.to_string(), f);
        let row = |n: &str, ws: Vec<(String, String, Value)>| (n.to_string(), ws);
        let header = |t: &str| row(t, vec![w("TextBoxWidget", t, serde_json::json!({ "$divider": {} }))]);
        let label = || w("TextBoxWidget", "T", serde_json::json!({}));
        let rows = vec![
            header("H1"),
            row("Row Live", vec![label(), w("CarouselWidget", "A", serde_json::json!({ "optionId": "video.a" }))]),
            row("Row NotYet", vec![label(), w("CarouselWidget", "B", serde_json::json!({ "applies": "not yet" }))]),
            header("H2"),
            row("Row Pending", vec![label(), w("ToggleButtonWidget", "C", serde_json::json!({ "optionId": "x.c", "pending": "no reader" }))]),
            row("Row NotYet2", vec![label(), w("SliderWidget", "D", serde_json::json!({ "applies": "not yet" }))]),
            header("H3"),
            row("Row Bar", vec![label(), w("FocusableWidget", "E", serde_json::json!({ "valueOf": "vram" }))]),
            header("H4"),
            header("H5"),
            row("Row Note", vec![label()]),
            row("Row Reader", vec![label(), w("SettingsSliderWidget", "R", serde_json::json!({ "optionId": "x.unread", "pendingReader": "no reader" }))]),
        ];
        let names: Vec<String> = listed(rows).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["H1", "Row Live", "H3", "Row Bar"], "a section with only a text row is not listed");
    }

    #[test]
    fn video_defaults_keep_values_the_environment_fixes() {
        let s = store::Store::load(Box::new(store::MemBackend::default()), |k| (k == "D2R_RECORD_CRF").then(|| "30".to_string()));
        let shared = std::sync::Arc::new(std::sync::RwLock::new(s));
        let mut o = Options::new(shared.clone());
        shared.write().unwrap().set(store::record::ids::PRESET, Value::from("slow"));
        o.defaults(Page::Video);
        let s = shared.read().unwrap();
        assert_eq!(s.get(store::record::ids::PRESET), Value::from("medium"));
        assert_eq!(s.get_i64(store::record::ids::QUALITY), 30);
        assert_eq!(s.source(store::record::ids::QUALITY), store::Source::Env);
    }

    #[test]
    fn legacy_video_options_rows_and_video_defaults_lifecycle() {
        use store::display::ids as did;

        let (_, text) = crate::assets::OWN_LAYOUTS.iter().find(|(n, _)| *n == VIDEO).expect("video layout");
        let layout = jsonc::parse(text).expect("parses");
        let header = jsonc::find(&layout, "Row LegacyVideoOptions").expect("Row LegacyVideoOptions");
        assert!(jsonc::find(header, "Divider").is_some());

        let active_row = jsonc::find(&layout, "Row LegacyActive").expect("Row LegacyActive");
        let active_toggle = jsonc::find(active_row, "LegacyActive").expect("LegacyActive toggle");
        assert_eq!(active_toggle["type"], "ToggleButtonWidget");
        assert_eq!(active_toggle["fields"]["optionId"], did::LEGACY_ACTIVE);

        let wide_row = jsonc::find(&layout, "Row LegacyWidescreen").expect("Row LegacyWidescreen");
        let wide_toggle = jsonc::find(wide_row, "LegacyWidescreen").expect("LegacyWidescreen toggle");
        assert_eq!(wide_toggle["type"], "ToggleButtonWidget");
        assert_eq!(wide_toggle["fields"]["optionId"], did::LEGACY_WIDESCREEN);

        let res_row = jsonc::find(&layout, "Row LegacyResolution").expect("Row LegacyResolution");
        let res_carousel = jsonc::find(res_row, "LegacyResolution").expect("LegacyResolution carousel");
        assert_eq!(res_carousel["type"], "CarouselWidget");
        assert_eq!(res_carousel["fields"]["optionId"], did::LEGACY_RESOLUTION);
        assert_eq!(res_carousel["fields"]["states"], serde_json::json!(["640x480", "800x600"]));
        assert_eq!(res_carousel["fields"]["values"], serde_json::json!(["640x480", "800x600"]));

        let kept = listed(vec![
            ("Row LegacyVideoOptions".into(), vec![("TextBoxWidget".into(), "LegacyVideoOptions".into(), serde_json::json!({ "$divider": {} }))]),
            ("Row LegacyActive".into(), vec![("ToggleButtonWidget".into(), "LegacyActive".into(), active_toggle["fields"].clone())]),
            ("Row LegacyWidescreen".into(), vec![("ToggleButtonWidget".into(), "LegacyWidescreen".into(), wide_toggle["fields"].clone())]),
            ("Row LegacyResolution".into(), vec![("CarouselWidget".into(), "LegacyResolution".into(), res_carousel["fields"].clone())]),
        ]);
        let names: Vec<&str> = kept.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Row LegacyVideoOptions", "Row LegacyActive", "Row LegacyWidescreen", "Row LegacyResolution"]);

        let (mut options, shared) = mem_options();
        options.begin_edit();
        assert!(shared.read().unwrap().get_bool(did::LEGACY_WIDESCREEN));
        assert!(!shared.read().unwrap().get_bool(did::LEGACY_ACTIVE));
        assert_eq!(shared.read().unwrap().get(did::LEGACY_RESOLUTION), Value::from("800x600"));

        {
            let mut s = shared.write().unwrap();
            s.set(did::LEGACY_ACTIVE, Value::Bool(true));
            s.set(did::LEGACY_WIDESCREEN, Value::Bool(false));
            s.set(did::LEGACY_RESOLUTION, Value::from("640x480"));
        }
        assert!(options.dirty());
        options.apply();
        assert!(!options.dirty());

        options.defaults(Page::Video);
        {
            let s = shared.read().unwrap();
            assert!(!s.get_bool(did::LEGACY_ACTIVE));
            assert!(s.get_bool(did::LEGACY_WIDESCREEN));
            assert_eq!(s.get(did::LEGACY_RESOLUTION), Value::from("800x600"));
        }
        options.discard();
        {
            let s = shared.read().unwrap();
            assert!(s.get_bool(did::LEGACY_ACTIVE));
            assert!(!s.get_bool(did::LEGACY_WIDESCREEN));
            assert_eq!(s.get(did::LEGACY_RESOLUTION), Value::from("640x480"));
        }

        let env_store = store::Store::load(Box::new(store::MemBackend::default()), |k| (k == "D2R_LEGACY_MODE").then(|| "1".into()));
        let env_shared = std::sync::Arc::new(std::sync::RwLock::new(env_store));
        let mut env_options = Options::new(env_shared.clone());
        env_shared.write().unwrap().set(did::LEGACY_WIDESCREEN, Value::Bool(false));
        env_options.defaults(Page::Video);
        let s = env_shared.read().unwrap();
        assert!(s.get_bool(did::LEGACY_ACTIVE));
        assert_eq!(s.source(did::LEGACY_ACTIVE), store::Source::Env);
        assert!(s.get_bool(did::LEGACY_WIDESCREEN));
    }

    #[test]
    fn own_settings_layout_parses_and_names_the_pages() {
        let (_, text) = crate::assets::OWN_LAYOUTS.iter().find(|(n, _)| *n == SETTINGS).expect("own layout");
        let v = jsonc::parse(text).expect("parses");
        let tabs = jsonc::find(&v, "OptionsTabs").expect("tab bar");
        assert_eq!(tabs.get("type").and_then(Value::as_str), Some("TabBarWidget"));
        let f = &tabs["fields"];
        assert_eq!(f["tabCount"].as_u64(), Some(6));
        let msgs: Vec<&str> = f["tabMessages"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(msgs, ["ui:Page:Sound", "ui:Page:Video", "ui:Page:Gameplay", "ui:Page:KeyBindings", "ui:Page:Viewer", "ui:Page:About"]);
        for k in ["textStrings", "inactiveFrames", "activeFrames"] {
            assert_eq!(f[k].as_array().unwrap().len(), 6, "{k}: one entry per tab");
        }
        for w in ["Background", "Anchor", "Title", "CloseButton", "SettingsBackground", "ActionButtonsTable", "AcceptButton", "DefaultButton", "CancelButton", "ReloadButton"] {
            assert!(jsonc::find(&v, w).is_some(), "{w}");
        }
    }

    #[test]
    fn graphics_preset_row_has_five_retail_states_and_transitions_with_options_lifecycle() {
        let (_, text) = crate::assets::OWN_LAYOUTS.iter().find(|(n, _)| *n == VIDEO).expect("video layout");
        let layout = jsonc::parse(text).expect("parses");
        let row = jsonc::find(&layout, "Row GraphicPresets").expect("Row GraphicPresets");
        let carousel = jsonc::find(row, "GraphicPresets").expect("GraphicPresets carousel");
        assert_eq!(
            carousel["fields"]["states"],
            serde_json::json!(["@Low", "@Medium", "@High", "@VeryHigh", "@Custom"])
        );
        assert_eq!(
            carousel["fields"]["values"],
            serde_json::json!(["low", "medium", "high", "very-high", "custom"])
        );
        assert_eq!(carousel["fields"]["wrapAround"], serde_json::json!(false));

        let (mut options, shared) = mem_options();
        options.begin_edit();
        {
            let mut s = shared.write().unwrap();
            assert!(store::video::apply_graphics_preset(&mut s, "high"));
        }
        assert!(options.dirty());
        assert_eq!(shared.read().unwrap().get(store::video::ids::GRAPHICS_PRESET), Value::from("high"));
        options.apply();
        assert!(!options.dirty());

        // Editing one individual graphics setting transitions preset to Custom; Discard returns to High.
        shared.write().unwrap().set(store::video::ids::SHADOW_QUALITY, Value::from("low"));
        assert_eq!(shared.read().unwrap().get(store::video::ids::GRAPHICS_PRESET), Value::from("custom"));
        options.discard();
        assert_eq!(shared.read().unwrap().get(store::video::ids::GRAPHICS_PRESET), Value::from("high"));
        assert_eq!(shared.read().unwrap().get(store::video::ids::SHADOW_QUALITY), Value::from("high"));
    }

    #[test]
    fn difficulty_scaling_auto_and_slider_options_lifecycle() {
        use store::gameplay::{self, DifficultyScaling, ids};

        let (_, text) = crate::assets::OWN_LAYOUTS.iter().find(|(n, _)| *n == GAMEPLAY).expect("gameplay layout");
        let layout = jsonc::parse(text).expect("parses");
        let auto_row = jsonc::find(&layout, "Row DifficultyScalingAuto").expect("Row DifficultyScalingAuto");
        let toggle = jsonc::find(auto_row, "DifficultyScalingAuto").expect("DifficultyScalingAuto toggle");
        assert_eq!(toggle["fields"]["optionId"], ids::DIFFICULTY_SCALING_AUTO);

        let (mut options, shared) = mem_options();
        options.begin_edit();
        assert_eq!(gameplay::difficulty_scaling(&shared.read().unwrap()), DifficultyScaling::Auto);

        {
            let mut s = shared.write().unwrap();
            gameplay::set_difficulty_scaling(&mut s, DifficultyScaling::Custom(6));
        }
        assert!(options.dirty());
        assert_eq!(gameplay::difficulty_scaling(&shared.read().unwrap()), DifficultyScaling::Custom(6));
        options.apply();
        assert!(!options.dirty());

        // Reset Gameplay defaults returns to Auto + slider 1; Discard returns to applied Custom(6).
        options.defaults(Page::Gameplay);
        assert_eq!(gameplay::difficulty_scaling(&shared.read().unwrap()), DifficultyScaling::Auto);
        options.discard();
        assert_eq!(gameplay::difficulty_scaling(&shared.read().unwrap()), DifficultyScaling::Custom(6));
    }

    #[test]
    fn cancel_capture_clears_pending_shift_chord_without_mutating_or_queueing_sound() {
        let (mut options, _shared) = mem_options();
        let skill1 = COMMANDS.iter().position(|c| c.id == "skill1").unwrap();
        let before = options.edit.get(skill1, 0);

        options.start_capture(skill1, 0);
        options.capture_key(Input::Key(0x10)); // Shift held while awaiting second key
        assert!(options.capturing());
        options.cancel_capture();
        assert!(!options.capturing());
        assert!(options.sound_keys.is_empty(), "focus-loss cancel must not queue cancel sound");

        // Releasing Shift after focus-loss cancel must never bind Shift or dirty edits.
        options.capture_shift_held(false);
        assert_eq!(options.edit.get(skill1, 0), before);
        assert!(!options.dirty());

        // Default while a Shift chord is pending also resets capture_shift cleanly.
        options.start_capture(skill1, 0);
        options.capture_key(Input::Key(0x10));
        options.defaults(Page::KeyBindings);
        assert!(!options.capturing());
        options.capture_shift_held(false);
        assert_eq!(options.edit.get(skill1, 0), Bindings::default().get(skill1, 0));
    }

    #[test]
    fn hide_terror_zones_omits_online_game_and_keybind_rows() {
        use crate::assets::{Assets, GameReader};
        use crate::ui::{Input as FrameInput, UiState};

        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let mut fonts = crate::text::Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let (mut o, _) = mem_options();
        o.set_host(Host { name: "test", option: |_| Support::Applies, command: |_| Support::Applies, keys: None });
        assert!(!o.hide_terror_zones());

        let terror_ci = COMMANDS.iter().position(|c| c.id == "terror").expect("terror command");
        let record_ci = COMMANDS.iter().position(|c| c.id == "record").expect("record command");
        let hidden_online = [
            "Row DesecratedZonesEnabled",
            "Row OfflineDesecratedZonesEnabled",
            "Row OfflineNewGameSettingsEffectNote",
        ];
        let kept_online = [
            "Row AllowBnetFriendsJoin",
            "Row DifficultyScalingAuto",
            "Row OfflineDifficultyScaling",
            "Row TcpipPublic",
            "Row TcpipPort",
        ];

        // Default (hide_terror_zones == false): OnlineGame and KeyBindings keep terror rows.
        {
            let input = FrameInput::default();
            let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            let names: Vec<String> = page_rows(&ui, &o, ONLINE).into_iter().map(|(n, _)| n).collect();
            for row in hidden_online.iter().chain(kept_online.iter()) {
                assert!(names.iter().any(|n| n == row), "default OnlineGame should list {row}: {names:?}");
            }
            assert!(o.key_rows().contains(&KeyRow::Cmd(terror_ci)));
        }

        // Hiding while terror is selected/capturing clears selection and cancels capture.
        o.start_capture(terror_ci, 0);
        assert!(o.capturing() && o.selected == Some((terror_ci, 0)));
        o.set_hide_terror_zones(true);
        assert!(o.hide_terror_zones());
        assert!(!o.capturing() && o.selected.is_none());

        // OnlineGame omits the three terror rows and keeps the remaining settings rows.
        o.show_panel(ONLINE_SETTINGS);
        {
            let input = FrameInput::default();
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            let _ = draw(&mut ui, &mut o, &[]);
            let names: Vec<&str> = o.listed.iter().map(|(n, _)| n.as_str()).collect();
            for row in hidden_online {
                assert!(!names.contains(&row), "hidden OnlineGame must omit {row}: {names:?}");
            }
            for row in kept_online {
                assert!(names.contains(&row), "hidden OnlineGame must keep {row}: {names:?}");
            }
        }

        // KeyBindings omits terror and keeps right-click row indexing aligned on following rows.
        let rows = o.key_rows();
        assert!(!rows.contains(&KeyRow::Cmd(terror_ci)));
        let record_ri = rows.iter().position(|r| *r == KeyRow::Cmd(record_ci)).expect("record row");
        o.show_panel(SETTINGS);
        o.tab = (0..tab_count(&assets)).find(|&t| page(&assets, t) == Page::KeyBindings).expect("KeyBindings tab");
        let (w, h) = (1920u32, 1080u32);
        let scale = h as f32 / crate::ui::LAYOUT_HEIGHT;
        let r = rect_of(Some(&assets.var("OptionsPanelRect")));
        let panel = [w as f32 * 0.5 + r.x * scale, r.y * scale];
        let lr = rect_of(assets.fields(KEYS, "BindingsList").get("rect"));
        let view = Rect::new(panel[0] + lr.x * scale, panel[1] + lr.y * scale, lr.w * scale, lr.h * scale);
        let item_h = rect_of(assets.fields(KEYS, "Template").get("rect")).h.max(1.) * scale;
        let cell = rect_of(assets.fields(KEYS, "PrimaryKeyButton").get("rect"));
        let off = (record_ri as f32 * item_h).max(0.);
        let cursor = [view.x + (cell.x + cell.w * 0.5) * scale, view.y + (record_ri as f32 + 0.5) * item_h - off];
        assert!(o.edit.get(record_ci, 0).is_some());
        assert!(right_click(scale, w as f32, &mut o, cursor, off, &assets));
        assert_eq!(o.selected, Some((record_ci, 0)));
        assert_eq!(o.edit.get(record_ci, 0), None);
    }

    #[test]
    fn diagnostics_rows_layout_and_options_lifecycle() {
        use store::gameplay::ids::{NETWORK_LOG, PERF_LOG};

        let (_, text) = crate::assets::OWN_LAYOUTS.iter().find(|(n, _)| *n == GAMEPLAY).expect("gameplay layout");
        let layout = jsonc::parse(text).expect("parses");

        let header = jsonc::find(&layout, "Row Diagnostics").expect("Row Diagnostics");
        assert_eq!(header["sourceName"], "Row Automap");
        let heading = jsonc::find(header, "Diagnostics").expect("Diagnostics heading");
        assert_eq!(heading["fields"]["text"], "Diagnostics");
        assert!(jsonc::find(heading, "Divider").is_some());

        let perf_row = jsonc::find(&layout, "Row PerfLog").expect("Row PerfLog");
        let perf_text = jsonc::find(perf_row, "PerfLogText").expect("PerfLogText");
        let perf_toggle = jsonc::find(perf_row, "PerfLog").expect("PerfLog toggle");
        assert_eq!(perf_text["fields"]["text"], "Performance Log (perf-log.txt)");
        assert_eq!(perf_toggle["type"], "ToggleButtonWidget");
        assert_eq!(perf_toggle["fields"]["optionId"], PERF_LOG);
        assert!(perf_toggle["fields"]["tooltipString"].as_str().unwrap().contains("perf-log.txt"));

        let net_row = jsonc::find(&layout, "Row NetworkLog").expect("Row NetworkLog");
        let net_text = jsonc::find(net_row, "NetworkLogText").expect("NetworkLogText");
        let net_toggle = jsonc::find(net_row, "NetworkLog").expect("NetworkLog toggle");
        assert_eq!(net_text["fields"]["text"], "Verbose Network Log (net-log.txt)");
        assert_eq!(net_toggle["type"], "ToggleButtonWidget");
        assert_eq!(net_toggle["fields"]["optionId"], NETWORK_LOG);
        assert!(net_toggle["fields"]["tooltipString"].as_str().unwrap().contains("net-log.txt"));

        let kept = listed(vec![
            ("Row Diagnostics".into(), vec![("TextBoxWidget".into(), "Diagnostics".into(), serde_json::json!({ "$divider": {} }))]),
            ("Row PerfLog".into(), vec![("ToggleButtonWidget".into(), "PerfLog".into(), perf_toggle["fields"].clone())]),
            ("Row NetworkLog".into(), vec![("ToggleButtonWidget".into(), "NetworkLog".into(), net_toggle["fields"].clone())]),
        ]);
        let names: Vec<&str> = kept.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Row Diagnostics", "Row PerfLog", "Row NetworkLog"]);

        let (mut options, shared) = mem_options();
        options.begin_edit();
        assert!(!shared.read().unwrap().get_bool(PERF_LOG));
        assert!(!shared.read().unwrap().get_bool(NETWORK_LOG));

        {
            let mut s = shared.write().unwrap();
            s.set(PERF_LOG, Value::Bool(true));
            s.set(NETWORK_LOG, Value::Bool(true));
        }
        assert!(options.dirty());
        options.apply();
        assert!(options.last_error.is_none());
        assert!(!options.dirty());

        options.defaults(Page::Gameplay);
        assert!(!shared.read().unwrap().get_bool(PERF_LOG));
        assert!(!shared.read().unwrap().get_bool(NETWORK_LOG));

        options.discard();
        assert!(shared.read().unwrap().get_bool(PERF_LOG));
        assert!(shared.read().unwrap().get_bool(NETWORK_LOG));

        options.defaults(Page::Gameplay);
        options.reload();
        assert!(options.last_error.is_none());
        assert!(shared.read().unwrap().get_bool(PERF_LOG));
        assert!(shared.read().unwrap().get_bool(NETWORK_LOG));
    }

    #[test]
    fn diagnostics_checkbox_clicks_toggle_live_store() {
        use crate::assets::{Assets, GameReader};
        use crate::ui::{Input as FrameInput, UiState};
        use store::gameplay::ids::{NETWORK_LOG, PERF_LOG};

        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let mut fonts = crate::text::Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let (mut options, shared) = mem_options();
        options.begin_edit();

        let row_click = |row_name: &str, options: &Options, state: &mut UiState, fonts: &mut crate::text::Fonts| -> ([f32; 2], f32) {
            let input = FrameInput::default();
            let ui = Ui::new(&assets, fonts, &input, state, 1920, 1080);
            let rows = page_rows(&ui, options, GAMEPLAY);
            let diag_idx = rows.iter().position(|(name, _)| name == "Row Diagnostics").expect("Row Diagnostics listed");
            assert_eq!(rows[diag_idx + 1].0, "Row PerfLog");
            assert_eq!(rows[diag_idx + 2].0, "Row NetworkLog");
            assert!(rows[diag_idx].1[0].2.get("$divider").is_some());
            assert_eq!(assets.text(rows[diag_idx].1[0].2["text"].as_str().unwrap()), "Diagnostics");
            let index = rows.iter().position(|(name, _)| name == row_name).unwrap();
            let panel = panel_rect(&ui);
            let h = ui.px(num(Some(&assets.var("OptionsTableRowHeight"))).unwrap());
            let column = |key: &str| ui.px(num(assets.var(key).get("width")).unwrap());
            let x = panel.x + column("OptionsTableColumn1") + column("OptionsTableColumn2") * 0.5;
            let offset = (index as f32 * h).min((rows.len() as f32 * h - panel.h).max(0.));
            ([x, panel.y + (index as f32 + 0.5) * h - offset], offset)
        };

        let click_row = |row_name: &str, options: &mut Options, state: &mut UiState, fonts: &mut crate::text::Fonts| {
            let (cursor, offset) = row_click(row_name, options, state, fonts);
            state.scroll.insert(crate::ui::id(&[&format!("options/{GAMEPLAY}/scroll")]), offset);
            for down in [true, false] {
                let input = FrameInput { cursor, down, pressed: down, released: !down, dt: 1. / 60., wheel: 0 };
                let mut ui = Ui::new(&assets, fonts, &input, state, 1920, 1080);
                recording_page(&mut ui, options, GAMEPLAY);
                let _ = ui.finish();
            }
        };

        click_row("Row PerfLog", &mut options, &mut state, &mut fonts);
        assert!(shared.read().unwrap().get_bool(PERF_LOG));
        assert!(!shared.read().unwrap().get_bool(NETWORK_LOG));

        click_row("Row NetworkLog", &mut options, &mut state, &mut fonts);
        assert!(shared.read().unwrap().get_bool(PERF_LOG));
        assert!(shared.read().unwrap().get_bool(NETWORK_LOG));

        click_row("Row PerfLog", &mut options, &mut state, &mut fonts);
        assert!(!shared.read().unwrap().get_bool(PERF_LOG));
        assert!(shared.read().unwrap().get_bool(NETWORK_LOG));

        click_row("Row NetworkLog", &mut options, &mut state, &mut fonts);
        assert!(!shared.read().unwrap().get_bool(PERF_LOG));
        assert!(!shared.read().unwrap().get_bool(NETWORK_LOG));
    }
}

#[cfg(all(test, feature = "gpu"))]
#[path = "options/settings_gpu.rs"]
mod settings_gpu;
