//! Draw the server-confirmed Paladin aura states other than Meditation on the
//! local hero and the current hireling, as `meditation` draws state 48.
//!
//! The client hands over (owner, aura skill, activation) from the confirmed states (d2r-client
//! `wire::state_cues::confirmed_auras`). Each owner and aura gets the installed overlays of the aura's plan
//! (states.txt overlay1..4), following the owner. A new activation (the state left and set again) restarts them; a
//! state that ends cuts them (`hardKillOnDestroy` of the program: hidden at once, else the born particles run out).
//! The states.txt `onsound` already plays through the state cues.
//!
//! Not covered (listed): the castoverlay of the resist auras (installed start overlays empty), the aura's periodic
//! target effects (Sanctuary bolts, Holy Shock / Holy Fire pulses), the caster-depth routing of a hireling's or
//! another player's aura (drharro: the local hero's shown aura takes the viewer's caster-depth / stencil routing
//! through `paladin_aura::caster_depth_aura`; off `D2R_CONFIRMED_AURA_DEPTH=0`).
//! Off switch: d2r-client `D2R_CLIENT_CONFIRMED_AURAS=0` (no owners are handed over).
//!
//! Aura turn ("fix the auras in classic terms"): a unit holding several aura states shows the
//! overlays of one of them at a time. SOURCE (redivivus `D2Client/Unit/PlrSkills.cpp` `STATES_AddStateOverlays` and
//! `D2Client/Engine/Gfx.cpp` `GFX_AddOverlayToUnit` / `GFX_SyncStateOverlayPriority` /
//! `GFX_RemoveStateOverlayAndReprioritize` and the overlay update, legacy code reconstruction): the overlays of a
//! states.txt `aura` state are type 8 with the state id as priority; a new one is shown only when no other aura
//! state of the unit is shown; the shown one counts 50 overlay updates (one per 25 Hz client frame: 2 s) and then
//! hands over to the next higher held aura state id, else the lowest (itself when it is alone); a removed shown
//! state hands over the same way. The same rule covers a caster and a receiver: the classic client draws the
//! state's overlays on every unit that holds it (no caster / receiver distinction in the source). Hidden overlays
//! keep running (their animation advances in the classic update too) and are not drawn. Meditation
//! (`meditation`) takes part. Off switch: `D2R_AURA_TURNS=0` (every held aura drawn).
//! aura-turn 1212: the turn moved to `map_particles::aura_turn` and covers every unit and every drawer of a linked
//! state (other players, the Druid spirits, Quickness, the warcries); see [`AuraTurns`].
//!
//! Overlay height (SOURCE,
//! STATIC): every overlay layer is moved by the overlay.txt height term of its row on the owner (Yoffset plus Height2
//! for a player, the monstats2 `OverlayHeight` column for the hireling). Of the Paladin aura rows only
//! `sanctuaryfront` and `fanaticismfront` carry a term (Yoffset -1: 0.10 HD up); Meditation's row has none.
//! Off switch: `D2R_OVERLAY_HEIGHT=0`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::classfx::barbarian_warcries::OverlayHeights;
use crate::itemstate::OwnerPose;
use crate::map_particles::ParticleStreamer;
use crate::map_particles::cast::CastFx;
use crate::map_particles::castapi::EffectMotion;
use crate::world_frame::server_key;

type Owner = (u8, u32, u32);
type Pose = ([f32; 3], [f32; 3]);

static CONFIRMED: Mutex<Vec<(Owner, u16, u16, u64)>> = Mutex::new(Vec::new());

/// Complete latest snapshot from the connected presenter, with only its current hero and hireling:
/// (owner, aura skill, aura state, activation).
pub fn set_confirmed(owners: impl IntoIterator<Item = (Owner, u16, u16, u64)>) {
    *CONFIRMED.lock().unwrap_or_else(|e| e.into_inner()) = owners.into_iter().collect();
}

/// One owner's next shown aura state (module note "Aura turn"); since aura-turn 1212 the shared law
/// [`crate::map_particles::aura_turn::next_aura_turn`].
#[cfg(test)]
pub(super) fn turn(previous: Option<(u16, f64)>, held: &BTreeSet<u16>, now: f64) -> Option<(u16, f64)> {
    crate::map_particles::aura_turn::next_aura_turn(previous, held, now)
}

