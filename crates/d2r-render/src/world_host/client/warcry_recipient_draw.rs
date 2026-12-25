//! Installed visual presentation of server-confirmed warcry recipient states.

use super::Scene;
use crate::classfx::barbarian_warcries::{Assets, OverlayHeight, Pose, States};
use crate::classfx::ring_presentation::RecipientFrame;
use crate::map_external_units::with_external_units;
use crate::map_particles::cast::bound_now;
use crate::map_units::UnitMode;
use crate::shapeshift::shape_key;
use crate::world_frame::unit_overlay::OverlayPose;
use crate::world_frame::warcry_recipients::{Activation, Consumer, Draw, Recipient, witnessed_for};
use crate::world_frame::{OtherPlayer, OtherPlayerPose};

/// Identity inputs for the completed actor sampling stage of the accepted frame.
pub(super) struct FrameActors<'a> {
    /// The live local assignment, matched to this frame's grounded local hero by the host.
    pub local: Option<(u32, u64)>,
    pub sampled_local: Option<u32>,
    /// The confirmed peer inputs passed to this frame's actor and form sampling.
    pub players: &'a [OtherPlayer],
}

impl FrameActors<'_> {
    fn pose(&self, scene: &Scene, recipient: Recipient) -> Option<Pose> {
        self.resolve(
            recipient,
            external_pose,
            |id, generation| scene.others.as_ref()?.unit_overlay_pose(id, generation),
            |id| scene.unit_overlay_local_pose(id),
        )
    }

    fn resolve(
        &self,
        recipient: Recipient,
        external: impl Fn(u64) -> Option<OverlayPose>,
        resident_player: impl Fn(u32, u32) -> Option<OverlayPose>,
        local_actor: impl Fn(u32) -> Option<OverlayPose>,
    ) -> Option<Pose> {
        // WorldUnits::stage removed prior shape keys before stage sampled this frame.
        let pose = match recipient {
            Recipient::Local { id, assignment } if self.local == Some((id, assignment)) => {
                external(shape_key(id))
                    .or_else(|| resident_player(id, 0))
                    .or_else(|| {
                        (self.sampled_local == Some(id))
                            .then(|| local_actor(id))
                            .flatten()
                    })
            }
            Recipient::OtherPlayer { id, generation } if generation != 0 => {
                if self.local.is_some_and(|(local, _)| local == id) {
                    return None;
                }
                self.players.iter().find(|p| {
                    p.id == id
                        && p.generation == generation
                        && p.corpse_of.is_none()
                        && !matches!(p.pose, OtherPlayerPose::Death | OtherPlayerPose::Dead)
                })?;
                external(shape_key(id)).or_else(|| resident_player(id, generation))
            }
            // Monster debuff states follow the live external unit (`external_pose` hides dying units).
            Recipient::Monster { id, spawn } => external(crate::world_frame::server_key(spawn, id)?),
            _ => None,
        }?;
        Some(Pose {
            world: pose.at,
            heading: pose.forward,
            overlay_height: OverlayHeight::Other,
        })
    }
}

/// The recipient's overlay.txt height column ([`OverlayHeight`]): players Height2, monsters their
/// monstats2 `OverlayHeight` (a monster of unknown class takes Height1, as for a missing monstats2 row).
fn overlay_height(recipient: Recipient, assets: Option<&Assets>) -> OverlayHeight {
    match recipient {
        Recipient::Local { .. } | Recipient::OtherPlayer { .. } => OverlayHeight::Player,
        Recipient::Monster { id, spawn } => crate::world_frame::server_key(spawn, id)
            .and_then(|key| with_external_units(|units| units.get(key).map(|unit| unit.monstats.clone())))
            .and_then(|class| assets?.monster_overlay_height(&class))
            .map_or(OverlayHeight::Other, OverlayHeight::Monster),
    }
}

fn external_pose(key: u64) -> Option<OverlayPose> {
    with_external_units(|units| {
        let unit = units.get(key)?;
        if matches!(unit.mode, UnitMode::Death | UnitMode::Dead) {
            return None;
        }
        OverlayPose::new(unit.pos, unit.facing?, true)
    })
}

/// One collection per admitted world, with installed data shared across its recipients.
#[derive(Default)]
pub(super) struct RecipientDraw {
    consumer: Consumer,
    states: States,
    assets: Option<Assets>,
    attempted_load: bool,
}

#[derive(Default)]
#[must_use]
pub(super) struct PendingFrame {
    queue: Option<RecipientFrame>,
    starts: Vec<(Activation, u64, bool)>,
}

impl RecipientDraw {
    /// Sample after the world-unit, shape, peer and avatar stages and before Scene::frame.
    pub(super) fn frame(
        &mut self,
        scene: &Scene,
        confirmed: &[Activation],
        actors: FrameActors<'_>,
        tick: u64,
    ) -> PendingFrame {
        if !self.attempted_load && !confirmed.is_empty() {
            self.attempted_load = true;
            let legacy = scene.args.root.join(".local/extracted");
            let read = |path: &str| d2r_assets::gamefiles::read_under(&legacy, path).map_err(|e| format!("{path}: {e}"));
            match Assets::load(&read) {
                Ok(assets) => self.assets = Some(assets),
                Err(error) => eprintln!("world confirmed Barbarian buffs unavailable: {error}"),
            }
        }
        let assets = self.assets.as_ref();
        let pose = |owner| {
            actors.pose(scene, owner).map(|pose| Pose { overlay_height: overlay_height(owner, assets), ..pose })
        };
        let ready = |program: &str| {
            // First: a deferred program reaches the catalogue only once it was asked for.
            bound_now(program).is_some() && scene.p_streamer.catalogue.effects.contains_key(program)
        };
        let mut pending = PendingFrame::default();
        self.consumer.sync(
            confirmed,
            &mut InstalledDraw {
                assets: self.assets.as_ref(),
                states: &mut self.states,
                tick,
                pose: &pose,
                ready: &ready,
                pending: Some(&mut pending),
            },
        );
        pending
    }

