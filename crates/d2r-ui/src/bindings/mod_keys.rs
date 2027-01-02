//! Key bindings of mods' commands.
//!
//! A mod that is switched on offers commands with a default key. The Controls page lists them below the game's, and
//! the player's keys are stored in a document of their own ([`DOC`]), so the game's bindings never change because of
//! a mod.
//!
//! One rule settles every conflict: **switching a mod on never takes a key away from something that works. Only the
//! player moves keys.**
//! - A default key that the game uses waits. So does one that another mod's command already has.
//! - A waiting key is not lost. It works as soon as the other command gives the key up or its mod is switched off.
//! - A mod that is switched off frees its keys and goes to the back of the queue. Its entries stay in the document, so
//!   the player's keys return with it unless another command uses them by then.
//! - A key that the player sets on the Controls page works at once, whoever had it. A game command under it returns
//!   when the mod is switched off, or when the player gives that key to a game command again.
//! - The right mouse button belongs to the game's world and panels. Only a command for the item under the cursor
//!   ([`ModCommand::on_item`]) can have it, and a press beside an item stays with the game.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

use d2r_options::Shared;
use serde_json::{json, Map, Value};

use super::{Input, NameKey};

/// The document of the mods' keys in the options storage.
pub const DOC: &str = "keybindings-mods.json";
const BROKEN_DOC: &str = "keybindings-mods.broken.json";

/// A key or an extra mouse button with its modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Combo {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// [`Input::Key`], or [`Input::Mouse`] from 2 on.
    input: Input,
}

const NAMED: [(u16, &str); 30] = [
    (0x08, "Backspace"), (0x09, "Tab"), (0x0D, "Enter"), (0x20, "Space"), (0x21, "PageUp"), (0x22, "PageDown"),
    (0x23, "End"), (0x24, "Home"), (0x25, "Left"), (0x26, "Up"), (0x27, "Right"), (0x28, "Down"), (0x2D, "Insert"),
    (0x2E, "Delete"), (0x6A, "Num*"), (0x6B, "Num+"), (0x6D, "Num-"), (0x6E, "Num."), (0x6F, "Num/"), (0xBA, ";"),
    (0xBB, "="), (0xBC, ","), (0xBD, "-"), (0xBE, "."), (0xBF, "/"), (0xC0, "`"), (0xDB, "["), (0xDC, "\\"), (0xDD, "]"),
    (0xDE, "'"),
];

fn input_text(input: Input) -> String {
    match input {
        Input::Mouse(b) => format!("Mouse{b}"),
        Input::Key(vk @ (0x30..=0x39 | 0x41..=0x5A)) => char::from(vk as u8).to_string(),
        Input::Key(vk @ 0x60..=0x69) => format!("Num{}", vk - 0x60),
        Input::Key(vk @ 0x70..=0x87) => format!("F{}", vk - 0x6F),
        Input::Key(vk) => NAMED.iter().find(|n| n.0 == vk).map_or_else(|| format!("Key{vk}"), |n| n.1.to_string()),
        other => other.token(),
    }
}

