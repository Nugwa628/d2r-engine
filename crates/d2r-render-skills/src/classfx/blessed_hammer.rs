//! Paladin 112. The installed client Do35 and server Do73 both select the type-14 spiral.
use super::{Read, cast, int, json_of, transformed_melee::ManaCost, tsv_rows};
use crate::map_particles::cast::{Creation, MissilePlan, Release};
use crate::map_particles::castapi::{
    CastInput, CastSkill, HitEvent, EffectMotion, EffectUnit, push_hit,
    diabskills::ANIMDATA,
};
use crate::map_particles::diablo::{CLASSIC_HZ, heading_quat};
use crate::map_particles::hitend::{CASTER, units_on};
use crate::map_units::{D2Seed, DamageTables, UnitHitResult, apply_ratio, roll_damage256, with_units};
use d2r_game::missile_collision::{
    MissileRow, UnknownPolicy, aim_to_cell_q12, cell_of, mask_with_size, path_step,
    q16_to_world, step_q16, world_to_q16,
};
use d2r_game::missile_unit_hit::{AlwaysHit, MissileUnitState, TargetUnit, UnitContact};
use d2r_game::skills::Tsv;
use d2r_game::walkability::CollisionGrid;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}};

pub(crate) const ID: u32 = 112;
pub(super) const MISSILE: &str = "blessedhammer";
const NAME: &str = "Blessed Hammer";
pub(crate) const PROGRAM: &str = "data/hd/vfx/particles/missiles/blessedhammer/vfx_blessedhammer_missile.particles";
pub(crate) const SHELL_MODEL: &str = "data/hd/vfx/meshes/missiles/blessedhammer/blessedhammer_transparent.model";
pub(crate) const BODY_MODEL: &str = "data/hd/vfx/meshes/missiles/blessedhammer/blessedhammer.model";
#[cfg(feature = "map-viewer")]
pub const BODY_LOD0: &str = "data/hd/vfx/meshes/missiles/blessedhammer/blessedhammer_lod0.model";
const MAGIC: usize = 1;
static SOURCE: Mutex<Option<Arc<Source>>> = Mutex::new(None);
static SEQUENCE: AtomicU64 = AtomicU64::new(0);
pub(super) static SKILL: Hammer = Hammer;

struct Source {
    row: MissileRow,
    mana: ManaCost,
    concentration_eighths: i32,
    actions: BTreeMap<String, (String, u32)>,
    root_yw: [f32; 2],
    damage_bonus: BTreeMap<String, [i32; 2]>,
}

fn source() -> Option<Arc<Source>> {
    SOURCE.lock().ok()?.clone()
}

fn field<'a>(r: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    r.get(key).map_or("", |v| v.trim())
}