/// The per-frame aura turns of every unit. Run before the Meditation and aura draws.
///
/// aura-turn 1212: the turn is per unit (unit type, server id) over the confirmed owners of this module and of
/// `meditation`, the aura states the client feeds (`aura_turn::set_aura_states`: other players, the
/// Druid spirits 147..149, Quickness 157, the Barbarian warcries 26 / 32 / 51 and every other linked state) and the
/// tagged running overlays (the generic held overlays and the warcry layers) when no client feeds the turn. Every
/// drawer then asks the same shown state (`shown`, `aura_turn::shown`).
#[derive(Default)]
pub(super) struct AuraTurns {
    turns: crate::map_particles::aura_turn::AuraTurns,
    /// aura-turn 1212: the world frame clock (s), the sum of the frame times: the classic turn counts overlay updates
    /// (frames), so it follows the world clock (a stage run's fixed frame time included), not the wall clock.
    clock: f64,
}

impl AuraTurns {
    pub(super) fn frame(&mut self, casts: &[CastFx], dt: f32) {
        use crate::map_particles::aura_turn::{all_on, fed_states, feeding};
        self.clock += f64::from(dt.max(0.));
        let now = self.clock;
        let mut held: BTreeMap<(u8, u32), BTreeSet<u16>> = fed_states();
        for ((kind, id, _), _, state, _) in CONFIRMED.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            held.entry((*kind, *id)).or_default().insert(*state);
        }
        for (kind, id, _) in super::meditation::confirmed_owners() {
            held.entry((kind, id)).or_default().insert(super::meditation::STATE);
        }
        // Without a client feed (an engine-only host), the tagged running overlays name the held states.
        if all_on() && !feeding() {
            for (unit, state) in casts.iter().filter(|fx| !fx.report.finished).filter_map(CastFx::aura_tag) {
                held.entry(unit).or_default().insert(state);
            }
        }
        for (unit, state) in self.turns.frame(&held, now) {
            eprintln!("world aura turn on {unit:?}: state {state} shown of {:?}", held.get(&unit).map(|s| s.iter().copied().collect::<Vec<_>>()).unwrap_or_default());
        }
    }
}

/// Whether the overlays of aura `state` on `owner` are drawn this frame (module note "Aura turn").
pub(super) fn shown(owner: Owner, state: u16) -> bool {
    crate::map_particles::aura_turn::shown((owner.0, owner.1), state)
}

struct Follow {
    anchor: [f32; 3],
    pose: Mutex<Pose>,
}

impl EffectMotion for Follow {
    fn path(&self, _time: f32) -> Pose {
        let (at, direction) = *self.pose.lock().unwrap_or_else(|e| e.into_inner());
        (std::array::from_fn(|axis| at[axis] - self.anchor[axis]), direction)
    }

    fn speed_at(&self, _time: f32) -> f32 {
        0.0
    }
}

struct Effect {
    activation: u64,
    state: u16,
    serials: Vec<u64>,
    follow: Arc<Follow>,
}

#[derive(Default)]
pub(super) struct AuraDraw {
    running: BTreeMap<(Owner, u16), Effect>,
    reported: std::collections::BTreeSet<u16>,
    /// The overlay.txt height rule (module note "Overlay height"), loaded with the first confirmed aura.
    heights: Option<OverlayHeights>,
    heights_tried: bool,
    /// The local hero's shown aura last logged (caster-depth routing line).
    depth_said: Option<u32>,
}

