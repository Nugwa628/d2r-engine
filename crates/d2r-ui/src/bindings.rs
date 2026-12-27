//! ui key bindings: every viewer command with two bindings (Key 1 / Key 2), any keyboard key,
//! mouse button or wheel direction, saved as JSON.
//!
//! The viewer's existing key handling stays unchanged: [`Bindings::remap`] turns the physical
//! input of a frame into the input the old code expects (each command's `legacy` input), so the
//! defaults reproduce today's behaviour exactly and a rebinding moves the command.
//! - Key names: the game's `keybinds.json` strings (`KeyLButton` "Mouse 1", `KeyWheelUp`, ...;
//!   letters and digits as themselves) SOURCE.
//! - Command names: the game's `Cfg*` strings where the game has the same command (Skill 1-8,
//!   Select Previous / Next Skill, Automap, Swap Weapons, Move Up / Down / Left / Right); AUTHORED English for
//!   viewer commands.
//! - Controls tab order ([`key_rows`]): the game's key-menu commands ([`GAME_COMMANDS`]) first, each bound to the
//!   viewer command with that `game_name`; a game command the viewer lacks is not listed even though
//!   [`all_key_rows`] includes unsupported commands. The viewer's own commands follow.
//! - Conflict rule (HYPOTHESIS, a STATIC read is open): binding an input that another command (or
//!   the other slot) already uses clears it there; a command with both slots empty shows "None" in
//!   `allUnboundColor` red (SOURCE colour, keybindingmenuhd.json).
//! - Defaults: today's keys (no F keys; the F1-F8 / F9 aliases stay as hidden pass-through keys).
//! - Host documents ([`Bindings::to_json_changed`], [`Bindings::from_json_host`]): a host (the connected client) saves only
//!   the rows the user changed, stamped with [`DEFAULTS_REVISION`]; every row in the document is explicit and wins over
//!   the host's defaults (also an explicit unbind `[null, null]`), and every other row takes the defaults minus the
//!   inputs an explicit row holds. A document of an older revision counts a row equal to that revision's default as
//!   untouched (HOST POLICY). The viewer's full-dump format ([`Bindings::to_json`]) is unchanged.
//! - Gamepad: [`PadBindings`] (two inputs per command, conflicts per [`PadContext`]) is saved under `pad_bindings`.
use serde_json::{json, Value};

/// The original game commands and key file for the standalone client (semantic lookup).
pub mod game_keys;

/// Host documents: the defaults revision the document was written against (absent = 0: a full dump, every row).
pub const DEFAULTS_REVISION: &str = "defaults_revision";

/// The key bindings document (in the options storage, `d2r_options`; file `keybindings1192.json`).
pub const DOC: &str = "keybindings.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Input {
    /// Windows virtual-key code
    Key(u16),
    /// 1 left, 2 right, 3 middle, 4 / 5 side buttons (the game's "Mouse 1".."Mouse 5")
    Mouse(u8),
    WheelUp,
    WheelDown,
    /// Shift held + a keyboard key (Windows virtual-key code): Shift+M minimap layout, Shift+P / Shift+L back
    /// (part B 2026-11-22). A chord binding is HOST POLICY: whether the game's key menu takes modifier chords is
    /// UNRESOLVED.
    ShiftKey(u16),
    /// Ctrl held + a keyboard key (Windows virtual-key code).
    CtrlKey(u16),
}

/// Windows virtual-key codes of Shift (either, left, right).
pub const VK_SHIFTS: [u16; 3] = [0x10, 0xA0, 0xA1];
/// Windows virtual-key codes of Ctrl (either, left, right).
pub const VK_CTRLS: [u16; 3] = [0x11, 0xA2, 0xA3];

pub use d2r_options::gameplay::SKILL_BINDING_SLOTS;

// Viewer dispatch codes for Skill 9–16, from the reserved virtual-key range before NUMLOCK.
// A configured physical binding routes here. F9 remains available to the existing recorder.
const VK_SKILL9: u16 = 0x88;

pub fn extended_skill_slot(vk: usize) -> Option<u8> {
    (usize::from(VK_SKILL9)..usize::from(VK_SKILL9) + SKILL_BINDING_SLOTS - 8)
        .contains(&vk).then(|| (vk - usize::from(VK_SKILL9) + 9) as u8)
}

impl Input {
    /// Stable token in the JSON file.
    pub fn token(&self) -> String {
        match self {
            Input::Key(vk) => format!("key:{vk:#04x}"),
            Input::Mouse(b) => format!("mouse:{b}"),
            Input::WheelUp => "wheel:up".into(),
            Input::WheelDown => "wheel:down".into(),
            Input::ShiftKey(vk) => format!("shift+key:{vk:#04x}"),
            Input::CtrlKey(vk) => format!("ctrl+key:{vk:#04x}"),
        }
    }
    pub fn from_token(t: &str) -> Option<Input> {
        if let Some(rest) = t.strip_prefix("shift+") {
            return match Input::from_token(rest)? {
                Input::Key(vk) if !VK_SHIFTS.contains(&vk) => Some(Input::ShiftKey(vk)),
                _ => None,
            };
        }
        if let Some(rest) = t.strip_prefix("ctrl+") {
            return match Input::from_token(rest)? {
                Input::Key(vk) if !VK_CTRLS.contains(&vk) => Some(Input::CtrlKey(vk)),
                _ => None,
            };
        }
        let (k, v) = t.split_once(':')?;
        match k {
            "key" => u16::from_str_radix(v.trim_start_matches("0x"), 16).ok().filter(|&vk| vk != 0).map(Input::Key),
            "mouse" => v.parse().ok().filter(|b| (1..=5).contains(b)).map(Input::Mouse),
            "wheel" if v == "up" => Some(Input::WheelUp),
            "wheel" if v == "down" => Some(Input::WheelDown),
            _ => None,
        }
    }
    /// The game's string key for the input's name (`keybinds.json`), or the literal character.
    pub fn name_key(&self) -> NameKey {
        let s = |k: &'static str| NameKey::Str(k);
        match *self {
            Input::Mouse(1) => s("KeyLButton"),
            Input::Mouse(2) => s("KeyRButton"),
            Input::Mouse(3) => s("KeyMButton"),
            Input::Mouse(4) => s("Key4Button"),
            Input::Mouse(5) => s("Key5Button"),
            Input::Mouse(_) => NameKey::Lit("?".into()),
            Input::WheelUp => s("KeyWheelUp"),
            Input::WheelDown => s("KeyWheelDown"),
            Input::ShiftKey(vk) => NameKey::Shift(Box::new(Input::Key(vk).name_key())),
            Input::CtrlKey(vk) => NameKey::Ctrl(Box::new(Input::Key(vk).name_key())),
            Input::Key(vk) => match vk {
                0x30..=0x39 | 0x41..=0x5A => NameKey::Lit((vk as u8 as char).to_string()),
                0x08 => s("KeyBack"),
                0x09 => s("KeyTab"),
                0x0D => s("KeyReturn"),
                0x10 | 0xA0 | 0xA1 => s("KeyShift"),
                0x11 | 0xA2 | 0xA3 => s("KeyControl"),
                0x12 | 0xA4 | 0xA5 => s("KeyMenu"),
                0x13 => s("KeyPause"),
                0x14 => s("KeyCapital"),
                0x1B => s("KeyEscape"),
                0x20 => s("KeySpace"),
                0x21 => s("KeyPrior"),
                0x22 => s("KeyNext"),
                0x23 => s("KeyEnd"),
                0x24 => s("KeyHome"),
                0x25 => s("KeyLeft"),
                0x26 => s("KeyUp"),
                0x27 => s("KeyRight"),
                0x28 => s("KeyDown"),
                0x2C => s("KeySnapshot"),
                0x2D => s("KeyInsert"),
                0x2E => s("KeyDelete"),
                0x5B => s("KeyLWin"),
                0x5C => s("KeyRWin"),
                0x5D => s("KeyApps"),
                0x60..=0x69 => NameKey::Num(vk - 0x60),
                0x6A => s("KeyMultiply"),
                0x6B => s("KeyAdd"),
                0x6C => s("KeySeparator"),
                0x6D => s("KeySubtract"),
                0x6E => s("KeyDecimal"),
                0x6F => s("KeyDivide"),
                0x70..=0x87 => NameKey::F(vk - 0x6F),
                0x90 => s("KeyNumLock"),
                0x91 => s("KeyScroll"),
                0xBA => s("KeySemicolon"),
                0xBB => s("KeyEqual"),
                0xBC => s("KeyComma"),
                0xBD => s("KeyMinus"),
                0xBE => s("KeyPeriod"),
                0xBF => s("KeySlash"),
                0xC0 => s("KeyTilde"),
                0xDB => s("KeyLBracket"),
                0xDC => s("KeyBackslash"),
                0xDD => s("KeyRBracket"),
                0xDE => s("KeyApostrophe"),
                0xE2 => s("KeyOEM102"),
                _ => NameKey::Lit(format!("{vk:#04x}")),
            },
        }
    }
}

pub enum NameKey {
    Str(&'static str),
    Lit(String),
    /// KeyNumPad<n>
    Num(u16),
    /// KeyF<n>
    F(u16),
    /// "Shift + <key>" (the game's KeyShift name; the " + " joint is AUTHORED)
    Shift(Box<NameKey>),
    /// "Ctrl + <key>" (the game's KeyControl name, or "Ctrl" fallback)
    Ctrl(Box<NameKey>),
}

impl NameKey {
    pub fn resolve(&self, strings: &dyn Fn(&str) -> Option<String>) -> String {
        match self {
            NameKey::Str(k) => strings(k).unwrap_or_else(|| k.trim_start_matches("Key").to_string()),
            NameKey::Lit(s) => s.clone(),
            NameKey::Num(n) => strings(&format!("KeyNumPad{n}")).unwrap_or_else(|| format!("Num Pad {n}")),
            NameKey::F(n) => strings(&format!("KeyF{n}")).unwrap_or_else(|| format!("F{n}")),
            NameKey::Shift(k) => format!("{} + {}", NameKey::Str("KeyShift").resolve(strings), k.resolve(strings)),
            NameKey::Ctrl(k) => format!("{} + {}", strings("KeyControl").unwrap_or_else(|| "Ctrl".to_string()), k.resolve(strings)),
        }
    }
}

/// How the old code consumes a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// edge: a press event (the old code matches the key in its pressed list)
    Press,
    /// level: the old code reads the key's held state every frame (movement keys)
    Held,
}

pub struct Command {
    pub id: &'static str,
    /// the game's string key (`Cfg*`) when it has the same command, else None
    pub game_name: Option<&'static str>,
    /// AUTHORED English name (used when `game_name` is None or missing)
    pub name: &'static str,
    pub kind: Kind,
    /// what today's code reacts to (emitted when a binding of this command fires)
    pub legacy: Input,
    /// other inputs today's code also reacts to for this command (default Key 2 when listed)
    pub defaults: [Option<Input>; 2],
}

const fn k(vk: u16) -> Option<Input> {
    Some(Input::Key(vk))
}
const fn sk(vk: u16) -> Option<Input> {
    Some(Input::ShiftKey(vk))
}

// These host commands are dispatched by the client. Never reserve or synthesize a viewer key.
const NO_VIEWER_INPUT: Input = Input::Key(0);

