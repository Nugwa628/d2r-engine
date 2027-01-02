//! The game's own key bindings for the standalone client: the original commands (Character, Inventory, Skill Tree,
//! Skill Pick, Skill 1-16, Show Belt, Belt 1-4, ...) looked up semantically, from the original defaults, the
//! installed per-player key file and the ui Controls overrides. Pure CPU; the host maps its window events to a
//! Windows virtual-key code ([`vk_for`]) and asks [`GameKeys::command_of`].
//!
//! - Key file: SOURCE format, MEASURED on this host's files in `Saved Games/Diablo II Resurrected` (`asd.key`
//!   2026-10-29: 1382 bytes = u16 header 0x25 + 138 records; `Custom.key`: 0x25 + 120 records): records of 10 bytes
//!   {u32 command id, u16 key code, u32 slot}, little endian. Key codes: Windows virtual-key codes below 0x100,
//!   0xffff unbound, 0x103 / 0x104 the mouse wheel up / down (Select Previous / Next Skill, MEASURED). HYPOTHESIS:
//!   0x100 / 0x101 / 0x102 = mouse buttons 3 / 4 / 5
//!   (AutoMap, Show Items and Run Lock carry them as their second key, as the classic middle / side buttons).
//! - Slots: every single-key command of the measured files has slot 1 set and slot 0 unbound, so slot 1 is taken as
//!   Key 1 (primary, index 0 here) and slot 0 as Key 2 (HYPOTHESIS for the Controls column order).
//! - Command ids: the measured key file records with the game's command index table (Character 0, Inventory 1, Quest
//!   Log 4, AutoMap 7, Skill Tree 12, Skill Pick 13, Skill 1-8 = 14-21, Show Belt 22, Belt 1-4 =
//!   23-26, Clear Screen 38, Select Previous / Next Skill 39 / 40, Swap Weapons 44, Skill 9-16 = 46-53, Zoom 57). The
//!   ids without a [`GameCommand`] that a host dispatches are listed in [`KEY_FILE_ROWS`]: Message Log 3 (SOURCE, the
//!   client's message log toggle), Run 34 / Run Lock 35 / Stand Still 36 / Force Move 59 / Move 63-66 (MEASURED key
//!   file, SOURCE in the client's movement input), Show Items 37 (MEASURED), Phrases 27-33 / 55 (CfgSay*n* = id 27 + n,
//!   CfgSay7X = 55, HYPOTHESIS: the default keys Num *n*). Other ids of a key file are kept by id
//!   ([`GameKeys::by_id`]) and not named here.
//! - Defaults ([`GameKeys::defaults`]): Character A + C, Inventory I + B, Quest Log Q, Skill Tree T, Skill Pick S, Skill 1-8
//!   F1-F8, Skill 9-16 unbound, Show Belt ` (the ~ key), Belt 1-4 = 1-4, wheel up / down = previous / next skill,
//!   Swap Weapons W, Clear Screen Space (`asd.key` id 38 = 0x20, slot 1), AutoMap Tab (+ 0x100), Zoom F. Evidence: MEASURED `asd.key` (written while Settings.json
//!   "Default Key Bindings" was 0) and public D2R control guides (community documentation: gamepressure
//!   <https://www.gamepressure.com/diablo-ii-resurrected/controls/z5ebf8>, gamenguides
//!   <https://www.gamenguides.com/diablo-ii-resurrected-pc-keyboard-controls>: A / C character, B / I inventory, Q quest log,
//!   T skill tree, S skill pick for the right hand, F1-F8 skills, ` show belt, 1-4 belt). The game's own default
//!   tables are filled at run time; the "Resurrected" default set (Settings value 1) is
//!   UNRESOLVED, the defaults above stand for it and [`GameKeys::notes`] says so. Quest Log: `asd.key` id 4 = Q (slot 1,
//!   slot 0 unbound); the user's 2022 `Custom.key` and older `.keyo` files have L there (custom sets, not defaults).
//!   The measured Classic key file also supplies Party P (id 2) and Mercenary O (id 54), which the client reads by id.
//! - Skill hotkey slots ([`GameCommand::hotkey_slot`]): the server keeps 16 hotkey slots per client, each {skill,
//!   hand, item owner} (SOURCE D2MOO 2d43228, MIT, public legacy code reconstruction of 1.14d, D2R parity a HYPOTHESIS:
//!   `source/D2Game/src/GAME/Clients.cpp` `CLIENTS_SetSkillHotKey` / the join loop `for i < 16` that sends server 0x7B
//!   per assigned slot; `SCmd.cpp` 0x7B {slot u8, skill i16, hand byte 0x08 = left else 0, item GUID}, 8 bytes).
//!   HYPOTHESIS: slot i is the command Skill i + 1 (16 slots, 16 Skill commands).
//! - Which key file ([`GameKeys::load`]), HYPOTHESIS (community knowledge of D2R saves; one host's files): the
//!   character's `<name>.key` when the host passes the character name and the file exists; else `Custom.key` when
//!   Settings.json "Default Key Bindings" is 2 (Custom); else the defaults (0 Classic / 1 Resurrected).
//!   The older `.keyo` files are not read.
//! - Local overrides ([`GameKeys::apply_overrides`]): a viewer command of [`super::COMMANDS`] with the same
//!   `game_name` whose two keys the user changed in the ui Controls tab replaces the game command's keys. A row
//!   left at the viewer default does not (the viewer's digit skill keys would take the belt keys).
//! - Physical / logical keys ([`vk_for`]): an ASCII letter or digit of the logical key gives its code (as a Windows
//!   virtual-key code follows the layout); anything else, and a digit typed with Shift (`!`), uses the physical key's
//!   W3C code name (winit `KeyCode` Debug names: `KeyC`, `Digit1`, `Backquote`, `F1`, ...) at US positions
//!   (HYPOTHESIS for non-US layouts). Left / right modifiers give the generic Shift / Control / Alt codes that the key
//!   file stores.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Bindings, Input, COMMANDS};

