//! Gameplay options (Gameplay page, owner ui).
//!
//! Rows (SOURCE `gameplayoptionspanelhd.json`, section `@minipanelautomap`): `Row AutomapSize` (`@AutomapSizeHD`,
//! CarouselWidget, states FullScreen / MiniMapLeft / MiniMapRight) and `Row AutomapFadeAllOpacity`
//! (`@AutomapFadeAllOpacity` "Custom Opacity", SettingsSliderWidget). Both are live: the viewer writes them into
//! automap's public `layout` / `opacity` fields each window frame, and Shift+M (the layout key) is written back.
//! The owner's code stays unchanged; its start values stay `D2R_AUTOMAP_MODE` / `D2R_AUTOMAP_OPACITY`.
//!
//! HYPOTHESIS: FullScreen = automap centre layout, MiniMapLeft / MiniMapRight = its upper left / upper right
//! layouts (the game's carousel values are not traced). `Row AutomapAutoOpen` (`@AutoMapAutoOpenLabel`, states
//! `AutomapClosed` / `AutomapOpen`, tooltip "Determines whether the automap will automatically open or close when
//! entering a game.") applies at the next start: Open = automap starts visible (`D2R_AUTOMAP=show`, exported
//! by [`exports`]; HOST POLICY: the viewer start is "entering a game"), Closed = its default. The other rows of the
//! game's page are not listed until the viewer has them.
//!
//! OP9 automap rows (automap contract; SOURCE
//! rows `Row AutomapFade` (`@AutomapFadeHD` "Automap Opacity", CarouselWidget, states No / Center / Everything /
//! Auto, message `SetFade`) and `Row CenterWhenCleared` (`@CenterWhenClearedHD`, ToggleButtonWidget, message
//! `SetCenterWhenCleared`)), both live through automap's public `fade` / `center_when_cleared`:
//! - Automap Opacity: words no / center / everything / auto = the client's setting values 0..3 (Settings.json
//!   `AutoMapFade`), default no (STATIC setting default 0, automap `Settings::NEW_PROFILE`). The owner may
//!   change its `fade` itself (the minimap remap of Center, the Fade Automap command): the viewer writes that back
//!   into the store, as the client stores it in the setting.
//! - Custom Opacity (`AutoMapFadeAllCustomOpacity`, 0..100): default 50 (STATIC setting default; was 85, the
//!   automaphd.json max preset, before the owner split the modes). A stored value is kept (a stored 85 stays 85);
//!   a document without the key takes 50, as the client's missing key. It shows only in the Everything mode (the
//!   game's tooltip: "This requires selecting Custom for the Automap Opacity option"; the No mode draws at the
//!   preset 0.85), so the new default changes nothing visible until Everything is chosen.
//! - Center When Cleared (`AutoMap Centers`, 0 / 1): default on (STATIC setting default 1).
//! Start values (env, never written): `D2R_AUTOMAP_FADE` (no | center | everything | auto | 0..3),
//! `D2R_AUTOMAP_CENTER` (0 = off). Whether the game disables the Custom Opacity slider outside Everything is
//! UNRESOLVED: the row stays enabled.
//!
//! Toggle rows of the game's page (SOURCE rows `Row CameraShake`, `Row ShowClock`, `Row LowVisionMode`,
//! `Row KeyboardQuickCastEnabled`, `Row DisplayActiveSkillBindings`; ToggleButtonWidget):
//! - Camera Shake: live, camera `shake::set_option` (read at the next shake start, as the original).
//! - Show Clock / Large Font Mode: live, drawn by the overlay (d2r_ui `hud`, the `_profilelv.json` overlay).
//! - Quick Cast Skills / Display Active Skill Bindings (OP5): stored and published ([`quick_cast`],
//!   [`skill_bindings`], and the key label of each skill slot [`skill_key`]) for the skill key and skill bar owners.
//!   Each row is listed once its owner reads its getter ([`read_by_owner`]), as Offline Difficulty Scaling.
//!   PUBLIC DOCUMENTATION (Blizzard patch 2.3 notes; Wowhead "Quick Cast and Active Skill Bindings explained"):
//!   with Quick Cast on, pressing a bound skill key uses that skill at once toward the cursor, without changing the
//!   skills on the mouse buttons; Display Active Skill Bindings shows the bound skills on a HUD bar above the skill
//!   buttons (`hudpanelhd.json` `SkillBindTemplate`, `d2r_ui::skill_binds`) and their keys.
//!   How the viewer's cast path does that is the cast owner's rule.
//! Defaults: Camera Shake on, Show Clock off, Large Font Mode off = this host's Settings.json ("Camera Shake": 1,
//! "Show Clock": 0, "Low Vision Mode": 0; the game's own defaults are HYPOTHESIS). Quick Cast off and Display Active
//! Skill Bindings on: the host file has no key for them, HOST POLICY (UNRESOLVED game default).
//!
//! Offline Difficulty Scaling (OP8, monster): SOURCE
//! `Row OfflineDifficultyScaling` (SettingsSliderWidget, `@OptionsMenuOfflineDifficultyScalingSetting`, tooltip
//! `@OptionsMenuOfflineDifficultyScalingTooltip`, message `SetOfflineDifficultyScaling`) in the game's Offline section.
//! Integer 1..8, default 1 (STATIC + OFFICIAL patch 2.3); a profile without the key = 1, so old options files keep the
//! viewer's single-player scaling. Published as [`players`] for monster (`set_players` on a change, its file);
//! start value `D2R_PLAYERS` (not an integer = 1, out of range clamped 1..8, as `/players`). The row is listed once
//! the owner reads [`players`] ([`read_by_owner`]). It is not the Viewer
//! tab Difficulty (Normal / Nightmare / Hell) and not the Bestiary difficulty selector.
use crate::{Def, Kind, Source, Store};
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Mutex;