/// The viewer's commands (main.rs key loop, skillbar, automap, orbfly, weaponcast,
/// vis_event, record, nr). Order = list order in the Controls tab.
pub const COMMANDS: &[Command] = &[
    Command { id: "skill1", game_name: Some("CfgSkill1"), name: "Skill 1", kind: Kind::Press, legacy: Input::Key(0x31), defaults: [k(0x31), None] },
    Command { id: "skill2", game_name: Some("CfgSkill2"), name: "Skill 2", kind: Kind::Press, legacy: Input::Key(0x32), defaults: [k(0x32), None] },
    Command { id: "skill3", game_name: Some("CfgSkill3"), name: "Skill 3", kind: Kind::Press, legacy: Input::Key(0x33), defaults: [k(0x33), None] },
    Command { id: "skill4", game_name: Some("CfgSkill4"), name: "Skill 4", kind: Kind::Press, legacy: Input::Key(0x34), defaults: [k(0x34), None] },
    Command { id: "skill5", game_name: Some("CfgSkill5"), name: "Skill 5", kind: Kind::Press, legacy: Input::Key(0x35), defaults: [k(0x35), None] },
    Command { id: "skill6", game_name: Some("CfgSkill6"), name: "Skill 6", kind: Kind::Press, legacy: Input::Key(0x36), defaults: [k(0x36), None] },
    Command { id: "skill7", game_name: Some("CfgSkill7"), name: "Skill 7", kind: Kind::Press, legacy: Input::Key(0x37), defaults: [k(0x37), None] },
    Command { id: "skill8", game_name: Some("CfgSkill8"), name: "Skill 8", kind: Kind::Press, legacy: Input::Key(0x38), defaults: [k(0x38), None] },
    Command { id: "skill9", game_name: Some("CfgSkill9"), name: "Skill 9", kind: Kind::Press, legacy: Input::Key(VK_SKILL9 + 0), defaults: [None, None] },
    Command { id: "skill10", game_name: Some("CfgSkill10"), name: "Skill 10", kind: Kind::Press, legacy: Input::Key(VK_SKILL9 + 1), defaults: [None, None] },
    Command { id: "skill11", game_name: Some("CfgSkill11"), name: "Skill 11", kind: Kind::Press, legacy: Input::Key(VK_SKILL9 + 2), defaults: [None, None] },
    Command { id: "skill12", game_name: Some("CfgSkill12"), name: "Skill 12", kind: Kind::Press, legacy: Input::Key(VK_SKILL9 + 3), defaults: [None, None] },
    Command { id: "skill13", game_name: Some("CfgSkill13"), name: "Skill 13", kind: Kind::Press, legacy: Input::Key(VK_SKILL9 + 4), defaults: [None, None] },
    Command { id: "skill14", game_name: Some("CfgSkill14"), name: "Skill 14", kind: Kind::Press, legacy: Input::Key(VK_SKILL9 + 5), defaults: [None, None] },
    Command { id: "skill15", game_name: Some("CfgSkill15"), name: "Skill 15", kind: Kind::Press, legacy: Input::Key(VK_SKILL9 + 6), defaults: [None, None] },
    Command { id: "skill16", game_name: Some("CfgSkill16"), name: "Skill 16", kind: Kind::Press, legacy: Input::Key(VK_SKILL9 + 7), defaults: [None, None] },
    Command { id: "skill_prev", game_name: Some("Cfgskillup"), name: "Select Previous Skill", kind: Kind::Press, legacy: Input::Key(0x26), defaults: [k(0x26), Some(Input::WheelUp)] },
    Command { id: "skill_next", game_name: Some("Cfgskilldown"), name: "Select Next Skill", kind: Kind::Press, legacy: Input::Key(0x28), defaults: [k(0x28), Some(Input::WheelDown)] },
    Command { id: "avatar", game_name: None, name: "Switch Avatar", kind: Kind::Press, legacy: Input::Key(0x56), defaults: [k(0x56), None] },
    Command { id: "weapons", game_name: Some("Cfgswapweapons"), name: "Swap Weapons", kind: Kind::Press, legacy: Input::Key(0x47), defaults: [k(0x47), None] },
    Command { id: "automap", game_name: Some("CfgAutoMap"), name: "Automap", kind: Kind::Press, legacy: Input::Key(0x4D), defaults: [k(0x4D), None] },
    // automap `key(vk, shift)`: Shift+M = next layout (part B)
    Command { id: "automap_layout", game_name: None, name: "Automap Layout", kind: Kind::Press, legacy: Input::ShiftKey(0x4D), defaults: [sk(0x4D), None] },
    Command { id: "hud", game_name: None, name: "Show / Hide Text Overlay", kind: Kind::Press, legacy: Input::Key(0x48), defaults: [k(0x48), None] },
    Command { id: "terror", game_name: None, name: "Terror Zone", kind: Kind::Press, legacy: Input::Key(0x54), defaults: [k(0x54), None] },
    Command { id: "record", game_name: None, name: "Start / Stop Recording", kind: Kind::Press, legacy: Input::Key(0x4B), defaults: [k(0x4B), None] },
    Command { id: "nr", game_name: None, name: "DLSS Neural Rendering", kind: Kind::Press, legacy: Input::Key(0x4E), defaults: [k(0x4E), None] },
    // dlsskeys nrkeys `key(vk, shift)`: P / L next, Shift+P / Shift+L back (part B)
    Command { id: "nr_preset", game_name: None, name: "DLSS Preset Next", kind: Kind::Press, legacy: Input::Key(0x50), defaults: [k(0x50), None] },
    Command { id: "nr_preset_prev", game_name: None, name: "DLSS Preset Previous", kind: Kind::Press, legacy: Input::ShiftKey(0x50), defaults: [sk(0x50), None] },
    Command { id: "nr_style", game_name: None, name: "DLSS Style Next", kind: Kind::Press, legacy: Input::Key(0x4C), defaults: [k(0x4C), None] },
    Command { id: "nr_style_prev", game_name: None, name: "DLSS Style Previous", kind: Kind::Press, legacy: Input::ShiftKey(0x4C), defaults: [sk(0x4C), None] },
    Command { id: "zoom_in", game_name: None, name: "Zoom In", kind: Kind::Press, legacy: Input::Key(0x21), defaults: [k(0x21), k(0x5A)] },
    Command { id: "zoom_out", game_name: None, name: "Zoom Out", kind: Kind::Press, legacy: Input::Key(0x22), defaults: [k(0x22), k(0x58)] },
    Command { id: "view", game_name: None, name: "Original Game View", kind: Kind::Press, legacy: Input::Key(0x24), defaults: [k(0x24), k(0x4F)] },
    // camera: the game's "Zoom" command (SOURCE string Cfgzoom, key
    // command 57); viewer key J (camera zoom::VK_VIEWER, HOST POLICY; the game's default F is Free Fly (Camera)
    // here). Press, not Held: main.rs takes the down edge from the pressed list and the release from the legacy
    // key's held state, and only a Press command gives both
    Command { id: "zoom", game_name: Some("Cfgzoom"), name: "Zoom", kind: Kind::Press, legacy: Input::Key(0x4A), defaults: [k(0x4A), None] },
    Command { id: "fly", game_name: None, name: "Free Fly", kind: Kind::Press, legacy: Input::Key(0x09), defaults: [k(0x09), None] },
    Command { id: "fly_toggle", game_name: None, name: "Free Fly (Camera)", kind: Kind::Held, legacy: Input::Key(0x46), defaults: [k(0x46), None] },
    // on foot these move the character (main.rs `play.walk` direction, HUD "WASD RUN"), in Free Fly they fly
    Command { id: "fly_forward", game_name: Some("CfgMoveUp"), name: "Move Up / Fly Forward", kind: Kind::Held, legacy: Input::Key(0x57), defaults: [k(0x57), None] },
    Command { id: "fly_back", game_name: Some("CfgMoveDown"), name: "Move Down / Fly Back", kind: Kind::Held, legacy: Input::Key(0x53), defaults: [k(0x53), None] },
    Command { id: "fly_left", game_name: Some("CfgMoveLeft"), name: "Move Left / Fly Left", kind: Kind::Held, legacy: Input::Key(0x41), defaults: [k(0x41), None] },
    Command { id: "fly_right", game_name: Some("CfgMoveRight"), name: "Move Right / Fly Right", kind: Kind::Held, legacy: Input::Key(0x44), defaults: [k(0x44), None] },
    Command { id: "fly_up", game_name: None, name: "Fly Up", kind: Kind::Held, legacy: Input::Key(0x20), defaults: [k(0x20), k(0x45)] },
    Command { id: "fly_down", game_name: None, name: "Fly Down", kind: Kind::Held, legacy: Input::Key(0x11), defaults: [k(0x11), k(0x51)] },
    // not the game's Run (walk -> run while held): the viewer runs on foot without it; Shift multiplies the fly and
    // camera speed (main.rs `fast_multiplier`)
    Command { id: "fly_fast", game_name: None, name: "Move / Fly Fast", kind: Kind::Held, legacy: Input::Key(0x10), defaults: [k(0x10), None] },
    Command { id: "fly_faster", game_name: None, name: "Fly Speed Up", kind: Kind::Press, legacy: Input::Key(0xBB), defaults: [k(0xBB), k(0x6B)] },
    Command { id: "fly_slower", game_name: None, name: "Fly Speed Down", kind: Kind::Press, legacy: Input::Key(0xBD), defaults: [k(0xBD), k(0x6D)] },
    Command { id: "camera_reset", game_name: None, name: "Reset Camera", kind: Kind::Press, legacy: Input::Key(0x52), defaults: [k(0x52), None] },
    Command { id: "spawn_mode", game_name: None, name: "Monster Spawn Mode", kind: Kind::Press, legacy: Input::Key(0x43), defaults: [k(0x43), None] },
    Command { id: "spawn_density", game_name: None, name: "Monster Density", kind: Kind::Press, legacy: Input::Key(0x42), defaults: [k(0x42), None] },
    Command { id: "reset", game_name: None, name: "Reset States, Casts, Monsters (Test)", kind: Kind::Press, legacy: Input::Key(0x08), defaults: [k(0x08), None] }, // AUTHORED test key
    // ui: the game's Party Screen and Mercenary Screen rows (key file ids 2 / 54, `game_keys::KEY_FILE_ROWS`).
    // The viewer has no such screens: unbound and hidden in its Controls list ([`HOST_ROWS`]); the connected client
    // binds them (its defaults P / O, the installed default key file) so its list names the keys it dispatches.
    Command { id: "party", game_name: Some("CfgParty"), name: "Party Screen", kind: Kind::Press, legacy: Input::Key(0x50), defaults: [None, None] },
    Command { id: "hireling", game_name: Some("Cfghireling"), name: "Mercenary Screen", kind: Kind::Press, legacy: Input::Key(0x4F), defaults: [None, None] },
    Command { id: "loot_filter", game_name: Some("LootFilterOpenHotkey"), name: "Loot Filter Screen", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "show_items_unfiltered", game_name: Some("CfgShowItemsUnfiltered"), name: "Show Items (Unfiltered)", kind: Kind::Held, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "belt_show", game_name: Some("CfgBeltShow"), name: "Show Belt", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "belt1", game_name: Some("CfgBelt1"), name: "Use Belt 1", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "belt2", game_name: Some("CfgBelt2"), name: "Use Belt 2", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "belt3", game_name: Some("CfgBelt3"), name: "Use Belt 3", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "belt4", game_name: Some("CfgBelt4"), name: "Use Belt 4", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    // ui: the game's own commands that only a host (the connected client) carries out; hidden from the viewer
    // ([`HOST_ROWS`]). Names are AUTHORED English fallbacks (the list shows the installed `Cfg*` strings).
    Command { id: "character", game_name: Some("CfgCharacter"), name: "Character Screen", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "inventory", game_name: Some("CfgInventory"), name: "Inventory Screen", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "message_log", game_name: Some("CfgMessageLog"), name: "Message Log", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "quest_log", game_name: Some("CfgQuestLog"), name: "Quest Log", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "skill_tree", game_name: Some("CfgSkillTree"), name: "Skill Tree", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "skill_pick", game_name: Some("CfgSkillPick"), name: "Skill Select", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "chat", game_name: Some("CfgChat"), name: "Chat", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "run", game_name: Some("CfgRun"), name: "Run", kind: Kind::Held, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "run_lock", game_name: Some("CfgRunLock"), name: "Toggle Run / Walk", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "stand_still", game_name: Some("CfgStandStill"), name: "Stand Still", kind: Kind::Held, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "force_move", game_name: Some("CfgForceMove"), name: "Force Move", kind: Kind::Held, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "show_items", game_name: Some("CfgShowItems"), name: "Show Items", kind: Kind::Held, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "say0", game_name: Some("CfgSay0"), name: "Phrase 1", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "say1", game_name: Some("CfgSay1"), name: "Phrase 2", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "say2", game_name: Some("CfgSay2"), name: "Phrase 3", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "say3", game_name: Some("CfgSay3"), name: "Phrase 4", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "say4", game_name: Some("CfgSay4"), name: "Phrase 5", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "say5", game_name: Some("CfgSay5"), name: "Phrase 6", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "say6", game_name: Some("CfgSay6"), name: "Phrase 7", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "say7", game_name: Some("CfgSay7X"), name: "Phrase 8", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "clear_screen", game_name: Some("CfgClearScreen"), name: "Clear Screen", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "minimap", game_name: Some("CfgToggleminimap"), name: "Toggle Mini Map", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
    Command { id: "toggle_renderer", game_name: Some("CfgToggleRenderer"), name: "Legacy Toggle", kind: Kind::Press, legacy: NO_VIEWER_INPUT, defaults: [None, None] },
];

/// ui: commands that only a host (the connected client) uses: hidden from the viewer's own Controls list
/// ([`key_rows_for`]). A file written before such a row existed gives the row its host default, and that input leaves
/// the viewer-only rows (`game_name` None) that held it (HOST POLICY: the game's own default key wins over a viewer
/// convenience key, so the list never names one key twice).
pub const HOST_ROWS: &[&str] = &[
    "party",
    "hireling",
    "loot_filter",
    "show_items_unfiltered",
    "belt_show",
    "belt1",
    "belt2",
    "belt3",
    "belt4",
    "character",
    "inventory",
    "message_log",
    "quest_log",
    "skill_tree",
    "skill_pick",
    "chat",
    "run",
    "run_lock",
    "stand_still",
    "force_move",
    "show_items",
    "say0",
    "say1",
    "say2",
    "say3",
    "say4",
    "say5",
    "say6",
    "say7",
    "clear_screen",
    "minimap",
    "toggle_renderer",
];

pub fn command(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.id == id)
}

/// The game's Controls page, in the game's order (cleanup STATIC read of the key binding panel): the
/// expansion array of command ids, one row per id, labels = the `Cfg*` string keys (read at run time from
/// `keybinds.json` / `ui.json`). [`SPACER`] = the array's spacer id: no row text, one empty row height; the game draws
/// no group heading. Zoom and Legacy Toggle follow the array (SOURCE). Loot Filter Screen and Show Items (Unfiltered)
/// appear only when a game-state byte is 3 (its meaning UNRESOLVED; HYPOTHESIS: the newest content level in the observed game).
/// Both are listed. Not on the game's page: Micromap (`CfgMiniMap`), Screen Shot (`CfgSnapshot`), Use Belt
/// 5-12, `CfgSay7` (the page uses `CfgSay7X`).
pub const GAME_COMMANDS: &[&str] = &[
    "CfgCharacter", "CfgInventory", "CfgOpenCube", "CfgParty", "Cfghireling", "CfgMessageLog", "CfgQuestLog", "CfgHelp",
    "LootFilterOpenHotkey", SPACER,
    "CfgSkillTree", "CfgSkillPick", "CfgSkill1", "CfgSkill2", "CfgSkill3", "CfgSkill4", "CfgSkill5", "CfgSkill6", "CfgSkill7",
    "CfgSkill8", "CfgSkill9", "CfgSkill10", "CfgSkill11", "CfgSkill12", "CfgSkill13", "CfgSkill14", "CfgSkill15", "CfgSkill16",
    "Cfgskillup", "Cfgskilldown", SPACER,
    "CfgBeltShow", "CfgBelt1", "CfgBelt2", "CfgBelt3", "CfgBelt4", "Cfgswapweapons", SPACER,
    "CfgChat", "CfgRun", "CfgRunLock", "CfgStandStill", "CfgForceMove", "CfgMoveUp", "CfgMoveRight", "CfgMoveDown",
    "CfgMoveLeft", "CfgShowItems", "CfgShowItemsUnfiltered", "CfgTogglePortraits", SPACER,
    "CfgAutoMap", "CfgAutoMapCenter", "CfgAutoMapFade", "CfgAutoMapParty", "CfgAutoMapNames", "CfgToggleminimap", SPACER,
    "CfgSay0", "CfgSay1", "CfgSay2", "CfgSay3", "CfgSay4", "CfgSay5", "CfgSay6", "CfgSay7X", SPACER,
    "CfgCycleStashLeft", "CfgCycleStashRight", SPACER,
    "CfgClearScreen", "Cfgcleartextmsg", "Cfgzoom", "CfgToggleRenderer",
];
/// The spacer entry of [`GAME_COMMANDS`] (the game's spacer id: one empty row).
pub const SPACER: &str = "";

/// One row of the Controls tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRow {
    /// a viewer command (index into [`COMMANDS`]), with two key cells
    Cmd(usize),
    /// a game command the viewer has no action for yet (its `Cfg*` string key)
    Missing(&'static str),
    /// one empty row (the game's spacer between groups; also before the viewer's own commands, HOST POLICY)
    Spacer,
    /// the start of the viewer's own commands (AUTHORED heading)
    Viewer,
    /// the heading of the mod keybinds category ([`MODS_HEADING`])
    ModsHeading,
    /// one mod keybind (index into [`ModBindings::specs`]), with two key cells
    Mod(usize),
}

/// The Controls tab filters [`all_key_rows`] to omit [`KeyRow::Missing`].
/// It also trims leading spacers and collapses consecutive ones.
/// A game command comes back when a viewer command names it (`game_name`).
pub fn key_rows() -> Vec<KeyRow> {
    key_rows_for(false)
}

/// ui: [`key_rows`] for the viewer (`host` false: the [`HOST_ROWS`] are left out) or a host (every row; a
/// row the host cannot use stays listed with its note).
pub fn key_rows_for(host: bool) -> Vec<KeyRow> {
    let shown = |ci: usize| host || !HOST_ROWS.contains(&COMMANDS[ci].id);
    let mut rows: Vec<KeyRow> = Vec::new();
    for r in all_key_rows() {
        match r {
            KeyRow::Missing(_) => {}
            KeyRow::Cmd(ci) if !shown(ci) => {}
            KeyRow::Spacer if rows.last().is_none_or(|l| *l == KeyRow::Spacer) => {}
            r => rows.push(r),
        }
    }
    while rows.last() == Some(&KeyRow::Spacer) {
        rows.pop();
    }
    rows
}

/// [`key_rows_for`] followed by the Mods category: a spacer, [`KeyRow::ModsHeading`] and one [`KeyRow::Mod`] per
/// registered mod keybind (`mods` of them; no category when there are none).
pub fn key_rows_with_mods(host: bool, mods: usize) -> Vec<KeyRow> {
    let mut rows = key_rows_for(host);
    if mods > 0 {
        rows.push(KeyRow::Spacer);
        rows.push(KeyRow::ModsHeading);
        rows.extend((0..mods).map(KeyRow::Mod));
    }
    rows
}

/// Every Controls row: [`GAME_COMMANDS`] in the game's order with its spacer rows, then a spacer, [`KeyRow::Viewer`]
/// and the commands the game does not have, in [`COMMANDS`] order (HOST POLICY: after the game's rows; the heading is
/// AUTHORED, the game has none). Every command appears exactly once.
pub fn all_key_rows() -> Vec<KeyRow> {
    let mut rows: Vec<KeyRow> = GAME_COMMANDS
        .iter()
        .map(|g| match *g {
            SPACER => KeyRow::Spacer,
            g => COMMANDS.iter().position(|c| c.game_name == Some(g)).map_or(KeyRow::Missing(g), KeyRow::Cmd),
        })
        .collect();
    rows.push(KeyRow::Spacer);
    rows.push(KeyRow::Viewer);
    rows.extend((0..COMMANDS.len()).filter(|&ci| !COMMANDS[ci].game_name.is_some_and(|g| GAME_COMMANDS.contains(&g))).map(KeyRow::Cmd));
    rows
}

/// The two bindings of every command.
#[derive(Clone, Debug, PartialEq)]
pub struct Bindings {
    pub slots: Vec<[Option<Input>; 2]>,
}

impl Default for Bindings {
    fn default() -> Self {
        Bindings { slots: COMMANDS.iter().map(|c| c.defaults).collect() }
    }
}

impl Bindings {
    pub fn get(&self, cmd: usize, slot: usize) -> Option<Input> {
        self.slots.get(cmd).and_then(|s| s[slot.min(1)])
    }

    /// Binds `input` to (cmd, slot); clears it wherever else it is bound (HYPOTHESIS conflict rule).
    /// Returns the (command, slot) pairs that were cleared.
    pub fn assign(&mut self, cmd: usize, slot: usize, input: Input) -> Vec<(usize, usize)> {
        if cmd >= self.slots.len() {
            return Vec::new();
        }
        let slot = slot.min(1);
        let mut cleared = Vec::new();
        for (c, s) in self.slots.iter_mut().enumerate() {
            for (i, x) in s.iter_mut().enumerate() {
                if *x == Some(input) && !(c == cmd && i == slot) {
                    *x = None;
                    cleared.push((c, i));
                }
            }
        }
        if let Some(s) = self.slots.get_mut(cmd) {
            s[slot] = Some(input);
        }
        cleared
    }

    pub fn clear(&mut self, cmd: usize, slot: usize) {
        if let Some(s) = self.slots.get_mut(cmd) {
            s[slot.min(1)] = None;
        }
    }

    pub fn unbound(&self, cmd: usize) -> bool {
        self.slots.get(cmd).is_some_and(|s| s[0].is_none() && s[1].is_none())
    }

    /// First configured label per slot, using Key 2 when Key 1 is clear.
    pub fn skill_key_labels(&self, strings: impl Fn(&str) -> Option<String>) -> [Option<String>; SKILL_BINDING_SLOTS] {
        std::array::from_fn(|i| {
            let id = format!("skill{}", i + 1);
            let cmd = COMMANDS.iter().position(|c| c.id == id)?;
            let key = self.get(cmd, 0).or_else(|| self.get(cmd, 1))?;
            Some(key.name_key().resolve(&strings).to_uppercase())
        })
    }

    /// Whether the physical gameplay mouse button is assigned to a command.
    pub fn claims_mouse(&self, button: u8) -> bool {
        self.slots.iter().any(|slot| slot.contains(&Some(Input::Mouse(button))))
    }

    /// Explicit skill edits in Controls take precedence over fallback gameplay panel shortcuts.
    pub fn claims_skill_remap(&self, input: Input, shift: bool) -> bool {
        self.claims_skill_remap_with_mods(input, shift, false)
    }

    /// Apply Shift and Ctrl chord resolution matching [`Self::remap_gameplay`] before testing a key.
    pub fn claims_skill_remap_with_mods(&self, input: Input, shift: bool, ctrl: bool) -> bool {
        if input == Input::Key(0x1b) {
            return false;
        }
        let matches_skill = |candidate: Input| {
            self.slots
                .iter()
                .zip(COMMANDS)
                .take(SKILL_BINDING_SLOTS)
                .any(|(slots, command)| *slots != command.defaults && slots.contains(&Some(candidate)))
        };
        match input {
            Input::Key(vk) => {
                let shift_chord = shift && self.slots.iter().any(|s| s.contains(&Some(Input::ShiftKey(vk))));
                let ctrl_chord = ctrl && self.slots.iter().any(|s| s.contains(&Some(Input::CtrlKey(vk))));
                if shift_chord || ctrl_chord {
                    (shift_chord && matches_skill(Input::ShiftKey(vk)))
                        || (ctrl_chord && matches_skill(Input::CtrlKey(vk)))
                } else {
                    matches_skill(Input::Key(vk))
                }
            }
            other => matches_skill(other),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut m = serde_json::Map::new();
        for (c, s) in COMMANDS.iter().zip(&self.slots) {
            m.insert(c.id.into(), json!([s[0].map(|i| i.token()), s[1].map(|i| i.token())]));
        }
        json!({ "ui": "key bindings (Key 1, Key 2) of the d2rvs viewer", "version": 1, "bindings": Value::Object(m) })
    }

    /// Unknown commands are ignored. A command missing from the file (added after the file was written) gets its
    /// defaults, except an input that a command in the file already uses: the user's binding wins (HOST POLICY).
    pub fn from_json(v: &Value) -> Self {
        Self::from_json_over(v, Bindings::default())
    }

    /// [`Self::from_json`] over another product's defaults (`base`: the rows a file leaves out).
    pub fn from_json_over(v: &Value, base: Bindings) -> Self {
        let mut b = base;
        if let Some(m) = v.get("bindings").and_then(Value::as_object) {
            let mut present = vec![false; COMMANDS.len()];
            for (ci, c) in COMMANDS.iter().enumerate() {
                if let Some(Value::Array(a)) = m.get(c.id) {
                    present[ci] = true;
                    for slot in 0..2 {
                        b.slots[ci][slot] = a.get(slot).and_then(Value::as_str).and_then(Input::from_token);
                    }
                }
            }
            // Missing host rows yield colliding slots to present gameplay/host rows, else strip viewer-only rows.
            let missing: Vec<usize> = (0..COMMANDS.len()).filter(|&ci| !present[ci] && HOST_ROWS.contains(&COMMANDS[ci].id)).collect();
            for ci in missing {
                let claimed: Vec<Input> = (0..COMMANDS.len())
                    .filter(|&pi| present[pi] && (COMMANDS[pi].game_name.is_some() || HOST_ROWS.contains(&COMMANDS[pi].id)))
                    .flat_map(|pi| b.slots[pi].iter().flatten().copied())
                    .collect();
                let mut own = Vec::new();
                for x in b.slots[ci].iter_mut() {
                    if let Some(i) = *x {
                        if claimed.contains(&i) {
                            *x = None;
                        } else {
                            own.push(i);
                        }
                    }
                }
                for oi in (0..COMMANDS.len()).filter(|&oi| present[oi] && COMMANDS[oi].game_name.is_none()) {
                    for x in b.slots[oi].iter_mut() {
                        if x.is_some_and(|i| own.contains(&i)) {
                            *x = None;
                        }
                    }
                }
                present[ci] = true;
            }
            let used: Vec<Input> = b.slots.iter().zip(&present).filter(|(_, p)| **p).flat_map(|(s, _)| s.iter().flatten().copied()).collect();
            for (ci, p) in present.iter().enumerate() {
                if !p {
                    for x in b.slots[ci].iter_mut() {
                        if x.is_some_and(|i| used.contains(&i)) {
                            *x = None;
                        }
                    }
                }
            }
        }
        b
    }

    /// The document text (unreadable text = the defaults).
    pub fn from_text(text: &str) -> Self {
        Self::from_text_over(text, Bindings::default())
    }

    /// [`Self::from_text`] over another product's defaults (unreadable text = `base`).
    pub fn from_text_over(text: &str, base: Bindings) -> Self {
        serde_json::from_str::<Value>(text.strip_prefix('\u{feff}').unwrap_or(text)).map(|v| Bindings::from_json_over(&v, base.clone())).unwrap_or(base)
    }

    /// A host document: only the rows that differ from `defaults` (explicit rows, `[null, null]` = unbound),
    /// stamped `defaults_revision: revision`; same `ui` / `version` keys as [`Self::to_json`].
    pub fn to_json_changed(&self, defaults: &Bindings, revision: u32) -> Value {
        let mut m = serde_json::Map::new();
        for ((c, s), d) in COMMANDS.iter().zip(&self.slots).zip(&defaults.slots) {
            if s != d {
                m.insert(c.id.into(), json!([s[0].map(|i| i.token()), s[1].map(|i| i.token())]));
            }
        }
        json!({
            "ui": "key bindings (Key 1, Key 2) of the d2rvs viewer",
            "version": 1,
            DEFAULTS_REVISION: revision,
            "bindings": Value::Object(m),
        })
    }

    /// A host document over `defaults`. Explicit rows = rows in the document; for a document older than
    /// `revision` (its `defaults_revision`, absent = 0) whose `previous` defaults are known, a row equal to that
    /// row of `previous` — or whose only difference from `previous` is a slot cleared because another explicit row
    /// in the document now holds that key — counts as untouched (old documents saved every row). Explicit rows keep
    /// exactly their slots; every other row takes `defaults` minus the inputs any explicit row holds. Unknown rows
    /// are ignored.
    pub fn from_json_host(v: &Value, defaults: &Bindings, revision: u32, previous: fn(u32) -> Option<Bindings>) -> Bindings {
        let Some(rows) = v.get("bindings").and_then(Value::as_object) else { return defaults.clone() };
        let doc_rev = v.get(DEFAULTS_REVISION).and_then(Value::as_u64).map_or(0, |r| u32::try_from(r).unwrap_or(u32::MAX));
        let prev = if doc_rev < revision { previous(doc_rev) } else { None };
        fn parse_slot(v: Option<&Value>) -> Option<Option<Input>> {
            match v? {
                Value::Null => Some(None),
                Value::String(s) => Input::from_token(s).map(Some),
                _ => None,
            }
        }
        let mut saved: Vec<Option<[Option<Input>; 2]>> = vec![None; COMMANDS.len()];
        for (ci, c) in COMMANDS.iter().enumerate() {
            let Some(Value::Array(a)) = rows.get(c.id) else { continue };
            if a.len() != 2 {
                continue;
            }
            if let (Some(s0), Some(s1)) = (parse_slot(a.first()), parse_slot(a.get(1))) {
                saved[ci] = Some([s0, s1]);
            }
        }
        let added_inputs: Vec<Input> = if let Some(ref p) = prev {
            saved
                .iter()
                .enumerate()
                .filter_map(|(ci, s)| s.map(|slots| (ci, slots)))
                .flat_map(|(ci, slots)| {
                    let prev_slots = p.slots.get(ci).copied().unwrap_or([None, None]);
                    (0..2).filter_map(move |slot| slots[slot].filter(|&i| prev_slots[slot] != Some(i)))
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut b = defaults.clone();
        let mut explicit = vec![false; COMMANDS.len()];
        for (ci, slots) in saved.into_iter().enumerate().filter_map(|(ci, s)| s.map(|slots| (ci, slots))) {
            if let Some(ref p) = prev {
                let prev_slots = p.slots.get(ci).copied().unwrap_or([None, None]);
                let untouched_or_displaced = (0..2).all(|slot| {
                    slots[slot] == prev_slots[slot]
                        || (slots[slot].is_none() && prev_slots[slot].is_some_and(|old| added_inputs.contains(&old)))
                });
                if untouched_or_displaced {
                    continue;
                }
            }
            b.slots[ci] = slots;
            explicit[ci] = true;
        }
        let claimed: Vec<Input> = b.slots.iter().zip(&explicit).filter(|(_, e)| **e).flat_map(|(s, _)| s.iter().flatten().copied()).collect();
        for (s, _) in b.slots.iter_mut().zip(&explicit).filter(|(_, e)| !**e) {
            for x in s.iter_mut().filter(|x| x.is_some_and(|i| claimed.contains(&i))) {
                *x = None;
            }
        }
        b
    }

    /// [`Self::from_json_host`] of the text (BOM stripped; unreadable text = `defaults`).
    pub fn from_text_host(text: &str, defaults: &Bindings, revision: u32, previous: fn(u32) -> Option<Bindings>) -> Bindings {
        serde_json::from_str::<Value>(text.strip_prefix('\u{feff}').unwrap_or(text))
            .map(|v| Bindings::from_json_host(&v, defaults, revision, previous))
            .unwrap_or_else(|_| defaults.clone())
    }

    pub fn to_text(&self) -> String {
        let mut s = serde_json::to_string_pretty(&self.to_json()).unwrap_or_default();
        s.push('\n');
        s
    }

    /// Physical input of one frame -> the input today's code expects, including
    /// unbound wheel input for the free-fly camera.
    pub fn remap(&self, phys: &Phys) -> Remapped {
        self.remap_gameplay(phys, true)
    }

    /// On foot, only assigned wheel directions can reach the skill bar.
    pub fn remap_gameplay(&self, phys: &Phys, free_fly: bool) -> Remapped {
        let mut out = Remapped { keys: [false; 256], pressed: Vec::new(), wheel: 0, mouse_pressed: Vec::new() };
        // inputs any command uses today (so a rebound default stops working at its old place)
        let mut legacy_keys = [false; 256];
        // keys whose old handler reads Shift (a Shift chord command exists for them: M, P, L)
        let mut shift_read = [false; 256];
        for c in COMMANDS {
            if c.legacy == NO_VIEWER_INPUT { continue; }
            if let Some(v) = key_of(c.legacy) {
                legacy_keys[v & 0xFF] = true;
            }
            if let Input::ShiftKey(v) = c.legacy {
                shift_read[v as usize & 0xFF] = true;
            }
            for d in c.defaults.iter().flatten() {
                if let Some(v) = key_of(*d) {
                    legacy_keys[v & 0xFF] = true;
                }
            }
        }
        let mut bound_keys = [false; 256];
        let mut chord_bound = [false; 256];
        let mut ctrl_chord_bound = [false; 256];
        let mut wheel_bound = [false; 2];
        let mut mouse_bound = [false; 6];
        for (c, s) in COMMANDS.iter().zip(&self.slots) {
            if c.legacy == NO_VIEWER_INPUT { continue; }
            for i in s.iter().flatten() {
                match i {
                    Input::Key(v) => bound_keys[*v as usize & 0xFF] = true,
                    Input::ShiftKey(v) => {
                        bound_keys[*v as usize & 0xFF] = true;
                        chord_bound[*v as usize & 0xFF] = true;
                    }
                    Input::CtrlKey(v) => {
                        bound_keys[*v as usize & 0xFF] = true;
                        ctrl_chord_bound[*v as usize & 0xFF] = true;
                    }
                    Input::WheelUp => wheel_bound[0] = true,
                    Input::WheelDown => wheel_bound[1] = true,
                    Input::Mouse(b) => mouse_bound[(*b as usize).min(5)] = true,
                }
            }
        }
        let shift = VK_SHIFTS.iter().any(|&v| phys.keys[v as usize]);
        let ctrl = VK_CTRLS.iter().any(|&v| phys.keys[v as usize]);
        // a key pressed with Shift or Ctrl held goes to its bound chord, else to the plain key
        let chord = |v: usize| shift && chord_bound[v & 0xFF];
        let ctrl_chord = |v: usize| ctrl && ctrl_chord_bound[v & 0xFF];
        // Shift as the old handlers must see it: Some(true) after a chord command, Some(false) after a plain
        // command on a Shift-reading key (a rebound "preset next" pressed while running stays "next")
        let mut force_shift: Option<bool> = None;
        let mut force_ctrl: Option<bool> = None;
        // The old F1–F8 aliases remain available for untouched slots. A saved remap or clear
        // takes ownership of its slot, so the former alias no longer fires silently.
        for (c, slots) in COMMANDS.iter().zip(&self.slots) {
            if let Input::Key(v @ 0x31..=0x38) = c.legacy {
                legacy_keys[usize::from(v + 0x3f)] = *slots != c.defaults;
            }
        }
        let passthrough = |vk: usize| !legacy_keys[vk & 0xFF] && !bound_keys[vk & 0xFF];
        for vk in 0..256 {
            if passthrough(vk) {
                out.keys[vk] = phys.keys[vk];
            }
        }
        for &vk in &phys.pressed {
            if passthrough(vk) {
                out.pressed.push(vk);
            }
        }
        // Unassigned wheel input still moves the free-fly camera.
        let active_wheel_is_bound = (phys.wheel > 0 && wheel_bound[0]) || (phys.wheel < 0 && wheel_bound[1]);
        let wheel_through = if free_fly && !active_wheel_is_bound { phys.wheel } else { 0 };
        for b in &phys.mouse_pressed {
            if !mouse_bound[(*b as usize).min(5)] {
                out.mouse_pressed.push(*b);
            }
        }
        for (ci, c) in COMMANDS.iter().enumerate() {
            if c.legacy == NO_VIEWER_INPUT { continue; }
            let s = &self.slots[ci];
            let held = s.iter().flatten().any(|i| match i {
                Input::Key(v) => phys.keys[*v as usize & 0xFF] && !chord(*v as usize) && !ctrl_chord(*v as usize),
                Input::ShiftKey(v) => phys.keys[*v as usize & 0xFF] && chord(*v as usize),
                Input::CtrlKey(v) => phys.keys[*v as usize & 0xFF] && ctrl_chord(*v as usize),
                Input::Mouse(b) => phys.mouse_held.get(*b as usize).copied().unwrap_or(false),
                Input::WheelUp => c.kind == Kind::Held && phys.wheel > 0,
                Input::WheelDown => c.kind == Kind::Held && phys.wheel < 0,
            });
            let presses: i32 = s
                .iter()
                .flatten()
                .map(|i| match i {
                    Input::Key(v) => phys.pressed.iter().filter(|&&p| p == *v as usize && !chord(p) && !ctrl_chord(p)).count() as i32,
                    Input::ShiftKey(v) => phys.pressed.iter().filter(|&&p| p == *v as usize && chord(p)).count() as i32,
                    Input::CtrlKey(v) => phys.pressed.iter().filter(|&&p| p == *v as usize && ctrl_chord(p)).count() as i32,
                    Input::Mouse(b) => phys.mouse_pressed.iter().filter(|&&p| p == *b).count() as i32,
                    Input::WheelUp => phys.wheel.max(0),
                    Input::WheelDown => (-phys.wheel).max(0),
                })
                .sum();
            match c.legacy {
                Input::Key(v) => {
                    if held {
                        out.keys[v as usize & 0xFF] = true;
                    }
                    if c.kind == Kind::Press {
                        for _ in 0..presses {
                            out.pressed.push(v as usize);
                        }
                        if presses > 0 && shift_read[v as usize & 0xFF] {
                            force_shift = Some(false);
                        }
                    }
                }
                Input::ShiftKey(v) => {
                    for _ in 0..presses {
                        out.pressed.push(v as usize);
                    }
                    if presses > 0 {
                        force_shift = Some(true);
                    }
                }
                Input::CtrlKey(v) => {
                    for _ in 0..presses {
                        out.pressed.push(v as usize);
                    }
                    if presses > 0 {
                        force_ctrl = Some(true);
                    }
                }
                Input::WheelUp => out.wheel += presses,
                Input::WheelDown => out.wheel -= presses,
                Input::Mouse(b) => {
                    for _ in 0..presses {
                        out.mouse_pressed.push(b);
                    }
                }
            }
        }
        // the wheel's own default use (skill prev / next on foot, fly zoom) stays the old code's:
        // a wheel direction bound to Select Previous / Next Skill passes as wheel, not as a key.
        let prev = COMMANDS.iter().position(|c| c.id == "skill_prev");
        let next = COMMANDS.iter().position(|c| c.id == "skill_next");
        for (cmd, dir, input) in [(prev, 1, Input::WheelUp), (next, -1, Input::WheelDown)] {
            if let Some(ci) = cmd {
                if self.slots[ci].contains(&Some(input)) {
                    let n = if dir > 0 { phys.wheel.max(0) } else { (-phys.wheel).max(0) };
                    // undo the key presses added above for the wheel, give it back as wheel
                    for _ in 0..n {
                        if let Some(p) = out.pressed.iter().rposition(|&p| Some(p) == key_of(COMMANDS[ci].legacy)) {
                            out.pressed.remove(p);
                        }
                    }
                    out.wheel += dir * n;
                }
            }
        }
        out.wheel += wheel_through;
        if let Some(f) = force_shift {
            out.keys[0x10] = f;
        }
        if let Some(f) = force_ctrl {
            out.keys[0x11] = f;
        }
        out
    }
}

/// HUD key marks (`{X}` in the viewer's HUD rows, hudkeys markup) and the commands they name: (mark text, the
/// binding slot the mark shows by default, commands). A mark is rewritten only when one of its commands is bound
/// differently from its defaults, so the default HUD text stays exactly as the owners wrote it. Marks for inputs
/// that are not commands (WHEEL, RMB, LEFT CLICK/HOLD, RMB+WHEEL, ESC) stay as written.
pub const HUD_MARKS: &[(&str, usize, &[&str])] = &[
    ("WASD", 0, &["fly_forward", "fly_left", "fly_back", "fly_right"]),
    ("Z/X", 1, &["zoom_in", "zoom_out"]),
    ("+/-", 0, &["fly_faster", "fly_slower"]),
    ("UP/DOWN", 0, &["skill_prev", "skill_next"]),
    ("1-8", 0, &["skill1", "skill2", "skill3", "skill4", "skill5", "skill6", "skill7", "skill8"]),
    ("O", 1, &["view"]),
    ("F", 0, &["fly_toggle"]),
    ("M", 0, &["automap"]),
    ("H", 0, &["hud"]),
    ("K", 0, &["record"]),
    ("N", 0, &["nr"]),
    ("P", 0, &["nr_preset"]),
    ("L", 0, &["nr_style"]),
    ("V", 0, &["avatar"]),
    ("G", 0, &["weapons"]),
];

impl Bindings {
    /// The HUD text of one command: its binding in `slot`, else its other binding, else the game's "None"
    /// (`KeyNone`), upper case as the HUD rows are.
    pub fn hud_label(&self, cmd: usize, slot: usize, strings: &dyn Fn(&str) -> Option<String>) -> String {
        let i = self.get(cmd, slot).or_else(|| self.get(cmd, 1 - slot.min(1)));
        match i {
            Some(i) => i.name_key().resolve(strings),
            None => strings("KeyNone").unwrap_or_else(|| "None".into()),
        }
        .to_uppercase()
    }

    /// Rewrites the `{X}` key marks of a HUD row to the bound keys ([`HUD_MARKS`]). Several commands under one mark:
    /// single characters run together as the mark does ("WASD"), anything longer is joined with "/".
    pub fn hud_keys(&self, line: &str, strings: &dyn Fn(&str) -> Option<String>) -> String {
        // one pass over the marks, so a rewritten mark is never read again as another mark
        let mut out = String::with_capacity(line.len());
        let mut rest = line;
        while let Some(open) = rest.find('{') {
            let Some(len) = rest[open..].find('}') else { break };
            let mark = &rest[open + 1..open + len];
            out.push_str(&rest[..open]);
            out.push('{');
            out.push_str(&self.hud_mark(mark, strings).unwrap_or_else(|| mark.to_string()));
            out.push('}');
            rest = &rest[open + len + 1..];
        }
        out.push_str(rest);
        out
    }

    /// The text for one mark, or None to keep it ([`HUD_MARKS`]).
    fn hud_mark(&self, mark: &str, strings: &dyn Fn(&str) -> Option<String>) -> Option<String> {
        let (_, slot, cmds) = HUD_MARKS.iter().find(|m| m.0 == mark)?;
        let idx: Vec<usize> = cmds.iter().filter_map(|id| COMMANDS.iter().position(|c| c.id == *id)).collect();
        if idx.iter().all(|&ci| self.slots[ci] == COMMANDS[ci].defaults) {
            return None;
        }
        let labels: Vec<String> = idx.iter().map(|&ci| self.hud_label(ci, *slot, strings)).collect();
        let joint = if labels.iter().all(|l| l.chars().count() == 1) && !mark.contains('/') { "" } else { "/" };
        Some(labels.join(joint))
    }
}

/// The keyboard key of an input (a Shift chord's key too).
fn key_of(i: Input) -> Option<usize> {
    match i {
        Input::Key(v) | Input::ShiftKey(v) | Input::CtrlKey(v) => Some(v as usize),
        _ => None,
    }
}

/// Physical input of a frame (window messages).
pub struct Phys {
    pub keys: [bool; 256],
    pub pressed: Vec<usize>,
    pub wheel: i32,
    /// index 1..=5
    pub mouse_held: [bool; 6],
    pub mouse_pressed: Vec<u8>,
}

impl Default for Phys {
    fn default() -> Self {
        Phys { keys: [false; 256], pressed: Vec::new(), wheel: 0, mouse_held: [false; 6], mouse_pressed: Vec::new() }
    }
}

pub struct Remapped {
    pub keys: [bool; 256],
    pub pressed: Vec<usize>,
    /// wheel notches for the old code (+ = up)
    pub wheel: i32,
    pub mouse_pressed: Vec<u8>,
}

/// Heading of the mod keybinds category in the Controls list (AUTHORED).
pub const MODS_HEADING: &str = "Mods";

/// Document key of the saved mod keybinds.
const MOD_DOC_KEY: &str = "mod_bindings";

/// Named keys of [`Input::from_key_name`]: lower-case name, virtual-key code.
const KEY_NAMES: &[(&str, u16)] = &[
    ("backspace", 0x08), ("back", 0x08), ("tab", 0x09), ("enter", 0x0D), ("return", 0x0D), ("pause", 0x13),
    ("capslock", 0x14), ("capital", 0x14), ("escape", 0x1B), ("esc", 0x1B), ("space", 0x20),
    ("pageup", 0x21), ("prior", 0x21), ("pagedown", 0x22), ("next", 0x22), ("end", 0x23), ("home", 0x24),
    ("left", 0x25), ("up", 0x26), ("right", 0x27), ("down", 0x28), ("printscreen", 0x2C), ("snapshot", 0x2C),
    ("insert", 0x2D), ("ins", 0x2D), ("delete", 0x2E), ("del", 0x2E),
    ("multiply", 0x6A), ("numpadmultiply", 0x6A), ("add", 0x6B), ("numpadadd", 0x6B),
    ("subtract", 0x6D), ("numpadsubtract", 0x6D), ("decimal", 0x6E), ("numpaddecimal", 0x6E),
    ("divide", 0x6F), ("numpaddivide", 0x6F), ("numlock", 0x90), ("scrolllock", 0x91), ("scroll", 0x91),
    ("semicolon", 0xBA), ("equal", 0xBB), ("equals", 0xBB), ("plus", 0xBB), ("comma", 0xBC),
    ("minus", 0xBD), ("period", 0xBE), ("slash", 0xBF), ("tilde", 0xC0), ("grave", 0xC0), ("backquote", 0xC0),
    ("lbracket", 0xDB), ("backslash", 0xDC), ("rbracket", 0xDD), ("apostrophe", 0xDE), ("quote", 0xDE),
    ("ctrl", 0x11), ("control", 0x11), ("alt", 0x12), ("menu", 0x12),
];

impl Input {
    /// A key from its manifest name (`F5`, `M`, `Space`, `Numpad3`, `Mouse 4`, `WheelUp`, `Shift+P`; case and spaces ignored), or a stored token.
    pub fn from_key_name(name: &str) -> Option<Input> {
        let compact: String = name.chars().filter(|c| !c.is_whitespace() && *c != '-' && *c != '_').collect::<String>().to_ascii_lowercase();
        if compact.is_empty() {
            return None;
        }
        if let Some(rest) = compact.strip_prefix("shift+") {
            return match Input::from_key_name(rest)? {
                Input::Key(vk) if !VK_SHIFTS.contains(&vk) => Some(Input::ShiftKey(vk)),
                _ => None,
            };
        }
        if let Some(rest) = compact.strip_prefix("ctrl+").or_else(|| compact.strip_prefix("control+")) {
            return match Input::from_key_name(rest)? {
                Input::Key(vk) if !VK_CTRLS.contains(&vk) => Some(Input::CtrlKey(vk)),
                _ => None,
            };
        }
        if let Some(n) = compact.strip_prefix("mouse").or_else(|| compact.strip_prefix("button")) {
            return match n {
                "wheelup" => Some(Input::WheelUp),
                "wheeldown" => Some(Input::WheelDown),
                n => n.parse().ok().filter(|b| (1..=5).contains(b)).map(Input::Mouse),
            };
        }
        match compact.as_str() {
            "wheelup" => return Some(Input::WheelUp),
            "wheeldown" => return Some(Input::WheelDown),
            _ => {}
        }
        if let [c] = compact.as_bytes() {
            if c.is_ascii_alphanumeric() {
                return Some(Input::Key(u16::from(c.to_ascii_uppercase())));
            }
        }
        if let Some(n) = compact.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()).filter(|n| (1..=24).contains(n)) {
            return Some(Input::Key(0x6F + n));
        }
        if let Some(n) = compact.strip_prefix("numpad").and_then(|n| n.parse::<u16>().ok()).filter(|n| *n <= 9) {
            return Some(Input::Key(0x60 + n));
        }
        if let Some((_, vk)) = KEY_NAMES.iter().find(|(n, _)| *n == compact) {
            return Some(Input::Key(*vk));
        }
        Input::from_token(&compact)
    }
}

/// One mod keybind a host registers (mod-agnostic: filled from a manifest keybind declaration).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModKeybindSpec {
    pub mod_id: String,
    /// the action id reported back as the logical input action
    pub action_id: String,
    pub label: String,
    /// the default Key 1; None: unbound until the user binds it
    pub default_key: Option<Input>,
    /// the optional default Key 2
    pub default_secondary: Option<Input>,
}

/// The registered Mods rows plus the user's saved bindings per mod and action (kept while a mod is unregistered).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModBindings {
    specs: Vec<ModKeybindSpec>,
    /// mod id -> action id -> [Key 1, Key 2], only rows that differ from their default
    overrides: std::collections::BTreeMap<String, std::collections::BTreeMap<String, [Option<Input>; 2]>>,
}

impl ModBindings {
    pub fn len(&self) -> usize {
        self.specs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    pub fn specs(&self) -> &[ModKeybindSpec] {
        &self.specs
    }

    pub fn index_of(&self, mod_id: &str, action_id: &str) -> Option<usize> {
        self.specs.iter().position(|s| s.mod_id == mod_id && s.action_id == action_id)
    }

    /// Replaces the rows of `mod_id` with `specs` (other mods' and repeated actions are ignored); returns the rows registered.
    pub fn register_mod(&mut self, mod_id: &str, specs: impl IntoIterator<Item = ModKeybindSpec>) -> usize {
        self.unregister_mod(mod_id);
        let mut n = 0;
        for s in specs {
            if s.mod_id == mod_id && self.index_of(mod_id, &s.action_id).is_none() {
                self.specs.push(s);
                n += 1;
            }
        }
        self.normalize();
        n
    }

    /// Removes a mod's rows (its saved bindings stay); returns the number removed.
    pub fn unregister_mod(&mut self, mod_id: &str) -> usize {
        let before = self.specs.len();
        self.specs.retain(|s| s.mod_id != mod_id);
        before - self.specs.len()
    }

    /// Drops saved bindings that equal their registered default.
    fn normalize(&mut self) {
        for s in &self.specs {
            let default = [s.default_key, s.default_secondary];
            if let Some(m) = self.overrides.get_mut(&s.mod_id) {
                if m.get(&s.action_id) == Some(&default) {
                    m.remove(&s.action_id);
                }
            }
        }
        self.overrides.retain(|_, m| !m.is_empty());
    }

    fn slots_of(&self, s: &ModKeybindSpec) -> [Option<Input>; 2] {
        self.overrides.get(&s.mod_id).and_then(|m| m.get(&s.action_id)).copied().unwrap_or([s.default_key, s.default_secondary])
    }

    /// The two bindings of row `idx`.
    pub fn slots(&self, idx: usize) -> Option<[Option<Input>; 2]> {
        self.specs.get(idx).map(|s| self.slots_of(s))
    }

    pub fn get(&self, idx: usize, slot: usize) -> Option<Input> {
        self.slots(idx).and_then(|s| s[slot.min(1)])
    }

    /// Sets one binding of row `idx` with no conflict handling ([`assign_row`] does that).
    pub fn set(&mut self, idx: usize, slot: usize, input: Option<Input>) {
        let Some(s) = self.specs.get(idx) else { return };
        let mut slots = self.slots_of(s);
        slots[slot.min(1)] = input;
        let (m, a) = (s.mod_id.clone(), s.action_id.clone());
        self.overrides.entry(m).or_default().insert(a, slots);
        self.normalize();
    }

    pub fn unbound(&self, idx: usize) -> bool {
        self.slots(idx).is_some_and(|s| s[0].is_none() && s[1].is_none())
    }

    /// Row `idx` back to its manifest default.
    pub fn reset_row(&mut self, idx: usize) {
        if let Some(s) = self.specs.get(idx) {
            if let Some(m) = self.overrides.get_mut(&s.mod_id) {
                m.remove(&s.action_id);
            }
            self.overrides.retain(|_, m| !m.is_empty());
        }
    }

    /// Every row back to its default, saved bindings of unregistered mods too.
    pub fn reset_all(&mut self) {
        self.overrides.clear();
    }

    /// The (mod id, action id) pairs bound to `input`, in row order.
    pub fn actions_for(&self, input: Input) -> Vec<(&str, &str)> {
        self.specs
            .iter()
            .filter(|s| self.slots_of(s).contains(&Some(input)))
            .map(|s| (s.mod_id.as_str(), s.action_id.as_str()))
            .collect()
    }

    /// Takes the saved bindings of `other` (read from the document), keeping the registered rows.
    pub fn replace_overrides(&mut self, other: &ModBindings) {
        self.overrides = other.overrides.clone();
        self.normalize();
    }

    /// The saved bindings as the document's `mod_bindings` value (None when all are defaults).
    pub fn overrides_json(&self) -> Option<Value> {
        if self.overrides.is_empty() {
            return None;
        }
        let mut mods = serde_json::Map::new();
        for (m, actions) in &self.overrides {
            let mut a = serde_json::Map::new();
            for (id, s) in actions {
                a.insert(id.clone(), json!([s[0].map(|i| i.token()), s[1].map(|i| i.token())]));
            }
            mods.insert(m.clone(), Value::Object(a));
        }
        Some(Value::Object(mods))
    }

    /// The saved bindings of a bindings document, no rows registered.
    pub fn from_json(v: &Value) -> Self {
        let mut out = ModBindings::default();
        let Some(mods) = v.get(MOD_DOC_KEY).and_then(Value::as_object) else { return out };
        for (m, actions) in mods {
            let Some(actions) = actions.as_object() else { continue };
            for (id, slots) in actions {
                let Some(a) = slots.as_array() else { continue };
                let token = |i: usize| a.get(i).and_then(Value::as_str).and_then(Input::from_token);
                out.overrides.entry(m.clone()).or_default().insert(id.clone(), [token(0), token(1)]);
            }
        }
        out
    }

    /// [`Self::from_json`] of the document text (unreadable text: none).
    pub fn from_text(text: &str) -> Self {
        serde_json::from_str::<Value>(text.strip_prefix('\u{feff}').unwrap_or(text)).map(|v| Self::from_json(&v)).unwrap_or_default()
    }
}

/// The Controls row address of mod row `idx` (after every [`COMMANDS`] index).
pub const fn mod_row(idx: usize) -> usize {
    COMMANDS.len() + idx
}

/// The mod row index of a Controls row address, None for a stock command.
pub const fn as_mod_row(row: usize) -> Option<usize> {
    row.checked_sub(COMMANDS.len())
}

/// The bindings document: the stock bindings plus a `mod_bindings` key when a mod key was changed.
pub fn document_json(stock: &Bindings, mods: &ModBindings) -> Value {
    with_mod_overrides(stock.to_json(), mods)
}

fn with_mod_overrides(mut v: Value, mods: &ModBindings) -> Value {
    if let (Some(m), Some(o)) = (v.as_object_mut(), mods.overrides_json()) {
        m.insert(MOD_DOC_KEY.into(), o);
    }
    v
}

fn pretty_text(v: &Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

/// [`document_json`] as the file text.
pub fn document_text(stock: &Bindings, mods: &ModBindings) -> String {
    pretty_text(&document_json(stock, mods))
}

/// [`document_text`] for a host: [`Bindings::to_json_changed`] plus `mod_bindings`.
pub fn host_document_text(stock: &Bindings, mods: &ModBindings, defaults: &Bindings, revision: u32) -> String {
    pretty_text(&with_mod_overrides(stock.to_json_changed(defaults, revision), mods))
}

/// One of the two bindings of a Controls row (stock command or mod row, [`mod_row`]).
pub fn row_input(stock: &Bindings, mods: &ModBindings, row: usize, slot: usize) -> Option<Input> {
    match as_mod_row(row) {
        Some(k) => mods.get(k, slot),
        None => stock.get(row, slot),
    }
}

/// Whether both bindings of a Controls row are clear.
pub fn row_unbound(stock: &Bindings, mods: &ModBindings, row: usize) -> bool {
    match as_mod_row(row) {
        Some(k) => mods.unbound(k),
        None => stock.unbound(row),
    }
}

/// [`Bindings::assign`] across stock commands and mod rows; returns the cleared (row, slot) pairs.
pub fn assign_row(stock: &mut Bindings, mods: &mut ModBindings, row: usize, slot: usize, input: Input) -> Vec<(usize, usize)> {
    let slot = slot.min(1);
    let target = match as_mod_row(row) {
        Some(k) if k >= mods.len() => return Vec::new(),
        Some(_) => None,
        None if row >= stock.slots.len() => return Vec::new(),
        None => Some((row, slot)),
    };
    let mut cleared = Vec::new();
    for (c, s) in stock.slots.iter_mut().enumerate() {
        for (i, x) in s.iter_mut().enumerate() {
            if *x == Some(input) && target != Some((c, i)) {
                *x = None;
                cleared.push((c, i));
            }
        }
    }
    for k in 0..mods.len() {
        for i in 0..2 {
            if mods.get(k, i) == Some(input) && !(as_mod_row(row) == Some(k) && i == slot) {
                mods.set(k, i, None);
                cleared.push((mod_row(k), i));
            }
        }
    }
    match target {
        Some((c, _)) => stock.slots[c][slot] = Some(input),
        None => mods.set(as_mod_row(row).unwrap_or(0), slot, Some(input)),
    }
    cleared
}

/// Clears one binding of a Controls row.
pub fn clear_row(stock: &mut Bindings, mods: &mut ModBindings, row: usize, slot: usize) {
    match as_mod_row(row) {
        Some(k) => mods.set(k, slot, None),
        None => stock.clear(row, slot),
    }
}

/// The other (row, slot) pairs holding the same input as (row, slot), when a mod row is on either side (only registered defaults can collide).
pub fn row_conflicts(stock: &Bindings, mods: &ModBindings, row: usize, slot: usize) -> Vec<(usize, usize)> {
    let Some(input) = row_input(stock, mods, row, slot) else { return Vec::new() };
    let mut out = Vec::new();
    for (c, s) in stock.slots.iter().enumerate() {
        out.extend((0..2).filter(|&i| s[i] == Some(input) && (c, i) != (row, slot)).map(|i| (c, i)));
    }
    for k in 0..mods.len() {
        out.extend((0..2).filter(|&i| mods.get(k, i) == Some(input) && (mod_row(k), i) != (row, slot)).map(|i| (mod_row(k), i)));
    }
    out.retain(|&(r, _)| as_mod_row(r).is_some() || as_mod_row(row).is_some());
    out
}

/// A gamepad button; each has one stable bit in the `input.pad` button mask ([`PadButton::mask`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PadButton {
    South,
    East,
    West,
    North,
    Lb,
    Rb,
    Lt,
    Rt,
    Select,
    Start,
    L3,
    R3,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
}

impl PadButton {
    /// Every button in bit order (bit 0 first); the order is part of the saved and hooked format.
    pub const ALL: [PadButton; 16] = [
        PadButton::South, PadButton::East, PadButton::West, PadButton::North, PadButton::Lb, PadButton::Rb,
        PadButton::Lt, PadButton::Rt, PadButton::Select, PadButton::Start, PadButton::L3, PadButton::R3,
        PadButton::DpadUp, PadButton::DpadDown, PadButton::DpadLeft, PadButton::DpadRight,
    ];

    /// The button's bit in the mask.
    pub const fn mask(self) -> u32 {
        1 << self as u32
    }

    /// Stable lower-case name in the JSON file.
    pub const fn name(self) -> &'static str {
        match self {
            PadButton::South => "south",
            PadButton::East => "east",
            PadButton::West => "west",
            PadButton::North => "north",
            PadButton::Lb => "lb",
            PadButton::Rb => "rb",
            PadButton::Lt => "lt",
            PadButton::Rt => "rt",
            PadButton::Select => "select",
            PadButton::Start => "start",
            PadButton::L3 => "l3",
            PadButton::R3 => "r3",
            PadButton::DpadUp => "dpad_up",
            PadButton::DpadDown => "dpad_down",
            PadButton::DpadLeft => "dpad_left",
            PadButton::DpadRight => "dpad_right",
        }
    }

    pub fn from_name(name: &str) -> Option<PadButton> {
        PadButton::ALL.into_iter().find(|b| b.name() == name)
    }
}

/// A gamepad axis: sticks `-1.0..=1.0`, triggers `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PadAxis {
    LeftX,
    LeftY,
    RightX,
    RightY,
    LeftTrigger,
    RightTrigger,
}

impl PadAxis {
    pub const ALL: [PadAxis; 6] =
        [PadAxis::LeftX, PadAxis::LeftY, PadAxis::RightX, PadAxis::RightY, PadAxis::LeftTrigger, PadAxis::RightTrigger];

    pub const fn name(self) -> &'static str {
        match self {
            PadAxis::LeftX => "left_x",
            PadAxis::LeftY => "left_y",
            PadAxis::RightX => "right_x",
            PadAxis::RightY => "right_y",
            PadAxis::LeftTrigger => "left_trigger",
            PadAxis::RightTrigger => "right_trigger",
        }
    }

    pub fn from_name(name: &str) -> Option<PadAxis> {
        PadAxis::ALL.into_iter().find(|a| a.name() == name)
    }

    /// Triggers only travel in the positive direction.
    pub const fn is_trigger(self) -> bool {
        matches!(self, PadAxis::LeftTrigger | PadAxis::RightTrigger)
    }
}

