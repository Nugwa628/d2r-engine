//! Skill 94 grants its summoned actor Holy Fire (102). The periodic event and
//! the fire damage granted to the actor's weapon share one owner lifetime.
use super::{D2Seed, FRIENDLY_BIT, PathGrid, Tsv, UnitRegistry, nav, units, xz};
use crate::map_monsters::collision_ray_trace;
use units::Unit;

#[path = "companion_holy_fire_fx.rs"]
pub(super) mod fx;

#[derive(Clone, Copy, Debug)]
pub struct Aura {
    radius: i32,
    period: u64,
    pulse256: [i32; 2],
    pub(super) melee256: [i32; 2],
    proximity_bonus: f32,
}

impl Aura {
    pub(super) fn read(skills: &Tsv, golem: &[String], level: i32) -> Option<Self> {
        let g = |key| skills.get(golem, key);
        let grant = g("sumskill1");
        if !grant.eq_ignore_ascii_case("Holy Fire")
            || g("sumsk1calc").trim_matches('"') != "min(ln56,30)"
            || level < 1
        {
            return None;
        }
        let rank = (g("Param5").parse::<i32>().ok()?
            + (level - 1) * g("Param6").parse::<i32>().ok()?)
        .min(30);
        if !crate::skill_identity::retail(102) {
            return None;
        }
        let row = skills
            .rows
            .iter()
            .find(|r| skills.get(r, "skill").eq_ignore_ascii_case(grant))?;
        let s = |key: &str| skills.get(row, key);
        if rank < 1
            || [
                ("*Id", "102"),
                ("srvdofunc", "66"),
                ("aurastate", "holyfire"),
                ("aurafilter", "42883"),
                ("aurarangecalc", "ln12"),
                ("EType", "fire"),
                ("passivestat1", "firemindam"),
                ("passivestat2", "firemaxdam"),
                ("passivecalc1", "enms*par5/256"),
                ("passivecalc2", "exms*par5/256"),
            ]
            .iter()
            .any(|&(key, expected)| s(key) != expected)
        {
            return None;
        }
        let val = |key: &str| s(key).parse::<i32>().ok();
        let element = |base: &str| {
            let mut increments = [0; 5];
            for (i, v) in increments.iter_mut().enumerate() {
                *v = val(&format!("{base}Lev{}", i + 1))?;
            }
            (val(base)? + units::level_bonus(rank, increments))
                .checked_shl(val("HitShift")? as u32)
        };
        let pulse256 = [element("EMin")?, element("EMax")?];
        let multiplier = val("Param5")?;
        Some(Self {
            radius: val("Param1")? + (rank - 1) * val("Param2")?,
            period: val("perdelay")?.max(5) as u64,
            pulse256,
            melee256: pulse256.map(|v| (v * multiplier / 256) * 256),
            proximity_bonus: val("Param6")? as f32 / 100.0,
        })
    }

    fn pulse_at(self, rolled: i32, distance_squared: i32) -> i32 {
        units::aura_proximity_damage(rolled, self.radius, distance_squared, self.proximity_bonus)
    }
}

pub(super) struct State {
    aura: Aura,
    next: u64,
    pub(super) active: bool,
}

#[cfg(test)]
pub(super) fn installed_actor(read: &dyn Fn(&str) -> Result<Vec<u8>, String>, spec: &super::Spec, mons: &[u8], mon2: &[u8]) -> super::UnitKind {
    let mut kind = crate::map_monsters::kind_from_tables(
        super::UnitKind::blank(&spec.monster, &spec.hd_dir),
        &String::from_utf8_lossy(mons),
        &String::from_utf8_lossy(mon2),
    )
    .0;
    let records =
        units::animdata_records(&read("data/global/animdata.d2").unwrap()).unwrap();
    kind.hit_frames = units::hit_frames_from_animdata(&kind, &records).0;
    let path = format!("data/hd/character/enemy/{}.json", spec.hd_dir);
    let (set, clips) =
        super::load_actor(read, &mut kind, &read(&path).unwrap(), &path).unwrap();
    kind.clip_seconds = clips
        .into_iter()
        .map(|c| {
            let s = set.duration(&c).unwrap();
            (c, s)
        })
        .collect();
    kind
}