/// ui: Controls rows (`Cfg*` string keys) of key file command ids that have no [`GameCommand`]: Party Screen (2),
/// Mercenary Screen (54), Message Log (3), Phrases CfgSay0..6 (27-33) and CfgSay7X (55), Run (34), Run Lock (35),
/// Stand Still (36), Show Items (37), Force Move (59) and Move Up / Right / Down / Left (63-66); evidence in the
/// module notes.
pub const KEY_FILE_ROWS: &[(u32, &str)] = &[
    (2, "CfgParty"),
    (54, "Cfghireling"),
    (3, "CfgMessageLog"),
    (27, "CfgSay0"),
    (28, "CfgSay1"),
    (29, "CfgSay2"),
    (30, "CfgSay3"),
    (31, "CfgSay4"),
    (32, "CfgSay5"),
    (33, "CfgSay6"),
    (55, "CfgSay7X"),
    (34, "CfgRun"),
    (35, "CfgRunLock"),
    (36, "CfgStandStill"),
    (37, "CfgShowItems"),
    (59, "CfgForceMove"),
    (63, "CfgMoveUp"),
    (64, "CfgMoveRight"),
    (65, "CfgMoveDown"),
    (66, "CfgMoveLeft"),
];

/// The key file command id of a Controls row's `Cfg*` name: a [`GameCommand`] id, else a [`KEY_FILE_ROWS`] entry.
pub fn key_file_id(game_name: &str) -> Option<u32> {
    GameCommand::from_game_name(game_name)
        .and_then(GameCommand::id)
        .or_else(|| KEY_FILE_ROWS.iter().find(|(_, g)| *g == game_name).map(|(id, _)| *id))
}

/// The key code of an unbound slot in the key file.
pub const UNBOUND: u16 = 0xffff;

/// An original command, by meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GameCommand {
    Character,
    Inventory,
    QuestLog,
    AutoMap,
    SkillTree,
    /// the skill selection of the right hand (public control guides)
    SkillPick,
    /// Skill 1..=16
    Skill(u8),
    BeltShow,
    /// Belt 1..=4 (bottom row column 0..=3)
    Belt(u8),
    SkillPrevious,
    SkillNext,
    SwapWeapons,
    /// closes the open panels (public control guides; HYPOTHESIS for the waypoint panel, `waypoints_panel` note)
    ClearScreen,
    Zoom,
}

impl GameCommand {
    /// Every named command, in id order.
    pub fn all() -> Vec<GameCommand> {
        let mut v: Vec<GameCommand> = (0..64).filter_map(GameCommand::from_id).collect();
        v.sort_by_key(|c| c.id());
        v
    }

    /// The command id of the key file; `None` for an out-of-range skill or belt number.
    pub fn id(self) -> Option<u32> {
        Some(match self {
            GameCommand::Character => 0,
            GameCommand::Inventory => 1,
            GameCommand::QuestLog => 4,
            GameCommand::AutoMap => 7,
            GameCommand::SkillTree => 12,
            GameCommand::SkillPick => 13,
            GameCommand::Skill(n @ 1..=8) => 13 + u32::from(n),
            GameCommand::Skill(n @ 9..=16) => 37 + u32::from(n),
            GameCommand::BeltShow => 22,
            GameCommand::Belt(n @ 1..=4) => 22 + u32::from(n),
            GameCommand::SkillPrevious => 39,
            GameCommand::SkillNext => 40,
            GameCommand::ClearScreen => 38,
            GameCommand::SwapWeapons => 44,
            GameCommand::Zoom => 57,
            GameCommand::Skill(_) | GameCommand::Belt(_) => return None,
        })
    }

    pub fn from_id(id: u32) -> Option<GameCommand> {
        Some(match id {
            0 => GameCommand::Character,
            1 => GameCommand::Inventory,
            4 => GameCommand::QuestLog,
            7 => GameCommand::AutoMap,
            12 => GameCommand::SkillTree,
            13 => GameCommand::SkillPick,
            14..=21 => GameCommand::Skill((id - 13) as u8),
            22 => GameCommand::BeltShow,
            23..=26 => GameCommand::Belt((id - 22) as u8),
            38 => GameCommand::ClearScreen,
            39 => GameCommand::SkillPrevious,
            40 => GameCommand::SkillNext,
            44 => GameCommand::SwapWeapons,
            46..=53 => GameCommand::Skill((id - 37) as u8),
            57 => GameCommand::Zoom,
            _ => return None,
        })
    }

    /// The command's label string key (`Cfg*`, keybinds.json / ui.json), as in [`super::GAME_COMMANDS`].
    pub fn game_name(self) -> String {
        match self {
            GameCommand::Character => "CfgCharacter".into(),
            GameCommand::Inventory => "CfgInventory".into(),
            GameCommand::QuestLog => "CfgQuestLog".into(),
            GameCommand::AutoMap => "CfgAutoMap".into(),
            GameCommand::SkillTree => "CfgSkillTree".into(),
            GameCommand::SkillPick => "CfgSkillPick".into(),
            GameCommand::Skill(n) => format!("CfgSkill{n}"),
            GameCommand::BeltShow => "CfgBeltShow".into(),
            GameCommand::Belt(n) => format!("CfgBelt{n}"),
            GameCommand::SkillPrevious => "Cfgskillup".into(),
            GameCommand::SkillNext => "Cfgskilldown".into(),
            GameCommand::SwapWeapons => "Cfgswapweapons".into(),
            GameCommand::ClearScreen => "CfgClearScreen".into(),
            GameCommand::Zoom => "Cfgzoom".into(),
        }
    }

