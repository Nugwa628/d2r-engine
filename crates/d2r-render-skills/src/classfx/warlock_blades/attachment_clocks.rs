//! A mirrored item can animate on a different clock from the casting body.
//! Neither a property ramp nor the attachment table assigns a live instance.
use super::{
    MIRRORED_BLADES, Value, WARLOCK_GRAPH, WARLOCK_TIMELINES, json_of, load_mirrored_strike_times,
    parse_mirrored_release,
};

const WEAPON_TIMELINES: &str =
    "data/hd/character/player/warlock/animation/weapon/combined.timelines";

fn read(path: &str) -> Result<Vec<u8>, String> {
    d2r_assets::gamefiles::require()
        .read(path)
        .map_err(|e| e.to_string())
}

fn clip<'a>(graph: &'a Value, step: u32, family: &str) -> &'a str {
    let mut states = graph["states"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["skillIndex"] == MIRRORED_BLADES && s["stepIndex"] == step);
    let row = states.next().unwrap();
    assert!(states.next().is_none());
    let [clip] = row["animationBindings"][family]
        .as_array()
        .unwrap()
        .as_slice()
    else {
        panic!("expected exactly one bound {family} clip at step {step}");
    };
    clip.as_str().unwrap()
}

fn parameter<'a>(event: &'a Value, key: &str) -> &'a Value {
    let params = event["eventParams"].as_array().unwrap();
    &params.iter().find(|p| p["parameterName"] == key).unwrap()["value"]
}

fn fade_frame(timeline: &Value) -> u32 {
    let events = timeline["animationEvents"].as_array().unwrap();
    let [rise, fade] = events.as_slice() else {
        panic!("expected two property events on {}", timeline["name"]);
    };
    for (event, start, end) in [(rise, 0., 1.), (fade, 1., 0.)] {
        assert_eq!(event["type"], "AnimateMirroredAttachmentProperty");
        assert_eq!(parameter(event, "mirrorNum").as_u64(), Some(0));
        assert_eq!(parameter(event, "property").as_u64(), Some(0));
        assert_eq!(parameter(event, "startValue").as_f64(), Some(start));
        assert_eq!(parameter(event, "endValue").as_f64(), Some(end));
    }
    let step = timeline["timeStep"].as_f64().unwrap();
    assert!((step - 1. / 30.).abs() < 1e-6);
    let frame = fade["eventTimestamp"].as_f64().unwrap() / step;
    assert!((frame - frame.round()).abs() < 1e-4);
    frame.round() as u32
}

#[test]
#[ignore = "installed Warlock body and held-item animation graphs and timelines"]
fn installed_mirrored_item_clocks_are_not_body_releases() {
    let body = json_of(&read, WARLOCK_GRAPH).unwrap();
    let body_times = json_of(&read, WARLOCK_TIMELINES).unwrap();
    let item_times = json_of(&read, WEAPON_TIMELINES).unwrap();
    let releases = load_mirrored_strike_times(&read).unwrap().strike_releases;
    let mut counts = [0; 3];
    let mut names = std::collections::BTreeSet::new();
    for (item, family) in [
        ("mace/flail", "1hs"),
        ("mace/khalim_flail", "1hs"),
        ("mace/super_khalim_flail", "1hs"),
        ("wand/yew_wand", "1hs"),
        ("staff/war_staff", "stf"),
        ("staff/skullcollector", "stf"),
        ("spear/razortine", "2ht"),
    ] {
        let unit = json_of(&read, &format!("data/hd/items/weapon/{item}.json")).unwrap();
        let rows = unit["entities"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|e| e["components"].as_array().into_iter().flatten())
            .filter(|c| c["type"] == "PlayerAttachedItemAnimationComponent")
            .flat_map(|c| c["stateMachineTable"].as_array().unwrap())
            .filter(|r| r["playerClass"] == 7 && r["attachLocation"] == 13);
        for row in rows {
            // All four parameters use the same event mirror number. Follow
            // the actual graph entry, never infer a slot from that number.
            assert!((1..=4).contains(&row["attachLocationParam"].as_u64().unwrap()));
            let graph = json_of(&read, row["stateMachineFilename"].as_str().unwrap()).unwrap();
            for step in 0..=1 {
                let action = clip(&body, step, family);
                let attached = clip(&graph, step, family);
                assert!(names.insert(attached.to_owned()));
                assert!(!releases.contains_key(attached));
                let body_time = &body_times["timelines"][action];
                let item_time = &item_times["timelines"][attached];
                let release = &releases[action];
                assert!(!release.from_release_point);
                assert!((release.time * 30. - fade_frame(body_time) as f32).abs() < 1e-4);
                if family == "2ht" {
                    // A valid item graph need not have an event timeline.
                    assert!(item_time.is_null(), "{attached}");
                    counts[2] += 1;
                    continue;
                }
                let staff = family == "stf";
                let frames = (fade_frame(body_time), fade_frame(item_time));
                assert_eq!(frames, if staff { (8, 10) } else { (10, 8) }, "{attached}");
                counts[usize::from(staff)] += 1;
            }
        }
    }
    assert_eq!(counts, [32, 10, 8]);
}

