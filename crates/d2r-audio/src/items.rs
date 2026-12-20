//! items: item drop, placement, cursor and use sounds from the installed item tables (shared resolver; the
//! client owns the item model and calls [`item_cues`] / [`ItemCueGate`] with its confirmed item events).
//!
//! SOURCE (installed tables, static reading):
//! - `weapons.txt`, `armor.txt`, `misc.txt` (loaded in this order; the first row with the item `code` wins):
//!   `dropsound`, `dropsfxframe`, `usesound` name sounds.txt `Sound` rows; `useable` marks right-click use.
//! - `uniqueitems.txt` and `setitems.txt` carry the same three columns. In the 3.3 tables only Annihilus and
//!   Hellfire Torch (unique, `item_gem`) fill them; every set row leaves them empty.
//! - `sounds.txt`: `item_flippy` (the drop whoosh), `item_pickup` (to cursor) and the per-item rows. Potions use
//!   `item_potion` (`item\potionui.flac`) as drop / placement sound and `item_potion_drink` as use sound.
//!
//! Routes (STATIC):
//! - Drop to ground (item mode Dropping, and a new ground item that arrives with the fresh-drop flag): `item_flippy`
//!   on the item unit at once, then the drop sound on the item unit delayed by the drop frame
//!   ([`ItemSounds::drop_delay`]). An item that is already on the ground (join snapshot, or a ground update without
//!   the flag) is silent.
//! - Item to cursor: `item_pickup`, 2D (no unit).
//! - Item stored into a container by the server (0x9D PutInContainer): the drop sound, 2D, only for the local
//!   player's own item and only for page 1, the own trade grid. The client maps page 1 to inventory record 6
//!   "Trade Page 1", as the classic `UNITS_GetInventoryRecordId` does (D2MOO names the page `INVPAGE_EQUIP`, a
//!   legacy code reconstruction). Page 3 (cube) shows the Horadric Staff / Khalim's Will cube message instead.
//!   Every other page is silent, so a ground pickup stored straight into the inventory plays nothing on the server
//!   answer. The 0x9C PutInContainer action is ignored by the client.
//! - Server belt moves (0x9C PutInBelt / RemoveFromBelt, 0x9D SwapInBelt), equip and socket moves only set the
//!   item mode (no sound for those modes). The belt path refreshes the UI, which in the HD controller mode can play
//!   the cursor cue `cursor_movement_hd` (a UI sound, not an item sound; its conditions are not decoded).
//! - Inventory / equip / vendor / quick-move panel actions of the local player: the drop sound, 2D, when the panel
//!   handles the click (before the server answer). The quick move (D2R move request) plays sounds.txt row 3 when its
//!   local check fails. No belt panel placement site was identified (UNRESOLVED; belt placement stays silent).
//! - Use (inventory right-click, belt slot): the use sound, 2D, only for a useable item.
//! - Resolution: the base row's drop sound if set; a unique (quality 7) or set (quality 5) row with its own drop sound
//!   replaces it. The base use sound counts only when the base drop sound is set; a unique / set row with its own
//!   drop sound replaces the use sound with its own (possibly empty) use sound. The drop frame is 12 unless the row
//!   whose drop sound is used gives a non-zero frame.
//!
//! UNRESOLVED / HYPOTHESIS:
//! - The delay unit: the sound receiver's tick counter, 25 Hz like impact ([`DROP_TICK_HZ`], HYPOTHESIS);
//!   frame 12 is then 0.48 s.
//! - The fresh-drop flag (item flag bit 0x2000) meaning; the 180 written into
//!   the drop instance after the delayed drop sound starts; whether `useable` is the gate the client reads
//!   (HYPOTHESIS).
//! - Gold (static reading and installed tables; the routes below are not played by this module):
//!   - A gold pile landing uses the drop route like any item (misc.txt `gld`: `dropsound` / `usesound` `item_gold`,
//!     `dropsfxframe` 12), so it is covered by [`ItemTables`].
//!   - Manual gold pickup: the server's gold answers (classic gold-to-inventory and stat updates) play no sound. No
//!     click-time site was identified (UNRESOLVED).
//!   - D2R auto gold (option): `data/hd/global/excel/gameplay_translation_settings.json` names four pile tiers
//!     (Small / Medium / Large / XLarge -> `item_auto_gold_{tiny,small,med,large}_pickup_hd`) and a console VFX. The
//!     playing site and the tier thresholds are UNRESOLVED.
//!   - `item_gold` (row 221) plays 2D on the vendor transaction answer (success result) and on the gold-amount
//!     panel's accepted transfer (stash; the other panel modes are HYPOTHESIS); a refused transfer plays row 3.
//! - [`ItemCueGate`] is HOST POLICY for the network client: the original plays on every mode call; the gate
//!   drops a repeated identical update of one item and every update of the join snapshot.
use crate::tables::{Bank, Tsv};
use std::collections::HashMap;

