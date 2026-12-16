//! CL1.skill-227 Summon Spirit Wolf: cast-start line of sight, the cast-rank life and the four intrinsic resistances.
//! Oak Sage is handled separately in `companion_spirit_aura.rs`.
//! `companion_incoming.rs` applies armor (`passivestat1` `item_armor_percent`, `(par4*lvl)+ln56`).
//! The cold A1 contact is unchanged.
//!
//! Classic rules, LEGACY D2MOO 2eef3a65 (public legacy code reconstruction; D2R parity is a HYPOTHESIS):
//! - `SKILLS_StartSkill`: a skill with `LineOfSight` other than 0 fails at cast start when the line to the target point
//!   crosses its collision mask. `LineOfSight` 4 selects door and missile barrier (`bound_actor::visible`, shipped for
//!   Bind Demon).
//! - `SKILLS_SrvDo119_DruidSummon` then `D2GAME_SetSummonPassiveStats`: the summon skill's own `aurastat`
//!   values go onto a stat list of the pet, then the new maximum life is `nMaxHp + nMaxHp * calc1 / 100` and current
//!   life is set to it.
//!
//! Installed 227 row (CPU data check): `srvdofunc` 119, `LineOfSight` 4, `EType` cold, `calc1`
//! `(par7 * lvl) + skill('Summon Fenris'.par2) * skill('Summon Fenris'.lvl)` with `Param7` 10, `aurastat1..4`
//! fire, cold, lightning and poison resistance with `min(par8 * lvl,85)` and `Param8` 5.
//!
//! CL1.skill-237 Summon Dire Wolf reads the same columns with its own `calc1` `(par7 * lvl) + ln12` (no cross-skill
//! term) into `Attack::DireWolf`, which keeps the shipped physical contact and Fenris Rage.
//!
//! CL1.skill-247 Summon Grizzly shares these spawn stats (`SummonStats`): its installed row has the same `srvdofunc`,
//! `LineOfSight`, `calc1` and `aurastat` columns. `companion_bear.rs` loads them with the DruidBear rules, and
//! `apply_spawn` and `Roster::admit_from` apply them to skill 247.
//!
//! HOST LIMIT, labelled: the viewer owner has no learned Summon Dire Wolf rank, so the Dire Wolf term of `calc1` is 0.
use super::*;

/// The SrvDo119 spawn stats that Summon Spirit Wolf 227, Summon Dire Wolf 237 and Summon Grizzly 247 share in the
/// installed rows (CPU data check): `calc1` life, the four `aurastat` resistances and `LineOfSight` 4. 227 and 247 use
/// `LIFE_CALC`; 237 uses `DIRE_LIFE_CALC`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SummonStats {
    /// `calc1`; for 227 and 247 without the Dire Wolf term (HOST LIMIT).
    pub life_percent: i32,
    /// Each of fire, lightning, cold and poison resistance.
    pub resist_percent: i32,
    /// `LineOfSight` 4: door and missile barrier at cast start.
    pub sight: bool,
}

const LIFE_CALC: &str = "(par7*lvl)+skill('SummonFenris'.par2)*skill('SummonFenris'.lvl)";
/// Summon Dire Wolf 237: `ln12` is `par1 + (lvl - 1) * par2` of the same row, at the same cast rank.
const DIRE_LIFE_CALC: &str = "(par7*lvl)+ln12";
const RESIST_CALC: &str = "min(par8*lvl,85)";
const RESISTS: [&str; 4] = ["fireresist", "coldresist", "lightresist", "poisonresist"];