    /// Discard this frame's emissions if Scene::frame returned before it collected them.
    pub(super) fn finish_frame(&mut self, pending: PendingFrame) {
        if pending
            .queue
            .as_ref()
            .is_some_and(RecipientFrame::cancel_undrained)
        {
            let mut draw = InstalledDraw::inactive(self.assets.as_ref(), &mut self.states);
            for (activation, revision, onset) in pending.starts {
                self.consumer
                    .withhold_start(activation, revision, onset, &mut draw);
            }
        }
    }

    /// While the world is hidden, retain its confirmed activation history for rebind.
    pub(super) fn hide(&mut self) {
        self.consumer
            .hide(&mut InstalledDraw::inactive(self.assets.as_ref(), &mut self.states));
    }

    /// On placement replacement, retire the visuals and drop this world's tombstones.
    pub(super) fn reset(&mut self) {
        self.consumer
            .reset(&mut InstalledDraw::inactive(self.assets.as_ref(), &mut self.states));
        self.states = States::default();
    }
}

struct InstalledDraw<'a> {
    // The host keeps the same assets alive across frame, hide and reset for this world.
    assets: Option<&'a Assets>,
    states: &'a mut States,
    tick: u64,
    pose: &'a dyn Fn(Recipient) -> Option<Pose>,
    ready: &'a dyn Fn(&str) -> bool,
    pending: Option<&'a mut PendingFrame>,
}

impl<'a> InstalledDraw<'a> {
    fn inactive(assets: Option<&'a Assets>, states: &'a mut States) -> Self {
        Self {
            assets,
            states,
            tick: 0,
            pose: &|_| None,
            ready: &|_| false,
            pending: None,
        }
    }
}

impl Draw for InstalledDraw<'_> {
    type Pose = Pose;

    fn pose(&self, recipient: Recipient) -> Option<Pose> {
        (self.pose)(recipient)
    }

    fn start(
        &mut self,
        activation: Activation,
        draw_revision: u64,
        pose: Pose,
        play_onset: bool,
    ) -> bool {
        let (Some(assets), Some(pending)) = (self.assets, self.pending.as_mut()) else {
            trace(activation, "no installed assets or frame queue");
            return false;
        };
        if !witnessed_for(activation.recipient, activation.state) {
            trace(activation, "state not witnessed");
            return false;
        }
        let Some((profile, state)) = assets.state_source(activation.state) else {
            trace(activation, "no installed state source");
            return false;
        };
        let recipient = activation.recipient;
        let Ok(Some(emission)) = self.states.apply_installed(
            assets,
            profile,
            state,
            recipient,
            draw_revision,
            pose,
            play_onset,
        ) else {
            trace(activation, "apply_installed gave no emission");
            return false;
        };
        if emission.units.is_empty()
            || !emission
                .units
                .iter()
                .all(|unit| (self.ready)(&unit.program))
        {
            trace(activation, &format!("{} units, programs not ready: {:?}", emission.units.len(),
                emission.units.iter().filter(|unit| !(self.ready)(&unit.program)).map(|unit| unit.program.as_str()).collect::<Vec<_>>()));
            self.states.retire(recipient, state, draw_revision);
            return false;
        }
        // StateCues owns onsound. This batch passes only visuals to the existing drain.
        if !emission.submit_recipient(
            self.tick,
            pending.queue.get_or_insert_with(RecipientFrame::default),
        ) {
            self.states.retire(recipient, state, draw_revision);
            return false;
        }
        pending.starts.push((activation, draw_revision, play_onset));
        trace(activation, "started");
        true
    }

    fn follow(&mut self, recipient: Recipient, pose: Pose) {
        self.states
            .move_recipient(recipient, pose);
    }

    fn replay_due(&self, activation: Activation, draw_revision: u64) -> bool {
        self.assets
            .and_then(|assets| assets.state_source(activation.state))
            .is_some_and(|(_, state)| self.states.replay_due(activation.recipient, state, draw_revision))
    }

    fn retire(&mut self, activation: Activation, draw_revision: u64) {
        if let Some((_, state)) = self
            .assets
            .and_then(|assets| assets.state_source(activation.state))
        {
            self.states.retire(
                activation.recipient,
                state,
                draw_revision,
            );
        }
    }
}

/// `D2R_BARB_STATES_TRACE=1` prints why a confirmed state did or did not start its overlay.
fn trace(activation: Activation, why: &str) {
    static SEEN: std::sync::Mutex<std::collections::BTreeSet<(u16, String)>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
    if std::env::var("D2R_BARB_STATES_TRACE").is_ok_and(|v| v == "1")
        && SEEN.lock().is_ok_and(|mut seen| seen.insert((activation.state, why.to_string())))
    {
        println!("barb recipient state {} on {:?}: {why}", activation.state, activation.recipient);
    }
}