pub const WEAPONS_TXT: &str = "data/global/excel/weapons.txt";
pub const ARMOR_TXT: &str = "data/global/excel/armor.txt";
pub const MISC_TXT: &str = "data/global/excel/misc.txt";
pub const UNIQUEITEMS_TXT: &str = "data/global/excel/uniqueitems.txt";
pub const SETITEMS_TXT: &str = "data/global/excel/setitems.txt";
/// Every installed file this module reads (package input audit); sounds.txt comes through [`Bank`].
pub const INPUTS: [&str; 5] = [WEAPONS_TXT, ARMOR_TXT, MISC_TXT, UNIQUEITEMS_TXT, SETITEMS_TXT];

/// `index` of the unique / set table row that separates the classic and expansion rows (not an item).
pub const SEPARATOR_ROW: &str = "Expansion";
/// The drop whoosh, played on the item unit when it starts to drop.
pub const ITEM_FLIPPY: &str = "item_flippy";
/// The item-to-cursor sound (2D).
pub const ITEM_PICKUP: &str = "item_pickup";
/// Drop frame when no row gives one (decoded default).
pub const DROP_FRAME_DEFAULT: u32 = 12;
/// HYPOTHESIS: rate of the sound receiver's delay counter (the impact counter rate).
pub const DROP_TICK_HZ: f64 = 25.0;

/// Item quality as the item tables number it; only Unique and Set change the sounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// Any quality without its own sound row (normal, magic, rare, crafted, ...).
    Other,
    /// Set item: the item's set file index = its `setitems.txt` row position without the "Expansion" separator row.
    Set(usize),
    /// Unique item: the item's unique file index = its `uniqueitems.txt` row position without the "Expansion"
    /// separator row, which is the wire record index (`d2_items::items::QualityRow::Row`). The installed
    /// compiled tables hold 438 / 140 records for 439 / 141 text rows (one separator each; item_catalog owner's check),
    /// the `*ID` comment column agrees wherever it is filled, and the category header rows such as "Armor" keep their
    /// position with an empty `*ID`. HYPOTHESIS: the client's drop / use getters index the row by that same record.
    Unique(usize),
}