    /// The server hotkey slot (0..16) of a Skill command (module notes, HYPOTHESIS: Skill n = slot n - 1).
    pub fn hotkey_slot(self) -> Option<u8> {
        match self {
            GameCommand::Skill(n @ 1..=16) => Some(n - 1),
            _ => None,
        }
    }

    /// The Skill command of a server hotkey slot (0..16).
    pub fn from_hotkey_slot(slot: u8) -> Option<GameCommand> {
        (slot < 16).then_some(GameCommand::Skill(slot + 1))
    }

    fn from_game_name(name: &str) -> Option<GameCommand> {
        GameCommand::all().into_iter().find(|c| c.game_name() == name)
    }
}

/// The input of a key file code; `None` = unbound or an unknown code.
pub fn input_of_code(code: u16) -> Option<Input> {
    match code {
        UNBOUND => None,
        0x100 => Some(Input::Mouse(3)),
        0x101 => Some(Input::Mouse(4)),
        0x102 => Some(Input::Mouse(5)),
        0x103 => Some(Input::WheelUp),
        0x104 => Some(Input::WheelDown),
        c if c < 0x100 => Some(Input::Key(c)),
        _ => None,
    }
}

/// One key file record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub command: u32,
    pub code: u16,
    pub slot: u32,
}

/// A parsed key file (`<name>.key`, `Custom.key`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyFile {
    /// the leading u16 (0x25 in every measured file; meaning UNRESOLVED, not checked)
    pub header: u16,
    pub records: Vec<Record>,
}

pub fn parse_key_file(bytes: &[u8]) -> Result<KeyFile, String> {
    if bytes.len() < 2 || (bytes.len() - 2) % 10 != 0 {
        return Err(format!("key file: {} bytes is not 2 + n x 10", bytes.len()));
    }
    let u32_at = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
    let records = bytes[2..]
        .chunks_exact(10)
        .enumerate()
        .map(|(i, _)| {
            let o = 2 + i * 10;
            Record { command: u32_at(o), code: u16::from_le_bytes([bytes[o + 4], bytes[o + 5]]), slot: u32_at(o + 6) }
        })
        .collect();
    Ok(KeyFile { header: u16::from_le_bytes([bytes[0], bytes[1]]), records })
}

/// The bindings of the original commands: two keys each, [Key 1, Key 2].
#[derive(Clone, Debug, PartialEq)]
pub struct GameKeys {
    by_id: BTreeMap<u32, [Option<Input>; 2]>,
    /// where each layer came from (defaults, key file path, overrides) and the UNRESOLVED choices taken
    pub notes: Vec<String>,
}

impl Default for GameKeys {
    fn default() -> Self {
        GameKeys::defaults()
    }
}

impl GameKeys {
    /// The original defaults (module notes: MEASURED key file + public control guides).
    pub fn defaults() -> Self {
        let k = |vk: u16| Some(Input::Key(vk));
        let mut by_id = BTreeMap::new();
        let mut put = |c: GameCommand, keys: [Option<Input>; 2]| {
            if let Some(id) = c.id() {
                by_id.insert(id, keys);
            }
        };
        put(GameCommand::Character, [k(0x41), k(0x43)]);
        put(GameCommand::Inventory, [k(0x49), k(0x42)]);
        put(GameCommand::QuestLog, [k(0x51), None]);
        put(GameCommand::AutoMap, [k(0x09), input_of_code(0x100)]);
        put(GameCommand::SkillTree, [k(0x54), None]);
        put(GameCommand::SkillPick, [k(0x53), None]);
        for n in 1..=16u8 {
            put(GameCommand::Skill(n), [if n <= 8 { k(0x6F + u16::from(n)) } else { None }, None]);
        }
        put(GameCommand::BeltShow, [k(0xC0), None]);
        for n in 1..=4u8 {
            put(GameCommand::Belt(n), [k(0x30 + u16::from(n)), None]);
        }
        put(GameCommand::SkillPrevious, [Some(Input::WheelUp), None]);
        put(GameCommand::SkillNext, [Some(Input::WheelDown), None]);
        put(GameCommand::SwapWeapons, [k(0x57), None]);
        put(GameCommand::ClearScreen, [k(0x20), None]);
        put(GameCommand::Zoom, [k(0x46), None]);
        // The Party and Mercenary presenters dispatch these two installed commands by id.
        by_id.insert(2, [k(u16::from(b'P')), None]);
        by_id.insert(54, [k(u16::from(b'O')), None]);
        // Named so an explicit unbind is never mistaken for a missing record: Message Log, Phrases, the movement
        // modifiers, Show Items and the Move rows (Run Lock keeps Key 2 empty: the client never dispatched it).
        by_id.insert(3, [k(0x4D), None]);
        for n in 0..=6u16 {
            by_id.insert(27 + u32::from(n), [k(0x60 + n), None]);
        }
        by_id.insert(55, [k(0x67), None]);
        by_id.insert(34, [k(0x11), None]);
        by_id.insert(35, [k(0x52), None]);
        by_id.insert(36, [k(0x10), None]);
        by_id.insert(37, [k(0x12), Some(Input::Mouse(4))]);
        by_id.insert(59, [k(0x45), None]);
        for id in 63..=66 {
            by_id.insert(id, [None, None]);
        }
        GameKeys { by_id, notes: vec!["defaults: original (measured key file, public control guides)".into()] }
    }

    /// The records of a key file over the current keys: slot 1 = Key 1, slot 0 = Key 2 (module notes); an unbound
    /// record clears its slot; a record with another slot is ignored.
    pub fn apply_key_file(&mut self, file: &KeyFile) {
        for r in &file.records {
            let index = match r.slot {
                1 => 0,
                0 => 1,
                _ => continue,
            };
            self.by_id.entry(r.command).or_insert([None, None])[index] = input_of_code(r.code);
        }
    }

