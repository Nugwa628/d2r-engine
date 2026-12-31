//! CPU delivery checks. A successful body stage requires the renderer. Use the
//! host's stage predicate seam for positive samples and the real stage check for
//! rejection. Neither path creates a projectile or decides a hit.
use super::*;
use crate::map_particles::castapi::register_warlock_flights;
use crate::world_frame::{
    server_key,
    warcry_recipients::{WarlockAction, WarlockCommand},
};
use crate::world_host::client::other_casts::{self, OtherCasts, Step};
use std::cell::Cell;
use std::time::{Duration, Instant};

#[test]
fn native_warlock_strike_host_explicit_only_action_ids_arm() {
    // Includes unrelated Warlock actions, projectile and detonation identifiers.
    let mut tracks = Tracks { local: Some(ME), ..Default::default() };
    let peer = player(PEER);
    for id in (373..=402).chain([0, 692, 706, 707, 720, u32::MAX]) {
        tracks.local(8, id, Some(11));
        tracks.remote(&peer, id, 23, Some(12));
        let wanted = matches!(id, 388 | 390 | 391);
        assert_eq!(tracks.actions.contains_key(&8), wanted, "local {id}");
        assert_eq!(tracks.actions.contains_key(&9), wanted, "peer {id}");
        assert!(tracks.poses().is_empty());
    }
}

thread_local! {
    static NEGOTIATED: Cell<bool> = const { Cell::new(false) };
}

fn enabled() -> bool {
    NEGOTIATED.with(Cell::get)
}

fn floor(_: f32, _: f32) -> Option<f32> {
    Some(3.)
}

fn stamp(actors: &Others, id: u32) -> Option<u64> {
    actors.actor(id).unwrap().action_stamp()
}

fn sample(tracks: &mut Tracks, actors: &Others, frame: &Frame<'_>, rows: &[OtherPlayer]) {
    tracks.begin_frame();
    tracks.sample(
        connected_strikes().expect("registered installed catalogue"),
        actors,
        |owner| assignment(frame, owner, Some(8), rows, other_casts::local_on(), other_casts::on()),
        |id| actors.actor(id).is_some(),
    );
}

fn fresh(actors: &mut Others, frame: &Frame<'_>) -> (OtherCasts, [OtherPlayer; 2]) {
    actors.sample(&[], &floor, 0.);
    let mut rows = [player(ME), player(PEER)];
    rows[1].ground_hd = [64., 72.];
    actors.sample(&rows, &floor, 0.);
    let mut host = OtherCasts::default();
    host.strikes.finish(Some(actors), Some(frame), Some(8), &rows, true);
    assert_eq!(host.strikes.local, Some(ME));
    (host, rows)
}

fn start_local(tracks: &mut Tracks, actors: &mut Others, skill: u32) {
    actors.action_timed(8, skill, Some([64., 3., 72.]), None).unwrap();
    tracks.local(8, skill, stamp(actors, 8));
}

fn start_peer(host: &mut OtherCasts, actors: &mut Others, rows: &mut [OtherPlayer; 2], skill: u32) {
    let serial = 41;
    assert_eq!(host.step(9, Some(serial), false, 0.), Step::Wait);
    rows[1].pose =
        OtherPlayerPose::Cast { level: None, skill, serial, target_hd: Some(rows[0].ground_hd), stand: stand(), rates: None };
    actors.sample(rows, &floor, 0.);
    let play = actors.cast_anchor(9).unwrap().cast.unwrap();
    assert_eq!((play.serial, play.skill), (serial, skill));
    assert_eq!(host.step(9, Some(serial), true, 0.), Step::Start);
    host.strikes.remote(&rows[1], skill, serial, stamp(actors, 9));
    assert_eq!(host.step(9, Some(serial), true, 0.), Step::Idle);
}