/// The item sound tables (installed text tables).
pub struct ItemTables {
    base: HashMap<String, BaseRow>,
    unique: HashMap<usize, Override>,
    set: HashMap<usize, Override>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct BaseRow {
    drop: String,
    frame: u32,
    use_: String,
    useable: bool,
    /// (file, 1-based line) for reports.
    from: (&'static str, usize),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Override {
    drop: String,
    frame: u32,
    use_: String,
}

/// The sounds of one item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemSounds {
    /// sounds.txt row played when the item lands (positioned) and when it is placed (2D); None = silent.
    pub drop: Option<String>,
    /// Delay of the landing sound after the drop starts, in sound ticks (the drop frame).
    pub drop_frame: u32,
    /// sounds.txt row played when the item is used; None = silent.
    pub use_: Option<String>,
    /// `useable` 1: right-click / belt use exists.
    pub useable: bool,
    /// Source rows, e.g. `misc.txt line 12` or `misc.txt line 12 + uniqueitems.txt line 300`.
    pub source: String,
}

impl ItemSounds {
    /// The landing delay in seconds at [`DROP_TICK_HZ`] (HYPOTHESIS rate).
    pub fn drop_delay(&self) -> f64 {
        self.drop_frame as f64 / DROP_TICK_HZ
    }
}

fn some(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

impl ItemTables {
    /// Read the five installed tables.
    pub fn load(read: crate::tables::Read) -> Result<Self, String> {
        let t = |p: &str| read(p).map(|b| Tsv::parse(&b));
        Self::from_tables(&t(WEAPONS_TXT)?, &t(ARMOR_TXT)?, &t(MISC_TXT)?, &t(UNIQUEITEMS_TXT)?, &t(SETITEMS_TXT)?)
    }

    pub fn from_tables(weapons: &Tsv, armor: &Tsv, misc: &Tsv, unique: &Tsv, set: &Tsv) -> Result<Self, String> {
        let cols = ["code", "dropsound", "dropsfxframe", "usesound", "useable"];
        let mut base = HashMap::new();
        for (file, t) in [("weapons.txt", weapons), ("armor.txt", armor), ("misc.txt", misc)] {
            if let Some(c) = cols.iter().find(|c| !t.has(c)) {
                return Err(format!("{file}: no column {c:?}"));
            }
            for (row, line) in t.rows.iter().zip(&t.lines) {
                let code = t.get(row, "code").to_ascii_lowercase();
                if code.is_empty() || base.contains_key(&code) {
                    continue; // the first table and row with the code wins (load order weapons, armor, misc)
                }
                base.insert(
                    code,
                    BaseRow {
                        drop: t.get(row, "dropsound").to_owned(),
                        frame: t.int(row, "dropsfxframe").max(0) as u32,
                        use_: t.get(row, "usesound").to_owned(),
                        useable: t.int(row, "useable") != 0,
                        from: (file, *line),
                    },
                );
            }
        }
        let over = |file: &str, t: &Tsv| -> Result<HashMap<usize, Override>, String> {
            if let Some(c) = ["index", "dropsound", "dropsfxframe", "usesound"].iter().find(|c| !t.has(c)) {
                return Err(format!("{file}: no column {c:?}"));
            }
            Ok(t.rows
                .iter()
                .filter(|r| t.get(r, "index") != SEPARATOR_ROW)
                .enumerate()
                .map(|(id, r)| (id, Override { drop: t.get(r, "dropsound").to_owned(), frame: t.int(r, "dropsfxframe").max(0) as u32, use_: t.get(r, "usesound").to_owned() }))
                .collect())
        };
        Ok(ItemTables { base, unique: over("uniqueitems.txt", unique)?, set: over("setitems.txt", set)? })
    }

    /// Item codes with a base row (ASCII-lowercase, like the catalogue's item codes).
    pub fn codes(&self) -> impl Iterator<Item = &str> {
        self.base.keys().map(|s| s.as_str())
    }

    /// The sounds of `code` with `quality` (decoded resolution, see the module text).
    pub fn sounds(&self, code: &str, quality: Quality) -> Result<ItemSounds, String> {
        let b = self.base.get(&code.to_ascii_lowercase()).ok_or(format!("no weapons / armor / misc row with code {code:?}"))?;
        let mut drop = some(&b.drop);
        let mut frame = DROP_FRAME_DEFAULT;
        if drop.is_some() && b.frame != 0 {
            frame = b.frame;
        }
        let mut use_ = if drop.is_some() { some(&b.use_) } else { None };
        let mut source = format!("{} line {}", b.from.0, b.from.1);
        let o = match quality {
            Quality::Other => None,
            Quality::Unique(i) => Some(("uniqueitems.txt", i, self.unique.get(&i).ok_or(format!("uniqueitems.txt has no file index {i}"))?)),
            Quality::Set(i) => Some(("setitems.txt", i, self.set.get(&i).ok_or(format!("setitems.txt has no file index {i}"))?)),
        };
        if let Some((file, i, o)) = o {
            if !o.drop.is_empty() {
                drop = some(&o.drop);
                if o.frame != 0 {
                    frame = o.frame;
                }
                use_ = some(&o.use_);
                source.push_str(&format!(" + {file} file index {i}"));
            }
        }
        Ok(ItemSounds { drop, drop_frame: frame, use_, useable: b.useable, source })
    }

    /// Every sound name the tables use (base rows and overrides), for a whole-table check against the bank.
    pub fn every_sound_name(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .base
            .values()
            .flat_map(|b| [b.drop.clone(), b.use_.clone()])
            .chain(self.unique.values().chain(self.set.values()).flat_map(|o| [o.drop.clone(), o.use_.clone()]))
            .filter(|s| !s.is_empty())
            .collect();
        v.push(ITEM_FLIPPY.into());
        v.push(ITEM_PICKUP.into());
        v.sort();
        v.dedup();
        v
    }
}

/// Item modes (the classic item mode numbering: stored, equipped, belt, ground, cursor, dropping, socketed).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemSoundMode {
    Stored = 0,
    Equip = 1,
    Belt = 2,
    Ground = 3,
    Cursor = 4,
    Dropping = 5,
    Socketed = 6,
}

impl ItemSoundMode {
    pub fn from_index(i: u8) -> Option<Self> {
        use ItemSoundMode::*;
        [Stored, Equip, Belt, Ground, Cursor, Dropping, Socketed].get(i as usize).copied()
    }
}

/// A confirmed item event of the client's item model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemSoundEvent {
    /// The server set the item's mode. `fresh_drop`: the item arrives on the ground with the fresh-drop flag (a new
    /// drop, not a ground item of the snapshot).
    Mode { mode: ItemSoundMode, fresh_drop: bool },
    /// The server stored the item into a container page. `local_owner`: the owner is the local player.
    Stored { page: u8, local_owner: bool },
    /// The local player's inventory / equip / vendor panel handled a placement click (no belt panel site decoded).
    PanelPlaced,
    /// The local player used the item (inventory right-click or belt slot).
    Used,
}

