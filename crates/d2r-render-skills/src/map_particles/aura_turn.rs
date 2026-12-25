//! aura-turn 1212 (backlog `state-overlays-aura-turn`): the classic aura turn for every drawer of a states.txt
//! `aura` state's overlays, not only the Paladin auras of the local hero and the monsters (`confirmed_auras`).
//!
//! SOURCE (Redivivus 44edd32, MIT, legacy code reconstruction of the 1.14d client; `D2Client/Unit/PlrSkills.cpp`
//! `STATES_AddStateOverlays`, `D2Client/Engine/Gfx.cpp` `GFX_AddOverlayToUnit`, `GFX_SyncStateOverlayPriority`,
//! `GFX_RemoveStateOverlayAndReprioritize` and the overlay update):
//! - The `overlay1` / `overlay2` of a state whose states.txt `aura` flag is set are type 8 overlays with the state id as
//!   their priority. Every other state overlay (type 3, 4, 9: curses, shrines, the cast overlays) takes no part.
//! - A new type 8 overlay is shown only when no other aura state of the unit is shown; an overlay of the state already
//!   shown copies its turn.
//! - The shown state counts one per overlay update; at 50 (`0x32`) it hands the turn to the next higher held aura
//!   state id, else to the lowest (itself when alone), with a new count. A removed shown state hands over the same way.
//! - The update advances every overlay's animation whether shown or not: a hidden aura keeps running.
//! - HYPOTHESIS (carried from move): one overlay update per 25 Hz client frame, so a turn is 2 s. The D2R parity
//!   of the whole rule is a HYPOTHESIS too (no retail recording of a unit with two auras is on disk).
//!
//! Here the turn is per unit (kind, server id) over the union of:
//! - the aura states the connected client reports for each unit ([`set_aura_states`], from the confirmed state sets
//!   and states.txt: `aura`, an `overlay1` / `overlay2`, no `nooverlays`), so a state that draws nothing in HD (row
//!   `null`, a half with no HD program) still takes its turn, as the classic list holds its overlay;
//! - the states of the running overlays tagged by their motion ([`super::castapi::EffectMotion::aura_turn`]), only
//!   while no client feeds the turn ([`feeding`]): with a feed the confirmed states decide, so a layer that fades out
//!   after its state ended (a warcry's lasting layer) takes no turn (classic: the overlay leaves with its state).
//!
//! [`shown`] answers the draw. `cast` skips the draw and the light of a tagged overlay whose state is not shown
//! ([`super::cast::CastFx::turn_hidden`]); it keeps ticking.
//!
//! Off switches: `D2R_AURA_TURNS=0` (no turn at all: every aura drawn, as before move), and
//! `D2R_AURA_TURN_ALL=0` (the move scope: tagged overlays and fed states take no part).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

/// A unit: (unit type 0 player / 1 monster, server id).
pub type Unit = (u8, u32);
/// An overlay's turn tag: its unit and its aura state.
pub type AuraTag = (Unit, u16);

/// The classic aura turn length: 50 overlay updates at the 25 Hz client frame (module notes).
pub const AURA_TURN_S: f64 = 50.0 / 25.0;

static FED: Mutex<BTreeMap<Unit, BTreeSet<u16>>> = Mutex::new(BTreeMap::new());
static FEEDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SHOWN: Mutex<BTreeMap<Unit, u16>> = Mutex::new(BTreeMap::new());

/// `D2R_AURA_TURNS=0`: no turn.
pub fn turns_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_AURA_TURNS").map_or(true, |v| v.trim() != "0"))
}

/// `D2R_AURA_TURN_ALL=0`: only the move owners (Paladin auras and Meditation) take turns.
pub fn all_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_AURA_TURN_ALL").map_or(true, |v| v.trim() != "0"))
}

