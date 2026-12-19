//! Stationary Sigils disclosed by a native 0x73 view entry. Neither a cast
//! animation nor a state update establishes where or when one was placed.
use crate::map_monster_missile::plan_key;
use crate::map_particles::castapi::{
    EffectMotion, EffectUnit, overlay_clock::overlay_clock, state::STATES_TXT,
};
use crate::map_particles::{
    cast::{Creation, MissilePlan, Read, SKILLS_TXT, int, json_of, tsv_rows},
    castapi::{
        castoverlay::overlay_program,
        firewall::{range_expr, source_program},
        meteor_indicator::root_rotation,
    },
};
use std::collections::BTreeMap;
use std::sync::Arc;

type Row = BTreeMap<String, String>;

// Columns a/b/c are ranks 1-9, 10-19 and 20+. The wire missile selects the row.
// All three tiers share a program. Keep its authored MissileRadius default:
// the mapping from table Radius to the particle attribute is unverified.
const SIGILS: [(i32, &str, [u16; 3]); 3] = [
    (393, "lethargy", [699, 686, 702]),
    (396, "rancor", [700, 687, 703]),
    (400, "death", [701, 688, 704]),
];

// Each admitted HD definition must declare this exact UnitRootComponent
// override. Preparation and live motion then use the same stationary pose.
const ROOT: [f32; 4] = [0., 0.3826834, 0., 0.9238795];

pub(crate) fn contains(id: u16) -> bool {
    SIGILS.iter().any(|(_, _, ids)| ids.contains(&id))
}

pub(crate) fn rotation(key: u32) -> Option<[f32; 4]> {
    SIGILS
        .iter()
        .any(|(_, _, ids)| ids.iter().any(|&id| plan_key(i32::from(id)) == key))
        .then_some(ROOT)
}

fn row<'a>(rows: &'a [Row], key: &str, id: i32) -> Result<&'a Row, String> {
    let mut found = rows.iter().filter(|r| int(r, key) == Some(id));
    found
        .next()
        .filter(|_| found.next().is_none())
        .ok_or_else(|| format!("expected one Sigil row {key} {id}"))
}

fn field<'a>(row: &'a Row, key: &str) -> Result<&'a str, String> {
    row.get(key)
        .map(String::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("missing Sigil {key}"))
}

pub(crate) fn plans(
    read: Read<'_>,
    missiles: Result<&[Row], &String>,
    map: Result<&serde_json::Value, &String>,
) -> Vec<(u32, Result<MissilePlan, String>)> {
    let skills = read(SKILLS_TXT).map(|bytes| tsv_rows(&bytes));
    let mut out = Vec::new();
    for (skill, tag, ids) in SIGILS {
        for (id, (column, size)) in
            ids.into_iter()
                .zip([("a", "small"), ("b", "medium"), ("c", "large")])
        {
            let key = plan_key(i32::from(id));
            // One broken row must not withhold unrelated reveals, including 705.
            let plan = (|| {
                let s = row(skills.as_deref().map_err(Clone::clone)?, "*Id", skill)?;
                let r = row(missiles.map_err(Clone::clone)?, "*ID", i32::from(id))?;
                let missile = field(r, "Missile")?;
                if field(s, "charclass")? != "war"
                    || missile != format!("sigil{tag}{size}")
                    || field(s, &format!("cltmissile{column}"))? != missile
                    || field(s, &format!("srvmissile{column}"))? != missile
                    || int(r, "ClientSend") != Some(1)
                    || int(r, "pCltDoFunc") != Some(1)
                    || ["Vel", "VelLev", "Accel"]
                        .iter()
                        .any(|k| !matches!(r.get(*k).map(String::as_str), Some("" | "0")))
                {
                    return Err(format!("unsupported stationary Sigil missile {id}"));
                }
                let (entity, program, offset) =
                    source_program(read, map.map_err(Clone::clone)?, missile, "")?;
                let def = json_of(read, &format!("data/hd/missiles/{entity}.json"))?;
                let (source, pos, hard_kill) = overlay_program(&def, &entity)?;
                if entity != format!("seal_{tag}")
                    || source != program
                    || pos != offset
                    || offset != [0.; 3]
                    || hard_kill
                    || root_rotation(&def) != Some(ROOT)
                {
                    return Err(format!("unsupported Sigil attachment {id}"));
                }
                // Sample at the trainable maximum for preparation only. A live
                // reveal may have more (or fewer) frames left than this sample.
                let range = field(r, "Range")?;
                if range.split_whitespace().collect::<String>() != "100+(lvl*25)"
                    || int(s, "maxlvl") != Some(20)
                {
                    return Err(format!("unsupported Sigil sample range {id}"));
                }
                Ok(MissilePlan {
                    skill: key,
                    skill_name: format!("revealed {missile}"),
                    creation: Creation::Single,
                    missile: missile.into(),
                    vel: 0,
                    subtiles_per_frame: 0.,
                    speed_world_per_s: 0.,
                    range_frames: range_expr(range, 20)? as f32,
                    accel: 0,
                    light: int(r, "Light"),
                    explosion: None,
                    always_explode: false,
                    entity,
                    program,
                    offset,
                    programs: Vec::new(),
                    track_transition: None,
                    subs: Vec::new(),
                    caster: None,
                    caster_withheld: None,
                    model_missile: false,
                })
            })();
            out.push((key, plan));
        }
    }
    out
}

