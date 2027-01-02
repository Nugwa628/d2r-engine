//! automap (order s): the name labels of ground items and the Show Items key ("Alt highlight"). Pure layout and
//! drawing. The host passes the labels of the ground items the world renderer drew in this frame (text, title colour,
//! drawn box); this module never projects a world position, so the renderer's box stays the one authoritative
//! projection. The host takes the press (`d2r-client` `ground_pick`, `window`).
//!
//! # Installed evidence (CPU read 2026-11-27, local extract of the installed UI)
//!
//! - `_profilehd.json` `TooltipStyle`:
//!   - `fontStyle` `$FontColorWhite`, `$TooltipFontSize`, centred, `newlineHandling` `reversed`;
//!   - `inGameTargetPadding [7, 1, 7, 1]`;
//!   - `inGameBackgroundColor [0, 0, 0, 0.6]` ("This color is used for in-game tooltip label backgrounds");
//!   - `inGameShowItemsSelectedBackgroundColor [0, 0.25, 0.5, 1.0]` ("This color is used for the show items selected
//!     label background");
//!   - `centeredOnAnchor true`, `drawBorder false`;
//!   - the quality colours ([`Tint`]; the title rule is `item_title`).
//! - `gameplayoptionspanelhd.json` `Row ItemNameDisplayMode`: text `@CfgShowItems`, carousel states
//!   `ItemDisplayHold`, `ItemDisplayToggle`, `ItemDisplayTimed`, message `SetItemNameDisplayMode`. The same states for
//!   `Row UnfilteredItemNameDisplayMode` (`@CfgShowItemsUnfiltered`). ui.json: "Item Label Display", "Hold" /
//!   "Toggle" / "Timed"; tooltip "Adjust the behavior of the 'Show Items\non Ground' button when pressed.".
//!   ui-controller.json: `SkillNameShowItems` "Show Items", `SkillDescShowItems` "Toggle Item Labels".
//! - Key file command 37 = Show Items, `asd.key` 0x12 (Alt) in slot 1 and 0x101 in slot 0 (MEASURED, the game's
//!   command index table). 0x101 = mouse button 4 is the
//!   `game_keys` HYPOTHESIS; the host wires keyboard keys only.
//! - This host's `Settings.json`: `"Item Name Display": 1` (MEASURED). HYPOTHESIS: the value is the carousel index
//!   (0 Hold, 1 Toggle, 2 Timed), as the automap carousels store theirs.
//!
//! # Rules
//!
//! - **Public documentation** (classic.battle.net Lord of Destruction controls page): "Hold down the Alt key to
//!   highlight any items"; "Click on the name (or the item itself) to pick it up". Blizzard technical alpha notes
//!   (2021, official news): item names can be toggled with a press, or keep the original press and hold.
//! - **Hold**: the labels of all drawn items show while a bound Show Items key is down.
//! - **Toggle**: each press flips them; off at every window start (community report: the toggle is off again in a new
//!   game; Blizzard forum, not source-verified).
//! - **Timed**: "Mix between Hold, and Toggle - Causes the items to show up when hitting the
//!   hotkey. After a few seconds, the item display goes away." (Maxroll "Tips & Tricks", Game Settings > Gameplay >
//!   Item Label Display; community guide). A press shows every label; they stay while the key is held and for
//!   [`TIMED_SECS_DEFAULT`] after the press; a new press restarts the time. Duration: exactly 10 s after pressing the
//!   Show Items hotkey (user retail measurement 2026-12-08, human observation; Round 68c, was a 3 s HOST POLICY).
//!   Whether a long hold keeps them past it is UNRESOLVED (`D2R_TIMED_LABEL_SECS` overrides the duration).
//! - **Without Show Items** only the label of the item under the pointer shows (HYPOTHESIS, classic play knowledge).
//! - **Colour and look**: the title colour of the name, `inGameTargetPadding`, `inGameBackgroundColor`; under Show
//!   Items the label under the pointer takes `inGameShowItemsSelectedBackgroundColor`. HYPOTHESIS: `inGameTarget*` is
//!   the world label variant of the tooltip (the installed comment names only the backgrounds).
//! - **Place**: centred over the top edge of the drawn box (`centeredOnAnchor`, [`crate::item_tooltip::place`]),
//!   kept inside the output. HYPOTHESIS for the anchor point.
//! - **Order and press**: back to front by the item's draw depth, so a label in front is drawn last and takes the
//!   pointer ([`label_under`]). Labels draw under the HUD and the panels ([`paint`] `under`); a covered pointer gives
//!   no label hit (the host passes `None`).
//!
//! # UNRESOLVED
//!
//! - The original stacking of overlapping labels (classic labels move apart); here they overlap and the front one
//!   wins.
//! - The cap on the number of labels shown (players report one; no figure read).
//! - Show Items (Unfiltered) and the loot filter; the mouse button binding.
//! - Gold and quantity text in a label; the label hover sound.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;

use crate::assets::Assets;
use crate::bindings::game_keys::GameKeys;
use crate::bindings::{Input, VK_CTRLS, VK_SHIFTS};
use crate::draw::Rect;
use crate::item_tooltip::{self, Line, Look, Tint};
use crate::jsonc::{color_of, num};
use crate::text::{HAlign, Style, VAlign};
use crate::ui::Ui;

/// The key file command id of Show Items (MEASURED, module note).
pub const SHOW_ITEMS_COMMAND: u32 = 37;
/// The original Show Items keys ([`GameKeys::defaults`] names command 37 with them): Alt (0x12, `asd.key` slot 1) and
/// 0x101 (slot 0; mouse button 4, HYPOTHESIS).
pub const SHOW_ITEMS_DEFAULT: [Option<Input>; 2] = [Some(Input::Key(0x12)), Some(Input::Mouse(4))];
/// The Show Items keys: the key file's command 37 (the defaults name it, so an unbound record stays unbound).
pub fn show_items_keys(keys: &GameKeys) -> [Option<Input>; 2] {
    keys.by_id(SHOW_ITEMS_COMMAND)
}

/// The `Settings.json` key of the Item Label Display option (MEASURED on this host).
pub const SETTING_KEY: &str = "Item Name Display";

/// The Item Label Display option (`ItemNameDisplayMode` carousel states, in installed order).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LabelMode {
    #[default]
    Hold,
    Toggle,
    Timed,
}

impl LabelMode {
    /// The stored setting value as the carousel index (HYPOTHESIS); a missing or unknown value is Hold, the first state
    /// and the classic behavior.
    pub fn from_setting(v: Option<i64>) -> Self {
        match v {
            Some(1) => LabelMode::Toggle,
            Some(2) => LabelMode::Timed,
            _ => LabelMode::Hold,
        }
    }

    /// The mode in a `Settings.json` document.
    pub fn from_settings_json(bytes: &[u8]) -> Self {
        let v = serde_json::from_slice::<Value>(bytes).ok();
        Self::from_setting(v.as_ref().and_then(|v| v.get(SETTING_KEY)).and_then(Value::as_i64))
    }

    /// The mode in `saved_games/Settings.json` (the folder `game_keys::default_saved_games_dir` names); Hold when the
    /// file is missing or unreadable.
    pub fn load(saved_games: &Path) -> Self {
        std::fs::read(saved_games.join("Settings.json")).map(|b| Self::from_settings_json(&b)).unwrap_or_default()
    }

    /// Parse Options store `gameplay.item_label_display` word (`hold` / `toggle` / `timed`).
    pub fn from_option_word(word: &str) -> Self {
        match word {
            "toggle" => LabelMode::Toggle,
            "timed" => LabelMode::Timed,
            _ => LabelMode::Hold,
        }
    }
}

/// Read the reveal mode from the same store as the window's Gameplay panel.
pub fn unfiltered_mode_from(store: &crate::options::store::Shared) -> LabelMode {
    use crate::options::store::gameplay::ids::UNFILTERED_ITEM_LABEL_DISPLAY;
    store.read().ok().and_then(|s| {
        s.get(UNFILTERED_ITEM_LABEL_DISPLAY).as_str().map(LabelMode::from_option_word)
    }).unwrap_or_default()
}

