use super::*;
use crate::map_particles::castapi::Straight;

fn unit(program: &str, missile: Option<&str>, delay_s: f32) -> EffectUnit {
    EffectUnit {
        program: program.into(),
        anchor: [0.0; 3],
        delay_s,
        life_s: 2.0,
        offset: [0.0; 3],
        track: None,
        missile_frames: Some((50.0, 25.0)),
        motion: Arc::new(Straight { dir: [1.0, 0.0, 0.0], speed: 10.0, range_s: 2.0 }),
        running_for_life: false,
        hide_at_end: false,
        light: true,
        label: String::new(),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        missile: missile.map(Into::into),
        model_missile: false,
    }
}

#[test]
fn a_flight_ends_with_all_its_programs_and_leaves_nothing_later() {
    let units = vec![unit("bolt", Some("Bolt"), 0.5), unit("glow", None, 0.5), unit("spark", Some("spark"), 1.0), unit("spark", Some("spark"), 2.0)];
    let units = finished(launched(units, "bolt"));
    let mut hit = [unit("burst", Some("burst"), 2.5)];
    at_range_end(&mut hit, &units[0]);
    assert!(units.iter().chain(&hit).all(|u| !u.motion.gone()), "nothing is left out while it flies");

    units[0].motion.flight().unwrap().set(1.0);
    for own in &units[..2] {
        assert_eq!(own.motion.end_s(), Some(1.0));
        assert_eq!(own.motion.path(1.8).0, [10.0, 0.0, 0.0], "it stays where it ended");
    }
    assert!(!units[2].motion.gone(), "left behind before the contact");
    assert!(units[3].motion.gone() && hit[0].motion.gone());
    assert_eq!(units[2].motion.path(1.8).0, [18.0, 0.0, 0.0], "a missile left behind flies on by itself");
    units[2].motion.flight().unwrap().set(0.4);
    assert_eq!(units[0].motion.end_s(), Some(1.0));
}

#[test]
fn a_contact_at_the_end_of_the_range_replaces_what_the_end_leaves() {
    let ended = |end: fn(&FlightEnd, f32)| {
        let units = finished(launched(vec![unit("bolt", Some("Bolt"), 0.5)], "bolt"));
        let mut hit = [unit("burst", Some("burst"), 2.5)];
        at_range_end(&mut hit, &units[0]);
        end(units[0].motion.flight().unwrap(), 2.0);
        hit[0].motion.gone()
    };
    assert!(ended(FlightEnd::strike));
    assert!(!ended(FlightEnd::set), "a wall at the end of the range keeps it");
}

#[test]
fn the_first_contact_counts() {
    let end = FlightEnd::new();
    end.set(1.0);
    end.set(1.5);
    assert_eq!(end.age(), 1.0);
}

#[test]
fn units_of_another_missile_stay_unbound() {
    let units = launched(vec![unit("spark", Some("spark"), 0.0)], "carrier");
    assert!(units[0].motion.flight().is_none());
}
