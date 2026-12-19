//! Ordinary Bone Spirit uses the installed guided missile and terminal effect.
use super::{Read, ring_presentation, sweep_on};
use crate::map_particles::cast::{MissilePlan, SubPlan, SubRole};
use crate::map_particles::castapi::{
    CastInput, CastSkill, Fixed, HitEvent, EffectMotion, EffectUnit,
    bone_spirit::BoneSpiritSource, push_hit,
};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_units::{DamageRule, UnitId, with_units};
use d2r_game::missile_collision::{
    End, MissileTracer, TickOutcome, UnitHit, UnitQuery, UnknownPolicy, aim_to_cell_q12, cell_of,
    q16_to_world, world_to_q16,
};
use d2r_game::walkability::CollisionGrid;
use std::sync::{Arc, Mutex};

pub(super) use crate::map_particles::castapi::bone_spirit::HERO_BONE_SPIRIT as ID;
const NAME: &str = "Bone Spirit";
const MISSILE: &str = "bonespirit";
pub(super) static SKILL: BoneSpirit = BoneSpirit;
static SOURCE: Mutex<Option<Arc<BoneSpiritSource>>> = Mutex::new(None);

pub(super) fn load(read: Read, install: bool) -> Result<MissilePlan, String> {
    let source = BoneSpiritSource::load(read, ID).map(Arc::new);
    if install {
        *SOURCE
            .lock()
            .map_err(|_| "Bone Spirit source lock poisoned")? = source.as_ref().ok().cloned();
    }
    source.map(|source| {
        let mut plan = source.flight.clone();
        plan.subs.push(SubPlan {
            role: SubRole::WallHit,
            plan: source.impact.clone(),
        });
        plan
    })
}

pub(super) struct BoneSpirit;

impl CastSkill for BoneSpirit {
    fn id(&self) -> u32 {
        ID
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed Bone Spirit 93 / 193",
            "D2MOO guided missile Do7 and Hit10",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        load(read, false)
    }

    fn spawn(
        &self,
        plan: &MissilePlan,
        cast: &CastInput,
    ) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let source = SOURCE
                .lock()
                .ok()
                .and_then(|source| source.clone())
                .ok_or("Bone Spirit source unavailable")?;
            let grid = cast
                .grid
                .clone()
                .unwrap_or_else(|| Arc::new(CollisionGrid { width: 0, height: 0, flags: Vec::new(), known: Vec::new(), sha256: String::new() }));
            let selected = with_units(|registry| {
                registry
                    .units()
                    .iter()
                    .filter(|unit| {
                        unit.targetable() && !crate::corpse::in_town(registry, unit.pos)
                    })
                    .filter_map(|unit| {
                        let d = (unit.pos[0] - cast.target[0]).hypot(unit.pos[2] - cast.target[2]);
                        (d <= unit.radius_hd).then_some((d, unit.id, unit.pos))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            });
            // In connected d2r-client, map_units is empty; lock onto the nearest living hostile
            // ExternalUnits unit near the aim point so Bone Spirit visually steers and explodes on contact.
            let ext_selected = if selected.is_none() {
                crate::map_external_units::with_external_units(|store| {
                    store
                        .iter()
                        .filter(|(_, u)| u.mode.live() && !super::amazon::is_friendly_or_trap(&u.monstats))
                        .filter_map(|(key, u)| {
                            let d = (u.pos[0] - cast.target[0]).hypot(u.pos[2] - cast.target[2]);
                            (d <= 8.0).then_some((d, key, u.pos))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                })
            } else {
                None
            };
            let target = selected.map(|(_, id, _)| id);
            let ext_target = ext_selected.map(|(_, key, _)| key);
            let aim = selected
                .map(|(_, _, pos)| pos)
                .or_else(|| ext_selected.map(|(_, _, pos)| pos))
                .unwrap_or(cast.target);
            let from = world_to_q16(cast.origin[0], cast.origin[2]);
            let dir = aim_to_cell_q12(from, cell_of(world_to_q16(aim[0], aim[2])));
            if dir == [0; 2] {
                return Err("Bone Spirit aim is the caster's subtile".into());
            }
            let mut unit = EffectUnit::missile(plan, cast, cast.origin, heading(dir), 0.);
            if std::env::var("D2R_CAST_TRACK").as_deref() != Ok("0") {
                unit.track = plan
                    .track_transition
                    .filter(|&time| time > 0.)
                    .zip(cast.release_rel);
            }
            let unknown = if grid.width == 0 || grid.height == 0 {
                UnknownPolicy::UseFlags
            } else {
                UnknownPolicy::Block
            };
            let tracer = MissileTracer::new(&source.row, from, dir, None, unknown);
            unit.motion = Arc::new(Guided {
                source,
                grid,
                target,
                ext_target,
                launch: cast.origin,
                motion: Mutex::new(Flight {
                    tracer,
                    samples: vec![Sample {
                        delta: [0.; 3],
                        heading: heading(dir),
                    }],
                    ended: None,
                }),
            });
            unit.policies.push("Bone Spirit initial targeted lock and installed Do7 steering; ground replacement pending".into());
            Ok(vec![unit])
        })())
    }
}