/// Live reveal mode for hosts using the process-wide options store.
pub fn unfiltered_mode() -> LabelMode {
    crate::options::store::global().map(unfiltered_mode_from).unwrap_or_default()
}

/// The keyboard and side-mouse state of the Show Items binding between frames: the inputs held and press counts
/// since the last frame. The host feeds every key and mouse 3/4/5 event (press, repeat and release) and clears it
/// on focus loss.
#[derive(Clone, Debug, Default)]
pub struct ShowItemsKeys {
    down: BTreeSet<u16>,
    press_counts: BTreeMap<u16, u32>,
    shift_press_counts: BTreeMap<u16, u32>,
    ctrl_press_counts: BTreeMap<u16, u32>,
    mouse_down: BTreeSet<u8>,
    mouse_press_counts: BTreeMap<u8, u32>,
}

impl ShowItemsKeys {
    fn shift_down(&self) -> bool {
        self.down.iter().any(|vk| VK_SHIFTS.contains(vk))
    }

    fn ctrl_down(&self) -> bool {
        self.down.iter().any(|vk| VK_CTRLS.contains(vk))
    }

    /// A key event of virtual key `vk`; a repeat of a held key is no new press.
    pub fn key(&mut self, vk: u16, down: bool) {
        if !down {
            self.down.remove(&vk);
        } else if self.down.insert(vk) {
            *self.press_counts.entry(vk).or_insert(0) += 1;
            let shift = self.shift_down();
            let ctrl = self.ctrl_down();
            if shift && !ctrl && !VK_SHIFTS.contains(&vk) {
                *self.shift_press_counts.entry(vk).or_insert(0) += 1;
            } else if ctrl && !shift && !VK_CTRLS.contains(&vk) {
                *self.ctrl_press_counts.entry(vk).or_insert(0) += 1;
            }
        }
    }

    /// Restore a held key without changing any presses queued for this frame.
    pub fn restore_held_key(&mut self, vk: u16) {
        self.down.insert(vk);
    }

    /// A mouse button event (3 middle, 4 back, 5 forward); a repeat of a held button is no new press.
    pub fn mouse(&mut self, button: u8, down: bool) {
        if !down {
            self.mouse_down.remove(&button);
        } else if self.mouse_down.insert(button) {
            *self.mouse_press_counts.entry(button).or_insert(0) += 1;
        }
    }

    /// Focus lost: keys or mouse buttons released outside the window are not reported.
    pub fn clear(&mut self) {
        self.down.clear();
        self.press_counts.clear();
        self.shift_press_counts.clear();
        self.ctrl_press_counts.clear();
        self.mouse_down.clear();
        self.mouse_press_counts.clear();
    }

    /// Release held keys that the OS reports as up (recovers missed `WM_SYSKEYUP` / `WM_KEYUP` on Alt).
    pub fn resync_keys(&mut self, mut os_down: impl FnMut(u16) -> Option<bool>) -> Vec<u16> {
        let lost: Vec<u16> = self.down.iter().copied().filter(|&vk| os_down(vk) == Some(false)).collect();
        for vk in &lost {
            self.down.remove(vk);
        }
        lost
    }

    /// Release held mouse buttons that the OS reports as up.
    pub fn resync_mouse(&mut self, mut os_down: impl FnMut(u8) -> Option<bool>) -> Vec<u8> {
        let lost: Vec<u8> = self.mouse_down.iter().copied().filter(|&b| os_down(b) == Some(false)).collect();
        for b in &lost {
            self.mouse_down.remove(b);
        }
        lost
    }

    fn take_counts(&mut self, bound: [Option<Input>; 2]) -> (bool, u32) {
        let mut held = false;
        let mut presses = 0u32;
        let shift = self.shift_down();
        let ctrl = self.ctrl_down();
        for input in bound.into_iter().flatten() {
            match input {
                Input::Key(vk) => {
                    held |= self.down.contains(&vk);
                    presses = presses.saturating_add(self.press_counts.remove(&vk).unwrap_or(0));
                }
                Input::ShiftKey(vk) => {
                    held |= self.down.contains(&vk) && shift && !ctrl;
                    presses = presses.saturating_add(self.shift_press_counts.remove(&vk).unwrap_or(0));
                }
                Input::CtrlKey(vk) => {
                    held |= self.down.contains(&vk) && ctrl && !shift;
                    presses = presses.saturating_add(self.ctrl_press_counts.remove(&vk).unwrap_or(0));
                }
                Input::Mouse(b) => {
                    held |= self.mouse_down.contains(&b);
                    presses = presses.saturating_add(self.mouse_press_counts.remove(&b).unwrap_or(0));
                }
                _ => {}
            }
        }
        self.press_counts.clear();
        self.shift_press_counts.clear();
        self.ctrl_press_counts.clear();
        self.mouse_press_counts.clear();
        (held, presses)
    }

    /// (held, pressed since the last call) for the bound keys or mouse buttons; the presses are taken.
    pub fn take(&mut self, bound: [Option<Input>; 2]) -> (bool, bool) {
        let (held, presses) = self.take_counts(bound);
        (held, presses > 0)
    }

    /// Mode-aware take: in `LabelMode::Toggle`, two rapid presses between frames cancel each other cleanly
    /// instead of collapsing into a single toggle; in `Hold`/`Timed`, any press edge counts.
    pub fn take_for_mode(&mut self, bound: [Option<Input>; 2], mode: LabelMode) -> (bool, bool) {
        let (held, presses) = self.take_counts(bound);
        let pressed = match mode {
            LabelMode::Toggle => presses % 2 == 1,
            LabelMode::Hold | LabelMode::Timed => presses > 0,
        };
        (held, pressed)
    }
}

/// How long Timed labels stay after a press: 10 s (user retail measurement 2026-12-08).
pub const TIMED_SECS_DEFAULT: f32 = 10.0;

/// The Timed duration: `D2R_TIMED_LABEL_SECS` (a finite value >= 0) or [`TIMED_SECS_DEFAULT`].
pub fn timed_secs() -> f32 {
    static SECS: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *SECS.get_or_init(|| std::env::var("D2R_TIMED_LABEL_SECS").ok().and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v >= 0.).unwrap_or(TIMED_SECS_DEFAULT))
}

/// Whether the labels of all drawn ground items show (module rules).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShowItems {
    pub mode: LabelMode,
    toggled: bool,
    /// Timed: seconds the labels still stay after the last press.
    timed_left: f32,
}

impl ShowItems {
    pub fn new(mode: LabelMode) -> Self {
        ShowItems { mode, toggled: false, timed_left: 0. }
    }

    /// Apply an Options menu `Item Label Display` mode change live on the same frame.
    pub fn set_mode(&mut self, mode: LabelMode) {
        if self.mode != mode {
            self.mode = mode;
            if mode != LabelMode::Toggle {
                self.toggled = false;
            }
            self.timed_left = 0.;
        }
    }

    /// One frame: `held` = a bound key is down, `pressed` = it went down since the last frame. Returns whether all
    /// labels show this frame.
    pub fn update(&mut self, held: bool, pressed: bool) -> bool {
        self.update_timed(held, pressed, 0., timed_secs())
    }

    /// [`Self::update`] with the frame time: Timed shows the labels for `secs` after a press (module rules).
    pub fn update_timed(&mut self, held: bool, pressed: bool, dt: f32, secs: f32) -> bool {
        match self.mode {
            LabelMode::Hold => held,
            LabelMode::Timed => {
                if pressed {
                    self.timed_left = secs;
                } else {
                    self.timed_left = (self.timed_left - dt.max(0.)).max(0.);
                }
                held || self.timed_left > 0.
            }
            LabelMode::Toggle => {
                if pressed {
                    self.toggled = !self.toggled;
                }
                self.toggled
            }
        }
    }
}