/// One gamepad input a command can be bound to: a button, or one direction of an axis (counted as pressed past the axis threshold).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PadInput {
    Button(PadButton),
    /// `positive`: the axis' `+` direction (stick right / down as the layer reports it, trigger pulled), else `-`.
    Axis(PadAxis, bool),
}

impl PadInput {
    /// Stable token in the JSON file (`pad:south`, `pad:left_x-`, `pad:right_trigger+`).
    pub fn token(&self) -> String {
        match *self {
            PadInput::Button(b) => format!("pad:{}", b.name()),
            PadInput::Axis(a, positive) => format!("pad:{}{}", a.name(), if positive { '+' } else { '-' }),
        }
    }

    pub fn from_token(t: &str) -> Option<PadInput> {
        let rest = t.strip_prefix("pad:")?;
        if let Some(b) = PadButton::from_name(rest) {
            return Some(PadInput::Button(b));
        }
        let (name, positive) = match rest.as_bytes().last()? {
            b'+' => (&rest[..rest.len() - 1], true),
            b'-' => (&rest[..rest.len() - 1], false),
            _ => return None,
        };
        PadAxis::from_name(name).filter(|a| positive || !a.is_trigger()).map(|a| PadInput::Axis(a, positive))
    }
}

/// Where a gamepad command acts: menus and panels, or the game world; the same input may serve one command per context.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PadContext {
    Menu,
    Game,
}

