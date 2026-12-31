//! Effect plans for confirmed connected 0x73 missiles and their client-side children.
use crate::classfx::sigils;
use crate::map_monster_missile::plan_key;
use super::{Fixed, EffectUnit, meteor_indicator::Root, warlock_fire};
use crate::prepared::packaging::PackOptions;
use std::sync::Arc;
use super::firewall::{range_expr, source_program};
use super::super::cast::{
    Creation, MISSILES_JSON, MISSILES_TXT, MissilePlan, Read,
    SKILL_LEVEL, int, json_of, tsv_rows,
};
use super::super::diablo::{CLASSIC_HZ, classic_subtiles_per_frame};
use d2r_game::units::HD_UNITS_PER_SUBTILE;

const MIASMA_CLOUD: u16 = 705;

pub(crate) fn fire_params() -> &'static str {
    if super::WARLOCK_FLIGHTS.get().is_some() { " revealed-warlock-fire-v1" } else { "" }
}

// Both the prepared and direct jobs reserve joined ribbon pairs for the
// installed stationary Abyss host under the pack's normal variant seeds.
pub(crate) fn fire_options(plan: &MissilePlan, mut opt: PackOptions) -> PackOptions {
    let abyss = (plan.skill == plan_key(709) || (crate::skill_identity::retail(402) && plan.skill == 402))
        && plan.missile == "abysscenter"
        && plan.program.ends_with("/vfx_chaos_abyss_hole.particles");
    let miasma_chain = crate::skill_identity::retail(399)
        && plan.skill == 399
        && plan.missile == "miasmachains"
        && plan.program.ends_with("/vfx_chaos_miasma_bolt_chain.particles");
    if (abyss || miasma_chain) && let Some(host) = opt.host.as_ref() {
        opt.capacity_hosts.push(host.clone());
        opt.capacity_ribbons = true;
    }
    opt
}

// This stationary ClientSend missile has a skill-dependent Range. The pack covers the
// installed upper bound, while the actual unit uses only the remaining server countdown.
fn cloud_pack_frames(row: &std::collections::BTreeMap<String, String>) -> Result<i32, String> {
    let range = super::miasma::cloud_range(row)?;
    let cap = range.strip_prefix("par4+min(((skill('Enhanced Entropy'.lvl)>0)?(skill('Enhanced Entropy'.lvl)*par5):0),")
        .and_then(|s| s.strip_suffix(')')).and_then(|s| s.parse::<i32>().ok())
        .filter(|&v| v >= 0).ok_or("unsupported Miasma cloud Range")?;
    int(row, "Param4").filter(|&v| v > 0 && int(row, "Param5").is_some_and(|step| step >= 0))
        .and_then(|base| base.checked_add(cap)).ok_or_else(|| "invalid Miasma cloud bounds".into())
}

pub(crate) fn clock_frames(missile: u16, packed: f32, remaining_s: f32) -> Option<f32> {
    if missile != MIASMA_CLOUD && !sigils::contains(missile) {
        return Some(packed);
    }
    let frames = remaining_s * CLASSIC_HZ;
    (frames.is_finite() && frames > 0.).then_some(frames)
}

/// A render stall can reset the simulation's catch-up clock. Never let it
/// extend a Sigil or fire reveal beyond its remaining server time.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reveal {
    deadline: Option<std::time::Instant>,
    native_fire: bool,
}

impl Reveal {
    pub(crate) fn new(missile: u16, remaining_s: f32, now: std::time::Instant) -> Result<Self, String> {
        Self::admit(missile, remaining_s, now, super::warlock_flights_enabled)
    }

    fn admit(missile: u16, remaining_s: f32, now: std::time::Instant, enabled: impl FnOnce() -> bool) -> Result<Self, String> {
        let native_fire = matches!(missile, 709 | 716);
        if native_fire && !enabled() {
            return Err("expired Warlock missile session".into());
        }
        let deadline = if sigils::contains(missile) || native_fire {
            let time = std::time::Duration::try_from_secs_f32(remaining_s)
                .map_err(|_| "invalid reveal countdown")?;
            if time.is_zero() {
                return Err("expired reveal".into());
            }
            Some(now.checked_add(time).ok_or("reveal deadline overflow")?)
        } else {
            None
        };
        Ok(Self { deadline, native_fire })
    }