fn check_owner(actors: &mut Others, frame: &Frame<'_>, owner: Recipient, skill: u32) {
    let (mut host, mut rows) = fresh(actors, frame);
    let id = owner.unit().1;
    let (other, opponent) = if owner == ME {
        start_local(&mut host.strikes, actors, skill);
        (1, 9)
    } else {
        start_peer(&mut host, actors, &mut rows, skill);
        (0, 8)
    };
    let tracks = &mut host.strikes;
    let origin = actors.cast_anchor(id).unwrap().at;
    let initial = actors.cast_anchor(opponent).unwrap().at;
    let mut starts = 0;
    let mut follows = 0;
    for tick in 1..=28 {
        // Moving the other actor neither launches a second event nor supplies
        // the caster transform. The target need not even stay at the aim point.
        rows[other].ground_hd[0] += 1.;
        actors.sample(&rows, &floor, 1. / 60.);
        sample(tracks, actors, frame, &rows);
        let actor = actors.actor(id).unwrap();
        let key = actor.pose_key_now().unwrap();
        let at = if skill == 391 { 0.26 } else { 0.3 };
        if key.t < at || (skill != 391 && starts > 0) {
            assert!(tracks.poses().is_empty());
            continue;
        }
        let [pose] = tracks.poses() else { panic!("expected one pose for {skill} tick {tick}") };
        let s = &pose.sample;
        assert_eq!((pose.owner, s.owner, s.skill), (owner, id, skill));
        assert_eq!(Some(pose.action_stamp), actor.action_stamp());
        assert_eq!(Some(s.serial), actor.action_serial());
        assert_eq!((s.clip_time, s.cue.time()), (key.t, at));
        assert_eq!(pose.actor_world, actors.cast_anchor(id).unwrap().world);
        assert_ne!(pose.actor_world, actors.cast_anchor(opponent).unwrap().world);
        assert_eq!(s.start, starts == 0);
        let bone = match &s.cue {
            Cue::Release { point, projectile } => {
                let entity = match skill {
                    388 => "soaringstrike",
                    390 => "bladedance",
                    _ => panic!("unexpected release {skill}"),
                };
                assert_eq!(projectile.flight.entity, entity);
                assert_eq!(point.bone, "R_weapon_attach");
                point.bone.as_str()
            }
            Cue::Sweep { step, fx } => {
                assert_eq!((skill, *step, fx.clip.as_str()), (391, 0, "1hs_skill4_A1"));
                assert_eq!(fx.bone, "root");
                fx.bone.as_str()
            }
        };
        let t = if s.start { at } else { key.t };
        assert_eq!(s.bone_world, Some(actors.bone_world(id, &key.clip, t, bone).unwrap()));
        if s.start {
            starts += 1;
        } else {
            follows += 1;
        }
    }
    assert_ne!(initial, actors.cast_anchor(opponent).unwrap().at);
    assert_eq!(origin, actors.cast_anchor(id).unwrap().at);
    assert_eq!(starts, 1);
    assert_eq!(follows > 0, skill == 391);
    if skill == 391 {
        // Interrupt an already following sweep without notifying Tracks.
        actors.action_timed(id, 395, None, None).unwrap();
        sample(tracks, actors, frame, &rows);
        assert!(tracks.actions.is_empty() && tracks.poses().is_empty());
    }
}

fn check_interruption(actors: &mut Others, frame: &Frame<'_>) {
    for skill in [388, 390, 391] {
        let (mut host, rows) = fresh(actors, frame);
        let tracks = &mut host.strikes;
        start_local(tracks, actors, skill);
        actors.sample(&rows, &floor, 0.1);
        sample(tracks, actors, frame, &rows);
        assert!(tracks.actions[&8].track.is_some() && tracks.poses().is_empty());
        // A different action can play the identical SC clip. Cross the old
        // marker with the replacement, without arming another strike.
        let old = stamp(actors, 8);
        actors.action_timed(8, 395, None, None).unwrap();
        assert_ne!(stamp(actors, 8), old);
        actors.sample(&rows, &floor, 0.32);
        assert_eq!(actors.actor(8).unwrap().action(), Some("1hs_cast"));
        sample(tracks, actors, frame, &rows);
        assert!(tracks.actions.is_empty() && tracks.poses().is_empty());

        // A new actor can replay the same wire serial, model and clip, even
        // before any assignment change reaches the host. Require the exact stamp.
        for reassigned in [false, true] {
            let (mut host, mut rows) = fresh(actors, frame);
            start_peer(&mut host, actors, &mut rows, skill);
            sample(&mut host.strikes, actors, frame, &rows);
            assert!(host.strikes.actions[&9].track.is_some());
            let previous = stamp(actors, 9);
            if reassigned {
                rows[1].generation += 1;
            } else {
                actors.sample(&rows[..1], &floor, 0.);
                assert!(actors.actor(9).is_none());
            }
            actors.sample(&rows, &floor, 0.32);
            let replacement = actors.cast_anchor(9).unwrap().cast.unwrap();
            assert_eq!((replacement.serial, replacement.skill), (41, skill));
            assert_ne!(stamp(actors, 9), previous);
            sample(&mut host.strikes, actors, frame, &rows);
            assert!(host.strikes.actions.is_empty() && host.strikes.poses().is_empty());
        }
    }
}

