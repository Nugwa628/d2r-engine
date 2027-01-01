//! Dispatch live native events on the frame thread, after player roots and monster staging.
use std::collections::VecDeque;
use std::time::Instant;

use super::{Scene, other_casts};
use crate::map_external_units::{self as external, ExternalUnits, with_external_units};
use crate::map_particles::cast::{WarlockEvent, confirmed_warlock, warlock_hex::Hex};
use crate::map_units::UnitMode;
use crate::world_frame::{
    OtherPlayer, OtherPlayerPose, WorldUnitCommand,
    warcry_recipients::{Frame, Recipient, WarlockAction, WarlockCommand},
};

pub(super) mod strikes;

pub(super) fn drawn_target(key: u64) -> Option<[f32; 3]> {
    with_external_units(|units| staged_target(units, key))
}

fn staged_target(units: &ExternalUnits, key: u64) -> Option<[f32; 3]> {
    let unit = units.get(key)?;
    let hidden = external::hidden_by_invis(
        units.state_flags(key),
        external::invis_body_on() && external::monster_states_on(),
    );
    (!hidden
        && unit.facing.is_some()
        && !matches!(unit.mode, UnitMode::Death | UnitMode::Dead)
        && unit.pos.iter().all(|v| v.is_finite()))
    .then_some(unit.pos)
}

// Match the receive side's bounded history of pre-conversion monster identities.
const REMOVED_LIMIT: usize = 256;

/// Per scene. Actor commands may reach the host one or more frames before the
/// independent success snapshot. Only remember roots from a negotiated stage.
#[derive(Default)]
pub(super) struct Targets {
    staged_at: Option<Instant>,
    removed: VecDeque<(Instant, u64, [f32; 3])>,
}

impl Targets {
    pub(super) fn reset(&mut self) {
        self.removed.clear();
        // The external store may still contain the previous world's units.
        self.staged_at = None;
    }

    /// Called in supplier order before the next unit stage prunes the store.
    pub(super) fn observe(&mut self, command: &WorldUnitCommand, drawn: impl FnOnce(u64) -> Option<[f32; 3]>) {
        match command {
            WorldUnitCommand::Reset => self.reset(),
            WorldUnitCommand::Remove { server_id, generation } => {
                let Some(at) = self.staged_at else { return };
                let Some(key) = crate::world_frame::server_key(*generation, *server_id) else {
                    return;
                };
                let Some(root) = drawn(key) else { return };
                if self.removed.iter().any(|&(_, old, _)| old == key) {
                    return;
                }
                if self.removed.len() == REMOVED_LIMIT {
                    self.removed.pop_front();
                }
                self.removed.push_back((at, key, root));
            }
            _ => {}
        }
    }

    pub(super) fn before_stage(
        &mut self,
        commands: Option<&[WarlockCommand]>,
        now: Instant,
        drawn: impl Fn(u64) -> Option<[f32; 3]>,
    ) -> Vec<(u64, [f32; 3])> {
        let Some(commands) = commands else {
            self.reset();
            return Vec::new();
        };
        // Age from the last draw, never from a later removal or repeated snapshot.
        let fresh = |at| now.saturating_duration_since(at).as_secs_f32() <= other_casts::WAIT_S;
        while self.removed.front().is_some_and(|&(at, _, _)| !fresh(at)) {
            self.removed.pop_front();
        }
        if !self.staged_at.replace(now).is_some_and(fresh) {
            return Vec::new();
        }
        commands
            .iter()
            .filter(|c| c.pending())
            .filter_map(|c| {
                let WarlockAction::BindOpened { target } = c.action else {
                    return None;
                };
                let root = drawn(target).or_else(|| {
                    self.removed
                        .iter()
                        .rev()
                        .find(|(_, key, _)| *key == target)
                        .map(|p| p.2)
                })?;
                Some((target, root))
            })
            .collect()
    }
}