#[derive(Clone, Copy)]
struct Sample {
    delta: [f32; 3],
    heading: [f32; 3],
}

struct Flight {
    tracer: MissileTracer,
    samples: Vec<Sample>,
    ended: Option<f32>,
}

struct Guided {
    source: Arc<BoneSpiritSource>,
    grid: Arc<CollisionGrid>,
    target: Option<UnitId>,
    ext_target: Option<u64>,
    launch: [f32; 3],
    motion: Mutex<Flight>,
}

fn heading([x, z]: [i64; 2]) -> [f32; 3] {
    [x as f32 / 4096., 0., z as f32 / 4096.]
}

fn footprint_delta(a: [i64; 2], b: [i64; 2], missile: u8, target: u32) -> [i64; 2] {
    let clearance = i64::from(missile / 2) + i64::from(target / 2);
    std::array::from_fn(|i| ((a[i] - b[i]).abs() - clearance).max(0))
}

impl EffectMotion for Guided {
    fn path(&self, time: f32) -> ([f32; 3], [f32; 3]) {
        let motion = self.motion.lock().unwrap_or_else(|p| p.into_inner());
        let last = motion.samples.len() - 1;
        let tick = (time * CLASSIC_HZ).clamp(0., last as f32);
        let i = tick.floor() as usize;
        let sample = motion.samples[i];
        let next = motion.samples[(i + 1).min(last)];
        let delta = std::array::from_fn(|j| {
            sample.delta[j] + (next.delta[j] - sample.delta[j]) * tick.fract()
        });
        (delta, sample.heading)
    }

    fn speed_at(&self, _time: f32) -> f32 {
        self.source.flight.speed_world_per_s
    }

    fn end_s(&self) -> Option<f32> {
        self.motion.lock().ok()?.ended
    }

    fn advance_to(&self, age: f32) {
        let due = (age * CLASSIC_HZ + 1e-6).floor().max(0.) as u32;
        let Ok(mut flight) = self.motion.lock() else {
            return;
        };
        if flight.ended.is_some() || flight.tracer.tick >= due {
            return;
        }
        let mut ext_live = self.ext_target.and_then(|key| {
            crate::map_external_units::with_external_units(|store| {
                let u = store.get(key)?;
                (u.mode.live() && u.life > 0.0 && !super::amazon::is_friendly_or_trap(&u.monstats))
                    .then(|| (key, cell_of(world_to_q16(u.pos[0], u.pos[2])), 2u32))
            })
        });
        let has_grid = self.grid.width > 0 && self.grid.height > 0;
        with_units(|registry| {
            let target = self
                .target
                .and_then(|id| registry.unit(id))
                .filter(|target| target.targetable())
                .map(|unit| {
                    (
                        unit.id,
                        cell_of(world_to_q16(unit.pos[0], unit.pos[2])),
                        unit.size[0],
                    )
                });
            while flight.tracer.tick < due {
                // On ground casts without a locked target, acquire the nearest
                // living hostile ExternalUnit within 30 HD (15 subtiles) on client_reaim ticks.
                if target.is_none() && ext_live.is_none() && !has_grid && self.source.client_reaim(flight.tracer.frame, Some(1)) {
                    let cur = q16_to_world(flight.tracer.pos);
                    ext_live = crate::map_external_units::with_external_units(|store| {
                        store
                            .iter()
                            .filter(|(_, u)| u.mode.live() && u.life > 0.0 && !super::amazon::is_friendly_or_trap(&u.monstats))
                            .filter_map(|(key, u)| {
                                let d = (u.pos[0] - cur[0]).hypot(u.pos[2] - cur[1]);
                                (d <= 30.0).then_some((d, key, u.pos))
                            })
                            .min_by(|a, b| a.0.total_cmp(&b.0))
                            .map(|(_, key, pos)| (key, cell_of(world_to_q16(pos[0], pos[2])), 2u32))
                    });
                }
                let steer_target = target.or(ext_live);
                let tracer = &mut flight.tracer;
                if let Some((_, cell, size)) = steer_target {
                    let [x, z] = footprint_delta(cell_of(tracer.pos), cell, tracer.size, size);
                    let distance = (x.max(z) + x.min(z) / 2) as i32;
                    if self.source.client_reaim(tracer.frame, Some(distance)) {
                        let next_dir = aim_to_cell_q12(tracer.pos, cell);
                        if next_dir != [0; 2] {
                            tracer.dir_q12 = next_dir;
                        }
                    }
                }
                let mut contact = |query: UnitQuery| {
                    let (id, cell, size) = steer_target?;
                    (footprint_delta(query.cell, cell, query.size, size) == [0; 2]).then_some(
                        UnitHit {
                            cell: query.cell,
                            unit: id as u32,
                        },
                    )
                };
                let end = super::amazon::tick_guided(
                    tracer,
                    has_grid.then_some(&*self.grid),
                    Some(&mut contact),
                );
                let [x, z] = q16_to_world(tracer.pos);
                let dir = heading(tracer.dir_q12);
                flight.samples.push(Sample {
                    delta: [x - self.launch[0], 0., z - self.launch[2]],
                    heading: dir,
                });
                let TickOutcome::Ended(end) = end else {
                    continue;
                };
                flight.ended = Some(end.tick as f32 / CLASSIC_HZ);
                let floor = [x, self.launch[1], z];
                if !crate::corpse::in_town(registry, floor) {
                    if let (End::Unit(_), Some((id, _, _))) = (end.end, target) {
                        let rule = registry
                            .damage_tables()
                            .map(|tables| tables.rule(NAME, Some(MISSILE)));
                        if let Some(DamageRule::Table {
                            row,
                            elem: 1,
                            range256,
                        }) = rule
                            && row == NAME
                        {
                            registry.damage_element_table(id, NAME, Some(MISSILE), 1, range256);
                        }
                        if sweep_on() {
                            println!(
                                "906 classes Bone Spirit contacted unit {id} at missile tick {}",
                                end.tick
                            );
                        }
                    }
                    self.impact(floor, dir, end.tick, matches!(end.end, End::Barrier(_)));
                }
                break;
            }
        });
    }
}