/// Shift, Ctrl, Alt and the Windows keys only modify another key.
pub fn is_modifier(vk: u16) -> bool {
    matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

impl Combo {
    /// `None` for inputs a mod cannot have: modifiers alone, Escape, the left mouse button, the wheel, and the
    /// combinations of the window itself. The right mouse button is only for some commands ([`Combo::fits`]).
    pub fn new(ctrl: bool, shift: bool, alt: bool, input: Input) -> Option<Self> {
        let fits = match input {
            Input::Key(vk) => (1..=0xFE).contains(&vk) && vk != 0x1B && !is_modifier(vk) && !(alt && !ctrl && matches!(vk, 0x09 | 0x0D | 0x20 | 0x73)),
            Input::Mouse(b) => (2..=5).contains(&b),
            _ => false,
        };
        fits.then_some(Self { ctrl, shift, alt, input })
    }

    pub fn input(self) -> Input {
        self.input
    }

    /// Whether a command can have it, which needs an item under the cursor or not.
    pub fn fits(self, on_item: bool) -> bool {
        on_item || self.input != Input::Mouse(2)
    }

    fn modifiers(self) -> usize {
        [self.ctrl, self.shift, self.alt].into_iter().filter(|m| *m).count()
    }

    /// The text of documents and manifests, such as `Ctrl+Shift+E` or `Mouse4`.
    pub fn text(self) -> String {
        let mut out = String::new();
        for (on, name) in [(self.ctrl, "Ctrl+"), (self.shift, "Shift+"), (self.alt, "Alt+")] {
            if on {
                out += name;
            }
        }
        out + &input_text(self.input)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (mut ctrl, mut shift, mut alt) = (false, false, false);
        let mut rest = text.trim();
        // The key itself can be a plus sign, so only known modifiers are cut off.
        while let Some((head, tail)) = rest.split_once('+').filter(|(h, t)| !h.is_empty() && !t.is_empty()) {
            match head.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "shift" => shift = true,
                "alt" => alt = true,
                _ => break,
            }
            rest = tail.trim();
        }
        let inputs = (1..=0xFE).map(Input::Key).chain((2..=5).map(Input::Mouse));
        let input = inputs.into_iter().find(|i| input_text(*i).eq_ignore_ascii_case(rest))?;
        Self::new(ctrl, shift, alt, input)
    }

    /// The name in the player's language.
    pub fn label(self, strings: &dyn Fn(&str) -> Option<String>) -> String {
        let mut out = String::new();
        for (on, key, short) in [(self.ctrl, "KeyControl", "Ctrl"), (self.shift, "KeyShift", "Shift"), (self.alt, "KeyMenu", "Alt")] {
            if on {
                out += &strings(key).unwrap_or_else(|| short.to_string());
                out.push('+');
            }
        }
        // Mouse names already hold a space, all others are one word.
        out + &match self.input.name_key() {
            NameKey::Lit(_) => input_text(self.input),
            name => name.resolve(strings),
        }
    }

    /// The same input as a game binding, when the game can have it.
    pub fn as_game(self) -> Option<Input> {
        match (self.ctrl || self.alt, self.shift, self.input) {
            (false, false, input) => Some(input),
            (false, true, Input::Key(vk)) => Some(Input::ShiftKey(vk)),
            _ => None,
        }
    }

    /// Whether the game would react to this input if it is bound to `game`. Shift, Ctrl and Alt are held in play to
    /// stand still, run and show items, so a key with one of them still means the game's command. Two of them do not.
    pub fn clashes(self, game: Input) -> bool {
        match game {
            Input::ShiftKey(vk) => self.shift && self.modifiers() == 1 && self.input == Input::Key(vk),
            _ => self.modifiers() < 2 && self.input == game,
        }
    }
}

/// A command that a mod offers while it is switched on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModCommand {
    /// The mod's id. With `id` it names the command in the document.
    pub mod_id: String,
    /// The mod's name, the heading of its rows.
    pub mod_name: String,
    pub id: String,
    pub title: String,
    pub help: String,
    pub default: Option<Combo>,
    /// It works on the item under the cursor. Beside an item its key does what it does without the mod.
    pub on_item: bool,
}

impl ModCommand {
    fn key(&self) -> String {
        format!("{}/{}", self.mod_id, self.id)
    }
}

/// The commands, and for each the revision since which it is on offer without a break.
#[derive(Default)]
struct Active {
    commands: Arc<Vec<ModCommand>>,
    since: Vec<u64>,
}

impl Active {
    fn since(&self, command: &ModCommand) -> Option<u64> {
        Some(self.since[self.commands.iter().position(|c| c == command)?])
    }

    /// The same mods with other commands in between are not the same offer. Returns whether something changed.
    fn replace(&mut self, commands: Vec<ModCommand>, revision: u64) -> bool {
        if *self.commands == commands {
            return false;
        }
        let since = commands.iter().map(|c| self.since(c).unwrap_or(revision)).collect();
        *self = Self { commands: Arc::new(commands), since };
        true
    }
}

static ACTIVE: LazyLock<RwLock<Active>> = LazyLock::new(RwLock::default);
static REVISION: AtomicU64 = AtomicU64::new(0);