/// The installed look of a ground label.
#[derive(Clone, Debug)]
pub struct LabelLook {
    /// font and quality colours (`TooltipStyle`)
    pub tip: Look,
    /// `inGameTargetPadding`, layout units (left, top, right, bottom)
    pub padding: [f32; 4],
    /// `inGameBackgroundColor`
    pub background: [f32; 4],
    /// `inGameShowItemsSelectedBackgroundColor`
    pub selected: [f32; 4],
}

impl LabelLook {
    /// The label look of the active profile. A missing member keeps the tooltip's own value and is reported.
    pub fn from_assets(a: &Assets) -> Self {
        let tip = Look::from_assets(a);
        let base = a.var("TooltipStyle");
        let missing = |what: &str| a.missing.borrow_mut().push(format!("ground labels: TooltipStyle {what} unresolved, tooltip value kept"));
        let padding = match base.get("inGameTargetPadding").and_then(Value::as_array) {
            Some(p) if p.len() == 4 && p.iter().all(|v| v.as_f64().is_some()) => [0, 1, 2, 3].map(|i| num(p.get(i)).unwrap_or(0.)),
            _ => {
                missing("inGameTargetPadding");
                tip.padding
            }
        };
        let background = color_of(base.get("inGameBackgroundColor")).unwrap_or_else(|| {
            missing("inGameBackgroundColor");
            tip.background
        });
        let selected = color_of(base.get("inGameShowItemsSelectedBackgroundColor")).unwrap_or_else(|| {
            missing("inGameShowItemsSelectedBackgroundColor");
            background
        });
        LabelLook { tip, padding, background, selected }
    }
}

/// One ground item that may get a label: drawn this frame, with a resolved name.
#[derive(Clone, Debug, PartialEq)]
pub struct GroundLabel<K> {
    pub key: K,
    pub text: String,
    /// the name's title colour
    pub tint: Tint,
    /// the box the renderer drew this frame (output pixels)
    pub bounds: Rect,
    /// the item's draw depth (larger = in front)
    pub depth: f32,
}

/// A label laid out this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed<K> {
    pub key: K,
    pub rect: Rect,
}

/// The labels that show, back to front: all with `show_all`, else only the label of `hovered` (the item under the
/// pointer). Equal depths keep the input order.
pub fn shown<K: Copy + PartialEq>(labels: &[GroundLabel<K>], show_all: bool, hovered: Option<K>) -> Vec<&GroundLabel<K>> {
    let mut out: Vec<&GroundLabel<K>> =
        labels.iter().filter(|l| !l.text.trim().is_empty() && (show_all || Some(l.key) == hovered)).collect();
    out.sort_by(|a, b| a.depth.total_cmp(&b.depth));
    out
}

/// Retail-style vertical stacking and overflow
/// culling for ground item labels so crowded piles stay readable without overlapping. Off: `D2R_UI_GROUND_LABEL_STACK=0`.
pub fn label_stack_on() -> bool {
    std::env::var_os("D2R_UI_GROUND_LABEL_STACK").is_none_or(|v| v != "0")
}

/// Vertical gap in output pixels between stacked ground item labels.
const STACK_GAP_PX: f32 = 2.0;
/// Maximum simultaneously shown ground labels in a crowded pile (matches classic/D2R 32-label cap).
const MAX_VISIBLE_LABELS: usize = 32;

fn rects_overlap(a: Rect, b: Rect, pad_x: f32, pad_y: f32) -> bool {
    a.w > 0.
        && a.h > 0.
        && b.w > 0.
        && b.h > 0.
        && a.x < b.x + b.w + pad_x
        && a.x + a.w + pad_x > b.x
        && a.y < b.y + b.h + pad_y
        && a.y + a.h + pad_y > b.y
}

fn resolve_vertical_up(mut r: Rect, accepted: &[Rect], y_min: f32) -> Option<Rect> {
    for _ in 0..=accepted.len() {
        let blocker = accepted
            .iter()
            .filter(|b| rects_overlap(r, **b, 1.0, STACK_GAP_PX - 0.1))
            .map(|b| b.y)
            .reduce(f32::min);
        let Some(top) = blocker else {
            return (r.y >= y_min).then_some(r);
        };
        r.y = top - r.h - STACK_GAP_PX;
        if r.y < y_min {
            return None;
        }
    }
    None
}

fn resolve_vertical_down(mut r: Rect, accepted: &[Rect], y_max: f32) -> Option<Rect> {
    for _ in 0..=accepted.len() {
        let blocker = accepted
            .iter()
            .filter(|b| rects_overlap(r, **b, 1.0, STACK_GAP_PX - 0.1))
            .map(|b| b.y + b.h)
            .reduce(f32::max);
        let Some(bottom) = blocker else {
            return (r.y + r.h <= y_max).then_some(r);
        };
        r.y = bottom + STACK_GAP_PX;
        if r.y + r.h > y_max {
            return None;
        }
    }
    None
}

fn place_in_viewport(anchor: Rect, text_w: f32, rows: usize, line_h: f32, pad_px: [f32; 4], viewport: Rect) -> Rect {
    let local = Rect::new(anchor.x - viewport.x, anchor.y - viewport.y, anchor.w, anchor.h);
    let r = item_tooltip::place(local, text_w, rows, line_h, pad_px, viewport.w, viewport.h);
    Rect::new(r.x + viewport.x, r.y + viewport.y, r.w, r.h)
}

/// Like [`layout_with`], clamping all placed labels strictly inside `viewport`.
pub fn layout_in_viewport<K: Copy>(
    labels: &[&GroundLabel<K>],
    measure: impl Fn(&str) -> f32,
    line_h: f32,
    pad_px: [f32; 4],
    viewport: Rect,
) -> Vec<Placed<K>> {
    let mut placed: Vec<Placed<K>> = labels
        .iter()
        .map(|l| {
            let rows: Vec<&str> = l.text.split('\n').collect();
            let w = rows.iter().map(|r| measure(&strip_codes(r))).fold(0f32, f32::max);
            Placed { key: l.key, rect: place_in_viewport(l.bounds, w, rows.len(), line_h, pad_px, viewport) }
        })
        .collect();
    if placed.len() <= 1 || !label_stack_on() {
        return placed;
    }
    let y_min = viewport.y + 6.0f32.min(viewport.h);
    let y_max = (viewport.y + viewport.h * 0.87).max(y_min + line_h + pad_px[1] + pad_px[3]).min(viewport.bottom());
    let x_margin = 4.0f32.min(viewport.w);
    let mut accepted: Vec<Rect> = Vec::with_capacity(placed.len().min(MAX_VISIBLE_LABELS));
    // Process front-to-back so closest items keep their anchor and excess labels stack or cull cleanly.
    for i in (0..placed.len()).rev() {
        if accepted.len() >= MAX_VISIBLE_LABELS {
            placed[i].rect = Rect::new(0., 0., 0., 0.);
            continue;
        }
        let mut base = placed[i].rect;
        if base.y + base.h > y_max {
            base.y = (y_max - base.h).max(y_min);
        }
        if base.y < y_min {
            base.y = y_min;
        }
        let chosen = resolve_vertical_up(base, &accepted, y_min)
            .or_else(|| resolve_vertical_down(base, &accepted, y_max))
            .or_else(|| {
                let step = (base.w + 6.0).max(40.0);
                let x_lo = (viewport.x + x_margin).min((viewport.right() - base.w).max(viewport.x));
                let x_hi = (viewport.right() - base.w - x_margin).max(x_lo);
                for sign in [-1.0f32, 1.0, -2.0, 2.0] {
                    let nx = (base.x + sign * step).clamp(x_lo, x_hi);
                    let cand = Rect::new(nx, base.y, base.w, base.h);
                    if let Some(r) = resolve_vertical_up(cand, &accepted, y_min)
                        .or_else(|| resolve_vertical_down(cand, &accepted, y_max))
                    {
                        return Some(r);
                    }
                }
                None
            });
        match chosen {
            Some(r) => {
                placed[i].rect = r;
                accepted.push(r);
            }
            None => {
                placed[i].rect = Rect::new(0., 0., 0., 0.);
            }
        }
    }
    placed
}