impl Guided {
    fn impact(&self, floor: [f32; 3], dir: [f32; 3], tick: u32, wall: bool) {
        let plan = &self.source.impact;
        let clock = crate::map_particles::cast::clock(0.);
        let unit = EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: floor,
            delay_s: 0.,
            life_s: plan.range_s(),
            offset: plan.offset,
            track: None,
            missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            motion: Arc::new(Fixed { dir }),
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label: "Bone Spirit impact".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        };
        ring_presentation::enqueue(ring_presentation::Presentation {
            skill: ID,
            name: NAME,
            missile: Some("bonespiritexplode"),
            event: "bone spirit impact",
            clock: (clock * f64::from(CLASSIC_HZ)) as u64,
            target: self.target,
            units: vec![unit],
        });
        if !self.source.row.hit_sound.is_empty() {
            push_hit(HitEvent {
                skill: NAME.into(),
                missile: MISSILE.into(),
                after_cast_s: 0.,
                world: floor,
                hit_sound: Some(self.source.row.hit_sound.clone()),
                wall,
            });
        }
        if sweep_on() {
            println!(
                "906 classes Bone Spirit terminal tick {tick}, world {floor:?}, barrier {wall}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn installed_spirit_flight_keeps_footprint_steering_and_terminal_clock() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let source = Arc::new(BoneSpiritSource::load(&read, ID).unwrap());
        let plan = load(&read, true).unwrap();
        assert_eq!(plan.subs.len(), 1);
        assert_eq!(plan.subs[0].plan.missile, "bonespiritexplode");
        assert_eq!(footprint_delta([10, 10], [15, 13], 1, 2), [4, 2]);
        assert!(!source.client_reaim(128, Some(5)));
        assert!(source.client_reaim(125, Some(5)));
        assert!(!source.client_reaim(125, None));
        let launch = [10., 2., 10.];
        let grid = Arc::new(CollisionGrid {
            width: 200,
            height: 200,
            flags: vec![0; 40000],
            known: vec![1; 40000],
            sha256: String::new(),
        });
        let dir = [0, 4096];
        let tracer = MissileTracer::new(
            &source.row,
            world_to_q16(launch[0], launch[2]),
            dir,
            None,
            UnknownPolicy::Block,
        );
        let motion = Guided {
            source,
            grid,
            target: None,
            ext_target: None,
            launch,
            motion: Mutex::new(Flight {
                tracer,
                samples: vec![Sample {
                    delta: [0.; 3],
                    heading: heading(dir),
                }],
                ended: None,
            }),
        };
        motion.advance_to(1.);
        let (delta, dir) = motion.path(1.);
        assert_eq!(dir, [0., 0., 1.]);
        assert_eq!([delta[0], delta[1]], [0., 0.]);
        assert!(delta[2] > 0.);
        assert_eq!(motion.end_s(), None);
        motion.advance_to(6.);
        assert_eq!(motion.end_s(), Some(128. / CLASSIC_HZ));
        assert_eq!(motion.path(10.), motion.path(128. / CLASSIC_HZ));
        ring_presentation::take();
    }
}