/// One instance per exact target generation. A snapshot establishes presence
/// silently. A repeated Set can refresh stats without starting another hit.
#[derive(Default)]
pub(crate) struct TargetStates(u8);

fn bit(state: u16) -> Option<u8> {
    match state {
        192..=194 => Some(1 << (state - 192)),
        _ => None,
    }
}

impl TargetStates {
    pub(crate) fn replace(&mut self, states: impl IntoIterator<Item = u16>) {
        self.0 = states
            .into_iter()
            .filter_map(bit)
            .fold(0, |mask, b| mask | b);
    }
    /// True only for a fresh application. Consume in receipt order, including
    /// Off followed by On between two rendered frames.
    pub(crate) fn update(&mut self, state: u16, present: bool) -> bool {
        let Some(mask) = bit(state) else { return false };
        let fresh = present && self.0 & mask == 0;
        if present {
            self.0 |= mask;
        } else {
            self.0 &= !mask;
        }
        fresh
    }
}

/// The only target VFX is a one-shot castoverlay. The state tint is separate.
pub(crate) struct Hit {
    pub program: String,
    offset: [f32; 3],
    seconds: f32,
}
impl Hit {
    pub(crate) fn load(read: Read<'_>) -> Result<Self, String> {
        let states = tsv_rows(&read(STATES_TXT)?);
        for ((_, tag, _), id) in SIGILS.into_iter().zip(192..=194) {
            let state = row(&states, "*ID", id)?;
            if field(state, "state")? != format!("sigil{tag}")
                || field(state, "castoverlay")? != "curse_hit"
                || (1..=4).any(|n| {
                    state
                        .get(&format!("overlay{n}"))
                        .is_some_and(|s| !s.is_empty())
                })
            {
                return Err(format!("unsupported Sigil target state {id}"));
            }
        }
        let path = "data/hd/overlays/common/curse_hit.json";
        let (program, offset, hard) = overlay_program(&json_of(read, path)?, path)?;
        if hard {
            return Err("unexpected hard stop on Sigil target hit".into());
        }
        let seconds = overlay_clock(read, "curse_hit")?.owner_seconds();
        Ok(Self {
            program,
            offset,
            seconds,
        })
    }