fn owner_generation(
    input: &Frame<'_>,
    owner: Recipient,
    local: Option<u32>,
    players: &[OtherPlayer],
    local_on: bool,
    remote_on: bool,
) -> Option<u32> {
    let (id, generation) = match owner {
        Recipient::Local { id, assignment }
            if local_on && local == Some(id) && input.local == Some((id, assignment)) =>
        {
            (id, 0)
        }
        Recipient::OtherPlayer { id, generation }
            if remote_on
                && input.peers_current
                && generation != 0
                && input.local.is_none_or(|(hero, _)| hero != id) =>
        {
            (id, generation)
        }
        _ => return None,
    };
    players
        .iter()
        .any(|p| {
            p.id == id
                && p.generation == generation
                && p.class == 7
                && p.corpse_of.is_none()
                && !matches!(p.pose, OtherPlayerPose::Death | OtherPlayerPose::Dead)
        })
        .then_some(generation)
}

fn resolve(
    action: WarlockAction,
    current: impl FnOnce(u64) -> Option<[f32; 3]>,
    prior: &[(u64, [f32; 3])],
) -> Option<WarlockEvent> {
    Some(match action {
        WarlockAction::BlastApplied { psychic_ward_blvl } => {
            WarlockEvent::EldritchBlastApplied { psychic_ward_blvl }
        }
        WarlockAction::WardApplied => WarlockEvent::PsychicWardApplied,
        WarlockAction::ConsumeApplied => WarlockEvent::ConsumeApplied,
        WarlockAction::HexApplied { state } => WarlockEvent::HexApplied(Hex::from_state(state)?),
        WarlockAction::BlastRemoved => WarlockEvent::EldritchBlastRemoved,
        // A detonation must still have its own live demon. Only Bind can use
        // a last position captured before the target left the scene.
        WarlockAction::BloodBoil { target } => WarlockEvent::BloodBoil { target: current(target)? },
        WarlockAction::BindOpened { target } => {
            let at = current(target).or_else(|| prior.iter().find(|(key, _)| *key == target).map(|p| p.1))?;
            WarlockEvent::BindDemonOpened { target: at }
        }
    })
}

#[derive(Default)]
pub(super) struct Draw {
    active: Vec<WarlockCommand>,
    // Bind is a one-shot caster overlay. Its command and converted monster may
    // both disappear immediately. Only the exact caster owns its remaining life.
    openings: Vec<(u64, Recipient)>,
}

fn retain_openings<T>(
    openings: &mut Vec<(u64, Recipient)>,
    effects: &mut [T],
    current: impl Fn(Recipient) -> bool,
    live: impl Fn(&T, u64) -> bool,
    retire: impl Fn(&mut T),
) {
    openings.retain(|&(key, owner)| {
        let Some(fx) = effects.iter_mut().find(|fx| live(fx, key)) else {
            return false; // The instance expired or already left the scene.
        };
        if current(owner) {
            return true;
        }
        // Following uses the numeric player id. Stop before a replacement
        // with that id can supply its transform to the previous opening.
        retire(fx);
        false
    });
}

impl Draw {
    fn sync_openings(&mut self, scene: &mut Scene, current: impl Fn(Recipient) -> bool) {
        retain_openings(
            &mut self.openings,
            &mut scene.p_streamer.casts,
            current,
            |fx, key| fx.serial() == key && !fx.report.finished,
            |fx| fx.hard_kill(),
        );
    }

    pub(super) fn clear_openings(&mut self, scene: &mut Scene) {
        self.sync_openings(scene, |_| false);
    }

    pub(super) fn deliver(
        &mut self,
        scene: &mut Scene,
        input: Option<&Frame<'_>>,
        local: Option<u32>,
        players: &[OtherPlayer],
        prior: &[(u64, [f32; 3])],
        now: Instant,
    ) {
        let commands = input.and_then(|frame| frame.warlock).unwrap_or_default();
        if self.active.is_empty() && self.openings.is_empty() && commands.is_empty() {
            return;
        }
        let local_on = other_casts::local_on();
        let remote_on = other_casts::on();
        let generation = |owner| {
            let frame = input.filter(|f| f.warlock.is_some())?;
            owner_generation(frame, owner, local, players, local_on, remote_on)
        };
        self.sync_openings(scene, |owner| generation(owner).is_some());
        let actors = scene.others.as_ref();
        let mut opened = Vec::new();
        self.dispatch(
            commands,
            now,
            generation,
            |player, generation| {
                actors.is_some_and(|a| {
                    a.unit_overlay_pose(player, generation).is_some() && a.cast_anchor(player).is_some()
                })
            },
            |action| resolve(action, drawn_target, prior),
            |owner, event| {
                let player = owner.unit().1;
                let before = scene.p_streamer.casts.len();
                if let Err(error) = confirmed_warlock(&mut scene.p_streamer, player, event) {
                    eprintln!("world: confirmed Warlock effect for {player}: {error}");
                    return false;
                }
                // A successful Bind appends exactly one caster instance.
                if matches!(event, WarlockEvent::BindDemonOpened { .. })
                    && let Some(fx) = scene.p_streamer.casts.get(before)
                {
                    opened.push((fx.serial(), owner));
                }
                true
            },
        );
        self.openings.extend(opened);
    }