/// Option ids (permanent document keys).
pub mod ids {
    /// automap layout (`D2R_AUTOMAP_MODE` center / left / right).
    pub const AUTOMAP_SIZE: &str = "gameplay.automap_size";
    /// automap Custom Opacity in percent (`D2R_AUTOMAP_OPACITY`, default 50 = the client's setting default;
    /// used by the Everything mode).
    pub const AUTOMAP_OPACITY: &str = "gameplay.automap_opacity";
    /// automap Automap Opacity mode ([`super::AUTOMAP_FADE`] = setting values 0..3, `D2R_AUTOMAP_FADE`); live.
    pub const AUTOMAP_FADE: &str = "gameplay.automap_fade";
    /// automap Center When Cleared (`D2R_AUTOMAP_CENTER=0` = off); live.
    pub const AUTOMAP_CENTER_WHEN_CLEARED: &str = "gameplay.automap_center_when_cleared";
    /// automap visible at the start (`D2R_AUTOMAP=show`); next start.
    pub const AUTOMAP_AUTO_OPEN: &str = "gameplay.automap_auto_open";
    /// automap Show Party (`Row ShowParty`, `AutoMap Party`, `D2R_AUTOMAP_PARTY=0` = off); live.
    pub const AUTOMAP_SHOW_PARTY: &str = "gameplay.automap_show_party";
    /// automap Show Names (`Row ShowNames`, `AutoMapPartyNames`, `D2R_AUTOMAP_NAMES=0` = off); live.
    pub const AUTOMAP_SHOW_NAMES: &str = "gameplay.automap_show_names";
    /// "Camera Shake" (camera `shake::set_option`); live.
    pub const CAMERA_SHAKE: &str = "gameplay.camera_shake";
    /// Attack Miss Indicator (retail Settings.json `Combat Feedback`, 0 = off, 1 = on).
    pub const ATTACK_MISS_INDICATOR: &str = "gameplay.attack_miss_indicator";
    /// "Show Clock" (the overlay draws the local time in the HUD warnings panel); live.
    pub const SHOW_CLOCK: &str = "gameplay.show_clock";
    /// "Large Font Mode" (Settings.json "Low Vision Mode": the `_profilelv.json` values over the HD profile); live.
    pub const LARGE_FONT: &str = "gameplay.large_font";
    /// "Quick Cast Skills" ([`super::quick_cast`] for the skill key owner).
    pub const QUICK_CAST: &str = "gameplay.quick_cast";
    /// "Display Active Skill Bindings" ([`super::skill_bindings`] for the skill bar owner).
    pub const SKILL_BINDINGS: &str = "gameplay.skill_bindings";
    /// "Offline Difficulty Scaling" = the offline player count 1..8 ([`super::players`] for monster).
    pub const OFFLINE_DIFFICULTY_SCALING: &str = "gameplay.offline_difficulty_scaling";
    /// Automatic difficulty scaling (match actual player count instead of a custom `/players 1..8` value).
    pub const DIFFICULTY_SCALING_AUTO: &str = "gameplay.difficulty_scaling_auto";
    /// The original "Color Blind Mode" (SOURCE `colorblindcalibrationpanelhd.json` carousel
    /// `ColorBlindMode`, states ColorBlindNormal / Protan / Deutran / Tritan, `SetColorBlindMode`; the game opens that
    /// panel from `Row ColorBlindCalibration` in its Accessibility section). Words = the client's values 0..3
    /// (Settings.json "Color Blind Mode"), default normal (STATIC; host: 0). Live through d2r_render
    /// `display_calibration` (LUT_COMBINE1 CB10 [35..37] simulation rows, [47].x); start `D2R_COLOR_BLIND_MODE`.
    pub const COLOR_BLIND_MODE: &str = "gameplay.color_blind_mode";
    /// The original "Color Blind Strength" (slider `ColorBlindStrength`, `SetColorBlindStrength`,
    /// `"increment": 1`), 0..100, default 100 (STATIC; host: 100). CB10 [47].y = value / 100 (no effect in Normal);
    /// start `D2R_COLOR_BLIND_STRENGTH`.
    pub const COLOR_BLIND_STRENGTH: &str = "gameplay.color_blind_strength";
    /// The original "Chat Font Size"
    /// (SOURCE `gameplayoptionspanelhd.json` `Row ChatFontSize`, carousel `@ChatFontSize`, states Small /
    /// OptionsMenuMedium / Large / ExtraLarge, `SetChatFontSize`). The state index 0..3 is stored as the number (the
    /// lobby chat reads it with `as_u64`: d2r_ui `frontend::chat::chat_font_size`, its point size from
    /// `globaldatahd.json` `chatFontSizes`). Default 1 (Medium): the root host's Settings.json "Chat Font Size": 1; the
    /// game's own default is UNRESOLVED.
    pub const CHAT_FONT_SIZE: &str = "gameplay.chat_font_size";
    /// Item Label Display mode (`hold` / `toggle` / `timed`; SOURCE `Row ItemNameDisplayMode`).
    pub const ITEM_LABEL_DISPLAY: &str = "gameplay.item_label_display";
    /// The unfiltered reveal key has its own mode, independent of Show Items.
    pub const UNFILTERED_ITEM_LABEL_DISPLAY: &str = "gameplay.unfiltered_item_label_display";
    /// Display item levels in tooltips when available.
    pub const SHOW_ITEM_LEVEL: &str = "gameplay.show_item_level";
    /// Auto-Gold Pickup toggle (`bool`, default true; SOURCE `Row AutoGold`, `@AutoGoldTextSetting`).
    pub const AUTO_GOLD_PICKUP: &str = "gameplay.auto_gold_pickup";
    /// Always show Life orb text (`bool`, default false; SOURCE `Row ShowLifeOrbText`).
    pub const SHOW_LIFE_ORB_TEXT: &str = "gameplay.show_life_orb_text";
    /// Always show Mana orb text (`bool`, default false; SOURCE `Row ShowManaOrbText`).
    pub const SHOW_MANA_ORB_TEXT: &str = "gameplay.show_mana_orb_text";
    /// Continuous melee hold-to-attack toggle (`bool`, default true).
    pub const CONTINUOUS_MELEE_ATTACK: &str = "gameplay.continuous_melee_attack";
    /// Write live frame timings and performance metrics to `perf-log.txt` (`D2R_PERF_LOG`).
    pub const PERF_LOG: &str = "gameplay.perf_log";
    /// Write detailed network, RTT, and connection diagnostics to `net-log.txt` (`D2R_NET_LOG`).
    pub const NETWORK_LOG: &str = "gameplay.network_log";
}

/// Offline Difficulty Scaling range (STATIC validator + OFFICIAL patch 2.3) and default (STATIC registration getter).
pub const PLAYERS_MIN: i64 = 1;
pub const PLAYERS_MAX: i64 = 8;

/// Effective monster difficulty scaling mode: automatic (match actual player count) or custom (`1..=8`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DifficultyScaling {
    /// Match actual player count in the game (`/players auto`, `/players 0`, `/players reset`).
    Auto,
    /// Scale monster difficulty to a custom player count (`1..=8`).
    Custom(u8),
}

/// Reads the current monster difficulty scaling mode from `s`.
pub fn difficulty_scaling(s: &Store) -> DifficultyScaling {
    if s.get_bool(ids::DIFFICULTY_SCALING_AUTO) {
        DifficultyScaling::Auto
    } else {
        DifficultyScaling::Custom(
            s.get_i64(ids::OFFLINE_DIFFICULTY_SCALING)
                .clamp(PLAYERS_MIN, PLAYERS_MAX) as u8,
        )
    }
}