    pub(crate) fn in_scope(&self) -> bool {
        self.session_valid(super::warlock_flights_enabled)
    }

    fn session_valid(&self, enabled: impl FnOnce() -> bool) -> bool {
        !self.native_fire || enabled()
    }

    pub(crate) fn stop_age(&self, now: std::time::Instant, live_ticks: usize) -> Option<f32> {
        (now >= self.deadline?).then_some(live_ticks as f32 / 60.)
    }
}

#[test]
fn confirmed_warlock_sigils_expire_even_after_a_render_stall() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    for missile in [686, 687, 688, 699, 700, 701, 702, 703, 704] {
        let reveal = Reveal::new(missile, 0.5, now).unwrap();
        assert_eq!(reveal.stop_age(now + Duration::from_millis(499), 2), None);
        assert_eq!(reveal.stop_age(now + Duration::from_millis(500), 0), Some(0.));
        assert_eq!(reveal.stop_age(now + Duration::from_secs(3), 6), Some(0.1));
        for time in [0., -1., f32::NAN, f32::INFINITY, f32::MAX] {
            assert!(Reveal::new(missile, time, now).is_err());
        }
    }
    for missile in [69, 104, 105, 117, 328, 705] {
        let reveal = Reveal::new(missile, 0.5, now).unwrap();
        assert_eq!(reveal.stop_age(now + Duration::from_secs(3), 6), None);
    }
}

/// The view host has already subtracted time spent waiting for a floor or a
/// bound program. Keep the disclosed anchor and the remaining fractional tick.
pub(crate) fn unit(
    missile: u16, plan: &MissilePlan, anchor: [f32; 3], life_s: f32, owner: (u8, u32), light: bool,
) -> Result<EffectUnit, String> {
    if plan.skill != plan_key(i32::from(missile)) || !anchor.iter().all(|v| v.is_finite()) {
        return Err(format!("invalid revealed missile {missile} plan or anchor"));
    }
    let frames = warlock_fire::clock_frames(missile, plan.range_frames, life_s)
        .ok_or_else(|| format!("invalid revealed missile {missile} countdown"))?;
    let dir = [0., 0., 1.];
    Ok(EffectUnit {
        missile: None,
        program: plan.program.clone(), anchor, delay_s: 0.0, life_s, offset: plan.offset,
        track: None, missile_frames: Some((frames, CLASSIC_HZ)),
        motion: match sigils::rotation(plan.skill).or_else(|| warlock_fire::reveal_rotation(missile)) {
            Some(q) => Arc::new(Root { dir, q: Some(q) }),
            None => Arc::new(Fixed { dir }),
        },
        running_for_life: true, hide_at_end: false, light: light && plan.light.is_some(),
        label: format!("{} owner {}/{}", plan.skill_name, owner.0, owner.1),
        host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
    })
}

pub(crate) fn plans(read: Read) -> impl Iterator<Item = (u32, Result<MissilePlan, String>)> + '_ {
    catalogue(read, super::WARLOCK_FLIGHTS.get().is_some())
}

