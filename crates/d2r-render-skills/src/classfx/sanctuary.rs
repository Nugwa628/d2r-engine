//! Stationary client missiles of the selected Paladin Sanctuary state.
use super::{Read, int, json_of, tsv_rows};
use crate::map_particles::{
    ParticleStreamer,
    cast::{self, CastFx, MissilePlan, Release},
    castapi::{Fixed, EffectUnit},
};
use crate::map_units::{D2Seed, HD_PER_SUBTILE};
use crate::map_viewer::FloorMap;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

pub(super) const ID: u32 = 119;
pub mod pulse;
pub(super) const PACK_KEY: u32 = 0x1262_0000 + ID;
type Row = BTreeMap<String, String>;

struct Source {
    radius: [i32; 2],
    missile: MissilePlan,
}
static SOURCE: Mutex<Option<Arc<Source>>> = Mutex::new(None);

fn read_source(read: Read, skill: &Row, states: &[Row]) -> Result<Source, String> {
    let state = states
        .iter()
        .find(|r| r.get("state") == skill.get("aurastate"));
    if int(skill, "*Id") != Some(ID as i32)
        || state.and_then(|r| int(r, "cltactivefunc")) != Some(86)
        || skill.get("aurarangecalc").map(String::as_str) != Some("ln12")
    {
        return Err("Sanctuary requires client state function 86 and its ln12 radius".into());
    }
    let radius = [
        int(skill, "Param1").ok_or("missing radius baseline")?,
        int(skill, "Param2").ok_or("missing radius increment")?,
    ];
    let name = skill
        .get("cltmissilea")
        .ok_or("missing Sanctuary client missile")?;
    let map = json_of(read, cast::MISSILES_JSON)?;
    let rows = tsv_rows(&read(cast::MISSILES_TXT)?);
    let row = rows
        .iter()
        .find(|r| r.get("Missile") == Some(name))
        .ok_or("missing Sanctuary missile row")?;
    if int(row, "pCltDoFunc") != Some(1)
        || int(row, "Range").unwrap_or(0) <= 0
        || int(row, "Vel").unwrap_or(0) != 0
    {
        return Err("Sanctuary client missile is not stationary with a finite range".into());
    }
    let missile = cast::explosion_plan(read, &map, &rows, name, PACK_KEY, "Sanctuary")?;
    Ok(Source { radius, missile })
}

pub(super) fn plan(
    read: Read,
    skill: &Row,
    states: &[Row],
    install: bool,
) -> Result<MissilePlan, String> {
    let source = read_source(read, skill, states).map(Arc::new);
    if install {
        pulse::install(read, skill);
        *SOURCE.lock().unwrap() = source.as_ref().ok().cloned();
    }
    source.map(|s| s.missile.clone())
}

/// One invocation of the installed active-state handler. Rejected offsets cost an attempt.
/// The direction roll follows successful missile creation, including a valid room at the point.
fn scatter<T>(
    seed: &mut D2Seed,
    radius: i32,
    base: i32,
    mut admit: impl FnMut([i32; 2]) -> Option<T>,
    mut emit: impl FnMut(T, u32),
) {
    if radius <= 0 || base <= 0 {
        return;
    }
    let square = radius * radius;
    let attempts = square / (base * base) / (1 + seed.roll_limited(18) as i32);
    let span = 2 * radius + 1;
    for _ in 0..attempts {
        let x = seed.roll_limited(span) as i32 - radius;
        let z = seed.roll_limited(span) as i32 - radius;
        if x * x + z * z < square {
            let offset = [x + 2, z + 2];
            if let Some(point) = admit(offset) {
                emit(point, seed.roll_limited(64));
            }
        }
    }
}

pub struct Area {
    seed: D2Seed,
    last_tick: Option<u64>,
    count: u64,
}

fn wilderness(level: &str) -> bool {
    !crate::map_monsters::is_town(level)
        && !matches!(level.parse::<u32>(), Ok(1 | 40 | 75 | 103 | 109))
}

impl Area {
    pub fn new(map_seed: u64) -> Self {
        Self {
            seed: D2Seed::for_unit(map_seed, 0),
            last_tick: None,
            count: 0,
        }
    }