/// The complete latest set of (unit, aura state) the connected client confirms (module notes). Replaces the last one.
pub fn set_aura_states(states: impl IntoIterator<Item = AuraTag>) {
    let mut fed: BTreeMap<Unit, BTreeSet<u16>> = BTreeMap::new();
    for (unit, state) in states {
        fed.entry(unit).or_default().insert(state);
    }
    *FED.lock().unwrap_or_else(|e| e.into_inner()) = fed;
    FEEDING.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether a client feeds the turn ([`set_aura_states`] was called): then the fed states decide which aura states a
/// unit holds and the tags of running overlays are not added (module notes).
pub fn feeding() -> bool {
    FEEDING.load(std::sync::atomic::Ordering::Relaxed)
}

/// The fed aura states (module notes), empty under `D2R_AURA_TURN_ALL=0`.
pub fn fed_states() -> BTreeMap<Unit, BTreeSet<u16>> {
    if !all_on() {
        return BTreeMap::new();
    }
    FED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// One unit's next shown aura state (module notes): `previous` (state, shown since), `held` the unit's aura states,
/// `now` in seconds.
pub fn next_aura_turn(previous: Option<(u16, f64)>, held: &BTreeSet<u16>, now: f64) -> Option<(u16, f64)> {
    let lowest = *held.first()?;
    let next_after = |state: u16| held.range(state.saturating_add(1)..).next().copied().filter(|_| state < u16::MAX).unwrap_or(lowest);
    Some(match previous {
        Some((state, since)) if held.contains(&state) && now - since < AURA_TURN_S => (state, since),
        Some((state, _)) => (next_after(state), now),
        None => (lowest, now),
    })
}

/// The per-unit turns. One per world host; [`AuraTurns::frame`] once per frame before the aura draws.
#[derive(Debug, Default)]
pub struct AuraTurns {
    turns: BTreeMap<Unit, (u16, f64)>,
}

impl AuraTurns {
    /// Advance every unit's turn to `now` (s) over `held`, and publish the shown states for [`shown`]. Returns the
    /// units whose shown state changed while they hold more than one aura state (for the console).
    pub fn frame(&mut self, held: &BTreeMap<Unit, BTreeSet<u16>>, now: f64) -> Vec<(Unit, u16)> {
        let previous = std::mem::take(&mut self.turns);
        let mut changed = Vec::new();
        for (unit, states) in held {
            if let Some(turn) = next_aura_turn(previous.get(unit).copied(), states, now) {
                if states.len() > 1 && previous.get(unit).map(|t| t.0) != Some(turn.0) {
                    changed.push((*unit, turn.0));
                }
                self.turns.insert(*unit, turn);
            }
        }
        *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = self.shown();
        changed
    }

    pub fn shown(&self) -> BTreeMap<Unit, u16> {
        self.turns.iter().map(|(unit, (state, _))| (*unit, *state)).collect()
    }
}

/// Whether the overlays of aura `state` on `unit` are drawn this frame. A unit without a turn draws everything.
pub fn shown(unit: Unit, state: u16) -> bool {
    !turns_on() || SHOWN.lock().unwrap_or_else(|e| e.into_inner()).get(&unit).is_none_or(|&shown| shown == state)
}

/// Whether a tagged overlay is hidden by the turn (an untagged one never is).
pub fn tag_hidden(tag: Option<AuraTag>) -> bool {
    tag.is_some_and(|(unit, state)| all_on() && !shown(unit, state))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(states: &[u16]) -> BTreeSet<u16> {
        states.iter().copied().collect()
    }

    #[test]
    fn the_turn_law_matches_the_classic_overlay_update() {
        // the first held state is shown; it keeps the turn for 2 s, then the next higher id, wrapping to the lowest
        assert_eq!(next_aura_turn(None, &held(&[149, 33]), 0.0), Some((33, 0.0)));
        assert_eq!(next_aura_turn(Some((33, 0.0)), &held(&[33, 149]), 1.96), Some((33, 0.0)));
        assert_eq!(next_aura_turn(Some((33, 0.0)), &held(&[33, 149]), 2.0), Some((149, 2.0)));
        assert_eq!(next_aura_turn(Some((149, 2.0)), &held(&[33, 149]), 4.0), Some((33, 4.0)));
        // three states: 26 -> 32 -> 51 -> 26
        let three = held(&[26, 32, 51]);
        let mut turn = next_aura_turn(None, &three, 0.0);
        let mut order = Vec::new();
        for step in 0..7 {
            turn = next_aura_turn(turn, &three, f64::from(step) * 2.0);
            order.push(turn.unwrap().0);
        }
        assert_eq!(order, [26, 32, 51, 26, 32, 51, 26]);
        // a state added later waits; the shown state removed hands over at once with a new count
        assert_eq!(next_aura_turn(Some((48, 3.0)), &held(&[28, 48]), 4.0), Some((48, 3.0)));
        assert_eq!(next_aura_turn(Some((40, 1.0)), &held(&[33, 48]), 1.5), Some((48, 1.5)));
        assert_eq!(next_aura_turn(Some((50, 1.0)), &held(&[33, 48]), 1.5), Some((33, 1.5)));
        assert_eq!(next_aura_turn(Some((33, 1.0)), &held(&[]), 1.5), None);
    }

    #[test]
    fn a_feed_takes_over_from_the_running_overlay_tags() {
        // The only test that feeds: the flag stays set for the process, as in a connected client.
        set_aura_states([((0, 4), 33), ((0, 4), 149), ((1, 9), 26)]);
        assert!(feeding());
        let fed = fed_states();
        assert_eq!(fed.get(&(0, 4)), Some(&held(&[33, 149])));
        assert_eq!(fed.get(&(1, 9)), Some(&held(&[26])));
        set_aura_states([]);
        assert!(feeding() && fed_states().is_empty(), "an empty feed still decides");
    }

    #[test]
    fn turns_are_per_unit_and_publish_the_shown_state() {
        let mut turns = AuraTurns::default();
        let player = (0u8, 7u32);
        let monster = (1u8, 7u32);
        let mut map = BTreeMap::new();
        map.insert(player, held(&[32, 149]));
        map.insert(monster, held(&[33]));
        let changed = turns.frame(&map, 0.0);
        assert_eq!(changed, vec![(player, 32)]);
        assert_eq!(turns.shown().get(&player), Some(&32));
        assert_eq!(turns.shown().get(&monster), Some(&33));
        turns.frame(&map, 2.0);
        assert_eq!(turns.shown().get(&player), Some(&149));
        assert_eq!(turns.shown().get(&monster), Some(&33), "a lone aura keeps showing");
        map.remove(&player);
        turns.frame(&map, 2.1);
        assert_eq!(turns.shown().get(&player), None, "a unit without auras has no turn");
    }
}
