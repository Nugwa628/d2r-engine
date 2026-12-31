//! Other players' casts on [`super::Others`].
//!
//! - **Pose** ([`OtherPlayerPose::Cast`], from the client's 0x4C / 0x4D): a new `serial` plays the skill's clip once
//!   (`equip::Actions::for_skill`: the skill's own state of the look's weapon family, else the generic state
//!   of its skills.txt `anim` mode), facing the target. The unit stands in the pose's `stand` locomotion during and
//!   after the clip. Source (redivivus 44edd320, legacy code reconstruction of the 1.14d client): `SCmd.cpp`
//!   `Incoming0x4C` / `Incoming0x4D` hand the skill and target to `UnitMode::HandleMessage` (0x16 / 0x15);
//!   `Player.cpp` `PlayerMessage` starts the cast, which faces the target unit (`CUnit::FaceTarget`) or the target
//!   point (`UpdateDirectionAndSpeed`) and takes the skill's mode (`GetSkillMode`). The packets carry no rate:
//!   others-rate times the clip at the unit's cast and attack rates that the client derives from the unit's worn
//!   items and state stat lists (`CastRates`, [`start`]), the rule of the local hero drawn by this path.
//! - **Anchors** (read only, for the cast effects of clientsorc): where the drawn unit stands and faces, its
//!   model-to-world transform and its playing cast ([`Others::cast_anchor`]), and a bone's world transform
//!   in a clip at a clip time ([`Others::bone_world`]), e.g. the clip's `AnimationReleasePoint` bone at its
//!   time (`cast::clip_release`).

use super::{Look, Others, PlayerActor};
use crate::world_frame::{CastRates, OtherPlayerPose};

/// Whether `pose` starts a cast after `last`: a cast pose whose serial differs from the last applied pose's.
pub(super) fn starts(pose: OtherPlayerPose, last: Option<OtherPlayerPose>) -> bool {
    match (pose, last) {
        (OtherPlayerPose::Cast { serial, .. }, Some(OtherPlayerPose::Cast { serial: s, .. })) => serial != s,
        (OtherPlayerPose::Cast { .. }, _) => true,
        _ => false,
    }
}

/// Faces `target_hd` (plan HD) and plays the skill's clip: (clip, duration s, one log line).
///
/// With `rates` (the unit's derived cast and attack rates, [`CastRates`]) the clip takes the
/// classic timing of class `class` at those rates ([`crate::attack::other_timing`]: the forwarded HD rate of a
/// cast, the attack-rate pose of an attack), exactly like the local hero drawn by this path. Without rates, without
/// the shared mode tables or with `D2R_OTHER_RATES=0` it plays at its own rate.
pub(super) fn start(look: &Look, actor: &mut PlayerActor, skill: u32, target_hd: Option<[f32; 2]>, class: u8, rates: Option<CastRates>) -> Result<(String, f32, String), String> {
    let (state, clip) = look.actions.for_skill(skill).cloned().ok_or_else(|| {
        let stage = if look.actions_ready { "" } else { "; the look's action clips are still loading" };
        format!("skill {skill}: no clip of it in the {} family of look {}{stage}", look.family, look.key)
    })?;
    if !look.actions_ready {
        return Err(format!("skill {skill}: the action clips of look {} are still loading", look.key));
    }
    if let Some(t) = target_hd {
        let y = actor.at()[1];
        actor.face([t[0], y, t[1]]);
    }
    let d = actor.play_action_as(&clip, Some(&state)).map_err(|e| format!("skill {skill} clip {clip}: {e}"))?;
    let rates = rates.filter(|_| crate::attack::other_rates_on());
    let timing = rates
        .zip(crate::attack::shared_mode_tables())
        .and_then(|(r, tables)| crate::attack::other_timing(&tables, class, skill, &look.family, r));
    let note = super::equip::apply_timing(actor, skill, &clip, d, timing.as_ref());
    let rate = match (rates, &timing) {
        (Some(r), Some(_)) => format!("at {} FCR / attack rate {}%{note}", r.fcr, r.attack.attack_pct()),
        (Some(r), None) => format!("at the clip's own rate (no classic timing at {} FCR / attack rate {}%)", r.fcr, r.attack.attack_pct()),
        (None, _) => "at the clip's own rate (rates unknown)".to_owned(),
    };
    let line = format!("skill {skill}: {state} {clip} ({} family, {d:.3} s {rate}), yaw {:.3}", look.family, actor.yaw());
    Ok((clip, d, line))
}

