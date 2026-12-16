//! The summon skill evaluates its owner's Golem Mastery when the actor is created.
use super::{BTreeMap, D2Seed, Roster, Tsv, UnitRegistry, bear::DefenseRolls, units};

struct Golem {
    life_per_cast_level: i32,
    attack_rating: [i32; 2],
}

pub(super) struct Book {
    params: [i32; 6],
    cast_rank: i32,
    pet_level: i32,
    golems: BTreeMap<u32, Golem>,
    defense: DefenseRolls,
}

#[derive(Clone, Copy)]
pub(super) struct Stats {
    pub(super) max_life256: i32,
    pub(super) velocity_pct: i32,
    attack_rating: [i32; 2],
}

impl Roster {
    /// Effective skill 79 rank on the current Necromancer. A class/session clear drops it.
    /// The stock viewer has no learned-skill store, so its default is zero.
    pub fn set_necromancer_golem_mastery(&mut self, rank: u8) {
        self.golem_mastery_rank = rank;
    }

    pub(super) fn load_golem_mastery(
        &mut self,
        read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
        cast_rank: i32,
        owner_level: i32,
    ) {
        self.golem_mastery_book = Book::read(read, cast_rank, owner_level, self.seed)
            .map_err(|e| println!("906 Golem Mastery stats unavailable ({e})"))
            .ok();
    }
}

impl Book {
    fn read(
        read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
        cast_rank: i32,
        owner_level: i32,
        seed: u64,
    ) -> Result<Self, String> {
        let table = |n: &str| read(&format!("data/global/excel/{n}.txt")).map(|b| Tsv::parse(&b));
        let skills = table("skills")?;
        let monsters = table("monstats")?;
        let levels = table("monlvl")?;
        let row = |id: u32| {
            skills
                .rows
                .iter()
                .find(|r| skills.get(r, "*Id") == id.to_string())
                .ok_or_else(|| format!("missing skill {id}"))
        };
        if !crate::skill_identity::retail(79) {
            return Err("non-retail Golem Mastery source".into());
        }
        let mastery = row(79)?;
        let get = |k: &str| skills.get(mastery, k);
        if get("skill") != "Golem Mastery"
            || get("charclass") != "nec"
            || get("passive") != "1"
            || get("passivestate") != "golem_mastery"
            || cast_rank < 1
            || owner_level < 1
        {
            return Err("unrecognized Golem Mastery source".into());
        }
        let number = |s: &str| {
            s.parse::<i32>()
                .map_err(|_| format!("expected integer, found {s:?}"))
        };
        let mut params = [0; 6];
        for (i, p) in params.iter_mut().enumerate() {
            *p = number(get(&format!("Param{}", i + 1)))?;
        }
        // SrvDo056/057 pass zero as the level override to SetSummonBaseStats.
        let pet_level = (cast_rank + 3 * owner_level / 4).clamp(1, owner_level);
        let level_row = levels
            .rows
            .iter()
            .find(|r| levels.get(r, "Level") == pet_level.to_string())
            .ok_or("missing monlvl for golem")?;
        let level_th = number(levels.get(level_row, "TH"))?;
        let mut golems = BTreeMap::new();
        for id in [75, 85, 90, 94] {
            if !crate::skill_identity::retail(id) {
                continue;
            }
            let skill = row(id)?;
            let s = |k| skills.get(skill, k);
            let compact = |k| s(k).replace(' ', "");
            let mr = monsters
                .rows
                .iter()
                .find(|r| monsters.get(r, "Id").eq_ignore_ascii_case(s("summon")))
                .ok_or("missing golem actor")?;
            let m = |k| monsters.get(mr, k);
            let expected_life = match id {
                75 => {
                    "(100+(par1*(lvl-1)))*(100+skill('GolemMastery'.ln12)+(skill('BloodGolem'.blvl)*skill('BloodGolem'.par8)))/100-100"
                }
                85 => "(100+(par7*(lvl-1)))*(100+skill('GolemMastery'.ln12))/100-100",
                _ => {
                    "skill('GolemMastery'.ln12)+(skill('BloodGolem'.blvl)*skill('BloodGolem'.par8))"
                }
            };
            let expected_ar = if id == 75 {
                "skill('GolemMastery'.ln56)+(lvl*par8)"
            } else {
                "skill('GolemMastery'.ln56)+skill('ClayGolem'.blvl)*skill('ClayGolem'.par8)"
            };
            if s("pettype") != "golem"
                || s("charclass") != "nec"
                || s("srvdofunc") != (if id == 90 { "57" } else { "56" })
                || s("passivestat1") != "velocitypercent"
                || s("passivecalc1") != "skill('Golem Mastery'.dm34)"
                || s("passivestat2") != "tohit"
                || compact("passivecalc2") != expected_ar
                || compact("calc1") != expected_life
                || m("noRatio") != "1"
            {
                return Err(format!("unrecognized skill {id} golem stats"));
            }
            let life_per_cast_level = match id {
                75 => number(s("Param1"))?,
                85 => number(s("Param7"))?,
                _ => 0,
            };
            let own_ar = if id == 75 {
                cast_rank * number(s("Param8"))?
            } else {
                0
            };
            let base = level_th + own_ar;
            golems.insert(
                id,
                Golem {
                    life_per_cast_level,
                    attack_rating: [base + number(m("A1TH"))?, base + number(m("A2TH"))?],
                },
            );
        }
        if golems.is_empty() {
            return Err("no retail golem skills".into());
        }
        Ok(Self {
            params,
            cast_rank,
            pet_level,
            golems,
            defense: DefenseRolls::read(&monsters, &levels, &table("armor")?, seed)?,
        })
    }