#[cfg(test)]
mod tests {
    use super::super::{self as companions, Attack, Roster, SupportFrame, UnitKind};
    use super::*;
    use d2r_game::walkability::CollisionGrid;

    #[test]
    #[ignore = "requires installed Fire Golem skills, actor and original Holy Fire overlay"]
    fn installed_fire_golem_holy_fire_cast_range_cadence_and_teardown() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        let excel = |n: &str| read(&format!("data/global/excel/{n}.txt")).unwrap();
        let skills = Tsv::parse(&excel("skills"));
        let mons = excel("monstats");
        let mon2 = excel("monstats2");
        let directories =
            serde_json::from_slice(&read("data/hd/character/monsters.json").unwrap()).unwrap();
        let make = |rank| {
            companions::specs(
                &skills,
                &Tsv::parse(&mons),
                &Tsv::parse(&excel("pettype")),
                &Tsv::parse(&excel("missiles")),
                &directories,
                rank,
            )
            .into_iter()
            .find(|s| s.skill == 94)
            .unwrap()
        };
        let spec = make(1);
        let Attack::FireStrike(_, fire, aura, _) = spec.attack else {
            panic!("missing fire strike")
        };
        assert_eq!(
            (aura.radius, aura.period, aura.pulse256, aura.melee256),
            (12, 50, [1024, 2304], [6144, 13824])
        );
        assert_eq!(fire, [2560, 6912]);
        for rank in [24, 30] {
            let Attack::FireStrike(_, _, aura, _) = make(rank).attack else {
                unreachable!()
            };
            assert_eq!(aura.radius, 35);
        }
        let (key, plan) = fx::plan(&read, crate::classfx::GolemAura::HolyFire);
        assert_eq!(key, 0x1160_b400);
        assert!(
            plan.unwrap()
                .program
                .to_lowercase()
                .contains("holyfire_overlay")
        );
        let kind = installed_actor(&read, &spec, &mons, &mon2);
        let mut r = Roster::new(vec![spec], 37);
        r.register(kind);
        let mut reg = UnitRegistry::new();
        reg.set_damage_tables(
            Some(units::DamageTables::default()),
            D2Seed::for_unit(27, 0),
        );
        let mut k = UnitKind::blank("fallen1", "fallen");
        k.corpse.hostile = true;
        k.hp_range = [512; 2];
        let kind = reg.add_kind(k);
        let origin = [40., 0., 40.];
        let mut grid = CollisionGrid {
            width: 64,
            height: 64,
            flags: vec![0; 4096],
            known: vec![1; 4096],
            sha256: String::new(),
        };
        grid.flags[24 * 64 + 20] = nav::mask::MISSILE_BARRIER;
        let ids = [
            [42., 40.],
            [40., 42.],
            [38., 40.],
            [64., 40.],
            [66., 40.],
            [40., 52.],
        ]
        .map(|[x, z]| reg.spawn(kind, [x, 0., z], 0.));
        reg.unit_mut(ids[1]).unwrap().resist_add[2] = 50;
        reg.unit_mut(ids[2]).unwrap().resist_add[2] = 100;
        let mut support = SupportFrame::default();
        let tick =
            |r: &mut Roster, reg: &mut UnitRegistry, dt, town, out: &mut SupportFrame| {
                r.tick(reg, &grid, origin, dt, town, &|_, _| Some(0.), out)
            };
        let spawn = |r: &mut Roster| r.spawn_if(94, origin, &grid, |_| true).unwrap();
        let first = spawn(&mut r);
        tick(&mut r, &mut reg, 0.041, false, &mut support);
        let onsets = |id| crate::classfx::take_monster_curse_sounds().into_iter()
            .filter(|&(skill, owner, _, sound)| skill == 102 && owner == id && sound == "paladin_aura_holyfire").count();
        assert_eq!(onsets(first), 1);
        let lost = ids.map(|id| 512 * 256 - reg.unit(id).unwrap().hp256);
        assert!(lost[3] >= 1024 && lost[3] < 2304);
        assert_eq!(
            lost,
            [
                lost[3] * 2,
                units::apply_resist(lost[3] * 2, 50),
                0,
                lost[3],
                0,
                0
            ]
        );
        println!("Holy Fire first pulse damage256 {lost:?}");
        let old = std::sync::Arc::downgrade(&r.pets[0].golem_fx.as_ref().unwrap().pose);
        assert!(r.spawn_if(94, origin, &grid, |_| false).is_err());
        assert!(old.upgrade().is_some());
        let second = spawn(&mut r);
        assert_ne!(first, second);
        assert!(old.upgrade().is_none());
        tick(&mut r, &mut reg, 0.041, false, &mut support);
        assert!(!r.pets[0].holy_fire.as_ref().unwrap().active);
        tick(&mut r, &mut reg, 2., true, &mut support);
        assert!(r.pets[0].holy_fire.as_ref().unwrap().active);
        assert_eq!(onsets(second), 1);
        assert_eq!(lost, ids.map(|id| 512 * 256 - reg.unit(id).unwrap().hp256));
        let live = std::sync::Arc::downgrade(&r.pets[0].golem_fx.as_ref().unwrap().pose);
        r.actors.kill(second & !FRIENDLY_BIT, "fixture", None);
        tick(&mut r, &mut reg, 2., false, &mut support);
        assert!(live.upgrade().is_none());
        spawn(&mut r);
        r.clear();
        tick(&mut r, &mut reg, 2., false, &mut support);
        assert_eq!(lost, ids.map(|id| 512 * 256 - reg.unit(id).unwrap().hp256));