impl SummonStats {
    /// The summon row at `level`, or None when its formulas differ from the ported ones.
    pub(super) fn read(skills: &Tsv, row: &[String], level: i32) -> Option<Self> {
        let s = |key: &str| skills.get(row, key);
        if let Ok(id) = s("*Id").parse::<u32>()
            && !crate::skill_identity::retail(id)
        {
            return None;
        }
        let compact = |key: &str| s(key).trim_matches('"').replace(' ', "");
        let value = |key: &str| s(key).parse::<i32>().unwrap_or(0);
        let sight = match s("LineOfSight") {
            "" | "0" => false,
            "4" => true,
            _ => return None, // another collision mask is not ported
        };
        let life_percent = match compact("calc1").as_str() {
            LIFE_CALC => value("Param7") * level,
            DIRE_LIFE_CALC => value("Param7") * level + value("Param1") + (level - 1) * value("Param2"),
            _ => return None,
        };
        if s("srvdofunc") != "119"
            || !(1..=4).zip(RESISTS).all(|(i, stat)| {
                s(&format!("aurastat{i}")) == stat && compact(&format!("aurastatcalc{i}")) == RESIST_CALC
            })
        {
            return None;
        }
        Some(Self {
            life_percent,
            resist_percent: (value("Param8") * level).min(85),
            sight,
        })
    }

    /// Spawn: the four resistances, then the maximum life from `calc1` (current life is set to it by the caller).
    pub(super) fn apply(&self, unit: &mut units::Unit, max256: i32) -> i32 {
        // RESIST_COLUMNS order: damage, magic, fire, lightning, cold, poison.
        for resistance in &mut unit.resist_add[2..6] {
            *resistance += self.resist_percent;
        }
        max256.saturating_add(units::apply_ratio(max256, self.life_percent, 100))
    }
}

/// The Spirit Wolf attack and spawn values at one cast rank.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpiritWolf {
    pub cold256: [i32; 2],
    pub cold_frames: i32,
    pub stats: SummonStats,
}

impl SpiritWolf {
    /// The installed 227 row at `level`, or None when its formulas differ from the ported ones.
    pub(super) fn read(skills: &Tsv, row: &[String], level: i32, cold256: [i32; 2]) -> Option<Self> {
        if !crate::skill_identity::retail(227) {
            return None;
        }
        let value = |key: &str| skills.get(row, key).parse::<i32>().unwrap_or(0);
        let stats = SummonStats::read(skills, row, level).filter(|s| s.sight)?;
        if skills.get(row, "EType") != "cold" {
            return None;
        }
        Some(Self {
            cold256,
            cold_frames: d2r_game::missile_unit_hit::skill_elemental_length(
                value("ELen"),
                std::array::from_fn(|i| value(&format!("ELevLen{}", i + 1))),
                value("ELenSymPerCalc"),
                level,
            ),
            stats,
        })
    }
}

/// Spawn hook: a Spirit Wolf or Dire Wolf by its attack, a Grizzly by the loaded DruidBear rules (`grizzly`, skill 247
/// only).
pub(super) fn apply_spawn(attack: &Attack, grizzly: Option<&SummonStats>, unit: &mut units::Unit, max256: i32) -> i32 {
    match (attack, grizzly) {
        (Attack::SpiritWolf(wolf), _) => wolf.stats.apply(unit, max256),
        (Attack::DireWolf(_, stats), _) => stats.apply(unit, max256),
        (_, Some(stats)) => stats.apply(unit, max256),
        _ => max256,
    }
}