impl AuraDraw {
    /// Once the same frame has staged both the player and monster poses (as `MeditationDraw::frame`).
    pub(super) fn frame(&mut self, streamer: &mut ParticleStreamer, root: &Path, players: &[OwnerPose]) {
        let confirmed = CONFIRMED.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let roster = |(kind, id, generation): Owner| match kind {
            0 => players.iter().find(|p| p.id == id).map(|p| (p.at, [p.yaw.sin(), 0.0, p.yaw.cos()])),
            1 => {
                let key = server_key(generation, id)?;
                crate::map_external_units::with_external_units(|store| {
                    let unit = store.get(key)?;
                    let facing = unit.facing?;
                    Some((unit.pos, [facing.cos(), 0.0, facing.sin()]))
                })
            }
            _ => None,
        };
        if !self.heights_tried && !confirmed.is_empty() {
            self.heights_tried = true;
            let legacy = root.join(".local/extracted");
            let read = |path: &str| d2r_assets::gamefiles::read_under(&legacy, path).map_err(|e| format!("{path}: {e}"));
            match OverlayHeights::load(&read) {
                Ok(heights) => self.heights = Some(heights),
                Err(error) => eprintln!("world confirmed aura overlay heights unavailable: {error}"),
            }
        }
        let monstats = |(kind, id, generation): Owner| match kind {
            1 => server_key(generation, id).and_then(|key| {
                crate::map_external_units::with_external_units(|store| store.get(key).map(|unit| unit.monstats.clone()))
            }),
            _ => None,
        };
        let target: BTreeMap<(Owner, u16), (u64, u16, Pose)> = confirmed.into_iter()
            .filter_map(|(owner, skill, state, activation)| roster(owner).map(|pose| ((owner, skill), (activation, state, pose))))
            .collect();

        self.running.retain(|key, effect| {
            let keep = target.get(key).filter(|(activation, _, _)| *activation == effect.activation).map(|&(_, _, pose)| pose);
            let hidden = !shown(key.0, effect.state);
            let mut alive = false;
            for fx in streamer.casts.iter_mut().filter(|fx| effect.serials.contains(&fx.serial()) && !fx.report.finished) {
                if keep.is_some() {
                    alive = true;
                    fx.report.hidden = hidden;
                } else {
                    fx.hard_kill();
                }
            }
            match keep {
                Some(pose) if alive => {
                    *effect.follow.pose.lock().unwrap_or_else(|e| e.into_inner()) = pose;
                    true
                }
                _ => false,
            }
        });

        for ((owner, skill), (activation, state, pose)) in target {
            let std::collections::btree_map::Entry::Vacant(slot) = self.running.entry((owner, skill)) else { continue };
            if !crate::map_particles::cast::plan_ready(u32::from(skill)) {
                continue;
            }
            let follow = Arc::new(Follow { anchor: pose.0, pose: Mutex::new(pose) });
            let heights = self.heights.as_ref();
            let unit = heights.map(|h| h.unit(owner.0, monstats(owner).as_deref()));
            let lift = |program: &str| heights.zip(unit).map_or(0., |(h, unit)| h.lift(program, unit));
            match CastFx::confirmed_aura(root, &streamer.catalogue, u32::from(skill), pose.0, follow.clone(), &lift) {
                Ok(mut fxs) => {
                    eprintln!("world confirmed aura {skill} on {owner:?}: {} overlay(s) (activation {activation})", fxs.len());
                    let hidden = !shown(owner, state);
                    fxs.iter_mut().for_each(|fx| fx.report.hidden = hidden);
                    slot.insert(Effect { activation, state, serials: fxs.iter().map(|fx| fx.serial()).collect(), follow });
                    streamer.casts.extend(fxs);
                }
                Err(e) => {
                    if self.reported.insert(skill) {
                        eprintln!("world confirmed aura {skill} overlay withheld ({e})");
                    }
                }
            }
        }
        // Any shown confirmed aura (local hero,
        // hireling, party member, summon, or monster) using `EnableAuraStencil` enables the generic actor-depth
        // stencil path so auras draw cleanly underneath every actor's feet. Off: `D2R_CONFIRMED_AURA_DEPTH=0`.
        let depth_aura = self
            .running
            .iter()
            .filter(|((owner, skill), effect)| {
                shown(*owner, effect.state) && crate::classfx::paladin_aura::uses_caster_depth(u32::from(*skill))
            })
            .min_by_key(|((owner, _), _)| owner.0)
            .map(|((_, skill), _)| u32::from(*skill));
        if depth_aura != self.depth_said {
            self.depth_said = depth_aura;
            if let Some(skill) = depth_aura {
                let depth = crate::classfx::paladin_aura::connected_depth_on();
                eprintln!("world confirmed aura {skill} (any actor): caster-depth ground layers {depth} (D2R_CONFIRMED_AURA_DEPTH=0 off)");
            }
        }
        crate::classfx::paladin_aura::set_connected_aura(depth_aura.unwrap_or(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_aura_state_is_shown_at_a_time_and_hands_over_after_two_seconds() {
        let held = |states: &[u16]| states.iter().copied().collect::<BTreeSet<u16>>();
        // the first held state is shown; it keeps the turn for 2 s, then the next higher id, wrapping to the lowest
        assert_eq!(turn(None, &held(&[48, 33]), 0.0), Some((33, 0.0)));
        assert_eq!(turn(Some((33, 0.0)), &held(&[33, 48]), 1.9), Some((33, 0.0)));
        assert_eq!(turn(Some((33, 0.0)), &held(&[33, 48]), 2.0), Some((48, 2.0)));
        assert_eq!(turn(Some((48, 2.0)), &held(&[33, 48]), 4.0), Some((33, 4.0)));
        // a state added later waits for the turn; alone, a state keeps showing (restarted count)
        assert_eq!(turn(Some((48, 3.0)), &held(&[28, 48]), 4.0), Some((48, 3.0)));
        assert_eq!(turn(Some((48, 3.0)), &held(&[48]), 5.0), Some((48, 5.0)));
        // the shown state removed: the next higher held, else the lowest; nothing held: none
        assert_eq!(turn(Some((40, 1.0)), &held(&[33, 48]), 1.5), Some((48, 1.5)));
        assert_eq!(turn(Some((50, 1.0)), &held(&[33, 48]), 1.5), Some((33, 1.5)));
        assert_eq!(turn(Some((33, 1.0)), &held(&[]), 1.5), None);
    }
}