/// The label rectangles for `labels` (from [`shown`]) with a text measure inside `[0..out[0], 0..out[1]]`.
pub fn layout_with<K: Copy>(
    labels: &[&GroundLabel<K>],
    measure: impl Fn(&str) -> f32,
    line_h: f32,
    pad_px: [f32; 4],
    out: [f32; 2],
) -> Vec<Placed<K>> {
    layout_in_viewport(labels, measure, line_h, pad_px, Rect::new(0., 0., out[0], out[1]))
}

/// [`layout_in_viewport`] with the installed font of `look` on `ui`.
pub fn layout<K: Copy>(ui: &Ui<'_>, look: &LabelLook, labels: &[&GroundLabel<K>]) -> Vec<Placed<K>> {
    let style = font_for(ui, look);
    let line_h = ui.line_h(&style);
    layout_in_viewport(labels, |s| ui.text_width(s, &style), line_h, pad_px(ui, look), ui.viewport())
}

/// The label under the pointer: the last placed (front) one containing it. `None` cursor (over a panel, the HUD or
/// outside the window): none.
pub fn label_under<K: Copy>(placed: &[Placed<K>], cursor: Option<[f32; 2]>) -> Option<K> {
    let c = cursor?;
    placed.iter().rev().find(|p| p.rect.contains(c)).map(|p| p.key)
}

/// Draws the labels (same order as `placed`) and moves their quads to index `under` of the draw list, so everything
/// drawn after that mark (HUD, belt, panels) stays above them. `selected`: the label that takes the selected
/// background (only under Show Items).
pub fn paint<K: Copy + PartialEq>(
    ui: &mut Ui<'_>,
    look: &LabelLook,
    labels: &[&GroundLabel<K>],
    placed: &[Placed<K>],
    selected: Option<K>,
    under: usize,
) {
    let start = ui.list.quads.len();
    let style = font_for(ui, look);
    let line_h = ui.line_h(&style);
    let pad = pad_px(ui, look);
    let s = ui.scale;
    let mut unresolved = Vec::new();
    for (l, p) in labels.iter().zip(placed) {
        if p.rect.w <= 0. || p.rect.h <= 0. {
            continue;
        }
        let bg = if Some(l.key) == selected { look.selected } else { look.background };
        ui.list.rect(p.rect, bg);
        let lines = [Line::new(l.text.as_str(), l.tint)];
        for (i, (row, tint)) in item_tooltip::rows(&lines).iter().enumerate() {
            let runs = item_tooltip::chat_runs(row, look.tip.color(*tint), &look.tip, &mut unresolved);
            let widths: Vec<f32> = runs.iter().map(|(t, _)| ui.text_width(t, &style)).collect();
            let total: f32 = widths.iter().sum();
            let mut x = p.rect.x + pad[0] + (p.rect.w - pad[0] - pad[2] - total) * 0.5;
            let y = p.rect.y + pad[1] + line_h * i as f32;
            for ((text, color), w) in runs.iter().zip(&widths) {
                let st = Style { color: *color, ..style };
                ui.fonts.draw(&mut ui.list, text, &st, Rect::new(x, y, *w + 1., line_h), s);
                x += *w;
            }
        }
    }
    let under = under.min(start);
    let added = ui.list.quads.len() - start;
    ui.list.quads[under..].rotate_right(added);
    if !unresolved.is_empty() {
        unresolved.sort_unstable();
        unresolved.dedup();
        ui.assets.missing.borrow_mut().push(format!("ground labels: colour codes {unresolved:?} unresolved, colour kept"));
    }
}

fn hd_ratio(ui: &Ui<'_>) -> f32 {
    ui.mode.layout_height() / crate::ui::LAYOUT_HEIGHT
}

fn font_for(ui: &Ui<'_>, look: &LabelLook) -> Style {
    let ratio = hd_ratio(ui);
    let mut style = look.tip.font.align(HAlign::Left, VAlign::Center);
    style.size *= ratio;
    if let Some((c, off)) = style.shadow {
        style.shadow = Some((c, [off[0] * ratio, off[1] * ratio]));
    }
    style
}

fn pad_px(ui: &Ui<'_>, look: &LabelLook) -> [f32; 4] {
    let ratio = hd_ratio(ui);
    look.padding.map(|p| ui.px(p * ratio))
}

