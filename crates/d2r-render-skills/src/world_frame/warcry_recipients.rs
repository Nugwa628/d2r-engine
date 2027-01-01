//! Generation-bound connected warcry state presentation.
//!
//! The receive owner supplies decoded state facts and live assignment identities.
//! The world owner supplies a current, source-gated snapshot and sampled poses.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Recipient {
    Local { id: u32, assignment: u64 },
    OtherPlayer { id: u32, generation: u32 },
    Monster { id: u32, spawn: u32 },
}

impl Recipient {
    pub fn unit(self) -> (u8, u32) {
        match self {
            Self::Local { id, .. } | Self::OtherPlayer { id, .. } => (0, id),
            Self::Monster { id, .. } => (1, id),
        }
    }

    pub fn generation(self) -> u64 {
        match self {
            Self::Local { assignment, .. } => assignment,
            Self::OtherPlayer { generation, .. } => u64::from(generation),
            Self::Monster { spawn, .. } => u64::from(spawn),
        }
    }
}

/// Connected player states with an installed recipient presentation.
pub fn witnessed(unit_type: u8, state: u16) -> bool {
    // 94 frenzy and 95 berserk (states.txt *ID on host 3.3.93847) join Shout 26, Battle Orders 32 and
    // Battle Command 51; the installed state rows resolve the drawing (`barbarian_warcries::Assets::state_source`).
    matches!((unit_type, state), (0, 26 | 32 | 51 | 94 | 95 | 158))
}

/// [`witnessed`], plus Whirlwind 174 on other players. The local hero's Whirlwind overlay starts with its
/// cast (`classfx` start release), so its state 174 is not drawn twice.
pub fn witnessed_for(recipient: Recipient, state: u16) -> bool {
    witnessed(recipient.unit().0, state) || (state == 174 && matches!(recipient, Recipient::OtherPlayer { .. }))
        || (matches!(recipient, Recipient::Monster { .. }) && monster_state(state))
}

/// The Barbarian buff & debuff states drawn on monsters/allies (states.txt *ID on host 3.3.93847):
/// Shout 26, Battle Orders 32, Battle Command 51 (allied mercs & summons receiving Barbarian or Call to Arms warcries),
/// plus Taunt 27, Terror 56 (Howl / Grim Ward), and Battle Cry 89. `D2R_BARB_MONSTER_STATES=0` leaves them out.
pub fn monster_state(state: u16) -> bool {
    matches!(state, 26 | 27 | 32 | 51 | 56 | 89) && monster_states_on()
}

/// `D2R_BARB_MONSTER_STATES=0` turns the monster debuff state overlays off.
pub fn monster_states_on() -> bool {
    !std::env::var("D2R_BARB_MONSTER_STATES").is_ok_and(|v| v.trim() == "0")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Activation {
    pub recipient: Recipient,
    pub state: u16,
    /// Stable through repeat sets and replacement baselines that keep the state.
    pub revision: u64,
}

/// Ordered, one-shot events share the frame's assignment checks, independently of
/// the warcry state set. Bind Demon names the original monster (server id and spawn).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WarlockAction {
    BlastApplied { psychic_ward_blvl: Option<u8> },
    BlastRemoved,
    WardApplied,
    ConsumeApplied,
    HexApplied { state: u16 },
    BindOpened { target: u64 },
    /// One confirmed detonation on this particular summon and spawn.
    BloodBoil { target: u64 },
}

impl WarlockAction {
    /// A shared application claim stays in the live snapshot until this layer
    /// leaves its exact recipient. Losing the claim retires the rendered layer.
    pub fn applied_state(self) -> Option<u16> {
        match self {
            Self::BlastApplied { .. } => Some(221),
            Self::WardApplied => Some(206),
            Self::ConsumeApplied => Some(208),
            Self::HexApplied { state } => Some(state),
            Self::BlastRemoved | Self::BindOpened { .. } | Self::BloodBoil { .. } => None,
        }
    }
}

/// Snapshot clones share one delivery claim. The receive owner can revoke a
/// queued command on death, reassignment or unload before a stale frame takes it.
#[derive(Clone, Debug)]
pub struct WarlockCommand {
    pub owner: Recipient,
    pub action: WarlockAction,
    pub received: std::time::Instant,
    pending: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl PartialEq for WarlockCommand {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.pending, &other.pending)
    }
}
impl Eq for WarlockCommand {}