/// The commands of all mods that are switched on, in load order.
pub fn active() -> (u64, Arc<Vec<ModCommand>>) {
    let active = ACTIVE.read().unwrap_or_else(|e| e.into_inner());
    (REVISION.load(Ordering::Acquire), active.commands.clone())
}

pub fn revision() -> u64 {
    REVISION.load(Ordering::Acquire)
}

/// Call this when mods were switched on or off: places them in the queue for keys and tells every window.
/// Do not call it with an empty list because the mods end for a moment, or all of them lose their place: that is what
/// [`suspend`] is for.
pub fn install(store: &Shared, commands: Vec<ModCommand>) -> Result<(), String> {
    let saved = store.write().map_err(|_| "options store unavailable".to_string()).and_then(|mut s| queue(&mut s, &commands));
    offer(commands);
    saved
}

fn offer(commands: Vec<ModCommand>) {
    let mut active = ACTIVE.write().unwrap_or_else(|e| e.into_inner());
    if active.replace(commands, REVISION.load(Ordering::Acquire) + 1) {
        REVISION.fetch_add(1, Ordering::AcqRel);
    }
}

/// No command works until the next [`install`]. Their places in the queue for keys stay.
pub fn suspend() {
    offer(Vec::new());
}

/// Since which revision a command is on offer without a break. None while it is not. A key that was pressed before
/// belongs to an earlier life of its mod.
pub fn since(command: &ModCommand) -> Option<u64> {
    ACTIVE.read().unwrap_or_else(|e| e.into_inner()).since(command)
}