    pub(super) fn summon(&self, skill: u32, owner_rank: u8, hp: i32) -> Option<Stats> {
        if !crate::skill_identity::retail(79) || !crate::skill_identity::retail(skill) {
            return None;
        }
        let golem = self.golems.get(&skill)?;
        let rank = i32::from(owner_rank);
        let [hp_base, hp_step, v_min, v_max, ar_base, ar_step] = self.params;
        let linear = |base, step| {
            if rank == 0 {
                0
            } else {
                base + (rank - 1) * step
            }
        };
        let life_percent = (100 + golem.life_per_cast_level * (self.cast_rank - 1))
            * (100 + linear(hp_base, hp_step))
            / 100
            - 100;
        let base256 = hp << 8;
        let velocity_pct = if rank == 0 {
            0
        } else {
            (v_min + (110 * rank / (rank + 6)) * (v_max - v_min) / 100).min(v_max)
        };
        Some(Stats {
            max_life256: (i64::from(base256) * i64::from(100 + life_percent) / 100)
                .min(i64::from(i32::MAX)) as i32,
            velocity_pct,
            attack_rating: golem.attack_rating.map(|ar| ar + linear(ar_base, ar_step)),
        })
    }

    pub(super) fn connects(
        &mut self,
        stats: Stats,
        slot: usize,
        seed: &mut D2Seed,
        target: &units::Unit,
        enemies: &UnitRegistry,
        percent: i32,
    ) -> bool {
        self.defense.hit(
            seed,
            target,
            enemies,
            stats.attack_rating[slot],
            percent,
            self.pet_level,
        ) == Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        self as companions, FRIENDLY_BIT, Mode, SupportFrame, UnitKind, holy_fire,
    };
    use super::*;
    use crate::ground_item::{GroundItem, GroundItemBase, ItemKind};
    use d2r_game::walkability::CollisionGrid;