pub(super) fn load(read: Read, skill: &BTreeMap<String, String>, install: bool) -> Result<MissilePlan, String> {
    let load = || {
        if [("skill", NAME), ("charclass", "pal"), ("anim", "SC"), ("EType", "mag"),
            ("srvmissilea", MISSILE), ("cltmissilea", MISSILE), ("stsound", "paladin_holybolt_cast"), ("calc1", "par1")]
            .iter().any(|&(key, value)| field(skill, key) != value)
            || (int(skill, "*Id"), int(skill, "srvdofunc"), int(skill, "cltdofunc")) != (Some(112), Some(73), Some(35))
            || !field(skill, "castoverlay").is_empty()
        {
            return Err("unsupported Blessed Hammer skill route".to_owned());
        }
        let concentration_eighths = int(skill, "Param1").ok_or("Blessed Hammer Concentration factor missing")?;
        let bytes = read(cast::MISSILES_TXT)?;
        let table = Tsv::parse(&bytes);
        let row = MissileRow::find(&table, MISSILE).ok_or("Blessed Hammer missile missing")?;
        let raw = tsv_rows(&bytes).iter().find(|r| field(r, "Missile") == MISSILE).cloned() // Borrowed rows
            .ok_or("Blessed Hammer missile fields missing")?;
        if (row.id, row.srv_do_func, row.clt_do_func, row.srv_dmg_func) != (92, 1, 1, 5)
            || (row.srv_hit_func, row.clt_hit_func, row.size, row.collide_type) != (0, 0, 1, 3)
            || row.skill != NAME || row.etype != "mag" || !row.last_collide || !row.pierce
            || row.to_hit || row.collide_kill || row.next_hit || row.activate != 0
            || (row.vel, row.max_vel, row.accel, row.range) != (18, 30, 250, 120)
            || (int(&raw, "InitSteps"), int(&raw, "dParam1"), int(&raw, "dParam2")) != (Some(6), Some(50), Some(50))
            || row.travel_sound != "paladin_blessedhammer_1" || row.hit_sound != "paladin_holybolt_impact_1"
        {
            return Err("unsupported Blessed Hammer missile route".into());
        }
        let map = json_of(read, cast::MISSILES_JSON)?;
        let plan = cast::missile_unit_plan(read, &map, &raw, ID, NAME, Creation::Single, 0)?;
        let definition = json_of(read, &format!("data/hd/missiles/{}.json", plan.entity))?;
        let components: Vec<_> = definition["entities"].as_array().into_iter().flatten()
            .flat_map(|e| e["components"].as_array().into_iter().flatten()).collect();
        let root = components.iter().find(|c| c["type"] == "UnitRootComponent").ok_or("missing hammer root")?;
        let q = &root["rotationOverride"];
        let root_yw = [q["y"].as_f64().ok_or("missing hammer root Y")? as f32,
                       q["w"].as_f64().ok_or("missing hammer root W")? as f32];
        if plan.program != PROGRAM || plan.offset != [0.; 3] || plan.track_transition.is_some()
            || q["x"] != 0. || q["z"] != 0. || root["doNotInheritRotation"] != false
            || (root_yw[0].hypot(root_yw[1]) - 1.).abs() > 1e-5
            || !components.iter().any(|c| c["filename"] == PROGRAM && c["hardKillOnDestroy"] == true)
        {
            return Err("unsupported Blessed Hammer HD root".into());
        }
        let animdata = read(ANIMDATA)?;
        let actions = super::timing::paladin_sc_actions(&animdata);
        if !actions.contains_key("hth_cast") {
            return Err("Blessed Hammer has no installed Paladin SC action".into());
        }
        let monsters = read("data/global/excel/monstats.txt")?;
        let monsters = Tsv::parse(&monsters);
        if ["lUndead", "hUndead", "demon"].iter().any(|key| !monsters.has(key)) {
            return Err("Blessed Hammer monster damage flags missing".into());
        }
        let damage_bonus = monsters.rows.iter().map(|m| {
            let undead = monsters.get(m, "lUndead") == "1" || monsters.get(m, "hUndead") == "1";
            let demon = monsters.get(m, "demon") == "1";
            let [undead_pct, demon_pct] = [int(&raw, "dParam1").unwrap_or(0), int(&raw, "dParam2").unwrap_or(0)];
            (monsters.get(m, "Id").to_owned(), [if undead { undead_pct } else { 0 }, if demon { demon_pct } else { 0 }])
        }).collect();
        Ok((plan, Arc::new(Source { row, mana: ManaCost::parse(skill)?, concentration_eighths, actions, root_yw, damage_bonus })))
    };
    let result = load();
    if install {
        *SOURCE.lock().map_err(|_| "Blessed Hammer source lock poisoned")? =
            result.as_ref().ok().map(|(_, source)| source.clone());
    }
    result.map(|(plan, _)| plan)
}

pub(super) fn release(clip: &str, duration: f32) -> Option<(Release, String)> {
    super::timing::paladin_sc_release(&source()?.actions, clip, duration)
}

fn cast_rank() -> Option<i32> {
    with_units(|reg| reg.damage_tables().map(|tables| tables.level)).filter(|&rank| rank > 0)
}

pub(super) fn release_cost256() -> Result<i32, &'static str> {
    let source = source().ok_or("Blessed Hammer source unavailable")?;
    Ok(source.mana.cost256(cast_rank().ok_or("Blessed Hammer cast rank unavailable")?))
}