        // An actual installed A1 action uses the two fire bonuses in the contact packet.
        let melee = spawn(&mut r);
        tick(&mut r,&mut reg,2.,true,&mut support);
        let hp = reg.unit(ids[0]).unwrap().hp256;
        r.actors.set_mode(melee & !FRIENDLY_BIT, companions::Mode::Attack1);
        r.pets[0].target = Some(ids[0]);
        let action = r.actors.kinds()[0].hit_seconds("attack1").unwrap();
        tick(&mut r, &mut reg, action + 0.001, false, &mut support);
        assert!(reg.unit(ids[0]).unwrap().hp256 < hp);
        assert!(reg.damage_stats.keys().any(|k| k.contains("FireGolem") && k.contains("fire 8704..20736")));
        assert_eq!(onsets(melee), 1);
    }
}

impl State {
    pub(super) fn new(aura: Aura, frame: u64) -> Self {
        Self {
            next: frame.div_ceil(aura.period) * aura.period + 1,
            aura,
            active: false,
        }
    }

    pub(super) fn update(
        &mut self,
        frame: u64,
        owner: &Unit,
        seed: &mut D2Seed,
        reg: &mut UnitRegistry,
        grid: &impl PathGrid,
        town: bool,
    ) {
        if frame < self.next {
            return;
        }
        let friendly = owner.id | FRIENDLY_BIT;
        if !self.active {
            self.active = true;
            crate::classfx::GolemAura::HolyFire.started(friendly, owner.pos);
        }
        // Event is tied to the original game-frame period, including time in town.
        let count = (frame - self.next) / self.aura.period + 1;
        self.next += count * self.aura.period;
        if town || crate::corpse::in_town(reg, owner.pos) {
            return;
        }
        let [x, y] = nav::cell_of(xz(owner.pos));
        for _ in 0..count {
            // Original Do66 rolls once on the owner and copies the damage packet per target.
            let [min, max] = self.aura.pulse256;
            let rolled = min + seed.roll_limited(max - min) as i32;
            let targets: Vec<_> = reg
                .units()
                .iter()
                .filter(|u| reg.companion_enemy(u) && !reg.curse_neutral(u.id))
                .filter_map(|u| {
                    let at = nav::cell_of(xz(u.pos));
                    let d2 = (at[0] - x).pow(2) + (at[1] - y).pow(2);
                    (d2 <= self.aura.radius.pow(2)
                        && !collision_ray_trace(grid, [x, y], at, nav::mask::MISSILE_BARRIER))
                    .then(|| (u.id, self.aura.pulse_at(rolled, d2)))
                })
                .collect();
            reg.with_companion_attacker(friendly, |reg| {
                for (id, amount) in targets {
                    reg.damage_element_table(id, "Holy Fire", None, 2, [amount; 2]);
                }
            });
        }
    }
}