#[test]
#[ignore = "installed Warlock state machine and body timelines"]
fn installed_mirrored_interrupt_resets_do_not_release_a_strike() {
    let body = json_of(&read, WARLOCK_GRAPH).unwrap();
    let times = json_of(&read, WARLOCK_TIMELINES).unwrap();
    let states = body["states"].as_array().unwrap();
    let hit = states.iter().find(|s| s["_name"] == "Hit").unwrap();
    let reset = |events: &[Value]| {
        let [event] = events else {
            panic!("expected one reset")
        };
        assert_eq!(event["type"], "AnimateMirroredAttachmentProperty");
        assert_eq!(event["eventTimestamp"].as_f64(), Some(0.));
        assert_eq!(event["duration"].as_f64(), Some(0.));
        for name in ["mirrorNum", "property", "startValue", "endValue"] {
            assert_eq!(parameter(event, name).as_f64(), Some(0.));
        }
        assert_eq!(parse_mirrored_release(events), None);
    };
    for family in ["1hs", "1ht", "2hs", "2ht", "bow", "stf", "xbw"] {
        let name = hit["animationBindings"][family][0].as_str().unwrap();
        reset(
            times["timelines"][name]["animationEvents"]
                .as_array()
                .unwrap(),
        );
    }
    for step in [0, 1] {
        let state = states
            .iter()
            .find(|s| s["skillIndex"] == MIRRORED_BLADES && s["stepIndex"] == step)
            .unwrap();
        let exit = state["exitEvents"].as_array().unwrap();
        if step == 0 {
            reset(exit);
        } else {
            assert!(exit.is_empty());
        }
    }
}

/// Check the actual rig at the body's cue. A socket inherited from its parent
/// can move even if this clip has no track of the same name.
#[test]
#[ignore = "installed Warlock skeleton and body animation set"]
fn installed_mirrored_body_socket_tracks_at_release() {
    use d2r_assets::gr2::Reader;

    let body = json_of(&read, WARLOCK_GRAPH).unwrap();
    let releases = load_mirrored_strike_times(&read).unwrap().strike_releases;
    let bytes = read("data/hd/character/player/warlock/skeleton/warlock.skeleton").unwrap();
    let rig = d2r_assets::skeleton::read_skeleton(&mut Reader::new(&bytes).unwrap()).unwrap();
    let bytes = read("data/hd/character/player/warlock/animation/combined.animations").unwrap();
    let mut reader = Reader::new(&bytes).unwrap();
    let candidate = |name: &str| {
        let name = name.to_ascii_lowercase();
        ["weapon", "mirror", "attach", "hand"]
            .iter()
            .any(|key| name.contains(*key))
    };
    let sockets: Vec<_> = rig
        .bones
        .iter()
        .enumerate()
        .filter(|(_, b)| candidate(&b.name))
        .collect();
    for ordinary in ["R_weapon_attach", "L_weapon_attach"] {
        assert!(
            sockets.iter().any(|(_, b)| b.name == ordinary),
            "{ordinary}"
        );
    }
    let mut clips = vec!["bow_skill3_A1"];
    for family in ["1hs", "stf", "2ht"] {
        clips.extend([0, 1].map(|step| clip(&body, step, family)));
    }
    for name in clips {
        let animation = d2r_animation::decode::read_animation(&mut reader, name).unwrap();
        let cue = &releases[name];
        assert!(cue.time > 0. && cue.time <= animation.duration);
        let pose = d2r_animation::pose_original(&rig, &animation, cue.time).unwrap();
        if cue.from_release_point {
            assert_eq!(cue.bone, "L_weapon_attach");
        }
        let mut tracks = Vec::new();
        for &(i, bone) in &sockets {
            let m = &pose.world[i];
            assert!(m.iter().all(|v| v.is_finite()), "{name} {}", bone.name);
            if animation.tracks.iter().any(|t| t.name == bone.name) {
                tracks.push((&bone.name, bone.parent, &m[12..15]));
            }
        }
        let unbound: Vec<_> = animation
            .tracks
            .iter()
            .filter(|t| candidate(&t.name) && !sockets.iter().any(|(_, b)| b.name == t.name))
            .map(|t| t.name.as_str())
            .collect();
        eprintln!(
            "Warlock body {name} t={} socket tracks {tracks:?}, unbound {unbound:?}",
            cue.time
        );
    }
}