impl WarlockCommand {
    pub fn new(owner: Recipient, action: WarlockAction, received: std::time::Instant) -> Self {
        Self { owner, action, received, pending: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)) }
    }

    pub fn pending(&self) -> bool {
        self.pending.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn take(&self) -> bool {
        self.pending.swap(false, std::sync::atomic::Ordering::AcqRel)
    }
}

/// Complete recipient facts and the independent live local assignment for this frame.
pub struct Frame<'a> {
    pub active: &'a [Activation],
    pub local: Option<(u32, u64)>,
    pub peers_current: bool,
    pub warlock: Option<&'a [WarlockCommand]>,
}

type Key = (Recipient, u16);

impl Activation {
    fn key(self) -> Key {
        (self.recipient, self.state)
    }
}

pub enum Update<'a> {
    Set(u16),
    Clear(u16),
    Baseline(&'a [u16]),
    /// A framed message with a trusted unit header failed strict decoding.
    /// The identified state, or the whole unit baseline, loses visual custody.
    Withhold(Option<u16>),
}

#[derive(Default)]
pub struct Feed {
    active: BTreeMap<Key, Activation>,
    revision: u64,
}

impl Feed {
    /// Apply in receive order. Resolve `current` against the live registry at this
    /// step, including its liveness and generation. Never infer it from a draw.
    pub fn observe(&mut self, unit: (u8, u32), current: Option<Recipient>, update: Update<'_>) {
        let Some(recipient) = current.filter(|owner| owner.unit() == unit) else {
            return;
        };
        match update {
            Update::Set(state) => self.set(recipient, state),
            Update::Clear(state) | Update::Withhold(Some(state)) => {
                self.active.remove(&(recipient, state));
            }
            Update::Baseline(states) => {
                self.active
                    .retain(|&(owner, state), _| owner != recipient || states.contains(&state));
                for &state in states {
                    self.set(recipient, state);
                }
            }
            Update::Withhold(None) => self.retire(recipient),
        }
    }

    fn set(&mut self, recipient: Recipient, state: u16) {
        if witnessed_for(recipient, state) {
            self.active.entry((recipient, state)).or_insert_with(|| {
                self.revision += 1;
                Activation {
                    recipient,
                    state,
                    revision: self.revision,
                }
            });
        }
    }

    pub fn retire(&mut self, recipient: Recipient) {
        self.active.retain(|&(owner, _), _| owner != recipient);
    }

    /// Retire old assignments on ordered lifecycle edges and before publication.
    pub fn retain_current(&mut self, mut current: impl FnMut(Recipient) -> bool) {
        self.active.retain(|&(owner, _), _| current(owner));
    }

    pub fn reset(&mut self) {
        self.active.clear();
    }

    pub fn snapshot(&self) -> impl Iterator<Item = Activation> + '_ {
        self.active.values().copied()
    }
}

/// Adapter to the existing installed state renderer. The pose lookup must validate
/// the drawn assignment independently of the snapshot's recipient identity.
pub trait Draw {
    type Pose: Copy;

    fn pose(&self, recipient: Recipient) -> Option<Self::Pose>;
    fn start(
        &mut self,
        activation: Activation,
        draw_revision: u64,
        pose: Self::Pose,
        play_onset: bool,
    ) -> bool;
    fn follow(&mut self, recipient: Recipient, pose: Self::Pose);
    fn retire(&mut self, activation: Activation, draw_revision: u64);
    /// The drawn pass of a looping state ended, so the consumer replays it (no onset).
    fn replay_due(&self, _activation: Activation, _draw_revision: u64) -> bool {
        false
    }
}

struct Slot {
    activation: Activation,
    draw_revision: Option<u64>,
    shown: bool,
}

impl Slot {
    fn hide(&mut self, draw: &mut impl Draw) {
        if let Some(revision) = self.draw_revision.take() {
            draw.retire(self.activation, revision);
        }
    }
}

#[derive(Default)]
pub struct Consumer {
    slots: BTreeMap<Key, Slot>,
    draw_revision: u64,
}