pub(super) struct Hammer;

impl CastSkill for Hammer {
    fn id(&self) -> u32 { ID }

    fn sources(&self) -> &'static [&'static str] {
        &["Installed Paladin SC, skills 112 and missile 92", "Client Do35 / server Do73, type-14 path and Dmg05"]
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let source = source().ok_or("Blessed Hammer source unavailable")?;
            if !cast.origin.into_iter().chain(cast.target).all(f32::is_finite) {
                return Err("invalid Blessed Hammer aim".into());
            }
            let launch = cell_of(world_to_q16(cast.origin[0], cast.origin[2]));
            let origin = launch.map(centre);
            let [x, z] = q16_to_world(origin);
            let anchor = [x, cast.origin[1], z];
            let (steps, damage) = if let Some(grid) = cast.grid.as_deref() {
                let target = cell_of(world_to_q16(cast.target[0], cast.target[2]));
                if launch.into_iter().zip(target).any(|(a, b)| a.abs_diff(b) >= 100)
                    || mask_with_size(grid, launch, source.row.size, source.row.move_test_mask(), UnknownPolicy::Block).1.is_some()
                {
                    return Err("Blessed Hammer source position or aim is outside the missile path".into());
                }
                let server_owned = crate::map_player_hit::server_owned_resources();
                let damage = with_units(|reg| launch_damage(reg.damage_tables(), source.concentration_eighths, server_owned))?;
                (trace(&source.row, grid, origin), damage)
            } else {
                (trace_unblocked(&source.row, origin), [0, 0])
            };
            let life = (steps.len() - 1) as f32 / CLASSIC_HZ;
            let motion = Motion {
                damage, source: source.clone(), anchor, steps, life,
                progress: Mutex::new(Progress {
                    tick: 0,
                    contact: MissileUnitState::new(&source.row, Some(CASTER)),
                    seed: D2Seed::for_unit(ID.into(), SEQUENCE.fetch_add(1, Ordering::Relaxed)),
                }),
            };
            let mut unit = EffectUnit::missile(plan, cast, anchor, motion.path(0.).1, 0.);
            unit.life_s = life;
            unit.hide_at_end = true;
            unit.motion = Arc::new(motion);
            unit.policies.push("Installed type-14 path. 77 unique classic subtiles, fixed launch origin and row 92 LastCollide.".into());
            Ok(vec![unit])
        })())
    }
}

/// The two magic stats Do73 writes once, before the contact roll. A connected client has no damage tables: the server owns the damage.
fn launch_damage(tables: Option<&DamageTables>, concentration_eighths: i32, server_owned: bool) -> Result<[i32; 2], &'static str> {
    if server_owned {
        return Ok([0, 0]);
    }
    let (rank, damage) = tables.and_then(|tables| {
        let skill = tables.skill(NAME)?;
        let range = skill.elem_range256(tables.level);
        (tables.level > 0 && skill.etype == "mag" && range[0] > 0 && range[0] <= range[1])
            .then_some((tables.level, range))
    }).ok_or("Blessed Hammer installed damage unavailable")?;
    let aura = super::concentration_damage(super::selected_aura(), rank);
    let percent = 100 + aura * concentration_eighths / 8;
    Ok(damage.map(|endpoint| apply_ratio(endpoint, percent, 100)))
}

fn centre(cell: i64) -> i64 { (cell << 16) + 0x8000 }

fn spiral(origin: [i64; 2]) -> Vec<[i64; 2]> {
    // The modern path solver samples a 512-entry sine table. It uses every 16th
    // angle with X a quarter turn ahead of Z and discards duplicate subtiles.
    let mut previous = cell_of(origin);
    let mut points = Vec::with_capacity(77);
    for index in 1.. {
        let angle = (index % 32) as f64 * std::f64::consts::TAU / 32.;
        let (sin, cos) = angle.sin_cos();
        let radius = (index * 9600) as f32;
        let coords = [cos, sin].map(|a| (a as f32 * radius) as i64);
        let cell = cell_of(std::array::from_fn(|axis| origin[axis] + coords[axis]));
        if cell != previous {
            points.push(cell);
            previous = cell;
            if points.len() == 77 {
                break;
            }
        }
    }
    points
}

