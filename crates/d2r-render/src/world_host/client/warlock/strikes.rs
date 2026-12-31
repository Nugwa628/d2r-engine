//! Strike markers follow the admitted actor action, never elapsed host time.
//! Sample only an actually staged frame. The opening cast remains independent.
use super::{Frame, OtherPlayer, Recipient, other_casts, owner_generation};
use crate::map_particles::castapi::{
    connected_strikes,
    warlock_strikes::{Sample, Strikes, Track},
};
use crate::world_host::others::Others;
use std::collections::BTreeMap;

/// One sample of the current presented action. The actor transform is in
/// plan HD, not a launch position. An unnamed release has no bone matrix.
/// The cue supplies the installed step and program, never an inferred hit.
pub struct StrikePose {
    pub owner: Recipient,
    pub action_stamp: u64,
    pub actor_world: [f32; 16],
    pub sample: Sample<'static>,
}

struct Action {
    owner: Recipient,
    skill: u32,
    // Serial within a single actor can repeat after replacing the model.
    stamp: u64,
    wire_serial: Option<u32>,
    track: Option<Track>,
}

#[derive(Default)]
pub(crate) struct Tracks {
    // A local action can arrive between two sampled frames. Never adopt it
    // under a new assignment if the old one was missing or has changed.
    local: Option<Recipient>,
    actions: BTreeMap<u32, Action>,
    poses: Vec<StrikePose>,
}

fn assignment(
    frame: &Frame<'_>,
    owner: Recipient,
    local: Option<u32>,
    players: &[OtherPlayer],
    local_on: bool,
    remote_on: bool,
) -> Option<u32> {
    // Duplicate IDs alias a single drawn slot, even across class or generation changes.
    let id = owner.unit().1;
    if frame.warlock.is_none() || players.iter().filter(|p| p.id == id).count() != 1 {
        return None;
    }
    owner_generation(frame, owner, local, players, local_on, remote_on)
}

impl Tracks {
    pub(crate) fn poses(&self) -> &[StrikePose] {
        &self.poses
    }

    // Even an early frame error must not expose the previous frame's samples.
    pub(crate) fn begin_frame(&mut self) {
        self.poses.clear();
    }

    pub(crate) fn clear(&mut self) {
        self.local = None;
        self.actions.clear();
        self.poses.clear();
    }

    pub(crate) fn local(&mut self, id: u32, skill: u32, stamp: Option<u64>) {
        let owner = self.local.filter(|owner| owner.unit().1 == id);
        self.start(id, owner, skill, stamp, None);
    }

    pub(crate) fn remote(
        &mut self,
        p: &OtherPlayer,
        skill: u32,
        serial: u32,
        stamp: Option<u64>,
    ) {
        let owner = (p.class == 7 && p.generation != 0 && p.corpse_of.is_none()).then_some(
            Recipient::OtherPlayer {
                id: p.id,
                generation: p.generation,
            },
        );
        self.start(p.id, owner, skill, stamp, Some(serial));
    }

    fn start(
        &mut self,
        id: u32,
        owner: Option<Recipient>,
        skill: u32,
        stamp: Option<u64>,
        wire_serial: Option<u32>,
    ) {
        let (Some(owner), Some(stamp), 388 | 390 | 391) = (owner, stamp, skill) else {
            self.actions.remove(&id);
            return;
        };
        self.actions.insert(
            id,
            Action {
                owner,
                skill,
                stamp,
                wire_serial,
                track: None,
            },
        );
    }

