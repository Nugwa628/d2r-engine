//! Start missile and ground waves for the ordinary Necromancer curses.
use super::{Read, cast, json_of, tsv_rows};
use crate::map_particles::cast::{Creation, MissilePlan, SubPlan, SubRole};
use crate::map_particles::castapi::curse_area::{AreaCapture, AreaProfile};
use crate::map_particles::castapi::curse_client::CurseClient;
use crate::map_particles::castapi::{CastInput, Fixed, Straight, EffectUnit};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_units::{D2Seed, with_units};
use d2r_game::path::cell_of;
use std::collections::BTreeMap;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicU64, Ordering},
};

pub(super) const IDS: [u32; 10] = [66, 71, 72, 76, 77, 81, 82, 86, 87, 91];
const AREA_PROGRAM: &str = "data/hd/vfx/particles/missiles/curse_area/vfx_curse_area.particles";
static CASTS: AtomicU64 = AtomicU64::new(0);
static AREA_PROFILE: OnceLock<Result<Arc<AreaProfile>, String>> = OnceLock::new();

pub(crate) fn area_profile(program: &str) -> Result<Option<Arc<AreaProfile>>, String> {
    if program != AREA_PROGRAM {
        return Ok(None);
    }
    AREA_PROFILE
        .get_or_init(|| AreaProfile::load(program).map(Arc::new))
        .clone()
        .map(Some)
}

pub(super) struct CurseFx {
    skill: BTreeMap<String, String>,
    rows: Vec<BTreeMap<String, String>>,
    cast: MissilePlan,
    area: MissilePlan,
}

pub(super) fn active_rank() -> Option<i32> {
    with_units(|registry| registry.damage_tables().map(|table| table.level))
}

impl CurseFx {
    pub(super) fn read(
        read: Read,
        id: u32,
        name: &str,
        skill: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let rows = tsv_rows(&read(cast::MISSILES_TXT)?);
        let source = CurseClient::from_rows(skill, &rows, 1)?;
        let map = json_of(read, cast::MISSILES_JSON)?;
        let cast_row = rows
            .iter()
            .find(|row| row.get("Missile") == Some(&source.cast.name))
            .ok_or("cursecast row unavailable")?;
        let cast = cast::missile_unit_plan(read, &map, cast_row, id, name, Creation::Single, 0)?;
        let area = cast::explosion_plan(read, &map, &rows, &source.area.name, id, name)?;
        if cast.track_transition.is_some()
            || !cast.program.ends_with("/vfx_curse_cast.particles")
            || area.program != AREA_PROGRAM
            || cast.offset != [0., 4., 0.5]
            || area.offset != [0., 3., 0.]
        {
            return Err("original hero curse HD program or mount differs".into());
        }
        let rows = rows
            .iter() // Borrowed rows
            .filter(|row| {
                row.get("Missile").is_some_and(|name| {
                    name == &source.cast.name || name == &source.area.name || name == "cursecenter"
                })
            })
            .cloned()
            .collect();
        Ok(Self {
            skill: skill.clone(),
            rows,
            cast,
            area,
        })
    }

    pub(super) fn plan(&self, target: Option<MissilePlan>) -> MissilePlan {
        let mut plan = self.cast.clone();
        plan.subs.push(SubPlan {
            role: SubRole::Unit,
            plan: self.area.clone(),
        });
        if let Some(mut target) = target {
            plan.caster = target.caster.take();
            plan.caster_withheld = target.caster_withheld.take();
            plan.subs.append(&mut target.subs);
            plan.subs.push(SubPlan {
                role: SubRole::Unit,
                plan: target,
            });
        }
        plan
    }

    pub(super) fn owns_program(&self, plan: &MissilePlan) -> bool {
        plan.program == self.cast.program || plan.program == self.area.program
    }

    pub(super) fn pack_area(
        &self,
        plan: &MissilePlan,
    ) -> Option<crate::prepared::packaging::SimulationHost> {
        if plan.program != self.area.program {
            return None;
        }
        let capture = AreaCapture::new(&plan.program, plan.offset, plan.range_frames);
        Some(crate::prepared::packaging::SimulationHost(Arc::new(capture)))
    }