/// The text of a row without its inline colour codes (`ÿc` and `|cAARRGGBB` / `|r`, matching `item_tooltip::chat_runs`).
fn strip_codes(mut rest: &str) -> String {
    let mut out = String::new();
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("ÿc") {
            let Some(code) = after.chars().next() else { break };
            rest = &after[code.len_utf8()..];
            continue;
        }
        if (rest.starts_with("|c") || rest.starts_with("|C"))
            && rest.get(2..10).is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            rest = &rest[10..];
            continue;
        }
        if rest.starts_with("|r") || rest.starts_with("|R") {
            rest = &rest[2..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jsonc::{parse, Profile};
    use std::collections::HashMap;

    /// AUTHORED profile with the installed member names and values.
    fn look() -> (Assets, LabelLook) {
        let profile = Profile::from_value(
            parse(
                r#"{ "FontColorWhite": { "r": 240, "g": 240, "b": 240, "a": 255 }, "FontColorBlue": { "r": 110, "g": 110, "b": 255, "a": 255 },
                "FontColorGold": { "r": 199, "g": 179, "b": 119, "a": 255 }, "FontColorGrey": { "r": 99, "g": 99, "b": 99, "a": 255 },
                "TooltipFontSize": 36,
                "TooltipStyle": { "fontStyle": { "fontColor": "$FontColorWhite", "pointSize": "$TooltipFontSize", "alignment": { "h": "center", "v": "center" } },
                    "padding": [ 20, 12, 20, 12 ], "inGameTargetPadding": [ 7, 1, 7, 1 ], "backgroundColor": [ 0, 0, 0, 0.75 ],
                    "inGameBackgroundColor": [ 0, 0, 0, 0.6 ], "inGameShowItemsSelectedBackgroundColor": [ 0, 0.25, 0.5, 1.0 ],
                    "DefaultColor": "$FontColorWhite", "MagicColor": "$FontColorBlue",
                    "UniqueColor": "$FontColorGold", "SocketedColor": "$FontColorGrey" } }"#,
            )
            .unwrap(),
        );
        let a = Assets::synthetic(profile, Vec::new(), HashMap::new());
        let l = LabelLook::from_assets(&a);
        (a, l)
    }

    fn label(key: u32, text: &str, x: f32, depth: f32) -> GroundLabel<u32> {
        GroundLabel { key, text: text.into(), tint: Tint::Default, bounds: Rect::new(x, 500., 40., 30.), depth }
    }

    #[test]
    fn the_look_reads_the_in_game_members_and_reports_missing_ones() {
        let (a, l) = look();
        assert_eq!(l.padding, [7., 1., 7., 1.]);
        assert_eq!(l.background, [0., 0., 0., 0.6]);
        assert_eq!(l.selected, [0., 0.25, 0.5, 1.0]);
        assert_eq!(l.tip.font.size, 36.);
        assert!(!a.missing.borrow().iter().any(|m| m.starts_with("ground labels")));
        let bare = Assets::synthetic(
            Profile::from_value(parse(r#"{ "TooltipStyle": { "padding": [ 20, 12, 20, 12 ], "backgroundColor": [ 0, 0, 0, 0.75 ] } }"#).unwrap()),
            Vec::new(),
            HashMap::new(),
        );
        let l = LabelLook::from_assets(&bare);
        assert_eq!((l.padding, l.background, l.selected), ([20., 12., 20., 12.], [0., 0., 0., 0.75], [0., 0., 0., 0.75]));
        let notes = bare.missing.borrow();
        for m in ["inGameTargetPadding", "inGameBackgroundColor", "inGameShowItemsSelectedBackgroundColor"] {
            assert!(notes.iter().any(|n| n.contains(m)), "{m}");
        }
    }

    #[test]
    fn restored_key_holds_without_a_press_in_any_label_mode() {
        let duplicate = [Some(Input::Key(0x41)); 2];
        for mode in [LabelMode::Hold, LabelMode::Timed, LabelMode::Toggle] {
            for (vk, bound) in [(0x12, SHOW_ITEMS_DEFAULT), (0x41, duplicate)] {
                let mut keys = ShowItemsKeys::default();
                let mut labels = ShowItems::new(mode);
                keys.key(vk, true);
                keys.clear(); // Focus was lost before the press reached a frame.
                keys.restore_held_key(vk);
                keys.restore_held_key(vk);
                keys.key(vk, true); // A further down while held is not a new edge.
                let (held, pressed) = keys.take_for_mode(bound, mode);
                assert_eq!((held, pressed), (true, false));
                assert_eq!(labels.update_timed(held, pressed, 0., 4.), mode != LabelMode::Toggle);
                keys.key(vk, false);
                let (held, pressed) = keys.take_for_mode(bound, mode);
                assert_eq!((held, pressed), (false, false));
                assert!(!labels.update_timed(held, pressed, 0.25, 4.));

                keys.restore_held_key(vk);
                keys.key(vk, false); // Released before the first restored draw.
                assert_eq!(keys.take_for_mode(bound, mode), (false, false));
                keys.key(vk, true);
                keys.key(vk, false);
                assert_eq!(keys.take_for_mode(bound, mode), (false, true));
                assert_eq!(keys.take_for_mode(bound, mode), (false, false));
            }
        }
    }

    #[test]
    fn restored_key_preserves_the_existing_toggle_and_timer_deadline() {
        for mode in [LabelMode::Toggle, LabelMode::Timed] {
            let mut keys = ShowItemsKeys::default();
            let mut labels = ShowItems::new(mode);
            let mut frame = |keys: &mut ShowItemsKeys, dt| {
                let (held, pressed) = keys.take_for_mode(SHOW_ITEMS_DEFAULT, mode);
                labels.update_timed(held, pressed, dt, 4.)
            };
            keys.key(0x12, true);
            assert!(frame(&mut keys, 0.));
            keys.clear();
            assert!(frame(&mut keys, 1.));
            keys.restore_held_key(0x12);
            assert!(frame(&mut keys, 1.));
            keys.key(0x12, false);
            assert!(frame(&mut keys, 1.));
            assert_eq!(frame(&mut keys, 1.), mode == LabelMode::Toggle);
        }
    }

    #[test]
    fn restored_key_preserves_pending_keyboard_and_mouse_counts() {
        let mut keys = ShowItemsKeys::default();
        for vk in [0x12, 0x41] {
            keys.key(vk, true);
            keys.key(vk, false);
        }
        keys.mouse(4, true);
        keys.mouse(4, false);
        keys.restore_held_key(0x12);
        // Inspect the same pending frame under different bindings. Parity alone
        // cannot distinguish two retained taps from both counts being erased.
        let alt = Some(Input::Key(0x12));
        let other = Some(Input::Key(0x41));
        let mouse = Some(Input::Mouse(4));
        for (bound, expected) in [
            ([alt, alt], (true, 1)),
            ([mouse, mouse], (false, 1)),
            ([alt, other], (true, 2)),
            ([alt, mouse], (true, 2)),
        ] {
            let mut snapshot = keys.clone();
            assert_eq!(snapshot.take_counts(bound), expected);
            assert_eq!(snapshot.take_counts(bound), (expected.0, 0));
        }
        assert_eq!(keys.resync_keys(|_| Some(false)), vec![0x12]);
        assert_eq!(keys.take_for_mode([alt, alt], LabelMode::Toggle), (false, true));
        keys.restore_held_key(0x12);
        keys.mouse(4, true);
        keys.clear();
        assert_eq!(keys.take_for_mode(SHOW_ITEMS_DEFAULT, LabelMode::Timed), (false, false));
    }

    #[test]
    fn keyboard_label_visibility_is_independent_of_frame_grouping() {
        let visible = |mode, groups: &[usize]| {
            let mut keys = ShowItemsKeys::default();
            let mut labels = ShowItems::new(mode);
            let mut shown = false;
            for &taps in groups {
                for _ in 0..taps {
                    keys.key(0x12, true);
                    keys.key(0x12, true); // repeat
                    keys.key(0x12, false);
                }
                let (held, pressed) = keys.take_for_mode(SHOW_ITEMS_DEFAULT, labels.mode);
                shown = labels.update_timed(held, pressed, 0.016, 10.0);
            }
            shown
        };
        assert!(!visible(LabelMode::Hold, &[2]));
        assert!(visible(LabelMode::Timed, &[2]));
        assert!(visible(LabelMode::Toggle, &[1]));
        assert!(!visible(LabelMode::Toggle, &[2]));
        assert!(!visible(LabelMode::Toggle, &[1, 1]));
        assert!(visible(LabelMode::Toggle, &[3]));
    }

    #[test]
    fn show_items_toggle_counts_a_key_once_even_in_both_slots() {
        use crate::bindings::game_keys::{KeyFile, Record};
        let bindings = |second: u16| {
            let mut keys = GameKeys::defaults();
            keys.apply_key_file(&KeyFile {
                header: 0x25,
                records: vec![
                    Record { command: SHOW_ITEMS_COMMAND, code: 0x41, slot: 1 },
                    Record { command: SHOW_ITEMS_COMMAND, code: second, slot: 0 },
                ],
            });
            show_items_keys(&keys)
        };
        let mut keys = ShowItemsKeys::default();
        for key in [0x41, 0x42] {
            keys.key(key, true);
            keys.key(key, false);
        }
        assert_eq!(keys.take_for_mode(bindings(0x42), LabelMode::Toggle), (false, false));
        let duplicate = bindings(0x41);
        keys.key(0x41, true);
        keys.clear();
        assert_eq!(keys.take_for_mode(duplicate, LabelMode::Toggle), (false, false));
        keys.key(0x41, true);
        let mut labels = ShowItems::new(LabelMode::Toggle);
        let (held, pressed) = keys.take_for_mode(duplicate, labels.mode);
        assert!(held);
        assert!(labels.update_timed(held, pressed, 0.016, 10.0), "one physical press toggles once");
        assert_eq!(keys.take_for_mode(duplicate, labels.mode), (true, false));
    }

    #[test]
    fn duplicate_mouse_slots_count_each_tap_once() {
        let mut keys = ShowItemsKeys::default();
        let both = [Some(Input::Mouse(4)); 2];
        for taps in 1..=3 {
            for _ in 0..taps {
                keys.mouse(4, true);
                keys.mouse(4, false);
            }
            assert_eq!(keys.take_for_mode(both, LabelMode::Toggle), (false, taps % 2 == 1));
        }
        // A keyboard code and mouse button with the same number remain separate inputs.
        keys.key(4, true);
        keys.mouse(4, true);
        let mixed = [Some(Input::Key(4)), Some(Input::Mouse(4))];
        assert_eq!(keys.take_for_mode(mixed, LabelMode::Toggle), (true, false));
    }

    #[test]
    fn the_setting_selects_hold_toggle_or_timed_and_the_key_state_follows_the_bindings() {
        assert_eq!(LabelMode::from_settings_json(br#"{ "Item Name Display": 1, "Show Clock": 0 }"#), LabelMode::Toggle);
        assert_eq!(LabelMode::from_settings_json(br#"{ "Item Name Display": 2 }"#), LabelMode::Timed);
        assert_eq!(LabelMode::from_settings_json(br#"{ "Item Name Display": 0 }"#), LabelMode::Hold);
        assert_eq!(LabelMode::from_settings_json(b"{}"), LabelMode::Hold);
        assert_eq!(LabelMode::from_settings_json(b"not json"), LabelMode::Hold);

        // The Show Items keys: the defaults name command 37, else the key file's record (also unbound).
        use crate::bindings::game_keys::parse_key_file;
        assert_eq!(GameKeys::defaults().by_id(SHOW_ITEMS_COMMAND), SHOW_ITEMS_DEFAULT);
        assert_eq!(show_items_keys(&GameKeys::defaults()), SHOW_ITEMS_DEFAULT);
        let file = |code: u16| {
            let mut b = 0x25u16.to_le_bytes().to_vec();
            for (code, slot) in [(code, 1u32), (0xffff, 0)] {
                b.extend(37u32.to_le_bytes());
                b.extend(code.to_le_bytes());
                b.extend(slot.to_le_bytes());
            }
            let mut k = GameKeys::defaults();
            k.apply_key_file(&parse_key_file(&b).unwrap());
            k
        };
        assert_eq!(show_items_keys(&file(0x41)), [Some(Input::Key(0x41)), None]);
        assert_eq!(show_items_keys(&file(0xffff)), [None, None], "unbound by the player");

        let mut keys = ShowItemsKeys::default();
        let alt = SHOW_ITEMS_DEFAULT;
        assert_eq!(keys.take(alt), (false, false));
        keys.key(0x12, true);
        assert_eq!(keys.take(alt), (true, true), "the press edge");
        keys.key(0x12, true);
        assert_eq!(keys.take(alt), (true, false), "a repeat is no new press");
        keys.key(0x41, true);
        assert_eq!(keys.take([Some(Input::Key(0x41)), None]), (true, true), "a rebound key");
        keys.key(0x12, false);
        assert_eq!(keys.take(alt), (false, false));
        keys.key(0x12, true);
        keys.clear();
        assert_eq!(keys.take(alt), (false, false), "focus loss");
        assert_eq!(keys.take([None, Some(Input::Mouse(4))]), (false, false), "mouse bindings are not wired");
        // Shift and Ctrl chord bindings require their modifier to be held and do not fire on plain key presses.
        let shift_q = [Some(Input::ShiftKey(0x51)), None];
        let ctrl_q = [Some(Input::CtrlKey(0x51)), None];
        keys.key(0x51, true);
        assert_eq!(keys.take(shift_q), (false, false), "plain Q does not fire Shift+Q");
        assert_eq!(keys.take(ctrl_q), (false, false), "plain Q does not fire Ctrl+Q");
        keys.key(0x51, false);
        keys.key(0x10, true);
        keys.key(0x51, true);
        assert_eq!(keys.take(shift_q), (true, true), "Shift+Q fires Shift chord");
        assert_eq!(keys.take(ctrl_q), (false, false), "Shift+Q does not fire Ctrl chord");
        keys.clear();
        keys.key(0x11, true);
        keys.key(0x51, true);
        assert_eq!(keys.take(ctrl_q), (true, true), "Ctrl+Q fires Ctrl chord");
        keys.clear();

        let mut hold = ShowItems::new(LabelMode::Hold);
        assert_eq!([hold.update(true, true), hold.update(true, false), hold.update(false, false)], [true, true, false]);
        let mut toggle = ShowItems::new(LabelMode::Toggle);
        assert!(!toggle.update(false, false), "off at the start");
        assert_eq!([toggle.update(true, true), toggle.update(false, false), toggle.update(true, true), toggle.update(false, false)], [true, true, false, false]);
        // A Timed tap keeps the labels for the duration after the press, then they go.
        let mut timed = ShowItems::new(LabelMode::Timed);
        assert!(!timed.update_timed(false, false, 0.1, 3.), "nothing before a press");
        assert!(timed.update_timed(true, true, 0.1, 3.), "the press shows them");
        assert!(timed.update_timed(false, false, 1.0, 3.), "released: still shown at 1 s");
        assert!(timed.update_timed(false, false, 1.5, 3.), "still shown at 2.5 s");
        assert!(!timed.update_timed(false, false, 0.6, 3.), "gone after 3 s");
        assert!(timed.update_timed(true, true, 0.1, 3.), "a new press restarts");
        assert_eq!(TIMED_SECS_DEFAULT, 10.0, "retail: Timed labels stay exactly 10 s (user retail measurement 2026-12-08)");
        assert!(timed.update_timed(true, false, 5.0, 3.), "a held key keeps them");
        assert!(!timed.update_timed(false, false, 0.1, 3.), "released after the time: gone");
        timed.update_timed(true, true, 0.1, 3.);
        timed.set_mode(LabelMode::Hold);
        timed.set_mode(LabelMode::Timed);
        assert!(!timed.update_timed(false, false, 0.1, 3.), "a mode change clears the time");
    }

    #[test]
    fn labels_sit_over_the_drawn_box_back_to_front_and_the_front_one_takes_the_pointer() {
        let labels = vec![label(1, "Hand Axe", 100., 9.), label(2, "Cap", 150., 5.), label(3, "  ", 300., 1.), label(4, "Gem", 600., 2.)];
        // Without Show Items only the hovered item has a label; blank names never show.
        assert!(shown(&labels, false, None).is_empty());
        assert_eq!(shown(&labels, false, Some(2)).iter().map(|l| l.key).collect::<Vec<_>>(), [2]);
        assert!(shown(&labels, false, Some(3)).is_empty());
        let all = shown(&labels, true, None);
        assert_eq!(all.iter().map(|l| l.key).collect::<Vec<_>>(), [4, 2, 1], "back to front by depth");

        // 10 px per character, a 20 px line, padding 7 / 1 (scale 1).
        let measure = |s: &str| 10. * s.chars().count() as f32;
        let placed = layout_with(&all, measure, 20., [7., 1., 7., 1.], [1920., 1080.]);
        let axe = placed.iter().find(|p| p.key == 1).unwrap().rect;
        assert_eq!((axe.w, axe.h), (80. + 14., 22.));
        assert_eq!((axe.x + axe.w * 0.5, axe.y + axe.h), (120., 500.), "centred over the top edge of the drawn box");
        // Colour codes (`ÿc` and `|cAARRGGBB` / `|r`) take no width.
        let coded = [label(5, "ÿc3Cap", 0., 0.)];
        let p = layout_with(&coded.iter().collect::<Vec<_>>(), measure, 20., [0.; 4], [1920., 1080.]);
        assert_eq!(p[0].rect.w, 30.);
        let piped = [label(7, "|c00FF9933Cap|r", 0., 0.)];
        let p = layout_with(&piped.iter().collect::<Vec<_>>(), measure, 20., [0.; 4], [1920., 1080.]);
        assert_eq!(p[0].rect.w, 30.);
        // Kept inside the output.
        let edge = [GroundLabel { bounds: Rect::new(-30., 5., 20., 20.), ..label(6, "Cap", 0., 0.) }];
        let p = layout_with(&edge.iter().collect::<Vec<_>>(), measure, 20., [7., 1., 7., 1.], [1920., 1080.]);
        assert_eq!((p[0].rect.x, p[0].rect.y), (0., 0.));

        // The axe (front) keeps its anchor and the overlapping cap stacks above it
        // cleanly with zero overlap!
        let cap = placed.iter().find(|p| p.key == 2).unwrap().rect;
        assert!(cap.y + cap.h <= axe.y - STACK_GAP_PX + 0.01, "cap {cap:?} must stack above axe {axe:?}");
        assert_eq!(label_under(&placed, Some([axe.x + 2., axe.y + 5.])), Some(1));
        assert_eq!(label_under(&placed, Some([cap.x + 2., cap.y + 5.])), Some(2));
        // Raw overlapping Placed slices still return the last (front) one under the pointer.
        let manual = [Placed { key: 2u32, rect: Rect::new(100., 500., 50., 22.) }, Placed { key: 1u32, rect: Rect::new(100., 500., 50., 22.) }];
        assert_eq!(label_under(&manual, Some([110., 505.])), Some(1));
        assert_eq!(label_under(&placed, None), None, "covered pointer");
        assert_eq!(label_under(&placed, Some([5., 5.])), None);
        // A key not drawn this frame has no label to press.
        let gone: Vec<Placed<u32>> = placed.iter().copied().filter(|p| p.key != 1).collect();
        assert_eq!(label_under(&gone, Some([axe.x + 1., axe.y + 5.])), None);
    }

    #[test]
    fn overlapping_ground_labels_stack_vertically_and_cull_overflow() {
        let measure = |s: &str| 10. * s.chars().count() as f32;
        // 1. Five items dropped on the exact same pixel stack with zero pairwise overlap.
        let pile: Vec<_> = (1..=5u32).map(|i| label(i, &format!("Item {i}"), 900., i as f32)).collect();
        let all = shown(&pile, true, None);
        let placed = layout_with(&all, measure, 20., [7., 1., 7., 1.], [1920., 1080.]);
        let visible: Vec<Rect> = placed.iter().map(|p| p.rect).filter(|r| r.w > 0. && r.h > 0.).collect();
        assert_eq!(visible.len(), 5, "all 5 stacked labels fit");
        for i in 0..visible.len() {
            for j in (i + 1)..visible.len() {
                assert!(!rects_overlap(visible[i], visible[j], 0., 0.), "overlap between {:?} and {:?}", visible[i], visible[j]);
            }
        }

        // 2. Crowded pile (60 identical-position items): capped cleanly at MAX_VISIBLE_LABELS, zero overlap,
        // all visible labels strictly above the bottom HUD, culled labels never hit by label_under.
        let crowded: Vec<_> = (1..=60u32).map(|i| label(i, &format!("Super Healing Potion {i}"), 900., i as f32)).collect();
        let all_crowded = shown(&crowded, true, None);
        let placed_crowded = layout_with(&all_crowded, measure, 20., [7., 1., 7., 1.], [1920., 1080.]);
        let vis: Vec<Rect> = placed_crowded.iter().map(|p| p.rect).filter(|r| r.w > 0. && r.h > 0.).collect();
        assert!(vis.len() <= MAX_VISIBLE_LABELS && vis.len() >= 10, "visible count {} out of range", vis.len());
        let culled = placed_crowded.len() - vis.len();
        assert!(culled >= 60 - MAX_VISIBLE_LABELS, "overflow items must be culled cleanly");
        for r in &vis {
            assert!(r.y >= 6.0 && r.y + r.h <= 1080.0 * 0.87 + 0.1, "label {r:?} must stay above HUD");
        }
        for i in 0..vis.len() {
            for j in (i + 1)..vis.len() {
                assert!(!rects_overlap(vis[i], vis[j], 0., 0.), "crowded overlap between {:?} and {:?}", vis[i], vis[j]);
            }
        }
        assert_eq!(label_under(&placed_crowded, Some([0., 0.])), None, "culled zero rects never capture cursor");
    }

    /// A Runeword ground label formatted as
    /// `"ÿc5Breast Plate\nStealth"` with `Tint::Unique` lays out a centered 2-line plate (excluding `ÿc5` from width)
    /// and draws Row 0 = `"Stealth"` in Unique gold over Row 1 = `"Breast Plate"` in Socketed gray.
    #[test]
    fn runeword_two_line_ground_label_lays_out_and_colors_gold_over_gray() {
        let (_assets, look) = look();
        let rw = GroundLabel {
            key: 77,
            text: "ÿc5Breast Plate\nStealth".into(),
            tint: Tint::Unique,
            bounds: Rect::new(200., 500., 40., 40.),
            depth: 10.,
        };
        let shown = [&rw];
        let measure = |s: &str| 10. * s.chars().count() as f32;
        let placed = layout_with(&shown, measure, 20., [7., 1., 7., 1.], [1920., 1080.]);
        // "Breast Plate" is 12 chars = 120 px (the 3-char "ÿc5" code must not add width); 2 rows = 40 px tall.
        assert_eq!(placed[0].rect.w, 120. + 14., "2-line plate width excludes ÿc5 code");
        assert_eq!(placed[0].rect.h, 40. + 2., "2-line plate spans 2 rows + vertical padding");

        let lines = [Line::new(rw.text.as_str(), rw.tint)];
        let rows = item_tooltip::rows(&lines);
        assert_eq!(rows, vec![("Stealth", Tint::Unique), ("ÿc5Breast Plate", Tint::Unique)]);

        let mut unresolved = Vec::new();
        let row0 = item_tooltip::runs(rows[0].0, look.tip.color(rows[0].1), &look.tip, &mut unresolved);
        let row1 = item_tooltip::runs(rows[1].0, look.tip.color(rows[1].1), &look.tip, &mut unresolved);
        assert!(unresolved.is_empty(), "every colour code must resolve: {unresolved:?}");
        assert_eq!(row0, vec![("Stealth".to_string(), look.tip.color(Tint::Unique))], "top row = Runeword name in Unique gold");
        assert_eq!(row1, vec![("Breast Plate".to_string(), look.tip.color(Tint::Socketed))], "bottom row = base item in Socketed gray");
        assert_ne!(look.tip.color(Tint::Unique), look.tip.color(Tint::Socketed));
    }

    #[test]
    fn unfiltered_mode_changes_leave_ordinary_labels_alone() {
        use crate::options::store::{Store, gameplay::ids::UNFILTERED_ITEM_LABEL_DISPLAY};
        let store = std::sync::Arc::new(std::sync::RwLock::new(Store::memory()));
        let mut ordinary = ShowItems::new(LabelMode::Toggle);
        assert!(ordinary.update(true, true));
        let mut reveal = ShowItems::new(unfiltered_mode_from(&store));
        assert!(reveal.update(true, true));
        assert!(!reveal.update(false, false));
        let select = |mode: &str| {
            assert!(store.write().unwrap().set(UNFILTERED_ITEM_LABEL_DISPLAY, mode.into()));
            unfiltered_mode_from(&store)
        };
        reveal.set_mode(select("toggle"));
        assert!(reveal.update(true, true));
        assert!(reveal.update(false, false));
        reveal.set_mode(select("timed"));
        assert!(!reveal.update_timed(false, false, 0., 2.));
        assert!(reveal.update_timed(false, true, 0., 2.));
        assert!(reveal.update_timed(false, false, 1., 2.));
        assert!(!reveal.update_timed(false, false, 1., 2.));
        reveal.set_mode(select("hold"));
        assert!(!reveal.update(false, false));
        assert!(ordinary.update(false, false));
    }

    #[test]
    fn show_items_live_mode_switch_hold_toggle_and_reset() {
        assert_eq!(LabelMode::from_option_word("hold"), LabelMode::Hold);
        assert_eq!(LabelMode::from_option_word("toggle"), LabelMode::Toggle);
        assert_eq!(LabelMode::from_option_word("timed"), LabelMode::Timed);
        let mut s = ShowItems::new(LabelMode::Hold);
        assert!(!s.update(false, false));
        assert!(s.update(true, true));
        assert!(!s.update(false, false));

        s.set_mode(LabelMode::Toggle);
        assert!(s.update(true, true));
        assert!(s.update(false, false), "toggle stays active after releasing key");
        // Switching back to Hold clears the toggle immediately so labels do not stick.
        s.set_mode(LabelMode::Hold);
        assert!(!s.update(false, false));
        // Switching back to Toggle starts cleanly off.
        s.set_mode(LabelMode::Toggle);
        assert!(!s.update(false, false));
    }

    #[test]
    fn show_items_keys_supports_mouse_side_buttons_double_tap_toggle_and_os_resync() {
        let bound = SHOW_ITEMS_DEFAULT; // Alt (0x12) + Mouse 4
        let mut keys = ShowItemsKeys::default();

        // Mouse 4 works in Hold, Toggle, and Timed modes.
        keys.mouse(4, true);
        assert_eq!(keys.take_for_mode(bound, LabelMode::Hold), (true, true));
        keys.mouse(4, true); // repeat ignored
        assert_eq!(keys.take_for_mode(bound, LabelMode::Hold), (true, false));
        keys.mouse(4, false);
        assert_eq!(keys.take_for_mode(bound, LabelMode::Hold), (false, false));

        // Rapid double-tap within one frame cancels out in Toggle mode, while Timed refreshes.
        keys.key(0x12, true);
        keys.key(0x12, false);
        keys.key(0x12, true);
        keys.key(0x12, false);
        assert_eq!(keys.take_for_mode(bound, LabelMode::Toggle), (false, false), "two taps toggle twice");

        keys.key(0x12, true);
        keys.key(0x12, false);
        keys.key(0x12, true);
        keys.key(0x12, false);
        assert_eq!(keys.take_for_mode(bound, LabelMode::Timed), (false, true), "timed refreshes on press");

        // Three rapid taps in Toggle mode produce a net single toggle.
        for _ in 0..3 {
            keys.mouse(4, true);
            keys.mouse(4, false);
        }
        assert_eq!(keys.take_for_mode(bound, LabelMode::Toggle), (false, true));

        // OS lost-release resync clears stuck Alt and Mouse 4 without touching still-held inputs.
        keys.key(0x12, true);
        keys.mouse(4, true);
        assert_eq!(keys.take_for_mode(bound, LabelMode::Hold), (true, true));
        assert_eq!(keys.resync_keys(|vk| Some(vk != 0x12)), vec![0x12]);
        assert_eq!(keys.resync_mouse(|b| Some(b != 4)), vec![4]);
        assert_eq!(keys.take_for_mode(bound, LabelMode::Hold), (false, false));

        // Focus-loss clear releases both keyboard and side-mouse holds and pending presses.
        keys.key(0x12, true);
        keys.mouse(4, true);
        keys.clear();
        assert_eq!(keys.take_for_mode(bound, LabelMode::Hold), (false, false));
    }

    #[test]
    fn classic_and_hd_viewports_clamp_and_scale_ground_labels() {
        use crate::assets::UiMode;
        use crate::search_list::test_support::box_font;
        use crate::text::Fonts;
        use crate::ui::{Input as UiInput, UiState};

        let profile = Profile::from_value(
            parse(
                r#"{ "FontColorWhite": { "r": 240, "g": 240, "b": 240, "a": 255 },
                "TooltipFontSize": 36,
                "TooltipStyle": { "fontStyle": { "fontColor": "$FontColorWhite", "pointSize": "$TooltipFontSize", "alignment": { "h": "center", "v": "center" } },
                    "padding": [ 7, 1, 7, 1 ], "inGameTargetPadding": [ 7, 1, 7, 1 ], "backgroundColor": [ 0, 0, 0, 0.75 ],
                    "inGameBackgroundColor": [ 0, 0, 0, 0.6 ], "inGameShowItemsSelectedBackgroundColor": [ 0, 0.25, 0.5, 1.0 ],
                    "DefaultColor": "$FontColorWhite" } }"#,
            )
            .unwrap(),
        );
        let assets = Assets::synthetic(profile, vec![box_font()], HashMap::new());
        let look = LabelLook::from_assets(&assets);
        let mut fonts = Fonts::new(&assets).expect("synthetic font");
        let input = UiInput::default();
        let mut state = UiState::default();

        let assert_in_vp = |placed: &[Placed<u32>], vp: Rect, tag: &str| {
            for p in placed {
                if p.rect.w <= 0. || p.rect.h <= 0. {
                    continue;
                }
                assert!(p.rect.x >= vp.x - 0.01, "{tag}: key {} x={} < vp.x={}", p.key, p.rect.x, vp.x);
                assert!(p.rect.right() <= vp.right() + 0.01, "{tag}: key {} right={} > vp.right={}", p.key, p.rect.right(), vp.right());
                assert!(p.rect.y >= vp.y - 0.01, "{tag}: key {} y={} < vp.y={}", p.key, p.rect.y, vp.y);
                assert!(p.rect.bottom() <= vp.bottom() + 0.01, "{tag}: key {} bottom={} > vp.bottom={}", p.key, p.rect.bottom(), vp.bottom());
            }
        };

        let hd_items = [
            label(1, "Hand Axe", 5., 1.),
            label(2, "Short Sword", 940., 2.),
            label(3, "Great Maul", 1900., 3.),
        ];
        let hd_shown = shown(&hd_items, true, None);
        let hd_vp = Rect::new(0., 0., 1920., 1080.);
        let hd_placed = {
            let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            layout(&ui, &look, &hd_shown)
        };
        assert_in_vp(&hd_placed, hd_vp, "hd");
        let hd_center = hd_placed.iter().find(|p| p.key == 2).unwrap().rect;
        assert!(hd_center.w > 0. && hd_center.h > 0.);

        let pillar_vp = Rect::new(240., 0., 1440., 1080.);
        let pillar_mode = UiMode::classic(pillar_vp, [800., 600.]);
        let pillar_items = [
            label(1, "Hand Axe", 245., 1.),
            label(2, "Short Sword", 940., 2.),
            label(3, "Great Maul", 1650., 3.),
        ];
        let pillar_shown = shown(&pillar_items, true, None);
        let pillar_placed = {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(pillar_mode);
            let placed = layout(&ui, &look, &pillar_shown);
            paint(&mut ui, &look, &pillar_shown, &placed, None, 0);
            for q in &ui.list.quads {
                assert!(q.dst[0] >= pillar_vp.x - 1. && q.dst[0] + q.dst[2] <= pillar_vp.right() + 1., "quad outside 4:3 vp: {:?}", q.dst);
            }
            placed
        };
        assert_in_vp(&pillar_placed, pillar_vp, "classic 4:3");
        let pillar_left = pillar_placed.iter().find(|p| p.key == 1).unwrap().rect;
        let pillar_center = pillar_placed.iter().find(|p| p.key == 2).unwrap().rect;
        let pillar_right = pillar_placed.iter().find(|p| p.key == 3).unwrap().rect;
        assert!((pillar_left.x - pillar_vp.x).abs() < 0.01, "left label clamps to pillarbox left edge: {pillar_left:?}");
        assert!(pillar_right.x > 1440. && (pillar_right.right() - pillar_vp.right()).abs() < 0.01, "right label stays inside 1440..1680: {pillar_right:?}");
        assert!((pillar_center.h - hd_center.h).abs() <= 1.0 && (pillar_center.w - hd_center.w).abs() <= 1.0, "classic 4:3 size {pillar_center:?} matches HD {hd_center:?}");

        let crowded: Vec<_> = (1..=40u32).map(|i| label(i, &format!("Super Healing Potion {i}"), 1650., i as f32)).collect();
        let crowded_shown = shown(&crowded, true, None);
        let crowded_placed = {
            let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(pillar_mode);
            layout(&ui, &look, &crowded_shown)
        };
        assert_in_vp(&crowded_placed, pillar_vp, "classic 4:3 crowded");

        let wide_vp = Rect::new(0., 0., 1920., 1080.);
        let wide_mode = UiMode::classic(wide_vp, [1066., 600.]);
        let wide_placed = {
            let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(wide_mode);
            layout(&ui, &look, &hd_shown)
        };
        assert_in_vp(&wide_placed, wide_vp, "classic 16:9");
        let wide_center = wide_placed.iter().find(|p| p.key == 2).unwrap().rect;
        let wide_right = wide_placed.iter().find(|p| p.key == 3).unwrap().rect;
        assert!((wide_right.right() - wide_vp.right()).abs() < 0.01, "widescreen right label clamps to 1920: {wide_right:?}");
        assert!((wide_center.h - hd_center.h).abs() <= 1.0 && (wide_center.w - hd_center.w).abs() <= 1.0, "classic 16:9 size {wide_center:?} matches HD {hd_center:?}");
    }
}