impl Consumer {
    /// Reconcile the latest complete projection for the open world. Short states
    /// which applied and cleared before this draw leave no active presentation.
    pub fn sync(&mut self, snapshot: &[Activation], draw: &mut impl Draw) {
        let confirmed: BTreeMap<_, _> = snapshot.iter().copied().map(|a| (a.key(), a)).collect();
        self.slots.retain(|key, slot| {
            let current = confirmed.get(key) == Some(&slot.activation);
            if !current {
                slot.hide(draw);
            }
            current
        });

        let mut poses = BTreeMap::new();
        let mut following = BTreeSet::new();
        for (key, activation) in confirmed {
            let slot = self.slots.entry(key).or_insert(Slot {
                activation,
                draw_revision: None,
                shown: false,
            });
            let recipient = activation.recipient;
            let pose = *poses
                .entry(recipient)
                .or_insert_with(|| draw.pose(recipient));
            let Some(pose) = pose else {
                slot.hide(draw);
                continue;
            };
            // A classic type-3 state overlay loops until the state is removed.
            if slot.draw_revision.is_some_and(|revision| draw.replay_due(activation, revision)) {
                slot.hide(draw);
            }
            if slot.draw_revision.is_none() {
                self.draw_revision += 1;
                if draw.start(activation, self.draw_revision, pose, !slot.shown) {
                    slot.draw_revision = Some(self.draw_revision);
                    slot.shown = true;
                }
            }
            if slot.draw_revision.is_some() && following.insert(recipient) {
                draw.follow(recipient, pose);
            }
        }
    }

    /// A bind whose emission never reached the scene can retry its original onset.
    pub fn withhold_start(
        &mut self, activation: Activation, revision: u64, onset: bool, draw: &mut impl Draw,
    ) {
        if let Some(slot) = self.slots.get_mut(&activation.key())
            && slot.activation == activation && slot.draw_revision == Some(revision)
        {
            slot.hide(draw);
            slot.shown &= !onset;
        }
    }

    /// Release active layers while the current world cannot draw.
    pub fn hide(&mut self, draw: &mut impl Draw) {
        for slot in self.slots.values_mut() {
            slot.hide(draw);
        }
    }

    /// Release this world's layers and forget its activation history.
    pub fn reset(&mut self, draw: &mut impl Draw) {
        self.hide(draw);
        self.slots.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whirlwind 174 draws on other players only; the local hero's overlay starts with its cast.
    #[test]
    fn whirlwind_state_on_other_players_only() {
        let other = Recipient::OtherPlayer { id: 2, generation: 1 };
        let local = Recipient::Local { id: 1, assignment: 1 };
        assert!(witnessed_for(other, 174));
        assert!(!witnessed_for(local, 174));
        assert!(witnessed_for(local, 32) && witnessed_for(other, 94));
        let monster = Recipient::Monster { id: 9, spawn: 3 };
        assert!(witnessed_for(monster, 26) && witnessed_for(monster, 32) && witnessed_for(monster, 51));
        assert!(witnessed_for(monster, 27) && witnessed_for(monster, 56) && witnessed_for(monster, 89));
        assert!(!witnessed_for(local, 27) && !witnessed_for(other, 89) && !witnessed_for(monster, 94) && !witnessed_for(monster, 174));
        let mut feed = Feed::default();
        feed.observe((0, 2), Some(other), Update::Set(174));
        feed.observe((0, 1), Some(local), Update::Set(174));
        assert_eq!(feed.snapshot().map(|a| (a.recipient, a.state)).collect::<Vec<_>>(), [(other, 174)]);
    }

    /// A looping state's drawn pass that ended is replayed without its onset; a held pass is not.
    #[test]
    fn monster_state_overlay_replays_each_pass() {
        struct Fake { starts: Vec<(u64, bool)>, retired: Vec<u64>, due: bool }
        impl Draw for Fake {
            type Pose = ();
            fn pose(&self, _: Recipient) -> Option<()> { Some(()) }
            fn start(&mut self, _: Activation, revision: u64, _: (), onset: bool) -> bool { self.starts.push((revision, onset)); true }
            fn follow(&mut self, _: Recipient, _: ()) {}
            fn retire(&mut self, _: Activation, revision: u64) { self.retired.push(revision); }
            fn replay_due(&self, _: Activation, _: u64) -> bool { self.due }
        }
        let monster = Recipient::Monster { id: 19, spawn: 1 };
        let taunt = [Activation { recipient: monster, state: 27, revision: 1 }];
        let (mut consumer, mut draw) = (Consumer::default(), Fake { starts: Vec::new(), retired: Vec::new(), due: false });
        consumer.sync(&taunt, &mut draw);
        consumer.sync(&taunt, &mut draw);
        assert_eq!((draw.starts.as_slice(), draw.retired.as_slice()), ([(1, true)].as_slice(), [].as_slice()));
        draw.due = true;
        consumer.sync(&taunt, &mut draw);
        assert_eq!((draw.starts.as_slice(), draw.retired.as_slice()), ([(1, true), (2, false)].as_slice(), [1].as_slice()));
    }
}