/// The cast a drawn unit plays now.
#[derive(Clone, Debug, PartialEq)]
pub struct CastPlay {
    pub skill: u32,
    pub serial: u32,
    pub clip: String,
    /// Clip time now (s) and the clip's duration (s).
    pub t: f32,
    pub duration: f32,
}

/// Where a drawn other player stands and faces (plan HD), its model-to-world transform
/// (`map_actor::actor_world`), and its playing cast.
#[derive(Clone, Debug, PartialEq)]
pub struct OtherCastAnchor {
    pub at: [f32; 3],
    pub yaw: f32,
    pub world: [f32; 16],
    pub cast: Option<CastPlay>,
}

impl Others {
    /// Read only: the anchor of the drawn unit `id` (None: not drawn).
    pub fn cast_anchor(&self, id: u32) -> Option<OtherCastAnchor> {
        let unit = self.units.get(&id)?;
        let (_, actor) = unit.actor.as_ref()?;
        let world = crate::map_actor::actor_world(actor.set().root_rotation, actor.yaw(), actor.at()).ok()?;
        let cast = unit.cast.as_ref().and_then(|(skill, serial, clip, duration)| {
            (actor.action() == Some(clip.as_str())).then(|| CastPlay { skill: *skill, serial: *serial, clip: clip.clone(), t: actor.action_time().unwrap_or(0.), duration: *duration })
        });
        Some(OtherCastAnchor { at: actor.at(), yaw: actor.yaw(), world, cast })
    }