    /// The ui Controls tab's changed rows (module notes) over the current keys.
    pub fn apply_overrides(&mut self, bindings: &Bindings) {
        for (ci, c) in COMMANDS.iter().enumerate() {
            let (Some(name), Some(slots)) = (c.game_name, bindings.slots.get(ci)) else { continue };
            if *slots == c.defaults {
                continue;
            }
            if let Some(id) = key_file_id(name) {
                self.by_id.insert(id, *slots);
                self.notes.push(format!("override: {name} from the Controls tab"));
            }
        }
    }

    /// Defaults, then the player's key file in `saved_games` (module notes), then nothing else; the host applies
    /// [`GameKeys::apply_overrides`] after. A missing or unreadable file keeps the defaults and is noted.
    pub fn load(saved_games: &Path, character: Option<&str>) -> Self {
        let mut keys = GameKeys::defaults();
        let setting = std::fs::read(saved_games.join("Settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.get("Default Key Bindings").and_then(Value::as_i64));
        let own = character
            .filter(|n| !n.is_empty() && !n.contains(['/', '\\', ':', '.']))
            .map(|n| saved_games.join(format!("{n}.key")))
            .filter(|p| p.is_file());
        let file = own.or_else(|| (setting == Some(2)).then(|| saved_games.join("Custom.key")));
        match &file {
            Some(path) => match std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| parse_key_file(&b)) {
                Ok(f) => {
                    keys.apply_key_file(&f);
                    keys.notes.push(format!("key file: {}", path.display()));
                }
                Err(e) => keys.notes.push(format!("key file {} not used: {e}", path.display())),
            },
            None if setting == Some(1) => keys.notes.push("Settings \"Default Key Bindings\" 1 (Resurrected): that default set is UNRESOLVED, original defaults used".into()),
            None => {}
        }
        keys
    }

    /// Replace a command's keys (the client's skill key rule, `d2r-client` `ui::skill_keys`).
    pub fn set_inputs(&mut self, c: GameCommand, keys: [Option<Input>; 2]) {
        if let Some(id) = c.id() {
            self.by_id.insert(id, keys);
        }
    }

    /// ui: replace the keys of a key file command id without a [`GameCommand`] ([`KEY_FILE_ROWS`]).
    pub fn set_by_id(&mut self, id: u32, keys: [Option<Input>; 2]) {
        self.by_id.insert(id, keys);
    }

    /// Clears `inputs` from every command id except `keep` (the ids a Controls row set explicitly); returns what was
    /// cleared (id, input) for the notes.
    pub fn yield_inputs(&mut self, inputs: &[Input], keep: &[u32]) -> Vec<(u32, Input)> {
        let mut cleared = Vec::new();
        for (id, keys) in self.by_id.iter_mut().filter(|(id, _)| !keep.contains(id)) {
            for x in keys.iter_mut() {
                if let Some(i) = x.filter(|i| inputs.contains(i)) {
                    *x = None;
                    cleared.push((*id, i));
                }
            }
        }
        cleared
    }

    /// Includes both key-file slots, also for commands without a GameCommand variant.
    pub fn uses_input(&self, input: Input) -> bool {
        self.by_id.values().any(|pair| pair.contains(&Some(input)))
    }

    /// Every key in use with its key file command id, also of ids without a [`GameCommand`].
    pub fn bound(&self) -> impl Iterator<Item = (u32, Input)> + '_ {
        self.by_id.iter().flat_map(|(id, pair)| pair.iter().flatten().map(|i| (*id, *i)))
    }

    /// The keys of a command [Key 1, Key 2].
    pub fn inputs(&self, c: GameCommand) -> [Option<Input>; 2] {
        c.id().and_then(|id| self.by_id.get(&id).copied()).unwrap_or([None, None])
    }

    /// The keys of a key file command id (also the ids without a [`GameCommand`]).
    pub fn by_id(&self, id: u32) -> [Option<Input>; 2] {
        self.by_id.get(&id).copied().unwrap_or([None, None])
    }

    /// The keys of a command id when a layer named it (a key file record, also an unbound one);
    /// `None` when no layer did, so the caller can apply its own default.
    pub fn bound_id(&self, id: u32) -> Option<[Option<Input>; 2]> {
        self.by_id.get(&id).copied()
    }

    /// The first command of `among` (in that order) that `input` is bound to.
    pub fn command_of(&self, input: Input, among: &[GameCommand]) -> Option<GameCommand> {
        among.iter().copied().find(|c| self.inputs(*c).contains(&Some(input)))
    }

    /// ui: the names of a key file command id's [Key 1, Key 2] (`keybinds.json` names through `strings`).
    pub fn labels_by_id(&self, id: u32, strings: &dyn Fn(&str) -> Option<String>) -> [Option<String>; 2] {
        self.by_id(id).map(|i| i.map(|i| i.name_key().resolve(strings)))
    }

    /// The name of the command's first bound key (`keybinds.json` names through `strings`), `None` when unbound.
    pub fn label(&self, c: GameCommand, strings: &dyn Fn(&str) -> Option<String>) -> Option<String> {
        self.inputs(c).iter().flatten().next().map(|i| i.name_key().resolve(strings))
    }

    /// The first and the last bound skill key names (Skill 1..16, Key 1), for the skill select help line
    /// `SkillSelectSkillBindingHelpText` (HYPOTHESIS: first .. last bound).
    pub fn skill_bind_range(&self, strings: &dyn Fn(&str) -> Option<String>) -> Option<(String, String)> {
        let bound: Vec<Input> = (1..=16u8)
            .filter_map(|n| self.inputs(GameCommand::Skill(n)).into_iter().flatten().next())
            .collect();
        let name = |i: &Input| i.name_key().resolve(strings);
        Some((name(bound.first()?), name(bound.last()?)))
    }
}