    /// Supply the target's scoped motion, never the active viewer avatar.
    pub(crate) fn unit(
        &self,
        anchor: [f32; 3],
        motion: Arc<dyn EffectMotion>,
    ) -> Result<EffectUnit, String> {
        if !anchor.iter().all(|v| v.is_finite()) {
            return Err("invalid Sigil target root".into());
        }
        Ok(EffectUnit {
            missile: None,
            program: self.program.clone(),
            anchor,
            delay_s: 0.,
            life_s: self.seconds,
            offset: self.offset,
            track: None,
            missile_frames: None,
            motion,
            running_for_life: true,
            hide_at_end: false,
            light: false,
            label: "Sigil target hit".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particle_decals::{decal_renderers, decal_samples};
    use crate::map_particles::cast_decals::{Scope, routed};
    use crate::map_particles::{
        cast::{missile_instance_config, new_instance, plan, unique_programs},
        castapi::revealed_missiles::{plans as revealed, unit},
    };
    use crate::map_particles::{
        cast::{missile_pack_options, missile_pack_spec},
        castapi::Fixed,
    };
    use crate::prepared::packaging::PackOptions;
    use d2r_particles::pvm::{EffectProgram, capture};

    fn read(path: &str) -> Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require()
            .read(path)
            .map_err(|e| e.to_string())
    }

    #[test]
    fn confirmed_warlock_sigils_target_edges() {
        let mut a = TargetStates::default();
        let mut b = TargetStates::default();
        a.replace([192, 194, 205]);
        assert!(!a.update(192, true));
        assert!(b.update(192, true));
        assert!(!a.update(205, true));
        assert!(!a.update(192, false));
        assert!(a.update(192, true));
        assert!(a.update(193, true));
        assert!(!a.update(193, true));
        assert!(!a.update(194, true));
        a.replace([193]);
        assert!(a.update(194, true));
        assert!(!a.update(193, true));
        assert!(!b.update(192, true));
    }

    #[test]
    fn confirmed_warlock_sigils_refuse_ambiguous_rows() {
        let r = Row::from([("*ID".into(), "699".into())]);
        assert!(row(&[r.clone(), r], "*ID", 699).is_err());
        assert!(row(&[], "*ID", 699).is_err());
    }

    #[test]
    #[ignore = "requires installed Sigil tables and HD definitions (D2R_GAME_FILES)"]
    fn confirmed_warlock_sigils_installed_ground_and_target_clocks() {
        let catalogue = revealed(&read).collect::<BTreeMap<_, _>>();
        let missiles = tsv_rows(&read(crate::map_particles::cast::MISSILES_TXT).unwrap());
        for (lvl, id, nominal) in [
            (1, 699, 125),
            (9, 699, 325),
            (10, 686, 350),
            (19, 686, 575),
            (20, 702, 600),
            (21, 702, 625),
        ] {
            for n in 0..3 {
                let p = catalogue[&plan_key(id + n)].as_ref().unwrap();
                let m = row(&missiles, "*ID", id + n).unwrap();
                assert_eq!(p.missile, m["Missile"]);
                assert_eq!(range_expr(&m["Range"], lvl).unwrap(), nominal);
                assert_eq!(
                    int(m, "Radius"),
                    Some(match lvl {
                        1..=9 => 4,
                        10..=19 => 6,
                        _ => 8,
                    })
                );
                let u = unit((id + n) as u16, p, [1., 2., 3.], 0.5, (0, 7), false).unwrap();
                assert_eq!(u.missile_frames, Some((12.5, 25.)));
            }
        }
        let hit = Hit::load(&read).unwrap();
        let u = hit
            .unit([4., 0., 5.], Arc::new(Fixed { dir: [1., 0., 0.] }))
            .unwrap();
        assert!(u.program.ends_with("/curse_hit/vfx_curse_hit.particles"));
        assert_eq!(u.missile_frames, None);
        assert_eq!(u.life_s, 25. / 60.);
        assert_eq!(u.motion.path(0.).1, [1., 0., 0.]);
        assert!(!u.hide_at_end);
    }

    #[test]
    #[ignore = "requires installed original Sigil particle programs (D2R_GAME_FILES)"]
    fn confirmed_warlock_sigils_installed_radius_binding() {
        let catalogue = revealed(&read).collect::<BTreeMap<_, _>>();
        for (_, _, [id, ..]) in SIGILS {
            let p = catalogue[&plan_key(i32::from(id))].as_ref().unwrap();
            let bytes = read(&p.program).unwrap();
            let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
            for material in [
                "Diablo_Uber",
                "Diablo_Uber_Ribbon",
                "Diablo_Decal",
                "Diablo_Light",
            ] {
                let feature = format!("vfx/materials/{material}.pkma");
                assert!(
                    program
                        .model()
                        .objects
                        .iter()
                        .any(|o| o.kind == "CLayerCompileCacheRenderer"
                            && o.string("FeatureSetPath") == feature),
                    "{}: {feature}",
                    p.program
                );
            }
            let spec = missile_pack_spec(p);
            let opt = missile_pack_options(&spec, p, PackOptions::default());
            assert!(opt.capacity_hosts.is_empty());
            let host = opt.host.unwrap();
            let mut inst = host.0.instance(program).unwrap();
            assert_eq!(inst.host_attribute_type("__a_MissileRadius"), Some(31));
            host.0.before_frame(&mut inst, 0);
            inst.tick_frame(1. / 60.).unwrap();
        }
    }

    #[test]
    fn confirmed_warlock_sigils_installed_tiers_share_only_their_own_program() {
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let mut catalogue = revealed(&read).collect::<BTreeMap<_, _>>();
        let mut grounds = Vec::new();
        for (skill, tag, ids) in SIGILS {
            let s = row(&skills, "*Id", skill).unwrap();
            assert_eq!(int(s, "cltdofunc"), Some(101));
            assert_eq!(int(s, "srvdofunc"), Some(157));
            assert_eq!(
                s["prgcalc1"].split_whitespace().collect::<String>(),
                "(lvl>=20)?3:((lvl>=10)?2:1)"
            );
            assert!(plan(&read, skill as u32).is_err());
            assert!(!catalogue.contains_key(&(skill as u32)));
            for (id, size) in ids.into_iter().zip(["small", "medium", "large"]) {
                let key = plan_key(i32::from(id));
                let plan = catalogue.remove(&key).unwrap().unwrap();
                assert_eq!(plan.skill, key);
                assert_eq!(plan.missile, format!("sigil{tag}{size}"));
                assert_eq!(plan.entity, format!("seal_{tag}"));
                assert_eq!((plan.speed_world_per_s, plan.range_frames), (0., 600.));
                assert!(plan.caster.is_none() && plan.subs.is_empty() && plan.explosion.is_none());
                grounds.push(plan);
            }
            assert_eq!(unique_programs(&grounds[grounds.len() - 3..]).len(), 1);
        }
        assert_eq!(unique_programs(&grounds).len(), 3);
        assert!(catalogue.keys().all(|&key| rotation(key).is_none()));
        assert!(!catalogue.contains_key(&plan_key(736)));
    }

    #[test]
    fn confirmed_warlock_sigils_revealed_unit_uses_floor_and_remaining_time() {
        let catalogue = revealed(&read).collect::<BTreeMap<_, _>>();
        let anchor = [10301., -1.5, 10747.];
        for (_, _, ids) in SIGILS {
            for id in ids {
                let p = catalogue[&plan_key(i32::from(id))].as_ref().unwrap();
                let make = |point, time| unit(id, p, point, time, (0, 9), true);
                for time in [0., -1., f32::NAN, f32::INFINITY, f32::MAX] {
                    assert!(make(anchor, time).is_err());
                }
                assert!(make([0., f32::NAN, 1.], 1.).is_err());
                assert!(unit(705, p, anchor, 1., (0, 9), true).is_err());
                for remaining in [0.02, 0.5, 32.] {
                    let u = make(anchor, remaining).unwrap();
                    assert_eq!((u.anchor, u.offset), (anchor, [0.; 3]));
                    assert_eq!((u.delay_s, u.life_s), (0., remaining));
                    assert_eq!(u.missile_frames, Some((remaining * 25., 25.)));
                    assert!(u.running_for_life && !u.hide_at_end && u.track.is_none());
                    assert!(u.host_ints.is_empty());
                    assert_eq!(u.motion.path(remaining).0, [0.; 3]);
                    assert_eq!(u.motion.speed_at(remaining), 0.);
                    assert_eq!(u.motion.rotation_at(remaining), Some(ROOT));
                }
            }
        }
        for (id, frames) in [
            (705, 12.5),
            (
                69,
                catalogue[&plan_key(69)].as_ref().unwrap().range_frames,
            ),
        ] {
            let p = catalogue[&plan_key(i32::from(id))].as_ref().unwrap();
            let u = unit(id, p, anchor, 0.5, (0, 9), false).unwrap();
            assert_eq!(u.missile_frames, Some((frames, 25.)));
            assert_eq!(u.motion.rotation_at(0.), None);
            assert!(!u.light);
        }
    }

    #[test]
    fn confirmed_warlock_sigils_original_programs_emit_and_stop() {
        let catalogue = revealed(&read).collect::<BTreeMap<_, _>>();
        for (_, _, [id, ..]) in SIGILS {
            let p = catalogue[&plan_key(i32::from(id))].as_ref().unwrap();
            let u = unit(id, p, [10., 2., 12.], 2., (0, 23), true).unwrap();
            let program = EffectProgram::bind(&read(&u.program).unwrap()).unwrap();
            assert!(routed(Scope::Compared, &u.program));
            assert!(!routed(Scope::Off, &u.program));
            assert!(!routed(
                Scope::Compared,
                &format!("{}.other", u.program)
            ));
            let plans = capture::plan(&program).unwrap();
            let renderers = decal_renderers(&program, &plans).unwrap();
            assert!(!renderers.is_empty(), "no decal renderer for {}", u.program);
            let mut saw_decal = false;
            let cfg = missile_instance_config(7, 0, u.missile_frames.unwrap().0);
            let mut inst = new_instance(Arc::new(program), cfg).unwrap();
            assert_eq!(inst.host_attribute_type("__a_MissileRadius"), Some(31));
            for frame in 0..120 {
                let t = frame as f32 / 60.;
                inst.set_owner_pose(u.motion.path(t).0, u.motion.rotation_at(t).unwrap());
                inst.tick_frame(1. / 60.).unwrap();
                saw_decal |= !decal_samples(&inst, &plans, &renderers).is_empty();
            }
            assert!(inst.spawned_totals.iter().any(|&n| n > 0), "{}", u.program);
            assert!(saw_decal, "no live terrain decal for {}", u.program);
            inst.stop_effect();
            inst.tick_frame(1. / 60.).unwrap();
            assert!(inst.is_stopped());
        }
    }

    #[test]
    fn confirmed_warlock_sigils_bad_root_isolated_from_other_reveals() {
        let altered = |path: &str| {
            if path == "data/hd/missiles/seal_rancor.json" {
                let mut def = json_of(&read, path)?;
                def["entities"][0]["components"][0]["rotationOverride"] = serde_json::Value::Null;
                return Ok(serde_json::to_vec(&def).unwrap());
            }
            read(path)
        };
        let catalogue = revealed(&altered).collect::<BTreeMap<_, _>>();
        for id in [700, 687, 703] {
            assert!(catalogue[&plan_key(id)].is_err());
        }
        for id in [699, 701, 705, 69] {
            assert!(catalogue[&plan_key(id)].is_ok());
        }
    }
}