fn check_model(actors: &mut Others, frame: &Frame<'_>) {
    let (mut host, mut rows) = fresh(actors, frame);
    let tracks = &mut host.strikes;
    // The Paladin's generic SC clip has the same name. Supply a class-7
    // snapshot against the actual class-3 look so the entity check is decisive.
    rows[0].class = 3;
    actors.sample(&rows, &floor, 0.);
    actors.action_timed(8, 101, None, None).unwrap();
    actors.sample(&rows, &floor, 0.32);
    let actor = actors.actor(8).unwrap();
    assert!(actor.set().entity.ends_with("/paladin.json"));
    assert_eq!(actor.action(), Some("1hs_cast"));
    assert!(connected_strikes().unwrap().begin(actors, 8, 388).is_some());
    rows[0].class = 7;
    tracks.local(8, 388, stamp(actors, 8));
    sample(tracks, actors, frame, &rows);
    assert!(tracks.actions.is_empty() && tracks.poses().is_empty());

    // A real, current model with a readable weapon socket is not a fallback
    // when the installed release point itself has no bone name.
    rows[0].worn = vec![("dgr".into(), "rarm".into())];
    actors.sample(&rows, &floor, 0.);
    for skill in [388, 390] {
        start_local(tracks, actors, skill);
        actors.sample(&rows, &floor, 0.32);
        assert_eq!(actors.actor(8).unwrap().action(), Some("1ht_cast"));
        assert!(actors.bone_world(8, "1ht_cast", 0.3, "R_weapon_attach").is_ok());
        sample(tracks, actors, frame, &rows);
        let [pose] = tracks.poses() else { panic!("missing unnamed release {skill}") };
        assert_eq!(pose.sample.skill, skill);
        assert!(matches!(&pose.sample.cue, Cue::Release { point, .. } if point.bone.is_empty()));
        assert!(pose.sample.bone_world.is_none());
    }
    // A missing floor leaves an actor in the slot but removes its ready pose.
    start_local(tracks, actors, 390);
    actors.sample(&rows, &floor, 0.32);
    actors.sample(&rows, &|_, _| None, 0.);
    assert!(actors.cast_anchor(8).is_some() && actors.unit_overlay_pose(8, 0).is_none());
    sample(tracks, actors, frame, &rows);
    assert!(tracks.actions.is_empty() && tracks.poses().is_empty());
    actors.sample(&rows, &floor, 0.);
    sample(tracks, actors, frame, &rows);
    assert!(tracks.actions.is_empty() && tracks.poses().is_empty());
}

#[test]
#[ignore = "installed GameFiles and full connected actor looks, CPU only"]
fn native_warlock_strike_host_explicit_installed_delivery() {
    let _game = d2r_assets::gamefiles::require();
    // Registration persists in this test binary. Only this test thread opts in.
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            NEGOTIATED.with(|v| v.set(false));
        }
    }
    let _reset = Reset;
    register_warlock_flights(enabled);
    assert!(connected_strikes().is_none());
    NEGOTIATED.with(|v| v.set(true));
    let book = connected_strikes().expect("installed strike markers");
    let mut actors = Others::new(std::path::PathBuf::new());
    let sword = player(ME).worn;
    actors.prewarm(7, &sword);
    actors.prewarm(3, &sword);
    actors.prewarm(7, &[("dgr".into(), "rarm".into())]);
    let start = Instant::now();
    while !actors.actions_settled() {
        assert!(start.elapsed() < Duration::from_secs(600), "strike looks not ready");
        std::thread::sleep(Duration::from_millis(50));
    }
    // An unrelated spawn even with the same numeric id is not a strike witness.
    let commands =
        [WarlockCommand::new(ME, WarlockAction::BindOpened { target: server_key(3, 9).unwrap() }, Instant::now())];
    let frame = Frame { active: &[], local: Some((8, 4)), peers_current: true, warlock: Some(&commands) };
    let (mut host, rows) = fresh(&mut actors, &frame);
    let tracks = &mut host.strikes;
    assert!(tracks.actions.is_empty() && tracks.poses().is_empty());
    // No action admission. Even a matching live body clip and elapsed marker
    // together with an unrelated command must not manufacture a birth.
    actors.action_timed(8, 388, None, None).unwrap();
    actors.sample(&rows, &floor, 0.32);
    tracks.finish(Some(&actors), Some(&frame), Some(8), &rows, true);
    sample(tracks, &actors, &frame, &rows);
    assert!(tracks.actions.is_empty() && tracks.poses().is_empty());
    for skill in [388, 390, 391] {
        for owner in [ME, PEER] {
            check_owner(&mut actors, &frame, owner, skill);
        }
    }
    check_interruption(&mut actors, &frame);
    check_model(&mut actors, &frame);
    assert!(commands[0].pending());

    // Use the unmodified finish path with an active, already due action.
    let (mut host, rows) = fresh(&mut actors, &frame);
    let tracks = &mut host.strikes;
    start_local(tracks, &mut actors, 388);
    actors.sample(&rows, &floor, 0.32);
    assert!(actors.staged_actor_for_settlement(8).is_none());
    tracks.finish(Some(&actors), Some(&frame), Some(8), &rows, true);
    assert!(tracks.actions.is_empty() && tracks.poses().is_empty());
    assert_eq!(tracks.local, Some(ME));
    start_local(tracks, &mut actors, 391);
    NEGOTIATED.with(|v| v.set(false));
    assert!(connected_strikes().is_none());
    tracks.finish(Some(&actors), Some(&frame), Some(8), &rows, true);
    assert!(tracks.local.is_none() && tracks.actions.is_empty() && tracks.poses().is_empty());
    NEGOTIATED.with(|v| v.set(true));
    assert!(std::ptr::eq(book, connected_strikes().unwrap()));
    tracks.finish(Some(&actors), Some(&frame), Some(8), &rows, true);
    assert!(tracks.actions.is_empty() && tracks.poses().is_empty());
    NEGOTIATED.with(|v| v.set(false));
}