    pub(crate) fn finish(
        &mut self,
        actors: Option<&Others>,
        frame: Option<&Frame<'_>>,
        local: Option<u32>,
        players: &[OtherPlayer],
        presented: bool,
    ) {
        let (Some(actors), Some(frame)) =
            (actors, frame.filter(|f| presented && f.warlock.is_some()))
        else {
            self.clear();
            return;
        };
        let local_on = local.is_some() && other_casts::local_on();
        self.local = local.and_then(|id| {
            let (hero, epoch) = frame.local?;
            let owner = Recipient::Local {
                id: hero,
                assignment: epoch,
            };
            assignment(frame, owner, Some(id), players, local_on, false).map(|_| owner)
        });
        if self.actions.is_empty() {
            self.poses.clear();
            return;
        }
        let Some(book) = connected_strikes() else {
            self.clear();
            return;
        };
        let remote_on = other_casts::on();
        let generation = |owner| assignment(frame, owner, local, players, local_on, remote_on);
        self.sample(book, actors, generation, |id| {
            !crate::shapeshift::is_shaped(id)
                && actors.staged_actor_for_settlement(id).is_some()
        });
    }

    fn sample(
        &mut self,
        book: &'static Strikes,
        actors: &Others,
        generation: impl Fn(Recipient) -> Option<u32>,
        staged: impl Fn(u32) -> bool,
    ) {
        let poses = &mut self.poses;
        poses.clear();
        self.actions.retain(|&id, action| {
            let Some(generation) = generation(action.owner) else {
                return false;
            };
            if !staged(id) || actors.unit_overlay_pose(id, generation).is_none() {
                return false;
            }
            let Some(actor) = actors.actor(id) else {
                return false;
            };
            if actor.action_stamp() != Some(action.stamp)
                || !actor
                    .set()
                    .entity
                    .eq_ignore_ascii_case("data/hd/character/player/warlock.json")
            {
                return false;
            }
            // The strike book is keyed by a direct body clip. A sequence name
            // or a different layered clock is not authority for this marker.
            let Ok(key) = actor.pose_key_now() else {
                return false;
            };
            if actor.action() != Some(key.clip.as_str()) || actor.action_time() != Some(key.t) {
                return false;
            }
            let Some(anchor) = actors.cast_anchor(id) else {
                return false;
            };
            if !anchor.world.iter().all(|v| v.is_finite()) {
                return false;
            }
            if let Some(serial) = action.wire_serial
                && !anchor
                    .cast
                    .is_some_and(|cast| cast.serial == serial && cast.skill == action.skill)
            {
                return false;
            }
            if action.track.is_none() {
                action.track = book.begin(actors, id, action.skill);
            }
            let Some(track) = action.track.as_mut() else {
                return false;
            };
            // A release completes on the same tick that yields its only sample.
            // A sweep instead follows this action's root until the action ends.
            if let Some(sample) = track.sample(book, actors) {
                poses.push(StrikePose {
                    owner: action.owner,
                    action_stamp: action.stamp,
                    actor_world: anchor.world,
                    sample,
                });
            }
            !track.finished()
        });
    }
}

#[cfg(test)]
mod tests {
    mod explicit;

    use super::*;
    use crate::locomotion::HeroMotion;
    use crate::map_particles::castapi::warlock_strikes::Cue;
    use crate::world_frame::OtherPlayerPose;
    use std::sync::OnceLock;

    const ME: Recipient = Recipient::Local {
        id: 8,
        assignment: 4,
    };
    const PEER: Recipient = Recipient::OtherPlayer {
        id: 9,
        generation: 3,
    };

    fn stand() -> HeroMotion {
        HeroMotion {
            mode: crate::locomotion::Locomotion::Neutral,
            rate: 1.,
        }
    }

    fn player(owner: Recipient) -> OtherPlayer {
        OtherPlayer {
            id: owner.unit().1,
            generation: if owner == ME { 0 } else { 3 },
            class: 7,
            ground_hd: [20., 24.],
            pose: OtherPlayerPose::Loco(stand()),
            worn: vec![("ssd".into(), "rarm".into())],
            corpse_of: None,
        }
    }