    fn dispatch(
        &mut self,
        commands: &[WarlockCommand],
        now: Instant,
        generation: impl Fn(Recipient) -> Option<u32>,
        drawn: impl Fn(u32, u32) -> bool,
        resolve: impl Fn(WarlockAction) -> Option<WarlockEvent>,
        mut emit: impl FnMut(Recipient, WarlockEvent) -> bool,
    ) {
        // Cleanup precedes id reuse and doesn't need the departing actor's root.
        self.active.retain(|old| {
            if commands.contains(old) && generation(old.owner).is_some() {
                return true;
            }
            let removal = match old.action {
                WarlockAction::WardApplied => WarlockEvent::PsychicWardRemoved,
                WarlockAction::ConsumeApplied => WarlockEvent::ConsumeRemoved,
                WarlockAction::HexApplied { state } => {
                    let Some(hex) = Hex::from_state(state) else { return false };
                    WarlockEvent::HexRemoved(hex)
                }
                WarlockAction::BlastApplied { .. } => {
                    // Only Blast has a separate explicit removal command.
                    if let Some(off) = commands.iter().find(|e| {
                        e.owner == old.owner && e.pending() && e.action == WarlockAction::BlastRemoved
                    }) {
                        off.take();
                    }
                    WarlockEvent::EldritchBlastRemoved
                }
                WarlockAction::BlastRemoved | WarlockAction::BindOpened { .. } | WarlockAction::BloodBoil { .. } => return false,
            };
            emit(old.owner, removal);
            false
        });
        for command in commands {
            // Only the first accepted world frame can present a live command. A later
            // draw, scene reopen or re-enabled switch cannot replay a withheld event.
            if !command.take() {
                continue;
            }
            let Some(generation) = generation(command.owner) else {
                continue;
            };
            let player = command.owner.unit().1;
            if !matches!(command.action, WarlockAction::BlastRemoved)
                && (now.saturating_duration_since(command.received).as_secs_f32() > other_casts::WAIT_S
                    || !drawn(player, generation))
            {
                continue;
            }
            let Some(event) = resolve(command.action) else { continue };
            if emit(command.owner, event) && command.action.applied_state().is_some() {
                self.active.push(command.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locomotion::HeroMotion;
    use crate::world_frame::server_key;

    mod actor_owner;

    const ME: Recipient = Recipient::Local { id: 8, assignment: 4 };
    const PEER: Recipient = Recipient::OtherPlayer { id: 9, generation: 3 };

    fn player(id: u32, generation: u32) -> OtherPlayer {
        OtherPlayer {
            id,
            generation,
            class: 7,
            ground_hd: [1., 2.],
            worn: vec![],
            corpse_of: None,
            pose: OtherPlayerPose::Loco(HeroMotion {
                mode: Default::default(),
                rate: 1.,
            }),
        }
    }

    #[test]
    fn native_warlock_owner_gate_checks_assignment_life_class_and_independent_switches() {
        let mut frame = Frame {
            active: &[],
            local: Some((8, 4)),
            peers_current: true,
            warlock: Some(&[]),
        };
        let mut players = [player(8, 0), player(9, 3)];
        let check = |frame: &Frame<'_>, players: &[OtherPlayer], owner, local, remote| {
            owner_generation(frame, owner, Some(8), players, local, remote)
        };
        assert_eq!(check(&frame, &players, ME, true, false), Some(0));
        assert_eq!(check(&frame, &players, PEER, false, true), Some(3));
        assert_eq!(check(&frame, &players, ME, false, true), None);
        assert_eq!(check(&frame, &players, PEER, true, false), None);
        frame.local = Some((8, 5));
        assert_eq!(check(&frame, &players, ME, true, true), None);
        frame.peers_current = false;
        assert_eq!(check(&frame, &players, PEER, true, true), None);
        frame.peers_current = true;
        for invalid in [
            player(9, 4),
            OtherPlayer {
                class: 6,
                ..player(9, 3)
            },
            OtherPlayer {
                pose: OtherPlayerPose::Death,
                ..player(9, 3)
            },
            OtherPlayer {
                pose: OtherPlayerPose::Dead,
                ..player(9, 3)
            },
            OtherPlayer {
                corpse_of: Some(12),
                ..player(9, 3)
            },
        ] {
            players[1] = invalid;
            assert_eq!(check(&frame, &players, PEER, true, true), None);
        }
    }

    #[test]
    fn native_warlock_blood_boil_uses_only_the_live_confirmed_spawn_once() {
        let now = Instant::now();
        let key = server_key(4, 17).unwrap();
        let next = server_key(5, 17).unwrap();
        let second = server_key(1, 21).unwrap();
        let at = [11., 2., 14.];
        let other = [3., 1., 9.];
        let action = WarlockAction::BloodBoil { target: key };
        assert_eq!(action.applied_state(), None);
        assert_eq!(resolve(action, |k| (k == next).then_some(other), &[(key, at)]), None);
        for owner in [ME, PEER] {
            let commands = [
                WarlockCommand::new(owner, action, now),
                WarlockCommand::new(owner, WarlockAction::BloodBoil { target: second }, now),
            ];
            let mut draw = Draw::default();
            let mut seen = Vec::new();
            for batch in [commands.clone(), commands] {
                draw.dispatch(
                    &batch,
                    now,
                    |r| (r == owner).then_some(3),
                    |id, g| (id, g) == (owner.unit().1, 3),
                    |a| resolve(a, |k| match k {
                        k if k == key => Some(at),
                        k if k == second => Some(other),
                        _ => None,
                    }, &[]),
                    |r, event| {
                        seen.push((r, event));
                        true
                    },
                );
            }
            assert!(draw.active.is_empty());
            assert_eq!(seen, [
                (owner, WarlockEvent::BloodBoil { target: at }),
                (owner, WarlockEvent::BloodBoil { target: other }),
            ]);
        }
    }

    #[test]
    fn native_warlock_bind_uses_only_exact_drawn_spawn_once() {
        let key = server_key(4, 17).unwrap();
        let other = server_key(5, 17).unwrap();
        let action = WarlockAction::BindOpened { target: key };
        let at = [11., 2., 14.];
        assert_eq!(resolve(action, |_| None, &[(other, at)]), None);
        let opened = WarlockEvent::BindDemonOpened { target: at };
        assert_eq!(
            resolve(action, |k| (k == key).then_some(at), &[(key, [0.; 3])]),
            Some(opened)
        );
        let now = Instant::now();
        let command = WarlockCommand::new(PEER, action, now);
        let mut seen = Vec::new();
        for commands in [[command.clone()], [command]] {
            Draw::default().dispatch(
                &commands,
                now,
                |_| Some(3),
                |id, g| (id, g) == (9, 3),
                |a| resolve(a, |_| None, &[(key, at)]),
                |owner, event| {
                    seen.push((owner.unit().1, event));
                    true
                },
            );
        }
        assert_eq!(seen, [(9, opened)]);
    }

    #[test]
    fn native_retire_bind_same_batch_and_split_frames_keep_the_original_drawn_spawn() {
        use crate::world_frame::{KindReady, WorldUnit, WorldUnits};
        use std::time::Duration;

        let spawn = |generation, x| {
            WorldUnitCommand::Spawn(WorldUnit {
                server_id: 17,
                generation,
                monstats: "fallen1".into(),
                entity_path: "data/hd/character/enemy/fallen1.json".into(),
                ground_xz: [x, 200.],
                destination_xz: None,
                speed_xz: None,
                facing: Some(0.),
                monmode: 1,
                corpse_hidden: false,
                mode_token: 0,
                skill: None,
                life: 1.,
                hit_class: None,
                ghostly_mode: None,
                parts: None,
                color_shift: None,
                frozen: false,
                shattered: false,
            })
        };
        let stage = |units: &WorldUnits, store: &mut ExternalUnits| {
            units.stage(0., &|_, _| KindReady::Ready, &|_, _| Some(3.), store);
        };
        let key = server_key(4, 17).unwrap();
        let replacement = server_key(5, 17).unwrap();
        for split in [false, true] {
            let now = Instant::now();
            let mut units = WorldUnits::default();
            let mut store = ExternalUnits::default();
            let mut targets = Targets::default();
            let mut draw = Draw::default();
            units.apply(vec![spawn(4, 100.)], 0.);
            targets.before_stage(Some(&[]), now, |_| None);
            stage(&units, &mut store);
            let original = staged_target(&store, key).unwrap();
            let changes = vec![
                WorldUnitCommand::Remove {
                    server_id: 17,
                    generation: 4,
                },
                spawn(5, 300.),
            ];
            for change in &changes {
                targets.observe(change, |key| staged_target(&store, key));
            }
            assert_eq!(units.apply(changes, 0.).removed, 1);
            if split {
                // A snapshot without the success already drained the actor inbox.
                targets.before_stage(Some(&[]), now + Duration::from_millis(10), |k| staged_target(&store, k));
                stage(&units, &mut store);
                assert!(store.get(key).is_none());
                targets.before_stage(Some(&[]), now + Duration::from_millis(20), |k| staged_target(&store, k));
                stage(&units, &mut store);
            }
            let commands = [WarlockCommand::new(
                PEER,
                WarlockAction::BindOpened { target: key },
                now,
            )];
            let mut emitted = Vec::new();
            for ms in [30, 40] {
                let frame = now + Duration::from_millis(ms);
                let prior = targets.before_stage(Some(&commands), frame, |k| staged_target(&store, k));
                stage(&units, &mut store);
                assert!(store.get(key).is_none());
                assert_ne!(staged_target(&store, replacement).unwrap(), original);
                draw.dispatch(
                    &commands,
                    frame,
                    |_| Some(3),
                    |_, _| true,
                    |a| resolve(a, |k| staged_target(&store, k), &prior),
                    |owner, event| {
                        emitted.push((owner.unit().1, event));
                        true
                    },
                );
            }
            assert_eq!(
                emitted,
                [(9, WarlockEvent::BindDemonOpened { target: original })],
                "split={split}"
            );
        }
    }

    #[test]
    fn native_retire_cache_expires_from_draw_and_bounds_exact_keys() {
        use std::time::Duration;

        let now = Instant::now();
        let mut targets = Targets::default();
        targets.before_stage(Some(&[]), now, |_| None);
        let removed = |generation| WorldUnitCommand::Remove {
            server_id: 17,
            generation,
        };
        let command = |generation| {
            WarlockCommand::new(
                PEER,
                WarlockAction::BindOpened {
                    target: server_key(generation, 17).unwrap(),
                },
                now,
            )
        };
        let last = REMOVED_LIMIT as u32 + 1;
        for generation in 1..=last {
            targets.observe(&removed(generation), |_| Some([1.; 3]));
        }
        targets.observe(&removed(last), |_| Some([2.; 3]));
        targets.observe(&removed(last + 1), |_| None);
        targets.observe(&removed(1 << 30), |_| panic!("invalid generation"));
        assert_eq!(targets.removed.len(), REMOVED_LIMIT);
        let commands = [command(1), command(last), command(last + 1)];
        let limit = Duration::from_secs_f32(other_casts::WAIT_S);
        let prior = targets.before_stage(Some(&commands), now + limit, |_| None);
        assert_eq!(prior, [(server_key(last, 17).unwrap(), [1.; 3])]);
        let expired = targets.before_stage(Some(&commands), now + limit + Duration::from_millis(1), |_| None);
        assert!(expired.is_empty() && targets.removed.is_empty());
    }

    #[test]
    fn native_retire_world_session_and_capability_loss_invalidate_even_before_store_prune() {
        let now = Instant::now();
        let remove = WorldUnitCommand::Remove {
            server_id: 17,
            generation: 4,
        };
        let target = server_key(4, 17).unwrap();
        let commands = [WarlockCommand::new(PEER, WarlockAction::BindOpened { target }, now)];
        let stale = |_| Some([1.; 3]);
        for reason in ["actor reset", "host reset", "no negotiated frame"] {
            let mut targets = Targets::default();
            targets.before_stage(Some(&[]), now, stale);
            targets.observe(&remove, stale);
            assert_eq!(targets.removed.len(), 1);
            match reason {
                "actor reset" => targets.observe(&WorldUnitCommand::Reset, stale),
                "host reset" => targets.reset(),
                _ => {
                    targets.before_stage(None, now, stale);
                }
            }
            // Even an identical GUID and spawn can belong to a different game.
            targets.observe(&remove, |_| panic!("old store after {reason}"));
            assert!(targets.before_stage(Some(&commands), now, stale).is_empty(), "{reason}");
            assert!(
                targets.before_stage(Some(&commands), now, |_| None).is_empty(),
                "{reason}"
            );
            assert!(targets.removed.is_empty());
        }
    }

    #[test]
    fn native_bind_openings_end_with_exact_caster_even_after_command_drain() {
        let now = Instant::now();
        let mut draw = Draw::default();
        let mut frame = Frame {
            active: &[],
            local: Some((8, 4)),
            peers_current: true,
            warlock: Some(&[]),
        };
        let mut players = [player(8, 0), player(9, 3)];
        let target = server_key(4, 17).unwrap();
        let commands = [ME, PEER, PEER].map(|owner| {
            WarlockCommand::new(owner, WarlockAction::BindOpened { target }, now)
        });
        let mut opened = Vec::new();
        draw.dispatch(
            &commands,
            now,
            |owner| owner_generation(&frame, owner, Some(8), &players, true, true),
            |_, _| true,
            |action| resolve(action, |_| None, &[(target, [1.; 3])]),
            |owner, event| {
                assert!(matches!(event, WarlockEvent::BindDemonOpened { .. }));
                opened.push((10 + opened.len() as u64, owner));
                true
            },
        );
        assert!(commands.iter().all(|c| !c.pending()));
        assert!(draw.active.is_empty());
        assert_eq!(opened, [(10, ME), (11, PEER), (12, PEER)]);

        // A missing target or a drained command is normal after conversion.
        // Serial 90 is unrelated and must survive every cleanup.
        let mut effects = [(90, false), (12, false), (10, false), (11, false)];
        let sync = |entries: &mut Vec<(u64, Recipient)>, effects: &mut [(u64, bool)],
                    input: &Frame<'_>, players: &[OtherPlayer]| {
            retain_openings(
                entries, effects,
                |owner| owner_generation(input, owner, Some(8), players, true, true).is_some(),
                |fx, key| fx.0 == key && !fx.1, |fx| fx.1 = true,
            );
        };
        sync(&mut opened, &mut effects, &frame, &players);
        assert!(effects.iter().all(|fx| !fx.1));
        players[1] = player(9, 4);
        sync(&mut opened, &mut effects, &frame, &players);
        assert_eq!(opened, [(10, ME)]);
        assert_eq!(effects, [(90, false), (12, true), (10, false), (11, true)]);
        frame.local = Some((8, 5));
        sync(&mut opened, &mut effects, &frame, &players);
        assert!(opened.is_empty());
        assert!(effects[2].1 && !effects[0].1);
    }

    #[test]
    fn native_bind_openings_forget_expired_serials_and_clear_without_an_owner_root() {
        let mut openings = vec![(10, ME), (11, PEER), (12, PEER)];
        let mut effects = [(11, 0), (12, 0), (10, 0)];
        retain_openings(
            &mut openings, &mut effects, |_| true,
            |fx, key| fx.0 == key && key != 10, |fx| fx.1 += 1,
        );
        assert_eq!(openings, [(11, PEER), (12, PEER)]);
        // Neither the expired serial nor any other effect belongs to this reset.
        for _ in 0..2 {
            retain_openings(&mut openings, &mut effects, |_| false, |fx, key| fx.0 == key, |fx| fx.1 += 1);
        }
        assert!(openings.is_empty());
        assert_eq!(effects, [(11, 1), (12, 1), (10, 0)]);
    }

    #[test]
    fn native_warlock_consume_replaces_only_the_confirmed_owner_layer() {
        use WarlockEvent::*;
        let now = Instant::now();
        let consume = |owner| WarlockCommand::new(owner, WarlockAction::ConsumeApplied, now);
        let ward = WarlockCommand::new(ME, WarlockAction::WardApplied, now);
        let peer = consume(PEER);
        let mut draw = Draw::default();
        let mut seen = Vec::new();
        let mut step = |commands: &[WarlockCommand], peer_current: bool, visible: bool| {
            draw.dispatch(
                commands,
                now,
                |owner| if owner == ME { Some(0) } else { peer_current.then_some(3) },
                |_, _| visible,
                |a| resolve(a, |_| panic!("Consume must not look up a monster"), &[]),
                |owner, event| {
                    seen.push((owner.unit().1, event));
                    true
                },
            );
        };

        let first = [ward.clone(), consume(ME), peer.clone()];
        step(&first, true, true);
        step(&first, true, true);
        // Same player, new claim after Off and On in a single frame.
        let next = [ward, consume(ME), peer];
        step(&next, true, true);
        // Retire even without a current root. The peer's old claim cannot replay.
        step(&next, false, false);
        step(&next, true, true);
        step(&next[..1], true, false);
        step(&[], true, false);
        let hidden = [consume(ME)];
        step(&hidden, true, false);
        step(&hidden, true, true);
        step(&[], true, true);
        assert_eq!(
            seen,
            [
                (8, PsychicWardApplied),
                (8, ConsumeApplied),
                (9, ConsumeApplied),
                (8, ConsumeRemoved),
                (8, ConsumeApplied),
                (9, ConsumeRemoved),
                (8, ConsumeRemoved),
                (8, PsychicWardRemoved),
            ]
        );
    }

    #[test]
    fn native_warlock_layers_retire_before_replacement_without_replaying_other_holders() {
        use WarlockEvent::*;
        let now = Instant::now();
        let ward = |owner| WarlockCommand::new(owner, WarlockAction::WardApplied, now);
        let hex = Hex::from_state(200).unwrap();
        let burst = WarlockCommand::new(ME, WarlockAction::HexApplied { state: 200 }, now);
        let blast = WarlockCommand::new(ME, WarlockAction::BlastApplied { psychic_ward_blvl: Some(0) }, now);
        let local = ward(ME);
        let peer = ward(PEER);
        let mut draw = Draw::default();
        let mut seen = Vec::new();
        let mut step = |commands: &[WarlockCommand], peers: bool, drawn: bool| {
            draw.dispatch(
                commands,
                now,
                |owner| if owner == ME { Some(0) } else { peers.then_some(3) },
                |_, _| drawn,
                |a| resolve(a, |_| None, &[]),
                |owner, event| { seen.push((owner.unit().1, event)); true },
            );
        };
        let initial = [local, peer.clone(), burst.clone(), blast.clone()];
        step(&initial, true, true);
        step(&initial, true, true);
        // Off then On before the next scene frame produces a different claim.
        let renewed = [ward(ME), peer, burst, blast];
        step(&renewed, true, true);
        // Lost peer, then Hex omission. Ward and Blast remain independent.
        step(&renewed, false, true);
        step(&[renewed[0].clone(), renewed[3].clone()], false, true);
        step(&[], false, false);
        step(&initial, true, true);
        let blast_on = EldritchBlastApplied { psychic_ward_blvl: Some(0) };
        assert_eq!(seen, [
            (8, PsychicWardApplied), (9, PsychicWardApplied), (8, HexApplied(hex)), (8, blast_on),
            (8, PsychicWardRemoved), (8, PsychicWardApplied), (9, PsychicWardRemoved),
            (8, HexRemoved(hex)), (8, EldritchBlastRemoved), (8, PsychicWardRemoved),
        ]);
    }

    #[test]
    fn native_warlock_layers_retire_before_reusing_a_player_id() {
        use WarlockEvent::*;
        let now = Instant::now();
        let mut draw = Draw::default();
        let mut seen = Vec::new();
        let hex = Hex::from_state(202).unwrap();
        let commands = |generation| {
            let owner = Recipient::OtherPlayer { id: 9, generation };
            [
                WarlockCommand::new(owner, WarlockAction::WardApplied, now),
                WarlockCommand::new(owner, WarlockAction::HexApplied { state: 202 }, now),
            ]
        };
        let mut step = |commands: &[WarlockCommand], generation: u32| {
            draw.dispatch(
                commands,
                now,
                |owner| (owner.generation() == u64::from(generation)).then_some(generation),
                |player, g| (player, g) == (9, generation),
                |a| resolve(a, |_| None, &[]),
                |owner, event| { assert_eq!(owner.unit().1, 9); seen.push(event); true },
            );
        };
        let old = commands(3);
        let new = commands(4);
        step(&old, 3);
        step(&new, 4);
        step(&new, 4);
        step(&[], 4);
        step(&old, 4);
        assert_eq!(seen, [
            PsychicWardApplied, HexApplied(hex), PsychicWardRemoved, HexRemoved(hex),
            PsychicWardApplied, HexApplied(hex), PsychicWardRemoved, HexRemoved(hex),
        ]);
    }

    #[test]
    fn native_warlock_layers_withhold_invalid_hidden_or_expired_starts() {
        let now = Instant::now();
        let mut draw = Draw::default();
        for state in [198, 200, 202, 206, 199] {
            let action = if state == 206 { WarlockAction::WardApplied } else { WarlockAction::HexApplied { state } };
            for (ready, age) in [(false, 0), (true, 3), (true, 0)] {
                let command = WarlockCommand::new(PEER, action, now);
                let mut emitted = Vec::new();
                for (drawn, seconds) in [(ready, age), (true, 0)] {
                    draw.dispatch(
                        std::slice::from_ref(&command),
                        now + std::time::Duration::from_secs(seconds),
                        |_| Some(3),
                        |_, _| drawn,
                        |a| resolve(a, |_| None, &[]),
                        |owner, event| { emitted.push((owner.unit().1, event)); false },
                    );
                }
                assert!(draw.active.is_empty());
                assert!(!command.pending());
                let expected = if ready && age == 0 { resolve(action, |_| None, &[]) } else { None };
                assert_eq!(emitted, expected.map(|e| (9, e)).into_iter().collect::<Vec<_>>());
                assert_eq!(expected.is_some(), ready && age == 0 && state != 199);
            }
        }
    }

    #[test]
    fn native_warlock_blast_retires_on_off_or_lost_holder_and_rejects_stale_starts() {
        use WarlockEvent::{EldritchBlastApplied, EldritchBlastRemoved};
        let now = Instant::now();
        let applied = || {
            WarlockCommand::new(
                ME,
                WarlockAction::BlastApplied {
                    psychic_ward_blvl: Some(4),
                },
                now,
            )
        };
        let mut draw = Draw::default();
        let mut seen = Vec::new();
        let mut step = |commands: &[WarlockCommand], now, ready: bool| {
            draw.dispatch(
                commands,
                now,
                |_| Some(0),
                |_, _| ready,
                |a| resolve(a, |_| None, &[]),
                |owner, event| {
                    assert_eq!(owner.unit().1, 8);
                    seen.push(event);
                    true
                },
            );
        };
        let start = [applied()];
        step(&start, now, true);
        step(&start, now, true);
        step(&[WarlockCommand::new(ME, WarlockAction::BlastRemoved, now)], now, false);
        step(&[applied()], now, true);
        step(&[], now, false);
        step(&[applied()], now + std::time::Duration::from_secs(3), true);
        step(&[applied()], now, false);
        let on = EldritchBlastApplied {
            psychic_ward_blvl: Some(4),
        };
        assert_eq!(seen, [on, EldritchBlastRemoved, on, EldritchBlastRemoved]);
    }
}
