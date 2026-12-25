//! One simulation for the many still units of a cast that would run alike: every flame of a curse area is a source owner of its own,
//! which costs as much as an effect of a hundred particles.
use crate::map_particles::castapi::EffectUnit;
use crate::map_particles::hitend::UnitFlight;
use std::collections::BTreeMap;

/// Simulations with a seed of their own that the units born together share, so neighbours look different.
const LOOKS: usize = 4;

/// A unit to start, its monster contact, and the offsets at which its simulation is drawn as well.
pub struct Shared {
    pub unit: EffectUnit,
    pub contact: Option<Box<UnitFlight>>,
    pub copies: Vec<[f32; 3]>,
}

fn still(unit: &EffectUnit) -> bool {
    let m = &*unit.motion;
    unit.track.is_none() && unit.host_ints.is_empty() && unit.seed.is_none() && !m.left_behind() && m.speed_at(0.0) == 0.0 && m.path(unit.life_s).0 == [0.0; 3] && m.end_s().is_none()
}

/// Joins the still units of `units` that differ in their place only; `costly` names the programs worth it.
pub fn shared(units: impl IntoIterator<Item = (EffectUnit, Option<Box<UnitFlight>>)>, costly: impl Fn(&str) -> bool) -> Vec<Shared> {
    let mut out: Vec<Shared> = Vec::new();
    let mut alike = BTreeMap::<_, (Vec<usize>, usize)>::new();
    for (unit, contact) in units {
        if contact.is_none() && costly(&unit.program) && still(&unit) {
            let frames = unit.missile_frames.map(|(n, hz)| (n.to_bits(), hz.to_bits()));
            let key = (unit.program.clone(), unit.delay_s.to_bits(), unit.life_s.to_bits(), unit.offset.map(f32::to_bits), frames, unit.motion.path(0.0).1.map(f32::to_bits), unit.running_for_life, unit.hide_at_end);
            let (looks, next) = alike.entry(key).or_default();
            if looks.len() == LOOKS {
                let look = &mut out[looks[*next % LOOKS]];
                look.copies.push(std::array::from_fn(|i| unit.anchor[i] - look.unit.anchor[i]));
                *next += 1;
                continue;
            }
            looks.push(out.len());
        }
        out.push(Shared { unit, contact, copies: Vec::new() });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::castapi::{Fixed, Straight};
    use std::sync::Arc;

    fn unit(x: f32, delay_s: f32, speed: f32) -> (EffectUnit, Option<Box<UnitFlight>>) {
        let dir = [1.0, 0.0, 0.0];
        let unit = EffectUnit {
            missile: Some("mark".into()), program: "flame".into(), anchor: [x, 0.0, 0.0], delay_s, life_s: 0.8, offset: [0.0; 3], track: None, missile_frames: Some((20.0, 25.0)),
            motion: if speed > 0.0 { Arc::new(Straight { dir, speed, range_s: 0.8 }) } else { Arc::new(Fixed { dir }) },
            running_for_life: false, hide_at_end: false, light: true, label: "test".into(), host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
        };
        (unit, None)
    }

    #[test]
    fn still_units_born_together_share_a_few_simulations_and_keep_their_places() {
        let units = || (0..100).map(|i| unit(i as f32, if i < 60 { 0.0 } else { 0.12 }, 0.0));
        let out = shared(units(), |_| true);
        assert_eq!(out.len(), 2 * LOOKS);
        let mut at: Vec<f32> = out.iter().flat_map(|s| std::iter::once(0.0).chain(s.copies.iter().map(|c| c[0])).map(|x| s.unit.anchor[0] + x)).collect();
        at.sort_by(f32::total_cmp);
        assert_eq!(at, (0..100).map(|i| i as f32).collect::<Vec<_>>());
        assert_eq!(shared(units(), |_| false).len(), 100);
    }

    #[test]
    fn a_moving_unit_keeps_its_own_simulation() {
        assert_eq!(shared((0..20).map(|i| unit(i as f32, 0.0, 5.0)), |_| true).len(), 20);
    }
}