fn catalogue(read: Read, native: bool) -> impl Iterator<Item = (u32, Result<MissilePlan, String>)> + '_ {
    let rows = read(MISSILES_TXT).map(|bytes| tsv_rows(&bytes));
    let map = json_of(read, MISSILES_JSON);
    let grounds = sigils::plans(read, rows.as_deref(), map.as_ref());
    [
        (69, "firewall", "firewall", 0),
        (i32::from(MIASMA_CLOUD), "miasmaboltcloud", "miasmaboltcloud", 0),
        (104, "firesmall", "firesmall", 0),
        (105, "firemedium", "firemedium", 0),
        // Retail death burst missile (missiles.txt row 117 -> monstercorpseexplode).
        (117, "monstercorpseexplode", "monstercorpseexplode", 0),
        // Retail death burst missile (missiles.txt row 328 -> dopplezon_explode.json).
        (328, "dopplezonexplode", "dopplezonexplode", 0),
    ].into_iter().map(move |(id, name, hd, velocity)| {
        let key = plan_key(id);
        let plan = (|| {
            let rows = rows.as_ref().map_err(Clone::clone)?;
            let map = map.as_ref().map_err(Clone::clone)?;
            let row = rows.iter().find(|row| int(row, "*ID") == Some(id)
                && row.get("Missile").is_some_and(|missile| missile == name)
                && (int(row, "ClientSend") == Some(1) || matches!(id, 117 | 328))
                && int(row, "Vel").unwrap_or(0) == velocity
                && int(row, "VelLev").unwrap_or(0) == 0
                && int(row, "Accel").unwrap_or(0) == 0)
                .ok_or_else(|| format!("missiles.txt: unsupported revealed {name} row {id}"))?;
            let range = if id == i32::from(MIASMA_CLOUD) {
                cloud_pack_frames(row)?
            } else {
                range_expr(row.get("Range").map(String::as_str).unwrap_or(""), SKILL_LEVEL)?
            };
            // Classic view entry creates the missile without a source skill.
            let (entity, program, offset) = source_program(read, map, hd, "")?;
            let subtiles_per_frame = classic_subtiles_per_frame(velocity);
            Ok(MissilePlan {
                skill: key,
                skill_name: format!("revealed {name}"),
                creation: Creation::Single,
                missile: name.into(),
                vel: velocity,
                subtiles_per_frame,
                speed_world_per_s: subtiles_per_frame * HD_UNITS_PER_SUBTILE * CLASSIC_HZ,
                range_frames: range as f32,
                accel: 0,
                light: int(row, "Light"),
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
        (key, plan)
    }).chain(grounds).chain(native.then(|| warlock_fire::plans(read)).into_iter().flatten())
}

#[cfg(test)]
mod cloud_ranges;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_warlock_flight_deadline_survives_stalls_and_requires_live_capability() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        for id in [709, 716] {
            assert!(Reveal::admit(id, 0.5, now, || false).is_err());
            for invalid in [0., -1., f32::NAN, f32::INFINITY, f32::MAX] {
                assert!(Reveal::admit(id, invalid, now, || true).is_err());
            }
            let reveal = Reveal::admit(id, 0.5, now, || true).unwrap();
            assert!(reveal.session_valid(|| true));
            assert!(!reveal.session_valid(|| false));
            assert_eq!(reveal.stop_age(now + Duration::from_millis(499), 2), None);
            assert_eq!(reveal.stop_age(now + Duration::from_millis(500), 0), Some(0.));
            assert_eq!(reveal.stop_age(now + Duration::from_secs(2), 3), Some(0.05));
        }
        for id in [69, 104, 105, 117, 328, 705, 686, 704] {
            assert!(Reveal::admit(id, 0.5, now, || panic!("existing route")).unwrap().in_scope());
        }
    }

    #[test]
    fn confirmed_warlock_flight_catalogue_and_stationary_units_keep_independent_clocks() {
        use crate::map_particles::cast::{missile_pack_options, missile_pack_spec};
        use std::collections::BTreeMap;
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let ordinary = catalogue(&read, false).collect::<BTreeMap<_, _>>();
        let mut native = catalogue(&read, true).collect::<BTreeMap<_, _>>();
        let anchor = [12., -0.5, 14.];
        for (id, seconds, frames) in [(709u16, 0.5, 50.), (716, 0.5, 12.5)] {
            let key = plan_key(i32::from(id));
            assert!(!ordinary.contains_key(&key));
            let plan = native.remove(&key).unwrap().unwrap();
            assert!(plan.subs.is_empty() && plan.explosion.is_none() && !plan.always_explode);
            let make = |time| unit(id, &plan, anchor, time, (0, 7), true);
            let u = make(seconds).unwrap();
            assert_eq!((u.anchor, u.delay_s, u.life_s), (anchor, 0., seconds));
            assert_eq!(u.missile_frames, Some((frames, CLASSIC_HZ)));
            assert_eq!(u.motion.path(0.).0, [0.; 3]);
            assert_eq!(u.motion.path(seconds).0, [0.; 3]);
            assert!(u.running_for_life && !u.hide_at_end && u.host_ints.is_empty());
            assert!(make(0.).is_err() && make(f32::NAN).is_err());
            assert_eq!(make(2.01).is_err(), id == 709);
            assert!(unit(705, &plan, anchor, seconds, (0, 7), true).is_err());
            let spec = missile_pack_spec(&plan);
            let opt = fire_options(&plan, missile_pack_options(&spec, &plan, PackOptions::default()));
            assert_eq!(opt.capacity_ribbons, id == 709);
            assert_eq!(opt.capacity_hosts.len(), usize::from(id == 709));
        }
        assert!(native.keys().eq(ordinary.keys()));
        for id in [689, 690, 692, 695, 696, 697, 706, 707, 708, 711, 712, 713, 714, 715, 720, 722, 730, 736] {
            assert!(!native.contains_key(&plan_key(id)));
        }
    }

    #[test]
    fn confirmed_warlock_flight_bad_abyss_source_isolated_from_trail_and_existing_rows() {
        use std::collections::BTreeMap;
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| {
            if path.eq_ignore_ascii_case("data/hd/missiles/abyss_meteor_target_indicator.json") {
                return Err("unavailable Abyss definition".to_string());
            }
            game.read(path).map_err(|e| e.to_string())
        };
        let plans = catalogue(&read, true).collect::<BTreeMap<_, _>>();
        assert!(plans[&plan_key(709)].is_err());
        for id in [716, 705, 69, 699] {
            assert!(plans[&plan_key(id)].is_ok(), "{id}");
        }
    }

    #[test]
    fn confirmed_warlock_cloud_range_keeps_the_bolt_parameters_and_bounds() {
        let expr = "par4+min(((skill('Enhanced Entropy'.lvl)>0)?(skill('Enhanced Entropy'.lvl)*par5):0),100)";
        let pack = |cell: &str, base: i32, step: i32| {
            let text = format!("Range\tParam4\tParam5\r\n{cell}\t{base}\t{step}\r\n");
            cloud_pack_frames(&tsv_rows(text.as_bytes())[0])
        };
        let quoted = format!("\"{expr}\"");
        assert_eq!(pack(expr, 50, 5), Ok(150));
        assert_eq!(pack(&quoted, 50, 5), Ok(150));
        assert!(pack(&quoted.replace("par4", "par2").replace("par5", "par3"), 50, 5).is_err());
        assert!(pack(&quoted.replace("100", "-1"), 50, 5).is_err());
        assert!(pack(&format!("\"{quoted}\""), 50, 5).is_err());
        assert!(pack(&quoted, i32::MAX, 5).is_err());
        assert!(pack(&quoted, 50, -1).is_err());
    }

    #[test]
    fn confirmed_warlock_cloud_uses_only_positive_server_time() {
        for invalid in [0., -1., f32::NAN, f32::INFINITY] {
            assert_eq!(clock_frames(705, 150., invalid), None);
        }
        assert_eq!(clock_frames(705, 150., 0.5), Some(12.5));
        assert_eq!(clock_frames(705, 150., 4.), Some(100.));
        assert_eq!(clock_frames(69, 90., 0.5), Some(90.));
        assert!(cloud_pack_frames(&Default::default()).is_err());
    }

    #[test]
    fn confirmed_warlock_installed_cloud_prepares_only_the_visible_child() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|e| e.to_string());
        let key = crate::map_monster_missile::plan_key;
        let mut found = false;
        for (id, plan) in plans(&read) {
            assert_ne!(id, key(736));
            if id == key(705) {
                let plan = plan.unwrap();
                assert!(!found);
                found = true;
                assert_eq!(plan.range_frames, 150.);
                assert_eq!(plan.entity, "miasma_sparks");
                assert_eq!(plan.vel, 0);
                assert!(plan.subs.is_empty());
                d2r_particles::pvm::EffectProgram::bind(&read(&plan.program).unwrap()).unwrap();
            }
        }
        assert!(found);
    }
}