    #[test]
    #[ignore = "requires installed skills, monster stats and original golem actors"]
    fn installed_golem_mastery_owner_rank_hp_speed_melee_and_other_pet() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|e| e.to_string());
        let excel = |name: &str| read(&format!("data/global/excel/{name}.txt")).unwrap();
        let mons = excel("monstats");
        let mon2 = excel("monstats2");
        let map =
            serde_json::from_slice(&read("data/hd/character/monsters.json").unwrap()).unwrap();
        let mut specs = companions::specs(
            &Tsv::parse(&excel("skills")),
            &Tsv::parse(&mons),
            &Tsv::parse(&excel("pettype")),
            &Tsv::parse(&excel("missiles")),
            &map,
            3,
        );
        specs.retain(|s| matches!(s.skill, 32 | 75 | 85 | 90 | 94));
        assert_eq!(specs.len(), 5);
        for (rank, expected) in [(1, 11), (10, 51), (20, 63)] {
            let ranked = companions::specs(&Tsv::parse(&excel("skills")), &Tsv::parse(&mons),
                &Tsv::parse(&excel("pettype")), &Tsv::parse(&excel("missiles")), &map, rank);
            assert!(ranked.iter().any(|s| s.skill == 75 &&
                matches!(s.attack, companions::Attack::Clay { slow_pct, .. } if slow_pct == expected)));
        }
        let levels = excel("monlvl");
        let kinds: Vec<_> = specs
            .iter()
            .map(|s| {
                let mut kind = holy_fire::installed_actor(&read, s, &mons, &mon2);
                crate::map_monsters::apply_hp_tables(
                    &mut kind,
                    &String::from_utf8_lossy(&mons),
                    &String::from_utf8_lossy(&levels),
                );
                kind
            })
            .collect();
        let make = || {
            let mut r = Roster::new(specs.clone(), 117);
            r.load_golem_mastery(&read, 3, 1);
            assert!(r.golem_mastery_book.is_some());
            for k in &kinds {
                r.register(k.clone());
            }
            r
        };
        let grid = CollisionGrid {
            width: 96,
            height: 96,
            flags: vec![0; 9216],
            known: vec![1; 9216],
            sha256: String::new(),
        };
        let at = [40., 0., 40.];
        let sword = GroundItem {
            code: "ssd".into(),
            item_type: "swor".into(),
            level: 1,
            pos: at,
            base: GroundItemBase {
                kind: ItemKind::Weapon,
                two_handed: false,
                body_locations: ["rarm".into(), "larm".into()],
                weapon_class: "1hs".into(),
            },
            stats: [("mindamage".into(), 2), ("maxdamage".into(), 7)]
                .into_iter()
                .collect(),
            identified: true,
            bitfield1: 2,
        };
        let spawn = |r: &mut Roster, skill| {
            if skill == 90 {
                r.iron_if(&sword, &grid, |_| true).unwrap()
            } else {
                r.spawn_if(skill, at, &grid, |_| true).unwrap()
            }
        };
        let mut zero = make();
        let mut ranked = make();
        ranked.set_necromancer_golem_mastery(4);
        let mut reg = UnitRegistry::new();
        let step = |r: &mut Roster, reg: &mut UnitRegistry, owner, dt| {
            r.tick(
                reg,
                &grid,
                owner,
                dt,
                false,
                &|_, _| Some(0.),
                &mut SupportFrame::default(),
            )
        };
        for (skill, base, own) in [
            (75, 100, 170),
            (85, 201, 140),
            (90, 306, 100),
            (94, 313, 100),
        ] {
            let a = spawn(&mut zero, skill) & !FRIENDLY_BIT;
            let b = spawn(&mut ranked, skill) & !FRIENDLY_BIT;
            let untrained = zero.pets.last().unwrap().golem.unwrap();
            let trained = ranked.pets.last().unwrap().golem.unwrap();
            let expected = base * 256 * (own * 180 / 100) / 100;
            assert_eq!(zero.actors.unit(a).unwrap().hp256, base * 256 * own / 100);
            assert_eq!(ranked.actors.unit(b).unwrap().hp256, expected);
            assert_eq!((untrained.velocity_pct, trained.velocity_pct), (0, 17));
            assert_eq!(
                trained.attack_rating,
                untrained.attack_rating.map(|v| v + 100)
            );
            println!(
                "Mastery skill {skill} life256 {} -> {expected}; AR {:?} -> {:?}",
                untrained.max_life256, untrained.attack_rating, trained.attack_rating
            );
        }
        // Updating the owner's rank changes subsequent spawns, never an existing golem.
        let old = ranked.pets.last().unwrap().golem.unwrap().max_life256;
        ranked.set_necromancer_golem_mastery(1);
        assert!(ranked.spawn_if(94, at, &grid, |_| false).is_err());
        assert_eq!(ranked.pets.last().unwrap().golem.unwrap().max_life256, old);
        let id = spawn(&mut ranked, 94) & !FRIENDLY_BIT;
        assert_eq!(ranked.actors.unit(id).unwrap().hp256, 313 * 256 * 120 / 100);
        assert_eq!(ranked.pets.last().unwrap().golem.unwrap().velocity_pct, 6);
        let mut baseline = make();
        let mut boosted = make();
        boosted.set_necromancer_golem_mastery(4);
        let a = spawn(&mut baseline, 75) & !FRIENDLY_BIT;
        let b = spawn(&mut boosted, 75) & !FRIENDLY_BIT;
        for r in [&mut baseline, &mut boosted] {
            let id = r.pets[0].id;
            r.actors.set_mode(id, Mode::Neutral);
            for _ in 0..10 {
                step(r, &mut reg, [150., 0., 40.], 0.04);
            }
        }
        let slow = baseline.actors.unit(a).unwrap().pos[0] - at[0];
        let fast = boosted.actors.unit(b).unwrap().pos[0] - at[0];
        assert!(slow > 0. && fast > slow, "walked {slow} and {fast}");
        reg.set_damage_tables(
            Some(units::DamageTables::default()),
            D2Seed::for_unit(117, 0),
        );
        let mut target = UnitKind::blank("brute1", "brute");
        target.corpse.hostile = true;
        target.hp_range = [512; 2];
        let k = reg.add_kind(target);
        let enemy = reg.spawn(k, [42., 0., 40.], 0.);
        let seed = (1..10000)
            .map(|i| D2Seed::for_unit(i, 0))
            .find(|s| {
                let matches = |r: &mut Roster| {
                    let mut seed_copy = *s;
                    r.golem_mastery_book.as_mut().unwrap().connects(
                        r.pets[0].golem.unwrap(),
                        0,
                        &mut seed_copy,
                        reg.unit(enemy).unwrap(),
                        &reg,
                        0,
                    )
                };
                !matches(&mut baseline) && matches(&mut boosted)
            })
            .expect("flat attack rating changes a real defense roll");
        let before = reg.unit(enemy).unwrap().hp256;
        for (r, id, hit) in [(&mut baseline, a, false), (&mut boosted, b, true)] {
            r.actors.unit_mut(id).unwrap().pos = at;
            r.actors.set_mode(id, Mode::Attack1);
            r.pets[0].seed = seed;
            r.pets[0].target = Some(enemy);
            let action = r
                .actors
                .kind(r.actors.unit(id).unwrap().kind)
                .hit_seconds("attack1")
                .unwrap();
            step(r, &mut reg, at, action + 0.001);
            assert_eq!(reg.unit(enemy).unwrap().hp256 < before, hit);
            assert_eq!(reg.unit(enemy).unwrap().slow_rates(reg.frame),
                if hit { (-27, -27) } else { (0, 0) });
        }
        println!(
            "Clay Golem walked {slow} / {fast} HD; one matching A1 roll delivered {} / {} HP256",
            0,
            before - reg.unit(enemy).unwrap().hp256
        );
        let immune = reg.spawn(k, [42., 0., 40.], 0.);
        reg.unit_mut(immune).unwrap().resist_add[0] = 100;
        let immune_life = reg.unit(immune).unwrap().hp256;
        boosted.actors.set_mode(b, Mode::Neutral);
        boosted.actors.set_mode(b, Mode::Attack1);
        boosted.pets[0].seed = seed;
        boosted.pets[0].target = Some(immune);
        let action = boosted.actors.kind(boosted.actors.unit(b).unwrap().kind)
            .hit_seconds("attack1").unwrap();
        step(&mut boosted, &mut reg, at, action + 0.001);
        assert_eq!(reg.unit(immune).unwrap().hp256, immune_life);
        assert_eq!(reg.unit(immune).unwrap().slow_rates(reg.frame), (-27, -27));
        let itemstats = Tsv::parse(&excel("itemstatcost"));
        let itemslow = itemstats.rows.iter().find(|r| itemstats.get(r, "Stat") == "item_slow").unwrap();
        assert_eq!(["*ID", "itemevent1", "itemeventfunc1", "itemevent2", "itemeventfunc2"]
            .map(|k| itemstats.get(itemslow,k)), ["150", "domeleedamage", "19", "domissiledamage", "19"]);
        boosted.incoming = Some(companions::incoming::Incoming::read(&read, 1, 117).unwrap());
        let fallen = crate::map_monsters::kind_from_tables(UnitKind::blank("fallen1", "fallen1"),
            &String::from_utf8_lossy(&mons), &String::from_utf8_lossy(&mon2)).0;
        let fi = reg.add_kind(fallen);
        let facing = reg.spawn(fi, [42.,0.,40.], 0.);
        let actor = reg.unit(facing).unwrap().clone();
        let pet_before = boosted.actors.unit(b).unwrap().hp256;
        let mut landed = false;
        for n in 1..250 {
            if boosted.hostile_melee(&mut reg, &actor, b | FRIENDLY_BIT, Mode::Attack1,
                &grid, &mut D2Seed::for_unit(n, facing)).is_some() {
                landed = true;
                break;
            }
            assert_eq!(reg.unit(facing).unwrap().slow_rates(reg.frame), (0,0));
        }
        let pet_loss = pet_before - boosted.actors.unit(b).unwrap().hp256;
        assert!(landed && pet_loss > 0);
        assert_eq!(reg.unit(facing).unwrap().slow_rates(reg.frame), (-27,-27));
        println!("Installed Fallen melee reduced Clay Golem HP by {pet_loss} Q8 and received 27 percent slow");
        let a = spawn(&mut baseline, 32) & !FRIENDLY_BIT;
        let b = spawn(&mut boosted, 32) & !FRIENDLY_BIT;
        assert!(boosted.pets.last().unwrap().golem.is_none());
        assert_eq!(boosted.pets.last().unwrap().movement_rate, 1.);
        // The same map and actor identity roll the same Valkyrie life with either rank.
        assert_eq!(
            baseline.actors.unit(a).unwrap().hp256,
            boosted.actors.unit(b).unwrap().hp256
        );
        ranked.clear();
        let fresh = spawn(&mut ranked, 75) & !FRIENDLY_BIT;
        assert_eq!(ranked.actors.unit(fresh).unwrap().hp256, 170 * 256);
    }
}