    pub fn frame(
        &mut self,
        scene: &mut ParticleStreamer,
        now: f64,
        player: Option<[f32; 3]>,
        levels: &[(String, [i64; 4])],
        floor: &FloorMap,
    ) {
        let Some(player) = player.filter(|_| super::selected_aura() == ID) else {
            if self.last_tick.take().is_some() {
                println!(
                    "906 Sanctuary area deselected: {} client bolts created",
                    self.count
                );
                self.count = 0;
            }
            return;
        };
        let tick = (now * 25.0 + 1e-6).floor() as u64;
        let Some(previous) = self.last_tick.replace(tick) else {
            return;
        };
        if tick <= previous {
            return;
        }
        let Some(level) = crate::map_particles::rain::level_at(levels, None, player) else {
            return;
        };
        if !wilderness(level)
            || crate::map_player_hit::player_life().is_some_and(|p| p.life256 <= 0)
        {
            return;
        }
        let Some(source) = SOURCE.lock().unwrap().clone() else {
            return;
        };
        let Some(rank) = super::necro_curse::active_rank().filter(|rank| *rank > 0) else {
            return;
        };
        let radius = source.radius[0] + (rank - 1) * source.radius[1];
        let plan = &source.missile;
        let Some(effect) = cast::bound_effect(&plan.program) else {
            return;
        };
        let center = [player[0], player[2]].map(|v| (v / HD_PER_SUBTILE).floor() as i32);
        let point = |d: [i32; 2]| {
            [
                (center[0] + d[0]) as f32 * HD_PER_SUBTILE,
                (center[1] + d[1]) as f32 * HD_PER_SUBTILE,
            ]
        };
        let release = Release {
            time: 0.,
            bone: String::new(),
            offset: [0.; 3],
        };
        for _ in
            0..(tick - previous).min(crate::map_particles::castapi::MAX_TICK_FRAMES as u64)
        {
            scatter(
                &mut self.seed,
                radius,
                source.radius[0],
                |d| {
                    let [x, z] = point(d);
                    floor.sample(x, z).map(|y| [x, y, z])
                },
                |[x, y, z], heading| {
                    let (sin, cos) = (heading as f32 * std::f32::consts::TAU / 64.).sin_cos();
                    let unit = EffectUnit {
                        missile: None,
                        program: plan.program.clone(),
                        anchor: [x, y, z],
                        delay_s: 0.,
                        life_s: plan.range_s(),
                        offset: plan.offset,
                        track: None,
                        missile_frames: Some((plan.range_frames, 25.)),
                        motion: Arc::new(Fixed {
                            dir: [sin, 0., cos],
                        }),
                        running_for_life: true,
                        hide_at_end: false,
                        light: plan.light.is_some_and(|v| v > 0),
                        label: "Sanctuary bolt".into(),
                        host_ints: Vec::new(),
                        seed: None,
                        policies: Vec::new(),
                        model_missile: false,
                    };
                    match CastFx::from_bound_unit(
                        effect.clone(),
                        unit,
                        &release,
                        None,
                        0,
                        1,
                        self.count == 0,
                    ) {
                        Ok(mut fx) => {
                            fx.report.suppress_finish_log = self.count != 0;
                            if self.count == 0 {
                                println!(
                                    "906 Sanctuary first area bolt: level {level}, rank {rank}, radius {radius} subtiles, caster {center:?}, anchor [{x},{y},{z}], heading {heading}, {} frames, {}",
                                    plan.range_frames, plan.program
                                );
                            }
                            self.count += 1;
                            scene.casts.push(fx);
                        }
                        Err(e) => eprintln!("906 Sanctuary client bolt withheld: {e}"),
                    }
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanctuary_client_scatter_matches_original_room_and_seed_controls() {
        for town in [
            "1",
            "40",
            "75",
            "103",
            "109",
            "Rogue Encampment",
            "Harrogath",
            "Act 4 - Town",
        ] {
            assert!(!wilderness(town));
        }
        assert!(wilderness("Blood Moor"));
        for (rank, frames, expected, final_seed) in [
            (
                1,
                50,
                vec![([-2, 1], 63), ([1, 0], 56)],
                [3848403244, 1304551155],
            ),
            (
                20,
                4,
                vec![
                    ([-7, 10], 57),
                    ([21, 13], 6),
                    ([18, -3], 46),
                    ([-10, -1], 63),
                    ([-15, -2], 49),
                    ([-3, 0], 50),
                ],
                [509946482, 1605050677],
            ),
        ] {
            let mut seed = D2Seed { lo: 1, hi: 666 };
            let mut created = Vec::new();
            for _ in 0..frames {
                scatter(&mut seed, 5 + rank - 1, 5, Some, |p, h| {
                    created.push((p, h))
                });
            }
            assert_eq!(created, expected);
            assert_eq!([seed.lo, seed.hi], final_seed);
        }
        let mut seed = D2Seed { lo: 1, hi: 666 };
        let mut attempts = 0;
        for _ in 0..4 {
            scatter(
                &mut seed,
                24,
                5,
                |_| {
                    attempts += 1;
                    None::<()>
                },
                |_, _| panic!("rejected room"),
            );
        }
        assert_eq!((attempts, seed.lo, seed.hi), (10, 1947180978, 900803696));
    }

    #[test]
    #[ignore = "requires installed game tables and HD definitions"]
    fn sanctuary_installed_client_state_and_missile() {
        let game = d2r_assets::gamefiles::require();
        let read = |key: &str| game.read(key).map_err(|e| e.to_string());
        let skills = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let skill = skills.iter().find(|r| int(r, "*Id") == Some(119)).unwrap();
        let states = tsv_rows(&read(super::super::STATES_TXT).unwrap());
        let source = read_source(&read, skill, &states).unwrap();
        assert_eq!(source.radius, [5, 1]);
        assert_eq!(source.missile.missile, "sanctuarybolt");
        assert_eq!(source.missile.entity, "gleam");
        assert_eq!(
            source.missile.program.to_ascii_lowercase(),
            "data/hd/vfx/particles/missiles/gleam/fx_ice_gleam.particles"
        );
        assert_eq!(source.missile.offset, [0.; 3]);
        assert_eq!(source.missile.range_frames, 14.);
    }
}
