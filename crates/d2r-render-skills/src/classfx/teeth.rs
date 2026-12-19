//! Teeth uses the installed SrvDo008 fan, shared with Shock Wave.
use super::{Read, cast, int, json_of, shock_wave, tsv_rows};
use super::transformed_melee::ManaCost;
use crate::map_particles::cast::{Creation, MissilePlan, SubPlan, SubRole};
use crate::map_particles::castapi::{CastInput, CastSkill, EffectUnit, Fixed, Straight};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_units::{DamageRule, with_units};
use d2r_game::missile_collision::{MissileRow, cell_of, world_to_q16};
use d2r_game::missile_unit_hit::eval_skill_calc;
use d2r_game::skills::Tsv;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

pub(crate) const ID: u32 = 67;
const SKILL_NAME: &str = "Teeth";
const MISSILE: &str = "teeth";
const CAST_MISSILE: &str = "bonecast";
const CAST_PROGRAM: &str = "data/hd/vfx/particles/missiles/bone_cast/vfx_bone_cast.particles";
pub(super) static SKILL: Teeth = Teeth;
static SOURCE: Mutex<Option<Arc<Source>>> = Mutex::new(None);

struct Source {
    missile: MissileRow,
    cast_flash: MissilePlan,
    params: [i32; 8],
    mana: ManaCost,
}

impl Source {
    fn count(&self, rank: i32) -> Result<i64, String> {
        let count = eval_skill_calc("ln12", &self.params, rank, &|_| None)?.min(24);
        if !(1..=24).contains(&count) {
            return Err(format!("unsupported Teeth fan count {count}"));
        }
        Ok(i64::from(count))
    }
}

pub(crate) fn release_cost256() -> Result<i32, &'static str> {
    let rank = super::necro_curse::active_rank()
        .or_else(|| super::war_cry_presentation::local_level(ID).map(i32::from))
        .unwrap_or(1);
    let source = SOURCE.lock().map_err(|_| "Teeth source lock poisoned")?;
    let source = source.as_ref().ok_or("Teeth source unavailable")?;
    Ok(source.mana.cost256(rank))
}

pub(super) fn load(
    read: Read,
    skill: &BTreeMap<String, String>,
    install: bool,
) -> Result<MissilePlan, String> {
    let build = || {
        let text = |key| skill.get(key).map(|value| value.trim().trim_matches('"')).unwrap_or("");
        let expected = [
            ("skill", SKILL_NAME),
            ("charclass", "nec"),
            ("anim", "SC"),
            ("srvdofunc", "8"),
            ("cltstfunc", "19"),
            ("cltdofunc", "17"),
            ("srvmissilea", MISSILE),
            ("cltmissilea", MISSILE),
            ("cltmissilec", CAST_MISSILE),
            ("calc1", "min(ln12,24)"),
            ("calc2", "par3"),
            ("EType", "mag"),
        ];
        if int(skill, "*Id") != Some(ID as i32)
            || expected.into_iter().any(|(key, value)| text(key) != value)
            || !["srvmissile", "srvmissileb", "calc3", "SrcDam"]
                .into_iter()
                .all(|key| matches!(text(key), "" | "0"))
            || int(skill, "Param3") != Some(0)
        {
            return Err(
                "Teeth does not use the supported magic fan with immediate activation".into(),
            );
        }
        let bytes = read(cast::MISSILES_TXT)?;
        let table = Tsv::parse(&bytes);
        let missile = MissileRow::find(&table, MISSILE).ok_or("Teeth missile is unavailable")?;
        let rows = tsv_rows(&bytes);
        let row = rows
            .iter()
            .find(|row| row.get("Missile").is_some_and(|name| name == MISSILE))
            .ok_or("Teeth missile row is unavailable")?;
        let fixed_velocity = int(row, "VelLev").unwrap_or(0) == 0;
        if missile.id != 114
            || missile.skill != SKILL_NAME
            || missile.srv_do_func != 1
            || missile.clt_do_func != 1
            || missile.srv_hit_func != 0
            || missile.srv_dmg_func != 0
            || missile.src_damage != 0
            || missile.to_hit
            || missile.activate != 0
            || missile.accel != 0
            || missile.collide_type != 3
            || !missile.collide_kill
            || !fixed_velocity
        {
            return Err(
                "Teeth missile callbacks or motion differ from the supported source".into(),
            );
        }
        let map = json_of(read, cast::MISSILES_JSON)?;
        let mut plan =
            cast::missile_unit_plan(read, &map, row, ID, SKILL_NAME, Creation::Single, 0)?;
        if plan.explosion.as_deref() != Some("teethexplode") {
            return Err("Teeth has a different impact row".into());
        }
        let impact =
            cast::explosion_plan(read, &map, &rows, "teethexplode", ID, SKILL_NAME)?;
        plan.subs.push(SubPlan {
            role: SubRole::WallHit,
            plan: impact,
        });
        let cast_flash =
            cast::explosion_plan(read, &map, &rows, CAST_MISSILE, ID, SKILL_NAME)?;
        if cast_flash.program != CAST_PROGRAM {
            return Err("Teeth bonecast start flash differs from installed program".into());
        }
        plan.subs.push(SubPlan {
            role: SubRole::Unit,
            plan: cast_flash.clone(),
        });
        let source = Source {
            missile,
            cast_flash,
            params: std::array::from_fn(|i| int(skill, &format!("Param{}", i + 1)).unwrap_or(0)),
            mana: ManaCost::parse(skill)?,
        };
        source.count(1)?;
        Ok((plan, Arc::new(source)))
    };
    let result = build();
    if install || SOURCE.lock().is_ok_and(|s| s.is_none()) {
        *SOURCE.lock().map_err(|_| "Teeth source lock poisoned")? =
            result.as_ref().ok().map(|(_, source)| source.clone());
    }
    result.map(|(plan, _)| plan)
}

