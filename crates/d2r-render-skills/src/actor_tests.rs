//! Tests of actor items that read skills tables or skills modules.

#[cfg(feature = "map-shadow")]
fn installed_source() -> d2r_assets::source::ExtractedFolder {
    d2r_assets::source::ExtractedFolder::new(d2r_assets::gamefiles::require().mirror()).expect("installed game files")
}

#[cfg(feature = "map-shadow")]
mod heading64 {
    use crate::heading64::*;
    use crate::map_actor::heading_direction;

    /// - Every step centre maps back to its own step: the helper and the yaw formula agree.
    /// - The diagonals and axes land on the steps 0 / 8 / 16 / ... / 56.
    /// - The off-centre direction (-1, 10) rounds to the nearest step: 8 + atan(1/10) * 32/pi is about 9.015.
    /// - The classic truncating table lands on the same step or one below.
    #[test]
    fn travel_lands_on_the_64_heading_steps() {
        for h in 0..64u8 {
            let d = heading_direction(h as f32);
            assert_eq!(heading64(d[0], d[2]), h, "step {h} centre {d:?}");
        }
        let cases = [([1., 1.], 0u8), ([0., 1.], 8), ([-1., 1.], 16), ([-1., 0.], 24), ([-1., -1.], 32), ([0., -1.], 40), ([1., -1.], 48), ([1., 0.], 56)];
        for ([x, z], h) in cases {
            assert_eq!(heading64(x, z), h, "({x}, {z})");
            let q = quantize(x * 37., z * 37.);
            let n = (x * x + z * z as f32).sqrt();
            assert!((q[0] - x / n).abs() < 1e-5 && (q[2] - z / n).abs() < 1e-5, "({x}, {z}) -> {q:?}");
        }
        for k in 0..640 {
            let a = std::f32::consts::FRAC_PI_4 - (k as f32 / 10.) * (std::f32::consts::PI / 32.);
            let h = heading64(a.sin(), a.cos()) as i32;
            let off = ((h * 10 - k as i32).rem_euclid(640) + 320) % 640 - 320;
            assert!(off.abs() <= 5, "angle step {} -> heading {h}", k as f32 / 10.);
            if k % 10 != 0 {
                let c = crate::map_monster_missile::path_direction([0, 0], [(a.sin() * 65536.) as i64, (a.cos() * 65536.) as i64]) as i32;
                assert_eq!(c, (k as i32 / 10) & 63, "classic table truncates at angle step {}", k as f32 / 10.);
            }
        }
        assert_eq!(heading64(-1., 10.), 9);
        // a screen-left move in the camp (plan -x +z, the capture comparison) is exactly step 16
        assert_eq!(heading64(-18.75, 18.75), 16);
    }

}

mod locomotion {
    use crate::locomotion::*;

    /// The source crossfade (s) of the pair (from, to) by state label (`name` or `_name`), None = no item.
    #[cfg(feature = "map-shadow")]
    fn xfade(states: &serde_json::Value, from: &str, to: &str) -> Option<f32> {
        let list = states["states"].as_array()?;
        let id = |l: &str| list.iter().find(|s| s["name"].as_str() == Some(l) || s["_name"].as_str().is_some_and(|n| !n.is_empty() && n == l)).and_then(|s| s["stateId"].as_i64());
        let (a, b) = (id(from)?, id(to)?);
        states["transitions"].as_array()?.iter().filter(|g| g["from"].as_i64() == Some(a)).flat_map(|g| g["settings"].as_array().into_iter().flatten()).find(|x| x["to"].as_i64() == Some(b)).and_then(|x| x["crossfadeSeconds"].as_f64()).map(|v| v as f32)
    }

    /// The stance foot's horizontal speed (HD/s at rate 1.0, median over the contact joints' lowest 15%) of `clip`.
    #[cfg(feature = "map-shadow")]
    fn stance_speed(set: &crate::map_actor::ActorSet, clip: &str) -> f32 {
        let world = crate::map_actor::actor_world(set.root_rotation, 0., [0.; 3]).unwrap();
        let feet = contact_joints(set, clip).unwrap();
        let d = set.duration(clip).unwrap();
        let n = 240;
        let dt = d / n as f32;
        let mut speeds = Vec::new();
        for &f in &feet {
            let p: Vec<[f32; 3]> = (0..=n).map(|k| {
                let m = d2r_animation::multiply(&set.pose_matrices(clip, (k as f32 * dt).min(d - 1e-4)).unwrap().world[f], &world);
                [m[12], m[13], m[14]]
            }).collect();
            let (lo, hi) = p.iter().fold((f32::MAX, f32::MIN), |(a, b), q| (a.min(q[1]), b.max(q[1])));
            let cut = lo + 0.15 * (hi - lo);
            for k in 0..n {
                if p[k][1] <= cut && p[k + 1][1] <= cut {
                    speeds.push((p[k + 1][0] - p[k][0]).hypot(p[k + 1][2] - p[k][2]) / dt);
                }
            }
        }
        speeds.sort_by(f32::total_cmp);
        speeds.get(speeds.len() / 2).copied().unwrap_or(0.)
    }