fn queue(s: &mut d2r_options::Store, commands: &[ModCommand]) -> Result<(), String> {
    let text = s.held_doc(DOC)?;
    let mut keys = match text.as_deref().map(ModKeys::from_text) {
        None => ModKeys::default(),
        Some(Ok(keys)) => keys,
        Some(Err(_)) => {
            // The next write would replace what the player may still want to repair.
            s.write_doc(BROKEN_DOC, text.as_deref().unwrap_or(""))?;
            ModKeys::default()
        }
    };
    if keys.settle(commands) { s.write_doc(DOC, &keys.to_text()) } else { Ok(()) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Choice {
    /// The mod's own default.
    #[default]
    Default,
    /// The player took the key away.
    None,
    Key(Combo),
}

/// One of the two keys of a command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Wish {
    choice: Choice,
    /// The place in the queue for a key, the lowest first. None while the mod is off.
    rank: Option<i64>,
    /// The player gave it this key although the game uses it.
    over_game: bool,
}

/// Who has a key that a command waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holder {
    /// The game's command with this input.
    Game(Input),
    /// The index of the mod command.
    Mod(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slot {
    pub key: Option<Combo>,
    /// None: the key works.
    pub waits_for: Option<Holder>,
    /// The game's input that does nothing because this key has it.
    pub covers: Option<Input>,
    /// The game has a command of its own for this key with Shift.
    pub game_has_shift: bool,
}

impl Slot {
    pub fn works(&self) -> bool {
        self.key.is_some() && self.waits_for.is_none()
    }
}

/// The keys of mods' commands, also of mods that are off now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModKeys {
    wishes: BTreeMap<String, [Wish; 2]>,
}

impl ModKeys {
    /// Puts new commands at the end of the queue and takes those out whose mod is off. True when something changed.
    pub fn settle(&mut self, commands: &[ModCommand]) -> bool {
        let before = self.clone();
        let active: Vec<String> = commands.iter().map(ModCommand::key).collect();
        for (key, pair) in &mut self.wishes {
            if !active.contains(key) {
                pair.iter_mut().for_each(|w| w.rank = None);
            }
        }
        // Each active command can add at most two slots, including commands new to the document.
        let mut last = self.ranks().max().unwrap_or(-1);
        if last.checked_add(2 * active.len() as i64).is_none() {
            self.compact_ranks();
            last = self.ranks().max().unwrap_or(-1);
        }
        for key in active {
            for wish in self.wishes.entry(key).or_default() {
                if wish.rank.is_none() {
                    last += 1;
                    wish.rank = Some(last);
                }
            }
        }
        *self != before
    }

    fn ranks(&self) -> impl Iterator<Item = i64> + '_ {
        self.wishes.values().flatten().filter_map(|w| w.rank)
    }

    /// Make room at either end without breaking ties resolved by command and slot order.
    fn compact_ranks(&mut self) {
        let mut ranks: Vec<_> = self.ranks().collect();
        ranks.sort_unstable();
        ranks.dedup();
        for rank in self.wishes.values_mut().flatten().filter_map(|wish| wish.rank.as_mut()) {
            *rank = ranks.binary_search(rank).unwrap() as i64;
        }
    }

    fn wish(&self, command: &ModCommand, slot: usize) -> Wish {
        self.wishes.get(&command.key()).map_or_else(Wish::default, |pair| pair[slot.min(1)])
    }

    fn wanted(&self, command: &ModCommand, slot: usize) -> Option<Combo> {
        let combo = match self.wish(command, slot).choice {
            Choice::Key(combo) => Some(combo),
            Choice::None => None,
            Choice::Default => command.default.filter(|_| slot == 0),
        };
        combo.filter(|c| c.fits(command.on_item))
    }

    /// What every key of every command does now. `game` has all inputs that the game itself uses.
    pub fn resolve(&self, commands: &[ModCommand], game: &[Input]) -> Vec<[Slot; 2]> {
        let mut out = vec![[Slot::default(); 2]; commands.len()];
        let mut queue: Vec<(i64, usize, usize, Combo, bool)> = Vec::new();
        for (i, command) in commands.iter().enumerate() {
            for slot in 0..2 {
                let wish = self.wish(command, slot);
                if let Some(combo) = self.wanted(command, slot) {
                    queue.push((wish.rank.unwrap_or(i64::MAX), i, slot, combo, wish.over_game));
                }
            }
        }
        queue.sort_by_key(|q| (q.0, q.1, q.2));
        let mut held: Vec<(Combo, usize)> = Vec::new();
        for (_, i, slot, combo, over_game) in queue {
            let mod_holder = held.iter().find(|h| h.0 == combo).map(|h| Holder::Mod(h.1));
            let game_holder = game.iter().copied().find(|g| !over_game && combo.fits(false) && combo.clashes(*g)).map(Holder::Game);
            let waits_for = mod_holder.or(game_holder);
            if waits_for.is_none() {
                held.push((combo, i));
            }
            let covers = combo.as_game().filter(|g| waits_for.is_none() && combo.fits(false) && game.contains(g));
            let game_has_shift = matches!(combo.input, Input::Key(vk) if combo.modifiers() == 0 && game.contains(&Input::ShiftKey(vk)));
            out[i][slot] = Slot { key: Some(combo), waits_for, covers, game_has_shift };
        }
        out
    }

    /// The player gives a command a key. It works at once.
    pub fn assign(&mut self, commands: &[ModCommand], command: usize, slot: usize, combo: Combo, game: &[Input]) {
        let Some(c) = commands.get(command) else { return };
        let slot = slot.min(1);
        let double = self.wanted(c, 1 - slot) == Some(combo);
        let first = self.ranks().min();
        let rank = match first {
            Some(i64::MIN) => {
                self.compact_ranks();
                -1
            }
            Some(first) => first - 1,
            None => 0,
        };
        let pair = self.wishes.entry(c.key()).or_default();
        pair[slot] = Wish { choice: Choice::Key(combo), rank: Some(rank), over_game: game.iter().any(|g| combo.clashes(*g)) };
        if double {
            pair[1 - slot] = Wish { choice: Choice::None, over_game: false, ..pair[1 - slot] };
        }
    }

    /// The player takes a key away from a command.
    pub fn clear(&mut self, commands: &[ModCommand], command: usize, slot: usize) {
        if let Some(c) = commands.get(command) {
            let wish = &mut self.wishes.entry(c.key()).or_default()[slot.min(1)];
            *wish = Wish { choice: Choice::None, over_game: false, ..*wish };
        }
    }

    /// The player gave `input` to a command of the game: no mod keeps it, not even one that is off now.
    pub fn given_to_game(&mut self, input: Input) {
        for wish in self.wishes.values_mut().flatten() {
            if matches!(wish.choice, Choice::Key(c) if c.as_game() == Some(input)) {
                wish.over_game = false;
            }
        }
    }

    /// The defaults of these commands. Mods that are off keep their keys, but no longer before the game's.
    pub fn reset(&mut self, commands: &[ModCommand]) {
        for command in commands {
            self.wishes.remove(&command.key());
        }
        self.wishes.values_mut().flatten().for_each(|w| w.over_game = false);
        self.settle(commands);
    }

    /// The error is that of an unreadable document. Unknown values in a readable one are defaults.
    pub fn from_text(text: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("{DOC}: {e}"))?;
        let mut out = Self::default();
        for (key, pair) in v.get("keys").and_then(Value::as_object).into_iter().flatten() {
            let wish = |i: usize| {
                let v = &pair[i];
                let choice = match v.get("key") {
                    Some(Value::Null) => Choice::None,
                    Some(Value::String(t)) => Combo::parse(t).map_or(Choice::Default, Choice::Key),
                    _ => Choice::Default,
                };
                let over_game = matches!(choice, Choice::Key(_)) && v["over_game"].as_bool() == Some(true);
                Wish { choice, rank: v["rank"].as_i64(), over_game }
            };
            out.wishes.insert(key.clone(), [wish(0), wish(1)]);
        }
        Ok(out)
    }

    pub fn to_text(&self) -> String {
        let keys: Map<String, Value> = self.wishes.iter().map(|(key, pair)| {
            let wish = |w: &Wish| {
                let mut v = Map::new();
                match w.choice {
                    Choice::Default => {}
                    Choice::None => drop(v.insert("key".into(), Value::Null)),
                    Choice::Key(c) => drop(v.insert("key".into(), c.text().into())),
                }
                if let Some(rank) = w.rank {
                    v.insert("rank".into(), rank.into());
                }
                if w.over_game {
                    v.insert("over_game".into(), true.into());
                }
                Value::Object(v)
            };
            (key.clone(), json!([wish(&pair[0]), wish(&pair[1])]))
        }).collect();
        serde_json::to_string_pretty(&json!({ "version": 1, "keys": keys })).unwrap_or_default() + "\n"
    }
}