    pub(super) fn start(&self, origin: [f32; 3], target: [f32; 3]) -> EffectUnit {
        let x = target[0] - origin[0];
        let z = target[2] - origin[2];
        let distance = x.hypot(z);
        let dir = if distance > 0. {
            [x / distance, 0., z / distance]
        } else {
            [0., 0., 1.]
        };
        let mut unit = unit(&self.cast, origin, 0.);
        unit.motion = Arc::new(Straight {
            dir,
            speed: self.cast.speed_world_per_s,
            range_s: unit.life_s,
        });
        unit
    }

    pub(super) fn units(&self, cast: &CastInput, rank: i32) -> Result<Vec<EffectUnit>, String> {
        let mut units = vec![self.start(cast.origin, cast.target)];
        units.extend(self.drops(rank, cast.target, cast.release.time)?);
        Ok(units)
    }

    pub(super) fn drops(
        &self,
        rank: i32,
        target: [f32; 3],
        release_s: f32,
    ) -> Result<Vec<EffectUnit>, String> {
        if !target.into_iter().all(f32::is_finite) {
            return Err("curse center is not finite".into());
        }
        let source = CurseClient::from_rows(&self.skill, &self.rows, rank)?;
        let [x, z] = cell_of([target[0], target[2]]);
        // The renderer has no native client seed. Give each center its own continuing D2 stream.
        let serial = CASTS.fetch_add(1, Ordering::Relaxed);
        let key = (x as u64).rotate_left(32) ^ z as u64;
        let mut seed = D2Seed::for_unit(key, serial);
        let mut units = Vec::new();
        for tick in source.wave_ticks() {
            let delay = release_s.max(0.) + tick as f32 / CLASSIC_HZ;
            for [dx, dz] in source.drop_cells(&mut seed) {
                let at = [
                    2. * (x + dx) as f32 + 1.,
                    target[1],
                    2. * (z + dz) as f32 + 1.,
                ];
                units.push(unit(&self.area, at, delay));
            }
        }
        Ok(units)
    }
}

fn unit(plan: &MissilePlan, at: [f32; 3], delay: f32) -> EffectUnit {
    EffectUnit {
        missile: None,
        program: plan.program.clone(),
        anchor: at,
        delay_s: delay,
        life_s: plan.range_s(),
        offset: plan.offset,
        track: None,
        missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
        motion: Arc::new(Fixed { dir: [0., 0., 1.] }),
        running_for_life: true,
        hide_at_end: false,
        light: false,
        label: format!("{} {}", plan.skill_name, plan.missile),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::cast::int;

    #[test]
    fn installed_hero_curse_fx_uses_the_original_programs_and_release_waves() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let rows = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        for id in IDS {
            let skill = rows
                .iter()
                .find(|row| int(row, "*Id") == Some(id as i32))
                .unwrap();
            let fx = CurseFx::read(&read, id, &skill["skill"], skill)
                .unwrap_or_else(|error| panic!("{} {error}", skill["skill"]));
            let origin = [1., 2.5, 1.];
            let target = [1., 2.5, 21.];
            let cast = fx.start(origin, target);
            assert_eq!((cast.anchor, cast.delay_s, cast.life_s), (origin, 0., 0.8));
            assert!(cast.motion.path(0.2).0[2] > 0.);
            let release = 0.3;
            let drops = fx.drops(4, target, release).unwrap();
            assert!(!drops.is_empty());
            let source = CurseClient::from_rows(skill, &fx.rows, 4).unwrap();
            for drop in drops {
                assert_eq!(drop.offset, [0., 3., 0.]);
                assert_eq!(drop.anchor[1], target[1]);
                let dx = drop.anchor[0] - target[0];
                let dz = drop.anchor[2] - target[2];
                let radius = 2. * source.drop_radius_subtiles() as f32;
                assert!(dx * dx + dz * dz <= radius * radius);
                assert!(
                    source
                        .wave_ticks()
                        .any(
                            |tick| (release + tick as f32 / CLASSIC_HZ - drop.delay_s).abs() < 1e-6
                        )
                );
                assert_eq!(drop.life_s, 0.8);
            }
        }
    }
}