/// Where a cue plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CueAt {
    /// On the item unit (world position, 3D).
    Item,
    /// 2D (no unit).
    Ui,
    /// A sound of the local player's own unit: centred (no 3D matrix), counted against the row's
    /// own `Is2D` voice-cap class (so 3D rows do not saturate the 4-slot 2D UI cap), at sounds.txt
    /// `Priority` + [`crate::mix::LOCAL_PLAYER_PRIORITY_BONUS`] (1.14d `SOUND_PlaySound`).
    Hero,
}

/// One sound to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemCue {
    /// sounds.txt row.
    pub sound: String,
    pub at: CueAt,
    /// Start delay in sound ticks ([`DROP_TICK_HZ`]).
    pub delay_ticks: u32,
}

/// The container page whose server store plays the drop sound (decoded constant): page 1, the own trade grid
/// (inventory record "Trade Page 1"; legacy protocol field value 2).
pub const STORE_SOUND_PAGE: u8 = 1;

/// The cues of one confirmed event (decoded routes, see the module text).
pub fn item_cues(s: &ItemSounds, ev: ItemSoundEvent) -> Vec<ItemCue> {
    let ui = |name: &Option<String>| name.iter().map(|n| ItemCue { sound: n.clone(), at: CueAt::Ui, delay_ticks: 0 }).collect::<Vec<_>>();
    match ev {
        ItemSoundEvent::Mode { mode: ItemSoundMode::Dropping, .. } | ItemSoundEvent::Mode { mode: ItemSoundMode::Ground, fresh_drop: true } => {
            let mut v = vec![ItemCue { sound: ITEM_FLIPPY.into(), at: CueAt::Item, delay_ticks: 0 }];
            if let Some(d) = &s.drop {
                v.push(ItemCue { sound: d.clone(), at: CueAt::Item, delay_ticks: s.drop_frame });
            }
            v
        }
        ItemSoundEvent::Mode { mode: ItemSoundMode::Cursor, .. } => vec![ItemCue { sound: ITEM_PICKUP.into(), at: CueAt::Ui, delay_ticks: 0 }],
        ItemSoundEvent::Mode { .. } => Vec::new(),
        ItemSoundEvent::Stored { page, local_owner } => {
            if local_owner && page == STORE_SOUND_PAGE {
                ui(&s.drop)
            } else {
                Vec::new()
            }
        }
        ItemSoundEvent::PanelPlaced => ui(&s.drop),
        ItemSoundEvent::Used => {
            if s.useable {
                ui(&s.use_)
            } else {
                Vec::new()
            }
        }
    }
}

/// HOST POLICY gate for the network client: no cue for the join snapshot, and one cue per item and state change.
/// The original plays on every mode call; a legacy stream can repeat an update (an 0x9C and an 0x9D of one move,
/// a re-sent item), and the join snapshot must stay silent apart from what the original already silences.
#[derive(Default)]
pub struct ItemCueGate {
    last: HashMap<u32, (ItemSoundMode, Option<u8>)>,
    live: bool,
}

impl ItemCueGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// The join snapshot is complete: later server events may play.
    pub fn go_live(&mut self) {
        self.live = true;
    }

    pub fn is_live(&self) -> bool {
        self.live
    }

    /// The item left the client (removed, out of sight): its next state is new again.
    pub fn forget(&mut self, item: u32) {
        self.last.remove(&item);
    }

    /// Record a server event of `item` and return its cues; local events ([`ItemSoundEvent::PanelPlaced`],
    /// [`ItemSoundEvent::Used`]) always pass.
    pub fn server_event(&mut self, item: u32, s: &ItemSounds, ev: ItemSoundEvent) -> Vec<ItemCue> {
        let key = match ev {
            ItemSoundEvent::Mode { mode, .. } => (mode, None),
            ItemSoundEvent::Stored { page, .. } => (ItemSoundMode::Stored, Some(page)),
            ItemSoundEvent::PanelPlaced | ItemSoundEvent::Used => return item_cues(s, ev),
        };
        let repeat = self.last.insert(item, key) == Some(key);
        if !self.live || repeat {
            return Vec::new();
        }
        item_cues(s, ev)
    }

    /// A local event of `item`.
    pub fn local_event(&mut self, s: &ItemSounds, ev: ItemSoundEvent) -> Vec<ItemCue> {
        item_cues(s, ev)
    }
}

/// Check that every sound name the item tables use resolves in `bank` (redirects included); returns the failures.
pub fn unresolved_names(tables: &ItemTables, bank: &Bank) -> Vec<(String, String)> {
    tables.every_sound_name().into_iter().filter_map(|n| bank.resolve(&n).err().map(|e| (n, e))).collect()
}

/// Playback of the cues on the original mixer (device-free; the host gives the mixer). Not on wasm32, like
/// [`crate::mix`]; the resolver and the cue routes above stay portable.
#[cfg(not(target_arch = "wasm32"))]
#[path = "items_play.rs"]
pub mod play;

#[cfg(test)]
#[path = "items_tests.rs"]
mod tests;