/// A gamepad command (the rows of [`PAD_COMMANDS`], in this order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PadAction {
    MenuUp,
    MenuDown,
    MenuLeft,
    MenuRight,
    Confirm,
    Cancel,
    TabPrev,
    TabNext,
    PrimaryAttack,
    SecondaryAttack,
    Interact,
    Inventory,
    Automap,
    GameMenu,
}

impl PadAction {
    pub const ALL: [PadAction; 14] = [
        PadAction::MenuUp, PadAction::MenuDown, PadAction::MenuLeft, PadAction::MenuRight, PadAction::Confirm,
        PadAction::Cancel, PadAction::TabPrev, PadAction::TabNext, PadAction::PrimaryAttack,
        PadAction::SecondaryAttack, PadAction::Interact, PadAction::Inventory, PadAction::Automap, PadAction::GameMenu,
    ];

    pub const fn command(self) -> &'static PadCommand {
        &PAD_COMMANDS[self as usize]
    }

    pub fn from_id(id: &str) -> Option<PadAction> {
        PadAction::ALL.into_iter().find(|a| a.command().id == id)
    }
}

/// One gamepad command row: stable id, label (AUTHORED English), context and its two default inputs.
#[derive(Clone, Copy, Debug)]
pub struct PadCommand {
    pub id: &'static str,
    pub label: &'static str,
    pub context: PadContext,
    pub defaults: [Option<PadInput>; 2],
}