/// The default player folder: `%USERPROFILE%/Saved Games/Diablo II Resurrected` (HYPOTHESIS: the folder is not
/// redirected).
pub fn default_saved_games_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE")?;
    Some(PathBuf::from(home).join("Saved Games").join("Diablo II Resurrected"))
}

/// The virtual-key code of an ASCII letter or digit.
pub fn vk_of_char(c: char) -> Option<u16> {
    c.is_ascii_alphanumeric().then(|| c.to_ascii_uppercase() as u16)
}

/// The virtual-key code of a W3C key code name (winit `KeyCode` Debug name), modifiers as the generic codes.
pub fn vk_of_code_name(name: &str) -> Option<u16> {
    let tail = |p: &str| name.strip_prefix(p);
    if let Some(l) = tail("Key").filter(|l| l.len() == 1) {
        return vk_of_char(l.chars().next()?).filter(|v| (0x41..=0x5A).contains(v));
    }
    if let Some(d) = tail("Digit").and_then(|d| d.parse::<u16>().ok()).filter(|d| *d <= 9) {
        return Some(0x30 + d);
    }
    if let Some(d) = tail("Numpad").and_then(|d| d.parse::<u16>().ok()).filter(|d| *d <= 9) {
        return Some(0x60 + d);
    }
    if let Some(f) = tail("F").and_then(|f| f.parse::<u16>().ok()).filter(|f| (1..=24).contains(f)) {
        return Some(0x6F + f);
    }
    Some(match name {
        "Backspace" => 0x08,
        "Tab" => 0x09,
        "Enter" | "NumpadEnter" => 0x0D,
        "ShiftLeft" | "ShiftRight" => 0x10,
        "ControlLeft" | "ControlRight" => 0x11,
        "AltLeft" | "AltRight" => 0x12,
        "Pause" => 0x13,
        "CapsLock" => 0x14,
        "Escape" => 0x1B,
        "Space" => 0x20,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "End" => 0x23,
        "Home" => 0x24,
        "ArrowLeft" => 0x25,
        "ArrowUp" => 0x26,
        "ArrowRight" => 0x27,
        "ArrowDown" => 0x28,
        "PrintScreen" => 0x2C,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "SuperLeft" | "MetaLeft" => 0x5B,
        "SuperRight" | "MetaRight" => 0x5C,
        "ContextMenu" => 0x5D,
        "NumpadMultiply" => 0x6A,
        "NumpadAdd" => 0x6B,
        "NumpadComma" => 0x6C,
        "NumpadSubtract" => 0x6D,
        "NumpadDecimal" => 0x6E,
        "NumpadDivide" => 0x6F,
        "NumLock" => 0x90,
        "ScrollLock" => 0x91,
        "Semicolon" => 0xBA,
        "Equal" => 0xBB,
        "Comma" => 0xBC,
        "Minus" => 0xBD,
        "Period" => 0xBE,
        "Slash" => 0xBF,
        "Backquote" => 0xC0,
        "BracketLeft" => 0xDB,
        "Backslash" => 0xDC,
        "BracketRight" => 0xDD,
        "Quote" => 0xDE,
        "IntlBackslash" => 0xE2,
        _ => return None,
    })
}

/// The virtual-key code of one key press (module notes): the logical character when it is an ASCII letter or
/// digit, else the physical key's code name.
pub fn vk_for(logical: Option<char>, code_name: &str) -> Option<u16> {
    vk_for_with_unmodified(logical, None, code_name)
}