/// Applies `scaling` to `s`: `Auto` enables automatic scaling while preserving the last custom slider value;
/// `Custom(n)` disables automatic scaling and sets the slider value to `n.clamp(1, 8)`.
pub fn set_difficulty_scaling(s: &mut Store, scaling: DifficultyScaling) -> bool {
    match scaling {
        DifficultyScaling::Auto => s.set(ids::DIFFICULTY_SCALING_AUTO, json!(true)),
        DifficultyScaling::Custom(n) => {
            let clamped = i64::from(n).clamp(PLAYERS_MIN, PLAYERS_MAX);
            let a = s.set(ids::DIFFICULTY_SCALING_AUTO, json!(false));
            let b = s.set(ids::OFFLINE_DIFFICULTY_SCALING, json!(clamped));
            a || b
        }
    }
}

/// Server-reported active effective player count (`1..=8`), or `0` when unknown/not in a game.
static EFFECTIVE_PLAYERS: AtomicU8 = AtomicU8::new(0);

/// Publishes the server-reported active effective player count (`1..=8`), or `0` to clear.
pub fn set_effective_players(count: u8) {
    let clamped = if (1..=8).contains(&count) { count } else { 0 };
    EFFECTIVE_PLAYERS.store(clamped, Ordering::Relaxed);
}

/// Returns the server-reported active effective player count (`1..=8`), if known.
pub fn effective_players() -> Option<u8> {
    let n = EFFECTIVE_PLAYERS.load(Ordering::Relaxed);
    (1..=8).contains(&n).then_some(n)
}

/// Explanatory row note for Gameplay difficulty scaling controls when hosted by a connected client.
pub fn note(s: &Store, id: &str) -> Option<String> {
    match id {
        ids::OFFLINE_DIFFICULTY_SCALING if s.get_bool(ids::DIFFICULTY_SCALING_AUTO) => {
            if let Some(n) = effective_players() {
                let unit = if n == 1 { "player" } else { "players" };
                Some(format!(
                    "Automatic scaling active (currently {n} {unit}); move slider to set custom /players 1-8"
                ))
            } else {
                Some("Automatic scaling active (matches actual player count); move slider to set custom /players 1-8".into())
            }
        }
        _ => None,
    }
}
/// 0 until the first [`publish`].
static PLAYERS: AtomicU8 = AtomicU8::new(0);
static PLAYERS_READ: AtomicBool = AtomicBool::new(false);
/// The count the run starts with ([`publish_start`]), handed to the owner's first read once; 0 = none (taken, or a run
/// that never published at start).
static PLAYERS_START: AtomicU8 = AtomicU8::new(0);

/// The Game Settings "Offline Difficulty Scaling" value (1..8), published by the viewer glue every frame (and by
/// `early_store` before the owners start in an unscripted windowed run). 0 = not published yet (headless runs, or a
/// scripted run before its first overlay frame): the reader then has no first value to record, so the frame order of
/// the reader and the first publish cannot turn a persisted value into a change that overrides the run's own
/// `D2R_PLAYERS` (the `sync_int` first-frame rule, HOST POLICY). Reading it marks the owner as present, which lists
/// the row ([`read_by_owner`]).
///
/// The owner records its first value as the count it started with. After [`publish_start`] that first read returns
/// the start count even when the row moved in between (an edit on the load screen or before the first monster tick),
/// so the edit arrives on the next read as a change instead of being recorded and dropped (HOST POLICY).
pub fn players() -> u8 {
    PLAYERS_READ.store(true, Ordering::Relaxed);
    match PLAYERS_START.swap(0, Ordering::Relaxed) {
        0 => PLAYERS.load(Ordering::Relaxed),
        start => start,
    }
}

/// True once the option's owner reads it (rows with the layout extension `"pendingReader"` are listed only then).
pub fn read_by_owner(id: &str) -> bool {
    match id {
        ids::OFFLINE_DIFFICULTY_SCALING => PLAYERS_READ.load(Ordering::Relaxed),
        ids::QUICK_CAST => QUICK_CAST_READ.load(Ordering::Relaxed),
        ids::SKILL_BINDINGS => SKILL_BINDINGS_READ.load(Ordering::Relaxed),
        _ => false,
    }
}

static QUICK_CAST: AtomicBool = AtomicBool::new(false);
static SKILL_BINDINGS: AtomicBool = AtomicBool::new(true);
static QUICK_CAST_READ: AtomicBool = AtomicBool::new(false);
static SKILL_BINDINGS_READ: AtomicBool = AtomicBool::new(false);
/// Number of original skill binding slots in the Controls page.
pub const SKILL_BINDING_SLOTS: usize = 16;

/// Key label of each skill slot ([`publish_skill_keys`]); None = no key bound.
static SKILL_KEYS: Mutex<[Option<String>; SKILL_BINDING_SLOTS]> = Mutex::new([const { None }; SKILL_BINDING_SLOTS]);

/// The Gameplay page "Quick Cast Skills" row: pressing a bound skill key casts the skill at once toward the cursor
/// (the game's tooltip). Published by the viewer glue every frame and by `early_store`; default off. Reading it
/// marks the cast owner as present, which lists the row.
pub fn quick_cast() -> bool {
    QUICK_CAST_READ.store(true, Ordering::Relaxed);
    QUICK_CAST.load(Ordering::Relaxed)
}

/// The Gameplay page "Display Active Skill Bindings" row: the skill tiles show their bound key (the game's
/// `HotkeyText` of `hudpanelhd.json`). Published like [`quick_cast`]; default on. Reading it (or [`skill_key`])
/// marks the skill bar owner as present, which lists the row.
pub fn skill_bindings() -> bool {
    SKILL_BINDINGS_READ.store(true, Ordering::Relaxed);
    SKILL_BINDINGS.load(Ordering::Relaxed)
}

/// Display Active Skill Bindings for the skill bar owner: the label of the key bound to skill slot `n` (1..16, the
/// Controls page commands `skill1`..`skill16`, first binding else second, the game's key name in upper case), or
/// None while the row is off, the slot has no key or the viewer glue has not published the labels yet (headless and
/// scripted runs before their first overlay frame). The viewer renumbers the slots over the working skills
/// , so which tile shows slot `n` is the bar's mapping.
pub fn skill_key(n: u8) -> Option<String> {
    if !skill_bindings() || !(1..=SKILL_BINDING_SLOTS).contains(&usize::from(n)) {
        return None;
    }
    SKILL_KEYS.lock().unwrap_or_else(|e| e.into_inner())[n as usize - 1].clone()
}