const fn pb(b: PadButton) -> Option<PadInput> {
    Some(PadInput::Button(b))
}

const fn pa(a: PadAxis, positive: bool) -> Option<PadInput> {
    Some(PadInput::Axis(a, positive))
}

/// The gamepad commands in [`PadAction`] order: menu navigation (D-pad, then the left stick) and the face-button defaults.
pub const PAD_COMMANDS: &[PadCommand] = &[
    PadCommand { id: "menu_up", label: "Menu Up", context: PadContext::Menu, defaults: [pb(PadButton::DpadUp), pa(PadAxis::LeftY, false)] },
    PadCommand { id: "menu_down", label: "Menu Down", context: PadContext::Menu, defaults: [pb(PadButton::DpadDown), pa(PadAxis::LeftY, true)] },
    PadCommand { id: "menu_left", label: "Menu Left", context: PadContext::Menu, defaults: [pb(PadButton::DpadLeft), pa(PadAxis::LeftX, false)] },
    PadCommand { id: "menu_right", label: "Menu Right", context: PadContext::Menu, defaults: [pb(PadButton::DpadRight), pa(PadAxis::LeftX, true)] },
    PadCommand { id: "confirm", label: "Confirm", context: PadContext::Menu, defaults: [pb(PadButton::South), None] },
    PadCommand { id: "cancel", label: "Cancel", context: PadContext::Menu, defaults: [pb(PadButton::East), None] },
    PadCommand { id: "tab_prev", label: "Previous Tab", context: PadContext::Menu, defaults: [pb(PadButton::Lb), None] },
    PadCommand { id: "tab_next", label: "Next Tab", context: PadContext::Menu, defaults: [pb(PadButton::Rb), None] },
    PadCommand { id: "primary_attack", label: "Primary Attack", context: PadContext::Game, defaults: [pb(PadButton::South), pa(PadAxis::RightTrigger, true)] },
    PadCommand { id: "secondary_attack", label: "Secondary Attack", context: PadContext::Game, defaults: [pb(PadButton::East), pa(PadAxis::LeftTrigger, true)] },
    PadCommand { id: "interact", label: "Interact", context: PadContext::Game, defaults: [pb(PadButton::West), None] },
    PadCommand { id: "inventory", label: "Inventory", context: PadContext::Game, defaults: [pb(PadButton::North), None] },
    PadCommand { id: "automap", label: "Automap", context: PadContext::Game, defaults: [pb(PadButton::Select), None] },
    PadCommand { id: "game_menu", label: "Game Menu", context: PadContext::Game, defaults: [pb(PadButton::Start), None] },
];

/// Tunable gamepad behaviour, saved with the bindings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PadSettings {
    /// Stick travel (0..1) ignored around the centre; the rest rescales to the full range.
    pub stick_deadzone: f32,
    /// Trigger travel (0..1) ignored at rest.
    pub trigger_deadzone: f32,
    /// Deflection (0..1, after the deadzone) at which an axis direction counts as pressed.
    pub axis_press: f32,
    /// Seconds a menu direction is held before it repeats.
    pub repeat_delay_s: f32,
    /// Seconds between repeats once repeating.
    pub repeat_interval_s: f32,
}

impl Default for PadSettings {
    fn default() -> Self {
        PadSettings { stick_deadzone: 0.2, trigger_deadzone: 0.05, axis_press: 0.5, repeat_delay_s: 0.4, repeat_interval_s: 0.12 }
    }
}

impl PadSettings {
    /// The settings pulled into their valid ranges (NaN takes the default).
    pub fn sanitized(self) -> PadSettings {
        let d = PadSettings::default();
        let fit = |v: f32, lo: f32, hi: f32, dv: f32| if v.is_nan() { dv } else { v.clamp(lo, hi) };
        PadSettings {
            stick_deadzone: fit(self.stick_deadzone, 0.0, 0.9, d.stick_deadzone),
            trigger_deadzone: fit(self.trigger_deadzone, 0.0, 0.9, d.trigger_deadzone),
            axis_press: fit(self.axis_press, 0.1, 1.0, d.axis_press),
            repeat_delay_s: fit(self.repeat_delay_s, 0.05, 2.0, d.repeat_delay_s),
            repeat_interval_s: fit(self.repeat_interval_s, 0.02, 1.0, d.repeat_interval_s),
        }
    }

    fn to_json(self) -> Value {
        json!({
            "stick_deadzone": self.stick_deadzone, "trigger_deadzone": self.trigger_deadzone, "axis_press": self.axis_press,
            "repeat_delay_s": self.repeat_delay_s, "repeat_interval_s": self.repeat_interval_s,
        })
    }

    fn from_json(v: &Value) -> PadSettings {
        let d = PadSettings::default();
        let f = |k: &str, dv: f32| v.get(k).and_then(Value::as_f64).map_or(dv, |x| x as f32);
        PadSettings {
            stick_deadzone: f("stick_deadzone", d.stick_deadzone),
            trigger_deadzone: f("trigger_deadzone", d.trigger_deadzone),
            axis_press: f("axis_press", d.axis_press),
            repeat_delay_s: f("repeat_delay_s", d.repeat_delay_s),
            repeat_interval_s: f("repeat_interval_s", d.repeat_interval_s),
        }
        .sanitized()
    }
}

/// Document key of the saved gamepad bindings.
const PAD_DOC_KEY: &str = "pad_bindings";

/// The two gamepad bindings of every [`PadAction`] plus the [`PadSettings`].
#[derive(Clone, Debug, PartialEq)]
pub struct PadBindings {
    slots: [[Option<PadInput>; 2]; PadAction::ALL.len()],
    pub settings: PadSettings,
}

impl Default for PadBindings {
    fn default() -> Self {
        PadBindings { slots: std::array::from_fn(|i| PAD_COMMANDS[i].defaults), settings: PadSettings::default() }
    }
}

impl PadBindings {
    pub fn get(&self, action: PadAction, slot: usize) -> Option<PadInput> {
        self.slots[action as usize][slot.min(1)]
    }

    /// Binds `input` to (action, slot); clears it on every other command of the same context (menu and game may share an input).
    /// Returns the (action, slot) pairs that were cleared.
    pub fn assign(&mut self, action: PadAction, slot: usize, input: PadInput) -> Vec<(PadAction, usize)> {
        let slot = slot.min(1);
        let context = action.command().context;
        let mut cleared = Vec::new();
        for other in PadAction::ALL.into_iter().filter(|o| o.command().context == context) {
            for i in 0..2 {
                if self.slots[other as usize][i] == Some(input) && (other, i) != (action, slot) {
                    self.slots[other as usize][i] = None;
                    cleared.push((other, i));
                }
            }
        }
        self.slots[action as usize][slot] = Some(input);
        cleared
    }

    pub fn clear(&mut self, action: PadAction, slot: usize) {
        self.slots[action as usize][slot.min(1)] = None;
    }

    pub fn unbound(&self, action: PadAction) -> bool {
        self.slots[action as usize].iter().all(Option::is_none)
    }

    /// Row back to its default inputs (the settings stay).
    pub fn reset(&mut self, action: PadAction) {
        self.slots[action as usize] = action.command().defaults;
    }

    /// Every row and the settings back to their defaults.
    pub fn reset_all(&mut self) {
        *self = PadBindings::default();
    }

    /// The commands of `context` bound to `input`, in row order.
    pub fn actions_for(&self, input: PadInput, context: PadContext) -> Vec<PadAction> {
        PadAction::ALL
            .into_iter()
            .filter(|a| a.command().context == context && self.slots[*a as usize].contains(&Some(input)))
            .collect()
    }

    /// The saved value (None when everything is default): rows that differ from their defaults, and non-default settings.
    pub fn overrides_json(&self) -> Option<Value> {
        let mut rows = serde_json::Map::new();
        for a in PadAction::ALL {
            let s = self.slots[a as usize];
            if s != a.command().defaults {
                rows.insert(a.command().id.into(), json!([s[0].map(|i| i.token()), s[1].map(|i| i.token())]));
            }
        }
        let mut out = serde_json::Map::new();
        if !rows.is_empty() {
            out.insert("bindings".into(), Value::Object(rows));
        }
        if self.settings != PadSettings::default() {
            out.insert("settings".into(), self.settings.to_json());
        }
        (!out.is_empty()).then(|| Value::Object(out))
    }

    /// The saved gamepad bindings of a bindings document; unknown rows are ignored and a missing row keeps its default.
    pub fn from_json(v: &Value) -> Self {
        let mut out = PadBindings::default();
        let Some(doc) = v.get(PAD_DOC_KEY) else { return out };
        if let Some(rows) = doc.get("bindings").and_then(Value::as_object) {
            for (id, slots) in rows {
                let (Some(action), Some(a)) = (PadAction::from_id(id), slots.as_array()) else { continue };
                let token = |i: usize| a.get(i).and_then(Value::as_str).and_then(PadInput::from_token);
                out.slots[action as usize] = [token(0), token(1)];
            }
        }
        if let Some(s) = doc.get("settings") {
            out.settings = PadSettings::from_json(s);
        }
        out
    }

    /// [`Self::from_json`] of the document text (unreadable text: the defaults).
    pub fn from_text(text: &str) -> Self {
        serde_json::from_str::<Value>(text.strip_prefix('\u{feff}').unwrap_or(text)).map(|v| Self::from_json(&v)).unwrap_or_default()
    }
}

/// [`document_json`] plus a `pad_bindings` key when a gamepad binding or setting was changed.
pub fn document_json_with_pad(stock: &Bindings, mods: &ModBindings, pad: &PadBindings) -> Value {
    let mut v = document_json(stock, mods);
    if let (Some(m), Some(o)) = (v.as_object_mut(), pad.overrides_json()) {
        m.insert(PAD_DOC_KEY.into(), o);
    }
    v
}