/// The virtual-key code of one key press with optional unmodified layout character (`key_without_modifiers`):
/// 1. Numpad digits always map to `VK_NUMPAD0..9` (`0x60..=0x69`) so they never collide with the digit row.
/// 2. An ASCII letter or digit in `logical` takes precedence (so QWERTZ `Y`/`Z` and AZERTY `A`/`Q`/`Z`/`W` follow
///    the active layout's letters).
/// 3. If `logical` is non-alphanumeric (for example under `AltGr` or `Ctrl` chords, or shifted digits), an ASCII
///    letter or digit in `unmodified` preserves layout letters (`Y`/`Z`, `A`/`Q`).
/// 4. Otherwise fall back to the physical W3C key code (handles dead keys such as QWERTZ `^`/`´`, umlauts,
///    AZERTY unshifted top-row digits `&`/`é`/`-`, Numpad operators, ISO `IntlBackslash`, and non-Latin layouts).
pub fn vk_for_with_unmodified(logical: Option<char>, unmodified: Option<char>, code_name: &str) -> Option<u16> {
    // A numpad digit is VK_NUMPAD0..9 (0x60..0x69), not the digit row's code of its character,
    // as the classic phrase keys (Numpad 0..7) need; d2r-client `wire::phrase_keys` notes.
    if code_name.starts_with("Numpad") && code_name.len() == 7 {
        if let Some(vk) = vk_of_code_name(code_name) {
            return Some(vk);
        }
    }
    logical
        .and_then(vk_of_char)
        .or_else(|| unmodified.and_then(vk_of_char))
        .or_else(|| vk_of_code_name(code_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(records: &[(u32, u16, u32)]) -> Vec<u8> {
        let mut b = 0x25u16.to_le_bytes().to_vec();
        for &(c, k, s) in records {
            b.extend(c.to_le_bytes());
            b.extend(k.to_le_bytes());
            b.extend(s.to_le_bytes());
        }
        b
    }

    #[test]
    fn ids_round_trip_and_match_the_measured_table() {
        for c in GameCommand::all() {
            assert_eq!(GameCommand::from_id(c.id().unwrap()), Some(c));
        }
        assert_eq!(GameCommand::Skill(1).id(), Some(14));
        assert_eq!(GameCommand::Skill(8).id(), Some(21));
        assert_eq!(GameCommand::Skill(9).id(), Some(46));
        assert_eq!(GameCommand::Skill(16).id(), Some(53));
        assert_eq!(GameCommand::Belt(4).id(), Some(26));
        assert_eq!(GameCommand::QuestLog.id(), Some(4));
        assert_eq!((GameCommand::Skill(1).hotkey_slot(), GameCommand::Skill(16).hotkey_slot(), GameCommand::QuestLog.hotkey_slot()), (Some(0), Some(15), None));
        assert_eq!((GameCommand::from_hotkey_slot(15), GameCommand::from_hotkey_slot(16)), (Some(GameCommand::Skill(16)), None));
        assert_eq!(GameCommand::Skill(17).id(), None);
        assert_eq!(GameCommand::all().len(), 32, "12 named + Skill 1-16 + Belt 1-4");
        assert_eq!((GameCommand::ClearScreen.id(), GameCommand::from_id(38)), (Some(38), Some(GameCommand::ClearScreen)));
        // every Cfg name of a game command is a row of the game's Controls page
        for c in GameCommand::all() {
            assert!(super::super::GAME_COMMANDS.contains(&c.game_name().as_str()), "{c:?}");
        }
    }

    #[test]
    fn defaults_are_the_original_keys() {
        let g = GameKeys::defaults();
        let k = |vk: u16| Some(Input::Key(vk));
        assert_eq!(g.inputs(GameCommand::Character), [k(b'A' as u16), k(b'C' as u16)]);
        assert_eq!(g.inputs(GameCommand::Inventory), [k(b'I' as u16), k(b'B' as u16)]);
        assert_eq!(g.inputs(GameCommand::QuestLog), [k(b'Q' as u16), None]);
        assert_eq!(g.inputs(GameCommand::ClearScreen), [k(0x20), None]);
        assert_eq!(g.inputs(GameCommand::SkillTree), [k(b'T' as u16), None]);
        assert_eq!(g.inputs(GameCommand::SkillPick), [k(b'S' as u16), None]);
        assert_eq!(g.inputs(GameCommand::Skill(1)), [k(0x70), None]);
        assert_eq!(g.inputs(GameCommand::Skill(9)), [None, None]);
        assert_eq!(g.inputs(GameCommand::BeltShow), [k(0xC0), None]);
        assert_eq!(g.inputs(GameCommand::Belt(1)), [k(b'1' as u16), None]);
        assert_eq!(g.inputs(GameCommand::SkillNext), [Some(Input::WheelDown), None]);
    }

    #[test]
    fn offline_panel_keys_use_original_defaults_and_respect_saved_slots() {
        let key = |vk| Some(Input::Key(u16::from(vk)));
        let mut keys = GameKeys::defaults();
        // The presenter reads Party and Mercenary by id. Include the other gameplay panels in the same fixture.
        let defaults = [
            (0, [key(b'A'), key(b'C')]),
            (1, [key(b'I'), key(b'B')]),
            (2, [key(b'P'), None]),
            (4, [key(b'Q'), None]),
            (12, [key(b'T'), None]),
            (13, [key(b'S'), None]),
            (22, [key(0xC0), None]),
            (38, [key(b' '), None]),
            (54, [key(b'O'), None]),
        ];
        for (command, expected) in defaults {
            assert_eq!(keys.by_id(command), expected, "command {command}");
        }

        let saved = file(&[(2, UNBOUND, 1), (2, u16::from(b'Y'), 0), (54, u16::from(b'M'), 1)]);
        keys.apply_key_file(&parse_key_file(&saved).unwrap());
        assert_eq!(keys.by_id(2), [None, key(b'Y')]);
        assert_eq!(keys.by_id(54), [key(b'M'), None]);
        for (command, expected) in defaults.into_iter().filter(|(id, _)| *id != 2 && *id != 54) {
            assert_eq!(keys.by_id(command), expected, "command {command}");
        }

        keys.apply_key_file(&parse_key_file(&file(&[(54, UNBOUND, 1)])).unwrap());
        assert_eq!(keys.by_id(54), [None, None]);
    }

    #[test]
    fn key_file_records_replace_the_defaults() {
        assert!(parse_key_file(&[0x25]).is_err());
        assert!(parse_key_file(&[0x25, 0, 1]).is_err());
        // Character: slot 1 = B, slot 0 unbound; Skill 1 = W; Skill Pick unbound; an unnamed id is kept by id
        let f = parse_key_file(&file(&[(0, 0x42, 1), (0, UNBOUND, 0), (14, 0x57, 1), (13, UNBOUND, 1), (56, 0x1B, 1), (23, 0x103, 7)])).unwrap();
        assert_eq!((f.header, f.records.len()), (0x25, 6));
        let mut g = GameKeys::defaults();
        g.apply_key_file(&f);
        assert_eq!(g.inputs(GameCommand::Character), [Some(Input::Key(0x42)), None]);
        assert_eq!(g.inputs(GameCommand::Skill(1)), [Some(Input::Key(0x57)), None]);
        assert_eq!(g.inputs(GameCommand::SkillPick), [None, None]);
        assert_eq!(g.by_id(56), [Some(Input::Key(0x1B)), None]);
        assert_eq!(g.inputs(GameCommand::Belt(1)), [Some(Input::Key(0x31)), None], "slot 7 ignored");
        assert_eq!(input_of_code(0x103), Some(Input::WheelUp));
        assert_eq!(input_of_code(0x100), Some(Input::Mouse(3)));
        assert_eq!(input_of_code(0x200), None);
    }

    #[test]
    fn only_changed_controls_rows_override() {
        let mut b = Bindings::default();
        let mut g = GameKeys::defaults();
        g.apply_overrides(&b);
        assert_eq!(g, GameKeys::defaults(), "the viewer's digit skill keys do not take the belt keys");
        let skill1 = COMMANDS.iter().position(|c| c.game_name == Some("CfgSkill1")).unwrap();
        b.slots[skill1] = [Some(Input::Key(0x51)), None];
        g.apply_overrides(&b);
        assert_eq!(g.inputs(GameCommand::Skill(1)), [Some(Input::Key(0x51)), None]);
        assert_eq!(g.inputs(GameCommand::Skill(2)), GameKeys::defaults().inputs(GameCommand::Skill(2)));
    }

    #[test]
    fn lookup_labels_and_bind_range() {
        let g = GameKeys::defaults();
        let among = [GameCommand::Inventory, GameCommand::Character, GameCommand::QuestLog, GameCommand::SkillTree, GameCommand::Belt(1), GameCommand::BeltShow];
        assert_eq!(g.command_of(Input::Key(0x42), &among), Some(GameCommand::Inventory));
        assert_eq!(g.command_of(Input::Key(0x43), &among), Some(GameCommand::Character));
        assert_eq!(g.command_of(Input::Key(0x31), &among), Some(GameCommand::Belt(1)));
        assert_eq!(g.command_of(Input::Key(0x5A), &among), None);
        assert_eq!(g.command_of(Input::Key(0x51), &among), Some(GameCommand::QuestLog));
        let strings = |k: &str| (k == "KeyF1").then(|| "F1".to_string());
        assert_eq!(g.label(GameCommand::QuestLog, &strings).as_deref(), Some("Q"));
        assert_eq!(g.label(GameCommand::Belt(2), &strings).as_deref(), Some("2"));
        assert_eq!(g.label(GameCommand::Skill(9), &strings), None);
        assert_eq!(g.skill_bind_range(&strings), Some(("F1".into(), "F8".into())));
    }

    #[test]
    fn skill_bind_range_includes_slots_bound_only_on_key2() {
        let strings = |_: &str| None;
        let mut g = GameKeys::defaults();
        g.set_inputs(GameCommand::Skill(1), [None, Some(Input::Key(0x51))]);
        g.set_inputs(GameCommand::Skill(9), [None, Some(Input::Key(0x5A))]);
        assert_eq!(g.skill_bind_range(&strings), Some(("Q".into(), "Z".into())));

        for n in 1..=16u8 {
            g.set_inputs(GameCommand::Skill(n), [None, None]);
        }
        assert_eq!(g.skill_bind_range(&strings), None);
        g.set_inputs(GameCommand::Skill(12), [None, Some(Input::Key(0x74))]);
        assert_eq!(g.skill_bind_range(&strings), Some(("F5".into(), "F5".into())));
    }

    #[test]
    fn window_keys_map_to_virtual_key_codes() {
        assert_eq!(vk_for(Some('c'), "KeyC"), Some(0x43));
        assert_eq!(vk_for(Some('!'), "Digit1"), Some(0x31), "Shift + 1 stays belt key 1");
        assert_eq!(vk_for(None, "Backquote"), Some(0xC0));
        assert_eq!(vk_for(None, "F8"), Some(0x77));
        assert_eq!(vk_for(None, "ShiftRight"), Some(0x10));
        assert_eq!(vk_for(None, "Numpad3"), Some(0x63));
        assert_eq!(vk_for(Some('3'), "Numpad3"), Some(0x63), "clientwire HOOK: a numpad digit is not the digit row");
        assert_eq!(vk_for(None, "KeyCC"), None);
        assert_eq!(vk_for(None, "Fn"), None);
    }

    #[test]
    fn international_qwertz_azerty_dead_keys_altgr_and_numpad_resolve_consistently() {
        // German QWERTZ: logical Y/Z follow layout letters, even when AltGr/Ctrl alters logical output.
        assert_eq!(vk_for_with_unmodified(Some('y'), Some('y'), "KeyZ"), Some(0x59));
        assert_eq!(vk_for_with_unmodified(Some('z'), Some('z'), "KeyY"), Some(0x5A));
        assert_eq!(vk_for_with_unmodified(Some('«'), Some('y'), "KeyZ"), Some(0x59));
        // German QWERTZ dead keys (^/° on Backquote, ´/` on Equal) and umlauts/ß/ISO < fall back to physical VK.
        assert_eq!(vk_for_with_unmodified(None, None, "Backquote"), Some(0xC0));
        assert_eq!(vk_for_with_unmodified(None, None, "Equal"), Some(0xBB));
        assert_eq!(vk_for_with_unmodified(Some('ü'), Some('ü'), "BracketLeft"), Some(0xDB));
        assert_eq!(vk_for_with_unmodified(Some('ö'), Some('ö'), "Semicolon"), Some(0xBA));
        assert_eq!(vk_for_with_unmodified(Some('ä'), Some('ä'), "Quote"), Some(0xDE));
        assert_eq!(vk_for_with_unmodified(Some('ß'), Some('ß'), "Minus"), Some(0xBD));
        assert_eq!(vk_for_with_unmodified(Some('<'), Some('<'), "IntlBackslash"), Some(0xE2));
        assert_eq!(vk_for_with_unmodified(None, None, "AltRight"), Some(0x12));
        // French AZERTY: layout letters A/Q/Z/W follow logical; unshifted top-row digits (&, é, -, ...) stay Digit1..6.
        assert_eq!(vk_for_with_unmodified(Some('a'), Some('a'), "KeyQ"), Some(0x41));
        assert_eq!(vk_for_with_unmodified(Some('q'), Some('q'), "KeyA"), Some(0x51));
        assert_eq!(vk_for_with_unmodified(Some('&'), Some('&'), "Digit1"), Some(0x31));
        assert_eq!(vk_for_with_unmodified(Some('é'), Some('é'), "Digit2"), Some(0x32));
        assert_eq!(vk_for_with_unmodified(Some('-'), Some('-'), "Digit6"), Some(0x36));
        assert_eq!(vk_for_with_unmodified(Some('6'), Some('-'), "Digit6"), Some(0x36));
        assert_eq!(vk_for_with_unmodified(Some('²'), Some('²'), "Backquote"), Some(0xC0));
        // Numpad digits & operators stay distinct from digit row / OEM minus / OEM plus regardless of NumLock.
        assert_eq!(vk_for_with_unmodified(Some('0'), Some('0'), "Numpad0"), Some(0x60));
        assert_eq!(vk_for_with_unmodified(None, None, "Numpad0"), Some(0x60));
        assert_eq!(vk_for_with_unmodified(Some('+'), Some('+'), "NumpadAdd"), Some(0x6B));
        assert_eq!(vk_for_with_unmodified(Some('-'), Some('-'), "NumpadSubtract"), Some(0x6D));
        assert_eq!(vk_for_with_unmodified(Some('*'), Some('*'), "NumpadMultiply"), Some(0x6A));
        assert_eq!(vk_for_with_unmodified(Some('/'), Some('/'), "NumpadDivide"), Some(0x6F));
        assert_eq!(vk_for_with_unmodified(Some('.'), Some('.'), "NumpadDecimal"), Some(0x6E));
        assert_eq!(vk_for_with_unmodified(Some(','), Some(','), "NumpadComma"), Some(0x6C));
        assert_eq!(vk_for_with_unmodified(None, None, "F16"), Some(0x7F));
        // Non-Latin layout (e.g. Cyrillic) falls back cleanly to physical key positions.
        assert_eq!(vk_for_with_unmodified(Some('с'), Some('с'), "KeyC"), Some(0x43));
    }

    #[test]
    fn load_takes_the_character_file_then_custom() {
        let dir = std::env::temp_dir().join(format!("ui-game-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Settings.json"), br#"{ "Default Key Bindings": 2 }"#).unwrap();
        std::fs::write(dir.join("Custom.key"), file(&[(12, 0x4B, 1)])).unwrap();
        std::fs::write(dir.join("Hero.key"), file(&[(12, 0x4A, 1)])).unwrap();
        assert_eq!(GameKeys::load(&dir, Some("Hero")).inputs(GameCommand::SkillTree)[0], Some(Input::Key(0x4A)));
        assert_eq!(GameKeys::load(&dir, None).inputs(GameCommand::SkillTree)[0], Some(Input::Key(0x4B)));
        assert_eq!(GameKeys::load(&dir, Some("../Hero")).inputs(GameCommand::SkillTree)[0], Some(Input::Key(0x4B)), "no path in the name");
        std::fs::write(dir.join("Settings.json"), br#"{ "Default Key Bindings": 1 }"#).unwrap();
        let r = GameKeys::load(&dir, None);
        assert_eq!(r.inputs(GameCommand::SkillTree)[0], Some(Input::Key(0x54)));
        assert!(r.notes.iter().any(|n| n.contains("UNRESOLVED")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn game_keys_defaults_name_every_dispatched_id() {
        let k = |vk: u16| Some(Input::Key(vk));
        let d = GameKeys::defaults();
        assert_eq!(d.by_id(3), [k(0x4D), None]);
        for n in 0..=6u32 {
            assert_eq!(d.by_id(27 + n), [k(0x60 + n as u16), None], "CfgSay{n}");
        }
        assert_eq!(d.by_id(55), [k(0x67), None]);
        assert_eq!(d.by_id(34), [k(0x11), None]);
        assert_eq!(d.by_id(35), [k(0x52), None]);
        assert_eq!(d.by_id(36), [k(0x10), None]);
        assert_eq!(d.by_id(37), [k(0x12), Some(Input::Mouse(4))]);
        assert_eq!(d.by_id(59), [k(0x45), None]);
        for id in 63..=66 {
            assert_eq!(d.bound_id(id), Some([None, None]), "move {id} is named, so an unbind is not a missing record");
        }
        for (id, name) in KEY_FILE_ROWS {
            assert_eq!(key_file_id(name), Some(*id), "{name}");
            assert!(d.bound_id(*id).is_some(), "{name} has a default record");
        }
        for c in GameCommand::all() {
            assert_eq!(key_file_id(&c.game_name()), c.id(), "{}", c.game_name());
        }
        assert_eq!(key_file_id("CfgHelp"), None);
        let mut ids: Vec<u32> = KEY_FILE_ROWS.iter().map(|(id, _)| *id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), KEY_FILE_ROWS.len(), "one row per id");
        // every Controls row with a game name that a host reads resolves to the id it is listed under
        for c in COMMANDS.iter().filter(|c| ["message_log", "run", "run_lock", "stand_still", "show_items", "force_move", "say0", "say7"].contains(&c.id)) {
            assert!(key_file_id(c.game_name.unwrap()).is_some(), "{}", c.id);
        }
    }

    #[test]
    fn yield_inputs_clears_across_slots_and_skips_the_kept_ids() {
        let mut keys = GameKeys::defaults();
        let (e, alt, mouse4) = (Input::Key(0x45), Input::Key(0x12), Input::Mouse(4));
        keys.set_by_id(60, [Some(Input::Key(0x70)), Some(e)]);
        let mut cleared = keys.yield_inputs(&[e, mouse4], &[37]);
        cleared.sort();
        assert_eq!(cleared, vec![(59, e), (60, e)], "37 keeps Mouse 4");
        assert_eq!(keys.by_id(59), [None, None]);
        assert_eq!(keys.by_id(60), [Some(Input::Key(0x70)), None]);
        assert_eq!(keys.by_id(37), [Some(alt), Some(mouse4)]);
        assert!(keys.yield_inputs(&[Input::Key(0x7F)], &[]).is_empty());
        let cleared = keys.yield_inputs(&[mouse4], &[]);
        assert_eq!(cleared, vec![(37, mouse4)]);
        assert_eq!(keys.by_id(37), [Some(alt), None], "slot positions are kept");
    }
}