pub(super) struct Teeth;

impl CastSkill for Teeth {
    fn id(&self) -> u32 {
        ID
    }

    fn sources(&self) -> &'static [&'static str] {
        &["SkillAma.cpp SrvDo008", "installed Teeth 67 / teeth 114"]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(cast::SKILLS_TXT)?);
        let skill = skills
            .iter()
            .find(|row| int(row, "*Id") == Some(ID as i32))
            .ok_or("Teeth skill row missing")?;
        load(read, skill, false)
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
                .ok_or("Teeth source unavailable")?;
            let rank = with_units(|registry| {
                let tables = registry.damage_tables()?;
                match tables.rule(SKILL_NAME, Some(MISSILE)) {
                    DamageRule::Table {
                        row,
                        elem: 1,
                        range256,
                    } if row == SKILL_NAME && range256[0] > 0 && range256[0] <= range256[1] => {
                        Some(tables.level)
                    }
                    _ => None,
                }
            })
            .or_else(|| super::war_cry_presentation::local_level(ID).map(i32::from))
            .unwrap_or(1);
            let count = source.count(rank)?;
            let cell = |at: [f32; 3]| cell_of(world_to_q16(at[0], at[2]));
            let dirs = shock_wave::fan_directions(cell(cast.origin), cell(cast.target), count);
            if dirs.is_empty() {
                return Err("Teeth aim has no source fan directions".into());
            }
            let contacts: Vec<Option<d2r_game::missile_collision::Contact>> = match cast.grid.as_ref() {
                Some(grid) => cast::trace_dirs(grid, &source.missile, cast.origin, &dirs)
                    .into_iter()
                    .map(Some)
                    .collect(),
                None => vec![None; dirs.len()],
            };
            let mut units = Vec::with_capacity(dirs.len() + 1);
            for (dir, contact) in dirs.into_iter().zip(contacts) {
                let mut unit = EffectUnit::missile(plan, cast, cast.origin, dir, 0.);
                if std::env::var("D2R_CAST_TRACK").as_deref() != Ok("0") {
                    unit.track = plan.track_transition.filter(|&time| time > 0.).zip(cast.release_rel);
                }
                unit.life_s = cast::wall_range_s(contact.as_ref(), unit.life_s);
                unit.motion = Arc::new(Straight {
                    dir,
                    speed: plan.speed_world_per_s,
                    range_s: unit.life_s,
                });
                unit.running_for_life = unit.life_s < plan.range_s();
                unit.policies.push(format!(
                    "Teeth SrvDo008: rank {rank}, {count} source fan missiles"
                ));
                units.push(unit);
            }
            let cast_dir = if cast.facing.iter().all(|v| v.is_finite()) {
                cast.facing
            } else {
                [0., 0., 1.]
            };
            units.push(EffectUnit {
                missile: None,
                program: source.cast_flash.program.clone(),
                anchor: cast.origin,
                delay_s: 0.,
                life_s: source.cast_flash.range_s(),
                offset: source.cast_flash.offset,
                track: None,
                missile_frames: Some((source.cast_flash.range_frames, CLASSIC_HZ)),
                motion: Arc::new(Fixed { dir: cast_dir }),
                running_for_life: false,
                hide_at_end: false,
                light: true,
                label: CAST_MISSILE.into(),
                host_ints: Vec::new(),
                seed: None,
                policies: vec!["Teeth cltstfunc 19: installed bonecast start flash".into()],
                model_missile: false,
            });
            Ok(units)
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn installed_teeth_uses_the_source_fan_at_each_rank() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let row = skills
            .iter()
            .find(|row| int(row, "*Id") == Some(ID as i32))
            .unwrap();
        let plan = load(&read, row, true).expect("installed Teeth plan");
        assert_eq!(plan.missile, MISSILE);
        assert_eq!(plan.range_frames, 50.);
        assert!(read(&plan.program).is_ok());
        let bonecast = plan
            .subs
            .iter()
            .find(|sub| sub.role == SubRole::Unit && sub.plan.missile == CAST_MISSILE)
            .expect("installed bonecast sub-plan");
        assert_eq!(bonecast.plan.program, CAST_PROGRAM);
        assert!(read(&bonecast.plan.program).is_ok());
        let source = SOURCE.lock().unwrap().clone().unwrap();
        for (rank, count) in [(1, 2), (4, 5), (22, 23), (23, 24), (40, 24)] {
            assert_eq!(source.count(rank), Ok(count));
        }
        let dirs = shock_wave::fan_directions([8, 8], [8, 16], source.count(4).unwrap());
        let short_aim = shock_wave::fan_directions([8, 8], [8, 10], source.count(4).unwrap());
        assert_eq!(dirs.len(), 5);
        assert_eq!(short_aim.len(), 5);
        assert_eq!(dirs[2], [0., 0., 1.]);
        assert_eq!(dirs[0][0], -dirs[4][0]);
        assert!(short_aim[0][0].abs() > dirs[0][0].abs());
    }
}