/// [`document_json_with_pad`] as the file text.
pub fn document_text_with_pad(stock: &Bindings, mods: &ModBindings, pad: &PadBindings) -> String {
    let mut s = serde_json::to_string_pretty(&document_json_with_pad(stock, mods, pad)).unwrap_or_default();
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phys(pressed: &[usize]) -> Phys {
        let mut p = Phys::default();
        for &k in pressed {
            p.keys[k] = true;
            p.pressed.push(k);
        }
        p
    }

    #[test]
    fn defaults_reproduce_todays_keys() {
        let b = Bindings::default();
        for c in COMMANDS {
            for d in c.defaults.iter().flatten() {
                if let Input::Key(v) = d {
                    let r = b.remap(&phys(&[*v as usize]));
                    if c.kind == Kind::Press {
                        assert!(r.pressed.contains(&(key_of(c.legacy).unwrap())), "{} via {v:#x}", c.id);
                    }
                    assert!(r.keys[key_of(c.legacy).unwrap()], "{} held via {v:#x}", c.id);
                }
            }
        }
        // no default needs an F key
        assert!(COMMANDS.iter().flat_map(|c| c.defaults.iter().flatten()).all(|i| !matches!(i, Input::Key(0x70..=0x87))));
        // unknown keys and the F-key aliases pass through
        let r = b.remap(&phys(&[0x70, 0x1B]));
        assert_eq!(r.pressed, vec![0x70, 0x1B]);
        // the wheel keeps its old use
        let mut p = Phys::default();
        p.wheel = 2;
        assert_eq!(b.remap(&p).wheel, 2);
        assert!(b.remap(&p).pressed.is_empty());
    }

    #[test]
    fn key_rows_list_the_game_commands_first_and_every_command_once() {
        let rows = all_key_rows();
        assert_eq!(rows.len(), GAME_COMMANDS.len() + 2 + COMMANDS.iter().filter(|c| c.game_name.is_none()).count());
        for ci in 0..COMMANDS.len() {
            assert_eq!(rows.iter().filter(|r| **r == KeyRow::Cmd(ci)).count(), 1, "{}", COMMANDS[ci].id);
        }
        for c in COMMANDS.iter().filter_map(|c| c.game_name) {
            assert!(GAME_COMMANDS.contains(&c), "{c} is a game key-menu command");
        }
        let at = |id: &str| rows.iter().position(|r| *r == KeyRow::Cmd(COMMANDS.iter().position(|c| c.id == id).unwrap())).unwrap();
        // cleanup STATIC order: Character first, groups split by one spacer, Zoom / Legacy Toggle last
        assert_eq!(rows[0], KeyRow::Cmd(COMMANDS.iter().position(|c| c.id == "character").unwrap()));
        assert_eq!(rows[9], KeyRow::Spacer);
        assert_eq!(at("skill1"), 12);
        assert_eq!(at("skill9"), 20);
        assert_eq!(at("skill16"), 27);
        assert!(at("weapons") < at("fly_forward") && at("fly_forward") < at("automap") && at("automap") < at("zoom"));
        assert_eq!(rows[GAME_COMMANDS.len() - 1], KeyRow::Cmd(COMMANDS.iter().position(|c| c.id == "toggle_renderer").unwrap()));
        assert_eq!(at("zoom"), GAME_COMMANDS.len() - 2);
        assert_eq!(GAME_COMMANDS.iter().filter(|g| **g != SPACER).count(), 67, "65 rows + the two byte-3 rows");
        assert_eq!(GAME_COMMANDS.iter().filter(|g| **g == SPACER).count(), 7);
        assert!(!GAME_COMMANDS.iter().any(|g| ["CfgMiniMap", "CfgSnapshot", "CfgBelt5", "CfgSay7"].contains(g)), "not on the game's page");
        assert_eq!(&rows[GAME_COMMANDS.len()..GAME_COMMANDS.len() + 2], &[KeyRow::Spacer, KeyRow::Viewer]);
        assert!(at("avatar") > GAME_COMMANDS.len());
        assert!(rows.contains(&KeyRow::Missing("CfgHelp")) && rows.contains(&KeyRow::Missing("CfgOpenCube")));
    }

    /// The Controls list omits unsupported commands; no spacer at the top or
    /// doubled; every viewer command once; the game order and the Viewer heading stay.
    #[test]
    fn key_rows_hide_the_commands_the_viewer_lacks() {
        let rows = key_rows();
        assert!(!rows.iter().any(|r| matches!(r, KeyRow::Missing(_))));
        assert_ne!(rows.first(), Some(&KeyRow::Spacer));
        assert!(rows.windows(2).all(|w| !(w[0] == KeyRow::Spacer && w[1] == KeyRow::Spacer)));
        for ci in 0..COMMANDS.len() {
            // ui: the host-only rows are left out of the viewer's list and listed once for a host.
            let viewer = usize::from(!HOST_ROWS.contains(&COMMANDS[ci].id));
            assert_eq!(rows.iter().filter(|r| **r == KeyRow::Cmd(ci)).count(), viewer, "{}", COMMANDS[ci].id);
            assert_eq!(key_rows_for(true).iter().filter(|r| **r == KeyRow::Cmd(ci)).count(), 1, "host {}", COMMANDS[ci].id);
        }
        let all: Vec<KeyRow> = all_key_rows().into_iter().filter(|r| rows.contains(r) && *r != KeyRow::Spacer).collect();
        assert_eq!(all, rows.iter().copied().filter(|r| *r != KeyRow::Spacer).collect::<Vec<_>>(), "the game order stays");
        let v = rows.iter().position(|r| *r == KeyRow::Viewer).unwrap();
        assert_eq!(rows[v - 1], KeyRow::Spacer);
    }

    #[test]
    fn rebinding_moves_the_command_and_clears_the_conflict() {
        let mut b = Bindings::default();
        let skill1 = COMMANDS.iter().position(|c| c.id == "skill1").unwrap();
        let automap = COMMANDS.iter().position(|c| c.id == "automap").unwrap();
        // M (automap) onto Skill 1 Key 2: automap loses M
        let cleared = b.assign(skill1, 1, Input::Key(0x4D));
        assert_eq!(cleared, vec![(automap, 0)]);
        assert!(b.unbound(automap));
        let r = b.remap(&phys(&[0x4D]));
        assert_eq!(r.pressed, vec![0x31]);
        // automap's old key is no longer delivered as M
        assert!(!r.pressed.contains(&0x4D));
        // a mouse side button onto Record
        let rec = COMMANDS.iter().position(|c| c.id == "record").unwrap();
        b.assign(rec, 1, Input::Mouse(4));
        let mut p = Phys::default();
        p.mouse_pressed.push(4);
        p.mouse_held[4] = true;
        let r = b.remap(&p);
        assert_eq!(r.pressed, vec![0x4B]);
        assert!(r.mouse_pressed.is_empty());
        // the wheel onto Zoom In: wheel up zooms, no wheel reaches the skill selection
        let zin = COMMANDS.iter().position(|c| c.id == "zoom_in").unwrap();
        b.assign(zin, 1, Input::WheelUp);
        let mut p = Phys::default();
        p.wheel = 1;
        let r = b.remap(&p);
        assert_eq!((r.wheel, r.pressed.clone()), (0, vec![0x21]));
    }

    fn ci(id: &str) -> usize {
        COMMANDS.iter().position(|c| c.id == id).unwrap()
    }

    /// Shift+M / Shift+P / Shift+L reach the old handlers as before (key + Shift), the plain keys without Shift.
    #[test]
    fn shift_chords_keep_todays_keys_and_move_when_rebound() {
        let mut b = Bindings::default();
        // Shift+M: M with Shift (automap next layout); plain M: M without the chord
        let r = b.remap(&phys(&[0x10, 0x4D]));
        assert_eq!(r.pressed, vec![0x4D]);
        assert!(r.keys[0x10], "Shift+M arrives with Shift");
        let r = b.remap(&phys(&[0x4D]));
        assert_eq!((r.pressed.clone(), r.keys[0x10]), (vec![0x4D], false));
        // Shift+P = preset back, P = preset next; Shift+1 still selects skill 1 (no chord bound on 1)
        let r = b.remap(&phys(&[0x10, 0x50]));
        assert!(r.pressed.contains(&0x50) && r.keys[0x10]);
        let r = b.remap(&phys(&[0x10, 0x31]));
        assert!(r.pressed.contains(&0x31));
        // preset next onto J: J pressed while running (Shift held) is still "next" (Shift forced off this frame)
        b.assign(ci("nr_preset"), 0, Input::Key(0x4A));
        let r = b.remap(&phys(&[0x10, 0x4A]));
        assert_eq!((r.pressed.clone(), r.keys[0x10]), (vec![0x50], false));
        // P alone no longer does anything; Shift+P still goes back
        assert!(b.remap(&phys(&[0x50])).pressed.is_empty());
        assert!(b.remap(&phys(&[0x10, 0x50])).pressed.contains(&0x50));
        // the layout cycle onto a mouse button: M + Shift for the old handler
        b.assign(ci("automap_layout"), 0, Input::Mouse(5));
        let mut p = Phys::default();
        p.mouse_pressed.push(5);
        let r = b.remap(&p);
        assert_eq!((r.pressed.clone(), r.keys[0x10]), (vec![0x4D], true));
        // Shift+M is free now: it reaches plain M (automap show / hide) as the chord is unbound
        let r = b.remap(&phys(&[0x10, 0x4D]));
        assert_eq!(r.pressed, vec![0x4D]);
        // tokens and names
        assert_eq!(Input::ShiftKey(0x4D).token(), "shift+key:0x4d");
        assert_eq!(Input::from_token("shift+key:0x4d"), Some(Input::ShiftKey(0x4D)));
        assert_eq!(Input::from_token("shift+key:0x10"), None, "Shift + Shift is no chord");
        assert_eq!(Input::from_token("shift+mouse:1"), None);
        assert_eq!(Input::ShiftKey(0x4D).name_key().resolve(&|k| (k == "KeyShift").then(|| "Shift".to_string())), "Shift + M");
    }

    #[test]
    fn skill_remaps_take_precedence_over_old_aliases_and_leave_f9_available() {
        let mut b = Bindings::default();
        b.assign(ci("skill1"), 0, Input::Key(0x55));
        b.clear(ci("skill2"), 0);
        b.assign(ci("skill9"), 1, Input::Key(0x70));
        let b = Bindings::from_text(&b.to_text());
        let r = b.remap_gameplay(&phys(&[0x70, 0x71, 0x72, 0x78]), false);
        assert_eq!(r.pressed, [0x72, 0x78, usize::from(VK_SKILL9)]);
        assert!(r.keys[usize::from(VK_SKILL9)] && !r.keys[0x31] && !r.keys[0x32]);
        assert_eq!(b.remap_gameplay(&phys(&[0x55]), false).pressed, [0x31]);
        assert_eq!(extended_skill_slot(0x78), None);
        assert_eq!(extended_skill_slot(usize::from(VK_SKILL9)), Some(9));
        assert_eq!(extended_skill_slot(usize::from(VK_SKILL9 + 7)), Some(16));
        assert!(Bindings::from_text(r#"{"version":1,"bindings":{"skill1":["key:0x31",null]}}"#).unbound(ci("skill9")));
    }

    #[test]
    fn explicit_skill_remaps_take_precedence_over_fallback_panel_shortcuts() {
        let mut b = Bindings::default();
        let character = Input::Key(0x43);
        assert!(!b.claims_skill_remap(character, false));
        b.assign(ci("skill9"), 0, Input::ShiftKey(0x43));
        b.assign(ci("skill16"), 1, Input::Mouse(1));
        let b = Bindings::from_text(&b.to_text());
        assert!(!b.claims_skill_remap(character, false));
        assert!(b.claims_skill_remap(character, true));
        assert!(!b.claims_skill_remap(Input::Key(0x1b), true));
        assert!(b.claims_skill_remap(Input::Mouse(1), false) && b.claims_mouse(1));

        let mut phys = phys(&[0x10, 0x43]);
        phys.mouse_pressed = vec![1, 2];
        phys.mouse_held[1] = true;
        let routed = b.remap_gameplay(&phys, false);
        assert_eq!(routed.pressed, [usize::from(VK_SKILL9), usize::from(VK_SKILL9 + 7)]);
        assert_eq!(routed.mouse_pressed, [2]);
    }

    #[test]
    fn clearing_skill_wheel_stops_selection_and_preserves_free_fly_camera() {
        let mut b = Bindings::default();
        let mut p = Phys::default();
        p.wheel = 2;
        assert_eq!(b.remap_gameplay(&p, false).wheel, 2);

        b.clear(ci("skill_prev"), 1);
        let b = Bindings::from_text(&b.to_text());
        let on_foot = b.remap_gameplay(&p, false);
        assert_eq!(on_foot.wheel, 0);
        assert!(on_foot.pressed.is_empty());
        assert_eq!(b.remap_gameplay(&p, true).wheel, 2);

        p.wheel = -2;
        assert_eq!(b.remap_gameplay(&p, false).wheel, -2);
    }

    #[test]
    fn skill_slot_bindings_route_only_the_selected_input() {
        let mut b = Bindings::default();
        b.assign(ci("skill2"), 1, Input::ShiftKey(0x31));
        b.assign(ci("skill3"), 1, Input::Mouse(5));
        b.assign(ci("skill4"), 0, Input::WheelDown);
        b.assign(ci("fly_up"), 1, Input::WheelUp);
        let b = Bindings::from_text(&b.to_text());

        let plain = b.remap_gameplay(&phys(&[0x31]), false);
        assert_eq!(plain.pressed, vec![0x31]);
        assert!(plain.keys[0x31] && !plain.keys[0x32]);

        let chord = b.remap_gameplay(&phys(&[0x10, 0x31]), false);
        assert_eq!(chord.pressed, vec![0x32]);
        assert!(chord.keys[0x32] && !chord.keys[0x31]);

        let mut p = Phys::default();
        p.mouse_pressed.push(5);
        p.mouse_held[5] = true;
        p.wheel = -1;
        let routed = b.remap_gameplay(&p, false);
        assert_eq!(routed.pressed, vec![0x33, 0x34]);
        assert!(routed.keys[0x33] && !routed.keys[0x34]);
        assert!(routed.mouse_pressed.is_empty());
        assert_eq!(routed.wheel, 0);

        let wheel = Phys { wheel: 1, ..Phys::default() };
        let routed = b.remap_gameplay(&wheel, true);
        assert!(routed.keys[0x20], "a wheel notch triggers a held binding for this frame");
        assert_eq!(routed.wheel, 0);
        assert!(!b.remap_gameplay(&Phys::default(), true).keys[0x20]);
    }

    /// A file written before P / L / Shift+M were commands: those get their defaults unless the user's file
    /// already uses the key elsewhere (the user's binding wins).
    #[test]
    fn older_file_keeps_user_keys_over_new_defaults() {
        let v = serde_json::json!({ "bindings": { "skill3": ["key:0x50", null], "hud": ["key:0x48", null] } });
        let b = Bindings::from_json(&v);
        assert_eq!(b.get(ci("skill3"), 0), Some(Input::Key(0x50)));
        assert!(b.unbound(ci("nr_preset")), "P stays with Skill 3");
        assert_eq!(b.get(ci("nr_preset_prev"), 0), Some(Input::ShiftKey(0x50)));
        assert_eq!(b.get(ci("nr_style"), 0), Some(Input::Key(0x4C)));
        assert_eq!(b.get(ci("automap_layout"), 0), Some(Input::ShiftKey(0x4D)));
        // a file that has the command keeps exactly what it says
        let v = serde_json::json!({ "bindings": { "nr_preset": [null, null] } });
        assert!(Bindings::from_json(&v).unbound(ci("nr_preset")));
    }

    /// The HUD rows print the bound keys; default bindings leave the owners' text untouched.
    #[test]
    fn hud_marks_follow_the_bindings() {
        let none = |_: &str| None;
        let row = "{WASD} RUN  {Z/X} ZOOM  {O} ORIGINAL VIEW  {F} FLY  {M} MAP  {H} HUD  {ESC} MENU";
        let mut b = Bindings::default();
        assert_eq!(b.hud_keys(row, &none), row);
        assert_eq!(b.hud_keys("DLSS 5  {N} TOGGLE  {P} PRESET  {L} STYLE", &none), "DLSS 5  {N} TOGGLE  {P} PRESET  {L} STYLE");
        b.assign(ci("hud"), 0, Input::Key(0x4A));
        b.assign(ci("fly_left"), 0, Input::Key(0x25));
        b.assign(ci("zoom_in"), 1, Input::WheelUp);
        let s = |k: &str| match k {
            "KeyLeft" => Some("Left".to_string()),
            "KeyWheelUp" => Some("Wheel Up".to_string()),
            _ => None,
        };
        assert_eq!(b.hud_keys(row, &s), "{W/LEFT/S/D} RUN  {WHEEL UP/X} ZOOM  {O} ORIGINAL VIEW  {F} FLY  {M} MAP  {J} HUD  {ESC} MENU");
        // P rebound to L's key (style loses L): each mark is read once, a rewritten mark is not rewritten again
        let mut b = Bindings::default();
        b.assign(ci("nr_preset"), 0, Input::Key(0x4C));
        assert_eq!(b.hud_keys("{P} PRESET  {L} STYLE", &none), "{L} PRESET  {NONE} STYLE");
        // an unbound command shows the game's None
        let mut b = Bindings::default();
        b.clear(ci("record"), 0);
        assert_eq!(b.hud_keys("{K} REC", &|k| (k == "KeyNone").then(|| "None".into())), "{NONE} REC");
        // unknown and unterminated marks stay
        assert_eq!(b.hud_keys("{RMB} CAST {X", &none), "{RMB} CAST {X");
    }

    #[test]
    fn loot_controls_use_game_rows_without_viewer_dispatch() {
        let host = key_rows_for(true);
        let mut b = Bindings::default();
        for (id, label) in [("loot_filter", "LootFilterOpenHotkey"), ("show_items_unfiltered", "CfgShowItemsUnfiltered")] {
            let ci = COMMANDS.iter().position(|c| c.id == id).unwrap();
            let ri = GAME_COMMANDS.iter().position(|&key| key == label).unwrap();
            assert_eq!(all_key_rows()[ri], KeyRow::Cmd(ci));
            assert_eq!(host.iter().filter(|&&r| r == KeyRow::Cmd(ci)).count(), 1);
            assert!(!key_rows().contains(&KeyRow::Cmd(ci)));
            assert!(b.unbound(ci));
            b.assign(ci, 0, Input::Key(0xdc));
            let out = b.remap(&phys(&[0xdc]));
            assert_eq!(out.pressed, [0xdc]);
            assert!(out.keys[0xdc] && !out.keys[0]);
        }
    }

    #[test]
    fn json_round_trip() {
        let mut b = Bindings::default();
        b.assign(0, 1, Input::Mouse(5));
        b.assign(3, 0, Input::WheelDown);
        b.clear(5, 0);
        let v = b.to_json();
        let back = Bindings::from_json(&serde_json::from_slice(&serde_json::to_vec(&v).unwrap()).unwrap());
        assert_eq!(back, b);
        assert_eq!(Bindings::from_text(&b.to_text()), b);
        assert_eq!(Bindings::from_text("not json"), Bindings::default());
        for t in ["key:0x41", "mouse:3", "wheel:up", "wheel:down"] {
            assert_eq!(Input::from_token(t).unwrap().token(), t);
        }
        assert_eq!(Input::from_token("key:0x00"), None, "zero virtual key token is rejected");
    }

    #[test]
    fn assign_clears_conflicts_clamps_slots_and_labels_iso_and_numpad_keys() {
        let mut b = Bindings::default();
        let s1 = COMMANDS.iter().position(|c| c.id == "skill1").unwrap();
        let s2 = COMMANDS.iter().position(|c| c.id == "skill2").unwrap();
        // Out-of-bounds command index must not clear existing bindings.
        let before = b.clone();
        assert!(b.assign(COMMANDS.len() + 5, 0, Input::Key(0x31)).is_empty());
        assert_eq!(b, before);
        // Binding Mouse 4 to skill1 secondary, then moving it to skill2 primary clears skill1 secondary.
        assert!(b.assign(s1, 9, Input::Mouse(4)).is_empty());
        assert_eq!(b.get(s1, 1), Some(Input::Mouse(4)));
        assert_eq!(b.assign(s2, 0, Input::Mouse(4)), vec![(s1, 1)]);
        assert_eq!(b.get(s1, 1), None);
        assert_eq!(b.get(s2, 0), Some(Input::Mouse(4)));
        // Reassigning the same input onto the same clamped slot is a no-op conflict.
        assert!(b.assign(s2, 0, Input::Mouse(4)).is_empty());
        // ISO IntlBackslash (0xE2) and Numpad keys resolve to human-readable labels.
        let none = |_: &str| None;
        assert_eq!(Input::Key(0xE2).name_key().resolve(&none), "OEM102");
        assert_eq!(
            Input::Key(0xE2).name_key().resolve(&|k| (k == "KeyOEM102").then(|| "< / >".into())),
            "< / >"
        );
        assert_eq!(Input::Key(0x67).name_key().resolve(&none), "Num Pad 7");
        assert_eq!(Input::Mouse(4).name_key().resolve(&|k| (k == "Key4Button").then(|| "Mouse 4".into())), "Mouse 4");
        assert_eq!(Input::Mouse(5).name_key().resolve(&|k| (k == "Key5Button").then(|| "Mouse 5".into())), "Mouse 5");
    }

    fn spec(mod_id: &str, action: &str, default: Option<&str>) -> ModKeybindSpec {
        ModKeybindSpec {
            mod_id: mod_id.into(),
            action_id: action.into(),
            label: format!("{action} label"),
            default_key: default.and_then(Input::from_key_name),
            default_secondary: None,
        }
    }

    fn sample_mods() -> ModBindings {
        let mut m = ModBindings::default();
        m.register_mod("alpha", [spec("alpha", "toggle", Some("F5")), spec("alpha", "reload", None)]);
        m.register_mod("beta", [spec("beta", "open", Some("Shift+K"))]);
        m
    }

    #[test]
    fn key_names_parse_to_inputs() {
        let k = |n: &str| Input::from_key_name(n);
        assert_eq!(k("F5"), Some(Input::Key(0x74)));
        assert_eq!(k(" f12 "), Some(Input::Key(0x7B)));
        assert_eq!(k("m"), Some(Input::Key(0x4D)));
        assert_eq!(k("7"), Some(Input::Key(0x37)));
        assert_eq!(k("Space"), Some(Input::Key(0x20)));
        assert_eq!(k("Page Up"), Some(Input::Key(0x21)));
        assert_eq!(k("Numpad3"), Some(Input::Key(0x63)));
        assert_eq!(k("Mouse 4"), Some(Input::Mouse(4)));
        assert_eq!(k("WheelUp"), Some(Input::WheelUp));
        assert_eq!(k("Shift + P"), Some(Input::ShiftKey(0x50)));
        assert_eq!(k("key:0x41"), Some(Input::Key(0x41)));
        for bad in ["", "F25", "Mouse 6", "Shift", "Shift+Shift", "Hyper", "Numpad10"] {
            assert_eq!(k(bad), None, "{bad:?}");
        }
        for c in COMMANDS {
            for i in c.defaults.iter().flatten() {
                assert_eq!(k(&i.token()), Some(*i), "token {}", i.token());
            }
        }
    }

    #[test]
    fn mod_rows_follow_the_stock_rows_under_a_mods_heading() {
        assert_eq!(key_rows_with_mods(false, 0), key_rows_for(false));
        let stock = key_rows_for(true);
        let rows = key_rows_with_mods(true, 3);
        assert_eq!(&rows[..stock.len()], &stock[..]);
        assert_eq!(&rows[stock.len()..], &[KeyRow::Spacer, KeyRow::ModsHeading, KeyRow::Mod(0), KeyRow::Mod(1), KeyRow::Mod(2)]);
        assert_eq!(as_mod_row(mod_row(2)), Some(2));
        assert_eq!(as_mod_row(COMMANDS.len() - 1), None);
    }

    #[test]
    fn registering_a_mod_replaces_its_rows_and_keeps_the_user_keys() {
        let mut m = sample_mods();
        assert_eq!(m.len(), 3);
        assert_eq!(m.get(0, 0), Some(Input::Key(0x74)));
        assert_eq!(m.get(0, 1), None);
        assert_eq!(m.get(2, 0), Some(Input::ShiftKey(0x4B)));
        assert!(m.unbound(1));
        m.set(1, 0, Some(Input::Key(0x75)));
        assert_eq!(m.unregister_mod("alpha"), 2);
        assert_eq!((m.len(), m.get(0, 0)), (1, Some(Input::ShiftKey(0x4B))));
        // its saved key returns with the mod; a wrong-mod or repeated spec is ignored
        let n = m.register_mod("alpha", [spec("alpha", "toggle", Some("F5")), spec("alpha", "reload", None), spec("alpha", "reload", Some("G")), spec("beta", "x", None)]);
        assert_eq!(n, 2);
        assert_eq!(m.index_of("alpha", "reload"), Some(2));
        assert_eq!(m.get(2, 0), Some(Input::Key(0x75)));
        assert_eq!(m.index_of("beta", "x"), None);
    }

    #[test]
    fn mod_keys_round_trip_in_the_document_and_old_files_stay_valid() {
        let stock = Bindings::default();
        let mut m = sample_mods();
        // nothing changed: the document is exactly the stock one
        assert_eq!(document_json(&stock, &m), stock.to_json());
        assert_eq!(document_text(&stock, &m), stock.to_text());
        m.set(0, 0, Some(Input::Mouse(4)));
        m.set(0, 1, Some(Input::Key(0x70)));
        m.set(1, 0, Some(Input::Key(0x47)));
        m.set(2, 0, None);
        let text = document_text(&stock, &m);
        assert_eq!(Bindings::from_text(&text), stock, "stock reader ignores the mod keys");
        let mut back = ModBindings::default();
        back.register_mod("alpha", [spec("alpha", "toggle", Some("F5")), spec("alpha", "reload", None)]);
        back.register_mod("beta", [spec("beta", "open", Some("Shift+K"))]);
        back.replace_overrides(&ModBindings::from_text(&text));
        assert_eq!(back, m);
        assert_eq!(back.slots(0), Some([Some(Input::Mouse(4)), Some(Input::Key(0x70))]));
        assert!(back.unbound(2), "a cleared default stays cleared");
        // an older file has no mod keys: every row takes its default
        let mut old = sample_mods();
        old.replace_overrides(&ModBindings::from_text(&stock.to_text()));
        assert_eq!(old, sample_mods());
        assert_eq!(ModBindings::from_text("not json"), ModBindings::default());
        let mut parsed = ModBindings::from_text(r#"{"mod_bindings":{"a":{"x":["key:0x41","bogus"]},"b":7}}"#);
        parsed.register_mod("a", [spec("a", "x", None)]);
        assert_eq!(parsed.slots(0), Some([Some(Input::Key(0x41)), None]));
    }

    #[test]
    fn a_key_set_back_to_its_default_is_not_saved() {
        let mut m = sample_mods();
        m.set(0, 0, Some(Input::Key(0x41)));
        assert!(m.overrides_json().is_some());
        m.set(0, 0, Some(Input::Key(0x74)));
        assert_eq!(m.overrides_json(), None);
        m.set(1, 0, Some(Input::Key(0x41)));
        m.reset_row(1);
        assert_eq!(m, sample_mods());
        m.set(2, 1, Some(Input::Key(0x42)));
        m.reset_all();
        assert_eq!(m, sample_mods());
    }

    #[test]
    fn a_mod_key_takes_the_input_from_a_stock_command() {
        let mut stock = Bindings::default();
        let mut m = sample_mods();
        let automap = ci("automap");
        let cleared = assign_row(&mut stock, &mut m, mod_row(1), 0, Input::Key(0x4D));
        assert_eq!(cleared, vec![(automap, 0)]);
        assert_eq!(stock.get(automap, 0), None);
        assert_eq!(m.get(1, 0), Some(Input::Key(0x4D)));
        assert!(row_conflicts(&stock, &m, mod_row(1), 0).is_empty());
    }

    #[test]
    fn a_stock_command_takes_the_input_from_a_mod_key() {
        let mut stock = Bindings::default();
        let mut m = sample_mods();
        let automap = ci("automap");
        // F5 is the default of alpha toggle; the stock row takes it
        assert_eq!(assign_row(&mut stock, &mut m, automap, 1, Input::Key(0x74)), vec![(mod_row(0), 0)]);
        assert!(m.unbound(0));
        assert_eq!(stock.get(automap, 1), Some(Input::Key(0x74)));
    }

    #[test]
    fn mod_keys_conflict_with_each_other() {
        let mut stock = Bindings::default();
        let mut m = sample_mods();
        assert_eq!(assign_row(&mut stock, &mut m, mod_row(1), 1, Input::Key(0x74)), vec![(mod_row(0), 0)]);
        assert_eq!((m.get(0, 0), m.get(1, 1)), (None, Some(Input::Key(0x74))));
        // rebinding the same slot to the same input clears nothing
        assert!(assign_row(&mut stock, &mut m, mod_row(1), 1, Input::Key(0x74)).is_empty());
        // out-of-range rows change nothing
        let before = (stock.clone(), m.clone());
        assert!(assign_row(&mut stock, &mut m, mod_row(9), 0, Input::Key(0x41)).is_empty());
        assert_eq!((stock, m), before);
    }

    #[test]
    fn colliding_defaults_show_as_conflicts_until_one_is_rebound() {
        let stock = Bindings::default();
        let mut m = ModBindings::default();
        m.register_mod("alpha", [spec("alpha", "a", Some("H")), spec("alpha", "b", Some("G")), spec("alpha", "c", Some("G"))]);
        // H is the stock Text Overlay default, G the stock Swap Weapons default; b and c share G
        assert_eq!(row_conflicts(&stock, &m, mod_row(0), 0), vec![(ci("hud"), 0)]);
        assert_eq!(row_conflicts(&stock, &m, ci("hud"), 0), vec![(mod_row(0), 0)]);
        let mut got = row_conflicts(&stock, &m, mod_row(1), 0);
        got.sort();
        assert_eq!(got, vec![(ci("weapons"), 0), (mod_row(2), 0)]);
        assert!(row_conflicts(&stock, &m, ci("skill1"), 0).is_empty(), "stock-only keys are not flagged here");
        let (mut stock, mut m) = (stock, m);
        clear_row(&mut stock, &mut m, mod_row(2), 0);
        assert!(m.unbound(2));
        assert_eq!(row_conflicts(&stock, &m, mod_row(1), 0), vec![(ci("weapons"), 0)]);
        assert_eq!(row_input(&stock, &m, mod_row(1), 0), Some(Input::Key(0x47)));
        assert!(row_unbound(&stock, &m, mod_row(2)) && !row_unbound(&stock, &m, mod_row(1)));
    }

    #[test]
    fn actions_for_lists_every_row_bound_to_an_input() {
        let mut m = sample_mods();
        assert_eq!(m.actions_for(Input::Key(0x74)), vec![("alpha", "toggle")]);
        m.set(1, 1, Some(Input::Key(0x74)));
        assert_eq!(m.actions_for(Input::Key(0x74)), vec![("alpha", "toggle"), ("alpha", "reload")]);
        assert_eq!(m.actions_for(Input::ShiftKey(0x4B)), vec![("beta", "open")]);
        assert!(m.actions_for(Input::Key(0x4B)).is_empty());
    }

    #[test]
    fn pad_button_masks_are_stable_unique_bits() {
        let expected: [(PadButton, u32); 16] = [
            (PadButton::South, 1 << 0), (PadButton::East, 1 << 1), (PadButton::West, 1 << 2), (PadButton::North, 1 << 3),
            (PadButton::Lb, 1 << 4), (PadButton::Rb, 1 << 5), (PadButton::Lt, 1 << 6), (PadButton::Rt, 1 << 7),
            (PadButton::Select, 1 << 8), (PadButton::Start, 1 << 9), (PadButton::L3, 1 << 10), (PadButton::R3, 1 << 11),
            (PadButton::DpadUp, 1 << 12), (PadButton::DpadDown, 1 << 13), (PadButton::DpadLeft, 1 << 14), (PadButton::DpadRight, 1 << 15),
        ];
        for (b, m) in expected {
            assert_eq!(b.mask(), m, "{b:?}");
        }
        assert_eq!(PadButton::ALL.iter().fold(0u32, |acc, b| acc | b.mask()), 0xFFFF);
    }

    #[test]
    fn pad_input_tokens_round_trip_and_reject_junk() {
        for b in PadButton::ALL {
            let i = PadInput::Button(b);
            assert_eq!(PadInput::from_token(&i.token()), Some(i));
        }
        for a in PadAxis::ALL {
            for positive in [false, true] {
                let i = PadInput::Axis(a, positive);
                if a.is_trigger() && !positive {
                    assert_eq!(PadInput::from_token(&i.token()), None, "a trigger has no negative direction");
                } else {
                    assert_eq!(PadInput::from_token(&i.token()), Some(i));
                }
            }
        }
        assert_eq!(PadInput::Button(PadButton::DpadUp).token(), "pad:dpad_up");
        assert_eq!(PadInput::Axis(PadAxis::LeftX, false).token(), "pad:left_x-");
        for junk in ["", "pad:", "pad:nope", "pad:left_x", "pad:south+", "key:0x41", "south", "pad:left_x*"] {
            assert_eq!(PadInput::from_token(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn pad_commands_line_up_with_the_actions() {
        assert_eq!(PAD_COMMANDS.len(), PadAction::ALL.len());
        for (i, a) in PadAction::ALL.into_iter().enumerate() {
            assert_eq!(a as usize, i);
            assert_eq!(PadAction::from_id(a.command().id), Some(a));
        }
        let mut ids: Vec<&str> = PAD_COMMANDS.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), PAD_COMMANDS.len());
        assert_eq!(PadAction::from_id("nope"), None);
    }

    #[test]
    fn pad_defaults_have_no_conflict_inside_a_context() {
        let b = PadBindings::default();
        for ctx in [PadContext::Menu, PadContext::Game] {
            let mut seen = Vec::new();
            for a in PadAction::ALL.into_iter().filter(|a| a.command().context == ctx) {
                for slot in 0..2 {
                    if let Some(i) = b.get(a, slot) {
                        assert!(!seen.contains(&i), "{i:?} twice in {ctx:?}");
                        seen.push(i);
                    }
                }
            }
        }
        assert_eq!(b.get(PadAction::Confirm, 0), Some(PadInput::Button(PadButton::South)));
        assert_eq!(b.get(PadAction::PrimaryAttack, 0), Some(PadInput::Button(PadButton::South)));
        assert_eq!(b.actions_for(PadInput::Button(PadButton::South), PadContext::Menu), vec![PadAction::Confirm]);
        assert_eq!(b.actions_for(PadInput::Button(PadButton::South), PadContext::Game), vec![PadAction::PrimaryAttack]);
        assert_eq!(b.settings, PadSettings::default());
    }

    #[test]
    fn pad_rebind_clears_the_conflict_in_the_same_context_only() {
        let mut b = PadBindings::default();
        let cleared = b.assign(PadAction::Cancel, 1, PadInput::Button(PadButton::South));
        assert_eq!(cleared, vec![(PadAction::Confirm, 0)]);
        assert!(b.unbound(PadAction::Confirm));
        assert_eq!(b.get(PadAction::Cancel, 1), Some(PadInput::Button(PadButton::South)));
        assert_eq!(b.get(PadAction::PrimaryAttack, 0), Some(PadInput::Button(PadButton::South)), "the game context keeps it");
        let cleared = b.assign(PadAction::Interact, 0, PadInput::Button(PadButton::South));
        assert_eq!(cleared, vec![(PadAction::PrimaryAttack, 0)]);
        assert_eq!(b.get(PadAction::Cancel, 1), Some(PadInput::Button(PadButton::South)), "the menu context keeps it");
        b.clear(PadAction::Cancel, 1);
        assert_eq!(b.get(PadAction::Cancel, 1), None);
        assert_eq!(b.get(PadAction::Cancel, 7), None, "a slot past 1 means slot 1");
        b.reset(PadAction::Confirm);
        assert_eq!(b.get(PadAction::Confirm, 0), Some(PadInput::Button(PadButton::South)));
        b.reset_all();
        assert_eq!(b, PadBindings::default());
    }

    #[test]
    fn pad_defaults_are_not_saved() {
        let b = PadBindings::default();
        assert_eq!(b.overrides_json(), None);
        let (stock, mods) = (Bindings::default(), ModBindings::default());
        assert_eq!(document_json_with_pad(&stock, &mods, &b), document_json(&stock, &mods));
        let mut b = b;
        b.assign(PadAction::Cancel, 1, PadInput::Button(PadButton::North));
        b.assign(PadAction::Cancel, 1, PadInput::Button(PadButton::East));
        b.reset(PadAction::Cancel);
        assert_eq!(b.overrides_json(), None);
    }

    #[test]
    fn pad_bindings_round_trip_through_the_document_and_leave_the_keys_alone() {
        let (mut stock, mods) = (Bindings::default(), ModBindings::default());
        stock.assign(ci("weapons"), 0, Input::Key(0x47));
        let mut b = PadBindings::default();
        b.assign(PadAction::Confirm, 0, PadInput::Button(PadButton::West));
        b.assign(PadAction::TabPrev, 1, PadInput::Axis(PadAxis::RightX, false));
        b.clear(PadAction::Inventory, 0);
        b.settings = PadSettings { stick_deadzone: 0.3, trigger_deadzone: 0.1, axis_press: 0.6, repeat_delay_s: 0.5, repeat_interval_s: 0.2 };
        let text = document_text_with_pad(&stock, &mods, &b);
        assert_eq!(PadBindings::from_text(&text), b);
        assert_eq!(Bindings::from_text(&text), stock);
        assert_eq!(ModBindings::from_text(&text), mods);
        assert!(text.contains("\"pad_bindings\"") && text.contains("pad:west") && text.contains("pad:right_x-"));
        let back = PadBindings::from_text(&text);
        assert!(back.unbound(PadAction::Inventory));
        assert_eq!(back.get(PadAction::Confirm, 0), Some(PadInput::Button(PadButton::West)));
    }

    #[test]
    fn old_and_damaged_documents_give_the_pad_defaults() {
        let old = Bindings::default().to_text();
        assert_eq!(PadBindings::from_text(&old), PadBindings::default());
        assert_eq!(PadBindings::from_text("not json"), PadBindings::default());
        assert_eq!(PadBindings::from_text("{\"pad_bindings\": 5}"), PadBindings::default());
        let b = PadBindings::from_text(
            "{\"pad_bindings\":{\"bindings\":{\"confirm\":[\"pad:north\",\"junk\"],\"future_row\":[\"pad:south\",null]},\
             \"settings\":{\"stick_deadzone\":5.0,\"repeat_interval_s\":0.0}}}",
        );
        assert_eq!(b.get(PadAction::Confirm, 0), Some(PadInput::Button(PadButton::North)));
        assert_eq!(b.get(PadAction::Confirm, 1), None, "an unreadable token clears the slot");
        assert_eq!(b.get(PadAction::Cancel, 0), Some(PadInput::Button(PadButton::East)));
        assert_eq!(b.settings.stick_deadzone, 0.9, "clamped");
        assert_eq!(b.settings.repeat_interval_s, 0.02, "clamped");
        assert_eq!(b.settings.axis_press, PadSettings::default().axis_press);
    }

    #[test]
    fn pad_settings_sanitize_into_range() {
        let s = PadSettings { stick_deadzone: f32::NAN, trigger_deadzone: -1.0, axis_press: 0.0, repeat_delay_s: 99.0, repeat_interval_s: f32::NAN }.sanitized();
        let d = PadSettings::default();
        assert_eq!(s.stick_deadzone, d.stick_deadzone);
        assert_eq!(s.trigger_deadzone, 0.0);
        assert_eq!(s.axis_press, 0.1);
        assert_eq!(s.repeat_delay_s, 2.0);
        assert_eq!(s.repeat_interval_s, d.repeat_interval_s);
        assert_eq!(d.sanitized(), d);
    }

    #[test]
    fn ctrl_key_tokens_names_remap_and_secondary_defaults_work() {
        assert_eq!(VK_CTRLS, [0x11, 0xA2, 0xA3]);
        assert_eq!(Input::from_key_name("Ctrl+F12"), Some(Input::CtrlKey(0x7B)));
        assert_eq!(Input::from_key_name("Control + F12"), Some(Input::CtrlKey(0x7B)));
        assert_eq!(Input::from_key_name("ctrl+key:0x7b"), Some(Input::CtrlKey(0x7B)));
        assert_eq!(Input::CtrlKey(0x7B).token(), "ctrl+key:0x7b");
        assert_eq!(Input::from_token("ctrl+key:0x7b"), Some(Input::CtrlKey(0x7B)));
        assert_eq!(Input::from_token("ctrl+key:0x11"), None);
        assert_eq!(Input::from_token("ctrl+key:0xa2"), None);
        assert_eq!(Input::from_token("ctrl+mouse:1"), None);
        assert_eq!(Input::from_key_name("Ctrl+Ctrl"), None);
        assert_eq!(Input::from_key_name("Control+Control"), None);
        assert_eq!(Input::CtrlKey(0x7B).name_key().resolve(&|_| None), "Ctrl + F12");
        assert_eq!(
            Input::CtrlKey(0x7B).name_key().resolve(&|k| (k == "KeyControl").then(|| "Ctrl".to_string())),
            "Ctrl + F12"
        );

        let mut mods = ModBindings::default();
        mods.register_mod(
            "tools",
            [ModKeybindSpec {
                mod_id: "tools".into(),
                action_id: "dev_panel".into(),
                label: "Developer Menu".into(),
                default_key: Input::from_key_name("Ctrl+F12"),
                default_secondary: Input::from_key_name("F12"),
            }],
        );
        assert_eq!(mods.slots(0), Some([Some(Input::CtrlKey(0x7B)), Some(Input::Key(0x7B))]));
        assert_eq!(mods.actions_for(Input::CtrlKey(0x7B)), vec![("tools", "dev_panel")]);
        assert_eq!(mods.actions_for(Input::Key(0x7B)), vec![("tools", "dev_panel")]);
        assert_eq!(mods.overrides_json(), None);
        mods.set(0, 1, None);
        assert!(mods.overrides_json().is_some());
        mods.set(0, 1, Some(Input::Key(0x7B)));
        assert_eq!(mods.overrides_json(), None, "restoring secondary default drops override");

        let mut stock = Bindings::default();
        stock.assign(ci("hud"), 0, Input::CtrlKey(0x7B));
        let plain = stock.remap(&phys(&[0x7B]));
        assert!(plain.pressed.is_empty(), "plain F12 does not trigger Ctrl+F12");
        let chord = stock.remap(&phys(&[0x11, 0x7B]));
        assert_eq!(chord.pressed, vec![0x48]);

        let mut skill_b = Bindings::default();
        skill_b.assign(ci("skill9"), 0, Input::CtrlKey(0x43));
        assert!(!skill_b.claims_skill_remap_with_mods(Input::Key(0x43), false, false));
        assert!(skill_b.claims_skill_remap_with_mods(Input::Key(0x43), false, true));
        assert!(skill_b.claims_skill_remap(Input::CtrlKey(0x43), false));
        assert!(!skill_b.claims_skill_remap_with_mods(Input::Key(0x1b), false, true));
    }

    #[test]
    fn belt_controls_appear_in_host_rows_in_game_order_and_skip_viewer() {
        let host = key_rows_for(true);
        let viewer = key_rows();
        let all = all_key_rows();
        let expected = [
            ("belt_show", "CfgBeltShow"),
            ("belt1", "CfgBelt1"),
            ("belt2", "CfgBelt2"),
            ("belt3", "CfgBelt3"),
            ("belt4", "CfgBelt4"),
        ];
        let mut host_positions = Vec::new();
        for (id, game_name) in expected {
            let cmd = ci(id);
            let game_pos = GAME_COMMANDS.iter().position(|&g| g == game_name).unwrap();
            assert_eq!(all[game_pos], KeyRow::Cmd(cmd));
            assert!(!viewer.contains(&KeyRow::Cmd(cmd)), "{id} must stay hidden from viewer");
            assert_eq!(host.iter().filter(|&&r| r == KeyRow::Cmd(cmd)).count(), 1);
            host_positions.push(host.iter().position(|&r| r == KeyRow::Cmd(cmd)).unwrap());
            let mut b = Bindings::default();
            assert!(b.unbound(cmd));
            b.assign(cmd, 0, Input::Key(0xC0));
            let out = b.remap(&phys(&[0xC0]));
            assert_eq!(out.pressed, [0xC0]);
            assert!(out.keys[0xC0] && !out.keys[0]);
        }
        for pair in host_positions.windows(2) {
            assert_eq!(pair[1], pair[0] + 1, "belt rows stay contiguous in GAME_COMMANDS order");
        }
        let weapons_pos = host.iter().position(|&r| r == KeyRow::Cmd(ci("weapons"))).unwrap();
        assert_eq!(*host_positions.last().unwrap() + 1, weapons_pos);
    }

    #[test]
    fn from_json_over_populates_missing_belt_defaults_and_yields_on_gameplay_collision() {
        let mut base = Bindings::default();
        for n in 1..=8u16 {
            base.assign(ci(&format!("skill{n}")), 0, Input::Key(0x6F + n));
        }
        base.assign(ci("belt_show"), 0, Input::Key(0xC0));
        for n in 1..=4u16 {
            base.assign(ci(&format!("belt{n}")), 0, Input::Key(0x30 + n));
        }

        let no_collision = serde_json::json!({
            "bindings": {
                "skill1": ["key:0x70", null],
                "skill2": ["key:0x71", null],
                "skill3": ["key:0x72", null],
                "skill4": ["key:0x73", null],
                "hud": ["key:0xc0", null]
            }
        });
        let loaded = Bindings::from_json_over(&no_collision, base.clone());
        assert_eq!(loaded.get(ci("belt_show"), 0), Some(Input::Key(0xC0)));
        assert_eq!(loaded.get(ci("belt1"), 0), Some(Input::Key(0x31)));
        assert_eq!(loaded.get(ci("belt2"), 0), Some(Input::Key(0x32)));
        assert_eq!(loaded.get(ci("belt3"), 0), Some(Input::Key(0x33)));
        assert_eq!(loaded.get(ci("belt4"), 0), Some(Input::Key(0x34)));
        assert!(loaded.unbound(ci("hud")), "viewer-only row yields to missing host default");

        let colliding = serde_json::json!({
            "bindings": {
                "skill1": ["key:0x31", null],
                "skill2": ["key:0x71", null],
                "skill3": ["key:0x72", null],
                "skill4": ["key:0x73", null],
                "hud": ["key:0x31", null]
            }
        });
        let loaded = Bindings::from_json_over(&colliding, base);
        assert_eq!(loaded.get(ci("skill1"), 0), Some(Input::Key(0x31)));
        assert_eq!(loaded.get(ci("belt1"), 0), None, "belt1 yields when skill1 already claims 1");
        assert!(loaded.unbound(ci("belt1")));
        assert_eq!(loaded.get(ci("belt2"), 0), Some(Input::Key(0x32)));
        assert_eq!(loaded.get(ci("belt3"), 0), Some(Input::Key(0x33)));
        assert_eq!(loaded.get(ci("belt4"), 0), Some(Input::Key(0x34)));
        assert_eq!(loaded.get(ci("belt_show"), 0), Some(Input::Key(0xC0)));
        assert_eq!(loaded.get(ci("hud"), 0), Some(Input::Key(0x31)), "colliding default does not strip viewer row");
    }

    const HOST_ONLY_NEW: [&str; 23] = [
        "character", "inventory", "message_log", "quest_log", "skill_tree", "skill_pick", "chat", "run", "run_lock", "stand_still",
        "force_move", "show_items", "say0", "say1", "say2", "say3", "say4", "say5", "say6", "say7", "clear_screen", "minimap",
        "toggle_renderer",
    ];

    fn row(id: &str) -> usize {
        COMMANDS.iter().position(|c| c.id == id).unwrap_or_else(|| panic!("no row {id}"))
    }

    #[test]
    fn viewer_rows_and_document_are_unchanged() {
        const OLD_HOST_ROWS: [&str; 9] =
            ["party", "hireling", "loot_filter", "show_items_unfiltered", "belt_show", "belt1", "belt2", "belt3", "belt4"];
        let mut expected: Vec<KeyRow> = Vec::new();
        for r in all_key_rows() {
            match r {
                KeyRow::Missing(_) => {}
                KeyRow::Cmd(ci) if OLD_HOST_ROWS.contains(&COMMANDS[ci].id) || HOST_ONLY_NEW.contains(&COMMANDS[ci].id) => {}
                KeyRow::Spacer if expected.last().is_none_or(|l| *l == KeyRow::Spacer) => {}
                r => expected.push(r),
            }
        }
        while expected.last() == Some(&KeyRow::Spacer) {
            expected.pop();
        }
        assert_eq!(key_rows(), expected);
        assert_eq!(expected.first(), Some(&KeyRow::Cmd(row("skill1"))));
        assert_eq!(expected.last(), Some(&KeyRow::Cmd(row("reset"))));
        for id in HOST_ONLY_NEW {
            assert!(!key_rows().contains(&KeyRow::Cmd(row(id))), "{id} is hidden from the viewer");
            assert!(key_rows_for(true).contains(&KeyRow::Cmd(row(id))), "{id} is listed for a host");
            assert!(HOST_ROWS.contains(&id));
        }
        assert!(!HOST_ROWS.iter().any(|id| id.starts_with("fly_")), "the viewer uses the fly rows");
        // the new rows sit after belt4 and keep every older index
        assert_eq!(row("belt4") + 1, row("character"));
        assert_eq!(row("toggle_renderer"), COMMANDS.len() - 1);
        let b = Bindings::default();
        for id in HOST_ONLY_NEW {
            assert_eq!(b.slots[row(id)], [None, None], "{id}");
            assert_eq!(COMMANDS[row(id)].defaults, [None, None], "{id}");
        }
        let all: Vec<usize> = (0x08..0xFF).collect();
        let r = b.remap(&phys(&all));
        let plain = Bindings::from_json(&b.to_json()).remap(&phys(&all));
        assert_eq!((r.pressed, r.keys), (plain.pressed, plain.keys));
        assert!(Bindings::from_json(&b.to_json()) == b && Bindings::from_text(&b.to_text()) == b);
        assert_eq!(b.to_json()["version"], 1);
        assert_eq!(b.to_json().as_object().unwrap().len(), 3, "ui, version, bindings");
        assert!(b.to_json().get(DEFAULTS_REVISION).is_none(), "the viewer document has no revision");
    }

    #[test]
    fn host_document_writes_only_changed_rows() {
        let key = |vk: u16| Some(Input::Key(vk));
        let mut defaults = Bindings::default();
        defaults.slots[row("character")] = [key(0x41), key(0x43)];
        defaults.slots[row("run")] = [key(0x11), None];
        let mut b = defaults.clone();
        b.slots[row("character")] = [key(0xDE), None];
        b.slots[row("run")] = [None, None];
        b.slots[row("say0")] = [key(0x70), Some(Input::Mouse(5))];
        let v = b.to_json_changed(&defaults, 3);
        assert_eq!(v[DEFAULTS_REVISION], 3);
        assert_eq!(v["version"], 1);
        assert_eq!(v["ui"], b.to_json()["ui"]);
        let rows = v["bindings"].as_object().unwrap();
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert_eq!(rows["character"], json!(["key:0xde", null]));
        assert_eq!(rows["run"], json!([null, null]), "an unbind is written");
        assert_eq!(rows["say0"], json!(["key:0x70", "mouse:5"]));
        assert!(!rows.contains_key("inventory"), "untouched rows are left out");
        assert_eq!(Bindings::from_json_host(&v, &defaults, 3, |_| None), b);
        let text = host_document_text(&b, &ModBindings::default(), &defaults, 3);
        assert_eq!(Bindings::from_text_host(&text, &defaults, 3, |_| None), b);
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), v, "no mod rows, same document");
        let none = defaults.to_json_changed(&defaults, 3);
        assert!(none["bindings"].as_object().unwrap().is_empty());
        assert_eq!(Bindings::from_json_host(&none, &defaults, 3, |_| None), defaults);
        // a BOM in front of the text is stripped
        assert_eq!(Bindings::from_text_host(&format!("\u{feff}{text}"), &defaults, 3, |_| None), b);
    }

    #[test]
    fn host_document_upgrade_treats_rows_at_the_old_default_as_untouched() {
        let key = |vk: u16| Some(Input::Key(vk));
        let (inv, chr, qst, say, run, chat) = (row("inventory"), row("character"), row("quest_log"), row("say0"), row("run"), row("chat"));
        let mut old = Bindings::default();
        old.slots[inv] = [key(0x49), key(0x42)];
        old.slots[chr] = [key(0x41), None];
        old.slots[qst] = [key(0x51), None];
        let previous: fn(u32) -> Option<Bindings> = |rev| {
            (rev == 0).then(|| {
                let mut p = Bindings::default();
                p.slots[row("inventory")] = [Some(Input::Key(0x49)), Some(Input::Key(0x42))];
                p.slots[row("character")] = [Some(Input::Key(0x41)), None];
                p.slots[row("quest_log")] = [Some(Input::Key(0x51)), None];
                p
            })
        };
        // revision 1 defaults: Inventory moved to Y, Character gained C, Phrase 1 takes Num 0 + the user's X, Chat takes Q
        let mut new = Bindings::default();
        new.slots[inv] = [key(0x59), None];
        new.slots[chr] = [key(0x41), key(0x43)];
        new.slots[qst] = [key(0x51), None];
        new.slots[say] = [key(0x60), key(0x58)];
        new.slots[chat] = [key(0x0D), key(0x42)];
        new.slots[run] = [key(0x11), None];
        // a full dump written at revision 0 (no `defaults_revision`): Inventory at the old default, Character changed
        // to X and Quest Log unbound by the user, the new rows absent
        let mut doc = old.to_json();
        doc["bindings"]["character"] = json!(["key:0x58", null]);
        doc["bindings"]["quest_log"] = json!([null, null]);
        let b = Bindings::from_json_host(&doc, &new, 1, previous);
        assert_eq!(b.slots[inv], [key(0x59), None], "present at the old default: the new default");
        assert_eq!(b.slots[chr], [key(0x58), None], "a changed row is kept exactly");
        assert_eq!(b.slots[qst], [None, None], "an explicit unbind is kept");
        assert_eq!(b.slots[say], [key(0x60), None], "an absent row loses an input an explicit row holds (secondary)");
        assert_eq!(b.slots[chat], [key(0x0D), key(0x42)], "an untouched row (Inventory at the old default) claims nothing");
        assert_eq!(b.slots[run], [key(0x11), None]);
        let mut doc2 = old.to_json();
        doc2["bindings"]["character"] = json!(["key:0x0d", "key:0x62"]);
        let b = Bindings::from_json_host(&doc2, &new, 1, previous);
        assert_eq!(b.slots[chat], [None, key(0x42)], "primary slot cleared, secondary stays in place");
        // the explicit unbind frees nothing
        let mut doc3 = old.to_json();
        doc3["bindings"]["quest_log"] = json!([null, null]);
        let b = Bindings::from_json_host(&doc3, &new, 1, previous);
        assert_eq!((b.slots[qst], b.slots[say]), ([None, None], [key(0x60), key(0x58)]));
        // a document at the current revision or newer: every present row is explicit, no upgrade
        for rev in [1u32, 2] {
            let mut cur = old.to_json();
            cur[DEFAULTS_REVISION] = json!(rev);
            let b = Bindings::from_json_host(&cur, &new, 1, previous);
            assert_eq!(b.slots[inv], [key(0x49), key(0x42)], "revision {rev}");
            assert_eq!(b.slots[say], [None, None], "revision {rev}: Phrase 1 is a present row too");
            assert_eq!(b.slots[chat], [None, None], "the full dump lists Chat itself: an explicit empty row");
        }
        // an unknown previous revision: every present row is explicit
        let b = Bindings::from_json_host(&old.to_json(), &new, 1, |_| None);
        assert_eq!(b.slots[inv], [key(0x49), key(0x42)]);
        assert_eq!(b.slots[chr], [key(0x41), None]);
        // junk, a non-object and a document without rows are the defaults
        for text in ["not json", "[]", "{}", r#"{"bindings": 3}"#, ""] {
            assert_eq!(Bindings::from_text_host(text, &new, 1, previous), new, "{text:?}");
        }
        // a row whose slot was only auto-displaced when the user bound that key elsewhere in rev 0 counts as untouched
        // (so its surviving old default slot does not steal a new rev-1 default like Run = Ctrl)
        let mut doc_displaced = old.clone();
        doc_displaced.assign(row("skill1"), 0, Input::Key(0x51)); // displaces fly_down's Q -> fly_down = [Ctrl, None]
        let b = Bindings::from_json_host(&doc_displaced.to_json(), &new, 1, previous);
        assert_eq!(b.slots[row("skill1")], [key(0x51), None]);
        assert_eq!(b.slots[run], [key(0x11), None], "displaced fly_down [Ctrl, None] does not steal Run = Ctrl");
        // corrupted tokens, wrong types, and missing slots fall back to defaults instead of turning into explicit unbinds
        for bad in [
            r#"{"defaults_revision": 1, "bindings": {"inventory": ["key:bogus", null]}}"#,
            r#"{"defaults_revision": 1, "bindings": {"inventory": [123, null]}}"#,
            r#"{"defaults_revision": 1, "bindings": {"inventory": []}}"#,
            r#"{"defaults_revision": 1, "bindings": {"inventory": ["key:0x49"]}}"#,
        ] {
            let b = Bindings::from_text_host(bad, &new, 1, previous);
            assert_eq!(b.slots[inv], new.slots[inv], "corrupted row keeps default: {bad}");
        }
        // unknown rows are ignored
        let b = Bindings::from_text_host(r#"{"bindings": {"no_such_row": ["key:0x41", null]}}"#, &new, 1, |_| None);
        assert_eq!(b, new);
    }
}