    /// Every installed class in one launch: the run-stop states and their clips of every family resolve from the
    /// state machine, the hth stop clips are in the bundle, and the actor plays Run -> stop -> Neutral (field),
    /// Run -> town stop -> TownNeutral, a new move interrupting the stop, and Walk -> Neutral by the table crossfade.
    #[cfg(feature = "map-shadow")]
    #[test]
    #[ignore = "requires installed hero assets (D2R_GAME_FILES)"]
    fn installed_run_stops_of_every_class_resolve_and_play() {
        use crate::classes::{PLRMODE_TXT, hero_classes};
        use crate::map_actor::{ActorSet, PlayerActor};
        use crate::map_avatar::excel_rows;
        use d2r_assets::actor::read_actor_definition;
        use d2r_assets::source::AssetSource;
        let mut source = super::installed_source();
        let plrmode = excel_rows(&mut source, PLRMODE_TXT).expect("plrmode");
        let classes = hero_classes(&mut source).expect("classes");
        assert!(classes.len() >= 8, "{} classes", classes.len());
        let dt = 1. / 60.;
        let mut failures = Vec::new();
        for hero in &classes {
            let entity = hero.entity();
            let def = read_actor_definition(source.read(&entity).unwrap().bytes(), "lit").unwrap();
            let states: serde_json::Value = serde_json::from_slice(source.read(&def.state_machine).unwrap().bytes()).unwrap();
            let s = stops(&states, &plrmode).unwrap_or_else(|e| panic!("{}: {e}", hero.name));
            let field = s.field.clone().unwrap_or_else(|| panic!("{}: no field run stop", hero.name));
            let fams: Vec<String> = s.run.clips.iter().map(|(f, _)| format!("{f}:{}{}", field.clips.get(f).map_or("-", |_| "F"), s.town.as_ref().and_then(|t| t.clips.get(f)).map_or("-", |_| "T"))).collect();
            println!("runstop {} field {} town {:?} families {fams:?}", hero.name, field.label, s.town.as_ref().map(|t| &t.label));
            let (rows, notes) = full_clips(&states, &plrmode);
            assert!(notes.is_empty(), "{}: {notes:?}", hero.name);
            let clip = |m: Locomotion| rows.iter().find(|r| r.0 == m).unwrap().clone();
            let (neutral, walk, run, town) = (clip(Locomotion::Neutral), clip(Locomotion::Walk), clip(Locomotion::Run), clip(Locomotion::TownNeutral));
            let wanted = s.clips_for(&[run.2.as_str()]);
            let present = present_clips(&mut source, &entity, wanted.clone());
            if present != wanted {
                failures.push(format!("{}: stop clips {wanted:?}, bundle has {present:?}", hero.name));
                continue;
            }
            let mut names: Vec<&str> = rows.iter().map(|r| r.2.as_str()).collect();
            names.extend(present.iter().map(String::as_str));
            let set = ActorSet::load(&mut source, &entity, "lit", &names, 0).unwrap();
            let mut a = PlayerActor::new(set, &neutral.2, &run.2).unwrap();
            a.set_class_graph(&states, &neutral.1, &run.1);
            assert!(a.enable_locomotion(&rows).is_empty());
            let n = a.enable_stops(&s);
            assert!(n.is_empty(), "{}: {n:?}", hero.name);
            let stop_town = s.town.as_ref().map_or(&field, |t| t);
            let mut x = 0f32;
            let mut step = |a: &mut PlayerActor, mode: Locomotion, moving: bool| {
                assert!(a.apply_hero_motion(HeroMotion { mode, rate: 1. }));
                x += if moving { 0.05 } else { 0. };
                a.set_player([x, 0., 0.], moving, dt);
            };
            let fade_of = |a: &PlayerActor| a.fade_now().map(|(c, _, s)| (c.to_string(), s));
            let expect_fade = |from_clip: &str, v: Option<f32>| v.filter(|v| *v > dt).map(|v| (from_clip.to_string(), v));
            for (label, standing, stop) in [("field", &neutral, &field), ("town", &town, stop_town)] {
                let stop_clip = stop.clips["hth"].clone();
                for _ in 0..10 {
                    step(&mut a, Locomotion::Run, true);
                }
                step(&mut a, standing.0, false);
                let playing = a.stop().map(|(c, _)| c.to_string());
                if playing.as_deref() != Some(stop_clip.as_str()) || a.action().is_some() {
                    failures.push(format!("{} {label}: stop {playing:?}, expected {stop_clip}", hero.name));
                    continue;
                }
                let into = xfade(&states, &run.1, &stop.label);
                if fade_of(&a) != expect_fade(&run.2, into) {
                    failures.push(format!("{} {label}: entry fade {:?}, source Run -> {} {into:?}", hero.name, fade_of(&a), stop.label));
                }
                let mut frames = 1;
                while a.stop().is_some() && frames < 600 {
                    step(&mut a, standing.0, false);
                    frames += 1;
                }
                let key = a.pose_key_now().unwrap();
                let out = xfade(&states, &stop.label, &standing.1);
                println!("runstop {} {label}: {stop_clip} {} frames ({:.3} s), Run -> stop {into:?} s, stop -> {} {out:?} s, after {} fade {:?}", hero.name, frames, frames as f32 * dt, standing.1, key.clip, fade_of(&a));
                if key.clip != standing.2 {
                    failures.push(format!("{} {label}: after the stop draws {}, expected {}", hero.name, key.clip, standing.2));
                }
                if out.is_some_and(|v| v > 0.) && fade_of(&a).map(|f| f.0) != Some(stop_clip.clone()) {
                    failures.push(format!("{} {label}: no stop -> standing fade ({:?}, source {out:?})", hero.name, fade_of(&a)));
                }
                for _ in 0..30 {
                    step(&mut a, standing.0, false);
                }
            }
            // A new move during the stop interrupts it (stop -> Run crossfade).
            for _ in 0..10 {
                step(&mut a, Locomotion::Run, true);
            }
            step(&mut a, Locomotion::Neutral, false);
            step(&mut a, Locomotion::Neutral, false);
            step(&mut a, Locomotion::Run, true);
            let key = a.pose_key_now().unwrap();
            let back = xfade(&states, &field.label, &run.1);
            if a.stop().is_some() || key.clip != run.2 || fade_of(&a) != expect_fade(&field.clips["hth"], back) {
                failures.push(format!("{}: interrupt draws {} stop {:?} fade {:?} (source stop -> Run {back:?})", hero.name, key.clip, a.stop(), fade_of(&a)));
            }
            for _ in 0..30 {
                step(&mut a, Locomotion::Neutral, false);
            }
            // Walk -> Neutral: no stop clip; the walk loop fades by the table item.
            for _ in 0..10 {
                step(&mut a, Locomotion::Walk, true);
            }
            step(&mut a, Locomotion::Neutral, false);
            let w = xfade(&states, &walk.1, &neutral.1);
            println!("runstop {} walk: Walk -> Neutral {w:?} s, fade {:?}", hero.name, fade_of(&a));
            if a.stop().is_some() || a.pose_key_now().unwrap().clip != neutral.2 || fade_of(&a) != expect_fade(&walk.2, w) {
                failures.push(format!("{}: walk stop draws {} stop {:?} fade {:?} (source {w:?})", hero.name, a.pose_key_now().unwrap().clip, a.stop(), fade_of(&a)));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Every installed class in one launch: the entity's traversal component names states the state machine has
    /// (or reports the ones it lacks), and with the start and turn switches on the actor plays Run_Start from
    /// standing, a 180-degree turn on a reversal and no stop after a run shorter than runStopRequiredTimeRunning.
    #[cfg(feature = "map-shadow")]
    #[test]
    #[ignore = "requires installed hero assets (D2R_GAME_FILES) and --test-threads 1 for the traversal switches"]
    fn installed_traversal_components_name_their_states_and_play_behind_the_switches() {
        use crate::classes::{PLRMODE_TXT, hero_classes};
        use crate::map_actor::{ActorSet, PlayerActor};
        use crate::map_avatar::excel_rows;
        use d2r_assets::actor::read_actor_definition;
        use d2r_assets::source::AssetSource;
        assert!(crate::heading64::turn_on(), "requires the default turn law");
        assert!(crate::map_actor::cast_face_fix_on(), "requires the default cast facing lock");
        let mut source = super::installed_source();
        // SAFETY: the installed tests run on one thread (--test-threads 1); the switches are removed at the end.
        unsafe {
            std::env::set_var(START_ENV, "1");
            std::env::set_var(TURN_ENV, "1");
        }
        let plrmode = excel_rows(&mut source, PLRMODE_TXT).expect("plrmode");
        let classes = hero_classes(&mut source).expect("classes");
        let dt = 1. / 60.;
        let mut failures = Vec::new();
        let mut held_turns = 0;
        let mut stepped_turns = 0;
        for code in ["ama", "sor", "nec", "pal", "bar", "dru", "ass", "war"] {
            if !classes.iter().any(|hero| hero.code == code) {
                failures.push(format!("missing installed class {code}"));
            }
        }
        for hero in &classes {
            let entity = hero.entity();
            let bytes = source.read(&entity).unwrap().bytes().to_vec();
            let def = read_actor_definition(&bytes, "lit").unwrap();
            let states: serde_json::Value = serde_json::from_slice(source.read(&def.state_machine).unwrap().bytes()).unwrap();
            let Some(tr) = Traversal::of_entity_bytes(&bytes) else {
                failures.push(format!("{}: no TraversalAnimationComponent", hero.name));
                continue;
            };
            let s = stops(&states, &plrmode).unwrap().with_traversal(&states, Some(tr.clone()));
            let has = |n: &str| states["states"].as_array().unwrap().iter().any(|x| label(x).eq_ignore_ascii_case(n));
            let named = [&tr.run_start, &tr.run_stop, &tr.run_start_town, &tr.run_stop_town, &tr.turn_cw, &tr.turn_ccw, &tr.turn_cw_town, &tr.turn_ccw_town];
            let missing: Vec<&String> = named.iter().copied().filter(|n| !has(n)).collect();
            println!(
                "traversal {} start {} / {} stop {} / {} turns {} {} / {} {} min run {} s skip {} s turn {} deg cooldown {} s turn rate mouse {:?} deg/s; states missing {missing:?}",
                hero.name, tr.run_start, tr.run_start_town, tr.run_stop, tr.run_stop_town, tr.turn_cw, tr.turn_ccw, tr.turn_cw_town, tr.turn_ccw_town,
                tr.run_stop_required_time_running, tr.stop_to_start_run_skip_window, tr.turn180_threshold_mouse, tr.turn180_cooldown, tr.run_turn_rate_mouse
            );
            let (rows, _) = full_clips(&states, &plrmode);
            let clip = |m: Locomotion| rows.iter().find(|r| r.0 == m).unwrap().clone();
            let (neutral, run) = (clip(Locomotion::Neutral), clip(Locomotion::Run));
            let wanted = s.clips_for(&[run.2.as_str()]);
            let present = present_clips(&mut source, &entity, wanted.clone());
            if present != wanted {
                failures.push(format!("{}: one-shot clips {wanted:?}, bundle has {present:?}", hero.name));
                continue;
            }
            let (Some(start), Some(cw), Some(ccw)) = (s.start.as_ref(), s.turns[0].as_ref(), s.turns[1].as_ref()) else {
                failures.push(format!("{}: start {:?} cw {:?} ccw {:?}", hero.name, s.start.is_some(), s.turns[0].is_some(), s.turns[1].is_some()));
                continue;
            };
            let mut names: Vec<&str> = rows.iter().map(|r| r.2.as_str()).collect();
            names.extend(present.iter().map(String::as_str));
            let set = ActorSet::load(&mut source, &entity, "lit", &names, 0).unwrap();
            let mut a = PlayerActor::new(set, &neutral.2, &run.2).unwrap();
            a.set_class_graph(&states, &neutral.1, &run.1);
            assert!(a.enable_locomotion(&rows).is_empty());
            let n = a.enable_stops(&s);
            assert!(n.is_empty(), "{}: {n:?}", hero.name);
            a.set_heading64(true); // the turn law on the 64 steps, as the client hosts
            let rot = a.turn_rot().to_vec();
            println!("traversal {}: turn clip body turns {rot:?} (degrees, first to last frame)", hero.name);
            let mut at = [0f32, 0., 0.];
            let mut step = |a: &mut PlayerActor, mode: Locomotion, dir: f32| {
                assert!(a.apply_hero_motion(HeroMotion { mode, rate: 1. }));
                at[0] += dir * 0.05;
                a.set_player(at, mode.moving(), dt);
            };
            for _ in 0..20 {
                step(&mut a, Locomotion::Neutral, 0.);
            }
            step(&mut a, Locomotion::Run, 1.);
            let shot = |a: &PlayerActor| a.stop().map(|(c, _)| c.to_string());
            if shot(&a).as_deref() != start.clips.get("hth").map(String::as_str) || a.action().is_some() {
                failures.push(format!("{}: run from standing plays {:?}, expected the start {:?}", hero.name, shot(&a), start.clips.get("hth")));
            }
            let mut frames = 1;
            while shot(&a).is_some() && frames < 600 {
                step(&mut a, Locomotion::Run, 1.);
                frames += 1;
            }
            let after_start = a.pose_key_now().unwrap().clip;
            for _ in 0..30 {
                step(&mut a, Locomotion::Run, 1.);
            }
            // reversal: +x -> -x (headings 56 -> 24 on the 64 steps)
            let (yaw_before, law_before) = (a.yaw(), a.turn());
            step(&mut a, Locomotion::Run, -1.);
            let turn = shot(&a);
            // A half turn takes the negative step. The new target must register on entry, even
            // when the clip itself supplies the body rotation and holds the drawn facing.
            let entry = a.turn();
            let turned = turn.is_some() && turn.as_deref() == ccw.clips.get("hth").map(String::as_str)
                && turn.as_deref() != cw.clips.get("hth").map(String::as_str);
            println!("traversal {}: start {:?} {frames} frames ({:.3} s), then {after_start}; reversal plays {turn:?}", hero.name, start.clips.get("hth"), frames as f32 * dt);
            if after_start != run.2 || !turned || a.action().is_some() || (entry.new, entry.step) != (24, -8) {
                failures.push(format!("{}: after the start {after_start} (expected {}), reversal {turn:?} (expected CCW), action {:?}, law {entry:?}", hero.name, run.2, a.action()));
            }
            if law_before.dir != Some(56) {
                failures.push(format!("{}: the run along +x draws {:?}, expected heading 56", hero.name, law_before.dir));
            }
            // No double turn: a clip that turns the body holds the drawn facing, and the law's turn ends with it.
            let holds = turn.as_deref().is_some_and(|c| rot.iter().any(|(r, d)| r == c && d.abs() >= TURN_CLIP_DEG));
            let mut turn_frames = 0;
            let mut headings = vec![law_before.dir];
            while a.stop().is_some() && turn_frames < 600 {
                if holds && a.yaw() != yaw_before {
                    failures.push(format!("{}: the drawn facing turns during the body-turning clip {turn:?}", hero.name));
                    break;
                }
                headings.push(a.turn().dir);
                turn_frames += 1;
                step(&mut a, Locomotion::Run, -1.);
            }
            // At 60 Hz we see every 25 Hz law step, regardless of the initial clock phase.
            headings.dedup();
            if holds && headings == [Some(56)] {
                held_turns += 1;
            } else if !holds && headings == [Some(56), Some(48), Some(40), Some(32), Some(24)] {
                stepped_turns += 1;
            } else {
                failures.push(format!("{}: unexpected headings {headings:?} during {turn:?}, holds {holds}", hero.name));
            }
            // Check the first frame back in the run loop, without a grace period for a late turn.
            let law_after = a.turn();
            println!("traversal {}: reversal law {:?} -> {:?}, clip holds {holds}, {turn_frames} frames of clip", hero.name, law_before.dir, law_after.dir);
            let after_turn = a.pose_key_now().unwrap().clip;
            if a.stop().is_some() || law_after.dir != Some(24) || after_turn != run.2 {
                failures.push(format!("{}: expected run at heading 24 on turn exit, got {after_turn}, law {law_after:?}", hero.name));
            }
            for _ in 0..30 {
                step(&mut a, Locomotion::Neutral, 0.);
            }
            // A run shorter than runStopRequiredTimeRunning ends without the stop (the start ends with it).
            step(&mut a, Locomotion::Run, 1.);
            step(&mut a, Locomotion::Run, 1.);
            step(&mut a, Locomotion::Neutral, 0.);
            if tr.run_stop_required_time_running > 2. * dt && shot(&a).is_some() {
                failures.push(format!("{}: a {:.3} s run plays {:?}", hero.name, 2. * dt, shot(&a)));
            }
            // Explicit facing wins over travel on the same frame, then a non-traversal action
            // keeps the lock independently. Use the loaded neutral clip as a one-shot action.
            a.face([a.at()[0], 0., 1.]);
            let facing = (a.yaw(), a.turn());
            step(&mut a, Locomotion::Run, 1.);
            if facing.1.dir != Some(8) || a.action().is_some() || (a.yaw(), a.turn()) != facing {
                failures.push(format!("{}: same-frame travel overwrote explicit +z facing: {:?}", hero.name, a.turn()));
            }
            a.play_action(&neutral.2).unwrap();
            step(&mut a, Locomotion::Run, 1.);
            if a.action() != Some(neutral.2.as_str()) || (a.yaw(), a.turn()) != facing {
                failures.push(format!("{}: travel during action {:?} lost +z facing: {:?}", hero.name, a.action(), a.turn()));
            }
        }
        unsafe {
            std::env::remove_var(START_ENV);
            std::env::remove_var(TURN_ENV);
        }
        if held_turns == 0 || stepped_turns == 0 {
            failures.push(format!("expected both reversal paths, got {held_turns} held and {stepped_turns} stepped"));
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Foot slide of every installed class (one launch): the stance foot's ground speed of each locomotion clip at
    /// the source rate against the base ground speed (charstats velocity, `d2r-client` `locomotion` module note:
    /// walk `WalkVelocity * 3.125` HD/s, run `RunVelocity * 3.125`). Also the clip swap, the rate on the loop clock and
    /// a cast action winning over the loop, on the Sorceress actor.
    #[cfg(feature = "map-shadow")]
    #[test]
    #[ignore = "requires installed hero assets (D2R_GAME_FILES)"]
    fn installed_locomotion_clips_plant_their_feet_at_the_source_rate() {
        use crate::classes::{PLRMODE_TXT, hero_classes};
        use crate::map_actor::{ActorSet, PlayerActor, actor_world};
        use crate::map_avatar::excel_rows;
        use d2r_assets::actor::read_actor_definition;
        use d2r_assets::source::AssetSource;
        let mut source = super::installed_source();
        let plrmode = excel_rows(&mut source, PLRMODE_TXT).expect("plrmode");
        let charstats = excel_rows(&mut source, "data/global/excel/charstats.txt").expect("charstats");
        let mut worst: f32 = 0.;
        for (class, hero) in hero_classes(&mut source).expect("classes").iter().enumerate() {
            let entity = hero.entity();
            let def = read_actor_definition(source.read(&entity).unwrap().bytes(), "lit").unwrap();
            let states: serde_json::Value = serde_json::from_slice(source.read(&def.state_machine).unwrap().bytes()).unwrap();
            let (rows, notes) = full_clips(&states, &plrmode);
            assert!(notes.is_empty(), "class {class}: {notes:?}");
            let c = charstats.iter().find(|r| r.get("class").map(|v| v.trim()) == Some(hero.name.as_str())).expect("charstats row");
            let v = |k: &str| c[k].trim().parse::<f32>().unwrap();
            let (walk, run) = (v("WalkVelocity"), v("RunVelocity"));
            let names: Vec<&str> = rows.iter().map(|r| r.2.as_str()).collect();
            let set = ActorSet::load(&mut source, &entity, "lit", &names, 0).unwrap();
            let world = actor_world(set.root_rotation, 0., [0.; 3]).unwrap();
            for (mode, _, clip) in rows.iter().filter(|r| r.0.moving()) {
                let feet = contact_joints(&set, clip).unwrap();
                let names: Vec<&str> = feet.iter().map(|&i| set.skeleton().bones[i].name.as_str()).collect();
                assert!(!feet.is_empty(), "class {class} {clip}: no contact joint");
                println!("footslide class {class} {} {clip} contact joints {names:?}", hero.name);
                let ground = if *mode == Locomotion::Run { run } else { walk } * 3.125; // HD/s at rate 1.0
                let d = set.duration(clip).unwrap();
                let n = 240;
                let dt = d / n as f32;
                // Per foot: positions in the yaw-0 actor frame; stance = the lowest 15% of its height range.
                let mut speeds = Vec::new();
                for &f in &feet {
                    let p: Vec<[f32; 3]> = (0..=n).map(|k| {
                        let m = d2r_animation::multiply(&set.pose_matrices(clip, (k as f32 * dt).min(d - 1e-4)).unwrap().world[f], &world);
                        [m[12], m[13], m[14]]
                    }).collect();
                    let (lo, hi) = p.iter().fold((f32::MAX, f32::MIN), |(a, b), q| (a.min(q[1]), b.max(q[1])));
                    let cut = lo + 0.15 * (hi - lo);
                    for k in 0..n {
                        if p[k][1] <= cut && p[k + 1][1] <= cut {
                            speeds.push((p[k + 1][0] - p[k][0]).hypot(p[k + 1][2] - p[k][2]) / dt);
                        }
                    }
                }
                speeds.sort_by(f32::total_cmp);
                let stance = speeds[speeds.len() / 2];
                let ratio = stance / ground;
                println!("footslide class {class} {} {mode:?} {clip}: clip {d:.4} s, stance foot {stance:.3} HD/s, ground {ground:.3} HD/s at rate 1.0, ratio {ratio:.3}, slide {:.3} HD/s ({} stance samples)", hero.name, (stance - ground).abs(), speeds.len());
                worst = worst.max((ratio - 1.).abs());
            }
            if class == 1 {
                let mut a = PlayerActor::new(set, &rows[0].2, &rows[4].2).unwrap();
                a.set_class_graph(&states, &rows[0].1, &rows[4].1);
                assert!(a.enable_locomotion(&rows).is_empty());
                assert!(a.apply_hero_motion(HeroMotion { mode: Locomotion::Walk, rate: 1.25 }));
                a.set_player([0.; 3], true, 0.1); // standing -> moving restarts the loop at 0 (host rule)
                a.set_player([0.; 3], true, 0.1);
                let (moving, standing, rate) = a.locomotion();
                assert_eq!((moving, standing, rate), (rows[2].2.as_str(), rows[0].2.as_str(), 1.25));
                assert!((a.pose_key_now().unwrap().t - 0.125).abs() < 1e-5, "the walk loop advances 0.1 s x 1.25");
                assert!(a.apply_hero_motion(HeroMotion { mode: Locomotion::Run, rate: 1. }));
                assert_eq!(a.pose_key_now().unwrap().t, 0., "a changed moving clip restarts at phase 0");
                assert!(a.apply_hero_motion(HeroMotion { mode: Locomotion::TownNeutral, rate: 1. }));
                a.set_player([0.; 3], false, 0.1);
                assert_eq!(a.pose_key_now().unwrap().clip, rows[1].2, "standing in town draws TownNeutral");
                // A cast action wins over the loop and keeps the real clock.
                a.play_action(&rows[1].2).unwrap();
                assert!(a.apply_hero_motion(HeroMotion { mode: Locomotion::Run, rate: 2. }));
                a.set_player([1., 0., 0.], true, 0.1);
                let key = a.pose_key_now().unwrap();
                assert_eq!(a.action(), Some(rows[1].2.as_str()));
                assert!((key.t - 0.1).abs() < 1e-5, "the action clock is not rate-scaled: {}", key.t);
            }
        }
        println!("footslide worst |ratio - 1| = {worst:.3}");
    }

    /// A capture shows a Sorceress with a short staff. Compare the duration and stance-foot share of
    /// every weapon family's walk / town walk / run clip of every class (one launch), against the base ground speed.
    #[cfg(feature = "map-shadow")]
    #[test]
    #[ignore = "requires installed hero assets (D2R_GAME_FILES)"]
    fn installed_family_locomotion_clips_durations_and_slide() {
        use crate::classes::{PLRMODE_TXT, hero_classes};
        use crate::map_actor::ActorSet;
        use crate::map_avatar::excel_rows;
        use d2r_assets::actor::read_actor_definition;
        use d2r_assets::source::AssetSource;
        let mut source = super::installed_source();
        let plrmode = excel_rows(&mut source, PLRMODE_TXT).expect("plrmode");
        let charstats = excel_rows(&mut source, "data/global/excel/charstats.txt").expect("charstats");
        for (class, hero) in hero_classes(&mut source).expect("classes").iter().enumerate() {
            let entity = hero.entity();
            let def = read_actor_definition(source.read(&entity).unwrap().bytes(), "lit").unwrap();
            let states: serde_json::Value = serde_json::from_slice(source.read(&def.state_machine).unwrap().bytes()).unwrap();
            let c = charstats.iter().find(|r| r.get("class").map(|v| v.trim()) == Some(hero.name.as_str())).expect("charstats row");
            let v = |k: &str| c[k].trim().parse::<f32>().unwrap();
            let (walk, run) = (v("WalkVelocity"), v("RunVelocity"));
            let mut families = std::collections::BTreeSet::new();
            for s in states["states"].as_array().unwrap() {
                if let Some(b) = s["animationBindings"].as_object() {
                    families.extend(b.keys().cloned());
                }
            }
            let mut wanted: Vec<(String, Locomotion, String)> = Vec::new();
            for f in &families {
                for m in [Locomotion::Walk, Locomotion::TownWalk, Locomotion::Run] {
                    if let Ok((_, clip, false)) = family_clip(&states, &plrmode, m.code(), f) {
                        wanted.push((f.clone(), m, clip));
                    }
                }
            }
            // one clip per load: a family whose clip is not installed (for example 1js_run) is skipped, not the class
            for (f, m, clip) in &wanted {
                let set = match ActorSet::load(&mut source, &entity, "lit", &[clip.as_str()], 0) {
                    Ok(s) => s,
                    Err(e) => {
                        println!("familyclip class {class} {} {f} {m:?} {clip}: load failed {e}", hero.name);
                        continue;
                    }
                };
                let ground = if *m == Locomotion::Run { run } else { walk } * 3.125;
                let d = set.duration(clip).unwrap();
                let stance = stance_speed(&set, clip);
                println!("familyclip class {class} {} {f} {m:?} {clip}: clip {d:.4} s ({:.1} frames at 30 fps), stance {stance:.3} HD/s, ground {ground:.3}, ratio {:.3}, stride/cycle {:.3} HD", hero.name, d * 30., stance / ground, stance * d);
            }
        }
    }

}

#[cfg(feature = "map-shadow")]
mod map_actor {
    use crate::map_actor::*;
    use d2r_assets::actor::read_actor_definition;
    use d2r_assets::source::AssetSource;
    use serde_json::{json, Value};

    /// Diablo's DiabFire clip `skill1` (HD state 16, mode 14) per 25 Hz game frame:
    /// clip length, hand / head / pelvis bone heights (model world Y, HD units), to locate the
    /// bend bottom (hands lowest), the rise and the upright raised-hand pose against the release.
    #[test]
    #[ignore = "samples the installed Diablo fire cast pose (D2R_GAME_FILES)"]
    fn diablo_fire_cast_pose_probe() {
        let mut src = super::installed_source();
        let p = PlayerActor::from_entity(&mut src, DIABLO_ENTITY, &["skill1"]).unwrap();
        let names = p.set.bone_names();
        println!("diablo bones {}: {}", names.len(), names.join(" "));
        let pick = |want: &[&str]| -> Vec<(String, usize)> {
            names.iter().enumerate().filter(|(_, n)| { let l = n.to_lowercase(); want.iter().any(|w| l.contains(w)) }).map(|(i, n)| (n.to_string(), i)).collect()
        };
        let bones = pick(&["hand", "head", "pelvis", "spine", "neck", "finger", "wrist", "palm"]);
        let d = p.set.duration("skill1").unwrap();
        println!("skill1 duration {d:.4} s = {:.2} frames at 25 Hz", d * 25.);
        let low = p.bone_lowest_time("skill1", crate::map_avatar::FLAME_CIRCLE_HAND, 1. / 120.).unwrap();
        println!("castev bend (casting hand lowest, 1/120 s): {low:.4} s = 25 Hz frame {:.2}; legacy release {:.2} s", low * 25., crate::map_avatar::FLAME_CIRCLE_RELEASE_S);
        assert!(low > crate::map_avatar::FLAME_CIRCLE_RELEASE_S && low < d);
        let mut f = 0u32;
        loop {
            let t = f as f32 / 25.;
            if t > d + 1e-4 {
                break;
            }
            let q = p.set.pose_matrices("skill1", t.min(d - 1e-4)).unwrap();
            let top = q.world.iter().map(|m| m[13]).fold(f32::MIN, f32::max);
            let cols: Vec<String> = bones.iter().map(|(n, i)| format!("{n}={:.2}", q.world[*i][13])).collect();
            println!("f25 {f:2} t {t:.3} top {top:.2} {}", cols.join(" "));
            f += 1;
        }
    }

    /// The cuts per avatar skill with the blend off and on, 60 Hz through
    /// `play_action_as` / `set_player` as the host drives them. Metric: the largest bone
    /// world-position jump between two drawn frames (HD).
    /// - start: idle (and run) at every phase of its loop, then the cast; window = the frame
    ///   before the cast through the end of the longest source crossfade (0.2 s) + 2 frames.
    /// - every later clip change (sequence steps, the end into idle) from idle phase 0: window
    ///   = 1 frame before the change through its crossfade + 2 frames.
    /// - the closest idle phase to the last cast pose as a candidate entry phase, for the report.
    #[test]
    #[ignore = "measures installed Sorceress and Diablo skill animation blends (D2R_GAME_FILES)"]
    fn blend_cuts_per_skill() {
        use crate::map_avatar::{DIABLO_TIMELINES, SKILLS_TXT, excel_rows, sequence_name, skill_clip, skill_fade_state, skill_sequence};
        let mut src = super::installed_source();
        let dt = 1f32 / 60.;
        let jump = |a: &d2r_animation::Pose, b: &d2r_animation::Pose| -> f32 {
            a.world.iter().zip(&b.world).map(|(x, y)| ((x[12] - y[12]).powi(2) + (x[13] - y[13]).powi(2) + (x[14] - y[14]).powi(2)).sqrt()).fold(0., f32::max)
        };
        let skills = excel_rows(&mut src, SKILLS_TXT).unwrap();
        let tl: Value = serde_json::from_slice(src.read(DIABLO_TIMELINES).unwrap().bytes()).unwrap();
        let empty = json!({});
        for (avatar, entity, list) in [
            ("Sorceress", SORCERESS_ENTITY, vec![(36u32, "SC", "Fire Bolt 36 (generic Cast)"), (41, "SC", "Inferno 41 (own state)")]),
            ("Diablo", DIABLO_ENTITY, vec![(195, "S1", "DiabFire 195"), (194, "S2", "DiabCold 194"), (197, "S3", "DiabWall 197 / PrimeFirewall 188 / DiabPrison 199 (skill3)"), (193, "SC", "DiabLight 193"), (198, "seq_diablorun", "DiabRun 198")]),
        ] {
            let def = read_actor_definition(src.read(entity).unwrap().bytes(), "lit").unwrap();
            let states: Value = serde_json::from_slice(src.read(&def.state_machine).unwrap().bytes()).unwrap();
            let timelines = if avatar == "Diablo" { &tl } else { &empty };
            let mut plan = Vec::new();
            for (id, mode, label) in list {
                let row = skills.iter().find(|r| r.get("*Id").map(String::as_str) == Some(&id.to_string())).unwrap();
                let (state, clip) = skill_clip(&states, id, mode).unwrap();
                let state = skill_fade_state(&states, id, &state);
                let seq = if avatar == "Diablo" { skill_sequence(&states, timelines, row, id, &clip).unwrap().map(|(s, _)| s) } else { None };
                plan.push((id, label, state, clip, seq));
            }
            let mut clips: Vec<String> = plan.iter().map(|p| p.3.clone()).collect();
            clips.extend(plan.iter().flat_map(|p| p.4.iter().flatten().map(|s| s.clip.clone())));
            let refs: Vec<&str> = clips.iter().map(String::as_str).collect();
            let mut actor = PlayerActor::from_entity(&mut src, entity, &refs).unwrap();
            let p = &mut actor;
            for (id, _, _, _, seq) in &plan {
                if let Some(steps) = seq {
                    p.define_sequence(&sequence_name(*id), steps).unwrap();
                }
            }
            let idle = p.idle.clone();
            let di = p.set.duration(&idle).unwrap();
            let window = (0.2f32 / dt).ceil() as usize + 2;
            for (_, label, state, clip, _) in &plan {
                let g = &p.graph;
                let (from, to) = (g.idle.unwrap(), g.resolve(Some(state), clip).unwrap());
                println!("{avatar} {label}: state {} crossfades: Neutral -> it {:?}, it -> Neutral {:?}", g.name(to), g.crossfade(from, to), g.crossfade(to, from));
            }
            for (id, label, state, clip, seq) in &plan {
                let action = if seq.is_some() { sequence_name(*id) } else { clip.clone() };
                for blend in [false, true] {
                    p.blend_on = blend;
                    // Start, from every idle / run phase.
                    for running in [false, true] {
                        let from = if running { p.run.clone() } else { idle.clone() };
                        let d = p.set.duration(&from).unwrap();
                        let (mut worst, mut at) = (0f32, 0f32);
                        let mut ph = 0.;
                        while ph < d {
                            p.place([0.; 3], p.yaw());
                            p.running = running;
                            p.clip_t = ph;
                            let mut prev = p.set.pose_matrices_key(&p.pose_key_now().unwrap()).unwrap();
                            p.play_action_as(&action, Some(state)).unwrap();
                            let mut m = 0f32;
                            for k in 0..window {
                                if k > 0 {
                                    p.set_player([0.; 3], running, dt);
                                }
                                let now = p.set.pose_matrices_key(&p.pose_key_now().unwrap()).unwrap();
                                m = m.max(jump(&prev, &now));
                                prev = now;
                            }
                            if m > worst {
                                (worst, at) = (m, ph);
                            }
                            ph += dt;
                        }
                        println!("{avatar} {label} blend {}: start from {} largest frame step {worst:.3} HD (at phase {at:.3})", if blend { "ON" } else { "off" }, if running { "run" } else { "idle" });
                    }
                    // Later clip changes from idle phase 0.
                    p.place([0.; 3], p.yaw());
                    p.play_action_as(&action, Some(state)).unwrap();
                    let mut prev_key = p.pose_key_now().unwrap();
                    let mut prev = p.set.pose_matrices_key(&prev_key).unwrap();
                    let mut steps: Vec<(f32, f32, String)> = Vec::new();
                    let mut open: Option<(usize, f32, String)> = None;
                    let mut last_cast = None;
                    let mut k = 0usize;
                    loop {
                        let was_action = p.action.is_some();
                        p.set_player([0.; 3], false, dt);
                        k += 1;
                        let key = p.pose_key_now().unwrap();
                        let now = p.set.pose_matrices_key(&key).unwrap();
                        let j = jump(&prev, &now);
                        if key.clip != prev_key.clip {
                            if let Some((_, m, name)) = open.take() {
                                steps.push((m, 0., name));
                            }
                            if was_action && p.action.is_none() {
                                last_cast = Some(prev_key.clone());
                            }
                            open = Some((k + window, j, format!("{} -> {}", prev_key.clip, key.clip)));
                        } else if let Some((until, m, _)) = open.as_mut() {
                            *m = m.max(j);
                            if k >= *until {
                                let (_, m, name) = open.take().unwrap();
                                steps.push((m, 0., name));
                            }
                        }
                        prev = now;
                        prev_key = key;
                        if p.action.is_none() && p.fade.is_none() && open.is_none() {
                            break;
                        }
                    }
                    for (m, _, name) in &steps {
                        println!("{avatar} {label} blend {}: {name} largest frame step {m:.3} HD", if blend { "ON" } else { "off" });
                    }
                    if blend {
                        // Find the candidate idle entry phase closest to the last cast pose.
                        let lc = last_cast.unwrap();
                        let end = p.set.pose_matrices_key(&PoseKey::plain(&lc.clip, lc.t)).unwrap();
                        let mut best = (f32::MAX, 0f32);
                        let mut ph = 0.;
                        while ph < di {
                            let jj = jump(&end, &p.set.pose_matrices(&idle, ph).unwrap());
                            if jj < best.0 {
                                best = (jj, ph);
                            }
                            ph += dt;
                        }
                        let zero = jump(&end, &p.set.pose_matrices(&idle, 0.).unwrap());
                        println!("{avatar} {label}: last cast pose {} t {:.4}: idle phase 0 distance {zero:.3}; closest idle phase {:.3} distance {:.3} HD", lc.clip, lc.t, best.1, best.0);
                    }
                }
            }
            let mut ph = 0.;
            let mut idle_step = 0f32;
            while ph + dt < di {
                idle_step = idle_step.max(jump(&p.set.pose_matrices(&idle, ph).unwrap(), &p.set.pose_matrices(&idle, ph + dt).unwrap()));
                ph += dt;
            }
            println!("{avatar}: largest idle step {idle_step:.3} HD");
        }
    }

    /// DiabLight 193 and DiabRun 198 with their original step sequences
    /// (`map_avatar::skill_sequence` over the installed state machine, timelines and
    /// skills.txt), stepped at 60 Hz through `set_player` after 37 idle frames. Per skill it
    /// prints the steps, every frame-to-frame jump where the clip changes (step cuts and the
    /// hand-over to idle), the largest jump between two frames of one clip, and the end jump of
    /// step 0 alone (the host before seq).
    #[test]
    #[ignore = "plays installed Diablo skill sequences (D2R_GAME_FILES)"]
    fn diablo_sequences_end_in_idle() {
        use crate::map_avatar::{DIABLO_TIMELINES, SKILLS_TXT, excel_rows, sequence_name, skill_clip, skill_sequence};
        let mut src = super::installed_source();
        let dt = 1. / 60.;
        let jump = |a: &d2r_animation::Pose, b: &d2r_animation::Pose| -> f32 {
            a.world.iter().zip(&b.world).map(|(x, y)| ((x[12] - y[12]).powi(2) + (x[13] - y[13]).powi(2) + (x[14] - y[14]).powi(2)).sqrt()).fold(0., f32::max)
        };
        let jump1 = |a: &d2r_animation::Pose, b: &d2r_animation::Pose, i: usize| -> f32 {
            let (x, y) = (a.world[i], b.world[i]);
            ((x[12] - y[12]).powi(2) + (x[13] - y[13]).powi(2) + (x[14] - y[14]).powi(2)).sqrt()
        };
        let def = read_actor_definition(src.read(DIABLO_ENTITY).unwrap().bytes(), "lit").unwrap();
        let states: Value = serde_json::from_slice(src.read(&def.state_machine).unwrap().bytes()).unwrap();
        let timelines: Value = serde_json::from_slice(src.read(DIABLO_TIMELINES).unwrap().bytes()).unwrap();
        let skills = excel_rows(&mut src, SKILLS_TXT).unwrap();
        let mut seqs = Vec::new();
        for (id, mode) in [(193u32, "SC"), (198, "seq_diablorun")] {
            let row = skills.iter().find(|r| r.get("*Id").map(String::as_str) == Some(&id.to_string())).unwrap();
            let (_, step0) = skill_clip(&states, id, mode).unwrap();
            let (steps, notes) = skill_sequence(&states, &timelines, row, id, &step0).unwrap().expect("a sequence");
            seqs.push((id, step0, steps, notes));
        }
        let clips: Vec<String> = seqs.iter().flat_map(|(_, _, s, _)| s.iter().map(|st| st.clip.clone())).collect();
        let refs: Vec<&str> = clips.iter().map(String::as_str).collect();
        let mut actor = PlayerActor::from_entity(&mut src, DIABLO_ENTITY, &refs).unwrap();
        let p = &mut actor;
        let idle = p.idle.clone();
        for (id, step0, steps, notes) in &seqs {
            let name = sequence_name(*id);
            let total = p.define_sequence(&name, steps).unwrap();
            println!("Diablo {id}: steps {:?} total {total:.4} s; {}", p.sequence(&name).unwrap(), notes.join(" | "));
            p.place([0.; 3], p.yaw());
            for _ in 0..37 {
                p.set_player([0.; 3], false, dt);
            }
            assert_eq!(p.play_action(&name).unwrap(), total);
            let mut prev = p.skin_key_at(p.action.as_ref(), p.clip_t).unwrap();
            let mut frames = 1;
            let mut within = 0f32;
            let mut within_at = String::new();
            while p.action.is_some() {
                p.set_player([0.; 3], false, dt);
                let key = p.skin_key_at(p.action.as_ref(), p.clip_t).unwrap();
                let j = jump(&p.set.pose_matrices(&prev.0, prev.1).unwrap(), &p.set.pose_matrices(&key.0, key.1).unwrap());
                if key.0 != prev.0 {
                    let (a, b) = (p.set.pose_matrices(&prev.0, prev.1).unwrap(), p.set.pose_matrices(&key.0, key.1).unwrap());
                    let worst = (0..a.world.len()).max_by(|&x, &y| jump1(&a, &b, x).total_cmp(&jump1(&a, &b, y))).unwrap();
                    println!("  frame {frames}: {} t {:.4} -> {} t {:.4}: jump {j:.3} HD (bone {}; root bone 0 moves {:.3})", prev.0, prev.1, key.0, key.1, p.set.bone_names()[worst], jump1(&a, &b, 0));
                } else {
                    if j > within {
                        within_at = format!("{} t {:.4}", key.0, key.1);
                    }
                    within = within.max(j);
                }
                prev = key;
                frames += 1;
            }
            assert_eq!(prev.0, idle);
            assert!(prev.1 >= 0. && prev.1 < dt + 1e-6, "{id}: idle starts at phase {}", prev.1);
            let d0 = p.set.duration(step0).unwrap();
            let alone = jump(&p.set.pose_matrices(step0, (d0 - 1e-4).max(0.)).unwrap(), &p.set.pose_matrices(&idle, 0.).unwrap());
            for st in steps {
                let d = p.set.duration(&st.clip).unwrap();
                let (a, b) = (p.set.pose_matrices(&st.clip, 0.).unwrap(), p.set.pose_matrices(&st.clip, d - 1e-4).unwrap());
                println!("  clip {} {d:.4} s: root bone 0 start {:?} end {:?}", st.clip, &a.world[0][12..15], &b.world[0][12..15]);
            }
            println!("  {frames} frames; largest jump within one clip {within:.3} HD (at {within_at}); before seq ({step0} alone -> idle phase 0) {alone:.3} HD");
        }
    }

    /// Held Inferno channel. The Sorceress Inferno 41 sequence comes from the
    /// installed data. Play SKILL_INFERNO_START hth_cast until its StartUnitSkillStep {41, 1}, then SKILL_INFERNO_LOOP
    /// hth_skill2 looping while held. A 2 s hold gives start -> loop xN -> neutral; a tap gives start -> neutral.
    /// Also prints where the hands point in the loop clip relative to the actor forward (flame direction check).
    #[test]
    #[ignore = "plays the installed Sorceress Inferno sequence (D2R_GAME_FILES)"]
    fn sorceress_inferno_held_loop() {
        use crate::map_avatar::{SKILLS_TXT, SORCERESS_TIMELINES, excel_rows, sequence_name, skill_clip, skill_sequence};
        let mut src = super::installed_source();
        let dt = 1. / 60.;
        let def = read_actor_definition(src.read(SORCERESS_ENTITY).unwrap().bytes(), "lit").unwrap();
        let states: Value = serde_json::from_slice(src.read(&def.state_machine).unwrap().bytes()).unwrap();
        let timelines: Value = serde_json::from_slice(src.read(SORCERESS_TIMELINES).unwrap().bytes()).unwrap();
        let skills = excel_rows(&mut src, SKILLS_TXT).unwrap();
        let row = skills.iter().find(|r| r.get("*Id").map(String::as_str) == Some("41")).unwrap();
        let (_, step0) = skill_clip(&states, 41, "SQ").unwrap();
        let (steps, notes) = skill_sequence(&states, &timelines, row, 41, &step0).unwrap().expect("Inferno has a sequence");
        println!("Inferno 41 steps {steps:?}\n  notes: {}", notes.join(" | "));
        assert_eq!(steps.len(), 2);
        assert_eq!((steps[0].clip.as_str(), &steps[0].length, steps[0].state.as_deref()), ("hth_cast", &StepLength::Seconds(0.266666681), Some("SKILL_INFERNO_START")));
        assert_eq!((steps[1].clip.as_str(), &steps[1].length, steps[1].state.as_deref()), ("hth_skill2", &StepLength::Held, Some("SKILL_INFERNO_LOOP")));
        for (id, mode) in [(49u32, "SQ"), (53, "SQ")] {
            let r = skills.iter().find(|r| r.get("*Id").map(String::as_str) == Some(&id.to_string())).unwrap();
            let (_, c) = skill_clip(&states, id, mode).unwrap();
            assert!(skill_sequence(&states, &timelines, r, id, &c).unwrap().is_none(), "{id}: one own state, no sequence");
        }
        let clips: Vec<String> = steps.iter().map(|s| s.clip.clone()).collect();
        let refs: Vec<&str> = clips.iter().map(String::as_str).collect();
        let mut p = PlayerActor::from_entity(&mut src, SORCERESS_ENTITY, &refs).unwrap();
        let name = sequence_name(41);
        p.define_sequence(&name, &steps).unwrap();
        assert_eq!(p.held_step(&name), Some(1));
        let d_loop = p.set.duration("hth_skill2").unwrap();
        // (label, held frames from the press; release after them)
        for (label, held_frames) in [("hold 2 s", 120usize), ("tap", 0)] {
            p.place([0.; 3], p.yaw());
            for _ in 0..30 {
                p.set_player([0.; 3], false, dt);
            }
            p.set_held(held_frames > 0);
            p.play_action(&name).unwrap();
            let mut log: Vec<(usize, String, String)> = Vec::new();
            let mut loops = 0;
            let mut last_t = -1f32;
            let mut frame = 0usize;
            while p.action.is_some() {
                frame += 1;
                if frame == held_frames {
                    p.set_held(false);
                }
                p.set_player([0.; 3], false, dt);
                let s = p.segment(&p.clock()).unwrap();
                let st = s.state.map(|i| p.graph.name(i).to_string()).unwrap_or_default();
                if log.last().is_none_or(|(_, c, n)| *c != s.clip || *n != st) {
                    log.push((frame, s.clip.clone(), st));
                }
                if s.clip == "hth_skill2" && s.t < last_t {
                    loops += 1;
                }
                last_t = if s.clip == "hth_skill2" { s.t } else { -1. };
                assert!(frame < 600, "{label}: the action never ended");
            }
            let fade = p.fade_now().map(|(c, e, s)| format!("{c} {e:.3}/{s:.3} s"));
            println!("{label}: {} frames; segments {:?}; hth_skill2 wraps {loops}; crossfade into neutral {fade:?}", frame, log);
            let seq: Vec<&str> = log.iter().map(|(_, c, _)| c.as_str()).collect();
            if held_frames > 0 {
                assert_eq!(seq, ["hth_cast", "hth_skill2", p.idle.as_str()], "{label}");
                let entered = log[1].0 as f32 * dt;
                assert!((entered - 0.266666681).abs() <= dt + 1e-4, "loop entered at {entered}");
                let expect = ((held_frames as f32 * dt - 0.266666681) / d_loop).floor() as usize;
                assert!(loops >= expect.saturating_sub(1) && loops <= expect + 1, "{label}: {loops} wraps, expected about {expect}");
                assert!(log[2].0 <= held_frames + 1, "{label}: neutral starts at the release");
            } else {
                assert_eq!(seq, ["hth_cast", p.idle.as_str()], "{label}: no loop without a hold");
            }
        }
        // Flame direction check: the hands in the loop clip relative to the model forward (+Z after the root
        // rotation; `self.forward`), in the actor's ground plane.
        let names = p.set.bone_names().iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let pick = |want: &str| names.iter().position(|n| n == want);
        let fwd = p.forward;
        for bone in ["L_weapon_attach", "R_weapon_attach", "L_hand", "R_hand", "chest"] {
            let Some(i) = pick(bone) else {
                println!("  bone {bone}: not in the skeleton");
                continue;
            };
            let mut m = [0f32; 3];
            for k in 0..16 {
                let w = p.set.pose_matrices("hth_skill2", d_loop * k as f32 / 16.).unwrap().world[i];
                for a in 0..3 {
                    m[a] += w[12 + a] / 16.;
                }
            }
            let (along, side) = (m[0] * fwd[0] + m[2] * fwd[2], m[0] * fwd[2] - m[2] * fwd[0]);
            println!("  hth_skill2 mean {bone} {m:?}: along forward {along:.2} HD, side {side:.2} HD, angle {:.1} deg", side.atan2(along).to_degrees());
        }
        println!("  forward (model) {fwd:?}; forward_check {:?}", p.forward_check);
    }

}

#[cfg(feature = "map-shadow")]
mod map_actor_emissive {
    use crate::map_actor::emissive::*;
    use crate::map_actor::{ActorSet, PreviewAnimation};
    use crate::map_cows::ReadSource;

    #[test]
    #[ignore = "reads installed Wraith, Fire Golem and negative control actor materials"]
    fn installed_bestiary_emissive_groups_and_timeline() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let mut source = ReadSource(&read);
        for (id, intensity) in [("wraith1", 50.), ("firegolem", 100.), ("flyingscimitar", 0.)] {
            let dir = format!("data/hd/character/enemy/{id}");
            let path = format!("{dir}.json");
            let bytes = read(&path).unwrap();
            let definition = d2r_assets::actor::read_actor_definition(&bytes, "lit").unwrap();
            let archive = format!("{dir}/animation/combined.animations");
            let clips: &[&str] = if id == "wraith1" { &["neutral", "death", "dead"] } else { &["neutral"] };
            let set = ActorSet::load_preview(&mut source, &path, &bytes, "lit", &definition, 0,
                PreviewAnimation::Archive(&archive, clips)).unwrap();
            let pose = set.pose("neutral", 0.).unwrap();
            let maximum = pose.meshes.iter().flat_map(|mesh| mesh.groups.iter())
                .map(|group| f32::from_bits(group.block[3])).fold(0., f32::max);
            assert_eq!(maximum, intensity, "{id}");
            assert_eq!(set.has_preview_emissive(), intensity > 0., "{id}");
            if id == "wraith1" {
                let skull = pose.meshes.iter().find(|mesh| mesh.name == "skull_meshShape").unwrap();
                assert_eq!(f32::from_bits(skull.groups[0].block[3]), 50.);
                assert!(skull.groups[0].maps["ORMTexture"].ends_with("/wraith_orm.texture"));
                assert!(skull.groups[0].maps["MaskTexture"].eq_ignore_ascii_case(
                    "data/hd/character/enemy/wraith1/textures/wraith_ktint.texture"));
                let timelines = serde_json::from_slice(&read(&format!("{dir}/animation/combined.timelines")).unwrap()).unwrap();
                let ready = Animation::read(&timelines, &[("skull_meshShape".into(), 0)]);
                assert_eq!(ready.value("neutral", 0, 0.), None);
                assert_eq!(ready.value("death", 0, 0.05), None);
                assert_eq!(ready.value("death", 0, 0.10), Some(50.));
                assert!((ready.value("death", 0, 0.25).unwrap() - 25.).abs() < 1e-4);
                assert_eq!(ready.value("death", 0, 0.5), Some(0.));
                let duration = set.duration("dead").unwrap();
                let pose_time = duration * 0.5;
                assert_eq!(ready.value("dead", 0, sample_seconds("dead", pose_time, 0.016)), None);
                assert_eq!(ready.value("dead", 0, sample_seconds("dead", pose_time, 0.05)), Some(0.));
                assert_eq!(ready.value("death", 0, sample_seconds("death", 0.05, 1.)), None);
            }
        }
        let zombie = ActorSet::load(&mut source, "data/hd/character/enemy/zombie1.json", "lit", &["neutral"], 0).unwrap();
        assert!(!zombie.has_preview_emissive());
        let pose = zombie.pose("neutral", 0.).unwrap();
        assert!(pose.meshes.iter().flat_map(|mesh| mesh.groups.iter()).all(|group| group.block == [0; 4]));
    }
}

#[cfg(feature = "map-shadow")]
mod unit_casters {
    use crate::map_actor_shadow::unit_casters::*;

    #[test]
    fn admission_rules() {
        let base = Admit { shadow_flag: Some(true), corpse: false, opacity: 1., keep_shadow: false };
        assert_eq!(admit(base, true), Ok(()));
        assert_eq!(admit(Admit { shadow_flag: None, ..base }, true), Ok(()));
        assert_eq!(admit(Admit { shadow_flag: Some(false), ..base }, true), Err(Refusal::NoShadowFlag));
        assert_eq!(admit(Admit { corpse: true, ..base }, true), Err(Refusal::Corpse));
        assert_eq!(admit(Admit { corpse: true, ..base }, false), Ok(()));
        assert_eq!(admit(Admit { opacity: 0.5, ..base }, true), Err(Refusal::Fading));
        assert_eq!(admit(Admit { opacity: 0.5, keep_shadow: true, ..base }, true), Err(Refusal::KeepShadowDither));
        assert_eq!(admit(Admit { opacity: 0., ..base }, true), Err(Refusal::Invisible));
        assert_eq!(admit(Admit { opacity: f32::NAN, ..base }, true), Err(Refusal::Invisible));
        assert_eq!(admit(Admit { opacity: f32::from_bits(0x34000000), ..base }, true), Err(Refusal::Fading));
        // The Ghostly champion visibility (draw mode 1 = 0.5) refuses; the opaque mode 5 admits.
        assert_eq!(admit(Admit { opacity: crate::equip::ethereal::visibility(1), ..base }, true), Err(Refusal::Fading));
        assert_eq!(admit(Admit { opacity: crate::equip::ethereal::visibility(5), ..base }, true), Ok(()));
    }

    /// The installed tables (`D2R_GAME_FILES`): the Blood Moor and town kinds cast, the wraiths and wisps
    /// do not; no installed character model keeps its shadow while fading.
    #[test]
    fn tables_installed() {
        let game = d2r_assets::gamefiles::require();
        let read = |p: &str| game.read_io(p).map_err(|e| format!("{p}: {e}"));
        for id in ["zombie1", "fallen1", "quillrat1", "warriv1", "rogue1", "akara", "kashya"] {
            assert_eq!(installed_shadow_flag(&read, id), Some(true), "{id}");
        }
        for id in ["wraith1", "wraith5", "willowisp1", "invisopet"] {
            assert_eq!(installed_shadow_flag(&read, id), Some(false), "{id}");
        }
        let mut models = 0;
        for sub in ["data/hd/character/enemy", "data/hd/character/npc", "data/hd/character/player"] {
            let prefix = format!("{sub}/");
            for p in game.paths().filter(|p| p.strip_prefix(prefix.as_str()).is_some_and(|f| !f.contains('/') && f.ends_with(".json"))) {
                assert!(!keep_shadow(&read(p).unwrap()), "{p}");
                models += 1;
            }
        }
        println!("tables_installed: shadow flags as expected; {models} character entities without keep-shadow");
        // The client forwards states.txt *ID 146 as the invisible flag: it is the `invis` row.
        let states = String::from_utf8(read("data/global/excel/states.txt").unwrap()).unwrap();
        let mut lines = states.lines();
        let head: Vec<&str> = lines.next().unwrap().split('\t').collect();
        let (name, idc) = (head.iter().position(|c| *c == "state").unwrap(), head.iter().position(|c| *c == "*ID").unwrap());
        let row = lines.map(|l| l.split('\t').collect::<Vec<_>>()).find(|r| r.get(idc) == Some(&"146")).expect("states.txt *ID 146");
        assert_eq!(row[name], "invis");
        assert_eq!(crate::map_external_units::STATE_INVIS, 146);
        assert_eq!(crate::map_external_units::EXT_STATE_INVIS & (crate::map_external_units::EXT_STATE_FROZEN | crate::map_external_units::EXT_STATE_COLD | crate::map_external_units::EXT_STATE_POISON), 0);
    }

}