/// The command that a pressed input means. Like the game's keys, one without modifiers also works while one of them
/// is held, unless that combination has a command of its own, of a mod or of the game.
pub fn pressed(slots: &[[Slot; 2]], combo: Combo) -> Option<usize> {
    let find = |fits: &dyn Fn(&Slot) -> bool| slots.iter().position(|pair| pair.iter().any(|s| s.works() && fits(s)));
    let plain = Combo { ctrl: false, shift: false, alt: false, ..combo };
    find(&|s| s.key == Some(combo))
        .or_else(|| (combo.modifiers() == 1).then(|| find(&|s| s.key == Some(plain) && !(combo.shift && s.game_has_shift)))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(text: &str) -> Combo {
        Combo::parse(text).unwrap()
    }

    fn command(mod_id: &str, id: &str, key: &str) -> ModCommand {
        ModCommand { mod_id: mod_id.into(), mod_name: mod_id.to_uppercase(), id: id.into(), title: id.into(), help: String::new(), default: Combo::parse(key), on_item: false }
    }

    /// The commands that work, as `mod:key`.
    fn working(keys: &ModKeys, commands: &[ModCommand], game: &[Input]) -> Vec<String> {
        let slots = keys.resolve(commands, game);
        commands.iter().zip(slots).flat_map(|(c, pair)| pair.into_iter().filter(Slot::works).map(|s| format!("{}:{}", c.mod_id, s.key.unwrap().text()))).collect()
    }

    fn settled(commands: &[ModCommand]) -> ModKeys {
        let mut keys = ModKeys::default();
        keys.settle(commands);
        keys
    }

    #[test]
    fn combinations_read_back_from_their_text() {
        for text in ["Ctrl+Shift+E", "F8", "Alt+Num+", "Shift+=", "Ctrl+;", "Key226", "Mouse4", "Ctrl+Mouse3", "Ctrl+Shift+Mouse2"] {
            assert_eq!(combo(text).text(), text);
        }
        assert_eq!(combo("control + shift + e"), combo("Ctrl+Shift+E"));
        for bad in ["", "Ctrl+", "Nothing", "Escape", "Key27", "Key16", "Mouse1", "Alt+F4", "Alt+Enter", "Key0"] {
            assert_eq!(Combo::parse(bad), None, "{bad}");
        }
        assert_eq!(combo("Ctrl+Shift+E").label(&|_| None), "Ctrl+Shift+E");
        assert_eq!(combo("Ctrl+F9").label(&|k| (k == "KeyControl").then(|| "Strg".into())), "Strg+F9");
    }

    #[test]
    fn one_held_modifier_still_means_the_games_key() {
        let skill = Input::Key(0x70);
        assert!(combo("F1").clashes(skill) && combo("Shift+F1").clashes(skill) && combo("Ctrl+F1").clashes(skill));
        assert!(!combo("Ctrl+Shift+F1").clashes(skill) && !combo("F2").clashes(skill));
        let chord = Input::ShiftKey(0x4D);
        assert!(combo("Shift+M").clashes(chord) && !combo("M").clashes(chord) && !combo("Ctrl+M").clashes(chord));
    }

    #[test]
    fn a_new_mod_does_not_take_a_key_that_works() {
        let (old, new) = (command("old", "a", "F9"), command("new", "b", "F9"));
        let mut keys = settled(std::slice::from_ref(&old));
        // The order of the list does not matter, only who was there first.
        let both = [new.clone(), old.clone()];
        keys.settle(&both);
        assert_eq!(working(&keys, &both, &[]), ["old:F9"]);
        assert_eq!(keys.resolve(&both, &[])[0][0].waits_for, Some(Holder::Mod(1)));
        // The old mod goes: the waiting key works without any action of the player.
        keys.settle(std::slice::from_ref(&new));
        assert_eq!(working(&keys, std::slice::from_ref(&new), &[]), ["new:F9"]);
        // It returns and has to wait now.
        keys.settle(&both);
        assert_eq!(working(&keys, &both, &[]), ["new:F9"]);
    }

    #[test]
    fn the_players_keys_outlive_a_mod_that_is_switched_off() {
        let (old, new) = (command("old", "a", "F9"), command("new", "b", "F10"));
        let mut keys = settled(std::slice::from_ref(&old));
        keys.assign(std::slice::from_ref(&old), 0, 1, combo("F10"), &[]);
        keys.settle(std::slice::from_ref(&new));
        assert_eq!(working(&keys, std::slice::from_ref(&new), &[]), ["new:F10"]);
        let both = [old, new];
        keys.settle(&both);
        assert_eq!(working(&keys, &both, &[]), ["old:F9", "new:F10"]);
        assert_eq!(keys.resolve(&both, &[])[0][1], Slot { key: Some(combo("F10")), waits_for: Some(Holder::Mod(1)), ..Default::default() });
        // The player decides, and the other one waits.
        keys.assign(&both, 0, 1, combo("F10"), &[]);
        assert_eq!(working(&keys, &both, &[]), ["old:F9", "old:F10"]);
        keys.clear(&both, 0, 1);
        assert_eq!(working(&keys, &both, &[]), ["old:F9", "new:F10"]);
    }

    #[test]
    fn the_game_comes_before_defaults_and_the_player_before_the_game() {
        let list = [command("m", "a", "A"), command("m", "b", "Ctrl+Shift+A")];
        let (game, a) = ([Input::Key(0x41)], Input::Key(0x41));
        let mut keys = settled(&list);
        assert_eq!(working(&keys, &list, &game), ["m:Ctrl+Shift+A"]);
        assert_eq!(keys.resolve(&list, &game)[0][0].waits_for, Some(Holder::Game(a)));
        assert_eq!(working(&keys, &list, &[]), ["m:A", "m:Ctrl+Shift+A"], "the game gave the key up");
        keys.assign(&list, 0, 0, combo("A"), &game);
        assert_eq!(keys.resolve(&list, &game)[0][0], Slot { key: Some(combo("A")), covers: Some(a), ..Default::default() });
        // The player changes their mind on the game's row, while the mod is off.
        keys.settle(&[]);
        keys.given_to_game(a);
        keys.settle(&list);
        assert_eq!(working(&keys, &list, &game), ["m:Ctrl+Shift+A"]);
    }

    #[test]
    fn one_command_has_no_key_twice() {
        let list = [command("m", "a", "F9")];
        let mut keys = settled(&list);
        keys.assign(&list, 0, 1, combo("F9"), &[]);
        assert_eq!(working(&keys, &list, &[]), ["m:F9"]);
        assert_eq!(keys.resolve(&list, &[])[0][0], Slot::default());
        keys.reset(&list);
        assert_eq!(keys, settled(&list));
    }

    #[test]
    fn the_document_keeps_everything_and_survives_nonsense() {
        let list = [command("m", "a", "F9"), command("n.x", "b", "")];
        let mut keys = settled(&list);
        keys.assign(&list, 0, 1, combo("Mouse4"), &[Input::Mouse(4)]);
        keys.clear(&list, 0, 0);
        keys.settle(&list[1..]);
        assert_eq!(ModKeys::from_text(&keys.to_text()).unwrap(), keys);
        assert!(ModKeys::from_text("{ broken").is_err());
        let odd = ModKeys::from_text(r#"{"keys":{"m/a":[{"key":"Escape","rank":"x"}],"n.x/b":5}}"#).unwrap();
        assert_eq!(working(&odd, &list, &[]), ["m:F9"]);
    }

    #[test]
    fn only_a_valid_explicit_key_can_override_the_game() {
        let list = [command("m", "a", "M")];
        let game = Input::Key(0x4d);
        for value in [json!("Escape"), json!(42), json!(null), json!("M")] {
            let text = json!({"keys": {"m/a": [{"key": value, "over_game": true}]}}).to_string();
            let keys = ModKeys::from_text(&text).unwrap();
            let slot = keys.resolve(&list, &[game])[0][0];
            assert_eq!(keys.wish(&list[0], 0).over_game, value == "M");
            if value.is_null() {
                assert_eq!(slot, Slot::default());
            } else if value == "M" {
                assert_eq!(slot.covers, Some(game));
            } else {
                assert_eq!(slot.waits_for, Some(Holder::Game(game)));
            }
        }
        let keys = ModKeys::from_text(r#"{"keys":{"m/a":[{"over_game":true}]}}"#).unwrap();
        assert_eq!(keys.resolve(&list, &[game])[0][0].waits_for, Some(Holder::Game(game)));
    }

    #[test]
    fn settling_near_the_rank_limit_preserves_ties_and_appends_new_slots() {
        let list = [command("z", "a", "M"), command("a", "b", "M"), command("new", "c", "M")];
        for rank in [i64::MAX, i64::MAX - 1] {
            let text = json!({"keys": {"z/a": [{"rank": rank}], "a/b": [{"rank": rank}]}}).to_string();
            let mut keys = ModKeys::from_text(&text).unwrap();
            assert!(keys.settle(&list));
            assert_eq!(working(&keys, &list, &[]), ["z:M"]);
            assert_eq!(keys.wish(&list[0], 0).rank, keys.wish(&list[1], 0).rank);
            assert!(keys.wish(&list[2], 0).rank > keys.wish(&list[1], 1).rank);
            assert!(!keys.settle(&list));
            assert_eq!(ModKeys::from_text(&keys.to_text()).unwrap(), keys);
        }
    }

    #[test]
    fn assigning_before_the_minimum_rank_keeps_the_old_queue_in_order() {
        let list = [command("a", "a", "M"), command("z", "b", "M"), command("new", "c", "")];
        let text = json!({"keys": {"a/a": [{"rank": 0}], "z/b": [{"rank": i64::MIN}]}}).to_string();
        let mut keys = ModKeys::from_text(&text).unwrap();
        keys.assign(&list, 2, 0, combo("M"), &[]);
        assert_eq!(working(&keys, &list, &[]), ["new:M"]);
        assert_eq!(keys.wish(&list[2], 1).rank, None);
        keys.clear(&list, 2, 0);
        assert_eq!(working(&keys, &list, &[]), ["z:M"]);
    }

    #[test]
    fn switching_mods_writes_the_queue_and_keeps_an_unreadable_document() {
        let store = || d2r_options::Store::memory();
        let (old, new) = (command("old", "a", "F9"), command("new", "b", "F9"));
        let mut s = store();
        queue(&mut s, std::slice::from_ref(&old)).unwrap();
        let both = [new, old];
        queue(&mut s, &both).unwrap();
        let held = s.held_doc(DOC).unwrap().unwrap();
        assert_eq!(working(&ModKeys::from_text(&held).unwrap(), &both, &[]), ["old:F9"]);
        s.write_doc(DOC, "{ broken").unwrap();
        queue(&mut s, &both).unwrap();
        assert_eq!(s.held_doc(BROKEN_DOC).unwrap().as_deref(), Some("{ broken"));
    }

    #[test]
    fn a_plain_key_also_works_with_one_modifier_held() {
        let list = [command("m", "a", "F9"), command("m", "b", "Ctrl+F9")];
        let slots = settled(&list).resolve(&list, &[]);
        assert_eq!(["F9", "Ctrl+F9", "Shift+F9", "Ctrl+Shift+F9"].map(|k| pressed(&slots, combo(k))), [Some(0), Some(1), Some(0), None]);
    }

    #[test]
    fn the_right_button_is_only_for_commands_on_items() {
        let on_item = ModCommand { on_item: true, ..command("m", "edit", "Mouse2") };
        let list = [command("m", "a", "Mouse2"), on_item];
        let mut keys = settled(&list);
        // The game keeps the button beside items, so the two do not conflict.
        let slots = keys.resolve(&list, &[Input::Mouse(2)]);
        assert_eq!((slots[0][0], slots[1][0]), (Slot::default(), Slot { key: Some(combo("Mouse2")), ..Default::default() }));
        // One held modifier means the same, as for keys, until that combination has a command.
        assert_eq!(pressed(&slots, combo("Ctrl+Mouse2")), Some(1));
        keys.assign(&list, 1, 0, combo("Shift+Mouse2"), &[]);
        let slots = keys.resolve(&list, &[]);
        assert_eq!(["Mouse2", "Shift+Mouse2", "Ctrl+Mouse2"].map(|k| pressed(&slots, combo(k))), [None, Some(1), None]);
        assert_eq!(ModKeys::from_text(&keys.to_text()).unwrap(), keys);
        // The combination belongs to the command that has it, also when another one has the plain button.
        let list = [ModCommand { on_item: true, ..command("m", "edit", "Mouse2") }, ModCommand { on_item: true, ..command("n", "mark", "Shift+Mouse2") }];
        let slots = settled(&list).resolve(&list, &[]);
        assert_eq!(["Mouse2", "Shift+Mouse2", "Ctrl+Mouse2"].map(|k| pressed(&slots, combo(k))), [Some(0), Some(1), Some(0)]);
    }

    #[test]
    fn the_game_keeps_a_key_with_shift_that_it_has_itself() {
        let list = [command("m", "a", "G"), command("n", "b", "")];
        let mut keys = settled(&list);
        let game = [Input::ShiftKey(0x47)];
        let press = |keys: &ModKeys, game: &[Input]| ["G", "Shift+G", "Ctrl+G", "Alt+G"].map(|k| pressed(&keys.resolve(&list, game), combo(k)));
        assert_eq!(press(&keys, &game), [Some(0), None, Some(0), Some(0)]);
        assert_eq!(press(&keys, &[]), [Some(0); 4]);
        // Not when the player gave that combination to a mod.
        keys.assign(&list, 1, 0, combo("Shift+G"), &game);
        assert_eq!(press(&keys, &game), [Some(0), Some(1), Some(0), Some(0)]);
    }

    #[test]
    fn an_offer_with_a_break_is_a_new_one() {
        let (a, b) = (command("a", "x", "F9"), command("b", "x", "F10"));
        let mut active = Active::default();
        assert!(active.replace(vec![a.clone()], 1) && !active.replace(vec![a.clone()], 2));
        assert!(active.replace(vec![b.clone(), a.clone()], 2), "another mod is switched on");
        assert_eq!((active.since(&a), active.since(&b)), (Some(1), Some(2)));
        assert!(active.replace(Vec::new(), 3));
        assert_eq!(active.since(&a), None);
        active.replace(vec![a.clone()], 4);
        assert_eq!(active.since(&a), Some(4));
    }
}