impl Roster {
    /// `admit` with the cast-start line of sight from the owner (installed `LineOfSight` 4 on 227, 237 and 247).
    pub fn admit_from(&self, skill: u32, owner: [f32; 3], at: [f32; 3], grid: &impl PathGrid) -> Result<(), String> {
        let wolf = self.specs.iter().any(|s| {
            s.skill == skill
                && match s.attack {
                    Attack::SpiritWolf(w) => w.stats.sight,
                    Attack::DireWolf(_, stats) => stats.sight,
                    _ => false,
                }
        });
        let grizzly = skill == 247
            && crate::skill_identity::retail(247)
            && self.bear.as_ref().is_some_and(|b| b.spawn_stats().sight);
        if (wolf || grizzly) && !bound_actor::visible(owner, at, grid) {
            return Err("summon destination is out of sight".into());
        }
        self.admit(skill, at, grid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_monsters as monsters;
    use d2r_game::walkability::CollisionGrid;

    fn row(calc1: &str, resist: &str) -> Tsv {
        row_sight(calc1, resist, "4")
    }

    fn row_sight(calc1: &str, resist: &str, sight: &str) -> Tsv {
        let names: Vec<String> = (1..=4).flat_map(|i| [format!("aurastat{i}"), format!("aurastatcalc{i}")]).collect();
        let mut head = vec!["*Id", "EType", "srvdofunc", "LineOfSight", "calc1", "Param1", "Param2", "Param7", "Param8",
            "ELen"];
        let mut cells = vec!["227".to_owned(), "cold".into(), "119".into(), sight.into(), calc1.into(), "50".into(),
            "15".into(), "10".into(), "5".into(), "100".into()];
        for (i, stat) in RESISTS.iter().enumerate() {
            cells.push((*stat).into());
            cells.push(resist.into());
            head.push(&names[2 * i]);
            head.push(&names[2 * i + 1]);
        }
        Tsv::parse(format!("{}\n{}\n", head.join("\t"), cells.join("\t")).as_bytes())
    }

    #[test]
    fn spirit_wolf_rank_life_and_resistances() {
        let installed = "(par7 * lvl) + skill('Summon Fenris'.par2) * skill('Summon Fenris'.lvl)";
        let t = row(installed, "min(par8 * lvl,85)");
        for (level, life, resist) in [(1, 10, 5), (4, 40, 20), (17, 170, 85), (20, 200, 85)] {
            let wolf = SpiritWolf::read(&t, &t.rows[0], level, [1, 2]).unwrap();
            let stats = SummonStats { life_percent: life, resist_percent: resist, sight: true };
            assert_eq!((wolf.cold256, wolf.stats), ([1, 2], stats));
            assert_eq!(SummonStats::read(&t, &t.rows[0], level), Some(stats), "the Grizzly reads the same columns");
        }
        let other = row("par7*lvl", "min(par8 * lvl,85)");
        assert!(SpiritWolf::read(&other, &other.rows[0], 1, [0; 2]).is_none(), "an unported life formula");
        let other = row(installed, "par8*lvl");
        assert!(SpiritWolf::read(&other, &other.rows[0], 1, [0; 2]).is_none(), "an unported resistance formula");
        let blind = row_sight(installed, "min(par8 * lvl,85)", "0");
        assert_eq!(SummonStats::read(&blind, &blind.rows[0], 1).map(|s| s.sight), Some(false));
        assert!(SpiritWolf::read(&blind, &blind.rows[0], 1, [0; 2]).is_none(), "the installed 227 row has sight");
        let other = row_sight(installed, "min(par8 * lvl,85)", "2");
        assert!(SummonStats::read(&other, &other.rows[0], 1).is_none(), "an unported collision mask");
        let mut reg = UnitRegistry::new();
        let kind = reg.add_kind(UnitKind::blank("spiritwolf", ""));
        let id = reg.spawn(kind, [0.; 3], 0.);
        let unit = reg.unit_mut(id).unwrap();
        unit.resist_add = [0; 6];
        let stats = SummonStats { life_percent: 40, resist_percent: 20, sight: true };
        let wolf = Attack::SpiritWolf(SpiritWolf { cold256: [0; 2], cold_frames: 0, stats });
        assert_eq!(apply_spawn(&wolf, None, unit, 130 << 8), 182 << 8);
        assert_eq!(unit.resist_add, [0, 0, 20, 20, 20, 20]);
        assert_eq!(apply_spawn(&Attack::Physical([1, 1]), None, unit, 130 << 8), 130 << 8);
        assert_eq!(unit.resist_add, [0, 0, 20, 20, 20, 20]);
        let grizzly = SummonStats { life_percent: 30, resist_percent: 15, sight: true };
        assert_eq!(apply_spawn(&Attack::Physical([1, 1]), Some(&grizzly), unit, 750 << 8), 975 << 8);
        assert_eq!(unit.resist_add, [0, 0, 35, 35, 35, 35]);
    }

    /// CL1.skill-237: the installed Dire Wolf `calc1` `(par7 * lvl) + ln12` with `Param1` 50, `Param2` 15 and `Param7` 10.
    #[test]
    fn dire_wolf_rank_life_and_resistances() {
        let t = row_sight("(par7 * lvl) + ln12", "min(par8 * lvl,85)", "4");
        for (level, life, resist) in [(1, 60, 5), (4, 135, 20), (17, 460, 85), (20, 535, 85)] {
            let stats = SummonStats { life_percent: life, resist_percent: resist, sight: true };
            assert_eq!(SummonStats::read(&t, &t.rows[0], level), Some(stats), "rank {level}");
        }
        let mut reg = UnitRegistry::new();
        let kind = reg.add_kind(UnitKind::blank("fenris", ""));
        let id = reg.spawn(kind, [0.; 3], 0.);
        let unit = reg.unit_mut(id).unwrap();
        unit.resist_add = [0; 6];
        let stats = SummonStats { life_percent: 60, resist_percent: 5, sight: true };
        // 216 << 8 = 55296; 55296 * 60 / 100 = 33177 (integer ratio), so 345 whole life points.
        assert_eq!(apply_spawn(&Attack::DireWolf([1, 1], stats), None, unit, 216 << 8), 55296 + 33177);
        assert_eq!(unit.resist_add, [0, 0, 5, 5, 5, 5]);
    }

    /// Ported from the checkpoint test (no verdict there): `admit` became `admit_from`. CL1.skill-237 adds the Dire Wolf
    /// sight, life and resistance expectations (from the installed rows and the classic rule; D2R parity is a HYPOTHESIS).
    #[test]
    #[ignore = "requires installed Spirit Wolf, Dire Wolf, actor clips and skill tables"]
    fn installed_spirit_wolf_ranked_life_resistance_pack_and_cold_contact() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|e| e.to_string());
        let table = |name: &str| read(&format!("data/global/excel/{name}.txt")).unwrap();
        let mons = table("monstats");
        let mon2 = table("monstats2");
        let levels = table("monlvl");
        let skills = Tsv::parse(&table("skills"));
        let monsters = Tsv::parse(&mons);
        let pettypes = Tsv::parse(&table("pettype"));
        let missiles = Tsv::parse(&table("missiles"));
        let dirs = serde_json::from_slice(&read("data/hd/character/monsters.json").unwrap()).unwrap();
        let at = [40., 0., 40.];
        let mut grid = CollisionGrid { width: 96, height: 96, flags: vec![0; 9216], known: vec![1; 9216], sha256: String::new() };
        let row = skills.rows.iter().find(|r| skills.get(r, "*Id") == "227").unwrap();
        assert_eq!(["InTown", "summode", "stsound"].map(|k| skills.get(row, k)),
            ["1", "S1", "druid_summon"]);
        assert_eq!(skills.get(row, "petmax").trim_matches('"'), "min(lvl,par3)");
        for ((rank, hp, resist, limit), dire_hp) in
            [(1, 143, 5, 1), (4, 182, 20, 4), (17, 351, 85, 5), (20, 390, 85, 5)].into_iter().zip([345, 507, 1209, 1371])
        {
            let wanted: Vec<_> = specs(&skills, &monsters, &pettypes, &missiles, &dirs, rank)
                .into_iter().filter(|s| matches!(s.skill, 227 | 237)).collect();
            assert_eq!(wanted.len(), 2);
            let mut roster = Roster::new(wanted.clone(), 90);
            for s in &wanted {
                let mut kind = holy_fire::installed_actor(&read, s, &mons, &mon2);
                monsters::apply_hp_tables(&mut kind, &String::from_utf8_lossy(&mons), &String::from_utf8_lossy(&levels));
                monsters::apply_resist_tables(&mut kind, &String::from_utf8_lossy(&mons));
                roster.register(kind);
            }
            let mut enemies = UnitRegistry::new();
            enemies.set_damage_tables(Some(units::DamageTables::default()), D2Seed::for_unit(37, 1));
            roster.actors.set_damage_tables(Some(units::DamageTables::default()), D2Seed::for_unit(53, 1));
            grid.flags[20 * 96 + 15] = nav::mask::DOOR;
            assert_eq!(roster.admit_from(227, [20., 0., 40.], at, &grid).unwrap_err(), "summon destination is out of sight");
            assert_eq!(roster.admit_from(237, [20., 0., 40.], at, &grid).unwrap_err(), "summon destination is out of sight");
            grid.flags[20 * 96 + 15] = 0;
            assert!(bound_actor::visible([20., 0., 40.], at, &grid));
            let dire = roster.spawn_if(237, [52., 0., 40.], &grid, |_| true).unwrap();
            let dire_unit = roster.actors.unit(dire & !FRIENDLY_BIT).unwrap();
            assert_eq!((dire_unit.hp, dire_unit.hp_max), (dire_hp, dire_hp), "Dire Wolf rank {rank}");
            assert_eq!(roster.actors.effective_resist(dire_unit), [0, 0, resist, resist, resist, resist]);
            let mut ids = Vec::new();
            for i in 0..limit {
                let spot = [at[0], at[1], at[2] + 4. * i as f32];
                let wolf = roster.spawn_if(227, spot, &grid, |cost| cost == 15 << 8).unwrap();
                let local = wolf & !FRIENDLY_BIT;
                let unit = roster.actors.unit(local).unwrap();
                assert_eq!((unit.pos, unit.mode, unit.hp, unit.hp_max, unit.hp256), (spot, Mode::Skill1, hp, hp, hp << 8));
                assert_eq!(roster.actors.effective_resist(unit), [0, 0, resist, resist, resist, resist]);
                assert!(enemies.unit(wolf).is_none());
                ids.push(wolf);
            }
            assert!(roster.spawn_if(227, at, &grid, |_| false).is_err());
            assert!(ids.iter().all(|&id| roster.active(id)));
            let replacement = roster.spawn_if(227, at, &grid, |_| true).unwrap();
            assert!(!roster.active(ids[0]) && roster.active(replacement) && roster.active(dire));
            assert!(ids[1..].iter().all(|&id| roster.active(id)));
            assert_eq!(roster.active_count(), limit + 1);
            let id = replacement & !FRIENDLY_BIT;
            let before = roster.actors.unit(id).unwrap().hp256;
            roster.fire_contact(replacement, Some("shafire1"), 0, 100 << 8, None, false);
            let loss = before - roster.actors.unit(id).unwrap().hp256;
            assert_eq!(loss, (100 - resist) << 8);
            let dire_unit = roster.actors.unit(dire & !FRIENDLY_BIT).unwrap();
            assert_eq!(roster.actors.effective_resist(dire_unit), [0, 0, resist, resist, resist, resist],
                "the Dire Wolf keeps its own 237 resistances, separate from the Spirit Wolf");
            println!("Dire Wolf rank {rank}: {dire_hp} HP, {resist}% elemental/poison resistance");
            println!("Spirit Wolf rank {rank}: {hp} HP, {resist}% elemental/poison resistance, pack {limit}, hostile fire removed {loss} HP256");
            if rank == 1 {
                roster.load_revives(&read, rank); // Ordinary startup loads the target cold-effect rows here.
                assert!(roster.unsummon(dire));
                let mut fallen = monsters::kind_from_tables(UnitKind::blank("fallen1", "fallen1"),
                    &String::from_utf8_lossy(&mons), &String::from_utf8_lossy(&mon2)).0;
                fallen.hp_range = [100; 2];
                let victim_kind = enemies.add_kind(fallen);
                let victim = enemies.spawn(victim_kind, [42., 0., 40.], 0.);
                let mut support = SupportFrame::default();
                let initial = enemies.unit(victim).unwrap().hp256;
                for _ in 0..200 {
                    roster.tick(&mut enemies, &grid, at, 0.04, false, &|_, _| Some(0.), &mut support);
                    if enemies.unit(victim).unwrap().hp256 < initial {
                        break;
                    }
                }
                let cold = initial - enemies.unit(victim).unwrap().hp256;
                assert!(((2 << 8)..=(6 << 8)).contains(&cold), "cold hit {cold}");
                assert!(support.chills.iter().any(|(target, _, frames, _)| *target == victim && *frames > 0));
                println!("Original A1 chilled Fallen {victim} and removed {cold} HP256");
            }
            roster.clear();
            assert!(!roster.active(replacement) && roster.active_count() == 0);
        }
    }
}