/// The viewer glue publishes the slot key labels (on a bindings change: Controls page Apply / Discard / Default).
pub fn publish_skill_keys(labels: [Option<String>; SKILL_BINDING_SLOTS]) {
    *SKILL_KEYS.lock().unwrap_or_else(|e| e.into_inner()) = labels;
}

/// Mirrors the store's values for readers outside the overlay ([`quick_cast`], [`skill_bindings`]).
pub fn publish(s: &Store) {
    QUICK_CAST.store(s.get_bool(ids::QUICK_CAST), Ordering::Relaxed);
    SKILL_BINDINGS.store(s.get_bool(ids::SKILL_BINDINGS), Ordering::Relaxed);
    PLAYERS.store(s.get_i64(ids::OFFLINE_DIFFICULTY_SCALING).clamp(PLAYERS_MIN, PLAYERS_MAX) as u8, Ordering::Relaxed);
}

/// [`publish`] at the run's start (`early_store`, before the owners start): the published player count is also the
/// count the owner starts with (the same store value, exported as `D2R_PLAYERS` unless the run sets its own, which
/// the store then shows), kept for the owner's first [`players`] read.
pub fn publish_start(s: &Store) {
    publish(s);
    PLAYERS_START.store(PLAYERS.load(Ordering::Relaxed), Ordering::Relaxed);
}

pub const AUTOMAP_SIZE: &[&str] = &["center", "left", "right"];
pub const AUTOMAP_AUTO_OPEN: &[&str] = &["closed", "open"];
/// Automap Opacity words in the order of the game's carousel states (No / Center / Everything / Auto) = the client's
/// setting values 0..3 (automap `Fade`).
pub const AUTOMAP_FADE: &[&str] = &["no", "center", "everything", "auto"];
/// Custom Opacity default (STATIC setting default 50; automap `Settings::NEW_PROFILE`).
pub const AUTOMAP_OPACITY_DEFAULT: i64 = 50;
/// perf OP4: Color Blind Mode words in the order of the game's carousel states = the client's values 0..3.
pub const COLOR_BLIND_MODE: &[&str] = &["normal", "protan", "deutan", "tritan"];
/// Item Label Display carousel words (`Hold` / `Toggle` / `Timed`).
pub const ITEM_LABEL_DISPLAY_WORDS: &[&str] = &["hold", "toggle", "timed"];

/// Env spellings of the owner: automap reads `D2R_AUTOMAP` = show (visible) / 0 (feature off) / anything
/// else (hidden). Only `show` maps to a row value; `0` keeps the row at its default (the feature is off this run).
pub fn alias(id: &str, w: &str) -> Option<&'static str> {
    match (id, w) {
        (ids::AUTOMAP_AUTO_OPEN, "show") => Some("open"),
        (ids::AUTOMAP_AUTO_OPEN, "1" | "on" | "hide") => Some("closed"),
        // automap `Fade::parse` also takes the setting values 0..3 and classic "yes"
        (ids::AUTOMAP_FADE, "0") => Some("no"),
        (ids::AUTOMAP_FADE, "1") => Some("center"),
        (ids::AUTOMAP_FADE, "2" | "yes") => Some("everything"),
        (ids::AUTOMAP_FADE, "3") => Some("auto"),
        // display_calibration takes the client's values 0..3
        (ids::COLOR_BLIND_MODE, n) => n.parse::<usize>().ok().and_then(|i| COLOR_BLIND_MODE.get(i).copied()),
        _ => None,
    }
}

/// The stored value in the owner's env syntax; `None` = the owner's default.
pub fn env_value(id: &str, v: &serde_json::Value) -> Option<String> {
    if id == ids::OFFLINE_DIFFICULTY_SCALING {
        return v.as_i64().map(|n| n.clamp(PLAYERS_MIN, PLAYERS_MAX).to_string());
    }
    // Color Blind rows in display_calibration's env syntax (mode 0..3, strength 0..100)
    if id == ids::COLOR_BLIND_MODE {
        return v.as_str().and_then(|w| COLOR_BLIND_MODE.iter().position(|m| *m == w)).map(|i| i.to_string());
    }
    if id == ids::COLOR_BLIND_STRENGTH {
        return v.as_i64().map(|n| n.to_string());
    }
    (id == ids::AUTOMAP_AUTO_OPEN && v.as_str() == Some("open")).then(|| "show".to_string())
}

/// (env variable, value) for the next-start gameplay rows the options file sets and the run's environment does not
/// (the automap size / opacity mode / Custom Opacity / Center When Cleared rows are live and export nothing). The
/// live Color Blind rows export their start value (perf OP4: the display reads it at its first frame, then the
/// rows drive it live, the Sharpening pattern).
pub fn exports(s: &Store) -> Vec<(&'static str, String)> {
    defs()
        .iter()
        .filter(|d| [ids::AUTOMAP_AUTO_OPEN, ids::OFFLINE_DIFFICULTY_SCALING, ids::COLOR_BLIND_MODE, ids::COLOR_BLIND_STRENGTH].contains(&d.id) && s.source(d.id) == Source::Stored)
        .filter_map(|d| Some((d.env?, env_value(d.id, &s.get(d.id))?)))
        .collect()
}