    /// Read only: the world transform of bone `bone` of the drawn unit `id` in `clip` at clip time `t` (s): the
    /// clip's pose of the bone times the unit's model-to-world transform (the held item rule of `stage`).
    pub fn bone_world(&self, id: u32, clip: &str, t: f32, bone: &str) -> Result<[f32; 16], String> {
        let (_, actor) = self.units.get(&id).and_then(|u| u.actor.as_ref()).ok_or_else(|| format!("unit {id} is not drawn"))?;
        let set = actor.set();
        let i = set.bone_index(bone).ok_or_else(|| format!("unit {id}: no bone {bone}"))?;
        let pose = set.pose_matrices(clip, t).map_err(|e| format!("unit {id} clip {clip}: {e}"))?;
        let local = pose.world.get(i).ok_or_else(|| format!("unit {id}: bone {bone} outside the pose"))?;
        let world = crate::map_actor::actor_world(set.root_rotation, actor.yaw(), actor.at()).map_err(|e| e.to_string())?;
        Ok(d2r_animation::multiply(local, &world))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locomotion::{HeroMotion, Locomotion as L};

    fn cast(serial: u32) -> OtherPlayerPose {
        OtherPlayerPose::Cast { level: None, skill: 36, serial, target_hd: Some([1., 0.]), stand: HeroMotion { mode: L::Neutral, rate: 1. }, rates: None }
    }

    #[test]
    fn a_cast_starts_once_per_serial() {
        let stand = OtherPlayerPose::Loco(HeroMotion { mode: L::Neutral, rate: 1. });
        assert!(starts(cast(1), None));
        assert!(starts(cast(1), Some(stand)));
        assert!(starts(cast(1), Some(OtherPlayerPose::Dead)));
        assert!(!starts(cast(1), Some(cast(1))), "the same serial again: no restart");
        assert!(starts(cast(2), Some(cast(1))), "a new serial restarts");
        assert!(!starts(stand, Some(cast(1))));
    }

    /// One launch: a Sorceress look (bare) and a Paladin with a sword and shield load with their action clips; each
    /// unit stands, then casts (Fire Bolt 36 east, Holy Bolt 101 north): the clip plays once, the unit faces the
    /// target, the anchor names the cast and its time, the same serial does not restart the clip, a new serial does,
    /// and a bone's world transform is the clip pose times the actor world.
    #[test]
    #[ignore = "needs the installed game data (D2R_ROOT, D2R_GAME_FILES)"]
    fn installed_other_player_casts_play_once_and_expose_anchors() {
        let root = std::env::var_os("D2R_ROOT").map_or_else(|| ".".into(), std::path::PathBuf::from);
        d2r_assets::gamefiles::init_from_env().expect("installed game data");
        let mut o = Others::new(root);
        let pal = vec![("ssd".to_string(), "rarm".to_string()), ("lrg".to_string(), "larm".to_string())];
        let units: [(u32, u8, Vec<(String, String)>, u32, [f32; 2]); 2] = [(7, 1, vec![], 36, [100., 0.]), (8, 3, pal, 101, [0., 100.])];
        for (_, class, worn, _, _) in &units {
            o.prewarm(*class, worn);
        }
        let t = std::time::Instant::now();
        while !(o.looks_settled() && o.looks.values().all(|s| matches!(s, super::super::LookState::Ready(l) if l.actions_ready))) {
            assert!(t.elapsed().as_secs() < 600, "looks with action clips not loaded in 600 s");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let floor = |_: f32, _: f32| Some(0.);
        let stand = HeroMotion { mode: L::Neutral, rate: 1. };
        let frame = |pose: &dyn Fn(u32, u32, [f32; 2]) -> OtherPlayerPose| -> Vec<crate::world_frame::OtherPlayer> {
            units.iter().map(|(id, class, worn, skill, to)| crate::world_frame::OtherPlayer { id: *id, generation: 1, class: *class, ground_hd: [0., 0.], pose: pose(*id, *skill, *to), worn: worn.clone(), corpse_of: None }).collect()
        };
        let standing = frame(&|_, _, _| OtherPlayerPose::Loco(stand));
        o.sample(&standing, &floor, 0.016);
        let casting = |serial: u32| frame(&|_, skill, to| OtherPlayerPose::Cast { level: None, skill, serial, target_hd: Some(to), stand, rates: None });
        o.sample(&casting(1), &floor, 0.016);
        for (id, _, _, skill, to) in &units {
            let a = o.cast_anchor(*id).expect("drawn");
            let c = a.cast.clone().unwrap_or_else(|| panic!("unit {id}: no cast playing"));
            assert_eq!((c.skill, c.serial), (*skill, 1));
            assert!(c.duration > 0.1, "unit {id}: clip {} lasts {} s", c.clip, c.duration);
            assert!(o.acting(*id));
            // a bone's world transform is the clip pose times the actor world (the last bone: a hand side bone)
            let set = o.actor(*id).unwrap().set();
            let bone = *set.bone_names().last().unwrap();
            let w = o.bone_world(*id, &c.clip, c.duration * 0.5, bone).unwrap();
            let pose = set.pose_matrices(&c.clip, c.duration * 0.5).unwrap();
            let expected = d2r_animation::multiply(&pose.world[set.bone_index(bone).unwrap()], &a.world);
            assert!(w.iter().zip(expected).all(|(x, y)| (x - y).abs() < 1e-4), "unit {id} bone {bone}");
            assert!(o.bone_world(*id, &c.clip, 0., "no such bone").is_err());
            println!("others cast unit {id} skill {skill}: {} {:.3} s, yaw {:.3}, target {to:?}, anchor at {:?}", c.clip, c.duration, a.yaw, a.at);
        }
        let yaws: Vec<f32> = units.iter().map(|(id, ..)| o.cast_anchor(*id).unwrap().yaw).collect();
        assert!((yaws[0] - yaws[1]).abs() > 0.5, "east and north casts face apart: {yaws:?}");
        // the same serial: the clip time advances, no restart
        for _ in 0..10 {
            o.sample(&casting(1), &floor, 0.05);
        }
        let mid = o.cast_anchor(7).unwrap().cast.expect("still casting");
        assert!(mid.t > 0.3, "the clip advanced: {} s", mid.t);
        // a new serial restarts the clip
        o.sample(&casting(2), &floor, 0.016);
        let again = o.cast_anchor(7).unwrap().cast.expect("casting again");
        assert!(again.serial == 2 && again.t < mid.t, "restarted: {} s after {} s", again.t, mid.t);
        // after the clip: standing, no cast
        for _ in 0..100 {
            o.sample(&casting(2), &floor, 0.05);
        }
        assert!(units.iter().all(|(id, ..)| !o.acting(*id) && o.cast_anchor(*id).unwrap().cast.is_none()), "the clips ended");
        // an unknown skill is a note, not a panic
        o.sample(&frame(&|_, _, to| OtherPlayerPose::Cast { level: None, skill: 9_999, serial: 3, target_hd: Some(to), stand, rates: None }), &floor, 0.016);
        assert!(o.cast_anchor(7).unwrap().cast.is_none());
    }
}