struct Step {
    xz: [f32; 2],
    entered: Vec<[i64; 2]>,
}

fn trace(row: &MissileRow, grid: &CollisionGrid, origin: [i64; 2]) -> Vec<Step> {
    let points = spiral(origin);
    let (mut pos, mut waypoint, mut velocity) = (origin, 0, row.stored_vel());
    let mut steps = vec![Step { xz: q16_to_world(origin), entered: Vec::new() }];
    for tick in 1..=row.range {
        if tick % 5 == 0 {
            velocity = (velocity + i64::from(row.accel)).min(i64::from(row.max_vel) << 8);
        }
        let cell = points[waypoint];
        let delta = std::array::from_fn(|axis| centre(cell[axis]) - pos[axis]);
        let aim = aim_to_cell_q12(pos, cell);
        let v = step_q16(aim, velocity);
        let extent = v[0].abs().max(v[1].abs());
        let reaches = delta.iter().all(|d: &i64| d.abs() <= extent);
        let step = path_step(grid, pos, if reaches { delta } else { v }, row.size, row.move_test_mask(), UnknownPolicy::Block);
        pos = step.pos;
        let stops = step.blocked.is_some() || tick == row.range;
        steps.push(Step { xz: q16_to_world(pos), entered: if stops { Vec::new() } else { step.entered } });
        if stops {
            break;
        }
        waypoint += usize::from(reaches);
        if waypoint == points.len() {
            break;
        }
    }
    steps
}

/// Connected presentation trace of the exact installed type-14 Blessed Hammer spiral
/// (row 92 `Vel`/`MaxVel`/`Accel`/`Range` and 77 unique subtiles) when no local collision grid is loaded.
fn trace_unblocked(row: &MissileRow, origin: [i64; 2]) -> Vec<Step> {
    let points = spiral(origin);
    let (mut pos, mut waypoint, mut velocity) = (origin, 0, row.stored_vel());
    let mut steps = vec![Step { xz: q16_to_world(origin), entered: Vec::new() }];
    for tick in 1..=row.range {
        if tick % 5 == 0 {
            velocity = (velocity + i64::from(row.accel)).min(i64::from(row.max_vel) << 8);
        }
        let cell = points[waypoint];
        let delta = std::array::from_fn(|axis| centre(cell[axis]) - pos[axis]);
        let aim = aim_to_cell_q12(pos, cell);
        let v = step_q16(aim, velocity);
        let extent = v[0].abs().max(v[1].abs());
        let reaches = delta.iter().all(|d: &i64| d.abs() <= extent);
        let dv = if reaches { delta } else { v };
        pos = [pos[0] + dv[0], pos[1] + dv[1]];
        steps.push(Step { xz: q16_to_world(pos), entered: Vec::new() });
        if tick == row.range {
            break;
        }
        waypoint += usize::from(reaches);
        if waypoint == points.len() {
            break;
        }
    }
    steps
}

struct Progress {
    tick: usize,
    contact: MissileUnitState,
    seed: D2Seed,
}

struct Motion {
    source: Arc<Source>,
    damage: [i32; 2],
    anchor: [f32; 3],
    steps: Vec<Step>,
    life: f32,
    progress: Mutex<Progress>,
}

impl Motion {
    fn sample(&self, age: f32) -> (&Step, &Step, f32) {
        let end = self.steps.len() - 1;
        let t = (age * CLASSIC_HZ).clamp(0., end as f32);
        let i = (t as usize).min(end - 1);
        (&self.steps[i], &self.steps[i + 1], t - i as f32)
    }