    #[test]
    fn native_warlock_strike_host_requires_current_unique_live_assignment() {
        let mut frame = Frame {
            active: &[],
            local: Some((8, 4)),
            peers_current: true,
            warlock: Some(&[]),
        };
        let mut players = [player(ME), player(PEER)];
        let valid = |f: &Frame<'_>, who, rows: &[OtherPlayer]| {
            assignment(f, who, Some(8), rows, true, true)
        };
        assert_eq!(valid(&frame, ME, &players), Some(0));
        assert_eq!(valid(&frame, PEER, &players), Some(3));
        assert_eq!(valid(&frame, ME, &[player(ME), player(ME)]), None);
        assert_eq!(
            assignment(&frame, PEER, Some(8), &players, true, false),
            None
        );
        assert_eq!(assignment(&frame, ME, Some(8), &players, false, true), None);
        assert_eq!(assignment(&frame, ME, None, &players, true, true), None);
        for peer in [
            OtherPlayer {
                generation: 4,
                ..player(PEER)
            },
            OtherPlayer {
                class: 6,
                ..player(PEER)
            },
            OtherPlayer {
                corpse_of: Some(8),
                ..player(PEER)
            },
            OtherPlayer {
                pose: OtherPlayerPose::Death,
                ..player(PEER)
            },
            OtherPlayer {
                pose: OtherPlayerPose::Dead,
                ..player(PEER)
            },
        ] {
            players[1] = peer;
            assert_eq!(valid(&frame, PEER, &players), None);
        }
        players[1] = player(PEER);
        frame.peers_current = false;
        assert_eq!(valid(&frame, PEER, &players), None);
        frame.local = Some((8, 5));
        assert_eq!(valid(&frame, ME, &players), None);
        frame.peers_current = true;
        frame.warlock = None;
        assert_eq!(valid(&frame, PEER, &players), None);
    }

    #[test]
    fn native_warlock_strike_host_replacement_and_scope_clear() {
        let mut state = Tracks::default();
        state.local(8, 388, Some(10));
        assert!(state.actions.is_empty());
        state.local = Some(ME);
        state.local(8, 391, Some(11));
        state.remote(&player(PEER), 390, 22, Some(12));
        assert_eq!(state.actions.len(), 2);
        state.local(8, 388, Some(13));
        assert_eq!(
            (state.actions[&8].stamp, state.actions[&8].skill),
            (13, 388)
        );
        assert_eq!(state.actions[&9].wire_serial, Some(22));
        state.remote(&player(PEER), 395, 23, Some(14));
        assert!(!state.actions.contains_key(&9));
        state.local(8, 391, None);
        assert!(state.actions.is_empty());
        state.remote(&player(PEER), 390, 24, Some(15));
        state.finish(None, None, None, &[], false);
        assert!(state.actions.is_empty() && state.local.is_none() && state.poses().is_empty());
    }

    #[test]
    #[ignore = "installed GameFiles and full connected actor looks, CPU only"]
    fn native_warlock_strike_host_installed_actor_release_and_sweep() {
        static BOOK: OnceLock<Strikes> = OnceLock::new();
        let game = d2r_assets::gamefiles::require();
        let book = BOOK.get_or_init(|| {
            Strikes::load(&|path| game.read(path).map_err(|e| e.to_string())).unwrap()
        });
        let mut actors = Others::new(std::path::PathBuf::new());
        let mut players = [player(ME), player(PEER)];
        actors.prewarm(7, &players[0].worn);
        let start = std::time::Instant::now();
        while !actors.actions_settled() {
            assert!(
                start.elapsed().as_secs() < 600,
                "Warlock action look did not settle"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let floor = |_: f32, _: f32| Some(3.);
        actors.sample(&players, &floor, 0.);
        let stamp = |a: &Others, id| a.actor(id).unwrap().action_stamp();
        let frame = Frame {
            active: &[],
            local: Some((8, 4)),
            peers_current: true,
            warlock: Some(&[]),
        };
        let mut tracks = Tracks::default();
        tracks.finish(Some(&actors), Some(&frame), Some(8), &players, true);
        assert_eq!(tracks.local, Some(ME));
        actors
            .action_timed(8, 388, Some([64., 3., 24.]), None)
            .unwrap();
        tracks.local(8, 388, stamp(&actors, 8));
        players[1].pose = OtherPlayerPose::Cast {
            level: None,
            skill: 391,
            serial: 41,
            target_hd: Some([20., 64.]),
            stand: stand(),
            rates: None,
        };
        actors.sample(&players, &floor, 0.);
        tracks.remote(&players[1], 391, 41, stamp(&actors, 9));
        let generation = |owner| assignment(&frame, owner, Some(8), &players, true, true);
        let (mut releases, mut births, mut follows) = (0, 0, 0);
        // Only the GPU stage predicate is supplied by the harness. Clock, clip,
        // serial, world anchor and bone samples come from the connected actors.
        for _ in 0..28 {
            actors.sample(&players, &floor, 1. / 60.);
            tracks.sample(book, &actors, generation, |_| true);
            for pose in tracks.poses() {
                let s = &pose.sample;
                let id = s.owner;
                let actor = actors.actor(id).unwrap();
                assert_eq!(Some(pose.action_stamp), actor.action_stamp());
                assert_eq!(Some(s.clip_time), actor.action_time());
                assert_eq!(s.clip_time, actor.pose_key_now().unwrap().t);
                assert_eq!(pose.actor_world, actors.cast_anchor(id).unwrap().world);
                let (bone, time) = match &s.cue {
                    Cue::Release { point, .. } => {
                        releases += 1;
                        assert!(s.start && s.clip_time >= point.time);
                        assert_eq!((pose.owner, s.skill), (ME, 388));
                        assert_eq!(point.bone, "R_weapon_attach");
                        (point.bone.as_str(), point.time)
                    }
                    Cue::Sweep { step, fx } => {
                        assert_eq!((pose.owner, s.skill, *step), (PEER, 391, 0));
                        assert_eq!(fx.clip, "1hs_skill4_A1");
                        assert!(s.clip_time >= fx.time);
                        if s.start {
                            births += 1;
                        } else {
                            follows += 1;
                        }
                        (
                            fx.bone.as_str(),
                            if s.start { fx.time } else { s.clip_time },
                        )
                    }
                };
                let expected = actors
                    .bone_world(id, actor.action().unwrap(), time, bone)
                    .unwrap();
                assert_eq!(s.bone_world, Some(expected));
            }
        }
        assert_eq!((releases, births), (1, 1));
        assert!(follows > 0);
        assert_eq!(tracks.poses().len(), 1);
        tracks.begin_frame();
        assert!(tracks.poses().is_empty());
        actors.action_timed(8, 390, None, None).unwrap();
        tracks.local(8, 390, stamp(&actors, 8));
        actors.action_timed(8, 390, None, None).unwrap();
        tracks.sample(book, &actors, generation, |id| id != 9);
        assert!(tracks.actions.is_empty() && tracks.poses().is_empty());
        tracks.remote(&players[1], 391, 42, stamp(&actors, 9));
        tracks.sample(book, &actors, generation, |_| true);
        assert!(tracks.actions.is_empty() && tracks.poses().is_empty());

        // The same SC release arrives earlier in wall time on a forwarded cast.
        let timing = crate::attack::ModeTables::read(|path| {
            game.read(path).map_err(|e| e.to_string())
        })
        .unwrap()
        .spell_timing(7, 390, "1hs", Some(100))
        .unwrap();
        actors
            .action_timed(8, 390, None, Some(&timing))
            .unwrap();
        tracks.local(8, 390, stamp(&actors, 8));
        let mut warp = 0;
        for tick in 1..=18 {
            actors.sample(&players, &floor, 1. / 60.);
            tracks.sample(book, &actors, generation, |_| true);
            for pose in tracks.poses() {
                let s = &pose.sample;
                assert_eq!((pose.owner, s.skill), (ME, 390));
                assert_eq!(
                    Some(s.clip_time),
                    actors.actor(8).unwrap().action_time()
                );
                assert!(
                    s.start && s.clip_time >= s.cue.time() && (tick as f32) / 60. < s.cue.time()
                );
                warp += 1;
            }
        }
        assert_eq!(warp, 1);
        tracks.finish(Some(&actors), Some(&frame), Some(8), &players, false);
        assert!(tracks.local.is_none() && tracks.poses().is_empty());
    }
}