pub fn defs() -> Vec<Def> {
    vec![
        Def { id: ids::AUTOMAP_SIZE, kind: Kind::Word(AUTOMAP_SIZE), default: json!("center"), env: Some("D2R_AUTOMAP_MODE") },
        Def { id: ids::AUTOMAP_FADE, kind: Kind::Word(AUTOMAP_FADE), default: json!("no"), env: Some("D2R_AUTOMAP_FADE") },
        Def { id: ids::AUTOMAP_OPACITY, kind: Kind::Int { min: 0, max: 100 }, default: json!(AUTOMAP_OPACITY_DEFAULT), env: Some("D2R_AUTOMAP_OPACITY") },
        Def { id: ids::AUTOMAP_CENTER_WHEN_CLEARED, kind: Kind::Bool, default: json!(true), env: Some("D2R_AUTOMAP_CENTER") },
        Def { id: ids::AUTOMAP_AUTO_OPEN, kind: Kind::Word(AUTOMAP_AUTO_OPEN), default: json!("closed"), env: Some("D2R_AUTOMAP") },
        Def { id: ids::AUTOMAP_SHOW_PARTY, kind: Kind::Bool, default: json!(true), env: Some("D2R_AUTOMAP_PARTY") },
        Def { id: ids::AUTOMAP_SHOW_NAMES, kind: Kind::Bool, default: json!(true), env: Some("D2R_AUTOMAP_NAMES") },
        Def { id: ids::CAMERA_SHAKE, kind: Kind::Bool, default: json!(true), env: None },
        Def { id: ids::ATTACK_MISS_INDICATOR, kind: Kind::Bool, default: json!(false), env: None },
        Def { id: ids::SHOW_CLOCK, kind: Kind::Bool, default: json!(false), env: None },
        Def { id: ids::LARGE_FONT, kind: Kind::Bool, default: json!(false), env: None },
        Def { id: ids::QUICK_CAST, kind: Kind::Bool, default: json!(false), env: None },
        Def { id: ids::SKILL_BINDINGS, kind: Kind::Bool, default: json!(true), env: None },
        Def { id: ids::OFFLINE_DIFFICULTY_SCALING, kind: Kind::Int { min: PLAYERS_MIN, max: PLAYERS_MAX }, default: json!(1), env: Some("D2R_PLAYERS") },
        Def { id: ids::DIFFICULTY_SCALING_AUTO, kind: Kind::Bool, default: json!(true), env: None },
        // STATIC descriptors (mode 0..3 default 0, strength 0..100 default 100; host Settings.json 0 / 100)
        Def { id: ids::COLOR_BLIND_MODE, kind: Kind::Word(COLOR_BLIND_MODE), default: json!("normal"), env: Some("D2R_COLOR_BLIND_MODE") },
        Def { id: ids::COLOR_BLIND_STRENGTH, kind: Kind::Int { min: 0, max: 100 }, default: json!(100), env: Some("D2R_COLOR_BLIND_STRENGTH") },
        // Chat Font Size 0..3 (host Settings.json 1)
        Def { id: ids::CHAT_FONT_SIZE, kind: Kind::Int { min: 0, max: 3 }, default: json!(1), env: None },
        // Item Label Display (`hold` / `toggle` / `timed`), live in d2r-client.
        Def { id: ids::ITEM_LABEL_DISPLAY, kind: Kind::Word(ITEM_LABEL_DISPLAY_WORDS), default: json!("hold"), env: None },
        Def { id: ids::UNFILTERED_ITEM_LABEL_DISPLAY, kind: Kind::Word(ITEM_LABEL_DISPLAY_WORDS), default: json!("hold"), env: None },
        // Auto-Gold Pickup (`Row AutoGold`), live in d2r-client.
        Def { id: ids::SHOW_ITEM_LEVEL, kind: Kind::Bool, default: json!(true), env: None },
        Def { id: ids::AUTO_GOLD_PICKUP, kind: Kind::Bool, default: json!(true), env: None },
        Def { id: ids::SHOW_LIFE_ORB_TEXT, kind: Kind::Bool, default: json!(false), env: None },
        Def { id: ids::SHOW_MANA_ORB_TEXT, kind: Kind::Bool, default: json!(false), env: None },
        Def { id: ids::CONTINUOUS_MELEE_ATTACK, kind: Kind::Bool, default: json!(true), env: None },
        Def { id: ids::PERF_LOG, kind: Kind::Bool, default: json!(false), env: Some("D2R_PERF_LOG") },
        Def { id: ids::NETWORK_LOG, kind: Kind::Bool, default: json!(false), env: Some("D2R_NET_LOG") },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MemBackend, Source, Store, DOC};

    fn store(doc: Option<&str>, env: &[(&str, &str)]) -> Store {
        let mut b = MemBackend::default();
        if let Some(d) = doc {
            b.docs.insert(DOC.into(), d.into());
        }
        let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Store::load(Box::new(b), move |k| env.iter().find(|(e, _)| e == k).map(|(_, v)| v.clone()))
    }

    /// The getters' values and their owner-read flags are process-wide: every test that publishes or reads them holds
    /// this guard, which also returns them to a fresh process's state (nothing published, no owner has read, no start
    /// count). Without it a test that reads [`quick_cast`] first lists that row for the next one, and two
    /// tests in parallel publish over each other's values.
    fn process_wide() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for read in [&PLAYERS_READ, &QUICK_CAST_READ, &SKILL_BINDINGS_READ] {
            read.store(false, Ordering::Relaxed);
        }
        PLAYERS.store(0, Ordering::Relaxed);
        PLAYERS_START.store(0, Ordering::Relaxed);
        QUICK_CAST.store(false, Ordering::Relaxed);
        SKILL_BINDINGS.store(true, Ordering::Relaxed);
        publish_skill_keys(Default::default());
        guard
    }

    /// The two tests of the process-wide getters pass in either order in one process (int: the toggle rows first
    /// failed the player count's `!read_by_owner(QUICK_CAST)`).
    #[test]
    fn process_wide_getter_tests_pass_in_either_order() {
        toggle_rows_publish();
        offline_difficulty_scaling_publish();
        toggle_rows_publish();
    }

    /// OP8: 1..8, default 1 (a profile without the key = 1), D2R_PLAYERS clamped like /players, exported when stored,
    /// published for monster; reading it lists the row.
    #[test]
    fn offline_difficulty_scaling_is_the_player_count() {
        offline_difficulty_scaling_publish();
    }

    fn offline_difficulty_scaling_publish() {
        use ids::OFFLINE_DIFFICULTY_SCALING as P;
        let _process_wide = process_wide();
        let s = store(Some(r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.camera_shake":false}}"#), &[]);
        assert_eq!(s.get(P), json!(1), "an old profile without the key = 1");
        assert!(exports(&s).is_empty());
        for (raw, n) in [("3", 3), ("12", 8), ("0", 1), ("-4", 1), ("x", 1), ("", 1)] {
            assert_eq!(store(None, &[("D2R_PLAYERS", raw)]).get(P), json!(n), "D2R_PLAYERS={raw}");
        }
        let s = store(Some(r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.offline_difficulty_scaling":5}}"#), &[]);
        assert_eq!(exports(&s), vec![("D2R_PLAYERS", "5".to_string())]);
        assert!(exports(&store(Some(r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.offline_difficulty_scaling":5}}"#), &[("D2R_PLAYERS", "2")])).is_empty(), "the run's variable wins");
        publish(&s);
        assert_eq!(players(), 5);
        assert!(read_by_owner(P) && !read_by_owner(ids::QUICK_CAST));
        publish(&store(None, &[]));
        assert_eq!(players(), 1);
        // An edit before the owner's first read (load screen / before the first monster tick): the first read still
        // returns the start count the owner began with, the next read the edit; then the latest value as usual.
        // (one test: the values are process-wide, `process_wide`)
        let start = store(Some(r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.offline_difficulty_scaling":3}}"#), &[]);
        publish_start(&start);
        let mut edited = store(Some(r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.offline_difficulty_scaling":3}}"#), &[]);
        edited.set(P, 4.into());
        publish(&edited);
        publish(&edited);
        assert_eq!(players(), 3, "the first read: the start count");
        assert_eq!(players(), 4, "then the edit");
        assert_eq!(players(), 4);
        edited.set(P, 6.into());
        publish(&edited);
        assert_eq!(players(), 6, "later edits as before");
        // a start publish without an edit: the first read equals the latest
        publish_start(&start);
        assert_eq!((players(), players()), (3, 3));
    }

    #[test]
    fn attack_miss_indicator_uses_the_gameplay_store_lifecycle() {
        use ids::{ATTACK_MISS_INDICATOR as MISS, CAMERA_SHAKE};

        let mut s = store(Some(r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.camera_shake":false}}"#), &[]);
        assert_eq!((s.get(MISS), s.source(MISS)), (json!(false), Source::Default));
        assert!(!s.set(MISS, json!(1)), "viewer document uses a boolean");
        assert!(s.set(MISS, json!(true)));
        s.reload().unwrap();
        assert!(!s.get_bool(MISS), "unsaved changes are discarded");
        assert!(s.set(MISS, json!(true)));
        s.save().unwrap();
        s.reload().unwrap();
        assert_eq!((s.get(MISS), s.source(MISS)), (json!(true), Source::Stored));
        let saved = s.snapshot();
        assert!(s.set_default(MISS));
        s.restore(&saved);
        assert!(s.get_bool(MISS), "restore returns to the applied value");
        assert!(s.set_default(MISS));
        s.save().unwrap();
        s.reload().unwrap();
        assert_eq!((s.get(MISS), s.source(MISS)), (json!(false), Source::Default));
        assert!(!s.get_bool(CAMERA_SHAKE));
    }

    #[test]
    fn automap_options_keep_the_owners_defaults_and_env() {
        let s = store(None, &[]);
        assert_eq!((s.get(ids::AUTOMAP_SIZE), s.get(ids::AUTOMAP_OPACITY)), (json!("center"), json!(50)), "Custom Opacity: the client's new-profile 50");
        let s = store(Some(r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.automap_size":"right","gameplay.automap_opacity":40}}"#), &[("D2R_AUTOMAP_MODE", "LEFT")]);
        assert_eq!(s.get(ids::AUTOMAP_SIZE), json!("left"), "the run's env wins (automap reads it lower-cased)");
        assert_eq!(s.source(ids::AUTOMAP_SIZE), Source::Env);
        assert_eq!((s.get(ids::AUTOMAP_OPACITY), s.source(ids::AUTOMAP_OPACITY)), (json!(40), Source::Stored));
        // out of range is refused: the owner clamps its own env, the store keeps its default
        assert_eq!(store(None, &[("D2R_AUTOMAP_OPACITY", "250")]).source(ids::AUTOMAP_OPACITY), Source::Default);
    }

    /// OP9: Automap Opacity no / center / everything / auto (default no), Custom Opacity default 50 with a stored 85
    /// kept, Center When Cleared default on; the owner's env spellings; live rows export nothing.
    #[test]
    fn automap_opacity_mode_and_center_when_cleared_rows() {
        use ids::{AUTOMAP_CENTER_WHEN_CLEARED as C, AUTOMAP_FADE as F, AUTOMAP_OPACITY as O};
        let s = store(None, &[]);
        assert_eq!((s.get(F), s.get(O), s.get(C)), (json!("no"), json!(50), json!(true)), "the client's new-profile settings");
        let old = r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.automap_opacity":85}}"#;
        let s = store(Some(old), &[]);
        assert_eq!((s.get(O), s.source(O)), (json!(85), Source::Stored), "a stored 85 stays 85");
        assert_eq!(s.get(F), json!("no"));
        let doc = r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.automap_fade":"everything","gameplay.automap_opacity":30,"gameplay.automap_center_when_cleared":false}}"#;
        let s = store(Some(doc), &[]);
        assert_eq!((s.get(F), s.get(O), s.get(C)), (json!("everything"), json!(30), json!(false)));
        assert!(exports(&s).is_empty(), "live rows export nothing");
        for (raw, w) in [("auto", "auto"), ("CENTER", "center"), ("2", "everything"), ("0", "no"), ("3", "auto")] {
            let e = store(None, &[("D2R_AUTOMAP_FADE", raw)]);
            assert_eq!((e.get(F), e.source(F)), (json!(w), Source::Env), "D2R_AUTOMAP_FADE={raw}");
        }
        assert_eq!(store(Some(doc), &[("D2R_AUTOMAP_FADE", "custom")]).source(F), Source::Stored, "not a mode: ignored");
        let e = store(None, &[("D2R_AUTOMAP_CENTER", "0")]);
        assert_eq!((e.get(C), e.source(C)), (json!(false), Source::Env));
        // a word outside the carousel in the document is not taken: the default stays
        let bad = r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.automap_fade":"custom"}}"#;
        assert_eq!(store(Some(bad), &[]).get(F), json!("no"));
    }

    #[test]
    fn automap_auto_open_exports_show_only_when_stored_open() {
        assert_eq!(store(None, &[]).get(ids::AUTOMAP_AUTO_OPEN), json!("closed"));
        assert!(exports(&store(None, &[])).is_empty());
        let open = r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.automap_auto_open":"open"}}"#;
        assert_eq!(exports(&store(Some(open), &[])), vec![("D2R_AUTOMAP", "show".to_string())]);
        // D2R_AUTOMAP=0 (feature off) is no row value: the store keeps the file's value; early_store skips every
        // variable the run sets itself, so the run's 0 wins
        assert_eq!(store(Some(open), &[("D2R_AUTOMAP", "0")]).get(ids::AUTOMAP_AUTO_OPEN), json!("open"));
        assert_eq!(store(None, &[("D2R_AUTOMAP", "show")]).get(ids::AUTOMAP_AUTO_OPEN), json!("open"));
        let size = r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.automap_size":"left"}}"#;
        assert!(exports(&store(Some(size), &[])).is_empty(), "live rows export nothing");
    }

    #[test]
    fn automap_show_party_names_and_yes_fade_alias_persist() {
        use ids::{AUTOMAP_FADE as F, AUTOMAP_SHOW_NAMES as N, AUTOMAP_SHOW_PARTY as P};
        let mut s = store(None, &[]);
        assert!(s.get_bool(P), "Show Party defaults ON");
        assert!(s.get_bool(N), "Show Names defaults ON");
        assert_eq!(alias(F, "yes"), Some("everything"));
        let env_yes = store(None, &[("D2R_AUTOMAP_FADE", "yes")]);
        assert_eq!((env_yes.get(F), env_yes.source(F)), (json!("everything"), Source::Env));
        assert!(s.set(P, json!(false)));
        assert!(s.set(N, json!(false)));
        assert!(exports(&s).is_empty(), "Show Party / Show Names are live rows");
        s.save().unwrap();
        s.reload().unwrap();
        assert!(!s.get_bool(P) && !s.get_bool(N), "Show Party / Show Names persist");
        s.set_default(P);
        s.set_default(N);
        assert!(s.get_bool(P) && s.get_bool(N));
    }

    #[test]
    fn toggle_rows_default_to_the_host_settings_and_publish() {
        toggle_rows_publish();
    }

    fn toggle_rows_publish() {
        let _process_wide = process_wide();
        let s = store(None, &[]);
        let on = |id| s.get_bool(id);
        assert_eq!([on(ids::CAMERA_SHAKE), on(ids::SHOW_CLOCK), on(ids::LARGE_FONT), on(ids::QUICK_CAST), on(ids::SKILL_BINDINGS)], [true, false, false, false, true]);
        let doc = r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.quick_cast":true,"gameplay.skill_bindings":false}}"#;
        assert!(!read_by_owner(ids::QUICK_CAST) && !read_by_owner(ids::SKILL_BINDINGS), "not listed before an owner reads");
        publish(&store(Some(doc), &[]));
        assert!(quick_cast() && !skill_bindings());
        assert!(read_by_owner(ids::QUICK_CAST) && read_by_owner(ids::SKILL_BINDINGS), "reading lists the rows");
        let mut keys: [Option<String>; SKILL_BINDING_SLOTS] = Default::default();
        keys[0] = Some("1".into());
        keys[7] = Some("MOUSE 4".into());
        keys[15] = Some("MOUSE 5".into());
        publish_skill_keys(keys);
        assert_eq!((skill_key(1), skill_key(16)), (None, None), "row off: no labels");
        publish(&s);
        assert!(!quick_cast() && skill_bindings());
        assert_eq!((skill_key(1), skill_key(2), skill_key(8), skill_key(0), skill_key(9)), (Some("1".into()), None, Some("MOUSE 4".into()), None, None));
        assert_eq!((skill_key(16), skill_key(17)), (Some("MOUSE 5".into()), None));
        assert!(exports(&store(Some(doc), &[])).is_empty(), "live rows export nothing");
        // older documents keep their saved values (no migration: the ids are unchanged)
        let old = store(Some(r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.quick_cast":true}}"#), &[]);
        assert_eq!((old.get_bool(ids::QUICK_CAST), old.source(ids::QUICK_CAST), old.get_bool(ids::SKILL_BINDINGS)), (true, Source::Stored, true));
    }

    /// perf OP4: Color Blind rows default normal / 100 (the client's descriptors); an older document without the keys
    /// keeps every stored value and reads the defaults; stored values export in the display's env syntax (0..3, 0..100);
    /// the env takes the client's numbers.
    #[test]
    fn color_blind_rows_keep_saved_values_and_export_the_display_syntax() {
        use ids::{COLOR_BLIND_MODE as M, COLOR_BLIND_STRENGTH as S};
        let s = store(None, &[]);
        assert_eq!((s.get(M), s.get(S)), (json!("normal"), json!(100)));
        assert!(exports(&s).is_empty(), "defaults export nothing: the display stays neutral");
        let old = r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.automap_opacity":85,"gameplay.camera_shake":false}}"#;
        let s = store(Some(old), &[]);
        assert_eq!((s.get(ids::AUTOMAP_OPACITY), s.get(ids::CAMERA_SHAKE)), (json!(85), json!(false)), "saved values kept");
        assert_eq!((s.source(M), s.source(S)), (Source::Default, Source::Default));
        let doc = r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.color_blind_mode":"deutan","gameplay.color_blind_strength":40}}"#;
        let s = store(Some(doc), &[]);
        assert_eq!(exports(&s), vec![("D2R_COLOR_BLIND_MODE", "2".to_string()), ("D2R_COLOR_BLIND_STRENGTH", "40".to_string())]);
        let s = store(Some(doc), &[("D2R_COLOR_BLIND_MODE", "3")]);
        assert_eq!((s.get(M), s.source(M)), (json!("tritan"), Source::Env));
        for (i, w) in COLOR_BLIND_MODE.iter().enumerate() {
            assert_eq!(env_value(M, &json!(w)), Some(i.to_string()));
            assert_eq!(alias(M, &i.to_string()), Some(*w));
        }
    }

    #[test]
    fn unfiltered_label_mode_round_trips_independently() {
        use ids::{ITEM_LABEL_DISPLAY as ORDINARY, UNFILTERED_ITEM_LABEL_DISPLAY as REVEAL};
        let mut s = store(None, &[]);
        assert!(s.set(ORDINARY, json!("toggle")));
        assert_eq!(s.get(REVEAL), json!("hold"));
        assert!(s.set(REVEAL, json!("timed")));
        assert!(!s.set(REVEAL, json!("invalid")));
        s.save().unwrap();
        s.set_default(REVEAL);
        assert_eq!(s.get(REVEAL), json!("hold"));
        s.reload().unwrap();
        assert_eq!(s.get(REVEAL), json!("timed"));
        assert_eq!(s.get(ORDINARY), json!("toggle"));
    }

    #[test]
    fn auto_gold_pickup_defaults_true_and_persists() {
        use ids::AUTO_GOLD_PICKUP as AG;
        let mut s = store(None, &[]);
        assert!(s.get_bool(AG), "Auto-Gold Pickup defaults ON");
        assert_eq!(s.source(AG), Source::Default);
        s.set(AG, json!(false));
        assert!(!s.get_bool(AG));
        assert!(exports(&s).is_empty(), "live option exports nothing");
        s.save().unwrap();
        s.reload().unwrap();
        assert!(!s.get_bool(AG), "saved Auto-Gold Pickup persists across reload");
        s.set_default(AG);
        assert!(s.get_bool(AG), "Default restores Auto-Gold Pickup ON");
    }

    #[test]
    fn orb_text_options_default_false_and_persist() {
        use ids::{SHOW_LIFE_ORB_TEXT as LIFE, SHOW_MANA_ORB_TEXT as MANA};
        let mut s = store(None, &[]);
        assert!(!s.get_bool(LIFE) && !s.get_bool(MANA));
        assert_eq!((s.source(LIFE), s.source(MANA)), (Source::Default, Source::Default));
        assert!(s.set(LIFE, json!(true)));
        assert!(s.set(MANA, json!(true)));
        assert!(exports(&s).is_empty(), "live options export nothing");
        s.save().unwrap();
        s.reload().unwrap();
        assert!(s.get_bool(LIFE) && s.get_bool(MANA));
        s.set_default(LIFE);
        s.set_default(MANA);
        assert!(!s.get_bool(LIFE) && !s.get_bool(MANA));
    }

    #[test]
    fn difficulty_scaling_toggles_between_auto_and_custom_and_persists() {
        use ids::{DIFFICULTY_SCALING_AUTO as AUTO, OFFLINE_DIFFICULTY_SCALING as PLAYERS};

        let mut s = store(None, &[]);
        let _process_wide = process_wide();
        set_effective_players(0);
        assert!(s.get_bool(AUTO), "automatic scaling defaults ON");
        assert_eq!(difficulty_scaling(&s), DifficultyScaling::Auto);
        assert_eq!(effective_players(), None);
        assert!(note(&s, PLAYERS).is_some_and(|n| n.contains("matches actual player count")));

        set_effective_players(3);
        assert_eq!(effective_players(), Some(3));
        assert!(note(&s, PLAYERS).is_some_and(|n| n.contains("currently 3 players")));
        set_effective_players(0);

        // Switch to custom /players 5 -> auto turns off, slider = 5.
        assert!(set_difficulty_scaling(&mut s, DifficultyScaling::Custom(5)));
        assert!(!s.get_bool(AUTO));
        assert_eq!(s.get_i64(PLAYERS), 5);
        assert_eq!(difficulty_scaling(&s), DifficultyScaling::Custom(5));
        assert_eq!(note(&s, PLAYERS), None);

        // Re-enable automatic scaling -> auto turns on while preserving last custom slider value (5).
        assert!(set_difficulty_scaling(&mut s, DifficultyScaling::Auto));
        assert!(s.get_bool(AUTO));
        assert_eq!(s.get_i64(PLAYERS), 5);
        assert_eq!(difficulty_scaling(&s), DifficultyScaling::Auto);

        // Unchecking automatic scaling restores Custom(5).
        assert!(s.set(AUTO, json!(false)));
        assert_eq!(difficulty_scaling(&s), DifficultyScaling::Custom(5));

        // Out-of-range custom values clamp to 1..=8.
        set_difficulty_scaling(&mut s, DifficultyScaling::Custom(0));
        assert_eq!(difficulty_scaling(&s), DifficultyScaling::Custom(1));
        set_difficulty_scaling(&mut s, DifficultyScaling::Custom(99));
        assert_eq!(difficulty_scaling(&s), DifficultyScaling::Custom(8));

        // Save and reload preserves custom scaling.
        s.save().unwrap();
        s.reload().unwrap();
        assert_eq!(difficulty_scaling(&s), DifficultyScaling::Custom(8));
        assert!(!s.get_bool(AUTO));
    }

    #[test]
    fn continuous_melee_attack_defaults_true_and_uses_store_lifecycle() {
        use ids::{CAMERA_SHAKE, CONTINUOUS_MELEE_ATTACK as CMA};

        let fresh = store(None, &[]);
        assert_eq!((fresh.get(CMA), fresh.source(CMA)), (json!(true), Source::Default));
        assert!(exports(&fresh).is_empty(), "live option exports nothing");

        let mut s = store(
            Some(r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.camera_shake":false}}"#),
            &[],
        );
        assert_eq!((s.get(CMA), s.source(CMA)), (json!(true), Source::Default));
        assert!(!s.set(CMA, json!(0)), "only booleans are accepted");

        assert!(s.set(CMA, json!(false)));
        assert!(!s.get_bool(CMA));
        s.reload().unwrap();
        assert_eq!((s.get(CMA), s.source(CMA)), (json!(true), Source::Default));

        assert!(s.set(CMA, json!(false)));
        assert!(exports(&s).is_empty(), "live option exports nothing when stored false");
        s.save().unwrap();
        s.reload().unwrap();
        assert_eq!((s.get(CMA), s.source(CMA)), (json!(false), Source::Stored));

        let saved = s.snapshot();
        assert!(s.set_default(CMA));
        assert!(s.get_bool(CMA));
        s.restore(&saved);
        assert!(!s.get_bool(CMA));

        let explicit_true = store(
            Some(r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.continuous_melee_attack":true}}"#),
            &[],
        );
        assert_eq!((explicit_true.get(CMA), explicit_true.source(CMA)), (json!(true), Source::Stored));
        assert!(exports(&explicit_true).is_empty(), "live option exports nothing when stored true");

        assert!(s.set(CMA, json!(true)));
        s.save().unwrap();
        s.reload().unwrap();
        assert_eq!((s.get(CMA), s.source(CMA)), (json!(true), Source::Default));
        assert!(!s.get_bool(CAMERA_SHAKE));
    }

    #[test]
    fn diagnostics_log_options_default_false_env_override_persist_and_reset() {
        use ids::{NETWORK_LOG as NET, PERF_LOG as PERF};

        let mut s = store(None, &[]);
        assert!(!s.get_bool(PERF) && !s.get_bool(NET));
        assert_eq!((s.source(PERF), s.source(NET)), (Source::Default, Source::Default));

        let env_on = store(None, &[("D2R_PERF_LOG", "1"), ("D2R_NET_LOG", "true")]);
        assert!(env_on.get_bool(PERF) && env_on.get_bool(NET));
        assert_eq!((env_on.source(PERF), env_on.source(NET)), (Source::Env, Source::Env));

        let env_off = store(
            Some(r#"{"format":"d2rvs-options","version":2,"options":{"gameplay.perf_log":true,"gameplay.network_log":true}}"#),
            &[("D2R_PERF_LOG", "0"), ("D2R_NET_LOG", "false")],
        );
        assert!(!env_off.get_bool(PERF) && !env_off.get_bool(NET));
        assert_eq!((env_off.source(PERF), env_off.source(NET)), (Source::Env, Source::Env));

        assert!(s.set(PERF, json!(true)));
        assert!(s.set(NET, json!(true)));
        assert!(exports(&s).is_empty(), "live diagnostics toggles export nothing");
        s.save().unwrap();
        let saved_doc = s.read_doc(DOC).unwrap().expect("options.json written");
        let fresh = store(Some(&saved_doc), &[]);
        assert!(fresh.get_bool(PERF) && fresh.get_bool(NET));
        assert_eq!((fresh.source(PERF), fresh.source(NET)), (Source::Stored, Source::Stored));

        s.reload().unwrap();
        assert!(s.get_bool(PERF) && s.get_bool(NET));

        assert!(s.set_default(PERF));
        assert!(s.set_default(NET));
        assert!(!s.get_bool(PERF) && !s.get_bool(NET));
        s.save().unwrap();
        s.reload().unwrap();
        assert!(!s.get_bool(PERF) && !s.get_bool(NET));
        assert_eq!((s.source(PERF), s.source(NET)), (Source::Default, Source::Default));
    }
}