    fn hit(&self, tick: usize, progress: &mut Progress) {
        let step = &self.steps[tick];
        if step.entered.is_empty() {
            return;
        }
        let row = &self.source.row;
        with_units(|reg| {
            let mut targets: Vec<_> = reg.units().iter().filter(|unit| {
                unit.targetable() && reg.kind(unit.kind).corpse.hostile
            }).filter_map(|unit| {
                let id = u32::try_from(unit.id).ok()?;
                Some(TargetUnit::monster(id, cell_of(world_to_q16(unit.pos[0], unit.pos[2])), unit.size[0].min(3) as u8))
            }).collect();
            let mut contact = UnitContact::new(row, &mut targets, Some(CASTER), AlwaysHit);
            contact.state = progress.contact.clone();
            contact.frames_left = row.range - tick as i32;
            for &cell in &step.entered {
                let query = d2r_game::missile_collision::UnitQuery {
                    tick: tick as u32, cell, size: row.size, mode_mask: row.move_test_mask(),
                };
                if contact.probe(query).is_some() {
                    break;
                }
            }
            progress.contact = contact.state;
            for hit in contact.outcomes.into_iter().filter(|hit| hit.damage) {
                let id = u64::from(hit.unit.id);
                let Some(unit) = reg.unit(id) else { continue };
                let bonus = self.source.damage_bonus.get(&unit.monstats).copied().unwrap_or_default();
                let base = roll_damage256(&mut progress.seed, self.damage);
                let amount = bonus.into_iter().fold(base, |sum, pct| sum + base * pct / 100);
                if reg.damage_element_table(id, NAME, Some(MISSILE), MAGIC, [amount; 2]) != UnitHitResult::NoUnit {
                    push_hit(HitEvent {
                        skill: NAME.into(), missile: MISSILE.into(), after_cast_s: 0.,
                        world: [step.xz[0], self.anchor[1], step.xz[1]],
                        hit_sound: Some(row.hit_sound.clone()), wall: false,
                    });
                }
            }
        });
    }
}

impl EffectMotion for Motion {
    fn path(&self, age: f32) -> ([f32; 3], [f32; 3]) {
        let (a, b, f) = self.sample(age);
        let [dx, dz] = std::array::from_fn(|i| b.xz[i] - a.xz[i]);
        let distance = dx.hypot(dz);
        let dir = if distance > 0. { [dx / distance, 0., dz / distance] } else { [0., 0., 1.] };
        ([a.xz[0] + dx * f - self.anchor[0], 0., a.xz[1] + dz * f - self.anchor[2]], dir)
    }

    fn speed_at(&self, age: f32) -> f32 {
        let (a, b, _) = self.sample(age);
        (b.xz[0] - a.xz[0]).hypot(b.xz[1] - a.xz[1]) * CLASSIC_HZ
    }

    fn rotation_at(&self, age: f32) -> Option<[f32; 4]> {
        let [_, hy, _, hw] = heading_quat(self.path(age).1);
        let [y, w] = self.source.root_yw;
        Some([0., hy * w + hw * y, 0., hw * w - hy * y])
    }

    fn advance_to(&self, age: f32) {
        if !units_on(ID) {
            return;
        }
        let Ok(mut progress) = self.progress.lock() else { return };
        let due = ((age * CLASSIC_HZ + 1e-4) as usize).min(self.steps.len() - 1);
        while progress.tick < due {
            progress.tick += 1;
            self.hit(progress.tick, &mut progress);
        }
    }

    fn live_range_s(&self) -> Option<f32> { Some(self.life) }
}

#[cfg(test)]
mod tests {
    use super::launch_damage;
    use crate::map_units::{DamageTables, SkillDamageRow};

    #[test]
    fn connected_hammer_needs_no_local_damage_tables() {
        let row = SkillDamageRow { skill: super::NAME.into(), etype: "mag".into(), e_min: 12, e_max: 16, hit_shift: 8, ..Default::default() };
        let tables = DamageTables { level: 1, skills: vec![row], ..Default::default() };
        assert_eq!(launch_damage(None, 4, true), Ok([0, 0]));
        assert_eq!(launch_damage(Some(&tables), 4, true), Ok([0, 0]));
        assert!(launch_damage(None, 4, false).is_err());
        assert_eq!(launch_damage(Some(&tables), 4, false), Ok([12 << 8, 16 << 8]));
    }
}
